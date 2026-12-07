use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use shell_core::ScreenRect;
use windows::Win32::Foundation::{E_FAIL, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BOX, D3D11_QUERY_DESC, D3D11_QUERY_OCCLUSION_PREDICATE,
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_VIEWPORT, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11Predicate,
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8_UNORM, DXGI_MODE_ROTATION_ROTATE90,
    DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    DXGI_OUTDUPL_MOVE_RECT, IDXGIAdapter, IDXGIFactory1, IDXGIKeyedMutex, IDXGIOutput1,
    IDXGIOutputDuplication, IDXGIResource,
};
use windows::Win32::Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW, HGDIOBJ};
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetIconInfo, HCURSOR, HICON, ICONINFO, PostMessageW,
};
use windows::core::{Interface, Result, s};

use crate::dcomp::DCompContext;
use crate::dock_glass::{blob_bytes, compile};
use crate::dwm_capture::{StartupLatch, WakeEvent, dwm_capture_loop};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::probe_dwm_visual::{capture_log, dwm_visual_capture_supported};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaptureBackend {
    DwmVisual,
    DxgiDuplication,
}

const ACQUIRE_TIMEOUT_MS: u32 = 125;
const METADATA_CAPACITY: usize = 8192;

#[derive(Clone, Copy)]
pub(crate) struct CaptureOutput {
    pub(crate) bounds: ScreenRect,
    pub(crate) rotation: u32,
}

impl CaptureOutput {
    pub(crate) fn source_box(self, screen: ScreenRect) -> D3D11_BOX {
        let (x, y) = (screen.x - self.bounds.x, screen.y - self.bounds.y);
        let (r, b) = (x + screen.width, y + screen.height);
        let (w, h) = (self.bounds.width, self.bounds.height);
        let (left, top, right, bottom) = match self.rotation {
            1 => (y, w - r, b, w - x),
            2 => (w - r, h - b, w - x, h - y),
            3 => (h - b, x, h - y, r),
            _ => (x, y, r, b),
        };
        D3D11_BOX {
            left: left as u32,
            top: top as u32,
            right: right as u32,
            bottom: bottom as u32,
            front: 0,
            back: 1,
        }
    }
}

pub(crate) fn intersection(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    ScreenRect::new(
        x,
        y,
        (a.right().min(b.right()) - x).max(0),
        (a.bottom().min(b.bottom()) - y).max(0),
    )
}

pub(crate) fn output_for(
    adapter: &IDXGIAdapter,
    target: ScreenRect,
) -> Option<(IDXGIOutput1, CaptureOutput)> {
    // SAFETY: Enumerates outputs on this adapter and copies their descriptors.
    for output in (0..).map_while(|index| unsafe { adapter.EnumOutputs(index) }.ok()) {
        let Ok(desc) = (unsafe { output.GetDesc() }) else {
            continue;
        };
        let r = desc.DesktopCoordinates;
        let bounds = ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        if !desc.AttachedToDesktop.as_bool() || !contains_center(bounds, target) {
            continue;
        }
        let rotation = match desc.Rotation {
            DXGI_MODE_ROTATION_ROTATE90 => 1,
            DXGI_MODE_ROTATION_ROTATE180 => 2,
            DXGI_MODE_ROTATION_ROTATE270 => 3,
            _ => 0,
        };
        return Some((output.cast().ok()?, CaptureOutput { bounds, rotation }));
    }
    None
}

fn contains_center(bounds: ScreenRect, target: ScreenRect) -> bool {
    bounds.contains(target.x + target.width / 2, target.y + target.height / 2)
}

pub(crate) fn adapter_for_rect(rect: ScreenRect) -> Option<IDXGIAdapter> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.ok()?;
    (0..)
        .map_while(|index| unsafe { factory.EnumAdapters(index) }.ok())
        .find(|adapter| output_for(adapter, rect).is_some())
}

pub(crate) struct SharedCrop {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    mutex: IDXGIKeyedMutex,
    handle: isize,
    pub(crate) size: (u32, u32),
}

impl SharedCrop {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let mut texture = None;
        // SAFETY: Both devices are on the same adapter. Only the cropped GPU texture is shared.
        unsafe {
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    MiscFlags: D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
        }
        let texture = texture.ok_or(E_FAIL)?;
        let mut view = None;
        // SAFETY: The crop has shader-resource access on the capture device.
        unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view))? };
        let mutex = texture.cast()?;
        // SAFETY: The legacy shared handle remains valid for the life of the texture.
        let handle = unsafe { texture.cast::<IDXGIResource>()?.GetSharedHandle()? };
        Ok(Self {
            texture,
            view: view.ok_or(E_FAIL)?,
            mutex,
            handle: handle.0 as isize,
            size,
        })
    }

    pub(crate) fn open(&self, device: &ID3D11Device) -> Result<ID3D11Texture2D> {
        let mut texture = None;
        // SAFETY: The source texture is still owned by this shared crop and uses the same adapter.
        unsafe { device.OpenSharedResource(HANDLE(self.handle as *mut c_void), &mut texture)? };
        texture.ok_or_else(|| E_FAIL.into())
    }
}

pub(crate) struct CropLock<'a>(&'a IDXGIKeyedMutex);

impl<'a> CropLock<'a> {
    pub(crate) fn acquire(mutex: &'a IDXGIKeyedMutex) -> Result<Option<Self>> {
        // SAFETY: The live resource uses key 0 on both devices. Keep wait <= 1 ms so a busy
        // capture worker can never blow the 8.33 ms 120 Hz UI frame budget.
        let status = unsafe { (mutex.vtable().AcquireSync)(mutex.as_raw(), 0, 1) };
        match status.0 {
            0 => Ok(Some(Self(mutex))),
            0x102 => Ok(None), // WAIT_TIMEOUT
            _ => {
                status.ok()?;
                Err(E_FAIL.into())
            }
        }
    }
}

impl Drop for CropLock<'_> {
    fn drop(&mut self) {
        // SAFETY: The guard only exists after AcquireSync actually acquired ownership.
        let _ = unsafe { self.0.ReleaseSync(0) };
    }
}

pub(crate) struct CaptureFrame {
    pub(crate) crop: Arc<SharedCrop>,
    pub(crate) slot: usize,
    pub(crate) region: ScreenRect,
    pub(crate) rotation: u32,
    pub(crate) cursor: ScreenRect,
    pub(crate) serial: u64,
}

#[derive(Default)]
pub(crate) struct DesktopCursor {
    separate: bool,
    shape: Option<(HCURSOR, ScreenRect)>,
}

impl DesktopCursor {
    fn observe(&mut self, info: &DXGI_OUTDUPL_FRAME_INFO) {
        if info.LastMouseUpdateTime != 0 {
            self.separate = info.PointerPosition.Visible.as_bool();
        }
        if info.PointerShapeBufferSize != 0 {
            self.shape = None;
        }
    }

    fn embedded_bounds(&mut self, region: ScreenRect) -> ScreenRect {
        if self.separate {
            return ScreenRect::default();
        }
        let mut info = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: The structure is writable and describes the system cursor in screen pixels.
        if unsafe { GetCursorInfo(&mut info) }.is_err() || info.flags != CURSOR_SHOWING {
            return ScreenRect::default();
        }
        let shape = match self.shape {
            Some((handle, shape)) if handle == info.hCursor => shape,
            _ => {
                let shape = cursor_shape_bounds(info.hCursor);
                self.shape = Some((info.hCursor, shape));
                shape
            }
        };
        let bounds = intersection(
            region,
            ScreenRect::new(
                info.ptScreenPos.x + shape.x,
                info.ptScreenPos.y + shape.y,
                shape.width,
                shape.height,
            ),
        );
        if bounds.is_empty() {
            ScreenRect::default()
        } else {
            bounds
        }
    }
}

fn cursor_shape_bounds(cursor: HCURSOR) -> ScreenRect {
    let mut icon = ICONINFO::default();
    // SAFETY: A cursor is a valid icon handle for GetIconInfo. The returned bitmaps are ours.
    if unsafe { GetIconInfo(HICON(cursor.0), &mut icon) }.is_err() {
        return ScreenRect::new(-48, -48, 96, 96);
    }
    let monochrome = icon.hbmColor.is_invalid();
    let bitmap = if monochrome {
        icon.hbmMask
    } else {
        icon.hbmColor
    };
    let mut size = BITMAP::default();
    // SAFETY: Read only the bitmap descriptor, then release both owned bitmaps.
    let bytes = unsafe {
        let bytes = GetObjectW(
            HGDIOBJ(bitmap.0),
            size_of::<BITMAP>() as i32,
            Some((&raw mut size).cast()),
        );
        for bitmap in [icon.hbmColor, icon.hbmMask] {
            if !bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
            }
        }
        bytes
    };
    if bytes == 0 {
        return ScreenRect::new(-48, -48, 96, 96);
    }
    let height = if monochrome {
        size.bmHeight / 2
    } else {
        size.bmHeight
    };
    // Include one texel on either side to keep bilinear sampling out of the cursor pixels.
    ScreenRect::new(
        -(icon.xHotspot as i32) - 1,
        -(icon.yHotspot as i32) - 1,
        size.bmWidth + 2,
        height + 2,
    )
}

/// Rejects compositor invalidations whose cropped RGB pixels are unchanged.
/// The CPU receives the occlusion predicate status. Pixel data stays on the GPU.
pub(crate) struct CropComparison {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    query: ID3D11Predicate,
    target: Option<((u32, u32), ID3D11RenderTargetView)>,
}

impl CropComparison {
    pub(crate) fn new(device: &ID3D11Device) -> Result<Self> {
        let vs = compile(s!("dock_vertex"), s!("vs_4_0"))?;
        let ps = compile(s!("capture_changed"), s!("ps_4_0"))?;
        let (mut vertex, mut pixel, mut query) = (None, None, None);
        // SAFETY: The shader blobs and query description are valid through creation.
        unsafe {
            device.CreateVertexShader(blob_bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(blob_bytes(&ps), None, Some(&mut pixel))?;
            device.CreatePredicate(
                &D3D11_QUERY_DESC {
                    Query: D3D11_QUERY_OCCLUSION_PREDICATE,
                    MiscFlags: 0,
                },
                Some(&mut query),
            )?;
        }
        Ok(Self {
            vertex: vertex.ok_or(E_FAIL)?,
            pixel: pixel.ok_or(E_FAIL)?,
            query: query.ok_or(E_FAIL)?,
            target: None,
        })
    }

    fn target(
        &mut self,
        device: &ID3D11Device,
        size: (u32, u32),
    ) -> Result<&ID3D11RenderTargetView> {
        if self
            .target
            .as_ref()
            .is_none_or(|(old, _)| old.0 < size.0 || old.1 < size.1)
        {
            // The Dock crop is wider and the popup crop is taller. Retain both capacities
            // so alternating between them never reallocates the comparison target.
            let size = self
                .target
                .as_ref()
                .map_or(size, |(old, _)| (old.0.max(size.0), old.1.max(size.1)));
            let mut texture = None;
            let mut view = None;
            // SAFETY: The reusable one-channel target only backs the native occlusion test.
            unsafe {
                device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: size.0,
                        Height: size.1,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_R8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut texture),
                )?;
                device.CreateRenderTargetView(&texture.ok_or(E_FAIL)?, None, Some(&mut view))?;
            }
            self.target = Some((size, view.ok_or(E_FAIL)?));
        }
        self.target
            .as_ref()
            .map(|(_, view)| view)
            .ok_or_else(|| E_FAIL.into())
    }

    fn changed(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        old: &SharedCrop,
        next: &SharedCrop,
        (width, height): (u32, u32),
    ) -> Result<bool> {
        let target = self.target(device, next.size)?.clone();
        // SAFETY: The capture worker owns the device context and both keyed texture locks.
        // The pixel shader discards equal texels so only differences count toward the predicate.
        unsafe {
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            context.OMSetRenderTargets(Some(&[Some(target)]), None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context
                .PSSetShaderResources(0, Some(&[Some(old.view.clone()), Some(next.view.clone())]));
            context.Begin(&self.query);
            context.Draw(3, 0);
            context.End(&self.query);
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.Flush();
        }
        let mut visible = 0u32;
        for _ in 0..8 {
            // SAFETY: An occlusion predicate writes one four-byte BOOL. No image resource is mapped.
            let status = unsafe {
                (context.vtable().GetData)(
                    context.as_raw(),
                    self.query.as_raw(),
                    (&raw mut visible).cast(),
                    size_of::<u32>() as u32,
                    D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
                )
            };
            if status.0 == 0 {
                return Ok(visible != 0);
            }
            status.ok()?;
            thread::sleep(Duration::from_micros(500));
        }
        // Keep desktop changes visible even if the driver does not complete the query in time.
        Ok(true)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CaptureRequest {
    pub(crate) hwnd: isize,
    pub(crate) generation: u64,
    pub(crate) requested: ScreenRect,
    pub(crate) capacity: (u32, u32),
}

struct CaptureClient {
    request: CaptureRequest,
    frame: Option<CaptureFrame>,
    unread: bool,
}

impl CaptureClient {
    fn new(hwnd: HWND, generation: u64) -> Self {
        Self {
            request: CaptureRequest {
                hwnd: hwnd.0 as isize,
                generation,
                requested: ScreenRect::default(),
                capacity: (0, 0),
            },
            frame: None,
            unread: false,
        }
    }
}

pub(crate) const MAX_CAPTURE_CLIENTS: usize = 8;

pub(crate) struct State {
    clients: [Option<CaptureClient>; MAX_CAPTURE_CLIENTS],
    next_generation: u64,
    pub(crate) refresh_epoch: u64,
    pub(crate) stop: bool,
}

impl State {
    pub(crate) fn requests(&self) -> [Option<CaptureRequest>; MAX_CAPTURE_CLIENTS] {
        self.clients.each_ref().map(|client| {
            client
                .as_ref()
                .map(|client| client.request)
                .filter(|r| !r.requested.is_empty())
        })
    }

    pub(crate) fn client_hwnds(&self) -> [Option<isize>; MAX_CAPTURE_CLIENTS] {
        self.clients
            .each_ref()
            .map(|client| client.as_ref().map(|c| c.request.hwnd))
    }
}

pub(crate) struct Shared {
    pub(crate) state: Mutex<State>,
    wake: Condvar,
    wake_event: Option<Arc<WakeEvent>>,
}

impl Shared {
    fn notify(&self) {
        self.wake.notify_one();
        if let Some(event) = &self.wake_event {
            event.signal();
        }
    }
}

struct CaptureWorker {
    shared: Arc<Shared>,
    backend: CaptureBackend,
    worker: Option<JoinHandle<()>>,
}

/// A second crop can subscribe to the same output while the Dock remains live.
#[derive(Clone)]
pub struct CaptureSource(Arc<CaptureWorker>);

impl CaptureSource {
    pub(crate) fn uses_dwm_visual(&self) -> bool {
        self.0.backend == CaptureBackend::DwmVisual
    }

    pub(crate) fn subscribe(&self, hwnd: HWND) -> Option<DockCapture> {
        let mut state = self.0.shared.state.lock().ok()?;
        if state.stop {
            return None;
        }
        let slot = (1..MAX_CAPTURE_CLIENTS).find(|&i| state.clients[i].is_none())?;
        let generation = state.next_generation;
        state.next_generation = generation.wrapping_add(1);
        state.clients[slot] = Some(CaptureClient::new(hwnd, generation));
        drop(state);
        self.0.shared.notify();
        Some(DockCapture {
            source: self.clone(),
            slot,
            generation,
        })
    }
}

pub(crate) struct DockCapture {
    source: CaptureSource,
    slot: usize,
    generation: u64,
}

impl DockCapture {
    /// Starts the preferred DWM Shared Visual + WGC capture backend when validated for this
    /// Windows build, automatically falling back to DXGI Desktop Duplication if unavailable.
    pub(crate) fn start_preferred(
        hwnd: HWND,
        extra_excluded: &[HWND],
        adapter: IDXGIAdapter,
    ) -> std::io::Result<Self> {
        let (supported, probe_detail) = dwm_visual_capture_supported();
        if supported {
            match Self::start_dwm_visual(hwnd, extra_excluded, adapter.clone()) {
                Ok(capture) => {
                    capture_log(&format!(
                        "capture_select: backend=DWM_SHARED_VISUAL reason={probe_detail}"
                    ));
                    return Ok(capture);
                }
                Err(err) => {
                    capture_log(&format!(
                        "capture_select: backend=DXGI_FALLBACK reason=dwm_start_failed({err}) probe={probe_detail}"
                    ));
                }
            }
        } else {
            capture_log(&format!(
                "capture_select: backend=DXGI_FALLBACK reason={probe_detail}"
            ));
        }
        Self::start(hwnd, adapter)
    }

    pub(crate) fn start_dwm_visual(
        hwnd: HWND,
        extra_excluded: &[HWND],
        adapter: IDXGIAdapter,
    ) -> std::io::Result<Self> {
        let wake_event = Arc::new(
            WakeEvent::new().map_err(|e| std::io::Error::other(format!("WakeEvent: {e}")))?,
        );
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                clients: std::array::from_fn(|i| (i == 0).then(|| CaptureClient::new(hwnd, 0))),
                next_generation: 1,
                refresh_epoch: 0,
                stop: false,
            }),
            wake: Condvar::new(),
            wake_event: Some(Arc::clone(&wake_event)),
        });
        let startup = Arc::new(StartupLatch::new());
        let extra: Vec<isize> = extra_excluded.iter().map(|h| h.0 as isize).collect();
        let thread_state = Arc::clone(&shared);
        let thread_wake = Arc::clone(&wake_event);
        let thread_startup = Arc::clone(&startup);
        let worker = thread::Builder::new()
            .name("mako-dock-dwm-wgc".into())
            .stack_size(512 * 1024)
            .spawn(move || {
                dwm_capture_loop(
                    &adapter,
                    &thread_state,
                    &thread_wake,
                    &extra,
                    &thread_startup,
                )
            })?;
        let handle = Self {
            source: CaptureSource(Arc::new(CaptureWorker {
                shared,
                backend: CaptureBackend::DwmVisual,
                worker: Some(worker),
            })),
            slot: 0,
            generation: 0,
        };
        if let Err(err) = startup.wait() {
            drop(handle);
            return Err(std::io::Error::other(err));
        }
        Ok(handle)
    }

    pub(crate) fn start(hwnd: HWND, adapter: IDXGIAdapter) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                clients: std::array::from_fn(|i| (i == 0).then(|| CaptureClient::new(hwnd, 0))),
                next_generation: 1,
                refresh_epoch: 0,
                stop: false,
            }),
            wake: Condvar::new(),
            wake_event: None,
        });
        let thread_state = Arc::clone(&shared);
        let worker = thread::Builder::new()
            .name("mako-dock-duplication".into())
            .stack_size(128 * 1024)
            .spawn(move || capture_loop(&adapter, &thread_state))?;
        Ok(Self {
            source: CaptureSource(Arc::new(CaptureWorker {
                shared,
                backend: CaptureBackend::DxgiDuplication,
                worker: Some(worker),
            })),
            slot: 0,
            generation: 0,
        })
    }

    pub(crate) fn backend(&self) -> CaptureBackend {
        self.source.0.backend
    }

    pub(crate) fn source(&self) -> CaptureSource {
        self.source.clone()
    }

    pub(crate) fn request_visual_refresh(&self) {
        let shared = &self.source.0.shared;
        if let Ok(mut state) = shared.state.lock() {
            state.refresh_epoch = state.refresh_epoch.wrapping_add(1);
            drop(state);
            shared.notify();
        }
    }

    pub(crate) fn request(&self, region: ScreenRect, capacity: (u32, u32)) {
        let shared = &self.source.0.shared;
        if let Ok(mut state) = shared.state.lock()
            && let Some(client) = &mut state.clients[self.slot]
            && client.request.generation == self.generation
            && (client.request.requested != region || client.request.capacity != capacity)
        {
            client.request.requested = region;
            client.request.capacity = capacity;
            shared.notify();
        }
    }

    pub(crate) fn with_frame<T>(
        &self,
        only_new: bool,
        draw: impl FnOnce(Option<&CaptureFrame>) -> T,
    ) -> Option<T> {
        let mut state = self.source.0.shared.state.lock().ok()?;
        let client = state.clients[self.slot]
            .as_mut()
            .filter(|client| client.request.generation == self.generation)?;
        if only_new && !client.unread {
            return None;
        }
        client.unread = false;
        // Keep the crop pixels and their screen coordinates from the same desktop frame.
        Some(draw(client.frame.as_ref()))
    }
}

impl Drop for DockCapture {
    fn drop(&mut self) {
        let shared = &self.source.0.shared;
        if let Ok(mut state) = shared.state.lock()
            && state.clients[self.slot]
                .as_ref()
                .is_some_and(|c| c.request.generation == self.generation)
        {
            state.clients[self.slot] = None;
            shared.notify();
        }
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.stop = true;
            self.shared.notify();
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Acquired<'a>(&'a IDXGIOutputDuplication);

impl Drop for Acquired<'_> {
    fn drop(&mut self) {
        // SAFETY: An Acquired guard only exists after AcquireNextFrame succeeds.
        let _ = unsafe { self.0.ReleaseFrame() };
    }
}

#[derive(Clone, Copy)]
pub(crate) struct CaptureRegion {
    pub(crate) request: CaptureRequest,
    pub(crate) screen: ScreenRect,
    pub(crate) output: CaptureOutput,
}

impl CaptureRegion {
    pub(crate) fn new(request: CaptureRequest, output: CaptureOutput) -> Option<Self> {
        if !contains_center(output.bounds, request.requested) {
            return None;
        }
        Some(Self {
            request,
            screen: intersection(output.bounds, request.requested),
            output,
        })
    }
}

#[derive(Default)]
pub(crate) struct CropLane {
    crops: [Option<Arc<SharedCrop>>; 2],
    active: usize,
    copied: Option<(u64, ScreenRect, u32)>,
    serial: u64,
}

impl CropLane {
    pub(crate) fn clear_copied(&mut self) {
        self.copied = None;
    }

    pub(crate) fn needs_seed(&self, region: CaptureRegion) -> bool {
        self.copied.is_none_or(|(generation, copied, rotation)| {
            generation != region.request.generation
                || rotation != region.output.rotation
                || intersection(copied, region.screen) != region.screen
        })
    }

    pub(crate) fn update(
        &mut self,
        (device, context): (&ID3D11Device, &ID3D11DeviceContext),
        desktop: &ID3D11Texture2D,
        region: CaptureRegion,
        comparison: &mut CropComparison,
        cursor: Option<&mut DesktopCursor>,
    ) -> Result<Option<CaptureFrame>> {
        let source = region.output.source_box(region.screen);
        let size = (source.right - source.left, source.bottom - source.top);
        let next = 1 - self.active;
        if self.crops[next]
            .as_ref()
            .is_none_or(|c| c.size.0 < size.0 || c.size.1 < size.1)
        {
            let (w, h) = region.request.capacity;
            let (w, h) = if region.output.rotation % 2 == 1 {
                (h, w)
            } else {
                (w, h)
            };
            self.crops[next] = Some(Arc::new(SharedCrop::new(
                device,
                (w.max(size.0), h.max(size.1)),
            )?));
        }
        let crop = self.crops[next].as_ref().ok_or(E_FAIL)?;
        let lock = CropLock::acquire(&crop.mutex)?.ok_or(E_FAIL)?;
        // SAFETY: The source lies inside the acquired DXGI frame and the locked crop holds it.
        unsafe {
            context.CopySubresourceRegion(&crop.texture, 0, 0, 0, 0, desktop, 0, Some(&source));
        }
        let key = (
            region.request.generation,
            region.screen,
            region.output.rotation,
        );
        let pixels_changed = if self.copied == Some(key)
            && let Some(previous) = &self.crops[self.active]
            && let Ok(Some(_read)) = CropLock::acquire(&previous.mutex)
        {
            comparison
                .changed(device, context, previous, crop, size)
                .ok()
        } else {
            None
        };
        let pixels_changed = pixels_changed.unwrap_or_else(|| {
            // SAFETY: Submit the crop before releasing the acquired DXGI texture.
            unsafe { context.Flush() };
            true
        });
        drop(lock);
        if !pixels_changed {
            return Ok(None);
        }
        self.active = next;
        self.copied = Some(key);
        self.serial = self.serial.wrapping_add(1);
        Ok(Some(CaptureFrame {
            crop: Arc::clone(crop),
            slot: next,
            region: region.screen,
            rotation: region.output.rotation,
            cursor: cursor.map_or_else(ScreenRect::default, |c| c.embedded_bounds(region.screen)),
            serial: self.serial,
        }))
    }
}

fn capture_loop(adapter: &IDXGIAdapter, shared: &Shared) {
    let Some((device, context)) = DCompContext::create_hardware(Some(adapter)) else {
        return;
    };
    let Ok(mut comparison) = CropComparison::new(&device) else {
        return;
    };
    let mut session: Option<(IDXGIOutputDuplication, CaptureOutput)> = None;
    let mut lanes: [CropLane; MAX_CAPTURE_CLIENTS] = std::array::from_fn(|_| CropLane::default());
    let mut reseeded = [None; MAX_CAPTURE_CLIENTS];
    let mut dirty = vec![RECT::default(); METADATA_CAPACITY];
    let mut moves = vec![DXGI_OUTDUPL_MOVE_RECT::default(); METADATA_CAPACITY];
    let mut cursor = DesktopCursor::default();

    while let Ok(state) = shared.state.lock() {
        let Ok(state) = shared.wake.wait_while(state, |s| {
            s.requests().iter().all(Option::is_none) && !s.stop
        }) else {
            return;
        };
        if state.stop {
            return;
        }
        let Some(primary) = state.requests().into_iter().flatten().next() else {
            continue;
        };
        drop(state);

        if session
            .as_ref()
            .is_none_or(|(_, out)| !contains_center(out.bounds, primary.requested))
        {
            drop(session.take());
            session = output_for(adapter, primary.requested).and_then(|(output, info)| {
                // SAFETY: This adapter owns the device and the prior output has been released.
                unsafe { output.DuplicateOutput(&device) }
                    .ok()
                    .map(|dup| (dup, info))
            });
            for lane in &mut lanes {
                lane.copied = None;
            }
            cursor = DesktopCursor::default();
        }
        let Some((dup, output)) = &session else {
            retry_wait(shared);
            continue;
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: This worker exclusively owns the output duplication session.
        match unsafe { dup.AcquireNextFrame(ACQUIRE_TIMEOUT_MS, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                // A new crop needs an initial image even if its part of the desktop is still.
                if needs_reseed(shared, *output, &lanes, &mut reseeded) {
                    session = None;
                }
                continue;
            }
            Err(error) => {
                session = None;
                if error.code() != DXGI_ERROR_ACCESS_LOST {
                    retry_wait(shared);
                }
                continue;
            }
        }
        let acquired = Acquired(dup);
        cursor.observe(&info);
        if info.LastPresentTime == 0 {
            if needs_reseed(shared, *output, &lanes, &mut reseeded) {
                drop(acquired);
                session = None;
            }
            continue;
        }
        let Ok(state) = shared.state.lock() else {
            return;
        };
        if state.stop {
            return;
        }
        let requests = state.requests();
        drop(state);
        let Some(desktop) = resource.and_then(|r| r.cast::<ID3D11Texture2D>().ok()) else {
            continue;
        };

        let mut lost_damage = false;
        for (slot, request) in requests.into_iter().enumerate() {
            let Some(region) = request.and_then(|r| CaptureRegion::new(r, *output)) else {
                continue;
            };
            let lane = &mut lanes[slot];
            if !lane.needs_seed(region)
                && !changed(
                    dup,
                    &info,
                    output.source_box(region.screen),
                    &mut dirty,
                    &mut moves,
                )
            {
                continue;
            }
            match lane.update(
                (&device, &context),
                &desktop,
                region,
                &mut comparison,
                Some(&mut cursor),
            ) {
                Ok(Some(frame)) => {
                    reseeded[slot] = None;
                    publish_crop(shared, slot, region.request, frame);
                }
                Ok(None) => {}
                Err(_) => lost_damage = true,
            }
        }
        if lost_damage {
            // A failed crop consumed this frame's damage. Reacquire an initial image.
            drop(acquired);
            session = None;
            retry_wait(shared);
        }
    }
}

fn needs_reseed(
    shared: &Shared,
    output: CaptureOutput,
    lanes: &[CropLane; MAX_CAPTURE_CLIENTS],
    reseeded: &mut [Option<(u64, ScreenRect)>; MAX_CAPTURE_CLIENTS],
) -> bool {
    let Ok(state) = shared.state.lock() else {
        return false;
    };
    let mut restart = false;
    for (slot, request) in state.requests().into_iter().enumerate() {
        if let Some(region) = request.and_then(|r| CaptureRegion::new(r, output)) {
            let key = Some((region.request.generation, region.screen));
            if reseeded[slot] != key && lanes[slot].needs_seed(region) {
                reseeded[slot] = key;
                restart = true;
            }
        }
    }
    restart
}

pub(crate) fn publish_crop(
    shared: &Shared,
    slot: usize,
    request: CaptureRequest,
    frame: CaptureFrame,
) {
    let Ok(mut state) = shared.state.lock() else {
        return;
    };
    let Some(client) = &mut state.clients[slot] else {
        return;
    };
    if client.request.generation != request.generation {
        return;
    }
    client.frame = Some(frame);
    if !client.unread {
        client.unread = true;
        // SAFETY: The client's capture handle unregisters before its HWND is destroyed.
        if unsafe {
            PostMessageW(
                Some(HWND(request.hwnd as *mut c_void)),
                WM_APP_LIVE_FRAME,
                WPARAM(0),
                LPARAM(0),
            )
        }
        .is_err()
        {
            state.clients[slot] = None;
        }
    }
}

fn retry_wait(shared: &Shared) {
    if let Ok(state) = shared.state.lock() {
        let _ = shared
            .wake
            .wait_timeout_while(state, Duration::from_millis(250), |s| !s.stop);
    }
}

fn changed(
    dup: &IDXGIOutputDuplication,
    info: &DXGI_OUTDUPL_FRAME_INFO,
    region: D3D11_BOX,
    dirty: &mut [RECT],
    moves: &mut [DXGI_OUTDUPL_MOVE_RECT],
) -> bool {
    if info.TotalMetadataBufferSize == 0 {
        return unlisted_desktop_damage(info);
    }
    let mut bytes = 0;
    // SAFETY: Each buffer is preallocated and its length is passed in bytes.
    let move_result =
        unsafe { dup.GetFrameMoveRects(size_of_val(moves) as u32, moves.as_mut_ptr(), &mut bytes) };
    let Some(moves) = moves.get(..bytes as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()) else {
        return true;
    };
    if move_result.is_err() || moves.iter().any(|m| move_touches_crop(region, m)) {
        return true;
    }
    let had_moves = !moves.is_empty();
    bytes = 0;
    let dirty_result = unsafe {
        dup.GetFrameDirtyRects(size_of_val(dirty) as u32, dirty.as_mut_ptr(), &mut bytes)
    };
    // If the preallocated metadata buffer is exceeded, conservatively refresh the crop.
    dirty_result.is_err()
        || (bytes == 0 && !had_moves && unlisted_desktop_damage(info))
        || dirty
            .get(..bytes as usize / size_of::<RECT>())
            .is_none_or(|entries| entries.iter().copied().any(|rect| overlaps(region, rect)))
}

fn unlisted_desktop_damage(info: &DXGI_OUTDUPL_FRAME_INFO) -> bool {
    info.LastPresentTime != 0 && info.LastMouseUpdateTime == 0
}

fn overlaps(region: D3D11_BOX, rect: RECT) -> bool {
    rect.left < region.right as i32
        && rect.right > region.left as i32
        && rect.top < region.bottom as i32
        && rect.bottom > region.top as i32
}

fn move_touches_crop(region: D3D11_BOX, movement: &DXGI_OUTDUPL_MOVE_RECT) -> bool {
    let destination = movement.DestinationRect;
    let point = movement.SourcePoint;
    let source = RECT {
        left: point.x,
        top: point.y,
        right: point.x + (destination.right - destination.left),
        bottom: point.y + (destination.bottom - destination.top),
    };
    overlaps(region, destination) || overlaps(region, source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mouse_updates_without_dirty_regions_do_not_count_as_desktop_damage() {
        let mut info = DXGI_OUTDUPL_FRAME_INFO {
            LastMouseUpdateTime: 1,
            PointerShapeBufferSize: 64,
            ..Default::default()
        };
        assert!(!unlisted_desktop_damage(&info));
        info.LastPresentTime = 2;
        assert!(!unlisted_desktop_damage(&info));
        info.LastMouseUpdateTime = 0;
        assert!(unlisted_desktop_damage(&info));
    }
    use windows::Win32::Foundation::POINT;

    #[test]
    fn moving_out_of_the_crop_is_relevant_even_when_the_destination_is_elsewhere() {
        let crop = D3D11_BOX {
            left: 260,
            top: 620,
            right: 700,
            bottom: 700,
            front: 0,
            back: 1,
        };
        let destination = RECT {
            left: 300,
            top: 400,
            right: 500,
            bottom: 480,
        };
        let movement = DXGI_OUTDUPL_MOVE_RECT {
            SourcePoint: POINT { x: 300, y: 630 },
            DestinationRect: destination,
        };
        assert!(!overlaps(crop, destination));
        assert!(move_touches_crop(crop, &movement));
        let elsewhere = DXGI_OUTDUPL_MOVE_RECT {
            SourcePoint: POINT { x: 310, y: 280 },
            ..movement
        };
        assert!(!move_touches_crop(crop, &elsewhere));
    }

    #[test]
    fn crop_coordinates_are_clipped_and_rotated_in_the_duplication_texture() {
        let bounds = ScreenRect::new(-800, 100, 800, 600);
        let dock = ScreenRect::new(-850, 600, 180, 120);
        let crop = intersection(bounds, dock);
        assert_eq!(crop, ScreenRect::new(-800, 600, 130, 100));

        for (rotation, expected) in [
            (0, [0, 500, 130, 600]),
            (1, [500, 670, 600, 800]),
            (2, [670, 0, 800, 100]),
            (3, [0, 0, 100, 130]),
        ] {
            let source = CaptureOutput { bounds, rotation }.source_box(crop);
            assert_eq!(
                [source.left, source.top, source.right, source.bottom],
                expected
            );
        }
    }
}

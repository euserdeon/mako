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
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{Interface, Result, s};

use crate::dcomp::DCompContext;
use crate::dock_glass::{blob_bytes, compile};
use crate::live_backdrop::WM_APP_LIVE_FRAME;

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

fn output_for(adapter: &IDXGIAdapter, target: ScreenRect) -> Option<(IDXGIOutput1, CaptureOutput)> {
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
        // SAFETY: The live resource uses key 0 on both devices. Check the raw HRESULT
        // because WAIT_TIMEOUT is also a nonnegative value on this API.
        let status = unsafe { (mutex.vtable().AcquireSync)(mutex.as_raw(), 0, 8) };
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
}

/// Rejects compositor invalidations whose cropped RGB pixels are unchanged.
/// The CPU receives the occlusion predicate status. Pixel data stays on the GPU.
struct CropComparison {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    query: ID3D11Predicate,
    target: Option<((u32, u32), ID3D11RenderTargetView)>,
}

impl CropComparison {
    fn new(device: &ID3D11Device) -> Result<Self> {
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

#[derive(Default)]
struct State {
    requested: ScreenRect,
    capacity: (u32, u32),
    frame: Option<CaptureFrame>,
    unread: bool,
    stop: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

pub(crate) struct DockCapture {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl DockCapture {
    pub(crate) fn start(hwnd: HWND, adapter: IDXGIAdapter) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            wake: Condvar::new(),
        });
        let thread_state = Arc::clone(&shared);
        let hwnd = hwnd.0 as isize;
        let worker = thread::Builder::new()
            .name("mako-dock-duplication".into())
            .stack_size(128 * 1024)
            .spawn(move || capture_loop(hwnd, &adapter, &thread_state))?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub(crate) fn request(&self, region: ScreenRect, capacity: (u32, u32)) {
        if let Ok(mut state) = self.shared.state.lock()
            && (state.requested != region || state.capacity != capacity)
        {
            state.requested = region;
            state.capacity = capacity;
            self.shared.wake.notify_one();
        }
    }

    pub(crate) fn with_frame<T>(
        &self,
        only_new: bool,
        draw: impl FnOnce(Option<&CaptureFrame>) -> T,
    ) -> Option<T> {
        let mut state = self.shared.state.lock().ok()?;
        if only_new && !state.unread {
            return None;
        }
        state.unread = false;
        // Keep the crop pixels and their screen coordinates from the same desktop frame.
        Some(draw(state.frame.as_ref()))
    }
}

impl Drop for DockCapture {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.stop = true;
            state.frame = None;
            self.shared.wake.notify_one();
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

fn capture_loop(hwnd: isize, adapter: &IDXGIAdapter, shared: &Shared) {
    let Some((device, context)) = DCompContext::create_hardware(Some(adapter)) else {
        return;
    };
    let Ok(mut comparison) = CropComparison::new(&device) else {
        return;
    };
    let mut session: Option<(IDXGIOutputDuplication, CaptureOutput)> = None;
    let mut crops: [Option<Arc<SharedCrop>>; 2] = [None, None];
    let mut active = 0;
    let mut copied = ScreenRect::default();
    let mut copied_rotation = 0;
    let mut seeded = false;
    let mut reseeded_for = ScreenRect::default();
    let mut dirty = vec![RECT::default(); METADATA_CAPACITY];
    let mut moves = vec![DXGI_OUTDUPL_MOVE_RECT::default(); METADATA_CAPACITY];

    while let Ok(state) = shared.state.lock() {
        let Ok(state) = shared
            .wake
            .wait_while(state, |s| s.requested.is_empty() && !s.stop)
        else {
            return;
        };
        if state.stop {
            return;
        }
        let requested = state.requested;
        drop(state);

        if session
            .as_ref()
            .is_none_or(|(_, out)| !contains_center(out.bounds, requested))
        {
            session = output_for(adapter, requested).and_then(|(output, info)| {
                // SAFETY: The output was enumerated from this device's adapter.
                unsafe { output.DuplicateOutput(&device) }
                    .ok()
                    .map(|dup| (dup, info))
            });
            seeded = false;
        }
        let Some((dup, output)) = &session else {
            retry_wait(shared);
            continue;
        };
        let region = intersection(output.bounds, requested);
        let needs_seed = !seeded || intersection(copied, region) != region;
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // SAFETY: This thread exclusively owns the duplication session.
        match unsafe { dup.AcquireNextFrame(ACQUIRE_TIMEOUT_MS, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                // A resize can expose texels outside the cached crop on a static desktop.
                // A fresh duplication session supplies an initial image in that case.
                if needs_seed && reseeded_for != region {
                    reseeded_for = region;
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
        let Ok(state) = shared.state.lock() else {
            return;
        };
        if state.stop {
            return;
        }
        let (requested, capacity) = (state.requested, state.capacity);
        drop(state);
        if !contains_center(output.bounds, requested) {
            continue;
        }
        // Layout may have changed while AcquireNextFrame was blocked.
        let region = intersection(output.bounds, requested);
        let source = output.source_box(region);
        let needs_seed = !seeded || intersection(copied, region) != region;
        if !needs_seed && !changed(dup, &info, source, &mut dirty, &mut moves) {
            continue;
        }
        let Some(desktop) = resource.and_then(|resource| resource.cast::<ID3D11Texture2D>().ok())
        else {
            continue;
        };
        let size = (source.right - source.left, source.bottom - source.top);
        let next = 1 - active;
        if crops[next]
            .as_ref()
            .is_none_or(|crop| crop.size.0 < size.0 || crop.size.1 < size.1)
        {
            let (w, h) = capacity;
            let (w, h) = if output.rotation % 2 == 1 {
                (h, w)
            } else {
                (w, h)
            };
            let Ok(texture) = SharedCrop::new(&device, (w.max(size.0), h.max(size.1))) else {
                continue;
            };
            crops[next] = Some(Arc::new(texture));
        }
        let Some(crop) = &crops[next] else { continue };
        let Ok(Some(lock)) = CropLock::acquire(&crop.mutex) else {
            // The pending desktop damage has already been consumed by DXGI. A fresh
            // duplication seeds the crop again even if this was the last desktop frame.
            drop(acquired);
            session = None;
            retry_wait(shared);
            continue;
        };
        // SAFETY: The region is clipped to the acquired DXGI surface and the shared
        // destination has room for it. All duplication and copy commands are on this device.
        unsafe {
            context.CopySubresourceRegion(&crop.texture, 0, 0, 0, 0, &desktop, 0, Some(&source));
        }
        let comparison_result = if seeded
            && region == copied
            && output.rotation == copied_rotation
            && let Some(previous) = &crops[active]
            && let Ok(Some(_read)) = CropLock::acquire(&previous.mutex)
        {
            comparison
                .changed(&device, &context, previous, crop, size)
                .ok()
        } else {
            None
        };
        let pixels_changed = comparison_result.unwrap_or_else(|| {
            // SAFETY: Submit the crop before releasing the acquired DXGI texture.
            unsafe { context.Flush() };
            true
        });
        drop(lock);
        if !pixels_changed {
            continue;
        }
        active = next;
        copied = region;
        copied_rotation = output.rotation;
        seeded = true;
        reseeded_for = ScreenRect::default();
        let Ok(mut state) = shared.state.lock() else {
            return;
        };
        if state.stop {
            return;
        }
        state.frame = Some(CaptureFrame {
            crop: Arc::clone(crop),
            slot: active,
            region,
            rotation: output.rotation,
        });
        if !state.unread {
            state.unread = true;
            // SAFETY: The Dock destroys its HWND after stopping and joining this worker.
            if unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut c_void)),
                    WM_APP_LIVE_FRAME,
                    WPARAM(0),
                    LPARAM(0),
                )
            }
            .is_err()
            {
                return;
            }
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
        // A pointer-only frame has neither desktop time nor accumulated desktop frames.
        return info.LastPresentTime != 0 || info.AccumulatedFrames != 0;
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
        || (bytes == 0 && !had_moves && info.LastPresentTime != 0)
        || dirty
            .get(..bytes as usize / size_of::<RECT>())
            .is_none_or(|entries| entries.iter().copied().any(|rect| overlaps(region, rect)))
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

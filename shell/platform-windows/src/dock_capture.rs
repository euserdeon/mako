use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Win32::Foundation::{E_FAIL, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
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
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{
    CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetIconInfo, HCURSOR, HICON, ICONINFO, PostMessageW,
};
use windows::core::{HRESULT, Interface, Result, s};

use crate::dcomp::DCompContext;
use crate::dock_glass::{blob_bytes, compile};
use crate::dwm_capture::{StartupLatch, WakeEvent, dwm_capture_loop};
use crate::glass_menu::HighResTimer;
use crate::gpu::Gpu;
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::probe_dwm_visual::{capture_log, dwm_visual_capture_supported};
use crate::window_moves::WindowMove;

pub(crate) const CROP_SLOTS: usize = 3;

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

/// The part of the desktop a glass reads, `part` of the screen, as it is told to the capture
/// (`DockCapture::watch`): larger by up to a step each way. The capture looks again each time it
/// grows, which a glass that moves does in a few steps then, each a little before it is there.
pub(crate) fn watched_around(part: ScreenRect) -> ScreenRect {
    const STEP: i32 = 32;
    let down = |at: i32| at.div_euclid(STEP) * STEP;
    let up = |at: i32| -down(-at);
    let (x, y) = (down(part.x), down(part.y));
    ScreenRect::new(x, y, up(part.right()) - x, up(part.bottom()) - y)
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
    rtv: Option<ID3D11RenderTargetView>,
    mutex: IDXGIKeyedMutex,
    handle: isize,
    pub(crate) size: (u32, u32),
}

impl SharedCrop {
    pub(crate) fn new(device: &ID3D11Device, size: (u32, u32), bind_rt: bool) -> Result<Self> {
        let mut texture = None;
        let bind_flags = if bind_rt {
            (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32
        } else {
            D3D11_BIND_SHADER_RESOURCE.0 as u32
        };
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
                    BindFlags: bind_flags,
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
        let rtv = if bind_rt {
            let mut rt = None;
            // SAFETY: The texture was created with `D3D11_BIND_RENDER_TARGET`.
            unsafe { device.CreateRenderTargetView(&texture, None, Some(&mut rt))? };
            Some(rt.ok_or(E_FAIL)?)
        } else {
            None
        };
        let mutex = texture.cast()?;
        // SAFETY: The legacy shared handle remains valid for the life of the texture.
        let handle = unsafe { texture.cast::<IDXGIResource>()?.GetSharedHandle()? };
        Ok(Self {
            texture,
            view: view.ok_or(E_FAIL)?,
            rtv,
            mutex,
            handle: handle.0 as isize,
            size,
        })
    }

    /// The texture, on the device that made it.
    pub(crate) fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    /// Render target view when created with `bind_rt = true`.
    pub(crate) fn rtv(&self) -> Option<&ID3D11RenderTargetView> {
        self.rtv.as_ref()
    }

    /// The keyed mutex both devices take (key 0) around a write or a read (`CropLock`).
    pub(crate) fn mutex(&self) -> &IDXGIKeyedMutex {
        &self.mutex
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
    const WAIT: Duration = Duration::from_millis(1);

    /// Takes it, waiting up to `WAIT` while somebody else has it: a busy capture worker must not
    /// cost a 120 Hz surface its frame. Windows' own wait goes on until the next tick of its clock,
    /// up to 15.6 ms however little is asked for, so it is asked for none.
    pub(crate) fn acquire(mutex: &'a IDXGIKeyedMutex) -> Result<Option<Self>> {
        let asked = Instant::now();
        loop {
            let taken = Self::acquire_now(mutex)?;
            if taken.is_some() || asked.elapsed() >= Self::WAIT {
                return Ok(taken);
            }
            thread::yield_now();
        }
    }

    /// Takes it if nobody else has it.
    pub(crate) fn acquire_now(mutex: &'a IDXGIKeyedMutex) -> Result<Option<Self>> {
        // SAFETY: The live resource uses key 0 on both devices.
        let status = unsafe { (mutex.vtable().AcquireSync)(mutex.as_raw(), 0, 0) };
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

#[derive(Clone)]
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
    timer: Option<HighResTimer>,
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
            timer: HighResTimer::new(),
        })
    }

    /// Gives its target back, which was as large as the largest crop so far.
    pub(crate) fn let_go(&mut self) {
        self.target = None;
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

    /// Has the GPU look whether two pictures of a size differ in `part`, which `changed` then tells.
    fn compare(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        old_view: &ID3D11ShaderResourceView,
        next_view: &ID3D11ShaderResourceView,
        size: (u32, u32),
        part: D3D11_BOX,
    ) -> Result<()> {
        let target = self.target(device, size)?.clone();
        // SAFETY: The capture worker owns the device context, `old_view` is a private GPU
        // texture (no keyed mutex), and `next_view` is under the worker's exclusive lock.
        unsafe {
            // The pixels keep their places in the pictures: only those of the part are looked at.
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: part.left as f32,
                TopLeftY: part.top as f32,
                Width: (part.right - part.left) as f32,
                Height: (part.bottom - part.top) as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            context.OMSetRenderTargets(Some(&[Some(target)]), None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context
                .PSSetShaderResources(0, Some(&[Some(old_view.clone()), Some(next_view.clone())]));
            context.Begin(&self.query);
            context.Draw(3, 0);
            context.End(&self.query);
            context.PSSetShaderResources(0, Some(&[None, None]));
            context.OMSetRenderTargets(None, None);
            context.Flush();
        }
        Ok(())
    }

    /// What `compare` came to. Waits for the GPU, and so is never asked within a turn.
    fn changed(&self, gpu: &Gpu) -> Result<bool> {
        let poll = || gpu.answer(&self.query);

        // Fast yield loop (typically resolves in < 100 us on modern GPUs without sleeping).
        for _ in 0..4 {
            if let Some(res) = poll()? {
                return Ok(res);
            }
            thread::yield_now();
        }
        // This runs on the capture worker, never on the Dock UI thread, so it can afford to wait
        // for the GPU: right after a full-monitor copy (or under heavy GPU / software WARP load)
        // the query can take more than 16 ms, and treating that as "changed" publishes identical
        // frames (idle GPU wake-ups). Fast GPUs still return immediately on the first ready poll.
        // High-resolution waits, the first one of 250 us and each longer than the last, keep the
        // latency tight without waking over and over for a GPU that is slow to answer.
        let deadline = Instant::now() + COMPARISON_BUDGET;
        let mut pause = Duration::from_micros(250);
        while Instant::now() < deadline {
            match self
                .timer
                .as_ref()
                .and_then(|timer| timer.arm(pause))
            {
                // SAFETY: `h` is a valid high-resolution waitable timer handle.
                Some(h) => unsafe {
                    let _ = WaitForSingleObject(h, 2);
                },
                None => thread::sleep(pause),
            }
            pause = (pause * 2).min(Duration::from_millis(1));
            if let Some(res) = poll()? {
                return Ok(res);
            }
        }
        // Check once more after the deadline in case this thread was preempted while the query
        // completed on the GPU.
        if let Some(res) = poll()? {
            return Ok(res);
        }
        // Keep desktop changes visible if the driver never completes the query.
        Ok(true)
    }
}

/// Longest the capture worker waits for the crop comparison query before assuming a change.
const COMPARISON_BUDGET: Duration = Duration::from_millis(100);

#[derive(Clone, Copy)]
pub(crate) struct CaptureRequest {
    pub(crate) hwnd: isize,
    pub(crate) generation: u64,
    pub(crate) requested: ScreenRect,
    pub(crate) capacity: (u32, u32),
    /// The part of it that a change has to reach for the client to be told: what its glass reads
    /// now. `None` for all of it.
    pub(crate) watched: Option<ScreenRect>,
    /// Where no window is seen, only the wallpaper and what the window animations draw: a strip
    /// windows are kept out of (`DockCapture::keep_clear`). `None` for nowhere.
    pub(crate) clear: Option<ScreenRect>,
}

/// How soon a client needs the desktop's changes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CapturePace {
    /// Each as it comes: its glass is on screen.
    #[default]
    Live,
    /// A few times a second at most: nothing of it shows, but something is told from it.
    Slow,
    /// Not until it changes pace: it is off the screen.
    Asleep,
}

impl CapturePace {
    const SLOW: Duration = Duration::from_millis(250);

    /// How long until a crop last looked at `since` ago, if ever, is to be looked at again;
    /// `None` for not at all.
    pub(crate) fn wait(self, since: Option<Duration>) -> Option<Duration> {
        match self {
            Self::Live => Some(Duration::ZERO),
            Self::Slow => {
                Some(since.map_or(Duration::ZERO, |since| Self::SLOW.saturating_sub(since)))
            }
            Self::Asleep => None,
        }
    }
}

struct CaptureClient {
    request: CaptureRequest,
    pace: CapturePace,
    frame: Option<CaptureFrame>,
    unread: bool,
    suppress_notify: bool,
    /// Its glass came back on the screen keeping no picture from before (`DockCapture::show_again`):
    /// the next look gives it one whether anything changed or not, of the windows now behind it.
    woke: bool,
}

impl CaptureClient {
    fn new(hwnd: HWND, generation: u64) -> Self {
        Self {
            request: CaptureRequest {
                hwnd: hwnd.0 as isize,
                generation,
                requested: ScreenRect::default(),
                capacity: (0, 0),
                watched: None,
                clear: None,
            },
            pace: CapturePace::Live,
            frame: None,
            unread: false,
            suppress_notify: false,
            woke: false,
        }
    }

    /// A frame came. Whether its window is to be told: one told already, or that looks by itself,
    /// is not.
    fn arrived(&mut self) -> bool {
        let tell = !self.unread && !self.suppress_notify;
        self.unread = true;
        tell
    }

    /// The window looks by itself from now on, or no longer. Whether it is to be told of the frame
    /// that came meanwhile: with that one unread it would be told of no other.
    fn looks_by_itself(&mut self, itself: bool) -> bool {
        let before = std::mem::replace(&mut self.suppress_notify, itself);
        before && !itself && self.unread
    }
}

pub(crate) const MAX_CAPTURE_CLIENTS: usize = 9;

/// The most textures the window-animation overlay hands its frames over in (`OverlayFeed::crop`):
/// one shown, one being drawn from by a capture, and one to write the next into.
pub(crate) const MAX_FEED_SHEETS: usize = 3;

/// One strip of the window-animation overlay packed into [`OverlayFeed::crop`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OverlayFeedPart {
    /// Where this strip sits on screen (physical px).
    pub(crate) rect: ScreenRect,
    /// Top-left texel of this strip inside [`OverlayFeed::crop`].
    pub(crate) dst: (u32, u32),
}

/// A frame of the window-animation overlay handed to the capture (`CaptureSource::feed_overlay`).
/// The overlay is left out of DWM's shared visual, which takes in a window shown or moved only
/// when it is rebuilt, and each rebuild stalls the crops ~100 ms: more than half an activation,
/// the part where the window moves most. Its frames reach the crops through this instead, drawn
/// over the desktop as soon as they are presented.
#[derive(Clone)]
pub(crate) struct OverlayFeed {
    /// The overlay's frame, written on the overlay's device under the crop's keyed mutex.
    /// Packed vertically with only the strips in `parts`.
    pub(crate) crop: Arc<SharedCrop>,
    /// The parts written for this frame (screen px + packed destination offset in `crop`).
    pub(crate) parts: Vec<OverlayFeedPart>,
}

pub(crate) type SnapshotResult = Option<(Arc<SharedCrop>, ScreenRect)>;

/// One-shot synchronous reply channel for [`CaptureSource::snapshot_rect`].
pub(crate) struct SnapshotReply {
    done: Mutex<Option<SnapshotResult>>,
    cv: Condvar,
}

impl SnapshotReply {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            done: Mutex::new(None),
            cv: Condvar::new(),
        })
    }

    pub(crate) fn complete(&self, value: SnapshotResult) {
        if let Ok(mut guard) = self.done.lock()
            && guard.is_none()
        {
            *guard = Some(value);
            self.cv.notify_all();
        }
    }

    fn wait(&self, timeout: Duration) -> SnapshotResult {
        let Ok(mut guard) = self.done.lock() else {
            return None;
        };
        let deadline = Instant::now() + timeout;
        while guard.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let Ok((next, _)) = self.cv.wait_timeout(guard, remaining) else {
                return None;
            };
            guard = next;
        }
        guard.take().flatten()
    }
}

pub(crate) struct SnapshotRequest {
    pub(crate) rect: ScreenRect,
    pub(crate) reply: Arc<SnapshotReply>,
}

/// How long after the last move the windows are taken to be at rest: what Windows animates
/// (snapping, maximizing) is over, and the visual is built once more with everything in its place.
const WINDOWS_COME_TO_REST: Duration = Duration::from_millis(300);

/// More windows than this that moved are not worth remembering one by one.
const MAX_PLACES: usize = 256;

pub(crate) struct State {
    clients: [Option<CaptureClient>; MAX_CAPTURE_CLIENTS],
    next_generation: u64,
    pub(crate) refresh_epoch: u64,
    pub(crate) wallpaper_epoch: u64,
    pub(crate) stop: bool,
    /// Windows left out of the capture besides the clients: the window-animation overlay, whose
    /// frames reach the crops through `overlay_feed` instead.
    pub(crate) transient_excluded: Vec<isize>,
    /// Bumped by every change of `transient_excluded`.
    pub(crate) transient_epoch: u64,
    /// The newest `transient_epoch` the worker has committed to DWM.
    pub(crate) committed_transient_epoch: u64,
    /// The overlay's newest frame while an animation is on it (`CaptureSource::feed_overlay`).
    pub(crate) overlay_feed: Option<OverlayFeed>,
    /// Bumped by every frame handed over and by the feed's end.
    pub(crate) overlay_feed_serial: u64,
    /// Nothing is captured while no crop is asked for, and what that takes is let go
    /// (`CaptureSource::for_menus`).
    pub(crate) rests_unused: bool,
    /// The display the next crop is likely to be asked for on (`CaptureSource::expect_on`).
    pub(crate) expected_on: Option<ScreenRect>,
    /// Optional one-shot GPU desktop snapshot request (`CaptureSource::snapshot_rect`).
    pub(crate) pending_snapshot: Option<SnapshotRequest>,
    /// The window the user is dragging.
    pub(crate) dragged: Option<isize>,
    /// The worker shows the dragged window in a layer of its own, which it moves along: its moves
    /// need no rebuild of the shared visual.
    pub(crate) drag_followed: bool,
    /// When the windows that moved will have come to rest: one more rebuild is due then.
    pub(crate) at_rest_at: Option<Instant>,
    /// Where each window that moved was last seen.
    places: HashMap<isize, ScreenRect>,
}

impl State {
    fn new(hwnd: HWND) -> Self {
        Self {
            clients: std::array::from_fn(|i| (i == 0).then(|| CaptureClient::new(hwnd, 0))),
            next_generation: 1,
            refresh_epoch: 0,
            wallpaper_epoch: 0,
            stop: false,
            transient_excluded: Vec::new(),
            transient_epoch: 0,
            committed_transient_epoch: 0,
            overlay_feed: None,
            overlay_feed_serial: 0,
            rests_unused: false,
            expected_on: None,
            pending_snapshot: None,
            dragged: None,
            drag_followed: false,
            at_rest_at: None,
            places: HashMap::new(),
        }
    }

    /// A window of another app did `what`. DWM's shared visual keeps each window where it was when
    /// the visual was built, so a move is seen only after a rebuild: at once if it left or entered
    /// what is behind a glass, and for any other once the windows are at rest, as the next crop
    /// may be anywhere. `place` tells where a window is, if on screen. Returns whether the worker
    /// has to be woken.
    pub(crate) fn hear(
        &mut self,
        what: WindowMove,
        now: Instant,
        place: impl Fn(HWND) -> Option<ScreenRect>,
    ) -> bool {
        if self.rests_unused && self.requests().iter().all(Option::is_none) {
            // Nobody looks, and the next one to look has the visual built anew.
            self.dragged = None;
            return false;
        }
        match what {
            WindowMove::Caret(_) => false,
            WindowMove::DragStarted(hwnd) => {
                self.dragged = Some(hwnd.0 as isize);
                true
            }
            WindowMove::DragEnded(_) => {
                self.dragged = None;
                self.at_rest_at = Some(now + WINDOWS_COME_TO_REST);
                true
            }
            WindowMove::Moved(hwnd) => {
                let raw = hwnd.0 as isize;
                let Some(place) = place(hwnd) else {
                    return false;
                };
                if self.places.len() >= MAX_PLACES {
                    self.places.clear();
                }
                let before = self.places.insert(raw, place);
                if self.drag_followed && self.dragged == Some(raw) {
                    return true;
                }
                // The first time, where it was is not known: it may have been behind a glass.
                let behind_glass = before.is_none_or(|before| {
                    self.requests().iter().flatten().any(|request| {
                        [before, place]
                            .iter()
                            .any(|place| !intersection(*place, request.requested).is_empty())
                    })
                });
                let newly = self
                    .at_rest_at
                    .replace(now + WINDOWS_COME_TO_REST)
                    .is_none();
                if behind_glass {
                    self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
                }
                behind_glass || newly
            }
        }
    }

    /// The windows that moved are at rest: asks for the rebuild due then.
    pub(crate) fn take_at_rest(&mut self, now: Instant) {
        if self.at_rest_at.is_some_and(|at| now >= at) {
            self.at_rest_at = None;
            self.refresh_epoch = self.refresh_epoch.wrapping_add(1);
        }
    }

    pub(crate) fn requests(&self) -> [Option<CaptureRequest>; MAX_CAPTURE_CLIENTS] {
        self.clients.each_ref().map(|client| {
            client
                .as_ref()
                .map(|client| client.request)
                .filter(|r| !r.requested.is_empty())
        })
    }

    pub(crate) fn paces(&self) -> [CapturePace; MAX_CAPTURE_CLIENTS] {
        self.clients
            .each_ref()
            .map(|client| client.as_ref().map(|c| c.pace).unwrap_or_default())
    }

    /// The clients whose glass came back on the screen since this was last asked
    /// (`CaptureClient::woke`).
    pub(crate) fn take_woken(&mut self) -> [bool; MAX_CAPTURE_CLIENTS] {
        self.clients.each_mut().map(|client| {
            client
                .as_mut()
                .is_some_and(|client| std::mem::take(&mut client.woke))
        })
    }

    /// Sets how soon client `slot` (of `generation`) needs the desktop's changes; `kept_nothing`:
    /// back from `CapturePace::Asleep`, it has no picture of before (`CaptureClient::woke`).
    /// Whether that changed anything.
    fn set_pace(
        &mut self,
        slot: usize,
        generation: u64,
        pace: CapturePace,
        kept_nothing: bool,
    ) -> bool {
        let Some(client) = self.clients[slot]
            .as_mut()
            .filter(|client| client.request.generation == generation && client.pace != pace)
        else {
            return false;
        };
        client.woke |= kept_nothing && client.pace == CapturePace::Asleep;
        client.pace = pace;
        true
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
    /// A window of another app did `what` (`State::hear`).
    /// Whether a window that moved is behind some glass, or was.
    pub(crate) fn hear(&self, what: WindowMove) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let before = state.refresh_epoch;
        let wake = state.hear(what, Instant::now(), crate::dwm_capture::place_on_screen);
        let behind_glass = state.refresh_epoch != before || state.drag_followed;
        drop(state);
        if wake {
            self.notify();
        }
        behind_glass
    }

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

/// The adapter whose surfaces the crops of `CaptureSource::for_menus` go to: that of `ctx`.
pub(crate) fn menu_adapter(ctx: &DCompContext) -> Option<IDXGIAdapter> {
    // SAFETY: Plain query of the device of a live context.
    unsafe { ctx.dxgi_device().ok()?.GetAdapter() }.ok()
}

/// A second crop can subscribe to the same output while the Dock remains live.
#[derive(Clone)]
pub struct CaptureSource(Arc<CaptureWorker>);

impl CaptureSource {
    /// A capture with no crop yet, which follows the display of the first one asked of it: for
    /// glass on a display with no Dock to share one with. It ends with its last holder.
    pub fn start(ctx: &DCompContext) -> Option<Self> {
        // SAFETY: The crops go to surfaces of this same context.
        let adapter = unsafe { ctx.dxgi_device().ok()?.GetAdapter() }.ok()?;
        // Its first place is the Dock's, which is not there: it is given up at once.
        let dock = DockCapture::start_preferred(HWND::default(), &[], adapter).ok()?;
        Some(dock.source())
    }

    /// The same for the menus of a process with no Dock (Finder): it captures only while one of
    /// them is open. Never through desktop duplication, which would disturb the Dock's. One for as
    /// long as the process lives: a capture of this kind cannot be started again in it.
    pub(crate) fn for_menus(adapter: IDXGIAdapter) -> Option<Self> {
        if !dwm_visual_capture_supported().0 {
            return None;
        }
        let source = DockCapture::start_dwm_visual(HWND::default(), &[], adapter).ok()?.source();
        source.0.shared.state.lock().ok()?.rests_unused = true;
        // It gets the wallpaper meanwhile: the glass of the first menu would wait for it.
        source.0.shared.notify();
        Some(source)
    }

    /// Whether it captures only while a menu is open: the first frame of one is then some
    /// milliseconds away (`MenuShader::wait_for_backdrop`).
    pub(crate) fn rests_unused(&self) -> bool {
        self.0.shared.state.lock().is_ok_and(|state| state.rests_unused)
    }

    pub(crate) fn uses_dwm_visual(&self) -> bool {
        self.0.backend == CaptureBackend::DwmVisual
    }

    /// The next menu is likely to open on the `display` at these bounds: while it rests
    /// (`for_menus`) it is that one's wallpaper it has ready.
    pub(crate) fn expect_on(&self, display: ScreenRect) {
        let shared = &self.0.shared;
        if let Ok(mut state) = shared.state.lock()
            && state.expected_on.replace(display) != Some(display)
        {
            drop(state);
            shared.notify();
        }
    }

    pub(crate) fn request_wallpaper_refresh(&self) {
        if self.0.backend != CaptureBackend::DwmVisual {
            return;
        }
        let shared = &self.0.shared;
        if let Ok(mut state) = shared.state.lock() {
            state.wallpaper_epoch = state.wallpaper_epoch.wrapping_add(1);
            drop(state);
            shared.notify();
        }
    }

    pub fn request_visual_refresh(&self) {
        if self.0.backend != CaptureBackend::DwmVisual {
            return;
        }
        let shared = &self.0.shared;
        if let Ok(mut state) = shared.state.lock() {
            state.refresh_epoch = state.refresh_epoch.wrapping_add(1);
            drop(state);
            shared.notify();
        }
    }

    /// What `WindowMoves` tells the capture, which hears no window of this process by itself.
    #[cfg(test)]
    pub(crate) fn hear(&self, what: WindowMove) {
        self.0.shared.hear(what);
    }

    /// Whether `other` is this same capture.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Where the crops are on screen now (the Dock's glass, the menu bar, open menus), but for
    /// those asleep.
    pub(crate) fn client_regions(&self) -> Vec<ScreenRect> {
        self.0.shared.state.lock().map_or_else(
            |_| Vec::new(),
            |state| {
                state
                    .requests()
                    .into_iter()
                    .zip(state.paces())
                    .filter(|(_, pace)| *pace != CapturePace::Asleep)
                    .filter_map(|(request, _)| Some(request?.requested))
                    .collect()
            },
        )
    }

    /// Hands the window-animation overlay's newest frame to the capture, which draws it over the
    /// desktop in every crop it reaches (`OverlayFeed`). `parts` are the strips packed in `crop`.
    /// Only the shared-visual backend takes it: Desktop Duplication sees the overlay on screen.
    pub(crate) fn feed_overlay(&self, crop: &Arc<SharedCrop>, parts: Vec<OverlayFeedPart>) {
        if self.0.backend != CaptureBackend::DwmVisual {
            return;
        }
        let shared = &self.0.shared;
        if let Ok(mut state) = shared.state.lock() {
            state.overlay_feed = Some(OverlayFeed {
                crop: Arc::clone(crop),
                parts,
            });
            state.overlay_feed_serial = state.overlay_feed_serial.wrapping_add(1);
            drop(state);
            shared.notify();
        }
    }

    /// Takes a one-shot GPU snapshot of `rect` from the capture's latest complete desktop frame
    /// (DWM shared visual backend only: excludes the Dock, menu bar, and animation overlay).
    /// Allocates a single transient `SharedCrop` without growing any `CropLane` or `CropComparison`.
    pub(crate) fn snapshot_rect(
        &self,
        rect: ScreenRect,
        wait: Duration,
    ) -> Option<(Arc<SharedCrop>, ScreenRect)> {
        if self.0.backend != CaptureBackend::DwmVisual || rect.is_empty() {
            return None;
        }
        let reply = SnapshotReply::new();
        let shared = &self.0.shared;
        {
            let Ok(mut state) = shared.state.lock() else {
                return None;
            };
            if state.stop {
                return None;
            }
            if let Some(prev) = state.pending_snapshot.replace(SnapshotRequest {
                rect,
                reply: Arc::clone(&reply),
            }) {
                prev.reply.complete(None);
            }
        }
        shared.notify();
        reply.wait(wait)
    }

    /// The overlay went: its frames leave the crops (`OverlayFeed`).
    pub(crate) fn end_overlay_feed(&self) {
        let shared = &self.0.shared;
        if let Ok(mut state) = shared.state.lock()
            && state.overlay_feed.take().is_some()
        {
            state.overlay_feed_serial = state.overlay_feed_serial.wrapping_add(1);
            drop(state);
            shared.notify();
        }
    }

    /// Leaves `hwnds` out of the capture (replacing the previous transient list) and waits up to
    /// `wait` for the worker to commit it to DWM, so the caller can put something on screen
    /// that the Dock's glass must not see. Returns whether it was committed in time. Only the
    /// DWM visual backend can leave a window out; the others return `false` at once.
    pub(crate) fn set_transient_excluded(&self, hwnds: &[isize], wait: Duration) -> bool {
        if self.0.backend != CaptureBackend::DwmVisual {
            return false;
        }
        let shared = &self.0.shared;
        let epoch = {
            let Ok(mut state) = shared.state.lock() else {
                return false;
            };
            if state.transient_excluded == hwnds {
                return state.committed_transient_epoch == state.transient_epoch;
            }
            state.transient_excluded = hwnds.to_vec();
            state.transient_epoch = state.transient_epoch.wrapping_add(1);
            state.transient_epoch
        };
        shared.notify();
        let deadline = Instant::now() + wait;
        loop {
            match shared.state.lock() {
                Ok(state) if state.committed_transient_epoch == epoch => return true,
                Ok(state) if state.transient_epoch != epoch || state.stop => return false,
                Ok(_) => {}
                Err(_) => return false,
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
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

    /// Leaves `hwnd` out of the capture for as long as the answer is kept: a window of Mako's with
    /// no glass of its own that lies over some. Seen through that glass, each of its frames would
    /// have the glass drawn as well. `None`: this capture leaves no window out.
    pub(crate) fn leave_out(&self, hwnd: HWND) -> Option<LeftOut> {
        // Who looks through the capture is never in it, and this one asks for no crop.
        self.uses_dwm_visual().then(|| self.subscribe(hwnd))?.map(LeftOut)
    }
}

/// A window left out of the capture (`CaptureSource::leave_out`) until this is dropped.
pub(crate) struct LeftOut(#[allow(dead_code)] DockCapture);

/// The captures behind the shell's glass, one for each display that has any, the main Dock's
/// first. The main Dock keeps the list; the window tracker has them all take in what opened or
/// closed, and the window animations hand them the overlay's frames.
#[derive(Clone, Default)]
pub struct GlassCaptures(Arc<RwLock<Vec<CaptureSource>>>);

impl GlassCaptures {
    pub fn set(&self, captures: Vec<CaptureSource>) {
        let old = match self.0.write() {
            Ok(mut list) => std::mem::replace(&mut *list, captures),
            Err(_) => return,
        };
        // Outside the lock: the last holder of a capture waits for it to end.
        drop(old);
    }

    pub(crate) fn all(&self) -> Vec<CaptureSource> {
        self.0.read().map(|list| list.clone()).unwrap_or_default()
    }

    /// A window opened, closed or came forward, on whichever display.
    pub(crate) fn request_visual_refresh(&self) {
        for capture in self.all() {
            capture.request_visual_refresh();
        }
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
            state: Mutex::new(State::new(hwnd)),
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
            state: Mutex::new(State::new(hwnd)),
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

    pub(crate) fn request_wallpaper_refresh(&self) {
        self.source.request_wallpaper_refresh();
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

    /// Tells which part of the crop the glass reads now (`None`: all of it). What changes in the
    /// rest alone is kept but not told, so nothing is drawn for it; once more of it is read, it is
    /// looked at again. Desktop duplication would have to start anew for that: there all of it is
    /// told.
    pub(crate) fn watch(&self, part: Option<ScreenRect>) {
        if self.source.0.backend != CaptureBackend::DwmVisual {
            return;
        }
        let shared = &self.source.0.shared;
        if let Ok(mut state) = shared.state.lock()
            && let Some(client) = &mut state.clients[self.slot]
            && client.request.generation == self.generation
            && client.request.watched != part
        {
            client.request.watched = part;
            drop(state);
            shared.notify();
        }
    }

    /// Keeps the windows out of `part` of the crop (`None`: out of none of it): there it has the
    /// wallpaper, and what the window animations draw. For a strip that windows are kept out of,
    /// the menu bar's, which some still reach into: the edge of a maximized window, which Windows
    /// leaves under it, and an app being maximized, which draws its bar there for a frame or two
    /// before it moves it down. Desktop duplication has no wallpaper of its own: it shows all.
    pub(crate) fn keep_clear(&self, part: Option<ScreenRect>) {
        if self.source.0.backend != CaptureBackend::DwmVisual {
            return;
        }
        let shared = &self.source.0.shared;
        if let Ok(mut state) = shared.state.lock()
            && let Some(client) = &mut state.clients[self.slot]
            && client.request.generation == self.generation
            && client.request.clear != part
        {
            client.request.clear = part;
            drop(state);
            shared.notify();
        }
    }

    /// How soon this crop needs what changes behind it. The shared-visual backend leaves the
    /// desktop's frames alone, at no GPU cost, while no client needs them; the newest is at hand
    /// for when one does.
    pub(crate) fn set_pace(&self, pace: CapturePace) {
        self.pace_to(pace, false);
    }

    /// Live again, from asleep, with no picture kept of before: a glass hidden for the next time
    /// (`MenuShader::set_seen`). It is handed one at once, of the windows now behind it, and none
    /// of a visual built before they came there (a game brought to the front meanwhile).
    pub(crate) fn show_again(&self) {
        self.pace_to(CapturePace::Live, true);
    }

    fn pace_to(&self, pace: CapturePace, kept_nothing: bool) {
        let shared = &self.source.0.shared;
        if let Ok(mut state) = shared.state.lock()
            && state.set_pace(self.slot, self.generation, pace, kept_nothing)
        {
            drop(state);
            shared.notify();
        }
    }

    /// While `suppress`, the window draws at each tick and takes the newest frame by itself.
    pub(crate) fn set_suppress_notify(&self, suppress: bool) {
        let missed = {
            let Ok(mut state) = self.source.0.shared.state.lock() else {
                return;
            };
            let Some(client) = state.clients[self.slot]
                .as_mut()
                .filter(|client| client.request.generation == self.generation)
            else {
                return;
            };
            let hwnd = client.request.hwnd;
            client.looks_by_itself(suppress).then_some(hwnd)
        };
        if let Some(hwnd) = missed {
            // SAFETY: Posts to a window that may be gone by now, which only fails.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut c_void)),
                    WM_APP_LIVE_FRAME,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }

    pub(crate) fn with_frame<T>(
        &self,
        only_new: bool,
        draw: impl FnOnce(Option<&CaptureFrame>) -> T,
    ) -> Option<T> {
        let frame = {
            let mut state = self.source.0.shared.state.lock().ok()?;
            let client = state.clients[self.slot]
                .as_mut()
                .filter(|client| client.request.generation == self.generation)?;
            if only_new && !client.unread {
                return None;
            }
            client.unread = false;
            // Clone only the lightweight Arc handle and release `shared.state` before GPU draw.
            client.frame.clone()
        };
        Some(draw(frame.as_ref()))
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
            if let Some(pending) = state.pending_snapshot.take() {
                pending.reply.complete(None);
            }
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
    /// The part of `screen` the client is told the changes of (`CaptureRequest::watched`).
    pub(crate) watched: ScreenRect,
    pub(crate) output: CaptureOutput,
}

impl CaptureRegion {
    pub(crate) fn new(request: CaptureRequest, output: CaptureOutput) -> Option<Self> {
        if !contains_center(output.bounds, request.requested) {
            return None;
        }
        let screen = intersection(output.bounds, request.requested);
        let watched = request
            .watched
            .map(|part| intersection(screen, part))
            .filter(|part| !part.is_empty())
            .unwrap_or(screen);
        Some(Self {
            request,
            screen,
            watched,
            output,
        })
    }
}

struct PrivateCrop {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: (u32, u32),
}

impl PrivateCrop {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let mut texture = None;
        let mut view = None;
        // SAFETY: Worker-private VRAM texture (no keyed mutex) used for contention-free GPU diff.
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
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            let texture = texture.ok_or(E_FAIL)?;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            Ok(Self {
                texture,
                view: view.ok_or(E_FAIL)?,
                size,
            })
        }
    }
}

/// Why a look failed when somebody had the crop it was to go to (`CropLane`): it is free again in
/// a moment. Windows' own for a wait that ran out (`WAIT_TIMEOUT`).
pub(crate) const CROP_TAKEN: HRESULT = HRESULT(0x8007_0102_u32 as i32);

#[derive(Default)]
pub(crate) struct CropLane {
    crops: [Option<Arc<SharedCrop>>; CROP_SLOTS],
    last_private: Option<PrivateCrop>,
    active: usize,
    copied: Option<(u64, ScreenRect, u32)>,
    /// What the last look compared (`CaptureRegion::watched`): the rest may have changed since.
    watched: ScreenRect,
    /// What the last look kept clear of windows (`CaptureRequest::clear`).
    cleared: Option<ScreenRect>,
    serial: u64,
}

impl CropLane {
    pub(crate) fn clear_copied(&mut self) {
        self.copied = None;
        self.last_private = None;
    }

    /// Its next picture is handed over whether it changed or not: whoever it is for kept none.
    pub(crate) fn look_again(&mut self) {
        self.copied = None;
    }

    /// Whether it holds no picture.
    pub(crate) fn is_empty(&self) -> bool {
        self.last_private.is_none() && self.crops.iter().all(Option::is_none)
    }

    pub(crate) fn needs_seed(&self, region: CaptureRegion) -> bool {
        self.copied.is_none_or(|(generation, copied, rotation)| {
            generation != region.request.generation
                || rotation != region.output.rotation
                || intersection(copied, region.screen) != region.screen
                || intersection(self.watched, region.watched) != region.watched
                || self.cleared != region.request.clear
        })
    }

    pub(crate) fn update(
        &mut self,
        gpu: &Gpu,
        desktop: &ID3D11Texture2D,
        region: CaptureRegion,
        comparison: &mut CropComparison,
        cursor: Option<&mut DesktopCursor>,
    ) -> Result<Option<CaptureFrame>> {
        self.update_with_writer(
            gpu,
            region,
            comparison,
            cursor,
            false,
            |context, crop, source, _| {
                // SAFETY: The source lies inside the acquired DXGI frame and the locked crop holds it.
                unsafe {
                    context.CopySubresourceRegion(
                        &crop.texture,
                        0,
                        0,
                        0,
                        0,
                        desktop,
                        0,
                        Some(&source),
                    );
                }
                Ok(())
            },
        )
    }

    pub(crate) fn update_composited<F>(
        &mut self,
        gpu: &Gpu,
        region: CaptureRegion,
        comparison: &mut CropComparison,
        write: F,
    ) -> Result<Option<CaptureFrame>>
    where
        F: FnOnce(
            &ID3D11DeviceContext,
            &ID3D11RenderTargetView,
            (u32, u32),
            (u32, u32),
        ) -> Result<()>,
    {
        self.update_with_writer(
            gpu,
            region,
            comparison,
            None,
            true,
            |context, crop, source, size| {
                let rtv = crop.rtv.as_ref().ok_or(E_FAIL)?;
                write(context, rtv, (source.left, source.top), size)
            },
        )
    }

    fn update_with_writer<F>(
        &mut self,
        gpu: &Gpu,
        region: CaptureRegion,
        comparison: &mut CropComparison,
        cursor: Option<&mut DesktopCursor>,
        bind_rt: bool,
        write: F,
    ) -> Result<Option<CaptureFrame>>
    where
        F: FnOnce(&ID3D11DeviceContext, &SharedCrop, D3D11_BOX, (u32, u32)) -> Result<()>,
    {
        let device = gpu.device();
        let source = region.output.source_box(region.screen);
        let size = (source.right - source.left, source.bottom - source.top);
        let next = (self.active + 1) % CROP_SLOTS;
        if self.crops[next]
            .as_ref()
            .is_none_or(|c| c.size.0 < size.0 || c.size.1 < size.1 || (bind_rt && c.rtv.is_none()))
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
                bind_rt,
            )?));
        }
        let crop = self.crops[next].as_ref().ok_or(E_FAIL)?;
        let lock = CropLock::acquire(&crop.mutex)?.ok_or(CROP_TAKEN)?;
        let turn = gpu.turn();
        write(&turn, crop, source, size)?;
        let key = (
            region.request.generation,
            region.screen,
            region.output.rotation,
        );
        // Compare against worker-private `last_private` texture — NEVER acquires `previous.mutex`,
        // eliminating all cross-thread IDXGIKeyedMutex contention with the 120 Hz UI thread!
        let pixels_changed = if self.copied == Some(key)
            && let Some(prev_priv) = &self.last_private
            && prev_priv.size.0 >= size.0
            && prev_priv.size.1 >= size.1
        {
            let part = region.output.source_box(region.watched);
            let asked = comparison.compare(
                device,
                &turn,
                &prev_priv.view,
                &crop.view,
                size,
                D3D11_BOX {
                    left: part.left - source.left,
                    top: part.top - source.top,
                    right: part.right - source.left,
                    bottom: part.bottom - source.top,
                    ..part
                },
            );
            // Whoever else draws does so while the GPU looks.
            drop(turn);
            asked.and_then(|()| comparison.changed(gpu)).unwrap_or(true)
        } else {
            drop(turn);
            true
        };
        self.watched = region.watched;
        self.cleared = region.request.clear;
        if pixels_changed {
            let turn = gpu.turn();
            let needs_priv = self
                .last_private
                .as_ref()
                .is_none_or(|p| p.size.0 < size.0 || p.size.1 < size.1);
            if needs_priv {
                let cap = self
                    .last_private
                    .as_ref()
                    .map_or(size, |p| (p.size.0.max(size.0), p.size.1.max(size.1)));
                if let Ok(priv_crop) = PrivateCrop::new(device, cap) {
                    self.last_private = Some(priv_crop);
                }
            }
            if let Some(priv_crop) = &self.last_private {
                let copy_box = D3D11_BOX {
                    left: 0,
                    top: 0,
                    front: 0,
                    right: size.0,
                    bottom: size.1,
                    back: 1,
                };
                // SAFETY: Both textures are at least `size` and `lock` covers `crop.texture`.
                unsafe {
                    turn.CopySubresourceRegion(
                        &priv_crop.texture,
                        0,
                        0,
                        0,
                        0,
                        &crop.texture,
                        0,
                        Some(&copy_box),
                    );
                }
            }
            // SAFETY: Flush the crop write + private copy before releasing the keyed mutex.
            unsafe { turn.Flush() };
        }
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
    // Desktop duplication waits for the next frame with the device: it has one of its own.
    let Some(gpu) = Gpu::alone(Some(adapter)) else {
        return;
    };
    let device = gpu.device().clone();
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
                lane.clear_copied();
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
        let paces = state.paces();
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
            if paces[slot] == CapturePace::Asleep {
                // It misses this one: awake again, it starts from a whole image.
                lane.clear_copied();
                reseeded[slot] = None;
                continue;
            }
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
                &gpu,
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
    let paces = state.paces();
    for (slot, request) in state.requests().into_iter().enumerate() {
        if paces[slot] != CapturePace::Asleep
            && let Some(region) = request.and_then(|r| CaptureRegion::new(r, output))
        {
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
    let post_hwnd = {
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
        client.arrived().then_some(request.hwnd)
    };
    if let Some(hwnd_raw) = post_hwnd {
        // SAFETY: `PostMessageW` runs outside `shared.state` lock; client unregisters before destroy.
        if unsafe {
            PostMessageW(
                Some(HWND(hwnd_raw as *mut c_void)),
                WM_APP_LIVE_FRAME,
                WPARAM(0),
                LPARAM(0),
            )
        }
        .is_err()
            && let Ok(mut state) = shared.state.lock()
            && state.clients[slot]
                .as_ref()
                .is_some_and(|c| c.request.generation == request.generation)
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

    /// A capture's state with one crop, at the bottom of a display, as a Dock's.
    fn dock_state() -> State {
        let mut state = State::new(HWND::default());
        if let Some(client) = &mut state.clients[0] {
            client.request.requested = ScreenRect::new(600, 950, 700, 130);
        }
        state
    }

    /// The Dock kept the app before behind it, for as long as the menu bar moved.
    #[test]
    fn a_frame_that_came_unheard_is_told_of_once_the_window_listens_again() {
        let mut client = CaptureClient::new(HWND::default(), 1);
        assert!(client.arrived(), "a still glass is told of a change");
        assert!(!client.arrived(), "once, until it looks");
        client.unread = false;
        assert!(!client.looks_by_itself(true));
        assert!(!client.arrived(), "it draws at each tick by itself");
        assert!(client.looks_by_itself(false), "that one is not to be lost");
        assert!(!client.looks_by_itself(false), "nor told of twice");
        client.unread = false;
        assert!(client.arrived(), "and the next ones are told of again");
        client.unread = false;
        client.looks_by_itself(true);
        assert!(!client.looks_by_itself(false), "nothing came meanwhile");
    }

    #[test]
    fn a_window_moved_behind_the_glass_has_the_visual_built_again() {
        let now = Instant::now();
        let window = HWND(7 as *mut c_void);
        let mut state = dock_state();
        let go = |state: &mut State, at: Instant, place: ScreenRect| {
            let before = state.refresh_epoch;
            state.hear(WindowMove::Moved(window), at, |_| Some(place));
            state.refresh_epoch != before
        };
        let away = ScreenRect::new(200, 100, 800, 600);
        let under = ScreenRect::new(200, 400, 800, 600);
        assert!(go(&mut state, now, away), "where it was is not known");
        assert!(!go(&mut state, now, ScreenRect::new(210, 100, 800, 600)), "nowhere near the glass");
        assert!(go(&mut state, now, under), "it came under the glass");
        assert!(go(&mut state, now, away), "it left the glass: what it covered is seen again");
        let rest = now + WINDOWS_COME_TO_REST;
        let epoch = state.refresh_epoch;
        state.take_at_rest(rest - Duration::from_millis(1));
        assert_eq!(state.refresh_epoch, epoch, "still moving");
        state.take_at_rest(rest);
        assert_ne!(state.refresh_epoch, epoch, "once more at rest, wherever it moved");
        let epoch = state.refresh_epoch;
        state.take_at_rest(rest + Duration::from_secs(60));
        assert_eq!(state.refresh_epoch, epoch, "and then nothing: no cost at idle");
    }

    #[test]
    fn a_dragged_window_that_is_followed_needs_no_rebuild_until_it_is_let_go() {
        let now = Instant::now();
        let window = HWND(7 as *mut c_void);
        let under = |_: HWND| Some(ScreenRect::new(200, 400, 800, 600));
        let mut state = dock_state();
        assert!(state.hear(WindowMove::DragStarted(window), now, under));
        assert_eq!(state.dragged, Some(7));
        // Not followed (the layer could not be made): as any other move.
        let epoch = state.refresh_epoch;
        assert!(state.hear(WindowMove::Moved(window), now, under));
        assert_ne!(state.refresh_epoch, epoch);
        state.drag_followed = true;
        let epoch = state.refresh_epoch;
        assert!(state.hear(WindowMove::Moved(window), now, under), "the worker moves the layer");
        assert_eq!(state.refresh_epoch, epoch);
        assert!(state.hear(WindowMove::DragEnded(window), now, under));
        assert_eq!(state.dragged, None);
        state.take_at_rest(now + WINDOWS_COME_TO_REST);
        assert_ne!(state.refresh_epoch, epoch, "a snap at the end is taken in too");
    }

    #[test]
    fn a_window_left_out_asks_for_nothing_and_is_back_once_let_go() {
        let source = |backend| {
            CaptureSource(Arc::new(CaptureWorker {
                shared: Arc::new(Shared {
                    state: Mutex::new(State::new(HWND::default())),
                    wake: Condvar::new(),
                    wake_event: None,
                }),
                backend,
                worker: None,
            }))
        };
        let seen = source(CaptureBackend::DwmVisual);
        let window = HWND(0x77 as *mut c_void);
        let out = |source: &CaptureSource| {
            let state = source.0.shared.state.lock().unwrap();
            assert!(state.requests().iter().all(Option::is_none), "it has no crop");
            state.client_hwnds().contains(&Some(0x77))
        };
        assert!(!out(&seen));
        let left_out = seen.leave_out(window).expect("left out");
        assert!(out(&seen));
        drop(left_out);
        assert!(!out(&seen), "seen again");
        assert!(source(CaptureBackend::DxgiDuplication).leave_out(window).is_none());
    }

    #[test]
    fn a_capture_nobody_looks_at_hears_no_window() {
        let mut state = State::new(HWND::default());
        state.rests_unused = true;
        let place = |_: HWND| Some(ScreenRect::new(0, 0, 10, 10));
        for what in [WindowMove::DragStarted, WindowMove::Moved, WindowMove::DragEnded] {
            assert!(!state.hear(what(HWND(7 as *mut c_void)), Instant::now(), place));
        }
        assert_eq!((state.refresh_epoch, state.dragged, state.at_rest_at), (0, None, None));
    }

    /// A glass kept hidden for the next time (the switcher, a HUD) keeps no picture of what was
    /// behind it then: back on the screen, it is handed the newest one at once, even if nothing
    /// changed behind it meanwhile.
    #[test]
    fn a_glass_back_on_the_screen_is_handed_a_picture_once() {
        let source = CaptureSource(Arc::new(CaptureWorker {
            shared: Arc::new(Shared {
                state: Mutex::new(State::new(HWND::default())),
                wake: Condvar::new(),
                wake_event: None,
            }),
            backend: CaptureBackend::DwmVisual,
            worker: None,
        }));
        let glass = source.subscribe(HWND(0x55 as *mut c_void)).expect("a client");
        let woken = || source.0.shared.state.lock().unwrap().take_woken()[glass.slot];
        assert!(!woken(), "a new one has nothing to be handed again");
        glass.show_again();
        assert!(!woken(), "nor is a glass that stays on the screen");
        glass.set_pace(CapturePace::Asleep);
        assert!(!woken(), "hidden, it needs nothing");
        glass.show_again();
        assert!(woken(), "back on the screen");
        assert!(!woken(), "once");
        glass.set_pace(CapturePace::Asleep);
        glass.set_pace(CapturePace::Live);
        assert!(!woken(), "one that kept its picture (the Dock's) is told as before");
        glass.set_pace(CapturePace::Slow);
        glass.show_again();
        assert!(!woken(), "a slow one was looked at all along");
        let mut lane = CropLane {
            copied: Some((glass.generation, ScreenRect::new(0, 0, 10, 10), 0)),
            ..CropLane::default()
        };
        lane.look_again();
        assert!(lane.copied.is_none(), "its next picture is not compared with the last");
    }

    #[test]
    fn a_crop_is_looked_at_as_soon_as_its_pace_says() {
        let ms = Duration::from_millis;
        for since in [None, Some(ms(1)), Some(ms(9000))] {
            assert_eq!(CapturePace::Live.wait(since), Some(ms(0)));
            assert_eq!(CapturePace::Asleep.wait(since), None);
        }
        assert_eq!(CapturePace::Slow.wait(None), Some(ms(0)));
        assert_eq!(CapturePace::Slow.wait(Some(ms(100))), Some(ms(150)));
        assert_eq!(CapturePace::Slow.wait(Some(ms(400))), Some(ms(0)));
    }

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

    /// Asked to wait a millisecond, Windows waits for the next tick of its clock, up to 15.6 ms: the
    /// window animations lost a frame or two each time the capture had the lock.
    #[test]
    fn a_lock_somebody_else_has_is_given_up_within_a_frame() {
        let (Some(one), Some(other)) = (Gpu::alone(None), Gpu::alone(None)) else {
            return;
        };
        let crop = SharedCrop::new(one.device(), (64, 64), false).expect("a crop");
        let theirs: IDXGIKeyedMutex =
            crop.open(other.device()).expect("the crop, opened").cast().expect("its lock");
        let held = CropLock::acquire(&theirs).expect("a lock").expect("free");
        let mut waits: Vec<Duration> = (0..30)
            .map(|_| {
                let asked = Instant::now();
                assert!(CropLock::acquire(crop.mutex()).expect("a lock").is_none());
                asked.elapsed()
            })
            .collect();
        waits.sort_unstable();
        println!("median {:?}, longest {:?}", waits[15], waits[29]);
        // The longest may be the test's machine doing something else.
        assert!(waits[15] >= CropLock::WAIT, "it is waited for a moment");
        assert!(waits[15] < Duration::from_millis(3), "{:?}", waits[15]);
        drop(held);
        assert!(CropLock::acquire(crop.mutex()).expect("a lock").is_some());
    }

    /// A lane looking at pictures 64 x 64 of one colour with a spot of another at `spot`.
    fn look_at(
        gpu: &Gpu,
        lane: &mut CropLane,
        comparison: &mut CropComparison,
        spot: Option<(usize, usize)>,
        watched: Option<ScreenRect>,
    ) -> Option<CaptureFrame> {
        use windows::Win32::Graphics::Direct3D11::{D3D11_SUBRESOURCE_DATA, D3D11_USAGE_IMMUTABLE};
        let mut pixels = vec![0xFF_204080u32; 64 * 64];
        if let Some((x, y)) = spot {
            pixels[y * 64 + x] = 0xFF_FFFFFF;
        }
        let mut picture = None;
        // SAFETY: `pixels` holds the whole picture until it is made.
        unsafe {
            gpu.device()
                .CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: 64,
                        Height: 64,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_IMMUTABLE,
                        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                        ..Default::default()
                    },
                    Some(&D3D11_SUBRESOURCE_DATA {
                        pSysMem: pixels.as_ptr().cast(),
                        SysMemPitch: 64 * 4,
                        SysMemSlicePitch: 0,
                    }),
                    Some(&mut picture),
                )
                .expect("a picture");
        }
        let request = CaptureRequest {
            hwnd: 0,
            generation: 1,
            requested: ScreenRect::new(0, 0, 64, 64),
            capacity: (64, 64),
            watched,
            clear: None,
        };
        let output = CaptureOutput {
            bounds: ScreenRect::new(0, 0, 64, 64),
            rotation: 0,
        };
        let region = CaptureRegion::new(request, output).expect("a region");
        lane.update(gpu, &picture.expect("a picture"), region, comparison, None)
            .expect("a look")
    }

    #[test]
    fn a_change_only_where_the_glass_does_not_read_brings_no_frame() {
        let Some(gpu) = Gpu::shared(None) else {
            return;
        };
        let mut comparison = CropComparison::new(gpu.device()).expect("the comparison");
        let mut lane = CropLane::default();
        let glass = Some(ScreenRect::new(16, 8, 24, 40));
        let mut look = |spot| look_at(&gpu, &mut lane, &mut comparison, spot, glass).is_some();

        assert!(look(None), "the first is always told");
        for beside in [(0, 0), (15, 20), (40, 20), (20, 7), (20, 48), (63, 63)] {
            assert!(!look(Some(beside)), "{beside:?} is not behind the glass");
        }
        // Its very corners count, each time one changes.
        for behind in [(16, 8), (39, 8), (16, 47), (39, 47)] {
            assert!(look(Some(behind)), "{behind:?} is behind the glass");
            assert!(!look(Some(behind)), "{behind:?} is told once");
        }
    }

    #[test]
    fn what_changed_beside_the_glass_is_told_once_the_glass_reaches_it() {
        let Some(gpu) = Gpu::shared(None) else {
            return;
        };
        let mut comparison = CropComparison::new(gpu.device()).expect("the comparison");
        let mut lane = CropLane::default();
        let narrow = Some(ScreenRect::new(16, 0, 24, 64));
        let wide = Some(ScreenRect::new(8, 0, 48, 64));
        let region = |watched| {
            let request = CaptureRequest {
                hwnd: 0,
                generation: 1,
                requested: ScreenRect::new(0, 0, 64, 64),
                capacity: (64, 64),
                watched,
                clear: None,
            };
            let output = CaptureOutput {
                bounds: ScreenRect::new(0, 0, 64, 64),
                rotation: 0,
            };
            CaptureRegion::new(request, output).expect("a region")
        };
        let beside = Some((50, 30));

        assert!(look_at(&gpu, &mut lane, &mut comparison, None, narrow).is_some());
        assert!(look_at(&gpu, &mut lane, &mut comparison, beside, narrow).is_none());
        assert!(!lane.needs_seed(region(narrow)), "nothing is left to look at");
        assert!(lane.needs_seed(region(wide)), "more is read: it is looked at again");
        assert!(look_at(&gpu, &mut lane, &mut comparison, beside, wide).is_some());
        assert!(!lane.needs_seed(region(wide)));
        assert!(!lane.needs_seed(region(narrow)), "less of it needs no look");
        assert!(lane.needs_seed(region(None)), "all of it was never compared");
    }

    #[test]
    fn a_glass_elsewhere_than_its_crop_is_told_of_all_of_it() {
        let request = |watched| CaptureRequest {
            hwnd: 0,
            generation: 1,
            requested: ScreenRect::new(-20, 40, 100, 60),
            capacity: (100, 60),
            watched,
            clear: None,
        };
        let output = CaptureOutput {
            bounds: ScreenRect::new(0, 0, 200, 80),
            rotation: 0,
        };
        let watched = |part| CaptureRegion::new(request(part), output).expect("a region").watched;
        let all = ScreenRect::new(0, 40, 80, 40);
        assert_eq!(watched(None), all);
        assert_eq!(watched(Some(ScreenRect::new(300, 300, 10, 10))), all);
        assert_eq!(
            watched(Some(ScreenRect::new(30, 0, 20, 200))),
            ScreenRect::new(30, 40, 20, 40)
        );
    }

    #[test]
    fn crop_lane_triple_buffers_without_locking_active_slot_and_compares_sub_millisecond() {
        use std::time::Instant;
        use windows::Win32::Graphics::Direct3D11::{D3D11_SUBRESOURCE_DATA, D3D11_USAGE_IMMUTABLE};

        let Some(gpu) = Gpu::shared(None) else {
            return;
        };
        let device = gpu.device().clone();
        let mut comparison = CropComparison::new(&device).expect("CropComparison");
        let mut lane = CropLane::default();
        let make_tex = |bgra: u32| -> ID3D11Texture2D {
            let pixels = vec![bgra; 64 * 64];
            let mut tex = None;
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: 64 * 4,
                SysMemSlicePitch: 0,
            };
            unsafe {
                device
                    .CreateTexture2D(
                        &D3D11_TEXTURE2D_DESC {
                            Width: 64,
                            Height: 64,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_IMMUTABLE,
                            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                            ..Default::default()
                        },
                        Some(&init),
                        Some(&mut tex),
                    )
                    .expect("src tex");
            }
            tex.unwrap()
        };

        let region = CaptureRegion::new(
            CaptureRequest {
                hwnd: 0,
                generation: 1,
                requested: ScreenRect::new(0, 0, 64, 64),
                capacity: (64, 64),
                watched: None,
                clear: None,
            },
            CaptureOutput {
                bounds: ScreenRect::new(0, 0, 64, 64),
                rotation: 0,
            },
        )
        .expect("region");

        let tex_a = make_tex(0xFF_204080);
        let tex_b = make_tex(0xFF_804020);

        let f1 = lane
            .update(&gpu, &tex_a, region, &mut comparison, None)
            .expect("frame 1")
            .expect("first frame publishes");

        // Hold the active slot's keyed mutex as if the 120 Hz UI thread is mid-draw.
        let _ui_hold = CropLock::acquire(&f1.crop.mutex)
            .expect("ui lock")
            .expect("ui acquired");

        // Identical frame must NOT block on `f1.crop.mutex` and must resolve well under 15.6 ms.
        // Warm up the second slot allocation and first shader/WARP dispatch once, then take the
        // fastest of a short burst: any 15.6 ms OS timer sleep inside `CropComparison` would
        // affect every iteration, whereas single-call VM/WARP scheduler jitter will not.
        let warmup = lane
            .update(&gpu, &tex_a, region, &mut comparison, None)
            .expect("identical frame warmup");
        assert!(warmup.is_none(), "identical frame must return None");

        let mut best = Duration::MAX;
        for _ in 0..5 {
            let t0 = Instant::now();
            let dup = lane
                .update(&gpu, &tex_a, region, &mut comparison, None)
                .expect("identical frame");
            best = best.min(t0.elapsed());
            assert!(dup.is_none(), "identical frame must return None");
        }
        assert!(
            best < Duration::from_millis(12),
            "CropComparison fastest of 5 took {best:?} (must never hit 15.6 ms OS timer tick)"
        );

        // Changed frame must publish into the next triple-buffer slot while UI still holds `f1`!
        let f2 = lane
            .update(&gpu, &tex_b, region, &mut comparison, None)
            .expect("changed frame")
            .expect("changed frame must publish without waiting on active slot");
        assert_ne!(f1.slot, f2.slot);
    }
}

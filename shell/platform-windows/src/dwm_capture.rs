use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
    GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Composition::{Compositor, ContainerVisual, Visual};
use windows::Win32::Foundation::{
    CloseHandle, E_FAIL, HANDLE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE,
    D3D11_VIEWPORT, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
    ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDesktopDevice, IDCompositionDevice, IDCompositionDevice2, IDCompositionVisual,
    IDCompositionVisual2,
};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice, IDXGIKeyedMutex};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GUI_INMOVESIZE,
    GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId, IsWindowVisible, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW, SW_HIDE,
    SW_SHOWNOACTIVATE, SetWindowDisplayAffinity, ShowWindow, TranslateMessage, WDA_NONE,
    WNDCLASSEXW, WS_DISABLED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HRESULT, Interface, PCSTR, s, w};
use windows_numerics::{Vector2, Vector3};

use crate::dock_capture::{
    CROP_TAKEN, CaptureOutput, CapturePace, CaptureRegion, CropComparison, CropLane, CropLock,
    MAX_CAPTURE_CLIENTS, MAX_FEED_SHEETS, OverlayFeed, OverlayFeedPart, Shared, SharedCrop, intersection, output_for,
    publish_crop,
};
use crate::dock_glass::{blob_bytes, compile_source};
use crate::dock_launch_log::glass_trace;
use crate::gpu::Gpu;
pub(crate) use crate::probe_dwm_visual::RoGuard;
use crate::probe_dwm_visual::{DwmPrivateApi, create_interop_compositor};
use crate::wallpaper::{
    WallpaperDecodeError, WallpaperFingerprint, current_desktop_bg_bgra,
    decode_monitor_wallpaper_bgra, query_monitor_wallpaper,
};
use crate::window_moves::{WindowMove, WindowMoves};
use crate::window_query;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(2);
const WALLPAPER_DEBOUNCE: Duration = Duration::from_millis(135);
const WALLPAPER_RETRY_DELAY: Duration = Duration::from_millis(250);
const MAX_TRANSIENT_RETRIES: u32 = 2;

const WALLPAPER_COMPOSITE_HLSL: &str = include_str!("wallpaper_composite.hlsl");

pub(crate) struct WakeEvent(HANDLE);

// SAFETY: A Win32 manual/auto-reset event handle is safe to signal across threads.
unsafe impl Send for WakeEvent {}
unsafe impl Sync for WakeEvent {}

impl WakeEvent {
    pub(crate) fn new() -> windows::core::Result<Self> {
        // SAFETY: Creates an unnamed auto-reset event closed in `Drop`.
        let h = unsafe { CreateEventW(None, false, false, None)? };
        Ok(Self(h))
    }

    pub(crate) fn signal(&self) {
        // SAFETY: Valid Win32 event handle owned by this struct.
        unsafe {
            let _ = SetEvent(self.0);
        }
    }

    pub(crate) fn handle(&self) -> HANDLE {
        self.0
    }
}

impl Drop for WakeEvent {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes event created by `CreateEventW`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) struct StartupLatch {
    result: Mutex<Option<Result<(), String>>>,
    cv: Condvar,
}

impl StartupLatch {
    pub(crate) fn new() -> Self {
        Self {
            result: Mutex::new(None),
            cv: Condvar::new(),
        }
    }

    fn complete(&self, res: Result<(), String>) {
        if let Ok(mut guard) = self.result.lock()
            && guard.is_none()
        {
            *guard = Some(res);
            self.cv.notify_all();
        }
    }

    pub(crate) fn wait(&self) -> Result<(), String> {
        let Ok(mut guard) = self.result.lock() else {
            return Err("DWM capture startup lock poisoned".into());
        };
        let deadline = Instant::now() + STARTUP_TIMEOUT;
        while guard.is_none() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("DWM capture startup timed out".into());
            }
            let Ok((next, _)) = self.cv.wait_timeout(guard, remaining) else {
                return Err("DWM capture startup wait failed".into());
            };
            guard = next;
        }
        guard
            .take()
            .unwrap_or_else(|| Err("DWM capture startup missing result".into()))
    }
}

pub(crate) struct DispatcherGuard(Option<DispatcherQueueController>);
impl DispatcherGuard {
    pub(crate) fn new() -> windows::core::Result<Self> {
        if DispatcherQueue::GetForCurrentThread().is_ok() {
            return Ok(Self(None));
        }
        let options = DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        // SAFETY: Worker STA owns this dispatcher queue controller.
        Ok(Self(Some(unsafe {
            CreateDispatcherQueueController(options)?
        })))
    }
}
impl Drop for DispatcherGuard {
    fn drop(&mut self) {
        if let Some(ctrl) = self.0.take() {
            let _ = ctrl.ShutdownQueueAsync();
        }
    }
}

struct OwnedHwnd(HWND);
impl Drop for OwnedHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Destroys helper host HWND created on this worker thread.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

struct OwnedThumbnail(isize);
impl Drop for OwnedThumbnail {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: Unregisters DWM thumbnail handle returned by ordinal 163.
            unsafe {
                let _ = DwmUnregisterThumbnail(self.0);
            }
        }
    }
}

struct WgcSession {
    bounds: ScreenRect,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    /// The shortest time between two frames Windows gives a session by itself.
    live_interval: TimeSpan,
    pace: Rest,
}

impl WgcSession {
    /// Takes the desktop's changes a few times a second only, or each as it comes again: DWM
    /// composes the copy of the desktop for every frame taken, whether a crop needs it or not.
    /// Windows versions with no such setting stay live.
    fn rest(&mut self, pace: Rest) {
        if self.pace == pace {
            return;
        }
        self.pace = pace;
        glass_trace(format_args!("capture pace={pace:?}"));
        let interval = pace
            .interval()
            .map_or(self.live_interval, |interval| TimeSpan {
                duration: (interval.as_nanos() / 100) as i64,
            });
        let _ = self.session.SetMinUpdateInterval(interval);
    }
}

impl Drop for WgcSession {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// A frame of the desktop that is read where Windows put it, kept out of its pool until it is
/// dropped: never within a turn, as Windows draws into the pool with the same device, and with one
/// held while the frame is closed each would wait for the other.
struct KeptFrame {
    frame: Direct3D11CaptureFrame,
    srv: ID3D11ShaderResourceView,
}

impl Drop for KeptFrame {
    fn drop(&mut self) {
        let _ = self.frame.Close();
    }
}

/// Has `frame` in `kept`, in place of the one before it, which goes back to the pool. A copy of the
/// whole display for each frame would cost a GPU that shares its memory with the processor more
/// than all the glass does.
fn keep_frame(
    device: &ID3D11Device,
    kept: &mut Option<KeptFrame>,
    frame: Direct3D11CaptureFrame,
) -> Option<ID3D11ShaderResourceView> {
    let view = (|| {
        let access = frame.Surface().ok()?.cast::<IDirect3DDxgiInterfaceAccess>().ok()?;
        let mut srv = None;
        // SAFETY: The surface of a WGC frame is a D3D11 texture of this device, to be read by shaders.
        unsafe {
            let texture = access.GetInterface::<ID3D11Texture2D>().ok()?;
            device.CreateShaderResourceView(&texture, None, Some(&mut srv)).ok()?;
        }
        srv
    })();
    let Some(srv) = view else {
        let _ = frame.Close();
        return None;
    };
    *kept = Some(KeptFrame { frame, srv: srv.clone() });
    Some(srv)
}

/// Explicitly returns a parked WGC frame to its pool instead of relying on COM drop alone.
fn close_parked(parked: &mut Option<Direct3D11CaptureFrame>) {
    if let Some(frame) = parked.take() {
        let _ = frame.Close();
    }
}

/// Clears deferred D3D11 destruction queues outside of WGC teardown (never while closing frames).
fn flush_gpu_releases(gpu: &crate::gpu::Gpu) {
    let turn = gpu.turn();
    // SAFETY: Valid D3D11 device context held exclusively for this turn.
    unsafe { turn.Flush() };
}

/// The frames of a capture's pool: the last complete one, and one for Windows to draw the next into,
/// which is parked, or held while the visual is rebuilt. With all three out of it, as a slow crop may
/// have them for a moment, the next frame waits; a fourth would stay there for good, 8 MB.
const POOL_FRAMES: i32 = 3;

unsafe extern "system" fn host_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Non-interactive 1x1 DWM visual host; default handling only.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_host_window(api: &DwmPrivateApi, show_initially: bool) -> Result<OwnedHwnd, String> {
    // SAFETY: Creates a 1x1 click-through, non-activating, disabled toolwindow host on the
    // capture worker thread so `DwmpUpdateSharedMultiWindowVisual` has a visible destination
    // with zero focus, Alt+Tab, click, or visual interference. It leaves the screen once the
    // visual is complete (`HOST_SHOWN_FOR`).
    unsafe {
        let hmod = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class_name = w!("MakoDwmCaptureHost");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_wnd_proc),
            hInstance: hmod.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class_name,
            w!("Mako Capture Host"),
            WS_POPUP | WS_DISABLED,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hmod.into()),
            None,
        )
        .map_err(|e| format!("CreateWindowExW host: {e}"))?;

        let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
        let _ = api.set_excluded_from_live_preview(hwnd, true);
        if show_initially {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(OwnedHwnd(hwnd))
    }
}

pub(crate) struct WallpaperGpuTexture {
    pub(crate) size: (u32, u32),
    pub(crate) srv: ID3D11ShaderResourceView,
}

pub(crate) fn create_immutable_bgra_srv(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    pixels: &[u32],
) -> windows::core::Result<WallpaperGpuTexture> {
    if width == 0 || height == 0 || pixels.len() < (width as usize) * (height as usize) {
        return Err(E_FAIL.into());
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let init = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: width * 4,
        SysMemSlicePitch: 0,
    };
    let mut tex = None;
    let mut srv = None;
    // SAFETY: `pixels` stays alive for `CreateTexture2D` with exact `width * 4` row pitch.
    unsafe {
        device.CreateTexture2D(&desc, Some(&init), Some(&mut tex))?;
        let tex = tex.ok_or(E_FAIL)?;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
    }
    Ok(WallpaperGpuTexture {
        size: (width, height),
        srv: srv.ok_or(E_FAIL)?,
    })
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct CompositeParams {
    params: [u32; 4],
    overlay_rect: [i32; 4],
    overlay_origin: [i32; 4],
    clear_rect: [i32; 4],
}

/// Where no window is seen in a crop at `region` (`CaptureRequest::clear`), in desktop texels: x0,
/// y0, x1, y1, all zero for nowhere.
fn clear_texels(region: &CaptureRegion) -> [i32; 4] {
    let bounds = region.output.bounds;
    region
        .request
        .clear
        .map(|clear| intersection(clear, bounds))
        .filter(|clear| !clear.is_empty())
        .map_or([0; 4], |clear| {
            [
                clear.x - bounds.x,
                clear.y - bounds.y,
                clear.right() - bounds.x,
                clear.bottom() - bounds.y,
            ]
        })
}

/// The window-animation overlay's frame (`OverlayFeed`) as `WallpaperCompositor::composite` draws
/// it over the desktop.
#[derive(Clone, Copy)]
pub(crate) struct OverlayLayer<'a> {
    pub(crate) srv: &'a ID3D11ShaderResourceView,
    /// Where it is drawn, in desktop texels: x0, y0, x1, y1.
    pub(crate) rect: [i32; 4],
    /// The desktop texel of the frame's texel (0, 0).
    pub(crate) origin: [i32; 2],
}

pub(crate) struct WallpaperCompositor {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
}

impl WallpaperCompositor {
    pub(crate) fn new(device: &ID3D11Device) -> windows::core::Result<Self> {
        let vs_blob = compile_source(
            WALLPAPER_COMPOSITE_HLSL,
            s!("wallpaper_composite.hlsl"),
            s!("composite_vs"),
            s!("vs_4_0"),
        )?;
        let ps_blob = compile_source(
            WALLPAPER_COMPOSITE_HLSL,
            s!("wallpaper_composite.hlsl"),
            s!("composite_ps"),
            s!("ps_4_0"),
        )?;
        let (mut vs, mut ps, mut cb) = (None, None, None);
        // SAFETY: Compiled bytecode blobs and CB descriptor stay valid during D3D11 creation.
        unsafe {
            device.CreateVertexShader(blob_bytes(&vs_blob), None, Some(&mut vs))?;
            device.CreatePixelShader(blob_bytes(&ps_blob), None, Some(&mut ps))?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<CompositeParams>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;
        }
        Ok(Self {
            vs: vs.ok_or(E_FAIL)?,
            ps: ps.ok_or(E_FAIL)?,
            cb: cb.ok_or(E_FAIL)?,
        })
    }

    /// Draws the desktop over the wallpaper into a crop, and `overlay` over both where it covers.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn composite(
        &self,
        context: &ID3D11DeviceContext,
        target_rtv: &ID3D11RenderTargetView,
        desktop_srv: &ID3D11ShaderResourceView,
        wallpaper: &WallpaperGpuTexture,
        source_origin: (u32, u32),
        crop_size: (u32, u32),
        overlay: Option<OverlayLayer<'_>>,
    ) -> windows::core::Result<()> {
        self.composite_clear(
            context,
            target_rtv,
            desktop_srv,
            wallpaper,
            (source_origin, crop_size),
            overlay,
            [0; 4],
        )
    }

    /// The same, with no window seen in `clear` (desktop texels, `clear_texels`).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn composite_clear(
        &self,
        context: &ID3D11DeviceContext,
        target_rtv: &ID3D11RenderTargetView,
        desktop_srv: &ID3D11ShaderResourceView,
        wallpaper: &WallpaperGpuTexture,
        (source_origin, crop_size): ((u32, u32), (u32, u32)),
        overlay: Option<OverlayLayer<'_>>,
        clear: [i32; 4],
    ) -> windows::core::Result<()> {
        let cb_data = CompositeParams {
            params: [
                source_origin.0,
                source_origin.1,
                wallpaper.size.0.saturating_sub(1),
                wallpaper.size.1.saturating_sub(1),
            ],
            overlay_rect: overlay.map_or([0; 4], |layer| layer.rect),
            overlay_origin: overlay
                .map_or([0; 4], |layer| [layer.origin[0], layer.origin[1], 0, 0]),
            clear_rect: clear,
        };
        // SAFETY: Worker owns `context` and holds the target crop's keyed mutex.
        // Unbinds SRVs, CB, and RTV unconditionally so `CropComparison` never hits a RTV/SRV hazard.
        unsafe {
            context.UpdateSubresource(
                &self.cb,
                0,
                None,
                (&raw const cb_data).cast::<c_void>(),
                0,
                0,
            );
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: crop_size.0 as f32,
                Height: crop_size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            context.OMSetBlendState(None, None, 0xFFFF_FFFF);
            context.OMSetDepthStencilState(None, 0);
            context.RSSetState(None);
            context.IASetInputLayout(None);
            context.OMSetRenderTargets(Some(&[Some(target_rtv.clone())]), None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vs, None);
            context.PSSetShader(&self.ps, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
            context.PSSetShaderResources(
                0,
                Some(&[
                    Some(desktop_srv.clone()),
                    Some(wallpaper.srv.clone()),
                    overlay.map(|layer| layer.srv.clone()),
                ]),
            );
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None, None]));
            context.PSSetConstantBuffers(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WallpaperRequest {
    bounds: ScreenRect,
    epoch: u64,
    debounce: bool,
}

pub(crate) struct LoadedWallpaper {
    pub(crate) bounds: ScreenRect,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pixels_bgra: Vec<u32>,
}

struct LoaderInner {
    stop: bool,
    desired: Option<WallpaperRequest>,
    ready: Option<LoadedWallpaper>,
    /// The last request that is over with: its picture is in `ready`, or was taken from there, or
    /// it is the one there was already.
    answered: Option<WallpaperRequest>,
}

struct WallpaperLoaderShared {
    inner: Mutex<LoaderInner>,
    cv: Condvar,
    wake_capture: Arc<WakeEvent>,
}

/// Decouples out-of-proc `IDesktopWallpaper` COM calls and WIC decoding from the
/// `mako-dock-dwm-wgc` STA worker thread so Explorer restarts or 13+ MB wallpaper decodes
/// can never stall 120 Hz WGC frame delivery or block `CaptureWorker::drop`.
pub(crate) struct WallpaperLoader {
    shared: Arc<WallpaperLoaderShared>,
}

impl WallpaperLoader {
    pub(crate) fn start(wake_capture: Arc<WakeEvent>) -> Self {
        let shared = Arc::new(WallpaperLoaderShared {
            inner: Mutex::new(LoaderInner {
                stop: false,
                desired: None,
                ready: None,
                answered: None,
            }),
            cv: Condvar::new(),
            wake_capture,
        });
        let worker_shared = Arc::clone(&shared);
        // Use the OS default stack size (not 512 KB) for third-party WIC codecs and COM RPC.
        let _ = std::thread::Builder::new()
            .name("mako-wallpaper-loader".into())
            .spawn(move || wallpaper_loader_loop(&worker_shared));
        Self { shared }
    }

    pub(crate) fn request(&self, bounds: ScreenRect, epoch: u64, debounce: bool) {
        if let Ok(mut guard) = self.shared.inner.lock() {
            guard.desired = Some(WallpaperRequest {
                bounds,
                epoch,
                debounce,
            });
            self.shared.cv.notify_all();
        }
    }

    pub(crate) fn take_ready(&self) -> Option<LoadedWallpaper> {
        self.shared.inner.lock().ok()?.ready.take()
    }

    /// Whether the request made with `epoch` is over with. Its picture, if there is a new one, is
    /// then there for `take_ready`.
    fn answered(&self, epoch: u64) -> bool {
        self.shared.inner.lock().is_ok_and(|inner| {
            inner.answered.is_some_and(|request| request.epoch == epoch)
        })
    }
}

impl Drop for WallpaperLoader {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.shared.inner.lock() {
            guard.stop = true;
            self.shared.cv.notify_all();
        }
        // Intentionally do NOT join: if Explorer is restarting during an out-of-proc
        // `IDesktopWallpaper` RPC, shutdown of the Dock must never hang the UI thread.
    }
}

fn wait_interruptible(
    shared: &WallpaperLoaderShared,
    req: WallpaperRequest,
    duration: Duration,
) -> Option<bool> {
    let deadline = Instant::now() + duration;
    let mut guard = shared.inner.lock().ok()?;
    loop {
        if guard.stop {
            return None;
        }
        if guard.desired != Some(req) {
            return Some(true); // superseded
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Some(false);
        }
        let (next, _) = shared.cv.wait_timeout(guard, rem).ok()?;
        guard = next;
    }
}

fn wallpaper_loader_loop(shared: &WallpaperLoaderShared) {
    let mut last_handled: Option<WallpaperRequest> = None;
    let mut last_published_fp: Option<WallpaperFingerprint> = None;

    loop {
        let req = {
            let Ok(mut guard) = shared.inner.lock() else {
                break;
            };
            if last_handled.is_some() && guard.answered != last_handled {
                guard.answered = last_handled;
                shared.wake_capture.signal();
            }
            let Ok(guard) = shared
                .cv
                .wait_while(guard, |s| !s.stop && s.desired == last_handled)
            else {
                break;
            };
            if guard.stop {
                break;
            }
            let Some(req) = guard.desired else {
                last_handled = None;
                continue;
            };
            req
        };

        if req.debounce {
            match wait_interruptible(shared, req, WALLPAPER_DEBOUNCE) {
                None => break,
                Some(true) => continue,
                Some(false) => {}
            }
        }

        let mut superseded = false;
        for attempt in 0..=MAX_TRANSIENT_RETRIES {
            let spec = query_monitor_wallpaper(req.bounds);
            if last_published_fp.as_ref() == Some(&spec.fingerprint) {
                break;
            }
            let is_final = attempt == MAX_TRANSIENT_RETRIES;
            match decode_monitor_wallpaper_bgra(&spec, is_final) {
                Ok(decoded) => {
                    let Ok(mut guard) = shared.inner.lock() else {
                        return;
                    };
                    if guard.stop {
                        return;
                    }
                    if guard.desired != Some(req) {
                        superseded = true;
                    } else {
                        guard.ready = Some(LoadedWallpaper {
                            bounds: req.bounds,
                            width: decoded.width,
                            height: decoded.height,
                            pixels_bgra: decoded.pixels_bgra,
                        });
                        last_published_fp = Some(spec.fingerprint);
                        last_handled = Some(req);
                        drop(guard);
                        shared.wake_capture.signal();
                    }
                    break;
                }
                Err(WallpaperDecodeError::TransientIo(_)) if !is_final => {
                    match wait_interruptible(shared, req, WALLPAPER_RETRY_DELAY) {
                        None => return,
                        Some(true) => {
                            superseded = true;
                            break;
                        }
                        Some(false) => {}
                    }
                }
                Err(_) => {
                    let fallback = decode_monitor_wallpaper_bgra(&spec, true).ok();
                    let Ok(mut guard) = shared.inner.lock() else {
                        return;
                    };
                    if guard.stop {
                        return;
                    }
                    if guard.desired != Some(req) {
                        superseded = true;
                    } else {
                        if let Some(decoded) = fallback {
                            guard.ready = Some(LoadedWallpaper {
                                bounds: req.bounds,
                                width: decoded.width,
                                height: decoded.height,
                                pixels_bgra: decoded.pixels_bgra,
                            });
                            last_published_fp = Some(spec.fingerprint);
                            last_handled = Some(req);
                            drop(guard);
                            shared.wake_capture.signal();
                        } else {
                            last_handled = Some(req);
                        }
                    }
                    break;
                }
            }
        }

        // Guarantee `last_handled = Some(req)` on every terminal branch (including unchanged
        // fingerprint or exhausted retries) so `cv.wait_while` can never spin at 100% CPU.
        if !superseded && last_handled != Some(req) {
            if let Ok(guard) = shared.inner.lock() {
                if guard.stop {
                    break;
                }
                if guard.desired == Some(req) {
                    last_handled = Some(req);
                }
            } else {
                break;
            }
        }
    }
}

/// After `DwmpUpdateSharedMultiWindowVisual`, DWM composes the rebuilt visual before every window
/// surface is attached again: one or two partial frames (bare wallpaper where windows are) arrive
/// first and the complete frame follows within ~60 ms. Frames inside this window are held and
/// only the newest is published when it closes.
const REFRESH_SETTLE_WINDOW: Duration = Duration::from_millis(100);

/// The windows the shared visual leaves out, each once, in a stable order: the capture's own
/// host, the fixed extras, the clients and the transient ones. Zero handles are skipped.
pub(crate) fn exclusion_list(
    host: isize,
    extra: &[isize],
    clients: impl IntoIterator<Item = isize>,
    transient: &[isize],
) -> Vec<isize> {
    let mut list = Vec::with_capacity(4 + extra.len() + transient.len());
    let all = std::iter::once(host)
        .chain(extra.iter().copied())
        .chain(clients)
        .chain(transient.iter().copied());
    for raw in all {
        if raw != 0 && !list.contains(&raw) {
            list.push(raw);
        }
    }
    list
}

/// The longest the first picture behind a menu waits for the wallpaper to be there. A menu waits a
/// little longer than that for the picture (`glass_menu::FIRST_BACKDROP`).
const WALLPAPER_WAIT_MAX: Duration = Duration::from_millis(230);

/// How much longer the first picture behind a menu waits for the wallpaper asked for at `asked`:
/// drawn before it is there, the glass has the plain colour of the desktop behind it, or the
/// wallpaper there was before, and turns into the right one under the user's eyes. `None` once it
/// is there (`answered`), or has taken too long.
fn wallpaper_wait(asked: Option<Instant>, answered: bool, now: Instant) -> Option<Duration> {
    let waited = now.saturating_duration_since(asked?);
    WALLPAPER_WAIT_MAX.checked_sub(waited).filter(|rest| !answered && !rest.is_zero())
}

/// Whether `wallpaper_tex` has finished loading for `bounds` and is safe to composite into a
/// full-screen or work-area GPU snapshot (`CaptureSource::snapshot_rect`).
const fn snapshot_wallpaper_ready(ready_for: Option<ScreenRect>, bounds: ScreenRect) -> bool {
    match ready_for {
        Some(loaded) => {
            loaded.x == bounds.x
                && loaded.y == bounds.y
                && loaded.width == bounds.width
                && loaded.height == bounds.height
        }
        None => false,
    }
}

/// How long the overlay's last frame may stay over the crops after its feed ended.
const FEED_LINGER_MAX: Duration = Duration::from_millis(300);

/// Whether the overlay's last frame stays over the crops `elapsed` after its feed ended. While
/// the visual is still being rebuilt (`settling`, or a rebuild `pending`) the desktop under it is
/// from before the animation (the window it brought forward still behind the others), and
/// dropping it would show that for a moment. Bounded, so it never stays stale.
fn keeps_last_feed(elapsed: Duration, settling: bool, pending: bool) -> bool {
    elapsed < FEED_LINGER_MAX && (settling || pending)
}

/// A change that is nowhere behind the glass, for which the visual was not built again.
#[derive(Clone, Copy, Debug)]
struct Elsewhere {
    since: Instant,
    looked: Instant,
}

impl Elsewhere {
    /// Windows tells that an app is in front up to 144 ms before its window is: for this long what
    /// is behind the glass is looked at again and again.
    const UNSURE_FOR: Duration = Duration::from_millis(330);
    const LOOKS_EVERY: Duration = Duration::from_millis(30);
    /// How long after the change the visual is built again for it all the same, for whoever takes
    /// a picture of the display (`CaptureSource::snapshot_rect`): when nothing moves any more.
    const BUILT_AFTER: Duration = Duration::from_millis(1500);

    /// When there is something to do about it next.
    fn next(self) -> Instant {
        if self.looked < self.since + Self::UNSURE_FOR {
            self.looked + Self::LOOKS_EVERY
        } else {
            self.since + Self::BUILT_AFTER
        }
    }
}

/// Whether the glass over `crops` sees what the visual was built with (`built`: each window with its
/// place, front to back) as the windows are `now`: the same ones, in the same order and places. The
/// visual keeps a window where it was when it was built, so one that went from behind the glass is
/// seen there still; one that is not shown any more is gone from it by itself.
fn same_behind_glass(
    built: &[(isize, ScreenRect)],
    now: &[(isize, ScreenRect)],
    crops: &[ScreenRect],
) -> bool {
    let behind = |place: ScreenRect| {
        crops.iter().any(|crop| !intersection(place, *crop).is_empty())
    };
    let mut then = built.iter();
    let there = now
        .iter()
        .filter(|(_, place)| behind(*place))
        .all(|window| then.any(|built| built == window));
    there
        && built.iter().filter(|(_, place)| behind(*place)).all(|(raw, place)| {
            now.iter().find(|(window, _)| window == raw).is_none_or(|(_, now)| now == place)
        })
}

/// Whether changes that are nowhere behind the glass leave the capture alone.
fn spares() -> bool {
    !crate::trial::aside(crate::trial::Part::Spared)
}

/// How many times in a row the visual is built again because the windows came to be in another
/// order meanwhile: windows that never come to rest must not hold the glass still for good.
const MAX_CATCH_UPS: u32 = 3;

/// Whether the windows behind the crops `now` (front to back) are in the visual, and in the same
/// order: it was built with `then`. One gone since is no matter, as that shows by itself.
fn has_windows_in_order(then: &[isize], now: &[isize]) -> bool {
    let mut then = then.iter();
    now.iter().all(|window| then.any(|built| built == window))
}

/// How long a glass back on the screen waits for a frame newer than itself, where one is to be
/// expected: a few refreshes, as the capture follows the desktop closely again at once.
const NEWER_FRAME_WAIT: Duration = Duration::from_millis(40);

/// Whether the newest frame there is, come `age` ago while the capture took one each `pace` at
/// most, is probably of something that has moved on since: a game or a video under which it rested,
/// that is up to a second behind. Shown first, the glass would jump from that to what is there now.
/// Where nothing moves the last frame is far older, and is what is there still.
fn moved_on_since(age: Option<Duration>, pace: Option<Duration>) -> bool {
    const RECENT: Duration = Duration::from_millis(25);
    const LATE: Duration = Duration::from_millis(60);
    age.is_some_and(|age| age > RECENT && age <= pace.unwrap_or_default() + LATE)
}

/// Whether the glass that came back at `asked`, if any waits for that, still waits for a newer
/// frame than the one that came at `arrived`.
fn awaits_newer(asked: Option<Instant>, arrived: Option<Instant>, now: Instant) -> bool {
    asked.is_some_and(|asked| {
        arrived.is_none_or(|arrived| arrived < asked)
            && now.saturating_duration_since(asked) < NEWER_FRAME_WAIT
    })
}

/// Of the windows `behind` the glass, those whose picture has to be right before it is shown: the
/// apps, and whatever covers all of one of the `crops`. Something small that floats over the apps
/// (a desktop pet, a tooltip), going up and down among them, holds nothing up.
fn worth_waiting_for(
    behind: &[(isize, ScreenRect)],
    crops: &[ScreenRect],
    floats: impl Fn(isize) -> bool,
) -> Vec<isize> {
    behind
        .iter()
        .filter(|(raw, place)| crops.iter().any(|crop| covers(*place, *crop)) || !floats(*raw))
        .map(|(raw, _)| *raw)
        .collect()
}

/// The longest a glass back on the screen waits for a visual with the windows now in front of it.
const WOKEN_WAIT_MAX: Duration = Duration::from_millis(250);

/// Whether a glass that came back on the screen still waits for the visual to have the windows
/// now in front of it (`waiting`: since when it does), so as never to be shown another app's that
/// was in front before: a game come to the front since it last showed, as `Alt+Tab` does. It
/// waits no more once the visual is current, nor for a frame where the window in front hides all
/// the rest (`early`, `Front`), nor past `WOKEN_WAIT_MAX`.
fn still_waits(
    waiting: &mut Option<Instant>,
    visual_current: bool,
    early: bool,
    now: Instant,
) -> bool {
    let Some(since) = *waiting else {
        return false;
    };
    if visual_current || early || now.saturating_duration_since(since) >= WOKEN_WAIT_MAX {
        *waiting = None;
        return false;
    }
    true
}

/// The part of the overlay's frame drawn into a crop at `region`: of the strips written
/// (`OverlayFeed::parts`), the one covering most of it, clipped to it. `None`: it does not reach.
fn overlay_part(parts: &[OverlayFeedPart], region: ScreenRect) -> Option<(ScreenRect, OverlayFeedPart)> {
    parts
        .iter()
        .copied()
        .map(|part| (intersection(part.rect, region), part))
        .filter(|(clipped, _)| !clipped.is_empty())
        .max_by_key(|(clipped, _)| i64::from(clipped.width) * i64::from(clipped.height))
}

/// The overlay's frame texture (`OverlayFeed`) opened on the capture's device.
struct OpenedFeed {
    crop: Arc<SharedCrop>,
    srv: ID3D11ShaderResourceView,
    mutex: IDXGIKeyedMutex,
}

impl OpenedFeed {
    fn open(device: &ID3D11Device, crop: &Arc<SharedCrop>) -> windows::core::Result<Self> {
        let texture = crop.open(device)?;
        let mut srv = None;
        // SAFETY: The shared texture was made with shader-resource binding (`SharedCrop::new`).
        unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut srv))? };
        Ok(Self {
            crop: Arc::clone(crop),
            srv: srv.ok_or(E_FAIL)?,
            mutex: texture.cast()?,
        })
    }

    /// Takes its keyed mutex: the overlay holds it only while it copies a frame in.
    fn lock(&self) -> Option<CropLock<'_>> {
        (0..3).find_map(|_| CropLock::acquire(&self.mutex).ok().flatten())
    }

    /// How `WallpaperCompositor::composite` draws `feed` into a crop at `region` (`bounds`: the
    /// desktop texture on screen), if it reaches it.
    fn layer(
        &self,
        feed: &OverlayFeed,
        region: ScreenRect,
        bounds: ScreenRect,
    ) -> Option<OverlayLayer<'_>> {
        let (clipped, part) = overlay_part(&feed.parts, region)?;
        Some(OverlayLayer {
            srv: &self.srv,
            rect: [
                clipped.x - bounds.x,
                clipped.y - bounds.y,
                clipped.right() - bounds.x,
                clipped.bottom() - bounds.y,
            ],
            origin: [
                part.rect.x - bounds.x - part.dst.0 as i32,
                part.rect.y - bounds.y - part.dst.1 as i32,
            ],
        })
    }
}

/// How closely the desktop is followed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rest {
    /// Every change: a crop is moving.
    Awake,
    /// Nothing moves behind any crop.
    Light,
    /// Nothing has for a while, nor has any window moved.
    Deep,
    /// As `Deep`, with no glass on the screen at all, as under a game or a video that fills it.
    Unseen,
}

impl Rest {
    /// How long a capture rests lightly before it rests deeply.
    const DEEP_AFTER: Duration = Duration::from_secs(5);

    /// `seen` is whether any glass is on the screen.
    fn after(quiet: Duration, seen: bool) -> Self {
        match quiet >= Self::DEEP_AFTER {
            true if seen => Self::Deep,
            true => Self::Unseen,
            false => Self::Light,
        }
    }

    /// The shortest time between two frames, if not the one of Windows.
    const fn interval(self) -> Option<Duration> {
        match self {
            Self::Awake => None,
            Self::Light => Some(Duration::from_millis(66)),
            Self::Deep => Some(Duration::from_millis(150)),
            Self::Unseen => Some(Duration::from_secs(1)),
        }
    }
}

/// How long what nobody uses any more is kept: the crops of a menu that closed, for the next one. A
/// launcher over a whole display leaves 19 MB behind.
const SPARE_FOR: Duration = Duration::from_secs(5);

/// How long a dragged window stays in its own layer after it was let go and has stopped: its frame
/// where it came to rest is there by then, for the glass to show while the visual is rebuilt.
const LIFTED_AFTER_DROP: Duration = Duration::from_millis(60);

/// How often a window held still is asked whether it is still held: should the word that it was let
/// go never come (its app hung or died), the visual must not stay without it.
const HELD_STILL_CHECK: Duration = Duration::from_secs(1);

/// How long after its last step a window dragged under a glass has every frame taken for it.
const CARRIED_FOR: Duration = Duration::from_millis(250);

/// Where a window is on screen, if it shows there: its visible frame, which is also what its
/// thumbnail holds.
pub(crate) fn place_on_screen(hwnd: HWND) -> Option<ScreenRect> {
    // SAFETY: Plain read, false for a window already gone.
    let shows = unsafe { IsWindowVisible(hwnd).as_bool() };
    shows
        .then(|| window_query::frame_rect(hwnd).or_else(|| window_query::window_rect(hwnd)))
        .flatten()
}

/// Whether the user still holds the window: its thread is in Windows' loop for moving and sizing.
fn in_hand(raw: isize) -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Plain reads into a sized struct; no thread for a window already gone.
    unsafe {
        let thread = GetWindowThreadProcessId(HWND(raw as *mut c_void), None);
        thread != 0
            && GetGUIThreadInfo(thread, &raw mut info).is_ok()
            && info.flags.contains(GUI_INMOVESIZE)
    }
}

/// The device DWM makes visuals on, borrowed from `compositor`, which keeps it alive.
fn dcomp_device_ptr(compositor: &Compositor, fallback: &IDCompositionDevice2) -> *mut c_void {
    if let Ok(dev) = compositor.cast::<IDCompositionDevice>() {
        dev.as_raw()
    } else if let Ok(dev) = compositor.cast::<IDCompositionDesktopDevice>() {
        dev.as_raw()
    } else {
        fallback.as_raw()
    }
}

type DwmpCreateSharedThumbnailVisualFn = unsafe extern "system" fn(
    hwnd_destination: HWND,
    hwnd_source: HWND,
    dw_thumbnail_flags: u32,
    p_properties: *const DWM_THUMBNAIL_PROPERTIES,
    p_dcomp_device: *mut c_void,
    pp_visual: *mut *mut c_void,
    ph_thumbnail_id: *mut isize,
) -> HRESULT;

fn create_shared_thumbnail() -> Option<DwmpCreateSharedThumbnailVisualFn> {
    static FOUND: OnceLock<Option<DwmpCreateSharedThumbnailVisualFn>> = OnceLock::new();
    *FOUND.get_or_init(|| {
        // SAFETY: Looks up `dwmapi.dll` ordinal 147, which stays loaded as long as the process.
        unsafe {
            let dwm = LoadLibraryW(w!("dwmapi.dll")).ok()?;
            let p147 = GetProcAddress(dwm, PCSTR(147usize as *const u8))?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                DwmpCreateSharedThumbnailVisualFn,
            >(p147))
        }
    })
}

/// The visual DWM draws the windows of a display into, with the thumbnail that rules it.
fn shared_visual(
    api: &DwmPrivateApi,
    host: HWND,
    dcomp_device: *mut c_void,
) -> Result<(OwnedThumbnail, IDCompositionVisual2), String> {
    let mut raw_visual: *mut c_void = std::ptr::null_mut();
    let mut raw_thumb: isize = 0;
    // SAFETY: `host` is visible and owned by this worker thread, and `dcomp_device` is alive.
    let hr = unsafe {
        (api.create_shared_visual)(host, dcomp_device, &mut raw_visual, &mut raw_thumb)
    };
    if hr.is_err() || raw_visual.is_null() {
        return Err(format!(
            "DwmpCreateSharedMultiWindowVisual failed: hr=0x{:08X}",
            hr.0 as u32
        ));
    }
    // SAFETY: Ordinal 163 returns an owning IDCompositionVisual2 pointer.
    Ok((OwnedThumbnail(raw_thumb), unsafe { IDCompositionVisual2::from_raw(raw_visual) }))
}

/// The window being dragged, in a live layer of its own over the shared visual. That one keeps
/// each window where it was when it was built, and building it holds the glass still for
/// `REFRESH_SETTLE_WINDOW`; this layer is put where the window is at each of its steps instead.
struct LiftedWindow {
    raw: isize,
    root: ContainerVisual,
    visual: Visual,
    thumb: OwnedThumbnail,
    /// Where the window is, and the display's place it was drawn against.
    place: ScreenRect,
    bounds: ScreenRect,
    hold: Hold,
}

/// Where a dragged window is between the user taking hold of it and it being in the visual again.
struct Hold {
    moved_at: Instant,
    /// When it was last asked whether the user still holds it (`lost`).
    asked_at: Instant,
    let_go_at: Option<Instant>,
    /// The visual is taking the window in again; the layer goes once that has settled.
    leaving: bool,
}

impl Hold {
    fn new(now: Instant) -> Self {
        Self {
            moved_at: now,
            asked_at: now,
            let_go_at: None,
            leaving: false,
        }
    }

    /// The user has it in hand (again).
    fn take(&mut self) {
        self.let_go_at = None;
        self.leaving = false;
    }

    /// The user let go of it.
    fn let_go(&mut self, now: Instant) {
        self.let_go_at.get_or_insert(now);
        self.leaving |= self.leaves_in(now) == Some(Duration::ZERO);
    }

    /// How long until it goes back into the visual; `None` while it is dragged.
    fn leaves_in(&self, now: Instant) -> Option<Duration> {
        let stopped = self.let_go_at?.max(self.moved_at);
        Some((stopped + LIFTED_AFTER_DROP).saturating_duration_since(now))
    }

    /// Whether the user no longer has it, though nothing told so. `in_hand` is asked once in a
    /// while only, and only of a window that does not move.
    fn lost(&mut self, now: Instant, in_hand: impl FnOnce() -> bool) -> bool {
        if self.let_go_at.is_some()
            || now.saturating_duration_since(self.moved_at.max(self.asked_at)) < HELD_STILL_CHECK
        {
            return false;
        }
        self.asked_at = now;
        !in_hand()
    }
}

impl LiftedWindow {
    /// `None` when this Windows cannot (the moves then have the visual rebuilt, step after step).
    fn lift(
        host: HWND,
        raw: isize,
        dcomp_device: *mut c_void,
        root: &ContainerVisual,
    ) -> Option<Self> {
        let hwnd = HWND(raw as *mut c_void);
        let place = place_on_screen(hwnd)?;
        let create = create_shared_thumbnail()?;
        let properties = thumbnail_properties(place);
        let (mut visual, mut thumb) = (std::ptr::null_mut(), 0isize);
        // SAFETY: `host` belongs to this thread, `dcomp_device` is alive, and the out pointers
        // are valid.
        let made = unsafe {
            create(host, hwnd, 2, &raw const properties, dcomp_device, &raw mut visual, &raw mut thumb)
        };
        let thumb = OwnedThumbnail(thumb);
        if made.is_err() || visual.is_null() {
            return None;
        }
        // SAFETY: The call returned an owning IDCompositionVisual2 pointer.
        let visual: Visual = unsafe { IDCompositionVisual2::from_raw(visual) }.cast().ok()?;
        visual
            .SetSize(Vector2::new(place.width as f32, place.height as f32))
            .ok()?;
        root.Children().ok()?.InsertAtTop(&visual).ok()?;
        Some(Self {
            raw,
            root: root.clone(),
            visual,
            thumb,
            place,
            // Not drawn against any display yet: `follow` puts it in its place.
            bounds: ScreenRect::default(),
            hold: Hold::new(Instant::now()),
        })
    }

    /// Puts the layer where the window is now, on a display at `bounds`. Whether it moved.
    fn follow(&mut self, bounds: ScreenRect, now: Instant) -> bool {
        let Some(place) = place_on_screen(HWND(self.raw as *mut c_void)) else {
            return false;
        };
        if (place, bounds) == (self.place, self.bounds) {
            return false;
        }
        if (place.width, place.height) != (self.place.width, self.place.height) {
            let properties = thumbnail_properties(place);
            // SAFETY: This layer's own thumbnail.
            let _ = unsafe { DwmUpdateThumbnailProperties(self.thumb.0, &raw const properties) };
            let _ = self
                .visual
                .SetSize(Vector2::new(place.width as f32, place.height as f32));
        }
        let _ = self.visual.SetOffset(Vector3::new(
            (place.x - bounds.x) as f32,
            (place.y - bounds.y) as f32,
            0.0,
        ));
        (self.place, self.bounds, self.hold.moved_at) = (place, bounds, now);
        true
    }
}

impl Drop for LiftedWindow {
    fn drop(&mut self) {
        if let Ok(children) = self.root.Children() {
            let _ = children.Remove(&self.visual);
        }
    }
}

/// How long the layer of the window in front (`Front`) takes to be in the frames.
const FRONT_READY_AFTER: Duration = Duration::from_millis(34);

/// The window in front, in a live layer of its own over the visual while that is built: what it
/// covers goes on being seen meanwhile, as it hides the partial frames under it. Without it an app
/// leaving full screen, which moves its window again and again, left the Dock with the video behind
/// it for a quarter of a second.
struct Front {
    window: LiftedWindow,
    since: Instant,
}

impl Front {
    /// Whether the crop at `region` shows nothing but this window, live.
    fn hides_the_rest(&self, region: ScreenRect, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= FRONT_READY_AFTER
            && covers(self.window.place, region)
    }
}

fn covers(window: ScreenRect, region: ScreenRect) -> bool {
    !region.is_empty() && intersection(window, region) == region
}

/// The window that alone is behind one of the crops at `regions`, of the `windows` that show (front
/// to back): the first of them over it, and over all of it.
fn window_in_front(windows: &[(isize, ScreenRect)], regions: &[ScreenRect]) -> Option<isize> {
    regions.iter().find_map(|region| {
        let (raw, place) = windows
            .iter()
            .find(|(_, place)| !intersection(*place, *region).is_empty())?;
        covers(*place, *region).then_some(*raw)
    })
}

/// Not in the headers: asks for the thumbnail as a visual of the composition tree.
const DWM_TNP_ENABLE3D: u32 = 0x0400_0000;

/// The whole window, as large as it is.
fn thumbnail_properties(place: ScreenRect) -> DWM_THUMBNAIL_PROPERTIES {
    DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTDESTINATION | DWM_TNP_OPACITY
            | DWM_TNP_SOURCECLIENTAREAONLY | DWM_TNP_ENABLE3D,
        rcDestination: RECT {
            left: 0,
            top: 0,
            right: place.width,
            bottom: place.height,
        },
        opacity: 255,
        fVisible: true.into(),
        fSourceClientAreaOnly: false.into(),
        ..Default::default()
    }
}

/// How long nothing has to change behind a live crop before the capture rests.
const STILL_AFTER: Duration = Duration::from_secs(1);

/// How long the host stays on screen after the visual is built or rebuilt: past the settle
/// window, as every window surface is attached by then. Off the screen during the build, the
/// first frames are partial; on it all the time, DWM composes the copy of the desktop for the
/// host too, as much again as for the capture.
const HOST_SHOWN_FOR: Duration = Duration::from_millis(200);

/// When a crop was last looked at, and whether anything was left for the next time.
#[derive(Default)]
struct LaneClock {
    /// The client it was for: another one in its slot starts afresh.
    generation: u64,
    last: Option<Instant>,
    behind: bool,
    /// Since when every look has found the same behind it; `None` if the last one did not.
    still_since: Option<Instant>,
    /// How many looks in a row found somebody with the crop (`CROP_TAKEN`).
    missed: u32,
}

impl LaneClock {
    /// How long until the crop of client `generation` is to be looked at; `None` while it sleeps.
    fn wait(&mut self, generation: u64, pace: CapturePace, now: Instant) -> Option<Duration> {
        if self.generation != generation {
            *self = Self {
                generation,
                ..Self::default()
            };
        }
        if pace != CapturePace::Live {
            // Live again, it follows the desktop from the start.
            self.still_since = None;
        }
        pace.wait(self.last.map(|last| now.saturating_duration_since(last)))
    }

    /// Takes in how a look at the crop went. With the crop taken there was none: what it was for is
    /// still to be seen, as nothing else may change for it to be seen by.
    fn went<T>(&mut self, now: Instant, look: &windows::core::Result<Option<T>>) {
        match look {
            Err(error) if error.code() == CROP_TAKEN => {
                self.behind = true;
                self.missed += 1;
            }
            _ => self.looked(now, matches!(look, Ok(Some(_)))),
        }
    }

    /// How long until a look that found the crop taken is tried again: soon, and less and less
    /// often while whoever has it does not let go.
    fn tries_again_in(&self) -> Option<Duration> {
        let doubled = self.missed.checked_sub(1)?.min(6);
        Some(Duration::from_millis(1 << doubled))
    }

    fn looked(&mut self, now: Instant, changed: bool) {
        self.last = Some(now);
        self.behind = false;
        self.missed = 0;
        if changed {
            self.still_since = None;
        } else {
            self.still_since.get_or_insert(now);
        }
    }

    /// Whether a live crop needs each change as it comes: what is behind it moved a moment ago.
    fn follows(&self, now: Instant) -> bool {
        self.still_since
            .is_none_or(|since| now.saturating_duration_since(since) < STILL_AFTER)
    }
}

pub(crate) fn dwm_capture_loop(
    adapter: &IDXGIAdapter,
    shared: &Arc<Shared>,
    wake_event: &Arc<WakeEvent>,
    extra_excluded: &[isize],
    startup: &Arc<StartupLatch>,
) {
    let starts_resting = shared.state.lock().is_ok_and(|state| state.rests_unused);
    let init = (|| -> Result<_, String> {
        let ro = RoGuard::new().map_err(|e| format!("RoInitialize: {e}"))?;
        let dq = DispatcherGuard::new().map_err(|e| format!("DispatcherQueue: {e}"))?;
        let api = DwmPrivateApi::load()?;
        let gpu = Gpu::shared(Some(adapter))
            .ok_or_else(|| "D3D11CreateDevice failed".to_string())?;
        let device = gpu.device().clone();
        let comparison =
            CropComparison::new(&device).map_err(|e| format!("CropComparison::new: {e}"))?;
        let wallpaper_compositor = WallpaperCompositor::new(&device)
            .map_err(|e| format!("WallpaperCompositor::new: {e}"))?;
        let initial_wallpaper =
            create_immutable_bgra_srv(&device, 1, 1, &[current_desktop_bg_bgra()])
                .map_err(|e| format!("initial 1x1 wallpaper texture: {e}"))?;
        let dxgi_dev: IDXGIDevice = device
            .cast()
            .map_err(|e| format!("IDXGIDevice cast: {e}"))?;
        // SAFETY: Wraps IDXGIDevice into WinRT IDirect3DDevice for WGC frame pool.
        let winrt_device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_dev) }
                .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice: {e}"))?
                .cast()
                .map_err(|e| format!("IDirect3DDevice cast: {e}"))?;

        let (compositor, dcomp_dev2) = create_interop_compositor(&dxgi_dev)?;
        let dcomp_dev_ptr = dcomp_device_ptr(&compositor, &dcomp_dev2);

        let host_hwnd = create_host_window(&api, !starts_resting)?;
        let (thumb, dcomp_visual2) = shared_visual(&api, host_hwnd.0, dcomp_dev_ptr)?;
        let direct_visual: Visual = dcomp_visual2
            .cast()
            .map_err(|e| format!("IDCompositionVisual2 QI -> Visual: {e}"))?;

        let capture_root = compositor
            .CreateContainerVisual()
            .map_err(|e| format!("CreateContainerVisual: {e}"))?;
        if let Err(err) = capture_root
            .Children()
            .and_then(|c| c.InsertAtTop(&direct_visual))
        {
            let root_dc: IDCompositionVisual = capture_root
                .cast()
                .map_err(|e| format!("ContainerVisual QI IDCompositionVisual: {e} ({err})"))?;
            let child_dc: IDCompositionVisual = dcomp_visual2
                .cast()
                .map_err(|e| format!("IDCompositionVisual2 QI IDCompositionVisual: {e}"))?;
            // SAFETY: Both visuals belong to the same InteropCompositor device.
            unsafe { root_dc.AddVisual(&child_dc, false, None) }
                .map_err(|e| format!("IDCompositionVisual::AddVisual: {e}"))?;
        }

        // SAFETY: Attaches the composition tree to our 1x1 visible host HWND.
        let desktop_target = unsafe {
            compositor
                .cast::<ICompositorDesktopInterop>()
                .map_err(|e| format!("ICompositorDesktopInterop: {e}"))?
                .CreateDesktopWindowTarget(host_hwnd.0, true)
                .map_err(|e| format!("CreateDesktopWindowTarget: {e}"))?
        };
        desktop_target
            .SetRoot(&capture_root)
            .map_err(|e| format!("DesktopWindowTarget::SetRoot: {e}"))?;
        // SAFETY: Commits visual tree to DWM.
        unsafe { dcomp_dev2.Commit() }.map_err(|e| format!("Commit: {e}"))?;

        Ok((
            ro,
            dq,
            api,
            device,
            gpu,
            comparison,
            wallpaper_compositor,
            initial_wallpaper,
            winrt_device,
            compositor,
            dcomp_dev2,
            host_hwnd,
            thumb,
            direct_visual,
            capture_root,
            desktop_target,
        ))
    })();

    let (
        _ro,
        _dq,
        api,
        device,
        gpu,
        mut comparison,
        wallpaper_compositor,
        mut wallpaper_tex,
        winrt_device,
        compositor,
        dcomp_dev2,
        host_hwnd,
        mut thumb,
        mut direct_visual,
        capture_root,
        _desktop_target,
    ) = match init {
        Ok(state) => {
            startup.complete(Ok(()));
            state
        }
        Err(err) => {
            startup.complete(Err(err));
            return;
        }
    };

    let frame_ready = Arc::new(AtomicBool::new(false));
    let wallpaper_loader = WallpaperLoader::start(Arc::clone(wake_event));
    let mut wgc: Option<WgcSession> = None;
    let mut active_excluded: Vec<isize> = Vec::new();
    let mut active_transient: Vec<isize> = Vec::new();
    let mut active_refresh_epoch: u64 = 0;
    let mut active_wallpaper_epoch: u64 = 0;
    // Counts what was asked of the loader, which looks again at each new one.
    let mut wallpaper_asks: u64 = 0;
    let mut wallpaper_asked_at: Option<Instant> = None;
    // The capture rested since it last looked at the wallpaper, and nobody told it of a new one.
    let mut rested = false;
    let mut active_wallpaper_bounds: Option<ScreenRect> = None;
    let mut wallpaper_ready_for: Option<ScreenRect> = None;
    let mut last_refresh_at: Option<Instant> = None;
    let mut last_desktop: Option<KeptFrame> = None;
    let mut lanes: [CropLane; MAX_CAPTURE_CLIENTS] = std::array::from_fn(|_| CropLane::default());
    // When each crop was last looked at, for which client, and whether the desktop changed since.
    let mut clocks: [LaneClock; MAX_CAPTURE_CLIENTS] = Default::default();
    // The newest desktop frame while no crop is due: nothing is copied or drawn until one is.
    let mut parked: Option<Direct3D11CaptureFrame> = None;
    // Since when no crop has followed the desktop; a window that moves ends a deep rest.
    let mut quiet_since: Option<Instant> = None;
    let deep = Arc::new(AtomicBool::new(false));
    let _moves = WindowMoves::watch({
        let (deep, wake, shared) =
            (Arc::clone(&deep), Arc::clone(wake_event), Arc::clone(shared));
        move |what| {
            let behind_glass = shared.hear(what);
            // A text cursor that goes on moves nothing behind the glass, as long as someone types,
            // nor does a window that moves elsewhere.
            let ends_rest = match what {
                WindowMove::Caret(_) => false,
                WindowMove::Moved(_) => behind_glass || !spares(),
                WindowMove::DragStarted(_) | WindowMove::DragEnded(_) => true,
            };
            if ends_rest && deep.swap(false, Ordering::AcqRel) {
                wake.signal();
            }
        }
    });
    // The window being dragged, over the visual that leaves it out meanwhile, and the one that
    // could not be taken out of it.
    let mut lifted: Option<LiftedWindow> = None;
    let mut unliftable: Option<isize> = None;
    // What `State::drag_followed` was last set to.
    let mut told_followed = false;
    let mut was_deep = false;
    // When what is not used any more goes (`SPARE_FOR`).
    let mut spare_until: Option<Instant> = None;
    // Since when the host is on screen for the visual's last build; `None` while it is not.
    let mut host_since: Option<Instant> = (!starts_resting).then(Instant::now);
    let mut msg = MSG::default();
    // Settle window after a visual refresh (see `REFRESH_SETTLE_WINDOW`) and the newest frame
    // received inside it. Held frames are kept apart, so `last_desktop`
    // stays the last complete frame: a crop requested meanwhile (a menu opening as the previous
    // one closes) is seeded from it at once instead of waiting for the window to close.
    let mut settle_until: Option<Instant> = None;
    let mut held: Option<(ScreenRect, ID3D11ShaderResourceView)> = None;
    let mut held_desktop: Option<KeptFrame> = None;
    // The windows as the visual was built with them, front to back. Windows tells that an app is in
    // front some milliseconds before its window is (up to 144 were seen), so a visual built on that word
    // may have it behind still: it is then built again (`catch_up`), a few times in a row at most.
    let mut built_with: Vec<isize> = Vec::new();
    // Those of the visual `last_desktop` is of, while the next one settles.
    let mut whole_with: Vec<isize> = Vec::new();
    // The display it was built for.
    let mut built_for: Option<ScreenRect> = None;
    // The host went away before the visual was built at all.
    let mut left_unbuilt = false;
    let mut catch_up = false;
    let mut catch_ups: u32 = 0;
    // The change nowhere behind the glass that the visual lacks, and whether it came to be behind it
    // after all.
    let mut elsewhere: Option<Elsewhere> = None;
    let mut came_behind = false;
    // The windows as the visual was built with them, with their places.
    let mut built_places: Vec<(isize, ScreenRect)> = Vec::new();
    // Since when each glass back on the screen waits for the visual (`still_waits`).
    let mut waiting: [Option<Instant>; MAX_CAPTURE_CLIENTS] = [None; MAX_CAPTURE_CLIENTS];
    // Since when each waits for a frame of what moves behind it (`moved_on_since`), and when the
    // newest came.
    let mut newer: [Option<Instant>; MAX_CAPTURE_CLIENTS] = [None; MAX_CAPTURE_CLIENTS];
    let mut arrived_at: Option<Instant> = None;
    let mut front: Option<Front> = None;
    // The window-animation overlay's frames (`OverlayFeed`): the feed serial last drawn into the
    // crops, its texture opened here, the newest frame seen, the last frame kept over the crops
    // after the feed ended (`keeps_last_feed`) and where the crops last had the overlay.
    let mut composited_feed_serial: u64 = 0;
    let mut opened_feeds: Vec<OpenedFeed> = Vec::new();
    let mut last_feed: Option<OverlayFeed> = None;
    let mut lingering: Option<(OverlayFeed, Instant)> = None;
    let mut overlaid_rects: Vec<ScreenRect> = Vec::new();

    loop {
        // Pump any pending WinRT / STA messages on the worker thread.
        // SAFETY: Standard STA message drain on this worker thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if crate::trial::aside(crate::trial::Part::Capture)
            && shared.state.lock().is_ok_and(|state| !state.stop && state.pending_snapshot.is_none())
        {
            (parked, wgc) = (None, None);
            (last_desktop, held_desktop) = (None, None);
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }

        let (
            stop,
            requests,
            paces,
            client_hwnds,
            refresh_epoch,
            wallpaper_epoch,
            transient,
            transient_epoch,
            feed,
            feed_serial,
            rests_unused,
            expected_on,
            pending_snapshot,
            dragged,
            at_rest_at,
            woken,
        ) = {
            let Ok(mut state) = shared.state.lock() else {
                break;
            };
            state.take_at_rest(Instant::now());
            let woken = state.take_woken();
            (
                state.stop,
                state.requests(),
                state.paces(),
                state.client_hwnds(),
                state.refresh_epoch,
                state.wallpaper_epoch,
                state.transient_excluded.clone(),
                state.transient_epoch,
                state.overlay_feed.clone(),
                state.overlay_feed_serial,
                state.rests_unused,
                state.expected_on,
                state.pending_snapshot.take(),
                state.dragged,
                state.at_rest_at,
                woken,
            )
        };
        let looked_at = Instant::now();
        // A glass back on the screen kept no picture from before (`MenuShader::set_seen`): it is
        // handed the newest at once, changed or not.
        for (lane, woke) in lanes.iter_mut().zip(woken) {
            if woke {
                lane.look_again();
            }
        }
        if stop {
            if let Some(snap) = pending_snapshot {
                snap.reply.complete(None);
            }
            close_parked(&mut parked);
            drop((last_desktop, held_desktop, wgc));
            flush_gpu_releases(&gpu);
            break;
        }

        if rests_unused && wgc.is_some() && requests.iter().all(Option::is_none) {
            // Nobody looks: no capture, and none of its frames kept. The next crop starts it anew.
            close_parked(&mut parked);
            (last_desktop, held_desktop) = (None, None);
            wgc = None;
            (held, settle_until) = (None, None);
            (lifted, front) = (None, None);
            lanes = std::array::from_fn(|_| CropLane::default());
            clocks = Default::default();
            quiet_since = None;
            flush_gpu_releases(&gpu);
            if host_since.take().is_some() {
                // SAFETY: Hides this thread's own 1x1 window.
                let _ = unsafe { ShowWindow(host_hwnd.0, SW_HIDE) };
            }
            glass_trace(format_args!("capture rests: no crop is asked for"));
        }
        if spare_until.is_some_and(|until| Instant::now() >= until) {
            spare_until = None;
            if feed.is_none() && lingering.is_none() {
                opened_feeds.clear();
            }
            for (slot, lane) in lanes.iter_mut().enumerate() {
                if requests[slot].is_none() && !lane.is_empty() {
                    (*lane, clocks[slot]) = Default::default();
                    comparison.let_go();
                }
            }
        } else if spare_until.is_none()
            && ((!opened_feeds.is_empty() && feed.is_none() && lingering.is_none())
                || lanes.iter().zip(&requests).any(|(lane, used)| used.is_none() && !lane.is_empty()))
        {
            spare_until = Some(Instant::now() + SPARE_FOR);
        }

        // A window taken hold of goes into a layer of its own, moved along with it; let go, it
        // goes back into the visual once its last frame there has come.
        if let Some(session) = &wgc {
            if dragged.is_none() {
                unliftable = None;
            }
            match (&mut lifted, dragged) {
                (Some(window), Some(raw)) if window.raw == raw => window.hold.take(),
                (_, Some(raw)) if unliftable != Some(raw) => {
                    // DWM draws a window's own visual for a host on screen only.
                    if host_since.replace(Instant::now()).is_none() {
                        // SAFETY: Shows this thread's own 1x1 window without activating it.
                        let _ = unsafe { ShowWindow(host_hwnd.0, SW_SHOWNOACTIVATE) };
                    }
                    lifted = LiftedWindow::lift(
                        host_hwnd.0,
                        raw,
                        dcomp_device_ptr(&compositor, &dcomp_dev2),
                        &capture_root,
                    );
                    if lifted.is_none() {
                        unliftable = Some(raw);
                    }
                    glass_trace(format_args!("drag: window lifted={}", lifted.is_some()));
                }
                (Some(window), None) => window.hold.let_go(Instant::now()),
                _ => {}
            }
            if let Some(window) = &mut lifted {
                if window.follow(session.bounds, Instant::now()) {
                    // SAFETY: Commits the layer's new place to DWM.
                    let _ = unsafe { dcomp_dev2.Commit() };
                }
                if window.hold.lost(Instant::now(), || in_hand(window.raw))
                    && let Ok(mut state) = shared.state.lock()
                    && state.dragged == Some(window.raw)
                {
                    state.dragged = None;
                    wake_event.signal();
                }
            }
        }
        let following = lifted.as_ref().filter(|window| !window.hold.leaving).map(|window| window.raw);
        if told_followed != following.is_some()
            && let Ok(mut state) = shared.state.lock()
        {
            told_followed = following.is_some();
            state.drag_followed = told_followed;
        }
        if following.is_some()
            || front.as_ref().is_some_and(|front| {
                let hwnd = HWND(front.window.raw as *mut c_void);
                place_on_screen(hwnd).is_none() || window_query::is_cloaked(hwnd)
            })
        {
            // Dragged, or gone: what is under it shows again.
            front = None;
        }
        if let (Some(front), Some(session)) = (&mut front, &wgc)
            && front.window.follow(session.bounds, Instant::now())
        {
            // SAFETY: Commits the layer's new place to DWM.
            let _ = unsafe { dcomp_dev2.Commit() };
        }
        // A glass back on the screen looks at once whether the picture there is has the windows now
        // behind it, in their order. It is handed that one at once if so, though the visual is being
        // built again meanwhile; if not, it waits for the visual that has them (`waiting`).
        if woken.contains(&true) {
            let crops: Vec<ScreenRect> = requests
                .iter()
                .zip(woken)
                .filter_map(|(request, woke)| request.filter(|_| woke))
                .map(|request| request.requested)
                .collect();
            let behind = window_query::shown_with_places(|raw, place| {
                active_excluded.contains(&raw)
                    || crops.iter().all(|crop| intersection(place, *crop).is_empty())
            });
            let now: Vec<isize> = behind.iter().map(|(raw, _)| *raw).collect();
            let apps = worth_waiting_for(&behind, &crops, window_query::floats_over_apps);
            // The last complete frame is of the visual before, until the new one settles.
            let pictured = if settle_until.is_some() { &whole_with } else { &built_with };
            let waits = wgc.is_some() && !has_windows_in_order(pictured, &apps);
            if !has_windows_in_order(&built_with, &now) {
                glass_trace(format_args!("a glass came back over a visual out of date"));
                // Counted anew: these windows had no rebuild yet.
                catch_ups = 0;
                catch_up |= wgc.is_some() && following.is_none() && settle_until.is_none();
            }
            for (since, woke) in waiting.iter_mut().zip(woken) {
                if woke {
                    *since = waits.then(Instant::now);
                }
            }
            if let Some(session) = &mut wgc {
                let age = arrived_at.map(|at| at.elapsed());
                let moved_on = moved_on_since(age, session.pace.interval());
                for (since, woke) in newer.iter_mut().zip(woken) {
                    if woke {
                        *since = moved_on.then(Instant::now);
                    }
                }
                // At once, not as this look ends: the newer frame comes that much sooner.
                session.rest(Rest::Awake);
            }
        }
        // Any window that opens, closes or comes forward asks for the visual to be built again, on
        // every display, and that has DWM draw the whole display once more for each frame until it
        // settles: the screen lost up to one frame in ten to it as an app opened. With the same
        // windows in the same places behind the glass there is nothing to see of it.
        let newly_asked = refresh_epoch != active_refresh_epoch;
        let looks_again = elsewhere.is_some_and(|change| {
            change.looked < change.since + Elsewhere::UNSURE_FOR && looked_at >= change.next()
        });
        if (newly_asked || looks_again)
            && wgc.is_some()
            && built_for.is_some()
            && following.is_none()
            && settle_until.is_none()
            && !came_behind
            && !woken.contains(&true)
            && spares()
        {
            let crops: Vec<ScreenRect> =
                requests.iter().flatten().map(|request| request.requested).collect();
            let now = window_query::shown_with_places(|raw, _| active_excluded.contains(&raw));
            if same_behind_glass(&built_places, &now, &crops) {
                active_refresh_epoch = refresh_epoch;
                let since = elsewhere
                    .filter(|_| !newly_asked)
                    .map_or(looked_at, |change| change.since);
                elsewhere = Some(Elsewhere { since, looked: looked_at });
                if newly_asked {
                    glass_trace(format_args!("changed elsewhere: the visual is left as it is"));
                }
            } else {
                came_behind = true;
            }
        }
        let built_late = elsewhere.is_some_and(|change| {
            looked_at >= change.since + Elsewhere::BUILT_AFTER
        }) && feed.is_none();
        // While a window is followed the visual is not rebuilt, which would hold the glass still:
        // it is when the window goes back into it.
        let refresh_asked = refresh_epoch != active_refresh_epoch || came_behind || built_late;
        let refresh_pending = (refresh_asked || catch_up)
            && following.is_none()
            && !crate::trial::aside(crate::trial::Part::Rebuild);

        // Build complete exclusion list: 1x1 host + extra excluded (e.g. Dock input HWND) +
        // active clients (Dock + Menu) + transient (the window-animation overlay, fed instead) +
        // the window being dragged, in its own layer.
        let mut left_out = transient.clone();
        left_out.extend(following);
        let desired_excluded = exclusion_list(
            host_hwnd.0.0 as isize,
            extra_excluded,
            client_hwnds.into_iter().flatten(),
            &left_out,
        );

        let output = requests
            .into_iter()
            .flatten()
            .next()
            .and_then(|primary| output_for(adapter, primary.requested))
            .map(|(_, output)| output);
        rested |= rests_unused && output.is_none();
        // At rest it keeps at hand the wallpaper of the display the next menu is expected on, or of
        // the last one, at first of the main one: a menu's glass would be empty for as long as a
        // large picture takes.
        let wallpaper_of = output.as_ref().map(|output| output.bounds).or_else(|| {
            rests_unused.then(|| {
                expected_on
                    .or(active_wallpaper_bounds)
                    .unwrap_or_else(|| crate::dpi::primary_monitor_metrics().screen_rect)
            })
        });
        if let Some(bounds) = wallpaper_of {
            let looks_again = rested && output.is_some();
            if active_wallpaper_bounds != Some(bounds)
                || wallpaper_epoch != active_wallpaper_epoch
                || looks_again
            {
                let debounce = active_wallpaper_bounds == Some(bounds) && !looks_again;
                if active_wallpaper_bounds != Some(bounds) {
                    wallpaper_ready_for = None;
                }
                active_wallpaper_bounds = Some(bounds);
                active_wallpaper_epoch = wallpaper_epoch;
                wallpaper_asks += 1;
                wallpaper_asked_at = Some(Instant::now());
                wallpaper_loader.request(bounds, wallpaper_asks, debounce);
                rested &= !looks_again;
            }
        }
        if let Some(output) = output {
            let bounds = output.bounds;
            let need_new_session = wgc.as_ref().is_none_or(|s| s.bounds != bounds);
            let refresh_cooldown_ok =
                last_refresh_at.is_none_or(|prev| prev.elapsed() >= Duration::from_millis(120));
            let refresh_requested = refresh_pending && refresh_cooldown_ok;
            let need_exclude_update =
                need_new_session || refresh_requested || desired_excluded != active_excluded;

            if need_exclude_update {
                // The complete frame has to come before the settle window closes.
                if let Some(session) = &mut wgc {
                    session.rest(Rest::Awake);
                }
                if host_since.replace(Instant::now()).is_none() {
                    // SAFETY: Shows this thread's own 1x1 window without activating it.
                    let _ = unsafe { ShowWindow(host_hwnd.0, SW_SHOWNOACTIVATE) };
                }
                if built_for.replace(bounds).map_or(left_unbuilt, |before| before != bounds) {
                    // Built for one display, DWM keeps its windows in the visual whatever other it
                    // is asked for: a menu had those of the main display behind it on the second.
                    // Each display has a visual of its own. Nor does DWM ever put a window in one
                    // whose host went away before it was first built: the menus of a capture that
                    // rests from the start had the wallpaper alone behind them.
                    let device = dcomp_device_ptr(&compositor, &dcomp_dev2);
                    let next = shared_visual(&api, host_hwnd.0, device)
                        .and_then(|(thumb, visual)| {
                            let visual: Visual = visual.cast().map_err(|e| e.to_string())?;
                            let layers = capture_root.Children().map_err(|e| e.to_string())?;
                            layers.InsertAtBottom(&visual).map_err(|e| e.to_string())?;
                            let _ = layers.Remove(&direct_visual);
                            Ok((thumb, visual))
                        });
                    match next {
                        Ok(next) => (thumb, direct_visual) = next,
                        Err(err) => crate::probe_dwm_visual::capture_log(&format!(
                            "no visual for the display at {},{}: {err}",
                            bounds.x, bounds.y
                        )),
                    }
                }
                let excluded_hwnds: Vec<HWND> = desired_excluded
                    .iter()
                    .map(|&raw| {
                        let h = HWND(raw as *mut c_void);
                        // The dragged one belongs to another app, and is out for a moment only.
                        if following != Some(raw) {
                            let _ = api.set_excluded_from_live_preview(h, true);
                        }
                        h
                    })
                    .collect();
                let _ =
                    capture_root.SetSize(Vector2::new(bounds.width as f32, bounds.height as f32));
                let _ =
                    direct_visual.SetSize(Vector2::new(bounds.width as f32, bounds.height as f32));
                let mut rc_source = RECT {
                    left: bounds.x,
                    top: bounds.y,
                    right: bounds.right(),
                    bottom: bounds.bottom(),
                };
                let mut dst_size = SIZE {
                    cx: bounds.width,
                    cy: bounds.height,
                };
                // Over the visual before its frames turn partial. With a window to leave out from now
                // on the crops wait instead: it may be in the frames there are.
                if need_new_session || desired_excluded != active_excluded {
                    front = None;
                } else if following.is_none() && lifted.is_none() {
                    let regions: Vec<ScreenRect> = requests
                        .iter()
                        .filter_map(|request| {
                            Some(CaptureRegion::new((*request)?, output)?.screen)
                        })
                        .collect();
                    // Nor the strip along the edge that calls a hidden Dock, which nobody sees.
                    let windows = window_query::shown_with_places(|raw, place| {
                        place.width.min(place.height) <= crate::dock_edge::EDGE_THICKNESS
                            || desired_excluded.contains(&raw)
                    });
                    let wanted = window_in_front(&windows, &regions);
                    if front.as_ref().map(|front| front.window.raw) != wanted {
                        front = wanted
                            .and_then(|raw| {
                                LiftedWindow::lift(
                                    host_hwnd.0,
                                    raw,
                                    dcomp_device_ptr(&compositor, &dcomp_dev2),
                                    &capture_root,
                                )
                            })
                            .map(|mut window| {
                                window.follow(bounds, Instant::now());
                                Front {
                                    window,
                                    since: Instant::now(),
                                }
                            });
                    }
                }
                // Before the build, so that a window that moves during it is noticed after.
                let building_places =
                    window_query::shown_with_places(|raw, _| desired_excluded.contains(&raw));
                let building_with = building_places.iter().map(|(raw, _)| *raw).collect();
                // SAFETY: Valid thumbnail handle, excluded HWNDs, monitor bounds, dwFlags=1.
                let hr = unsafe {
                    (api.update_shared_visual)(
                        thumb.0,
                        std::ptr::null(),
                        0,
                        excluded_hwnds.as_ptr(),
                        excluded_hwnds.len() as u32,
                        &raw mut rc_source,
                        &raw mut dst_size,
                        1,
                    )
                };
                // SAFETY: Commits exclusion list / Z-order visual refresh to DWM.
                let _ = unsafe { dcomp_dev2.Commit() };
                if hr.is_ok() {
                    // A window no longer left out goes back into live previews too.
                    for &raw in &active_transient {
                        if !desired_excluded.contains(&raw) {
                            let _ = api.set_excluded_from_live_preview(HWND(raw as *mut c_void), false);
                        }
                    }
                    active_transient.clone_from(&transient);
                    if let Ok(mut state) = shared.state.lock()
                        && state.transient_epoch == transient_epoch
                    {
                        state.committed_transient_epoch = transient_epoch;
                    }
                    active_excluded = desired_excluded;
                    active_refresh_epoch = refresh_epoch;
                    (elsewhere, came_behind) = (None, false);
                    built_places = building_places;
                    if settle_until.is_none() {
                        whole_with = std::mem::take(&mut built_with);
                    }
                    built_with = building_with;
                    catch_ups = if refresh_asked || !catch_up { 0 } else { catch_ups + 1 };
                    catch_up = false;
                    let now = Instant::now();
                    last_refresh_at = Some(now);
                    if !need_new_session {
                        // A parked frame is from before this, so complete (unless the rebuild
                        // before it is still settling): it is kept, as the ones that come next
                        // may not be.
                        if settle_until.is_none_or(|until| now >= until)
                            && let Some(frame) = parked.take()
                            && keep_frame(&device, &mut last_desktop, frame).is_some()
                        {
                            clocks.iter_mut().for_each(|clock| clock.behind = true);
                        }
                        settle_until = Some(now + REFRESH_SETTLE_WINDOW);
                    }
                    glass_trace(format_args!(
                        "visual refresh committed epoch={refresh_epoch} excluded={} new_session={need_new_session}",
                        active_excluded.len()
                    ));
                }
            }

            if need_new_session {
                // The frames before the pool they are of; close before flushing outside any turn.
                close_parked(&mut parked);
                last_desktop = None;
                held = None;
                held_desktop = None;
                wgc = None;
                settle_until = None;
                for lane in &mut lanes {
                    lane.clear_copied();
                }
                flush_gpu_releases(&gpu);
                if let Ok(item) = GraphicsCaptureItem::CreateFromVisual(&capture_root)
                    && let Ok(item_size) = item.Size()
                    && item_size.Width > 0
                    && item_size.Height > 0
                    && let Ok(pool) = Direct3D11CaptureFramePool::CreateFreeThreaded(
                        &winrt_device,
                        DirectXPixelFormat::B8G8R8A8UIntNormalized,
                        POOL_FRAMES,
                        item_size,
                    )
                    && let Ok(session) = pool.CreateCaptureSession(&item)
                    && session.SetIsBorderRequired(false).is_ok()
                {
                    let _ = session.SetIsCursorCaptureEnabled(false);
                    let ready_cb = Arc::clone(&frame_ready);
                    let wake_cb = Arc::clone(wake_event);
                    if let Ok(token) =
                        pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, _>::new(
                            move |_, _| {
                                ready_cb.store(true, Ordering::Release);
                                wake_cb.signal();
                                Ok(())
                            },
                        ))
                        && session.StartCapture().is_ok()
                    {
                        wgc = Some(WgcSession {
                            bounds,
                            pool,
                            live_interval: session.MinUpdateInterval().unwrap_or_default(),
                            session,
                            token,
                            pace: Rest::Awake,
                        });
                    }
                }
            }
        }

        // Looked at before the picture is taken: the one an answered request brought is then there.
        let awaits_wallpaper = wallpaper_wait(
            wallpaper_asked_at.filter(|_| rests_unused && requests.iter().any(Option::is_some)),
            wallpaper_loader.answered(wallpaper_asks),
            Instant::now(),
        );
        // Upload any asynchronously decoded wallpaper texture into immutable VRAM (dropping RAM buffer).
        let mut wallpaper_changed = false;
        if let Some(loaded) = wallpaper_loader.take_ready()
            && active_wallpaper_bounds == Some(loaded.bounds)
            && let Ok(next_wp) =
                create_immutable_bgra_srv(&device, loaded.width, loaded.height, &loaded.pixels_bgra)
        {
            wallpaper_tex = next_wp;
            wallpaper_ready_for = Some(loaded.bounds);
            wallpaper_changed = true;
        }

        // Consume latest WGC frame (only when desktop content actually changed -> 0% GPU in idle).
        // It is read where it is and closed only once the next takes its place (`KeptFrame`), so
        // `lanes[slot].update_composited` never reads from a pool buffer after `frame.Close()`.
        // While no crop is due the frame stays parked instead, untouched.
        let mut fresh_desktop: Option<(ScreenRect, ID3D11ShaderResourceView)> = None;
        let mut held_anew = false;
        let looked = Instant::now();
        let waits: [Option<Duration>; MAX_CAPTURE_CLIENTS] = std::array::from_fn(|slot| {
            let output = CaptureOutput {
                bounds: wgc.as_ref()?.bounds,
                rotation: 0,
            };
            let region = CaptureRegion::new(requests[slot]?, output)?;
            clocks[slot].wait(region.request.generation, paces[slot], looked)
        });
        let due = waits.map(|wait| wait == Some(Duration::ZERO));
        if let Some(session) = &wgc {
            if frame_ready.swap(false, Ordering::AcqRel) {
                while let Ok(frame) = session.pool.TryGetNextFrame() {
                    arrived_at = Some(looked);
                    if let Some(prev) = parked.replace(frame) {
                        let _ = prev.Close();
                    }
                }
            }
            if (due.contains(&true) || pending_snapshot.is_some())
                && let Some(frame) = parked.take()
            {
                let settling = settle_until.is_some_and(|until| Instant::now() < until);
                let cache = if settling {
                    &mut held_desktop
                } else {
                    &mut last_desktop
                };
                if let Some(cached_srv) = keep_frame(&device, cache, frame) {
                    if settling {
                        held = Some((session.bounds, cached_srv));
                        held_anew = true;
                        glass_trace(format_args!("frame held inside refresh settle window"));
                    } else {
                        held = None;
                        fresh_desktop = Some((session.bounds, cached_srv));
                        glass_trace(format_args!("frame consumed"));
                    }
                }
            }
        }
        let settled = settle_until.is_some_and(|until| Instant::now() >= until);
        if settled {
            settle_until = None;
            let whole = held_desktop.take();
            if let Some(newest) = held.take() {
                glass_trace(format_args!("settled frame published"));
                fresh_desktop = Some(newest);
                // The settled frame is now the last complete one.
                last_desktop = whole;
            }
        }
        // Looked at once the visual is whole and as the overlay goes, when the crops show it.
        let overlay_left = feed.is_none() && last_feed.is_some();
        if (settled || overlay_left)
            && settle_until.is_none()
            && following.is_none()
            && catch_ups < MAX_CATCH_UPS
            && wgc.is_some()
        {
            let now = window_query::shown_front_to_back(|raw, place| {
                active_excluded.contains(&raw)
                    || requests
                        .iter()
                        .flatten()
                        .all(|request| intersection(place, request.requested).is_empty())
            });
            catch_up = !has_windows_in_order(&built_with, &now);
            if catch_up {
                glass_trace(format_args!("visual out of date: the windows changed order"));
            }
        }
        let rebuild_due = following.is_none()
            && (refresh_epoch != active_refresh_epoch || catch_up || came_behind);
        let visual_current = settle_until.is_none() && !rebuild_due;
        if settle_until.is_none() && !rebuild_due && front.take().is_some() {
            // The visual has it in the same place.
            // SAFETY: Commits the layer's end to DWM.
            let _ = unsafe { dcomp_dev2.Commit() };
        }
        if settle_until.is_none() && lifted.as_ref().is_some_and(|window| window.hold.leaving) {
            // The visual has the window again, under the layer and in the same place.
            lifted = None;
            // SAFETY: Commits the layer's end to DWM.
            let _ = unsafe { dcomp_dev2.Commit() };
        }

        // One-shot GPU desktop snapshot (`CaptureSource::snapshot_rect`): composites directly into
        // a transient `SharedCrop` from the latest complete desktop frame without growing any
        // `CropLane` or `CropComparison` textures.
        if let Some(snap) = pending_snapshot {
            let source_frame = fresh_desktop.clone().or_else(|| {
                wgc.as_ref()
                    .zip(last_desktop.as_ref())
                    .map(|(session, cached)| (session.bounds, cached.srv.clone()))
            });
            let result = source_frame.and_then(|(bounds, desktop_srv)| {
                // Never composite a full-work-area animation cover over the initial 1x1 solid
                // placeholder or another monitor's wallpaper; returning `None` lets the caller
                // fall back to a live desktop snapshot until this monitor's wallpaper finishes.
                if !snapshot_wallpaper_ready(wallpaper_ready_for, bounds)
                    || snap.rect.is_empty()
                    || intersection(snap.rect, bounds) != snap.rect
                {
                    return None;
                }
                // Nor over a visual that was spared a change right there (`elsewhere`).
                if elsewhere.is_some() {
                    let now =
                        window_query::shown_with_places(|raw, _| active_excluded.contains(&raw));
                    if !same_behind_glass(&built_places, &now, &[snap.rect]) {
                        return None;
                    }
                }
                let size = (snap.rect.width as u32, snap.rect.height as u32);
                let crop = SharedCrop::new(&device, size, true).ok()?;
                let rtv = crop.rtv()?;
                let lock = CropLock::acquire(crop.mutex()).ok().flatten()?;
                let origin = (
                    (snap.rect.x - bounds.x) as u32,
                    (snap.rect.y - bounds.y) as u32,
                );
                let turn = gpu.turn();
                wallpaper_compositor
                    .composite(&turn, rtv, &desktop_srv, &wallpaper_tex, origin, size, None)
                    .ok()?;
                // SAFETY: Submits the composite before releasing the cross-device keyed mutex.
                unsafe { turn.Flush() };
                drop(turn);
                drop(lock);
                Some((Arc::new(crop), snap.rect))
            });
            snap.reply.complete(result);
        }

        // The window-animation overlay's frames (`OverlayFeed`): a new one, or the feed's end,
        // draws the crops it reaches again from the last complete desktop frame. Its last frame
        // stays over them while the visual is still being rebuilt (`keeps_last_feed`).
        let mut layer_changed = feed_serial != composited_feed_serial;
        if layer_changed {
            match &feed {
                Some(newest) => {
                    lingering = None;
                    last_feed = Some(newest.clone());
                }
                None => {
                    if let Some(ended) = last_feed.take() {
                        lingering = Some((ended, Instant::now()));
                    }
                }
            }
        }
        if let Some((_, since)) = &lingering
            // A window being dragged is live over the crops, and may be gone from under it.
            && (following.is_some() || !keeps_last_feed(
                since.elapsed(),
                settle_until.is_some(),
                rebuild_due,
            ))
        {
            glass_trace(format_args!("overlay feed: last frame left the crops"));
            lingering = None;
            layer_changed = true;
        }
        let layer_feed = feed.as_ref().or(lingering.as_ref().map(|(last, _)| last));
        // The overlay takes turns among a few textures: each is opened once.
        let opened_at = layer_feed.and_then(|layer_feed| {
            let same = |opened: &OpenedFeed| Arc::ptr_eq(&opened.crop, &layer_feed.crop);
            opened_feeds.iter().position(same).or_else(|| {
                let opened = OpenedFeed::open(&device, &layer_feed.crop).ok()?;
                if opened_feeds.len() >= MAX_FEED_SHEETS {
                    opened_feeds.remove(0);
                }
                opened_feeds.push(opened);
                Some(opened_feeds.len() - 1)
            })
        });
        let layer = layer_feed.zip(opened_at.map(|at| &opened_feeds[at]));
        // Held while the overlay's frame is drawn into the crops; if the overlay is copying one in
        // right now, the crops it reaches wait for the next pass.
        let feed_lock = layer.and_then(|(_, opened)| opened.lock());
        let mut feed_retry = false;
        let touched: Vec<ScreenRect> = overlaid_rects
            .iter()
            .copied()
            .chain(layer_feed.into_iter().flat_map(|f| f.parts.iter().map(|p| p.rect)))
            .collect();

        // Composite requested regions on the GPU (SrcOver premultiplied WGC over wallpaper, and
        // the overlay's frame over both). Runs before `CropComparison::changed()`, so idle static
        // desktop delivers 0 frames, wallpaper switches on visible desktop deliver 1 frame, and
        // wallpaper switches under an opaque window deliver 0 wake-ups.
        if let Some((bounds, desktop_srv)) = fresh_desktop {
            let output = CaptureOutput {
                bounds,
                rotation: 0,
            };
            for (slot, request) in requests.into_iter().enumerate() {
                let Some(region) = request.and_then(|r| CaptureRegion::new(r, output)) else {
                    continue;
                };
                clocks[slot].behind = true;
                if !due[slot]
                    || (awaits_wallpaper.is_some() && lanes[slot].needs_seed(region))
                    || awaits_newer(newer[slot], arrived_at, looked)
                    || still_waits(&mut waiting[slot], visual_current, false, looked)
                {
                    continue;
                }
                let overlay = layer.and_then(|(f, opened)| opened.layer(f, region.screen, bounds));
                if overlay.is_some() && feed_lock.is_none() {
                    feed_retry = true;
                    continue;
                }
                let clear = clear_texels(&region);
                let updated = lanes[slot].update_composited(
                    &gpu,
                    region,
                    &mut comparison,
                    |context, rtv, origin, size| {
                        wallpaper_compositor.composite_clear(
                            context,
                            rtv,
                            &desktop_srv,
                            &wallpaper_tex,
                            (origin, size),
                            overlay,
                            clear,
                        )
                    },
                );
                clocks[slot].went(looked, &updated);
                if let Ok(Some(frame)) = updated {
                    publish_crop(shared, slot, region.request, frame);
                }
            }
        } else if let (Some(session), Some(cached)) = (&wgc, &last_desktop) {
            let output = CaptureOutput {
                bounds: session.bounds,
                rotation: 0,
            };
            for (slot, request) in requests.into_iter().enumerate() {
                let Some(region) = request.and_then(|r| CaptureRegion::new(r, output)) else {
                    continue;
                };
                let overlay_moved = layer_changed
                    && touched
                        .iter()
                        .any(|rect| !intersection(*rect, region.screen).is_empty());
                // The frames held are whole where the window in front hides the rest.
                let early = held.as_ref().filter(|_| {
                    front
                        .as_ref()
                        .is_some_and(|front| front.hides_the_rest(region.screen, looked))
                });
                clocks[slot].behind |= wallpaper_changed
                    || overlay_moved
                    || (early.is_some() && held_anew)
                    || lanes[slot].needs_seed(region);
                let desktop = early.map_or(&cached.srv, |(_, srv)| srv);
                if !(clocks[slot].behind && due[slot])
                    || (awaits_wallpaper.is_some() && lanes[slot].needs_seed(region))
                    || awaits_newer(newer[slot], arrived_at, looked)
                    || still_waits(&mut waiting[slot], visual_current, early.is_some(), looked)
                {
                    continue;
                }
                let overlay =
                    layer.and_then(|(f, opened)| opened.layer(f, region.screen, session.bounds));
                if overlay.is_some() && feed_lock.is_none() {
                    feed_retry = true;
                    continue;
                }
                let clear = clear_texels(&region);
                let updated = lanes[slot].update_composited(
                    &gpu,
                    region,
                    &mut comparison,
                    |context, rtv, origin, size| {
                        wallpaper_compositor.composite_clear(
                            context,
                            rtv,
                            desktop,
                            &wallpaper_tex,
                            (origin, size),
                            overlay,
                            clear,
                        )
                    },
                );
                clocks[slot].went(looked, &updated);
                if let Ok(Some(frame)) = updated {
                    publish_crop(shared, slot, region.request, frame);
                }
            }
        }

        if let Some(lock) = feed_lock {
            // SAFETY: Submits the draws that read the overlay's frame before letting it go.
            unsafe { gpu.turn().Flush() };
            drop(lock);
        }
        if !feed_retry {
            if layer_changed {
                glass_trace(format_args!(
                    "overlay feed serial={feed_serial} {}",
                    if layer_feed.is_some() {
                        "drawn"
                    } else {
                        "cleared"
                    }
                ));
            }
            composited_feed_serial = feed_serial;
            overlaid_rects = layer_feed
                .map_or_else(Vec::new, |f| f.parts.iter().map(|p| p.rect).collect());
        }

        // One that rests from the start (`CaptureSource::for_menus`) had it on the screen until the
        // first menu closed.
        if (wgc.is_some() || rests_unused)
            && lifted.is_none()
            && host_since.is_some_and(|since| since.elapsed() >= HOST_SHOWN_FOR)
        {
            host_since = None;
            left_unbuilt |= built_for.is_none();
            // SAFETY: Hides this thread's own 1x1 window.
            let _ = unsafe { ShowWindow(host_hwnd.0, SW_HIDE) };
        }

        // While nothing moves behind any glass, the desktop's frames come a few times a second:
        // the first that changes a crop brings them all again. Never with the visual being
        // rebuilt, nor with a window animation over the crops.
        let followed = (0..MAX_CAPTURE_CLIENTS).any(|slot| {
            requests[slot].is_some()
                && paces[slot] == CapturePace::Live
                && clocks[slot].follows(looked)
        });
        let rebuilding = settle_until.is_some() || rebuild_due;
        let animated = feed.is_some() || lingering.is_some();
        // A window carried under a glass: each step of it is wanted from the first.
        let carried = lifted.as_ref().is_some_and(|window| {
            looked.saturating_duration_since(window.hold.moved_at) < CARRIED_FOR
                && requests
                    .iter()
                    .flatten()
                    .any(|request| !intersection(window.place, request.requested).is_empty())
        });
        if followed || animated || carried {
            quiet_since = None;
        } else if quiet_since.is_none() || (was_deep && !deep.load(Ordering::Acquire)) {
            quiet_since = Some(looked);
        }
        let seen = requests
            .iter()
            .zip(&paces)
            .any(|(request, pace)| request.is_some() && *pace != CapturePace::Asleep);
        let pace = match quiet_since {
            Some(since) if !rebuilding => Rest::after(since.elapsed(), seen),
            _ => Rest::Awake,
        };
        was_deep = matches!(pace, Rest::Deep | Rest::Unseen);
        deep.store(was_deep, Ordering::Release);
        if let Some(session) = &mut wgc {
            session.rest(pace);
        }

        // Park at 0.00% CPU and 0.00% GPU until a new WGC frame or client change wakes us.
        // If a throttled `refresh_epoch` is still pending, wake once the 120 ms cooldown expires
        // so rapid Alt+Tab bursts always settle with a fresh DWM visual.
        if !frame_ready.load(Ordering::Acquire) {
            let refresh_wait = if rebuild_due
                && requests.iter().any(Option::is_some)
                && let Some(prev) = last_refresh_at
            {
                Some(Duration::from_millis(120).saturating_sub(prev.elapsed()))
            } else {
                None
            };
            let held_wait = held
                .as_ref()
                .and(settle_until)
                .map(|until| until.saturating_duration_since(Instant::now()));
            // The overlay's last frame leaves the crops when the rebuild settles or at the cap.
            let linger_wait = lingering.as_ref().map(|(_, since)| {
                let cap = (*since + FEED_LINGER_MAX).saturating_duration_since(Instant::now());
                settle_until.map_or(cap, |until| {
                    cap.min(until.saturating_duration_since(Instant::now()))
                })
            });
            let retry_wait = feed_retry.then_some(Duration::from_millis(1));
            let taken_wait = due
                .iter()
                .zip(&clocks)
                .filter_map(|(due, clock)| clock.tries_again_in().filter(|_| *due))
                .min();
            // A slow crop with something new to see wakes this when its time comes.
            let slow_wait = waits
                .iter()
                .zip(&clocks)
                .filter(|(_, clock)| clock.behind || parked.is_some())
                .filter_map(|(wait, _)| wait.filter(|wait| !wait.is_zero()))
                .min();
            let host_wait = host_since
                .filter(|_| (wgc.is_some() || rests_unused) && lifted.is_none())
                .map(|since| HOST_SHOWN_FOR.saturating_sub(since.elapsed()));
            let rest_wait = at_rest_at.map(|at| at.saturating_duration_since(Instant::now()));
            let lifted_wait = lifted.as_ref().and_then(|window| {
                if window.hold.leaving {
                    settle_until.map(|until| until.saturating_duration_since(Instant::now()))
                } else {
                    Some(window.hold.leaves_in(Instant::now()).unwrap_or(HELD_STILL_CHECK))
                }
            });
            // A glass waiting for the visual looks again as that settles, or at the latest.
            let woken_wait = waiting.iter().flatten().map(|since| {
                let cap = (*since + WOKEN_WAIT_MAX).saturating_duration_since(Instant::now());
                settle_until.map_or(cap, |until| {
                    cap.min(until.saturating_duration_since(Instant::now()))
                })
            });
            // Once due, it waits for whatever holds it up, which wakes this as it ends.
            let elsewhere_wait = elsewhere
                .map(|change| change.next().saturating_duration_since(Instant::now()))
                .filter(|rest| !rest.is_zero());
            let newer_wait = newer
                .iter()
                .filter(|asked| awaits_newer(**asked, arrived_at, Instant::now()))
                .flatten()
                .map(|asked| (*asked + NEWER_FRAME_WAIT).saturating_duration_since(Instant::now()));
            let wait_ms = refresh_wait
                .into_iter()
                .chain(awaits_wallpaper)
                .chain(elsewhere_wait)
                .chain(newer_wait)
                .chain(woken_wait)
                .chain(rest_wait)
                .chain(lifted_wait)
                .chain(host_wait)
                .chain(held_wait)
                .chain(linger_wait)
                .chain(retry_wait)
                .chain(taken_wait)
                .chain(slow_wait)
                .min()
                .map_or(INFINITE, |rem| rem.as_millis().clamp(1, 120) as u32);
            let spare_wait = spare_until.map_or(INFINITE, |until| {
                until.saturating_duration_since(Instant::now()).as_millis() as u32 + 1
            });
            let wait_ms = wait_ms.min(spare_wait);
            let handles = [wake_event.handle()];
            // SAFETY: `wake_event` stays valid for the lifetime of the loop.
            unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    wait_ms,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                );
            }
        }
    }
}

/// A capture of a display and nothing else, to see what taking it costs the screen: each frame is
/// let go as it comes. `strips` are the parts of the display it takes, one under the other.
#[cfg(test)]
pub(crate) fn bare_capture(
    bounds: ScreenRect,
    strips: &[ScreenRect],
    leave_out: &[isize],
    every: Option<Duration>,
    stop: &AtomicBool,
) -> Result<u32, String> {
    let _ro = RoGuard::new().map_err(|e| e.to_string())?;
    let _dq = DispatcherGuard::new().map_err(|e| e.to_string())?;
    let api = DwmPrivateApi::load()?;
    let gpu = Gpu::alone(None).ok_or("no device")?;
    let dxgi: IDXGIDevice = gpu.device().cast().map_err(|e| e.to_string())?;
    // SAFETY: Wraps this thread's own device for the frame pool.
    let winrt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|device| device.cast())
        .map_err(|e| e.to_string())?;
    let (compositor, device) = create_interop_compositor(&dxgi)?;
    let host = create_host_window(&api, true)?;
    let root = compositor.CreateContainerVisual().map_err(|e| e.to_string())?;
    let mut kept = Vec::new();
    let mut top = 0;
    for strip in strips {
        let (thumb, visual) = shared_visual(&api, host.0, dcomp_device_ptr(&compositor, &device))?;
        let visual: Visual = visual.cast().map_err(|e| e.to_string())?;
        let holder = compositor.CreateContainerVisual().map_err(|e| e.to_string())?;
        (|| -> windows::core::Result<()> {
            holder.SetSize(Vector2::new(strip.width as f32, strip.height as f32))?;
            holder.SetOffset(Vector3::new(0.0, top as f32, 0.0))?;
            holder.SetClip(&compositor.CreateInsetClip()?)?;
            visual.SetSize(Vector2::new(bounds.width as f32, bounds.height as f32))?;
            visual.SetOffset(Vector3::new(
                (bounds.x - strip.x) as f32,
                (bounds.y - strip.y) as f32,
                0.0,
            ))?;
            holder.Children()?.InsertAtTop(&visual)?;
            root.Children()?.InsertAtTop(&holder)
        })()
        .map_err(|e| format!("strip: {e}"))?;
        top += strip.height;
        kept.push((thumb, visual, holder));
    }
    let width = strips.iter().map(|strip| strip.width).max().unwrap_or(1);
    root.SetSize(Vector2::new(width as f32, top as f32)).map_err(|e| e.to_string())?;
    // SAFETY: The tree goes on this thread's own 1x1 window.
    let target = unsafe {
        compositor
            .cast::<ICompositorDesktopInterop>()
            .and_then(|interop| interop.CreateDesktopWindowTarget(host.0, true))
            .map_err(|e| e.to_string())?
    };
    target.SetRoot(&root).map_err(|e| e.to_string())?;
    let excluded: Vec<HWND> = std::iter::once(host.0)
        .chain(leave_out.iter().map(|raw| HWND(*raw as *mut c_void)))
        .collect();
    for (thumb, ..) in &kept {
        let mut source = RECT {
            left: bounds.x,
            top: bounds.y,
            right: bounds.right(),
            bottom: bounds.bottom(),
        };
        let mut size = SIZE { cx: bounds.width, cy: bounds.height };
        // SAFETY: As `dwm_capture_loop` builds its visual.
        unsafe {
            (api.update_shared_visual)(
                thumb.0,
                std::ptr::null(),
                0,
                excluded.as_ptr(),
                excluded.len() as u32,
                &raw mut source,
                &raw mut size,
                1,
            )
        }
        .ok()
        .map_err(|e| e.to_string())?;
    }
    // SAFETY: Commits the tree to DWM.
    unsafe { device.Commit() }.map_err(|e| e.to_string())?;
    let (pool, session) = (|| -> windows::core::Result<_> {
        let item = GraphicsCaptureItem::CreateFromVisual(&root)?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            POOL_FRAMES,
            item.Size()?,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsBorderRequired(false)?;
        session.SetIsCursorCaptureEnabled(false)?;
        if let Some(every) = every {
            session.SetMinUpdateInterval(TimeSpan { duration: (every.as_nanos() / 100) as i64 })?;
        }
        session.StartCapture()?;
        Ok((pool, session))
    })()
    .map_err(|e| format!("session: {e}"))?;
    let mut frames = 0;
    let mut msg = MSG::default();
    let mut shown = Some(Instant::now());
    while !stop.load(Ordering::Relaxed) {
        // SAFETY: Messages of this thread.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        while let Ok(frame) = pool.TryGetNextFrame() {
            frames += 1;
            let _ = frame.Close();
        }
        if frames > 1 && shown.is_some_and(|since| since.elapsed() > HOST_SHOWN_FOR) {
            shown = None;
            // SAFETY: Hides this thread's own 1x1 window, as the loop does.
            let _ = unsafe { ShowWindow(host.0, SW_HIDE) };
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let _ = session.Close();
    let _ = pool.Close();
    Ok(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dcomp::DCompContext;
    use crate::dock_capture::{CaptureBackend, CropLock, DockCapture, adapter_for_rect};
    use crate::probe_dwm_visual::set_excluded_from_live_preview;
    use std::sync::atomic::AtomicU32;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, InvalidateRect,
        PAINTSTRUCT, UpdateWindow,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, RegisterClassW, WM_PAINT, WNDCLASSW, WS_EX_TOPMOST,
    };

    static BG_COLORREF: AtomicU32 = AtomicU32::new(0x00FF_B400); // Cyan #00B4FF

    /// Back on the screen over a game, a glass is handed the game as it is now, not as it was up to
    /// a second ago, when the capture resting under it last looked.
    #[test]
    fn a_glass_back_over_something_that_moves_waits_for_it_as_it_is_now() {
        let ms = Duration::from_millis;
        let unseen = Rest::Unseen.interval();
        assert!(moved_on_since(Some(ms(700)), unseen), "a frame a second: the game moved on");
        assert!(moved_on_since(Some(ms(1030)), unseen), "the next one is just due");
        assert!(!moved_on_since(Some(ms(5000)), unseen), "nothing moved for long: nothing will");
        assert!(!moved_on_since(Some(ms(10)), unseen), "as good as now");
        assert!(!moved_on_since(None, unseen), "none came yet, and the first is handed over");
        assert!(moved_on_since(Some(ms(50)), Rest::Awake.interval()));
        assert!(!moved_on_since(Some(ms(300)), Rest::Awake.interval()), "still, for a moment");
        let asked = Instant::now();
        assert!(!awaits_newer(None, None, asked));
        assert!(awaits_newer(Some(asked), asked.checked_sub(ms(700)), asked + ms(5)));
        assert!(!awaits_newer(Some(asked), Some(asked + ms(9)), asked + ms(9)), "it came");
        assert!(!awaits_newer(Some(asked), None, asked + NEWER_FRAME_WAIT), "never for long");
    }

    /// Back on the screen after a game came to the front, a glass is shown nothing of the app that
    /// was in front before: it waits for the visual built with the game, or for a frame where the
    /// game alone is behind it, and for no longer than `WOKEN_WAIT_MAX`.
    #[test]
    fn a_glass_back_on_the_screen_waits_for_the_windows_now_in_front() {
        let now = Instant::now();
        let mut waiting = None;
        assert!(!still_waits(&mut waiting, false, false, now), "it never woke to wait");
        waiting = Some(now);
        assert!(still_waits(&mut waiting, false, false, now), "the visual is being built");
        assert!(
            still_waits(&mut waiting, false, false, now + WOKEN_WAIT_MAX / 2),
            "still being built"
        );
        assert!(!still_waits(&mut waiting, true, false, now), "built");
        assert!(waiting.is_none(), "and then it waits no more");
        waiting = Some(now);
        assert!(!still_waits(&mut waiting, false, true, now), "the game alone is behind it");
        waiting = Some(now);
        assert!(
            !still_waits(&mut waiting, false, false, now + WOKEN_WAIT_MAX),
            "never for longer"
        );
        // Something small floating over the apps came up meanwhile: nothing to wait for.
        let crop = [ScreenRect::new(400, 300, 500, 200)];
        let place = |w| ScreenRect::new(0, 0, w, 1080);
        let behind = [(9, place(450)), (8, place(1920)), (7, place(450))];
        assert_eq!(worth_waiting_for(&behind, &crop, |raw| raw != 7), [8, 7]);
        // The visual had the other app in front; now the game is.
        let (game, other, desktop) = (3, 2, 1);
        assert!(!has_windows_in_order(&[other, desktop], &[game, other, desktop]));
        assert!(has_windows_in_order(&[game, other, desktop], &[game, other, desktop]));
    }

    #[test]
    fn a_crop_stops_following_the_desktop_once_nothing_moves_behind_it() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut clock = LaneClock::default();
        clock.wait(7, CapturePace::Live, at(0));
        assert!(clock.follows(at(0)), "not looked at yet");
        clock.looked(at(0), true);
        assert!(clock.follows(at(5000)), "the last look found a change");
        clock.looked(at(5000), false);
        clock.looked(at(5900), false);
        assert!(clock.follows(at(5900)));
        assert!(!clock.follows(at(6000)), "a second of the same");
        clock.looked(at(6100), true);
        assert!(clock.follows(at(6100)), "the first change brings it back");

        clock.looked(at(6200), false);
        assert!(!clock.follows(at(8000)));
        clock.wait(7, CapturePace::Asleep, at(8000));
        clock.wait(7, CapturePace::Live, at(8100));
        assert!(clock.follows(at(8100)), "awake again");
        clock.looked(at(8100), false);
        clock.wait(8, CapturePace::Live, at(9900));
        assert!(clock.follows(at(9900)), "another client in its place");
    }

    /// The last change there is, with nothing after it to be seen by.
    #[test]
    fn a_look_that_finds_the_crop_taken_is_still_to_be_made() {
        let now = Instant::now();
        let failed = |code: HRESULT| Err::<Option<()>, _>(windows::core::Error::from(code));
        let mut clock = LaneClock::default();
        clock.went(now, &Ok(Some(())));
        assert!(!clock.behind && clock.tries_again_in().is_none());

        let waits: Vec<u128> = (0..9)
            .map(|_| {
                clock.went(now, &failed(CROP_TAKEN));
                assert!(clock.behind);
                clock.tries_again_in().expect("another try").as_millis()
            })
            .collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 64, 64, 64]);
        clock.went(now, &Ok(None::<()>));
        assert!(!clock.behind && clock.tries_again_in().is_none(), "it was looked at");

        // What will not be better in a moment is left for the next change.
        clock.went(now, &failed(E_FAIL));
        assert!(!clock.behind && clock.tries_again_in().is_none());
    }

    #[test]
    fn a_capture_rests_more_the_longer_nothing_moves() {
        let secs = Duration::from_secs;
        assert_eq!(Rest::after(secs(0), true), Rest::Light);
        assert_eq!(Rest::after(secs(4), true), Rest::Light);
        assert_eq!(Rest::after(secs(5), true), Rest::Deep);
        assert!(Rest::Awake.interval().is_none());
        assert!(Rest::Light.interval() < Rest::Deep.interval());
        // With no glass to be seen it rests as soon, and more.
        assert_eq!(Rest::after(secs(4), false), Rest::Light);
        assert_eq!(Rest::after(secs(5), false), Rest::Unseen);
        assert!(Rest::Deep.interval() < Rest::Unseen.interval());
    }

    #[test]
    #[ignore = "captures the second display"]
    fn a_menu_that_closed_leaves_none_of_its_pictures_behind() {
        use windows::Win32::Graphics::Dxgi::{
            DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
        };
        let _screen = the_screen();
        let (x, y) = test_monitor_origin();
        let adapter = adapter_for_rect(ScreenRect::new(x, y, 64, 64)).expect("an adapter");
        let memory: IDXGIAdapter3 = adapter.cast().expect("one that tells what is used");
        let used = || {
            let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            // SAFETY: Fills the structure with what this process has on the display's adapter.
            unsafe { memory.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
                .expect("what is used");
            info.CurrentUsage
        };
        let dock = DockCapture::start_dwm_visual(HWND::default(), &[], adapter).expect("a capture");
        dock.request(ScreenRect::new(x, y, 64, 64), (64, 64));
        let opened = || {
            let launcher = dock.source().subscribe(HWND::default()).expect("a place");
            let all = ScreenRect::new(x, y, 1280, 720);
            launcher.request(all, (1280, 720));
            let deadline = Instant::now() + Duration::from_secs(3);
            while launcher.with_frame(true, |frame| frame.is_some()) != Some(true) {
                assert!(Instant::now() < deadline, "its first picture came");
                pump(20);
            }
            let open = used();
            drop(launcher);
            pump(SPARE_FOR.as_millis() as u64 * 2 + 500);
            open
        };
        // The frames of the capture's own pool, which Windows makes as they are needed, are there
        // once one menu has been: they stay as long as it does.
        opened();
        let before = used();
        let open = opened();
        assert!(open > before + 4 * 1024 * 1024, "{before} and {open}");
        let after = used();
        assert!(after < before + 1024 * 1024, "{before}, open {open}, then {after}");
    }

    #[test]
    fn a_dragged_window_goes_back_into_the_visual_once_let_go_and_still() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut hold = Hold::new(at(0));
        assert_eq!(hold.leaves_in(at(5000)), None, "still held");
        assert!(!hold.lost(at(999), || panic!("asked too soon")));
        assert!(!hold.lost(at(1000), || true), "held still");
        assert!(!hold.lost(at(1500), || panic!("asked over and over")));
        assert!(hold.lost(at(2000), || false), "nobody said it was let go");

        hold.let_go(at(2000));
        hold.moved_at = at(2030);
        hold.let_go(at(2080));
        assert!(!hold.leaving, "it moved as it was let go: its last frame is yet to come");
        hold.let_go(at(2090));
        assert!(hold.leaving);
        assert!(!hold.lost(at(9000), || panic!("already let go")));
        hold.take();
        assert!(!hold.leaving, "taken again before it was back in the visual");
        assert_eq!(hold.leaves_in(at(9000)), None);
    }

    #[test]
    fn a_change_is_behind_the_glass_only_where_the_glass_is() {
        let at = |x: i32, y: i32| ScreenRect::new(x, y, 100, 100);
        let glass = [ScreenRect::new(0, 900, 1000, 100), ScreenRect::new(0, 0, 1000, 30)];
        let (dock, middle, bar) = (at(50, 850), at(400, 400), at(300, 10));
        let built = [(1, dock), (2, middle), (3, bar)];
        let same = |now: &[(isize, ScreenRect)]| same_behind_glass(&built, now, &glass);
        assert!(same(&built));
        // Opened, moved, closed or brought forward where no glass is.
        assert!(same(&[(4, middle), (1, dock), (2, at(500, 300)), (3, bar)]));
        assert!(same(&[(2, middle), (1, dock), (3, bar)]));
        assert!(same(&[(1, dock), (3, bar)]));
        // One from behind it closed: the visual has it no more.
        assert!(same(&[(2, middle), (3, bar)]));
        // Opened behind it, or came there.
        assert!(!same(&[(4, dock), (1, dock), (2, middle), (3, bar)]));
        assert!(!same(&[(1, dock), (2, at(400, 850)), (3, bar)]));
        // Left it, or moved along it: seen where it was.
        assert!(!same(&[(1, middle), (2, middle), (3, bar)]));
        assert!(!same(&[(1, at(60, 850)), (2, middle), (3, bar)]));
        // Another order behind it.
        assert!(!same_behind_glass(&[(1, dock), (5, dock)], &[(5, dock), (1, dock)], &glass));
        assert!(same_behind_glass(&built, &[], &glass), "nothing shown");
        assert!(!same_behind_glass(&[], &built, &glass), "never built");
    }

    #[test]
    fn a_change_elsewhere_is_looked_at_again_for_a_while_and_then_built_once() {
        let since = Instant::now();
        let at = |ms: u64| since + Duration::from_millis(ms);
        let next = |looked: u64| Elsewhere { since, looked: at(looked) }.next();
        assert_eq!(next(0), at(30));
        assert_eq!(next(300), at(330));
        assert_eq!(next(330), at(1500), "sure by now");
    }

    #[test]
    fn the_visual_is_out_of_date_once_a_window_is_over_another_it_was_under() {
        let built = [1, 2, 3, 4];
        assert!(has_windows_in_order(&built, &[1, 2, 3, 4]));
        assert!(has_windows_in_order(&built, &[2, 4]), "one that went shows by itself");
        assert!(has_windows_in_order(&built, &[]), "nothing behind the crops");
        assert!(!has_windows_in_order(&built, &[3, 1, 2, 4]), "one came to the front");
        assert!(!has_windows_in_order(&built, &[1, 5, 2]), "a new one");
        assert!(!has_windows_in_order(&[], &[1]));
    }

    #[test]
    fn the_window_in_front_is_the_one_that_hides_all_else_behind_a_crop() {
        let display = ScreenRect::new(0, 0, 1920, 1080);
        let maximized = ScreenRect::new(0, 28, 1920, 1052);
        let (bar, dock) = (
            ScreenRect::new(0, 0, 1920, 40),
            ScreenRect::new(600, 940, 720, 140),
        );
        let beside = ScreenRect::new(700, 900, 300, 100);
        let front = |windows: &[(isize, ScreenRect)]| window_in_front(windows, &[bar, dock]);
        assert_eq!(front(&[(1, maximized), (2, display)]), Some(1), "the Dock's");
        assert_eq!(front(&[(1, display)]), Some(1), "full screen");
        assert_eq!(front(&[(3, beside), (1, maximized)]), None, "one in the way");
        assert_eq!(front(&[(3, beside)]), None, "the desktop shows beside it");
        assert_eq!(front(&[]), None);
        assert!(!covers(display, ScreenRect::default()), "no crop");
    }

    #[test]
    fn the_overlays_last_frame_stays_only_while_the_visual_is_rebuilt_and_never_long() {
        let ms = Duration::from_millis;
        assert!(
            keeps_last_feed(ms(0), true, false),
            "settling: the desktop under it is stale"
        );
        assert!(
            keeps_last_feed(ms(50), false, true),
            "a rebuild pending: the same"
        );
        assert!(
            !keeps_last_feed(ms(0), false, false),
            "the desktop is current: it goes at once"
        );
        assert!(
            !keeps_last_feed(FEED_LINGER_MAX, true, true),
            "never past the cap"
        );
    }

    #[test]
    fn a_crop_takes_the_part_of_the_overlay_that_covers_most_of_it() {
        let dock = ScreenRect::new(100, 900, 600, 120);
        let menu = ScreenRect::new(300, 850, 200, 100);
        let dock_part = OverlayFeedPart { rect: dock, dst: (0, 100) };
        let menu_part = OverlayFeedPart { rect: menu, dst: (0, 0) };
        assert_eq!(overlay_part(&[menu_part, dock_part], dock), Some((dock, dock_part)));
        assert_eq!(
            overlay_part(&[menu_part, dock_part], ScreenRect::new(0, 950, 150, 40)),
            Some((ScreenRect::new(100, 950, 50, 40), dock_part)),
            "clipped to the crop"
        );
        assert_eq!(overlay_part(&[dock_part], ScreenRect::new(0, 0, 50, 50)), None);
        assert_eq!(overlay_part(&[], dock), None, "nothing written");
    }

    #[test]
    fn the_exclusion_list_takes_each_window_once_with_transient_ones_last() {
        assert_eq!(
            exclusion_list(1, &[2, 0, 1], [3, 2], &[9, 3, 0]),
            vec![1, 2, 3, 9],
            "duplicates and zero handles are dropped"
        );
        assert_eq!(
            exclusion_list(1, &[2], [3], &[]),
            vec![1, 2, 3],
            "no transient windows leaves the fixed list as it was"
        );
    }

    /// Shows a test window instantly: the default DWM fade-in would deliver blended frames.
    unsafe fn show_without_transition(hwnd: HWND) {
        let disable: i32 = 1;
        // SAFETY: `hwnd` is a live test window; the attribute is a 4-byte BOOL.
        unsafe {
            let _ = windows::Win32::Graphics::Dwm::DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const disable).cast(),
                size_of::<i32>() as u32,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }

    unsafe extern "system" fn test_paint_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: Paints test window with color stored in `BG_COLORREF` or `GWLP_USERDATA`.
            unsafe {
                let color = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                ) as u32;
                let cref = if color == 0 {
                    BG_COLORREF.load(Ordering::Acquire)
                } else {
                    color
                };
                let hdc = BeginPaint(hwnd, &mut ps);
                if !hdc.is_invalid() {
                    let brush = CreateSolidBrush(COLORREF(cref));
                    let _ = FillRect(hdc, &ps.rcPaint, brush);
                    let _ = DeleteObject(HGDIOBJ(brush.0));
                    let _ = EndPaint(hwnd, &ps);
                }
            }
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }

    fn pump(ms: u64) {
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut msg = MSG::default();
        while Instant::now() < deadline {
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let rem = deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(10) as u32;
                if rem > 0 {
                    MsgWaitForMultipleObjectsEx(None, rem, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
    }

    fn read_center_rgb(
        device: &ID3D11Device,
        context: &windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
        crop: &crate::dock_capture::SharedCrop,
        width: u32,
        height: u32,
    ) -> (u8, u8, u8) {
        let tex = crop.open(device).expect("open SharedCrop on reader device");
        let mutex: windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex =
            tex.cast().expect("keyed mutex");
        let _lock = CropLock::acquire(&mutex)
            .expect("acquire mutex")
            .expect("mutex acquired");
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: desc.SampleDesc,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe {
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .expect("staging");
            let staging = staging.unwrap();
            context.CopyResource(&staging, &tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map");
            let cx = (width / 2) as usize;
            let cy = (height / 2) as usize;
            let row = std::slice::from_raw_parts(
                mapped
                    .pData
                    .cast::<u8>()
                    .add(cy * mapped.RowPitch as usize)
                    .cast::<u32>(),
                desc.Width as usize,
            );
            let px = row[cx];
            context.Unmap(&staging, 0);
            (
                ((px >> 16) & 0xFF) as u8,
                ((px >> 8) & 0xFF) as u8,
                (px & 0xFF) as u8,
            )
        }
    }

    /// Held by a test for as long as it has windows on the screen and looks at them: two captures at
    /// once hold each other up, and one would see what the other shows.
    fn the_screen() -> std::sync::MutexGuard<'static, ()> {
        static SCREEN: std::sync::Mutex<()> = std::sync::Mutex::new(());
        // A test that failed leaves nothing behind that matters to the next.
        SCREEN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Top-left corner of the monitor the live test draws on: a secondary monitor when there
    /// is one, so a fullscreen game or video on the primary cannot cover the test windows.
    fn test_monitor_origin() -> (i32, i32) {
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
        };
        unsafe extern "system" fn collect(
            monitor: HMONITOR,
            _: HDC,
            _: *mut RECT,
            data: LPARAM,
        ) -> windows::core::BOOL {
            // SAFETY: `data` is the `Vec` owned by the caller for the whole enumeration.
            let found = unsafe { &mut *(data.0 as *mut Vec<(i32, i32, bool)>) };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            // SAFETY: `monitor` comes from the enumeration; `info` is a sized MONITORINFO.
            if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
                let primary =
                    info.dwFlags & windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY != 0;
                found.push((info.rcMonitor.left, info.rcMonitor.top, primary));
            }
            true.into()
        }
        let mut found: Vec<(i32, i32, bool)> = Vec::new();
        // SAFETY: The callback only writes into `found`, which outlives the call.
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM(&raw mut found as isize));
        }
        found
            .iter()
            .find(|m| !m.2)
            .or(found.first())
            .map_or((0, 0), |m| (m.0, m.1))
    }

    #[test]
    fn dwm_visual_capture_keeps_wda_none_excludes_dock_and_menu_updates_live_and_idles_zero() {
        let _screen = the_screen();
        // Physical pixels everywhere, so the windows and the ROIs agree on any monitor scale.
        // SAFETY: Only this test thread's DPI context changes; the harness thread ends with it.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let (ox, oy) = test_monitor_origin();
        let at = |x: i32, y: i32, w: i32, h: i32| ScreenRect::new(ox + x, oy + y, w, h);
        let Some(adapter) = adapter_for_rect(at(0, 0, 320, 240)) else {
            return;
        };
        let Some((reader_dev, reader_ctx)) = DCompContext::create_hardware(Some(&adapter)) else {
            return;
        };

        BG_COLORREF.store(0x00FF_B400, Ordering::Release); // #00B4FF cyan
        let (bg, dock, menu) = unsafe {
            let hmod = GetModuleHandleW(None).unwrap();
            let cls = w!("MakoDwmCaptureTestWin");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_paint_proc),
                hInstance: hmod.into(),
                lpszClassName: cls,
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let make = |ex, x, y, w, h, color: u32| {
                let hwnd = CreateWindowExW(
                    ex,
                    cls,
                    w!("MakoTest"),
                    WS_POPUP,
                    x,
                    y,
                    w,
                    h,
                    None,
                    None,
                    Some(hmod.into()),
                    None,
                )
                .unwrap();
                windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                    hwnd,
                    windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                    color as isize,
                );
                let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
                show_without_transition(hwnd);
                let _ = UpdateWindow(hwnd);
                OwnedHwnd(hwnd)
            };

            // Topmost so the user's own windows cannot repaint the ROI during the idle check.
            let bg = make(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                ox,
                oy,
                320,
                240,
                0,
            );
            let dock = make(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                ox + 60,
                oy + 60,
                120,
                80,
                0x00FF_00FF, // magenta
            );
            let menu = make(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                ox + 80,
                oy + 40,
                100,
                100,
                0x0000_FFFF, // yellow
            );
            (bg, dock, menu)
        };

        assert!(set_excluded_from_live_preview(dock.0, true));
        assert!(set_excluded_from_live_preview(menu.0, true));
        pump(60);

        let Ok(dock_cap) = DockCapture::start_dwm_visual(dock.0, &[], adapter) else {
            // Skip cleanly on OS builds where DWM private ordinals are unavailable.
            return;
        };
        assert_eq!(dock_cap.backend(), CaptureBackend::DwmVisual);
        assert!(dock_cap.source().uses_dwm_visual());

        // (a) Verify BOTH Dock and Menu are in WDA_NONE (affinity == 0, visible to OBS/Lightshot).
        let (mut dock_aff, mut menu_aff) = (u32::MAX, u32::MAX);
        unsafe {
            let _ = GetWindowDisplayAffinity(dock.0, &mut dock_aff);
            let _ = GetWindowDisplayAffinity(menu.0, &mut menu_aff);
        }
        assert_eq!(dock_aff, 0, "Dock must stay in WDA_NONE");
        assert_eq!(menu_aff, 0, "Context Menu must stay in WDA_NONE");

        // Subscribe Context Menu (slot 1) BEFORE requesting so both Dock and Menu are excluded.
        let menu_cap = dock_cap.source().subscribe(menu.0).expect("subscribe menu");
        let dock_roi = at(60, 60, 120, 80);
        let menu_roi = at(80, 40, 100, 100);
        dock_cap.request(dock_roi, (128, 96));
        menu_cap.request(menu_roi, (128, 128));

        // (b1) Wait for initial cyan (#00B4FF) crops with ZERO magenta/yellow feedback loop.
        let mut dock_rgb = None;
        let mut menu_rgb = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && (dock_rgb.is_none() || menu_rgb.is_none()) {
            pump(25);
            if dock_rgb.is_none() {
                dock_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        let rgb = read_center_rgb(
                            &reader_dev,
                            &reader_ctx,
                            &f.crop,
                            f.region.width as u32,
                            f.region.height as u32,
                        );
                        // Black is a screen the test's windows are not on yet: a slow PC's first.
                        dock_rgb = (rgb != (0, 0, 0)).then_some(rgb);
                    }
                });
            }
            if menu_rgb.is_none() {
                menu_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        let rgb = read_center_rgb(
                            &reader_dev,
                            &reader_ctx,
                            &f.crop,
                            f.region.width as u32,
                            f.region.height as u32,
                        );
                        // Black is a screen the test's windows are not on yet: a slow PC's first.
                        menu_rgb = (rgb != (0, 0, 0)).then_some(rgb);
                    }
                });
            }
        }
        assert_eq!(
            dock_rgb,
            Some((0, 180, 255)),
            "Dock crop must show live cyan backdrop with zero magenta feedback"
        );
        assert_eq!(
            menu_rgb,
            Some((0, 180, 255)),
            "Menu crop must show live cyan backdrop with zero yellow/magenta feedback"
        );

        // (b2) Update backdrop live to lime green (#00DC50, COLORREF 0x0050DC00) and confirm live GPU update.
        BG_COLORREF.store(0x0050_DC00, Ordering::Release);
        unsafe {
            let _ = InvalidateRect(Some(bg.0), None, true);
            let _ = UpdateWindow(bg.0);
        }
        let mut updated_dock_rgb = None;
        let mut updated_menu_rgb = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline
            && (updated_dock_rgb.is_none() || updated_menu_rgb.is_none())
        {
            pump(25);
            if updated_dock_rgb.is_none() {
                dock_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        let rgb = read_center_rgb(
                            &reader_dev,
                            &reader_ctx,
                            &f.crop,
                            f.region.width as u32,
                            f.region.height as u32,
                        );
                        if rgb == (0, 220, 80) {
                            updated_dock_rgb = Some(rgb);
                        }
                    }
                });
            }
            if updated_menu_rgb.is_none() {
                menu_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        let rgb = read_center_rgb(
                            &reader_dev,
                            &reader_ctx,
                            &f.crop,
                            f.region.width as u32,
                            f.region.height as u32,
                        );
                        if rgb == (0, 220, 80) {
                            updated_menu_rgb = Some(rgb);
                        }
                    }
                });
            }
        }
        assert_eq!(
            updated_dock_rgb,
            Some((0, 220, 80)),
            "Live backdrop change must propagate to Dock GPU crop without feedback loop"
        );
        assert_eq!(
            updated_menu_rgb,
            Some((0, 220, 80)),
            "Live backdrop change must propagate to Menu GPU crop without feedback loop"
        );

        // (c) Static scene idle check: wait past the initial host hide (`HOST_SHOWN_FOR`) and
        // drain any queued update, then confirm 0 new frames over 750ms.
        pump(250);
        let _ = dock_cap.with_frame(true, |_| {});
        let _ = menu_cap.with_frame(true, |_| {});
        let mut idle_wakes = Vec::new();
        let idle_end = Instant::now() + Duration::from_millis(750);
        while Instant::now() < idle_end {
            pump(50);
            if let Some(rgb) = dock_cap.with_frame(true, |frame| {
                frame.map(|f| {
                    read_center_rgb(
                        &reader_dev,
                        &reader_ctx,
                        &f.crop,
                        f.region.width as u32,
                        f.region.height as u32,
                    )
                })
            }) {
                idle_wakes.push(("dock", rgb));
            }
            if let Some(rgb) = menu_cap.with_frame(true, |frame| {
                frame.map(|f| {
                    read_center_rgb(
                        &reader_dev,
                        &reader_ctx,
                        &f.crop,
                        f.region.width as u32,
                        f.region.height as u32,
                    )
                })
            }) {
                idle_wakes.push(("menu", rgb));
            }
        }
        assert!(
            idle_wakes.is_empty(),
            "Static scene must deliver 0 GPU frames in idle (got {}: {idle_wakes:?})",
            idle_wakes.len()
        );

        // (c2) Asleep, a crop gets nothing however the desktop changes; awake again, it has the
        // last of it at once, though nothing changes any more.
        use crate::dock_capture::CapturePace;
        let paint = |color: u32| unsafe {
            BG_COLORREF.store(color, Ordering::Release);
            let _ = InvalidateRect(Some(bg.0), None, true);
            let _ = UpdateWindow(bg.0);
        };
        dock_cap.set_pace(CapturePace::Asleep);
        menu_cap.set_pace(CapturePace::Asleep);
        pump(60);
        for color in [0x0000_FFFF, 0x00FF_0000, 0x0050_DC00, 0x00FF_FF00] {
            paint(color);
            pump(60);
        }
        assert!(
            dock_cap.with_frame(true, |_| ()).is_none()
                && menu_cap.with_frame(true, |_| ()).is_none(),
            "a sleeping crop was drawn"
        );
        dock_cap.set_pace(CapturePace::Live);
        assert_eq!(
            wait_for_center(
                &dock_cap,
                (&reader_dev, &reader_ctx),
                (0, 255, 255),
                Duration::from_millis(400)
            ),
            Some((0, 255, 255)),
            "the last change must be there on waking"
        );
        // Slow, one change is seen without another having to follow it.
        menu_cap.set_pace(CapturePace::Slow);
        pump(40);
        paint(0x0050_DC00);
        assert_eq!(
            wait_for_center(
                &menu_cap,
                (&reader_dev, &reader_ctx),
                (0, 220, 80),
                Duration::from_secs(1)
            ),
            Some((0, 220, 80)),
            "a slow crop must catch up with the last change"
        );
        menu_cap.set_pace(CapturePace::Live);
        pump(150);

        // (c3) A hidden Dock sleeps through rebuild after rebuild, and comes back in the middle of
        // one (a window goes into it): its glass starts from the desktop as it was right before
        // that rebuild, never from one long gone.
        for (color, want) in [
            (0x0000_FFFF, (255, 255, 0)),
            (0x00FF_0000, (0, 0, 255)),
            (0x0050_DC00, (0, 220, 80)),
        ] {
            dock_cap.set_pace(CapturePace::Asleep);
            menu_cap.set_pace(CapturePace::Asleep);
            pump(150);
            dock_cap.request_visual_refresh();
            pump(30);
            // The last change there is falls inside the first rebuild; then nothing moves.
            paint(color);
            pump(300);
            let _ = dock_cap.with_frame(true, |_| {});
            dock_cap.request_visual_refresh();
            pump(20);
            dock_cap.set_pace(CapturePace::Live);
            let woke = Instant::now();
            let mut seen: Vec<(u128, (u8, u8, u8))> = Vec::new();
            // Until one comes, and then for as long again.
            let mut until = woke + Duration::from_millis(300) * slower();
            while Instant::now() < until {
                if seen.len() == 1 {
                    until = woke + Duration::from_millis(seen[0].0 as u64 + 300);
                }
                pump(5);
                dock_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        let size = (f.region.width as u32, f.region.height as u32);
                        seen.push((
                            woke.elapsed().as_millis(),
                            read_center_rgb(&reader_dev, &reader_ctx, &f.crop, size.0, size.1),
                        ));
                    }
                });
            }
            assert!(
                !seen.is_empty() && seen.iter().all(|(_, rgb)| *rgb == want),
                "a crop awake again showed an old desktop, not {want:?}: {seen:?}"
            );
        }
        menu_cap.set_pace(CapturePace::Live);
        pump(150);

        // (c4) The desktop moves where no crop is, so the capture rests: the next change behind
        // a crop still comes by itself, soon, and the ones after it at full pace.
        let aside = unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                w!("MakoDwmCaptureTestWin"),
                w!("MakoTestAside"),
                WS_POPUP,
                ox + 240,
                oy + 180,
                40,
                30,
                None,
                None,
                Some(GetModuleHandleW(None).unwrap().into()),
                None,
            )
            .unwrap();
            show_without_transition(hwnd);
            OwnedHwnd(hwnd)
        };
        dock_cap.request_visual_refresh();
        pump(300);
        for round in 0..3u32 {
            // The last time long enough for the deep rest.
            for tick in 0..if round == 2 { 420u32 } else { 90 } {
                unsafe {
                    windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                        aside.0,
                        windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                        (0x0010_1010 + tick) as isize,
                    );
                    let _ = InvalidateRect(Some(aside.0), None, true);
                }
                pump(16);
            }
            let _ = dock_cap.with_frame(true, |_| {});
            for (color, want) in [
                (0x0000_FFFF, (255, 255, 0)),
                (0x00FF_0000, (0, 0, 255)),
                (0x0050_DC00, (0, 220, 80)),
            ] {
                let painted = Instant::now();
                paint(color);
                assert_eq!(
                    wait_for_center(
                        &dock_cap,
                        (&reader_dev, &reader_ctx),
                        want,
                        Duration::from_millis(400)
                    ),
                    Some(want),
                    "round {round}: a change must reach a resting crop"
                );
                eprintln!("resting round {round}: seen in {:?}", painted.elapsed());
            }
        }
        drop(aside);

        // (d) Window churn reaches the shared visual only through a visual refresh, and DWM's
        // first compositions after that refresh are partial (bare wallpaper where windows are).
        // A shown window must arrive, and no refresh may ever publish a partial frame.
        let reader = (&reader_dev, &reader_ctx);
        let late = unsafe {
            let hmod = GetModuleHandleW(None).unwrap();
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                w!("MakoDwmCaptureTestWin"),
                w!("MakoTestLate"),
                WS_POPUP,
                dock_roi.x,
                dock_roi.y,
                dock_roi.width,
                dock_roi.height,
                None,
                None,
                Some(hmod.into()),
                None,
            )
            .unwrap();
            windows::Win32::UI::WindowsAndMessaging::SetWindowLongPtrW(
                hwnd,
                windows::Win32::UI::WindowsAndMessaging::GWLP_USERDATA,
                0x0000_00FF, // red
            );
            OwnedHwnd(hwnd)
        };
        dock_cap.request_visual_refresh();
        unsafe { show_without_transition(late.0) };
        assert_eq!(
            wait_for_center(&dock_cap, reader, (255, 0, 0), Duration::from_secs(2)),
            Some((255, 0, 0)),
            "a window shown before a visual refresh must reach the crop"
        );
        for round in 0..6 {
            pump(250);
            let _ = dock_cap.with_frame(true, |_| {});
            let started = Instant::now();
            dock_cap.request_visual_refresh();
            let mut seen = Vec::new();
            while started.elapsed() < Duration::from_millis(400) {
                pump(5);
                dock_cap.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        seen.push((
                            started.elapsed().as_millis(),
                            read_center_rgb(
                                reader.0,
                                reader.1,
                                &f.crop,
                                f.region.width as u32,
                                f.region.height as u32,
                            ),
                        ));
                    }
                });
            }
            assert!(
                seen.iter().all(|(_, rgb)| *rgb == (255, 0, 0)),
                "refresh round {round} published a partial composition: {seen:?}"
            );
        }

        // (e) The window-animation overlay's frames reach the crops through its feed, at once and
        // with no visual refresh; the feed's end gives the crop back to the desktop (no rebuild
        // pending, so nothing keeps the last frame).
        let size = (dock_roi.width as u32, dock_roi.height as u32);
        let feed = Arc::new(SharedCrop::new(&reader_dev, size, false).expect("feed texture"));
        let green = vec![0xFF00_FF00u32; (size.0 * size.1) as usize];
        let mut solid = None;
        // SAFETY: `green` holds `size.0 * size.1` texels and outlives the call.
        unsafe {
            reader_dev
                .CreateTexture2D(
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
                        ..Default::default()
                    },
                    Some(&D3D11_SUBRESOURCE_DATA {
                        pSysMem: green.as_ptr().cast(),
                        SysMemPitch: size.0 * 4,
                        SysMemSlicePitch: 0,
                    }),
                    Some(&mut solid),
                )
                .expect("solid green");
        }
        let solid = solid.expect("solid green");
        {
            let _lock = CropLock::acquire(feed.mutex())
                .expect("feed lock")
                .expect("feed locked");
            // SAFETY: Same size and format, under the feed's keyed mutex.
            unsafe {
                reader_ctx.CopyResource(feed.texture(), &solid);
                reader_ctx.Flush();
            }
        }
        pump(250);
        let _ = dock_cap.with_frame(true, |_| {});
        let fed_at = Instant::now();
        dock_cap
            .source()
            .feed_overlay(&feed, vec![OverlayFeedPart { rect: dock_roi, dst: (0, 0) }]);
        assert_eq!(
            wait_for_center(&dock_cap, reader, (0, 255, 0), Duration::from_millis(500)),
            Some((0, 255, 0)),
            "the overlay's frame reaches the crop through its feed"
        );
        assert!(
            fed_at.elapsed() < Duration::from_millis(150) * slower(),
            "the overlay's frame reaches the crop at once, not after a rebuild: {:?}",
            fed_at.elapsed()
        );
        dock_cap.source().end_overlay_feed();
        assert_eq!(
            wait_for_center(&dock_cap, reader, (255, 0, 0), Duration::from_millis(600)),
            Some((255, 0, 0)),
            "the feed's end gives the crop back to the desktop"
        );

        // (f) A window that moves. The shared visual keeps it where it was when it was built, so
        // without `hear` the crop stays as it is: the Dock went on showing a window long gone.
        use crate::window_moves::WindowMove;
        let (window, desktop) = ((255, 0, 0), (0, 220, 80));
        let soon = Duration::from_millis(400);
        let put = |x: i32| {
            // SAFETY: Moves this test's own window without activating it.
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{
                    SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
                };
                let flags = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER;
                let _ = SetWindowPos(late.0, None, x, dock_roi.y, 0, 0, flags);
            }
            dock_cap.source().hear(WindowMove::Moved(late.0));
        };
        let (under, away) = (dock_roi.x, dock_roi.right() + 10);
        put(away);
        assert_eq!(wait_for_center(&dock_cap, reader, desktop, soon), Some(desktop), "it left");
        put(under);
        assert_eq!(wait_for_center(&dock_cap, reader, window, soon), Some(window), "it came back");
        pump(700);

        // Dragged, it is followed step by step: never a step back, never the glass standing still.
        dock_cap.source().hear(WindowMove::DragStarted(late.0));
        for round in 0..3 {
            for (to, want) in [(away, desktop), (under, window)] {
                let _ = dock_cap.with_frame(true, |_| {});
                put(to);
                let at = Instant::now();
                assert_eq!(
                    wait_for_center(&dock_cap, reader, want, soon),
                    Some(want),
                    "round {round}: the glass follows a window while it is dragged"
                );
                eprintln!("dragged round {round}: seen in {:?}", at.elapsed());
                pump(150);
            }
        }

        // The Dock is hidden under the window; dragged away and let go, it is back at once, and
        // its glass never has the window in it again.
        dock_cap.set_pace(CapturePace::Asleep);
        pump(50);
        put(away);
        pump(50);
        dock_cap.source().hear(WindowMove::DragEnded(late.0));
        dock_cap.set_pace(CapturePace::Live);
        let woke = Instant::now();
        let mut seen = Vec::new();
        let long = Duration::from_millis(900);
        let mut until = woke + long * slower();
        while Instant::now() < until {
            pump(5);
            dock_cap.with_frame(true, |frame| {
                if let Some(f) = frame {
                    let size = (f.region.width as u32, f.region.height as u32);
                    let rgb = read_center_rgb(reader.0, reader.1, &f.crop, size.0, size.1);
                    seen.push((woke.elapsed().as_millis(), rgb));
                }
            });
            if seen.len() == 1 {
                until = until.min(woke + Duration::from_millis(seen[0].0 as u64) + long);
            }
        }
        assert!(
            !seen.is_empty() && seen.iter().all(|(_, rgb)| *rgb == desktop),
            "back from hiding, the glass showed the window dragged away: {seen:?}"
        );
        // A machine without a GPU may deliver the first frame later than 100 ms (`slower`).
        if slower() == 1 {
            assert!(
                seen[0].0 < 100,
                "back from hiding, the first frame came late: {seen:?}"
            );
        }

        // All at rest again: nothing is drawn.
        pump(300);
        let _ = dock_cap.with_frame(true, |_| {});
        pump(600);
        assert!(dock_cap.with_frame(true, |_| ()).is_none(), "a frame with nothing moving");
    }

    /// Switching apps: Windows says which one is in front before that one is above the other: 47 ms
    /// before (Discord over Firefox), and 144 on a busy PC. A visual built in between has them in the old order, and
    /// once the animation's last frame left the Dock it flashed the app before until the next build.
    #[test]
    fn an_app_that_comes_up_late_never_leaves_the_one_before_in_the_glass() {
        let _screen = the_screen();
        use windows::Win32::UI::WindowsAndMessaging::{
            GWLP_USERDATA, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowLongPtrW,
            SetWindowPos,
        };
        // SAFETY: Only this test thread's DPI context changes; the harness thread ends with it.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let (ox, oy) = test_monitor_origin();
        let roi = ScreenRect::new(ox + 620, oy + 320, 160, 100);
        let Some(adapter) = adapter_for_rect(roi) else {
            return;
        };
        let Some((device, context)) = DCompContext::create_hardware(Some(&adapter)) else {
            return;
        };
        // SAFETY: Registers a class and creates this test's own windows, never activated.
        let [one, other] = unsafe {
            let hmod = GetModuleHandleW(None).unwrap();
            let cls = w!("MakoDwmCaptureOrderWin");
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_paint_proc),
                hInstance: hmod.into(),
                lpszClassName: cls,
                ..Default::default()
            });
            [0x00FF_0000u32, 0x0000_00FF].map(|color| {
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                    cls,
                    w!("MakoTestOrder"),
                    WS_POPUP,
                    roi.x - 20,
                    roi.y - 20,
                    roi.width + 40,
                    roi.height + 40,
                    None,
                    None,
                    Some(hmod.into()),
                    None,
                )
                .unwrap();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, color as isize);
                show_without_transition(hwnd);
                let _ = UpdateWindow(hwnd);
                OwnedHwnd(hwnd)
            })
        };
        let (blue, red, green) = ((0, 0, 255), (255, 0, 0), (0, 255, 0));
        let raise = |window: &OwnedHwnd| {
            // SAFETY: Puts this test's own window over its other one without activating it.
            let _ = unsafe {
                SetWindowPos(
                    window.0,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                )
            };
        };
        pump(60);
        let Ok(glass) = DockCapture::start_dwm_visual(HWND::default(), &[], adapter) else {
            return;
        };
        glass.request(roi, (160, 100));
        let reader = (&device, &context);
        assert_eq!(wait_for_center(&glass, reader, red, Duration::from_secs(3)), Some(red));

        let size = (roi.width as u32, roi.height as u32);
        let feed = Arc::new(SharedCrop::new(&device, size, true).expect("feed texture"));
        {
            let _lock = CropLock::acquire(feed.mutex()).expect("feed lock").expect("feed locked");
            // SAFETY: Clears the feed's own target, under its keyed mutex.
            unsafe {
                context.ClearRenderTargetView(feed.rtv().expect("feed target"), &[0.0, 1.0, 0.0, 1.0]);
                context.Flush();
            }
        }

        let mut coming = [(&one, blue, red), (&other, red, blue)].into_iter().cycle();
        for animated in [true, false] {
            for late in [0, 5, 31, 31, 60, 90, 150] {
                if late > 100 && !animated {
                    // Later than the visual is looked at: the tracker's second word is for that.
                    continue;
                }
                let (window, new, old) = coming.next().unwrap();
                pump(350);
                if animated {
                    glass
                        .source()
                        .feed_overlay(&feed, vec![OverlayFeedPart { rect: roi, dst: (0, 0) }]);
                    assert_eq!(
                        wait_for_center(&glass, reader, green, Duration::from_millis(500)),
                        Some(green)
                    );
                }
                // The word that it is in front, and then it is.
                let told = Instant::now();
                glass.source().request_visual_refresh();
                pump(late);
                raise(window);
                if animated {
                    pump(200);
                    glass.source().end_overlay_feed();
                }
                let mut seen: Vec<(u128, (u8, u8, u8))> = Vec::new();
                while told.elapsed() < Duration::from_millis(800) * slower() {
                    pump(4);
                    glass.with_frame(true, |frame| {
                        if let Some(f) = frame {
                            let rgb = read_center_rgb(&device, &context, &f.crop, size.0, size.1);
                            if seen.last().is_none_or(|(_, last)| *last != rgb) {
                                seen.push((told.elapsed().as_millis(), rgb));
                            }
                        }
                    });
                }
                eprintln!("animated={animated} up {late} ms late: {seen:?}");
                assert_eq!(
                    seen.last().map(|(_, rgb)| *rgb),
                    Some(new),
                    "animated={animated}, up {late} ms late: the glass kept the app before: {seen:?}"
                );
                // With no GPU, the last frame's time over the glass may run out first.
                if animated && slower() == 1 {
                    assert!(
                        seen.iter().all(|(_, rgb)| *rgb != old),
                        "up {late} ms late: the glass flashed the app before: {seen:?}"
                    );
                }
            }
        }
    }

    /// An app leaves full screen: its window moves, again and again, and is drawn anew meanwhile.
    /// The glass held still through each build of the visual, up to 126 ms behind the screen, with
    /// the video there had been. The Dock, asleep until then, comes back in the middle of it.
    #[test]
    fn the_glass_keeps_up_with_an_app_leaving_full_screen() {
        let _screen = the_screen();
        use crate::window_moves::WindowMove;
        use windows::Win32::UI::WindowsAndMessaging::{
            GWLP_USERDATA, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
        };
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let (ox, oy) = test_monitor_origin();
        let roi = ScreenRect::new(ox + 620, oy + 120, 160, 100);
        let adapter = adapter_for_rect(roi).unwrap();
        let (device, context) = DCompContext::create_hardware(Some(&adapter)).unwrap();
        let window = unsafe {
            let hmod = GetModuleHandleW(None).unwrap();
            let cls = w!("MakoDwmCaptureFsWin");
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_paint_proc),
                hInstance: hmod.into(),
                lpszClassName: cls,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                cls, w!("MakoTestFs"), WS_POPUP,
                roi.x - 100, roi.y - 60, 360, 220, None, None, Some(hmod.into()), None,
            ).unwrap();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0x0000_00FF);
            show_without_transition(hwnd);
            let _ = UpdateWindow(hwnd);
            OwnedHwnd(hwnd)
        };
        let paint = |color: u32| unsafe {
            SetWindowLongPtrW(window.0, GWLP_USERDATA, color as isize);
            let _ = InvalidateRect(Some(window.0), None, true);
            let _ = UpdateWindow(window.0);
        };
        let place = |full: bool| unsafe {
            let (dy, dh) = if full { (0, 0) } else { (28, 28) };
            let _ = SetWindowPos(window.0, None, roi.x - 100, roi.y - 60 + dy, 360, 220 - dh,
                SWP_NOZORDER | SWP_NOACTIVATE);
        };
        pump(60);
        let glass = DockCapture::start_dwm_visual(HWND::default(), &[], adapter).unwrap();
        glass.request(roi, (160, 100));
        let reader = (&device, &context);
        let (red, blue) = ((255, 0, 0), (0, 0, 255));
        assert_eq!(wait_for_center(&glass, reader, red, Duration::from_secs(3)), Some(red));
        // When the window is drawn anew, and when it is told to move (ms): as each build starts, or
        // in the middle of one.
        let mut behind: Vec<u128> = Vec::new();
        for (painted, moves) in [
            (0u64, vec![0u64]),
            (30, vec![0, 30]),
            (110, vec![0, 50, 90]),
            (130, vec![0, 50, 90]),
            (330, vec![0, 30]),
        ] {
            place(true);
            glass.source().hear(WindowMove::Moved(window.0));
            glass.set_pace(CapturePace::Live);
            paint(0x0000_00FF);
            pump(600);
            pump(500);
            glass.set_pace(CapturePace::Asleep);
            pump(1500);
            let _ = glass.with_frame(true, |_| {});
            let t0 = Instant::now();
            let (mut drew, mut woke, mut moved) = (None, false, 0);
            let mut seen: Vec<(u128, (u8, u8, u8))> = Vec::new();
            // A machine without a GPU may show it later than that (`slower`).
            let shown = |seen: &[(u128, (u8, u8, u8))]| seen.iter().any(|(_, rgb)| *rgb == blue);
            let whole = Duration::from_millis(1100);
            while t0.elapsed() < whole || (!shown(&seen) && t0.elapsed() < whole * slower()) {
                let at = t0.elapsed().as_millis() as u64;
                if moved < moves.len() && at >= moves[moved] {
                    place(false);
                    glass.source().hear(WindowMove::Moved(window.0));
                    moved += 1;
                }
                if drew.is_none() && at >= painted {
                    paint(0x00FF_0000);
                    drew = Some(t0.elapsed().as_millis());
                }
                if !woke && at >= 20 {
                    glass.set_pace(CapturePace::Live);
                    woke = true;
                }
                glass.with_frame(true, |frame| {
                    if let Some(f) = frame {
                        let rgb = read_center_rgb(&device, &context, &f.crop, 160, 100);
                        if seen.last().is_none_or(|(_, last)| *last != rgb) {
                            seen.push((t0.elapsed().as_millis(), rgb));
                        }
                    }
                });
                pump(3);
            }
            eprintln!("drawn anew at {drew:?}, moved at {moves:?}: {seen:?}");
            assert!(
                seen.iter().all(|(_, rgb)| [red, blue].contains(rgb)),
                "a frame without the window reached the glass: {seen:?}"
            );
            let there = seen.iter().find(|(_, rgb)| *rgb == blue);
            behind.push(there.expect("the window as it is now").0 - drew.unwrap());
        }
        behind.sort_unstable();
        if slower() == 1 {
            assert!(
                behind[behind.len() / 2] < 90,
                "the glass is behind the screen by (ms): {behind:?}"
            );
        }
    }

    /// The last change there is comes while somebody has the lock of every crop it could go to. The
    /// capture took the look it had no crop for as done, and the glass kept the picture from before.
    #[test]
    fn a_change_that_finds_its_crop_taken_reaches_the_glass_once_it_is_free() {
        let _screen = the_screen();
        use windows::Win32::UI::WindowsAndMessaging::{
            GWLP_USERDATA, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
        };
        // SAFETY: This thread's own setting.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let (ox, oy) = test_monitor_origin();
        let roi = ScreenRect::new(ox + 660, oy + 140, 160, 100);
        let adapter = adapter_for_rect(roi).unwrap();
        let (device, context) = DCompContext::create_hardware(Some(&adapter)).unwrap();
        // SAFETY: A window of this thread's, that takes neither the focus nor the mouse.
        let window = unsafe {
            let hmod = GetModuleHandleW(None).unwrap();
            let cls = w!("MakoDwmCaptureTakenWin");
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_paint_proc),
                hInstance: hmod.into(),
                lpszClassName: cls,
                ..Default::default()
            });
            let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT;
            let hwnd = CreateWindowExW(
                ex, cls, w!("MakoTestTaken"), WS_POPUP,
                roi.x - 40, roi.y - 40, 240, 180, None, None, Some(hmod.into()), None,
            )
            .unwrap();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0x0000_00FF);
            let keep = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER;
            let _ = SetWindowPos(hwnd, None, roi.x - 40, roi.y - 40, 0, 0, keep);
            show_without_transition(hwnd);
            OwnedHwnd(hwnd)
        };
        // SAFETY: As above.
        let paint = |color: u32| unsafe {
            SetWindowLongPtrW(window.0, GWLP_USERDATA, color as isize);
            let _ = InvalidateRect(Some(window.0), None, true);
            let _ = UpdateWindow(window.0);
        };
        paint(0x0000_00FF);
        pump(60);
        let glass = DockCapture::start_dwm_visual(HWND::default(), &[], adapter).unwrap();
        glass.request(roi, (160, 100));
        let reader = (&device, &context);
        let (red, yellow, green) = ((255, 0, 0), (255, 255, 0), (0, 255, 0));
        assert_eq!(wait_for_center(&glass, reader, red, Duration::from_secs(3)), Some(red));
        pump(800);

        // Every crop the frames take turns in.
        let mut crops = Vec::<Arc<crate::dock_capture::SharedCrop>>::new();
        let asked = Instant::now();
        while crops.len() < crate::dock_capture::CROP_SLOTS {
            assert!(asked.elapsed() < Duration::from_secs(5) * slower(), "{} crops", crops.len());
            paint(if crops.len().is_multiple_of(2) { 0x00FF_0000 } else { 0x0000_00FF });
            pump(60);
            glass.with_frame(false, |frame| {
                if let Some(frame) = frame
                    && !crops.iter().any(|crop| Arc::ptr_eq(crop, &frame.crop))
                {
                    crops.push(Arc::clone(&frame.crop));
                }
            });
        }
        paint(0x0000_FFFF);
        assert_eq!(wait_for_center(&glass, reader, yellow, Duration::from_secs(3)), Some(yellow));
        pump(200);

        let mutexes: Vec<IDXGIKeyedMutex> = crops
            .iter()
            .map(|crop| crop.open(&device).unwrap().cast().unwrap())
            .collect();
        let taken: Vec<_> = mutexes
            .iter()
            .map(|mutex| loop {
                if let Some(lock) = CropLock::acquire(mutex).unwrap() {
                    break lock;
                }
            })
            .collect();
        let _ = glass.with_frame(true, |_| {});
        paint(0x0000_FF00);
        pump(u64::from(300 * slower()));
        assert!(glass.with_frame(true, |_| {}).is_none(), "there was no crop for it");
        drop(taken);
        let seen = wait_for_center(&glass, reader, green, Duration::from_secs(1));
        assert_eq!(seen, Some(green), "the change is looked at again");
    }

    /// A Dock on the second display with something animated near it: how often it draws. For
    /// `MAKO_BENCH_SECS` (6) each, with that beside its glass and behind it.
    #[test]
    #[ignore = "shows a Dock and something animated on the second display"]
    fn a_dock_draws_for_what_is_animated_behind_it_and_not_beside_it() {
        let _screen = the_screen();
        use crate::dock_glass::{GpuDockGlass, GpuDockOverlay};
        use windows::Win32::UI::WindowsAndMessaging::{
            GWLP_USERDATA, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongPtrW, SetWindowPos,
        };
        // SAFETY: This thread's own setting.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let (ox, oy) = test_monitor_origin();
        if (ox, oy) == (0, 0) {
            return;
        }
        let secs = std::env::var("MAKO_BENCH_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(6);
        let canvas = ScreenRect::new(ox, oy + 80, 1366, 200);
        let pill = [341.0, 100.0, 684.0, 66.0];
        let beside = (canvas.right() - 161, canvas.y + 60);
        let behind = (canvas.x + 600, canvas.y + 60);
        let window = |class, ex, rect: ScreenRect| {
            // SAFETY: A window of this thread's, that takes neither the focus nor the mouse.
            unsafe {
                let hmod = GetModuleHandleW(None).unwrap();
                RegisterClassExW(&WNDCLASSEXW {
                    cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                    lpfnWndProc: Some(test_paint_proc),
                    hInstance: hmod.into(),
                    lpszClassName: class,
                    ..Default::default()
                });
                let hwnd = CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | ex,
                    class, w!("MakoTestDock"), WS_POPUP,
                    rect.x, rect.y, rect.width, rect.height, None, None, Some(hmod.into()), None,
                )
                .unwrap();
                show_without_transition(hwnd);
                OwnedHwnd(hwnd)
            }
        };
        let moving = window(
            w!("MakoBenchMoving"),
            Default::default(),
            ScreenRect::new(beside.0, beside.1, 160, 160),
        );
        let dock = window(w!("MakoBenchDock"), WS_EX_NOREDIRECTIONBITMAP, canvas);
        let ctx = DCompContext::new().unwrap();
        let mut glass = GpuDockGlass::new(&ctx, dock.0, dock.0, canvas).unwrap();
        let source = glass.capture_source().unwrap();
        let theme = shell_core::DockTheme::dark();
        let overlay = GpuDockOverlay { icons: &[], separators: &[] };
        let mut draws_in = |at: (i32, i32), secs: u64| {
            // SAFETY: The test's own window.
            let _ = unsafe {
                SetWindowPos(moving.0, None, at.0, at.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)
            };
            let scene = glass.present_scene(
                canvas, pill, (0.0, 0.0), shell_core::DockPosition::Bottom, 18.0, &theme, &overlay,
            );
            scene.unwrap();
            glass.refresh_capture();
            let (start, mut drawn, mut painted, mut msg) = (Instant::now(), 0u32, 0u32, MSG::default());
            while start.elapsed() < Duration::from_secs(secs) {
                painted += 1;
                // SAFETY: The test's own windows, and the messages of this thread.
                unsafe {
                    SetWindowLongPtrW(moving.0, GWLP_USERDATA, (painted.wrapping_mul(37) & 0xFF_FFFF) as isize);
                    let _ = InvalidateRect(Some(moving.0), None, true);
                    let _ = UpdateWindow(moving.0);
                    let next = start + Duration::from_millis(u64::from(painted) * 16);
                    while Instant::now() < next {
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            if msg.message == crate::live_backdrop::WM_APP_LIVE_FRAME {
                                glass.present_backdrop().unwrap();
                                drawn += u32::from(start.elapsed() > Duration::from_secs(2));
                            }
                            DispatchMessageW(&msg);
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            drawn / (secs as u32 - 2)
        };
        let (beside, seen) = (draws_in(beside, secs), draws_in(behind, secs));
        let _left_out = source.leave_out(moving.0).expect("left out");
        let unseen = draws_in(behind, secs);
        println!("draws a second: {beside} beside it, {seen} behind it, {unseen} left out");
        assert_eq!(beside, 0, "drawn for what is beside it");
        assert!(seen >= 30, "{seen} a second for what is behind it");
        assert_eq!(unseen, 0, "drawn for a window left out");
    }

    #[test]
    #[ignore = "prints what the capture costs the GPU"]
    fn what_a_frame_of_the_desktop_costs() {
        use windows::Win32::Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, D3D11_BOX};
        let gpu = crate::glass_menu::gpu::tests::HeadlessMenuGpu::new().expect("a device");
        let (device, context) = (gpu.device(), gpu.context());
        let (w, h) = (1920u32, 1080u32);
        let texture = |w, h| {
            let mut made = None;
            // SAFETY: A texture of this device, described in full.
            unsafe {
                device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut made),
                )
            }
            .expect("a texture");
            made.expect("a texture")
        };
        let (from, to) = (texture(w, h), texture(w, h));
        // SAFETY: Textures of one device and size; the parts lie within both.
        let whole = gpu.time(|_| unsafe { context.CopyResource(&to, &from) });
        println!("COST copy of {w}x{h:<24} {whole:6.1} us");
        for (name, top, tall) in [("menu bar", 0u32, 28u32), ("Dock's strip", 960, 110)] {
            let part = D3D11_BOX { left: 0, top, front: 0, right: w, bottom: top + tall, back: 1 };
            let took = gpu.time(|_| unsafe {
                context.CopySubresourceRegion(&to, 0, 0, top, 0, &from, 0, Some(&part));
            });
            println!("COST copy of the {name:<22} {took:6.1} us");
        }
        let compositor = WallpaperCompositor::new(device).expect("the compositor");
        let wallpaper = create_immutable_bgra_srv(device, w, h, &vec![0xFF_204080; (w * h) as usize])
            .expect("a wallpaper");
        let (mut seen, mut target) = (None, None);
        let crop = texture(w, 110);
        // SAFETY: Views of the textures above.
        unsafe {
            device.CreateShaderResourceView(&from, None, Some(&mut seen)).expect("a view");
            device.CreateRenderTargetView(&crop, None, Some(&mut target)).expect("a target");
        }
        let (seen, target) = (seen.expect("a view"), target.expect("a target"));
        for tall in [28, 110] {
            let took = gpu.time(|_| {
                compositor
                    .composite(context, &target, &seen, &wallpaper, (0, 0), (w, tall), None)
                    .expect("drawn");
            });
            println!("COST crop of {w}x{tall:<24} {took:6.1} us");
        }
    }

    /// What Finder's menus wait for: the capture starts once, rests with no crop asked for, and
    /// has the next menu's crop soon after it is. Prints how long each takes, on the display at
    /// `MAKO_CAPTURE_AT=x,y`, `MAKO_CAPTURE_ROUNDS` times over.
    #[test]
    #[ignore = "captures a display"]
    fn a_menu_capture_rests_and_comes_back() {
        let _screen = the_screen();
        let Some(at) = std::env::var("MAKO_CAPTURE_AT").ok() else { return };
        let (x, y) = at.split_once(',').unwrap();
        let roi = ScreenRect::new(x.parse().unwrap(), y.parse().unwrap(), 260, 320);
        use crate::dock_capture::menu_adapter;
        let ctx = crate::dcomp::DCompContext::new().unwrap();
        let start = Instant::now();
        let source = crate::dock_capture::CaptureSource::for_menus(menu_adapter(&ctx).unwrap()).unwrap();
        println!("start {:?}", start.elapsed());
        let rounds = std::env::var("MAKO_CAPTURE_ROUNDS").ok().and_then(|n| n.parse().ok());
        for round in 0..rounds.unwrap_or(6) {
            let asked = Instant::now();
            let crop = source.subscribe(HWND::default()).unwrap();
            crop.request(roi, (260, 320));
            while crop.with_frame(true, |frame| frame.is_some()) != Some(true) {
                assert!(asked.elapsed() < Duration::from_secs(3), "no frame in round {round}");
                std::thread::sleep(Duration::from_millis(1));
            }
            println!("round {round}: first frame {:?}", asked.elapsed());
            let until = Instant::now() + Duration::from_millis(if round < 3 { 400 } else { 60 });
            while Instant::now() < until {
                if crop.with_frame(true, |frame| frame.is_some()) == Some(true) {
                    println!("  another at {:?}", asked.elapsed());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            drop(crop);
            std::thread::sleep(Duration::from_millis(if round < 3 { 900 } else { 5 }));
        }
    }

    /// The glass of the first menu has the wallpaper behind it from its first frame on, also on a
    /// display that is not the main one: `cargo test --release -p platform-windows --lib the_first_menu_has -- --ignored --nocapture`
    #[test]
    #[ignore = "captures a bit of the second display"]
    fn the_first_menu_has_the_wallpaper_behind_it() {
        let _screen = the_screen();
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, WindowFromPoint};
        let ctx = crate::dcomp::DCompContext::new().unwrap();
        let (reader, context) = DCompContext::create_hardware(None).unwrap();
        let source =
            crate::dock_capture::CaptureSource::for_menus(crate::dock_capture::menu_adapter(&ctx).unwrap()).unwrap();
        // With `MAKO_WAIT_MS=0` the menu is asked for as the capture starts, with nothing ready.
        let ready = std::env::var("MAKO_WAIT_MS").ok().and_then(|ms| ms.parse().ok()).unwrap_or(2000);
        for entry in crate::dpi::all_monitors_metrics().into_iter().filter(|entry| !entry.is_primary) {
            let display = entry.metrics.screen_rect;
            // The pointer came over that display.
            source.expect_on(display);
            pump(ready);
            // Where no window but the desktop's shows.
            let bare = |x: i32, y: i32| {
                // SAFETY: Plain reads.
                let root = unsafe { GetAncestor(WindowFromPoint(POINT { x, y }), GA_ROOT) };
                matches!(crate::window_query::class_name(root).as_str(), "Progman" | "WorkerW" | "MakoDesktopWindow")
            };
            let spot = (0..display.height / 80)
                .flat_map(|row| (0..display.width / 80).map(move |column| (column, row)))
                .map(|(column, row)| (display.x + column * 80 + 40, display.y + row * 80 + 40))
                .find(|&(x, y)| bare(x, y));
            let Some((x, y)) = spot else {
                println!("menu: the display at x={} is all covered", display.x);
                continue;
            };
            let roi = ScreenRect::new(x - 8, y - 8, 16, 16);
            let crop = source.subscribe(HWND::default()).unwrap();
            let asked = Instant::now();
            crop.request(roi, (16, 16));
            let (mut first, mut last) = (None, None);
            while asked.elapsed() < Duration::from_millis(1500) {
                crop.with_frame(true, |frame| {
                    if let Some(frame) = frame {
                        let (w, h) = (frame.region.width as u32, frame.region.height as u32);
                        last = Some(read_center_rgb(&reader, &context, &frame.crop, w, h));
                        first.get_or_insert((asked.elapsed(), last));
                    }
                });
                std::thread::sleep(Duration::from_millis(1));
            }
            let (after, first) = first.unwrap();
            println!("menu: at x={}: first frame after {after:?}, {first:?}, and at last {last:?}", display.x);
            assert_eq!(first, last);
            assert!(ready < 1000 || after < Duration::from_millis(80), "it was ready: {after:?}");
        }
    }

    /// A pink window of the test at `x`, `y`, never activated.
    fn pink_window(x: i32, y: i32) -> HWND {
        unsafe extern "system" fn plain(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> LRESULT {
            // SAFETY: The defaults, with what Windows passed.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // SAFETY: A window of this thread, which the test ends.
        let window = unsafe {
            let name = w!("MakoMenuDisplayTest");
            let class = WNDCLASSW {
                lpfnWndProc: Some(plain),
                lpszClassName: name,
                hbrBackground: CreateSolidBrush(COLORREF(0x00FF_00FF)),
                ..Default::default()
            };
            RegisterClassW(&class);
            let ex = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            CreateWindowExW(ex, name, w!(""), WS_POPUP, x, y, 300, 260, None, None, None, None)
                .unwrap()
        };
        // SAFETY: As above.
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        pump(400);
        window
    }

    /// Whether what a menu at `x`, `y` has behind it for `time` is pink, at first and at last.
    fn pink_behind_a_menu(
        source: &crate::dock_capture::CaptureSource,
        (x, y): (i32, i32),
        time: Duration,
    ) -> Option<[bool; 2]> {
        let (reader, context) = DCompContext::create_hardware(None).unwrap();
        let crop = source.subscribe(HWND::default()).unwrap();
        crop.request(ScreenRect::new(x, y, 8, 8), (8, 8));
        let (asked, mut seen) = (Instant::now(), None::<[bool; 2]>);
        while asked.elapsed() < time {
            crop.with_frame(true, |frame| {
                if let Some(frame) = frame {
                    let (w, h) = (frame.region.width as u32, frame.region.height as u32);
                    let (r, g, b) = read_center_rgb(&reader, &context, &frame.crop, w, h);
                    let pink = r > 240 && g < 15 && b > 240;
                    seen.get_or_insert([pink; 2])[1] = pink;
                }
            });
            pump(3);
        }
        seen
    }

    /// The first menu of a capture that had rested for a while has the windows behind it, and so do
    /// those after it: they had the wallpaper alone.
    #[test]
    #[ignore = "shows a window on the second display and captures a bit of it"]
    fn the_first_menu_has_the_windows_behind_it() {
        let _screen = the_screen();
        let monitors = crate::dpi::all_monitors_metrics();
        let Some(second) = monitors.iter().find(|m| !m.is_primary) else { return };
        let second = second.metrics.screen_rect;
        let ctx = crate::dcomp::DCompContext::new().unwrap();
        let window = pink_window(second.x + 300, second.y + 200);
        let adapter = crate::dock_capture::menu_adapter(&ctx).unwrap();
        let source = crate::dock_capture::CaptureSource::for_menus(adapter).unwrap();
        let seen = [1500, 300, 1500].map(|rest| {
            pump(rest);
            let at = (second.x + 396, second.y + 296);
            pink_behind_a_menu(&source, at, Duration::from_millis(900))
        });
        // SAFETY: Our own window.
        let _ = unsafe { DestroyWindow(window) };
        assert_eq!(seen, [Some([true; 2]); 3]);
    }

    /// A menu on the second display after one on the main one has behind it what is on its own: it
    /// had the windows of the main one. A window of the test, on the second display, tells.
    #[test]
    #[ignore = "shows a window on the second display and captures a bit of each"]
    fn a_menu_sees_the_display_it_is_on_after_one_on_another() {
        let _screen = the_screen();
        let monitors = crate::dpi::all_monitors_metrics();
        let place = |main: bool| {
            monitors.iter().find(|m| m.is_primary == main).map(|m| m.metrics.screen_rect)
        };
        let (Some(main), Some(second)) = (place(true), place(false)) else { return };
        let ctx = crate::dcomp::DCompContext::new().unwrap();
        let window = pink_window(second.x + 300, second.y + 200);
        let adapter = crate::dock_capture::menu_adapter(&ctx).unwrap();
        let source = crate::dock_capture::CaptureSource::for_menus(adapter).unwrap();
        pump(1500);
        let order = [main, second, main, main, second, second, main];
        let seen = order.map(|display| {
            let at = (display.x + 396, display.y + 296);
            let seen = pink_behind_a_menu(&source, at, Duration::from_millis(600));
            pump(300);
            seen.map(|[_, last]| last)
        });
        // SAFETY: Our own window.
        let _ = unsafe { DestroyWindow(window) };
        assert_eq!(seen, order.map(|display| Some(display == second)));
    }

    /// Recovery paths (device lost, monitor change) rebuild the capture. Each worker is the only
    /// COM apartment here, so without `pin_com_runtime` its `RoUninitialize` unloaded the WinRT
    /// DLLs under windows-rs' cached `GraphicsCaptureItem` factory and the next start faulted.
    #[test]
    fn restarting_dwm_visual_capture_in_one_process() {
        let _screen = the_screen();
        let roi = ScreenRect::new(400, 0, 160, 120);
        let Some(adapter) = adapter_for_rect(roi) else {
            return;
        };
        for round in 0..4 {
            let started =
                DockCapture::start_dwm_visual(HWND(std::ptr::null_mut()), &[], adapter.clone());
            let Ok(cap) = started else {
                // Skip on OS builds without the DWM private ordinals; a restart must never fail.
                assert_eq!(round, 0, "restart failed: {:?}", started.err());
                return;
            };
            cap.request(roi, (160, 120));
            let asked = Instant::now();
            pump(400);
            let drawn = || cap.with_frame(false, |f| f.is_some()) == Some(true);
            while !drawn() && asked.elapsed() < Duration::from_millis(400) * slower() {
                pump(25);
            }
            assert!(drawn(), "round {round}: no frame after {:?}", asked.elapsed());
            drop(cap);
        }
    }

    /// Waits for the Dock crop's center pixel to equal `want`.
    /// How many times longer than on a PC a frame may take: GitHub's machines have no GPU and draw
    /// the desktop on the CPU. What is in the frames is checked all the same.
    fn slower() -> u32 {
        if std::env::var_os("CI").is_some() { 10 } else { 1 }
    }

    fn wait_for_center(
        cap: &DockCapture,
        reader: (&ID3D11Device, &ID3D11DeviceContext),
        want: (u8, u8, u8),
        timeout: Duration,
    ) -> Option<(u8, u8, u8)> {
        let deadline = Instant::now() + timeout * slower();
        let mut last = None;
        while Instant::now() < deadline {
            pump(25);
            cap.with_frame(true, |frame| {
                if let Some(f) = frame {
                    last = Some(read_center_rgb(
                        reader.0,
                        reader.1,
                        &f.crop,
                        f.region.width as u32,
                        f.region.height as u32,
                    ));
                }
            });
            if last == Some(want) {
                return last;
            }
        }
        last
    }

    fn read_center_rgba(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        crop: &crate::dock_capture::SharedCrop,
        width: u32,
        height: u32,
    ) -> (u8, u8, u8, u8) {
        let tex = crop.open(device).expect("open SharedCrop");
        let mutex: windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex =
            tex.cast().expect("keyed mutex");
        let _lock = CropLock::acquire(&mutex)
            .expect("acquire mutex")
            .expect("mutex acquired");
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { tex.GetDesc(&mut desc) };
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: desc.Width,
            Height: desc.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: desc.Format,
            SampleDesc: desc.SampleDesc,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        unsafe {
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .expect("staging");
            let staging = staging.unwrap();
            context.CopyResource(&staging, &tex);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map");
            let cx = (width / 2) as usize;
            let cy = (height / 2) as usize;
            let row = std::slice::from_raw_parts(
                mapped
                    .pData
                    .cast::<u8>()
                    .add(cy * mapped.RowPitch as usize)
                    .cast::<u32>(),
                desc.Width as usize,
            );
            let px = row[cx];
            context.Unmap(&staging, 0);
            (
                ((px >> 16) & 0xFF) as u8,
                ((px >> 8) & 0xFF) as u8,
                (px & 0xFF) as u8,
                ((px >> 24) & 0xFF) as u8,
            )
        }
    }

    #[test]
    fn the_first_picture_behind_a_menu_waits_for_the_wallpaper_and_not_for_long() {
        let asked = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(wallpaper_wait(None, false, asked), None, "none was asked for");
        assert_eq!(wallpaper_wait(Some(asked), true, asked), None, "it is there");
        assert_eq!(wallpaper_wait(Some(asked), false, asked), Some(WALLPAPER_WAIT_MAX));
        assert_eq!(
            wallpaper_wait(Some(asked), false, asked + ms(30)),
            Some(WALLPAPER_WAIT_MAX - ms(30))
        );
        assert_eq!(wallpaper_wait(Some(asked), false, asked + WALLPAPER_WAIT_MAX), None);
        assert_eq!(wallpaper_wait(Some(asked), false, asked + ms(5000)), None, "never for long");
        // Were the menu to give up first, it would be shown with nothing behind its glass.
        assert!(crate::glass_menu::FIRST_BACKDROP > WALLPAPER_WAIT_MAX);
    }

    #[test]
    fn gpu_snapshot_requires_decoded_wallpaper_for_matching_monitor() {
        let mon_a = ScreenRect::new(0, 0, 1920, 1080);
        let mon_b = ScreenRect::new(1920, 0, 1920, 1080);
        assert!(!snapshot_wallpaper_ready(None, mon_a));
        assert!(!snapshot_wallpaper_ready(Some(mon_b), mon_a));
        assert!(snapshot_wallpaper_ready(Some(mon_a), mon_a));
    }

    /// A strip windows are kept out of (the menu bar's) has the wallpaper behind it in its crop, and
    /// no window that reaches into it: the rest of the crop has them as ever.
    #[test]
    fn a_strip_kept_clear_has_the_wallpaper_behind_it_and_no_window() {
        let Some(gpu) = Gpu::shared(None) else {
            return;
        };
        let device = gpu.device().clone();
        let compositor = WallpaperCompositor::new(&device).expect("WallpaperCompositor");
        let mut comparison = CropComparison::new(&device).expect("CropComparison");
        let mut lane = CropLane::default();
        let bgra = |r: u32, g: u32, b: u32| (255 << 24) | (r << 16) | (g << 8) | b;
        let wallpaper = create_immutable_bgra_srv(&device, 64, 64, &vec![bgra(40, 120, 220); 64 * 64])
            .expect("wallpaper");
        // A window all over the display, as a maximized one whose edge goes under the bar.
        let window = create_immutable_bgra_srv(&device, 64, 64, &vec![bgra(128, 128, 128); 64 * 64])
            .expect("window");
        let region = |clear| {
            CaptureRegion::new(
                crate::dock_capture::CaptureRequest {
                    hwnd: 0,
                    generation: 1,
                    requested: ScreenRect::new(-64, 0, 32, 32),
                    capacity: (32, 32),
                    watched: None,
                    clear,
                },
                CaptureOutput {
                    bounds: ScreenRect::new(-64, 0, 64, 64),
                    rotation: 0,
                },
            )
            .expect("region")
        };
        // The bar's strip is the crop's top half.
        let kept = region(Some(ScreenRect::new(-64, 0, 64, 16)));
        assert_eq!(clear_texels(&kept), [0, 0, 64, 16]);
        let frame = lane
            .update_composited(&gpu, kept, &mut comparison, |context, rtv, origin, size| {
                compositor.composite_clear(
                    context,
                    rtv,
                    &window.srv,
                    &wallpaper,
                    (origin, size),
                    None,
                    clear_texels(&kept),
                )
            })
            .expect("update_composited")
            .expect("a first frame");
        let turn = gpu.turn();
        // (16, 8) is in the strip, (16, 24) below it.
        assert_eq!(read_center_rgba(&device, &turn, &frame.crop, 32, 16), (40, 120, 220, 255));
        assert_eq!(read_center_rgba(&device, &turn, &frame.crop, 32, 48), (128, 128, 128, 255));
        drop(turn);
        // Kept clear or not any more, the crop is looked at again.
        assert!(!lane.needs_seed(kept));
        assert!(lane.needs_seed(region(None)));
    }

    /// The strip kept clear of windows is in the texels of the display the crop is on, and only
    /// where it is on it.
    #[test]
    fn a_strip_kept_clear_is_where_it_is_on_its_display() {
        let on = |clear, bounds| {
            let request = crate::dock_capture::CaptureRequest {
                hwnd: 0,
                generation: 1,
                requested: ScreenRect::new(-1366, 0, 1366, 28),
                capacity: (1366, 28),
                watched: None,
                clear,
            };
            CaptureRegion::new(request, CaptureOutput { bounds, rotation: 0 }).map(|r| clear_texels(&r))
        };
        let second = ScreenRect::new(-1366, 0, 1366, 768);
        assert_eq!(on(None, second), Some([0; 4]), "nothing kept clear");
        assert_eq!(on(Some(ScreenRect::new(-1366, 0, 1366, 28)), second), Some([0, 0, 1366, 28]));
        // Past the display's edge it is cut there.
        assert_eq!(on(Some(ScreenRect::new(-1400, -4, 1500, 32)), second), Some([0, 0, 1366, 28]));
        assert_eq!(on(Some(ScreenRect::new(0, 0, 1920, 28)), second), Some([0; 4]), "elsewhere");
    }

    #[test]
    fn wallpaper_compositor_blends_alpha_clamps_1x1_and_has_no_rtv_srv_hazard() {
        let Some(gpu) = Gpu::shared(None) else {
            return;
        };
        let device = gpu.device().clone();
        let compositor = WallpaperCompositor::new(&device).expect("WallpaperCompositor");
        let mut comparison = CropComparison::new(&device).expect("CropComparison");
        let mut lane = CropLane::default();

        let make_bgra = |r: u8, g: u8, b: u8, a: u8| -> u32 {
            ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | (b as u32)
        };
        let bounds = ScreenRect::new(0, 0, 64, 64);
        let region = CaptureRegion::new(
            crate::dock_capture::CaptureRequest {
                hwnd: 0,
                generation: 1,
                requested: ScreenRect::new(12, 8, 32, 32),
                capacity: (32, 32),
                watched: None,
                clear: None,
            },
            CaptureOutput {
                bounds,
                rotation: 0,
            },
        )
        .expect("region");

        let wp_blue = create_immutable_bgra_srv(
            &device,
            64,
            64,
            &vec![make_bgra(40, 120, 220, 255); 64 * 64],
        )
        .expect("wp_blue");
        let fg_empty =
            create_immutable_bgra_srv(&device, 64, 64, &vec![make_bgra(0, 0, 0, 0); 64 * 64])
                .expect("fg_empty");
        let fg_opaque_red =
            create_immutable_bgra_srv(&device, 64, 64, &vec![make_bgra(255, 0, 0, 255); 64 * 64])
                .expect("fg_opaque_red");
        let fg_shadow =
            create_immutable_bgra_srv(&device, 64, 64, &vec![make_bgra(0, 0, 0, 128); 64 * 64])
                .expect("fg_shadow");
        let fg_premul =
            create_immutable_bgra_srv(&device, 64, 64, &vec![make_bgra(100, 0, 0, 128); 64 * 64])
                .expect("fg_premul");

        let run_pass = |lane: &mut CropLane,
                        comparison: &mut CropComparison,
                        fg: &WallpaperGpuTexture,
                        wp: &WallpaperGpuTexture| {
            lane.update_composited(
                &gpu,
                region,
                comparison,
                |context, rtv, origin, size| {
                    compositor.composite(context, rtv, &fg.srv, wp, origin, size, None)
                },
            )
            .expect("update_composited")
        };

        // 1. Empty desktop (alpha=0) -> full wallpaper RGB, alpha=255 (1st frame skips CropComparison).
        let f1 = run_pass(&mut lane, &mut comparison, &fg_empty, &wp_blue)
            .expect("first frame must publish");
        assert_eq!(
            read_center_rgba(&device, &gpu.turn(), &f1.crop, 32, 32),
            (40, 120, 220, 255)
        );

        // 2. Identical frame -> CropComparison returns None (0% idle & proves zero RTV/SRV hazard).
        assert!(
            run_pass(&mut lane, &mut comparison, &fg_empty, &wp_blue).is_none(),
            "identical static desktop frame must not wake UI"
        );

        // 3. 50% DWM shadow (0, 0, 0, 128) over (40, 120, 220) -> ~(20, 60, 110, 255).
        let f3 = run_pass(&mut lane, &mut comparison, &fg_shadow, &wp_blue)
            .expect("shadow frame must publish");
        let (r, g, b, a) = read_center_rgba(&device, &gpu.turn(), &f3.crop, 32, 32);
        assert_eq!(a, 255);
        assert!((r as i32 - 20).abs() <= 1, "r={r}");
        assert!((g as i32 - 60).abs() <= 1, "g={g}");
        assert!((b as i32 - 110).abs() <= 1, "b={b}");

        // 4. 50% premultiplied window (100, 0, 0, 128) over (40, 120, 220) -> ~(120, 60, 110, 255).
        let f4 = run_pass(&mut lane, &mut comparison, &fg_premul, &wp_blue)
            .expect("premul frame must publish");
        let (r, g, b, a) = read_center_rgba(&device, &gpu.turn(), &f4.crop, 32, 32);
        assert_eq!(a, 255);
        assert!((r as i32 - 120).abs() <= 1, "r={r}");
        assert!((g as i32 - 60).abs() <= 1, "g={g}");
        assert!((b as i32 - 110).abs() <= 1, "b={b}");

        // 5. Wallpaper swap to 1x1 Solid Color at offset origin=(12, 8) -> clamps cleanly without OOB black.
        let wp_solid_1x1 = create_immutable_bgra_srv(&device, 1, 1, &[make_bgra(10, 200, 90, 255)])
            .expect("wp_solid_1x1");
        let f5 = run_pass(&mut lane, &mut comparison, &fg_empty, &wp_solid_1x1)
            .expect("wallpaper switch on visible desktop must publish 1 frame");
        assert_eq!(
            read_center_rgba(&device, &gpu.turn(), &f5.crop, 32, 32),
            (10, 200, 90, 255)
        );

        // 6. Opaque window (alpha=255) -> pure red, and swapping wallpaper underneath produces 0 wake-ups.
        let f6 = run_pass(&mut lane, &mut comparison, &fg_opaque_red, &wp_solid_1x1)
            .expect("opaque window must publish");
        assert_eq!(
            read_center_rgba(&device, &gpu.turn(), &f6.crop, 32, 32),
            (255, 0, 0, 255)
        );
        assert!(
            run_pass(&mut lane, &mut comparison, &fg_opaque_red, &wp_blue).is_none(),
            "wallpaper change under an opaque window must not wake UI"
        );
    }

    #[test]
    fn the_overlays_frame_is_drawn_over_the_desktop_only_where_it_covers_the_crop() {
        let Some(gpu) = Gpu::shared(None) else {
            return;
        };
        let device = gpu.device().clone();
        let compositor = WallpaperCompositor::new(&device).expect("WallpaperCompositor");
        let mut comparison = CropComparison::new(&device).expect("CropComparison");
        let mut lane = CropLane::default();
        let bgra = |r: u8, g: u8, b: u8, a: u8| u32::from_be_bytes([a, r, g, b]);
        // A 32 x 32 crop at (12, 8): its centre is desktop texel (28, 24).
        let region = CaptureRegion::new(
            crate::dock_capture::CaptureRequest {
                hwnd: 0,
                generation: 1,
                requested: ScreenRect::new(12, 8, 32, 32),
                capacity: (32, 32),
                watched: None,
                clear: None,
            },
            CaptureOutput {
                bounds: ScreenRect::new(0, 0, 64, 64),
                rotation: 0,
            },
        )
        .expect("region");
        let wallpaper =
            create_immutable_bgra_srv(&device, 64, 64, &vec![bgra(40, 120, 220, 255); 64 * 64])
                .expect("wallpaper");
        let desktop =
            create_immutable_bgra_srv(&device, 64, 64, &vec![bgra(255, 0, 0, 255); 64 * 64])
                .expect("desktop");
        // The overlay's frame: half-transparent premultiplied blue on its left half, opaque green
        // on its right half.
        let frame: Vec<u32> = (0..64 * 64)
            .map(|i| {
                if i % 64 < 32 {
                    bgra(0, 0, 100, 128)
                } else {
                    bgra(0, 255, 0, 255)
                }
            })
            .collect();
        let overlay = create_immutable_bgra_srv(&device, 64, 64, &frame).expect("overlay");
        let layer = |rect: [i32; 4], origin: [i32; 2]| OverlayLayer {
            srv: &overlay.srv,
            rect,
            origin,
        };
        let cases = [
            (
                layer([12, 8, 44, 40], [0, 0]),
                (127, 0, 100),
                "half-transparent over the desktop (premultiplied)",
            ),
            (
                layer([12, 8, 44, 40], [-10, 0]),
                (0, 255, 0),
                "read at its own texels: (28, 24) is its (38, 24)",
            ),
            (
                layer([12, 8, 20, 40], [0, 0]),
                (255, 0, 0),
                "not drawn outside where it covers",
            ),
        ];
        for (overlay, want, why) in cases {
            let frame = lane
                .update_composited(
                    &gpu,
                    region,
                    &mut comparison,
                    |context, rtv, origin, size| {
                        compositor.composite(
                            context,
                            rtv,
                            &desktop.srv,
                            &wallpaper,
                            origin,
                            size,
                            Some(overlay),
                        )
                    },
                )
                .expect("update_composited")
                .expect("a changed crop publishes");
            let (r, g, b, a) = read_center_rgba(&device, &gpu.turn(), &frame.crop, 32, 32);
            assert_eq!(a, 255, "{why}");
            assert!(
                (i32::from(r) - want.0).abs() <= 1
                    && (i32::from(g) - want.1).abs() <= 1
                    && (i32::from(b) - want.2).abs() <= 1,
                "{why}: got {:?}, want {want:?}",
                (r, g, b)
            );
        }
    }
}

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{Compositor, ContainerVisual, Visual};
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_GENERATE_MIPS,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE,
    D3D11_USAGE_STAGING, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDesktopDevice, IDCompositionDevice, IDCompositionDevice2, IDCompositionVisual,
    IDCompositionVisual2,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmFlush, DwmGetWindowAttribute,
    DwmUnregisterThumbnail,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, MonitorFromWindow, ReleaseDC, SRCCOPY,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::RoGetActivationFactory;
use windows::Win32::UI::Shell::{
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_STYLE, GetWindowLongPtrW, GetWindowRect,
    IsIconic, IsWindow, IsWindowVisible, IsZoomed, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindow,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME,
};
use windows::core::{GUID, HRESULT, HSTRING, IInspectable, Interface, PCWSTR, w};

use crate::crew::Crew;
use crate::dock_capture::{CaptureSource, CropLock, SharedCrop};
use crate::dwm_capture::{
    WakeEvent, WallpaperCompositor, WallpaperGpuTexture, WallpaperLoader,
    create_immutable_bgra_srv,
};
use crate::probe_dwm_visual::{
    DwmPrivateApi, create_interop_compositor, dwm_visual_capture_supported,
};
use crate::wallpaper::current_desktop_bg_bgra;

/// Hard VRAM cap for the cached window snapshots (~64 MB).
const SNAPSHOT_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
/// Background non-minimized snapshots expire after this long (active foreground and minimized
/// windows are never expired by TTL so minimize/maximize/close always have a crisp texture). Long,
/// as it is the window left behind for hours that has none to show in time when it comes forward:
/// the cap above is what bounds them.
const NON_MINIMIZED_TTL: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone)]
pub(crate) struct GpuTexture {
    pub(crate) _texture: ID3D11Texture2D,
    pub(crate) srv: ID3D11ShaderResourceView,
    pub(crate) bytes: usize,
}

#[derive(Clone)]
pub(crate) struct CachedSnapshot {
    pub(crate) texture: GpuTexture,
    pub(crate) extended_bounds: ScreenRect,
    pub(crate) is_minimized: bool,
    pub(crate) captured_at: Instant,
    pub(crate) last_used_at: Instant,
}

/// VRAM LRU cache of recently captured window textures with a strict 64 MB budget.
/// Minimized windows are prioritized for retention so Genie Restore always has a crisp texture.
#[derive(Default)]
pub(crate) struct SnapshotCache {
    entries: HashMap<isize, CachedSnapshot>,
    total_bytes: usize,
}

impl SnapshotCache {
    pub(crate) fn insert(&mut self, hwnd: isize, snapshot: CachedSnapshot) {
        if let Some(old) = self.entries.remove(&hwnd) {
            self.total_bytes = self.total_bytes.saturating_sub(old.texture.bytes);
        }
        self.total_bytes = self.total_bytes.saturating_add(snapshot.texture.bytes);
        self.entries.insert(hwnd, snapshot);
        self.enforce_budget(Some(hwnd));
    }

    pub(crate) fn get(&mut self, hwnd: isize) -> Option<CachedSnapshot> {
        let entry = self.entries.get_mut(&hwnd)?;
        entry.last_used_at = Instant::now();
        Some(entry.clone())
    }

    pub(crate) fn peek(&self, hwnd: isize) -> Option<&CachedSnapshot> {
        self.entries.get(&hwnd)
    }

    /// Updates a cached snapshot's screen position when the window moved without changing size.
    pub(crate) fn update_bounds_if_same_size(&mut self, hwnd: isize, ext_rc: ScreenRect) -> bool {
        let Some(entry) = self.entries.get_mut(&hwnd) else {
            return false;
        };
        if (entry.extended_bounds.width, entry.extended_bounds.height) == (ext_rc.width, ext_rc.height)
            && entry.extended_bounds != ext_rc
        {
            entry.extended_bounds = ext_rc;
            true
        } else {
            false
        }
    }

    /// The window still looks like its snapshot, if that is the one of it at `ext_rc`.
    fn confirm(&mut self, hwnd: isize, ext_rc: ScreenRect) -> bool {
        let Some(entry) = self.entries.get_mut(&hwnd).filter(|entry| entry.extended_bounds == ext_rc)
        else {
            return false;
        };
        let now = Instant::now();
        (entry.captured_at, entry.last_used_at) = (now, now);
        true
    }

    pub(crate) fn mark_minimized(&mut self, hwnd: isize, minimized: bool) {
        if let Some(entry) = self.entries.get_mut(&hwnd) {
            entry.is_minimized = minimized;
            entry.last_used_at = Instant::now();
        }
    }

    pub(crate) fn remove(&mut self, hwnd: isize) -> Option<CachedSnapshot> {
        let old = self.entries.remove(&hwnd)?;
        self.total_bytes = self.total_bytes.saturating_sub(old.texture.bytes);
        Some(old)
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.total_bytes = 0;
    }

    pub(crate) fn copy_keys_into(&self, out: &mut std::collections::HashSet<isize>) {
        out.extend(self.entries.keys().copied());
    }

    pub(crate) fn evict_stale(&mut self, now: Instant, active_fg_hwnd: isize) {
        let stale: Vec<isize> = self
            .entries
            .iter()
            .filter(|&(&k, s)| {
                !s.is_minimized
                    && k != active_fg_hwnd
                    && now.duration_since(s.last_used_at) > NON_MINIMIZED_TTL
            })
            .map(|(&k, _)| k)
            .collect();
        for key in stale {
            let _ = self.remove(key);
        }
    }

    fn enforce_budget(&mut self, keep: Option<isize>) {
        while self.total_bytes > SNAPSHOT_CACHE_MAX_BYTES && self.entries.len() > 1 {
            // Prefer evicting non-minimized entries first; fall back to oldest minimized if needed.
            let candidate = self
                .entries
                .iter()
                .filter(|(k, _)| Some(**k) != keep)
                .min_by_key(|(_, s)| (s.is_minimized, s.last_used_at))
                .map(|(&k, _)| k);
            let Some(victim) = candidate else {
                break;
            };
            let _ = self.remove(victim);
        }
    }

    #[cfg(test)]
    pub(crate) fn _total_bytes(&self) -> usize {
        self.total_bytes
    }
}

/// Something of a capture on its way from one thread to another.
pub(crate) struct Elsewhere<T>(T);

// SAFETY: Made only in `PendingWgcSession::start_apart`, of the WinRT device and of the session of a
// window, which are free-threaded and belong to no apartment; that session has no `HostOnScreen`.
// One thread at a time has it.
unsafe impl<T> Send for Elsewhere<T> {}

impl<T> Elsewhere<T> {
    pub(crate) fn here(self) -> T {
        self.0
    }

    #[cfg(test)]
    pub(crate) fn of(what: T) -> Self {
        Self(what)
    }
}

/// Active one-shot WGC capture session running asynchronously until 1 frame arrives.
///
/// SAFETY INVARIANT (B4): `FrameArrived` runs on the WinRT threadpool and ONLY sets
/// `ready: AtomicBool` + signals `WakeEvent`. All D3D11/FramePool calls happen exclusively
/// on the `mako-win-anim` STA thread, but for starting (`start_apart`) and closing (`close_apart`)
/// the capture of a window.
pub(crate) struct PendingWgcSession {
    /// The window it is of, or 0 for something of Mako's own.
    window: isize,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    ready: Arc<AtomicBool>,
    pub(crate) started_at: Instant,
    /// The newest frame seen while waiting for a capture to settle.
    held: std::cell::RefCell<Option<Direct3D11CaptureFrame>>,
    /// For a capture of the desktop: what DWM draws its windows for.
    _host: Option<HostOnScreen>,
}

impl PendingWgcSession {
    pub(crate) fn start_for_window(
        winrt_device: &IDirect3DDevice,
        hwnd: HWND,
        wake: &Arc<WakeEvent>,
    ) -> windows::core::Result<Self> {
        let item = create_capture_item_for_window(hwnd)?;
        let mut session = Self::start_for_item(winrt_device, &item, 1, wake)?;
        session.window = hwnd.0 as isize;
        Ok(session)
    }

    /// Of a window whose frame is taken with `take_settled_frame`: with room for one buffer only,
    /// the first frame held would keep every newer one out.
    pub(crate) fn start_for_settling_window(
        winrt_device: &IDirect3DDevice,
        hwnd: HWND,
        wake: &Arc<WakeEvent>,
    ) -> windows::core::Result<Self> {
        let item = create_capture_item_for_window(hwnd)?;
        let mut session = Self::start_for_item(winrt_device, &item, 2, wake)?;
        session.window = hwnd.0 as isize;
        Ok(session)
    }

    /// The same made on a thread of its own, for a window animated meanwhile: it takes as long as
    /// some frames do. `wake` is signalled once there is an answer.
    pub(crate) fn start_apart(
        winrt_device: &IDirect3DDevice,
        hwnd: HWND,
        wake: &Arc<WakeEvent>,
    ) -> Receiver<Option<Elsewhere<Self>>> {
        let (answer, answered) = std::sync::mpsc::channel();
        let (raw, wake) = (hwnd.0 as isize, Arc::clone(wake));
        let device = Elsewhere(winrt_device.clone());
        let start = move || {
            // No apartment of its own, as in `close_apart`.
            let hwnd = HWND(raw as *mut c_void);
            let session = Self::start_for_settling_window(&device.here(), hwnd, &wake);
            let _ = answer.send(session.ok().map(Elsewhere));
            wake.signal();
        };
        // With no thread to be had there is no answer either, which is told at once.
        let _ = std::thread::Builder::new().name("mako-capture-start".into()).spawn(start);
        answered
    }

    pub(crate) fn start_for_visual(
        winrt_device: &IDirect3DDevice,
        visual: &Visual,
        wake: &Arc<WakeEvent>,
    ) -> windows::core::Result<Self> {
        let item = GraphicsCaptureItem::CreateFromVisual(visual)?;
        // Two buffers: one frame can be held while it settles and a newer one still arrives.
        Self::start_for_item(winrt_device, &item, 2, wake)
    }

    fn start_for_item(
        winrt_device: &IDirect3DDevice,
        item: &GraphicsCaptureItem,
        buffers: i32,
        wake: &Arc<WakeEvent>,
    ) -> windows::core::Result<Self> {
        let size = item.Size()?;
        if size.Width <= 0 || size.Height <= 0 {
            return Err(E_FAIL.into());
        }
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            buffers,
            size,
        )?;
        let session = pool.CreateCaptureSession(item)?;
        // Disable yellow WGC capture border on Windows 11; bail if unsupported.
        session.SetIsBorderRequired(false)?;
        let _ = session.SetIsCursorCaptureEnabled(false);

        let ready = Arc::new(AtomicBool::new(false));
        let ready_cb = Arc::clone(&ready);
        let wake_cb = Arc::clone(wake);
        let token = pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, _>::new(
            move |_, _| {
                ready_cb.store(true, Ordering::Release);
                wake_cb.signal();
                Ok(())
            },
        ))?;
        session.StartCapture()?;
        Ok(Self {
            pool,
            session,
            token,
            ready,
            started_at: Instant::now(),
            held: std::cell::RefCell::new(None),
            _host: None,
            window: 0,
        })
    }

    pub(crate) fn is_ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }

    pub(crate) fn try_take_frame(&self) -> Option<Direct3D11CaptureFrame> {
        if !self.is_ready() {
            return None;
        }
        self.pool.TryGetNextFrame().ok()
    }

    /// The newest frame once `settle` has passed since the capture started: a desktop capture's
    /// first frames after its window list changes show bare wallpaper where windows are. The
    /// newest early frame is kept, since a still screen sends no more.
    pub(crate) fn take_settled_frame(&self, settle: Duration) -> Option<Direct3D11CaptureFrame> {
        self.keep_newest();
        if self.started_at.elapsed() < settle {
            return None;
        }
        self.held.borrow_mut().take()
    }

    /// Holds the newest frame and lets go of those before it. Left alone, the buffers of a window
    /// that keeps drawing stay full of how it was when its capture began.
    pub(crate) fn keep_newest(&self) {
        let mut held = self.held.borrow_mut();
        while let Some(frame) = self.try_take_frame() {
            if let Some(old) = held.replace(frame) {
                let _ = old.Close();
            }
        }
    }
}

impl Drop for PendingWgcSession {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        if let Some(frame) = self.held.get_mut().take() {
            let _ = frame.Close();
        }
        if self.window == 0 {
            let _ = self.session.Close();
            let _ = self.pool.Close();
        } else {
            close_apart(self.window, &self.session, &self.pool);
        }
    }
}

/// How long after a window is gone its capture is closed.
const GONE_WINDOW_SETTLE: Duration = Duration::from_millis(400);

struct CloseJob {
    window: isize,
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
}

/// Closes a window's capture on another thread. Windows may take seconds over it, and when the
/// window was destroyed a moment before it may never come back from it: the animations, every click
/// in the Dock that goes through them, and the captures closed after it must not wait for that.
fn close_apart(window: isize, session: &GraphicsCaptureSession, pool: &Direct3D11CaptureFramePool) {
    static CREW: OnceLock<Crew<CloseJob>> = OnceLock::new();
    let job = CloseJob { window, session: session.clone(), pool: pool.clone() };
    // With no thread to be had they are let go of as they are, which ends them as well.
    CREW.get_or_init(|| Crew::new("mako-capture-close", close)).put(job, |_| false);
}

fn close(job: CloseJob) {
    // No apartment of its own: these belong to none, and the process always has one to use.
    // SAFETY: Read-only window state query.
    if !unsafe { IsWindow(Some(HWND(job.window as *mut c_void))) }.as_bool() {
        std::thread::sleep(GONE_WINDOW_SETTLE);
    }
    let _ = job.session.Close();
    let _ = job.pool.Close();
}

/// What a live capture last saw of its window, and where the window was then (its rect and its
/// visible frame): once it is minimizing or closing it no longer has them.
struct LiveLook<F> {
    frame: F,
    win_rc: ScreenRect,
    ext_rc: ScreenRect,
    /// Already in the snapshot cache.
    saved: bool,
    /// The window moved since `saved` became true, so `cache` still has its old position.
    moved_since_save: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SaveLookAction {
    /// Cache already holds this exact snapshot; just refresh its timestamp.
    Confirm,
    /// Cache already holds a newer snapshot of another size; discard this stale look.
    Skip,
    /// Copy the held frame into the snapshot cache.
    Copy,
}

fn should_save_live_look(
    look_saved: bool,
    moved_since_save: bool,
    look_ext: ScreenRect,
    resized_at: Option<Instant>,
    cached: Option<(ScreenRect, Instant)>,
) -> SaveLookAction {
    let same_dims = |a: ScreenRect, b: ScreenRect| (a.width, a.height) == (b.width, b.height);
    if look_saved && !moved_since_save {
        return match cached {
            Some((c_ext, _)) if c_ext == look_ext => SaveLookAction::Confirm,
            Some((c_ext, _)) if !same_dims(c_ext, look_ext) => SaveLookAction::Skip,
            _ => SaveLookAction::Copy,
        };
    }
    if let (Some(at), Some((c_ext, c_captured_at))) = (resized_at, cached)
        && !same_dims(c_ext, look_ext)
        && c_captured_at >= at
    {
        return SaveLookAction::Skip;
    }
    SaveLookAction::Copy
}

/// What the frame callback of a live capture and the worker share. `F` is the frame.
struct LiveState<F> {
    /// The size of the pool's buffers: a frame of another size comes cut or padded.
    size: SizeInt32,
    look: Option<LiveLook<F>>,
    /// The size the window is of now, if its frames are of another one, and since when.
    resized: Option<(SizeInt32, Instant)>,
    /// The worker has something to look at.
    note: bool,
    noted_at: Option<Instant>,
}

impl<F> LiveState<F> {
    const fn new(size: SizeInt32) -> Self {
        Self {
            size,
            look: None,
            resized: None,
            note: false,
            noted_at: None,
        }
    }

    /// A new frame of the window, of size `content`, with the window at `rects` (`None` when it
    /// is leaving the screen). Gives back the frame to return to the pool, and whether to wake
    /// the worker. A frame of another size never replaces the last whole one: that is how the
    /// window looked before it was maximized.
    fn offer(
        &mut self,
        frame: F,
        content: SizeInt32,
        rects: Option<(ScreenRect, ScreenRect)>,
        now: Instant,
    ) -> (Option<F>, bool) {
        let Some((win_rc, ext_rc)) = rects else {
            return (Some(frame), false);
        };
        let resized = content != self.size;
        let spare = if resized {
            self.resized = Some((content, now));
            Some(frame)
        } else if !shows_whole(content, win_rc) && !shows_whole(content, ext_rc) {
            // Mid-resize: the next frame will match.
            Some(frame)
        } else {
            self.resized = None;
            let look = LiveLook {
                frame,
                win_rc,
                ext_rc,
                saved: false,
                moved_since_save: false,
            };
            self.look.replace(look).map(|old| old.frame)
        };
        let wake = !self.note
            && (resized || self.noted_at.is_none_or(|at| now.duration_since(at) >= LIVE_LOOK_AT));
        if wake {
            self.note = true;
            self.noted_at = Some(now);
        }
        (spare, wake)
    }

    /// The window is at `win_rc` and `ext_rc` now. A window that only moved sends no new frame.
    fn moved(&mut self, win_rc: ScreenRect, ext_rc: ScreenRect) {
        let same = |a: ScreenRect, b: ScreenRect| (a.width, a.height) == (b.width, b.height);
        if let Some(look) = &mut self.look
            && same(look.win_rc, win_rc)
            && same(look.ext_rc, ext_rc)
            && (look.win_rc != win_rc || look.ext_rc != ext_rc)
        {
            look.win_rc = win_rc;
            look.ext_rc = ext_rc;
            if look.saved {
                look.moved_since_save = true;
            }
        }
    }

    /// Drops the held look if its dimensions no longer match `rect` (e.g. after `MaximizeChanged`
    /// consumed it or `LiveSecondary` cached the new size).
    fn discard_look_of_other_size(&mut self, rect: ScreenRect) -> Option<F> {
        let mismatch = self.look.as_ref().is_some_and(|look| {
            (look.ext_rc.width, look.ext_rc.height) != (rect.width, rect.height)
        });
        mismatch.then(|| self.look.take().map(|look| look.frame)).flatten()
    }
}

fn shows_whole(content: SizeInt32, rect: ScreenRect) -> bool {
    content.Width == rect.width && content.Height == rect.height
}

/// A capture of the foreground window kept running, so a minimize or close the app does on
/// its own (no click or shortcut the shell could see coming) still animates the window as it
/// looked a moment ago. Each new frame replaces the one held before and nothing is copied: the
/// worker copies the held frame into the snapshot cache when an animation is about to need it,
/// when the window changes size, or when another window comes to the front. A window that does
/// not change delivers no frames, so this costs nothing while the desktop is still.
pub(crate) struct LiveWindowCapture {
    pub(crate) hwnd: isize,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    closed: Arc<AtomicBool>,
    state: Arc<std::sync::Mutex<LiveState<Direct3D11CaptureFrame>>>,
}

/// How long a window has to keep its new size before its capture starts again for it.
const LIVE_RESIZE_SETTLE: Duration = Duration::from_millis(300);

/// How often the worker looks at a window that keeps changing: it may have gone full screen.
const LIVE_LOOK_AT: Duration = Duration::from_secs(2);

/// Shortest gap between two of its frames: DWM draws the window again for each, so not at the
/// display's rate, but often enough for the last one to be the window as it was a moment ago.
const LIVE_FRAME_INTERVAL: Duration = Duration::from_millis(100);

impl LiveWindowCapture {
    /// `resized` is the size its frames are of, where a capture before this one saw it.
    pub(crate) fn start(
        winrt_device: &IDirect3DDevice,
        hwnd: HWND,
        wake: &Arc<WakeEvent>,
        resized: Option<SizeInt32>,
    ) -> windows::core::Result<Self> {
        let item = create_capture_item_for_window(hwnd)?;
        let size = resized.map_or_else(|| item.Size(), Ok)?;
        if size.Width <= 0 || size.Height <= 0 {
            return Err(E_FAIL.into());
        }
        // Two buffers: one held here, one for the compositor to draw the next frame into.
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            2,
            size,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsBorderRequired(false)?;
        let _ = session.SetIsCursorCaptureEnabled(false);
        if let Err(err) = session.SetMinUpdateInterval(TimeSpan {
            duration: (LIVE_FRAME_INTERVAL.as_nanos() / 100) as i64,
        }) {
            crate::probe_dwm_visual::capture_log(&format!(
                "win_anim: SetMinUpdateInterval failed for hwnd={:#x}: {err}",
                hwnd.0 as isize
            ));
        }

        let raw = hwnd.0 as isize;
        let closed = Arc::new(AtomicBool::new(false));
        let state = Arc::new(std::sync::Mutex::new(LiveState::new(size)));
        let (state_cb, wake_cb, closed_cb) =
            (Arc::clone(&state), Arc::clone(wake), Arc::clone(&closed));
        let token = pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, _>::new(
            move |pool, _| {
                if closed_cb.load(Ordering::Acquire) {
                    return Ok(());
                }
                let Some(pool) = pool.as_ref() else {
                    return Ok(());
                };
                // Keep only the newest frame; close every superseded frame immediately.
                let mut newest: Option<Direct3D11CaptureFrame> = None;
                while let Ok(frame) = pool.TryGetNextFrame() {
                    if let Some(prev) = newest.replace(frame) {
                        let _ = prev.Close();
                    }
                }
                if let Some(frame) = newest {
                    if closed_cb.load(Ordering::Acquire) {
                        let _ = frame.Close();
                        return Ok(());
                    }
                    let Ok(content) = frame.ContentSize() else {
                        let _ = frame.Close();
                        return Ok(());
                    };
                    let rects = rects_on_screen(HWND(raw as *mut c_void));
                    // Never call into WinRT while holding the lock: the worker takes it too, and
                    // the pool's own lock is held around this callback.
                    let (spare, wake) = state_cb.lock().map_or((None, false), |mut state| {
                        state.offer(frame, content, rects, Instant::now())
                    });
                    if let Some(spare) = spare {
                        let _ = spare.Close();
                    }
                    if wake && !closed_cb.load(Ordering::Acquire) {
                        wake_cb.signal();
                    }
                }
                Ok(())
            },
        ))?;
        session.StartCapture()?;
        Ok(Self {
            hwnd: raw,
            pool,
            session,
            token,
            closed,
            state,
        })
    }

    /// Whether a frame of the window is held, so the cache can have it at any moment.
    pub(crate) fn has_look(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.look.is_some())
    }

    /// Whether the cache never had the held frame. One it had may be older than what is there
    /// now, once the window is of another size or no longer in front.
    pub(crate) fn is_unsaved(&self) -> bool {
        self.state.lock().is_ok_and(|state| state.look.as_ref().is_some_and(|look| !look.saved))
    }

    /// When the worker should look at the window again (`look_again`), if it changed.
    pub(crate) fn due(&self) -> Option<Instant> {
        let state = self.state.lock().ok()?;
        state.note.then(|| state.resized.map_or_else(Instant::now, |(_, at)| at + LIVE_RESIZE_SETTLE))
    }

    pub(crate) fn moved(&self, win_rc: ScreenRect, ext_rc: ScreenRect) {
        if let Ok(mut state) = self.state.lock() {
            state.moved(win_rc, ext_rc);
        }
    }

    /// Discards the held frame if its dimensions differ from `rect`, closing it outside the lock.
    pub(crate) fn discard_look_of_other_size(&self, rect: ScreenRect) {
        let spare = self
            .state
            .lock()
            .ok()
            .and_then(|mut state| state.discard_look_of_other_size(rect));
        if let Some(frame) = spare {
            let _ = frame.Close();
        }
    }

    /// Clears what `due` told of, and gives the window's new size if it was resized: this
    /// capture sees no more of it then, and another has to start. (New buffers for this one
    /// would do, but a window that is still then sends no frame into them.)
    pub(crate) fn look_again(&self) -> Option<SizeInt32> {
        let mut state = self.state.lock().ok()?;
        state.note = false;
        state.resized.map(|(size, _)| size)
    }

    /// Puts the last look in the cache, as the window looks now. Whether the cache changed.
    pub(crate) fn save_look(
        &self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        cache: &mut SnapshotCache,
    ) -> bool {
        // Taken out, as the callback must not wait for the copy; a newer one stays instead.
        let Some((mut look, resized_at)) = self.state.lock().ok().and_then(|mut state| {
            let resized_at = state.resized.map(|(_, at)| at);
            Some((state.look.take()?, resized_at))
        }) else {
            return false;
        };
        let cached = cache
            .peek(self.hwnd)
            .map(|snap| (snap.extended_bounds, snap.captured_at));
        let action = should_save_live_look(
            look.saved,
            look.moved_since_save,
            look.ext_rc,
            resized_at,
            cached,
        );
        let mut changed = false;
        match action {
            SaveLookAction::Confirm => {
                let _ = cache.confirm(self.hwnd, look.ext_rc);
            }
            SaveLookAction::Skip => {
                let _ = look.frame.Close();
                return false;
            }
            SaveLookAction::Copy => {
                if let Ok(texture) =
                    copy_window_frame_to_gpu(device, context, self.hwnd, &look.frame, look.win_rc, look.ext_rc)
                {
                    let now = Instant::now();
                    cache.insert(
                        self.hwnd,
                        CachedSnapshot {
                            texture,
                            extended_bounds: look.ext_rc,
                            // SAFETY: Read-only window state query.
                            is_minimized: unsafe { IsIconic(HWND(self.hwnd as *mut c_void)) }
                                .as_bool(),
                            captured_at: now,
                            last_used_at: now,
                        },
                    );
                    look.saved = true;
                    look.moved_since_save = false;
                    changed = true;
                }
            }
        }
        let spare = match self.state.lock() {
            Ok(mut state) if state.look.is_none() => {
                state.look = Some(look);
                None
            }
            _ => Some(look.frame),
        };
        if let Some(frame) = spare {
            let _ = frame.Close();
        }
        changed
    }

    fn let_go(&self) {
        let held = self.state.lock().ok().and_then(|mut state| state.look.take());
        if let Some(look) = held {
            let _ = look.frame.Close();
        }
    }
}

impl Drop for LiveWindowCapture {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Release);
        let _ = self.pool.RemoveFrameArrived(self.token);
        self.let_go();
        close_apart(self.hwnd, &self.session, &self.pool);
    }
}

/// The rect and the visible frame of a window that is on screen.
pub(crate) fn rects_on_screen(hwnd: HWND) -> Option<(ScreenRect, ScreenRect)> {
    // SAFETY: Read-only window state queries.
    if !unsafe { IsWindowVisible(hwnd) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
        return None;
    }
    Some((raw_window_rect(hwnd)?, extended_frame_bounds(hwnd)?))
}

/// Public documented `IGraphicsCaptureItemInterop` IID (`Windows.Graphics.Capture.Interop.h`).
const IID_IGRAPHICS_CAPTURE_ITEM_INTEROP: GUID =
    GUID::from_u128(0x3628_e81b_3cac_4c60_b7f4_23ce_0e0c_3356);

type CreateForWindowFn = unsafe extern "system" fn(
    this: *mut c_void,
    window: HWND,
    riid: *const GUID,
    result: *mut *mut c_void,
) -> HRESULT;

fn create_capture_item_for_window(hwnd: HWND) -> windows::core::Result<GraphicsCaptureItem> {
    let class_id = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureItem");
    // SAFETY: Standard WinRT activation factory query for `GraphicsCaptureItem`.
    let factory: IInspectable = unsafe { RoGetActivationFactory(&class_id)? };
    let mut interop_raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: Queries documented `IGraphicsCaptureItemInterop` (`IUnknown`-derived) interface.
    unsafe { factory.query(&IID_IGRAPHICS_CAPTURE_ITEM_INTEROP, &mut interop_raw) }.ok()?;
    if interop_raw.is_null() {
        return Err(E_FAIL.into());
    }
    // SAFETY: `IGraphicsCaptureItemInterop` inherits `IUnknown` (slots 0..=2); slot 3 is `CreateForWindow`.
    let (hr, item_raw) = unsafe {
        let vtbl = *(interop_raw as *const *const *const c_void);
        let create_fn: CreateForWindowFn = std::mem::transmute(*vtbl.add(3));
        let mut out: *mut c_void = std::ptr::null_mut();
        let hr = create_fn(interop_raw, hwnd, &GraphicsCaptureItem::IID, &mut out);
        let release_fn: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtbl.add(2));
        release_fn(interop_raw);
        (hr, out)
    };
    hr.ok()?;
    if item_raw.is_null() {
        return Err(E_FAIL.into());
    }
    // SAFETY: `CreateForWindow` returned an owning COM reference matching `GraphicsCaptureItem::IID`.
    Ok(unsafe { GraphicsCaptureItem::from_raw(item_raw) })
}

/// Maximum per-axis pixel tolerance between WGC `ContentSize` and queried Win32 bounds (DPI rounding).
const WGC_SIZE_TOLERANCE_PX: u32 = 2;

/// Computes exact GPU crop box inside the WGC texture to strip any invisible Win11 shadow border
/// (`GetWindowRect` vs `DWMWA_EXTENDED_FRAME_BOUNDS`) and any `tex_desc > ContentSize` padding.
/// Returns `None` if the frame was truncated by an undersized pool buffer or its `ContentSize`
/// diverged from the expected window bounds (e.g. maximized/restored mid-capture).
pub(crate) fn compute_window_crop_box(
    tex_w: u32,
    tex_h: u32,
    content_w: u32,
    content_h: u32,
    win_rc: ScreenRect,
    ext_rc: ScreenRect,
) -> Option<D3D11_BOX> {
    if content_w == 0 || content_h == 0 || content_w > tex_w || content_h > tex_h {
        return None;
    }
    if win_rc.width <= 0 || win_rc.height <= 0 || ext_rc.width <= 0 || ext_rc.height <= 0 {
        return None;
    }

    let (win_w, win_h) = (win_rc.width as u32, win_rc.height as u32);
    let (ext_w, ext_h) = (ext_rc.width as u32, ext_rc.height as u32);
    let min_w = win_w.min(ext_w).saturating_sub(WGC_SIZE_TOLERANCE_PX);
    let max_w = win_w.max(ext_w).saturating_add(WGC_SIZE_TOLERANCE_PX);
    let min_h = win_h.min(ext_h).saturating_sub(WGC_SIZE_TOLERANCE_PX);
    let max_h = win_h.max(ext_h).saturating_add(WGC_SIZE_TOLERANCE_PX);
    if !(min_w..=max_w).contains(&content_w) || !(min_h..=max_h).contains(&content_h) {
        return None;
    }

    let matches_win = content_w.abs_diff(win_w) <= WGC_SIZE_TOLERANCE_PX
        && content_h.abs_diff(win_h) <= WGC_SIZE_TOLERANCE_PX;
    let matches_ext = content_w.abs_diff(ext_w) <= WGC_SIZE_TOLERANCE_PX
        && content_h.abs_diff(ext_h) <= WGC_SIZE_TOLERANCE_PX;

    let (crop_l, crop_t, crop_r, crop_b) = if matches_win && !matches_ext {
        let l = (ext_rc.x - win_rc.x).max(0) as u32;
        let t = (ext_rc.y - win_rc.y).max(0) as u32;
        let r = l.saturating_add(ext_w).min(content_w);
        let b = t.saturating_add(ext_h).min(content_h);
        if r > l && b > t {
            (l, t, r, b)
        } else {
            (0, 0, content_w, content_h)
        }
    } else {
        (0, 0, content_w, content_h)
    };

    if crop_r <= crop_l || crop_b <= crop_t {
        return None;
    }
    Some(D3D11_BOX {
        left: crop_l,
        top: crop_t,
        right: crop_r,
        bottom: crop_b,
        front: 0,
        back: 1,
    })
}

/// Side of the square read back from the middle of a window frame by [`CoverageProbe`].
const COVERAGE_PATCH: u32 = 16;

/// Reuses a single 16×16 staging texture to check whether a newly shown window has drawn pixels
/// before allocating a full mipmapped GPU copy.
#[derive(Default)]
pub(crate) struct CoverageProbe {
    staging: Option<(DXGI_FORMAT, ID3D11Texture2D)>,
}

impl CoverageProbe {
    /// How much of the middle of a captured WGC frame has anything drawn (alpha above zero),
    /// from 0 to 1. Checks the raw WGC surface directly so empty frames skip allocating a full
    /// mipmapped texture and `GenerateMips`.
    pub(crate) fn wgc_frame_coverage(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        frame: &Direct3D11CaptureFrame,
        win_rc: ScreenRect,
        ext_rc: ScreenRect,
    ) -> Option<f32> {
        let surface = frame.Surface().ok()?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().ok()?;
        // SAFETY: Extracts the underlying `ID3D11Texture2D` from the live WGC frame surface.
        let src_tex: ID3D11Texture2D = unsafe { access.GetInterface() }.ok()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: Read-only D3D11 texture descriptor query.
        unsafe { src_tex.GetDesc(&mut desc) };
        let content = frame.ContentSize().ok()?;
        let crop = compute_window_crop_box(
            desc.Width,
            desc.Height,
            content.Width.max(0) as u32,
            content.Height.max(0) as u32,
            win_rc,
            ext_rc,
        )?;
        self.texture_coverage(device, context, &src_tex, desc.Format, crop)
    }

    /// Reads back a centered `16×16` patch inside `crop` using the cached staging texture.
    pub(crate) fn texture_coverage(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        tex: &ID3D11Texture2D,
        format: DXGI_FORMAT,
        crop: D3D11_BOX,
    ) -> Option<f32> {
        let crop_w = crop.right.saturating_sub(crop.left);
        let crop_h = crop.bottom.saturating_sub(crop.top);
        let w = COVERAGE_PATCH.min(crop_w);
        let h = COVERAGE_PATCH.min(crop_h);
        if w == 0 || h == 0 {
            return None;
        }
        let needs_staging = self.staging.as_ref().is_none_or(|(fmt, _)| *fmt != format);
        if needs_staging {
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: COVERAGE_PATCH,
                Height: COVERAGE_PATCH,
                MipLevels: 1,
                ArraySize: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut created = None;
            // SAFETY: Allocates one reusable 16x16 CPU-readable staging texture on `device`.
            unsafe {
                device
                    .CreateTexture2D(&staging_desc, None, Some(&mut created))
                    .ok()?;
            }
            self.staging = Some((format, created?));
        }
        let (_, staging) = self.staging.as_ref()?;
        let left = crop.left + (crop_w - w) / 2;
        let top = crop.top + (crop_h - h) / 2;
        let patch = D3D11_BOX {
            left,
            top,
            front: 0,
            right: left + w,
            bottom: top + h,
            back: 1,
        };
        // SAFETY: Copies at most 16x16 texels into the cached 16x16 staging texture, maps, reads, unmaps.
        unsafe {
            context.CopySubresourceRegion(staging, 0, 0, 0, 0, tex, 0, Some(&patch));
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .ok()?;
            let mut drawn = 0usize;
            for row in 0..h as usize {
                let line = std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(row * mapped.RowPitch as usize),
                    w as usize * 4,
                );
                drawn += line.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
            }
            context.Unmap(staging, 0);
            Some(drawn as f32 / (w * h) as f32)
        }
    }
}

/// Width and height, at most, of the small version of a picture that [`picture_detail`] looks at.
const DETAIL_SIZE: u32 = 64;
/// How far two neighbouring points of it are apart, of 255, to count as something drawn.
const DETAIL_STEP: u8 = 4;

/// How much of a picture has something drawn on it, from 0 (one flat colour) to 1, judged by a
/// version of it small enough to read back at once. `None` when it has no such version.
fn picture_detail(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    picture: &GpuTexture,
) -> Option<f32> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: Read-only D3D11 texture descriptor query.
    unsafe { picture._texture.GetDesc(&mut desc) };
    let level = (0..desc.MipLevels)
        .find(|level| (desc.Width.max(desc.Height) >> level) <= DETAIL_SIZE)?;
    let (pixels, w, _) = read_level(device, context, picture, &desc, level)?;
    Some(detail_of(&pixels, w as usize))
}

/// How long a picture on its way back for a tile is waited for without stopping the thread;
/// past it (a GPU that busy), it is waited for.
const READBACK_PATIENCE: Duration = Duration::from_millis(250);

/// A small copy of a window's picture on its way back from the GPU, for the Dock's tile of it
/// once minimized: the smallest level of its mip chain at least `at_least` pixels across its
/// longer side, a few dozen KB. Asked for without waiting, taken once the GPU has made it.
pub(crate) struct PictureReadback {
    staging: ID3D11Texture2D,
    width: u32,
    height: u32,
    asked_at: Instant,
}

impl PictureReadback {
    /// Asks the GPU for the copy (it is read when it is ready, by [`Self::take`]).
    pub(crate) fn ask(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        picture: &GpuTexture,
        at_least: u32,
    ) -> Option<Self> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: Read-only D3D11 texture descriptor query.
        unsafe { picture._texture.GetDesc(&mut desc) };
        let longer = desc.Width.max(desc.Height);
        let level = (0..desc.MipLevels.max(1))
            .rev()
            .find(|level| (longer >> level) >= at_least)
            .unwrap_or(0);
        let (width, height) = ((desc.Width >> level).max(1), (desc.Height >> level).max(1));
        let small = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        };
        let mut staging = None;
        // SAFETY: Makes a texture of the level's size and sends the GPU the copy of that one
        // level (sent now: a copy left queued would not be made until something else is drawn).
        unsafe {
            device.CreateTexture2D(&small, None, Some(&mut staging)).ok()?;
            let staging = staging?;
            context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &picture._texture, level, None);
            context.Flush();
            Some(Self {
                staging,
                width,
                height,
                asked_at: Instant::now(),
            })
        }
    }

    /// The copy as premultiplied BGRA (as DWM draws it, and as the Dock's icons are), once the
    /// GPU has made it; `Err(self)` while it has not, for a later try.
    pub(crate) fn take(
        self,
        context: &ID3D11DeviceContext,
    ) -> Result<Option<shell_core::IconBitmap>, Self> {
        let wait = self.asked_at.elapsed() >= READBACK_PATIENCE;
        let flags = if wait {
            0
        } else {
            D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Maps the copy for reading (without waiting but past the patience); a mapping
        // taken is given back below.
        let mapped_ok =
            unsafe { context.Map(&self.staging, 0, D3D11_MAP_READ, flags, Some(&mut mapped)) };
        if mapped_ok.is_err() {
            return if wait { Ok(None) } else { Err(self) };
        }
        let (w, h) = (self.width as usize, self.height as usize);
        let mut bgra = Vec::with_capacity(w * h);
        for row in 0..h {
            // SAFETY: `h` rows of `w` BGRA points, each row `RowPitch` bytes long.
            let line = unsafe {
                std::slice::from_raw_parts(
                    mapped.pData.cast::<u8>().add(row * mapped.RowPitch as usize),
                    w * 4,
                )
            };
            bgra.extend(line.as_chunks::<4>().0.iter().map(|px| u32::from_le_bytes(*px)));
        }
        // SAFETY: Mapped above.
        unsafe { context.Unmap(&self.staging, 0) };
        Ok(Some(shell_core::IconBitmap::new(self.width, self.height, bgra)))
    }
}

/// Reads level `level` of `picture` back, as rows of BGRA points, with its width and height.
fn read_level(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    picture: &GpuTexture,
    desc: &D3D11_TEXTURE2D_DESC,
    level: u32,
) -> Option<(Vec<[u8; 4]>, u32, u32)> {
    let (w, h) = ((desc.Width >> level).max(1), (desc.Height >> level).max(1));
    let small = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
        ..*desc
    };
    let mut staging = None;
    let mut pixels = Vec::with_capacity((w * h) as usize);
    // SAFETY: Copies one whole level into a texture of its size, and reads its rows in bounds.
    unsafe {
        device.CreateTexture2D(&small, None, Some(&mut staging)).ok()?;
        let staging = staging?;
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &picture._texture, level, None);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
        for row in 0..h as usize {
            let line = std::slice::from_raw_parts(
                mapped.pData.cast::<u8>().add(row * mapped.RowPitch as usize),
                w as usize * 4,
            );
            pixels.extend_from_slice(line.as_chunks::<4>().0);
        }
        context.Unmap(&staging, 0);
    }
    Some((pixels, w, h))
}

/// A version of `picture` at most `side` points across, for the tests to look at.
#[cfg(test)]
pub(super) fn small_version(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    picture: &GpuTexture,
    side: u32,
) -> Option<(Vec<[u8; 4]>, u32, u32)> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: Read-only D3D11 texture descriptor query.
    unsafe { picture._texture.GetDesc(&mut desc) };
    let level = (0..desc.MipLevels).find(|level| (desc.Width.max(desc.Height) >> level) <= side)?;
    read_level(device, context, picture, &desc, level)
}

/// The share of points that differ from the one to their right or below, leaving out the rim,
/// where a window has its border and round corners with nothing drawn in it too.
pub(super) fn detail_of(pixels: &[[u8; 4]], width: usize) -> f32 {
    let height = pixels.len().checked_div(width).unwrap_or(0);
    if width < 4 || height < 4 {
        return 0.0;
    }
    let apart = |a: usize, b: usize| {
        pixels[a][..3].iter().zip(&pixels[b][..3]).any(|(a, b)| a.abs_diff(*b) >= DETAIL_STEP)
    };
    let inner = (1..height - 2).flat_map(|y| (1..width - 2).map(move |x| y * width + x));
    let drawn = inner.filter(|&at| apart(at, at + 1) || apart(at, at + width)).count();
    drawn as f32 / ((width - 3) * (height - 3)) as f32
}

/// Whether a frame with `fresh` detail is of a window that has not drawn what its `picture` from
/// before has. One that is as plain as it was is not.
fn is_blank_beside(fresh: f32, picture: f32) -> bool {
    picture >= 0.04 && fresh < picture * 0.25
}

/// Whether `fresh`, a window as it is now, has next to nothing of what `before` has.
pub(crate) fn shows_nothing_of(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    fresh: &GpuTexture,
    before: &GpuTexture,
) -> bool {
    let detail = |picture| picture_detail(device, context, picture);
    detail(fresh)
        .zip(detail(before))
        .is_some_and(|(fresh, before)| is_blank_beside(fresh, before))
}

pub(crate) fn copy_window_frame_to_gpu(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    hwnd: isize,
    frame: &Direct3D11CaptureFrame,
    win_rc: ScreenRect,
    ext_rc: ScreenRect,
) -> windows::core::Result<GpuTexture> {
    let surface = frame.Surface()?;
    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
    // SAFETY: Extracts the underlying `ID3D11Texture2D` from the live WGC frame surface.
    let src_tex: ID3D11Texture2D = unsafe { access.GetInterface() }?;
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: Read-only D3D11 texture descriptor query.
    unsafe { src_tex.GetDesc(&mut desc) };

    let content = frame.ContentSize()?;
    let crop = compute_window_crop_box(
        desc.Width,
        desc.Height,
        content.Width.max(0) as u32,
        content.Height.max(0) as u32,
        win_rc,
        ext_rc,
    )
    .ok_or(E_FAIL)?;

    let out_w = crop.right - crop.left;
    let out_h = crop.bottom - crop.top;
    // Allocate a full GPU mip chain (`MipLevels = 0` + `D3D11_RESOURCE_MISC_GENERATE_MIPS`)
    // so extreme horizontal minification in the Genie funnel neck (e.g. 1920px -> 54px) has
    // zero text shimmer / Nyquist aliasing (~0.15 ms once on capture).
    let out_desc = D3D11_TEXTURE2D_DESC {
        Width: out_w,
        Height: out_h,
        MipLevels: 0,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
    };

    let mut dst_tex = None;
    let mut srv = None;
    // SAFETY: Creates owned mipmapped GPU texture, copies mip 0 in VRAM, and generates hardware mips.
    unsafe {
        device.CreateTexture2D(&out_desc, None, Some(&mut dst_tex))?;
        let dst_tex = dst_tex.ok_or(E_FAIL)?;
        context.CopySubresourceRegion(&dst_tex, 0, 0, 0, 0, &src_tex, 0, Some(&crop));
        crate::title_strip::dress(context, hwnd, &dst_tex, &src_tex, &crop);
        device.CreateShaderResourceView(&dst_tex, None, Some(&mut srv))?;
        let srv = srv.ok_or(E_FAIL)?;
        context.GenerateMips(&srv);
        Ok(GpuTexture {
            _texture: dst_tex,
            srv,
            // Full mip chain adds ~33% VRAM over base level.
            bytes: ((out_w as usize) * (out_h as usize) * 16) / 3,
        })
    }
}

/// Copies `rect` from the running DWM shared-visual capture (`CaptureSource`) purely on the GPU:
/// zero GDI `BitBlt`, zero `GetDIBits`, zero CPU pixel loop, and already excludes the Dock, menu
/// bar, and animation overlay. Returns `None` when no DWM capture covers `rect`.
pub(crate) fn capture_screen_crop_gpu(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    sources: &[CaptureSource],
    rect: ScreenRect,
    wait: Duration,
) -> Option<GpuTexture> {
    if rect.is_empty() {
        return None;
    }
    for source in sources.iter().filter(|s| s.uses_dwm_visual()) {
        let Some((crop, captured)) = source.snapshot_rect(rect, wait) else {
            continue;
        };
        if captured != rect {
            continue;
        }
        if let Some(tex) = copy_shared_crop_to_gpu(device, context, &crop, wait) {
            return Some(tex);
        }
    }
    None
}

fn copy_shared_crop_to_gpu(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    crop: &SharedCrop,
    wait: Duration,
) -> Option<GpuTexture> {
    let (w, h) = crop.size;
    if w == 0 || h == 0 {
        return None;
    }
    let shared = crop.open(device).ok()?;
    let mutex = shared.cast().ok()?;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    let mut srv = None;
    // SAFETY: Creates a plain GPU texture on `device` and its SRV.
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
    }
    let tex = tex?;
    // SAFETY: `tex` has shader-resource binding.
    unsafe { device.CreateShaderResourceView(&tex, None, Some(&mut srv)) }.ok()?;
    let deadline = Instant::now() + wait;
    let lock = loop {
        if let Ok(Some(lock)) = CropLock::acquire(&mutex) {
            break lock;
        }
        if Instant::now() >= deadline {
            return None;
        }
    };
    // SAFETY: Same-size, same-format VRAM copy while the shared crop's keyed mutex is held.
    unsafe { context.CopyResource(&tex, &shared) };
    drop(lock);
    Some(GpuTexture {
        _texture: tex,
        srv: srv?,
        bytes: (w as usize) * (h as usize) * 4,
    })
}

/// Copies what the screen shows in `rect` right now (as DWM composed it; windows excluded from
/// capture, like the overlay, are left out) into an opaque texture.
pub(crate) fn screen_crop_to_gpu(device: &ID3D11Device, rect: ScreenRect) -> Option<GpuTexture> {
    if rect.width <= 0 || rect.height <= 0 {
        return None;
    }
    // SAFETY: Waits for DWM to show the screen without what was taken off it just now: the
    // switcher the window was chosen in goes as this is asked for.
    let _ = unsafe { DwmFlush() };
    let (w, h) = (rect.width, rect.height);
    let mut pixels = vec![0u32; (w as usize) * (h as usize)];
    // SAFETY: Screen DC copy into a private bitmap, read back into `pixels` (exactly `w * h`
    // 32-bit top-down rows); every GDI handle is released below.
    let copied = unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let mut rows = 0;
        if !mem.is_invalid() && !bmp.is_invalid() {
            let old = SelectObject(mem, bmp.into());
            let blitted = BitBlt(mem, 0, 0, w, h, Some(screen), rect.x, rect.y, SRCCOPY).is_ok();
            SelectObject(mem, old);
            if blitted {
                let mut info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                rows = GetDIBits(
                    screen,
                    bmp,
                    0,
                    h as u32,
                    Some(pixels.as_mut_ptr().cast()),
                    &mut info,
                    DIB_RGB_COLORS,
                );
            }
        }
        if !bmp.is_invalid() {
            let _ = DeleteObject(bmp.into());
        }
        if !mem.is_invalid() {
            let _ = DeleteDC(mem);
        }
        ReleaseDC(None, screen);
        rows == h
    };
    if !copied {
        return None;
    }
    // GDI leaves alpha undefined.
    for px in &mut pixels {
        *px |= 0xFF00_0000;
    }

    let desc = D3D11_TEXTURE2D_DESC {
        Width: w as u32,
        Height: h as u32,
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
        SysMemPitch: (w as u32) * 4,
        SysMemSlicePitch: 0,
    };
    let mut tex = None;
    let mut srv = None;
    // SAFETY: `pixels` outlives `CreateTexture2D`, with an exact `w * 4` row pitch.
    unsafe {
        device.CreateTexture2D(&desc, Some(&init), Some(&mut tex)).ok()?;
        let tex = tex?;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
        Some(GpuTexture {
            _texture: tex,
            srv: srv?,
            bytes: pixels.len() * 4,
        })
    }
}

/// What the Dock's glass sees behind `rect` now (its capture, so without the Dock or the
/// overlay), copied onto `device`. Subscribes to `source` for one crop and waits up to `wait`
/// for it: a new crop is cut at once from the capture's last complete frame. `owner` receives
/// the capture's frame message, which it ignores. `None` when it does not arrive in time or
/// cannot be shared with `device`.
pub(crate) fn glass_crop_to_gpu(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    source: &CaptureSource,
    owner: HWND,
    rect: ScreenRect,
    wait: Duration,
) -> Option<(GpuTexture, ScreenRect)> {
    if rect.is_empty() {
        return None;
    }
    let client = source.subscribe(owner)?;
    client.set_suppress_notify(true);
    client.request(rect, (rect.width as u32, rect.height as u32));
    let deadline = Instant::now() + wait;
    let frame = loop {
        if let Some(Some(frame)) = client.with_frame(false, |frame| frame.cloned()) {
            break frame;
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    drop(client);
    if frame.rotation != 0 || frame.region.is_empty() {
        return None;
    }
    let (w, h) = frame.crop.size;
    let shared = frame.crop.open(device).ok()?;
    let mutex = shared.cast().ok()?;
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut tex = None;
    let mut srv = None;
    // SAFETY: A plain texture on `device`; its view is created right after.
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
    }
    let tex = tex?;
    // SAFETY: `tex` has shader-resource binding.
    unsafe { device.CreateShaderResourceView(&tex, None, Some(&mut srv)) }.ok()?;
    // The capture worker holds the crop's keyed mutex only while it writes it.
    let lock = loop {
        if let Ok(Some(lock)) = CropLock::acquire(&mutex) {
            break lock;
        }
        if Instant::now() >= deadline {
            return None;
        }
    };
    // SAFETY: Same-size, same-format copy while the shared crop's keyed mutex is held.
    unsafe { context.CopyResource(&tex, &shared) };
    drop(lock);
    Some((
        GpuTexture {
            _texture: tex,
            srv: srv?,
            bytes: (w as usize) * (h as usize) * 4,
        },
        frame.region,
    ))
}

/// Wraps a D3D11 device into a WinRT `IDirect3DDevice` for WGC frame pools.
pub(crate) fn create_winrt_d3d_device(dxgi: &IDXGIDevice) -> windows::core::Result<IDirect3DDevice> {
    // SAFETY: Standard WinRT interop wrapping our live `IDXGIDevice`.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(dxgi)? };
    inspectable.cast()
}

/// The most a maximized window hangs over the edges of its display: the border it is resized by,
/// at the largest scales.
const MAXIMIZED_OVERHANG: i32 = 32;

/// What is seen of a maximized window with its frame at `frame`. One that draws its own title bar
/// may tell Windows its frame with the border it is resized by, which hangs over the `work` area on
/// each side alike; one that covers more than that area has just what hangs over `display` left out.
fn seen_maximized(frame: ScreenRect, display: ScreenRect, work: ScreenRect) -> ScreenRect {
    let over = work.x - frame.x;
    let around = ScreenRect::new(
        work.x - over,
        work.y - over,
        work.width + 2 * over,
        work.height + 2 * over,
    );
    if (1..=MAXIMIZED_OVERHANG).contains(&over) && frame == around {
        return work;
    }
    let (left, top) = (frame.x.max(display.x), frame.y.max(display.y));
    let (right, bottom) = (frame.right().min(display.right()), frame.bottom().min(display.bottom()));
    let cut = [left - frame.x, top - frame.y, frame.right() - right, frame.bottom() - bottom];
    if right <= left || bottom <= top || cut.iter().any(|&cut| cut > MAXIMIZED_OVERHANG) {
        return frame;
    }
    ScreenRect::new(left, top, right - left, bottom - top)
}

/// Queries physical `DWMWA_EXTENDED_FRAME_BOUNDS` (falling back to `GetWindowRect`), of a maximized
/// window only what is seen of it (`seen_maximized`).
pub(crate) fn extended_frame_bounds(hwnd: HWND) -> Option<ScreenRect> {
    let mut rect = RECT::default();
    // SAFETY: Queries standard DWM extended frame bounds for `hwnd`.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast::<c_void>(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if hr.is_err() {
        // SAFETY: Fallback Win32 rect query.
        unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return None;
    }
    let frame = ScreenRect::new(rect.left, rect.top, w, h);
    // SAFETY: Read-only window state query.
    if !unsafe { IsZoomed(hwnd) }.as_bool() {
        return Some(frame);
    }
    Some(seen_maximized(frame, monitor_bounds_for_hwnd(hwnd), work_area_for_hwnd(hwnd)))
}

pub(crate) fn raw_window_rect(hwnd: HWND) -> Option<ScreenRect> {
    let mut rect = RECT::default();
    // SAFETY: Valid `RECT` out-pointer.
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    if w <= 0 || h <= 0 {
        return None;
    }
    Some(ScreenRect::new(rect.left, rect.top, w, h))
}

pub(crate) fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    // SAFETY: Queries read-only `DWMWA_CLOAKED` bitmask.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

pub(crate) fn monitor_bounds_for_hwnd(hwnd: HWND) -> ScreenRect {
    // SAFETY: Read-only monitor bounds lookup for `hwnd`.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    monitor_bounds_from_hmonitor(hmon)
}

/// Each display's bounds, as `monitor_bounds_for_hwnd` gives them.
fn display_rects() -> Vec<ScreenRect> {
    crate::dpi::all_monitors_metrics()
        .iter()
        .map(|monitor| monitor.metrics.screen_rect)
        .collect()
}

/// The work area (the monitor minus reserved strips: the Dock, the taskbar) of the monitor
/// nearest `hwnd`.
pub(crate) fn work_area_for_hwnd(hwnd: HWND) -> ScreenRect {
    // SAFETY: Read-only monitor lookup for `hwnd`.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized to exact struct size.
    if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        let r = info.rcWork;
        return ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
    }
    crate::dpi::primary_monitor_metrics().work_area
}

pub(crate) fn monitor_bounds_for_rect(rect: ScreenRect) -> ScreenRect {
    let rc = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    // SAFETY: Read-only monitor bounds lookup for `rc`.
    let hmon = unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) };
    monitor_bounds_from_hmonitor(hmon)
}

fn monitor_bounds_from_hmonitor(hmon: windows::Win32::Graphics::Gdi::HMONITOR) -> ScreenRect {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized to exact struct size.
    if unsafe { GetMonitorInfoW(hmon, &mut info) }.as_bool() {
        let r = info.rcMonitor;
        return ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
    }
    crate::dpi::primary_monitor_metrics().screen_rect
}

/// Safe game/fullscreen detector that avoids blocking modern custom-titlebar apps
/// (Chrome, VS Code, Electron, WinUI3 have `WS_THICKFRAME` / `IsZoomed == true`).
pub(crate) fn is_fullscreen_or_game(hwnd: HWND, ext_rc: ScreenRect, monitor_rc: ScreenRect) -> bool {
    // SAFETY: Read-only shell notification state check.
    if let Ok(state) = unsafe { SHQueryUserNotificationState() }
        && (state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE)
    {
        return true;
    }
    if ext_rc.x <= monitor_rc.x
        && ext_rc.y <= monitor_rc.y
        && ext_rc.right() >= monitor_rc.right()
        && ext_rc.bottom() >= monitor_rc.bottom()
    {
        // SAFETY: Read-only window style queries.
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
        let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
        if (style & WS_POPUP.0) != 0 && (style & WS_THICKFRAME.0) == 0 && !zoomed {
            return true;
        }
    }
    false
}

struct OwnedHostHwnd(HWND);
impl Drop for OwnedHostHwnd {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Destroys our 1x1 hidden backdrop host HWND on the owning STA thread.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

/// Keeps the host on screen while a capture of the desktop runs. DWM attaches the windows to the
/// shared visual as its host comes on screen: with one that never did the copy is bare wallpaper,
/// and the windows and desktop icons behind an animation are gone while it runs. On screen all the
/// time, DWM would compose the copy for the host too.
struct HostOnScreen {
    hwnd: HWND,
    /// How many of these there are.
    running: Rc<Cell<usize>>,
}

impl HostOnScreen {
    fn new(hwnd: HWND, running: &Rc<Cell<usize>>) -> Self {
        running.set(running.get() + 1);
        // SAFETY: Shows this thread's own 1x1 window, off the screen, without activating it.
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        Self { hwnd, running: Rc::clone(running) }
    }
}

impl Drop for HostOnScreen {
    fn drop(&mut self) {
        self.running.set(self.running.get() - 1);
        if self.running.get() == 0 {
            // SAFETY: Hides this thread's own window. Harmless when it is gone.
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }
}

struct OwnedThumbnail(isize);
impl Drop for OwnedThumbnail {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: Releases DWM shared visual thumbnail handle.
            let _ = unsafe { DwmUnregisterThumbnail(self.0) };
        }
    }
}

/// One display's wallpaper, decoded on a thread of its own.
struct DisplayWallpaper {
    display: ScreenRect,
    loader: WallpaperLoader,
    /// Counts what was asked of `loader`, which looks again at each new one.
    epoch: u64,
    asked_at: Instant,
    /// The last one decoded: a changed wallpaper takes its place once it is ready.
    tex: Option<WallpaperGpuTexture>,
}

impl DisplayWallpaper {
    /// How long a wallpaper may take to come before the plain desktop colour is used.
    const WAIT: Duration = Duration::from_secs(2);

    fn load(display: ScreenRect, wake: &Arc<WakeEvent>) -> Self {
        let loader = WallpaperLoader::start(Arc::clone(wake));
        loader.request(display, 1, false);
        Self {
            display,
            loader,
            epoch: 1,
            asked_at: Instant::now(),
            tex: None,
        }
    }

    fn reload(&mut self) {
        self.epoch += 1;
        self.loader.request(self.display, self.epoch, true);
    }
}

/// Dedicated on-demand excluded-window backdrop capturer (B1) using `DwmpCreateSharedMultiWindowVisual`
/// and `WallpaperCompositor`. Stays at **0% GPU/CPU in idle** because the WGC session is only opened
/// for 1 single frame during Open or Maximize transitions and closed immediately afterwards.
pub(crate) struct BackdropCapturer {
    api: DwmPrivateApi,
    _compositor: Compositor,
    dcomp_dev2: IDCompositionDevice2,
    _desktop_target: DesktopWindowTarget,
    capture_root: ContainerVisual,
    direct_visual: Visual,
    thumb: OwnedThumbnail,
    host_hwnd: OwnedHostHwnd,
    /// What keeps the host on screen.
    running: Rc<Cell<usize>>,
    wallpaper_compositor: WallpaperCompositor,
    wake: Arc<WakeEvent>,
    /// One for each display: they may differ, and do once cut to each display's size.
    wallpapers: Vec<DisplayWallpaper>,
    /// Stands in for a wallpaper that never came (`DisplayWallpaper::WAIT`).
    plain_desktop: WallpaperGpuTexture,
    cached_backdrop: Option<(ScreenRect, Option<isize>, GpuTexture, Instant)>,
}

impl BackdropCapturer {
    /// Initializes the pre-warmed DWM shared visual host strictly when
    /// `dwm_visual_capture_supported().0 == true`.
    pub(crate) fn try_new(
        device: &ID3D11Device,
        dxgi: &IDXGIDevice,
        wake: Arc<WakeEvent>,
    ) -> Option<Self> {
        if !dwm_visual_capture_supported().0 {
            return None;
        }
        let api = DwmPrivateApi::load().ok()?;
        let wallpaper_compositor = WallpaperCompositor::new(device).ok()?;
        let plain_desktop =
            create_immutable_bgra_srv(device, 1, 1, &[current_desktop_bg_bgra()]).ok()?;
        let (compositor, dcomp_dev2) = create_interop_compositor(dxgi).ok()?;
        let dcomp_dev_ptr: *mut c_void = if let Ok(dev) = compositor.cast::<IDCompositionDevice>() {
            dev.as_raw()
        } else if let Ok(dev) = compositor.cast::<IDCompositionDesktopDevice>() {
            dev.as_raw()
        } else {
            dcomp_dev2.as_raw()
        };

        let host_hwnd = create_anim_backdrop_host(&api)?;
        let mut raw_visual: *mut c_void = std::ptr::null_mut();
        let mut raw_thumb: isize = 0;
        // SAFETY: `host_hwnd` lives on this STA thread; `dcomp_dev_ptr` is alive through `compositor`.
        let hr = unsafe {
            (api.create_shared_visual)(
                host_hwnd.0,
                dcomp_dev_ptr,
                &mut raw_visual,
                &mut raw_thumb,
            )
        };
        if hr.is_err() || raw_visual.is_null() {
            return None;
        }
        let thumb = OwnedThumbnail(raw_thumb);
        // SAFETY: Ordinal 163 returns an owning `IDCompositionVisual2` pointer.
        let dcomp_visual2: IDCompositionVisual2 =
            unsafe { IDCompositionVisual2::from_raw(raw_visual) };
        let direct_visual: Visual = dcomp_visual2.cast().ok()?;

        let capture_root = compositor.CreateContainerVisual().ok()?;
        if capture_root
            .Children()
            .and_then(|c| c.InsertAtTop(&direct_visual))
            .is_err()
        {
            let root_dc: IDCompositionVisual = capture_root.cast().ok()?;
            let child_dc: IDCompositionVisual = dcomp_visual2.cast().ok()?;
            // SAFETY: Both visuals belong to the same InteropCompositor device.
            unsafe { root_dc.AddVisual(&child_dc, false, None) }.ok()?;
        }

        let desktop_interop: ICompositorDesktopInterop = compositor.cast().ok()?;
        // SAFETY: Attaches visual root to our 1x1 off-screen host HWND.
        let desktop_target = unsafe { desktop_interop.CreateDesktopWindowTarget(host_hwnd.0, false) }.ok()?;
        desktop_target.SetRoot(&capture_root).ok()?;
        // SAFETY: Commits initial composition tree.
        let _ = unsafe { dcomp_dev2.Commit() };

        let wallpapers = display_rects()
            .into_iter()
            .map(|display| DisplayWallpaper::load(display, &wake))
            .collect();

        Some(Self {
            api,
            _compositor: compositor,
            dcomp_dev2,
            _desktop_target: desktop_target,
            capture_root,
            direct_visual,
            thumb,
            host_hwnd,
            running: Rc::default(),
            wallpaper_compositor,
            wake,
            wallpapers,
            plain_desktop,
            cached_backdrop: None,
        })
    }

    pub(crate) fn poll_wallpaper(&mut self, device: &ID3D11Device) {
        for wallpaper in &mut self.wallpapers {
            if let Some(loaded) = wallpaper.loader.take_ready()
                && let Ok(tex) =
                    create_immutable_bgra_srv(device, loaded.width, loaded.height, &loaded.pixels_bgra)
            {
                wallpaper.tex = Some(tex);
                // What was put together with the one before.
                self.cached_backdrop = None;
            }
        }
    }

    /// The displays or their wallpapers may have changed: looks at each again (one that did not
    /// change is not decoded anew).
    pub(crate) fn refresh_wallpapers(&mut self) {
        let displays = display_rects();
        self.wallpapers.retain(|known| displays.contains(&known.display));
        for wallpaper in &mut self.wallpapers {
            wallpaper.reload();
        }
        for display in displays {
            self.load_wallpaper(display);
        }
    }

    fn load_wallpaper(&mut self, display: ScreenRect) {
        if !self.wallpapers.iter().any(|known| known.display == display) {
            self.wallpapers.push(DisplayWallpaper::load(display, &self.wake));
        }
    }

    /// The wallpaper of `display`. `None` while it is still on its way: better no animation than
    /// one over another display's.
    fn wallpaper_for(&self, display: ScreenRect) -> Option<&WallpaperGpuTexture> {
        let wallpaper = self.wallpapers.iter().find(|known| known.display == display)?;
        wallpaper.tex.as_ref().or_else(|| {
            (wallpaper.asked_at.elapsed() > DisplayWallpaper::WAIT).then_some(&self.plain_desktop)
        })
    }

    /// Starts a 1-frame excluded-window DWM visual capture for `monitor_bounds`.
    /// IMPORTANT: Never calls `set_excluded_from_live_preview` on external app HWNDs —
    /// exclusion is passed strictly through `phwnds_exclude` of `DwmpUpdateSharedMultiWindowVisual`.
    pub(crate) fn start_capture(
        &mut self,
        winrt_device: &IDirect3DDevice,
        monitor_bounds: ScreenRect,
        excluded: &[HWND],
        wake: &Arc<WakeEvent>,
    ) -> Option<PendingWgcSession> {
        self.load_wallpaper(monitor_bounds);
        let _ = self.capture_root.SetSize(windows_numerics::Vector2::new(
            monitor_bounds.width as f32,
            monitor_bounds.height as f32,
        ));
        let _ = self.direct_visual.SetSize(windows_numerics::Vector2::new(
            monitor_bounds.width as f32,
            monitor_bounds.height as f32,
        ));

        let mut rc_source = RECT {
            left: monitor_bounds.x,
            top: monitor_bounds.y,
            right: monitor_bounds.right(),
            bottom: monitor_bounds.bottom(),
        };
        let mut dst_size = SIZE {
            cx: monitor_bounds.width,
            cy: monitor_bounds.height,
        };
        // SAFETY: Valid thumbnail handle, exclusion list, monitor bounds, dwFlags=1.
        let hr = unsafe {
            (self.api.update_shared_visual)(
                self.thumb.0,
                std::ptr::null(),
                0,
                excluded.as_ptr(),
                excluded.len() as u32,
                &raw mut rc_source,
                &raw mut dst_size,
                1,
            )
        };
        // SAFETY: Commits exclusion list to DWM before opening the one-shot WGC visual session.
        let _ = unsafe { self.dcomp_dev2.Commit() };
        // After the list of windows is there: shown before it, the host gets none, then or later.
        let host = HostOnScreen::new(self.host_hwnd.0, &self.running);
        if hr.is_err() {
            return None;
        }

        let mut session =
            PendingWgcSession::start_for_visual(winrt_device, &self.direct_visual, wake).ok()?;
        session._host = Some(host);
        Some(session)
    }

    /// Composites the 1-frame excluded-window visual over the monitor wallpaper in VRAM.
    pub(crate) fn finish_capture(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        frame: &Direct3D11CaptureFrame,
        monitor_bounds: ScreenRect,
        excluded_hwnd: Option<isize>,
    ) -> Option<GpuTexture> {
        // Nothing to do before the wallpaper is there.
        self.wallpaper_for(monitor_bounds)?;
        let surface = frame.Surface().ok()?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().ok()?;
        // SAFETY: Extracts D3D11 texture from the WGC visual frame.
        let desktop_tex: ID3D11Texture2D = unsafe { access.GetInterface() }.ok()?;
        let mut desktop_srv = None;
        // SAFETY: Creates transient SRV on the WGC frame texture.
        unsafe { device.CreateShaderResourceView(&desktop_tex, None, Some(&mut desktop_srv)) }.ok()?;
        let desktop_srv = desktop_srv?;

        let w = monitor_bounds.width.max(1) as u32;
        let h = monitor_bounds.height.max(1) as u32;
        let out_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let (mut out_tex, mut out_rtv, mut out_srv) = (None, None, None);
        // SAFETY: Allocates GPU backdrop surface and runs 1-pass `WallpaperCompositor`.
        unsafe {
            device.CreateTexture2D(&out_desc, None, Some(&mut out_tex)).ok()?;
            let out_tex = out_tex?;
            device.CreateRenderTargetView(&out_tex, None, Some(&mut out_rtv)).ok()?;
            device.CreateShaderResourceView(&out_tex, None, Some(&mut out_srv)).ok()?;
            let out_rtv: ID3D11RenderTargetView = out_rtv?;
            let out_srv: ID3D11ShaderResourceView = out_srv?;
            self.wallpaper_compositor
                .composite(
                    context,
                    &out_rtv,
                    &desktop_srv,
                    self.wallpaper_for(monitor_bounds)?,
                    (0, 0),
                    (w, h),
                    None,
                )
                .ok()?;
            let gpu_tex = GpuTexture {
                _texture: out_tex,
                srv: out_srv,
                bytes: (w as usize) * (h as usize) * 4,
            };
            self.cached_backdrop = Some((monitor_bounds, excluded_hwnd, gpu_tex.clone(), Instant::now()));
            Some(gpu_tex)
        }
    }

    pub(crate) fn take_recent_backdrop(
        &self,
        monitor_bounds: ScreenRect,
        excluded_hwnd: Option<isize>,
        max_age: Duration,
    ) -> Option<GpuTexture> {
        let (bounds, cached_excl, tex, at) = self.cached_backdrop.as_ref()?;
        if *bounds == monitor_bounds && *cached_excl == excluded_hwnd && at.elapsed() <= max_age {
            Some(tex.clone())
        } else {
            None
        }
    }

    pub(crate) fn clear_cached_backdrop(&mut self) {
        self.cached_backdrop = None;
    }
}

unsafe extern "system" fn backdrop_host_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Standard Win32 default message processing.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn create_anim_backdrop_host(api: &DwmPrivateApi) -> Option<OwnedHostHwnd> {
    let class_name = w!("MakoWinAnimBackdropHost");
    // SAFETY: Registers a lightweight 1x1 offscreen helper class once.
    let hinst = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?;
    let wc = WNDCLASSW {
        lpfnWndProc: Some(backdrop_host_wndproc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    // SAFETY: Registration is idempotent if already registered.
    let _ = unsafe { RegisterClassW(&wc) };

    // SAFETY: Creates a 1x1 invisible click-through host HWND for `DwmpCreateSharedMultiWindowVisual`.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class_name,
            w!(""),
            WS_POPUP,
            -32000,
            -32000,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
    .ok()?;
    let _ = api.set_excluded_from_live_preview(hwnd, true);
    Some(OwnedHostHwnd(hwnd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_maximized_window_is_what_is_seen_of_it() {
        let display = ScreenRect::new(0, 0, 1920, 1080);
        let work = ScreenRect::new(0, 28, 1920, 1052);
        // Its border told as part of it, over the work area on each side alike.
        assert_eq!(seen_maximized(ScreenRect::new(-8, 20, 1936, 1068), display, work), work);
        // One that says just what is seen, and one that covers all of the display, stay as they are.
        assert_eq!(seen_maximized(work, display, work), work);
        assert_eq!(seen_maximized(display, display, work), display);
        // More than the work area, and over the edges of the display by its border.
        let over = ScreenRect::new(-8, -8, 1936, 1096);
        assert_eq!(seen_maximized(over, display, work), display);
        // On a display to the left of the first.
        let left = ScreenRect::new(-1366, 0, 1366, 768);
        assert_eq!(seen_maximized(ScreenRect::new(-1374, -8, 1382, 784), left, left), left);
        // Across two displays on purpose: that is where it is.
        let both = ScreenRect::new(-1366, 0, 3286, 1080);
        assert_eq!(seen_maximized(both, display, work), both);
    }

    #[test]
    fn crop_box_strips_invisible_win11_shadow_margins_and_texture_padding() {
        let win_rc = ScreenRect::new(93, 100, 1214, 807);
        let ext_rc = ScreenRect::new(100, 100, 1200, 800);
        let box_rc = compute_window_crop_box(1280, 832, 1214, 807, win_rc, ext_rc).unwrap();
        assert_eq!(box_rc.left, 7);
        assert_eq!(box_rc.top, 0);
        assert_eq!(box_rc.right, 1207);
        assert_eq!(box_rc.bottom, 800);
    }

    #[test]
    fn crop_box_preserves_full_content_when_wgc_already_matches_extended_bounds() {
        let win_rc = ScreenRect::new(93, 100, 1214, 807);
        let ext_rc = ScreenRect::new(100, 100, 1200, 800);
        let box_rc = compute_window_crop_box(1216, 800, 1200, 800, win_rc, ext_rc).unwrap();
        assert_eq!(box_rc.left, 0);
        assert_eq!(box_rc.top, 0);
        assert_eq!(box_rc.right, 1200);
        assert_eq!(box_rc.bottom, 800);
    }

    #[test]
    fn crop_box_rejects_frames_resized_or_truncated_mid_capture() {
        let restored_win = ScreenRect::new(93, 100, 914, 787);
        let restored_ext = ScreenRect::new(100, 100, 900, 780);
        let max_win = ScreenRect::new(-8, -8, 1936, 1056);
        let max_ext = ScreenRect::new(0, 0, 1920, 1040);

        // Window maximized before frame arrived: must not slice the top-left 900x780 corner.
        assert!(compute_window_crop_box(1920, 1040, 1920, 1040, restored_win, restored_ext).is_none());
        // Window restored before frame arrived: must not accept a smaller frame as maximized.
        assert!(compute_window_crop_box(914, 787, 914, 787, max_win, max_ext).is_none());
        // Undersized pool buffer truncated the maximized frame.
        assert!(compute_window_crop_box(914, 787, 1920, 1040, max_win, max_ext).is_none());
        // Vertical-only resize divergence.
        assert!(compute_window_crop_box(900, 1040, 900, 1040, restored_win, restored_ext).is_none());
        // Legitimate maximized window with Win11 invisible resize border still crops cleanly.
        let max_box = compute_window_crop_box(1936, 1056, 1936, 1056, max_win, max_ext).unwrap();
        assert_eq!((max_box.left, max_box.top, max_box.right, max_box.bottom), (8, 8, 1928, 1048));
    }

    #[test]
    fn a_window_with_only_its_background_is_told_from_one_that_is_drawn() {
        let Some((device, context)) = crate::dcomp::DCompContext::create_hardware(None) else {
            return;
        };
        let (w, h) = (1280u32, 720u32);
        let picture = |pixel: &dyn Fn(u32, u32) -> u32| {
            let pixels: Vec<u32> = (0..w * h).map(|i| pixel(i % w, i / w)).collect();
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 0,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                ..Default::default()
            };
            let (mut tex, mut srv) = (None, None);
            // SAFETY: A texture of the test's own, filled from a buffer of its size.
            unsafe {
                device.CreateTexture2D(&desc, None, Some(&mut tex)).expect("texture");
                let tex: ID3D11Texture2D = tex.unwrap();
                device.CreateShaderResourceView(&tex, None, Some(&mut srv)).expect("view");
                let srv = srv.unwrap();
                context.UpdateSubresource(&tex, 0, None, pixels.as_ptr().cast(), w * 4, 0);
                context.GenerateMips(&srv);
                GpuTexture { _texture: tex, srv, bytes: 0 }
            }
        };
        let detail = |p: &GpuTexture| picture_detail(&device, &context, p).expect("detail");
        let page = detail(&picture(&|x, y| if (x / 40 + y / 40) % 2 == 0 { 0xFF20_2020 } else { 0xFFC0_B0A0 }));
        // A border and nothing else.
        let rim = |x, y| x == 0 || y == 0 || x == w - 1 || y == h - 1;
        let empty = detail(&picture(&|x, y| if rim(x, y) { 0xFFFF_FFFF } else { 0xFF40_4040 }));
        // Its toolbar drawn, and the page not.
        let toolbar = detail(&picture(&|x, y| if y < 60 && x / 40 % 2 == 0 { 0xFFC0_B0A0 } else { 0xFF20_2020 }));
        assert_eq!(empty, 0.0);
        assert!(page > 0.5, "{page}");
        assert!(is_blank_beside(empty, page));
        assert!(is_blank_beside(toolbar, page), "{toolbar} of {page}");
        assert!(!is_blank_beside(page, page));
        assert!(!is_blank_beside(page * 0.6, page), "it changed while it was away");
        assert!(!is_blank_beside(empty, empty), "an empty document is as it was");
    }

    #[test]
    fn coverage_probe_reuses_single_16x16_staging_texture_and_distinguishes_empty_vs_drawn() {
        let Some((device, context)) = crate::dcomp::DCompContext::create_hardware(None) else {
            return;
        };
        let make_tex = |pixel: u32| -> ID3D11Texture2D {
            let pixels = vec![pixel; 64 * 64];
            let desc = D3D11_TEXTURE2D_DESC {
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
            };
            let init = D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: 64 * 4,
                SysMemSlicePitch: 0,
            };
            let mut tex = None;
            // SAFETY: Valid immutable 64x64 BGRA texture created on test device.
            unsafe {
                device
                    .CreateTexture2D(&desc, Some(&init), Some(&mut tex))
                    .expect("test tex");
            }
            tex.unwrap()
        };

        let empty = make_tex(0x0000_0000);
        let drawn = make_tex(0xFF22_4466);
        let crop = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: 64,
            bottom: 64,
            back: 1,
        };
        let mut probe = CoverageProbe::default();
        assert_eq!(
            probe.texture_coverage(&device, &context, &empty, DXGI_FORMAT_B8G8R8A8_UNORM, crop),
            Some(0.0)
        );
        let first_ptr = probe.staging.as_ref().unwrap().1.as_raw();
        assert_eq!(
            probe.texture_coverage(&device, &context, &drawn, DXGI_FORMAT_B8G8R8A8_UNORM, crop),
            Some(1.0)
        );
        let second_ptr = probe.staging.as_ref().unwrap().1.as_raw();
        assert_eq!(
            first_ptr, second_ptr,
            "CoverageProbe must reuse the same 16x16 staging texture across calls"
        );
    }

    fn size(w: i32, h: i32) -> SizeInt32 {
        SizeInt32 { Width: w, Height: h }
    }

    /// A window's rect with the shadow margins of Windows 11, and its visible frame.
    fn rects(x: i32, w: i32, h: i32) -> Option<(ScreenRect, ScreenRect)> {
        Some((ScreenRect::new(x - 7, 100, w + 14, h + 7), ScreenRect::new(x, 100, w, h)))
    }

    #[test]
    fn a_live_look_is_the_last_whole_frame_of_the_window() {
        let mut state = LiveState::new(size(600, 400));
        let now = Instant::now();
        assert_eq!(state.offer(1, size(600, 400), rects(0, 600, 400), now), (None, true));
        // Each frame takes the place of the one before, which goes back to the pool; the worker
        // is not woken for it.
        assert_eq!(state.offer(2, size(600, 400), rects(0, 600, 400), now), (Some(1), false));
        // Leaving the screen, half resized, and of another size: the last whole one stays.
        assert_eq!(state.offer(3, size(600, 400), None, now), (Some(3), false));
        assert_eq!(state.offer(4, size(600, 400), rects(0, 900, 700), now), (Some(4), false));
        state.note = false;
        assert_eq!(state.offer(5, size(900, 700), rects(0, 900, 700), now), (Some(5), true));
        assert_eq!(state.resized, Some((size(900, 700), now)));
        let look = state.look.as_ref().unwrap();
        assert_eq!((look.frame, look.ext_rc.width), (2, 600));
    }

    #[test]
    fn the_worker_looks_at_a_window_that_keeps_changing_only_now_and_then() {
        let mut state = LiveState::new(size(600, 400));
        let start = Instant::now();
        let woken = (0..100)
            .filter(|tenth| {
                let now = start + Duration::from_millis(tenth * 100);
                let wake = state.offer((), size(600, 400), rects(0, 600, 400), now).1;
                state.note = false;
                wake
            })
            .count();
        assert_eq!(woken, 5, "in ten seconds of ten frames each");
    }

    #[test]
    fn a_live_look_follows_the_window_only_while_it_is_of_the_same_size() {
        let mut state = LiveState::new(size(600, 400));
        state.offer((), size(600, 400), rects(0, 600, 400), Instant::now());
        state.look.as_mut().unwrap().saved = true;
        let (win, ext) = rects(50, 600, 400).unwrap();
        state.moved(win, ext);
        assert_eq!(state.look.as_ref().unwrap().ext_rc.x, 50);
        assert!(state.look.as_ref().unwrap().moved_since_save);
        let (win, ext) = rects(80, 900, 700).unwrap();
        state.moved(win, ext);
        assert_eq!(state.look.as_ref().unwrap().ext_rc.x, 50);
    }

    #[test]
    fn stale_live_look_never_overwrites_newer_snapshot_of_another_size() {
        let now = Instant::now();
        let restored = ScreenRect::new(100, 100, 900, 700);
        let restored_moved = ScreenRect::new(260, 120, 900, 700);
        let maximized = ScreenRect::new(0, 0, 1920, 1040);

        // Already saved and unchanged, cache matches -> Confirm (no copy).
        assert_eq!(
            should_save_live_look(true, false, restored, None, Some((restored, now))),
            SaveLookAction::Confirm
        );
        // Already saved, but LiveSecondary replaced cache with maximized size -> Skip!
        assert_eq!(
            should_save_live_look(true, false, restored, None, Some((maximized, now))),
            SaveLookAction::Skip
        );
        // Unsaved look after a resize, while cache already holds a post-resize snapshot -> Skip!
        let resized_at = now;
        let secondary_at = now + Duration::from_millis(25);
        assert_eq!(
            should_save_live_look(false, false, restored, Some(resized_at), Some((maximized, secondary_at))),
            SaveLookAction::Skip
        );
        // Already saved, then window moved (same size) -> Copy to refresh cached position.
        assert_eq!(
            should_save_live_look(true, true, restored_moved, None, Some((restored, now))),
            SaveLookAction::Copy
        );
        // Already saved, cache was cleared -> Copy back into cache.
        assert_eq!(
            should_save_live_look(true, false, restored, None, None),
            SaveLookAction::Copy
        );
    }

    #[test]
    fn discard_look_of_other_size_drops_only_mismatched_dimensions() {
        let mut state = LiveState::new(size(600, 400));
        state.offer(42, size(600, 400), rects(0, 600, 400), Instant::now());
        // Same size (even at another position): keep the frame.
        assert_eq!(state.discard_look_of_other_size(ScreenRect::new(100, 100, 600, 400)), None);
        assert!(state.look.is_some());
        // Different size (e.g. maximized): discard and return frame for closing.
        assert_eq!(state.discard_look_of_other_size(ScreenRect::new(0, 0, 1920, 1040)), Some(42));
        assert!(state.look.is_none());
    }

    /// `cargo test -p platform-windows --lib live_capture_of_a_window -- --ignored --nocapture`
    #[test]
    #[ignore = "shows a window on the second display"]
    fn live_capture_of_a_window_keeps_the_look_an_animation_needs() {
        use crate::dcomp::DCompContext;
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE,
            SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow, WS_OVERLAPPEDWINDOW,
        };
        let pump = |ms: u64| {
            let end = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < end {
                let mut msg = MSG::default();
                // SAFETY: Standard message pump of this test's thread.
                while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&msg) };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let primary = crate::dpi::primary_monitor_metrics().screen_rect;
        let Some(display) = display_rects().into_iter().find(|rect| *rect != primary) else {
            return;
        };
        let _ro = crate::dwm_capture::RoGuard::new().unwrap();
        let (device, context) = DCompContext::create_hardware(None).unwrap();
        let winrt = create_winrt_d3d_device(&device.cast().unwrap()).unwrap();
        // SAFETY: A window of a system class, shown without taking the focus.
        let window = OwnedHostHwnd(unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Mako live capture test"),
                WS_OVERLAPPEDWINDOW,
                display.x + 200,
                display.y + 150,
                600,
                400,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd
        });
        let hwnd = window.0;
        let raw = hwnd.0 as isize;
        let place = |x: i32, w: i32, h: i32| {
            // SAFETY: Our own window.
            unsafe {
                SetWindowPos(hwnd, None, display.x + x, display.y + 150, w, h, SWP_NOACTIVATE | SWP_NOZORDER)
            }
            .unwrap();
        };
        pump(500);
        let wake = Arc::new(WakeEvent::new().unwrap());
        let mut cap = LiveWindowCapture::start(&winrt, hwnd, &wake, None).unwrap();
        let mut cache = SnapshotCache::default();
        let cached = |cache: &SnapshotCache| {
            let snap = cache.peek(raw).unwrap();
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: Read-only texture description.
            unsafe { snap.texture._texture.GetDesc(&mut desc) };
            assert_eq!(
                (desc.Width as i32, desc.Height as i32),
                (snap.extended_bounds.width, snap.extended_bounds.height)
            );
            (snap.extended_bounds, snap.is_minimized)
        };

        pump(400);
        let (win_rc, first) = rects_on_screen(hwnd).unwrap();
        eprintln!("buffers {:?}, rect {win_rc:?}, frame {first:?}", cap.state.lock().unwrap().size);
        assert!(cap.has_look(), "a still window has a frame");
        assert!(cap.save_look(&device, &context, &mut cache));
        assert_eq!(cached(&cache), (first, false));
        assert!(!cap.save_look(&device, &context, &mut cache), "nothing changed: no copy");
        assert!(!cap.is_unsaved());
        assert_eq!(cap.look_again(), None);

        // Resized: the look from before stays until it is saved, and the next one is whole.
        place(200, 900, 600);
        pump(400);
        assert!(cap.due().is_some());
        cap.save_look(&device, &context, &mut cache);
        assert_eq!(cached(&cache), (first, false), "as it was before it was resized");
        let new = cap.look_again();
        assert!(new.is_some());
        cap = LiveWindowCapture::start(&winrt, hwnd, &wake, new).unwrap();
        pump(400);
        assert!(cap.save_look(&device, &context, &mut cache), "a still window sends a frame again");
        let second = rects_on_screen(hwnd).unwrap().1;
        assert_eq!(cached(&cache), (second, false));

        place(300, 900, 600);
        pump(200);
        let (win_rc, moved) = rects_on_screen(hwnd).unwrap();
        cap.moved(win_rc, moved);
        cap.save_look(&device, &context, &mut cache);
        assert_eq!(cached(&cache), (moved, false));

        // SAFETY: Our own window.
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWMINNOACTIVE) };
        pump(500);
        cache.clear();
        assert!(cap.save_look(&device, &context, &mut cache));
        assert_eq!(cached(&cache), (moved, true), "as it was before it was minimized");
    }

    /// `cargo test -p platform-windows --lib what_an_animation_covers -- --ignored --nocapture`
    #[test]
    #[ignore = "shows a small window on the second display"]
    fn what_an_animation_covers_the_screen_with_has_the_window_in_it() {
        use crate::dcomp::DCompContext;
        use windows::Win32::Graphics::Dwm::{DWMWA_EXCLUDED_FROM_PEEK, DwmSetWindowAttribute};
        use windows::Win32::Graphics::Gdi::{COLOR_3DFACE, GetSysColor};
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, WS_EX_TOPMOST,
        };
        let primary = crate::dpi::primary_monitor_metrics().screen_rect;
        let Some(display) = display_rects().into_iter().find(|rect| *rect != primary) else {
            return;
        };
        let pump = |ms: u64| {
            let end = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < end {
                let mut msg = MSG::default();
                // SAFETY: Standard message pump of this test's thread.
                while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&msg) };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let _ro = crate::dwm_capture::RoGuard::new().unwrap();
        let _queue = crate::dwm_capture::DispatcherGuard::new().unwrap();
        let (device, context) = DCompContext::create_hardware(None).unwrap();
        let dxgi: IDXGIDevice = device.cast().unwrap();
        let winrt = create_winrt_d3d_device(&dxgi).unwrap();
        let wake = Arc::new(WakeEvent::new().unwrap());
        let mut backdrop = BackdropCapturer::try_new(&device, &dxgi, Arc::clone(&wake)).unwrap();
        // SAFETY: Plain read. The colour a bare `STATIC` window is filled with, as BGRA.
        let face = unsafe { GetSysColor(COLOR_3DFACE) }.swap_bytes() >> 8 | 0xFF00_0000;
        for left_out_of_peek in [false, true, false] {
            // SAFETY: A window of a system class, shown without taking the focus.
            let window = OwnedHostHwnd(unsafe {
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                    w!("STATIC"),
                    w!(""),
                    WS_POPUP,
                    display.x + 200,
                    display.y + 150,
                    160,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                let value = windows::core::BOOL::from(left_out_of_peek);
                DwmSetWindowAttribute(hwnd, DWMWA_EXCLUDED_FROM_PEEK, (&raw const value).cast(), 4).unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                hwnd
            });
            pump(600);
            let session = backdrop.start_capture(&winrt, display, &[], &wake).unwrap();
            let end = Instant::now() + Duration::from_secs(2);
            let frame = loop {
                pump(20);
                if let Some(frame) = session.take_settled_frame(Duration::from_millis(70)) {
                    break frame;
                }
                assert!(Instant::now() < end, "no frame came");
            };
            let access: IDirect3DDxgiInterfaceAccess = frame.Surface().unwrap().cast().unwrap();
            // SAFETY: The frame is copied to a texture of this test's own and read.
            let (pixel, covered, size) = unsafe {
                let desktop: ID3D11Texture2D = access.GetInterface().unwrap();
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                desktop.GetDesc(&raw mut desc);
                desc.Usage = D3D11_USAGE_STAGING;
                desc.BindFlags = 0;
                desc.MiscFlags = 0;
                desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                let mut copy = None;
                device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
                let copy = copy.unwrap();
                context.CopyResource(&copy, &desktop);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
                let at = |x: u32, y: u32| {
                    mapped.pData.cast::<u8>().add((y * mapped.RowPitch + x * 4) as usize).cast::<u32>().read_unaligned()
                };
                let covered = (0..desc.Height).step_by(20).flat_map(|y| (0..desc.Width).step_by(20).map(move |x| (x, y)))
                    .filter(|&(x, y)| at(x, y) >> 24 != 0).count();
                let pixel = at(280, 200);
                context.Unmap(&copy, 0);
                (pixel, covered, (desc.Width, desc.Height))
            };
            eprintln!("desktop: left out of peek: {left_out_of_peek}, middle of the window: {pixel:08x}, {covered} covered of {size:?}");
            // What Mako takes its own menus out of the glass with.
            assert_eq!(pixel == face, !left_out_of_peek, "{pixel:08x}, with another window behind maybe");
            drop((session, window));
            // SAFETY: Plain read of the capturer's own window.
            assert!(!unsafe { IsWindowVisible(backdrop.host_hwnd.0) }.as_bool(), "nothing is left to compose");
        }
    }
}

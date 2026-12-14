use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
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
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_CPU_ACCESS_READ,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_RESOURCE_MISC_GENERATE_MIPS,
    D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE,
    D3D11_USAGE_STAGING, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDesktopDevice, IDCompositionDevice, IDCompositionDevice2, IDCompositionVisual,
    IDCompositionVisual2,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute, DwmUnregisterThumbnail,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    MonitorFromRect, MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject,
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
    IsIconic, IsWindowVisible, IsZoomed, RegisterClassW, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
    WS_POPUP, WS_THICKFRAME,
};
use windows::core::{GUID, HRESULT, HSTRING, IInspectable, Interface, PCWSTR, w};

use crate::dock_capture::{CaptureSource, CropLock, DockCapture};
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
/// Background non-minimized snapshots expire after 120 seconds (active foreground and minimized
/// windows are never expired by TTL so minimize/maximize/close always have a crisp texture).
const NON_MINIMIZED_TTL: Duration = Duration::from_secs(120);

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

/// Active one-shot WGC capture session running asynchronously until 1 frame arrives.
///
/// SAFETY INVARIANT (B4): `FrameArrived` runs on the WinRT threadpool and ONLY sets
/// `ready: AtomicBool` + signals `WakeEvent`. All D3D11/FramePool calls happen exclusively
/// on the `mako-win-anim` STA thread.
pub(crate) struct PendingWgcSession {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    ready: Arc<AtomicBool>,
    pub(crate) started_at: Instant,
    /// The newest frame seen while waiting for a capture to settle.
    held: std::cell::RefCell<Option<Direct3D11CaptureFrame>>,
}

impl PendingWgcSession {
    pub(crate) fn start_for_window(
        winrt_device: &IDirect3DDevice,
        hwnd: HWND,
        wake: &Arc<WakeEvent>,
    ) -> windows::core::Result<Self> {
        let item = create_capture_item_for_window(hwnd)?;
        Self::start_for_item(winrt_device, &item, 1, wake)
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

    /// Follows the window, its newest frame there to take (`keep_newest`, `take_newest`).
    pub(crate) fn follow_window(
        winrt_device: &IDirect3DDevice,
        hwnd: HWND,
        wake: &Arc<WakeEvent>,
    ) -> windows::core::Result<Self> {
        Self::start_for_item(winrt_device, &create_capture_item_for_window(hwnd)?, 2, wake)
    }

    /// As `follow_window`, for all that the display `hwnd` is on shows.
    pub(crate) fn follow_display_of(
        winrt_device: &IDirect3DDevice,
        hwnd: HWND,
        wake: &Arc<WakeEvent>,
    ) -> windows::core::Result<Self> {
        // SAFETY: Read-only display lookup.
        let display = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let item = create_capture_item(CREATE_FOR_MONITOR, display.0)?;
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

    /// Holds the newest frame and lets the ones before it go: their buffers are needed for the
    /// next to arrive.
    pub(crate) fn keep_newest(&self) {
        let mut held = self.held.borrow_mut();
        while let Some(frame) = self.try_take_frame() {
            if let Some(old) = held.replace(frame) {
                let _ = old.Close();
            }
        }
    }

    /// The newest frame so far, if one came.
    pub(crate) fn take_newest(&self) -> Option<Direct3D11CaptureFrame> {
        self.take_settled_frame(Duration::ZERO)
    }
}

impl Drop for PendingWgcSession {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        if let Some(frame) = self.held.get_mut().take() {
            let _ = frame.Close();
        }
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// What a live capture last saw of its window, and where the window was then (its rect and its
/// visible frame): once it is minimizing or closing it no longer has them.
struct LiveLook<F> {
    frame: F,
    win_rc: ScreenRect,
    ext_rc: ScreenRect,
    /// Already in the snapshot cache.
    saved: bool,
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
        {
            look.win_rc = win_rc;
            look.ext_rc = ext_rc;
        }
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
        let _ = session.SetMinUpdateInterval(TimeSpan {
            duration: (LIVE_FRAME_INTERVAL.as_nanos() / 100) as i64,
        });

        let raw = hwnd.0 as isize;
        let state = Arc::new(std::sync::Mutex::new(LiveState::new(size)));
        let (state_cb, wake_cb) = (Arc::clone(&state), Arc::clone(wake));
        let token = pool.FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, _>::new(
            move |pool, _| {
                let Some(pool) = pool.as_ref() else {
                    return Ok(());
                };
                // Keep only the newest frame; the one it replaces goes back to the pool.
                let mut newest = None;
                while let Ok(frame) = pool.TryGetNextFrame() {
                    newest = Some(frame);
                }
                if let Some(frame) = newest {
                    let content = frame.ContentSize()?;
                    let rects = rects_on_screen(HWND(raw as *mut c_void));
                    // Never call into WinRT while holding the lock: the worker takes it too, and
                    // the pool's own lock is held around this callback.
                    let (spare, wake) = state_cb.lock().map_or((None, false), |mut state| {
                        state.offer(frame, content, rects, Instant::now())
                    });
                    if let Some(spare) = spare {
                        let _ = spare.Close();
                    }
                    if wake {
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
        let Some(mut look) = self.state.lock().ok().and_then(|mut state| state.look.take()) else {
            return false;
        };
        let mut changed = false;
        if !(look.saved && cache.confirm(self.hwnd, look.ext_rc))
            && let Ok(texture) =
                copy_window_frame_to_gpu(device, context, &look.frame, look.win_rc, look.ext_rc)
        {
            let now = Instant::now();
            cache.insert(
                self.hwnd,
                CachedSnapshot {
                    texture,
                    extended_bounds: look.ext_rc,
                    // SAFETY: Read-only window state query.
                    is_minimized: unsafe { IsIconic(HWND(self.hwnd as *mut c_void)) }.as_bool(),
                    captured_at: now,
                    last_used_at: now,
                },
            );
            look.saved = true;
            changed = true;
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
        let _ = self.pool.RemoveFrameArrived(self.token);
        self.let_go();
        let _ = self.session.Close();
        let _ = self.pool.Close();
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

/// Its methods that make an item, by vtable slot (`IUnknown` has slots 0..=2): of an `HWND` and
/// of an `HMONITOR`.
const CREATE_FOR_WINDOW: usize = 3;
const CREATE_FOR_MONITOR: usize = 4;

type CreateForHandleFn = unsafe extern "system" fn(
    this: *mut c_void,
    handle: *mut c_void,
    riid: *const GUID,
    result: *mut *mut c_void,
) -> HRESULT;

/// Keeps the system's capture ready while it lives. Windows sets it up for the first window or
/// display a process asks to capture and takes it down with the last, about 35 ms each time (2 ms
/// while it is up). Nothing is captured through it, so holding it costs nothing; it holds even
/// after its display goes.
pub(crate) struct CaptureReady {
    _item: GraphicsCaptureItem,
}

impl CaptureReady {
    pub(crate) fn hold() -> windows::core::Result<Self> {
        // SAFETY: The primary display, which is always there.
        let primary = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        create_capture_item(CREATE_FOR_MONITOR, primary.0).map(|item| Self { _item: item })
    }
}

fn create_capture_item_for_window(hwnd: HWND) -> windows::core::Result<GraphicsCaptureItem> {
    create_capture_item(CREATE_FOR_WINDOW, hwnd.0)
}

/// Calls the `IGraphicsCaptureItemInterop` method in vtable slot `create` for `handle`.
fn create_capture_item(
    create: usize,
    handle: *mut c_void,
) -> windows::core::Result<GraphicsCaptureItem> {
    let class_id = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureItem");
    // SAFETY: Standard WinRT activation factory query for `GraphicsCaptureItem`.
    let factory: IInspectable = unsafe { RoGetActivationFactory(&class_id)? };
    let mut interop_raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: Queries documented `IGraphicsCaptureItemInterop` (`IUnknown`-derived) interface.
    unsafe { factory.query(&IID_IGRAPHICS_CAPTURE_ITEM_INTEROP, &mut interop_raw) }.ok()?;
    if interop_raw.is_null() {
        return Err(E_FAIL.into());
    }
    // SAFETY: Both creators have this signature (`create` is one of their slots), each with its own
    // kind of handle, pointer-sized either way.
    let (hr, item_raw) = unsafe {
        let vtbl = *(interop_raw as *const *const *const c_void);
        let create_fn: CreateForHandleFn = std::mem::transmute(*vtbl.add(create));
        let mut out: *mut c_void = std::ptr::null_mut();
        let hr = create_fn(interop_raw, handle, &GraphicsCaptureItem::IID, &mut out);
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

/// Computes exact GPU crop box inside the WGC texture to strip any invisible Win11 shadow border
/// (`GetWindowRect` vs `DWMWA_EXTENDED_FRAME_BOUNDS`) and any `tex_desc > ContentSize` padding.
pub(crate) fn compute_window_crop_box(
    tex_w: u32,
    tex_h: u32,
    content_w: u32,
    content_h: u32,
    win_rc: ScreenRect,
    ext_rc: ScreenRect,
) -> Option<D3D11_BOX> {
    let cw = content_w.min(tex_w);
    let ch = content_h.min(tex_h);
    if cw == 0 || ch == 0 {
        return None;
    }

    let (crop_l, crop_t, crop_r, crop_b) =
        if win_rc.width > 0 && ext_rc.width > 0 && cw >= (win_rc.width as u32).saturating_sub(2) {
            let l = (ext_rc.x - win_rc.x).max(0) as u32;
            let t = (ext_rc.y - win_rc.y).max(0) as u32;
            let r = l.saturating_add(ext_rc.width as u32).min(cw);
            let b = t.saturating_add(ext_rc.height as u32).min(ch);
            if r > l && b > t {
                (l, t, r, b)
            } else {
                (0, 0, cw, ch)
            }
        } else {
            (0, 0, cw, ch)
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

/// Copies the visible extended-frame sub-rectangle of a WGC frame into an owned GPU texture.
/// Side of the square read back from the middle of a window frame by [`frame_coverage`].
const COVERAGE_PATCH: u32 = 48;

/// How much of the middle of a captured window frame has anything drawn (alpha above zero),
/// from 0 to 1. A window's first capture right after it shows can come before DWM has its
/// content: then it is fully transparent. Reads back a small patch (blocks on the GPU copy).
pub(crate) fn frame_coverage(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    tex: &GpuTexture,
) -> Option<f32> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: Read-only D3D11 texture descriptor query.
    unsafe { tex._texture.GetDesc(&mut desc) };
    let w = COVERAGE_PATCH.min(desc.Width);
    let h = COVERAGE_PATCH.min(desc.Height);
    if w == 0 || h == 0 {
        return None;
    }
    let (left, top) = ((desc.Width - w) / 2, (desc.Height - h) / 2);
    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let patch = D3D11_BOX {
        left,
        top,
        front: 0,
        right: left + w,
        bottom: top + h,
        back: 1,
    };
    // SAFETY: Copies mip 0's middle into a CPU-readable texture, maps it, reads it, unmaps it.
    unsafe {
        let mut staging = None;
        device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).ok()?;
        let staging = staging?;
        context.CopySubresourceRegion(&staging, 0, 0, 0, 0, &tex._texture, 0, Some(&patch));
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
        let mut drawn = 0usize;
        for row in 0..h as usize {
            let line = std::slice::from_raw_parts(
                mapped.pData.cast::<u8>().add(row * mapped.RowPitch as usize),
                w as usize * 4,
            );
            drawn += line.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
        }
        context.Unmap(&staging, 0);
        Some(drawn as f32 / (w * h) as f32)
    }
}

pub(crate) fn copy_window_frame_to_gpu(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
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

/// Copies what the screen shows in `rect` right now (as DWM composed it; windows excluded from
/// capture, like the overlay, are left out) into an opaque texture. Blocks for 15 to 25 ms, as
/// GDI waits for DWM to compose the screen, and holds back other threads' window calls (and the
/// start of a capture) meanwhile: start what else is to be waited for first, on this thread.
pub(crate) fn screen_crop_to_gpu(device: &ID3D11Device, rect: ScreenRect) -> Option<GpuTexture> {
    if rect.width <= 0 || rect.height <= 0 {
        return None;
    }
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

/// The part of a display's frame (`PendingWgcSession::follow_display_of`) over `rect`, as
/// `screen_crop_to_gpu` copies it, without leaving the GPU. `None` unless `rect` lies whole on
/// the display, which is at `display` on screen.
pub(crate) fn display_crop_to_gpu(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    frame: &Direct3D11CaptureFrame,
    display: ScreenRect,
    rect: ScreenRect,
) -> Option<GpuTexture> {
    let content = frame.ContentSize().ok()?;
    if rect.is_empty()
        || intersection(rect, display) != rect
        || (content.Width, content.Height) != (display.width, display.height)
    {
        return None;
    }
    let access: IDirect3DDxgiInterfaceAccess = frame.Surface().ok()?.cast().ok()?;
    // SAFETY: The frame's texture, alive as long as `frame`.
    let source: ID3D11Texture2D = unsafe { access.GetInterface() }.ok()?;
    let (w, h) = (rect.width as u32, rect.height as u32);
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
    let (left, top) = ((rect.x - display.x) as u32, (rect.y - display.y) as u32);
    let part = D3D11_BOX {
        left,
        top,
        front: 0,
        right: left + w,
        bottom: top + h,
        back: 1,
    };
    let (mut tex, mut srv) = (None, None);
    // SAFETY: Same-format copy of a part that lies inside the frame, into a texture of its size.
    unsafe {
        device.CreateTexture2D(&desc, None, Some(&mut tex)).ok()?;
        let tex = tex?;
        device.CreateShaderResourceView(&tex, None, Some(&mut srv)).ok()?;
        context.CopySubresourceRegion(&tex, 0, 0, 0, 0, &source, 0, Some(&part));
        Some(GpuTexture {
            _texture: tex,
            srv: srv?,
            bytes: (w as usize) * (h as usize) * 4,
        })
    }
}

/// Whether the display at `display` is in HDR, where a capture in 8 bits has other colours than
/// GDI's copy. `true` when Windows does not say.
pub(crate) fn display_is_hdr(dxgi: &IDXGIDevice, display: ScreenRect) -> bool {
    let colours = || {
        // SAFETY: Read-only queries of the adapter's displays.
        unsafe {
            let adapter = dxgi.GetAdapter().ok()?;
            (0..).map_while(|i| adapter.EnumOutputs(i).ok()).find_map(|output| {
                let desc = output.cast::<IDXGIOutput6>().ok()?.GetDesc1().ok()?;
                let at = desc.DesktopCoordinates;
                ((at.left, at.top) == (display.x, display.y)).then_some(desc.ColorSpace)
            })
        }
    };
    colours() != Some(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709)
}

/// Asks for what the Dock's glass sees behind `rect` (its capture, so without the Dock or the
/// overlay): a new crop is cut at once from the capture's last complete frame. `owner` receives
/// the capture's frame message, which it ignores. `take_glass_crop` takes it.
pub(crate) fn ask_glass_crop(
    source: &CaptureSource,
    owner: HWND,
    rect: ScreenRect,
) -> Option<DockCapture> {
    if rect.is_empty() {
        return None;
    }
    let client = source.subscribe(owner)?;
    client.set_suppress_notify(true);
    client.request(rect, (rect.width as u32, rect.height as u32));
    Some(client)
}

/// The crop `client` asked for (`ask_glass_crop`), copied onto `device`, waiting up to `wait`
/// for it. `None` when it does not arrive in time or cannot be shared with `device`.
pub(crate) fn take_glass_crop(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    client: DockCapture,
    wait: Duration,
) -> Option<(GpuTexture, ScreenRect)> {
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

/// Queries physical `DWMWA_EXTENDED_FRAME_BOUNDS` (falling back to `GetWindowRect`).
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
    Some(ScreenRect::new(rect.left, rect.top, w, h))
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
pub(super) fn display_rects() -> Vec<ScreenRect> {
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
    _host_hwnd: OwnedHostHwnd,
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
            _host_hwnd: host_hwnd,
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
        if hr.is_err() {
            return None;
        }

        PendingWgcSession::start_for_visual(winrt_device, &self.direct_visual, wake).ok()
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
        let (win, ext) = rects(50, 600, 400).unwrap();
        state.moved(win, ext);
        assert_eq!(state.look.as_ref().unwrap().ext_rc.x, 50);
        let (win, ext) = rects(80, 900, 700).unwrap();
        state.moved(win, ext);
        assert_eq!(state.look.as_ref().unwrap().ext_rc.x, 50);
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
}

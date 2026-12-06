use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use shell_core::{DockTheme, ScreenRect, WindowId};
use shell_ports::PortError;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, ExtCreateRegion,
    GetDC, HBITMAP, HDC, HGDIOBJ, OffsetRgn, RDH_RECTANGLES, RGNDATA, RGNDATAHEADER, ReleaseDC,
    ScreenToClient, SelectObject, SetWindowRgn, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HTCLIENT,
    HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, KillTimer, LWA_ALPHA, LoadCursorW, MA_ACTIVATE,
    MA_NOACTIVATE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SPI_SETDESKPATTERN,
    SPI_SETDESKWALLPAPER, SPI_SETWORKAREA, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetLayeredWindowAttributes,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WA_INACTIVE, WINDOW_EX_STYLE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CLOSE,
    WM_DESTROY, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT,
    WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_TIMER, WNDCLASSEXW,
    WS_DISABLED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::CaptureSource;
use crate::dock_glass::{GpuDockGlass, GpuDockOverlay};
use crate::glass_menu::{GlassMenuEntry, GlassMenuIcon, show_glass_context_menu_with_capture};
use crate::hotkey::EMERGENCY_HOTKEY_ID;
use crate::icons::WM_APP_ICON_READY;
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::tracker::WM_APP_WINDOWS_READY;

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_ANIM_VSYNC: u32 = 0x8000 + 31;
pub const WM_APP_DOCK_IPC: u32 = 0x8000 + 32;
const HEARTBEAT_TIMER_ID: usize = 2;

/// Thread-safe handle allowing background IPC threads to wake the Dock UI loop.
#[derive(Debug, Clone, Copy)]
pub struct DockWakeHandle(isize);

impl DockWakeHandle {
    pub fn wake(self) {
        if self.0 != 0 {
            let hwnd = HWND(self.0 as *mut std::ffi::c_void);
            // SAFETY: `PostMessageW` is thread-safe and delivers `WM_APP_DOCK_IPC` asynchronously.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_DOCK_IPC, WPARAM(0), LPARAM(0)) };
        }
    }
}

/// High-level events dispatched by the Win32 layered Dock window.
#[derive(Debug, Clone, Copy)]
pub enum DockWindowEvent {
    MouseMove(f32, f32),
    MouseLeave,
    LeftClick(f32, f32),
    RightClick {
        local_x: f32,
        local_y: f32,
        screen_x: i32,
        screen_y: i32,
    },
    ContextMenuSelected(ContextMenuAction),
    AnimationTick,
    LiveFrameReady,
    HeartbeatTick,
    WindowsReady,
    IconsReady,
    IpcWake,
    SystemThemeChanged,
    DisplayOrWallpaperChanged,
    EmergencyExitHotkey,
    CloseRequested,
}

/// Action chosen by the user in the native Win32 Dock right-click context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextMenuAction {
    PinItem,
    UnpinItem,
    CloseWindow,
    ToggleTheme,
    OpenSettings,
    ToggleReplaceTaskbar,
    ToggleAutostart,
    ExitShell,
}

/// Current state passed to `show_context_menu` for checkmarks and item actions.
#[derive(Debug, Clone, Copy, Default)]
pub struct ContextMenuState {
    pub item_state: Option<(bool, bool)>,
    pub replace_taskbar: bool,
    pub autostart_enabled: bool,
}

struct PendingContextMenu {
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: DockTheme,
    dpi_scale: f32,
    state: ContextMenuState,
    dcomp_ctx: Option<Rc<DCompContext>>,
    capture_source: Option<CaptureSource>,
}

/// Callback interface implemented by `shell-bin` to drive the Win32 Dock window safely.
pub trait DockWindowHandler {
    fn hit_test_interactive(&self, local_x: f32, local_y: f32) -> bool;
    /// Returns the app-icon identity under a point, if any. A left press and release over the
    /// same identity constitutes a click; only then may the invisible input window activate and
    /// grant this process the documented foreground right.
    fn foreground_target(&self, _local_x: f32, _local_y: f32) -> Option<u64> {
        None
    }
    /// App window that owned focus before this click, from the tracker snapshot. Used as the
    /// safe focus-return target even when the activation is cancelled before button release.
    fn last_foreground_window(&self) -> Option<WindowId> {
        None
    }
    fn on_event(&mut self, window: &mut LayeredDockWindow, event: DockWindowEvent);
}

/// Reusable 32-bit top-down DIBSection backing `UpdateLayeredWindow` (zero per-frame allocs).
struct LayeredDib {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    width: u32,
    height: u32,
}

impl LayeredDib {
    fn new(width: u32, height: u32) -> Result<Self, PortError> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: Creates a memory DC compatible with the screen.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return Err(PortError::OsError {
                op: "CreateCompatibleDC",
                message: "returned null HDC".to_string(),
            });
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // Top-down scanlines.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: Allocates a 32-bit BGRA DIB section owned until `DeleteObject` in `Drop`.
        let bitmap =
            unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) }
                .map_err(|e| {
                    // SAFETY: Clean up `mem_dc` before returning error.
                    let _ = unsafe { DeleteDC(mem_dc) };
                    PortError::OsError {
                        op: "CreateDIBSection",
                        message: e.to_string(),
                    }
                })?;

        if raw_bits.is_null() {
            // SAFETY: Clean up created handles on unexpected null bits pointer.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
            }
            return Err(PortError::OsError {
                op: "CreateDIBSection",
                message: "returned null pixel pointer".to_string(),
            });
        }

        // SAFETY: Selects our newly allocated DIB into `mem_dc`; restored in `Drop`.
        let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };

        Ok(Self {
            mem_dc,
            bitmap,
            old_obj,
            bits: raw_bits.cast::<u32>(),
            width: w,
            height: h,
        })
    }

    fn copy_pixels(&mut self, src: &[u32]) {
        let len = (self.width as usize) * (self.height as usize);
        debug_assert!(src.len() >= len);
        // SAFETY: `self.bits` points to `self.width * self.height` valid `u32` pixels in the DIB.
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        dst.copy_from_slice(&src[..len]);
    }
}

impl Drop for LayeredDib {
    fn drop(&mut self) {
        // SAFETY: Restores previous GDI object and destroys our DIB + memory DC.
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                }
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
        }
    }
}

struct VsyncPacerState {
    /// `(animating, stop)` guarded by condvar for 0.00% idle CPU when springs are settled.
    state: Mutex<(bool, bool)>,
    cv: Condvar,
    pending: AtomicBool,
}

/// Hardware DWM VSync pacer (`DwmFlush`) delivering exact monitor refresh rate (60/120/144/240 Hz)
/// for hover/magnification/scroll springs instead of Win32 `SetTimer` (which Windows clamps to 10 ms!).
pub(crate) struct DwmVsyncPacer {
    shared: Arc<VsyncPacerState>,
    worker: Option<JoinHandle<()>>,
}

impl DwmVsyncPacer {
    pub(crate) fn new(hwnd: HWND, msg: u32) -> Self {
        let shared = Arc::new(VsyncPacerState {
            state: Mutex::new((false, false)),
            cv: Condvar::new(),
            pending: AtomicBool::new(false),
        });
        let bg = Arc::clone(&shared);
        let hwnd_raw = hwnd.0 as isize;
        let worker = std::thread::Builder::new()
            .name("mako-dwm-vsync".to_string())
            .stack_size(256 * 1024)
            .spawn(move || {
                // SAFETY: Slightly elevate VSync wakeup priority; thread is parked at 0% CPU when idle.
                unsafe {
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                }
                loop {
                    {
                        let Ok(mut guard) = bg.state.lock() else {
                            break;
                        };
                        while !guard.0 && !guard.1 {
                            guard = match bg.cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.1 {
                            break;
                        }
                    }

                    // SAFETY: Blocks until the exact next DWM hardware VSync (120.00 Hz on 120 Hz display!).
                    if unsafe { DwmFlush() }.is_err() {
                        std::thread::sleep(std::time::Duration::from_millis(8));
                    }

                    let still_active = bg.state.lock().is_ok_and(|g| g.0 && !g.1);
                    if !still_active {
                        continue;
                    }

                    if bg
                        .pending
                        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        let h = HWND(hwnd_raw as *mut c_void);
                        // SAFETY: Posts coalesced VSync animation tick to our own window.
                        if unsafe { PostMessageW(Some(h), msg, WPARAM(0), LPARAM(0)) }.is_err() {
                            bg.pending.store(false, Ordering::Release);
                        }
                    }
                }
            })
            .ok();
        Self { shared, worker }
    }

    pub(crate) fn set_active(&self, active: bool) {
        if let Ok(mut g) = self.shared.state.lock()
            && g.0 != active
        {
            g.0 = active;
            if active {
                self.shared.pending.store(false, Ordering::Release);
                self.shared.cv.notify_one();
            }
        }
    }

    pub(crate) fn clear_pending(&self) {
        self.shared.pending.store(false, Ordering::Release);
    }
}

impl Drop for DwmVsyncPacer {
    fn drop(&mut self) {
        if let Ok(mut g) = self.shared.state.lock() {
            g.0 = false;
            g.1 = true;
            self.shared.cv.notify_one();
        }
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

const REGION_HEADER_WORDS: usize = size_of::<RGNDATAHEADER>() / size_of::<i32>();

/// The native input region tracks the rendered pill and icon silhouettes.
struct DockHitRegion {
    pending: Vec<i32>,
    installed: Vec<i32>,
    offset: (i32, i32),
}

impl DockHitRegion {
    fn new(height: i32) -> Self {
        let capacity = REGION_HEADER_WORDS + 64 * height.max(1) as usize;
        Self {
            pending: Vec::with_capacity(capacity),
            installed: Vec::with_capacity(capacity),
            offset: (0, 0),
        }
    }

    fn prepare(&mut self, canvas: ScreenRect, glass_mask: &[u32], foreground: &[u32]) {
        self.pending.clear();
        let (w, h) = (canvas.width.max(0) as usize, canvas.height.max(0) as usize);
        let Some(total) = w.checked_mul(h).filter(|&n| n > 0 && n <= foreground.len()) else {
            return;
        };
        let Some(mask) = glass_mask.get(..total) else {
            return;
        };
        self.pending.resize(REGION_HEADER_WORDS, 0);
        let (mut left, mut top, mut right, mut bottom) = (canvas.width, canvas.height, 0, 0);
        for (y, (glass, overlay)) in mask
            .chunks_exact(w)
            .zip(foreground[..total].chunks_exact(w))
            .enumerate()
        {
            // Outside the mask, only substantial icon coverage accepts clicks. Shadows pass through.
            let inside = |x: usize| glass[x] >> 24 >= 128 || overlay[x] >> 24 >= 192;
            let mut x = 0;
            while x < w {
                if !inside(x) {
                    x += 1;
                    continue;
                }
                let start = x as i32;
                x += 1;
                while x < w && inside(x) {
                    x += 1;
                }
                let (end, row) = (x as i32, y as i32);
                self.pending.extend_from_slice(&[start, row, end, row + 1]);
                left = left.min(start);
                top = top.min(row);
                right = right.max(end);
                bottom = row + 1;
            }
        }
        let rect_words = self.pending.len() - REGION_HEADER_WORDS;
        if rect_words == 0 {
            self.pending.clear();
            return;
        }
        self.pending[..REGION_HEADER_WORDS].copy_from_slice(&[
            size_of::<RGNDATAHEADER>() as i32,
            RDH_RECTANGLES as i32,
            (rect_words / 4) as i32,
            (rect_words * size_of::<i32>()) as i32,
            left,
            top,
            right,
            bottom,
        ]);
    }

    /// Analytically builds the exact exponent-3 squircle pill + extra rects hit region
    /// without scanning any CPU framebuffer pixels (~3 microseconds).
    fn prepare_analytical(
        &mut self,
        canvas: ScreenRect,
        pill: [f32; 4],
        radius: f32,
        extra_rects: &[[f32; 4]],
    ) {
        self.pending.clear();
        let (w, h) = (canvas.width.max(0), canvas.height.max(0));
        if w == 0 || h == 0 {
            return;
        }
        self.pending.resize(REGION_HEADER_WORDS, 0);

        let [px, py, pw, ph] = pill;
        let hx = (pw * 0.5).max(0.0);
        let hy = (ph * 0.5).max(0.0);
        let cx = px + hx;
        let cy = py + hy;
        let r = radius.clamp(0.0, hx.min(hy));
        let r3 = r * r * r;

        let mut spans: Vec<(i32, i32)> = Vec::with_capacity(extra_rects.len() + 2);
        let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);

        for y in 0..h {
            spans.clear();
            let fy = y as f32 + 0.5;
            let dy = (fy - cy).abs();
            if dy <= hy {
                let qy = (dy - (hy - r)).max(0.0);
                let half_span = if qy <= 0.0 {
                    hx
                } else {
                    (hx - r) + (r3 - qy * qy * qy).max(0.0).cbrt()
                };
                let x0 = (cx - half_span).floor().clamp(0.0, w as f32) as i32;
                let x1 = (cx + half_span).ceil().clamp(0.0, w as f32) as i32;
                if x0 < x1 {
                    spans.push((x0, x1));
                }
            }
            for &[rx, ry, rw, rh] in extra_rects {
                if fy >= ry && fy <= ry + rh {
                    let x0 = rx.floor().clamp(0.0, w as f32) as i32;
                    let x1 = (rx + rw).ceil().clamp(0.0, w as f32) as i32;
                    if x0 < x1 {
                        spans.push((x0, x1));
                    }
                }
            }
            if spans.is_empty() {
                continue;
            }
            spans.sort_unstable_by_key(|&(a, _)| a);
            let mut cur = spans[0];
            for &(s0, s1) in &spans[1..] {
                if s0 <= cur.1 {
                    cur.1 = cur.1.max(s1);
                } else {
                    self.pending.extend_from_slice(&[cur.0, y, cur.1, y + 1]);
                    left = left.min(cur.0);
                    top = top.min(y);
                    right = right.max(cur.1);
                    cur = (s0, s1);
                }
            }
            self.pending.extend_from_slice(&[cur.0, y, cur.1, y + 1]);
            left = left.min(cur.0);
            top = top.min(y);
            right = right.max(cur.1);
            bottom = y + 1;
        }

        let rect_words = self.pending.len() - REGION_HEADER_WORDS;
        if rect_words == 0 {
            self.pending.clear();
            return;
        }
        self.pending[..REGION_HEADER_WORDS].copy_from_slice(&[
            size_of::<RGNDATAHEADER>() as i32,
            RDH_RECTANGLES as i32,
            (rect_words / 4) as i32,
            (rect_words * size_of::<i32>()) as i32,
            left,
            top,
            right,
            bottom,
        ]);
    }

    fn install(&mut self, input: HWND, offset: (i32, i32)) -> bool {
        if self.pending == self.installed && self.offset == offset {
            return true;
        }
        // SAFETY: The aligned buffer contains a RGNDATAHEADER followed by sorted RECTs.
        let region = unsafe {
            ExtCreateRegion(
                None,
                size_of_val(self.pending.as_slice()) as u32,
                self.pending.as_ptr().cast::<RGNDATA>(),
            )
        };
        if region.is_invalid() {
            return false;
        }
        // SAFETY: The caller owns the region until a successful SetWindowRgn transfers it.
        if unsafe {
            OffsetRgn(region, offset.0, offset.1).0 == 0
                || SetWindowRgn(input, Some(region), false) == 0
        } {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(region.0));
            }
            return false;
        }
        self.installed.clone_from(&self.pending);
        self.offset = offset;
        true
    }
}

/// Tracks one icon click that temporarily activated the invisible input window. The context is
/// shared with the activation/launch workers so a superseded gesture cannot steal focus back.
#[derive(Clone)]
pub struct ActivationContext {
    pub(crate) latest: Arc<AtomicU64>,
    pub(crate) id: u64,
    pub(crate) input: HWND,
    pub(crate) previous: Option<HWND>,
}

impl ActivationContext {
    /// Restores the pre-click application only while this exact gesture still owns the input    /// window's foreground. If the user moved on, or another worker already handed focus over,
    /// this is a no-op.
    pub(crate) fn restore_if_owned(&self) {
        if self.latest.load(Ordering::Acquire) != self.id {
            return;
        }
        // SAFETY: Read-only foreground query; SetForegroundWindow targets live windows.
        unsafe {
            if GetForegroundWindow() != self.input {
                return;
            }
            if let Some(previous) = self.previous.filter(|hwnd| !hwnd.is_invalid()) {
                let _ = SetForegroundWindow(previous);
                if GetForegroundWindow() != self.input {
                    return;
                }
            }
            // No safe previous (or it could not take focus): hand the choice to Windows by
            // temporarily hiding the invisible input, then restore the hit surface without
            // activating it. This cannot loop and always runs before the context is dropped.
            let _ = ShowWindow(self.input, SW_HIDE);
            let _ = ShowWindow(self.input, SW_SHOWNOACTIVATE);
        }
    }

    /// Waits briefly for a launched/activated app to take the foreground. If focus is still on
    /// the invisible input window when the deadline expires, hands it back to the pre-click app.
    pub(crate) fn handoff_or_restore(&self, timeout: std::time::Duration) {
        let deadline = std::time::Instant::now() + timeout;
        while std::time::Instant::now() < deadline {
            // SAFETY: Read-only foreground query.
            if unsafe { GetForegroundWindow() } != self.input {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        self.restore_if_owned();
    }
}

/// Result of a left-button release over the Dock's input window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClickOutcome {
    /// Dispatch a Dock click to the handler.
    Emit,
    /// Do not dispatch; hand foreground back to the pre-click app.
    Restore,
    /// Not a valid click (for example, pressed on empty Dock space and released on an icon).
    Ignore,
}

fn dock_click_outcome(
    press_target: Option<u64>,
    release_target: Option<u64>,
    synthetic: bool,
) -> ClickOutcome {
    match (press_target, release_target) {
        (Some(press), Some(release)) if press == release => ClickOutcome::Emit,
        // Pressed on an icon but released elsewhere: cancel and return focus.
        (Some(_), _) => ClickOutcome::Restore,
        // A posted click without a press (tests) still acts on the release target.
        (None, Some(_)) if synthetic => ClickOutcome::Emit,
        // Empty press, or a release after capture loss/foreground change.
        _ => ClickOutcome::Ignore,
    }
}

/// The visual window is disabled for input. A separate, invisible HWND accepts hits inside its region.
pub struct LayeredDockWindow {
    hwnd: HWND,
    input_hwnd: HWND,
    hit_region: DockHitRegion,
    dcomp_ctx: Option<Rc<DCompContext>>,
    dcomp_surface: Option<DCompWindowSurface>,
    gpu_glass: Option<Box<GpuDockGlass>>,
    gpu_glass_error: Option<String>,
    last_visual_rect: ScreenRect,
    last_input_rect: ScreenRect,
    dib: Option<LayeredDib>,
    vsync_pacer: DwmVsyncPacer,
    scene_animating: bool,
    saved_thread_priority: Option<i32>,
    tracking_mouse_leave: bool,
    pending_context_menu: Option<PendingContextMenu>,
    menu_theme_update: Option<Rc<RefCell<Option<DockTheme>>>>,
    context_menu_open: bool,
    previous_foreground: HWND,
    activation: Option<ActivationContext>,
    activation_deadline: Option<Instant>,
    activation_latest: Arc<AtomicU64>,
    press_target: Option<u64>,
    mouse_down: bool,
}

impl LayeredDockWindow {
    pub fn create(initial_rect: ScreenRect) -> Result<Self, PortError> {
        // SAFETY: Fetches current module handle (`HINSTANCE`).
        let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| PortError::OsError {
            op: "GetModuleHandleW",
            message: e.to_string(),
        })?;

        // SAFETY: Loads the standard system arrow cursor.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let class_name = w!("MakoShellDockWindow");

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(dock_wnd_proc),
            hInstance: hmodule.into(),
            hCursor: cursor,
            lpszClassName: class_name,
            ..Default::default()
        };

        // SAFETY: Registers window class once (if already registered, `RegisterClassExW` returns 0 which is fine).
        unsafe {
            RegisterClassExW(&wc);
        }

        // Visual surface: never activates (layered, disabled, click-through).
        let visual_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        // Input surface: activatable so a left click on an app icon transfers foreground to
        // this process, which is the documented precondition for SetForegroundWindow on the
        // clicked app. `WM_MOUSEACTIVATE` returns MA_NOACTIVATE for every other click.
        let input_style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
        let create_window = |base: WINDOW_EX_STYLE, style, title, window_style| {
            // SAFETY: Creates an owned top-level window on the Dock UI thread.
            unsafe {
                CreateWindowExW(
                    base | style,
                    class_name,
                    title,
                    window_style,
                    initial_rect.x,
                    initial_rect.y,
                    initial_rect.width.max(1),
                    initial_rect.height.max(1),
                    None,
                    None,
                    Some(hmodule.into()),
                    None,
                )
            }
            .map_err(|e| PortError::OsError {
                op: "CreateWindowExW",
                message: e.to_string(),
            })
        };

        let input_hwnd = create_window(
            input_style,
            WS_EX_NOREDIRECTIONBITMAP,
            w!("Mako Shell Dock Input"),
            WS_POPUP,
        )?;

        let dcomp_ctx = DCompContext::for_dock(initial_rect).map(Rc::new);
        let mut gpu_glass = None;
        let mut gpu_glass_error = None;
        let mut dcomp_surface = None;
        let mut visual = None;
        if let Some(ctx) = &dcomp_ctx {
            let hwnd = match create_window(
                visual_style,
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("Mako Shell Dock"),
                WS_POPUP | WS_DISABLED,
            ) {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    // SAFETY: Clean up `input_hwnd` if visual window creation fails.
                    unsafe {
                        let _ = DestroyWindow(input_hwnd);
                    }
                    return Err(error);
                }
            };
            // SAFETY: Initializes the layered canvas before showing it. Pairing WS_EX_LAYERED
            // and WS_EX_TRANSPARENT lets Windows route clicks through this top-level window.
            match unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) } {
                Ok(()) => match GpuDockGlass::new(ctx, hwnd, input_hwnd, initial_rect) {
                    Ok(glass) => gpu_glass = Some(Box::new(glass)),
                    Err(error) => {
                        gpu_glass_error = Some(error.to_string());
                        dcomp_surface = ctx.create_surface(
                            hwnd,
                            initial_rect.width.max(1) as u32,
                            initial_rect.height.max(1) as u32,
                            false,
                        );
                    }
                },
                Err(error) => gpu_glass_error = Some(error.to_string()),
            }
            if gpu_glass.is_some() || dcomp_surface.is_some() {
                visual = Some(hwnd);
            } else {
                // SAFETY: This window has no presenter attached.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        } else {
            gpu_glass_error = Some("D3D11 is unavailable".to_owned());
        }

        let hwnd = match visual {
            Some(hwnd) => hwnd,
            None => match create_window(
                visual_style,
                WS_EX_LAYERED | WS_EX_TRANSPARENT,
                w!("Mako Shell Dock"),
                WS_POPUP | WS_DISABLED,
            ) {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    // SAFETY: Clean up `input_hwnd` if fallback visual window creation fails.
                    unsafe {
                        let _ = DestroyWindow(input_hwnd);
                    }
                    return Err(error);
                }
            },
        };

        // SAFETY: Both top-level HWNDs are owned by this UI thread.
        unsafe {
            let disable_transitions: i32 = 1;
            for window in [hwnd, input_hwnd] {
                let _ = DwmSetWindowAttribute(
                    window,
                    DWMWA_TRANSITIONS_FORCEDISABLED,
                    (&disable_transitions as *const i32).cast::<c_void>(),
                    size_of::<i32>() as u32,
                );
            }
        }

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            // Low-frequency 100ms watchdog heartbeat timer (detects UI freezes >= 250ms).
            let _ = SetTimer(Some(hwnd), HEARTBEAT_TIMER_ID, 100, None);
        }

        let vsync_pacer = DwmVsyncPacer::new(hwnd, WM_APP_ANIM_VSYNC);

        Ok(Self {
            hwnd,
            input_hwnd,
            hit_region: DockHitRegion::new(initial_rect.height),
            dcomp_ctx,
            dcomp_surface,
            gpu_glass,
            gpu_glass_error,
            last_visual_rect: initial_rect,
            last_input_rect: ScreenRect::new(0, 0, 0, 0),
            dib: None,
            vsync_pacer,
            scene_animating: false,
            saved_thread_priority: None,
            tracking_mouse_leave: false,
            pending_context_menu: None,
            menu_theme_update: None,
            context_menu_open: false,
            previous_foreground: HWND::default(),
            activation: None,
            activation_deadline: None,
            activation_latest: Arc::new(AtomicU64::new(0)),
            press_target: None,
            mouse_down: false,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Invisible activatable HWND that receives clicks over the Dock's hit region.
    pub fn input_hwnd(&self) -> HWND {
        self.input_hwnd
    }

    /// Application that owned the foreground immediately before an icon click activated the
    /// Dock input window. Used for the active-app minimize toggle and to restore focus when a
    /// click resolves to no action.
    pub fn previous_foreground(&self) -> Option<HWND> {
        (!self.previous_foreground.is_invalid()).then_some(self.previous_foreground)
    }

    pub fn previous_foreground_id(&self) -> Option<WindowId> {
        self.previous_foreground().map(|h| WindowId(h.0 as u64))
    }

    pub fn restore_previous_foreground(&self) {
        if let Some(activation) = &self.activation {
            activation.restore_if_owned();
        } else if let Some(previous) = self.previous_foreground() {
            // SAFETY: Best-effort refocus of the app that was active before the click.
            let _ = unsafe { SetForegroundWindow(previous) };
        }
    }

    /// Records the app that was focused immediately before this click. The window-tracker
    /// snapshot still points at it (our own foreground change is filtered out), so this is a
    /// reliable fallback when `WM_MOUSEACTIVATE` observes NULL/our input as the foreground.
    pub fn set_activation_previous_window(&mut self, window: Option<WindowId>) {
        let Some(window) = window else {
            return;
        };
        let hwnd = HWND(window.0 as *mut c_void);
        if hwnd.is_invalid() {
            return;
        }
        self.previous_foreground = hwnd;
        if let Some(activation) = &mut self.activation
            && activation.previous.is_none()
        {
            activation.previous = Some(hwnd);
        }
    }

    pub fn activation_context(&self) -> Option<ActivationContext> {
        self.activation.clone()
    }

    /// Extends the activation watchdog deadline during Dock-initiated Genie Restore animations
    /// so `expire_activation()` does not supersede focus handoff while the funnel plays (B2).
    pub fn extend_activation_deadline(&mut self, duration: std::time::Duration) {
        if self.activation.is_some() {
            self.activation_deadline = Some(Instant::now() + duration);
        }
    }

    /// Raw HWND of the topmost Dock visual surface (used to keep the animation overlay right behind it).
    pub fn dock_hwnd_raw(&self) -> isize {
        self.hwnd.0 as isize
    }

    fn begin_activation(&mut self) {
        let id = self.activation_latest.fetch_add(1, Ordering::AcqRel) + 1;
        // SAFETY: Read-only query; records the app that owned the foreground before the click.
        let foreground = unsafe { GetForegroundWindow() };
        let previous = if foreground == self.input_hwnd || foreground.is_invalid() {
            // Our own input already owns foreground (or the query returned NULL during the
            // activation transition): use the snapshot recorded by the click handler.
            self.activation
                .as_ref()
                .and_then(|activation| activation.previous)
                .or_else(|| self.previous_foreground())
        } else {
            Some(foreground)
        };
        self.previous_foreground = previous.unwrap_or_default();
        self.activation = Some(ActivationContext {
            latest: Arc::clone(&self.activation_latest),
            id,
            input: self.input_hwnd,
            previous,
        });
        self.activation_deadline = Some(Instant::now() + std::time::Duration::from_millis(400));
    }

    fn finish_activation(&mut self) {
        self.activation = None;
        self.activation_deadline = None;
    }

    fn cancel_activation(&mut self) {
        if let Some(activation) = self.activation.take() {
            activation.restore_if_owned();
        }
        self.activation_deadline = None;
        // Invalidate in-flight workers so a slow activation cannot take focus afterwards.
        self.activation_latest.fetch_add(1, Ordering::AcqRel);
    }

    /// One-shot watchdog: the Dock input window may never keep the keyboard while a worker is
    /// blocked in ShowWindow/ShellExecute. Runs from the UI heartbeat, independent of workers.
    fn expire_activation(&mut self) {
        let Some(deadline) = self.activation_deadline else {
            return;
        };
        if Instant::now() < deadline {
            return;
        }
        if let Some(activation) = &self.activation
            && unsafe { GetForegroundWindow() } == activation.input
        {
            activation.restore_if_owned();
        }
        self.activation_latest.fetch_add(1, Ordering::AcqRel);
        self.activation = None;
        self.activation_deadline = None;
        // A press that outlived the deadline is cancelled; its release must not launch.
        self.press_target = None;
    }

    pub fn ipc_wake_handle(&self) -> DockWakeHandle {
        DockWakeHandle(self.hwnd.0 as isize)
    }

    /// Returns `true` when the Dock is presenting via native GPU DirectComposition Flip-Model.
    pub fn is_dcomp_active(&self) -> bool {
        self.dcomp_surface.is_some() || self.gpu_glass.is_some()
    }

    pub fn has_gpu_glass(&self) -> bool {
        self.gpu_glass.is_some()
    }

    pub fn gpu_glass_error(&self) -> Option<&str> {
        self.gpu_glass_error.as_deref()
    }

    pub fn capture_source(&self) -> Option<CaptureSource> {
        self.gpu_glass
            .as_deref()
            .and_then(GpuDockGlass::capture_source)
    }

    pub fn present_gpu_scene(
        &mut self,
        rect: ScreenRect,
        pill: [f32; 4],
        radius: f32,
        theme: &DockTheme,
        overlay: &GpuDockOverlay<'_>,
    ) -> Result<(), PortError> {
        self.position_visual(rect);
        let glass = self
            .gpu_glass
            .as_mut()
            .ok_or(PortError::Unsupported("D3D11 Dock glass"))?;
        let result = glass
            .present_scene(rect, pill, radius, theme, overlay)
            .map_err(|error| PortError::OsError {
                op: "D3D11 Dock scene",
                message: error.to_string(),
            });
        self.refresh_pacer();
        result
    }

    pub fn present_gpu_backdrop(&mut self) -> Result<(), PortError> {
        let result = self
            .gpu_glass
            .as_mut()
            .map_or(Ok(()), |glass| glass.present_backdrop());
        self.refresh_pacer();
        result.map_err(|error| PortError::OsError {
            op: "D3D11 Dock backdrop",
            message: error.to_string(),
        })
    }

    /// Refreshes the DWM shared backdrop visual after window/tab/Z-order switches so newly
    /// foregrounded or MPO-flipped apps stay live behind the Dock with 0% idle cost.
    pub fn refresh_live_capture(&self) {
        if let Some(glass) = &self.gpu_glass {
            glass.refresh_capture();
        }
    }

    /// Triggers an asynchronous refresh of the monitor's GPU wallpaper texture for the
    /// `DwmVisual` capture backend (no-op for DXGI Duplication).
    pub fn refresh_wallpaper(&self) {
        if let Some(glass) = &self.gpu_glass {
            glass.refresh_wallpaper();
        }
    }

    fn position_visual(&mut self, rect: ScreenRect) {
        if rect != self.last_visual_rect {
            self.last_visual_rect = rect;
            // SAFETY: Updates visual canvas geometry without stealing focus.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    rect.x,
                    rect.y,
                    rect.width.max(1),
                    rect.height.max(1),
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
    }

    /// Analytically installs the interactive hit region over the Dock canvas without scanning
    /// CPU pixels and without calling `SetWindowPos` unless the canvas rect itself changed.
    pub fn set_interactive_shapes(
        &mut self,
        pill: [f32; 4],
        radius: f32,
        extra_rects: &[[f32; 4]],
    ) {
        let canvas = self.last_visual_rect;
        if canvas.is_empty() {
            return;
        }
        self.hit_region
            .prepare_analytical(canvas, pill, radius, extra_rects);
        if !self.hit_region.pending.is_empty()
            && self.hit_region.install(self.input_hwnd, (0, 0))
            && (canvas == self.last_input_rect
                || unsafe {
                    SetWindowPos(
                        self.input_hwnd,
                        None,
                        canvas.x,
                        canvas.y,
                        canvas.width.max(1),
                        canvas.height.max(1),
                        SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                    )
                }
                .is_ok())
        {
            self.last_input_rect = canvas;
            return;
        }
        if !self.last_input_rect.is_empty() {
            // SAFETY: Hide the input HWND if no valid hit region can be installed.
            unsafe {
                let _ = ShowWindow(self.input_hwnd, SW_HIDE);
            }
            self.last_input_rect = ScreenRect::default();
        }
    }

    /// Positions the input HWND and installs the shape of the last rendered frame.
    pub fn set_interactive_rect(&mut self, rect: ScreenRect) {
        let canvas = self.last_visual_rect;
        if !rect.is_empty()
            && let Some(&[left, top, right, bottom]) = self.hit_region.pending.get(4..8)
        {
            let x = rect.x.min(canvas.x + left);
            let y = rect.y.min(canvas.y + top);
            let bounds = ScreenRect::new(
                x,
                y,
                rect.right().max(canvas.x + right) - x,
                rect.bottom().max(canvas.y + bottom) - y,
            );
            let offset = (canvas.x - x, canvas.y - y);
            if self.hit_region.install(self.input_hwnd, offset)
                && (bounds == self.last_input_rect
                    || unsafe {
                        SetWindowPos(
                            self.input_hwnd,
                            None,
                            x,
                            y,
                            bounds.width,
                            bounds.height,
                            SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
                        )
                    }
                    .is_ok())
            {
                self.last_input_rect = bounds;
                return;
            }
        }
        // SAFETY: Hide the input HWND if no correct region can be installed.
        if !self.last_input_rect.is_empty() {
            unsafe {
                let _ = ShowWindow(self.input_hwnd, SW_HIDE);
            }
            self.last_input_rect = ScreenRect::default();
        }
    }

    /// Commits a premultiplied `0xAARRGGBB` pixel buffer to DWM via native GPU DirectComposition
    /// Flip-Model (or falls back to `UpdateLayeredWindow` if DComp is unavailable).
    pub fn present_flat_scene(
        &mut self,
        rect: ScreenRect,
        mask: &[u32],
        premul_bgra: &[u32],
    ) -> Result<(), PortError> {
        let w = rect.width.max(1) as u32;
        let h = rect.height.max(1) as u32;

        if self.dcomp_surface.is_some() {
            self.position_visual(rect);
        }
        if let Some(ref mut surface) = self.dcomp_surface {
            if surface.present_premul_bgra(premul_bgra, w, h, 0) {
                self.hit_region.prepare(rect, mask, premul_bgra);
                return Ok(());
            }
            return Err(PortError::OsError {
                op: "DCompPresent",
                message: "DirectComposition swapchain present failed".to_string(),
            });
        }

        let first_present = self.dib.is_none();
        let needs_alloc = self
            .dib
            .as_ref()
            .is_none_or(|d| d.width != w || d.height != h);
        if needs_alloc {
            self.dib = Some(LayeredDib::new(w, h)?);
        }

        let dib = self.dib.as_mut().expect("DIB allocated above");
        dib.copy_pixels(premul_bgra);

        let pt_dst = POINT {
            x: rect.x,
            y: rect.y,
        };
        let size = SIZE {
            cx: w as i32,
            cy: h as i32,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };

        // SAFETY: Acquires screen DC for `UpdateLayeredWindow`, always released immediately after.
        let screen_dc = unsafe { GetDC(None) };
        let res = unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                if screen_dc.is_invalid() {
                    None
                } else {
                    Some(screen_dc)
                },
                Some(&pt_dst),
                Some(&size),
                Some(dib.mem_dc),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
        if !screen_dc.is_invalid() {
            // SAFETY: Matches `GetDC(None)` above.
            unsafe {
                let _ = ReleaseDC(None, screen_dc);
            }
        }

        res.map_err(|e| PortError::OsError {
            op: "UpdateLayeredWindow",
            message: e.to_string(),
        })?;
        self.last_visual_rect = rect;
        self.hit_region.prepare(rect, mask, premul_bgra);

        if first_present {
            // SAFETY: Ensures DWM composites the layered Dock window on top without stealing focus.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        Ok(())
    }

    /// Wakes/parks the `DwmFlush()` hardware VSync pacer so springs run at exact monitor Hz (120/144 Hz)
    /// while animating and sleep at 0.00% CPU when settled.
    pub fn set_animating(&mut self, animating: bool) {
        self.scene_animating = animating;
        if let Some(glass) = &self.gpu_glass {
            glass.set_suppress_live_notify(animating);
        }
        self.refresh_pacer();
    }

    fn refresh_pacer(&mut self) {
        let animating = self.scene_animating
            || self
                .gpu_glass
                .as_ref()
                .is_some_and(|glass| glass.needs_animation());
        self.vsync_pacer.set_active(animating);

        // Centralize UI thread priority boost so Dock animations and context menus never fight
        // over `SetThreadPriority` or leave the Dock elevated at idle.
        let want_boost = self.context_menu_open || animating;
        if want_boost && self.saved_thread_priority.is_none() {
            // SAFETY: Queries and boosts this UI thread's priority temporarily while animating.
            unsafe {
                let prev = GetThreadPriority(GetCurrentThread());
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
                self.saved_thread_priority = Some(prev);
            }
        } else if !want_boost && let Some(prev) = self.saved_thread_priority.take() {
            // SAFETY: Restores the previous thread priority saved above.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(prev));
            }
        }
    }

    fn move_glass_pointer(&mut self, x: f32, y: f32, pressed: bool) {
        if let Some(glass) = &mut self.gpu_glass {
            glass.point_at(x, y, pressed);
            self.refresh_pacer();
        }
    }

    fn release_glass_pointer(&mut self) {
        if let Some(glass) = &mut self.gpu_glass {
            glass.release_pointer();
            self.refresh_pacer();
        }
    }

    /// Requests a clean exit of the Win32 message loop.
    pub fn request_quit(&self) {
        // SAFETY: Posts `WM_QUIT` to the current thread's message queue.
        unsafe {
            PostQuitMessage(0);
        }
    }

    /// Displays a 120 Hz liquid-animated Tidal Glass context menu floating cleanly above
    /// `(anchor_x, anchor_top_y)` without ever overlapping the Dock or its icons.
    pub fn queue_context_menu(
        &mut self,
        anchor_x: i32,
        anchor_top_y: i32,
        monitor_rect: ScreenRect,
        theme: &DockTheme,
        dpi_scale: f32,
        state: ContextMenuState,
    ) -> bool {
        if self.context_menu_open {
            return false;
        }
        self.pending_context_menu = Some(PendingContextMenu {
            anchor: (anchor_x, anchor_top_y),
            monitor_rect,
            theme: theme.clone(),
            dpi_scale,
            state,
            dcomp_ctx: self.dcomp_ctx.clone(),
            capture_source: self
                .gpu_glass
                .as_deref()
                .and_then(GpuDockGlass::capture_source),
        });
        true
    }

    pub fn set_context_menu_theme(&mut self, theme: &DockTheme) {
        if let Some(menu) = &mut self.pending_context_menu {
            menu.theme = theme.clone();
        }
        if let Some(update) = &self.menu_theme_update {
            update.replace(Some(theme.clone()));
        }
    }

    /// Runs the blocking event-driven Win32 message loop until `PostQuitMessage`.
    pub fn run_event_loop(mut self, handler: &mut dyn DockWindowHandler) {
        let hwnd = self.hwnd;
        let input_hwnd = self.input_hwnd;
        let ctx = RefCell::new(WndProcContext {
            window: &mut self,
            handler,
        });
        let ctx_ptr = (&raw const ctx) as isize;

        // SAFETY: `ctx` stays on this UI thread and is detached before the loop returns.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr);
            SetWindowLongPtrW(input_hwnd, GWLP_USERDATA, ctx_ptr);
        }

        let mut msg = MSG::default();
        // SAFETY: Standard blocking message pump on the window's owner thread.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let pending = ctx.borrow_mut().window.pending_context_menu.take();
            if let Some(menu) = pending {
                let theme_update = Rc::new(RefCell::new(None));
                {
                    let mut context = ctx.borrow_mut();
                    context.window.context_menu_open = true;
                    context.window.menu_theme_update = Some(theme_update.clone());
                    context.window.refresh_pacer();
                }
                // The popup pumps messages from this thread. Run it with no handler or window
                // borrow held so Dock animation/input can still process queued messages.
                let action = menu.show(&theme_update);
                let mut context = ctx.borrow_mut();
                let WndProcContext { window, handler } = &mut *context;
                window.context_menu_open = false;
                window.menu_theme_update = None;
                window.refresh_pacer();
                if let Some(action) = action {
                    handler.on_event(window, DockWindowEvent::ContextMenuSelected(action));
                }
            }
        }

        // SAFETY: The HWNDs remain alive while userdata is cleared.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            SetWindowLongPtrW(input_hwnd, GWLP_USERDATA, 0);
        }
    }
}

impl PendingContextMenu {
    fn show(self, update: &RefCell<Option<DockTheme>>) -> Option<ContextMenuAction> {
        let Self {
            anchor,
            monitor_rect,
            theme,
            dpi_scale,
            state,
            dcomp_ctx,
            capture_source,
        } = self;
        const CMD_PIN: u32 = 1001;
        const CMD_UNPIN: u32 = 1002;
        const CMD_CLOSE: u32 = 1003;
        const CMD_THEME: u32 = 1004;
        const CMD_REPLACE_TASKBAR: u32 = 1005;
        const CMD_AUTOSTART: u32 = 1006;
        const CMD_EXIT: u32 = 1007;
        const CMD_SETTINGS: u32 = 1008;

        let mut entries = Vec::with_capacity(10);
        if let Some((is_pinned, is_running)) = state.item_state {
            if is_pinned {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_UNPIN,
                    label: "Remove from Dock".to_string(),
                    icon: GlassMenuIcon::Unpin,
                    shortcut_text: None,
                    checked: false,
                    destructive: false,
                });
            } else {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_PIN,
                    label: "Pin to Dock".to_string(),
                    icon: GlassMenuIcon::Pin,
                    shortcut_text: None,
                    checked: false,
                    destructive: false,
                });
            }
            if is_running {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_CLOSE,
                    label: "Close Window".to_string(),
                    icon: GlassMenuIcon::Close,
                    shortcut_text: None,
                    checked: false,
                    destructive: true,
                });
            }
            entries.push(GlassMenuEntry::Separator);
        }

        entries.push(GlassMenuEntry::Item {
            id: CMD_REPLACE_TASKBAR,
            label: "Replace Taskbar".to_string(),
            icon: GlassMenuIcon::Taskbar,
            shortcut_text: None,
            checked: state.replace_taskbar,
            destructive: false,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_AUTOSTART,
            label: "Start at Login".to_string(),
            icon: GlassMenuIcon::Autostart,
            shortcut_text: None,
            checked: state.autostart_enabled,
            destructive: false,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_THEME,
            label: "Toggle Glass Appearance".to_string(),
            icon: GlassMenuIcon::Appearance,
            shortcut_text: None,
            checked: false,
            destructive: false,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_SETTINGS,
            label: "Settings...".to_string(),
            icon: GlassMenuIcon::Appearance,
            shortcut_text: None,
            checked: false,
            destructive: false,
        });
        entries.push(GlassMenuEntry::Separator);
        entries.push(GlassMenuEntry::Item {
            id: CMD_EXIT,
            label: "Quit Mako".to_string(),
            icon: GlassMenuIcon::Quit,
            shortcut_text: None,
            checked: false,
            destructive: true,
        });

        let cmd = show_glass_context_menu_with_capture(
            anchor,
            monitor_rect,
            &theme,
            dpi_scale,
            &entries,
            dcomp_ctx.as_deref(),
            capture_source.as_ref(),
            update,
        )?;
        match cmd {
            CMD_PIN => Some(ContextMenuAction::PinItem),
            CMD_UNPIN => Some(ContextMenuAction::UnpinItem),
            CMD_CLOSE => Some(ContextMenuAction::CloseWindow),
            CMD_THEME => Some(ContextMenuAction::ToggleTheme),
            CMD_SETTINGS => Some(ContextMenuAction::OpenSettings),
            CMD_REPLACE_TASKBAR => Some(ContextMenuAction::ToggleReplaceTaskbar),
            CMD_AUTOSTART => Some(ContextMenuAction::ToggleAutostart),
            CMD_EXIT => Some(ContextMenuAction::ExitShell),
            _ => None,
        }
    }
}

impl Drop for LayeredDockWindow {
    fn drop(&mut self) {
        self.vsync_pacer.set_active(false);
        if let Some(prev) = self.saved_thread_priority.take() {
            // SAFETY: Restores original UI thread priority on window teardown.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(prev));
            }
        }
        // Drop DirectComposition surface cleanly BEFORE destroying the HWND.
        self.gpu_glass = None;
        self.dcomp_surface = None;
        // SAFETY: The input window belongs to this UI thread and its context is detached.
        unsafe {
            let _ = DestroyWindow(self.input_hwnd);
        }
        if !self.hwnd.is_invalid() {
            // SAFETY: Stops timers and destroys the owned Win32 window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), HEARTBEAT_TIMER_ID);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// Converts a client-space coordinate `(x, y)` on `src_hwnd` (either the visual HWND or the
/// interactive input HWND) into visual-canvas-local `(lx, ly)` plus screen `(sx, sy)`.
#[inline]
fn to_visual_and_screen_coords(
    src_hwnd: HWND,
    visual_hwnd: HWND,
    cx: i32,
    cy: i32,
) -> (f32, f32, i32, i32) {
    let mut screen_pt = POINT { x: cx, y: cy };
    // SAFETY: Maps `src_hwnd` client coords to screen space.
    let _ = unsafe { ClientToScreen(src_hwnd, &mut screen_pt) };
    if src_hwnd == visual_hwnd {
        return (cx as f32, cy as f32, screen_pt.x, screen_pt.y);
    }
    let mut vis_pt = screen_pt;
    // SAFETY: Maps screen coords into visual Dock canvas local space.
    let _ = unsafe { ScreenToClient(visual_hwnd, &mut vis_pt) };
    (vis_pt.x as f32, vis_pt.y as f32, screen_pt.x, screen_pt.y)
}

struct WndProcContext<'a> {
    window: &'a mut LayeredDockWindow,
    handler: &'a mut dyn DockWindowHandler,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SettingChangeScope {
    pub(crate) wallpaper_or_color: bool,
    pub(crate) display_or_workarea: bool,
}

pub(crate) fn classify_setting_change_parts(
    spi: usize,
    section: Option<&str>,
) -> SettingChangeScope {
    if spi == SPI_SETDESKWALLPAPER.0 as usize || spi == SPI_SETDESKPATTERN.0 as usize {
        return SettingChangeScope {
            wallpaper_or_color: true,
            display_or_workarea: false,
        };
    }
    if spi == SPI_SETWORKAREA.0 as usize {
        return SettingChangeScope {
            wallpaper_or_color: false,
            display_or_workarea: true,
        };
    }
    if let Some(sec) = section {
        let relevant_wp = sec.eq_ignore_ascii_case("Desktop")
            || sec.eq_ignore_ascii_case(r"Control Panel\Desktop")
            || sec.eq_ignore_ascii_case(r"Control Panel\Colors")
            || sec.eq_ignore_ascii_case("ImmersiveColorSet")
            || sec.eq_ignore_ascii_case("WindowsThemeElement");
        return SettingChangeScope {
            wallpaper_or_color: relevant_wp,
            display_or_workarea: false,
        };
    }
    if spi == 0 {
        return SettingChangeScope {
            wallpaper_or_color: true,
            display_or_workarea: true,
        };
    }
    SettingChangeScope {
        wallpaper_or_color: false,
        display_or_workarea: false,
    }
}

pub(crate) fn is_relevant_setting_change(wparam: WPARAM, lparam: LPARAM) -> SettingChangeScope {
    let section_owned = if lparam.0 != 0 {
        let ptr = lparam.0 as *const u16;
        let mut len = 0usize;
        // SAFETY: `WM_SETTINGCHANGE` `lparam` points to a NUL-terminated UTF-16 section name
        // while inside the window procedure; cap scan at 128 code units.
        unsafe {
            while len < 128 && *ptr.add(len) != 0 {
                len += 1;
            }
            Some(String::from_utf16_lossy(std::slice::from_raw_parts(
                ptr, len,
            )))
        }
    } else {
        None
    };
    classify_setting_change_parts(wparam.0, section_owned.as_deref())
}

unsafe extern "system" fn dock_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads the `GWLP_USERDATA` pointer installed exclusively by `run_event_loop`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        // SAFETY: Default window handling before loop attachment or after teardown.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Both Dock HWNDs refer to the same live, thread-local RefCell.
    let cell = unsafe { &*(raw as *const RefCell<WndProcContext<'_>>) };
    let Ok(mut context) = cell.try_borrow_mut() else {
        // SetWindowPos and other synchronous Win32 calls may reenter the window procedure.
        if matches!(
            msg,
            WM_APP_LIVE_FRAME
                | WM_APP_ANIM_VSYNC
                | WM_APP_WINDOWS_READY
                | WM_APP_ICON_READY
                | WM_APP_DOCK_IPC
        ) {
            // The producer coalesces this message until the UI consumes it.
            let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        if matches!(msg, WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SYSCOLORCHANGE) {
            // SAFETY: Re-posts the exact display/color notification asynchronously.
            let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        if msg == WM_MOUSEACTIVATE {
            // Reentrant click: never let the default activation steal focus for a gesture the
            // outer handler cannot classify.
            return LRESULT(MA_NOACTIVATE as isize);
        }
        if msg == WM_SETTINGCHANGE {
            let scope = is_relevant_setting_change(wparam, lparam);
            if scope.wallpaper_or_color || scope.display_or_workarea {
                // SAFETY: Pointer-valued `lparam` is transient, so re-post `(0, 0)` only when relevant.
                let _ = unsafe { PostMessageW(Some(hwnd), WM_SETTINGCHANGE, WPARAM(0), LPARAM(0)) };
            }
            return LRESULT(0);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let ctx = &mut *context;

    match msg {
        WM_ERASEBKGND => {
            // Never let GDI erase a DirectComposition / layered surface (prevents white flashes).
            return LRESULT(1);
        }
        WM_PAINT => {
            // SAFETY: Marks client area valid without GDI repainting over GPU/layered alpha surface.
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => {
            // Only a left press on an app icon may activate this invisible input window. That
            // activation is what legally grants this process foreground rights for the target.
            if hwnd == ctx.window.input_hwnd {
                let is_left = (lparam.0 >> 16) as u32 == WM_LBUTTONDOWN;
                let target = if is_left {
                    let mut pt = POINT::default();
                    // SAFETY: Reads the current cursor and maps it to the input window's client area.
                    let _ = unsafe { GetCursorPos(&mut pt) };
                    let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
                    let (lx, ly, _, _) =
                        to_visual_and_screen_coords(hwnd, ctx.window.hwnd, pt.x, pt.y);
                    ctx.handler.foreground_target(lx, ly)
                } else {
                    None
                };
                if is_left {
                    ctx.window.press_target = target;
                }
                if target.is_some() {
                    let previous = ctx.handler.last_foreground_window();
                    ctx.window.set_activation_previous_window(previous);
                    ctx.window.begin_activation();
                    return LRESULT(MA_ACTIVATE as isize);
                }
            }
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_NCHITTEST => {
            if hwnd != ctx.window.input_hwnd {
                return LRESULT(HTTRANSPARENT as isize);
            }
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: sx, y: sy };
            // SAFETY: Converts screen point to window-local coordinates.
            let _ = unsafe { ScreenToClient(ctx.window.hwnd, &mut pt) };
            if ctx.handler.hit_test_interactive(pt.x as f32, pt.y as f32) {
                return LRESULT(HTCLIENT as isize);
            }
            return LRESULT(HTTRANSPARENT as isize);
        }
        WM_MOUSEMOVE => {
            if !ctx.window.tracking_mouse_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: Requests a single `WM_MOUSELEAVE` notification when cursor exits.
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    ctx.window.tracking_mouse_leave = true;
                }
            }
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            ctx.window.move_glass_pointer(lx, ly, false);
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::MouseMove(lx, ly));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            ctx.window.tracking_mouse_leave = false;
            ctx.window.release_glass_pointer();
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::MouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            ctx.window.mouse_down = true;
            if ctx.window.press_target.is_none() {
                // No WM_MOUSEACTIVATE reached us (input was already active): classify the
                // press at down time so a release over a different icon cannot fabricate one.
                let cx = (lparam.0 & 0xFFFF) as i16 as i32;
                let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
                ctx.window.press_target = ctx.handler.foreground_target(lx, ly);
                if ctx.window.press_target.is_some() {
                    let previous = ctx.handler.last_foreground_window();
                    ctx.window.set_activation_previous_window(previous);
                    ctx.window.begin_activation();
                }
            }
            if ctx.window.press_target.is_some() {
                // Capture guarantees the release (even outside the Dock) reaches this window so
                // a cancelled gesture can hand the foreground back.
                let _ = unsafe { SetCapture(hwnd) };
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            let release_target = ctx.handler.foreground_target(lx, ly);
            let synthetic = !std::mem::take(&mut ctx.window.mouse_down);
            let press_target = ctx.window.press_target.take();
            let press_on_icon = press_target.is_some();
            // A press that did not start on an icon belongs to no gesture; leave any watchdog
            // context from an earlier click untouched.
            let was_armed = press_on_icon && ctx.window.activation.is_some();
            let activation = if press_on_icon {
                ctx.window.activation.take()
            } else {
                None
            };
            // Release while the context is detached, so WM_CAPTURECHANGED cannot cancel it first.
            let _ = unsafe { ReleaseCapture() };
            ctx.window.move_glass_pointer(lx, ly, true);
            match dock_click_outcome(press_target, release_target, synthetic) {
                ClickOutcome::Emit => {
                    // A unique id per click makes an older worker discard itself before it can
                    // steal focus back from the app the user clicked afterwards.
                    let id = ctx.window.activation_latest.fetch_add(1, Ordering::AcqRel) + 1;
                    let mut context = activation.unwrap_or_else(|| ActivationContext {
                        latest: Arc::clone(&ctx.window.activation_latest),
                        id,
                        input: ctx.window.input_hwnd,
                        previous: ctx.window.previous_foreground(),
                    });
                    context.id = id;
                    ctx.window.activation = Some(context);
                    ctx.handler
                        .on_event(ctx.window, DockWindowEvent::LeftClick(lx, ly));
                    if !was_armed {
                        // Synthetic click: no press deadline to enforce.
                        ctx.window.finish_activation();
                    }
                }
                ClickOutcome::Restore => {
                    if let Some(activation) = activation {
                        activation.restore_if_owned();
                    }
                    ctx.window.finish_activation();
                }
                ClickOutcome::Ignore => {
                    // A release after capture loss/foreground change is suppressed because
                    // press_target is None; do not disturb an unrelated watchdog context.
                }
            }
            return LRESULT(0);
        }
        WM_CAPTURECHANGED => {
            ctx.window.press_target = None;
            ctx.window.cancel_activation();
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                ctx.window.press_target = None;
                ctx.window.cancel_activation();
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            ctx.window.press_target = None;
            ctx.window.mouse_down = false;
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, sx, sy) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            ctx.window.release_glass_pointer();
            ctx.handler.on_event(
                ctx.window,
                DockWindowEvent::RightClick {
                    local_x: lx,
                    local_y: ly,
                    screen_x: sx,
                    screen_y: sy,
                },
            );
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == HEARTBEAT_TIMER_ID {
                ctx.window.expire_activation();
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::HeartbeatTick);
            }
            return LRESULT(0);
        }
        WM_APP_ANIM_VSYNC => {
            ctx.window.vsync_pacer.clear_pending();
            let glass_moved = ctx
                .window
                .gpu_glass
                .as_mut()
                .is_some_and(|glass| glass.advance_interaction());
            if ctx.window.scene_animating {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::AnimationTick);
            } else if glass_moved && let Some(glass) = &mut ctx.window.gpu_glass {
                let _ = glass.present_interaction();
            }
            ctx.window.refresh_pacer();
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::LiveFrameReady);
            return LRESULT(0);
        }
        WM_APP_WINDOWS_READY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowsReady);
            return LRESULT(0);
        }
        WM_APP_ICON_READY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::IconsReady);
            return LRESULT(0);
        }
        WM_APP_DOCK_IPC => {
            ctx.handler.on_event(ctx.window, DockWindowEvent::IpcWake);
            return LRESULT(0);
        }
        WM_SYSCOLORCHANGE => {
            if hwnd == ctx.window.hwnd {
                ctx.window.refresh_wallpaper();
            }
            return LRESULT(0);
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            if hwnd == ctx.window.hwnd {
                ctx.window.refresh_wallpaper();
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::DisplayOrWallpaperChanged);
            }
            return LRESULT(0);
        }
        WM_SETTINGCHANGE => {
            if hwnd != ctx.window.hwnd {
                return LRESULT(0);
            }
            let scope = is_relevant_setting_change(wparam, lparam);
            if !scope.wallpaper_or_color && !scope.display_or_workarea {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            if scope.wallpaper_or_color {
                ctx.window.refresh_wallpaper();
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::SystemThemeChanged);
            }
            if scope.display_or_workarea {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::DisplayOrWallpaperChanged);
            }
            return LRESULT(0);
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == EMERGENCY_HOTKEY_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::EmergencyExitHotkey);
            }
            return LRESULT(0);
        }
        WM_QUERYENDSESSION => {
            return LRESULT(1);
        }
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::CloseRequested);
            }
            return LRESULT(0);
        }
        WM_CLOSE | WM_DESTROY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::CloseRequested);
            return LRESULT(0);
        }
        _ => {}
    }

    // SAFETY: Standard fallback window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_click_gating_emits_only_for_press_and_release_on_an_icon() {
        // Pressed on an icon: release on it emits; release elsewhere restores the old focus.
        assert_eq!(
            dock_click_outcome(Some(3), Some(3), false),
            ClickOutcome::Emit
        );
        assert_eq!(
            dock_click_outcome(Some(3), Some(4), false),
            ClickOutcome::Restore
        );
        assert_eq!(
            dock_click_outcome(Some(3), None, false),
            ClickOutcome::Restore
        );
        // Pressed on empty Dock space (or after a cancelled gesture) and released on an icon
        // must not launch anything.
        assert_eq!(
            dock_click_outcome(None, Some(3), false),
            ClickOutcome::Ignore
        );
        // Synthetic tests/posted releases still emit.
        assert_eq!(dock_click_outcome(None, Some(3), true), ClickOutcome::Emit);
        assert_eq!(dock_click_outcome(None, None, true), ClickOutcome::Ignore);
    }

    #[test]
    fn setting_change_filter_routes_wallpaper_workarea_and_ignores_noise() {
        assert_eq!(
            classify_setting_change_parts(SPI_SETDESKWALLPAPER.0 as usize, None),
            SettingChangeScope {
                wallpaper_or_color: true,
                display_or_workarea: false,
            }
        );
        assert_eq!(
            classify_setting_change_parts(SPI_SETDESKPATTERN.0 as usize, None),
            SettingChangeScope {
                wallpaper_or_color: true,
                display_or_workarea: false,
            }
        );
        assert_eq!(
            classify_setting_change_parts(SPI_SETWORKAREA.0 as usize, None),
            SettingChangeScope {
                wallpaper_or_color: false,
                display_or_workarea: true,
            }
        );
        for section in [
            "Desktop",
            "Control Panel\\Desktop",
            "Control Panel\\Colors",
            "ImmersiveColorSet",
            "WindowsThemeElement",
        ] {
            assert_eq!(
                classify_setting_change_parts(0, Some(section)),
                SettingChangeScope {
                    wallpaper_or_color: true,
                    display_or_workarea: false,
                },
                "section={section}"
            );
        }
        assert_eq!(
            classify_setting_change_parts(0, None),
            SettingChangeScope {
                wallpaper_or_color: true,
                display_or_workarea: true,
            }
        );
        for noise in ["Environment", "intl", "Policy", "Font"] {
            assert_eq!(
                classify_setting_change_parts(0, Some(noise)),
                SettingChangeScope {
                    wallpaper_or_color: false,
                    display_or_workarea: false,
                },
                "noise={noise}"
            );
        }
    }
}

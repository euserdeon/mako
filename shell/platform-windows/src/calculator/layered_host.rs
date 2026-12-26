//! Ultra-light zero-D3D11 Win32 layered window host for Mako Calculator.
//!
//! Avoids every heavy Windows stack that inflates normal app processes to 35–55 MB:
//! - Zero `D3D11CreateDevice` (~16–48 MB driver overhead + ~16 threads avoided)
//! - Zero WinRT `Windows.UI.Composition` / `ID2D1Factory` (~6–10 MB avoided)
//! - Zero `OleInitialize` (~2–4 MB avoided)
//! - Zero separate `SettingsShadow` HWND (integrated 20 DIP shadow in the same alpha layer)
//! - Single in-place [`DibSurface`] rendered via `Canvas::new(dib.pixels_mut(), w, h)`
//! - Partial dirty-rect presentation via `UpdateLayeredWindowIndirect` (`prcDirty`)
//! - Automatic DIB drop + heap/working-set trim after 2 s idle or immediately on minimize
//! - Locked display-rate pacing via a single `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` timer on
//!   the UI thread (zero auxiliary VSync thread -> 2 threads total with IPC), dropping to
//!   blocking `GetMessageW` (`0.00%` CPU / `0.00%` GPU) the instant animations settle.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use mako_ui::sdf::rounded_rect_sdf;
use mako_ui::{Canvas, RectF};
use shell_core::ScreenRect;
use shell_core::app_menus::{AppCommand, AppMenu};
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, GetDC, ReleaseDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, SetWaitableTimer,
    TIMER_ALL_ACCESS,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
const WM_MOUSELEAVE: u32 = 0x02A3;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWL_EXSTYLE, GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, HWND_NOTOPMOST,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, PostQuitMessage,
    QS_ALLINPUT, RegisterClassExW, SC_MINIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    ULW_ALPHA, UPDATELAYEREDWINDOWINFO, UpdateLayeredWindowIndirect, WA_INACTIVE, WDA_NONE,
    WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED,
    WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_INITMENU, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST,
    WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WM_SYSCOLORCHANGE, WNDCLASSEXW, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_LAYERED,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU,
};
use windows::core::{PCWSTR, w};

use crate::app_menus::Published;
use crate::display_clock::display_period;
use crate::dpi::{give_back_freed_memory, trim_process_working_set};
use crate::gdi_dib::DibSurface;

/// Transparent shadow margin painted around each side of the calculator body, in DIPs.
pub(crate) const SHADOW_MARGIN_DIP: f32 = 20.0;
/// Outer continuous squircle corner radius of the calculator window, in DIPs.
pub(crate) const WINDOW_RADIUS_DIP: f32 = 26.0;
/// Delay after the last frame / input before releasing the staging DIB back to 0 bytes.
pub(crate) const IDLE_RELEASE_DELAY: Duration = Duration::from_millis(2000);
/// Delay after startup before returning transient font/init heap pages to the OS.
pub(crate) const STARTUP_TRIM_DELAY: Duration = Duration::from_millis(500);
/// Custom message used by the IPC thread to wake the UI thread with zero polling.
pub(crate) const WM_APP_CALC_WAKE: u32 = 0x8000 + 91;

const SIZE_MINIMIZED_CODE: usize = 1;
const SIZE_RESTORED_CODE: usize = 0;
const HTTRANSPARENT_VAL: isize = -1;
const HTCLIENT_VAL: isize = 1;
const HTCAPTION_VAL: isize = 2;

/// Mouse button forwarded to [`CalcHostHandler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalcMouseButton {
    Left,
    Right,
}

/// Cursor shape requested by the calculator scene for the hovered body point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalcCursor {
    Arrow,
    Hand,
}

/// Hit-test zone returned by [`CalcHostHandler::hit_test_body`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalcHitZone {
    /// Outside the rounded window silhouette (click-through).
    Transparent,
    /// Draggable title/empty header region (`HTCAPTION`).
    Caption,
    /// Interactive client control (`HTCLIENT`).
    Client,
}

/// Tracks whether the single staging [`DibSurface`] may be dropped to reclaim memory.
#[derive(Debug, Clone)]
pub(crate) struct IdleMemoryPolicy {
    pub(crate) dib_alive: bool,
    pub(crate) minimized: bool,
    pub(crate) in_size_move: bool,
    pub(crate) animating: bool,
    pub(crate) startup_trim_done: bool,
    pub(crate) started_at: Instant,
    pub(crate) idle_since: Option<Instant>,
}

impl IdleMemoryPolicy {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            dib_alive: false,
            minimized: false,
            in_size_move: false,
            animating: false,
            startup_trim_done: false,
            started_at: now,
            idle_since: Some(now),
        }
    }

    pub(crate) fn note_activity(&mut self, now: Instant) {
        self.idle_since = Some(now);
    }

    pub(crate) fn set_animating(&mut self, animating: bool, now: Instant) {
        if self.animating && !animating {
            self.idle_since = Some(now);
        }
        self.animating = animating;
    }

    /// True when the host should execute the one-shot post-startup heap/working-set trim.
    pub(crate) fn should_startup_trim(&self, now: Instant) -> bool {
        !self.startup_trim_done && now.saturating_duration_since(self.started_at) >= STARTUP_TRIM_DELAY
    }

    /// True when the host should drop the staging DIB and trim memory back to 0 B framebuffer.
    pub(crate) fn should_release_dib(&self, now: Instant) -> bool {
        if !self.dib_alive || self.in_size_move || self.animating {
            return false;
        }
        if self.minimized {
            return true;
        }
        self.idle_since
            .is_some_and(|since| now.saturating_duration_since(since) >= IDLE_RELEASE_DELAY)
    }

    /// Next deadline needed while idle (`None` means block indefinitely in `GetMessageW`).
    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        if self.animating || self.minimized || self.in_size_move {
            return None;
        }
        let mut deadline: Option<Instant> = None;
        if !self.startup_trim_done {
            deadline = Some(self.started_at + STARTUP_TRIM_DELAY);
        }
        if self.dib_alive
            && let Some(since) = self.idle_since
        {
            let idle_at = since + IDLE_RELEASE_DELAY;
            deadline = Some(deadline.map_or(idle_at, |cur| cur.min(idle_at)));
        }
        deadline
    }
}

/// Computes the physical window size including the integrated 20 DIP shadow on all four sides.
#[inline]
pub(crate) fn window_frame_size_px(body_w_dip: f32, body_h_dip: f32, scale: f32) -> (i32, i32) {
    let total_w = ((body_w_dip + SHADOW_MARGIN_DIP * 2.0) * scale).round().max(1.0) as i32;
    let total_h = ((body_h_dip + SHADOW_MARGIN_DIP * 2.0) * scale).round().max(1.0) as i32;
    (total_w, total_h)
}

/// Computes the shadow margin in physical pixels for a given DPI scale.
#[inline]
pub(crate) fn shadow_margin_px(scale: f32) -> f32 {
    (SHADOW_MARGIN_DIP * scale).round()
}

/// Evaluates the integrated macOS drop-shadow alpha (`0..=1`) outside `inner_rect`.
///
/// Inside `inner_rect`, returns `0.0` so the calculator body itself stays completely clean.
pub(crate) fn integrated_shadow_alpha(
    px: f32,
    py: f32,
    inner_rect: RectF,
    radius_px: f32,
    scale: f32,
    active: bool,
    dark: bool,
) -> f32 {
    let body_d = rounded_rect_sdf(px, py, inner_rect, radius_px).0;
    if body_d <= 0.0 {
        return 0.0;
    }
    let y_off = if active { 6.0 * scale } else { 3.5 * scale };
    let shifted = RectF::new(
        inner_rect.x,
        inner_rect.y + y_off,
        inner_rect.width,
        inner_rect.height,
    );
    let ambient_d = rounded_rect_sdf(px, py, shifted, radius_px).0.max(0.0);
    let ambient_sigma = if active { 7.5 * scale } else { 5.5 * scale }.max(1.0);
    let ambient_peak = match (dark, active) {
        (true, true) => 0.44,
        (true, false) => 0.24,
        (false, true) => 0.26,
        (false, false) => 0.14,
    };
    let ambient = ambient_peak * (-0.5 * (ambient_d / ambient_sigma).powi(2)).exp();

    let contact_sigma = (2.0 * scale).max(1.0);
    let contact_peak = if active {
        if dark { 0.22 } else { 0.12 }
    } else if dark {
        0.10
    } else {
        0.06
    };
    let contact = contact_peak * (-0.5 * (body_d / contact_sigma).powi(2)).exp();
    (ambient + contact).clamp(0.0, 0.90)
}

/// Unions and clamps dirty pixel rectangles into a Win32 `RECT` for `UpdateLayeredWindowIndirect`.
pub(crate) fn compute_dirty_bounds(rects: &[ScreenRect], width: i32, height: i32) -> Option<RECT> {
    if width <= 0 || height <= 0 || rects.is_empty() {
        return None;
    }
    let mut left = width;
    let mut top = height;
    let mut right = 0;
    let mut bottom = 0;
    for r in rects {
        if r.is_empty() {
            continue;
        }
        left = left.min(r.x.max(0));
        top = top.min(r.y.max(0));
        right = right.max(r.right().min(width));
        bottom = bottom.max(r.bottom().min(height));
    }
    (left < right && top < bottom).then_some(RECT {
        left,
        top,
        right,
        bottom,
    })
}

/// Thread-safe handle allowing the IPC thread to wake the UI thread with zero polling.
#[derive(Clone, Copy)]
pub(crate) struct CalcWakeHandle(isize);

impl CalcWakeHandle {
    pub(crate) fn wake(self) {
        let hwnd = HWND(self.0 as *mut c_void);
        // SAFETY: `PostMessageW` is thread-safe for valid/stale HWNDs (returns Err if gone).
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_APP_CALC_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

/// Context passed from [`LayeredCalcHost`] into [`CalcHostHandler`] callbacks.
pub(crate) struct CalcHostCtx<'a> {
    hwnd: HWND,
    pub(crate) wake: CalcWakeHandle,
    needs_present: &'a mut bool,
    full_redraw: &'a mut bool,
    request_quit: &'a mut bool,
    always_on_top: &'a mut bool,
    start_anim: &'a mut bool,
}

impl CalcHostCtx<'_> {
    #[inline]
    pub(crate) fn request_redraw(&mut self) {
        *self.needs_present = true;
    }

    #[inline]
    pub(crate) fn request_full_redraw(&mut self) {
        *self.needs_present = true;
        *self.full_redraw = true;
    }

    #[inline]
    pub(crate) fn request_animation(&mut self) {
        *self.start_anim = true;
        *self.needs_present = true;
    }

    #[inline]
    pub(crate) fn request_quit(&mut self) {
        *self.request_quit = true;
    }

    pub(crate) fn minimize(&self) {
        // SAFETY: Minimizes our own top-level window.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
        }
    }

    pub(crate) fn focus(&self) {
        // SAFETY: Restores (if minimized) and raises our own top-level window.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub(crate) fn set_always_on_top(&mut self, on_top: bool) {
        *self.always_on_top = on_top;
        let insert_after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: Updates Z-order on our own top-level window without moving/resizing.
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(insert_after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }

    pub(crate) fn set_capture(&self) {
        // SAFETY: Captures mouse input for our own UI thread window.
        unsafe {
            let _ = SetCapture(self.hwnd);
        }
    }

    pub(crate) fn release_capture(&self) {
        // SAFETY: Releases mouse capture owned by this thread.
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

/// Pure event callbacks implemented by the Calculator controller.
pub(crate) trait CalcHostHandler {
    fn dpi_scale(&self) -> f32;
    fn body_dip(&self) -> (f32, f32);
    fn set_dpi_scale(&mut self, scale: f32);
    fn set_window_rect(&mut self, body_screen: ScreenRect);
    fn on_wake(&mut self, ctx: &mut CalcHostCtx<'_>);
    fn on_pointer_move(&mut self, x: f32, y: f32, ctx: &mut CalcHostCtx<'_>);
    fn on_pointer_down(&mut self, x: f32, y: f32, button: CalcMouseButton, ctx: &mut CalcHostCtx<'_>);
    fn on_pointer_up(&mut self, x: f32, y: f32, button: CalcMouseButton, ctx: &mut CalcHostCtx<'_>);
    fn on_pointer_leave(&mut self, ctx: &mut CalcHostCtx<'_>);
    fn on_capture_lost(&mut self, ctx: &mut CalcHostCtx<'_>);
    fn on_wheel(&mut self, x: f32, y: f32, dx: f32, dy: f32, ctx: &mut CalcHostCtx<'_>);
    fn on_key_down(&mut self, vk: u16, ctx: &mut CalcHostCtx<'_>) -> bool;
    fn on_key_up(&mut self, vk: u16, ctx: &mut CalcHostCtx<'_>);
    fn on_char(&mut self, ch: char, ctx: &mut CalcHostCtx<'_>) -> bool;
    fn on_focus(&mut self, focused: bool, ctx: &mut CalcHostCtx<'_>);
    fn on_minimized(&mut self, minimized: bool, ctx: &mut CalcHostCtx<'_>);
    fn on_settings_changed(&mut self, ctx: &mut CalcHostCtx<'_>);
    fn on_close_requested(&mut self, ctx: &mut CalcHostCtx<'_>) -> bool;
    fn on_idle_release(&mut self);
    fn build_app_menus(&mut self) -> Vec<AppMenu> {
        Vec::new()
    }
    fn on_menu_command(&mut self, _id: u32, _ctx: &mut CalcHostCtx<'_>) {}
    fn next_deadline(&self) -> Option<Instant> {
        None
    }
    fn on_deadline(&mut self, _now: Instant, _ctx: &mut CalcHostCtx<'_>) {}
    fn hit_test_body(&self, x: f32, y: f32) -> CalcHitZone;
    fn cursor_for_body(&self, x: f32, y: f32) -> CalcCursor;
    fn step_animations(&mut self, now: Instant) -> bool;
    fn take_damage(&mut self, frame_w: i32, frame_h: i32) -> Vec<ScreenRect>;
    fn render_frame(&mut self, canvas: &mut Canvas<'_>, dirty: &[ScreenRect], frame_origin: (f32, f32));
}

struct HostState<H: CalcHostHandler> {
    handler: H,
    hwnd: HWND,
    dib: Option<DibSurface>,
    frame_pos: (i32, i32),
    frame_size: (i32, i32),
    tracking_leave: bool,
    always_on_top: bool,
    needs_present: bool,
    full_redraw: bool,
    request_quit: bool,
    start_anim: bool,
    idle: IdleMemoryPolicy,
    /// Optional hidden Win32 menu published for Mako's top Menu Bar (`Mako.AppMenu`).
    menus: Option<Published>,
    /// Anchor right edge X (screen px) when expanding leftward for the History sidebar.
    anchor_right_px: Option<i32>,
}

impl<H: CalcHostHandler> HostState<H> {
    fn body_origin_screen(&self) -> (i32, i32) {
        let m = shadow_margin_px(self.handler.dpi_scale()).round() as i32;
        (self.frame_pos.0 + m, self.frame_pos.1 + m)
    }

    fn body_screen_rect(&self) -> ScreenRect {
        let (bw, bh) = self.handler.body_dip();
        let s = self.handler.dpi_scale();
        let (ox, oy) = self.body_origin_screen();
        ScreenRect::new(ox, oy, (bw * s).round() as i32, (bh * s).round() as i32)
    }

    fn with_handler<R>(&mut self, f: impl FnOnce(&mut H, &mut CalcHostCtx<'_>) -> R) -> R {
        let mut ctx = CalcHostCtx {
            hwnd: self.hwnd,
            wake: CalcWakeHandle(self.hwnd.0 as isize),
            needs_present: &mut self.needs_present,
            full_redraw: &mut self.full_redraw,
            request_quit: &mut self.request_quit,
            always_on_top: &mut self.always_on_top,
            start_anim: &mut self.start_anim,
        };
        f(&mut self.handler, &mut ctx)
    }

    fn ensure_dib(&mut self, w: i32, h: i32) -> bool {
        let (w, h) = (w.max(1) as u32, h.max(1) as u32);
        if self
            .dib
            .as_ref()
            .is_some_and(|d| d.width() == w && d.height() == h)
        {
            return false;
        }
        if let Ok(surface) = DibSurface::new(w, h) {
            self.dib = Some(surface);
            self.idle.dib_alive = true;
            return true;
        }
        false
    }

    fn release_dib_and_trim(&mut self) {
        self.dib = None;
        self.idle.dib_alive = false;
        self.handler.on_idle_release();
        give_back_freed_memory();
        trim_process_working_set();
    }

    fn present(&mut self, force_full: bool) {
        let scale = self.handler.dpi_scale();
        let (bw, bh) = self.handler.body_dip();
        let (new_w, new_h) = window_frame_size_px(bw, bh, scale);
        let resized = (new_w, new_h) != self.frame_size;
        if resized {
            if let Some(right) = self.anchor_right_px {
                self.frame_pos.0 = right - new_w;
            }
            self.frame_size = (new_w, new_h);
            self.handler.set_window_rect(self.body_screen_rect());
        }
        let recreated = self.ensure_dib(new_w, new_h);
        let full = force_full || resized || recreated || self.full_redraw;
        self.full_redraw = false;

        let margin = shadow_margin_px(scale);
        let dirty = if full {
            vec![ScreenRect::new(0, 0, new_w, new_h)]
        } else {
            let d = self.handler.take_damage(new_w, new_h);
            if d.is_empty() {
                return;
            }
            d
        };

        let Some(dib) = self.dib.as_mut() else {
            return;
        };
        let dw = dib.width() as usize;
        let dh = dib.height() as usize;
        let mut canvas = Canvas::new(dib.pixels_mut(), dw, dh);
        self.handler.render_frame(&mut canvas, &dirty, (margin, margin));

        let pt_dst = POINT {
            x: self.frame_pos.0,
            y: self.frame_pos.1,
        };
        let size = SIZE {
            cx: new_w,
            cy: new_h,
        };
        let pt_src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let dirty_rect = if full {
            None
        } else {
            compute_dirty_bounds(&dirty, new_w, new_h)
        };
        // SAFETY: Presents premultiplied BGRA DIB directly to DWM via `UpdateLayeredWindowIndirect`.
        unsafe {
            let screen_dc = GetDC(None);
            let info = UPDATELAYEREDWINDOWINFO {
                cbSize: std::mem::size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
                hdcDst: screen_dc,
                pptDst: &pt_dst,
                psize: &size,
                hdcSrc: dib.mem_dc(),
                pptSrc: &pt_src,
                crKey: COLORREF(0),
                pblend: &blend,
                dwFlags: ULW_ALPHA,
                prcDirty: dirty_rect
                    .as_ref()
                    .map_or(std::ptr::null(), std::ptr::from_ref),
            };
            let _ = UpdateLayeredWindowIndirect(self.hwnd, &info);
            if !screen_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
            }
        }
        self.needs_present = false;
        self.idle.note_activity(Instant::now());
    }
}

/// Opens a zero-D3D11 layered window hosting `handler` and runs its message loop until exit.
pub(crate) fn run_layered_calc_window<H: CalcHostHandler + 'static>(
    title: &str,
    initial_body_pos: (i32, i32),
    always_on_top: bool,
    handler: H,
) -> Result<(), String> {
    let scale = handler.dpi_scale();
    let margin = shadow_margin_px(scale).round() as i32;
    let (bw, bh) = handler.body_dip();
    let (fw, fh) = window_frame_size_px(bw, bh, scale);
    let fx = initial_body_pos.0 - margin;
    let fy = initial_body_pos.1 - margin;

    let class_name = w!("MakoCalculatorLayeredWnd");
    // SAFETY: Standard Win32 class registration + window creation on this UI thread.
    let hwnd = unsafe {
        let hmodule = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: Some(calc_wnd_proc::<H>),
            hInstance: hmodule.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let ex_style = WS_EX_LAYERED | WS_EX_APPWINDOW;
        let style = WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU | WS_CAPTION;
        CreateWindowExW(
            ex_style,
            class_name,
            PCWSTR(title_wide.as_ptr()),
            style,
            fx,
            fy,
            fw,
            fh,
            None,
            None,
            Some(hmodule.into()),
            None,
        )
        .map_err(|e| e.to_string())?
    };

    // Keep the Calculator window strictly `WDA_NONE` per repository hard constraints.
    // SAFETY: Configures display affinity on our own window handle.
    unsafe {
        let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
    }

    let now = Instant::now();
    let mut state = Box::new(HostState {
        handler,
        hwnd,
        dib: None,
        frame_pos: (fx, fy),
        frame_size: (fw, fh),
        tracking_leave: false,
        always_on_top,
        needs_present: true,
        full_redraw: true,
        request_quit: false,
        start_anim: false,
        idle: IdleMemoryPolicy::new(now),
        menus: Published::new(hwnd),
        anchor_right_px: None,
    });
    let state_ptr = (&mut *state) as *mut HostState<H>;
    // SAFETY: `state` outlives the message loop and is cleared in `WM_DESTROY`/cleanup.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    // Query real per-window DPI before the very first paint.
    // SAFETY: Read-only DPI query on our valid window.
    let actual_dpi = unsafe { GetDpiForWindow(hwnd) };
    if actual_dpi >= 48 {
        let actual_scale = actual_dpi as f32 / 96.0;
        if (actual_scale - state.handler.dpi_scale()).abs() > 1e-3 {
            state.handler.set_dpi_scale(actual_scale);
            let m = shadow_margin_px(actual_scale).round() as i32;
            state.frame_pos = (initial_body_pos.0 - m, initial_body_pos.1 - m);
        }
    }
    state.handler.set_window_rect(state.body_screen_rect());

    // Kick `on_wake` once so the IPC server starts with our live `CalcWakeHandle`.
    state.with_handler(|h, ctx| h.on_wake(ctx));
    if let Some(menus) = state.menus.as_mut() {
        let built = state.handler.build_app_menus();
        if !built.is_empty() {
            menus.show(built);
        }
    }
    state.present(true);

    let insert_after = if always_on_top {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    // SAFETY: Shows our layered window at the computed frame position.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(insert_after),
            state.frame_pos.0,
            state.frame_pos.1,
            state.frame_size.0,
            state.frame_size.1,
            SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }

    // High-resolution waitable timer used only while animating or waiting for idle trim.
    // Zero extra threads in the process!
    // SAFETY: Creates a thread-local waitable timer owned until end of this function.
    let timer = unsafe {
        CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
    }
    .ok();

    let mut msg = MSG::default();
    let mut exit_loop = false;
    while !exit_loop {
        if state.request_quit {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            break;
        }
        if state.start_anim {
            state.start_anim = false;
            state.idle.set_animating(true, Instant::now());
        }
        if state.needs_present && !state.idle.minimized {
            state.present(false);
        }
        let now = Instant::now();
        if state.idle.should_startup_trim(now) {
            state.idle.startup_trim_done = true;
            give_back_freed_memory();
            trim_process_working_set();
        }
        if state.idle.should_release_dib(now) {
            state.release_dib_and_trim();
        }

        // Choose wait strategy:
        // 1) Animating -> exact display refresh period via waitable timer + MsgWaitForMultipleObjectsEx
        // 2) Pending idle/startup timer -> sleep until exact deadline (instant wake on input/IPC)
        // 3) Settled & released -> pure blocking `GetMessageW` (0.00% CPU, 0 wakeups!)
        let wait_dur = if state.idle.animating {
            Some(display_period(state.body_screen_rect()))
        } else {
            let host_dl = state.idle.next_deadline();
            let handler_dl = state.handler.next_deadline();
            match (host_dl, handler_dl) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
        };

        if let (Some(dur), Some(timer_h)) = (wait_dur, timer) {
            // Relative due time in 100-ns negative ticks.
            let ticks_100ns = -((dur.as_nanos() / 100).max(1) as i64);
            // SAFETY: Arms our owned waitable timer and waits for either input or timer expiry.
            let woke = unsafe {
                let _ = SetWaitableTimer(timer_h, &ticks_100ns, 0, None, None, false);
                let handles = [timer_h];
                MsgWaitForMultipleObjectsEx(
                    Some(&handles),
                    u32::MAX,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            // Drain all pending Win32 messages without blocking.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    if msg.message == windows::Win32::UI::WindowsAndMessaging::WM_QUIT {
                        exit_loop = true;
                        break;
                    }
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if woke == WAIT_OBJECT_0 && !state.idle.minimized {
                let tick_now = Instant::now();
                if state.idle.animating {
                    let still = state.handler.step_animations(tick_now);
                    state.idle.set_animating(still, tick_now);
                    if still || state.needs_present {
                        state.present(false);
                    }
                } else {
                    state.with_handler(|h, ctx| h.on_deadline(tick_now, ctx));
                }
            }
        } else {
            // Pure blocking wait: 0.00% CPU and 0.00% GPU at rest.
            // SAFETY: Standard blocking Win32 message loop.
            let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if ret.0 <= 0 {
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    if let Some(timer_h) = timer {
        // SAFETY: Releases the waitable timer handle created above.
        unsafe {
            let _ = CloseHandle(timer_h);
        }
    }
    // SAFETY: Detaches raw userdata pointer before `state` drops.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    state.menus = None;
    let _ = state.dib.take();
    Ok(())
}

unsafe extern "system" fn calc_wnd_proc<H: CalcHostHandler + 'static>(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut HostState<H>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: Single UI thread owns `HostState<H>`; guarded against re-entrancy via `ptr` nulling
    // in `WM_DESTROY`.
    let state = unsafe { &mut *ptr };

    match msg {
        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_NCHITTEST => {
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (ox, oy) = state.body_origin_screen();
            let lx = (sx - ox) as f32;
            let ly = (sy - oy) as f32;
            match state.handler.hit_test_body(lx, ly) {
                CalcHitZone::Transparent => LRESULT(HTTRANSPARENT_VAL),
                CalcHitZone::Caption => LRESULT(HTCAPTION_VAL),
                CalcHitZone::Client => LRESULT(HTCLIENT_VAL),
            }
        }
        WM_PAINT => {
            // Layered window content is committed via `UpdateLayeredWindowIndirect`.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_APP_CALC_WAKE => {
            state.with_handler(|h, ctx| h.on_wake(ctx));
            LRESULT(0)
        }
        WM_INITMENU if state.menus.as_ref().is_some_and(|m| m.is(wparam.0)) => {
            if let Some(menus) = state.menus.as_mut() {
                let built = state.handler.build_app_menus();
                if !built.is_empty() {
                    menus.show(built);
                }
            }
            LRESULT(0)
        }
        WM_COMMAND if lparam.0 == 0 && state.menus.is_some() => {
            if let Some(AppCommand::Command(id)) =
                state.menus.as_ref().and_then(|m| m.command(wparam.0))
            {
                state.with_handler(|h, ctx| h.on_menu_command(id, ctx));
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !state.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                state.tracking_leave = true;
            }
            let (bx, by) = cursor_to_body_px(state, lparam);
            let cursor = state.handler.cursor_for_body(bx, by);
            unsafe {
                let id = match cursor {
                    CalcCursor::Hand => IDC_HAND,
                    CalcCursor::Arrow => IDC_ARROW,
                };
                if let Ok(hcur) = LoadCursorW(None, id) {
                    let _ = windows::Win32::UI::WindowsAndMessaging::SetCursor(Some(hcur));
                }
            }
            state.with_handler(|h, ctx| h.on_pointer_move(bx, by, ctx));
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            state.tracking_leave = false;
            state.with_handler(|h, ctx| h.on_pointer_leave(ctx));
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            let (bx, by) = cursor_to_body_px(state, lparam);
            let btn = if msg == WM_LBUTTONDOWN {
                CalcMouseButton::Left
            } else {
                CalcMouseButton::Right
            };
            state.with_handler(|h, ctx| h.on_pointer_down(bx, by, btn, ctx));
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            let (bx, by) = cursor_to_body_px(state, lparam);
            let btn = if msg == WM_LBUTTONUP {
                CalcMouseButton::Left
            } else {
                CalcMouseButton::Right
            };
            state.with_handler(|h, ctx| h.on_pointer_up(bx, by, btn, ctx));
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            state.with_handler(|h, ctx| h.on_capture_lost(ctx));
            LRESULT(0)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let mut pt = POINT::default();
            unsafe {
                let _ = GetCursorPos(&mut pt);
            }
            let (ox, oy) = state.body_origin_screen();
            let (bx, by) = ((pt.x - ox) as f32, (pt.y - oy) as f32);
            let delta = ((wparam.0 >> 16) as u16 as i16) as f32 / 120.0;
            let (dx, dy) = if msg == WM_MOUSEHWHEEL {
                (delta, 0.0)
            } else {
                (0.0, delta)
            };
            state.with_handler(|h, ctx| h.on_wheel(bx, by, dx, dy, ctx));
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk_code = (wparam.0 & 0xFFFF) as u16;
            let handled = state.with_handler(|h, ctx| h.on_key_down(vk_code, ctx));
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_KEYUP => {
            let vk_code = (wparam.0 & 0xFFFF) as u16;
            state.with_handler(|h, ctx| h.on_key_up(vk_code, ctx));
            LRESULT(0)
        }
        WM_CHAR => {
            let code = wparam.0 as u32;
            let handled = char::from_u32(code)
                .is_some_and(|ch| state.with_handler(|h, ctx| h.on_char(ch, ctx)));
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }
        WM_ACTIVATE => {
            let focused = (wparam.0 & 0xFFFF) != WA_INACTIVE as usize;
            state.with_handler(|h, ctx| h.on_focus(focused, ctx));
            LRESULT(0)
        }
        WM_SYSCOMMAND => {
            let cmd = wparam.0 & 0xFFF0;
            if cmd == SC_MINIMIZE as usize {
                state.with_handler(|h, ctx| h.on_minimized(true, ctx));
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_SIZE => {
            match wparam.0 {
                SIZE_MINIMIZED_CODE => {
                    state.idle.minimized = true;
                    state.idle.set_animating(false, Instant::now());
                    state.release_dib_and_trim();
                    state.with_handler(|h, ctx| h.on_minimized(true, ctx));
                }
                SIZE_RESTORED_CODE if state.idle.minimized => {
                    state.idle.minimized = false;
                    state.full_redraw = true;
                    state.needs_present = true;
                    state.with_handler(|h, ctx| h.on_minimized(false, ctx));
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_ENTERSIZEMOVE => {
            state.idle.in_size_move = true;
            LRESULT(0)
        }
        WM_EXITSIZEMOVE => {
            state.idle.in_size_move = false;
            state.idle.note_activity(Instant::now());
            let mut rc = RECT::default();
            if unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rc) }
                .is_ok()
            {
                state.frame_pos = (rc.left, rc.top);
                state.handler.set_window_rect(state.body_screen_rect());
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            if new_dpi >= 48 {
                let new_scale = new_dpi as f32 / 96.0;
                state.handler.set_dpi_scale(new_scale);
                // SAFETY: `lparam` points to the Windows-suggested RECT for the new monitor.
                let suggested = unsafe { &*(lparam.0 as *const RECT) };
                state.frame_pos = (suggested.left, suggested.top);
                let (bw, bh) = state.handler.body_dip();
                state.frame_size = window_frame_size_px(bw, bh, new_scale);
                state.handler.set_window_rect(state.body_screen_rect());
                state.full_redraw = true;
                state.needs_present = true;
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        state.frame_pos.0,
                        state.frame_pos.1,
                        state.frame_size.0,
                        state.frame_size.1,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE | WM_SYSCOLORCHANGE => {
            state.with_handler(|h, ctx| h.on_settings_changed(ctx));
            LRESULT(0)
        }
        WM_CLOSE => {
            let allow = state.with_handler(|h, ctx| h.on_close_requested(ctx));
            if allow {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[inline]
fn cursor_to_body_px<H: CalcHostHandler>(state: &HostState<H>, lparam: LPARAM) -> (f32, f32) {
    let cx = (lparam.0 & 0xFFFF) as i16 as f32;
    let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    let margin = shadow_margin_px(state.handler.dpi_scale());
    (cx - margin, cy - margin)
}

/// Ensures unused imports warnings don't fire when reading window styles externally.
#[allow(dead_code)]
pub(crate) fn is_layered_window(hwnd: HWND) -> bool {
    // SAFETY: Pure style query.
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    (ex & WS_EX_LAYERED.0) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_size_includes_20_dip_shadow_at_all_dpis() {
        assert_eq!(window_frame_size_px(232.0, 378.0, 1.0), (272, 418));
        assert_eq!(window_frame_size_px(232.0, 378.0, 1.5), (408, 627));
        assert_eq!(window_frame_size_px(232.0, 378.0, 2.0), (544, 836));
        assert_eq!(window_frame_size_px(460.0, 378.0, 1.0), (500, 418));
    }

    #[test]
    fn integrated_shadow_is_clear_inside_body_and_soft_outside() {
        let body = RectF::new(20.0, 20.0, 232.0, 378.0);
        // Inside body must stay exactly zero.
        assert_eq!(integrated_shadow_alpha(136.0, 200.0, body, 26.0, 1.0, true, true), 0.0);
        // Directly beneath bottom edge casts stronger active shadow than inactive.
        let active = integrated_shadow_alpha(136.0, 404.0, body, 26.0, 1.0, true, true);
        let inactive = integrated_shadow_alpha(136.0, 404.0, body, 26.0, 1.0, false, true);
        assert!(active > inactive && active > 0.20, "active={active} inactive={inactive}");
        // Far edge fades cleanly toward zero.
        let far = integrated_shadow_alpha(136.0, 417.0, body, 26.0, 1.0, true, true);
        assert!(far < active, "far={far} active={active}");
    }

    #[test]
    fn dirty_bounds_unions_and_clamps_to_frame() {
        assert_eq!(compute_dirty_bounds(&[], 272, 418), None);
        let rects = [
            ScreenRect::new(-5, 10, 40, 20),
            ScreenRect::new(100, 200, 200, 300),
        ];
        let bounds = compute_dirty_bounds(&rects, 272, 418).unwrap();
        assert_eq!((bounds.left, bounds.top, bounds.right, bounds.bottom), (0, 10, 272, 418));
    }

    #[test]
    fn idle_memory_policy_drops_dib_after_2s_or_on_minimize_only() {
        let t0 = Instant::now();
        let mut policy = IdleMemoryPolicy::new(t0);
        policy.dib_alive = true;
        assert!(!policy.should_release_dib(t0 + Duration::from_millis(1900)));
        assert!(policy.should_release_dib(t0 + Duration::from_millis(2000)));
        assert!(policy.should_startup_trim(t0 + Duration::from_millis(500)));

        // Never drop mid-animation or mid-drag/resize.
        policy.set_animating(true, t0);
        assert!(!policy.should_release_dib(t0 + Duration::from_secs(10)));
        assert_eq!(policy.next_deadline(), None);
        policy.set_animating(false, t0 + Duration::from_secs(3));
        assert!(!policy.should_release_dib(t0 + Duration::from_secs(4)));
        assert!(policy.should_release_dib(t0 + Duration::from_secs(5)));

        // Minimize drops immediately even before 2 s elapse.
        policy.note_activity(t0 + Duration::from_secs(5));
        policy.minimized = true;
        assert!(policy.should_release_dib(t0 + Duration::from_secs(5)));
    }
}

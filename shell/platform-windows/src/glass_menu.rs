use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shell_core::{DockTheme, ScreenRect, TopBarItemId};
use tidal_glass::math::{
    ColorRgb, Spring1D, SpringParams, Vec2, sdf_continuous_rect_with_grad,
};
use tidal_glass::tidal_glass::{
    GlassShape, blend_premul_over, pack_premul_argb, render_squircle_mask_band,
};
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, SIZE, WAIT_FAILED, WAIT_OBJECT_0,
    WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, DEVMODEW, ENUM_CURRENT_SETTINGS,
    EnumDisplaySettingsW, GetDC, ReleaseDC, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread,
    GetThreadPriority, INFINITE, SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL, TIMER_ALL_ACCESS, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_MENU,
    VK_RETURN, VK_RIGHT, VK_SPACE, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetWindowDisplayAffinity, GetWindowLongPtrW, HWND_TOPMOST,
    IDC_ARROW, IsWindow, LoadCursorW, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    QS_ALLINPUT, RegisterClassExW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ACTIVATE,
    WM_CANCELMODE, WM_CAPTURECHANGED, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP,
    WM_SETTINGCHANGE, WM_SYSCOLORCHANGE, WM_SYSKEYDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::display_clock::DisplayClock;
use crate::dock_capture::CaptureSource;
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::logs::{self, Log};
use crate::menu_styler::{MenuPalette, SELECTION_OPACITY};
use crate::msg_wait::{Pump, pump_for_frame, wait_and_pump};
use crate::pointer_rest::{POINTER_REACH_DIP, PointerRest, is_modifier, pointer_at};
use crate::sonari::{menu_marks, profile_marks};
use crate::ui_text::{self, Align, TextStyle};
use crate::window::is_relevant_setting_change;
use mako_ui::sdf::GlyphCache;
use shell_ui::{MENU_SECTION_HEIGHT_DIPS, RectF};

#[path = "menu_glass_gpu.rs"]
pub(crate) mod gpu;
use gpu::{GlassText, MenuMaterial, MenuShader};

/// Outcome of a top-bar Liquid Glass popup menu supporting horizontal menu scrubbing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassMenuOutcome {
    Selected(u32),
    ScrubTo(TopBarItemId),
    NavigateHorizontal(i32),
    Dismissed,
    /// Nothing was chosen, and the front went to another window while it was up: `Alt+Tab`, a
    /// click elsewhere. One closed by a key gives the front to the window Windows picks next.
    LostFront,
}

pub(crate) fn prewarm_shader() {
    gpu::prewarm();
}

/// Asks a popup to close, as a click outside it would: posted by the Dock to the open top-bar
/// panel or menu when something opens in its place (`WPARAM` 0: a panel goes at once), or when
/// its own top-bar item is clicked again (1: it closes as it always does)
/// (`LayeredDockWindow::dismiss_popup`).
pub(crate) const WM_APP_DISMISS_POPUP: u32 = 0x8000 + 47;

/// Keeps the foreground inside Mako while one top-bar popup hands over to the next.
///
/// Scrubbing along the top bar closes the open menu or panel before the next one is shown. If
/// the closing popup simply hid, Windows would give the foreground back to the app behind for
/// those few milliseconds, and its title bar would flash active and inactive on every switch.
/// Call this just before hiding a popup whose caller hands the foreground back itself
/// (`GlassBackdropContext::hands_back_foreground`): it parks the foreground on a hidden window of
/// this thread, which the next popup then takes over, or the caller gives back to the app.
/// A popup that closes because an app was brought forward leaves that app there.
pub(crate) fn park_foreground_for_next_popup() {
    if !crate::tracker::Front::now().can_be_parked() {
        return;
    }
    thread_local! {
        static KEEPER: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
    }
    let hwnd = KEEPER.with(|keeper| {
        let existing = HWND(keeper.get() as *mut c_void);
        // SAFETY: Read-only validity check of a window this thread created.
        if !existing.is_invalid() && unsafe { IsWindow(Some(existing)) }.as_bool() {
            return Some(existing);
        }
        let hmodule = unsafe { GetModuleHandleW(None) }.ok()?;
        let class_name = w!("MakoShellPopupKeeper");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(popup_keeper_wnd_proc),
            hInstance: hmodule.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        // SAFETY: Registers (once; later calls fail harmlessly) and creates a never-shown,
        // zero-size tool window owned by this thread.
        let created = unsafe {
            RegisterClassExW(&wc);
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class_name,
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hmodule.into()),
                None,
            )
        }
        .ok()?;
        keeper.set(created.0 as isize);
        Some(created)
    });
    if let Some(hwnd) = hwnd {
        // SAFETY: Mako owns the foreground at this point (the popup being replaced has it), so
        // moving it to another Mako window is always allowed.
        let _ = unsafe { SetForegroundWindow(hwnd) };
    }
}

unsafe extern "system" fn popup_keeper_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Default handling for the hidden keeper window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

pub use shell_ui::glass_menu::{
    AnchorPlacement, CLOSE_FADE_DURATION, GlassMenuEntry, GlassMenuIcon, MENU_ITEM_HEIGHT_DIPS,
    OPEN_FADE_DURATION, close_fade_alpha, compute_menu_origin, concentric_menu_radii,
    open_fade_alpha,
};

/// Host-agnostic GPU/backdrop inputs for cross-process Tidal Glass popup menus.
///
/// Any Mako process (Dock, Finder, HUDs) can pass its own `DCompContext`, optional
/// `CaptureSource`, or optional `HostBackdrop` reference without coupling to the Dock.
#[derive(Default, Clone, Copy)]
pub struct GlassBackdropContext<'a> {
    pub dcomp_ctx: Option<&'a DCompContext>,
    pub capture_source: Option<&'a CaptureSource>,
    pub host_backdrop: Option<&'a HostBackdrop>,
    /// Draws the signature liquid teardrop bridge (`smin_poly` neck) during the open morph.
    /// Enable for liquid chrome surfaces (Dock, Top Bar); keep `false` for standard context menus.
    /// Only a popup placed above its anchor (the Dock) grows out of it; one placed below it (the
    /// top bar) fades in.
    pub liquid_droplet: bool,
    /// Uses the Dock's own clear glass even when the popup only fades in, so every popup of a
    /// liquid chrome surface (Dock, Top Bar) is carved from the same glass. `false` keeps the
    /// denser, paper-like frost of standard context menus.
    pub dock_material: bool,
    /// The caller hands the foreground back itself once the popup closes (the top bar does, as
    /// macOS menus never take it from the app). The popup then parks the foreground on a hidden
    /// Mako window as it hides, instead of letting Windows pass it to whichever window is next,
    /// which would flash that window active.
    pub hands_back_foreground: bool,
    /// Shows the popup at once, without its fade in: it replaces another popup of the same
    /// glass (scrubbing along the top bar), which macOS also swaps without a transition.
    pub instant_open: bool,
}

#[derive(Clone)]
struct RenderedLabel {
    width: usize,
    height: usize,
    /// Grayscale antialiased alpha mask (`0..=255`) rasterized once via `ui_text`.
    alpha: Vec<u8>,
}

/// Horizontal column metrics for a popup menu following Apple HIG:
/// leading checkmark (when any item is checked), leading icon (when any item has an icon),
/// label text, trailing shortcut, and trailing submenu chevron (when any submenu is present).
#[derive(Clone, Copy, Debug, PartialEq)]
struct MenuColumns {
    check_cx_offset: Option<f32>,
    icon_cx_offset: Option<f32>,
    text_x_offset: f32,
    left_col_w: i32,
    right_col_w: i32,
    shortcut_right_pad_dips: f32,
    chevron_cx_from_right: f32,
}

fn compute_menu_columns(
    inset: f32,
    scale: f32,
    any_checked: bool,
    any_icon: bool,
    any_submenu: bool,
) -> MenuColumns {
    let (check_cx_offset, icon_cx_offset, text_pad_dips) = match (any_checked, any_icon) {
        (false, false) => (None, None, 12.0),
        (true, false) => (Some(inset + 13.0 * scale), None, 26.0),
        (false, true) => (None, Some(inset + 15.0 * scale), 29.0),
        (true, true) => (
            Some(inset + 12.0 * scale),
            Some(inset + 28.0 * scale),
            42.0,
        ),
    };
    let text_x_offset = inset + text_pad_dips * scale;
    let left_col_w = inset as i32 + (text_pad_dips * scale).round() as i32;
    let shortcut_right_pad_dips = if any_submenu { 26.0 } else { 14.0 };
    let right_col_w = inset as i32 + (shortcut_right_pad_dips * scale).round() as i32;
    MenuColumns {
        check_cx_offset,
        icon_cx_offset,
        text_x_offset,
        left_col_w,
        right_col_w,
        shortcut_right_pad_dips,
        chevron_cx_from_right: inset + 13.0 * scale,
    }
}

struct MenuRowLayout {
    entry: GlassMenuEntry,
    y: i32,
    height: i32,
    label_mask: Option<RenderedLabel>,
    shortcut_mask: Option<RenderedLabel>,
    icon_mask: Option<RenderedLabel>,
}

struct ThreadPriorityGuard(i32);

impl ThreadPriorityGuard {
    fn boost_above_normal() -> Self {
        // SAFETY: Queries and raises current UI thread priority for jitter-free 120 Hz open morph.
        let prev = unsafe { GetThreadPriority(GetCurrentThread()) };
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
        Self(prev)
    }
}

impl Drop for ThreadPriorityGuard {
    fn drop(&mut self) {
        // SAFETY: Restores original UI thread priority on menu exit.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.0));
        }
    }
}

pub(crate) struct HighResTimer(HANDLE);

impl HighResTimer {
    pub(crate) fn new() -> Option<Self> {
        // SAFETY: Creates a sub-millisecond Windows high-resolution waitable timer freed in `Drop`.
        let h = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok()?;
        if h.is_invalid() { None } else { Some(Self(h)) }
    }

    pub(crate) fn arm(&self, dur: Duration) -> Option<HANDLE> {
        // Relative due time in negative 100-nanosecond intervals (minimum 100 us).
        let ticks = -((dur.as_nanos() / 100).max(1_000) as i64);
        // SAFETY: Valid timer handle and stack pointer to `i64` due time.
        unsafe { SetWaitableTimer(self.0, &ticks, 0, None, None, false) }
            .ok()
            .map(|()| self.0)
    }
}

impl Drop for HighResTimer {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes handle created by `CreateWaitableTimerExW`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

pub(crate) fn primary_refresh_period() -> Duration {
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: Queries primary display current refresh rate (e.g. 60, 120, 144, 240 Hz).
    let hz = if unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool()
        && dm.dmDisplayFrequency >= 30
        && dm.dmDisplayFrequency <= 480
    {
        dm.dmDisplayFrequency as u64
    } else {
        120
    };
    Duration::from_nanos(1_000_000_000 / hz)
}

use crate::gdi_dib::DibSurface;

/// A menu text size; glyphs come from the thread's shared text engine (`ui_text`).
struct OwnedFont(TextStyle);

impl OwnedFont {
    fn create_ui_font(pixel_height: i32) -> Option<Self> {
        Some(Self(TextStyle::new(
            false,
            pixel_height.max(12) as f32,
            1.0,
        )))
    }

    fn create_section_font(pixel_height: i32) -> Option<Self> {
        Some(Self(TextStyle::new(
            true,
            pixel_height.max(11) as f32,
            1.0,
        )))
    }
}

/// Rasterizes a UTF-8 label once into a crisp grayscale antialiased alpha mask (`0..=255`).
fn rasterize_label(font: &OwnedFont, text: &str, row_height: i32) -> Option<RenderedLabel> {
    if text.is_empty() {
        return None;
    }
    let w = (ui_text::measure(text, font.0).ceil() as i32 + 4).clamp(8, 380) as usize;
    let h = row_height.max(16) as usize;
    let mut pixels = vec![0u32; w * h];
    ui_text::draw_line(
        &mut pixels,
        (w, h),
        text,
        RectF::new(1.0, 0.0, w as f32 - 1.0, h as f32),
        font.0,
        Align::Left,
        0xFFFF_FFFF,
    );
    Some(RenderedLabel {
        width: w,
        height: h,
        alpha: pixels.iter().map(|&px| (px >> 24) as u8).collect(),
    })
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Smoothly blends an entire row's foreground color by its vertical overlap with the gliding
/// selection pill, avoiding harsh per-pixel half-black/half-white glyph slicing mid-transition.
#[inline]
fn row_hover_blend(
    row_top: f32,
    row_height: f32,
    hover_y: f32,
    hover_half_h: f32,
    hover_amount: f32,
) -> f32 {
    if hover_amount <= 0.001 || row_height <= 0.0 {
        return 0.0;
    }
    let overlap = ((row_top + row_height).min(hover_y + hover_half_h)
        - row_top.max(hover_y - hover_half_h))
    .max(0.0)
        / row_height;
    smoothstep(0.12, 0.88, overlap) * hover_amount.clamp(0.0, 1.0)
}

const MENU_BLUR_DIPS: f32 = 0.85;

enum MenuPresenter {
    Shader {
        shader: Box<MenuShader>,
        pixels: Vec<u32>,
    },
    Live {
        backdrop: Box<HostBackdrop>,
        pixels: Vec<u32>,
    },
    DComp {
        surface: DCompWindowSurface,
        pixels: Vec<u32>,
    },
    Layered(DibSurface),
}

struct MorphTiming {
    start: Option<Instant>,
    eighth: Option<Instant>,
    last: Option<Instant>,
    gaps_us: [u32; 128],
    gap_count: usize,
}

impl Default for MorphTiming {
    fn default() -> Self {
        Self {
            start: None,
            eighth: None,
            last: None,
            gaps_us: [0; 128],
            gap_count: 0,
        }
    }
}

impl MorphTiming {
    fn record(&mut self, frame: u32, now: Instant, first: u32) {
        if frame == first {
            self.start = Some(now);
            self.last = Some(now);
            return;
        }
        if frame > first
            && let Some(prev) = self.last
            && self.gap_count < self.gaps_us.len()
        {
            let gap = now
                .saturating_duration_since(prev)
                .as_micros()
                .min(u32::MAX as u128) as u32;
            self.gaps_us[self.gap_count] = gap;
            self.gap_count += 1;
        }
        if frame == first + 7 {
            self.eighth = Some(now);
        }
        self.last = Some(now);
    }

    fn rate(&self, end: Option<Instant>, intervals: u32) -> f64 {
        match (self.start, end) {
            (Some(start), Some(end)) if end > start => {
                intervals as f64 / (end - start).as_secs_f64()
            }
            _ => 0.0,
        }
    }

    fn first8_fps(&self) -> f64 {
        self.rate(self.eighth, 7)
    }

    fn fps(&self, frames: u32, first: u32) -> f64 {
        self.rate(self.last, frames.saturating_sub(first))
    }

    /// Returns `(p50_ms, p95_ms, p99_ms, max_ms, dropped_count)` across recorded frame intervals.
    fn pacing_stats(&self, drop_threshold_us: u32) -> (f64, f64, f64, f64, usize) {
        if self.gap_count == 0 {
            return (0.0, 0.0, 0.0, 0.0, 0);
        }
        let mut sorted = [0u32; 128];
        let n = self.gap_count;
        sorted[..n].copy_from_slice(&self.gaps_us[..n]);
        sorted[..n].sort_unstable();
        let at = |num: usize, den: usize| -> f64 {
            let idx = ((n - 1) * num / den).min(n - 1);
            sorted[idx] as f64 / 1000.0
        };
        let dropped = sorted[..n]
            .iter()
            .filter(|&&g| g > drop_threshold_us)
            .count();
        (
            at(50, 100),
            at(95, 100),
            at(99, 100),
            sorted[n - 1] as f64 / 1000.0,
            dropped,
        )
    }
}

struct GlassMenuRuntime {
    hwnd: HWND,
    window_rect: ScreenRect,
    capsule_x: f32,
    capsule_y: f32,
    capsule_w: f32,
    capsule_h: f32,
    liquid_droplet: bool,
    /// The Dock's clear glass instead of the standard menu frost (`GlassBackdropContext`).
    dock_material: bool,
    is_child_submenu: bool,
    columns: MenuColumns,
    corner_radius: f32,
    inset: f32,
    pill_radius: f32,
    scale: f32,
    rows: Vec<MenuRowLayout>,
    check_mask: RenderedLabel,
    submenu_mask: RenderedLabel,
    hovered_row: Option<usize>,
    pressed_row: Option<usize>,
    /// True once the popup itself has received a `WM_LBUTTONDOWN` inside its capsule, so a
    /// stray `WM_LBUTTONUP` from the trigger button that opened the menu cannot dismiss it.
    saw_lbutton_down: bool,
    hover_y: Spring1D,
    hover_alpha: Spring1D,
    backdrop_pending: bool,
    glass_mask: Vec<u32>,
    palette: MenuPalette,
    /// Its labels: as the theme has them, or as what is behind clear glass asks.
    text: GlassText,
    theme: DockTheme,
    dock_origin_x: f32,
    dock_lip_y: f32,
    /// Subtle droplet-from-Dock open springs + fast minimal fade-out close state.
    morph: DropletSprings,
    morph_elapsed: f32,
    morph_settled: bool,
    closing: bool,
    lost_front: bool,
    close_elapsed: f32,
    close_start_w: f32,
    close_start_h: f32,
    close_start_cx: f32,
    close_start_bottom: f32,
    close_start_radius: f32,
    overlay_is_empty: bool,
    overlay_dirty: bool,
    live_mask_uploaded: bool,
    last_tick: Instant,
    frame_period_us: u32,
    /// Real FPS / frame-pacing telemetry (`p50/p95/p99/dropped`) recorded separately for open & close.
    open_prep_us: u64,
    morph_timing: MorphTiming,
    close_timing: MorphTiming,
    first_timed_frame: u32,
    morph_frames: u32,
    close_frames: u32,
    first_live_opening_frame: Option<u32>,
    morph_us_sum: u64,
    morph_us_max: u64,
    hover_frames: u32,
    hover_us_sum: u64,
    animating: bool,
    base_glass: Vec<u32>,
    presenter: MenuPresenter,
    selected_id: Option<u32>,
    /// Cascading hover-to-open submenu state (parent retains capture & focus).
    active_submenu: Option<Box<GlassMenuRuntime>>,
    submenu_waitable: Option<HANDLE>,
    submenu_owner_row: Option<usize>,
    submenu_kb_focus: bool,
    /// Whether the mouse has a say: not while it lies where it was when the menu opened, or when a
    /// key was typed.
    pointer: PointerRest,
    pending_submenu_open: Option<(usize, Instant)>,
    pending_submenu_close_at: Option<Instant>,
    scrub_targets: Vec<crate::menu_bar_window::BarScrubTarget>,
    scrub_current: Option<TopBarItemId>,
    scrub_switch: Option<TopBarItemId>,
    nav_horizontal: Option<i32>,
    done: Arc<AtomicBool>,
}
/// The longest a menu waits for the driver to have its glass ready. Only in the first seconds after
/// Mako is installed is it not (`gpu::warm_within`): a menu asked for then comes at once on Windows'
/// own blur, rather than seconds later on the glass.
const GLASS_READY_WITHIN: Duration = Duration::from_millis(250);
/// The longest a menu waits, before it is shown, for what is behind it, where the capture starts
/// with it. It comes in some 25 ms, but for the first on a display whose wallpaper has to be read.
pub(crate) const FIRST_BACKDROP: Duration = Duration::from_millis(250);
const SUBMENU_HOVER_OPEN_DELAY: Duration = Duration::from_millis(110);
const SUBMENU_GRACE_CLOSE_DELAY: Duration = Duration::from_millis(145);

impl GlassMenuRuntime {
    fn update_theme(&mut self, theme: &DockTheme) {
        self.theme = theme.clone();
        self.palette = MenuPalette::for_dock_theme(theme);
        self.text = gpu::GlassText {
            busy: self.text.busy,
            ..gpu::GlassText::of_theme(theme)
        };
        self.base_glass.clear();
        self.overlay_dirty = true;
        self.animating = true;
        if let MenuPresenter::Live { backdrop, .. } = &mut self.presenter {
            let blur = menu_backdrop_blur(theme, self.liquid_droplet, self.scale);
            let tint = if self.liquid_droplet {
                self.palette.tint
            } else {
                plain_menu_tint(theme)
            };
            let (tint, tone_curve) = self.palette.plain(theme, tint);
            let _ = backdrop.set_menu_theme(
                theme.mode,
                tint,
                blur,
                theme.glass.saturation_boost,
                tone_curve,
            );
        }
        if let Some(child) = &mut self.active_submenu {
            child.update_theme(theme);
        }
    }

    fn capsule_screen_rect(&self) -> ScreenRect {
        ScreenRect::new(
            self.window_rect.x + self.capsule_x.round() as i32,
            self.window_rect.y + self.capsule_y.round() as i32,
            self.capsule_w.round() as i32,
            self.capsule_h.round() as i32,
        )
    }

    fn shader_capture_source(&self) -> Option<CaptureSource> {
        match &self.presenter {
            MenuPresenter::Shader { shader, .. } => shader.capture_source(),
            _ => None,
        }
    }

    fn is_in_submenu_bridge(&self, sx: i32, sy: i32) -> bool {
        let Some(ref child) = self.active_submenu else {
            return false;
        };
        if child.closing {
            return false;
        }
        let p_cap = self.capsule_screen_rect();
        let c_cap = child.capsule_screen_rect();
        let (gap_x0, gap_x1) = if c_cap.x >= p_cap.right() {
            (p_cap.right() - 2, c_cap.x + 2)
        } else if p_cap.x >= c_cap.right() {
            (c_cap.right() - 2, p_cap.x + 2)
        } else {
            return false;
        };
        let top = p_cap.y.min(c_cap.y);
        let bottom = p_cap.bottom().max(c_cap.bottom());
        sx >= gap_x0 && sx <= gap_x1 && sy >= top && sy <= bottom
    }

    fn begin_close_child(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.close_elapsed = 0.0;
        self.close_start_w = self.capsule_w;
        self.close_start_h = self.capsule_h;
        self.close_start_cx = self.capsule_x + self.capsule_w * 0.5;
        self.close_start_bottom = self.capsule_y + self.capsule_h;
        self.close_start_radius = self.corner_radius;
        self.last_tick = Instant::now();
        self.animating = true;
        self.hover_alpha.set_target(0.0);
    }

    fn begin_close(&mut self) {
        if let Some(child) = self.active_submenu.as_mut() {
            child.begin_close_child();
        }
        self.pending_submenu_open = None;
        self.pending_submenu_close_at = None;
        if self.closing {
            return;
        }
        let base_bottom = self.capsule_y + self.capsule_h;
        let final_cx = self.capsule_x + self.capsule_w * 0.5;
        if self.liquid_droplet {
            let snapshot = compute_liquid_morph_frame(LiquidMorphInput {
                settled: self.morph_settled,
                elapsed: self.morph_elapsed,
                lift: self.morph.lift.value,
                morph_w: self.morph.w.value,
                morph_h: self.morph.h.value,
                final_cx,
                base_bottom,
                capsule_w: self.capsule_w,
                capsule_h: self.capsule_h,
                corner_radius: self.corner_radius,
                dock_origin_x: self.dock_origin_x,
                dock_lip_y: self.dock_lip_y,
                scale: self.scale,
            });
            self.close_start_w = snapshot.body.half_size.x * 2.0;
            self.close_start_h = snapshot.body.half_size.y * 2.0;
            self.close_start_cx = snapshot.body.center.x;
            self.close_start_bottom = snapshot.body.center.y + snapshot.body.half_size.y;
            self.close_start_radius = snapshot.body.corner_radius;
        } else {
            self.close_start_w = self.capsule_w;
            self.close_start_h = self.capsule_h;
            self.close_start_cx = final_cx;
            self.close_start_bottom = base_bottom;
            self.close_start_radius = self.corner_radius;
        }
        self.closing = true;
        self.close_elapsed = 0.0;
        self.last_tick = Instant::now();
        self.animating = true;
        self.hover_alpha.set_target(0.0);
        if !self.is_child_submenu {
            // SAFETY: Release mouse capture immediately so outside clicks interact with other windows
            // without waiting for the brief fade-out to complete.
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    fn destroy_child_submenu_now(&mut self) {
        if let Some(child) = self.active_submenu.take() {
            let child_hwnd = child.hwnd;
            // SAFETY: Hide & drop child DComp/shader resources BEFORE destroying its HWND so
            // shared CaptureSource slot 1 is cleanly released.
            unsafe {
                let _ = ShowWindow(child_hwnd, SW_HIDE);
            }
            drop(child);
            unsafe {
                let _ = DestroyWindow(child_hwnd);
            }
        }
        self.submenu_waitable = None;
        self.submenu_owner_row = None;
        self.submenu_kb_focus = false;
        self.pending_submenu_close_at = None;
    }

    fn next_submenu_timer_deadline(&self) -> Option<Instant> {
        match (self.pending_submenu_open, self.pending_submenu_close_at) {
            (Some((_, a)), Some(b)) => Some(a.min(b)),
            (Some((_, a)), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }
    }

    fn hit_row(&self, lx: i32, ly: i32) -> Option<usize> {
        let pad_x = self.inset.round() as i32;
        let left = self.capsule_x.round() as i32 + pad_x;
        let right = (self.capsule_x + self.capsule_w).round() as i32 - pad_x;
        if lx < left || lx >= right {
            return None;
        }
        for (idx, row) in self.rows.iter().enumerate() {
            if row.entry.is_interactive() && ly >= row.y && ly < row.y + row.height {
                return Some(idx);
            }
        }
        None
    }

    fn is_over_separator(&self, lx: i32, ly: i32) -> bool {
        let pad_x = self.inset.round() as i32;
        let left = self.capsule_x.round() as i32 + pad_x;
        let right = (self.capsule_x + self.capsule_w).round() as i32 - pad_x;
        if lx < left || lx >= right {
            return false;
        }
        self.rows.iter().any(|row| {
            matches!(
                row.entry,
                GlassMenuEntry::Separator | GlassMenuEntry::Section { .. }
            ) && ly >= row.y
                && ly < row.y + row.height
        })
    }

    fn is_inside_capsule(&self, lx: i32, ly: i32) -> bool {
        let fx = lx as f32;
        let fy = ly as f32;
        fx >= self.capsule_x
            && fx <= self.capsule_x + self.capsule_w
            && fy >= self.capsule_y
            && fy <= self.capsule_y + self.capsule_h
    }

    fn set_hovered_row(&mut self, next: Option<usize>) {
        if self.hovered_row != next {
            self.hovered_row = next;
            if let Some(row) = next.map(|index| &self.rows[index]) {
                let middle = row.y as f32 + row.height as f32 * 0.5;
                if self.hover_alpha.value < 0.015 {
                    self.hover_y = Spring1D::new(middle);
                }
                self.hover_y.set_target(middle);
                self.hover_alpha.set_target(1.0);
            } else {
                self.hover_alpha.set_target(0.0);
            }
            self.overlay_dirty = true;
            self.animating = true;
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let next = step_interactive_row(
            self.rows.iter().map(|r| &r.entry),
            self.hovered_row,
            delta,
        );
        if let Some(idx) = next {
            self.set_hovered_row(Some(idx));
        }
    }

    fn select_edge(&mut self, first: bool) {
        if let Some(idx) = edge_interactive_row(self.rows.iter().map(|r| &r.entry), first) {
            self.set_hovered_row(Some(idx));
        }
    }

    fn type_ahead(&mut self, ch: char) -> bool {
        if let Some(idx) =
            type_ahead_row(self.rows.iter().map(|r| &r.entry), self.hovered_row, ch)
        {
            self.set_hovered_row(Some(idx));
            true
        } else {
            false
        }
    }

    fn step_and_present(&mut self, frame_period: Option<Duration>, vsync: bool) -> bool {
        let now = Instant::now();
        let dt = frame_period
            .unwrap_or(now - self.last_tick)
            .as_secs_f32()
            .clamp(0.002, 0.025);
        self.last_tick = now;

        let is_closing = self.closing;
        let was_opening = !is_closing && !self.morph_settled;
        let close_duration = if self.liquid_droplet {
            CLOSE_MORPH_DURATION
        } else {
            CLOSE_FADE_DURATION
        };
        let mut moving = false;
        if is_closing {
            self.close_elapsed += dt;
            if self.close_elapsed >= close_duration {
                self.close_elapsed = close_duration;
                self.done.store(true, Ordering::Release);
            } else {
                moving = true;
            }
        } else if !self.morph_settled {
            self.morph_elapsed += dt;
            if !self.liquid_droplet {
                if self.morph_elapsed >= OPEN_FADE_DURATION {
                    self.morph_elapsed = OPEN_FADE_DURATION;
                    self.morph_settled = true;
                } else {
                    moving = true;
                }
            } else {
                if self
                    .morph
                    .step(dt, self.morph_elapsed, self.capsule_w, self.capsule_h)
                {
                    self.morph_settled = true;
                } else {
                    moving = true;
                }
            }
        }

        const HOVER: SpringParams = SpringParams {
            stiffness: 880.0,
            damping: 58.0,
        };
        if !is_closing {
            let prev_ha = self.hover_alpha.value;
            let prev_hy = self.hover_y.value;
            self.hover_alpha.step(dt, HOVER);
            self.hover_y.step(dt, HOVER);
            let hover_moving = !self.hover_alpha.is_settled()
                || (self.hover_alpha.value > 0.01 && !self.hover_y.is_settled());
            if hover_moving
                || (self.hover_alpha.value - prev_ha).abs() > 1e-4
                || (self.hover_y.value - prev_hy).abs() > 1e-2
            {
                self.overlay_dirty = true;
            }
            moving |= hover_moving;
        }

        let t_render = Instant::now();
        moving |= self.render_and_present(vsync);
        let frame_us = t_render.elapsed().as_micros() as u64;
        if is_closing {
            self.close_frames += 1;
            self.close_timing.record(self.close_frames, now, 1);
        } else if was_opening {
            self.morph_frames += 1;
            if self.first_live_opening_frame.is_none()
                && matches!(&self.presenter, MenuPresenter::Shader { shader, .. } if shader.live)
            {
                self.first_live_opening_frame = Some(self.morph_frames);
            }
            self.morph_timing
                .record(self.morph_frames, now, self.first_timed_frame);
            self.morph_us_sum += frame_us;
            self.morph_us_max = self.morph_us_max.max(frame_us);
        } else {
            self.hover_frames += 1;
            self.hover_us_sum += frame_us;
        }

        self.animating = moving;
        moving
    }

    fn log_telemetry(&self) {
        if self.morph_frames < 4 && self.hover_frames < 4 {
            return;
        }
        let morph_fps = self
            .morph_timing
            .fps(self.morph_frames, self.first_timed_frame);
        let first8_fps = self.morph_timing.first8_fps();
        let drop_thresh = self.frame_period_us.saturating_mul(3) / 2;
        let (p50, p95, p99, max_gap, dropped) = self.morph_timing.pacing_stats(drop_thresh);
        let close_fps = self.close_timing.fps(self.close_frames, 1);
        let prep_ms = self.open_prep_us as f64 / 1000.0;
        let morph_avg = if self.morph_frames > 0 {
            self.morph_us_sum as f64 / self.morph_frames as f64 / 1000.0
        } else {
            0.0
        };
        let morph_max = self.morph_us_max as f64 / 1000.0;
        let hover_avg = if self.hover_frames > 0 {
            self.hover_us_sum as f64 / self.hover_frames as f64 / 1000.0
        } else {
            0.0
        };
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let host_backdrop = matches!(self.presenter, MenuPresenter::Live { .. });
        let (hlsl, live, backdrop_presents) = match &self.presenter {
            MenuPresenter::Shader { shader, .. } => (true, shader.live, shader.backdrop_presents),
            _ => (false, host_backdrop, 0),
        };
        let is_dcomp = !matches!(self.presenter, MenuPresenter::Layered(_));
        let line = format!(
            "[{ts}] menu_telemetry: dcomp={is_dcomp} host_backdrop={host_backdrop} hlsl={hlsl} live={live} backdrop_presents={backdrop_presents} prep={prep_ms:.2}ms first8_fps={first8_fps:.1} open_fps={morph_fps:.1} p50={p50:.2}ms p95={p95:.2}ms p99={p99:.2}ms max_gap={max_gap:.2}ms dropped={dropped} work_avg={morph_avg:.2}ms work_max={morph_max:.2}ms open_frames={} close_frames={} close_fps={close_fps:.1} hover_frames={} hover_avg={hover_avg:.2}ms first_live_opening_frame={}\n",
            self.morph_frames,
            self.close_frames,
            self.hover_frames,
            self.first_live_opening_frame.unwrap_or(0)
        );
        logs::write(Log::Shell, line);
    }

    /// Updates the optical silhouette, selection and premultiplied foreground.
    fn render_and_present(&mut self, vsync: bool) -> bool {
        self.backdrop_pending = false;
        if let MenuPresenter::Shader { shader, .. } = &mut self.presenter {
            let half = [self.capsule_w * 0.5, self.capsule_h * 0.5];
            let area = [
                self.capsule_x + half[0],
                self.capsule_y + half[1],
                half[0],
                half[1],
            ];
            let text = shader.text_over(area, &self.theme);
            let was = std::mem::replace(&mut self.text, text);
            if was.shade != text.shade {
                self.palette.set_light_text(text.shade);
                self.base_glass.clear();
                self.overlay_dirty = true;
            }
        }
        let follows = self.text.moving && !self.closing;
        let w = self.window_rect.width as usize;
        let h = self.window_rect.height as usize;
        let base_bottom = self.capsule_y + self.capsule_h;
        let cx = self.capsule_x + self.capsule_w * 0.5;
        let has_shader = matches!(self.presenter, MenuPresenter::Shader { .. });
        let is_live_backdrop = matches!(self.presenter, MenuPresenter::Live { .. });
        let fallback_tint = (!has_shader && !is_live_backdrop).then(|| {
            let [r, g, b, _] = self.palette.tint;
            [r, g, b, self.palette.fallback_opacity]
        });

        let morph = if !self.liquid_droplet {
            let cy = self.capsule_y + self.capsule_h * 0.5;
            let alpha = if self.closing {
                close_fade_alpha(self.close_elapsed)
            } else if self.morph_settled {
                1.0
            } else {
                open_fade_alpha(self.morph_elapsed)
            };
            compute_fade_morph_frame(
                cx,
                cy,
                self.capsule_w,
                self.capsule_h,
                self.corner_radius,
                alpha,
            )
        } else if self.closing {
            compute_close_morph_frame(CloseMorphInput {
                close_t: (self.close_elapsed / CLOSE_MORPH_DURATION).clamp(0.0, 1.0),
                start_w: self.close_start_w,
                start_h: self.close_start_h,
                start_cx: self.close_start_cx,
                start_bottom: self.close_start_bottom,
                start_radius: self.close_start_radius,
                scale: self.scale,
            })
        } else {
            compute_liquid_morph_frame(LiquidMorphInput {
                settled: self.morph_settled,
                elapsed: self.morph_elapsed,
                lift: self.morph.lift.value,
                morph_w: self.morph.w.value,
                morph_h: self.morph.h.value,
                final_cx: cx,
                base_bottom,
                capsule_w: self.capsule_w,
                capsule_h: self.capsule_h,
                corner_radius: self.corner_radius,
                dock_origin_x: self.dock_origin_x,
                dock_lip_y: self.dock_lip_y,
                scale: self.scale,
            })
        };
        let main_drop = morph.body;
        let (meniscus, mut morph_fx, bead) = (morph.meniscus, morph.morph_fx, morph.bead);
        if self.dock_material {
            morph_fx[3] = 0.0;
        }
        let fade_alpha = morph_fx[0].clamp(0.0, 1.0);
        let cur_cx = main_drop.center.x;
        let cur_w = main_drop.half_size.x * 2.0;
        let cur_h = main_drop.half_size.y * 2.0;
        let cur_bottom = main_drop.center.y + main_drop.half_size.y;
        let bloom = morph.bloom;

        // GPU fast path for `HostBackdrop` (Finder menus & submenus): once the static squircle
        // mask and chrome/labels are uploaded on Frame 0, fade-in and fade-out ONLY animate the
        // compositor visual's hardware opacity (0.01 ms/frame, ZERO CPU blits, ZERO uploads!).
        if is_live_backdrop
            && !self.liquid_droplet
            && self.live_mask_uploaded
            && (self.closing || !self.overlay_dirty)
        {
            if let MenuPresenter::Live { backdrop, .. } = &mut self.presenter {
                let _ = backdrop.set_opacity(fade_alpha);
            }
            return false;
        }

        // GPU fast path for closing OR steady-geometry fade-in when foreground is already uploaded:
        // `menu_glass.hlsl` fades `top *= coverage * open_alpha` in lockstep — zero CPU pixel work
        // and zero 258 KB `UpdateSubresource` uploads!
        let gpu_fade_only = has_shader
            && (self.closing
                || (!self.liquid_droplet && !self.overlay_is_empty && !self.overlay_dirty));
        if gpu_fade_only {
            let hover_shape = [
                cur_cx,
                self.hover_y.value,
                (cur_w - self.inset * 2.0).max(8.0) * 0.5,
                self.pill_radius,
            ];
            let hover_amount = self.hover_alpha.value.clamp(0.0, 1.0) * fade_alpha;
            if let MenuPresenter::Shader { shader, .. } = &mut self.presenter {
                let material = MenuMaterial::new(
                    main_drop,
                    meniscus,
                    morph_fx,
                    bead,
                    hover_shape,
                    [self.pill_radius, hover_amount],
                    self.scale,
                    &self.theme,
                    &self.palette,
                )
                .with_text(self.text, &self.theme);
                return matches!(shader.present(None, material, vsync), Ok(false)) || follows;
            }
        }

        let dst = match &mut self.presenter {
            MenuPresenter::Shader { pixels, .. }
            | MenuPresenter::Live { pixels, .. }
            | MenuPresenter::DComp { pixels, .. } => pixels.as_mut_slice(),
            MenuPresenter::Layered(dib) => dib.pixels_mut(),
        };

        // On the GPU shader path, `menu_glass.hlsl` clips `top *= coverage` using exact subpixel
        // AA SDF — skip the 64k-pixel CPU `render_squircle_mask_band` completely!
        // On `HostBackdrop` fade menus, rasterize the static full-opacity squircle mask ONCE and
        // let hardware `ContainerVisual::SetOpacity` drive fade-in & fade-out smoothly.
        let need_mask_update = if has_shader {
            false
        } else if is_live_backdrop && !self.liquid_droplet {
            !self.live_mask_uploaded
        } else {
            !self.morph_settled || self.base_glass.is_empty() || self.closing
        };
        if need_mask_update {
            render_squircle_mask_band(&mut self.glass_mask, w, h, main_drop);
            if !is_live_backdrop && !self.liquid_droplet && fade_alpha < 0.999 {
                let scale_a = (fade_alpha * 256.0 + 0.5) as u32;
                for px in &mut self.glass_mask {
                    let a = ((*px >> 24) * scale_a) >> 8;
                    *px = (a << 24) | (a << 16) | (a << 8) | a;
                }
            }
        }

        let pill_w = (cur_w - self.inset * 2.0).max(8.0);
        let check_x_final = self
            .columns
            .check_cx_offset
            .map(|off| self.capsule_x + off);
        let icon_x_final = self.columns.icon_cx_offset.map(|off| self.capsule_x + off);
        let text_x_final = self.capsule_x + self.columns.text_x_offset;
        let chevron_x_final =
            self.capsule_x + self.capsule_w - self.columns.chevron_cx_from_right;

        let clip_to_glass = (!has_shader && self.liquid_droplet && !self.morph_settled)
            .then_some(self.glass_mask.as_slice());
        let scale_h = (cur_h / self.capsule_h.max(1.0)).clamp(0.10, 1.15);
        let scale_w = (cur_w / self.capsule_w.max(1.0)).clamp(0.15, 1.15);
        let x_spread = if self.morph_settled || !self.liquid_droplet {
            1.0
        } else {
            0.70 + 0.30 * scale_w
        };

        let row_position = |middle: f32| {
            if !self.liquid_droplet {
                // Standard Finder / submenu pure fade: keep rows rock-steady at final coordinates;
                // GPU (`Shader` or `HostBackdrop` visual opacity) fades the entire menu cleanly.
                let alpha = if has_shader || is_live_backdrop {
                    1.0
                } else {
                    fade_alpha
                };
                return (alpha, middle);
            }
            if self.morph_settled {
                return (1.0, middle);
            }
            let distance = (base_bottom - middle).max(0.0);
            let fraction = (distance / self.capsule_h.max(1.0)).clamp(0.0, 1.0);
            let delay = fraction * 0.14;
            // Content crystallizes smoothly bottom-to-top once the rising droplet opens past 28%.
            let alpha = smoothstep(0.28 + delay, 0.74 + delay, bloom);
            let mapped = cur_bottom - distance * (0.28 + 0.72 * scale_h);
            (
                alpha,
                mapped + (1.0 - alpha) * (7.0 + 6.0 * fraction) * self.scale,
            )
        };
        let (hover_reveal, hover_y) = row_position(self.hover_y.value);
        let hover_amount = self.hover_alpha.value.clamp(0.0, 1.0) * hover_reveal;
        let hover_half_h = self.pill_radius;
        let hover_radius = hover_half_h.min(pill_w * 0.5);
        let hover_shape = [cur_cx, hover_y, pill_w * 0.5, hover_half_h];

        let any_row_visible = self.morph_settled
            || !self.liquid_droplet
            || self
                .rows
                .iter()
                .any(|row| row_position(row.y as f32 + row.height as f32 * 0.5).0 > 0.02);

        let mut upload_overlay = true;
        if has_shader {
            if any_row_visible {
                dst.fill(0);
                self.overlay_is_empty = false;
                self.overlay_dirty = false;
            } else if !self.overlay_is_empty {
                dst.fill(0);
                self.overlay_is_empty = true;
                self.overlay_dirty = false;
            } else {
                // Overlay texture on GPU is already 100% transparent — skip 258 KB memset + upload!
                upload_overlay = false;
            }
        } else if is_live_backdrop && !self.liquid_droplet {
            if self.base_glass.is_empty() {
                draw_live_menu_chrome(dst, (w, h), main_drop, self.scale, &self.theme);
                self.base_glass.extend_from_slice(dst);
            } else {
                dst.copy_from_slice(&self.base_glass);
            }
            self.overlay_dirty = false;
        } else if self.morph_settled && !self.closing && !self.base_glass.is_empty() {
            dst.copy_from_slice(&self.base_glass);
        } else {
            let scaled_tint = fallback_tint.map(|[r, g, b, op]| [r, g, b, op * fade_alpha]);
            draw_fallback_glass(
                &self.glass_mask,
                dst,
                (w, h),
                scaled_tint,
                self.theme.glass.rim_light_intensity,
            );
            if self.morph_settled && !self.closing && self.base_glass.is_empty() {
                self.base_glass.extend_from_slice(dst);
            }
        }

        if !has_shader && hover_amount > 0.001 {
            draw_selection(
                dst,
                (w, h),
                [
                    cur_cx - pill_w * 0.5,
                    hover_y - hover_half_h,
                    pill_w,
                    hover_half_h * 2.0,
                ],
                hover_radius,
                hover_amount,
                self.palette.accent,
                clip_to_glass,
            );
        }

        if any_row_visible {
            for row in &self.rows {
                let half_h = row.height as f32 * 0.5;
                let (row_alpha, middle) = row_position(row.y as f32 + half_h);
                let live_y_f = middle - half_h;
                if row_alpha <= 0.02 {
                    continue;
                }
                let live_y = live_y_f.round() as i32;
                let live_text_x =
                    (cur_cx + (text_x_final - cx) * x_spread).round().max(0.0) as usize;
                match &row.entry {
                    GlassMenuEntry::Section { .. } => {
                        if let Some(ref mask) = row.label_mask {
                            let ty = live_y.max(0) as usize;
                            blit_text_mask(
                                dst,
                                w,
                                h,
                                mask,
                                live_text_x,
                                ty,
                                self.palette.text,
                                0.55 * row_alpha,
                                clip_to_glass,
                            );
                        }
                    }
                    GlassMenuEntry::Separator => {
                        let sy = live_y + row.height / 2;
                        if sy >= 0 && (sy as usize) < h {
                            let half_sep =
                                (self.capsule_w * 0.5 - 12.0 * self.scale).max(4.0) * x_spread;
                            let sx0 = (cur_cx - half_sep).round().max(0.0) as usize;
                            let sx1 = ((cur_cx + half_sep).round() as usize).min(w);
                            let px = pack_premul_argb(self.palette.text, 0.16 * row_alpha);
                            let row_start = sy as usize * w;
                            for index in row_start + sx0..row_start + sx1 {
                                if clip_to_glass.is_none_or(|mask| mask[index] >> 24 >= 190) {
                                    dst[index] = blend_premul_over(dst[index], px);
                                }
                            }
                        }
                    }
                    GlassMenuEntry::Item {
                        checked,
                        destructive,
                        enabled,
                        ..
                    } => {
                        let white_t = if *enabled {
                            row_hover_blend(
                                live_y_f,
                                row.height as f32,
                                hover_y,
                                hover_half_h,
                                hover_amount,
                            )
                        } else {
                            0.0
                        };
                        let item_alpha = if *enabled {
                            row_alpha
                        } else {
                            row_alpha * 0.40
                        };
                        let base_col = if *destructive {
                            self.palette.destructive
                        } else {
                            self.palette.text
                        };
                        let fg_col = base_col.lerp(ColorRgb::WHITE, white_t);

                        if *checked
                            && let Some(check_final) = check_x_final
                        {
                            let live_check_cx = cur_cx + (check_final - cx) * x_spread;
                            let ch_x = (live_check_cx - self.check_mask.width as f32 * 0.5)
                                .round()
                                .max(0.0) as usize;
                            let ch_y = (live_y_f
                                + (row.height as f32 - self.check_mask.height as f32) * 0.5)
                                .round()
                                .max(0.0) as usize;
                            blit_text_mask(
                                dst,
                                w,
                                h,
                                &self.check_mask,
                                ch_x,
                                ch_y,
                                fg_col,
                                0.95 * item_alpha,
                                clip_to_glass,
                            );
                        }

                        if let Some(ref imask) = row.icon_mask
                            && let Some(icon_final) = icon_x_final
                        {
                            let live_icon_cx = cur_cx + (icon_final - cx) * x_spread;
                            let ix =
                                (live_icon_cx - imask.width as f32 * 0.5).round().max(0.0) as usize;
                            let iy = (live_y_f + (row.height as f32 - imask.height as f32) * 0.5)
                                .round()
                                .max(0.0) as usize;
                            blit_text_mask(
                                dst,
                                w,
                                h,
                                imask,
                                ix,
                                iy,
                                fg_col,
                                item_alpha,
                                clip_to_glass,
                            );
                        }

                        if let Some(ref mask) = row.label_mask {
                            let ty = live_y.max(0) as usize;
                            blit_text_mask(
                                dst,
                                w,
                                h,
                                mask,
                                live_text_x,
                                ty,
                                fg_col,
                                item_alpha,
                                clip_to_glass,
                            );
                        }

                        if let Some(ref sc_mask) = row.shortcut_mask {
                            let sc_right_pad = self.columns.shortcut_right_pad_dips;
                            let sc_right_final = self.capsule_x + self.capsule_w
                                - self.inset
                                - sc_right_pad * self.scale;
                            let live_sc_x = (cur_cx
                                + (sc_right_final - sc_mask.width as f32 - cx) * x_spread)
                                .round()
                                .max(0.0) as usize;
                            let ty = live_y.max(0) as usize;
                            blit_text_mask(
                                dst,
                                w,
                                h,
                                sc_mask,
                                live_sc_x,
                                ty,
                                fg_col,
                                (0.68 + 0.22 * white_t) * item_alpha,
                                clip_to_glass,
                            );
                        }
                    }
                    GlassMenuEntry::Submenu { .. } => {
                        let white_t = row_hover_blend(
                            live_y_f,
                            row.height as f32,
                            hover_y,
                            hover_half_h,
                            hover_amount,
                        );
                        let fg_col = self.palette.text.lerp(ColorRgb::WHITE, white_t);
                        let live_chevron_cx = cur_cx + (chevron_x_final - cx) * x_spread;

                        if let Some(ref imask) = row.icon_mask
                            && let Some(icon_final) = icon_x_final
                        {
                            let live_icon_cx = cur_cx + (icon_final - cx) * x_spread;
                            let ix =
                                (live_icon_cx - imask.width as f32 * 0.5).round().max(0.0) as usize;
                            let iy = (live_y_f + (row.height as f32 - imask.height as f32) * 0.5)
                                .round()
                                .max(0.0) as usize;
                            blit_text_mask(
                                dst,
                                w,
                                h,
                                imask,
                                ix,
                                iy,
                                fg_col,
                                row_alpha,
                                clip_to_glass,
                            );
                        }

                        if let Some(ref mask) = row.label_mask {
                            let ty = live_y.max(0) as usize;
                            blit_text_mask(
                                dst,
                                w,
                                h,
                                mask,
                                live_text_x,
                                ty,
                                fg_col,
                                row_alpha,
                                clip_to_glass,
                            );
                        }

                        let chev_x = (live_chevron_cx - self.submenu_mask.width as f32 * 0.5)
                            .round()
                            .max(0.0) as usize;
                        let chev_y = (live_y_f
                            + (row.height as f32 - self.submenu_mask.height as f32) * 0.5)
                            .round()
                            .max(0.0) as usize;
                        blit_text_mask(
                            dst,
                            w,
                            h,
                            &self.submenu_mask,
                            chev_x,
                            chev_y,
                            fg_col,
                            (0.75 + 0.25 * white_t) * row_alpha,
                            clip_to_glass,
                        );
                    }
                }
            }
        }

        match &mut self.presenter {
            MenuPresenter::Shader { shader, pixels } => {
                let material = MenuMaterial::new(
                    main_drop,
                    meniscus,
                    morph_fx,
                    bead,
                    hover_shape,
                    [hover_radius, hover_amount],
                    self.scale,
                    &self.theme,
                    &self.palette,
                )
                .with_text(self.text, &self.theme);
                let slice = upload_overlay.then_some(pixels.as_slice());
                return matches!(shader.present(slice, material, vsync), Ok(false)) || follows;
            }
            MenuPresenter::Live { backdrop, pixels } => {
                if !self.liquid_droplet {
                    let _ = backdrop.set_opacity(fade_alpha);
                    if self.live_mask_uploaded {
                        let _ = backdrop.present_overlay(self.window_rect, pixels);
                    } else {
                        let _ = backdrop.present(self.window_rect, &self.glass_mask, pixels);
                        self.live_mask_uploaded = true;
                    }
                } else {
                    let _ = backdrop.present(self.window_rect, &self.glass_mask, pixels);
                }
            }
            MenuPresenter::DComp { surface, pixels } => {
                // Native GPU Flip-Model DirectComposition present (`sync_interval = 1`, true 120/240 Hz!).
                surface.present_premul_bgra(pixels, w as u32, h as u32, 1);
            }
            MenuPresenter::Layered(dib) => {
                let pt_dst = POINT {
                    x: self.window_rect.x,
                    y: self.window_rect.y,
                };
                let size = SIZE {
                    cx: self.window_rect.width,
                    cy: self.window_rect.height,
                };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                // SAFETY: Fallback premultiplied BGRA layered window update when DComp is unavailable.
                let screen_dc = unsafe { GetDC(None) };
                let _ = unsafe {
                    UpdateLayeredWindow(
                        self.hwnd,
                        if screen_dc.is_invalid() {
                            None
                        } else {
                            Some(screen_dc)
                        },
                        Some(&pt_dst),
                        Some(&size),
                        Some(dib.mem_dc()),
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    )
                };
                if !screen_dc.is_invalid() {
                    unsafe {
                        let _ = ReleaseDC(None, screen_dc);
                    }
                }
            }
        }
        false
    }

    fn refresh_backdrop(&mut self) {
        if std::mem::take(&mut self.backdrop_pending)
            && let MenuPresenter::Shader { shader, .. } = &mut self.presenter
        {
            // Draw outside the window procedure. If the crop is busy, reuse the animation wake.
            self.animating = matches!(shader.present_backdrop(), Ok(false));
            // What it blurs, and its labels, follow what came: played as any other motion of its.
            let half = [self.capsule_w * 0.5, self.capsule_h * 0.5];
            let area = [
                self.capsule_x + half[0],
                self.capsule_y + half[1],
                half[0],
                half[1],
            ];
            let text = shader.text_over(area, &self.theme);
            self.animating |= text.moving || text.light != self.text.light;
        }
    }
}

/// Shows a morphing glass menu with a live compositor backdrop above the anchor.
pub fn show_glass_context_menu(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
    dcomp_ctx: Option<&DCompContext>,
) -> Option<u32> {
    show_glass_menu(
        anchor,
        monitor_rect,
        AnchorPlacement::Above,
        theme,
        dpi_scale,
        entries,
        GlassBackdropContext {
            dcomp_ctx,
            capture_source: None,
            host_backdrop: None,
            liquid_droplet: true,
            dock_material: true,
            hands_back_foreground: false,
            instant_open: false,
        },
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn show_glass_context_menu_with_capture(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
    dcomp_ctx: Option<&DCompContext>,
    capture_source: Option<&CaptureSource>,
    update: &RefCell<Option<DockTheme>>,
) -> Option<u32> {
    match show_glass_menu_impl(
        anchor,
        monitor_rect,
        AnchorPlacement::Above,
        theme,
        dpi_scale,
        entries,
        GlassBackdropContext {
            dcomp_ctx,
            capture_source,
            host_backdrop: None,
            liquid_droplet: true,
            dock_material: true,
            hands_back_foreground: false,
            instant_open: false,
        },
        &[],
        None,
        false,
        Some(update),
    ) {
        GlassMenuOutcome::Selected(id) => Some(id),
        _ => None,
    }
}

enum MenuPlacementMode {
    Anchor {
        anchor: (i32, i32),
        placement: AnchorPlacement,
    },
    Submenu {
        parent_capsule: ScreenRect,
        row_screen_y: i32,
    },
}

/// Computes top-left screen coordinates `(x, y)` for a cascading submenu beside `parent_capsule`,
/// vertically aligned so row 0 lines up with `row_screen_y`, flipping to the left side of the
/// parent menu when near the monitor's right edge without overlapping the parent.
fn compute_submenu_origin(
    parent_capsule: ScreenRect,
    row_screen_y: i32,
    sub_size: (i32, i32),
    monitor_rect: ScreenRect,
    inset: i32,
    margin: i32,
    gap: i32,
) -> (i32, i32) {
    let (w, h) = sub_size;
    let min_x = monitor_rect.x + margin;
    let max_x = (monitor_rect.right() - w - margin).max(min_x);
    let min_y = monitor_rect.y + margin;
    let max_y = (monitor_rect.bottom() - h - margin).max(min_y);

    let right_x = parent_capsule.right() + gap;
    let left_x = parent_capsule.x - w - gap;
    let x = if right_x + w <= monitor_rect.right() - margin {
        right_x
    } else if left_x >= min_x {
        left_x
    } else {
        right_x.clamp(min_x, max_x)
    };
    let y = (row_screen_y - inset).clamp(min_y, max_y);
    (x, y)
}

#[allow(clippy::too_many_arguments)]
fn build_menu_runtime(
    placement_mode: MenuPlacementMode,
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
    dcomp_ctx: Option<&DCompContext>,
    capture_source: Option<&CaptureSource>,
    liquid_droplet: bool,
    dock_material: bool,
    is_child_submenu: bool,
    frame_period_us: u32,
    done_flag: Arc<AtomicBool>,
) -> Option<(Box<GlassMenuRuntime>, Option<HANDLE>)> {
    if entries.is_empty() {
        return None;
    }
    let scale = dpi_scale.clamp(1.0, 2.5);
    let font_px = (14.0 * scale).round() as i32;
    let shortcut_font_px = (12.0 * scale).round() as i32;
    let section_font_px = (11.0 * scale).round() as i32;
    let font = OwnedFont::create_ui_font(font_px)?;
    let shortcut_font = OwnedFont::create_ui_font(shortcut_font_px);
    let section_font = OwnedFont::create_section_font(section_font_px);

    let (corner_radius, inset_f, pill_radius) = concentric_menu_radii(scale);
    let inset = inset_f as i32;
    let item_h = (MENU_ITEM_HEIGHT_DIPS * scale).round() as i32;
    let section_h = (MENU_SECTION_HEIGHT_DIPS * scale).round() as i32;
    let sep_h = (10.0 * scale).round() as i32;
    let shadow_pad = (32.0 * scale).round() as i32;

    let mut max_label_w = 0i32;
    let mut max_shortcut_w = 0i32;
    let mut any_checked = false;
    let mut any_icon = false;
    let mut any_submenu = false;
    let mut layouts = Vec::with_capacity(entries.len());
    let mut cur_y = shadow_pad + inset;
    let icon_r = ICON_RADIUS * scale;
    for entry in entries {
        match entry {
            GlassMenuEntry::Item {
                label,
                icon,
                shortcut_text,
                checked,
                ..
            } => {
                any_checked |= *checked;
                let mask = rasterize_label(&font, label, item_h);
                if let Some(ref m) = mask {
                    max_label_w = max_label_w.max(m.width as i32);
                }
                let shortcut_mask = shortcut_text.as_deref().and_then(|sc| {
                    let f = shortcut_font.as_ref().unwrap_or(&font);
                    rasterize_label(f, sc, item_h)
                });
                if let Some(ref sm) = shortcut_mask {
                    max_shortcut_w = max_shortcut_w.max(sm.width as i32);
                }
                let icon_mask = if *icon != GlassMenuIcon::None {
                    any_icon = true;
                    Some(cached_icon_mask(*icon, icon_r))
                } else {
                    None
                };
                layouts.push(MenuRowLayout {
                    entry: entry.clone(),
                    y: cur_y,
                    height: item_h,
                    label_mask: mask,
                    shortcut_mask,
                    icon_mask,
                });
                cur_y += item_h;
            }
            GlassMenuEntry::Submenu { label, icon, .. } => {
                any_submenu = true;
                let mask = rasterize_label(&font, label, item_h);
                if let Some(ref m) = mask {
                    max_label_w = max_label_w.max(m.width as i32);
                }
                let icon_mask = if *icon != GlassMenuIcon::None {
                    any_icon = true;
                    Some(cached_icon_mask(*icon, icon_r))
                } else {
                    None
                };
                layouts.push(MenuRowLayout {
                    entry: entry.clone(),
                    y: cur_y,
                    height: item_h,
                    label_mask: mask,
                    shortcut_mask: None,
                    icon_mask,
                });
                cur_y += item_h;
            }
            GlassMenuEntry::Section { label } => {
                let f = section_font.as_ref().unwrap_or(&font);
                let mask = rasterize_label(f, label, section_h);
                if let Some(ref m) = mask {
                    max_label_w = max_label_w.max(m.width as i32);
                }
                layouts.push(MenuRowLayout {
                    entry: entry.clone(),
                    y: cur_y,
                    height: section_h,
                    label_mask: mask,
                    shortcut_mask: None,
                    icon_mask: None,
                });
                cur_y += section_h;
            }
            GlassMenuEntry::Separator => {
                layouts.push(MenuRowLayout {
                    entry: GlassMenuEntry::Separator,
                    y: cur_y,
                    height: sep_h,
                    label_mask: None,
                    shortcut_mask: None,
                    icon_mask: None,
                });
                cur_y += sep_h;
            }
        }
    }
    let check_mask = rasterize_checkmark_mask(4.5 * scale);
    let submenu_mask = rasterize_submenu_chevron_mask(4.5 * scale);

    let columns = compute_menu_columns(inset_f, scale, any_checked, any_icon, any_submenu);
    let shortcut_gap = if max_shortcut_w > 0 {
        (18.0 * scale).round() as i32 + max_shortcut_w
    } else {
        0
    };
    let min_capsule_w = if is_child_submenu {
        (144.0 * scale).round() as i32
    } else {
        (188.0 * scale).round() as i32
    };
    let capsule_w = (columns.left_col_w + max_label_w + shortcut_gap + columns.right_col_w)
        .max(min_capsule_w);
    let capsule_h = (cur_y - shadow_pad) + inset;
    let win_w = capsule_w + shadow_pad * 2;
    let win_h = capsule_h + shadow_pad * 2;

    let margin = (8.0 * scale).round() as i32;
    // The droplet rises out of an anchor below the menu (the Dock). A menu hanging below its
    // anchor (the top bar) fades in instead.
    let liquid_droplet = liquid_droplet
        && !matches!(
            placement_mode,
            MenuPlacementMode::Anchor {
                placement: AnchorPlacement::Below
                    | AnchorPlacement::BelowLeft
                    | AnchorPlacement::BelowRight,
                ..
            }
        );
    let (cap_x, cap_y, anchor_x, dock_gap) = match placement_mode {
        MenuPlacementMode::Anchor { anchor, placement } => {
            let gap = match placement {
                AnchorPlacement::Above if liquid_droplet => (14.0 * scale).round() as i32,
                AnchorPlacement::Above | AnchorPlacement::Below => (4.0 * scale).round() as i32,
                AnchorPlacement::BelowLeft | AnchorPlacement::BelowRight => {
                    (4.0 * scale).round() as i32
                }
                AnchorPlacement::Left | AnchorPlacement::Right => (4.0 * scale).round() as i32,
                AnchorPlacement::Cursor => (2.0 * scale).round() as i32,
                AnchorPlacement::Over => 0,
            };
            let (cx, cy, _) = compute_menu_origin(
                anchor,
                (capsule_w, capsule_h),
                monitor_rect,
                placement,
                margin,
                gap,
            );
            (cx, cy, anchor.0, gap)
        }
        MenuPlacementMode::Submenu {
            parent_capsule,
            row_screen_y,
        } => {
            let gap = (4.0 * scale).round() as i32;
            let (cx, cy) = compute_submenu_origin(
                parent_capsule,
                row_screen_y,
                (capsule_w, capsule_h),
                monitor_rect,
                inset,
                margin,
                gap,
            );
            (cx, cy, cx + capsule_w / 2, gap)
        }
    };
    let window_rect = ScreenRect::new(cap_x - shadow_pad, cap_y - shadow_pad, win_w, win_h);
    let capsule_x = shadow_pad as f32;
    let capsule_y = shadow_pad as f32;
    let dock_origin_x = ((anchor_x - window_rect.x) as f32).clamp(
        capsule_x + 28.0 * scale,
        capsule_x + capsule_w as f32 - 28.0 * scale,
    );
    let dock_lip_y = capsule_y + capsule_h as f32 + dock_gap as f32;

    let palette = MenuPalette::for_dock_theme(theme);
    let frame_pixels = win_w as usize * win_h as usize;
    let hmodule = unsafe { GetModuleHandleW(None) }.ok()?;
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let class_name = w!("MakoShellGlassMenu");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(glass_menu_wnd_proc),
        hInstance: hmodule.into(),
        hCursor: cursor,
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let extra_noactivate = if is_child_submenu {
        WS_EX_NOACTIVATE
    } else {
        Default::default()
    };
    let create_popup = |ex_style| -> Option<HWND> {
        unsafe {
            CreateWindowExW(
                ex_style | extra_noactivate,
                class_name,
                w!("Mako Context Menu"),
                WS_POPUP,
                window_rect.x,
                window_rect.y,
                window_rect.width,
                window_rect.height,
                None,
                None,
                Some(hmodule.into()),
                None,
            )
        }
        .ok()
    };

    let composed = dcomp_ctx.and_then(|ctx| {
        let hwnd = create_popup(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW)?;
        // For standard fade menus without a shared CaptureSource (Finder menus & cascading
        // submenus), prefer native DirectComposition `HostBackdrop` directly: ZERO
        // `IDXGIOutputDuplication` creation/teardown, ZERO `WDA_EXCLUDEFROMCAPTURE` MPO
        // disruption on the Dock, instant Frame-0 live blurred glass, and GPU `SetOpacity` fade!
        let prefer_host_backdrop = !liquid_droplet && capture_source.is_none();
        if prefer_host_backdrop {
            let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
            let (menu_tint, tone_curve) = palette.plain(theme, plain_menu_tint(theme));
            if let Ok(backdrop) = ctx.dxgi_device().and_then(|dxgi| {
                HostBackdrop::new_menu(
                    hwnd,
                    window_rect,
                    &dxgi,
                    theme.mode,
                    menu_tint,
                    menu_backdrop_blur(theme, false, scale),
                    theme.glass.saturation_boost,
                    tone_curve,
                )
            }) {
                let presenter = MenuPresenter::Live {
                    backdrop: Box::new(backdrop),
                    pixels: vec![0; frame_pixels],
                };
                return Some((hwnd, presenter, None));
            }
        }

        let uses_dwm = capture_source.is_some_and(CaptureSource::uses_dwm_visual);
        let excluded = if uses_dwm {
            // SAFETY: This top-level popup belongs to Mako.
            let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
            crate::probe_dwm_visual::set_excluded_from_live_preview(hwnd, true)
        } else {
            // SAFETY: DXGI fallback excludes the popup from desktop duplication.
            unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
        };
        let mut menu_aff = u32::MAX;
        // SAFETY: Queries actual display affinity applied to our own menu HWND.
        unsafe {
            let _ = GetWindowDisplayAffinity(hwnd, &mut menu_aff);
        }
        crate::probe_dwm_visual::capture_log(&format!(
            "menu_init: backend={} child={is_child_submenu} menu_hwnd={:?} affinity={menu_aff} excluded_ok={excluded}",
            if uses_dwm {
                "DWM_SHARED_VISUAL"
            } else {
                "DXGI_FALLBACK"
            },
            hwnd.0
        ));
        if excluded
            && gpu::warm_within(GLASS_READY_WITHIN)
            && let Ok(mut shader) = MenuShader::new(ctx, hwnd, window_rect, capture_source)
        {
            if capture_source.is_some_and(CaptureSource::rests_unused) {
                shader.wait_for_backdrop(FIRST_BACKDROP);
            }
            let waitable = shader.waitable_handle();
            let presenter = MenuPresenter::Shader {
                shader: Box::new(shader),
                pixels: vec![0; frame_pixels],
            };
            return Some((hwnd, presenter, waitable));
        }
        let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
        let (plain_tint, plain_curve) = palette.plain(theme, palette.tint);
        if let Ok(backdrop) = ctx.dxgi_device().and_then(|dxgi| {
            HostBackdrop::new_menu(
                hwnd,
                window_rect,
                &dxgi,
                theme.mode,
                plain_tint,
                menu_backdrop_blur(theme, liquid_droplet, scale),
                theme.glass.saturation_boost,
                plain_curve,
            )
        }) {
            let presenter = MenuPresenter::Live {
                backdrop: Box::new(backdrop),
                pixels: vec![0; frame_pixels],
            };
            return Some((hwnd, presenter, None));
        }
        if let Some(surface) = ctx.create_surface(hwnd, win_w as u32, win_h as u32, true) {
            let wh = surface.waitable_handle();
            let presenter = MenuPresenter::DComp {
                surface,
                pixels: vec![0; frame_pixels],
            };
            return Some((hwnd, presenter, wh));
        }
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        None
    });
    let (hwnd, presenter, dcomp_waitable) = if let Some(composed) = composed {
        composed
    } else {
        let hwnd = create_popup(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW)?;
        let Ok(dib) = DibSurface::new(win_w as u32, win_h as u32) else {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return None;
        };
        (hwnd, MenuPresenter::Layered(dib), None)
    };

    let morph = if liquid_droplet {
        DropletSprings::launch(capsule_w as f32, capsule_h as f32, scale)
    } else {
        DropletSprings::at_rest(capsule_w as f32, capsule_h as f32)
    };

    let mut runtime = Box::new(GlassMenuRuntime {
        hwnd,
        window_rect,
        capsule_x,
        capsule_y,
        capsule_w: capsule_w as f32,
        capsule_h: capsule_h as f32,
        liquid_droplet,
        dock_material,
        is_child_submenu,
        columns,
        corner_radius,
        inset: inset_f,
        pill_radius,
        scale,
        rows: layouts,
        check_mask,
        submenu_mask,
        hovered_row: None,
        pressed_row: None,
        saw_lbutton_down: false,
        hover_y: Spring1D::new(0.0),
        hover_alpha: Spring1D::new(0.0),
        backdrop_pending: false,
        glass_mask: if matches!(presenter, MenuPresenter::Shader { .. }) {
            Vec::new()
        } else {
            vec![0; frame_pixels]
        },
        palette,
        text: GlassText::of_theme(theme),
        theme: theme.clone(),
        dock_origin_x,
        dock_lip_y,
        morph,
        morph_elapsed: 0.0,
        morph_settled: false,
        closing: false,
        lost_front: false,
        close_elapsed: 0.0,
        close_start_w: capsule_w as f32,
        close_start_h: capsule_h as f32,
        close_start_cx: capsule_x + capsule_w as f32 * 0.5,
        close_start_bottom: capsule_y + capsule_h as f32,
        close_start_radius: corner_radius,
        overlay_is_empty: true,
        overlay_dirty: true,
        live_mask_uploaded: false,
        last_tick: Instant::now(),
        frame_period_us,
        open_prep_us: 0,
        morph_timing: MorphTiming::default(),
        close_timing: MorphTiming::default(),
        first_timed_frame: 1,
        morph_frames: 0,
        close_frames: 0,
        first_live_opening_frame: None,
        morph_us_sum: 0,
        morph_us_max: 0,
        hover_frames: 0,
        hover_us_sum: 0,
        animating: true,
        base_glass: Vec::new(),
        presenter,
        selected_id: None,
        active_submenu: None,
        submenu_waitable: None,
        submenu_owner_row: None,
        submenu_kb_focus: false,
        pointer: PointerRest::default(),
        pending_submenu_open: None,
        pending_submenu_close_at: None,
        scrub_targets: Vec::new(),
        scrub_current: None,
        scrub_switch: None,
        nav_horizontal: None,
        done: done_flag,
    });

    // DXGI requires one successful wait per present, including the initial hidden frame.
    if let Some(wh) = dcomp_waitable
        && unsafe { WaitForSingleObject(wh, 100) } != WAIT_OBJECT_0
    {
        drop(runtime);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return None;
    }
    // Present Frame #0 hidden with sync_interval = 0 so ShowWindow displays live glass immediately.
    runtime.render_and_present(false);

    // SAFETY: Disables DWM open/close window animations on our popup HWND.
    unsafe {
        let disable_transitions: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disable_transitions as *const i32).cast::<c_void>(),
            std::mem::size_of::<i32>() as u32,
        );
    }

    Some((runtime, dcomp_waitable))
}

/// Shows a shared Tidal Glass popup menu positioned with `AnchorPlacement` (automatic edge flip),
/// host-agnostic `GlassBackdropContext` (supports Dock, Finder, and external windows), and
/// macOS-style hover-to-open cascading submenus.
pub fn show_glass_menu(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    placement: AnchorPlacement,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
    backdrop: GlassBackdropContext<'_>,
) -> Option<u32> {
    match show_glass_menu_impl(
        anchor,
        monitor_rect,
        placement,
        theme,
        dpi_scale,
        entries,
        backdrop,
        &[],
        None,
        false,
        None,
    ) {
        GlassMenuOutcome::Selected(id) => Some(id),
        _ => None,
    }
}

/// Shows a Tidal Glass dropdown menu with live top-bar horizontal menu scrubbing & keyboard switching.
/// `glided`: the pointer opened it by going along the bar, and goes on choosing.
#[allow(clippy::too_many_arguments)]
pub fn show_glass_menu_with_scrub(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    placement: AnchorPlacement,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[crate::menu_bar_window::BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    glided: bool,
) -> GlassMenuOutcome {
    show_glass_menu_impl(
        anchor,
        monitor_rect,
        placement,
        theme,
        dpi_scale,
        entries,
        backdrop,
        scrub_targets,
        scrub_current,
        glided,
        None,
    )
}

/// The tint of a menu on the system's blur (Finder's), at the theme's own tone.
fn plain_menu_tint(theme: &DockTheme) -> [f32; 4] {
    if theme.mode.is_dark() {
        [0.105, 0.112, 0.132, 0.48]
    } else {
        [0.97, 0.982, 0.996, 0.58]
    }
}

fn menu_backdrop_blur(theme: &DockTheme, droplet: bool, scale: f32) -> f32 {
    let base = if droplet { MENU_BLUR_DIPS * scale } else { 4.5 };
    base * theme.gpu_blur_dips() / DockTheme::from_mode(theme.mode).gpu_blur_dips()
}

#[allow(clippy::too_many_arguments)]
fn show_glass_menu_impl(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    placement: AnchorPlacement,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[crate::menu_bar_window::BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    glided: bool,
    update: Option<&RefCell<Option<DockTheme>>>,
) -> GlassMenuOutcome {
    if entries.is_empty() {
        return GlassMenuOutcome::Dismissed;
    }
    let dcomp_ctx = backdrop.dcomp_ctx;
    let capture_source = backdrop.capture_source;
    let _host_backdrop = backdrop.host_backdrop;
    let hands_back_foreground = backdrop.hands_back_foreground;

    let t_open_start = Instant::now();
    let pointer = if glided {
        PointerRest::default()
    } else {
        PointerRest::opened(pointer_at())
    };
    let _prio_guard = ThreadPriorityGuard::boost_above_normal();
    let frame_period = primary_refresh_period();
    let frame_period_us = frame_period.as_micros().max(1000) as u32;
    let done_flag = Arc::new(AtomicBool::new(false));

    let Some((mut runtime, dcomp_waitable)) = build_menu_runtime(
        MenuPlacementMode::Anchor { anchor, placement },
        monitor_rect,
        theme,
        dpi_scale,
        entries,
        dcomp_ctx,
        capture_source,
        backdrop.liquid_droplet,
        backdrop.dock_material,
        false,
        frame_period_us,
        Arc::clone(&done_flag),
    ) else {
        return GlassMenuOutcome::Dismissed;
    };
    // On a display that refreshes at a pace of its own, a frame waits for that and not for the
    // swap chain, which DWM's clock drives.
    let clock = DisplayClock::of(monitor_rect);
    let frame_handle = |chain: HANDLE| clock.as_ref().map_or(chain, DisplayClock::handle);
    let dcomp_waitable = dcomp_waitable.map(frame_handle);
    // A display being turned off may stop refreshing: the menu still gets on.
    let frame_wait_ms = if clock.is_some() { 100 } else { INFINITE };
    runtime.scrub_targets = scrub_targets.to_vec();
    runtime.scrub_current = scrub_current;
    runtime.pointer = pointer;
    if backdrop.instant_open && !runtime.liquid_droplet {
        runtime.morph_settled = true;
    }
    let hwnd = runtime.hwnd;

    let rt_ptr = Box::into_raw(runtime);
    // SAFETY: `rt_ptr` stays exclusively owned by this UI thread until reclaimed via `Box::from_raw`
    // below (`glass_menu_wnd_proc` only borrows it synchronously inside `DispatchMessageW`).
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, rt_ptr as isize);
    }

    // SAFETY: Shows topmost popup, grabs foreground + focus + mouse capture for instant outside-click dismiss.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        let _ = SetCapture(hwnd);
    }

    // High-resolution waitable timer used for non-waitable fallbacks AND hover-open / grace-close
    // submenu timers (0.00% CPU while idle, sub-millisecond accuracy when armed).
    let hr_timer = HighResTimer::new();
    let mut last_present_at = Instant::now();
    let mut next_frame_at = if dcomp_waitable.is_some() {
        let now = Instant::now();
        // SAFETY: Single UI thread; no `DispatchMessageW` active right here.
        unsafe {
            let rt_ref = &mut *rt_ptr;
            rt_ref.open_prep_us = t_open_start.elapsed().as_micros() as u64;
            rt_ref.last_tick = now;
        }
        now
    } else {
        let _ = unsafe { DwmFlush() };
        let now = Instant::now();
        unsafe {
            let rt_ref = &mut *rt_ptr;
            rt_ref.open_prep_us = t_open_start.elapsed().as_micros() as u64;
            rt_ref.last_tick = now.checked_sub(frame_period).unwrap_or(now);
            rt_ref.step_and_present(None, false);
        }
        last_present_at = now;
        now + frame_period
    };

    let sync_submenu_lifecycle = |rt: &mut GlassMenuRuntime| {
        let now = Instant::now();
        if let Some(ref child) = rt.active_submenu
            && child.done.load(Ordering::Acquire)
        {
            rt.destroy_child_submenu_now();
        }
        if !rt.closing
            && let Some(close_at) = rt.pending_submenu_close_at
            && now >= close_at
        {
            rt.pending_submenu_close_at = None;
            if let Some(child) = rt.active_submenu.as_mut() {
                child.begin_close_child();
            }
        }
        if !rt.closing
            && let Some((row_idx, open_at)) = rt.pending_submenu_open
            && now >= open_at
        {
            rt.pending_submenu_open = None;
            if rt.submenu_owner_row == Some(row_idx)
                && rt.active_submenu.as_ref().is_some_and(|c| !c.closing)
            {
                return;
            }
            let sub_items = match rt.rows.get(row_idx).map(|r| &r.entry) {
                Some(GlassMenuEntry::Submenu { items, .. }) if !items.is_empty() => items.clone(),
                _ => return,
            };
            let row_screen_y = rt.window_rect.y + rt.rows[row_idx].y;
            let parent_capsule = rt.capsule_screen_rect();
            // The submenu that goes takes the keyboard with it, and this one was opened by a key.
            let by_keys = rt.submenu_kb_focus;
            rt.destroy_child_submenu_now();
            rt.submenu_kb_focus = by_keys;

            let shared_capture = rt.shader_capture_source();
            let child_done = Arc::new(AtomicBool::new(false));
            if let Some((mut child, child_wh)) = build_menu_runtime(
                MenuPlacementMode::Submenu {
                    parent_capsule,
                    row_screen_y,
                },
                monitor_rect,
                &rt.theme,
                dpi_scale,
                &sub_items,
                dcomp_ctx,
                shared_capture.as_ref(),
                false,
                rt.dock_material,
                true,
                frame_period_us,
                child_done,
            ) {
                let child_hwnd = child.hwnd;
                if rt.submenu_kb_focus {
                    child.move_selection(1);
                }
                // SAFETY: Shows cascading submenu without stealing focus or capture from parent!
                unsafe {
                    let _ = ShowWindow(child_hwnd, SW_SHOWNOACTIVATE);
                    let _ = SetWindowPos(
                        child_hwnd,
                        Some(HWND_TOPMOST),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                child.last_tick = Instant::now();
                rt.active_submenu = Some(child);
                rt.submenu_waitable = child_wh;
                rt.submenu_owner_row = Some(row_idx);
            }
        }
    };

    let mut frame_slot = false;
    let mut child_frame_slot = false;
    let mut last_child_hwnd = HWND::default();
    while !done_flag.load(Ordering::Acquire) {
        // SAFETY: Single UI thread; no re-entrant `DispatchMessageW` active on this line.
        let (parent_anim, child_anim, submenu_deadline) = unsafe {
            let rt = &mut *rt_ptr;
            if let Some(theme) = update.and_then(RefCell::take) {
                rt.update_theme(&theme);
            }
            sync_submenu_lifecycle(rt);
            let cur_child_hwnd = rt
                .active_submenu
                .as_ref()
                .map_or(HWND::default(), |c| c.hwnd);
            if cur_child_hwnd != last_child_hwnd {
                last_child_hwnd = cur_child_hwnd;
                child_frame_slot = false;
            }
            (
                rt.animating,
                rt.active_submenu.as_ref().is_some_and(|c| c.animating),
                rt.next_submenu_timer_deadline(),
            )
        };
        let is_animating = parent_anim || child_anim;
        if is_animating {
            // Bounded, so a queue that never empties (the pointer moving over the Dock) gives
            // way to the frame in time.
            let pumped = pump_for_frame(|msg| {
                let handled_child = unsafe {
                    let rt = &mut *rt_ptr;
                    if let Some(child) = rt.active_submenu.as_mut()
                        && msg.hwnd == child.hwnd
                        && msg.message == WM_APP_LIVE_FRAME
                    {
                        child.backdrop_pending = true;
                        true
                    } else {
                        false
                    }
                };
                if !handled_child {
                    unsafe {
                        let _ = TranslateMessage(msg);
                        DispatchMessageW(msg);
                    }
                }
                !done_flag.load(Ordering::Acquire)
            });
            if pumped == Pump::Quit {
                done_flag.store(true, Ordering::Release);
            }
            if done_flag.load(Ordering::Acquire) {
                break;
            }
            unsafe {
                sync_submenu_lifecycle(&mut *rt_ptr);
            }

            let (parent_anim, child_anim, child_wh) = unsafe {
                let rt = &*rt_ptr;
                (
                    rt.animating,
                    rt.active_submenu.as_ref().is_some_and(|c| c.animating),
                    rt.submenu_waitable,
                )
            };
            if !parent_anim && !child_anim {
                continue;
            }

            if parent_anim && let Some(wh) = dcomp_waitable {
                // The swap chain is asked first, so queued messages never keep a ready frame
                // waiting.
                if !frame_slot && let Some(clock) = &clock {
                    clock.arm();
                }
                // SAFETY: `wh` stays valid for the lifetime of the swapchain.
                if !frame_slot && unsafe { WaitForSingleObject(wh, 0) } == WAIT_OBJECT_0 {
                    frame_slot = true;
                }
                if !frame_slot {
                    let handles = [wh];
                    // SAFETY: `wh` stays valid for the lifetime of the swapchain.
                    let wait = unsafe {
                        MsgWaitForMultipleObjectsEx(
                            Some(&handles),
                            frame_wait_ms,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        )
                    };
                    if wait == WAIT_FAILED {
                        break;
                    }
                    if wait == WAIT_OBJECT_0 || wait == WAIT_TIMEOUT {
                        frame_slot = true;
                    }
                    continue;
                }
                let now = Instant::now();
                let min_interval = frame_period / 2;
                if now.saturating_duration_since(last_present_at) < min_interval {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                frame_slot = false;
                last_present_at = now;
                // SAFETY: Single UI thread; exclusive access outside `DispatchMessageW`.
                unsafe {
                    let rt = &mut *rt_ptr;
                    let _ = rt.step_and_present(None, true);
                    if let Some(child) = rt.active_submenu.as_mut()
                        && child.animating
                    {
                        if !child_frame_slot {
                            child_frame_slot = rt
                                .submenu_waitable
                                .is_none_or(|cwh| WaitForSingleObject(cwh, 0) == WAIT_OBJECT_0);
                        }
                        if child_frame_slot {
                            child_frame_slot = false;
                            let _ = child.step_and_present(None, false);
                        }
                    }
                }
            } else if child_anim
                && !parent_anim
                && let Some(cwh) = child_wh.map(frame_handle)
            {
                if !child_frame_slot && let Some(clock) = &clock {
                    clock.arm();
                }
                // SAFETY: The submenu's swap chain owns `cwh` while it is open.
                if !child_frame_slot && unsafe { WaitForSingleObject(cwh, 0) } == WAIT_OBJECT_0 {
                    child_frame_slot = true;
                }
                if !child_frame_slot {
                    let handles = [cwh];
                    let wait = unsafe {
                        MsgWaitForMultipleObjectsEx(
                            Some(&handles),
                            frame_wait_ms,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        )
                    };
                    if wait == WAIT_FAILED {
                        break;
                    }
                    if wait == WAIT_OBJECT_0 || wait == WAIT_TIMEOUT {
                        child_frame_slot = true;
                    }
                    continue;
                }
                let now = Instant::now();
                let min_interval = frame_period / 2;
                if now.saturating_duration_since(last_present_at) < min_interval {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                child_frame_slot = false;
                last_present_at = now;
                unsafe {
                    if let Some(child) = (*rt_ptr).active_submenu.as_mut() {
                        let _ = child.step_and_present(None, true);
                    }
                }
            } else {
                let now = Instant::now();
                if now < next_frame_at {
                    if let Some(handle) = hr_timer
                        .as_ref()
                        .and_then(|timer| timer.arm(next_frame_at - now))
                    {
                        let handles = [handle];
                        let wait = unsafe {
                            MsgWaitForMultipleObjectsEx(
                                Some(&handles),
                                INFINITE,
                                QS_ALLINPUT,
                                MWMO_INPUTAVAILABLE,
                            )
                        };
                        if wait == WAIT_FAILED {
                            break;
                        }
                        continue;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                last_present_at = now;
                let any_more = unsafe {
                    let rt = &mut *rt_ptr;
                    let mut more = false;
                    if rt.animating {
                        more |= rt.step_and_present(None, false);
                    }
                    if let Some(child) = rt.active_submenu.as_mut()
                        && child.animating
                    {
                        if !child_frame_slot {
                            child_frame_slot = rt
                                .submenu_waitable
                                .is_none_or(|cwh| WaitForSingleObject(cwh, 0) == WAIT_OBJECT_0);
                        }
                        if child_frame_slot {
                            child_frame_slot = false;
                            more |= child.step_and_present(None, false);
                        } else {
                            more = true;
                        }
                    }
                    more
                };
                if any_more {
                    next_frame_at += frame_period;
                    let after = Instant::now();
                    if next_frame_at <= after {
                        next_frame_at = after + frame_period;
                    }
                }
            }
        } else if let Some(deadline) = submenu_deadline {
            let now = Instant::now();
            if now >= deadline {
                unsafe {
                    sync_submenu_lifecycle(&mut *rt_ptr);
                }
                next_frame_at = Instant::now();
                continue;
            }
            if let Some(handle) = hr_timer
                .as_ref()
                .and_then(|timer| timer.arm(deadline - now))
            {
                let handles = [handle];
                let wait = unsafe {
                    MsgWaitForMultipleObjectsEx(
                        Some(&handles),
                        INFINITE,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    )
                };
                if wait == WAIT_FAILED {
                    break;
                }
                if wait == WAIT_OBJECT_0 {
                    unsafe {
                        sync_submenu_lifecycle(&mut *rt_ptr);
                    }
                    next_frame_at = Instant::now();
                    continue;
                }
            }
            let pumped = pump_for_frame(|msg| {
                unsafe {
                    let _ = TranslateMessage(msg);
                    DispatchMessageW(msg);
                }
                !done_flag.load(Ordering::Acquire)
            });
            if pumped == Pump::Quit {
                done_flag.store(true, Ordering::Release);
            }
            unsafe {
                let runtime = &mut *rt_ptr;
                sync_submenu_lifecycle(runtime);
                if runtime.animating || runtime.active_submenu.as_ref().is_some_and(|c| c.animating)
                {
                    next_frame_at = Instant::now();
                }
            }
        } else {
            // Not `GetMessageW`: another window coming forward is told by a sent message, which
            // that answers without waking, and the menu would stand there closing.
            let pumped = wait_and_pump(|msg| {
                let handled_child = unsafe {
                    let rt = &mut *rt_ptr;
                    if let Some(child) = rt.active_submenu.as_mut()
                        && msg.hwnd == child.hwnd
                        && msg.message == WM_APP_LIVE_FRAME
                    {
                        child.backdrop_pending = true;
                        true
                    } else {
                        false
                    }
                };
                if !handled_child {
                    unsafe {
                        let _ = TranslateMessage(msg);
                        DispatchMessageW(msg);
                    }
                }
                !done_flag.load(Ordering::Acquire)
            });
            if matches!(pumped, Pump::Quit | Pump::Stopped) {
                break;
            }
            // Start motion immediately, sync submenus, or repaint live crops with cached foreground.
            let runtime = unsafe { &mut *rt_ptr };
            sync_submenu_lifecycle(runtime);
            if !runtime.animating && !done_flag.load(Ordering::Acquire) {
                runtime.refresh_backdrop();
            }
            if let Some(child) = runtime.active_submenu.as_mut()
                && !child.animating
                && !done_flag.load(Ordering::Acquire)
            {
                child.refresh_backdrop();
            }
            if runtime.animating || runtime.active_submenu.as_ref().is_some_and(|c| c.animating) {
                next_frame_at = Instant::now();
            }
        }
    }

    // SAFETY: Releases capture, detaches `GWLP_USERDATA`, tears down any open child submenu first,
    // and drops DirectComposition/DIB resources cleanly BEFORE destroying the popup HWND.
    unsafe {
        let _ = ReleaseCapture();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let mut reclaimed = Box::from_raw(rt_ptr);
        let outcome = if let Some(target) = reclaimed.scrub_switch {
            GlassMenuOutcome::ScrubTo(target)
        } else if let Some(delta) = reclaimed.nav_horizontal {
            GlassMenuOutcome::NavigateHorizontal(delta)
        } else if let Some(id) = reclaimed.selected_id {
            GlassMenuOutcome::Selected(id)
        } else if reclaimed.lost_front {
            GlassMenuOutcome::LostFront
        } else {
            GlassMenuOutcome::Dismissed
        };
        // A top-bar menu hands the foreground to Mako's keeper whatever the outcome: the next
        // popup takes it from there, or the session gives it back to the app.
        if hands_back_foreground {
            park_foreground_for_next_popup();
        }
        let _ = ShowWindow(hwnd, SW_HIDE);
        reclaimed.destroy_child_submenu_now();
        reclaimed.log_telemetry();
        drop(reclaimed);
        let _ = DestroyWindow(hwnd);
        outcome
    }
}

unsafe extern "system" fn glass_menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `raw` points to exclusively-owned `GlassMenuRuntime` on this UI thread.
    let rt = unsafe { &mut *(raw as *mut GlassMenuRuntime) };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_SETTINGCHANGE => {
            if let MenuPresenter::Live { backdrop, .. } = &mut rt.presenter {
                let _ = backdrop.refresh_transparency();
            }
            if is_relevant_setting_change(wparam, lparam).wallpaper_or_color
                && let Some(src) = rt.shader_capture_source()
            {
                src.request_wallpaper_refresh();
            }
            return LRESULT(0);
        }
        WM_SYSCOLORCHANGE => {
            if let Some(src) = rt.shader_capture_source() {
                src.request_wallpaper_refresh();
            }
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME => {
            rt.backdrop_pending = true;
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            if rt.closing {
                return LRESULT(0);
            }
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let sx = rt.window_rect.x + lx;
            let sy = rt.window_rect.y + ly;
            if !rt.pointer.told((sx, sy), POINTER_REACH_DIP * rt.scale) {
                return LRESULT(0);
            }

            // 0. Top-bar horizontal menu scrubbing: gliding onto another menu bar item switches
            //    immediately without requiring an extra click.
            if !rt.scrub_targets.is_empty() {
                for target in &rt.scrub_targets {
                    if target.screen_rect.contains(sx, sy) {
                        if rt.scrub_current != Some(target.item_id) {
                            rt.scrub_switch = Some(target.item_id);
                            rt.done.store(true, Ordering::Release);
                        }
                        return LRESULT(0);
                    }
                }
            }

            // 1. Route hover into an open cascading submenu first while keeping parent owner lit.
            if let Some(child) = rt.active_submenu.as_mut()
                && !child.closing
            {
                let clx = sx - child.window_rect.x;
                let cly = sy - child.window_rect.y;
                if child.is_inside_capsule(clx, cly) {
                    let chit = child.hit_row(clx, cly);
                    if chit.is_some() || !child.is_over_separator(clx, cly) {
                        child.set_hovered_row(chit);
                    }
                    rt.pending_submenu_close_at = None;
                    rt.pending_submenu_open = None;
                    rt.submenu_kb_focus = false;
                    if let Some(owner) = rt.submenu_owner_row {
                        rt.set_hovered_row(Some(owner));
                    }
                    return LRESULT(0);
                }
                child.set_hovered_row(None);
            }

            // 2. Keep submenu open while cursor crosses the narrow gap between parent and child.
            if rt.is_in_submenu_bridge(sx, sy) {
                rt.pending_submenu_close_at = None;
                return LRESULT(0);
            }

            let hit = rt.hit_row(lx, ly);
            if hit.is_some() || !rt.is_over_separator(lx, ly) {
                rt.set_hovered_row(hit);
                let has_open_child = rt.active_submenu.as_ref().is_some_and(|c| !c.closing);
                let is_submenu_row = hit.is_some_and(|idx| {
                    matches!(
                        &rt.rows[idx].entry,
                        GlassMenuEntry::Submenu { items, .. } if !items.is_empty()
                    )
                });
                if let Some(idx) = hit
                    && is_submenu_row
                {
                    if has_open_child && rt.submenu_owner_row == Some(idx) {
                        rt.pending_submenu_close_at = None;
                        rt.pending_submenu_open = None;
                    } else if !matches!(rt.pending_submenu_open, Some((pending_idx, _)) if pending_idx == idx)
                    {
                        rt.pending_submenu_open =
                            Some((idx, Instant::now() + SUBMENU_HOVER_OPEN_DELAY));
                        rt.submenu_kb_focus = false;
                    }
                } else {
                    rt.pending_submenu_open = None;
                    if has_open_child && rt.pending_submenu_close_at.is_none() {
                        rt.pending_submenu_close_at =
                            Some(Instant::now() + SUBMENU_GRACE_CLOSE_DELAY);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            if rt.closing {
                rt.done.store(true, Ordering::Release);
                return LRESULT(0);
            }
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let sx = rt.window_rect.x + lx;
            let sy = rt.window_rect.y + ly;

            // 0. Top-bar horizontal menu scrubbing: gliding onto another menu bar item switches
            //    immediately without requiring an extra click.
            if !rt.scrub_targets.is_empty() {
                for target in &rt.scrub_targets {
                    if target.screen_rect.contains(sx, sy) {
                        if rt.scrub_current != Some(target.item_id) {
                            rt.scrub_switch = Some(target.item_id);
                            rt.done.store(true, Ordering::Release);
                        }
                        return LRESULT(0);
                    }
                }
            }

            if let Some(child) = rt.active_submenu.as_mut()
                && !child.closing
            {
                let clx = sx - child.window_rect.x;
                let cly = sy - child.window_rect.y;
                if child.is_inside_capsule(clx, cly) {
                    rt.saw_lbutton_down = true;
                    child.saw_lbutton_down = true;
                    child.pressed_row = child.hit_row(clx, cly);
                    // Clicked without having moved, it was not lit yet.
                    if child.pressed_row.is_some() {
                        child.set_hovered_row(child.pressed_row);
                    }
                    return LRESULT(0);
                }
            }

            if !rt.is_inside_capsule(lx, ly) {
                rt.begin_close();
            } else {
                rt.saw_lbutton_down = true;
                rt.pressed_row = rt.hit_row(lx, ly);
                if rt.pressed_row.is_some() {
                    rt.set_hovered_row(rt.pressed_row);
                }
                if let Some(idx) = rt.pressed_row
                    && matches!(
                        &rt.rows[idx].entry,
                        GlassMenuEntry::Submenu { items, .. } if !items.is_empty()
                    )
                {
                    rt.pending_submenu_close_at = None;
                    rt.pending_submenu_open = Some((idx, Instant::now()));
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if rt.closing {
                return LRESULT(0);
            }
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let sx = rt.window_rect.x + lx;
            let sy = rt.window_rect.y + ly;

            // 0. Top-bar horizontal menu scrubbing: gliding onto another menu bar item switches
            //    immediately without requiring an extra click.
            if !rt.scrub_targets.is_empty() {
                for target in &rt.scrub_targets {
                    if target.screen_rect.contains(sx, sy) {
                        if rt.scrub_current != Some(target.item_id) {
                            rt.scrub_switch = Some(target.item_id);
                            rt.done.store(true, Ordering::Release);
                        }
                        return LRESULT(0);
                    }
                }
            }

            if let Some(child) = rt.active_submenu.as_mut()
                && !child.closing
            {
                let clx = sx - child.window_rect.x;
                let cly = sy - child.window_rect.y;
                if child.is_inside_capsule(clx, cly) {
                    if let Some(chit) = child.hit_row(clx, cly)
                        && should_activate_on_lbutton_up(
                            child.saw_lbutton_down,
                            child.pressed_row,
                            child.hovered_row,
                            chit,
                        )
                        && let GlassMenuEntry::Item {
                            id, enabled: true, ..
                        } = &child.rows[chit].entry
                    {
                        rt.selected_id = Some(*id);
                        child.pressed_row = None;
                        rt.pressed_row = None;
                        rt.begin_close();
                        return LRESULT(0);
                    }
                    child.pressed_row = None;
                    rt.pressed_row = None;
                    return LRESULT(0);
                }
                child.pressed_row = None;
            }

            if let Some(hit) = rt.hit_row(lx, ly) {
                if should_activate_on_lbutton_up(
                    rt.saw_lbutton_down,
                    rt.pressed_row,
                    rt.hovered_row,
                    hit,
                ) {
                    match &rt.rows[hit].entry {
                        GlassMenuEntry::Item {
                            id, enabled: true, ..
                        } => {
                            rt.selected_id = Some(*id);
                            rt.begin_close();
                        }
                        GlassMenuEntry::Submenu { items, .. } if !items.is_empty() => {
                            rt.pending_submenu_close_at = None;
                            rt.pending_submenu_open = Some((hit, Instant::now()));
                        }
                        _ => {}
                    }
                }
            } else if should_dismiss_on_lbutton_up(
                rt.saw_lbutton_down,
                rt.is_inside_capsule(lx, ly),
            ) {
                rt.begin_close();
            }
            rt.pressed_row = None;
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            if rt.closing {
                rt.done.store(true, Ordering::Release);
                return LRESULT(0);
            }
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let sx = rt.window_rect.x + lx;
            let sy = rt.window_rect.y + ly;

            // 0. Top-bar horizontal menu scrubbing: gliding onto another menu bar item switches
            //    immediately without requiring an extra click.
            if !rt.scrub_targets.is_empty() {
                for target in &rt.scrub_targets {
                    if target.screen_rect.contains(sx, sy) {
                        if rt.scrub_current != Some(target.item_id) {
                            rt.scrub_switch = Some(target.item_id);
                            rt.done.store(true, Ordering::Release);
                        }
                        return LRESULT(0);
                    }
                }
            }
            let inside_child = rt.active_submenu.as_ref().is_some_and(|c| {
                !c.closing && c.is_inside_capsule(sx - c.window_rect.x, sy - c.window_rect.y)
            });
            if !rt.is_inside_capsule(lx, ly) && !inside_child {
                rt.begin_close();
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            // Swallow right-button release from the trigger click that opened the menu so
            // `DefWindowProcW` never synthesizes a spurious `WM_CONTEXTMENU`.
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            if rt.closing {
                return LRESULT(0);
            }
            let vk = wparam.0 as u16;
            if !is_modifier(vk) {
                rt.pointer.rest(pointer_at());
            }
            let child_open = rt.active_submenu.as_ref().is_some_and(|c| !c.closing);
            if vk == VK_ESCAPE.0 {
                if child_open && rt.submenu_kb_focus {
                    if let Some(child) = rt.active_submenu.as_mut() {
                        child.begin_close_child();
                    }
                    rt.submenu_kb_focus = false;
                } else {
                    rt.begin_close();
                }
            } else if vk == VK_LEFT.0 {
                if child_open {
                    if let Some(child) = rt.active_submenu.as_mut() {
                        child.begin_close_child();
                    }
                    rt.submenu_kb_focus = false;
                    rt.pending_submenu_open = None;
                } else if !rt.scrub_targets.is_empty() {
                    rt.nav_horizontal = Some(-1);
                    rt.done.store(true, Ordering::Release);
                }
            } else if vk == VK_RIGHT.0 {
                if let Some(idx) = rt.hovered_row
                    && matches!(
                        &rt.rows[idx].entry,
                        GlassMenuEntry::Submenu { items, .. } if !items.is_empty()
                    )
                {
                    rt.submenu_kb_focus = true;
                    rt.pending_submenu_close_at = None;
                    if child_open && rt.submenu_owner_row == Some(idx) {
                        if let Some(child) = rt.active_submenu.as_mut()
                            && child.hovered_row.is_none()
                        {
                            child.move_selection(1);
                        }
                    } else {
                        rt.pending_submenu_open = Some((idx, Instant::now()));
                    }
                } else if !rt.scrub_targets.is_empty() {
                    rt.nav_horizontal = Some(1);
                    rt.done.store(true, Ordering::Release);
                }
            } else if vk == VK_DOWN.0 {
                if rt.submenu_kb_focus
                    && let Some(child) = rt.active_submenu.as_mut()
                    && !child.closing
                {
                    child.move_selection(1);
                } else {
                    rt.move_selection(1);
                    if child_open && rt.hovered_row != rt.submenu_owner_row {
                        if let Some(child) = rt.active_submenu.as_mut() {
                            child.begin_close_child();
                        }
                        rt.submenu_kb_focus = false;
                    }
                }
            } else if vk == VK_UP.0 {
                if rt.submenu_kb_focus
                    && let Some(child) = rt.active_submenu.as_mut()
                    && !child.closing
                {
                    child.move_selection(-1);
                } else {
                    rt.move_selection(-1);
                    if child_open && rt.hovered_row != rt.submenu_owner_row {
                        if let Some(child) = rt.active_submenu.as_mut() {
                            child.begin_close_child();
                        }
                        rt.submenu_kb_focus = false;
                    }
                }
            } else if vk == VK_HOME.0 || vk == VK_END.0 {
                let first = vk == VK_HOME.0;
                if rt.submenu_kb_focus
                    && let Some(child) = rt.active_submenu.as_mut()
                    && !child.closing
                {
                    child.select_edge(first);
                } else {
                    rt.select_edge(first);
                    if child_open && rt.hovered_row != rt.submenu_owner_row {
                        if let Some(child) = rt.active_submenu.as_mut() {
                            child.begin_close_child();
                        }
                        rt.submenu_kb_focus = false;
                    }
                }
            } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
                if rt.submenu_kb_focus
                    && let Some(child) = rt.active_submenu.as_ref()
                    && !child.closing
                    && let Some(cidx) = child.hovered_row
                {
                    if let GlassMenuEntry::Item {
                        id, enabled: true, ..
                    } = &child.rows[cidx].entry
                    {
                        rt.selected_id = Some(*id);
                        rt.begin_close();
                    }
                } else if let Some(idx) = rt.hovered_row {
                    match &rt.rows[idx].entry {
                        GlassMenuEntry::Item {
                            id, enabled: true, ..
                        } => {
                            rt.selected_id = Some(*id);
                            rt.begin_close();
                        }
                        GlassMenuEntry::Submenu { items, .. } if !items.is_empty() => {
                            rt.submenu_kb_focus = true;
                            rt.pending_submenu_close_at = None;
                            if child_open && rt.submenu_owner_row == Some(idx) {
                                if let Some(child) = rt.active_submenu.as_mut()
                                    && child.hovered_row.is_none()
                                {
                                    child.move_selection(1);
                                }
                            } else {
                                rt.pending_submenu_open = Some((idx, Instant::now()));
                            }
                        }
                        _ => {}
                    }
                }
            }
            return LRESULT(0);
        }
        WM_CHAR => {
            if rt.closing {
                return LRESULT(0);
            }
            if let Some(ch) = char::from_u32(wparam.0 as u32)
                && !ch.is_control()
                && !ch.is_whitespace()
            {
                let child_open = rt.active_submenu.as_ref().is_some_and(|c| !c.closing);
                if rt.submenu_kb_focus
                    && let Some(child) = rt.active_submenu.as_mut()
                    && !child.closing
                {
                    child.type_ahead(ch);
                } else if rt.type_ahead(ch)
                    && child_open
                    && rt.hovered_row != rt.submenu_owner_row
                {
                    if let Some(child) = rt.active_submenu.as_mut() {
                        child.begin_close_child();
                    }
                    rt.submenu_kb_focus = false;
                }
            }
            return LRESULT(0);
        }
        // `Alt` closes it, as it does Windows' own menus: `Alt+Tab` never comes with it open. Held
        // since before it opened, `Alt` only repeats.
        WM_SYSKEYDOWN if alt_pressed(wparam.0, lparam.0) => {
            rt.begin_close();
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                rt.lost_front = true;
                rt.begin_close();
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS | WM_CANCELMODE | WM_CAPTURECHANGED | WM_APP_DISMISS_POPUP => {
            if !rt.closing {
                rt.begin_close();
            }
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Whether a `WM_SYSKEYDOWN` is `Alt` going down, and not repeating.
const fn alt_pressed(wparam: usize, lparam: isize) -> bool {
    const WAS_DOWN: isize = 1 << 30;
    wparam == VK_MENU.0 as usize && lparam & WAS_DOWN == 0
}

#[inline]
const fn should_dismiss_on_lbutton_up(saw_lbutton_down: bool, inside_capsule: bool) -> bool {
    saw_lbutton_down && !inside_capsule
}

#[inline]
const fn should_activate_on_lbutton_up(
    saw_lbutton_down: bool,
    pressed_row: Option<usize>,
    hovered_row: Option<usize>,
    hit: usize,
) -> bool {
    if saw_lbutton_down {
        matches!(pressed_row, Some(p) if p == hit)
    } else {
        // Supports press-drag-release from a trigger button without blindly firing on a stray release.
        matches!(hovered_row, Some(h) if h == hit)
    }
}

// Smooth C-infinity viscous Liquid Glass springs (`zeta ~= 0.88`, ZERO mid-flight target
// jump!): height gently leads width so the droplet naturally unfolds from the Dock lip
// into the concentric squircle in one fluid, unhurried Apple-grade motion (~255 ms).
const MORPH_LIFT_PARAMS: SpringParams = SpringParams {
    stiffness: 420.0,
    damping: 36.0,
};
const MORPH_H_PARAMS: SpringParams = SpringParams {
    stiffness: 460.0,
    damping: 38.0,
};
const MORPH_W_PARAMS: SpringParams = SpringParams {
    stiffness: 355.0,
    damping: 33.5,
};

/// The springs of a menu's liquid droplet opening out of the Dock: the lift off the Dock's lip,
/// and the droplet's width and height.
#[derive(Clone, Copy)]
struct DropletSprings {
    lift: Spring1D,
    w: Spring1D,
    h: Spring1D,
}

impl DropletSprings {
    /// A small drop fired off towards a `capsule_w` x `capsule_h` capsule.
    fn launch(capsule_w: f32, capsule_h: f32, scale: f32) -> Self {
        let mut lift = Spring1D::new(0.0);
        lift.velocity = 3.0;
        lift.set_target(1.0);
        let mut w = Spring1D::new(38.0 * scale);
        w.velocity = 220.0 * scale;
        w.set_target(capsule_w);
        let mut h = Spring1D::new(34.0 * scale);
        h.velocity = 380.0 * scale;
        h.set_target(capsule_h);
        Self { lift, w, h }
    }

    /// Already at rest at the capsule.
    fn at_rest(capsule_w: f32, capsule_h: f32) -> Self {
        Self {
            lift: Spring1D::new(1.0),
            w: Spring1D::new(capsule_w),
            h: Spring1D::new(capsule_h),
        }
    }

    /// Advances the springs by `dt`. Once at least 0.2 s have `elapsed` and all three have come
    /// to rest at the capsule, snaps them there and returns `true`.
    fn step(&mut self, dt: f32, elapsed: f32, capsule_w: f32, capsule_h: f32) -> bool {
        self.lift.step(dt, MORPH_LIFT_PARAMS);
        self.h.step(dt, MORPH_H_PARAMS);
        self.w.step(dt, MORPH_W_PARAMS);
        let lift_done = (1.0 - self.lift.value).abs() < 0.004 && self.lift.velocity.abs() < 0.05;
        let w_done = (capsule_w - self.w.value).abs() < 0.28 && self.w.velocity.abs() < 2.2;
        let h_done = (capsule_h - self.h.value).abs() < 0.28 && self.h.velocity.abs() < 2.2;
        if elapsed >= 0.20 && lift_done && w_done && h_done {
            *self = Self::at_rest(capsule_w, capsule_h);
            return true;
        }
        false
    }
}
const CLOSE_MORPH_DURATION: f32 = 0.110;

/// Pure fade frame at exact final capsule geometry (used for Finder context menus and submenus).
pub(super) fn compute_fade_morph_frame(
    final_cx: f32,
    final_cy: f32,
    capsule_w: f32,
    capsule_h: f32,
    corner_radius: f32,
    alpha: f32,
) -> LiquidMorphFrame {
    LiquidMorphFrame {
        body: GlassShape::rounded(
            Vec2::new(final_cx, final_cy),
            Vec2::new(capsule_w * 0.5, capsule_h * 0.5),
            corner_radius,
            4.0,
        ),
        meniscus: [0.0; 4],
        morph_fx: [alpha.clamp(0.001, 1.0), 1.0, 0.0, 1.0],
        bead: [0.0; 4],
        bloom: 1.0,
    }
}

pub(super) struct LiquidMorphInput {
    pub(super) settled: bool,
    pub(super) elapsed: f32,
    pub(super) lift: f32,
    pub(super) morph_w: f32,
    pub(super) morph_h: f32,
    pub(super) final_cx: f32,
    pub(super) base_bottom: f32,
    pub(super) capsule_w: f32,
    pub(super) capsule_h: f32,
    pub(super) corner_radius: f32,
    pub(super) dock_origin_x: f32,
    pub(super) dock_lip_y: f32,
    pub(super) scale: f32,
}

pub(super) struct CloseMorphInput {
    pub(super) close_t: f32,
    pub(super) start_w: f32,
    pub(super) start_h: f32,
    pub(super) start_cx: f32,
    pub(super) start_bottom: f32,
    pub(super) start_radius: f32,
    pub(super) scale: f32,
}

pub(super) struct LiquidMorphFrame {
    pub(super) body: GlassShape,
    /// `(dock_origin_x, dock_lip_y, k_dock, k_neck)` for the unified C1 SDF in `menu_glass.hlsl`.
    pub(super) meniscus: [f32; 4],
    /// `(open_alpha, mat_t, meniscus_active, 0)` passed to `menu_glass.hlsl`.
    pub(super) morph_fx: [f32; 4],
    /// `(center_x, center_y, radius, 0)` of the restrained liquid waist/recoil pearl.
    pub(super) bead: [f32; 4],
    pub(super) bloom: f32,
}

/// Evaluates the subtle, C-infinity continuous Liquid Glass opening from the Dock:
/// - Single unbroken spring trajectory (zero mid-flight target jump or acceleration hitch!).
/// - Restrained capillary meniscus (`k_dock <= 16 px`) + dainty jewel-like surface-tension pearl
///   (`r <= 3.8 px`) fused in one unified C1 SDF, then cleanly detaching and melting back into the
///   Dock bevel while the Context Menu itself smoothly unfolds into its concentric squircle.
pub(super) fn compute_liquid_morph_frame(inp: LiquidMorphInput) -> LiquidMorphFrame {
    if inp.settled {
        return LiquidMorphFrame {
            body: GlassShape::rounded(
                Vec2::new(inp.final_cx, inp.base_bottom - inp.capsule_h * 0.5),
                Vec2::new(inp.capsule_w * 0.5, inp.capsule_h * 0.5),
                inp.corner_radius,
                4.0,
            ),
            meniscus: [0.0; 4],
            morph_fx: [1.0, 1.0, 0.0, 0.0],
            bead: [0.0; 4],
            bloom: 1.0,
        };
    }

    let s = inp.scale;
    let t = inp.elapsed;
    let lift_clamped = inp.lift.clamp(0.0, 1.04);

    // Restrained, organic liquid elasticity (zero rubbery overshoot).
    let w_overshoot = inp.morph_w - inp.capsule_w;
    let cur_w = inp.morph_w.clamp(34.0 * s, inp.capsule_w * 1.025);
    let cur_h = (inp.morph_h - w_overshoot * 0.08).clamp(30.0 * s, inp.capsule_h * 1.025);

    // Smooth horizontal glide from the clicked Dock icon center to the menu center.
    let x_blend = smoothstep(0.08, 0.84, lift_clamped);
    let cur_cx = inp.dock_origin_x + (inp.final_cx - inp.dock_origin_x) * x_blend;

    // Emerges cleanly off the Dock's horizontal top edge and glides across the 14px gap.
    let start_bottom = inp.dock_lip_y + 1.0 * s;
    let cur_bottom = start_bottom + (inp.base_bottom - start_bottom) * lift_clamped;

    // Continuous droplet -> concentric squircle radius transition.
    let bloom_w = ((cur_w - 38.0 * s) / (inp.capsule_w - 38.0 * s).max(1.0)).clamp(0.0, 1.0);
    let bloom_h = ((cur_h - 34.0 * s) / (inp.capsule_h - 34.0 * s).max(1.0)).clamp(0.0, 1.0);
    let bloom = (bloom_w * 0.55 + bloom_h * 0.45).clamp(0.0, 1.0);
    let max_r = cur_w.min(cur_h) * 0.498;
    let radius = (max_r + (inp.corner_radius - max_r) * smoothstep(0.14, 0.86, bloom)).min(max_r);

    let body = GlassShape::rounded(
        Vec2::new(cur_cx, cur_bottom - cur_h * 0.5),
        Vec2::new(cur_w * 0.5, cur_h * 0.5),
        radius,
        4.0,
    );

    // Refined, subtle surface-tension connection (`0..0.195s`):
    // gentle capillary fillet off the Dock bevel + delicate waist pinch-off + subtle pearl recoil.
    let meniscus_active = 1.0 - smoothstep(0.155, 0.200, t);
    let k_neck = 15.0 * s * (1.0 - smoothstep(0.048, 0.096, t));
    let k_dock = (16.5 * s * (1.0 - smoothstep(0.060, 0.138, t))
        + 8.5 * s * smoothstep(0.105, 0.155, t) * meniscus_active)
        .min(16.5 * s);

    let bead = if t < 0.195 {
        let recoil_t = ((t - 0.082) / (0.195 - 0.082)).clamp(0.0, 1.0);
        let waist_y = (cur_bottom + inp.dock_lip_y) * 0.5 - 0.5 * s;
        let sink_y = inp.dock_lip_y + 2.8 * s;
        let bead_y = waist_y + (sink_y - waist_y) * (recoil_t * recoil_t);
        let bead_x = inp.dock_origin_x + (cur_cx - inp.dock_origin_x) * (0.18 * (1.0 - recoil_t));
        let grow = smoothstep(0.0, 0.025, t);
        let shrink = 1.0 - smoothstep(0.55, 1.0, recoil_t);
        let bead_r = 3.8 * s * grow * shrink;
        [bead_x, bead_y, bead_r, 0.0]
    } else {
        [0.0; 4]
    };

    let open_alpha = smoothstep(0.0, 0.024, t).max(0.001);
    let mat_t = smoothstep(0.06, 0.78, bloom);

    LiquidMorphFrame {
        body,
        meniscus: [inp.dock_origin_x, inp.dock_lip_y, k_dock, k_neck],
        morph_fx: [open_alpha, mat_t, meniscus_active, 0.0],
        bead,
        bloom,
    }
}

/// Evaluates the fast, discreet, Apple-native closing animation (~110 ms):
/// subtle 5.5% scale-down + gentle 3.5px settle + crisp fade-out — ZERO droplet returning to Dock!
pub(super) fn compute_close_morph_frame(inp: CloseMorphInput) -> LiquidMorphFrame {
    let u = inp.close_t.clamp(0.0, 1.0);
    // Smooth cubic ease-out for instant responsiveness and effortless fade.
    let inv = 1.0 - u;
    let ease = 1.0 - inv * inv * inv;

    let scale_factor = 1.0 - 0.055 * ease;
    let cur_w = (inp.start_w * scale_factor).max(16.0 * inp.scale);
    let cur_h = (inp.start_h * scale_factor).max(16.0 * inp.scale);
    let cur_center_y = (inp.start_bottom - inp.start_h * 0.5) + 3.5 * inp.scale * ease;
    let cur_radius = (inp.start_radius * scale_factor).min(cur_w.min(cur_h) * 0.495);

    let body = GlassShape::rounded(
        Vec2::new(inp.start_cx, cur_center_y),
        Vec2::new(cur_w * 0.5, cur_h * 0.5),
        cur_radius,
        4.0,
    );

    let open_alpha = (1.0 - ease).max(0.001);
    LiquidMorphFrame {
        body,
        meniscus: [0.0; 4],
        morph_fx: [open_alpha, 1.0, 0.0, 0.0],
        bead: [0.0; 4],
        bloom: 1.0,
    }
}

/// Draws macOS-grade outer elevation shadow and crisp glass rim into the `HostBackdrop`
/// overlay ONCE per popup open (pure interior stays alpha=0 so live DWM glass shines through).
fn draw_live_menu_chrome(
    dst: &mut [u32],
    (w, h): (usize, usize),
    body: GlassShape,
    scale: f32,
    theme: &DockTheme,
) {
    dst.fill(0);
    let dark = theme.mode.is_dark();
    let key_x = -0.707_106_77_f32;
    let key_y = -0.707_106_77_f32;
    let rim_col = if dark {
        ColorRgb::WHITE
    } else {
        ColorRgb::new(0.985, 0.995, 1.0)
    };
    let hairline_col = ColorRgb::new(0.68, 0.71, 0.77);

    for y in 0..h {
        let py = y as f32 + 0.5 - body.center.y;
        let row = &mut dst[y * w..(y + 1) * w];
        for (x, dst_px) in row.iter_mut().enumerate() {
            let px = x as f32 + 0.5 - body.center.x;
            let (d, normal) = sdf_continuous_rect_with_grad(
                Vec2::new(px, py),
                body.half_size,
                body.corner_radius,
            );
            if d > 0.5 {
                let d_dip = d / scale;
                if d_dip > 32.0 {
                    continue;
                }
                let wide = (1.0 - (d_dip - normal.y * 4.5).max(0.0) / 27.0).clamp(0.0, 1.0);
                let tight = (1.0 - (d_dip - normal.y * 2.0).max(0.0) / 10.5).clamp(0.0, 1.0);
                let sh = ((if dark { 0.24 } else { 0.22 }) * wide * wide * wide
                    + (if dark { 0.14 } else { 0.11 }) * tight * tight)
                    * theme.glass.shadow_strength;
                if sh > 1e-3 {
                    *dst_px = pack_premul_argb(ColorRgb::new(0.0, 0.0, 0.0), sh);
                }
            } else {
                let depth_dip = (-d).max(0.0) / scale;
                if depth_dip > 2.2 {
                    continue;
                }
                let cov = (0.5 - d).clamp(0.0, 1.0);
                let across = normal.x * key_x + normal.y * key_y;
                let diag2 = across * across;
                let rim_t = (1.0 - depth_dip / 1.45).clamp(0.0, 1.0);
                let spec_a = (if dark { 0.22 } else { 0.34 } + 0.30 * diag2)
                    * rim_t
                    * cov
                    * theme.glass.rim_light_intensity;
                let mut px_out = pack_premul_argb(rim_col, spec_a);
                if !dark {
                    let hl_t = (1.0 - depth_dip / 1.15).clamp(0.0, 1.0);
                    px_out = blend_premul_over(
                        px_out,
                        pack_premul_argb(hairline_col, 0.32 * hl_t * cov),
                    );
                }
                *dst_px = px_out;
            }
        }
    }
}

fn draw_fallback_glass(
    mask: &[u32],
    dst: &mut [u32],
    (w, h): (usize, usize),
    tint: Option<[f32; 4]>,
    rim_light: f32,
) {
    let [r, g, b, opacity] = tint.unwrap_or([0.0; 4]);
    let tint = ColorRgb::new(r, g, b);
    dst.fill(0);
    // The popup always has transparent padding around its silhouette.
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let i = y * w + x;
            let coverage = (mask[i] >> 24) as f32 / 255.0;
            if coverage == 0.0 {
                continue;
            }
            let neighbors = mask[i - w]
                .min(mask[i + w])
                .min(mask[i - 1])
                .min(mask[i + 1]);
            let edge = (coverage - (neighbors >> 24) as f32 / 255.0).max(0.0);
            let base = pack_premul_argb(tint, coverage * opacity);
            dst[i] = blend_premul_over(
                base,
                pack_premul_argb(ColorRgb::WHITE, edge * 0.34 * rim_light),
            );
        }
    }
}

fn draw_selection(
    dst: &mut [u32],
    (w, h): (usize, usize),
    [x, y, rect_w, rect_h]: [f32; 4],
    radius: f32,
    strength: f32,
    accent: u32,
    clip_to_glass: Option<&[u32]>,
) {
    let half = Vec2::new(rect_w * 0.5, rect_h * 0.5);
    let cx = x + half.x;
    let cy = y + half.y;
    let radius = radius.min(half.x.min(half.y));
    let x0 = (x - 1.0).floor() as usize;
    let x1 = (x + rect_w + 1.0).ceil().min(w as f32) as usize;
    let y0 = (y - 1.0).floor() as usize;
    let y1 = (y + rect_h + 1.0).ceil().min(h as f32) as usize;
    let color = ColorRgb::from_xrgb(accent);
    for py in y0..y1 {
        let row = &mut dst[py * w..(py + 1) * w];
        for (px, dst_px) in row.iter_mut().enumerate().take(x1).skip(x0) {
            if clip_to_glass.is_some_and(|mask| mask[py * w + px] >> 24 < 190) {
                continue;
            }
            let point = Vec2::new(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy);
            let (d, _) = sdf_continuous_rect_with_grad(point, half, radius);
            let coverage = (0.5 - d).clamp(0.0, 1.0);
            let alpha = SELECTION_OPACITY * strength * coverage;
            *dst_px = blend_premul_over(*dst_px, pack_premul_argb(color, alpha));
        }
    }
}
#[inline]
fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = (abx * abx + aby * aby).max(1e-6);
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt()
}

/// Steps to the next or previous interactive entry, wrapping around the menu.
fn step_interactive_row<'a>(
    entries: impl IntoIterator<Item = &'a GlassMenuEntry>,
    current: Option<usize>,
    delta: isize,
) -> Option<usize> {
    let selectable: Vec<usize> = entries
        .into_iter()
        .enumerate()
        .filter_map(|(i, e)| e.is_interactive().then_some(i))
        .collect();
    if selectable.is_empty() {
        return None;
    }
    let next = match current.and_then(|cur| selectable.iter().position(|&i| i == cur)) {
        Some(pos) => {
            let len = selectable.len() as isize;
            let n = (pos as isize + delta).rem_euclid(len) as usize;
            selectable[n]
        }
        None => {
            if delta >= 0 {
                selectable[0]
            } else {
                *selectable.last().unwrap()
            }
        }
    };
    Some(next)
}

/// Returns the first (`first == true`) or last (`first == false`) interactive entry index.
fn edge_interactive_row<'a>(
    entries: impl IntoIterator<Item = &'a GlassMenuEntry>,
    first: bool,
) -> Option<usize> {
    let mut iter = entries
        .into_iter()
        .enumerate()
        .filter_map(|(i, e)| e.is_interactive().then_some(i));
    if first { iter.next() } else { iter.last() }
}

/// Type-ahead navigation: finds the next interactive entry after `current` (wrapping) whose
/// label starts with `typed` (case-insensitive).
fn type_ahead_row<'a>(
    entries: impl IntoIterator<Item = &'a GlassMenuEntry>,
    current: Option<usize>,
    typed: char,
) -> Option<usize> {
    if typed.is_control() || typed.is_whitespace() {
        return None;
    }
    let needle = typed.to_lowercase().next()?;
    let rows: Vec<&GlassMenuEntry> = entries.into_iter().collect();
    let len = rows.len();
    if len == 0 {
        return None;
    }
    let start = current.map_or(0, |cur| (cur + 1) % len);
    for step in 0..len {
        let idx = (start + step) % len;
        let entry = rows[idx];
        if !entry.is_interactive() {
            continue;
        }
        if let Some(first_ch) = entry.label().and_then(|s| s.chars().next())
            && first_ch.to_lowercase().next() == Some(needle)
        {
            return Some(idx);
        }
    }
    None
}

/// Bounded cross-open thread-local cache of rasterized menu icon masks (`GlyphCache<GlassMenuIcon>`).
fn cached_icon_mask(icon: GlassMenuIcon, r: f32) -> RenderedLabel {
    let side = icon_side(icon, r);
    if icon == GlassMenuIcon::None {
        return RenderedLabel {
            width: side,
            height: side,
            alpha: vec![0; side * side],
        };
    }
    thread_local! {
        static ICON_CACHE: RefCell<GlyphCache<GlassMenuIcon>> = RefCell::new(GlyphCache::new(128));
    }
    ICON_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let alpha = cache
            .get_or_insert_with(icon, side as u32, |ic, _| rasterize_icon_mask(ic, r).alpha)
            .to_vec();
        RenderedLabel {
            width: side,
            height: side,
            alpha,
        }
    })
}

/// Half as tall as a menu row's icon looks, in DIPs.
const ICON_RADIUS: f32 = 6.1;

/// How many pixels a side the mask of a menu row's icon is.
fn icon_side(icon: GlassMenuIcon, r: f32) -> usize {
    match icon {
        GlassMenuIcon::Web(_) => menu_marks::room(r / ICON_RADIUS),
        GlassMenuIcon::Profile(symbol) => profile_marks::side(symbol, profile_marks::MENU * r / ICON_RADIUS),
        _ => ((r * 1.3 + 3.0) * 2.0).ceil().max(12.0) as usize,
    }
}

/// The alpha mask of a menu row's icon, once for each size; `r` is half as tall as it looks.
fn rasterize_icon_mask(icon: GlassMenuIcon, r: f32) -> RenderedLabel {
    use mako_ui::cupertino as set;
    let side = icon_side(icon, r);
    let symbol = match icon {
        GlassMenuIcon::Web(mark) => {
            return RenderedLabel { width: side, height: side, alpha: menu_marks::mask(mark, menu_marks::Weight::Menu, r / ICON_RADIUS) };
        }
        GlassMenuIcon::Profile(symbol) => {
            return RenderedLabel { width: side, height: side, alpha: profile_marks::drawn(symbol, profile_marks::MENU * r / ICON_RADIUS).alpha };
        }
        GlassMenuIcon::None => return RenderedLabel { width: side, height: side, alpha: vec![0; side * side] },
        GlassMenuIcon::Emoji => return RenderedLabel { width: side, height: side, alpha: smiling_face(side, r) },
        GlassMenuIcon::Pin => set::PIN,
        GlassMenuIcon::Unpin => set::PIN_SLASH,
        GlassMenuIcon::Close | GlassMenuIcon::Quit => set::XMARK_CIRCLE,
        GlassMenuIcon::Taskbar => set::RECTANGLE_DOCK,
        GlassMenuIcon::Autostart => set::BOLT,
        GlassMenuIcon::Appearance => set::CIRCLE_LEFTHALF_FILL,
        GlassMenuIcon::Open => set::ARROW_UP_RIGHT_SQUARE,
        GlassMenuIcon::QuickLook => set::EYE,
        GlassMenuIcon::NewFolder => set::FOLDER_BADGE_PLUS,
        GlassMenuIcon::Cut => set::SCISSORS,
        GlassMenuIcon::Copy => set::DOC_ON_DOC,
        GlassMenuIcon::Paste => set::DOC_ON_CLIPBOARD,
        GlassMenuIcon::Rename => set::PENCIL,
        GlassMenuIcon::Trash => set::TRASH,
        GlassMenuIcon::Delete => set::TRASH_SLASH,
        GlassMenuIcon::Terminal => set::CHEVRON_LEFT_SLASH_CHEVRON_RIGHT,
        GlassMenuIcon::Reveal => set::VIEWFINDER,
        GlassMenuIcon::Info => set::INFO_CIRCLE,
        GlassMenuIcon::Tag => set::TAG,
        GlassMenuIcon::NewTab => set::PLUS_SQUARE_ON_SQUARE,
        GlassMenuIcon::Folder => set::FOLDER,
        GlassMenuIcon::File => set::DOC,
        GlassMenuIcon::Settings => set::GEAR_ALT,
        GlassMenuIcon::ForceQuit => set::XMARK_OCTAGON,
        GlassMenuIcon::Sleep => set::MOON,
        GlassMenuIcon::Restart | GlassMenuIcon::Refresh => set::ARROW_CLOCKWISE,
        GlassMenuIcon::Shutdown => set::POWER,
        GlassMenuIcon::Lock => set::LOCK,
        GlassMenuIcon::Hide => set::EYE_SLASH,
        GlassMenuIcon::ShowAll => set::MACWINDOW,
        GlassMenuIcon::Undo => set::ARROW_UTURN_LEFT,
        GlassMenuIcon::Redo => set::ARROW_UTURN_RIGHT,
        GlassMenuIcon::SelectAll => set::CHECKMARK_SQUARE,
        GlassMenuIcon::Search => set::SEARCH,
        GlassMenuIcon::Home => set::HOUSE,
        GlassMenuIcon::Desktop => set::RECTANGLE_DOCK,
        GlassMenuIcon::Downloads => set::ARROW_DOWN_CIRCLE,
        GlassMenuIcon::Computer => set::DESKTOPCOMPUTER,
        GlassMenuIcon::Minimize => set::MINUS_CIRCLE,
        GlassMenuIcon::Maximize => set::ARROW_UP_LEFT_ARROW_DOWN_RIGHT,
        // The set names these two after the half that is not filled.
        GlassMenuIcon::TileLeft => set::SQUARE_RIGHTHALF_FILL,
        GlassMenuIcon::TileRight => set::SQUARE_LEFTHALF_FILL,
        GlassMenuIcon::Center => set::SQUARE_SPLIT_2X1,
        GlassMenuIcon::Help => set::QUESTION_CIRCLE,
        GlassMenuIcon::ViewIcons => set::SQUARE_GRID_2X2,
        GlassMenuIcon::TabGroup => set::RECTANGLE_ON_RECTANGLE,
        GlassMenuIcon::ViewList => set::LIST_BULLET,
        GlassMenuIcon::ViewColumns => set::RECTANGLE_SPLIT_3X1,
    };
    let alpha = set::mask_at(symbol, side as u32, r * 2.35);
    RenderedLabel { width: side, height: side, alpha }
}

/// A face in a ring, `r` in radius, with the weight of the set's icons.
fn smiling_face(side: usize, r: f32) -> Vec<u8> {
    let (middle, line) = (side as f32 * 0.5, (r * 0.09).max(0.5));
    let of = |i: usize| {
        let (x, y) = ((i % side) as f32 + 0.5 - middle, (i / side) as f32 + 0.5 - middle);
        let ring = (x.hypot(y) - (r - line)).abs() - line;
        let eye = (x.abs() - r * 0.33).hypot(y + r * 0.22) - r * 0.13;
        // The lower part of a circle, its ends round.
        let (mx, my) = (x, y - r * 0.02);
        let (bend, open) = (r * 0.5, 1.05f32);
        let end = (mx.abs() - bend * open.sin()).hypot(my - bend * open.cos());
        let within = mx.abs().atan2(my) < open;
        let mouth = if within { (mx.hypot(my) - bend).abs() } else { end } - line;
        ((0.5 - ring.min(eye).min(mouth)).clamp(0.0, 1.0) * 255.0) as u8
    };
    (0..side * side).map(of).collect()
}

fn rasterize_checkmark_mask(size: f32) -> RenderedLabel {
    let stroke = (size * 0.19).clamp(0.8, 1.55);
    let side = ((size + stroke + 2.0) * 2.0).ceil().max(12.0) as usize;
    let cx = side as f32 * 0.5;
    let cy = side as f32 * 0.5 + 0.5;
    let ax = cx - size * 0.72;
    let ay = cy + size * 0.02;
    let bx = cx - size * 0.14;
    let by = cy + size * 0.58;
    let ex = cx + size * 0.78;
    let ey = cy - size * 0.56;
    let mut alpha = vec![0u8; side * side];

    for py in 0..side {
        let fy = py as f32 + 0.5;
        for px in 0..side {
            let fx = px as f32 + 0.5;
            let d1 = dist_to_segment(fx, fy, ax, ay, bx, by);
            let d2 = dist_to_segment(fx, fy, bx, by, ex, ey);
            let d = d1.min(d2) - stroke;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                alpha[py * side + px] = (cov * 255.0 + 0.5) as u8;
            }
        }
    }
    RenderedLabel {
        width: side,
        height: side,
        alpha,
    }
}

fn rasterize_submenu_chevron_mask(size: f32) -> RenderedLabel {
    let stroke = (size * 0.18).clamp(0.75, 1.45);
    let side = ((size + stroke + 2.0) * 2.0).ceil().max(12.0) as usize;
    let cx = side as f32 * 0.5;
    let cy = side as f32 * 0.5;
    let mut alpha = vec![0u8; side * side];

    for py in 0..side {
        let ly = py as f32 + 0.5 - cy;
        for px in 0..side {
            let lx = px as f32 + 0.5 - cx;
            let top =
                dist_to_segment(lx, ly, -size * 0.28, -size * 0.62, size * 0.34, 0.0) - stroke;
            let bot = dist_to_segment(lx, ly, size * 0.34, 0.0, -size * 0.28, size * 0.62) - stroke;
            let d = top.min(bot);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                alpha[py * side + px] = (cov * 255.0 + 0.5) as u8;
            }
        }
    }
    RenderedLabel {
        width: side,
        height: side,
        alpha,
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_text_mask(
    dst: &mut [u32],
    w: usize,
    h: usize,
    mask: &RenderedLabel,
    dst_x: usize,
    dst_y: usize,
    col: ColorRgb,
    opacity: f32,
    clip_to_glass: Option<&[u32]>,
) {
    let max_y = (dst_y + mask.height).min(h);
    let max_x = (dst_x + mask.width).min(w);
    if dst_x >= max_x || dst_y >= max_y {
        return;
    }
    let cr = (col.r.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let cg = (col.g.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let cb = (col.b.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let op = (opacity.clamp(0.0, 1.0) * 256.0 + 0.5) as u32;

    for y in dst_y..max_y {
        let my = y - dst_y;
        let m_row = &mask.alpha[my * mask.width..(my + 1) * mask.width];
        let d_row = &mut dst[y * w..(y + 1) * w];
        for x in dst_x..max_x {
            if clip_to_glass.is_some_and(|mask| mask[y * w + x] >> 24 < 200) {
                continue;
            }
            let a_raw = m_row[x - dst_x] as u32;
            if a_raw == 0 {
                continue;
            }
            let a = ((a_raw * op) >> 8).min(255);
            if a == 0 {
                continue;
            }
            let pr = (cr * a + 127) / 255;
            let pg = (cg * a + 127) / 255;
            let pb = (cb * a + 127) / 255;
            let src = (a << 24) | (pr << 16) | (pg << 8) | pb;
            d_row[x] = blend_premul_over(d_row[x], src);
        }
    }
}

#[cfg(test)]
pub(crate) use tests::menu_picture;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_styler::SELECTION_BLUE;

    /// A context menu at rest over `desktop`, with one row chosen, drawn offscreen to look at.
    pub(crate) fn menu_picture(
        gpu: &gpu::tests::HeadlessMenuGpu,
        theme: &DockTheme,
        desktop: &dyn Fn((u32, u32)) -> Vec<u32>,
    ) -> ((u32, u32), Vec<u32>) {
        let size = (340u32, 330u32);
        let (w, h) = (size.0 as usize, size.1 as usize);
        let desktop = desktop(size);
        let (radius, inset, pill_radius) = concentric_menu_radii(1.0);
        let area = [50.0, 36.0, 240.0, 9.0 * MENU_ITEM_HEIGHT_DIPS + 2.0 * inset];
        let (ink, behind) = crate::launcher::snapshots::behind_in(
            &desktop,
            size,
            area,
            theme,
            crate::glass_ink::MENU,
        );
        let center = Vec2::new(area[0] + area[2] * 0.5, area[1] + area[3] * 0.5);
        let body =
            GlassShape::rounded(center, Vec2::new(area[2] * 0.5, area[3] * 0.5), radius, 4.0);
        let chosen = 2;
        let row_y = |row: usize| area[1] + inset + row as f32 * MENU_ITEM_HEIGHT_DIPS;
        let mut over = vec![0u32; w * h];
        let font = OwnedFont::create_ui_font(13).unwrap();
        for (row, letters) in [9, 14, 7, 12, 17, 8, 11, 15, 6].into_iter().enumerate() {
            let name = "Abrir pasta nova no Mako"
                .chars()
                .take(letters)
                .collect::<String>();
            let label = rasterize_label(&font, &name, MENU_ITEM_HEIGHT_DIPS as i32).unwrap();
            let shade = if ink.light_text || row == chosen {
                1.0
            } else {
                0.08
            };
            let color = ColorRgb {
                r: shade,
                g: shade,
                b: shade,
            };
            blit_text_mask(
                &mut over,
                w,
                h,
                &label,
                72,
                row_y(row) as usize,
                color,
                0.95,
                None,
            );
        }
        let hover = [
            center.x,
            row_y(chosen) + MENU_ITEM_HEIGHT_DIPS * 0.5,
            area[2] * 0.5 - inset,
            MENU_ITEM_HEIGHT_DIPS * 0.5,
        ];
        let shade = f32::from(u8::from(ink.light_text));
        let text = gpu::GlassText {
            light: ink.light_text,
            shade,
            busy: behind.busy(),
            moving: false,
        };
        let material = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 1.0],
            [0.0; 4],
            hover,
            [pill_radius, 1.0],
            1.0,
            theme,
            &MenuPalette::for_dock_theme(theme),
        )
        .with_text(text, theme);
        let glass = gpu.render(size, &desktop, &over, material).unwrap();
        (size, crate::launcher::snapshots::over(&desktop, &glass))
    }

    const EVERY_ICON: [GlassMenuIcon; 47] = {
        use GlassMenuIcon as I;
        [
            I::Pin, I::Unpin, I::Close, I::Taskbar, I::Autostart, I::Appearance, I::Open, I::QuickLook, I::NewFolder,
            I::Cut, I::Copy, I::Paste, I::Rename, I::Trash, I::Delete, I::Terminal, I::Reveal, I::Info, I::Tag,
            I::NewTab, I::Folder, I::File, I::Settings, I::ForceQuit, I::Sleep, I::Restart, I::Shutdown, I::Lock,
            I::Hide, I::ShowAll, I::Undo, I::Redo, I::SelectAll, I::Search, I::Home, I::Downloads, I::Computer,
            I::Minimize, I::Maximize, I::TileLeft, I::TileRight, I::Center, I::Help, I::ViewIcons, I::ViewList,
            I::ViewColumns, I::TabGroup,
        ]
    };

    /// The menus' icons at 100 % and 200 %:
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows menu_icons_snapshot -- --ignored`
    #[test]
    #[ignore = "writes a PNG snapshot for manual review"]
    fn menu_icons_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR") else { return };
        let (w, h) = (48 * 12, 48 * 12);
        let mut rgb = vec![255u8; w * h * 3];
        for (half, scale) in [1.0f32, 2.0].into_iter().enumerate() {
            for (i, icon) in EVERY_ICON.into_iter().enumerate() {
                let mask = rasterize_icon_mask(icon, 6.1 * scale);
                let (x0, y0) = (i % 12 * 48 + 24 - mask.width / 2, (i / 12 + half * 6) * 48 + 24 - mask.height / 2);
                for (at, &a) in mask.alpha.iter().enumerate() {
                    let px = (y0 + at / mask.width) * w + x0 + at % mask.width;
                    rgb[px * 3..][..3].fill(255 - a);
                }
            }
        }
        let path = std::path::Path::new(&dir).join("menu-icons.png");
        std::fs::write(path, crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
    }

    /// Every menu icon has ink, is whole at every scale, and only those that mean the same look alike.
    #[test]
    fn every_menu_icon_is_drawn_whole() {
        let all = EVERY_ICON;
        for scale in [1.0, 1.25, 1.5, 2.0, 3.0] {
            let masks = all.map(|icon| rasterize_icon_mask(icon, 6.1 * scale));
            for (i, (icon, mask)) in all.iter().zip(&masks).enumerate() {
                let side = mask.width;
                let at = |x: usize, y: usize| mask.alpha[y * side + x];
                assert!(mask.alpha.iter().any(|&a| a > 120), "{icon:?} at {scale}");
                let cut = (0..side).any(|i| at(i, 0).max(at(0, i)).max(at(i, side - 1)).max(at(side - 1, i)) > 0);
                assert!(!cut, "{icon:?} is cut at {scale}");
                assert!(masks[..i].iter().all(|other| other.alpha != mask.alpha), "{icon:?} looks like another");
            }
        }
    }

    #[test]
    fn selection_blends_blue_and_respects_the_morph_mask() {
        let (w, h) = (72, 38);
        let mut frame = vec![0xFF_102030; w * h];
        frame[19 * w..].fill(0xFF_8090A0);
        let body = [4.0, 5.0, 64.0, 28.0];
        draw_selection(&mut frame, (w, h), body, 9.0, 1.0, SELECTION_BLUE, None);
        let blue = pack_premul_argb(ColorRgb::from_xrgb(SELECTION_BLUE), SELECTION_OPACITY);
        assert_eq!(frame[9 * w + 36], blend_premul_over(0xFF_102030, blue));
        assert_eq!(frame[29 * w + 36], blend_premul_over(0xFF_8090A0, blue));
        assert_eq!(frame[5 * w + 4], 0xFF_102030);
        let mut coverage = vec![u32::MAX; w * h];
        coverage[9 * w + 36] = 0;
        frame[9 * w + 36] = 0;
        draw_selection(
            &mut frame,
            (w, h),
            body,
            9.0,
            1.0,
            SELECTION_BLUE,
            Some(&coverage),
        );
        assert_eq!(frame[9 * w + 36], 0);
    }
    #[test]
    fn first_eight_frames_exclude_the_queue_priming_wake() {
        let begin = Instant::now();
        let period = Duration::from_millis(10);
        let mut timing = MorphTiming::default();
        timing.record(1, begin, 2);
        let first_latched = begin + Duration::from_millis(1);
        for frame in 2..=8 {
            timing.record(frame, first_latched + period * (frame - 2), 2);
        }
        assert_eq!(timing.first8_fps(), 0.0);
        timing.record(9, first_latched + period * 7, 2);
        assert!((timing.first8_fps() - 100.0).abs() < 1e-9);
        assert!((timing.fps(9, 2) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn menu_palette_keeps_text_readable_at_both_backdrop_extremes() {
        let luminance = |c: ColorRgb| {
            let linear = |v: f32| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        };
        let contrast = |a: ColorRgb, b: ColorRgb| {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        let selection = pack_premul_argb(ColorRgb::from_xrgb(SELECTION_BLUE), SELECTION_OPACITY);
        let over_white = ColorRgb::from_xrgb(blend_premul_over(u32::MAX, selection));
        assert!(contrast(ColorRgb::WHITE, over_white) >= 4.5);
        for theme in [DockTheme::light(), DockTheme::dark()] {
            let palette = MenuPalette::for_theme(theme.mode);
            let [r, g, b, opacity] = palette.tint;
            let curve = palette.tone_curve;
            for level in [0.0_f32, 1.0] {
                let blend = |value: f32, alpha: f32| {
                    ColorRgb::new(
                        value * (1.0 - alpha) + r * alpha,
                        value * (1.0 - alpha) + g * alpha,
                        value * (1.0 - alpha) + b * alpha,
                    )
                };
                let graded = curve.amplitude * level.powf(curve.exponent) + curve.offset;
                assert!(contrast(palette.text, blend(graded, opacity)) >= 4.5);
                assert!(contrast(palette.text, blend(level, palette.fallback_opacity)) >= 4.5);
            }
        }
    }

    #[test]
    fn row_hover_blend_crossfades_smoothly_without_step_jumps() {
        let row_top = 40.0;
        let row_h = 28.0;
        let half_h = 14.0;
        assert_eq!(row_hover_blend(row_top, row_h, 10.0, half_h, 1.0), 0.0);
        assert_eq!(row_hover_blend(row_top, row_h, 54.0, half_h, 1.0), 1.0);
        let mid = row_hover_blend(row_top, row_h, 40.0, half_h, 1.0);
        assert!(
            (mid - 0.5).abs() < 0.05,
            "expected smooth 50% midpoint, got {mid}"
        );
        assert!(row_hover_blend(row_top, row_h, 54.0, half_h, 0.5) < 0.55);
    }

    #[test]
    fn alt_closes_a_menu_and_held_since_before_does_not() {
        const TAB: usize = 0x09;
        let (menu, held) = (VK_MENU.0 as usize, 1 << 30);
        assert!(alt_pressed(menu, 1 | 1 << 29));
        assert!(!alt_pressed(menu, 1 | 1 << 29 | held));
        assert!(!alt_pressed(TAB, 1 | 1 << 29));
    }

    #[test]
    fn stray_lbutton_up_from_trigger_button_does_not_dismiss_or_blind_click() {
        // Trigger button was clicked on WM_LBUTTONDOWN; menu opened with `saw_lbutton_down = false`.
        // Releasing LMB outside the menu capsule must NOT dismiss the newly opened popup.
        assert!(!should_dismiss_on_lbutton_up(false, false));
        assert!(!should_dismiss_on_lbutton_up(false, true));
        // Blind release over row 0 without hovering/pressing must NOT activate row 0.
        assert!(!should_activate_on_lbutton_up(false, None, None, 0));
        // Deliberate press-drag-release into hovered row 2 activates row 2.
        assert!(should_activate_on_lbutton_up(false, None, Some(2), 2));
        // Normal press inside menu then release outside dismisses; release on same row activates.
        assert!(should_dismiss_on_lbutton_up(true, false));
        assert!(should_activate_on_lbutton_up(true, Some(1), Some(1), 1));
        // Also with the mouse still since the menu opened: nothing is lit, and the click counts.
        assert!(should_activate_on_lbutton_up(true, Some(1), None, 1));
        assert!(!should_activate_on_lbutton_up(true, Some(1), Some(2), 2));
    }

    #[test]
    fn fade_morph_keeps_final_geometry_and_standard_menu_flag() {
        let frame = compute_fade_morph_frame(140.0, 180.0, 220.0, 260.0, 20.0, 0.45);
        assert_eq!(frame.body.center, Vec2::new(140.0, 180.0));
        assert_eq!(frame.body.half_size, Vec2::new(110.0, 130.0));
        assert_eq!(frame.body.corner_radius, 20.0);
        assert_eq!(frame.meniscus, [0.0; 4]);
        assert_eq!(frame.bead, [0.0; 4]);
        assert!((frame.morph_fx[0] - 0.45).abs() < 1e-6);
        assert_eq!(frame.morph_fx[1], 1.0);
        assert_eq!(frame.morph_fx[2], 0.0);
        assert_eq!(frame.morph_fx[3], 1.0);
    }

    #[test]
    fn submenu_origin_aligns_with_row_and_flips_cleanly_to_left_without_overlap() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let parent = ScreenRect::new(400, 300, 220, 300);
        let (x, y) = compute_submenu_origin(parent, 420, (160, 210), monitor, 6, 8, 4);
        assert_eq!(x, parent.right() + 4);
        assert_eq!(y, 414);

        // Near right edge -> flips cleanly to the LEFT of `parent`, never overlapping `parent`.
        let parent_right_edge = ScreenRect::new(1650, 300, 220, 300);
        let (lx, ly) = compute_submenu_origin(parent_right_edge, 420, (160, 210), monitor, 6, 8, 4);
        assert_eq!(lx, parent_right_edge.x - 160 - 4);
        assert!(lx + 160 <= parent_right_edge.x);
        assert_eq!(ly, 414);
    }

    #[test]
    fn menu_palette_destructive_matches_theme_tokens() {
        let light = MenuPalette::for_theme(shell_core::DockThemeMode::Light);
        let dark = MenuPalette::for_theme(shell_core::DockThemeMode::Dark);
        assert_eq!(
            light.destructive,
            ColorRgb::from_xrgb(mako_ui::ThemeTokens::light().destructive & 0x00FF_FFFF)
        );
        assert_eq!(
            dark.destructive,
            ColorRgb::from_xrgb(mako_ui::ThemeTokens::dark().destructive & 0x00FF_FFFF)
        );
    }

    #[test]
    fn menu_columns_place_checkmarks_left_and_adapt_to_icons_and_submenus() {
        let plain = compute_menu_columns(6.0, 1.0, false, false, false);
        assert_eq!(plain.check_cx_offset, None);
        assert_eq!(plain.icon_cx_offset, None);
        assert_eq!(plain.text_x_offset, 18.0);
        assert_eq!(plain.shortcut_right_pad_dips, 14.0);

        let checks_only = compute_menu_columns(6.0, 1.0, true, false, false);
        assert!(checks_only.check_cx_offset.is_some());
        assert_eq!(checks_only.icon_cx_offset, None);
        assert!(checks_only.check_cx_offset.unwrap() < checks_only.text_x_offset);

        let icons_only = compute_menu_columns(6.0, 1.0, false, true, true);
        assert_eq!(icons_only.check_cx_offset, None);
        assert!(icons_only.icon_cx_offset.is_some());
        assert!(icons_only.icon_cx_offset.unwrap() < icons_only.text_x_offset);
        assert_eq!(icons_only.shortcut_right_pad_dips, 26.0);

        let both = compute_menu_columns(6.0, 1.0, true, true, true);
        assert!(both.check_cx_offset.unwrap() < both.icon_cx_offset.unwrap());
        assert!(both.icon_cx_offset.unwrap() < both.text_x_offset);
    }

    #[test]
    fn keyboard_navigation_skips_disabled_and_sections_and_supports_home_end_type_ahead() {
        let item = |id: u32, label: &str, enabled: bool| GlassMenuEntry::Item {
            id,
            label: label.to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: None,
            checked: false,
            destructive: false,
            enabled,
        };
        let entries = vec![
            GlassMenuEntry::section("View"),
            item(1, "All Processes", true),
            item(2, "Disabled Action", false),
            GlassMenuEntry::Separator,
            item(3, "Quit Process", true),
            item(4, "Active Processes", true),
        ];

        // Home / End skip Section and Disabled rows.
        assert_eq!(edge_interactive_row(&entries, true), Some(1));
        assert_eq!(edge_interactive_row(&entries, false), Some(5));

        // Down from row 1 skips disabled row 2 and separator row 3 -> lands on 4.
        assert_eq!(step_interactive_row(&entries, Some(1), 1), Some(4));
        // Up from row 4 skips separator and disabled -> lands on 1.
        assert_eq!(step_interactive_row(&entries, Some(4), -1), Some(1));

        // Type-ahead 'd' ignores disabled row 2.
        assert_eq!(type_ahead_row(&entries, Some(1), 'd'), None);
        // Type-ahead 'q' jumps to row 4 ("Quit Process").
        assert_eq!(type_ahead_row(&entries, Some(1), 'q'), Some(4));
        // Type-ahead 'a' cycles between row 1 ("All Processes") and row 5 ("Active Processes").
        assert_eq!(type_ahead_row(&entries, Some(1), 'a'), Some(5));
        assert_eq!(type_ahead_row(&entries, Some(5), 'a'), Some(1));
    }

    #[test]
    fn cached_icon_mask_reuses_rasterized_entries_bit_for_bit() {
        let direct = rasterize_icon_mask(GlassMenuIcon::Settings, 6.1);
        let first = cached_icon_mask(GlassMenuIcon::Settings, 6.1);
        let second = cached_icon_mask(GlassMenuIcon::Settings, 6.1);
        assert_eq!(first.width, direct.width);
        assert_eq!(first.height, direct.height);
        assert_eq!(first.alpha, direct.alpha);
        assert_eq!(second.alpha, direct.alpha);
    }
}

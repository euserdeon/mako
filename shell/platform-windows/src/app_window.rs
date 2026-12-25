//! Reusable native borderless Win32 application window host for Mako apps (`MakoAppWindow`).
//!
//! Provides standardized macOS-style window framing without code duplication across Finder,
//! future Settings, and any upcoming Mako native apps:
//! - `WS_OVERLAPPEDWINDOW` with `WM_NCCALCSIZE -> 0` (preserving DWM shadows, `DWMWCP_ROUND`
//!   rounded corners, Aero Snap, and maximized invisible-border inset)
//! - `WM_NCHITTEST` wired directly to `mako_chrome::ChromeHitTarget` (8-edge resize + `HTCAPTION`)
//! - Live Windows 11 DirectComposition Tidal Glass `HostBackdrop` with automatic dirty-rect GDI
//!   `DIBSection` + `BitBlt` fallback
//! - Coalesced hardware-VSync animation pacer (`DwmVsyncPacer`) and thread-safe wake handle

pub(crate) mod hosted;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mako_chrome::{
    ChromeHitTarget, ChromeLayout, ResizeEdge, TrafficLightKind, TrafficLightMetrics,
    WindowCapabilities,
};
use shell_core::{GlassProfile, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetDC, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
    MonitorFromWindow, ReleaseDC, ScreenToClient, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
    TrackMouseEvent, VK_ADD, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F2,
    VK_F5, VK_F11, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_NUMPAD0, VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR,
    VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW,
    DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetClientRect, GetCursorPos,
    GetForegroundWindow, GetMessageW, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, HICON, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT,
    HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IDC_IBEAM, IDC_SIZENS, IDC_SIZEWE,
    IMAGE_ICON, IsIconic, IsWindowVisible, IsZoomed, KillTimer, LR_DEFAULTCOLOR, LR_SHARED,
    LoadCursorW, LoadImageW, MINMAXINFO, MSG, NCCALCSIZE_PARAMS, PostMessageW, PostQuitMessage,
    RegisterClassExW, SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SM_CXFRAME, SM_CXICON,
    SM_CXPADDEDBORDER, SM_CXSMICON, SM_CYFRAME, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_METRICS_INDEX, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    TranslateMessage, WINDOW_STYLE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_KEYUP,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_NULL, WM_PAINT, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_SETCURSOR,
    WM_SETTINGCHANGE, WM_SIZE, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
    WM_XBUTTONDBLCLK, WM_XBUTTONDOWN, WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_NOREDIRECTIONBITMAP,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_THICKFRAME,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetWindowLongW, SetWindowLongW, WINDOWPOS, WM_WINDOWPOSCHANGING,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::app_kit::input::whole_character;
use crate::comp_backdrop::{HostBackdrop, says_gone};
use crate::dcomp::DCompContext;
use crate::dpi::primary_monitor_metrics;
use crate::gdi_dib::DibSurface;
use crate::gpu::Gone;
use crate::ole_drag::OleInitGuard;
use crate::tracker::to_wide_null;
use crate::window::DwmVsyncPacer;

const DWMWA_COLOR_NONE_VALUE: u32 = 0xFFFF_FFFE;

/// Chooses the Windows 11 DWM corner preference for a Mako app window.
///
/// When Mako draws its own Golden Gate 26dp squircle clip and layered shadow (`custom_shadow`),
/// requesting `DWMWCP_ROUND` keeps Windows 11's native 8dp `CWindowBorder` drop shadow alive
/// even with `DWMNCRP_DISABLED`, punching a lighter 8dp corner cutout inside our 26dp shadow.
/// `DWMWCP_DONOTROUND` suppresses DWM's native drop shadow completely while keeping
/// `WS_OVERLAPPEDWINDOW` (Aero Snap, tiling, and window animations).
const fn dwm_corner_preference(custom_shadow: bool) -> DWM_WINDOW_CORNER_PREFERENCE {
    if custom_shadow {
        DWMWCP_DONOTROUND
    } else {
        DWMWCP_ROUND
    }
}

fn set_dwm_corner_preference(hwnd: HWND, corner_pref: DWM_WINDOW_CORNER_PREFERENCE) {
    // SAFETY: Optional DWM attribute; safely ignored on older Windows 10 builds.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner_pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast::<c_void>(),
            std::mem::size_of_val(&corner_pref) as u32,
        )
    };
}

/// Applies Windows 11's native rounded corners for windows using the system frame fallback.
/// Returns the corner preference it set.
pub(crate) fn apply_system_rounded_corners(hwnd: HWND) -> DWM_WINDOW_CORNER_PREFERENCE {
    let corners = dwm_corner_preference(false);
    set_dwm_corner_preference(hwnd, corners);
    corners
}

/// The style of a window that fills its whole display: no title bar and no resize frame, which
/// is how Windows and the shell tell a window in full screen from a maximized one. Everything
/// else stays, the maximized state too, to be given back as it was.
pub(crate) const fn full_screen_style(style: u32) -> u32 {
    style & !(WS_CAPTION.0 | WS_THICKFRAME.0)
}

/// Whether a Mako app window with `style` is in full screen: otherwise it always has a title
/// bar (`WM_NCCALCSIZE` only hides it).
pub(crate) const fn is_full_screen_style(style: u32) -> bool {
    style & WS_CAPTION.0 != WS_CAPTION.0
}

/// Keeps a window in full screen on `display`, all of it: whatever moves or sizes it (a change
/// of the work area that Windows lays maximized windows out again for, Aero Snap, a shortcut)
/// lands on the whole display again. A change of order or of the frame alone is left as it is.
pub(crate) fn keep_on_display(pos: &mut WINDOWPOS, display: ScreenRect) {
    let fixed = SWP_NOMOVE | SWP_NOSIZE;
    if pos.flags & fixed == fixed || display.is_empty() {
        return;
    }
    pos.x = display.x;
    pos.y = display.y;
    pos.cx = display.width;
    pos.cy = display.height;
    pos.flags &= !fixed;
}

/// The whole of the display `hwnd` is on, menu bar and Dock included.
fn display_rect(hwnd: HWND) -> Option<ScreenRect> {
    // SAFETY: Plain reads of the monitor the window is on.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `mi` is a valid, sized output struct.
    (!hmon.is_invalid() && unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool()).then(|| {
        let r = mi.rcMonitor;
        ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    })
}

fn window_style(hwnd: HWND) -> u32 {
    // SAFETY: Plain read.
    unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 }
}

/// Where and how a window was before it went full screen, to be given back.
#[derive(Clone, Copy, Debug)]
struct BeforeFullScreen {
    style: u32,
    rect: ScreenRect,
}

/// Attaches Mako's Golden Gate 26dp layered shadow and disables Windows' smaller 8dp DWM
/// non-client border, frame, and native drop shadow so the WinRT squircle clip shapes the
/// window cleanly without a double-shadow cutout at the corners.
/// Returns the corner preference it set.
pub(crate) fn apply_golden_gate_frame(
    hwnd: HWND,
    corner_radius_dip: f32,
    dark_mode: bool,
) -> DWM_WINDOW_CORNER_PREFERENCE {
    let custom_shadow = std::env::var_os("MAKO_SETTINGS_SYSTEM_FRAME").is_none()
        && crate::settings_shadow::attach(hwnd, corner_radius_dip, dark_mode);
    if custom_shadow {
        let policy = windows::Win32::Graphics::Dwm::DWMNCRP_DISABLED;
        // SAFETY: Optional DWM attribute on this thread's window.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWA_NCRENDERING_POLICY,
                (&policy as *const windows::Win32::Graphics::Dwm::DWMNCRENDERINGPOLICY)
                    .cast::<c_void>(),
                std::mem::size_of_val(&policy) as u32,
            )
        };
    }
    let corners = dwm_corner_preference(custom_shadow);
    set_dwm_corner_preference(hwnd, corners);
    let none = DWMWA_COLOR_NONE_VALUE;
    // SAFETY: Drops the 1px Win11 border that would trace the smaller system corner.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            windows::Win32::Graphics::Dwm::DWMWA_BORDER_COLOR,
            (&none as *const u32).cast::<c_void>(),
            std::mem::size_of_val(&none) as u32,
        )
    };
    corners
}

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_APP_WINDOW_WAKE: u32 = 0x8000 + 24;
const WM_APP_WINDOW_VSYNC: u32 = 0x8000 + 25;
const WM_APP_FOCUS_RESTORE: u32 = 0x8000 + 26;
const SMOKE_TIMER_ID: usize = 2;
/// The driver took the graphics device away.
const WM_APP_DEVICE_GONE: u32 = 0x8000 + 0x6E;
const RENEW_TIMER_ID: usize = 3;
/// A driver being updated leaves no device to be had for some seconds: another is asked for this
/// often.
const RENEW_EVERY: Duration = Duration::from_millis(500);
/// After so long without one the window is left to do without.
const LONGEST_WITHOUT: Duration = Duration::from_secs(60);

/// A window button drawn by one of Mako's own apps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowButtonKind {
    Close = 1,
    Minimize = 2,
    Maximize = 3,
}

/// The registered message the shell sends a Mako app window to ask which window button is at
/// a screen point (`lparam` packs it like `WM_NCHITTEST`); the answer is a [`WindowButtonKind`]
/// as a number, or 0. The apps draw their own traffic lights inside the client area, so
/// Windows itself has no idea they are buttons.
pub(crate) fn window_button_query_message() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    // SAFETY: Registers (or looks up) a process-independent message id.
    *ID.get_or_init(|| unsafe {
        windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(windows::core::w!(
            "MakoWindowButtonAt"
        ))
    })
}

pub(crate) fn apps_use_light_theme_dword_is_dark(dword: u32) -> bool {
    dword == 0
}

/// Grants foreground-window activation rights to an existing single-instance process before
/// handing off an IPC activation/navigation command.
pub fn allow_foreground_handoff() {
    // SAFETY: Standard Win32 foreground handoff from a freshly launched process.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Reads Windows' App Theme (`HKCU\...\Personalize\AppsUseLightTheme`) with strict `REG_DWORD`
/// validation (`0` = Dark, non-zero or missing = Light fallback).
pub fn windows_apps_use_dark_theme() -> bool {
    let mut reg_type = REG_VALUE_TYPE::default();
    let mut val: u32 = 1;
    let mut cb_data: u32 = std::mem::size_of::<u32>() as u32;
    // SAFETY: Standard read-only registry query for Windows app theme preference.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            Some(&mut reg_type),
            Some((&raw mut val).cast()),
            Some(&mut cb_data),
        )
    }
    .is_ok();
    if ok && reg_type == REG_DWORD && cb_data == std::mem::size_of::<u32>() as u32 {
        apps_use_light_theme_dword_is_dark(val)
    } else {
        false
    }
}

pub(crate) fn is_immersive_color_section(section: Option<&str>) -> bool {
    match section {
        None => true,
        Some(sec) => sec.eq_ignore_ascii_case("ImmersiveColorSet"),
    }
}

/// Whether a `WM_SETTINGCHANGE` `lparam` names the app theme section (or nothing).
pub(crate) fn is_immersive_color_or_null(lparam: LPARAM) -> bool {
    if lparam.0 == 0 {
        return true;
    }
    let ptr = lparam.0 as *const u16;
    let mut len = 0usize;
    // SAFETY: `WM_SETTINGCHANGE` `lparam` points to a NUL-terminated UTF-16 string inside WndProc.
    let section = unsafe {
        while len < 128 && *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    };
    is_immersive_color_section(Some(&section))
}

/// Native modifier flags passed with Mako app window input events.
#[derive(Debug, Clone, Copy, Default)]
pub struct WinModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Desired mouse cursor shape set on `WM_SETCURSOR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WinCursor {
    #[default]
    Arrow,
    ResizeEw,
    /// Up and down: the lower edge of an event among the hours.
    ResizeNs,
    Text,
    /// A system cursor by its `IDC_*` number, as a web page asks for one.
    System(u16),
    /// A cursor by its handle (a web page's own picture), which stays its owner's.
    Handle(usize),
    /// No cursor over the window: a web page hid it (a film playing).
    Hidden,
}

/// Puts up `shape` as the cursor now.
fn apply_cursor(shape: WinCursor) {
    let idc = match shape {
        WinCursor::Hidden => {
            // SAFETY: No cursor until the next `WM_SETCURSOR` says otherwise.
            unsafe { SetCursor(None) };
            return;
        }
        WinCursor::Handle(handle) => {
            // SAFETY: A live cursor handle its owner keeps while it is shown.
            unsafe { SetCursor(Some(windows::Win32::UI::WindowsAndMessaging::HCURSOR(handle as *mut core::ffi::c_void))) };
            return;
        }
        WinCursor::Arrow => IDC_ARROW,
        WinCursor::ResizeEw => IDC_SIZEWE,
        WinCursor::ResizeNs => IDC_SIZENS,
        WinCursor::Text => IDC_IBEAM,
        // MAKEINTRESOURCE of the cursor's number.
        WinCursor::System(id) => PCWSTR(std::ptr::without_provenance(id as usize)),
    };
    // SAFETY: A shared system cursor, set on this thread.
    if let Ok(cur) = unsafe { LoadCursorW(None, idc) } {
        unsafe { SetCursor(Some(cur)) };
    }
}

/// Configuration for creating a standardized borderless `MakoAppWindow`.
#[derive(Debug, Clone)]
pub struct AppWindowConfig {
    pub class_name: String,
    pub title: String,
    pub initial_rect: ScreenRect,
    /// Minimum track size in DIPs (scaled by window DPI in `WM_GETMINMAXINFO`).
    pub min_size: (i32, i32),
    pub dark_mode: bool,
    pub enable_glass_backdrop: bool,
    /// Uses macOS 27 Golden Gate 26dp corners + custom layered shadow (`SettingsShadow`) +
    /// vibrant wallpaper backdrop instead of Windows 11's smaller DWM border.
    pub golden_gate_frame: bool,
    pub accept_drops: bool,
    /// Automatically call `SetCapture` on `WM_LBUTTONDOWN`. Disable for apps that take pointer
    /// capture explicitly only during drag gestures (sliders, popups, column resizes).
    pub auto_capture_on_lbutton: bool,
    pub capabilities: WindowCapabilities,
}

impl Default for AppWindowConfig {
    fn default() -> Self {
        Self {
            class_name: "MakoAppWindow".to_string(),
            title: "Mako".to_string(),
            initial_rect: ScreenRect::new(160, 120, 960, 640),
            min_size: (480, 320),
            dark_mode: true,
            enable_glass_backdrop: true,
            golden_gate_frame: true,
            accept_drops: false,
            auto_capture_on_lbutton: true,
            capabilities: WindowCapabilities::STANDARD,
        }
    }
}

impl AppWindowConfig {
    /// Preset for Mako Settings (`MakoSettingsWindow`).
    pub(crate) fn settings(rect: ScreenRect, dark_mode: bool, enable_glass_backdrop: bool) -> Self {
        Self {
            class_name: "MakoSettingsWindow".to_string(),
            title: "Mako Settings".to_string(),
            initial_rect: rect,
            min_size: (680, 420),
            dark_mode,
            enable_glass_backdrop,
            golden_gate_frame: true,
            accept_drops: false,
            auto_capture_on_lbutton: false,
            capabilities: WindowCapabilities::STANDARD,
        }
    }

    /// Preset for Mako Calendar (`MakoCalendarWindow`).
    pub(crate) fn calendar(rect: ScreenRect, dark_mode: bool, enable_glass_backdrop: bool) -> Self {
        Self {
            class_name: "MakoCalendarWindow".to_string(),
            title: "Mako Calendar".to_string(),
            initial_rect: rect,
            min_size: (880, 560),
            dark_mode,
            enable_glass_backdrop,
            golden_gate_frame: true,
            accept_drops: false,
            auto_capture_on_lbutton: false,
            capabilities: WindowCapabilities::STANDARD,
        }
    }

    /// Preset for Mako Notes (`MakoNotesWindow`).
    pub(crate) fn notes(rect: ScreenRect, dark_mode: bool, enable_glass_backdrop: bool) -> Self {
        Self {
            class_name: "MakoNotesWindow".to_string(),
            title: "Mako Notes".to_string(),
            initial_rect: rect,
            min_size: (640, 420),
            dark_mode,
            enable_glass_backdrop,
            golden_gate_frame: true,
            accept_drops: true,
            auto_capture_on_lbutton: false,
            capabilities: WindowCapabilities::STANDARD,
        }
    }

    /// Preset for Mako Space (`MakoSpaceWindow`).
    pub(crate) fn space(rect: ScreenRect, dark_mode: bool, enable_glass_backdrop: bool) -> Self {
        Self {
            class_name: "MakoSpaceWindow".to_string(),
            title: "Mako Space".to_string(),
            initial_rect: rect,
            min_size: (820, 540),
            dark_mode,
            enable_glass_backdrop,
            golden_gate_frame: true,
            accept_drops: false,
            auto_capture_on_lbutton: false,
            capabilities: WindowCapabilities::STANDARD,
        }
    }

    /// Preset for Activity Monitor (`MakoActivityWindow`).
    pub(crate) fn activity(rect: ScreenRect, dark_mode: bool, enable_glass_backdrop: bool) -> Self {
        Self {
            class_name: "MakoActivityWindow".to_string(),
            title: "Activity Monitor".to_string(),
            initial_rect: rect,
            min_size: (860, 520),
            dark_mode,
            enable_glass_backdrop,
            golden_gate_frame: true,
            accept_drops: false,
            auto_capture_on_lbutton: false,
            capabilities: WindowCapabilities::STANDARD,
        }
    }
}

/// Converts a minimum window size in DIPs into physical pixels at `dpi`.
pub(crate) fn min_track_size_for_dpi(min_size_dips: (i32, i32), dpi: u32) -> (i32, i32) {
    let scale = dpi.max(96) as f32 / 96.0;
    (
        (min_size_dips.0 as f32 * scale).round() as i32,
        (min_size_dips.1 as f32 * scale).round() as i32,
    )
}

/// Standard hit-test helper combining 8-edge resize borders (when not maximized), traffic lights,
/// and titlebar drag area for Mako native apps.
#[allow(clippy::too_many_arguments)]
pub(crate) fn standard_chrome_hit_test(
    width: f32,
    height: f32,
    scale: f32,
    resizable: bool,
    maximized: bool,
    local_x: f32,
    local_y: f32,
    traffic_light: Option<TrafficLightKind>,
    is_drag: bool,
) -> ChromeHitTarget {
    if resizable
        && !maximized
        && let Some(edge) = ChromeLayout::hit_test_resize_edge_bounds(
            width,
            height,
            (TrafficLightMetrics::MACOS_STANDARD.resize_border * scale)
                .round()
                .max(4.0),
            local_x,
            local_y,
        )
    {
        return ChromeHitTarget::Resize(edge);
    }
    if let Some(light) = traffic_light {
        return ChromeHitTarget::TrafficLight(light);
    }
    if is_drag {
        ChromeHitTarget::DragArea
    } else {
        ChromeHitTarget::Client
    }
}

thread_local! {
    /// Minimum size in DIPs for the window currently being created (`WM_GETMINMAXINFO` can arrive
    /// during `CreateWindowExW` before `GWLP_USERDATA` is attached).
    static PENDING_MIN_SIZE: Cell<(i32, i32)> = const { Cell::new((480, 320)) };
    /// Suppresses re-posting `WM_CAPTURECHANGED` when caused synchronously by `release_pointer`.
    static RELEASING_CAPTURE: Cell<bool> = const { Cell::new(false) };
}

/// The executable's own application icon (resource id 1) at a system icon size, if it has
/// one; otherwise Windows falls back to the generic application icon.
fn app_icon(module: HMODULE, metric: SYSTEM_METRICS_INDEX) -> HICON {
    // SAFETY: Reads a system metric and loads a shared icon from this module's resources
    // (`LR_SHARED` avoids leaking handles if the class is already registered).
    unsafe {
        let size = GetSystemMetrics(metric);
        LoadImageW(
            Some(module.into()),
            PCWSTR(std::ptr::without_provenance(1)), // MAKEINTRESOURCE(1)
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR | LR_SHARED,
        )
    }
    .map(|handle| HICON(handle.0))
    .unwrap_or_default()
}

/// High-level events dispatched by `MakoAppWindow`.
#[derive(Debug, Clone)]
pub enum AppWindowEvent {
    MouseMove {
        x: f32,
        y: f32,
        mods: WinModifiers,
    },
    MouseLeave,
    CaptureLost,
    MouseDown {
        x: f32,
        y: f32,
        button: u8,
        mods: WinModifiers,
    },
    MouseUp {
        x: f32,
        y: f32,
        button: u8,
        mods: WinModifiers,
    },
    DoubleClick {
        x: f32,
        y: f32,
        mods: WinModifiers,
    },
    Wheel {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        mods: WinModifiers,
    },
    KeyDown {
        vk: u16,
        mods: WinModifiers,
    },
    KeyUp {
        vk: u16,
        mods: WinModifiers,
    },
    Char(char),
    Resized {
        width: u32,
        height: u32,
        dpi_scale: f32,
        maximized: bool,
    },
    /// The window was minimized (`WM_SIZE` with `IsIconic == true`).
    Minimized,
    FocusChanged(bool),
    /// Windows switched between light and dark app mode.
    SystemThemeChanged(bool),
    /// Windows switched its client-area animation preference (`SPI_SETCLIENTAREAANIMATION`).
    SystemMotionChanged(bool),
    /// The desktop wallpaper changed.
    WallpaperChanged,
    /// The user finished moving or resizing the window.
    MoveFinished,
    ExternalDrop(Vec<PathBuf>),
    WorkerWake,
    AnimationTick,
    SmokeTimeout,
    PaintRequested,
    CloseRequested,
}

/// Continuation invoked after a deferred modal task completes (with `wnd_proc` borrow released).
pub type ModalContinuation = Box<dyn FnOnce(&mut MakoAppWindow, &mut dyn AppWindowHandler)>;

/// Deferred modal task executed outside `DispatchMessageW` so `app_wnd_proc` stays re-entrant.
pub type ModalTask = Box<dyn FnOnce() -> Option<ModalContinuation>>;

/// Safe callback handler implemented by Mako app binaries (`finder-bin`, future `settings-bin`).
pub trait AppWindowHandler {
    fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget;
    fn cursor_shape(&self) -> WinCursor;
    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent);
    /// Optional hook to dequeue modal operations (context menus, OLE drag-out) outside `DispatchMessageW`.
    fn take_deferred_modal(&mut self, _window: &mut MakoAppWindow) -> Option<ModalTask> {
        None
    }
    /// Sees every window message before the window does, for an app that hands some of them on
    /// as they are (Sonari gives a page its mouse). `Some` is the message's answer and the
    /// window does nothing more with it.
    fn raw_message(
        &mut self,
        _window: &mut MakoAppWindow,
        _msg: u32,
        _wparam: usize,
        _lparam: isize,
    ) -> Option<isize> {
        None
    }
}

/// Thread-safe handle allowing background worker threads to wake the Win32 `GetMessageW` loop.
#[derive(Debug, Clone, Copy)]
pub struct AppWakeHandle(isize);

impl AppWakeHandle {
    pub(crate) fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    pub fn wake(self) {
        if self.0 != 0 {
            let hwnd = self.hwnd();
            // SAFETY: `PostMessageW` is thread-safe and delivers `WM_APP_WINDOW_WAKE` asynchronously.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_APP_WINDOW_WAKE, WPARAM(0), LPARAM(0)) };
        }
    }

    #[cfg(test)]
    pub(crate) const fn noop_for_test() -> Self {
        Self(0)
    }
}

/// The device a window with glass is drawn with, as it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Device {
    There,
    /// The driver took it away, and another took its place just now: nothing drawn before is left.
    Anew,
    /// It is gone, and there is no other yet. The window is painted again when there may be.
    Awaited,
    /// It is gone, and none came for too long.
    Missing,
}

/// How a window waits for a device.
#[derive(Clone, Copy, Debug)]
struct Awaiting {
    since: Instant,
    /// When one was asked for last.
    asked: Option<Instant>,
}

impl Awaiting {
    /// What to do about it at `now`: ask (`None`), or what there is to say meanwhile.
    fn answer(self, now: Instant) -> Option<Device> {
        // A bit early is on time: the timer's own steps are 16 ms.
        let soon = self.asked.is_some_and(|asked| now.duration_since(asked) + Duration::from_millis(20) < RENEW_EVERY);
        soon.then(|| self.without(now))
    }

    /// What there is to say while there is none.
    fn without(self, now: Instant) -> Device {
        if now.duration_since(self.since) >= LONGEST_WITHOUT { Device::Missing } else { Device::Awaited }
    }
}

/// Standardized native borderless Win32 window host for Mako desktop applications.
pub struct MakoAppWindow {
    hwnd: HWND,
    min_size: (i32, i32),
    golden_gate_frame: bool,
    auto_capture_on_lbutton: bool,
    resizable: bool,
    dib: Option<DibSurface>,
    host_backdrop: Option<HostBackdrop>,
    dcomp_ctx: Option<Arc<DCompContext>>,
    /// Hears of the driver taking the device of the glass away.
    gone: Option<Gone>,
    awaiting: Option<Awaiting>,
    /// How many devices took the place of the first.
    renewals: u32,
    vsync_pacer: DwmVsyncPacer,
    anim_active: bool,
    tracking_leave: bool,
    /// The first half of a character that comes in two (`whole_character`).
    half_typed: u16,
    show_on_loop_start: bool,
    last_system_dark_mode: bool,
    last_system_reduce_motion: bool,
    /// The corners asked of DWM outside full screen.
    corners: DWM_WINDOW_CORNER_PREFERENCE,
    /// Set while the window fills its display.
    before_full_screen: Option<BeforeFullScreen>,
    /// Hears of what is dragged over it, when it takes drops.
    drops: Option<crate::window_drop::DropTarget>,
    /// One of several on this thread (`hosted.rs`): its end is not the thread's.
    hosted: bool,
    /// Asked to close, when `hosted`: it goes as soon as its loop is between two messages.
    leaving: Cell<bool>,
    _ole: Option<OleInitGuard>,
}

impl MakoAppWindow {
    pub fn create(config: &AppWindowConfig) -> Result<Self, PortError> {
        Self::create_with_visibility(config, true)
    }

    #[cfg(test)]
    pub(crate) fn create_hidden(config: &AppWindowConfig) -> Result<Self, PortError> {
        Self::create_with_visibility(config, false)
    }

    fn create_with_visibility(config: &AppWindowConfig, show: bool) -> Result<Self, PortError> {
        let ole = OleInitGuard::init();

        // SAFETY: Fetches module instance handle.
        let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| PortError::OsError {
            op: "GetModuleHandleW",
            message: e.to_string(),
        })?;

        let wide_class = to_wide_null(&config.class_name);
        // SAFETY: Loads standard arrow cursor.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let (icon, icon_small) = (
            app_icon(hmodule, SM_CXICON),
            app_icon(hmodule, SM_CXSMICON),
        );
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(app_wnd_proc),
            hInstance: hmodule.into(),
            hIcon: icon,
            hIconSm: icon_small,
            hCursor: cursor,
            lpszClassName: PCWSTR(wide_class.as_ptr()),
            ..Default::default()
        };
        // SAFETY: Registers the app window class once (benign if already registered).
        let _ = unsafe { RegisterClassExW(&wc) };

        let mut style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
        if config.capabilities.resizable {
            style |= WS_THICKFRAME;
        }
        if config.capabilities.minimizable {
            style |= WS_MINIMIZEBOX;
        }
        if config.capabilities.maximizable {
            style |= WS_MAXIMIZEBOX;
        }

        let wide_title = to_wide_null(&config.title);
        let min_w = config.min_size.0.max(240);
        let min_h = config.min_size.1.max(160);
        PENDING_MIN_SIZE.set((min_w, min_h));
        let create_hwnd = |ex_style, win_style: WINDOW_STYLE| {
            // SAFETY: Creates our top-level borderless-client window (`WM_NCCALCSIZE -> 0`).
            unsafe {
                CreateWindowExW(
                    ex_style,
                    PCWSTR(wide_class.as_ptr()),
                    PCWSTR(wide_title.as_ptr()),
                    win_style,
                    config.initial_rect.x,
                    config.initial_rect.y,
                    config.initial_rect.width.max(min_w),
                    config.initial_rect.height.max(min_h),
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

        // Prefer real DirectComposition Tidal Glass (`WS_EX_NOREDIRECTIONBITMAP` + `HostBackdrop`);
        // gracefully fall back to a classic GDI `BitBlt` window if unavailable or disabled.
        let dcomp_ctx = if config.enable_glass_backdrop {
            DCompContext::new().map(Arc::new)
        } else {
            None
        };
        let (hwnd, host_backdrop) = if let Some(ref ctx) = dcomp_ctx
            && let Ok(dxgi) = ctx.dxgi_device()
            && let Ok(glass_hwnd) = create_hwnd(WS_EX_NOREDIRECTIONBITMAP, style)
        {
            let mut client_rc = RECT::default();
            let _ = unsafe { GetClientRect(glass_hwnd, &mut client_rc) };
            let cw = (client_rc.right - client_rc.left).max(1);
            let ch = (client_rc.bottom - client_rc.top).max(1);
            match HostBackdrop::new_window(
                glass_hwnd,
                ScreenRect::new(0, 0, cw, ch),
                &dxgi,
                config.dark_mode,
                config.golden_gate_frame,
            ) {
                Ok(backdrop) => (glass_hwnd, Some(backdrop)),
                Err(_) => {
                    // SAFETY: Tears down unused `WS_EX_NOREDIRECTIONBITMAP` HWND before GDI fallback.
                    let _ = unsafe { DestroyWindow(glass_hwnd) };
                    (create_hwnd(Default::default(), style)?, None)
                }
            }
        } else {
            (create_hwnd(Default::default(), style)?, None)
        };

        let corners = if config.golden_gate_frame && host_backdrop.is_some() {
            apply_golden_gate_frame(hwnd, mako_ui::CornerRadius::WINDOW, config.dark_mode)
        } else {
            apply_system_rounded_corners(hwnd)
        };
        let vsync_pacer = DwmVsyncPacer::new(hwnd, WM_APP_WINDOW_VSYNC, 0, None);
        let mut win = Self {
            hwnd,
            min_size: (min_w, min_h),
            golden_gate_frame: config.golden_gate_frame,
            auto_capture_on_lbutton: config.auto_capture_on_lbutton,
            resizable: config.capabilities.resizable,
            dib: None,
            host_backdrop,
            gone: None,
            awaiting: None,
            renewals: 0,
            dcomp_ctx,
            vsync_pacer,
            anim_active: false,
            tracking_leave: false,
            half_typed: 0,
            show_on_loop_start: show,
            last_system_dark_mode: windows_apps_use_dark_theme(),
            last_system_reduce_motion: crate::app_kit::input::system_prefers_reduced_motion(),
            corners,
            before_full_screen: None,
            drops: None,
            hosted: false,
            leaving: Cell::new(false),
            _ole: ole,
        };
        win.hear_of_device();
        win.set_dark_mode(config.dark_mode);
        if config.accept_drops {
            win.drops = crate::window_drop::DropTarget::register(hwnd);
            if win.drops.is_none() {
                // SAFETY: Files alone, the older way, when OLE is not there.
                unsafe { DragAcceptFiles(hwnd, true) };
            }
        }
        // Force Win32 to recompute non-client area via `WM_NCCALCSIZE` (removes native titlebar).
        // SAFETY: Standard Win32 frame refresh call.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
        // Shown by `run_event_loop` once its first frame is drawn (`show_opening`), unless
        // created hidden for non-intrusive tests (`show == false`).
        Ok(win)
    }

    /// Shows the window the first time, after its first frame is drawn: asks the shell to
    /// cover the screen first, so it opens like a window brought forward from the Dock.
    /// Takes `hwnd`, not `&self`: the window's messages are handled while it waits and shows.
    fn show_opening(hwnd: HWND) {
        crate::win_anim::opening::request_cover(hwnd);
        // SAFETY: Displays and activates the app window.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
    }

    /// Has the window told when its glass loses the device it is drawn with.
    fn hear_of_device(&mut self) {
        let ctx = self.dcomp_ctx.as_ref().filter(|_| self.host_backdrop.is_some());
        self.gone = ctx.and_then(|ctx| ctx.gpu().tell_when_gone(self.hwnd, WM_APP_DEVICE_GONE));
    }

    /// Sees to it that the glass is drawn with a device that works. The driver takes them all away
    /// when it is updated or starts again; the window, and what others show in it, live on.
    fn keep_device(&mut self) -> Device {
        let Some(backdrop) = &mut self.host_backdrop else {
            return Device::There;
        };
        let now = Instant::now();
        let mut awaiting = match self.awaiting {
            Some(awaiting) => awaiting,
            None if self.dcomp_ctx.as_ref().is_none_or(|ctx| ctx.gpu().works()) => return Device::There,
            None => Awaiting { since: now, asked: None },
        };
        if let Some(answer) = awaiting.answer(now) {
            return answer;
        }
        awaiting.asked = Some(now);
        self.awaiting = Some(awaiting);
        let made = DCompContext::new().filter(|ctx| {
            ctx.gpu().works() && ctx.dxgi_device().and_then(|dxgi| backdrop.renew(&dxgi)).is_ok()
        });
        let made = made.map(Arc::new);
        let Some(ctx) = made else {
            let answer = awaiting.without(now);
            // After too long it is asked for only as the window is used.
            if answer == Device::Awaited {
                // SAFETY: A timer of this thread's own window.
                let _ = unsafe { SetTimer(Some(self.hwnd), RENEW_TIMER_ID, RENEW_EVERY.as_millis() as u32, None) };
            }
            return answer;
        };
        self.dcomp_ctx = Some(ctx);
        self.awaiting = None;
        self.renewals += 1;
        self.hear_of_device();
        crate::shell_diag(&format!("window: another graphics device after {} ms", now.duration_since(awaiting.since).as_millis()));
        Device::Anew
    }

    /// How many times the glass was given another device: whatever was drawn on the layers over the
    /// window before the last is gone. Gives it one now, if it is time to.
    pub(crate) fn renewals(&mut self) -> u32 {
        self.keep_device();
        self.renewals
    }

    pub(crate) fn ensure_dcomp_ctx(&mut self) -> Option<Arc<DCompContext>> {
        if self.dcomp_ctx.is_none() {
            self.dcomp_ctx = DCompContext::new().map(Arc::new);
        }
        self.dcomp_ctx.clone()
    }

    pub fn wake_handle(&self) -> AppWakeHandle {
        AppWakeHandle(self.hwnd.0 as isize)
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_maximized(&self) -> bool {
        // SAFETY: Read-only Win32 query.
        unsafe { IsZoomed(self.hwnd).as_bool() }
    }

    /// Whether it fills its whole display, over the menu bar and the Dock (a video in full
    /// screen).
    pub fn is_full_screen(&self) -> bool {
        self.before_full_screen.is_some()
    }

    /// Where it is, or, in full screen, where it was and goes back to; none while minimized or
    /// maximized (under a page in full screen too).
    pub fn placed_rect(&self) -> Option<ScreenRect> {
        if self.is_minimized() || self.is_maximized() {
            return None;
        }
        Some(self.before_full_screen.map_or_else(|| self.window_rect(), |before| before.rect))
    }

    /// Fills the whole display the window is on, with no title bar or frame, so the shell takes
    /// it for an app in full screen and its menu bar and Dock there step aside; or goes back to
    /// the place, size and state (maximized or not) it had before. Returns whether it changed.
    pub fn set_full_screen(&mut self, on: bool) -> bool {
        let hwnd = self.hwnd;
        let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        match (on, self.before_full_screen) {
            (true, None) => {
                let Some(display) = display_rect(hwnd) else {
                    return false;
                };
                let style = window_style(hwnd);
                self.before_full_screen = Some(BeforeFullScreen {
                    style,
                    rect: self.window_rect(),
                });
                set_dwm_corner_preference(hwnd, DWMWCP_DONOTROUND);
                // SAFETY: Restyles and moves this thread's own window.
                unsafe {
                    SetWindowLongW(hwnd, GWL_STYLE, full_screen_style(style) as i32);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        display.x,
                        display.y,
                        display.width,
                        display.height,
                        flags,
                    );
                }
            }
            (false, Some(before)) => {
                self.before_full_screen = None;
                let r = before.rect;
                // SAFETY: Restyles and moves this thread's own window.
                unsafe {
                    SetWindowLongW(hwnd, GWL_STYLE, before.style as i32);
                    let _ = SetWindowPos(hwnd, None, r.x, r.y, r.width, r.height, flags);
                }
                set_dwm_corner_preference(hwnd, self.corners);
            }
            _ => return false,
        }
        self.update_window_corners();
        true
    }

    pub fn is_visible(&self) -> bool {
        // SAFETY: Read-only Win32 visibility query.
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub fn is_minimized(&self) -> bool {
        // SAFETY: Read-only Win32 query.
        unsafe { IsIconic(self.hwnd).as_bool() }
    }

    pub fn is_active(&self) -> bool {
        // SAFETY: Read-only Win32 foreground query.
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    #[cfg(test)]
    pub(crate) fn hide(&self) {
        self.release_pointer();
        // SAFETY: Hides this thread's own test window.
        let _ = unsafe {
            ShowWindow(
                self.hwnd,
                windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
            )
        };
    }

    /// A visual of the app's own above everything the window draws, for content another engine
    /// renders (Sonari's pages). `None` while the window has no compositor backdrop.
    pub(crate) fn content_visual(&self) -> Option<windows::UI::Composition::ContainerVisual> {
        self.host_backdrop.as_ref()?.add_top_container().ok()
    }

    /// A layer above everything the window shows, for popovers over a page. `None` while the
    /// window has no compositor backdrop.
    pub(crate) fn top_layer(&self) -> Option<crate::comp_backdrop::TopLayer> {
        self.host_backdrop.as_ref()?.add_top_layer().ok()
    }

    /// A layer for a sheet over the window, above everything it shows now.
    pub(crate) fn sheet_layer(&self) -> Option<crate::comp_backdrop::SheetLayer> {
        self.host_backdrop.as_ref()?.add_sheet_layer().ok()
    }

    /// A layer for a welcome screen over the window, under `over`.
    pub(crate) fn welcome_layer(&self, over: Option<&crate::comp_backdrop::TopLayer>) -> Option<crate::comp_backdrop::WelcomeLayer> {
        self.host_backdrop.as_ref()?.add_welcome_layer(over).ok()
    }

    /// Gives this window the keyboard back from a child that holds it (a web page).
    pub(crate) fn take_keyboard_focus(&self) {
        // SAFETY: Focuses this thread's own window.
        let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.hwnd)) };
    }

    /// Only the left `width` pixels of the window, its sidebar, let what is behind it through.
    pub(crate) fn set_glass_width(&mut self, width: f32) {
        if let Some(backdrop) = &mut self.host_backdrop {
            // At worst glass goes on being blurred under what is opaque.
            let _ = backdrop.set_glass_width(width);
        }
    }

    pub fn client_size_and_dpi(&self) -> (u32, u32, f32) {
        let mut rc = RECT::default();
        // SAFETY: Queries current client dimensions.
        let _ = unsafe { GetClientRect(self.hwnd, &mut rc) };
        let w = (rc.right - rc.left).max(1) as u32;
        let h = (rc.bottom - rc.top).max(1) as u32;
        // SAFETY: Queries per-window DPI.
        let dpi = unsafe { GetDpiForWindow(self.hwnd) };
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        (w, h, scale)
    }

    pub fn window_rect(&self) -> ScreenRect {
        let mut rc = RECT::default();
        // SAFETY: Queries outer window screen rect for config persistence.
        let _ = unsafe { GetWindowRect(self.hwnd, &mut rc) };
        ScreenRect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top)
    }

    pub fn monitor_rect(&self) -> ScreenRect {
        display_rect(self.hwnd).unwrap_or_else(|| primary_monitor_metrics().screen_rect)
    }

    /// Puts the window at `rect`, as big as that.
    pub(crate) fn move_to(&self, rect: ScreenRect) {
        // SAFETY: Moves this thread's own window.
        let _ = unsafe {
            SetWindowPos(self.hwnd, None, rect.x, rect.y, rect.width, rect.height, SWP_NOZORDER | SWP_NOACTIVATE)
        };
    }

    pub fn client_to_screen(&self, local_x: f32, local_y: f32) -> (i32, i32) {
        let mut pt = POINT {
            x: local_x.round() as i32,
            y: local_y.round() as i32,
        };
        // SAFETY: Maps exact client coordinates to screen space (accurate even when maximized).
        let _ = unsafe { ClientToScreen(self.hwnd, &mut pt) };
        (pt.x, pt.y)
    }

    pub fn set_title(&self, title: &str) {
        let wide = to_wide_null(title);
        // SAFETY: Updates window caption shown in Alt+Tab / Dock.
        let _ = unsafe { SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr())) };
    }

    pub fn has_glass_backdrop(&self) -> bool {
        self.host_backdrop.is_some()
    }

    /// Has the window's glass follow the Blur setting, at once.
    pub fn set_glass(&mut self, glass: GlassProfile, dark: bool) {
        if let Some(ref mut hb) = self.host_backdrop {
            let _ = hb.set_window_blur(glass, dark);
        }
    }

    pub fn set_dark_mode(&mut self, dark: bool) {
        let flag = BOOL::from(dark);
        // SAFETY: Sets DWM immersive dark mode attribute for crisp window shadow & menus.
        let _ = unsafe {
            DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&flag as *const BOOL).cast::<c_void>(),
                std::mem::size_of::<BOOL>() as u32,
            )
        };
        if let Some(ref mut hb) = self.host_backdrop {
            let _ = hb.set_window_theme(dark, self.golden_gate_frame);
        }
        if self.golden_gate_frame {
            crate::settings_shadow::set_dark(self.hwnd, dark);
        }
    }

    fn update_window_corners(&mut self) {
        if !self.golden_gate_frame {
            return;
        }
        let square = self.is_maximized() || self.is_full_screen();
        let dpi = self.client_size_and_dpi().2;
        let radius = if square {
            0.0
        } else {
            (mako_ui::CornerRadius::WINDOW * dpi).round()
        };
        if let Some(ref mut hb) = self.host_backdrop {
            let _ = hb.set_corner_radius(radius);
        }
    }

    pub fn minimize(&self) {
        // SAFETY: Posts native `WM_SYSCOMMAND(SC_MINIMIZE)` asynchronously so Win32 state
        // transitions never synchronously re-enter `app_wnd_proc` while a handler borrow is active.
        let posted = unsafe {
            PostMessageW(
                Some(self.hwnd),
                WM_SYSCOMMAND,
                WPARAM(SC_MINIMIZE as usize),
                LPARAM(0),
            )
        };
        if posted.is_err() {
            let _ = unsafe { ShowWindow(self.hwnd, SW_MINIMIZE) };
        }
    }

    pub fn focus_and_restore(&self) {
        // SAFETY: Posts focus/restore asynchronously so callers running inside `app_wnd_proc`
        // (such as `WorkerWake`) never synchronously re-enter and drop `WM_ACTIVATE`.
        let posted = unsafe {
            PostMessageW(Some(self.hwnd), WM_APP_FOCUS_RESTORE, WPARAM(0), LPARAM(0))
        };
        if posted.is_err() {
            unsafe {
                if IsIconic(self.hwnd).as_bool() {
                    let _ = ShowWindow(self.hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(self.hwnd, SW_SHOW);
                }
                let _ = SetForegroundWindow(self.hwnd);
            }
        }
    }

    pub fn toggle_maximize(&self) {
        // SAFETY: Posts native `WM_SYSCOMMAND` asynchronously so `DefWindowProcW` runs outside
        // any active `app_wnd_proc` borrow (e.g. traffic-light `WM_LBUTTONUP`) and delivers
        // `WM_NCCALCSIZE` + `WM_SIZE` cleanly to the handler.
        unsafe {
            let cmd = if IsZoomed(self.hwnd).as_bool() {
                SC_RESTORE
            } else {
                SC_MAXIMIZE
            };
            let _ = PostMessageW(
                Some(self.hwnd),
                WM_SYSCOMMAND,
                WPARAM(cmd as usize),
                LPARAM(0),
            );
        }
    }

    pub fn capture_pointer(&self) {
        // SAFETY: The window belongs to the current UI thread. Taking it again would tell the
        // window that it lost it.
        unsafe {
            if GetCapture() != self.hwnd {
                SetCapture(self.hwnd);
            }
        }
    }

    /// Puts up `shape` at once while the mouse is over this window, without waiting for it to
    /// move: a page that hides the cursor while a film plays does so with the mouse still.
    pub fn show_cursor(&self, shape: WinCursor) {
        let mut pt = POINT::default();
        // SAFETY: Reads where the mouse is and which window is under it.
        let over = unsafe {
            GetCursorPos(&mut pt).is_ok()
                && windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(pt) == self.hwnd
        };
        if over {
            apply_cursor(shape);
        }
    }

    pub fn release_pointer(&self) {
        // SAFETY: Release only capture owned by this window on the current UI thread.
        unsafe {
            if GetCapture() == self.hwnd {
                RELEASING_CAPTURE.set(true);
                let _ = ReleaseCapture();
                RELEASING_CAPTURE.set(false);
            }
        }
    }

    pub fn request_close(&self) {
        if self.hosted {
            self.leaving.set(true);
            // SAFETY: Has the loop come round, to see it.
            let _ = unsafe { PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
            return;
        }
        // SAFETY: Posts quit message to end the blocking `GetMessageW` loop cleanly.
        unsafe { PostQuitMessage(0) };
    }

    pub fn set_animating(&mut self, active: bool) {
        if active == self.anim_active {
            return;
        }
        self.anim_active = active;
        self.vsync_pacer.set_active(active);
    }

    pub fn start_smoke_timer(&self, ms: u32) {
        // SAFETY: One-shot smoke test exit timer.
        let _ = unsafe { SetTimer(Some(self.hwnd), SMOKE_TIMER_ID, ms.max(50), None) };
    }

    /// Presents `dirty_rects` from `pixels` (`width x height` top-down premultiplied BGRA) via
    /// live DirectComposition `HostBackdrop` when active, or partial GDI `BitBlt` otherwise.
    pub fn present_rects(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[u32],
        dirty_rects: &[ScreenRect],
    ) -> Result<(), PortError> {
        if width == 0 || height == 0 || dirty_rects.is_empty() {
            return Ok(());
        }
        self.update_window_corners();
        if self.host_backdrop.is_some() {
            return self.present_on_glass(ScreenRect::new(0, 0, width as i32, height as i32), pixels, dirty_rects);
        }
        let needs_alloc = match self.dib {
            Some(ref d) => d.width() != width || d.height() != height,
            None => true,
        };
        if needs_alloc {
            self.dib = Some(DibSurface::new(width, height)?);
        }
        let dib = self.dib.as_mut().expect("DIB allocated");

        // SAFETY: Acquires window client DC for immediate `BitBlt`, released right after.
        let hdc = unsafe { GetDC(Some(self.hwnd)) };
        if hdc.is_invalid() {
            return Err(PortError::OsError {
                op: "GetDC",
                message: "null HDC".to_string(),
            });
        }
        for &r in dirty_rects {
            if r.is_empty() {
                continue;
            }
            dib.copy_rect(pixels, width as usize, r);
            dib.blit_rect(hdc, r);
        }
        // SAFETY: Releases DC acquired from `GetDC`.
        let _ = unsafe { ReleaseDC(Some(self.hwnd), hdc) };
        Ok(())
    }

    /// Presents over the glass, whose device may be lost at any time. While there is none to be had
    /// nothing is shown, and that is no failure: all of it is painted again once there is.
    fn present_on_glass(&mut self, rect: ScreenRect, pixels: &[u32], dirty_rects: &[ScreenRect]) -> Result<(), PortError> {
        // The second time only for a device lost while it was drawn with.
        for again in [false, true] {
            if self.keep_device() == Device::Awaited {
                return Ok(());
            }
            let Some(backdrop) = &mut self.host_backdrop else {
                break;
            };
            let Err(error) = backdrop.present_overlay_solid_mask(rect, pixels, dirty_rects) else {
                return Ok(());
            };
            if again || !says_gone(&error) && self.dcomp_ctx.as_ref().is_some_and(|ctx| ctx.gpu().works()) {
                return Err(PortError::OsError { op: "HostBackdrop::present", message: error.to_string() });
            }
            // One whose device says nothing of it is let go of too.
            self.awaiting.get_or_insert(Awaiting { since: Instant::now(), asked: None });
        }
        Ok(())
    }

    /// Runs the blocking event-driven Win32 message loop (`0%` CPU while idle).
    pub fn run_event_loop<H: AppWindowHandler>(&mut self, handler: &mut H) {
        let hwnd = self.hwnd;
        let show_on_loop_start = self.show_on_loop_start;
        let ctx = RefCell::new(DynLoopContext {
            window: self,
            handler,
        });
        let ptr = (&raw const ctx) as isize;

        // SAFETY: Stores stack-pinned `RefCell<DynLoopContext>` in `GWLP_USERDATA` for this loop.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr) };
        // First frame while still hidden, then show it.
        // SAFETY: Read-only visibility query.
        if show_on_loop_start && !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            {
                let mut guard = ctx.borrow_mut();
                let DynLoopContext { window, handler } = &mut *guard;
                handler.on_event(window, AppWindowEvent::PaintRequested);
            }
            Self::show_opening(hwnd);
        }

        let mut msg = MSG::default();
        // SAFETY: Blocking event-driven Win32 loop.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let modal_task = {
                let mut guard = ctx.borrow_mut();
                let DynLoopContext { window, handler } = &mut *guard;
                handler.take_deferred_modal(window)
            };
            if let Some(task) = modal_task
                && let Some(cont) = task()
            {
                let mut guard = ctx.borrow_mut();
                let DynLoopContext { window, handler } = &mut *guard;
                cont(window, *handler);
            }
        }

        // SAFETY: Clears `GWLP_USERDATA` before `ctx` leaves the stack.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
    }
}

impl Drop for MakoAppWindow {
    fn drop(&mut self) {
        // Its picture stays over it while what it draws goes before it does.
        crate::win_anim::opening::request_close_cover(self.hwnd);
        self.set_animating(false);
        self.drops = None;
        self.gone = None;
        // Drop DirectComposition / WinRT backdrop targets BEFORE destroying the HWND.
        self.host_backdrop = None;
        self.dcomp_ctx = None;
        if !self.hwnd.is_invalid() {
            // SAFETY: Destroys our owned Win32 window.
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

#[repr(C)]
struct DynLoopContext<'a> {
    window: &'a mut MakoAppWindow,
    handler: &'a mut dyn AppWindowHandler,
}

/// Something is dragged over a window that has no answer of its own: it takes files, and the
/// pictures of a page as files too.
fn files_dragged(ctx: &mut DynLoopContext<'_>) -> isize {
    use crate::window_drop::{Phase, answer_step, take_step};
    let Some(mut step) = take_step() else {
        return 0;
    };
    let taken = step.offer.has_files() && step.phase != Phase::Leave;
    if taken && step.phase == Phase::Drop {
        let paths = step.take_files();
        if !paths.is_empty() {
            ctx.handler.on_event(ctx.window, AppWindowEvent::ExternalDrop(paths));
        }
    }
    step.effect = if taken { step.copies() } else { windows::Win32::System::Ole::DROPEFFECT_NONE };
    answer_step(step);
    1
}

pub(crate) fn current_modifiers() -> WinModifiers {
    // SAFETY: `GetKeyState` is a pure read-only Win32 keyboard query.
    unsafe {
        WinModifiers {
            ctrl: (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0,
            shift: (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0,
            alt: (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0,
        }
    }
}

#[inline]
fn signed_lo_word(v: isize) -> i32 {
    (v as i16) as i32
}

#[inline]
fn signed_hi_word(v: isize) -> i32 {
    ((v >> 16) as i16) as i32
}

pub(crate) fn map_chrome_hit_to_ht(hit: ChromeHitTarget) -> isize {
    match hit {
        ChromeHitTarget::Resize(ResizeEdge::TopLeft) => HTTOPLEFT as isize,
        ChromeHitTarget::Resize(ResizeEdge::TopRight) => HTTOPRIGHT as isize,
        ChromeHitTarget::Resize(ResizeEdge::BottomLeft) => HTBOTTOMLEFT as isize,
        ChromeHitTarget::Resize(ResizeEdge::BottomRight) => HTBOTTOMRIGHT as isize,
        ChromeHitTarget::Resize(ResizeEdge::Left) => HTLEFT as isize,
        ChromeHitTarget::Resize(ResizeEdge::Right) => HTRIGHT as isize,
        ChromeHitTarget::Resize(ResizeEdge::Top) => HTTOP as isize,
        ChromeHitTarget::Resize(ResizeEdge::Bottom) => HTBOTTOM as isize,
        ChromeHitTarget::DragArea => HTCAPTION as isize,
        ChromeHitTarget::TrafficLight(_) | ChromeHitTarget::Client | ChromeHitTarget::None => {
            HTCLIENT as isize
        }
    }
}

/// Maps Win32 virtual key codes to a compact cross-module constant representation.
pub mod vk {
    use super::*;
    pub const UP: u16 = VK_UP.0;
    pub const DOWN: u16 = VK_DOWN.0;
    pub const LEFT: u16 = VK_LEFT.0;
    pub const RIGHT: u16 = VK_RIGHT.0;
    pub const HOME: u16 = VK_HOME.0;
    pub const END: u16 = VK_END.0;
    pub const PAGE_UP: u16 = VK_PRIOR.0;
    pub const PAGE_DOWN: u16 = VK_NEXT.0;
    pub const ENTER: u16 = VK_RETURN.0;
    pub const ESCAPE: u16 = VK_ESCAPE.0;
    pub const BACKSPACE: u16 = VK_BACK.0;
    pub const DELETE: u16 = VK_DELETE.0;
    pub const SPACE: u16 = VK_SPACE.0;
    pub const TAB: u16 = VK_TAB.0;
    /// The key that opens the menu of what is chosen.
    pub const APPS: u16 = 0x5D;
    pub const F2: u16 = VK_F2.0;
    pub const F5: u16 = VK_F5.0;
    pub const F11: u16 = VK_F11.0;
    pub const OEM_PLUS: u16 = VK_OEM_PLUS.0;
    pub const OEM_MINUS: u16 = VK_OEM_MINUS.0;
    pub const ADD: u16 = VK_ADD.0;
    pub const SUBTRACT: u16 = VK_SUBTRACT.0;
    pub const NUMPAD0: u16 = VK_NUMPAD0.0;
    /// `[` on US layouts (`VK_OEM_4`).
    pub const OEM_OPEN_BRACKET: u16 = 0xDB;
    /// `]` on US layouts (`VK_OEM_6`).
    pub const OEM_CLOSE_BRACKET: u16 = 0xDD;
    /// The keyboard's browser Back / Forward keys.
    pub const BROWSER_BACK: u16 = 0xA6;
    pub const BROWSER_FORWARD: u16 = 0xA7;
}

unsafe extern "system" fn app_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Keep attached Golden Gate shadow synchronized with this window (no-op if none attached).
    crate::settings_shadow::observe(hwnd, msg, wparam.0);
    crate::sonari::glass_layer::observe(hwnd, msg);
    // Remove standard non-client titlebar while keeping DWM shadow, rounded corners & Aero Snap!
    // In full screen it keeps to its whole display. Read from its style, not its state, which is
    // borrowed while it is put there.
    if msg == WM_WINDOWPOSCHANGING
        && lparam.0 != 0
        && is_full_screen_style(window_style(hwnd))
        && let Some(display) = display_rect(hwnd)
    {
        // SAFETY: `lparam` is the `WINDOWPOS` Windows is about to apply.
        keep_on_display(unsafe { &mut *(lparam.0 as *mut WINDOWPOS) }, display);
    }
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        // A maximized window in full screen keeps its state but has no frame to hide.
        if unsafe { IsZoomed(hwnd).as_bool() }
            && !is_full_screen_style(window_style(hwnd))
            && lparam.0 != 0
        {
            // Inset maximized client rect by invisible sizing border so edges never clip off-screen.
            let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            let (bx, by) = if dpi != 0 {
                let pad = unsafe { GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) };
                (
                    unsafe { GetSystemMetricsForDpi(SM_CXFRAME, dpi) } + pad,
                    unsafe { GetSystemMetricsForDpi(SM_CYFRAME, dpi) } + pad,
                )
            } else {
                let pad = unsafe { GetSystemMetrics(SM_CXPADDEDBORDER) };
                (
                    unsafe { GetSystemMetrics(SM_CXFRAME) } + pad,
                    unsafe { GetSystemMetrics(SM_CYFRAME) } + pad,
                )
            };
            params.rgrc[0].left += bx;
            params.rgrc[0].top += by;
            params.rgrc[0].right -= bx;
            params.rgrc[0].bottom -= by;
        }
        return LRESULT(0);
    }

    // SAFETY: Retrieves our `RefCell<DynLoopContext>` pointer stored during `run_event_loop`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        if msg == WM_GETMINMAXINFO && lparam.0 != 0 {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            let (min_w, min_h) = min_track_size_for_dpi(PENDING_MIN_SIZE.get(), dpi);
            mmi.ptMinTrackSize.x = min_w;
            mmi.ptMinTrackSize.y = min_h;
            return LRESULT(0);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let cell = unsafe { &*(raw as *const RefCell<DynLoopContext<'_>>) };
    let Ok(mut context) = cell.try_borrow_mut() else {
        // Synchronous Win32 notifications (e.g. from `ShowWindow` / `SetWindowPos` / WinRT
        // `BeginDraw`) can re-enter `app_wnd_proc`; defer critical wake, VSync, resize, DPI,
        // theme, and close messages so they are NEVER silently lost.
        if matches!(
            msg,
            WM_APP_WINDOW_WAKE
                | WM_APP_WINDOW_VSYNC
                | WM_APP_FOCUS_RESTORE
                | WM_SIZE
                | WM_DPICHANGED
                | WM_CLOSE
        ) {
            let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        if msg == WM_CAPTURECHANGED && !RELEASING_CAPTURE.get() {
            let _ = unsafe { PostMessageW(Some(hwnd), msg, wparam, lparam) };
            return LRESULT(0);
        }
        if msg == WM_SETTINGCHANGE
            && (is_immersive_color_or_null(lparam)
                || wparam.0
                    == windows::Win32::UI::WindowsAndMessaging::SPI_SETCLIENTAREAANIMATION.0
                        as usize)
        {
            // SAFETY: `lparam` pointer is transient; re-post with `(wparam, 0)` safely.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_SETTINGCHANGE, wparam, LPARAM(0)) };
            return LRESULT(0);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let ctx = &mut *context;

    if let Some(answer) = ctx
        .handler
        .raw_message(ctx.window, msg, wparam.0, lparam.0)
    {
        return LRESULT(answer);
    }
    if msg == crate::window_drop::DRAGGED_OVER {
        return LRESULT(files_dragged(ctx));
    }

    if msg != 0 && msg == window_button_query_message() {
        let mut client = POINT {
            x: signed_lo_word(lparam.0),
            y: signed_hi_word(lparam.0),
        };
        let _ = unsafe { ScreenToClient(hwnd, &mut client) };
        let kind = match ctx.handler.chrome_hit_test(client.x as f32, client.y as f32) {
            ChromeHitTarget::TrafficLight(TrafficLightKind::Close) => WindowButtonKind::Close,
            ChromeHitTarget::TrafficLight(TrafficLightKind::Minimize) => WindowButtonKind::Minimize,
            ChromeHitTarget::TrafficLight(TrafficLightKind::Maximize) => WindowButtonKind::Maximize,
            _ => return LRESULT(0),
        };
        return LRESULT(kind as isize);
    }

    match msg {
        WM_GETMINMAXINFO if lparam.0 != 0 => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = unsafe { GetDpiForWindow(hwnd) };
            let (min_w, min_h) = min_track_size_for_dpi(ctx.window.min_size, dpi);
            mmi.ptMinTrackSize.x = min_w;
            mmi.ptMinTrackSize.y = min_h;
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            let sx = signed_lo_word(lparam.0);
            let sy = signed_hi_word(lparam.0);
            let mut pt = POINT { x: sx, y: sy };
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
            let hit = ctx.handler.chrome_hit_test(pt.x as f32, pt.y as f32);
            // In full screen it is neither resized nor dragged.
            let fixed = !ctx.window.resizable || ctx.window.is_full_screen();
            let hit = if fixed && matches!(hit, ChromeHitTarget::Resize(_))
                || ctx.window.is_full_screen() && hit == ChromeHitTarget::DragArea
            {
                ChromeHitTarget::Client
            } else {
                hit
            };
            LRESULT(map_chrome_hit_to_ht(hit))
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                apply_cursor(ctx.handler.cursor_shape());
                return LRESULT(1);
            }
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            ctx.handler
                .on_event(ctx.window, AppWindowEvent::PaintRequested);
            LRESULT(0)
        }
        WM_SIZE => {
            if unsafe { IsIconic(hwnd).as_bool() } {
                ctx.handler
                    .on_event(ctx.window, AppWindowEvent::Minimized);
                return LRESULT(0);
            }
            let (w, h, dpi) = ctx.window.client_size_and_dpi();
            let maximized = ctx.window.is_maximized();
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::Resized {
                    width: w,
                    height: h,
                    dpi_scale: dpi,
                    maximized,
                },
            );
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if lparam.0 != 0 {
                // SAFETY: `lparam` points to Windows' suggested monitor-DPI screen rect.
                let suggested = unsafe { *(lparam.0 as *const RECT) };
                drop(context);
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
                if let Ok(mut re_ctx) = cell.try_borrow_mut() {
                    let re = &mut *re_ctx;
                    let (w, h, dpi) = re.window.client_size_and_dpi();
                    let maximized = re.window.is_maximized();
                    re.handler.on_event(
                        re.window,
                        AppWindowEvent::Resized {
                            width: w,
                            height: h,
                            dpi_scale: dpi,
                            maximized,
                        },
                    );
                }
                return LRESULT(0);
            }
            let (w, h, dpi) = ctx.window.client_size_and_dpi();
            let maximized = ctx.window.is_maximized();
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::Resized {
                    width: w,
                    height: h,
                    dpi_scale: dpi,
                    maximized,
                },
            );
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if let Some(ref mut hb) = ctx.window.host_backdrop {
                let _ = hb.refresh_transparency();
            }
            if wparam.0
                == windows::Win32::UI::WindowsAndMessaging::SPI_SETDESKWALLPAPER.0 as usize
            {
                ctx.handler
                    .on_event(ctx.window, AppWindowEvent::WallpaperChanged);
            }
            if wparam.0
                == windows::Win32::UI::WindowsAndMessaging::SPI_SETCLIENTAREAANIMATION.0 as usize
                || lparam.0 == 0
            {
                let reduced = crate::app_kit::input::system_prefers_reduced_motion();
                if reduced != ctx.window.last_system_reduce_motion {
                    ctx.window.last_system_reduce_motion = reduced;
                    ctx.handler
                        .on_event(ctx.window, AppWindowEvent::SystemMotionChanged(reduced));
                }
            }
            if is_immersive_color_or_null(lparam) {
                let dark = windows_apps_use_dark_theme();
                if dark != ctx.window.last_system_dark_mode {
                    ctx.window.last_system_dark_mode = dark;
                    ctx.handler
                        .on_event(ctx.window, AppWindowEvent::SystemThemeChanged(dark));
                }
            }
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_EXITSIZEMOVE => {
            ctx.handler
                .on_event(ctx.window, AppWindowEvent::MoveFinished);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) != 0;
            ctx.handler
                .on_event(ctx.window, AppWindowEvent::FocusChanged(active));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !ctx.window.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    ctx.window.tracking_leave = true;
                }
            }
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::MouseMove {
                    x,
                    y,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            ctx.window.tracking_leave = false;
            ctx.handler
                .on_event(ctx.window, AppWindowEvent::MouseLeave);
            LRESULT(0)
        }
        // The second of two quick presses comes as a double click: only the left button has one of
        // its own, for the others it is a press like any other.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => {
            let button = match msg {
                WM_LBUTTONDOWN => {
                    if ctx.window.auto_capture_on_lbutton {
                        // SAFETY: Capture mouse while left button is held so drag gestures and
                        // traffic light release-to-confirm clicks work reliably outside the window.
                        ctx.window.capture_pointer();
                    }
                    0
                }
                WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => 1,
                _ => 2,
            };
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::MouseDown {
                    x,
                    y,
                    button,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            ctx.handler
                .on_event(ctx.window, AppWindowEvent::CaptureLost);
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONUP => {
            ctx.window.release_pointer();
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::MouseUp {
                    x,
                    y,
                    button: 0,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_LBUTTONDBLCLK => {
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::DoubleClick {
                    x,
                    y,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => {
            let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
            let button = if xbtn == 1 { 3 } else { 4 };
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::MouseDown {
                    x,
                    y,
                    button,
                    mods: current_modifiers(),
                },
            );
            LRESULT(1)
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32 / 120.0;
            let fw_keys = (wparam.0 & 0xFFFF) as u32;
            let mut mods = current_modifiers();
            mods.ctrl |= (fw_keys & 0x0008) != 0;
            mods.shift |= (fw_keys & 0x0004) != 0;
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
            let (dx, dy) = if msg == WM_MOUSEWHEEL {
                (0.0, delta)
            } else {
                (delta, 0.0)
            };
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::Wheel {
                    x: pt.x as f32,
                    y: pt.y as f32,
                    delta_x: dx,
                    delta_y: dy,
                    mods,
                },
            );
            LRESULT(0)
        }
        WM_KEYDOWN => {
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::KeyDown {
                    vk: (wparam.0 & 0xFFFF) as u16,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        // Alt+Left / Alt+Right walk history, as in a browser. Every other system key
        // (Alt+F4, Alt+Space, menu mnemonics) keeps its default handling.
        WM_SYSKEYDOWN if matches!((wparam.0 & 0xFFFF) as u16, vk::LEFT | vk::RIGHT) => {
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::KeyDown {
                    vk: (wparam.0 & 0xFFFF) as u16,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_KEYUP => {
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::KeyUp {
                    vk: (wparam.0 & 0xFFFF) as u16,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_SYSKEYUP => {
            ctx.handler.on_event(
                ctx.window,
                AppWindowEvent::KeyUp {
                    vk: (wparam.0 & 0xFFFF) as u16,
                    mods: current_modifiers(),
                },
            );
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CHAR => {
            if let Some(ch) = whole_character(&mut ctx.window.half_typed, wparam.0 as u32) {
                ctx.handler.on_event(ctx.window, AppWindowEvent::Char(ch));
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut c_void);
            let count = unsafe { DragQueryFileW(hdrop, 0xFFFF_FFFF, None) };
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let len = unsafe { DragQueryFileW(hdrop, i, None) } as usize;
                if len > 0 {
                    let mut buf = vec![0u16; len + 1];
                    let written = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) } as usize;
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..written])));
                }
            }
            unsafe { DragFinish(hdrop) };
            if !paths.is_empty() {
                ctx.handler
                    .on_event(ctx.window, AppWindowEvent::ExternalDrop(paths));
            }
            LRESULT(0)
        }
        WM_APP_WINDOW_WAKE => {
            ctx.handler
                .on_event(ctx.window, AppWindowEvent::WorkerWake);
            LRESULT(0)
        }
        WM_APP_WINDOW_VSYNC => {
            if ctx.window.anim_active {
                ctx.handler
                    .on_event(ctx.window, AppWindowEvent::AnimationTick);
            }
            // Clear pending AFTER painting so a slow frame can never let the VSync thread
            // immediately re-queue another tick and starve WinRT DispatcherQueue commits.
            ctx.window.vsync_pacer.clear_pending();
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == SMOKE_TIMER_ID {
                let _ = unsafe { KillTimer(Some(hwnd), SMOKE_TIMER_ID) };
                ctx.handler
                    .on_event(ctx.window, AppWindowEvent::SmokeTimeout);
            }
            if wparam.0 == RENEW_TIMER_ID {
                // SAFETY: This window's own timer.
                let _ = unsafe { KillTimer(Some(hwnd), RENEW_TIMER_ID) };
                ctx.handler.on_event(ctx.window, AppWindowEvent::PaintRequested);
            }
            LRESULT(0)
        }
        // What the window showed went with the device: all of it is drawn again.
        WM_APP_DEVICE_GONE => {
            ctx.handler.on_event(ctx.window, AppWindowEvent::PaintRequested);
            LRESULT(0)
        }
        WM_APP_FOCUS_RESTORE => {
            drop(context);
            // SAFETY: Runs outside any `RefCell` borrow so `WM_ACTIVATE`/`WM_SIZE` deliver cleanly.
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                } else {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            ctx.handler
                .on_event(ctx.window, AppWindowEvent::CloseRequested);
            LRESULT(0)
        }
        WM_DESTROY => {
            if ctx.window.hosted {
                ctx.window.leaving.set(true);
                return LRESULT(0);
            }
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            // Native edge resizing, caption dragging, double-click maximize, and system commands
            // pump synchronous messages (`WM_SIZE`, `WM_GETMINMAXINFO`, `WM_PAINT`, `WM_CLOSE`).
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

#[cfg(test)]
mod full_screen_tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        SET_WINDOW_POS_FLAGS, SWP_NOOWNERZORDER, WS_BORDER, WS_MAXIMIZE,
    };

    const STANDARD: u32 = WS_OVERLAPPED.0
        | WS_CAPTION.0
        | WS_SYSMENU.0
        | WS_CLIPCHILDREN.0
        | WS_THICKFRAME.0
        | WS_MINIMIZEBOX.0
        | WS_MAXIMIZEBOX.0;

    fn pos(x: i32, y: i32, cx: i32, cy: i32, flags: SET_WINDOW_POS_FLAGS) -> WINDOWPOS {
        WINDOWPOS {
            x,
            y,
            cx,
            cy,
            flags,
            ..Default::default()
        }
    }

    #[test]
    fn full_screen_drops_the_title_bar_and_frame_and_keeps_the_rest() {
        let style = full_screen_style(STANDARD);
        assert_eq!(style & WS_CAPTION.0, 0);
        assert_eq!(style & WS_THICKFRAME.0, 0);
        assert_eq!(style, STANDARD & !(WS_CAPTION.0 | WS_THICKFRAME.0));
        // A maximized window stays so, to go back to being maximized.
        let maximized = full_screen_style(STANDARD | WS_MAXIMIZE.0);
        assert_ne!(maximized & WS_MAXIMIZE.0, 0);
    }

    #[test]
    fn only_a_window_without_its_title_bar_is_in_full_screen() {
        assert!(!is_full_screen_style(STANDARD));
        assert!(!is_full_screen_style(STANDARD | WS_MAXIMIZE.0));
        assert!(is_full_screen_style(full_screen_style(STANDARD)));
        assert!(is_full_screen_style(full_screen_style(STANDARD | WS_MAXIMIZE.0)));
        // Half a caption, a border alone, is none.
        assert!(is_full_screen_style((STANDARD & !WS_CAPTION.0) | WS_BORDER.0));
    }

    #[test]
    fn a_window_in_full_screen_lands_on_its_whole_display_wherever_it_is_sent() {
        let display = ScreenRect::new(-1366, 0, 1366, 768);
        // The work area changed and Windows lays a maximized window out again below the bar.
        let mut moved = pos(-1366, 24, 1366, 700, SWP_NOZORDER | SWP_NOACTIVATE);
        keep_on_display(&mut moved, display);
        assert_eq!((moved.x, moved.y, moved.cx, moved.cy), (-1366, 0, 1366, 768));
        assert_eq!(moved.flags, SWP_NOZORDER | SWP_NOACTIVATE);

        // Sized alone, it is placed too.
        let mut sized = pos(0, 0, 800, 600, SWP_NOMOVE | SWP_NOZORDER);
        keep_on_display(&mut sized, display);
        assert_eq!((sized.x, sized.y, sized.cx, sized.cy), (-1366, 0, 1366, 768));
        assert_eq!(sized.flags & SWP_NOMOVE, SET_WINDOW_POS_FLAGS(0));
    }

    #[test]
    fn a_change_of_order_or_frame_alone_is_left_as_it_is() {
        let display = ScreenRect::new(0, 0, 1920, 1080);
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_FRAMECHANGED;
        let mut kept = pos(5, 6, 7, 8, flags);
        keep_on_display(&mut kept, display);
        assert_eq!((kept.x, kept.y, kept.cx, kept.cy, kept.flags), (5, 6, 7, 8, flags));

        let mut nowhere = pos(5, 6, 7, 8, SWP_NOZORDER);
        keep_on_display(&mut nowhere, ScreenRect::new(0, 0, 0, 0));
        assert_eq!((nowhere.x, nowhere.y, nowhere.cx, nowhere.cy), (5, 6, 7, 8));
    }
}

#[cfg(test)]
mod theme_tests {
    use super::*;

    #[test]
    fn golden_gate_frame_suppresses_dwm_round_shadow_while_fallback_keeps_system_rounding() {
        assert_eq!(dwm_corner_preference(true), DWMWCP_DONOTROUND);
        assert_eq!(dwm_corner_preference(false), DWMWCP_ROUND);
    }

    #[test]
    fn golden_gate_hidden_window_disables_dwm_non_client_rendering() {
        use windows::Win32::Graphics::Dwm::{DWMWA_NCRENDERING_ENABLED, DwmGetWindowAttribute};

        let cfg = AppWindowConfig {
            class_name: "MakoAppWindowTestGoldenGateFrame".to_string(),
            title: "Test".to_string(),
            initial_rect: ScreenRect::new(0, 0, 720, 480),
            min_size: (480, 320),
            dark_mode: true,
            enable_glass_backdrop: true,
            golden_gate_frame: true,
            accept_drops: false,
            auto_capture_on_lbutton: true,
            capabilities: WindowCapabilities::STANDARD,
        };
        let window = MakoAppWindow::create_with_visibility(&cfg, false)
            .expect("create hidden Golden Gate MakoAppWindow");
        assert!(
            !unsafe { IsWindowVisible(window.hwnd) }.as_bool(),
            "unit test window must stay hidden"
        );
        if window.has_glass_backdrop() && std::env::var_os("MAKO_SETTINGS_SYSTEM_FRAME").is_none() {
            let mut ncr_enabled = BOOL(1);
            // SAFETY: Read-only DWM query on this test's own hidden HWND.
            let ok = unsafe {
                DwmGetWindowAttribute(
                    window.hwnd,
                    DWMWA_NCRENDERING_ENABLED,
                    (&raw mut ncr_enabled).cast(),
                    std::mem::size_of::<BOOL>() as u32,
                )
            }
            .is_ok();
            assert!(ok, "DWMWA_NCRENDERING_ENABLED query should succeed");
            assert!(
                !ncr_enabled.as_bool(),
                "Golden Gate window must disable DWM non-client rendering"
            );
        }
    }

    #[test]
    fn apps_use_light_theme_dword_maps_zero_to_dark_and_nonzero_to_light() {
        assert!(apps_use_light_theme_dword_is_dark(0));
        assert!(!apps_use_light_theme_dword_is_dark(1));
        assert!(!apps_use_light_theme_dword_is_dark(2));
    }

    #[test]
    fn immersive_color_filter_accepts_null_and_immersive_color_set_only() {
        assert!(is_immersive_color_section(None));
        assert!(is_immersive_color_section(Some("ImmersiveColorSet")));
        assert!(is_immersive_color_section(Some("immersivecolorset")));
        assert!(!is_immersive_color_section(Some("Environment")));
        assert!(!is_immersive_color_section(Some("intl")));
        assert!(!is_immersive_color_section(Some("Policy")));
    }

    #[test]
    fn native_syscommand_and_reentrant_resize_reach_app_window_handler() {
        use windows::Win32::UI::WindowsAndMessaging::SC_CLOSE;

        #[derive(Default)]
        struct Probe {
            resizes: Vec<(u32, u32, bool)>,
            close_requested: bool,
            did_reentrant_resize: bool,
        }

        impl AppWindowHandler for Probe {
            fn chrome_hit_test(&self, _x: f32, _y: f32) -> ChromeHitTarget {
                ChromeHitTarget::Client
            }

            fn cursor_shape(&self) -> WinCursor {
                WinCursor::Arrow
            }

            fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
                match event {
                    AppWindowEvent::WorkerWake if !self.did_reentrant_resize => {
                        self.did_reentrant_resize = true;
                        // Simulate a synchronous Win32 resize triggered inside an event handler
                        // (the exact re-entrancy pattern of `ShowWindow` inside `WM_LBUTTONUP`).
                        // SAFETY: Resizes this test's hidden HWND without activating or showing it.
                        let _ = unsafe {
                            SetWindowPos(
                                window.hwnd,
                                None,
                                0,
                                0,
                                920,
                                640,
                                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                            )
                        };
                    }
                    AppWindowEvent::Resized {
                        width,
                        height,
                        maximized,
                        ..
                    } => {
                        self.resizes.push((width, height, maximized));
                    }
                    AppWindowEvent::CloseRequested => {
                        self.close_requested = true;
                        window.request_close();
                    }
                    _ => {}
                }
            }
        }

        let cfg = AppWindowConfig {
            class_name: "MakoAppWindowTestResize".to_string(),
            title: "Test".to_string(),
            initial_rect: ScreenRect::new(0, 0, 720, 480),
            min_size: (480, 320),
            dark_mode: true,
            enable_glass_backdrop: false,
            golden_gate_frame: false,
            accept_drops: false,
            auto_capture_on_lbutton: true,
            capabilities: WindowCapabilities::STANDARD,
        };
        let mut window = MakoAppWindow::create_with_visibility(&cfg, false)
            .expect("create hidden MakoAppWindow");
        let mut probe = Probe::default();

        // SAFETY: Posts a wake (triggering synchronous re-entrant `WM_SIZE`) followed by
        // `WM_SYSCOMMAND(SC_CLOSE)` (which requires `drop(context)` before `DefWindowProcW`).
        unsafe {
            PostMessageW(Some(window.hwnd), WM_APP_WINDOW_WAKE, WPARAM(0), LPARAM(0)).unwrap();
            PostMessageW(
                Some(window.hwnd),
                WM_SYSCOMMAND,
                WPARAM(SC_CLOSE as usize),
                LPARAM(0),
            )
            .unwrap();
        }
        window.run_event_loop(&mut probe);

        assert!(
            probe.resizes.iter().any(|&(w, h, _)| w == 920 && h == 640),
            "re-entrant WM_SIZE must reach handler; got {:?}",
            probe.resizes
        );
        assert!(
            probe.close_requested,
            "WM_SYSCOMMAND(SC_CLOSE) must drop RefCell borrow before DefWindowProcW"
        );
    }

    #[test]
    fn app_presets_scale_minimum_size_with_dpi() {
        let settings = AppWindowConfig::settings(ScreenRect::new(0, 0, 782, 720), false, false);
        let calendar = AppWindowConfig::calendar(ScreenRect::new(0, 0, 960, 680), false, false);
        let activity = AppWindowConfig::activity(ScreenRect::new(0, 0, 960, 640), false, false);

        assert_eq!(settings.class_name, "MakoSettingsWindow");
        assert_eq!(calendar.class_name, "MakoCalendarWindow");
        assert_eq!(activity.class_name, "MakoActivityWindow");
        assert!(!settings.auto_capture_on_lbutton);
        assert!(!calendar.auto_capture_on_lbutton);
        assert!(!activity.auto_capture_on_lbutton);

        assert_eq!(min_track_size_for_dpi(settings.min_size, 96), (680, 420));
        assert_eq!(min_track_size_for_dpi(settings.min_size, 144), (1020, 630));
        assert_eq!(min_track_size_for_dpi(calendar.min_size, 96), (880, 560));
        assert_eq!(min_track_size_for_dpi(calendar.min_size, 144), (1320, 840));
        assert_eq!(min_track_size_for_dpi(activity.min_size, 192), (1720, 1040));
    }

    #[test]
    fn standard_chrome_hit_test_scales_resize_border_and_prioritizes_resize() {
        // Resize edge takes priority over traffic lights when resizable.
        assert_eq!(
            standard_chrome_hit_test(
                800.0,
                600.0,
                1.0,
                true,
                false,
                2.0,
                2.0,
                Some(TrafficLightKind::Close),
                true,
            ),
            ChromeHitTarget::Resize(ResizeEdge::TopLeft)
        );
        assert_eq!(
            standard_chrome_hit_test(
                800.0,
                600.0,
                1.0,
                true,
                false,
                20.0,
                20.0,
                Some(TrafficLightKind::Close),
                true,
            ),
            ChromeHitTarget::TrafficLight(TrafficLightKind::Close)
        );
        // At 200% DPI the 6 DIP resize border scales to 12 px.
        assert_eq!(
            standard_chrome_hit_test(800.0, 600.0, 2.0, true, false, 10.0, 300.0, None, false),
            ChromeHitTarget::Resize(ResizeEdge::Left)
        );
        // When not resizable or maximized, resize borders are disabled.
        assert_eq!(
            standard_chrome_hit_test(800.0, 600.0, 2.0, false, false, 1.0, 300.0, None, false),
            ChromeHitTarget::Client
        );
        assert_eq!(
            standard_chrome_hit_test(800.0, 600.0, 1.0, true, true, 1.0, 300.0, None, false),
            ChromeHitTarget::Client
        );
        assert_eq!(
            standard_chrome_hit_test(800.0, 600.0, 1.0, true, false, 300.0, 20.0, None, true),
            ChromeHitTarget::DragArea
        );
    }

    #[test]
    fn hiding_window_releases_native_mouse_capture() {
        let cfg = AppWindowConfig::settings(ScreenRect::new(0, 0, 680, 420), false, false);
        let window = MakoAppWindow::create_hidden(&cfg).expect("create hidden Settings host");
        window.capture_pointer();
        // SAFETY: Queries capture on the current thread.
        assert_eq!(unsafe { GetCapture() }, window.hwnd);
        window.hide();
        assert!(
            unsafe { GetCapture() }.is_invalid(),
            "closing a window during a press must not leave the hidden HWND capturing the mouse"
        );
    }

    #[test]
    fn a_window_whose_device_is_gone_is_drawn_with_another_and_stays() {
        let cfg = AppWindowConfig::settings(ScreenRect::new(0, 0, 680, 420), false, true);
        let mut window = MakoAppWindow::create_hidden(&cfg).expect("create hidden unified host");
        if !window.has_glass_backdrop() {
            return;
        }
        let (width, height, _) = window.client_size_and_dpi();
        let frame = vec![0xFF_E9EAED; width as usize * height as usize];
        let patch = ScreenRect::new(24, 25, 12, 12);
        window.present_rects(width, height, &frame, &[patch]).unwrap();
        assert_eq!(window.renewals(), 0, "one that works is kept");
        let page = window.content_visual().expect("a visual over the window");
        let hwnd = window.hwnd;

        window.awaiting = Some(Awaiting { since: Instant::now(), asked: None });
        window.present_rects(width, height, &frame, &[patch]).unwrap();
        assert_eq!(window.renewals(), 1);
        assert!(window.awaiting.is_none() && window.gone.is_some());
        assert_eq!(window.hwnd, hwnd);
        assert!(page.Parent().is_ok(), "what others show in the window is where it was");
        window.present_rects(width, height, &frame, &[patch]).unwrap();
        assert_eq!(window.renewals(), 1, "only once");
    }

    #[test]
    fn a_device_is_asked_for_now_and_then_and_not_for_ever() {
        let since = Instant::now();
        let at = |ms: u64| since + Duration::from_millis(ms);
        let first = Awaiting { since, asked: None };
        assert_eq!(first.answer(since), None, "at once");
        let asked = Awaiting { since, asked: Some(since) };
        assert_eq!(asked.answer(at(100)), Some(Device::Awaited), "not with every frame");
        assert_eq!(asked.answer(at(490)), None, "the timer rings a bit early");
        assert_eq!(asked.answer(at(59_000)), None);
        assert_eq!(asked.without(at(59_000)), Device::Awaited);
        // Too long: said to be missing, and still asked for when the window is used again.
        assert_eq!(asked.answer(since + LONGEST_WITHOUT), None);
        assert_eq!(asked.without(since + LONGEST_WITHOUT), Device::Missing);
        let late = Awaiting { since, asked: Some(since + LONGEST_WITHOUT) };
        assert_eq!(late.answer(since + LONGEST_WITHOUT + Duration::from_millis(100)), Some(Device::Missing));
    }

    #[test]
    fn unified_host_presents_full_and_dirty_frames_while_hidden() {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowDisplayAffinity, WDA_NONE};

        for use_backdrop in [true, false] {
            let cfg =
                AppWindowConfig::settings(ScreenRect::new(0, 0, 680, 420), false, use_backdrop);
            let mut window =
                MakoAppWindow::create_hidden(&cfg).expect("create hidden unified host");
            let (width, height, _) = window.client_size_and_dpi();
            let mut frame = vec![0xFF_E9EAED; width as usize * height as usize];
            let client = ScreenRect::new(0, 0, width as i32, height as i32);
            window.set_glass_width(220.0);
            window
                .present_rects(width, height, &frame, &[client])
                .unwrap();
            let patch = ScreenRect::new(24, 25, 12, 12);
            for y in patch.y..patch.bottom() {
                let start = y as usize * width as usize + patch.x as usize;
                frame[start..start + patch.width as usize].fill(0xFF_FF5F57);
            }
            window
                .present_rects(width, height, &frame, &[patch])
                .unwrap();
            let mut affinity = u32::MAX;
            // SAFETY: The window still belongs to this test's thread and has never been shown.
            unsafe {
                GetWindowDisplayAffinity(window.hwnd, &mut affinity).unwrap();
                assert!(!IsWindowVisible(window.hwnd).as_bool());
            }
            assert_eq!(affinity, WDA_NONE.0);
        }
    }

    /// How long a frame of a maximized Settings takes to hand over, the window hidden:
    /// `cargo test --release -p platform-windows settings_present_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "measures presenting time"]
    fn settings_present_cost() {
        for (w, h) in [(1920, 1052)] {
            let cfg = AppWindowConfig::settings(ScreenRect::new(0, 0, w, h), false, true);
            let mut window = MakoAppWindow::create_hidden(&cfg).unwrap();
            let (width, height, _) = window.client_size_and_dpi();
            let frame = vec![0xFF_E9EAED; width as usize * height as usize];
            window.set_glass_width(250.0);
            let (w, h) = (width as i32, height as i32);
            for (name, rect) in [
                ("whole", ScreenRect::new(0, 0, w, h)),
                ("pane", ScreenRect::new(250, 0, w - 250, h)),
                ("one row", ScreenRect::new(250, 300, w - 250, 54)),
            ] {
                let mut times: Vec<f32> = (0..240)
                    .map(|_| {
                        // SAFETY: Waits for the display, as the window's own pacer does.
                        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
                        let start = std::time::Instant::now();
                        window
                            .present_rects(width, height, &frame, &[rect])
                            .unwrap();
                        start.elapsed().as_secs_f32() * 1000.0
                    })
                    .collect();
                times.sort_by(f32::total_cmp);
                let late = times.iter().filter(|&&ms| ms > 8.0).count();
                eprintln!(
                    "{w}x{h} {name}: {:.2} ms, worst {:.2} ms, {late} over 8 ms",
                    times[120], times[239]
                );
            }
        }
    }
}

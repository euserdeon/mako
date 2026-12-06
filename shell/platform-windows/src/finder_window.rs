//! Native high-performance borderless Win32 window for Mako Finder.
//!
//! Uses `WS_OVERLAPPEDWINDOW` with `WM_NCCALCSIZE -> 0` + Windows 11 `DWMWCP_ROUND` rounded corners,
//! native DWM shadows, Aero Snap / Snap Layouts, reusable 32-bit `DIBSection` with dirty-rect `BitBlt`,
//! `WM_DROPFILES` external drag-in, and native Win32 context menus.

use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;

use shell_core::{DockTheme, DockThemeMode, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetMonitorInfoW, HBITMAP,
    HDC, HGDIOBJ, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC, SRCCOPY,
    ScreenToClient, SelectObject, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RegGetValueW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_ADD, VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F2, VK_F5, VK_HOME,
    VK_LEFT, VK_MENU, VK_NEXT, VK_NUMPAD0, VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_SUBTRACT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
    HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IDC_IBEAM,
    IDC_SIZEWE, IsIconic, IsZoomed, KillTimer, LoadCursorW, MINMAXINFO, MSG, NCCALCSIZE_PARAMS,
    PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME,
    SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MOUSEHWHEEL,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN,
    WM_SETCURSOR, WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WM_XBUTTONDOWN, WNDCLASSEXW,
    WS_CLIPCHILDREN, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::dpi::primary_monitor_metrics;
use crate::glass_menu::{
    AnchorPlacement, GlassBackdropContext, GlassMenuEntry, GlassMenuIcon, show_glass_menu,
};
use crate::ole_drag::{OleInitGuard, start_ole_file_drag};
use crate::tracker::to_wide_null;
use crate::window::DwmVsyncPacer;

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_APP_FINDER_WAKE: u32 = 0x8000 + 24;
const WM_APP_FINDER_VSYNC: u32 = 0x8000 + 25;
const SMOKE_TIMER_ID: usize = 2;

/// Native modifier flags passed with Finder window input events.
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
    Text,
}

/// High-level events dispatched by `FinderWindow`.
#[derive(Debug, Clone)]
pub enum FinderWindowEvent {
    MouseMove { x: f32, y: f32, mods: WinModifiers },
    MouseLeave,
    CaptureLost,
    MouseDown { x: f32, y: f32, button: u8, mods: WinModifiers },
    MouseUp { x: f32, y: f32, button: u8, mods: WinModifiers },
    DoubleClick { x: f32, y: f32, mods: WinModifiers },
    Wheel { x: f32, y: f32, delta_x: f32, delta_y: f32, mods: WinModifiers },
    KeyDown { vk: u16, mods: WinModifiers },
    Char(char),
    Resized { width: u32, height: u32, dpi_scale: f32 },
    FocusChanged(bool),
    SystemThemeChanged(bool),
    /// The user finished moving or resizing the window.
    MoveFinished,
    /// The desktop wallpaper changed.
    WallpaperChanged,
    ExternalDrop(Vec<PathBuf>),
    WorkerWake,
    AnimationTick,
    SmokeTimeout,
    PaintRequested,
    CloseRequested,
    ContextMenuSelected(FinderMenuAction),
    ContextMenuDismissed,
}

/// Menu actions returned by `FinderWindow::show_context_menu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderMenuAction {
    Open,
    QuickLook,
    NewFolder,
    Cut,
    Copy,
    Paste,
    Rename,
    Trash,
    DeletePermanent,
    OpenInTerminal,
    RevealInExplorer,
    Properties,
    ToggleHidden,
    ToggleFoldersFirst,
    NewTab,
    ToggleTag(u8),
}

/// Configuration for building the native Win32 Finder popup menu.
#[derive(Debug, Clone)]
pub struct FinderMenuSpec {
    pub is_item_menu: bool,
    pub is_single_item: bool,
    pub is_toolbar_tags_only: bool,
    pub is_toolbar_more_only: bool,
    pub can_paste: bool,
    pub can_create_folder: bool,
    pub show_hidden: bool,
    pub folders_first: bool,
    /// Theme of the Liquid Glass context menu (synced with the Dock, independent of Windows app theme).
    pub glass_dark_mode: bool,
    /// Bitmask for the 7 macOS tag colors (bit 0 = Red .. bit 6 = Gray).
    pub active_tags_mask: u8,
}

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

/// Callback handler implemented by `finder-bin` to drive `FinderWindow` without `unsafe`.
pub trait FinderWindowHandler {
    fn is_drag_area(&self, local_x: f32, local_y: f32) -> bool;
    /// The window button the app draws at client point `(x, y)`, if any: the shell asks (see
    /// [`window_button_query_message`]) so it can animate a minimize or close before it happens.
    fn window_button_at(&self, _x: f32, _y: f32) -> Option<WindowButtonKind> {
        None
    }
    fn cursor_shape(&self) -> WinCursor;
    fn on_event(&mut self, window: &mut FinderWindow, event: FinderWindowEvent);
}

/// Thread-safe handle allowing background worker threads to wake the Win32 `GetMessageW` loop.
#[derive(Debug, Clone, Copy)]
pub struct FinderWakeHandle(isize);

impl FinderWakeHandle {
    pub(crate) fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    pub fn wake(self) {
        if self.0 != 0 {
            // SAFETY: `PostMessageW` is thread-safe and delivers `WM_APP_FINDER_WAKE` asynchronously.
            let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_APP_FINDER_WAKE, WPARAM(0), LPARAM(0)) };
        }
    }
}

struct WindowDib {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    width: u32,
    height: u32,
}

impl WindowDib {
    fn new(width: u32, height: u32) -> Result<Self, PortError> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: Creates a screen-compatible memory DC.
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
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: Allocates a reusable 32-bit top-down BGRA DIB section.
        let bitmap =
            unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) }
                .map_err(|e| {
                    let _ = unsafe { DeleteDC(mem_dc) };
                    PortError::OsError {
                        op: "CreateDIBSection",
                        message: e.to_string(),
                    }
                })?;
        if raw_bits.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
            }
            return Err(PortError::OsError {
                op: "CreateDIBSection",
                message: "null pixel pointer".to_string(),
            });
        }
        // SAFETY: Selects our DIB into `mem_dc`; restored on Drop.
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

    fn copy_rect(&mut self, src: &[u32], src_w: usize, rect: ScreenRect) {
        let x0 = rect.x.max(0) as usize;
        let y0 = rect.y.max(0) as usize;
        let x1 = (rect.right().min(self.width as i32)).max(0) as usize;
        let y1 = (rect.bottom().min(self.height as i32)).max(0) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let dw = self.width as usize;
        // SAFETY: `self.bits` covers `self.width * self.height` valid `u32` elements.
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, dw * (self.height as usize)) };
        let span = x1 - x0;
        for y in y0..y1 {
            let s_off = y * src_w + x0;
            let d_off = y * dw + x0;
            if s_off + span <= src.len() && d_off + span <= dst.len() {
                dst[d_off..d_off + span].copy_from_slice(&src[s_off..s_off + span]);
            }
        }
    }
}

impl Drop for WindowDib {
    fn drop(&mut self) {
        // SAFETY: Releases GDI bitmap and DC cleanly.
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

struct PendingFinderMenu {
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    placement: AnchorPlacement,
    dpi_scale: f32,
    spec: FinderMenuSpec,
    dcomp_ctx: Option<Arc<DCompContext>>,
}

/// Native borderless Win32 Finder window with DWM rounded corners, live DirectComposition
/// Tidal Glass `HostBackdrop` (sidebar/toolbar blur), and automatic dirty-rect `BitBlt` fallback.
use windows::Win32::UI::WindowsAndMessaging::{
    HICON, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, SM_CXICON as SM_CXICON_METRIC,
    SM_CXSMICON as SM_CXSMICON_METRIC, SYSTEM_METRICS_INDEX,
};

/// The executable's own application icon (resource id 1) at a system icon size, if it has
/// one; otherwise Windows falls back to the generic application icon.
fn app_icon(module: windows::Win32::Foundation::HMODULE, metric: SYSTEM_METRICS_INDEX) -> HICON {
    // SAFETY: Reads a system metric and loads a shared icon from this module's resources.
    unsafe {
        let size = GetSystemMetrics(metric);
        LoadImageW(
            Some(module.into()),
            PCWSTR(std::ptr::without_provenance(1)), // MAKEINTRESOURCE(1)
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
    }
    .map(|handle| HICON(handle.0))
    .unwrap_or_default()
}

/// macOS Tahoe window corner radius, in DIPs.
const SETTINGS_CORNER_RADIUS: f32 = 26.0;
/// `DWMWA_COLOR_NONE`: no window border.
const DWMWA_COLOR_NONE_VALUE: u32 = 0xFFFF_FFFE;

pub struct FinderWindow {
    hwnd: HWND,
    settings: bool,
    dib: Option<WindowDib>,
    host_backdrop: Option<HostBackdrop>,
    backdrop_mask: Vec<u32>,
    backdrop_mask_ready: bool,
    dcomp_ctx: Option<Arc<DCompContext>>,
    pending_context_menu: Option<PendingFinderMenu>,
    context_menu_open: bool,
    pending_external_drag: Option<(Vec<PathBuf>, bool)>,
    vsync_pacer: DwmVsyncPacer,
    anim_active: bool,
    last_system_dark_mode: bool,
    tracking_leave: bool,
    _ole: Option<OleInitGuard>,
}

impl FinderWindow {
    pub fn create(rect: ScreenRect, title: &str, dark_mode: bool) -> Result<Self, PortError> {
        Self::create_window(rect, title, dark_mode, false, true)
    }

    pub(crate) fn create_settings(
        rect: ScreenRect,
        dark_mode: bool,
        use_backdrop: bool,
    ) -> Result<Self, PortError> {
        Self::create_window(rect, "Mako Settings", dark_mode, true, use_backdrop)
    }

    fn create_window(
        rect: ScreenRect,
        title: &str,
        dark_mode: bool,
        settings: bool,
        use_backdrop: bool,
    ) -> Result<Self, PortError> {
        let ole = if settings { None } else { OleInitGuard::init() };

        // SAFETY: Fetches module instance handle.
        let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| PortError::OsError {
            op: "GetModuleHandleW",
            message: e.to_string(),
        })?;

        let class_name = if settings { w!("MakoSettingsWindow") } else { w!("MakoFinderWindow") };
        // SAFETY: Loads standard arrow cursor.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let (icon, icon_small) = (
            app_icon(hmodule, SM_CXICON_METRIC),
            app_icon(hmodule, SM_CXSMICON_METRIC),
        );
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(finder_wnd_proc),
            hInstance: hmodule.into(),
            hIcon: icon,
            hIconSm: icon_small,
            hCursor: cursor,
            lpszClassName: class_name,
            ..Default::default()
        };
        // SAFETY: Registers the Finder window class once.
        let _ = unsafe { RegisterClassExW(&wc) };

        let wide_title = to_wide_null(title);
        let create_hwnd = |ex_style| {
            // SAFETY: Creates our top-level borderless-client window (`WM_NCCALCSIZE -> 0`).
            unsafe {
                CreateWindowExW(
                    ex_style,
                    class_name,
                    PCWSTR(wide_title.as_ptr()),
                    WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
                    rect.x,
                    rect.y,
                    rect.width.max(640),
                    rect.height.max(420),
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
        // gracefully fall back to a classic GDI `BitBlt` window if unavailable.
        let dcomp_ctx = use_backdrop.then(DCompContext::new).flatten().map(Arc::new);
        let (hwnd, host_backdrop) = if let Some(ref ctx) = dcomp_ctx
            && let Ok(dxgi) = ctx.dxgi_device()
            && let Ok(glass_hwnd) = create_hwnd(WS_EX_NOREDIRECTIONBITMAP)
        {
            let mut client_rc = RECT::default();
            let _ = unsafe { GetClientRect(glass_hwnd, &mut client_rc) };
            let cw = (client_rc.right - client_rc.left).max(1);
            let ch = (client_rc.bottom - client_rc.top).max(1);
            match HostBackdrop::new_window(
                glass_hwnd,
                ScreenRect::new(0, 0, cw, ch),
                &dxgi,
                dark_mode,
                settings,
            ) {
                Ok(backdrop) => (glass_hwnd, Some(backdrop)),
                Err(_) => {
                    // SAFETY: Tears down unused `WS_EX_NOREDIRECTIONBITMAP` HWND before GDI fallback.
                    let _ = unsafe { DestroyWindow(glass_hwnd) };
                    (create_hwnd(Default::default())?, None)
                }
            }
        } else {
            (create_hwnd(Default::default())?, None)
        };

        // Enable Windows 11 rounded corners + immersive dark/light shadow framing.
        let corner_pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        // SAFETY: Optional DWM attributes; safely ignored on older Windows 10 builds.
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner_pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast::<c_void>(),
                std::mem::size_of_val(&corner_pref) as u32,
            )
        };
        if settings
            && host_backdrop.is_some()
            && std::env::var_os("MAKO_SETTINGS_SYSTEM_FRAME").is_none()
            && crate::settings_shadow::attach(hwnd, SETTINGS_CORNER_RADIUS, dark_mode)
        {
            // Our own rounded clip shapes the window, so DWM's frame (its small corner, dark
            // edge and shadow) is switched off and our own macOS shadow sits beneath instead.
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
        if settings && host_backdrop.is_some() {
            // Drop the 1px DWM outline that would trace the smaller system corner.
            let none = DWMWA_COLOR_NONE_VALUE;
            // SAFETY: Optional DWM attribute on this thread's window (Windows 11+).
            let _ = unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    windows::Win32::Graphics::Dwm::DWMWA_BORDER_COLOR,
                    (&none as *const u32).cast::<c_void>(),
                    std::mem::size_of_val(&none) as u32,
                )
            };
        }
        let vsync_pacer = DwmVsyncPacer::new(hwnd, WM_APP_FINDER_VSYNC);
        let mut win = Self {
            hwnd,
            settings,
            dib: None,
            host_backdrop,
            backdrop_mask: Vec::new(),
            backdrop_mask_ready: false,
            dcomp_ctx,
            pending_context_menu: None,
            context_menu_open: false,
            pending_external_drag: None,
            vsync_pacer,
            anim_active: false,
            last_system_dark_mode: windows_apps_use_dark_theme(),
            tracking_leave: false,
            _ole: ole,
        };
        win.set_dark_mode(dark_mode);
        // Accept external file drops (`WM_DROPFILES`).
        // SAFETY: Registers HWND for Explorer drag-and-drop.
        if !settings {
            unsafe { DragAcceptFiles(hwnd, true) };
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
        // SAFETY: Displays and activates the Finder window.
        if !settings {
            let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
        }
        Ok(win)
    }

    pub fn wake_handle(&self) -> FinderWakeHandle {
        FinderWakeHandle(self.hwnd.0 as isize)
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

    pub fn set_title(&self, title: &str) {
        let wide = to_wide_null(title);
        // SAFETY: Updates window caption shown in Alt+Tab / Dock.
        let _ = unsafe { SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr())) };
    }

    pub fn has_glass_backdrop(&self) -> bool {
        self.host_backdrop.is_some()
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
            let _ = hb.set_window_theme(dark, self.settings);
        }
        if self.settings {
            crate::settings_shadow::set_dark(self.hwnd, dark);
        }
    }

    /// macOS-sized window corners for Settings: a rounded composition clip instead of
    /// Windows' small DWM rounding, square while maximized.
    fn update_settings_corners(&mut self) {
        // SAFETY: Queries this thread's own window.
        let maximized = unsafe { windows::Win32::UI::WindowsAndMessaging::IsZoomed(self.hwnd) }
            .as_bool();
        let dpi = self.client_size_and_dpi().2;
        let radius = if maximized { 0.0 } else { (SETTINGS_CORNER_RADIUS * dpi).round() };
        if let Some(ref mut hb) = self.host_backdrop {
            let _ = hb.set_corner_radius(radius);
        }
    }

    pub fn minimize(&self) {
        // SAFETY: Standard Win32 minimize.
        let _ = unsafe { ShowWindow(self.hwnd, SW_MINIMIZE) };
    }

    pub fn focus_and_restore(&self) {
        // SAFETY: Restores minimized Finder window and brings it to foreground.
        unsafe {
            if IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub(crate) fn is_minimized(&self) -> bool {
        unsafe { IsIconic(self.hwnd).as_bool() }
    }

    #[cfg(test)]
    pub(crate) fn hide(&self) {
        self.release_pointer();
        let _ = unsafe { ShowWindow(self.hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE) };
    }

    pub(crate) fn capture_pointer(&self) {
        // SAFETY: The window belongs to the current UI thread.
        unsafe { SetCapture(self.hwnd) };
    }

    pub(crate) fn release_pointer(&self) {
        // SAFETY: Release only capture owned by this window on the current UI thread.
        unsafe {
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == self.hwnd }
    }

    pub fn toggle_maximize(&self) {
        // SAFETY: Toggles between maximized and restored window states.
        unsafe {
            if IsZoomed(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(self.hwnd, SW_MAXIMIZE);
            }
        }
    }

    pub fn request_close(&self) {
        // SAFETY: Posts quit message to end the blocking `GetMessageW` loop cleanly.
        unsafe { PostQuitMessage(0) };
    }

    /// Queues a Win32 OLE drag-out session to run outside `DispatchMessageW` so no `wnd_proc`
    /// borrow is held while `DoDragDrop` pumps the modal drag message loop.
    pub fn queue_external_drag(&mut self, paths: Vec<PathBuf>, copy_mode: bool) {
        if !paths.is_empty() {
            self.pending_external_drag = Some((paths, copy_mode));
        }
    }

    /// Releases mouse capture and starts a Win32 OLE drag-out session for `paths`.
    pub fn start_external_drag(&self, paths: &[PathBuf], copy_mode: bool) -> Result<u32, PortError> {
        // SAFETY: Release any active mouse capture before handing control to `DoDragDrop`.
        let _ = unsafe { ReleaseCapture() };
        start_ole_file_drag(paths, copy_mode)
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
        if self.settings {
            self.update_settings_corners();
        }
        if let Some(ref mut hb) = self.host_backdrop {
            let rect = ScreenRect::new(0, 0, width as i32, height as i32);
            return hb
                .present_overlay_solid_mask(
                    rect,
                    pixels,
                    &mut self.backdrop_mask,
                    &mut self.backdrop_mask_ready,
                    dirty_rects,
                )
                .map_err(|e| PortError::OsError {
                    op: "HostBackdrop::present",
                    message: e.to_string(),
                });
        }
        let needs_alloc = match self.dib {
            Some(ref d) => d.width != width || d.height != height,
            None => true,
        };
        if needs_alloc {
            self.dib = Some(WindowDib::new(width, height)?);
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
            // SAFETY: Blits only the dirty rectangle from our offscreen DIBSection.
            let _ = unsafe {
                BitBlt(
                    hdc,
                    r.x,
                    r.y,
                    r.width,
                    r.height,
                    Some(dib.mem_dc),
                    r.x,
                    r.y,
                    SRCCOPY,
                )
            };
        }
        // SAFETY: Releases DC acquired from `GetDC`.
        let _ = unsafe { ReleaseDC(Some(self.hwnd), hdc) };
        Ok(())
    }

    fn monitor_rect(&self) -> ScreenRect {
        // SAFETY: Queries monitor bounds containing this Finder window.
        let hmon = unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !hmon.is_invalid() && unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            let r = mi.rcMonitor;
            return ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
        }
        primary_monitor_metrics().screen_rect
    }

    /// Queues the shared Tidal Glass context menu at client coordinates `(local_x, local_y)` to
    /// open cleanly outside `DispatchMessageW` (zero re-entrancy into `finder_wnd_proc`).
    pub fn queue_context_menu(
        &mut self,
        local_x: f32,
        local_y: f32,
        spec: FinderMenuSpec,
    ) -> bool {
        if self.context_menu_open {
            return false;
        }
        let mut pt = POINT {
            x: local_x.round() as i32,
            y: local_y.round() as i32,
        };
        // SAFETY: Maps exact client coordinates to screen space (accurate even when maximized).
        let _ = unsafe { ClientToScreen(self.hwnd, &mut pt) };
        let monitor_rect = self.monitor_rect();
        let (_, _, dpi_scale) = self.client_size_and_dpi();
        if self.dcomp_ctx.is_none() {
            self.dcomp_ctx = DCompContext::new().map(Arc::new);
        }
        let placement = if spec.is_toolbar_tags_only || spec.is_toolbar_more_only {
            AnchorPlacement::Below
        } else {
            AnchorPlacement::Cursor
        };
        self.pending_context_menu = Some(PendingFinderMenu {
            anchor: (pt.x, pt.y),
            monitor_rect,
            placement,
            dpi_scale,
            spec,
            dcomp_ctx: self.dcomp_ctx.clone(),
        });
        true
    }

    /// Runs the blocking event-driven Win32 message loop (`0%` CPU while idle).
    pub fn run_event_loop<H: FinderWindowHandler>(&mut self, handler: &mut H) {
        let hwnd = self.hwnd;
        let ctx = RefCell::new(LoopContext {
            window: self,
            handler,
        });
        let ptr = (&raw const ctx) as isize;

        // SAFETY: Stores stack-pinned `RefCell<LoopContext>` in `GWLP_USERDATA` for this loop.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr) };
        let show = ctx.borrow().window.settings;
        if show {
            // The caller has already composed the first frame while hidden.
            let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
        }

        let mut msg = MSG::default();
        // SAFETY: Blocking event-driven Win32 loop.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let pending_drag = ctx.borrow_mut().window.pending_external_drag.take();
            if let Some((paths, copy_mode)) = pending_drag {
                // Run modal OLE `DoDragDrop` with NO `LoopContext` borrow held.
                let _ = unsafe { ReleaseCapture() };
                let _ = start_ole_file_drag(&paths, copy_mode);
            }

            let pending_menu = ctx.borrow_mut().window.pending_context_menu.take();
            if let Some(menu) = pending_menu {
                ctx.borrow_mut().window.context_menu_open = true;
                // Release any Finder mouse capture and run the modal glass popup with NO
                // `LoopContext` borrow held so Finder handles `WM_ACTIVATE`/`WM_PAINT` safely.
                let _ = unsafe { ReleaseCapture() };
                let action = menu.show();
                let mut context = ctx.borrow_mut();
                let LoopContext { window, handler } = &mut *context;
                window.context_menu_open = false;
                if let Some(action) = action {
                    handler.on_event(window, FinderWindowEvent::ContextMenuSelected(action));
                } else {
                    handler.on_event(window, FinderWindowEvent::ContextMenuDismissed);
                }
            }
        }

        // SAFETY: Clears `GWLP_USERDATA` before `ctx` leaves the stack.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
    }
}

impl PendingFinderMenu {
    fn show(self) -> Option<FinderMenuAction> {
        let Self {
            anchor,
            monitor_rect,
            placement,
            dpi_scale,
            spec,
            dcomp_ctx,
        } = self;

        const ID_OPEN: u32 = 101;
        const ID_QUICKLOOK: u32 = 102;
        const ID_NEW_FOLDER: u32 = 103;
        const ID_CUT: u32 = 104;
        const ID_COPY: u32 = 105;
        const ID_PASTE: u32 = 106;
        const ID_RENAME: u32 = 107;
        const ID_TRASH: u32 = 108;
        const ID_DELETE_PERM: u32 = 109;
        const ID_TERMINAL: u32 = 110;
        const ID_EXPLORER: u32 = 111;
        const ID_PROPS: u32 = 112;
        const ID_HIDDEN: u32 = 114;
        const ID_FOLDERS_FIRST: u32 = 115;
        const ID_NEW_TAB: u32 = 116;
        const ID_TAG_BASE: u32 = 200;

        let tag_names = ["Red", "Orange", "Yellow", "Green", "Blue", "Purple", "Gray"];
        let build_tag_items = || -> Vec<GlassMenuEntry> {
            tag_names
                .iter()
                .enumerate()
                .map(|(i, &label)| GlassMenuEntry::Item {
                    id: ID_TAG_BASE + i as u32,
                    label: label.to_string(),
                    icon: GlassMenuIcon::Tag,
                    shortcut_text: None,
                    checked: (spec.active_tags_mask & (1 << i)) != 0,
                    destructive: false,
                })
                .collect()
        };

        let item = |id: u32,
                    label: &str,
                    icon: GlassMenuIcon,
                    shortcut: Option<&str>,
                    checked: bool,
                    destructive: bool| GlassMenuEntry::Item {
            id,
            label: label.to_string(),
            icon,
            shortcut_text: shortcut.map(str::to_string),
            checked,
            destructive,
        };

        let mut entries = Vec::with_capacity(16);
        if spec.is_toolbar_tags_only {
            entries.extend(build_tag_items());
        } else if spec.is_toolbar_more_only {
            entries.push(item(ID_NEW_TAB, "New Tab", GlassMenuIcon::NewTab, Some("Ctrl+T"), false, false));
            if spec.can_create_folder {
                entries.push(item(
                    ID_NEW_FOLDER,
                    "New Folder",
                    GlassMenuIcon::NewFolder,
                    Some("Ctrl+Shift+N"),
                    false,
                    false,
                ));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_FOLDERS_FIRST,
                "Keep Folders on Top",
                GlassMenuIcon::Folder,
                None,
                spec.folders_first,
                false,
            ));
            entries.push(item(
                ID_HIDDEN,
                "Show Hidden Files",
                GlassMenuIcon::QuickLook,
                Some("Ctrl+H"),
                spec.show_hidden,
                false,
            ));
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_TERMINAL,
                "Open in Terminal",
                GlassMenuIcon::Terminal,
                None,
                false,
                false,
            ));
            entries.push(item(
                ID_EXPLORER,
                "Reveal in Explorer",
                GlassMenuIcon::Reveal,
                None,
                false,
                false,
            ));
        } else if spec.is_item_menu {
            entries.push(item(ID_OPEN, "Open", GlassMenuIcon::Open, Some("Enter"), false, false));
            if spec.is_single_item {
                entries.push(item(
                    ID_QUICKLOOK,
                    "Quick Look",
                    GlassMenuIcon::QuickLook,
                    Some("Space"),
                    false,
                    false,
                ));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(ID_CUT, "Cut", GlassMenuIcon::Cut, Some("Ctrl+X"), false, false));
            entries.push(item(ID_COPY, "Copy", GlassMenuIcon::Copy, Some("Ctrl+C"), false, false));
            if spec.can_paste {
                entries.push(item(ID_PASTE, "Paste", GlassMenuIcon::Paste, Some("Ctrl+V"), false, false));
            }
            if spec.is_single_item {
                entries.push(item(ID_RENAME, "Rename", GlassMenuIcon::Rename, Some("F2"), false, false));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(GlassMenuEntry::Submenu {
                label: "Tags".to_string(),
                icon: GlassMenuIcon::Tag,
                items: build_tag_items(),
            });
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_TERMINAL,
                "Open in Terminal",
                GlassMenuIcon::Terminal,
                None,
                false,
                false,
            ));
            entries.push(item(
                ID_EXPLORER,
                "Reveal in Explorer",
                GlassMenuIcon::Reveal,
                None,
                false,
                false,
            ));
            if spec.is_single_item {
                entries.push(item(
                    ID_PROPS,
                    "Get Info / Properties",
                    GlassMenuIcon::Info,
                    None,
                    false,
                    false,
                ));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_TRASH,
                "Move to Recycle Bin",
                GlassMenuIcon::Trash,
                Some("Del"),
                false,
                true,
            ));
            entries.push(item(
                ID_DELETE_PERM,
                "Delete Permanently",
                GlassMenuIcon::Delete,
                Some("Shift+Del"),
                false,
                true,
            ));
        } else {
            if spec.can_create_folder {
                entries.push(item(
                    ID_NEW_FOLDER,
                    "New Folder",
                    GlassMenuIcon::NewFolder,
                    Some("Ctrl+Shift+N"),
                    false,
                    false,
                ));
            }
            if spec.can_paste {
                entries.push(item(ID_PASTE, "Paste", GlassMenuIcon::Paste, Some("Ctrl+V"), false, false));
            }
            if !entries.is_empty() {
                entries.push(GlassMenuEntry::Separator);
            }
            entries.push(item(
                ID_TERMINAL,
                "Open in Terminal",
                GlassMenuIcon::Terminal,
                None,
                false,
                false,
            ));
            entries.push(item(
                ID_EXPLORER,
                "Reveal in Explorer",
                GlassMenuIcon::Reveal,
                None,
                false,
                false,
            ));
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_HIDDEN,
                "Show Hidden Files",
                GlassMenuIcon::QuickLook,
                Some("Ctrl+H"),
                spec.show_hidden,
                false,
            ));
        }

        let theme = DockTheme::from_mode(if spec.glass_dark_mode {
            DockThemeMode::Dark
        } else {
            DockThemeMode::Light
        });
        let backdrop = GlassBackdropContext {
            dcomp_ctx: dcomp_ctx.as_deref(),
            capture_source: None,
            host_backdrop: None,
            liquid_droplet: false,
        };

        let cmd = show_glass_menu(
            anchor,
            monitor_rect,
            placement,
            &theme,
            dpi_scale,
            &entries,
            backdrop,
        )?;
        match cmd {
            ID_OPEN => Some(FinderMenuAction::Open),
            ID_QUICKLOOK => Some(FinderMenuAction::QuickLook),
            ID_NEW_FOLDER => Some(FinderMenuAction::NewFolder),
            ID_CUT => Some(FinderMenuAction::Cut),
            ID_COPY => Some(FinderMenuAction::Copy),
            ID_PASTE => Some(FinderMenuAction::Paste),
            ID_RENAME => Some(FinderMenuAction::Rename),
            ID_TRASH => Some(FinderMenuAction::Trash),
            ID_DELETE_PERM => Some(FinderMenuAction::DeletePermanent),
            ID_TERMINAL => Some(FinderMenuAction::OpenInTerminal),
            ID_EXPLORER => Some(FinderMenuAction::RevealInExplorer),
            ID_PROPS => Some(FinderMenuAction::Properties),
            ID_HIDDEN => Some(FinderMenuAction::ToggleHidden),
            ID_FOLDERS_FIRST => Some(FinderMenuAction::ToggleFoldersFirst),
            ID_NEW_TAB => Some(FinderMenuAction::NewTab),
            id if (ID_TAG_BASE..ID_TAG_BASE + 7).contains(&id) => {
                Some(FinderMenuAction::ToggleTag((id - ID_TAG_BASE) as u8))
            }
            _ => None,
        }
    }
}

impl Drop for FinderWindow {
    fn drop(&mut self) {
        self.set_animating(false);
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
struct LoopContext<'a> {
    window: &'a mut FinderWindow,
    handler: &'a mut dyn FinderWindowHandler,
}

fn current_modifiers() -> WinModifiers {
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
    pub const F2: u16 = VK_F2.0;
    pub const F5: u16 = VK_F5.0;
    pub const OEM_PLUS: u16 = VK_OEM_PLUS.0;
    pub const OEM_MINUS: u16 = VK_OEM_MINUS.0;
    pub const ADD: u16 = VK_ADD.0;
    pub const SUBTRACT: u16 = VK_SUBTRACT.0;
    pub const NUMPAD0: u16 = VK_NUMPAD0.0;
}

pub(crate) fn apps_use_light_theme_dword_is_dark(dword: u32) -> bool {
    dword == 0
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

fn is_immersive_color_or_null(lparam: LPARAM) -> bool {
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

unsafe extern "system" fn finder_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // Settings' own shadow follows the window (a no-op for every other window).
    crate::settings_shadow::observe(hwnd, msg, wparam.0);
    // Remove standard non-client titlebar while keeping DWM shadow, rounded corners & Aero Snap!
    if msg == WM_NCCALCSIZE && wparam.0 != 0 {
        if unsafe { IsZoomed(hwnd).as_bool() } && lparam.0 != 0 {
            // Inset maximized client rect by invisible sizing border so edges never clip off-screen.
            let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
            let pad = unsafe { GetSystemMetrics(SM_CXPADDEDBORDER) };
            let bx = unsafe { GetSystemMetrics(SM_CXFRAME) } + pad;
            let by = unsafe { GetSystemMetrics(SM_CYFRAME) } + pad;
            params.rgrc[0].left += bx;
            params.rgrc[0].top += by;
            params.rgrc[0].right -= bx;
            params.rgrc[0].bottom -= by;
        }
        return LRESULT(0);
    }

    if msg == WM_GETMINMAXINFO && lparam.0 != 0 {
        // SAFETY: `lparam` points to Win32 `MINMAXINFO`.
        let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        mmi.ptMinTrackSize.x = 680;
        mmi.ptMinTrackSize.y = 420;
        return LRESULT(0);
    }

    // SAFETY: Retrieves our `RefCell<LoopContext>` pointer stored during `run_event_loop`.
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    let cell = unsafe { &*(raw as *const RefCell<LoopContext<'_>>) };
    let Ok(mut context) = cell.try_borrow_mut() else {
        // Synchronous Win32 notifications (e.g. from `ShowWindow` / `SetWindowPos` / WinRT
        // `BeginDraw`) can re-enter `finder_wnd_proc`; defer wake & VSync messages so the
        // coalesced `DwmVsyncPacer` pending flag is NEVER stranded at `true`!
        if matches!(msg, WM_APP_FINDER_WAKE | WM_APP_FINDER_VSYNC | WM_CLOSE) {
            let _ = unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        if msg == WM_SETTINGCHANGE && is_immersive_color_or_null(lparam) {
            // SAFETY: `lparam` pointer is transient; re-post `(0, 0)` safely.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_SETTINGCHANGE, WPARAM(0), LPARAM(0)) };
            return LRESULT(0);
        }
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };
    let ctx = &mut *context;

    if msg != 0 && msg == window_button_query_message() {
        let mut client = POINT {
            x: signed_lo_word(lparam.0),
            y: signed_hi_word(lparam.0),
        };
        let _ = unsafe { ScreenToClient(hwnd, &mut client) };
        let kind = ctx.handler.window_button_at(client.x as f32, client.y as f32);
        return LRESULT(kind.map_or(0, |k| k as isize));
    }

    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCHITTEST => {
            let sx = signed_lo_word(lparam.0);
            let sy = signed_hi_word(lparam.0);
            let mut rc = RECT::default();
            let _ = unsafe { GetWindowRect(hwnd, &mut rc) };
            let lx = (sx - rc.left) as f32;
            let ly = (sy - rc.top) as f32;
            let w = (rc.right - rc.left) as f32;
            let h = (rc.bottom - rc.top) as f32;

            // Only allow 8-edge resize borders when not maximized.
            let maximized = unsafe { IsZoomed(hwnd).as_bool() };
            if !maximized {
                let b = 6.0_f32;
                let on_l = lx < b;
                let on_r = lx >= w - b;
                let on_t = ly < b;
                let on_b = ly >= h - b;
                if on_t && on_l {
                    return LRESULT(HTTOPLEFT as isize);
                }
                if on_t && on_r {
                    return LRESULT(HTTOPRIGHT as isize);
                }
                if on_b && on_l {
                    return LRESULT(HTBOTTOMLEFT as isize);
                }
                if on_b && on_r {
                    return LRESULT(HTBOTTOMRIGHT as isize);
                }
                if on_l {
                    return LRESULT(HTLEFT as isize);
                }
                if on_r {
                    return LRESULT(HTRIGHT as isize);
                }
                if on_t {
                    return LRESULT(HTTOP as isize);
                }
                if on_b {
                    return LRESULT(HTBOTTOM as isize);
                }
            }

            let mut client = POINT { x: sx, y: sy };
            let _ = unsafe { ScreenToClient(hwnd, &mut client) };
            if ctx.handler.is_drag_area(client.x as f32, client.y as f32) {
                return LRESULT(HTCAPTION as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                let idc = match ctx.handler.cursor_shape() {
                    WinCursor::Arrow => IDC_ARROW,
                    WinCursor::ResizeEw => IDC_SIZEWE,
                    WinCursor::Text => IDC_IBEAM,
                };
                if let Ok(cur) = unsafe { LoadCursorW(None, idc) } {
                    unsafe { SetCursor(Some(cur)) };
                }
                return LRESULT(1);
            }
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            ctx.handler
                .on_event(ctx.window, FinderWindowEvent::PaintRequested);
            LRESULT(0)
        }
        WM_SIZE => {
            let (w, h, dpi) = ctx.window.client_size_and_dpi();
            ctx.handler.on_event(
                ctx.window,
                FinderWindowEvent::Resized {
                    width: w,
                    height: h,
                    dpi_scale: dpi,
                },
            );
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if ctx.window.settings && lparam.0 != 0 {
                // SAFETY: The suggested screen-space rectangle is valid for this message.
                let r = unsafe { &*(lparam.0 as *const RECT) };
                let _ = unsafe {
                    SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top,
                        SWP_NOACTIVATE | SWP_NOZORDER)
                };
            }
            let (w, h, dpi) = ctx.window.client_size_and_dpi();
            ctx.handler.on_event(
                ctx.window,
                FinderWindowEvent::Resized {
                    width: w,
                    height: h,
                    dpi_scale: dpi,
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
                    .on_event(ctx.window, FinderWindowEvent::WallpaperChanged);
            }
            if is_immersive_color_or_null(lparam) {
                let dark = windows_apps_use_dark_theme();
                if dark != ctx.window.last_system_dark_mode {
                    ctx.window.last_system_dark_mode = dark;
                    ctx.handler
                        .on_event(ctx.window, FinderWindowEvent::SystemThemeChanged(dark));
                }
            }
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_EXITSIZEMOVE => {
            ctx.handler.on_event(ctx.window, FinderWindowEvent::MoveFinished);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) != 0;
            ctx.handler
                .on_event(ctx.window, FinderWindowEvent::FocusChanged(active));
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
                FinderWindowEvent::MouseMove {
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
                .on_event(ctx.window, FinderWindowEvent::MouseLeave);
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let button = match msg {
                WM_LBUTTONDOWN => {
                    // Finder supports drag gestures across its client area. Settings takes
                    // capture explicitly only when the pointer starts a slider drag.
                    if !ctx.window.settings {
                        ctx.window.capture_pointer();
                    }
                    0
                }
                WM_RBUTTONDOWN => 1,
                _ => 2,
            };
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                FinderWindowEvent::MouseDown {
                    x,
                    y,
                    button,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            ctx.handler.on_event(ctx.window, FinderWindowEvent::CaptureLost);
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONUP => {
            ctx.window.release_pointer();
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                FinderWindowEvent::MouseUp {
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
                FinderWindowEvent::DoubleClick {
                    x,
                    y,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_XBUTTONDOWN => {
            let xbtn = ((wparam.0 >> 16) & 0xFFFF) as u16;
            let button = if xbtn == 1 { 3 } else { 4 };
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                FinderWindowEvent::MouseDown {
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
            // `MK_CONTROL` (0x0008) / `MK_SHIFT` (0x0004) are encoded directly in `wparam`.
            mods.ctrl |= (fw_keys & 0x0008) != 0;
            mods.shift |= (fw_keys & 0x0004) != 0;
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
            let lx = pt.x as f32;
            let ly = pt.y as f32;
            let (dx, dy) = if msg == WM_MOUSEWHEEL {
                (0.0, delta)
            } else {
                (delta, 0.0)
            };
            ctx.handler.on_event(
                ctx.window,
                FinderWindowEvent::Wheel {
                    x: lx,
                    y: ly,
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
                FinderWindowEvent::KeyDown {
                    vk: (wparam.0 & 0xFFFF) as u16,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                ctx.handler
                    .on_event(ctx.window, FinderWindowEvent::Char(ch));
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
                    .on_event(ctx.window, FinderWindowEvent::ExternalDrop(paths));
            }
            LRESULT(0)
        }
        WM_APP_FINDER_WAKE => {
            ctx.handler
                .on_event(ctx.window, FinderWindowEvent::WorkerWake);
            LRESULT(0)
        }
        WM_APP_FINDER_VSYNC => {
            ctx.window.vsync_pacer.clear_pending();
            if ctx.window.anim_active {
                ctx.handler
                    .on_event(ctx.window, FinderWindowEvent::AnimationTick);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == SMOKE_TIMER_ID {
                let _ = unsafe { KillTimer(Some(hwnd), SMOKE_TIMER_ID) };
                ctx.handler
                    .on_event(ctx.window, FinderWindowEvent::SmokeTimeout);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { GetWindowPlacement(hwnd, &mut Default::default()) };
            ctx.handler
                .on_event(ctx.window, FinderWindowEvent::CloseRequested);
            LRESULT(0)
        }
        _ => {
            // Native caption dragging, sizing and system commands pump synchronous messages.
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowDisplayAffinity, IsWindowVisible, SC_CLOSE, WDA_NONE, WM_SYSCOMMAND,
    };

    #[test]
    fn native_system_close_reaches_the_hidden_window_handler() {
        #[derive(Default)]
        struct Probe {
            close_requested: bool,
        }

        impl FinderWindowHandler for Probe {
            fn is_drag_area(&self, _: f32, _: f32) -> bool {
                false
            }

            fn cursor_shape(&self) -> WinCursor {
                WinCursor::Arrow
            }

            fn on_event(&mut self, _: &mut FinderWindow, event: FinderWindowEvent) {
                self.close_requested |= matches!(event, FinderWindowEvent::CloseRequested);
            }
        }

        let mut window = FinderWindow::create_settings(ScreenRect::new(0, 0, 680, 420), false, false)
            .expect("create hidden Settings host");
        window.settings = false; // Keep the HWND hidden when attaching the message pump.
        let mut probe = Probe::default();
        // SAFETY: Both messages are posted to this thread's queue in order; no window is shown.
        unsafe {
            PostMessageW(Some(window.hwnd), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0))
                .unwrap();
            PostQuitMessage(0);
        }
        window.run_event_loop(&mut probe);
        assert!(probe.close_requested);
    }

    #[test]
    fn hiding_settings_releases_native_mouse_capture() {
        let window = FinderWindow::create_settings(ScreenRect::new(0, 0, 680, 420), false, false)
            .expect("create hidden Settings host");
        window.capture_pointer();
        // SAFETY: Queries capture on the current thread.
        assert_eq!(unsafe { GetCapture() }, window.hwnd);
        window.hide();
        assert!(
            unsafe { GetCapture() }.is_invalid(),
            "closing Settings during a press leaves the hidden HWND capturing the mouse"
        );
    }

    #[test]
    fn settings_host_presents_full_and_dirty_frames_while_hidden() {
        for use_backdrop in [true, false] {
            let mut window = FinderWindow::create_settings(ScreenRect::new(0, 0, 680, 420), false, use_backdrop)
                .expect("create hidden Settings host");
            let (width, height, _) = window.client_size_and_dpi();
            let mut frame = vec![0xFF_E9EAED; width as usize * height as usize];
            let client = ScreenRect::new(0, 0, width as i32, height as i32);
            window.present_rects(width, height, &frame, &[client]).unwrap();
            let patch = ScreenRect::new(24, 25, 12, 12);
            for y in patch.y..patch.bottom() {
                let start = y as usize * width as usize + patch.x as usize;
                frame[start..start + patch.width as usize].fill(0xFF_FF5F57);
            }
            window.present_rects(width, height, &frame, &[patch]).unwrap();
            let mut affinity = u32::MAX;
            // SAFETY: The window still belongs to this test's thread and has never been shown.
            unsafe {
                GetWindowDisplayAffinity(window.hwnd, &mut affinity).unwrap();
                assert!(!IsWindowVisible(window.hwnd).as_bool());
            }
            assert_eq!(affinity, WDA_NONE.0);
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
}

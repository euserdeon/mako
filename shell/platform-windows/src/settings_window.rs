//! Native borderless Win32 host for Mako Settings: macOS-sized corners and its own shadow
//! over a DirectComposition `HostBackdrop`, with a dirty-rect `BitBlt` fallback.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::Arc;

use shell_core::ScreenRect;
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, SRCCOPY,
    ScreenToClient, SelectObject, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowPlacement, GetWindowRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
    HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, IDC_ARROW, IDC_IBEAM,
    IDC_SIZENS, IDC_SIZEWE, IsIconic, IsWindowVisible, IsZoomed, KillTimer, LoadCursorW,
    MINMAXINFO, MSG, NCCALCSIZE_PARAMS, PostMessageW, PostQuitMessage, RegisterClassExW,
    SM_CXFRAME, SM_CXPADDEDBORDER, SM_CYFRAME, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN,
    WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WM_SETTINGCHANGE, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER,
    WM_XBUTTONDOWN, WNDCLASSEXW, WS_CLIPCHILDREN, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, PCWSTR};

use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::tracker::to_wide_null;
use crate::window::DwmVsyncPacer;

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_APP_SETTINGS_WAKE: u32 = 0x8000 + 24;
const WM_APP_SETTINGS_VSYNC: u32 = 0x8000 + 25;
const SMOKE_TIMER_ID: usize = 2;

pub(crate) use crate::app_window::{WinCursor, WinModifiers};
use crate::app_window::{
    WindowButtonKind, is_immersive_color_or_null, vk, window_button_query_message,
    windows_apps_use_dark_theme,
};

/// High-level events dispatched by `SettingsWindow`.
///
/// Carries the full input payload; Settings reads only part of it.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub enum SettingsWindowEvent {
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
    WorkerWake,
    AnimationTick,
    SmokeTimeout,
    PaintRequested,
    CloseRequested,
}

/// Callback handler implemented by `finder-bin` to drive `SettingsWindow` without `unsafe`.
pub trait SettingsWindowHandler {
    fn is_drag_area(&self, local_x: f32, local_y: f32) -> bool;
    /// The window button the app draws at client point `(x, y)`, if any: the shell asks (see
    /// [`window_button_query_message`]) so it can animate a minimize or close before it happens.
    fn window_button_at(&self, _x: f32, _y: f32) -> Option<WindowButtonKind> {
        None
    }
    fn cursor_shape(&self) -> WinCursor;
    fn on_event(&mut self, window: &mut SettingsWindow, event: SettingsWindowEvent);
}

/// Thread-safe handle allowing background worker threads to wake the Win32 `GetMessageW` loop.
#[derive(Debug, Clone, Copy)]
pub struct SettingsWakeHandle(isize);

impl SettingsWakeHandle {
    pub(crate) fn hwnd(self) -> HWND {
        HWND(self.0 as *mut c_void)
    }

    pub fn wake(self) {
        if self.0 != 0 {
            // SAFETY: `PostMessageW` is thread-safe and delivers `WM_APP_SETTINGS_WAKE` asynchronously.
            let _ = unsafe { PostMessageW(Some(self.hwnd()), WM_APP_SETTINGS_WAKE, WPARAM(0), LPARAM(0)) };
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

/// What tells the window of one of Mako's own apps from another's on this host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AppWindowSpec {
    /// Win32 window class: the shell's window animations know Mako's apps by it.
    pub class: &'static str,
    pub title: &'static str,
    /// The smallest size the window can be dragged to: pixels, or DIPs when `min_in_dips`.
    pub min_size: (i32, i32),
    pub min_in_dips: bool,
}

impl AppWindowSpec {
    pub(crate) const SETTINGS: Self = Self {
        class: "MakoSettingsWindow",
        title: "Mako Settings",
        min_size: (680, 420),
        min_in_dips: false,
    };
    pub(crate) const CALENDAR: Self = Self {
        class: "MakoCalendarWindow",
        title: "Mako Calendar",
        min_size: (880, 560),
        min_in_dips: true,
    };

    /// The smallest window size in pixels at `dpi`.
    fn min_track_size(self, dpi: u32) -> (i32, i32) {
        if !self.min_in_dips {
            return self.min_size;
        }
        let scale = dpi.max(96) as f32 / 96.0;
        (
            (self.min_size.0 as f32 * scale).round() as i32,
            (self.min_size.1 as f32 * scale).round() as i32,
        )
    }
}

thread_local! {
    /// The app whose window this thread hosts (one per process): `WM_GETMINMAXINFO` arrives
    /// before the window has its loop context.
    static HOSTED: Cell<AppWindowSpec> = const { Cell::new(AppWindowSpec::SETTINGS) };
}

/// macOS Tahoe window corner radius, in DIPs.
const SETTINGS_CORNER_RADIUS: f32 = 26.0;
/// `DWMWA_COLOR_NONE`: no window border.
const DWMWA_COLOR_NONE_VALUE: u32 = 0xFFFF_FFFE;

pub struct SettingsWindow {
    hwnd: HWND,
    settings: bool,
    dib: Option<WindowDib>,
    host_backdrop: Option<HostBackdrop>,
    dcomp_ctx: Option<Arc<DCompContext>>,
    vsync_pacer: DwmVsyncPacer,
    anim_active: bool,
    last_system_dark_mode: bool,
    tracking_leave: bool,
}

impl SettingsWindow {
    pub(crate) fn create_settings(
        rect: ScreenRect,
        dark_mode: bool,
        use_backdrop: bool,
    ) -> Result<Self, PortError> {
        Self::create_app(AppWindowSpec::SETTINGS, rect, dark_mode, use_backdrop)
    }

    /// The window of one of Mako's own apps: Settings' rounded glass window, shadow and
    /// animations under `spec`'s class, title and smallest size.
    pub(crate) fn create_app(
        spec: AppWindowSpec,
        rect: ScreenRect,
        dark_mode: bool,
        use_backdrop: bool,
    ) -> Result<Self, PortError> {
        Self::create_window(spec, rect, dark_mode, true, use_backdrop)
    }

    fn create_window(
        spec: AppWindowSpec,
        rect: ScreenRect,
        dark_mode: bool,
        settings: bool,
        use_backdrop: bool,
    ) -> Result<Self, PortError> {
        // SAFETY: Fetches module instance handle.
        let hmodule = unsafe { GetModuleHandleW(None) }.map_err(|e| PortError::OsError {
            op: "GetModuleHandleW",
            message: e.to_string(),
        })?;

        HOSTED.set(spec);
        let wide_class = to_wide_null(spec.class);
        let class_name = PCWSTR(wide_class.as_ptr());
        // SAFETY: Loads standard arrow cursor.
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
        let (icon, icon_small) = (
            app_icon(hmodule, SM_CXICON_METRIC),
            app_icon(hmodule, SM_CXSMICON_METRIC),
        );
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(settings_wnd_proc),
            hInstance: hmodule.into(),
            hIcon: icon,
            hIconSm: icon_small,
            hCursor: cursor,
            lpszClassName: class_name,
            ..Default::default()
        };
        // SAFETY: Registers the window class once; `wide_class` outlives the call.
        let _ = unsafe { RegisterClassExW(&wc) };

        let wide_title = to_wide_null(spec.title);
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
        let vsync_pacer = DwmVsyncPacer::new(hwnd, WM_APP_SETTINGS_VSYNC, 0, None);
        let mut win = Self {
            hwnd,
            settings,
            dib: None,
            host_backdrop,
            dcomp_ctx,
            vsync_pacer,
            anim_active: false,
            last_system_dark_mode: windows_apps_use_dark_theme(),
            tracking_leave: false,
        };
        win.set_dark_mode(dark_mode);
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

    pub fn wake_handle(&self) -> SettingsWakeHandle {
        SettingsWakeHandle(self.hwnd.0 as isize)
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

    /// Only the left `width` pixels of the window, its sidebar, let what is behind it through.
    pub(crate) fn set_glass_width(&mut self, width: f32) {
        if let Some(backdrop) = &mut self.host_backdrop {
            // At worst glass goes on being blurred under what is opaque.
            let _ = backdrop.set_glass_width(width);
        }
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

    pub(crate) fn is_visible(&self) -> bool {
        // SAFETY: Read-only visibility query.
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub(crate) fn is_minimized(&self) -> bool {
        unsafe { IsIconic(self.hwnd).as_bool() }
    }

    pub(crate) fn is_maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd).as_bool() }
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

    pub fn set_animating(&mut self, active: bool) {
        if active == self.anim_active {
            return;
        }
        self.anim_active = active;
        self.vsync_pacer.set_active(active);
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
                .present_overlay_solid_mask(rect, pixels, dirty_rects)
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

    /// Runs the blocking event-driven Win32 message loop (`0%` CPU while idle).
    pub fn run_event_loop<H: SettingsWindowHandler>(&mut self, handler: &mut H) {
        let hwnd = self.hwnd;
        let ctx = RefCell::new(LoopContext {
            window: self,
            handler,
        });
        let ptr = (&raw const ctx) as isize;

        // SAFETY: Stores stack-pinned `RefCell<LoopContext>` in `GWLP_USERDATA` for this loop.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr) };
        // SAFETY: Read-only visibility query.
        let show = ctx.borrow().window.settings && !unsafe { IsWindowVisible(hwnd) }.as_bool();
        if show {
            // The caller has already composed the first frame while hidden. The shell covers
            // the screen first, so it opens like a window brought forward from the Dock.
            crate::win_anim::opening::request_cover(hwnd);
            // SAFETY: Displays and activates the Settings window.
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
        }

        let mut msg = MSG::default();
        // SAFETY: Blocking event-driven Win32 loop.
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

        }

        // SAFETY: Clears `GWLP_USERDATA` before `ctx` leaves the stack.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
    }
}

impl Drop for SettingsWindow {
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
    window: &'a mut SettingsWindow,
    handler: &'a mut dyn SettingsWindowHandler,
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
unsafe extern "system" fn settings_wnd_proc(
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
        // SAFETY: Read-only DPI query on this thread's window.
        let (min_w, min_h) = HOSTED
            .get()
            .min_track_size(unsafe { GetDpiForWindow(hwnd) });
        mmi.ptMinTrackSize.x = min_w;
        mmi.ptMinTrackSize.y = min_h;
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
        // `BeginDraw`) can re-enter `settings_wnd_proc`; defer wake & VSync messages so the
        // coalesced `DwmVsyncPacer` pending flag is NEVER stranded at `true`!
        if matches!(msg, WM_APP_SETTINGS_WAKE | WM_APP_SETTINGS_VSYNC | WM_CLOSE) {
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
                    WinCursor::ResizeNs => IDC_SIZENS,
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
                .on_event(ctx.window, SettingsWindowEvent::PaintRequested);
            LRESULT(0)
        }
        WM_SIZE => {
            let (w, h, dpi) = ctx.window.client_size_and_dpi();
            ctx.handler.on_event(
                ctx.window,
                SettingsWindowEvent::Resized {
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
                SettingsWindowEvent::Resized {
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
                    .on_event(ctx.window, SettingsWindowEvent::WallpaperChanged);
            }
            if is_immersive_color_or_null(lparam) {
                let dark = windows_apps_use_dark_theme();
                if dark != ctx.window.last_system_dark_mode {
                    ctx.window.last_system_dark_mode = dark;
                    ctx.handler
                        .on_event(ctx.window, SettingsWindowEvent::SystemThemeChanged(dark));
                }
            }
            LRESULT(0)
        }
        windows::Win32::UI::WindowsAndMessaging::WM_EXITSIZEMOVE => {
            ctx.handler.on_event(ctx.window, SettingsWindowEvent::MoveFinished);
            LRESULT(0)
        }
        WM_ACTIVATE => {
            let active = (wparam.0 & 0xFFFF) != 0;
            ctx.handler
                .on_event(ctx.window, SettingsWindowEvent::FocusChanged(active));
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
                SettingsWindowEvent::MouseMove {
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
                .on_event(ctx.window, SettingsWindowEvent::MouseLeave);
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
                SettingsWindowEvent::MouseDown {
                    x,
                    y,
                    button,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            ctx.handler.on_event(ctx.window, SettingsWindowEvent::CaptureLost);
            drop(context);
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONUP => {
            ctx.window.release_pointer();
            let x = signed_lo_word(lparam.0) as f32;
            let y = signed_hi_word(lparam.0) as f32;
            ctx.handler.on_event(
                ctx.window,
                SettingsWindowEvent::MouseUp {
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
                SettingsWindowEvent::DoubleClick {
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
                SettingsWindowEvent::MouseDown {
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
                SettingsWindowEvent::Wheel {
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
                SettingsWindowEvent::KeyDown {
                    vk: (wparam.0 & 0xFFFF) as u16,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        // Alt+Left / Alt+Right walk Settings' page history, as in a browser. Every other
        // system key (Alt+F4, Alt+Space, menu mnemonics) keeps its default handling.
        WM_SYSKEYDOWN
            if ctx.window.settings
                && matches!((wparam.0 & 0xFFFF) as u16, vk::LEFT | vk::RIGHT) =>
        {
            ctx.handler.on_event(
                ctx.window,
                SettingsWindowEvent::KeyDown {
                    vk: (wparam.0 & 0xFFFF) as u16,
                    mods: current_modifiers(),
                },
            );
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                ctx.handler
                    .on_event(ctx.window, SettingsWindowEvent::Char(ch));
            }
            LRESULT(0)
        }
        WM_APP_SETTINGS_WAKE => {
            ctx.handler
                .on_event(ctx.window, SettingsWindowEvent::WorkerWake);
            LRESULT(0)
        }
        WM_APP_SETTINGS_VSYNC => {
            ctx.window.vsync_pacer.clear_pending();
            if ctx.window.anim_active {
                ctx.handler
                    .on_event(ctx.window, SettingsWindowEvent::AnimationTick);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == SMOKE_TIMER_ID {
                let _ = unsafe { KillTimer(Some(hwnd), SMOKE_TIMER_ID) };
                ctx.handler
                    .on_event(ctx.window, SettingsWindowEvent::SmokeTimeout);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { GetWindowPlacement(hwnd, &mut Default::default()) };
            ctx.handler
                .on_event(ctx.window, SettingsWindowEvent::CloseRequested);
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
    fn the_calendar_window_minimum_grows_with_the_display_scale() {
        assert_eq!(AppWindowSpec::SETTINGS.min_track_size(144), (680, 420));
        assert_eq!(AppWindowSpec::CALENDAR.min_track_size(96), (880, 560));
        assert_eq!(AppWindowSpec::CALENDAR.min_track_size(144), (1320, 840));
    }

    #[test]
    fn native_system_close_reaches_the_hidden_window_handler() {
        #[derive(Default)]
        struct Probe {
            close_requested: bool,
        }

        impl SettingsWindowHandler for Probe {
            fn is_drag_area(&self, _: f32, _: f32) -> bool {
                false
            }

            fn cursor_shape(&self) -> WinCursor {
                WinCursor::Arrow
            }

            fn on_event(&mut self, _: &mut SettingsWindow, event: SettingsWindowEvent) {
                self.close_requested |= matches!(event, SettingsWindowEvent::CloseRequested);
            }
        }

        let mut window = SettingsWindow::create_settings(ScreenRect::new(0, 0, 680, 420), false, false)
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
        let window = SettingsWindow::create_settings(ScreenRect::new(0, 0, 680, 420), false, false)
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

    /// How long a frame of a maximized Settings takes to hand over, the window hidden:
    /// `cargo test --release -p platform-windows settings_present_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "measures presenting time"]
    fn settings_present_cost() {
        for (w, h) in [(1920, 1052)] {
            let mut window =
                SettingsWindow::create_settings(ScreenRect::new(0, 0, w, h), false, true).unwrap();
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
                        window.present_rects(width, height, &frame, &[rect]).unwrap();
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

    #[test]
    fn settings_host_presents_full_and_dirty_frames_while_hidden() {
        for use_backdrop in [true, false] {
            let mut window = SettingsWindow::create_settings(ScreenRect::new(0, 0, 680, 420), false, use_backdrop)
                .expect("create hidden Settings host");
            let (width, height, _) = window.client_size_and_dpi();
            let mut frame = vec![0xFF_E9EAED; width as usize * height as usize];
            let client = ScreenRect::new(0, 0, width as i32, height as i32);
            window.set_glass_width(220.0);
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
}

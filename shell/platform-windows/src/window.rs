use std::ffi::c_void;

use shell_core::ScreenRect;
use shell_ports::PortError;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, ScreenToClient, SelectObject, ValidateRect,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CS_HREDRAW, CS_VREDRAW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW,
    HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, PostQuitMessage, RegisterClassExW,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetForegroundWindow,
    SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu,
    TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};
use windows::core::w;

use crate::hotkey::EMERGENCY_HOTKEY_ID;
use crate::tracker::WM_APP_WINDOWS_DIRTY;

const WM_MOUSELEAVE: u32 = 0x02A3;
const ANIM_TIMER_ID: usize = 1;
const HEARTBEAT_TIMER_ID: usize = 2;
const LIVE_BACKDROP_TIMER_ID: usize = 3;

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
    AnimationTick,
    LiveBackdropTick,
    HeartbeatTick,
    WindowsDirty,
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

/// Callback interface implemented by `shell-bin` to drive the Win32 Dock window safely.
pub trait DockWindowHandler {
    fn hit_test_interactive(&self, local_x: f32, local_y: f32) -> bool;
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

/// Raw Win32 per-pixel-alpha layered window for the Tidal Glass Dock (ADR D2: zero `winit`).
pub struct LayeredDockWindow {
    hwnd: HWND,
    dib: Option<LayeredDib>,
    anim_timer_active: bool,
    tracking_mouse_leave: bool,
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

        let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        // SAFETY: Creates a borderless transparent top-most popup window.
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class_name,
                w!("Mako Shell Dock"),
                WS_POPUP,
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
        })?;

        // SAFETY: Exclude our Dock from DXGI screen capture so real-time refraction behind the
        // Dock never captures the Dock itself (Windows 10 2004+ / Windows 11).
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            // Low-frequency 100ms watchdog heartbeat timer (detects UI freezes >= 250ms).
            let _ = SetTimer(Some(hwnd), HEARTBEAT_TIMER_ID, 100, None);
            // Live DXGI backdrop poll (~30 Hz when idle; ~5us no-op when desktop behind Dock is static).
            let _ = SetTimer(Some(hwnd), LIVE_BACKDROP_TIMER_ID, 33, None);
        }

        Ok(Self {
            hwnd,
            dib: None,
            anim_timer_active: false,
            tracking_mouse_leave: false,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Commits a premultiplied `0xAARRGGBB` pixel buffer to DWM via `UpdateLayeredWindow`.
    pub fn present(&mut self, rect: ScreenRect, premul_bgra: &[u32]) -> Result<(), PortError> {
        let w = rect.width.max(1) as u32;
        let h = rect.height.max(1) as u32;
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

    /// Starts a crisp high-resolution animation timer only while springs are moving.
    pub fn set_animating(&mut self, animating: bool) {
        if animating && !self.anim_timer_active {
            // SAFETY: Requests 1ms timer precision strictly during active hover/bounce animation
            // (~120–144 FPS cadence on high-refresh displays, 0% CPU when settled).
            unsafe {
                let _ = timeBeginPeriod(1);
                let _ = SetTimer(Some(self.hwnd), ANIM_TIMER_ID, 7, None);
            }
            self.anim_timer_active = true;
        } else if !animating && self.anim_timer_active {
            // SAFETY: Stops the animation timer and restores OS default timer resolution (~0% idle CPU).
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
                let _ = timeEndPeriod(1);
            }
            self.anim_timer_active = false;
        }
    }

    /// Requests a clean exit of the Win32 message loop.
    pub fn request_quit(&self) {
        // SAFETY: Posts `WM_QUIT` to the current thread's message queue.
        unsafe {
            PostQuitMessage(0);
        }
    }

    /// Displays a native Win32 context menu at `(screen_x, screen_y)` for a Dock item or background.
    pub fn show_context_menu(
        &self,
        screen_x: i32,
        screen_y: i32,
        state: ContextMenuState,
    ) -> Option<ContextMenuAction> {
        const CMD_PIN: u32 = 1001;
        const CMD_UNPIN: u32 = 1002;
        const CMD_CLOSE: u32 = 1003;
        const CMD_THEME: u32 = 1004;
        const CMD_REPLACE_TASKBAR: u32 = 1005;
        const CMD_AUTOSTART: u32 = 1006;
        const CMD_EXIT: u32 = 1007;

        // SAFETY: Creates a temporary popup menu, always destroyed before returning.
        let hmenu = unsafe { CreatePopupMenu() }.ok()?;

        // SAFETY: All strings are static NUL-terminated UTF-16 literals via `w!`.
        unsafe {
            if let Some((is_pinned, is_running)) = state.item_state {
                if is_pinned {
                    let _ = AppendMenuW(hmenu, MF_STRING, CMD_UNPIN as usize, w!("Remove from Dock"));
                } else {
                    let _ = AppendMenuW(hmenu, MF_STRING, CMD_PIN as usize, w!("Pin to Dock"));
                }
                if is_running {
                    let _ = AppendMenuW(hmenu, MF_STRING, CMD_CLOSE as usize, w!("Close Window"));
                }
                let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, None);
            }
            let taskbar_flags = MF_STRING
                | if state.replace_taskbar {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(
                hmenu,
                taskbar_flags,
                CMD_REPLACE_TASKBAR as usize,
                w!("Replace Windows Taskbar"),
            );
            let autostart_flags = MF_STRING
                | if state.autostart_enabled {
                    MF_CHECKED
                } else {
                    MF_UNCHECKED
                };
            let _ = AppendMenuW(
                hmenu,
                autostart_flags,
                CMD_AUTOSTART as usize,
                w!("Start with Windows"),
            );
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_THEME as usize,
                w!("Switch Theme (Light / Dark)"),
            );
            let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, None);
            let _ = AppendMenuW(
                hmenu,
                MF_STRING,
                CMD_EXIT as usize,
                w!("Quit & Restore Taskbar (Ctrl+Alt+Shift+F11)"),
            );

            let _ = SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                hmenu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                screen_x,
                screen_y,
                None,
                self.hwnd,
                None,
            );
            let _ = DestroyMenu(hmenu);

            match cmd.0 as u32 {
                CMD_PIN => Some(ContextMenuAction::PinItem),
                CMD_UNPIN => Some(ContextMenuAction::UnpinItem),
                CMD_CLOSE => Some(ContextMenuAction::CloseWindow),
                CMD_THEME => Some(ContextMenuAction::ToggleTheme),
                CMD_REPLACE_TASKBAR => Some(ContextMenuAction::ToggleReplaceTaskbar),
                CMD_AUTOSTART => Some(ContextMenuAction::ToggleAutostart),
                CMD_EXIT => Some(ContextMenuAction::ExitShell),
                _ => None,
            }
        }
    }

    /// Runs the blocking event-driven Win32 message loop until `PostQuitMessage`.
    pub fn run_event_loop(mut self, handler: &mut dyn DockWindowHandler) {
        let mut ctx = WndProcContext {
            window: &mut self,
            handler,
        };
        let ctx_ptr = (&mut ctx as *mut WndProcContext<'_>) as isize;
        let hwnd = ctx.window.hwnd;

        // SAFETY: `ctx` lives on the stack for the entire duration of `GetMessageW` loop and is cleared before returning.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ctx_ptr);
        }

        let mut msg = MSG::default();
        // SAFETY: Standard Win32 blocking message pump (0% CPU when idle).
        while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
            // SAFETY: Dispatches retrieved message to `dock_wnd_proc`.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // SAFETY: Clears `GWLP_USERDATA` before `ctx` drops off the stack.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
    }
}

impl Drop for LayeredDockWindow {
    fn drop(&mut self) {
        if self.anim_timer_active {
            // SAFETY: Restores timer resolution if dropped mid-animation.
            unsafe {
                let _ = timeEndPeriod(1);
            }
            self.anim_timer_active = false;
        }
        if !self.hwnd.is_invalid() {
            // SAFETY: Stops timers and destroys the owned Win32 window.
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
                let _ = KillTimer(Some(self.hwnd), HEARTBEAT_TIMER_ID);
                let _ = KillTimer(Some(self.hwnd), LIVE_BACKDROP_TIMER_ID);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

struct WndProcContext<'a> {
    window: &'a mut LayeredDockWindow,
    handler: &'a mut dyn DockWindowHandler,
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

    // SAFETY: `raw` points to a live `WndProcContext` of the exact same concrete type on this UI thread.
    let ctx = unsafe { &mut *(raw as *mut WndProcContext<'_>) };

    match msg {
        WM_ERASEBKGND => {
            // Never let GDI erase a layered `UpdateLayeredWindow` surface (prevents white flashes).
            return LRESULT(1);
        }
        WM_PAINT => {
            // SAFETY: Marks layered window client area valid without GDI repainting over alpha DIB.
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_NCHITTEST => {
            let sx = (lparam.0 & 0xFFFF) as i16 as i32;
            let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: sx, y: sy };
            // SAFETY: Converts screen point to window-local coordinates.
            let _ = unsafe { ScreenToClient(hwnd, &mut pt) };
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
            let lx = (lparam.0 & 0xFFFF) as i16 as f32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::MouseMove(lx, ly));
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            ctx.window.tracking_mouse_leave = false;
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::MouseLeave);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let lx = (lparam.0 & 0xFFFF) as i16 as f32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::LeftClick(lx, ly));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut pt = POINT { x: lx, y: ly };
            // SAFETY: Converts client point to screen point for `TrackPopupMenu`.
            let _ = unsafe { windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt) };
            ctx.handler.on_event(
                ctx.window,
                DockWindowEvent::RightClick {
                    local_x: lx as f32,
                    local_y: ly as f32,
                    screen_x: pt.x,
                    screen_y: pt.y,
                },
            );
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == ANIM_TIMER_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::AnimationTick);
            } else if wparam.0 == LIVE_BACKDROP_TIMER_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::LiveBackdropTick);
            } else if wparam.0 == HEARTBEAT_TIMER_ID {
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::HeartbeatTick);
            }
            return LRESULT(0);
        }
        WM_APP_WINDOWS_DIRTY => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::WindowsDirty);
            return LRESULT(0);
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::DisplayOrWallpaperChanged);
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

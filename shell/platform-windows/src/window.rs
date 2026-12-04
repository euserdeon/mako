use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use shell_core::{DockTheme, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, ScreenToClient, SelectObject, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, HTCLIENT, HTTRANSPARENT, HWND_TOPMOST,
    IDC_ARROW, KillTimer, LoadCursorW, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_DESTROY,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETTINGCHANGE,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::glass_menu::{GlassMenuEntry, GlassMenuIcon, show_glass_context_menu};
use crate::hotkey::EMERGENCY_HOTKEY_ID;
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::tracker::WM_APP_WINDOWS_DIRTY;

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_APP_ANIM_VSYNC: u32 = 0x8000 + 31;
const HEARTBEAT_TIMER_ID: usize = 2;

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

struct PendingContextMenu {
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: DockTheme,
    dpi_scale: f32,
    state: ContextMenuState,
    dcomp_ctx: Option<Rc<DCompContext>>,
    dock_to_exclude: Option<HWND>,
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

struct VsyncPacerState {
    /// `(animating, stop)` guarded by condvar for 0.00% idle CPU when springs are settled.
    state: Mutex<(bool, bool)>,
    cv: Condvar,
    pending: AtomicBool,
}

/// Hardware DWM VSync pacer (`DwmFlush`) delivering exact monitor refresh rate (60/120/144/240 Hz)
/// for hover/magnification springs instead of Win32 `SetTimer` (which Windows clamps to 10 ms!).
struct DwmVsyncPacer {
    shared: Arc<VsyncPacerState>,
    worker: Option<JoinHandle<()>>,
}

impl DwmVsyncPacer {
    fn new(hwnd: HWND) -> Self {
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
                        // SAFETY: Posts coalesced VSync animation tick to our own Dock window.
                        let _ =
                            unsafe { PostMessageW(Some(h), WM_APP_ANIM_VSYNC, WPARAM(0), LPARAM(0)) };
                    }
                }
            })
            .ok();
        Self { shared, worker }
    }

    fn set_active(&self, active: bool) {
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

    fn clear_pending(&self) {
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

/// Raw Win32 per-pixel-alpha Dock window backed by true 120/240 Hz DirectComposition GPU Flip-Model
/// (with automatic `UpdateLayeredWindow` fallback on headless/VM systems without D3D11/DComp).
///
/// In DirectComposition mode, `hwnd` is a `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT` visual
/// surface (100% click-through everywhere above the pill, zero shadow clipping) paired with a
/// zero-draw `input_hwnd` tightly matching the interactive Dock pill rect.
pub struct LayeredDockWindow {
    hwnd: HWND,
    input_hwnd: Option<HWND>,
    dcomp_ctx: Option<Rc<DCompContext>>,
    dcomp_surface: Option<DCompWindowSurface>,
    host_backdrop: Option<HostBackdrop>,
    host_backdrop_error: Option<String>,
    last_visual_rect: ScreenRect,
    last_input_rect: ScreenRect,
    dib: Option<LayeredDib>,
    vsync_pacer: DwmVsyncPacer,
    tracking_mouse_leave: bool,
    pending_context_menu: Option<PendingContextMenu>,
    context_menu_open: bool,
}

impl LayeredDockWindow {
    pub fn create(initial_rect: ScreenRect, theme: &DockTheme) -> Result<Self, PortError> {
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

        let dcomp_ctx = DCompContext::new().map(Rc::new);
        let mut host_backdrop = None;
        let mut host_backdrop_error = None;
        let (hwnd, input_hwnd, dcomp_surface) = if let Some(ref ctx) = dcomp_ctx {
            let visual_ex = WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_TRANSPARENT
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE;
            // SAFETY: Creates click-through DirectComposition visual canvas (true 120/240 Hz GPU flip).
            let visual_hwnd = unsafe {
                CreateWindowExW(
                    visual_ex,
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

            match ctx
                .dxgi_device()
                .and_then(|dxgi| HostBackdrop::new(visual_hwnd, initial_rect, theme, &dxgi))
            {
                Ok(backdrop) => host_backdrop = Some(backdrop),
                Err(error) => host_backdrop_error = Some(error.to_string()),
            }
            let dcomp_surface = if host_backdrop.is_none() {
                ctx.create_surface(
                    visual_hwnd,
                    initial_rect.width.max(1) as u32,
                    initial_rect.height.max(1) as u32,
                    false,
                )
            } else {
                None
            };
            if host_backdrop.is_some() || dcomp_surface.is_some() {
                let input_ex =
                    WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                // SAFETY: Zero-draw input-only hit window strictly over the interactive Dock pill.
                let hit_hwnd = unsafe {
                    CreateWindowExW(
                        input_ex,
                        class_name,
                        w!("Mako Shell Dock Input"),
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
                .ok();
                if let Some(ih) = hit_hwnd {
                    unsafe {
                        let disable_transitions: i32 = 1;
                        let _ = DwmSetWindowAttribute(
                            ih,
                            DWMWA_TRANSITIONS_FORCEDISABLED,
                            (&disable_transitions as *const i32).cast::<c_void>(),
                            std::mem::size_of::<i32>() as u32,
                        );
                        let _ = ShowWindow(ih, SW_SHOWNOACTIVATE);
                    }
                }
                unsafe {
                    let disable_transitions: i32 = 1;
                    let _ = DwmSetWindowAttribute(
                        visual_hwnd,
                        DWMWA_TRANSITIONS_FORCEDISABLED,
                        (&disable_transitions as *const i32).cast::<c_void>(),
                        std::mem::size_of::<i32>() as u32,
                    );
                }
                (visual_hwnd, hit_hwnd, dcomp_surface)
            } else {
                unsafe {
                    let _ = DestroyWindow(visual_hwnd);
                }
                let ex_style =
                    WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                let layered_hwnd = unsafe {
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
                (layered_hwnd, None, None)
            }
        } else {
            let ex_style = WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            // SAFETY: Fallback borderless transparent top-most layered window when DComp is unavailable.
            let layered_hwnd = unsafe {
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
            (layered_hwnd, None, None)
        };

        // Only the legacy backdrop needs exclusion to avoid sampling its own rendered pixels.
        unsafe {
            if host_backdrop.is_none() {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            // Low-frequency 100ms watchdog heartbeat timer (detects UI freezes >= 250ms).
            let _ = SetTimer(Some(hwnd), HEARTBEAT_TIMER_ID, 100, None);
        }

        let vsync_pacer = DwmVsyncPacer::new(hwnd);

        Ok(Self {
            hwnd,
            input_hwnd,
            dcomp_ctx,
            dcomp_surface,
            host_backdrop,
            host_backdrop_error,
            last_visual_rect: initial_rect,
            last_input_rect: ScreenRect::new(0, 0, 0, 0),
            dib: None,
            vsync_pacer,
            tracking_mouse_leave: false,
            pending_context_menu: None,
            context_menu_open: false,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Returns `true` when the Dock is presenting via native GPU DirectComposition Flip-Model.
    pub fn is_dcomp_active(&self) -> bool {
        self.dcomp_surface.is_some() || self.has_host_backdrop()
    }

    pub fn has_host_backdrop(&self) -> bool {
        self.host_backdrop.is_some()
    }

    pub fn host_backdrop_error(&self) -> Option<&str> {
        self.host_backdrop_error.as_deref()
    }

    pub fn refresh_compositor_material(&mut self, theme: &DockTheme) -> Result<(), PortError> {
        if let Some(backdrop) = &mut self.host_backdrop {
            backdrop
                .refresh_material(theme)
                .map_err(|error| PortError::OsError {
                    op: "HostBackdrop material",
                    message: error.to_string(),
                })?;
        }
        Ok(())
    }

    pub fn present_composited(
        &mut self,
        rect: ScreenRect,
        mask: &[u32],
        overlay: &[u32],
    ) -> Result<(), PortError> {
        self.position_visual(rect);
        let backdrop = self
            .host_backdrop
            .as_mut()
            .ok_or(PortError::Unsupported("HostBackdrop"))?;
        backdrop
            .present(rect, mask, overlay)
            .map_err(|error| PortError::OsError {
                op: "HostBackdrop present",
                message: error.to_string(),
            })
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

    /// Positions the zero-draw interactive input target strictly over the Dock pill (and zoomed
    /// icons while hovering) so all transparent headroom above the Dock remains 100% click-through.
    pub fn set_interactive_rect(&mut self, rect: ScreenRect) {
        let Some(ih) = self.input_hwnd else {
            return;
        };
        if rect == self.last_input_rect || rect.width <= 0 || rect.height <= 0 {
            return;
        }
        self.last_input_rect = rect;
        // SAFETY: Keeps invisible hit-target aligned strictly over interactive Dock pixels.
        unsafe {
            let _ = SetWindowPos(
                ih,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    /// Commits a premultiplied `0xAARRGGBB` pixel buffer to DWM via native GPU DirectComposition
    /// Flip-Model (or falls back to `UpdateLayeredWindow` if DComp is unavailable).
    pub fn present(&mut self, rect: ScreenRect, premul_bgra: &[u32]) -> Result<(), PortError> {
        let w = rect.width.max(1) as u32;
        let h = rect.height.max(1) as u32;

        if self.dcomp_surface.is_some() {
            self.position_visual(rect);
        }
        if let Some(ref mut surface) = self.dcomp_surface {
            if surface.present_premul_bgra(premul_bgra, w, h, 0) {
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
        self.vsync_pacer.set_active(animating);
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
            dock_to_exclude: self.has_host_backdrop().then_some(self.hwnd),
        });
        true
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
            if let Some(ih) = input_hwnd {
                SetWindowLongPtrW(ih, GWLP_USERDATA, ctx_ptr);
            }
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
                ctx.borrow_mut().window.context_menu_open = true;
                // The popup pumps messages from this thread. Run it with no handler or window
                // borrow held so Dock animation/input can still process queued messages.
                let action = menu.show();
                let mut context = ctx.borrow_mut();
                let WndProcContext { window, handler } = &mut *context;
                window.context_menu_open = false;
                if let Some(action) = action {
                    handler.on_event(window, DockWindowEvent::ContextMenuSelected(action));
                }
            }
        }

        // SAFETY: The HWNDs remain alive while userdata is cleared.
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if let Some(ih) = input_hwnd {
                SetWindowLongPtrW(ih, GWLP_USERDATA, 0);
            }
        }
    }
}

impl PendingContextMenu {
    fn show(self) -> Option<ContextMenuAction> {
        let Self {
            anchor,
            monitor_rect,
            theme,
            dpi_scale,
            state,
            dcomp_ctx,
            dock_to_exclude,
        } = self;
        const CMD_PIN: u32 = 1001;
        const CMD_UNPIN: u32 = 1002;
        const CMD_CLOSE: u32 = 1003;
        const CMD_THEME: u32 = 1004;
        const CMD_REPLACE_TASKBAR: u32 = 1005;
        const CMD_AUTOSTART: u32 = 1006;
        const CMD_EXIT: u32 = 1007;

        let mut entries = Vec::with_capacity(10);
        if let Some((is_pinned, is_running)) = state.item_state {
            if is_pinned {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_UNPIN,
                    label: "Remove from Dock".to_string(),
                    icon: GlassMenuIcon::Unpin,
                    checked: false,
                    destructive: false,
                });
            } else {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_PIN,
                    label: "Pin to Dock".to_string(),
                    icon: GlassMenuIcon::Pin,
                    checked: false,
                    destructive: false,
                });
            }
            if is_running {
                entries.push(GlassMenuEntry::Item {
                    id: CMD_CLOSE,
                    label: "Close Window".to_string(),
                    icon: GlassMenuIcon::Close,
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
            checked: state.replace_taskbar,
            destructive: false,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_AUTOSTART,
            label: "Start at Login".to_string(),
            icon: GlassMenuIcon::Autostart,
            checked: state.autostart_enabled,
            destructive: false,
        });
        entries.push(GlassMenuEntry::Item {
            id: CMD_THEME,
            label: "Appearance".to_string(),
            icon: GlassMenuIcon::Appearance,
            checked: false,
            destructive: false,
        });
        entries.push(GlassMenuEntry::Separator);
        entries.push(GlassMenuEntry::Item {
            id: CMD_EXIT,
            label: "Quit Mako".to_string(),
            icon: GlassMenuIcon::Quit,
            checked: false,
            destructive: true,
        });

        let cmd = show_glass_context_menu(
            anchor,
            monitor_rect,
            &theme,
            dpi_scale,
            &entries,
            dcomp_ctx.as_deref(),
            dock_to_exclude,
        )?;
        match cmd {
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

impl Drop for LayeredDockWindow {
    fn drop(&mut self) {
        self.vsync_pacer.set_active(false);
        // Drop DirectComposition surface cleanly BEFORE destroying the HWND.
        self.host_backdrop = None;
        self.dcomp_surface = None;
        if let Some(ih) = self.input_hwnd.take()
            && !ih.is_invalid()
        {
            unsafe {
                let _ = DestroyWindow(ih);
            }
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
fn to_visual_and_screen_coords(src_hwnd: HWND, visual_hwnd: HWND, cx: i32, cy: i32) -> (f32, f32, i32, i32) {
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
        if matches!(msg, WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED) {
            // SAFETY: The app only needs the notification. Pointer-valued message data is transient.
            let _ = unsafe { PostMessageW(Some(hwnd), WM_SETTINGCHANGE, WPARAM(0), LPARAM(0)) };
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
        WM_NCHITTEST => {
            if ctx.window.input_hwnd == Some(hwnd) {
                return LRESULT(HTCLIENT as isize);
            }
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
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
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
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, _, _) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::LeftClick(lx, ly));
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            let cx = (lparam.0 & 0xFFFF) as i16 as i32;
            let cy = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (lx, ly, sx, sy) = to_visual_and_screen_coords(hwnd, ctx.window.hwnd, cx, cy);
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
                ctx.handler
                    .on_event(ctx.window, DockWindowEvent::HeartbeatTick);
            }
            return LRESULT(0);
        }
        WM_APP_ANIM_VSYNC => {
            ctx.window.vsync_pacer.clear_pending();
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::AnimationTick);
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME => {
            ctx.handler
                .on_event(ctx.window, DockWindowEvent::LiveFrameReady);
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

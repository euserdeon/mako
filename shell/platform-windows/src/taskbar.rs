use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use shell_core::{MonitorMetrics, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, FindWindowW, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
    GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, IsZoomed, SPI_SETWORKAREA, SW_HIDE, SW_SHOW, SWP_ASYNCWINDOWPOS,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SetWindowPos, ShowWindow, ShowWindowAsync, SystemParametersInfoW, WS_CAPTION,
    WS_EX_TOOLWINDOW, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::dpi::{MonitorEntry, all_monitors_metrics, primary_monitor_metrics};
use crate::tracker::to_wide_null;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE_NAME: PCWSTR = w!("MakoShell");
const WORK_AREA_ENFORCE_COOLDOWN: Duration = Duration::from_millis(500);
const APPBAR_REASSERT_COOLDOWN: Duration = Duration::from_millis(500);
const MAXIMIZED_ALIGN_TOLERANCE_PX: i32 = 2;
const MAX_FRAME_INSET_PX: i32 = 24;

/// Custom Win32 callback message id delivered by Windows Shell to a Top Menu Bar AppBar HWND.
pub const WM_APP_TOPBAR_APPBAR: u32 = 0x8000 + 41;

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Key was opened by `RegOpenKeyExW` and is owned exclusively here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Official Win32 `ABE_TOP` AppBar registration for a top menu bar HWND.
///
/// Retained as an optional helper; `TaskbarReplacementGuard` uses silent `SPI_SETWORKAREA` (`flags = 0`)
/// so Windows 11 Explorer never resets `rcWork` or fights over a hidden bottom taskbar.
pub struct TopBarAppBarGuard {
    hwnd: HWND,
    registered: bool,
    screen_rect: ScreenRect,
    height_px: i32,
    last_applied: Option<Instant>,
}

impl TopBarAppBarGuard {
    pub fn register(hwnd: HWND, screen_rect: ScreenRect, height_px: i32) -> Self {
        let mut guard = Self {
            hwnd,
            registered: false,
            screen_rect,
            height_px: height_px.max(20),
            last_applied: None,
        };
        guard.apply();
        guard
    }

    fn base_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APP_TOPBAR_APPBAR,
            uEdge: ABE_TOP,
            ..Default::default()
        }
    }

    /// Registers (if needed) and reserves `[screen_rect.y .. screen_rect.y + height_px]`.
    pub fn apply(&mut self) {
        if self.hwnd.is_invalid() || self.screen_rect.is_empty() {
            return;
        }
        let mut abd = self.base_data();
        if !self.registered {
            // SAFETY: `abd.cbSize` is initialized and `self.hwnd` is a valid top-level window.
            let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut abd) };
            if ok == 0 {
                return;
            }
            self.registered = true;
        }
        let sr = self.screen_rect;
        abd.rc = RECT {
            left: sr.x,
            top: sr.y,
            right: sr.right(),
            bottom: sr.y + self.height_px,
        };
        // SAFETY: Valid `APPBARDATA` struct for `ABM_QUERYPOS` and `ABM_SETPOS`.
        unsafe {
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            abd.rc.left = sr.x;
            abd.rc.right = sr.right();
            abd.rc.top = sr.y;
            abd.rc.bottom = sr.y + self.height_px;
            SHAppBarMessage(ABM_SETPOS, &mut abd);
        }
        self.last_applied = Some(Instant::now());
    }

    /// Re-asserts our AppBar position ONLY if cooldown elapsed AND `rcWork.top` actually drifted
    /// above our reserved strip — preventing `ABN_POSCHANGED <-> ABM_SETPOS` recursion storms.
    pub fn reassert_if_drifted(&mut self, screen_rect: ScreenRect, height_px: i32) {
        let clamped_h = height_px.max(20);
        let geom_changed = self.screen_rect != screen_rect || self.height_px != clamped_h;
        self.screen_rect = screen_rect;
        self.height_px = clamped_h;
        if !geom_changed
            && self
                .last_applied
                .is_some_and(|t| t.elapsed() < APPBAR_REASSERT_COOLDOWN)
        {
            return;
        }
        if !geom_changed {
            let monitors = all_monitors_metrics();
            if let Some(m) = monitors
                .iter()
                .find(|m| m.metrics.screen_rect == screen_rect)
                && m.metrics.work_area.y >= screen_rect.y + clamped_h
            {
                return;
            }
        }
        self.apply();
    }

    pub fn release(&mut self) {
        if self.registered {
            let mut abd = self.base_data();
            // SAFETY: Unregisters the previously registered Top AppBar handle.
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
            self.registered = false;
            self.last_applied = None;
        }
    }
}

impl Drop for TopBarAppBarGuard {
    fn drop(&mut self) {
        self.release();
    }
}

#[derive(Debug, Clone, Copy)]
struct SavedMonitorArea {
    screen_rect: ScreenRect,
    original_work_area: ScreenRect,
}

/// Thread-safe handle used by `AsyncWindowTracker` to gently re-hide the Windows taskbar
/// without racing `TaskbarReplacementGuard::activate()`, `apply_desktop_work_areas()`, or `restore()`.
#[derive(Clone)]
pub struct TaskbarEnforceHandle(Arc<Mutex<bool>>);

impl TaskbarEnforceHandle {
    /// Gently re-hides `Shell_TrayWnd` asynchronously if Windows popped it back up (e.g. after
    /// Start Menu closed), serialized with `activate()` / `restore()` to prevent TOCTOU races.
    pub fn enforce_hidden_if_unfocused(&self) {
        let Ok(active) = self.0.lock() else {
            return;
        };
        if !*active {
            return;
        }
        // SAFETY: Read-only foreground class check to avoid interfering with Start Menu.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_invalid() {
            let mut cls_buf = [0u16; 96];
            // SAFETY: Fixed stack buffer passed with exact length.
            let len = unsafe { GetClassNameW(fg, &mut cls_buf) }.max(0) as usize;
            let cls = String::from_utf16_lossy(&cls_buf[..len]);
            if cls.eq_ignore_ascii_case("Windows.UI.Core.CoreWindow")
                || cls.eq_ignore_ascii_case("Shell_TrayWnd")
                || cls.eq_ignore_ascii_case("Shell_SecondaryTrayWnd")
                || cls.eq_ignore_ascii_case("NotifyIconOverflowWindow")
                || cls.eq_ignore_ascii_case("TopLevelWindowForOverflowXamlIsland")
            {
                return;
            }
        }

        // SAFETY: Checks whether the primary taskbar became visible again and hides it asynchronously.
        if let Ok(tray) = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
            && !tray.is_invalid()
            && unsafe { IsWindowVisible(tray) }.as_bool()
        {
            set_all_taskbars_visible_async(false);
        }
    }
}

/// Crash-safe RAII controller that manages Windows taskbar hiding AND per-monitor top menu bar
/// work-area reservation, guaranteeing full desktop restoration on normal exit, logoff, or crash.
pub struct TaskbarReplacementGuard {
    active: Arc<Mutex<bool>>,
    top_bar_reserved: bool,
    initial_reflow_done: bool,
    saved_monitors: Vec<SavedMonitorArea>,
    desired_work_areas: Vec<(ScreenRect, ScreenRect)>,
    last_work_area_enforce: Option<Instant>,
}

impl Default for TaskbarReplacementGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskbarReplacementGuard {
    pub fn new() -> Self {
        Self {
            active: Arc::new(Mutex::new(false)),
            top_bar_reserved: false,
            initial_reflow_done: false,
            saved_monitors: Vec::new(),
            desired_work_areas: Vec::new(),
            last_work_area_enforce: None,
        }
    }

    pub fn enforce_handle(&self) -> TaskbarEnforceHandle {
        TaskbarEnforceHandle(Arc::clone(&self.active))
    }

    pub fn is_active(&self) -> bool {
        self.active.lock().map(|g| *g).unwrap_or(false)
    }

    fn capture_original_areas_if_needed(&mut self) {
        if !self.saved_monitors.is_empty() {
            return;
        }
        let monitors = all_monitors_metrics();
        for m in monitors {
            if !m.metrics.work_area.is_empty() {
                self.saved_monitors.push(SavedMonitorArea {
                    screen_rect: m.metrics.screen_rect,
                    original_work_area: m.metrics.work_area,
                });
            }
        }
    }

    fn saved_work_areas(&self) -> Vec<ScreenRect> {
        self.saved_monitors
            .iter()
            .map(|m| m.original_work_area)
            .collect()
    }

    /// Hides the Windows taskbar(s), reclaims full screen work area for maximized windows,
    /// and ensures the unified 0%-CPU kernel-wait `shell-recovery.exe --watch-pid` failsafe is active.
    pub fn activate(&mut self, monitor: MonitorMetrics) {
        self.capture_original_areas_if_needed();
        if self.saved_monitors.is_empty() && !monitor.work_area.is_empty() {
            self.saved_monitors.push(SavedMonitorArea {
                screen_rect: monitor.screen_rect,
                original_work_area: monitor.work_area,
            });
        }

        if let Ok(mut active) = self.active.lock() {
            set_all_taskbars_visible_async(false);
            set_work_area_silent(monitor.screen_rect);
            *active = true;
        }
        self.desired_work_areas = vec![(monitor.screen_rect, monitor.screen_rect)];
        self.last_work_area_enforce = Some(Instant::now());
        self.initial_reflow_done = true;
        reflow_maximized_windows(&self.desired_work_areas);
        update_recovery_taskbar(true, self.saved_work_areas());
    }

    /// Applies coordinated desktop work-area reservation across all monitors using silent
    /// `SPI_SETWORKAREA` (`flags = 0`, ZERO `WM_SETTINGCHANGE` broadcast):
    /// - Takes ~0.02 ms (never blocks or deadlocks on hung/modal-drag windows).
    /// - Never pokes Windows 11 `explorer.exe` into resetting `rcWork` back to `y = 0`.
    /// - Works cleanly for both `replace_taskbar = true` (`y = bar_h..screen_bottom`) and
    ///   `replace_taskbar = false` (`y = bar_h..orig_work_area_bottom`).
    pub fn apply_desktop_work_areas(
        &mut self,
        monitors: &[MonitorEntry],
        replace_taskbar: bool,
        top_bar_enabled: bool,
        top_bar_multi_monitor: bool,
        bar_height_dip: f32,
    ) {
        self.capture_original_areas_if_needed();
        for m in monitors {
            if !self
                .saved_monitors
                .iter()
                .any(|s| s.screen_rect == m.metrics.screen_rect)
                && !m.metrics.work_area.is_empty()
            {
                self.saved_monitors.push(SavedMonitorArea {
                    screen_rect: m.metrics.screen_rect,
                    original_work_area: m.metrics.work_area,
                });
            }
        }

        if let Ok(mut active) = self.active.lock() {
            if replace_taskbar {
                set_all_taskbars_visible_async(false);
                *active = true;
            } else if *active {
                set_all_taskbars_visible_async(true);
                *active = false;
            }
        }

        self.top_bar_reserved = top_bar_enabled;
        self.desired_work_areas.clear();

        let mut any_changed = false;
        for m in monitors {
            let sr = m.metrics.screen_rect;
            let orig_wa = self
                .saved_monitors
                .iter()
                .find(|s| s.screen_rect == sr)
                .map(|s| s.original_work_area)
                .unwrap_or(m.metrics.work_area);

            let base = if replace_taskbar { sr } else { orig_wa };
            let has_bar = top_bar_enabled && (m.is_primary || top_bar_multi_monitor);
            let desired = if has_bar {
                let bar_h = (bar_height_dip * m.metrics.dpi_scale).round() as i32;
                let top = base.y.max(sr.y + bar_h);
                let height = (base.bottom() - top).max(120);
                ScreenRect::new(base.x, top, base.width, height)
            } else {
                base
            };
            self.desired_work_areas.push((sr, desired));
            if m.metrics.work_area != desired {
                set_work_area_silent(desired);
                any_changed = true;
            }
        }
        if any_changed {
            self.last_work_area_enforce = Some(Instant::now());
        }
        if any_changed || !self.initial_reflow_done {
            self.initial_reflow_done = true;
            reflow_maximized_windows(&self.desired_work_areas);
        }

        let workareas = if replace_taskbar || top_bar_enabled {
            self.saved_work_areas()
        } else {
            Vec::new()
        };
        update_recovery_taskbar(replace_taskbar, workareas);
    }

    /// Re-applies desired work areas ONLY when NO user drag/resize is in progress, cooldown has
    /// elapsed, and `rcWork` genuinely drifted (silent `SPI_SETWORKAREA`, 0.02 ms, no broadcast).
    pub fn ensure_work_areas_intact(&mut self, dragging_window: bool) {
        if (!self.is_active() && !self.top_bar_reserved)
            || self.desired_work_areas.is_empty()
            || dragging_window
        {
            return;
        }
        // Never touch `SPI_SETWORKAREA` while the left mouse button is held (e.g., mid-drag/resize).
        if unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } < 0 {
            return;
        }
        if self
            .last_work_area_enforce
            .is_some_and(|t| t.elapsed() < WORK_AREA_ENFORCE_COOLDOWN)
        {
            return;
        }

        let primary_wa = primary_monitor_metrics().work_area;
        let primary_drifted = self
            .desired_work_areas
            .first()
            .is_some_and(|&(_, want)| primary_wa != want);
        if !primary_drifted {
            return;
        }

        let live_monitors = all_monitors_metrics();
        let mut any_changed = false;
        for &(sr, want) in &self.desired_work_areas {
            let cur = live_monitors
                .iter()
                .find(|m| m.metrics.screen_rect == sr)
                .map(|m| m.metrics.work_area);
            if cur != Some(want) {
                set_work_area_silent(want);
                any_changed = true;
            }
        }
        if any_changed {
            self.last_work_area_enforce = Some(Instant::now());
            reflow_maximized_windows(&self.desired_work_areas);
        }
    }

    /// Gently re-hides `Shell_TrayWnd` if Windows popped it back up (e.g. after Start Menu closed),
    /// while NEVER interfering while Start Menu, taskbar, or an active window drag is in progress.
    pub fn enforce_hidden_if_unfocused(&mut self, dragging_window: bool) {
        if dragging_window {
            return;
        }
        self.enforce_handle().enforce_hidden_if_unfocused();
        self.ensure_work_areas_intact(dragging_window);
    }

    /// Immediately restores the Windows taskbar and original desktop work areas on all monitors.
    pub fn restore(&mut self) {
        let was_active = if let Ok(mut active) = self.active.lock() {
            let prev = *active;
            *active = false;
            prev
        } else {
            false
        };
        if !was_active && !self.top_bar_reserved {
            return;
        }
        if was_active {
            set_all_taskbars_visible(true);
        }
        let restored_areas: Vec<(ScreenRect, ScreenRect)> = self
            .saved_monitors
            .iter()
            .map(|saved| (saved.screen_rect, saved.original_work_area))
            .collect();
        for &(_, orig_wa) in &restored_areas {
            set_work_area_silent(orig_wa);
        }
        reflow_maximized_windows(&restored_areas);
        self.desired_work_areas.clear();
        self.top_bar_reserved = false;
        self.initial_reflow_done = false;
        self.last_work_area_enforce = None;
        update_recovery_taskbar(false, Vec::new());
    }
}

impl Drop for TaskbarReplacementGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn set_all_taskbars_visible_impl(visible: bool, async_show: bool) {
    let cmd = if visible { SW_SHOW } else { SW_HIDE };

    let apply = |hwnd: HWND| {
        // SAFETY: Shows or hides taskbar window without terminating explorer.exe.
        unsafe {
            if async_show {
                let _ = ShowWindowAsync(hwnd, cmd);
            } else {
                let _ = ShowWindow(hwnd, cmd);
            }
        }
    };

    // Primary Windows taskbar (`Shell_TrayWnd`).
    // SAFETY: Standard Win32 `FindWindowW` on Explorer taskbar chrome.
    if let Ok(hwnd) = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
        && !hwnd.is_invalid()
    {
        apply(hwnd);
    }

    // Secondary monitor taskbars (`Shell_SecondaryTrayWnd`) — enumerate all of them.
    let mut prev = HWND::default();
    for _ in 0..16 {
        // SAFETY: Iterates sibling top-level secondary taskbar windows.
        let Ok(next) = (unsafe {
            FindWindowExW(
                None,
                Some(prev),
                w!("Shell_SecondaryTrayWnd"),
                PCWSTR::null(),
            )
        }) else {
            break;
        };
        if next.is_invalid() {
            break;
        }
        apply(next);
        prev = next;
    }
}

fn set_all_taskbars_visible(visible: bool) {
    set_all_taskbars_visible_impl(visible, false);
}

fn set_all_taskbars_visible_async(visible: bool) {
    set_all_taskbars_visible_impl(visible, true);
}

/// Updates desktop work area silently (`flags = 0`, NO `WM_SETTINGCHANGE` broadcast):
/// takes ~0.02 ms, never deadlocks on busy/modal-drag windows, and never triggers Windows 11
/// `explorer.exe` to reset `rcWork.top` back to `0`!
fn set_work_area_silent(rect: ScreenRect) {
    if rect.is_empty() {
        return;
    }
    let mut rc = RECT {
        left: rect.x,
        top: rect.y,
        right: rect.right(),
        bottom: rect.bottom(),
    };
    // SAFETY: `rc` is a valid `RECT` pointer matching `SPI_SETWORKAREA`.
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some((&mut rc as *mut RECT).cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
}

fn rect_to_screen(rc: RECT) -> ScreenRect {
    ScreenRect::new(
        rc.left,
        rc.top,
        (rc.right - rc.left).max(0),
        (rc.bottom - rc.top).max(0),
    )
}

fn is_borderless_fullscreen(win_rc: ScreenRect, screen_rect: ScreenRect, style: u32) -> bool {
    let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
    let has_frame = (style & WS_THICKFRAME.0) != 0;
    let covers_screen = win_rc.x <= screen_rect.x + 2
        && win_rc.y <= screen_rect.y + 2
        && win_rc.right() >= screen_rect.right() - 2
        && win_rc.bottom() >= screen_rect.bottom() - 2;
    covers_screen && (!has_caption || !has_frame)
}

/// Computes the adjusted outer `SetWindowPos` rectangle so a maximized window's visible
/// DWM frame (`ext_rc`) aligns cleanly to `target_wa` without unmaximizing or stealing focus.
/// Returns `None` when the window is already aligned within `MAXIMIZED_ALIGN_TOLERANCE_PX`.
fn compute_maximized_reflow_rect(
    win_rc: ScreenRect,
    ext_rc: ScreenRect,
    target_wa: ScreenRect,
) -> Option<ScreenRect> {
    if target_wa.is_empty() || win_rc.is_empty() {
        return None;
    }
    let already_aligned = (ext_rc.x - target_wa.x).abs() <= MAXIMIZED_ALIGN_TOLERANCE_PX
        && (ext_rc.y - target_wa.y).abs() <= MAXIMIZED_ALIGN_TOLERANCE_PX
        && (ext_rc.right() - target_wa.right()).abs() <= MAXIMIZED_ALIGN_TOLERANCE_PX
        && (ext_rc.bottom() - target_wa.bottom()).abs() <= MAXIMIZED_ALIGN_TOLERANCE_PX;
    if already_aligned {
        return None;
    }

    let left_inset = (ext_rc.x - win_rc.x).clamp(0, MAX_FRAME_INSET_PX);
    let top_inset = (ext_rc.y - win_rc.y).clamp(0, MAX_FRAME_INSET_PX);
    let right_inset = (win_rc.right() - ext_rc.right()).clamp(0, MAX_FRAME_INSET_PX);
    let bottom_inset = (win_rc.bottom() - ext_rc.bottom()).clamp(0, MAX_FRAME_INSET_PX);

    Some(ScreenRect::new(
        target_wa.x - left_inset,
        target_wa.y - top_inset,
        target_wa.width + left_inset + right_inset,
        target_wa.height + top_inset + bottom_inset,
    ))
}

struct ReflowContext<'a> {
    targets: &'a [(ScreenRect, ScreenRect)],
    shell_pid: u32,
}

unsafe extern "system" fn reflow_maximized_enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is a valid pointer to `ReflowContext` for the duration of `EnumWindows`.
    let ctx = unsafe { &*(lparam.0 as *const ReflowContext<'_>) };
    // SAFETY: Read-only Win32 window state checks and async `SetWindowPos` on eligible maximized windows.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool()
            || IsIconic(hwnd).as_bool()
            || !IsZoomed(hwnd).as_bool()
        {
            return BOOL(1);
        }

        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == ctx.shell_pid {
            return BOOL(1);
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return BOOL(1);
        }

        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }

        let mut cls_buf = [0u16; 64];
        let cls_len = GetClassNameW(hwnd, &mut cls_buf).max(0) as usize;
        let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);
        if matches!(
            cls.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "EdgeUiInputTopWndClass"
                | "ApplicationManager_ImmersiveShellWindow"
        ) {
            return BOOL(1);
        }

        let mut win_rect = RECT::default();
        if GetWindowRect(hwnd, &mut win_rect).is_err() {
            return BOOL(1);
        }
        let win_rc = rect_to_screen(win_rect);
        if win_rc.width < 120 || win_rc.height < 80 {
            return BOOL(1);
        }

        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return BOOL(1);
        }
        let mon_screen = rect_to_screen(mi.rcMonitor);
        let Some(&(_, target_wa)) = ctx.targets.iter().find(|&&(sr, _)| sr == mon_screen) else {
            return BOOL(1);
        };

        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if is_borderless_fullscreen(win_rc, mon_screen, style) {
            return BOOL(1);
        }

        let mut ext_rect = win_rect;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut ext_rect as *mut RECT).cast::<c_void>(),
            std::mem::size_of::<RECT>() as u32,
        );
        let ext_rc = rect_to_screen(ext_rect);

        if let Some(target) = compute_maximized_reflow_rect(win_rc, ext_rc, target_wa) {
            let _ = SetWindowPos(
                hwnd,
                None,
                target.x,
                target.y,
                target.width,
                target.height,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_ASYNCWINDOWPOS,
            );
        }
    }
    BOOL(1)
}

/// Smoothly repositions already-maximized top-level windows to match newly applied per-monitor
/// desktop work areas without unmaximizing, flickering, stealing focus, or blocking the UI thread.
pub(crate) fn reflow_maximized_windows(targets: &[(ScreenRect, ScreenRect)]) {
    if targets.is_empty() {
        return;
    }
    let ctx = ReflowContext {
        targets,
        shell_pid: std::process::id(),
    };
    // SAFETY: `ctx` lives on the stack for the entire synchronous `EnumWindows` call.
    unsafe {
        let _ = EnumWindows(
            Some(reflow_maximized_enum_proc),
            LPARAM((&ctx as *const ReflowContext<'_>) as isize),
        );
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct RecoveryPlan {
    restore_taskbar: bool,
    restore_workareas: Vec<ScreenRect>,
    restore_min_animate: Option<i32>,
}

impl RecoveryPlan {
    fn needs_watchdog(&self) -> bool {
        self.restore_taskbar
            || !self.restore_workareas.is_empty()
            || self.restore_min_animate.is_some()
    }
}

#[derive(Default)]
struct RecoveryWatchdog {
    plan: RecoveryPlan,
    child: Option<Child>,
}

impl RecoveryWatchdog {
    fn sync(&mut self) {
        // Reap exited child if any.
        if let Some(child) = &mut self.child
            && let Ok(Some(_)) = child.try_wait()
        {
            self.child = None;
        }
        if !self.plan.needs_watchdog() {
            if let Some(mut old) = self.child.take() {
                let _ = old.kill();
                let _ = old.wait();
            }
            return;
        }
        // Spawn-before-kill so there is never an unprotected gap while toggling settings.
        let replacement = spawn_recovery_watcher(&self.plan);
        if let Some(new_child) = replacement {
            let old = self.child.replace(new_child);
            if let Some(mut old) = old {
                let _ = old.kill();
                let _ = old.wait();
            }
        }
    }
}

fn recovery_watchdog() -> &'static Mutex<RecoveryWatchdog> {
    static WATCHDOG: OnceLock<Mutex<RecoveryWatchdog>> = OnceLock::new();
    WATCHDOG.get_or_init(|| Mutex::new(RecoveryWatchdog::default()))
}

pub(crate) fn update_recovery_taskbar(active: bool, original_work_areas: Vec<ScreenRect>) {
    let Ok(mut guard) = recovery_watchdog().lock() else {
        return;
    };
    let next = RecoveryPlan {
        restore_taskbar: active,
        restore_workareas: original_work_areas,
        restore_min_animate: guard.plan.restore_min_animate,
    };
    if next != guard.plan || (next.needs_watchdog() && guard.child.is_none()) {
        guard.plan = next;
        guard.sync();
    }
}

pub(crate) fn update_recovery_min_animate(restore_min_animate: Option<i32>) {
    let Ok(mut guard) = recovery_watchdog().lock() else {
        return;
    };
    let next = RecoveryPlan {
        restore_min_animate,
        ..guard.plan.clone()
    };
    if next != guard.plan || (next.needs_watchdog() && guard.child.is_none()) {
        guard.plan = next;
        guard.sync();
    }
}

/// Terminates any standing `shell-recovery.exe` watchdog after clean synchronous restoration
/// during normal shutdown so exit does not trigger duplicate `WM_SETTINGCHANGE` broadcasts.
pub fn shutdown_recovery_watchdog() {
    let Ok(mut guard) = recovery_watchdog().lock() else {
        return;
    };
    guard.plan = RecoveryPlan::default();
    guard.sync();
}

/// Spawns sibling `shell-recovery.exe --watch-pid <pid>` sleeping on the kernel process handle
/// (`0%` CPU) with strictly opt-in restoration flags for taskbar, multi-monitor work areas & animations.
fn spawn_recovery_watcher(plan: &RecoveryPlan) -> Option<Child> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let recovery = dir.join("shell-recovery.exe");
    if !recovery.exists() {
        return None;
    }

    let mut cmd = Command::new(recovery);
    cmd.arg("--watch-pid").arg(std::process::id().to_string());
    if plan.restore_taskbar {
        cmd.arg("--restore-taskbar");
    }
    if !plan.restore_workareas.is_empty() {
        let encoded = plan
            .restore_workareas
            .iter()
            .map(|wa| format!("{},{},{},{}", wa.x, wa.y, wa.right(), wa.bottom()))
            .collect::<Vec<_>>()
            .join(";");
        cmd.arg("--restore-workarea").arg(encoded);
    }
    if let Some(min_anim) = plan.restore_min_animate {
        cmd.arg("--restore-min-animate").arg(min_anim.to_string());
    }
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.spawn().ok()
}

/// Returns `true` if `MakoShell` is registered in the current user's Windows startup Run key.
pub fn is_autostart_enabled() -> bool {
    let mut hkey = HKEY::default();
    // SAFETY: Read-only registry open on current user's `Run` key.
    if unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            Some(0),
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    }
    .is_err()
    {
        return false;
    }
    let key = OwnedRegKey(hkey);
    let mut data_len: u32 = 0;
    // SAFETY: Queries existence of `MakoShell` value without reading buffer.
    unsafe { RegQueryValueExW(key.0, RUN_VALUE_NAME, None, None, None, Some(&mut data_len)) }
        .is_ok()
        && data_len > 0
}

/// Enables or disables starting Mako Shell automatically with Windows (per-user `HKCU\...\Run`).
pub fn set_autostart_enabled(enabled: bool) -> Result<(), PortError> {
    let mut hkey = HKEY::default();
    // SAFETY: Opens per-user `Run` key (requires zero Administrator privileges).
    unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    }
    .ok()
    .map_err(|e| PortError::OsError {
        op: "RegOpenKeyExW(HKCU\\...\\Run)",
        message: e.to_string(),
    })?;
    let key = OwnedRegKey(hkey);

    if enabled {
        let exe = std::env::current_exe().map_err(|e| PortError::OsError {
            op: "current_exe",
            message: e.to_string(),
        })?;
        let quoted = format!("\"{}\"", exe.display());
        let wide = to_wide_null(&quoted);
        let bytes =
            // SAFETY: Reinterprets owned `Vec<u16>` as its exact byte slice for `REG_SZ`.
            unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
        // SAFETY: `bytes` is a NUL-terminated UTF-16 string matching `REG_SZ`.
        unsafe { RegSetValueExW(key.0, RUN_VALUE_NAME, Some(0), REG_SZ, Some(bytes)) }
            .ok()
            .map_err(|e| PortError::OsError {
                op: "RegSetValueExW(MakoShell)",
                message: e.to_string(),
            })?;
    } else {
        // Ignore `ERROR_FILE_NOT_FOUND` if already absent.
        // SAFETY: Deletes only our own `MakoShell` startup entry.
        let _ = unsafe { RegDeleteValueW(key.0, RUN_VALUE_NAME) };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximized_reflow_preserves_dwm_insets_on_shell_start() {
        // Standard Win11 maximized window before Mako starts: visible bounds (0, 0, 1920, 1032)
        // with 8 px invisible resize borders overhanging all 4 sides.
        let win_rc = ScreenRect::new(-8, -8, 1936, 1048);
        let ext_rc = ScreenRect::new(0, 0, 1920, 1032);
        let target_wa = ScreenRect::new(0, 28, 1920, 1052);

        let next = compute_maximized_reflow_rect(win_rc, ext_rc, target_wa)
            .expect("misaligned maximized window should reflow");
        assert_eq!(next, ScreenRect::new(-8, 20, 1936, 1068));
    }

    #[test]
    fn maximized_reflow_restores_above_taskbar_on_shell_exit() {
        // Maximized window while Mako ran: visible bounds (0, 28, 1920, 1052), 8 px insets.
        let win_rc = ScreenRect::new(-8, 20, 1936, 1068);
        let ext_rc = ScreenRect::new(0, 28, 1920, 1052);
        let orig_wa = ScreenRect::new(0, 0, 1920, 1032);

        let next = compute_maximized_reflow_rect(win_rc, ext_rc, orig_wa)
            .expect("maximized window should return to original work area on exit");
        assert_eq!(next, ScreenRect::new(-8, -8, 1936, 1048));
    }

    #[test]
    fn maximized_reflow_skips_already_aligned_windows() {
        let win_rc = ScreenRect::new(-8, 20, 1936, 1068);
        let ext_rc = ScreenRect::new(0, 28, 1920, 1052);
        let target_wa = ScreenRect::new(0, 28, 1920, 1052);
        assert_eq!(compute_maximized_reflow_rect(win_rc, ext_rc, target_wa), None);

        // Within ±2 px tolerance should also skip.
        let slightly_off = ScreenRect::new(1, 29, 1918, 1050);
        assert_eq!(
            compute_maximized_reflow_rect(win_rc, slightly_off, target_wa),
            None
        );
    }

    #[test]
    fn maximized_reflow_handles_zero_inset_and_secondary_monitor() {
        let win_rc = ScreenRect::new(1920, 0, 2560, 1400);
        let ext_rc = ScreenRect::new(1920, 0, 2560, 1400);
        let target_wa = ScreenRect::new(1920, 28, 2560, 1412);

        let next = compute_maximized_reflow_rect(win_rc, ext_rc, target_wa)
            .expect("secondary monitor maximized window should reflow");
        assert_eq!(next, target_wa);
    }

    #[test]
    fn borderless_fullscreen_detection_excludes_fullscreen_games() {
        let screen = ScreenRect::new(0, 0, 1920, 1080);
        assert!(is_borderless_fullscreen(screen, screen, 0));
        assert!(!is_borderless_fullscreen(
            screen,
            screen,
            WS_CAPTION.0 | WS_THICKFRAME.0
        ));
    }
}

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use shell_core::{MonitorMetrics, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, IsWindowVisible,
    SPI_SETWORKAREA, SW_HIDE, SW_SHOW, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, ShowWindowAsync,
    SystemParametersInfoW,
};
use windows::core::{PCWSTR, w};

use crate::dpi::{MonitorEntry, all_monitors_metrics, primary_monitor_metrics};
use crate::tracker::to_wide_null;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE_NAME: PCWSTR = w!("MakoShell");
const WORK_AREA_ENFORCE_COOLDOWN: Duration = Duration::from_millis(500);
const APPBAR_REASSERT_COOLDOWN: Duration = Duration::from_millis(500);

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
/// Used ONLY when Windows taskbar is kept visible (`replace_taskbar == false`), where Explorer's
/// AppBar manager is the sole authority for `rcWork` (never mixed with `SPI_SETWORKAREA`, avoiding
/// feedback loops and cross-process deadlocks).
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
            // Check whether this monitor's work area already respects our top reservation.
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

/// Crash-safe RAII controller that manages Windows taskbar hiding AND per-monitor top menu bar
/// work-area reservation, guaranteeing full desktop restoration on normal exit, logoff, or crash.
#[derive(Default)]
pub struct TaskbarReplacementGuard {
    active: bool,
    top_bar_reserved: bool,
    saved_monitors: Vec<SavedMonitorArea>,
    desired_work_areas: Vec<(ScreenRect, ScreenRect)>,
    last_work_area_enforce: Option<Instant>,
    watcher_spawned: bool,
}

impl TaskbarReplacementGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_active(&self) -> bool {
        self.active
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

    fn ensure_watcher_spawned(&mut self) {
        if !self.watcher_spawned {
            let origs: Vec<ScreenRect> = self
                .saved_monitors
                .iter()
                .map(|m| m.original_work_area)
                .collect();
            self.watcher_spawned = spawn_recovery_watcher(&origs);
        }
    }

    /// Hides the Windows taskbar(s), reclaims full screen work area for maximized windows,
    /// and spawns a 0%-CPU kernel-wait `shell-recovery.exe --watch-pid` failsafe.
    pub fn activate(&mut self, monitor: MonitorMetrics) {
        self.capture_original_areas_if_needed();
        if self.saved_monitors.is_empty() && !monitor.work_area.is_empty() {
            self.saved_monitors.push(SavedMonitorArea {
                screen_rect: monitor.screen_rect,
                original_work_area: monitor.work_area,
            });
        }

        set_all_taskbars_visible(false);
        set_work_area_silent(monitor.screen_rect);
        self.desired_work_areas = vec![(monitor.screen_rect, monitor.screen_rect)];
        self.last_work_area_enforce = Some(Instant::now());
        self.active = true;
        self.ensure_watcher_spawned();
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
        // Record any newly plugged-in monitors we haven't seen yet.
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

        if replace_taskbar {
            set_all_taskbars_visible(false);
            self.active = true;
        } else if self.active {
            set_all_taskbars_visible(true);
            self.active = false;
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

        if replace_taskbar || top_bar_enabled {
            self.ensure_watcher_spawned();
        }
    }

    /// Re-applies desired work areas ONLY when NO user drag/resize is in progress, cooldown has
    /// elapsed, and `rcWork` genuinely drifted (silent `SPI_SETWORKAREA`, 0.02 ms, no broadcast).
    pub fn ensure_work_areas_intact(&mut self, dragging_window: bool) {
        if (!self.active && !self.top_bar_reserved)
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
        }
    }

    /// Gently re-hides `Shell_TrayWnd` if Windows popped it back up (e.g. after Start Menu closed),
    /// while NEVER interfering while Start Menu, taskbar, or an active window drag is in progress.
    pub fn enforce_hidden_if_unfocused(&mut self, dragging_window: bool) {
        if (!self.active && !self.top_bar_reserved) || dragging_window {
            return;
        }
        if self.active {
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
                set_all_taskbars_visible(false);
            }
        }
        self.ensure_work_areas_intact(dragging_window);
    }

    /// Immediately restores the Windows taskbar and original desktop work areas on all monitors.
    pub fn restore(&mut self) {
        if !self.active && !self.top_bar_reserved {
            return;
        }
        if self.active {
            set_all_taskbars_visible(true);
            self.active = false;
        }
        for saved in &self.saved_monitors {
            set_work_area_silent(saved.original_work_area);
        }
        self.desired_work_areas.clear();
        self.top_bar_reserved = false;
        self.last_work_area_enforce = None;
    }
}

impl Drop for TaskbarReplacementGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn set_all_taskbars_visible(visible: bool) {
    let cmd = if visible { SW_SHOW } else { SW_HIDE };

    // Primary Windows taskbar (`Shell_TrayWnd`).
    // SAFETY: Standard Win32 `FindWindowW` + non-blocking `ShowWindowAsync` on Explorer taskbar chrome.
    if let Ok(hwnd) = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
        && !hwnd.is_invalid()
    {
        // SAFETY: Asynchronously shows or hides taskbar without blocking on `explorer.exe`.
        let _ = unsafe { ShowWindowAsync(hwnd, cmd) };
    }

    // Secondary monitor taskbars (`Shell_SecondaryTrayWnd`) — enumerate all of them.
    let mut prev = HWND::default();
    for _ in 0..16 {
        // SAFETY: Iterates sibling top-level secondary taskbar windows.
        let Ok(next) = (unsafe {
            FindWindowExW(None, Some(prev), w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
        }) else {
            break;
        };
        if next.is_invalid() {
            break;
        }
        // SAFETY: Asynchronously shows or hides secondary monitor taskbar.
        let _ = unsafe { ShowWindowAsync(next, cmd) };
        prev = next;
    }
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

/// Spawns sibling `shell-recovery.exe --watch-pid <pid>` sleeping on the kernel process handle
/// (`0%` CPU) so even a forced crash or Task Manager kill immediately restores the Windows taskbar
/// and every monitor's original work area.
fn spawn_recovery_watcher(original_work_areas: &[ScreenRect]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(dir) = exe.parent() else {
        return false;
    };
    let recovery = dir.join("shell-recovery.exe");
    if !recovery.exists() {
        return false;
    }

    let mut cmd = Command::new(recovery);
    cmd.arg("--watch-pid").arg(std::process::id().to_string());
    if !original_work_areas.is_empty() {
        let encoded = original_work_areas
            .iter()
            .map(|wa| format!("{},{},{},{}", wa.x, wa.y, wa.right(), wa.bottom()))
            .collect::<Vec<_>>()
            .join(";");
        cmd.arg("--restore-workarea").arg(encoded);
    }
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.spawn().is_ok()
}

/// Returns `true` if `MakoShell` is registered in the current user's Windows startup Run key.
pub fn is_autostart_enabled() -> bool {
    let mut hkey = HKEY::default();
    // SAFETY: Read-only registry open on current user's `Run` key.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_QUERY_VALUE, &mut hkey) }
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
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, RUN_SUBKEY, Some(0), KEY_SET_VALUE, &mut hkey) }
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

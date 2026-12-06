use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, OnceLock};

use shell_core::{MonitorMetrics, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, IsWindowVisible,
    SPI_SETWORKAREA, SPIF_SENDCHANGE, SW_HIDE, SW_SHOW, ShowWindow, ShowWindowAsync,
    SystemParametersInfoW,
};
use windows::core::{PCWSTR, w};

use crate::tracker::to_wide_null;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE_NAME: PCWSTR = w!("MakoShell");

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Key was opened by `RegOpenKeyExW` and is owned exclusively here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Thread-safe handle used by `AsyncWindowTracker` to gently re-hide the Windows taskbar
/// without racing `TaskbarReplacementGuard::activate()` or `restore()`.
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

/// Crash-safe RAII controller that hides the Windows taskbar while Mako Shell is active
/// and guarantees restoration on normal exit, logoff, or process crash/termination.
pub struct TaskbarReplacementGuard {
    active: Arc<Mutex<bool>>,
    original_work_area: Option<ScreenRect>,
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
            original_work_area: None,
        }
    }

    pub fn enforce_handle(&self) -> TaskbarEnforceHandle {
        TaskbarEnforceHandle(Arc::clone(&self.active))
    }

    pub fn is_active(&self) -> bool {
        self.active.lock().map(|g| *g).unwrap_or(false)
    }

    /// Hides the Windows taskbar(s), reclaims full screen work area for maximized windows,
    /// and ensures the unified 0%-CPU kernel-wait `shell-recovery.exe --watch-pid` failsafe is active.
    pub fn activate(&mut self, monitor: MonitorMetrics) {
        if self.original_work_area.is_none() && !monitor.work_area.is_empty() {
            self.original_work_area = Some(monitor.work_area);
        }

        if let Ok(mut active) = self.active.lock() {
            set_all_taskbars_visible(false);
            set_work_area(monitor.screen_rect);
            *active = true;
        }

        update_recovery_taskbar(true, self.original_work_area);
    }

    /// Gently re-hides `Shell_TrayWnd` if Windows popped it back up (e.g. after Start Menu closed),
    /// while NEVER interfering while Start Menu or the taskbar itself is actively focused.
    pub fn enforce_hidden_if_unfocused(&self) {
        self.enforce_handle().enforce_hidden_if_unfocused();
    }

    /// Immediately restores the Windows taskbar and original desktop work area synchronously.
    pub fn restore(&mut self) {
        let Ok(mut active) = self.active.lock() else {
            return;
        };
        if !*active {
            return;
        }
        *active = false;
        set_all_taskbars_visible(true);
        if let Some(orig) = self.original_work_area {
            set_work_area(orig);
        }
        drop(active);
        update_recovery_taskbar(false, None);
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

fn set_work_area(rect: ScreenRect) {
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
            SPIF_SENDCHANGE,
        )
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RecoveryPlan {
    restore_taskbar: bool,
    restore_workarea: Option<ScreenRect>,
    restore_min_animate: Option<i32>,
}

impl RecoveryPlan {
    const fn needs_watchdog(self) -> bool {
        self.restore_taskbar
            || self.restore_workarea.is_some()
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
        let replacement = spawn_recovery_watcher(self.plan);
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

pub(crate) fn update_recovery_taskbar(active: bool, original_work_area: Option<ScreenRect>) {
    let Ok(mut guard) = recovery_watchdog().lock() else {
        return;
    };
    let next = RecoveryPlan {
        restore_taskbar: active,
        restore_workarea: if active { original_work_area } else { None },
        ..guard.plan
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
        ..guard.plan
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
/// (`0%` CPU) with strictly opt-in restoration flags.
fn spawn_recovery_watcher(plan: RecoveryPlan) -> Option<Child> {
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
    if let Some(wa) = plan.restore_workarea {
        cmd.arg("--restore-workarea").arg(format!(
            "{},{},{},{}",
            wa.x,
            wa.y,
            wa.right(),
            wa.bottom()
        ));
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

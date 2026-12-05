use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::{Arc, Mutex};

use shell_core::{MonitorMetrics, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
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
    watcher_spawned: bool,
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
            watcher_spawned: false,
        }
    }

    pub fn enforce_handle(&self) -> TaskbarEnforceHandle {
        TaskbarEnforceHandle(Arc::clone(&self.active))
    }

    pub fn is_active(&self) -> bool {
        self.active.lock().map(|g| *g).unwrap_or(false)
    }

    /// Hides the Windows taskbar(s), reclaims full screen work area for maximized windows,
    /// and spawns a 0%-CPU kernel-wait `shell-recovery.exe --watch-pid` failsafe.
    pub fn activate(&mut self, monitor: MonitorMetrics) {
        if self.original_work_area.is_none() && !monitor.work_area.is_empty() {
            self.original_work_area = Some(monitor.work_area);
        }

        if let Ok(mut active) = self.active.lock() {
            set_all_taskbars_visible(false);
            set_work_area(monitor.screen_rect);
            *active = true;
        }

        if !self.watcher_spawned {
            self.watcher_spawned = spawn_recovery_watcher(self.original_work_area);
        }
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
            FindWindowExW(None, Some(prev), w!("Shell_SecondaryTrayWnd"), PCWSTR::null())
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

/// Spawns sibling `shell-recovery.exe --watch-pid <pid>` sleeping on the kernel process handle
/// (`0%` CPU) so even a forced crash or Task Manager kill immediately restores the Windows taskbar.
fn spawn_recovery_watcher(original_work_area: Option<ScreenRect>) -> bool {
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
    if let Some(wa) = original_work_area {
        cmd.arg("--restore-workarea")
            .arg(format!("{},{},{},{}", wa.x, wa.y, wa.right(), wa.bottom()));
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

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;

use shell_core::{MonitorMetrics, ScreenRect};
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, IsWindowVisible,
    SPI_SETWORKAREA, SPIF_SENDCHANGE, SW_HIDE, SW_SHOW, ShowWindow, SystemParametersInfoW,
};
use windows::core::{PCWSTR, w};

use crate::dpi::{MonitorEntry, all_monitors_metrics};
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
        set_work_area(monitor.screen_rect);
        self.active = true;
        self.ensure_watcher_spawned();
    }

    /// Applies coordinated desktop work-area reservation for both taskbar replacement and the
    /// Mako top menu bar across all connected monitors so maximized windows dock cleanly right
    /// below the top bar and never clip their titlebars or caption buttons.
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
            set_work_area(desired);
        }

        if replace_taskbar || top_bar_enabled {
            self.ensure_watcher_spawned();
        }
    }

    /// Gently re-hides `Shell_TrayWnd` if Windows popped it back up (e.g. after Start Menu closed),
    /// while NEVER interfering while Start Menu or the taskbar itself is actively focused.
    pub fn enforce_hidden_if_unfocused(&self) {
        if !self.active {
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

        // SAFETY: Checks whether the primary taskbar became visible again and hides it.
        if let Ok(tray) = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
            && !tray.is_invalid()
            && unsafe { IsWindowVisible(tray) }.as_bool()
        {
            set_all_taskbars_visible(false);
        }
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
            set_work_area(saved.original_work_area);
        }
        self.top_bar_reserved = false;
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
    // SAFETY: Standard Win32 `FindWindowW` + `ShowWindow` on Explorer taskbar chrome.
    if let Ok(hwnd) = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
        && !hwnd.is_invalid()
    {
        // SAFETY: Shows or hides taskbar window without terminating explorer.exe.
        let _ = unsafe { ShowWindow(hwnd, cmd) };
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
        // SAFETY: Shows or hides secondary monitor taskbar.
        let _ = unsafe { ShowWindow(next, cmd) };
        prev = next;
    }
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

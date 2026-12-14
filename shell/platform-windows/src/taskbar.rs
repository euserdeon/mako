use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_GETSTATE, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABM_SETSTATE, APPBARDATA,
    SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible,
    SW_HIDE, SW_SHOW, ShowWindow, ShowWindowAsync,
};

/// `ABS_AUTOHIDE` (shellapi.h): the taskbar hides automatically and reserves no strip.
const ABS_AUTOHIDE: u32 = 0x1;
use windows::core::{PCWSTR, w};

use crate::dpi::all_monitors_metrics;
use crate::tracker::to_wide_null;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const RUN_SUBKEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const RUN_VALUE_NAME: PCWSTR = w!("MakoShell");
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
/// The bar reserves its strip the way Explorer expects, so maximized windows stop below it and
/// Explorer keeps owning the work area. With the taskbar replaced it is set to "automatically
/// hide" (`TaskbarReplacementGuard`), so it reserves nothing and never fights this appbar.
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
            let ok = crate::system_tray::with_tray_proxy_lowered(|| unsafe {
                SHAppBarMessage(ABM_NEW, &mut abd)
            });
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
        crate::system_tray::with_tray_proxy_lowered(|| unsafe {
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            abd.rc.left = sr.x;
            abd.rc.right = sr.right();
            abd.rc.top = sr.y;
            abd.rc.bottom = sr.y + self.height_px;
            SHAppBarMessage(ABM_SETPOS, &mut abd);
        });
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

    /// Registers and reserves again, for an Explorer that started again and knows no appbar.
    /// One that still knew this one (`TaskbarCreated` also comes with a change of scale) lets
    /// it go first, as it takes no appbar twice.
    pub fn renew(&mut self) {
        self.release();
        self.apply();
    }

    pub fn release(&mut self) {
        if self.registered {
            let mut abd = self.base_data();
            // SAFETY: Unregisters the previously registered Top AppBar handle.
            crate::system_tray::with_tray_proxy_lowered(|| unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            });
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

/// Thread-safe handle used by `AsyncWindowTracker` to gently re-hide the Windows taskbar
/// without racing `TaskbarReplacementGuard::activate()` or `restore()`.
#[derive(Clone)]
pub struct TaskbarEnforceHandle(Arc<Mutex<bool>>);

impl TaskbarEnforceHandle {
    /// Gently re-hides the taskbars asynchronously if Windows popped one back up (after the Start
    /// menu closed, or the pointer reached the bottom of a display Explorer still keeps one on),
    /// serialized with `activate()` / `restore()` to prevent TOCTOU races.
    pub fn enforce_hidden_if_unfocused(&self) {
        let Ok(active) = self.0.lock() else {
            return;
        };
        if !*active {
            return;
        }
        // SAFETY: Read-only foreground class check to avoid interfering with Start Menu or
        // explicitly opened native tray overflow, while STILL re-hiding `Shell_TrayWnd` /
        // `Shell_SecondaryTrayWnd` whenever Explorer pops them back up over the Mako Dock.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.is_invalid() {
            let mut cls_buf = [0u16; 96];
            // SAFETY: Fixed stack buffer passed with exact length.
            let len = unsafe { GetClassNameW(fg, &mut cls_buf) }.max(0) as usize;
            let cls = String::from_utf16_lossy(&cls_buf[..len]);
            if should_defer_taskbar_hide_for_foreground(&cls) {
                return;
            }
        }

        // Any display's taskbar: Explorer shows the other displays' ones on its own too.
        if any_taskbar_visible() {
            set_all_taskbars_visible_async(false);
        }
    }
}

/// Crash-safe RAII controller that hides the Windows taskbar while Mako Shell is active
/// and guarantees restoration on normal exit, logoff, or process crash/termination.
///
/// Mako never writes the work area itself (`SPI_SETWORKAREA`): Explorer owns it and recomputes
/// it whenever it likes (display or scale change, unlock, its own restart), so a work area
/// written behind its back keeps being undone, and windows opening in between take the wrong
/// size. Instead the taskbar is switched to "automatically hide", which makes Explorer give up
/// the strip it reserves on every monitor, and is then hidden. Explorer keeps owning the work
/// area; Mako's own bars reserve their strips as real appbars (`appbar.rs` for the Dock,
/// `TopBarAppBarGuard` for the top menu bar). The user's own setting is saved to disk before it
/// is changed and put back on exit, and by `shell-recovery` if Mako dies.
pub struct TaskbarReplacementGuard {
    active: Arc<Mutex<bool>>,
    /// The taskbar's state (`ABM_GETSTATE`) before Mako changed it.
    original_state: Option<u32>,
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
            original_state: None,
        }
    }

    pub fn enforce_handle(&self) -> TaskbarEnforceHandle {
        TaskbarEnforceHandle(Arc::clone(&self.active))
    }

    pub fn is_active(&self) -> bool {
        self.active.lock().map(|g| *g).unwrap_or(false)
    }

    /// Switches the Windows taskbar(s) to "automatically hide" (so Explorer stops reserving
    /// their strip), hides them, and arms the 0%-CPU `shell-recovery.exe --watch-pid` failsafe.
    pub fn activate(&mut self) {
        if self.original_state.is_none() {
            // A state saved by an earlier run that died is the user's real one: what the
            // taskbar says now is what that run set.
            let saved = load_saved_state();
            let current = taskbar_state();
            let original = original_state(saved, current);
            if saved.is_none() {
                save_state(original);
            }
            self.original_state = Some(original);
        }

        if let Ok(mut active) = self.active.lock() {
            ensure_autohide();
            set_all_taskbars_visible(false);
            *active = true;
        }
        self.hide_with_retries();
        update_recovery_taskbar(true, self.original_state);
    }

    /// Hides the taskbars again now and over the next two seconds: Explorer often shows them
    /// again right after they were hidden (it restarted, a monitor was added, the scale changed,
    /// the session was unlocked). Also turns "automatically hide" back on if Explorer forgot it.
    pub fn reapply(&self) {
        if !self.is_active() {
            return;
        }
        ensure_autohide();
        set_all_taskbars_visible_async(false);
        self.hide_with_retries();
    }

    /// Replaces the taskbar or gives it back, for the "replace the taskbar" setting changing
    /// while Mako runs. Does nothing if it is already so.
    pub fn set_replacing(&mut self, replace: bool) {
        if replace == self.is_active() {
            return;
        }
        if replace {
            self.activate();
        } else {
            self.restore();
        }
    }

    fn hide_with_retries(&self) {
        let active = Arc::clone(&self.active);
        let _ = std::thread::Builder::new()
            .name("mako-taskbar-hide".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                for delay in HIDE_RETRY_DELAYS_MS {
                    std::thread::sleep(std::time::Duration::from_millis(delay));
                    let Ok(active) = active.lock() else {
                        return;
                    };
                    if !*active {
                        return;
                    }
                    if any_taskbar_visible() {
                        set_all_taskbars_visible_async(false);
                    }
                }
            });
    }

    /// Gently re-hides `Shell_TrayWnd` if Windows popped it back up (e.g. after Start Menu closed),
    /// while NEVER interfering while Start Menu, taskbar, or an active window drag is in progress.
    pub fn enforce_hidden_if_unfocused(&mut self, dragging_window: bool) {
        if dragging_window {
            return;
        }
        self.enforce_handle().enforce_hidden_if_unfocused();
    }

    /// Immediately restores the Windows taskbar and the user's own "automatically hide".
    pub fn restore(&mut self) {
        let was_active = if let Ok(mut active) = self.active.lock() {
            let prev = *active;
            *active = false;
            prev
        } else {
            false
        };
        if !was_active {
            return;
        }
        if let Some(original) = self.original_state.take() {
            set_taskbar_state(original);
        }
        set_all_taskbars_visible(true);
        clear_saved_state();
        update_recovery_taskbar(false, None);
    }
}

/// Puts the taskbar back as the user had it if an earlier run died with it changed and both its
/// own restore and `shell-recovery` were skipped (both killed). Called when Mako starts without
/// replacing the taskbar; with it, `activate` takes the saved state as the original instead.
pub fn restore_leftover_taskbar_state() {
    if let Some(original) = load_saved_state() {
        set_taskbar_state(original);
        set_all_taskbars_visible(true);
        clear_saved_state();
    }
}

/// When the taskbars are checked again after being hidden (ms after the previous check), as
/// Seelen UI does: Explorer usually shows them again within the first half second.
const HIDE_RETRY_DELAYS_MS: [u64; 14] =
    [0, 50, 50, 50, 50, 50, 50, 50, 50, 50, 250, 500, 1000, 2000];

/// The state to put back on exit: one saved by an earlier run (which may have died with the
/// taskbar still changed) wins over what the taskbar says now.
pub(crate) fn original_state(saved: Option<u32>, current: u32) -> u32 {
    saved.unwrap_or(current)
}

/// The state that makes Explorer give up the taskbar's strip, or `None` if it already does.
pub(crate) const fn autohide_state(current: u32) -> Option<u32> {
    if current & ABS_AUTOHIDE != 0 {
        None
    } else {
        Some(current | ABS_AUTOHIDE)
    }
}

pub(crate) fn format_saved_state(state: u32) -> String {
    format!("{SAVED_STATE_KEY}={state}\n")
}

pub(crate) fn parse_saved_state(text: &str) -> Option<u32> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        (key.trim() == SAVED_STATE_KEY).then(|| value.trim().parse().ok())?
    })
}

const SAVED_STATE_KEY: &str = "taskbar-state";

/// `%APPDATA%\MakoShell\taskbar-restore.txt`, next to `dock.json`; `shell-recovery` reads it
/// too.
fn saved_state_path() -> std::path::PathBuf {
    std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("MakoShell")
        .join("taskbar-restore.txt")
}

fn load_saved_state() -> Option<u32> {
    parse_saved_state(&std::fs::read_to_string(saved_state_path()).ok()?)
}

fn save_state(state: u32) {
    let path = saved_state_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, format_saved_state(state));
}

fn clear_saved_state() {
    let _ = std::fs::remove_file(saved_state_path());
}

/// Locates Explorer's own primary `Shell_TrayWnd`, skipping any in-process proxy window created
/// by Mako's System Tray monitor (`pid == std::process::id()`).
pub(crate) fn explorer_tray_window() -> Option<HWND> {
    let self_pid = std::process::id();
    let mut prev = HWND::default();
    for _ in 0..16 {
        // SAFETY: Enumerates top-level `Shell_TrayWnd` windows without mutating them.
        let Ok(next) = (unsafe {
            FindWindowExW(None, Some(prev), w!("Shell_TrayWnd"), PCWSTR::null())
        }) else {
            break;
        };
        if next.is_invalid() {
            break;
        }
        let mut pid = 0u32;
        // SAFETY: Read-only process id query on a live HWND.
        unsafe { GetWindowThreadProcessId(next, Some(&raw mut pid)) };
        if pid != 0 && pid != self_pid {
            return Some(next);
        }
        prev = next;
    }
    None
}

fn tray_window() -> Option<HWND> {
    explorer_tray_window()
}

fn tray_data() -> APPBARDATA {
    APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: tray_window().unwrap_or_default(),
        ..Default::default()
    }
}

/// The taskbar's `ABS_AUTOHIDE` / `ABS_ALWAYSONTOP` state.
fn taskbar_state() -> u32 {
    let mut data = tray_data();
    // SAFETY: `data.cbSize` is set; `ABM_GETSTATE` only reads it.
    crate::system_tray::with_tray_proxy_lowered(|| unsafe {
        SHAppBarMessage(ABM_GETSTATE, &mut data) as u32
    })
}

fn set_taskbar_state(state: u32) {
    let mut data = tray_data();
    data.lParam = LPARAM(state as isize);
    // SAFETY: `data.cbSize` is set; `lParam` carries the new state.
    crate::system_tray::with_tray_proxy_lowered(|| unsafe {
        SHAppBarMessage(ABM_SETSTATE, &mut data);
    });
}

/// Turns "automatically hide" on, only if it is off: setting it again makes Explorer show the
/// taskbar (Seelen UI saw this).
fn ensure_autohide() {
    if let Some(state) = autohide_state(taskbar_state()) {
        set_taskbar_state(state);
    }
}

/// The window class of one of Explorer's taskbars (the primary display's or another one's).
pub(crate) fn is_taskbar_class(class: &str) -> bool {
    class.eq_ignore_ascii_case("Shell_TrayWnd")
        || class.eq_ignore_ascii_case("Shell_SecondaryTrayWnd")
}

/// Foreground shell flyouts (Start Menu, Search, Notification Center, or an explicitly opened
/// native tray overflow) that should not be disrupted while open.
///
/// Crucially, `Shell_TrayWnd` and `Shell_SecondaryTrayWnd` are NOT exempted: when Windows 11
/// Explorer pops the taskbar back up and hands it focus, Mako must hide it immediately so it
/// never covers the Dock until the user clicks away.
pub(crate) fn should_defer_taskbar_hide_for_foreground(class: &str) -> bool {
    class.eq_ignore_ascii_case("Windows.UI.Core.CoreWindow")
        || class.eq_ignore_ascii_case("NotifyIconOverflowWindow")
        || class.eq_ignore_ascii_case("TopLevelWindowForOverflowXamlIsland")
}

fn any_taskbar_visible() -> bool {
    let mut visible = false;
    for_each_taskbar(|hwnd| {
        // SAFETY: Read-only visibility query.
        visible |= unsafe { IsWindowVisible(hwnd) }.as_bool();
    });
    visible
}

impl Drop for TaskbarReplacementGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn set_all_taskbars_visible_impl(visible: bool, async_show: bool) {
    let cmd = if visible { SW_SHOW } else { SW_HIDE };
    for_each_taskbar(|hwnd| {
        // SAFETY: Shows or hides taskbar window without terminating explorer.exe.
        unsafe {
            if async_show {
                let _ = ShowWindowAsync(hwnd, cmd);
            } else {
                let _ = ShowWindow(hwnd, cmd);
            }
        }
    });
}

/// Every Windows taskbar: the primary one and one per other monitor.
fn for_each_taskbar(mut apply: impl FnMut(HWND)) {
    if let Some(hwnd) = tray_window() {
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RecoveryPlan {
    restore_taskbar: bool,
    /// The taskbar state (`ABM_SETSTATE`) to put back.
    restore_taskbar_state: Option<u32>,
    restore_min_animate: Option<i32>,
}

impl RecoveryPlan {
    fn needs_watchdog(&self) -> bool {
        self.restore_taskbar
            || self.restore_taskbar_state.is_some()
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

pub(crate) fn update_recovery_taskbar(active: bool, original_state: Option<u32>) {
    let Ok(mut guard) = recovery_watchdog().lock() else {
        return;
    };
    let next = RecoveryPlan {
        restore_taskbar: active,
        restore_taskbar_state: if active { original_state } else { None },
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
    if let Some(state) = plan.restore_taskbar_state {
        cmd.arg("--restore-taskbar-state").arg(state.to_string());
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

/// Resolves the `mako-shell.exe` path to register in `HKCU\...\Run` so enabling autostart from
/// `mako-settings.exe` always registers the shell executable rather than the settings app itself.
pub(crate) fn resolve_autostart_exe_path(current: &std::path::Path) -> std::path::PathBuf {
    let is_shell = current
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("mako-shell.exe"));
    if is_shell {
        return current.to_path_buf();
    }
    let sibling = current.with_file_name("mako-shell.exe");
    if sibling.is_file() {
        sibling
    } else {
        current.to_path_buf()
    }
}

/// Returns `true` when `shell-recovery.exe` sits alongside the running executable.
pub fn is_recovery_watchdog_present() -> bool {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("shell-recovery.exe"))
        .is_some_and(|p| p.is_file())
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
        let current = std::env::current_exe().map_err(|e| PortError::OsError {
            op: "current_exe",
            message: e.to_string(),
        })?;
        let exe = resolve_autostart_exe_path(&current);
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

    const ABS_ALWAYSONTOP: u32 = 0x2;

    #[test]
    fn both_kinds_of_taskbar_are_recognised_and_nothing_else() {
        assert!(is_taskbar_class("Shell_TrayWnd"));
        assert!(is_taskbar_class("Shell_SecondaryTrayWnd"));
        assert!(is_taskbar_class("shell_secondarytraywnd"));
        assert!(!is_taskbar_class("NotifyIconOverflowWindow"));
        assert!(!is_taskbar_class("Windows.UI.Core.CoreWindow"));
        assert!(!is_taskbar_class(""));
    }

    #[test]
    fn the_taskbar_is_switched_to_hide_automatically_only_when_it_is_not() {
        assert_eq!(
            autohide_state(ABS_ALWAYSONTOP),
            Some(ABS_ALWAYSONTOP | ABS_AUTOHIDE)
        );
        assert_eq!(autohide_state(0), Some(ABS_AUTOHIDE));
        assert_eq!(
            autohide_state(ABS_AUTOHIDE),
            None,
            "setting it again shows the taskbar"
        );
        assert_eq!(autohide_state(ABS_AUTOHIDE | ABS_ALWAYSONTOP), None);
    }

    #[test]
    fn a_state_saved_by_a_run_that_died_is_the_one_put_back() {
        assert_eq!(
            original_state(Some(ABS_ALWAYSONTOP), ABS_AUTOHIDE),
            ABS_ALWAYSONTOP
        );
        assert_eq!(original_state(None, ABS_ALWAYSONTOP), ABS_ALWAYSONTOP);
    }

    #[test]
    fn the_saved_state_survives_a_round_trip_through_its_file() {
        for state in [
            0,
            ABS_AUTOHIDE,
            ABS_ALWAYSONTOP,
            ABS_AUTOHIDE | ABS_ALWAYSONTOP,
        ] {
            assert_eq!(parse_saved_state(&format_saved_state(state)), Some(state));
        }
        assert_eq!(parse_saved_state(""), None);
        assert_eq!(parse_saved_state("taskbar-state=oops\n"), None);
        assert_eq!(parse_saved_state("other=1\n taskbar-state = 2 \n"), Some(2));
    }

    #[test]
    fn the_taskbars_are_checked_again_for_about_four_seconds() {
        let total: u64 = HIDE_RETRY_DELAYS_MS.iter().sum();
        assert_eq!(HIDE_RETRY_DELAYS_MS[0], 0, "first check right away");
        assert!((4000..5000).contains(&total), "{total} ms");
    }

    #[test]
    fn autostart_resolves_sibling_mako_shell_when_invoked_from_settings() {
        let dir = std::env::temp_dir().join(format!("mako-autostart-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let shell_exe = dir.join("mako-shell.exe");
        let settings_exe = dir.join("mako-settings.exe");
        let _ = std::fs::write(&shell_exe, b"");
        let _ = std::fs::write(&settings_exe, b"");

        assert_eq!(resolve_autostart_exe_path(&settings_exe), shell_exe);
        assert_eq!(resolve_autostart_exe_path(&shell_exe), shell_exe);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn taskbar_rehide_defers_only_for_start_and_tray_overflow_not_taskbar_itself() {
        assert!(should_defer_taskbar_hide_for_foreground("Windows.UI.Core.CoreWindow"));
        assert!(should_defer_taskbar_hide_for_foreground("NotifyIconOverflowWindow"));
        assert!(should_defer_taskbar_hide_for_foreground("TopLevelWindowForOverflowXamlIsland"));
        assert!(!should_defer_taskbar_hide_for_foreground("Shell_TrayWnd"));
        assert!(!should_defer_taskbar_hide_for_foreground("Shell_SecondaryTrayWnd"));
        assert!(!should_defer_taskbar_hide_for_foreground("Chrome_WidgetWin_1"));
    }
}

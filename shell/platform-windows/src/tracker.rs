use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use shell_core::{WindowId, WindowInfo, normalize_app_id};
use shell_ports::{AppLauncher, PortError, WindowTracker};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE,
    EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, EnumWindows,
    GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, OBJID_WINDOW, PostMessageW, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindowAsync, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_CLOSE,
    WS_CAPTION, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

/// Custom window message posted to the Dock HWND whenever OS windows change (coalesced).
pub const WM_APP_WINDOWS_DIRTY: u32 = 0x8000 + 10;
/// Posted when an external top-level window begins interactive drag/resize (`LPARAM = hwnd`).
pub const WM_APP_WINDOW_MOVESIZE_START: u32 = 0x8000 + 11;
/// Posted when an external top-level window finishes interactive drag/resize (`LPARAM = hwnd`).
pub const WM_APP_WINDOW_MOVESIZE_END: u32 = 0x8000 + 12;

/// Target Dock HWND receiving WinEvent notifications (written once on setup, cleared on Drop).
static HOOK_NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
/// Coalesces bursts of WinEvents so only one `WM_APP_WINDOWS_DIRTY` is queued at a time.
static WINDOWS_DIRTY_PENDING: AtomicBool = AtomicBool::new(false);

/// Clears the coalescing flag right before processing a dequeued `WM_APP_WINDOWS_DIRTY`.
pub fn clear_windows_dirty_pending() {
    WINDOWS_DIRTY_PENDING.store(false, Ordering::Release);
}

/// RAII wrapper for Win32 `HANDLE` returned by `OpenProcess`.
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle was returned by `OpenProcess` and is exclusively owned here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Win32 implementation of `WindowTracker` and `AppLauncher`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32WindowTracker;

impl WindowTracker for Win32WindowTracker {
    fn list_windows(&self) -> Result<Vec<WindowInfo>, PortError> {
        struct EnumState {
            fg: HWND,
            out: Vec<WindowInfo>,
        }

        // SAFETY: `GetForegroundWindow` is always safe to call.
        let fg = unsafe { GetForegroundWindow() };
        let mut state = EnumState {
            fg,
            out: Vec::with_capacity(32),
        };

        unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
            // SAFETY: `lparam` points to `EnumState` living on the stack of `list_windows`.
            let state = unsafe { &mut *(lparam.0 as *mut EnumState) };
            if let Some(info) = inspect_window(hwnd, state.fg) {
                state.out.push(info);
            }
            BOOL(1)
        }

        let ptr = (&mut state as *mut EnumState) as isize;
        // SAFETY: `enum_proc` only borrows `state` synchronously during `EnumWindows`.
        unsafe { EnumWindows(Some(enum_proc), LPARAM(ptr)) }.map_err(|e| PortError::OsError {
            op: "EnumWindows",
            message: e.to_string(),
        })?;

        Ok(state.out)
    }

    fn focus_or_toggle(&self, id: WindowId) -> Result<(), PortError> {
        let hwnd = HWND(id.0 as *mut c_void);
        // SAFETY: Non-blocking `ShowWindowAsync` prevents hangs if target app is momentarily busy.
        unsafe {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
            } else if GetForegroundWindow() == hwnd {
                let _ = ShowWindowAsync(hwnd, SW_MINIMIZE);
            } else {
                let _ = ShowWindowAsync(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
        }
        Ok(())
    }

    fn close_window(&self, id: WindowId) -> Result<(), PortError> {
        let hwnd = HWND(id.0 as *mut c_void);
        // SAFETY: Posting `WM_CLOSE` asynchronously asks the target window to close cleanly.
        unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.map_err(|e| {
            PortError::OsError {
                op: "PostMessageW(WM_CLOSE)",
                message: e.to_string(),
            }
        })
    }
}

impl AppLauncher for Win32WindowTracker {
    fn launch(&self, exec: &str, args: &[String]) -> Result<(), PortError> {
        let wide_exec = to_wide_null(exec);
        let joined_args = args.join(" ");
        let wide_args = (!joined_args.is_empty()).then(|| to_wide_null(&joined_args));
        let params_ptr = wide_args
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr()));

        // SAFETY: All wide strings stay alive for the synchronous `ShellExecuteW` call.
        let hinst = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide_exec.as_ptr()),
                params_ptr,
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (hinst.0 as isize) <= 32 {
            return Err(PortError::LaunchFailed {
                exec: exec.to_string(),
                message: format!("ShellExecuteW returned code {}", hinst.0 as isize),
            });
        }
        Ok(())
    }
}

/// RAII guard for out-of-context WinEvent hooks that notify the Dock when windows open/close/focus.
pub struct WinEventHookGuard {
    hooks: Vec<HWINEVENTHOOK>,
}

impl WinEventHookGuard {
    pub fn install(notify_hwnd: HWND) -> Self {
        WINDOWS_DIRTY_PENDING.store(false, Ordering::Release);
        HOOK_NOTIFY_HWND.store(notify_hwnd.0 as isize, Ordering::Release);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let ranges: &[(u32, u32)] = &[
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        ];

        let mut hooks = Vec::with_capacity(ranges.len());
        for &(min_ev, max_ev) in ranges {
            // SAFETY: Out-of-context WinEvent hook runs on the current UI message loop thread.
            let h = unsafe { SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags) };
            if !h.is_invalid() {
                hooks.push(h);
            }
        }
        Self { hooks }
    }
}

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        HOOK_NOTIFY_HWND.store(0, Ordering::Release);
        WINDOWS_DIRTY_PENDING.store(false, Ordering::Release);
        for hook in self.hooks.drain(..) {
            if !hook.is_invalid() {
                // SAFETY: `hook` was created by `SetWinEventHook` on this thread.
                let _ = unsafe { UnhookWinEvent(hook) };
            }
        }
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let raw = HOOK_NOTIFY_HWND.load(Ordering::Acquire);
    if raw == 0 || hwnd.is_invalid() {
        return;
    }
    let target = HWND(raw as *mut c_void);

    // Track user window drag/resize sessions explicitly so work-area enforcement never fights
    // a live drag and released windows tucked under the top menu bar can glide down smoothly.
    if event == EVENT_SYSTEM_MOVESIZESTART {
        let _ = unsafe {
            PostMessageW(
                Some(target),
                WM_APP_WINDOW_MOVESIZE_START,
                WPARAM(0),
                LPARAM(hwnd.0 as isize),
            )
        };
        return;
    }
    if event == EVENT_SYSTEM_MOVESIZEEND {
        let _ = unsafe {
            PostMessageW(
                Some(target),
                WM_APP_WINDOW_MOVESIZE_END,
                WPARAM(0),
                LPARAM(hwnd.0 as isize),
            )
        };
        return;
    }

    // Only react to top-level window events (ignore noisy child widget events for ~0% idle CPU).
    let is_system_ev = event == EVENT_SYSTEM_FOREGROUND
        || event == EVENT_SYSTEM_MINIMIZESTART
        || event == EVENT_SYSTEM_MINIMIZEEND;
    if !is_system_ev && (id_object != OBJID_WINDOW.0 || id_child != 0) {
        return;
    }
    // Filter background `EVENT_OBJECT_NAMECHANGE` noise (browser tabs, terminals, media players)
    // to only wake on the active foreground window's title change.
    if event == EVENT_OBJECT_NAMECHANGE && unsafe { GetForegroundWindow() } != hwnd {
        return;
    }

    if WINDOWS_DIRTY_PENDING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
        && unsafe { PostMessageW(Some(target), WM_APP_WINDOWS_DIRTY, WPARAM(0), LPARAM(0)) }
            .is_err()
    {
        WINDOWS_DIRTY_PENDING.store(false, Ordering::Release);
    }
}

fn inspect_window(hwnd: HWND, foreground: HWND) -> Option<WindowInfo> {
    // SAFETY: Read-only queries against a live enumerated top-level HWND.
    let is_visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    if !is_visible {
        return None;
    }

    // SAFETY: `GetWindowTextLengthW` is safe on any HWND.
    let title_len = unsafe { GetWindowTextLengthW(hwnd) };
    if title_len <= 0 {
        return None;
    }

    let mut title_buf = vec![0u16; (title_len as usize) + 1];
    // SAFETY: Buffer length matches `title_buf.len()`.
    let copied = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    if copied <= 0 {
        return None;
    }
    let title = String::from_utf16_lossy(&title_buf[..copied as usize]);

    let mut class_buf = [0u16; 128];
    // SAFETY: Fixed stack buffer passed with its exact length.
    let cls_len = unsafe { GetClassNameW(hwnd, &mut class_buf) }.max(0) as usize;
    let class_name = String::from_utf16_lossy(&class_buf[..cls_len]);

    // SAFETY: Read-only window style, extended style & visible-owner queries.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    // Only treat a window as "owned" (e.g. a modal dialog) when its owner is actually visible.
    // Many apps (Parsec, SDL, Qt, Electron, Delphi) use an invisible helper owner window and
    // MUST still appear on the Dock just like on the Windows Taskbar!
    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
        .is_ok_and(|owner| !owner.is_invalid() && unsafe { IsWindowVisible(owner) }.as_bool());

    // Context menus & transient dropdowns are `WS_POPUP` + `WS_EX_TOPMOST` with no window frame,
    // whereas real borderless apps (Parsec, games, custom-chrome apps) are non-topmost or set `WS_EX_APPWINDOW`.
    let frame_mask =
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0 | WS_SYSMENU.0;
    let is_bare_popup = (style & WS_POPUP.0) != 0
        && (style & frame_mask) == 0
        && (ex_style & WS_EX_TOPMOST.0) != 0;
    let is_minimized = unsafe { IsIconic(hwnd) }.as_bool();

    let mut cloaked: u32 = 0;
    // SAFETY: `cloaked` is a `u32` matching `DWMWA_CLOAKED`.
    let is_cloaked = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0;

    let mut pid: u32 = 0;
    // SAFETY: Writes process id into local `pid`.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let exe_path = query_process_exe_path(pid).unwrap_or_default();

    let mut app_id = normalize_app_id(&exe_path, &title);
    if app_id == "applicationframehost" {
        // Group UWP apps hosted inside ApplicationFrameHost by their window title.
        app_id = normalize_app_id("", &title);
    }

    Some(WindowInfo {
        id: WindowId(hwnd.0 as usize as u64),
        title,
        exe_path,
        app_id,
        class_name,
        pid,
        is_visible,
        is_minimized,
        is_focused: hwnd == foreground,
        is_tool_window: (ex_style & WS_EX_TOOLWINDOW.0) != 0,
        is_app_window: (ex_style & WS_EX_APPWINDOW.0) != 0,
        is_cloaked,
        has_owner,
        is_no_activate: (ex_style & WS_EX_NOACTIVATE.0) != 0,
        is_bare_popup,
    })
}

fn query_process_exe_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Read-only limited query access; handle wrapped in RAII `OwnedHandle`.
    let handle = OwnedHandle(
        unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?,
    );
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is valid for `len` UTF-16 code units.
    unsafe {
        QueryFullProcessImageNameW(handle.0, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

pub(crate) fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

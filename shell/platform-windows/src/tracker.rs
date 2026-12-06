use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{WindowId, WindowInfo, normalize_app_id};
use shell_ipc::{DockMessage, IpcThemeMode, default_pipe_name, send_dock_message};
use shell_ports::{AppLauncher, PortError, WindowTracker};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmFlush, DwmGetWindowAttribute};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    INFINITE, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE,
    EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND,
    EVENT_SYSTEM_MINIMIZESTART, EnumWindows, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW,
    GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowPlacement, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, MSG, OBJID_WINDOW,
    PM_REMOVE, PeekMessageW, PostMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SW_MINIMIZE,
    SW_SHOWMAXIMIZED, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SendMessageTimeoutW, SetForegroundWindow,
    SetWindowPlacement, ShowWindowAsync, TranslateMessage, WINDOWPLACEMENT, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_NULL, WPF_RESTORETOMAXIMIZED, WS_CAPTION,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX,
    WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use crate::DockLaunchTrace;
use crate::dock_capture::CaptureSource;
use crate::dwm_capture::WakeEvent;
use crate::taskbar::TaskbarEnforceHandle;
use crate::window::ActivationContext;

/// Custom window message posted to the Dock HWND whenever `AsyncWindowTracker` publishes a fresh snapshot.
pub const WM_APP_WINDOWS_READY: u32 = 0x8000 + 10;

const FLAG_STRUCTURAL: u32 = 1 << 0;
const FLAG_NAMECHANGE: u32 = 1 << 1;
const FLAG_STOP: u32 = 1 << 2;

const STRUCTURAL_DEBOUNCE: Duration = Duration::from_millis(16);
const NAMECHANGE_DEBOUNCE: Duration = Duration::from_millis(45);

/// Lock-free WinEvent -> `AsyncWindowTracker` wakeup channel.
///
/// SAFETY INVARIANT: `WinEventHookGuard` MUST be dropped (`HOOK_WAKE_HANDLE.store(0)` +
/// `UnhookWinEvent`) on the UI thread BEFORE `AsyncWindowTracker::drop` closes the `WakeEvent`
/// `HANDLE`. Both live on the Dock UI thread and `DockApp` declares `win_hooks` before `window_sync`.
static HOOK_WAKE_HANDLE: AtomicIsize = AtomicIsize::new(0);
static HOOK_PENDING_FLAGS: AtomicU32 = AtomicU32::new(0);

/// Mirrors `shell-core/src/policy.rs::IGNORED_CLASS_NAMES` so obviously ineligible shell/popup
/// windows are discarded BEFORE synchronous DWM ALPC (`DwmGetWindowAttribute`) and `OpenProcess`.
const IGNORED_CLASS_NAMES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "Windows.UI.Core.CoreWindow",
    "ApplicationManager_DesktopShellWindow",
    "XamlExplorerHostIslandWindow",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "EdgeUiInputTopWndClass",
    "NativeHWNDHost",
    "MakoShellDockWindow",
    "MakoDockInput",
    "MakoGlassMenu",
    "MakoDwmCaptureHost",
    "#32768",
    "#32770",
    "DropDown",
    "SysShadow",
    "tooltips_class32",
    "MSCTFIME UI",
    "IME",
];

/// Pure eligibility predicate used before expensive DWM / `OpenProcess` calls.
/// Preserves the `WS_EX_APPWINDOW` override from `shell-core/src/policy.rs:90-95`.
pub(crate) fn should_skip_before_expensive_queries(
    class_name: &str,
    is_app_window: bool,
    is_tool_window: bool,
    is_no_activate: bool,
    is_bare_popup: bool,
    has_owner: bool,
) -> bool {
    if IGNORED_CLASS_NAMES
        .iter()
        .any(|ignored| class_name.eq_ignore_ascii_case(ignored))
    {
        return true;
    }
    let lower_cls = class_name.to_ascii_lowercase();
    if lower_cls.contains("popup") || lower_cls.contains("tooltip") || lower_cls.contains("menu") {
        return true;
    }
    if is_app_window {
        return false;
    }
    is_tool_window || is_no_activate || is_bare_popup || has_owner
}

/// RAII COM STA guard for detached worker threads calling Shell APIs.
pub(crate) struct ComStaGuard {
    status: windows::core::HRESULT,
}

impl ComStaGuard {
    pub(crate) fn init() -> Self {
        // SAFETY: Initializes COM STA for Shell/OLE APIs on this worker thread.
        let status =
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        Self { status }
    }
}

impl Drop for ComStaGuard {
    fn drop(&mut self) {
        if self.status.is_ok() {
            // SAFETY: Matches the successful `CoInitializeEx` on this same thread.
            unsafe { CoUninitialize() };
        }
    }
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

/// Send-safe snapshot of the foreground gesture owned by the Dock input window.
struct SendActivation {
    latest: Arc<AtomicU64>,
    id: u64,
    input: isize,
    previous: Option<isize>,
}

impl SendActivation {
    fn new(context: ActivationContext) -> Self {
        Self {
            latest: context.latest,
            id: context.id,
            input: context.input.0 as isize,
            previous: context.previous.map(|hwnd| hwnd.0 as isize),
        }
    }

    fn context(&self) -> ActivationContext {
        ActivationContext {
            latest: Arc::clone(&self.latest),
            id: self.id,
            input: HWND(self.input as *mut c_void),
            previous: self.previous.map(|hwnd| HWND(hwnd as *mut c_void)),
        }
    }
}

/// Resolves Shell activation on a detached STA so it cannot stall the Dock.
pub fn spawn_launch_app(
    exec: String,
    args: Vec<String>,
    trace: DockLaunchTrace,
    activation: Option<ActivationContext>,
) {
    let owned = activation.clone();
    let activation = activation.map(SendActivation::new);
    let worker = std::thread::Builder::new()
        .name("mako-dock-launch".into())
        .spawn(move || {
            let com = ComStaGuard::init();
            trace.record(format_args!(
                "CoInitializeEx HRESULT=0x{:08X}",
                com.status.0
            ));
            if !com.status.is_ok() {
                if let Some(ref activation) = activation {
                    activation.context().restore_if_owned();
                }
                return;
            }
            match launch_through_shell(&exec, &args, Some(trace)) {
                Ok(()) => {
                    // The launched app should take focus; if it never does, never leave keyboard
                    // focus on the invisible Dock input window.
                    if let Some(ref activation) = activation {
                        activation
                            .context()
                            .handoff_or_restore(std::time::Duration::from_millis(600));
                    }
                }
                Err(_) => {
                    if let Some(ref activation) = activation {
                        activation.context().restore_if_owned();
                    }
                }
            }
        });
    if let Err(err) = worker {
        trace.record(format_args!("worker spawn failed: {err}"));
        if let Some(activation) = owned {
            activation.restore_if_owned();
        }
    }
}

/// Runs the atomic Finder click sequence (`OpenAt` -> `ThemeChanged` IPC, or fallback launch
/// of `mako-finder.exe` with COM STA) on a detached worker thread with zero UI-thread stall.
pub fn spawn_open_or_launch_finder(
    initial_dir: PathBuf,
    ipc_mode: IpcThemeMode,
    resolved_exec: String,
    args: Vec<String>,
    trace: DockLaunchTrace,
    activation: Option<ActivationContext>,
    existing_window: Option<WindowId>,
) {
    let owned = activation.clone();
    let activation = activation.map(SendActivation::new);
    let worker = std::thread::Builder::new()
        .name("mako-dock-launch".into())
        .spawn(move || {
            // One worker owns the Finder handoff: focus first, then navigate, then hand off.
            if let Some(existing) = existing_window {
                match activate_window(
                    existing,
                    Some(trace),
                    activation.as_ref().map(|activation| activation.context()),
                    None,
                ) {
                    ActivationResult::Activated => {}
                    ActivationResult::Superseded => {
                        trace.record(format_args!("Finder click superseded before IPC"));
                        return;
                    }
                    ActivationResult::Failed => {
                        trace.record(format_args!("Finder focus failed before IPC"));
                        return;
                    }
                }
            } else if let Some(ref activation) = activation {
                let context = activation.context();
                if context.latest.load(Ordering::Acquire) != context.id {
                    trace.record(format_args!("Finder gesture superseded before IPC"));
                    return;
                }
                let foreground = unsafe { GetForegroundWindow() };
                if foreground != context.input {
                    trace.record(format_args!(
                        "Finder handoff lost before IPC foreground={foreground:?}"
                    ));
                    return;
                }
            }
            let pipe = default_pipe_name();
            let open = send_dock_message(&pipe, &DockMessage::OpenAt { path: initial_dir });
            trace.record(format_args!("Finder IPC OpenAt result={open:?}"));
            if open.is_ok() {
                let theme = send_dock_message(&pipe, &DockMessage::ThemeChanged { mode: ipc_mode });
                trace.record(format_args!("Finder IPC ThemeChanged result={theme:?}"));
                if let Some(ref activation) = activation {
                    activation
                        .context()
                        .handoff_or_restore(std::time::Duration::from_millis(600));
                }
                return;
            }
            let com = ComStaGuard::init();
            trace.record(format_args!(
                "CoInitializeEx HRESULT=0x{:08X}",
                com.status.0
            ));
            if com.status.is_ok()
                && launch_through_shell(&resolved_exec, &args, Some(trace)).is_ok()
            {
                if let Some(ref activation) = activation {
                    activation
                        .context()
                        .handoff_or_restore(std::time::Duration::from_millis(600));
                }
            } else if let Some(ref activation) = activation {
                activation.context().restore_if_owned();
            }
        });
    if let Err(err) = worker {
        trace.record(format_args!("worker spawn failed: {err}"));
        if let Some(activation) = owned {
            activation.restore_if_owned();
        }
    }
}

/// Atomic handoff states shared between `activate_window` and `WindowAnimator` Genie Restore (B4).
pub(crate) const RESTORE_SIGNAL_PENDING: u8 = 0;
pub(crate) const RESTORE_SIGNAL_READY: u8 = 1;
pub(crate) const RESTORE_SIGNAL_ABORTED: u8 = 2;

/// Win32 implementation of `WindowTracker` and `AppLauncher`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32WindowTracker;

impl Win32WindowTracker {
    pub fn focus_from_dock(
        &self,
        id: WindowId,
        trace: DockLaunchTrace,
        activation: Option<ActivationContext>,
    ) {
        self.focus_from_dock_inner(id, trace, activation, None);
    }

    pub(crate) fn focus_from_dock_with_signal(
        &self,
        id: WindowId,
        trace: DockLaunchTrace,
        activation: Option<ActivationContext>,
        restore_signal: Arc<AtomicU8>,
    ) {
        self.focus_from_dock_inner(id, trace, activation, Some(restore_signal));
    }

    fn focus_from_dock_inner(
        &self,
        id: WindowId,
        trace: DockLaunchTrace,
        activation: Option<ActivationContext>,
        restore_signal: Option<Arc<AtomicU8>>,
    ) {
        // Minimized targets must be restored and activated off the 120 Hz UI thread; a hung
        // application or a synchronous ShowWindow must never stall the Dock's message loop.
        let owned = activation.clone();
        let activation = activation.map(SendActivation::new);
        let signal_worker = restore_signal.clone();
        let worker = std::thread::Builder::new()
            .name("mako-dock-activate".into())
            .spawn(move || {
                let activation = activation.map(|activation| activation.context());
                let _ = activate_window(id, Some(trace), activation, signal_worker);
            });
        if let Err(err) = worker {
            trace.record(format_args!("activation worker spawn failed: {err}"));
            if let Some(sig) = restore_signal {
                sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
            }
            if let Some(activation) = owned {
                activation.restore_if_owned();
            }
        }
    }

    pub fn is_window_minimized(&self, id: WindowId) -> bool {
        let hwnd = HWND(id.0 as *mut c_void);
        if hwnd.is_invalid() {
            return false;
        }
        // SAFETY: Read-only iconic state check.
        unsafe { IsIconic(hwnd) }.as_bool()
    }

    pub fn minimize_window_async(&self, id: WindowId) {
        let hwnd = HWND(id.0 as *mut c_void);
        if hwnd.is_invalid() {
            return;
        }
        // SAFETY: Non-blocking async minimize so a hung target app never stalls the Dock UI thread.
        let _ = unsafe { ShowWindowAsync(hwnd, SW_MINIMIZE) };
    }
}

impl WindowTracker for Win32WindowTracker {
    fn list_windows(&self) -> Result<Vec<WindowInfo>, PortError> {
        let mut cache = HashMap::new();
        let mut seen = HashSet::new();
        list_windows_cached(&mut cache, &mut seen)
    }

    fn focus_or_toggle(&self, id: WindowId) -> Result<(), PortError> {
        match activate_window(id, None, None, None) {
            ActivationResult::Failed => Err(PortError::OsError {
                op: "SetForegroundWindow",
                message: "target did not become foreground".to_string(),
            }),
            ActivationResult::Activated | ActivationResult::Superseded => Ok(()),
        }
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
        launch_through_shell(exec, args, None)
    }
}

/// Restores a minimized window without activating it, then waits for the restore to land.
///
/// `SetWindowPlacement` with `SW_SHOWNOACTIVATE` unminimizes the target without requesting
/// activation, so a gesture that is cancelled during the wait cannot steal focus. The worker
/// re-validates the gesture before issuing any explicit `SetForegroundWindow`.
fn restore_minimized(hwnd: HWND) -> bool {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: `placement.length` matches the struct size for this Win32 call.
    if unsafe { GetWindowPlacement(hwnd, &mut placement) }.is_err() {
        return false;
    }
    // Preserve maximized state when unminimizing a previously maximized window:
    // `SetWindowPlacement` with `SW_SHOWNOACTIVATE` ignores `WPF_RESTORETOMAXIMIZED` and would
    // shrink maximized apps back into their small `rcNormalPosition` rectangle.
    let restore_maximized = (placement.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0;
    placement.showCmd = if restore_maximized {
        SW_SHOWMAXIMIZED.0 as u32
    } else {
        SW_SHOWNOACTIVATE.0 as u32
    };
    // SAFETY: Valid placement with the target's own normal rectangle.
    if unsafe { SetWindowPlacement(hwnd, &placement) }.is_err() {
        return false;
    }
    let mut message = MSG::default();
    let deadline = Instant::now() + Duration::from_millis(200);
    let mut spin = 0u32;
    while Instant::now() < deadline {
        // SAFETY: Read-only window state query on the worker.
        if !unsafe { IsIconic(hwnd) }.as_bool() {
            return true;
        }
        // The activation worker owns no windows, so this only drains incidental messages; in the
        // same-thread regression test it lets any queued placement messages land.
        // SAFETY: Standard non-blocking message drain on this thread.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if spin < 8 {
            spin += 1;
            std::thread::yield_now();
        } else {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    !unsafe { IsIconic(hwnd) }.as_bool()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActivationResult {
    Activated,
    Superseded,
    Failed,
}

fn activate_window(
    id: WindowId,
    trace: Option<DockLaunchTrace>,
    activation: Option<ActivationContext>,
    restore_signal: Option<Arc<AtomicU8>>,
) -> ActivationResult {
    let hwnd = HWND(id.0 as *mut c_void);
    let mut pid: u32 = 0;
    // SAFETY: Read-only window queries and window state changes are issued on the activation
    // worker, never on the Dock's 120 Hz UI thread.
    unsafe {
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if tid == 0 {
            let error = windows::core::Error::from_thread();
            if let Some(trace) = trace {
                trace.record(format_args!(
                    "GetWindowThreadProcessId hwnd={hwnd:?} return=0 HRESULT=0x{:08X}",
                    error.code().0
                ));
            }
            if let Some(sig) = &restore_signal {
                sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
            }
            if let Some(activation) = &activation {
                activation.restore_if_owned();
            }
            return ActivationResult::Failed;
        }
        if let Some(activation) = &activation {
            if activation.latest.load(Ordering::Acquire) != activation.id {
                if let Some(sig) = &restore_signal {
                    sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
                }
                if let Some(trace) = trace {
                    trace.record(format_args!(
                        "activation superseded hwnd={hwnd:?} gesture={}",
                        activation.id
                    ));
                }
                return ActivationResult::Superseded;
            }
            let foreground = GetForegroundWindow();
            if foreground != hwnd && foreground != activation.input && !foreground.is_invalid() {
                if let Some(sig) = &restore_signal {
                    sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
                }
                if let Some(trace) = trace {
                    trace.record(format_args!(
                        "activation superseded hwnd={hwnd:?} foreground={foreground:?}"
                    ));
                }
                return ActivationResult::Superseded;
            }
        }
        let minimized = IsIconic(hwnd).as_bool();
        if minimized && !restore_minimized(hwnd) {
            if let Some(sig) = &restore_signal {
                sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
            }
            if let Some(trace) = trace {
                trace.record(format_args!(
                    "restore timed out hwnd={hwnd:?}; returning focus"
                ));
            }
            if let Some(activation) = &activation {
                activation.restore_if_owned();
            }
            return ActivationResult::Failed;
        }
        if let Some(activation) = &activation {
            // Re-validate after the asynchronous restore window.
            if activation.latest.load(Ordering::Acquire) != activation.id {
                if let Some(sig) = &restore_signal {
                    sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
                }
                return ActivationResult::Superseded;
            }
            let foreground = GetForegroundWindow();
            if foreground != hwnd && foreground != activation.input && !foreground.is_invalid() {
                if let Some(sig) = &restore_signal {
                    sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
                }
                if let Some(trace) = trace {
                    trace.record(format_args!(
                        "activation superseded after restore hwnd={hwnd:?} foreground={foreground:?}"
                    ));
                }
                return ActivationResult::Superseded;
            }
        }
        // This process activated its own input window on the click, so it is now the foreground
        // process and Windows accepts this documented activation request. Re-check the gesture
        // id one final time so an older worker cannot override a newer click.
        if let Some(activation) = &activation
            && activation.latest.load(Ordering::Acquire) != activation.id
        {
            if let Some(sig) = &restore_signal {
                sig.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
            }
            return ActivationResult::Superseded;
        }
        let requested = SetForegroundWindow(hwnd).as_bool();
        let mut activated = GetForegroundWindow() == hwnd;
        let fg_deadline = Instant::now() + Duration::from_millis(80);
        let mut spin = 0u32;
        while !activated && Instant::now() < fg_deadline {
            if spin < 8 {
                spin += 1;
                std::thread::yield_now();
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
            activated = GetForegroundWindow() == hwnd;
        }
        if let Some(sig) = &restore_signal {
            // Ensure the restored window's UI thread has processed `WM_WINDOWPOSCHANGED`,
            // `WM_SHOWWINDOW`, `WM_ACTIVATE`, and initial repaint messages, and wait for one
            // DWM composition pass BEFORE signaling the Genie overlay to retire (eliminates
            // the 1-frame invisible blink on Chromium/Electron/Firefox/GPU-composited apps).
            let _ = SendMessageTimeoutW(
                hwnd,
                WM_NULL,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                120,
                None,
            );
            let _ = DwmFlush();
            sig.store(RESTORE_SIGNAL_READY, Ordering::Release);
        }
        if let Some(trace) = trace {
            trace.record(format_args!(
                "activate hwnd={hwnd:?} target_pid={pid} target_tid={tid} previous_foreground={:?} minimized_before={minimized} SetForegroundWindow={requested} foreground_now={:?} minimized_now={} activated={activated}",
                activation.as_ref().and_then(|activation| activation.previous),
                GetForegroundWindow(),
                IsIconic(hwnd).as_bool(),
            ));
        }
        if activated {
            return ActivationResult::Activated;
        }
        if let Some(activation) = &activation {
            // Never leave keyboard focus on the invisible input window.
            activation.restore_if_owned();
        }
        ActivationResult::Failed
    }
}

fn launch_through_shell(
    exec: &str,
    args: &[String],
    trace: Option<DockLaunchTrace>,
) -> Result<(), PortError> {
    let wide_exec = to_wide_null(exec);
    let wide_args = (!args.is_empty()).then(|| to_wide_null(&shell_parameters(exec, args)));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // The caller can exit immediately after this call, without pumping a DDE conversation.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("open"),
        lpFile: PCWSTR(wide_exec.as_ptr()),
        lpParameters: wide_args
            .as_ref()
            .map_or(PCWSTR::null(), |v| PCWSTR(v.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    if let Some(trace) = trace {
        trace.record(format_args!(
            "method=ShellExecuteExW target={exec:?} argc={}",
            args.len()
        ));
    }
    // SAFETY: Both wide buffers are alive. The binding captures GetLastError if BOOL is false.
    let result = unsafe { ShellExecuteExW(&mut info) };
    let process = OwnedHandle(info.hProcess);
    if let Some(trace) = trace {
        // SAFETY: `process` owns the returned handle, when the Shell created a process.
        let pid = (!process.0.is_invalid())
            .then(|| unsafe { windows::Win32::System::Threading::GetProcessId(process.0) });
        let hinst = info.hInstApp.0 as isize;
        match &result {
            Ok(()) => trace.record(format_args!(
                "ShellExecuteExW return=TRUE hInstApp={hinst} child_pid={pid:?}"
            )),
            Err(err) => trace.record(format_args!(
                "ShellExecuteExW return=FALSE hInstApp={hinst} HRESULT=0x{:08X} error={err}",
                err.code().0
            )),
        }
    }
    result.map_err(|err| PortError::LaunchFailed {
        exec: exec.to_string(),
        message: format!("ShellExecuteExW: {err}"),
    })
}

/// Encodes the `dock.json` argument vector for Windows' argv parser.
fn shell_parameters(exec: &str, args: &[String]) -> String {
    let name = exec.rsplit(['\\', '/']).next().unwrap_or(exec);
    if name.eq_ignore_ascii_case("cmd.exe") || name.eq_ignore_ascii_case("cmd") {
        // cmd parses /C and /K as shell commands, not as a Windows argv vector.
        return args.join(" ");
    }
    let mut parameters = String::new();
    for (index, arg) in args.iter().enumerate() {
        if index != 0 {
            parameters.push(' ');
        }
        let quoted = arg.is_empty() || arg.contains([' ', '\t']);
        if quoted {
            parameters.push('"');
        }
        let mut slashes = 0;
        for ch in arg.chars() {
            if ch == '\\' {
                slashes += 1;
                continue;
            }
            let escapes = if ch == '"' { slashes + 1 } else { 0 };
            parameters.extend(std::iter::repeat_n('\\', slashes + escapes));
            parameters.push(ch);
            slashes = 0;
        }
        parameters.extend(std::iter::repeat_n(
            '\\',
            if quoted { slashes * 2 } else { slashes },
        ));
        if quoted {
            parameters.push('"');
        }
    }
    parameters
}

struct AsyncTrackerShared {
    wake: WakeEvent,
    latest: Mutex<Option<Vec<WindowInfo>>>,
    ready_pending: AtomicBool,
}

/// Offloads `EnumWindows`, `DwmGetWindowAttribute(DWMWA_CLOAKED)`, `OpenProcess`,
/// DWM visual refresh triggers, and taskbar re-hiding off the 120 Hz Dock UI thread.
///
/// Sleeps on a kernel `WakeEvent` at `0.00%` CPU in idle and coalesces window-churn bursts.
pub struct AsyncWindowTracker {
    shared: Arc<AsyncTrackerShared>,
    handle: Option<JoinHandle<()>>,
}

impl AsyncWindowTracker {
    pub fn start(
        dock_hwnd: HWND,
        capture_source: Option<CaptureSource>,
        taskbar_enforce: TaskbarEnforceHandle,
        initial_windows: Vec<WindowInfo>,
    ) -> Result<Self, PortError> {
        let wake = WakeEvent::new().map_err(|e| PortError::OsError {
            op: "CreateEventW(AsyncWindowTracker)",
            message: e.to_string(),
        })?;
        let shared = Arc::new(AsyncTrackerShared {
            wake,
            latest: Mutex::new(None),
            ready_pending: AtomicBool::new(false),
        });
        let worker_shared = Arc::clone(&shared);
        let dock_raw = dock_hwnd.0 as isize;
        let handle = std::thread::Builder::new()
            .name("mako-dock-winsync".into())
            .spawn(move || {
                window_sync_loop(
                    &worker_shared,
                    dock_raw,
                    capture_source,
                    taskbar_enforce,
                    initial_windows,
                )
            })
            .map_err(|e| PortError::OsError {
                op: "spawn(mako-dock-winsync)",
                message: e.to_string(),
            })?;
        Ok(Self {
            shared,
            handle: Some(handle),
        })
    }

    pub(crate) fn wake_handle_raw(&self) -> isize {
        self.shared.wake.handle().0 as isize
    }

    /// Consumes the latest changed window snapshot on the UI thread (clearing the coalescing flag
    /// BEFORE taking the slot so a concurrent publish never drops a wakeup).
    pub fn take_latest(&self) -> Option<Vec<WindowInfo>> {
        self.shared.ready_pending.store(false, Ordering::Release);
        self.shared.latest.lock().ok()?.take()
    }
}

impl Drop for AsyncWindowTracker {
    fn drop(&mut self) {
        // Defensive clear in case caller dropped tracker without prior hook drop.
        let my_handle = self.shared.wake.handle().0 as isize;
        let _ =
            HOOK_WAKE_HANDLE.compare_exchange(my_handle, 0, Ordering::AcqRel, Ordering::Acquire);
        HOOK_PENDING_FLAGS.fetch_or(FLAG_STOP, Ordering::Release);
        self.shared.wake.signal();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn window_sync_loop(
    shared: &AsyncTrackerShared,
    dock_raw: isize,
    capture_source: Option<CaptureSource>,
    taskbar_enforce: TaskbarEnforceHandle,
    initial_windows: Vec<WindowInfo>,
) {
    let mut exe_cache: HashMap<(usize, u32), String> = HashMap::with_capacity(64);
    let mut seen: HashSet<(usize, u32)> = HashSet::with_capacity(64);
    let mut last_published: Vec<WindowInfo> = initial_windows;

    loop {
        // Park at 0.00% CPU until `win_event_proc` or `Drop` signals the kernel event.
        // SAFETY: `shared.wake` remains alive for the full lifetime of this thread.
        unsafe {
            let _ = WaitForSingleObject(shared.wake.handle(), INFINITE);
        }
        let mut flags = HOOK_PENDING_FLAGS.swap(0, Ordering::AcqRel);
        if (flags & FLAG_STOP) != 0 {
            break;
        }
        if flags == 0 {
            continue;
        }

        // Interruptible debounce coalescing heavy window-open/move/title-churn bursts.
        let mut deadline = Instant::now()
            + if (flags & FLAG_STRUCTURAL) != 0 {
                STRUCTURAL_DEBOUNCE
            } else {
                NAMECHANGE_DEBOUNCE
            };
        loop {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            let wait_ms = rem.as_millis().clamp(1, 50) as u32;
            // SAFETY: Valid auto-reset event handle owned by `shared`.
            unsafe {
                let _ = WaitForSingleObject(shared.wake.handle(), wait_ms);
            }
            let more = HOOK_PENDING_FLAGS.swap(0, Ordering::AcqRel);
            if (more & FLAG_STOP) != 0 {
                return;
            }
            if more != 0 {
                let upgraded = (flags & FLAG_STRUCTURAL) == 0 && (more & FLAG_STRUCTURAL) != 0;
                flags |= more;
                if upgraded {
                    let shorter = Instant::now() + STRUCTURAL_DEBOUNCE;
                    if shorter < deadline {
                        deadline = shorter;
                    }
                }
            }
        }

        if (flags & FLAG_STRUCTURAL) != 0 {
            if let Some(ref src) = capture_source {
                src.request_visual_refresh();
            }
            taskbar_enforce.enforce_hidden_if_unfocused();
        }

        let Ok(windows) = list_windows_cached(&mut exe_cache, &mut seen) else {
            continue;
        };
        if windows == last_published {
            continue;
        }
        last_published.clone_from(&windows);
        if let Ok(mut slot) = shared.latest.lock() {
            *slot = Some(windows);
        } else {
            break;
        }
        if shared
            .ready_pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            let target = HWND(dock_raw as *mut c_void);
            // SAFETY: Posts coalesced lightweight notification to our Dock UI HWND.
            if unsafe { PostMessageW(Some(target), WM_APP_WINDOWS_READY, WPARAM(0), LPARAM(0)) }
                .is_err()
            {
                shared.ready_pending.store(false, Ordering::Release);
            }
        }
    }
}

/// RAII guard for out-of-context WinEvent hooks that wake `AsyncWindowTracker` lock-free.
pub struct WinEventHookGuard {
    hooks: Vec<HWINEVENTHOOK>,
}

impl WinEventHookGuard {
    /// Installs WinEvent hooks targeting `tracker`'s lock-free `WakeEvent`.
    ///
    /// Caller MUST drop `WinEventHookGuard` before dropping `AsyncWindowTracker` (both on UI thread).
    pub fn install_for_tracker(tracker: &AsyncWindowTracker) -> Self {
        HOOK_PENDING_FLAGS.store(0, Ordering::Release);
        HOOK_WAKE_HANDLE.store(tracker.wake_handle_raw(), Ordering::Release);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let ranges: &[(u32, u32)] = &[
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY),
            (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        ];

        let mut hooks = Vec::with_capacity(ranges.len());
        for &(min_ev, max_ev) in ranges {
            // SAFETY: Out-of-context WinEvent hook runs on the current UI message loop thread.
            let h =
                unsafe { SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags) };
            if !h.is_invalid() {
                hooks.push(h);
            }
        }
        Self { hooks }
    }
}

impl Drop for WinEventHookGuard {
    fn drop(&mut self) {
        // SAFETY: Clears static wake handle and unhooks all callbacks on the UI thread BEFORE
        // `AsyncWindowTracker::drop` closes the underlying `WakeEvent` HANDLE.
        HOOK_WAKE_HANDLE.store(0, Ordering::Release);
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
    // Only react to top-level window events (ignore noisy child widget events for ~0% idle CPU).
    let is_system_ev = event == EVENT_SYSTEM_FOREGROUND
        || event == EVENT_SYSTEM_MINIMIZESTART
        || event == EVENT_SYSTEM_MINIMIZEEND;
    if !is_system_ev && (id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.is_invalid()) {
        return;
    }

    // Ignore floating toolwindows/popups on CREATE/DESTROY/SHOW/HIDE/NAMECHANGE.
    // NEVER filter `is_system_ev` because Desktop (`WorkerW`) carries `WS_EX_TOOLWINDOW` on Win11.
    if !is_system_ev && !hwnd.is_invalid() {
        // SAFETY: Read-only extended style query on a WinEvent HWND.
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            return;
        }
    }

    let flag = if event == EVENT_OBJECT_NAMECHANGE {
        FLAG_NAMECHANGE
    } else {
        FLAG_STRUCTURAL
    };
    HOOK_PENDING_FLAGS.fetch_or(flag, Ordering::Release);
    let wake_raw = HOOK_WAKE_HANDLE.load(Ordering::Acquire);
    if wake_raw != 0 {
        // SAFETY: `WinEventHookGuard` is dropped before `AsyncWindowTracker` closes this HANDLE.
        unsafe {
            let _ = SetEvent(HANDLE(wake_raw as *mut c_void));
        }
    }
}

fn list_windows_cached(
    exe_cache: &mut HashMap<(usize, u32), String>,
    seen: &mut HashSet<(usize, u32)>,
) -> Result<Vec<WindowInfo>, PortError> {
    struct EnumState<'a> {
        fg: HWND,
        out: Vec<WindowInfo>,
        exe_cache: &'a mut HashMap<(usize, u32), String>,
        seen: &'a mut HashSet<(usize, u32)>,
    }

    seen.clear();
    // SAFETY: `GetForegroundWindow` is always safe to call.
    let fg = unsafe { GetForegroundWindow() };
    let mut state = EnumState {
        fg,
        out: Vec::with_capacity(32),
        exe_cache,
        seen,
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` points to `EnumState` living on the stack of `list_windows_cached`.
        let state = unsafe { &mut *(lparam.0 as *mut EnumState<'_>) };
        if let Some(info) = inspect_window_cached(hwnd, state.fg, state.exe_cache, state.seen) {
            state.out.push(info);
        }
        BOOL(1)
    }

    let ptr = (&mut state as *mut EnumState<'_>) as isize;
    // SAFETY: `enum_proc` only borrows `state` synchronously during `EnumWindows`.
    unsafe { EnumWindows(Some(enum_proc), LPARAM(ptr)) }.map_err(|e| PortError::OsError {
        op: "EnumWindows",
        message: e.to_string(),
    })?;

    // Evict closed/reused `(hwnd, pid)` entries so the cache never grows unbounded or collides.
    state.exe_cache.retain(|k, _| state.seen.contains(k));
    Ok(state.out)
}

fn inspect_window_cached(
    hwnd: HWND,
    foreground: HWND,
    exe_cache: &mut HashMap<(usize, u32), String>,
    seen: &mut HashSet<(usize, u32)>,
) -> Option<WindowInfo> {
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

    // Cheap style/class/owner queries BEFORE allocating `title_buf`, calling DWM ALPC, or `OpenProcess`.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    let is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;
    let is_app_window = (ex_style & WS_EX_APPWINDOW.0) != 0;
    let is_no_activate = (ex_style & WS_EX_NOACTIVATE.0) != 0;
    let frame_mask =
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0 | WS_SYSMENU.0;
    let is_bare_popup =
        (style & WS_POPUP.0) != 0 && (style & frame_mask) == 0 && (ex_style & WS_EX_TOPMOST.0) != 0;

    let mut class_buf = [0u16; 128];
    // SAFETY: Fixed stack buffer passed with its exact length.
    let cls_len = unsafe { GetClassNameW(hwnd, &mut class_buf) }.max(0) as usize;
    let class_name = String::from_utf16_lossy(&class_buf[..cls_len]);

    // Only treat a window as "owned" when its owner is actually visible.
    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }
        .is_ok_and(|owner| !owner.is_invalid() && unsafe { IsWindowVisible(owner) }.as_bool());

    if should_skip_before_expensive_queries(
        &class_name,
        is_app_window,
        is_tool_window,
        is_no_activate,
        is_bare_popup,
        has_owner,
    ) {
        return None;
    }

    let mut title_buf = vec![0u16; (title_len as usize) + 1];
    // SAFETY: Buffer length matches `title_buf.len()`.
    let copied = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
    if copied <= 0 {
        return None;
    }
    let title = String::from_utf16_lossy(&title_buf[..copied as usize]);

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
    let cache_key = (hwnd.0 as usize, pid);
    seen.insert(cache_key);
    let exe_path = if let Some(cached) = exe_cache.get(&cache_key) {
        cached.clone()
    } else {
        let queried = query_process_exe_path(pid).unwrap_or_default();
        if pid != 0 && !queried.is_empty() {
            exe_cache.insert(cache_key, queried.clone());
        }
        queried
    };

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
        is_tool_window,
        is_app_window,
        is_cloaked,
        has_owner,
        is_no_activate,
        is_bare_popup,
    })
}

fn query_process_exe_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Read-only limited query access; handle wrapped in RAII `OwnedHandle`.
    let handle =
        OwnedHandle(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut buf = [0u16; 512];
    let mut len = buf.len() as u32;
    // SAFETY: `buf` is valid for `len` UTF-16 code units.
    unsafe {
        QueryFullProcessImageNameW(
            handle.0,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

pub(crate) fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoring_a_minimized_window_is_complete_before_activation_returns() {
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassExW, SW_MINIMIZE,
            SW_SHOWNOACTIVATE, ShowWindow, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_POPUP,
        };
        use windows::core::w;

        unsafe extern "system" fn test_proc(
            hwnd: HWND,
            msg: u32,
            wparam: WPARAM,
            lparam: LPARAM,
        ) -> windows::Win32::Foundation::LRESULT {
            // SAFETY: Standard default processing for the no-activate test window.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        // SAFETY: Creates a no-activate test window so the check never steals the user's focus.
        unsafe {
            let hmodule = GetModuleHandleW(None).unwrap();
            let class = w!("MakoDockActivationTest");
            let _ = RegisterClassExW(&WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(test_proc),
                hInstance: hmodule.into(),
                lpszClassName: class,
                ..Default::default()
            });
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class,
                w!("activation test"),
                WS_POPUP,
                // Far outside every monitor so this visible test window cannot dirty the
                // desktop-capture tests running in parallel.
                -4000,
                -4000,
                120,
                80,
                None,
                None,
                Some(hmodule.into()),
                None,
            )
            .unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(hwnd, SW_MINIMIZE);
            assert!(IsIconic(hwnd).as_bool());
            // SAFETY: Read-only query; the no-activate restore must leave foreground alone.
            let foreground_before = GetForegroundWindow();
            assert!(
                restore_minimized(hwnd),
                "a minimized Dock target must be restored within the activation deadline"
            );
            assert!(
                !IsIconic(hwnd).as_bool(),
                "a minimized Dock target must be restored before activation returns"
            );
            assert_eq!(
                GetForegroundWindow(),
                foreground_before,
                "restoring a minimized target must not activate it"
            );
            let _ = DestroyWindow(hwnd);
        }
    }

    #[test]
    fn shell_parameters_round_trip_spaces_empty_arguments_quotes_and_backslashes() {
        use windows::Win32::Foundation::{HLOCAL, LocalFree};
        use windows::Win32::UI::Shell::CommandLineToArgvW;

        let expected = [
            "a file with spaces.txt",
            "",
            "contains\ta tab",
            r"C:\Program Files\Fixture\",
            r#"backslash\"quote"#,
        ];
        let args = expected.map(str::to_owned);
        let command = to_wide_null(&format!(
            "fixture.exe {}",
            shell_parameters("fixture.exe", &args),
        ));
        let mut count = 0;
        // SAFETY: `command` is NUL-terminated and `count` has valid storage.
        let argv = unsafe { CommandLineToArgvW(PCWSTR(command.as_ptr()), &mut count) };
        assert!(!argv.is_null());
        // SAFETY: Windows returned `count` NUL-terminated pointers in one owned allocation.
        let actual = unsafe {
            let actual: Vec<_> = std::slice::from_raw_parts(argv, count as usize)
                .iter()
                .skip(1)
                .map(|value| value.to_string().unwrap())
                .collect();
            let _ = LocalFree(Some(HLOCAL(argv.cast())));
            actual
        };
        assert_eq!(actual, expected);
    }

    #[test]
    fn short_circuit_preserves_ws_ex_appwindow_override_and_filters_popups() {
        // Ignored shell/popup classes are always filtered.
        assert!(should_skip_before_expensive_queries(
            "Shell_TrayWnd",
            true,
            false,
            false,
            false,
            false
        ));
        assert!(should_skip_before_expensive_queries(
            "Chrome_PopupWindow",
            true,
            false,
            false,
            false,
            false
        ));

        // WS_EX_APPWINDOW overrides toolwindow, no-activate, bare-popup, and visible owner.
        assert!(!should_skip_before_expensive_queries(
            "Chrome_WidgetWin_1",
            true,
            true,
            true,
            true,
            true
        ));

        // Without WS_EX_APPWINDOW, tool/owned/no-activate/bare-popup are skipped before DWM/OpenProcess.
        assert!(should_skip_before_expensive_queries(
            "Chrome_WidgetWin_1",
            false,
            true,
            false,
            false,
            false
        ));
        assert!(should_skip_before_expensive_queries(
            "Chrome_WidgetWin_1",
            false,
            false,
            true,
            false,
            false
        ));
        assert!(should_skip_before_expensive_queries(
            "Chrome_WidgetWin_1",
            false,
            false,
            false,
            true,
            false
        ));
        assert!(should_skip_before_expensive_queries(
            "Chrome_WidgetWin_1",
            false,
            false,
            false,
            false,
            true
        ));

        // Regular app window passes.
        assert!(!should_skip_before_expensive_queries(
            "Notepad", false, false, false, false, false
        ));
    }

    #[test]
    fn async_window_tracker_starts_and_stops_cleanly_at_idle() {
        let taskbar = crate::taskbar::TaskbarReplacementGuard::new();
        let tracker =
            AsyncWindowTracker::start(HWND::default(), None, taskbar.enforce_handle(), Vec::new())
                .expect("AsyncWindowTracker::start");
        assert!(tracker.take_latest().is_none());
        drop(tracker);
    }
}

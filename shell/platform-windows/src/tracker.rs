use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{Appearance, Language, SettingsPage, WindowId, WindowInfo, normalize_app_id};
use shell_ipc::{
    ActivityMessage, CalendarMessage, DockMessage, IpcError, IpcThemeMode, MediaMessage,
    SettingsMessage, default_activity_pipe_name, default_calendar_pipe_name,
    default_media_pipe_name, default_pipe_name, default_settings_pipe_name, once_it_listens,
    send_activity_message, send_calendar_message, send_dock_message, send_media_message,
    send_settings_message,
};
use shell_ports::{AppLauncher, PortError, WindowTracker};
use windows::Win32::Foundation::{
    CloseHandle, HANDLE, HWND, LPARAM, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmFlush, DwmGetWindowAttribute};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, INFINITE, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, EVENT_OBJECT_CLOAKED,
    EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE,
    EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZESTART, EnumWindows, GW_HWNDNEXT, GW_OWNER,
    GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetForegroundWindow, GetTopWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, OBJID_WINDOW,
    PostMessageW, SMTO_ABORTIFHUNG, SMTO_BLOCK,
    SW_SHOWNORMAL, SendMessageTimeoutW,
    SetForegroundWindow, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_NULL, WS_CAPTION, WS_CHILD, WS_EX_APPWINDOW,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use crate::DockLaunchTrace;
use crate::dock_capture::GlassCaptures;
use crate::dwm_capture::WakeEvent;
use crate::foreign_window::{Ask, Forward, ask_window, bring_window_forward};
use crate::front_pass::ask_for;
use crate::probe_dwm_visual::capture_log;
use crate::taskbar::TaskbarEnforceHandle;
use crate::window::FocusReturn;

/// Custom window message posted to the Dock HWND whenever `AsyncWindowTracker` publishes a fresh snapshot.
pub const WM_APP_WINDOWS_READY: u32 = 0x8000 + 10;
/// Posted when an external top-level window begins interactive drag/resize (`LPARAM = hwnd`).
pub const WM_APP_WINDOW_MOVESIZE_START: u32 = 0x8000 + 44;
/// Posted when an external top-level window finishes interactive drag/resize (`LPARAM = hwnd`).
pub const WM_APP_WINDOW_MOVESIZE_END: u32 = 0x8000 + 45;
/// Posted when an external top-level window shows, uncloaks, or restores (`LPARAM = hwnd`).
pub const WM_APP_WINDOW_SHOWN: u32 = 0x8000 + 58;

const FLAG_STRUCTURAL: u32 = 1 << 0;
const FLAG_NAMECHANGE: u32 = 1 << 1;
const FLAG_STOP: u32 = 1 << 2;
/// The set of visible windows or their Z-order may have changed, so the shared DWM visual behind
/// the Dock glass must be rebuilt. `EVENT_OBJECT_CREATE` alone never sets this: apps create many
/// hidden top-level windows while starting, and a window only matters once it is shown. Nor does
/// `EVENT_OBJECT_DESTROY`: a window that was on screen is hidden first, even when its process is
/// killed, and one already gone cannot be told from a control inside an app.
const FLAG_VISUAL: u32 = 1 << 3;
/// Explorer showed one of its taskbars again (on any display): hide it again at once, before
/// the pointer can use it. Its own flag because taskbars are tool windows, which the structural
/// path ignores.
const FLAG_TASKBAR: u32 = 1 << 4;

const STRUCTURAL_DEBOUNCE: Duration = Duration::from_millis(16);
const NAMECHANGE_DEBOUNCE: Duration = Duration::from_millis(45);

/// Lock-free WinEvent -> `AsyncWindowTracker` wakeup channel.
///
/// SAFETY INVARIANT: `WinEventHookGuard` MUST be dropped (`HOOK_WAKE_HANDLE.store(0)` +
/// `UnhookWinEvent`) on the UI thread BEFORE `AsyncWindowTracker::drop` closes the `WakeEvent`
/// `HANDLE`. Both live on the Dock UI thread and `DockApp` declares `win_hooks` before `window_sync`.
static HOOK_WAKE_HANDLE: AtomicIsize = AtomicIsize::new(0);
static HOOK_NOTIFY_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_PENDING_FLAGS: AtomicU32 = AtomicU32::new(0);

/// Mirrors `shell-core/src/policy.rs::IGNORED_CLASS_NAMES` so obviously ineligible shell/popup
/// windows are discarded BEFORE synchronous DWM ALPC (`DwmGetWindowAttribute`) and `OpenProcess`.
const IGNORED_CLASS_NAMES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "MakoDesktopWindow",
    "Windows.UI.Core.CoreWindow",
    "ApplicationManager_DesktopShellWindow",
    "XamlExplorerHostIslandWindow",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "EdgeUiInputTopWndClass",
    "NativeHWNDHost",
    "MakoShellDockWindow",
    "MakoShellMenuBarWindow",
    "MakoShellGlassPanel",
    "MakoDockInput",
    "MakoGlassMenu",
    "MakoDwmCaptureHost",
    "#32768",
    "DropDown",
    "SysShadow",
    "tooltips_class32",
    "MSCTFIME UI",
    "IME",
];

/// The class of Windows' own dialogs.
const DIALOG_CLASS: &str = "#32770";

/// Whether a window with an owner is only a part of it. An owner that does not show leaves its
/// window to stand for the app, but not its dialogs, which the Windows taskbar does not list either.
fn is_held_by_owner(class_name: &str, owner_visible: bool) -> bool {
    owner_visible || class_name == DIALOG_CLASS
}

/// Pure eligibility predicate used before expensive DWM / `OpenProcess` calls.
/// Preserves the `WS_EX_APPWINDOW` override from `shell-core/src/policy.rs:90-95`.
/// A topmost floating widget or Picture-in-Picture overlay: a desktop pet, a captionless topmost
/// popup with a resize border (Chrome/Edge/Firefox Video PiP), or a topmost overlay with neither
/// minimize nor maximize chrome (Document PiP). Browsers and Electron apps hide these from the
/// Windows taskbar through `ITaskbarList`, which only Explorer sees, so their styles are all the
/// Dock and Alt+Tab have to go on. Regular always-on-top app windows keep `WS_MINIMIZEBOX` or
/// `WS_MAXIMIZEBOX` and a caption, so they remain eligible.
pub(crate) fn is_floating_widget(style: u32, ex_style: u32) -> bool {
    if ex_style & WS_EX_TOPMOST.0 == 0 {
        return false;
    }
    let frame_mask =
        WS_CAPTION.0 | WS_THICKFRAME.0 | WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0 | WS_SYSMENU.0;
    let chrome_mask = WS_CAPTION.0 | WS_THICKFRAME.0 | WS_SYSMENU.0;
    let min_max_mask = WS_MINIMIZEBOX.0 | WS_MAXIMIZEBOX.0;
    let bare_popup = (style & WS_POPUP.0) != 0 && (style & frame_mask) == 0;
    let chromeless = (style & chrome_mask) == 0;
    let captionless_popup = (style & WS_POPUP.0) != 0 && (style & WS_CAPTION.0) != WS_CAPTION.0;
    // Not a dialog of a fixed size: the main window of an installer may be one, always on top.
    let non_minimizable_overlay =
        (style & min_max_mask) == 0 && (style & WS_THICKFRAME.0) != 0;
    bare_popup || chromeless || captionless_popup || non_minimizable_overlay
}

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

/// Lets whichever process ends up owning the launched or focused window take the foreground.
///
/// A press on a launching icon activates the Dock's input window (see `activates_on_press`), so
/// this process owns the foreground, the documented condition for passing it on. Granting it to
/// any process covers
/// targets the Shell reaches indirectly: single-instance apps that forward the request to an
/// already running copy, packaged apps started by the activation broker, and Finder over its
/// pipe. Windows revokes the grant at the user's next input, and nothing ever takes the
/// foreground back afterwards.
///
/// None of this holds for a key, which leaves the foreground with the app in use: what one opens
/// goes through `front_pass`.
pub(crate) fn grant_foreground_for_click() {
    // SAFETY: No pointers; fails harmlessly when this process no longer holds the right.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Launches a Dock item through the Shell on a detached STA worker so it cannot stall the Dock.
pub fn spawn_launch_app(
    exec: String,
    args: Vec<String>,
    trace: DockLaunchTrace,
    focus_return: FocusReturn,
) {
    grant_foreground_for_click();
    let worker = std::thread::Builder::new()
        .name("mako-dock-launch".into())
        .spawn(move || {
            let com = ComStaGuard::init();
            trace.record(format_args!(
                "CoInitializeEx HRESULT=0x{:08X}",
                com.status.0
            ));
            // Mako's own apps are pinned by file name alone and sit beside the Dock.
            let exec = crate::icons::companion_exe(&exec).unwrap_or(exec);
            if launch_through_shell(&exec, &args, Some(trace)).is_err() {
                focus_return.restore();
            }
        });
    if let Err(err) = worker {
        trace.record(format_args!("launch worker spawn failed: {err}"));
        focus_return.restore();
    }
}

/// Tells an open Finder something from the menu bar. With none open there is nobody to tell.
pub fn spawn_tell_finder(message: DockMessage) {
    grant_foreground_for_click();
    let _ = std::thread::Builder::new()
        .name("mako-dock-finder".into())
        .spawn(move || {
            let _ = send_dock_message(&default_pipe_name(), &message);
        });
}

/// Has an open Finder show something, or else opens `folder` in Explorer, for those who would
/// rather have it than a Finder started.
pub fn spawn_show_in_finder_or_explorer(message: DockMessage, folder: PathBuf) {
    grant_foreground_for_click();
    let _ = std::thread::Builder::new()
        .name("mako-dock-finder".into())
        .spawn(move || {
            if send_dock_message(&default_pipe_name(), &message).is_err() {
                crate::default_apps::open_folder_in_explorer(&folder);
            }
        });
}

/// Runs the sequence of a click on Finder or of `Win+E` (focus the open window, `message` +
/// `ThemeChanged` over IPC, or launch `mako-finder.exe`) on a detached worker thread with zero
/// UI-thread stall.
pub fn spawn_open_or_launch_finder(
    message: DockMessage,
    ipc_mode: IpcThemeMode,
    resolved_exec: String,
    args: Vec<String>,
    trace: DockLaunchTrace,
    existing_window: Option<WindowId>,
    focus_return: FocusReturn,
) {
    let asked = ask_for("mako-finder");
    let worker = std::thread::Builder::new()
        .name("mako-dock-launch".into())
        .spawn(move || {
            if let Some(existing) = existing_window {
                activate_window(existing, Some(trace));
            }
            let pipe = default_pipe_name();
            let open = send_dock_message(&pipe, &message);
            trace.record(format_args!("Finder IPC open result={open:?}"));
            if open.is_ok() {
                let theme = send_dock_message(&pipe, &DockMessage::ThemeChanged { mode: ipc_mode });
                trace.record(format_args!("Finder IPC ThemeChanged result={theme:?}"));
                return;
            }
            let com = ComStaGuard::init();
            trace.record(format_args!(
                "CoInitializeEx HRESULT=0x{:08X}",
                com.status.0
            ));
            asked.over(existing_window).await_window();
            if launch_through_shell(&resolved_exec, &args, Some(trace)).is_err() {
                focus_return.restore();
            }
        });
    if let Err(err) = worker {
        trace.record(format_args!("Finder worker spawn failed: {err}"));
        focus_return.restore();
    }
}

/// How long an app that was just started has to listen on its pipe.
const STARTS_WITHIN: Duration = Duration::from_secs(3);

/// Opens Mako Settings from the Dock menu: brings the running instance forward over its pipe,
/// or launches `mako-settings.exe` from the Dock's own folder. Runs on a detached worker.
pub fn spawn_open_settings() {
    spawn_open_settings_message(SettingsMessage::Focus);
}

/// Opens Mako Settings directly on `page` (deep-linking via IPC if already open, or launching
/// `mako-settings.exe` and delivering `ShowPage` once its pipe comes up).
pub fn spawn_open_settings_page(page: SettingsPage) {
    spawn_open_settings_message(SettingsMessage::ShowPage { page });
}

fn spawn_open_settings_message(message: SettingsMessage) {
    grant_foreground_for_click();
    let _ = std::thread::Builder::new()
        .name("mako-dock-settings".into())
        .spawn(move || {
            let pipe = default_settings_pipe_name();
            if send_settings_message(&pipe, &message).is_ok() {
                return;
            }
            let Some(exe) = std::env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("mako-settings.exe"))
                .filter(|exe| exe.is_file())
            else {
                return;
            };
            let _com = ComStaGuard::init();
            let _ = launch_through_shell(&exe.to_string_lossy(), &[], None);
            if message == SettingsMessage::Focus {
                return;
            }
            // A freshly launched Settings opens on Appearance: tell it which page to show.
            let _ = once_it_listens(STARTS_WITHIN, || send_settings_message(&pipe, &message));
        });
}

static SETTINGS_NOTE: Mutex<AppearanceNote> = Mutex::new(AppearanceNote::NONE);

/// Tells an open Settings window that the Dock changed the appearance itself. Coalesces rapid
/// changes onto a single latest-value worker (like Activity, Calendar, and Finder).
pub fn spawn_notify_settings(appearance: Appearance) {
    tell_appearance(&SETTINGS_NOTE, "mako-dock-settings", appearance, |appearance| {
        send_settings_message(
            &default_settings_pipe_name(),
            &SettingsMessage::AppearanceChanged { appearance },
        )
    });
}

/// Fire and forget: with no Settings running there is nobody to tell.
pub fn spawn_tell_settings(message: SettingsMessage) {
    let _ = std::thread::Builder::new()
        .name("mako-dock-settings".into())
        .spawn(move || {
            let _ = send_settings_message(&default_settings_pipe_name(), &message);
        });
}

/// Opens Mako Calendar: hands `message` to the running instance over its pipe (which brings
/// it forward), or launches `mako-calendar.exe` from the Dock's own folder and hands it over
/// once the new instance listens. Runs on a detached worker.
pub fn spawn_open_calendar(message: CalendarMessage) {
    grant_foreground_for_click();
    let _ = std::thread::Builder::new()
        .name("mako-dock-calendar".into())
        .spawn(move || {
            let pipe = default_calendar_pipe_name();
            if send_calendar_message(&pipe, &message).is_ok() {
                return;
            }
            let Some(exe) = std::env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("mako-calendar.exe"))
                .filter(|exe| exe.is_file())
            else {
                return;
            };
            let _com = ComStaGuard::init();
            let _ = launch_through_shell(&exe.to_string_lossy(), &[], None);
            if message == CalendarMessage::Focus {
                return;
            }
            // A new instance opens on today: tell it what to show.
            let _ = once_it_listens(STARTS_WITHIN, || send_calendar_message(&pipe, &message));
        });
}

/// The language Finder has not been told yet.
static FINDER_LANGUAGE: Mutex<Option<Language>> = Mutex::new(None);

/// Tells an open Finder window which language Mako speaks now. With no Finder running there is
/// nobody to tell: it reads the language as it starts.
pub fn spawn_notify_finder_language(language: Language) {
    /// One teller at a time, so that Finder always ends on the last language.
    static TELLING: Mutex<()> = Mutex::new(());
    *FINDER_LANGUAGE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(language);
    let _ = std::thread::Builder::new()
        .name("mako-dock-finder".into())
        .spawn(|| {
            let _telling = TELLING
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(language) = FINDER_LANGUAGE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
            else {
                return;
            };
            let message = DockMessage::LanguageChanged { language };
            let _ = send_dock_message(&default_pipe_name(), &message);
        });
}

/// Opens Mako Activity Monitor: forwards `message` to the running instance over its pipe
/// (bringing it forward), or launches `mako-activity.exe` from the Dock's own folder.
pub fn spawn_open_activity(message: ActivityMessage) {
    let asked = ask_for("mako-activity");
    let _ = std::thread::Builder::new()
        .name("mako-dock-activity".into())
        .spawn(move || {
            let pipe = default_activity_pipe_name();
            if send_activity_message(&pipe, &message).is_ok() {
                return;
            }
            let Some(exe) = std::env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("mako-activity.exe"))
                .filter(|exe| exe.is_file())
            else {
                return;
            };
            let _com = ComStaGuard::init();
            asked.await_window();
            let _ = launch_through_shell(&exe.to_string_lossy(), &[], None);
            if message == ActivityMessage::Focus {
                return;
            }
            let _ = once_it_listens(STARTS_WITHIN, || send_activity_message(&pipe, &message));
        });
}

/// Opens Mako Media: forwards `message` to the running instance over its pipe
/// (bringing it forward), or launches `mako-media.exe` from the Dock's own folder.
pub fn spawn_open_media(message: MediaMessage) {
    grant_foreground_for_click();
    let _ = std::thread::Builder::new()
        .name("mako-dock-media".into())
        .spawn(move || {
            let pipe = default_media_pipe_name();
            if send_media_message(&pipe, &message).is_ok() {
                return;
            }
            let Some(exe) = std::env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("mako-media.exe"))
                .filter(|exe| exe.is_file())
            else {
                return;
            };
            let _com = ComStaGuard::init();
            let _ = launch_through_shell(&exe.to_string_lossy(), &[], None);
            if message == MediaMessage::Focus {
                return;
            }
            let _ = once_it_listens(STARTS_WITHIN, || send_media_message(&pipe, &message));
        });
}

/// Opens Mako Calculator: forwards `message` to the running instance over its pipe
/// (bringing it forward), or launches `mako-calculator.exe` from the Dock's own folder.
pub fn spawn_open_calculator(message: shell_ipc::CalculatorMessage) {
    grant_foreground_for_click();
    let _ = std::thread::Builder::new()
        .name("mako-dock-calculator".into())
        .spawn(move || {
            let pipe = shell_ipc::default_calculator_pipe_name();
            if shell_ipc::send_calculator_message(&pipe, &message).is_ok() {
                return;
            }
            let Some(exe) = std::env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("mako-calculator.exe"))
                .filter(|exe| exe.is_file())
            else {
                return;
            };
            let _com = ComStaGuard::init();
            let _ = launch_through_shell(&exe.to_string_lossy(), &[], None);
            if message == shell_ipc::CalculatorMessage::Focus {
                return;
            }
            let _ = once_it_listens(STARTS_WITHIN, || {
                shell_ipc::send_calculator_message(&pipe, &message)
            });
        });
}

/// Opens Mako Notes: forwards `message` to the running instance over its pipe, or launches
/// `mako-notes.exe` next to the calling executable and delivers `message` once listening.
pub fn spawn_open_notes(message: shell_ipc::NotesMessage) {
    grant_foreground_for_click();
    let _ = std::thread::Builder::new()
        .name("mako-open-notes".into())
        .spawn(move || {
            let pipe = shell_ipc::default_notes_pipe_name();
            if shell_ipc::send_notes_message(&pipe, &message).is_ok() {
                return;
            }
            let Some(exe) = std::env::current_exe()
                .ok()
                .map(|exe| exe.with_file_name("mako-notes.exe"))
                .filter(|exe| exe.is_file())
            else {
                return;
            };
            let _com = ComStaGuard::init();
            let _ = launch_through_shell(&exe.to_string_lossy(), &[], None);
            if message == shell_ipc::NotesMessage::Focus {
                return;
            }
            let _ = once_it_listens(STARTS_WITHIN, || {
                shell_ipc::send_notes_message(&pipe, &message)
            });
        });
}

static CALCULATOR_NOTE: Mutex<AppearanceNote> = Mutex::new(AppearanceNote::NONE);

/// Tells an open Mako Calculator window that the appearance (theme, accent, glass, language) changed.
pub fn spawn_notify_calculator(appearance: Appearance) {
    tell_appearance(
        &CALCULATOR_NOTE,
        "mako-dock-calculator",
        appearance,
        |appearance| {
            let message = shell_ipc::CalculatorMessage::AppearanceChanged { appearance };
            shell_ipc::send_calculator_message(&shell_ipc::default_calculator_pipe_name(), &message)
        },
    );
}

/// The appearance Mako Media has not been told yet, and whether a worker is telling it.
static MEDIA_NOTE: Mutex<AppearanceNote> = Mutex::new(AppearanceNote::NONE);

/// Tells an open Mako Media window that the appearance (theme, accent, glass, language) changed.
pub fn spawn_notify_media(appearance: Appearance) {
    tell_appearance(&MEDIA_NOTE, "mako-dock-media", appearance, |appearance| {
        let message = MediaMessage::AppearanceChanged { appearance };
        send_media_message(&default_media_pipe_name(), &message)
    });
}

/// The appearance Activity Monitor has not been told yet, and whether a worker is telling it.
static ACTIVITY_NOTE: Mutex<AppearanceNote> = Mutex::new(AppearanceNote::NONE);

/// Tells an open Activity Monitor window that the appearance changed.
pub fn spawn_notify_activity(appearance: Appearance) {
    tell_appearance(
        &ACTIVITY_NOTE,
        "mako-dock-activity",
        appearance,
        |appearance| {
            let message = ActivityMessage::AppearanceChanged { appearance };
            send_activity_message(&default_activity_pipe_name(), &message)
        },
    );
}

/// The appearance the Calendar has not been told yet, and whether a worker is telling it.
static CALENDAR_NOTE: Mutex<AppearanceNote> = Mutex::new(AppearanceNote::NONE);
static NOTES_NOTE: Mutex<AppearanceNote> = Mutex::new(AppearanceNote::NONE);

/// The same for Finder.
static FINDER_NOTE: Mutex<AppearanceNote> = Mutex::new(AppearanceNote::NONE);

struct AppearanceNote {
    pending: Option<Appearance>,
    telling: bool,
}

impl AppearanceNote {
    const NONE: Self = Self {
        pending: None,
        telling: false,
    };

    /// Leaves `appearance` to be told. Returns whether a worker has to be started for it.
    fn leave(&mut self, appearance: Appearance) -> bool {
        self.pending = Some(appearance);
        !std::mem::replace(&mut self.telling, true)
    }

    /// The next appearance for the worker to tell; `None` ends the worker.
    fn take(&mut self) -> Option<Appearance> {
        let next = self.pending.take();
        self.telling = next.is_some();
        next
    }
}

/// Tells an open Calendar window that the appearance changed. With no Calendar running there is
/// nobody to tell.
pub fn spawn_notify_calendar(appearance: Appearance) {
    tell_appearance(
        &CALENDAR_NOTE,
        "mako-dock-calendar",
        appearance,
        |appearance| {
            let message = CalendarMessage::AppearanceChanged { appearance };
            send_calendar_message(&default_calendar_pipe_name(), &message)
        },
    );
}

/// Tells an open Mako Notes window that the appearance (theme, accent, glass, language) changed.
pub fn spawn_notify_notes(appearance: Appearance) {
    tell_appearance(
        &NOTES_NOTE,
        "mako-dock-notes",
        appearance,
        |appearance| {
            let message = shell_ipc::NotesMessage::AppearanceChanged { appearance };
            shell_ipc::send_notes_message(&shell_ipc::default_notes_pipe_name(), &message)
        },
    );
}

/// Tells Finder that the appearance changed. With no Finder running there is nobody to tell.
pub fn spawn_notify_finder(appearance: Appearance) {
    tell_appearance(&FINDER_NOTE, "mako-dock-ipc-tx", appearance, |appearance| {
        let message = DockMessage::AppearanceChanged { appearance };
        send_dock_message(&default_pipe_name(), &message).map(|_| ())
    });
}

/// A slider dragged in Settings changes the appearance many times a second: one worker tells
/// them in order and skips to the newest, so the window told always ends on the last one.
fn tell_appearance(
    note: &'static Mutex<AppearanceNote>,
    worker: &str,
    appearance: Appearance,
    send: impl Fn(Appearance) -> Result<(), IpcError> + Send + 'static,
) {
    let note = move || {
        note.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if !note().leave(appearance) {
        return;
    }
    let worker = std::thread::Builder::new()
        .name(worker.into())
        .spawn(move || {
            loop {
                let Some(appearance) = note().take() else {
                    return;
                };
                let _ = send(appearance);
            }
        });
    if worker.is_err() {
        note().telling = false;
    }
}

/// Handoff states shared between `activate_window` and the `WindowAnimator` Genie restore.
pub(crate) const RESTORE_SIGNAL_PENDING: u8 = 0;
pub(crate) const RESTORE_SIGNAL_READY: u8 = 1;
pub(crate) const RESTORE_SIGNAL_ABORTED: u8 = 2;

/// Win32 implementation of `WindowTracker` and `AppLauncher`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32WindowTracker;

impl Win32WindowTracker {
    /// Dock click on a running app that is not the active one: brings its window forward. The
    /// window calls run on a worker, so a hung target can never stall the Dock's message loop.
    pub fn focus_from_dock(&self, id: WindowId, trace: DockLaunchTrace) {
        grant_foreground_for_click();
        let worker = std::thread::Builder::new()
            .name("mako-dock-activate".into())
            .spawn(move || {
                activate_window(id, Some(trace));
            });
        if let Err(err) = worker {
            worker_failed(id, trace, &err);
        }
    }

    /// Activates `id` asynchronously without ever minimizing it (used by the `Alt+Tab` Window
    /// Switcher when committing a chosen app).
    pub fn activate_from_switcher(&self, id: WindowId, trace: DockLaunchTrace) {
        grant_foreground_for_click();
        let worker = std::thread::Builder::new()
            .name("mako-switcher-activate".into())
            .spawn(move || {
                activate_window(id, Some(trace));
            });
        if let Err(err) = worker {
            worker_failed(id, trace, &err);
        }
    }

    /// Dock click on a minimized app whose Genie restore is playing: restores and activates it
    /// on a worker, then tells the animation whether the real window is up (`READY`) or not.
    pub(crate) fn focus_from_dock_with_signal(
        &self,
        id: WindowId,
        trace: DockLaunchTrace,
        restore_signal: Arc<AtomicU8>,
    ) {
        grant_foreground_for_click();
        let signal = Arc::clone(&restore_signal);
        let worker = std::thread::Builder::new()
            .name("mako-dock-activate".into())
            .spawn(move || {
                let activated = activate_window(id, Some(trace));
                capture_log(&format!(
                    "genie: restore hwnd={:#x} activated={activated}",
                    id.0
                ));
                if !activated {
                    signal.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
                    return;
                }
                // Let the restored app handle its show/activate messages and paint, and wait one
                // DWM composition pass, before the Genie overlay retires: no one-frame blink.
                let hwnd = HWND(id.0 as *mut c_void);
                // SAFETY: Bounded, hang-aware no-op round trip and a compositor sync.
                unsafe {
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
                }
                signal.store(RESTORE_SIGNAL_READY, Ordering::Release);
            });
        if let Err(err) = worker {
            worker_failed(id, trace, &err);
            restore_signal.store(RESTORE_SIGNAL_ABORTED, Ordering::Release);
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

    /// Never waits on the app, so that one that hangs cannot stall the Dock.
    pub fn minimize_window_async(&self, id: WindowId) {
        minimize_window(id, None);
    }
}

impl WindowTracker for Win32WindowTracker {
    fn list_windows(&self) -> Result<Vec<WindowInfo>, PortError> {
        let mut cache = HashMap::new();
        let mut seen = HashSet::new();
        list_windows_cached(&mut cache, &mut seen)
    }

    fn focus_or_toggle(&self, id: WindowId) -> Result<(), PortError> {
        if is_active_window(id) {
            minimize_window(id, None);
            return Ok(());
        }
        if activate_window(id, None) {
            Ok(())
        } else {
            Err(PortError::OsError {
                op: "SetForegroundWindow",
                message: "target did not become foreground".to_string(),
            })
        }
    }

    fn close_window(&self, id: WindowId) -> Result<(), PortError> {
        ask_window(id, Ask::Close).map_err(|refused| PortError::OsError {
            op: "PostMessageW(WM_CLOSE)",
            message: refused.to_string(),
        })
    }
}

impl AppLauncher for Win32WindowTracker {
    fn launch(&self, exec: &str, args: &[String]) -> Result<(), PortError> {
        launch_through_shell(exec, args, None)
    }
}

/// True when `id` is the foreground window and not minimized. A press on that app's icon does
/// not activate the Dock, so at click time the foreground is still the app itself.
pub fn is_active_window(id: WindowId) -> bool {
    let hwnd = HWND(id.0 as *mut c_void);
    // SAFETY: Read-only window state queries.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return false;
        }
        let foreground = GetForegroundWindow();
        if foreground == hwnd {
            return true;
        }
        // When the Dock itself (or nothing) holds the keyboard, the app the user sees in front
        // is the active one: a click on its icon must minimize it, not just re-focus it.
        let mut fg_pid = 0u32;
        let _ = GetWindowThreadProcessId(foreground, Some(&mut fg_pid));
        if foreground.is_invalid() || fg_pid == std::process::id() {
            return front_app_window() == Some(hwnd);
        }
        false
    }
}

/// Who has the keyboard while a popup of Mako's closes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Front {
    /// Mako: that popup, or what it was parked on.
    Popup,
    /// The Dock: one of its icons was pressed, and what the click opens takes it from there.
    Dock,
    /// An app, which took it from the popup.
    App,
    /// No window, for a moment.
    Nobody,
}

impl Front {
    pub(crate) fn now() -> Self {
        // SAFETY: Read-only window queries.
        unsafe {
            let front = GetForegroundWindow();
            let mut pid = 0u32;
            GetWindowThreadProcessId(front, Some(&raw mut pid));
            Self::of(
                !front.is_invalid(),
                pid == std::process::id(),
                crate::launcher::docks::is_docks_own(front),
            )
        }
    }

    fn of(any: bool, own: bool, dock: bool) -> Self {
        match (any, own, dock) {
            (false, ..) => Self::Nobody,
            (true, false, _) => Self::App,
            (true, true, true) => Self::Dock,
            (true, true, false) => Self::Popup,
        }
    }

    /// Whether a popup may still keep the keyboard in Mako for the next one: only its own, never
    /// taken back from the app a click has just brought forward.
    pub(crate) fn can_be_parked(self) -> bool {
        self == Self::Popup
    }

    /// Whether the app the popup opened over gets the keyboard back: not from an app picked
    /// meanwhile, nor from the Dock, which is about to open one.
    pub(crate) fn can_be_handed_back(self) -> bool {
        matches!(self, Self::Popup | Self::Nobody)
    }
}

/// `window`, or the app behind it when it is one of Mako's own, which is the one to give the
/// keyboard back to.
pub(crate) fn app_to_return_to(window: HWND) -> Option<HWND> {
    let mut pid = 0u32;
    // SAFETY: Read-only query; a stale HWND leaves `pid` at 0.
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut pid)) };
    if pid == std::process::id() {
        front_app_window()
    } else {
        Some(window).filter(|window| !window.is_invalid())
    }
}

/// The frontmost ordinary app window: visible, not minimized, not topmost, not a tool window,
/// not cloaked and not one of the shell's own windows.
fn front_app_window() -> Option<HWND> {
    let own = std::process::id();
    // SAFETY: Read-only z-order walk over top-level windows.
    unsafe {
        let mut next = GetTopWindow(None).ok();
        for _ in 0..1024 {
            let hwnd = next?;
            if hwnd.is_invalid() {
                return None;
            }
            next = GetWindow(hwnd, GW_HWNDNEXT).ok();
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                continue;
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex & (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
                continue;
            }
            let mut pid = 0u32;
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == own || is_cloaked(hwnd) {
                continue;
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err()
                || rect.right - rect.left < 2
                || rect.bottom - rect.top < 2
            {
                continue;
            }
            return Some(hwnd);
        }
        None
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: `DWMWA_CLOAKED` writes one u32 into `cloaked`.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            std::mem::size_of::<u32>() as u32,
        )
    }
    .is_ok()
        && cloaked != 0
}

fn minimize_window(id: WindowId, trace: Option<DockLaunchTrace>) {
    let asked = ask_window(id, Ask::Minimize);
    if let Some(trace) = trace {
        trace.record(format_args!("minimize hwnd={:#x} asked={asked:?}", id.0));
    }
}

/// The worker that brings `id` forward could not start: the click did nothing, and says why.
fn worker_failed(id: WindowId, trace: DockLaunchTrace, err: &std::io::Error) {
    trace.record(format_args!("activation worker spawn failed: {err}"));
    capture_log(&format!("activate hwnd={:#x}: no worker: {err}", id.0));
}

/// Gives `hwnd`, a window of this thread, the keyboard when Windows refused it: for that moment
/// this thread shares the input of the app in front, as an app may pass its own foreground on.
/// Not with one that hangs, as this thread would wait on it.
pub(crate) fn take_foreground(hwnd: HWND) {
    // SAFETY: Window queries, and an attachment undone before returning.
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() || IsHungAppWindow(front).as_bool() {
            return;
        }
        let (here, there) = (GetCurrentThreadId(), GetWindowThreadProcessId(front, None));
        if there == 0 || there == here || !AttachThreadInput(here, there, true).as_bool() {
            return;
        }
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = AttachThreadInput(here, there, false);
    }
}

/// Restores `id` if minimized and brings it to the foreground. Works both when the shell already
/// owns the foreground (Dock click) and when triggered from a non-activating overlay such as the
/// Liquid Glass `Alt+Tab` Window Switcher. `false` when the window did not come up.
pub(crate) fn activate_window(id: WindowId, trace: Option<DockLaunchTrace>) -> bool {
    let forward = bring_window_forward(id);
    if let Some(trace) = trace {
        match forward {
            Some(forward) => trace.record(format_args!("activate hwnd={:#x} {forward}", id.0)),
            None => trace.record(format_args!("activate hwnd={:#x}: no longer exists", id.0)),
        }
    }
    forward.is_some_and(Forward::worked)
}

fn launch_through_shell(
    exec: &str,
    args: &[String],
    trace: Option<DockLaunchTrace>,
) -> Result<(), PortError> {
    if crate::elevation::is_elevated() {
        if let Some(trace) = trace {
            trace.record(format_args!("method=Explorer target={exec:?} argc={}", args.len()));
        }
        return crate::elevation::open_as_user(exec, &shell_parameters(exec, args)).map_err(
            |err| PortError::LaunchFailed {
                exec: exec.to_string(),
                message: format!("through Explorer: {err}"),
            },
        );
    }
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
    result.map_err(|err| {
        capture_log(&format!("launch {exec:?} failed: {err}"));
        PortError::LaunchFailed {
            exec: exec.to_string(),
            message: format!("ShellExecuteExW: {err}"),
        }
    })
}

/// Encodes the `dock.json` argument vector for Windows' argv parser.
pub(crate) fn shell_parameters(exec: &str, args: &[String]) -> String {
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
        captures: GlassCaptures,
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
                    &captures,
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
            // Dropped on the Dock's thread: it keeps answering what is sent to the Dock.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            let _ = crate::msg_wait::join_answering_messages(handle, deadline);
        }
    }
}

/// How long after a window came forward, opened or closed the glass has what is behind it put
/// together once more. It keeps the windows in the order it finds them, and the first time that
/// is while the switch is still under way: an app brought forward over another could stay behind
/// it in the glass until the next switch.
const WINDOWS_AT_REST: Duration = Duration::from_millis(600);

fn window_sync_loop(
    shared: &AsyncTrackerShared,
    dock_raw: isize,
    captures: &GlassCaptures,
    taskbar_enforce: TaskbarEnforceHandle,
    initial_windows: Vec<WindowInfo>,
) {
    let mut exe_cache: HashMap<(usize, u32), String> = HashMap::with_capacity(64);
    let mut seen: HashSet<(usize, u32)> = HashSet::with_capacity(64);
    let mut last_published: Vec<WindowInfo> = initial_windows;
    let mut look_again_at: Option<Instant> = None;

    loop {
        // Park at 0.00% CPU until `win_event_proc` or `Drop` signals the kernel event, or until
        // the windows have had the time to come to rest after the last change.
        let wait = look_again_at.map_or(INFINITE, |at| {
            at.saturating_duration_since(Instant::now()).as_millis() as u32 + 1
        });
        // SAFETY: `shared.wake` remains alive for the full lifetime of this thread.
        unsafe {
            let _ = WaitForSingleObject(shared.wake.handle(), wait);
        }
        if look_again_at.is_some_and(|at| Instant::now() >= at) {
            look_again_at = None;
            captures.request_visual_refresh();
        }
        let mut flags = HOOK_PENDING_FLAGS.swap(0, Ordering::AcqRel);
        if (flags & FLAG_STOP) != 0 {
            break;
        }
        if flags == 0 {
            continue;
        }
        // Re-hide a re-shown Windows taskbar immediately before the 16 ms structural debounce so
        // it never flashes or lingers above the Mako Dock.
        if (flags & FLAG_TASKBAR) != 0 {
            taskbar_enforce.enforce_hidden_if_unfocused();
        }

        // Interruptible debounce coalescing heavy window-open/move/title-churn bursts.
        let mut deadline = Instant::now()
            + if (flags & (FLAG_STRUCTURAL | FLAG_TASKBAR)) != 0 {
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

        if (flags & FLAG_VISUAL) != 0 {
            captures.request_visual_refresh();
            look_again_at = Some(Instant::now() + WINDOWS_AT_REST);
        }
        if (flags & (FLAG_STRUCTURAL | FLAG_TASKBAR)) != 0 {
            taskbar_enforce.enforce_hidden_if_unfocused();
        }
        if (flags & (FLAG_STRUCTURAL | FLAG_NAMECHANGE)) == 0 {
            // Only a taskbar came back: the windows the Dock lists did not change.
            continue;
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

/// The WinEvents the tracker hears, as ranges.
const HEARD: &[(u32, u32)] = &[
    (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
    (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
    (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
    (EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY),
    (EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE),
    (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
    // A cloaked window stays on the screen's books, so nothing else tells of one coming back.
    (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
];

/// RAII guard for out-of-context WinEvent hooks that wake `AsyncWindowTracker` lock-free.
pub struct WinEventHookGuard {
    hooks: Vec<HWINEVENTHOOK>,
}

impl WinEventHookGuard {
    /// Installs WinEvent hooks targeting `tracker`'s lock-free `WakeEvent` and posting
    /// move/size drag lifecycle notifications to `notify_hwnd`.
    ///
    /// Caller MUST drop `WinEventHookGuard` before dropping `AsyncWindowTracker` (both on UI thread).
    pub fn install_for_tracker(tracker: &AsyncWindowTracker, notify_hwnd: HWND) -> Self {
        HOOK_PENDING_FLAGS.store(0, Ordering::Release);
        HOOK_WAKE_HANDLE.store(tracker.wake_handle_raw(), Ordering::Release);
        HOOK_NOTIFY_HWND.store(notify_hwnd.0 as isize, Ordering::Release);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let mut hooks = Vec::with_capacity(HEARD.len());
        for &(min_ev, max_ev) in HEARD {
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
        HOOK_NOTIFY_HWND.store(0, Ordering::Release);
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

    // Track user window drag/resize sessions, so a window released under the top menu bar can
    // glide down below it.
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
    // Controls and panes inside an app come and go all the time, and change neither what the Dock
    // lists nor the windows behind the glass.
    if !is_system_ev && is_child_window(hwnd) {
        return;
    }
    // An app's new window may open in the middle of its display (`window_rules`).
    if !is_system_ev {
        crate::window_rules::heard(event, hwnd);
        crate::site_apps::heard(event, hwnd);
    }
    // Filter background `EVENT_OBJECT_NAMECHANGE` noise (browser tabs, terminals, media players)
    // to only wake on the active foreground window's title change.
    if event == EVENT_OBJECT_NAMECHANGE && unsafe { GetForegroundWindow() } != hwnd {
        return;
    }

    // Ignore floating toolwindows/popups on CREATE/DESTROY/SHOW/HIDE/NAMECHANGE.
    // NEVER filter `is_system_ev` because Desktop (`WorkerW`) carries `WS_EX_TOOLWINDOW` on Win11.
    let mut flag = event_flags(event);
    if event == EVENT_SYSTEM_FOREGROUND && is_taskbar(hwnd) {
        flag |= FLAG_TASKBAR;
    }
    if !is_system_ev && !hwnd.is_invalid() {
        // SAFETY: Read-only extended style query on a WinEvent HWND.
        let ex_style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 && (ex_style & WS_EX_APPWINDOW.0) == 0 {
            if event != EVENT_OBJECT_SHOW || !is_taskbar(hwnd) {
                return;
            }
            // A taskbar (a tool window) came back on some display.
            flag = FLAG_TASKBAR;
        }
    }

    if notifies_window_shown(event, flag) {
        // SAFETY: Lightweight notification carrying only the shown/restored top-level HWND.
        let _ = unsafe {
            PostMessageW(
                Some(target),
                WM_APP_WINDOW_SHOWN,
                WPARAM(0),
                LPARAM(hwnd.0 as isize),
            )
        };
    }

    HOOK_PENDING_FLAGS.fetch_or(flag, Ordering::Release);
    let wake_raw = HOOK_WAKE_HANDLE.load(Ordering::Acquire);
    if wake_raw != 0 {
        // SAFETY: `WinEventHookGuard` is dropped before `AsyncWindowTracker` closes this HANDLE.
        unsafe {
            let _ = SetEvent(HANDLE(wake_raw as *mut c_void));
        }
    }
}

/// A window inside another one. A window already gone is not told apart, so not one.
fn is_child_window(hwnd: HWND) -> bool {
    // SAFETY: Read-only style query; 0 for a window that no longer exists.
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32;
    (style & WS_CHILD.0) != 0
}

/// One of Explorer's taskbars, on the primary display or another one.
fn is_taskbar(hwnd: HWND) -> bool {
    let mut buf = [0u16; 32];
    // SAFETY: Fixed stack buffer passed with its exact length.
    let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    crate::taskbar::is_taskbar_class(&String::from_utf16_lossy(&buf[..len]))
}

/// Maps a WinEvent to the tracker work it requires.
fn event_flags(event: u32) -> u32 {
    match event {
        EVENT_OBJECT_NAMECHANGE => FLAG_NAMECHANGE,
        EVENT_OBJECT_CREATE | EVENT_OBJECT_DESTROY => FLAG_STRUCTURAL,
        _ => FLAG_STRUCTURAL | FLAG_VISUAL,
    }
}

/// Whether a WinEvent indicates a non-taskbar top-level window just appeared on screen
/// (shown, uncloaked, or restored from minimized) and should be checked against the top bar.
fn notifies_window_shown(event: u32, flag: u32) -> bool {
    flag != FLAG_TASKBAR
        && matches!(
            event,
            EVENT_OBJECT_SHOW | EVENT_OBJECT_UNCLOAKED | EVENT_SYSTEM_MINIMIZEEND
        )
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
    let is_topmost = (ex_style & WS_EX_TOPMOST.0) != 0;
    let is_bare_popup = is_floating_widget(style, ex_style);

    let mut class_buf = [0u16; 128];
    // SAFETY: Fixed stack buffer passed with its exact length.
    let cls_len = unsafe { GetClassNameW(hwnd, &mut class_buf) }.max(0) as usize;
    let class_name = String::from_utf16_lossy(&class_buf[..cls_len]);

    let has_owner = unsafe { GetWindow(hwnd, GW_OWNER) }.is_ok_and(|owner| {
        !owner.is_invalid()
            && is_held_by_owner(&class_name, unsafe { IsWindowVisible(owner) }.as_bool())
    });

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
    // A site's app is one of its own, though Sonari runs them all.
    if let Some(key) = crate::site_apps::key_of(hwnd) {
        app_id = key;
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
        is_topmost,
    })
}

/// The program of a window. The windows of packaged apps belong to one host for all of them,
/// so for those it is the program of the app inside.
pub(crate) fn window_exe_path(hwnd: HWND) -> Option<String> {
    let path = query_process_exe_path(crate::window_query::window_pid(hwnd))?;
    if !path.to_ascii_lowercase().ends_with("applicationframehost.exe") {
        return Some(path);
    }
    let core = windows::core::w!("Windows.UI.Core.CoreWindow");
    // SAFETY: Reads the first child of that class, if any.
    let inside = unsafe { windows::Win32::UI::WindowsAndMessaging::FindWindowExW(Some(hwnd), None, core, None) }.ok();
    inside
        .and_then(|core| query_process_exe_path(crate::window_query::window_pid(core)))
        .or(Some(path))
}

pub(crate) fn query_process_exe_path(pid: u32) -> Option<String> {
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
    #[test]
    fn chromeless_topmost_widgets_are_not_dock_apps() {
        use super::is_floating_widget;
        // Clawd on Desk's pet window: topmost, a minimize box, no caption, frame or system menu.
        assert!(is_floating_widget(0x1402_0000, 0x0020_0008));
        // A topmost bare popup.
        assert!(is_floating_widget(0x9400_0000, 0x0000_0008));
        // Chrome / Edge / Firefox Video PiP: topmost resizable popup without caption/min/max.
        assert!(is_floating_widget(0x9604_0000, 0x0000_0008));
        // Firefox PiP with WS_BORDER (only half of WS_CAPTION) + WS_THICKFRAME + WS_POPUP.
        assert!(is_floating_widget(0x9084_0000, 0x0000_0008));
        // Chrome / Edge Document PiP: topmost captioned resizable frame without min/max boxes.
        assert!(is_floating_widget(0x16cc_0000, 0x0000_0008));
        // Borderless topmost PiP popup that still sets WS_MINIMIZEBOX but has no caption.
        assert!(is_floating_widget(0x9006_0000, 0x0000_0008));
        // Clawd's settings window: a captioned, resizable window.
        assert!(!is_floating_widget(0x16cf_0000, 0x0020_0100));
        // An always-on-top regular app window (Task Manager, VLC, PowerToys) keeps min/max chrome.
        assert!(!is_floating_widget(0x16cf_0000, 0x0000_0008));
        // So does a dialog of a fixed size with only a close button, as an installer's.
        assert!(!is_floating_widget(0x94c8_0000, 0x0000_0008));
        // An always-on-top fixed-size app window with caption + minimize box stays eligible.
        assert!(!is_floating_widget(0x10ca_0000, 0x0000_0008));
        // A chromeless window that is not topmost (a custom-drawn app) is left to other checks.
        assert!(!is_floating_widget(0x1402_0000, 0x0020_0000));
    }

    use super::*;

    #[test]
    fn the_calendar_is_told_by_one_worker_and_ends_on_the_newest_appearance() {
        use shell_core::InterfaceTheme;
        let with = |interface| Appearance {
            interface,
            ..Appearance::default()
        };
        let mut note = AppearanceNote::NONE;

        // The first change starts the worker; the ones behind it only replace what is pending.
        assert!(note.leave(with(InterfaceTheme::Light)));
        assert!(!note.leave(with(InterfaceTheme::Dark)));
        assert_eq!(note.take(), Some(with(InterfaceTheme::Dark)));
        // One that arrives while the worker is sending is picked up by the same worker.
        assert!(!note.leave(with(InterfaceTheme::Auto)));
        assert_eq!(note.take(), Some(with(InterfaceTheme::Auto)));
        // Nothing left: the worker ends, and the next change starts a new one.
        assert_eq!(note.take(), None);
        assert!(note.leave(with(InterfaceTheme::Light)));
    }

    #[test]
    fn a_closing_popup_never_takes_the_keyboard_from_what_the_dock_opened() {
        // The launcher closes after a click on the Dock: the app clicked is in front already, or
        // the Dock is while it opens. Neither is sent behind the app from before.
        for front in [Front::of(true, false, false), Front::of(true, true, true)] {
            assert!(!front.can_be_parked() && !front.can_be_handed_back(), "{front:?}");
        }
        // Closed with nothing picked, the app from before has the keyboard again.
        let popup = Front::of(true, true, false);
        assert!(popup.can_be_parked() && popup.can_be_handed_back());
        // While an app comes forward there may be no window in front: nothing to take then.
        assert!(!Front::of(false, false, false).can_be_parked());
    }

    #[test]
    fn a_control_inside_an_app_is_not_one_of_its_windows() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
        };
        // Neither is ever shown.
        let make = |style: WINDOW_STYLE, parent: Option<HWND>| {
            // SAFETY: A system class, and windows this test destroys itself.
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    windows::core::w!("STATIC"),
                    None,
                    style,
                    0,
                    0,
                    8,
                    8,
                    parent,
                    None,
                    None,
                    None,
                )
            }
            .unwrap()
        };
        let window = make(WS_POPUP, None);
        let control = make(WS_CHILD, Some(window));
        assert!(!is_child_window(window));
        assert!(is_child_window(control));
        // SAFETY: Takes its child with it.
        unsafe { DestroyWindow(window) }.unwrap();
        assert!(!is_child_window(window), "gone: it may have been a window");
    }

    #[test]
    fn only_visibility_and_z_order_events_rebuild_the_dock_visual() {
        assert_eq!(event_flags(EVENT_OBJECT_CREATE), FLAG_STRUCTURAL);
        assert_eq!(event_flags(EVENT_OBJECT_DESTROY), FLAG_STRUCTURAL);
        assert_eq!(event_flags(EVENT_OBJECT_NAMECHANGE), FLAG_NAMECHANGE);
        for event in [
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_HIDE,
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_MINIMIZESTART,
            EVENT_SYSTEM_MINIMIZEEND,
            // An app coming forward may be uncloaked only after it has: without a rebuild the
            // glass goes on showing the one that was in front.
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_UNCLOAKED,
        ] {
            assert!(
                HEARD.iter().any(|&(first, last)| (first..=last).contains(&event)),
                "event {event:#x} is never heard"
            );
            assert_ne!(event_flags(event) & FLAG_VISUAL, 0, "event {event:#x}");
            assert_ne!(event_flags(event) & FLAG_STRUCTURAL, 0, "event {event:#x}");
        }
    }

    #[test]
    fn window_shown_notifications_fire_only_for_non_taskbar_appear_events() {
        for ev in [
            EVENT_OBJECT_SHOW,
            EVENT_OBJECT_UNCLOAKED,
            EVENT_SYSTEM_MINIMIZEEND,
        ] {
            assert!(notifies_window_shown(ev, event_flags(ev)));
            assert!(!notifies_window_shown(ev, FLAG_TASKBAR));
        }
        for ev in [
            EVENT_OBJECT_CREATE,
            EVENT_OBJECT_DESTROY,
            EVENT_OBJECT_HIDE,
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_NAMECHANGE,
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_MINIMIZESTART,
        ] {
            assert!(!notifies_window_shown(ev, event_flags(ev)));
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
    fn a_dialog_of_its_own_is_an_app_and_one_of_another_window_is_not() {
        let skipped = |app_window, tool_window, owned| {
            should_skip_before_expensive_queries(
                DIALOG_CLASS,
                app_window,
                tool_window,
                false,
                false,
                owned,
            )
        };
        // The main window of an installer is often a plain dialog.
        assert!(!skipped(false, false, false));
        assert!(!skipped(true, false, true), "asks for a button of its own");
        assert!(skipped(false, false, true));
        assert!(skipped(false, true, false));
    }

    #[test]
    fn a_hidden_owner_holds_back_only_dialogs() {
        assert!(is_held_by_owner("AnyApp", true));
        assert!(!is_held_by_owner("AnyApp", false));
        assert!(is_held_by_owner(DIALOG_CLASS, true));
        assert!(is_held_by_owner(DIALOG_CLASS, false));
    }

    #[test]
    fn async_window_tracker_starts_and_stops_cleanly_at_idle() {
        let taskbar = crate::taskbar::TaskbarReplacementGuard::new();
        let tracker = AsyncWindowTracker::start(
            HWND::default(),
            GlassCaptures::default(),
            taskbar.enforce_handle(),
            Vec::new(),
        )
        .expect("AsyncWindowTracker::start");
        assert!(tracker.take_latest().is_none());
        drop(tracker);
    }
}

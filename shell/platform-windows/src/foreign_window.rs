//! What Mako asks of the windows of other apps: to come forward, minimize, maximize or close.
//!
//! An app that runs as administrator is out of reach of a normal process: Windows (UIPI) refuses
//! `ShowWindowAsync`, `SetWindowPos`, `AttachThreadInput` and `WM_CLOSE` on its windows with
//! `ERROR_ACCESS_DENIED`. What it lets through is the request the taskbar makes of any app,
//! `WM_SYSCOMMAND` with `SC_RESTORE`, `SC_MINIMIZE` or `SC_CLOSE`, which the app carries out
//! itself; `SC_MAXIMIZE` is refused as well. `SetForegroundWindow` is allowed, but puts a
//! minimized window in front without restoring it, so being in front is not being on screen.

use std::ffi::c_void;
use std::fmt;
use std::time::{Duration, Instant};

use shell_core::WindowId;
use windows::Win32::Foundation::{GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GW_OWNER, GetForegroundWindow, GetWindow,
    GetWindowThreadProcessId, IsIconic, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW, SC_CLOSE,
    SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow, WM_CLOSE, WM_SYSCOMMAND,
};

use crate::probe_dwm_visual::capture_log;

/// Longest a minimized window is waited for before it is put in front: activating one that is
/// still minimized can leave the keyboard with the Dock once it pops up.
const RESTORE_WAIT: Duration = Duration::from_millis(250);
/// Longest the window is waited for to hold the foreground.
const FRONT_WAIT: Duration = Duration::from_millis(120);

/// What is asked of a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    Restore,
    Minimize,
    Maximize,
    Close,
}

/// How a request reached the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// The usual call.
    Direct,
    /// `WM_SYSCOMMAND`, after the usual call was refused with this error.
    Command { refused: u32 },
}

/// Windows refused both ways, with these errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refused {
    pub(crate) direct: u32,
    pub(crate) command: u32,
}

/// The window calls the decisions below are made of, so that they can be tested without windows.
trait Window {
    fn minimized(&self) -> bool;
    fn in_front(&self) -> bool;
    /// The usual call, or the error it was refused with.
    fn ask_directly(&self, ask: Ask) -> Result<(), u32>;
    /// The same as a `WM_SYSCOMMAND`.
    fn post_command(&self, ask: Ask) -> Result<(), u32>;
    /// `SetForegroundWindow`.
    fn take_front(&self) -> bool;
    /// The same while sharing the input of the app in front.
    fn take_front_attached(&self) -> bool;
    /// `SwitchToThisWindow`, the way of the system's Alt+Tab.
    fn switch_to(&self);
    fn now(&self) -> Duration;
    fn pause(&self, time: Duration);
}

/// The usual call, or the taskbar's way when Windows refuses it. Never both: a second restore
/// would take a window that comes back maximized out of it.
fn ask(window: &impl Window, ask: Ask) -> Result<Way, Refused> {
    let Err(refused) = window.ask_directly(ask) else {
        return Ok(Way::Direct);
    };
    match window.post_command(ask) {
        Ok(()) => Ok(Way::Command { refused }),
        Err(command) => Err(Refused {
            direct: refused,
            command,
        }),
    }
}

/// How bringing a window forward went.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Forward {
    /// What became of the request to restore it, when it was minimized.
    pub(crate) restore: Option<Result<Way, Refused>>,
    /// Not minimized at the end.
    pub(crate) up: bool,
    /// It, or another window of its app, holds the foreground.
    pub(crate) in_front: bool,
    /// Windows accepted to put it in front, though it may not be there yet.
    pub(crate) accepted: bool,
}

impl Forward {
    /// Whether the window is there for the user, or on its way: one in front that could not be
    /// restored is not.
    pub(crate) fn worked(self) -> bool {
        let shown = self.up || matches!(self.restore, Some(Ok(_)));
        shown && self.accepted
    }
}

fn bring_forward(window: &impl Window) -> Forward {
    let restore = window.minimized().then(|| {
        let asked = ask(window, Ask::Restore);
        let deadline = window.now() + RESTORE_WAIT;
        while window.minimized() && window.now() < deadline {
            window.pause(Duration::from_millis(2));
        }
        asked
    });
    let mut accepted = window.take_front();
    if !window.in_front() {
        accepted |= window.take_front_attached();
    }
    // The system's own way: for an administrator app in use, whose input cannot be shared, and
    // the last one left for a window that could not be restored.
    if !window.in_front() || matches!(restore, Some(Err(_))) {
        window.switch_to();
    }
    let deadline = window.now() + FRONT_WAIT;
    let mut retried = false;
    while !window.in_front() && window.now() < deadline {
        window.pause(Duration::from_millis(4));
        if !retried && window.now() + FRONT_WAIT / 2 >= deadline {
            retried = true;
            accepted |= window.take_front();
        }
    }
    let in_front = window.in_front();
    Forward {
        restore,
        up: !window.minimized(),
        in_front,
        accepted: in_front || accepted,
    }
}

impl fmt::Display for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Direct => f.write_str("asked"),
            Self::Command { refused } => write!(f, "by command (call refused: error {refused})"),
        }
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { direct, command } = self;
        write!(f, "refused (call: error {direct}, command: error {command})")
    }
}

impl fmt::Display for Forward {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.restore {
            None => f.write_str("restore=not needed")?,
            Some(Ok(way)) => write!(f, "restore={way}")?,
            Some(Err(refused)) => write!(f, "restore={refused}")?,
        }
        let Self { up, in_front, accepted, .. } = self;
        write!(f, " up={up} front={in_front} accepted={accepted}")
    }
}

/// A window of another app.
struct Real {
    hwnd: HWND,
    pid: u32,
    tid: u32,
    since: Instant,
}

impl Real {
    /// `None` when it no longer exists.
    fn of(id: WindowId) -> Option<Self> {
        let hwnd = HWND(id.0 as *mut c_void);
        let mut pid = 0u32;
        // SAFETY: Read-only query; a stale HWND gives 0.
        let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
        (tid != 0).then(|| Self {
            hwnd,
            pid,
            tid,
            since: Instant::now(),
        })
    }

    fn post(&self, message: u32, what: u32) -> Result<(), u32> {
        // SAFETY: Posts a message without pointers, and never waits on the app.
        unsafe { PostMessageW(Some(self.hwnd), message, WPARAM(what as usize), LPARAM(0)) }
            .map_err(|err| err.code().0 as u32 & 0xFFFF)
    }
}

/// Whether `front` holding the foreground means the target window is already in front.
///
/// Another window of the same process counts (for UWP `CoreWindow` and owned Chromium dialogs),
/// except when `front` is an unowned topmost overlay (such as a browser Picture-in-Picture
/// window) while the target is a regular non-topmost window.
fn same_pid_counts_as_in_front(
    same_hwnd: bool,
    same_pid: bool,
    front_topmost: bool,
    self_topmost: bool,
    owned_by_self: bool,
) -> bool {
    if same_hwnd {
        return true;
    }
    if !same_pid {
        return false;
    }
    !front_topmost || self_topmost || owned_by_self
}

impl Window for Real {
    fn minimized(&self) -> bool {
        // SAFETY: Read-only state query.
        unsafe { IsIconic(self.hwnd) }.as_bool()
    }

    /// True also for another top-level window of the same app (Chromium and UWP owned surfaces),
    /// excluding unowned topmost overlays (such as PiP) when activating a regular window.
    fn in_front(&self) -> bool {
        // SAFETY: Read-only foreground, process, style and owner queries.
        unsafe {
            let front = GetForegroundWindow();
            if front == self.hwnd {
                return true;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(front, Some(&raw mut pid));
            let same_pid = pid != 0 && pid == self.pid;
            if !same_pid {
                return false;
            }
            let front_topmost = crate::z_order::is_topmost(front);
            let self_topmost = front_topmost && crate::z_order::is_topmost(self.hwnd);
            let owned_by_self = front_topmost
                && !self_topmost
                && GetWindow(front, GW_OWNER).is_ok_and(|owner| owner == self.hwnd);
            same_pid_counts_as_in_front(false, true, front_topmost, self_topmost, owned_by_self)
        }
    }

    fn ask_directly(&self, ask: Ask) -> Result<(), u32> {
        let show = match ask {
            Ask::Restore => SW_RESTORE,
            Ask::Minimize => SW_MINIMIZE,
            Ask::Maximize => SW_MAXIMIZE,
            Ask::Close => return self.post(WM_CLOSE, 0),
        };
        // SAFETY: Queues the request and never waits on the app.
        unsafe {
            if ShowWindowAsync(self.hwnd, show).as_bool() {
                Ok(())
            } else {
                Err(GetLastError().0)
            }
        }
    }

    fn post_command(&self, ask: Ask) -> Result<(), u32> {
        let command = match ask {
            Ask::Restore => SC_RESTORE,
            Ask::Minimize => SC_MINIMIZE,
            Ask::Maximize => SC_MAXIMIZE,
            Ask::Close => SC_CLOSE,
        };
        self.post(WM_SYSCOMMAND, command)
    }

    fn take_front(&self) -> bool {
        // SAFETY: Window state change; a stale HWND just fails.
        unsafe { SetForegroundWindow(self.hwnd) }.as_bool()
    }

    /// When invoked from a non-activating overlay (like `Alt+Tab`), Windows' foreground lock
    /// rejects a bare `SetForegroundWindow`. Attach briefly to the current foreground thread
    /// (then detach immediately) so the kernel grants the handoff cleanly.
    fn take_front_attached(&self) -> bool {
        // SAFETY: Window queries and state changes; each attachment is undone before returning.
        unsafe {
            // `AttachThreadInput` requires the calling worker thread to have a message queue.
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let here = GetCurrentThreadId();
            let front = GetForegroundWindow();
            let front = if front.is_invalid() {
                0
            } else {
                GetWindowThreadProcessId(front, None)
            };
            let attached_front =
                front != 0 && front != here && AttachThreadInput(here, front, true).as_bool();
            let attached_target = self.tid != here
                && self.tid != front
                && AttachThreadInput(here, self.tid, true).as_bool();
            let _ = BringWindowToTop(self.hwnd);
            let accepted = self.take_front();
            if attached_target {
                let _ = AttachThreadInput(here, self.tid, false);
            }
            if attached_front {
                let _ = AttachThreadInput(here, front, false);
            }
            accepted
        }
    }

    fn switch_to(&self) {
        // SAFETY: Window state change; a stale HWND does nothing.
        unsafe { SwitchToThisWindow(self.hwnd, true) };
    }

    fn now(&self) -> Duration {
        self.since.elapsed()
    }

    fn pause(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// Asks something of window `id` without waiting for it. Logged whenever the usual call did not do.
pub(crate) fn ask_window(id: WindowId, what: Ask) -> Result<(), Refused> {
    let Some(window) = Real::of(id) else {
        capture_log(&format!("window hwnd={:#x} {what:?}: no longer exists", id.0));
        // Nothing left to ask.
        return Ok(());
    };
    let asked = ask(&window, what);
    match asked {
        Ok(Way::Direct) => {}
        Ok(way) => capture_log(&format!("window hwnd={:#x} {what:?}: {way}", id.0)),
        Err(refused) => capture_log(&format!("window hwnd={:#x} {what:?}: {refused}", id.0)),
    }
    asked.map(|_| ())
}

/// Restores window `id` when it is minimized and puts it in front, waiting up to 370 ms for it: on
/// a worker. `None` when it no longer exists. Always logged.
pub(crate) fn bring_window_forward(id: WindowId) -> Option<Forward> {
    let Some(window) = Real::of(id) else {
        capture_log(&format!("activate hwnd={:#x}: no longer exists", id.0));
        return None;
    };
    // Lets the window's own thread complete the activation the restore triggers.
    // SAFETY: No pointers; fails harmlessly without the right to pass on.
    let _ = unsafe { AllowSetForegroundWindow(window.pid) };
    let forward = bring_forward(&window);
    capture_log(&format!("activate hwnd={:#x} pid={} {forward}", id.0, window.pid));
    Some(forward)
}

/// The same for the thread that owns the Dock: asks, and never waits.
pub(crate) fn bring_window_forward_now(id: WindowId) {
    let Some(window) = Real::of(id) else {
        capture_log(&format!("focus hwnd={:#x}: no longer exists", id.0));
        return;
    };
    let restore = window.minimized().then(|| ask_window(id, Ask::Restore));
    let accepted = window.take_front();
    // A window being restored takes the front itself, and is not asked twice (see `ask`).
    let switch = match restore {
        None => !accepted,
        Some(asked) => asked.is_err(),
    };
    if switch {
        capture_log(&format!(
            "focus hwnd={:#x} minimized={} accepted={accepted}: switching to it",
            id.0,
            restore.is_some()
        ));
        window.switch_to();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;

    const DENIED: u32 = 5;

    /// A window that answers as Windows was seen to answer a normal process.
    #[derive(Default)]
    struct Fake {
        /// Its app runs as administrator.
        elevated: bool,
        /// Its app never carries out what it is asked.
        deaf: bool,
        /// Not even `WM_SYSCOMMAND` gets through.
        sealed: bool,
        /// Windows refuses `SetForegroundWindow` (another app is in use).
        locked: bool,
        /// How long its app takes to restore it.
        slow: Duration,
        minimized: Cell<bool>,
        restored_at: Cell<Option<Duration>>,
        front: Cell<bool>,
        clock: Cell<Duration>,
        calls: RefCell<Vec<&'static str>>,
    }

    impl Fake {
        fn minimized() -> Self {
            Self {
                minimized: Cell::new(true),
                ..Self::default()
            }
        }

        fn carry_out(&self, ask: Ask) {
            match ask {
                _ if self.deaf => {}
                Ask::Restore => self.restored_at.set(Some(self.clock.get() + self.slow)),
                Ask::Minimize => self.minimized.set(true),
                Ask::Maximize | Ask::Close => {}
            }
        }

        fn did(&self, call: &str) -> usize {
            self.calls.borrow().iter().filter(|c| **c == call).count()
        }
    }

    impl Window for Fake {
        fn minimized(&self) -> bool {
            if self.restored_at.get().is_some_and(|at| at <= self.clock.get()) {
                self.restored_at.set(None);
                self.minimized.set(false);
            }
            self.minimized.get()
        }

        fn in_front(&self) -> bool {
            self.front.get()
        }

        fn ask_directly(&self, ask: Ask) -> Result<(), u32> {
            self.calls.borrow_mut().push("direct");
            if self.elevated {
                return Err(DENIED);
            }
            self.carry_out(ask);
            Ok(())
        }

        fn post_command(&self, ask: Ask) -> Result<(), u32> {
            self.calls.borrow_mut().push("command");
            if self.sealed || (self.elevated && ask == Ask::Maximize) {
                return Err(DENIED);
            }
            self.carry_out(ask);
            Ok(())
        }

        // In front, and as minimized as it was.
        fn take_front(&self) -> bool {
            if !self.locked {
                self.front.set(true);
            }
            !self.locked
        }

        fn take_front_attached(&self) -> bool {
            if !self.elevated {
                self.front.set(true);
            }
            !self.elevated
        }

        fn switch_to(&self) {
            self.calls.borrow_mut().push("switch");
            self.front.set(true);
            if self.minimized() && !self.sealed {
                self.carry_out(Ask::Restore);
            }
        }

        fn now(&self) -> Duration {
            self.clock.get()
        }

        fn pause(&self, time: Duration) {
            self.clock.set(self.clock.get() + time);
        }
    }

    /// The Dock click on WizTree that did nothing: in front, still minimized, taken for done.
    #[test]
    fn a_minimized_window_of_an_administrator_app_comes_up() {
        let window = Fake {
            elevated: true,
            ..Fake::minimized()
        };
        let forward = bring_forward(&window);
        assert!(!window.minimized(), "still minimized: {forward:?}");
        assert_eq!(forward.restore, Some(Ok(Way::Command { refused: DENIED })));
        assert!(forward.up && forward.in_front && forward.worked());
    }

    #[test]
    fn a_window_left_minimized_never_counts_as_brought_forward() {
        let window = Fake {
            elevated: true,
            sealed: true,
            ..Fake::minimized()
        };
        let forward = bring_forward(&window);
        assert!(forward.in_front, "Windows does put it in front");
        assert!(!forward.up && !forward.worked());
        assert_eq!(
            forward.restore,
            Some(Err(Refused {
                direct: DENIED,
                command: DENIED
            }))
        );
        assert_eq!(window.did("switch"), 1, "the last way left is tried");
    }

    #[test]
    fn an_administrator_app_behind_others_comes_forward() {
        for locked in [false, true] {
            let window = Fake {
                elevated: true,
                locked,
                ..Fake::default()
            };
            let forward = bring_forward(&window);
            assert!(forward.worked() && forward.in_front, "locked={locked}");
            assert_eq!(forward.restore, None, "nothing to restore");
            assert_eq!(window.did("direct") + window.did("command"), 0);
        }
    }

    /// A second request would take a window that restores to maximized out of it.
    #[test]
    fn a_normal_window_is_asked_to_restore_only_once() {
        for slow in [0, 100, 1000] {
            let window = Fake {
                slow: Duration::from_millis(slow),
                ..Fake::minimized()
            };
            let forward = bring_forward(&window);
            assert_eq!(window.did("direct"), 1);
            assert_eq!(window.did("command") + window.did("switch"), 0);
            assert!(forward.worked(), "a slow app has it on the way");
            assert_eq!(forward.up, slow < 1000);
        }
    }

    #[test]
    fn an_app_that_ignores_the_request_is_seen_to_stay_minimized() {
        let window = Fake {
            elevated: true,
            deaf: true,
            ..Fake::minimized()
        };
        let forward = bring_forward(&window);
        assert!(!forward.up);
        assert!(forward.to_string().contains("up=false"), "{forward}");
    }

    #[test]
    fn what_an_administrator_app_is_asked_goes_as_the_taskbar_asks_it() {
        let window = Fake {
            elevated: true,
            ..Fake::default()
        };
        for what in [Ask::Restore, Ask::Minimize, Ask::Close] {
            assert_eq!(ask(&window, what), Ok(Way::Command { refused: DENIED }), "{what:?}");
        }
        assert_eq!(
            ask(&window, Ask::Maximize),
            Err(Refused {
                direct: DENIED,
                command: DENIED
            })
        );
        assert_eq!(ask(&Fake::default(), Ask::Close), Ok(Way::Direct));
    }

    #[test]
    fn the_log_says_why_a_window_did_not_come_up() {
        let window = Fake {
            elevated: true,
            sealed: true,
            ..Fake::minimized()
        };
        assert_eq!(
            bring_forward(&window).to_string(),
            "restore=refused (call: error 5, command: error 5) up=false front=true accepted=true"
        );
        let window = Fake {
            elevated: true,
            ..Fake::minimized()
        };
        assert_eq!(
            bring_forward(&window).to_string(),
            "restore=by command (call refused: error 5) up=true front=true accepted=true"
        );
    }

    #[test]
    fn unowned_topmost_overlay_of_same_pid_does_not_count_as_main_window_in_front() {
        // Same HWND always counts.
        assert!(same_pid_counts_as_in_front(true, true, true, false, false));
        // Different PID never counts.
        assert!(!same_pid_counts_as_in_front(false, false, false, false, false));
        // Same-PID non-topmost surface (e.g. UWP CoreWindow or normal dialog) counts.
        assert!(same_pid_counts_as_in_front(false, true, false, false, false));
        // Same-PID unowned topmost overlay (e.g. PiP) does NOT satisfy activating a regular window.
        assert!(!same_pid_counts_as_in_front(false, true, true, false, false));
        // Owned topmost modal of the target window still counts.
        assert!(same_pid_counts_as_in_front(false, true, true, false, true));
        // Activating a topmost window when another topmost window of the same PID is in front.
        assert!(same_pid_counts_as_in_front(false, true, true, true, false));
    }
}

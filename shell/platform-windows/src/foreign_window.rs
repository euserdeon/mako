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
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use shell_core::WindowId;
use windows::Win32::Foundation::{GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BringWindowToTop, GW_OWNER, GetForegroundWindow, GetWindow,
    GetWindowThreadProcessId, IsIconic, MSG, PM_NOREMOVE, PeekMessageW, PostMessageW, SC_CLOSE,
    SC_MAXIMIZE, SC_MINIMIZE, SC_RESTORE, SMTO_ABORTIFHUNG, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SendMessageTimeoutW, SetForegroundWindow, ShowWindowAsync, SwitchToThisWindow, WM_CLOSE,
    WM_NULL, WM_SYSCOMMAND,
};

use crate::probe_dwm_visual::capture_log;

/// Longest a minimized window is waited for before it is put in front: activating one that is
/// still minimized can leave the keyboard with the Dock once it pops up.
const RESTORE_WAIT: Duration = Duration::from_millis(250);
/// Longest the window is waited for to hold the foreground, once every way was tried.
const FRONT_WAIT: Duration = Duration::from_millis(120);
/// Longest each way of asking is given to show. Windows takes the request at once, but says that
/// nothing is in front for a millisecond or two, until the window's own thread takes it in. Asked
/// in that moment, a request that had worked looked refused.
const FRONT_SOON: Duration = Duration::from_millis(40);
/// Longest an app is given to answer before its input is shared (`take_front_attached`).
const ANSWER_WAIT: u32 = 30;

/// The last request to bring a window forward. An earlier one that is still at it gives up: it
/// would take the front from the window asked for since.
static LAST_ASKED: AtomicU64 = AtomicU64::new(0);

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
    /// The same right after an input of Mako's own, for which Windows grants it.
    fn take_front_after_input(&self) -> bool;
    /// The same while sharing the input of the app in front. Waits for as long as the window takes
    /// to come forward, and the keyboard and the mouse of both apps wait with it.
    fn take_front_attached(&self) -> bool;
    /// Whether the window and the one in front answer, for their input to be shared.
    fn answers(&self) -> bool;
    /// `SwitchToThisWindow`, the way of the system's Alt+Tab.
    fn switch_to(&self);
    /// Another window was asked for since.
    fn superseded(&self) -> bool;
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

/// The last thing that was tried to put a window in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum By {
    Asking,
    AskingAfterInput,
    Switching,
    SharingInput,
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
    pub(crate) by: By,
    /// Given up for a window asked for since: nothing went wrong with this one.
    pub(crate) superseded: bool,
}

impl Forward {
    /// Whether the window is there for the user, or on its way: one in front that could not be
    /// restored is not.
    pub(crate) fn worked(self) -> bool {
        let shown = self.up || matches!(self.restore, Some(Ok(_)));
        shown && (self.accepted || self.superseded)
    }
}

/// Whether `window` is in front, or comes there `within` this long.
fn comes_to_front(window: &impl Window, within: Duration) -> bool {
    let deadline = window.now() + within;
    loop {
        if window.in_front() {
            return true;
        }
        if window.superseded() || window.now() >= deadline {
            return false;
        }
        window.pause(Duration::from_millis(1));
    }
}

/// Restores `window` when it is minimized and puts it in front, one way after the other until it
/// is there. The one that waits for the app (`take_front_attached`) is the last, and only for a
/// window that Windows refused every other way.
fn bring_forward(window: &impl Window) -> Forward {
    let restore = window.minimized().then(|| {
        let asked = ask(window, Ask::Restore);
        let deadline = window.now() + RESTORE_WAIT;
        while window.minimized() && !window.superseded() && window.now() < deadline {
            window.pause(Duration::from_millis(2));
        }
        asked
    });
    let mut by = By::Asking;
    let mut accepted = false;
    let mut in_front = window.in_front();
    if !window.superseded() {
        accepted = window.take_front();
        in_front = comes_to_front(window, FRONT_SOON);
    }
    if !in_front && !window.superseded() {
        by = By::AskingAfterInput;
        accepted |= window.take_front_after_input();
        in_front = comes_to_front(window, FRONT_SOON);
    }
    // The system's own way: the last one left for a window that could not be restored. Not for one
    // whose app is still at it, which a second request would take out of being maximized.
    let on_its_way_up = matches!(restore, Some(Ok(_))) && window.minimized();
    let last_way_left = matches!(restore, Some(Err(_)));
    if (last_way_left || (!in_front && !on_its_way_up)) && !window.superseded() {
        by = By::Switching;
        window.switch_to();
        in_front = comes_to_front(window, FRONT_SOON);
    }
    if !in_front && !accepted && !window.superseded() && window.answers() {
        by = By::SharingInput;
        accepted = window.take_front_attached();
    }
    let in_front = in_front || comes_to_front(window, FRONT_WAIT);
    Forward {
        restore,
        up: !window.minimized(),
        in_front,
        accepted: in_front || accepted,
        by,
        superseded: !in_front && window.superseded(),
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
        write!(f, " up={up} front={in_front} accepted={accepted}")?;
        f.write_str(match self.by {
            By::Asking => "",
            By::AskingAfterInput => " after an input of its own",
            By::Switching => " by switching to it",
            By::SharingInput => " by sharing input",
        })?;
        if self.superseded {
            f.write_str(", given up for another")?;
        }
        Ok(())
    }
}

/// A window of another app.
struct Real {
    hwnd: HWND,
    pid: u32,
    tid: u32,
    since: Instant,
    /// Which request to come forward this is (`LAST_ASKED`), 0 for none.
    asked: u64,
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
            asked: 0,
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

    /// From an overlay that never has the front (`Alt+Tab`'s), Windows may refuse a bare
    /// `SetForegroundWindow`: the last input was another app's.
    fn take_front_after_input(&self) -> bool {
        own_input();
        self.take_front()
    }

    /// Attached to the thread of the app in front and to the window's own, then detached: they
    /// count as one, and one may pass its own front on. `SetForegroundWindow` then waits until the
    /// window has come forward and drawn itself, which took some apps 0.8 to 3.5 s, and what is
    /// typed or clicked meanwhile waits too.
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

    fn answers(&self) -> bool {
        // SAFETY: Plain read, and an empty message that is given up on in time.
        unsafe {
            let front = GetForegroundWindow();
            [self.hwnd, front].into_iter().filter(|window| !window.is_invalid()).all(|window| {
                let (none, flags) = ((WPARAM(0), LPARAM(0)), SMTO_ABORTIFHUNG);
                SendMessageTimeoutW(window, WM_NULL, none.0, none.1, flags, ANSWER_WAIT, None).0 != 0
            })
        }
    }

    fn superseded(&self) -> bool {
        self.asked != 0 && LAST_ASKED.load(Ordering::Acquire) != self.asked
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

/// Makes the last input Mako's own, for which Windows lets it say what comes to the front: one of the
/// mouse that neither moves nor presses anything.
pub(crate) fn own_input() {
    let nothing = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
    // SAFETY: One well-formed input.
    let _ = unsafe { SendInput(&[nothing], size_of::<INPUT>() as i32) };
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

/// Restores window `id` when it is minimized and puts it in front, waiting up to half a second for
/// it: on a worker. It gives up as soon as another is asked for. `None` when it no longer exists.
/// Always logged.
pub(crate) fn bring_window_forward(id: WindowId) -> Option<Forward> {
    let asked = LAST_ASKED.fetch_add(1, Ordering::AcqRel) + 1;
    let Some(window) = Real::of(id).map(|window| Real { asked, ..window }) else {
        capture_log(&format!("activate hwnd={:#x}: no longer exists", id.0));
        return None;
    };
    // Lets the window's own thread complete the activation the restore triggers.
    // SAFETY: No pointers; fails harmlessly without the right to pass on.
    let _ = unsafe { AllowSetForegroundWindow(window.pid) };
    let forward = bring_forward(&window);
    let took = window.now().as_millis();
    capture_log(&format!("activate hwnd={:#x} pid={} {forward}, {took} ms", id.0, window.pid));
    Some(forward)
}

/// The same for the thread that owns the Dock: asks, and never waits.
pub(crate) fn bring_window_forward_now(id: WindowId) {
    let Some(window) = Real::of(id) else {
        capture_log(&format!("focus hwnd={:#x}: no longer exists", id.0));
        return;
    };
    LAST_ASKED.fetch_add(1, Ordering::AcqRel);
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
        /// And does so even right after an input of Mako's own.
        shut: bool,
        /// How long Windows says that nothing is in front, once it accepted.
        arrives: Duration,
        front_at: Cell<Option<Duration>>,
        /// Another window is asked for at this time.
        another_at: Option<Duration>,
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

        fn accept(&self) -> bool {
            if self.front_at.get().is_none() {
                self.front_at.set(Some(self.clock.get() + self.arrives));
            }
            true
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
            self.front.get() || self.front_at.get().is_some_and(|at| at <= self.clock.get())
        }

        fn superseded(&self) -> bool {
            self.another_at.is_some_and(|at| at <= self.clock.get())
        }

        fn answers(&self) -> bool {
            !self.deaf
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
            self.calls.borrow_mut().push("take");
            !self.locked && self.accept()
        }

        fn take_front_after_input(&self) -> bool {
            self.calls.borrow_mut().push("input");
            !self.shut && self.accept()
        }

        fn take_front_attached(&self) -> bool {
            self.calls.borrow_mut().push("attached");
            if !self.elevated {
                self.front.set(true);
            }
            !self.elevated
        }

        fn switch_to(&self) {
            self.calls.borrow_mut().push("switch");
            if !self.shut || self.elevated {
                self.front.set(true);
            }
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

    /// `Alt+Tab` that froze: Windows had accepted, and said for a millisecond that nothing was in
    /// front. Taken for a refusal, the input of both apps was shared, and waited for the app.
    #[test]
    fn a_window_about_to_be_in_front_is_waited_for_and_never_shares_input() {
        for arrives in [0, 1, 2, 30] {
            let window = Fake { arrives: Duration::from_millis(arrives), ..Fake::default() };
            let forward = bring_forward(&window);
            assert!(forward.in_front && forward.worked(), "{arrives} ms");
            assert_eq!(*window.calls.borrow(), ["take"], "{arrives} ms: asked once");
            assert!(window.now() <= Duration::from_millis(arrives + 1), "waits no longer than that");
        }
        // An app that is busy for longer has it on the way: it is not waited for with its input.
        let busy = Fake { arrives: Duration::from_millis(800), ..Fake::default() };
        let forward = bring_forward(&busy);
        assert!(forward.worked());
        assert_eq!(busy.did("attached"), 0);
        assert!(busy.now() < Duration::from_millis(400));
    }

    #[test]
    fn a_refused_window_comes_forward_after_an_input_of_makos_own() {
        let window = Fake { locked: true, ..Fake::default() };
        let forward = bring_forward(&window);
        assert!(forward.in_front && forward.worked());
        assert_eq!(*window.calls.borrow(), ["take", "input"]);
        assert_eq!(forward.by, By::AskingAfterInput);
    }

    /// Sharing input is for a window refused every other way, and never with an app that is stuck.
    #[test]
    fn input_is_shared_last_and_only_with_an_app_that_answers() {
        let refused = || Fake { locked: true, shut: true, ..Fake::default() };
        let window = refused();
        assert!(bring_forward(&window).worked());
        assert_eq!(*window.calls.borrow(), ["take", "input", "switch", "attached"]);
        let stuck = Fake { deaf: true, ..refused() };
        assert!(!bring_forward(&stuck).worked());
        assert_eq!(stuck.did("attached"), 0);
    }

    /// `Alt+Tab` twice in a row: the first window, late, took the front from the second.
    #[test]
    fn a_window_gives_up_once_another_is_asked_for() {
        let late = Fake {
            locked: true,
            shut: true,
            another_at: Some(Duration::from_millis(10)),
            ..Fake::default()
        };
        let forward = bring_forward(&late);
        assert!(forward.superseded && !forward.in_front);
        assert_eq!(late.did("switch") + late.did("attached"), 0, "{:?}", late.calls);
        assert!(forward.worked(), "its animation does not wait for it");
        assert!(forward.to_string().ends_with("given up for another"), "{forward}");
        let before = Fake { another_at: Some(Duration::ZERO), ..Fake::default() };
        assert!(bring_forward(&before).superseded);
        assert!(before.calls.borrow().is_empty(), "asked for nothing");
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
            "restore=refused (call: error 5, command: error 5) up=false front=true accepted=true \
             by switching to it"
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

    /// Brings windows of other programs forward by turns, as `Alt+Tab` pressed again and again does,
    /// and slower or faster than they answer: none holds the next, and the last one asked for is
    /// the one in front. `MAKO_FRONT_WINDOWS` has them (`HWND`s, with commas).
    #[test]
    #[ignore = "live: gives the front to the windows it is told of"]
    fn windows_asked_for_again_and_again_live() {
        let Ok(windows) = std::env::var("MAKO_FRONT_WINDOWS") else { return };
        let windows: Vec<_> = windows.split(',').map(|raw| WindowId(raw.parse().unwrap())).collect();
        for gap in [1300, 300, 120, 40].map(Duration::from_millis) {
            let asked: Vec<_> = (0..6)
                .map(|n| {
                    let id = windows[n % windows.len()];
                    std::thread::sleep(gap);
                    std::thread::spawn(move || {
                        let start = Instant::now();
                        (n, bring_window_forward(id).unwrap(), start.elapsed())
                    })
                })
                .collect();
            let mut slowest = Duration::ZERO;
            for (n, forward, took) in asked.into_iter().map(|asked| asked.join().unwrap()) {
                eprintln!("every {gap:?}, {n}: {forward}, {:.1} ms", took.as_secs_f64() * 1e3);
                slowest = slowest.max(took);
            }
            std::thread::sleep(Duration::from_millis(1800));
            let last = Real::of(windows[5 % windows.len()]).unwrap();
            assert!(last.in_front(), "every {gap:?}: the last one is not in front");
            assert!(slowest < Duration::from_millis(600), "every {gap:?}: held for {slowest:?}");
        }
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

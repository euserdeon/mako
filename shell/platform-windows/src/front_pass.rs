//! The front, for the app of Mako's that the user has just asked for.
//!
//! Windows lets a window come to the front when its app was the last one used, or when the one that
//! was passes its turn on. A click on the Dock makes the Dock that one. A key that Mako takes for
//! itself (`Win+E`) does not: the app in front is still the one in use, so Windows refuses to have
//! the turn passed on, and puts the window that opens behind that app's. And what was passed on is
//! lost as soon as the user does anything else, often before an app that is only starting has a
//! window.
//!
//! So the turn is passed when there is a window to take it. Mako notes which app was asked for, and
//! what was in front then ([`Asked`]). As that app says that its window is about to show
//! (`win_anim::opening`), it is given the front, unless the user went to another window meanwhile.

use std::ffi::c_void;
use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use shell_core::WindowId;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, GA_ROOTOWNER, GetAncestor, GetForegroundWindow,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

use crate::foreign_window::{bring_window_forward, own_input};
use crate::probe_dwm_visual::capture_log;

/// Longest an app may take from being asked for to having a window, for that to be the one meant.
const STARTS_WITHIN: Duration = Duration::from_secs(10);
/// Longest a window that said it is about to show is waited for.
const SHOWS_WITHIN: Duration = Duration::from_secs(1);
/// Longest a window that shows takes to come to the front, once it was given.
const COMES_WITHIN: Duration = Duration::from_millis(60);

/// The app whose window is awaited: the last one asked for, which is the one to end up in front.
static AWAITED: Mutex<Option<Asked>> = Mutex::new(None);

fn awaited() -> MutexGuard<'static, Option<Asked>> {
    AWAITED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// An app the user asked for, and what they had in front of them then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Asked {
    /// The name of its program.
    app: &'static str,
    /// The window that had the keyboard.
    front: isize,
    /// The app's window they saw in front: the same one, unless that was Mako's own.
    seen: isize,
    /// The one Mako brought forward itself on the way.
    raised: isize,
    at: Instant,
}

/// What `Asked` is compared with, as the window is about to show.
struct Now {
    front: isize,
    /// `Asked::seen` is still on screen.
    seen_is_there: bool,
    at: Instant,
}

impl Asked {
    fn now(app: &'static str) -> Self {
        let front = front_window();
        let seen = crate::tracker::app_to_return_to(front).map_or(0, root);
        Self { app, front: root(front), seen, raised: 0, at: Instant::now() }
    }

    /// Mako brought `window` forward meanwhile: that was not the user going elsewhere.
    pub(crate) fn over(self, window: Option<WindowId>) -> Self {
        let raised = window.map_or(0, |id| root(HWND(id.0 as *mut c_void)));
        Self { raised, ..self }
    }

    /// The app is about to be started: its window gets the front as it shows.
    pub(crate) fn await_window(self) {
        *awaited() = Some(self);
    }

    /// Whether the user is still where they were as they asked. A window that went (closed or
    /// minimized) leaves another in front that nobody chose.
    fn still_wanted(&self, now: &Now) -> bool {
        let stayed = now.front == 0 || [self.front, self.seen, self.raised].contains(&now.front);
        now.at.saturating_duration_since(self.at) <= STARTS_WITHIN && (stayed || !now.seen_is_there)
    }

    fn is_wanted_now(&self) -> bool {
        let seen = HWND(self.seen as *mut c_void);
        // SAFETY: Read-only state queries; a stale HWND is neither.
        let seen_is_there =
            unsafe { IsWindowVisible(seen).as_bool() && !IsIconic(seen).as_bool() };
        self.still_wanted(&Now { front: root(front_window()), seen_is_there, at: Instant::now() })
    }
}

/// The user asks for `app`, by a key or a click. Lets it come to the front if it is open and only has
/// to be told; [`Asked::await_window`] is for when it has to be started. Call it as that is heard,
/// before anything changes what is in front.
pub(crate) fn ask_for(app: &'static str) -> Asked {
    let asked = Asked::now(app);
    let passed = pass_on(ASFW_ANY);
    if passed != Passed::AtOnce {
        capture_log(&format!("front: app={app} asked for with another app in use, {passed}"));
    }
    asked
}

/// Takes what is awaited out of `slot` when it is `app`. Any other app opens as it would.
fn claim(slot: &mut Option<Asked>, app: &str) -> Option<Asked> {
    slot.take_if(|asked| asked.app.eq_ignore_ascii_case(app))
}

fn front_window() -> HWND {
    // SAFETY: Read-only foreground query.
    unsafe { GetForegroundWindow() }
}

/// The window that `window` belongs to: a dialog is its app's window.
fn root(window: HWND) -> isize {
    if window.is_invalid() {
        return 0;
    }
    // SAFETY: Read-only query; a stale HWND has no ancestor.
    let root = unsafe { GetAncestor(window, GA_ROOTOWNER) };
    if root.is_invalid() { window.0 as isize } else { root.0 as isize }
}

/// How the turn to come to the front was passed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Passed {
    /// Mako had it.
    AtOnce,
    /// It took an input of Mako's own to have it.
    AfterInput,
    /// Windows refused, with this error.
    Refused(u32),
}

impl fmt::Display for Passed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AtOnce => f.write_str("given the front"),
            Self::AfterInput => f.write_str("given the front after an input of Mako's own"),
            Self::Refused(error) => write!(f, "refused the front (error {error})"),
        }
    }
}

/// Passes the turn to come to the front on to process `to` (`ASFW_ANY`: to any). Only for what the
/// user asked for: Mako takes the turn when it does not have it.
fn pass_on(to: u32) -> Passed {
    pass_on_with(
        // SAFETY: No pointers; it fails harmlessly without the right to.
        || unsafe { AllowSetForegroundWindow(to) }.map_err(|err| err.code().0 as u32 & 0xFFFF),
        own_input,
    )
}

fn pass_on_with(allow: impl Fn() -> Result<(), u32>, input: impl FnOnce()) -> Passed {
    if allow().is_ok() {
        return Passed::AtOnce;
    }
    input();
    match allow() {
        Ok(()) => Passed::AfterInput,
        Err(error) => Passed::Refused(error),
    }
}

/// `raw`, a window of one of Mako's apps, is about to show: gives it the front when it is the one
/// the user asked for. Call it right before the app is told to go on.
pub(crate) fn give_to_opening(raw: isize) {
    if awaited().is_none() {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    let app = crate::win_anim::app_of_window(hwnd);
    let Some(asked) = claim(&mut awaited(), &app) else {
        return;
    };
    let after = asked.at.elapsed().as_millis();
    if !asked.is_wanted_now() {
        capture_log(&format!(
            "front: app={app} hwnd={raw:#x} asked for {after} ms ago, not given the front: another \
             window was gone to since"
        ));
        return;
    }
    let mut pid = 0u32;
    // SAFETY: Read-only query; a stale HWND leaves `pid` at 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    let passed = pass_on(pid);
    capture_log(&format!("front: app={app} hwnd={raw:#x} asked for {after} ms ago, {passed}"));
    see_it_there(raw, asked);
}

/// Follows `raw` until it is in front, and brings it there when what it was given did not do: a key
/// pressed right then takes it back.
fn see_it_there(raw: isize, asked: Asked) {
    let _ = std::thread::Builder::new().name("mako-front".into()).spawn(move || {
        let hwnd = HWND(raw as *mut c_void);
        let since = Instant::now();
        // SAFETY: Read-only state query; a stale HWND is not visible.
        if !comes_true(SHOWS_WITHIN, || unsafe { IsWindowVisible(hwnd) }.as_bool()) {
            return;
        }
        if comes_true(COMES_WITHIN, || front_window() == hwnd) {
            let took = since.elapsed().as_millis();
            capture_log(&format!("front: hwnd={raw:#x} is in front, {took} ms after it was given"));
        } else if asked.is_wanted_now() {
            // Logged there.
            bring_window_forward(WindowId(raw as u64));
        }
    });
}

fn comes_true(within: Duration, it: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if it() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    const EDITOR: isize = 10;
    const DOCK: isize = 20;
    const FINDER: isize = 30;
    const CHAT: isize = 40;

    fn by_key() -> Asked {
        Asked { app: "mako-finder", front: EDITOR, seen: EDITOR, raised: 0, at: Instant::now() }
    }

    fn by_click() -> Asked {
        Asked { front: DOCK, ..by_key() }
    }

    fn wanted(asked: Asked, front: isize, seen_is_there: bool, after: Duration) -> bool {
        asked.still_wanted(&Now { front, seen_is_there, at: asked.at + after })
    }

    const SOON: Duration = Duration::from_millis(900);

    #[test]
    fn what_was_asked_for_gets_the_front_over_the_app_that_had_it() {
        assert!(wanted(by_key(), EDITOR, true, SOON));
        // For a moment Windows says that nothing is in front.
        assert!(wanted(by_key(), 0, true, SOON));
        // Clicked in the Dock, which has the keyboard until the window is there, or gave it back.
        assert!(wanted(by_click(), DOCK, true, SOON));
        assert!(wanted(by_click(), EDITOR, true, SOON));
    }

    #[test]
    fn a_window_the_user_went_to_meanwhile_keeps_the_front() {
        assert!(!wanted(by_key(), CHAT, true, SOON));
        assert!(!wanted(by_click(), CHAT, true, SOON));
    }

    #[test]
    fn a_window_left_in_front_by_another_that_closed_was_not_gone_to() {
        assert!(wanted(by_key(), CHAT, false, SOON));
    }

    #[test]
    fn a_window_that_mako_brought_forward_on_the_way_was_not_gone_to() {
        assert!(!wanted(by_key(), FINDER, true, SOON));
        assert!(wanted(Asked { raised: FINDER, ..by_key() }, FINDER, true, SOON));
    }

    #[test]
    fn a_window_that_opens_long_after_is_not_the_one_asked_for() {
        assert!(wanted(by_key(), EDITOR, true, STARTS_WITHIN));
        assert!(!wanted(by_key(), EDITOR, true, STARTS_WITHIN + Duration::from_millis(1)));
    }

    #[test]
    fn only_the_app_asked_for_takes_it_and_only_once() {
        let asked = by_key();
        let mut slot = Some(asked);
        assert_eq!(claim(&mut slot, "mako-settings"), None);
        assert_eq!(slot, Some(asked), "still awaited");
        assert_eq!(claim(&mut slot, "Mako-Finder"), Some(asked));
        assert_eq!(claim(&mut slot, "mako-finder"), None);
    }

    /// Windows, which gives the right to whoever had the last input.
    fn passed(mako_was_used: bool, input_helps: bool) -> (Passed, u32) {
        let (has_it, inputs) = (Cell::new(mako_was_used), Cell::new(0));
        let passed = pass_on_with(
            || if has_it.get() { Ok(()) } else { Err(5) },
            || {
                inputs.set(inputs.get() + 1);
                has_it.set(input_helps);
            },
        );
        (passed, inputs.get())
    }

    #[test]
    fn a_key_mako_heard_does_not_make_it_the_one_in_use_and_an_input_of_its_own_does() {
        // A click on the Dock: nothing else is needed.
        assert_eq!(passed(true, true), (Passed::AtOnce, 0));
        // `Win+E`: refused, which went unseen, and the window opened behind.
        assert_eq!(passed(false, true), (Passed::AfterInput, 1));
        assert_eq!(passed(false, false), (Passed::Refused(5), 1));
    }
}

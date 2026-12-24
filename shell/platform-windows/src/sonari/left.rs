//! What comes back: the tabs and windows closed lately, by this Sonari or by the one before it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use shell_core::sonari::drops::StackMark;
use shell_core::sonari::groups::is_start;
use shell_core::sonari::left::{LeftWindow, LeftWindows};
use shell_core::sonari::profiles::Profiles;
use shell_core::sonari::update::ReopenWindow;
use shell_core::sonari::{BLANK_URL, SonariPreferences};

use super::together::{Opening, Order};
use super::{SonariApp, now_secs, write_atomically};
use crate::app_window::MakoAppWindow;

pub(super) const FILE: &str = "sonari-windows.json";
/// How often what is open is written, at most, for when Sonari has no time to say it.
const EVERY: Duration = Duration::from_secs(5);

/// The windows that can be opened again, which are every window's.
#[derive(Default)]
pub(super) struct Store {
    path: RefCell<Option<PathBuf>>,
    windows: RefCell<LeftWindows>,
    written: Cell<Option<Instant>>,
}

impl Store {
    /// What the last Sonari left in `path`, or in its settings before there was such a file.
    pub(super) fn load(&self, path: PathBuf, prefs: &SonariPreferences) {
        let (now, days) = (now_secs(), prefs.settings.history_kept.days());
        let read = std::fs::read_to_string(&path).ok().and_then(|raw| LeftWindows::from_json(&raw, now, days));
        *self.windows.borrow_mut() = read.unwrap_or_else(|| LeftWindows::from_settings(prefs, now));
        *self.path.borrow_mut() = Some(path);
    }

    fn change<T>(&self, change: impl FnOnce(&mut LeftWindows) -> T) -> T {
        let done = change(&mut self.windows.borrow_mut());
        if let Some(path) = self.path.borrow().as_ref()
            && let Some(json) = self.windows.borrow().to_json()
        {
            write_atomically(path, &json);
        }
        done
    }

    /// Whether what is open is to be written again.
    pub(super) fn is_due(&self) -> bool {
        self.written.get().is_none_or(|at| at.elapsed() >= EVERY)
    }

    /// `open` are the windows open now, as they are.
    pub(super) fn are_now(&self, open: Vec<LeftWindow>) {
        self.written.set(Some(Instant::now()));
        let mut news = false;
        for window in open {
            news |= self.windows.borrow_mut().is_now(window);
        }
        if news {
            self.change(|_| {});
        }
    }

    pub(super) fn close(&self, number: u64) {
        self.change(|windows| windows.close(number, now_secs()));
    }

    fn gone(&self, number: u64) {
        self.change(|windows| windows.gone(number));
    }

    fn last_closed(&self) -> Option<i64> {
        self.windows.borrow().last_closed()
    }

    fn take_last(&self) -> Option<LeftWindow> {
        self.change(LeftWindows::take_last)
    }

    pub(super) fn take_session(&self) -> Vec<LeftWindow> {
        self.change(LeftWindows::take_session)
    }

    pub(super) fn started_again(&self, windows: Vec<ReopenWindow>) -> Vec<LeftWindow> {
        if windows.is_empty() {
            return Vec::new();
        }
        self.change(|left| left.started_again(windows))
    }

    pub(super) fn forget(&self, profile: &str, since: Option<i64>) {
        self.change(|windows| windows.forget(profile, since));
    }

    /// Those of profiles that are no more are not opened again.
    pub(super) fn keep_profiles(&self, profiles: &Profiles) {
        self.change(|windows| windows.keep_profiles(|id| profiles.get(id).is_some()));
    }
}

/// What Ctrl+Shift+T opens again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reopens {
    Tab,
    Window,
}

/// Whichever closed last, a tab of this window or a whole one.
fn closed_last(tab: Option<i64>, window: Option<i64>) -> Option<Reopens> {
    match (tab, window) {
        (None, None) => None,
        (Some(tab), Some(window)) if window > tab => Some(Reopens::Window),
        (Some(_), _) => Some(Reopens::Tab),
        (None, Some(_)) => Some(Reopens::Window),
    }
}

impl SonariApp {
    /// This window, to be opened again as it is.
    pub(super) fn as_left(&self, window: &MakoAppWindow) -> LeftWindow {
        LeftWindow { window: self.as_it_is(window), closed: self.tabs.closed_tabs().to_vec(), at: 0, number: self.number }
    }

    /// The window is closing.
    pub(super) fn leave_behind(&self, window: &MakoAppWindow) {
        if self.private {
            return;
        }
        if self.moved_out && self.tabs.is_empty() {
            self.shared.left.gone(self.number);
            return;
        }
        self.shared.left.are_now(vec![self.as_left(window)]);
        self.shared.left.close(self.number);
    }

    /// What there is to open again. A private window knows only of its own tabs.
    pub(super) fn reopens(&self) -> Option<Reopens> {
        let window = if self.private { None } else { self.shared.left.last_closed() };
        closed_last(self.tabs.closed_tabs().last().map(|tab| tab.when), window)
    }

    /// The window closed last comes back: here when nothing was done here yet, else beside this one.
    pub(super) fn reopen_window(&mut self, window: &mut MakoAppWindow) {
        let Some(left) = self.shared.left.take_last() else {
            return;
        };
        let bare = left.window.group.is_none() && left.window.tabs.iter().all(|url| is_start(url));
        if bare {
            // It closed with its last tab: that is what comes back.
            self.tabs.closed_before(left.closed);
            self.reopen_tab(window);
        } else if self.is_untouched() && left.window.profile == self.profile {
            self.bring_back(window, left);
        } else {
            self.shared.order(Order::Open(Opening { again: Some(Box::new(left)), ..Opening::default() }));
        }
    }

    /// Clearing the history takes the tabs and windows closed since too, of every window.
    pub(super) fn forget_left(&mut self, window: &MakoAppWindow, since: Option<i64>) {
        self.tabs.forget_closed_since(since);
        // A private window leaves what is on disk as it is.
        if !self.private {
            self.shared.order(Order::Forget { from: window.hwnd(), profile: self.profile.clone(), since });
        }
    }

    /// Whether this window has a Start Page and nothing else, but for the pinned tabs.
    pub(super) fn is_untouched(&self) -> bool {
        let mut loose = self.tabs.own().iter().filter(|tab| !tab.pinned);
        let start = loose.next().is_some_and(|tab| (is_start(&tab.url) || tab.url.eq_ignore_ascii_case(BLANK_URL)) && !tab.can_back);
        start && loose.next().is_none() && self.tabs.group().is_none()
    }

    /// The tabs of `left` take the place of this window's Start Page.
    fn bring_back(&mut self, window: &mut MakoAppWindow, left: LeftWindow) {
        let LeftWindow { window: again, closed, .. } = left;
        self.overview = false;
        self.tabs.closed_before(closed);
        let start = self.tabs.active_id().filter(|_| !again.tabs.is_empty());
        let grouped = again.group.is_some_and(|id| self.hold_group(id));
        // The Start Page is there until they are, after the pinned ones.
        let front = again.front + usize::from(start.is_some() && again.front >= self.tabs.pinned_count());
        let wanted = as_wanted(again.tabs, again.stacks, &again.seen);
        if !wanted.is_empty() {
            self.open_wanted(window, &wanted, Some(front), grouped);
        }
        if let Some(start) = start {
            self.forget_tab(start);
            self.tabs.close(start);
        }
        if grouped {
            self.prefs.session_group = again.group;
            self.restore_group();
            self.groups.open.insert(again.group);
        }
        self.hovered = None;
        self.pressed = None;
        self.animate_next = true;
        self.relayout();
        self.show_active(window);
        self.after_switch(window);
        self.persist(window);
    }

    /// Opens `wanted` after the tabs that are there, in the order given, and brings the `front`th of
    /// all of them to the front, or the first of these. Only that one loads now, unless a group is
    /// coming in front of it (`grouped`); the others that were open before, when they are looked at.
    pub(super) fn open_wanted(&mut self, window: &mut MakoAppWindow, wanted: &[Wanted], front: Option<usize>, grouped: bool) {
        let first = self.tabs.len();
        let front = front.map_or(first, |front| front.min(first + wanted.len() - 1));
        for (n, Wanted { url, before, stack, seen }) in wanted.iter().enumerate() {
            let id = if first + n == front && !grouped || !before {
                self.open_tab(window, url, true)
            } else {
                // In the back, but the next goes after it all the same.
                let id = self.open_tab_asleep(url);
                if let Some(at) = self.tabs.index_of(id) {
                    self.tabs.select(at);
                }
                id
            };
            self.tabs.set_stack(id, *stack);
            // One from before this was written down is as if looked at now.
            if let Some(tab) = self.tabs.get_mut(id) {
                tab.seen = if *seen > 0 { *seen } else { super::now_secs() };
            }
        }
        self.tabs.select(front);
    }
}

/// A tab to open.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Wanted {
    pub(super) url: String,
    /// It was open before.
    pub(super) before: bool,
    /// What it stacks with.
    pub(super) stack: StackMark,
    /// When it was last looked at; 0 when nobody knows.
    pub(super) seen: i64,
}

/// The tabs of a window that comes back, each with the stack it was in (one from before Drops has
/// none: by site).
pub(super) fn as_wanted(tabs: Vec<String>, stacks: Vec<StackMark>, seen: &[i64]) -> Vec<Wanted> {
    let marks = stacks.into_iter().chain(std::iter::repeat(StackMark::Auto));
    let seen = seen.iter().copied().chain(std::iter::repeat(0));
    tabs.into_iter().zip(marks).zip(seen).map(|((url, stack), seen)| Wanted { url, before: true, stack, seen }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whatever_closed_last_comes_back_first() {
        assert_eq!(closed_last(None, None), None);
        assert_eq!(closed_last(Some(5), None), Some(Reopens::Tab));
        assert_eq!(closed_last(None, Some(5)), Some(Reopens::Window));
        assert_eq!(closed_last(Some(5), Some(6)), Some(Reopens::Window));
        assert_eq!(closed_last(Some(6), Some(5)), Some(Reopens::Tab));
        assert_eq!(closed_last(Some(5), Some(5)), Some(Reopens::Tab));
    }

    #[test]
    fn what_was_open_is_there_for_the_next_sonari() {
        let path = std::env::temp_dir().join(format!("sonari-left-test-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        // The first time after an update: the settings know of one window.
        let prefs = SonariPreferences { session: vec!["https://old.com/".into()], ..SonariPreferences::default() };
        let store = Store::default();
        store.load(path.clone(), &prefs);
        assert_eq!(store.take_session()[0].window.tabs, prefs.session);

        let open = |number: u64, url: &str| {
            let window = ReopenWindow { tabs: vec![url.into()], ..ReopenWindow::default() };
            LeftWindow { window, number, ..LeftWindow::default() }
        };
        assert!(store.is_due());
        store.are_now(vec![open(1, "https://a.com/"), open(2, "https://b.com/")]);
        assert!(!store.is_due(), "not at every turn");
        store.close(1);
        // Ended with window 2 open: both closed within the same seconds, and no old one comes back.
        let next = Store::default();
        next.load(path.clone(), &prefs);
        let tabs: Vec<_> = next.take_session().into_iter().flat_map(|left| left.window.tabs).collect();
        assert_eq!(tabs, ["https://a.com/", "https://b.com/"]);
        assert_eq!(next.last_closed(), None);
        let after = Store::default();
        after.load(path.clone(), &prefs);
        assert_eq!(after.last_closed(), None, "it was taken");
        let _ = std::fs::remove_file(&path);
    }
}

//! The windows Sonari can open again (`sonari-windows.json`): those that were open when it last
//! ended, and those closed lately. Private ones are never among them.

use serde::{Deserialize, Serialize};

use super::update::ReopenWindow;
use super::groups::is_start;
use super::{Closed, SonariPreferences};

/// How many closed windows are kept.
const KEPT: usize = 10;
/// Windows closed within this many seconds of the last one went with it: all of them were closed, or
/// the PC was turned off.
const TOGETHER: i64 = 10;
const DAY: i64 = 86_400;

/// A window as it was left.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftWindow {
    #[serde(flatten)]
    pub window: ReopenWindow,
    /// The tabs closed in it, the last one last.
    pub closed: Vec<Closed>,
    /// When it closed, in seconds since 1970.
    pub at: i64,
    /// Which one it is, while it is open.
    #[serde(skip)]
    pub number: u64,
}

impl LeftWindow {
    /// Whether there is anything to open again: more than a Start Page.
    fn has_something(&self) -> bool {
        let window = &self.window;
        window.group.is_some() || !self.closed.is_empty() || window.tabs.iter().any(|url| !is_start(url))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftWindows {
    /// Those open now, each as it was last written.
    open: Vec<LeftWindow>,
    /// The others, the last one closed last.
    closed: Vec<LeftWindow>,
}

impl LeftWindows {
    /// What the Sonari before this one wrote. A window still open there is one that it had no time to
    /// close: it is taken as closed `now`. Those of more than `days` ago are not kept.
    pub fn from_json(raw: &str, now: i64, days: Option<i64>) -> Option<Self> {
        let mut left: Self = serde_json::from_str(raw).ok()?;
        let open = std::mem::take(&mut left.open);
        left.closed.extend(open.into_iter().map(|window| LeftWindow { at: now, ..window }));
        let oldest = days.map_or(i64::MIN, |days| now - days * DAY);
        left.closed.retain(|window| window.at >= oldest && window.has_something());
        left.keep_few();
        Some(left)
    }

    /// The one window that a Sonari from before this file kept, in its settings.
    pub fn from_settings(prefs: &SonariPreferences, now: i64) -> Self {
        let window = ReopenWindow {
            rect: prefs.window_rect,
            tabs: prefs.session.clone(),
            stacks: prefs.session_stacks.clone(),
            front: prefs.pinned.len(),
            group: prefs.session_group,
            ..ReopenWindow::default()
        };
        let window = LeftWindow { window, at: now, ..LeftWindow::default() };
        Self { closed: Some(window).into_iter().filter(LeftWindow::has_something).collect(), ..Self::default() }
    }

    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    fn keep_few(&mut self) {
        self.closed.drain(..self.closed.len().saturating_sub(KEPT));
    }

    /// An open window is so now. Returns whether that is news.
    pub fn is_now(&mut self, window: LeftWindow) -> bool {
        match self.open.iter_mut().find(|known| known.number == window.number) {
            Some(known) if *known == window => return false,
            Some(known) => *known = window,
            None => self.open.push(window),
        }
        true
    }

    /// Window `number` closed at `now`.
    pub fn close(&mut self, number: u64, now: i64) {
        if let Some(window) = self.gone(number).filter(LeftWindow::has_something) {
            self.closed.push(LeftWindow { at: now, number: 0, ..window });
            self.keep_few();
        }
    }

    /// Window `number` is no more, its tabs being elsewhere.
    pub fn gone(&mut self, number: u64) -> Option<LeftWindow> {
        let at = self.open.iter().position(|known| known.number == number)?;
        Some(self.open.remove(at))
    }

    /// When the last window closed did, if there is one to open again.
    pub fn last_closed(&self) -> Option<i64> {
        self.closed.last().map(|window| window.at)
    }

    /// The last window closed, taken off the list.
    pub fn take_last(&mut self) -> Option<LeftWindow> {
        self.closed.pop()
    }

    /// The windows that closed with the last one, taken off the list.
    pub fn take_session(&mut self) -> Vec<LeftWindow> {
        let Some(last) = self.last_closed() else {
            return Vec::new();
        };
        let from = self.closed.iter().rposition(|window| last - window.at > TOGETHER).map_or(0, |n| n + 1);
        self.closed.split_off(from)
    }

    /// `windows`, which a Sonari that started again left to this one, with the tabs closed in each.
    /// They are off the list: they are open.
    pub fn started_again(&mut self, windows: Vec<ReopenWindow>) -> Vec<LeftWindow> {
        if windows.is_empty() {
            return Vec::new();
        }
        let mut session = self.take_session();
        let mut with_closed = |window: ReopenWindow| {
            let same = |left: &LeftWindow| left.window.tabs == window.tabs && left.window.group == window.group;
            let left = session.iter().position(same).map(|n| session.remove(n)).unwrap_or_default();
            LeftWindow { window, ..left }
        };
        windows.into_iter().map(&mut with_closed).collect()
    }

    /// The history of `profile` from `since` on was cleared, or all of it: what closed since then goes
    /// too.
    pub fn forget(&mut self, profile: &str, since: Option<i64>) {
        let before = |at: i64| since.is_some_and(|since| at < since);
        self.closed.retain(|window| window.window.profile != profile || before(window.at));
        for window in self.closed.iter_mut().chain(&mut self.open).filter(|window| window.window.profile == profile) {
            window.closed.retain(|tab| before(tab.when));
        }
    }

    /// Those of profiles that `there` says are gone go too.
    pub fn keep_profiles(&mut self, there: impl Fn(&str) -> bool) {
        self.closed.retain(|window| there(&window.window.profile));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(number: u64, tabs: &[&str]) -> LeftWindow {
        let tabs = tabs.iter().map(|url| url.to_string()).collect();
        LeftWindow { window: ReopenWindow { tabs, ..ReopenWindow::default() }, number, ..LeftWindow::default() }
    }

    fn closed(url: &str, when: i64) -> Closed {
        Closed { url: url.into(), group: None, at: 0, when }
    }

    fn tabs(left: &[LeftWindow]) -> Vec<&str> {
        left.iter().flat_map(|left| &left.window.tabs).map(String::as_str).collect()
    }

    #[test]
    fn the_last_window_closed_comes_first_and_an_empty_one_is_not_kept() {
        let mut left = LeftWindows::default();
        assert!(left.is_now(window(1, &["https://a.com/"])) && left.is_now(window(2, &["https://b.com/"])));
        assert!(!left.is_now(window(2, &["https://b.com/"])), "nothing new");
        assert!(left.is_now(window(3, &[crate::sonari::START_URL])));
        for (number, now) in [(1, 100), (3, 101), (2, 200), (9, 300)] {
            left.close(number, now);
        }
        assert_eq!(left.last_closed(), Some(200));
        assert_eq!(left.take_last().unwrap().window.tabs, ["https://b.com/"]);
        assert_eq!(left.take_last().unwrap().window.tabs, ["https://a.com/"]);
        assert_eq!(left.take_last(), None);
        // One whose tabs all went to another window was not closed.
        left.is_now(window(4, &["https://c.com/"]));
        left.gone(4);
        left.close(4, 400);
        assert_eq!(left, LeftWindows::default());
    }

    #[test]
    fn only_a_few_are_kept() {
        let mut left = LeftWindows::default();
        for n in 0..KEPT as u64 + 3 {
            left.is_now(window(n, &[&format!("https://{n}.com/")]));
            left.close(n, n as i64 * 60);
        }
        assert_eq!(left.closed.len(), KEPT);
        assert_eq!(left.closed[0].window.tabs, ["https://3.com/"]);
    }

    #[test]
    fn a_session_is_what_closed_together_or_had_no_time_to() {
        let mut left = LeftWindows::default();
        for n in 1..=3 {
            left.is_now(window(n, &[&format!("https://{n}.com/")]));
        }
        for (number, now) in [(1, 100), (2, 500), (3, 505)] {
            left.close(number, now);
        }
        let raw = left.to_json().unwrap();
        assert_eq!(tabs(&left.take_session()), ["https://2.com/", "https://3.com/"]);
        assert_eq!(tabs(&left.take_session()), ["https://1.com/"]);
        assert!(left.take_session().is_empty());

        // The PC lost its power: the window open then is the session, not the ones closed before.
        let mut left = LeftWindows::from_json(&raw, 600, None).unwrap();
        left.is_now(window(1, &["https://open.com/"]));
        let mut left = LeftWindows::from_json(&left.to_json().unwrap(), 9_000, None).unwrap();
        assert_eq!(tabs(&left.take_session()), ["https://open.com/"]);
        assert_eq!(left.last_closed(), Some(505));
    }

    #[test]
    fn those_older_than_the_history_kept_are_not_read() {
        let mut left = LeftWindows::default();
        for (number, now) in [(1, 0), (2, 2 * DAY)] {
            left.is_now(window(number, &["https://a.com/"]));
            left.close(number, now);
        }
        let raw = left.to_json().unwrap();
        assert_eq!(LeftWindows::from_json(&raw, 2 * DAY + 5, Some(1)).unwrap().closed.len(), 1);
        assert_eq!(LeftWindows::from_json(&raw, 2 * DAY + 5, None).unwrap().closed.len(), 2);
        assert_eq!(LeftWindows::from_json("not it", 0, None), None);
    }

    #[test]
    fn the_settings_of_an_older_sonari_have_its_last_window() {
        let prefs = SonariPreferences { session: vec!["https://a.com/".into()], pinned: vec!["https://p.com/".into()], ..Default::default() };
        let mut left = LeftWindows::from_settings(&prefs, 7);
        let window = left.take_last().unwrap();
        assert_eq!((window.window.tabs, window.window.front, window.at), (prefs.session, 1, 7));
        assert_eq!(LeftWindows::from_settings(&SonariPreferences::default(), 7), LeftWindows::default());
    }

    #[test]
    fn started_again_the_windows_are_open_and_know_what_was_closed_in_them() {
        let mut left = LeftWindows::default();
        for (number, url) in [(1, "https://a.com/"), (2, "https://b.com/")] {
            left.is_now(LeftWindow { closed: vec![closed("https://gone.com/", number)], ..window(number as u64, &[url]) });
            left.close(number as u64, 100);
        }
        let again = [window(0, &["https://b.com/"]).window, window(0, &["https://new.com/"]).window];
        let again = left.started_again(again.to_vec());
        assert_eq!(tabs(&again), ["https://b.com/", "https://new.com/"]);
        assert_eq!((again[0].closed.len(), again[1].closed.len()), (1, 0));
        assert_eq!(left.last_closed(), None, "none of them opens twice");
        // Not started again: what was closed is still to be asked for.
        left.is_now(window(3, &["https://c.com/"]));
        left.close(3, 200);
        assert!(left.started_again(Vec::new()).is_empty() && left.last_closed() == Some(200));
    }

    #[test]
    fn clearing_the_history_takes_what_closed_since() {
        let mut left = LeftWindows::default();
        let both = || vec![closed("https://old.com/", 50), closed("https://late.com/", 150)];
        for number in 1..=3 {
            left.is_now(LeftWindow { closed: both(), ..window(number, &["https://a.com/"]) });
        }
        left.close(1, 90);
        left.close(2, 160);
        left.forget("", Some(100));
        assert_eq!(left.closed.len(), 1);
        assert!(left.closed.iter().chain(&left.open).all(|window| window.closed == [closed("https://old.com/", 50)]));
        left.forget("", None);
        assert!(left.closed.is_empty() && left.open[0].closed.is_empty());
        assert_eq!(left.open[0].window.tabs, ["https://a.com/"], "it is open");
    }
}

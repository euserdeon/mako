//! Tab Groups: sets of tabs with a name, kept across launches, as Safari's.
//!
//! The groups belong to Sonari and not to a window: every window has the same ones ([`TabGroups`]).
//! A window shows the tabs of one group, or its own; the sets it showed before wait behind with
//! their pages ([`TabSet`]), so that coming back loads nothing. What a window does to a group is
//! told to the list ([`Tabs::tell`]), and the other windows that hold it hear it ([`Tabs::hear`]).

use serde::{Deserialize, Serialize};

use super::drops::StackMark;
use super::open_tabs::OpenTab;
use super::{BLANK_URL, OwnPage, Tab, Tabs, own_page};

pub type GroupId = u64;

/// The most a group's name has.
pub const NAME_MOST: usize = 200;

/// Whether `url` is a tab with nothing in it yet: the Start Page.
pub fn is_start(url: &str) -> bool {
    url.is_empty() || url.eq_ignore_ascii_case(BLANK_URL) || own_page(url) == Some(OwnPage::NewTab)
}

/// A tab of a group, as it is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GroupTab {
    /// Its number among all the groups' tabs: the same one in every window that shows it.
    pub key: u64,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub stack: StackMark,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabGroup {
    pub id: GroupId,
    pub name: String,
    pub tabs: Vec<GroupTab>,
    /// The tab last in front of it.
    pub front: Option<u64>,
}

impl TabGroup {
    /// Whether it has nothing to lose: no page, only Start Pages.
    pub fn is_empty(&self) -> bool {
        self.tabs.iter().all(|t| is_start(&t.url))
    }

    /// Its pages, without the Start Pages.
    pub fn pages(&self) -> impl Iterator<Item = &GroupTab> {
        self.tabs.iter().filter(|t| !is_start(&t.url))
    }
}

/// Every Tab Group, in the sidebar's order (`sonari-groups.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabGroups {
    groups: Vec<TabGroup>,
    /// The last number given, to a group or a tab.
    last: u64,
}

/// What [`Tabs::tell`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Told {
    Same,
    /// Only what the window shows of it: a title, the tab in front.
    Looks,
    /// Where its tabs are.
    Went,
    /// Its tabs: which there are, their order, pinned or stacked.
    Tabs,
}

impl TabGroups {
    pub fn from_json(raw: &str) -> Option<Self> {
        let mut groups: Self = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
        groups.sanitize();
        Some(groups)
    }

    pub fn to_json_pretty(&self) -> Option<String> {
        serde_json::to_string_pretty(self).ok()
    }

    /// No two things with one number, whatever the file says.
    fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let highest = self.groups.iter().flat_map(|g| std::iter::once(g.id).chain(g.tabs.iter().map(|t| t.key))).max();
        self.last = self.last.max(highest.unwrap_or(0));
        for group in &mut self.groups {
            if group.id == 0 || !seen.insert(group.id) {
                self.last += 1;
                group.id = self.last;
                seen.insert(group.id);
            }
            for tab in &mut group.tabs {
                if tab.key == 0 || !seen.insert(tab.key) {
                    self.last += 1;
                    tab.key = self.last;
                    seen.insert(tab.key);
                }
            }
            // The pinned ones first, as in every window.
            group.tabs.sort_by_key(|t| !t.pinned);
            if group.front.is_some_and(|front| !group.tabs.iter().any(|t| t.key == front)) {
                group.front = None;
            }
        }
    }

    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    pub fn all(&self) -> &[TabGroup] {
        &self.groups
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn get(&self, id: GroupId) -> Option<&TabGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    fn get_mut(&mut self, id: GroupId) -> Option<&mut TabGroup> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    pub fn index_of(&self, id: GroupId) -> Option<usize> {
        self.groups.iter().position(|g| g.id == id)
    }

    /// The name of a group nobody named yet: `word`, or `word 1` when there is one.
    pub fn untitled(&self, word: &str) -> String {
        let taken = |name: &str| self.groups.iter().any(|g| g.name == name);
        if !taken(word) {
            return word.to_string();
        }
        (1..).map(|n| format!("{word} {n}")).find(|name| !taken(name)).unwrap_or_default()
    }

    /// A new group with no tabs, before all the others.
    pub fn create(&mut self, name: String) -> GroupId {
        let id = self.number();
        self.groups.insert(0, TabGroup { id, name, ..TabGroup::default() });
        id
    }

    /// Takes in the pages another browser had open as tabs of the group called `name`, made when
    /// there is none. A page it has already is not taken twice.
    pub fn take_in(&mut self, name: &str, pages: Vec<OpenTab>) -> GroupId {
        let id = self.groups.iter().find(|g| g.name == name).map(|g| g.id).unwrap_or_else(|| self.create(name.to_string()));
        for page in pages {
            let key = self.number();
            if let Some(group) = self.get_mut(id).filter(|g| !g.tabs.iter().any(|t| t.url == page.url)) {
                group.tabs.push(GroupTab { key, url: page.url, title: page.title, ..GroupTab::default() });
            }
        }
        id
    }

    /// Names group `id`. A name with nothing in it changes nothing.
    pub fn rename(&mut self, id: GroupId, name: &str) -> bool {
        let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME_MOST).collect();
        match self.get_mut(id) {
            Some(group) if !name.is_empty() && group.name != name => {
                group.name = name;
                true
            }
            _ => false,
        }
    }

    pub fn remove(&mut self, id: GroupId) -> Option<TabGroup> {
        self.index_of(id).map(|at| self.groups.remove(at))
    }

    /// Puts group `id` just before the one at `before` now, or last. Returns whether it moved.
    pub fn move_before(&mut self, id: GroupId, before: usize) -> bool {
        let Some(from) = self.index_of(id) else {
            return false;
        };
        let to = if before > from { before - 1 } else { before }.min(self.groups.len() - 1);
        if to == from {
            return false;
        }
        let group = self.groups.remove(from);
        self.groups.insert(to, group);
        true
    }

    /// The group after `from` (`step` 1) or before it (-1), with the window's own tabs, `None`,
    /// before the first: around and around. `from` itself when there is no other.
    pub fn step(&self, from: Option<GroupId>, step: isize) -> Option<GroupId> {
        let at = from.and_then(|id| self.index_of(id)).map_or(0, |n| n + 1);
        let next = (at as isize + step).rem_euclid(self.groups.len() as isize + 1) as usize;
        next.checked_sub(1).map(|n| self.groups[n].id)
    }
}

/// Tabs a window has that are not in front: those of a group, or its own while a group is.
#[derive(Clone, Debug, Default)]
pub struct TabSet {
    group: Option<GroupId>,
    tabs: Vec<Tab>,
    active: usize,
}

impl TabSet {
    pub fn group(&self) -> Option<GroupId> {
        self.group
    }

    pub fn all(&self) -> &[Tab] {
        &self.tabs
    }

    pub(super) fn all_mut(&mut self) -> &mut [Tab] {
        &mut self.tabs
    }

    pub fn active_id(&self) -> Option<u64> {
        self.tabs.get(self.active).map(|t| t.id)
    }

    /// Takes tab `id` out, the one after it coming to its front as [`Tabs::close`] does.
    fn remove(&mut self, id: u64) -> Option<(usize, Tab)> {
        let at = self.tabs.iter().position(|t| t.id == id)?;
        let tab = self.tabs.remove(at);
        if at < self.active || (at == self.active && self.active >= self.tabs.len()) {
            self.active = self.active.saturating_sub(1);
        }
        Some((at, tab))
    }
}

/// What a window last knew of where a tab of a group is. A page may answer the list's address with
/// another of its own: that is no news, and no reason to load it again.
#[derive(Clone, Debug, Default)]
pub struct Address {
    /// Here.
    seen: String,
    /// In the list.
    listed: String,
}

/// What [`Tabs::hear`] did to a window's tabs, for their pages to follow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heard {
    /// New here, with no page yet.
    pub opened: Vec<u64>,
    /// Gone from here.
    pub closed: Vec<u64>,
    /// At another address.
    pub moved_on: Vec<u64>,
    /// Whether anything at all is different.
    pub changed: bool,
}

impl Tabs {
    /// The group in front, `None` for the window's own tabs.
    pub fn group(&self) -> Option<GroupId> {
        self.group
    }

    pub fn behind(&self) -> &[TabSet] {
        &self.behind
    }

    /// Whether this window has the tabs of `group`, in front or behind.
    pub fn holds(&self, group: Option<GroupId>) -> bool {
        self.group == group || self.behind.iter().any(|s| s.group == group)
    }

    /// The tabs of `group` here and which one is in front of them.
    pub fn set(&self, group: Option<GroupId>) -> Option<(&[Tab], usize)> {
        if self.group == group {
            return Some((&self.tabs, self.active));
        }
        self.behind.iter().find(|s| s.group == group).map(|s| (s.tabs.as_slice(), s.active))
    }

    fn set_mut(&mut self, group: Option<GroupId>) -> Option<&mut Vec<Tab>> {
        if self.group == group {
            return Some(&mut self.tabs);
        }
        self.behind.iter_mut().find(|s| s.group == group).map(|s| &mut s.tabs)
    }

    /// The window's own tabs, whichever are in front.
    pub fn own(&self) -> &[Tab] {
        self.set(None).map_or(&[], |(tabs, _)| tabs)
    }

    /// Every tab of the window: those in front, and those behind.
    pub fn everything(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().chain(self.behind.iter().flat_map(|s| s.tabs.iter()))
    }

    /// The group tab `id` is of, `Some(None)` for one of the window's own.
    pub fn group_of(&self, id: u64) -> Option<Option<GroupId>> {
        if self.index_of(id).is_some() {
            return Some(self.group);
        }
        self.behind.iter().find(|s| s.tabs.iter().any(|t| t.id == id)).map(|s| s.group)
    }

    /// Takes in what is kept of `group`, behind the tabs in front. Returns the tabs' ids: they have
    /// no page yet.
    pub fn load(&mut self, group: &TabGroup) -> Vec<u64> {
        if self.holds(Some(group.id)) {
            return Vec::new();
        }
        let mut set = TabSet { group: Some(group.id), ..TabSet::default() };
        for kept in &group.tabs {
            let tab = self.kept_tab(kept);
            set.tabs.push(tab);
        }
        set.active = group.front.and_then(|front| group.tabs.iter().position(|t| t.key == front)).unwrap_or(0);
        let ids = set.tabs.iter().map(|t| t.id).collect();
        self.behind.push(set);
        ids
    }

    fn kept_tab(&mut self, kept: &GroupTab) -> Tab {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let mut tab = Tab::new(id, &kept.url);
        tab.title.clone_from(&kept.title);
        tab.pinned = kept.pinned;
        tab.stack = kept.stack;
        tab.key = kept.key;
        self.heard.insert(id, Address { seen: kept.url.clone(), listed: kept.url.clone() });
        tab
    }

    /// Brings the tabs of `group` to the front; the others wait behind. The window has to hold them
    /// ([`Tabs::load`]), but for a new group, which starts with none.
    pub fn switch(&mut self, group: Option<GroupId>) -> bool {
        if self.group == group {
            return false;
        }
        let next = match self.behind.iter().position(|s| s.group == group) {
            Some(at) => self.behind.remove(at),
            None => TabSet { group, ..TabSet::default() },
        };
        let last = TabSet {
            group: std::mem::replace(&mut self.group, next.group),
            tabs: std::mem::replace(&mut self.tabs, next.tabs),
            active: std::mem::replace(&mut self.active, next.active),
        };
        self.behind.push(last);
        true
    }

    /// Lets go of the tabs of `group`, which wait behind. Returns their ids.
    pub fn drop_set(&mut self, group: Option<GroupId>) -> Vec<u64> {
        let Some(at) = self.behind.iter().position(|s| s.group == group) else {
            return Vec::new();
        };
        let ids: Vec<u64> = self.behind.remove(at).tabs.iter().map(|t| t.id).collect();
        for id in &ids {
            self.heard.remove(id);
        }
        ids
    }

    /// Moves tab `id` to the end of the tabs of `group`, which the window has to hold, without
    /// bringing it or them to the front. A pinned tab stays where it is.
    pub fn move_to_group(&mut self, id: u64, group: Option<GroupId>) -> bool {
        if self.group_of(id).is_none_or(|from| from == group) || !self.holds(group) || self.get(id).is_none_or(|t| t.pinned) {
            return false;
        }
        let Some(mut tab) = self.take(id) else {
            return false;
        };
        // What it is stacked with stays behind.
        tab.stack = StackMark::Auto;
        if let Some(set) = self.set_mut(group) {
            set.push(tab);
        }
        true
    }

    /// Opens a tab on `url` at the end of the tabs of `group`, behind. Returns its id.
    pub fn open_in(&mut self, group: Option<GroupId>, url: &str) -> Option<u64> {
        self.holds(group).then_some(())?;
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let tab = Tab::new(id, url);
        self.set_mut(group)?.push(tab);
        Some(id)
    }

    /// The tab of `group` that the list knows as `key`.
    pub fn with_key(&self, group: GroupId, key: u64) -> Option<u64> {
        self.set(Some(group))?.0.iter().find(|t| t.key == key).map(|t| t.id)
    }

    pub(super) fn close_behind(&mut self, id: u64) -> bool {
        for set in &mut self.behind {
            let group = set.group;
            if let Some((at, tab)) = set.remove(id) {
                self.heard.remove(&id);
                self.remember_closed(tab, group, at);
                return true;
            }
        }
        false
    }

    /// Does `what` as if the tabs of `group` were the ones in front, which stay so. Nothing when the
    /// window does not hold it.
    pub fn within<R>(&mut self, group: Option<GroupId>, what: impl FnOnce(&mut Self) -> R) -> Option<R> {
        self.holds(group).then_some(())?;
        let front = self.group;
        self.switch(group);
        let out = what(self);
        self.switch(front);
        Some(out)
    }

    /// The tabs closed in a group that is no more are not to come back.
    pub fn forget_group(&mut self, group: GroupId) {
        self.closed.retain(|c| c.group != Some(group));
    }

    /// Writes into `groups` what this window's tabs of each of them are now. `speaks` says of which
    /// ones where its pages went counts: with two windows on a group, only the one in use does, or
    /// two pages that answer one address differently would send each other on for ever. Returns the
    /// groups that are different.
    pub fn tell(&mut self, groups: &mut TabGroups, speaks: impl Fn(GroupId) -> bool) -> Vec<(GroupId, Told)> {
        let mut out = Vec::new();
        if self.group.is_none() && self.behind.is_empty() {
            return out;
        }
        for set in 0..=self.behind.len() {
            let (group, tabs, active) = match set.checked_sub(1) {
                None => (self.group, &mut self.tabs, self.active),
                Some(n) => {
                    let set = &mut self.behind[n];
                    (set.group, &mut set.tabs, set.active)
                }
            };
            let Some(kept) = group.and_then(|id| groups.groups.iter_mut().find(|g| g.id == id)) else {
                continue;
            };
            let speaks = speaks(kept.id);
            let mut told = Told::Same;
            let mut now = Vec::with_capacity(tabs.len());
            for tab in tabs.iter_mut() {
                let known = kept.tabs.iter().find(|t| t.key == tab.key && tab.key != 0);
                if known.is_none() {
                    groups.last += 1;
                    tab.key = groups.last;
                }
                // Only what changed here since is news.
                let went = self.heard.get(&tab.id).is_none_or(|a| a.seen != tab.url);
                let (url, title) = match known {
                    Some(known) if !(went && speaks) => {
                        let same = known.url == tab.url;
                        (known.url.clone(), if speaks && same { tab.title.clone() } else { known.title.clone() })
                    }
                    _ => (tab.url.clone(), tab.title.clone()),
                };
                if went || self.heard.get(&tab.id).is_none_or(|a| a.listed != url) {
                    self.heard.insert(tab.id, Address { seen: tab.url.clone(), listed: url.clone() });
                }
                now.push(GroupTab { key: tab.key, url, title, pinned: tab.pinned, stack: tab.stack });
            }
            let front = if speaks || kept.front.is_none() { tabs.get(active).map(|t| t.key) } else { kept.front };
            let same = |a: &GroupTab, b: &GroupTab| a.key == b.key && a.pinned == b.pinned && a.stack == b.stack;
            if now.len() != kept.tabs.len() || !now.iter().zip(&kept.tabs).all(|(a, b)| same(a, b)) {
                told = Told::Tabs;
            } else if now.iter().zip(&kept.tabs).any(|(a, b)| a.url != b.url) {
                told = Told::Went;
            } else if front != kept.front || now.iter().zip(&kept.tabs).any(|(a, b)| a.title != b.title) {
                told = Told::Looks;
            }
            if told != Told::Same {
                kept.tabs = now;
                kept.front = front;
                out.push((kept.id, told));
            }
        }
        out
    }

    /// Makes this window's tabs of `group` those another window told of. The tabs that are only here
    /// yet stay; the one in front stays so while it is there.
    pub fn hear(&mut self, group: &TabGroup) -> Heard {
        let mut heard = Heard::default();
        let Some((tabs, active)) = self.set(Some(group.id)) else {
            return heard;
        };
        let front = tabs.get(active).map(|t| t.id);
        let mut mine: Vec<Tab> = tabs.to_vec();
        let before: Vec<u64> = mine.iter().map(|t| t.id).collect();
        let mut next: Vec<Tab> = Vec::with_capacity(group.tabs.len());
        for kept in &group.tabs {
            let Some(at) = mine.iter().position(|t| t.key == kept.key) else {
                let tab = self.kept_tab(kept);
                heard.opened.push(tab.id);
                next.push(tab);
                continue;
            };
            let mut tab = mine.remove(at);
            if self.heard.get(&tab.id).is_none_or(|a| a.listed != kept.url) {
                if tab.url != kept.url {
                    tab.url.clone_from(&kept.url);
                    heard.moved_on.push(tab.id);
                }
                self.heard.insert(tab.id, Address { seen: kept.url.clone(), listed: kept.url.clone() });
            }
            if tab.url == kept.url && tab.title != kept.title && !kept.title.is_empty() && tab.title.is_empty() {
                tab.title.clone_from(&kept.title);
                heard.changed = true;
            }
            heard.changed |= tab.pinned != kept.pinned || tab.stack != kept.stack;
            tab.pinned = kept.pinned;
            tab.stack = kept.stack;
            next.push(tab);
        }
        for tab in mine {
            if tab.key == 0 {
                next.push(tab);
            } else {
                heard.closed.push(tab.id);
                self.heard.remove(&tab.id);
            }
        }
        // Where the one in front is now; gone, the one that took its place.
        let place = front.and_then(|id| next.iter().position(|t| t.id == id));
        let active = place.unwrap_or_else(|| active.min(next.len().saturating_sub(1)));
        heard.changed |= !heard.moved_on.is_empty() || next.iter().map(|t| t.id).ne(before);
        if self.group == Some(group.id) {
            self.tabs = next;
            self.active = active;
        } else if let Some(set) = self.behind.iter_mut().find(|s| s.group == Some(group.id)) {
            set.tabs = next;
            set.active = active;
        }
        heard
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sonari::{SonariPreferences, START_URL};

    fn urls(tabs: &[Tab]) -> Vec<&str> {
        tabs.iter().map(|t| t.url.as_str()).collect()
    }

    fn window(first: u64, pages: &[&str]) -> Tabs {
        let mut tabs = Tabs::numbered_from(first);
        for url in pages {
            tabs.open(url, true);
        }
        tabs
    }

    /// A group with `pages`, made in `tabs`, which shows it.
    fn grouped(groups: &mut TabGroups, tabs: &mut Tabs, name: &str, pages: &[&str]) -> GroupId {
        let id = groups.create(name.into());
        tabs.switch(Some(id));
        for url in pages {
            tabs.open(url, true);
        }
        tabs.tell(groups, |_| true);
        id
    }

    #[test]
    fn groups_round_trip_and_files_of_before_or_broken_ones_load() {
        let mut groups = TabGroups::default();
        let mut tabs = window(1, &["https://own.com/"]);
        let work = grouped(&mut groups, &mut tabs, "Work", &["https://a.com/", "https://b.com/"]);
        tabs.set_pinned(tabs.all()[1].id, true);
        tabs.tell(&mut groups, |_| true);
        let back = TabGroups::from_json(&groups.to_json_pretty().unwrap()).unwrap();
        assert_eq!(back, groups);
        assert_eq!(back.get(work).unwrap().tabs[0].url, "https://b.com/", "pinned, so first");
        assert!(back.get(work).unwrap().tabs[0].pinned);

        assert_eq!(TabGroups::from_json("{}"), Some(TabGroups::default()));
        assert_eq!(TabGroups::from_json("nothing"), None);
        // One written by hand: no numbers, or the same one twice.
        let odd = TabGroups::from_json(
            r#"{"groups":[{"name":"A","tabs":[{"url":"https://x.com/","later":1},{"key":7,"url":"https://y.com/","pinned":true}],"front":99},{"id":7,"name":"B"}]}"#,
        )
        .unwrap();
        let mut numbers: Vec<u64> = odd.all().iter().flat_map(|g| std::iter::once(g.id).chain(g.tabs.iter().map(|t| t.key))).collect();
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), 4, "each its own");
        assert!(!numbers.contains(&0));
        assert_eq!(odd.all()[0].front, None);
        assert_eq!(odd.all()[0].tabs[0].url, "https://y.com/");
    }

    #[test]
    fn preferences_of_before_groups_load_with_none_in_front() {
        let old = SonariPreferences::from_json(r#"{"session":["https://a.com/"]}"#).unwrap();
        assert_eq!(old.session_group, None);
        let prefs = SonariPreferences { session_group: Some(3), ..old };
        assert_eq!(SonariPreferences::from_json(&prefs.to_json_pretty().unwrap()), Some(prefs));
    }

    #[test]
    fn another_browsers_tabs_join_the_group_called_after_it() {
        let page = |url: &str| OpenTab { url: url.into(), title: "T".into() };
        let mut groups = TabGroups::default();
        let other = groups.create("Trip".into());
        let id = groups.take_in("Brave", vec![page("https://a.com/"), page("https://b.com/"), page("https://a.com/")]);
        assert_eq!(groups.index_of(id), Some(0));
        // Shown in a window, and brought again: only what is new to it, and the window hears of it.
        let mut tabs = window(1, &["https://own.com/"]);
        tabs.load(groups.get(id).expect("the group"));
        assert_eq!(groups.take_in("Brave", vec![page("https://b.com/"), page("https://c.com/")]), id);
        tabs.hear(groups.get(id).expect("the group"));
        let (held, _) = tabs.set(Some(id)).expect("held");
        assert_eq!(urls(held), ["https://a.com/", "https://b.com/", "https://c.com/"]);
        assert!(groups.get(other).expect("the other").tabs.is_empty());
        let kept = TabGroups::from_json(&groups.to_json_pretty().expect("json")).expect("read again");
        assert_eq!(kept, groups);
    }

    #[test]
    fn a_new_group_goes_first_and_the_unnamed_are_numbered() {
        let mut groups = TabGroups::default();
        let one = groups.untitled("Untitled");
        assert_eq!(one, "Untitled");
        let first = groups.create(one);
        let two = groups.untitled("Untitled");
        assert_eq!(two, "Untitled 1");
        let second = groups.create(two);
        assert_eq!(groups.untitled("Untitled"), "Untitled 2");
        assert_eq!(groups.all().iter().map(|g| g.id).collect::<Vec<_>>(), [second, first]);
        assert!(groups.rename(first, "  Trip   to\nRome "));
        assert_eq!(groups.get(first).unwrap().name, "Trip to Rome");
        assert!(!groups.rename(first, "   "), "a name of nothing is no name");
        assert!(!groups.rename(first, "Trip to Rome"));
        assert_eq!(groups.untitled("Untitled"), "Untitled");
    }

    #[test]
    fn groups_move_among_themselves_and_step_around_with_the_windows_own() {
        let mut groups = TabGroups::default();
        let ids: Vec<u64> = ["c", "b", "a"].iter().map(|n| groups.create((*n).into())).collect();
        let [c, b, a] = ids[..] else { unreachable!() };
        let order = |g: &TabGroups| g.all().iter().map(|g| g.name.clone()).collect::<String>();
        assert_eq!(order(&groups), "abc");
        assert!(!groups.move_before(a, 0) && !groups.move_before(a, 1), "where it is");
        assert!(groups.move_before(a, 3));
        assert_eq!(order(&groups), "bca");
        assert!(groups.move_before(a, 0));
        assert!(groups.move_before(c, 1));
        assert_eq!(order(&groups), "acb");
        assert_eq!(groups.step(None, 1), Some(a));
        assert_eq!(groups.step(Some(a), -1), None, "the window's own");
        assert_eq!(groups.step(None, -1), Some(b));
        assert_eq!(groups.step(Some(b), 1), None);
        assert!(groups.remove(c).is_some() && groups.remove(c).is_none());
        assert_eq!(TabGroups::default().step(None, 1), None);
    }

    #[test]
    fn switching_keeps_every_tab_with_its_number_and_its_place() {
        let mut groups = TabGroups::default();
        let mut tabs = window(1, &["https://own.com/", "https://two.com/"]);
        tabs.select(0);
        let own: Vec<u64> = tabs.all().iter().map(|t| t.id).collect();
        let work = grouped(&mut groups, &mut tabs, "Work", &["https://a.com/", "https://b.com/"]);
        let there: Vec<u64> = tabs.all().iter().map(|t| t.id).collect();
        assert_eq!(tabs.group(), Some(work));
        assert_eq!(urls(tabs.own()), ["https://own.com/", "https://two.com/"]);
        assert_eq!(tabs.everything().count(), 4);
        assert_eq!(tabs.group_of(own[0]), Some(None));
        assert_eq!(tabs.group_of(there[1]), Some(Some(work)));
        // Its page goes on behind: what it says is still about it.
        tabs.get_mut(own[1]).unwrap().title = "Two".into();
        assert!(tabs.switch(None) && !tabs.switch(None));
        assert_eq!(tabs.active_id(), Some(own[0]), "the one that was in front");
        assert_eq!(tabs.all()[1].title, "Two");
        assert!(tabs.switch(Some(work)));
        assert_eq!(tabs.all().iter().map(|t| t.id).collect::<Vec<_>>(), there);
        assert_eq!(tabs.active_id(), Some(there[1]));
    }

    #[test]
    fn a_group_held_nowhere_loads_with_its_front_tab_and_only_once() {
        let mut groups = TabGroups::default();
        let mut one = window(1, &["https://own.com/"]);
        let work = grouped(&mut groups, &mut one, "Work", &["https://a.com/", "https://b.com/", "https://c.com/"]);
        one.select(1);
        assert_eq!(one.tell(&mut groups, |_| true), [(work, Told::Looks)]);
        let mut two = window(1 << 32, &["https://z.com/"]);
        let ids = two.load(groups.get(work).unwrap());
        assert_eq!(ids.len(), 3);
        assert!(two.load(groups.get(work).unwrap()).is_empty());
        two.switch(Some(work));
        assert_eq!(two.active().unwrap().url, "https://b.com/");
        assert!(two.tell(&mut groups, |_| true).is_empty(), "nothing new in it");
        assert!(ids.iter().all(|id| *id > 1 << 31));
    }

    #[test]
    fn a_tab_moves_to_the_end_of_a_group_and_the_window_stays() {
        let mut groups = TabGroups::default();
        let mut tabs = window(1, &["https://own.com/", "https://two.com/", "https://pin.com/"]);
        let ids: Vec<u64> = tabs.all().iter().map(|t| t.id).collect();
        tabs.set_pinned(ids[2], true);
        let work = grouped(&mut groups, &mut tabs, "Work", &["https://a.com/"]);
        tabs.switch(None);
        assert!(!tabs.move_to_group(ids[2], Some(work)), "a pinned tab is not moved");
        assert!(!tabs.move_to_group(ids[0], None), "it is there already");
        assert!(!tabs.move_to_group(ids[0], Some(99)));
        assert!(tabs.move_to_group(ids[0], Some(work)));
        assert_eq!(tabs.group(), None);
        assert_eq!(urls(tabs.set(Some(work)).unwrap().0), ["https://a.com/", "https://own.com/"]);
        assert_eq!(tabs.closed().count(), 0, "it was not closed");
        assert_eq!(tabs.tell(&mut groups, |_| true), [(work, Told::Tabs)]);
        assert_eq!(groups.get(work).unwrap().tabs.len(), 2);
        // And back, from behind, with no number of the list's left on it.
        assert!(tabs.move_to_group(ids[0], None));
        assert_eq!(tabs.get(ids[0]).unwrap().key, 0);
        tabs.tell(&mut groups, |_| true);
        assert_eq!(groups.get(work).unwrap().tabs.len(), 1);
    }

    #[test]
    fn a_tab_closed_in_a_group_is_opened_again_there() {
        let mut groups = TabGroups::default();
        let mut tabs = window(1, &["https://own.com/"]);
        let work = grouped(&mut groups, &mut tabs, "Work", &["https://a.com/", "https://b.com/", "https://c.com/"]);
        let ids: Vec<u64> = tabs.all().iter().map(|t| t.id).collect();
        tabs.close(ids[0]);
        tabs.switch(None);
        // One behind closes itself, and nothing in front moves.
        let front = tabs.active_id();
        assert!(tabs.close(ids[2]));
        assert_eq!(tabs.active_id(), front);
        let closed = tabs.take_closed_tab().unwrap();
        assert_eq!((closed.url.as_str(), closed.group, closed.at), ("https://c.com/", Some(work), 1));
        let closed = tabs.take_closed_tab().unwrap();
        assert_eq!((closed.url.as_str(), closed.group, closed.at), ("https://a.com/", Some(work), 0));
        assert_eq!(tabs.take_closed_tab(), None);
    }

    #[test]
    fn two_windows_on_a_group_have_the_same_tabs_each_with_its_own_in_front() {
        let mut groups = TabGroups::default();
        let mut one = window(1, &["https://own.com/"]);
        let work = grouped(&mut groups, &mut one, "Work", &["https://a.com/", "https://b.com/"]);
        let mut two = window(1 << 32, &["https://z.com/"]);
        two.load(groups.get(work).unwrap());
        two.switch(Some(work));
        two.select(0);
        assert_eq!(two.tell(&mut groups, |_| false), []);

        // A page gone elsewhere, then a tab opened too.
        let first = one.all()[0].id;
        one.get_mut(first).unwrap().url = "https://a.com/on-the-way".into();
        assert_eq!(one.tell(&mut groups, |_| true), [(work, Told::Went)]);
        one.open("https://c.com/", true);
        one.get_mut(first).unwrap().url = "https://a.com/next".into();
        assert_eq!(one.tell(&mut groups, |_| true), [(work, Told::Tabs)]);
        let heard = two.hear(groups.get(work).unwrap());
        assert!(heard.changed);
        assert_eq!((heard.opened.len(), heard.closed.len()), (1, 0));
        assert_eq!(heard.moved_on, [two.all()[0].id]);
        assert_eq!(urls(two.all()), ["https://a.com/next", "https://b.com/", "https://c.com/"]);
        assert_eq!(two.active_index(), 0, "its own one stays in front");
        assert_eq!(two.hear(groups.get(work).unwrap()), Heard::default(), "heard once");

        // Its page of that address went on by itself: it is not in use, so nobody follows it.
        two.get_mut(two.all()[0].id).unwrap().url = "https://a.com/next?session=2".into();
        assert_eq!(two.tell(&mut groups, |_| false), []);
        assert_eq!(groups.get(work).unwrap().tabs[0].url, "https://a.com/next");
        // Nor later, when it is.
        assert!(two.tell(&mut groups, |_| true).iter().all(|(_, told)| *told < Told::Went));
        assert_eq!(two.hear(groups.get(work).unwrap()).moved_on, [] as [u64; 0]);

        one.close(first);
        one.tell(&mut groups, |_| true);
        let gone = two.all()[0].id;
        let heard = two.hear(groups.get(work).unwrap());
        assert_eq!(heard.closed, [gone]);
        assert_eq!(two.active().unwrap().url, "https://b.com/", "the one after it");
        assert_eq!(two.closed().count(), 0, "closed there, not here");
    }

    #[test]
    fn a_tab_only_one_window_has_yet_is_not_lost_to_the_others_news() {
        let mut groups = TabGroups::default();
        let mut one = window(1, &["https://own.com/"]);
        let work = grouped(&mut groups, &mut one, "Work", &["https://a.com/"]);
        let mut two = window(1 << 32, &["https://z.com/"]);
        two.load(groups.get(work).unwrap());
        // Both open one before either is heard.
        one.open("https://one.com/", true);
        let popup = two.open_in(Some(work), "https://two.com/").unwrap();
        one.tell(&mut groups, |_| true);
        two.hear(groups.get(work).unwrap());
        assert!(two.get(popup).is_some());
        assert_eq!(two.tell(&mut groups, |_| false), [(work, Told::Tabs)]);
        one.hear(groups.get(work).unwrap());
        assert_eq!(urls(one.all()), ["https://a.com/", "https://one.com/", "https://two.com/"]);
    }

    #[test]
    fn what_is_done_to_a_set_behind_leaves_the_one_in_front_there() {
        let mut groups = TabGroups::default();
        let mut tabs = window(1, &["https://own.com/", "https://own.com/2"]);
        let front = tabs.active_id();
        let work = grouped(&mut groups, &mut tabs, "Work", &["https://a.com/", "https://b.com/", "https://c.com/"]);
        tabs.switch(None);
        let last = tabs.set(Some(work)).unwrap().0[2].id;
        assert_eq!(tabs.within(Some(work), |t| t.others(last)).unwrap().len(), 2);
        tabs.within(Some(work), |t| t.set_pinned(last, true)).unwrap();
        assert_eq!(tabs.set(Some(work)).unwrap().0[0].id, last, "pinned, it goes first");
        assert_eq!((tabs.group(), tabs.active_id()), (None, front));
        assert!(tabs.within(Some(work + 1), |_| ()).is_none(), "a group it does not hold");
        // Closed there it is remembered as that group's, until the group is no more.
        assert!(tabs.close(last));
        tabs.close(front.unwrap());
        assert_eq!(tabs.closed().count(), 2);
        tabs.forget_group(work);
        assert_eq!(tabs.closed().collect::<Vec<_>>(), ["https://own.com/2"]);
    }

    #[test]
    fn a_group_of_start_pages_has_nothing_to_lose() {
        assert!(is_start("") && is_start("about:blank") && is_start(START_URL));
        assert!(!is_start("https://a.com/") && !is_start("mako://settings"));
        let mut groups = TabGroups::default();
        let mut tabs = window(1, &["https://own.com/"]);
        let id = grouped(&mut groups, &mut tabs, "New", &[START_URL]);
        assert!(groups.get(id).unwrap().is_empty());
        tabs.open("https://a.com/", true);
        tabs.tell(&mut groups, |_| true);
        assert!(!groups.get(id).unwrap().is_empty());
        assert_eq!(groups.get(id).unwrap().pages().count(), 1);
        tabs.switch(None);
        assert_eq!(tabs.drop_set(Some(id)).len(), 2);
        assert!(!tabs.holds(Some(id)));
    }
}

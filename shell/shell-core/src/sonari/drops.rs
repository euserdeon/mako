//! Sonari's Drops: the tabs as round drops on a glass island, the tabs of one site stacked in
//! one drop, as the Dock's stacks hold files. What stacks with what is decided here; where the
//! drops go and how they look is the window's.

use serde::{Deserialize, Serialize};

use super::settings::site_key;
use super::{Tab, Tabs, is_own_page};

/// What a tab stacks with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StackMark {
    /// With the other tabs of its site.
    #[default]
    Auto,
    /// Taken out of a stack: with nothing, from then on.
    Alone,
    /// Stacked by hand with the tabs of the same number, whatever their sites.
    With(u64),
}

/// One drop: the tabs in it (their places in the window's tabs, in order) and whether it is a
/// pinned tab's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drop {
    pub tabs: Vec<usize>,
    pub pinned: bool,
}

impl Drop {
    pub fn holds(&self, index: usize) -> bool {
        self.tabs.contains(&index)
    }

    pub fn is_stack(&self) -> bool {
        self.tabs.len() > 1
    }
}

#[derive(PartialEq, Eq)]
enum Key {
    Site(String),
    Manual(u64),
}

fn key(tab: &Tab) -> Option<Key> {
    // A pinned tab and Sonari's own pages are drops of their own.
    if tab.pinned || is_own_page(&tab.url) {
        return None;
    }
    match tab.stack {
        StackMark::Auto => site_key(&tab.url).map(Key::Site),
        StackMark::Alone => None,
        StackMark::With(n) => Some(Key::Manual(n)),
    }
}

/// The drops of `tabs`, each where its first tab is.
pub fn drops(tabs: &[Tab]) -> Vec<Drop> {
    let mut out: Vec<Drop> = Vec::new();
    let mut keys: Vec<Option<Key>> = Vec::new();
    for (n, tab) in tabs.iter().enumerate() {
        let key = key(tab);
        if let Some(k) = &key
            && let Some(at) = keys.iter().position(|e| e.as_ref() == Some(k))
        {
            out[at].tabs.push(n);
            continue;
        }
        keys.push(key);
        out.push(Drop {
            tabs: vec![n],
            pinned: tab.pinned,
        });
    }
    out
}

/// The drop that holds tab `index`.
pub fn drop_of(drops: &[Drop], index: usize) -> Option<usize> {
    drops.iter().position(|d| d.holds(index))
}

impl Tabs {
    /// Stacks the tabs `moving` with the tabs `target` (a drop dropped on another): all of them
    /// take one number (the target's own when it has one, else its first tab's id), and the moving
    /// ones go right after the target's last tab. Pinned tabs never stack.
    pub fn stack_onto(&mut self, moving: &[u64], target: &[u64]) {
        let pinned = |id: &u64| self.get(*id).is_none_or(|t| t.pinned);
        if moving.is_empty() || target.is_empty() || moving.iter().chain(target).any(pinned) {
            return;
        }
        let number = target
            .iter()
            .find_map(|id| match self.get(*id)?.stack {
                StackMark::With(n) => Some(n),
                _ => None,
            })
            .unwrap_or(target[0]);
        for id in moving.iter().chain(target) {
            if let Some(tab) = self.get_mut(*id) {
                tab.stack = StackMark::With(number);
            }
        }
        let front = self.active_id();
        let mut taken: Vec<Tab> = Vec::new();
        for id in moving {
            if let Some(at) = self.index_of(*id) {
                taken.push(self.tabs.remove(at));
            }
        }
        let after = target.iter().filter_map(|id| self.index_of(*id)).max().map_or(self.tabs.len(), |at| at + 1);
        for (k, tab) in taken.into_iter().enumerate() {
            self.tabs.insert(after + k, tab);
        }
        if let Some(index) = front.and_then(|id| self.index_of(id)) {
            self.active = index;
        }
    }

    /// Takes tab `id` out of its stack, for good.
    pub fn take_out(&mut self, id: u64) {
        if let Some(tab) = self.get_mut(id) {
            tab.stack = StackMark::Alone;
        }
    }

    /// Sets tab `id`'s stack (a tab of the last session coming back).
    pub fn set_stack(&mut self, id: u64, mark: StackMark) {
        if let Some(tab) = self.get_mut(id) {
            tab.stack = mark;
        }
    }

    /// Moves the tabs `ids` (a whole drop), in their order, to just before tab `before` (to the
    /// end when None), keeping pinned tabs first and the same tab in front.
    pub fn move_before(&mut self, ids: &[u64], before: Option<u64>) {
        if ids.is_empty() || before.is_some_and(|b| ids.contains(&b)) {
            return;
        }
        let front = self.active_id();
        let mut taken: Vec<Tab> = Vec::new();
        for id in ids {
            if let Some(at) = self.index_of(*id) {
                taken.push(self.tabs.remove(at));
            }
        }
        let pinned = self.pinned_count();
        let wanted = before.and_then(|b| self.index_of(b)).unwrap_or(self.tabs.len());
        let at = if taken.first().is_some_and(|t| t.pinned) { wanted.min(pinned) } else { wanted.max(pinned) };
        for (k, tab) in taken.into_iter().enumerate() {
            self.tabs.insert(at + k, tab);
        }
        if let Some(index) = front.and_then(|id| self.index_of(id)) {
            self.active = index;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(urls: &[&str]) -> Tabs {
        let mut tabs = Tabs::new();
        for url in urls {
            tabs.open(url, true);
        }
        tabs.select(0);
        tabs
    }

    fn shape(tabs: &Tabs) -> Vec<Vec<usize>> {
        drops(tabs.all()).into_iter().map(|d| d.tabs).collect()
    }

    #[test]
    fn same_site_tabs_share_a_drop_at_the_first_ones_place() {
        let t = tabs(&["https://github.com/a", "https://example.com/", "https://www.github.com/b", "https://roblox.com/"]);
        assert_eq!(shape(&t), [vec![0, 2], vec![1], vec![3]]);
        let d = drops(t.all());
        assert!(d[0].is_stack() && !d[1].is_stack());
        assert_eq!(drop_of(&d, 2), Some(0));
        assert_eq!(drop_of(&d, 3), Some(2));
    }

    #[test]
    fn pinned_and_own_pages_never_stack() {
        let mut t = tabs(&["https://a.com/1", "https://a.com/2", "mako://newtab", "mako://newtab", "about:blank", "about:blank"]);
        let first = t.all()[0].id;
        t.set_pinned(first, true);
        assert_eq!(shape(&t), [vec![0], vec![1], vec![2], vec![3], vec![4], vec![5]]);
        assert!(drops(t.all())[0].pinned);
        // Nor does a pinned one take part in a stack by hand.
        let ids: Vec<u64> = t.all().iter().map(|x| x.id).collect();
        t.stack_onto(&[ids[1]], &[ids[0]]);
        assert_eq!(t.all()[1].stack, StackMark::Auto);
    }

    #[test]
    fn alone_stays_apart_and_with_joins_any_site() {
        let mut t = tabs(&["https://a.com/1", "https://a.com/2", "https://b.org/", "https://c.net/"]);
        let ids: Vec<u64> = t.all().iter().map(|x| x.id).collect();
        t.take_out(ids[1]);
        assert_eq!(shape(&t), [vec![0], vec![1], vec![2], vec![3]]);
        t.stack_onto(&[ids[3]], &[ids[2]]);
        assert_eq!(shape(&t), [vec![0], vec![1], vec![2, 3]]);
        assert_eq!(t.all()[3].stack, StackMark::With(ids[2]));
    }

    #[test]
    fn a_tab_that_moves_site_moves_stack() {
        let mut t = tabs(&["https://a.com/1", "https://b.org/1", "https://a.com/2"]);
        assert_eq!(shape(&t), [vec![0, 2], vec![1]]);
        let id = t.all()[2].id;
        t.get_mut(id).unwrap().url = "https://b.org/2".into();
        assert_eq!(shape(&t), [vec![0], vec![1, 2]]);
    }

    #[test]
    fn closing_in_a_stack_regroups() {
        let mut t = tabs(&["https://a.com/1", "https://a.com/2", "https://b.org/"]);
        let first = t.all()[0].id;
        assert!(t.close(first));
        assert_eq!(shape(&t), [vec![0], vec![1]]);
        assert!(!drops(t.all())[0].is_stack());
        assert_eq!(t.active_index(), 0);
    }

    #[test]
    fn stack_onto_numbers_and_gathers() {
        let mut t = tabs(&["https://a.com/", "https://b.org/", "https://c.net/", "https://d.io/"]);
        let ids: Vec<u64> = t.all().iter().map(|x| x.id).collect();
        t.select(3);
        // d onto a: d goes right after a, both take a's id, and d stays in front.
        t.stack_onto(&[ids[3]], &[ids[0]]);
        assert_eq!(t.all().iter().map(|x| x.id).collect::<Vec<_>>(), [ids[0], ids[3], ids[1], ids[2]]);
        assert_eq!(t.active_id(), Some(ids[3]));
        // c onto that stack keeps its number.
        t.stack_onto(&[ids[2]], &[ids[0], ids[3]]);
        assert_eq!(shape(&t), [vec![0, 1, 2], vec![3]]);
        assert!(t.all()[..3].iter().all(|x| x.stack == StackMark::With(ids[0])));
        // A whole drop moves before another.
        t.move_before(&[ids[1]], Some(ids[0]));
        assert_eq!(t.all()[0].id, ids[1]);
        t.move_before(&[ids[1]], None);
        assert_eq!(t.all()[3].id, ids[1]);
    }

    #[test]
    fn stack_marks_round_trip() {
        for mark in [StackMark::Auto, StackMark::Alone, StackMark::With(7)] {
            let json = serde_json::to_string(&mark).unwrap();
            assert_eq!(serde_json::from_str::<StackMark>(&json).unwrap(), mark);
        }
    }
}

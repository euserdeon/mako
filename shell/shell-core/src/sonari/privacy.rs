//! The Privacy Report: the trackers that the pages of the last 30 days tried to reach and were
//! kept from, by site and by tracker, as Safari shows them. Only what was in fact blocked is
//! written here. It stays on this computer, and goes with the history when that is cleared.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

const DAY: i64 = 24 * 60 * 60;
/// How far back the report goes.
pub const REPORT_DAYS: i64 = 30;
/// The most sites kept, and the most trackers of one.
const MOST_SITES: usize = 3000;
const MOST_TRACKERS: usize = 400;

/// The first and the last time something was seen, in seconds since 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Span {
    pub first: i64,
    pub last: i64,
}

impl Span {
    fn at(now: i64) -> Self {
        Self { first: now, last: now }
    }

    fn join(&mut self, other: Self) {
        self.first = self.first.min(other.first);
        self.last = self.last.max(other.last);
    }

    /// What is left of it without the times from `from` to `to`; both of its ends are times it
    /// was really seen at, and only those are kept.
    fn without(self, from: i64, to: i64) -> Option<Self> {
        let out = |at: i64| !(from..=to).contains(&at);
        match (out(self.first), out(self.last)) {
            (true, true) => Some(self),
            (true, false) => Some(Self::at(self.first)),
            (false, true) => Some(Self::at(self.last)),
            (false, false) => None,
        }
    }
}

/// A site visited and the trackers its pages were kept from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Site {
    visited: Span,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    trackers: BTreeMap<String, Span>,
}

/// Something the person cleared: what was seen between two times, of one site or of all. Kept so
/// that another window, which still has it in memory, does not write it back.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Wipe {
    #[serde(skip_serializing_if = "Option::is_none")]
    site: Option<String>,
    from: i64,
    to: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyReport {
    sites: BTreeMap<String, Site>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    wipes: Vec<Wipe>,
}

/// A line of one of the report's lists: a site with its trackers, or a tracker with its sites.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub others: Vec<String>,
}

/// The numbers at the top of the report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// How many different trackers were prevented.
    pub trackers: usize,
    /// How many sites were visited, and how many of them tried to reach a tracker.
    pub sites: usize,
    pub sites_with: usize,
    /// The tracker met on the most sites, and on how many.
    pub most: Option<(String, usize)>,
}

impl Summary {
    /// The share of the sites visited that tried to reach trackers; never 0 when some did, nor
    /// 100 when some did not.
    pub fn percent(&self) -> u32 {
        if self.sites == 0 || self.sites_with == 0 {
            return 0;
        }
        if self.sites_with >= self.sites {
            return 100;
        }
        let share = (self.sites_with as f64 * 100.0 / self.sites as f64).round() as u32;
        share.clamp(1, 99)
    }
}

impl PrivacyReport {
    /// The names of the sites it counts.
    pub fn sites(&self) -> impl Iterator<Item = &str> {
        self.sites.keys().map(String::as_str)
    }

    pub fn from_json(raw: &str) -> Option<Self> {
        serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()
    }

    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    pub fn is_empty(&self) -> bool {
        self.sites.is_empty()
    }

    /// A page of `site` was opened.
    pub fn visited(&mut self, site: &str, now: i64) {
        if site.is_empty() {
            return;
        }
        match self.sites.get_mut(site) {
            Some(kept) => kept.visited.join(Span::at(now)),
            None => {
                self.make_room();
                self.sites.insert(site.to_string(), Site { visited: Span::at(now), trackers: BTreeMap::new() });
            }
        }
    }

    /// A page of `site` tried to reach `tracker`, and was kept from it. True when that is new for
    /// the site.
    pub fn prevented(&mut self, site: &str, tracker: &str, now: i64) -> bool {
        if site.is_empty() || tracker.is_empty() {
            return false;
        }
        self.visited(site, now);
        let Some(kept) = self.sites.get_mut(site) else {
            return false;
        };
        if let Some(span) = kept.trackers.get_mut(tracker) {
            span.join(Span::at(now));
            return false;
        }
        if kept.trackers.len() >= MOST_TRACKERS {
            return false;
        }
        kept.trackers.insert(tracker.to_string(), Span::at(now));
        true
    }

    /// Past the most sites kept, the one visited longest ago goes.
    fn make_room(&mut self) {
        while self.sites.len() >= MOST_SITES {
            let oldest = self.sites.iter().min_by_key(|(_, s)| s.visited.last).map(|(name, _)| name.clone());
            match oldest {
                Some(name) => self.sites.remove(&name),
                None => return,
            };
        }
    }

    /// Forgets what was last seen more than 30 days ago, or more than `days` when the history is
    /// kept for less.
    pub fn prune(&mut self, days: Option<i64>, now: i64) {
        let oldest = now - days.unwrap_or(REPORT_DAYS).min(REPORT_DAYS) * DAY;
        self.sites.retain(|_, site| {
            site.trackers.retain(|_, span| span.last >= oldest);
            site.visited.last >= oldest
        });
        self.wipes.retain(|w| w.to >= now - REPORT_DAYS * DAY);
    }

    fn wipe(&mut self, wipe: Wipe) {
        self.apply(&wipe);
        self.wipes.push(wipe);
    }

    fn apply(&mut self, wipe: &Wipe) {
        self.sites.retain(|name, site| {
            if wipe.site.as_ref().is_some_and(|s| s != name) {
                return true;
            }
            site.trackers.retain(|_, span| match span.without(wipe.from, wipe.to) {
                Some(left) => {
                    *span = left;
                    true
                }
                None => false,
            });
            match site.visited.without(wipe.from, wipe.to) {
                Some(left) => {
                    site.visited = left;
                    true
                }
                None => false,
            }
        });
    }

    /// Forgets all of it.
    pub fn clear(&mut self, now: i64) {
        // What was cleared before is within this.
        self.wipes.clear();
        self.wipe(Wipe { site: None, from: i64::MIN, to: now });
    }

    /// Forgets what was seen from `since` on.
    pub fn remove_since(&mut self, since: i64, now: i64) {
        self.wipe(Wipe { site: None, from: since, to: now });
    }

    /// Forgets one site: nothing of it is left in the history.
    pub fn forget_site(&mut self, site: &str, now: i64) {
        if self.sites.contains_key(site) {
            self.wipe(Wipe { site: Some(site.to_string()), from: i64::MIN, to: now });
        }
    }

    /// Takes in what another window wrote: what either cleared stays cleared, and the rest of
    /// both is kept.
    pub fn merge(&mut self, mut other: PrivacyReport) {
        for wipe in &other.wipes {
            if !self.wipes.contains(wipe) {
                self.apply(wipe);
            }
        }
        for wipe in &self.wipes {
            if !other.wipes.contains(wipe) {
                other.apply(wipe);
            }
        }
        for wipe in std::mem::take(&mut other.wipes) {
            if !self.wipes.contains(&wipe) {
                self.wipes.push(wipe);
            }
        }
        for (name, theirs) in other.sites {
            match self.sites.get_mut(&name) {
                Some(mine) => {
                    mine.visited.join(theirs.visited);
                    for (tracker, span) in theirs.trackers {
                        mine.trackers.entry(tracker).and_modify(|s| s.join(span)).or_insert(span);
                    }
                }
                None => {
                    self.make_room();
                    self.sites.insert(name, theirs);
                }
            }
        }
    }

    /// The sites with trackers, the ones with the most first; each with its trackers by name.
    pub fn by_site(&self) -> Vec<Entry> {
        let list = self
            .sites
            .iter()
            .filter(|(_, site)| !site.trackers.is_empty())
            .map(|(name, site)| Entry { name: name.clone(), others: site.trackers.keys().cloned().collect() })
            .collect();
        most_first(list)
    }

    /// The trackers, the ones met on the most sites first; each with those sites by name.
    pub fn by_tracker(&self) -> Vec<Entry> {
        let mut met: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for (name, site) in &self.sites {
            for tracker in site.trackers.keys() {
                met.entry(tracker).or_default().insert(name);
            }
        }
        let list = met
            .into_iter()
            .map(|(name, sites)| Entry { name: name.to_string(), others: sites.into_iter().map(str::to_string).collect() })
            .collect();
        most_first(list)
    }

    pub fn summary(&self) -> Summary {
        let trackers = self.by_tracker();
        Summary {
            trackers: trackers.len(),
            sites: self.sites.len(),
            sites_with: self.sites.values().filter(|s| !s.trackers.is_empty()).count(),
            most: trackers.first().map(|t| (t.name.clone(), t.others.len())),
        }
    }
}

/// Longest list first, then by name.
fn most_first(mut list: Vec<Entry>) -> Vec<Entry> {
    list.sort_by(|a, b| b.others.len().cmp(&a.others.len()).then_with(|| a.name.cmp(&b.name)));
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn report() -> PrivacyReport {
        let mut r = PrivacyReport::default();
        r.visited("quiet.com", NOW - 5 * DAY);
        r.prevented("news.com", "ads.net", NOW - 4 * DAY);
        r.prevented("news.com", "count.io", NOW - 3 * DAY);
        r.prevented("shop.com", "ads.net", NOW - 60);
        r
    }

    #[test]
    fn the_numbers_are_of_different_trackers_and_of_the_sites_visited() {
        let r = report();
        let s = r.summary();
        assert_eq!((s.trackers, s.sites, s.sites_with), (2, 3, 2));
        assert_eq!(s.most, Some(("ads.net".into(), 2)));
        assert_eq!(s.percent(), 67);
        assert_eq!(PrivacyReport::default().summary(), Summary::default());
        assert_eq!(Summary::default().percent(), 0);
        let share = |sites_with, sites| Summary { sites, sites_with, ..Summary::default() }.percent();
        assert_eq!((share(1, 1000), share(999, 1000), share(3, 3)), (1, 99, 100));
    }

    #[test]
    fn a_tracker_met_again_on_a_site_counts_once() {
        let mut r = report();
        assert!(!r.prevented("shop.com", "ads.net", NOW));
        assert!(r.prevented("shop.com", "count.io", NOW));
        assert_eq!(r.by_site()[0].others, ["ads.net", "count.io"]);
        assert!(!r.prevented("", "ads.net", NOW) && !r.prevented("shop.com", "", NOW));
    }

    #[test]
    fn both_lists_put_the_longest_first_and_a_site_with_none_is_in_neither() {
        let r = report();
        let names = |l: Vec<Entry>| l.into_iter().map(|e| e.name).collect::<Vec<_>>();
        assert_eq!(names(r.by_site()), ["news.com", "shop.com"]);
        assert_eq!(names(r.by_tracker()), ["ads.net", "count.io"]);
        assert_eq!(r.by_tracker()[0].others, ["news.com", "shop.com"]);
    }

    #[test]
    fn what_is_older_than_the_report_goes_and_sooner_when_history_is_kept_for_less() {
        let mut r = report();
        r.visited("old.com", NOW - 31 * DAY);
        r.prune(None, NOW);
        assert_eq!(r.summary().sites, 3);
        r.prune(Some(365), NOW);
        assert_eq!(r.summary().sites, 3, "never longer than 30 days");
        r.prune(Some(1), NOW);
        assert_eq!(r.by_site().len(), 1);
        assert_eq!(r.summary().sites, 1);
    }

    #[test]
    fn clearing_the_last_hour_keeps_what_was_seen_before_it() {
        let mut r = report();
        r.prevented("news.com", "ads.net", NOW - 30);
        r.remove_since(NOW - 3600, NOW);
        assert_eq!(r.by_site().len(), 1, "shop.com was only seen in that hour");
        assert_eq!(r.by_site()[0].others, ["ads.net", "count.io"]);
        assert_eq!(r.sites["news.com"].trackers["ads.net"], Span::at(NOW - 4 * DAY));
        r.clear(NOW);
        assert!(r.is_empty());
    }

    #[test]
    fn another_window_does_not_bring_back_what_was_cleared() {
        let mut here = report();
        let mut there = report();
        here.clear(NOW);
        there.prevented("late.com", "ads.net", NOW + 10);
        there.merge(here.clone());
        let names: Vec<_> = there.by_site().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["late.com"], "only what came after the clearing");
        // The other way round too: the file on disk is the older one.
        here.merge(report());
        assert!(here.is_empty());

        let mut one = report();
        one.forget_site("news.com", NOW);
        one.merge(report());
        assert_eq!(one.by_site().len(), 1);
        assert_eq!(one.summary().sites, 2);
    }

    #[test]
    fn two_windows_add_up() {
        let mut here = report();
        let mut there = PrivacyReport::default();
        there.prevented("news.com", "third.org", NOW);
        there.prevented("blog.com", "ads.net", NOW);
        here.merge(there);
        assert_eq!(here.by_site()[0].others.len(), 3);
        assert_eq!(here.by_tracker()[0].others.len(), 3);
    }

    #[test]
    fn it_comes_back_from_its_file_and_an_odd_file_is_no_report() {
        let mut r = report();
        r.remove_since(NOW - 10, NOW);
        assert_eq!(PrivacyReport::from_json(&r.to_json().unwrap()), Some(r));
        assert_eq!(PrivacyReport::from_json("{}"), Some(PrivacyReport::default()));
        assert_eq!(PrivacyReport::from_json("nonsense"), None);
    }

    #[test]
    fn it_never_grows_without_end() {
        let mut r = PrivacyReport::default();
        for n in 0..MOST_SITES + 5 {
            r.visited(&format!("s{n}.com"), NOW + n as i64);
        }
        assert_eq!(r.sites.len(), MOST_SITES);
        assert!(!r.sites.contains_key("s0.com"), "the oldest went");
        for n in 0..MOST_TRACKERS + 5 {
            r.prevented("s9.com", &format!("t{n}.net"), NOW);
        }
        assert_eq!(r.sites["s9.com"].trackers.len(), MOST_TRACKERS);
    }
}

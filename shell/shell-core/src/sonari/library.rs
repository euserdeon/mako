//! What Sonari remembers of the web for its user: Favorites, the Reading List and History.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{BLANK_URL, display_address};
pub use super::favorites::{Bookmark, FolderLine, MOST_DEPTH, Place, Removed, TOP};
use super::settings::HistoryKept;

/// A page kept to read later.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReadingItem {
    pub title: String,
    pub url: String,
    /// When it was added, in seconds since 1970.
    pub added: i64,
    pub read: bool,
}

/// A page visited, with when it was last and how often.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Visit {
    pub title: String,
    pub url: String,
    pub last: i64,
    pub count: u32,
    /// How many of the visits came from the address typed in the Smart Search field (or one of
    /// its suggestions chosen), as Chrome's `typed_count`.
    pub typed: u32,
    /// When the last visits were, the newest first (at most [`RECENT_VISITS`]), each marked
    /// typed or not: what the address field's scoring weighs.
    pub recent: Vec<(i64, bool)>,
    /// The last visit of each day it was seen on, the newest first (at most [`MOST_DAYS`]): the
    /// History page's lines, one a page a day as Chrome lists them.
    pub days: Vec<i64>,
}

/// How many visits of a page are kept to score it, as Chrome scores its last ten.
pub const RECENT_VISITS: usize = 10;
/// How many days of a page the History page can list.
pub const MOST_DAYS: usize = 120;

/// The day (since 1970) `at` falls on, `offset` seconds east of UTC.
pub fn local_day(at: i64, offset: i64) -> i64 {
    (at + offset).div_euclid(DAY)
}

impl Visit {
    /// When it was seen, one time a day, the newest first: its days, or for a page kept before
    /// those were, its last visits.
    pub fn seen(&self, offset: i64) -> Vec<i64> {
        let mut times: Vec<i64> = if self.days.is_empty() {
            self.recent.iter().map(|(at, _)| *at).chain(std::iter::once(self.last)).collect()
        } else {
            self.days.clone()
        };
        times.sort_by_key(|at| std::cmp::Reverse(*at));
        times.dedup_by_key(|at| local_day(*at, offset));
        times
    }
}

impl Visit {
    /// Its name: the page's title, else its site.
    pub fn label(&self) -> String {
        if self.title.trim().is_empty() {
            display_address(&self.url)
        } else {
            self.title.trim().to_string()
        }
    }
}

/// The most visits kept, whatever History is set to keep.
const MOST_VISITS: usize = 5000;
const DAY: i64 = 24 * 60 * 60;

/// Takes day `day` out of `v`: its time that day, its visits that day and what they counted.
fn forget_day(v: &mut Visit, day: i64, offset: i64) {
    let mut days = v.seen(offset);
    days.retain(|&at| local_day(at, offset) != day);
    let gone = v.recent.len();
    let typed_gone = v.recent.iter().filter(|(at, typed)| *typed && local_day(*at, offset) == day).count();
    v.recent.retain(|(at, _)| local_day(*at, offset) != day);
    let gone = (gone - v.recent.len()).max(1) as u32;
    v.count = v.count.saturating_sub(gone).max(u32::from(!days.is_empty()));
    v.typed = v.typed.saturating_sub(typed_gone as u32);
    if let Some(&last) = days.first() {
        v.last = last;
    }
    v.days = days;
}

/// Whether a page is worth remembering: not blank, not one of Sonari's own.
pub fn is_remembered(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    !url.is_empty()
        && !lower.eq_ignore_ascii_case(BLANK_URL)
        && !lower.starts_with("about:")
        && !lower.starts_with("data:")
        && !lower.starts_with("sonari:")
        && !lower.starts_with("javascript:")
}

/// What two addresses of the same page share, whatever their trailing slash or fragment.
pub fn page_key(url: &str) -> String {
    page_part(url).to_ascii_lowercase()
}

/// An address without its fragment and trailing slashes.
fn page_part(url: &str) -> &str {
    url.split('#').next().unwrap_or(url).trim_end_matches('/')
}

/// Whether two addresses have the same [`page_key`].
fn same_page(a: &str, b: &str) -> bool {
    page_part(a).eq_ignore_ascii_case(page_part(b))
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub favorites: Vec<Bookmark>,
    pub reading_list: Vec<ReadingItem>,
    /// Most recent first.
    pub history: Vec<Visit>,
    pub downloads: super::downloads::Downloads,
    /// How far east of UTC the user's clock is, in seconds: where their days begin.
    #[serde(skip)]
    pub utc_offset: i64,
}

/// What of a library is put there by hand.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shelf {
    pub favorites: Vec<Bookmark>,
    pub reading_list: Vec<ReadingItem>,
}

impl Library {
    pub fn from_json(raw: &str) -> Option<Self> {
        let mut library: Self = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
        library.tidy_favorites();
        Some(library)
    }

    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }

    /// The Favorites and the Reading List change places with those on `shelf`: a profile that shows
    /// another's keeps its own there meanwhile.
    pub fn swap_shelf(&mut self, shelf: &mut Shelf) {
        std::mem::swap(&mut self.favorites, &mut shelf.favorites);
        std::mem::swap(&mut self.reading_list, &mut shelf.reading_list);
    }

    /// Those it has now.
    pub fn shelf(&self) -> Shelf {
        Shelf { favorites: self.favorites.clone(), reading_list: self.reading_list.clone() }
    }

    /// Becomes what another window last wrote (`disk`: its Favorites and Reading List, which
    /// every window writes at once), with this one's history and downloads taken in.
    pub fn take_shared(&mut self, disk: Library) {
        let offset = self.utc_offset;
        let mine = std::mem::replace(self, disk);
        self.utc_offset = offset;
        self.merge_history(mine.history);
        let theirs = std::mem::replace(&mut self.downloads, mine.downloads);
        self.downloads.absorb(theirs);
    }

    /// Takes `visits` into the history: a page already in it keeps its latest visit and the
    /// larger count.
    pub fn merge_history(&mut self, visits: Vec<Visit>) {
        let offset = self.utc_offset;
        // Where each page is: looked for among all the others, thousands of them took seconds.
        let mut places: HashMap<String, usize> = HashMap::with_capacity(self.history.len());
        for (at, visit) in self.history.iter().enumerate() {
            places.entry(page_key(&visit.url)).or_insert(at);
        }
        for visit in visits {
            let next = self.history.len();
            let at = *places.entry(page_key(&visit.url)).or_insert(next);
            match self.history.get_mut(at) {
                Some(kept) => {
                    let theirs = visit.seen(offset);
                    if visit.last > kept.last {
                        kept.last = visit.last;
                        if !visit.title.is_empty() {
                            kept.title = visit.title;
                        }
                    }
                    kept.count = kept.count.max(visit.count);
                    kept.typed = kept.typed.max(visit.typed);
                    let mut recent = std::mem::take(&mut kept.recent);
                    recent.extend(visit.recent);
                    recent.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
                    recent.dedup();
                    recent.truncate(RECENT_VISITS);
                    kept.recent = recent;
                    let mut days = kept.seen(offset);
                    days.extend(theirs);
                    days.sort_by_key(|at| std::cmp::Reverse(*at));
                    days.dedup_by_key(|at| local_day(*at, offset));
                    days.truncate(MOST_DAYS);
                    kept.days = days;
                }
                None => self.history.push(visit),
            }
        }
        self.history.sort_by_key(|v| std::cmp::Reverse(v.last));
        self.history.truncate(MOST_VISITS);
    }

    pub fn in_reading_list(&self, url: &str) -> bool {
        self.reading_list.iter().any(|r| same_page(&r.url, url))
    }

    /// Adds `url` to the Reading List (to the top), once.
    pub fn add_to_reading_list(&mut self, url: &str, title: &str, now: i64) -> bool {
        if !is_remembered(url) || self.in_reading_list(url) {
            return false;
        }
        self.reading_list.insert(
            0,
            ReadingItem {
                title: title.trim().to_string(),
                url: url.to_string(),
                added: now,
                read: false,
            },
        );
        true
    }

    /// Opening an item of the Reading List marks it read.
    pub fn mark_read(&mut self, url: &str) {
        for item in &mut self.reading_list {
            if same_page(&item.url, url) {
                item.read = true;
            }
        }
    }

    pub fn remove_from_reading_list(&mut self, url: &str) {
        self.reading_list.retain(|r| !same_page(&r.url, url));
    }

    /// Notes a visit to `url` at `now` (seconds since 1970).
    pub fn record_visit(&mut self, url: &str, title: &str, now: i64) {
        self.record_visit_typed(url, title, now, false);
    }

    /// Notes a visit, `typed` when it came from the address typed (or a suggestion chosen).
    pub fn record_visit_typed(&mut self, url: &str, title: &str, now: i64, typed: bool) {
        if !is_remembered(url) {
            return;
        }
        let mut visit = match self.history.iter().position(|v| same_page(&v.url, url)) {
            Some(at) => self.history.remove(at),
            None => Visit {
                url: url.to_string(),
                ..Visit::default()
            },
        };
        visit.url = url.to_string();
        if !title.trim().is_empty() {
            visit.title = title.trim().to_string();
        }
        visit.last = now;
        visit.count = visit.count.saturating_add(1);
        if typed {
            visit.typed = visit.typed.saturating_add(1);
        }
        visit.recent.insert(0, (now, typed));
        visit.recent.truncate(RECENT_VISITS);
        if visit.days.is_empty() && visit.count > 1 {
            // A page kept before its days were: what it has of them.
            visit.days = visit.seen(self.utc_offset);
        }
        let today = local_day(now, self.utc_offset);
        match visit.days.first_mut() {
            Some(at) if local_day(*at, self.utc_offset) == today => *at = now,
            _ => visit.days.insert(0, now),
        }
        visit.days.truncate(MOST_DAYS);
        self.history.insert(0, visit);
        self.history.truncate(MOST_VISITS);
    }

    /// A page's title came after its visit was noted.
    pub fn retitle(&mut self, url: &str, title: &str) {
        if title.trim().is_empty() {
            return;
        }
        if let Some(visit) = self.history.iter_mut().find(|v| same_page(&v.url, url)) {
            visit.title = title.trim().to_string();
        }
        for item in &mut self.reading_list {
            if same_page(&item.url, url) && item.title.is_empty() {
                item.title = title.trim().to_string();
            }
        }
    }

    /// Forgets visits older than `kept` allows.
    pub fn prune(&mut self, kept: HistoryKept, now: i64) {
        if let Some(days) = kept.days() {
            let oldest = now - days * DAY;
            self.history.retain(|v| v.last >= oldest);
            for v in &mut self.history {
                v.days.retain(|&at| at >= oldest);
            }
        }
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// What the page at `url` was called when it was last seen.
    pub fn title_of(&self, url: &str) -> Option<&str> {
        self.history.iter().find(|visit| visit.url == url).map(|visit| visit.title.as_str()).filter(|title| !title.is_empty())
    }

    pub fn remove_visit(&mut self, url: &str) {
        self.history.retain(|v| !same_page(&v.url, url));
    }

    /// Forgets the visits of `url` on local day `day`; a page left with no day is forgotten.
    pub fn remove_visit_on(&mut self, url: &str, day: i64) {
        let offset = self.utc_offset;
        if let Some(at) = self.history.iter().position(|v| same_page(&v.url, url)) {
            forget_day(&mut self.history[at], day, offset);
            if self.history[at].days.is_empty() {
                self.history.remove(at);
            }
        }
    }

    /// Forgets every visit from `since` on (Safari's Clear History for the last hour, today, or
    /// today and yesterday). A page seen only then is forgotten; one seen before keeps the rest.
    pub fn remove_since(&mut self, since: i64) {
        let offset = self.utc_offset;
        self.history.retain_mut(|v| {
            if v.last < since {
                return true;
            }
            let mut days = v.seen(offset);
            days.retain(|&at| at < since);
            let before = v.recent.len();
            let typed = v.recent.iter().filter(|(at, typed)| *typed && *at >= since).count() as u32;
            v.recent.retain(|(at, _)| *at < since);
            v.count = v.count.saturating_sub((before - v.recent.len()).max(1) as u32);
            v.typed = v.typed.saturating_sub(typed);
            let Some(&last) = days.first() else {
                return false;
            };
            v.last = last;
            v.days = days;
            v.count = v.count.max(1);
            true
        });
    }

    /// Forgets every visit on local day `day`.
    pub fn remove_day(&mut self, day: i64) {
        let offset = self.utc_offset;
        self.history.retain_mut(|v| {
            if !v.seen(offset).iter().any(|&at| local_day(at, offset) == day) {
                return true;
            }
            forget_day(v, day, offset);
            !v.days.is_empty()
        });
    }

    /// The sites visited most, one page per site, Favorites left out (Safari's Frequently
    /// Visited).
    pub fn frequently_visited(&self, most: usize) -> Vec<&Visit> {
        let mut seen: Vec<String> = Vec::new();
        let favorites = self.favorite_keys();
        let mut visits: Vec<&Visit> = self
            .history
            .iter()
            .filter(|v| v.count >= 2 && !favorites.contains(&page_key(&v.url)))
            .collect();
        visits.sort_by(|a, b| b.count.cmp(&a.count).then(b.last.cmp(&a.last)));
        visits
            .into_iter()
            .filter(|v| {
                let site = display_address(&v.url);
                if seen.contains(&site) {
                    false
                } else {
                    seen.push(site);
                    true
                }
            })
            .take(most)
            .collect()
    }

    /// History pages whose title or address has every word of `query`, most recent first.
    pub fn search_history(&self, query: &str) -> Vec<&Visit> {
        let words: Vec<String> = query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        self.history
            .iter()
            .filter(|v| {
                let hay = format!("{} {}", v.title, v.url).to_lowercase();
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_called_what_it_was_when_last_seen() {
        let mut library = Library::default();
        library.record_visit("https://a.com/one", "One", 10);
        library.record_visit("https://a.com/none", "", 11);
        assert_eq!(library.title_of("https://a.com/one"), Some("One"));
        assert_eq!(library.title_of("https://a.com/none"), None, "no name is not a name");
        assert_eq!(library.title_of("https://a.com/other"), None);
    }

    #[test]
    fn another_windows_lists_win_and_both_histories_are_kept() {
        let mut disk = Library::default();
        disk.toggle_favorite("https://fav.com", "Fav");
        disk.record_visit("https://a.com", "A", 10);
        let mut mine = Library::default();
        mine.record_visit("https://a.com", "A", 20);
        mine.record_visit("https://b.com", "B", 15);
        mine.downloads.start("https://x.com/f.zip", "C:/f.zip", None, 5);
        mine.take_shared(disk);
        assert!(mine.is_favorite("https://fav.com"), "the other window's favorite is kept");
        let urls: Vec<_> = mine.history.iter().map(|v| v.url.as_str()).collect();
        assert_eq!(urls, ["https://a.com", "https://b.com"]);
        assert_eq!(mine.history[0].last, 20);
        assert_eq!(mine.downloads.items.len(), 1, "this window's download stays");
    }

    #[test]
    fn favorites_toggle_and_ignore_blank_pages_and_slashes() {
        let mut lib = Library::default();
        assert!(lib.toggle_favorite("https://a.com/", "A"));
        assert!(lib.is_favorite("https://a.com"));
        assert!(lib.is_favorite("https://A.com/#top"));
        assert!(!lib.toggle_favorite("https://a.com", "A"), "a second time takes it out");
        assert!(lib.favorites.is_empty());
        assert!(!lib.toggle_favorite("about:blank", ""));
        assert!(!lib.toggle_favorite("sonari:start", ""));
        lib.toggle_favorite("https://a.com", "A");
        lib.toggle_favorite("https://b.com", "B");
        let b = lib.favorites[1].id;
        assert!(lib.move_favorite(b, Place { folder: TOP, at: 0 }));
        assert_eq!(lib.favorites[0].title, "B");
    }

    /// `pages` visits of invented pages, the newest first; every third written in another way.
    fn full(pages: usize, newest: i64) -> Vec<Visit> {
        let url = |n: usize| match n % 3 {
            0 => format!("https://Site{}.example/Page/{n}/", n % 400),
            1 => format!("https://site{}.example/page/{n}#part", n % 400),
            _ => format!("https://site{}.example/page/{n}", n % 400),
        };
        (0..pages)
            .map(|n| Visit { url: url(n), title: format!("Page {n}"), last: newest - n as i64, count: 1, ..Visit::default() })
            .collect()
    }

    #[test]
    fn two_full_histories_are_joined_at_once() {
        // Every window does it when it comes to the front: looked for one by one, each page among
        // all the others, they held Sonari for almost two seconds.
        let mut library = Library { history: full(MOST_VISITS, 1_000_000), ..Library::default() };
        let theirs = full(MOST_VISITS, 1_000_007);
        let start = std::time::Instant::now();
        library.merge_history(theirs);
        let took = start.elapsed();
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
        assert_eq!(library.history.len(), MOST_VISITS);
        assert!(library.history.iter().enumerate().all(|(n, v)| v.last == 1_000_007 - n as i64 && v.title == format!("Page {n}")));
    }

    #[test]
    fn a_page_written_in_two_ways_is_one_in_the_joined_history() {
        let visit = |url: &str, last, count| Visit { url: url.into(), last, count, ..Visit::default() };
        let mut library = Library { history: vec![visit("https://a.com/x", 10, 2)], ..Library::default() };
        let theirs = vec![visit("https://A.com/X/", 20, 1), visit("https://b.com", 15, 1), visit("https://b.com/#top", 16, 4), visit("https://a.com/x#end", 5, 9)];
        library.merge_history(theirs);
        let got: Vec<_> = library.history.iter().map(|v| (v.url.as_str(), v.last, v.count)).collect();
        assert_eq!(got, [("https://a.com/x", 20, 9), ("https://b.com", 16, 4)]);
    }

    #[test]
    fn visits_are_counted_most_recent_first_and_pruned_by_age() {
        let mut lib = Library::default();
        lib.record_visit("https://a.com", "A", 100);
        lib.record_visit("https://b.com", "", 200);
        lib.record_visit("https://a.com/", "A again", 300);
        assert_eq!(lib.history.len(), 2);
        assert_eq!(lib.history[0].url, "https://a.com/");
        assert_eq!(lib.history[0].count, 2);
        assert_eq!(lib.history[0].title, "A again");
        lib.retitle("https://b.com", "Bee");
        assert_eq!(lib.history[1].label(), "Bee");
        lib.record_visit("about:blank", "", 400);
        assert_eq!(lib.history.len(), 2, "blank pages are not history");
        lib.prune(HistoryKept::Day, 250 + DAY);
        assert_eq!(lib.history.len(), 1, "a day: b.com is gone");
        lib.prune(HistoryKept::Manually, i64::MAX / 2);
        assert_eq!(lib.history.len(), 1, "kept until removed by hand");
    }

    #[test]
    fn frequently_visited_is_one_page_per_site_and_leaves_favorites_out() {
        let mut lib = Library::default();
        for (n, url) in ["https://a.com/1", "https://a.com/2", "https://b.com", "https://c.com"]
            .iter()
            .enumerate()
        {
            for k in 0..(4 - n) {
                lib.record_visit(url, "", (n * 10 + k) as i64);
            }
        }
        lib.toggle_favorite("https://c.com", "C");
        let sites: Vec<String> = lib
            .frequently_visited(8)
            .iter()
            .map(|v| display_address(&v.url))
            .collect();
        assert_eq!(sites, ["a.com", "b.com"]);
    }

    #[test]
    fn reading_list_takes_a_page_once_and_marks_it_read() {
        let mut lib = Library::default();
        assert!(lib.add_to_reading_list("https://a.com/post", "Post", 5));
        assert!(!lib.add_to_reading_list("https://a.com/post/", "Post", 6));
        lib.mark_read("https://a.com/post");
        assert!(lib.reading_list[0].read);
        lib.remove_from_reading_list("https://a.com/post");
        assert!(lib.reading_list.is_empty());
    }

    #[test]
    fn history_is_searched_by_every_word() {
        let mut lib = Library::default();
        lib.record_visit("https://doc.rust-lang.org/book", "The Rust Book", 1);
        lib.record_visit("https://rust.com", "Rust game", 2);
        let found: Vec<&str> = lib
            .search_history("rust book")
            .iter()
            .map(|v| v.url.as_str())
            .collect();
        assert_eq!(found, ["https://doc.rust-lang.org/book"]);
        assert_eq!(lib.search_history("RUST").len(), 2);
    }

    #[test]
    fn the_library_round_trips_and_old_files_load() {
        let mut lib = Library::default();
        lib.toggle_favorite("https://a.com", "A");
        lib.record_visit("https://b.com", "B", 9);
        let json = lib.to_json().unwrap();
        assert_eq!(Library::from_json(&json), Some(lib));
        assert_eq!(Library::from_json("{}"), Some(Library::default()));
        assert!(Library::from_json(r#"{"favorites":[{"url":"https://x.com"}]}"#).is_some());
    }
}

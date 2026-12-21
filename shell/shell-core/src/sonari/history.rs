//! Sonari's History page, listed as Chrome lists its own: a line for each page on each day it
//! was seen (its last visit that day, Chrome's `REMOVE_DUPLICATES_PER_DAY`), the days newest
//! first. The list narrows to the pages with every word typed, and to a period.

use super::library::{Visit, local_day};

/// How far back the page looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Period {
    #[default]
    All,
    Today,
    Week,
    Month,
}

impl Period {
    pub const ALL: [Period; 4] = [Period::All, Period::Today, Period::Week, Period::Month];

    /// The first day the period reaches back to from `today`; `None` for all of them.
    pub fn first_day(self, today: i64) -> Option<i64> {
        match self {
            Period::All => None,
            Period::Today => Some(today),
            Period::Week => Some(today - 6),
            Period::Month => Some(today - 29),
        }
    }
}

/// One line: page `visit` (where it is in the history) as last seen on `day`, at `at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub visit: usize,
    pub at: i64,
    pub day: i64,
}

/// A row of the page: a day's heading, or line `n` of that day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Day(i64),
    Line(usize),
}

/// Whether every word of `words` is in the page's title or address.
fn found(v: &Visit, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let hay = format!("{} {}", v.title, v.url).to_lowercase();
    words.iter().all(|w| hay.contains(w.as_str()))
}

/// The page's lines, the newest first.
pub fn lines(history: &[Visit], query: &str, period: Period, now: i64, offset: i64) -> Vec<Line> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let first = period.first_day(local_day(now, offset));
    let mut out: Vec<Line> = history
        .iter()
        .enumerate()
        .filter(|(_, v)| found(v, &words))
        .flat_map(|(n, v)| {
            v.seen(offset)
                .into_iter()
                .map(move |at| Line { visit: n, at, day: local_day(at, offset) })
                .filter(|line| first.is_none_or(|first| line.day >= first))
        })
        .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at).then(a.visit.cmp(&b.visit)));
    out
}

/// The rows: each day's heading, then its lines.
pub fn rows(lines: &[Line]) -> Vec<Row> {
    let mut out = Vec::with_capacity(lines.len() + 8);
    let mut day = None;
    for (n, line) in lines.iter().enumerate() {
        if day != Some(line.day) {
            out.push(Row::Day(line.day));
            day = Some(line.day);
        }
        out.push(Row::Line(n));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::library::Library;
    use super::*;

    const DAY: i64 = 86_400;
    /// Brasília: three hours west of UTC.
    const OFFSET: i64 = -3 * 3600;
    /// 20 December 2026, 15:00 in Brasília.
    const NOW: i64 = 1_797_789_600;

    fn library() -> Library {
        let mut lib = Library {
            utc_offset: OFFSET,
            ..Library::default()
        };
        // Today twice (one line), yesterday, and a week and a half ago.
        lib.record_visit("https://news.example/a", "Morning news", NOW - 10 * DAY);
        lib.record_visit("https://news.example/a", "Morning news", NOW - DAY);
        lib.record_visit("https://news.example/a", "Morning news", NOW - 3600);
        lib.record_visit("https://news.example/a", "Morning news", NOW - 60);
        lib.record_visit("https://docs.rs/serde", "serde - Rust", NOW - 1800);
        lib
    }

    #[test]
    fn a_page_is_one_line_a_day_at_its_last_visit_that_day() {
        let lib = library();
        let all = lines(&lib.history, "", Period::All, NOW, OFFSET);
        let news: Vec<&Line> = all.iter().filter(|l| lib.history[l.visit].url.contains("news")).collect();
        assert_eq!(news.len(), 3, "today, yesterday and ten days ago");
        assert_eq!(news[0].at, NOW - 60, "today's line is the latest visit");
        assert!(all.windows(2).all(|w| w[0].at >= w[1].at), "newest first");
        let r = rows(&all);
        assert_eq!(r[0], Row::Day(local_day(NOW, OFFSET)));
        assert_eq!(r.iter().filter(|r| matches!(r, Row::Day(_))).count(), 3);
    }

    #[test]
    fn days_begin_at_the_users_midnight_not_greenwichs() {
        let mut lib = Library {
            utc_offset: OFFSET,
            ..Library::default()
        };
        // 22:30 and 23:30 on the 19th in Brasília: the 20th already in UTC.
        let evening = NOW - 15 * 3600 - 5400;
        lib.record_visit("https://a.example", "A", evening);
        lib.record_visit("https://a.example", "A", evening + 3600);
        lib.record_visit("https://a.example", "A", NOW);
        let all = lines(&lib.history, "", Period::All, NOW, OFFSET);
        assert_eq!(all.len(), 2, "the evening is one day, today another");
        assert_eq!(all[1].day, local_day(NOW, OFFSET) - 1);
    }

    #[test]
    fn words_and_periods_narrow_the_list() {
        let lib = library();
        let found = lines(&lib.history, "SERDE rust", Period::All, NOW, OFFSET);
        assert_eq!(found.len(), 1);
        assert_eq!(lines(&lib.history, "", Period::Today, NOW, OFFSET).len(), 2);
        assert_eq!(lines(&lib.history, "", Period::Week, NOW, OFFSET).len(), 3);
        assert_eq!(lines(&lib.history, "", Period::Month, NOW, OFFSET).len(), 4);
        assert!(lines(&lib.history, "nothing like it", Period::All, NOW, OFFSET).is_empty());
    }

    #[test]
    fn removing_a_line_or_a_day_takes_only_those_visits() {
        let mut lib = library();
        let today = local_day(NOW, OFFSET);
        lib.remove_visit_on("https://news.example/a", today);
        let all = lines(&lib.history, "", Period::All, NOW, OFFSET);
        assert_eq!(all.len(), 3, "the news keeps its other days, serde stays");
        assert!(all.iter().all(|l| !(l.day == today && lib.history[l.visit].url.contains("news"))));
        lib.remove_day(today - 1);
        assert_eq!(lines(&lib.history, "", Period::All, NOW, OFFSET).len(), 2);
        lib.remove_visit_on("https://docs.rs/serde", today);
        assert!(lib.history.iter().all(|v| !v.url.contains("serde")), "a page with no day left is gone");
    }

    #[test]
    fn clearing_the_last_hour_keeps_what_came_before() {
        let mut lib = library();
        lib.remove_since(NOW - 3600 - 1);
        let all = lines(&lib.history, "", Period::All, NOW, OFFSET);
        assert!(all.iter().all(|l| l.at < NOW - 3600 - 1), "nothing of the last hour");
        assert!(lib.history.iter().any(|v| v.url.contains("news")), "the news was read before");
        assert!(lib.history.iter().all(|v| !v.url.contains("serde")), "serde was only read then");
        let news = lib.history.iter().find(|v| v.url.contains("news")).unwrap();
        assert_eq!(news.last, NOW - DAY, "its last visit is yesterday's now");
    }

    #[test]
    fn pages_kept_before_days_were_still_list_and_survive_removals_elsewhere() {
        let mut lib = library();
        lib.history.push(Visit {
            title: "Old".into(),
            url: "https://old.example".into(),
            last: NOW - 40 * DAY,
            count: 3,
            ..Visit::default()
        });
        let all = lines(&lib.history, "old", Period::All, NOW, OFFSET);
        assert_eq!(all.len(), 1);
        lib.remove_day(local_day(NOW, OFFSET));
        assert!(lib.history.iter().any(|v| v.url.contains("old")), "untouched by a day it was not seen on");
    }
}

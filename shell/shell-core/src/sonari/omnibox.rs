//! How the Smart Search field ranks what it offers, after Chromium's omnibox: each source scores
//! its matches on one scale, the best scored becomes the default, and only a match Chrome would
//! inline (a page typed or visited often whose address starts as typed) completes the field.
//!
//! - **History URL** (Chromium's `HistoryURLProvider`): pages whose address starts with what was
//!   typed (after `http(s)://`, `www.` and `m.`). A page only counts when it is *significant*: typed
//!   at least once, visited four times, or visited in the last three days. They are ordered as
//!   Chrome orders them (typed before not, the site's own root before its inner pages, then typed
//!   count, visit count and recency); the best is inlined at 1413, the site's root put in its
//!   place when it starts as typed too, and the rest follow from 900.
//! - **History quick** (Chromium's `HistoryQuickProvider`): pages where every word typed is found
//!   anywhere in the address or the title. Each is scored by *topicality* (where the words fall:
//!   the start of the host weighs most, then a word start in the host, the path, then the title)
//!   times *frecency* (the last ten visits, each worth more the more recent, a typed one twenty
//!   times a clicked one), kept under 1200.
//! - **Favorites**: as bookmarks, found by title words or address, scored like history quick with
//!   the boost Chrome gives bookmarked pages; one whose address starts as typed can be inlined.
//! - **What you typed**: going to it as an address (1203 when it reads as one), and searching it
//!   (1300 for words, 1150 when it reads as an address), as Chrome's verbatim matches.

use super::library::{Library, Visit, page_key};

/// The relevance of the history match the field completes (`kScoreForBestInlineableResult`).
pub const INLINE: i32 = 1413;
/// Going to what was typed, when it reads as an address (`kScoreForWhatYouTypedResult`).
pub const WHAT_YOU_TYPED: i32 = 1203;
/// Searching what was typed, when it reads as words (`kNonURLVerbatimRelevance`).
pub const VERBATIM_SEARCH: i32 = 1300;
/// Searching what was typed, when it reads as an address.
pub const VERBATIM_SEARCH_FOR_ADDRESS: i32 = 1150;
/// Where history matches that are not inlined start (`kBaseScoreForNonInlineableResult`).
pub const NON_INLINE_BASE: i32 = 900;
/// The highest a match found mid-address or by title can score (it never beats searching words).
pub const QUICK_MOST: i32 = 1199;

/// A page counts when typed this often, visited this often, or visited this recently
/// (`kLowQualityMatchTypedLimit`, `kLowQualityMatchVisitLimit`, `kLowQualityMatchAgeLimitInDays`).
const SIGNIFICANT_TYPED: u32 = 1;
const SIGNIFICANT_VISITS: u32 = 4;
const SIGNIFICANT_DAYS: i64 = 3;
/// A typed visit weighs this many clicked ones.
const TYPED_VISIT: f32 = 20.0;
/// A bookmarked page's visits weigh this much more.
const BOOKMARK_BOOST: f32 = 10.0;
const DAY: i64 = 86_400;

/// How what was typed reads, as Chrome's `AutocompleteInput` types it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    /// An address: a scheme, a host with a dot, `localhost`.
    Url,
    /// Words.
    Query,
    /// One word: an address or a search, as the history says.
    Unknown,
}

pub fn input_kind(typed: &str, looks_like_address: bool) -> InputKind {
    let typed = typed.trim();
    if typed.contains("://") || looks_like_address {
        InputKind::Url
    } else if typed.contains(char::is_whitespace) || typed.starts_with('?') {
        InputKind::Query
    } else {
        InputKind::Unknown
    }
}

/// Where a match comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    History,
    Favorite,
    WhatYouTyped,
    Search,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scored {
    pub source: Source,
    pub title: String,
    /// The page; for a search, the words.
    pub target: String,
    pub relevance: i32,
    /// The field may complete this match's address after what was typed.
    pub inline: bool,
}

/// An address without its scheme, `www.` and `m.`: what typing is matched against.
pub fn stripped(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.strip_prefix("m.").unwrap_or(rest)
}

/// What was typed, stripped the same way and lowercased.
fn typed_form(typed: &str) -> String {
    stripped(&typed.trim().to_lowercase()).to_string()
}

fn host_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// The site's root page (`https://github.com/`) of `url`.
fn root_of(url: &str) -> String {
    let scheme = url.split_once("://").map_or("https", |(s, _)| s);
    format!("{scheme}://{}/", host_of(url))
}

fn is_root(url: &str) -> bool {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.find('/').is_none_or(|at| rest[at..].trim_end_matches('/').is_empty())
}

/// Chrome's recency buckets: what a visit `days` old is worth.
fn recency(days: i64) -> f32 {
    match days {
        ..=4 => 100.0,
        5..=14 => 70.0,
        15..=31 => 50.0,
        32..=90 => 30.0,
        _ => 10.0,
    }
}

/// How often and how recently `visit` was used, over its last ten visits.
pub fn frecency(visit: &Visit, bookmarked: bool, now: i64) -> f32 {
    let boost = if bookmarked { BOOKMARK_BOOST } else { 1.0 };
    let visits: Vec<(i64, bool)> = if visit.recent.is_empty() {
        // Kept before visits were: as many as counted, all at the last.
        let typed = visit.typed.min(10) as usize;
        (0..visit.count.clamp(1, 10) as usize).map(|n| (visit.last, n < typed)).collect()
    } else {
        visit.recent.clone()
    };
    let summed: f32 = visits
        .iter()
        .take(10)
        .map(|&(at, typed)| recency((now - at).max(0) / DAY) * if typed { TYPED_VISIT } else { 1.0 } * boost)
        .sum();
    // As Chrome: the visits' worth spread over ten, so a page seen once scores less.
    summed / 10.0
}

fn significant(visit: &Visit, now: i64) -> bool {
    visit.typed >= SIGNIFICANT_TYPED
        || visit.count >= SIGNIFICANT_VISITS
        || now - visit.last <= SIGNIFICANT_DAYS * DAY
}

/// Where in `url` and `title` each of `terms` falls, as Chrome's topicality weighs it: 0 when a
/// term is found nowhere.
fn topicality(terms: &[String], url: &str, title: &str) -> f32 {
    let lower = stripped(url).to_lowercase();
    let host_len = host_of(&lower).len();
    let title = title.to_lowercase();
    let word_start = |text: &str, at: usize| at == 0 || !text[..at].chars().last().is_some_and(char::is_alphanumeric);
    let mut total = 0.0;
    for term in terms {
        let mut best: f32 = 0.0;
        for (at, _) in lower.match_indices(term.as_str()) {
            let score = match (at < host_len, at == 0, word_start(&lower, at)) {
                (true, true, _) => 10.0,
                (true, false, true) => 8.0,
                (true, false, false) => 3.0,
                (false, _, true) => 5.0,
                (false, _, false) if term.len() >= 3 => 2.0,
                _ => 0.0,
            };
            best = best.max(score);
        }
        for (at, _) in title.match_indices(term.as_str()) {
            best = best.max(if word_start(&title, at) { 4.0 } else if term.len() >= 3 { 1.0 } else { 0.0 });
        }
        if best == 0.0 {
            return 0.0;
        }
        total += best;
    }
    total / terms.len().max(1) as f32
}

/// A score under [`QUICK_MOST`] from topicality (0..10) and frecency.
fn quick_relevance(topical: f32, frecent: f32) -> i32 {
    let raw = (topical / 10.0) * frecent;
    // Rises fast for the first visits and slowly after, as Chrome's curve does.
    let shaped = 1.0 - (-raw / 120.0).exp();
    (600.0 + 599.0 * shaped).round().min(QUICK_MOST as f32) as i32
}

/// The matches from history whose address starts as typed, best first, with the site's root
/// promoted, as `HistoryURLProvider` gives them.
fn history_url(input: &str, library: &Library, now: i64) -> Vec<Scored> {
    let typed = typed_form(input);
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return Vec::new();
    }
    let mut hits: Vec<&Visit> = library
        .history
        .iter()
        .filter(|v| significant(v, now) && stripped(&v.url).to_lowercase().starts_with(&typed))
        .collect();
    hits.sort_by(|a, b| {
        (b.typed > 0)
            .cmp(&(a.typed > 0))
            .then(is_root(&b.url).cmp(&is_root(&a.url)))
            .then(b.typed.cmp(&a.typed))
            .then(b.count.cmp(&a.count))
            .then(b.last.cmp(&a.last))
    });
    let mut out: Vec<Scored> = Vec::new();
    for (n, visit) in hits.iter().enumerate() {
        let mut target = visit.url.clone();
        let mut title = visit.label();
        if n == 0 && !is_root(&visit.url) {
            // `PromoteOrCreateShorterSuggestion`: the site's root, when it starts as typed too.
            let root = root_of(&visit.url);
            if stripped(&root).to_lowercase().starts_with(&typed) {
                if let Some(known) = library.history.iter().find(|v| v.url.trim_end_matches('/') == root.trim_end_matches('/')) {
                    title = known.label();
                } else {
                    title = stripped(&root).trim_end_matches('/').to_string();
                }
                target = root;
            }
        }
        let inline = n == 0 && (visit.typed > 0 || visit.count >= SIGNIFICANT_VISITS || library.is_favorite(&visit.url));
        let relevance = if inline { INLINE } else { NON_INLINE_BASE + (8 - n.min(8) as i32) };
        out.push(Scored {
            source: Source::History,
            title,
            target,
            relevance,
            inline,
        });
    }
    out
}

/// The matches by words anywhere in the address or the title, as `HistoryQuickProvider` and
/// the bookmark provider score them.
fn quick(input: &str, library: &Library, now: i64) -> Vec<Scored> {
    let terms: Vec<String> = input.split_whitespace().map(typed_form).filter(|t| !t.is_empty()).collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let favorites = library.favorite_keys();
    for visit in &library.history {
        let topical = topicality(&terms, &visit.url, &visit.title);
        if topical == 0.0 || !significant(visit, now) {
            continue;
        }
        let bookmarked = favorites.contains(&page_key(&visit.url));
        out.push(Scored {
            source: Source::History,
            title: visit.label(),
            target: visit.url.clone(),
            relevance: quick_relevance(topical, frecency(visit, bookmarked, now)),
            inline: false,
        });
    }
    for mark in library.favorite_pages() {
        let topical = topicality(&terms, &mark.url, &mark.title);
        if topical == 0.0 {
            continue;
        }
        let visit = library.history.iter().find(|v| v.url == mark.url);
        // A favorite never visited still counts as bookmarked once.
        let frecent = visit.map_or(BOOKMARK_BOOST * 100.0 / 10.0, |v| frecency(v, true, now));
        let starts = stripped(&mark.url).to_lowercase().starts_with(&typed_form(input));
        let inline = starts && !input.contains(char::is_whitespace);
        out.push(Scored {
            source: Source::Favorite,
            title: if mark.title.is_empty() { stripped(&mark.url).to_string() } else { mark.title.clone() },
            target: mark.url.clone(),
            relevance: if inline { INLINE - 1 } else { quick_relevance(topical, frecent) },
            inline,
        });
    }
    out
}

/// Everything the field can offer for `input`, best first, one line per page.
pub fn rank(input: &str, library: &Library, looks_like_address: bool, now: i64) -> Vec<Scored> {
    let input = input.trim();
    if input.is_empty() {
        return Vec::new();
    }
    let kind = input_kind(input, looks_like_address);
    let mut all = history_url(input, library, now);
    all.extend(quick(input, library, now));
    if kind == InputKind::Url {
        all.push(Scored {
            source: Source::WhatYouTyped,
            title: input.to_string(),
            target: input.to_string(),
            relevance: WHAT_YOU_TYPED,
            inline: false,
        });
    }
    all.push(Scored {
        source: Source::Search,
        title: input.to_string(),
        target: input.to_string(),
        relevance: if kind == InputKind::Url { VERBATIM_SEARCH_FOR_ADDRESS } else { VERBATIM_SEARCH },
        inline: false,
    });
    // Words never complete into an address: only the search stays on top of them.
    if kind == InputKind::Query {
        for m in &mut all {
            m.inline = false;
            if m.source != Source::Search {
                m.relevance = m.relevance.min(QUICK_MOST);
            }
        }
    }
    all.sort_by_key(|m| std::cmp::Reverse(m.relevance));
    // One line per page, the best scored kept (`AutocompleteResult::DeduplicateMatches`).
    let mut seen: Vec<String> = Vec::new();
    all.retain(|m| {
        if m.source == Source::Search || m.source == Source::WhatYouTyped {
            return true;
        }
        let key = stripped(&m.target).trim_end_matches('/').to_lowercase();
        if seen.contains(&key) {
            return false;
        }
        seen.push(key);
        true
    });
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn visit(url: &str, title: &str, count: u32, typed: u32, days_ago: i64) -> Visit {
        let last = NOW - days_ago * DAY;
        Visit {
            url: url.into(),
            title: title.into(),
            count,
            typed,
            last,
            recent: (0..count.min(10)).map(|n| (last, n < typed)).collect(),
            ..Visit::default()
        }
    }

    fn library(visits: Vec<Visit>) -> Library {
        Library {
            history: visits,
            ..Library::default()
        }
    }

    #[test]
    fn a_typed_site_completes_and_its_root_is_promoted() {
        let lib = library(vec![
            visit("https://github.com/rust-lang/rust", "Rust", 9, 0, 1),
            visit("https://github.com/", "GitHub", 30, 12, 0),
            visit("https://gitlab.com/", "GitLab", 2, 0, 1),
        ]);
        let ranked = rank("git", &lib, false, NOW);
        assert_eq!(ranked[0].target, "https://github.com/");
        assert!(ranked[0].inline && ranked[0].relevance == INLINE);
        // The deep page's root is the same page: one line for it.
        assert_eq!(ranked.iter().filter(|m| m.target.contains("github.com")).count(), 2);
    }

    #[test]
    fn a_page_seen_once_long_ago_is_not_offered() {
        let lib = library(vec![visit("https://obscure.example/", "Obscure", 1, 0, 40)]);
        let ranked = rank("obs", &lib, false, NOW);
        assert!(ranked.iter().all(|m| m.source != Source::History), "{ranked:?}");
        assert_eq!(ranked[0].source, Source::Search);
    }

    #[test]
    fn a_page_found_mid_address_scores_by_use_and_never_inlines() {
        let lib = library(vec![
            visit("https://mail.google.com/mail/u/0/", "Inbox", 50, 20, 0),
            visit("https://docs.google.com/", "Docs", 3, 0, 2),
        ]);
        let ranked = rank("mail", &lib, false, NOW);
        // `mail` starts the host: History URL inlines it.
        assert_eq!(ranked[0].target, "https://mail.google.com/");
        assert!(ranked[0].inline);
        let ranked = rank("google", &lib, false, NOW);
        let first = ranked.iter().find(|m| m.source == Source::History).unwrap();
        assert!(!first.inline && first.relevance <= QUICK_MOST);
        assert!(first.target.contains("mail"), "the more used page first: {ranked:?}");
        assert_eq!(ranked[0].source, Source::Search, "searching the word stays the default");
    }

    #[test]
    fn words_search_first_and_never_complete() {
        let lib = library(vec![visit("https://rust-lang.org/learn", "Learn Rust", 20, 5, 0)]);
        let ranked = rank("learn rust", &lib, false, NOW);
        assert_eq!(ranked[0].source, Source::Search);
        assert_eq!(ranked[0].relevance, VERBATIM_SEARCH);
        assert!(ranked.iter().all(|m| !m.inline));
        assert!(ranked.iter().any(|m| m.target.contains("rust-lang")), "found by its title");
    }

    #[test]
    fn an_address_goes_there_before_it_is_searched() {
        let ranked = rank("example.org", &Library::default(), true, NOW);
        assert_eq!(ranked[0].source, Source::WhatYouTyped);
        assert_eq!(ranked[1].source, Source::Search);
    }

    #[test]
    fn recent_and_typed_visits_weigh_more() {
        let old = visit("https://a.com/", "", 10, 0, 100);
        let new = visit("https://b.com/", "", 10, 0, 1);
        assert!(frecency(&new, false, NOW) > frecency(&old, false, NOW) * 5.0);
        let typed = visit("https://c.com/", "", 10, 10, 1);
        assert!(frecency(&typed, false, NOW) > frecency(&new, false, NOW) * 10.0);
    }

    #[test]
    fn subdomains_match_from_their_start_and_www_is_skipped() {
        let lib = library(vec![visit("https://www.youtube.com/", "YouTube", 40, 10, 0)]);
        assert!(rank("you", &lib, false, NOW)[0].inline);
        assert!(rank("www.you", &lib, true, NOW)[0].inline);
        let ranked = rank("tube", &lib, false, NOW);
        assert!(ranked.iter().all(|m| !m.inline), "mid-word never completes");
    }
}

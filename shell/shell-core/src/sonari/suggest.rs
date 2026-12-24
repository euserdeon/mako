//! What the Smart Search field offers while someone types: the Top Hit, then Favorites and
//! History that match, then the search itself, as Safari lists them.

use super::library::Library;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuggestionKind {
    /// The page most likely meant; its address can be completed in the field.
    TopHit,
    Favorite,
    History,
    /// Search for what was typed.
    Search,
    /// Go to what was typed, as an address.
    Address,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub kind: SuggestionKind,
    pub title: String,
    /// The page to open; for `Search`, the words to search for.
    pub target: String,
}

/// How many lines the list shows at most.
pub const MOST_SUGGESTIONS: usize = 8;

/// The address without its scheme and `www.`, for matching what is typed.
fn bare(url: &str) -> &str {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url);
    rest.strip_prefix("www.").unwrap_or(rest)
}

/// The rest of the address after what was typed, when the address starts with it: what the
/// field completes inline (`git` → `hub.com`).
pub fn completion(typed: &str, url: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    let bare = bare(url).trim_end_matches('/');
    let lower = bare.to_lowercase();
    let start = typed.to_lowercase();
    let start = start
        .strip_prefix("https://")
        .or_else(|| start.strip_prefix("http://"))
        .unwrap_or(&start);
    let start = start.strip_prefix("www.").unwrap_or(start);
    (lower.starts_with(start) && lower.len() > start.len()).then(|| bare[start.len()..].to_string())
}


/// The list for `typed`. `looks_like_address` is whether it would open as a site.
pub fn suggest(typed: &str, library: &Library, looks_like_address: bool) -> Vec<Suggestion> {
    suggest_at(typed, library, looks_like_address, now_secs())
}

/// Seconds since 1970.
pub(super) fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The lines for `typed` at `now`, ranked as Chrome's omnibox ranks them ([`super::omnibox`]):
/// the first is the Top Hit when Chrome would complete it in the field.
pub fn suggest_at(typed: &str, library: &Library, looks_like_address: bool, now: i64) -> Vec<Suggestion> {
    use super::omnibox::{Source, rank};
    rank(typed, library, looks_like_address, now)
        .into_iter()
        .enumerate()
        .map(|(n, m)| Suggestion {
            kind: match m.source {
                _ if n == 0 && m.inline => SuggestionKind::TopHit,
                Source::History => SuggestionKind::History,
                Source::Favorite => SuggestionKind::Favorite,
                Source::WhatYouTyped => SuggestionKind::Address,
                Source::Search => SuggestionKind::Search,
            },
            title: m.title,
            target: m.target,
        })
        .take(MOST_SUGGESTIONS)
        .collect()
}

/// The searches an engine suggests, from its OpenSearch answer: `["typed", ["one", "two"]]`.
pub fn parse_engine_suggestions(json: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    value
        .get(1)
        .and_then(|list| list.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|item| item.as_str().or_else(|| item.get("phrase")?.as_str()))
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty())
                .take(MOST_SUGGESTIONS)
                .collect()
        })
        .unwrap_or_default()
}

/// The host and the path of an `https://` address, for asking it over HTTPS.
pub fn split_https(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let at = rest.find('/').unwrap_or(rest.len());
    let (host, path) = rest.split_at(at);
    Some((host, if path.is_empty() { "/" } else { path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> Library {
        let mut lib = Library::default();
        lib.toggle_favorite("https://www.github.com/", "GitHub");
        for n in 0..3 {
            // Typed once, as Chrome counts it: then it is completed.
            lib.record_visit_typed("https://docs.rs/serde", "serde - Rust", NOW - 3600 * n, n == 0);
        }
        lib.record_visit("https://doc.rust-lang.org/book", "The Rust Book", NOW - 60);
        lib
    }

    const NOW: i64 = 1_800_000_000;
    fn suggest(typed: &str, library: &Library, address: bool) -> Vec<Suggestion> {
        suggest_at(typed, library, address, NOW)
    }

    #[test]
    fn engine_answers_are_read_and_odd_ones_give_nothing() {
        let google = r#"["rust",["rust","rust lang","rustdesk"],[],{"google:suggesttype":[]}]"#;
        assert_eq!(parse_engine_suggestions(google), ["rust", "rust lang", "rustdesk"]);
        let ddg = r#"["pão",["pão de queijo","pão de mel"]]"#;
        assert_eq!(parse_engine_suggestions(ddg), ["pão de queijo", "pão de mel"]);
        let phrases = r#"["a",[{"phrase":"apple"}]]"#;
        assert_eq!(parse_engine_suggestions(phrases), ["apple"]);
        assert!(parse_engine_suggestions("<html>").is_empty());
        assert!(parse_engine_suggestions("[]").is_empty());
        assert_eq!(split_https("https://a.com/x?q=1"), Some(("a.com", "/x?q=1")));
        assert_eq!(split_https("https://a.com"), Some(("a.com", "/")));
        assert_eq!(split_https("http://a.com"), None);
    }

    #[test]
    fn the_field_completes_the_address_as_typed() {
        assert_eq!(completion("git", "https://www.github.com/").as_deref(), Some("hub.com"));
        assert_eq!(completion("www.git", "https://www.github.com").as_deref(), Some("hub.com"));
        assert_eq!(completion("https://gi", "https://github.com").as_deref(), Some("thub.com"));
        assert_eq!(completion("github.com", "https://github.com/"), None, "nothing left");
        assert_eq!(completion("hub", "https://github.com"), None, "only from the start");
        assert_eq!(completion("git hub", "https://github.com"), None);
    }

    #[test]
    fn the_top_hit_comes_first_then_the_search_then_matches() {
        let list = suggest("git", &library(), false);
        assert_eq!(list[0].kind, SuggestionKind::TopHit);
        assert_eq!(list[0].target, "https://www.github.com/");
        assert_eq!(list[1].kind, SuggestionKind::Search);
        assert_eq!(list[1].target, "git");
        assert!(
            list.iter().filter(|s| s.target == "https://www.github.com/").count() == 1,
            "a page is listed once"
        );
    }

    #[test]
    fn history_is_a_top_hit_by_how_often_and_words_match_titles() {
        let list = suggest("docs", &library(), false);
        assert_eq!(list[0].kind, SuggestionKind::TopHit);
        // Chrome offers the site's root while what is typed has not passed its name.
        assert_eq!(list[0].target, "https://docs.rs/");
        let list = suggest("docs.rs/se", &library(), true);
        assert_eq!(list[0].target, "https://docs.rs/serde", "past the name: the page itself");
        let list = suggest("rust book", &library(), false);
        assert!(list.iter().any(|s| s.kind == SuggestionKind::History
            && s.target == "https://doc.rust-lang.org/book"));
        assert!(list.iter().all(|s| s.kind != SuggestionKind::TopHit));
        let list = suggest("example.org", &library(), true);
        assert_eq!(list[0].kind, SuggestionKind::Address);
        assert!(suggest("  ", &library(), false).is_empty());
        assert!(suggest("a", &library(), false).len() <= MOST_SUGGESTIONS);
    }
}

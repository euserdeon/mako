//! Bookmarks and history brought over from another browser: Chromium's `Bookmarks` file, the
//! bookmarks HTML file every browser exports, and what is read from their history databases.

use serde_json::Value;

use super::library::{Bookmark, Library, Visit, is_remembered};

/// What was read from another browser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Imported {
    /// In the other browser's order: its bookmarks bar first.
    pub favorites: Vec<Bookmark>,
    pub history: Vec<Visit>,
}

/// How much of an import was new.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    pub favorites: usize,
    pub history: usize,
}

/// The bookmarks of a Chromium browser's `Bookmarks` file (Chrome, Edge, Brave, Opera, Vivaldi),
/// its bookmarks bar first, folders flattened.
pub fn chromium_bookmarks(json: &str) -> Vec<Bookmark> {
    let Ok(root) = serde_json::from_str::<Value>(json.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for name in ["bookmark_bar", "other", "synced"] {
        if let Some(node) = root.get("roots").and_then(|r| r.get(name)) {
            walk(node, &mut out);
        }
    }
    out
}

fn walk(node: &Value, out: &mut Vec<Bookmark>) {
    match node.get("type").and_then(Value::as_str) {
        Some("url") => {
            let url = node.get("url").and_then(Value::as_str).unwrap_or_default();
            let title = node.get("name").and_then(Value::as_str).unwrap_or_default();
            if is_remembered(url) && url.contains(':') {
                out.push(Bookmark {
                    title: title.trim().to_string(),
                    url: url.to_string(),
                });
            }
        }
        _ => {
            if let Some(children) = node.get("children").and_then(Value::as_array) {
                for child in children {
                    walk(child, out);
                }
            }
        }
    }
}

/// The links of a bookmarks HTML file (the Netscape format that Safari, Firefox, Chrome and Edge
/// all export), in order.
pub fn html_bookmarks(html: &str) -> Vec<Bookmark> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = lower[at..].find("<a ") {
        let start = at + found;
        let Some(tag_end) = lower[start..].find('>').map(|n| start + n) else {
            break;
        };
        let Some(close) = lower[tag_end..].find("</a>").map(|n| tag_end + n) else {
            break;
        };
        let tag = &html[start..tag_end];
        if let Some(url) = attribute(tag, "href") {
            let url = decode_entities(&url);
            if is_remembered(&url) && (url.starts_with("http://") || url.starts_with("https://")) {
                out.push(Bookmark {
                    title: decode_entities(html[tag_end + 1..close].trim()),
                    url,
                });
            }
        }
        at = close + 4;
    }
    out
}

/// The value of `name="…"` in `tag`, whatever its case.
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(name) {
        let at = from + found;
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = lower[at + name.len()..].trim_start();
        if before_ok && rest.starts_with('=') {
            let value_at = tag.len() - rest.len() + 1;
            let value = tag[value_at..].trim_start();
            let quote = value.chars().next()?;
            return if quote == '"' || quote == '\'' {
                value[1..].split(quote).next().map(str::to_string)
            } else {
                value.split_whitespace().next().map(str::to_string)
            };
        }
        from = at + name.len();
    }
    None
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let Some(end) = tail.find(';').filter(|&n| n <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|n| n.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The folder of the profile a Chromium browser used last, from its `Local State` file. A
/// folder's name only, never a path.
pub fn chromium_last_profile(local_state: &str) -> Option<String> {
    let state: Value = serde_json::from_str(local_state.trim_start_matches('\u{feff}')).ok()?;
    let name = state.get("profile")?.get("last_used")?.as_str()?;
    (!name.is_empty() && !name.contains(['/', '\\', ':']) && name != "..").then(|| name.to_string())
}

/// Chromium's time (microseconds since 1601) as Unix seconds.
pub fn chromium_time(micros: i64) -> i64 {
    micros / 1_000_000 - 11_644_473_600
}

impl Library {
    /// Takes in what came from another browser: favorites Sonari does not have yet, at the end,
    /// and visits merged into its history.
    pub fn import(&mut self, imported: Imported) -> Taken {
        let mut taken = Taken::default();
        for bookmark in imported.favorites {
            if !self.is_favorite(&bookmark.url) && self.toggle_favorite(&bookmark.url, &bookmark.title) {
                taken.favorites += 1;
            }
        }
        let before = self.history.len();
        self.merge_history(imported.history.into_iter().filter(|v| is_remembered(&v.url)).collect());
        taken.history = self.history.len().saturating_sub(before);
        taken
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_bookmarks_are_flattened_bar_first() {
        let json = r#"{"roots":{
            "bookmark_bar":{"type":"folder","children":[
                {"type":"url","name":"GitHub","url":"https://github.com/"},
                {"type":"folder","name":"Dev","children":[{"type":"url","name":"Rust","url":"https://www.rust-lang.org/"}]}
            ]},
            "other":{"type":"folder","children":[{"type":"url","name":"Notes","url":"chrome://settings"},
                {"type":"url","name":"Wiki","url":"https://wikipedia.org/"}]},
            "synced":{"type":"folder","children":[]}}}"#;
        let got: Vec<_> = chromium_bookmarks(json).into_iter().map(|b| b.title).collect();
        assert_eq!(got, ["GitHub", "Rust", "Notes", "Wiki"]);
        assert!(chromium_bookmarks("not json").is_empty());
    }

    #[test]
    fn html_bookmarks_read_links_and_entities() {
        let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
            <DL><p><DT><H3>Bar</H3><DL><p>
            <DT><A HREF="https://example.com/?a=1&amp;b=2" ADD_DATE="1">Example &amp; Co</A>
            <DT><a href='https://rust-lang.org' icon="x">Rust</a>
            <DT><A HREF="javascript:alert(1)">Bookmarklet</A>
            <DT><A HREF="place:sort=8">Recent</A>
            </DL></DL>"#;
        let got = html_bookmarks(html);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].url, "https://example.com/?a=1&b=2");
        assert_eq!(got[0].title, "Example & Co");
        assert_eq!(got[1].url, "https://rust-lang.org");
    }

    #[test]
    fn importing_adds_only_whats_new_and_keeps_downloads() {
        let mut lib = Library::default();
        lib.toggle_favorite("https://a.com", "A");
        lib.record_visit("https://a.com", "A", 50);
        lib.downloads.start("https://x.com/f.zip", "C:/f.zip", None, 5);
        let taken = lib.import(Imported {
            favorites: vec![
                Bookmark { title: "A again".into(), url: "https://a.com/".into() },
                Bookmark { title: "B".into(), url: "https://b.com".into() },
            ],
            history: vec![
                Visit { title: "A".into(), url: "https://a.com".into(), last: 40, count: 9, ..Visit::default() },
                Visit { title: "C".into(), url: "https://c.com".into(), last: 30, count: 2, ..Visit::default() },
            ],
        });
        assert_eq!(taken, Taken { favorites: 1, history: 1 });
        assert_eq!(lib.favorites.len(), 2);
        assert_eq!(lib.history[0].url, "https://a.com");
        assert_eq!(lib.history[0].last, 50);
        assert_eq!(lib.history[0].count, 9);
        assert_eq!(lib.downloads.items.len(), 1);
    }

    #[test]
    fn the_last_profile_is_a_folder_name() {
        assert_eq!(chromium_last_profile(r#"{"profile":{"last_used":"Profile 1"}}"#).as_deref(), Some("Profile 1"));
        assert_eq!(chromium_last_profile(r#"{"profile":{"last_used":"..\\x"}}"#), None);
        assert_eq!(chromium_last_profile(r#"{"profile":{}}"#), None);
        assert_eq!(chromium_last_profile("nope"), None);
    }

    #[test]
    fn chromium_time_is_unix_seconds() {
        assert_eq!(chromium_time(13_000_000_000_000_000), 1_355_526_400);
    }
}

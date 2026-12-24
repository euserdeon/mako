//! Bookmarks and history brought over from another browser: Chromium's `Bookmarks` file, the
//! bookmarks HTML file every browser exports, what is read from their history databases, and the
//! passwords file (CSV) they and the password managers export when asked to.

use std::collections::HashSet;

use serde_json::Value;

use super::autofill::{AutoFillStore, Login, MOST_LOGINS, origin_of};
use super::library::{Bookmark, Library, MOST_DEPTH, Visit, is_remembered};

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

/// The bookmarks of a Chromium browser's `Bookmarks` file (Chrome, Edge, Brave, Opera, Vivaldi):
/// what its bookmarks bar holds, folders and all, then its other bookmarks as folders.
pub fn chromium_bookmarks(json: &str) -> Vec<Bookmark> {
    let Ok(root) = serde_json::from_str::<Value>(json.trim_start_matches('\u{feff}')) else {
        return Vec::new();
    };
    let node = |name: &str| root.get("roots").and_then(|r| r.get(name)).and_then(node);
    let mut out = node("bookmark_bar").and_then(|bar| bar.items).unwrap_or_default();
    out.extend(["other", "synced"].into_iter().filter_map(node).filter(|b| !b.items().is_empty()));
    out
}

fn node(node: &Value) -> Option<Bookmark> {
    let title = node.get("name").and_then(Value::as_str).unwrap_or_default();
    if node.get("type").and_then(Value::as_str) == Some("url") {
        let url = node.get("url").and_then(Value::as_str).unwrap_or_default();
        return (is_remembered(url) && url.contains(':')).then(|| Bookmark::page(title, url));
    }
    let children = node.get("children").and_then(Value::as_array)?;
    Some(Bookmark::folder(title, children.iter().filter_map(self::node).collect()))
}

/// A folder of a bookmarks HTML file while it is read: its name (none for the file itself, and
/// for one whose pages go to the folder it is in), and what it holds.
type Open = (Option<String>, Vec<Bookmark>);

/// The bookmarks of an HTML file (the Netscape format that Safari, Firefox, Chrome and Edge all
/// export), in order and in their folders. The bookmarks bar's own come first, in no folder.
pub fn html_bookmarks(html: &str) -> Vec<Bookmark> {
    let lower = html.to_ascii_lowercase();
    let mut open: Vec<Open> = vec![(None, Vec::new())];
    let mut bar = Vec::new();
    // The heading just read: the list after it is what that folder holds.
    let mut heading: Option<(String, bool)> = None;
    let mut bar_at = None;
    let mut at = 0;
    while let Some(start) = lower[at..].find('<').map(|n| at + n) {
        let Some(tag_end) = lower[start..].find('>').map(|n| start + n) else {
            break;
        };
        let tag = &html[start..tag_end];
        let name = lower[start + 1..tag_end].split(|c: char| c.is_ascii_whitespace()).next().unwrap_or_default();
        at = tag_end + 1;
        let text = |close: &str| lower[at..].find(close).map(|n| (decode_entities(html[at..at + n].trim()), at + n));
        match name {
            "a" => {
                let Some((title, end)) = text("</a>") else {
                    break;
                };
                at = end;
                let url = attribute(tag, "href").map(|url| decode_entities(&url)).unwrap_or_default();
                if is_remembered(&url)
                    && (url.starts_with("http://") || url.starts_with("https://"))
                    && let Some((_, items)) = open.last_mut()
                {
                    items.push(Bookmark::page(&title, &url));
                }
            }
            "h3" => {
                let Some((title, end)) = text("</h3>") else {
                    break;
                };
                at = end;
                heading = Some((title, attribute(tag, "personal_toolbar_folder").is_some()));
            }
            "dl" => {
                let deep = open.len() > MOST_DEPTH;
                let (title, is_bar) = heading.take().unwrap_or_default();
                if is_bar {
                    bar_at = Some(open.len());
                }
                open.push(((!title.is_empty() && !deep).then_some(title), Vec::new()));
            }
            "/dl" if open.len() > 1 => close_folder(&mut open, &mut bar, &mut bar_at),
            _ => {}
        }
    }
    while open.len() > 1 {
        close_folder(&mut open, &mut bar, &mut bar_at);
    }
    bar.extend(open.pop().map(|(_, items)| items).unwrap_or_default());
    bar
}

fn close_folder(open: &mut Vec<Open>, bar: &mut Vec<Bookmark>, bar_at: &mut Option<usize>) {
    let Some((title, items)) = open.pop() else {
        return;
    };
    if *bar_at == Some(open.len()) {
        *bar_at = None;
        bar.extend(items);
        return;
    }
    if let Some((_, into)) = open.last_mut() {
        match title {
            Some(title) => into.push(Bookmark::folder(&title, items)),
            None => into.extend(items),
        }
    }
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

/// The lines of a CSV file, each cut at `mark`: a value in quotes may hold the mark, a line's end
/// and quotes of its own, doubled.
fn csv_lines(text: &str, mark: char) -> Vec<Vec<String>> {
    let (mut lines, mut line, mut value) = (Vec::new(), Vec::new(), String::new());
    let (mut quoted, mut chars) = (false, text.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                value.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if value.is_empty() => quoted = true,
            _ if quoted => value.push(c),
            _ if c == mark => line.push(std::mem::take(&mut value)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                line.push(std::mem::take(&mut value));
                lines.push(std::mem::take(&mut line));
            }
            _ => value.push(c),
        }
    }
    if !value.is_empty() || !line.is_empty() {
        line.push(value);
        lines.push(line);
    }
    lines
}

/// The sign-ins of a passwords file, as Chromium's browsers, Firefox, Safari and the password
/// managers write it: what each column is, its first line says. What is no website's (an app's, a
/// note) stays out. None when the file has no such columns.
pub fn csv_logins(text: &str) -> Option<Vec<Login>> {
    let text = text.trim_start_matches('\u{feff}');
    // A spreadsheet may have written it again with its own mark.
    let head = text.lines().next()?;
    let mark = [',', ';', '\t'].into_iter().max_by_key(|&mark| (head.matches(mark).count(), mark == ','))?;
    let mut lines = csv_lines(text, mark).into_iter();
    let names: Vec<String> = lines.next()?.iter().map(|name| name.trim().to_lowercase()).collect();
    let column = |known: &[&str]| known.iter().find_map(|name| names.iter().position(|n| n == name));
    let site = column(&["url", "login_uri", "website", "web site"])?;
    let user = column(&["username", "login_username", "user name", "login name", "login"]);
    let password = column(&["password", "login_password"])?;
    let login = |line: Vec<String>| {
        let url = line.get(site)?.trim();
        let origin = if url.contains("://") { origin_of(url) } else { origin_of(&format!("https://{url}")) }?;
        let password = line.get(password).filter(|password| !password.is_empty())?.clone();
        let username = user.and_then(|at| line.get(at)).map(|name| name.trim().to_string()).unwrap_or_default();
        Some(Login { origin, username, password, uses: 0, last: 0 })
    };
    Some(lines.filter_map(login).collect())
}

impl AutoFillStore {
    /// Takes in the sign-ins of a passwords file, and says how many are new. One Sonari has stays as
    /// it is, being the one used here; none of its own makes room for these.
    pub fn import_logins(&mut self, logins: Vec<Login>) -> usize {
        let mut known: HashSet<(String, String)> = self.logins.iter().map(|l| (l.origin.clone(), l.username.clone())).collect();
        let room = MOST_LOGINS.saturating_sub(self.logins.len());
        let before = self.logins.len();
        self.logins.extend(logins.into_iter().filter(|l| known.insert((l.origin.clone(), l.username.clone()))).take(room));
        self.logins.len() - before
    }
}

impl Library {
    /// Takes in what came from another browser: favorites Sonari does not have yet, at the end or
    /// in the folders of the same name, and visits merged into its history.
    pub fn import(&mut self, imported: Imported) -> Taken {
        let mut taken = Taken { favorites: self.take_favorites(imported.favorites), history: 0 };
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
    fn chromium_bookmarks_keep_their_folders_bar_first() {
        let json = r#"{"roots":{
            "bookmark_bar":{"type":"folder","children":[
                {"type":"url","name":"GitHub","url":"https://github.com/"},
                {"type":"folder","name":"Dev","children":[{"type":"url","name":"Rust","url":"https://www.rust-lang.org/"}]}
            ]},
            "other":{"type":"folder","name":"Other bookmarks","children":[{"type":"url","name":"Notes","url":"chrome://settings"},
                {"type":"url","name":"Wiki","url":"https://wikipedia.org/"}]},
            "synced":{"type":"folder","children":[]}}}"#;
        let got = chromium_bookmarks(json);
        let names: Vec<&str> = got.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(names, ["GitHub", "Dev", "Other bookmarks"]);
        assert_eq!(got[1].items()[0].title, "Rust");
        assert_eq!(got[2].pages().len(), 2);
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
        let folders = html_bookmarks(html);
        assert_eq!((folders.len(), folders[0].title.as_str()), (1, "Bar"));
        let got = folders[0].items();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].url, "https://example.com/?a=1&b=2");
        assert_eq!(got[0].title, "Example & Co");
        assert_eq!(got[1].url, "https://rust-lang.org");
    }

    #[test]
    fn html_folders_come_as_they_are_and_the_bars_own_first() {
        let html = r#"<DL><p>
            <DT><A HREF="https://loose.com">Loose</A>
            <DT><H3 ADD_DATE="1" PERSONAL_TOOLBAR_FOLDER="true">Bookmarks Toolbar</H3>
            <DL><p>
                <DT><A HREF="https://bar.com">Bar</A>
                <DT><H3>Dev &amp; Co</H3>
                <DL><p><DT><A HREF="https://dev.com">Dev</A></DL><p>
            </DL><p>
            <DT><H3>Other</H3>
            <DL><p><DT><A HREF="https://other.com">Other page</A>"#;
        let got = html_bookmarks(html);
        let names: Vec<&str> = got.iter().map(|b| b.title.as_str()).collect();
        assert_eq!(names, ["Bar", "Dev & Co", "Loose", "Other"], "a file cut short still reads");
        assert_eq!(got[1].items()[0].url, "https://dev.com");
        assert_eq!(got[3].items()[0].title, "Other page");
        // As deep as a file goes, nothing is lost and nothing gives way.
        let deep = format!("{}<A HREF=\"https://deep.com\">Deep</A>", "<H3>In</H3><DL>".repeat(50_000));
        let got = html_bookmarks(&deep);
        assert_eq!(got[0].pages().len(), 1);
    }

    #[test]
    fn a_passwords_file_is_read_whoever_wrote_it() {
        let read = |text: &str| -> Vec<(String, String, String)> {
            csv_logins(text).expect("a passwords file").into_iter().map(|l| (l.origin, l.username, l.password)).collect()
        };
        let one = |origin: &str, user: &str, password: &str| (origin.to_string(), user.to_string(), password.to_string());
        // Chrome, Edge, Brave, Opera, Vivaldi; an Android app's is no website's.
        let chromium = "name,url,username,password,note\r\nsite.com,https://www.site.com/login?a=1,ana,\"a,b\"\"c\",\r\n\
            app,android://hash@com.app/,ana,x,\r\nempty,https://b.com/,ana,,\r\nc,https://c.com:8443/,,só,\"two\nlines\"\r\n";
        assert_eq!(read(chromium), [one("https://www.site.com", "ana", "a,b\"c"), one("https://c.com:8443", "", "só")]);
        let firefox = "\u{feff}\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\"\n\
            \"https://f.com\",\"bia\",\" spaces \",,\"https://f.com\",\"{1}\"";
        assert_eq!(read(firefox), [one("https://f.com", "bia", " spaces ")], "a password is never trimmed");
        assert_eq!(read("Title,URL,Username,Password,Notes,OTPAuth\nS,https://s.com/,caio,p,,\n"), [one("https://s.com", "caio", "p")]);
        let bitwarden = "folder,favorite,type,name,notes,fields,reprompt,login_uri,login_username,login_password,login_totp\n\
            ,,login,S,,,0,bare.com,ana,p,\n,,note,N,text,,0,,,,\n";
        assert_eq!(read(bitwarden), [one("https://bare.com", "ana", "p")]);
        assert_eq!(read("url;username;password\nhttps://p.com;ana;a,b\n"), [one("https://p.com", "ana", "a,b")]);
        assert_eq!(csv_logins("name,url\nA,https://a.com"), None, "no passwords in it");
        assert_eq!(csv_logins(""), None);
        assert!(csv_logins("<!DOCTYPE NETSCAPE-Bookmark-file-1>").is_none());
    }

    #[test]
    fn imported_passwords_never_take_the_place_of_ones_own() {
        let login = |site: &str, password: &str| Login { origin: format!("https://{site}"), username: "ana".into(), password: password.into(), uses: 0, last: 0 };
        let mut store = AutoFillStore::default();
        store.save_login("https://mine.com", "ana", "newest", 9);
        assert_eq!(store.import_logins(vec![login("mine.com", "old"), login("a.com", "1"), login("a.com", "2")]), 1);
        assert_eq!(store.logins[0].password, "newest");
        assert_eq!((store.logins.len(), store.logins[1].password.as_str()), (2, "1"));
        let many = (0..MOST_LOGINS + 10).map(|n| login(&format!("s{n}.com"), "p")).collect();
        assert_eq!(store.import_logins(many), MOST_LOGINS - 2);
        // Kept as they are read again.
        let kept = AutoFillStore::from_json(&store.to_json());
        assert_eq!(kept.logins.len(), MOST_LOGINS);
        assert!(kept.logins.iter().any(|l| l.password == "newest"));
    }

    #[test]
    fn importing_adds_only_whats_new_and_keeps_downloads() {
        let mut lib = Library::default();
        lib.toggle_favorite("https://a.com", "A");
        lib.record_visit("https://a.com", "A", 50);
        lib.downloads.start("https://x.com/f.zip", "C:/f.zip", None, 5);
        let taken = lib.import(Imported {
            favorites: vec![
                Bookmark::page("A again", "https://a.com/"),
                Bookmark::page("B", "https://b.com"),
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

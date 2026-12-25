//! Finding the other browsers on this PC and reading their bookmarks and history, off the
//! window's thread; and the files they export, bookmarks and passwords. Saved passwords and cookies
//! each browser locks to itself: passwords come in the file the user has it export, cookies do not.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use rusqlite::{Connection, OpenFlags};
use shell_core::sonari::import::{
    Imported, chromium_bookmarks, chromium_last_profile, chromium_time, csv_logins, html_bookmarks,
};
use shell_core::sonari::autofill::Login;
use shell_core::sonari::open_tabs::{OpenTab, chromium_open_tabs, firefox_open_tabs};
use shell_core::sonari::library::{Bookmark, MOST_DEPTH, Visit};

use super::import_icons;
use crate::app_window::AppWakeHandle;

/// How many pages of another browser's history come over, the most recent first.
const MOST_VISITS: usize = 5000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Browser {
    Chrome,
    Edge,
    Brave,
    Vivaldi,
    Opera,
    OperaGx,
    Firefox,
}

/// A file another browser exported.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum File {
    Bookmarks,
    Passwords,
}

impl File {
    /// The files a dialog offers for it.
    pub(super) fn spec(self) -> &'static str {
        match self {
            Self::Bookmarks => "*.html;*.htm",
            Self::Passwords => "*.csv",
        }
    }
}

/// The sign-ins a passwords file had. What they are never gets into a log.
pub(super) struct Logins(pub Vec<Login>);

impl std::fmt::Debug for Logins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple(stringify!(Logins)).field(&self.0.len()).finish()
    }
}

/// Another browser found on this PC, and the folder of its profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub browser: Browser,
    pub profile: PathBuf,
}

/// What an import came back with.
#[derive(Debug)]
pub(super) enum Outcome {
    Read {
        from: Option<Browser>,
        imported: Imported,
        /// Its history could not be read: the browser has it open.
        history_locked: bool,
        /// The pages it had open; `None` when it has the list of them open.
        tabs: Option<Vec<OpenTab>>,
    },
    /// A passwords file's.
    Logins(Logins),
    /// The passwords file has none, or is something else.
    NoLogins,
    Failed(Option<Browser>),
}

/// The other browsers on this PC that have something to bring over.
pub(super) fn find_all() -> Vec<Found> {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
    let mut out = Vec::new();
    let chromium = [
        (Browser::Chrome, local.as_ref().map(|l| l.join(r"Google\Chrome\User Data"))),
        (Browser::Edge, local.as_ref().map(|l| l.join(r"Microsoft\Edge\User Data"))),
        (Browser::Brave, local.as_ref().map(|l| l.join(r"BraveSoftware\Brave-Browser\User Data"))),
        (Browser::Vivaldi, local.as_ref().map(|l| l.join(r"Vivaldi\User Data"))),
        (Browser::Opera, roaming.as_ref().map(|r| r.join(r"Opera Software\Opera Stable"))),
        (Browser::OperaGx, roaming.as_ref().map(|r| r.join(r"Opera Software\Opera GX Stable"))),
    ];
    for (browser, dir) in chromium {
        let Some(dir) = dir else { continue };
        if let Some(profile) = chromium_profile(&dir) {
            out.push(Found { browser, profile });
        }
    }
    if let Some(profile) = roaming.and_then(|r| firefox_profile(&r.join(r"Mozilla\Firefox\Profiles"))) {
        out.push(Found {
            browser: Browser::Firefox,
            profile,
        });
    }
    out
}

/// The profile in `dir` with something to bring over: the one used last, or the folder itself, where
/// Opera kept its only one.
fn chromium_profile(dir: &Path) -> Option<PathBuf> {
    let kept = |profile: &PathBuf| profile.join("Bookmarks").is_file() || profile.join("History").is_file();
    [last_profile(dir), dir.to_path_buf()].into_iter().find(kept)
}

/// The folder of the Chromium profile used last (`Local State` says), else of the first one.
fn last_profile(user_data: &Path) -> PathBuf {
    std::fs::read_to_string(user_data.join("Local State"))
        .ok()
        .and_then(|text| chromium_last_profile(&text))
        .map(|name| user_data.join(name))
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| user_data.join("Default"))
}

/// The Firefox profile used last: the one whose history was written most recently.
fn firefox_profile(profiles: &Path) -> Option<PathBuf> {
    std::fs::read_dir(profiles)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let places = entry.path().join("places.sqlite");
            let when = std::fs::metadata(&places).and_then(|m| m.modified()).ok()?;
            Some((when, entry.path()))
        })
        .max_by_key(|(when, _)| *when)
        .map(|(_, dir)| dir)
}

/// Reads imports on threads of their own and wakes the window with what they found.
pub(super) struct Importer {
    tx: Sender<Outcome>,
    rx: Receiver<Outcome>,
    wake: AppWakeHandle,
    pub busy: bool,
}

impl Importer {
    pub(super) fn new(wake: AppWakeHandle) -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            wake,
            busy: false,
        }
    }

    /// The window is another one now.
    pub(super) fn wakes(&mut self, wake: AppWakeHandle) {
        self.wake = wake;
    }

    /// Reads `found`'s bookmarks and history, and keeps its sites' icons in `icons`.
    /// `other` names the folder for what was outside its bookmarks bar.
    pub(super) fn start_browser(&mut self, found: Found, other: &'static str, icons: Option<PathBuf>) {
        self.run(move || read_browser(&found, other, icons.as_deref()));
    }

    /// Reads a file another browser exported.
    pub(super) fn start_file(&mut self, file: File, path: PathBuf) {
        self.run(move || match std::fs::read(&path) {
            Ok(bytes) if file == File::Passwords => match csv_logins(&String::from_utf8_lossy(&bytes)) {
                Some(logins) if !logins.is_empty() => Outcome::Logins(Logins(logins)),
                _ => Outcome::NoLogins,
            },
            Ok(bytes) => Outcome::Read {
                from: None,
                imported: Imported {
                    favorites: html_bookmarks(&String::from_utf8_lossy(&bytes)),
                    history: Vec::new(),
                },
                history_locked: false,
                tabs: Some(Vec::new()),
            },
            Err(_) => Outcome::Failed(None),
        });
    }

    fn run(&mut self, job: impl FnOnce() -> Outcome + Send + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        let (tx, wake) = (self.tx.clone(), self.wake);
        let _ = std::thread::Builder::new()
            .name("sonari-import".into())
            .spawn(move || {
                let _ = tx.send(job());
                wake.wake();
            });
    }

    /// What finished since last asked.
    pub(super) fn take(&mut self) -> Option<Outcome> {
        let outcome = self.rx.try_recv().ok()?;
        self.busy = false;
        Some(outcome)
    }
}

fn read_browser(found: &Found, other: &str, icons: Option<&Path>) -> Outcome {
    let from = Some(found.browser);
    let read = if found.browser == Browser::Firefox {
        read_firefox(&found.profile, other)
    } else {
        read_chromium(&found.profile)
    };
    match read {
        Some((imported, history_locked)) => {
            let mut tabs = match found.browser {
                Browser::Firefox => Some(firefox_tabs(&found.profile)),
                _ => chromium_tabs(&found.profile),
            };
            name_tabs(tabs.as_deref_mut().unwrap_or_default(), &imported.history);
            if let Some(dir) = icons {
                import_icons::bring(found, &imported, tabs.as_deref().unwrap_or_default(), dir);
            }
            Outcome::Read { from, imported, history_locked, tabs }
        }
        None => Outcome::Failed(from),
    }
}

/// A browser may write a tab down before its page says what it is called: its history knows.
fn name_tabs(tabs: &mut [OpenTab], history: &[Visit]) {
    for tab in tabs.iter_mut().filter(|tab| tab.title.is_empty()) {
        if let Some(visit) = history.iter().find(|visit| visit.url == tab.url) {
            tab.title.clone_from(&visit.title);
        }
    }
}

/// The pages a Chromium browser had open when it was last closed. While it is open it lets nobody
/// read the list of them (`None`), and the one from before that is no longer true. Closed, the one
/// from before counts when the last has no page: it was opened and closed again with nothing in it.
fn chromium_tabs(profile: &Path) -> Option<Vec<OpenTab>> {
    let lists = std::fs::read_dir(profile.join("Sessions")).into_iter().flatten().filter_map(Result::ok);
    let sessions = lists.filter(|entry| entry.file_name().to_string_lossy().starts_with("Session_"));
    // Each is called after when it was begun.
    let mut sessions: Vec<_> = sessions.map(|entry| entry.path()).collect();
    sessions.sort_unstable();
    let Some(last) = sessions.pop() else {
        return Some(Vec::new());
    };
    let last = std::fs::read(last).ok()?;
    let before = sessions.iter().rev().filter_map(|path| std::fs::read(path).ok());
    let mut read = std::iter::once(last).chain(before).filter_map(|file| chromium_open_tabs(&file));
    Some(read.find(|tabs| !tabs.is_empty()).unwrap_or_default())
}

/// The pages Firefox had open, or has: closed it leaves the first file, and open it keeps writing
/// the second.
fn firefox_tabs(profile: &Path) -> Vec<OpenTab> {
    let files = [profile.join("sessionstore.jsonlz4"), profile.join("sessionstore-backups").join("recovery.jsonlz4")];
    files.iter().find_map(|file| firefox_open_tabs(&std::fs::read(file).ok()?)).unwrap_or_default()
}

/// Chrome, Edge, Brave, Vivaldi and Opera: a `Bookmarks` JSON file and a `History` database.
fn read_chromium(profile: &Path) -> Option<(Imported, bool)> {
    let favorites = std::fs::read_to_string(profile.join("Bookmarks"))
        .map(|text| chromium_bookmarks(&text))
        .unwrap_or_default();
    let history = with_copy(&profile.join("History"), |db| {
        let mut query = db
            .prepare(
                "SELECT url, title, visit_count, last_visit_time, typed_count FROM urls \
                 WHERE hidden = 0 AND last_visit_time > 0 ORDER BY last_visit_time DESC LIMIT ?1",
            )
            .ok()?;
        let rows = query
            .query_map([MOST_VISITS as i64], |row| {
                let last = chromium_time(row.get(3)?);
                let typed = row.get::<_, i64>(4).unwrap_or(0).clamp(0, u32::MAX as i64) as u32;
                Ok(Visit {
                    url: row.get(0)?,
                    title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    count: row.get::<_, i64>(2)?.clamp(1, u32::MAX as i64) as u32,
                    last,
                    typed,
                    recent: vec![(last, typed > 0)],
                    days: vec![last],
                })
            })
            .ok()?;
        Some(rows.filter_map(Result::ok).collect::<Vec<_>>())
    });
    let locked = history.is_none() && profile.join("History").is_file();
    if favorites.is_empty() && history.is_none() {
        return None;
    }
    Some((
        Imported {
            favorites,
            history: history.unwrap_or_default(),
        },
        locked,
    ))
}

/// Firefox: bookmarks and history are both in `places.sqlite`.
fn read_firefox(profile: &Path, other: &str) -> Option<(Imported, bool)> {
    let places = profile.join("places.sqlite");
    let imported = with_copy(&places, |db| {
        let favorites = firefox_favorites(db, other)?;
        let mut visits = db
            .prepare(
                "SELECT url, title, visit_count, last_visit_date, typed FROM moz_places \
                 WHERE hidden = 0 AND last_visit_date IS NOT NULL \
                 ORDER BY last_visit_date DESC LIMIT ?1",
            )
            .ok()?;
        let history = visits
            .query_map([MOST_VISITS as i64], |row| {
                let last = row.get::<_, i64>(3)? / 1_000_000;
                let typed = row.get::<_, i64>(4).unwrap_or(0).clamp(0, 1) as u32;
                Ok(Visit {
                    url: row.get(0)?,
                    title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    count: row.get::<_, i64>(2)?.clamp(1, u32::MAX as i64) as u32,
                    last,
                    typed,
                    recent: vec![(last, typed > 0)],
                    days: vec![last],
                })
            })
            .ok()?
            .filter_map(Result::ok)
            .collect();
        Some(Imported { favorites, history })
    })?;
    Some((imported, false))
}

/// A row of Firefox's bookmarks.
struct Mark {
    id: i64,
    parent: i64,
    guid: String,
    title: String,
    /// None for a folder.
    url: Option<String>,
}

/// Firefox's bookmarks with their folders: its toolbar's first, then its menu's, the other ones
/// and the phone's together in a folder called `other`. Tags are kept as folders too: not taken.
fn firefox_favorites(db: &Connection, other: &str) -> Option<Vec<Bookmark>> {
    let mut query = db
        .prepare(
            "SELECT b.id, b.parent, b.guid, b.title, b.type, p.url FROM moz_bookmarks b \
             LEFT JOIN moz_places p ON b.fk = p.id WHERE b.type IN (1, 2) ORDER BY b.parent, b.position",
        )
        .ok()?;
    let marks: Vec<Mark> = query
        .query_map([], |row| {
            let folder = row.get::<_, i64>(4)? == 2;
            Ok(Mark {
                id: row.get(0)?,
                parent: row.get(1)?,
                guid: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                title: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                url: if folder { None } else { Some(row.get::<_, Option<String>>(5)?.unwrap_or_default()) },
            })
        })
        .ok()?
        .filter_map(Result::ok)
        .collect();
    // What the folder `parent` holds. A folder inside itself, in a broken file, ends here too.
    fn inside(marks: &[Mark], parent: i64, depth: usize) -> Vec<Bookmark> {
        marks
            .iter()
            .filter(|m| m.parent == parent && m.id != parent)
            .filter_map(|m| match &m.url {
                Some(url) => url.starts_with("http").then(|| Bookmark::page(&m.title, url)),
                None if depth < MOST_DEPTH => Some(Bookmark::folder(&m.title, inside(marks, m.id, depth + 1))),
                None => None,
            })
            .collect()
    }
    let root = |guid: &str| {
        marks
            .iter()
            .find(|m| m.guid == guid)
            .map(|m| inside(&marks, m.id, 0))
            .unwrap_or_default()
    };
    let mut favorites = root("toolbar_____");
    let rest: Vec<Bookmark> = ["menu________", "unfiled_____", "mobile______"].into_iter().flat_map(root).collect();
    if !rest.is_empty() {
        favorites.push(Bookmark::folder(other, rest));
    }
    Some(favorites)
}

/// Runs `read` on a copy of the database at `path` (and of its journal), so a browser that has
/// it open is never disturbed and never locks Sonari out.
pub(super) fn with_copy<T>(path: &Path, read: impl FnOnce(&Connection) -> Option<T>) -> Option<T> {
    static COPIES: AtomicU32 = AtomicU32::new(0);
    if !path.is_file() {
        return None;
    }
    let copy = COPIES.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("sonari-import-{}-{copy}", std::process::id()));
    std::fs::create_dir_all(&dir).ok()?;
    let copy = dir.join("db.sqlite");
    let result = (|| {
        std::fs::copy(path, &copy).ok()?;
        let wal = path.with_extension("sqlite-wal");
        let wal = if wal.is_file() {
            wal
        } else {
            PathBuf::from(format!("{}-wal", path.display()))
        };
        if wal.is_file() {
            let _ = std::fs::copy(&wal, dir.join("db.sqlite-wal"));
        }
        let db = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_WRITE).ok()?;
        read(&db)
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_chromium_profile_the_one_used_last() {
        let data = std::env::temp_dir().join(format!("sonari-chromium-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let profile = data.join("Profile 1");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(data.join("Local State"), r#"{"profile":{"last_used":"Profile 1"}}"#).unwrap();
        std::fs::write(
            profile.join("Bookmarks"),
            r#"{"roots":{"bookmark_bar":{"type":"folder","children":[{"type":"url","name":"Rust","url":"https://rust-lang.org/"}]}}}"#,
        )
        .unwrap();
        {
            let db = Connection::open(profile.join("History")).unwrap();
            db.execute_batch(
                "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, \
                   hidden INTEGER, last_visit_time INTEGER, typed_count INTEGER);
                 INSERT INTO urls VALUES (1, 'https://a.com/', 'A', 3, 0, 13300000000000000, 2);
                 INSERT INTO urls VALUES (2, 'https://hidden.com/', 'H', 1, 1, 13300000000000001, 0);",
            )
            .unwrap();
        }
        assert_eq!(last_profile(&data), profile);
        let (imported, locked) = read_chromium(&profile).expect("read");
        assert!(!locked);
        assert_eq!(imported.favorites[0].title, "Rust");
        assert_eq!(imported.history.len(), 1, "hidden pages stay out");
        assert_eq!(imported.history[0].url, "https://a.com/");
        std::fs::write(data.join("Local State"), r#"{"profile":{"last_used":"Profile 9"}}"#).unwrap();
        assert_eq!(last_profile(&data), data.join("Default"), "a folder that is not there");
        // Opera: its profile was the folder itself, and is one inside it since.
        assert_eq!(chromium_profile(&data), None);
        std::fs::write(data.join("History"), "").unwrap();
        assert_eq!(chromium_profile(&data), Some(data.clone()));
        std::fs::create_dir_all(data.join("Default")).unwrap();
        std::fs::write(data.join("Default").join("Bookmarks"), "{}").unwrap();
        assert_eq!(chromium_profile(&data), Some(data.join("Default")));
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn the_tabs_are_of_the_last_session_and_named_by_the_history() {
        let profile = std::env::temp_dir().join(format!("sonari-tabs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&profile);
        assert_eq!(chromium_tabs(&profile), Some(Vec::new()), "it keeps none");
        let sessions = profile.join("Sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        // A tab of window 1 on a page with no title: its size, its number, its place, its address.
        let session = |url: &str| {
            let mut page = vec![6u8];
            for n in [0, 5, 0, url.len() as i32] {
                page.extend(n.to_le_bytes());
            }
            page.extend(url.bytes());
            page.resize(17 + url.len().next_multiple_of(4) + 4, 0);
            let mut file = b"SNSS\x03\0\0\0".to_vec();
            file.extend((page.len() as u16).to_le_bytes());
            file.extend(page);
            file
        };
        std::fs::write(sessions.join("Session_13300000000000001"), session("https://before.com/")).unwrap();
        std::fs::write(sessions.join("Session_13300000000000002"), session("https://last.com/")).unwrap();
        std::fs::write(sessions.join("Tabs_13300000000000003"), "closed ones").unwrap();
        let mut tabs = chromium_tabs(&profile).expect("nobody has it open");
        assert_eq!(tabs, [OpenTab { url: "https://last.com/".into(), title: String::new() }]);
        name_tabs(&mut tabs, &[Visit { url: "https://last.com/".into(), title: "Last".into(), ..Visit::default() }]);
        assert_eq!(tabs[0].title, "Last");
        // Opened once more and closed with no page.
        let empty = sessions.join("Session_13300000000000004");
        std::fs::write(&empty, b"SNSS\x03\0\0\0").unwrap();
        assert_eq!(chromium_tabs(&profile).unwrap()[0].url, "https://last.com/");
        // Open, the browser lets nobody else read it.
        use std::os::windows::fs::OpenOptionsExt;
        let held = std::fs::OpenOptions::new().write(true).share_mode(0).open(&empty).unwrap();
        assert_eq!(chromium_tabs(&profile), None);
        drop(held);
        let _ = std::fs::remove_dir_all(&profile);
    }

    /// How many tabs each browser of this PC has to bring, and nothing of what they are:
    /// `cargo test -p platform-windows --lib tabs_on_this_pc -- --ignored --nocapture`
    #[test]
    #[ignore = "reads this PC's browsers"]
    fn tabs_on_this_pc() {
        for found in find_all() {
            let tabs = match found.browser {
                Browser::Firefox => Some(firefox_tabs(&found.profile)),
                _ => chromium_tabs(&found.profile),
            };
            println!("{:?}: {:?}", found.browser, tabs.map(|tabs| tabs.len()));
        }
    }

    #[test]
    fn reads_a_firefox_places_copy() {
        let dir = std::env::temp_dir().join(format!("sonari-import-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        {
            let db = Connection::open(dir.join("places.sqlite")).unwrap();
            db.execute_batch(
                "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INTEGER, \
                   hidden INTEGER, last_visit_date INTEGER, typed INTEGER);
                 CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INTEGER, fk INTEGER, parent INTEGER, \
                   position INTEGER, title TEXT, guid TEXT);
                 INSERT INTO moz_places VALUES (3, 'https://news.com/', 'News', 1, 1, NULL, 0);
                 INSERT INTO moz_bookmarks VALUES (1, 2, NULL, 0, 0, '', 'root________');
                 INSERT INTO moz_bookmarks VALUES (2, 2, NULL, 1, 0, 'menu', 'menu________');
                 INSERT INTO moz_bookmarks VALUES (3, 2, NULL, 1, 1, 'toolbar', 'toolbar_____');
                 INSERT INTO moz_bookmarks VALUES (4, 2, NULL, 1, 2, 'tags', 'tags________');
                 INSERT INTO moz_bookmarks VALUES (5, 2, NULL, 1, 3, 'unfiled', 'unfiled_____');
                 INSERT INTO moz_bookmarks VALUES (10, 2, NULL, 3, 0, 'Dev', 'aaaaaaaaaaaa');
                 INSERT INTO moz_bookmarks VALUES (11, 1, 1, 10, 0, 'Rust Lang', 'aaaaaaaaaaab');
                 INSERT INTO moz_bookmarks VALUES (12, 1, 2, 3, 1, 'Recent', 'aaaaaaaaaaac');
                 INSERT INTO moz_bookmarks VALUES (13, 1, 3, 5, 0, 'News', 'aaaaaaaaaaad');
                 INSERT INTO moz_bookmarks VALUES (14, 2, NULL, 4, 0, 'a tag', 'aaaaaaaaaaae');
                 INSERT INTO moz_bookmarks VALUES (15, 1, 1, 14, 0, NULL, 'aaaaaaaaaaaf');
                 INSERT INTO moz_places VALUES (1, 'https://rust-lang.org/', 'Rust', 4, 0, 1700000000000000, 1);
                 INSERT INTO moz_places VALUES (2, 'place:sort=8', NULL, 0, 0, NULL, 0);",
            )
            .unwrap();
        }
        let (imported, locked) = read_firefox(&dir, "Others").expect("read");
        assert!(!locked);
        let [dev, others] = imported.favorites.as_slice() else {
            panic!("the toolbar's folder and the others': {:?}", imported.favorites);
        };
        assert_eq!((dev.title.as_str(), dev.items()[0].title.as_str()), ("Dev", "Rust Lang"));
        assert_eq!((others.title.as_str(), others.items()[0].title.as_str()), ("Others", "News"));
        assert_eq!(others.items().len(), 1, "no tag, no list Firefox makes itself");
        assert_eq!(imported.history.len(), 1);
        assert_eq!(imported.history[0].last, 1_700_000_000);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Finding the other browsers on this PC and reading their bookmarks and history, off the
//! window's thread.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use rusqlite::{Connection, OpenFlags};
use shell_core::sonari::import::{
    Imported, chromium_bookmarks, chromium_last_profile, chromium_time, html_bookmarks,
};
use shell_core::sonari::library::{Bookmark, MOST_DEPTH, Visit};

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
    Firefox,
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
    },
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
    ];
    for (browser, dir) in chromium {
        let Some(dir) = dir else { continue };
        // Opera keeps its one profile in the folder itself.
        let profile = if browser == Browser::Opera { dir } else { last_profile(&dir) };
        if profile.join("Bookmarks").is_file() || profile.join("History").is_file() {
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

    /// Reads `found`'s bookmarks and history.
    /// `other` names the folder for what was outside its bookmarks bar.
    pub(super) fn start_browser(&mut self, found: Found, other: &'static str) {
        self.run(move || read_browser(&found, other));
    }

    /// Reads a bookmarks HTML file.
    pub(super) fn start_file(&mut self, path: PathBuf) {
        self.run(move || match std::fs::read(&path) {
            Ok(bytes) => Outcome::Read {
                from: None,
                imported: Imported {
                    favorites: html_bookmarks(&String::from_utf8_lossy(&bytes)),
                    history: Vec::new(),
                },
                history_locked: false,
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

fn read_browser(found: &Found, other: &str) -> Outcome {
    let from = Some(found.browser);
    let read = if found.browser == Browser::Firefox {
        read_firefox(&found.profile, other)
    } else {
        read_chromium(&found.profile)
    };
    match read {
        Some((imported, history_locked)) => Outcome::Read {
            from,
            imported,
            history_locked,
        },
        None => Outcome::Failed(from),
    }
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
fn with_copy<T>(path: &Path, read: impl FnOnce(&Connection) -> Option<T>) -> Option<T> {
    if !path.is_file() {
        return None;
    }
    let dir = std::env::temp_dir().join(format!("sonari-import-{}", std::process::id()));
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
        let _ = std::fs::remove_dir_all(&data);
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

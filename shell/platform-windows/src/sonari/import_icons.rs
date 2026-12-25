//! The icons of the sites another browser's bookmarks, history and open tabs are from, brought over
//! with them: without this a site visited there for years has only a letter here until it is opened
//! again. Each browser keeps them in a database of its own, read from a copy.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;
use shell_core::sonari::import::Imported;
use shell_core::sonari::library::{Bookmark, is_remembered};
use shell_core::sonari::open_tabs::OpenTab;
use shell_core::sonari::settings::site_key;

use super::favicons::Store;
use super::image::decode_away;
use super::import::{Browser, Found, with_copy};
use super::web::ICON_MOST;

/// How many of a site's pictures are tried before it goes without one.
const TRIES: usize = 3;
/// A side big enough for every list; the smallest icon from here up is the one chosen.
const ENOUGH: i64 = 32;

/// Where a browser keeps the icons: each page's address, a picture's number and its width; and the
/// bytes of the picture of a number.
struct Kept {
    pictures: &'static str,
    bytes: &'static str,
}

const CHROMIUM: Kept = Kept {
    pictures: "SELECT m.page_url, b.id, b.width FROM icon_mapping m \
               JOIN favicon_bitmaps b ON b.icon_id = m.icon_id WHERE b.image_data IS NOT NULL",
    bytes: "SELECT image_data FROM favicon_bitmaps WHERE id = ?1",
};

/// A width of 65535 is a drawing (SVG), which is not read here; the icon at a site's root is there
/// with no page of its own.
const FIREFOX: Kept = Kept {
    pictures: "SELECT p.page_url, i.id, i.width FROM moz_pages_w_icons p \
               JOIN moz_icons_to_pages t ON t.page_id = p.id JOIN moz_icons i ON i.id = t.icon_id \
               WHERE i.width < 65535 AND i.data IS NOT NULL \
               UNION ALL SELECT icon_url, id, width FROM moz_icons \
               WHERE root = 1 AND width < 65535 AND data IS NOT NULL",
    bytes: "SELECT data FROM moz_icons WHERE id = ?1",
};

/// Keeps in `dir` the icons `found` has of the sites it brought, but for those that have one here.
pub(super) fn bring(found: &Found, imported: &Imported, tabs: &[OpenTab], dir: &Path) {
    let mut store = Store::new(Some(dir.to_path_buf()));
    let mut wanted = HashSet::new();
    sites_in(&imported.favorites, &mut wanted);
    let visited = imported.history.iter().map(|visit| &visit.url).filter(|url| is_remembered(url));
    wanted.extend(visited.chain(tabs.iter().map(|tab| &tab.url)).filter_map(|url| site_key(url)));
    wanted.retain(|site| !store.has(site));
    if wanted.is_empty() {
        return;
    }
    let (path, kept) = match found.browser {
        Browser::Firefox => (found.profile.join("favicons.sqlite"), &FIREFOX),
        _ => (found.profile.join("Favicons"), &CHROMIUM),
    };
    let _ = with_copy(&path, |db| {
        let mut bytes = db.prepare(kept.bytes).ok()?;
        for (site, pictures) in best(db, kept, &wanted)? {
            let icon = pictures.iter().take(TRIES).find_map(|id| {
                let file: Vec<u8> = bytes.query_row([id], |row| row.get(0)).ok()?;
                decode_away(&file, ICON_MOST)
            });
            if let Some(icon) = icon {
                store.save(&site, &icon);
            }
        }
        Some(())
    });
}

fn sites_in(favorites: &[Bookmark], sites: &mut HashSet<String>) {
    for favorite in favorites {
        sites.extend(site_key(&favorite.url));
        sites_in(favorite.items(), sites);
    }
}

/// The pictures of each of `wanted`, the best first: those of the page nearest to the site's front
/// one, for a page deep in it may have an icon of its own.
fn best(db: &Connection, kept: &Kept, wanted: &HashSet<String>) -> Option<Vec<(String, Vec<i64>)>> {
    let mut query = db.prepare(kept.pictures).ok()?;
    let rows = query
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?)))
        .ok()?;
    let mut sites: HashMap<String, Vec<(usize, i64, i64)>> = HashMap::new();
    for (url, id, width) in rows.filter_map(Result::ok) {
        if let Some(site) = site_key(&url).filter(|site| wanted.contains(site)) {
            let size = if width >= ENOUGH { width } else { i64::from(u16::MAX) - width };
            sites.entry(site).or_default().push((url.len(), size, id));
        }
    }
    let ranked = sites.into_iter().map(|(site, mut pictures)| {
        pictures.sort_unstable();
        let mut seen = HashSet::new();
        (site, pictures.into_iter().map(|(.., id)| id).filter(|id| seen.insert(*id)).collect())
    });
    Some(ranked.collect())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use shell_core::IconBitmap;
    use shell_core::sonari::library::Visit;

    use super::*;

    /// Two by two pixels of (200, 10, 20), and of (10, 200, 20).
    const RED: &str = "89504e470d0a1a0a0000000d4948445200000002000000020802000000fdd49a73000000104944415478da6338c12502440c100a001c0603993a8488960000000049454e44ae426082";
    const GREEN: &str = "89504e470d0a1a0a0000000d4948445200000002000000020802000000fdd49a73000000104944415478da63e03a2102440c100a00190e0399756cd18f0000000049454e44ae426082";

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sonari-icons-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn visits(urls: &[&str]) -> Imported {
        let history = urls.iter().map(|url| Visit { url: url.to_string(), ..Visit::default() }).collect();
        Imported { favorites: Vec::new(), history }
    }

    fn colour(dir: &Path, site: &str) -> Option<u32> {
        Store::new(Some(dir.to_path_buf())).load(site).map(|icon| icon.bgra_premul[0])
    }

    #[test]
    fn a_chromium_browser_brings_the_icons_of_its_sites() {
        let dir = folder("chromium");
        {
            let db = Connection::open(dir.join("Favicons")).unwrap();
            db.execute_batch(&format!(
                "CREATE TABLE icon_mapping (id INTEGER PRIMARY KEY, page_url LONGVARCHAR NOT NULL, icon_id INTEGER);
                 CREATE TABLE favicon_bitmaps (id INTEGER PRIMARY KEY, icon_id INTEGER NOT NULL, image_data BLOB, \
                   width INTEGER DEFAULT 0, height INTEGER DEFAULT 0);
                 INSERT INTO icon_mapping VALUES (1, 'https://www.a.com/a/page/deep/inside', 1);
                 INSERT INTO icon_mapping VALUES (2, 'https://www.a.com/', 2);
                 INSERT INTO icon_mapping VALUES (3, 'https://never-asked.com/', 2);
                 INSERT INTO icon_mapping VALUES (4, 'https://broken.com/', 3);
                 INSERT INTO icon_mapping VALUES (5, 'https://mine.com/', 2);
                 INSERT INTO favicon_bitmaps VALUES (1, 1, x'{GREEN}', 32, 32);
                 INSERT INTO favicon_bitmaps VALUES (2, 2, x'{GREEN}', 16, 16);
                 INSERT INTO favicon_bitmaps VALUES (3, 2, x'{RED}', 32, 32);
                 INSERT INTO favicon_bitmaps VALUES (4, 3, x'00112233', 32, 32);
                 INSERT INTO favicon_bitmaps VALUES (5, 3, x'{RED}', 16, 16);"
            ))
            .unwrap();
        }
        let kept = dir.join("kept");
        let mine = IconBitmap::new(1, 1, vec![0xFF_010203]);
        Store::new(Some(kept.clone())).save("mine.com", &mine);
        let found = Found { browser: Browser::Chrome, profile: dir.clone() };
        let imported = visits(&["https://a.com/x", "https://broken.com/y", "https://mine.com/", "https://none.com/"]);
        bring(&found, &imported, &[], &kept);
        assert_eq!(colour(&kept, "a.com"), Some(0xFF_C80A14), "the front page's, and the bigger one");
        assert_eq!(colour(&kept, "broken.com"), Some(0xFF_C80A14), "the next, when one cannot be read");
        assert_eq!(colour(&kept, "mine.com"), Some(0xFF_010203), "one kept here stays");
        assert_eq!(colour(&kept, "none.com"), None);
        assert_eq!(colour(&kept, "never-asked.com"), None, "only of what came over");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn firefox_brings_the_icons_of_its_sites() {
        let dir = folder("firefox");
        {
            let db = Connection::open(dir.join("favicons.sqlite")).unwrap();
            db.execute_batch(&format!(
                "CREATE TABLE moz_icons (id INTEGER PRIMARY KEY, icon_url TEXT NOT NULL, width INTEGER NOT NULL DEFAULT 0, \
                   root INTEGER NOT NULL DEFAULT 0, data BLOB);
                 CREATE TABLE moz_pages_w_icons (id INTEGER PRIMARY KEY, page_url TEXT NOT NULL);
                 CREATE TABLE moz_icons_to_pages (page_id INTEGER NOT NULL, icon_id INTEGER NOT NULL, \
                   PRIMARY KEY (page_id, icon_id));
                 INSERT INTO moz_icons VALUES (1, 'https://cdn.net/i.svg', 65535, 0, x'3C737667');
                 INSERT INTO moz_icons VALUES (2, 'https://drawn.com/favicon.ico', 32, 1, x'{RED}');
                 INSERT INTO moz_icons VALUES (3, 'https://cdn.net/i.png', 48, 0, x'{GREEN}');
                 INSERT INTO moz_pages_w_icons VALUES (1, 'https://drawn.com/');
                 INSERT INTO moz_pages_w_icons VALUES (2, 'https://b.org/watch');
                 INSERT INTO moz_icons_to_pages VALUES (1, 1);
                 INSERT INTO moz_icons_to_pages VALUES (2, 3);"
            ))
            .unwrap();
        }
        let kept = dir.join("kept");
        let found = Found { browser: Browser::Firefox, profile: dir.clone() };
        let imported = Imported {
            favorites: vec![Bookmark {
                items: Some(vec![Bookmark::page("B", "https://b.org/")]),
                ..Bookmark::default()
            }],
            history: Vec::new(),
        };
        let tabs = [OpenTab { url: "https://drawn.com/open".into(), ..OpenTab::default() }];
        bring(&found, &imported, &tabs, &kept);
        assert_eq!(colour(&kept, "b.org"), Some(0xFF_0AC814), "of a favorite inside a folder");
        assert_eq!(colour(&kept, "drawn.com"), Some(0xFF_C80A14), "the root's, for its page has a drawing");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

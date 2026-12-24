//! A picture of space for each day, behind the Start Page when the user picks it: one of the
//! Hubble's nebulae and galaxies from NASA's Image and Video Library, the same one all day.
//!
//! It is fetched on a thread, at most every six hours, from the library's open API (no key; the
//! Astronomy Picture of the Day's own API is often down). It is kept beside Sonari's data with
//! its title and credit, so a new window shows it at once and offline it stays.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use serde_json::{Value, json};

use crate::app_window::AppWakeHandle;

/// How long a picture stays before the next one is looked for, in seconds.
const FRESH_FOR: i64 = 6 * 60 * 60;
/// The largest picture taken, in bytes.
const MOST_PICTURE: usize = 40 << 20;
const API_HOST: &str = "images-api.nasa.gov";
/// The Hubble's pictures of nebulae: astronomy, not the telescope or its people.
const SEARCH_PATH: &str = "/search?q=hubble%20nebula&media_type=image&page_size=100";

/// A picture of the day, kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Picture {
    pub path: PathBuf,
    pub title: String,
    /// Who made it, when NASA names someone; empty for NASA's own.
    pub credit: String,
    /// When it was fetched, in seconds since 1970.
    pub fetched: i64,
}

impl Picture {
    pub(super) fn is_fresh(&self, now: i64) -> bool {
        now - self.fetched < FRESH_FOR
    }
}

pub(super) struct Space {
    dir: PathBuf,
    tx: Sender<Option<Picture>>,
    rx: Receiver<Option<Picture>>,
    wake: AppWakeHandle,
    pub busy: bool,
}

impl Space {
    pub(super) fn new(dir: PathBuf, wake: AppWakeHandle) -> Self {
        let (tx, rx) = channel();
        Self { dir, tx, rx, wake, busy: false }
    }

    /// The window is another one now.
    pub(super) fn wakes(&mut self, wake: AppWakeHandle) {
        self.wake = wake;
    }

    /// The picture kept from last time, if any.
    pub(super) fn kept(&self) -> Option<Picture> {
        let raw = std::fs::read_to_string(self.dir.join("space.json")).ok()?;
        let picture = read_kept(&raw, &self.dir)?;
        picture.path.is_file().then_some(picture)
    }

    /// Looks for today's picture on a thread.
    pub(super) fn fetch(&mut self, now: i64) {
        if self.busy {
            return;
        }
        self.busy = true;
        let (tx, wake, dir) = (self.tx.clone(), self.wake, self.dir.clone());
        let _ = std::thread::Builder::new().name("sonari-space".into()).spawn(move || {
            let _ = tx.send(fetch(&dir, now));
            wake.wake();
        });
    }

    /// What the thread brought: a new picture, or `Some(None)` when there was none to get.
    pub(super) fn take(&mut self) -> Option<Option<Picture>> {
        let got = self.rx.try_recv().ok()?;
        self.busy = false;
        Some(got)
    }
}

fn read_kept(raw: &str, dir: &Path) -> Option<Picture> {
    let v: Value = serde_json::from_str(raw).ok()?;
    Some(Picture {
        path: dir.join(v.get("file")?.as_str()?),
        title: v.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
        credit: v.get("credit").and_then(Value::as_str).unwrap_or_default().to_string(),
        fetched: v.get("fetched").and_then(Value::as_i64).unwrap_or(0),
    })
}

/// The day's pick among the library's answer: its id, title and who made it.
fn pick_of_day(answer: &Value, day: i64) -> Option<(String, String, String)> {
    let items = answer.pointer("/collection/items")?.as_array()?;
    let usable: Vec<&Value> = items
        .iter()
        .filter(|item| item.pointer("/data/0/nasa_id").and_then(Value::as_str).is_some())
        .collect();
    if usable.is_empty() {
        return None;
    }
    let item = usable[day.rem_euclid(usable.len() as i64) as usize];
    let data = item.pointer("/data/0")?;
    let text = |key: &str| data.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string();
    let who = [text("photographer"), text("secondary_creator"), text("center")]
        .into_iter()
        .find(|w| !w.is_empty())
        .unwrap_or_default();
    Some((text("nasa_id"), text("title"), who))
}

/// The picture to take among an item's files: a large one, else the original picture, else
/// a medium one. Only pictures over HTTPS.
fn picture_address(files: &Value) -> Option<String> {
    let hrefs: Vec<&str> = files
        .pointer("/collection/items")?
        .as_array()?
        .iter()
        .filter_map(|f| f.get("href").and_then(Value::as_str))
        .collect();
    // The library names its files over plain HTTP; they are asked for over HTTPS.
    let web = |h: &str| h.starts_with("https://") || h.starts_with("http://");
    ["~large.jpg", "~orig.jpg", "~medium.jpg"]
        .iter()
        .find_map(|end| hrefs.iter().copied().find(|h| web(h) && h.ends_with(end)))
        .map(|h| h.replacen("http://", "https://", 1))
}

/// `https://host/path` as its host and its path.
fn split_address(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let at = rest.find('/').unwrap_or(rest.len());
    let (host, path) = rest.split_at(at);
    (!host.is_empty()).then_some((host, if path.is_empty() { "/" } else { path }))
}

fn fetch(dir: &Path, now: i64) -> Option<Picture> {
    let raw = crate::web::download(API_HOST, SEARCH_PATH, 4 << 20)?;
    let answer: Value = serde_json::from_slice(&raw).ok()?;
    let (id, title, credit) = pick_of_day(&answer, now.div_euclid(24 * 60 * 60))?;
    let files_path = format!("/asset/{id}");
    let files: Value = serde_json::from_slice(&crate::web::download(API_HOST, &files_path, 1 << 20)?).ok()?;
    let address = picture_address(&files)?;
    let (host, path) = split_address(&address)?;
    let path = path.replace(' ', "%20");
    let bytes = crate::web::download(host, &path, MOST_PICTURE)?;
    std::fs::create_dir_all(dir).ok()?;
    let file = "space.picture";
    std::fs::write(dir.join(file), &bytes).ok()?;
    let kept = json!({ "file": file, "title": title, "credit": credit, "fetched": now });
    std::fs::write(dir.join("space.json"), kept.to_string()).ok()?;
    Some(Picture { path: dir.join(file), title, credit, fetched: now })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_picture_a_day_its_large_file_and_its_maker() {
        let answer = json!({ "collection": { "items": [
            { "data": [{ "nasa_id": "PIA04215", "title": "Horsehead Nebula", "center": "JPL" }] },
            { "data": [{ "nasa_id": "GSFC_1", "title": " Carina ", "center": "GSFC", "photographer": "NASA/ESA" }] },
            { "data": [{ "title": "no id" }] },
        ]}});
        assert_eq!(pick_of_day(&answer, 0), Some(("PIA04215".into(), "Horsehead Nebula".into(), "JPL".into())));
        assert_eq!(pick_of_day(&answer, 1), Some(("GSFC_1".into(), "Carina".into(), "NASA/ESA".into())), "the maker before the centre");
        assert_eq!(pick_of_day(&answer, 2), pick_of_day(&answer, 0), "the same one again after the last");
        assert_eq!(pick_of_day(&json!({ "collection": { "items": [] } }), 5), None);
        let files = json!({ "collection": { "items": [
            { "href": "http://images-assets.nasa.gov/image/PIA04215/PIA04215~orig.tif" },
            { "href": "http://images-assets.nasa.gov/image/PIA04215/PIA04215~medium.jpg" },
            { "href": "http://images-assets.nasa.gov/image/PIA04215/PIA04215~large.jpg" },
        ]}});
        assert_eq!(picture_address(&files).as_deref(), Some("https://images-assets.nasa.gov/image/PIA04215/PIA04215~large.jpg"));
        assert_eq!(split_address("https://images-assets.nasa.gov/image/a.jpg"), Some(("images-assets.nasa.gov", "/image/a.jpg")));
        assert_eq!(split_address("https://apod.nasa.gov"), Some(("apod.nasa.gov", "/")));
    }

    #[test]
    fn a_kept_picture_reads_back_and_goes_stale() {
        let dir = Path::new("C:/kept");
        let p = read_kept(r#"{"file":"space.picture","title":"M31","credit":"","fetched":100}"#, dir).unwrap();
        assert_eq!(p.title, "M31");
        assert_eq!(p.path, dir.join("space.picture"));
        assert!(p.is_fresh(100 + 60));
        assert!(!p.is_fresh(100 + FRESH_FOR));
    }
}

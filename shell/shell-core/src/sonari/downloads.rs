//! Sonari's downloads, as Safari lists them: each file with how much has come, how fast and how
//! long it still takes, kept in the list until the setting says otherwise.

use serde::{Deserialize, Serialize};

use super::settings::DownloadsKept;
use crate::i18n::Language;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DownloadState {
    #[default]
    InProgress,
    Paused,
    /// Stopped by the network or the server; it may be resumed.
    Interrupted,
    Canceled,
    Completed,
}

/// Why a file did not come to its end.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Stopped {
    #[default]
    Unknown,
    /// The network, or the server's end of it.
    Connection,
    /// The disk is full.
    Space,
    /// Its folder does not let it be written.
    Permission,
    /// The site did not give the file.
    Refused,
    /// Windows or a policy took it for dangerous.
    Blocked,
    /// Sonari closed while it came.
    Closed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Download {
    pub id: u64,
    /// The file's name.
    pub name: String,
    /// Where it is (or goes) on disk.
    pub path: String,
    pub url: String,
    pub received: u64,
    /// Its size, when the server said.
    pub total: Option<u64>,
    pub state: DownloadState,
    /// When it started and ended, in seconds since 1970.
    pub started: i64,
    pub finished: Option<i64>,
    /// Why it stopped, when it is [`DownloadState::Interrupted`].
    #[serde(deserialize_with = "stopped_or_unknown")]
    pub why: Stopped,
    /// Sonari brings it in parts: what came of it stays on the disk, to go on with another day.
    pub kept: bool,
    /// It is being brought: how it goes is told by who does, and it can go on from where it is.
    #[serde(skip)]
    pub live: bool,
    /// Opened once it is in.
    #[serde(skip)]
    pub open_done: bool,
    /// It came, and is no longer where it was put.
    #[serde(skip)]
    pub missing: bool,
    /// Bytes a second, smoothed; not kept between runs.
    #[serde(skip)]
    pub speed: f64,
    #[serde(skip)]
    last_sample: Option<(f64, u64)>,
}

/// A reason a newer Sonari wrote is unknown here, and the rest of the list is read all the same.
fn stopped_or_unknown<'de, D: serde::Deserializer<'de>>(from: D) -> Result<Stopped, D::Error> {
    let value = serde_json::Value::deserialize(from)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

impl Download {
    pub fn is_active(&self) -> bool {
        matches!(self.state, DownloadState::InProgress | DownloadState::Paused)
    }

    /// Whether it stopped and can go on from where it is.
    pub fn can_go_on(&self) -> bool {
        (self.live || self.kept) && matches!(self.state, DownloadState::Paused | DownloadState::Interrupted)
    }

    /// Whether its address gives the file again: one a page made (`blob:`, `data:`) is gone.
    pub fn can_retry(&self) -> bool {
        let lower = self.url.trim_start().to_ascii_lowercase();
        ["http://", "https://", "ftp://", "file:"].iter().any(|scheme| lower.starts_with(scheme))
    }

    /// The same file in the lists of two windows.
    pub fn same_as(&self, other: &Self) -> bool {
        self.url == other.url && self.started == other.started && self.path == other.path
    }

    /// Its speed is measured anew: it stood still.
    fn rests(&mut self) {
        (self.speed, self.last_sample) = (0.0, None);
    }

    /// How far it is, from 0 to 1, when its size is known.
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total.filter(|&t| t > 0)?;
        Some((self.received as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }

    /// Seconds still to go at the speed it goes now.
    pub fn remaining_secs(&self) -> Option<u64> {
        let total = self.total?;
        if self.speed < 1.0 || self.state != DownloadState::InProgress {
            return None;
        }
        Some(((total.saturating_sub(self.received)) as f64 / self.speed).ceil() as u64)
    }

    /// Notes that `received` bytes had come at `now` (seconds, fractional).
    pub fn sample(&mut self, received: u64, now: f64) {
        if let Some((then, before)) = self.last_sample {
            let dt = now - then;
            if dt >= 0.25 {
                let rate = received.saturating_sub(before) as f64 / dt;
                // The newest half a second weighs most, as in a browser's own estimate.
                self.speed = if self.speed <= 0.0 {
                    rate
                } else {
                    self.speed * 0.6 + rate * 0.4
                };
                self.last_sample = Some((now, received));
            }
        } else {
            self.last_sample = Some((now, received));
        }
        self.received = received;
    }
}

/// The name a file goes by: the last part of its path.
pub fn file_name(path: &str) -> String {
    path.rsplit(['\\', '/'])
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(path)
        .to_string()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Downloads {
    /// Most recent first.
    pub items: Vec<Download>,
    next_id: u64,
}

impl Downloads {
    /// Takes in what was written on disk that this window does not have, under ids of its own. What
    /// was coming then is only how it was: how it goes is heard from the window it comes to, and
    /// what this one hears from the engine is newer than anything written.
    pub fn absorb(&mut self, other: Downloads) {
        for item in other.items.into_iter().filter(|d| !d.is_active()) {
            let known = self.items.iter().find(|d| d.same_as(&item));
            if known.is_none_or(|d| !d.live && (d.is_active() || item.finished > d.finished)) {
                self.adopt(item);
            }
        }
    }

    /// Takes in `item` as it is now in another window. Returns its id here, the one it has when it
    /// is known.
    pub fn adopt(&mut self, mut item: Download) -> u64 {
        if let Some(known) = self.items.iter_mut().find(|d| d.same_as(&item)) {
            item.id = known.id;
            *known = item;
            return known.id;
        }
        self.next_id = self.next_id.max(self.items.iter().map(|d| d.id).max().unwrap_or(0)) + 1;
        item.id = self.next_id;
        self.items.push(item);
        self.items.sort_by_key(|d| std::cmp::Reverse(d.started));
        self.next_id
    }

    /// Leaves out what is still coming: in a window just opened it is another one's.
    pub fn leave_out_active(&mut self) {
        self.items.retain(|d| !d.is_active());
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn start(&mut self, url: &str, path: &str, total: Option<u64>, now: i64) -> u64 {
        self.next_id = self.next_id.max(self.items.iter().map(|d| d.id).max().unwrap_or(0)) + 1;
        let id = self.next_id;
        self.items.insert(
            0,
            Download {
                id,
                name: file_name(path),
                path: path.to_string(),
                url: url.to_string(),
                total: total.filter(|&t| t > 0),
                started: now,
                live: true,
                ..Download::default()
            },
        );
        id
    }

    /// Asks for file `id` again, from its start or from what is kept of it.
    pub fn ask_again(&mut self, id: u64) {
        if let Some(item) = self.get_mut(id) {
            item.rests();
            item.state = DownloadState::InProgress;
            (item.finished, item.why, item.live, item.missing) = (None, Stopped::Unknown, true, false);
            if !item.kept {
                item.received = 0;
            }
        }
    }

    /// The file asked for again comes: from `url` to `path`, the newest of the list.
    pub fn comes_again(&mut self, id: u64, url: &str, path: &str, total: Option<u64>, now: i64) {
        self.ask_again(id);
        let Some(at) = self.items.iter().position(|d| d.id == id) else {
            return;
        };
        let mut item = self.items.remove(at);
        (item.url, item.path, item.name) = (url.to_string(), path.to_string(), file_name(path));
        (item.total, item.started) = (total.filter(|&t| t > 0), now);
        self.items.insert(0, item);
    }

    /// Whether what comes of file `id` is `kept`, to go on with another day. When it is not, what was
    /// there is gone: it comes from its start.
    pub fn keep(&mut self, id: u64, kept: bool) {
        if let Some(item) = self.get_mut(id) {
            if item.kept && !kept {
                item.received = 0;
                item.rests();
            }
            item.kept = kept;
        }
    }

    /// File `id` is at `path` now: its name was taken when it was in.
    pub fn moved(&mut self, id: u64, path: &str) {
        if let Some(item) = self.get_mut(id) {
            (item.path, item.name) = (path.to_string(), file_name(path));
        }
    }

    pub fn pause(&mut self, id: u64) {
        if let Some(item) = self.get_mut(id).filter(|d| d.is_active()) {
            item.state = DownloadState::Paused;
            item.rests();
        }
    }

    /// It goes on from where it was.
    pub fn resume(&mut self, id: u64) {
        if let Some(item) = self.get_mut(id) {
            item.rests();
            (item.state, item.finished, item.why) = (DownloadState::InProgress, None, Stopped::Unknown);
        }
    }

    /// It stopped by itself, `why`. The engine may be able to go on with it (`live`).
    pub fn interrupt(&mut self, id: u64, why: Stopped, live: bool, now: i64) {
        if let Some(item) = self.get_mut(id) {
            item.rests();
            (item.state, item.finished, item.why, item.live) = (DownloadState::Interrupted, Some(now), why, live);
            // Taken for dangerous, nothing of it was left.
            item.kept &= why != Stopped::Blocked;
        }
    }

    /// Notes which of the files that came are gone from where they were put.
    pub fn look_for_files(&mut self, there: impl Fn(&str) -> bool) {
        for item in self.items.iter_mut().filter(|d| d.state == DownloadState::Completed) {
            item.missing = !there(&item.path);
        }
    }

    pub fn get(&self, id: u64) -> Option<&Download> {
        self.items.iter().find(|d| d.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Download> {
        self.items.iter_mut().find(|d| d.id == id)
    }

    /// Whether any file is still coming.
    pub fn any_active(&self) -> bool {
        self.items.iter().any(Download::is_active)
    }

    /// How far all the files coming together are, when it can be told.
    pub fn overall(&self) -> Option<f32> {
        let active: Vec<&Download> = self.items.iter().filter(|d| d.is_active()).collect();
        let total: u64 = active.iter().map(|d| d.total.unwrap_or(0)).sum();
        if active.is_empty() || total == 0 {
            return None;
        }
        let got: u64 = active.iter().map(|d| d.received).sum();
        Some((got as f64 / total as f64).clamp(0.0, 1.0) as f32)
    }

    pub fn finish(&mut self, id: u64, state: DownloadState, now: i64, kept: DownloadsKept) {
        if let Some(item) = self.get_mut(id) {
            item.rests();
            (item.state, item.finished, item.live, item.kept) = (state, Some(now), false, false);
            if state == DownloadState::Completed
                && let Some(total) = item.total
            {
                item.received = total;
            }
            if state == DownloadState::Completed && kept == DownloadsKept::UponSuccess {
                self.items.retain(|d| d.id != id);
            }
        }
    }

    /// Takes off the list what `kept` no longer keeps: finished files older than a day, or all
    /// finished ones when Sonari quits. One that can go on has something on the disk: it stays.
    pub fn prune(&mut self, kept: DownloadsKept, now: i64, quitting: bool) {
        self.items.retain(|d| {
            if d.is_active() || d.kept {
                return true;
            }
            match kept {
                DownloadsKept::AfterOneDay => d.finished.is_none_or(|f| now - f < 24 * 60 * 60),
                DownloadsKept::WhenQuitting => !quitting,
                DownloadsKept::UponSuccess => d.state != DownloadState::Completed,
                DownloadsKept::Manually => true,
            }
        });
    }

    /// What is kept of files that were not whole when Sonari last closed: `left` says how much there
    /// is of each on the disk, if anything is.
    pub fn settle_kept(&mut self, left: impl Fn(&str) -> Option<u64>) {
        for item in self.items.iter_mut().filter(|d| d.kept) {
            match left(&item.path) {
                Some(received) => item.received = received,
                None => item.kept = false,
            }
        }
    }

    /// What was coming when Sonari last closed: a file whole on disk (`size_of` says how big
    /// each is) finished after all, as the engine may have let it finish without saying so; any
    /// other did not, and may be tried again.
    pub fn settle_unfinished(&mut self, size_of: impl Fn(&str) -> Option<u64>, now: i64) {
        for item in self.items.iter_mut().filter(|d| d.is_active()) {
            let size = size_of(&item.path);
            let whole = match (size, item.total) {
                (Some(size), Some(total)) => size == total,
                (Some(size), None) => size > 0,
                _ => false,
            };
            if whole {
                (item.state, item.kept) = (DownloadState::Completed, false);
                item.received = size.unwrap_or(item.received);
                item.finished = Some(now);
            } else {
                (item.state, item.why) = (DownloadState::Interrupted, Stopped::Closed);
            }
        }
    }

    /// Clear: every file that is not coming any more leaves the list.
    pub fn clear(&mut self) {
        self.items.retain(Download::is_active);
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|d| d.id != id);
    }
}

/// A size as people read it: `124 MB`, `20,6 MB` (with the language's own decimal mark).
pub fn format_size(bytes: u64, decimal: char) -> String {
    let units = size_units(crate::i18n::active_language());
    if bytes < 1000 {
        return format!("{bytes} {}", units[0]);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < units.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let text = if value >= 100.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    format!("{} {}", text.replace('.', &decimal.to_string()), units[unit])
}

/// What a size is counted in, from bytes up.
const fn size_units(lang: Language) -> [&'static str; 5] {
    match lang {
        Language::FrFr => ["octets", "Ko", "Mo", "Go", "To"],
        Language::DeDe => ["Byte", "KB", "MB", "GB", "TB"],
        _ => ["bytes", "KB", "MB", "GB", "TB"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_left_coming_that_is_whole_on_disk_finished_after_all() {
        let mut d = Downloads::default();
        let whole = d.start("https://a.com/a.icns", "C:/dl/a.icns", Some(661_169), 1);
        let half = d.start("https://a.com/b.bin", "C:/dl/b.bin", Some(1_000), 1);
        let gone = d.start("https://a.com/c.bin", "C:/dl/c.bin", None, 1);
        d.settle_unfinished(|path| match path {
            "C:/dl/a.icns" => Some(661_169),
            "C:/dl/b.bin" => Some(400),
            _ => None,
        }, 50);
        let a = d.get(whole).unwrap();
        assert_eq!((a.state, a.received, a.finished), (DownloadState::Completed, 661_169, Some(50)));
        assert_eq!(d.get(half).unwrap().state, DownloadState::Interrupted);
        assert_eq!(d.get(gone).unwrap().state, DownloadState::Interrupted);
        assert!(!d.any_active());
    }

    #[test]
    fn a_file_that_came_in_parts_goes_on_another_day() {
        let mut d = Downloads::default();
        let [half, lost, whole] = ["half", "lost", "whole"].map(|name| {
            let id = d.start(&format!("https://a.com/{name}"), &format!("C:/dl/{name}"), Some(1_000), 1);
            d.keep(id, true);
            id
        });
        d.get_mut(half).unwrap().sample(300, 1.0);
        // Sonari closes, and opens another day: more was written than the list knew of.
        let mut d: Downloads = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
        d.settle_kept(|path| path.ends_with("half").then_some(400));
        d.settle_unfinished(|path| path.ends_with("whole").then_some(1_000), 50);
        let item = d.get(half).unwrap();
        assert_eq!((item.state, item.why, item.received), (DownloadState::Interrupted, Stopped::Closed, 400));
        assert!(item.can_go_on() && !item.live);
        assert!(!d.get(lost).unwrap().can_go_on(), "nothing is left of it");
        assert_eq!(d.get(whole).unwrap().state, DownloadState::Completed);
        // What is on the disk is not forgotten.
        for kept in DownloadsKept::ALL {
            let mut d = d.clone();
            d.prune(kept, 10_000_000, true);
            assert!(d.get(half).is_some(), "{kept:?}");
        }
        // Asked for again, it is still as far as it was, until it has to start over.
        d.comes_again(half, "https://a.com/half?2", "C:/dl/half", Some(1_000), 60);
        assert_eq!((d.get(half).unwrap().received, d.get(half).unwrap().live), (400, true));
        d.keep(half, false);
        assert_eq!(d.get(half).unwrap().received, 0);
        d.keep(half, true);
        d.interrupt(half, Stopped::Connection, false, 70);
        assert!(d.get(half).unwrap().can_go_on());
        d.interrupt(half, Stopped::Blocked, false, 70);
        assert!(!d.get(half).unwrap().can_go_on());
        d.keep(half, true);
        d.moved(half, "C:/dl/half (1)");
        d.finish(half, DownloadState::Completed, 80, DownloadsKept::Manually);
        let item = d.get(half).unwrap();
        assert_eq!((item.name.as_str(), item.kept, item.received), ("half (1)", false, 1_000));
    }

    #[test]
    fn a_file_still_coming_is_in_one_windows_list_at_a_time() {
        let mut one = Downloads::default();
        let coming = one.start("https://a.com/a.bin", "C:/dl/a.bin", Some(10), 5);
        one.start("https://a.com/b.bin", "C:/dl/b.bin", Some(10), 6);
        one.settle_unfinished(|path| (path == "C:/dl/b.bin").then_some(10), 7);
        one.items.iter_mut().find(|d| d.id == coming).unwrap().state = DownloadState::InProgress;
        // Another window has what is done, and leaves the other to the one it comes to.
        let mut two = Downloads::default();
        two.start("https://a.com/z.bin", "C:/dl/z.bin", None, 1);
        two.absorb(one.clone());
        let names = |d: &Downloads| d.items.iter().map(|d| d.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&two), ["b.bin", "z.bin"]);
        two.absorb(one.clone());
        assert_eq!(two.items.len(), 2, "known already");
        // Told how it goes, it is there too, under a number of its own.
        let item = one.get(coming).unwrap().clone();
        let id = two.adopt(item);
        assert_eq!(names(&two)[0..2], ["b.bin", "a.bin"]);
        assert!(two.get(id).is_some_and(Download::is_active) && two.items.iter().filter(|d| d.id == id).count() == 1);
        // Read from disk, it is no other window's.
        two.leave_out_active();
        assert_eq!(names(&two), ["b.bin"]);
    }

    #[test]
    fn what_the_engine_says_is_newer_than_what_was_written() {
        let mut here = Downloads::default();
        let id = here.start("https://a.com/a.dmg", "C:/dl/a.dmg", Some(100), 5);
        here.interrupt(id, Stopped::Connection, true, 8);
        let written = here.clone();
        assert!(here.get(id).unwrap().can_go_on());
        here.resume(id);
        here.get_mut(id).unwrap().sample(60, 9.0);
        // Another window wrote it as it was when it stopped.
        here.absorb(written.clone());
        let now = here.get(id).unwrap();
        assert_eq!((now.state, now.received, now.why), (DownloadState::InProgress, 60, Stopped::Unknown));
        // A window that saw it stop and heard nothing since takes the end from the disk.
        let mut there: Downloads = serde_json::from_str(&serde_json::to_string(&written).unwrap()).unwrap();
        assert!(!there.items[0].can_go_on(), "the engine is not asked after a restart");
        here.finish(id, DownloadState::Completed, 20, DownloadsKept::Manually);
        there.absorb(here.clone());
        assert_eq!((there.items.len(), there.items[0].state, there.items[0].received), (1, DownloadState::Completed, 100));
        // And never goes back to how it was.
        there.absorb(written);
        assert_eq!(there.items[0].state, DownloadState::Completed);
    }

    #[test]
    fn a_file_asked_for_again_keeps_its_line() {
        let mut d = Downloads::default();
        let id = d.start("https://a.com/a.zip", "C:/dl/a.zip", Some(100), 1);
        d.start("https://a.com/b.zip", "C:/dl/b.zip", Some(100), 2);
        d.get_mut(id).unwrap().sample(40, 0.0);
        d.finish(id, DownloadState::Canceled, 3, DownloadsKept::Manually);
        assert!(!d.get(id).unwrap().live && d.get(id).unwrap().can_retry());
        d.ask_again(id);
        assert_eq!((d.get(id).unwrap().state, d.get(id).unwrap().received), (DownloadState::InProgress, 0));
        d.comes_again(id, "https://cdn.a.com/a.zip", "C:/dl/a (1).zip", Some(120), 9);
        assert_eq!((d.items.len(), d.items[0].id, d.items[0].name.as_str(), d.items[0].total), (2, id, "a (1).zip", Some(120)));
        d.get_mut(id).unwrap().url = "blob:https://a.com/1".into();
        assert!(!d.get(id).unwrap().can_retry());
    }

    #[test]
    fn a_pause_does_not_count_in_the_speed() {
        let mut d = Downloads::default();
        let id = d.start("https://a.com/a.zip", "C:/dl/a.zip", Some(1_000), 1);
        d.get_mut(id).unwrap().sample(0, 0.0);
        d.get_mut(id).unwrap().sample(100, 1.0);
        d.pause(id);
        assert_eq!((d.get(id).unwrap().state, d.get(id).unwrap().speed), (DownloadState::Paused, 0.0));
        d.resume(id);
        d.get_mut(id).unwrap().sample(110, 600.0);
        d.get_mut(id).unwrap().sample(210, 601.0);
        assert_eq!(d.get(id).unwrap().speed, 100.0);
    }

    #[test]
    fn a_file_gone_from_its_folder_is_known_to_be() {
        let mut d = Downloads::default();
        for name in ["a", "b"] {
            let id = d.start(name, &format!("C:/dl/{name}"), None, 1);
            d.finish(id, DownloadState::Completed, 2, DownloadsKept::Manually);
        }
        d.look_for_files(|path| path.ends_with('a'));
        assert_eq!(d.items.iter().map(|d| d.missing).collect::<Vec<_>>(), [true, false]);
    }

    #[test]
    fn an_unknown_reason_does_not_lose_the_list() {
        let text = r#"{"items":[{"id":1,"name":"a","state":"Interrupted","why":"Sunspots"},{"id":2,"name":"b","why":"Space"}]}"#;
        let d: Downloads = serde_json::from_str(text).unwrap();
        assert_eq!((d.items[0].why, d.items[1].why), (Stopped::Unknown, Stopped::Space));
    }

    #[test]
    fn sizes_read_like_a_browsers() {
        assert_eq!(format_size(512, '.'), "512 bytes");
        assert_eq!(format_size(20_600_000, ','), "20,6 MB");
        assert_eq!(format_size(124_000_000, ','), "124 MB");
        assert_eq!(format_size(1_500_000_000, '.'), "1.5 GB");
        let french = crate::i18n::with_language(Language::FrFr, || format_size(20_600_000, ','));
        assert_eq!(french, "20,6 Mo");
        assert_eq!(file_name(r"C:\Users\me\Downloads\song.wav"), "song.wav");
        assert_eq!(file_name("a/b/c.zip"), "c.zip");
    }

    #[test]
    fn a_download_knows_how_far_and_how_fast_it_goes() {
        let mut list = Downloads::default();
        let id = list.start("https://a.com/f.zip", r"C:\D\f.zip", Some(1_000_000), 0);
        let d = list.get_mut(id).unwrap();
        d.sample(0, 0.0);
        d.sample(100_000, 1.0);
        assert!((d.speed - 100_000.0).abs() < 1.0);
        assert_eq!(d.remaining_secs(), Some(9));
        assert_eq!(d.fraction(), Some(0.1));
        d.sample(150_000, 1.1);
        assert_eq!(d.received, 150_000, "a quick sample still counts the bytes");
        assert_eq!(list.overall(), Some(0.15));
        assert!(list.any_active());
        list.finish(id, DownloadState::Completed, 5, DownloadsKept::AfterOneDay);
        assert_eq!(list.get(id).unwrap().received, 1_000_000);
        assert!(!list.any_active());
    }

    #[test]
    fn the_list_keeps_what_the_setting_says() {
        let mut list = Downloads::default();
        let a = list.start("u", "a", None, 0);
        let b = list.start("u", "b", None, 0);
        let c = list.start("u", "c", None, 0);
        list.finish(a, DownloadState::Completed, 0, DownloadsKept::AfterOneDay);
        list.finish(b, DownloadState::Canceled, 90_000, DownloadsKept::AfterOneDay);
        list.prune(DownloadsKept::AfterOneDay, 100_000, false);
        let left: Vec<u64> = list.items.iter().map(|d| d.id).collect();
        assert_eq!(left, [c, b], "a is a day old; c is still coming");
        list.prune(DownloadsKept::WhenQuitting, 100_000, true);
        assert_eq!(list.items.len(), 1);
        list.finish(c, DownloadState::Completed, 1, DownloadsKept::UponSuccess);
        assert!(list.is_empty());
        let d = list.start("u", "d", None, 0);
        assert!(d > c, "ids are not used twice");
        list.finish(d, DownloadState::Interrupted, 1, DownloadsKept::Manually);
        list.clear();
        assert!(list.is_empty());
    }

    #[test]
    fn the_list_round_trips_without_the_speed() {
        let mut list = Downloads::default();
        let id = list.start("u", r"C:\x.bin", Some(10), 3);
        list.get_mut(id).unwrap().sample(5, 1.0);
        let json = serde_json::to_string(&list).unwrap();
        let back: Downloads = serde_json::from_str(&json).unwrap();
        assert_eq!(back.items[0].received, 5);
        assert_eq!(back.items[0].speed, 0.0);
    }
}

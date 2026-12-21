//! Sonari's downloads, as Safari lists them: each file with how much has come, how fast and how
//! long it still takes, kept in the list until the setting says otherwise.

use serde::{Deserialize, Serialize};

use super::settings::DownloadsKept;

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
    /// Bytes a second, smoothed; not kept between runs.
    #[serde(skip)]
    pub speed: f64,
    #[serde(skip)]
    last_sample: Option<(f64, u64)>,
}

impl Download {
    pub fn is_active(&self) -> bool {
        matches!(self.state, DownloadState::InProgress | DownloadState::Paused)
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
    /// Takes in what another window kept that this one does not have, under ids of its own.
    pub fn absorb(&mut self, other: Downloads) {
        for mut item in other.items {
            let known = self
                .items
                .iter()
                .any(|d| d.url == item.url && d.started == item.started && d.path == item.path);
            if known {
                continue;
            }
            self.next_id = self.next_id.max(self.items.iter().map(|d| d.id).max().unwrap_or(0)) + 1;
            item.id = self.next_id;
            self.items.push(item);
        }
        self.items.sort_by_key(|d| std::cmp::Reverse(d.started));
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
                ..Download::default()
            },
        );
        id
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
            item.state = state;
            item.finished = Some(now);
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
    /// finished ones when Sonari quits.
    pub fn prune(&mut self, kept: DownloadsKept, now: i64, quitting: bool) {
        self.items.retain(|d| {
            if d.is_active() {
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
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} {}", UNITS[0]);
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    let text = if value >= 100.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    };
    format!("{} {}", text.replace('.', &decimal.to_string()), UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_like_a_browsers() {
        assert_eq!(format_size(512, '.'), "512 bytes");
        assert_eq!(format_size(20_600_000, ','), "20,6 MB");
        assert_eq!(format_size(124_000_000, ','), "124 MB");
        assert_eq!(format_size(1_500_000_000, '.'), "1.5 GB");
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

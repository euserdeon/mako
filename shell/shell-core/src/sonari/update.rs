//! What Sonari knows of its own newer versions: what a release says of itself, when one is looked
//! for, how far bringing it is, and the windows that open again once it took the old one's place.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::drops::StackMark;
use super::groups::GroupId;

/// How long after one look for a new version comes the next.
pub const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// The same once a look came to nothing: no connection, a server that did not answer.
pub const AGAIN_AFTER: Duration = Duration::from_secs(60 * 60);
/// A Sonari is never larger. What says it is is not one.
pub const MOST_BYTES: u64 = 200 << 20;

/// A version, as releases are numbered: `1.4.2`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl Version {
    /// Three numbers and nothing else: `1.4.2-beta` is not offered to anyone.
    pub fn parse(text: &str) -> Option<Self> {
        let mut numbers = text.split('.').map(|part| {
            let plain = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) && (part == "0" || !part.starts_with('0'));
            plain.then(|| part.parse().ok()).flatten()
        });
        let version = Self { major: numbers.next()??, minor: numbers.next()??, patch: numbers.next()?? };
        numbers.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// What a release says of the program in it (`sonari-update.json`), signed by who made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub version: Version,
    /// The file's name in the release.
    pub file: String,
    pub size: u64,
    pub sha256: [u8; 32],
    /// ECDSA P-256 over the SHA-256 of [`Manifest::signed_text`]: `r` and `s`, 32 bytes each.
    pub signature: [u8; 64],
}

impl Manifest {
    /// `None` for anything that is not exactly what a release has.
    pub fn read(json: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Raw {
            version: String,
            file: String,
            size: u64,
            sha256: String,
            signature: String,
        }
        let raw: Raw = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
        // It becomes part of an address.
        let plain = !raw.file.is_empty()
            && raw.file.len() <= 100
            && !raw.file.starts_with('.')
            && raw.file.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
        Some(Self {
            version: Version::parse(&raw.version)?,
            file: plain.then_some(raw.file)?,
            size: (1..=MOST_BYTES).contains(&raw.size).then_some(raw.size)?,
            sha256: from_hex(&raw.sha256)?,
            signature: from_hex(&raw.signature)?,
        })
    }

    /// What is signed: everything it says, so that neither an old program passes for a new one nor
    /// another file for this.
    pub fn signed_text(&self) -> String {
        format!("sonari-update\n{}\n{}\n{}\n{}\n", self.version, self.file, self.size, to_hex(&self.sha256))
    }
}

/// `text`'s bytes, when it is exactly `N` of them in hexadecimal.
pub fn from_hex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let text = text.trim().as_bytes();
    if text.len() != N * 2 {
        return None;
    }
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    let mut bytes = [0; N];
    for (byte, pair) in bytes.iter_mut().zip(text.as_chunks::<2>().0) {
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(bytes)
}

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Why there is no new version to have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No connection, or it broke.
    Offline,
    /// The server has nothing to say about it.
    Unavailable,
    /// What came is not what the release says, or is not signed by who makes Sonari.
    Untrusted,
    /// The folder Sonari is in cannot be written to.
    Folder,
}

/// How far Sonari is with a newer version of itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Nobody looked yet.
    #[default]
    Unknown,
    Looking,
    /// This is the newest.
    Newest,
    /// There is one, of `size` bytes, not asked for.
    Found { version: Version, size: u64 },
    /// On its way.
    Coming { version: Version, got: u64, size: u64 },
    /// Here and checked: it takes this one's place when Sonari starts again.
    Ready { version: Version },
    Failed(Trouble),
}

impl Stage {
    /// Whether something is being done about it right now.
    pub fn is_busy(self) -> bool {
        matches!(self, Self::Looking | Self::Coming { .. })
    }

    /// Whether it waits for the person: a version to have, or to start again for.
    pub fn is_waiting(self) -> bool {
        matches!(self, Self::Found { .. } | Self::Ready { .. })
    }

    /// Whether Sonari looks by itself, `since` the last look (`None` before the first).
    pub fn is_due(self, since: Option<Duration>) -> bool {
        match since {
            _ if self.is_busy() => false,
            None => true,
            Some(since) => since >= if matches!(self, Self::Failed(_)) { AGAIN_AFTER } else { EVERY },
        }
    }
}

/// The windows open when Sonari started again for a new version (`sonari-reopen.json`), the one in
/// front last. Private ones are never written.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reopen {
    pub windows: Vec<ReopenWindow>,
    /// The apps made of sites that were running.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<ReopenApp>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReopenApp {
    pub id: String,
    /// The page it was at.
    pub url: String,
    /// It ran with no window.
    pub unseen: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReopenWindow {
    /// Its place, in physical pixels: `x, y, width, height`.
    pub rect: Option<(i32, i32, i32, i32)>,
    pub maximized: bool,
    /// The addresses of its tabs that are not pinned, and what each stacked with.
    pub tabs: Vec<String>,
    pub stacks: Vec<StackMark>,
    /// When each was last looked at, in seconds since 1970 (none in files of older Sonaris).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<i64>,
    /// Which of its tabs was in front, the pinned ones counted.
    pub front: usize,
    /// The Tab Group in front of them.
    pub group: Option<GroupId>,
    /// The profile its pages are of; the first has no name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile: String,
}

impl Reopen {
    pub fn from_json(raw: &str) -> Option<Self> {
        serde_json::from_str(raw).ok()
    }

    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string(self).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn manifest(version: &str, file: &str, size: u64) -> String {
        format!(r#"{{"version":"{version}","file":"{file}","size":{size},"sha256":"{}","signature":"{}"}}"#, "ab".repeat(32), "0C".repeat(64))
    }

    #[test]
    fn versions_are_three_numbers_and_ordered_as_numbers() {
        assert!(version("0.10.0") > version("0.9.12"));
        assert!(version("1.0.0") > version("0.99.99"));
        assert_eq!(version("0.1.0").to_string(), "0.1.0");
        for not_one in ["", "1", "1.2", "1.2.3.4", "v1.2.3", "1.2.3-beta", "1..3", "1.2.+3", "01.2.3", "1.2.99999999999"] {
            assert_eq!(Version::parse(not_one), None, "{not_one}");
        }
    }

    #[test]
    fn a_release_that_is_not_exactly_one_is_none() {
        let good = Manifest::read(&manifest("0.2.0", "mako-sonari.exe", 9_983_488)).unwrap();
        assert_eq!(good.version, version("0.2.0"));
        assert_eq!((good.sha256[0], good.signature[63]), (0xAB, 0x0C));
        assert!(Manifest::read(&format!("\u{feff}{}", manifest("0.2.0", "a.exe", 1))).is_some(), "written by PowerShell");
        for bad in [
            manifest("0.2", "a.exe", 1),
            manifest("0.2.0", "../a.exe", 1),
            manifest("0.2.0", "a/b.exe", 1),
            manifest("0.2.0", "a.exe?x", 1),
            manifest("0.2.0", "..", 1),
            manifest("0.2.0", "", 1),
            manifest("0.2.0", "a.exe", 0),
            manifest("0.2.0", "a.exe", MOST_BYTES + 1),
            manifest("0.2.0", "a.exe", 1).replace("abab", "zzab"),
            manifest("0.2.0", "a.exe", 1).replace("abab", "ab"),
            "<html>".to_string(),
        ] {
            assert_eq!(Manifest::read(&bad), None, "{bad}");
        }
    }

    #[test]
    fn everything_a_release_says_is_signed() {
        let one = Manifest::read(&manifest("0.2.0", "a.exe", 10)).unwrap();
        let said = one.signed_text();
        assert_eq!(said, format!("sonari-update\n0.2.0\na.exe\n10\n{}\n", "ab".repeat(32)));
        for other in [
            Manifest { version: version("0.3.0"), ..one.clone() },
            Manifest { file: "b.exe".into(), ..one.clone() },
            Manifest { size: 11, ..one.clone() },
            Manifest { sha256: [0; 32], ..one.clone() },
        ] {
            assert_ne!(other.signed_text(), said);
        }
    }

    #[test]
    fn it_looks_on_opening_once_a_day_and_sooner_after_a_look_that_failed() {
        let hours = |h: u64| Some(Duration::from_secs(h * 3600));
        assert!(Stage::Unknown.is_due(None));
        assert!(!Stage::Newest.is_due(hours(23)));
        assert!(Stage::Newest.is_due(hours(24)));
        // One that waits may be old by the next day.
        assert!(Stage::Ready { version: version("0.2.0") }.is_due(hours(24)));
        assert!(!Stage::Failed(Trouble::Offline).is_due(Some(Duration::from_secs(60))));
        assert!(Stage::Failed(Trouble::Offline).is_due(hours(1)));
        assert!(!Stage::Looking.is_due(None), "it is at it");
        assert!(!Stage::Coming { version: version("0.2.0"), got: 1, size: 2 }.is_due(hours(48)));
    }

    #[test]
    fn the_windows_to_open_again_come_back_as_they_were_written() {
        let reopen = Reopen {
            windows: vec![
                ReopenWindow {
                    rect: Some((-1300, 40, 900, 600)),
                    maximized: true,
                    tabs: vec!["https://a.com/".into(), "mako://settings/updates".into()],
                    stacks: vec![StackMark::Auto, StackMark::Auto],
                    front: 1,
                    group: Some(7),
                    seen: vec![100, 200],
                    profile: "p2".into(),
                },
                ReopenWindow::default(),
            ],
            apps: vec![ReopenApp { id: "a1".into(), url: "https://chat.example/inbox".into(), unseen: true }],
        };
        assert_eq!(Reopen::from_json(&reopen.to_json().unwrap()), Some(reopen));
        // A newer Sonari may write more, an older one less.
        assert_eq!(Reopen::from_json(r#"{"windows":[{"tabs":["https://a.com/"],"later":1}]}"#).unwrap().windows[0].tabs.len(), 1);
        assert_eq!(Reopen::from_json("no"), None);
    }
}

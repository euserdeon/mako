//! The lists of what pages are kept from: as they came with Sonari, and as their authors last
//! published them. Only lists are renewed this way, never the scripts they call by name.
//!
//! - EasyList and EasyPrivacy, by the EasyList authors (<https://easylist.to>), GPL-3.0-or-later or
//!   CC BY-SA 3.0.
//! - uBlock filters, by Raymond Hill and the uBlock Origin contributors
//!   (<https://github.com/uBlockOrigin/uAssets>), GPL-3.0.
//! - AdGuard Spanish/Portuguese filter, by AdGuard
//!   (<https://github.com/AdguardTeam/AdguardFilters>), GPL-3.0.
//!
//! Each is whole and as published. The page scripts and the stand-ins are uBlock Origin's
//! (<https://github.com/gorhill/uBlock>), GPL-3.0-or-later.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use shell_core::sonari::lists::List;

use super::guard::Wanted;

/// The page scripts, which `make-scripts.mjs` puts together, and what hides things in a page.
pub(super) const SCRIPTS: &str = include_str!("blocklists/scripts.js");
pub(super) const LOOK: &str = include_str!("blocklists/look.js");

struct Source {
    file: &'static str,
    shipped: &'static str,
    /// Where its authors publish it: the host, and the path there. Sonari's own has nowhere.
    from: Option<(&'static str, &'static str)>,
    /// By the authors of the page scripts.
    trusted: bool,
    /// Whether it counts when trackers are kept out, and when ads are.
    trackers: bool,
    ads: bool,
}

const UBLOCK: &str = "ublockorigin.github.io";

const SOURCES: [Source; 9] = [
    Source {
        file: "easyprivacy.txt",
        shipped: include_str!("easyprivacy.txt"),
        from: Some(("easylist.to", "/easylist/easyprivacy.txt")),
        trusted: false,
        trackers: true,
        ads: false,
    },
    // The few EasyPrivacy leaves out.
    Source { file: "trackers.txt", shipped: include_str!("trackers.txt"), from: None, trusted: true, trackers: true, ads: false },
    Source {
        file: "ublock-privacy.txt",
        shipped: include_str!("blocklists/ublock-privacy.txt"),
        from: Some((UBLOCK, "/uAssetsCDN/filters/privacy.min.txt")),
        trusted: true,
        trackers: true,
        ads: false,
    },
    // What the others would break.
    Source {
        file: "ublock-unbreak.txt",
        shipped: include_str!("blocklists/ublock-unbreak.txt"),
        from: Some((UBLOCK, "/uAssetsCDN/filters/unbreak.min.txt")),
        trusted: true,
        trackers: true,
        ads: true,
    },
    Source {
        file: "easylist.txt",
        shipped: include_str!("blocklists/easylist.txt"),
        from: Some(("easylist.to", "/easylist/easylist.txt")),
        trusted: false,
        trackers: false,
        ads: true,
    },
    Source {
        file: "ublock-filters.txt",
        shipped: include_str!("blocklists/ublock-filters.txt"),
        from: Some((UBLOCK, "/uAssetsCDN/filters/filters.min.txt")),
        trusted: true,
        trackers: false,
        ads: true,
    },
    Source {
        file: "ublock-quick-fixes.txt",
        shipped: include_str!("blocklists/ublock-quick-fixes.txt"),
        from: Some((UBLOCK, "/uAssetsCDN/filters/quick-fixes.min.txt")),
        trusted: true,
        trackers: false,
        ads: true,
    },
    Source {
        file: "ublock-badware.txt",
        shipped: include_str!("blocklists/ublock-badware.txt"),
        from: Some((UBLOCK, "/uAssetsCDN/filters/badware.min.txt")),
        trusted: true,
        trackers: false,
        ads: true,
    },
    Source {
        file: "adguard-spanish-portuguese.txt",
        shipped: include_str!("blocklists/adguard-spanish-portuguese.txt"),
        from: Some(("filters.adtidy.org", "/extension/ublock/filters/9.txt")),
        trusted: false,
        trackers: false,
        ads: true,
    },
];

/// The address a stand-in tells what it stood in for by asking for it. There is no such place, and
/// the rules stop it: that is what the engine's log then says.
pub(super) const TOLD_AT: &str = "https://stopped.sonari.invalid/?";
const TOLD: &str = include_str!("blocklists/stand-ins.txt");

macro_rules! files {
    ($($name:literal)*) => {
        [$(($name, include_bytes!(concat!("blocklists/stand-ins/", $name)).as_slice())),*]
    };
}

/// What some requests are answered with, by its name in the filters.
const STAND_INS: [(&str, &[u8]); 41] = files!(
    "1x1.gif" "2x2.png" "32x32.png" "3x2.png" "adthrive_abd.js" "amazon_ads.js" "amazon_apstag.js" "ampproject_v0.js"
    "chartbeat.js" "doubleclick_instream_ad_status.js" "fingerprint2.js" "fingerprint3.js" "freestar_pubfig.js"
    "google-analytics_analytics.js" "google-analytics_ga.js" "google-ima-dai.js" "google-ima.js"
    "googlesyndication_adsbygoogle.js" "googletagmanager_gtm.js" "googletagservices_gpt.js" "hd-main.js" "nitropay_ads.js"
    "nobab2.js" "nofab.js" "noop-0.1s.mp3" "noop-0.5s.mp3" "noop-1s.mp4" "noop-vast2.xml" "noop-vast3.xml" "noop-vast4.xml"
    "noop-vmap1.xml" "noop.css" "noop.html" "noop.js" "noop.json" "noop.txt" "outbrain-widget.js" "popads-dummy.js"
    "popads.js" "prebid-ads.js" "scorecardresearch_beacon.js"
);

/// The stand-in `file`, and the kind of thing it is.
pub(super) fn stand_in(file: &str) -> Option<(&'static [u8], &'static str)> {
    let (_, bytes) = STAND_INS.into_iter().find(|(name, _)| *name == file)?;
    let kind = match file.rsplit_once('.')?.1 {
        "js" => "text/javascript",
        "css" => "text/css",
        "html" => "text/html",
        "json" => "application/json",
        "xml" => "text/xml",
        "gif" => "image/gif",
        "png" => "image/png",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        _ => "text/plain",
    };
    Some((bytes, kind))
}

/// The stand-ins as the engine is given them: the scripts say what they stood in for.
pub(super) fn telling_stand_ins() -> impl Iterator<Item = (&'static str, Cow<'static, [u8]>)> {
    let say = format!("(() => {{ const by = document.currentScript; if (by && by.src) {{ new Image().src = '{TOLD_AT}' + by.src; }} }})();\n");
    STAND_INS.into_iter().map(move |(name, bytes)| {
        let told = name.ends_with(".js").then(|| Cow::Owned([say.as_bytes(), bytes].concat()));
        (name, told.unwrap_or(Cow::Borrowed(bytes)))
    })
}

/// FNV-1a of `text` and a byte that ends it, going on from `sum`.
pub(super) const fn sum(mut sum: u64, text: &str) -> u64 {
    let (text, mut n) = (text.as_bytes(), 0);
    while n <= text.len() {
        let byte = if n < text.len() { text[n] } else { 0 };
        sum = (sum ^ byte as u64).wrapping_mul(0x0100_0000_01B3);
        n += 1;
    }
    sum
}

const SUM: u64 = 0xCBF2_9CE4_8422_2325;

/// A number for how lists are read: another Sonari may make something else of the same ones.
pub(super) const READERS: u64 = {
    let looks = sum(SUM, include_str!("../../../shell-core/src/sonari/looks.rs"));
    let lists = sum(looks, include_str!("../../../shell-core/src/sonari/lists.rs"));
    sum(lists, include_str!("../../../shell-core/src/sonari/trackers.rs"))
};

/// What a list says of itself at its top is enough to tell it from an older one.
const HEAD: usize = 600;

fn head(text: &str) -> &str {
    let mut end = text.len().min(HEAD);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The lists in a folder of the computer: those `now` in use in place of the ones that came with
/// Sonari, and those that wait to be.
pub(super) struct Renewed {
    folder: PathBuf,
}

const NOW: &str = "now";
const NEXT: &str = "next";
/// When each list was last asked for, and which ones came with the Sonari that asked.
const ASKED: &str = "asked.json";
const DAY: i64 = 24 * 60 * 60;
/// Longer than this no list waits to be put to use.
const LONGEST_WAIT: i64 = 3 * DAY;

/// Which lists came with this Sonari.
fn shipped() -> String {
    format!("{:016x}", SOURCES.iter().fold(SUM, |h, s| sum(sum(h, head(s.shipped)), &s.shipped.len().to_string())))
}

fn in_use(wanted: &Wanted) -> impl Iterator<Item = &'static Source> {
    let (trackers, ads) = (wanted.trackers, wanted.ads);
    SOURCES.iter().filter(move |s| (s.trackers && trackers) || (s.ads && ads))
}

impl Renewed {
    pub(super) fn at(folder: PathBuf) -> Self {
        Self { folder }
    }

    fn asked(&self) -> BTreeMap<String, i64> {
        let text = std::fs::read_to_string(self.folder.join(ASKED)).unwrap_or_default();
        let all: Value = serde_json::from_str(&text).unwrap_or_default();
        let ours = all["shipped"] == shipped().as_str();
        let times = all["lists"].as_object().filter(|_| ours).into_iter().flatten();
        times.filter_map(|(file, at)| Some((file.clone(), at.as_i64()?))).collect()
    }

    fn set_asked(&self, times: &BTreeMap<String, i64>) {
        super::write_atomically(&self.folder.join(ASKED), &json!({"shipped": shipped(), "lists": times}).to_string());
    }

    pub(super) fn any_renewed(&self) -> bool {
        std::fs::read_dir(self.folder.join(NOW)).is_ok_and(|mut all| all.next().is_some())
    }

    /// Lets go of what an older Sonari renewed: it came with newer ones.
    pub(super) fn drop_older(&self) {
        let text = std::fs::read_to_string(self.folder.join(ASKED)).unwrap_or_default();
        if !text.is_empty() && !text.contains(&shipped()) {
            self.forget();
        }
    }

    /// Goes back to the lists that came with Sonari.
    pub(super) fn forget(&self) {
        for part in [NOW, NEXT] {
            let _ = std::fs::remove_dir_all(self.folder.join(part));
        }
        self.set_asked(&BTreeMap::new());
    }

    /// A number for the lists `wanted` needs, as they are now. Reads only their tops.
    pub(super) fn sum(&self, wanted: &Wanted) -> u64 {
        in_use(wanted).fold(SUM, |h, s| {
            let top = || {
                let mut file = std::fs::File::open(self.folder.join(NOW).join(s.file)).ok()?;
                let mut top = vec![0; HEAD];
                let read = file.read(&mut top).ok()?;
                Some((String::from_utf8_lossy(&top[..read]).into_owned(), file.metadata().ok()?.len()))
            };
            let (top, long) = top().unwrap_or_else(|| (head(s.shipped).to_string(), s.shipped.len() as u64));
            sum(sum(sum(h, s.file), &top), &long.to_string())
        })
    }

    /// The lists `wanted` needs, for `make` to read.
    pub(super) fn with<T>(&self, wanted: &Wanted, make: impl FnOnce(&[List<'_>]) -> T) -> T {
        let read = |s: &'static Source| {
            let renewed = std::fs::read_to_string(self.folder.join(NOW).join(s.file));
            (s, renewed.map_or(Cow::Borrowed(s.shipped), Cow::Owned))
        };
        let texts: Vec<(&Source, Cow<'static, str>)> = in_use(wanted).map(read).collect();
        let ours = List { text: TOLD, trusted: true, ads: false };
        let lists = texts.iter().map(|(s, text)| List { text, trusted: s.trusted, ads: s.ads && !s.trackers });
        make(&lists.chain([ours]).collect::<Vec<_>>())
    }

    /// Gets the lists that are due from their authors with `get`, and keeps them for
    /// [`Self::put_to_use`]. Each is asked for as often as it says it changes, and once a day at
    /// most. Whether any waits now.
    pub(super) fn renew(&self, now: i64, get: impl Fn(&str, &str, usize) -> Option<Vec<u8>>) -> bool {
        let mut times = self.asked();
        for s in &SOURCES {
            let Some((host, path)) = s.from else {
                continue;
            };
            // A clock set back does not keep a list for ever.
            if times.get(s.file).is_some_and(|at| (0..lasts(s.shipped)).contains(&(now - at))) {
                continue;
            }
            // Another window does not ask for it as well.
            times.insert(s.file.to_string(), now);
            self.set_asked(&times);
            let text = get(host, path, s.shipped.len() * 3).and_then(|bytes| String::from_utf8(bytes).ok());
            if let Some(text) = text.filter(|text| fits(text, s.shipped)) {
                let there = std::fs::read_to_string(self.folder.join(NOW).join(s.file));
                if there.map_or(text != s.shipped, |there| there != text) {
                    let next = self.folder.join(NEXT);
                    let _ = std::fs::create_dir_all(&next);
                    super::write_atomically(&next.join(s.file), &text);
                }
            }
        }
        self.waits(now, 0)
    }

    /// Whether a list has waited `long` seconds to be put to use. One written after `now` was
    /// looked up has waited none.
    fn waits(&self, now: i64, long: i64) -> bool {
        let files = std::fs::read_dir(self.folder.join(NEXT)).into_iter().flatten().flatten();
        let since = |at: std::time::SystemTime| at.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        files.filter_map(|file| file.metadata().ok()?.modified().ok()).any(|at| (now - since(at)).max(0) >= long)
    }

    /// Whether a list has waited so long that it is time, whatever is going on.
    pub(super) fn overdue(&self, now: i64) -> bool {
        self.waits(now, LONGEST_WAIT)
    }

    /// Takes the lists that wait as those in use.
    pub(super) fn put_to_use(&self) {
        let now = self.folder.join(NOW);
        let _ = std::fs::create_dir_all(&now);
        for file in std::fs::read_dir(self.folder.join(NEXT)).into_iter().flatten().flatten() {
            let _ = std::fs::rename(file.path(), now.join(file.file_name()));
        }
    }
}

/// How long a list says it lasts, in seconds, and a day at least.
fn lasts(text: &str) -> i64 {
    let said = head(text).lines().find_map(|line| line.trim_start_matches("! ").strip_prefix("Expires:"));
    let mut words = said.unwrap_or_default().split_whitespace();
    let (count, unit) = (words.next().and_then(|n| n.parse::<i64>().ok()).unwrap_or(1), words.next().unwrap_or("day"));
    (count.clamp(1, 1000) * if unit.starts_with("day") { DAY } else { 60 * 60 }).clamp(DAY, 14 * DAY)
}

/// Whether `text` can be a newer `shipped`, and not an error page or half of a list.
fn fits(text: &str, shipped: &str) -> bool {
    let title = |text: &str| head(text).lines().find(|line| line.contains("Title:")).map(str::to_string);
    text.len() > shipped.len() / 2 && title(text).is_some() && title(text) == title(shipped) && !text.contains('\0')
}

/// How long nobody has touched the mouse or the keyboard.
pub(super) fn left_alone() -> Duration {
    use windows::Win32::System::SystemInformation::GetTickCount;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: Windows writes the time into the struct, whose size it is told.
    let since = unsafe { GetLastInputInfo(&mut last).as_bool().then(|| GetTickCount().wrapping_sub(last.dwTime)) };
    Duration::from_millis(u64::from(since.unwrap_or_default()))
}

/// Removes the files of `folder` whose names have the mark of some other lists than `mark`, once
/// they are `old`: newer ones may be what is asked for next.
pub(super) fn sweep(folder: &Path, mark: &str, old: Duration) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        let theirs = name.rsplit_once('.').and_then(|(name, _)| name.rsplit_once('-')).map(|(_, mark)| mark);
        let age = file.metadata().ok().and_then(|about| about.modified().ok()?.elapsed().ok()).unwrap_or_default();
        if age < old {
            continue;
        }
        if theirs.is_some_and(|theirs| theirs.len() == 16 && theirs != mark && theirs.bytes().all(|b| b.is_ascii_hexdigit())) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::trackers::stand_ins;

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sonari-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn every_stand_in_the_rules_name_is_there() {
        assert_eq!(STAND_INS.iter().map(|(name, _)| *name).collect::<std::collections::BTreeSet<_>>(), stand_ins());
        assert_eq!(stand_in("noop.js").map(|(_, kind)| kind), Some("text/javascript"));
        assert!(stand_in("other.js").is_none());
        for (name, bytes) in telling_stand_ins() {
            assert_eq!(String::from_utf8_lossy(&bytes).contains(TOLD_AT), name.ends_with(".js"), "{name}");
        }
    }

    #[test]
    fn each_wish_has_its_lists() {
        let files = |trackers: bool, ads: bool| {
            in_use(&Wanted { trackers, ads, sites: Vec::new() }).map(|s| s.file).collect::<Vec<_>>()
        };
        assert_eq!(files(false, false), [""; 0]);
        assert_eq!(files(true, false), ["easyprivacy.txt", "trackers.txt", "ublock-privacy.txt", "ublock-unbreak.txt"]);
        assert!(files(false, true).contains(&"ublock-unbreak.txt") && !files(false, true).contains(&"easyprivacy.txt"));
        assert_eq!(files(true, true).len(), SOURCES.len());
    }

    #[test]
    fn the_lists_name_their_authors_and_terms() {
        for s in SOURCES.iter().filter(|s| s.from.is_some()) {
            let top: String = s.shipped.lines().take(20).collect::<Vec<_>>().join("\n");
            assert!(top.contains("Title:") && top.to_ascii_lowercase().contains("licen"), "{}", s.file);
        }
        assert!(SCRIPTS.contains("Raymond Hill") && SCRIPTS.contains("GNU General Public License"));
    }

    /// `cargo test -p platform-windows sonari_lists_from_their_authors -- --ignored --nocapture`
    #[test]
    #[ignore = "asks the lists' authors for them"]
    fn sonari_lists_from_their_authors() {
        let renewed = Renewed::at(folder("authors"));
        let started = std::time::Instant::now();
        let waits = renewed.renew(super::super::now_secs(), |host, path, most| {
            let got = crate::web::download(host, path, most);
            let s = SOURCES.iter().find(|s| s.from == Some((host, path))).unwrap();
            let text = got.and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_else(|| panic!("no {host}{path}"));
            println!("{}: {} bytes, {} here, lasts {} h", s.file, text.len(), s.shipped.len(), lasts(&text) / 3600);
            assert!(fits(&text, s.shipped), "{}", s.file);
            Some(text.into_bytes())
        });
        println!("newer ones wait: {waits}, in {:?}", started.elapsed());
        renewed.put_to_use();
        let all = Wanted { trackers: true, ads: true, sites: Vec::new() };
        let rules: Vec<Value> = serde_json::from_str(&renewed.with(&all, shell_core::sonari::trackers::rules)).unwrap();
        println!("{} rules", rules.len());
        assert!(rules.len() > 15_000 && rules.len() < 30_000);
        let _ = std::fs::remove_dir_all(renewed.folder);
    }

    #[test]
    fn a_list_is_renewed_when_due_and_used_when_told() {
        let renewed = Renewed::at(folder("renewed"));
        let all = Wanted { trackers: true, ads: true, sites: Vec::new() };
        let before = renewed.sum(&all);
        let newer = |path: &str| {
            let s = SOURCES.iter().find(|s| s.from.is_some_and(|(_, theirs)| theirs == path)).unwrap();
            format!("{}\n||new.example^\n", s.shipped)
        };
        let asked = std::cell::RefCell::new(Vec::new());
        let get = |_: &str, path: &str, _: usize| {
            asked.borrow_mut().push(path.to_string());
            Some(if path.ends_with("easylist.txt") { newer(path) } else { "<html>an error</html>".to_string() }.into_bytes())
        };
        let now = super::super::now_secs() - 5;
        assert!(renewed.renew(now, get), "one waits, though it came after it was asked for");
        assert_eq!(asked.take().len(), SOURCES.len() - 1);
        assert_eq!(renewed.sum(&all), before, "it is not in use yet");
        assert!(!renewed.overdue(now) && renewed.overdue(now + 4 * DAY));
        renewed.put_to_use();
        assert_ne!(renewed.sum(&all), before);
        let has = |text: &str| renewed.with(&all, |lists| lists.iter().any(|list| list.text.contains(text)));
        assert!(has("||new.example^") && !has("<html>"));
        // Not again before it is due, and then only what is.
        assert!(!renewed.renew(now + DAY - 1, get) && asked.take().is_empty());
        renewed.renew(now + DAY, get);
        assert_eq!(asked.take(), ["/uAssetsCDN/filters/quick-fixes.min.txt"]);
        // The same list once more changes nothing.
        assert!(!renewed.renew(now + 20 * DAY, get));
        renewed.forget();
        assert_eq!(renewed.sum(&all), before);
        let _ = std::fs::remove_dir_all(&renewed.folder);
    }

    #[test]
    fn a_newer_sonari_lets_older_lists_go() {
        let renewed = Renewed::at(folder("older"));
        std::fs::create_dir_all(renewed.folder.join(NOW)).unwrap();
        std::fs::write(renewed.folder.join(NOW).join("easylist.txt"), "old").unwrap();
        std::fs::write(renewed.folder.join(ASKED), r#"{"shipped":"0123456789abcdef","lists":{"easylist.txt":9999999999}}"#).unwrap();
        assert!(renewed.asked().is_empty());
        renewed.drop_older();
        assert!(!renewed.folder.join(NOW).exists());
        renewed.set_asked(&BTreeMap::from([("easylist.txt".to_string(), 5)]));
        std::fs::create_dir_all(renewed.folder.join(NOW)).unwrap();
        renewed.drop_older();
        assert!(renewed.folder.join(NOW).exists() && renewed.asked().len() == 1);
        let _ = std::fs::remove_dir_all(&renewed.folder);
    }

    #[test]
    fn a_list_says_how_long_it_lasts() {
        assert_eq!(lasts("! Title: a\n! Expires: 4 days (update frequency)\n"), 4 * DAY);
        assert_eq!(lasts("! Expires: 12 hours\n"), DAY);
        assert_eq!(lasts("nothing"), DAY);
    }

    #[test]
    fn only_other_marks_are_swept() {
        let folder = folder("sweep");
        for name in ["rules-0123456789abcdef.json", "rules-aaaaaaaaaaaaaaaa.json", "manifest.json", "google-ima.js"] {
            std::fs::write(folder.join(name), "").unwrap();
        }
        sweep(&folder, "aaaaaaaaaaaaaaaa", Duration::from_secs(60));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 4, "all are new");
        sweep(&folder, "aaaaaaaaaaaaaaaa", Duration::ZERO);
        assert!(!folder.join("rules-0123456789abcdef.json").exists());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

//! Keeps trackers and ads out of the pages. The engine's own blocker does it, by rules alone: an
//! extension of Sonari's with no code of its own, made here from the lists. A request the rules
//! stop never leaves the engine, and none waits for Sonari. The extension also has the style
//! sheets that hide on every page the places ads leave empty; what is about one site is given to
//! its pages by `page_looks`.
//!
//! What was stopped is heard from the engine's log, page by page, and told only when the lists
//! know the address too: another extension stops things as well, and those are not Sonari's to
//! count.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use shell_core::sonari::settings::site_key;
use shell_core::sonari::trackers::{STAND_IN_FOLDER, Trackers, exceptions, rules};

use super::block_lists::{self, LOOK, READERS, Renewed, SCRIPTS, TOLD_AT, sum};
use super::page_looks::{self, Table};
use crate::app_window::AppWakeHandle;

const MANIFEST: &str = include_str!("guard.json");
/// Which extension the engine has, and what it was made of.
const MARK: &str = "installed.txt";

/// How long a new page waits for the rules at most. They take some 10 ms, and two seconds when the
/// lists are new to the engine.
const LONGEST_WAIT: Duration = Duration::from_secs(5);

/// The lists are looked after once Sonari has started, and then as often as this.
const FIRST_LOOK: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_secs(6 * 60 * 60);
/// Newer rules cut what is on its way: they wait until nobody has touched the computer for this
/// long, and that is looked at as often as a minute.
const ALONE: Duration = Duration::from_secs(5 * 60);
const MINUTE: Duration = Duration::from_secs(60);

/// What is to be kept out, and of which sites' pages it is not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Wanted {
    pub trackers: bool,
    pub ads: bool,
    pub sites: Vec<String>,
}

/// The extension's folder, written for `wanted`.
#[derive(Debug)]
pub(super) struct Ready {
    pub folder: PathBuf,
    /// Tells these rules from others.
    pub mark: String,
    /// Its files are there (a full or guarded disk keeps them from it).
    pub written: bool,
    pub wanted: Wanted,
    /// What pages are given, by site.
    pub table: Option<Table>,
    /// The mark of the lists alone, by which the files made of them are named.
    lists: String,
}

/// How a request is answered in place of its server: with one of the stand-ins, or not at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Instead {
    Nothing,
    StandIn(&'static str),
}

impl Wanted {
    pub(super) fn on(&self) -> bool {
        self.trackers || self.ads
    }

    /// Whether the pages of `page`'s site load everything.
    fn lets(&self, page: &str) -> bool {
        site_key(page).is_some_and(|key| self.sites.contains(&key))
    }

    /// How `url`, a request of `kind` (the engine's name for it) by the page `page`, is to be
    /// answered; none when its server is.
    pub(super) fn stops(&self, url: &str, page: &str, kind: &str) -> Option<Instead> {
        if !self.on() || self.lets(page) {
            return None;
        }
        let stop = known()?;
        stop.stops(url, page, kind).map(|stop| stop.file.map_or(Instead::Nothing, Instead::StandIn))
    }

    /// Whether the page `page` may not open a window at `url`.
    pub(super) fn stops_window(&self, url: &str, page: &str) -> bool {
        self.on() && !self.lets(page) && known().is_some_and(|known| known.stops_window(url, page))
    }
}

impl Ready {
    pub(super) fn on(&self) -> bool {
        self.wanted.on()
    }
}

/// What the thread that makes the rules has to say.
#[derive(Debug)]
enum Made {
    Ready(Box<Ready>),
    /// The lists were renewed.
    Renewed,
}

/// Writes the rules, away from the window's thread.
#[derive(Debug)]
pub(super) struct Guard {
    wanted: Option<Wanted>,
    /// Until when pages wait for the engine to answer to it.
    until: Option<Instant>,
    made: (Sender<Made>, Receiver<Made>),
    /// Something looks after the lists.
    looked_after: bool,
}

impl Default for Guard {
    fn default() -> Self {
        Self { wanted: None, until: None, made: channel(), looked_after: false }
    }
}

impl Guard {
    /// Asks for `wanted`, unless it is what was last asked for. The engine runs no extension in the
    /// pages of a `private` window: they only need what tells what to stop, and their table.
    pub(super) fn want(&mut self, wanted: Wanted, private: bool, wake: AppWakeHandle) {
        if self.wanted.as_ref() == Some(&wanted) {
            return;
        }
        self.wanted = Some(wanted.clone());
        self.until = Some(Instant::now() + LONGEST_WAIT);
        std::thread::spawn(move || {
            std::thread::sleep(LONGEST_WAIT);
            wake.wake();
        });
        let made = self.made.0.clone();
        std::thread::spawn(move || {
            // The windows of one Sonari ask for the same at once when a setting changes.
            static WRITING: Mutex<()> = Mutex::new(());
            let _one = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
            let places = Places::here();
            let ready = make(&places, wanted, private);
            let (wanted, lists) = (ready.wanted.clone(), ready.lists.clone());
            if private {
                know(&places, &wanted, &lists);
            }
            let _ = made.send(Made::Ready(Box::new(ready)));
            wake.wake();
            if !private {
                know(&places, &wanted, &lists);
                // What was stopped meanwhile is told now.
                wake.wake();
            }
        });
    }

    /// Has the lists renewed from now on, when anything is kept out. A private window leaves that
    /// to others.
    pub(super) fn look_after_lists(&mut self, wake: AppWakeHandle) {
        if self.looked_after || !self.wanted.as_ref().is_some_and(Wanted::on) {
            return;
        }
        self.looked_after = true;
        // One thread looks after them for every window there is.
        static WINDOWS: Mutex<Vec<(Sender<Made>, AppWakeHandle)>> = Mutex::new(Vec::new());
        static LOOKS: std::sync::Once = std::sync::Once::new();
        let windows = || WINDOWS.lock().unwrap_or_else(PoisonError::into_inner);
        windows().push((self.made.0.clone(), wake));
        LOOKS.call_once(|| {
            std::thread::spawn(move || {
                let lists = Places::here().lists();
                std::thread::sleep(FIRST_LOOK);
                loop {
                    if lists.renew(super::now_secs(), crate::web::download) {
                        while block_lists::left_alone() < ALONE {
                            std::thread::sleep(MINUTE);
                        }
                        lists.put_to_use();
                        // A window that closed hears nothing, and is forgotten.
                        windows().retain(|(made, wake)| made.send(Made::Renewed).is_ok_and(|()| {
                            wake.wake();
                            true
                        }));
                    }
                    std::thread::sleep(LOOK_AGAIN);
                }
            });
        });
    }

    /// Whether `wanted` is still what is asked for.
    pub(super) fn wants(&self, wanted: &Wanted) -> bool {
        self.wanted.as_ref() == Some(wanted)
    }

    /// The engine answered to `wanted`. Whether that is still what is asked for.
    pub(super) fn answered(&mut self, wanted: &Wanted) -> bool {
        let last = self.wants(wanted);
        if last {
            self.until = None;
        }
        last
    }

    /// Whether a new page is to wait before it goes anywhere: one on its way as the rules change
    /// may be cut, or never arrive, and it would meet what the rules are to stop.
    pub(super) fn holds_pages(&self) -> bool {
        self.until.is_some_and(|until| Instant::now() < until)
    }

    /// What was asked for last, once its files are there.
    pub(super) fn ready(&mut self, private: bool, wake: AppWakeHandle) -> Option<Ready> {
        let mut last = None;
        let mut renewed = false;
        for made in self.made.1.try_iter() {
            match made {
                Made::Ready(ready) => last = Some(*ready),
                Made::Renewed => renewed = true,
            }
        }
        if renewed && let Some(wanted) = self.wanted.take() {
            self.want(wanted, private, wake);
            return None;
        }
        last.filter(|last| self.wants(&last.wanted))
    }

    /// The engine would not take the extension made of renewed lists: back to those Sonari came
    /// with, when these were not.
    pub(super) fn refused(&mut self, wake: AppWakeHandle) {
        let lists = Places::here().lists();
        let Some(wanted) = self.wanted.clone().filter(|_| lists.any_renewed()) else {
            return;
        };
        lists.forget();
        self.wanted = None;
        self.want(wanted, false, wake);
    }
}

/// How long a page that was cut on its way waits to be asked for again. One that comes as a file is
/// said to be cut too, and the engine tells of the file a few milliseconds after that.
pub(super) const MAY_BE_A_FILE: Duration = Duration::from_millis(250);

/// For how long after a page was asked for again the same file may come to it twice.
const COMES_TWICE: Duration = Duration::from_secs(5);

/// The pages that were asked for as the rules changed. The engine drops what has not begun to
/// arrive then, and says the connection was: such a page is asked for again once the change is over.
#[derive(Debug, Default)]
pub(super) struct Upset {
    /// The changes the engine has not answered to, and when the last one began or ended.
    under_way: u32,
    changed: Option<Instant>,
    /// The pages asked for again since the change began, and those yet to be, with when each was cut.
    again: HashSet<u64>,
    due: Vec<(u64, String, Instant)>,
    /// The files that came to a page after it was asked for again, by it, with when that was.
    came: HashMap<u64, (Instant, HashSet<String>)>,
}

impl Upset {
    /// The engine is told to change the rules.
    pub(super) fn begins(&mut self) {
        self.under_way += 1;
        self.changed = Some(Instant::now());
        self.again.clear();
    }

    /// The engine changed them, or could not.
    pub(super) fn ends(&mut self) {
        self.under_way = self.under_way.saturating_sub(1);
        self.changed = Some(Instant::now());
    }

    /// Whether page `id`, whose way to `url` was cut, is to be asked for again: once for each change.
    pub(super) fn cut(&mut self, id: u64, url: String) -> bool {
        const SOON: Duration = Duration::from_secs(2);
        let ours = (self.under_way > 0 || self.changed.is_some_and(|at| at.elapsed() < SOON)) && self.again.insert(id);
        if ours {
            self.due.push((id, url, Instant::now()));
        }
        ours
    }

    /// Page `id` is on its way somewhere else, or came as a file. Whether it was to be asked for.
    pub(super) fn forget(&mut self, id: u64) -> bool {
        let before = self.due.len();
        self.due.retain(|(page, ..)| *page != id);
        self.due.len() < before
    }

    /// Whether file `url` comes to page `id` a second time only because the engine told of the first
    /// too late, when the page had been asked for again.
    pub(super) fn is_twice(&mut self, id: u64, url: &str, now: Instant) -> bool {
        self.came.get_mut(&id).is_some_and(|(asked, files)| now.duration_since(*asked) < COMES_TWICE && !files.insert(url.to_string()))
    }

    /// The pages to ask for at `now`, and where.
    pub(super) fn due(&mut self, now: Instant) -> Vec<(u64, String)> {
        if self.under_way > 0 {
            return Vec::new();
        }
        let (due, wait) = std::mem::take(&mut self.due).into_iter().partition(|(.., cut)| now.duration_since(*cut) >= MAY_BE_A_FILE);
        self.due = wait;
        self.came.retain(|_, (asked, _)| now.duration_since(*asked) < COMES_TWICE);
        self.came.extend(due.iter().map(|(id, ..)| (*id, (now, HashSet::new()))));
        due.into_iter().map(|(id, url, _): (u64, String, Instant)| (id, url)).collect()
    }
}

/// Where the files are kept.
#[derive(Clone, Debug)]
struct Places {
    /// The extension, as the engine reads it.
    extension: PathBuf,
    /// The renewed lists, and the tables.
    lists: PathBuf,
}

impl Places {
    /// Beside the pages' own data, which the engine keeps to itself.
    fn here() -> Self {
        let beside = super::web::data_folder();
        Self { extension: beside.with_file_name("SonariGuard"), lists: beside.with_file_name("SonariLists") }
    }

    fn lists(&self) -> Renewed {
        Renewed::at(self.lists.clone())
    }
}

/// What tells whose an address is, by the mark of the lists it was read from.
static KNOWN: Mutex<Option<(String, Arc<Trackers>)>> = Mutex::new(None);

fn known() -> Option<Arc<Trackers>> {
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(|(_, known)| known.clone())
}

fn know(places: &Places, wanted: &Wanted, mark: &str) {
    let there = KNOWN.lock().unwrap_or_else(PoisonError::into_inner).as_ref().is_some_and(|(theirs, _)| theirs == mark);
    if wanted.on() && !there {
        let read = places.lists().with(wanted, Trackers::read);
        *KNOWN.lock().unwrap_or_else(PoisonError::into_inner) = Some((mark.to_string(), Arc::new(read)));
    }
}

/// Makes what `wanted` needs, and is not there already.
fn make(places: &Places, wanted: Wanted, private: bool) -> Ready {
    let folder = places.extension.clone();
    let lists = places.lists();
    lists.drop_older();
    if lists.overdue(super::now_secs()) {
        lists.put_to_use();
    }
    let of_lists = [MANIFEST, SCRIPTS, LOOK].into_iter().fold(lists.sum(&wanted) ^ READERS, sum);
    let mark = format!("{of_lists:016x}");
    let whole = format!("{:016x}", wanted.sites.iter().fold(of_lists, |h, site| sum(h, site)));
    let off = Ready { folder: folder.clone(), mark: whole.clone(), written: true, wanted: wanted.clone(), table: None, lists: mark.clone() };
    if !wanted.on() {
        return off;
    }
    let sheets = || {
        let read = |name: &str| std::fs::read_to_string(folder.join(format!("{name}-{mark}.css"))).ok();
        Some((read("sheet")?, read("most")?))
    };
    let open = || Table::open(&places.lists, &mark, wanted.sites.clone(), if private { Some(sheets()?) } else { None });
    // The last file made of the lists: with it, all of them are there.
    let skipped = || std::fs::read_to_string(places.lists.join(format!("skipped-{mark}.json"))).ok();
    if skipped().is_none() && lists.with(&wanted, |lists| write_lists(places, &mark, lists)).is_err() {
        return Ready { written: false, ..off };
    }
    let kept = private || is_made_of(&folder, &whole);
    let written = kept || skipped().is_some_and(|skipped| write_extension(&folder, &mark, &skipped, &wanted.sites).is_ok());
    Ready { written, table: open(), ..off }
}

/// Writes the files `lists` make, named by their `mark`: the rules and the style sheets into the
/// extension's folder, and the table beside the lists.
fn write_lists(places: &Places, mark: &str, lists: &[shell_core::sonari::lists::List<'_>]) -> std::io::Result<()> {
    let looks = page_looks::read(lists);
    let named = |name: &str, end: &str| places.extension.join(format!("{name}-{mark}.{end}"));
    put(&named("rules", "json"), rules(lists).as_bytes())?;
    put(&named("sheet", "css"), looks.sheet.as_bytes())?;
    put(&named("most", "css"), looks.most.as_bytes())?;
    page_looks::write(&places.lists, mark, &looks)?;
    let skipped = json!({"quiet": looks.quiet, "picky": looks.picky}).to_string();
    put(&places.lists.join(format!("skipped-{mark}.json")), skipped.as_bytes())
}

/// Writes the rest of the extension: the sites it lets through, what requests are answered with,
/// and the manifest, last, that says what it is made of.
fn write_extension(folder: &Path, mark: &str, skipped: &str, sites: &[String]) -> std::io::Result<()> {
    put(&folder.join("sites.json"), exceptions(sites).as_bytes())?;
    for (name, bytes) in block_lists::telling_stand_ins() {
        put(&folder.join(STAND_IN_FOLDER).join(name), &bytes)?;
    }
    put(&folder.join("manifest.json"), manifest(mark, skipped, sites).to_string().as_bytes())
}

/// The extension's manifest: the rules, and the two style sheets with the sites they are not for.
fn manifest(mark: &str, skipped: &str, sites: &[String]) -> Value {
    let skipped: Value = serde_json::from_str(skipped).unwrap_or_default();
    let named = |part: &str| skipped[part].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>();
    // A name the engine cannot read, and it takes nothing of the extension.
    let plain = |name: &&String| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'));
    let sheet = |name: &str, parts: &[&str]| {
        let all: Vec<String> = parts.iter().flat_map(|part| named(part)).collect();
        let (open, whole): (Vec<&String>, Vec<&String>) = all.iter().partition(|site| site.ends_with(".*"));
        let through = sites.iter().filter(plain).flat_map(|site| [format!("*://{site}/*"), format!("*://www.{site}/*")]);
        let not_on: Vec<String> = whole.into_iter().filter(plain).map(|site| format!("*://*.{site}/*")).chain(through).collect();
        let not_like: Vec<String> = open
            .into_iter()
            .map(|site| site.trim_end_matches('*').to_string())
            .filter(|site| plain(&site))
            .flat_map(|site| [format!("*://{site}*"), format!("*://*.{site}*")])
            .collect();
        json!({
            "matches": ["http://*/*", "https://*/*"],
            "exclude_matches": not_on,
            "exclude_globs": not_like,
            "css": [format!("{name}-{mark}.css")],
            "run_at": "document_start",
        })
    };
    let mut all: Value = serde_json::from_str(MANIFEST).unwrap_or_default();
    all["declarative_net_request"]["rule_resources"][0]["path"] = format!("rules-{mark}.json").into();
    all["content_scripts"] = json!([sheet("sheet", &["quiet"]), sheet("most", &["quiet", "picky"])]);
    all
}

/// The file that says what the engine's profile `name` has: the first there was goes on with the one
/// it had.
fn mark_of(name: &str) -> String {
    match name.strip_prefix("mako-") {
        Some(id) if shell_core::sonari::profiles::is_id(id) => format!("installed-{id}.txt"),
        _ => MARK.to_string(),
    }
}

/// Whether every profile that has the extension in `folder` has it made of `mark`, and one does: then
/// so is the folder.
fn is_made_of(folder: &Path, mark: &str) -> bool {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let marks = files.filter(|file| file.file_name().to_str().is_some_and(|name| name.starts_with("installed") && name.ends_with(".txt")));
    let mut marks = marks.filter_map(|file| std::fs::read_to_string(file.path()).ok()).peekable();
    marks.peek().is_some() && marks.all(|text| text.trim().split_once(' ').is_some_and(|(_, theirs)| theirs == mark))
}

/// The name that the engine's `profile` has for the extension in `folder`, and the mark of what it
/// was made of there.
pub(super) fn installed(folder: &Path, profile: &str) -> Option<(String, String)> {
    let text = std::fs::read_to_string(folder.join(mark_of(profile))).ok()?;
    let (id, mark) = text.trim().split_once(' ')?;
    Some((id.to_string(), mark.to_string()))
}

/// The engine's `profile` has the extension of `ready` now, and calls it `id`.
pub(super) fn set_installed(ready: &Ready, profile: &str, id: &str) {
    set_installed_here(&Places::here(), ready, profile, id);
}

fn set_installed_here(places: &Places, ready: &Ready, profile: &str, id: &str) {
    super::write_atomically(&places.extension.join(mark_of(profile)), &format!("{id} {}", ready.mark));
    // What was made of other lists is not needed any more.
    let (places, mark) = (places.clone(), ready.lists.clone());
    std::thread::spawn(move || {
        block_lists::sweep(&places.extension, &mark, MINUTE);
        block_lists::sweep(&places.lists, &mark, MINUTE);
    });
}

/// Puts `bytes` in the file `path`, whole at any time: another window may be handing it to the
/// engine.
pub(super) fn put(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if std::fs::read(path).is_ok_and(|there| there == bytes) {
        return Ok(());
    }
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = path.with_extension(std::process::id().to_string());
    std::fs::write(&part, bytes)?;
    std::fs::rename(&part, path)
}

/// What a page was kept from.
#[derive(Clone, Debug, Default)]
pub(super) struct Heard(Rc<RefCell<Page>>);

#[derive(Debug, Default)]
struct Page {
    /// The trackers' hosts, each once.
    trackers: HashSet<String>,
    /// The addresses stopped before the lists were read.
    waiting: Vec<String>,
    /// When the last entry of the log was written, and up to when they are told again.
    last: f64,
    known: f64,
}

/// One thing a page was kept from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Blocked {
    /// Something of the tracker at this host, for the first time.
    Tracker(String),
    /// A request for an ad.
    Ad,
}

impl Heard {
    /// Another page begins.
    pub(super) fn clear(&self) {
        self.0.take();
    }

    /// What `url`, a request that was stopped, was. The lists also stop some that are neither a
    /// tracker's nor an ad's.
    pub(super) fn what(&self, url: &str) -> Option<Blocked> {
        /// A page that asks without end is not remembered without end.
        const MOST: usize = 2000;
        let Some(known) = known() else {
            let waiting = &mut self.0.borrow_mut().waiting;
            if waiting.len() < MOST {
                waiting.push(url.to_string());
            }
            return None;
        };
        let whose = known.whose(url)?;
        if whose.ad {
            return Some(Blocked::Ad);
        }
        let host = whose.host.to_ascii_lowercase();
        self.0.borrow_mut().trackers.insert(host.clone()).then_some(Blocked::Tracker(host))
    }

    /// What those stopped before the lists were read were, once they are.
    pub(super) fn late(&self) -> Vec<Blocked> {
        if self.0.borrow().waiting.is_empty() || known().is_none() {
            return Vec::new();
        }
        let waiting = std::mem::take(&mut self.0.borrow_mut().waiting);
        waiting.iter().filter_map(|url| self.what(url)).collect()
    }

    /// The log is about to be told again from its start: what was heard counts once.
    pub(super) fn again(&self) {
        let mut page = self.0.borrow_mut();
        page.known = page.last;
    }

    /// What the engine's log entry `json` says was stopped, when it says so.
    pub(super) fn stopped(&self, json: &str) -> Option<Blocked> {
        // Most entries are about something else.
        if !json.contains(STOPPED) {
            return None;
        }
        let entry: Value = serde_json::from_str(json).ok()?;
        let entry = entry.get("entry")?;
        entry.get("text")?.as_str().filter(|text| text.contains(STOPPED))?;
        if let Some(written) = entry.get("timestamp").and_then(Value::as_f64) {
            let mut page = self.0.borrow_mut();
            if written <= page.known {
                return None;
            }
            page.last = page.last.max(written);
        }
        let url = entry.get("url")?.as_str()?;
        // A stand-in tells what it stood in for.
        self.what(url.strip_prefix(TOLD_AT).unwrap_or(url))
    }
}

/// The session DevTools gave a frame, or took from it, in its event `json`.
pub(super) fn session(json: &str) -> Option<String> {
    let event: Value = serde_json::from_str(json).ok()?;
    Some(event.get("sessionId")?.as_str()?.to_string())
}

/// How the engine's log says an extension's rule stopped a request.
const STOPPED: &str = "ERR_BLOCKED_BY_CLIENT";

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str, url: &str) -> String {
        serde_json::json!({"entry": {"source": "network", "level": "error", "text": text, "url": url}}).to_string()
    }

    const TEXT: &str = "Failed to load resource: net::ERR_BLOCKED_BY_CLIENT";

    /// Everything kept out, but on `sites`.
    fn all(sites: &[&str]) -> Wanted {
        Wanted { trackers: true, ads: true, sites: sites.iter().map(ToString::to_string).collect() }
    }

    /// Places of a test's own, with nothing there.
    fn places(name: &str) -> Places {
        let folder = std::env::temp_dir().join(format!("sonari-guard-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        Places { extension: folder.join("extension"), lists: folder.join("lists") }
    }

    fn clear(places: &Places) {
        let _ = std::fs::remove_dir_all(places.lists.parent().unwrap());
    }

    /// Has the lists Sonari comes with read, once for all tests.
    fn know_all() -> Arc<Trackers> {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| know(&places("known"), &all(&[]), "shipped"));
        known().unwrap()
    }

    #[test]
    fn only_what_the_lists_know_is_told_and_a_tracker_once() {
        know_all();
        let heard = Heard::default();
        let url = "https://www.google-analytics.com/analytics.js";
        let tracker = Some(Blocked::Tracker("www.google-analytics.com".to_string()));
        assert_eq!(heard.stopped(&entry("Failed to load resource: net::ERR_NAME_NOT_RESOLVED", url)), None);
        assert_eq!(heard.stopped(&entry(TEXT, "https://cdn.example/app.js")), None, "another extension's doing");
        assert_eq!(heard.stopped(&entry("a page wrote this", "https://x.example/ERR_BLOCKED_BY_CLIENT")), None);
        assert_eq!(heard.stopped(&entry(TEXT, url)), tracker);
        assert_eq!(heard.stopped(&entry(TEXT, url)), None);
        heard.clear();
        assert_eq!(heard.stopped(&entry(TEXT, url)), tracker, "the next page meets it again");
        let ad = "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js";
        assert_eq!(heard.stopped(&entry(TEXT, ad)), Some(Blocked::Ad));
        assert_eq!(heard.stopped(&entry(TEXT, ad)), Some(Blocked::Ad), "each request counts");
    }

    #[test]
    fn a_log_told_again_counts_once() {
        know_all();
        let heard = Heard::default();
        let ad = "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js";
        let at = |time: f64| entry(TEXT, ad).replacen("\"entry\":{", &format!("\"entry\":{{\"timestamp\":{time},"), 1);
        assert_eq!((heard.stopped(&at(1000.5)), heard.stopped(&at(1001.0))), (Some(Blocked::Ad), Some(Blocked::Ad)));
        heard.again();
        assert_eq!((heard.stopped(&at(1000.5)), heard.stopped(&at(1001.0))), (None, None), "the same two");
        assert_eq!(heard.stopped(&at(1002.0)), Some(Blocked::Ad), "a new one");
    }

    #[test]
    fn a_stand_in_tells_what_it_stood_in_for() {
        know_all();
        let heard = Heard::default();
        let told = |url: &str| heard.stopped(&entry(TEXT, &format!("{TOLD_AT}{url}")));
        assert_eq!(told("https://www.google-analytics.com/analytics.js?a=b"), Some(Blocked::Tracker("www.google-analytics.com".to_string())));
        assert_eq!(told("https://cdn.example/app.js"), None, "a page cannot make up a tracker");
    }

    #[test]
    fn a_private_page_is_kept_from_the_same_unless_its_site_is_let_through() {
        know_all();
        let mut wanted = all(&[]);
        let (url, page) = ("https://www.google-analytics.com/a.js", "https://www.news.example/today");
        assert_eq!(wanted.stops(url, page, "image"), Some(Instead::Nothing));
        assert!(wanted.stops("https://www.news.example/a.js", page, "script").is_none());
        let stand_in = wanted.stops("https://www.googletagservices.com/tag/js/gpt.js", page, "script");
        assert_eq!(stand_in, Some(Instead::StandIn("googletagservices_gpt.js")));
        wanted.sites.push("news.example".to_string());
        assert!(wanted.stops(url, page, "script").is_none() && !wanted.stops_window("https://popads.net/x", page));
        assert!(wanted.stops(url, "https://other.example/", "script").is_some());
        assert!(!wanted.stops_window("https://www.bank.example/login", "https://other.example/"));
        let off = Wanted::default();
        assert!(off.stops(url, "https://other.example/", "script").is_none());
    }

    #[test]
    fn new_pages_wait_for_the_answer_to_the_last_wish_and_not_for_ever() {
        let (first, last) = (all(&[]), Wanted::default());
        let mut guard = Guard::default();
        assert!(!guard.holds_pages(), "nothing was asked for");
        guard.wanted = Some(last.clone());
        guard.until = Some(Instant::now() + LONGEST_WAIT);
        assert!(!guard.answered(&first) && guard.holds_pages(), "that was the wish before");
        assert!(guard.answered(&last) && !guard.holds_pages());
        guard.until = Some(Instant::now());
        assert!(!guard.holds_pages(), "the engine never answered");
    }

    #[test]
    fn a_page_cut_as_the_rules_change_is_asked_for_again_once() {
        let at = |n: u64| format!("https://{n}.example/");
        let mut upset = Upset::default();
        let soon = || Instant::now() + MAY_BE_A_FILE;
        assert!(!upset.cut(1, at(1)), "nothing changed: the site did it");
        upset.begins();
        assert!(upset.cut(1, at(1)));
        assert!(upset.due(soon()).is_empty(), "it would be cut again");
        upset.ends();
        assert!(upset.due(Instant::now()).is_empty(), "it may be a file");
        assert_eq!(upset.due(soon()), [(1, at(1))]);
        assert!(!upset.cut(1, at(1)), "never in a circle");
        assert!(upset.cut(2, at(2)), "heard of after the change");
        assert_eq!(upset.due(soon()), [(2, at(2))]);
        assert!(upset.due(soon()).is_empty());
        // One change after another: the last one counts.
        upset.begins();
        upset.begins();
        assert!(upset.cut(1, at(1)) && upset.cut(2, at(2)));
        upset.ends();
        assert!(upset.due(soon()).is_empty());
        assert!(upset.forget(2) && !upset.forget(2));
        upset.ends();
        assert_eq!(upset.due(soon()), [(1, at(1))], "the other came as a file, or went somewhere else");
        upset.changed = Instant::now().checked_sub(Duration::from_secs(3));
        assert!(!upset.cut(4, at(4)), "long after it is the site's doing");
    }

    #[test]
    fn a_file_told_of_late_comes_once() {
        let (file, now) = ("https://a.example/f.zip", Instant::now());
        let mut upset = Upset::default();
        assert!(!upset.is_twice(1, file, now) && !upset.is_twice(1, file, now), "nothing was asked for again");
        upset.begins();
        assert!(upset.cut(1, file.into()));
        upset.ends();
        let asked = now + MAY_BE_A_FILE * 2;
        assert_eq!(upset.due(asked).len(), 1);
        assert!(!upset.is_twice(1, file, asked), "the first, late, or the only one");
        assert!(!upset.is_twice(2, file, asked) && !upset.is_twice(1, "https://a.example/g.zip", asked));
        assert!(upset.is_twice(1, file, asked + Duration::from_secs(1)));
        assert!(!upset.is_twice(1, file, asked + COMES_TWICE), "asked for by the person");
    }

    #[test]
    fn a_frames_session_is_read_from_its_event() {
        assert_eq!(session(r#"{"sessionId":"A1","targetInfo":{"type":"iframe"}}"#).as_deref(), Some("A1"));
        assert_eq!(session("{}"), None);
    }

    #[test]
    fn what_the_engine_is_given_is_whole_and_made_once() {
        let places = places("whole");
        let ready = make(&places, all(&["news.example", "127.0.0.1:8080"]), false);
        assert!(ready.written && ready.table.is_some());
        let read = |name: &str| std::fs::read_to_string(places.extension.join(name)).unwrap_or_else(|_| panic!("no {name}"));
        let manifest: Value = serde_json::from_str(&read("manifest.json")).unwrap();
        for part in manifest["declarative_net_request"]["rule_resources"].as_array().unwrap() {
            assert!(read(part["path"].as_str().unwrap()).starts_with('['));
        }
        assert!(read("sites.json").contains("news.example"));
        for sheet in manifest["content_scripts"].as_array().unwrap() {
            assert!(read(sheet["css"][0].as_str().unwrap()).contains("{display:none!important}"));
            let not_on = sheet["exclude_matches"].as_array().unwrap();
            for site in ["*://news.example/*", "*://www.news.example/*", "*://127.0.0.1:8080/*"] {
                assert!(not_on.contains(&site.into()), "{site}");
            }
            // One it cannot read, and it takes nothing.
            let reads = |site: &str| site.is_ascii() && !site.contains(' ') && site.matches('*').count() <= 3 && site.ends_with("/*");
            assert!(not_on.iter().all(|site| reads(site.as_str().unwrap())));
        }
        for file in shell_core::sonari::trackers::stand_ins() {
            assert!(places.extension.join(STAND_IN_FOLDER).join(file).exists(), "{file}");
        }
        // The same again is there already; another site changes the extension and not the lists.
        set_installed_here(&places, &ready, "Default", "abcd");
        assert_eq!(installed(&places.extension, "Default"), Some(("abcd".to_string(), ready.mark.clone())));
        // Another profile has to be given it too, and has its own name for it.
        assert_eq!(installed(&places.extension, "mako-p1"), None);
        assert!(is_made_of(&places.extension, &ready.mark));
        std::fs::write(places.extension.join(mark_of("mako-p1")), "efgh older").unwrap();
        assert!(!is_made_of(&places.extension, &ready.mark), "one has it made of something else: it is written again");
        set_installed_here(&places, &ready, "mako-p1", "efgh");
        assert_eq!(installed(&places.extension, "mako-p1").unwrap().0, "efgh");
        assert_eq!(installed(&places.extension, "Default").unwrap().0, "abcd");
        let rules = std::fs::metadata(places.extension.join(format!("rules-{}.json", ready.lists))).unwrap().modified().unwrap();
        let other = make(&places, all(&[]), false);
        assert!(other.lists == ready.lists && other.mark != ready.mark && !read("sites.json").contains("news.example"));
        assert_eq!(std::fs::metadata(places.extension.join(format!("rules-{}.json", other.lists))).unwrap().modified().unwrap(), rules);
        // Without ads there are other lists.
        let fewer = make(&places, Wanted { ads: false, ..all(&[]) }, false);
        assert_ne!(fewer.lists, ready.lists);
        let off = make(&places, Wanted::default(), false);
        assert!(off.written && off.table.is_none() && !off.on());
        clear(&places);
    }

    #[test]
    fn a_private_window_leaves_the_extension_as_it_is() {
        let places = places("private");
        let ready = make(&places, all(&["secret.example"]), true);
        assert!(ready.written && ready.table.is_some());
        assert!(!places.extension.join("manifest.json").exists() && !places.extension.join("sites.json").exists());
        clear(&places);
    }

    /// `MAKO_SONARI_GUARD_DIR=<dir> cargo test -p platform-windows sonari_guard_written -- --ignored`
    #[test]
    #[ignore = "writes the extension, to try in an engine"]
    fn sonari_guard_written() {
        let folder = std::env::var_os("MAKO_SONARI_GUARD_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let places = Places { extension: folder.join("extension"), lists: folder.join("lists") };
        let started = Instant::now();
        assert!(make(&places, all(&[]), false).written);
        println!("made in {:?}", started.elapsed());
    }

    #[test]
    fn the_lists_make_rules_the_engine_has_room_for() {
        let of_all = |make: fn(&[shell_core::sonari::lists::List<'_>]) -> String| places("room").lists().with(&all(&[]), make);
        let all: Vec<Value> = serde_json::from_str(&of_all(rules)).unwrap();
        // The engine promises 30,000 to every extension.
        assert!(all.len() > 15_000 && all.len() < 30_000, "{}", all.len());
        let expressions = all.iter().filter(|r| r["condition"]["regexFilter"].is_string()).count();
        assert_eq!(expressions, 0, "the engine has little room for these");
        // One rule it cannot read, and it takes none.
        for rule in &all {
            let condition = rule["condition"].as_object().unwrap();
            let url = condition.get("urlFilter").map(|f| f.as_str().unwrap());
            assert!(url.is_none_or(|f| !f.is_empty() && f.is_ascii() && !f.starts_with("||*")), "{rule}");
            assert!(condition.values().all(|v| v.as_array().is_none_or(|names| !names.is_empty())), "{rule}");
        }
        let nowhere = |rule: &Value| {
            let names = rule["condition"]["requestDomains"].as_array();
            rule["action"]["type"] == "block" && names.is_some_and(|names| names.contains(&"stopped.sonari.invalid".into()))
        };
        assert!(all.iter().any(nowhere), "what a stand-in tells goes nowhere");
        let gone = |rule: &Value| rule["action"]["redirect"]["transform"]["queryTransform"]["removeParams"].as_array().cloned();
        let on_all: Vec<Value> = all.iter().filter(|rule| rule["condition"]["requestDomains"].is_null()).filter_map(gone).flatten().collect();
        assert!(["gclid", "fbclid", "utm_source"].iter().all(|mark| on_all.contains(&(*mark).into())), "marks on links are taken off");
    }

    #[test]
    fn the_list_knows_trackers_from_what_pages_need() {
        let known = know_all();
        let page = "https://www.news.example/today";
        for (url, kind) in [
            ("https://www.google-analytics.com/analytics.js", "script"),
            ("https://www.google-analytics.com/g/collect?v=2", "ping"),
            ("https://www.googletagmanager.com/gtag/js?id=G-1", "script"),
            ("https://connect.facebook.net/en_US/fbevents.js", "script"),
            ("https://www.facebook.com/tr/?id=1&ev=PageView", "image"),
            ("https://static.hotjar.com/c/hotjar-1.js", "script"),
            ("https://px.ads.linkedin.com/collect?v=2", "image"),
            ("https://stats.g.doubleclick.net/j/collect", "xmlhttprequest"),
        ] {
            assert!(known.stops(url, page, kind).is_some() && known.whose(url).is_some(), "{url}");
        }
        for (url, kind) in [
            ("https://cdn.jsdelivr.net/npm/vue@3/dist/vue.global.js", "script"),
            ("https://www.gstatic.com/recaptcha/releases/x/recaptcha__en.js", "script"),
            ("https://fonts.googleapis.com/css2?family=Inter", "stylesheet"),
            ("https://accounts.google.com/gsi/client", "script"),
            ("https://js.stripe.com/v3/", "script"),
            ("https://i.ytimg.com/vi/abc/hqdefault.jpg", "image"),
            ("https://challenges.cloudflare.com/turnstile/v0/api.js", "script"),
        ] {
            assert_eq!(known.stops(url, page, kind), None, "{url}");
        }
    }
}

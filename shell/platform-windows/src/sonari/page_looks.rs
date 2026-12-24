//! Gives each page what the lists say of its site: what to hide there, and the small scripts that
//! answer for the ads it waits for. A page gets only what is about it, before its own first
//! script runs; most get nothing.
//!
//! A page's own goes into it as it sets off. A frame of another site is a process of its own: the
//! engine has it wait as it is born, until it was given what is its.

use std::cell::{Cell, RefCell};
use std::fs::File;
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use shell_core::sonari::fedcm::site_host;
use shell_core::sonari::looks::{Looks, Scripts, has, script};
use shell_core::sonari::settings::site_key;
use webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2;
use windows_core_wv::HSTRING;

use super::block_lists::{LOOK, SCRIPTS};
use super::web::{devtools, frame_devtools};

/// What the lists change in pages, by site. Which site has what is in memory; what that is stays
/// in a file, of which a page's part is read.
#[derive(Debug)]
pub(super) struct Table {
    sites: Arc<str>,
    told: File,
    /// The style sheets for every page, where no extension gives them: in a private window.
    sheets: Option<(String, String)>,
    /// The sites that are let through.
    through: Vec<String>,
}

fn scripts() -> &'static Scripts<'static> {
    static READ: OnceLock<Scripts<'static>> = OnceLock::new();
    READ.get_or_init(|| Scripts::read(SCRIPTS))
}

/// What `lists` change in pages.
pub(super) fn read(lists: &[shell_core::sonari::lists::List<'_>]) -> Looks {
    shell_core::sonari::looks::read(lists, scripts())
}

fn file(folder: &Path, name: &str, mark: &str, end: &str) -> std::path::PathBuf {
    folder.join(format!("{name}-{mark}.{end}"))
}

/// Writes the table of `looks` into `folder`, by the `mark` of the lists it is from.
pub(super) fn write(folder: &Path, mark: &str, looks: &Looks) -> std::io::Result<()> {
    super::guard::put(&file(folder, "told", mark, "txt"), looks.told.as_bytes())?;
    super::guard::put(&file(folder, "sites", mark, "txt"), looks.sites.as_bytes())
}

/// The text of `path`, which is the same for every window and kept once.
fn sites_of(path: &Path) -> Option<Arc<str>> {
    static LAST: Mutex<Option<(PathBuf, Weak<str>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    let there = last.as_ref().filter(|(theirs, _)| theirs == path).and_then(|(_, sites)| sites.upgrade());
    if there.is_some() {
        return there;
    }
    let sites: Arc<str> = std::fs::read_to_string(path).ok()?.into();
    *last = Some((path.to_path_buf(), Arc::downgrade(&sites)));
    Some(sites)
}

impl Table {
    /// The table `write` left in `folder`; with the two `sheets` where nothing else gives them.
    pub(super) fn open(folder: &Path, mark: &str, through: Vec<String>, sheets: Option<(String, String)>) -> Option<Self> {
        let sites = sites_of(&file(folder, "sites", mark, "txt"))?;
        let told = File::open(file(folder, "told", mark, "txt")).ok()?;
        Some(Self { sites, told, sheets, through })
    }

    /// What pages of `host` are given.
    fn script(&self, host: &str) -> Option<String> {
        let has = has(&self.sites, host);
        let read = |(from, long): (usize, usize)| {
            let mut bytes = vec![0; long];
            let read = self.told.seek_read(&mut bytes, from as u64).ok()?;
            (read == long).then(|| String::from_utf8(bytes).ok())?
        };
        let mut told: Vec<String> = has.places.into_iter().filter_map(read).collect();
        if let Some((sheet, most)) = &self.sheets {
            told.extend(has.sheet.then(|| sheet.clone()));
            told.extend(has.most.then(|| most.clone()));
        }
        script(host, &told, scripts(), LOOK)
    }

    /// The host of `url`, when it is a site's and not one that is let through.
    fn host(&self, url: &str) -> Option<String> {
        let key = site_key(url).filter(|key| !self.through.contains(key))?;
        // The table names hosts as the page itself does, `www.` and all, and without a port.
        let rest = url.split_once("://")?.1;
        let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
        let host = host.rsplit_once(':').map_or(host, |(host, _)| host);
        (!key.is_empty() && !host.is_empty()).then(|| host.to_ascii_lowercase())
    }
}

/// A script the engine runs in each document a page makes, until it is taken back.
#[derive(Debug, Default)]
pub(super) struct Given {
    host: String,
    /// The engine's name for it, once it said so.
    id: RefCell<Option<String>>,
    taken_back: Cell<bool>,
}

pub(super) fn give(view: &ICoreWebView2, host: String, js: &str) -> Rc<Given> {
    let given = Rc::new(Given { host, ..Given::default() });
    let (ours, again) = (given.clone(), view.clone());
    let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, id| {
        ours.id.replace(Some(id));
        if ours.taken_back.get() {
            take_back(&again, &ours);
        }
        Ok(())
    }));
    // SAFETY: A script for this thread's page.
    let _ = unsafe { view.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(js), &handler) };
    given
}

pub(super) fn take_back(view: &ICoreWebView2, given: &Given) {
    given.taken_back.set(true);
    if let Some(id) = given.id.take() {
        // SAFETY: One this thread's page was given.
        let _ = unsafe { view.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id)) };
    }
}

/// What one page and its frames were given.
#[derive(Debug, Default)]
struct State {
    /// The table it was from: another one, and all is given anew.
    table: Option<Rc<Table>>,
    /// The page's host; none when nothing is done there.
    host: Option<String>,
    scripts: Vec<Rc<Given>>,
    /// What the frames of other sites have, by their host.
    frames: Vec<(String, String)>,
    /// DevTools' names for the frames that are there.
    sessions: Vec<String>,
}

/// The table the pages of a window are given their part of.
pub(super) type Shared = Rc<RefCell<Option<Rc<Table>>>>;

/// What the pages of a window say the browser is, as the parameters of DevTools'
/// `Emulation.setUserAgentOverride`; none where the engine speaks for itself.
pub(super) type Says = Rc<RefCell<Option<Rc<str>>>>;

/// Has a page, or the frame `session` of it, say that the browser is what `says` has. Said to the
/// page alone it does not reach its frames of other sites: a check for robots that runs in one, as
/// Cloudflare's does, met Chrome in the page and another browser in the frame.
pub(super) fn say(view: &ICoreWebView2, session: Option<&str>, says: Option<&str>) {
    // An empty one takes back what was said before.
    let says = says.unwrap_or(r#"{"userAgent":""}"#);
    match session {
        Some(session) => frame_devtools(view, session, "Emulation.setUserAgentOverride", says, || {}),
        None => devtools(view, "Emulation.setUserAgentOverride", says, || {}),
    }
}

/// The engine's own way to darken a page that has no dark look, or a frame in it. Told nothing, it
/// takes back what was said before.
fn darken(view: &ICoreWebView2, session: Option<&str>, on: bool) {
    let says = if on { r#"{"enabled":true}"# } else { "{}" };
    match session {
        Some(session) => frame_devtools(view, session, "Emulation.setAutoDarkModeOverride", says, || {}),
        None => devtools(view, "Emulation.setAutoDarkModeOverride", says, || {}),
    }
}

/// Gives one page and its frames their part.
#[derive(Clone, Debug)]
pub(super) struct Giver {
    /// Of the window the page is in.
    table: Rc<RefCell<Shared>>,
    says: Rc<RefCell<Says>>,
    state: Rc<RefCell<State>>,
    /// Its light pages are darkened.
    dark: Rc<Cell<bool>>,
}

impl Giver {
    pub(super) fn new(table: Shared, says: Says) -> Self {
        Self { table: Rc::new(RefCell::new(table)), says: Rc::new(RefCell::new(says)), state: Rc::default(), dark: Rc::default() }
    }

    /// The page sets off for `url`.
    pub(super) fn sets_off(&self, view: &ICoreWebView2, url: &str) {
        let state = &mut *self.state.borrow_mut();
        let table = self.table.borrow().borrow().clone();
        let same = match (&state.table, &table) {
            (Some(old), Some(new)) => Rc::ptr_eq(old, new),
            (old, new) => old.is_none() && new.is_none(),
        };
        if !same {
            for given in state.scripts.drain(..) {
                take_back(view, &given);
            }
            state.frames.clear();
            state.table = table;
        }
        state.host = state.table.as_ref().and_then(|table| table.host(url));
        if let Some(host) = state.host.clone() {
            state.give(view, host);
        }
    }

    /// Whether there is anything to give a frame, which it has to wait for.
    pub(super) fn has_any(&self) -> bool {
        self.table.borrow().borrow().is_some() || self.says().is_some()
    }

    /// Has what is light in the page, and in its frames, darkened from now on, or left as it is.
    pub(super) fn darken(&self, view: &ICoreWebView2, on: bool) {
        if self.dark.replace(on) == on {
            return;
        }
        darken(view, None, on);
        for session in &self.state.borrow().sessions {
            darken(view, Some(session), on);
        }
    }

    fn says(&self) -> Option<Rc<str>> {
        self.says.borrow().borrow().clone()
    }

    /// What the pages say the browser is changed: the frames that are there say it too.
    pub(super) fn says_changed(&self, view: &ICoreWebView2) {
        let says = self.says();
        for session in &self.state.borrow().sessions {
            say(view, Some(session), says.as_deref());
        }
    }

    /// The page goes to another window, which has `table` and `says`.
    pub(super) fn moves_to(&self, view: &ICoreWebView2, table: Shared, says: Says) {
        self.table.replace(table);
        self.says.replace(says);
        self.table_changed(view);
    }

    /// The table is another one. What the page was given goes now: taken back only as the page loads
    /// again, it would run there once more.
    pub(super) fn table_changed(&self, view: &ICoreWebView2) {
        // SAFETY: Reads this thread's page.
        let url = super::web::read(|out| unsafe { view.Source(out) });
        self.sets_off(view, &url);
    }

    /// The page is there: what the one before had goes.
    pub(super) fn begins(&self, view: &ICoreWebView2) {
        let state = &mut *self.state.borrow_mut();
        let host = state.host.as_deref();
        state.scripts.retain(|given| {
            let stays = Some(given.host.as_str()) == host;
            if !stays {
                take_back(view, given);
            }
            stays
        });
        state.frames.clear();
    }

    /// A frame of the page sets off for `url`.
    pub(super) fn frame_sets_off(&self, view: &ICoreWebView2, url: &str) {
        let state = &mut *self.state.borrow_mut();
        let (Some(table), Some(page)) = (state.table.clone(), state.host.clone()) else {
            return;
        };
        let Some(host) = table.host(url) else {
            return;
        };
        if site_host(&host) == site_host(&page) {
            // It is in the page's own process, where the page's scripts run too.
            state.give(view, host);
        } else if !state.frames.iter().any(|(theirs, _)| *theirs == host)
            && let Some(js) = table.script(&host)
        {
            for session in &state.sessions {
                give_frame(view, session, &js);
            }
            state.frames.push((host, js));
        }
    }

    /// A worker is born, and waits: it only says what the page does.
    pub(super) fn worker_born(&self, view: &ICoreWebView2, session: &str) {
        if let Some(says) = self.says() {
            say(view, Some(session), Some(&says));
        }
    }

    /// The frame DevTools calls `session` is born, and waits: it is given its part.
    pub(super) fn frame_born(&self, view: &ICoreWebView2, session: &str) {
        if let Some(says) = self.says() {
            say(view, Some(session), Some(&says));
        }
        if self.dark.get() {
            darken(view, Some(session), true);
        }
        let state = &mut *self.state.borrow_mut();
        state.sessions.push(session.to_string());
        for (_, js) in &state.frames {
            give_frame(view, session, js);
        }
    }

    /// DevTools' names for the frames of other sites that are there.
    pub(super) fn sessions(&self) -> Vec<String> {
        self.state.borrow().sessions.clone()
    }

    pub(super) fn frame_gone(&self, session: &str) {
        self.state.borrow_mut().sessions.retain(|theirs| theirs != session);
    }
}

impl State {
    fn give(&mut self, view: &ICoreWebView2, host: String) {
        if !self.scripts.iter().any(|given| given.host == host)
            && let Some(js) = self.table.as_ref().and_then(|table| table.script(&host))
        {
            self.scripts.push(give(view, host, &js));
        }
    }
}

fn give_frame(view: &ICoreWebView2, session: &str, js: &str) {
    frame_devtools(view, session, "Page.enable", "{}", || {});
    let what = serde_json::json!({"source": js}).to_string();
    frame_devtools(view, session, "Page.addScriptToEvaluateOnNewDocument", &what, || {});
}

/// What `Target.attachedToTarget` tells of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Born {
    /// A frame of another site.
    Frame,
    Worker,
    /// What Sonari has nothing for: a service worker, a sound's worklet.
    Other,
}

/// What the event `json` tells of.
pub(super) fn born(json: &str) -> Born {
    let event: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    match event["targetInfo"]["type"].as_str() {
        Some("iframe") => Born::Frame,
        Some("worker") => Born::Worker,
        _ => Born::Other,
    }
}

/// Has what is born in the page told of, and, when `held`, wait until [`let_go`] or [`let_pass`].
pub(super) fn hear_born(view: &ICoreWebView2, held: bool) {
    devtools(view, "Target.setAutoAttach", &all_born(held), || {});
}

/// Lets the frame or worker `session` go on, and has those inside it told of too.
pub(super) fn let_go(view: &ICoreWebView2, session: &str, held: bool) {
    frame_devtools(view, session, "Target.setAutoAttach", &all_born(held), || {});
    frame_devtools(view, session, "Runtime.runIfWaitingForDebugger", "{}", || {});
}

/// Lets `session`, which `parent` told of, go on, and leaves it: a service worker never rests while
/// DevTools holds on to it. Left before it answered, it would wait for ever. The page itself is the
/// parent with no name.
pub(super) fn let_pass(view: &ICoreWebView2, parent: &str, session: &str) {
    let (page, parent) = (view.clone(), parent.to_string());
    let leave = serde_json::json!({"sessionId": session}).to_string();
    frame_devtools(view, session, "Runtime.runIfWaitingForDebugger", "{}", move || {
        frame_devtools(&page, &parent, "Target.detachFromTarget", &leave, || {});
    });
}

/// All are asked for. The engine has every kind wait, whether it is to tell of it or not, and one
/// it does not tell of is never let go: what the page wanted of it never comes.
fn all_born(held: bool) -> String {
    serde_json::json!({"autoAttach": true, "waitForDebuggerOnStart": held, "flatten": true}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::lists::List;

    fn table(text: &str, through: &[&str], sheets: bool) -> Table {
        let folder = std::env::temp_dir().join(format!("sonari-looks-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&folder).unwrap();
        let looks = read(&[List { text, trusted: true, ads: true }]);
        write(&folder, "m", &looks).unwrap();
        let through = through.iter().map(ToString::to_string).collect();
        let table = Table::open(&folder, "m", through, sheets.then(|| (looks.sheet.clone(), looks.most.clone()))).unwrap();
        // It reads on from a file that newer lists took the place of.
        let _ = std::fs::remove_dir_all(&folder);
        table
    }

    #[test]
    fn a_page_is_given_what_its_site_has() {
        let table = table("shop.example##.bánner\nshop.example##+js(set-constant, ads, true)\n##.everywhere\n", &[], false);
        let js = table.script("www.shop.example").unwrap();
        assert!(js.contains(".bánner{display:none!important}") && js.contains("function setConstant") && js.contains("\"ads\", \"true\""));
        assert!(!js.contains(".everywhere"), "the extension's sheet has it");
        assert_eq!(table.script("other.example"), None);
    }

    #[test]
    fn a_private_page_is_given_the_sheets_too() {
        let table = table("##.a\n##.b\nshop.example#@#.b\n@@||quiet.example^$generichide\n", &[], true);
        let js = table.script("other.example").unwrap();
        assert!(js.contains(".a{") && js.contains(".b{"));
        assert!(!table.script("shop.example").unwrap().contains(".b{"));
        assert_eq!(table.script("quiet.example"), None);
    }

    /// With only the frames asked for, no page's workers, service workers or worklets ever ran
    /// while ads were blocked.
    #[test]
    fn all_that_waits_is_told_of() {
        let asked: serde_json::Value = serde_json::from_str(&all_born(true)).unwrap();
        assert_eq!(asked["waitForDebuggerOnStart"], true);
        assert!(asked.get("filter").is_none(), "one left out would wait for ever");
        let told = |kind: &str| born(&serde_json::json!({"sessionId": "A", "targetInfo": {"type": kind}}).to_string());
        assert_eq!((told("iframe"), told("worker")), (Born::Frame, Born::Worker));
        assert!(["service_worker", "worklet", "page", ""].into_iter().all(|kind| told(kind) == Born::Other));
        assert_eq!(born("{}"), Born::Other);
    }

    #[test]
    fn a_site_let_through_has_nothing() {
        let table = table("shop.example##.x\n", &["shop.example"], false);
        assert_eq!(table.host("https://www.shop.example/cart"), None);
        assert_eq!(table.host("https://user@blog.Shop.example:8443/a@b"), Some("blog.shop.example".to_string()));
        assert_eq!(table.host("about:blank"), None);
        assert_eq!(table.host("edge://settings"), None);
    }

    #[test]
    fn every_script_the_lists_call_is_there() {
        // What a page is given stands on its own: each function it needs comes along.
        let table = table("a.example##+js(set-cookie, a, 1)\na.example##+js(json-prune, ads)\na.example##+js(no-xhr-if, ads)\n", &[], false);
        let js = table.script("a.example").unwrap();
        for name in ["function setCookie(", "function safeSelf(", "function jsonPrune(", "function preventXhr("] {
            assert!(js.contains(name), "{name}");
        }
        assert!(js.is_ascii());
    }
}

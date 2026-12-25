//! The Web Inspector: WebKit's own, the one Safari shows, in a page of its own by the page it
//! looks at.
//!
//! Its interface talks WebKit's protocol. What turns that into this engine's DevTools methods runs
//! with it, in its page (`adapter/`); this side only carries what it asks to the page inspected,
//! and the answers back, over WebView2's own interface. No port is opened and nothing leaves the
//! computer.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use shell_core::i18n::Language;
use shell_core::sonari::inspector::{InspectorPlace, InspectorSide};
use shell_core::sonari::settings::ThemeChoice;
use shell_ports::FontFaceSlot;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, NavigationStartingEventHandler, WebResourceRequestedEventHandler};
use windows_core_wv::{HSTRING, Interface};

use super::web::{MenuTarget, Page, PageMenuItem, ask_frame_devtools, on_devtools};
use super::{guard, image, picture};
use crate::app_window::WinModifiers;

pub(super) mod apart;
pub(super) mod app;

/// Where its interface is: a name no server can have, answered from this program.
pub(super) const ORIGIN: &str = "https://inspector.invalid/";
/// Its page, there.
pub(super) const PAGE: &str = "https://inspector.invalid/Main.html";
/// The engine's profile its pages are of: no extension of the user's runs in them, and what they
/// keep (the inspector's own settings) is apart from what sites do.
pub(super) const PROFILE: &str = "WebInspector";
/// The interface, packed.
static UI: &[u8] = include_bytes!("ui.zip");

/// Whether the settings have it on. The pages' keys go by this, and they reach no window.
static IS_ON: AtomicBool = AtomicBool::new(false);

pub(super) fn turn(on: bool) {
    IS_ON.store(on, Ordering::Relaxed);
}

pub(super) fn is_on() -> bool {
    IS_ON.load(Ordering::Relaxed)
}

/// What tells the page of an inspector from that of a tab, in its number.
const MARK: u64 = 1 << 61;

/// The number of the page the inspector of tab `id` is in.
pub(super) fn page_of(id: u64) -> u64 {
    id | MARK
}

/// The tab that the inspector in page `id` is about, when there is one in it.
pub(super) fn tab_of(id: u64) -> Option<u64> {
    (id >> 61 == 1).then_some(id & !MARK)
}

/// What it is opened to show, besides itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Show {
    /// The element at this point of the page, in pixels.
    Element(i32, i32),
    Console,
    /// The next element clicked in the page.
    Pick,
    Resources,
    /// A recording of the Timelines, begun or ended.
    Record,
}

impl Show {
    pub(super) fn json(self) -> Value {
        match self {
            Self::Element(x, y) => serde_json::json!({"host": true, "at": [x, y]}),
            Self::Console => serde_json::json!({"host": true, "show": "console"}),
            Self::Pick => serde_json::json!({"host": true, "show": "pick"}),
            Self::Resources => serde_json::json!({"host": true, "show": "resources"}),
            Self::Record => serde_json::json!({"host": true, "show": "record"}),
        }
    }
}

/// A row of a menu it asks for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Row {
    Item { id: i64, label: String, enabled: bool, checked: bool },
    Menu { label: String, enabled: bool, rows: Vec<Row> },
    Line,
}

impl Row {
    fn read(row: &Value) -> Option<Self> {
        let label = || row["label"].as_str().unwrap_or_default().to_string();
        let enabled = row["enabled"].as_bool().unwrap_or(true);
        match row["type"].as_str()? {
            "separator" => Some(Self::Line),
            "subMenu" => Some(Self::Menu { label: label(), enabled, rows: Self::all(&row["subItems"]) }),
            _ => Some(Self::Item { id: row["id"].as_i64()?, label: label(), enabled, checked: row["checked"].as_bool().unwrap_or(false) }),
        }
    }

    pub(super) fn all(rows: &Value) -> Vec<Self> {
        rows.as_array().map(|rows| rows.iter().filter_map(Self::read).collect()).unwrap_or_default()
    }
}

/// A file it has the user keep.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct File {
    /// What it calls it, for the next time it is kept.
    pub url: String,
    pub name: String,
    pub bytes: Vec<u8>,
    /// Asked where it goes, even if it was kept before.
    pub anew: bool,
}

/// What an inspector asks of the window its page is in.
#[derive(Debug)]
pub(super) enum Ask {
    /// A menu, at this point of its page, in pixels.
    Menu { rows: Vec<Row>, at: (f64, f64) },
    /// A list of a field of its own, as [`select.js`] says it.
    ///
    /// [`select.js`]: super::web
    List(Value),
    /// The engine's menu of one of its fields.
    Field { request: u64, items: Vec<PageMenuItem>, target: Box<MenuTarget> },
    Key { vk: u16, mods: WinModifiers },
    Copy(String),
    Open(String),
    Save(File),
    /// It was put or sized otherwise: the next one opens so.
    Placed(InspectorPlace),
    /// The page inspected comes before all: an element is to be picked in it, or was.
    Front { page: bool },
}

/// What the inspector says to Sonari, besides what it asks of the page.
#[derive(Debug)]
pub(super) enum Said {
    /// Its interface is there.
    Loaded,
    /// Its close button.
    Close,
    Dock(InspectorSide),
    /// Its edge was dragged: the size it wants, in CSS pixels.
    Size(i32),
    Zoom(f64),
    Look(ThemeChoice),
    Title(String),
    /// Its window is dragged by its own bar.
    Drag,
    /// Whether its Timelines are recording.
    Recording(bool),
    Ask(Ask),
}

type Heard = Rc<RefCell<HashMap<String, ICoreWebView2DevToolsProtocolEventReceiver>>>;

/// The name of a method, or a domain, of the DevTools protocol.
const fn devtools(name: &'static str) -> &'static str {
    name
}

/// Tells it in every frame there is: `Mako.easel` and what turns styles off each listen for their own name.
const LEAVE: &str = r#"{"silent":true,"expression":"(function leave(w){for(const n of ['mako-styles','mako-easel'])try{w.dispatchEvent(new Event(n))}catch{}for(let i=0;i<w.length;++i)try{leave(w[i])}catch{}})(window)"}"#;

/// What the inspector may have set in a page that no `disable` undoes, and what does.
const UNDOES: [(&str, &str, &str); 9] = [
    (devtools("Emulation.setUserAgentOverride"), devtools("Emulation.setUserAgentOverride"), "{\"userAgent\":\"\"}"),
    (devtools("Emulation.setEmulatedMedia"), devtools("Emulation.setEmulatedMedia"), "{\"media\":\"\",\"features\":[]}"),
    (devtools("Emulation.setScriptExecutionDisabled"), devtools("Emulation.setScriptExecutionDisabled"), "{\"value\":false}"),
    (devtools("Emulation.setTouchEmulationEnabled"), devtools("Emulation.setTouchEmulationEnabled"), "{\"enabled\":false}"),
    (devtools("Page.setBypassCSP"), devtools("Page.setBypassCSP"), "{\"enabled\":false}"),
    // Closed in the middle of a recording.
    (devtools("Tracing.start"), devtools("Tracing.end"), "{}"),
    (devtools("Page.startScreencast"), devtools("Page.stopScreencast"), "{}"),
    // Who the interface left standing in the page is told to go, and undoes what is theirs.
    (devtools("Page.addScriptToEvaluateOnNewDocument"), devtools("Runtime.evaluate"), devtools(LEAVE)),
    (devtools("Target.setAutoAttach"), "", ""),
];

/// The inspector of one page.
pub(super) struct Inspector {
    pub(super) side: InspectorSide,
    /// Whether it can be seen: its interface is there.
    pub(super) ready: bool,
    /// What it shows once it is.
    pub(super) then: Option<Show>,
    /// The page it is in, once made.
    pub(super) page: Option<Page>,
    /// The window it is in, when it is in one of its own.
    pub(super) window: Option<apart::Apart>,
    /// Light or dark, as its own settings say.
    pub(super) theme: ThemeChoice,
    /// What its window is called.
    pub(super) title: String,
    /// It was sized since that was last remembered.
    pub(super) sized: bool,
    /// Its Timelines are recording.
    pub(super) recording: bool,
    /// What the page's events reach it by. Let go, they stop.
    heard: Heard,
    /// The DevTools domains it turned on, with the frame each is of, to be turned off with it.
    on: RefCell<Vec<(String, String)>>,
    /// Which of [`UNDOES`] it called.
    set: RefCell<Vec<usize>>,
}

impl Inspector {
    pub(super) fn new(side: InspectorSide, then: Option<Show>) -> Self {
        Self {
            side,
            ready: false,
            then,
            page: None,
            window: None,
            theme: ThemeChoice::Device,
            title: String::new(),
            sized: false,
            recording: false,
            heard: Heard::default(),
            on: RefCell::default(),
            set: RefCell::default(),
        }
    }

    /// Whether it is by its page, in the same window.
    pub(super) fn is_docked(&self) -> bool {
        self.side != InspectorSide::Window
    }

    /// What the inspector's page `ui` said about `page`: carried to it, or for Sonari. `log` is
    /// what Sonari itself hears the page's log by.
    pub(super) fn hear(&self, message: &str, ui: &ICoreWebView2, page: &ICoreWebView2, log: &guard::Heard) -> Option<Said> {
        let asked: Value = serde_json::from_str(message).ok()?;
        if let Some(event) = asked["listen"].as_str() {
            if !self.heard.borrow().contains_key(event) {
                let (name, back) = (serde_json::json!(event), ui.clone());
                let receiver = on_devtools(page, event, move |params, session| {
                    post(&back, &format!("{{\"event\":{name},\"session\":{},\"params\":{params}}}", serde_json::json!(session)));
                })?;
                self.heard.borrow_mut().insert(event.to_string(), receiver);
            }
            return None;
        }
        if let Some(id) = asked["cdp"].as_i64() {
            let (session, method) = (asked["session"].as_str().unwrap_or_default(), asked["method"].as_str().unwrap_or_default());
            self.count(session, method);
            if method == devtools("Log.enable") {
                // Sonari hears the log already, and one that is on says nothing of what is in it.
                log.again();
                ask_frame_devtools(page, session, "Log.disable", "{}", |_| ());
            }
            ask(page, ui.clone(), id, &asked);
            return None;
        }
        said(asked)
    }

    /// Keeps count of what `method`, asked of frame `session`, turns on or off.
    fn count(&self, session: &str, method: &str) {
        if let Some(n) = UNDOES.iter().position(|(sets, ..)| *sets == method) {
            let mut set = self.set.borrow_mut();
            if !set.contains(&n) {
                set.push(n);
            }
        }
        // The log is Sonari's too: it stays on.
        let Some((domain, does)) = method.split_once('.').filter(|(domain, _)| *domain != devtools("Log")) else {
            return;
        };
        let (mut on, one) = (self.on.borrow_mut(), (session.to_string(), domain.to_string()));
        match does {
            "enable" if !on.contains(&one) => on.push(one),
            "disable" => on.retain(|other| *other != one),
            _ => {}
        }
    }

    /// Turns off in `page` all it turned on: the page is as it was before, what was marked on it
    /// included, and the next inspector is told of everything again.
    pub(super) fn let_go(self, page: &ICoreWebView2) {
        self.heard.borrow_mut().clear();
        for (_, undoes, params) in self.set.take().into_iter().map(|n| UNDOES[n]).filter(|(_, undoes, _)| !undoes.is_empty()) {
            ask_frame_devtools(page, "", undoes, params, |_| ());
        }
        for (session, domain) in self.on.take().into_iter().rev() {
            ask_frame_devtools(page, &session, &format!("{domain}.disable"), "{}", |_| ());
        }
    }
}

/// What `asked`, a message of the interface's that is about no DevTools method, means.
fn said(asked: Value) -> Option<Said> {
    let text = |name: &str| asked[name].as_str().map(str::to_string);
    if asked["sonari"] == "sel" {
        return Some(Said::Ask(Ask::List(asked)));
    }
    if asked["loaded"] == true {
        return Some(Said::Loaded);
    }
    if asked["close"] == true {
        return Some(Said::Close);
    }
    if asked["drag"] == true {
        return Some(Said::Drag);
    }
    if let Some(on) = asked["recording"].as_bool() {
        return Some(Said::Recording(on));
    }
    if let Some(rows) = asked.get("menu") {
        let at = |n: usize| asked["at"][n].as_f64().unwrap_or(0.0);
        return Some(Said::Ask(Ask::Menu { rows: Row::all(rows), at: (at(0), at(1)) }));
    }
    if let Some(size) = asked["size"].as_f64() {
        return Some(Said::Size(size as i32));
    }
    if let Some(zoom) = asked["zoom"].as_f64() {
        return Some(Said::Zoom(zoom));
    }
    if let Some(side) = asked["dock"].as_str() {
        return InspectorSide::from_name(side).map(Said::Dock);
    }
    if let Some(look) = asked["look"].as_str() {
        return Some(Said::Look(match look {
            "light" => ThemeChoice::Light,
            "dark" => ThemeChoice::Dark,
            _ => ThemeChoice::Device,
        }));
    }
    if let Some(page) = asked["front"].as_str() {
        return Some(Said::Ask(Ask::Front { page: page == "page" }));
    }
    if let Some(title) = text("title") {
        return Some(Said::Title(title));
    }
    if let Some(copy) = text("copy") {
        return Some(Said::Ask(Ask::Copy(copy)));
    }
    if let Some(url) = text("open") {
        return Some(Said::Ask(Ask::Open(url)));
    }
    let file = &asked["save"];
    let content = file["content"].as_str()?;
    let bytes = if file["base64"] == true { picture::unbase64(content)? } else { content.as_bytes().to_vec() };
    let url = file["url"].as_str()?.to_string();
    Some(Said::Ask(Ask::Save(File { name: file_name(&url), url, bytes, anew: asked["as"] == true })))
}

/// The name of the file at `url`, `web-inspector:///` and the name, escaped.
fn file_name(url: &str) -> String {
    let last = url.rsplit('/').next().unwrap_or_default();
    let mut bytes = Vec::with_capacity(last.len());
    let mut rest = last.as_bytes();
    while let [first, more @ ..] = rest {
        let escaped = (*first == b'%').then(|| more.get(..2)).flatten().and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        bytes.push(escaped.unwrap_or(*first));
        rest = if escaped.is_some() { &more[2..] } else { more };
    }
    // What Windows takes in no name, a path least of all.
    let name: String = String::from_utf8_lossy(&bytes).chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '-' } else { c }).collect();
    name.trim_matches([' ', '.']).to_string()
}

/// Runs what the inspector asked on `page`, and answers it on `ui` by its number `id`.
fn ask(page: &ICoreWebView2, ui: ICoreWebView2, id: i64, asked: &serde_json::Value) {
    let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
        let or = |json: String, empty: &str| if json.is_empty() { empty.to_string() } else { json };
        post(&ui, &match result {
            Ok(()) => format!("{{\"cdp\":{id},\"result\":{}}}", or(json, "{}")),
            Err(error) => format!("{{\"cdp\":{id},\"error\":{},\"detail\":{}}}", serde_json::json!(error.message()), or(json, "null")),
        });
        Ok(())
    }));
    let (method, params) = (HSTRING::from(asked["method"].as_str().unwrap_or_default()), HSTRING::from(asked["params"].to_string()));
    let session = asked["session"].as_str().unwrap_or_default();
    // SAFETY: A DevTools method on this thread's page, or on a frame of it.
    let _ = unsafe {
        if session.is_empty() {
            page.CallDevToolsProtocolMethod(&method, &params, &done)
        } else {
            page.cast::<ICoreWebView2_11>().and_then(|page| page.CallDevToolsProtocolMethodForSession(&HSTRING::from(session), &method, &params, &done))
        }
    };
}

/// Tells the inspector's page `json`.
pub(super) fn post(ui: &ICoreWebView2, json: &str) {
    // SAFETY: A message to this thread's page.
    let _ = unsafe { ui.PostWebMessageAsJson(&HSTRING::from(json)) };
}

/// What kind of file `name` is, for the engine.
fn kind(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ttf" => "font/ttf",
        _ => "application/octet-stream",
    }
}

/// The interface's file at `url`; its words are those of `lang`.
fn file(url: &str, lang: Language) -> Option<(Vec<u8>, &'static str)> {
    let name = match url.strip_prefix(ORIGIN)?.split(['?', '#']).next()? {
        "words.js" => &format!("Words/{}.js", lang.code()),
        name => name,
    };
    // Mako's typeface, which the program has anyway.
    if let Some(face) = name.strip_prefix("Letters/") {
        let slot = match face.to_ascii_lowercase().as_str() {
            "semibold.ttf" => FontFaceSlot::Semibold,
            "bold.ttf" => FontFaceSlot::Bold,
            "italic.ttf" => FontFaceSlot::Italic,
            _ => FontFaceSlot::Regular,
        };
        return Some((mako_ui::typeface::ipanema(slot)?.to_vec(), kind(name)));
    }
    // While it is worked on, from a folder: no build for each change of the interface.
    #[cfg(debug_assertions)]
    if let Some(folder) = std::env::var_os("MAKO_INSPECTOR_UI").filter(|_| !name.contains("..")) {
        return Some((std::fs::read(std::path::Path::new(&folder).join(name)).ok()?, kind(name)));
    }
    let mut pack = zip::ZipArchive::new(Cursor::new(UI)).ok()?;
    let mut entry = pack.by_name(name).ok()?;
    let mut bytes = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut bytes).ok()?;
    Some((bytes, kind(name)))
}

/// Has page `ui` get the interface from this program, in `lang`, and go nowhere else.
pub(super) fn serve(environment: &ICoreWebView2Environment, ui: &ICoreWebView2, lang: Language) -> windows_core_wv::Result<()> {
    let (environment, mut token) = (environment.clone(), 0i64);
    // SAFETY: A filter and handlers on this thread's page.
    unsafe {
        if let Ok(settings) = ui.Settings() {
            // It is no site: what is set for sites does not reach it.
            let _ = settings.SetIsScriptEnabled(true);
        }
        ui.AddWebResourceRequestedFilter(&HSTRING::from(format!("{ORIGIN}*")), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        ui.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let request = args.Request()?;
                let url = super::web::read(|out| request.Uri(out));
                if !url.starts_with(ORIGIN) {
                    return Ok(());
                }
                let (status, reason, kind, body) = match file(&url, lang) {
                    Some((bytes, kind)) => (200, "OK", kind, image::stream_of(&bytes).and_then(|stream| image::to_wv(&stream))),
                    None => (404, "absent", "text/plain", None),
                };
                let headers = format!("Content-Type: {kind}\r\nCache-Control: no-store");
                args.SetResponse(&environment.CreateWebResourceResponse(body.as_ref(), status, &HSTRING::from(reason), &HSTRING::from(headers))?)
            })),
            &mut token,
        )?;
        ui.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args
                    && !super::web::read(|out| args.Uri(out)).starts_with(ORIGIN)
                {
                    args.SetCancel(true)?;
                }
                Ok(())
            })),
            &mut token,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::i18n::sonari_strings_in;

    #[test]
    fn the_interface_is_packed_whole() {
        let read = |url: &str, lang| file(url, lang).map(|(bytes, _)| String::from_utf8(bytes).expect("text"));
        for name in ["Main.html", "Main.css", "Main.js"] {
            assert!(read(&format!("{ORIGIN}{name}"), Language::EnUs).is_some_and(|text| !text.is_empty()), "{name}");
        }
        assert!(read("https://example.com/Main.html", Language::EnUs).is_none());
        assert!(read(&format!("{ORIGIN}../web.rs"), Language::EnUs).is_none());
        for lang in Language::ALL {
            let words = read(&format!("{ORIGIN}words.js"), lang).unwrap_or_else(|| panic!("no {lang:?}"));
            assert!(words.contains(&format!("\"Web Inspector\":\"{}\"", sonari_strings_in(lang).inspector_name)), "{lang:?}");
        }
    }

    #[test]
    fn it_knows_what_it_turned_on() {
        let inspector = Inspector::new(InspectorSide::Bottom, None);
        for (session, method) in [("", "DOM.enable"), ("", "CSS.enable"), ("", "DOM.enable"), ("f", "DOM.enable"), ("", "Log.enable"), ("", "DOM.getDocument"), ("", "CSS.disable")] {
            inspector.count(session, method);
        }
        assert_eq!(*inspector.on.borrow(), [(String::new(), "DOM".to_string()), ("f".to_string(), "DOM".to_string())], "Sonari's own log stays on");
        inspector.count("", "Emulation.setEmulatedMedia");
        inspector.count("", "Emulation.setEmulatedMedia");
        let set: Vec<_> = inspector.set.borrow().iter().map(|n| UNDOES[*n].0).collect();
        assert_eq!(set, ["Emulation.setEmulatedMedia"], "once");
    }

    #[test]
    fn what_it_leaves_in_a_page_is_told_to_go() {
        for (sets, undoes, params) in UNDOES {
            assert!(undoes.is_empty() == params.is_empty() && (params.is_empty() || serde_json::from_str::<Value>(params).is_ok()), "{sets}");
        }
        let (leave, script) = (serde_json::from_str::<Value>(LEAVE).expect("json"), file(&format!("{ORIGIN}Main.js"), Language::EnUs).expect("a script").0);
        let script = String::from_utf8(script).expect("text");
        for name in ["mako-styles", "mako-easel"] {
            assert!(leave["expression"].as_str().is_some_and(|tells| tells.contains(name)) && script.contains(&format!("\"{name}\"")), "{name}");
        }
    }

    #[test]
    fn its_page_is_told_from_a_tab() {
        for id in [1, 7, 90_000] {
            assert_eq!((tab_of(page_of(id)), tab_of(id)), (Some(id), None));
        }
        // The engine's own pages, and one that only brings a file.
        for id in [u64::MAX, u64::MAX - 1, 1 << 62 | 5] {
            assert_eq!(tab_of(id), None);
        }
    }

    #[test]
    fn it_says_what_it_wants() {
        let hear = |json: &str| said(serde_json::from_str(json).expect("json"));
        assert!(matches!(hear("{\"dock\":\"right\"}"), Some(Said::Dock(InspectorSide::Right))));
        assert!(matches!(hear("{\"size\":420}"), Some(Said::Size(420))));
        assert!(matches!(hear("{\"look\":\"system\"}"), Some(Said::Look(ThemeChoice::Device))));
        assert!(hear("{\"dock\":\"top\"}").is_none() && hear("{}").is_none());
        let Some(Said::Ask(Ask::Menu { rows, at })) = hear(
            "{\"menu\":[{\"type\":\"item\",\"id\":3,\"label\":\"Copy\",\"enabled\":false},{\"type\":\"separator\"},\
             {\"type\":\"subMenu\",\"label\":\"Add\",\"subItems\":[{\"type\":\"checkbox\",\"id\":4,\"label\":\"Child\",\"checked\":true}]}],\"at\":[10,20.5]}",
        ) else {
            panic!("a menu");
        };
        assert_eq!(at, (10.0, 20.5));
        assert_eq!(rows, [
            Row::Item { id: 3, label: "Copy".into(), enabled: false, checked: false },
            Row::Line,
            Row::Menu { label: "Add".into(), enabled: true, rows: vec![Row::Item { id: 4, label: "Child".into(), enabled: true, checked: true }] },
        ]);
    }

    #[test]
    fn a_file_has_a_name_windows_takes() {
        let hear = |json: &str| match said(serde_json::from_str(json).expect("json")) {
            Some(Said::Ask(Ask::Save(file))) => file,
            other => panic!("{other:?}"),
        };
        let file = hear("{\"save\":{\"url\":\"web-inspector:///Captura%20de%20tela.png\",\"content\":\"AQID\",\"base64\":true},\"as\":true}");
        assert_eq!((file.name.as_str(), file.bytes.as_slice(), file.anew), ("Captura de tela.png", &[1u8, 2, 3][..], true));
        assert_eq!(file_name("web-inspector:///..%2F..%5Cevil%3A.css"), "-..-evil-.css");
        assert_eq!(file_name("web-inspector:///100%25%zz"), "100%%zz");
    }
}

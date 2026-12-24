//! What Sonari's menus do to the films and sounds of a page: play and stop them, their speed and
//! subtitles, Picture in Picture, the whole screen, the picture they show now.
//!
//! The engine's own menu knows only a film clicked directly, and little of it. So as a menu is about
//! to open the page is asked, through DevTools, what is where it was clicked (`media.js`, in a world
//! of its own that the page's scripts do not see). A frame of another site is a process of its own:
//! it is asked in its turn, by the session the engine has for it.
//!
//! Picture in Picture is the engine's: it has the film's own frames, protected ones too, and shows
//! them in a window of its own that stays when the tab goes to the back.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use serde_json::{Value, json};
use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2_11, ICoreWebView2DevToolsProtocolEventReceiver};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, WS_EX_TOPMOST};
use windows::core::BOOL;
use windows_core_wv::{HSTRING, Interface};

use super::web::{Note, READER_WORLD, Web, on_devtools};

const SCRIPT: &str = include_str!("media.js");
/// How many frames, one inside the other, are looked into.
const DEEP: u8 = 6;

/// What can be done about a film's window of its own, or about the whole screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Way {
    /// It cannot be now: a sound, or a film with no picture yet.
    #[default]
    None,
    /// The site does not let it.
    Refused,
    Can,
    /// It is there.
    In,
}

impl Way {
    fn read(said: &Value) -> Self {
        match said.as_str() {
            Some("in") => Self::In,
            Some("can") => Self::Can,
            Some("refused") => Self::Refused,
            _ => Self::None,
        }
    }
}

/// How a film or sound stands, as its page says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Media {
    /// It is a film, not a sound alone.
    pub film: bool,
    /// Something of the site's lies over it.
    pub covered: bool,
    pub playing: bool,
    pub muted: bool,
    /// Its speed, in hundredths.
    pub rate: u16,
    pub loops: bool,
    pub controls: bool,
    /// It has no end: something going on now.
    pub live: bool,
    /// How much of it can be moved through, in seconds.
    pub span: u32,
    pub pip: Way,
    pub full: Way,
    /// Its address, when that says something outside the page.
    pub source: Option<String>,
    /// What it shows now can be read.
    pub picture: bool,
    /// Its subtitles, and which are shown.
    pub tracks: Vec<(String, bool)>,
}

impl Media {
    fn read(said: &Value) -> Option<Self> {
        let is = |key: &str| said[key].as_bool().unwrap_or(false);
        said.is_object().then(|| Self {
            film: is("film"),
            covered: is("covered"),
            playing: is("playing"),
            muted: is("muted"),
            rate: said["rate"].as_f64().map_or(100, |rate| rate.clamp(0.0, 10_000.0) as u16),
            loops: is("loops"),
            controls: is("controls"),
            live: is("live"),
            span: said["span"].as_f64().unwrap_or(0.0).max(0.0) as u32,
            pip: Way::read(&said["pip"]),
            full: Way::read(&said["full"]),
            source: said["source"].as_str().filter(|url| !url.is_empty()).map(str::to_string),
            picture: is("picture"),
            tracks: said["tracks"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|track| (track["name"].as_str().unwrap_or_default().to_string(), track["on"].as_bool().unwrap_or(false)))
                .collect(),
        })
    }
}

/// Something done to a film or sound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Play(bool),
    Mute(bool),
    /// Its speed, in hundredths.
    Rate(u16),
    Loops(bool),
    Controls(bool),
    /// So many seconds on, or back.
    Skip(i16),
    Full(bool),
    Pip(bool),
    /// Which of its subtitles are shown, by their place; none of them.
    Track(Option<usize>),
    /// The picture it shows now, copied, or kept as a file.
    CopyPicture,
    KeepPicture,
}

impl Act {
    /// Whether what comes of it is a picture.
    pub(super) fn reads(self) -> bool {
        matches!(self, Self::CopyPicture | Self::KeepPicture)
    }

    /// The call of `media.js` that does it.
    fn call(self) -> String {
        let (what, value) = match self {
            Self::Play(on) => ("play", json!(on)),
            Self::Mute(on) => ("mute", json!(on)),
            Self::Rate(rate) => ("rate", json!(rate)),
            Self::Loops(on) => ("loop", json!(on)),
            Self::Controls(on) => ("controls", json!(on)),
            Self::Skip(by) => ("skip", json!(by)),
            Self::Full(on) => ("full", json!(on)),
            Self::Pip(on) => ("pip", json!(on)),
            Self::Track(n) => ("track", json!(n.map_or(-1, |n| n as i64))),
            Self::CopyPicture | Self::KeepPicture => ("picture", Value::Null),
        };
        format!("sonariMedia.act({},{})", json!(what), value)
    }
}

/// Where the film or sound a menu is about is: the frame's session, and `media.js`'s world in it. A
/// page that went on to another has neither, and nothing is done there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Spot {
    session: String,
    context: i64,
}

/// A film or sound, and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Found {
    pub media: Media,
    pub spot: Spot,
}

#[cfg(test)]
impl Found {
    /// `media`, somewhere.
    pub(super) fn there(media: Media) -> Self {
        Self { media, spot: Spot { session: String::new(), context: 1 } }
    }
}

/// The frames of a page that are processes of their own, by DevTools' name for each: its session.
#[derive(Clone, Default)]
pub(super) struct Frames {
    sessions: Rc<RefCell<HashMap<String, String>>>,
    _heard: Rc<Vec<ICoreWebView2DevToolsProtocolEventReceiver>>,
}

/// The frame a `Target.attachedToTarget` tells of, and its session.
fn frame_born(json: &str) -> Option<(String, String)> {
    let event: Value = serde_json::from_str(json).ok()?;
    let target = &event["targetInfo"];
    (target["type"] == "iframe").then(|| Some((target["targetId"].as_str()?.to_string(), event["sessionId"].as_str()?.to_string())))?
}

impl Frames {
    /// Hears the frames of `view` come and go; asked for before the engine tells of the first.
    pub(super) fn hear(view: &ICoreWebView2) -> Self {
        let sessions: Rc<RefCell<HashMap<String, String>>> = Rc::default();
        let (born, gone) = (sessions.clone(), sessions.clone());
        let heard = [
            on_devtools(view, "Target.attachedToTarget", move |json, _| {
                born.borrow_mut().extend(frame_born(&json));
            }),
            on_devtools(view, "Target.detachedFromTarget", move |json, _| {
                if let Some(session) = super::guard::session(&json) {
                    gone.borrow_mut().retain(|_, theirs| *theirs != session);
                }
            }),
        ];
        Self { sessions, _heard: Rc::new(heard.into_iter().flatten().collect()) }
    }

    fn session(&self, frame: &str) -> Option<String> {
        self.sessions.borrow().get(frame).cloned()
    }

    /// Every session: the page's own first.
    fn all(&self) -> Vec<String> {
        std::iter::once(String::new()).chain(self.sessions.borrow().values().cloned()).collect()
    }
}

/// Calls a DevTools method on the page (`session` with no name) or a frame of it, and hands `done`
/// the answer; none when it failed.
fn ask(view: &ICoreWebView2, session: &str, method: &str, params: &Value, done: impl FnOnce(Option<Value>) + 'static) {
    let mut done = Some(done);
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json: String| {
        if let Some(done) = done.take() {
            done(result.ok().and_then(|()| serde_json::from_str(&json).ok()));
        }
        Ok(())
    }));
    if let Ok(view) = view.cast::<ICoreWebView2_11>() {
        let (session, method, params) = (HSTRING::from(session), HSTRING::from(method), HSTRING::from(params.to_string()));
        // SAFETY: A DevTools method on this thread's page.
        let _ = unsafe { view.CallDevToolsProtocolMethodForSession(&session, &method, &params, &handler) };
    }
}

/// Runs `js` in the world `spot` is, as if the person had just touched the page: a film may start, or
/// leave for a window of its own, only then. None when it failed or was refused.
fn run(view: &ICoreWebView2, spot: &Spot, js: &str, done: impl FnOnce(Option<Value>) + 'static) {
    let params = json!({"expression": js, "contextId": spot.context, "returnByValue": true, "awaitPromise": true, "userGesture": true});
    ask(view, &spot.session, "Runtime.evaluate", &params, move |answer| done(answer.and_then(|answer| value_of(&answer))));
}

/// What a script came to, unless it threw.
fn value_of(answer: &Value) -> Option<Value> {
    answer.get("exceptionDetails").is_none().then(|| answer.pointer("/result/value").cloned().unwrap_or(Value::Null))
}

/// `media.js`'s world in `frame`, ready to be asked.
fn enter(view: &ICoreWebView2, session: String, frame: &str, done: impl FnOnce(Option<Spot>) + 'static) {
    let params = json!({"frameId": frame, "worldName": READER_WORLD});
    ask(view, &session.clone(), "Page.createIsolatedWorld", &params, move |made| {
        done(made.and_then(|made| made["executionContextId"].as_i64()).map(|context| Spot { session, context }));
    });
}

/// What is at a point of a page or of a frame in it.
struct Looking {
    view: ICoreWebView2,
    frames: Frames,
    done: Box<dyn FnOnce(Option<Found>)>,
    deep: u8,
}

impl Looking {
    /// Looks in `frame` of `session`, asking it `js`.
    fn into(self, session: String, frame: &str, js: String) {
        let view = self.view.clone();
        enter(&view.clone(), session, frame, move |spot| {
            let Some(spot) = spot else {
                return (self.done)(None);
            };
            run(&view, &spot.clone(), &format!("{SCRIPT};{js}"), move |said| self.heard(spot, &said.unwrap_or_default()));
        });
    }

    fn heard(self, spot: Spot, said: &Value) {
        if let Some(media) = Media::read(&said["media"]) {
            return (self.done)(Some(Found { media, spot }));
        }
        let inner = said["inner"].as_array().and_then(|at| Some((at.first()?.as_f64()?, at.get(1)?.as_f64()?)));
        let Some((x, y)) = inner.filter(|_| self.deep < DEEP) else {
            return (self.done)(None);
        };
        // The frame that is there, by the name DevTools has for it.
        let view = self.view.clone();
        let element = json!({"expression": "sonariMedia.frame", "contextId": spot.context});
        ask(&view.clone(), &spot.session.clone(), "Runtime.evaluate", &element, move |answer| {
            let object = answer.as_ref().and_then(|answer| answer.pointer("/result/objectId")).cloned().unwrap_or_default();
            ask(&view, &spot.session.clone(), "DOM.describeNode", &json!({"objectId": object}), move |node| {
                let Some(frame) = node.as_ref().and_then(|node| node.pointer("/node/frameId")).and_then(Value::as_str) else {
                    return (self.done)(None);
                };
                let session = self.frames.session(frame).unwrap_or(spot.session);
                Self { deep: self.deep + 1, ..self }.into(session, frame, format!("sonariMedia.at({x},{y})"));
            });
        });
    }
}

/// The frames of `tree`, the answer to `Page.getFrameTree`: the topmost first.
fn frames_of(tree: &Value) -> Vec<String> {
    fn add(node: &Value, out: &mut Vec<String>) {
        out.extend(node.pointer("/frame/id").and_then(Value::as_str).map(str::to_string));
        for child in node["childFrames"].as_array().into_iter().flatten() {
            add(child, out);
        }
    }
    let mut out = Vec::new();
    add(&tree["frameTree"], &mut out);
    out
}

/// Looks for the film or sound at `at` of `view`, in physical pixels from its corner.
pub(super) fn at(view: &ICoreWebView2, frames: &Frames, at: (i32, i32), done: impl FnOnce(Option<Found>) + 'static) {
    let looking = Looking { view: view.clone(), frames: frames.clone(), done: Box::new(done), deep: 0 };
    ask(view, "", "Page.getFrameTree", &json!({}), move |tree| match tree.and_then(|tree| frames_of(&tree).into_iter().next()) {
        Some(frame) => looking.into(String::new(), &frame, format!("sonariMedia.click({},{})", at.0, at.1)),
        None => (looking.done)(None),
    });
}

/// The best found so far, by how much each is what the page is about.
struct Best<F: Fn(Option<Found>, bool)> {
    found: RefCell<Option<(f64, Found)>>,
    tell: F,
}

impl<F: Fn(Option<Found>, bool)> Best<F> {
    fn hears(&self, found: Found, worth: f64) {
        if self.found.borrow().as_ref().is_none_or(|(most, _)| worth > *most) {
            *self.found.borrow_mut() = Some((worth, found.clone()));
            (self.tell)(Some(found), false);
        }
    }
}

impl<F: Fn(Option<Found>, bool)> Drop for Best<F> {
    /// Each question holds on to this until it is answered: gone, all were.
    fn drop(&mut self) {
        (self.tell)(self.found.take().map(|(_, found)| found), true);
    }
}

/// Looks for the film or sound the page is most about, in every frame of it. `tell` gets each that is
/// more so than the last, and then the one it is, with a true.
pub(super) fn best(view: &ICoreWebView2, frames: &Frames, tell: impl Fn(Option<Found>, bool) + 'static) {
    let best = Rc::new(Best { found: RefCell::default(), tell });
    for session in frames.all() {
        let (view, best) = (view.clone(), best.clone());
        ask(&view.clone(), &session.clone(), "Page.getFrameTree", &json!({}), move |tree| {
            for frame in tree.iter().flat_map(frames_of) {
                let (again, best) = (view.clone(), best.clone());
                enter(&view, session.clone(), &frame, move |spot| {
                    let Some(spot) = spot else {
                        return;
                    };
                    run(&again, &spot.clone(), &format!("{SCRIPT};sonariMedia.best()"), move |said| {
                        let said = said.unwrap_or_default();
                        if let Some(media) = Media::read(&said["media"]) {
                            best.hears(Found { media, spot }, said["worth"].as_f64().unwrap_or(0.0));
                        }
                    });
                });
            }
        });
    }
}

/// Waits for a film of the frame at `spot` to come back from its window, for as long as the frame
/// has the same page: `tell` hears each that the person sent back to its tab.
fn hear_back(view: ICoreWebView2, spot: Spot, tell: Rc<dyn Fn()>) {
    run(&view.clone(), &spot.clone(), &format!("{SCRIPT};sonariMedia.back()"), move |said| {
        // Nothing when somebody else waits from then on, or the page went.
        let Some(back) = said.as_ref().and_then(Value::as_bool) else {
            return;
        };
        if back {
            // Asked apart: by then the cross has stopped it.
            let tell = tell.clone();
            run(&view, &spot, "sonariMedia.goesOn()", move |goes| {
                if goes == Some(json!(true)) {
                    tell();
                }
            });
        }
        hear_back(view, spot, tell);
    });
}

/// Keeps the picture `data` (a `data:` address) as a file called `name`: the page's own script makes
/// it a file that comes as any other does. `ready` gets its address just before.
fn keep(view: &ICoreWebView2, data: &str, name: &str, ready: impl FnOnce(String) + 'static) {
    let make = format!(
        "globalThis.sonariKept = URL.createObjectURL(new Blob([Uint8Array.from(atob({}), (c) => c.charCodeAt(0))], {{ type: 'image/png' }}))",
        json!(data.split_once(',').map_or("", |(_, bytes)| bytes))
    );
    let give = format!(
        "(() => {{ const a = document.createElement('a'); a.href = sonariKept; a.download = {}; a.click(); setTimeout(() => URL.revokeObjectURL(a.href), 60000); }})()",
        json!(name)
    );
    let view = view.clone();
    ask(&view.clone(), "", "Page.getFrameTree", &json!({}), move |tree| {
        let Some(frame) = tree.and_then(|tree| frames_of(&tree).into_iter().next()) else {
            return;
        };
        enter(&view.clone(), String::new(), &frame, move |spot| {
            let Some(spot) = spot else {
                return;
            };
            run(&view.clone(), &spot.clone(), &make, move |url| {
                if let Some(url) = url.as_ref().and_then(Value::as_str) {
                    ready(url.to_string());
                    run(&view, &spot, &give, |_| {});
                }
            });
        });
    });
}

impl Web {
    /// Asks page `id` for the film or sound at `at`, in physical pixels from its corner. The answer
    /// comes as [`Note::Media`]; false when there is no page to ask.
    pub(super) fn media_at(&self, id: u64, ask: u64, place: (i32, i32)) -> bool {
        let (Some(view), Some(frames)) = (self.view(id), self.frames(id)) else {
            return false;
        };
        let tell = self.teller_of(id);
        at(view, frames, place, move |found| tell(Note::Media { id, ask, found, last: true }));
        true
    }

    /// Asks page `id` for the film or sound it is most about, in the same way.
    pub(super) fn media_best(&self, id: u64, ask: u64) -> bool {
        let (Some(view), Some(frames)) = (self.view(id), self.frames(id)) else {
            return false;
        };
        let tell = self.teller_of(id);
        best(view, frames, move |found, last| tell(Note::Media { id, ask, found, last }));
        true
    }

    /// Does `act` to the film or sound at `spot` of page `id`; what came of it, as
    /// [`Note::MediaDone`].
    pub(super) fn media_act(&self, id: u64, spot: &Spot, act: Act) {
        let Some(view) = self.view(id) else {
            return;
        };
        if act == Act::Pip(true) {
            self.hear_films(id, spot.clone());
        }
        let tell = self.teller_of(id);
        run(view, spot, &act.call(), move |said| {
            let said = said.filter(|said| *said != json!(false));
            let picture = said.as_ref().and_then(Value::as_str).unwrap_or_default().to_string();
            tell(Note::MediaDone { id, act, done: said.is_some(), picture });
        });
    }

    fn hear_films(&self, id: u64, spot: Spot) {
        if let Some(view) = self.view(id) {
            let tell = self.teller_of(id);
            hear_back(view.clone(), spot, Rc::new(move || tell(Note::MediaBack { id })));
        }
    }

    /// Hears the films of page `id` come back from a window of their own, whoever sent them there.
    /// The engine closes that window and leaves the tab where it is.
    pub(super) fn hear_media(&self, id: u64) {
        let Some(view) = self.view(id).cloned() else {
            return;
        };
        let tell = self.teller_of(id);
        let tell: Rc<dyn Fn()> = Rc::new(move || tell(Note::MediaBack { id }));
        ask(&view.clone(), "", "Page.getFrameTree", &json!({}), move |tree| {
            if let Some(frame) = tree.and_then(|tree| frames_of(&tree).into_iter().next()) {
                enter(&view.clone(), String::new(), &frame, move |spot| {
                    if let Some(spot) = spot {
                        hear_back(view, spot, tell);
                    }
                });
            }
        });
    }

    /// Whether the engine of page `id` shows a film in a window of its own, whatever tab it is of:
    /// the next film takes the place of the one there.
    pub(super) fn film_out(&self, id: u64) -> bool {
        let mut process = 0;
        // SAFETY: Reads a number of this thread's page.
        let read = self.view(id).is_some_and(|view| unsafe { view.BrowserProcessId(&mut process) }.is_ok());
        read && process != 0 && film_window(process)
    }

    /// Keeps the picture `data` of a film as a file of page `id`, called `name`.
    pub(super) fn media_keep(&self, id: u64, data: &str, name: &str) {
        if let Some(view) = self.view(id) {
            let tell = self.teller_of(id);
            keep(view, data, name, move |url| tell(Note::MediaKept { id, url }));
        }
    }
}

/// Whether `process`, an engine's, has a film's window: the only one of its own that stays over the
/// others and has room for a picture.
fn film_window(process: u32) -> bool {
    struct Look {
        process: u32,
        found: bool,
    }
    unsafe extern "system" fn look(window: HWND, look: LPARAM) -> BOOL {
        // SAFETY: `look` is the one below, alive for the whole of the listing. The rest reads what
        // Windows says of a window.
        unsafe {
            let look = &mut *(look.0 as *mut Look);
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            if process != look.process || !IsWindowVisible(window).as_bool() {
                return true.into();
            }
            let over = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            let mut at = RECT::default();
            let room = GetWindowRect(window, &mut at).is_ok() && at.right - at.left >= 160 && at.bottom - at.top >= 90;
            look.found = over && room;
            (!look.found).into()
        }
    }
    let mut found = Look { process, found: false };
    // SAFETY: `found` outlives the listing, which ends before this returns. Ended early is no error.
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut found as isize)) };
    found.found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_page_says_of_a_film_is_read() {
        let said = json!({"film": true, "covered": true, "playing": true, "muted": false, "rate": 150, "loops": false, "controls": true,
            "live": false, "span": 61.4, "pip": "in", "full": "can", "source": "", "picture": true,
            "tracks": [{"name": "Português", "on": true}, {"name": "", "on": false}]});
        let media = Media::read(&said).expect("a film");
        assert!(media.film && media.covered && media.playing && media.controls && media.picture);
        assert_eq!((media.rate, media.span, media.pip, media.full), (150, 61, Way::In, Way::Can));
        assert_eq!(media.source, None, "an address made in the page says nothing outside it");
        assert_eq!(media.tracks, [("Português".to_string(), true), (String::new(), false)]);
        assert_eq!(Media::read(&Value::Null), None, "nothing there");
        assert_eq!(Media::read(&json!({"film": true, "rate": 1e9, "span": -3})).map(|m| (m.rate, m.span)), Some((10_000, 0)));
    }

    #[test]
    fn what_is_done_is_asked_with_plain_values() {
        assert_eq!(Act::Pip(true).call(), r#"sonariMedia.act("pip",true)"#);
        assert_eq!(Act::Skip(-10).call(), r#"sonariMedia.act("skip",-10)"#);
        assert_eq!(Act::Track(None).call(), r#"sonariMedia.act("track",-1)"#);
        assert_eq!(Act::Track(Some(1)).call(), r#"sonariMedia.act("track",1)"#);
        assert_eq!(Act::CopyPicture.call(), r#"sonariMedia.act("picture",null)"#);
    }

    #[test]
    fn a_frame_of_another_site_is_known_by_its_session() {
        let born = r#"{"sessionId":"S1","targetInfo":{"targetId":"F1","type":"iframe","url":"https://a.com/"},"waitingForDebugger":false}"#;
        assert_eq!(frame_born(born), Some(("F1".into(), "S1".into())));
        assert_eq!(frame_born(&born.replace("iframe", "worker")), None);
        let tree = json!({"frameTree": {"frame": {"id": "A"}, "childFrames": [
            {"frame": {"id": "B"}, "childFrames": [{"frame": {"id": "C"}}]}, {"frame": {"id": "D"}}]}});
        assert_eq!(frames_of(&tree), ["A", "B", "C", "D"], "the topmost first");
        assert!(frames_of(&Value::Null).is_empty());
    }

    #[test]
    fn a_script_that_threw_says_nothing() {
        assert_eq!(value_of(&json!({"result": {"value": true}})), Some(json!(true)));
        assert_eq!(value_of(&json!({"result": {"type": "undefined"}})), Some(Value::Null));
        assert_eq!(value_of(&json!({"result": {"value": 1}, "exceptionDetails": {}})), None);
    }

    #[test]
    fn the_best_is_told_as_it_comes_and_once_more_when_all_answered() {
        let told = Rc::new(RefCell::new(Vec::new()));
        let hear = told.clone();
        let best = Best { found: RefCell::default(), tell: move |found: Option<Found>, last| hear.borrow_mut().push((found.map(|f| f.media.rate), last)) };
        let of = |rate| Found::there(Media { rate, ..Media::default() });
        best.hears(of(1), 5.0);
        best.hears(of(2), 3.0);
        best.hears(of(3), 9.0);
        drop(best);
        assert_eq!(*told.borrow(), [(Some(1), false), (Some(3), false), (Some(3), true)]);
    }
}

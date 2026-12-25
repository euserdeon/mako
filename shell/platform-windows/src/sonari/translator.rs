//! The translator: a page of the engine that nobody sees, with Mozilla's Bergamot in it (MPL 2.0,
//! `translator/`), that turns words of one language into another with the packs on this computer.
//! It is private and has no extensions, so that nothing but Sonari reads what goes through it; it
//! starts with the first words, and goes once nobody has asked for anything for a while.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use flate2::read::GzDecoder;
use shell_core::sonari::translate::Pack;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{CreateCoreWebView2ControllerCompletedHandler, ProcessFailedEventHandler, WebMessageReceivedEventHandler};
use windows_core_wv::{HSTRING, Interface};
use windows_wv::Win32::Foundation::HWND as WvHwnd;

use super::web::{new_options, read};

/// Where its page is: an address that no network has.
const HOST: &str = "sonari-translator.example";
/// How long it stays with nothing to do.
pub(super) const RESTS: Duration = Duration::from_secs(60);
/// `HWND_MESSAGE`: a parent that is on no screen.
const NOWHERE: isize = -3;

const FILES: [(&str, &[u8]); 4] = [
    ("engine.html", include_bytes!("translator/engine.html")),
    ("engine.js", include_bytes!("translator/engine.js")),
    ("worker.js", include_bytes!("translator/worker.js")),
    ("bergamot.js", include_bytes!("translator/bergamot.js")),
];
const WASM: &[u8] = include_bytes!("translator/bergamot.wasm.gz");

/// The name of the folder of these very files: others have another.
fn engine_name() -> String {
    let all = FILES.iter().map(|(_, bytes)| *bytes).chain([WASM]).flatten();
    let hash = all.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
    format!("engine-{hash:016x}")
}

/// Puts the translator itself beside the packs in `folder`, once, and takes away an older one.
/// Its folder's name, when it is there.
pub(super) fn set_up(folder: &Path) -> Option<String> {
    let name = engine_name();
    let place = folder.join(&name);
    if place.is_dir() {
        return Some(name);
    }
    let old: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("engine-"))
        .map(|entry| entry.path())
        .collect();
    // Whole or not at all: it gets its name last.
    let part = folder.join(format!("engine-part-{}", std::process::id()));
    let write = || -> std::io::Result<()> {
        fs::create_dir_all(&part)?;
        for (file, bytes) in FILES {
            fs::File::create(part.join(file))?.write_all(bytes)?;
        }
        let mut wasm = Vec::new();
        GzDecoder::new(WASM).read_to_end(&mut wasm)?;
        fs::write(part.join("bergamot.wasm"), wasm)?;
        fs::rename(&part, &place)
    };
    let written = write().is_ok() || place.is_dir();
    let _ = fs::remove_dir_all(&part);
    if written {
        for path in old {
            let _ = fs::remove_dir_all(path);
        }
    }
    written.then_some(name)
}

/// What the page is asked: the pieces of `texts` (`[number, words, whether they are marked]`) in the
/// language that `packs` end in.
fn ask(id: u64, packs: &[&Pack], texts: &serde_json::Value) -> String {
    let packs: Vec<serde_json::Value> = packs
        .iter()
        .map(|pack| {
            let file = |piece: &shell_core::sonari::translate::Piece| (piece.kind.name().to_string(), format!("../{}/{}", pack.id(), piece.file()).into());
            let files: serde_json::Map<String, serde_json::Value> = pack.pieces.iter().map(file).collect();
            serde_json::json!({ "id": pack.id(), "from": pack.from, "into": pack.into, "files": files })
        })
        .collect();
    serde_json::json!({ "id": id, "packs": packs, "texts": texts }).to_string()
}

/// What the page says.
#[derive(Debug, PartialEq)]
enum Said {
    Ready,
    /// The answer to one of what was asked: a list of numbers and their translation.
    Texts(u64, Option<serde_json::Value>),
    /// It cannot go on.
    Broken,
}

fn said(message: &str) -> Option<Said> {
    let mut message: serde_json::Value = serde_json::from_str(message).ok()?;
    if message["ready"] == true {
        return Some(Said::Ready);
    }
    if message["broken"] == true {
        return Some(Said::Broken);
    }
    let id = message["id"].as_u64()?;
    Some(Said::Texts(id, Some(message["texts"].take()).filter(serde_json::Value::is_array)))
}

type Answer = Box<dyn FnOnce(Option<serde_json::Value>)>;

#[derive(Default)]
struct State {
    page: Option<(ICoreWebView2Controller, ICoreWebView2)>,
    /// It was asked of the engine, and is on its way.
    starting: bool,
    ready: bool,
    /// Counts the pages: what comes from one that is gone is nobody's.
    turn: u64,
    next: u64,
    /// What waits for the page to be ready.
    unsent: Vec<String>,
    asked: HashMap<u64, Answer>,
    used: Option<Instant>,
}

/// The one of an engine, for all the windows that run on it.
#[derive(Clone, Default)]
pub(super) struct Translator(Rc<RefCell<State>>);

impl Translator {
    /// Translates `texts` with `packs`, which are in `folder`, and hands `done` the answer: nothing
    /// when it could not.
    pub(super) fn translate(&self, environment: &ICoreWebView2Environment, folder: &Path, packs: &[&Pack], texts: &serde_json::Value, done: Answer) {
        let (json, view) = {
            let mut state = self.0.borrow_mut();
            state.next += 1;
            let id = state.next;
            state.asked.insert(id, done);
            state.used = Some(Instant::now());
            (ask(id, packs, texts), state.page.as_ref().filter(|_| state.ready).map(|page| page.1.clone()))
        };
        if let Some(view) = view {
            // SAFETY: Hands words to this thread's own page.
            let sent = unsafe { view.PostWebMessageAsJson(&HSTRING::from(json)) };
            if sent.is_err() {
                self.fail();
            }
            return;
        }
        self.0.borrow_mut().unsent.push(json);
        if self.0.borrow().starting || self.0.borrow().page.is_some() {
            return;
        }
        self.0.borrow_mut().starting = true;
        if !self.start(environment, folder) {
            self.fail();
        }
    }

    fn start(&self, environment: &ICoreWebView2Environment, folder: &Path) -> bool {
        let (Some(engine), Some((env, options))) = (set_up(folder), new_options(environment)) else {
            return false;
        };
        let turn = {
            let mut state = self.0.borrow_mut();
            state.turn += 1;
            state.turn
        };
        let (this, folder) = (self.clone(), HSTRING::from(folder.as_os_str()));
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller: Option<ICoreWebView2Controller>| {
            let made = result.ok().and(controller);
            let current = this.0.borrow().turn == turn;
            match made {
                Some(controller) if current => this.open(controller, &folder, &engine, turn).unwrap_or_else(|_| this.fail()),
                // SAFETY: Lets go of a page of this thread's that nobody waits for any more.
                Some(controller) => unsafe { controller.Close()? },
                None if current => this.fail(),
                None => {}
            }
            Ok(())
        }));
        // SAFETY: Asks this thread's engine for a page, in no window; private, so with no extension
        // to read what goes through it and nothing of it kept.
        unsafe {
            options
                .SetIsInPrivateModeEnabled(true)
                .and_then(|()| env.CreateCoreWebView2ControllerWithOptions(WvHwnd(NOWHERE as *mut _), &options, &handler))
                .is_ok()
        }
    }

    fn open(&self, controller: ICoreWebView2Controller, folder: &HSTRING, engine: &str, turn: u64) -> windows_core_wv::Result<()> {
        // SAFETY: This thread's page, just made; its callbacks run on this thread, from the message
        // loop, and hold the translator by its count alone.
        unsafe {
            controller.SetIsVisible(false)?;
            let view = controller.CoreWebView2()?;
            view.cast::<ICoreWebView2_3>()?.SetVirtualHostNameToFolderMapping(
                &HSTRING::from(HOST),
                folder,
                COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_DENY_CORS,
            )?;
            let mut token = 0;
            let this = Rc::downgrade(&self.0);
            view.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    let (Some(state), Some(args)) = (this.upgrade(), args) else {
                        return Ok(());
                    };
                    if let Some(said) = said(&read(|out| args.WebMessageAsJson(out))) {
                        Self(state).hear(said, turn);
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let this = Rc::downgrade(&self.0);
            view.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                    if let Some(state) = this.upgrade().filter(|state| state.borrow().turn == turn) {
                        Self(state).fail();
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            view.Navigate(&HSTRING::from(format!("https://{HOST}/{engine}/engine.html")))?;
            let mut state = self.0.borrow_mut();
            state.page = Some((controller, view));
            state.starting = false;
        }
        Ok(())
    }

    fn hear(&self, said: Said, turn: u64) {
        if self.0.borrow().turn != turn {
            return;
        }
        match said {
            Said::Ready => {
                let (view, unsent) = {
                    let mut state = self.0.borrow_mut();
                    state.ready = true;
                    (state.page.as_ref().map(|page| page.1.clone()), std::mem::take(&mut state.unsent))
                };
                for json in unsent {
                    // SAFETY: Hands words to this thread's own page.
                    if view.as_ref().is_none_or(|view| unsafe { view.PostWebMessageAsJson(&HSTRING::from(json)) }.is_err()) {
                        return self.fail();
                    }
                }
            }
            Said::Texts(id, texts) => {
                let answer = {
                    let mut state = self.0.borrow_mut();
                    state.used = Some(Instant::now());
                    state.asked.remove(&id)
                };
                if let Some(answer) = answer {
                    answer(texts);
                }
            }
            Said::Broken => self.fail(),
        }
    }

    /// It cannot go on: who waits is told, and the next words start another.
    fn fail(&self) {
        for answer in self.go() {
            answer(None);
        }
    }

    /// Lets the page go, with who was waiting for something of it.
    fn go(&self) -> Vec<Answer> {
        let mut state = self.0.borrow_mut();
        let (turn, next) = (state.turn + 1, state.next);
        let old = std::mem::replace(&mut *state, State { turn, next, ..State::default() });
        drop(state);
        if let Some((controller, _)) = old.page {
            // SAFETY: Closes this thread's own page.
            let _ = unsafe { controller.Close() };
        }
        old.asked.into_values().collect()
    }

    /// Goes when nothing was asked of it for a while. How long until it is to be looked at again,
    /// while it is there.
    pub(super) fn rest(&self, now: Instant) -> Option<Duration> {
        let left = {
            let state = self.0.borrow();
            let used = state.used.filter(|_| state.page.is_some() || state.starting)?;
            if state.asked.is_empty() { RESTS.saturating_sub(now.saturating_duration_since(used)) } else { RESTS }
        };
        if left.is_zero() {
            self.go();
            return None;
        }
        Some(left)
    }

    /// The engine it runs on ended.
    pub(super) fn engine_lost(&self) {
        self.fail();
    }
}

#[cfg(test)]
mod tests {
    use shell_core::sonari::translate::route;

    use super::*;

    #[test]
    fn it_is_put_beside_the_packs_once_and_an_older_one_goes() {
        let folder = std::env::temp_dir().join(format!("sonari-translator-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(folder.join("engine-old")).expect("a folder");
        fs::create_dir_all(folder.join("en-pt")).expect("a folder");
        let name = set_up(&folder).expect("room for it");
        for file in ["engine.html", "engine.js", "worker.js", "bergamot.js", "bergamot.wasm"] {
            assert!(folder.join(&name).join(file).is_file(), "{file}");
        }
        let wasm = fs::read(folder.join(&name).join("bergamot.wasm")).expect("written");
        assert_eq!((wasm.len(), &wasm[..4]), (4_960_506, &b"\0asm"[..]));
        assert!(!folder.join("engine-old").exists() && folder.join("en-pt").exists());
        assert_eq!(set_up(&folder), Some(name));
        assert_eq!(fs::read_dir(&folder).expect("there").count(), 2);
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn it_is_told_the_files_of_each_pack_in_order() {
        let asked: serde_json::Value = serde_json::from_str(&ask(7, &route("ja", "pt").expect("both"), &serde_json::json!([[1, "a", false]]))).expect("json");
        assert_eq!((asked["id"].as_u64(), asked["packs"][0]["id"].as_str(), asked["packs"][1]["id"].as_str()), (Some(7), Some("ja-en"), Some("en-pt")));
        assert_eq!(asked["packs"][1]["files"]["model"], "../en-pt/model.enpt.intgemm.alphas.bin");
        assert_eq!(asked["texts"][0][1], "a");
    }

    #[test]
    fn it_hears_only_what_it_knows() {
        assert_eq!(said(r#"{"ready":true}"#), Some(Said::Ready));
        assert_eq!(said(r#"{"broken":true}"#), Some(Said::Broken));
        assert_eq!(said(r#"{"id":3,"texts":[[1,"b"]]}"#), Some(Said::Texts(3, Some(serde_json::json!([[1, "b"]])))));
        assert_eq!(said(r#"{"id":3,"failed":true}"#), Some(Said::Texts(3, None)));
        assert_eq!((said("{}"), said("nonsense")), (None, None));
    }

    #[test]
    fn with_nothing_to_do_it_is_not_there_to_rest() {
        let translator = Translator::default();
        assert_eq!(translator.rest(Instant::now()), None);
        translator.engine_lost();
    }
}

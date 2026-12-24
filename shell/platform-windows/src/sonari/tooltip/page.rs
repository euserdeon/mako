//! What the page's tooltip says, read from the page when there is one (see `ask.js`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use serde_json::{Value, json};
use webview2_com::ExecuteScriptCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2, ICoreWebView2Frame2};
use windows_core_wv::HSTRING;

use super::super::web::ask_devtools;

const SCRIPT: &str = include_str!("ask.js");
/// The most of a tooltip that is read, in characters.
const MOST: usize = 1000;
/// The name what is held in the page by DevTools goes by, to be let go of together.
const GROUP: &str = "sonari-tooltip";

/// What a tooltip says, once the page was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Says {
    Words(String),
    /// A file field with no file in it: the engine's own words, which a page is not told.
    NoFile,
    /// Nothing under the mouse has one: the engine's is for where the keyboard is.
    Nothing,
}

/// What a page, or one of its frames, answered.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Reply {
    /// `None` when it could not be read.
    says: Option<Says>,
    /// The mouse is not on it.
    away: bool,
    /// The mouse is on a frame of another site.
    in_frame: bool,
    /// There may be a closed shadow tree under the mouse, and nothing was found outside it.
    maybe_shut: bool,
}

/// `text` as it is shown: no space around it, no characters that move the pen; `None` when there is
/// nothing to say.
pub(super) fn clean(text: &str) -> Option<String> {
    let text = text.replace("\r\n", "\n").replace(['\r', '\u{2028}', '\u{2029}'], "\n");
    let mut kept: String = text.trim().chars().map(|c| if c == '\t' { ' ' } else { c }).filter(|c| *c == '\n' || !c.is_control()).take(MOST + 1).collect();
    if let Some((cut, _)) = kept.char_indices().nth(MOST) {
        kept.truncate(cut);
        kept.push('…');
    }
    (!kept.is_empty()).then_some(kept)
}

fn reply(value: &Value) -> Reply {
    let yes = |name: &str| value.get(name).and_then(Value::as_bool).unwrap_or(false);
    let words = value.get("text").and_then(Value::as_str).and_then(clean).map(Says::Words);
    let found = words.or(yes("nofile").then_some(Says::NoFile));
    let (away, in_frame, maybe_shut) = (yes("away"), yes("frame"), yes("shut") && found.is_none());
    // A page that ran the script says one of these; one that did not says nothing at all.
    let read = value.is_object() && !in_frame && !yes("blind");
    Reply { says: found.or(read.then_some(Says::Nothing)), away, in_frame, maybe_shut }
}

impl Reply {
    /// What it says, when nothing of it was out of reach.
    fn says_all(self) -> Option<Says> {
        self.says.filter(|_| !self.maybe_shut)
    }
}

fn answered(json: &str) -> Reply {
    serde_json::from_str(json).map(|value| reply(&value)).unwrap_or_default()
}

/// Asks `view`, or whichever of its `frames` the mouse is in, what the tooltip under the mouse says.
/// `done` gets `None` when it cannot be read.
pub(super) fn ask(view: &ICoreWebView2, frames: Vec<ICoreWebView2Frame2>, done: impl FnOnce(Option<Says>) + 'static) {
    let again = view.clone();
    let mut done = Some(done);
    let handler = ExecuteScriptCompletedHandler::create(Box::new(move |_, json| {
        let Some(done) = done.take() else {
            return Ok(());
        };
        let reply = answered(&json);
        if reply.in_frame {
            ask_frames(&frames, done);
        } else if reply.maybe_shut {
            ask_shut(&again, done);
        } else {
            done(reply.says);
        }
        Ok(())
    }));
    // SAFETY: Runs a script that only reads, in this thread's page.
    let _ = unsafe { view.ExecuteScript(&HSTRING::from(format!("({SCRIPT})(document)")), &handler) };
}

/// Asks every frame: the one the mouse is in answers, the others have nothing under it.
fn ask_frames(frames: &[ICoreWebView2Frame2], done: impl FnOnce(Option<Says>) + 'static) {
    let script = HSTRING::from(format!("({SCRIPT})(document)"));
    let done = Rc::new(RefCell::new(Some(done)));
    // One more than the frames, so that none of them is the last before all were asked.
    let left = Rc::new(Cell::new(frames.len() + 1));
    let heard = move |reply: Reply| {
        left.set(left.get().saturating_sub(1));
        // What may be in a closed tree inside a frame is out of reach; the others are not under it.
        let says = reply.says.filter(|_| !reply.away && !reply.maybe_shut);
        if (says.is_some() || left.get() == 0)
            && let Some(done) = done.take()
        {
            done(says);
        }
    };
    for frame in frames {
        let answer = heard.clone();
        let handler = ExecuteScriptCompletedHandler::create(Box::new(move |_, json| {
            answer(answered(&json));
            Ok(())
        }));
        // SAFETY: As in `ask`, in a live frame of this thread's page.
        if unsafe { frame.ExecuteScript(&script, &handler) }.is_err() {
            heard(Reply::default());
        }
    }
    heard(Reply::default());
}

/// Looks in the closed shadow tree of what is under the mouse, if it has one: scripts cannot, and
/// DevTools can.
fn ask_shut(view: &ICoreWebView2, done: impl FnOnce(Option<Says>) + 'static) {
    let page = view.clone();
    let bare = json!({"expression": format!("({SCRIPT})(document,1)"), "objectGroup": GROUP, "silent": true});
    ask_devtools(view, "Runtime.evaluate", &bare.to_string(), move |answer| {
        let Some(under) = text_at(&answer, "/result/objectId") else {
            return done(None);
        };
        let done = {
            let page = page.clone();
            move |says| {
                ask_devtools(&page, "Runtime.releaseObjectGroup", &json!({"objectGroup": GROUP}).to_string(), |_| {});
                done(says);
            }
        };
        let next = page.clone();
        ask_devtools(&page, "DOM.describeNode", &json!({"objectId": under, "depth": 1, "pierce": true}).to_string(), move |answer| {
            let Some(tree) = shut_tree(&answer) else {
                // It holds none: what the page said is all there is.
                return done((!answer.is_empty()).then_some(Says::Nothing));
            };
            let last = next.clone();
            ask_devtools(&next, "DOM.resolveNode", &json!({"backendNodeId": tree, "objectGroup": GROUP}).to_string(), move |answer| {
                let Some(tree) = text_at(&answer, "/object/objectId") else {
                    return done(None);
                };
                let call = json!({
                    "objectId": tree, "returnByValue": true, "silent": true,
                    "functionDeclaration": SCRIPT, "arguments": [{"objectId": tree}],
                });
                ask_devtools(&last, "Runtime.callFunctionOn", &call.to_string(), move |answer| {
                    let inside = serde_json::from_str::<Value>(&answer).ok().and_then(|v| v.pointer("/result/value").map(reply));
                    // One closed tree in another is as far as it goes.
                    done(inside.unwrap_or_default().says_all());
                });
            });
        });
    });
}

fn text_at(json: &str, path: &str) -> Option<String> {
    let value: Value = serde_json::from_str(json).ok()?;
    value.pointer(path)?.as_str().map(str::to_string)
}

/// DevTools' number of the closed shadow tree in its description of an element.
fn shut_tree(json: &str) -> Option<i64> {
    let value: Value = serde_json::from_str(json).ok()?;
    let trees = value.pointer("/node/shadowRoots")?.as_array()?;
    let shut = trees.iter().find(|tree| tree.get("shadowRootType").and_then(Value::as_str) == Some("closed"))?;
    shut.get("backendNodeId")?.as_i64()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Option<Says> {
        Some(Says::Words(text.to_string()))
    }

    #[test]
    fn words_are_shown_without_what_is_not_seen() {
        assert_eq!(clean("  Save \r\n the\tfile\u{7}\n"), Some("Save \n the file".to_string()));
        assert_eq!(clean(" \n\t "), None);
        let long = clean(&"é".repeat(5000)).unwrap();
        assert_eq!(long.chars().count(), MOST + 1);
        assert!(long.ends_with('…'));
        assert_eq!(clean(&"a".repeat(MOST)).unwrap().chars().count(), MOST, "as much as fits is not cut");
    }

    #[test]
    fn a_page_answers_with_words_or_where_to_look() {
        assert_eq!(answered(r#"{"text":"Save","nofile":false,"shut":true}"#), Reply { says: words("Save"), ..Reply::default() });
        assert_eq!(answered(r#"{"text":"","nofile":true,"shut":false}"#).says, Some(Says::NoFile));
        // Read, and there is nothing: the keyboard's, which is not shown.
        assert_eq!(answered(r#"{"text":null,"nofile":false,"shut":false}"#).says_all(), Some(Says::Nothing));
        assert_eq!(answered(r#"{"away":true}"#), Reply { says: Some(Says::Nothing), away: true, ..Reply::default() });
        // Out of reach from here: another frame, a closed tree, a viewer.
        let frame = answered(r#"{"frame":true}"#);
        assert!(frame.in_frame && frame.says.is_none());
        let shut = answered(r#"{"text":"","nofile":false,"shut":true}"#);
        assert!(shut.maybe_shut && shut.says_all().is_none());
        assert_eq!(answered(r#"{"text":null,"nofile":false,"shut":false,"blind":true}"#).says, None);
        // A script the page stopped, and what is no answer at all.
        for nothing in ["null", "", "[1]", "7"] {
            assert_eq!(answered(nothing), Reply::default());
        }
    }

    #[test]
    fn only_a_closed_tree_is_looked_for_by_devtools() {
        let tree = |kind: &str| format!(r#"{{"node":{{"shadowRoots":[{{"shadowRootType":"{kind}","backendNodeId":42}}]}}}}"#);
        assert_eq!(shut_tree(&tree("closed")), Some(42));
        // The engine's own (a field's insides), and an open one, which the script went into.
        assert_eq!(shut_tree(&tree("user-agent")), None);
        assert_eq!(shut_tree(&tree("open")), None);
        assert_eq!(shut_tree(r#"{"node":{}}"#), None);
    }

    #[test]
    fn the_script_only_reads() {
        for write in ["setAttribute", "removeAttribute", ".title =", "addEventListener", "MutationObserver", "postMessage", "append", "innerHTML"] {
            assert!(!SCRIPT.contains(write), "{write}");
        }
    }
}

//! A page and the translator: `translate.js` in the page hands over what is written in it, a little
//! at a time and what is on the screen first; [`Translator`] turns it into the other language, and
//! the page puts that in its place. It goes round by itself for as long as the page is translated,
//! and stands still while there is nothing new to read.

use shell_core::sonari::translate::Pack;

use super::super::translator::Translator;
use super::*;

/// The page's side, in the world of the Reader's: each knows of the other there.
const SCRIPT: &str = include_str!("translate.js");

/// What page says about being translated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) enum Told {
    /// The language it says it is in and some of its words; `kept` when it asks to be left alone.
    Tongue { says: String, text: String, kept: bool },
    /// Its first words are in the other language.
    Shown,
    /// The translator could not do it: the page is as it was.
    Failed,
}

/// What a call to the page's side gave, when the page is still the same.
fn value(answer: &str) -> Option<serde_json::Value> {
    let mut answer: serde_json::Value = serde_json::from_str(answer).ok()?;
    (answer.get("exceptionDetails").is_none()).then(|| answer["result"]["value"].take()).filter(serde_json::Value::is_object)
}

fn tongue(answer: &str) -> Option<Told> {
    let value = value(answer)?;
    let text = |name: &str| value[name].as_str().unwrap_or_default().to_string();
    Some(Told::Tongue { says: text("says"), text: text("text"), kept: value["no"] == true })
}

/// The words the page has to translate, and the number of the translation they are of; nothing once
/// it ended.
fn offered(answer: &str) -> Option<(u64, serde_json::Value)> {
    let mut value = value(answer)?;
    let run = value["run"].as_u64().filter(|run| *run > 0)?;
    Some((run, value["batch"].take()))
}

/// One page being translated.
#[derive(Clone)]
struct Round {
    view: ICoreWebView2,
    /// The page's side, for as long as the page is this one.
    context: i64,
    environment: ICoreWebView2Environment,
    translator: Translator,
    folder: Rc<PathBuf>,
    packs: Rc<[&'static Pack]>,
    tell: Rc<dyn Fn(Told)>,
    shown: Rc<Cell<bool>>,
}

impl Round {
    fn ask(self, call: &str) {
        let view = self.view.clone();
        run_in(&view, self.context, call, move |answer| {
            // A page that went away, or that was put back, has nothing more to say.
            match offered(&answer) {
                // The page had all of it from before.
                Some((_, batch)) if batch.as_array().is_some_and(Vec::is_empty) => {
                    self.is_shown();
                    self.ask("sonariTranslate.next()");
                }
                Some((run, batch)) => self.translate(run, batch, false),
                None => {}
            }
        });
    }

    fn is_shown(&self) {
        if !self.shown.replace(true) {
            (self.tell)(Told::Shown);
        }
    }

    fn translate(self, run: u64, batch: serde_json::Value, again: bool) {
        let (translator, environment, folder, packs) = (self.translator.clone(), self.environment.clone(), self.folder.clone(), self.packs.clone());
        let texts = batch.clone();
        translator.translate(
            &environment,
            &folder,
            &packs,
            &texts,
            Box::new(move |done| match done {
                Some(done) => {
                    self.is_shown();
                    self.ask(&format!("sonariTranslate.give({run},{done})"));
                }
                // It ended in the middle, as it does when the computer sleeps: another is started.
                None if !again => self.translate(run, batch, true),
                None => {
                    run_in(&self.view, self.context, "sonariTranslate.stop()", |_| {});
                    (self.tell)(Told::Failed);
                }
            }),
        );
    }
}

fn run_in(view: &ICoreWebView2, context: i64, call: &str, done: impl FnOnce(String) + 'static) {
    let run = serde_json::json!({ "expression": call, "contextId": context, "returnByValue": true, "awaitPromise": true });
    ask_devtools(view, "Runtime.evaluate", &run.to_string(), done);
}

/// Hands `done` the world of Sonari's own in the page that `view` shows, where the page's scripts do
/// not reach.
pub(super) fn own_world(view: &ICoreWebView2, done: impl FnOnce(i64) + 'static) {
    let page = view.clone();
    ask_devtools(view, "Page.getFrameTree", "{}", move |tree| {
        let tree: serde_json::Value = serde_json::from_str(&tree).unwrap_or_default();
        let Some(frame) = tree["frameTree"]["frame"]["id"].as_str() else {
            return;
        };
        let world = serde_json::json!({ "frameId": frame, "worldName": READER_WORLD }).to_string();
        ask_devtools(&page, "Page.createIsolatedWorld", &world, move |made| {
            let made: serde_json::Value = serde_json::from_str(&made).unwrap_or_default();
            if let Some(context) = made["executionContextId"].as_i64() {
                done(context);
            }
        });
    });
}

impl Common {
    fn translator(&self, private: bool) -> Translator {
        self.translators.borrow_mut().entry(private).or_default().clone()
    }

    /// The translator of these windows' engine goes, with that or with the last of them.
    pub(super) fn end_translator(&self, private: bool) {
        let translator = self.translators.borrow_mut().remove(&private);
        if let Some(translator) = translator {
            translator.engine_lost();
        }
    }
}

impl Web {
    fn told(&self, id: u64) -> impl Fn(Told) + Clone + 'static + use<> {
        let tell = self.teller_of(id);
        move |told| tell(Note::Translation { id, told })
    }

    /// Asks page `id` what language it is in, once it has been still for `after` milliseconds.
    pub(in super::super) fn look_for_tongue(&self, id: u64, after: u32) {
        let Some(view) = self.view(id).cloned() else {
            return;
        };
        let tell = self.told(id);
        own_world(&view.clone(), move |context| {
            run_in(&view, context, &format!("{SCRIPT};sonariTranslate.look({after})"), move |answer| {
                if let Some(told) = tongue(&answer) {
                    tell(told);
                }
            });
        });
    }

    /// Has page `id` read in the language that `packs` end in, from now until it is put back.
    pub(in super::super) fn translate_page(&self, id: u64, packs: &[&'static Pack]) {
        let (Some(view), Some(environment)) = (self.view(id).cloned(), self.environment.clone()) else {
            return;
        };
        let translator = self.common.translator(self.private);
        // By name, for what the page knows already to be of the same languages.
        let by: Vec<String> = packs.iter().map(|pack| pack.id()).collect();
        let (folder, packs) = (Rc::new(self.common.packs.folder().to_path_buf()), Rc::from(packs));
        let tell: Rc<dyn Fn(Told)> = Rc::new(self.told(id));
        own_world(&view.clone(), move |context| {
            let round = Round { view, context, environment, translator, folder, packs, tell, shown: Rc::default() };
            round.ask(&format!("{SCRIPT};sonariTranslate.start('{}')", by.join(" ")));
        });
    }

    /// Page `id` is as it was written again.
    pub(in super::super) fn put_back_page(&self, id: u64) {
        let Some(view) = self.view(id).cloned() else {
            return;
        };
        own_world(&view.clone(), move |context| run_in(&view, context, "globalThis.sonariTranslate?.stop()", |_| {}));
    }

    /// Lets the translator go once it had nothing to do for a while. Called whenever the window
    /// wakes, and it has it wake for this.
    pub(in super::super) fn rest_translator(&self) {
        let Some(translator) = self.common.translators.borrow().get(&self.private).cloned() else {
            return;
        };
        let now = Instant::now();
        if self.common.rests.get().is_some_and(|at| at > now) {
            return;
        }
        let left = translator.rest(now);
        self.common.rests.set(left.map(|left| now + left));
        if let Some(left) = left {
            self.wake_in(left + Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_says_its_language_and_its_words() {
        let answer = r#"{"result":{"type":"object","value":{"says":"en-US","text":"Hello there","no":false}}}"#;
        assert_eq!(tongue(answer), Some(Told::Tongue { says: "en-US".into(), text: "Hello there".into(), kept: false }));
        assert_eq!((tongue(""), tongue(r#"{"result":{"type":"undefined"}}"#)), (None, None));
    }

    #[test]
    fn a_page_that_ended_or_broke_hands_over_nothing() {
        let more = r#"{"result":{"value":{"run":2,"batch":[[5,"Hello",false]]}}}"#;
        assert_eq!(offered(more), Some((2, serde_json::json!([[5, "Hello", false]]))));
        assert_eq!(offered(r#"{"result":{"value":{"run":0,"batch":[]}}}"#), None);
        // One that goes on with nothing in it had all of it from before.
        assert_eq!(offered(r#"{"result":{"value":{"run":2,"batch":[]}}}"#), Some((2, serde_json::json!([]))));
        assert_eq!(offered(r#"{"result":{"value":{"run":2,"batch":[]}},"exceptionDetails":{}}"#), None);
        assert_eq!(offered(""), None);
    }
}

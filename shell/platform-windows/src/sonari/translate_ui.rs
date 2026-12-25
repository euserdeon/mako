//! What the window does for translated pages: hearing what language a page is in, offering to have it
//! read in the person's, and doing so when they ask for it and never by itself. The card it is all chosen
//! on is `translate_card_ui.rs`. The page's side is `translate.js`; what goes in between is
//! `web_translate.rs`; which languages there are, and when Sonari speaks of them, is
//! [`shell_core::sonari::translate`].

use std::collections::HashMap;
use std::time::Instant;

use shell_core::i18n::{Language, fill};
use shell_core::sonari::settings::site_key;
use shell_core::sonari::translate::{self as tongues, Pack, Plan, Reader, TranslateSettings};
use shell_core::{SonariStrings, sonari::is_own_page};
use shell_ui::WebIcon;

use super::menus::{Action, Builder};
use super::prefs_places::Place;
use super::tells::News;
use super::translate_card::{Card, Geom};
use super::translate_packs::PackState;
use super::web::Told;
use super::{Damage, SonariApp};
use crate::app_window::MakoAppWindow;
use crate::windows_display_language;

/// A page that changed its address by itself is looked at once it has been still for this long, in
/// milliseconds.
const SETTLES: u32 = 900;

/// Where the translation of a page is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Stage {
    /// It is as it was written.
    #[default]
    Written,
    /// It is translated once the languages it takes are here.
    Fetching,
    /// None of it is in the other language yet.
    Working,
    Shown,
}

/// Why a page is not in the other language, though it was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Trouble {
    /// The translator could not do it: it is not tried again by itself.
    Page,
    /// What it takes did not come.
    Fetching,
}

/// What a line about translating does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TranslateAct {
    /// Opens the card of it all, or closes it.
    Card,
    /// Has the page in front read in the person's language at once, with the card open on it.
    Start,
    /// Shows it as it was written again.
    Original,
    /// Brings no more of its language.
    StopFetching,
    /// The page is in this language, whatever it says.
    From(&'static str),
    /// It is to be read in this one, and so are the next ones of its site in this tab.
    Into(&'static str),
    /// Pages in this one's language are left as they are, or not any more.
    NeverLanguage(bool),
    /// So are those of its site.
    NeverSite(bool),
    /// The languages on this computer.
    Languages,
}

/// What the Smart Search field shows of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Mark {
    #[default]
    None,
    /// The page can be translated.
    Offer,
    /// How much of its language is here.
    Fetching(f32),
    Working,
    Shown,
}

/// A page and its translation.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Met {
    pub from: Option<&'static str>,
    /// That is what the person said, and not the page.
    pub picked: bool,
    /// What it is read in, where the person chose another than their own for it.
    pub into: Option<&'static str>,
    /// It asks to be left as it is.
    kept: bool,
    pub stage: Stage,
    /// It was not looked at since what decides changed.
    due: bool,
    pub trouble: Option<Trouble>,
    /// The field told of it.
    told: bool,
}

/// What the person asked for in a tab, for the next pages of the same site in the same language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wish {
    site: Option<String>,
    from: &'static str,
    into: Option<&'static str>,
    on: bool,
}

/// The translation of the pages in a window.
#[derive(Default)]
pub(super) struct Translation {
    pub met: HashMap<u64, Met>,
    wishes: HashMap<u64, Wish>,
    /// The last changes of the packs that were seen.
    changes: u64,
    /// What decided the last time, and the language to read in that came of it.
    known: Option<(TranslateSettings, Language, &'static str)>,
    /// The card, while it is open, and where it was drawn.
    pub card: Option<Card>,
    pub card_geom: Option<Geom>,
}

/// What a tab takes along to another window.
pub(super) type Along = (Option<Met>, Option<Wish>);

impl Translation {
    pub(super) fn forget_tab(&mut self, id: u64) {
        self.lift(id);
    }

    pub(super) fn lift(&mut self, id: u64) -> Along {
        (self.met.remove(&id), self.wishes.remove(&id))
    }

    pub(super) fn take_in(&mut self, id: u64, (met, wish): Along) {
        self.met.extend(met.map(|met| (id, met)));
        self.wishes.extend(wish.map(|wish| (id, wish)));
    }

    /// Every page went with the engine; what was asked for stays.
    pub(super) fn engine_lost(&mut self) {
        self.met.clear();
    }
}

/// How the page in front stands, for the menus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TranslateNow {
    pub stage: Stage,
    pub from: Option<&'static str>,
    pub into: &'static str,
    /// The menus are written in title case, and the names of the languages are not.
    pub titled: bool,
}

impl TranslateNow {
    /// The language `code` as a line of the menus says it.
    pub(super) fn named(&self, t: &'static SonariStrings, code: &str) -> String {
        if self.titled { tongues::name_alone(t.tongues, code) } else { tongues::name_of(t.tongues, code).to_string() }
    }

    /// Whether the page in front can be had in the other language.
    fn can(&self) -> bool {
        self.stage == Stage::Written && self.from.is_some_and(|from| tongues::route(from, self.into).is_some())
    }

    /// The line that translates the page or puts it back. Where neither can be, the one that opens
    /// the card, to say what the page is in, only if `always`.
    pub(super) fn first_line(&self, b: &mut Builder, t: &'static SonariStrings, always: bool) {
        let mut line = |words: &str, icon: WebIcon, act: TranslateAct| {
            b.item(words, icon, None, Action::Translate(act));
        };
        match self.stage {
            Stage::Written if self.can() => line(&fill(t.tr_into, &[&self.named(t, self.into)]), WebIcon::Translate, TranslateAct::Start),
            Stage::Written if always => line(t.tr_open, WebIcon::Translate, TranslateAct::Card),
            Stage::Written => {}
            Stage::Fetching => line(t.tr_stop_fetch, WebIcon::Close, TranslateAct::StopFetching),
            Stage::Working | Stage::Shown => line(t.tr_original, WebIcon::Original, TranslateAct::Original),
        }
    }
}

impl SonariApp {
    /// What the person reads, as far as Sonari and Windows tell.
    pub(super) fn reader(&self) -> Reader {
        Reader::new(self.lang, windows_display_language())
    }

    /// The language pages are read in.
    pub(super) fn reads_in(&self) -> &'static str {
        match &self.translation.known {
            Some((set, lang, into)) if *lang == self.lang && *set == self.settings().translate => into,
            _ => self.settings().translate.target(self.reader()),
        }
    }

    pub(super) fn page_url(&self, id: u64) -> Option<&str> {
        self.tabs.get(id).map(|tab| tab.url.as_str()).filter(|url| !is_own_page(url))
    }

    /// The language page `id` is read in.
    pub(super) fn page_into(&self, id: u64) -> &'static str {
        self.translation.met.get(&id).and_then(|met| met.into).unwrap_or_else(|| self.reads_in())
    }

    /// The packs that page `id` takes.
    pub(super) fn page_route(&self, id: u64) -> Option<Vec<&'static Pack>> {
        tongues::route(self.translation.met.get(&id)?.from?, self.page_into(id))
    }

    // ----- What the page says -----

    /// Asks page `id` what language it is in, once it has been still for `after` milliseconds.
    pub(super) fn look_for_tongue(&self, id: u64, after: u32) {
        let there = self.page_url(id).is_some_and(|url| url.starts_with("http") || url.starts_with("file:"));
        if there && !self.errors.contains_key(&id) {
            self.web.look_for_tongue(id, after);
        }
    }

    /// The same of a page that ended loading: what it wrote by then may tell what it did not before.
    pub(super) fn look_again_for_tongue(&self, id: u64) {
        if self.translation.met.get(&id).is_none_or(|met| met.from.is_none()) {
            self.look_for_tongue(id, 0);
        }
    }

    /// Page `id` gave its place to another, or to itself anew.
    pub(super) fn translation_page_began(&mut self, id: u64) {
        if self.translation.met.remove(&id).is_some() {
            self.translation_changed();
        }
    }

    /// Page `id` went to another address with nothing loaded: what is in it now may be in another
    /// language. One being translated goes on being so.
    pub(super) fn translation_page_moved(&self, id: u64) {
        if self.translation.met.get(&id).is_none_or(|met| met.stage == Stage::Written) {
            self.look_for_tongue(id, SETTLES);
        }
    }

    /// What page `id` answered.
    pub(super) fn translation_said(&mut self, id: u64, told: Told) {
        if self.page_url(id).is_none() {
            return;
        }
        let met = self.translation.met.entry(id).or_default();
        match told {
            Told::Tongue { says, text, kept } if met.stage == Stage::Written => {
                (met.kept, met.due) = (kept, true);
                if !met.picked {
                    met.from = tongues::page_tongue(&says, &text);
                }
            }
            Told::Shown if met.stage == Stage::Working => met.stage = Stage::Shown,
            Told::Failed if matches!(met.stage, Stage::Working | Stage::Shown) => {
                (met.stage, met.trouble) = (Stage::Written, Some(Trouble::Page));
                if self.page_in_front() == Some(id) && self.translation.card.is_none() {
                    let words = self.strings().tr_failed;
                    self.say(words);
                }
            }
            _ => return,
        }
        self.translation_changed();
    }

    // ----- What is done about it -----

    /// What to do about page `id`.
    fn page_plan(&self, id: u64) -> Plan {
        let Some((met, url)) = self.translation.met.get(&id).zip(self.page_url(id)) else {
            return Plan::Quiet;
        };
        let site = !met.kept && self.settings().translates(url);
        met.from.map_or(Plan::Quiet, |from| self.settings().translate.plan(from, self.reader(), site))
    }

    /// Goes on translating where the person asked for it in this tab, the site and the language
    /// being the same; tells of any other page that it can be, once.
    fn consider(&mut self, id: u64) {
        let Some(met) = self.translation.met.get_mut(&id) else {
            return;
        };
        met.due = false;
        let (Some(from), Stage::Written, None) = (met.from, met.stage, met.trouble) else {
            return;
        };
        let site = self.page_url(id).and_then(site_key);
        let wish = self.translation.wishes.get(&id).filter(|wish| wish.site == site && wish.from == from).cloned();
        if let (Some(wish), Some(met)) = (&wish, self.translation.met.get_mut(&id)) {
            met.into = met.into.or(wish.into);
        }
        if wish.is_some_and(|wish| wish.on) && let Some(route) = self.page_route(id).filter(|route| self.web.packs().has(route)) {
            return self.translate_with(id, &route);
        }
        if self.page_plan(id) == Plan::Offer
            && let Some(met) = self.translation.met.get_mut(&id)
            && !std::mem::replace(&mut met.told, true)
            && !self.field_focused
        {
            self.reader.tells.tell(id, News::Translation, Instant::now());
            self.mark_chrome();
        }
    }

    fn translate_with(&mut self, id: u64, route: &[&'static Pack]) {
        self.web.translate_page(id, route);
        if let Some(met) = self.translation.met.get_mut(&id) {
            (met.stage, met.trouble) = (Stage::Working, None);
        }
        self.translation_changed();
    }

    pub(super) fn put_back(&mut self, id: u64) {
        if let Some(met) = self.translation.met.get_mut(&id) {
            let was = std::mem::replace(&mut met.stage, Stage::Written);
            if matches!(was, Stage::Working | Stage::Shown) {
                self.web.put_back_page(id);
            }
            self.translation_changed();
        }
    }

    pub(super) fn wish(&mut self, id: u64, on: bool) {
        let site = self.page_url(id).and_then(site_key);
        if let Some(Met { from: Some(from), into, .. }) = self.translation.met.get(&id).copied() {
            self.translation.wishes.insert(id, Wish { site, from, into, on });
        }
    }

    /// The person asked for page `id` to be translated: at once, or when what it takes is here.
    pub(super) fn translate_now(&mut self, id: u64) {
        let Some(route) = self.page_route(id) else {
            return;
        };
        self.wish(id, true);
        if self.web.packs().has(&route) {
            return self.translate_with(id, &route);
        }
        if let Some(met) = self.translation.met.get_mut(&id) {
            (met.stage, met.trouble) = (Stage::Fetching, None);
        }
        // Heard of through the packs' own changes from here on.
        self.web.packs().get(&route);
        self.translation_changed();
    }

    /// Brings no more of what page `id` takes.
    fn stop_fetching(&mut self, id: u64) {
        for pack in self.page_route(id).unwrap_or_default() {
            if self.web.packs().state(pack).is_under_way() {
                self.web.packs().cancel(pack);
            }
        }
        self.translation.wishes.remove(&id);
        self.put_back(id);
    }

    /// `change` is what the person says of page `id`: what it is in, or what to read it in. One that
    /// is seen in another language is turned again, where what that takes is here.
    fn turn_to(&mut self, id: u64, change: impl FnOnce(&mut Met)) {
        let stage = self.translation.met.get(&id).map(|met| met.stage).unwrap_or_default();
        if stage == Stage::Fetching {
            self.stop_fetching(id);
        }
        self.put_back(id);
        let met = self.translation.met.entry(id).or_default();
        change(met);
        met.trouble = None;
        let seen = matches!(stage, Stage::Working | Stage::Shown);
        match self.page_route(id).filter(|route| seen && self.web.packs().has(route)) {
            Some(_) => self.translate_now(id),
            None => self.wish(id, false),
        }
        self.translation_changed();
    }

    /// What is said of the page in front, in the field and on the card, is to be drawn again.
    pub(super) fn translation_changed(&mut self) {
        self.list_dirty |= self.translation.card.is_some();
        self.mark_chrome();
    }

    /// Does what a line of the menus says to the page in front.
    pub(super) fn translate_act(&mut self, window: &mut MakoAppWindow, act: TranslateAct) {
        match act {
            TranslateAct::Languages => return self.open_settings_at(window, Some(Place::Translation)),
            TranslateAct::Card => return self.toggle_translate_card(window),
            _ => {}
        }
        let Some(id) = self.page_in_front() else {
            return;
        };
        match act {
            TranslateAct::Start => {
                // The card opens on a page that is being turned already.
                self.translate_now(id);
                if self.translation.card.is_none() {
                    self.toggle_translate_card(window);
                }
            }
            TranslateAct::Original => {
                self.wish(id, false);
                self.put_back(id);
            }
            TranslateAct::StopFetching => self.stop_fetching(id),
            TranslateAct::From(from) => self.turn_to(id, |met| (met.from, met.picked) = (Some(from), true)),
            TranslateAct::Into(into) => self.turn_to(id, |met| met.into = Some(into)),
            TranslateAct::NeverLanguage(on) => {
                if let Some(from) = self.translation.met.get(&id).and_then(|met| met.from) {
                    self.prefs.settings.translate.leave(from, on);
                    self.left_alone(window, id, on);
                }
            }
            TranslateAct::NeverSite(on) => {
                if let Some(url) = self.page_url(id).map(str::to_string) {
                    self.prefs.settings.keep_language(&url, on);
                    self.left_alone(window, id, on);
                }
            }
            TranslateAct::Languages | TranslateAct::Card => {}
        }
    }

    /// Page `id` is one of those left as they are from now on, or not any more.
    fn left_alone(&mut self, window: &mut MakoAppWindow, id: u64, on: bool) {
        self.translation.wishes.remove(&id);
        if on {
            // Nothing more is said of it: there is nothing for the card to hang from either.
            self.close_translate_card();
            self.put_back(id);
        } else if let Some(met) = self.translation.met.get_mut(&id) {
            met.due = true;
        }
        self.settings_changed(window);
    }

    // ----- Following what changes -----

    /// Goes on with the pages that waited for a language, and has shown how it comes. Called
    /// whenever the window wakes: the packs wake it.
    pub(super) fn follow_packs(&mut self) {
        let changes = self.web.packs().changes();
        if std::mem::replace(&mut self.translation.changes, changes) == changes {
            return;
        }
        if self.is_settings() {
            return self.packs_changed_in_prefs();
        }
        if self.welcome.open() {
            self.list_dirty = true;
        }
        let waiting: Vec<u64> = self.translation.met.iter().filter(|(_, met)| met.stage == Stage::Fetching).map(|(id, _)| *id).collect();
        for id in waiting {
            let route = self.page_route(id).unwrap_or_default();
            match self.web.packs().standing(&route) {
                PackState::Ready => self.translate_with(id, &route),
                PackState::Failed => {
                    self.put_back(id);
                    self.translation.wishes.remove(&id);
                    if let Some(met) = self.translation.met.get_mut(&id) {
                        met.trouble = Some(Trouble::Fetching);
                    }
                    // The card says so itself.
                    if self.translation.card.is_none() {
                        let words = self.strings().tr_fetch_failed;
                        self.say(words);
                    }
                }
                // Given up, here or in another window.
                PackState::Missing => self.put_back(id),
                PackState::Waiting | PackState::Coming(_) => {}
            }
        }
        // One that was asked for goes on now that its language is here.
        for met in self.translation.met.values_mut() {
            met.due |= met.stage == Stage::Written;
        }
        if self.translate_mark() != Mark::None {
            self.translation_changed();
        }
    }

    /// Looks at what decides whether the page in front is translated, when any of it changed. A page
    /// behind waits until it is looked at: the translator works for what is seen.
    pub(super) fn sync_translation(&mut self) {
        let set = &self.settings().translate;
        if self.translation.known.as_ref().is_none_or(|(known, lang, _)| known != set || *lang != self.lang) {
            let into = set.target(self.reader());
            let known = (set.clone(), self.lang, into);
            let before = self.translation.known.replace(known).map(|(.., into)| into);
            let other = before.is_some_and(|before| before != into);
            let all: Vec<u64> = self.translation.met.keys().copied().collect();
            for id in all {
                if other && self.translation.met.get(&id).is_none_or(|met| met.into.is_none()) {
                    self.put_back(id);
                }
                if let Some(met) = self.translation.met.get_mut(&id) {
                    met.due = true;
                }
            }
            self.mark_chrome();
        }
        if let Some(id) = self.page_in_front()
            && self.translation.met.get(&id).is_some_and(|met| met.due)
        {
            self.consider(id);
        }
    }

    // ----- The Smart Search field and the menus -----

    pub(super) fn translate_mark(&self) -> Mark {
        let Some(id) = self.page_in_front() else {
            return Mark::None;
        };
        // The card hangs from it, whatever the page is in.
        let open = self.translation.card.as_ref().is_some_and(|card| card.tab == id);
        let Some(met) = self.translation.met.get(&id).copied().or(open.then(Met::default)) else {
            return Mark::None;
        };
        match met.stage {
            Stage::Written if !open && met.into.is_none() && self.page_plan(id) == Plan::Quiet => Mark::None,
            Stage::Written => Mark::Offer,
            Stage::Fetching => match self.web.packs().standing(&self.page_route(id).unwrap_or_default()) {
                PackState::Coming(here) => Mark::Fetching(here),
                _ => Mark::Fetching(0.0),
            },
            Stage::Working => Mark::Working,
            Stage::Shown => Mark::Shown,
        }
    }

    /// What the button in the field says when the pointer rests on it.
    pub(super) fn translate_tip(&self) -> Option<String> {
        let t = self.strings();
        let from = self.page_in_front().and_then(|id| self.translation.met.get(&id)?.from);
        let from = from.map_or("", |from| tongues::name_of(t.tongues, from));
        Some(match self.translate_mark() {
            Mark::None => return None,
            Mark::Offer => t.tip_translate.to_string(),
            Mark::Fetching(_) => fill(t.tr_fetching, &[&from]),
            Mark::Working => t.tip_translating.to_string(),
            Mark::Shown => fill(t.tip_translated, &[&from]),
        })
    }

    /// How the page in front stands, unless it is one of Sonari's own.
    pub(super) fn translate_state(&self) -> Option<TranslateNow> {
        let id = self.page_in_front()?;
        self.page_url(id)?;
        let met = self.translation.met.get(&id).copied().unwrap_or_default();
        Some(TranslateNow { stage: met.stage, from: met.from, into: self.page_into(id), titled: self.lang == Language::PtBr })
    }

    /// The settings are open and what they say of the languages changed.
    fn packs_changed_in_prefs(&mut self) {
        if self.on_translation_page() {
            self.prefs_changed();
            self.damage.mark(Damage::Full);
        }
    }
}

#[cfg(test)]
mod tests {
    use shell_core::sonari_strings_in;

    use super::*;

    fn now(stage: Stage) -> TranslateNow {
        TranslateNow { stage, from: Some("es"), into: "pt", titled: false }
    }

    #[test]
    fn a_line_that_can_translate_does_so_and_the_others_open_the_card() {
        let t = sonari_strings_in(Language::PtBr);
        let act = |now: TranslateNow| {
            let mut b = Builder::default();
            now.first_line(&mut b, t, true);
            b.actions.first().map(|(_, action)| action.clone())
        };
        assert_eq!(act(now(Stage::Written)), Some(Action::Translate(TranslateAct::Start)));
        for from in [None, Some("pt")] {
            assert_eq!(act(TranslateNow { from, ..now(Stage::Written) }), Some(Action::Translate(TranslateAct::Card)));
        }
    }

    #[test]
    fn the_pages_menu_has_one_line_that_turns_it_and_puts_it_back() {
        let t = sonari_strings_in(Language::EnUs);
        let first = |now: TranslateNow, always: bool| {
            let mut b = Builder::default();
            now.first_line(&mut b, t, always);
            b.entries.first().and_then(|entry| entry.label().map(|words| (words.to_string(), entry.is_interactive())))
        };
        assert_eq!(first(now(Stage::Written), false), Some(("Translate to Portuguese".into(), true)));
        assert_eq!(first(now(Stage::Shown), false), Some((t.tr_original.into(), true)));
        // In the person's own language there is nothing to do: the page's menu has no line for it.
        let own = TranslateNow { from: Some("pt"), ..now(Stage::Written) };
        assert_eq!((first(own, false), first(own, true)), (None, Some((t.tr_open.into(), true))));
    }
}

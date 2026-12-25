//! The page of the settings about pages in other languages: what language they are read in, when
//! Sonari speaks of it, and the languages on this computer, brought from here and taken away again.

use mako_ui::cupertino as cup;
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::settings::SonariSettings;
use shell_core::sonari::translate::{self as tongues, HUB, Pack, Reader, TranslateSettings, megabytes};
use shell_ui::{GlassMenuIcon, WebIcon};

use super::menus::{Action, Builder};
use super::prefs::{Control, Key, Row, button, group, toggle};
use super::prefs_list::{Entry, List, Mark, Names, Order};
use super::prefs_lists::{Facts, Page};
use super::prefs_places::Place;
use super::translate_packs::{PackState, together};
use super::{Damage, SonariApp};
use crate::app_window::MakoAppWindow;

/// How many languages a submenu has at most: all of them would be taller than the screen.
const IN_A_MENU: usize = 16;

/// The packs that are here or on their way.
pub(super) type Known = [(&'static Pack, PackState)];

fn state_of(known: &Known, pack: &Pack) -> PackState {
    known.iter().find(|(one, _)| *one == pack).map_or(PackState::Missing, |(_, state)| *state)
}

/// How the packs that `from` takes to be read in `into` stand, and what of them there is still to
/// download, in bytes.
pub(super) fn standing(known: &Known, from: &str, into: &str) -> (PackState, u64) {
    let route = tongues::route(from, into).unwrap_or_default();
    let packs: Vec<(&Pack, PackState)> = route.iter().map(|&pack| (pack, state_of(known, pack))).collect();
    let left = packs.iter().filter(|(_, state)| *state != PackState::Ready).map(|(pack, _)| pack.packed()).sum();
    (together(&packs), left)
}

/// The languages there are to read in, by name.
fn target_codes(t: &SonariStrings) -> Vec<&'static str> {
    tongues::by_name(t.tongues, &tongues::targets())
}

/// What the choice of those says, first the language read in where none is chosen, and which one it is
/// now.
fn targets(set: &SonariSettings, t: &SonariStrings, reader: Reader) -> (Vec<String>, usize) {
    let own = TranslateSettings::default().target(reader);
    let all = target_codes(t);
    let now = set.translate.into.as_deref().and_then(|into| all.iter().position(|code| *code == into)).map_or(0, |n| n + 1);
    let first = fill(if reader.of_windows { t.tr_as_windows } else { t.tr_as_sonari }, &[&tongues::name_of(t.tongues, own)]);
    (std::iter::once(first).chain(all.iter().map(|code| tongues::name_alone(t.tongues, code))).collect(), now)
}

/// What the entry of a language, or of a pack left from another choice, says and does.
fn entry(t: &SonariStrings, id: String, title: String, (state, left): (PackState, u64), size: u64, needed: bool) -> Entry {
    let mb = |bytes: u64| fill(t.tr_megabytes, &[&megabytes(bytes)]);
    let press = |words: &str| Some(Control::Button(words.to_string()));
    let (detail, control) = match state {
        PackState::Ready if needed => (fill(t.tr_used, &[&megabytes(size)]), Some(Control::Info(t.tr_needed.to_string()))),
        PackState::Ready => (fill(t.tr_used, &[&megabytes(size)]), press(t.menu_remove)),
        PackState::Coming(here) => {
            let got = (left as f64 * f64::from(here)) as u64;
            (fill(t.download_progress_open, &[&mb(got), &mb(left)]), press(t.ask_cancel))
        }
        PackState::Waiting => (t.tr_waiting.to_string(), press(t.ask_cancel)),
        PackState::Failed => (t.tr_did_not.to_string(), press(t.download_retry)),
        PackState::Missing => (mb(left), press(t.tr_download)),
    };
    Entry { detail, control, part: usize::from(state != PackState::Ready), ..Entry::new(id, Mark::Glyph(cup::GLOBE), title) }
}

pub(super) fn page(facts: &Facts<'_>) -> Page {
    let (t, set, known) = (facts.t, facts.set, &facts.about.packs[..]);
    let into = set.translate.target(facts.about.reader);
    let (choices, now) = targets(set, t, facts.about.reader);
    let mut groups = vec![group(
        "",
        vec![
            Row::new(Key::TranslateInto, t.tr_read_in, Control::Choice(choices, now)),
            toggle(Key::TranslateOffer, t.translate, !set.translate.quiet).noted(t.tr_offer_detail),
        ],
    )];
    if !set.translate.never.is_empty() {
        let rows = set.translate.never.iter().enumerate().map(|(n, code)| button(Key::TranslateAgain(n), &tongues::name_alone(t.tongues, code), t.menu_remove));
        groups.push(group(t.tr_never_title, rows.collect()));
    }
    // A line stays the same one whatever comes: they are kept by code and only shown by name.
    let codes = set.translate.sources(facts.about.reader);
    let size = |code: &str| tongues::route(code, into).and_then(|route| route.first().map(|pack| pack.size())).unwrap_or_default();
    let through = into != HUB && codes.iter().any(|code| *code != HUB && standing(known, code, into).0 == PackState::Ready);
    let mut entries: Vec<Entry> = codes
        .iter()
        .map(|code| entry(t, (*code).to_string(), tongues::name_alone(t.tongues, code), standing(known, code, into), size(code), through && *code == HUB))
        .collect();
    let used = tongues::needed(&codes, into);
    entries.extend(known.iter().filter(|(pack, _)| !used.contains(pack)).map(|(pack, state)| {
        let title = fill(t.tr_pair, &[&tongues::name_alone(t.tongues, pack.from), &tongues::name_of(t.tongues, pack.into)]);
        entry(t, pack.id(), title, (*state, pack.packed()), pack.size(), false)
    }));
    // In the order of the alphabet of the language, which that of the letters' numbers is not.
    let ranked = tongues::by_name(t.tongues, &codes);
    for one in &mut entries {
        let rank = ranked.iter().position(|code| *code == one.id).unwrap_or(ranked.len());
        one.last = -(rank as i64);
    }
    let names = Names { one: t.tr_count_one, many: t.tr_count, search: t.tr_search, empty: "", empty_detail: "", glyph: cup::GLOBE };
    let mut list = List::new(names, entries);
    list.parts = vec![t.tr_here.to_string(), t.tr_more.to_string()];
    list.orders = vec![Order::Recent];
    let about = format!("{} {}", t.tr_intro, t.tr_made_by);
    Page { title: t.translation.to_string(), about, groups, list: Some(list), ..Page::default() }
}

/// The languages there are to translate from, for the search of the settings.
pub(super) fn found<'a>(facts: &'a Facts<'_>) -> impl Iterator<Item = (Place, String, String)> + 'a {
    let into = facts.set.translate.target(facts.about.reader);
    let t = facts.t;
    tongues::by_name(t.tongues, &facts.set.translate.sources(facts.about.reader)).into_iter().map(move |code| {
        let ready = standing(&facts.about.packs, code, into).0 == PackState::Ready;
        (Place::Translation, tongues::name_alone(t.tongues, code), if ready { t.tr_here } else { t.translation }.to_string())
    })
}

/// The languages to read in as a menu: Sonari's own and the commonest at hand, with the one chosen,
/// and the rest by the alphabet in submenus that fit on the screen.
fn targets_menu(codes: &[&str], choices: &[String], now: usize) -> Builder {
    let mut menu = Builder::default();
    let line = |menu: &mut Builder, n: usize| {
        let icon = n.checked_sub(1).map_or(WebIcon::Globe.into(), |n| GlassMenuIcon::tongue(codes[n]));
        menu.item_with(&choices[n], icon, None, Action::Pref(Key::TranslateInto, n), n == now, true);
    };
    line(&mut menu, 0);
    menu.separator();
    let at_hand = |n: usize| n == now || tongues::POPULAR.contains(&codes[n - 1]);
    let (near, rest): (Vec<usize>, Vec<usize>) = (1..choices.len()).partition(|&n| at_hand(n));
    for n in near {
        line(&mut menu, n);
    }
    menu.separator();
    for some in rest.chunks(rest.len().div_ceil(rest.len().div_ceil(IN_A_MENU).max(1)).max(1)) {
        let (Some(&first), Some(&last)) = (some.first(), some.last()) else { continue };
        menu.submenu(&format!("{} \u{2013} {}", choices[first], choices[last]), WebIcon::Letters, |menu| {
            for &n in some {
                line(menu, n);
            }
        });
    }
    menu
}

impl SonariApp {
    pub(super) fn on_translation_page(&self) -> bool {
        self.prefs_nav.place == Place::Translation
    }

    /// Opens the languages to read in under their pop-up.
    pub(super) fn open_targets(&mut self) -> bool {
        let page = self.prefs_page();
        let Some(Control::Choice(choices, now)) = page.row(Key::TranslateInto, self.strings()).map(|row| row.control) else {
            return false;
        };
        let Some(rect) = self.prefs_geom(&page).control(Key::TranslateInto) else {
            return false;
        };
        let menu = targets_menu(&target_codes(self.strings()), &choices, now);
        self.prefs_nav.leave_fields();
        self.menu_below(rect, menu);
        true
    }

    /// The `n`th of those languages is the one from now on.
    pub(super) fn choose_target(&mut self, n: usize) {
        let all = target_codes(self.strings());
        self.prefs.settings.translate.into = n.checked_sub(1).and_then(|n| all.get(n)).map(|code| (*code).to_string());
    }

    /// The button of the `n`th line of the languages: brings it, stops that, or takes it away.
    pub(super) fn press_language(&mut self, n: usize) {
        let page = self.prefs_page();
        let Some(id) = page.list.as_ref().and_then(|list| list.entries.get(n)).map(|entry| entry.id.clone()) else {
            return;
        };
        let packs = self.web.packs().clone();
        // One left from when pages were read in another language.
        if let Some(pack) = id.split_once('-').and_then(|(from, into)| tongues::pack(from, into)) {
            match packs.state(pack) {
                PackState::Ready | PackState::Failed => packs.remove(pack),
                state if state.is_under_way() => packs.cancel(pack),
                _ => {}
            }
        } else {
            let into = self.reads_in();
            let route = tongues::route(&id, into).unwrap_or_default();
            match packs.standing(&route) {
                // What is only English's own stays for the others.
                PackState::Ready => route.first().into_iter().for_each(|pack| packs.remove(pack)),
                state if state.is_under_way() => self.stop_language(&id),
                _ => packs.get(&route),
            }
        }
        self.prefs_changed();
        self.damage.mark(Damage::Full);
    }

    /// Brings no more of what `from` takes, leaving what another language on its way takes too.
    pub(super) fn stop_language(&self, from: &str) {
        let (packs, into) = (self.web.packs(), self.reads_in());
        let route = tongues::route(from, into).unwrap_or_default();
        let others = packs.known().into_iter().any(|(pack, state)| state.is_under_way() && !route.contains(&pack));
        for (n, pack) in route.iter().enumerate() {
            if packs.state(pack).is_under_way() && (n == 0 || !others) {
                packs.cancel(pack);
            }
        }
    }

    /// Pages in the `n`th of the languages left alone are translated again.
    pub(super) fn translate_again(&mut self, window: &mut MakoAppWindow, n: usize) {
        if let Some(code) = self.prefs.settings.translate.never.get(n).cloned() {
            self.prefs.settings.translate.leave(&code, false);
            self.settings_changed(window);
        }
    }
}

#[cfg(test)]
mod tests {
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_ui::GlassMenuEntry;

    use super::super::prefs_list::ListState;
    use super::super::prefs_lists::tests::Sample;
    use super::*;

    fn t() -> &'static SonariStrings {
        sonari_strings_in(Language::EnUs)
    }

    fn sample(into: &str, known: &[(&str, &str, PackState)]) -> Sample {
        let mut sample = Sample::default();
        sample.about.reader = Reader::new(Language::PtBr, "pt-BR");
        sample.set.translate.into = Some(into.to_string());
        sample.about.packs = known.iter().map(|(from, into, state)| (tongues::pack(from, into).expect("listed"), *state)).collect();
        sample
    }

    fn line(page: &Page, id: &str) -> Entry {
        let list = page.list.as_ref().expect("a list");
        list.entries[list.find(id).unwrap_or_else(|| panic!("no {id}"))].clone()
    }

    fn says(entry: &Entry) -> &str {
        match entry.control.as_ref().expect("a control") {
            Control::Button(words) | Control::Info(words) => words,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn each_language_says_how_it_is_and_what_can_be_done() {
        use PackState::*;
        let sample = sample("pt", &[("es", "en", Ready), ("en", "pt", Ready), ("fr", "en", Coming(0.5)), ("de", "en", Waiting), ("it", "en", Failed), ("en", "fr", Ready)]);
        let page = page(&sample.facts(t()));
        for (id, words, part) in [("es", t().menu_remove, 0), ("en", t().tr_needed, 0), ("fr", t().ask_cancel, 1), ("de", t().ask_cancel, 1), ("it", t().download_retry, 1), ("ja", t().tr_download, 1), ("en-fr", t().menu_remove, 0)] {
            let entry = line(&page, id);
            assert_eq!((says(&entry), entry.part), (words, part), "{id}");
            assert!(!entry.title.is_empty() && !entry.detail.is_empty(), "{id}");
        }
        assert_eq!(line(&page, "en-fr").title, "English to French");
        // Only what is not here is told as still to come.
        let own = megabytes(tongues::pack("ja", "en").expect("listed").packed());
        assert_eq!(line(&page, "ja").detail, format!("{own} MB"));
        assert!(line(&page, "fr").detail.contains(" of "));
        // The language read in is not one to translate from.
        assert!(page.list.as_ref().is_some_and(|list| list.find("pt").is_none()));
    }

    #[test]
    fn english_can_go_once_nothing_goes_through_it() {
        let alone = sample("pt", &[("en", "pt", PackState::Ready)]);
        assert_eq!(says(&line(&page(&alone.facts(t())), "en")), t().menu_remove);
        // Read in English, each language is one pack, and none of them is English.
        let english = sample("en", &[("es", "en", PackState::Ready)]);
        let page = page(&english.facts(t()));
        assert_eq!(says(&line(&page, "es")), t().menu_remove);
        assert!(page.list.as_ref().is_some_and(|list| list.find("en").is_none()));
    }

    #[test]
    fn the_list_goes_by_the_alphabet_and_a_line_stays_itself() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            let (before, after) = (sample("pt", &[]), sample("pt", &[("es", "en", PackState::Ready), ("en", "pt", PackState::Ready)]));
            let (mut one, two) = (page(&before.facts(t)), page(&after.facts(t)));
            let ids = |page: &Page| page.list.as_ref().map(|list| list.entries.iter().map(|entry| entry.id.clone()).collect::<Vec<_>>());
            assert_eq!(ids(&one), ids(&two), "a press goes to the line it was on");
            let list = one.list.as_mut().expect("a list");
            list.arrange(&ListState::default());
            let shown: Vec<&'static str> = list.lines().map(|n| tongues::sources("pt").into_iter().find(|code| *code == list.entries[n].id).expect("a language")).collect();
            assert_eq!(shown, tongues::by_name(t.tongues, &tongues::sources("pt")), "{lang:?}");
        }
    }

    #[test]
    fn what_was_left_alone_is_listed_only_when_there_is_some() {
        let mut sample = sample("pt", &[]);
        assert_eq!(page(&sample.facts(t())).groups.len(), 1);
        sample.set.translate.leave("es", true);
        let page = page(&sample.facts(t()));
        assert_eq!(page.row(Key::TranslateAgain(0), t()).map(|row| row.label), Some("Spanish".into()));
    }

    #[test]
    fn a_language_sonari_does_not_speak_is_taken_from_windows() {
        let (t, set) = (t(), SonariSettings::default());
        let first = |speaks, windows| targets(&set, t, Reader::new(speaks, windows)).0.remove(0);
        assert_eq!(first(Language::EnUs, "ja-JP"), "Windows’ language (Japanese)");
        assert_eq!(first(Language::EnUs, "en-GB"), "Sonari’s language (English)");
        assert_eq!(first(Language::PtBr, "ja-JP"), "Sonari’s language (Portuguese)");
        let mut sample = Sample::default();
        sample.about.reader = Reader::new(Language::EnUs, "ja-JP");
        let page = page(&sample.facts(t));
        let list = page.list.expect("the languages");
        assert!(list.entries.iter().any(|entry| entry.id == "en") && list.entries.iter().all(|entry| entry.id != "ja"));
    }

    #[test]
    fn every_language_to_read_in_is_in_a_menu_that_fits_on_a_screen() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for into in [None, Some("pt"), Some("sq")] {
                let mut set = SonariSettings::default();
                set.translate.into = into.map(str::to_string);
                let (choices, now) = targets(&set, t, Reader::new(Language::PtBr, "pt-BR"));
                assert_eq!(now == 0, into.is_none());
                let menu = targets_menu(&target_codes(t), &choices, now);
                let ticked = |entries: &[GlassMenuEntry]| entries.iter().filter(|entry| matches!(entry, GlassMenuEntry::Item { checked: true, .. })).count();
                assert_eq!(ticked(&menu.entries), 1, "the one chosen is at hand");
                assert_eq!(menu.actions.len(), choices.len(), "each once");
                assert!(menu.entries.len() <= 22, "{lang:?}: {}", menu.entries.len());
                for entry in &menu.entries {
                    if let GlassMenuEntry::Submenu { items, label, .. } = entry {
                        assert!(items.len() <= IN_A_MENU && ticked(items) == 0, "{label}");
                    }
                }
            }
        }
    }
}

//! Sonari's words in every language, where they are drawn: in the settings, the questions, the
//! popovers and the reports, none is cut short.

use std::time::Instant;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::text::TextEngine;
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::text_field::TextField;
use shell_core::i18n::{sonari_strings_in, with_language};
use shell_core::sonari::privacy::{Entry, Summary};
use shell_core::sonari::settings::{PermissionKind, SonariSettings};
use shell_core::sonari::update::{Stage, Trouble, Version};
use shell_core::{GlassProfile, Language};
use shell_ports::FontSourcePort;

use super::dialog::{self, Ask, AskKind, Login, Sheet};
use super::errors::{self, PageError};
use super::favorites::{FavoriteAsk, Takes};
use super::tab_groups::GroupAsk;
use super::find::{self, FindBar};
use super::prefs::{self, About, KeysAsk, Pane};
use super::prefs_form::{self, PrefsView, Shape, WIDTH};
use super::prefs_work::{Gone, RemoveAsk};
use super::prefs_list::ListState;
use super::prefs_lists::Page;
use super::prefs_page_tests::{self, Shot, at_rest};
use super::prefs_places::Place;
use super::privacy_panel::{self, PanelState, Standing};
use super::privacy_sheet::{self, SheetState};
use super::scene::Scene;
use super::site_panel::{self, SitePanel};
use super::translate_card;
use crate::finder_fonts::Win32FontSource;

const SITE: &str = "https://example.com/";

fn texts() -> TextEngine {
    TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts())
}

/// What `draw` cuts short on a canvas of `w` by `h`.
fn cut(text: &mut TextEngine, w: f32, h: f32, draw: impl FnOnce(&mut Canvas<'_>, &mut TextEngine)) -> Vec<String> {
    let (w, h) = (w.ceil() as usize, h.ceil() as usize);
    let mut px = vec![0u32; w * h];
    text.watch_cut();
    draw(&mut Canvas::new(&mut px, w, h), text);
    text.take_cut()
}

/// Everything that is cut, of all the languages at once.
fn none(all: &[String]) {
    assert!(all.is_empty(), "{}", all.join("\n"));
}

#[test]
fn the_settings() {
    let mut all = Vec::new();
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let version = Version { major: 1, minor: 14, patch: 10 };
    let mut stages = vec![Stage::Unknown, Stage::Looking, Stage::Newest, Stage::Found { version, size: 99_983_488 }];
    stages.extend([Stage::Coming { version, got: 42_000_000, size: 99_983_488 }, Stage::Ready { version }]);
    stages.extend([Trouble::Offline, Trouble::Unavailable, Trouble::Untrusted, Trouble::Folder].map(Stage::Failed));
    let shown = Pane::ALL.into_iter().flat_map(|pane| {
        // The updates are said in one section alone.
        let stages = if pane == Pane::About { stages.clone() } else { vec![Stage::Unknown] };
        stages.into_iter().map(move |stage| (pane, stage))
    });
    let shown: Vec<_> = shown.collect();
    for (lang, (pane, update)) in Language::ALL.into_iter().flat_map(|lang| shown.iter().map(move |shown| (lang, *shown))) {
        let t = sonari_strings_in(lang);
        let about = About {
            sonari: "1.4.0".into(),
            engine: "143.0.3650.80".into(),
            browsers: vec![t.browser_edge.into()],
            update,
            update_checked: "12:45 PM".into(),
            ..About::default()
        };
        let page = Page { title: pane.label(t).to_string(), groups: prefs::groups(pane, &SonariSettings::default(), t, &about), ..Page::default() };
        let state = ListState::default();
        let tall = prefs_form::wanted(&mut scene.text, &page, t, 1.0);
        let area = RectF::new(0.0, 0.0, WIDTH, tall);
        let shape = Shape { scroll: 0.0, side_scroll: 0.0, inside: false, searching: false, state: &state, undo: false, end: 0.0 };
        let geom = prefs_form::lay_out(&mut scene.text, area, 1.0, &page, &shape, t);
        let (icons, search) = (std::collections::HashMap::new(), TextField::new("", 10));
        let view = PrefsView { update_waits: update.is_waiting(), ..at_rest(pane, &page, &geom, &state, &search, &icons, t) };
        let mut px = vec![0u32; WIDTH as usize * tall as usize];
        scene.text.watch_cut();
        scene.draw_prefs(&mut Canvas::new(&mut px, WIDTH as usize, tall as usize), area, &view, &ThemeTokens::light(), 1.0);
        all.extend(scene.text.take_cut().into_iter().map(|words| format!("{lang:?} {pane:?}: {words}")));
    }
    none(&all);
}

/// What is cut in the lists and on the pages, in `lang` and at two scales.
fn cut_of_the_lists(lang: Language) -> Vec<String> {
    let (t, mut all) = (sonari_strings_in(lang), Vec::new());
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let (full, none) = (prefs_page_tests::sample(12, 12), super::prefs_lists::tests::Sample::default());
    for place in prefs_page_tests::places() {
        for (sample, undo) in [(&full, true), (&none, false)] {
            let mut shot = Shot { undo, said: undo.then_some(t.list_removed), ..Shot::of(sample, place.clone()) };
            if undo {
                shot.state.adding = Some(TextField::new("x", 200));
                shot.state.wrong = true;
            }
            for choosing in [false, true] {
                if choosing {
                    shot.state.choose(true, true);
                }
                // At 150% the letters are rounded up to a whole pixel, and what is around them is not.
                for s in [1.0f32, 1.5] {
                    scene.text.watch_cut();
                    shot.draw(&mut scene, t, ((WIDTH * s) as usize, (1500.0 * s) as usize), s, false);
                    all.extend(scene.text.take_cut().into_iter().map(|words| format!("{lang:?} {place:?} at {s}: {words}")));
                }
            }
        }
    }
    all
}

#[test]
fn the_lists_and_pages_of_the_settings() {
    let all: Vec<String> = std::thread::scope(|scope| {
        let each: Vec<_> = Language::ALL.into_iter().map(|lang| scope.spawn(move || cut_of_the_lists(lang))).collect();
        each.into_iter().flat_map(|one| one.join().unwrap()).collect()
    });
    // What is set for a site is told in as many words as were set.
    none_but(&all, &["https://wiki", ", +1"]);
}

/// What is cut on the pages of the apps, and in what is asked about one, in `lang` and at two scales.
fn cut_of_the_apps(lang: Language) -> Vec<String> {
    let (t, mut all) = (sonari_strings_in(lang), Vec::new());
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let (mut full, bare) = (prefs_page_tests::sample(2, 2), super::prefs_lists::tests::Sample::default());
    let mut look = |sample: &super::prefs_lists::tests::Sample, place: Place| {
        for s in [1.0, 1.5] {
            let shot = Shot::of(sample, place.clone());
            let size = shot.window(&mut scene, t, s);
            scene.text.watch_cut();
            shot.draw(&mut scene, t, size, s, false);
            all.extend(scene.text.take_cut().into_iter().map(|words| format!("{lang:?} {s} {place:?}: {words}")));
        }
    };
    look(&bare, Place::Pane(Pane::Apps));
    look(&full, Place::App("a2".into()));
    // The button of the keys and what is under it, as each choosing of them leaves it.
    for (ask, taken) in [(KeysAsk::No, true), (KeysAsk::Asking, false), (KeysAsk::Unfit, false), (KeysAsk::Others("example.com".into()), false)] {
        (full.about.app_keys, full.about.app_keys_taken) = (ask, taken);
        look(&full, Place::App("a1".into()));
    }
    let gone = [true, false].into_iter().flat_map(|own| [Gone::App { own }, Gone::AppData { own }]);
    for (what, s) in gone.flat_map(|what| [1.0, 1.5].map(|s| (what, s))) {
        let kind = AskKind::Remove(RemoveAsk { what, ids: vec!["a1".into()], name: "example.com".into() });
        let ask = Ask { request: 1, tab: 1, url: SITE.into(), origin: "example.com".into(), kind, message: String::new() };
        let sheet = Sheet::new(ask, Instant::now());
        let words = with_language(lang, || dialog::words(t, &sheet.ask));
        let (w, h) = (700.0 * s, 460.0 * s);
        let geom = dialog::geometry(&mut scene.text, &words, &sheet, w, h, s);
        let found = cut(&mut scene.text, w, h, |canvas, text| {
            dialog::draw(canvas, text, &words, &sheet, &geom, None, false, &ThemeTokens::light(), GlassProfile::default(), s);
        });
        let lines = geom.title.iter().chain(&geom.message).filter(|(line, _)| line.ends_with('…')).map(|(line, _)| line.clone());
        all.extend(found.into_iter().chain(lines).map(|words| format!("{lang:?} {s} {:?}: {words}", sheet.ask.kind)));
    }
    all
}

#[test]
fn the_pages_and_questions_of_the_apps() {
    let all: Vec<String> = std::thread::scope(|scope| {
        let each: Vec<_> = Language::ALL.into_iter().map(|lang| scope.spawn(move || cut_of_the_apps(lang))).collect();
        each.into_iter().flat_map(|one| one.join().unwrap()).collect()
    });
    none(&all);
}

/// Everything cut but for what is as long as a person's own choices make it.
fn none_but(all: &[String], may: &[&str]) {
    let left: Vec<String> = all.iter().filter(|line| !may.iter().any(|may| line.contains(may))).cloned().collect();
    none(&left);
}

#[test]
fn the_questions() {
    let mut text = texts();
    let mut all = Vec::new();
    let login = |update| Login { origin: SITE.into(), username: "ana@example.com".into(), password: "-".into(), update };
    let favorite = |ask| AskKind::Favorite(ask);
    let name = || "receitas".to_string();
    let mut kinds: Vec<AskKind> = PermissionKind::ALL.map(AskKind::Permission).to_vec();
    kinds.extend([
        AskKind::Alert,
        AskKind::Confirm,
        AskKind::Prompt { default: String::new() },
        AskKind::Leave,
        AskKind::SignIn,
        AskKind::Install,
        AskKind::Shortcut,
        AskKind::Engine(None),
        AskKind::Engine(Some(shell_core::sonari::settings::CustomEngine { name: name(), address: SITE.into() })),
        AskKind::Remove(RemoveAsk { what: Gone::Extensions, ids: vec![name()], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::Extensions, ids: vec![name(); 12], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::Data, ids: vec![name()], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::Data, ids: vec![name(); 12], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::Profile, ids: vec![name()], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::LastProfile, ids: vec![name()], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::App { own: true }, ids: vec![name()], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::App { own: false }, ids: vec![name()], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::AppData { own: true }, ids: vec![name()], name: name() }),
        AskKind::Remove(RemoveAsk { what: Gone::AppData { own: false }, ids: vec![name()], name: name() }),
        AskKind::OpenApp { app: "spotify".into(), site: SITE.into() },
        favorite(FavoriteAsk::Add { folder: 0 }),
        favorite(FavoriteAsk::Edit { id: 1, name: name(), address: SITE.into() }),
        favorite(FavoriteAsk::Rename { id: 1, name: name() }),
        favorite(FavoriteAsk::NewFolder { folder: 0, name: name(), takes: Takes::Nothing }),
        favorite(FavoriteAsk::Delete { id: 1, name: name(), pages: 12 }),
        favorite(FavoriteAsk::OpenMany { pages: vec![SITE.into(); 30] }),
        AskKind::Group(GroupAsk { id: 1, name: name(), first: SITE.into(), others: 0 }),
        AskKind::Group(GroupAsk { id: 1, name: name(), first: SITE.into(), others: 1 }),
        AskKind::Group(GroupAsk { id: 1, name: name(), first: SITE.into(), others: 12 }),
        AskKind::Files,
        AskKind::Help,
        AskKind::Downloads { files: 1, kept: false },
        AskKind::Downloads { files: 3, kept: true },
        AskKind::Restart { files: true, private: true },
        AskKind::Password(login(false)),
        AskKind::Password(login(true)),
    ]);
    for (lang, kind) in Language::ALL.into_iter().flat_map(|lang| kinds.iter().map(move |kind| (lang, kind.clone()))) {
        let ask = Ask { request: 1, tab: 1, url: SITE.into(), origin: "example.com".into(), kind, message: "example".into() };
        let sheet = Sheet::new(ask, Instant::now());
        let words = with_language(lang, || dialog::words(sonari_strings_in(lang), &sheet.ask));
        let geom = dialog::geometry(&mut text, &words, &sheet, 1000.0, 760.0, 1.0);
        let found = cut(&mut text, 1000.0, 760.0, |canvas, text| {
            dialog::draw(canvas, text, &words, &sheet, &geom, None, false, &ThemeTokens::light(), GlassProfile::default(), 1.0);
        });
        let lines = geom.title.iter().chain(&geom.message).filter(|(line, _)| line.ends_with('…')).map(|(line, _)| line.clone());
        all.extend(found.into_iter().chain(lines).map(|words| format!("{lang:?} {:?}: {words}", sheet.ask.kind)));
    }
    none(&all);
}

/// What the question mark of each section tells is read whole, in the window as it is meanwhile.
#[test]
fn the_help_of_the_settings() {
    let mut text = texts();
    let mut all = Vec::new();
    let full = prefs_page_tests::sample(3, 3);
    for (lang, place) in Language::ALL.into_iter().flat_map(|lang| prefs_page_tests::places().into_iter().map(move |place| (lang, place))) {
        let t = sonari_strings_in(lang);
        let message = super::prefs_lists::page(&place, &full.facts(t)).help;
        if message.is_empty() {
            continue;
        }
        let ask = Ask { request: 0, tab: 1, url: String::new(), origin: place.pane().label(t).into(), kind: AskKind::Help, message };
        let sheet = Sheet::new(ask, Instant::now());
        let words = dialog::words(t, &sheet.ask);
        let (w, h) = (WIDTH, super::prefs_window::SHEET_ROOM);
        let geom = dialog::geometry(&mut text, &words, &sheet, w, h, 1.0);
        assert!(geom.secondary.is_none() && geom.panel.y >= 0.0 && geom.panel.bottom() <= h, "{lang:?} {place:?} {:?}", geom.panel);
        assert_eq!(sheet.escape(), sheet.answer(dialog::Part::Primary).unwrap());
        let found = cut(&mut text, w, h, |canvas, text| {
            dialog::draw(canvas, text, &words, &sheet, &geom, None, false, &ThemeTokens::light(), GlassProfile::default(), 1.0);
        });
        let lines = geom.message.iter().filter(|(line, _)| line.ends_with('…')).map(|(line, _)| line.clone());
        all.extend(found.into_iter().chain(lines).map(|words| format!("{lang:?} {place:?}: {words}")));
    }
    none(&all);
}

#[test]
fn the_site_panel() {
    let mut text = texts();
    let mut all = Vec::new();
    for (lang, secure) in Language::ALL.into_iter().flat_map(|lang| [(lang, true), (lang, false)]) {
        let t = sonari_strings_in(lang);
        let panel = SitePanel {
            tab: 1,
            url: SITE.into(),
            site: "example.com".into(),
            secure,
            cookies: Some(31),
            expanded: true,
            hover: None,
            focus: None,
            scroll: 0.0,
            said: Some(t.site_cleared),
            reads: Some(true),
            flip: Default::default(),
        };
        let geom = site_panel::geometry(&mut text, t, &panel, &SonariSettings::default(), &PermissionKind::ALL, RectF::new(300.0, 10.0, 600.0, 36.0), (1400.0, 1000.0), 1.0);
        let found = with_language(lang, || {
            cut(&mut text, geom.layer.width, geom.layer.height, |canvas, text| {
                let mut pens = site_panel::Pens { text, symbols: &mut Default::default(), palette: &ThemeTokens::light(), glass: Default::default() };
                site_panel::draw(canvas, &mut pens, t, &panel, &geom, &SonariSettings::default(), &PermissionKind::ALL, 1.0);
            })
        });
        all.extend(found.into_iter().map(|words| format!("{lang:?}: {words}")));
    }
    none(&all);
}

#[test]
fn the_privacy_report() {
    let mut text = texts();
    let mut all = Vec::new();
    let entry = |name: &str, others: &[&str]| Entry { name: name.into(), others: others.iter().map(|other| (*other).into()).collect() };
    let sites = vec![entry("news.example", &["ads.example", "count.example"]), entry("shop.example", &["ads.example"])];
    let trackers = vec![entry("ads.example", &["news.example", "shop.example"])];
    let summary = Summary { trackers: 72, sites: 6, sites_with: 5, most: Some(("ads.example".into(), 2)) };
    let mut full = SheetState::default();
    full.data.summary = summary;
    full.data.current = Some(sites[0].clone());
    full.data.sites = sites;
    full.data.trackers = trackers;
    for lang in Language::ALL {
        let t = sonari_strings_in(lang);
        for (what, state) in [("full", &full), ("empty", &SheetState::default())] {
            let geom = with_language(lang, || privacy_sheet::geometry(&mut text, t, state, 1240.0, 840.0, 1.0));
            let found = with_language(lang, || {
                cut(&mut text, 1240.0, 840.0, |canvas, text| privacy_sheet::draw(canvas, text, t, state, &geom, &ThemeTokens::light(), 1.0))
            });
            all.extend(found.into_iter().map(|words| format!("{lang:?} {what}: {words}")));
        }
        let kept_out = [(true, None), (true, Some(1)), (true, Some(137)), (false, Some(137))];
        let standings = [Standing::On, Standing::Allowed, Standing::Off, Standing::Own];
        for (standing, (trackers, ads)) in standings.into_iter().flat_map(|standing| kept_out.map(|kept| (standing, kept))) {
            let title = if standing == Standing::Own { t.privacy_last_days.to_string() } else { "example.com".into() };
            let state = PanelState { tab: 1, title, standing, trackers, ads, open: true, scroll: 0.0, hover: None, focus: None };
            let button = RectF::new(400.0, 8.0, 36.0, 36.0);
            let hosts = ["ads.example".to_string(), "count.example".to_string()];
            let found = with_language(lang, || {
                let geom = privacy_panel::geometry(&mut text, t, &state, 2, button, 52.0, 1200.0, 1.0);
                cut(&mut text, geom.layer.width, geom.layer.height, |canvas, text| {
                    privacy_panel::draw(canvas, text, t, &state, &geom, &hosts, 2, &ThemeTokens::light(), 1.0);
                })
            });
            all.extend(found.into_iter().map(|words| format!("{lang:?} popover: {words}")));
        }
    }
    none(&all);
}

#[test]
fn the_small_panels_and_a_page_that_did_not_open() {
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let mut all = Vec::new();
    let page = RectF::new(0.0, 0.0, 1000.0, 700.0);
    let light = ThemeTokens::light();
    for lang in Language::ALL {
        let t = sonari_strings_in(lang);
        let mut found = Vec::new();
        let text = &mut scene.text;
        let mut bar = FindBar::new(1);
        bar.field = TextField::new("mako", 512);
        for count in [0, 248] {
            (bar.count, bar.active) = (count, 137);
            let geom = find::geometry(text, t, page, 1.0);
            found.extend(cut(text, geom.layer.width, geom.layer.height, |canvas, text| find::draw(canvas, text, t, &bar, &geom, &light, 1.0)));
        }
        const FILE: &str = r"C:\Users\Maria Fernanda\Documents\Trabalhos da faculdade\2026\Relatorio-final-da-disciplina-de-geografia-versao-3.html";
        for (error, what) in [
            (PageError::NotFound, "www.example.com"),
            (PageError::Unreachable, "www.example.com"),
            (PageError::Timeout, "www.example.com"),
            (PageError::Offline, "www.example.com"),
            (PageError::File, FILE),
            (PageError::Answer(500), "www.example.com"),
            (PageError::Other, "www.example.com"),
        ] {
            let geom = errors::geometry(text, t, error, what, page, 1.0);
            found.extend(cut(text, page.width, page.height, |canvas, text| {
                errors::draw(canvas, text, t, &geom, page, false, &light, GlassProfile::default(), 1.0);
            }));
        }
        all.extend(found.into_iter().map(|words| format!("{lang:?}: {words}")));
    }
    none(&all);
}

#[test]
fn the_card_of_the_translation() {
    let mut text = texts();
    let mut all = Vec::new();
    for lang in Language::ALL {
        let t = sonari_strings_in(lang);
        for (from, into) in [("en", "pt"), ("nb", "zh_hant"), ("uk", "id")] {
            for say in translate_card::every_say(from, into) {
                let geom = translate_card::geometry(&mut text, t, lang == Language::PtBr, &say, RectF::new(900.0, 10.0, 24.0, 20.0), 40.0, 1400.0, 1.0);
                let card = translate_card::Card::new(1, &say);
                let found = with_language(lang, || {
                    cut(&mut text, geom.layer.width, geom.layer.height, |canvas, text| {
                        let mut pens = translate_card::Pens { text, symbols: &mut Default::default(), palette: &ThemeTokens::light(), glass: Default::default() };
                        translate_card::draw(canvas, &mut pens, t, &say, &card, &geom, 1.0);
                    })
                });
                all.extend(found.into_iter().map(|words| format!("{lang:?} {from} {into}: {words}")));
            }
        }
    }
    none(&all);
}

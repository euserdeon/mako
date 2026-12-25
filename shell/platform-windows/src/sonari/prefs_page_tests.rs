//! The settings' lists and pages as they are drawn, of invented sites: for a test to look at what
//! is cut short, and for a person to look at the pictures.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::tokens::ThemeTokens as Palette;
use mako_ui::widgets::text_field::TextField;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::autofill::Entry as Typed;
use shell_core::sonari::profiles::{Symbol, Tint};
use shell_core::sonari::settings::{CustomEngine, Permission, PermissionKind, QuickSite};
use shell_core::sonari::site_list::Topic;
use shell_core::sonari::translate::pack;
use shell_core::{IconBitmap, Language, SonariStrings};
use shell_ports::FontSourcePort;

use super::prefs::{ExtensionRow, Key, OfferRow, Pane, PrefHit};
use super::prefs_form::{self, PrefsGeom, PrefsView, Shape, WIDTH};
use super::prefs_list::{ListHit, ListState, Show};
use super::prefs_lists::tests::Sample;
use super::prefs_lists::{self, AllData, Page, SiteData};
use super::prefs_places::{Kept, Place};
use super::scene::Scene;
use crate::finder_fonts::Win32FontSource;

/// A page, with nothing of it touched.
pub(super) fn at_rest<'a>(
    pane: Pane,
    page: &'a Page,
    geom: &'a PrefsGeom,
    state: &'a ListState,
    search: &'a TextField,
    icons: &'a HashMap<String, IconBitmap>,
    strings: &'a SonariStrings,
) -> PrefsView<'a> {
    PrefsView {
        pane,
        was: pane,
        blank: false,
        active: true,
        icons,
        site_icons: icons,
        app_icon: None,
        update_waits: false,
        page,
        geom,
        state,
        said: None,
        hovered: None,
        pressed: None,
        focus: None,
        veil: 0.0,
        field: None,
        homepage: "https://noticias.example",
        search,
        search_focused: false,
        strings,
    }
}

/// Settings with something in every list: `sites` of their own, and `more` of all else.
pub(super) fn sample(sites: usize, more: usize) -> Sample {
    use super::translate_packs::PackState::{Coming, Failed, Ready, Waiting};
    let mut sample = Sample::with_sites(sites).with_logins(more);
    sample.data = SiteData::Known { cookies: 12, bytes: 3_400_000 };
    let kinds = ["email", "tel", "name", "postal-code", "country", "field:cupom"];
    let values = ["ana@correio.example", "+55 11 5555-0100", "Ana Exemplo", "01000-000", "Brasil", "NATAL10"];
    for n in 0..more {
        let value = if n < 6 { values[n].to_string() } else { format!("{} {n}", values[n % 6]) };
        sample.kept.entries.push(Typed { key: kinds[n % 6].into(), value, uses: n as u32, last: n as i64 });
        sample.kept.never.push(format!("https://jogo{n:02}.example"));
        sample.set.custom_engines.push(CustomEngine { name: format!("Wiki {n}"), address: format!("https://wiki{n}.example/?q=%s") });
        sample.about.extensions.push(ExtensionRow {
            id: format!("ext{n}"),
            title: ["Leitor", "Tradutor", "Notas", "Bloco"][n % 4].to_string() + &if n < 4 { String::new() } else { format!(" {n}") },
            description: "Faz uma coisa em cada site".into(),
            enabled: n % 3 != 1,
            shown: n % 5 != 2,
            page: n % 2 == 0,
            can: vec!["Ler os sites".into()],
        });
        sample.set.quick_sites.push(QuickSite { site: format!("wiki{n}.example"), address: format!("https://wiki{n}.example/?q=%s") });
        sample.about.elsewhere.push(OfferRow { name: format!("Oferta {n}"), description: "Outra coisa".into(), browsers: vec!["Chrome".into()], icon: format!("from:{n}"), added: n == 1 });
    }
    sample.set.custom_engine = (more > 0).then_some(0);
    if more > 0 {
        sample.about.apps = super::app_prefs::sample();
        sample.about.page_open = true;
        // A language in each of the ways one can be, and one left from another choice.
        sample.about.reader = shell_core::sonari::translate::Reader::new(Language::PtBr, "pt-BR");
        let ways = [("en", "pt", Ready), ("es", "en", Ready), ("fr", "en", Coming(0.62)), ("de", "en", Waiting), ("it", "en", Failed), ("en", "fr", Ready)];
        sample.about.packs = ways.into_iter().filter_map(|(from, into, state)| Some((pack(from, into)?, state))).collect();
        sample.set.translate.leave("ja", true);
        sample.set.profiles.add("Trabalho", Symbol::Study, Tint::Orange, false);
        sample.set.profiles.add("Escola", Symbol::Badge, Tint::Slate, true);
        sample.about.first_folders = vec![(4, "Receitas".into()), (9, "\u{2003}Viagens".into())];
    }
    sample.all_data = AllData::Known((0..sites).map(|n| (format!("site{n:02}.example"), n % 7 + 1)).collect());
    sample.set.edit_site("https://loja.example/", |own| {
        own.set_permission(PermissionKind::Camera, Some(Permission::Allow));
        own.zoom = Some(1.25);
        own.allow_trackers = true;
        own.apps = vec!["zoom".into()];
    });
    sample
}

/// A page to draw: where, and what is being done there.
pub(super) struct Shot<'a> {
    pub sample: &'a Sample,
    pub place: Place,
    pub query: &'a str,
    pub state: ListState,
    pub scroll: f32,
    pub undo: bool,
    pub said: Option<&'a str>,
    pub hovered: Option<PrefHit>,
    pub pressed: Option<PrefHit>,
    pub focus: Option<PrefHit>,
}

impl<'a> Shot<'a> {
    pub(super) fn of(sample: &'a Sample, place: Place) -> Self {
        Self { sample, place, query: "", state: ListState::default(), scroll: 0.0, undo: false, said: None, hovered: None, pressed: None, focus: None }
    }

    /// The page as arranged, and where everything of it is on `area` at `s`.
    pub(super) fn placed(&self, scene: &mut Scene, t: &'static SonariStrings, area: RectF, s: f32) -> (Page, PrefsGeom) {
        let page = self.page(t);
        let searching = !self.query.is_empty();
        let shape = Shape { scroll: self.scroll, side_scroll: 0.0, inside: !searching && self.place.up().is_some(), searching, state: &self.state, undo: self.undo, end: 0.0 };
        let geom = prefs_form::lay_out(&mut scene.text, area, s, &page, &shape, t);
        (page, geom)
    }

    fn page(&self, t: &'static SonariStrings) -> Page {
        let facts = self.sample.facts(t);
        let mut page = if self.query.is_empty() { prefs_lists::page(&self.place, &facts) } else { prefs_lists::found(self.query, &facts) };
        if let Some(list) = &mut page.list {
            list.arrange(&self.state);
        }
        page
    }

    /// The size the window has for it at `s`.
    pub(super) fn window(&self, scene: &mut Scene, t: &'static SonariStrings, s: f32) -> (usize, usize) {
        let page = self.page(t);
        ((WIDTH * s).round() as usize, (prefs_form::wanted(&mut scene.text, &page, t, s) * s).round() as usize)
    }

    /// The page as arranged, and drawn on `w` by `h` at `s`.
    pub(super) fn draw(&self, scene: &mut Scene, t: &'static SonariStrings, (w, h): (usize, usize), s: f32, dark: bool) -> (Page, Vec<u32>) {
        let area = RectF::new(0.0, 0.0, w as f32, h as f32);
        let (page, geom) = self.placed(scene, t, area, s);
        let (icons, search) = (super::app_prefs::sample_icons(), TextField::new(self.query, 200));
        let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
        let mut px = vec![palette.background | 0xFF00_0000; w * h];
        let rest = at_rest(self.place.pane(), &page, &geom, &self.state, &search, &icons, t);
        let view = PrefsView { said: self.said, hovered: self.hovered, pressed: self.pressed, focus: self.focus, search_focused: !self.query.is_empty(), ..rest };
        scene.draw_prefs(&mut Canvas::new(&mut px, w, h), area, &view, &palette, s);
        (page, px)
    }
}

/// Every kind of page there is inside the sections.
pub(super) fn places() -> Vec<Place> {
    let mut all = vec![Place::Sites, Place::Site("loja.example".into()), Place::Site("novo.example".into()), Place::Offers, Place::Extension("ext0".into())];
    all.extend(["a1", "a2"].map(|id| Place::App(id.into())));
    all.extend([Place::Engines, Place::Quick, Place::Data, Place::Translation, Place::Profile(String::new()), Place::Profile("p2".into())]);
    all.extend(["", "p1"].map(|id| Place::ProfileExtensions(id.into())));
    all.extend(Kept::ALL.map(Place::Kept));
    all.extend(Pane::ALL.map(Place::Pane));
    all.extend(Topic::ALL.map(Place::Topic));
    all
}

#[test]
fn every_page_is_drawn_with_a_list_or_rows_and_a_title_of_its_own() {
    let t = sonari_strings_in(Language::EnUs);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let (full, none) = (sample(9, 6), Sample::default());
    for place in places() {
        for sample in [&full, &none] {
            let shot = Shot::of(sample, place.clone());
            let size = shot.window(&mut scene, t, 1.0);
            let (page, px) = shot.draw(&mut scene, t, size, 1.0, false);
            assert!(!page.title.is_empty(), "{place:?}");
            assert!(page.side.is_some() || page.list.is_some() || page.groups.iter().any(|g| !g.rows.is_empty()), "{place:?}");
            assert!(px.iter().any(|&p| p != px[0]));
        }
    }
}

#[test]
fn a_click_finds_the_line_its_cross_its_control_and_its_box() {
    let t = sonari_strings_in(Language::EnUs);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let full = sample(10, 6);
    let area = RectF::new(0.0, 0.0, WIDTH, prefs_form::TALL);
    let on = |shot: &Shot<'_>, scene: &mut Scene, of_end: f32| {
        let (page, geom) = shot.placed(scene, t, area, 1.0);
        let &(n, line) = geom.list.as_ref().unwrap().lines.iter().find(|(n, _)| page.list.as_ref().unwrap().entries[*n].goes).unwrap();
        let x = if of_end > 0.0 { line.right() - of_end } else { line.x + 120.0 };
        (n, geom.hit_on(&page, shot.state.choosing, x, line.center_y()))
    };
    let choosing = |place: Place| Shot { state: with(|state| state.choose(true, true)), ..Shot::of(&full, place) };

    let entries = Shot::of(&full, Place::Kept(Kept::Entries));
    let (n, hit) = on(&entries, &mut scene, 0.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Line(n))));
    let (n, hit) = on(&entries, &mut scene, 22.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Drop(n))), "its cross is at its end");
    let (n, hit) = on(&choosing(Place::Kept(Kept::Entries)), &mut scene, 22.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Check(n))), "while lines are chosen, all of a line is its box");

    let camera = Shot::of(&full, Place::Topic(Topic::Permission(PermissionKind::Camera)));
    let (n, hit) = on(&camera, &mut scene, 80.0);
    assert_eq!(hit, Some(PrefHit::Control(Key::Line(n))));
    let (n, hit) = on(&camera, &mut scene, 0.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Line(n))));

    let (page, geom) = Shot { scroll: 200.0, ..entries }.placed(&mut scene, t, area, 1.0);
    let hidden = geom.list.as_ref().unwrap().lines.iter().any(|(_, line)| line.y < geom.content.y);
    assert!(!hidden || geom.hit_on(&page, false, geom.content.center_x(), geom.content.y - 4.0).is_none_or(|hit| !matches!(hit, PrefHit::List(_))), "what is scrolled away takes no click");
}

fn with(change: impl FnOnce(&mut ListState)) -> ListState {
    let mut state = ListState::default();
    change(&mut state);
    state
}

/// Every section and page at the window's own size, in both looks, and the sections in each language
/// and at the other scales.
///
/// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_prefs_snapshot -- --ignored`
#[test]
#[ignore = "writes PNGs to look at"]
fn sonari_prefs_snapshot() {
    let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let (full, many, none) = (sample(10, 6), sample(400, 30), Sample::default());
    let mut alone = Sample::default();
    alone.set.profiles.add("Escola", Symbol::Study, Tint::Green, false);
    let camera = Place::Topic(Topic::Permission(PermissionKind::Camera));
    let line = |n| Some(PrefHit::List(ListHit::Line(n)));
    let chosen = with(|state| state.chosen = ["banco.example".to_string(), "escola.example".to_string(), "loja.example".to_string(), "site02.example".to_string()].into());
    let choosing = with(|state| {
        state.choose(true, true);
        state.pick_all(prefs_lists::page(&Place::Kept(Kept::Entries), &full.facts(sonari_strings_in(Language::PtBr))).list.as_ref().unwrap());
    });
    let adding = with(|state| (state.adding, state.add_focused, state.wrong) = (Some(TextField::new("não é um site", 200)), true, true));
    let sought = with(|state| (state.search, state.search_focused) = (TextField::new("loja", 200), true));
    let filtered = with(|state| state.show = Show::Own(Topic::Zoom));
    let nothing = with(|state| state.search = TextField::new("zzz", 200));
    let sites = |sample| Shot::of(sample, Place::Sites);
    let shots: Vec<(&str, Shot<'_>)> = vec![
        ("sites", Shot { hovered: line(3), ..sites(&full) }),
        ("app", Shot::of(&full, Place::App("a1".into()))),
        ("app-own", Shot { scroll: 300.0, ..Shot::of(&full, Place::App("a2".into())) }),
        ("apps-none", Shot::of(&none, Place::Pane(Pane::Apps))),
        ("sites-focus", Shot { focus: line(4), pressed: line(3), hovered: line(3), ..sites(&full) }),
        ("sites-many", Shot { scroll: 9_000.0, ..sites(&many) }),
        ("sites-chosen", Shot { state: chosen.clone(), hovered: Some(PrefHit::List(ListHit::Remove)), ..sites(&full) }),
        ("camera-chosen", Shot { state: chosen, focus: Some(PrefHit::Help), ..Shot::of(&full, camera.clone()) }),
        ("entries-choosing", Shot { state: choosing, hovered: Some(PrefHit::List(ListHit::Remove)), ..Shot::of(&full, Place::Kept(Kept::Entries)) }),
        ("sites-adding", Shot { state: adding, ..sites(&full) }),
        ("sites-search", Shot { state: sought, ..sites(&many) }),
        ("sites-filter", Shot { state: filtered, ..sites(&full) }),
        ("sites-nothing", Shot { state: nothing, ..sites(&full) }),
        ("sites-undo", Shot { undo: true, said: Some("2 itens removidos"), focus: Some(PrefHit::List(ListHit::Undo)), ..sites(&full) }),
        ("sites-none", sites(&none)),
        ("site", Shot { focus: Some(PrefHit::Up), ..Shot::of(&full, Place::Site("loja.example".into())) }),
        ("camera", Shot::of(&full, camera.clone())),
        ("camera-none", Shot::of(&none, camera)),
        ("trackers", Shot::of(&full, Place::Topic(Topic::Trackers))),
        ("translation", Shot::of(&full, Place::Translation)),
        ("translation-none", Shot::of(&none, Place::Translation)),
        ("sites-translation", Shot::of(&full, Place::Topic(Topic::Translation))),
        ("passwords", Shot::of(&many, Place::Kept(Kept::Passwords))),
        ("passwords-none", Shot::of(&none, Place::Kept(Kept::Passwords))),
        ("entries", Shot::of(&full, Place::Kept(Kept::Entries))),
        ("engines", Shot::of(&full, Place::Engines)),
        ("quick", Shot::of(&full, Place::Quick)),
        ("data", Shot::of(&full, Place::Data)),
        ("offers", Shot::of(&full, Place::Offers)),
        ("extension", Shot::of(&full, Place::Extension("ext0".into()))),
        ("extensions-none", Shot::of(&none, Place::Pane(Pane::Extensions))),
        ("profiles-start", Shot::of(&none, Place::Pane(Pane::Profiles))),
        ("general-none", Shot { hovered: Some(PrefHit::Help), ..Shot::of(&none, Place::Pane(Pane::General)) }),
        ("profile", Shot::of(&full, Place::Profile("p2".into()))),
        ("profile-focus", Shot { focus: Some(PrefHit::Half(0)), hovered: Some(PrefHit::SideAdd), ..Shot::of(&full, Place::Profile("p1".into())) }),
        ("profile-extensions", Shot { hovered: Some(PrefHit::Half(0)), ..Shot::of(&full, Place::ProfileExtensions("p2".into())) }),
        ("profile-many", Shot { scroll: 60.0, ..Shot::of(&many, Place::ProfileExtensions("p1".into())) }),
        ("profile-none", Shot::of(&alone, Place::ProfileExtensions("p1".into()))),
        ("links", Shot::of(&full, Place::Topic(Topic::Profile))),
        ("found", Shot { query: "loja", ..Shot::of(&many, Place::default()) }),
    ];
    let pt = sonari_strings_in(Language::PtBr);
    let mut keep = |name: String, shot: &Shot<'_>, t: &'static SonariStrings, s: f32, dark: bool| {
        let (w, h) = shot.window(&mut scene, t, s);
        let shot = Shot { scroll: shot.scroll * s, state: shot.state.clone(), place: shot.place.clone(), ..*shot };
        let (_, px) = shot.draw(&mut scene, t, (w, h), s, dark);
        let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        std::fs::write(dir.join(format!("{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
    };
    for (name, shot) in &shots {
        for (look, dark) in [("dark", true), ("light", false)] {
            keep(format!("page-{name}-{look}"), shot, pt, 1.0, dark);
        }
    }
    for pane in Pane::ALL {
        let shot = Shot::of(&full, Place::of(pane));
        for (look, dark, s) in [("dark", true, 1.0f32), ("light", false, 1.0), ("light-125", false, 1.25), ("dark-150", true, 1.5), ("light-200", false, 2.0)] {
            keep(format!("pane-{}-{look}", pane.slug()), &shot, pt, s, dark);
        }
        for lang in Language::ALL {
            keep(format!("lang-{}-{lang:?}", pane.slug()), &shot, sonari_strings_in(lang), 1.0, false);
        }
    }
}

/// The sheet a profile is made with, over its section: as it opens, and filled in, with the balloon of
/// the symbols or that of the colours over it; and the same balloons over a profile's page.
#[test]
#[ignore = "writes PNGs to look at"]
fn sonari_new_profile_snapshot() {
    use super::dialog::{Ask, AskKind, Part, Sheet, words};
    use super::profile_picks::{Of, tests::draw_over};
    use super::profile_sheet::{NewProfile, ROOM, geometry};
    let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let none = Sample::default();
    for (name, lang, out, dark, s) in [
        ("dark", Language::PtBr, false, true, 1.0f32),
        ("light", Language::PtBr, false, false, 1.0),
        ("out-dark", Language::PtBr, true, true, 1.0),
        ("out-light", Language::PtBr, true, false, 1.0),
        ("dark-300", Language::PtBr, false, true, 3.0),
        ("de", Language::DeDe, true, true, 1.0),
        ("fr", Language::FrFr, false, false, 1.0),
        ("light-150", Language::EnUs, true, false, 1.5),
    ] {
        let t = sonari_strings_in(lang);
        let new = NewProfile {
            symbol: if out { Symbol::Rocket } else { Symbol::Badge },
            tint: Tint::Slate,
            shares: out,
            folder: if out { 4 } else { 0 },
            folders: vec![(4, "Trabalho".into())],
        };
        let shot = Shot::of(&none, Place::Pane(Pane::Profiles));
        let (w, h) = shot.window(&mut scene, t, s);
        let h = h.max((ROOM * s) as usize);
        let (_, mut px) = shot.draw(&mut scene, t, (w, h), s, dark);
        let ask = Ask { request: 0, tab: 1, url: String::new(), origin: String::new(), kind: AskKind::Profile(new.clone()), message: String::new() };
        let mut sheet = Sheet::new(ask, std::time::Instant::now());
        if out {
            sheet.fields[0] = TextField::new("Trabalho", 40);
            sheet.focus = Some(Part::Share(true));
        }
        let words = words(t, &sheet.ask);
        let geom = geometry(&mut scene.text, &words, &new, t, (w as f32, h as f32), s);
        let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
        let mut canvas = Canvas::new(&mut px, w, h);
        canvas.fill_rect(RectF::new(0.0, 0.0, w as f32, h as f32), super::dialog::veil(&sheet));
        let radius = super::dialog::panel_radius(&sheet, s);
        canvas.fill_rounded_rect(geom.panel, radius, if dark { 0xFF_2B2B2D } else { 0xFF_FFFFFF });
        scene.draw_new_profile(&mut canvas, &words, &sheet, &geom, t, &palette, s);
        if out {
            let (of, part, chosen) = if dark { (Of::Symbols, Part::MoreMarks, 29) } else { (Of::Tints, Part::Colour, 4) };
            let from = geom.parts.iter().find(|(p, _)| *p == part).unwrap().1;
            draw_over(&mut scene, &mut canvas, (w as f32, h as f32), of, from, chosen, &palette, s);
        }
        let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        std::fs::write(dir.join(format!("newprofile-{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
    }
    let full = sample(10, 6);
    for (name, dark, of, s) in [("symbols-dark", true, Of::Symbols, 1.0f32), ("symbols-light", false, Of::Symbols, 1.0), ("tints-dark", true, Of::Tints, 1.0), ("tints-light", false, Of::Tints, 1.0), ("tints-150", true, Of::Tints, 1.5)] {
        let t = sonari_strings_in(Language::PtBr);
        let shot = Shot::of(&full, Place::Profile("p2".into()));
        let (w, h) = shot.window(&mut scene, t, s);
        let area = RectF::new(0.0, 0.0, w as f32, h as f32);
        let (_, geom) = shot.placed(&mut scene, t, area, s);
        let (_, mut px) = shot.draw(&mut scene, t, (w, h), s, dark);
        let (from, chosen) = if of == Of::Symbols { (geom.more_marks(Key::ProfileSymbol, s).unwrap(), 0) } else { (geom.control(Key::ProfileTint).unwrap(), 4) };
        let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
        draw_over(&mut scene, &mut Canvas::new(&mut px, w, h), (w as f32, h as f32), of, from, chosen, &palette, s);
        let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        std::fs::write(dir.join(format!("picks-{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
    }
}

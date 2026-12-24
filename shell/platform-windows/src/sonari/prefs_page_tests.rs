//! The settings' lists and pages as they are drawn, of invented sites: for a test to look at what
//! is cut short, and for a person to look at the pictures.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::tokens::ThemeTokens as Palette;
use mako_ui::widgets::text_field::TextField;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::autofill::Entry as Typed;
use shell_core::sonari::settings::{CustomEngine, Permission, PermissionKind};
use shell_core::sonari::site_list::Topic;
use shell_core::{GlassProfile, IconBitmap, Language, SonariStrings};
use shell_ports::FontSourcePort;

use super::prefs::{self, ExtensionRow, Key, OfferRow, Pane, PrefHit, PrefsGeom, PrefsView, Shape};
use super::prefs_list::{ListHit, ListState, Show};
use super::prefs_lists::tests::Sample;
use super::prefs_lists::{self, Page, SiteData};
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
        homepage: "",
        search,
        search_focused: false,
        strings,
        glass: GlassProfile::default(),
        switch: None,
        list: None,
        slider: None,
    }
}

/// Settings with something in every list: `sites` of their own, and `more` of all else.
pub(super) fn sample(sites: usize, more: usize) -> Sample {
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
            page: n % 2 == 0,
            can: vec!["Ler os sites".into()],
        });
        sample.about.elsewhere.push(OfferRow { name: format!("Oferta {n}"), description: "Outra coisa".into(), browsers: vec!["Chrome".into()], icon: format!("from:{n}"), added: n == 1 });
    }
    sample.set.custom_engine = (more > 0).then_some(0);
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
    fn placed(&self, scene: &mut Scene, t: &'static SonariStrings, area: RectF, s: f32) -> (Page, PrefsGeom) {
        let facts = self.sample.facts(t);
        let mut page = if self.query.is_empty() { prefs_lists::page(&self.place, &facts) } else { prefs_lists::found(self.query, &facts) };
        if let Some(list) = &mut page.list {
            list.arrange(&self.state);
        }
        let shape = Shape { scroll: self.scroll, inside: self.query.is_empty() && self.place.up().is_some(), state: &self.state, undo: self.undo };
        let geom = prefs::lay_out(&mut scene.text, area, s, &page, &shape, t);
        (page, geom)
    }

    /// The page as arranged, and drawn on `w` by `h` at `s`.
    pub(super) fn draw(&self, scene: &mut Scene, t: &'static SonariStrings, (w, h): (usize, usize), s: f32, dark: bool) -> (Page, Vec<u32>) {
        let area = RectF::new(0.0, 0.0, w as f32, h as f32);
        let (page, geom) = self.placed(scene, t, area, s);
        let (icons, search) = (HashMap::new(), TextField::new(self.query, 200));
        let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
        let mut px = vec![palette.background | 0xFF00_0000; w * h];
        let rest = at_rest(self.place.pane(), &page, &geom, &self.state, &search, &icons, t);
        let view = PrefsView { said: self.said, hovered: self.hovered, pressed: self.pressed, focus: self.focus, search_focused: !self.query.is_empty(), ..rest };
        scene.draw_prefs(&mut Canvas::new(&mut px, w, h), area, &view, &palette, dark, s);
        (page, px)
    }
}

/// Every kind of page there is inside the sections.
pub(super) fn places() -> Vec<Place> {
    let mut all = vec![Place::Sites, Place::Site("loja.example".into()), Place::Site("novo.example".into()), Place::Offers, Place::Extension("ext0".into())];
    all.extend(Kept::ALL.map(Place::Kept));
    all.extend([Pane::Websites, Pane::Search, Pane::AutoFill, Pane::Extensions].map(Place::Pane));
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
            let (page, px) = Shot::of(sample, place.clone()).draw(&mut scene, t, (1000, 700), 1.0, false);
            assert!(!page.title.is_empty(), "{place:?}");
            assert!(page.list.is_some() || page.groups.iter().any(|g| !g.rows.is_empty()), "{place:?}");
            assert!(px.iter().any(|&p| p != px[0]));
        }
    }
}

#[test]
fn a_click_finds_the_line_its_cross_its_control_and_its_box() {
    let t = sonari_strings_in(Language::EnUs);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let full = sample(10, 6);
    let area = RectF::new(0.0, 0.0, 1000.0, 720.0);
    let on = |shot: &Shot<'_>, scene: &mut Scene, of_end: f32| {
        let (page, geom) = shot.placed(scene, t, area, 1.0);
        let &(n, line) = geom.list.as_ref().unwrap().lines.iter().find(|(n, _)| page.list.as_ref().unwrap().entries[*n].goes).unwrap();
        let x = if of_end > 0.0 { line.right() - of_end } else { line.x + 120.0 };
        (n, geom.hit_on(&page, shot.state.choosing, x, line.center_y()))
    };
    let choosing = |place: Place| Shot { state: with(|state| state.choose(true, true)), ..Shot::of(&full, place) };

    let sites = Shot::of(&full, Place::Sites);
    let (n, hit) = on(&sites, &mut scene, 0.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Line(n))));
    let (n, hit) = on(&sites, &mut scene, 40.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Drop(n))), "its cross is before its chevron");
    let (n, hit) = on(&choosing(Place::Sites), &mut scene, 40.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Check(n))), "while lines are chosen, all of a line is its box");

    let camera = Place::Topic(Topic::Permission(PermissionKind::Camera));
    let (n, hit) = on(&Shot::of(&full, camera.clone()), &mut scene, 80.0);
    assert_eq!(hit, Some(PrefHit::Control(Key::Line(n))));
    let (n, hit) = on(&choosing(camera), &mut scene, 80.0);
    assert_eq!(hit, Some(PrefHit::List(ListHit::Check(n))), "its control waits meanwhile");

    let (page, geom) = Shot { scroll: 200.0, ..sites }.placed(&mut scene, t, area, 1.0);
    let hidden = geom.list.as_ref().unwrap().lines.iter().any(|(_, line)| line.y < geom.content.y);
    assert!(!hidden || geom.hit_on(&page, false, geom.content.center_x(), geom.content.y - 4.0).is_none_or(|hit| !matches!(hit, PrefHit::List(_))), "what is scrolled away takes no click");
}

fn with(change: impl FnOnce(&mut ListState)) -> ListState {
    let mut state = ListState::default();
    change(&mut state);
    state
}

/// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_lists_snapshot -- --ignored`
#[test]
#[ignore = "writes PNGs to look at"]
fn sonari_lists_snapshot() {
    let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let t = sonari_strings_in(Language::PtBr);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let (full, many, none) = (sample(10, 6), sample(400, 30), Sample::default());
    let camera = Place::Topic(Topic::Permission(PermissionKind::Camera));
    let line = |n| Some(PrefHit::List(ListHit::Line(n)));
    let choosing = with(|state| {
        state.choose(true, true);
        state.chosen = ["banco.example".to_string(), "escola.example".to_string()].into();
    });
    let adding = with(|state| (state.adding, state.add_focused, state.wrong) = (Some(TextField::new("não é um site", 200)), true, true));
    let sought = with(|state| (state.search, state.search_focused) = (TextField::new("loja", 200), true));
    let filtered = with(|state| state.show = Show::Own(Topic::Zoom));
    let nothing = with(|state| state.search = TextField::new("zzz", 200));
    let sites = |sample| Shot::of(sample, Place::Sites);
    let shots: Vec<(&str, Shot<'_>)> = vec![
        ("websites", Shot { hovered: Some(PrefHit::Page(1)), ..Shot::of(&full, Place::Pane(Pane::Websites)) }),
        ("websites-none", Shot::of(&none, Place::Pane(Pane::Websites))),
        ("sites", Shot { hovered: line(3), ..sites(&full) }),
        ("sites-focus", Shot { focus: line(4), pressed: line(3), hovered: line(3), ..sites(&full) }),
        ("sites-many", Shot { scroll: 9_000.0, ..sites(&many) }),
        ("sites-many-top", sites(&many)),
        ("sites-choosing", Shot { state: choosing, hovered: Some(PrefHit::List(ListHit::Remove)), ..sites(&full) }),
        ("sites-adding", Shot { state: adding, ..sites(&full) }),
        ("sites-search", Shot { state: sought, ..sites(&many) }),
        ("sites-filter", Shot { state: filtered, ..sites(&full) }),
        ("sites-nothing", Shot { state: nothing, ..sites(&full) }),
        ("sites-undo", Shot { undo: true, said: Some("2 itens removidos"), focus: Some(PrefHit::List(ListHit::Undo)), ..sites(&full) }),
        ("sites-none", sites(&none)),
        ("site", Shot { focus: Some(PrefHit::Up), ..Shot::of(&full, Place::Site("loja.example".into())) }),
        ("site-end", Shot { scroll: 700.0, ..Shot::of(&full, Place::Site("loja.example".into())) }),
        ("camera", Shot::of(&full, camera.clone())),
        ("camera-none", Shot::of(&none, camera)),
        ("trackers", Shot::of(&full, Place::Topic(Topic::Trackers))),
        ("apps", Shot::of(&full, Place::Topic(Topic::Apps))),
        ("autofill", Shot::of(&full, Place::Pane(Pane::AutoFill))),
        ("passwords", Shot::of(&many, Place::Kept(Kept::Passwords))),
        ("entries", Shot::of(&full, Place::Kept(Kept::Entries))),
        ("never", Shot::of(&full, Place::Kept(Kept::Never))),
        ("engines", Shot { scroll: 200.0, hovered: Some(PrefHit::Control(Key::Line(1))), ..Shot::of(&full, Place::Pane(Pane::Search)) }),
        ("extensions", Shot { scroll: 100.0, ..Shot::of(&full, Place::Pane(Pane::Extensions)) }),
        ("offers", Shot::of(&full, Place::Offers)),
        ("extension", Shot::of(&full, Place::Extension("ext0".into()))),
        ("found", Shot { query: "loja", ..Shot::of(&many, Place::default()) }),
    ];
    for (name, shot) in &shots {
        for (look, dark, s) in [("dark", true, 1.0f32), ("light", false, 1.0), ("light-2x", false, 2.0), ("dark-15", true, 1.5)] {
            if s > 1.0 && !["sites", "site", "camera", "sites-choosing"].contains(name) {
                continue;
            }
            let (w, h) = ((1000.0 * s) as usize, (720.0 * s) as usize);
            let shot = Shot { scroll: shot.scroll * s, state: shot.state.clone(), place: shot.place.clone(), ..*shot };
            let (_, px) = shot.draw(&mut scene, t, (w, h), s, dark);
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            std::fs::write(dir.join(format!("sonari-list-{name}-{look}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}

//! Pictures of the toolbar and of the address field with their icons in every state, to be laid
//! beside Safari's.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::widgets::chrome::Lights;
use mako_ui::widgets::text_field::TextField;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::extension_bar::Face;
use shell_core::sonari::Tabs;
use shell_core::sonari::settings::TabLayout;
use shell_core::{Appearance, GlassProfile, Language};
use shell_ports::FontSourcePort;

use super::layout::{Hit, Layout, LayoutInput};
use super::pages::{Entry, PageHit, SideLine, SideRow, SidebarList, Sign, sidebar_geometry};
use super::scene::{Scene, View};
use super::toolbar_marks::Icon;
use super::translate_ui::Mark as Translated;
use crate::finder_fonts::Win32FontSource;

/// What a row of the picture shows.
struct Row {
    name: &'static str,
    url: &'static str,
    /// With only the buttons Safari has as it comes, or with all of them.
    all: bool,
    loading: bool,
    typing: bool,
    behind: bool,
    private: bool,
    layout: TabLayout,
    lit: Option<Hit>,
    /// Back and Forward have where to go; the shield is on.
    on: bool,
    /// The buttons that open something have it open.
    open: bool,
    /// The page makes a sound, or (true) was silenced.
    sound: Option<bool>,
    /// How the page stands with being read in another language.
    translate: Translated,
}

const REST: Row = Row {
    name: "rest",
    url: "https://example.com/",
    all: false,
    loading: false,
    typing: false,
    behind: false,
    private: false,
    layout: TabLayout::Separate,
    lit: None,
    on: false,
    open: false,
    sound: None,
    translate: Translated::None,
};

const ROWS: [Row; 21] = [
    REST,
    Row { name: "all", all: true, on: true, ..REST },
    Row { name: "loading", all: true, loading: true, ..REST },
    Row { name: "typing", url: "", all: true, typing: true, ..REST },
    Row { name: "open", all: true, on: true, open: true, ..REST },
    Row { name: "behind", all: true, on: true, behind: true, ..REST },
    Row { name: "not secure, reload lit", url: "http://example.com/", all: true, on: true, lit: Some(Hit::Reload), ..REST },
    Row { name: "sidebar lit", all: true, on: true, lit: Some(Hit::Sidebar), ..REST },
    Row { name: "private", all: true, on: true, private: true, ..REST },
    Row { name: "private typing", url: "", all: true, typing: true, private: true, ..REST },
    Row { name: "compact", all: true, on: true, layout: TabLayout::Compact, ..REST },
    Row { name: "sound", all: true, on: true, sound: Some(false), ..REST },
    Row { name: "sound lit", all: true, on: true, sound: Some(false), lit: Some(Hit::Sound), ..REST },
    Row { name: "silenced", all: true, on: true, sound: Some(true), ..REST },
    Row { name: "private sound", all: true, on: true, private: true, sound: Some(false), ..REST },
    Row { name: "translate", all: true, on: true, translate: Translated::Offer, ..REST },
    Row { name: "translate lit", all: true, on: true, translate: Translated::Offer, lit: Some(Hit::Translate), ..REST },
    Row { name: "its language comes", all: true, on: true, translate: Translated::Fetching(0.4), ..REST },
    Row { name: "translated, with a sound", all: true, on: true, sound: Some(false), translate: Translated::Shown, ..REST },
    Row { name: "private translated", all: true, on: true, private: true, translate: Translated::Shown, ..REST },
    Row { name: "compact translate", all: true, on: true, layout: TabLayout::Compact, translate: Translated::Offer, ..REST },
];

/// Three extensions: one in its colours, one of a single colour, and one with no picture.
fn faces<'a>(row: &Row, made: &'a [Face; 2]) -> Vec<super::extension_buttons::Button<'a>> {
    let button = |face| super::extension_buttons::Button { face, reads: row.on, open: false, off: 0.0, seen: 1.0, away: false };
    vec![super::extension_buttons::Button { open: row.open, ..button(Some(&made[0])) }, button(Some(&made[1])), button(None)]
}

/// Their pictures at `scale`: a disc of two colours, and a ring of one.
fn pictures(scale: f32) -> [Face; 2] {
    let disc = |inner: u32, outer: u32| {
        let at = |n: u32| {
            let (x, y) = ((n % 64) as f32 - 31.5, (n / 64) as f32 - 31.5);
            match x.hypot(y) {
                r if r < 14.0 => inner,
                r if r < 30.0 => outer,
                _ => 0,
            }
        };
        let icon = shell_core::window::IconBitmap::new(64, 64, (0..64 * 64).map(at).collect());
        shell_core::sonari::extension_bar::face(&icon, (19.0 * scale).round() as u32).expect("it has something in it")
    };
    [disc(0xFF_FFFFFF, 0xFF_8C1C1C), disc(0, 0xFF_707070)]
}

/// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_toolbar_snapshot -- --ignored --nocapture`
#[test]
#[ignore = "writes PNGs to look at"]
fn sonari_toolbar_snapshot() {
    let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let field = TextField::new("", 100);
    let (icons, site_icons, asleep) = (HashMap::new(), HashMap::new(), HashSet::new());
    for scale in [1.0f32, 1.25, 1.5, 2.0] {
        let (w, h) = ((1251.0 * scale).round() as u32, (700.0 * scale).round() as u32);
        let band = (52.0 * scale).round() as usize;
        let made = pictures(scale);
        for (look, dark, tint) in [("light", false, None), ("dark", true, None), ("white", false, Some(0xFF_FFFFFF)), ("grey", true, Some(0xFF_1E1E1E))] {
            let mut sheet = Vec::new();
            for row in &ROWS {
                // A private window is dark whatever the theme.
                let dark = dark || row.private;
                let palette = ThemeTokens::from_appearance(&Appearance::default(), dark);
                let mut tabs = Tabs::new();
                let id = tabs.open(row.url, true);
                if let Some(tab) = tabs.get_mut(id) {
                    tab.loading = row.loading;
                    (tab.playing_audio, tab.muted) = (row.sound.is_some(), row.sound == Some(true));
                }
                let layout = Layout::compute(LayoutInput {
                    width: w,
                    height: h,
                    scale,
                    mode: row.layout,
                    tabs: 1,
                    pinned: 0,
                    active: 0,
                    favorites: None,
                    sidebar: false,
                    full_screen: false,
                    close_right: false,
                    downloads: row.all,
                    slide: None,
                    extensions: if row.all { 3 } else { 0 },
                    home: row.all,
                    favorites_button: row.all,
                    privacy_button: row.all,
                    buttons: Default::default(),
                    drops: &[],
                });
                if look == "light" {
                    // Where each button is, to find its icon in the picture.
                    let places = [
                        ("sidebar", Some(layout.sidebar_button)),
                        ("back", Some(layout.back)),
                        ("forward", Some(layout.forward)),
                        ("home", layout.home),
                        ("favorites", layout.favorites_button),
                        ("extensions", layout.extensions.first().copied()),
                        ("downloads", layout.downloads),
                        ("share", Some(layout.share)),
                        ("new_tab", Some(layout.new_tab)),
                        ("overview", Some(layout.overview)),
                        ("privacy", layout.privacy),
                        ("field", Some(layout.address)),
                        ("reload", Some(layout.reload)),
                    ];
                    for (name, r) in places.into_iter().filter_map(|(name, r)| r.map(|r| (name, r))) {
                        println!("place {} {} {name} {} {} {} {}", (scale * 100.0) as u32, row.name.replace(' ', "_"), r.x, r.y, r.width, r.height);
                    }
                }
                let mut buttons = ButtonPhysics::default();
                buttons.set_hovered(row.lit);
                let started = Instant::now();
                for n in 1..60 {
                    buttons.step(started + Duration::from_millis(n * 16));
                }
                let mut lights = Lights::default();
                lights.state.focused = !row.behind;
                let view = View {
                    lights,
                    strings: sonari_strings_in(Language::PtBr),
                    tabs: &tabs,
                    field: &field,
                    field_focused: row.typing,
                    completion: None,
                    hovered: row.lit,
                    progress: row.loading.then_some(0.3),
                    spin: 0.0,
                    reload_turn: 0.0,
                    private: row.private,
                    icons: &icons,
                    show_icons: true,
                    always_titles: false,
                    full_address: false,
                    add_extension: false,
                    site_panel_open: false,
                    translate_open: false,
                    permits: Vec::new(),
                    star: row.all.then_some(row.open),
                    star_pop: 0.0,
                    translate: row.translate,
                    history: (row.on, false),
                    favorites_menu: None,
                    fav_drop: None,
                    landing: None,
                    extensions: super::extension_buttons::Shown { buttons: faces(row, &made), behind: row.behind, more: false },
                    privacy: (row.open, row.on),
                    drag: None,
                    favorites: &[],
                    site_icons: &site_icons,
                    notice: None,
                    reader: Default::default(),
                    adder: Default::default(),
                    bar: Default::default(),
                    overview: row.open,
                    downloads: row.all.then_some((row.loading, Some(0.4), 1)),
                    tint,
                    buttons: &buttons,
                    glass: GlassProfile::default(),
                    asleep: &asleep,
                    drop_list: &[],
                    lens: None,
                    drop_drag: None,
                    drag_torn: false,
                    sliding: false,
                    start: Default::default(),
                    app: None,
                };
                let mut px = vec![palette.background | 0xFF00_0000; (w * h) as usize];
                let frames = 12;
                let started = Instant::now();
                for _ in 0..frames {
                    scene.draw_chrome(&mut Canvas::new(&mut px, w as usize, h as usize), &layout, &view, &palette, dark);
                }
                let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
                println!("{look} {scale}x {}: {each:.2} ms a chrome frame", row.name);
                // Before the star, inside the field, and only for a page that makes a sound.
                assert_eq!(scene.sound_chip.is_some(), row.sound.is_some(), "{}", row.name);
                if let (Some(sound), Some(star)) = (scene.sound_chip, scene.star_chip) {
                    assert!(layout.address.contains(sound.x, sound.center_y()) && sound.right() <= star.x);
                }
                // The translation is between them, only where there is something to say of it.
                assert_eq!(scene.translate_chip.is_some(), row.translate != Translated::None, "{}", row.name);
                if let Some(chip) = scene.translate_chip {
                    assert!(layout.address.contains(chip.x, chip.center_y()) && chip.right() <= layout.reload.x, "{}", row.name);
                    assert!(scene.star_chip.is_none_or(|star| chip.right() <= star.x) && scene.sound_chip.is_none_or(|sound| sound.right() <= chip.x));
                }
                sheet.extend_from_slice(&px[..band * w as usize]);
            }
            let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let name = format!("sonari-toolbar-{look}-{}.png", (scale * 100.0) as u32);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w, (band * ROWS.len()) as u32, &rgb)).unwrap();
        }
    }
}

/// The bar of a site's app: at rest, with everything it can have, behind another window, and gone:
/// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_app_bar_snapshot -- --ignored`
#[test]
#[ignore = "writes PNGs to look at"]
fn sonari_app_bar_snapshot() {
    let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let field = TextField::new("", 100);
    let (icons, site_icons, asleep) = (HashMap::new(), HashMap::new(), HashSet::new());
    let long = "Reunião de planejamento do trimestre com toda a equipe do projeto e convidados de fora";
    for scale in [1.0f32, 1.5, 2.0, 3.0] {
        let (w, h) = ((560.0 * scale).round() as u32, (400.0 * scale).round() as u32);
        let band = (52.0 * scale).round() as usize;
        for (look, dark, tint) in [("light", false, None), ("dark", true, None), ("green", true, Some(0xFF_128C4F)), ("cream", false, Some(0xFF_FFF4D6))] {
            let palette = ThemeTokens::from_appearance(&Appearance::default(), dark);
            let mut tabs = Tabs::new();
            tabs.open("https://conversas.example/", true);
            let mut sheet = Vec::new();
            let states = [("Conversas", false, true, false, None), (long, true, true, true, Some(Hit::Share)), ("Conversas", true, false, false, None), ("Conversas", false, true, false, None)];
            for (n, (title, all, focused, loading, lit)) in states.into_iter().enumerate() {
                let input = LayoutInput {
                    width: w,
                    height: h,
                    scale,
                    mode: TabLayout::Separate,
                    tabs: 1,
                    pinned: 0,
                    active: 0,
                    favorites: None,
                    sidebar: false,
                    full_screen: false,
                    close_right: false,
                    downloads: all,
                    slide: None,
                    extensions: usize::from(all) * 3,
                    home: false,
                    favorites_button: false,
                    privacy_button: false,
                    buttons: Default::default(),
                    drops: &[],
                };
                let layout = Layout::of_app(input, n == 3);
                let mut buttons = ButtonPhysics::default();
                buttons.set_hovered(lit);
                let started = Instant::now();
                for n in 1..60 {
                    buttons.step(started + Duration::from_millis(n * 16));
                }
                let mut lights = Lights::default();
                lights.state.focused = focused;
                let view = View {
                    lights,
                    strings: sonari_strings_in(Language::PtBr),
                    tabs: &tabs,
                    field: &field,
                    field_focused: false,
                    completion: None,
                    hovered: lit,
                    progress: loading.then_some(0.3),
                    spin: 0.0,
                    reload_turn: 0.0,
                    private: false,
                    icons: &icons,
                    show_icons: true,
                    always_titles: false,
                    full_address: false,
                    add_extension: false,
                    site_panel_open: false,
                    translate_open: false,
                    permits: Vec::new(),
                    star: None,
                    star_pop: 0.0,
                    translate: Translated::None,
                    history: (all, false),
                    favorites_menu: None,
                    fav_drop: None,
                    landing: None,
                    extensions: Default::default(),
                    privacy: (false, false),
                    drag: None,
                    favorites: &[],
                    site_icons: &site_icons,
                    notice: None,
                    reader: Default::default(),
                    adder: Default::default(),
                    bar: Default::default(),
                    overview: false,
                    downloads: all.then_some((true, Some(0.4), 1)),
                    tint,
                    buttons: &buttons,
                    glass: GlassProfile::default(),
                    asleep: &asleep,
                    drop_list: &[],
                    lens: None,
                    drop_drag: None,
                    drag_torn: false,
                    sliding: false,
                    start: Default::default(),
                    app: Some(title),
                };
                let mut px = vec![palette.background | 0xFF00_0000; (w * h) as usize];
                scene.draw_chrome(&mut Canvas::new(&mut px, w as usize, h as usize), &layout, &view, &palette, dark);
                sheet.extend_from_slice(&px[..band * w as usize]);
            }
            let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let name = format!("sonari-app-bar-{look}-{}.png", (scale * 100.0) as u32);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w, (band * 4) as u32, &rgb)).unwrap();
        }
    }
}

/// Every line the sidebar has, some of them chosen, under the mouse or open:
/// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_sidebar_snapshot -- --ignored`
#[test]
#[ignore = "writes PNGs to look at"]
fn sonari_sidebar_snapshot() {
    let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
    let t = sonari_strings_in(Language::PtBr);
    let line = |row, title: &str, glyph| SideLine { row, entry: Entry::new(title, "https://example.com/"), glyph, selected: false, expanded: false, depth: 0 };
    let mark = |mark| Some(Sign::Mark(mark));
    let folder = |id, depth, expanded| {
        let mut line = line(SideRow::Favorite(id), "example", None);
        line.entry.folder = Some(Vec::new());
        SideLine { depth, expanded, ..line }
    };
    let item = |row, detail: &str| {
        let mut line = line(row, "example.com", None);
        line.entry.detail = detail.to_string();
        line
    };
    let lines = [
        SideLine { expanded: true, ..line(SideRow::Set(None), t.new_tab, mark(Icon::Laptop)) },
        line(SideRow::Header, t.sidebar_saved, None),
        SideLine { selected: true, ..line(SideRow::Tab { id: 0, pinned: false, sound: None }, t.new_tab, Some(Sign::Star)) },
        line(SideRow::Tab { id: 1, pinned: false, sound: None }, "example.com", None),
        line(SideRow::Tab { id: 2, pinned: false, sound: None }, t.new_tab, Some(Sign::Star)),
        line(SideRow::Tab { id: 3, pinned: false, sound: None }, t.sidebar_history, mark(Icon::Clock)),
        line(SideRow::Tab { id: 4, pinned: false, sound: None }, t.sidebar_bookmarks, mark(Icon::Downloads)),
        line(SideRow::Tab { id: 5, pinned: false, sound: None }, t.sidebar_bookmarks, Some(Sign::Letter(mako_ui::cupertino::GEAR_ALT))),
        line(SideRow::Header, t.sidebar_saved, None),
        SideLine { expanded: true, ..line(SideRow::Saved(SidebarList::Bookmarks), t.sidebar_bookmarks, mark(Icon::Book)) },
        line(SideRow::Favorite(1), "example.com", None),
        folder(2, 0, true),
        SideLine { depth: 1, ..line(SideRow::Favorite(3), "example.com", None) },
        folder(4, 1, false),
        line(SideRow::AllFavorites, t.fav_show_all, mark(Icon::Book)),
        SideLine { expanded: true, ..line(SideRow::Saved(SidebarList::ReadingList), t.sidebar_reading_list, mark(Icon::Glasses)) },
        item(SideRow::Item(SidebarList::ReadingList, 0), "example.com"),
        line(SideRow::Saved(SidebarList::History), t.sidebar_history, mark(Icon::Clock)),
        line(SideRow::Nothing, t.sidebar_empty, None),
        line(SideRow::ClearHistory, t.clear_history, Some(Sign::Letter(mako_ui::cupertino::TRASH))),
    ];
    for scale in [1.0f32, 1.25, 1.5, 2.0] {
        let (w, h) = ((264.0 * scale).round() as usize, (720.0 * scale).round() as usize);
        for (look, dark) in [("light", false), ("dark", true)] {
            let palette = ThemeTokens::from_appearance(&Appearance::default(), dark);
            let area = RectF::new(0.0, 0.0, w as f32, h as f32);
            let geom = sidebar_geometry(area, 52.0 * scale, scale, &lines, 0.0);
            assert!(geom.height + 52.0 * scale <= h as f32, "every line shows: {}", geom.height);
            let mut px = vec![0u32; w * h];
            scene.draw_sidebar(&mut Canvas::new(&mut px, w, h), area, &geom, &lines, &HashMap::new(), Some(PageHit::Side(4)), &Default::default(), &palette, dark, scale);
            // The sidebar lets the window behind through: over white, or black.
            let under = if dark { 0 } else { 255 };
            let rgb: Vec<u8> = px
                .iter()
                .flat_map(|p| [16, 8, 0].map(|at| ((p >> at & 0xFF) + under * (255 - (p >> 24)) / 255).min(255) as u8))
                .collect();
            let name = format!("sonari-sidebar-{look}-{}.png", (scale * 100.0) as u32);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}

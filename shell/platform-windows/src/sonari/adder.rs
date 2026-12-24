//! The "+" in the Smart Search field, as Safari's: it comes in with the pointer over the field, a
//! click keeps the page in front in the Reading List, and held down it asks where to keep it.

use std::time::{Duration, Instant};

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use shell_core::SonariStrings;
use shell_core::sonari::is_own_page;
use shell_core::sonari::library::{Bookmark, Library, TOP};
use shell_ui::WebIcon;

use super::SonariApp;
use super::favorites::FavAction;
use super::menus::{Action, Builder};

/// Its circle and the arms of its plus, in DIPs, and how thick they are.
const RADIUS: f32 = 6.5;
const ARM: f32 = 3.3;
const THICK: f32 = 1.2;
/// What answers to the pointer around it.
const SIDE: f32 = 20.0;
/// From the page's button to it.
const GAP: f32 = 2.0;
/// How long it takes to come and to go.
const FADE: f32 = 0.20;
/// Held for this long, it asks where to.
const HOLD: Duration = Duration::from_millis(500);
/// How long its answer to a click shows.
const ANSWER: Duration = Duration::from_millis(900);

/// Where it is, and what it is doing.
#[derive(Default)]
pub(super) struct Adder {
    near: bool,
    over: bool,
    /// 0 gone, 1 there.
    shown: f32,
    pressed: Option<Instant>,
    /// It has just kept a page.
    kept: Option<Instant>,
}

/// What of it is drawn: how much of it is there, and whether it is a tick, the page being kept.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Shown {
    pub much: f32,
    pub over: bool,
    pub pressed: bool,
    pub kept: bool,
}

impl Adder {
    pub(super) fn moving(&self) -> bool {
        self.shown != if self.near { 1.0 } else { 0.0 } || self.pressed.is_some() || self.kept.is_some()
    }

    /// One step of its coming and going; whether it is drawn otherwise than before.
    fn step(&mut self, dt: f32, still: bool, now: Instant) -> bool {
        let (before, was) = (self.shown, self.kept);
        let to = if self.near { 1.0 } else { 0.0 };
        let by = if still { 1.0 } else { dt / FADE };
        self.shown = if to > before { (before + by).min(to) } else { (before - by).max(to) };
        self.kept = was.filter(|at| now.duration_since(*at) < ANSWER);
        self.shown != before || self.kept != was
    }

    pub(super) fn is_held(&self) -> bool {
        self.pressed.is_some()
    }

    pub(super) fn let_go(&mut self) {
        self.pressed = None;
    }

    fn held(&self, now: Instant) -> bool {
        self.pressed.is_some_and(|at| now.duration_since(at) >= HOLD)
    }
}

/// Where it goes in the field, right after the page's button.
pub(super) fn place(page_menu: RectF, field: RectF, s: f32) -> RectF {
    let side = (SIDE * s).round();
    RectF::new((page_menu.right() + GAP * s).round(), (field.center_y() - side * 0.5).round(), side, side)
}

/// Draws the plus in its circle, or the tick of a page that is kept. `much` of it is let through.
pub(super) fn draw(canvas: &mut Canvas<'_>, at: RectF, shown: Shown, text_ink: u32, much: f32, s: f32) {
    let ink = |of: f32| with_alpha(text_ink, of * shown.much * much);
    if shown.over {
        canvas.fill_rounded_rect(at, at.height * 0.5, ink(if shown.pressed { 0.20 } else { 0.12 }));
    }
    let ink = ink(0.6);
    let (cx, cy) = (at.center_x(), at.center_y());
    super::marks::ring(canvas, cx, cy, (RADIUS - THICK * 0.5) * s, THICK * s, 0.0, 1.0, ink);
    if shown.kept {
        super::reader_marks::check(canvas, cx, cy, 6.4 * s, THICK * s, ink);
        return;
    }
    let (arm, thick) = (ARM * s, (THICK * s).max(1.0));
    canvas.fill_rounded_rect(RectF::new(cx - arm, cy - thick * 0.5, arm * 2.0, thick), thick * 0.5, ink);
    canvas.fill_rounded_rect(RectF::new(cx - thick * 0.5, cy - arm, thick, arm * 2.0), thick * 0.5, ink);
}

/// Where the page in front can be kept: the Reading List, Favorites, and each folder of theirs.
fn places_menu(t: &SonariStrings, library: &Library, listed: bool, favorite: bool) -> Builder {
    fn folders(b: &mut Builder, items: &[Bookmark], can: bool) {
        for folder in items.iter().filter(|f| f.is_folder()) {
            let label = folder.label();
            let to = Action::Favorite(FavAction::AddThis(folder.id));
            if folder.items().iter().any(Bookmark::is_folder) {
                b.submenu(&label, WebIcon::Folder, |b| {
                    b.item_with(&label, WebIcon::Folder, None, to, false, can).separator();
                    folders(b, folder.items(), can);
                });
            } else {
                b.item_with(&label, WebIcon::Folder, None, to, false, can);
            }
        }
    }
    let mut b = Builder::default();
    b.item_with(t.sidebar_reading_list, WebIcon::Glasses, Some("Ctrl+Shift+D"), Action::AddToReadingList, listed, !listed)
        .separator()
        .item_with(t.fav_top, WebIcon::Book, Some("Ctrl+D"), Action::Favorite(FavAction::AddThis(TOP)), favorite, !favorite);
    folders(&mut b, &library.favorites, !favorite);
    b
}

impl SonariApp {
    /// The page in front can be kept, and nothing else is in the field. The narrow one of Compact
    /// has no room for it: its page menu keeps the page too.
    fn adds(&self) -> bool {
        let real = self.tabs.active().is_some_and(|t| t.url.starts_with("http") && !is_own_page(&t.url));
        real && !self.compact() && !self.field_focused && self.store_page().is_none()
    }

    pub(super) fn adder_hover(&mut self, x: f32, y: f32) {
        let near = self.layout.has_chrome() && self.layout.address.contains(x, y) && self.adds();
        let over = near && self.adder_at().contains(x, y);
        if (near, over) != (self.adder.near, self.adder.over) {
            (self.adder.near, self.adder.over) = (near, over);
            self.mark_chrome();
        }
    }

    fn adder_at(&self) -> RectF {
        place(self.layout.page_menu, self.layout.address, self.scale)
    }

    /// What is to be drawn of it.
    pub(super) fn adder_shown(&self) -> Shown {
        let kept = self.adder.kept.is_some() || self.tabs.active().is_some_and(|t| self.library.in_reading_list(&t.url));
        Shown { much: self.adder.shown, over: self.adder.over, pressed: self.adder.pressed.is_some(), kept }
    }

    /// Whether the press was on it.
    pub(super) fn adder_press(&mut self, x: f32, y: f32) -> bool {
        let on = self.adder.near && self.adds() && self.adder_at().contains(x, y);
        if on {
            self.adder.pressed = Some(Instant::now());
            self.mark_chrome();
        }
        on
    }

    /// Let go on it, it keeps the page; held down, it has asked already.
    pub(super) fn adder_release(&mut self, x: f32, y: f32) -> bool {
        if self.adder.pressed.take().is_none() {
            return false;
        }
        if self.adder_at().contains(x, y) {
            self.add_to_reading_list();
            self.adder.kept = Some(Instant::now());
        }
        self.mark_chrome();
        true
    }

    /// The list of places to keep the page in.
    pub(super) fn ask_where_to_keep(&mut self) {
        let Some(url) = self.tabs.active().map(|t| t.url.clone()) else {
            return;
        };
        let menu = places_menu(self.strings(), &self.library, self.library.in_reading_list(&url), self.library.is_favorite(&url));
        self.adder.pressed = None;
        self.menu_below(self.adder_at(), menu);
        self.mark_chrome();
    }

    pub(super) fn on_adder(&self, x: f32, y: f32) -> bool {
        self.adder.near && self.adds() && self.adder_at().contains(x, y)
    }

    pub(super) fn step_adder(&mut self, dt: f32, now: Instant) {
        if self.adder.near && !self.adds() {
            (self.adder.near, self.adder.over) = (false, false);
        }
        let still = self.reduced_motion();
        if self.adder.step(dt, still, now) {
            self.mark_chrome();
        }
        if self.adder.held(now) {
            self.ask_where_to_keep();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ui::GlassMenuEntry;

    #[test]
    fn it_comes_with_the_pointer_and_settles() {
        let now = Instant::now();
        let mut adder = Adder { near: true, ..Default::default() };
        let mut steps = 0;
        while adder.moving() {
            assert!(adder.step(1.0 / 120.0, false, now));
            steps += 1;
            assert!(steps < 60, "it never settles");
        }
        assert!((20..=30).contains(&steps), "a fifth of a second: {steps}");
        assert!(!adder.step(1.0 / 120.0, false, now), "and asks for no more frames");
        adder.near = false;
        assert!(adder.step(1.0 / 120.0, true, now) && !adder.moving(), "at once with motion reduced");
    }

    #[test]
    fn its_answer_to_a_click_ends() {
        let now = Instant::now();
        let mut adder = Adder { kept: Some(now), ..Default::default() };
        assert!(!adder.step(0.01, false, now + ANSWER / 2) && adder.moving());
        assert!(adder.step(0.01, false, now + ANSWER) && !adder.moving());
    }

    /// Pictures of it, for the eye: at rest, under the pointer, pressed and kept. Run by hand with
    /// `MAKO_SETTINGS_SNAPSHOT_DIR` set.
    #[test]
    #[ignore = "writes pictures"]
    fn sonari_adder_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let states = [(false, false, false), (true, false, false), (true, true, false), (false, false, true)];
        for (dark, s) in [(false, 1.0f32), (true, 1.0), (false, 1.5), (true, 1.5), (false, 2.0), (true, 2.0)] {
            let (wide, high) = ((40.0 * s) as usize, (32.0 * s) as usize);
            let w = wide * states.len();
            let (behind, ink) = if dark { (0xFF_303034u32, 0xFF_FFFFFF) } else { (0xFF_FFFFFF, 0xFF_1D1D1F) };
            let mut px = vec![behind; w * high];
            for (n, (over, pressed, kept)) in states.into_iter().enumerate() {
                let field = RectF::new((n * wide) as f32, 0.0, wide as f32, high as f32);
                let at = place(RectF::new(field.x, 0.0, 8.0 * s, high as f32), field, s);
                draw(&mut Canvas::new(&mut px, w, high), at, Shown { much: 1.0, over, pressed, kept }, ink, 1.0, s);
            }
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let file = format!("adder-{}-{}.png", if dark { "dark" } else { "light" }, (s * 100.0) as i32);
            std::fs::write(dir.join(file), crate::test_png::encode_png(w as u32, high as u32, &rgb)).unwrap();
        }
    }

    #[test]
    fn held_down_it_asks_where_to() {
        let now = Instant::now();
        let adder = Adder { pressed: Some(now), ..Default::default() };
        assert!(!adder.held(now + HOLD / 2) && adder.held(now + HOLD));
        let kept = r#"{"favorites":[{"title":"News","url":"","id":1,"items":[{"title":"Local","url":"","id":2,"items":[]}]},
            {"title":"Rust","url":"https://rust-lang.org/","id":3}]}"#;
        let library = Library::from_json(kept).expect("a library");
        let t = shell_core::i18n::sonari_strings_in(shell_core::i18n::Language::PtBr);
        let b = places_menu(t, &library, true, false);
        let of = |entries: &[GlassMenuEntry]| -> Vec<(String, bool, bool)> {
            let item = |e: &GlassMenuEntry| match e {
                GlassMenuEntry::Item { label, checked, enabled, .. } => Some((label.clone(), *checked, *enabled)),
                GlassMenuEntry::Submenu { label, .. } => Some((label.clone(), false, true)),
                _ => None,
            };
            entries.iter().filter_map(item).collect()
        };
        let labels = of(&b.entries);
        assert_eq!(labels[0], (t.sidebar_reading_list.to_string(), true, false), "there already");
        assert_eq!(labels[1].0, t.fav_top);
        assert_eq!(labels.last().unwrap().0, "News");
        let Some(GlassMenuEntry::Submenu { items, .. }) = b.entries.last() else {
            panic!("a folder with folders opens");
        };
        assert_eq!(of(items).iter().map(|l| l.0.as_str()).collect::<Vec<_>>(), ["News", "Local"]);
    }
}

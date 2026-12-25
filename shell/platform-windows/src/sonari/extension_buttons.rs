//! The extensions' buttons in the toolbar, as Safari's: one for each that is on, right before the
//! address field in a glass of their own (the shield's, when it is there). A click opens the
//! extension's popup under its button. With Ctrl held a button is dragged to another place, or out
//! of the toolbar, which takes it away and leaves the extension on. Those there is no room for are
//! under a "»" at the toolbar's end.

use std::collections::HashMap;

use mako_ui::Canvas;
use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};
use shell_core::i18n::SonariStrings;
use shell_core::sonari::extension_bar::{self as bar, Face};
use shell_ui::RectF;
use shell_ui::glass_menu::{GlassMenuIcon, WebIcon};

use super::extensions;
use super::layout::Hit;
use super::menus::{self, Action};
use super::prefs_places::Place;
use super::{Damage, SonariApp};
use crate::app_window::MakoAppWindow;

/// The side of the picture on a button, measured on Safari 26's.
pub(super) const PICTURE: f32 = 19.0;
/// How much of its colours a picture keeps while the window is behind: as much as the symbols
/// beside it keep of theirs.
const BEHIND: f32 = 0.30;
/// From the toolbar to a popup.
const UNDER: f32 = 6.0;
/// How far a button is dragged before it moves, and how far out of the toolbar it is still in it.
const SLACK: f32 = 5.0;
const NEAR: f32 = 14.0;
/// A button on its way to its place, and one that comes: the tabs' own pace.
const GLIDE: SpringSpec = SpringSpec {
    stiffness: 729.0,
    zeta: 1.0,
    pos_eps: 0.05,
    vel_eps: 0.5,
};
const COMES: SpringSpec = SpringSpec {
    stiffness: 260.0,
    zeta: 1.0,
    pos_eps: 0.005,
    vel_eps: 0.02,
};

/// What is done with an extension from its button or from a menu, by the engine's id for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ExtAction {
    /// As a click on its button.
    Open(String),
    Manage(String),
    /// Its button goes; the extension stays on.
    TakeOut(String),
    /// The settings' section with all of them.
    All,
}

/// What an extension's files say of its button.
#[derive(Clone, Debug, Default)]
struct Known {
    face: Option<Face>,
    title: Option<String>,
    hosts: Vec<String>,
    popup: Option<String>,
    options: Option<String>,
    worker: bool,
}

/// A button held with Ctrl.
#[derive(Clone, Debug)]
struct Held {
    id: String,
    from: (f32, f32),
    at: (f32, f32),
    moved: bool,
    /// The row as it was, to go back to.
    row: Vec<String>,
}

/// Where a button is on its way: how far from its place, and how much of it is there.
#[derive(Clone, Copy, Debug)]
struct Way {
    off: DampedSpring,
    seen: DampedSpring,
}

impl Way {
    const HERE: Self = Self { off: DampedSpring::new(0.0, GLIDE), seen: DampedSpring::new(1.0, COMES) };

    fn moving(&self) -> bool {
        self.off.is_moving() || self.seen.is_moving()
    }
}

/// The buttons of a window.
#[derive(Default)]
pub(super) struct ExtButtons {
    /// The extensions with a button, in order: those that fit, then those under the "»".
    row: Vec<String>,
    known: HashMap<String, Known>,
    ways: HashMap<String, Way>,
    held: Option<Held>,
    /// The one whose popup hangs over the page, and the button it hangs from.
    open: Option<(String, Hit)>,
    /// The popup there is a line round, on a dark theme or not, and the scale of it.
    framed: Option<(super::web::Bounds, bool, f32)>,
}

impl ExtButtons {
    pub(super) fn count(&self) -> usize {
        self.row.len()
    }

    /// Whether the mouse holds one.
    pub(super) fn holds(&self) -> bool {
        self.held.is_some()
    }

    /// What was round the popup was lost: it is drawn again.
    pub(super) fn unframe(&mut self) {
        self.framed = None;
    }

    pub(super) fn moving(&self) -> bool {
        self.ways.values().any(Way::moving)
    }

    /// Those that have no room in the toolbar, whose first `shown` do.
    fn rest(&self, shown: usize) -> &[String] {
        self.row.get(shown..).unwrap_or_default()
    }

    /// The row becomes `row`, whose buttons are now at `now`; they were at `before`. Each goes from
    /// where it was, and a new one comes.
    fn go(&mut self, row: Vec<String>, before: &[f32], now: &[f32], animate: bool) {
        let old = std::mem::replace(&mut self.row, row);
        let ways = std::mem::take(&mut self.ways);
        for (id, &to) in self.row.iter().zip(now) {
            let was = old.iter().position(|o| o == id).and_then(|n| before.get(n));
            let mut way = ways.get(id).copied().unwrap_or(Way::HERE);
            match was {
                Some(from) => way.off.value += from - to,
                None => way = Way { seen: DampedSpring { value: 0.0, ..Way::HERE.seen }, ..Way::HERE },
            }
            if !animate {
                way = Way::HERE;
            }
            if way.moving() {
                self.ways.insert(id.clone(), way);
            }
        }
    }

    fn step(&mut self, dt: f32, motion: MotionPreference) {
        for way in self.ways.values_mut() {
            way.off.step_with_motion(dt, motion);
            way.seen.step_with_motion(dt, motion);
        }
        self.ways.retain(|_, way| way.moving());
    }

    /// The buttons as they are drawn over the page at `url`.
    pub(super) fn shown(&self, url: &str, behind: bool) -> Shown<'_> {
        let buttons = self.row.iter().map(|id| {
            let known = self.known.get(id);
            let way = self.ways.get(id).copied().unwrap_or(Way::HERE);
            Button {
                face: known.and_then(|k| k.face.as_ref()),
                reads: known.is_some_and(|k| bar::reaches(&k.hosts, url)),
                open: self.open.as_ref().is_some_and(|(open, _)| open == id),
                off: way.off.value,
                seen: way.seen.value,
                away: self.held.as_ref().is_some_and(|h| h.moved && h.id == *id),
            }
        });
        Shown {
            buttons: buttons.collect(),
            behind,
            more: self.open.as_ref().is_some_and(|(_, from)| *from == Hit::MoreExtensions),
        }
    }
}

/// A button, as the toolbar shows it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Button<'a> {
    /// Its picture; without one it has the sign of an extension.
    pub face: Option<&'a Face>,
    /// It may read the page in front.
    pub reads: bool,
    /// Its popup is open.
    pub open: bool,
    pub off: f32,
    pub seen: f32,
    /// The pointer has it: its place is empty.
    pub away: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Shown<'a> {
    pub buttons: Vec<Button<'a>>,
    /// The window is behind another.
    pub behind: bool,
    /// The "»" has a popup under it.
    pub more: bool,
}

/// An extension's picture in the middle of `rect`: one of a single colour is `ink`, or `accent`
/// where it may read the page; another has its own colours there, and is grey elsewhere. `by` is how
/// large it is beside the toolbar's.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_face(canvas: &mut Canvas<'_>, rect: RectF, by: f32, face: &Face, (ink, accent): (u32, u32), reads: bool, behind: bool, seen: f32) {
    let side = (face.picture.width as f32 * by).round();
    let at = RectF::new((rect.center_x() - side * 0.5).round(), (rect.center_y() - side * 0.5).round(), side, side);
    let lit = reads && !behind;
    if face.plain {
        canvas.blit_bitmap(&bar::tinted(&face.picture, if lit { accent } else { ink }), at, seen);
    } else {
        let seen = if behind { seen * BEHIND } else { seen };
        if reads {
            canvas.blit_bitmap(&face.picture, at, seen);
        } else {
            canvas.blit_bitmap(&bar::greyed(&face.picture), at, seen);
        }
    }
}

/// The menu of an extension's button.
fn button_menu(t: &SonariStrings, id: &str) -> menus::Builder {
    let mut b = menus::Builder::default();
    b.item(t.ext_manage, WebIcon::Puzzle, None, Action::Extension(ExtAction::Manage(id.to_string())))
        .separator()
        .item(t.ext_from_bar, WebIcon::Close, None, Action::Extension(ExtAction::TakeOut(id.to_string())));
    b
}

/// What is round a popup at `rect`; nothing of it is over the popup but the line at its edge.
fn draw_frame(canvas: &mut Canvas<'_>, rect: RectF, dark: bool, s: f32) {
    let radius = super::web::OVERLAY_RADIUS * s;
    super::glass::panel_shadow(canvas, rect, radius, dark, s);
    canvas.clear_rounded_rect(rect, radius);
    super::glass::panel_edge(canvas, rect, radius, dark, s);
}

impl SonariApp {
    /// The extensions that have a button here, in order: those that are on and were not taken out.
    /// A private window has none.
    fn extension_row(&self) -> Vec<String> {
        if self.private || self.is_settings() {
            return Vec::new();
        }
        let on = self.engine_extensions.iter().filter(|e| e.enabled).map(|e| e.id.as_str());
        self.prefs.settings.extension_bar.row(on).into_iter().map(str::to_string).collect()
    }

    /// The extensions, or the settings, changed: the buttons are what they say.
    pub(super) fn follow_extensions(&mut self) {
        let bar = &self.prefs.settings.extension_bar;
        for ext in &mut self.about.extensions {
            ext.shown = bar.shows(&ext.id);
        }
        if self.ext_buttons.held.is_none() {
            let row = self.extension_row();
            self.set_extension_row(row, true);
        }
    }

    fn set_extension_row(&mut self, row: Vec<String>, animate: bool) {
        if row == self.ext_buttons.row {
            return;
        }
        let places = |app: &Self| app.layout.extensions.iter().map(|r| r.x).collect::<Vec<f32>>();
        let before = places(self);
        let first = self.ext_buttons.row.is_empty();
        let animate = animate && !first && !self.reduced_motion();
        let count = row.len();
        let same = count == self.ext_buttons.row.len();
        if same {
            self.ext_buttons.go(row, &before, &before, animate);
        } else {
            // The layout asks how many there are.
            let old = std::mem::replace(&mut self.ext_buttons.row, row.clone());
            self.relayout();
            self.damage.mark(Damage::Full);
            let now = places(self);
            self.ext_buttons.row = old;
            self.ext_buttons.go(row, &before, &now, animate);
        }
        self.mark_chrome();
    }

    /// Reads the buttons' pictures and what else they need from the extensions' files, once each.
    pub(super) fn read_extension_buttons(&mut self) {
        let side = (PICTURE * self.scale).round() as u32;
        let ids: Vec<String> = self.engine_extensions.iter().map(|e| e.id.clone()).collect();
        self.ext_buttons.known.retain(|id, _| ids.contains(id));
        for id in ids {
            if self.ext_buttons.known.get(&id).is_some_and(|k| k.face.as_ref().is_none_or(|f| f.picture.width == side)) {
                continue;
            }
            let Some(folder) = extensions::folder_of(&id) else {
                continue;
            };
            let Some(manifest) = extensions::read_manifest(&folder) else {
                continue;
            };
            let read = |path: &String| {
                let bytes = std::fs::read(folder.join(path)).ok()?;
                bar::face(&super::image::decode_bytes(&bytes, 256)?, side)
            };
            let face = manifest.button_icon.as_ref().and_then(read).or_else(|| manifest.icon.as_ref().and_then(read));
            let known = Known { face, title: manifest.title, hosts: manifest.hosts, popup: manifest.popup, options: manifest.options, worker: manifest.worker };
            self.ext_buttons.known.insert(id, known);
        }
    }

    /// An extension's files changed, or it is gone: they are read again.
    pub(super) fn forget_extension_button(&mut self, id: &str) {
        self.ext_buttons.known.remove(id);
    }

    pub(super) fn step_extension_buttons(&mut self, dt: f32) {
        if self.ext_buttons.moving() {
            let motion = MotionPreference::from_reduced(self.reduced_motion());
            self.ext_buttons.step(dt, motion);
            self.mark_chrome();
        }
    }

    /// What the tooltip of the `n`th button says.
    pub(super) fn extension_tip(&self, n: usize) -> Option<String> {
        let id = self.ext_buttons.row.get(n)?;
        let title = self.ext_buttons.known.get(id).and_then(|k| k.title.clone());
        title.or_else(|| self.engine_extensions.iter().find(|e| e.id == *id).map(|e| e.name.clone()))
    }

    /// The menu of the `n`th button.
    pub(super) fn extension_menu(&self, n: usize) -> Option<menus::Builder> {
        Some(button_menu(self.strings(), self.ext_buttons.row.get(n)?))
    }

    /// The "»": those with no room, each as its button would be.
    pub(super) fn open_more_extensions(&mut self) {
        let Some(from) = self.layout.extensions_more else {
            return;
        };
        let mut menu = menus::Builder::default();
        for id in self.ext_buttons.rest(self.layout.extensions.len()) {
            if let Some(ext) = self.engine_extensions.iter().find(|e| e.id == *id) {
                menu.item(&ext.name, GlassMenuIcon::None, None, Action::Extension(ExtAction::Open(id.clone())));
            }
        }
        self.menu_below(from, menu);
    }

    pub(super) fn extension_act(&mut self, window: &mut MakoAppWindow, action: ExtAction) {
        match action {
            ExtAction::Open(id) => self.click_extension(window, &id),
            ExtAction::Manage(id) => self.open_settings_at(window, Some(Place::Extension(id))),
            ExtAction::TakeOut(id) => self.show_extension(window, &id, false),
            ExtAction::All => self.open_settings(window, super::prefs::Pane::Extensions),
        }
    }

    /// Puts the button of an extension in the toolbar, or takes it out, in every window.
    pub(super) fn show_extension(&mut self, window: &mut MakoAppWindow, id: &str, on: bool) {
        self.prefs.settings.extension_bar.show(id, on);
        self.settings_changed(window);
    }

    /// A click on the `n`th button.
    pub(super) fn press_extension(&mut self, window: &mut MakoAppWindow, n: usize) {
        if let Some(id) = self.ext_buttons.row.get(n).cloned() {
            self.click_extension(window, &id);
        }
    }

    /// Opens the popup of extension `id` under its button. One with no popup is told of the click, and
    /// one that listens for none opens its options.
    fn click_extension(&mut self, window: &mut MakoAppWindow, id: &str) {
        let place = self.ext_buttons.row.iter().position(|r| r == id);
        let shown = place.and_then(|n| Some((Hit::Extension(n), *self.layout.extensions.get(n)?)));
        let Some((from, button)) = shown.or_else(|| Some((Hit::MoreExtensions, self.layout.extensions_more?))) else {
            return;
        };
        let Some(known) = self.ext_buttons.known.get(id).cloned() else {
            return;
        };
        self.close_popovers();
        self.list_dirty = true;
        if let Some(popup) = known.popup {
            let top = (self.layout.chrome.bottom() + UNDER * self.scale) as i32;
            let page = self.tabs.active().map(|t| t.url.clone());
            self.web.open_overlay(&format!("chrome-extension://{id}/{popup}"), (button.center_x().round() as i32, top), page.as_deref());
            self.ext_buttons.open = Some((id.to_string(), from));
        } else if known.worker {
            let page = self.tabs.active().map(|t| t.url.clone()).filter(|url| url.starts_with("http"));
            self.web.click_extension(id, page.as_deref());
        } else {
            self.open_extension_options(window, id);
        }
        self.mark_chrome();
    }

    /// The options of an extension whose button has nothing else to do.
    pub(super) fn open_extension_options(&mut self, window: &mut MakoAppWindow, id: &str) {
        if let Some(options) = self.ext_buttons.known.get(id).and_then(|known| known.options.clone()) {
            self.open_tab(window, &format!("chrome-extension://{id}/{options}"), true);
        }
    }

    /// A press with an extension's popup open. True when it was on the button the popup hangs from,
    /// which only closes it.
    pub(super) fn popup_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        if self.web.overlay().is_none_or(|popup| popup.contains(x as i32, y as i32)) {
            return false;
        }
        self.web.close_overlay();
        let own = self.ext_buttons.open.take().is_some_and(|(_, from)| self.chrome_at(x, y) == Some(from));
        self.mark_chrome();
        if own {
            self.focus_page(window);
        }
        own
    }

    /// The popup may have closed by itself, or with what was done elsewhere: its button knows.
    pub(super) fn follow_popup(&mut self) {
        if self.ext_buttons.open.is_some() && self.web.overlay().is_none() {
            self.ext_buttons.open = None;
            self.mark_chrome();
        }
        self.frame_popup();
    }

    /// The engine draws no line and no shadow round the popup: they are the other panels', shown
    /// and gone with it.
    fn frame_popup(&mut self) {
        let (dark, s) = (self.palette().dark, self.scale);
        let framed = self.web.popup_shown().map(|at| (at, dark, s));
        if framed == self.ext_buttons.framed {
            return;
        }
        self.ext_buttons.framed = framed;
        let Some(layer) = self.popup_layer.as_mut() else {
            return;
        };
        layer.set_animated(false);
        let Some((at, ..)) = framed else {
            return layer.hide();
        };
        let pad = (super::glass::SHADOW_PAD * s).round() as i32;
        let (w, h) = ((at.width + pad * 2) as usize, (at.height + pad * 2) as usize);
        let mut pixels = vec![0u32; w * h];
        draw_frame(&mut Canvas::new(&mut pixels, w, h), RectF::new(pad as f32, pad as f32, at.width as f32, at.height as f32), dark, s);
        let _ = layer.show(at.x - pad, at.y - pad, w as u32, h as u32, &pixels);
    }

    /// Escape closes the popup. False when there is none.
    pub(super) fn close_popup(&mut self) -> bool {
        let open = self.web.overlay().is_some();
        if open {
            self.web.close_overlay();
            self.follow_popup();
        }
        open
    }

    // Moving them.

    /// The button went down on the `n`th with Ctrl held.
    pub(super) fn hold_extension(&mut self, n: usize, x: f32, y: f32) {
        if let Some(id) = self.ext_buttons.row.get(n).cloned() {
            let row = self.ext_buttons.row.clone();
            self.ext_buttons.held = Some(Held { id, from: (x, y), at: (x, y), moved: false, row });
        }
    }

    /// The pointer moved. True while a button goes with it.
    pub(super) fn drag_extension(&mut self, window: &MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(mut held) = self.ext_buttons.held.clone() else {
            return false;
        };
        held.at = (x, y);
        if !held.moved {
            let slack = SLACK * self.scale;
            if (x - held.from.0).abs() <= slack && (y - held.from.1).abs() <= slack {
                return true;
            }
            held.moved = true;
            self.pressed = None;
            self.buttons.set_pressed(None);
            self.buttons.set_hovered(None);
            self.hovered = None;
            self.mark_chrome();
        }
        let row = self.row_with(&held);
        self.ext_buttons.held = Some(held);
        self.set_extension_row(row, true);
        self.show_held_extension(window);
        true
    }

    /// The row with what is held where the pointer is, or without it when that is out of the toolbar.
    fn row_with(&self, held: &Held) -> Vec<String> {
        let mut row: Vec<String> = held.row.iter().filter(|id| **id != held.id).cloned().collect();
        let near = NEAR * self.scale;
        let bar = self.layout.toolbar;
        let inside = held.at.1 >= bar.y - near && held.at.1 <= bar.bottom() + near && held.at.0 >= bar.x && held.at.0 <= bar.right();
        if inside {
            let shown = self.layout.extensions.len();
            let slot = match self.layout.extensions.first() {
                Some(first) => bar::slot_at(held.at.0, first.x, first.width, shown.max(1)),
                None => 0,
            };
            row.insert(slot.min(row.len()), held.id.clone());
        }
        row
    }

    /// The picture that goes with the pointer.
    fn show_held_extension(&mut self, window: &MakoAppWindow) {
        let Some(held) = self.ext_buttons.held.as_ref().filter(|h| h.moved) else {
            return;
        };
        let side = super::layout::ITEM_W * self.scale;
        let room = side.round() as usize;
        self.ghost_pixels.clear();
        self.ghost_pixels.resize(room * room, 0);
        let palette = self.palette();
        let ink = super::glass::ink(palette.dark, super::glass::Weight::Full, true, true);
        let rect = RectF::new(0.0, 0.0, room as f32, room as f32);
        let mut canvas = Canvas::new(&mut self.ghost_pixels, room, room);
        match self.ext_buttons.known.get(&held.id).and_then(|k| k.face.as_ref()) {
            Some(face) => draw_face(&mut canvas, rect, 1.0, face, (ink, palette.blue), true, false, 1.0),
            None => self.scene.draw_extension_sign(&mut canvas, rect, ink, self.scale),
        }
        let at = (held.at.0 - side * 0.5, held.at.1 - side * 0.5);
        self.show_aloft(window, at, (room as u32, room as u32));
    }

    /// The button came up. True when one was held: it stays where it was let go, and out of the
    /// toolbar it is taken away.
    pub(super) fn let_go_extension(&mut self, window: &mut MakoAppWindow) -> bool {
        let Some(held) = self.ext_buttons.held.take() else {
            return false;
        };
        self.pressed = None;
        self.buttons.set_pressed(None);
        self.mark_chrome();
        if !held.moved {
            return true;
        }
        self.hide_ghost();
        let row = self.ext_buttons.row.clone();
        let bar = &mut self.prefs.settings.extension_bar;
        match row.iter().position(|id| *id == held.id) {
            Some(n) => {
                bar.arrange(&row);
                // It goes home from under the pointer.
                if let Some(rect) = self.layout.extensions.get(n).filter(|_| !self.reduced_motion()) {
                    let mut way = Way::HERE;
                    way.off.value = held.at.0 - rect.center_x();
                    self.ext_buttons.ways.insert(held.id, way);
                }
            }
            None => bar.show(&held.id, false),
        }
        self.settings_changed(window);
        true
    }

    /// Escape, or the mouse taken away: the row is as it was. False when none was held.
    pub(super) fn drop_extension(&mut self) -> bool {
        let Some(held) = self.ext_buttons.held.take() else {
            return false;
        };
        if held.moved {
            self.hide_ghost();
            self.set_extension_row(held.row, true);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::window::IconBitmap;

    fn row(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn settle(buttons: &mut ExtButtons) -> usize {
        (0..600).find(|_| {
            buttons.step(1.0 / 120.0, MotionPreference::Full);
            !buttons.moving()
        })
        .expect("it settles")
    }

    #[test]
    fn a_button_moved_glides_and_then_nothing_moves() {
        let mut b = ExtButtons::default();
        let at = [100.0, 136.0, 172.0];
        b.go(row(&["a", "b", "c"]), &[], &at, false);
        assert!(!b.moving(), "the first ones are there at once");
        b.go(row(&["b", "a", "c"]), &at, &at, true);
        let off = |b: &ExtButtons| b.shown("", false).buttons.iter().map(|b| b.off).collect::<Vec<_>>();
        assert_eq!(off(&b), [36.0, -36.0, 0.0], "each still where it was");
        // Moved again on the way, it goes on from where it is.
        b.step(0.02, MotionPreference::Full);
        let mid = off(&b);
        b.go(row(&["a", "b", "c"]), &at, &at, true);
        assert!((off(&b)[0] - (mid[1] + 36.0)).abs() < 0.01 && off(&b)[0].abs() < 36.0);
        assert!(settle(&mut b) < 200);
        assert!(b.ways.is_empty() && off(&b) == [0.0; 3], "0% at rest");
    }

    #[test]
    fn a_new_button_comes_and_without_motion_it_is_there() {
        let mut b = ExtButtons::default();
        b.go(row(&["a"]), &[], &[136.0], false);
        b.go(row(&["a", "b"]), &[136.0], &[100.0, 136.0], true);
        let seen = b.shown("", false).buttons.iter().map(|b| b.seen).collect::<Vec<_>>();
        assert_eq!(seen, [1.0, 0.0]);
        b.step(0.008, MotionPreference::Reduced);
        assert!(!b.moving());
        b.go(row(&["a", "b", "c"]), &[100.0, 136.0], &[64.0, 100.0], false);
        assert!(!b.moving());
        assert_eq!(b.rest(2), ["c"], "what does not fit is under the more button");
    }

    #[test]
    fn a_picture_says_whether_the_page_may_be_read() {
        let plain = Face { picture: IconBitmap::new(4, 4, vec![0xFF00_0000; 16]), plain: true };
        let coloured = Face { picture: IconBitmap::new(4, 4, vec![0xFFFF_0000; 16]), plain: false };
        let show = |face: &Face, reads: bool, behind: bool| {
            let mut px = vec![0xFFFF_FFFFu32; 64];
            let mut canvas = Canvas::new(&mut px, 8, 8);
            draw_face(&mut canvas, RectF::new(0.0, 0.0, 8.0, 8.0), 1.0, face, (0xFF20_2020, 0xFF00_7AFF), reads, behind, 1.0);
            px[4 * 8 + 4]
        };
        assert_eq!((show(&plain, true, false), show(&plain, false, false)), (0xFF00_7AFF, 0xFF20_2020));
        assert_eq!(show(&plain, true, true), 0xFF20_2020, "no accent in a window behind");
        assert_eq!(show(&coloured, true, false), 0xFFFF_0000);
        let grey = show(&coloured, false, false);
        assert!(grey >> 16 & 0xFF == grey & 0xFF && grey != 0xFFFF_FFFF);
        let faint = show(&coloured, true, true);
        assert!(faint & 0xFF > 150 && faint >> 16 & 0xFF == 0xFF, "fainter, and still red");
    }

    #[test]
    fn a_buttons_menu_manages_it_or_takes_it_out() {
        let t = super::super::sonari_strings_in(shell_core::i18n::Language::PtBr);
        let menu = button_menu(t, "abc").pending((0.0, 0.0), crate::glass_menu::AnchorPlacement::Cursor);
        let actions: Vec<_> = menu.actions.iter().map(|(_, a)| a.clone()).collect();
        assert_eq!(actions, [Action::Extension(ExtAction::Manage("abc".into())), Action::Extension(ExtAction::TakeOut("abc".into()))]);
    }

    #[test]
    fn a_popup_has_a_line_and_a_shadow_round_it_and_nothing_over_it() {
        for dark in [false, true] {
            for s in [1.0f32, 1.5, 2.0] {
                let pad = super::super::glass::SHADOW_PAD * s;
                let (w, h) = ((120.0 * s + pad * 2.0) as usize, (90.0 * s + pad * 2.0) as usize);
                let mut pixels = vec![0u32; w * h];
                draw_frame(&mut Canvas::new(&mut pixels, w, h), RectF::new(pad, pad, 120.0 * s, 90.0 * s), dark, s);
                let at = |x: f32, y: f32| pixels[(y * s + pad) as usize * w + (x * s + pad) as usize] >> 24;
                assert_eq!((at(60.0, 45.0), at(60.0, 5.0), at(5.0, 45.0)), (0, 0, 0), "what the page draws is not dimmed");
                assert!(at(60.0, 92.0) > 0, "a shadow under it");
                assert_eq!((pixels[0] >> 24, pixels[w * h - 1] >> 24), (0, 0), "which ends in its layer");
            }
        }
    }
}

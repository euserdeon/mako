//! The balloons a profile's symbol and colour are chosen in, over the settings: all of them on one
//! panel of glass, beside what opened it. They are the same on a profile's page and on the sheet one
//! is made with. And the few symbols on the line of a form, before the button for the rest.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::{RectF, inflate};
use mako_ui::tokens::ThemeTokens as Palette;
use shell_core::sonari::profiles::{Symbol, Tint};

use super::dialog::{AskKind, Part};
use super::glass::{SHADOW_PAD, panel_glass};
use super::glass_layer::{GlassLayer, Rank};
use super::prefs::{Key, PrefHit, index_of};
use super::prefs_places::Place;
use super::scene::{Scene, mix};
use super::{Damage, SonariApp, menu_look};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// The symbols on a line: how many, how big, from one to the next, and how far in the first is.
pub(super) const ON_LINE: usize = 5;
pub(super) const MARK: f32 = 28.0;
pub(super) const MARK_STEP: f32 = 40.0;
pub(super) const MARK_IN: f32 = 4.0;
/// The well of the colour.
pub(super) const WELL: (f32, f32) = (34.0, 23.0);
/// A symbol and a colour on their balloons.
const ROUND: f32 = 36.0;
const DOT: f32 = 30.0;
/// From a balloon to what opened it, and to the edge of the window.
const GAP: f32 = 8.0;
const EDGE: f32 = 8.0;

/// The symbols on a line: the first there are, and the chosen one last when it is none of these.
pub(super) fn on_line(chosen: Symbol) -> [Symbol; ON_LINE] {
    let mut line: [Symbol; ON_LINE] = std::array::from_fn(|n| Symbol::ALL[n]);
    if !line.contains(&chosen) {
        line[ON_LINE - 1] = chosen;
    }
    line
}

/// Where the symbols of a line are, with the button for the rest of them last.
pub(super) fn line_cells(x: f32, y: f32, s: f32) -> [RectF; ON_LINE + 1] {
    let side = (MARK * s).round();
    std::array::from_fn(|n| RectF::new(x + ((MARK_IN + n as f32 * MARK_STEP) * s).round(), y, side, side))
}

/// The one `by` places along the line from `now`; none past its ends.
pub(super) fn beside_on_line(chosen: Symbol, now: usize, by: isize) -> Option<usize> {
    let line = on_line(chosen);
    let at = line.iter().position(|&symbol| Some(&symbol) == Symbol::ALL.get(now))?;
    line.get(at.checked_add_signed(by)?).map(|&symbol| index_of(&Symbol::ALL, symbol))
}

/// What a balloon has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Of {
    Symbols,
    Tints,
}

/// One way to lay a balloon out: how many on a line, from one to the next, from its edge to the
/// middle of the first, and whether it goes under what opened it or beside it.
struct Way {
    across: usize,
    step: (f32, f32),
    pad: (f32, f32),
    under: bool,
}

/// The first one there is room for is taken; the last one always.
const SYMBOL_WAYS: [Way; 2] = [
    Way { across: 6, step: (48.0, 46.0), pad: (34.0, 34.0), under: false },
    Way { across: 9, step: (44.0, 44.0), pad: (30.0, 30.0), under: true },
];
const TINT_WAYS: [Way; 2] = [
    Way { across: 4, step: (54.0, 48.0), pad: (37.0, 46.0), under: true },
    Way { across: 4, step: (54.0, 48.0), pad: (37.0, 46.0), under: false },
];

impl Of {
    fn count(self) -> usize {
        match self {
            Self::Symbols => Symbol::ALL.len(),
            Self::Tints => Tint::ALL.len(),
        }
    }

    fn ways(self) -> &'static [Way; 2] {
        match self {
            Self::Symbols => &SYMBOL_WAYS,
            Self::Tints => &TINT_WAYS,
        }
    }
}

/// A balloon as laid out in the window.
#[derive(Clone, Debug)]
struct Balloon {
    panel: RectF,
    cells: Vec<RectF>,
    across: usize,
}

/// The balloon that comes out of `anchor` in a window of `w` by `h` pixels, never past its edges.
fn place(of: Of, anchor: RectF, (w, h): (f32, f32), s: f32) -> Balloon {
    let px = |v: f32| (v * s).round();
    let count = of.count();
    let size = |way: &Way| {
        let lines = count.div_ceil(way.across);
        (px(way.pad.0 * 2.0 + way.step.0 * (way.across - 1) as f32), px(way.pad.1 * 2.0 + way.step.1 * (lines - 1) as f32))
    };
    let corner = |way: &Way| {
        let (wide, tall) = size(way);
        if way.under { (anchor.center_x() - wide * 0.5, anchor.bottom() + px(GAP)) } else { (anchor.right() + px(GAP), anchor.center_y() - tall * 0.5) }
    };
    let fits = |way: &&Way| {
        let ((x, y), (wide, tall)) = (corner(way), size(way));
        if way.under { y + tall <= h - px(EDGE) } else { x + wide <= w - px(EDGE) }
    };
    let [_, last] = of.ways();
    let way = of.ways().iter().find(fits).unwrap_or(last);
    let ((x, y), (wide, tall)) = (corner(way), size(way));
    let x = x.min(w - px(EDGE) - wide).max(px(EDGE)).round();
    let y = y.min(h - px(EDGE) - tall).max(px(EDGE)).round();
    let side = px(if of == Of::Symbols { ROUND } else { DOT });
    let cell = |n: usize| {
        let (cx, cy) = (x + px(way.pad.0 + way.step.0 * (n % way.across) as f32), y + px(way.pad.1 + way.step.1 * (n / way.across) as f32));
        RectF::new((cx - side * 0.5).round(), (cy - side * 0.5).round(), side, side)
    };
    Balloon { panel: RectF::new(x, y, wide, tall), cells: (0..count).map(cell).collect(), across: way.across }
}

impl Balloon {
    /// The one at `(x, y)`: each has the room up to the next one's.
    fn cell_at(&self, x: f32, y: f32, s: f32) -> Option<usize> {
        self.cells.iter().position(|cell| inflate(*cell, 4.0 * s).contains(x, y))
    }

    /// Where the arrows go from `at`.
    fn beside(&self, at: usize, (across, down): (isize, isize)) -> usize {
        let to = at.checked_add_signed(across + down * self.across as isize);
        // Sideways it stays on its line.
        to.filter(|&to| to < self.cells.len() && (down != 0 || to / self.across == at / self.across)).unwrap_or(at)
    }
}

/// The balloon that is out.
struct Open {
    of: Of,
    anchor: RectF,
    /// It is for the profile being made on a sheet, or for the one whose page this is.
    sheet: bool,
    place: Place,
    room: (i32, i32, f32),
    chosen: usize,
    /// Where the keyboard is on it, and whether it was used there.
    at: usize,
    ring: bool,
    hover: Option<usize>,
    pressed: Option<usize>,
    balloon: Balloon,
}

/// The balloon of the settings, with the layer it is drawn on.
#[derive(Default)]
pub(super) struct Picks {
    /// Made when the first one comes out, and only in the settings' window.
    pub layer: Option<GlassLayer>,
    pixels: Vec<u32>,
    open: Option<Open>,
    pub dirty: bool,
}

impl Picks {
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }
}

/// How far `(x, y)` is out of `rect`, whose ends are half rounds.
fn capsule(rect: RectF, x: f32, y: f32) -> f32 {
    let radius = rect.height * 0.5;
    let dx = ((x - rect.center_x()).abs() - (rect.width * 0.5 - radius)).max(0.0);
    dx.hypot(y - rect.center_y()) - radius
}

/// `tint` over the whole of `rect`, which is a round or has round ends: that of none of them is dark
/// on one side and white on the other.
pub(super) fn draw_tint(canvas: &mut Canvas<'_>, tint: Tint, rect: RectF) {
    let on = inflate(rect, 1.0);
    let Some(argb) = tint.argb() else {
        canvas.fill_sdf(on, 0xFF_F4F4F4, |x, y| capsule(rect, x, y));
        let half = |x: f32, y: f32| (x - rect.center_x() + y - rect.center_y()) * std::f32::consts::FRAC_1_SQRT_2;
        canvas.fill_sdf(on, 0xFF_48484A, |x, y| capsule(rect, x, y).max(half(x, y)));
        // White on white, it has an edge.
        return canvas.fill_sdf(on, 0x2B_000000, |x, y| (capsule(rect, x, y) + 0.5).abs() - 0.5);
    };
    canvas.fill_sdf(on, argb, |x, y| capsule(rect, x, y));
}

/// What is under something round to be chosen, by how it is touched.
fn under(palette: &Palette, rest: f32, over: bool, held: bool) -> u32 {
    with_alpha(palette.primary, if held { rest + 0.13 } else if over { rest + 0.07 } else { rest })
}

impl Scene {
    /// A symbol on its round; the chosen one has a ring of the accent, and is of it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_symbol(&mut self, canvas: &mut Canvas<'_>, symbol: Symbol, rect: RectF, rest: f32, on: bool, over: bool, held: bool, palette: &Palette, s: f32) {
        let (cx, cy, radius) = (rect.center_x(), rect.center_y(), rect.width * 0.5);
        if on {
            let deep = if palette.dark { mix(palette.blue, 0xFF_000000, 0.62) } else { mix(palette.blue, 0xFF_FFFFFF, 0.82) };
            canvas.fill_circle(cx, cy, radius + 3.0 * s, palette.blue);
            canvas.fill_circle(cx, cy, radius + s, deep);
        } else {
            canvas.fill_circle(cx, cy, radius, under(palette, rest, over, held));
        }
        let ink = if on { palette.blue } else { with_alpha(palette.primary, 0.72) };
        self.profile_marks.draw(canvas, symbol, (cx, cy), rect.width * 0.54, ink);
    }

    /// The button for all of the symbols, after the few on a line.
    pub(super) fn draw_more(&mut self, canvas: &mut Canvas<'_>, rect: RectF, over: bool, held: bool, palette: &Palette, s: f32) {
        canvas.fill_circle(rect.center_x(), rect.center_y(), rect.width * 0.5, under(palette, 0.11, over, held));
        for n in [-1.0f32, 0.0, 1.0] {
            canvas.fill_circle(rect.center_x() + n * 5.0 * s, rect.center_y(), 1.5 * s, with_alpha(palette.primary, 0.72));
        }
    }

    /// The well of a colour, which opens them all.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_well(&mut self, canvas: &mut Canvas<'_>, tint: Tint, rect: RectF, over: bool, held: bool, palette: &Palette, s: f32) {
        canvas.fill_rounded_rect(rect, (rect.height * 0.5).round(), under(palette, 0.11, over, held));
        draw_tint(canvas, tint, inflate(rect, -(2.5 * s).round()));
    }

    fn draw_picks(&mut self, canvas: &mut Canvas<'_>, open: &Open, palette: &Palette, s: f32) {
        for (n, &cell) in open.balloon.cells.iter().enumerate() {
            let (on, over) = (n == open.chosen, open.hover == Some(n));
            let held = over && open.pressed == Some(n);
            match open.of {
                Of::Symbols => self.draw_symbol(canvas, Symbol::ALL[n], cell, 0.06, on, over, held, palette, s),
                Of::Tints => {
                    draw_tint(canvas, Tint::ALL[n], if held { inflate(cell, -s) } else { cell });
                    if on || over {
                        let (cx, cy, radius) = (cell.center_x(), cell.center_y(), cell.width * 0.5 + 2.5 * s);
                        let argb = if on { palette.blue } else { with_alpha(palette.primary, 0.3) };
                        canvas.fill_sdf(inflate(cell, 5.0 * s), argb, |x, y| ((x - cx).hypot(y - cy) - radius).abs() - 1.25 * s);
                    }
                }
            }
            if open.ring && n == open.at {
                let round = inflate(cell, if on { 4.0 * s } else { 0.0 });
                canvas.focus_ring(round, (round.height * 0.5).round(), with_alpha(palette.blue, 0.6), s);
            }
        }
    }
}

impl SonariApp {
    /// Brings out the balloon of `of` from `anchor` in the window, for the profile on the `sheet` in
    /// front or for the one whose page is shown. With `keys` the keyboard is on the chosen one.
    pub(super) fn open_picks(&mut self, of: Of, anchor: RectF, chosen: usize, sheet: bool, keys: bool) {
        if !self.is_settings() {
            return;
        }
        let room = (self.width as i32, self.height as i32, self.scale);
        let balloon = place(of, anchor, (self.width as f32, self.height as f32), self.scale);
        self.picks.open = Some(Open { of, anchor, sheet, place: self.prefs_nav.place.clone(), room, chosen, at: chosen, ring: keys, hover: None, pressed: None, balloon });
        self.picks.dirty = true;
        self.pref_hover = None;
        self.damage.mark(Damage::Full);
    }

    pub(super) fn close_picks(&mut self) -> bool {
        let open = self.picks.open.take().is_some();
        if open {
            if let Some(layer) = self.picks.layer.as_mut() {
                layer.hide();
            }
            self.damage.mark(Damage::Full);
        }
        open
    }

    /// Draws the balloon on its layer, as it is now. One whose profile is no longer in front goes.
    pub(super) fn show_picks(&mut self, window: &mut MakoAppWindow) {
        let on_sheet = self.front_sheet().map(|n| matches!(self.sheets[n].ask.kind, AskKind::Profile(_)));
        let Some(open) = &self.picks.open else {
            return;
        };
        if on_sheet != open.sheet.then_some(true) || open.place != self.prefs_nav.place {
            self.close_picks();
            return;
        }
        let (now, s) = ((self.width as i32, self.height as i32, self.scale), self.scale);
        if open.room != now {
            // The window went to another size, or to a display of another scale.
            if open.room.2 != s {
                self.close_picks();
                return;
            }
            let balloon = place(open.of, open.anchor, (now.0 as f32, now.1 as f32), s);
            if let Some(open) = &mut self.picks.open {
                (open.balloon, open.room) = (balloon, now);
            }
            self.picks.dirty = true;
        }
        if !std::mem::take(&mut self.picks.dirty) {
            return;
        }
        if self.picks.layer.is_none() {
            self.picks.layer = GlassLayer::new(window, &self.shared, Rank::Picks);
            let (theme, animated) = (super::menus::theme(self.appearance, self.dark()), !self.reduced_motion());
            if let Some(layer) = self.picks.layer.as_mut() {
                layer.set_animated(animated);
                layer.dress(&theme, s);
            }
        }
        let palette = self.tokens_on(self.picks.layer.as_ref());
        let Picks { layer: Some(layer), pixels, open: Some(open), .. } = &mut self.picks else {
            return;
        };
        let canvas = inflate(open.balloon.panel, (SHADOW_PAD * s).round());
        let (w, h) = (canvas.width as usize, canvas.height as usize);
        pixels.clear();
        pixels.resize(w * h, 0);
        // It is laid out in the window, and drawn from the corner of what it is drawn on.
        let mut moved = Open { balloon: open.balloon.clone(), place: Place::default(), ..*open };
        for cell in &mut moved.balloon.cells {
            (cell.x, cell.y) = (cell.x - canvas.x, cell.y - canvas.y);
        }
        self.scene.draw_picks(&mut Canvas::new(pixels, w, h), &moved, &palette, s);
        let glass = panel_glass(open.balloon.panel, canvas, menu_look::radii(s).0);
        let _ = layer.show_panel(canvas.x as i32, canvas.y as i32, w as u32, h as u32, pixels, Some(glass));
    }

    /// The pointer, while a balloon is out: nothing under it answers.
    pub(super) fn picks_hover(&mut self, x: f32, y: f32) -> bool {
        let s = self.scale;
        let Some(open) = self.picks.open.as_mut() else {
            return false;
        };
        let over = open.balloon.cell_at(x, y, s);
        if open.hover != over {
            open.hover = over;
            self.picks.dirty = true;
            self.damage.mark(Damage::Chrome);
        }
        true
    }

    /// A click beside the balloon only closes it, as on the Mac.
    pub(super) fn picks_press(&mut self, x: f32, y: f32) -> bool {
        let s = self.scale;
        let Some(open) = self.picks.open.as_mut() else {
            return false;
        };
        if open.balloon.panel.contains(x, y) {
            open.pressed = open.balloon.cell_at(x, y, s);
            (open.hover, open.ring) = (open.pressed, false);
            self.picks.dirty = true;
            self.damage.mark(Damage::Chrome);
        } else {
            self.close_picks();
        }
        true
    }

    pub(super) fn picks_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let s = self.scale;
        let Some(open) = self.picks.open.as_mut() else {
            return false;
        };
        let over = open.balloon.cell_at(x, y, s);
        if let Some(n) = open.pressed.take().filter(|&n| over == Some(n)) {
            self.pick(window, n, false);
        } else {
            self.picks.dirty = true;
            self.damage.mark(Damage::Chrome);
        }
        true
    }

    /// The keyboard, while a balloon is out: the arrows go along it, Return and the space bar choose,
    /// and Escape puts it back.
    pub(super) fn picks_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let Some(open) = self.picks.open.as_mut() else {
            return false;
        };
        if mods.ctrl || mods.alt {
            self.close_picks();
            return false;
        }
        let way = match key {
            vk::LEFT => (-1, 0),
            vk::RIGHT => (1, 0),
            vk::UP => (0, -1),
            vk::DOWN => (0, 1),
            vk::ENTER | vk::SPACE => {
                let at = open.at;
                self.pick(window, at, true);
                return true;
            }
            vk::ESCAPE | vk::TAB => {
                self.close_picks();
                return true;
            }
            _ => return true,
        };
        (open.at, open.ring) = (open.balloon.beside(open.at, way), true);
        self.picks.dirty = true;
        self.damage.mark(Damage::Chrome);
        true
    }

    /// The `n`th of the balloon is chosen, and it goes. With `keys` the keyboard goes back to what it
    /// is now on the line it came out of.
    fn pick(&mut self, window: &mut MakoAppWindow, n: usize, keys: bool) {
        let Some((of, sheet)) = self.picks.open.as_ref().map(|open| (open.of, open.sheet)) else {
            return;
        };
        self.close_picks();
        if sheet {
            if let Some(at) = self.front_sheet() {
                self.use_sheet_part(at, if of == Of::Symbols { Part::Mark(n) } else { Part::Tint(n) }, keys);
            }
            return;
        }
        let key = if of == Of::Symbols { Key::ProfileSymbol } else { Key::ProfileTint };
        self.pick_pref(window, key, n);
        let now = if of == Of::Symbols { PrefHit::Picture(key, n) } else { PrefHit::Control(key) };
        if keys { self.focus_pref(now) } else { self.prefs_nav.rest_on(now) }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A balloon as it is over a page, on a plain panel in the place of its glass.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::sonari) fn draw_over(scene: &mut Scene, canvas: &mut Canvas<'_>, size: (f32, f32), of: Of, anchor: RectF, chosen: usize, palette: &Palette, s: f32) {
        let open = Open { of, anchor, sheet: false, place: Place::default(), room: (0, 0, s), chosen, at: chosen + 1, ring: true, hover: Some(chosen + 3), pressed: None, balloon: place(of, anchor, size, s) };
        canvas.fill_rounded_rect(open.balloon.panel, menu_look::radii(s).0, if palette.dark { 0xFF_2A2E31 } else { 0xFF_F6F6F8 });
        scene.draw_picks(canvas, &open, palette, s);
    }

    #[test]
    fn the_chosen_symbol_is_always_on_the_line() {
        for symbol in Symbol::ALL {
            let line = on_line(symbol);
            assert_eq!(line.iter().filter(|&&s| s == symbol).count(), 1, "{symbol:?}");
            assert_eq!(line[..ON_LINE - 1], Symbol::ALL[..ON_LINE - 1]);
        }
        let last = Symbol::ALL.len() - 1;
        assert_eq!(beside_on_line(Symbol::ALL[last], last, -1), Some(ON_LINE - 2));
        assert_eq!(beside_on_line(Symbol::ALL[last], last, 1), None);
        assert_eq!(beside_on_line(Symbol::ALL[0], 0, 1), Some(1));
        assert_eq!(beside_on_line(Symbol::ALL[0], 0, -1), None);
    }

    /// From what opens each, on the page and on the sheet, all of a balloon is in the window, apart
    /// from what opened it, and every one of its cells can be clicked.
    #[test]
    fn a_balloon_is_whole_in_the_window_and_beside_what_opened_it() {
        // The "…" and the well of the page (478 tall) and of the sheet (367).
        let places = [(478.0, RectF::new(768.0, 236.0, 28.0, 28.0), RectF::new(564.0, 277.0, 34.0, 23.0)), (367.0, RectF::new(609.0, 144.0, 28.0, 28.0), RectF::new(405.0, 184.0, 34.0, 23.0))];
        for s in [1.0f32, 1.25, 1.5, 2.0, 3.0] {
            for (h, more, well) in places {
                for (of, at) in [(Of::Symbols, more), (Of::Tints, well)] {
                    let at = RectF::new(at.x * s, at.y * s, at.width * s, at.height * s);
                    let b = place(of, at, (973.0 * s, h * s), s);
                    let p = b.panel;
                    assert!(p.x >= 7.0 * s && p.y >= 7.0 * s && p.right() <= 966.0 * s && p.bottom() <= (h - 7.0) * s, "{s} {of:?} {p:?}");
                    let apart = p.x >= at.right() || p.right() <= at.x || p.y >= at.bottom() || p.bottom() <= at.y;
                    assert!(apart, "{s} {of:?} {p:?} over {at:?}");
                    assert_eq!(b.cells.len(), of.count());
                    for (n, cell) in b.cells.iter().enumerate() {
                        assert_eq!(b.cell_at(cell.center_x(), cell.center_y(), s), Some(n));
                        assert!(cell.x >= p.x + 10.0 * s && cell.right() <= p.right() - 10.0 * s && cell.y >= p.y + 10.0 * s && cell.bottom() <= p.bottom() - 10.0 * s, "{s} {of:?} {n}");
                    }
                }
            }
        }
        // As Safari's: four by four, 236 wide.
        let b = place(Of::Tints, RectF::new(564.0, 277.0, 34.0, 23.0), (973.0, 478.0), 1.0);
        assert_eq!((b.panel.width, b.panel.height, b.across), (236.0, 236.0, 4));
        // A window lower than all of it, on a very small screen.
        let b = place(Of::Symbols, RectF::new(768.0, 236.0, 28.0, 28.0), (973.0, 150.0), 1.0);
        assert_eq!(b.panel.y, 8.0);
    }

    #[test]
    fn the_arrows_go_along_a_balloon_and_stop_at_its_edges() {
        let b = place(Of::Tints, RectF::new(564.0, 277.0, 34.0, 23.0), (973.0, 478.0), 1.0);
        assert_eq!((b.beside(0, (1, 0)), b.beside(0, (0, 1)), b.beside(5, (0, -1))), (1, 4, 1));
        assert_eq!((b.beside(3, (1, 0)), b.beside(4, (-1, 0))), (3, 4), "it stays on its line");
        assert_eq!((b.beside(1, (0, -1)), b.beside(15, (0, 1)), b.beside(0, (-1, 0))), (1, 15, 0));
    }
}

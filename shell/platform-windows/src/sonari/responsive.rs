//! Responsive Design Mode, Safari's: the page in a viewport of the size of another screen, with
//! what chooses it over it and handles by its sides. It is all drawn where the page does not reach.
//! What a viewport can be is `shell_core::sonari::responsive`'s; the page is put in it, and told of
//! it, in `web_viewport.rs`. Measures are Safari's, in points.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::{FieldEvent, FieldStyle, TextField};
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::responsive::{self, Handle, Preset, Snap, Viewport};
use shell_ui::GlassMenuIcon;

use super::marks::stroke;
use super::menus::{Action, Builder};
use super::scene::field_style;
use super::web::Bounds;
use super::{Damage, SonariApp, Surface};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{MakoAppWindow, WinCursor, WinModifiers, vk};

/// From the window's bar to the page, and where the middle of what is there is.
const SHELF: f32 = 96.0;
const ROW: f32 = 42.0;
/// What is left round the page for its handles.
const EDGE: f32 = 25.0;
const HANDLE: (f32, f32) = (4.0, 48.0);
const HANDLE_GAP: f32 = 12.0;
/// How far past the page's edge a corner is taken by.
const CORNER: f32 = 16.0;
const ARROWS: (f32, f32) = (7.5, 11.2);
const TURN: (f32, f32) = (12.8, 14.0);
/// How far around what is drawn a control is pressed.
const REACH: (f32, f32) = (5.0, 13.0);
/// A side of the viewport is at most this many figures.
const FIGURES: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Width,
    Height,
}

/// What there is to press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Preset,
    Turn,
    Side(Side),
    Ratio,
    Handle(Handle),
}

/// The viewport being dragged by a handle: from where, and as it was.
#[derive(Clone, Copy, Debug)]
struct Held {
    handle: Handle,
    from: (f32, f32),
    zoom: f32,
    before: Viewport,
}

#[derive(Default)]
pub(super) struct Responsive {
    /// Where all of it was last drawn; none while the page in front is in no viewport.
    geom: Option<Geom>,
    over: Option<Part>,
    held: Option<Held>,
    /// The button the mouse went down on.
    pressed: Option<Part>,
    typing: Option<(Side, TextField)>,
}

impl Responsive {
    pub(super) fn holds(&self) -> bool {
        self.held.is_some() || self.pressed.is_some()
    }

    /// Draws what is around the page in front, which is in `view`.
    pub(super) fn draw(&self, canvas: &mut Canvas<'_>, text: &mut TextEngine, t: &SonariStrings, view: &Viewport, palette: &Palette, s: f32) {
        draw(canvas, text, t, view, self, palette, s);
    }
}

/// Where the page of `view` goes in `room` of a window at scale `s`, and how large it is drawn.
pub(super) fn fit(room: Bounds, view: &Viewport, s: f32) -> (Bounds, f32) {
    let px = |v: f32| (v * s).round();
    let free = ((room.width as f32 - px(EDGE) * 2.0) / s, (room.height as f32 - px(SHELF) - px(EDGE)) / s);
    let zoom = view.zoom(free);
    let (width, height) = view.size();
    let drawn = |side: i32| (px(side as f32 * zoom) as i32).max(1);
    let (width, height) = (drawn(width), drawn(height));
    (Bounds { x: room.x + (room.width - width) / 2, y: room.y + px(SHELF) as i32, width, height }, zoom)
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Geom {
    room: RectF,
    page: RectF,
    zoom: f32,
    preset: RectF,
    turn: RectF,
    width: RectF,
    times: RectF,
    height: RectF,
    percent: RectF,
    line: RectF,
    ratio: RectF,
}

/// What is written over the page.
struct Words {
    preset: String,
    sides: [String; 2],
    percent: String,
    ratio: String,
}

const TIMES: &str = "×";

impl Words {
    fn new(t: &SonariStrings, view: &Viewport, zoom: f32) -> Self {
        let (width, height) = view.size();
        Self {
            preset: preset_name(t, view.preset),
            sides: [width.to_string(), height.to_string()],
            percent: fill(t.responsive_zoom, &[&(zoom * 100.0).round()]),
            ratio: fill(t.responsive_pixels, &[&view.ratio]),
        }
    }
}

/// What a preset is called: whose size it is, or the user's own.
fn preset_name(t: &SonariStrings, preset: Preset) -> String {
    let Some((device, inches)) = preset.device() else {
        return t.responsive_custom.to_string();
    };
    match inches {
        Some(inches) => fill(t.responsive_size, &[&fill(t.responsive_inches, &[&device, &inches])]),
        None => fill(t.responsive_size, &[&device]),
    }
}

impl Geom {
    fn new(text: &mut TextEngine, t: &SonariStrings, (room, view): (Bounds, Viewport), typing: Option<Side>, s: f32) -> Self {
        let (page, zoom) = fit(room, &view, s);
        let rect = |b: Bounds| RectF::new(b.x as f32, b.y as f32, b.width as f32, b.height as f32);
        let (room, page) = (rect(room), rect(page));
        let words = Words::new(t, &view, zoom);
        let size = (Typography::BODY * s).round();
        let mut wide = |words: &str| text.measure_width(words, FontFace::Regular, size);
        // One being written in has room for all it can take.
        let most = wide(&"0".repeat(FIGURES));
        let mut side = |of: Side, n: usize| if typing == Some(of) { most } else { wide(&words.sides[n]) };
        let sides = [side(Side::Width, 0), side(Side::Height, 1)];
        let arrows = (3.6 + ARROWS.0) * s;
        // Each is that far from the one before it.
        let row = [
            (0.0, wide(&words.preset) + arrows),
            (17.6, TURN.0 * s),
            (19.3, sides[0]),
            (6.0, wide(TIMES)),
            (6.0, sides[1]),
            (20.9, wide(&words.percent)),
            (19.3, s.round().max(1.0)),
            (21.2, wide(&words.ratio) + arrows),
        ];
        let all: f32 = row.iter().map(|(gap, width)| gap * s + width).sum();
        let mut x = (room.center_x() - all * 0.5).max(room.x + 12.0 * s).round();
        let (tall, middle) = (20.0 * s, room.y + (ROW * s).round());
        let mut cells = row.map(|(gap, width)| {
            x += gap * s;
            let cell = RectF::new(x, middle - tall * 0.5, width, tall);
            x += width;
            cell
        });
        cells[6] = RectF::new(cells[6].x.round(), middle - 8.0 * s, cells[6].width, 16.0 * s);
        let [preset, turn, width, times, height, percent, line, ratio] = cells;
        Self { room, page, zoom, preset, turn, width, times, height, percent, line, ratio }
    }

    fn handle(&self, handle: Handle, s: f32) -> RectF {
        let (thick, long, gap) = (HANDLE.0 * s, HANDLE.1 * s, HANDLE_GAP * s);
        let page = self.page;
        match handle {
            Handle::Left => RectF::new(page.x - gap - thick, page.center_y() - long * 0.5, thick, long),
            Handle::Right => RectF::new(page.right() + gap, page.center_y() - long * 0.5, thick, long),
            Handle::Bottom => RectF::new(page.center_x() - long * 0.5, page.bottom() + gap, long, thick),
            Handle::BottomLeft => RectF::new(page.x - CORNER * s, page.bottom(), CORNER * s, CORNER * s),
            Handle::BottomRight => RectF::new(page.right(), page.bottom(), CORNER * s, CORNER * s),
        }
    }

    fn part_at(&self, x: f32, y: f32, s: f32) -> Option<Part> {
        if !self.room.contains(x, y) || self.page.contains(x, y) {
            return None;
        }
        let around = |r: RectF, across: f32, down: f32| RectF::new(r.x - across * s, r.y - down * s, r.width + across * 2.0 * s, r.height + down * 2.0 * s);
        let controls = [
            (self.preset, Part::Preset),
            (self.turn, Part::Turn),
            (self.width, Part::Side(Side::Width)),
            (self.height, Part::Side(Side::Height)),
            (self.ratio, Part::Ratio),
        ];
        if let Some((_, part)) = controls.into_iter().find(|(rect, _)| around(*rect, REACH.0, REACH.1 - 10.0).contains(x, y)) {
            return Some(part);
        }
        // Along the whole of an edge, not by its handle alone.
        let (page, out) = (self.page, EDGE * s);
        Handle::ALL.into_iter().find(|handle| {
            let zone = match handle {
                Handle::Left => RectF::new(page.x - out, page.y, out, page.height),
                Handle::Right => RectF::new(page.right(), page.y, out, page.height),
                Handle::Bottom => RectF::new(page.x, page.bottom(), page.width, out),
                Handle::BottomLeft | Handle::BottomRight => self.handle(*handle, s),
            };
            zone.contains(x, y)
        }).map(Part::Handle)
    }

    fn field(&self, side: Side) -> RectF {
        match side {
            Side::Width => self.width,
            Side::Height => self.height,
        }
    }
}

/// Safari's colours for what is around the page.
struct Ink {
    ground: u32,
    text: u32,
    icon: u32,
    faint: u32,
    line: u32,
}

impl Ink {
    fn of(dark: bool) -> Self {
        if dark {
            Self { ground: 0xFF_464646, text: 0xFF_FFFFFF, icon: 0xFF_EAEAEA, faint: 0xFF_C6C6C6, line: 0xFF_8C8C8C }
        } else {
            Self { ground: 0xFF_E9E9E9, text: 0xFF_3C3C3C, icon: 0xFF_494949, faint: 0xFF_686868, line: 0xFF_A7A7A7 }
        }
    }
}

/// The colour of a control pressed.
fn pressed(ink: u32, held: bool) -> u32 {
    if held { with_alpha(ink, 0.5) } else { ink }
}

/// The field's rectangle, round what is written there.
fn field_rect(text: RectF, s: f32) -> RectF {
    RectF::new(text.x - 4.0, text.y, text.width + 8.0 + 2.0 * s, text.height)
}

fn side_style(palette: &Palette, ink: u32, s: f32) -> FieldStyle {
    FieldStyle { text: ink, ..field_style(palette, s) }
}

fn draw(canvas: &mut Canvas<'_>, text: &mut TextEngine, t: &SonariStrings, view: &Viewport, now: &Responsive, palette: &Palette, s: f32) {
    let Some(geom) = &now.geom else {
        return;
    };
    let ink = Ink::of(palette.dark);
    let size = (Typography::BODY * s).round();
    let mut canvas = canvas.with_clip(ClipRect::from_rect_f(geom.room));
    canvas.fill_rect(geom.room, ink.ground);
    canvas.draw_rounded_shadow(geom.page, 0.0, 8.0 * s, 0.0, 0x4D_000000);
    // What shows until the page is there.
    canvas.fill_rect(geom.page, palette.background | 0xFF00_0000);
    for handle in [Handle::Left, Handle::Right, Handle::Bottom] {
        let rect = geom.handle(handle, s);
        canvas.fill_rounded_rect(rect, rect.width.min(rect.height) * 0.5, with_alpha(if palette.dark { 0xFF_FFFFFF } else { 0xFF_000000 }, 0.10));
    }
    let words = Words::new(t, view, geom.zoom);
    let down = |part: Part| now.pressed == Some(part) && now.over == Some(part);
    for (rect, words, part) in [(geom.preset, &words.preset, Part::Preset), (geom.ratio, &words.ratio, Part::Ratio)] {
        let ink = pressed(ink.text, down(part));
        text.draw_text_in_rect(&mut canvas, words, rect, FontFace::Regular, size, ink);
        draw_arrows(&mut canvas, (rect.right() - ARROWS.0 * 0.5 * s, rect.center_y()), ink, s);
    }
    draw_turn(&mut canvas, geom.turn, pressed(ink.icon, down(Part::Turn)), s);
    for (side, words) in [Side::Width, Side::Height].into_iter().zip(&words.sides) {
        let rect = geom.field(side);
        match now.typing.as_ref().filter(|(typed, _)| *typed == side) {
            Some((_, field)) => {
                let rect = field_rect(rect, s);
                let good = field.is_empty() || responsive::side(field.text()).is_some();
                canvas.fill_rounded_rect(rect, 4.0 * s, if palette.dark { 0xFF_2A2A2A } else { 0xFF_FFFFFF });
                canvas.focus_ring(rect, 4.0 * s, with_alpha(palette.blue, 0.6), s);
                field.draw(text, &mut canvas, rect, &side_style(palette, if good { ink.text } else { palette.destructive }, s), true, "");
            }
            None => text.draw_text_in_rect(&mut canvas, words, rect, FontFace::Regular, size, ink.text),
        }
    }
    text.draw_text_in_rect(&mut canvas, TIMES, geom.times, FontFace::Regular, size, ink.text);
    text.draw_text_in_rect(&mut canvas, &words.percent, geom.percent, FontFace::Regular, size, ink.faint);
    canvas.fill_rect(geom.line, ink.line);
}

/// The two arrows of a button with a list.
fn draw_arrows(canvas: &mut Canvas<'_>, (x, y): (f32, f32), ink: u32, s: f32) {
    let thick = 1.6 * s;
    let (half, tip) = ((ARROWS.0 * s - thick) * 0.5, (ARROWS.1 * s - thick) * 0.5);
    for up in [-1.0, 1.0] {
        let foot = y + up * (tip - half * 0.92);
        stroke(canvas, (x - half, foot), (x, y + up * tip), thick, ink);
        stroke(canvas, (x, y + up * tip), (x + half, foot), thick, ink);
    }
}

/// A square, and an arrow that turns it to the left.
fn draw_turn(canvas: &mut Canvas<'_>, at: RectF, ink: u32, s: f32) {
    let (left, top) = (at.center_x() - TURN.0 * 0.5 * s, at.center_y() - TURN.1 * 0.5 * s);
    let point = |x: f32, y: f32| (left + x * s, top + y * s);
    let (side, thin) = (9.4 * s, 0.9 * s);
    let (x, y) = point(0.0, TURN.1 - 9.4);
    let (half, radius) = (side * 0.5, 1.1 * s);
    let (cx, cy) = (x + half, y + half);
    canvas.fill_sdf(RectF::new(x - 1.0, y - 1.0, side + 2.0, side + 2.0), with_alpha(ink, 0.8), |px, py| {
        let (dx, dy) = ((px - cx).abs() - half + radius, (py - cy).abs() - half + radius);
        let edge = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
        (edge + thin * 0.5).abs() - thin * 0.5
    });
    // A quarter of a circle, from the arrow's foot to the square's side.
    let arc: Vec<(f32, f32)> = (0..=8).map(|n| {
        let turn = std::f32::consts::FRAC_PI_2 * n as f32 / 8.0;
        point(9.0 + 3.3 * turn.sin(), 5.4 - 3.8 * turn.cos())
    }).collect();
    for pair in arc.windows(2) {
        stroke(canvas, pair[0], pair[1], 1.1 * s, ink);
    }
    let (tip, foot) = (point(6.6, 1.6), point(9.4, 1.6));
    let spread = 1.8 * s;
    canvas.fill_sdf(RectF::new(tip.0 - 1.0, tip.1 - spread - 1.0, foot.0 - tip.0 + 2.0, spread * 2.0 + 2.0), ink, |px, py| {
        let slope = spread / (foot.0 - tip.0);
        let side = ((py - tip.1).abs() - (px - tip.0) * slope) / (1.0 + slope * slope).sqrt();
        side.max(px - foot.0)
    });
}

fn preset_menu(t: &SonariStrings, now: &Viewport) -> Builder {
    let mut b = Builder::default();
    let mut add = |presets: &[Preset]| {
        b.separator();
        for preset in presets {
            b.item_with(&preset_name(t, *preset), GlassMenuIcon::None, None, Action::Viewport(Change::Preset(*preset)), now.preset == *preset, true);
        }
    };
    add(&Preset::PHONES);
    add(&Preset::TABLETS);
    add(&[Preset::Custom]);
    b
}

fn ratio_menu(t: &SonariStrings, now: &Viewport) -> Builder {
    let mut b = Builder::default();
    for ratio in Viewport::RATIOS {
        b.item_with(&fill(t.responsive_pixels, &[&ratio]), GlassMenuIcon::None, None, Action::Viewport(Change::Ratio(ratio)), now.ratio == ratio, true);
    }
    b
}

/// What a menu of the mode does to the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Preset(Preset),
    Ratio(u8),
}

impl SonariApp {
    /// Puts the page in front in a viewport, as the last one was, or takes it out of it.
    pub(super) fn toggle_responsive(&mut self, window: &mut MakoAppWindow) {
        let Some(id) = self.page_in_front().filter(|_| self.surface() == Surface::Web) else {
            return;
        };
        let next = self.web.viewport(id).is_none().then(|| self.settings().viewport.sound());
        // Only who has the tools goes in; out, anyone.
        if next.is_some() && !self.settings().show_develop {
            return;
        }
        self.responsive = Responsive::default();
        self.web.set_viewport(id, next);
        self.viewport_moved();
        self.focus_page(window);
    }

    pub(super) fn is_responsive(&self) -> bool {
        self.page_in_front().is_some_and(|id| self.web.viewport(id).is_some())
    }

    /// The page in front is in another viewport: `change` made it so.
    fn change_viewport(&mut self, change: impl FnOnce(&mut Viewport)) {
        let Some((id, mut view)) = self.page_in_front().and_then(|id| Some((id, self.web.viewport(id)?))) else {
            return;
        };
        let before = view;
        change(&mut view);
        if view != before {
            self.web.set_viewport(id, Some(view));
            self.viewport_moved();
        }
    }

    /// What is over the page is where it was: it is drawn again, and what hangs on it follows.
    fn viewport_moved(&mut self) {
        self.forms.dirty = true;
        self.identity.dirty = true;
        self.damage.mark(Damage::Full);
    }

    /// The viewport as it was left is that of the next page put in one.
    fn keep_viewport(&mut self, window: &MakoAppWindow) {
        if let Some(view) = self.page_in_front().and_then(|id| self.web.viewport(id))
            && view != self.prefs.settings.viewport
        {
            self.prefs.settings.viewport = view;
            self.persist(window);
        }
    }

    pub(super) fn viewport_action(&mut self, window: &MakoAppWindow, change: Change) {
        self.change_viewport(|view| match change {
            Change::Preset(preset) => view.choose(preset),
            Change::Ratio(ratio) => view.ratio = ratio,
        });
        self.keep_viewport(window);
    }

    /// Lays out what is over the page, for it to be drawn and pressed.
    pub(super) fn lay_responsive(&mut self) -> Option<Viewport> {
        let seen = if self.surface() == Surface::Web && !self.engine_failed { self.web.front_viewport() } else { None };
        let t = self.strings();
        let typing = self.responsive.typing.as_ref().map(|(side, _)| *side);
        self.responsive.geom = seen.map(|seen| Geom::new(&mut self.scene.text, t, seen, typing, self.scale));
        if seen.is_none() {
            self.responsive.typing = None;
            self.responsive.over = None;
        }
        seen.map(|(_, view)| view)
    }

    fn responsive_at(&self, x: f32, y: f32) -> Option<Part> {
        let geom = self.responsive.geom.as_ref().filter(|_| self.surface() == Surface::Web)?;
        let hidden = self.is_covered(x, y) || self.front_sheet().is_some() || self.find_geom.as_ref().is_some_and(|find| find.contains(x, y));
        geom.part_at(x, y, self.scale).filter(|_| !hidden)
    }

    /// The mouse is at `(x, y)`, maybe with a handle held.
    pub(super) fn responsive_hover(&mut self, x: f32, y: f32, mods: WinModifiers) {
        if let Some(held) = self.responsive.held {
            let snap = if mods.alt {
                Snap::Only
            } else if mods.ctrl {
                Snap::Never
            } else {
                Snap::Near
            };
            let moved = (x - held.from.0, y - held.from.1);
            let size = Viewport::dragged(held.before.size(), held.handle, (moved.0 / self.scale, moved.1 / self.scale), held.zoom, snap);
            self.change_viewport(|view| {
                *view = held.before;
                view.set_size(size);
            });
            return;
        }
        let over = self.responsive_at(x, y);
        if over != self.responsive.over {
            let lit = self.responsive.pressed.is_some();
            self.responsive.over = over;
            if lit {
                self.damage.mark(Damage::Redraw);
            }
        }
    }

    /// A press on what is around the page. True when it was there.
    pub(super) fn responsive_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32, double: bool) -> bool {
        let part = self.responsive_at(x, y);
        if !matches!(part, Some(Part::Side(_))) {
            self.commit_side(window);
        }
        let Some((part, geom)) = part.zip(self.responsive.geom) else {
            return false;
        };
        self.responsive.over = Some(part);
        match part {
            Part::Preset | Part::Ratio => {
                let Some(view) = self.page_in_front().and_then(|id| self.web.viewport(id)) else {
                    return true;
                };
                let t = self.strings();
                let (rect, menu) = if part == Part::Preset { (geom.preset, preset_menu(t, &view)) } else { (geom.ratio, ratio_menu(t, &view)) };
                self.menu_below(rect, menu);
            }
            Part::Turn => {
                self.responsive.pressed = Some(part);
                window.capture_pointer();
            }
            Part::Side(side) => self.write_side(window, side, Some((x, double))),
            Part::Handle(handle) => {
                if let Some(before) = self.page_in_front().and_then(|id| self.web.viewport(id)) {
                    self.responsive.held = Some(Held { handle, from: (x, y), zoom: geom.zoom, before });
                    window.capture_pointer();
                }
            }
        }
        self.damage.mark(Damage::Redraw);
        true
    }

    /// The button is let go. True when it was held on what is around the page.
    pub(super) fn responsive_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        if self.responsive.held.take().is_some() {
            window.release_pointer();
            self.keep_viewport(window);
            self.responsive_hover(x, y, WinModifiers::default());
            return true;
        }
        let Some(part) = self.responsive.pressed.take() else {
            return false;
        };
        window.release_pointer();
        self.damage.mark(Damage::Redraw);
        if part == Part::Turn && self.responsive_at(x, y) == Some(part) {
            self.change_viewport(Viewport::rotate);
            self.keep_viewport(window);
        }
        true
    }

    /// The mouse was taken away with something held: the viewport stays as it is.
    pub(super) fn responsive_lost(&mut self, window: &MakoAppWindow) {
        if self.responsive.held.take().is_some() | self.responsive.pressed.take().is_some() {
            self.keep_viewport(window);
            self.damage.mark(Damage::Redraw);
        }
    }

    pub(super) fn responsive_left(&mut self) {
        if !self.responsive.holds() {
            self.responsive.over = None;
        }
    }

    pub(super) fn responsive_cursor(&self) -> Option<WinCursor> {
        /// `IDC_SIZENWSE` and `IDC_SIZENESW`.
        const CORNERS: [u16; 2] = [32642, 32643];
        let part = self.responsive.held.map(|held| Part::Handle(held.handle)).or(self.responsive.over)?;
        Some(match part {
            Part::Handle(Handle::Left | Handle::Right) => WinCursor::ResizeEw,
            Part::Handle(Handle::Bottom) => WinCursor::ResizeNs,
            Part::Handle(Handle::BottomRight) => WinCursor::System(CORNERS[0]),
            Part::Handle(Handle::BottomLeft) => WinCursor::System(CORNERS[1]),
            Part::Side(_) => WinCursor::Text,
            Part::Preset | Part::Turn | Part::Ratio => WinCursor::Arrow,
        })
    }

    /// What the tooltip of what is under the mouse says.
    pub(super) fn responsive_words(&self, part: Part) -> &'static str {
        let t = self.strings();
        match part {
            Part::Preset => t.responsive_viewport,
            Part::Turn => t.responsive_rotate,
            Part::Side(Side::Width) => t.responsive_width,
            Part::Side(Side::Height) => t.responsive_height,
            Part::Ratio => t.responsive_ratio,
            Part::Handle(_) => t.responsive_handle,
        }
    }

    pub(super) fn responsive_over(&self) -> Option<Part> {
        self.responsive.over.filter(|_| !self.responsive.holds() && self.responsive.typing.is_none())
    }

    /// The keyboard goes to a side of the viewport: where it was pressed, or all of it.
    fn write_side(&mut self, window: &mut MakoAppWindow, side: Side, at: Option<(f32, bool)>) {
        if self.responsive.typing.as_ref().is_none_or(|(typed, _)| *typed != side) {
            self.commit_side(window);
            let Some(view) = self.page_in_front().and_then(|id| self.web.viewport(id)) else {
                return;
            };
            let (width, height) = view.size();
            let mut field = TextField::new(&if side == Side::Width { width } else { height }.to_string(), FIGURES);
            field.select_all();
            self.responsive.typing = Some((side, field));
        }
        let palette = self.palette();
        if let (Some((x, double)), Some(geom), Some((_, field))) = (at, self.responsive.geom, self.responsive.typing.as_mut()) {
            let style = side_style(&palette, palette.primary, self.scale);
            let index = field.index_at(&mut self.scene.text, field_rect(geom.field(side), self.scale), x, &style);
            if double {
                field.select_word(index);
            } else {
                field.move_to(index, false);
            }
        }
        self.find_focused = false;
        self.blur_address();
        window.take_keyboard_focus();
        self.damage.mark(Damage::Full);
    }

    /// What was typed is the viewport's size, when it can be one; else it is as it was.
    pub(super) fn commit_side(&mut self, window: &MakoAppWindow) {
        let Some((side, field)) = self.responsive.typing.take() else {
            return;
        };
        if let Some(typed) = responsive::side(field.text()) {
            self.change_viewport(|view| {
                let (width, height) = view.size();
                view.set_size(if side == Side::Width { (typed, height) } else { (width, typed) });
            });
            self.keep_viewport(window);
        }
        self.damage.mark(Damage::Full);
    }

    fn responsive_types(&self) -> bool {
        self.responsive.typing.is_some() && !self.field_focused && self.surface() == Surface::Web
    }

    /// A key while a side is being written. False for the ones that work anywhere.
    pub(super) fn responsive_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        if !self.responsive_types() {
            return false;
        }
        match key {
            vk::ESCAPE => {
                self.responsive.typing = None;
                self.focus_page(window);
            }
            vk::ENTER => {
                // One that cannot be stays there, marked, to be put right.
                let good = self.responsive.typing.as_ref().is_some_and(|(_, field)| responsive::side(field.text()).is_some());
                if good {
                    let side = self.responsive.typing.as_ref().map(|(side, _)| *side);
                    self.commit_side(window);
                    if let Some(side) = side {
                        self.write_side(window, side, None);
                    }
                }
            }
            vk::TAB if !mods.ctrl && !mods.alt => {
                let other = match self.responsive.typing.as_ref().map(|(side, _)| *side) {
                    Some(Side::Width) => Side::Height,
                    _ => Side::Width,
                };
                self.write_side(window, other, None);
            }
            _ => {
                if super::command_for(key, mods).is_some() {
                    return false;
                }
                if let Some((_, field)) = self.responsive.typing.as_mut() {
                    let before = field.text().to_string();
                    let event = field.key(to_ui_key(key), to_ui_modifiers(mods), &mut SystemClipboard);
                    // What was pasted is figures too.
                    if event == FieldEvent::Edited && !field.text().bytes().all(|b| b.is_ascii_digit()) {
                        field.set_text(&before);
                    }
                }
            }
        }
        self.damage.mark(Damage::Full);
        true
    }

    pub(super) fn responsive_char(&mut self, ch: char) -> bool {
        if !self.responsive_types() {
            return false;
        }
        if ch.is_ascii_digit()
            && let Some((_, field)) = self.responsive.typing.as_mut()
            && field.char(ch) == FieldEvent::Edited
        {
            self.damage.mark(Damage::Redraw);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use shell_core::i18n::{Language, sonari_strings_in};

    use super::*;

    fn texts() -> TextEngine {
        use shell_ports::FontSourcePort;
        TextEngine::from_system_fonts(&crate::finder_fonts::Win32FontSource.load_ui_fonts())
    }

    const ROOM: Bounds = Bounds { x: 200, y: 52, width: 1100, height: 700 };

    fn geom(view: &Viewport, room: Bounds, s: f32) -> Geom {
        let t = sonari_strings_in(Language::EnUs);
        Geom::new(&mut texts(), t, (room, *view), None, s)
    }

    #[test]
    fn the_page_is_in_the_middle_and_all_of_it_shows() {
        let view = Viewport::default();
        let (page, zoom) = fit(ROOM, &view, 1.0);
        assert!((zoom - 579.0 / 852.0).abs() < 1e-3);
        assert_eq!((page.y, page.height), (ROOM.y + 96, 579));
        assert_eq!(page.x - ROOM.x, (ROOM.width - page.width) / 2);
        // As large as it is where there is room, at the window's own scale.
        let small = Viewport { preset: Preset::Custom, custom: (300, 200), ..view };
        assert_eq!(fit(ROOM, &small, 1.5), (Bounds { x: 525, y: 196, width: 450, height: 300 }, 1.0));
        // There is always something of it.
        let (page, _) = fit(Bounds { x: 0, y: 0, width: 40, height: 40 }, &view, 1.0);
        assert!(page.width > 0 && page.height > 0);
    }

    #[test]
    fn what_is_pressed_is_where_it_is_drawn() {
        for s in [1.0, 1.5, 2.0] {
            let room = Bounds { width: (1100.0 * s) as i32, height: (700.0 * s) as i32, ..ROOM };
            let g = geom(&Viewport::default(), room, s);
            let at = |r: RectF| g.part_at(r.center_x(), r.center_y(), s);
            let row = [(g.preset, Part::Preset), (g.turn, Part::Turn), (g.width, Part::Side(Side::Width)), (g.height, Part::Side(Side::Height)), (g.ratio, Part::Ratio)];
            for (rect, part) in row {
                assert_eq!(at(rect), Some(part));
            }
            assert!([g.preset, g.turn, g.width, g.times, g.height, g.percent, g.line, g.ratio].windows(2).all(|two| two[0].right() < two[1].x));
            for handle in Handle::ALL {
                assert_eq!(at(g.handle(handle, s)), Some(Part::Handle(handle)));
            }
            // An edge is taken by any part of it, and the page and what is only read by none.
            assert_eq!(g.part_at(g.page.x - 3.0, g.page.y + 5.0, s), Some(Part::Handle(Handle::Left)));
            assert_eq!([at(g.page), at(g.percent), g.part_at(g.room.x + 1.0, g.room.bottom() - 1.0, s)], [None; 3]);
        }
    }

    #[test]
    fn a_preset_is_called_by_whose_size_it_is() {
        let names = |lang| Preset::PHONES.into_iter().chain(Preset::TABLETS).chain([Preset::Custom]).map(|preset| preset_name(sonari_strings_in(lang), preset)).collect::<Vec<_>>();
        let english = names(Language::EnUs);
        assert_eq!((english[0].as_str(), english[6].as_str(), english[8].as_str()), ("iPhone SE size", "iPad 11-inch size", "Custom size"));
        assert_eq!(names(Language::PtBr)[7], "Tamanho do iPad de 13 polegadas");
    }

    #[test]
    fn its_lists_tick_what_is_on() {
        let t = sonari_strings_in(Language::EnUs);
        let ticked = |b: Builder| -> Vec<String> {
            b.entries.iter().filter_map(|entry| match entry {
                shell_ui::GlassMenuEntry::Item { label, checked: true, .. } => Some(label.clone()),
                _ => None,
            }).collect()
        };
        let view = Viewport { preset: Preset::IPadMini, ratio: 2, ..Viewport::default() };
        let ends = preset_menu(t, &view);
        let line = |entry: Option<&shell_ui::GlassMenuEntry>| matches!(entry, Some(shell_ui::GlassMenuEntry::Separator));
        assert!(!line(ends.entries.first()) && !line(ends.entries.last()));
        assert_eq!((ticked(preset_menu(t, &view)), ticked(ratio_menu(t, &view))), (vec!["iPad mini size".to_string()], vec!["2x".to_string()]));
    }

    /// Pictures of it, for the eye. Run by hand with `MAKO_SETTINGS_SNAPSHOT_DIR` set.
    #[test]
    #[ignore = "writes pictures"]
    fn sonari_responsive_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        for (dark, s) in [(false, 1.0f32), (true, 1.0), (false, 1.5), (true, 2.0)] {
            for (lang, name) in [(Language::EnUs, "en"), (Language::PtBr, "pt")] {
                let (w, h) = ((900.0 * s) as usize, (560.0 * s) as usize);
                let mut px = vec![0xFF_000000u32; w * h];
                let (mut text, t, view) = (texts(), sonari_strings_in(lang), Viewport::default());
                let typing = (name == "pt").then(|| (Side::Width, TextField::new("39", FIGURES)));
                let room = Bounds { x: 0, y: 0, width: w as i32, height: h as i32 };
                let geom = Geom::new(&mut text, t, (room, view), typing.as_ref().map(|(side, _)| *side), s);
                let now = Responsive { geom: Some(geom), typing, ..Responsive::default() };
                now.draw(&mut Canvas::new(&mut px, w, h), &mut text, t, &view, &Palette::new(dark), s);
                let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                let file = format!("responsive-{name}-{}-{}.png", if dark { "dark" } else { "light" }, (s * 100.0) as i32);
                std::fs::write(dir.join(file), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
            }
        }
    }
}

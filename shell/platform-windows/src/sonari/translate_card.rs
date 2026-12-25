//! The card of a page's translation, hung from its button in the Smart Search field. It is made of
//! what the other popovers are: a line that says how things stand, as in Sonari's questions, the two
//! languages on one plate, each a pop-up as those of the website's panel, with what turns one into
//! the other between them, and the button of what there is to do.
//!
//! Nothing here asks anything of the window: what there is to say comes in a [`Say`].

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use shell_core::{GlassProfile, SonariStrings};
use shell_core::i18n::fill;
use shell_core::sonari::translate as tongues;
use shell_ui::WebIcon;

use super::glass::SHADOW_PAD;
use super::menu_marks::PanelMarks;
use super::translate_ui::{Stage, Trouble};

const WIDTH: f32 = 328.0;
const PAD: f32 = 16.0;
/// From the toolbar's foot to the card.
const DROP: f32 = 5.5;
/// From the window's sides.
const MARGIN: f32 = 8.0;
/// A line, as large as it is written and as tall as it is.
const TITLE: (f32, f32) = (13.0, 17.0);
const NOTE: (f32, f32) = (11.0, 14.0);
const FONT: f32 = 13.0;
const MORE: f32 = 24.0;
/// The plate of the languages, and the button between the two.
const PLATE_H: f32 = 42.0;
const PLATE_RADIUS: f32 = 13.0;
const TURN: f32 = 28.0;
/// From the plate's edge to what is lit of a language under the pointer.
const INSET: f32 = 4.0;
/// Of a language, from its side to its name, and from that to its arrows.
const INSIDE: f32 = 8.0;
const ARROWS: f32 = 14.0;
/// A name that is too long for its place is written smaller, down to this.
const LEAST: f32 = 11.0;
const BUTTON_H: f32 = 30.0;
const BUTTON_W: f32 = 100.0;
const BAR: f32 = 4.0;
/// How long the arc that turns is, and how many turns it makes in a second.
const ARC: f32 = 0.28;
const TURNS: f32 = 1.1;
/// It turns for this long at most, in seconds: a page may never say that it is done.
const LONGEST: f32 = 30.0;

/// The arrows turning, with a small swing at the end, and what is said going over with them.
const GLIDE: SpringSpec = SpringSpec { stiffness: 260.0, zeta: 0.74, pos_eps: 0.002, vel_eps: 0.01 };
/// How much came of a download: with no swing, or it would seem to go back.
const FILL: SpringSpec = SpringSpec { stiffness: 120.0, zeta: 1.0, pos_eps: 0.002, vel_eps: 0.01 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// What language the page is in.
    From,
    /// From the page as it was written to the other, and back.
    Turn,
    /// What language it is read in.
    Into,
    /// The button at the foot: does what there is to do next.
    Action,
    /// Brings no more of the language.
    Cancel,
    /// What is seldom wanted.
    More,
}

/// What the card says of the page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Say {
    pub site: String,
    pub from: Option<&'static str>,
    /// The person said what it is in, and not the page.
    pub picked: bool,
    pub into: &'static str,
    pub stage: Stage,
    /// Whether there is what turns one into the other.
    pub can: bool,
    /// How much of it is still to be downloaded, in megabytes; none when all of it is here.
    pub missing: Option<u32>,
    /// How much of that came, from 0 to 1.
    pub here: f32,
    pub trouble: Option<Trouble>,
}

impl Say {
    /// Whether the page is seen in the other language, or about to be.
    fn turned(&self) -> bool {
        matches!(self.stage, Stage::Working | Stage::Shown)
    }

    /// How things stand.
    fn title(&self, t: &'static SonariStrings, titled: bool) -> String {
        let named = |code: &str| if titled { tongues::name_alone(t.tongues, code) } else { tongues::name_of(t.tongues, code).to_string() };
        let Some(from) = self.from else {
            return t.tr_unknown.to_string();
        };
        match (self.stage, self.trouble) {
            (Stage::Fetching, _) => fill(t.tr_fetching, &[&tongues::name_of(t.tongues, from)]),
            (Stage::Working, _) => t.tip_translating.to_string(),
            (Stage::Shown, _) => fill(t.tip_translated, &[&tongues::name_of(t.tongues, from)]),
            (Stage::Written, Some(Trouble::Page)) => t.tr_failed.to_string(),
            (Stage::Written, Some(Trouble::Fetching)) => t.tr_fetch_failed.to_string(),
            (Stage::Written, None) if !self.can => fill(t.tr_already, &[&tongues::name_of(t.tongues, from)]),
            (Stage::Written, None) => fill(t.tr_into, &[&named(self.into)]),
        }
    }

    /// What it takes.
    fn note(&self, t: &SonariStrings) -> String {
        self.missing.filter(|_| self.can).map_or(t.tr_private.to_string(), |megabytes| fill(t.tr_once, &[&megabytes]))
    }

    /// The button at the foot; none while something is brought.
    fn action(&self, t: &'static SonariStrings) -> Option<(&'static str, ButtonVariant)> {
        match self.stage {
            Stage::Fetching => None,
            Stage::Working | Stage::Shown => Some((t.tr_original, ButtonVariant::Secondary)),
            Stage::Written if self.can && self.missing.is_some() => Some((t.tr_get, ButtonVariant::Primary)),
            Stage::Written => Some((t.tr_do, ButtonVariant::Primary)),
        }
    }

    /// Whether `part` does something now.
    pub(super) fn answers(&self, part: Part) -> bool {
        match part {
            Part::From | Part::Into | Part::More => true,
            Part::Turn | Part::Action => self.turned() || (self.stage == Stage::Written && self.can),
            Part::Cancel => self.stage == Stage::Fetching,
        }
    }
}

/// The card while it is open.
pub(super) struct Card {
    pub tab: u64,
    /// What it hangs from; none until the button in the field was drawn.
    pub from: Option<RectF>,
    /// How many times it was to be drawn and had nothing to hang from.
    waited: u8,
    /// It is to be drawn once more: asked for once, whether or not it then is.
    due: bool,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    /// Where the keyboard is.
    pub focus: Option<Part>,
    /// Which of the languages is read: the page's own at 0.
    side: DampedSpring,
    /// The arrows between them, in half turns.
    turn: DampedSpring,
    fill: DampedSpring,
    /// Something is under way that nobody knows the end of, and how far its arc went round.
    busy: bool,
    arc: f32,
    turned_for: f32,
}

impl Card {
    pub(super) fn new(tab: u64, say: &Say) -> Self {
        let side = if say.turned() { 1.0 } else { 0.0 };
        Self {
            tab,
            from: None,
            waited: 0,
            due: false,
            hover: None,
            pressed: None,
            focus: None,
            side: DampedSpring::new(side, GLIDE),
            turn: DampedSpring::new(0.0, GLIDE),
            fill: DampedSpring::new(say.here, FILL),
            busy: say.stage == Stage::Working,
            arc: 0.0,
            turned_for: 0.0,
        }
    }

    /// Follows the page.
    pub(super) fn follow(&mut self, say: &Say) {
        let side = if say.turned() { 1.0 } else { 0.0 };
        if self.side.target != side {
            self.side.set_target(side);
            // On and on the same way: half a turn leaves the arrows as they were.
            self.turn.set_target(self.turn.target + 1.0);
        }
        if say.stage == Stage::Fetching {
            self.fill.set_target(say.here);
        } else {
            self.fill.snap(0.0);
        }
        if say.stage != Stage::Working {
            self.turned_for = 0.0;
        }
        self.busy = say.stage == Stage::Working && self.turned_for < LONGEST;
        for part in [&mut self.hover, &mut self.pressed, &mut self.focus] {
            *part = part.filter(|part| say.answers(*part));
        }
    }

    /// Hangs it from `button`, where that was drawn: the field is drawn after the card. Else it
    /// waits for it, `waits` times, and then hangs from `end`. False when it is still waiting.
    pub(super) fn hang(&mut self, button: Option<RectF>, waits: u8, end: RectF) -> bool {
        self.from = button.or(self.from);
        if self.from.is_none() && self.waited >= waits {
            self.from = Some(end);
        }
        if self.from.is_none() {
            self.waited += 1;
            self.due = true;
        }
        self.from.is_some()
    }

    /// The button is at `button` now: the card goes with it.
    pub(super) fn go_with(&mut self, button: Option<RectF>) {
        if button.is_some() && self.from != button {
            self.from = button;
            self.due = true;
        }
    }

    pub(super) fn moving(&self) -> bool {
        self.busy || self.due || self.side.is_moving() || self.turn.is_moving() || self.fill.is_moving()
    }

    /// Goes on by `dt` seconds. Whether it is to be drawn again.
    pub(super) fn step(&mut self, dt: f32, motion: MotionPreference) -> bool {
        let mut moved = std::mem::take(&mut self.due);
        for spring in [&mut self.side, &mut self.turn, &mut self.fill] {
            moved |= spring.is_moving() && spring.step_with_motion(dt, motion);
        }
        // With less motion the arc stays where it is, and asks for no more frames.
        self.busy &= !motion.is_reduced() && self.turned_for < LONGEST;
        if self.busy {
            self.turned_for += dt;
            self.arc = (self.arc + dt * TURNS).fract();
            moved = true;
        }
        moved
    }
}

/// Where its parts are: the layer in the window, the rest in the layer.
#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    pub layer: RectF,
    pub panel: RectF,
    title: Vec<(String, RectF)>,
    note: Vec<(String, RectF)>,
    more: RectF,
    plate: RectF,
    from: RectF,
    turn: RectF,
    into: RectF,
    action: RectF,
    /// How much came of a download, and what gives it up.
    bar: RectF,
    cancel: RectF,
}

impl Geom {
    /// The card, in the window.
    pub(super) fn in_window(&self) -> RectF {
        RectF::new(self.layer.x + self.panel.x, self.layer.y + self.panel.y, self.panel.width, self.panel.height)
    }

    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        self.panel.contains(x - self.layer.x, y - self.layer.y)
    }

    fn place(&self, part: Part) -> RectF {
        match part {
            Part::From => self.from,
            Part::Turn => self.turn,
            Part::Into => self.into,
            Part::Action => self.action,
            Part::Cancel => self.cancel,
            Part::More => self.more,
        }
    }

    /// `part` in the window, for what opens from it.
    pub(super) fn part_in_window(&self, part: Part) -> RectF {
        let at = self.place(part);
        RectF::new(self.layer.x + at.x, self.layer.y + at.y, at.width, at.height)
    }

    /// What of it is at `(x, y)` of the window and answers there.
    pub(super) fn part_at(&self, say: &Say, x: f32, y: f32) -> Option<Part> {
        let (x, y) = (x - self.layer.x, y - self.layer.y);
        parts(say).into_iter().find(|part| self.place(*part).contains(x, y))
    }
}

/// What answers now, in the order the keyboard goes through it.
pub(super) fn parts(say: &Say) -> Vec<Part> {
    let all = [Part::From, Part::Turn, Part::Into, Part::Action, Part::Cancel, Part::More];
    all.into_iter().filter(|part| say.answers(*part)).collect()
}

/// The part `step` places from `from`, round and round; the first (or last) from none.
pub(super) fn beside(say: &Say, from: Option<Part>, step: i32) -> Option<Part> {
    let parts = parts(say);
    let count = parts.len() as i32;
    let now = from.and_then(|from| parts.iter().position(|part| *part == from));
    let next = now.map_or(if step > 0 { 0 } else { count - 1 }, |now| (now as i32 + step).rem_euclid(count.max(1)));
    parts.get(next as usize).copied()
}

/// All that it may come to say of the page while it is open, for it to stay as tall.
fn others(say: &Say) -> impl Iterator<Item = Say> {
    let stages = [Stage::Written, Stage::Fetching, Stage::Working, Stage::Shown];
    let missing = [None, say.missing];
    stages.into_iter().flat_map(move |stage| missing.map(|missing| Say { stage, missing, trouble: None, ..say.clone() }))
}

/// Lays it out under `button`, in a window `width` wide whose toolbar ends at `below`. `titled` is
/// whether the language of the words writes the names of languages in capitals in a title.
#[allow(clippy::too_many_arguments)]
pub(super) fn geometry(text: &mut TextEngine, t: &'static SonariStrings, titled: bool, say: &Say, button: RectF, below: f32, width: f32, s: f32) -> Geom {
    let r = |v: f32| (v * s).round();
    let shadow = r(SHADOW_PAD);
    let (w, pad) = (r(WIDTH), r(PAD));
    let inner = w - pad * 2.0;
    let at = |x: f32, y: f32, w: f32, h: f32| RectF::new(shadow + x, shadow + y, w, h);
    let more = r(MORE);
    // As wide whatever it says: the longest of the buttons it may have.
    let words = [t.tr_original, t.tr_do, if say.missing.is_some() { t.tr_get } else { t.tr_do }];
    let wide = words.map(|words| text.measure_width(words, FontFace::Semibold, FONT * s)).into_iter().fold(0.0, f32::max);
    let button_w = (wide + 32.0 * s).ceil().max(r(BUTTON_W)).min(inner);
    let mut wrap = |words: &str, room: f32, face: FontFace, size: f32| super::dialog::wrap(words, room, 2, &mut |line| text.measure_width(line, face, size * s));
    let mut title = |say: &Say| wrap(&say.title(t, titled), inner - more, FontFace::Semibold, TITLE.0);
    let lines = title(say);
    let tall = others(say).map(|other| title(&other).len()).fold(lines.len(), usize::max);
    let mut geom = Geom::default();
    let mut y = r(14.0);
    let line = r(TITLE.1);
    geom.title = lines.into_iter().enumerate().map(|(n, words)| (words, at(pad, y + line * n as f32, inner - more, line))).collect();
    geom.more = at(w - r(11.0) - more, y + ((line - more) * 0.5).round(), more, more);
    y += line * tall as f32 + r(2.0);
    let mut note = |say: &Say| wrap(&say.note(t), inner, FontFace::Regular, NOTE.0);
    let lines = note(say);
    let tall = others(say).map(|other| note(&other).len()).fold(lines.len(), usize::max);
    let line = r(NOTE.1);
    geom.note = lines.into_iter().enumerate().map(|(n, words)| (words, at(pad, y + line * n as f32, inner, line))).collect();
    y += line * tall as f32 + r(12.0);

    let (plate, turn, inset) = (r(PLATE_H), r(TURN), r(INSET));
    geom.plate = at(pad, y, inner, plate);
    geom.turn = at(pad + ((inner - turn) * 0.5).round(), y + ((plate - turn) * 0.5).round(), turn, turn);
    let wide = geom.turn.x - geom.plate.x - inset - r(2.0);
    geom.from = RectF::new(geom.plate.x + inset, geom.plate.y + inset, wide, plate - inset * 2.0);
    geom.into = RectF::new(geom.plate.right() - inset - wide, geom.from.y, wide, geom.from.height);
    y += plate + r(14.0);

    let foot = r(BUTTON_H);
    geom.action = at(w - pad - button_w, y, button_w, foot);
    let ring = r(26.0);
    geom.cancel = at(w - pad - ring, y + ((foot - ring) * 0.5).round(), ring, ring);
    geom.bar = at(pad, y + ((foot - r(BAR)) * 0.5).round(), inner - ring - r(12.0), r(BAR).max(2.0));
    let h = y + foot + pad;
    let x = (button.center_x() - w * 0.5).min(width - w - r(MARGIN)).max(r(MARGIN)).round();
    geom.panel = at(0.0, 0.0, w, h);
    geom.layer = RectF::new(x - shadow, (below + r(DROP)).round() - shadow, w + shadow * 2.0, h + shadow * 2.0);
    geom
}

/// What it is drawn with.
pub(super) struct Pens<'a> {
    pub text: &'a mut TextEngine,
    pub symbols: &'a mut PanelMarks,
    pub palette: &'a ThemeTokens,
    pub glass: GlassProfile,
}

/// Two arrows, one over the other and each the other way, `turned` half turns round `(cx, cy)`.
fn arrows(canvas: &mut Canvas<'_>, (cx, cy): (f32, f32), turned: f32, ink: u32, s: f32) {
    let (sin, cos) = (turned * std::f32::consts::PI).sin_cos();
    let at = |x: f32, y: f32| (cx + (x * cos - y * sin) * s, cy + (x * sin + y * cos) * s);
    let thick = 1.4 * s;
    for way in [1.0, -1.0] {
        let (tip, y) = (5.5 * way, -2.9 * way);
        super::marks::stroke(canvas, at(-5.5 * way, y), at(tip, y), thick, ink);
        for side in [-1.0, 1.0] {
            super::marks::stroke(canvas, at(tip, y), at(tip - 2.6 * way, y + 2.6 * side), thick, ink);
        }
    }
}

/// The size `words` fit `room` at, the largest first.
fn fitting(text: &mut TextEngine, words: &str, room: f32, s: f32) -> f32 {
    let mut size = FONT;
    while size > LEAST && text.measure_width(words, FontFace::Regular, size * s) > room {
        size -= 0.5;
    }
    size * s
}

pub(super) fn draw(canvas: &mut Canvas<'_>, pens: &mut Pens<'_>, t: &'static SonariStrings, say: &Say, card: &Card, geom: &Geom, s: f32) {
    let Pens { text, symbols, palette, glass } = pens;
    let r = |v: f32| (v * s).round();
    let (dark, ink, quiet) = (palette.dark, palette.primary, palette.secondary);
    let ring = with_alpha(palette.blue, 0.75);
    let over = |part: Part| card.hover == Some(part) && card.pressed.is_none_or(|held| held == part);
    let held = |part: Part| card.pressed == Some(part) && card.hover == Some(part);
    let lift = |part: Part| if held(part) { 0.14 } else if over(part) { 0.08 } else { 0.0 };

    // ----- How things stand -----
    for (line, at) in &geom.title {
        text.draw_text_in_rect(canvas, line, *at, FontFace::Semibold, TITLE.0 * s, ink);
    }
    for (line, at) in &geom.note {
        text.draw_text_in_rect(canvas, line, *at, FontFace::Regular, NOTE.0 * s, quiet);
    }
    let more = geom.more;
    canvas.fill_circle(more.center_x(), more.center_y(), more.width * 0.5, with_alpha(ink, lift(Part::More)));
    for n in [-1.0, 0.0, 1.0] {
        canvas.fill_circle(more.center_x() + n * 4.2 * s, more.center_y(), 1.2 * s, quiet);
    }

    // ----- The languages -----
    canvas.fill_rounded_rect(geom.plate, r(PLATE_RADIUS), with_alpha(ink, if dark { 0.07 } else { 0.045 }));
    let from = say.from.map(|from| tongues::name_alone(t.tongues, from));
    let into = tongues::name_alone(t.tongues, say.into);
    let turned = card.side.value.clamp(0.0, 1.0);
    let corner = r(PLATE_RADIUS - INSET);
    for (part, name) in [(Part::From, from.as_deref()), (Part::Into, Some(into.as_str()))] {
        let at = geom.place(part);
        canvas.fill_rounded_rect(at, corner, with_alpha(ink, lift(part)));
        // The page is not seen in the one it was written in any more.
        let tone = match (part, name) {
            (_, None) => quiet,
            (Part::From, _) => with_alpha(ink, 1.0 - 0.45 * turned),
            _ => ink,
        };
        let name = name.unwrap_or(t.tr_choose);
        let room = at.width - r(INSIDE) * 2.0 - r(ARROWS);
        let whole = fitting(text, name, room, s);
        // Chinese says which of its two it is under its name, where there is no room beside it.
        let (name, kind) = match name.split_once(" (") {
            Some((alone, kind)) if text.measure_width(name, FontFace::Regular, whole) > room => (alone, Some(kind.trim_end_matches(')'))),
            _ => (name, None),
        };
        let size = fitting(text, name, room, s);
        let long = text.measure_width(name, FontFace::Regular, size).max(kind.map_or(0.0, |kind| text.measure_width(kind, FontFace::Regular, 10.0 * s))).ceil();
        let x = at.x + ((at.width - long - r(ARROWS)) * 0.5).round();
        let up = if kind.is_some() { r(6.0) } else { 0.0 };
        text.draw_text_in_rect(canvas, name, RectF::new(x, at.y - up, long + 1.0, at.height), FontFace::Regular, size, tone);
        if let Some(kind) = kind {
            text.draw_text_in_rect(canvas, kind, RectF::new(x, at.y + r(7.0), long + 1.0, at.height), FontFace::Regular, 10.0 * s, with_alpha(tone, 0.7));
        }
        symbols.draw(canvas, WebIcon::Choose, (x + long + r(ARROWS) - 3.0 * s, at.center_y() - s), quiet, s);
        if card.focus == Some(part) {
            canvas.focus_ring(at, corner, ring, s);
        }
    }
    let turn = geom.turn;
    let middle = (turn.center_x(), turn.center_y());
    canvas.fill_circle(middle.0, middle.1, turn.width * 0.5, with_alpha(ink, lift(Part::Turn)));
    arrows(canvas, middle, card.turn.value, with_alpha(ink, if say.answers(Part::Turn) { 0.72 } else { 0.25 }), s);

    // ----- What there is to do -----
    if let Some((words, variant)) = say.action(t) {
        let look = ButtonLook { hovered: over(Part::Action), pressed: held(Part::Action), focused: card.focus == Some(Part::Action), disabled: !say.answers(Part::Action) };
        draw_button(canvas, text, geom.action, words, variant, look, *glass, palette, s);
    }
    if say.stage == Stage::Working {
        let (radius, thick) = (6.5 * s, 1.8 * s);
        let (x, y) = (geom.bar.x + radius + thick, geom.action.center_y());
        super::marks::ring(canvas, x, y, radius, thick, 0.0, 1.0, with_alpha(ink, 0.13));
        super::marks::ring(canvas, x, y, radius, thick, card.arc, card.arc + ARC, quiet);
    }
    if say.stage == Stage::Fetching {
        let (bar, half) = (geom.bar, geom.bar.height * 0.5);
        canvas.fill_rounded_rect(bar, half, with_alpha(ink, 0.13));
        let far = (bar.width * card.fill.value.clamp(0.0, 1.0)).max(bar.height);
        canvas.fill_rounded_rect(RectF::new(bar.x, bar.y, far, bar.height), half, palette.blue);
        let (x, y) = (geom.cancel.center_x(), geom.cancel.center_y());
        canvas.fill_circle(x, y, geom.cancel.width * 0.5, with_alpha(ink, lift(Part::Cancel).max(0.06)));
        for way in [-1.0, 1.0] {
            super::marks::stroke(canvas, (x - 3.2 * s, y - 3.2 * way * s), (x + 3.2 * s, y + 3.2 * way * s), 1.4 * s, with_alpha(ink, 0.65));
        }
    }
    for (part, at) in [(Part::More, more), (Part::Turn, turn), (Part::Cancel, geom.cancel)] {
        if card.focus == Some(part) {
            canvas.focus_ring(at, at.width * 0.5, ring, s);
        }
    }
}

#[cfg(test)]
#[path = "translate_card_tests.rs"]
mod tests;
#[cfg(test)]
pub(super) use tests::every as every_say;

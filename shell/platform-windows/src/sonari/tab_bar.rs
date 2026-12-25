//! The tab bar of the Separate layout, as Safari 26's: one rounded bar with the tabs sharing it,
//! the one in front a capsule of light glass, pinned tabs a circle each before it.
//!
//! Its sizes, colours and motion were read from Safari 26.6 pixel by pixel and frame by frame. A
//! tab's rectangle here is its whole share of the bar; the capsules drawn in it are a little
//! smaller. Widths change at once and only places glide.
//!
//! The Compact layout has the same bar in the toolbar: `tab_compact` says where it differs.

use std::borrow::Cow;
use std::collections::HashMap;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::{mix_rgb, straight_to_premul, with_alpha};
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};
use mako_ui::sdf::rounded_rect_sdf;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::sonari::settings::TabLayout;
use shell_core::sonari::{OwnPage, Tab, display_address, is_own_page, own_page};
use shell_core::{IconBitmap, SonariStrings};

use super::glide::Scrolls;
use super::layout::{Hit, Layout};
use super::scene::{Scene, View, band_colours};
use super::tab_card::Cards;
use super::tab_compact;
use super::{SonariApp, marks};
use crate::app_window::MakoAppWindow;

/// Sizes in DIPs. The row under the toolbar, and the bar in it.
pub(super) const STRIP_H: f32 = 38.0;
const TRACK_H: f32 = 32.0;
/// From the bar to the window's sides.
const EDGE: f32 = 8.0;
/// Between the last pinned tab and the bar.
const AFTER_PINS: f32 = 4.0;
/// The tab in front is never narrower than this, nor the others than that: past it the bar scrolls.
const FRONT_LEAST: f32 = 196.0;
const LEAST: f32 = 32.0;
/// A narrower tab shows its icon alone.
const TITLE_LEAST: f32 = 90.0;
/// From a tab's share to the capsule in it.
const INSET: f32 = 2.0;
const LINE_H: f32 = 16.0;
const ICON: f32 = 16.0;
const ICON_GAP: f32 = 5.0;
/// The plate under an icon in a dark bar.
pub(super) const PLATE: f32 = 18.0;
/// An icon darker than this gets a white plate on a dark bar. In Safari 0.220 has one and 0.237 has not.
const LOST: f32 = 0.228;
/// Kept for the × at a tab's start, and free at its end.
const START_ROOM: f32 = 28.0;
const END_ROOM: f32 = 8.0;
/// From a tab's end to the middle of its speaker.
const SPEAKER_IN: f32 = 15.5;
/// How far from the bar's middle the pointer takes a held tab out of it.
const PULL: f32 = 100.0;
/// How far a notch of the wheel moves a bar with more tabs than fit.
const WHEEL: f32 = 96.0;

/// A tab on its way to its place: Safari's, critically damped at 27 rad/s.
const GLIDE: SpringSpec = SpringSpec {
    stiffness: 729.0,
    zeta: 1.0,
    pos_eps: 0.3,
    vel_eps: 4.0,
};
/// How long the × takes to come and to go, in seconds.
const CROSS_FADE: f32 = 0.25;

/// The widths of the tab in front and of each other one.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Widths {
    pub front: f32,
    pub other: f32,
}

/// What the tabs' places depend on.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Ask {
    pub tabs: usize,
    pub pinned: usize,
    pub front: usize,
    /// How far the bar is scrolled, when they do not all fit.
    pub scroll: f32,
    /// The widths kept while tabs are closed one after another.
    pub keep: Option<Widths>,
    /// The tab pulled off the bar: the others close the gap.
    pub out: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Row {
    /// The bar the tabs that are not pinned share.
    pub track: RectF,
    pub tabs: Vec<RectF>,
    pub widths: Widths,
    /// How far the bar scrolls: 0 when all fit.
    pub most: f32,
}

/// `count` tabs sharing `room`, one of them in front or not.
fn share(room: f32, count: usize, front: bool, s: f32) -> Widths {
    let each = room / count.max(1) as f32;
    let least = LEAST * s;
    if count == 1 || !front || each >= FRONT_LEAST * s {
        let each = each.max(least);
        return Widths { front: each, other: each };
    }
    let front = (FRONT_LEAST * s).min(room);
    Widths {
        front,
        other: ((room - front) / (count - 1) as f32).max(least),
    }
}

/// Where the tabs go in the row `strip`.
pub(super) fn place(ask: &Ask, strip: RectF, s: f32) -> Row {
    let line = s.round().max(1.0);
    let (y, h) = (strip.y, (TRACK_H * s).round());
    let left = strip.x + (EDGE * s).round();
    let end = (strip.right() - (EDGE * s).round()).max(left);
    let pinned = ask.pinned.min(ask.tabs);
    let there = |n: usize| ask.out != Some(n);
    let mut tabs = Vec::with_capacity(ask.tabs);
    let mut x = left;
    for n in 0..pinned {
        let wide = if there(n) { h } else { 0.0 };
        tabs.push(RectF::new(x, y, wide, h));
        if there(n) {
            x += h + line;
        }
    }
    let start = if x > left { x - line + (AFTER_PINS * s).round() } else { left };
    let count = (pinned..ask.tabs).filter(|&n| there(n)).count();
    if count == 0 {
        tabs.extend((pinned..ask.tabs).map(|_| RectF::new(start, y, 0.0, h)));
        return Row { track: RectF::new(start, y, 0.0, h), tabs, ..Default::default() };
    }
    let room = (end - start).max(0.0);
    let lines = line * (count - 1) as f32;
    let front = (pinned..ask.tabs).contains(&ask.front) && there(ask.front);
    let widths = ask.keep.unwrap_or_else(|| share(room - lines, count, front, s));
    let total = lines + widths.other * (count - usize::from(front)) as f32 + if front { widths.front } else { 0.0 };
    let most = if total > room + 0.5 { total - room } else { 0.0 };
    let track = RectF::new(start, y, total.min(room).round(), h);
    let mut at = start - ask.scroll.clamp(0.0, most).round();
    for n in pinned..ask.tabs {
        let wide = match n {
            _ if !there(n) => 0.0,
            _ if front && n == ask.front => widths.front,
            _ => widths.other,
        };
        // As Safari's: the lines between tabs fall on the pixel after, the one in front on the
        // nearest.
        let on = |x: f32| if front && n == ask.front { x.round() } else { (x - 0.05).ceil() };
        let (from, to) = (on(at), on(at + wide));
        tabs.push(RectF::new(from, y, to - from, h));
        if there(n) {
            at += wide + line;
        }
    }
    // The one in front never scrolls away: it waits at the bar's end.
    if most > 0.0 && front {
        let r = &mut tabs[ask.front];
        r.x = r.x.clamp(track.x, (track.right() - r.width).max(track.x));
    }
    Row { track, tabs, widths, most }
}

/// The place a held tab takes with the pointer at `x`: the one the pointer is over, among those
/// of its own kind. `rest` is where the tabs rest.
pub(super) fn slot_under(rest: &[RectF], held: usize, pinned: usize, x: f32) -> usize {
    let (from, to) = if held < pinned { (0, pinned) } else { (pinned, rest.len()) };
    (from + 1..to).take_while(|&n| x >= rest[n].x).count() + from
}

/// Whether a held tab is off the bar with the pointer at `y`: it takes a pull to leave it, and
/// coming over it again to return.
pub(super) fn pulled_off(out: bool, y: f32, strip: RectF, s: f32) -> bool {
    let middle = strip.y + TRACK_H * 0.5 * s;
    let below = if out { strip.bottom() } else { middle + PULL * s };
    y > below || y < middle - PULL * s
}

pub(super) use mako_ui::motion::bezier;

/// Something that comes in slowly at both ends, and goes with Core Animation's own curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Fade {
    from: f32,
    to: f32,
    t: f32,
    pub takes: f32,
}

impl Fade {
    pub(super) const fn gone(takes: f32) -> Self {
        Self { from: 0.0, to: 0.0, t: takes, takes }
    }

    pub(super) fn now(&self) -> f32 {
        let u = (self.t / self.takes).clamp(0.0, 1.0);
        let eased = if self.to > self.from { bezier(0.42, 0.0, 0.58, 1.0, u) } else { bezier(0.25, 0.1, 0.25, 1.0, u) };
        self.from + (self.to - self.from) * eased
    }

    pub(super) fn aim(&mut self, to: f32) {
        if self.to != to {
            (self.from, self.to, self.t) = (self.now(), to, 0.0);
        }
    }

    pub(super) fn target(&self) -> f32 {
        self.to
    }

    pub(super) fn moving(&self) -> bool {
        self.t < self.takes && self.from != self.to
    }

    pub(super) fn step(&mut self, dt: f32, motion: MotionPreference) {
        self.t = if motion.is_reduced() { self.takes } else { self.t + dt };
    }
}

/// A tab's place on its way, from the row's start, and its width. The place is its start's, or in
/// Compact its middle's.
#[derive(Clone, Copy, Debug)]
struct Glide {
    x: DampedSpring,
    width: f32,
}

/// What of the bar moves or is remembered between frames.
#[derive(Default)]
pub(super) struct TabBar {
    glides: HashMap<u64, Glide>,
    crosses: HashMap<u64, Fade>,
    widths: Widths,
    keep: Option<Widths>,
    strip_w: f32,
    scroll: f32,
    most: f32,
    front: Option<u64>,
    /// The tab pulled off the bar, and for how long it has been, in seconds.
    out: Option<u64>,
    pub(super) lifted: f32,
    /// How wide its capsule was on the bar.
    pub(super) lifted_w: f32,
    /// The picture of its page is there: until then it stays its capsule.
    pictured: bool,
    /// It looks other than it was last drawn.
    lift_due: bool,
    /// Where the pointer is, while it is on the bar.
    pointer: Option<(f32, f32)>,
    /// Frames since the tabs set off.
    frames: u8,
    /// The press under way brought its tab to the front: the page gets the keyboard on release.
    brought: bool,
    /// How much of a tab lies before the point of it that glides.
    hold: f32,
    /// Seconds since the tab in front came there, for what is on it to open (Compact only).
    open: f32,
    pub(super) cards: Cards,
}

impl TabBar {
    /// Puts `layout`'s tabs where they are now, on their way when they `animate`. Returns where
    /// they rest.
    pub(super) fn settle(&mut self, layout: &mut Layout, ids: &[u64], animate: bool) -> Vec<RectF> {
        let Some(strip) = layout.bar_row() else {
            // The bar comes and goes at once, its tabs in place.
            self.glides.clear();
            self.crosses.clear();
            (self.keep, self.front, self.scroll, self.most) = (None, None, 0.0, 0.0);
            return Vec::new();
        };
        let s = layout.scale;
        let line = s.round().max(1.0);
        let compact = layout.mode == TabLayout::Compact;
        let hold = if compact { 0.5 } else { 0.0 };
        if hold != self.hold {
            (self.hold, self.keep, self.scroll) = (hold, None, 0.0);
            self.glides.clear();
        }
        let middle = layout.width * 0.5;
        let place = |ask: &Ask| if compact { tab_compact::place(ask, strip, middle, s) } else { place(ask, strip, s) };
        let first = self.glides.is_empty();
        if strip.width != self.strip_w || ids.iter().any(|id| !self.glides.contains_key(id)) {
            self.keep = None;
        }
        let mut ask = Ask {
            tabs: ids.len(),
            pinned: layout.pinned,
            front: layout.front,
            scroll: self.scroll,
            keep: self.keep,
            out: self.out.and_then(|out| ids.iter().position(|&id| id == out)),
        };
        let mut row = place(&ask);
        let front = ids.get(layout.front).copied();
        if front != self.front {
            self.front = front;
            self.open = if compact && animate && !first { 0.0 } else { tab_compact::OPENS };
            // A tab that comes to the front is brought in sight.
            if row.most > 0.0 && layout.front >= layout.pinned {
                let from = (layout.front - layout.pinned) as f32 * (row.widths.other + line);
                ask.scroll = ask.scroll.min(from).max(from + row.widths.front - row.track.width);
                row = place(&ask);
            }
        }
        (self.widths, self.most, self.scroll) = (row.widths, row.most, ask.scroll.clamp(0.0, row.most));
        // While the row's own width changes (the sidebar, the window) the tabs stay on it.
        let carried = !first && strip.width != self.strip_w;
        self.strip_w = strip.width;
        self.glides.retain(|id, _| ids.contains(id));
        self.crosses.retain(|id, _| ids.contains(id));
        let rest = row.tabs.clone();
        let mut before = None;
        for (n, (&id, rect)) in ids.iter().zip(row.tabs.iter_mut()).enumerate() {
            let kept = rect.width * hold;
            let to = rect.x - strip.x + kept;
            // A new tab comes from the end of the one before it, as wide as it will be; in Compact
            // the last one comes in over the toolbar's buttons.
            let from = before.map(|end| if compact && n + 1 == ids.len() { row.track.right() - strip.x + tab_compact::NEW_FROM * s } else { end });
            let new = from.filter(|_| animate && !first && n > layout.pinned).map_or(to, |x| x + kept);
            let glide = self.glides.entry(id).or_insert_with(|| Glide { x: DampedSpring::new(new, GLIDE), width: rect.width });
            before = Some(glide.x.value + glide.width * (1.0 - hold) + line);
            glide.width = rect.width;
            if carried && glide.x.is_moving() {
                glide.x.value += to - glide.x.target;
                glide.x.target = to;
            } else {
                super::transitions::head_for(&mut glide.x, to, animate && !first && !carried);
            }
            rect.x = (strip.x + glide.x.value - kept).round();
        }
        if self.keep.is_some() {
            // The bar ends where its last tab does.
            let end = row.tabs[layout.pinned.min(row.tabs.len())..].iter().map(|r| r.right()).fold(row.track.x, f32::max);
            row.track.width = (end - row.track.x).min(strip.right() - (EDGE * s).round() - row.track.x);
        }
        layout.track = (row.track.width > 0.0).then_some(row.track);
        layout.tabs = row.tabs;
        rest
    }

    /// Tab `id`, let go at `x` of the row, glides home from there.
    pub(super) fn put(&mut self, id: u64, x: f32) {
        if let Some(glide) = self.glides.get_mut(&id) {
            glide.x.value = x + glide.width * self.hold;
            glide.x.velocity = 0.0;
        }
    }

    /// The pointer is on tab `over`: its × comes, any other's goes.
    fn cross(&mut self, over: Option<u64>) {
        for (id, fade) in &mut self.crosses {
            if Some(*id) != over {
                fade.aim(0.0);
            }
        }
        if let Some(id) = over {
            self.crosses.entry(id).or_insert(Fade::gone(CROSS_FADE)).aim(1.0);
        }
    }

    /// Where the tabs are, and how far they go.
    pub(super) const fn scrolled(&self) -> (f32, f32) {
        (self.scroll, self.most)
    }

    pub(super) fn scroll_to(&mut self, to: f32) {
        self.scroll = to;
        self.cards.hide();
    }

    pub(super) fn is_out(&self) -> bool {
        self.out.is_some()
    }

    fn gliding(&self) -> bool {
        self.glides.values().any(|g| g.x.is_moving())
    }

    /// Goes `dt` seconds on. What set the tabs off (a tab made, or let go) often holds the first
    /// frames up: they do not leap over the start to catch up.
    fn glide(&mut self, dt: f32, motion: MotionPreference) {
        let dt = if self.frames < 3 { dt.min(1.0 / 60.0) } else { dt };
        for glide in self.glides.values_mut() {
            glide.x.step_with_motion(dt, motion);
        }
        self.frames = if self.gliding() { self.frames.saturating_add(1) } else { 0 };
    }

    /// Whether what is on the tab in front is still opening.
    fn opening(&self) -> bool {
        self.open < tab_compact::OPENS && self.front.is_some() && self.hold > 0.0
    }

    fn crossing(&self) -> bool {
        self.crosses.values().any(Fade::moving)
    }

    /// Whether the tab off the bar is still turning into the picture of its page.
    pub(super) fn lifting(&self) -> bool {
        self.out.is_some() && self.pictured && self.lifted < super::tab_card::LIFT
    }

    /// Whether the tab off the bar is to be drawn again.
    pub(super) fn lift_due(&mut self) -> bool {
        std::mem::take(&mut self.lift_due) && self.out.is_some()
    }

    /// The tab whose card is under the bar.
    pub(super) fn cards_open(&self) -> Option<u64> {
        self.cards.shown()
    }

    /// What the card says changed.
    pub(super) fn card_changed(&mut self) {
        self.cards.changed();
    }

    /// The picture of tab `id`'s page came.
    pub(super) fn picture_came(&mut self, id: u64) {
        self.cards.picture_came(id);
        if self.out == Some(id) {
            (self.pictured, self.lift_due) = (true, true);
        }
    }

    pub(super) fn moving(&self) -> bool {
        self.gliding() || self.crossing() || self.opening() || self.lifting() || self.lift_due || self.cards.moving()
    }

    /// What the drawing needs of it.
    pub(super) fn shown(&self, pressed: Option<Hit>) -> Shown {
        Shown {
            crosses: self.crosses.iter().map(|(&id, fade)| (id, fade.now())).collect(),
            pressed,
            open: if self.opening() { self.open } else { tab_compact::OPENS },
        }
    }
}

/// The bar's moving parts, for a frame.
#[derive(Clone, Debug)]
pub(super) struct Shown {
    /// How far in the × of each tab is.
    pub crosses: HashMap<u64, f32>,
    pub pressed: Option<Hit>,
    /// Seconds since the tab in front came there (Compact only).
    pub open: f32,
}

impl Default for Shown {
    fn default() -> Self {
        Self { crosses: HashMap::new(), pressed: None, open: tab_compact::OPENS }
    }
}

impl Layout {
    /// The tab at `(x, y)` of the bar: the one in front lies over the others, and the lines
    /// between two are the second's.
    pub(super) fn bar_tab_at(&self, x: f32, y: f32) -> Option<usize> {
        if self.tabs.get(self.front).is_some_and(|r| r.contains(x, y)) {
            return Some(self.front);
        }
        let line = self.scale.round().max(1.0);
        self.tabs.iter().enumerate().position(|(n, r)| {
            let on = RectF::new(r.x - line, r.y, r.width + line, r.height);
            r.width > 0.0 && on.contains(x, y) && (n < self.pinned || self.track.is_some_and(|t| t.contains(x, y)))
        })
    }

    /// The × of tab `index`: none on a pinned tab, nor on one too narrow for its title.
    pub(super) fn bar_close(&self, index: usize) -> Option<RectF> {
        let s = self.scale;
        let tab = self.tabs.get(index).filter(|r| index >= self.pinned && r.width >= TITLE_LEAST * s)?;
        let front = index == self.front;
        // How far in from the tab's own end it is, that end being in the bar.
        let (start, end, within, down) = if self.mode == TabLayout::Compact {
            // It stays in the bar while the tab in front comes from past its start.
            let bar = self.track.filter(|_| front).unwrap_or(*tab);
            let inset = if front { tab_compact::INSET } else { 0.0 };
            (tab.x.max(bar.x), tab.right().min(bar.right()), tab_compact::CROSS_IN + inset, s)
        } else {
            (tab.x, tab.right(), 14.0 + if front { INSET } else { 0.0 }, 0.0)
        };
        let middle = if self.close_right { end - within * s } else { start + within * s };
        Some(square(middle, tab.center_y() + down, 16.0 * s))
    }

    /// The speaker of tab `index`.
    pub(super) fn bar_audio(&self, index: usize) -> Option<RectF> {
        let s = self.scale;
        let tab = self.tabs.get(index).filter(|r| index >= self.pinned && r.width >= TITLE_LEAST * s)?;
        let middle = match self.mode {
            TabLayout::Compact if index == self.front => self.field_speaker(),
            _ if self.close_right => tab.x + SPEAKER_IN * s,
            _ => tab.right() - SPEAKER_IN * s,
        };
        Some(square(middle, tab.center_y(), 16.0 * s))
    }
}

pub(super) fn square(cx: f32, cy: f32, side: f32) -> RectF {
    let side = side.round();
    RectF::new((cx - side * 0.5).round(), (cy - side * 0.5).round(), side, side)
}

fn light(rgb: u32) -> f32 {
    0.2126 * ((rgb >> 16) & 255) as f32 + 0.7152 * ((rgb >> 8) & 255) as f32 + 0.0722 * (rgb & 255) as f32
}

/// `rgb` lighter by `by` levels, its hue kept.
fn raise(rgb: u32, by: f32) -> u32 {
    let up = |shift: u32| ((((rgb >> shift) & 255) as f32 + by).round().clamp(0.0, 255.0) as u32) << shift;
    0xFF00_0000 | up(16) | up(8) | up(0)
}

fn opaque_mix(rgb: u32, toward: u32, t: f32) -> u32 {
    mix_rgb(rgb & 0x00FF_FFFF, toward & 0x00FF_FFFF, t) | 0xFF00_0000
}

/// The bar's colours over a toolbar of one colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Look {
    pub dark: bool,
    pub focused: bool,
    /// The Compact layout's bar; and in it, what is on the tab in front, the field.
    compact: bool,
    pub field: bool,
    pub track: u32,
    /// The capsule in front: its face, and the two lines of light inside its edge.
    pub front: u32,
    rim: u32,
    rim_in: u32,
    /// The shade round it, kept in the bar: over it, beside it and under it.
    ring: (u32, [f32; 3]),
    /// Under the pointer: a tab behind, and the one in front.
    over: u32,
    pub over_front: u32,
    line: u32,
    pub ink: u32,
    cross: u32,
    disc: u32,
    speaker: [f32; 3],
}

impl Look {
    /// Over `bar`, in a window with the focus or behind others.
    pub(super) fn of(bar: u32, dark: bool, focused: bool) -> Self {
        const BLACK: u32 = 0xFF_000000;
        const WHITE: u32 = 0xFF_FFFFFF;
        if dark {
            let track = opaque_mix(bar, WHITE, 0.071);
            // The front stands out less over a coloured page than over a grey one.
            let parts = [16, 8, 0].map(|shift| (bar >> shift) & 255);
            let vivid = parts.iter().max() > parts.iter().min().map(|low| low + 24).as_ref();
            let front = opaque_mix(track, WHITE, if !focused { 0.062 } else if vivid { 0.11 } else { 0.148 });
            return Self {
                dark,
                focused,
                compact: false,
                field: false,
                track,
                front,
                rim: raise(front, 35.0),
                rim_in: raise(front, 2.0),
                ring: (WHITE, [0.0; 3]),
                over: with_alpha(WHITE, 0.053),
                over_front: with_alpha(WHITE, 0.045),
                line: with_alpha(WHITE, 0.134),
                ink: with_alpha(WHITE, if focused { 0.90 } else { 0.27 }),
                cross: with_alpha(WHITE, 0.60),
                disc: with_alpha(WHITE, 0.11),
                speaker: [0.50, 0.65, 0.95],
            };
        }
        let track = opaque_mix(bar, BLACK, 0.068);
        let front = raise(track, (255.0 - light(track)) * if focused { 0.68 } else { 0.29 });
        // Fainter over white than over anything darker.
        let strong = (0.5 + (255.0 - light(bar)) / 50.0).clamp(0.5, 1.0) * if focused { 1.0 } else { 0.25 };
        Self {
            dark,
            focused,
            compact: false,
            field: false,
            track,
            front,
            rim: raise(front, if focused { 10.0 } else { 8.0 }),
            rim_in: raise(front, 4.0),
            ring: (BLACK, [0.04 * strong, 0.055 * strong, 0.09 * strong]),
            over: with_alpha(BLACK, 0.045),
            over_front: with_alpha(BLACK, 0.045),
            line: with_alpha(BLACK, 0.12),
            ink: with_alpha(BLACK, if focused { 0.70 } else { 0.27 }),
            cross: with_alpha(BLACK, 0.55),
            disc: with_alpha(BLACK, 0.067),
            speaker: [0.43, 0.60, 0.90],
        }
    }

    /// The same on the Compact layout's bar: its lines are fainter, and its × a disc of its own.
    fn compact(self) -> Self {
        let line = with_alpha(self.line | 0xFF00_0000, if self.dark { 0.06 } else { 0.054 });
        let (rim, over_front) = if self.dark { (raise(self.front, 31.0), with_alpha(0xFF_FFFFFF, 0.055)) } else { (self.rim, self.over_front) };
        Self { compact: true, line, rim, over_front, ..self }
    }

    /// The light inside the edge of a capsule with the keyboard's `ring` round it.
    pub(super) fn ringed(&mut self, ring: u32) {
        self.rim = raise(ring, 34.0);
    }
}

/// Fills `rect` with round ends.
pub(super) fn pill(canvas: &mut Canvas<'_>, rect: RectF, argb: u32) {
    let radius = rect.height * 0.5;
    let from = (rect.x + radius).ceil().min(rect.right());
    let to = (rect.right() - radius).floor().max(from);
    if rect.width <= 0.0 || !canvas.is_visible(rect) {
        return;
    }
    canvas.fill_rect(RectF::new(from, rect.y, to - from, rect.height), argb);
    let around = |x: f32, y: f32| rounded_rect_sdf(x, y, rect, radius).0;
    canvas.fill_sdf(RectF::new(rect.x - 1.0, rect.y - 1.0, from - rect.x + 1.0, rect.height + 2.0), argb, around);
    canvas.fill_sdf(RectF::new(to, rect.y - 1.0, rect.right() - to + 1.0, rect.height + 2.0), argb, around);
}

/// The capsule in front, `rect`: its face, the light inside its edge and the shade round it.
pub(super) fn front_capsule(canvas: &mut Canvas<'_>, rect: RectF, look: &Look, s: f32) {
    pill(canvas, rect, look.front);
    let wide = s.round().max(1.0);
    let shade = (INSET * s).round();
    let radius = rect.height * 0.5;
    let area = ClipRect::from_rect_f(RectF::new(rect.x - shade, rect.y - shade, rect.width + shade * 2.0, rect.height + shade * 2.0)).intersect(canvas.clip);
    // How much of the pixel whose middle is `d` out lies between `a` and `b`.
    let band = |d: f32, a: f32, b: f32| ((d + 0.5).min(b) - (d - 0.5).max(a)).clamp(0.0, 1.0);
    let straight = (rect.x + radius, rect.right() - radius);
    let (ring, [over, beside, under]) = look.ring;
    for y in area.y0..area.y1 {
        let py = y as f32 + 0.5;
        let deep = py > rect.y + wide * 2.0 + 1.0 && py < rect.bottom() - wide * 2.0 - 1.0;
        for x in area.x0..area.x1 {
            let px = x as f32 + 0.5;
            if deep && px > straight.0 && px < straight.1 {
                continue;
            }
            let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
            let outside = band(d, 0.0, shade);
            if outside > 0.0 {
                let up = if ny < 0.0 { over } else { under };
                let a = beside * nx * nx + up * ny * ny;
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(ring, a * outside)));
            }
            for (color, a) in [(look.rim, band(-d, 0.0, wide)), (look.rim_in, band(-d, wide, wide * 2.0))] {
                if a > 0.002 {
                    canvas.blend_pixel(x, y, straight_to_premul(with_alpha(color, a)));
                }
            }
        }
    }
}

/// Whether `tab` makes a sound, or was silenced.
pub(super) fn sounds(tab: &Tab) -> bool {
    tab.playing_audio || tab.muted
}

/// Whether `tab` has its speaker on it: the one in front has it in the address field, which in
/// Compact is that tab.
pub(super) fn has_speaker(tab: &Tab, front: Option<u64>, mode: TabLayout) -> bool {
    sounds(tab) && (mode == TabLayout::Compact || front != Some(tab.id))
}

/// The speaker of a tab, its middle at `x`: silenced, nothing comes out of it.
pub(super) fn tab_speaker(canvas: &mut Canvas<'_>, x: f32, cy: f32, muted: bool, argb: u32, s: f32) {
    let (left, waves) = if muted { (x - 3.4 * s, 0) } else { (x - 7.6 * s, 3) };
    speaker(canvas, left, cy, waves, argb, s);
}

/// A speaker with its left end at `x`, `waves` coming out of it.
fn speaker(canvas: &mut Canvas<'_>, x: f32, cy: f32, waves: usize, argb: u32, s: f32) {
    let cone = [
        (x + 2.2 * s, cy - 2.3 * s),
        (x + 6.8 * s, cy - 5.6 * s),
        (x + 6.8 * s, cy + 5.6 * s),
        (x + 2.2 * s, cy + 2.3 * s),
    ];
    let body = RectF::new(x, cy - 2.4 * s, 4.4 * s, 4.8 * s);
    let (ox, half, reach) = (x + 5.2 * s, 0.65 * s, 0.70f32);
    let bounds = RectF::new(x - 1.0, cy - 7.0 * s, 17.0 * s + 2.0, 14.0 * s);
    canvas.fill_sdf(bounds, argb, |px, py| {
        let mut d = marks::convex_edge(&cone, px, py).min(rounded_rect_sdf(px, py, body, s).0);
        let (dx, dy) = (px - ox, py - cy);
        let far = (dx * dx + dy * dy).sqrt();
        for n in 0..waves {
            let r = (4.2 + 2.75 * n as f32) * s;
            // Along the arc, its thickness; past its ends, how far they are.
            let arc = if dy.atan2(dx).abs() <= reach {
                (far - r).abs()
            } else {
                ((dx - r * reach.cos()).powi(2) + (dy.abs() - r * reach.sin()).powi(2)).sqrt()
            };
            d = d.min(arc - half);
        }
        d
    });
}

/// How light a picture is, 0 to 1, where it is not clear.
fn lightness(icon: &IconBitmap) -> f32 {
    let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let (mut sum, mut all) = (0.0, 0.0);
    // Every other pixel of a large one says as much.
    let step = (icon.bgra_premul.len() / 1024).max(1);
    for &p in icon.bgra_premul.iter().step_by(step) {
        let a = (p >> 24) as f32 / 255.0;
        if a > 0.05 {
            let c = |shift: u32| linear((((p >> shift) & 255) as f32 / 255.0 / a).min(1.0));
            sum += a * (0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0));
            all += a;
        }
    }
    if all > 0.0 { sum / all } else { 1.0 }
}

/// Whether a picture is clear at its corners.
fn has_clear_corners(icon: &IconBitmap) -> bool {
    let (w, h) = (icon.width as usize, icon.height as usize);
    [0, w.saturating_sub(1), (h * w).saturating_sub(w), (h * w).saturating_sub(1)]
        .iter()
        .any(|&at| icon.bgra_premul.get(at).is_some_and(|p| p >> 24 < 128))
}

/// `icon` without its colours.
fn greyed(icon: &IconBitmap) -> IconBitmap {
    let grey = |&p: &u32| {
        let v = light(p).round().min(255.0) as u32;
        (p & 0xFF00_0000) | (v << 16) | (v << 8) | v
    };
    IconBitmap::new(icon.width, icon.height, icon.bgra_premul.iter().map(grey).collect())
}

/// A tab's name on the bar: a page that has not said its own yet has none.
pub(super) fn name<'a>(tab: &'a Tab, strings: &'a SonariStrings) -> Cow<'a, str> {
    if tab.loading && tab.title.trim().is_empty() && !is_own_page(&tab.url) {
        return strings.tab_untitled.into();
    }
    tab.label(strings.new_tab)
}

impl Scene {
    pub(super) fn draw_tab_bar(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, dark: bool) {
        if layout.bar_row().is_none() {
            return;
        }
        let s = layout.scale;
        let compact = layout.mode == TabLayout::Compact;
        let bar = band_colours(view, palette).1;
        let look = Look::of(bar, dark, view.lights.state.focused);
        let look = if compact { look.compact() } else { look };
        let (inset, line_h) = if compact { (tab_compact::INSET, tab_compact::LINE_H) } else { (INSET, LINE_H) };
        let line = s.round().max(1.0);
        let tabs = view.tabs.all();
        let front = view.tabs.active_index();
        let held = view.drag.map(|(n, _)| n);
        let over = layout.tab_of(view.hovered).filter(|_| held.is_none());
        // Pinned tabs have a circle each before the bar; in Compact they are on it.
        let pinned = if compact { 0 } else { layout.pinned.min(layout.tabs.len()) };
        for &pin in layout.tabs[..pinned].iter().filter(|r| r.width > 0.0) {
            pill(canvas, pin, look.track);
        }
        if let Some(track) = layout.track {
            pill(canvas, track, look.track);
        }
        // A line between two tabs that are both plain.
        let mut last: Option<usize> = None;
        for (n, r) in layout.tabs.iter().enumerate().skip(pinned).filter(|(_, r)| r.width > 0.0) {
            let plain = |k: usize| k != front && Some(k) != over && Some(k) != held;
            let x = r.x - line;
            if last.replace(n).is_some_and(plain) && plain(n) && layout.track.is_some_and(|t| x > t.x && x < t.right()) {
                let h = (line_h * s).round();
                canvas.fill_rect(RectF::new(x, (r.center_y() - h * 0.5).round(), line, h), look.line);
            }
        }
        // Whether the bar is scrolled: tabs go under its ends, and under the one in front.
        let scrolled = layout.track.filter(|track| layout.tabs[pinned..].iter().any(|r| r.width > 0.0 && (r.x < track.x - 0.5 || r.right() > track.right() + 0.5)));
        let wall = layout.tabs.get(front).filter(|r| front >= pinned && r.width > 0.0 && scrolled.is_some() && held.is_none());
        for (n, (tab, &rect)) in tabs.iter().zip(&layout.tabs).enumerate() {
            if n == front || Some(n) == held || rect.width <= 0.0 {
                continue;
            }
            let mut room = if n < pinned { rect } else { layout.track.unwrap_or_default() };
            if let Some(wall) = wall.filter(|_| n >= pinned) {
                let (from, to) = if n < front { (room.x, wall.x) } else { (wall.right(), room.right()) };
                room = RectF::new(from, room.y, (to - from).max(0.0), room.height);
            }
            let mut inner = canvas.with_clip(ClipRect::from_rect_f(room));
            if !inner.is_visible(rect) {
                continue;
            }
            if over == Some(n) {
                let clear = n < pinned || compact && rect.width < TITLE_LEAST * s;
                pill(&mut inner, capsule(rect, clear, inset, s), look.over);
            }
            self.bar_tab(&mut inner, layout, view, palette, &look, n, tab, rect);
        }
        // Tabs cut by the bar's round ends, while it is scrolled.
        if let Some(track) = scrolled {
            canvas.round_corners(track, track.height * 0.5, bar);
        }
        // The one in front, and the one held, over the others.
        for n in [Some(front), held.filter(|&h| h != front)].into_iter().flatten() {
            let (Some(tab), Some(&rect)) = (tabs.get(n), layout.tabs.get(n)) else {
                continue;
            };
            if rect.width <= 0.0 || held == Some(n) && view.drag_torn {
                continue;
            }
            let dx = view.drag.filter(|d| d.0 == n).map_or(0.0, |d| d.1).round();
            let rect = RectF::new(rect.x + dx, rect.y, rect.width, rect.height);
            if compact && n == front {
                self.draw_field_tab(canvas, layout, view, palette, &look, bar, tab, rect, over == Some(n));
                continue;
            }
            let shape = capsule(rect, true, inset, s);
            front_capsule(canvas, shape, &look, s);
            if over == Some(n) {
                pill(canvas, shape, look.over_front);
            }
            self.bar_tab(canvas, layout, view, palette, &look, n, tab, rect);
        }
    }

    /// What is on tab `index`, in its share `rect` of the bar.
    #[allow(clippy::too_many_arguments)]
    fn bar_tab(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, look: &Look, index: usize, tab: &Tab, rect: RectF) {
        let s = layout.scale;
        let (icon, cy) = (ICON * s, rect.center_y());
        let narrow = rect.width < TITLE_LEAST * s;
        if index < layout.pinned || narrow && !view.always_titles {
            self.bar_icon(canvas, tab, view, palette, look, rect.center_x(), cy, s);
            return;
        }
        let sounds = has_speaker(tab, view.tabs.active_id(), layout.mode);
        let label = name(tab, view.strings);
        let size = (Typography::BODY * s).round();
        // Room for the × at one end, and at the other for the speaker, when there is one.
        let (cross, other) = (if narrow { END_ROOM } else { START_ROOM }, if sounds { START_ROOM } else { END_ROOM });
        let (start, end) = if layout.close_right { (other, cross) } else { (cross, other) };
        let (left, right) = (rect.x + start * s, rect.right() - end * s);
        // In Compact the words keep clear of the icon's plate.
        let (ahead, gap) = if look.compact { ((PLATE - ICON) * 0.5 * s, tab_compact::ICON_GAP + (PLATE - ICON) * 0.5) } else { (0.0, ICON_GAP) };
        let before = if view.show_icons { ahead + icon + gap * s } else { 0.0 };
        let wide = self.text.measure_width(&label, FontFace::Regular, size).min((right - left - before).max(0.0));
        let group = before + wide;
        let x = (rect.center_x() - group * 0.5).clamp(left, (right - group).max(left)).round();
        if view.show_icons {
            self.bar_icon(canvas, tab, view, palette, look, x + ahead + icon * 0.5, cy, s);
        }
        // Safari's line of text stands 21 px under the bar's top.
        let down = if look.compact { tab_compact::TEXT_UP } else { 0.6 };
        let text = RectF::new(x + before, rect.y + down * s, wide + 2.0, rect.height);
        self.text.draw_text_in_rect(canvas, &label, text, FontFace::Regular, size, look.ink);
        self.bar_extras(canvas, layout, view, look, index, tab, rect);
    }

    /// The × and the speaker of tab `index`, now at `rect`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bar_extras(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, look: &Look, index: usize, tab: &Tab, rect: RectF) {
        let s = layout.scale;
        let dx = rect.x - layout.tabs.get(index).map_or(rect.x, |r| r.x);
        let held = view.drag.is_some_and(|(n, _)| n == index);
        let cross = view.bar.crosses.get(&tab.id).copied().unwrap_or(0.0);
        if cross > 0.004
            && !held
            && let Some(close) = layout.bar_close(index)
        {
            let (cx, cy) = (close.center_x() + dx, close.center_y());
            if look.compact {
                let ink = with_alpha(look.ink | 0xFF00_0000, cross * if !look.dark { 0.55 } else if look.field { 0.85 } else { 0.945 });
                tab_compact::closer(canvas, cx, cy, ink, s);
                return self.bar_speaker(canvas, layout, view, look, index, tab, dx);
            }
            let on = view.hovered == Some(Hit::TabClose(index));
            if on {
                canvas.fill_circle(cx, cy, close.height * 0.5, with_alpha(look.disc, cross));
            }
            let ink = if on { look.cross | 0xFF00_0000 } else { look.cross };
            self.fitted.draw(canvas, cup::XMARK, 8.0, cx, cy, with_alpha(ink, cross), s);
        }
        self.bar_speaker(canvas, layout, view, look, index, tab, dx);
    }

    /// The speaker of tab `index`, drawn `dx` from its place.
    #[allow(clippy::too_many_arguments)]
    fn bar_speaker(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, look: &Look, index: usize, tab: &Tab, dx: f32) {
        let s = layout.scale;
        if has_speaker(tab, view.tabs.active_id(), layout.mode)
            && let Some(audio) = layout.bar_audio(index)
        {
            let on = view.hovered == Some(Hit::TabAudio(index));
            let [plain, over, down] = look.speaker;
            let much = if view.bar.pressed == Some(Hit::TabAudio(index)) { down } else if on { over } else { plain };
            let ink = with_alpha(look.ink | 0xFF00_0000, if look.focused { much } else { 0.27 });
            tab_speaker(canvas, audio.center_x() + dx, audio.center_y(), tab.muted, ink, s);
        }
    }

    /// A tab's icon: its site's, on a plate in a dark bar (a light one where it would be lost), or a
    /// tile with the site's letter; a sign for Sonari's own pages. Nothing turns while a page loads.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn bar_icon(&mut self, canvas: &mut Canvas<'_>, tab: &Tab, view: &View<'_>, palette: &Palette, look: &Look, cx: f32, cy: f32, s: f32) {
        let much = if look.focused { 1.0 } else { 0.6 };
        let at = square(cx, cy, ICON * s);
        if let Some(icon) = view.icons.get(&tab.id) {
            let lost = lightness(icon) < LOST;
            if look.dark && (lost || has_clear_corners(icon)) {
                let plate = square(at.center_x(), at.center_y(), PLATE * s);
                let color = if lost { with_alpha(0xFF_FFFFFF, 0.94) } else { 0xFF_404040 };
                canvas.fill_rounded_rect(plate, if look.field { 2.5 } else { 4.5 } * s, with_alpha(color, much));
            }
            if look.focused {
                canvas.blit_bitmap(icon, at, 1.0);
            } else {
                canvas.blit_bitmap(&greyed(icon), at, much);
            }
            return;
        }
        match own_page(&tab.url) {
            Some(OwnPage::NewTab) => self.sign(canvas, marks::STAR, ICON * 0.9 * s, cx, cy, look.ink),
            Some(_) => self.tab_icon(canvas, tab, view, palette, cx, cy, ICON * s),
            None if look.field => self.fitted.draw(canvas, cup::GLOBE, 13.0, cx, cy, with_alpha(look.ink | 0xFF00_0000, 0.5 * much), s),
            None => {
                let site = display_address(&tab.url);
                let letter = site.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string());
                let Some(letter) = letter else {
                    self.sign(canvas, marks::STAR, ICON * 0.9 * s, cx, cy, look.ink);
                    return;
                };
                canvas.fill_rounded_rect(at, 3.5 * s, with_alpha(0xFF_9395A1, much));
                self.text.draw_text_centered(canvas, &letter, at, FontFace::Semibold, (Typography::FOOTNOTE * s).round(), with_alpha(0xFF_FFFFFF, much));
            }
        }
    }
}

/// The capsule in a tab's share of the bar: clear of its sides too, for the one in front and a
/// pinned one.
fn capsule(rect: RectF, clear: bool, inset: f32, s: f32) -> RectF {
    let inset = (inset * s).round();
    let side = if clear { inset } else { 0.0 };
    RectF::new(rect.x + side, rect.y + inset, (rect.width - side * 2.0).max(0.0), rect.height - inset * 2.0)
}

impl SonariApp {
    pub(super) fn separate(&self) -> bool {
        matches!(self.layout.mode, TabLayout::Separate | TabLayout::Vertical)
    }

    /// Lays the bar's tabs out in `layout`, where they are now.
    pub(super) fn lay_bar(&mut self, layout: &mut Layout, ids: &[u64], animate: bool) {
        if self.drag.is_none() {
            self.bar.out = None;
        }
        if layout.mode == TabLayout::Compact {
            layout.compact_has(self.field_has());
        }
        self.tab_rest = self.bar.settle(layout, ids, animate);
        if layout.mode == TabLayout::Compact {
            layout.field_on_front();
        }
    }

    /// The pointer moved, with `hit` of the chrome under it.
    pub(super) fn bar_hover(&mut self, x: f32, y: f32, hit: Option<Hit>) {
        if !self.layout.bar_row().is_some_and(|strip| strip.contains(x, y)) {
            self.bar_left();
            return;
        }
        if self.bar.pointer.replace((x, y)).is_none()
            && let Some(front) = self.tabs.active_id()
        {
            self.card_picture(front);
        }
        let over = self.tab_under(hit);
        self.bar.cross(over);
        // Safari's Compact has no card of a tab's page.
        self.bar.cards.rest_on(over.filter(|_| self.separate()));
    }

    /// Page `id` is there. The engine gives no picture of a page in the back, and waking one could
    /// set it playing: each is taken while it is in front, for its card later.
    pub(super) fn page_done(&mut self, id: u64) {
        if self.on_bar() && self.tabs.active_id() == Some(id) {
            self.card_picture(id);
        }
    }

    fn tab_under(&self, hit: Option<Hit>) -> Option<u64> {
        self.layout.tab_of(hit).and_then(|n| self.tabs.all().get(n)).map(|t| t.id)
    }

    /// The pointer is not on the bar: nothing on it stays lit, and tabs kept narrow while others
    /// closed take their widths.
    pub(super) fn bar_left(&mut self) {
        if self.bar.pointer.take().is_none() {
            return;
        }
        self.bar.cross(None);
        self.bar.cards.hide();
        if self.bar.keep.take().is_some() {
            let animate = !self.reduced_motion();
            self.lay_out(animate);
        }
        self.mark_chrome();
    }

    /// Tabs moved under a still pointer: what is under it now lights up.
    pub(super) fn follow_pointer(&mut self) {
        let Some((x, y)) = self.bar.pointer.filter(|_| self.drag.is_none() && self.pressed.is_none()) else {
            return;
        };
        let hit = self.chrome_at(x, y);
        if hit != self.hovered {
            self.hovered = hit;
            let over = self.tab_under(hit);
            self.bar.cross(over);
            self.mark_chrome();
        }
    }

    /// Tab `index` is about to be closed with the pointer on it: the others keep their widths, so
    /// the next one's × comes under the pointer. The last has none after it.
    pub(super) fn keep_widths(&mut self, index: usize) {
        // With one left the bar goes, and that one takes its width as it does.
        if self.separate() && self.tabs.len() > 2 && index >= self.tabs.pinned_count() && index + 1 < self.tabs.len() {
            self.bar.keep = Some(self.bar.widths);
        }
    }

    /// A press on tab `index` brings it to the front at once, as on the Mac.
    pub(super) fn bring_on_press(&mut self, window: &mut MakoAppWindow, index: usize) {
        self.bar.brought = false;
        self.bar.cards.hide();
        if self.on_bar() && self.tabs.select(index) {
            self.bar.brought = true;
            // In Compact it widens, and the others make room.
            self.animate_next = self.compact();
            self.relayout();
            self.show_active(window);
        }
    }

    /// The press that brought a tab forward is over: its page gets the keyboard.
    pub(super) fn after_bring(&mut self, window: &mut MakoAppWindow, id: Option<u64>) {
        if std::mem::take(&mut self.bar.brought) && id.is_some() && self.tabs.active_id() == id {
            self.after_switch(window);
        }
    }

    /// A held tab leaves the bar, or comes back to it: the others close the gap, or make room.
    pub(super) fn pull(&mut self, index: usize) {
        let off = self.torn_off();
        if !self.on_bar() || off == self.bar.is_out() {
            return;
        }
        self.bar.out = self.tabs.all().get(index).map(|t| t.id).filter(|_| off);
        self.bar.lifted = 0.0;
        self.bar.lifted_w = self.layout.tabs.get(index).map_or(0.0, |r| r.width - INSET * 2.0 * self.scale);
        if let Some(id) = self.bar.out {
            let own = self.tabs.get(id).is_none_or(|t| is_own_page(&t.url));
            self.bar.pictured = !own && self.previews.contains_key(&id);
            self.card_picture(id);
        }
        self.animate_next = true;
        self.relayout();
    }

    /// A sideways turn of the wheel over a bar with more tabs than fit. False when it is not that.
    pub(super) fn scroll_bar(&mut self, x: f32, y: f32, delta: f32) -> bool {
        let on = self.on_bar() && self.layout.bar_row().is_some_and(|strip| strip.contains(x, y));
        if !on || self.bar.most <= 0.0 || delta == 0.0 {
            return on;
        }
        self.glide_by(Scrolls::Tabs, delta * WHEEL * self.scale);
        true
    }

    /// Moves what moves on the bar `dt` seconds on.
    pub(super) fn step_bar(&mut self, dt: f32) {
        if !self.bar.moving() {
            return;
        }
        let motion = MotionPreference::from_reduced(self.reduced_motion());
        if self.bar.crossing() {
            for fade in self.bar.crosses.values_mut() {
                fade.step(dt, motion);
            }
            self.bar.crosses.retain(|_, fade| fade.moving() || fade.to > 0.0);
            self.mark_chrome();
        }
        if self.bar.opening() {
            self.bar.open = if motion.is_reduced() { tab_compact::OPENS } else { self.bar.open + dt };
            self.mark_chrome();
        }
        if self.bar.gliding() {
            self.bar.glide(dt, motion);
            self.lay_out(true);
            self.follow_pointer();
            self.mark_chrome();
        }
        if self.bar.lifting() {
            self.bar.lift_due = true;
            self.bar.lifted = if motion.is_reduced() { super::tab_card::LIFT } else { self.bar.lifted + dt };
        }
        if let Some(id) = self.bar.cards.step(dt, motion) {
            self.card_picture(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Safari's window in the pictures the numbers come from.
    fn row(ask: Ask, s: f32) -> Row {
        place(&ask, RectF::new(0.0, 52.0 * s, 1251.0 * s, STRIP_H * s), s)
    }

    fn ask(tabs: usize, pinned: usize, front: usize) -> Ask {
        Ask { tabs, pinned, front, ..Default::default() }
    }

    #[test]
    fn the_tab_in_front_has_its_speaker_in_the_address_field() {
        let mut tabs = shell_core::sonari::Tabs::new();
        let (behind, front) = (tabs.open("https://a.example/", true), tabs.open("https://b.example/", true));
        for id in [behind, front] {
            assert!(!sounds(tabs.get(id).unwrap()));
            tabs.get_mut(id).unwrap().playing_audio = true;
        }
        let on_it = |id, mode| has_speaker(tabs.get(id).unwrap(), tabs.active_id(), mode);
        for mode in [TabLayout::Separate, TabLayout::Drops] {
            assert!(on_it(behind, mode) && !on_it(front, mode), "{mode:?}");
        }
        // Compact's field is the tab itself.
        assert!(on_it(behind, TabLayout::Compact) && on_it(front, TabLayout::Compact));
    }

    #[test]
    fn a_few_tabs_share_the_bar_equally_a_line_apart() {
        for s in [1.0f32, 1.5, 2.0] {
            let row = row(ask(4, 0, 1), s);
            let line = s.round();
            assert_eq!(row.track, RectF::new(8.0 * s, 52.0 * s, (1235.0 * s).round(), 32.0 * s), "the bar at {s}");
            for (n, pair) in row.tabs.windows(2).enumerate() {
                let gap = pair[1].x - pair[0].right();
                let slack = if n <= 1 { 1.0 } else { 0.0 };
                assert!((gap - line).abs() <= slack, "between {n} and the next at {s}: {gap}");
                assert!((pair[1].width - pair[0].width).abs() <= 1.0);
            }
            assert_eq!(row.tabs[0].x, row.track.x);
            assert!((row.tabs[3].right() - row.track.right()).abs() <= 1.0);
            assert!((row.tabs[0].width / s - 308.0).abs() < 1.0, "Safari's 308: {}", row.tabs[0].width / s);
        }
    }

    #[test]
    fn many_tabs_leave_the_one_in_front_its_196() {
        // Six still share alike; from seven on the one in front is wider.
        assert!((row(ask(6, 0, 0), 1.0).widths.other - 205.0).abs() < 0.5);
        for tabs in [7usize, 9, 13, 20, 30] {
            let row = row(ask(tabs, 0, 2), 1.0);
            assert_eq!(row.tabs[2].width, 196.0, "{tabs} tabs");
            let other = (1235.0 - (tabs - 1) as f32 - 196.0) / (tabs - 1) as f32;
            assert!((row.widths.other - other).abs() < 0.01, "{tabs}: {}", row.widths.other);
            assert_eq!(row.most, 0.0);
        }
    }

    #[test]
    fn an_icon_lost_on_a_dark_bar_is_told_as_safari_does() {
        let icon = |rgb: u32| IconBitmap { width: 4, height: 4, bgra_premul: vec![0xFF00_0000 | rgb; 16] };
        for (rgb, lost) in [(0x37975B, false), (0x4878FF, true), (0xAA64C8, true), (0xDC3846, true), (0x14A0B4, false)] {
            assert_eq!(lightness(&icon(rgb)) < LOST, lost, "{rgb:06x}");
        }
    }

    #[test]
    fn past_the_least_width_the_bar_scrolls_and_the_front_tab_waits_at_its_end() {
        let mut a = ask(50, 0, 49);
        let row0 = row(a, 1.0);
        assert_eq!(row0.widths.other, 32.0);
        assert_eq!(row0.tabs[1].x - row0.tabs[0].x, 33.0);
        assert!(row0.most > 0.0);
        assert_eq!(row0.tabs[49].right(), row0.track.right(), "seen before its place is");
        a.scroll = 1e6;
        let end = row(a, 1.0);
        assert_eq!(end.tabs[49].right().round(), end.track.right().round());
        a.front = 0;
        assert_eq!(row(a, 1.0).tabs[0].x, 8.0, "at the other end when it is first");
    }

    #[test]
    fn pinned_tabs_are_circles_before_the_bar() {
        let row = row(ask(5, 2, 3), 1.0);
        assert_eq!(row.tabs[0], RectF::new(8.0, 52.0, 32.0, 32.0));
        assert_eq!(row.tabs[1].x, 41.0, "a line apart");
        assert_eq!(row.track.x, 77.0, "then 4");
        assert_eq!(row.tabs[2].x, 77.0);
        assert_eq!(row.track.right(), 1243.0);
        // Only pinned ones: no bar.
        assert_eq!(super::tests::row(ask(2, 2, 0), 1.0).track.width, 0.0);
    }

    #[test]
    fn a_tab_pulled_off_leaves_no_gap() {
        let mut a = ask(3, 0, 1);
        a.out = Some(1);
        let row = row(a, 1.0);
        assert_eq!(row.tabs[1].width, 0.0);
        assert_eq!(row.tabs[2].x - row.tabs[0].right(), 1.0);
        assert!((row.tabs[0].width - 617.0).abs() <= 1.0);
    }

    #[test]
    fn a_held_tab_takes_the_place_under_the_pointer() {
        let rest = row(ask(4, 1, 2), 1.0).tabs;
        let line = rest[2].right();
        assert_eq!(slot_under(&rest, 2, 1, line - 2.0), 2);
        assert_eq!(slot_under(&rest, 2, 1, line + 2.0), 3, "as the pointer crosses the line");
        assert_eq!(slot_under(&rest, 2, 1, rest[2].x - 3.0), 1);
        assert_eq!(slot_under(&rest, 2, 1, -500.0), 1, "never among the pinned");
        assert_eq!(slot_under(&rest, 0, 1, 900.0), 0, "nor out of them");
        assert_eq!(slot_under(&rest, 3, 1, 9000.0), 3);
    }

    #[test]
    fn a_tab_leaves_the_bar_with_a_pull_and_returns_over_it() {
        let strip = RectF::new(0.0, 52.0, 1251.0, 38.0);
        // Safari's window was at 30 of the screen: 190 kept it, 205 did not; 125 did not bring it
        // back, 112 did.
        assert!(!pulled_off(false, 160.0, strip, 1.0));
        assert!(pulled_off(false, 175.0, strip, 1.0));
        assert!(pulled_off(true, 95.0, strip, 1.0));
        assert!(!pulled_off(true, 82.0, strip, 1.0));
    }

    fn layout(tabs: usize, front: usize, width: u32) -> Layout {
        Layout::compute(super::super::layout::LayoutInput {
            width,
            height: 655,
            scale: 1.0,
            mode: TabLayout::Separate,
            tabs,
            pinned: 0,
            active: front,
            favorites: None,
            sidebar: false,
            full_screen: false,
            close_right: false,
            downloads: false,
            extensions: 0,
            home: false,
            favorites_button: false,
            privacy_button: false,
            buttons: Default::default(),
            slide: None,
            drops: &[],
        })
    }

    fn run(bar: &mut TabBar, seconds: f32) {
        for _ in 0..(seconds * 240.0) as usize {
            for g in bar.glides.values_mut() {
                g.x.step(1.0 / 240.0);
            }
        }
    }

    #[test]
    fn a_new_tab_comes_from_the_end_at_its_full_width() {
        let mut bar = TabBar::default();
        let mut two = layout(2, 1, 1251);
        bar.settle(&mut two, &[1, 2], true);
        assert!(!bar.moving(), "in place: it is the bar that slides in");
        let mut three = layout(3, 2, 1251);
        let rest = bar.settle(&mut three, &[1, 2, 3], true);
        assert_eq!(three.tabs[2].x, 1244.0, "past the row's end as it was");
        assert_eq!(three.tabs[2].width, rest[2].width, "its width at once");
        assert_eq!(three.tabs[0].width, rest[0].width, "and theirs");
        assert!(bar.moving());
        // Safari's is all but home in three tenths of a second.
        run(&mut bar, 0.3);
        bar.settle(&mut three, &[1, 2, 3], true);
        assert!((three.tabs[2].x - rest[2].x).abs() <= 2.0, "{}", three.tabs[2].x - rest[2].x);
        run(&mut bar, 0.5);
        assert!(!bar.moving(), "and still soon after");
    }

    #[test]
    fn a_layout_in_passing_does_not_cut_a_glide_short() {
        let mut bar = TabBar::default();
        bar.settle(&mut layout(2, 1, 1251), &[1, 2], true);
        let mut three = layout(3, 2, 1251);
        bar.settle(&mut three, &[1, 2, 3], true);
        run(&mut bar, 0.05);
        // A page's news, a file's or another window's had the window laid out again.
        let rest = bar.settle(&mut three, &[1, 2, 3], false);
        assert!(bar.moving());
        assert!(three.tabs[2].x > rest[2].x + 20.0, "{} against {}", three.tabs[2].x, rest[2].x);
        // One that moves the tabs, and not for the eye, puts them there.
        let mut two = layout(2, 1, 1251);
        let rest = bar.settle(&mut two, &[1, 3], false);
        assert!(!bar.moving());
        assert_eq!(two.tabs, rest);
    }

    #[test]
    fn a_tab_off_the_bar_keeps_its_capsule_until_its_page_is_there() {
        let mut bar = TabBar { out: Some(7), ..Default::default() };
        assert!(!bar.moving(), "nothing to draw while the picture comes");
        bar.picture_came(3);
        assert!(!bar.moving(), "another page's");
        bar.picture_came(7);
        assert!(bar.lifting() && bar.lift_due());
        bar.lifted = super::super::tab_card::LIFT;
        assert!(!bar.moving(), "then still");
    }

    #[test]
    fn a_glide_is_the_one_filmed_at_any_rate() {
        // ω 27, ζ 1: what is left of the way is (1 + ωt)·e^(-ωt).
        for rate in [60.0f32, 75.0, 165.0, 240.0] {
            // A frame held up at the start is not made up for.
            let mut bar = TabBar::default();
            let mut x = DampedSpring::new(0.0, GLIDE);
            x.set_target(400.0);
            bar.glides.insert(1, Glide { x, width: 200.0 });
            bar.glide(0.05, MotionPreference::Full);
            assert!(bar.glides[&1].x.value < 50.0);
            let mut bar = TabBar::default();
            let mut x = DampedSpring::new(0.0, GLIDE);
            x.set_target(400.0);
            bar.glides.insert(1, Glide { x, width: 200.0 });
            for k in 1..=(rate * 0.25) as usize {
                bar.glide(1.0 / rate, MotionPreference::Full);
                let t = k as f32 / rate;
                let left = |t: f32| 400.0 * (1.0 + 27.0 * t) * (-27.0 * t).exp();
                let ours = 400.0 - bar.glides[&1].x.value;
                assert!(ours < left((t - 0.006).max(0.0)) + 2.0 && ours > left(t + 0.006) - 2.0, "{rate} Hz at {t}: {ours} for {}", left(t));
            }
        }
    }

    #[test]
    fn closing_with_the_pointer_there_keeps_the_widths() {
        let mut bar = TabBar::default();
        let mut four = layout(4, 0, 1251);
        bar.settle(&mut four, &[1, 2, 3, 4], false);
        bar.keep = Some(bar.widths);
        let mut three = layout(3, 0, 1251);
        let rest = bar.settle(&mut three, &[1, 3, 4], true);
        assert_eq!(rest[1].x, four.tabs[1].x, "the next goes where the closed one was");
        assert_eq!(rest[1].width, four.tabs[1].width);
        assert_eq!(three.track.unwrap().right(), four.track.unwrap().right(), "the bar ends with its last tab");
        run(&mut bar, 1.0);
        bar.settle(&mut three, &[1, 3, 4], true);
        assert_eq!(three.track.unwrap().right(), rest[2].right());
        bar.keep = None;
        bar.settle(&mut three, &[1, 3, 4], true);
        assert_eq!(three.track.unwrap().right(), 1243.0, "then all of it at once");
    }

    #[test]
    fn a_window_that_grows_carries_its_tabs() {
        let mut bar = TabBar::default();
        bar.settle(&mut layout(3, 0, 1251), &[1, 2, 3], false);
        let mut wide = layout(3, 0, 1500);
        let rest = bar.settle(&mut wide, &[1, 2, 3], true);
        assert_eq!(wide.tabs, rest);
        assert!(!bar.moving());
    }

    #[test]
    fn the_cross_comes_and_goes_and_then_asks_for_nothing() {
        let mut fade = Fade::gone(CROSS_FADE);
        assert!(!fade.moving());
        fade.aim(1.0);
        fade.step(0.125, MotionPreference::Full);
        assert!((fade.now() - 0.5).abs() < 0.01, "even at both ends: {}", fade.now());
        fade.aim(0.0);
        assert!((fade.now() - 0.5).abs() < 0.01, "back from where it was");
        fade.step(0.125, MotionPreference::Full);
        assert!(fade.now() < 0.12, "quicker at first: {}", fade.now());
        fade.step(0.2, MotionPreference::Full);
        assert!(!fade.moving() && fade.now() == 0.0);
        fade.aim(1.0);
        fade.step(0.001, MotionPreference::Reduced);
        assert_eq!(fade.now(), 1.0);
    }

    /// The bar's colours over the page colours it was photographed on.
    #[test]
    fn the_colours_are_safaris() {
        let near = |ours: u32, theirs: u32, most: i32, what: &str| {
            for shift in [16, 8, 0] {
                let (a, b) = (((ours >> shift) & 255) as i32, ((theirs >> shift) & 255) as i32);
                assert!((a - b).abs() <= most, "{what}: {:06x} for {theirs:06x}", ours & 0xFF_FFFF);
            }
        };
        for (bar, dark, track, front) in [
            (0xFF_E6E6E6, false, 0xD6D6D6, 0xF1F1F1),
            (0xFF_FFFFFF, false, 0xEEEEEE, 0xFAFAFA),
            (0xFF_1E1E1E, true, 0x2E2E2E, 0x4D4D4D),
            (0xFF_555555, true, 0x626262, 0x777777),
        ] {
            let look = Look::of(bar, dark, true);
            near(look.track, track, 1, "bar");
            near(look.front, front, 2, "front");
        }
        // Coloured pages go through the Mac's screen profile: nearer than this nothing would be.
        for (bar, dark, track, front) in [
            (0xFF_FFE9A0, false, 0xEDD994, 0xFFECAA),
            (0xFF_9FCFFC, false, 0x94C1EA, 0xC0E3FC),
            (0xFF_2F7E34, true, 0x358643, 0x47925E),
            (0xFF_2762C7, true, 0x3B66CB, 0x5B6ECD),
        ] {
            let look = Look::of(bar, dark, true);
            near(look.track, track, 11, "bar");
            near(look.front, front, 15, "front");
        }
    }
}

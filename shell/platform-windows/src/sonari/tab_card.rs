//! What floats over the page from the Separate layout's tab bar, as in Safari 26: the card with a
//! page's picture under the tab the pointer rests on, and a tab pulled off the bar, which turns
//! from a capsule into a small picture of its page.

use std::time::{Duration, Instant};

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::{lerp_premul, with_alpha};
use mako_ui::geom::RectF;
use mako_ui::motion::MotionPreference;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::IconBitmap;
use shell_core::sonari::{Tab, display_address, is_own_page};

use super::scene::Scene;
use super::tab_bar::{Fade, bezier};
use super::{SonariApp, tokens};

/// How long the pointer is still on a tab before its card shows, and before its page is asked for
/// a picture, so that it is there by then.
const REST: Duration = Duration::from_millis(650);
const ASK: Duration = Duration::from_millis(300);
/// How long the card takes to come and to go.
const CARD_FADE: f32 = 0.23;
/// Sizes in DIPs.
const CARD_W: f32 = 282.0;
const PICTURE_H: f32 = 106.0;
/// Over the first line of the title, the lines, and under the address.
const TEXT_TOP: f32 = 11.0;
const TEXT_LINE: f32 = 16.0;
const TEXT_FOOT: f32 = 9.0;
const TEXT_IN: f32 = 16.0;
const TITLE_LINES: usize = 3;
const CARD_RADIUS: f32 = 14.0;
/// From the address to what the tab takes of the memory, at the least.
const WEIGHT_GAP: f32 = 12.0;
const UNDER_BAR: f32 = 3.0;
const FROM_SIDE: f32 = 8.0;
/// The room round the card for its shadow.
const CARD_PAD: f32 = 30.0;

/// How long a tab off the bar takes to turn into its page's picture, in seconds.
pub(super) const LIFT: f32 = 0.3;
/// That picture's size, of the page's.
const LIFTED_SIZE: f32 = 0.09;

/// The card under the bar: the tab the pointer rests on, and the one whose card shows.
pub(super) struct Cards {
    rest: Option<(u64, Instant)>,
    asked: bool,
    open: Option<u64>,
    fade: Fade,
    /// What it shows changed, or how much of it shows.
    fresh: bool,
    dirty: bool,
    canvas: RectF,
    pixels: Vec<u32>,
    faded: Vec<u32>,
}

impl Default for Cards {
    fn default() -> Self {
        Self {
            rest: None,
            asked: false,
            open: None,
            fade: Fade::gone(CARD_FADE),
            fresh: false,
            dirty: false,
            canvas: RectF::default(),
            pixels: Vec::new(),
            faded: Vec::new(),
        }
    }
}

impl Cards {
    fn shows(&self) -> bool {
        self.open.is_some() && (self.fade.moving() || self.fade.now() > 0.0)
    }

    /// Whether a card is open and not on its way out.
    fn stays(&self) -> bool {
        self.open.is_some() && self.fade.target() > 0.0
    }

    /// The pointer moved on tab `over`, or on none. An open card goes to another tab at once; a
    /// closed one waits for the pointer to be still.
    pub(super) fn rest_on(&mut self, over: Option<u64>) {
        let Some(id) = over else {
            self.hide();
            return;
        };
        if self.stays() {
            if self.open != Some(id) {
                self.open = Some(id);
                (self.fresh, self.asked) = (true, false);
                self.rest = Some((id, Instant::now() - ASK));
            }
            return;
        }
        let same = self.rest.is_some_and(|(at, _)| at == id);
        self.asked &= same;
        self.rest = Some((id, Instant::now()));
    }

    /// The card goes, and none comes until the pointer moves on a tab again.
    pub(super) fn hide(&mut self) {
        self.rest = None;
        if self.open.is_some() {
            self.fade.aim(0.0);
        }
    }

    /// The tab whose card is there to stay.
    pub(super) fn shown(&self) -> Option<u64> {
        self.open.filter(|_| self.stays())
    }

    /// What the open card says changed.
    pub(super) fn changed(&mut self) {
        self.fresh |= self.open.is_some();
    }

    /// The picture of tab `id`'s page came.
    pub(super) fn picture_came(&mut self, id: u64) {
        self.fresh |= self.open == Some(id);
    }

    pub(super) fn moving(&self) -> bool {
        self.fresh || self.fade.moving() || self.rest.is_some() && !(self.asked && self.stays()) || self.open.is_some() && !self.shows()
    }

    /// Goes `dt` seconds on. Answers with the tab whose page's picture is wanted now.
    pub(super) fn step(&mut self, dt: f32, motion: MotionPreference) -> Option<u64> {
        let mut want = None;
        if let Some((id, since)) = self.rest {
            if !self.asked && since.elapsed() >= ASK {
                self.asked = true;
                want = Some(id);
            }
            if since.elapsed() >= REST && !self.stays() {
                self.open = Some(id);
                self.fresh = true;
                self.fade.aim(1.0);
            }
        }
        if self.fade.moving() {
            self.fade.step(dt, motion);
            self.dirty = true;
        }
        if self.open.is_some() && !self.shows() {
            self.open = None;
            self.dirty = true;
        }
        want
    }
}

/// Where the card goes: its panel, the layer round it, and the page's picture in it.
#[derive(Clone, Debug, PartialEq)]
struct Geom {
    panel: RectF,
    canvas: RectF,
    picture: Option<RectF>,
    text: RectF,
}

/// The card under `tab`, the bar ending at `below`, in a window `window_w` wide.
fn card_place(tab: RectF, below: f32, window_w: f32, s: f32, lines: usize, picture: bool) -> Geom {
    let edge = s.round().max(1.0);
    let w = (CARD_W * s).round();
    let side = FROM_SIDE * s;
    let x = (tab.center_x() - w * 0.5).min(window_w - w - side).max(side).round();
    let y = (below + UNDER_BAR * s).round();
    let shown = if picture { (PICTURE_H * s).round() } else { 0.0 };
    let line = (TEXT_LINE * s).round();
    let text = RectF::new(x + TEXT_IN * s, y + edge + shown + (TEXT_TOP * s).round(), w - TEXT_IN * 2.0 * s, line * (lines + 1) as f32);
    let bottom = text.bottom() + (TEXT_FOOT * s).round() + edge;
    let panel = RectF::new(x, y, w, bottom - y);
    let pad = (CARD_PAD * s).round();
    Geom {
        panel,
        // Over it lies the bar: its shadow falls there only as far as the gap between them.
        canvas: RectF::new(x - pad, y - (UNDER_BAR * s).round(), w + pad * 2.0, panel.height + pad + (UNDER_BAR * s).round()),
        picture: picture.then(|| RectF::new(x + edge, y + edge, w - edge * 2.0, shown)),
        text,
    }
}

/// `text` in as many lines of `wide` as it takes, `most` at the most; the last ends in "…" when
/// there is more.
fn wrap(text: &str, most: usize, wide: f32, mut measure: impl FnMut(&str) -> f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let longer = lines.last().map(|line| format!("{line} {word}"));
        match longer {
            // The last line takes the rest: drawn, it is cut where it ends.
            Some(longer) if lines.len() == most || measure(&longer) <= wide => {
                if let Some(line) = lines.last_mut() {
                    *line = longer;
                }
            }
            _ => lines.push(word.to_string()),
        }
    }
    lines
}

/// How far `(x, y)` is out of `rect` with round corners: arcs, as the card's are, and not the
/// longer curves of the window's capsules.
fn arcs(x: f32, y: f32, rect: RectF, radius: f32) -> f32 {
    let (qx, qy) = ((x - rect.center_x()).abs() - rect.width * 0.5 + radius, (y - rect.center_y()).abs() - rect.height * 0.5 + radius);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

/// Draws `picture` over `room`, as wide as it and cut under it, its corners round as those of
/// `shape`: what they show stays as it was.
fn draw_page(canvas: &mut Canvas<'_>, picture: &IconBitmap, room: RectF, shape: RectF, radius: f32, opacity: f32) {
    let clip = ClipRect::from_rect_f(room).intersect(canvas.clip);
    if clip.is_empty() {
        return;
    }
    let (wide, stride) = ((clip.x1 - clip.x0) as usize, canvas.width);
    let at = |y: i32| y as usize * stride + clip.x0 as usize;
    let kept: Vec<Vec<u32>> = (clip.y0..clip.y1).map(|y| canvas.pixels[at(y)..at(y) + wide].to_vec()).collect();
    let tall = room.width * picture.height as f32 / picture.width.max(1) as f32;
    canvas.with_clip(clip).blit_bitmap(picture, RectF::new(room.x, room.y, room.width, tall.max(room.height)), opacity);
    if radius <= 0.0 {
        return;
    }
    for (y, old) in (clip.y0..).zip(&kept) {
        for (k, &was) in old.iter().enumerate() {
            let x = (clip.x0 + k as i32) as f32 + 0.5;
            let out = (arcs(x, y as f32 + 0.5, shape, radius) + 0.5).clamp(0.0, 1.0);
            if out > 0.0 {
                let index = at(y) + k;
                canvas.pixels[index] = lerp_premul(canvas.pixels[index], was, out);
            }
        }
    }
}

/// What a tab pulled off the bar looks like, `t` of the way from its capsule to its page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lifted {
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub t: f32,
    /// What holds it in every step, so that what carries it over the screen stays the same.
    pub room: (f32, f32),
}

fn lifted_look(tab_w: f32, page: (f32, f32), seconds: f32, s: f32) -> Lifted {
    let t = bezier(0.42, 0.0, 0.58, 1.0, seconds / LIFT);
    let between = |a: f32, b: f32| (a + (b - a) * t).round();
    let from = 28.0 * s;
    let to = ((page.0 * LIFTED_SIZE).max(24.0 * s), (page.1 * LIFTED_SIZE).max(18.0 * s));
    Lifted {
        width: between(tab_w, to.0),
        height: between(from, to.1),
        radius: from * 0.5 * (1.0 - t),
        t,
        room: (tab_w.max(to.0).ceil(), from.max(to.1).ceil()),
    }
}

impl Scene {
    /// The card into `pixels`, `geom.canvas` big.
    #[allow(clippy::too_many_arguments)]
    fn draw_tab_card(&mut self, pixels: &mut [u32], geom: &Geom, title: &[String], (site, weight): (&str, &str), picture: Option<&IconBitmap>, palette: &Palette, dark: bool, s: f32) {
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, geom.canvas.width as usize, geom.canvas.height as usize);
        let shift = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
        let (panel, edge) = (shift(geom.panel), s.round().max(1.0));
        let radius = CARD_RADIUS * s;
        let deep = if dark { 2.0 } else { 1.0 };
        // What the shadow leaves clear, its corners fuller than the card's, stays under the card.
        let under = radius * 1.4;
        canvas.drop_shadow(panel, under, 26.0 * s, 4.0 * s, with_alpha(0xFF_000000, 0.115 * deep));
        canvas.drop_shadow(panel, under, 4.0 * s, 1.0 * s, with_alpha(0xFF_000000, 0.05 * deep));
        let round = |canvas: &mut Canvas<'_>, r: RectF, radius: f32, argb: u32| {
            canvas.fill_sdf(mako_ui::geom::inflate(r, 1.0), argb, |x, y| arcs(x, y, r, radius));
        };
        // The line round it lies over its shadow; the card itself is not clear.
        round(&mut canvas, panel, radius, if dark { super::night::dusk(0xFF_59595C) } else { 0xFF_A4A4A4 });
        let inner = mako_ui::geom::inflate(panel, -edge);
        round(&mut canvas, inner, radius - edge, if dark { super::night::dusk(0xFF_2A2A2C) } else { 0xFF_FFFFFF });
        if let (Some(room), Some(picture)) = (geom.picture.map(shift), picture) {
            draw_page(&mut canvas, picture, room, inner, radius - edge, 1.0);
        }
        let text = shift(geom.text);
        let line = (TEXT_LINE * s).round();
        let row = |n: usize| RectF::new(text.x, text.y + line * n as f32, text.width, line);
        for (n, words) in title.iter().enumerate() {
            self.text.draw_text_in_rect(&mut canvas, words, row(n), FontFace::Semibold, (Typography::BODY * s).round(), palette.primary);
        }
        let grey = with_alpha(if dark { 0xFF_FFFFFF } else { 0xFF_000000 }, 0.5);
        let small = (Typography::CAPTION * s).round();
        let last = row(title.len());
        // At the line's end, what the tab takes of the memory: the address leaves it room.
        let taken = if weight.is_empty() { 0.0 } else { self.text.measure_width(weight, FontFace::Regular, small).ceil() };
        if taken > 0.0 {
            self.text.draw_text_in_rect(&mut canvas, weight, RectF::new(last.right() - taken, last.y, taken + 2.0, last.height), FontFace::Regular, small, grey);
        }
        let room = if taken > 0.0 { (last.width - taken - WEIGHT_GAP * s).max(0.0) } else { last.width };
        self.text.draw_text_in_rect(&mut canvas, site, RectF { width: room, ..last }, FontFace::Regular, small, grey);
    }

    /// A tab off the bar into `pixels` (`w` by `h`), in the middle of `room`: its capsule with its icon and
    /// its name, giving way to its page.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_lifted(&mut self, pixels: &mut [u32], w: usize, h: usize, room: RectF, look: Lifted, label: &str, icon: Option<&IconBitmap>, picture: Option<&IconBitmap>, palette: &Palette, s: f32) {
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, w, h);
        let at = |all: f32, own: f32| ((all - own) * 0.5).round();
        let rect = RectF::new(room.x + at(room.width, look.width), room.y + at(room.height, look.height), look.width, look.height);
        canvas.draw_rounded_shadow(rect, look.radius, 5.0 * s, 0.0, with_alpha(0xFF_000000, 0.12 + 0.28 * look.t));
        let face = if palette.dark { super::night::dusk(0xFF_4D4D4D) } else { 0xFF_F7F7F7 };
        let shape = |x: f32, y: f32| arcs(x, y, rect, look.radius);
        canvas.fill_sdf(mako_ui::geom::inflate(rect, 1.0), face, shape);
        let mut inner = canvas.with_clip(ClipRect::from_rect_f(rect));
        if look.t < 1.0 {
            let side = (16.0 * s).round();
            let size = (Typography::BODY * s).round();
            let much = 1.0 - look.t;
            let room = (rect.width - 16.0 * s - side - 5.0 * s).max(0.0);
            let wide = self.text.measure_width(label, FontFace::Regular, size).min(room);
            let x = (rect.center_x() - (side + 5.0 * s + wide) * 0.5).round();
            if let Some(icon) = icon {
                inner.blit_bitmap(icon, RectF::new(x, (rect.center_y() - side * 0.5).round(), side, side), much);
            }
            let ink = with_alpha(if palette.dark { 0xFF_FFFFFF } else { 0xFF_000000 }, 0.85 * much);
            let text = RectF::new(x + side + 5.0 * s, rect.y, wide + 2.0, rect.height);
            self.text.draw_text_in_rect(&mut inner, label, text, FontFace::Regular, size, ink);
        }
        if let Some(picture) = picture.filter(|_| look.t > 0.0) {
            draw_page(&mut inner, picture, rect, rect, look.radius, look.t);
        }
    }
}

impl SonariApp {
    /// How the tab held off the bar looks now, with its picture; none in the other layouts.
    pub(super) fn lifted_now(&self) -> Option<Lifted> {
        let page = (self.layout.page.width, self.layout.page.height);
        self.separate().then(|| lifted_look(self.bar.lifted_w, page, self.bar.lifted, self.scale))
    }

    /// Puts the card on screen as it is now, or takes it away.
    pub(super) fn show_tab_card(&mut self) {
        let cards = &self.bar.cards;
        if !cards.fresh && !cards.dirty {
            return;
        }
        let place = cards.open.filter(|_| cards.shows()).and_then(|id| {
            let n = self.tabs.index_of(id)?;
            let tab = self.layout.tabs.get(n).filter(|r| r.width > 0.0)?;
            Some((id, *tab))
        });
        let Some((id, tab)) = place else {
            self.bar.cards = Cards { rest: self.bar.cards.rest, asked: self.bar.cards.asked, ..Default::default() };
            let animated = !self.reduced_motion();
            if let Some(layer) = self.card_layer.as_mut() {
                layer.hide();
                layer.set_animated(animated);
            }
            return;
        };
        if std::mem::take(&mut self.bar.cards.fresh) {
            self.draw_card_of(id, tab);
        }
        self.bar.cards.dirty = false;
        let cards = &mut self.bar.cards;
        let much = (cards.fade.now() * 256.0).round() as u32;
        let pixels = if much >= 256 {
            &cards.pixels
        } else {
            let pair = |two: u32| (((two & 0x00FF_00FF) * much) >> 8) & 0x00FF_00FF;
            cards.faded.clear();
            cards.faded.extend(cards.pixels.iter().map(|&p| pair(p) | (pair(p >> 8) << 8)));
            &cards.faded
        };
        if let Some(layer) = self.card_layer.as_mut() {
            let c = cards.canvas;
            // It fades here, in Safari's own time.
            layer.set_animated(false);
            let _ = layer.show_panel(c.x as i32, c.y as i32, c.width as u32, c.height as u32, pixels, None);
        }
    }

    fn draw_card_of(&mut self, id: u64, at: RectF) {
        let s = self.scale;
        let Some(tab): Option<Tab> = self.tabs.get(id).cloned() else {
            return;
        };
        let picture = self.previews.get(&id).filter(|p| p.width > 0 && !is_own_page(&tab.url));
        let label = tab.label(self.strings().new_tab);
        let size = (Typography::BODY * s).round();
        let text = &mut self.scene.text;
        let title = wrap(&label, TITLE_LINES, (CARD_W - TEXT_IN * 2.0) * s, |words| text.measure_width(words, FontFace::Semibold, size));
        let geom = card_place(at, at.bottom(), self.layout.width, s, title.len(), picture.is_some());
        let dark = self.dark();
        let palette = tokens(&self.appearance, dark);
        let site = if is_own_page(&tab.url) { String::new() } else { display_address(&tab.url) };
        let weight = self.weights.said(id, self.strings()).filter(|_| !site.is_empty()).unwrap_or_default();
        let cards = &mut self.bar.cards;
        cards.pixels.resize((geom.canvas.width * geom.canvas.height) as usize, 0);
        cards.canvas = geom.canvas;
        self.scene.draw_tab_card(&mut cards.pixels, &geom, &title, (&site, &weight), picture, &palette, dark, s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_is_safaris_size_under_its_tab_and_in_the_window() {
        let tab = RectF::new(500.0, 52.0, 200.0, 32.0);
        let g = card_place(tab, 84.0, 1251.0, 1.0, 1, true);
        assert_eq!((g.panel.width, g.panel.height), (282.0, 160.0));
        assert_eq!((g.panel.x, g.panel.y), (459.0, 87.0), "centred, 3 under the bar");
        assert_eq!(g.picture.unwrap(), RectF::new(460.0, 88.0, 280.0, 106.0));
        assert_eq!(g.text.y + 8.0, g.panel.y + 126.0, "the title's middle");
        assert_eq!(card_place(tab, 84.0, 1251.0, 1.0, 3, true).panel.height, 192.0, "a long title");
        let last = card_place(RectF::new(1100.0, 52.0, 143.0, 32.0), 84.0, 1251.0, 1.0, 1, true);
        assert_eq!(last.panel.right(), 1243.0);
        assert_eq!(card_place(RectF::new(8.0, 52.0, 32.0, 32.0), 84.0, 1251.0, 1.0, 1, false).panel.x, 8.0);
        for s in [1.5, 2.0] {
            let g = card_place(RectF::new(500.0, 78.0, 300.0, 48.0), 126.0, 2000.0, s, 2, true);
            assert!(g.canvas.x < g.panel.x && g.canvas.bottom() > g.panel.bottom());
            assert!(g.text.bottom() < g.panel.bottom());
        }
    }

    #[test]
    fn a_long_title_wraps_and_its_last_line_takes_the_rest() {
        let measure = |t: &str| t.chars().count() as f32;
        assert_eq!(wrap("um dois tres quatro", 3, 8.0, measure), ["um dois", "tres", "quatro"]);
        assert_eq!(wrap("um dois tres quatro cinco seis", 3, 8.0, measure), ["um dois", "tres", "quatro cinco seis"]);
        assert!(wrap("", 3, 8.0, measure).is_empty());
    }

    #[test]
    fn the_card_waits_for_a_still_pointer_then_follows_it_and_goes() {
        let full = MotionPreference::Full;
        let mut c = Cards::default();
        assert!(!c.moving());
        c.rest_on(Some(7));
        assert!(c.moving() && !c.shows(), "waiting");
        c.rest = Some((7, Instant::now() - ASK));
        assert_eq!(c.step(0.01, full), Some(7), "its picture is asked for first");
        assert_eq!(c.step(0.01, full), None, "once");
        assert_eq!(c.open, None);
        c.rest = Some((7, Instant::now() - REST));
        c.step(0.01, full);
        assert_eq!(c.open, Some(7));
        for _ in 0..40 {
            c.step(0.01, full);
        }
        c.fresh = false;
        assert!(c.fade.now() == 1.0 && !c.moving(), "there, and still");
        c.rest_on(Some(8));
        assert!(c.open == Some(8) && c.fresh && c.fade.now() == 1.0, "another tab's at once");
        c.fresh = false;
        c.step(0.01, full);
        c.hide();
        assert!(c.moving() && c.shows(), "fading");
        for _ in 0..40 {
            c.step(0.01, full);
        }
        assert!(c.open.is_none() && !c.moving());
    }

    /// The card and a tab on its way off the bar, light and dark:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_tab_card_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_tab_card_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        // A page: a red heading over white, with lines of grey.
        let (pw, ph) = (560usize, 254usize);
        let page: Vec<u32> = (0..pw * ph).map(|i| if i / pw < 40 { 0xFF_C83431 } else if (i / pw) % 20 < 8 && i % pw > 30 && i % pw < 400 { 0xFF_808080 } else { 0xFF_FFFFFF }).collect();
        let page = IconBitmap::new(pw as u32, ph as u32, page);
        for (name, dark) in [("light", false), ("dark", true)] {
            for s in [1.0f32, 1.5, 2.0] {
                let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
                let (w, h) = ((1000.0 * s) as usize, (340.0 * s) as usize);
                let mut sheet = vec![if dark { 0xFF_1E1E1Eu32 } else { 0xFF_FFFFFF }; w * h];
                let mut put = |px: &[u32], c: RectF| {
                    let icon = IconBitmap::new(c.width as u32, c.height as u32, px.to_vec());
                    Canvas::new(&mut sheet, w, h).blit_bitmap(&icon, c, 1.0);
                };
                for (n, (title, picture)) in [("Exemplo", true), ("Um título muito comprido que não cabe em aba nenhuma de jeito nenhum", true), ("Exemplo", false)].into_iter().enumerate() {
                    let size = (Typography::BODY * s).round();
                    let lines = wrap(title, TITLE_LINES, 250.0 * s, |t| scene.text.measure_width(t, FontFace::Semibold, size));
                    let at = RectF::new((20.0 + 320.0 * n as f32) * s, 0.0, 282.0 * s, 0.0);
                    let geom = card_place(at, 0.0, w as f32, s, lines.len(), picture);
                    let mut px = vec![0u32; (geom.canvas.width * geom.canvas.height) as usize];
                    scene.draw_tab_card(&mut px, &geom, &lines, ("example.com", "312 MB"), picture.then_some(&page), &palette, dark, s);
                    put(&px, geom.canvas);
                }
                for n in 0..4 {
                    let look = lifted_look(192.0 * s, (1251.0 * s, 565.0 * s), LIFT * n as f32 / 3.0, s);
                    let pad = (24.0 * s).round();
                    let (cw, ch) = ((look.room.0 + pad * 2.0) as usize, (look.room.1 + pad * 2.0) as usize);
                    let mut px = vec![0u32; cw * ch];
                    let rect = RectF::new(pad, pad, look.room.0, look.room.1);
                    scene.draw_lifted(&mut px, cw, ch, rect, look, "Exemplo", None, Some(&page), &palette, s);
                    put(&px, RectF::new((20.0 + 240.0 * n as f32) * s, h as f32 - ch as f32, cw as f32, ch as f32));
                }
                let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                std::fs::write(dir.join(format!("sonari-tab-card-{name}-{s}x.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
            }
        }
    }

    #[test]
    fn a_tab_off_the_bar_becomes_a_small_picture_of_its_page() {
        let page = (1251.0, 565.0);
        let start = lifted_look(192.0, page, 0.0, 1.0);
        assert_eq!((start.width, start.height, start.radius), (192.0, 28.0, 14.0));
        let end = lifted_look(192.0, page, LIFT, 1.0);
        assert_eq!((end.width, end.height, end.radius), (113.0, 51.0, 0.0), "Safari's 113 by 51");
        let half = lifted_look(192.0, page, LIFT * 0.5, 1.0);
        assert!(start.room == end.room && half.room == end.room, "one room for all of it");
        assert!(half.width <= half.room.0 && half.height <= half.room.1);
    }
}

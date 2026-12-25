//! The Compact layout's tabs, as Safari 26's: one bar in the toolbar holds them all, and the one in
//! front, a wide capsule of light glass, is the Smart Search field.
//!
//! It is the Separate layout's bar (`tab_bar`) with places, sizes and a tab in front of its own,
//! read from Safari 26.6 in the same way. Its tabs glide by their middles: one that comes to the
//! front widens at once around where it was.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::{mix_rgb, with_alpha};
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::icons::{ToolbarIconKind, blit_toolbar_icon};
use mako_ui::sdf::rounded_rect_sdf;
use mako_ui::text::FontFace;
use mako_ui::tokens::ThemeTokens as Palette;
use shell_core::sonari::settings::TabLayout;
use shell_core::sonari::{OwnPage, Tab, display_address, is_own_page, is_secure, own_page};

use super::SonariApp;
use super::layout::{Hit, Layout};
use super::marks;
use super::reader_ui::Mark;
use super::scene::{Scene, View, field_style, placeholder};
use super::translate_ui;
use super::tab_bar::{Ask, Look, PLATE, Row, Widths, bezier, front_capsule, name, pill, square};

/// Sizes in DIPs. From a tab's share of the bar to the capsule in it.
pub(super) const INSET: f32 = 3.0;
/// The lines between tabs.
pub(super) const LINE_H: f32 = 20.0;
/// From a capsule's start to the middle of its ×.
pub(super) const CROSS_IN: f32 = 15.0;
/// The tab in front, once they do not all fit as wide as they may be; and the others' least width,
/// past which the bar scrolls.
const FRONT: f32 = 280.0;
const LEAST: f32 = 32.0;
/// A pinned tab, its icon alone.
const PINNED: f32 = 40.0;
/// From the end of the capsule in front to the middles of the page menu, Reload and the speaker.
const MENU_IN: f32 = 16.5;
const RELOAD_IN: f32 = 38.7;
const SPEAKER_IN: f32 = 60.9;
/// How much nearer to the start they all are with the × at the end.
const PAST_CROSS: f32 = 22.2;
const BUTTON: f32 = 22.0;
/// From the capsule's start to what is typed in it.
const TYPED_AT: f32 = 28.0;
/// A field draws its words this many points in, whatever the scale.
const FIELD_PAD: f32 = 4.0;
/// Safari's line of text stands this much off the bar's middle.
pub(super) const TEXT_UP: f32 = -0.4;
/// How tall the band behind selected words is.
const SELECTED_H: f32 = 16.0;
/// From an icon's plate to the words after it.
pub(super) const ICON_GAP: f32 = 4.0;
/// How far past the bar's end a new tab sets off from.
pub(super) const NEW_FROM: f32 = 120.0;
/// How long what is on a tab that comes to the front takes to show, from its middle out, in seconds.
pub(super) const OPENS: f32 = 0.12;

/// What the field on the tab in front has besides its words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Has {
    /// Back or Forward go somewhere: their buttons are there only then.
    pub steps: bool,
    pub menu: bool,
    pub reload: bool,
    pub speaker: bool,
}

impl Default for Has {
    fn default() -> Self {
        Self { steps: true, menu: true, reload: true, speaker: false }
    }
}

/// The widths of `plain` tabs and, when there is one, the tab in front, in `free`, `most` at most.
fn share(free: f32, plain: usize, front: bool, most: f32, s: f32) -> Widths {
    let line = s.round().max(1.0);
    let (least, wide) = ((LEAST * s).round(), (FRONT * s).round());
    let count = (plain + usize::from(front)).max(1) as f32;
    let even = ((free - line * (count - 1.0)) / count).floor();
    if plain == 0 || !front || even >= wide {
        let each = even.min(most).max(least);
        return Widths { front: each, other: each };
    }
    let other = ((free - wide) / plain as f32).floor() - line;
    Widths { front: wide.min(free), other: other.clamp(least, most) }
}

/// Where the tabs go in `room`, the toolbar's between its buttons, in a window whose middle is at
/// `middle`: around it, as far as the buttons let them.
pub(super) fn place(ask: &Ask, room: RectF, middle: f32, s: f32) -> Row {
    let line = s.round().max(1.0);
    let pinned = ask.pinned.min(ask.tabs);
    let there = |n: usize| ask.out != Some(n);
    let front = Some(ask.front).filter(|&n| n < ask.tabs && there(n));
    let pins = (0..pinned).filter(|&n| there(n) && Some(n) != front).count();
    let plain = (pinned..ask.tabs).filter(|&n| there(n) && Some(n) != front).count();
    let pin = (PINNED * s).round();
    let free = (room.width - pins as f32 * (pin + line)).max(0.0);
    // No wider than a third of what is as wide on both sides of the middle.
    let even_sides = (middle - room.x).min(room.right() - middle).max(0.0) * 2.0;
    let most = ((even_sides / 3.0 + 0.01).floor() - line).max((FRONT * s).round());
    let widths = ask.keep.unwrap_or_else(|| share(free, plain, front.is_some(), most, s));
    let wide = |n: usize| match n {
        _ if !there(n) => 0.0,
        _ if Some(n) == front => widths.front,
        _ if n < pinned => pin,
        _ => widths.other,
    };
    let count = (0..ask.tabs).filter(|&n| there(n)).count();
    let total = (0..ask.tabs).map(wide).sum::<f32>() + line * count.saturating_sub(1) as f32;
    let scrolls = total > room.width + 0.5;
    let most = if scrolls { total - room.width } else { 0.0 };
    let from = (middle - total * 0.5).min(room.right() - total).max(room.x).floor();
    let track = RectF::new(from, room.y, total.min(room.width), room.height);
    let mut at = from - ask.scroll.clamp(0.0, most).round();
    let mut tabs = Vec::with_capacity(ask.tabs);
    for n in 0..ask.tabs {
        tabs.push(RectF::new(at, room.y, wide(n), room.height));
        if there(n) {
            at += wide(n) + line;
        }
    }
    // The one in front never scrolls away: it waits at the bar's end.
    if let Some(n) = front.filter(|_| scrolls) {
        tabs[n].x = tabs[n].x.clamp(track.x, (track.right() - tabs[n].width).max(track.x));
    }
    Row { track, tabs, widths, most }
}

/// How far what is on the tab in front has opened, `t` seconds after it came there.
fn opened(t: f32) -> f32 {
    bezier(0.0, 0.0, 0.58, 1.0, t / OPENS)
}

/// The host alone, as Safari shows it there: without its port.
fn host_alone(shown: &str) -> &str {
    match shown.rsplit_once(':') {
        Some((host, port)) if !host.is_empty() && !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => host,
        _ => shown,
    }
}

/// Whether `url` is of this very computer, which nothing on the way can listen to.
fn is_here(url: &str) -> bool {
    let shown = display_address(url);
    let host = host_alone(&shown);
    host.eq_ignore_ascii_case("localhost") || host == "[::1]" || host.starts_with("127.") && host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
}

impl Layout {
    /// The bar's row: under the toolbar, or in it.
    pub(super) fn bar_row(&self) -> Option<RectF> {
        self.tab_strip.or(self.compact_row)
    }

    /// The room the Compact layout's bar has, for a toolbar whose Back and Forward are there or not.
    pub(super) fn compact_has(&mut self, has: Has) {
        self.has = has;
        if !has.steps
            && let Some(row) = self.compact_row.as_mut()
        {
            // The shield, when there is one, and the bar take the place of the two arrows, right
            // after the sidebar's button or the group's name.
            let before = self.start.right();
            let gone = self.nav_group.x - before + self.nav_group.width;
            (row.x, row.width) = (row.x - gone, row.width + gone);
            for button in [&mut self.privacy, &mut self.home].into_iter().flatten() {
                button.x -= gone;
            }
            let none = RectF::new(before, self.nav_group.y, 0.0, self.nav_group.height);
            (self.nav_group, self.back, self.forward) = (none, none, none);
        }
    }

    /// Puts the Smart Search field on the tab in front, wherever it is now.
    pub(super) fn field_on_front(&mut self) {
        let s = self.scale;
        let Some(&tab) = self.tabs.get(self.front) else {
            return;
        };
        let field = front_shape(tab, s);
        let cy = field.center_y();
        let past = self.past_cross();
        let at = |on: bool, from_end: f32| if on { square(field.right() - (from_end + past) * s, cy, BUTTON * s) } else { RectF::new(field.right(), cy, 0.0, 0.0) };
        self.address = field;
        self.page_menu = at(self.has.menu, MENU_IN);
        self.reload = at(self.has.reload, RELOAD_IN);
        let x = field.x + TYPED_AT * s - FIELD_PAD;
        let end = match self.has {
            Has { speaker: true, .. } => field.right() - (SPEAKER_IN + past + BUTTON * 0.5) * s,
            Has { reload: true, .. } => self.reload.x,
            Has { menu: true, .. } => self.page_menu.x,
            _ if self.close_right => field.right() - (CROSS_IN + BUTTON * 0.5) * s,
            _ => field.right() - 8.0 * s,
        };
        self.address_text = RectF::new(x, field.y, (end - 2.0 * s - x).max(4.0), field.height);
    }

    /// The part of the tab in front at `(x, y)`, over whatever its capsule passes.
    pub(super) fn field_tab_at(&self, x: f32, y: f32, audio: &[bool]) -> Option<Hit> {
        let front = self.front;
        self.tabs.get(front).filter(|r| self.mode == TabLayout::Compact && r.contains(x, y))?;
        let on = |r: Option<RectF>| r.is_some_and(|r| r.contains(x, y));
        Some(match () {
            () if on(self.tab_close(front)) => Hit::TabClose(front),
            () if audio.get(front).copied().unwrap_or(false) && on(self.tab_audio(front)) => Hit::TabAudio(front),
            () if self.page_menu.contains(x, y) => Hit::PageMenu,
            () if self.reload.contains(x, y) => Hit::Reload,
            () => Hit::Address,
        })
    }

    /// Where the speaker of the tab in front goes, before Reload.
    pub(super) fn field_speaker(&self) -> f32 {
        self.address.right() - (SPEAKER_IN + self.past_cross()) * self.scale
    }

    /// The room the × takes at the field's end, when it is there.
    fn past_cross(&self) -> f32 {
        if self.close_right { PAST_CROSS } else { 0.0 }
    }

    /// The tab `hit` is a part of: in Compact, the field's are the one in front's.
    pub(super) fn tab_of(&self, hit: Option<Hit>) -> Option<usize> {
        match hit? {
            Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n) => Some(n),
            Hit::Address | Hit::PageMenu | Hit::Reload if self.mode == TabLayout::Compact => Some(self.front),
            _ => None,
        }
    }
}

/// The capsule of the tab in front, in its share of the bar.
fn front_shape(share: RectF, s: f32) -> RectF {
    let inset = (INSET * s).round();
    RectF::new(share.x + inset, share.y + inset, (share.width - inset * 2.0).max(0.0), share.height - inset * 2.0)
}

/// What lies under a piece of glass, blurred.
struct Under {
    x: i32,
    y: i32,
    w: usize,
    h: usize,
    /// Red, green and blue of each point.
    points: Vec<[f32; 3]>,
}

impl Under {
    fn of(canvas: &Canvas<'_>, rect: RectF, s: f32) -> Option<Self> {
        let area = ClipRect::from_rect_f(rect).intersect(canvas.clip).intersect(ClipRect {
            x0: 0,
            y0: 0,
            x1: canvas.width as i32,
            y1: canvas.height as i32,
        });
        let (w, h) = ((area.x1 - area.x0).max(0) as usize, (area.y1 - area.y0).max(0) as usize);
        if w == 0 || h == 0 {
            return None;
        }
        let mut points = Vec::with_capacity(w * h);
        for y in area.y0..area.y1 {
            let row = y as usize * canvas.width;
            points.extend(canvas.pixels[row + area.x0 as usize..row + area.x1 as usize].iter().map(|&p| [16, 8, 0].map(|at| (p >> at & 255) as f32)));
        }
        // Two passes of a box each way: near enough a Gaussian for something that small and quick.
        let reach = (2.0 * s).round().max(1.0) as usize;
        for _ in 0..2 {
            points = smooth(&points, h, w, 1, w, reach);
            points = smooth(&points, w, h, w, 1, reach);
        }
        Some(Self { x: area.x0, y: area.y0, w, h, points })
    }

    /// Lays it under the glass `shape`, whose face over the toolbar's own colour `bar` is drawn
    /// there already: where something else is, it shows through by `much`.
    fn show_through(&self, canvas: &mut Canvas<'_>, shape: RectF, bar: u32, much: f32, s: f32) {
        let bar = [16, 8, 0].map(|at| (bar >> at & 255) as f32);
        for (n, point) in self.points.iter().enumerate() {
            let (x, y) = (self.x + (n % self.w) as i32, self.y + (n / self.w) as i32);
            let inside = (-rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, shape, shape.height * 0.5).0 - s.round().max(1.0)).clamp(0.0, 1.0);
            if inside <= 0.0 {
                continue;
            }
            let at = y as usize * canvas.width + x as usize;
            let face = canvas.pixels[at];
            let mut out = 0xFF00_0000;
            for (n, shift) in [16, 8, 0].into_iter().enumerate() {
                let value = (face >> shift & 255) as f32 + (point[n] - bar[n]) * much * inside;
                out |= (value.round().clamp(0.0, 255.0) as u32) << shift;
            }
            canvas.pixels[at] = out;
        }
        debug_assert_eq!(self.points.len(), self.w * self.h);
    }
}

/// `points` averaged over `reach` to each side along `lines` lines of `len` points, `step` apart in
/// a line and `next` from one line to the next.
fn smooth(points: &[[f32; 3]], lines: usize, len: usize, step: usize, next: usize, reach: usize) -> Vec<[f32; 3]> {
    let mut out = vec![[0.0; 3]; points.len()];
    for line in 0..lines {
        for n in 0..len {
            let (from, to) = (n.saturating_sub(reach), (n + reach).min(len - 1));
            let mut sum = [0.0f32; 3];
            for k in from..=to {
                let p = points[line * next + k * step];
                (0..3).for_each(|c| sum[c] += p[c]);
            }
            out[line * next + n * step] = sum.map(|v| v / (to - from + 1) as f32);
        }
    }
    out
}

/// The × on its disc: the tab shows through its arms.
pub(super) fn closer(canvas: &mut Canvas<'_>, cx: f32, cy: f32, argb: u32, s: f32) {
    let r = 6.0 * s;
    let (arm, half) = (2.05 * s, 0.6 * s);
    canvas.fill_sdf(RectF::new(cx - r - 1.0, cy - r - 1.0, r * 2.0 + 2.0, r * 2.0 + 2.0), argb, |px, py| {
        let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
        let along = ((dx + dy) * 0.5).min(arm);
        let arms = ((dx - along).powi(2) + (dy - along).powi(2)).sqrt() - half;
        ((dx * dx + dy * dy).sqrt() - r).max(-arms)
    });
}

/// The page menu: a page over two lines of words.
fn page_mark(canvas: &mut Canvas<'_>, cx: f32, cy: f32, argb: u32, s: f32) {
    let left = cx - 5.6 * s;
    let (page, thick) = (RectF::new(left, cy - 6.6 * s, 11.5 * s, 7.1 * s), 1.05 * s);
    canvas.fill_sdf(RectF::new(page.x - 1.0, page.y - 1.0, page.width + 2.0, page.height + 2.0), argb, |x, y| {
        let d = rounded_rect_sdf(x, y, page, 2.0 * s).0;
        d.max(-d - thick)
    });
    for (y, wide) in [(2.7, 11.5), (6.0, 8.7)] {
        canvas.fill_rounded_rect(RectF::new(left, cy + y * s, wide * s, thick), thick * 0.5, argb);
    }
}

impl Scene {
    /// The tab in front, its share of the bar at `share` now: the Smart Search field.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_field_tab(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, look: &Look, bar: u32, tab: &Tab, share: RectF, over: bool) {
        let s = layout.scale;
        let track = layout.track.unwrap_or(share);
        let shape = front_shape(share, s);
        let real = !is_own_page(&tab.url);
        let past = shape.x < track.x || shape.right() > track.right();
        let under = past.then(|| Under::of(canvas, shape, s)).flatten();
        let mut look = *look;
        look.field = true;
        if view.field_focused && real {
            // Safari's ring, all the way to the bar's edge, round an address being typed over.
            let blue = if look.dark { 0xFF_2BA7FD } else { 0xFF_0067F4 };
            let ring = mix_rgb(look.track & 0x00FF_FFFF, blue & 0x00FF_FFFF, 0.5) | 0xFF00_0000;
            pill(canvas, share, ring);
            look.ringed(ring);
        }
        front_capsule(canvas, shape, &look, s);
        if over {
            pill(canvas, shape, look.over_front);
        }
        if let Some(under) = under {
            under.show_through(canvas, shape, bar, if look.dark { 0.75 } else { 0.3 }, s);
        }
        // What is on it stays in the bar, and opens from the middle as the tab comes to the front.
        let half = shape.width * 0.5 * opened(view.bar.open);
        let (from, to) = ((shape.center_x() - half).max(track.x), (shape.center_x() + half).min(track.right()));
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(RectF::new(from, shape.y, (to - from).max(0.0), shape.height)));
        self.field_words(&mut canvas, layout, view, palette, &look, tab, shape);
        self.field_buttons(&mut canvas, layout, view, palette, &look, tab, share, shape);
    }

    /// What the field says, or what is typed in it.
    #[allow(clippy::too_many_arguments)]
    fn field_words(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, look: &Look, tab: &Tab, shape: RectF) {
        let s = layout.scale;
        let cy = shape.center_y();
        let dx = shape.x - layout.address.x;
        let mut style = field_style(palette, s);
        style.text = look.ink;
        style.placeholder = with_alpha(look.ink | 0xFF00_0000, 0.5);
        if view.field.selection().is_some() {
            // No caret while words are selected.
            style.caret = 0;
        }
        (self.site_chip, self.star_chip, self.sound_chip, self.translate_chip) = (None, None, None, None);
        self.permit_chips.clear();
        let mut room = layout.address_text;
        room.x += dx;
        if view.field_focused {
            // The magnifier gives its place to the ×, when it comes there, while the pointer is on the tab.
            let cross = if layout.close_right { 0.0 } else { view.bar.crosses.get(&tab.id).copied().unwrap_or(0.0) };
            let from = shape.x.max(layout.track.map_or(shape.x, |t| t.x + INSET * s));
            blit_toolbar_icon(canvas, &mut self.icons, ToolbarIconKind::Search, (13.0 * s).round() as u32, from + CROSS_IN * s, cy, with_alpha(look.ink | 0xFF00_0000, 0.6 * (1.0 - cross)));
            // The field leaves 2 points over the band and 2 under it.
            let tall = (SELECTED_H * s).round() + 4.0;
            let line = RectF::new(room.x, (cy - tall * 0.5).round(), room.width, tall);
            self.draw_typing(canvas, view, line, cy, &style, s);
            return;
        }
        if view.notice.is_none() && tab.url.starts_with("http") {
            let end = room.right() + 2.0 * s;
            let ink = look.ink | 0xFF00_0000;
            let mut from = self.draw_permits(canvas, view, end, cy, ink, s);
            if view.translate != translate_ui::Mark::None && !view.add_extension {
                from = self.draw_translate(canvas, view, (from, cy), (ink, with_alpha(ink, if look.focused { 0.87 } else { 0.5 }), palette.blue), 1.0, s);
            }
            room.width = (from - 2.0 * s - room.x).max(0.0);
        }
        (room.x, room.width) = (room.x + FIELD_PAD, (room.width - FIELD_PAD).max(0.0));
        let (icon, words, color) = match (view.notice, own_page(&tab.url)) {
            (Some(notice), _) => (false, notice.to_string(), with_alpha(look.ink | 0xFF00_0000, 0.7)),
            (None, Some(OwnPage::NewTab)) => (false, placeholder(view).to_string(), style.placeholder),
            (None, Some(_)) => (true, name(tab, view.strings).into_owned(), look.ink),
            (None, None) if tab.url.is_empty() || is_own_page(&tab.url) => (false, placeholder(view).to_string(), style.placeholder),
            (None, None) => {
                let shown = if view.full_address { tab.url.clone() } else { host_alone(&display_address(&tab.url)).to_string() };
                let open = tab.url.starts_with("http") && !is_secure(&tab.url) && !is_here(&tab.url);
                (true, if open { format!("{} \u{2014} {shown}", view.strings.not_secure) } else { shown }, look.ink)
            }
        };
        let before = if icon && view.show_icons { (PLATE + ICON_GAP) * s } else { 0.0 };
        let wide = self.text.measure_width(&words, FontFace::Regular, style.size_px).min((room.width - before).max(0.0));
        let x = (shape.center_x() - (before + wide) * 0.5).clamp(room.x, (room.right() - before - wide).max(room.x)).round();
        if before > 0.0 {
            self.bar_icon(canvas, tab, view, palette, look, x + PLATE * 0.5 * s, cy, s);
        }
        let text = RectF::new(x + before, shape.y + TEXT_UP * s, wide + 2.0, shape.height);
        self.text.draw_text_in_rect(canvas, &words, text, FontFace::Regular, style.size_px, color);
    }

    /// The ×, the speaker, Reload, the page menu, and how far the page has come.
    #[allow(clippy::too_many_arguments)]
    fn field_buttons(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, look: &Look, tab: &Tab, share: RectF, shape: RectF) {
        let s = layout.scale;
        let dx = shape.x - layout.address.x;
        self.bar_extras(canvas, layout, view, look, layout.front, tab, share);
        let ink = look.ink | 0xFF00_0000;
        let much = if look.focused { 0.87 } else { 0.27 };
        let held = view.drag.is_some_and(|(n, _)| n == layout.front);
        let cross = if held { 0.0 } else { view.bar.crosses.get(&tab.id).copied().unwrap_or(0.0) };
        for (rect, hit, shown) in [(layout.page_menu, Hit::PageMenu, 1.0), (layout.reload, Hit::Reload, cross)] {
            if rect.width <= 0.0 || shown <= 0.004 {
                continue;
            }
            let (cx, cy) = (rect.center_x() + dx, rect.center_y());
            let motion = view.buttons.motion(hit);
            let (mut hover, press) = (motion.hover.clamp(0.0, 1.0), motion.press.clamp(0.0, 1.0));
            if hit == Hit::PageMenu && view.reader == Mark::Open {
                // The page is being read.
                hover = 1.0;
            }
            let glow = (hover * 0.10 + press * 0.06) * shown;
            if glow > 0.002 {
                canvas.fill_circle(cx, cy, rect.height * 0.5, with_alpha(ink, glow));
            }
            let ink = with_alpha(ink, much * shown);
            if hit == Hit::PageMenu {
                page_mark(canvas, cx, cy, ink, s);
            } else if tab.loading && view.reload_turn == 0.0 {
                self.fitted.draw(canvas, cup::XMARK, 10.0, cx, cy, ink, s);
            } else {
                marks::reload(canvas, cx, cy + 1.66 * s, s * (1.0 - 0.12 * press), view.reload_turn, ink);
            }
        }
        if view.add_extension {
            // An extension's page in the store: add it from here.
            let mut button = layout.add_button();
            button.x += dx;
            canvas.fill_rounded_rect(button, button.height * 0.5, palette.blue);
            let px = (mako_ui::tokens::Typography::FOOTNOTE * s).round();
            self.text.draw_text_centered(canvas, view.strings.ext_add, button, FontFace::Semibold, px, 0xFF_FFFFFF);
        }
        if let Some(done) = view.progress {
            let inset = (shape.height * 0.5 * 0.6).round();
            let thick = (2.0 * s).round().max(1.0);
            let wide = ((shape.width - inset * 2.0) * done.clamp(0.0, 1.0)).max(thick);
            canvas.fill_rounded_rect(RectF::new(shape.x + inset, shape.bottom() - thick - s, wide, thick), thick * 0.5, palette.blue);
        }
    }
}

impl SonariApp {
    pub(super) fn compact(&self) -> bool {
        self.layout.mode == TabLayout::Compact
    }

    /// The tabs are on Safari's bar, under the toolbar or in it.
    pub(super) fn on_bar(&self) -> bool {
        self.separate() || self.compact()
    }

    /// The whole address, selected, is seen from its start, the field being narrow.
    pub(super) fn select_address(&mut self) {
        self.field.select_all();
        if self.compact() {
            self.field.select_range(usize::MAX, 0);
        }
    }

    /// What the field on the tab in front has now.
    pub(super) fn field_has(&self) -> Has {
        let (back, forward) = self.can_step();
        let Some(tab) = self.tabs.active() else {
            return Has { steps: back || forward, ..Default::default() };
        };
        let own = is_own_page(&tab.url);
        Has {
            steps: back || forward,
            menu: !(own && self.field_focused),
            reload: !own,
            speaker: (tab.playing_audio || tab.muted) && !tab.pinned,
        }
    }

    /// Lays the bar out again when the field on the tab in front has something more, or less.
    pub(super) fn keep_field(&mut self) {
        if self.compact() && self.layout.compact_row.is_some() && self.layout.has != self.field_has() {
            // Tabs on their way go on: a new one's field is typed in as it comes.
            let animate = !self.reduced_motion();
            self.lay_out(animate);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Safari's window in the pictures the numbers come from: its toolbar's buttons end at 163 and
    /// start again at 1095.
    fn row(tabs: usize, pinned: usize, front: usize, s: f32) -> Row {
        let ask = Ask { tabs, pinned, front, ..Default::default() };
        place(&ask, RectF::new(171.0 * s, 8.0 * s, 914.0 * s, 36.0 * s), 625.5 * s, s)
    }

    #[test]
    fn up_to_three_tabs_are_a_third_each_around_the_windows_middle() {
        for (tabs, x, wide) in [(1, 474.0, 302.0), (2, 323.0, 605.0), (3, 171.0, 908.0)] {
            for front in 0..tabs {
                let row = row(tabs, 0, front, 1.0);
                assert_eq!((row.track.x, row.track.width), (x, wide), "Safari's bar of {tabs}");
                assert!(row.tabs.iter().all(|t| t.width == 302.0), "the one in front no wider");
                assert!(row.tabs.windows(2).all(|p| p[1].x - p[0].right() == 1.0));
            }
        }
        // Safari's capsule for a lone tab: 477 to 773.
        let field = front_shape(row(1, 0, 0, 1.0).tabs[0], 1.0);
        assert_eq!((field.x, field.right(), field.y, field.bottom()), (477.0, 773.0, 11.0, 41.0));
    }

    #[test]
    fn from_four_on_the_one_in_front_keeps_its_280_and_the_others_share_the_rest() {
        for (tabs, pitch) in [(4, 211.0), (5, 158.0), (11, 63.0)] {
            for front in [0, tabs / 2, tabs - 1] {
                let row = row(tabs, 0, front, 1.0);
                assert_eq!(row.track.x, 171.0);
                // What does not share out is left at the end: Safari's ends at 1081 with eleven.
                assert_eq!(row.track.right(), 171.0 + 280.0 + pitch * (tabs - 1) as f32);
                assert_eq!(row.tabs[front].width, 280.0);
                assert_eq!(row.widths.other + 1.0, pitch, "Safari's step with {tabs}");
                assert_eq!(row.most, 0.0);
            }
        }
        for s in [1.5f32, 2.0] {
            let row = row(5, 0, 2, s);
            assert_eq!(row.tabs[2].width, 280.0 * s);
            assert!((row.widths.other / s - 157.0).abs() <= 1.0, "{} at {s}", row.widths.other);
            assert!(row.tabs.iter().all(|t| t.x.fract() == 0.0 && t.width.fract() == 0.0), "whole points");
        }
    }

    #[test]
    fn pinned_tabs_are_their_icons_and_the_front_one_is_the_field_wherever_it_is() {
        let plain = row(5, 2, 3, 1.0);
        assert_eq!([plain.tabs[0].width, plain.tabs[1].width, plain.tabs[3].width], [40.0, 40.0, 280.0]);
        let front = row(5, 2, 0, 1.0);
        assert_eq!([front.tabs[0].width, front.tabs[1].width], [280.0, 40.0]);
        for row in [plain, front] {
            assert!(row.tabs.windows(2).all(|p| p[1].x - p[0].right() == 1.0));
            assert!(row.track.right() <= 1085.0);
        }
    }

    #[test]
    fn past_the_least_width_the_bar_scrolls_and_a_narrow_toolbar_keeps_the_field() {
        let many = row(40, 0, 39, 1.0);
        assert_eq!(many.widths.other, LEAST);
        assert!(many.most > 0.0);
        assert_eq!(many.track.width, 914.0);
        assert_eq!(many.tabs[39].right(), many.track.right(), "seen before its place is");
        let ask = Ask { tabs: 3, front: 1, ..Default::default() };
        let small = place(&ask, RectF::new(171.0, 8.0, 240.0, 36.0), 300.0, 1.0);
        assert!(small.tabs[1].width <= 240.0 && small.tabs[1].x >= 171.0 && small.tabs[1].right() <= 411.0);
        assert!(place(&ask, RectF::new(171.0, 8.0, 0.0, 36.0), 300.0, 1.0).tabs.iter().all(|t| t.width.is_finite()));
    }

    #[test]
    fn a_tab_taken_out_leaves_no_gap() {
        let ask = Ask { tabs: 5, front: 2, out: Some(2), ..Default::default() };
        let row = place(&ask, RectF::new(171.0, 8.0, 914.0, 36.0), 625.5, 1.0);
        assert_eq!(row.tabs[2].width, 0.0);
        assert_eq!(row.tabs[3].x, row.tabs[1].right() + 1.0);
        assert!(row.tabs[3].width == row.tabs[1].width);
    }

    #[test]
    fn the_field_says_the_host_alone_and_warns_of_open_pages() {
        assert_eq!(host_alone("127.0.0.1:8773"), "127.0.0.1");
        assert_eq!(host_alone("example.com"), "example.com");
        assert_eq!(host_alone("[::1]:80"), "[::1]");
        assert_eq!(host_alone("[::1]"), "[::1]", "an address's own colons are not a port's");
        for here in ["http://127.0.0.1:8773/t/1", "http://localhost/", "http://[::1]:3000/"] {
            assert!(is_here(here), "{here}");
        }
        for away in ["http://example.com/", "http://127.evil.com/", "http://localhost.evil.com/"] {
            assert!(!is_here(away), "{away}");
        }
    }

    #[test]
    fn what_is_on_the_front_tab_opens_in_twelve_hundredths_of_a_second() {
        // Safari's, in halves of the capsule: 34 of 137 points after 17 ms, 122 after 83.
        assert!((opened(0.017) - 34.0 / 137.0).abs() < 0.06, "{}", opened(0.017));
        assert!((opened(0.083) - 122.0 / 137.0).abs() < 0.04, "{}", opened(0.083));
        assert_eq!((opened(0.0), opened(OPENS), opened(5.0)), (0.0, 1.0, 1.0));
    }

    #[test]
    fn a_flat_ground_blurs_to_itself_and_shows_nothing_through() {
        let bar = 0xFF_22282B;
        let mut pixels = vec![bar; 80 * 40];
        let mut canvas = Canvas::new(&mut pixels, 80, 40);
        let shape = RectF::new(5.0, 5.0, 60.0, 30.0);
        let under = Under::of(&canvas, shape, 1.0).unwrap();
        assert!(under.points.iter().all(|p| (p[0] - 34.0).abs() < 0.01));
        canvas.fill_rect(shape, 0xFF_515657);
        under.show_through(&mut canvas, shape, bar, 0.75, 1.0);
        assert_eq!(canvas.pixels[20 * 80 + 30], 0xFF_515657);
        assert!(Under::of(&canvas, RectF::new(200.0, 0.0, 20.0, 20.0), 1.0).is_none(), "off the window");
    }
}

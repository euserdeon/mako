//! The Privacy Report, a sheet over the window as Safari's: the last 30 days in three cards, then
//! the websites by the trackers they contacted and the trackers by the websites they were met on,
//! each line opening to what it counts. Its places and colours are measured from Apple's own
//! picture of it.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use shell_core::SonariStrings;
use shell_core::i18n::format::format_percent;
use shell_core::i18n::{active_language, fill};
use shell_core::sonari::privacy::{Entry, Summary};

use super::night::dusk;
use super::privacy_panel::chevron;
use crate::comp_backdrop::Edge;

const WIDTH: f32 = 766.0;
const HEIGHT: f32 = 605.0;
/// The least room left around it in a small window.
const AROUND: f32 = 20.0;
const RADIUS: f32 = 28.0;
/// The bar with the title and the round button, under which the rest scrolls.
const BAR_H: f32 = 52.0;
const TITLE_Y: f32 = 27.0;
/// From the bar to the first words. Safari on the iPad leaves 40 more, for fingers.
const FIRST: f32 = 12.0;
/// From the sheet's edges to the cards, and from a card's edge to what is in it.
const MARGIN: f32 = 38.0;
const INSET: f32 = 17.0;
const GAP: f32 = 16.0;
const CARD_H: f32 = 64.0;
/// The corners at the outside of the group of cards, and those between them.
const ROUND: f32 = 20.0;
const TIGHT: f32 = 7.0;
const SEGMENT_H: f32 = 27.0;
const CAPTION_H: f32 = 30.0;
const ROW_H: f32 = 48.0;
const DETAIL_H: f32 = 26.0;
/// Under this width the two cards at the top stand one on the other.
const NARROW: f32 = 560.0;

const INTRO: f32 = 15.0;
const LABEL: f32 = 13.0;
const VALUE: f32 = 15.0;
const SITE: f32 = 14.0;
const CAPTION: f32 = 10.5;

/// The report as shown: read once when the sheet opens, and again when something changes it.
#[derive(Clone, Debug, Default)]
pub(super) struct Data {
    pub summary: Summary,
    pub sites: Vec<Entry>,
    pub trackers: Vec<Entry>,
    /// The site in front, when it contacted trackers.
    pub current: Option<Entry>,
}

/// A line that opens: whether it is the current website's own, and its name.
type Name = (bool, String);

/// The sheet while it is open.
#[derive(Clone, Debug, Default)]
pub(super) struct SheetState {
    pub data: Data,
    pub by_trackers: bool,
    /// The longer words under the first line.
    pub more: bool,
    /// The lines open or on their way: how far open each is, and where it goes.
    open: Vec<(Name, f32, bool)>,
    /// How far the choice of list has slid to the second.
    slid: f32,
    pub scroll: f32,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    /// What the keyboard is on.
    pub focus: Option<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Done,
    More,
    Websites,
    Trackers,
    /// The current website's line, and the lines of the list.
    Current,
    Line(usize),
}

impl SheetState {
    pub(super) fn new(data: Data) -> Self {
        Self { data, ..Self::default() }
    }

    pub(super) fn list(&self) -> &[Entry] {
        if self.by_trackers { &self.data.trackers } else { &self.data.sites }
    }

    /// The current website's own line shows over the list of websites alone.
    fn current(&self) -> Option<&Entry> {
        self.data.current.as_ref().filter(|_| !self.by_trackers)
    }

    fn name(&self, part: Part) -> Option<Name> {
        match part {
            Part::Current => self.current().map(|e| (true, e.name.clone())),
            Part::Line(n) => self.list().get(n).map(|e| (false, e.name.clone())),
            _ => None,
        }
    }

    fn opened(&self, name: &str, current: bool) -> f32 {
        self.open.iter().find(|((c, n), ..)| *c == current && n == name).map_or(0.0, |(_, now, _)| *now)
    }

    /// Opens or closes the line `part` is; at once when `still`.
    pub(super) fn toggle(&mut self, part: Part, still: bool) {
        let Some(name) = self.name(part) else {
            return;
        };
        match self.open.iter_mut().find(|(n, ..)| *n == name) {
            Some((_, now, to)) => {
                *to = !*to;
                if still {
                    *now = f32::from(u8::from(*to));
                }
            }
            None => self.open.push((name, if still { 1.0 } else { 0.0 }, true)),
        }
        self.open.retain(|(_, now, to)| *to || *now > 0.0);
    }

    /// Shows the list of trackers, or of websites: the choice slides there, unless `still`.
    pub(super) fn show(&mut self, by_trackers: bool, still: bool) {
        if self.by_trackers != by_trackers {
            self.by_trackers = by_trackers;
            if still {
                self.slid = f32::from(u8::from(by_trackers));
            }
            self.open.clear();
            self.scroll = 0.0;
        }
    }

    pub(super) fn moving(&self) -> bool {
        self.open.iter().any(|(_, now, to)| *now != f32::from(u8::from(*to)))
            || self.slid != f32::from(u8::from(self.by_trackers))
    }

    pub(super) fn step(&mut self, dt: f32) {
        let near = |now: &mut f32, to: bool, fast: f32| {
            let to = f32::from(u8::from(to));
            *now += (to - *now) * (1.0 - (-dt * fast).exp());
            if (to - *now).abs() < 0.004 {
                *now = to;
            }
        };
        for (_, now, to) in &mut self.open {
            near(now, *to, 18.0);
        }
        near(&mut self.slid, self.by_trackers, 20.0);
        self.open.retain(|(_, now, to)| *to || *now > 0.0);
    }

    /// The parts the Tab key goes through, in the order shown.
    fn stops(&self) -> Vec<Part> {
        let mut stops = vec![Part::Done, Part::More, Part::Websites, Part::Trackers];
        stops.extend(self.current().map(|_| Part::Current));
        stops.extend((0..self.list().len()).map(Part::Line));
        stops
    }

    /// Moves the keyboard to the next part, or the one before.
    pub(super) fn cycle(&mut self, back: bool) {
        let stops = self.stops();
        let count = stops.len();
        let at = self.focus.and_then(|f| stops.iter().position(|s| *s == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(n), false) => (n + 1) % count,
            (Some(n), true) => (n + count - 1) % count,
        };
        self.focus = Some(stops[next]);
    }
}

/// Something in the scrolling part.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    Caption(&'static str),
    /// A site or a tracker, what it counts, how far open it is.
    Row { part: Part, name: String, count: usize, open: f32 },
    /// One of the names a line opened to.
    Detail(String),
    Empty,
}

/// Where the parts are, all in the layer (which covers the window).
#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    pub sheet: RectF,
    /// What scrolls shows only here.
    view: RectF,
    done: RectF,
    title: RectF,
    intro: Vec<(String, RectF)>,
    more: RectF,
    words: Vec<(String, RectF)>,
    days: RectF,
    cards: [RectF; 3],
    narrow: bool,
    card: RectF,
    segments: RectF,
    items: Vec<(Item, RectF)>,
    pub most_scroll: f32,
}

impl Geom {
    pub(super) fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        if self.done.contains(x, y) {
            return Some(Part::Done);
        }
        if !self.view.contains(x, y) {
            return None;
        }
        if self.more.contains(x, y) {
            return Some(Part::More);
        }
        if self.segments.contains(x, y) {
            return Some(if x < self.segments.center_x() { Part::Websites } else { Part::Trackers });
        }
        self.items.iter().find_map(|(item, rect)| match item {
            Item::Row { part, .. } if rect.contains(x, y) => Some(*part),
            _ => None,
        })
    }

    fn rect_of(&self, part: Part) -> Option<RectF> {
        let half = self.segments.width * 0.5;
        match part {
            Part::Done => Some(self.done),
            Part::More => Some(self.more),
            Part::Websites => Some(RectF::new(self.segments.x, self.segments.y, half, self.segments.height)),
            Part::Trackers => Some(RectF::new(self.segments.x + half, self.segments.y, half, self.segments.height)),
            Part::Current | Part::Line(_) => self
                .items
                .iter()
                .find(|(item, _)| matches!(item, Item::Row { part: p, .. } if *p == part))
                .map(|(_, rect)| *rect),
        }
    }

    /// The scroll that brings `part` whole into view, from `scroll` now.
    pub(super) fn reveal(&self, part: Part, scroll: f32) -> f32 {
        let Some(rect) = self.rect_of(part).filter(|_| part != Part::Done) else {
            return scroll;
        };
        let over = (self.view.y + rect.height * 0.5 - rect.y).max(0.0);
        let under = (rect.bottom() + rect.height * 0.5 - self.view.bottom()).max(0.0);
        (scroll - over + under).clamp(0.0, self.most_scroll)
    }

    /// The same parts seen from `(x, y)`, to be drawn in a layer that starts there.
    pub(super) fn seen_from(&self, x: f32, y: f32) -> Self {
        let at = |q: &RectF| RectF::new(q.x - x, q.y - y, q.width, q.height);
        let lines = |all: &[(String, RectF)]| all.iter().map(|(line, q)| (line.clone(), at(q))).collect();
        Self {
            sheet: at(&self.sheet),
            view: at(&self.view),
            done: at(&self.done),
            title: at(&self.title),
            intro: lines(&self.intro),
            more: at(&self.more),
            words: lines(&self.words),
            days: at(&self.days),
            cards: self.cards.map(|card| at(&card)),
            narrow: self.narrow,
            card: at(&self.card),
            segments: at(&self.segments),
            items: self.items.iter().map(|(item, q)| (item.clone(), at(q))).collect(),
            most_scroll: self.most_scroll,
        }
    }

    pub(super) fn view_height(&self) -> f32 {
        self.view.height
    }
}

/// Lays the sheet out in the middle of a window `width` by `height`.
pub(super) fn geometry(text: &mut TextEngine, t: &'static SonariStrings, state: &SheetState, width: f32, height: f32, s: f32) -> Geom {
    let r = |v: f32| (v * s).round();
    let w = r(WIDTH).min(width - r(AROUND) * 2.0).max(r(240.0));
    let h = r(HEIGHT).min(height - r(AROUND) * 2.0).max(r(200.0));
    let sheet = RectF::new(((width - w) * 0.5).round(), ((height - h) * 0.5).round(), w, h);
    let side = r(36.0);
    let done = RectF::new(sheet.right() - r(28.0) - side * 0.5, sheet.y + r(TITLE_Y) - side * 0.5, side, side);
    let title = RectF::new(sheet.x + r(60.0), sheet.y + r(TITLE_Y) - r(12.0), w - r(120.0), r(24.0));
    let view = RectF::new(sheet.x, sheet.y + r(BAR_H), w, h - r(BAR_H));
    let narrow = w < NARROW * s;
    let margin = if narrow { r(24.0) } else { r(MARGIN) };
    let (left, room) = (sheet.x + margin, w - margin * 2.0);
    let (inner, inner_w) = (left + r(INSET), room - r(INSET) * 2.0);

    // Down the content; the scroll is taken off as each is placed.
    let top = view.y - state.scroll;
    let mut y = top + r(FIRST);
    let line_h = r(21.0);
    let link = if state.more { t.privacy_show_less } else { t.privacy_show_more };
    let link_w = text.measure_width(link, FontFace::Regular, LABEL * s).ceil() + r(4.0);
    let mut measure = |l: &str| text.measure_width(l, FontFace::Regular, INTRO * s);
    let mut intro = Vec::new();
    for line in super::dialog::wrap(t.privacy_intro, inner_w, 4, &mut measure) {
        intro.push((line, RectF::new(inner, y, inner_w, line_h)));
        y += line_h;
    }
    // The link follows the words, on their line when there is room.
    let after = intro.last().map_or(0.0, |(line, _)| measure(line)).ceil() + r(5.0);
    let more = if after + link_w <= inner_w {
        RectF::new(inner + after, y - line_h, link_w, line_h)
    } else {
        y += line_h;
        RectF::new(inner, y - line_h, link_w, line_h)
    };
    let mut words = Vec::new();
    if state.more {
        y += r(8.0);
        let small_h = r(18.0);
        // The list's licence asks that its authors be named.
        let more = format!("{} {}", t.privacy_more, t.privacy_credit);
        for line in super::dialog::wrap(&more, inner_w, 40, &mut |l| text.measure_width(l, FontFace::Regular, LABEL * s)) {
            words.push((line, RectF::new(inner, y, inner_w, small_h)));
            y += small_h;
        }
    }
    y += r(36.0);
    let days = RectF::new(inner, y, inner_w, r(19.0));
    y = days.bottom() + r(2.0);
    let card_h = r(CARD_H);
    let gap = r(GAP);
    let half = ((room - gap) * 0.5).round();
    let cards = if narrow {
        let at = |n: f32| RectF::new(left, y + (card_h + r(8.0)) * n, room, card_h);
        [at(0.0), at(1.0), at(2.0)]
    } else {
        [
            RectF::new(left, y, half, card_h),
            RectF::new(left + half + gap, y, room - half - gap, card_h),
            RectF::new(left, y + card_h + gap, room, card_h),
        ]
    };
    y = cards[2].bottom() + r(30.0);

    let card_top = y;
    let segments = RectF::new(inner, y + r(14.0), inner_w, r(SEGMENT_H));
    y = segments.bottom() + r(4.0);
    let mut items = Vec::new();
    let mut lay = |item: Item, high: f32, y: &mut f32| {
        items.push((item, RectF::new(inner, *y, inner_w, high)));
        *y += high;
    };
    let caption_h = r(CAPTION_H);
    let mut entry = |e: &Entry, part: Part, y: &mut f32| {
        let open = state.opened(&e.name, part == Part::Current);
        lay(Item::Row { part, name: e.name.clone(), count: e.others.len(), open }, r(ROW_H), y);
        if open > 0.0 {
            // Its names come out from under the line, all at once.
            let high = r(DETAIL_H);
            let shown = (high * e.others.len() as f32 * open).round();
            let mut below = *y;
            for other in &e.others {
                lay(Item::Detail(other.clone()), high, &mut below);
            }
            *y += shown + (r(8.0) * open).round();
        }
    };
    let mut captions = Vec::new();
    let mut caption = |label: &'static str, y: &mut f32| {
        captions.push((Item::Caption(label), RectF::new(inner, *y, inner_w, caption_h)));
        *y += caption_h;
    };
    if let Some(current) = state.current() {
        caption(t.privacy_current, &mut y);
        entry(current, Part::Current, &mut y);
    }
    if state.list().is_empty() {
        y += r(16.0);
        captions.push((Item::Empty, RectF::new(inner, y, inner_w, r(40.0))));
        y += r(56.0);
    } else {
        caption(if state.by_trackers { t.privacy_by_tracker } else { t.privacy_by_site }, &mut y);
        for (n, e) in state.list().iter().enumerate() {
            entry(e, Part::Line(n), &mut y);
        }
        y += r(6.0);
    }
    items.extend(captions);
    let card = RectF::new(left, card_top, room, y - card_top);
    let content = card.bottom() + r(34.0) - top;
    Geom {
        sheet,
        view,
        done,
        title,
        intro,
        more,
        words,
        days,
        cards,
        narrow,
        card,
        segments,
        items,
        most_scroll: (content - view.height).max(0.0),
    }
}

/// The sheet's own colours, light and dark: Safari's grouped list.
struct Look {
    sheet: u32,
    card: u32,
    ink: u32,
    label: u32,
    days: u32,
    track: u32,
    chosen: u32,
    rule: u32,
    green: u32,
    caption: u32,
}

impl Look {
    fn of(dark: bool) -> Self {
        if dark {
            Self {
                sheet: dusk(0xFF_1C1C1E),
                card: dusk(0xFF_2C2C2E),
                ink: 0xFF_FFFFFF,
                label: 0xFF_98989F,
                days: 0xFF_98989F,
                track: dusk(0xFF_3A3A3D),
                chosen: dusk(0xFF_68686E),
                rule: 0x1F_FFFFFF,
                green: 0xFF_30D158,
                caption: 0xFF_8E8E95,
            }
        } else {
            Self {
                sheet: 0xFF_F2F3F7,
                card: 0xFF_FFFFFF,
                ink: 0xFF_0B0B0C,
                label: 0xFF_8E8E93,
                days: 0xFF_7C7D82,
                track: 0xFF_EEEEF0,
                chosen: 0xFF_FFFFFF,
                rule: 0x14_000000,
                green: 0xFF_1BC547,
                caption: 0xFF_98989D,
            }
        }
    }
}

/// A card whose corners (top left, top right, bottom right, bottom left) are each its own.
fn draw_card(canvas: &mut Canvas<'_>, rect: RectF, corners: [f32; 4], colour: u32) {
    let (cx, cy) = (rect.center_x(), rect.center_y());
    let most = rect.width.min(rect.height) * 0.5;
    let halves = [
        (rect.x, rect.y, corners[0]),
        (cx, rect.y, corners[1]),
        (cx, cy, corners[2]),
        (rect.x, cy, corners[3]),
    ];
    let (mid_x, mid_y) = (cx.round(), cy.round());
    for (n, &(_, _, radius)) in halves.iter().enumerate() {
        // Each quarter is cut from a whole card with that corner's roundness.
        let left = n == 0 || n == 3;
        let top = n < 2;
        let quarter = ClipRect {
            x0: if left { rect.x.floor() as i32 } else { mid_x as i32 },
            x1: if left { mid_x as i32 } else { rect.right().ceil() as i32 },
            y0: if top { rect.y.floor() as i32 } else { mid_y as i32 },
            y1: if top { mid_y as i32 } else { rect.bottom().ceil() as i32 },
        };
        canvas.with_clip(quarter).fill_rounded_rect(rect, radius.min(most), colour);
    }
}

/// How much black goes over the window behind the sheet.
pub(super) fn shade(dark: bool) -> f32 {
    if dark { 0.40 } else { 0.22 }
}

/// The colour of the sheet, and how round it is.
pub(super) fn body(dark: bool, s: f32) -> (u32, f32) {
    (Look::of(dark).sheet, (RADIUS * s).round())
}

/// What goes round the sheet: its shadow, and the line round its edge with the light inside it.
pub(super) fn edge(dark: bool, s: f32) -> Edge {
    let (fill, radius) = body(dark, s);
    let pad = (super::glass::SHADOW_PAD * s).ceil();
    // The shadow of a corner is past by there.
    let grid = pad + radius + (46.0 * s).ceil();
    let side = grid as usize * 2 + 8;
    let sheet = RectF::new(pad, pad, side as f32 - pad * 2.0, side as f32 - pad * 2.0);
    let picture = |draw: &dyn Fn(&mut Canvas<'_>)| {
        let mut pixels = vec![0; side * side];
        draw(&mut Canvas::new(&mut pixels, side, side));
        pixels
    };
    let shadow = picture(&|canvas| {
        super::glass::panel_shadow(canvas, sheet, radius, dark, s);
        canvas.fill_rounded_rect(sheet, radius, fill);
    });
    let rim = Some(picture(&|canvas| super::glass::panel_edge(canvas, sheet, radius, dark, s)));
    Edge { side: side as u32, pad, grid, shadow, rim }
}

/// Draws what is on the sheet, over all of the canvas; its shape and what is round it are the
/// layer's.
#[allow(clippy::too_many_lines)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    t: &SonariStrings,
    state: &SheetState,
    geom: &Geom,
    palette: &ThemeTokens,
    s: f32,
) {
    let dark = palette.dark;
    let look = Look::of(dark);
    let r = |v: f32| (v * s).round();
    canvas.fill_rect(geom.sheet, look.sheet);

    {
        // The cards keep off the sheet's edges by more than its corners take.
        let mut view = canvas.with_clip(ClipRect::from_rect_f(geom.view));
        for (line, rect) in &geom.intro {
            text.draw_text_in_rect(&mut view, line, *rect, FontFace::Regular, INTRO * s, look.ink);
        }
        let link = if state.more { t.privacy_show_less } else { t.privacy_show_more };
        let over = state.hover == Some(Part::More);
        text.draw_text_in_rect(&mut view, link, geom.more, FontFace::Regular, LABEL * s, with_alpha(palette.blue, if over { 0.75 } else { 1.0 }));
        for (line, rect) in &geom.words {
            text.draw_text_in_rect(&mut view, line, *rect, FontFace::Regular, LABEL * s, look.days);
        }
        text.draw_text_in_rect(&mut view, t.privacy_last_days, geom.days, FontFace::Regular, LABEL * s, look.days);

        let (round, tight) = (r(ROUND), r(TIGHT));
        let corners = if geom.narrow {
            [[round, round, tight, tight], [tight; 4], [tight, tight, round, round]]
        } else {
            [[round, tight, tight, tight], [tight, round, tight, tight], [tight, tight, round, round]]
        };
        let summary = &state.data.summary;
        let most = match &summary.most {
            Some((name, 1)) => fill(t.privacy_most_one, &[name]),
            Some((name, sites)) => fill(t.privacy_most_many, &[name, sites]),
            None => t.privacy_most_none.to_string(),
        };
        let values = [
            (t.privacy_prevented_label, summary.trackers.to_string()),
            (t.privacy_share_label, format_percent(&summary.percent().to_string(), active_language())),
            (t.privacy_most_label, most),
        ];
        for ((rect, corners), (label, value)) in geom.cards.iter().zip(corners).zip(&values) {
            if !view.is_visible(*rect) {
                continue;
            }
            draw_card(&mut view, *rect, corners, look.card);
            let wide = rect.width - r(INSET) * 2.0;
            let label_at = RectF::new(rect.x + r(INSET), rect.y + r(11.5), wide, r(19.0));
            text.draw_text_in_rect(&mut view, label, label_at, FontFace::Regular, LABEL * s, look.label);
            let value_at = RectF::new(rect.x + r(INSET), rect.y + r(31.5), wide, r(21.0));
            text.draw_text_in_rect(&mut view, value, value_at, FontFace::Semibold, VALUE * s, look.ink);
        }
        draw_list(&mut view, text, t, state, geom, &look, s);
        if let Some(part) = state.focus.filter(|p| *p != Part::Done)
            && let Some(rect) = geom.rect_of(part)
        {
            let round = match part {
                Part::Websites | Part::Trackers => rect.height * 0.5,
                _ => r(6.0),
            };
            view.focus_ring(rect, round, with_alpha(palette.blue, 0.75), s);
        }
        draw_overlay_scrollbar(&mut view, geom.view, state.scroll, geom.most_scroll, 1.0, false, palette, s);
    }

    // Under the bar what scrolls fades out rather than being cut.
    let fade = (state.scroll / r(12.0).max(1.0)).clamp(0.0, 1.0);
    if fade > 0.0 {
        let rows = r(14.0) as i32;
        for n in 0..rows {
            let a = (1.0 - (n as f32 + 0.5) / rows as f32) * fade;
            canvas.fill_rect(RectF::new(geom.view.x, geom.view.y + n as f32, geom.view.width, 1.0), with_alpha(look.sheet, a));
        }
    }
    text.draw_text_centered(canvas, t.privacy_report, geom.title, FontFace::Semibold, VALUE * s, look.ink);

    // The round button with its check.
    let press = state.pressed == Some(Part::Done);
    let done = geom.done;
    let half = done.width * 0.5 * if press { 0.94 } else { 1.0 };
    canvas.draw_rounded_shadow(done, done.height * 0.5, 9.0 * s, 1.5 * s, 0x1A_000000);
    canvas.fill_circle(done.center_x(), done.center_y(), half, palette.blue);
    if state.hover == Some(Part::Done) {
        canvas.fill_circle(done.center_x(), done.center_y(), half, if press { 0x26_000000 } else { 0x1F_FFFFFF });
    }
    let (cx, cy) = (done.center_x(), done.center_y());
    let thick = 1.7 * s;
    super::marks::stroke(canvas, (cx - 6.6 * s, cy + 0.9 * s), (cx - 2.2 * s, cy + 6.0 * s), thick, 0xFF_FFFFFF);
    super::marks::stroke(canvas, (cx - 2.2 * s, cy + 6.0 * s), (cx + 6.6 * s, cy - 6.4 * s), thick, 0xFF_FFFFFF);
    if state.focus == Some(Part::Done) {
        canvas.focus_ring(done, done.height * 0.5, with_alpha(palette.blue, 0.75), s);
    }
}

/// The card with the two lists.
fn draw_list(view: &mut Canvas<'_>, text: &mut TextEngine, t: &SonariStrings, state: &SheetState, geom: &Geom, look: &Look, s: f32) {
    let r = |v: f32| (v * s).round();
    if !view.is_visible(geom.card) {
        return;
    }
    view.fill_rounded_rect(geom.card, r(ROUND), look.card);

    let track = geom.segments;
    view.fill_rounded_rect(track, track.height * 0.5, look.track);
    let half = track.width * 0.5;
    let inset = (1.5 * s).max(1.0);
    for (n, (label, part)) in [(t.privacy_websites, Part::Websites), (t.privacy_trackers, Part::Trackers)].into_iter().enumerate() {
        let cell = RectF::new(track.x + half * n as f32, track.y, half, track.height);
        let chosen = state.by_trackers == (part == Part::Trackers);
        if n == 0 {
            // The choice, under both words: it slides from one to the other.
            let pill = RectF::new(track.x + half * state.slid + inset, cell.y + inset, half - inset * 2.0, cell.height - inset * 2.0);
            view.draw_rounded_shadow(pill, pill.height * 0.5, 4.0 * s, 1.0 * s, 0x1F_000000);
            view.fill_rounded_rect(pill, pill.height * 0.5, look.chosen);
        }
        if !chosen && state.hover == Some(part) {
            view.fill_rounded_rect(cell, cell.height * 0.5, with_alpha(look.ink, 0.05));
        }
        let face = if chosen { FontFace::Semibold } else { FontFace::Regular };
        text.draw_text_centered(view, label, cell, face, 12.0 * s, look.ink);
    }

    let rule = s.round().max(1.0);
    let max = state.list().iter().chain(state.current()).map(|e| e.others.len()).max().unwrap_or(1).max(1);
    let first = geom.items.iter().filter(|(i, _)| matches!(i, Item::Caption(_))).map(|(_, q)| q.y).fold(f32::MAX, f32::min);
    for (item, rect) in &geom.items {
        if !view.is_visible(*rect) {
            continue;
        }
        match item {
            Item::Caption(label) => {
                if rect.y > first {
                    // The line under the current website.
                    view.fill_rect(RectF::new(rect.x, rect.y, rect.width, rule), look.rule);
                }
                let at = RectF::new(rect.x, rect.y + r(9.0), rect.width, r(20.0));
                text.draw_text_in_rect(view, &label.to_uppercase(), at, FontFace::Regular, CAPTION * s, look.caption);
            }
            Item::Empty => text.draw_text_centered(view, t.privacy_empty, *rect, FontFace::Regular, LABEL * s, look.label),
            Item::Detail(name) => {
                // The names are cut where the next line begins.
                let next = geom
                    .items
                    .iter()
                    .filter(|(i, q)| matches!(i, Item::Row { .. } | Item::Caption(_)) && q.y > row_of(geom, rect).y)
                    .map(|(_, q)| q.y)
                    .fold(geom.card.bottom(), f32::min);
                let mut cut = view.with_clip(ClipRect {
                    x0: rect.x.floor() as i32,
                    y0: rect.y.floor() as i32,
                    x1: rect.right().ceil() as i32,
                    y1: next as i32,
                });
                let at = RectF::new(rect.x + r(14.0), rect.y, rect.width - r(40.0), rect.height);
                text.draw_text_in_rect(&mut cut, name, at, FontFace::Regular, LABEL * s, look.label);
            }
            Item::Row { part, name, count, open } => {
                if state.hover == Some(*part) {
                    let well = RectF::new(rect.x - r(8.0), rect.y + rule, rect.width + r(16.0), rect.height - rule);
                    view.fill_rounded_rect(well, r(8.0), with_alpha(look.ink, 0.035));
                }
                view.fill_rect(RectF::new(rect.x, rect.y, rect.width, rule), look.rule);
                let site = RectF::new(rect.x, rect.y + r(7.0), rect.width - r(30.0), r(20.0));
                text.draw_text_in_rect(view, name, site, FontFace::Regular, SITE * s, look.ink);
                // The bar, as long as its count among the largest, with the number after it.
                let figures = count.to_string();
                let number_w = text.measure_width(&figures, FontFace::Regular, LABEL * s).ceil();
                let widest = text.measure_width(&max.to_string(), FontFace::Regular, LABEL * s).ceil();
                let high = (3.5 * s).round().max(2.0);
                let most = rect.width - r(26.0) - widest - r(7.0);
                let long = (most * (*count as f32 / max as f32)).max(high);
                let bar = RectF::new(rect.x, rect.y + r(33.5), long, high);
                view.fill_rounded_rect(bar, high * 0.5, look.green);
                let number = RectF::new(bar.right() + r(7.0), bar.center_y() - r(9.0), number_w + 2.0, r(18.0));
                text.draw_text_in_rect(view, &figures, number, FontFace::Regular, LABEL * s, look.label);
                chevron(view, rect.right() - r(4.5), rect.y + r(24.0), 9.5 * s, 1.6 * s, *open, with_alpha(look.label, 0.75));
            }
        }
    }
}

/// The line that the name at `detail` belongs to: the last one that starts above it.
fn row_of(geom: &Geom, detail: &RectF) -> RectF {
    geom.items
        .iter()
        .filter(|(item, rect)| matches!(item, Item::Row { .. }) && rect.y < detail.y)
        .map(|(_, rect)| *rect)
        .fold(RectF::default(), |a, b| if b.y > a.y { b } else { a })
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;

    fn engine() -> TextEngine {
        TextEngine::from_system_fonts(&shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource))
    }

    fn entry(name: &str, others: &[&str]) -> Entry {
        Entry { name: name.into(), others: others.iter().map(|o| o.to_string()).collect() }
    }

    fn state() -> SheetState {
        let sites = vec![
            entry("news.example", &["ads.example", "count.example", "third.example"]),
            entry("shop.example", &["ads.example"]),
        ];
        let trackers = vec![entry("ads.example", &["news.example", "shop.example"]), entry("count.example", &["news.example"])];
        let summary = Summary { trackers: 3, sites: 3, sites_with: 2, most: Some(("ads.example".into(), 2)) };
        SheetState { data: Data { summary, current: Some(sites[1].clone()), sites, trackers }, ..SheetState::default() }
    }

    fn lay(state: &SheetState, w: f32, h: f32) -> Geom {
        geometry(&mut engine(), sonari_strings_in(Language::EnUs), state, w, h, 1.0)
    }

    fn hit(g: &Geom, part: Part) -> Option<Part> {
        let rect = g.rect_of(part)?;
        g.part_at(rect.center_x(), rect.center_y())
    }

    #[test]
    fn it_sits_in_the_middle_at_safaris_size_and_fits_a_small_window() {
        let g = lay(&state(), 1400.0, 900.0);
        assert_eq!((g.sheet.width, g.sheet.height), (WIDTH, HEIGHT));
        assert!((g.sheet.center_x() - 700.0).abs() <= 1.0 && (g.sheet.center_y() - 450.0).abs() <= 1.0);
        for (w, h) in [(900.0, 560.0), (480.0, 360.0)] {
            let g = lay(&state(), w, h);
            assert!(g.sheet.x >= AROUND && g.sheet.right() <= w - AROUND && g.sheet.bottom() <= h - AROUND, "{w}x{h}");
            assert!(g.most_scroll > 0.0, "it scrolls when it does not fit");
            let cards = g.cards;
            assert!(cards.iter().all(|c| c.x >= g.sheet.x && c.right() <= g.sheet.right()));
        }
        assert!(lay(&state(), 480.0, 700.0).narrow);
    }

    #[test]
    fn every_part_is_hit_where_it_is_drawn() {
        let g = lay(&state(), 1400.0, 900.0);
        for part in [Part::Done, Part::More, Part::Websites, Part::Trackers, Part::Current, Part::Line(0)] {
            assert_eq!(hit(&g, part), Some(part));
        }
        assert_eq!(g.part_at(5.0, 5.0), None);
        // What scrolled under the title is not hit there.
        let mut far = state();
        far.scroll = 200.0;
        let g = lay(&far, 1400.0, 500.0);
        let more = g.rect_of(Part::More).unwrap();
        assert_eq!(g.part_at(more.center_x(), more.center_y()), None);
    }

    #[test]
    fn a_line_opens_to_its_names_and_the_rest_moves_down() {
        let mut st = state();
        let shut = lay(&st, 1400.0, 900.0);
        st.toggle(Part::Line(0), true);
        let open = lay(&st, 1400.0, 900.0);
        let moved = open.rect_of(Part::Line(1)).unwrap().y - shut.rect_of(Part::Line(1)).unwrap().y;
        assert!(moved >= DETAIL_H * 3.0, "three names: {moved}");
        st.toggle(Part::Line(0), true);
        assert_eq!(lay(&st, 1400.0, 900.0).rect_of(Part::Line(1)), shut.rect_of(Part::Line(1)));

        // The same site as the current one and in the list are two lines.
        st.toggle(Part::Current, true);
        assert_eq!(st.opened("shop.example", true), 1.0);
        assert_eq!(st.opened("shop.example", false), 0.0);
    }

    #[test]
    fn opening_moves_and_comes_to_rest() {
        let mut st = state();
        st.toggle(Part::Line(0), false);
        assert!(st.moving());
        for _ in 0..200 {
            st.step(1.0 / 120.0);
        }
        assert!(!st.moving(), "nothing asks for frames once open");
        st.toggle(Part::Line(0), false);
        for _ in 0..200 {
            st.step(1.0 / 120.0);
        }
        assert!(!st.moving() && st.open.is_empty());
    }

    #[test]
    fn the_choice_slides_and_comes_to_rest() {
        let mut st = SheetState::new(state().data);
        assert!(!st.moving(), "nothing on it moves as it opens");
        st.show(true, false);
        assert!(st.moving());
        for _ in 0..200 {
            st.step(1.0 / 120.0);
        }
        assert!(!st.moving() && st.slid == 1.0);
        st.show(false, true);
        assert!(!st.moving() && st.slid == 0.0);
    }

    #[test]
    fn it_is_drawn_alike_wherever_it_is_in_the_window() {
        let g = lay(&state(), 1400.0, 900.0);
        let near = g.seen_from(g.sheet.x, g.sheet.y);
        assert_eq!((near.sheet.x, near.sheet.y), (0.0, 0.0));
        for part in [Part::Done, Part::More, Part::Websites, Part::Current, Part::Line(1)] {
            let (a, b) = (g.rect_of(part).unwrap(), near.rect_of(part).unwrap());
            assert_eq!((a.x - g.sheet.x, a.y - g.sheet.y, a.width), (b.x, b.y, b.width));
        }
    }

    #[test]
    fn what_goes_round_it_fits_any_size_it_takes() {
        for (dark, s) in [(false, 1.0), (true, 1.5), (true, 2.0)] {
            let edge = edge(dark, s);
            assert!(edge.grid * 2.0 < edge.side as f32 && edge.pad < edge.grid);
            assert_eq!(edge.shadow.len(), (edge.side * edge.side) as usize);
            assert_eq!(edge.rim.as_ref().map(Vec::len), Some(edge.shadow.len()));
            let first = edge.shadow[(edge.side * edge.side / 2) as usize] >> 24;
            assert!(first < 6, "the shadow ends inside its picture: {first}");
        }
    }

    #[test]
    fn the_keyboard_goes_round_every_part_and_brings_it_into_view() {
        let mut st = state();
        st.cycle(false);
        assert_eq!(st.focus, Some(Part::Done));
        st.cycle(true);
        assert_eq!(st.focus, Some(Part::Line(1)));
        let g = lay(&st, 1000.0, 420.0);
        st.scroll = g.reveal(Part::Line(1), st.scroll);
        let g = lay(&st, 1000.0, 420.0);
        let line = g.rect_of(Part::Line(1)).unwrap();
        assert!(line.bottom() <= g.view.bottom() && line.y >= g.view.y);
        st.show(true, true);
        assert_eq!((st.scroll, st.current()), (0.0, None), "the other list starts from its top");
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_privacy_sheet_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_privacy_sheet_snapshot() {
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let names: Vec<String> = (0..62).map(|n| format!("t{n}.example")).collect();
        let all: Vec<&str> = names.iter().map(String::as_str).collect();
        let sites = vec![
            entry("sooun.com", &all),
            entry("betterbuild.cc", &all[..12]),
            entry("news.example", &all[..5]),
            entry("shop.example", &all[..1]),
        ];
        let trackers = vec![entry("doubleclick.net", &["betterbuild.cc", "news.example", "sooun.com"]), entry("media.net", &["sooun.com"])];
        let full = SheetState {
            data: Data {
                summary: Summary { trackers: 72, sites: 6, sites_with: 5, most: Some(("doubleclick.net".into(), 1)) },
                current: Some(sites[0].clone()),
                sites,
                trackers,
            },
            ..SheetState::default()
        };
        let mut open = full.clone();
        open.show(true, true);
        open.more = true;
        open.toggle(Part::Line(0), true);
        open.hover = Some(Part::Line(1));
        open.focus = Some(Part::Done);
        for (name, state, dark, lang, s, w, h) in [
            ("light", &full, false, Language::EnUs, 1.0f32, 838usize, 672usize),
            ("light2x", &full, false, Language::EnUs, 2.0, 1676, 1344),
            ("dark2x", &open, true, Language::PtBr, 2.0, 1676, 1500),
            ("small", &open, false, Language::PtBr, 1.0, 480, 700),
            ("empty", &SheetState::default(), false, Language::PtBr, 1.0, 838, 672),
        ] {
            let t = sonari_strings_in(lang);
            let mut text = engine();
            let palette = super::super::tokens(&shell_core::Appearance::default(), dark);
            let g = geometry(&mut text, t, state, w as f32, h as f32, s);
            let behind = |c: u32| (c as f32 * (1.0 - shade(dark))) as u32;
            let mut px = vec![0xFF_000000 | behind(0xA2) << 16 | behind(0x85) << 8 | behind(0xBF); w * h];
            let (fill, radius) = body(dark, s);
            {
                let mut canvas = Canvas::new(&mut px, w, h);
                super::super::glass::panel_shadow(&mut canvas, g.sheet, radius, dark, s);
                canvas.fill_rounded_rect(g.sheet, radius, fill);
            }
            let (sw, sh) = (g.sheet.width as usize, g.sheet.height as usize);
            let mut on = vec![0u32; sw * sh];
            draw(&mut Canvas::new(&mut on, sw, sh), &mut text, t, state, &g.seen_from(g.sheet.x, g.sheet.y), &palette, s);
            for y in 0..sh {
                // The corners stay as the shape drew them.
                let near = radius as usize * usize::from(y < radius as usize || y >= sh - radius as usize);
                let at = (g.sheet.y as usize + y) * w + g.sheet.x as usize;
                px[at + near..at + sw - near].copy_from_slice(&on[y * sw + near..(y + 1) * sw - near]);
            }
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            std::fs::write(dir.join(format!("sonari-privacy-sheet-{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}

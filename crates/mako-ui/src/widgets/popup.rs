//! Golden Gate pop-up button (`NSPopUpButton` semantics): a row's current choice beside double
//! chevrons, and the frosted Liquid Glass list it opens directly over itself.
//!
//! Supports both static and dynamic (`Cow<'static, str>`) labels, optional leading colour dots
//! (e.g. Calendar pickers), internal scrolling when tall, reduced motion, unified focus rings,
//! and zero-allocation fade blending via reusable scratch buffers.

use std::borrow::Cow;
use std::time::{Duration, Instant};

use shell_core::GlassProfile;
use shell_ui::glass_menu::{
    MENU_ITEM_HEIGHT_DIPS, close_fade_alpha, concentric_menu_radii, open_fade_alpha,
};

use crate::canvas::{Canvas, ClipRect as RenderClip};
use crate::color::{lerp_premul, with_alpha};
use crate::geom::{RectF, inflate};
use crate::glass_surface::{glass_panel, glass_rim};
use crate::sdf::segment;
use crate::text::{FontFace, TextEngine};
use crate::tokens::{ThemeTokens, Typography};
use crate::widgets::scrollbar::draw_overlay_scrollbar;

/// Standard pop-up button height, in DIPs.
pub const BUTTON_HEIGHT: f32 = 24.0;
const BUTTON_PAD: f32 = 9.0;
const CHEVRON_GAP: f32 = 7.0;
const CHEVRON_BOX: f32 = 16.0;
/// Space from the chevrons' box to the button's right edge, in DIPs.
pub const CHEVRON_PAD: f32 = 4.0;
/// Leading column reserved for the check mark, in DIPs.
const CHECK_COLUMN: f32 = 24.0;
/// Extra horizontal slot reserved when any item carries a colour dot, in DIPs.
const DOT_COLUMN: f32 = 16.0;
const DOT_RADIUS: f32 = 4.0;
const ROW_PAD: f32 = 16.0;
const MARGIN: f32 = 8.0;
const SHADOW: f32 = 26.0;
/// Pop-up list fades at 2x speed of context menus (110 ms in, 60 ms out).
const FADE_SPEED: f32 = 2.0;
const HOLD: Duration = Duration::from_millis(350);
const CARRY: f32 = 5.0;

fn font_px(s: f32) -> f32 {
    (Typography::BODY * s).round()
}

/// One selectable choice inside a [`PopupList`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PopupItem {
    pub label: Cow<'static, str>,
    /// Optional leading colour dot (`0xAARRGGBB`, e.g. a calendar colour).
    pub dot: Option<u32>,
}

impl PopupItem {
    pub fn label(label: impl Into<Cow<'static, str>>) -> Self {
        Self {
            label: label.into(),
            dot: None,
        }
    }

    pub fn with_dot(label: impl Into<Cow<'static, str>>, dot: u32) -> Self {
        Self {
            label: label.into(),
            dot: Some(dot),
        }
    }
}

impl From<&'static str> for PopupItem {
    fn from(label: &'static str) -> Self {
        Self::label(label)
    }
}

impl From<String> for PopupItem {
    fn from(label: String) -> Self {
        Self::label(label)
    }
}

impl From<Cow<'static, str>> for PopupItem {
    fn from(label: Cow<'static, str>) -> Self {
        Self::label(label)
    }
}

/// Width of `label` on a pop-up button or inside its list, in pixels.
pub fn label_width(text: &mut TextEngine, label: &str, s: f32) -> f32 {
    text.measure_width(label, FontFace::Regular, font_px(s))
        .ceil()
}

/// Width of a pop-up button around a label `label` pixels wide.
pub fn button_width(label: f32, s: f32) -> f32 {
    (label + (BUTTON_PAD + CHEVRON_GAP + CHEVRON_BOX + CHEVRON_PAD) * s).ceil()
}

/// Width of a pop-up button around a label `label` pixels wide with a leading colour dot.
pub fn button_width_with_dot(label: f32, s: f32) -> f32 {
    button_width(label + DOT_COLUMN * s, s)
}

/// Outcome of a pointer release over the window while a [`PopupList`] is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    Keep,
    Choose(usize),
    Dismiss,
}

#[derive(Clone, Copy)]
struct Press {
    x: f32,
    y: f32,
    at: Instant,
    opening: bool,
}

/// An open pop-up list of choices anchored over button `id`, until [`is_gone`](Self::is_gone).
pub struct PopupList<Id> {
    pub id: Id,
    items: Vec<PopupItem>,
    has_dots: bool,
    pub checked: Option<usize>,
    highlighted: Option<usize>,
    rect: RectF,
    s: f32,
    scroll: f32,
    max_scroll: f32,
    alpha: f32,
    opened: Instant,
    closing: Option<(Instant, f32)>,
    press: Option<Press>,
    pointer: Option<(f32, f32)>,
    reduced_motion: bool,
}

impl<Id: Copy> PopupList<Id> {
    /// Opens `items` over `button`, aligning `checked` over the button's label and keeping the
    /// list within `bounds` (enabling internal scrolling when needed).
    #[allow(clippy::too_many_arguments)]
    pub fn open<I>(
        id: Id,
        button: RectF,
        items: impl IntoIterator<Item = I>,
        checked: Option<usize>,
        widest: f32,
        bounds: RectF,
        s: f32,
        now: Instant,
    ) -> Self
    where
        I: Into<PopupItem>,
    {
        let items: Vec<PopupItem> = items.into_iter().map(Into::into).collect();
        let has_dots = items.iter().any(|item| item.dot.is_some());
        let dot_extra = if has_dots { DOT_COLUMN } else { 0.0 };
        let (_, inset, _) = concentric_menu_radii(s);
        let row = (MENU_ITEM_HEIGHT_DIPS * s).round();
        let content_h = row * items.len() as f32;
        let full_height = content_h + inset * 2.0;
        let keep = inflate(bounds, -MARGIN * s);
        let max_height = keep.height.max(row + inset * 2.0);
        let height = full_height.min(max_height);
        let viewport_h = (height - inset * 2.0).max(row);
        let max_scroll = (content_h - viewport_h).max(0.0);

        let x = (button.x + BUTTON_PAD * s - CHECK_COLUMN * s - inset).round();
        let scroll_extra = if max_scroll > 0.5 { 8.0 } else { 0.0 };
        let width = (inset * 2.0 + widest + (CHECK_COLUMN + dot_extra + ROW_PAD + scroll_extra) * s)
            .max(button.right() - x)
            .min(keep.width.max(80.0 * s))
            .ceil();

        let checked_idx = checked.unwrap_or(0).min(items.len().saturating_sub(1));
        let ideal_y = (button.center_y() - inset - row * (checked_idx as f32 + 0.5)).round();
        let clamped_y = ideal_y.min(keep.bottom() - height).max(keep.y);
        let initial_scroll = if max_scroll > 0.5 {
            let item_top = checked_idx as f32 * row;
            (item_top - (viewport_h - row) * 0.5).clamp(0.0, max_scroll)
        } else {
            0.0
        };

        Self {
            id,
            items,
            has_dots,
            checked,
            highlighted: None,
            rect: RectF::new(
                x.min(keep.right() - width).max(keep.x),
                clamped_y,
                width,
                height,
            ),
            s,
            scroll: initial_scroll,
            max_scroll,
            alpha: 0.0,
            opened: now,
            closing: None,
            press: None,
            pointer: None,
            reduced_motion: false,
        }
    }

    /// Configures reduced motion (opens and closes immediately without fade frames).
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.alpha = if self.closing.is_some() { 0.0 } else { 1.0 };
        }
    }

    pub fn is_open(&self) -> bool {
        self.closing.is_none()
    }

    pub fn is_gone(&self) -> bool {
        self.closing.is_some() && self.alpha <= 0.0
    }

    pub fn is_moving(&self) -> bool {
        if self.reduced_motion {
            return false;
        }
        self.closing.is_some() || self.alpha < 1.0
    }

    pub fn step(&mut self, now: Instant) -> bool {
        if self.reduced_motion {
            let target = if self.closing.is_some() { 0.0 } else { 1.0 };
            return std::mem::replace(&mut self.alpha, target) != target;
        }
        let since = |then: Instant| now.saturating_duration_since(then).as_secs_f32() * FADE_SPEED;
        let alpha = match self.closing {
            Some((at, from)) => from * close_fade_alpha(since(at)),
            None => open_fade_alpha(since(self.opened)),
        };
        std::mem::replace(&mut self.alpha, alpha) != alpha
    }

    pub fn close(&mut self, now: Instant) {
        if self.closing.is_none() {
            self.closing = Some((now, self.alpha));
            self.press = None;
            if self.reduced_motion {
                self.alpha = 0.0;
            }
        }
    }

    pub fn region(&self) -> RectF {
        inflate(self.rect, SHADOW * self.s)
    }

    pub fn shown(&self) -> f32 {
        self.alpha
    }

    #[cfg(test)]
    fn covers(&self, rect: RectF) -> bool {
        self.rect.x <= rect.x
            && self.rect.y <= rect.y
            && self.rect.right() >= rect.right()
            && self.rect.bottom() >= rect.bottom()
    }

    pub fn highlighted(&self) -> Option<usize> {
        self.highlighted
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn max_scroll(&self) -> f32 {
        self.max_scroll
    }

    pub fn scroll_by(&mut self, delta: f32) -> bool {
        if self.max_scroll <= 0.5 {
            return false;
        }
        let next = (self.scroll + delta).clamp(0.0, self.max_scroll);
        std::mem::replace(&mut self.scroll, next) != next
    }

    fn viewport(&self) -> RectF {
        let (_, inset, _) = concentric_menu_radii(self.s);
        RectF::new(
            self.rect.x + inset,
            self.rect.y + inset,
            (self.rect.width - inset * 2.0).max(1.0),
            (self.rect.height - inset * 2.0).max(1.0),
        )
    }

    fn ensure_visible(&mut self, index: usize) {
        if self.max_scroll <= 0.5 {
            return;
        }
        let row_h = (MENU_ITEM_HEIGHT_DIPS * self.s).round();
        let top = index as f32 * row_h;
        let bottom = top + row_h;
        let vh = self.viewport().height;
        if top < self.scroll {
            self.scroll = top.clamp(0.0, self.max_scroll);
        } else if bottom > self.scroll + vh {
            self.scroll = (bottom - vh).clamp(0.0, self.max_scroll);
        }
    }

    pub fn highlight(&mut self, index: Option<usize>) -> bool {
        let changed = std::mem::replace(&mut self.highlighted, index) != index;
        if let Some(idx) = index {
            self.ensure_visible(idx);
        }
        changed
    }

    pub fn step_highlight(&mut self, down: bool) -> bool {
        if self.items.is_empty() {
            return false;
        }
        let last = self.len().saturating_sub(1);
        let next = match self.highlighted {
            Some(index) if down => (index + 1).min(last),
            Some(index) => index.saturating_sub(1),
            None => self.checked.unwrap_or(if down { 0 } else { last }),
        };
        self.highlight(Some(next))
    }

    pub fn type_to(&mut self, typed: char) -> bool {
        let begins = |label: &str| {
            label
                .chars()
                .next()
                .is_some_and(|first| first.to_lowercase().eq(typed.to_lowercase()))
        };
        let from = self.highlighted.map_or(0, |index| index + 1);
        let found = (0..self.len())
            .map(|step| (from + step) % self.len())
            .find(|&index| begins(&self.items[index].label));
        found.is_some() && self.highlight(found)
    }

    fn row(&self, index: usize) -> RectF {
        let vp = self.viewport();
        let height = (MENU_ITEM_HEIGHT_DIPS * self.s).round();
        RectF::new(vp.x, vp.y + height * index as f32 - self.scroll, vp.width, height)
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        let vp = self.viewport();
        if !vp.contains(x, y) {
            return None;
        }
        (0..self.len()).find(|&index| self.row(index).contains(x, y))
    }

    pub fn point_at(&mut self, x: f32, y: f32) -> bool {
        if self.pointer.replace((x, y)) == Some((x, y)) {
            return false;
        }
        let row = self.row_at(x, y);
        std::mem::replace(&mut self.highlighted, row) != row
    }

    pub fn press(&mut self, x: f32, y: f32, opening: bool, now: Instant) -> bool {
        self.press = Some(Press {
            x,
            y,
            at: now,
            opening,
        });
        self.point_at(x, y);
        self.rect.contains(x, y)
    }

    pub fn release(&mut self, x: f32, y: f32, now: Instant) -> Release {
        let Some(press) = self.press.take() else {
            return Release::Keep;
        };
        let carried = (x - press.x).hypot(y - press.y) > CARRY * self.s;
        if press.opening && !carried && now.saturating_duration_since(press.at) < HOLD {
            return Release::Keep;
        }
        match self.row_at(x, y) {
            Some(index) => Release::Choose(index),
            None if self.rect.contains(x, y) => Release::Keep,
            None => Release::Dismiss,
        }
    }
}

/// Visual state of a pop-up button this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PopupButtonLook {
    pub hovered: bool,
    pub open: bool,
    pub focused: bool,
    pub dimmed: bool,
    /// `0..=1`: how much the open list covers the button.
    pub covered: f32,
    /// Optional leading colour dot (`0xAARRGGBB`).
    pub dot: Option<u32>,
}

/// Alias matching existing callers (`popup::ButtonLook`).
pub type ButtonLook = PopupButtonLook;

/// Draws the pop-up button: optional dot, current choice label, double chevrons, and unified
/// keyboard focus ring.
pub fn draw_button(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    rect: RectF,
    label: &str,
    look: PopupButtonLook,
    tokens: &ThemeTokens,
    s: f32,
) {
    let shown = 1.0 - look.covered.clamp(0.0, 1.0);
    if shown <= 0.0 {
        return;
    }
    let fade = if look.dimmed { 0.45 } else { 1.0 } * shown;
    let radius = rect.height * 0.5;
    if look.open || look.hovered {
        let lit = if look.open { 0.12 } else { 0.07 };
        canvas.fill_rounded_rect(rect, radius, with_alpha(tokens.primary, lit * shown));
    }
    if !look.dimmed && look.focused {
        canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75 * shown), s);
    }
    let size = (CHEVRON_BOX * s).round();
    let chip = RectF::new(
        (rect.right() - CHEVRON_PAD * s - size).round(),
        (rect.center_y() - size * 0.5).round(),
        size,
        size,
    );
    let mut x = rect.x + (BUTTON_PAD * s).round();
    if let Some(dot) = look.dot {
        canvas.fill_circle(
            x + DOT_RADIUS * s,
            rect.center_y(),
            DOT_RADIUS * s,
            with_alpha(dot, fade),
        );
        x += (DOT_COLUMN * s).round();
    }
    text.draw_text_in_rect(
        canvas,
        label,
        RectF::new(x, rect.y, (chip.x - (CHEVRON_GAP - 2.0) * s - x).max(1.0), rect.height),
        FontFace::Regular,
        font_px(s),
        with_alpha(tokens.primary, fade),
    );
    canvas.fill_rounded_rect(
        chip,
        (5.0 * s).round(),
        with_alpha(tokens.primary, 0.1 * fade),
    );
    let (cx, cy) = (chip.center_x(), chip.center_y());
    let (half_w, rise, gap) = (2.7 * s, 2.6 * s, 1.9 * s);
    canvas.fill_sdf(
        chip,
        with_alpha(tokens.primary, 0.85 * fade),
        |px, py| {
            let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
            segment(dx, dy, 0.0, gap + rise, half_w, gap) - 0.7 * s
        },
    );
}

/// Draws the pop-up list over `canvas` at its current opacity.
pub fn draw_list<Id: Copy>(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    list: &PopupList<Id>,
    glass: GlassProfile,
    tokens: &ThemeTokens,
) {
    let mut scratch = Vec::new();
    draw_list_with_scratch(canvas, text, list, glass, tokens, &mut scratch);
}

/// Draws the pop-up list reusing `scratch` during fade frames to avoid per-frame heap allocations.
pub fn draw_list_with_scratch<Id: Copy>(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    list: &PopupList<Id>,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    scratch: &mut Vec<u32>,
) {
    let region = RenderClip::from_rect_f(list.region()).intersect(canvas.clip);
    if list.alpha <= 0.0 || region.is_empty() {
        return;
    }
    if list.alpha >= 1.0 {
        draw_open_list(canvas, text, list, glass, tokens);
        return;
    }
    let width = (region.x1 - region.x0) as usize;
    let height = (region.y1 - region.y0) as usize;
    let rows = |stride: usize| {
        (region.y0..region.y1).map(move |y| y as usize * stride + region.x0 as usize)
    };
    scratch.clear();
    scratch.reserve(width * height);
    for from in rows(canvas.width) {
        scratch.extend_from_slice(&canvas.pixels[from..from + width]);
    }
    draw_open_list(canvas, text, list, glass, tokens);
    for (from, page) in rows(canvas.width).zip(scratch.chunks_exact(width)) {
        for (pixel, &under) in canvas.pixels[from..from + width].iter_mut().zip(page) {
            *pixel = lerp_premul(under, *pixel, list.alpha);
        }
    }
}

fn draw_open_list<Id: Copy>(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    list: &PopupList<Id>,
    glass: GlassProfile,
    tokens: &ThemeTokens,
) {
    let (s, rect) = (list.s, list.rect);
    let (radius, _, row_radius) = concentric_menu_radii(s);
    let (wide, tight) = if tokens.dark {
        (0x58_000000, 0x40_000000)
    } else {
        (0x2E_000000, 0x1C_000000)
    };
    canvas.drop_shadow(rect, radius, SHADOW * s, 8.0 * s, wide);
    canvas.drop_shadow(rect, radius, 5.0 * s, 1.0 * s, tight);
    let glass = GlassProfile {
        blur_radius: Some(3.0),
        ..glass
    };
    glass_panel(canvas, rect, radius, s, glass, tokens.popup_tint);
    glass_rim(canvas, rect, radius, tokens.panel_rim, tokens.panel_rim_low);

    let vp = list.viewport();
    {
        let mut clipped = canvas.with_clip(RenderClip::from_rect_f(vp));
        for (index, item) in list.items.iter().enumerate() {
            let row = list.row(index);
            if row.bottom() < vp.y || row.y > vp.bottom() {
                continue;
            }
            let ink = if list.highlighted == Some(index) {
                clipped.fill_rounded_rect(row, row_radius, tokens.blue);
                0xFF_FFFFFF
            } else {
                tokens.primary
            };
            if list.checked == Some(index) {
                draw_check(
                    &mut clipped,
                    row.x + CHECK_COLUMN * 0.5 * s,
                    row.center_y(),
                    s,
                    ink,
                );
            }
            let mut x = row.x + (CHECK_COLUMN * s).round();
            if list.has_dots {
                if let Some(dot) = item.dot {
                    clipped.fill_circle(
                        x + DOT_RADIUS * s,
                        row.center_y(),
                        DOT_RADIUS * s,
                        dot,
                    );
                }
                x += (DOT_COLUMN * s).round();
            }
            text.draw_text_in_rect(
                &mut clipped,
                &item.label,
                RectF::new(x, row.y, (row.right() - x - 4.0 * s).max(1.0), row.height),
                FontFace::Regular,
                font_px(s),
                ink,
            );
        }
    }
    if list.max_scroll > 0.5 {
        draw_overlay_scrollbar(canvas, vp, list.scroll, list.max_scroll, 0.85, false, tokens, s);
    }
}

fn draw_check(canvas: &mut Canvas<'_>, cx: f32, cy: f32, s: f32, ink: u32) {
    let bounds = RectF::new(cx - 7.0 * s, cy - 7.0 * s, 14.0 * s, 14.0 * s);
    canvas.fill_sdf(bounds, ink, |x, y| {
        let (x, y) = ((x - cx) / s, (y - cy) / s);
        let short = segment(x, y, -3.9, 0.5, -1.2, 3.5);
        let long = segment(x, y, -1.2, 3.5, 4.1, -3.7);
        (short.min(long) - 0.85) * s
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: RectF = RectF {
        x: 200.0,
        y: 0.0,
        width: 580.0,
        height: 720.0,
    };
    const BUTTON: RectF = RectF {
        x: 620.0,
        y: 300.0,
        width: 120.0,
        height: BUTTON_HEIGHT,
    };

    fn open(button: RectF, checked: usize, now: Instant) -> PopupList<()> {
        let labels = ["Same as Windows", "English", "Português"];
        PopupList::open((), button, labels, Some(checked), 110.0, BOUNDS, 1.0, now)
    }

    fn center(list: &PopupList<()>, index: usize) -> (f32, f32) {
        let row = list.row(index);
        (row.center_x(), row.center_y())
    }

    #[test]
    fn checked_choice_opens_over_button_and_stays_in_bounds() {
        let now = Instant::now();
        for checked in 0..3 {
            let list = open(BUTTON, checked, now);
            assert!((list.row(checked).center_y() - BUTTON.center_y()).abs() <= 1.0);
            let label = list.row(checked).x + CHECK_COLUMN;
            assert!((label - (BUTTON.x + BUTTON_PAD)).abs() <= 1.0);
            assert!(list.covers(BUTTON));
        }
        for y in [0.0, 715.0] {
            for x in [190.0, 770.0] {
                let button = RectF::new(x, y, 120.0, BUTTON_HEIGHT);
                let rect = open(button, 2, now).rect;
                assert!(rect.x >= BOUNDS.x + MARGIN && rect.right() <= BOUNDS.right() - MARGIN);
                assert!(rect.y >= BOUNDS.y + MARGIN && rect.bottom() <= BOUNDS.bottom() - MARGIN);
            }
        }
    }

    #[test]
    fn fades_in_and_out_then_rests_and_supports_reduced_motion() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut list = open(BUTTON, 1, start);
        for ms in (8..=112).step_by(8) {
            list.step(at(ms));
        }
        assert_eq!(list.alpha, 1.0);
        assert!(!list.is_moving());
        list.close(at(1000));
        assert!(list.is_moving());
        list.step(at(1061));
        assert!(list.is_gone());

        let mut reduced = open(BUTTON, 0, start);
        reduced.set_reduced_motion(true);
        assert_eq!(reduced.shown(), 1.0);
        assert!(!reduced.is_moving());
        reduced.close(start);
        assert!(reduced.is_gone());
    }

    #[test]
    fn click_drag_keyboard_type_ahead_and_dynamic_items_work() {
        let now = Instant::now();
        let (x, y) = (BUTTON.center_x(), BUTTON.center_y());
        let mut list = open(BUTTON, 1, now);
        list.press(x, y, true, now);
        assert_eq!(list.release(x, y, now + Duration::from_millis(80)), Release::Keep);
        let (cx, cy) = center(&list, 2);
        assert!(list.press(cx, cy, false, now));
        assert_eq!(list.release(cx, cy, now), Release::Choose(2));

        let mut list = open(BUTTON, 1, now);
        assert!(list.step_highlight(true));
        assert_eq!(list.highlighted(), Some(1));
        assert!(list.type_to('p'));
        assert_eq!(list.highlighted(), Some(2));

        // Dynamic owned String labels + colour dots + internal scroll on short bounds.
        let short_bounds = RectF::new(0.0, 0.0, 300.0, 140.0);
        let items: Vec<PopupItem> = (0..12)
            .map(|i| PopupItem::with_dot(format!("Calendar {i}"), 0xFF_007AFF))
            .collect();
        let mut long_list = PopupList::open(
            (),
            RectF::new(60.0, 40.0, 120.0, BUTTON_HEIGHT),
            items,
            Some(0),
            100.0,
            short_bounds,
            1.0,
            now,
        );
        assert!(long_list.max_scroll() > 0.5);
        assert!(long_list.scroll_by(40.0));
        long_list.highlight(Some(11));
        assert!(long_list.scroll > 40.0);

        // Empty list never sets an out-of-bounds highlight index.
        let mut empty =
            PopupList::open((), BUTTON, Vec::<PopupItem>::new(), None, 100.0, BOUNDS, 1.0, now);
        assert!(!empty.step_highlight(true));
        assert!(!empty.step_highlight(false));
        assert_eq!(empty.highlighted(), None);
    }
}

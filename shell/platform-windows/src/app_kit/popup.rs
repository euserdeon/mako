//! The pop-up button: a row's current choice beside a pair of chevrons, and the Liquid Glass
//! list it opens over itself, as `NSPopUpButton` does on macOS.
//!
//! The list is a pane of [`glass_panel`] drawn from the window's own pixels, so it refracts the
//! page it lies on and costs nothing once it rests. It measures like Mako's other menus and
//! comes and goes with their fade alone, only quicker: it never slides or grows.

use std::time::{Duration, Instant};

use finder_render::primitives::{Canvas, ClipRect as RenderClip};
use finder_render::text::{FontFace, TextEngine};
use shell_core::GlassProfile;
use shell_ui::RectF;

use super::glass::{glass_panel, glass_rim};
use super::inflate;
use super::paint::{drop_shadow, fill_sdf, lerp_premul, with_alpha};
use super::palette::Palette;
use super::sdf::segment;
use crate::glass_menu::{
    MENU_ITEM_HEIGHT_DIPS, close_fade_alpha, concentric_menu_radii, open_fade_alpha,
};

/// How tall the button is, in DIPs.
pub(crate) const BUTTON_HEIGHT: f32 = 24.0;
/// From the button's left edge to its label.
const BUTTON_PAD: f32 = 9.0;
/// Between the label and the chevrons' box.
const CHEVRON_GAP: f32 = 7.0;
const CHEVRON_BOX: f32 = 16.0;
/// From the chevrons' box to the button's right edge.
pub(crate) const CHEVRON_PAD: f32 = 4.0;
/// What a list's row keeps on the left of its label, for the check mark.
const CHECK_COLUMN: f32 = 24.0;
/// What a list's row keeps on the right of its label.
const ROW_PAD: f32 = 16.0;
/// A list stays this far from the edges of what it is kept in.
const MARGIN: f32 = 8.0;
/// How far the list's shadow reaches.
const SHADOW: f32 = 26.0;
/// How many times quicker than a menu's the list's fade is: 110 ms in and 60 ms out. It is small
/// and lies right where the pointer already is.
const FADE_SPEED: f32 = 2.0;
/// A press this long, or a pointer carried this far, picks on release, as in a menu dragged
/// through; a shorter one is a click, which leaves the list open.
const HOLD: Duration = Duration::from_millis(350);
const CARRY: f32 = 5.0;

/// The size text has on the button and in its list: the same, so the choice in the list lies
/// right over the one on the button.
fn font_px(s: f32) -> f32 {
    (13.0 * s).round()
}

/// How wide `label` is on a button or in a list, in pixels.
pub(crate) fn label_width(text: &mut TextEngine, label: &str, s: f32) -> f32 {
    text.measure_width(label, FontFace::Regular, font_px(s))
        .ceil()
}

/// How wide a button is around a label `label` pixels wide.
pub(crate) fn button_width(label: f32, s: f32) -> f32 {
    (label + (BUTTON_PAD + CHEVRON_GAP + CHEVRON_BOX + CHEVRON_PAD) * s).ceil()
}

/// What a pointer let go over the window asks of an open list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Release {
    /// Stays open.
    Keep,
    /// The choice at this index was picked.
    Choose(usize),
    /// Let go away from the list: it closes.
    Dismiss,
}

#[derive(Clone, Copy)]
struct Press {
    x: f32,
    y: f32,
    at: Instant,
    /// The press that opened the list, whose release may be just the end of a click.
    opening: bool,
}

/// A list of choices open over the button `id`, until [`is_gone`](Self::is_gone). Frozen as it
/// was opened: what it says does not change under the pointer, nor while it fades out.
pub(crate) struct PopupList<Id> {
    pub id: Id,
    labels: Vec<&'static str>,
    pub checked: Option<usize>,
    highlighted: Option<usize>,
    rect: RectF,
    s: f32,
    /// How much of it shows, 0 to 1.
    alpha: f32,
    opened: Instant,
    /// When it began to fade out, and from what opacity.
    closing: Option<(Instant, f32)>,
    press: Option<Press>,
    /// Where the pointer last was: one that rests does not take the highlight back from the
    /// keyboard.
    pointer: Option<(f32, f32)>,
}

impl<Id: Copy> PopupList<Id> {
    /// Opens `labels` over `button`, the `checked` one right over the button's own label, kept
    /// inside `bounds`. `widest` is the widest label, in pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        id: Id,
        button: RectF,
        labels: Vec<&'static str>,
        checked: Option<usize>,
        widest: f32,
        bounds: RectF,
        s: f32,
        now: Instant,
    ) -> Self {
        let (_, inset, _) = concentric_menu_radii(s);
        let row = (MENU_ITEM_HEIGHT_DIPS * s).round();
        let height = row * labels.len() as f32 + inset * 2.0;
        let x = (button.x + BUTTON_PAD * s - CHECK_COLUMN * s - inset).round();
        let width = (inset * 2.0 + widest + (CHECK_COLUMN + ROW_PAD) * s)
            .max(button.right() - x)
            .ceil();
        let y = (button.center_y() - inset - row * (checked.unwrap_or(0) as f32 + 0.5)).round();
        let keep = inflate(bounds, -MARGIN * s);
        Self {
            id,
            labels,
            checked,
            highlighted: None,
            rect: RectF::new(
                x.min(keep.right() - width).max(keep.x),
                y.min(keep.bottom() - height).max(keep.y),
                width,
                height,
            ),
            s,
            alpha: 0.0,
            opened: now,
            closing: None,
            press: None,
            pointer: None,
        }
    }

    /// Whether it takes input: not any more once it began to close.
    pub fn is_open(&self) -> bool {
        self.closing.is_none()
    }

    /// Faded out: nothing of it is left to draw.
    pub fn is_gone(&self) -> bool {
        self.closing.is_some() && self.alpha <= 0.0
    }

    /// Whether it still fades, so needs frames.
    pub fn is_moving(&self) -> bool {
        self.closing.is_some() || self.alpha < 1.0
    }

    /// Takes the fade to `now`; whether anything changed.
    pub fn step(&mut self, now: Instant) -> bool {
        let since = |then: Instant| now.saturating_duration_since(then).as_secs_f32() * FADE_SPEED;
        let alpha = match self.closing {
            Some((at, from)) => from * close_fade_alpha(since(at)),
            None => open_fade_alpha(since(self.opened)),
        };
        std::mem::replace(&mut self.alpha, alpha) != alpha
    }

    /// Begins to fade out from however much of it shows.
    pub fn close(&mut self, now: Instant) {
        if self.closing.is_none() {
            self.closing = Some((now, self.alpha));
            self.press = None;
        }
    }

    /// All that it paints: itself and its shadow.
    pub fn region(&self) -> RectF {
        inflate(self.rect, SHADOW * self.s)
    }

    /// How much of it shows, 0 to 1.
    pub fn shown(&self) -> f32 {
        self.alpha
    }

    /// Whether it lies over all of `rect`.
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
        self.labels.len()
    }

    /// Highlights a choice; whether that changed anything.
    pub fn highlight(&mut self, index: Option<usize>) -> bool {
        std::mem::replace(&mut self.highlighted, index) != index
    }

    /// Moves the highlight by one, stopping at the ends, from the checked choice when none is
    /// highlighted yet.
    pub fn step_highlight(&mut self, down: bool) -> bool {
        let last = self.len().saturating_sub(1);
        let next = match self.highlighted {
            Some(index) if down => (index + 1).min(last),
            Some(index) => index.saturating_sub(1),
            None => self.checked.unwrap_or(if down { 0 } else { last }),
        };
        self.highlight(Some(next))
    }

    /// Highlights the next choice that begins with `typed`, round from the highlighted one.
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
            .find(|&index| begins(self.labels[index]));
        found.is_some() && self.highlight(found)
    }

    fn row(&self, index: usize) -> RectF {
        let (_, inset, _) = concentric_menu_radii(self.s);
        let height = (MENU_ITEM_HEIGHT_DIPS * self.s).round();
        RectF::new(
            self.rect.x + inset,
            self.rect.y + inset + height * index as f32,
            self.rect.width - inset * 2.0,
            height,
        )
    }

    fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.len()).find(|&index| self.row(index).contains(x, y))
    }

    /// The pointer moved to (`x`, `y`): what is under it is highlighted. Whether that changed
    /// anything.
    pub fn point_at(&mut self, x: f32, y: f32) -> bool {
        if self.pointer.replace((x, y)) == Some((x, y)) {
            return false;
        }
        let row = self.row_at(x, y);
        self.highlight(row)
    }

    /// A button of the mouse went down at (`x`, `y`): the press that opened the list, or a later
    /// one. Whether it lies on the list; one that does not closes it.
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

    /// The press ended at (`x`, `y`).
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

/// How a button is drawn this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ButtonLook {
    pub hovered: bool,
    /// Its list is open.
    pub open: bool,
    /// Has the keyboard focus (draws the focus ring).
    pub focused: bool,
    /// Recedes: the option does not apply right now.
    pub dimmed: bool,
    /// How much its list hides it, 0 to 1. The list lies right over it and says the same, so
    /// the button gives way to it instead of showing through the glass as a smear.
    pub covered: f32,
}

/// Draws the button: its choice and the chevrons, on a capsule only while it is pointed at or
/// open.
pub(crate) fn draw_button(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    rect: RectF,
    label: &str,
    look: ButtonLook,
    palette: &Palette,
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
        canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, lit * shown));
    }
    if look.focused {
        let ring = with_alpha(palette.blue, shown);
        canvas.stroke_rounded_rect_specular(rect, radius, ring, ring);
    }
    let size = (CHEVRON_BOX * s).round();
    let chip = RectF::new(
        (rect.right() - CHEVRON_PAD * s - size).round(),
        (rect.center_y() - size * 0.5).round(),
        size,
        size,
    );
    let x = rect.x + (BUTTON_PAD * s).round();
    text.draw_text_in_rect(
        canvas,
        label,
        // A hair past its own width, so rounding never cuts it.
        RectF::new(x, rect.y, chip.x - (CHEVRON_GAP - 2.0) * s - x, rect.height),
        FontFace::Regular,
        font_px(s),
        with_alpha(palette.primary, fade),
    );
    canvas.fill_rounded_rect(
        chip,
        (5.0 * s).round(),
        with_alpha(palette.primary, 0.1 * fade),
    );
    let (cx, cy) = (chip.center_x(), chip.center_y());
    let (half_w, rise, gap) = (2.7 * s, 2.6 * s, 1.9 * s);
    fill_sdf(
        canvas,
        chip,
        with_alpha(palette.primary, 0.85 * fade),
        |x, y| {
            // One chevron pointing up, mirrored below.
            let (x, y) = ((x - cx).abs(), (y - cy).abs());
            segment(x, y, 0.0, gap + rise, half_w, gap) - 0.7 * s
        },
    );
}

/// Draws the list over what `canvas` holds, at its opacity.
pub(crate) fn draw_list<Id: Copy>(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    list: &PopupList<Id>,
    glass: GlassProfile,
    palette: &Palette,
    dark: bool,
) {
    let region = RenderClip::from_rect_f(list.region()).intersect(canvas.clip);
    if list.alpha <= 0.0 || region.is_empty() {
        return;
    }
    if list.alpha >= 1.0 {
        draw_open_list(canvas, text, list, glass, palette, dark);
        return;
    }
    // Fades as one thing: the page as it was shows through all of it alike.
    let width = (region.x1 - region.x0) as usize;
    let rows = |stride: usize| {
        (region.y0..region.y1).map(move |y| y as usize * stride + region.x0 as usize)
    };
    let mut page = Vec::with_capacity(width * (region.y1 - region.y0) as usize);
    for from in rows(canvas.width) {
        page.extend_from_slice(&canvas.pixels[from..from + width]);
    }
    draw_open_list(canvas, text, list, glass, palette, dark);
    for (from, page) in rows(canvas.width).zip(page.chunks_exact(width)) {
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
    palette: &Palette,
    dark: bool,
) {
    let (s, rect) = (list.s, list.rect);
    let (radius, _, row_radius) = concentric_menu_radii(s);
    let (wide, tight) = if dark {
        (0x58_000000, 0x40_000000)
    } else {
        (0x2E_000000, 0x1C_000000)
    };
    drop_shadow(canvas, rect, radius, SHADOW * s, 8.0 * s, wide);
    drop_shadow(canvas, rect, radius, 5.0 * s, 1.0 * s, tight);
    // Blurred well past the window's other glass: it lies right over lines of text, which must
    // read as colour only.
    let glass = GlassProfile {
        blur_radius: Some(3.0),
        ..glass
    };
    let tint = if dark { 0xB8_2C2C30 } else { 0xB4_FAFAFC };
    glass_panel(canvas, rect, radius, s, glass, tint);
    glass_rim(
        canvas,
        rect,
        radius,
        palette.panel_rim,
        palette.panel_rim_low,
    );
    for (index, label) in list.labels.iter().enumerate() {
        let row = list.row(index);
        let ink = if list.highlighted == Some(index) {
            canvas.fill_rounded_rect(row, row_radius, palette.blue);
            0xFF_FFFFFF
        } else {
            palette.primary
        };
        if list.checked == Some(index) {
            draw_check(
                canvas,
                row.x + CHECK_COLUMN * 0.5 * s,
                row.center_y(),
                s,
                ink,
            );
        }
        let x = row.x + (CHECK_COLUMN * s).round();
        text.draw_text_in_rect(
            canvas,
            label,
            RectF::new(x, row.y, row.right() - x - 4.0 * s, row.height),
            FontFace::Regular,
            font_px(s),
            ink,
        );
    }
}

/// A check mark centred on (`cx`, `cy`).
fn draw_check(canvas: &mut Canvas<'_>, cx: f32, cy: f32, s: f32, ink: u32) {
    let bounds = RectF::new(cx - 7.0 * s, cy - 7.0 * s, 14.0 * s, 14.0 * s);
    fill_sdf(canvas, bounds, ink, |x, y| {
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
        let labels = vec!["Same as Windows", "English", "Português"];
        PopupList::open((), button, labels, Some(checked), 110.0, BOUNDS, 1.0, now)
    }

    fn center(list: &PopupList<()>, index: usize) -> (f32, f32) {
        let row = list.row(index);
        (row.center_x(), row.center_y())
    }

    #[test]
    fn the_checked_choice_opens_over_the_button_and_the_list_stays_in_bounds() {
        let now = Instant::now();
        for checked in 0..3 {
            let list = open(BUTTON, checked, now);
            assert!((list.row(checked).center_y() - BUTTON.center_y()).abs() <= 1.0);
            // Its label lies over the button's.
            let label = list.row(checked).x + CHECK_COLUMN;
            assert!((label - (BUTTON.x + BUTTON_PAD)).abs() <= 1.0);
            assert!(
                list.covers(BUTTON),
                "the button gives way to the list over it"
            );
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
    fn it_only_fades_in_and_out_and_then_rests() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut list = open(BUTTON, 1, start);
        let place = list.rect;
        let mut last = 0.0;
        for ms in (8..=112).step_by(8) {
            list.step(at(ms));
            assert!(list.alpha >= last, "only ever more of it");
            assert_eq!(list.rect, place, "it neither moves nor grows");
            last = list.alpha;
        }
        assert_eq!(list.alpha, 1.0);
        assert!(!list.is_moving(), "an open list asks for no frames");
        assert!(!list.step(at(200)));

        list.close(at(1000));
        assert!(!list.is_open() && list.is_moving());
        list.step(at(1030));
        assert!(list.alpha > 0.0 && list.alpha < 1.0);
        list.step(at(1061));
        assert!(list.is_gone());
        assert_eq!(list.rect, place);
    }

    #[test]
    fn closed_midway_it_fades_out_from_where_it_was() {
        let start = Instant::now();
        let mut list = open(BUTTON, 1, start);
        list.step(start + Duration::from_millis(50));
        let shown = list.alpha;
        assert!(shown > 0.0 && shown < 1.0);
        list.close(start + Duration::from_millis(50));
        list.step(start + Duration::from_millis(51));
        assert!(list.alpha <= shown);
    }

    #[test]
    fn a_click_leaves_it_open_and_a_drag_picks_on_release() {
        let now = Instant::now();
        let (x, y) = (BUTTON.center_x(), BUTTON.center_y());

        // A click: the release lands on the choice under the pointer but picks nothing.
        let mut list = open(BUTTON, 1, now);
        list.press(x, y, true, now);
        assert_eq!(list.highlighted(), Some(1));
        assert_eq!(
            list.release(x, y, now + Duration::from_millis(80)),
            Release::Keep
        );
        // Then a second click picks.
        let (cx, cy) = center(&list, 2);
        assert!(list.press(cx, cy, false, now));
        assert_eq!(list.release(cx, cy, now), Release::Choose(2));
        // A press away from it is not its own.
        assert!(!list.press(210.0, 700.0, false, now));

        // Press, drag to a choice, let go.
        let mut list = open(BUTTON, 1, now);
        list.press(x, y, true, now);
        let (cx, cy) = center(&list, 0);
        assert!(list.point_at(cx, cy));
        assert_eq!(list.highlighted(), Some(0));
        assert_eq!(list.release(cx, cy, now), Release::Choose(0));

        // Dragged away from the list, it closes with nothing picked.
        let mut list = open(BUTTON, 1, now);
        list.press(x, y, true, now);
        list.point_at(210.0, 700.0);
        assert_eq!(list.highlighted(), None);
        assert_eq!(list.release(210.0, 700.0, now), Release::Dismiss);
    }

    #[test]
    fn the_keyboard_walks_it_and_a_resting_pointer_does_not_take_over() {
        let mut list = open(BUTTON, 1, Instant::now());
        assert!(list.step_highlight(true));
        assert_eq!(list.highlighted(), Some(1), "starts at the checked choice");
        list.step_highlight(true);
        assert!(!list.step_highlight(true), "stops at the last one");
        assert_eq!(list.highlighted(), Some(2));
        list.step_highlight(false);
        list.step_highlight(false);
        assert!(!list.step_highlight(false), "and at the first");

        assert!(list.type_to('p'));
        assert_eq!(list.highlighted(), Some(2));
        assert!(!list.type_to(' ') && !list.type_to('x'));

        let (x, y) = center(&list, 0);
        list.point_at(x, y);
        list.step_highlight(true);
        assert!(!list.point_at(x, y));
        assert_eq!(list.highlighted(), Some(1));
    }
}

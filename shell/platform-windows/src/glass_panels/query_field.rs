//! The search field on top of a card: a capsule with a glass, what is typed and its caret, the
//! ring that says it has the keyboard, and the cross that clears it.

use super::*;

/// How high it is, in points.
pub(super) const FIELD_HEIGHT: f32 = 26.5;

/// Where its parts are, in pixels.
pub(super) struct FieldPlaces {
    pub(super) field: UiRect,
    /// Where the query shows.
    pub(super) room: UiRect,
    /// The button that clears it.
    pub(super) clear: UiRect,
}

impl FieldPlaces {
    pub(super) fn of(field: UiRect, scale: f32, is_empty: bool) -> Self {
        let px = |points: f32| points * scale;
        let end = field.right() - px(if is_empty { 10.0 } else { 22.0 });
        let x = field.x + px(27.5);
        Self {
            field,
            room: UiRect::new(x, field.y, end - x, field.h),
            clear: UiRect::new(field.right() - px(22.0), field.y + px(3.25), px(20.0), px(20.0)),
        }
    }
}

/// How it is now: how much there is of the ring and of the cross, 0 to 1 and a little past it.
pub(super) struct FieldLooks<'a> {
    pub(super) hint: &'a str,
    pub(super) ring: f32,
    pub(super) cross: f32,
    pub(super) has_caret: bool,
    pub(super) clear_is_pressed: bool,
}

/// Where each place between the characters of `text` is, from its start.
pub(super) fn measure_query(c: &PanelCanvas<'_>, text: &str) -> Vec<f32> {
    let ends = text.char_indices().map(|(i, _)| i).chain([text.len()]);
    ends.map(|end| c.measure_text_w(&text[..end], FontRole::Regular)).collect()
}

/// How far the query is slid left: one longer than its room shows its caret.
pub(super) fn query_slid(xs: &[f32], query: &TextField, room: UiRect, scale: f32) -> f32 {
    let caret = xs.get(query.cursor()).copied().unwrap_or(0.0);
    (caret + 3.0 * scale - room.w).max(0.0)
}

/// Which place between two characters is the nearest to `x` on the card.
pub(super) fn place_in_query(
    xs: &[f32],
    query: &TextField,
    room: UiRect,
    scale: f32,
    x: f32,
) -> usize {
    let at = x - room.x + query_slid(xs, query, room, scale);
    let off = |i: usize| (xs[i] - at).abs();
    (0..xs.len()).min_by(|&a, &b| off(a).total_cmp(&off(b))).unwrap_or(0)
}

pub(super) fn draw_query_field(
    c: &mut PanelCanvas<'_>,
    query: &TextField,
    xs: &[f32],
    places: &FieldPlaces,
    looks: &FieldLooks<'_>,
) {
    let s = c.scale;
    let FieldPlaces { field, room, clear } = *places;
    let grey = if c.dark { (100, 100, 100) } else { (174, 174, 176) };
    c.fill_rounded_rect(field, field.h * 0.5, grey, 0.26);
    let there = looks.ring.clamp(0.0, 1.0);
    if there > 0.01 {
        // It closes in on the field.
        let ring = field.inflate((2.0 + 5.0 * (1.0 - looks.ring)) * s);
        c.stroke_rounded_rect(ring, ring.h * 0.5, 4.0 * s, c.accent_rgb(), 0.58 * there);
    }
    let ink = c.text_rgb();
    draw_search_icon(
        c.buf,
        c.w,
        c.h,
        c.ox + field.x + 14.5 * s,
        c.oy + field.y + 15.25 * s,
        s * 0.95,
        ink,
        0.72,
        0.0,
    );
    let slid = query_slid(xs, query, room, s);
    let at = |i: usize| xs.get(i).copied().unwrap_or(0.0) - slid;
    let middle = field.y + 14.0 * s;
    c.clipped(room.inflate(2.0 * s), |c| {
        if query.is_empty() {
            let grey = c.muted_rgb();
            c.draw_text(looks.hint, room, FontRole::Regular, TextAlign::Left, grey, 0.9);
        }
        if let Some((from, to)) = query.selection() {
            let r = UiRect::new(room.x + at(from), middle - 8.0 * s, at(to) - at(from), 16.0 * s);
            c.fill_rounded_rect(r, 2.0 * s, c.accent_rgb(), 0.40);
        }
        let r = UiRect::new(room.x - slid, room.y, room.w + slid, room.h);
        c.draw_text(query.text(), r, FontRole::Regular, TextAlign::Left, ink, 0.98);
        if looks.has_caret {
            let x = (room.x + at(query.cursor()) - 0.5 * s).round();
            let r = UiRect::new(x, middle - 8.0 * s, 2.0 * s, 16.0 * s);
            c.fill_rounded_rect(r, s, c.accent_rgb(), 1.0);
        }
    });
    if looks.cross > 0.05 {
        let at = (clear.cx(), clear.cy());
        let alpha = if looks.clear_is_pressed { 0.75 } else { 0.5 };
        c.fill_circle(at.0, at.1, 7.0 * s * looks.cross, ink, alpha);
        // The cross is cut out of it, as far as one color can.
        let rgb = if c.dark { (40, 42, 42) } else { (240, 244, 244) };
        let side = (9.0 * s).round().max(6.0) as u32;
        let mask = panel_glyphs::symbol_mask(mako_ui::cupertino::XMARK, side);
        c.draw_mask_zoomed(&mask, side, at, looks.cross, rgb, 1.0);
    }
}

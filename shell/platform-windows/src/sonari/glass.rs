//! The toolbar's Liquid Glass, as the Finder's newest toolbar draws it: what is behind, blurred
//! and tinted, a light line one point wide inside along the top and the bottom with a soft glow
//! under each, and a dark hairline outside, strongest at the sides. The sizes and colours are the
//! Finder's (`ToolbarMetrics` and `ToolbarTokens`); this moves to the shared drawing once it
//! lands in `mako_ui`.

use std::collections::HashMap;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::{blend_premul_over, straight_to_premul, with_alpha};
use mako_ui::geom::RectF;
use mako_ui::glass_surface::glass_panel;
use mako_ui::sdf::rounded_rect_sdf;
use shell_core::GlassProfile;
use tidal_glass::math::Vec2;

/// An item's height and a lone button's width, in DIPs.
pub(super) const ITEM: f32 = 36.0;
/// Between two groups.
pub(super) const GAP: f32 = 9.0;
/// From the last item to the window's edge.
pub(super) const EDGE: f32 = 10.0;
/// The line between neighbouring cells.
const DIVIDER: f32 = 19.5;
/// A hovered or pressed pill's inset from its cell.
const WELL_X: f32 = 2.0;
const WELL_Y: f32 = 4.0;
const SHADOW_SPREAD: f32 = 12.0;
const SHADOW_DROP: f32 = 2.0;

/// The colours of the toolbar's glass.
#[derive(Clone, Copy)]
struct Look {
    tint: u32,
    shadow: u32,
    top_line: u32,
    bottom_line: u32,
    edge: u32,
    edge_side: u32,
    top_glow: u32,
    bottom_glow: u32,
    selected: u32,
    divider: u32,
}

impl Look {
    const fn of(dark: bool) -> Self {
        if dark {
            Self {
                tint: 0x12_FFFFFF,
                shadow: 0x00_000000,
                top_line: 0x47_FFFFFF,
                bottom_line: 0x2E_FFFFFF,
                edge: 0x21_000000,
                edge_side: 0x2E_000000,
                top_glow: 0x18_FFFFFF,
                bottom_glow: 0x10_FFFFFF,
                selected: 0x1C_FFFFFF,
                divider: 0x4C_FFFFFF,
            }
        } else {
            Self {
                tint: 0xEB_FFFFFF,
                shadow: 0x09_000000,
                top_line: 0x99_FFFFFF,
                bottom_line: 0x00_FFFFFF,
                edge: 0x03_000000,
                edge_side: 0x04_000000,
                top_glow: 0x00_FFFFFF,
                bottom_glow: 0x00_FFFFFF,
                selected: 0x1A_000000,
                divider: 0x10_000000,
            }
        }
    }
}

/// How strong a toolbar symbol is. Safari has two: the sidebar's, Back, Forward and New Tab are not
/// as strong as the others in light, and a little stronger in dark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Weight {
    Full,
    Soft,
}

/// The ink of a toolbar symbol, which lets a little of the glass through: Safari's own for a button
/// that is `enabled` or not, in a window that is in `front` or behind.
pub(super) fn ink(dark: bool, weight: Weight, enabled: bool, front: bool) -> u32 {
    let much = match (dark, front, enabled) {
        (false, true, true) if weight == Weight::Full => 0.87,
        (false, true, true) => 0.70,
        (false, true, false) => 0.25,
        (false, false, true) => 0.26,
        (false, false, false) => 0.10,
        (true, true, true) if weight == Weight::Full => 0.85,
        (true, true, true) => 0.905,
        (true, true, false) => 0.34,
        (true, false, true) if weight == Weight::Full => 0.26,
        (true, false, true) => 0.32,
        (true, false, false) => 0.19,
    };
    with_alpha(if dark { 0xFF_FFFFFF } else { 0xFF_000000 }, much)
}

/// The ink of the symbols in the address field, Safari's own too. They stay as they are while the
/// window is behind.
pub(super) fn field_ink(dark: bool) -> u32 {
    if dark { with_alpha(0xFF_FFFFFF, 0.865) } else { with_alpha(0xFF_000000, 0.49) }
}

/// The ink of a symbol in the sidebar, stronger than the toolbar's as in Safari, and of the small
/// chevron at the end of a line.
pub(super) fn side_ink(dark: bool) -> (u32, u32) {
    let whole = if dark { 0xFF_FFFFFF } else { 0xFF_000000 };
    (with_alpha(whole, 0.92), with_alpha(whole, 0.53))
}

/// The glass of a toolbar item over `rect` (a capsule when `radius` is half its height).
pub(super) fn draw(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, glass: GlassProfile, dark: bool, s: f32) {
    let look = Look::of(dark);
    // Bent along the bevel but with none of the broad bevel light other glass has.
    let mut body = glass;
    body.rim_light_intensity = 0.0;
    glass_panel(canvas, rect, radius, s, body, look.tint);
    // After the body, which would otherwise blur it in along its edge.
    if look.shadow >> 24 != 0 {
        canvas.draw_rounded_shadow(rect, radius, SHADOW_SPREAD * s, SHADOW_DROP * s, look.shadow);
    }
    edges(canvas, rect, radius, &look, s);
}

/// The lines along an item's edge.
fn edges(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, look: &Look, s: f32) {
    let line = s.max(1.0);
    let glow = 4.0 * s;
    let edge = s.max(1.0);
    let reach = edge + 1.0;
    let bounds = ClipRect::from_rect_f(RectF::new(
        rect.x - reach,
        rect.y - reach,
        rect.width + reach * 2.0,
        rect.height + reach * 2.0,
    ))
    .intersect(canvas.clip);
    if bounds.is_empty() {
        return;
    }
    let deep = glow.max(line) + 1.0;
    let (cx, cy) = (rect.center_x(), rect.center_y());
    let (half_w, half_h) = (rect.width * 0.5, rect.height * 0.5);
    let r = radius.min(half_w).min(half_h);
    // Coverage of the band `[a, b]` of distance by the pixel whose middle is at `d`.
    let band = |d: f32, a: f32, b: f32| ((d + 0.5).min(b) - (d - 0.5).max(a)).clamp(0.0, 1.0);
    let alpha = |c: u32| (c >> 24) as f32 / 255.0;
    for y in bounds.y0..bounds.y1 {
        let py = y as f32 + 0.5;
        // Rows clear of the rounded ends have an interior run the lines never reach.
        let skip = if (py - cy).abs() < half_h - deep {
            (half_w - r.max(deep)).max(0.0) - 1.0
        } else {
            0.0
        };
        let row = y as usize * canvas.width;
        for x in bounds.x0..bounds.x1 {
            let px = x as f32 + 0.5;
            if skip > 0.0 && (px - cx).abs() < skip {
                continue;
            }
            let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
            let top = (-ny).max(0.0).powi(2);
            let bottom = ny.max(0.0).powi(2);
            // Lays `color`'s own hue at opacity `a` over the pixel.
            let mut paint = |color: u32, a: f32| {
                if a > 0.002 {
                    let index = row + x as usize;
                    canvas.pixels[index] =
                        blend_premul_over(canvas.pixels[index], straight_to_premul(with_alpha(color | 0xFF00_0000, a)));
                }
            };
            if d > -0.5 {
                let outside = band(d, 0.0, edge);
                if outside > 0.0 {
                    let side = nx.abs();
                    let a = alpha(look.edge) * (1.0 - side) + alpha(look.edge_side) * side;
                    paint(look.edge_side, outside * a);
                }
            }
            if d < 0.5 {
                let depth = -d;
                let lit = band(depth, 0.0, line);
                let soft = (1.0 - depth / glow).clamp(0.0, 1.0).powi(2);
                paint(look.top_line, alpha(look.top_line) * lit * top);
                paint(look.bottom_line, alpha(look.bottom_line) * lit * bottom);
                paint(look.top_glow, alpha(look.top_glow) * soft * top);
                paint(look.bottom_glow, alpha(look.bottom_glow) * soft * bottom);
            }
        }
    }
}

/// The pill under a hovered or pressed cell of a capsule: `hover` and `press` are its springs.
pub(super) fn well(canvas: &mut Canvas<'_>, cell: RectF, hover: f32, press: f32, dark: bool, s: f32) {
    let amount = 0.5 * hover.clamp(0.0, 1.0) + 0.9 * press.clamp(0.0, 1.2);
    if amount <= 0.001 {
        return;
    }
    let (ix, iy) = ((WELL_X * s).round(), (WELL_Y * s).round());
    let rect = RectF::new(cell.x + ix, cell.y + iy, (cell.width - ix * 2.0).max(1.0), (cell.height - iy * 2.0).max(1.0));
    let selected = Look::of(dark).selected;
    let radius = rect.width.min(rect.height) * 0.5;
    canvas.fill_rounded_rect(rect, radius, with_alpha(selected, amount.min(2.0)));
    if dark {
        // A touch of light along its top.
        canvas.stroke_rounded_rect_specular(rect, radius, with_alpha(selected, (amount * 0.5).min(1.0)), 0);
    }
}

/// The light under one of the two controls that share a capsule: all of `cell`, with no room left
/// round it, as Safari has them (5% of black under the pointer, 10% pressed or with its menu open).
pub(super) fn whole_well(canvas: &mut Canvas<'_>, cell: RectF, hover: f32, press: f32, dark: bool) {
    let amount = (0.5 * hover.clamp(0.0, 1.0) + press.clamp(0.0, 1.0)).min(1.0);
    if amount <= 0.001 {
        return;
    }
    let radius = cell.width.min(cell.height) * 0.5;
    canvas.fill_rounded_rect(cell, radius, with_alpha(Look::of(dark).selected, amount));
}

/// A capsule full of one colour, `shown` as much as that, with the light line of the others along
/// its edge.
pub(super) fn full(canvas: &mut Canvas<'_>, rect: RectF, fill: u32, shown: f32) {
    let radius = rect.height * 0.5;
    canvas.fill_rounded_rect(rect, radius, with_alpha(fill, shown));
    let line = with_alpha(0x4D_FFFFFF, shown * (fill >> 24) as f32 / 255.0);
    canvas.stroke_rounded_rect_specular(rect, radius, line, line);
}

/// The line between two cells, at `x`, centred on `cy`.
pub(super) fn divider(canvas: &mut Canvas<'_>, x: f32, cy: f32, dark: bool, s: f32) {
    let h = (DIVIDER * s).round();
    let w = s.round().max(1.0);
    canvas.fill_rect(RectF::new((x - w * 0.5).round(), (cy - h * 0.5).round(), w, h), Look::of(dark).divider);
}

/// A floating panel's own colour over its glass: what is behind shows through, blurred.
pub(super) fn popover_fill(dark: bool) -> u32 {
    if dark { 0xB8_26262A } else { 0xC4_FAFAFC }
}

/// A floating panel with no glass of the Dock's under it (`GlassLayer`), over the system's blur.
pub(super) fn panel_body(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, dark: bool, s: f32) {
    panel_shadow(canvas, rect, radius, dark, s);
    canvas.clear_rounded_rect(rect, radius);
    canvas.fill_rounded_rect(rect, radius, popover_fill(dark));
    panel_edge(canvas, rect, radius, dark, s);
}

/// The glass under `panel` (in the window) of a layer drawn at `layer` (in the window).
pub(super) fn panel_glass(panel: RectF, layer: RectF, radius: f32) -> crate::comp_backdrop::PanelGlass {
    crate::comp_backdrop::PanelGlass {
        x: panel.x - layer.x,
        y: panel.y - layer.y,
        width: panel.width,
        height: panel.height,
        radius,
    }
}

/// The margin a floating panel's layer keeps around it for its shadow, in DIPs.
pub(super) const SHADOW_PAD: f32 = 44.0;

/// The shadow under a floating panel (an alert, a popover): on a dark one what Mako's own pop-up
/// lists cast, on a light one what Safari's popovers do, light enough for the line round them to
/// be seen.
pub(super) fn panel_shadow(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, dark: bool, s: f32) {
    if dark {
        canvas.drop_shadow(rect, radius, 26.0 * s, 8.0 * s, 0x58_000000);
        canvas.drop_shadow(rect, radius, 5.0 * s, 1.0 * s, 0x40_000000);
        return;
    }
    let half = Vec2::new(rect.width * 0.5, rect.height * 0.5);
    let radius = radius.clamp(0.0, half.x.min(half.y));
    let (reach, drop) = (LIGHT_REACH * s, LIGHT_DROP * s);
    let room = RectF::new(rect.x - reach, rect.y - reach, rect.width + reach * 2.0, rect.height + reach * 2.0 + drop);
    let clip = ClipRect::from_rect_f(room).intersect(canvas.clip);
    let away = |x: f32, y: f32| tidal_glass::math::sdf_continuous_rect_with_grad(Vec2::new(x, y), half, radius).0;
    for y in clip.y0..clip.y1 {
        let py = y as f32 + 0.5 - rect.center_y();
        let mut x = clip.x0;
        while x < clip.x1 {
            let px = x as f32 + 0.5 - rect.center_x();
            // None under the glass itself, which it would darken.
            if px.abs() < half.x - radius * 2.0 - 1.0 && py.abs() < half.y - 1.0 {
                x = ((rect.center_x() + half.x - radius * 2.0 - 1.0).floor() as i32).max(x + 1);
                continue;
            }
            let outside = (away(px, py) + 0.5).clamp(0.0, 1.0);
            if outside > 0.0 {
                let near = (1.0 - away(px, py - drop) / reach).clamp(0.0, 1.0 + LIGHT_DROP / LIGHT_REACH);
                let much = LIGHT_SHADE * near * near * outside;
                if much > 0.002 {
                    canvas.blend_pixel(x, y, straight_to_premul(with_alpha(0xFF_000000, much)));
                }
            }
            x += 1;
        }
    }
}

/// How dark a light panel's shadow is at its sides, how far it reaches and how much lower than the
/// panel it lies, in DIPs.
const LIGHT_SHADE: f32 = 0.115;
const LIGHT_REACH: f32 = 17.0;
const LIGHT_DROP: f32 = 3.9;

/// What the edge of a floating panel lays on a pixel `d` out from it, as measured on Safari's
/// popovers and macOS 27's menus: how much black, in one fine line all round it, and how much
/// white, in the light just inside.
pub(super) fn edge_at(d: f32, dark: bool, s: f32) -> (f32, f32) {
    let band = |from: f32, to: f32| ((d + 0.5).min(to) - (d - 0.5).max(from)).clamp(0.0, 1.0);
    let fine = (0.5 * s).round().max(1.0);
    let line = band(0.0, fine) * if dark { 0.80 } else { 0.29 };
    // One bright pixel and a softer one on light glass; one fainter on dark glass.
    let one = s.round().max(1.0);
    let lit = if dark { 0.30 * band(-one, 0.0) } else { 0.45 * band(-one, 0.0) + 0.22 * band(-2.0 * one, -one) };
    (line, lit)
}

/// The edge of a floating panel, over its fill: a dark line around it and light inside it, which
/// set it off from whatever is behind, white or black.
pub(super) fn panel_edge(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, dark: bool, s: f32) {
    let half = Vec2::new(rect.width * 0.5, rect.height * 0.5);
    let radius = radius.clamp(0.0, half.x.min(half.y));
    let near = 2.0 * s.round().max(1.0) + 1.0;
    let span = tidal_glass::math::continuous_corner_span(half, radius).max(near);
    let clip = ClipRect::from_rect_f(RectF::new(rect.x - near, rect.y - near, rect.width + near * 2.0, rect.height + near * 2.0)).intersect(canvas.clip);
    for y in clip.y0..clip.y1 {
        let py = y as f32 + 0.5 - rect.center_y();
        let mut x = clip.x0;
        while x < clip.x1 {
            let px = x as f32 + 0.5 - rect.center_x();
            // Nothing lies on the middle of it: on to where its other side begins.
            if px.abs() < half.x - span && py.abs() < half.y - near {
                x = ((rect.center_x() + half.x - span).floor() as i32).max(x + 1);
                continue;
            }
            let (d, _) = tidal_glass::math::sdf_continuous_rect_with_grad(Vec2::new(px, py), half, radius);
            lay_edge(canvas, x, y, d, dark, s);
            x += 1;
        }
    }
}

/// The edge of a panel at one pixel, `d` out from it.
pub(super) fn lay_edge(canvas: &mut Canvas<'_>, x: i32, y: i32, d: f32, dark: bool, s: f32) {
    let (line, lit) = edge_at(d, dark, s);
    for (rgb, much) in [(0xFF_000000, line), (0xFF_FFFFFF, lit)] {
        if much > 0.002 {
            canvas.blend_pixel(x, y, straight_to_premul(with_alpha(rgb, much)));
        }
    }
}

/// Toolbar symbols drawn with their ink a set size, as the Finder measures them.
#[derive(Default)]
pub(super) struct Fitted(HashMap<(char, u32), Vec<u8>>);

impl Fitted {
    /// `symbol` centred on `(cx, cy)`, its ink `ink_dip` DIPs along its longer side.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(&mut self, canvas: &mut Canvas<'_>, symbol: char, ink_dip: f32, cx: f32, cy: f32, argb: u32, s: f32) {
        let side = ((ink_dip * s).round() as u32).clamp(6, 96) + 1;
        // An em well past the square: `mask_at` shrinks it until the ink fills the room.
        let mask = self
            .0
            .entry((symbol, side))
            .or_insert_with(|| mako_ui::cupertino::mask_at(symbol, side, side as f32 * 4.0));
        canvas.blit_centered_mask(mask, cx, cy, argb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_toolbar_symbol_fades_when_it_is_disabled_or_the_window_is_behind() {
        for dark in [false, true] {
            for weight in [Weight::Full, Weight::Soft] {
                let much = |enabled, front| ink(dark, weight, enabled, front) >> 24;
                assert!(much(true, true) > much(false, true) * 2, "disabled: {dark} {weight:?}");
                assert!(much(true, true) > much(true, false) * 2, "behind: {dark} {weight:?}");
                assert!(much(true, false) > much(false, false), "both: {dark} {weight:?}");
            }
        }
        // Over Safari's own capsules: 33 and 76 on white, 222 and 238 on its dark grey.
        let over = |ink: u32, under: f32| {
            let a = (ink >> 24) as f32 / 255.0;
            (ink & 0xFF) as f32 * a + under * (1.0 - a)
        };
        for (dark, weight, under, safari) in [
            (false, Weight::Full, 255.0, 33.0),
            (false, Weight::Soft, 255.0, 76.0),
            (true, Weight::Full, 40.0, 222.0),
            (true, Weight::Soft, 40.0, 235.0),
        ] {
            let ours = over(ink(dark, weight, true, true), under);
            assert!((ours - safari).abs() <= 3.0, "{dark} {weight:?}: {ours} for {safari}");
        }
    }

    #[test]
    fn a_panels_shadow_fades_smoothly_and_reaches_no_further() {
        let (w, h) = (200usize, 200usize);
        let mut px = vec![0u32; w * h];
        {
            let mut canvas = Canvas::new(&mut px, w, h);
            panel_shadow(&mut canvas, RectF::new(60.0, 60.0, 80.0, 60.0), 12.0, true, 1.0);
        }
        let alpha = |x: usize, y: usize| (px[y * w + x] >> 24) as i32;
        // Straight down from the panel's foot: each pixel no darker than the one above it, and
        // no jump between neighbours.
        for y in 122..190 {
            assert!(alpha(100, y + 1) <= alpha(100, y), "fading at {y}");
            assert!(alpha(100, y) - alpha(100, y + 1) <= 24, "no band ending in a step at {y}");
        }
        assert!(alpha(100, 122) > 40, "dark by the panel: {}", alpha(100, 122));
        assert!(alpha(100, 190) < 8, "gone by the margin: {}", alpha(100, 190));
    }

    #[test]
    fn a_light_panels_shadow_is_safaris() {
        let (w, h) = (300usize, 300usize);
        let mut px = vec![0u32; w * h];
        let rect = RectF::new(60.0, 60.0, 180.0, 180.0);
        {
            let mut canvas = Canvas::new(&mut px, w, h);
            panel_shadow(&mut canvas, rect, 20.0, false, 1.0);
        }
        let dark = |x: usize, y: usize| (px[y * w + x] >> 24) as f32 / 255.0;
        // What Safari's leaves of a light page 1, 5 and 10 points out: at its side, over it and
        // under it (where the line is, the first is a point further).
        for (at, want) in [
            ([dark(59, 150), dark(55, 150), dark(50, 150)], [0.103, 0.062, 0.021]),
            ([dark(150, 59), dark(150, 55), dark(150, 50)], [0.063, 0.027, 0.008]),
            ([dark(150, 240), dark(150, 244), dark(150, 249)], [0.158, 0.112, 0.051]),
        ] {
            for (at, want) in at.into_iter().zip(want) {
                assert!((at - want).abs() < 0.012, "{at} for {want}");
            }
        }
        assert_eq!(dark(150, 150), 0.0, "and none under the glass");
        assert_eq!(dark(150, 238), 0.0);
    }

    #[test]
    fn a_panel_stands_out_on_white_and_on_black_as_safaris_do() {
        // What Safari's popover reads across its left side over a light page: the line, then the
        // light inside; and the same on each of the four sides.
        for (dark, page, line) in [(false, 0xFF_D9D8CDu32, 0x9A), (true, 0xFF_3A3A3Cu32, 0x0C)] {
            let (w, h) = (120usize, 100usize);
            let mut px = vec![page; w * h];
            let rect = RectF::new(20.0, 20.0, 80.0, 60.0);
            let fill = if dark { 0xFF_2A2A2E } else { 0xFF_EFF5F3 };
            {
                let mut canvas = Canvas::new(&mut px, w, h);
                canvas.fill_rounded_rect(rect, 16.0, fill);
                panel_edge(&mut canvas, rect, 16.0, dark, 1.0);
            }
            let red = |x: usize, y: usize| ((px[y * w + x] >> 16) & 0xFF) as i32;
            let inside = (fill >> 16 & 0xFF) as i32;
            for (out, first, second) in [
                (red(19, 50), red(20, 50), red(23, 50)),
                (red(100, 50), red(99, 50), red(96, 50)),
                (red(60, 19), red(60, 20), red(60, 23)),
                (red(60, 80), red(60, 79), red(60, 76)),
            ] {
                assert!((out - line).abs() <= 3, "the dark line: {out} for {line}");
                assert!(first > inside + 5, "light inside it: {first} on {inside}");
                assert_eq!(second, inside, "and nothing further in");
            }
            assert_eq!(px[50 * w + 17], page, "nor further out");
        }
    }

    #[test]
    fn the_capsule_reads_as_the_finders_does() {
        // The band of the Finder's dark toolbar, and what a capsule reads over it.
        let (w, h) = (100usize, 52usize);
        let mut px = vec![0xFF_1C1C1Eu32; w * h];
        {
            let mut canvas = Canvas::new(&mut px, w, h);
            draw(&mut canvas, RectF::new(14.0, 8.0, 72.0, 36.0), 18.0, GlassProfile::default(), true, 1.0);
        }
        let red = |x: usize, y: usize| ((px[y * w + x] >> 16) & 0xFF) as i32;
        assert!((red(50, 26) - 44).abs() <= 2, "the fill: {}", red(50, 26));
        assert!(red(50, 8) >= 100, "a bright line along the top: {}", red(50, 8));
        assert!(red(50, 43) >= 75, "and one along the bottom: {}", red(50, 43));
        assert!(red(50, 43) < red(50, 8), "the top one brighter");
        assert!((red(14, 26) - 44).abs() <= 4, "no line at the ends: {}", red(14, 26));
    }
}

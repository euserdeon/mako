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
    ink: u32,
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
                ink: 0xFF_FFFFFF,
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
                ink: 0xFF_1D1D22,
            }
        }
    }
}

/// The ink of a toolbar symbol, full or as a disabled button shows it.
pub(super) fn ink(dark: bool, enabled: bool) -> u32 {
    let ink = Look::of(dark).ink;
    if enabled { ink } else { with_alpha(ink, 0.3) }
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

/// The shadow under a floating panel (an alert, a popover): the one Mako's own pop-up lists
/// cast, so every floating thing on the screen is shaded alike.
pub(super) fn panel_shadow(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, dark: bool, s: f32) {
    let (wide, contact) = if dark { (0x58_000000, 0x40_000000) } else { (0x2E_000000, 0x1C_000000) };
    canvas.drop_shadow(rect, radius, 26.0 * s, 8.0 * s, wide);
    canvas.drop_shadow(rect, radius, 5.0 * s, 1.0 * s, contact);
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

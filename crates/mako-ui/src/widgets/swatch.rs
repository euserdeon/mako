//! Color swatches (including the procedural HSV multicolor wheel) and concentric selection rings.

use shell_core::AccentColor;

use crate::canvas::{Canvas, ClipRect as RenderClip};
use crate::color::{blend_premul_over, color_argb, straight_to_premul, with_alpha};
use crate::geom::RectF;
use crate::sdf::rounded_rect_sdf;
use crate::tokens::ThemeTokens;

/// Draws a circular color dot for `accent` (solid or HSV multicolor wheel).
pub fn draw_color_dot(canvas: &mut Canvas<'_>, cx: f32, cy: f32, radius: f32, accent: AccentColor) {
    if accent == AccentColor::Multicolor {
        draw_multicolor(canvas, cx, cy, radius);
    } else {
        canvas.fill_circle(cx, cy, radius, 0xFF00_0000 | accent.rgb());
    }
}

/// Draws a complete Golden Gate swatch with selected ring, hover halo, and keyboard focus halo.
#[allow(clippy::too_many_arguments)]
pub fn draw_swatch(
    canvas: &mut Canvas<'_>,
    cx: f32,
    cy: f32,
    accent: AccentColor,
    selected: bool,
    hovered: bool,
    focused: bool,
    tokens: &ThemeTokens,
    s: f32,
) {
    if selected {
        canvas.fill_circle(cx, cy, (9.0 * s).round(), tokens.blue);
        canvas.fill_circle(cx, cy, (7.6 * s).round(), tokens.card);
    } else if hovered {
        canvas.fill_circle(cx, cy, (8.6 * s).round(), with_alpha(tokens.blue, 0.30));
    }
    let radius = (6.8 * s).round();
    draw_color_dot(canvas, cx, cy, radius, accent);
    if focused {
        let ring_r = if selected { (9.5 * s).round() } else { radius };
        canvas.focus_ring(
            RectF::new(cx - ring_r, cy - ring_r, ring_r * 2.0, ring_r * 2.0),
            ring_r,
            with_alpha(tokens.blue, 0.75),
            s,
        );
    }
}

/// Draws an analytic concentric selection/hover/focus ring with a small gap around a rounded
/// thumbnail tile, matching macOS System Settings picture choices.
#[allow(clippy::too_many_arguments)]
pub fn draw_thumbnail_ring(
    canvas: &mut Canvas<'_>,
    tile: RectF,
    radius: f32,
    selected: bool,
    hovered: bool,
    focused: bool,
    tokens: &ThemeTokens,
    s: f32,
) {
    if focused {
        let focus_tile = if selected {
            RectF::new(
                tile.x - 3.0 * s,
                tile.y - 3.0 * s,
                tile.width + 6.0 * s,
                tile.height + 6.0 * s,
            )
        } else {
            tile
        };
        let focus_r = if selected { radius + 3.0 * s } else { radius };
        canvas.focus_ring(focus_tile, focus_r, with_alpha(tokens.blue, 0.75), s);
        if !selected {
            return;
        }
    }
    let (color, inner, outer) = if selected {
        (tokens.blue, 1.5 * s, 4.5 * s)
    } else if hovered {
        (with_alpha(tokens.secondary, 0.45), 1.5 * s, 3.0 * s)
    } else {
        return;
    };
    let area = canvas.clip.intersect(RenderClip::from_rect_f(RectF::new(
        tile.x - (outer + 1.0),
        tile.y - (outer + 1.0),
        tile.width + (outer + 1.0) * 2.0,
        tile.height + (outer + 1.0) * 2.0,
    )));
    for y in area.y0.max(0)..area.y1 {
        // The ring lies outside the tile: a row skips all of it but the corners.
        let cy = y as f32 + 0.5;
        let inside = if cy > tile.y + radius && cy < tile.bottom() - radius {
            tile.x..tile.right()
        } else if cy > tile.y && cy < tile.bottom() {
            tile.x + radius..tile.right() - radius
        } else {
            0.0..0.0
        };
        for x in area.x0.max(0)..area.x1 {
            if inside.contains(&(x as f32 + 0.5)) {
                continue;
            }
            let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, cy, tile, radius);
            let coverage = (d - inner + 0.5).min(outer - d + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(color, coverage)));
            }
        }
    }
}

fn draw_multicolor(canvas: &mut Canvas<'_>, cx: f32, cy: f32, radius: f32) {
    let bounds = canvas.clip.intersect(RenderClip::from_rect_f(RectF::new(
        cx - radius - 1.0,
        cy - radius - 1.0,
        (radius + 1.0) * 2.0,
        (radius + 1.0) * 2.0,
    )));
    for y in bounds.y0.max(0)..bounds.y1 {
        for x in bounds.x0.max(0)..bounds.x1 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let cov = (0.5 - (dist - radius)).clamp(0.0, 1.0);
            if cov <= 1e-3 {
                continue;
            }
            let hue = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0);
            let (r, g, b) = hsv_to_rgb(hue, 0.85, 0.98);
            let src = straight_to_premul(color_argb(r, g, b, cov));
            let idx = y as usize * canvas.width + x as usize;
            canvas.pixels[idx] = blend_premul_over(canvas.pixels[idx], src);
        }
    }
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h6 = h * 6.0;
    let i = h6.floor() as i32;
    let f = h6 - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - f * s);
    let t = v * (1.0 - (1.0 - f) * s);
    match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_focus_ring_uses_accent_blue_distinct_from_hover() {
        let tokens = ThemeTokens::light();
        let tile = RectF::new(16.0, 16.0, 48.0, 32.0);
        let render = |hovered: bool, focused: bool| {
            let mut pixels = vec![tokens.card; 80 * 64];
            let mut canvas = Canvas::new(&mut pixels, 80, 64);
            draw_thumbnail_ring(&mut canvas, tile, 8.0, false, hovered, focused, &tokens, 1.0);
            pixels
        };
        let hovered_px = render(true, false);
        let focused_px = render(false, true);
        assert_ne!(
            hovered_px, focused_px,
            "keyboard focus ring must be visually distinct from muted hover ring"
        );
        // Pixel right outside the top edge (y=14, x=40) should carry accent blue when focused.
        let sample = focused_px[14 * 80 + 40];
        let b = (sample & 0xFF) as i32;
        let r = ((sample >> 16) & 0xFF) as i32;
        assert!(b - r > 40, "expected accent blue focus pixel, got {sample:08X}");
    }
}

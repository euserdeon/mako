//! Marks Sonari draws itself rather than taking from the symbol font, so that they can move:
//! - rings and arcs, for progress and loading;
//! - strokes;
//! - the reload arrow, which turns once when the page is reloaded.

use mako_ui::canvas::Canvas;
use mako_ui::color::{straight_to_premul, with_alpha};

const TAU: f32 = std::f32::consts::TAU;

/// Draws an arc of a ring centred on `(cx, cy)`, from turn `from` to turn `to`, with round ends.
/// A turn of 0 is at the top, and the arc runs clockwise. `to - from` of 1 draws the whole ring.
#[allow(clippy::too_many_arguments)]
pub(super) fn ring(canvas: &mut Canvas<'_>, cx: f32, cy: f32, radius: f32, thick: f32, from: f32, to: f32, argb: u32) {
    let span = (to - from).clamp(0.0, 1.0);
    if span <= 0.0005 || argb >> 24 == 0 || radius <= 0.5 {
        return;
    }
    let half = thick * 0.5;
    let reach = radius + half + 1.5;
    let (x0, x1) = ((cx - reach).floor() as i32, (cx + reach).ceil() as i32);
    let (y0, y1) = ((cy - reach).floor() as i32, (cy + reach).ceil() as i32);
    let whole = span >= 0.9995;
    let ends = [at_turn(cx, cy, radius, from), at_turn(cx, cy, radius, from + span)];
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = (px - cx, py - cy);
            let d = (dx * dx + dy * dy).sqrt();
            let band = (half - (d - radius).abs() + 0.5).clamp(0.0, 1.0);
            let cover = if whole {
                band
            } else {
                let turn = (dx.atan2(-dy) / TAU).rem_euclid(1.0);
                let inside = (turn - from).rem_euclid(1.0) <= span;
                let caps = ends
                    .iter()
                    .map(|&(ex, ey)| (half - ((px - ex).powi(2) + (py - ey).powi(2)).sqrt() + 0.5).clamp(0.0, 1.0))
                    .fold(0.0f32, f32::max);
                if inside { band.max(caps) } else { caps }
            };
            if cover > 0.002 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(argb, cover)));
            }
        }
    }
}

/// The point at turn `turn` of a circle (0 at the top, clockwise).
fn at_turn(cx: f32, cy: f32, radius: f32, turn: f32) -> (f32, f32) {
    let a = turn * TAU;
    (cx + radius * a.sin(), cy - radius * a.cos())
}

/// A stroke from `a` to `b`, `thick` wide with round ends.
pub(super) fn stroke(canvas: &mut Canvas<'_>, a: (f32, f32), b: (f32, f32), thick: f32, argb: u32) {
    let half = thick * 0.5;
    let x0 = (a.0.min(b.0) - half - 1.0).floor() as i32;
    let x1 = (a.0.max(b.0) + half + 1.0).ceil() as i32;
    let y0 = (a.1.min(b.1) - half - 1.0).floor() as i32;
    let y1 = (a.1.max(b.1) + half + 1.0).ceil() as i32;
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let len = (abx * abx + aby * aby).max(1e-6);
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5 - a.0, y as f32 + 0.5 - a.1);
            let t = ((px * abx + py * aby) / len).clamp(0.0, 1.0);
            let (qx, qy) = (px - abx * t, py - aby * t);
            let cover = (half - (qx * qx + qy * qy).sqrt() + 0.5).clamp(0.0, 1.0);
            if cover > 0.002 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(argb, cover)));
            }
        }
    }
}

/// The reload arrow, drawn to the numbers of the `arrow.clockwise` symbol: a circle 0.275 of
/// `size` round with strokes 0.0625 wide, its centre 0.07 below the middle, open from the top to
/// a quarter turn, its head at the top pointing clockwise. `turned` turns it (1 is a whole turn).
pub(super) fn reload(canvas: &mut Canvas<'_>, cx: f32, cy: f32, size: f32, turned: f32, argb: u32) {
    let radius = size * 0.275;
    let thick = (size * 0.0625).max(1.3);
    let (ox, oy) = (cx, cy + size * 0.07);
    let end = 1.0 + turned;
    ring(canvas, ox, oy, radius, thick, 0.24 + turned, end, argb);
    let a = end * TAU;
    let along = (a.cos(), a.sin());
    let out = (a.sin(), -a.cos());
    let top = at_turn(ox, oy, radius, end);
    let tip = (
        top.0 + along.0 * size * 0.12 + out.0 * size * 0.035,
        top.1 + along.1 * size * 0.12 + out.1 * size * 0.035,
    );
    stroke(canvas, top, tip, thick, argb);
    let arm = size * 0.15;
    for (outward, back) in [(arm, arm), (-arm * 1.25, arm)] {
        let wing = (tip.0 - along.0 * back + out.0 * outward, tip.1 - along.1 * back + out.1 * outward);
        stroke(canvas, tip, wing, thick, argb);
    }
}

/// A loading arc: a third of a ring at `phase` (a turn that runs on while it loads).
pub(super) fn spinner(canvas: &mut Canvas<'_>, cx: f32, cy: f32, radius: f32, thick: f32, phase: f32, argb: u32) {
    // The arc breathes as it turns, as Chrome's and Safari's do.
    let breath = 0.22 + 0.12 * (phase * TAU * 2.0).sin().abs();
    ring(canvas, cx, cy, radius, thick, phase, phase + breath, argb);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_fills_as_far_as_it_is_told_clockwise_from_the_top() {
        let (w, h) = (40usize, 40usize);
        let mut px = vec![0u32; w * h];
        let mut canvas = Canvas::new(&mut px, w, h);
        ring(&mut canvas, 20.0, 20.0, 14.0, 3.0, 0.0, 0.25, 0xFF_0A84FF);
        let at = |x: usize, y: usize| px[y * w + x] >> 24;
        assert!(at(27, 8) > 100, "the first quarter is drawn, at the top right");
        assert!(at(8, 27) == 0, "the bottom left is not");
    }

    #[test]
    fn the_reload_arrow_is_open_at_the_top_and_turns() {
        let (w, h) = (40usize, 40usize);
        let ink = |turned: f32| {
            let mut px = vec![0u32; w * h];
            let mut canvas = Canvas::new(&mut px, w, h);
            reload(&mut canvas, 20.0, 20.0, 36.0, turned, 0xFF_FFFFFF);
            px
        };
        let still = ink(0.0);
        let alpha = |px: &[u32], x: usize, y: usize| px[y * w + x] >> 24;
        // Its circle: 9.9 round, its centre 2.5 below the middle.
        assert!(alpha(&still, 10, 22) > 100, "its circle on the left");
        assert!(alpha(&still, 30, 22) > 100, "and on the right");
        assert!(alpha(&still, 20, 32) > 100, "and at the bottom");
        assert!(alpha(&still, 27, 15) < 40, "open at the top right");
        let half = ink(0.5);
        assert!(alpha(&half, 27, 15) > 100, "half a turn closes it there and opens it below");
        let whole = ink(1.0);
        let most = whole.iter().zip(&still).map(|(a, b)| (a >> 24).abs_diff(b >> 24)).max().unwrap_or(0);
        assert!(most <= 8, "a whole turn ends where it began ({most})");
    }
}

//! The symbols of the Tab Groups, drawn as shapes at the sizes they have in Safari.

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::sdf::rounded_rect_sdf;

use super::marks::stroke;

/// "Add Tab Group": two squares, a plus in the one in front. Measured in Safari 26 at 100%: 17.8 by
/// 17.2, the squares 13.8 wide, a gap between them.
pub(super) fn add_group(canvas: &mut Canvas<'_>, cx: f32, cy: f32, argb: u32, s: f32) {
    let (x, y) = (cx - 8.9 * s, cy - 8.6 * s);
    let half = 0.7 * s;
    // By the middle of their lines.
    let front = RectF::new(x + 4.0 * s + half, y + 4.0 * s + half, 13.8 * s - half * 2.0, 13.2 * s - half * 2.0);
    let back = RectF::new(x + half, y + half, 13.4 * s - half * 2.0, 13.0 * s - half * 2.0);
    let (round, gap) = (2.6 * s, 1.5 * s);
    let bounds = RectF::new(x - 1.0, y - 1.0, 17.8 * s + 2.0, 17.2 * s + 2.0);
    canvas.fill_sdf(bounds, argb, |px, py| {
        let f = rounded_rect_sdf(px, py, front, round).0;
        let b = rounded_rect_sdf(px, py, back, round).0;
        // The one behind stops before the one in front.
        (f.abs() - half).min((b.abs() - half).max(half + gap - f))
    });
    let arm = 3.1 * s;
    let (px, py) = (front.center_x(), front.center_y());
    stroke(canvas, (px - arm, py), (px + arm, py), 1.4 * s, argb);
    stroke(canvas, (px, py - arm), (px, py + arm), 1.4 * s, argb);
}

/// The "…" of a line under the pointer: a full circle, 13 across, with three dots left out of it.
pub(super) fn more(canvas: &mut Canvas<'_>, cx: f32, cy: f32, argb: u32, s: f32) {
    let r = 6.5 * s;
    canvas.fill_sdf(RectF::new(cx - r - 1.0, cy - r - 1.0, r * 2.0 + 2.0, r * 2.0 + 2.0), argb, |px, py| {
        let (dx, dy) = (px - cx, py - cy);
        let dot = |at: f32| 1.05 * s - ((dx - at).powi(2) + dy * dy).sqrt();
        ((dx * dx + dy * dy).sqrt() - r).max(dot(0.0)).max(dot(-3.3 * s)).max(dot(3.3 * s))
    });
}

/// The "×" that closes a tab of the sidebar: a full circle, 13 across, the "×" left out of it.
pub(super) fn close(canvas: &mut Canvas<'_>, cx: f32, cy: f32, argb: u32, s: f32) {
    let r = 6.5 * s;
    canvas.fill_sdf(RectF::new(cx - r - 1.0, cy - r - 1.0, r * 2.0 + 2.0, r * 2.0 + 2.0), argb, |px, py| {
        let (dx, dy) = (px - cx, py - cy);
        // The arms lie on the diagonals.
        let (u, v) = ((dx + dy) * std::f32::consts::FRAC_1_SQRT_2, (dx - dy) * std::f32::consts::FRAC_1_SQRT_2);
        let arm = |along: f32, across: f32| 0.7 * s - ((along.abs() - 2.9 * s).max(0.0).powi(2) + across * across).sqrt();
        ((dx * dx + dy * dy).sqrt() - r).max(arm(u, v)).max(arm(v, u))
    });
}

/// Where a group being moved would go: a line 2 thick with a small ring at its start.
pub(super) fn landing(canvas: &mut Canvas<'_>, line: RectF, argb: u32, s: f32) {
    let y = line.center_y();
    let r = 3.0 * s;
    let thick = (2.0 * s).round().max(1.0);
    super::marks::ring(canvas, line.x + r, y, r - 0.5 * s, 1.5 * s, 0.0, 1.0, argb);
    canvas.fill_rect(RectF::new((line.x + r * 2.0).round(), (y - thick * 0.5).round(), (line.right() - line.x - r * 2.0).max(1.0), thick), argb);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ink of a mark drawn white on black: how much, and its box.
    fn ink(side: usize, draw: impl Fn(&mut Canvas<'_>, f32)) -> (f32, (usize, usize, usize, usize)) {
        let mut pixels = vec![0xFF00_0000u32; side * side];
        draw(&mut Canvas::new(&mut pixels, side, side), side as f32 * 0.5);
        let (mut sum, mut b) = (0.0, (side, side, 0, 0));
        for (n, p) in pixels.iter().enumerate() {
            let v = (p & 0xFF) as f32 / 255.0;
            sum += v;
            if v > 0.35 {
                let (x, y) = (n % side, n / side);
                b = (b.0.min(x), b.1.min(y), b.2.max(x + 1), b.3.max(y + 1));
            }
        }
        (sum, b)
    }

    #[test]
    fn the_marks_have_safaris_sizes_at_every_scale() {
        for s in [1.0f32, 1.25, 1.5, 2.0, 3.0] {
            let side = (32.0 * s) as usize;
            let white = 0xFF_FFFFFF;
            let (_, b) = ink(side, |c, m| add_group(c, m, m, white, s));
            assert!(((b.2 - b.0) as f32 - 17.8 * s).abs() <= 1.3 && ((b.3 - b.1) as f32 - 17.2 * s).abs() <= 1.3, "{s}: {b:?}");
            for mark in [more, close] {
                let (sum, b) = ink(side, |c, m| mark(c, m, m, white, s));
                assert!(((b.2 - b.0) as f32 - 13.0 * s).abs() <= 1.5, "{s}: {b:?}");
                let disc = std::f32::consts::PI * (6.5 * s).powi(2);
                assert!(sum > disc * 0.7 && sum < disc * 0.97, "something is left out of the circle: {sum} of {disc}");
            }
        }
    }
}

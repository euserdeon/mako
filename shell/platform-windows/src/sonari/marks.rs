//! Marks Sonari draws itself rather than taking from the symbol font, so that they can move:
//! - rings and arcs, for progress and loading;
//! - strokes;
//! - the reload arrow, which turns once when the page is reloaded;
//! - the Privacy Report's shields.

use mako_ui::canvas::Canvas;
use mako_ui::color::{straight_to_premul, with_alpha};
use mako_ui::geom::RectF;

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

/// How much of a pixel whose middle is `d` pixels from a stroke's own middle the stroke covers,
/// `half` of it on each side.
pub(super) fn band(d: f32, half: f32) -> f32 {
    ((d + 0.5).min(half) - (d - 0.5).max(-half)).clamp(0.0, 1.0)
}

/// How far `p` is from the segment between `a` and `b`.
pub(super) fn segment_distance(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (abx, aby) = (b.0 - a.0, b.1 - a.1);
    let (px, py) = (p.0 - a.0, p.1 - a.1);
    let t = ((px * abx + py * aby) / (abx * abx + aby * aby).max(1e-6)).clamp(0.0, 1.0);
    (px - abx * t).hypot(py - aby * t)
}

/// How far `p` is from the arc of `radius` round `middle` that runs clockwise from turn `from` to
/// turn `to`, 0 being at the top.
pub(super) fn arc_distance(p: (f32, f32), middle: (f32, f32), radius: f32, from: f32, to: f32) -> f32 {
    let (dx, dy) = (p.0 - middle.0, p.1 - middle.1);
    let turn = (dx.atan2(-dy) / TAU).rem_euclid(1.0);
    if (turn - from).rem_euclid(1.0) <= to - from {
        return (dx.hypot(dy) - radius).abs();
    }
    let end = |turn: f32| {
        let (x, y) = at_turn(middle.0, middle.1, radius, turn);
        (p.0 - x).hypot(p.1 - y)
    };
    end(from).min(end(to))
}

/// Inks each pixel within `reach` of `(cx, cy)` as much as `cover` says, given its middle from
/// there. A mark of many strokes is laid once so, and no darker where they meet.
fn shape(canvas: &mut Canvas<'_>, cx: f32, cy: f32, reach: f32, argb: u32, cover: impl Fn(f32, f32) -> f32) {
    for y in (cy - reach).floor() as i32..(cy + reach).ceil() as i32 {
        for x in (cx - reach).floor() as i32..(cx + reach).ceil() as i32 {
            let cover = cover(x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            if cover > 0.002 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(argb, cover)));
            }
        }
    }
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

/// How far `(x, y)` is from the edge of a five-pointed star of radius `r` centred on the origin,
/// its corners rounded; negative inside it.
fn star_edge(x: f32, y: f32, r: f32) -> f32 {
    // A fifth of a turn, then the half of an arm: the star is folded onto one of its edges.
    const K: (f32, f32) = (0.809_017, -0.587_785_25);
    /// How far out its inner corners are, of its radius.
    const INNER: f32 = 0.40;
    let round = r * 0.09;
    let r = r - round;
    let (mut px, mut py) = (x.abs(), -y);
    let fold = 2.0 * (K.0 * px + K.1 * py).max(0.0);
    (px, py) = (px - fold * K.0, py - fold * K.1);
    let fold = 2.0 * (-K.0 * px + K.1 * py).max(0.0);
    (px, py) = ((px + fold * K.0).abs(), py - fold * K.1 - r);
    let (bx, by) = (-K.1 * INNER, K.0 * INNER - 1.0);
    let h = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, r);
    let (dx, dy) = (px - bx * h, py - by * h);
    (dx * dx + dy * dy).sqrt() * (py * bx - px * by).signum() - round
}

/// A five-pointed star of radius `r`: its outline `thick` wide, filled as far as `fill` says (0 to
/// 1). Nothing of it is drawn where `skip` says so.
#[allow(clippy::too_many_arguments)]
pub(super) fn star(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, thick: f32, fill: f32, argb: u32, skip: impl Fn(f32, f32) -> f32) {
    // A star's middle is not its box's: it sits a little low, to look centred.
    let cy = cy + r * 0.06;
    let reach = r + 1.5;
    for y in (cy - reach).floor() as i32..(cy + reach).ceil() as i32 {
        for x in (cx - reach).floor() as i32..(cx + reach).ceil() as i32 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = star_edge(px - cx, py - cy, r);
            let inside = (0.5 - d).clamp(0.0, 1.0);
            let line = inside.min((d + thick + 0.5).clamp(0.0, 1.0));
            let cover = line.max(inside * fill.clamp(0.0, 1.0)) * (1.0 - skip(px, py).clamp(0.0, 1.0));
            if cover > 0.002 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(argb, cover)));
            }
        }
    }
}

/// Stands for the star where a sign is asked for by its letter: the symbol font Sonari carries
/// has none, so [`star`] draws it.
pub(super) const STAR: char = '\u{2605}';

/// The Favorites button's mark: a star with the lines of a list at its foot.
pub(super) fn star_list(canvas: &mut Canvas<'_>, cx: f32, cy: f32, size: f32, argb: u32) {
    let u = size / 18.0;
    let thick = 1.45 * u;
    let r = 8.2 * u;
    let (sx, sy) = (cx - 1.4 * u, cy - 0.6 * u);
    // The lines' own corner of the star is left empty.
    let (from_x, from_y) = (cx + 1.0 * u, cy + 1.2 * u);
    star(canvas, sx, sy, r, thick, 0.0, argb, |x, y| {
        (x - (from_x - 1.9 * u) + 0.5).clamp(0.0, 1.0) * (y - (from_y - 1.7 * u) + 0.5).clamp(0.0, 1.0)
    });
    for n in 0..3 {
        let y = from_y + n as f32 * 3.1 * u;
        stroke(canvas, (from_x + 0.6 * u, y), (cx + 8.2 * u, y), thick, argb);
    }
}

/// Fills the convex shape with corners `points` (either way round), its edges smoothed.
pub(super) fn convex(canvas: &mut Canvas<'_>, points: &[(f32, f32)], argb: u32) {
    if points.len() < 3 || argb >> 24 == 0 {
        return;
    }
    let area: f32 = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a.0 * b.1 - b.0 * a.1)
        .sum();
    let turn = if area < 0.0 { -1.0 } else { 1.0 };
    // Each edge as a line `nx·x + ny·y = c`, its normal pointing in.
    let edges: Vec<(f32, f32, f32)> = points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| {
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len = (dx * dx + dy * dy).sqrt().max(1e-6);
            let (nx, ny) = (-dy * turn / len, dx * turn / len);
            (nx, ny, nx * a.0 + ny * a.1)
        })
        .collect();
    let x0 = points.iter().map(|p| p.0).fold(f32::MAX, f32::min).floor() as i32 - 1;
    let x1 = points.iter().map(|p| p.0).fold(f32::MIN, f32::max).ceil() as i32 + 1;
    let y0 = points.iter().map(|p| p.1).fold(f32::MAX, f32::min).floor() as i32 - 1;
    let y1 = points.iter().map(|p| p.1).fold(f32::MIN, f32::max).ceil() as i32 + 1;
    for y in y0..y1 {
        for x in x0..x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let inside = edges.iter().map(|&(nx, ny, c)| nx * px + ny * py - c).fold(f32::MAX, f32::min);
            let cover = (inside + 0.5).clamp(0.0, 1.0);
            if cover > 0.002 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(argb, cover)));
            }
        }
    }
}

/// How far `(x, y)` is from the edge of the convex shape with corners `points` (clockwise on the
/// screen); negative inside it.
pub(super) fn convex_edge(points: &[(f32, f32)], x: f32, y: f32) -> f32 {
    let mut near = f32::MAX;
    let mut inside = true;
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
        let (ex, ey) = (b.0 - a.0, b.1 - a.1);
        let (wx, wy) = (x - a.0, y - a.1);
        let t = ((wx * ex + wy * ey) / (ex * ex + ey * ey).max(1e-6)).clamp(0.0, 1.0);
        let (dx, dy) = (wx - ex * t, wy - ey * t);
        near = near.min(dx * dx + dy * dy);
        inside &= ex * wy - ey * wx >= 0.0;
    }
    if inside { -near.sqrt() } else { near.sqrt() }
}

/// The corners of a shield, in a box one wide and one high: the Privacy Report's badge, with
/// straight sides down to its point, and the toolbar's, rounder at the foot.
const BADGE: [(f32, f32); 8] = [
    (0.5, 0.0),
    (1.0, 0.113),
    (1.0, 0.686),
    (0.902, 0.794),
    (0.5, 1.0),
    (0.098, 0.794),
    (0.0, 0.686),
    (0.0, 0.113),
];
pub(super) const SHIELD: [(f32, f32); 22] = [
    (0.5, 0.0),
    (0.6, 0.023),
    (0.7, 0.05),
    (0.8, 0.08),
    (0.9, 0.113),
    (1.0, 0.15),
    (1.0, 0.589),
    (0.996, 0.667),
    (0.944, 0.747),
    (0.844, 0.83),
    (0.696, 0.914),
    (0.5, 1.0),
    (0.304, 0.914),
    (0.156, 0.83),
    (0.056, 0.747),
    (0.004, 0.667),
    (0.0, 0.589),
    (0.0, 0.15),
    (0.1, 0.113),
    (0.2, 0.08),
    (0.3, 0.05),
    (0.4, 0.023),
];

/// `corners` laid in `rect`, drawn in by `round` all round: [`convex_edge`] less `round` is then
/// the shape with its corners rounded.
pub(super) fn laid(corners: &[(f32, f32)], rect: RectF, round: f32) -> Vec<(f32, f32)> {
    let (w, h) = ((rect.width - round * 2.0).max(1.0), (rect.height - round * 2.0).max(1.0));
    corners.iter().map(|&(x, y)| (rect.x + round + x * w, rect.y + round + y * h)).collect()
}

/// The toolbar's shield, `w` by `h` centred on `(cx, cy)`: its outline `thick` wide and its left
/// half full, as Safari's Privacy Report button.
#[allow(clippy::too_many_arguments)]
pub(super) fn shield(canvas: &mut Canvas<'_>, cx: f32, cy: f32, w: f32, h: f32, thick: f32, argb: u32) {
    let rect = RectF::new(cx - w * 0.5, cy - h * 0.5, w, h);
    let round = w * 0.051;
    let corners = laid(&SHIELD, rect, round);
    for y in (rect.y - 1.0).floor() as i32..(rect.bottom() + 1.0).ceil() as i32 {
        for x in (rect.x - 1.0).floor() as i32..(rect.right() + 1.0).ceil() as i32 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = convex_edge(&corners, px, py) - round;
            let inside = (0.5 - d).clamp(0.0, 1.0);
            let line = inside.min((d + thick + 0.5).clamp(0.0, 1.0));
            let left = (cx - px + thick * 0.5 + 0.5).clamp(0.0, 1.0);
            let cover = line.max(inside * left);
            if cover > 0.002 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(argb, cover)));
            }
        }
    }
}

/// The Privacy Report's badge filling `rect`, its colours (each at how far down it is) running
/// from its top to its point.
pub(super) fn badge(canvas: &mut Canvas<'_>, rect: RectF, colours: &[(f32, u32)]) {
    let round = rect.width * 0.177;
    let corners = laid(&BADGE, rect, round);
    for y in (rect.y - 1.0).floor() as i32..(rect.bottom() + 1.0).ceil() as i32 {
        let py = y as f32 + 0.5;
        let colour = colour_at(colours, (py - rect.y) / rect.height.max(1.0));
        for x in (rect.x - 1.0).floor() as i32..(rect.right() + 1.0).ceil() as i32 {
            let d = convex_edge(&corners, x as f32 + 0.5, py) - round;
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover > 0.002 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(colour, cover)));
            }
        }
    }
}

/// The colour `at` of the way through `stops`.
fn colour_at(stops: &[(f32, u32)], at: f32) -> u32 {
    let Some(&(_, first)) = stops.first() else {
        return 0;
    };
    let mut before = (0.0, first);
    for &(stop, colour) in stops {
        if at <= stop {
            let t = if stop > before.0 { ((at - before.0) / (stop - before.0)).clamp(0.0, 1.0) } else { 1.0 };
            let part = |shift: u32| {
                let (a, b) = ((before.1 >> shift & 0xFF) as f32, (colour >> shift & 0xFF) as f32);
                ((a + (b - a) * t).round() as u32) << shift
            };
            return 0xFF00_0000 | part(16) | part(8) | part(0);
        }
        before = (stop, colour);
    }
    before.1
}

/// The field's reload arrow, at `s` pixels a DIP: a circle round `(cx, cy)`, open at the top right,
/// and a head at its top that points along it. `turned` turns it (1 is a whole turn). Its numbers
/// are those of Safari's, in DIPs from the circle's middle.
pub(super) fn reload(canvas: &mut Canvas<'_>, cx: f32, cy: f32, s: f32, turned: f32, argb: u32) {
    const RADIUS: f32 = 5.07;
    const TIP: (f32, f32) = (2.28, -4.80);
    const WINGS: [(f32, f32); 2] = [(-0.05, -7.33), (-0.05, -2.27)];
    let (sin, cos) = (turned * TAU).sin_cos();
    shape(canvas, cx, cy, 8.0 * s + 1.0, argb, |x, y| {
        // Where it would be were the arrow not turned.
        let p = ((x * cos + y * sin) / s, (y * cos - x * sin) / s);
        let d = WINGS
            .iter()
            .map(|&wing| segment_distance(p, TIP, wing))
            .fold(arc_distance(p, (0.0, 0.0), RADIUS, 0.258, 1.038), f32::min);
        band(d * s, 0.525 * s)
    });
}

/// What stops a page that loads: a cross round `(cx, cy)`, at `s` pixels a DIP.
pub(super) fn stop(canvas: &mut Canvas<'_>, cx: f32, cy: f32, s: f32, argb: u32) {
    const REACH: f32 = 4.40;
    shape(canvas, cx, cy, 5.5 * s + 1.0, argb, |x, y| {
        // Both of its strokes, folded onto one.
        let d = segment_distance((x.abs() / s, y.abs() / s), (0.0, 0.0), (REACH, REACH));
        band(d * s, 0.545 * s)
    });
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
    fn a_convex_shape_fills_inside_whichever_way_round_its_corners_go() {
        let (w, h) = (20usize, 20usize);
        for corners in [[(2.0, 2.0), (18.0, 2.0), (2.0, 18.0)], [(2.0, 2.0), (2.0, 18.0), (18.0, 2.0)]] {
            let mut px = vec![0u32; w * h];
            let mut canvas = Canvas::new(&mut px, w, h);
            convex(&mut canvas, &corners, 0xFF_FFFFFF);
            let at = |x: usize, y: usize| px[y * w + x] >> 24;
            assert_eq!(at(5, 5), 255, "inside the triangle, whole");
            assert_eq!(at(16, 16), 0, "past its long edge, nothing");
            let edge = at(10, 9);
            assert!(edge > 0 && edge < 255, "the long edge is smoothed: {edge}");
        }
    }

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

    /// The box a mark inks round the middle of a square of `side` pixels, and its darkest ink.
    fn inked(side: usize, draw: impl Fn(&mut Canvas<'_>, f32)) -> ([f32; 4], u32) {
        let mut px = vec![0u32; side * side];
        draw(&mut Canvas::new(&mut px, side, side), side as f32 * 0.5);
        let on = |n: usize| px[n] >> 24 > 6;
        let cols = (0..side * side).filter(|&n| on(n)).map(|n| n % side);
        let rows = (0..side * side).filter(|&n| on(n)).map(|n| n / side);
        let half = side as f32 * 0.5;
        let edge = |n: Option<usize>, by: f32| n.unwrap_or(0) as f32 + by - half;
        let span = [
            edge(cols.clone().min(), 0.0),
            edge(rows.clone().min(), 0.0),
            edge(cols.max(), 1.0),
            edge(rows.max(), 1.0),
        ];
        (span, px.iter().map(|p| p >> 24).max().unwrap_or(0))
    }

    #[test]
    fn the_reload_arrow_is_open_at_the_top_and_turns() {
        let (w, h) = (40usize, 40usize);
        let ink = |turned: f32| {
            let mut px = vec![0u32; w * h];
            let mut canvas = Canvas::new(&mut px, w, h);
            reload(&mut canvas, 20.0, 20.0, 2.0, turned, 0xFF_FFFFFF);
            px
        };
        let still = ink(0.0);
        let alpha = |px: &[u32], x: usize, y: usize| px[y * w + x] >> 24;
        assert!(alpha(&still, 9, 20) > 100, "its circle on the left");
        assert!(alpha(&still, 29, 21) > 100, "and on the right");
        assert!(alpha(&still, 20, 29) > 100, "and at the bottom");
        assert!(alpha(&still, 27, 13) < 40, "open at the top right");
        assert!(alpha(&still, 24, 10) > 200, "its head points right from the top");
        let half = ink(0.5);
        assert!(alpha(&half, 27, 13) > 100, "half a turn closes it there and opens it below");
        assert!(alpha(&half, 12, 27) < 40);
        let whole = ink(1.0);
        let most = whole.iter().zip(&still).map(|(a, b)| (a >> 24).abs_diff(b >> 24)).max().unwrap_or(0);
        assert!(most <= 8, "a whole turn ends where it began ({most})");
    }

    #[test]
    fn the_fields_marks_are_safaris_sizes_whole_and_laid_once() {
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            let side = (40.0 * s) as usize;
            // Safari's arrow goes 5.6 from the middle of its circle to each side, 7.9 up and 5.6 down.
            let (span, most) = inked(side, |c, at| reload(c, at, at, s, 0.0, 0x80_000000));
            for (ours, safari) in span.iter().zip([-5.6, -7.9, 5.6, 5.6]) {
                assert!((ours / s - safari).abs() <= 0.6 + 0.5 / s, "the arrow at {s}: {span:?}");
            }
            assert!(most <= 0x82, "its strokes are one shape at {s}: {most:#x}");
            let (span, most) = inked(side, |c, at| stop(c, at, at, s, 0x80_000000));
            for (ours, safari) in span.iter().zip([-4.9, -4.9, 4.9, 4.9]) {
                assert!((ours / s - safari).abs() <= 0.6 + 0.5 / s, "the cross at {s}: {span:?}");
            }
            assert!((span[0] + span[2]).abs() < 0.1 && (span[1] + span[3]).abs() < 0.1, "centred");
            assert!((0x7E..=0x82).contains(&most), "no darker where its strokes cross at {s}: {most:#x}");
        }
    }

    #[test]
    fn a_strokes_cover_is_its_width_however_thin() {
        for half in [0.2f32, 0.4, 0.7, 1.3] {
            for off in [0.0f32, 0.25, 0.5] {
                let all: f32 = (-5..=5).map(|n| band((n as f32 + off).abs(), half)).sum();
                assert!((all - half * 2.0).abs() < 1e-4, "{half} at {off}: {all}");
            }
        }
    }

    #[test]
    fn the_shields_are_whole_and_the_toolbars_is_full_on_the_left_alone() {
        let (w, h) = (60usize, 60usize);
        let mut px = vec![0u32; w * h];
        shield(&mut Canvas::new(&mut px, w, h), 30.0, 30.0, 36.0, 42.0, 3.0, 0xFF_000000);
        let a = |px: &[u32], x: usize, y: usize| px[y * w + x] >> 24;
        assert_eq!(a(&px, 20, 30), 255, "the left half is full");
        assert_eq!(a(&px, 39, 30), 0, "the right half is empty");
        assert!(a(&px, 46, 30) > 200, "with its outline");
        assert_eq!(a(&px, 13, 49), 0, "it narrows to its point");

        let mut px = vec![0u32; w * h];
        badge(&mut Canvas::new(&mut px, w, h), RectF::new(10.0, 5.0, 40.0, 47.0), &[(0.0, 0xFF_0000FF), (1.0, 0xFF_00FF00)]);
        assert!(px[8 * w + 30] & 0xFF > 200 && px[48 * w + 30] >> 8 & 0xFF > 200, "one colour to the other");
        assert_eq!(a(&px, 12, 50), 0, "and a point at its foot");
        assert_eq!(colour_at(&[(0.0, 0xFF_000000), (0.5, 0xFF_646464), (1.0, 0xFF_FFFFFF)], 0.25), 0xFF_323232);
    }
}

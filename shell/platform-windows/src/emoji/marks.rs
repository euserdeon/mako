//! The line drawings on the picker's buttons, drawn from distances so that they are
//! sharp at any scale.

use mako_ui::sdf::{circle, polygon, ring, segment};

/// Half as wide as their lines are, in points.
const LINE: f32 = 0.64;
/// The square each is in, in points.
const ROOM: f32 = 20.0;

type Outline = Vec<(f32, f32)>;

/// The arrow to the other page, to the right or back, `side` pixels square.
pub(crate) fn chevron(side: u32, right: bool) -> Vec<u8> {
    let way = if right { 1.0 } else { -1.0 };
    mask(side, |x, y| {
        segment(x * way, y.abs(), 2.4, 0.0, -2.0, 4.4) - 0.8
    })
}

/// The groups' drawings, in their order, each `side` pixels square: how much of a pixel is covered.
pub(super) fn drawn(side: u32) -> Vec<Vec<u8>> {
    let marks: [Box<dyn Fn(f32, f32) -> f32>; 8] = [
        Box::new(face),
        Box::new(dog()),
        Box::new(apple()),
        Box::new(ball()),
        Box::new(car),
        Box::new(bulb()),
        Box::new(heart()),
        Box::new(flag()),
    ];
    marks.iter().map(|mark| mask(side, mark)).collect()
}

fn mask(side: u32, distance: impl Fn(f32, f32) -> f32) -> Vec<u8> {
    let scale = side as f32 / ROOM;
    let at = |i: u32| (i as f32 + 0.5) / scale - ROOM * 0.5;
    let covered =
        |x, y| ((0.5 - distance(at(x), at(y)) * scale).clamp(0.0, 1.0) * 255.0).round() as u8;
    (0..side)
        .flat_map(|y| (0..side).map(move |x| (x, y)))
        .map(|(x, y)| covered(x, y))
        .collect()
}

/// A closed line through `points`, round at each.
fn smooth(points: &[(f32, f32)]) -> Outline {
    const STEPS: usize = 8;
    let n = points.len();
    let along = |[a, b, c, d]: [f32; 4], t: f32| {
        let (square, cube) = (t * t, t * t * t);
        0.5 * (2.0 * b
            + (c - a) * t
            + (2.0 * a - 5.0 * b + 4.0 * c - d) * square
            + (3.0 * b - a - 3.0 * c + d) * cube)
    };
    let step = |i: usize| {
        let near = [i + n - 1, i, i + 1, i + 2].map(|i| points[i % n]);
        (0..STEPS).map(move |k| {
            let t = k as f32 / STEPS as f32;
            (along(near.map(|p| p.0), t), along(near.map(|p| p.1), t))
        })
    };
    (0..n).flat_map(step).collect()
}

/// `half`, from its top to its foot along the right, and the same on the left.
fn mirrored(half: &[(f32, f32)]) -> Outline {
    let left = half
        .iter()
        .rev()
        .filter(|p| p.0 != 0.0)
        .map(|&(x, y)| (-x, y));
    let all: Outline = half.iter().copied().chain(left).collect();
    smooth(&all)
}

fn face(x: f32, y: f32) -> f32 {
    let eyes = segment(x.abs(), y, 2.2, -2.2, 2.2, -1.3) - 0.8;
    let mouth = circle(x, y - 0.9, 3.9).max(0.9 - y);
    ring(x, y, 6.3, LINE).min(eyes).min(mouth)
}

fn dog() -> impl Fn(f32, f32) -> f32 {
    let head = mirrored(&[
        (0.0, -5.6),
        (3.4, -5.0),
        (4.7, -1.6),
        (4.2, 2.6),
        (2.6, 5.4),
        (0.0, 6.2),
    ]);
    let ear = smooth(&[
        (3.0, -5.9),
        (5.4, -5.6),
        (7.4, -2.6),
        (7.6, 1.2),
        (6.2, 2.6),
        (4.9, 0.6),
        (4.6, -2.4),
    ]);
    let nose = mirrored(&[(0.0, 1.4), (1.5, 1.7), (0.9, 2.9), (0.0, 3.3)]);
    move |x, y| {
        let ears = polygon(x.abs(), y, &ear);
        let eyes = circle(x.abs() - 2.0, y + 0.8, 0.85);
        (polygon(x, y, &head).abs() - LINE)
            .min(ears)
            .min(eyes)
            .min(polygon(x, y, &nose))
    }
}

fn apple() -> impl Fn(f32, f32) -> f32 {
    let body = mirrored(&[
        (0.0, -3.2),
        (2.4, -3.9),
        (4.9, -3.0),
        (6.0, -0.2),
        (5.2, 3.4),
        (3.2, 6.2),
        (1.6, 6.5),
        (0.0, 6.0),
    ]);
    let leaf = smooth(&[(0.2, -4.6), (0.6, -6.4), (2.9, -7.3), (2.5, -5.4)]);
    move |x, y| (polygon(x, y, &body).abs() - LINE).min(polygon(x, y, &leaf))
}

fn ball() -> impl Fn(f32, f32) -> f32 {
    let around = |far: f32, turn: f32| (far * turn.sin(), -far * turn.cos());
    let turns: [f32; 5] = std::array::from_fn(|i| i as f32 * std::f32::consts::TAU / 5.0);
    let middle: Outline = turns.iter().map(|&turn| around(2.5, turn)).collect();
    let edges = turns.map(|turn| {
        [
            around(4.3, turn),
            around(6.2, turn + 0.36),
            around(6.2, turn - 0.36),
        ]
    });
    move |x, y| {
        let patches = edges
            .iter()
            .map(|edge| polygon(x, y, edge))
            .fold(f32::MAX, f32::min);
        let seams = turns.iter().map(|&turn| {
            let ((ax, ay), (bx, by)) = (around(2.4, turn), around(4.6, turn));
            segment(x, y, ax, ay, bx, by) - 0.42
        });
        let ball = ring(x, y, 6.3, LINE).min(polygon(x, y, &middle) - 0.2);
        seams
            .fold(ball, f32::min)
            .min(patches.max(circle(x, y, 6.4)))
    }
}

fn car(x: f32, y: f32) -> f32 {
    const BODY: [(f32, f32); 12] = [
        (-7.9, 3.2),
        (-7.9, 0.6),
        (-7.2, -0.7),
        (-4.9, -1.2),
        (-2.9, -4.6),
        (-1.8, -5.3),
        (3.4, -5.3),
        (4.6, -4.6),
        (6.4, -1.3),
        (7.7, -0.5),
        (7.9, 0.8),
        (7.9, 3.2),
    ];
    const FRONT: [(f32, f32); 4] = [(-3.2, -1.5), (-1.7, -3.8), (0.4, -3.8), (0.4, -1.5)];
    const BACK: [(f32, f32); 4] = [(1.6, -1.5), (1.6, -3.8), (3.3, -3.8), (4.7, -1.5)];
    let body = (polygon(x, y, &BODY) - 0.3).abs() - LINE;
    let windows = polygon(x, y, &FRONT).min(polygon(x, y, &BACK)) - 0.15;
    let (wheel, tyre) = (x.abs() - 4.6, y - 3.6);
    body.min(windows)
        .max(-circle(wheel, tyre, 2.7))
        .min(ring(wheel, tyre, 1.6, LINE))
}

fn bulb() -> impl Fn(f32, f32) -> f32 {
    let glass = mirrored(&[
        (0.0, -6.4),
        (2.6, -5.6),
        (3.8, -3.2),
        (3.2, -0.7),
        (2.0, 1.2),
        (1.7, 2.8),
        (0.0, 2.95),
    ]);
    move |x, y| {
        let foot = segment(x, y, -1.5, 4.5, 1.5, 4.5).min(segment(x, y, -0.8, 6.0, 0.8, 6.0)) - 0.5;
        (polygon(x, y, &glass).abs() - LINE).min(foot)
    }
}

fn heart() -> impl Fn(f32, f32) -> f32 {
    let line = mirrored(&[
        (0.0, -3.1),
        (1.4, -4.8),
        (3.4, -5.3),
        (5.4, -4.1),
        (5.9, -1.7),
        (4.6, 0.9),
        (2.2, 3.5),
        (0.35, 5.1),
    ]);
    move |x, y| polygon(x, y, &line).abs() - LINE
}

fn flag() -> impl Fn(f32, f32) -> f32 {
    let wave = |i: u8| {
        let along = f32::from(i) / 15.0;
        (
            -5.3 + 10.5 * along,
            -4.7 - 0.75 * (along * std::f32::consts::TAU).sin(),
        )
    };
    let foot = (0..16).rev().map(wave).map(|(x, y)| (x, y + 6.4));
    let cloth: Outline = (0..16).map(wave).chain(foot).collect();
    move |x, y| {
        let pole = segment(x, y, -5.3, -5.6, -5.3, 6.0);
        pole.min(polygon(x, y, &cloth).abs()) - LINE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_is_seen_and_none_touches_its_edge() {
        for side in [20, 25, 40] {
            let marks = drawn(side);
            assert_eq!(marks.len(), shell_core::EmojiGroup::ALL.len());
            let (across, all) = (side as usize, (side * side) as usize);
            let arrows = [true, false].map(|right| chevron(side, right));
            for (n, mark) in marks.iter().chain(&arrows).enumerate() {
                let inked = mark.iter().filter(|&&covered| covered > 128).count();
                assert!(
                    (all / 20..all / 2).contains(&inked),
                    "{n} at {side}: {inked} of {all}"
                );
                let edge = |i: &usize| {
                    i.is_multiple_of(across) || (i + 1).is_multiple_of(across) || i / across == 0
                };
                assert!((0..all).filter(edge).all(|i| mark[i] == 0), "{n} at {side}");
            }
        }
    }
}

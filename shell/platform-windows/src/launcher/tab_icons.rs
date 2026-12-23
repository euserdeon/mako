//! The icons of the launcher's own controls: everyday things in strokes of one weight with round ends,
//! as Safari's are, and filled while the tab is the one shown. The weight is that of macOS's symbols at
//! 15 points, measured on Tahoe; the drawings are Mako's own, from signed distances. Upright and level
//! edges are on whole pixels at every scale, so they are sharp.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mako_ui::sdf::{circle, polygon, segment};
use shell_core::LauncherTab;

type Mask = Rc<[u8]>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Icon {
    Tab(LauncherTab, bool),
    /// The power button's, as far (in hundredths) as it has turned into the cross that closes it.
    Power(u8),
    /// Three dots in a ring: what else there is.
    More,
}

/// The side of the square each is drawn in, in its own points; what it inks is about 19 of them.
const ROOM: f32 = 24.0;
const MIDDLE: f32 = ROOM * 0.5;
/// How thick a stroke is, in those points, and never under a pixel.
const STROKE: f32 = 1.4;

/// Two looks of five tabs at a few scales, and the power button's on its way.
const MASKS_KEPT: usize = 160;

thread_local! {
    static MASKS: RefCell<HashMap<(Icon, u32), Mask>> = RefCell::new(HashMap::new());
}

/// The mask of `tab`'s icon, `side` pixels square: filled while it is the chosen one.
pub(super) fn tab(tab: LauncherTab, chosen: bool, side: u32) -> Mask {
    mask(Icon::Tab(tab, chosen), side)
}

/// The power sign, `turned` (`0..=1`) into a cross: its line turns and is crossed by another as its
/// ring draws in.
pub(super) fn power(turned: f32, side: u32) -> Mask {
    mask(Icon::Power((turned.clamp(0.0, 1.0) * 100.0).round() as u8), side)
}

/// The sign of the button that opens a menu of what else there is.
pub(super) fn more(side: u32) -> Mask {
    mask(Icon::More, side)
}

fn mask(icon: Icon, side: u32) -> Mask {
    MASKS.with(|masks| {
        let mut masks = masks.borrow_mut();
        if masks.len() >= MASKS_KEPT && !masks.contains_key(&(icon, side)) {
            masks.clear();
        }
        masks.entry((icon, side)).or_insert_with(|| rasterize(icon, side).into()).clone()
    })
}

fn rasterize(icon: Icon, side: u32) -> Vec<u8> {
    let pen = Pen::new(side);
    let mut out = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let at = |v: u32| (v as f32 + 0.5) / pen.scale;
            let d = match icon {
                Icon::Tab(tab, chosen) => pen.tab(tab, chosen, at(x), at(y)),
                Icon::Power(turned) => pen.power(f32::from(turned) * 0.01, at(x), at(y)),
                Icon::More => pen.more(at(x), at(y)),
            };
            out.push(((0.5 - d * pen.scale).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    }
    out
}

/// A box from its left, top, right and bottom edges.
#[derive(Clone, Copy)]
struct Edges(f32, f32, f32, f32);

impl Edges {
    /// Its corners are arcs, so that a line inside its outline is as thick all the way round.
    fn distance(self, x: f32, y: f32, radius: f32) -> f32 {
        let Self(left, top, right, bottom) = self;
        let out_x = (x - (left + right) * 0.5).abs() - (right - left) * 0.5 + radius;
        let out_y = (y - (top + bottom) * 0.5).abs() - (bottom - top) * 0.5 + radius;
        out_x.max(0.0).hypot(out_y.max(0.0)) + out_x.max(out_y).min(0.0) - radius
    }
}

/// What all of them are drawn with, at one size.
struct Pen {
    /// Pixels a point.
    scale: f32,
    stroke: f32,
}

impl Pen {
    fn new(side: u32) -> Self {
        let scale = side as f32 / ROOM;
        Self { scale, stroke: STROKE.max(1.0 / scale) }
    }

    /// `v` on the edge of a pixel.
    fn edge(&self, v: f32) -> f32 {
        (v * self.scale).round() / self.scale
    }

    /// The middle of an upright or level stroke about `v`, one side of it on the edge of a pixel.
    fn along(&self, v: f32) -> f32 {
        self.edge(v - self.stroke * 0.5) + self.stroke * 0.5
    }

    fn boxed(&self, left: f32, top: f32, right: f32, bottom: f32) -> Edges {
        Edges(self.edge(left), self.edge(top), self.edge(right), self.edge(bottom))
    }

    /// `shape` full while it is `chosen`, and until then as a line, all of it inside its outline.
    fn body(&self, shape: f32, chosen: bool) -> f32 {
        if chosen { shape } else { shape.max(-(shape + self.stroke)) }
    }

    /// `shape` with `inside` drawn on it, and cut out of it while it is `chosen`.
    fn with(&self, shape: f32, inside: f32, chosen: bool) -> f32 {
        if chosen { shape.max(-inside) } else { self.body(shape, false).min(inside) }
    }

    fn more(&self, x: f32, y: f32) -> f32 {
        let (x, y) = (x - MIDDLE, y - MIDDLE);
        let ring = self.body(circle(x, y, 8.4), false);
        [-3.4, 0.0, 3.4].into_iter().fold(ring, |d, at| d.min(circle(x - at, y, 1.2)))
    }

    fn tab(&self, tab: LauncherTab, chosen: bool, x: f32, y: f32) -> f32 {
        let half = self.stroke * 0.5;
        let line = |from: (f32, f32), to: (f32, f32)| segment(x, y, from.0, from.1, to.0, to.1) - half;
        let level = |from: f32, to: f32, down: f32| line((from, self.along(down)), (to, self.along(down)));
        match tab {
            LauncherTab::Home => {
                // A notebook with the Dock along the bottom of its screen.
                let left = self.edge(3.9);
                let screen = Edges(left, self.edge(4.1), ROOM - left, self.edge(16.4)).distance(x, y, 3.0);
                self.with(screen, level(9.0, 15.0, 13.0), chosen).min(level(2.7, 21.3, 19.3))
            }
            LauncherTab::Apps => {
                // A large one, and two small ones as tall together.
                let gap = self.edge(1.75).max(1.0 / self.scale);
                let small = self.edge(5.5);
                let large = small * 2.0 + gap;
                let left = self.edge(MIDDLE - (large + gap + small) * 0.5);
                let top = self.edge(MIDDLE - large * 0.5);
                let at = |x0: f32, y0: f32, side: f32, radius: f32| {
                    Edges(x0, y0, x0 + side, y0 + side).distance(x, y, radius)
                };
                let beside = left + large + gap;
                let pair = at(beside, top, small, 1.9).min(at(beside, top + small + gap, small, 1.9));
                self.body(at(left, top, large, 3.7).min(pair), chosen)
            }
            LauncherTab::Files => {
                // A picture before a sheet of paper, of which there is what shows beside it.
                let picture = self.boxed(2.1, 8.7, 18.4, 21.3).distance(x, y, 3.1);
                let sheet = self.boxed(8.0, 2.7, 21.4, ROOM * 2.0).distance(x, y, 3.1);
                let sheet = self.body(sheet, false).max(y - self.edge(17.4)).min(level(12.2, 17.2, 6.6));
                let hills = [(4.9, 18.4), (8.8, 14.6), (11.3, 17.0), (13.2, 15.3), (16.0, 18.0)];
                let hills = hills.windows(2).map(|two| line(two[0], two[1])).fold(f32::MAX, f32::min);
                let sun = circle(x - 13.7, y - 12.3, 0.95);
                sheet.max(1.3 - picture).min(self.with(picture, hills.min(sun), chosen))
            }
            LauncherTab::Actions => {
                // The pointer as it clicks. Its corners are as round as this is far from its shape.
                const ROUND: f32 = 1.2;
                const POINTER: [(f32, f32); 4] =
                    [(11.28, 11.28), (18.36, 13.99), (15.04, 15.04), (13.99, 18.36)];
                let pointer = polygon(x, y, &POINTER) - ROUND - half;
                let (up, across) = (self.along(9.2), self.along(9.2));
                let rays = [
                    ((up, 2.8), (up, 5.5)),
                    ((2.8, across), (5.5, across)),
                    ((4.7, 4.7), (6.6, 6.6)),
                    ((13.7, 4.7), (11.8, 6.6)),
                    ((4.7, 13.7), (6.6, 11.8)),
                ];
                let rays = rays.into_iter().map(|(from, to)| line(from, to)).fold(f32::MAX, f32::min);
                self.body(pointer, chosen).min(rays)
            }
            LauncherTab::Clipboard => {
                // A paper clip: one wire, bent round three times, that leans to the right.
                const APART: f32 = 3.02;
                let lean = std::f32::consts::FRAC_1_SQRT_2;
                let (along, over) = ((x - y) * lean, (x + y - ROOM) * lean);
                let (low, high) = (-4.6, 6.1);
                let wire = |from: f32, to: f32, over_at: f32| segment(along, over, from, over_at, to, over_at);
                let bend = |at: f32, middle: f32, radius: f32, beyond: bool| {
                    if beyond { circle(along - at, over - middle, radius).abs() } else { f32::MAX }
                };
                let d = wire(low, 5.4, 1.5 * APART)
                    .min(bend(low, 0.0, 1.5 * APART, along < low))
                    .min(wire(low, high, -1.5 * APART))
                    .min(bend(high, -0.5 * APART, APART, along > high))
                    .min(wire(low, high, 0.5 * APART))
                    .min(bend(low, 0.0, 0.5 * APART, along < low))
                    .min(wire(low, 4.9, -0.5 * APART));
                // There is nothing in it to fill: it is drawn in a thicker wire.
                d - if chosen { half * 1.4 } else { half }
            }
        }
    }

    fn power(&self, turned: f32, x: f32, y: f32) -> f32 {
        let half = self.stroke * 0.5;
        // Upright, its line has a side on the edge of a pixel; the cross is in the very middle.
        let aside = (self.along(MIDDLE) - MIDDLE) * (1.0 - turned);
        let (x, y) = (x - MIDDLE - aside, y - MIDDLE);
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        // Its ring draws in as its line turns an eighth and reaches across; then the other line grows
        // from the middle.
        let (whole, second) = ((1.0 - turned * 2.0).max(0.0), (turned * 1.8 - 0.8).max(0.0));
        let turn = turned * std::f32::consts::FRAC_PI_4;
        let (sin, cos) = turn.sin_cos();
        let (from, to) = (mix(-9.2, -6.6, turned), mix(-0.8, 6.6, turned));
        let hand = |x: f32, y: f32, from: f32, to: f32| segment(x, y, 0.0, from, 0.0, to) - half;
        let mut d = hand(x * cos + y * sin, y * cos - x * sin, from, to);
        if second > 0.0 {
            let long = 6.6 * second;
            d = d.min(hand(x * cos - y * sin, y * cos + x * sin, -long, long));
        }
        if whole > 0.0 {
            // Open at the top, and from there on all the way round.
            let (radius, low) = (7.9, y - 0.6);
            let open = mix(std::f32::consts::PI, 0.70, whole);
            let (end_x, end_y) = (radius * open.sin(), -radius * open.cos());
            let around = x.abs().atan2(-low);
            let ring = if around >= open {
                circle(x, low, radius).abs()
            } else {
                (x.abs() - end_x).hypot(low - end_y)
            };
            d = d.min(ring - half * (whole * 4.0).min(1.0));
        }
        d
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink(mask: &[u8]) -> f32 {
        mask.iter().map(|&a| f32::from(a) / 255.0).sum::<f32>() / mask.len() as f32
    }

    #[test]
    fn every_icon_is_whole_and_tells_whether_it_is_chosen() {
        // At 100% to 200%, as large as the bar draws them.
        for side in [21, 26, 32, 42] {
            for own in LauncherTab::ALL {
                let (lines, filled) = (tab(own, false, side), tab(own, true, side));
                let at = format!("{own:?} at {side}");
                assert!(ink(&lines) > 0.10 && ink(&lines) < 0.42, "{at}: {}", ink(&lines));
                assert!(ink(&filled) > ink(&lines) * 1.15, "{at}: no fuller when chosen");
                for mask in [&lines, &filled] {
                    let edge = (0..side as usize).flat_map(|i| {
                        let (n, last) = (side as usize, side as usize - 1);
                        [i, last * n + i, i * n, i * n + last]
                    });
                    assert!(edge.map(|i| mask[i]).max().unwrap() < 140, "{at} is cut off");
                }
            }
            let of = |chosen| LauncherTab::ALL.map(|own| tab(own, chosen, side));
            for set in [of(false), of(true)] {
                for (i, one) in set.iter().enumerate() {
                    assert!(set[i + 1..].iter().all(|other| other != one), "two alike at {side}");
                }
            }
        }
    }

    /// Upright and level edges take whole pixels, so that nothing is blurred at 100%.
    #[test]
    fn straight_edges_are_sharp_at_every_scale() {
        for side in [18, 20, 22, 25, 27, 30, 33, 40, 44] {
            for (own, what) in [
                (LauncherTab::Home, "the screen's sides and the table"),
                (LauncherTab::Apps, "the sides of the icons"),
                (LauncherTab::Files, "the sides of the picture"),
            ] {
                let (mask, n) = (tab(own, false, side), side as usize);
                let rows = |x: usize| (0..n).filter(|y| mask[y * n + x] >= 250).count();
                let first = (0..n).find(|&x| rows(x) > n / 5).unwrap_or(n);
                assert!(first < n / 3, "{own:?} at {side}: {what}");
                // What is before that edge is only the end of something else.
                let before = (0..n).filter(|y| first > 0 && mask[y * n + first - 1] > 0).count();
                assert!(before <= n / 6, "{own:?} at {side}: {before} before its left edge");
            }
            let (mask, n) = (power(0.0, side), side as usize);
            assert!((0..n).any(|x| mask[n / 4 * n + x] >= 250), "the power sign's line at {side}");
        }
    }

    #[test]
    fn the_power_sign_turns_into_a_cross_without_a_jump() {
        let side = 40;
        let mut last = power(0.0, side);
        for step in 1..=50 {
            let next = power(step as f32 / 50.0, side);
            let change: i32 = last.iter().zip(next.iter()).map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs()).sum();
            assert!((change as f32) < 0.06 * 255.0 * (side * side) as f32, "a jump at {step}");
            last = next;
        }
        // A cross is the same from all four sides.
        let n = side as usize;
        for y in 0..n {
            for x in 0..n {
                let (a, b) = (last[y * n + x], last[x * n + n - 1 - y]);
                assert!(a.abs_diff(b) <= 2, "{x} {y}");
            }
        }
    }
}

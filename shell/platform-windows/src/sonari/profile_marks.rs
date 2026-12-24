//! The symbols of the profiles, drawn here with the strokes of the menus' marks
//! ([`super::menu_marks`]) and filled, as Safari has its own in the toolbar, in the sidebar and
//! behind the Start Page: what is inside an outline is full, and what is on it is cut out.
//!
//! Each is laid in a room of [`ROOM`] units a side, of which it takes some [`INK`] at its longest.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::cupertino as cup;
use shell_core::sonari::profiles::Symbol;

use super::menu_marks::{Drawing, Point, Shape};
use super::toolbar_marks::Frame;

/// The side of a symbol's room, and how much of it a symbol takes, in units.
const ROOM: f32 = 32.0;
pub(super) const INK: f32 = 20.0;
/// Half the width of an outline, and of a line that is all there is of a symbol.
const HALF: f32 = 0.74;
const LINE: f32 = 1.05;

/// A symbol as it is laid: its outlines, what is cut out of them once they are full, and whether
/// they are to be full at all.
#[derive(Default)]
struct Laid {
    body: Drawing,
    cuts: Drawing,
    lines: bool,
}

/// Points along the curve from `a` to `d` that `b` and `c` draw to them.
fn curve([a, b, c, d]: [Point; 4]) -> Vec<Point> {
    const STEPS: usize = 14;
    (0..=STEPS)
        .map(|n| {
            let t = n as f32 / STEPS as f32;
            let k = 1.0 - t;
            let part = |a: f32, b: f32, c: f32, d: f32| k * k * k * a + 3.0 * k * k * t * b + 3.0 * k * t * t * c + t * t * t * d;
            (part(a.0, b.0, c.0, d.0), part(a.1, b.1, c.1, d.1))
        })
        .collect()
}

/// `points` and, back from the last, the same on the other side of the room's middle.
fn mirrored(points: &[Point]) -> Vec<Point> {
    points.iter().copied().chain(points.iter().rev().map(|&(x, y)| (ROOM - x, y))).collect()
}

/// All that is below `y`, to be taken away.
fn below(y: f32) -> Shape {
    Shape::Beyond((ROOM, y), (0.0, y))
}

/// Those the symbol font has.
fn letter(symbol: Symbol) -> Option<char> {
    Some(match symbol {
        Symbol::Globe => cup::GLOBE,
        Symbol::Music => cup::MUSIC_NOTE,
        Symbol::Headphones => cup::HEADPHONES,
        Symbol::Tv => cup::TV,
        Symbol::Film => cup::FILM,
        Symbol::Rocket => cup::ROCKET_FILL,
        Symbol::Pencil => cup::PENCIL,
        Symbol::Scissors => cup::SCISSORS,
        Symbol::Sun => cup::SUN_MAX_FILL,
        Symbol::Moon => cup::MOON_FILL,
        Symbol::Bolt => cup::BOLT_FILL,
        Symbol::Cloud => cup::CLOUD,
        _ => return None,
    })
}

fn laid(symbol: Symbol) -> Laid {
    let mut laid = Laid::default();
    let Laid { body, cuts, lines } = &mut laid;
    match symbol {
        Symbol::Person => {
            body.dot((16.0, 11.0), 4.9).lay(Shape::Arc((16.0, 25.4), 7.6, 0.75, 1.25), HALF).path(&[(8.4, 25.4), (23.6, 25.4)], HALF);
        }
        Symbol::Badge => {
            body.frame(Frame { x: 9.0, y: 6.4, w: 14.0, h: 19.4, r: 2.4 }, HALF);
            cuts.dot((16.0, 23.2), 4.3).clear(below(23.0), 0.0).dot((16.0, 15.4), 2.5).path(&[(13.9, 9.2), (18.1, 9.2)], 0.72);
        }
        Symbol::Study => {
            // A cap with its tassel.
            body.path(&[(16.0, 8.0), (27.0, 13.4), (16.0, 18.8), (5.0, 13.4), (16.0, 8.0)], HALF);
            body.path(&[(10.0, 15.8), (10.0, 21.4), (13.0, 23.4), (16.0, 24.0), (19.0, 23.4), (22.0, 21.4), (22.0, 15.8)], HALF).path(&[(26.2, 13.8), (26.2, 21.0)], 0.9);
            cuts.path(&[(8.6, 16.6), (16.0, 20.3), (23.4, 16.6)], 0.62);
        }
        Symbol::Work => {
            body.frame(Frame { x: 6.8, y: 11.2, w: 18.4, h: 13.2, r: 2.2 }, HALF).path(&[(12.4, 11.4), (12.4, 8.3), (19.6, 8.3), (19.6, 11.4)], 0.85);
            cuts.lay(Shape::Full(Frame { x: 13.25, y: 9.15, w: 5.5, h: 1.45, r: 0.0 }), 0.0);
            cuts.path(&[(6.0, 17.3), (14.4, 17.3)], 0.55).path(&[(17.6, 17.3), (26.0, 17.3)], 0.55);
        }
        Symbol::Tools => {
            // A hammer, held up: drawn upright and turned an eighth.
            let turned = |x: f32, y: f32| (15.6 + (x - y) * std::f32::consts::FRAC_1_SQRT_2, 19.0 + (x + y) * std::f32::consts::FRAC_1_SQRT_2);
            body.path(&[turned(-8.6, -3.4), turned(-8.6, -9.0), turned(3.6, -9.0), turned(9.0, -3.4), turned(-8.6, -3.4)], HALF);
            body.path(&[turned(-3.2, -3.4), turned(-3.2, 9.6), turned(1.2, 9.6), turned(1.2, -3.4)], HALF);
            cuts.path(&[turned(-4.6, -2.0), turned(2.6, -2.0)], 0.55);
        }
        Symbol::Building => {
            body.frame(Frame { x: 9.2, y: 6.2, w: 13.6, h: 19.8, r: 1.4 }, HALF).path(&[(6.4, 26.0), (25.6, 26.0)], HALF);
            for y in [10.0, 14.0, 18.0] {
                for x in [12.0, 17.8] {
                    cuts.lay(Shape::Full(Frame { x, y: y - 1.1, w: 2.2, h: 2.2, r: 0.3 }), 0.0);
                }
            }
            cuts.lay(Shape::Full(Frame { x: 14.5, y: 21.6, w: 3.0, h: 3.7, r: 0.3 }), 0.0);
        }
        Symbol::Home => {
            body.path(&[(5.4, 16.2), (16.0, 6.8), (26.6, 16.2)], 0.95).path(&[(8.6, 14.0), (8.6, 25.4), (23.4, 25.4), (23.4, 14.0)], HALF);
            cuts.lay(Shape::Full(Frame { x: 13.6, y: 18.8, w: 4.8, h: 7.8, r: 0.6 }), 0.0);
        }
        Symbol::Star => {
            let tip = |n: usize| {
                let (angle, radius) = (n as f32 / 10.0 * std::f32::consts::TAU, if n.is_multiple_of(2) { 10.6 } else { 4.7 });
                (16.0 + radius * angle.sin(), 16.8 - radius * angle.cos())
            };
            body.path(&std::array::from_fn::<Point, 11, _>(tip), HALF);
        }
        Symbol::Heart => {
            // Two rounds on top and a point under them.
            body.lay(Shape::Arc((11.6, 12.6), 4.6, 0.62, 1.25), HALF).lay(Shape::Arc((20.4, 12.6), 4.6, 0.75, 1.38), HALF);
            body.path(&[(8.47, 15.97), (16.0, 24.6), (23.53, 15.97)], HALF);
        }
        Symbol::Cart => {
            body.path(&[(4.8, 8.0), (8.2, 8.0), (11.0, 19.6), (23.0, 19.6)], 0.9).path(&[(9.4, 11.4), (25.6, 11.4), (23.2, 17.6), (10.6, 17.6)], HALF);
            body.dot((12.8, 23.6), 2.1).dot((21.4, 23.6), 2.1);
        }
        Symbol::Game => {
            body.frame(Frame { x: 5.0, y: 9.6, w: 22.0, h: 13.0, r: 6.5 }, HALF);
            cuts.path(&[(9.0, 16.1), (13.4, 16.1)], 0.8).path(&[(11.2, 13.9), (11.2, 18.3)], 0.8).dot((19.4, 17.9), 1.3).dot((22.4, 14.5), 1.3);
        }
        Symbol::Leaf => {
            body.path(&curve([(25.4, 6.8), (11.0, 6.4), (5.0, 14.0), (9.6, 22.4)]), HALF).path(&curve([(9.6, 22.4), (18.4, 27.0), (26.0, 20.0), (25.4, 6.8)]), HALF);
            body.path(&[(9.6, 22.4), (6.4, 25.8)], 0.95);
            cuts.path(&[(10.2, 21.8), (19.6, 12.6)], 0.6);
        }
        Symbol::Book => {
            for side in [1.0, -1.0] {
                let at = |x: f32, y: f32| (16.0 + (x - 16.0) * side, y);
                body.path(&[at(14.6, 10.2), at(12.0, 8.8), at(8.4, 8.2), at(5.6, 8.6), at(5.6, 22.8), at(8.4, 22.4), at(12.0, 23.0), at(14.6, 24.4), at(14.6, 10.2)], HALF);
            }
        }
        Symbol::Card => {
            body.frame(Frame { x: 5.2, y: 8.8, w: 21.6, h: 14.6, r: 2.4 }, HALF);
            cuts.lay(Shape::Full(Frame { x: 4.0, y: 12.2, w: 24.0, h: 2.6, r: 0.0 }), 0.0).path(&[(8.6, 19.8), (13.0, 19.8)], 0.7);
        }
        Symbol::Gift => {
            body.frame(Frame { x: 7.2, y: 14.6, w: 17.6, h: 11.2, r: 1.6 }, HALF).frame(Frame { x: 5.8, y: 10.6, w: 20.4, h: 4.2, r: 1.2 }, HALF);
            body.ring((12.9, 8.0), 2.3, 0.85).ring((19.1, 8.0), 2.3, 0.85);
            cuts.dot((12.9, 7.9), 1.3).dot((19.1, 7.9), 1.3).path(&[(5.0, 15.4), (27.0, 15.4)], 0.55).path(&[(16.0, 11.4), (16.0, 27.0)], 0.75);
        }
        Symbol::Smile => {
            body.dot((16.0, 16.0), 10.2);
            cuts.dot((12.4, 13.4), 1.45).dot((19.6, 13.4), 1.45).lay(Shape::Arc((16.0, 16.0), 5.4, 0.32, 0.68), 0.85);
        }
        Symbol::Paw => {
            for (middle, across, down) in [((16.0, 20.6), 5.2, 4.3), ((8.0, 15.6), 1.9, 2.5), ((12.7, 10.2), 2.0, 2.9), ((19.3, 10.2), 2.0, 2.9), ((24.0, 15.6), 1.9, 2.5)] {
                body.lay(Shape::Oval(middle, across, down), HALF);
            }
        }
        Symbol::Flame => {
            for part in [
                [(16.2, 26.2), (9.4, 26.2), (7.2, 20.8), (9.4, 16.2)],
                [(9.4, 16.2), (10.8, 13.4), (11.8, 13.0), (11.8, 9.8)],
                [(11.8, 9.8), (13.8, 10.8), (15.0, 8.8), (14.6, 5.8)],
                [(14.6, 5.8), (20.4, 8.6), (24.6, 14.6), (23.8, 20.0)],
                [(23.8, 20.0), (23.2, 24.0), (20.4, 26.2), (16.2, 26.2)],
            ] {
                body.path(&curve(part), HALF);
            }
            cuts.dot((16.2, 22.0), 2.4).path(&[(16.9, 17.8), (16.6, 21.0)], 1.0);
        }
        Symbol::Bulb => {
            body.dot((16.0, 12.8), 7.3).lay(Shape::Full(Frame { x: 12.4, y: 16.6, w: 7.2, h: 5.6, r: 0.8 }), 0.0);
            body.path(&[(13.2, 24.2), (18.8, 24.2)], 0.85).path(&[(14.6, 26.6), (17.4, 26.6)], 0.75);
            cuts.path(&[(13.4, 13.0), (16.0, 15.2), (18.6, 13.0)], 0.6).path(&[(16.0, 15.2), (16.0, 22.4)], 0.6);
        }
        Symbol::Plane => {
            let half = [(16.0, 5.2), (14.4, 8.2), (14.4, 12.8), (5.4, 18.4), (5.4, 20.2), (14.4, 17.8), (14.8, 22.8), (12.0, 25.0), (12.0, 26.4), (16.0, 25.4)];
            body.path(&mirrored(&half), 0.6);
        }
        Symbol::Bicycle => {
            *lines = true;
            body.ring((9.4, 20.0), 4.5, LINE).ring((22.6, 20.0), 4.5, LINE);
            body.path(&[(9.4, 20.0), (13.6, 12.8), (20.0, 12.8), (16.0, 20.0), (9.4, 20.0)], 0.9).path(&[(16.0, 20.0), (12.6, 10.6)], 0.9);
            body.path(&[(22.6, 20.0), (19.2, 9.0), (22.0, 9.0)], 0.9).path(&[(10.8, 10.4), (14.4, 10.4)], LINE);
        }
        Symbol::Fork => {
            for x in [8.6, 11.6, 14.6] {
                body.path(&[(x, 6.4), (x, 12.0)], 0.85);
            }
            body.path(&[(8.6, 12.0), (9.4, 14.2), (11.6, 15.0), (13.8, 14.2), (14.6, 12.0)], 0.95).path(&[(11.6, 15.0), (11.6, 25.4)], 1.35);
            body.path(&[(22.4, 6.4), (19.8, 9.8), (19.4, 16.6), (22.4, 16.6), (22.4, 6.4)], HALF).path(&[(22.2, 16.6), (22.2, 25.4)], 1.25);
        }
        Symbol::Pill => {
            body.path(&[(11.2, 20.8), (20.8, 11.2)], 5.4);
            cuts.path(&[(11.4, 11.4), (20.6, 20.6)], 0.62);
        }
        Symbol::Snow => {
            *lines = true;
            for n in 0..6 {
                let (sin, cos) = (n as f32 / 6.0 * std::f32::consts::TAU).sin_cos();
                let at = |out: f32, side: f32| (16.0 + out * sin + side * cos, 16.0 - out * cos + side * sin);
                body.path(&[(16.0, 16.0), at(10.2, 0.0)], 0.9).path(&[at(9.0, -2.8), at(6.2, 0.0), at(9.0, 2.8)], 0.85);
            }
        }
        // The symbol font's.
        _ => {}
    }
    laid
}

/// How large a unit is on a menu's row, in DIPs: the symbols are as tall as in the toolbar.
pub(crate) const MENU: f32 = 14.0 / INK;

/// How many pixels a side `symbol` is drawn in, at `s` pixels a unit.
pub(crate) fn side(symbol: Symbol, s: f32) -> usize {
    if letter(symbol).is_some() { ((INK * s).round() as usize).clamp(6, 256) } else { (ROOM * s).ceil().max(1.0) as usize }
}

/// How much of each pixel a symbol covers, in a square.
#[derive(Clone, Debug)]
pub(crate) struct Mark {
    pub side: usize,
    pub alpha: Vec<u8>,
}

/// All that cannot be reached from the edge without crossing a line is covered.
fn fill(mask: &mut [u8], side: usize) {
    let mut out = vec![false; mask.len()];
    let mut next: Vec<usize> = (0..side).flat_map(|n| [n, n * side, (side - 1) * side + n, n * side + side - 1]).collect();
    while let Some(at) = next.pop() {
        if out[at] || mask[at] >= 128 {
            continue;
        }
        out[at] = true;
        let (x, y) = (at % side, at / side);
        next.extend([(x > 0, at.wrapping_sub(1)), (x + 1 < side, at + 1), (y > 0, at.wrapping_sub(side)), (y + 1 < side, at + side)].into_iter().filter(|n| n.0).map(|n| n.1));
    }
    // A line's own soft edge outside stays as it is.
    let inside = |at: usize| !out[at];
    let full: Vec<usize> = (0..mask.len()).filter(|&at| inside(at) && (mask[at] >= 250 || !beside_out(&out, at, side))).collect();
    full.into_iter().for_each(|at| mask[at] = 255);
}

/// Whether one of the four round `at` is outside.
fn beside_out(out: &[bool], at: usize, side: usize) -> bool {
    let (x, y) = (at % side, at / side);
    x > 0 && out[at - 1] || x + 1 < side && out[at + 1] || y > 0 && out[at - side] || y + 1 < side && out[at + side]
}

/// `symbol` in a room of `s` pixels a unit.
pub(crate) fn drawn(symbol: Symbol, s: f32) -> Mark {
    let side = side(symbol, s);
    if let Some(letter) = letter(symbol) {
        // As large as the others: an em past the square, which shrinks until the ink fills it.
        return Mark { side, alpha: cup::mask_at(letter, side as u32, side as f32 * 4.0) };
    }
    let laid = laid(symbol);
    // Small, a line is too thin to keep the outside out: it is drawn larger and brought down.
    let grain = if s < 1.6 { 4 } else { 1 };
    let (big, k) = (side * grain, s * grain as f32);
    let mut mask = laid.body.cover(big, k, (0.0, 0.0), 0.0);
    if !laid.lines {
        fill(&mut mask, big);
    }
    // A cut is never thinner than can be seen.
    let least = (0.5 / s - 0.6).max(0.0);
    let cuts = laid.cuts.cover(big, k, (0.0, 0.0), least);
    for (own, cut) in mask.iter_mut().zip(cuts) {
        *own = (u32::from(*own) * u32::from(255 - cut) / 255) as u8;
    }
    if grain == 1 {
        return Mark { side, alpha: mask };
    }
    let alpha = (0..side * side)
        .map(|at| {
            let (x, y) = (at % side * grain, at / side * grain);
            let sum: u32 = (0..grain * grain).map(|n| u32::from(mask[(y + n / grain) * big + x + n % grain])).sum();
            (sum / (grain * grain) as u32) as u8
        })
        .collect();
    Mark { side, alpha }
}

/// The symbols as they were last drawn.
#[derive(Default)]
pub(super) struct ProfileMarks {
    kept: HashMap<(Symbol, u32), Mark>,
}

impl ProfileMarks {
    /// `symbol` with its middle at `(cx, cy)`, `tall` pixels at its longest.
    pub(super) fn draw(&mut self, canvas: &mut Canvas<'_>, symbol: Symbol, (cx, cy): Point, tall: f32, argb: u32) {
        let key = (symbol, (tall * 8.0).round().max(8.0) as u32);
        // More than the settings show at once: another scale's are done with.
        if self.kept.len() > 160 && !self.kept.contains_key(&key) {
            self.kept.clear();
        }
        let mark = self.kept.entry(key).or_insert_with(|| drawn(symbol, key.1 as f32 / 8.0 / INK));
        put(canvas, mark, (cx, cy), argb);
    }
}

pub(super) fn put(canvas: &mut Canvas<'_>, mark: &Mark, (cx, cy): Point, argb: u32) {
    let corner = |middle: f32| (middle - mark.side as f32 * 0.5).round() as i32;
    canvas.blit_alpha_mask(&mark.alpha, mark.side, mark.side, corner(cx), corner(cy), argb);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box of the ink, in units, and how much of the room it takes.
    fn ink(symbol: Symbol, s: f32) -> ([f32; 4], f32) {
        let mark = drawn(symbol, s);
        let at: Vec<(usize, usize)> = (0..mark.alpha.len()).filter(|&n| mark.alpha[n] > 100).map(|n| (n % mark.side, n / mark.side)).collect();
        let edge = |of: fn(&(usize, usize)) -> usize| (at.iter().map(of).min().unwrap() as f32 / s, (at.iter().map(of).max().unwrap() + 1) as f32 / s);
        let ((x0, x1), (y0, y1)) = (edge(|p| p.0), edge(|p| p.1));
        ([x0, y0, x1, y1], at.len() as f32 / (s * s) / (INK * INK))
    }

    #[test]
    fn every_symbol_is_whole_and_much_the_same_size_at_every_scale() {
        for symbol in Symbol::ALL {
            for s in [0.7, 1.05, 2.1] {
                let ([x0, y0, x1, y1], much) = ink(symbol, s);
                let long = (x1 - x0).max(y1 - y0);
                assert!((INK - 3.4..=INK + 4.8).contains(&long), "{symbol:?} at {s}: {long}");
                assert!((0.12..0.95).contains(&much), "{symbol:?} at {s}: {much}");
                let room = drawn(symbol, s).side as f32 / s;
                assert!(x0 >= 0.0 && y0 >= 0.0 && x1 <= room + 0.01 && y1 <= room + 0.01, "{symbol:?} is cut at {s}");
            }
        }
    }

    #[test]
    fn a_badge_is_full_with_someone_cut_out_of_it() {
        for s in [0.7, 2.1] {
            let mark = drawn(Symbol::Badge, s);
            let at = |x: f32, y: f32| mark.alpha[(y * s) as usize * mark.side + (x * s) as usize];
            assert!(at(11.0, 12.5) > 200, "its card at {s}: {}", at(11.0, 12.5));
            assert!(at(16.0, 15.4) < 60, "the head at {s}: {}", at(16.0, 15.4));
            assert_eq!(at(3.0, 16.0), 0);
        }
    }

    /// All of them, to look at: to `MAKO_SETTINGS_SNAPSHOT_DIR`.
    #[test]
    #[ignore = "writes pictures"]
    fn profile_marks_snapshot() {
        let dir = std::path::PathBuf::from(std::env::var("MAKO_SETTINGS_SNAPSHOT_DIR").expect("the folder to write to"));
        let (w, h) = (1200usize, 460usize);
        let mut pixels = vec![0xFF_ED709E; w * h];
        let mut canvas = Canvas::new(&mut pixels, w, h);
        let mut marks = ProfileMarks::default();
        for (n, symbol) in Symbol::ALL.into_iter().enumerate() {
            let (x, y) = ((n % 12) as f32 * 98.0 + 60.0, (n / 12) as f32 * 150.0 + 50.0);
            marks.draw(&mut canvas, symbol, (x, y), 42.0, 0xFF_FFFFFF);
            marks.draw(&mut canvas, symbol, (x - 20.0, y + 60.0), 14.0, 0xFF_FFFFFF);
            marks.draw(&mut canvas, symbol, (x + 20.0, y + 60.0), 21.0, 0xFF_FFFFFF);
        }
        let rgb: Vec<u8> = pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
        std::fs::write(dir.join("profile-marks.png"), crate::test_png::encode_png(w as u32, h as u32, &rgb)).expect("written");
    }
}

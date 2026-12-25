//! Line icons, rasterized from Mako's own vector shapes.
//!
//! Each icon is drawn in a 24 unit square with a round pen, as SVG's `path`, `rect` and `circle`
//! elements. [`mask`] gives the pen the weight of the text beside it and moves the straight strokes
//! onto whole pixels.

/// One element of an icon, in its SVG's units.
#[derive(Debug, Clone, Copy)]
pub enum Shape {
    /// A stroked `<path>`: its `d` attribute (`M`, `L`, `H`, `V`, `A` with round arcs, `Z`).
    Path(&'static str),
    /// A stroked `<rect>`: x, y, width, height and corner radius.
    Rect(f32, f32, f32, f32, f32),
    /// A stroked `<circle>`: centre and radius.
    Circle(f32, f32, f32),
    /// A filled `<circle>` with no stroke: centre and radius.
    Dot(f32, f32, f32),
    /// The inside of closed shapes, solid.
    Solid(&'static [Shape]),
}

use Shape::{Circle, Dot, Path, Rect, Solid};

/// The middle of the 24 unit square the icons are drawn in.
pub const CENTER: f32 = 12.0;
/// The side of the centred square all the icons' strokes run in. The rest of the 24 units is
/// margin, which what shows an icon already has around it.
pub const LIVE: f32 = 19.0;
/// The stroke width the icons were drawn with.
const STROKE: f32 = 0.85;
/// The least stroke width, as a part of the icon's side: the weight of the text beside it.
const MIN_WEIGHT: f32 = 0.076;

/// A white alpha mask of the icon drawn as `shapes`, `size` pixels square.
pub fn mask(shapes: &[Shape], size: u32) -> Vec<u8> {
    let glyph = Outline::of(shapes).fit(size);
    let side = size as usize;
    let mut mask = vec![0u8; side * side];
    for y in 0..side {
        for x in 0..side {
            let coverage = 0.5 - glyph.distance(x as f32 + 0.5, y as f32 + 0.5);
            mask[y * side + x] = (coverage.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    mask
}

pub type Point = (f32, f32);

/// An icon as straight segments and dots, all drawn with one round pen `weight` wide.
#[derive(Default)]
pub struct Outline {
    pub segments: Vec<(Point, Point)>,
    /// Filled circles: centre and how far the disc reaches past the pen's own round tip.
    dots: Vec<(Point, f32)>,
    /// Closed lines whose inside is solid.
    solids: Vec<Vec<(Point, Point)>>,
    weight: f32,
    /// Where the upright (x) and level (y) strokes run: what is worth a whole pixel.
    stems_x: Vec<f32>,
    stems_y: Vec<f32>,
}

impl Outline {
    /// `shapes` in the SVGs' own units and stroke.
    pub fn of(shapes: &[Shape]) -> Self {
        let mut outline = Self { weight: STROKE, ..Self::default() };
        for shape in shapes {
            match *shape {
                Path(d) => outline.path(d),
                Rect(x, y, w, h, r) => {
                    let (right, bottom) = (x + w, y + h);
                    let corners = [
                        ((x + r, y), (right - r, y), (right, y + r)),
                        ((right, y + r), (right, bottom - r), (right - r, bottom)),
                        ((right - r, bottom), (x + r, bottom), (x, bottom - r)),
                        ((x, bottom - r), (x, y + r), (x + r, y)),
                    ];
                    for (from, to, corner) in corners {
                        outline.line(from, to);
                        outline.arc(to, r, false, true, corner);
                    }
                }
                Circle(x, y, r) => {
                    outline.arc((x - r, y), r, false, true, (x + r, y));
                    outline.arc((x + r, y), r, false, true, (x - r, y));
                }
                Dot(x, y, r) => outline.dots.push(((x, y), (r - STROKE * 0.5).max(0.0))),
                Solid(closed) => {
                    let inside = Self::of(closed);
                    outline.stems_x.extend(inside.stems_x);
                    outline.stems_y.extend(inside.stems_y);
                    outline.solids.push(inside.segments);
                }
            }
        }
        for stems in [&mut outline.stems_x, &mut outline.stems_y] {
            stems.sort_by(f32::total_cmp);
            stems.dedup_by(|a, b| (*a - *b).abs() < 0.05);
        }
        outline
    }

    fn line(&mut self, from: Point, to: Point) {
        let (dx, dy) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
        // A nub shorter than this is not worth the room a whole pixel takes from the others.
        if dx < 1e-3 && dy > 1.5 {
            self.stems_x.push(from.0);
        } else if dy < 1e-3 && dx > 1.5 {
            self.stems_y.push(from.1);
        }
        self.segments.push((from, to));
    }

    /// A round arc, with the SVG arc command's flags.
    fn arc(&mut self, from: Point, r: f32, large: bool, sweep: bool, to: Point) {
        let (hx, hy) = ((to.0 - from.0) * 0.5, (to.1 - from.1) * 0.5);
        let half = hx.hypot(hy);
        if half < 1e-4 {
            return;
        }
        // SVG grows a radius too short to reach.
        let r = r.max(half);
        let side = if large == sweep { -1.0 } else { 1.0 };
        let rise = side * (r * r - half * half).max(0.0).sqrt() / half;
        let (cx, cy) = (from.0 + hx - hy * rise, from.1 + hy + hx * rise);
        let start = (from.1 - cy).atan2(from.0 - cx);
        let end = (to.1 - cy).atan2(to.0 - cx);
        let turn = std::f32::consts::TAU;
        let angle = if sweep { (end - start).rem_euclid(turn) } else { -(start - end).rem_euclid(turn) };
        let steps = (angle.abs() / 0.2).ceil().max(1.0) as usize;
        let mut last = from;
        for step in 1..=steps {
            let next = if step == steps {
                to
            } else {
                let a = start + angle * step as f32 / steps as f32;
                (cx + r * a.cos(), cy + r * a.sin())
            };
            self.segments.push((last, next));
            last = next;
        }
    }

    /// Adds the strokes of an SVG path's `d`.
    fn path(&mut self, d: &str) {
        let mut d = PathData(d);
        let (mut command, mut at, mut start) = (b'M', (0.0, 0.0), (0.0, 0.0));
        while let Some(next) = d.command(command) {
            command = next;
            let origin = if command.is_ascii_lowercase() { at } else { (0.0, 0.0) };
            let to = match command.to_ascii_uppercase() {
                b'M' => {
                    at = (origin.0 + d.number(), origin.1 + d.number());
                    start = at;
                    // Further pairs after a move are lines.
                    command = if command == b'm' { b'l' } else { b'L' };
                    continue;
                }
                b'L' => (origin.0 + d.number(), origin.1 + d.number()),
                b'H' => (origin.0 + d.number(), at.1),
                b'V' => (at.0, origin.1 + d.number()),
                b'A' => {
                    let (rx, _ry, _turn) = (d.number(), d.number(), d.number());
                    let (large, sweep) = (d.number() != 0.0, d.number() != 0.0);
                    let to = (origin.0 + d.number(), origin.1 + d.number());
                    self.arc(at, rx, large, sweep, to);
                    at = to;
                    continue;
                }
                b'Z' => start,
                other => unreachable!("path command {}", other as char),
            };
            self.line(at, to);
            at = to;
        }
    }

    /// The outline in pixels, filling a `size` pixel square.
    pub fn fit(mut self, size: u32) -> Self {
        let size = size as f32;
        let native = STROKE * size / (LIVE + STROKE);
        let weight = native.max(size * MIN_WEIGHT);
        // A stroke an odd number of pixels wide is sharp centred on a pixel, an even one between
        // two. The icon's own middle has to sit that way too, or it would not stay symmetric:
        // when the square does not allow it, leave its last row and column empty.
        let pen = weight.round().max(1.0);
        let side = if (size - pen) % 2.0 == 0.0 { size } else { size - 1.0 };
        let scale = (side - weight) / LIVE;
        let place = |v: f32| side * 0.5 + (v - CENTER) * scale;

        let xs = Grid::new(&self.stems_x, place, pen, weight, side);
        let ys = Grid::new(&self.stems_y, place, pen, weight, side);
        // A move can carry an end with no stem of its own half a pixel past the square.
        let (low, high) = (weight * 0.5, side - weight * 0.5);
        let put = |p: Point| {
            (xs.snap(place(p.0)).clamp(low, high), ys.snap(place(p.1)).clamp(low, high))
        };
        for (a, b) in self.segments.iter_mut().chain(self.solids.iter_mut().flatten()) {
            (*a, *b) = (put(*a), put(*b));
        }
        for (center, reach) in &mut self.dots {
            (*center, *reach) = (put(*center), *reach * scale);
        }
        self.weight = weight;
        self
    }

    /// Signed distance from `(x, y)` to the ink.
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        let strokes = self
            .segments
            .iter()
            .map(|&(a, b)| crate::sdf::segment(x, y, a.0, a.1, b.0, b.1));
        let dots = self.dots.iter().map(|&((cx, cy), reach)| (x - cx).hypot(y - cy) - reach);
        let pen = strokes.chain(dots).fold(f32::MAX, f32::min) - self.weight * 0.5;
        self.solids.iter().map(|closed| inside(closed, x, y)).fold(pen, f32::min)
    }
}

/// Signed distance from `(x, y)` to the closed line `closed`, negative inside it.
fn inside(closed: &[(Point, Point)], x: f32, y: f32) -> f32 {
    let mut distance = f32::MAX;
    let mut within = false;
    for &(a, b) in closed {
        distance = distance.min(crate::sdf::segment(x, y, a.0, a.1, b.0, b.1));
        if (a.1 > y) != (b.1 > y) && x < a.0 + (y - a.1) * (b.0 - a.0) / (b.1 - a.1) {
            within = !within;
        }
    }
    if within { -distance } else { distance }
}

/// Moves one axis so its stems fall on whole pixels, carrying what is between them along.
struct Grid(Vec<(f32, f32)>);

impl Grid {
    fn new(
        stems: &[f32],
        place: impl Fn(f32) -> f32,
        pen: f32,
        weight: f32,
        side: f32,
    ) -> Self {
        let phase = (pen * 0.5).fract();
        let first = (weight * 0.5 - phase).ceil() + phase;
        let last = side - first;
        // Two strokes always keep a pixel between them.
        let gap = pen + 1.0;
        let mut moves: Vec<(f32, f32)> = Vec::with_capacity(stems.len());
        for &stem in stems {
            let from = place(stem);
            let least = moves.last().map_or(first, |&(_, to)| to + gap);
            moves.push((from, ((from - phase).round() + phase).max(least)));
        }
        let mut most = last;
        for (_, to) in moves.iter_mut().rev() {
            *to = to.min(most);
            most = *to - gap;
        }
        // Too small to part every stroke: the shape itself matters more.
        if moves.first().is_some_and(|&(_, to)| to < first) {
            moves.clear();
        }
        Self(moves)
    }

    fn snap(&self, v: f32) -> f32 {
        let stems = &self.0;
        let after = stems.partition_point(|&(from, _)| from <= v);
        match (after.checked_sub(1).map(|i| stems[i]), stems.get(after)) {
            (None, None) => v,
            (Some((from, to)), None) | (None, Some(&(from, to))) => v + to - from,
            (Some((a, to_a)), Some(&(b, to_b))) => to_a + (v - a) * (to_b - to_a) / (b - a),
        }
    }
}

/// What is left of an SVG path's `d` attribute.
struct PathData<'a>(&'a str);

impl PathData<'_> {
    fn skip_separators(&mut self) {
        self.0 = self.0.trim_start_matches([' ', ',']);
    }

    /// The next command, which is `last` again when its letter is left out.
    fn command(&mut self, last: u8) -> Option<u8> {
        self.skip_separators();
        let first = *self.0.as_bytes().first()?;
        if first.is_ascii_alphabetic() {
            self.0 = &self.0[1..];
            return Some(first);
        }
        Some(last)
    }

    /// The next number. SVG lets `1.2-.7` and `.8.8` run together.
    fn number(&mut self) -> f32 {
        self.skip_separators();
        let mut point = false;
        let end = self
            .0
            .char_indices()
            .find(|&(i, c)| match c {
                '-' => i > 0,
                '.' => std::mem::replace(&mut point, true),
                _ => !c.is_ascii_digit(),
            })
            .map_or(self.0.len(), |(i, _)| i);
        let (number, rest) = self.0.split_at(end);
        self.0 = rest;
        number.parse().expect("an SVG path number")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_solid_part_is_full_and_ends_at_its_edge() {
        let square: &[Shape] = &[Solid(&[Rect(6.0, 6.0, 12.0, 12.0, 0.0)])];
        let outline = Outline::of(square);
        assert!((outline.distance(12.0, 12.0) + 6.0).abs() < 1e-3);
        assert!(outline.distance(6.0, 12.0).abs() < 1e-3);
        assert!((outline.distance(3.0, 12.0) - 3.0).abs() < 1e-3);
    }

    #[test]
    fn path_data_reads_numbers_that_run_together() {
        let mut outline = Outline::default();
        outline.path("M1 2l-.9 1.8.5.5h3V9z");
        let ends: Vec<Point> = outline.segments.iter().map(|&(_, to)| to).collect();
        let expected = [(0.1, 3.8), (0.6, 4.3), (3.6, 4.3), (3.6, 9.0), (1.0, 2.0)];
        assert_eq!(ends.len(), expected.len());
        for (end, want) in ends.iter().zip(expected) {
            assert!((end.0 - want.0).abs() < 1e-4 && (end.1 - want.1).abs() < 1e-4, "{ends:?}");
        }
    }

    #[test]
    fn arcs_turn_the_way_their_flags_say() {
        // A quarter turn from the left to the top, the short way round and clockwise on screen.
        let mut outline = Outline::default();
        outline.path("M0 5a5 5 0 0 1 5-5");
        for &(_, (x, y)) in &outline.segments {
            assert!(((x - 5.0).hypot(y - 5.0) - 5.0).abs() < 1e-3, "({x}, {y}) is off the arc");
        }
        let mut outline = Outline::default();
        outline.path("M0 5a5 5 0 0 0 5-5");
        for &(_, (x, y)) in &outline.segments {
            assert!((x.hypot(y) - 5.0).abs() < 1e-3, "({x}, {y}) is off the arc");
        }
    }
}

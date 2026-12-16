//! The Finder sidebar's line icons, rasterized from the Mako icon set's own vector shapes.
//!
//! Each icon is its SVG's `path`, `rect` and `circle` elements, copied as they are: a 24 unit
//! square drawn with a 0.85 unit round stroke. Sidebar rows show them at about 15 px, where that
//! stroke would be half a pixel, so [`mask`] thickens it to the weight of the row's text and
//! moves the straight strokes onto whole pixels.

use finder_core::SidebarIconKind;

/// One element of an icon, in its SVG's units.
enum Shape {
    /// A stroked `<path>`: its `d` attribute (`M`, `L`, `H`, `V`, `A` with round arcs, `Z`).
    Path(&'static str),
    /// A stroked `<rect>`: x, y, width, height and corner radius.
    Rect(f32, f32, f32, f32, f32),
    /// A stroked `<circle>`: centre and radius.
    Circle(f32, f32, f32),
    /// A filled `<circle>` with no stroke: centre and radius.
    Dot(f32, f32, f32),
}

use Shape::{Circle, Dot, Path, Rect};

/// The middle of the 24 unit square the icons are drawn in.
const CENTER: f32 = 12.0;
/// The side of the centred square all the icons' strokes run in. The rest of the 24 units is
/// margin, which the sidebar row already has around its icon.
const LIVE: f32 = 19.0;
/// The stroke width the icons were drawn with.
const STROKE: f32 = 0.85;
/// The least stroke width, as a part of the icon's side: the weight of the sidebar's text.
const MIN_WEIGHT: f32 = 0.076;

/// The shapes of `kind`'s icon. A tag's dot is not part of the set (the sidebar draws it as a
/// plain coloured circle).
fn shapes(kind: SidebarIconKind) -> &'static [Shape] {
    match kind {
        SidebarIconKind::Home => &[
            Path("M3.5 11L12 4l8.5 7"),
            Path("M6 9v9.7A1.3 1.3 0 0 0 7.3 20h9.4a1.3 1.3 0 0 0 1.3-1.3V9"),
            Path("M10 20v-3.8a2 2 0 0 1 4 0V20"),
        ],
        SidebarIconKind::Recents => &[
            Path("M18.36 5.64A9 9 0 1 1 9.67 3.31"),
            Dot(15.44, 3.68, 0.75),
            Path("M12 7v5l3.2 2"),
        ],
        SidebarIconKind::Applications => &[
            Rect(3.5, 3.5, 7.0, 7.0, 1.6),
            Rect(13.5, 3.5, 7.0, 7.0, 1.6),
            Rect(3.5, 13.5, 7.0, 7.0, 1.6),
            Circle(17.0, 17.0, 3.5),
        ],
        SidebarIconKind::Desktop => &[
            Path("M2.5 13.5h19"),
            Path("M4.5 13.5v7M19.5 13.5v7"),
            Rect(7.0, 4.5, 10.0, 6.5, 1.2),
            Path("M12 11v2.5M10 13.5h4"),
        ],
        SidebarIconKind::Documents => &[
            Path("M8.5 5.5V4.3A1.3 1.3 0 0 1 9.8 3h6.4l3.8 3.8v10.9a1.3 1.3 0 0 1-1.3 1.3h-1.2"),
            Path(
                "M5.3 5.5h7.2l3.5 3.5v10.7A1.3 1.3 0 0 1 14.7 21H5.3A1.3 1.3 0 0 1 4 19.7V6.8A1.3 \
                 1.3 0 0 1 5.3 5.5z",
            ),
            Path("M12.5 5.5v2.7a.8.8 0 0 0 .8.8H16"),
            Path("M7 13h6M7 16h6"),
        ],
        SidebarIconKind::Downloads => &[
            Path("M12 3.5v11M7.5 10l4.5 4.5 4.5-4.5"),
            Path("M3.5 14.5v3.7a2.3 2.3 0 0 0 2.3 2.3h12.4a2.3 2.3 0 0 0 2.3-2.3v-3.7"),
        ],
        SidebarIconKind::Pictures => &[
            Rect(3.5, 4.5, 17.0, 15.0, 2.0),
            Path("M3.8 17l5-5.5 4.5 4.5 2.5-2.5 4.3 4.3"),
            Circle(16.0, 8.5, 1.6),
        ],
        SidebarIconKind::Music => &[
            Path("M9 17V6.5l10-2v10.5M9 9.5l10-2"),
            Circle(7.0, 17.0, 2.0),
            Circle(17.0, 15.0, 2.0),
        ],
        SidebarIconKind::Videos => &[
            Rect(3.5, 9.5, 17.0, 10.5, 1.5),
            Path("M3.9 9.5l-.5-2.6a1.3 1.3 0 0 1 1-1.5l13.8-2.6a1.3 1.3 0 0 1 1.5 1l.5 2.6z"),
            Path("M8.3 4.6l2.3 3.6M13.4 3.7l2.3 3.6"),
            Path("M10.5 12.5v4.5l3.8-2.25z"),
        ],
        SidebarIconKind::ThisPc => &[
            Rect(5.0, 5.0, 14.0, 10.0, 1.2),
            Path("M2.5 17h19l-.9 1.8a1.3 1.3 0 0 1-1.2.7H4.6a1.3 1.3 0 0 1-1.2-.7z"),
        ],
        SidebarIconKind::Drive => &[
            Rect(3.0, 6.5, 18.0, 11.0, 2.5),
            Path("M3 12.5h18M6 15h5"),
            Dot(17.5, 15.0, 0.7),
        ],
        SidebarIconKind::OneDrive => &[Path(
            "M7.5 18.5h10a3.5 3.5 0 0 0 .3-7A5.5 5.5 0 0 0 7.3 10.6a4 4 0 0 0 .2 7.9z",
        )],
        SidebarIconKind::TagDot(_) => &[Dot(CENTER, CENTER, LIVE * 0.25)],
    }
}

/// A white alpha mask of `kind`'s icon, `size` pixels square.
pub(crate) fn mask(kind: SidebarIconKind, size: u32) -> Vec<u8> {
    let glyph = Outline::of(shapes(kind)).fit(size);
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

type Point = (f32, f32);

/// An icon as straight segments and dots, all drawn with one round pen `weight` wide.
#[derive(Default)]
struct Outline {
    segments: Vec<(Point, Point)>,
    /// Filled circles: centre and how far the disc reaches past the pen's own round tip.
    dots: Vec<(Point, f32)>,
    weight: f32,
    /// Where the upright (x) and level (y) strokes run: what is worth a whole pixel.
    stems_x: Vec<f32>,
    stems_y: Vec<f32>,
}

impl Outline {
    /// `shapes` in the SVGs' own units and stroke.
    fn of(shapes: &[Shape]) -> Self {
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
    fn fit(mut self, size: u32) -> Self {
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
        for (a, b) in &mut self.segments {
            (*a, *b) = (put(*a), put(*b));
        }
        for (center, reach) in &mut self.dots {
            (*center, *reach) = (put(*center), *reach * scale);
        }
        self.weight = weight;
        self
    }

    /// Signed distance from `(x, y)` to the ink.
    fn distance(&self, x: f32, y: f32) -> f32 {
        let strokes = self
            .segments
            .iter()
            .map(|&(a, b)| mako_ui::sdf::segment(x, y, a.0, a.1, b.0, b.1));
        let dots = self.dots.iter().map(|&((cx, cy), reach)| (x - cx).hypot(y - cy) - reach);
        strokes.chain(dots).fold(f32::MAX, f32::min) - self.weight * 0.5
    }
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
    use finder_core::TagColor;

    const KINDS: [SidebarIconKind; 13] = [
        SidebarIconKind::Recents,
        SidebarIconKind::Applications,
        SidebarIconKind::Desktop,
        SidebarIconKind::Documents,
        SidebarIconKind::Downloads,
        SidebarIconKind::Pictures,
        SidebarIconKind::Music,
        SidebarIconKind::Videos,
        SidebarIconKind::Home,
        SidebarIconKind::OneDrive,
        SidebarIconKind::ThisPc,
        SidebarIconKind::Drive,
        SidebarIconKind::TagDot(TagColor::Blue),
    ];
    /// The sidebar's icons at 100%, 125%, 150% and 200%.
    const SIDEBAR_SIZES: [u32; 4] = [15, 19, 23, 30];

    #[test]
    fn every_icon_has_its_own_mask_at_every_size() {
        for size in 8..=64 {
            let masks = KINDS.map(|kind| mask(kind, size));
            for (i, mask) in masks.iter().enumerate() {
                assert_eq!(mask.len(), (size * size) as usize);
                assert!(mask.iter().any(|&a| a > 200), "{:?} is faint at {size}", KINDS[i]);
                assert!(!masks[..i].contains(mask), "{:?} repeats at {size}", KINDS[i]);
            }
        }
    }

    #[test]
    fn no_icon_is_cut_at_the_edges() {
        for kind in KINDS {
            for size in 8..=64 {
                let glyph = Outline::of(shapes(kind)).fit(size);
                let edge = size as f32;
                // The distance to the ink just outside the mask, all the way round.
                for i in 0..=size * 4 {
                    let along = i as f32 * 0.25;
                    for (x, y) in [(along, 0.0), (along, edge), (0.0, along), (edge, along)] {
                        let d = glyph.distance(x, y);
                        assert!(d > -0.01, "{kind:?} at {size} runs out at {x},{y} by {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn straight_strokes_are_sharp_at_every_scale() {
        // The desk's top is the widest line of the set: a row of solid pixels, and the rows
        // beside it nearly clear.
        for size in SIDEBAR_SIZES {
            let side = size as usize;
            let mask = mask(SidebarIconKind::Desktop, size);
            let column: Vec<u8> = (0..side).map(|y| mask[y * side + side / 5]).collect();
            let solid = column.iter().filter(|&&a| a > 215).count();
            let smeared = column.iter().filter(|&&a| (90..=200).contains(&a)).count();
            assert!(solid >= 1, "no solid row at {size}: {column:?}");
            assert_eq!(smeared, 0, "smeared at {size}: {column:?}");
        }
    }

    #[test]
    fn symmetric_icons_stay_symmetric() {
        for kind in [SidebarIconKind::Home, SidebarIconKind::Downloads, SidebarIconKind::ThisPc] {
            for size in SIDEBAR_SIZES {
                let glyph = Outline::of(shapes(kind)).fit(size);
                let axis = glyph.segments.iter().flat_map(|&(a, b)| [a.0, b.0]);
                let (low, high) =
                    axis.fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(x), h.max(x)));
                let center = (low + high) * 0.5;
                for i in 0..size {
                    let (x, y) = (i as f32, size as f32 * 0.6);
                    let (left, right) =
                        (glyph.distance(center - x, y), glyph.distance(center + x, y));
                    assert!((left - right).abs() < 0.05, "{kind:?} at {size}");
                }
            }
        }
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

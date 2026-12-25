//! The Finder sidebar's line icons, rasterized from Mako's own vector shapes.
//!
//! Each icon is drawn in a 24 unit square with a round pen, as SVG's `path`, `rect` and `circle`
//! elements, and at most one small part of it is solid. Sidebar rows show them at about 19 px:
//! [`mask`] gives the pen the weight of the row's text and moves the straight strokes onto whole
//! pixels.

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
    /// The inside of closed shapes, solid.
    Solid(&'static [Shape]),
}

use Shape::{Circle, Dot, Path, Rect, Solid};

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
            Path("M3 11.8L12 4l9 7.8"),
            Path("M5.6 9.6v8.2A2.2 2.2 0 0 0 7.8 20h8.4a2.2 2.2 0 0 0 2.2-2.2V9.6"),
            Solid(&[Path("M9.8 20v-4.8a1.2 1.2 0 0 1 1.2-1.2h2a1.2 1.2 0 0 1 1.2 1.2V20z")]),
        ],
        SidebarIconKind::Recents => &[Circle(12.0, 12.0, 8.5), Path("M12 7v5l3.3 2")],
        SidebarIconKind::Applications => &[
            Rect(3.4, 3.4, 6.6, 6.6, 1.9),
            Rect(14.0, 3.4, 6.6, 6.6, 1.9),
            Rect(3.4, 14.0, 6.6, 6.6, 1.9),
            Circle(17.3, 17.3, 3.3),
        ],
        SidebarIconKind::Desktop => &[
            Rect(3.0, 4.8, 18.0, 14.4, 2.6),
            Path("M3 8.4h18"),
            Solid(&[Rect(7.0, 13.8, 10.0, 2.6, 0.8)]),
        ],
        SidebarIconKind::Documents => &[
            Path(
                "M7.4 3h5.9L18.8 8.5v10.3a2.2 2.2 0 0 1-2.2 2.2H7.4a2.2 2.2 0 0 1-2.2-2.2V5.2A2.2 \
                 2.2 0 0 1 7.4 3z",
            ),
            Path("M13 3.2v3.8a1.8 1.8 0 0 0 1.8 1.8h3.8"),
        ],
        SidebarIconKind::Folder => &[
            Path(
                "M3 17V7a2.2 2.2 0 0 1 2.2-2.2h3.4a2.2 2.2 0 0 1 1.5.6l1 .9a2.2 2.2 0 0 0 \
                 1.5.6h6.2A2.2 2.2 0 0 1 21 9.1V17a2.2 2.2 0 0 1-2.2 2.2H5.2A2.2 2.2 0 0 1 3 17z",
            ),
            Path("M3 10.6h18"),
        ],
        SidebarIconKind::SmartFolder => &[
            Circle(10.4, 10.4, 6.6),
            Path("M15.3 15.3L20.4 20.4"),
        ],
        SidebarIconKind::Downloads => {
            &[Circle(12.0, 12.0, 8.5), Path("M12 7.4v8.8M8.7 12.9l3.3 3.3 3.3-3.3")]
        }
        SidebarIconKind::Pictures => &[
            Rect(3.0, 4.8, 18.0, 14.4, 2.6),
            Path("M4 18l5.2-5.6 3.6 3.8 2.6-2.6 5 4.6"),
            Dot(15.8, 9.0, 1.7),
        ],
        SidebarIconKind::Music => &[
            Path("M8.9 17.6V6.4l10.4-2.6v11.4M8.9 9.8l10.4-2.6"),
            Dot(6.5, 17.6, 2.8),
            Dot(16.9, 15.2, 2.8),
        ],
        SidebarIconKind::Videos => &[
            Rect(3.0, 4.8, 18.0, 14.4, 2.6),
            Path("M7.4 4.8v14.4M16.6 4.8v14.4"),
            Path("M3 9.6h4.4M3 14.4h4.4M16.6 9.6h4.4M16.6 14.4h4.4"),
        ],
        SidebarIconKind::ThisPc => &[
            Rect(3.0, 4.0, 18.0, 12.4, 2.4),
            Path("M12 16.4v3.6M8 20h8"),
        ],
        SidebarIconKind::Drive => &[
            Path(
                "M3 14.6l2.5-7.5A2.4 2.4 0 0 1 7.8 5.4h8.4a2.4 2.4 0 0 1 2.3 1.7l2.5 7.5v1.8a2.2 \
                 2.2 0 0 1-2.2 2.2H5.2A2.2 2.2 0 0 1 3 16.4z",
            ),
            Path("M3.4 13.4h17.2"),
            Dot(17.2, 16.1, 1.0),
        ],
        SidebarIconKind::ExternalDrive => &[
            Rect(5.2, 3.0, 13.6, 18.0, 2.6),
            Path("M5.2 15.8h13.6"),
            Dot(15.4, 18.4, 1.0),
        ],
        SidebarIconKind::OpticalDrive => &[Circle(12.0, 12.0, 9.0), Circle(12.0, 12.0, 2.8), Dot(12.0, 12.0, 1.2)],
        SidebarIconKind::Server => &[
            Rect(3.4, 4.0, 17.2, 7.0, 2.2),
            Rect(3.4, 13.0, 17.2, 7.0, 2.2),
            Dot(7.2, 7.5, 1.0),
            Dot(7.2, 16.5, 1.0),
        ],
        SidebarIconKind::Trash => &[
            Path("M4 6.4h16"),
            Path("M9 6.2V4.9A1.7 1.7 0 0 1 10.7 3.2h2.6A1.7 1.7 0 0 1 15 4.9v1.3"),
            Path("M5.8 6.6l.9 12.1a2.2 2.2 0 0 0 2.2 2.1h6.2a2.2 2.2 0 0 0 2.2-2.1l.9-12.1"),
            Path("M10 10.4v6.4M14 10.4v6.4"),
        ],
        SidebarIconKind::Eject => &[
            Path("M12 4.6l8 9.2H4z"),
            Solid(&[Path("M12 4.6l8 9.2H4z")]),
            Path("M4 19.2h16"),
        ],
        SidebarIconKind::OneDrive => &[Path(
            "M7.4 18.4h9.8a3.8 3.8 0 0 0 .7-7.5A6 6 0 0 0 6.6 9.8a4.4 4.4 0 0 0 .8 8.6z",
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
    /// Closed lines whose inside is solid.
    solids: Vec<Vec<(Point, Point)>>,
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
    fn distance(&self, x: f32, y: f32) -> f32 {
        let strokes = self
            .segments
            .iter()
            .map(|&(a, b)| mako_ui::sdf::segment(x, y, a.0, a.1, b.0, b.1));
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
        distance = distance.min(mako_ui::sdf::segment(x, y, a.0, a.1, b.0, b.1));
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
    use finder_core::TagColor;

    const KINDS: [SidebarIconKind; 20] = [
        SidebarIconKind::Recents,
        SidebarIconKind::Applications,
        SidebarIconKind::Desktop,
        SidebarIconKind::Documents,
        SidebarIconKind::Folder,
        SidebarIconKind::SmartFolder,
        SidebarIconKind::Downloads,
        SidebarIconKind::Pictures,
        SidebarIconKind::Music,
        SidebarIconKind::Videos,
        SidebarIconKind::Home,
        SidebarIconKind::OneDrive,
        SidebarIconKind::ThisPc,
        SidebarIconKind::Drive,
        SidebarIconKind::ExternalDrive,
        SidebarIconKind::OpticalDrive,
        SidebarIconKind::Server,
        SidebarIconKind::Trash,
        SidebarIconKind::Eject,
        SidebarIconKind::TagDot(TagColor::Blue),
    ];
    /// The sidebar's icons at 100%, 125%, 150% and 200%.
    const SIDEBAR_SIZES: [u32; 4] = [19, 24, 29, 38];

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
        // The folder's three level lines: rows of solid pixels, and the rows beside them nearly
        // clear.
        for size in SIDEBAR_SIZES {
            let side = size as usize;
            let mask = mask(SidebarIconKind::Folder, size);
            let column: Vec<u8> = (0..side).map(|y| mask[y * side + side * 3 / 5]).collect();
            let solid = column.iter().filter(|&&a| a > 215).count();
            let smeared = column.iter().filter(|&&a| (90..=200).contains(&a)).count();
            assert!(solid >= 3, "a line is not solid at {size}: {column:?}");
            assert_eq!(smeared, 0, "smeared at {size}: {column:?}");
        }
    }

    #[test]
    fn a_solid_part_is_full_and_ends_at_its_edge() {
        let square: &[Shape] = &[Solid(&[Rect(6.0, 6.0, 12.0, 12.0, 0.0)])];
        let outline = Outline::of(square);
        assert!((outline.distance(12.0, 12.0) + 6.0).abs() < 1e-3);
        assert!(outline.distance(6.0, 12.0).abs() < 1e-3);
        assert!((outline.distance(3.0, 12.0) - 3.0).abs() < 1e-3);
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

//! The symbols of Sonari's menus and of the site's panel, drawn here to the sizes
//! Safari 26 has them in its own: the symbol font Sonari carries has other proportions and weights.
//!
//! Each mark is laid in a room of [`ROOM`] DIPs a side, round the middle of its line's symbols. Its
//! numbers are DIPs from the room's top left corner, found by fitting strokes to how much of each
//! pixel Safari's own symbols cover at 100%; the marks Safari shows in none of its menus are drawn
//! with the same strokes and corners. A stroke may take away what is under it, for the gap round
//! a badge or an arrow.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use shell_ui::WebIcon;

use super::marks::{SHIELD, arc_distance, convex_edge, laid, segment_distance};
use super::toolbar_marks::Frame;

/// The side of a mark's room.
pub(crate) const ROOM: f32 = 24.0;

/// Half the width of a menu's strokes.
const HALF: f32 = 0.60;
/// How much thinner, each side, they are in a panel, whose words are lighter too.
const LIGHTER: f32 = 0.13;
/// The corner of the squares and of the windows, along the middle of their stroke.
const CORNER: f32 = 1.05;
/// A window's outline.
const WINDOW: Frame = Frame { x: 6.60, y: 8.10, w: 10.70, h: 8.30, r: CORNER };
/// A film's screen, wider and rounder than a window.
const SCREEN: Frame = Frame { x: 6.0, y: 8.1, w: 12.0, h: 8.3, r: 1.9 };
/// How many samples a side a pixel an edge runs through is measured at.
const GRAIN: usize = 4;

/// What a mark is beside.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Weight {
    Menu,
    Panel,
}

pub(super) type Point = (f32, f32);

pub(super) enum Shape {
    Line(Point, Point),
    /// Round its middle at a radius, clockwise between two turns, 0 being at the top.
    Arc(Point, f32, f32, f32),
    Edge(Frame),
    Full(Frame),
    Dot(Point, f32),
    /// All there is to the right of a line that goes down.
    Beyond(Point, Point),
    /// A convex shape and how round its corners are, as [`laid`] gives it, drawn in by so much;
    /// only what is right of `from`.
    Body { corners: Vec<Point>, round: f32, inset: f32, from: f32 },
    /// The outline of a wheel: its middle, its radius, how far its teeth go in and out, how many.
    Cog(Point, f32, f32, f32),
    /// An oval's outline: its middle, and its radius across and down.
    Oval(Point, f32, f32),
    /// The outline round several thick lines together: each with its ends and its radius.
    Round(Vec<(Point, Point, f32)>),
}

pub(super) struct Stroke {
    shape: Shape,
    /// Half its width; none for a shape that is full.
    half: f32,
    /// It takes away what is under it.
    clears: bool,
}

impl Stroke {
    /// How far `p` is from its edge; negative inside.
    fn distance(&self, p: Point, thicker: f32) -> f32 {
        let along = |d: f32| d - self.half - if self.clears { 0.0 } else { thicker };
        match &self.shape {
            Shape::Line(a, b) => along(segment_distance(p, *a, *b)),
            Shape::Arc(middle, radius, from, to) => along(arc_distance(p, *middle, *radius, *from, *to)),
            Shape::Edge(frame) => along(frame.distance(p).abs()),
            Shape::Full(frame) => frame.distance(p),
            Shape::Dot(middle, radius) => (p.0 - middle.0).hypot(p.1 - middle.1) - radius,
            Shape::Beyond(a, b) => {
                let (ex, ey) = (b.0 - a.0, b.1 - a.1);
                (ex * (p.1 - a.1) - ey * (p.0 - a.0)) / ex.hypot(ey)
            }
            Shape::Body { corners, round, inset, from } => {
                // It is the outside or the inside of a stroke.
                let out = if self.clears { -thicker } else { thicker };
                (convex_edge(corners, p.0, p.1) - round + inset - out).max(from - p.0)
            }
            Shape::Cog(middle, radius, teeth, count) => {
                let (x, y) = (p.0 - middle.0, p.1 - middle.1);
                let (far, turn) = (x.hypot(y), y.atan2(x) * count);
                // Flat at the tip of a tooth and between two, sloped from one to the other.
                let steep = 1.7;
                let edge = radius + teeth * (turn.cos() * steep).clamp(-1.0, 1.0);
                let slope = if (turn.cos() * steep).abs() < 1.0 { teeth * steep * count * turn.sin() / far.max(0.1) } else { 0.0 };
                along(((far - edge) / slope.hypot(1.0)).abs())
            }
            Shape::Oval(middle, across, down) => {
                let (x, y) = (p.0 - middle.0, p.1 - middle.1);
                let far = (x / across).hypot(y / down);
                let steep = (x / (across * across)).hypot(y / (down * down)).max(1e-3);
                along((far * (far - 1.0) / steep).abs())
            }
            Shape::Round(lines) => {
                let out = lines.iter().map(|(a, b, radius)| segment_distance(p, *a, *b) - radius).fold(f32::MAX, f32::min);
                along(out.abs())
            }
        }
    }
}

/// The strokes of one mark, in the order they are laid.
#[derive(Default)]
pub(super) struct Drawing(Vec<Stroke>);

impl Drawing {
    pub(super) fn lay(&mut self, shape: Shape, half: f32) -> &mut Self {
        self.0.push(Stroke { shape, half, clears: false });
        self
    }

    pub(super) fn clear(&mut self, shape: Shape, half: f32) -> &mut Self {
        self.0.push(Stroke { shape, half, clears: true });
        self
    }

    pub(super) fn path(&mut self, points: &[Point], half: f32) -> &mut Self {
        for pair in points.windows(2) {
            self.lay(Shape::Line(pair[0], pair[1]), half);
        }
        self
    }

    pub(super) fn frame(&mut self, frame: Frame, half: f32) -> &mut Self {
        self.lay(Shape::Edge(frame), half)
    }

    pub(super) fn ring(&mut self, middle: Point, radius: f32, half: f32) -> &mut Self {
        self.lay(Shape::Arc(middle, radius, 0.0, 1.0), half)
    }

    pub(super) fn dot(&mut self, middle: Point, radius: f32) -> &mut Self {
        self.lay(Shape::Dot(middle, radius), 0.0)
    }

    fn plus(&mut self, (x, y): Point, reach: f32, half: f32) -> &mut Self {
        self.path(&[(x - reach, y), (x + reach, y)], half).path(&[(x, y - reach), (x, y + reach)], half)
    }

    pub(super) fn cross(&mut self, (x, y): Point, reach: f32, half: f32) -> &mut Self {
        self.path(&[(x - reach, y - reach), (x + reach, y + reach)], half)
            .path(&[(x - reach, y + reach), (x + reach, y - reach)], half)
    }

    /// Something said: its outline, and its tail from `x` along its foot.
    fn bubble(&mut self, frame: Frame, x: f32, half: f32) -> &mut Self {
        let foot = frame.y + frame.h;
        self.frame(frame, half)
            // The outline is open where the tail leaves it.
            .clear(Shape::Line((x + 0.4, foot), (x + 1.7, foot)), half)
            .path(&[(x, foot), (x, foot + 1.9), (x + 2.1, foot)], half)
    }

    fn globe(&mut self) -> &mut Self {
        let middle = (12.0, 12.2);
        self.ring(middle, 5.4, HALF).lay(Shape::Oval(middle, 2.35, 5.4), 0.48).path(&[(6.6, 12.2), (17.4, 12.2)], 0.48)
    }

    /// What is under it is not to be: a stroke right across.
    fn struck(&mut self) -> &mut Self {
        self.clear(Shape::Line((6.2, 6.9), (17.8, 17.7)), 1.45).path(&[(6.5, 7.1), (17.5, 17.4)], HALF)
    }

    /// An upright arrow from `from` to `to`, the ends of its head `(across, back)` from its tip.
    fn arrow(&mut self, x: f32, from: f32, to: f32, (across, back): Point, half: f32) -> &mut Self {
        let ends = to - back * (to - from).signum();
        self.path(&[(x, from), (x, to)], half).path(&[(x - across, ends), (x, to), (x + across, ends)], half)
    }

    /// `front` over the same shape moved by `(x, y)`, which stops `gap` short of it.
    pub(super) fn pair(&mut self, front: Frame, (x, y): Point, gap: f32, half: f32) -> &mut Self {
        let out = half + gap;
        let around = Frame { x: front.x - out, y: front.y - out, w: front.w + out * 2.0, h: front.h + out * 2.0, r: front.r + out };
        self.frame(front.moved(x, y), half).clear(Shape::Full(around), 0.0).frame(front, half)
    }

    /// A plus in a full circle, clear of what it is over.
    fn badge(&mut self, middle: Point) -> &mut Self {
        let (x, y) = middle;
        self.clear(Shape::Dot(middle, 3.36), 0.0)
            .dot(middle, 2.58)
            .clear(Shape::Line((x - 1.25, y), (x + 1.25, y)), 0.39)
            .clear(Shape::Line((x, y - 1.25), (x, y + 1.25)), 0.39)
    }

    /// Two pages, each a little arched, from three upright strokes.
    fn book(&mut self, x: f32, y: f32) -> &mut Self {
        const ACROSS: [f32; 7] = [0.0, 0.35, 0.96, 2.56, 4.16, 4.76, 5.11];
        for page in [x, x + 5.11] {
            for downs in [[1.34, 0.63, 0.19, 0.0], [8.27, 8.01, 7.70, 7.36]] {
                let points: [Point; 7] = std::array::from_fn(|n| (page + ACROSS[n], y + downs[n.min(6 - n)]));
                self.path(&points, HALF);
            }
        }
        for (across, foot) in [(0.0, 8.19), (5.11, 8.50), (10.22, 8.19)] {
            self.path(&[(x + across, y + 1.34), (x + across, y + foot)], 0.61);
        }
        self
    }

    fn folder(&mut self) -> &mut Self {
        const HALF: f32 = 0.55;
        let (left, right, tab, top, foot, r) = (5.60, 15.94, 9.19, 10.08, 17.04, 0.92);
        self.frame(Frame { x: left, y: tab, w: right - left, h: foot - tab, r }, HALF)
            // It is lower past its tab.
            .clear(Shape::Full(Frame { x: 8.74, y: 7.2, w: 9.0, h: 3.5, r: 0.0 }), 0.0)
            .path(&[(8.74, tab), (9.20, top), (right - r, top)], HALF)
            .lay(Shape::Arc((right - r, top + r), r, 0.0, 0.25), HALF)
            .path(&[(right, top + r), (right, 13.5)], HALF)
            .path(&[(left, 11.88), (right, 11.88)], 0.38)
    }

    fn pin(&mut self) -> &mut Self {
        const HALF: f32 = 0.46;
        let (x, top, base) = (12.05, 7.82, 14.32);
        for side in [-1.0, 1.0] {
            let at = |across: f32, down: f32| (x + side * across, down);
            self.path(&[at(0.0, top), at(3.04, top), at(1.28, 9.26), at(1.28, 11.87), at(3.57, 13.42), at(3.57, base), at(0.0, base)], HALF);
        }
        self.path(&[(x - 1.28, 11.87), (x + 1.28, 11.87)], HALF).path(&[(x, base), (x, 17.90)], 0.54)
    }

    fn speaker(&mut self, x: f32, y: f32) -> &mut Self {
        let (neck, far) = (x + 1.98, x + 5.22);
        self.path(&[(x, y - 1.62), (neck, y - 1.62), (far, y - 4.16), (far, y + 4.16), (neck, y + 1.62), (x, y + 1.62), (x, y - 1.62)], 0.49)
    }

    /// A shield, empty to the right of `from`.
    fn shield(&mut self, from: f32) -> &mut Self {
        let rect = RectF::new(6.5, 5.8, 11.0, 13.2);
        let round = rect.width * 0.051;
        let body = |inset, from| Shape::Body { corners: laid(&SHIELD, rect, round), round, inset, from };
        self.lay(body(0.0, 0.0), 0.0).clear(body(1.16, from), 0.0)
    }

    /// Back to the left: half a turn at its right end. The other way when `mirrored`.
    fn back_again(&mut self, mirrored: bool) -> &mut Self {
        let at = |x: f32, y: f32| (if mirrored { 24.0 - x } else { x }, y);
        let (from, to) = if mirrored { (0.5, 1.0) } else { (0.0, 0.5) };
        self.path(&[at(7.4, 9.7), at(14.2, 9.7)], HALF)
            .lay(Shape::Arc(at(14.2, 12.75), 3.05, from, to), HALF)
            .path(&[at(14.2, 15.8), at(9.6, 15.8)], HALF)
            .path(&[at(9.9, 7.2), at(7.4, 9.7), at(9.9, 12.2)], HALF)
    }

    /// How much of each pixel of a room `side` pixels a side it covers, moved by `(dx, dy)` DIPs.
    pub(super) fn cover(&self, side: usize, s: f32, (dx, dy): Point, thicker: f32) -> Vec<u8> {
        let strokes = &self.0;
        // What of a square `wide` DIPs a side round `p` is covered, taking each edge as straight.
        let cover = |p: Point, wide: f32| {
            strokes.iter().fold(0.0f32, |cover, stroke| {
                let own = (0.5 - stroke.distance(p, thicker) / wide).clamp(0.0, 1.0);
                if stroke.clears { cover * (1.0 - own) } else { cover.max(own) }
            })
        };
        let (pixel, grain) = (1.0 / s, 1.0 / (s * GRAIN as f32));
        let mut mask = Vec::with_capacity(side * side);
        for y in 0..side {
            for x in 0..side {
                let (left, top) = (x as f32 * pixel - dx, y as f32 * pixel - dy);
                let middle = (left + pixel * 0.5, top + pixel * 0.5);
                // A pixel no edge runs through is all covered or not at all.
                let plain = strokes.iter().all(|stroke| stroke.distance(middle, thicker).abs() > pixel * 0.75);
                let covered = if plain {
                    cover(middle, pixel)
                } else {
                    (0..GRAIN * GRAIN)
                        .map(|n| cover((left + (0.5 + (n % GRAIN) as f32) * grain, top + (0.5 + (n / GRAIN) as f32) * grain), grain))
                        .sum::<f32>()
                        / (GRAIN * GRAIN) as f32
                };
                mask.push((covered * 255.0).round() as u8);
            }
        }
        mask
    }

    /// Ten seconds back: most of a turn that ends in an arrow, with its number in it. On when
    /// `mirrored`.
    fn skip(&mut self, mirrored: bool) -> &mut Self {
        const HALF: f32 = 0.55;
        let at = |x: f32, y: f32| (if mirrored { 24.0 - x } else { x }, y);
        let (from, to) = if mirrored { (0.17, 1.0) } else { (0.0, 0.83) };
        self.lay(Shape::Arc((12.0, 12.7), 5.2, from, to), HALF)
            .path(&[at(13.5, 5.7), at(11.6, 7.5), at(13.5, 9.3)], HALF)
            .path(&[(9.9, 11.5), (10.7, 10.9), (10.7, 14.9)], 0.42)
            .frame(Frame { x: 12.1, y: 10.95, w: 2.3, h: 3.9, r: 1.15 }, 0.42)
    }

    fn padlock(&mut self, shackle: f32, to: f32) -> &mut Self {
        let (x, radius, top) = (12.0, 2.35, 11.6);
        self.frame(Frame { x: 8.60, y: top, w: 6.80, h: 5.80, r: CORNER }, HALF)
            .lay(Shape::Arc((x, shackle), radius, 0.75, to), HALF)
            .path(&[(x - radius, shackle), (x - radius, top)], HALF)
    }
}

fn drawing(icon: WebIcon) -> Drawing {
    // A square and its plus, Safari's New Tab.
    const SQUARE: Frame = Frame { x: 7.61, y: 8.15, w: 8.24, h: 8.24, r: CORNER };
    const FRONT: Frame = Frame { x: 9.14, y: 10.07, w: 7.32, h: 7.32, r: 1.03 };
    const ROUND: Point = (12.0, 12.2);
    let mut d = Drawing::default();
    match icon {
        WebIcon::Add => d.plus((12.23, 12.72), 3.44, 0.67),
        WebIcon::PrivateWindow => d
            .lay(Shape::Full(Frame { x: 6.0, y: 7.54, w: 11.86, h: 9.46, r: 1.61 }), 0.0)
            .clear(Shape::Line((10.12, 12.27), (13.74, 12.27)), 0.58)
            .clear(Shape::Line((11.93, 10.46), (11.93, 14.08)), 0.58),
        WebIcon::NewTab => d.frame(SQUARE, 0.61).plus((11.73, 12.27), 1.71, 0.55),
        WebIcon::Duplicate => d.pair(FRONT, (-2.54, -2.48), 0.25, 0.61).plus((12.80, 13.73), 1.72, 0.55),
        WebIcon::Overview => d.pair(FRONT, (-2.54, -2.48), 0.25, 0.61),
        WebIcon::Grid => {
            for n in 0..6 {
                let (across, down) = ((n % 3) as f32 * 5.09, (n / 3) as f32 * 5.09);
                d.frame(Frame { x: 4.50 + across, y: 8.03 + down, w: 3.38, h: 3.38, r: 0.62 }, 0.50);
            }
            &mut d
        }
        WebIcon::Document => {
            // Its corner is folded over.
            let (left, right, top, fold, r) = (8.62, 16.10, 7.95, 3.63, 0.84);
            d.frame(Frame { x: left, y: top, w: right - left, h: 9.10, r }, 0.56)
                .clear(Shape::Beyond((right - fold, top - 0.3), (right + 0.3, top + fold)), 0.0)
                .path(&[(right - fold, top + fold), (right - fold, top), (right - fold + 0.55, top)], 0.56)
                .path(&[(right - fold + 0.55, top), (right, top + fold - 0.55), (right, top + fold), (right - fold, top + fold)], 0.56)
        }
        WebIcon::Close => d.cross((12.14, 12.80), 3.18, 0.68),
        WebIcon::Trash => {
            let (x, lid, foot, r) = (12.0, 9.11, 17.44, 0.73);
            d.frame(Frame { x: x - 1.84, y: 7.08, w: 3.68, h: 6.0, r: 1.1 }, 0.54)
                .clear(Shape::Full(Frame { x: x - 4.0, y: lid, w: 8.0, h: 8.0, r: 0.0 }), 0.0)
                .path(&[(x - 4.41, lid), (x + 4.41, lid)], 0.54)
                .path(&[(x - 3.50, lid), (x - 3.15, foot - r)], 0.54)
                .path(&[(x + 3.50, lid), (x + 3.15, foot - r)], 0.54)
                .lay(Shape::Arc((x - 3.15 + r, foot - r), r, 0.5, 0.75), 0.54)
                .lay(Shape::Arc((x + 3.15 - r, foot - r), r, 0.25, 0.5), 0.54)
                .path(&[(x - 3.15 + r, foot), (x + 3.15 - r, foot)], 0.54)
                .path(&[(x - 1.20, 11.31), (x - 1.20, 15.44)], 0.60)
                .path(&[(x + 1.20, 11.31), (x + 1.20, 15.44)], 0.60)
        }
        WebIcon::Save => {
            let front = Frame { x: 6.63, y: 10.11, w: 7.94, h: 6.84, r: 1.37 };
            let x = front.x + front.w * 0.5;
            d.pair(front, (2.32, 2.10), 0.08, 0.56)
                // Open where the arrow comes in.
                .clear(Shape::Full(Frame { x: x - 1.54, y: 9.0, w: 3.08, h: 2.2, r: 0.0 }), 0.0)
                .arrow(x, 7.71, 13.74, (1.54, 1.54), 0.56)
        }
        WebIcon::Share => d
            .frame(Frame { x: 7.62, y: 11.34, w: 7.97, h: 6.70, r: 1.44 }, 0.56)
            .clear(Shape::Full(Frame { x: 10.09, y: 10.3, w: 3.02, h: 2.2, r: 0.0 }), 0.0)
            .arrow(11.60, 14.13, 8.13, (1.54, 1.14), 0.56),
        WebIcon::Print => {
            let body = Frame { x: 6.57, y: 9.17, w: 10.45, h: 6.73, r: 1.04 };
            let x = body.x + body.w * 0.5;
            d.frame(Frame { x: x - 3.19, y: 7.33, w: 6.38, h: 6.0, r: CORNER }, 0.56)
                .clear(Shape::Full(body), 0.0)
                .frame(body, 0.56)
                .clear(Shape::Full(Frame { x: x - 3.13, y: 12.52, w: 6.26, h: 6.9, r: 0.0 }), 0.0)
                .frame(Frame { x: x - 3.13, y: 12.52, w: 6.26, h: 4.90, r: 0.70 }, 0.56)
                .path(&[(x - 1.13, 15.07), (x + 1.13, 15.07)], 0.60)
                .dot((14.77, 10.84), 0.66)
        }
        WebIcon::Book => d.book(6.62, 7.97),
        WebIcon::BookAdd => d.book(5.62, 7.45).badge((15.89, 14.62)),
        WebIcon::Pencil => d.path(&[(8.61, 15.24), (14.87, 9.27)], 0.69).path(&[(7.84, 15.99), (8.61, 15.24)], 0.45),
        WebIcon::TabsAdd => d.frame(Frame { x: 8.38, y: 7.51, w: 8.25, h: 8.25, r: CORNER }, 0.61).badge((8.38, 14.62)),
        WebIcon::ToWindow => d.frame(Frame { x: 7.39, y: 7.51, w: 10.63, h: 8.24, r: 1.03 }, 0.61).badge((7.38, 14.62)),
        WebIcon::Folder => d.folder(),
        WebIcon::FolderAdd => d.folder().badge((15.90, 11.02)),
        WebIcon::Glasses => {
            let (left, right, y, r) = (7.41, 15.44, 12.59, 2.59);
            let arm = y - 0.15;
            d.ring((left, y), r, 0.59)
                .ring((right, y), r, 0.59)
                .path(&[(left + r, arm), ((left + right) * 0.5, arm - 0.25), (right - r, arm)], 0.62)
                .path(&[(left - r - 1.17, arm), (left - r, arm)], 0.62)
                .path(&[(right + r, arm), (right + r + 1.17, arm)], 0.62)
        }
        WebIcon::Star | WebIcon::StarFull => {
            let middle = (11.78, 12.95);
            let at = |n: usize, r: f32| {
                let (sin, cos) = (n as f32 * 0.1 * std::f32::consts::TAU).sin_cos();
                (middle.0 + r * sin, middle.1 - r * cos)
            };
            let points: [Point; 11] = std::array::from_fn(|n| at(n, if n % 2 == 0 { 5.51 } else { 2.22 }));
            if icon == WebIcon::StarFull {
                d.dot(middle, 2.6);
                for n in 0..5 {
                    d.path(&[middle, at(n * 2, 3.9)], 0.9);
                }
            }
            d.path(&points, 0.54)
        }
        WebIcon::Pin => d.pin(),
        WebIcon::Unpin => {
            let (from, to) = ((6.7, 7.9), (17.4, 17.5));
            d.pin().clear(Shape::Line(from, to), 1.30).path(&[from, to], 0.54)
        }
        WebIcon::Open => d
            .frame(Frame { x: 7.60, y: 8.16, w: 8.23, h: 8.23, r: 2.02 }, 0.60)
            .path(&[(10.25, 13.74), (13.23, 10.76)], 0.49)
            .path(&[(10.90, 10.76), (13.23, 10.76), (13.23, 13.09)], 0.49),
        WebIcon::Arrange => d.arrow(9.16, 17.05, 8.80, (2.43, 2.43), 0.61).arrow(15.0, 8.80, 17.05, (2.43, 2.43), 0.61),
        WebIcon::Link => {
            // Two links on the rising diagonal: each goes all the way round its outer end, and only
            // in part round the end that is in the other.
            const AXIS: f32 = std::f32::consts::FRAC_1_SQRT_2;
            let (r, half) = (2.52, 0.59);
            for (side, turned) in [(1.0, 0.0), (-1.0, 0.5)] {
                let at = |along: f32, across: f32| (11.78 + side * AXIS * (along + across), 12.21 + side * AXIS * (across - along));
                d.lay(Shape::Arc(at(-3.28, 0.0), r, 0.375 + turned, 0.875 + turned), half)
                    .path(&[at(-3.28, r), at(-0.92, r)], half)
                    .path(&[at(-3.28, -r), at(-2.41, -r)], half)
                    .lay(Shape::Arc(at(-0.92, 0.0), r, 0.075 + turned, 0.375 + turned), half);
            }
            &mut d
        }
        WebIcon::Windows => {
            let front = Frame { x: 9.23, y: 10.34, w: 8.94, h: 6.72, r: 1.22 };
            d.pair(front, (-2.61, -2.25), 0.19, 0.56);
            for x in [11.13, 12.68, 14.23] {
                d.dot((x, 12.25), 0.49);
            }
            &mut d
        }
        WebIcon::Layers => {
            let (x, top, wide, tall) = (12.24, 7.02, 4.83, 2.88);
            let side = top + tall;
            d.path(&[(x, top), (x + wide, side), (x, side + tall), (x - wide, side), (x, top)], 0.60);
            for down in [2.37, 4.73] {
                d.path(&[(x - wide + 0.16, side + down), (x, side + tall + down), (x + wide - 0.16, side + down)], 0.60);
            }
            &mut d
        }
        WebIcon::Mute => {
            let (from, to) = ((7.30, 7.92), (16.15, 16.76));
            d.speaker(8.36, 12.14).clear(Shape::Line(from, to), 1.11).path(&[from, to], 0.49)
        }
        WebIcon::Sound => {
            d.speaker(6.90, 12.14);
            for r in [3.0, 5.3] {
                d.lay(Shape::Arc((11.82, 12.14), r, 0.12, 0.38), 0.52);
            }
            &mut d
        }
        WebIcon::Reload => {
            // The toolbar's, as large as a menu's symbol.
            let at = |x: f32, y: f32| (12.0 + x * 0.88, 13.0 + y * 0.88);
            d.lay(Shape::Arc(at(0.0, 0.0), 4.46, 0.258, 1.038), HALF).path(&[at(-0.05, -7.33), at(2.28, -4.80), at(-0.05, -2.27)], HALF)
        }
        WebIcon::Undo => d.back_again(false),
        WebIcon::Redo => d.back_again(true),
        WebIcon::Cut => {
            for side in [-1.0, 1.0] {
                d.ring((12.0 + side * 2.75, 15.9), 1.65, 0.55).path(&[(12.0 + side * 1.75, 14.55), (12.0 - side * 2.55, 7.1)], 0.58);
            }
            &mut d
        }
        WebIcon::Copy => d.pair(Frame { x: 9.60, y: 9.70, w: 6.60, h: 7.70, r: CORNER }, (-2.6, -3.0), 0.25, HALF),
        WebIcon::Paste => {
            d.frame(Frame { x: 7.60, y: 8.0, w: 8.80, h: 9.40, r: CORNER }, HALF)
                .clear(Shape::Full(Frame { x: 9.05, y: 5.9, w: 5.90, h: 3.60, r: 1.0 }), 0.0)
                .frame(Frame { x: 9.90, y: 6.80, w: 4.20, h: 2.0, r: 0.90 }, 0.52);
            for y in [12.1, 14.4] {
                d.path(&[(9.9, y), (14.1, y)], 0.40);
            }
            &mut d
        }
        WebIcon::SelectAll => {
            // The corners of what is chosen, round its words.
            d.frame(Frame { x: 6.60, y: 7.60, w: 10.80, h: 9.80, r: 1.6 }, HALF)
                .clear(Shape::Full(Frame { x: 9.4, y: 6.0, w: 5.2, h: 13.0, r: 0.0 }), 0.0)
                .clear(Shape::Full(Frame { x: 5.0, y: 10.2, w: 14.0, h: 4.6, r: 0.0 }), 0.0)
                .path(&[(9.6, 11.2), (14.4, 11.2)], 0.50)
                .path(&[(9.6, 13.8), (12.8, 13.8)], 0.50)
        }
        WebIcon::Emoji => {
            d.ring(ROUND, 5.35, HALF).lay(Shape::Arc((12.0, 12.4), 2.75, 0.32, 0.68), 0.55);
            for x in [10.15, 13.85] {
                d.dot((x, 10.7), 0.80);
            }
            &mut d
        }
        WebIcon::Mail => d.frame(WINDOW, HALF).path(&[(7.3, 8.9), (11.95, 12.9), (16.6, 8.9)], 0.50),
        WebIcon::Pause => d.path(&[(9.9, 8.6), (9.9, 15.9)], 0.85).path(&[(14.1, 8.6), (14.1, 15.9)], 0.85),
        WebIcon::Down => d.ring(ROUND, 5.35, HALF).arrow(12.0, 9.4, 14.9, (2.0, 2.0), 0.55),
        WebIcon::Check => d.ring(ROUND, 5.35, HALF).path(&[(9.6, 12.5), (11.3, 14.3), (14.4, 10.1)], 0.58),
        WebIcon::Picture => d
            .frame(WINDOW, HALF)
            .ring((9.7, 10.9), 0.90, 0.42)
            .path(&[(7.1, 15.5), (9.7, 13.2), (11.3, 14.7), (13.9, 12.1), (16.9, 14.9)], 0.50),
        WebIcon::PictureInPicture => d.frame(WINDOW, HALF).lay(Shape::Full(Frame { x: 11.6, y: 11.6, w: 4.4, h: 3.5, r: 0.7 }), 0.0),
        WebIcon::Back => d.path(&[(13.9, 7.8), (9.5, 12.2), (13.9, 16.6)], 0.66),
        WebIcon::Forward => d.path(&[(10.1, 7.8), (14.5, 12.2), (10.1, 16.6)], 0.66),
        WebIcon::Desktop => d
            .frame(Frame { x: 6.60, y: 7.10, w: 10.70, h: 7.30, r: CORNER }, HALF)
            .path(&[(11.95, 14.4), (11.95, 17.4)], HALF)
            .path(&[(9.4, 17.4), (14.5, 17.4)], HALF),
        WebIcon::Lock => d.padlock(9.4, 1.25).path(&[(14.35, 9.4), (14.35, 11.6)], HALF),
        WebIcon::Unlock => d.padlock(8.7, 1.22),
        WebIcon::Sliders => {
            for (y, x) in [(9.1, 14.4), (15.3, 9.4)] {
                d.path(&[(6.2, y), (17.8, y)], 0.50).clear(Shape::Dot((x, y), 2.1), 0.0).ring((x, y), 1.45, 0.52);
            }
            &mut d
        }
        // A disc with one half full: what is light and what is dark.
        WebIcon::Contrast => d
            .dot(ROUND, 5.35)
            .clear(Shape::Full(Frame { x: 5.0, y: 5.0, w: 7.0, h: 14.0, r: 0.0 }), 0.0)
            .ring(ROUND, 5.35, HALF),
        WebIcon::Lines => {
            for y in [8.6, 12.4, 16.2] {
                d.dot((7.0, y), 0.80).path(&[(9.9, y), (17.2, y)], HALF);
            }
            &mut d
        }
        WebIcon::Code => d
            .path(&[(8.7, 8.9), (5.4, 12.2), (8.7, 15.5)], 0.58)
            .path(&[(15.3, 8.9), (18.6, 12.2), (15.3, 15.5)], 0.58)
            .path(&[(13.2, 7.4), (10.8, 17.0)], 0.58),
        WebIcon::Zoom => d.ring((10.82, 11.03), 4.23, 0.41).path(&[(13.90, 14.11), (17.22, 17.34)], 0.62).plus((10.82, 11.03), 1.50, 0.38),
        WebIcon::Lens => d.ring((10.82, 11.03), 4.23, 0.41).path(&[(13.90, 14.11), (17.22, 17.34)], 0.62),
        WebIcon::Find => {
            let lens = (14.19, 16.02);
            d.frame(Frame { x: 6.56, y: 5.11, w: 9.85, h: 13.31, r: 1.10 }, 0.43)
                .path(&[(8.94, 8.01), (14.13, 8.01)], 0.32)
                .path(&[(8.94, 10.88), (14.13, 10.88)], 0.32)
                .clear(Shape::Dot(lens, 3.38), 0.0)
                .ring(lens, 2.23, 0.43)
                .path(&[(15.77, 17.60), (17.72, 19.78)], 0.43)
        }
        WebIcon::Gear => {
            let middle = (11.39, 11.67);
            let at = |turn: f32, r: f32| {
                let (sin, cos) = (turn * std::f32::consts::TAU).sin_cos();
                (middle.0 + r * cos, middle.1 + r * sin)
            };
            d.ring(middle, 5.14, 0.42).ring(middle, 1.07, 0.37);
            for tooth in 0..18 {
                let turn = tooth as f32 / 18.0;
                d.path(&[at(turn, 5.14), at(turn, 5.91)], 0.42);
            }
            for spoke in 0..3 {
                let turn = spoke as f32 / 3.0;
                d.path(&[at(turn, 1.07), at(turn, 5.14)], 0.35);
            }
            &mut d
        }
        WebIcon::Choose => d
            .path(&[(9.21, 11.10), (12.02, 8.25), (14.83, 11.10)], 0.78)
            .path(&[(9.21, 14.96), (12.02, 17.81), (14.83, 14.96)], 0.78),
        WebIcon::More => {
            d.ring(ROUND, 5.35, HALF);
            for x in [9.5, 12.0, 14.5] {
                d.dot((x, ROUND.1), 0.78);
            }
            &mut d
        }
        WebIcon::Shield => d.shield(12.0),
        WebIcon::Report => d
            .shield(0.0)
            .lay(Shape::Full(Frame { x: 9.75, y: 11.4, w: 4.5, h: 3.6, r: 0.8 }), 0.0)
            .lay(Shape::Arc((12.0, 10.9), 1.35, 0.75, 1.25), 0.44)
            .path(&[(10.65, 10.9), (10.65, 11.8)], 0.44)
            .path(&[(13.35, 10.9), (13.35, 11.8)], 0.44),
        WebIcon::SideBar => {
            d.frame(WINDOW, HALF).path(&[(10.55, 8.1), (10.55, 16.4)], 0.50);
            for y in [10.1, 11.6, 13.1] {
                d.path(&[(8.2, y), (8.95, y)], 0.36);
            }
            &mut d
        }
        WebIcon::TopBar => {
            d.frame(WINDOW, HALF).path(&[(6.6, 11.0), (17.3, 11.0)], 0.50);
            for x in [8.5, 10.1, 11.7] {
                d.dot((x, 9.55), 0.44);
            }
            &mut d
        }
        WebIcon::FootBar => d.frame(WINDOW, HALF).path(&[(6.6, 13.5), (17.3, 13.5)], 0.50).path(&[(8.6, 14.95), (11.6, 14.95)], 0.36),
        WebIcon::Reader => {
            d.frame(Frame { x: 7.56, y: 6.90, w: 8.80, h: 10.54, r: 1.20 }, 0.56);
            for (y, end) in [(9.7, 14.1), (11.9, 14.1), (14.1, 12.3)] {
                d.path(&[(9.8, y), (end, y)], 0.42);
            }
            &mut d
        }
        WebIcon::Camera => d
            .frame(Frame { x: 5.60, y: 8.60, w: 8.30, h: 6.80, r: 1.60 }, HALF)
            .path(&[(14.6, 11.4), (17.8, 9.4), (17.8, 14.6), (14.6, 12.6)], HALF),
        WebIcon::Microphone => d
            .frame(Frame { x: 10.10, y: 6.40, w: 3.80, h: 6.60, r: 1.90 }, 0.58)
            .lay(Shape::Arc((12.0, 11.4), 4.0, 0.25, 0.75), 0.56)
            .path(&[(12.0, 15.4), (12.0, 17.5)], 0.56)
            .path(&[(9.8, 17.5), (14.2, 17.5)], 0.56),
        WebIcon::Place => d.path(&[(17.3, 6.9), (6.7, 11.3), (11.3, 12.8), (12.8, 17.4), (17.3, 6.9)], 0.58),
        WebIcon::Bell => d
            .lay(Shape::Arc((12.0, 10.4), 3.5, 0.75, 1.25), 0.58)
            .path(&[(8.5, 10.4), (8.3, 12.9), (6.9, 15.0), (17.1, 15.0), (15.7, 12.9), (15.5, 10.4)], 0.58)
            .path(&[(12.0, 6.1), (12.0, 6.9)], 0.58)
            .lay(Shape::Arc((12.0, 16.1), 1.5, 0.31, 0.69), 0.58),
        WebIcon::Sensors => {
            d.dot(ROUND, 1.25);
            for r in [3.4, 5.8] {
                for turn in [0.25, 0.75] {
                    d.lay(Shape::Arc(ROUND, r, turn - 0.1, turn + 0.1), 0.52);
                }
            }
            &mut d
        }
        WebIcon::Letters => d
            .path(&[(6.4, 16.5), (9.8, 7.7), (13.2, 16.5)], 0.58)
            .path(&[(7.7, 13.5), (11.9, 13.5)], 0.52)
            .ring((15.9, 14.6), 1.75, 0.50)
            .path(&[(17.65, 12.5), (17.65, 16.5)], 0.50),
        WebIcon::Keys => {
            d.frame(WINDOW, HALF);
            for x in [10.17, 13.73] {
                d.path(&[(x, 8.7), (x, 12.1)], 0.78).path(&[(x, 12.1), (x, 16.4)], 0.36);
            }
            &mut d
        }
        WebIcon::Cookie => {
            d.lay(Shape::Arc(ROUND, 5.4, 0.28, 1.05), HALF)
                .path(&[(13.7, 7.0), (13.9, 9.3), (15.6, 9.6), (16.0, 11.4), (17.3, 12.2)], 0.50)
                .dot((12.6, 11.8), 0.55);
            for chip in [(10.2, 10.3), (9.7, 14.2), (13.4, 14.6)] {
                d.dot(chip, 0.80);
            }
            &mut d
        }
        WebIcon::Play => d.path(&[(9.2, 7.9), (16.4, 12.2), (9.2, 16.5), (9.2, 7.9)], HALF),
        WebIcon::Speed => d
            .lay(Shape::Arc((12.0, 13.1), 5.2, 0.63, 1.37), HALF)
            .path(&[(12.0, 13.1), (14.3, 10.3)], 0.55)
            .dot((12.0, 13.1), 1.05),
        WebIcon::SkipBack => d.skip(false),
        WebIcon::SkipForward => d.skip(true),
        WebIcon::Repeat => {
            for turned in [false, true] {
                let at = |x: f32, y: f32| if turned { (24.0 - x, 24.4 - y) } else { (x, y) };
                let from = if turned { 0.25 } else { 0.75 };
                d.path(&[at(6.7, 12.0), at(6.7, 11.0)], HALF)
                    .lay(Shape::Arc(at(8.4, 11.0), 1.7, from, from + 0.25), HALF)
                    .path(&[at(8.4, 9.3), at(16.9, 9.3)], HALF)
                    .path(&[at(14.9, 7.3), at(16.9, 9.3), at(14.9, 11.3)], HALF);
            }
            &mut d
        }
        WebIcon::FullScreen => {
            for turned in [false, true] {
                let at = |x: f32, y: f32| if turned { (24.0 - x, 24.4 - y) } else { (x, y) };
                d.path(&[at(12.9, 11.3), at(16.6, 7.6)], HALF).path(&[at(13.2, 7.6), at(16.6, 7.6), at(16.6, 11.0)], HALF);
            }
            &mut d
        }
        WebIcon::Captions => d
            .frame(SCREEN, HALF)
            .path(&[(8.4, 12.2), (10.9, 12.2)], 0.50)
            .path(&[(12.7, 12.2), (15.6, 12.2)], 0.50)
            .path(&[(8.4, 14.3), (12.9, 14.3)], 0.50)
            .path(&[(14.7, 14.3), (15.6, 14.3)], 0.50),
        WebIcon::Film => d.frame(SCREEN, HALF).path(&[(10.8, 10.4), (13.9, 12.25), (10.8, 14.1), (10.8, 10.4)], 0.50),
        WebIcon::Translate => {
            // Ours in outline, and before it another, full, with another writing in it.
            d.bubble(Frame { x: 5.25, y: 7.04, w: 8.1, h: 6.1, r: 2.0 }, 6.9, 0.52)
                .path(&[(6.95, 11.55), (8.3, 8.6), (9.65, 11.55)], 0.44)
                .path(&[(7.45, 10.6), (9.15, 10.6)], 0.38);
            let front = Frame { x: 10.77, y: 9.1, w: 8.62, h: 6.9, r: 2.0 };
            d.clear(Shape::Full(Frame { x: front.x - 0.85, y: front.y - 0.85, w: front.w + 1.7, h: front.h + 1.7, r: front.r + 0.85 }), 0.0)
                .lay(Shape::Full(front), 0.0)
                .path(&[(15.2, 15.6), (17.0, 17.2), (17.1, 15.5), (16.0, 15.8)], 0.45)
                .clear(Shape::Line((15.1, 10.35), (15.1, 11.1)), 0.42)
                .clear(Shape::Line((13.0, 11.35), (17.2, 11.35)), 0.42)
                .clear(Shape::Line((16.4, 11.6), (13.4, 14.7)), 0.42)
                .clear(Shape::Line((13.9, 11.6), (16.9, 14.7)), 0.42)
        }
        WebIcon::Original => d
            .bubble(Frame { x: 6.3, y: 7.0, w: 11.4, h: 8.4, r: 2.4 }, 8.8, HALF)
            .path(&[(9.75, 13.4), (12.0, 8.95), (14.25, 13.4)], 0.52)
            .path(&[(10.6, 11.95), (13.4, 11.95)], 0.46),
        WebIcon::LeaveTongue => d.bubble(Frame { x: 6.3, y: 7.0, w: 11.4, h: 8.4, r: 2.4 }, 8.8, HALF).struck(),
        WebIcon::Globe => d.globe(),
        WebIcon::LeaveSite => d.globe().struck(),
        WebIcon::PageTongue => d
            .frame(Frame { x: 7.56, y: 6.60, w: 8.88, h: 11.2, r: 1.4 }, 0.56)
            .path(&[(9.85, 14.3), (12.0, 9.9), (14.15, 14.3)], 0.48)
            .path(&[(10.65, 12.9), (13.35, 12.9)], 0.42),
        WebIcon::Clock => d.ring(ROUND, 5.4, HALF).path(&[(12.0, 8.9), (12.0, 12.2), (14.3, 13.6)], 0.55),
        WebIcon::Console => d.frame(WINDOW, HALF).path(&[(8.9, 10.3), (10.9, 12.2), (8.9, 14.1)], 0.52).path(&[(12.0, 14.2), (14.9, 14.2)], 0.50),
        WebIcon::Devices => {
            let phone = Frame { x: 12.60, y: 10.10, w: 4.80, h: 7.30, r: CORNER };
            d.frame(Frame { x: 6.60, y: 7.10, w: 8.10, h: 10.30, r: CORNER }, HALF).clear(Shape::Full(Frame { x: 11.45, y: 8.95, w: 7.10, h: 9.60, r: 2.20 }), 0.0).frame(phone, HALF)
        }
        WebIcon::Record => d.ring(ROUND, 5.4, HALF).dot(ROUND, 2.9),
        WebIcon::Puzzle => {
            // Open on its left side and out on its right one, as the toolbar's.
            let piece = Frame { x: 6.60, y: 7.90, w: 8.60, h: 9.10, r: CORNER };
            let (y, neck, radius, out) = (12.45, 0.98, 1.50, 1.64);
            d.frame(piece, HALF);
            for edge in [piece.x, piece.x + piece.w] {
                d.clear(Shape::Full(Frame { x: edge - 0.9, y: y - neck, w: 1.8, h: neck * 2.0, r: 0.0 }), 0.0);
            }
            let from = (neck / radius).asin();
            for edge in [piece.x, piece.x + piece.w] {
                let round: Vec<Point> = std::iter::once((edge, y - neck))
                    .chain((0..=14).map(|n| {
                        let turn = from + (std::f32::consts::TAU - from * 2.0) * n as f32 / 14.0;
                        (edge + out - radius * turn.cos(), y - radius * turn.sin())
                    }))
                    .chain(std::iter::once((edge, y + neck)))
                    .collect();
                d.path(&round, HALF);
            }
            &mut d
        }
    };
    d
}

/// The left and the bottom edge of a mark made of upright and level strokes, where they are on whole
/// pixels at 100%, as Safari's are. They are kept so at every scale, for those strokes to stay sharp.
fn edges(icon: WebIcon) -> (Option<f32>, Option<f32>) {
    let (left, bottom) = match icon {
        WebIcon::PrivateWindow
        | WebIcon::Mail
        | WebIcon::Picture
        | WebIcon::PictureInPicture
        | WebIcon::Grid
        | WebIcon::SideBar
        | WebIcon::TopBar
        | WebIcon::FootBar
        | WebIcon::Keys => (6.0, 17.0),
        WebIcon::NewTab | WebIcon::Open => (7.0, 17.0),
        WebIcon::Duplicate | WebIcon::Overview | WebIcon::Print | WebIcon::Desktop | WebIcon::Devices | WebIcon::SelectAll => (6.0, 18.0),
        WebIcon::Lock | WebIcon::Unlock => (8.0, 18.0),
        WebIcon::Paste | WebIcon::Reader => (7.0, 18.0),
        WebIcon::Copy => (9.0, 18.0),
        WebIcon::Camera => (5.0, 16.0),
        WebIcon::Trash => return (None, Some(18.0)),
        // The outline of one bubble and the foot of the other.
        WebIcon::Translate => (4.73, 16.0),
        WebIcon::Save | WebIcon::Book | WebIcon::Windows => return (Some(6.0), None),
        WebIcon::BookAdd | WebIcon::Folder | WebIcon::FolderAdd => return (Some(5.0), None),
        WebIcon::Share => return (Some(7.0), None),
        WebIcon::Document => return (Some(8.0), None),
        _ => return (None, None),
    };
    (Some(left), Some(bottom))
}

/// Whether its numbers are a panel's, where Safari shows it, and not a menu's.
fn from_a_panel(icon: WebIcon) -> bool {
    matches!(icon, WebIcon::Zoom | WebIcon::Lens | WebIcon::Find | WebIcon::Gear | WebIcon::Choose)
}

/// How many pixels a side the room of a mark is.
pub(crate) fn room(s: f32) -> usize {
    (ROOM * s).ceil().max(1.0) as usize
}

/// How much of each pixel of its room the mark covers.
pub(crate) fn mask(icon: WebIcon, weight: Weight, s: f32) -> Vec<u8> {
    let side = room(s);
    let thicker = match (from_a_panel(icon), weight) {
        (true, Weight::Menu) => LIGHTER,
        (false, Weight::Panel) => -LIGHTER,
        _ => 0.0,
    };
    // How far to move it for its edges to fall on whole pixels.
    let settle = |edge: Option<f32>, out: f32| edge.map_or(0.0, |edge| (((edge + out) * s).round() - (edge + out) * s) / s);
    let (left, bottom) = edges(icon);
    let (dx, dy) = (settle(left, -thicker), settle(bottom, thicker));
    drawing(icon).cover(side, s, (dx, dy), thicker)
}

/// The marks of the panels drawn so far, each kept for the scale it was drawn at.
#[derive(Default)]
pub(super) struct PanelMarks {
    scale: f32,
    drawn: HashMap<WebIcon, Vec<u8>>,
}

impl PanelMarks {
    /// `icon` with the middle of its room at `(cx, cy)`.
    pub(super) fn draw(&mut self, canvas: &mut Canvas<'_>, icon: WebIcon, (cx, cy): Point, argb: u32, s: f32) {
        if self.scale != s {
            // The window went to a screen of another scale: the marks of the last one are done with.
            self.drawn.clear();
            self.scale = s;
        }
        let side = room(s);
        let mask = self.drawn.entry(icon).or_insert_with(|| mask(icon, Weight::Panel, s));
        let corner = |middle: f32| (middle - side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, side, side, corner(cx), corner(cy), argb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The box round what a mark covers by at least `least` of 255, in DIPs from its room's corner.
    fn covered(icon: WebIcon, weight: Weight, s: f32, least: u8) -> [f32; 4] {
        let (side, mask) = (room(s), mask(icon, weight, s));
        let mut around = [f32::MAX, f32::MAX, 0.0f32, 0.0f32];
        for (n, _) in mask.iter().enumerate().filter(|&(_, &c)| c >= least) {
            let (x, y) = ((n % side) as f32 / s, (n / side) as f32 / s);
            around = [around[0].min(x), around[1].min(y), around[2].max(x + 1.0 / s), around[3].max(y + 1.0 / s)];
        }
        around
    }

    #[test]
    fn every_mark_keeps_its_place_and_its_size_at_every_scale_and_weight() {
        for icon in WebIcon::ALL {
            let at_one = covered(icon, Weight::Menu, 1.0, 60);
            for weight in [Weight::Menu, Weight::Panel] {
                for s in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
                    let now = covered(icon, weight, s, 60);
                    assert!(now[0] >= 2.0 && now[1] >= 2.0 && now[2] <= 22.0 && now[3] <= 22.0, "{icon:?} stays in its room at {s}: {now:?}");
                    for (a, b) in now.iter().zip(at_one) {
                        assert!((a - b).abs() <= 1.3, "{icon:?} {weight:?} at {s}: {now:?}, {at_one:?} at 1");
                    }
                }
            }
        }
    }

    #[test]
    fn a_panels_strokes_are_lighter_than_a_menus() {
        let ink = |icon, weight| mask(icon, weight, 2.0).iter().map(|&c| u32::from(c)).sum::<u32>();
        for icon in WebIcon::ALL {
            assert!(ink(icon, Weight::Panel) < ink(icon, Weight::Menu), "{icon:?}");
        }
    }

    #[test]
    fn upright_and_level_strokes_are_sharp_at_every_scale() {
        // A square's left side and its foot: a full pixel right where it starts, none before it.
        for weight in [Weight::Menu, Weight::Panel] {
            for s in [1.0f32, 1.25, 1.5, 2.0] {
                let (side, mask) = (room(s), mask(WebIcon::NewTab, weight, s));
                let row: Vec<u8> = (0..side).map(|x| mask[(12.0 * s) as usize * side + x]).collect();
                let column: Vec<u8> = (0..side).rev().map(|y| mask[y * side + (9.0 * s) as usize]).collect();
                for line in [row, column] {
                    let first = line.iter().position(|&c| c > 12).expect("a stroke");
                    assert!(line[first] > 235, "{weight:?} at {s}: {line:?}");
                }
            }
        }
    }

    /// Writes every mark at four scales, in light and in dark, and the masks of a menu at 100% to
    /// compare with Safari's own, to `MAKO_SONARI_SNAPSHOT_DIR`.
    #[test]
    #[ignore = "writes pictures"]
    fn menu_marks_snapshot() {
        let dir = std::path::PathBuf::from(std::env::var("MAKO_SONARI_SNAPSHOT_DIR").expect("the folder to write to"));
        for (name, paper, ink) in [("light", 0xFF_F6F6F6u32, 0xFF_252525u32), ("dark", 0xFF_26262A, 0xFF_EDEDED)] {
            let (cell, across) = (150usize, 13usize);
            let (w, h) = (cell * across, 116 * WebIcon::ALL.len().div_ceil(across));
            let mut pixels = vec![paper; w * h];
            let mut canvas = Canvas::new(&mut pixels, w, h);
            for (n, icon) in WebIcon::ALL.into_iter().enumerate() {
                let (left, top) = ((n % across * cell) as i32, (n / across * 116) as i32);
                for (s, x, y, weight) in [(1.0, 2, 4, Weight::Menu), (1.0, 2, 34, Weight::Panel), (1.5, 0, 64, Weight::Menu), (2.0, 36, 4, Weight::Menu), (2.0, 36, 58, Weight::Panel), (2.5, 88, 30, Weight::Menu)] {
                    canvas.blit_alpha_mask(&mask(icon, weight, s), room(s), room(s), left + x, top + y, ink);
                }
            }
            let rgb: Vec<u8> = pixels.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let png = crate::test_png::encode_png(w as u32, h as u32, &rgb);
            std::fs::write(dir.join(format!("menu-marks-{name}.png")), png).expect("written");
        }
        let mut told = String::new();
        for icon in WebIcon::ALL {
            for weight in [Weight::Menu, Weight::Panel] {
                let mask: Vec<String> = mask(icon, weight, 1.0).iter().map(u8::to_string).collect();
                told += &format!("{icon:?} {weight:?} {}\n", mask.join(" "));
            }
        }
        std::fs::write(dir.join("menu-marks.txt"), told).expect("written");
    }
}

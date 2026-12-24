//! The toolbar's, the address field's and the sidebar's icons, drawn here to the sizes Safari 26
//! has them: the symbol font Sonari carries has other proportions and weights.
//!
//! Each mark is laid in a room of [`ROOM`] DIPs a side, the button it is on or, in the sidebar, as
//! much round the middle of its line's symbols. Its numbers are DIPs
//! from the room's top left corner, found by fitting strokes to how much of each pixel Safari's
//! own icons cover at 100%, in light and in dark. The strokes of a mark are one shape: where two
//! of them meet, ink that lets what is behind through is not laid twice.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;

use super::marks::{arc_distance, band, segment_distance};

/// The side of a mark's room, a toolbar button's.
pub(super) const ROOM: f32 = super::glass::ITEM;

/// Half the width of a stroke in the field, where they are lighter than in the toolbar.
const FIELD_HALF: f32 = 0.52;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Icon {
    Sidebar,
    /// The small chevron of a button with a menu, in the last [`ROOM`] of the button.
    Chevron,
    Back,
    Forward,
    Home,
    Share,
    NewTab,
    Overview,
    Downloads,
    Extensions,
    /// The field's, in its first [`ROOM`]: the page menu, the sheet of a page that can be read and
    /// the lens.
    Page,
    Sheet,
    Search,
    /// Before the address, in the middle of its room: full, or in outline.
    Lock,
    OpenLock,
    /// The sidebar's: the Start Page, Favorites, the Reading List and History.
    Laptop,
    Book,
    Glasses,
    Clock,
    /// At the end of a line of the sidebar that opens in place: closed, and open.
    Closed,
    Opened,
}

/// The Downloads button's circle, which its progress runs round: its middle and its radius.
pub(super) const DOWNLOADS_RING: (f32, f32, f32) = (18.37, 18.63, 7.61);
/// Where the middle of the reload arrow's circle is, and the middle of the cross that takes its
/// place while the page loads: from the field's right edge, and from its top.
pub(super) const RELOAD: (f32, f32) = (13.40, 19.38);
pub(super) const STOP: (f32, f32) = (12.90, 18.91);

type Point = (f32, f32);

/// A rounded rectangle a stroke runs along.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub r: f32,
}

impl Frame {
    /// How far `p` is from its edge; negative inside.
    pub(super) fn distance(self, p: Point) -> f32 {
        let (qx, qy) = (
            (p.0 - self.x - self.w * 0.5).abs() - self.w * 0.5 + self.r,
            (p.1 - self.y - self.h * 0.5).abs() - self.h * 0.5 + self.r,
        );
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - self.r
    }

    pub(super) fn moved(self, x: f32, y: f32) -> Self {
        Self { x: self.x + x, y: self.y + y, ..self }
    }
}

/// Draws with strokes measured in DIPs, at `s` pixels a DIP.
struct Pen {
    s: f32,
}

impl Pen {
    /// What a stroke `half` wide each side of its middle covers of the pixel `d` from it.
    fn stroke(&self, d: f32, half: f32) -> f32 {
        band(d.abs() * self.s, half * self.s)
    }

    fn line(&self, p: Point, a: Point, b: Point, half: f32) -> f32 {
        self.stroke(segment_distance(p, a, b), half)
    }

    /// Lines from `ends` that meet at `tip`.
    fn head(&self, p: Point, tip: Point, ends: [Point; 2], half: f32) -> f32 {
        self.line(p, ends[0], tip, half).max(self.line(p, ends[1], tip, half))
    }

    /// What is on the side of a line where `d` is positive.
    fn past(&self, d: f32) -> f32 {
        (d * self.s + 0.5).clamp(0.0, 1.0)
    }
}

impl Icon {
    #[cfg(test)]
    pub(super) const ALL: [Self; 21] = [
        Self::Sidebar,
        Self::Chevron,
        Self::Back,
        Self::Forward,
        Self::Home,
        Self::Share,
        Self::NewTab,
        Self::Overview,
        Self::Downloads,
        Self::Extensions,
        Self::Page,
        Self::Sheet,
        Self::Search,
        Self::Lock,
        Self::OpenLock,
        Self::Laptop,
        Self::Book,
        Self::Glasses,
        Self::Clock,
        Self::Closed,
        Self::Opened,
    ];

    /// The left and the bottom edge of a mark made of upright and level strokes. They are kept on
    /// whole pixels at every scale, as Safari's are, so that those strokes stay sharp.
    fn edges(self) -> Option<Point> {
        match self {
            Self::Sidebar => Some((10.0, 26.0)),
            Self::Home => Some((11.0, 26.0)),
            Self::Share => Some((11.0, 27.0)),
            Self::NewTab => Some((17.0, 19.0)),
            Self::Overview => Some((13.0, 27.0)),
            Self::Extensions => Some((8.0, 26.0)),
            Self::Page | Self::Sheet => Some((10.0, 25.0)),
            Self::Lock | Self::OpenLock => Some((14.0, 23.0)),
            Self::Laptop => Some((11.0, 22.0)),
            Self::Book => Some((9.0, 25.0)),
            _ => None,
        }
    }

    /// How much of the pixel whose middle is `p` the mark covers.
    fn cover(self, pen: &Pen, p: Point) -> f32 {
        let (x, y) = p;
        match self {
            Self::Sidebar => {
                let frame = Frame { x: 10.70, y: 11.60, w: 17.91, h: 13.70, r: 2.52 };
                let edge = frame.distance(p);
                let divider = pen.stroke(x - 17.05, 0.67).min(pen.past(-edge));
                let rows = (0..3)
                    .map(|n| {
                        let y = 14.84 + 2.19 * n as f32;
                        pen.line(p, (13.12, y), (14.73, y), 0.46)
                    })
                    .fold(0.0, f32::max);
                let edge = pen.stroke(edge, 0.70);
                (edge + divider - edge * divider).max(rows)
            }
            Self::Chevron => pen.head(p, (17.57, 20.18), [(13.83, 16.48), (21.31, 16.48)], 0.74),
            Self::Back => pen.head(p, (14.78, 17.92), [(21.24, 11.70), (21.24, 24.14)], 0.84),
            Self::Forward => pen.head(p, (21.33, 17.92), [(14.87, 11.70), (14.87, 24.14)], 0.84),
            Self::Home => {
                // The walls start under the roof, which reaches out over them; the door is open below.
                let walls = Frame { x: 11.70, y: 11.0, w: 12.60, h: 14.30, r: 2.0 };
                let door = Frame { x: 16.05, y: 19.75, w: 3.90, h: 9.0, r: 1.1 };
                pen.head(p, (18.0, 10.20), [(9.40, 17.60), (26.60, 17.60)], 0.74)
                    .max(pen.stroke(walls.distance(p), 0.70) * pen.past(y - 15.9))
                    .max(pen.stroke(door.distance(p), 0.62) * pen.past(25.3 - y))
            }
            Self::Share => {
                let tray = Frame { x: 11.70, y: 14.51, w: 13.20, h: 11.79, r: 2.60 };
                let stem = 18.32;
                // The tray is open at the top, where the arrow comes out of it.
                let open = if y < 20.0 { pen.past((x - stem).abs() - 2.12) } else { 1.0 };
                (pen.stroke(tray.distance(p), 0.70) * open)
                    .max(pen.line(p, (stem, 9.26), (stem, 19.71), 0.70))
                    .max(pen.head(p, (stem, 9.26), [(stem - 2.60, 11.55), (stem + 2.60, 11.55)], 0.70))
            }
            Self::NewTab => {
                let (cx, cy, reach, half) = (17.795, 18.205, 6.6, 0.795);
                let upright = pen.stroke(x - cx, half).min(pen.past(reach - (y - cy).abs()));
                let level = pen.stroke(y - cy, half).min(pen.past(reach - (x - cx).abs()));
                // They cross at right angles: a pixel both cover in part is covered by more than either.
                upright + level - upright * level
            }
            Self::Overview => {
                let front = Frame { x: 13.71, y: 14.24, w: 12.07, h: 12.05, r: 1.82 };
                let edge = front.distance(p);
                let back = pen.stroke(front.moved(-4.04, -3.77).distance(p), 0.71);
                // The one behind goes as far as the front one's outer edge, and stops there.
                pen.stroke(edge, 0.71) + back * pen.past(edge - 0.71)
            }
            Self::Downloads => {
                let (cx, cy, radius) = DOWNLOADS_RING;
                let foot = (cx, 22.10);
                pen.stroke((x - cx).hypot(y - cy) - radius, 0.74)
                    .max(pen.line(p, (cx, 15.17), foot, 0.65))
                    .max(pen.head(p, foot, [(cx - 2.70, 19.61), (cx + 2.70, 19.61)], 0.65))
            }
            Self::Extensions => {
                // A piece of a puzzle: open on its left side and out on its right one.
                let piece = Frame { x: 8.70, y: 10.75, w: 13.78, h: 14.55, r: 1.77 };
                let (cy, neck, radius, out) = (18.04, 1.56, 2.38, 2.62);
                let side = (x - piece.x).abs().min((x - piece.x - piece.w).abs());
                let open = if side < 1.4 { pen.past((y - cy).abs() - neck) } else { 1.0 };
                let half = 0.70;
                let mut cover = pen.stroke(piece.distance(p), half) * open;
                // Where the round part starts, up from the middle of the side it opens on.
                let turn = (neck / radius).asin() / std::f32::consts::TAU;
                let start = radius * (1.0 - (neck / radius).powi(2)).sqrt();
                for edge in [piece.x, piece.x + piece.w] {
                    let middle = (edge + out, cy);
                    let round = arc_distance(p, middle, radius, 0.75 + turn, 1.75 - turn);
                    cover = cover.max(pen.stroke(round, half));
                    for y in [cy - neck, cy + neck] {
                        cover = cover.max(pen.line(p, (edge, y), (middle.0 - start, y), half));
                    }
                }
                cover
            }
            Self::Page => {
                let picture = Frame { x: 10.52, y: 11.91, w: 10.43, h: 6.03, r: 1.44 };
                [(21.22, 11.35), (24.495, 8.12)]
                    .into_iter()
                    .map(|(down, across)| pen.line(p, (10.52, down), (10.0 + across - 0.52, down), 0.505))
                    .fold(pen.stroke(picture.distance(p), FIELD_HALF), f32::max)
            }
            Self::Sheet => {
                let sheet = Frame { x: 10.52, y: 11.92, w: 9.62, h: 12.56, r: 1.40 };
                [(14.68, 17.67), (16.90, 17.67), (19.11, 15.52)]
                    .into_iter()
                    .map(|(down, end)| pen.line(p, (13.13, down), (end, down), 0.385))
                    .fold(pen.stroke(sheet.distance(p), FIELD_HALF), f32::max)
            }
            Self::Search => {
                let (cx, cy, radius) = (14.07, 17.55, 4.5);
                pen.stroke((x - cx).hypot(y - cy) - radius, 0.56)
                    .max(pen.line(p, (cx + 3.16, cy + 3.21), (20.61, 24.19), 0.75))
            }
            Self::Lock | Self::OpenLock => {
                let body = Frame { x: 14.52, y: 16.52, w: 6.96, h: 5.96, r: 0.90 };
                let (cx, radius, top) = (18.0, 2.47, 12.12);
                let turn = (cx, top + radius);
                let edge = body.distance(p);
                let mut cover = pen.stroke(edge, FIELD_HALF).max(pen.stroke(arc_distance(p, turn, radius, 0.75, 1.25), FIELD_HALF));
                for x in [cx - radius, cx + radius] {
                    cover = cover.max(pen.line(p, (x, turn.1), (x, body.y), FIELD_HALF));
                }
                if self == Self::Lock { cover.max(pen.past(-edge)) } else { cover }
            }
            Self::Laptop => {
                // The screen lets some of what is behind it through; it stands on the keyboard.
                let screen = Frame { x: 11.50, y: 12.20, w: 12.73, h: 12.0, r: 1.30 };
                let keyboard = Frame { x: 9.16, y: 20.51, w: 17.32, h: 1.49, r: 0.30 };
                let edge = screen.distance(p);
                let above = pen.past(keyboard.y - y);
                (pen.stroke(edge, 0.50).max(pen.past(-edge) * 0.31) * above + pen.past(-keyboard.distance(p))).min(1.0)
            }
            Self::Book => {
                // Two pages, each a little arched, from three upright strokes.
                const PAGE: f32 = 8.0;
                const ACROSS: [f32; 5] = [0.0, 1.36, 4.0, 6.64, PAGE];
                let left = 9.66;
                let mut pages = 0.0f32;
                for page in [left, left + PAGE] {
                    for [side, near, middle] in [[13.95, 12.31, 12.01], [24.02, 23.33, 22.69]] {
                        let down = [side, near, middle, near, side];
                        for n in 0..4 {
                            let at = |n: usize| (page + ACROSS[n], down[n]);
                            pages = pages.max(pen.line(p, at(n), at(n + 1), 0.575));
                        }
                    }
                }
                let sides = [(0.0, 23.90), (PAGE, 24.34), (PAGE * 2.0, 23.90)]
                    .into_iter()
                    .map(|(across, foot)| pen.line(p, (left + across, 13.95), (left + across, foot), 0.66))
                    .fold(0.0, f32::max);
                pages + sides - pages * sides
            }
            Self::Glasses => {
                let (left, right, cy, radius) = (13.04, 22.55, 17.24, 3.26);
                let bridge = ((left + right) * 0.5, 16.66);
                [left, right]
                    .into_iter()
                    .map(|cx| pen.stroke((x - cx).hypot(y - cy) - radius, 0.52))
                    .fold(0.0, f32::max)
                    .max(pen.head(p, bridge, [(left + radius, 16.97), (right - radius, 16.97)], 0.595))
                    .max(pen.line(p, (8.78, 17.07), (left - radius, 17.07), 0.595))
                    .max(pen.line(p, (right + radius, 17.07), (26.86, 17.07), 0.595))
            }
            Self::Clock => {
                let middle = (17.95, 18.0);
                pen.stroke((x - middle.0).hypot(y - middle.1) - 7.61, 0.69)
                    .max(pen.head(p, middle, [(middle.0, 13.20), (middle.0 + 3.05, 19.76)], 0.65))
            }
            Self::Closed => pen.head(p, (20.94, 18.5), [(16.06, 13.66), (16.06, 23.34)], 0.555),
            Self::Opened => pen.head(p, (18.5, 21.34), [(13.66, 16.46), (23.34, 16.46)], 0.555),
        }
    }
}

/// The marks drawn so far, each kept for the scale it was drawn at: a frame only lays them down.
#[derive(Default)]
pub(super) struct ToolbarMarks {
    scale: f32,
    drawn: HashMap<Icon, Vec<u8>>,
}

impl ToolbarMarks {
    /// `mark` in the room whose top left corner is `(x, y)`.
    pub(super) fn draw(&mut self, canvas: &mut Canvas<'_>, mark: Icon, x: f32, y: f32, argb: u32, s: f32) {
        if self.scale != s {
            // The window went to a screen of another scale: the marks of the last one are done with.
            self.drawn.clear();
            self.scale = s;
        }
        let side = room(s);
        let mask = self.drawn.entry(mark).or_insert_with(|| mask(mark, s));
        canvas.blit_alpha_mask(mask, side, side, x.round() as i32, y.round() as i32, argb);
    }
}

fn room(s: f32) -> usize {
    (ROOM * s).ceil().max(1.0) as usize
}

fn mask(mark: Icon, s: f32) -> Vec<u8> {
    let side = room(s);
    // How far to move it for its edges to fall on whole pixels.
    let settle = |edge: f32| ((edge * s).round() - edge * s) / s;
    let (dx, dy) = mark.edges().map_or((0.0, 0.0), |(left, bottom)| (settle(left), settle(bottom)));
    let pen = Pen { s };
    let mut mask = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            let p = ((x as f32 + 0.5) / s - dx, (y as f32 + 0.5) / s - dy);
            mask.push((mark.cover(&pen, p) * 255.0).round() as u8);
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first and the last column and row a mark inks, in DIPs, by how much of them it covers.
    fn reach(mark: Icon, s: f32) -> [f32; 4] {
        let side = room(s);
        let mask = mask(mark, s);
        let most = |line: usize, upright: bool| {
            (0..side)
                .map(|n| if upright { mask[n * side + line] } else { mask[line * side + n] })
                .max()
                .unwrap_or(0) as f32
                / 255.0
        };
        let span = |upright: bool| {
            let first = (0..side).find(|&n| most(n, upright) > 0.02).unwrap_or(0);
            let last = (0..side).rev().find(|&n| most(n, upright) > 0.02).unwrap_or(0);
            (
                (first as f32 + 1.0 - most(first, upright)) / s,
                (last as f32 + most(last, upright)) / s,
            )
        };
        let ((left, right), (top, bottom)) = (span(true), span(false));
        [left, top, right, bottom]
    }

    #[test]
    fn every_mark_is_whole_and_inside_its_room_at_every_scale() {
        for mark in Icon::ALL {
            for s in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
                let [left, top, right, bottom] = reach(mark, s);
                assert!(left > 5.0 && top > 5.0, "{mark:?} at {s}: starts at {left}, {top}");
                assert!(right < ROOM - 5.0 && bottom < ROOM - 5.0, "{mark:?} at {s}: ends at {right}, {bottom}");
                let (wide, high) = (right - left, bottom - top);
                assert!(wide.max(high) > 7.5 && wide.min(high) > 5.0, "{mark:?} at {s}: {left} {top} {right} {bottom}");
            }
        }
    }

    #[test]
    fn the_marks_are_safaris_sizes() {
        // Where Safari's own start and end, from the corner of the button.
        for (mark, safari) in [
            (Icon::Sidebar, [10.0, 10.9, 29.3, 26.0]),
            (Icon::Chevron, [13.1, 15.8, 22.0, 21.1]),
            (Icon::Back, [13.8, 10.9, 22.1, 24.9]),
            (Icon::Forward, [14.0, 10.9, 22.3, 24.9]),
            (Icon::Share, [11.0, 8.5, 25.6, 27.0]),
            (Icon::NewTab, [11.2, 11.6, 24.4, 24.8]),
            (Icon::Overview, [9.0, 9.8, 26.5, 27.0]),
            (Icon::Downloads, [10.0, 10.3, 26.7, 27.0]),
            (Icon::Page, [10.0, 11.4, 21.5, 25.0]),
            (Icon::Sheet, [10.0, 11.4, 20.7, 25.0]),
            (Icon::Search, [9.0, 12.5, 21.3, 24.9]),
            (Icon::Lock, [14.0, 11.6, 22.0, 23.0]),
            (Icon::Laptop, [9.1, 11.7, 26.5, 22.0]),
            (Icon::Book, [9.0, 11.4, 26.3, 24.9]),
            (Icon::Glasses, [8.4, 13.5, 27.3, 21.0]),
            (Icon::Opened, [13.1, 15.9, 23.9, 22.0]),
        ] {
            for s in [1.0, 1.25, 1.5, 2.0] {
                let ours = reach(mark, s);
                for (ours, safari) in ours.iter().zip(safari) {
                    assert!((ours - safari).abs() <= 0.55, "{mark:?} at {s}: {ours} for {safari}");
                }
            }
        }
    }

    #[test]
    fn the_marks_sit_in_the_middle_of_their_buttons() {
        for mark in [Icon::Back, Icon::Forward, Icon::Home, Icon::Share, Icon::NewTab, Icon::Overview, Icon::Downloads, Icon::Extensions, Icon::Book, Icon::Glasses, Icon::Clock, Icon::Closed] {
            for s in [1.0, 1.5, 2.0] {
                let [left, top, right, bottom] = reach(mark, s);
                let (x, y) = ((left + right) * 0.5 - ROOM * 0.5, (top + bottom) * 0.5 - ROOM * 0.5);
                assert!(x.abs() < 0.8 && y.abs() < 0.9, "{mark:?} at {s}: {x}, {y} off");
            }
        }
    }

    #[test]
    fn upright_and_level_strokes_are_sharp_at_every_scale() {
        for mark in Icon::ALL {
            let Some((left, bottom)) = mark.edges() else { continue };
            for s in [1.0, 1.25, 1.5, 1.75, 2.0] {
                let (side, mask) = (room(s), mask(mark, s));
                let at = |x: usize, y: usize| mask[y * side + x];
                let (x, y) = ((left * s).round() as usize, (bottom * s).round() as usize);
                assert!((0..side).all(|n| at(x - 1, n) == 0 || matches!(mark, Icon::NewTab | Icon::Overview | Icon::Laptop | Icon::Home)), "{mark:?} at {s}: nothing before its left edge");
                assert!((0..side).any(|n| at(x, n) >= 250), "{mark:?} at {s}: its left edge is whole");
                assert!(mark == Icon::Book || (0..side).any(|n| at(n, y - 1) >= 250), "{mark:?} at {s}: its bottom edge is whole");
            }
        }
    }

    #[test]
    fn crossing_strokes_are_laid_once() {
        let side = 36usize;
        let mut px = vec![0u32; side * side];
        let mut marks = ToolbarMarks::default();
        marks.draw(&mut Canvas::new(&mut px, side, side), Icon::NewTab, 0.0, 0.0, 0x80_000000, 1.0);
        let most = px.iter().map(|p| p >> 24).max().unwrap_or(0);
        assert!((0x7E..=0x82).contains(&most), "where they cross is no darker than the rest: {most:#x}");
    }

    #[test]
    fn a_mark_is_drawn_again_for_another_scale_alone() {
        let mut px = vec![0u32; 80 * 80];
        let mut marks = ToolbarMarks::default();
        for (s, kept) in [(1.0, 1), (1.0, 1), (2.0, 1)] {
            marks.draw(&mut Canvas::new(&mut px, 80, 80), Icon::Share, 0.0, 0.0, 0xFF_000000, s);
            assert_eq!(marks.drawn.len(), kept);
            assert_eq!(marks.drawn[&Icon::Share].len(), room(s) * room(s));
        }
        marks.draw(&mut Canvas::new(&mut px, 80, 80), Icon::Back, 0.0, 0.0, 0xFF_000000, 2.0);
        assert_eq!(marks.drawn.len(), 2);
    }
}

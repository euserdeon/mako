//! The marks of the settings' tabs, drawn here with the strokes of the menus' ([`super::menu_marks`]):
//! outlines as light as those Safari has over its own tabs.
//!
//! Each is laid in a room of [`ROOM`] DIPs a side; its numbers are DIPs from the room's corner.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;

use super::menu_marks::{Drawing, Point, Shape};
use super::prefs::Pane;
use super::toolbar_marks::Frame;

/// The side of a mark's room.
const ROOM: f32 = 32.0;
/// Half the width of its strokes.
const HALF: f32 = 0.74;
const MIDDLE: Point = (16.0, 16.0);

fn puzzle(d: &mut Drawing) {
    // Open on its left side, where a round piece goes in, and out on its right one.
    let piece = Frame { x: 5.6, y: 7.2, w: 17.0, h: 17.6, r: 2.2 };
    let (y, neck, radius) = (16.0, 1.9, 2.9);
    let turn = f32::asin(neck / radius) / std::f32::consts::TAU;
    d.frame(piece, HALF);
    for edge in [piece.x, piece.x + piece.w] {
        d.clear(Shape::Full(Frame { x: edge - 1.4, y: y - neck, w: 2.8, h: neck * 2.0, r: 0.0 }), 0.0);
    }
    for edge in [piece.x, piece.x + piece.w] {
        let middle = (edge + 3.1, y);
        let start = middle.0 - radius * (turn * std::f32::consts::TAU).cos();
        d.lay(Shape::Arc(middle, radius, 0.75 + turn, 1.75 - turn), HALF);
        for y in [y - neck, y + neck] {
            d.path(&[(edge, y), (start, y)], HALF);
        }
    }
}

fn hand(d: &mut Drawing) {
    // Four fingers, a thumb and the palm, with one outline round them all.
    let fingers = [(10.6, 10.4), (13.7, 7.4), (16.9, 6.6), (20.0, 8.6)];
    let mut lines: Vec<(Point, Point, f32)> = fingers.iter().map(|&(x, top)| ((x, top), (x, 18.0), 1.6)).collect();
    lines.push(((15.3, 20.0), (15.3, 20.8), 6.2));
    lines.push(((18.6, 21.6), (24.4, 15.6), 1.55));
    d.lay(Shape::Round(lines), HALF);
    for (x, from) in [(12.15, 10.6), (15.3, 8.2), (18.45, 9.0)] {
        d.path(&[(x, from), (x, 15.6)], 0.62);
    }
}

/// Someone's head and shoulders.
fn person(d: &mut Drawing) {
    d.ring((16.0, 11.6), 4.2, HALF).lay(Shape::Arc((16.0, 25.4), 7.6, 0.75, 1.25), HALF);
    d.path(&[(8.4, 25.4), (23.6, 25.4)], HALF);
}

fn drawing(pane: Pane) -> Drawing {
    let mut d = Drawing::default();
    match pane {
        Pane::General => {
            d.lay(Shape::Cog(MIDDLE, 9.2, 1.15, 8.0), HALF).ring(MIDDLE, 3.4, HALF);
        }
        Pane::Appearance => {
            // Dark on one side.
            d.dot(MIDDLE, 6.4).clear(Shape::Beyond((16.0, 4.0), (16.0, 28.0)), 0.0).ring(MIDDLE, 9.4, HALF);
        }
        Pane::Tabs => {
            d.pair(Frame { x: 11.2, y: 11.2, w: 13.8, h: 13.8, r: 2.5 }, (-4.4, -4.4), 0.9, HALF);
        }
        Pane::AutoFill => {
            // A field with something in it, and the pencil that fills it in.
            d.frame(Frame { x: 4.4, y: 11.4, w: 21.0, h: 12.0, r: 2.6 }, HALF)
                .clear(Shape::Line((20.0, 17.2), (28.4, 7.4)), 2.5)
                .path(&[(20.6, 16.6), (26.6, 9.7)], 1.0)
                .path(&[(19.4, 18.0), (20.6, 16.6)], 0.55)
                .path(&[(28.0, 8.0), (28.5, 7.4)], 1.0);
            for x in [8.8, 12.2, 15.6] {
                d.dot((x, 17.6), 1.05);
            }
        }
        Pane::Passwords => {
            // A key with its teeth to the right.
            d.ring((16.0, 10.2), 5.0, HALF).dot((16.0, 8.4), 1.25);
            d.clear(Shape::Full(Frame { x: 14.1, y: 14.0, w: 3.8, h: 2.4, r: 0.0 }), 0.0);
            d.path(&[(14.0, 14.7), (14.0, 25.0), (16.0, 27.0), (18.6, 24.4), (17.0, 22.6), (18.6, 20.9), (17.0, 19.2), (18.0, 18.0), (18.0, 14.7)], HALF);
        }
        Pane::Search => {
            d.ring((14.6, 14.4), 7.4, HALF).path(&[(20.0, 19.9), (25.2, 25.2)], 1.05);
        }
        Pane::Security => {
            d.frame(Frame { x: 8.6, y: 14.6, w: 14.8, h: 10.8, r: 2.0 }, HALF)
                .lay(Shape::Arc((16.0, 11.0), 4.5, 0.75, 1.25), HALF)
                .path(&[(11.5, 11.0), (11.5, 14.6)], HALF)
                .path(&[(20.5, 11.0), (20.5, 14.6)], HALF);
        }
        Pane::Privacy => hand(&mut d),
        Pane::Websites => {
            d.ring(MIDDLE, 9.6, HALF).lay(Shape::Oval(MIDDLE, 4.4, 9.6), 0.62);
            d.path(&[(16.0, 6.4), (16.0, 25.6)], 0.62).path(&[(6.4, 16.0), (25.6, 16.0)], 0.62);
            for y in [11.3, 20.7] {
                d.path(&[(7.9, y), (24.1, y)], 0.62);
            }
        }
        Pane::Profiles => person(&mut d),
        Pane::Extensions => puzzle(&mut d),
        Pane::Apps => {
            // Four icons, one of them the last to come.
            for (x, y) in [(7.0, 7.0), (17.4, 7.0), (7.0, 17.4)] {
                d.frame(Frame { x, y, w: 7.6, h: 7.6, r: 2.2 }, HALF);
            }
            d.path(&[(21.2, 17.8), (21.2, 24.6)], HALF).path(&[(17.8, 21.2), (24.6, 21.2)], HALF);
        }
        Pane::Advanced => {
            for (middle, radius) in [((11.6, 12.6), 6.0), ((22.6, 20.4), 4.6)] {
                d.lay(Shape::Cog(middle, radius, radius * 0.135, 8.0), HALF).ring(middle, radius * 0.36, 0.66);
            }
        }
        Pane::About => {
            d.ring(MIDDLE, 9.6, HALF).dot((16.0, 11.4), 1.15).path(&[(14.4, 14.9), (16.2, 14.9), (16.2, 20.9)], HALF).path(&[(14.0, 20.9), (18.4, 20.9)], HALF);
        }
    }
    d
}

/// The most marks kept drawn: those of a window at a scale are far fewer.
const MOST_KEPT: usize = 160;

/// The marks drawn so far, each kept with the scale it was drawn at.
#[derive(Default)]
pub(super) struct PaneMarks {
    drawn: HashMap<(Pane, u32), Vec<u8>>,
}

impl PaneMarks {
    /// The mark of `pane` with the middle of its room at `(cx, cy)`.
    pub(super) fn draw(&mut self, canvas: &mut Canvas<'_>, pane: Pane, (cx, cy): Point, argb: u32, s: f32) {
        // The window went from a screen of one scale to another's a few times.
        if self.drawn.len() > MOST_KEPT {
            self.drawn.clear();
        }
        let side = (ROOM * s).ceil().max(1.0) as usize;
        let mask = self.drawn.entry((pane, s.to_bits())).or_insert_with(|| drawing(pane).cover(side, s, (0.0, 0.0), 0.0));
        let corner = |middle: f32| (middle - side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, side, side, corner(cx), corner(cy), argb);
    }
}

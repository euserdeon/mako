//! The Reader's sheet on its button and the check of a list, drawn here at the sizes Safari has them.
//! The menus' own symbols are in [`super::menu_marks`].

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;

use super::marks::stroke;

/// The lines of a sheet, from its top: how far down each is and how far across it goes.
const LINES: [(f32, f32); 3] = [(3.4, 5.4), (5.7, 5.4), (8.0, 2.7)];

fn lines(canvas: &mut Canvas<'_>, sheet: RectF, thick: f32, ink: u32, s: f32) {
    for (down, across) in LINES {
        let (x, y) = (sheet.x + 2.7 * s + thick * 0.5, sheet.y + down * s);
        stroke(canvas, (x, y), (x + across * s - thick, y), thick, ink);
    }
}

/// The sheet of a page being read: full, its lines in what is `under` it.
pub(super) fn sheet_full(canvas: &mut Canvas<'_>, cx: f32, cy: f32, ink: u32, under: u32, s: f32) {
    let rect = RectF::new(cx - 5.5 * s, cy - 7.0 * s, 11.0 * s, 14.0 * s);
    canvas.fill_rounded_rect(rect, 1.8 * s, ink);
    lines(canvas, rect, 1.0 * s, under, s);
}

/// A check `size` across.
pub(super) fn check(canvas: &mut Canvas<'_>, cx: f32, cy: f32, size: f32, thick: f32, ink: u32) {
    let at = |x: f32, y: f32| (cx + (x - 0.5) * size, cy + (y - 0.5) * size);
    stroke(canvas, at(0.03, 0.62), at(0.34, 0.97), thick, ink);
    stroke(canvas, at(0.34, 0.97), at(0.97, 0.03), thick, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much ink there is in each quarter of a mark: left and right, top and bottom.
    fn inked(draw: impl Fn(&mut Canvas<'_>)) -> [u32; 4] {
        let mut pixels = vec![0u32; 40 * 40];
        draw(&mut Canvas::new(&mut pixels, 40, 40));
        assert!((0..40).all(|n| pixels[n] == 0 && pixels[39 * 40 + n] == 0 && pixels[n * 40] == 0 && pixels[n * 40 + 39] == 0), "it stays in its room");
        let mut quarters = [0u32; 4];
        for (at, pixel) in pixels.iter().enumerate() {
            quarters[usize::from(at % 40 >= 20) + 2 * usize::from(at / 40 >= 20)] += pixel >> 24;
        }
        quarters
    }

    #[test]
    fn the_sheet_is_drawn_whole_at_twice_its_size() {
        let full = inked(|c| sheet_full(c, 20.0, 20.0, 0xFF_FFFFFF, 0xFF_000000, 2.0));
        assert!(full.iter().all(|&ink| ink > 0));
    }
}

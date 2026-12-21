//! The island's small pictures: strokes on a 24-unit square, drawn at any size.

use std::cell::RefCell;
use std::collections::HashMap;

use mako_ui::canvas::Canvas;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Glyph {
    Home,
    Note,
    Copy,
    Chip,
    Timer,
    Calendar,
    Sun,
    /// How loud, in waves: 0 (none) to 2, or muted.
    Speaker(u8),
    Muted,
    Previous,
    Play,
    Pause,
    Next,
    File,
    Bell,
    Headphones,
    Cross,
    /// What is said: the words of a song, or a text.
    Words,
    Link,
}

enum Part {
    Line([f32; 4]),
    Ring([f32; 3]),
    /// A ring's part, from one angle to another (radians, clockwise from the right).
    Arc([f32; 5]),
    Box([f32; 5]),
    Disc([f32; 3]),
    /// Filled, its corners clockwise.
    Solid(&'static [[f32; 2]]),
    SolidBox([f32; 5]),
}

const STROKE: f32 = 1.9;

fn parts(glyph: Glyph) -> Vec<Part> {
    use Part::{Arc, Box, Disc, Line, Ring, Solid, SolidBox};
    const CONE: &[[f32; 2]] = &[[7.2, 9.4], [12.4, 5.0], [12.4, 19.0], [7.2, 14.6]];
    const MAGNET: [f32; 5] = [3.4, 9.0, 6.0, 6.0, 1.4];
    let wave = |radius: f32| Arc([12.6, 12.0, radius, -0.72, 0.72]);
    match glyph {
        Glyph::Home => vec![
            Line([4.0, 11.2, 12.0, 4.4]),
            Line([12.0, 4.4, 20.0, 11.2]),
            Line([6.0, 10.0, 6.0, 19.4]),
            Line([18.0, 10.0, 18.0, 19.4]),
            Line([6.0, 19.4, 18.0, 19.4]),
        ],
        Glyph::Note => vec![
            Line([9.4, 17.4, 9.4, 6.2]),
            Line([9.4, 6.2, 19.0, 4.2]),
            Line([19.0, 4.2, 19.0, 15.4]),
            Ring([6.8, 17.6, 2.6]),
            Ring([16.4, 15.6, 2.6]),
        ],
        Glyph::Copy => vec![
            Box([8.4, 8.4, 11.6, 11.6, 3.0]),
            Line([4.6, 14.6, 4.6, 6.6]),
            Arc([6.6, 6.6, 2.0, std::f32::consts::PI, 1.5 * std::f32::consts::PI]),
            Line([6.6, 4.6, 14.6, 4.6]),
        ],
        Glyph::Chip => {
            let mut parts = vec![Box([6.4, 6.4, 11.2, 11.2, 2.6])];
            for at in [10.0, 14.0] {
                parts.extend([
                    Line([at, 3.0, at, 6.0]),
                    Line([at, 18.0, at, 21.0]),
                    Line([3.0, at, 6.0, at]),
                    Line([18.0, at, 21.0, at]),
                ]);
            }
            parts
        }
        Glyph::Words => vec![
            Box([3.4, 4.4, 17.2, 12.4, 3.8]),
            Line([8.0, 17.0, 8.0, 20.6]),
            Line([8.0, 20.6, 12.2, 17.0]),
            Line([10.0, 8.8, 9.0, 12.2]),
            Line([15.0, 8.8, 14.0, 12.2]),
        ],
        // Two rings of a chain, lying towards the upper right.
        Glyph::Link => vec![
            Line([10.2, 13.8, 13.8, 10.2]),
            Line([11.4, 7.6, 13.4, 5.6]),
            Arc([15.9, 8.1, 3.5, -2.36, 0.79]),
            Line([18.4, 10.6, 16.4, 12.6]),
            Line([12.6, 16.4, 10.6, 18.4]),
            Arc([8.1, 15.9, 3.5, 0.79, 3.93]),
            Line([5.6, 13.4, 7.6, 11.4]),
        ],
        Glyph::Timer => vec![
            Ring([12.0, 13.4, 7.4]),
            Line([12.0, 9.6, 12.0, 13.6]),
            Line([12.0, 13.6, 14.6, 15.2]),
            Line([9.6, 3.0, 14.4, 3.0]),
        ],
        Glyph::Calendar => vec![
            Box([4.2, 5.4, 15.6, 14.6, 3.0]),
            Line([4.6, 10.2, 19.4, 10.2]),
            Line([8.4, 3.4, 8.4, 6.6]),
            Line([15.6, 3.4, 15.6, 6.6]),
        ],
        Glyph::Sun => {
            let mut parts = vec![Disc([12.0, 12.0, 4.0])];
            parts.extend((0..8).map(|ray| {
                let (sin, cos) = (ray as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                Line([12.0 + cos * 7.0, 12.0 + sin * 7.0, 12.0 + cos * 9.0, 12.0 + sin * 9.0])
            }));
            parts
        }
        Glyph::Speaker(waves) => {
            let mut parts = vec![Solid(CONE), SolidBox(MAGNET)];
            parts.extend([4.2, 7.8].into_iter().take(usize::from(waves)).map(wave));
            parts
        }
        Glyph::Muted => vec![
            Solid(CONE),
            SolidBox(MAGNET),
            Line([15.6, 9.4, 20.4, 14.6]),
            Line([20.4, 9.4, 15.6, 14.6]),
        ],
        Glyph::File => vec![
            Line([6.0, 3.6, 13.4, 3.6]),
            Line([13.4, 3.6, 18.4, 8.6]),
            Line([18.4, 8.6, 18.4, 20.4]),
            Line([18.4, 20.4, 6.0, 20.4]),
            Line([6.0, 20.4, 6.0, 3.6]),
            Line([13.2, 4.0, 13.2, 8.8]),
            Line([13.2, 8.8, 18.0, 8.8]),
        ],
        Glyph::Bell => vec![
            Arc([12.0, 10.0, 6.0, std::f32::consts::PI, std::f32::consts::TAU]),
            Line([6.0, 10.0, 6.0, 14.0]),
            Line([18.0, 10.0, 18.0, 14.0]),
            Line([6.0, 14.0, 4.4, 17.2]),
            Line([18.0, 14.0, 19.6, 17.2]),
            Line([4.4, 17.2, 19.6, 17.2]),
            Line([10.6, 20.2, 13.4, 20.2]),
        ],
        Glyph::Headphones => vec![
            Arc([12.0, 12.6, 8.0, std::f32::consts::PI, std::f32::consts::TAU]),
            Line([4.0, 12.6, 4.0, 16.0]),
            Line([20.0, 12.6, 20.0, 16.0]),
            SolidBox([3.2, 13.4, 4.8, 7.0, 1.8]),
            SolidBox([16.0, 13.4, 4.8, 7.0, 1.8]),
        ],
        Glyph::Cross => vec![Line([6.0, 6.0, 18.0, 18.0]), Line([18.0, 6.0, 6.0, 18.0])],
        Glyph::Play => vec![Solid(&[[8.0, 5.0], [19.4, 12.0], [8.0, 19.0]])],
        Glyph::Pause => vec![SolidBox([6.4, 5.0, 4.0, 14.0, 1.4]), SolidBox([13.6, 5.0, 4.0, 14.0, 1.4])],
        Glyph::Next => vec![
            Solid(&[[4.0, 6.0], [12.0, 12.0], [4.0, 18.0]]),
            Solid(&[[12.0, 6.0], [20.0, 12.0], [12.0, 18.0]]),
        ],
        Glyph::Previous => vec![
            Solid(&[[12.0, 6.0], [12.0, 18.0], [4.0, 12.0]]),
            Solid(&[[20.0, 6.0], [20.0, 18.0], [12.0, 12.0]]),
        ],
    }
}

impl Part {
    /// How far `(x, y)` is from what is inked.
    fn distance(&self, x: f32, y: f32) -> f32 {
        let rounded = |[left, top, w, h, r]: [f32; 5]| {
            let qx = (x - left - w * 0.5).abs() - w * 0.5 + r;
            let qy = (y - top - h * 0.5).abs() - h * 0.5 + r;
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
        };
        match *self {
            Self::Line([x0, y0, x1, y1]) => {
                let (dx, dy) = (x1 - x0, y1 - y0);
                let along = ((x - x0) * dx + (y - y0) * dy) / (dx * dx + dy * dy);
                let t = along.clamp(0.0, 1.0);
                (x - x0 - dx * t).hypot(y - y0 - dy * t) - STROKE * 0.5
            }
            Self::Ring([cx, cy, r]) => ((x - cx).hypot(y - cy) - r).abs() - STROKE * 0.5,
            Self::Arc([cx, cy, r, from, to]) => {
                let middle = (from + to) * 0.5;
                let turn = (y - cy).atan2(x - cx) - middle;
                let turn = turn.sin().atan2(turn.cos());
                let half = (to - from) * 0.5;
                let at = middle + turn.clamp(-half, half);
                (x - cx - r * at.cos()).hypot(y - cy - r * at.sin()) - STROKE * 0.5
            }
            Self::Box(shape) => rounded(shape).abs() - STROKE * 0.5,
            Self::SolidBox(shape) => rounded(shape),
            Self::Disc([cx, cy, r]) => (x - cx).hypot(y - cy) - r,
            Self::Solid(corners) => {
                let mut inside = f32::MIN;
                for (i, &[x0, y0]) in corners.iter().enumerate() {
                    let [x1, y1] = corners[(i + 1) % corners.len()];
                    let (dx, dy) = (x1 - x0, y1 - y0);
                    inside = inside.max(((x - x0) * dy - (y - y0) * dx) / dx.hypot(dy));
                }
                inside
            }
        }
    }
}

const GLYPH_CACHE_CAP: usize = 128;

type GlyphMaskCache = HashMap<(Glyph, u16), (usize, Vec<u8>)>;

thread_local! {
    static GLYPH_MASK_CACHE: RefCell<GlyphMaskCache> = RefCell::new(HashMap::new());
}

fn rasterize_mask(glyph: Glyph, size: f32) -> (usize, Vec<u8>) {
    let side = size.ceil().max(1.0) as usize;
    let unit = size / 24.0;
    let offset = (side as f32 - size) * 0.5;
    let parts = parts(glyph);
    let mut mask = vec![0u8; side * side];
    for py in 0..side {
        let y = (py as f32 + 0.5 - offset) / unit;
        for px in 0..side {
            let x = (px as f32 + 0.5 - offset) / unit;
            let d = parts
                .iter()
                .map(|part| part.distance(x, y))
                .fold(f32::MAX, f32::min)
                * unit;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                mask[py * side + px] = (cov * 255.0).round() as u8;
            }
        }
    }
    (side, mask)
}

/// Draws `glyph` in the middle of `(cx, cy)`, `size` pixels large, backed by a bounded alpha cache.
pub(super) fn draw(canvas: &mut Canvas<'_>, glyph: Glyph, cx: f32, cy: f32, size: f32, argb: u32) {
    if size <= 0.5 {
        return;
    }
    let size_q = (size * 4.0).round().clamp(4.0, 2048.0) as u16;
    let key = (glyph, size_q);
    GLYPH_MASK_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if !map.contains_key(&key) {
            if map.len() >= GLYPH_CACHE_CAP {
                map.clear();
            }
            map.insert(key, rasterize_mask(glyph, size_q as f32 * 0.25));
        }
        let (side, mask) = &map[&key];
        let ox = (cx - *side as f32 * 0.5).round() as i32;
        let oy = (cy - *side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, *side, *side, ox, oy, argb);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_is_drawn_within_its_square_and_not_empty() {
        for glyph in [
            Glyph::Home, Glyph::Note, Glyph::Copy, Glyph::Chip, Glyph::Timer, Glyph::Calendar,
            Glyph::Sun, Glyph::Speaker(0), Glyph::Speaker(2), Glyph::Muted, Glyph::Previous,
            Glyph::Play, Glyph::Pause, Glyph::Next, Glyph::File, Glyph::Bell, Glyph::Headphones,
            Glyph::Cross,
        ] {
            let mut pixels = vec![0u32; 40 * 40];
            draw(&mut Canvas::new(&mut pixels, 40, 40), glyph, 20.0, 20.0, 24.0, u32::MAX);
            let inked = pixels.iter().filter(|px| **px >> 24 > 127).count();
            // The most any has is a solid shape's share of the square.
            assert!((30..340).contains(&inked), "{glyph:?}: {inked}");
            let out = |i: usize| !(8..32).contains(&(i % 40)) || !(8..32).contains(&(i / 40));
            assert!(!pixels.iter().enumerate().any(|(i, px)| *px != 0 && out(i)), "{glyph:?}");
        }
    }
}

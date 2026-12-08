//! Procedural monochrome glyphs for the Calendar app: its sidebar tiles and the tick of a
//! calendar's checkbox.

use crate::app_kit::sdf::{circle, glyph_mask, ring, rounded_box_outline, segment};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Glyph {
    Calendar,
    Alarm,
    Timer,
    Stopwatch,
    Globe,
    Check,
    /// The "x" that takes something away.
    Cross,
}

/// Rasterizes a white alpha mask for a glyph at the requested physical size.
pub(crate) fn mask(kind: Glyph, size: u32) -> Vec<u8> {
    glyph_mask(size, |x, y, stroke| distance(kind, x, y, stroke))
}

fn distance(kind: Glyph, x: f32, y: f32, stroke: f32) -> f32 {
    match kind {
        Glyph::Calendar => {
            // A page with its binding rings, a header rule and two rows of days.
            let page = rounded_box_outline(x, y - 0.08, 0.62, 0.54, 0.18, stroke * 0.8);
            let rule = segment(x, y, -0.58, -0.20, 0.58, -0.20) - stroke * 0.7;
            let rings = segment(x.abs(), y, 0.28, -0.62, 0.28, -0.46) - stroke * 0.9;
            let days = circle(x.abs() - 0.30, y - 0.04, 0.075)
                .min(circle(x, y - 0.04, 0.075))
                .min(circle(x.abs() - 0.30, y - 0.30, 0.075))
                .min(circle(x, y - 0.30, 0.075));
            page.min(rule).min(rings).min(days)
        }
        Glyph::Alarm => {
            // An alarm clock: face, hands, two bells and two feet.
            let face = ring(x, y - 0.06, 0.48, stroke * 0.8);
            let hands = segment(x, y, 0.0, 0.06, 0.0, -0.20)
                .min(segment(x, y, 0.0, 0.06, 0.20, 0.16))
                - stroke * 0.8;
            let bells = segment(x.abs(), y, 0.32, -0.68, 0.58, -0.44) - stroke * 1.05;
            let feet = segment(x.abs(), y, 0.32, 0.44, 0.44, 0.62) - stroke * 0.85;
            face.min(hands).min(bells).min(feet)
        }
        Glyph::Timer => {
            // An hourglass.
            let caps = segment(x, y.abs(), -0.44, 0.62, 0.44, 0.62) - stroke;
            let glass = segment(x.abs(), y, 0.40, -0.60, 0.06, -0.04)
                .min(segment(x.abs(), y, 0.06, -0.04, 0.06, 0.04))
                .min(segment(x.abs(), y, 0.06, 0.04, 0.40, 0.60))
                - stroke * 0.8;
            let sand = circle(x, y - 0.36, 0.11);
            caps.min(glass).min(sand)
        }
        Glyph::Stopwatch => {
            let face = ring(x, y - 0.12, 0.50, stroke * 0.8);
            let stem = segment(x, y, 0.0, -0.40, 0.0, -0.58) - stroke * 0.9;
            let crown = segment(x, y, -0.17, -0.70, 0.17, -0.70) - stroke;
            let button = segment(x, y, 0.42, -0.36, 0.54, -0.48) - stroke * 0.9;
            let hand = segment(x, y, 0.0, 0.12, 0.20, -0.14) - stroke * 0.8;
            face.min(stem)
                .min(crown)
                .min(button)
                .min(hand)
                .min(circle(x, y - 0.12, 0.07))
        }
        Glyph::Globe => {
            let line = stroke * 0.6;
            let globe = ring(x, y, 0.64, stroke * 0.8);
            let meridian =
                (((x / 0.28).powi(2) + (y / 0.61).powi(2)).sqrt() - 1.0).abs() * 0.28 - line;
            let equator = segment(x, y, -0.60, 0.0, 0.60, 0.0) - line;
            let tropics = segment(x, y.abs(), -0.52, 0.34, 0.52, 0.34) - line;
            globe.min(meridian).min(equator).min(tropics)
        }
        Glyph::Check => {
            segment(x, y, -0.46, 0.04, -0.12, 0.38).min(segment(x, y, -0.12, 0.38, 0.50, -0.36))
                - stroke * 1.5
        }
        Glyph::Cross => {
            segment(x.abs(), y, 0.36, -0.36, 0.0, 0.0).min(segment(
                x.abs(),
                y,
                0.0,
                0.0,
                0.36,
                0.36,
            )) - stroke * 1.3
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_calendar_glyph_rasterizes_a_visible_mark_inside_its_square() {
        for glyph in [
            Glyph::Calendar,
            Glyph::Alarm,
            Glyph::Timer,
            Glyph::Stopwatch,
            Glyph::Globe,
            Glyph::Check,
            Glyph::Cross,
        ] {
            for size in [12, 15, 23, 30] {
                let mask = mask(glyph, size);
                assert_eq!(mask.len(), (size * size) as usize);
                assert!(
                    mask.iter().filter(|coverage| **coverage > 160).count() >= 6,
                    "{glyph:?} is visually empty at {size}px"
                );
                // Nothing is cut off: the outermost ring of pixels stays clear.
                let side = size as usize;
                let edge = (0..side)
                    .flat_map(|i| [i, (side - 1) * side + i, i * side, i * side + side - 1]);
                assert!(
                    edge.into_iter().all(|at| mask[at] < 128),
                    "{glyph:?} touches the edge at {size}px"
                );
            }
        }
    }
}

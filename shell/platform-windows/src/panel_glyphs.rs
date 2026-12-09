//! Procedural monochrome glyphs for the top bar's panels (Control Center and friends).
//!
//! Drawn from signed distances like the Settings sidebar glyphs, so they stay sharp at any
//! scale and need no symbol font (Segoe UI has none of these, and they came out as boxes).

use std::cell::RefCell;

use mako_ui::sdf::{GlyphCache, circle, polygon, ring, rounded_box, segment};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PanelGlyph {
    Wifi,
    Bluetooth,
    Moon,
    Sun,
    Speaker,
    SpeakerMuted,
    Play,
    Pause,
    Forward,
    Backward,
    Note,
    /// The audio output picker: rings over a triangle, as AirPlay draws it.
    Output,
    /// A wired network: one box linked to two below it.
    Ethernet,
}

thread_local! {
    static PANEL_GLYPH_CACHE: RefCell<GlyphCache<PanelGlyph>> =
        RefCell::new(GlyphCache::new(128));
}

/// A white alpha mask (`side * side`, `0..=255`) of `kind`, `side` physical pixels square.
///
/// Static glyph masks are cached per thread via `mako_ui::sdf::GlyphCache` so 120 Hz panel
/// redraws avoid re-rasterizing SDF loops every frame.
pub(crate) fn mask(kind: PanelGlyph, side: u32) -> Vec<u8> {
    let side = side.clamp(6, 128);
    PANEL_GLYPH_CACHE.with(|cache| {
        cache
            .borrow_mut()
            .get_or_insert_with(kind, side, |g, sz| {
                rasterize(sz, |x, y, stroke| distance(g, x, y, stroke))
            })
            .to_vec()
    })
}

/// Control Center's Appearance glyph as `mask` draws it, between its looks: `night` 0 is the
/// sun (light) and 1 the crescent moon (dark). It is a spring in motion, so it may overshoot a
/// little.
pub(crate) fn appearance_mask(side: u32, night: f32) -> Vec<u8> {
    rasterize(side, |x, y, stroke| appearance(x, y, stroke, night))
}

/// A mask `side` pixels square of the shape `distance` (signed, from `x`, `y` in `-1..1` and
/// the stroke width) gives.
fn rasterize(side: u32, distance: impl Fn(f32, f32, f32) -> f32) -> Vec<u8> {
    let side = side.clamp(6, 128);
    let half = side as f32 * 0.5;
    // About 1.4 px of stroke at 16 px, in the glyph's -1..1 units.
    let stroke = (side as f32 * 0.085).clamp(1.0, 2.6) / half;
    let mut out = vec![0u8; (side * side) as usize];
    for y in 0..side as usize {
        let ny = (y as f32 + 0.5) / half - 1.0;
        for x in 0..side as usize {
            let nx = (x as f32 + 0.5) / half - 1.0;
            let coverage = (0.5 - distance(nx, ny, stroke) * half).clamp(0.0, 1.0);
            out[y * side as usize + x] = (coverage * 255.0 + 0.5) as u8;
        }
    }
    out
}

/// Signed distance to `kind` at `(x, y)`, both in `-1..1` with `y` pointing down.
fn distance(kind: PanelGlyph, x: f32, y: f32, stroke: f32) -> f32 {
    match kind {
        PanelGlyph::Wifi => {
            let dy = y - 0.53;
            let arc =
                |radius: f32| ring(x, dy, radius, stroke * 0.62).max((dy + x.abs() * 0.95) * 0.7);
            arc(0.36)
                .min(arc(0.64))
                .min(arc(0.92))
                .min(circle(x, y - 0.46, 0.11))
        }
        PanelGlyph::Bluetooth => {
            segment(x, y, 0.0, -0.66, 0.0, 0.66)
                .min(segment(x, y, 0.0, -0.66, 0.40, -0.32))
                .min(segment(x, y, 0.40, -0.32, -0.38, 0.28))
                .min(segment(x, y, 0.0, 0.66, 0.40, 0.32))
                .min(segment(x, y, 0.40, 0.32, -0.38, -0.28))
                - stroke * 0.62
        }
        PanelGlyph::Moon => circle(x + 0.04, y, 0.66).max(-circle(x - 0.36, y + 0.32, 0.56)),
        PanelGlyph::Sun => {
            // A solid body with short rays clear of it, so it reads as a sun even at 15 px.
            let mut sun = circle(x, y, 0.36);
            for ray in 0..8 {
                let angle = ray as f32 * std::f32::consts::FRAC_PI_4;
                let (s, c) = angle.sin_cos();
                sun =
                    sun.min(segment(x, y, c * 0.60, s * 0.60, c * 0.82, s * 0.82) - stroke * 0.62);
            }
            sun
        }
        PanelGlyph::Speaker => speaker(x, y).min(waves(x, y, stroke)),
        PanelGlyph::SpeakerMuted => {
            let cross = segment(x, y, 0.22, -0.26, 0.66, 0.26)
                .min(segment(x, y, 0.22, 0.26, 0.66, -0.26))
                - stroke * 0.6;
            speaker(x, y).min(cross)
        }
        PanelGlyph::Play => polygon(x, y, &[(-0.42, -0.66), (0.66, 0.0), (-0.42, 0.66)]) - 0.06,
        PanelGlyph::Pause => rounded_box(x + 0.32, y, 0.17, 0.62, 0.06).min(rounded_box(
            x - 0.32,
            y,
            0.17,
            0.62,
            0.06,
        )),
        PanelGlyph::Forward => {
            let a = polygon(x, y, &[(-0.84, -0.52), (-0.02, 0.0), (-0.84, 0.52)]);
            let b = polygon(x, y, &[(0.0, -0.52), (0.82, 0.0), (0.0, 0.52)]);
            a.min(b) - 0.04
        }
        PanelGlyph::Backward => distance(PanelGlyph::Forward, -x, y, stroke),
        PanelGlyph::Note => {
            let head = (((x + 0.30) / 0.30).powi(2) + ((y - 0.46) / 0.22).powi(2)).sqrt() - 1.0;
            let head = head * 0.22;
            let stem = segment(x, y, -0.03, 0.44, -0.03, -0.66) - stroke * 0.62;
            let flag = segment(x, y, -0.03, -0.66, 0.48, -0.40) - stroke * 0.72;
            head.min(stem).min(flag)
        }
        PanelGlyph::Ethernet => {
            let lines = segment(x, y, 0.0, -0.30, 0.0, 0.02)
                .min(segment(x, y, -0.56, 0.02, 0.56, 0.02))
                .min(segment(x, y, -0.56, 0.02, -0.56, 0.32))
                .min(segment(x, y, 0.56, 0.02, 0.56, 0.32))
                - stroke * 0.62;
            let boxes = rounded_box(x, y + 0.52, 0.28, 0.22, 0.07)
                .min(rounded_box(x + 0.56, y - 0.54, 0.26, 0.22, 0.07))
                .min(rounded_box(x - 0.56, y - 0.54, 0.26, 0.22, 0.07));
            lines.min(boxes)
        }
        PanelGlyph::Output => {
            // Two rings open at the bottom, a dot at their center, and a triangle under them.
            let cy = -0.10;
            let open = |radius: f32| ring(x, y - cy, radius, stroke * 0.62).max(y - cy - 0.22);
            let triangle = polygon(x, y, &[(-0.44, 0.82), (0.44, 0.82), (0.0, 0.24)]) - 0.02;
            open(0.34)
                .min(open(0.66))
                .min(circle(x, y - cy, 0.11))
                .min(triangle)
        }
    }
}

/// The Appearance glyph between its looks (see `appearance_mask`). Turning to night, the sun's
/// rays draw in and turn as its body swells, and a shadow slides over it from the upper right,
/// leaving the crescent moon.
fn appearance(x: f32, y: f32, stroke: f32, night: f32) -> f32 {
    let n = night.clamp(-0.15, 1.15);
    // The body: the sun's disc swelling into the moon's, eclipsed from the upper right.
    let away = 1.0 - n;
    let body = circle(x + 0.04 * n, y, (0.36 + 0.30 * n).max(0.2));
    // It starts just clear of the sun, so it bites as soon as the rays draw in.
    let shadow = circle(x - (0.36 + 0.55 * away), y + 0.32 + 0.50 * away, 0.56);
    let mut d = body.max(-shadow);
    // The rays, drawn in (shorter and thinner) over most of the turn, and turning an eighth;
    // only the last of them is cut away.
    let t = (n / 0.7).clamp(0.0, 1.0);
    let gone = t * t * (3.0 - 2.0 * t);
    if gone < 1.0 {
        let inner = 0.36 + 0.30 * n + 0.24;
        let outer = inner + 0.22 * (1.0 - gone);
        let width = stroke * 0.62 * (1.0 - gone) - 0.2 * gone.powi(6);
        for ray in 0..8 {
            let angle = (ray as f32 + n) * std::f32::consts::FRAC_PI_4;
            let (s, c) = angle.sin_cos();
            d = d.min(segment(x, y, c * inner, s * inner, c * outer, s * outer) - width);
        }
    }
    d
}

/// The speaker's box and cone, on the left half.
fn speaker(x: f32, y: f32) -> f32 {
    polygon(
        x,
        y,
        &[
            (-0.80, -0.22),
            (-0.46, -0.22),
            (-0.08, -0.60),
            (-0.08, 0.60),
            (-0.46, 0.22),
            (-0.80, 0.22),
        ],
    ) - 0.04
}

/// Two sound waves to the right of the speaker.
fn waves(x: f32, y: f32, stroke: f32) -> f32 {
    let arc = |radius: f32| {
        ring(x + 0.10, y, radius, stroke * 0.6).max((y.abs() * 0.9 - (x + 0.10)) * 0.7)
    };
    arc(0.36).min(arc(0.66))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [PanelGlyph; 13] = [
        PanelGlyph::Wifi,
        PanelGlyph::Bluetooth,
        PanelGlyph::Moon,
        PanelGlyph::Sun,
        PanelGlyph::Speaker,
        PanelGlyph::SpeakerMuted,
        PanelGlyph::Play,
        PanelGlyph::Pause,
        PanelGlyph::Forward,
        PanelGlyph::Backward,
        PanelGlyph::Note,
        PanelGlyph::Output,
        PanelGlyph::Ethernet,
    ];

    #[test]
    fn every_glyph_draws_a_visible_mark_inside_its_box() {
        for glyph in ALL {
            let m = mask(glyph, 24);
            let inked = m.iter().filter(|&&a| a > 128).count();
            assert!(inked > 12, "{glyph:?} is visually empty ({inked} px)");
            assert!(inked < 24 * 24 * 3 / 4, "{glyph:?} fills its whole box");
            // Nothing bleeds onto the outermost ring of pixels.
            for i in 0..24 {
                for (x, y) in [(i, 0), (i, 23), (0, i), (23, i)] {
                    assert!(m[y * 24 + x] < 200, "{glyph:?} touches its edge at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn the_appearance_glyph_lands_on_the_sun_and_the_moon() {
        for side in [16, 24, 48] {
            for (night, glyph) in [(0.0, PanelGlyph::Sun), (1.0, PanelGlyph::Moon)] {
                let morph = appearance_mask(side, night);
                let fixed = mask(glyph, side);
                let worst = morph
                    .iter()
                    .zip(&fixed)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(worst <= 2, "{glyph:?} at {side} px differs by {worst}");
            }
        }
    }

    #[test]
    fn the_appearance_glyph_turns_into_another_mark_inside_its_box() {
        // Every frame of the turn, overshoot included, stays a mark clear of the box's edge.
        for step in -3..=23 {
            let night = step as f32 / 20.0;
            let m = appearance_mask(24, night);
            let inked = m.iter().filter(|&&a| a > 128).count();
            assert!(inked > 12, "{night} is visually empty ({inked} px)");
            for i in 0..24 {
                for (x, y) in [(i, 0), (i, 23), (0, i), (23, i)] {
                    assert!(m[y * 24 + x] < 200, "{night} touches its edge at {x},{y}");
                }
            }
        }
        let (sun, moon) = (appearance_mask(24, 0.0), appearance_mask(24, 1.0));
        let differ = sun
            .iter()
            .zip(&moon)
            .filter(|(p, q)| p.abs_diff(**q) > 128)
            .count();
        assert!(differ > 20, "the sun and the moon look alike ({differ} px)");
    }

    #[test]
    fn the_appearance_glyph_morphs_without_a_jump() {
        // Halfway frames stay a mark, and a small step of the spring moves few pixels.
        for (from, to) in [(0.0f32, 1.0f32), (1.0, 0.0)] {
            let mut last = appearance_mask(32, from);
            for step in 1..=40 {
                let t = step as f32 / 40.0;
                let now = appearance_mask(32, from + (to - from) * t);
                assert!(
                    now.iter().filter(|&&a| a > 128).count() > 20,
                    "empty at {t}"
                );
                let moved = now
                    .iter()
                    .zip(&last)
                    .filter(|(p, q)| p.abs_diff(**q) > 128)
                    .count();
                assert!(moved < 60, "{from:?} to {to:?} jumps {moved} px at {t}");
                last = now;
            }
        }
    }

    #[test]
    fn a_polygon_is_negative_inside_and_positive_outside() {
        let square = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)];
        assert!(polygon(0.0, 0.0, &square) < 0.0);
        assert!((polygon(1.0, 0.0, &square) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn backward_mirrors_forward() {
        let f = mask(PanelGlyph::Forward, 20);
        let b = mask(PanelGlyph::Backward, 20);
        for y in 0..20 {
            for x in 0..20 {
                assert_eq!(f[y * 20 + x], b[y * 20 + (19 - x)]);
            }
        }
    }
}

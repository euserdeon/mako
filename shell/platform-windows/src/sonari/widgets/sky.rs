//! The sky of the weather widget, drawn: the sun, the moon, a cloud and what falls from it.

use std::f32::consts::TAU;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use shell_core::sonari::start::weather::Sky;

const SUN: u32 = 0xFF_FFC52E;
const RAIN: u32 = 0xFF_4AA8FF;
const SNOW: u32 = 0xFF_9FD4FF;

/// A line of round ends: from, to, half its width.
type Stroke = ((f32, f32), (f32, f32), f32);

fn off_stroke((x, y): (f32, f32), ((ax, ay), (bx, by), half): Stroke) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    (x - ax - dx * t).hypot(y - ay - dy * t) - half
}

fn off_circle((x, y): (f32, f32), (cx, cy): (f32, f32), radius: f32) -> f32 {
    (x - cx).hypot(y - cy) - radius
}

fn off_cloud(at: (f32, f32)) -> f32 {
    let foot = off_stroke(at, ((-0.25, 0.10), (0.20, 0.10), 0.14));
    foot.min(off_circle(at, (-0.05, -0.04), 0.21)).min(off_circle(at, (0.20, 0.07), 0.17))
}

fn off_sun(at: (f32, f32)) -> f32 {
    (0..8).map(|n| n as f32 / 8.0 * TAU).fold(off_circle(at, (0.0, 0.0), 0.20), |off, turn| {
        let (dx, dy) = (turn.sin(), turn.cos());
        off.min(off_stroke(at, ((dx * 0.30, dy * 0.30), (dx * 0.38, dy * 0.38), 0.032)))
    })
}

fn off_moon(at: (f32, f32)) -> f32 {
    off_circle(at, (0.0, 0.0), 0.29).max(-off_circle(at, (0.14, -0.11), 0.24))
}

/// `sky` as large as `size` pixels, round `(cx, cy)`, over something `dark` or not.
pub(super) fn sky(canvas: &mut Canvas<'_>, sky: Sky, (cx, cy): (f32, f32), size: f32, dark: bool) {
    let bounds = RectF::new(cx - size * 0.6, cy - size * 0.6, size * 1.2, size * 1.2);
    // One of the shapes above, so much as large, its middle a part of the whole away.
    let mut put = |argb: u32, large: f32, (dx, dy): (f32, f32), off: &dyn Fn((f32, f32)) -> f32| {
        let k = size * large;
        let (ox, oy) = (cx + dx * size, cy + dy * size);
        canvas.fill_sdf(bounds, argb, |x, y| off(((x - ox) / k, (y - oy) / k)) * k);
    };
    let (cloud, moon) = if dark { (0xFF_F3F6FA, 0xFF_E9ECF8) } else { (0xFF_8595AA, 0xFF_6A78A4) };
    let falling = |argb: u32, strokes: &'static [Stroke]| (argb, strokes);
    let below: Option<(u32, &'static [Stroke])> = match sky {
        Sky::Clear => {
            put(SUN, 1.2, (0.0, 0.0), &off_sun);
            return;
        }
        Sky::ClearNight => {
            put(moon, 1.2, (0.0, 0.0), &off_moon);
            return;
        }
        Sky::Partly => {
            put(SUN, 0.85, (0.16, -0.14), &off_sun);
            put(cloud, 0.92, (-0.06, 0.12), &off_cloud);
            return;
        }
        Sky::PartlyNight => {
            put(moon, 0.80, (0.20, -0.16), &off_moon);
            put(cloud, 0.92, (-0.06, 0.12), &off_cloud);
            return;
        }
        Sky::Cloudy => {
            put(cloud, 1.15, (0.0, -0.02), &off_cloud);
            return;
        }
        Sky::Fog => Some(falling(cloud, &[((-0.26, 0.24), (0.26, 0.24), 0.025), ((-0.18, 0.35), (0.18, 0.35), 0.025)])),
        Sky::Drizzle => Some(falling(RAIN, &[((-0.17, 0.24), (-0.20, 0.30), 0.026), ((0.02, 0.27), (-0.01, 0.33), 0.026), ((0.21, 0.24), (0.18, 0.30), 0.026)])),
        Sky::Rain => Some(falling(RAIN, &[((-0.15, 0.22), (-0.22, 0.38), 0.028), ((0.03, 0.22), (-0.04, 0.38), 0.028), ((0.21, 0.22), (0.14, 0.38), 0.028)])),
        Sky::Snow => Some(falling(SNOW, &[((-0.18, 0.25), (-0.18, 0.25), 0.045), ((0.01, 0.33), (0.01, 0.33), 0.045), ((0.20, 0.25), (0.20, 0.25), 0.045)])),
        Sky::Storm => Some(falling(SUN, &[((0.06, 0.12), (-0.07, 0.29), 0.034), ((-0.07, 0.29), (0.05, 0.29), 0.034), ((0.05, 0.29), (-0.05, 0.45), 0.034)])),
    };
    put(cloud, 1.05, (0.0, -0.10), &off_cloud);
    if let Some((argb, strokes)) = below {
        put(argb, 1.0, (0.0, 0.0), &|at| strokes.iter().fold(f32::MAX, |off, &stroke| off.min(off_stroke(at, stroke))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sky_is_seen_and_stays_in_its_place() {
        const SIDE: usize = 60;
        let mut seen: Vec<Vec<u32>> = Vec::new();
        for of in Sky::ALL {
            let mut pixels = vec![0u32; SIDE * SIDE];
            sky(&mut Canvas::new(&mut pixels, SIDE, SIDE), of, (30.0, 30.0), 40.0, true);
            assert!(pixels.iter().filter(|p| **p >> 24 > 128).count() > 60, "{of:?}");
            let far = |n: usize| (n % SIDE).abs_diff(30).max((n / SIDE).abs_diff(30));
            assert!(pixels.iter().enumerate().all(|(n, p)| *p == 0 || far(n) <= 25), "{of:?} goes too far");
            assert!(!seen.contains(&pixels), "{of:?} looks as another");
            seen.push(pixels);
        }
    }
}

//! The picture over the question about a password: three keys fanned out on black, yellow, green and
//! blue, each letting a little of the one behind it through. It is drawn from its shapes at the size
//! asked, so it is sharp at every scale.

use shell_core::IconBitmap;

/// The side it is drawn in, in its own units.
const SIDE: f32 = 100.0;
/// The tile's half side and its corners' radius.
const TILE: f32 = 42.0;
const CORNER: f32 = 21.0;
/// How far in from a key's edge its bevel goes.
const BEVEL: f32 = 1.5;
/// How far each key leans from the one in the middle, in degrees, round a point this far below.
const LEAN: f32 = 15.0;
const PIVOT: f32 = 64.0;
/// How much of a key shows through the one over it.
const THROUGH: f32 = 0.34;

/// A key: which way it leans, the side its teeth are on, those teeth (how far down, how long and
/// half as high) and its colour above and below.
struct Key {
    lean: f32,
    side: f32,
    teeth: &'static [(f32, f32, f32)],
    top: Rgb,
    low: Rgb,
}

/// From the one behind to the one in front.
const KEYS: [Key; 3] = [
    Key { lean: -1.0, side: -1.0, teeth: &[(24.0, 7.0, 2.9), (15.5, 5.0, 2.6)], top: [1.0, 0.86, 0.30], low: [0.98, 0.66, 0.05] },
    Key { lean: 0.0, side: 1.0, teeth: &[(25.0, 4.5, 2.2), (19.0, 6.0, 2.2), (13.0, 4.5, 2.2)], top: [0.36, 0.90, 0.46], low: [0.08, 0.66, 0.27] },
    Key { lean: 1.0, side: 1.0, teeth: &[(23.0, 6.5, 4.0), (13.0, 4.0, 2.2)], top: [0.40, 0.70, 1.0], low: [0.05, 0.40, 0.95] },
];

type Rgb = [f32; 3];

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far `(x, y)` is out of a box of half sides `w` and `h` round (0, 0), its corners `r`.
fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (qx, qy) = (x.abs() - w + r, y.abs() - h + r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// How far `(x, y)` is out of the tile: a square whose sides flow into its corners.
fn tile(x: f32, y: f32) -> f32 {
    let (qx, qy) = ((x.abs() - TILE + CORNER).max(0.0), (y.abs() - TILE + CORNER).max(0.0));
    let corner = (qx.powf(2.6) + qy.powf(2.6)).powf(1.0 / 2.6);
    corner + (x.abs().max(y.abs()) - TILE + CORNER).min(0.0) - CORNER
}

impl Key {
    /// How far `(x, y)` is out of it, its bow up and its tip down.
    fn out(&self, x: f32, y: f32) -> f32 {
        let (sin, cos) = (self.lean * LEAN).to_radians().sin_cos();
        // They stand a little high, for all three to be in the middle together.
        let down = y + 1.5 - PIVOT;
        let (x, y) = (x * cos + down * sin, down * cos - x * sin + PIVOT);
        let bow = x.hypot(y + 14.5) - 14.0;
        let hole = x.hypot(y + 20.0) - 4.1;
        let shaft = rounded(x, y - 13.0, 4.3, 19.0, 2.0);
        // The tip comes to a point.
        let tip = (x.abs() + y - 31.0) * std::f32::consts::FRAC_1_SQRT_2;
        let teeth = self.teeth.iter().map(|&(at, long, half)| rounded(x * self.side - 2.0 - long * 0.5, y - at, 2.0 + long * 0.5, half, 1.3));
        teeth.fold(bow.min(shaft.max(tip)), f32::min).max(-hole)
    }

    /// Its colour at `(x, y)`, which is `out` of it.
    fn colour(&self, x: f32, y: f32, out: f32) -> Rgb {
        let tone = blend(self.top, self.low, ((y + 32.0) / 64.0).clamp(0.0, 1.0));
        // Which way its edge faces: lit from above, dim below.
        let step = 0.6;
        let (nx, ny) = (self.out(x + step, y) - self.out(x - step, y), self.out(x, y + step) - self.out(x, y - step));
        let light = (-nx * 0.35 - ny * 0.94) / nx.hypot(ny).max(1e-3);
        let slope = 1.0 - smooth(0.0, BEVEL, -out);
        if light > 0.0 { blend(tone, [1.0; 3], slope * light * 0.55) } else { blend(tone, [0.0; 3], slope * -light * 0.25) }
    }
}

/// The colour at `(x, y)`, round the middle of the picture, and how much of it there is; `px` is
/// how many pixels a unit takes.
fn at(x: f32, y: f32, px: f32) -> (Rgb, f32) {
    let cover = |d: f32| (0.5 - d * px).clamp(0.0, 1.0);
    // The tile's own shadow.
    let shade = 0.30 * (1.0 - smooth(-5.0, 6.0, tile(x, y - 2.6)));
    let d = tile(x, y);
    let there = cover(d);
    if there <= 0.0 {
        return ([0.0; 3], shade);
    }
    let down = ((y + TILE) / (TILE * 2.0)).clamp(0.0, 1.0);
    let mut tone = blend([0.20, 0.20, 0.215], [0.045, 0.045, 0.055], down);
    // Its rim: bright above, dim below.
    tone = blend(tone, [1.0; 3], (1.0 - smooth(0.0, 1.3, -d)) * mix(0.34, 0.08, down));
    for (n, key) in KEYS.iter().enumerate() {
        tone = blend(tone, [0.0; 3], 0.42 * (1.0 - smooth(-2.5, 4.0, key.out(x - 0.3, y - 1.8))));
        let out = key.out(x, y);
        let on = cover(out);
        if on > 0.0 {
            let mut own = key.colour(x, y, out);
            for behind in &KEYS[..n] {
                own = blend(own, blend(own, behind.top, 0.65), cover(behind.out(x, y)) * THROUGH);
            }
            tone = blend(tone, own, on);
        }
    }
    let alpha = there + shade * (1.0 - there);
    (blend([0.0; 3], tone, there / alpha.max(1e-4)), alpha)
}

/// The picture, `side` pixels wide and high.
pub(super) fn draw(side: u32) -> IconBitmap {
    let side = side.max(1);
    let px = side as f32 / SIDE;
    let mut pixels = Vec::with_capacity((side * side) as usize);
    for row in 0..side {
        for col in 0..side {
            let place = |n: u32| (n as f32 + 0.5) / px - SIDE * 0.5;
            let (color, alpha) = at(place(col), place(row), px);
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            let part = |c: f32| byte(c * alpha);
            pixels.push(byte(alpha) << 24 | part(color[0]) << 16 | part(color[1]) << 8 | part(color[2]));
        }
    }
    IconBitmap::new(side, side, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_three_keys_on_black_with_clear_corners() {
        for side in [64u32, 76, 152] {
            let icon = draw(side);
            // Round the middle, in the picture's own units.
            let at = |x: f32, y: f32| {
                let place = |v: f32| ((v / SIDE + 0.5) * side as f32) as u32;
                let p = icon.bgra_premul[(place(y) * side + place(x)) as usize];
                [p >> 24, p >> 16 & 255, p >> 8 & 255, p & 255]
            };
            assert_eq!(at(-49.0, -49.0)[0], 0, "nothing in the corner");
            let black = at(-34.0, 30.0);
            assert!(black[0] == 255 && black[1..].iter().all(|c| *c < 70), "{black:?}");
            // The shaft of each, where no other is.
            let on = |key: &Key, y: f32| {
                let (sin, cos) = (key.lean * LEAN).to_radians().sin_cos();
                at(-(y - PIVOT) * sin, (y - PIVOT) * cos + PIVOT - 1.5)
            };
            let [yellow, green, blue] = [&KEYS[0], &KEYS[1], &KEYS[2]].map(|key| on(key, 6.0));
            assert!(yellow[1] > 200 && yellow[2] > 150 && yellow[3] < 110, "{yellow:?}");
            assert!(green[2] > 150 && green[1] < 110 && green[3] < 140, "{green:?}");
            assert!(blue[3] > 200 && blue[1] < 110, "{blue:?}");
            for p in &icon.bgra_premul {
                let a = p >> 24;
                assert!((p >> 16 & 255) <= a && (p >> 8 & 255) <= a && (p & 255) <= a, "premultiplied");
            }
        }
    }

    #[test]
    fn a_key_shows_through_the_one_over_it() {
        // The green's bow, where the yellow's is under it and where nothing is.
        let (shared, own) = ((-10.0, -16.0), (0.0, -8.0));
        assert!(KEYS[0].out(shared.0, shared.1) < -1.0 && KEYS[1].out(shared.0, shared.1) < -1.0);
        assert!(KEYS[0].out(own.0, own.1) > 1.0 && KEYS[1].out(own.0, own.1) < -1.0 && KEYS[2].out(own.0, own.1) > 1.0);
        let (both, alone) = (at(shared.0, shared.1, 2.0).0, at(own.0, own.1, 2.0).0);
        assert!(both[0] > alone[0] + 0.1, "{both:?} {alone:?}");
    }
}

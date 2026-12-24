//! The picture over the question about a password: a gold key on Mako's blue, drawn from its shapes
//! at the size asked, so it is sharp at every scale.

use shell_core::IconBitmap;

/// The side it is drawn in, in its own units.
const SIDE: f32 = 100.0;
/// The tile's half side and its corners' radius.
const TILE: f32 = 42.0;
const CORNER: f32 = 21.0;
/// How far in from the key's edge its bevel goes.
const BEVEL: f32 = 3.6;
/// The key's size, of the one its shapes are given in.
const KEY: f32 = 1.16;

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

/// How far `(x, y)` is out of the key, its bow up on the right and its teeth down on the left.
fn key(x: f32, y: f32) -> f32 {
    let (x, y) = (x / KEY, y / KEY);
    // Turned so its shaft goes straight down.
    let turn = std::f32::consts::FRAC_PI_4;
    let (x, y) = (x * turn.cos() + y * turn.sin(), y * turn.cos() - x * turn.sin());
    let bow = x.hypot(y + 15.0) - 15.5;
    let hole = x.hypot(y + 19.5) - 5.0;
    let shaft = rounded(x, y - 14.0, 4.4, 19.0, 3.0);
    let long = rounded(x - 6.5, y - 25.5, 6.5, 3.3, 1.6);
    let short = rounded(x - 5.0, y - 16.0, 5.0, 3.0, 1.6);
    // The tip comes to a point.
    let tip = (x.abs() + y - 33.0) * std::f32::consts::FRAC_1_SQRT_2;
    let body = bow.min(shaft.max(tip)).min(long).min(short);
    body.max(-hole) * KEY
}

/// The colour at `(x, y)`, round the middle of the picture, and how much of it there is; `px` is
/// how many pixels a unit takes.
fn at(x: f32, y: f32, px: f32) -> (Rgb, f32) {
    let cover = |d: f32| (0.5 - d * px).clamp(0.0, 1.0);
    // The tile's own shadow.
    let mut color = [0.0, 0.0, 0.0];
    let mut alpha = 0.30 * (1.0 - smooth(-5.0, 6.0, tile(x, y - 2.6)));
    let d = tile(x, y);
    let there = cover(d);
    if there > 0.0 {
        let down = (y + TILE) / (TILE * 2.0);
        let mut tone = blend([0.36, 0.67, 1.0], [0.04, 0.27, 0.78], down.clamp(0.0, 1.0));
        // Light falling from above on the left.
        tone = blend(tone, [1.0; 3], 0.26 * (1.0 - smooth(0.0, 62.0, (x + 18.0).hypot(y + 46.0))));
        // Its rim: bright above, dim below.
        let rim = 1.0 - smooth(0.0, 1.5, -d);
        tone = blend(tone, [1.0; 3], rim * mix(0.62, 0.14, down.clamp(0.0, 1.0)));
        // The key's shadow.
        let shade = 0.42 * (1.0 - smooth(-3.5, 6.5, key(x - 0.8, y - 3.6)));
        tone = blend(tone, [0.0, 0.07, 0.30], shade);
        let k = key(x, y);
        let gold = cover(k);
        if gold > 0.0 {
            tone = blend(tone, gold_at(x, y, k), gold);
        }
        color = blend(color, tone, there / (there + alpha * (1.0 - there)).max(1e-4));
        alpha = there + alpha * (1.0 - there);
    }
    (color, alpha)
}

/// The gold of the key at `(x, y)`, `k` in from its edge.
fn gold_at(x: f32, y: f32, k: f32) -> Rgb {
    let down = ((y + 34.0) / 68.0).clamp(0.0, 1.0);
    let mut gold = blend([1.0, 0.90, 0.52], [0.95, 0.62, 0.13], down);
    // Which way its edge faces: lit from above on the left, dark on the other side.
    let step = 0.6;
    let (nx, ny) = (key(x + step, y) - key(x - step, y), key(x, y + step) - key(x, y - step));
    let length = nx.hypot(ny).max(1e-3);
    let light = (-nx * 0.55 - ny * 0.83) / length;
    let slope = 1.0 - smooth(0.0, BEVEL, -k);
    if light > 0.0 {
        gold = blend(gold, [1.0, 0.99, 0.90], slope * light * 0.85);
    } else {
        gold = blend(gold, [0.62, 0.32, 0.02], slope * -light * 0.62);
    }
    gold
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
    fn it_is_a_gold_key_on_a_blue_tile_with_clear_corners() {
        for side in [64u32, 72, 144] {
            let icon = draw(side);
            let at = |x: f32, y: f32| icon.bgra_premul[((y * side as f32) as u32 * side + (x * side as f32) as u32) as usize];
            assert_eq!(at(0.01, 0.01), 0, "nothing in the corner");
            let tile = at(0.2, 0.5);
            assert!(tile >> 24 == 255 && (tile & 255) > (tile >> 16 & 255), "{tile:x}");
            // The middle of the shaft.
            let key = at(0.47, 0.53);
            assert!((key >> 16 & 255) > 200 && (key & 255) < (key >> 16 & 255), "{key:x}");
            for p in &icon.bgra_premul {
                let a = p >> 24;
                assert!((p >> 16 & 255) <= a && (p >> 8 & 255) <= a && (p & 255) <= a, "premultiplied");
            }
        }
    }
}

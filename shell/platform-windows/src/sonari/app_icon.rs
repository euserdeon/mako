//! An app's icon, made of the picture its site has: a square with a Mac app's corners, filled to its
//! edges, at every size Windows asks for.

use shell_core::IconBitmap;

/// The side it is made and kept at, in pixels.
pub(super) const SIDE: u32 = 256;
/// The sizes in the `.ico`, for each of Windows' places and scales.
const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 96, 256];
/// How square the corners are: a superellipse of this power runs along a Mac icon's.
const POWER: f32 = 5.0;
/// How much of the plate a picture that does not fill it takes.
const INSIDE: f32 = 0.72;

/// A colour's parts, not multiplied by its alpha.
type Rgba = [f32; 4];

fn parts(pixel: u32) -> Rgba {
    let of = |shift: u32| ((pixel >> shift) & 255) as f32 / 255.0;
    [of(16), of(8), of(0), of(24)]
}

fn pack([r, g, b, a]: Rgba) -> u32 {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (byte(a) << 24) | (byte(r) << 16) | (byte(g) << 8) | byte(b)
}

/// `picture` at `side` by `side`, smooth both ways: the mean of what each pixel covers when it gets
/// smaller, and between its neighbours when it grows.
pub(super) fn resized(picture: &IconBitmap, side: u32) -> IconBitmap {
    let (width, height, side) = (picture.width as usize, picture.height as usize, side.max(1) as usize);
    if (width, height) == (side, side) {
        return picture.clone();
    }
    let across = weights(width, side);
    let down = weights(height, side);
    let mut rows = vec![[0f32; 4]; side * height];
    for y in 0..height {
        let line = &picture.bgra_premul[y * width..(y + 1) * width];
        for (x, taps) in across.iter().enumerate() {
            rows[y * side + x] = taps.iter().fold([0.0; 4], |sum, &(at, weight)| add(sum, parts(line[at]), weight));
        }
    }
    let mut out = Vec::with_capacity(side * side);
    for taps in &down {
        for x in 0..side {
            out.push(pack(taps.iter().fold([0.0; 4], |sum, &(at, weight)| add(sum, rows[at * side + x], weight))));
        }
    }
    IconBitmap::new(side as u32, side as u32, out)
}

fn add(sum: Rgba, part: Rgba, weight: f32) -> Rgba {
    std::array::from_fn(|n| sum[n] + part[n] * weight)
}

/// For each of `to` pixels, which of the `from` it is made of and how much of each.
fn weights(from: usize, to: usize) -> Vec<Vec<(usize, f32)>> {
    let ratio = from as f32 / to as f32;
    // A tent as wide as what a pixel covers, or as one pixel of the source.
    let reach = ratio.max(1.0);
    (0..to)
        .map(|n| {
            let middle = (n as f32 + 0.5) * ratio - 0.5;
            let first = (middle - reach).ceil().max(0.0) as usize;
            let last = ((middle + reach).floor().max(0.0) as usize).min(from - 1);
            let mut taps: Vec<(usize, f32)> = (first..=last).map(|at| (at, (1.0 - (at as f32 - middle).abs() / reach).max(0.0))).collect();
            let sum: f32 = taps.iter().map(|(_, weight)| weight).sum();
            taps.iter_mut().for_each(|(_, weight)| *weight /= sum.max(f32::EPSILON));
            taps
        })
        .collect()
}

/// How much of the pixel at `x`, `y` of a square of `side` is inside the icon's shape.
fn covered(x: u32, y: u32, side: u32) -> f32 {
    const TAPS: u32 = 4;
    let half = side as f32 * 0.5;
    let mut inside = 0;
    for tap in 0..TAPS * TAPS {
        let at = |pixel: u32, tap: u32| ((pixel as f32 + (tap as f32 + 0.5) / TAPS as f32 - half) / half).abs();
        let (dx, dy) = (at(x, tap % TAPS), at(y, tap / TAPS));
        inside += u32::from(dx.powf(POWER) + dy.powf(POWER) <= 1.0);
    }
    inside as f32 / (TAPS * TAPS) as f32
}

/// How a picture sits in the square.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sits {
    /// It has something to its very edges, corners too.
    Fills,
    /// Its own round corners are empty, and this colour is at its edges: the square goes on in it.
    Rounded(u32),
    /// A sign by itself: on a plate, with room around it.
    Alone,
}

fn sits(picture: &IconBitmap) -> Sits {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let at = |x: usize, y: usize| picture.bgra_premul[y.min(height - 1) * width + x.min(width - 1)];
    let solid = |pixel: u32| pixel >> 24 >= 250;
    let corners = [at(0, 0), at(width - 1, 0), at(0, height - 1), at(width - 1, height - 1)];
    if corners.iter().all(|&corner| solid(corner)) {
        return Sits::Fills;
    }
    // A little in from the middle of each side, past what is softened there.
    let step = |side: usize| (side / 32).max(1);
    let edges = [at(width / 2, step(height)), at(width / 2, height - 1 - step(height)), at(step(width), height / 2), at(width - 1 - step(width), height / 2)];
    let near = |a: u32, b: u32| (0..3).all(|n| ((a >> (n * 8)) & 255).abs_diff((b >> (n * 8)) & 255) <= 40);
    match edges {
        [first, rest @ ..] if solid(first) && rest.iter().all(|&edge| solid(edge) && near(edge, first)) => Sits::Rounded(first),
        _ => Sits::Alone,
    }
}

/// The icon of an app whose site has `picture`; `fills` when it said that the picture is made to be
/// cut to a shape.
pub(super) fn made(picture: &IconBitmap, fills: bool, side: u32) -> IconBitmap {
    let how = if fills { Sits::Fills } else { sits(picture) };
    let (plate, inner) = match how {
        Sits::Fills => (0xFF_FFFFFF, side),
        Sits::Rounded(edge) => (edge | 0xFF00_0000, side),
        Sits::Alone => (0xFF_FFFFFF, ((side as f32 * INSIDE) as u32).max(1)),
    };
    let picture = squared(picture);
    // One much smaller is not blown up to a blur: twice as big at most.
    let inner = if how == Sits::Alone { inner.min((picture.width * 2).max(side * 2 / 5)) } else { inner };
    let sign = resized(&picture, inner);
    let from = (side - inner) / 2;
    on_plate(side, |_, _| plate, |x, y| {
        let (x, y) = (x.checked_sub(from)?, y.checked_sub(from)?);
        (x < inner && y < inner).then(|| sign.bgra_premul[(y * inner + x) as usize])
    })
}

/// `picture` in the middle of a square as wide as its longer side.
fn squared(picture: &IconBitmap) -> IconBitmap {
    let (width, height) = (picture.width, picture.height);
    if width == height {
        return picture.clone();
    }
    let side = width.max(height);
    let (left, top) = ((side - width) / 2, (side - height) / 2);
    let mut out = vec![0u32; (side * side) as usize];
    for y in 0..height {
        let from = (y * width) as usize;
        let to = ((y + top) * side + left) as usize;
        out[to..to + width as usize].copy_from_slice(&picture.bgra_premul[from..from + width as usize]);
    }
    IconBitmap::new(side, side, out)
}

/// The shape filled with `plate`, and `over` drawn on it.
fn on_plate(side: u32, plate: impl Fn(u32, u32) -> u32, over: impl Fn(u32, u32) -> Option<u32>) -> IconBitmap {
    let mut out = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let inside = covered(x, y, side);
            if inside <= 0.0 {
                out.push(0);
                continue;
            }
            let below = parts(plate(x, y));
            let top = over(x, y).map_or([0.0; 4], parts);
            let one: Rgba = std::array::from_fn(|n| (top[n] + below[n] * (1.0 - top[3])) * inside);
            out.push(pack(one));
        }
    }
    IconBitmap::new(side, side, out)
}

/// The icon of an app whose site has no picture: `letter`, a mask of how much ink there is at each
/// pixel of the square, in white on the site's colour.
pub(super) fn lettered(color: u32, letter: &[u8], side: u32) -> IconBitmap {
    let at = |y: u32| 1.0 - y as f32 / side as f32;
    // A little lighter at the top, as the Mac's.
    let plate = |_: u32, y: u32| {
        let lift = 0.12 * at(y);
        let [r, g, b, _] = parts(color);
        pack([r + (1.0 - r) * lift, g + (1.0 - g) * lift, b + (1.0 - b) * lift, 1.0])
    };
    on_plate(side, plate, |x, y| {
        let ink = f32::from(*letter.get((y * side + x) as usize)?) / 255.0;
        Some(pack([ink; 4]))
    })
}

/// `icon` as the file Windows' own places read, with a picture for each of their sizes.
pub(super) fn ico(icon: &IconBitmap) -> Option<Vec<u8>> {
    let pictures: Vec<(u32, Vec<u8>)> = SIZES.iter().map(|&side| Some((side, super::image::png_of(&resized(icon, side))?))).collect::<Option<_>>()?;
    Some(bundled(&pictures))
}

/// An `.ico` with these PNGs, each with its side.
fn bundled(pictures: &[(u32, Vec<u8>)]) -> Vec<u8> {
    const HEAD: usize = 6;
    const LINE: usize = 16;
    let mut out = Vec::new();
    for word in [0u16, 1, pictures.len() as u16] {
        out.extend(word.to_le_bytes());
    }
    let mut at = HEAD + LINE * pictures.len();
    for (side, png) in pictures {
        // 256 is written as 0.
        let side = u8::try_from(*side).unwrap_or(0);
        out.extend([side, side, 0, 0]);
        for word in [1u16, 32] {
            out.extend(word.to_le_bytes());
        }
        for long in [png.len() as u32, at as u32] {
            out.extend(long.to_le_bytes());
        }
        at += png.len();
    }
    pictures.iter().for_each(|(_, png)| out.extend(png));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filled(side: u32, pixel: impl Fn(u32, u32) -> u32) -> IconBitmap {
        IconBitmap::new(side, side, (0..side * side).map(|n| pixel(n % side, n / side)).collect())
    }

    fn pixel(icon: &IconBitmap, x: u32, y: u32) -> u32 {
        icon.bgra_premul[(y * icon.width + x) as usize]
    }

    #[test]
    fn every_icon_has_the_same_shape() {
        let red = filled(64, |_, _| 0xFF_FF0000);
        let icon = made(&red, false, 128);
        assert_eq!((icon.width, icon.height), (128, 128));
        assert_eq!(pixel(&icon, 0, 0), 0, "its corner is cut");
        assert_eq!(pixel(&icon, 64, 0), 0xFF_FF0000, "and it goes to its edges");
        assert_eq!(pixel(&icon, 64, 64), 0xFF_FF0000);
        // Rounder than a square and squarer than a circle.
        let inside = icon.bgra_premul.iter().filter(|&&p| p >> 24 > 127).count() as f32 / (128.0 * 128.0);
        assert!((0.90..0.97).contains(&inside), "{inside}");
    }

    #[test]
    fn a_picture_round_already_goes_on_in_its_own_colour() {
        let round = filled(64, |x, y| {
            let (dx, dy) = (x as f32 - 31.5, y as f32 - 31.5);
            if dx * dx + dy * dy <= 32.0 * 32.0 { 0xFF_25D366 } else { 0 }
        });
        assert_eq!(sits(&round), Sits::Rounded(0xFF_25D366));
        let icon = made(&round, false, 64);
        assert_eq!(pixel(&icon, 7, 7), 0xFF_25D366, "no white behind the corner that was empty");
    }

    #[test]
    fn a_sign_by_itself_is_on_a_plate() {
        let sign = filled(64, |x, y| if (20..44).contains(&x) && (20..44).contains(&y) { 0xFF_0000FF } else { 0 });
        assert_eq!(sits(&sign), Sits::Alone);
        let icon = made(&sign, false, 128);
        assert_eq!(pixel(&icon, 64, 4), 0xFF_FFFFFF);
        assert_eq!(pixel(&icon, 64, 64), 0xFF_0000FF);
        // The same made to be cut fills it.
        assert_eq!(made(&filled(64, |_, _| 0xFF_00FF00), true, 32).bgra_premul[16], 0xFF_00FF00);
    }

    #[test]
    fn a_wide_picture_stays_in_shape() {
        let wide = IconBitmap::new(40, 20, vec![0xFF_123456; 800]);
        let square = squared(&wide);
        assert_eq!((square.width, square.height), (40, 40));
        assert_eq!((pixel(&square, 20, 0), pixel(&square, 20, 20)), (0, 0xFF_123456));
    }

    #[test]
    fn a_picture_resized_keeps_its_light() {
        let checks = filled(64, |x, y| if (x + y) % 2 == 0 { 0xFF_FFFFFF } else { 0xFF_000000 });
        let small = resized(&checks, 8);
        assert!(small.bgra_premul.iter().all(|&p| ((p & 255) as i32 - 128).abs() < 8), "the mean of both");
        let grown = resized(&filled(8, |_, _| 0x80_404040), 50);
        assert!(grown.bgra_premul.iter().all(|&p| p == 0x80_404040));
    }

    #[test]
    fn the_file_says_where_each_picture_is() {
        let file = bundled(&[(16, vec![1, 2, 3]), (256, vec![4, 5])]);
        assert_eq!(&file[..6], [0, 0, 1, 0, 2, 0]);
        assert_eq!((file[6], file[22]), (16, 0));
        let long = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap());
        assert_eq!((long(14), long(18), long(30), long(34)), (3, 38, 2, 41));
        assert_eq!(&file[38..], [1, 2, 3, 4, 5]);
    }

    #[test]
    fn a_letter_is_on_the_sites_colour() {
        let mut ink = vec![0u8; 32 * 32];
        ink[16 * 32 + 16] = 255;
        let icon = lettered(0xFF_204080, &ink, 32);
        assert_eq!(pixel(&icon, 16, 16), 0xFF_FFFFFF);
        assert_eq!(pixel(&icon, 0, 0), 0);
        assert!(pixel(&icon, 16, 31) & 255 < pixel(&icon, 16, 1) & 255, "lighter at the top");
    }
}

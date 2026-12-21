//! The Dock's tile of a minimized window, as macOS draws it with `Minimize windows into
//! application icon` off: the window's picture fitted in the square on a soft shadow, with its
//! app's icon small in the bottom-right corner.
//!
//! Drawn once when the window goes in (and again only if its picture or its app's icon
//! changes): the tile is then an icon like any other, magnified by the Dock.

use shell_core::IconBitmap;

/// Space around the picture, of the tile's side.
const MARGIN: f32 = 0.07;
/// Side of the app's icon in the corner, of the tile's side.
const BADGE: f32 = 0.44;
/// The shadow under the picture: how far down, how soft and how dark.
const SHADOW_DROP: f32 = 0.018;
const SHADOW_BLUR: f32 = 0.045;
const SHADOW_ALPHA: f32 = 0.38;
/// Side of the app's icon in a tile with no picture of the window, of the tile's side.
const FALLBACK_ICON: f32 = 0.84;

/// The tile, `size` pixels square. `picture` is the window as it was when minimized; without
/// one (the shell started after it was minimized) the tile shows its app's icon instead.
pub fn compose_minimized_tile(
    picture: Option<&IconBitmap>,
    badge: Option<&IconBitmap>,
    size: u32,
) -> IconBitmap {
    let size = size.max(16);
    let side = size as f32;
    let mut out = vec![0u32; (size * size) as usize];
    let Some(picture) = picture.filter(|p| p.is_valid()) else {
        if let Some(icon) = badge.filter(|b| b.is_valid()) {
            let s = side * FALLBACK_ICON;
            let at = (side - s) * 0.5;
            draw_scaled(&mut out, size, icon, [at, at, s, s]);
        }
        return IconBitmap::new(size, size, out);
    };
    let room = side * (1.0 - 2.0 * MARGIN);
    let (pw, ph) = (picture.width as f32, picture.height as f32);
    let fit = (room / pw).min(room / ph);
    let (w, h) = ((pw * fit).max(1.0), (ph * fit).max(1.0));
    let (x, y) = ((side - w) * 0.5, (side - h) * 0.5);
    draw_shadow(&mut out, size, [x, y + side * SHADOW_DROP, w, h], side * SHADOW_BLUR);
    draw_scaled(&mut out, size, picture, [x, y, w, h]);
    if let Some(icon) = badge.filter(|b| b.is_valid()) {
        let b = side * BADGE;
        draw_scaled(&mut out, size, icon, [side - b, side - b, b, b]);
    }
    IconBitmap::new(size, size, out)
}

/// A soft dark shadow around `rect` (`[x, y, w, h]`), fading out over `blur` pixels.
fn draw_shadow(out: &mut [u32], size: u32, rect: [f32; 4], blur: f32) {
    let [x, y, w, h] = rect;
    let blur = blur.max(0.5);
    for py in 0..size {
        for px in 0..size {
            let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
            let dx = (x - cx).max(cx - (x + w)).max(0.0);
            let dy = (y - cy).max(cy - (y + h)).max(0.0);
            let d = (dx * dx + dy * dy).sqrt();
            let t = (1.0 - d / blur).clamp(0.0, 1.0);
            let a = SHADOW_ALPHA * t * t * (3.0 - 2.0 * t);
            if a > 0.0 {
                let at = (py * size + px) as usize;
                out[at] = over(out[at], premul(0, 0, 0, a));
            }
        }
    }
}

/// Draws `src` into `rect` (`[x, y, w, h]`) of `out`, each point the average of the part of
/// `src` it covers (a picture made much smaller stays smooth), edges partly covered blended.
fn draw_scaled(out: &mut [u32], size: u32, src: &IconBitmap, rect: [f32; 4]) {
    let [x, y, w, h] = rect;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let (sx, sy) = (src.width as f32 / w, src.height as f32 / h);
    let x0 = x.floor().max(0.0) as u32;
    let y0 = y.floor().max(0.0) as u32;
    let x1 = ((x + w).ceil() as u32).min(size);
    let y1 = ((y + h).ceil() as u32).min(size);
    for py in y0..y1 {
        // How much of this row the rect covers.
        let cover_y = ((py as f32 + 1.0).min(y + h) - (py as f32).max(y)).clamp(0.0, 1.0);
        let fy0 = ((py as f32).max(y) - y) * sy;
        let fy1 = ((py as f32 + 1.0).min(y + h) - y) * sy;
        for px in x0..x1 {
            let cover_x = ((px as f32 + 1.0).min(x + w) - (px as f32).max(x)).clamp(0.0, 1.0);
            let coverage = cover_x * cover_y;
            if coverage <= 0.0 {
                continue;
            }
            let fx0 = ((px as f32).max(x) - x) * sx;
            let fx1 = ((px as f32 + 1.0).min(x + w) - x) * sx;
            let sample = average(src, fx0, fy0, fx1, fy1);
            let at = (py * size + px) as usize;
            out[at] = over(out[at], scale(sample, coverage));
        }
    }
}

/// The mean of the points of `src` inside `[x0, x1) × [y0, y1)` (at least one point).
fn average(src: &IconBitmap, x0: f32, y0: f32, x1: f32, y1: f32) -> u32 {
    let clamp_x = |v: f32| (v as u32).min(src.width - 1);
    let clamp_y = |v: f32| (v as u32).min(src.height - 1);
    let (ax, bx) = (clamp_x(x0), clamp_x((x1 - 0.001).max(x0)));
    let (ay, by) = (clamp_y(y0), clamp_y((y1 - 0.001).max(y0)));
    let mut sum = [0u32; 4];
    let mut n = 0u32;
    for yy in ay..=by {
        let row = (yy * src.width) as usize;
        for xx in ax..=bx {
            let px = src.bgra_premul[row + xx as usize];
            for (c, slot) in sum.iter_mut().enumerate() {
                *slot += (px >> (8 * c)) & 0xFF;
            }
            n += 1;
        }
    }
    let n = n.max(1);
    sum.iter()
        .enumerate()
        .fold(0u32, |acc, (c, v)| acc | (((v + n / 2) / n).min(255) << (8 * c)))
}

/// A premultiplied point of colour `r, g, b` (0..=255) at opacity `a` (0..=1).
fn premul(r: u8, g: u8, b: u8, a: f32) -> u32 {
    let a = a.clamp(0.0, 1.0);
    let ch = |v: u8| (f32::from(v) * a).round() as u32;
    ((a * 255.0).round() as u32) << 24 | ch(r) << 16 | ch(g) << 8 | ch(b)
}

/// `px` (premultiplied) at `k` of its opacity.
fn scale(px: u32, k: f32) -> u32 {
    (0..4).fold(0u32, |acc, c| {
        let v = ((px >> (8 * c)) & 0xFF) as f32 * k;
        acc | ((v.round() as u32).min(255) << (8 * c))
    })
}

/// `top` over `below`, both premultiplied.
fn over(below: u32, top: u32) -> u32 {
    let inv = 255 - (top >> 24);
    (0..4).fold(0u32, |acc, c| {
        let t = (top >> (8 * c)) & 0xFF;
        let b = (below >> (8 * c)) & 0xFF;
        acc | ((t + (b * inv + 127) / 255).min(255) << (8 * c))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, argb: u32) -> IconBitmap {
        IconBitmap::new(w, h, vec![argb; (w * h) as usize])
    }

    fn at(tile: &IconBitmap, x: u32, y: u32) -> u32 {
        tile.bgra_premul[(y * tile.width + x) as usize]
    }

    #[test]
    fn a_wide_window_fits_the_tile_centred_with_its_app_in_the_corner() {
        let window = solid(320, 180, 0xFF_FF_FF_FF);
        let app = solid(84, 84, 0xFF_00_00_FF);
        let tile = compose_minimized_tile(Some(&window), Some(&app), 128);
        assert_eq!((tile.width, tile.height), (128, 128));
        // The middle is the window.
        assert_eq!(at(&tile, 64, 64), 0xFF_FF_FF_FF);
        // Above and below a wide window the tile shows through (but for its shadow).
        assert_eq!(at(&tile, 64, 2) >> 24, 0, "nothing at the top");
        assert!(at(&tile, 64, 100) >> 24 > 0, "its shadow is under it");
        assert!(at(&tile, 64, 100) >> 24 < 0xC0, "a shadow, not the window");
        // The app's icon covers the corner.
        assert_eq!(at(&tile, 124, 124), 0xFF_00_00_FF);
        // The window keeps its shape: as wide as the room, 16:9 high.
        let row: Vec<u32> = (0..128).map(|x| at(&tile, x, 40)).collect();
        let white = row.iter().filter(|&&p| p == 0xFF_FF_FF_FF).count();
        assert!((105..=112).contains(&white), "{white} points across");
    }

    #[test]
    fn the_picture_kept_for_a_tile_fills_the_largest_tile_point_for_point() {
        // The room in a 128-pixel tile is what the shell keeps of a window: drawn one to one.
        let room = (128.0 * (1.0 - 2.0 * MARGIN)).ceil() as u32;
        assert_eq!(room, shell_core::MINIMIZED_PICTURE_SIDE);
    }

    #[test]
    fn a_tall_window_is_as_high_as_the_room() {
        let window = solid(100, 400, 0xFF_80_80_80);
        let tile = compose_minimized_tile(Some(&window), None, 100);
        let column = (0..100).filter(|&y| at(&tile, 50, y) == 0xFF_80_80_80).count();
        assert!((84..=87).contains(&column), "{column} points high");
        let across = (0..100).filter(|&x| at(&tile, x, 50) == 0xFF_80_80_80).count();
        assert!((19..=23).contains(&across), "{across} points across");
    }

    #[test]
    fn without_a_picture_the_tile_is_its_apps_icon() {
        let app = solid(84, 84, 0xFF_10_20_30);
        let tile = compose_minimized_tile(None, Some(&app), 128);
        assert_eq!(at(&tile, 64, 64), 0xFF_10_20_30);
        assert_eq!(at(&tile, 1, 1) >> 24, 0);
        let blank = compose_minimized_tile(None, None, 64);
        assert!(blank.bgra_premul.iter().all(|&p| p == 0));
    }

    #[test]
    fn a_picture_made_small_is_the_average_of_what_it_covers() {
        // Black and white stripes one point wide average to grey.
        let mut stripes = solid(400, 400, 0xFF_00_00_00);
        for (i, px) in stripes.bgra_premul.iter_mut().enumerate() {
            if i % 2 == 0 {
                *px = 0xFF_FF_FF_FF;
            }
        }
        let tile = compose_minimized_tile(Some(&stripes), None, 64);
        let mid = at(&tile, 32, 32);
        assert_eq!(mid >> 24, 0xFF);
        let red = (mid >> 16) & 0xFF;
        assert!((100..=155).contains(&red), "grey, not {red}");
    }
}

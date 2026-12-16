//! Cupertino Icons, the open set in the style of Apple's own symbols, as alpha masks.
//!
//! The font in `assets/cupertino` has only the icons used here (`names`); `subset.py` beside it adds
//! others. It is MIT licensed, © 2016 Vladimir Kharlampidi.

use std::sync::LazyLock;

use fontdue::{Font, FontSettings};

mod names;
pub use names::*;

static FONT: LazyLock<Font> = LazyLock::new(|| {
    let font = include_bytes!("../../assets/cupertino/CupertinoIcons.ttf").as_slice();
    Font::from_bytes(font, FontSettings { scale: 48.0, ..FontSettings::default() }).expect("the icon font")
});

/// How much of its square an icon's em takes: the set's icons are drawn over a little more than it.
const EM: f32 = 0.86;

/// A white alpha mask (`side * side`, `0..=255`) of `icon`, in the middle of the square and at the
/// size it has beside the others of the set.
pub fn mask(icon: char, side: u32) -> Vec<u8> {
    mask_at(icon, side, side as f32 * EM)
}

/// The same with the icon's em `em` pixels, as long as it fits in the square.
///
/// Small ones are moved by less than a pixel to where their strokes are sharpest: a hairline that
/// falls between two pixels is a grey smear at 100 %.
pub fn mask_at(icon: char, side: u32, em: f32) -> Vec<u8> {
    /// Each pixel is drawn as so many across and down.
    const FINE: usize = 4;
    let side = side.clamp(6, 256) as usize;
    let bounds = FONT.metrics(icon, em).bounds;
    let room = side as f32 - 1.0;
    let em = em * (room / bounds.width.max(bounds.height).max(1.0)).min(1.0);
    let (metrics, pixels) = FONT.rasterize(icon, em * FINE as f32);
    if metrics.width == 0 || metrics.height == 0 {
        return vec![0; side * side];
    }
    let whole = side * FINE;
    let middle = |ink: usize| (whole as isize - ink as isize) / 2;
    let (left, top) = (middle(metrics.width), middle(metrics.height));
    let drawn = |dx: isize, dy: isize| {
        let mut sums = vec![0u32; side * side];
        for (i, &a) in pixels.iter().enumerate().filter(|&(_, &a)| a > 0) {
            let x = (i % metrics.width) as isize + left + dx;
            let y = (i / metrics.width) as isize + top + dy;
            if (0..whole as isize).contains(&x) && (0..whole as isize).contains(&y) {
                sums[y as usize / FINE * side + x as usize / FINE] += u32::from(a);
            }
        }
        sums
    };
    let sharpness = |sums: &[u32]| sums.iter().map(|&sum| u64::from(sum) * u64::from(sum)).sum::<u64>();
    let small = em <= 26.0;
    let sums = if small {
        let moves = (-1..=2).flat_map(|dy| (-1..=2).map(move |dx| (dx, dy)));
        let all = moves.map(|(dx, dy)| drawn(dx, dy));
        all.max_by_key(|sums| sharpness(sums)).unwrap_or_default()
    } else {
        drawn(0, 0)
    };
    // Thin strokes a little heavier when small, as the interface's text is.
    let weight = if small { 0.86 } else { 1.0 };
    let full = (255 * FINE * FINE) as f32;
    sums.iter().map(|&sum| ((sum as f32 / full).powf(weight) * 255.0 + 0.5) as u8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [char; 12] = [
        CHEVRON_LEFT, SEARCH, GEAR_ALT, WIFI, TRASH, FOLDER, HOUSE, SHARE, TAG, POWER, CLOUD, SQUARE_GRID_2X2,
    ];

    #[test]
    fn every_icon_has_ink_in_the_middle_and_none_is_cut() {
        for icon in ALL {
            for side in [12u32, 15, 16, 18, 22, 32, 48] {
                let mask = mask(icon, side);
                assert_eq!(mask.len(), (side * side) as usize);
                let at = |x: u32, y: u32| u32::from(mask[(y * side + x) as usize]);
                let ink: u32 = mask.iter().map(|&a| u32::from(a)).sum();
                assert!(ink > 255, "{icon:?} at {side}");
                let (mut sx, mut lo, mut hi) = (0, side, 0);
                for y in 0..side {
                    for x in 0..side {
                        if at(x, y) > 24 {
                            (lo, hi) = (lo.min(x), hi.max(x));
                            sx += 1;
                        }
                    }
                }
                assert!(sx > 0 && (lo as i32 - (side - 1 - hi) as i32).abs() <= 1, "{icon:?} at {side}: {lo}..{hi}");
            }
        }
    }
}

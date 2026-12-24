//! Apps' icons on a rounded square, all of one size, as macOS shows them. One drawn as a square is
//! cut to that shape; any other, whatever its outline, is made smaller and laid on a square.
//!
//! The square is that of Mako's icons for apps (`assets/app-icons`), as `app_icons` shows them.

use shell_core::IconBitmap;
use tidal_glass::math::{Vec2, sdf_continuous_rect};

/// The side of the picture made, in pixels.
const SIDE: usize = 256;
/// The square's side, of the picture's: 206 pixels of 256, less the margin `app_icons` cuts.
const SQUARE: f32 = 0.8825;
/// How round its corners are, of its side.
const ROUND: f32 = 0.296;
/// How strong the shadow is, and how far it falls and spreads, of the square's side.
const SHADOW: f32 = 0.33;
const SHADOW_FALL: f32 = 0.0194;
/// The longer side of what is laid on a square, of the square's.
const LAID: f32 = 0.74;
/// No icon is made larger than this: one of 16 pixels stays small rather than a blur.
const MOST_ENLARGED: f32 = 6.0;
/// The colours of the square under an icon, at its top and at its bottom.
const LIGHT: [[f32; 3]; 2] = [[0.996, 0.996, 1.0], [0.894, 0.894, 0.914]];
/// And under one that is nearly white itself.
const DARK: [[f32; 3]; 2] = [[0.27, 0.27, 0.29], [0.13, 0.13, 0.14]];

/// Blue, green, red and alpha, each up to 1, the colours multiplied by the last.
type Pixel = [f32; 4];

struct Picture {
    w: usize,
    h: usize,
    pixels: Vec<Pixel>,
}

/// Part of a picture: from (left, top) up to (right, bottom).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Part {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl Part {
    fn w(self) -> usize {
        self.right - self.left
    }

    fn h(self) -> usize {
        self.bottom - self.top
    }
}

/// How much of a pixel lies in a square centred at (0, 0), `side` wide, by how far it is outside.
fn outside(x: f32, y: f32, side: f32) -> f32 {
    sdf_continuous_rect(Vec2::new(x, y), Vec2::new(side * 0.5, side * 0.5), side * ROUND)
}

impl Picture {
    fn of(icon: &IconBitmap) -> Self {
        let pixels = icon.bgra_premul.iter().map(|px| {
            let [b, g, r, a] = px.to_le_bytes().map(|part| f32::from(part) / 255.0);
            // Windows leaves white in what is clear of some.
            [b.min(a), g.min(a), r.min(a), a]
        });
        Self { w: icon.width as usize, h: icon.height as usize, pixels: pixels.collect() }
    }

    fn alpha(&self, x: usize, y: usize) -> f32 {
        self.pixels[y * self.w + x][3]
    }

    /// What of it is more opaque than `least`.
    fn drawn(&self, least: f32) -> Option<Part> {
        let mut part = Part { left: self.w, top: self.h, right: 0, bottom: 0 };
        for y in 0..self.h {
            for x in (0..self.w).filter(|&x| self.alpha(x, y) > least) {
                part.left = part.left.min(x);
                part.right = part.right.max(x + 1);
                part.top = part.top.min(y);
                part.bottom = part.bottom.max(y + 1);
            }
        }
        (part.left < part.right).then_some(part)
    }

    /// Clears the thin frame Explorer draws around an icon much smaller than it was asked for.
    fn unframe(&mut self) {
        const CLEAR: f32 = 0.004;
        const THICKEST: usize = 5;
        let Some(all) = self.drawn(CLEAR).filter(|all| all.w().min(all.h()) > 8 * THICKEST) else {
            return;
        };
        let inset = |by: usize| Part {
            left: all.left + by,
            top: all.top + by,
            right: all.right - by,
            bottom: all.bottom - by,
        };
        let is_clear = |by: usize| {
            let Part { left, top, right, bottom } = inset(by);
            (left..right).all(|x| self.alpha(x, top).max(self.alpha(x, bottom - 1)) <= CLEAR)
                && (top..bottom).all(|y| self.alpha(left, y).max(self.alpha(right - 1, y)) <= CLEAR)
        };
        let Some(by) = (1..=THICKEST).find(|&by| is_clear(by) && is_clear(by + 1)) else {
            return;
        };
        let Part { left, top, right, bottom } = inset(by);
        for (at, px) in self.pixels.iter_mut().enumerate() {
            if !(left..right).contains(&(at % self.w)) || !(top..bottom).contains(&(at / self.w)) {
                *px = [0.0; 4];
            }
        }
    }

    /// Whether what is drawn in `part` is a square, sharp or rounded: as wide as it is high, and
    /// full but for its corners.
    fn is_square(&self, part: Part) -> bool {
        /// Rounder than any square's corners, and yet a circle does not fill it.
        const ROUNDEST: f32 = 0.30;
        const FULL: f32 = 0.985;
        let (w, h) = (part.w() as f32, part.h() as f32);
        if !(0.93..=1.075).contains(&(w / h)) {
            return false;
        }
        let (mut all, mut full) = (0u32, 0u32);
        let half = Vec2::new(0.465, 0.465);
        for y in part.top..part.bottom {
            for x in part.left..part.right {
                let at = Vec2::new(
                    ((x - part.left) as f32 + 0.5) / w - 0.5,
                    ((y - part.top) as f32 + 0.5) / h - 0.5,
                );
                if sdf_continuous_rect(at, half, ROUNDEST) < 0.0 {
                    all += 1;
                    full += u32::from(self.alpha(x, y) > 0.5);
                }
            }
        }
        all > 0 && full as f32 >= all as f32 * FULL
    }

    /// Whether it is, as it is, what would be made of it.
    fn is_done(&self, square: Part) -> bool {
        let side = self.w as f32;
        let middle = |from: usize, to: usize| ((from + to) as f32 * 0.5 / side - 0.5).abs() < 0.015;
        let fits = |length: usize| (length as f32 / side - SQUARE).abs() < 0.02;
        self.w == self.h
            && fits(square.w())
            && fits(square.h())
            && middle(square.left, square.right)
            && middle(square.top, square.bottom)
            && (0..self.h).all(|y| {
                (0..self.w).all(|x| {
                    let at = |v: usize| (v as f32 + 0.5) / side - 0.5;
                    self.alpha(x, y) < 0.5 || outside(at(x), at(y), SQUARE + 0.03) < 0.0
                })
            })
    }

    /// Whether most of it is so light that it would be lost on white.
    fn is_light(&self) -> bool {
        let (mut all, mut light) = (0.0, 0.0);
        for &[b, g, r, a] in self.pixels.iter().filter(|px| px[3] > 0.05) {
            let luma = (0.0722 * b + 0.7152 * g + 0.2126 * r) / a;
            let colour = (b.max(g).max(r) - b.min(g).min(r)) / a;
            all += a;
            light += if luma > 0.86 && colour < 0.35 { a } else { 0.0 };
        }
        light > all * 0.5
    }

    /// `part` of it, `w` by `h` pixels.
    fn sized(&self, part: Part, w: usize, h: usize) -> Self {
        let across = weights(part.left, part.right, w);
        let down = weights(part.top, part.bottom, h);
        let mix = |parts: &[(usize, f32)], at: &dyn Fn(usize) -> Pixel| {
            let mut sum = [0.0; 4];
            for &(from, weight) in parts {
                for (sum, value) in sum.iter_mut().zip(at(from)) {
                    *sum += value * weight;
                }
            }
            sum
        };
        let mut rows = Vec::with_capacity(w * part.h());
        for y in part.top..part.bottom {
            rows.extend(across.iter().map(|parts| mix(parts, &|x| self.pixels[y * self.w + x])));
        }
        let mut pixels = Vec::with_capacity(w * h);
        for parts in &down {
            pixels.extend((0..w).map(|x| mix(parts, &|y| rows[(y - part.top) * w + x])));
        }
        Self { w, h, pixels }
    }
}

/// Which pixels from `from` up to `to` make each of `count`, and how much of each: all those under
/// it when they are more, or between the two nearest when they are fewer.
fn weights(from: usize, to: usize, count: usize) -> Vec<Vec<(usize, f32)>> {
    let step = (to - from) as f32 / count as f32;
    let reach = step.max(1.0);
    let one = |at: usize| {
        let middle = (at as f32 + 0.5) * step - 0.5;
        let first = (middle - reach).ceil().max(0.0) as usize;
        let last = ((middle + reach).floor().max(0.0) as usize).min(to - from - 1);
        let mut parts: Vec<(usize, f32)> = (first..=last)
            .map(|i| (from + i, (1.0 - (i as f32 - middle).abs() / reach).max(0.0)))
            .collect();
        let sum: f32 = parts.iter().map(|(_, weight)| weight).sum();
        parts.iter_mut().for_each(|(_, weight)| *weight /= sum.max(1e-6));
        parts
    };
    (0..count).map(one).collect()
}

fn over(top: Pixel, under: Pixel) -> Pixel {
    std::array::from_fn(|i| top[i] + under[i] * (1.0 - top[3]))
}

/// How much of a soft edge is left `outside` it by so many times its spread: what the integral of
/// a bell curve comes to, near enough.
fn soft(outside: f32) -> f32 {
    1.0 / (1.0 + (1.702 * outside).exp())
}

/// `icon`, an app's, on a rounded square.
pub(crate) fn on_a_square(icon: IconBitmap) -> IconBitmap {
    if !icon.is_valid() {
        return icon;
    }
    let mut picture = Picture::of(&icon);
    picture.unframe();
    let Some(drawn) = picture.drawn(0.5) else {
        return icon;
    };
    let square = SIDE as f32 * SQUARE;
    let is_square = picture.is_square(drawn);
    if is_square && picture.is_done(drawn) {
        return icon;
    }
    let (laid, ground) = if is_square {
        let side = square.ceil() as usize;
        (picture.sized(drawn, side, side), None)
    } else {
        let part = picture.drawn(0.06).unwrap_or(drawn);
        let (w, h) = (part.w() as f32, part.h() as f32);
        let by = (square * LAID / w.max(h)).min(MOST_ENLARGED);
        let sized = |length: f32| ((length * by).round() as usize).max(1);
        let laid = picture.sized(part, sized(w), sized(h));
        let ground = if laid.is_light() { DARK } else { LIGHT };
        (laid, Some(ground))
    };
    let (left, top) = ((SIDE - laid.w) / 2, (SIDE - laid.h) / 2);
    let mut pixels = Vec::with_capacity(SIDE * SIDE);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let at = |v: usize| v as f32 + 0.5 - SIDE as f32 * 0.5;
            let fall = square * SHADOW_FALL;
            let shade = SHADOW * soft(outside(at(x), at(y) - fall, square) / fall);
            let inside = (0.5 - outside(at(x), at(y), square)).clamp(0.0, 1.0);
            let mut px = [0.0; 4];
            if inside > 0.0 {
                if let Some([above, below]) = ground {
                    let down = ((at(y) / square) + 0.5).clamp(0.0, 1.0);
                    let mixed = |i: usize| above[i] + (below[i] - above[i]) * down;
                    px = [mixed(2), mixed(1), mixed(0), 1.0];
                }
                if (left..left + laid.w).contains(&x) && (top..top + laid.h).contains(&y) {
                    px = over(laid.pixels[(y - top) * laid.w + x - left], px);
                }
                px = px.map(|part| part * inside);
            }
            let px = over(px, [0.0, 0.0, 0.0, shade]);
            pixels.push(u32::from_le_bytes(px.map(|part| (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)));
        }
    }
    IconBitmap::new(SIDE as u32, SIDE as u32, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u32 = 0xFFC0_2020;

    fn drawn(side: usize, ink: impl Fn(f32, f32) -> u32) -> IconBitmap {
        let at = |v: usize| (v as f32 + 0.5) / side as f32 - 0.5;
        let pixels = (0..side * side).map(|i| ink(at(i % side), at(i / side))).collect();
        IconBitmap::new(side as u32, side as u32, pixels)
    }

    fn pixel(icon: &IconBitmap, x: f32, y: f32) -> u32 {
        let at = |v: f32| ((v + 0.5) * icon.width as f32) as usize;
        icon.bgra_premul[at(y) * icon.width as usize + at(x)]
    }

    fn rounded(round: f32, half: f32) -> impl Fn(f32, f32) -> u32 {
        move |x, y| {
            let far = sdf_continuous_rect(Vec2::new(x, y), Vec2::new(half, half), round);
            if far < 0.0 { RED } else { 0 }
        }
    }

    fn is_square(icon: &IconBitmap) -> bool {
        let picture = Picture::of(icon);
        picture.is_square(picture.drawn(0.5).unwrap())
    }

    #[test]
    fn squares_are_known_from_other_outlines() {
        assert!(is_square(&drawn(64, rounded(0.0, 0.5))), "sharp");
        assert!(is_square(&drawn(64, rounded(0.1, 0.4))), "a little round, with a margin");
        assert!(is_square(&drawn(200, rounded(ROUND * 0.88, 0.44))), "as Mako's own");
        assert!(!is_square(&drawn(64, |x, y| if x.hypot(y) < 0.5 { RED } else { 0 })), "a circle");
        assert!(!is_square(&drawn(64, |x, y| if x.abs() + y.abs() < 0.5 { RED } else { 0 })), "on its corner");
        assert!(!is_square(&drawn(64, |x, y| if x.abs() < 0.5 && y.abs() < 0.35 { RED } else { 0 })), "wide");
        assert!(!is_square(&drawn(64, |x, y| if x.max(y) < 0.0 || x.min(y) > 0.0 { RED } else { 0 })), "two pieces");
    }

    /// Whatever they are drawn like, all come out with one outline.
    #[test]
    fn every_icon_ends_in_the_same_square() {
        let icons = [
            drawn(256, rounded(0.0, 0.5)),
            drawn(48, rounded(0.05, 0.45)),
            drawn(128, |x, y| if x.hypot(y) < 0.4 { RED } else { 0 }),
            drawn(16, |x, _| if x.abs() < 0.2 { RED } else { 0 }),
        ];
        let half = SQUARE * 0.5;
        for icon in icons {
            let made = on_a_square(icon);
            assert_eq!((made.width, made.height), (SIDE as u32, SIDE as u32));
            let alpha = |x: f32, y: f32| pixel(&made, x, y) >> 24;
            for (x, y) in [(0.0, 0.0), (half - 0.01, 0.0), (0.0, 0.01 - half), (half - 0.07, half - 0.07)] {
                assert_eq!(alpha(x, y), 255, "{x} {y}");
            }
            assert!(alpha(half - 0.01, 0.01 - half) < 40, "round corners");
            assert!(alpha(0.0, half + 0.01) > 40, "a shadow below");
            assert!(alpha(0.0, -0.499) < 4 && alpha(0.0, 0.499) < 12, "which ends within it");
            assert!(made.bgra_premul.iter().all(|px| {
                let [b, g, r, a] = px.to_le_bytes();
                b.max(g).max(r) <= a
            }));
        }
    }

    #[test]
    fn a_square_keeps_its_colours_and_another_shape_gets_ground_under_it() {
        let square = on_a_square(drawn(96, rounded(0.1, 0.5)));
        assert_eq!(pixel(&square, 0.0, -0.42), RED);
        let circle = on_a_square(drawn(96, |x, y| if x.hypot(y) < 0.5 { RED } else { 0 }));
        assert_eq!(pixel(&circle, 0.0, 0.0), RED);
        assert!(pixel(&circle, 0.0, -0.42) & 0xFF > 0xF0, "white above it");
        let edge = SQUARE * LAID * 0.5;
        assert_eq!(pixel(&circle, edge - 0.02, 0.0), RED);
        assert_ne!(pixel(&circle, edge + 0.02, 0.0), RED);
    }

    /// White on white is nothing.
    #[test]
    fn a_white_icon_lies_on_a_dark_square() {
        let circle = |ink: u32| drawn(96, move |x, y| if x.hypot(y) < 0.4 { ink } else { 0 });
        let ground = |ink: u32| pixel(&on_a_square(circle(ink)), 0.0, -0.42) & 0xFF;
        assert!(ground(0xFFFF_FFFF) < 0x60);
        assert!(ground(0xFFFF_F4C8) < 0x60, "cream");
        assert!(ground(0xFF20_2020) > 0xF0);
        assert!(ground(0xFFFF_E000) > 0xF0, "yellow");
    }

    #[test]
    fn what_is_as_it_should_be_is_left_alone_and_nothing_stays_nothing() {
        let own = drawn(200, rounded(SQUARE * ROUND, SQUARE * 0.5));
        assert_eq!(on_a_square(own.clone()), own);
        let made = on_a_square(drawn(96, rounded(0.0, 0.5)));
        assert_eq!(on_a_square(made.clone()), made);
        let nothing = drawn(32, |_, _| 0);
        assert_eq!(on_a_square(nothing.clone()), nothing);
    }

    /// Of 48 pixels in a picture of 256, which Explorer draws a line around.
    #[test]
    fn a_small_icon_in_a_frame_is_taken_out_of_it() {
        let small = |x: f32, y: f32| if x.hypot(y) < 0.09 { RED } else { 0 };
        let framed = drawn(256, move |x, y| if x.abs().max(y.abs()) > 0.49 { 0x2020_2020 } else { small(x, y) });
        assert_eq!(on_a_square(framed), on_a_square(drawn(256, small)));
        let edge = SQUARE * LAID * 0.5;
        assert_eq!(pixel(&on_a_square(drawn(256, small)), edge - 0.02, 0.0), RED);
        // One that is only a line stays.
        let line = drawn(256, |x, y| if (0.4..0.43).contains(&x.abs().max(y.abs())) { RED } else { 0 });
        let made = on_a_square(line);
        assert!(pixel(&made, 0.0, 0.0) & 0xFF > 0xE0, "the ground, inside the line");
        assert_eq!(pixel(&made, edge - 0.02, 0.0), RED);
    }

    /// Some of Windows' pictures are white where they are clear.
    #[test]
    fn colour_where_there_is_nothing_is_not_seen() {
        let with = |clear: u32| on_a_square(drawn(44, move |x, y| if x.hypot(y) < 0.3 { RED } else { clear }));
        assert_eq!(with(0x00FF_FFFF), with(0));
    }
}

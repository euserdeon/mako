//! The colour of what is playing: the card it is on is glass of its cover's own colour.

use shell_core::IconBitmap;
use tidal_glass::math::{Spring1D, SpringParams};

use super::paint::{Rgb, WHITE};

const DYE_SPRING: SpringParams = SpringParams {
    stiffness: 90.0,
    damping: 19.0,
};
/// Text on a colour too light for white.
const DARK: Rgb = (22, 24, 30);

fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// How much light a colour gives off, `0..=1`.
fn light_of([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// The colour a cover is known by, deep enough to read on, and that of the text on it. `None`
/// for one without any (black and white, or nearly).
fn color_of(cover: &IconBitmap) -> Option<([f32; 3], Rgb)> {
    const ACROSS: usize = 48;
    const HUES: usize = 18;
    let (w, h) = (cover.width as usize, cover.height as usize);
    if w == 0 || h == 0 || cover.bgra_premul.len() < w * h {
        return None;
    }
    // Its pixels by hue, the more colourful the more they count.
    let mut hues = [[0.0f32; 4]; HUES];
    let mut solid = 0.0;
    for i in 0..ACROSS * ACROSS {
        let (x, y) = (i % ACROSS * w / ACROSS, i / ACROSS * h / ACROSS);
        let pixel = cover.bgra_premul[y * w + x];
        if pixel >> 24 < 0x80 {
            continue;
        }
        solid += 1.0;
        let [r, g, b] = [16, 8, 0].map(|shift| ((pixel >> shift) & 0xFF) as f32 / 255.0);
        let most = r.max(g).max(b);
        let chroma = most - r.min(g).min(b);
        if chroma < 0.08 {
            continue;
        }
        let sixth = if most == r {
            ((g - b) / chroma).rem_euclid(6.0)
        } else if most == g {
            (b - r) / chroma + 2.0
        } else {
            (r - g) / chroma + 4.0
        };
        let weight = chroma * chroma.sqrt();
        let hue = &mut hues[(sixth / 6.0 * HUES as f32) as usize % HUES];
        for (sum, part) in hue.iter_mut().zip([r, g, b, 1.0]) {
            *sum += part * weight;
        }
    }
    // The fullest of them, with those beside it: a colour seldom keeps to one.
    let near = |at: usize| {
        let beside = [at + HUES - 1, at, at + 1].map(|at| hues[at % HUES]);
        std::array::from_fn::<f32, 4, _>(|i| beside.iter().map(|hue| hue[i]).sum())
    };
    let best = (0..HUES)
        .map(near)
        .max_by(|a, b| a[3].total_cmp(&b[3]))
        .filter(|best| best[3] > 0.02 * solid)?;
    let color = [best[0], best[1], best[2]].map(|sum| sum / best[3]);

    // As full a colour as it can be, of that hue.
    let most = color.into_iter().fold(0.0, f32::max).max(0.01);
    let least = color.into_iter().fold(1.0, f32::min);
    let had = (most - least) / most;
    let full = (had * 1.3).clamp(0.66, 0.96);
    let bright = most.clamp(0.80, 0.96);
    let vivid =
        color.map(|part| bright * (1.0 - (most - part) / (most - least).max(0.01) * full));
    // Dark enough for white text, unless so little would be left of it that dark text does better.
    let deep = (1..=20)
        .map(|step| vivid.map(|part| part * (1.02 - 0.02 * step as f32)))
        .find(|&color| light_of(color) <= 0.17);
    Some(match deep {
        Some(deep) => (deep, WHITE),
        None => (vivid, DARK),
    })
}

/// The colour of the card as it goes from one cover's to the next.
#[derive(Debug, Clone, Copy)]
pub(in crate::glass_panels) struct Dye {
    parts: [Spring1D; 3],
    amount: Spring1D,
    ink: Rgb,
}

impl Dye {
    pub(in crate::glass_panels) fn none() -> Self {
        Self {
            parts: [Spring1D::new(0.0); 3],
            amount: Spring1D::new(0.0),
            ink: WHITE,
        }
    }

    /// Takes the colour of `cover`, at once or over a moment.
    pub(in crate::glass_panels) fn take(&mut self, cover: Option<&IconBitmap>, at_once: bool) {
        let found = cover.and_then(color_of);
        if let Some((color, ink)) = found {
            self.ink = ink;
            for (part, to) in self.parts.iter_mut().zip(color) {
                // With nothing of the last one left it comes in as it is.
                if at_once || self.amount.value < 0.02 {
                    *part = Spring1D::new(to);
                }
                part.set_target(to);
            }
        }
        let amount = f32::from(u8::from(found.is_some()));
        if at_once {
            self.amount = Spring1D::new(amount);
        }
        self.amount.set_target(amount);
    }

    pub(in crate::glass_panels) fn is_moving(&self) -> bool {
        !self.amount.is_settled() || self.parts.iter().any(|part| !part.is_settled())
    }

    pub(in crate::glass_panels) fn step(&mut self, dt: f32) {
        for spring in self.parts.iter_mut().chain([&mut self.amount]) {
            spring.step(dt, DYE_SPRING);
        }
    }

    /// The colour now, and how much of it there is.
    pub(in crate::glass_panels) fn now(&self) -> [f32; 4] {
        let [r, g, b] = self.parts.map(|part| part.value.clamp(0.0, 1.0));
        [r, g, b, self.amount.value.clamp(0.0, 1.0)]
    }

    /// The text on it, and how far it has taken over from the theme's.
    pub(in crate::glass_panels) fn ink(&self) -> (Rgb, f32) {
        (self.ink, self.amount.value.clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(pixel: impl Fn(u32, u32) -> u32) -> IconBitmap {
        let pixels = (0..64 * 64).map(|i| pixel(i % 64, i / 64)).collect();
        IconBitmap::new(64, 64, pixels)
    }

    fn contrast(a: f32, b: f32) -> f32 {
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Whatever its colour, a cover's card is of the same hue, full, and its text reads on it.
    #[test]
    fn a_card_is_of_its_covers_colour_and_reads() {
        for color in [
            0xFF1E_5BFF,
            0xFFE0_2030,
            0xFF18_B050,
            0xFFFF_C800,
            0xFF00_C8E8,
            0xFF80_30C0,
            0xFFFF_8A00,
            0xFF30_3A60,
            0xFFF0_A0C0,
            0xFF4A_2A18,
        ] {
            let (dye, ink) = color_of(&cover(|_, _| color)).expect("it has a colour");
            let ink = [ink.0, ink.1, ink.2].map(|part| f32::from(part) / 255.0);
            let reads = contrast(light_of(dye), light_of(ink));
            assert!(reads >= 4.5, "{color:08X}: {dye:?} {reads}");
            let first = |c: [f32; 3]| (0..3).max_by(|&a, &b| c[a].total_cmp(&c[b]));
            let was = [16, 8, 0].map(|shift| ((color >> shift) & 0xFF) as f32);
            assert_eq!(first(dye), first(was), "{color:08X} turned into {dye:?}");
        }
    }

    #[test]
    fn the_colour_wins_over_the_grey_and_grey_alone_has_none() {
        let spot = cover(|x, y| {
            if x < 20 && y < 20 {
                0xFF10_40F0
            } else {
                0xFF20_2020
            }
        });
        let ([r, _, b], _) = color_of(&spot).expect("the blue in it");
        assert!(b > 2.0 * r);
        assert!(color_of(&cover(|x, _| 0xFF00_0000 | (x * 4 * 0x01_0101))).is_none());
        assert!(color_of(&cover(|_, _| 0)).is_none());
    }

    #[test]
    fn one_colour_runs_into_the_next_and_settles() {
        let (blue, red) = (cover(|_, _| 0xFF1E_5BFF), cover(|_, _| 0xFFE0_2030));
        let rest = |dye: &mut Dye| {
            for _ in 0..400 {
                dye.step(1.0 / 60.0);
            }
            assert!(!dye.is_moving(), "it never settles");
        };
        let mut dye = Dye::none();
        dye.take(Some(&blue), true);
        assert!(!dye.is_moving() && dye.now()[3] == 1.0);
        dye.take(Some(&red), false);
        dye.step(1.0 / 60.0);
        let [r, _, b, amount] = dye.now();
        assert!(b > r && amount == 1.0, "still mostly blue");
        rest(&mut dye);
        assert!(dye.now()[0] > dye.now()[2]);
        dye.take(None, false);
        rest(&mut dye);
        assert_eq!(dye.now()[3], 0.0);
    }
}

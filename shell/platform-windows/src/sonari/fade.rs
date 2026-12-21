//! The toolbar's colour on its way from one page's colour to the next, as Safari blends it.

use mako_ui::color::mix_argb;

/// How long a change of colour takes, in seconds.
const TAKES: f32 = 0.35;

/// The toolbar's colour for a page of colour `page` in an interface that is `dark` (whose own
/// colour is `base`): the page's when it is as dark as the interface; else only a hint of it, so a
/// white page never puts a white band across a dark Sonari, nor a black one across a light one.
pub(super) fn toolbar_tint(base: u32, page: u32, dark: bool) -> u32 {
    if shell_core::sonari::is_dark_color(page) == dark {
        page | 0xFF00_0000
    } else {
        mix_argb(base | 0xFF00_0000, page | 0xFF00_0000, 0.14)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Fade {
    from: u32,
    to: u32,
    t: f32,
    /// Nothing shown yet: the first colour comes at once.
    started: bool,
}

impl Fade {
    /// Heads for `to` from what is shown now.
    pub(super) fn aim(&mut self, to: u32) {
        if !self.started {
            *self = Self {
                from: to,
                to,
                t: 1.0,
                started: true,
            };
        } else if to != self.to {
            self.from = self.now();
            self.to = to;
            self.t = 0.0;
        }
    }

    /// The colour shown.
    pub(super) fn now(&self) -> u32 {
        if self.t >= 1.0 {
            return self.to;
        }
        let eased = self.t * self.t * (3.0 - 2.0 * self.t);
        mix_argb(self.from, self.to, eased)
    }

    pub(super) fn moving(&self) -> bool {
        self.started && self.t < 1.0
    }

    pub(super) fn step(&mut self, dt: f32, reduced: bool) {
        self.t = if reduced { 1.0 } else { (self.t + dt / TAKES).min(1.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_against_the_interface_only_tints_it() {
        let dark_base = 0xFF_1C1C1E;
        assert_eq!(toolbar_tint(dark_base, 0xFF_202830, true), 0xFF_202830, "a dark page in dark");
        let white = toolbar_tint(dark_base, 0xFF_FFFFFF, true);
        assert!((white >> 16 & 0xFF) < 0x40, "white stays dark: {white:08X}");
        let light_base = 0xFF_FBFBFB;
        let black = toolbar_tint(light_base, 0xFF_000000, false);
        assert!((black >> 16 & 0xFF) > 0xC0, "black stays light: {black:08X}");
    }

    #[test]
    fn the_colour_blends_and_stops() {
        let mut fade = Fade::default();
        fade.aim(0xFF_000000);
        assert!(!fade.moving(), "the first comes at once");
        fade.aim(0xFF_FFFFFF);
        assert_eq!(fade.now(), 0xFF_000000);
        fade.step(TAKES * 0.5, false);
        let half = fade.now() & 0xFF;
        assert!((100..160).contains(&half), "half way: {half}");
        // Turning back half way starts from where it is.
        fade.aim(0xFF_000000);
        assert!(fade.now() & 0xFF >= 100);
        fade.step(TAKES, false);
        assert_eq!(fade.now(), 0xFF_000000);
        assert!(!fade.moving());
        fade.aim(0xFF_123456);
        fade.step(0.001, true);
        assert_eq!(fade.now(), 0xFF_123456, "reduced motion jumps");
    }
}

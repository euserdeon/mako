//! The look of Mako's menus, for Sonari's popovers.
//!
//! Rows sit 6 DIPs inside the edge. The corners are concentric with
//! the accent pill, which slides from row to row on the menus' own spring. Text turns white
//! under the pill.

use mako_ui::canvas::Canvas;
use mako_ui::color::{mix_argb, with_alpha};
use mako_ui::geom::{RectF, pill_overlap};
use tidal_glass::math::{Spring1D, SpringParams};

/// A row's height, in DIPs: taller than a menu's, for the switches and buttons there are in some.
pub(super) const ROW: f32 = 28.0;
/// A section heading's height, in DIPs.
pub(super) const HEADING: f32 = 22.0;
/// How far a separator's rule sits from the rows on either side, in DIPs.
pub(super) const SEPARATOR: f32 = 9.0;
/// How strong the accent of the pill is, as in Mako's menus.
const SELECTION: f32 = 0.94;
/// The pill's spring: Mako's menus use this one.
const HOVER: SpringParams = SpringParams {
    stiffness: 880.0,
    damping: 58.0,
};

/// `(corner radius, inset, pill radius)` in pixels at `scale`, as Mako's menus have them.
pub(super) fn radii(scale: f32) -> (f32, f32, f32) {
    shell_ui::concentric_radii_of_rows(ROW, scale)
}

/// The accent pill under the row the pointer is on.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pill {
    y: Spring1D,
    half: Spring1D,
    alpha: Spring1D,
    left: f32,
    width: f32,
}

impl Default for Pill {
    fn default() -> Self {
        Self {
            y: Spring1D::new(0.0),
            half: Spring1D::new(0.0),
            alpha: Spring1D::new(0.0),
            left: 0.0,
            width: 0.0,
        }
    }
}

impl Pill {
    /// Aims at `row` (in the layer's pixels), or fades out with `None`. A pill that is not shown
    /// yet appears on its row instead of sliding in from the last one.
    pub(super) fn aim(&mut self, row: Option<RectF>, animated: bool) {
        match row {
            Some(r) => {
                if self.alpha.value < 0.05 {
                    self.y = Spring1D::new(r.center_y());
                    self.half = Spring1D::new(r.height * 0.5);
                }
                self.y.set_target(r.center_y());
                self.half.set_target(r.height * 0.5);
                self.left = r.x;
                self.width = r.width;
                self.alpha.set_target(1.0);
            }
            None => self.alpha.set_target(0.0),
        }
        if !animated {
            for spring in [&mut self.y, &mut self.half, &mut self.alpha] {
                *spring = Spring1D::new(spring.target);
            }
        }
    }

    /// Forgets the pill, for a popover that closed.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn moving(&self) -> bool {
        [&self.y, &self.half, &self.alpha]
            .iter()
            .any(|s| s.value != s.target || s.velocity != 0.0)
    }

    pub(super) fn step(&mut self, dt: f32) {
        self.y.step(dt, HOVER);
        self.half.step(dt, HOVER);
        self.alpha.step(dt, HOVER);
    }

    fn shown(&self) -> f32 {
        self.alpha.value.clamp(0.0, 1.0)
    }

    pub(super) fn draw(&self, canvas: &mut Canvas<'_>, radius: f32, accent: u32) {
        let alpha = self.shown();
        if alpha <= 0.002 || self.half.value <= 0.5 {
            return;
        }
        let half = self.half.value;
        let rect = RectF::new(self.left, self.y.value - half, self.width, half * 2.0);
        canvas.fill_rounded_rect(rect, radius.min(half), with_alpha(accent, SELECTION * alpha));
    }

    /// How much of `row` is under the pill, from 0 to 1.
    pub(super) fn over(&self, row: RectF) -> f32 {
        pill_overlap(row.y, row.height, self.y.value, self.half.value) * self.shown()
    }

    /// `ink` on `row`, turning white as the pill covers the row.
    pub(super) fn ink(&self, row: RectF, ink: u32) -> u32 {
        let white = self.over(row);
        if white <= 0.0 {
            return ink;
        }
        let alpha = (ink >> 24) as f32 / 255.0;
        mix_argb(ink, with_alpha(0xFF_FFFFFF, alpha.max(0.82)), white)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_appears_on_its_row_slides_to_the_next_and_settles() {
        let mut pill = Pill::default();
        let first = RectF::new(6.0, 40.0, 200.0, 28.0);
        let second = RectF::new(6.0, 68.0, 200.0, 28.0);
        pill.aim(Some(first), true);
        assert_eq!(pill.y.value, first.center_y(), "no slide in from nowhere");
        for _ in 0..30 {
            pill.step(1.0 / 120.0);
        }
        pill.aim(Some(second), true);
        pill.step(1.0 / 120.0);
        assert!(pill.y.value > first.center_y() && pill.y.value < second.center_y(), "it slides");
        for _ in 0..240 {
            pill.step(1.0 / 120.0);
        }
        assert!(!pill.moving(), "it settles: nothing to draw at idle");
        assert!(pill.over(second) > 0.99 && pill.over(first) < 0.01);
        pill.aim(None, false);
        assert!(!pill.moving() && pill.over(second) == 0.0, "reduced motion: it is simply gone");
    }

}

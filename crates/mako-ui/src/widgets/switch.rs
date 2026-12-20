//! Golden Gate Liquid Glass switch: capsule track, liquid-lens knob morph, pointer drag, and
//! deterministic 0%-idle spring settling.

use std::time::Instant;

use shell_core::GlassProfile;

use crate::canvas::Canvas;
use crate::color::{blend_straight, with_alpha};
use crate::geom::RectF;
use crate::glass_surface::{LensSource, liquid_lens};
use crate::motion::spring_step;
use crate::tokens::ThemeTokens;

// Canonical Golden Gate switch dimensions in DIPs.
pub const TRACK_WIDTH: f32 = 50.0;
pub const TRACK_HEIGHT: f32 = 24.0;
pub const KNOB_WIDTH: f32 = 30.0;
pub const KNOB_HEIGHT: f32 = 20.0;
pub const INSET: f32 = 2.0;
/// Distance the knob's center travels from off to on (in DIPs).
pub const TRAVEL: f32 = TRACK_WIDTH - INSET * 2.0 - KNOB_WIDTH;

/// Spring-driven state of the switch currently being pressed, dragged, or flipped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwitchMotion<K> {
    pub control: K,
    /// Knob position: 0 = off, 1 = on; overshoots gently as it lands.
    pub position: f32,
    /// 0 = solid white knob, 1 = Liquid Glass lens.
    pub morph: f32,
    /// Squash and stretch along the travel: positive is wider and flatter.
    pub stretch: f32,
}

/// How one switch is drawn this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct SwitchLook {
    pub position: f32,
    pub morph: f32,
    pub stretch: f32,
    pub hovered: bool,
    pub focused: bool,
    pub dimmed: bool,
}

/// Draws the Golden Gate Liquid Glass switch.
pub fn draw_switch(
    canvas: &mut Canvas<'_>,
    track: RectF,
    look: SwitchLook,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let SwitchLook {
        position,
        morph,
        stretch,
        hovered,
        focused,
        dimmed,
    } = look;
    let fill = position.clamp(0.0, 1.0);
    let (off, on) = if hovered {
        (tokens.switch_off_hover, tokens.blue_hover)
    } else {
        (tokens.switch_off, tokens.blue)
    };
    let track_color = blend_straight(off, on, fill);
    let track_color = if dimmed {
        with_alpha(track_color, 0.45)
    } else {
        track_color
    };
    let radius = track.height * 0.5;
    if !dimmed && focused {
        canvas.focus_ring(track, radius, with_alpha(tokens.blue, 0.75), s);
    }
    canvas.fill_rounded_rect(track, radius, track_color);

    let inset = INSET * s;
    let base_w = KNOB_WIDTH * s;
    let center_x = track.x + inset + base_w * 0.5 + TRAVEL * s * position.clamp(-0.08, 1.08);
    let grow = morph.max(-0.15);
    let stretch = stretch.clamp(-0.2, 0.3);
    let knob_w = ((KNOB_WIDTH + 6.0 * grow) * (1.0 + stretch) * s).max(8.0 * s);
    let knob_h = ((KNOB_HEIGHT + 11.0 * grow) / (1.0 + stretch * 0.7) * s).max(8.0 * s);
    let knob = RectF::new(
        center_x - knob_w * 0.5,
        track.center_y() - knob_h * 0.5,
        knob_w,
        knob_h,
    );
    let knob_radius = knob_h.min(knob_w) * 0.5;
    let liquid = morph.clamp(0.0, 1.0);
    let lens_source = (liquid > 0.0).then(|| LensSource::capture(canvas, knob));
    canvas.draw_rounded_shadow(
        knob,
        knob_radius,
        (2.5 + 3.5 * liquid) * s,
        (1.0 - 0.5 * liquid) * s,
        with_alpha(0xFF_000000, 0.24 * (1.0 - liquid) + 0.05 * liquid),
    );
    if let Some(source) = lens_source {
        liquid_lens(canvas, knob, source, s, glass, tokens.dark);
    }
    let solid = (1.0 - liquid).powf(1.6) * if dimmed { 0.7 } else { 1.0 };
    canvas.fill_rounded_rect(knob, knob_radius, with_alpha(tokens.knob, solid));
    canvas.stroke_rounded_rect_specular(
        knob,
        knob_radius,
        with_alpha(0xFF_FFFFFF, 0.6 - 0.2 * liquid),
        with_alpha(0xFF_000000, 0.10 * solid + 0.05),
    );
}

/// Spring controller behind the Liquid Glass switch (supports press, drag, keyboard flip, and
/// settles cleanly to 0% idle).
pub struct SwitchPhysics<K> {
    pub control: Option<K>,
    pub position: f32,
    pub velocity: f32,
    pub morph: f32,
    pub morph_velocity: f32,
    pub pressed: bool,
    pub grab: Option<(f32, f32)>,
    pub dragged: bool,
    pub last_step: Option<Instant>,
    reduced_motion: bool,
}

impl<K: Copy + PartialEq> SwitchPhysics<K> {
    pub const SETTLE: f32 = 0.004;
    pub const DRAG_SLOP: f32 = 3.0;

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.control = None;
            self.velocity = 0.0;
            self.morph = 0.0;
            self.morph_velocity = 0.0;
            self.last_step = None;
        }
    }

    pub fn begin(&mut self, control: K, on: bool) {
        if self.reduced_motion {
            return;
        }
        if self.control != Some(control) {
            let reduced_motion = self.reduced_motion;
            *self = Self {
                control: Some(control),
                position: if on { 1.0 } else { 0.0 },
                reduced_motion,
                ..Self::default()
            };
        }
    }

    pub fn press(&mut self, control: K, on: bool, grab_x: Option<f32>) {
        if self.control != Some(control) {
            let reduced_motion = self.reduced_motion;
            *self = Self {
                control: Some(control),
                position: if on { 1.0 } else { 0.0 },
                reduced_motion,
                ..Self::default()
            };
        }
        self.pressed = true;
        self.dragged = false;
        self.grab = grab_x.map(|x| (x, self.position));
    }

    pub fn drag(&mut self, x: f32, travel: f32, scale: f32) -> bool {
        let Some((x0, from)) = self.grab.filter(|_| self.pressed) else {
            return false;
        };
        if !self.dragged && (x - x0).abs() < Self::DRAG_SLOP * scale {
            return false;
        }
        self.dragged = true;
        let next = (from + (x - x0) / travel.max(1.0)).clamp(0.0, 1.0);
        let changed = next != self.position;
        self.position = next;
        self.velocity = 0.0;
        changed
    }

    pub fn release(&mut self) -> Option<bool> {
        let dragged = std::mem::take(&mut self.dragged).then_some(self.position >= 0.5);
        self.pressed = false;
        self.grab = None;
        if self.reduced_motion {
            self.control = None;
            self.velocity = 0.0;
            self.morph = 0.0;
            self.morph_velocity = 0.0;
            self.last_step = None;
        }
        dragged
    }

    pub fn cancel(&mut self) {
        self.pressed = false;
        self.dragged = false;
        self.grab = None;
        if self.reduced_motion {
            self.control = None;
            self.velocity = 0.0;
            self.morph = 0.0;
            self.morph_velocity = 0.0;
            self.last_step = None;
        }
    }

    pub fn morph_target(&self, target: f32) -> f32 {
        if self.pressed || (self.position - target).abs() > 0.12 {
            1.0
        } else {
            0.0
        }
    }

    /// A switch stays live from press (or flip) until `step` finds it settled, except while
    /// it is held still: then only a drag or the release (both repaint) wakes it again.
    pub fn is_moving(&self) -> bool {
        if self.reduced_motion {
            return false;
        }
        self.control.is_some() && !self.held_still()
    }

    /// Held, swollen into glass and no longer moving: nothing left to animate until the
    /// pointer moves or lets go.
    fn held_still(&self) -> bool {
        self.pressed
            && self.velocity.abs() < 0.01
            && self.morph_velocity.abs() < 0.01
            && (self.morph - 1.0).abs() < Self::SETTLE
            && (self.dragged
                || self.position.abs() < Self::SETTLE
                || (self.position - 1.0).abs() < Self::SETTLE)
    }

    pub fn step(&mut self, now: Instant, on: Option<bool>) -> bool {
        let reduced_motion = self.reduced_motion;
        let (Some(_), Some(on)) = (self.control, on) else {
            *self = Self {
                reduced_motion,
                ..Self::default()
            };
            return false;
        };
        if reduced_motion {
            let target = if on { 1.0 } else { 0.0 };
            if !self.pressed {
                *self = Self {
                    reduced_motion,
                    ..Self::default()
                };
                return true;
            }
            if !self.dragged {
                self.position = target;
            }
            self.velocity = 0.0;
            self.morph = 0.0;
            self.morph_velocity = 0.0;
            self.last_step = None;
            return false;
        }
        let dt = self
            .last_step
            .map_or(1.0 / 120.0, |then| now.duration_since(then).as_secs_f32())
            .min(1.0 / 30.0);
        self.last_step = Some(now);
        let before = (self.position, self.morph);
        let target = if on { 1.0 } else { 0.0 };
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            left -= h;
            if !self.dragged {
                spring_step(&mut self.position, &mut self.velocity, target, 260.0, 0.68, h);
            }
            let goal = self.morph_target(target);
            spring_step(
                &mut self.morph,
                &mut self.morph_velocity,
                goal,
                420.0,
                0.62,
                h,
            );
        }
        if !self.pressed && self.settled(target) {
            *self = Self {
                reduced_motion,
                ..Self::default()
            };
            return true;
        }
        if self.held_still() {
            // Lands exactly at rest, so later steps change nothing and ask for no frame, and
            // forgets the clock: the step after a pause starts afresh rather than jumping.
            self.morph = 1.0;
            self.morph_velocity = 0.0;
            self.velocity = 0.0;
            if !self.dragged {
                self.position = self.position.round();
            }
            self.last_step = None;
        }
        (self.position, self.morph) != before
    }

    pub fn settled(&self, target: f32) -> bool {
        (self.position - target).abs() < Self::SETTLE
            && self.velocity.abs() < 0.01
            && self.morph.abs() < Self::SETTLE
            && self.morph_velocity.abs() < 0.01
    }

    pub fn motion(&self) -> Option<SwitchMotion<K>> {
        self.control.map(|control| SwitchMotion {
            control,
            position: self.position,
            morph: if self.reduced_motion { 0.0 } else { self.morph },
            stretch: if self.reduced_motion {
                0.0
            } else {
                (self.velocity.abs() * 0.035).min(0.3)
            },
        })
    }
}

impl<K> Default for SwitchPhysics<K> {
    fn default() -> Self {
        Self {
            control: None,
            position: 0.0,
            velocity: 0.0,
            morph: 0.0,
            morph_velocity: 0.0,
            pressed: false,
            grab: None,
            dragged: false,
            last_step: None,
            reduced_motion: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn switch_flips_through_liquid_lens_and_settles_idle() {
        let mut phys = SwitchPhysics::default();
        phys.begin(1u8, false);
        let start = Instant::now();
        let mut peaked_morph = 0.0f32;
        for i in 1..=300 {
            phys.step(start + Duration::from_millis(i * 8), Some(true));
            if let Some(m) = phys.motion() {
                peaked_morph = peaked_morph.max(m.morph);
            }
        }
        assert!(peaked_morph > 0.5, "switch should swell into a liquid lens");
        assert!(!phys.is_moving(), "switch must settle to 0% idle");
    }

    #[test]
    fn switch_reduced_motion_never_morphs_and_stays_idle() {
        let mut phys = SwitchPhysics::default();
        phys.set_reduced_motion(true);
        phys.begin(1u8, false);
        assert!(!phys.is_moving());
        assert!(phys.motion().is_none());
        let now = Instant::now();
        phys.press(1u8, false, Some(10.0));
        assert!(!phys.is_moving());
        assert_eq!(phys.motion().unwrap().morph, 0.0);
        phys.release();
        phys.step(now, Some(true));
        assert!(!phys.is_moving());
        assert!(phys.motion().is_none());

        // Canceling a pressed drag under reduced motion clears the control immediately.
        phys.press(1u8, false, Some(10.0));
        phys.drag(22.0, 20.0, 1.0);
        phys.cancel();
        assert!(phys.motion().is_none());
        assert!(!phys.is_moving());
    }
}

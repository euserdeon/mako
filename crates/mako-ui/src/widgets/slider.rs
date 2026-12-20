//! Golden Gate Liquid Glass slider: capsule track, inner tick dots, refracting liquid knob
//! with drag-velocity squash/stretch, and deterministic 0%-idle spring settling.

use std::time::Instant;

use shell_core::GlassProfile;

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::glass_surface::{LensSource, liquid_lens};
use crate::motion::spring_step;
use crate::tokens::ThemeTokens;

/// Spring-driven motion state of a dragged slider knob.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderMotion<K> {
    pub id: K,
    /// 0 = solid white knob, 1 = refracting liquid lens (overshoots slightly).
    pub morph: f32,
    /// Squash and stretch along the drag: positive is wider and flatter.
    pub stretch: f32,
}

/// Visual state of a Golden Gate slider track + knob this frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct SliderLook {
    pub fraction: f32,
    pub morph: f32,
    pub stretch: f32,
    pub focused: bool,
    pub hovered: bool,
    pub dimmed: bool,
    /// Number of equal intervals for inner tick dots (e.g., `8` draws 7 inner dots; `0` = none).
    pub ticks: u32,
}

/// Damped springs behind the Liquid Glass slider knob, generic over slider identifier `K`.
pub struct KnobPhysics<K> {
    pub id: Option<K>,
    pub morph: f32,
    pub morph_velocity: f32,
    pub stretch: f32,
    pub stretch_velocity: f32,
    pub pointer: Option<(Instant, f32)>,
    pub pointer_velocity: f32,
    pub last_step: Option<Instant>,
    reduced_motion: bool,
}

impl<K> Default for KnobPhysics<K> {
    fn default() -> Self {
        Self {
            id: None,
            morph: 0.0,
            morph_velocity: 0.0,
            stretch: 0.0,
            stretch_velocity: 0.0,
            pointer: None,
            pointer_velocity: 0.0,
            last_step: None,
            reduced_motion: false,
        }
    }
}

impl<K: Copy + PartialEq> KnobPhysics<K> {
    pub const SETTLE: f32 = 0.002;

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.id = None;
            self.morph = 0.0;
            self.morph_velocity = 0.0;
            self.stretch = 0.0;
            self.stretch_velocity = 0.0;
            self.pointer = None;
            self.pointer_velocity = 0.0;
            self.last_step = None;
        }
    }

    pub fn track_pointer(&mut self, now: Instant, x: f32) {
        if let Some((then, last_x)) = self.pointer {
            let dt = now.duration_since(then).as_secs_f32();
            if dt > 0.0005 {
                let velocity = (x - last_x) / dt;
                self.pointer_velocity += (velocity - self.pointer_velocity) * 0.5;
            }
        }
        self.pointer = Some((now, x));
    }

    pub fn target(&self) -> f32 {
        if self.pointer.is_some() { 1.0 } else { 0.0 }
    }

    pub fn is_moving(&self) -> bool {
        if self.reduced_motion {
            return false;
        }
        self.id.is_some()
            && (self.morph_velocity.abs() > 0.01
                || self.stretch.abs() > Self::SETTLE
                || self.stretch_velocity.abs() > 0.01
                || (self.morph - self.target()).abs() > Self::SETTLE
                || self.pointer_velocity.abs() > 1.0)
    }

    /// Integrates to `now`. Returns whether the knob changed shape.
    pub fn step(&mut self, now: Instant, dragging: Option<K>, scale: f32) -> bool {
        if self.reduced_motion {
            self.id = None;
            self.morph = 0.0;
            self.morph_velocity = 0.0;
            self.stretch = 0.0;
            self.stretch_velocity = 0.0;
            self.pointer = None;
            self.pointer_velocity = 0.0;
            self.last_step = None;
            return false;
        }
        let dt = self
            .last_step
            .map_or(1.0 / 120.0, |then| now.duration_since(then).as_secs_f32())
            .min(1.0 / 30.0);
        self.last_step = Some(now);
        match dragging {
            Some(id) => {
                self.id = Some(id);
                if self.pointer.is_none() {
                    self.pointer = Some((now, f32::NAN));
                }
            }
            None => self.pointer = None,
        }
        if self.id.is_none() {
            self.last_step = None;
            return false;
        }
        let before = (self.morph, self.stretch);
        self.pointer_velocity *= (-dt * 9.0).exp();
        if !self.pointer_velocity.is_finite() {
            self.pointer_velocity = 0.0;
        }
        let stretch_goal = if dragging.is_some() {
            (self.pointer_velocity.abs() / (900.0 * scale)).min(1.0) * 0.22
        } else {
            0.0
        };
        let target = self.target();
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            left -= h;
            spring_step(&mut self.morph, &mut self.morph_velocity, target, 420.0, 0.62, h);
            spring_step(
                &mut self.stretch,
                &mut self.stretch_velocity,
                stretch_goal,
                320.0,
                0.80,
                h,
            );
        }
        if !self.is_moving() {
            self.morph = target;
            self.morph_velocity = 0.0;
            self.stretch = 0.0;
            self.stretch_velocity = 0.0;
            if target == 0.0 {
                self.id = None;
                self.last_step = None;
                return true;
            }
        }
        (self.morph, self.stretch) != before
    }

    pub fn motion(&self) -> Option<SliderMotion<K>> {
        self.id.map(|id| SliderMotion {
            id,
            morph: self.morph,
            stretch: self.stretch,
        })
    }
}

/// Draws the Golden Gate slider rail, optional inner tick dots, filled accent bar, and solid /
/// Liquid Glass lens knob centered on `rail`.
pub fn draw_slider_track_and_knob(
    canvas: &mut Canvas<'_>,
    rail: RectF,
    look: SliderLook,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let fade = |color: u32| {
        if look.dimmed {
            with_alpha(color, 0.45)
        } else {
            color
        }
    };
    let fraction = look.fraction.clamp(0.0, 1.0);
    if look.ticks > 1 {
        for i in 1..look.ticks {
            let x = rail.x + rail.width * i as f32 / look.ticks as f32;
            canvas.fill_circle(
                x,
                rail.bottom() + 5.0 * s,
                (0.9 * s).max(0.8),
                fade(with_alpha(tokens.secondary, 0.45)),
            );
        }
    }
    canvas.fill_rounded_rect(rail, rail.height * 0.5, tokens.track);

    let grow = look.morph.max(-0.15);
    let stretch = look.stretch.clamp(-0.15, 0.25);
    let knob_w = ((24.0 + 16.0 * grow) * (1.0 + stretch) * s).max(8.0 * s);
    let knob_h = ((16.0 + 12.0 * grow) / (1.0 + stretch * 0.8) * s).max(8.0 * s);
    let center_x = rail.x + rail.width * fraction;
    canvas.fill_rounded_rect(
        RectF::new(rail.x, rail.y, (center_x - rail.x).max(0.0), rail.height),
        rail.height * 0.5,
        fade(tokens.blue),
    );
    let knob = RectF::new(
        center_x - knob_w * 0.5,
        rail.center_y() - knob_h * 0.5,
        knob_w,
        knob_h,
    );
    let radius = knob_h.min(knob_w) * 0.5;
    let liquid = look.morph.clamp(0.0, 1.0);
    let lens_source = (liquid > 0.0).then(|| LensSource::capture(canvas, knob));
    if !look.dimmed && look.hovered && liquid < 0.05 {
        canvas.fill_rounded_rect(
            RectF::new(knob.x - 1.5 * s, knob.y - 1.5 * s, knob.width + 3.0 * s, knob.height + 3.0 * s),
            radius + 1.5 * s,
            with_alpha(tokens.primary, 0.08),
        );
    }
    if !look.dimmed && look.focused {
        canvas.focus_ring(knob, radius, with_alpha(tokens.blue, 0.75), s);
    }
    canvas.draw_rounded_shadow(
        knob,
        radius,
        (3.0 + 3.0 * liquid) * s,
        (1.0 - 0.5 * liquid) * s,
        with_alpha(0xFF_000000, 0.26 * (1.0 - liquid) + 0.035 * liquid),
    );
    if let Some(source) = lens_source {
        liquid_lens(canvas, knob, source, s, glass, tokens.dark);
    }
    let solid = (1.0 - liquid).powf(1.6);
    canvas.fill_rounded_rect(knob, radius, with_alpha(tokens.knob, solid));
    canvas.stroke_rounded_rect_specular(
        knob,
        radius,
        with_alpha(0xFF_FFFFFF, 0.55 - 0.25 * liquid),
        with_alpha(0xFF_000000, 0.14 * solid + 0.04),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn knob_physics_swells_stretches_and_settles_idle() {
        let mut knob = KnobPhysics::default();
        let start = Instant::now();
        for i in 0..40 {
            let t = start + Duration::from_millis(i * 8);
            knob.track_pointer(t, i as f32 * 8.0);
            knob.step(t, Some(7u8), 1.0);
        }
        let m = knob.motion().expect("active while dragging");
        assert!(m.morph > 0.8);
        assert!(m.stretch > 0.02);

        for i in 40..300 {
            let t = start + Duration::from_millis(i * 8);
            knob.step(t, None, 1.0);
        }
        assert!(!knob.is_moving());
        assert!(knob.motion().is_none());
    }

    #[test]
    fn knob_reduced_motion_never_morphs_or_requests_frames() {
        let mut knob = KnobPhysics::default();
        knob.set_reduced_motion(true);
        let now = Instant::now();
        knob.track_pointer(now, 40.0);
        assert!(!knob.step(now, Some(3u8), 1.0));
        assert!(!knob.is_moving());
        assert!(knob.motion().is_none());
    }
}

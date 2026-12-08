//! The iOS 26 / Tahoe Liquid Glass switch: its size, how it is drawn and the springs behind it.

use std::time::Instant;

use finder_render::primitives::Canvas;
use shell_core::GlassProfile;
use shell_ui::RectF;

use super::glass::{LensSource, liquid_lens};
use super::paint::{blend_straight, inset_rect, with_alpha};
use super::palette::Palette;
use super::spring;

// A capsule track holding a capsule knob, in DIPs.
pub(crate) const TRACK_WIDTH: f32 = 50.0;
pub(crate) const TRACK_HEIGHT: f32 = 24.0;
pub(crate) const KNOB_WIDTH: f32 = 30.0;
pub(crate) const KNOB_HEIGHT: f32 = 20.0;
pub(crate) const INSET: f32 = 2.0;
/// How far the knob's centre travels from off to on.
pub(crate) const TRAVEL: f32 = TRACK_WIDTH - INSET * 2.0 - KNOB_WIDTH;

/// Spring-driven state of the switch being pressed, dragged or flipped. `K` names the switch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SwitchMotion<K> {
    pub control: K,
    /// Knob position: 0 = off, 1 = on; overshoots a little as it lands.
    pub position: f32,
    /// 0 = solid white knob, 1 = Liquid Glass lens.
    pub morph: f32,
    /// Squash and stretch along the travel: positive is wider and flatter.
    pub stretch: f32,
}

/// How one switch is drawn this frame.
#[derive(Clone, Copy)]
pub(crate) struct SwitchLook {
    /// 0 = off, 1 = on.
    pub(crate) position: f32,
    /// 0 = solid knob, 1 = Liquid Glass lens.
    pub(crate) morph: f32,
    pub(crate) stretch: f32,
    pub(crate) hovered: bool,
    pub(crate) focused: bool,
    pub(crate) dimmed: bool,
}

/// The iOS 26 Liquid Glass switch: a capsule knob on a capsule track. Pressed (or flipping)
/// the knob swells past the track into a clear lens that bends the track under it, stretches
/// as it travels, and condenses back into a solid white knob where it lands.
pub(crate) fn draw_switch(
    canvas: &mut Canvas<'_>,
    track: RectF,
    look: SwitchLook,
    glass: GlassProfile,
    dark: bool,
    palette: &Palette,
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
        (palette.switch_off_hover, palette.blue_hover)
    } else {
        (palette.switch_off, palette.blue)
    };
    let track_color = blend_straight(off, on, fill);
    let track_color = if dimmed {
        with_alpha(track_color, 0.45)
    } else {
        track_color
    };
    let radius = track.height * 0.5;
    if focused {
        canvas.fill_rounded_rect(
            inset_rect(track, -3.0 * s),
            radius + 3.0 * s,
            with_alpha(palette.blue, 0.45),
        );
    }
    canvas.fill_rounded_rect(track, radius, track_color);

    let inset = INSET * s;
    let base_w = KNOB_WIDTH * s;
    let center_x = track.x + inset + base_w * 0.5 + TRAVEL * s * position.clamp(-0.08, 1.08);
    let grow = morph.max(-0.15);
    let stretch = stretch.clamp(-0.2, 0.3);
    // Swells taller than the track (its edges then bend through the glass) but stays short
    // of its ends, so the track still frames it.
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
    // The lens bends the track as drawn, before the knob's own shadow lands on it.
    let lens_source = (liquid > 0.0).then(|| LensSource::capture(canvas, knob));
    canvas.draw_rounded_shadow(
        knob,
        knob_radius,
        (2.5 + 3.5 * liquid) * s,
        (1.0 - 0.5 * liquid) * s,
        with_alpha(0xFF_000000, 0.24 * (1.0 - liquid) + 0.05 * liquid),
    );
    if let Some(source) = lens_source {
        liquid_lens(canvas, knob, source, s, glass, dark);
    }
    let solid = (1.0 - liquid).powf(1.6) * if dimmed { 0.7 } else { 1.0 };
    canvas.fill_rounded_rect(knob, knob_radius, with_alpha(palette.knob, solid));
    canvas.stroke_rounded_rect_specular(
        knob,
        knob_radius,
        with_alpha(0xFF_FFFFFF, 0.6 - 0.2 * liquid),
        with_alpha(0xFF_000000, 0.10 * solid + 0.05),
    );
}

/// Springs behind the Liquid Glass switch (iOS 26): pressed, the knob swells into a lens;
/// it can be dragged across; flipped, it slides over with a small overshoot while still
/// glass, then condenses back into a solid knob.
pub(crate) struct SwitchPhysics<K> {
    pub(crate) control: Option<K>,
    /// 0 = off, 1 = on.
    pub(crate) position: f32,
    pub(crate) velocity: f32,
    pub(crate) morph: f32,
    pub(crate) morph_velocity: f32,
    pub(crate) pressed: bool,
    /// Where the press began (pointer x, knob position) when it began on the switch itself,
    /// so the knob can be dragged.
    pub(crate) grab: Option<(f32, f32)>,
    pub(crate) dragged: bool,
    pub(crate) last_step: Option<Instant>,
}

impl<K: Copy + PartialEq> SwitchPhysics<K> {
    pub(crate) const SETTLE: f32 = 0.004;
    /// Pointer travel (in DIPs) before a press becomes a drag.
    pub(crate) const DRAG_SLOP: f32 = 3.0;

    /// Takes over `control`, starting from where its knob is drawn now.
    pub(crate) fn begin(&mut self, control: K, on: bool) {
        if self.control != Some(control) {
            *self = Self {
                control: Some(control),
                position: if on { 1.0 } else { 0.0 },
                ..Self::default()
            };
        }
    }

    pub(crate) fn press(&mut self, control: K, on: bool, grab_x: Option<f32>) {
        self.begin(control, on);
        self.pressed = true;
        self.dragged = false;
        self.grab = grab_x.map(|x| (x, self.position));
    }

    /// Follows the pointer while the knob is held. `travel` is the knob's run in pixels.
    pub(crate) fn drag(&mut self, x: f32, travel: f32, scale: f32) -> bool {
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

    /// The press ends: `Some(on)` when it was a drag, which decides by where the knob was
    /// let go; `None` for a click.
    pub(crate) fn release(&mut self) -> Option<bool> {
        let dragged = std::mem::take(&mut self.dragged).then_some(self.position >= 0.5);
        self.pressed = false;
        self.grab = None;
        dragged
    }

    pub(crate) fn cancel(&mut self) {
        self.pressed = false;
        self.dragged = false;
        self.grab = None;
    }

    pub(crate) fn morph_target(&self, target: f32) -> f32 {
        // Glass while held and while it travels; solid once it has landed.
        if self.pressed || (self.position - target).abs() > 0.12 {
            1.0
        } else {
            0.0
        }
    }

    /// A switch stays live from press (or flip) until `step` finds it settled, except while
    /// it is held still: then only a drag or the release (both repaint) wakes it again.
    pub(crate) fn is_moving(&self) -> bool {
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

    /// Integrates to `now` toward `on`. Returns whether the knob changed.
    pub(crate) fn step(&mut self, now: Instant, on: Option<bool>) -> bool {
        let (Some(_), Some(on)) = (self.control, on) else {
            *self = Self::default();
            return false;
        };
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
                spring(
                    &mut self.position,
                    &mut self.velocity,
                    target,
                    260.0,
                    0.68,
                    h,
                );
            }
            let goal = self.morph_target(target);
            spring(
                &mut self.morph,
                &mut self.morph_velocity,
                goal,
                420.0,
                0.62,
                h,
            );
        }
        if !self.pressed && self.settled(target) {
            *self = Self::default();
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

    pub(crate) fn settled(&self, target: f32) -> bool {
        (self.position - target).abs() < Self::SETTLE
            && self.velocity.abs() < 0.01
            && self.morph.abs() < Self::SETTLE
            && self.morph_velocity.abs() < 0.01
    }

    pub(crate) fn motion(&self) -> Option<SwitchMotion<K>> {
        self.control.map(|control| SwitchMotion {
            control,
            position: self.position,
            morph: self.morph,
            // Leans into the travel like a drop of liquid.
            stretch: (self.velocity.abs() * 0.035).min(0.3),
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
        }
    }
}

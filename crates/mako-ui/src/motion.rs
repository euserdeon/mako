//! Unified damped springs and smooth scrolling with deterministic 0%-idle settling.

/// Parameters for a damped second-order spring (`zeta < 1.0` overshoots).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringSpec {
    pub stiffness: f32,
    pub zeta: f32,
    pub pos_eps: f32,
    pub vel_eps: f32,
}

impl SpringSpec {
    /// Switch track/knob slide (slight playful overshoot).
    pub const SWITCH_POSITION: Self = Self {
        stiffness: 260.0,
        zeta: 0.68,
        pos_eps: 0.004,
        vel_eps: 0.01,
    };
    /// Liquid Glass knob morph (solid ↔ refracting lens).
    pub const LIQUID_MORPH: Self = Self {
        stiffness: 420.0,
        zeta: 0.62,
        pos_eps: 0.002,
        vel_eps: 0.01,
    };
    /// Drag-velocity squash/stretch (near critically damped).
    pub const LIQUID_STRETCH: Self = Self {
        stiffness: 320.0,
        zeta: 0.80,
        pos_eps: 0.002,
        vel_eps: 0.01,
    };
    /// Gliding sidebar & menu hover/selection pills (matches `glass_menu` feel).
    pub const SIDEBAR_PILL: Self = Self {
        stiffness: 880.0,
        zeta: 0.978,
        pos_eps: 0.3,
        vel_eps: 2.0,
    };
    /// Smooth content scroll (Finder / Settings / Calendar).
    pub const SMOOTH_SCROLL: Self = Self {
        stiffness: 340.0,
        zeta: 0.976,
        pos_eps: 0.35,
        vel_eps: 1.5,
    };
    /// Standard interactive UI hover / press / toggle pop.
    pub const CONTROL_POP: Self = Self {
        stiffness: 520.0,
        zeta: 0.78,
        pos_eps: 0.002,
        vel_eps: 0.01,
    };
}

/// One semi-implicit Euler step of a damped spring (`zeta < 1` overshoots).
#[inline]
pub fn spring_step(x: &mut f32, v: &mut f32, target: f32, stiffness: f32, zeta: f32, dt: f32) {
    let damping = 2.0 * zeta * stiffness.sqrt();
    *v += (stiffness * (target - *x) - damping * *v) * dt;
    *x += *v * dt;
}

/// Advances a damped spring across `dt` using `1/240s` sub-steps (clamped at `1/30s`) so it
/// stays unconditionally stable across 60 Hz, 120 Hz, and 240 Hz displays.
#[inline]
pub fn spring_substep(x: &mut f32, v: &mut f32, target: f32, stiffness: f32, zeta: f32, dt: f32) {
    let mut left = dt.clamp(0.0, 1.0 / 30.0);
    while left > 0.0 {
        let h = left.min(1.0 / 240.0);
        left -= h;
        spring_step(x, v, target, stiffness, zeta, h);
    }
}

/// Self-contained 1D damped spring that snaps cleanly to `target` once settled (0% idle cost).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DampedSpring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub spec: SpringSpec,
}

impl DampedSpring {
    pub const fn new(initial: f32, spec: SpringSpec) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            spec,
        }
    }

    #[inline]
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    #[inline]
    pub fn snap(&mut self, value: f32) {
        self.value = value;
        self.target = value;
        self.velocity = 0.0;
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        (self.value - self.target).abs() <= self.spec.pos_eps
            && self.velocity.abs() <= self.spec.vel_eps
    }

    #[inline]
    pub fn is_moving(&self) -> bool {
        !self.is_settled()
    }

    /// Steps by `dt` seconds. Returns `true` if the value changed (caller should repaint).
    pub fn step(&mut self, dt: f32) -> bool {
        if self.is_settled() {
            let changed = self.value != self.target || self.velocity != 0.0;
            self.value = self.target;
            self.velocity = 0.0;
            return changed;
        }
        let before = self.value;
        spring_substep(
            &mut self.value,
            &mut self.velocity,
            self.target,
            self.spec.stiffness,
            self.spec.zeta,
            dt,
        );
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return true;
        }
        (self.value - before).abs() > 1e-6 || self.is_moving()
    }
}

/// Critically-damped smooth scroll controller with auto-fading overlay scrollbar alpha.
#[derive(Debug, Clone)]
pub struct SmoothScroller {
    spring: DampedSpring,
    pub max_offset: f32,
    pub scrollbar_alpha: f32,
    fade_hold_secs: f32,
}

impl Default for SmoothScroller {
    fn default() -> Self {
        Self::new()
    }
}

impl SmoothScroller {
    pub fn new() -> Self {
        Self {
            spring: DampedSpring::new(0.0, SpringSpec::SMOOTH_SCROLL),
            max_offset: 0.0,
            scrollbar_alpha: 0.0,
            fade_hold_secs: 0.0,
        }
    }

    #[inline]
    pub fn offset(&self) -> f32 {
        self.spring.value
    }

    #[inline]
    pub fn target(&self) -> f32 {
        self.spring.target
    }

    pub fn set_bounds(&mut self, content_size: f32, viewport_size: f32) {
        self.max_offset = (content_size - viewport_size).max(0.0);
        let clamped_target = self.spring.target.clamp(0.0, self.max_offset);
        self.spring.target = clamped_target;
        self.spring.value = self.spring.value.clamp(0.0, self.max_offset);
    }

    pub fn jump_to(&mut self, offset: f32) {
        let clamped = offset.clamp(0.0, self.max_offset);
        self.spring.snap(clamped);
    }

    pub fn scroll_by(&mut self, delta: f32) {
        if self.max_offset <= 0.5 {
            return;
        }
        self.spring.target = (self.spring.target + delta).clamp(0.0, self.max_offset);
        self.scrollbar_alpha = 1.0;
        self.fade_hold_secs = 0.85;
    }

    pub fn set_immediate(&mut self, offset: f32) {
        self.jump_to(offset);
    }

    pub fn ensure_visible(&mut self, item_start: f32, item_end: f32, viewport_size: f32) {
        if viewport_size <= 1.0 {
            return;
        }
        let cur = self.spring.target;
        if item_start < cur {
            self.spring.target = item_start.clamp(0.0, self.max_offset);
            self.scrollbar_alpha = 1.0;
            self.fade_hold_secs = 0.65;
        } else if item_end > cur + viewport_size {
            self.spring.target = (item_end - viewport_size).clamp(0.0, self.max_offset);
            self.scrollbar_alpha = 1.0;
            self.fade_hold_secs = 0.65;
        }
    }

    pub fn is_animating(&self) -> bool {
        self.spring.is_moving() || self.fade_hold_secs > 0.0 || self.scrollbar_alpha > 0.01
    }

    /// Advances scroll & scrollbar fade by `dt` seconds. Returns `true` while still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        let prev_val = self.spring.value;
        let spring_moving = if self.spring.is_moving() {
            self.spring.step(dt);
            self.spring.value = self.spring.value.clamp(0.0, self.max_offset);
            self.spring.is_moving() || (self.spring.value - prev_val).abs() > 0.05
        } else {
            false
        };

        let mut fading = false;
        if self.fade_hold_secs > 0.0 {
            self.fade_hold_secs = (self.fade_hold_secs - dt).max(0.0);
            fading = self.max_offset > 0.5;
        } else if !spring_moving && self.scrollbar_alpha > 0.01 {
            self.scrollbar_alpha = (self.scrollbar_alpha - dt * 2.4).max(0.0);
            fading = self.scrollbar_alpha > 0.01;
        } else if self.scrollbar_alpha <= 0.01 {
            self.scrollbar_alpha = 0.0;
        }

        spring_moving || fading
    }

    /// Alias for [`Self::step`].
    pub fn tick(&mut self, dt: f32) -> bool {
        self.step(dt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damped_spring_converges_and_reaches_zero_idle() {
        let mut s = DampedSpring::new(0.0, SpringSpec::SWITCH_POSITION);
        s.set_target(1.0);
        assert!(s.is_moving());
        for _ in 0..240 {
            s.step(1.0 / 120.0);
        }
        assert!(s.is_settled());
        assert_eq!(s.value, 1.0);
        assert_eq!(s.velocity, 0.0);
        assert!(!s.step(1.0 / 120.0));
    }

    #[test]
    fn smooth_scroller_settles_and_fades_to_idle() {
        let mut scroller = SmoothScroller::new();
        scroller.set_bounds(2000.0, 400.0);
        scroller.scroll_by(180.0);
        assert!(scroller.is_animating());
        for _ in 0..360 {
            scroller.tick(1.0 / 120.0);
        }
        assert!(!scroller.is_animating());
        assert!((scroller.offset() - 180.0).abs() < 0.01);
        assert_eq!(scroller.scrollbar_alpha, 0.0);
    }
}

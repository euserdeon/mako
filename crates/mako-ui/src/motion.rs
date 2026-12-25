//! Unified damped springs and smooth scrolling with deterministic 0%-idle settling.

/// Motion accessibility preference for springs and liquid morph transitions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionPreference {
    /// Full spring physics and Liquid Glass morphs.
    #[default]
    Full,
    /// Replaces springs and liquid morphs with immediate settles to respect reduced-motion
    /// preferences (OS `SPI_GETCLIENTAREAANIMATION` or `Appearance::reduce_motion`).
    Reduced,
}

impl MotionPreference {
    #[inline]
    pub const fn from_reduced(reduced: bool) -> Self {
        if reduced { Self::Reduced } else { Self::Full }
    }

    #[inline]
    pub const fn is_reduced(self) -> bool {
        matches!(self, Self::Reduced)
    }
}

/// The curve through `(x1, y1)` and `(x2, y2)` that CSS and Core Animation time with, at `u`.
pub fn bezier(x1: f32, y1: f32, x2: f32, y2: f32, u: f32) -> f32 {
    if u <= 0.0 || u >= 1.0 {
        return u.clamp(0.0, 1.0);
    }
    let at = |a: f32, b: f32, t: f32| 3.0 * (1.0 - t).powi(2) * t * a + 3.0 * (1.0 - t) * t * t * b + t * t * t;
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..20 {
        let mid = (low + high) * 0.5;
        if at(x1, x2, mid) < u { low = mid } else { high = mid }
    }
    at(y1, y2, (low + high) * 0.5)
}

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
    /// Critically-damped desktop icon/label glide (no overshoot).
    pub const DESKTOP_GLIDE: Self = Self {
        stiffness: 225.0,
        zeta: 1.0,
        pos_eps: 0.04,
        vel_eps: 1.0,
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
        self.step_with_motion(dt, MotionPreference::Full)
    }

    /// Steps by `dt` seconds honoring `motion`. Under [`MotionPreference::Reduced`], snaps
    /// immediately to `target` with zero velocity and settles to 0% idle.
    pub fn step_with_motion(&mut self, dt: f32, motion: MotionPreference) -> bool {
        if motion.is_reduced() {
            let changed = self.value != self.target || self.velocity != 0.0;
            self.value = self.target;
            self.velocity = 0.0;
            return changed;
        }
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

/// Two turns of the wheel closer than this, in seconds, are one movement.
const SAME_TURN: f32 = 0.2;
/// The slowest a scroll goes near its end, in pixels a second: one a frame at 120 Hz. Below it the
/// last pixels come one by one, at uneven times.
const END_SPEED: f32 = 120.0;
/// How far from the end that holds, in pixels.
const END_REACH: f32 = 8.0;

/// Critically-damped smooth scroll controller with auto-fading overlay scrollbar alpha.
///
/// A wheel comes in notches. Each one, added to the spring's target at once, has the speed go up
/// and down with it, and a slow turn all but stops between two. So the target goes to where the
/// wheel sent it at the wheel's own pace, and the spring follows an even flow.
#[derive(Debug, Clone)]
pub struct SmoothScroller {
    spring: DampedSpring,
    /// Where the scroll ends; the spring's target is on its way there.
    goal: f32,
    /// How fast the spring's target goes to `goal`, in pixels a second.
    flow: f32,
    /// The seconds since the last notch, and from one to the next on this turn of the wheel.
    since_notch: f32,
    pace: f32,
    pub max_offset: f32,
    pub scrollbar_alpha: f32,
    fade_hold_secs: f32,
    reduced_motion: bool,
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
            goal: 0.0,
            flow: 0.0,
            since_notch: SAME_TURN,
            pace: 0.0,
            max_offset: 0.0,
            scrollbar_alpha: 0.0,
            fade_hold_secs: 0.0,
            reduced_motion: false,
        }
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.go_to(self.goal.clamp(0.0, self.max_offset));
        }
    }

    #[inline]
    pub const fn reduced_motion(&self) -> bool {
        self.reduced_motion
    }

    #[inline]
    pub fn offset(&self) -> f32 {
        self.spring.value
    }

    #[inline]
    pub fn target(&self) -> f32 {
        self.goal
    }

    /// Sends the spring all the way to `offset` at once, or is there already without motion.
    fn go_to(&mut self, offset: f32) {
        self.goal = offset;
        self.flow = 0.0;
        if self.reduced_motion {
            self.spring.snap(offset);
        } else {
            self.spring.target = offset;
        }
    }

    pub fn set_bounds(&mut self, content_size: f32, viewport_size: f32) {
        self.max_offset = (content_size - viewport_size).max(0.0);
        self.goal = self.goal.clamp(0.0, self.max_offset);
        self.spring.target = self.spring.target.clamp(0.0, self.max_offset);
        self.spring.value = self.spring.value.clamp(0.0, self.max_offset);
    }

    pub fn jump_to(&mut self, offset: f32) {
        self.goal = offset.clamp(0.0, self.max_offset);
        self.flow = 0.0;
        self.spring.snap(self.goal);
    }

    pub fn scroll_by(&mut self, delta: f32) {
        if self.max_offset <= 0.5 {
            return;
        }
        let next = (self.goal + delta).clamp(0.0, self.max_offset);
        self.pace = if self.since_notch >= SAME_TURN {
            0.0
        } else if self.pace <= 0.0 {
            self.since_notch
        } else {
            // No hand turns a wheel evenly: the pace is what the last few notches had.
            self.pace + (self.since_notch - self.pace) * 0.3
        };
        self.since_notch = 0.0;
        let turns_back = (next - self.goal) * (self.goal - self.spring.value) < 0.0;
        if self.reduced_motion || self.pace <= 0.0 || turns_back {
            self.go_to(next);
        } else {
            self.goal = next;
            // A little more than one notch lasts, so that the next one finds it still going.
            self.flow = (next - self.spring.target).abs() / (self.pace * 1.15);
        }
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
        let cur = self.goal;
        let next = if item_start < cur {
            Some(item_start.clamp(0.0, self.max_offset))
        } else if item_end > cur + viewport_size {
            Some((item_end - viewport_size).clamp(0.0, self.max_offset))
        } else {
            None
        };
        if let Some(target) = next {
            self.go_to(target);
            self.scrollbar_alpha = 1.0;
            self.fade_hold_secs = 0.65;
        }
    }

    pub fn is_animating(&self) -> bool {
        self.is_scrolling() || self.fade_hold_secs > 0.0 || self.scrollbar_alpha > 0.01
    }

    /// Whether the content still goes somewhere, and not only the scrollbar fades.
    pub fn is_scrolling(&self) -> bool {
        self.spring.is_moving() || self.spring.target != self.goal
    }

    /// Moves the content by one frame.
    fn glide(&mut self, dt: f32) {
        let to_goal = self.goal - self.spring.target;
        if to_goal.abs() <= self.flow * dt || self.flow <= 0.0 {
            self.spring.target = self.goal;
        } else {
            self.spring.target += to_goal.signum() * self.flow * dt;
        }
        let from = self.spring.value;
        self.spring.step(dt);
        let left = self.goal - from;
        let least = END_SPEED * dt;
        if self.spring.target == self.goal
            && left.abs() <= END_REACH
            && (self.spring.value - from) * left.signum() < least
        {
            if left.abs() <= least {
                self.spring.snap(self.goal);
            } else {
                self.spring.value = from + left.signum() * least;
                self.spring.velocity = left.signum() * END_SPEED;
            }
        }
    }

    /// Advances scroll & scrollbar fade by `dt` seconds. Returns `true` while still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.0, 0.05);
        let prev_val = self.spring.value;
        self.since_notch = (self.since_notch + dt).min(SAME_TURN);
        let spring_moving = if self.is_scrolling() {
            self.glide(dt);
            self.spring.value = self.spring.value.clamp(0.0, self.max_offset);
            self.is_scrolling() || (self.spring.value - prev_val).abs() > 0.05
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

    /// Turns the wheel once each `gap` seconds and returns how much the speed goes up and down on
    /// the way, as a part of the speed.
    fn unevenness(gap: f32) -> f32 {
        let mut scroller = SmoothScroller::new();
        scroller.set_bounds(100_000.0, 400.0);
        let (dt, mut speeds) = (1.0 / 120.0, Vec::new());
        let (mut now, mut next) = (0.0, 0.0);
        while now < gap * 24.0 {
            if now >= next {
                scroller.scroll_by(68.0);
                next += gap;
            }
            let before = scroller.offset();
            scroller.step(dt);
            now += dt;
            if now > gap * 8.0 {
                speeds.push(scroller.offset() - before);
            }
        }
        let mean = speeds.iter().sum::<f32>() / speeds.len() as f32;
        let spread = speeds.iter().map(|speed| (speed - mean).powi(2)).sum::<f32>() / speeds.len() as f32;
        spread.sqrt() / mean
    }

    #[test]
    fn a_wheel_that_turns_slowly_scrolls_without_stopping_at_each_notch() {
        for gap in [0.03, 0.05, 0.08, 0.12, 0.16] {
            let uneven = unevenness(gap);
            assert!(uneven < 0.05, "{uneven} with a notch each {gap} s");
        }
    }

    #[test]
    fn a_scroll_ends_in_even_steps() {
        for delta in [68.0f32, -68.0, 3.0] {
            let mut scroller = SmoothScroller::new();
            scroller.set_bounds(2000.0, 400.0);
            scroller.jump_to(500.0);
            scroller.scroll_by(delta);
            let mut steps = Vec::new();
            for _ in 0..120 {
                let before = scroller.offset().round();
                scroller.step(1.0 / 120.0);
                steps.push((scroller.offset().round() - before) * delta.signum());
            }
            let last = steps.iter().rposition(|step| *step != 0.0).unwrap();
            assert!(steps[..=last].iter().skip(1).all(|step| *step >= 1.0), "{delta}: {:?}", &steps[..=last]);
            assert_eq!(scroller.offset(), 500.0 + delta);
        }
    }

    #[test]
    fn a_scroll_stays_within_the_content_and_turns_back_at_once() {
        let mut scroller = SmoothScroller::new();
        scroller.set_bounds(600.0, 400.0);
        for _ in 0..20 {
            scroller.scroll_by(68.0);
            for _ in 0..6 {
                scroller.step(1.0 / 120.0);
                assert!((0.0..=200.0).contains(&scroller.offset()));
            }
        }
        assert_eq!(scroller.target(), 200.0);
        scroller.scroll_by(-68.0);
        assert_eq!(scroller.target(), 132.0);
        let before = scroller.offset();
        for _ in 0..8 {
            scroller.step(1.0 / 120.0);
        }
        assert!(scroller.offset() < before);
        // The content got shorter on the way.
        scroller.set_bounds(450.0, 400.0);
        assert_eq!(scroller.target(), 50.0);
        for _ in 0..240 {
            scroller.step(1.0 / 120.0);
        }
        assert_eq!(scroller.offset(), 50.0);
        assert!(!scroller.is_animating());
    }

    #[test]
    fn reduced_motion_snaps_springs_and_scroll_immediately() {
        let mut s = DampedSpring::new(0.0, SpringSpec::CONTROL_POP);
        s.set_target(1.0);
        assert!(s.step_with_motion(1.0 / 120.0, MotionPreference::Reduced));
        assert_eq!(s.value, 1.0);
        assert_eq!(s.velocity, 0.0);
        assert!(s.is_settled());
        assert!(!s.step_with_motion(1.0 / 120.0, MotionPreference::Reduced));

        let mut scroller = SmoothScroller::new();
        scroller.set_bounds(1000.0, 200.0);
        scroller.set_reduced_motion(true);
        scroller.scroll_by(120.0);
        assert_eq!(scroller.offset(), 120.0);
    }
}

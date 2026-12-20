//! Viscous Liquid Glass spring animations for Mako Window Chrome traffic lights.
//!
//! Zero heap allocations, zero external dependencies, and automatic settle detection so both
//! native Mako apps (`DwmVsyncPacer`) and the third-party Win32 decorator DLL drop straight
//! back to `0.00%` idle CPU the instant transitions settle (~180 ms).

use crate::spec::TrafficLightKind;
use crate::state::WindowChromeState;

/// Critically/slightly-underdamped viscous 1D spring matching Tidal Glass motion craft (`zeta ~= 0.86`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChromeSpring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub omega: f32,
    pub zeta: f32,
}

impl ChromeSpring {
    #[inline]
    pub const fn new(initial: f32, omega: f32, zeta: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
            omega,
            zeta,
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
    pub fn is_active(&self) -> bool {
        (self.target - self.value).abs() > 0.0025 || self.velocity.abs() > 0.015
    }

    /// Semi-implicit Euler integration with sub-stepping for unconditional stability at any `dt`.
    pub fn step(&mut self, dt: f32) -> bool {
        if !self.is_active() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let dt_clamped = dt.clamp(0.001, 0.05);
        let substeps = if dt_clamped > 0.016 { 2 } else { 1 };
        let h = dt_clamped / substeps as f32;
        let k = self.omega * self.omega;
        let c = 2.0 * self.zeta * self.omega;

        for _ in 0..substeps {
            let accel = k * (self.target - self.value) - c * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }

        if !self.is_active() {
            self.value = self.target;
            self.velocity = 0.0;
            false
        } else {
            true
        }
    }
}

/// Per-frame animation snapshot consumed directly by `render_traffic_lights_animated`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChromeAnimSnapshot {
    /// Per-button glyph reveal progress `[0.0, 1.0]` (drives fade + micro zoom-in `0.70 -> 1.0`).
    pub glyph_t: [f32; 3],
    /// Per-button physical orb scale (`~1.06` hover, `~0.91` pressed, `1.0` idle/disabled).
    pub button_scale: [f32; 3],
    /// Per-button pressed depth `[0.0, 1.0]`.
    pub press_t: [f32; 3],
    /// Per-button disabled frosted glass blend `[0.0, 1.0]` (independent of window focus).
    pub disabled_t: [f32; 3],
    /// Window focus/active color vibrancy `[0.0, 1.0]` (`1.0` when focused or group hovered).
    pub active_color_t: f32,
    /// Subtle meniscus specular sweep angle in radians (`-0.32..+0.32`).
    pub glare_angle: f32,
}

impl ChromeAnimSnapshot {
    /// Builds an instant (non-animated) snapshot directly from a `WindowChromeState`.
    pub const fn from_state(state: &WindowChromeState) -> Self {
        let show = state.show_glyphs();
        let active = if state.focused || show { 1.0 } else { 0.0 };

        let mut glyph_t = [0.0; 3];
        let mut button_scale = [1.0; 3];
        let mut press_t = [0.0; 3];
        let mut disabled_t = [0.0; 3];

        let mut i = 0;
        while i < 3 {
            let kind = TrafficLightKind::ALL[i];
            if !state.capabilities.is_enabled(kind) {
                disabled_t[i] = 1.0;
            } else {
                let is_pressed = matches!(state.pressed, Some(p) if p as u8 == kind as u8)
                    && matches!(state.hovered, Some(h) if h as u8 == kind as u8);
                let is_hovered = matches!(state.hovered, Some(h) if h as u8 == kind as u8);
                if show {
                    glyph_t[i] = 1.0;
                }
                if is_pressed {
                    press_t[i] = 1.0;
                    button_scale[i] = 0.91;
                } else if is_hovered {
                    button_scale[i] = 1.06;
                }
            }
            i += 1;
        }

        let glare_angle = match state.hovered {
            Some(TrafficLightKind::Close) => -0.26,
            Some(TrafficLightKind::Minimize) => 0.0,
            Some(TrafficLightKind::Maximize) => 0.26,
            None => 0.0,
        };

        Self {
            glyph_t,
            button_scale,
            press_t,
            disabled_t,
            active_color_t: active,
            glare_angle,
        }
    }
}

/// Stateful spring animation controller for Mako traffic lights.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChromeAnimation {
    glyph_t: [ChromeSpring; 3],
    glyph_delay: [f32; 3],
    button_scale: [ChromeSpring; 3],
    press_t: [ChromeSpring; 3],
    disabled_t: [ChromeSpring; 3],
    active_color_t: ChromeSpring,
    glare_angle: ChromeSpring,
    last_show_glyphs: bool,
    reduced_motion: bool,
}

impl Default for ChromeAnimation {
    fn default() -> Self {
        Self::from_state(&WindowChromeState::default())
    }
}

impl ChromeAnimation {
    /// Initializes all springs snapped to `state` with zero startup animation.
    pub fn from_state(state: &WindowChromeState) -> Self {
        let snap = ChromeAnimSnapshot::from_state(state);
        Self {
            glyph_t: [
                ChromeSpring::new(snap.glyph_t[0], 30.0, 0.86),
                ChromeSpring::new(snap.glyph_t[1], 30.0, 0.86),
                ChromeSpring::new(snap.glyph_t[2], 30.0, 0.86),
            ],
            glyph_delay: [0.0; 3],
            button_scale: [
                ChromeSpring::new(snap.button_scale[0], 36.0, 0.84),
                ChromeSpring::new(snap.button_scale[1], 36.0, 0.84),
                ChromeSpring::new(snap.button_scale[2], 36.0, 0.84),
            ],
            press_t: [
                ChromeSpring::new(snap.press_t[0], 42.0, 0.88),
                ChromeSpring::new(snap.press_t[1], 42.0, 0.88),
                ChromeSpring::new(snap.press_t[2], 42.0, 0.88),
            ],
            disabled_t: [
                ChromeSpring::new(snap.disabled_t[0], 26.0, 0.90),
                ChromeSpring::new(snap.disabled_t[1], 26.0, 0.90),
                ChromeSpring::new(snap.disabled_t[2], 26.0, 0.90),
            ],
            active_color_t: ChromeSpring::new(snap.active_color_t, 24.0, 0.90),
            glare_angle: ChromeSpring::new(snap.glare_angle, 22.0, 0.85),
            last_show_glyphs: state.show_glyphs(),
            reduced_motion: false,
        }
    }

    /// Snaps all springs immediately to their targets when reduced motion is enabled.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.snap_to_targets();
        }
    }

    /// Snaps every spring to its current target with zero velocity and no cascade delay.
    pub fn snap_to_targets(&mut self) {
        for i in 0..3 {
            self.glyph_delay[i] = 0.0;
            self.glyph_t[i].snap(self.glyph_t[i].target);
            self.button_scale[i].snap(self.button_scale[i].target);
            self.press_t[i].snap(self.press_t[i].target);
            self.disabled_t[i].snap(self.disabled_t[i].target);
        }
        self.active_color_t.snap(self.active_color_t.target);
        self.glare_angle.snap(self.glare_angle.target);
    }

    /// Updates spring targets from the latest `WindowChromeState`.
    ///
    /// Applies a subtle ~18 ms cascade ripple across the 3 buttons when glyphs begin revealing.
    pub fn sync_targets(&mut self, state: &WindowChromeState) {
        let show = state.show_glyphs();
        let entering_glyphs = show && !self.last_show_glyphs;
        self.last_show_glyphs = show;

        let anchor_idx: i32 = match state.hovered {
            Some(TrafficLightKind::Close) => 0,
            Some(TrafficLightKind::Minimize) => 1,
            Some(TrafficLightKind::Maximize) => 2,
            None => 0,
        };

        for (i, kind) in TrafficLightKind::ALL.iter().copied().enumerate() {
            let enabled = state.capabilities.is_enabled(kind);
            self.disabled_t[i].set_target(if enabled { 0.0 } else { 1.0 });

            if !enabled {
                self.glyph_t[i].set_target(0.0);
                self.glyph_delay[i] = 0.0;
                self.button_scale[i].set_target(1.0);
                self.press_t[i].set_target(0.0);
                continue;
            }

            if show {
                if entering_glyphs {
                    let dist = (i as i32 - anchor_idx).unsigned_abs() as f32;
                    self.glyph_delay[i] = dist * 0.018;
                }
                self.glyph_t[i].set_target(1.0);
            } else {
                self.glyph_delay[i] = 0.0;
                self.glyph_t[i].set_target(0.0);
            }

            let is_pressed = state.pressed == Some(kind) && state.hovered == Some(kind);
            let is_hovered = state.hovered == Some(kind);
            if is_pressed {
                self.button_scale[i].set_target(0.91);
                self.press_t[i].set_target(1.0);
            } else if is_hovered {
                self.button_scale[i].set_target(1.06);
                self.press_t[i].set_target(0.0);
            } else {
                self.button_scale[i].set_target(1.0);
                self.press_t[i].set_target(0.0);
            }
        }

        self.active_color_t
            .set_target(if state.focused || show { 1.0 } else { 0.0 });

        let target_angle = match state.hovered {
            Some(TrafficLightKind::Close) if state.capabilities.closable => -0.28,
            Some(TrafficLightKind::Minimize) if state.capabilities.minimizable => 0.0,
            Some(TrafficLightKind::Maximize) if state.capabilities.maximizable => 0.28,
            _ => 0.0,
        };
        self.glare_angle.set_target(target_angle);
        if self.reduced_motion {
            self.snap_to_targets();
        }
    }

    /// Returns `true` if any spring or cascade delay is still active.
    pub fn is_animating(&self) -> bool {
        if self.reduced_motion {
            return false;
        }
        self.active_color_t.is_active()
            || self.glare_angle.is_active()
            || (0..3).any(|i| {
                self.glyph_delay[i] > 0.0
                    || self.glyph_t[i].is_active()
                    || self.button_scale[i].is_active()
                    || self.press_t[i].is_active()
                    || self.disabled_t[i].is_active()
            })
    }

    /// Advances all chrome springs by `dt` seconds. Returns `true` if another frame is needed.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.reduced_motion {
            self.snap_to_targets();
            return false;
        }
        let dt_eff = dt.clamp(0.001, 0.05);
        let mut moving = false;

        for i in 0..3 {
            if self.glyph_delay[i] > 0.0 {
                self.glyph_delay[i] = (self.glyph_delay[i] - dt_eff).max(0.0);
                moving = true;
            } else if self.glyph_t[i].step(dt_eff) {
                moving = true;
            }
            if self.button_scale[i].step(dt_eff) {
                moving = true;
            }
            if self.press_t[i].step(dt_eff) {
                moving = true;
            }
            if self.disabled_t[i].step(dt_eff) {
                moving = true;
            }
        }

        if self.active_color_t.step(dt_eff) {
            moving = true;
        }
        if self.glare_angle.step(dt_eff) {
            moving = true;
        }

        moving || self.is_animating()
    }

    /// Captures the current interpolated animation state for rendering.
    pub fn snapshot(&self) -> ChromeAnimSnapshot {
        ChromeAnimSnapshot {
            glyph_t: [
                self.glyph_t[0].value.clamp(0.0, 1.0),
                self.glyph_t[1].value.clamp(0.0, 1.0),
                self.glyph_t[2].value.clamp(0.0, 1.0),
            ],
            button_scale: [
                self.button_scale[0].value.clamp(0.84, 1.12),
                self.button_scale[1].value.clamp(0.84, 1.12),
                self.button_scale[2].value.clamp(0.84, 1.12),
            ],
            press_t: [
                self.press_t[0].value.clamp(0.0, 1.0),
                self.press_t[1].value.clamp(0.0, 1.0),
                self.press_t[2].value.clamp(0.0, 1.0),
            ],
            disabled_t: [
                self.disabled_t[0].value.clamp(0.0, 1.0),
                self.disabled_t[1].value.clamp(0.0, 1.0),
                self.disabled_t[2].value.clamp(0.0, 1.0),
            ],
            active_color_t: self.active_color_t.value.clamp(0.0, 1.0),
            glare_angle: self.glare_angle.value,
        }
    }
}

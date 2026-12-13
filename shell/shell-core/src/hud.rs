//! Pure-Rust state machine for the Mako Liquid Glass System HUD (Volume, Mute, Brightness).
//!
//! Drives smooth spring level transitions, viscous open/close morphing, and one-shot auto-dismiss
//! hold timing so the HUD renders at locked display refresh during motion and drops to `0.00%`
//! CPU/GPU once settled or hidden.

use serde::{Deserialize, Serialize};

/// Which system metric the floating Liquid Glass HUD pill is currently displaying.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemHudKind {
    #[default]
    Volume,
    Brightness,
}

/// Incoming OS or user event delivered to the System HUD state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemHudEvent {
    Volume { percent: u8, muted: bool },
    Brightness { percent: u8 },
}

/// Lifecycle phase of the floating HUD pill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudPhase {
    #[default]
    Hidden,
    Opening,
    Visible,
    Closing,
}

/// Duration the HUD stays visible after the most recent volume/brightness change (seconds).
pub const HUD_HOLD_SECONDS: f32 = 1.45;
/// Standard volume keyboard step (2%, matching Windows 11 native volume keys).
pub const VOLUME_STEP_PERCENT: u8 = 2;
/// Standard brightness keyboard step (5%).
pub const BRIGHTNESS_STEP_PERCENT: u8 = 5;

/// Computes the next volume percentage after `delta_steps` (positive = up, negative = down),
/// aligned cleanly to `VOLUME_STEP_PERCENT` and clamped to `0..=100`.
pub fn step_volume_percent(current: u8, delta_steps: i8) -> u8 {
    let cur = i32::from(current.min(100));
    let step = i32::from(VOLUME_STEP_PERCENT);
    let next = if delta_steps > 0 {
        let snapped = (cur / step) * step;
        snapped + i32::from(delta_steps) * step
    } else if delta_steps < 0 {
        let snapped = if cur % step == 0 {
            cur
        } else {
            ((cur / step) + 1) * step
        };
        snapped + i32::from(delta_steps) * step
    } else {
        cur
    };
    next.clamp(0, 100) as u8
}

/// Computes the next brightness percentage after `delta_steps`, clamped to `0..=100`.
pub fn step_brightness_percent(current: u8, delta_steps: i8) -> u8 {
    let cur = i32::from(current.min(100));
    let step = i32::from(BRIGHTNESS_STEP_PERCENT);
    (cur + i32::from(delta_steps) * step).clamp(0, 100) as u8
}

/// Lightweight 1D critically/viscously damped spring (self-contained inside `shell-core`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct HudSpring {
    value: f32,
    velocity: f32,
    target: f32,
}

impl HudSpring {
    const fn settled(v: f32) -> Self {
        Self {
            value: v,
            velocity: 0.0,
            target: v,
        }
    }

    fn set_target(&mut self, target: f32) {
        if target.is_finite() {
            self.target = target;
        }
    }

    fn snap(&mut self, value: f32) {
        let v = if value.is_finite() { value } else { 0.0 };
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    fn is_settled(&self) -> bool {
        (self.value - self.target).abs() < 0.0025 && self.velocity.abs() < 0.015
    }

    fn step(&mut self, dt: f32, stiffness: f32, damping: f32) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let dt = dt.min(0.05);
        // Two sub-steps keep integration rock-solid across 60–240 Hz refresh rates.
        let h = dt * 0.5;
        for _ in 0..2 {
            let accel = -stiffness * (self.value - self.target) - damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
        if self.is_settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// Viscous Liquid Glass open/close morph spring (`ζ ≈ 0.86`).
const MORPH_STIFFNESS: f32 = 440.0;
const MORPH_DAMPING: f32 = 36.0;

/// Snappy liquid level bar fill spring (`ζ ≈ 0.88`).
const LEVEL_STIFFNESS: f32 = 520.0;
const LEVEL_DAMPING: f32 = 40.0;

/// Pure state machine for the floating Liquid Glass System HUD.
#[derive(Debug, Clone)]
pub struct SystemHudState {
    phase: HudPhase,
    kind: SystemHudKind,
    percent: u8,
    muted: bool,
    morph: HudSpring,
    level: HudSpring,
    hold_remaining_s: f32,
}

impl Default for SystemHudState {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemHudState {
    pub const fn new() -> Self {
        Self {
            phase: HudPhase::Hidden,
            kind: SystemHudKind::Volume,
            percent: 0,
            muted: false,
            morph: HudSpring::settled(0.0),
            level: HudSpring::settled(0.0),
            hold_remaining_s: 0.0,
        }
    }

    pub const fn phase(&self) -> HudPhase {
        self.phase
    }

    pub const fn kind(&self) -> SystemHudKind {
        self.kind
    }

    pub const fn percent(&self) -> u8 {
        self.percent
    }

    pub const fn is_muted(&self) -> bool {
        self.muted
    }

    pub const fn is_visible(&self) -> bool {
        !matches!(self.phase, HudPhase::Hidden)
    }

    /// Current open morph progress in `0.0..=1.05` (`0` = hidden, `1` = fully open).
    pub fn morph_progress(&self) -> f32 {
        self.morph.value.clamp(0.0, 1.05)
    }

    /// Current animated fill bar fraction in `0.0..=1.0`.
    pub fn display_level(&self) -> f32 {
        self.level.value.clamp(0.0, 1.0)
    }

    /// Current overall opacity multiplier in `0.0..=1.0`.
    pub fn opacity(&self) -> f32 {
        let t = self.morph.value.clamp(0.0, 1.0);
        // Smooth cubic ease so fade-in/out never looks abrupt.
        t * t * (3.0 - 2.0 * t)
    }

    /// Triggers or updates the HUD with a new volume/mute or brightness reading.
    pub fn trigger(&mut self, event: SystemHudEvent) {
        let (next_kind, next_pct, next_muted) = match event {
            SystemHudEvent::Volume { percent, muted } => {
                (SystemHudKind::Volume, percent.min(100), muted)
            }
            SystemHudEvent::Brightness { percent } => {
                (SystemHudKind::Brightness, percent.min(100), false)
            }
        };
        let target_level = if next_muted {
            0.0
        } else {
            f32::from(next_pct) / 100.0
        };

        let was_hidden = self.phase == HudPhase::Hidden;
        let kind_changed = self.kind != next_kind;

        self.kind = next_kind;
        self.percent = next_pct;
        self.muted = next_muted;
        self.hold_remaining_s = HUD_HOLD_SECONDS;

        if was_hidden {
            self.phase = HudPhase::Opening;
            self.morph = HudSpring::settled(0.0);
            self.morph.set_target(1.0);
            // Snap level immediately when opening from hidden so the bar never sweeps from 0.
            self.level.snap(target_level);
        } else {
            if self.phase == HudPhase::Closing {
                // Seamless reversal from wherever the close morph reached — zero jump!
                self.phase = HudPhase::Opening;
                self.morph.set_target(1.0);
            }
            if kind_changed {
                self.level.snap(target_level);
            } else {
                self.level.set_target(target_level);
            }
        }
    }

    /// Begins fading/morphing the HUD out (called when the hold timer expires).
    pub fn begin_close(&mut self) {
        if matches!(self.phase, HudPhase::Opening | HudPhase::Visible) {
            self.phase = HudPhase::Closing;
            self.hold_remaining_s = 0.0;
            self.morph.set_target(0.0);
        }
    }

    /// Immediately hides and zeroes every spring (e.g. when the user disables the HUD).
    pub fn reset_hidden(&mut self) {
        self.phase = HudPhase::Hidden;
        self.hold_remaining_s = 0.0;
        self.morph = HudSpring::settled(0.0);
        self.level.snap(0.0);
    }

    /// Returns `true` only while springs are actively moving and need display-refresh frames.
    /// Returns `false` when hidden OR when resting in `Visible` waiting on a single hold timer
    /// (`0.00%` CPU/GPU during both idle and static hold!).
    pub fn is_animating(&self) -> bool {
        match self.phase {
            HudPhase::Hidden => false,
            HudPhase::Opening | HudPhase::Closing => {
                !self.morph.is_settled() || !self.level.is_settled()
            }
            HudPhase::Visible => !self.level.is_settled(),
        }
    }

    /// Remaining hold time in milliseconds while resting in `Visible` (used to arm a single
    /// one-shot Win32 timer instead of spinning 120 Hz frames).
    pub fn hold_timer_ms(&self) -> Option<u32> {
        if self.phase == HudPhase::Visible && self.level.is_settled() && self.hold_remaining_s > 0.0
        {
            Some((self.hold_remaining_s * 1000.0).ceil().clamp(16.0, 10_000.0) as u32)
        } else {
            None
        }
    }

    /// Advances active springs and hold countdown by `dt` seconds.
    /// Returns `true` if the visual state changed and needs a frame present.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.phase == HudPhase::Hidden || !dt.is_finite() || dt <= 0.0 {
            return false;
        }
        let dt = dt.min(0.1);
        let prev_morph = self.morph.value;
        let prev_level = self.level.value;
        let prev_phase = self.phase;

        self.morph.step(dt, MORPH_STIFFNESS, MORPH_DAMPING);
        self.level.step(dt, LEVEL_STIFFNESS, LEVEL_DAMPING);

        match self.phase {
            HudPhase::Opening => {
                if self.morph.is_settled() {
                    self.phase = HudPhase::Visible;
                }
            }
            HudPhase::Visible => {
                self.hold_remaining_s = (self.hold_remaining_s - dt).max(0.0);
                if self.hold_remaining_s <= 0.0 {
                    self.phase = HudPhase::Closing;
                    self.morph.set_target(0.0);
                }
            }
            HudPhase::Closing => {
                if self.morph.is_settled() && self.morph.value <= 0.003 {
                    self.phase = HudPhase::Hidden;
                    self.morph = HudSpring::settled(0.0);
                }
            }
            HudPhase::Hidden => {}
        }

        prev_phase != self.phase
            || (self.morph.value - prev_morph).abs() > 1e-4
            || (self.level.value - prev_level).abs() > 1e-4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: f32 = 1.0 / 120.0;

    #[test]
    fn volume_and_brightness_step_helpers_snap_and_clamp() {
        assert_eq!(step_volume_percent(0, -1), 0);
        assert_eq!(step_volume_percent(0, 1), 2);
        assert_eq!(step_volume_percent(51, 1), 52);
        assert_eq!(step_volume_percent(51, -1), 50);
        assert_eq!(step_volume_percent(100, 1), 100);

        assert_eq!(step_brightness_percent(0, -1), 0);
        assert_eq!(step_brightness_percent(50, 1), 55);
        assert_eq!(step_brightness_percent(98, 1), 100);
    }

    #[test]
    fn hud_lifecycle_opens_holds_at_zero_anim_closes_and_settles_to_idle() {
        let mut hud = SystemHudState::new();
        assert_eq!(hud.phase(), HudPhase::Hidden);
        assert!(!hud.is_animating());

        hud.trigger(SystemHudEvent::Volume {
            percent: 64,
            muted: false,
        });
        assert_eq!(hud.phase(), HudPhase::Opening);
        assert!(hud.is_animating());
        assert!((hud.display_level() - 0.64).abs() < 1e-5);

        // Step open morph at 120 Hz until settled into Visible hold.
        for _ in 0..180 {
            hud.step(FRAME);
            if !hud.is_animating() {
                break;
            }
        }
        assert_eq!(hud.phase(), HudPhase::Visible);
        assert!(!hud.is_animating(), "settled hold must stop requesting frames");
        assert!(hud.hold_timer_ms().is_some());
        assert!((hud.opacity() - 1.0).abs() < 1e-4);

        // Hold timer expires -> smooth close -> Hidden at 0% idle.
        hud.begin_close();
        assert_eq!(hud.phase(), HudPhase::Closing);
        assert!(hud.is_animating());
        for _ in 0..180 {
            hud.step(FRAME);
            if hud.phase() == HudPhase::Hidden {
                break;
            }
        }
        assert_eq!(hud.phase(), HudPhase::Hidden);
        assert!(!hud.is_animating());
        assert_eq!(hud.opacity(), 0.0);
    }

    #[test]
    fn mid_close_trigger_reverses_without_jump_and_switches_kind_cleanly() {
        let mut hud = SystemHudState::new();
        hud.trigger(SystemHudEvent::Volume {
            percent: 40,
            muted: false,
        });
        for _ in 0..120 {
            hud.step(FRAME);
        }
        hud.begin_close();
        for _ in 0..10 {
            hud.step(FRAME);
        }
        let mid_morph = hud.morph_progress();
        assert!(mid_morph > 0.1 && mid_morph < 0.98);

        // New volume bump reverses cleanly from `mid_morph`.
        hud.trigger(SystemHudEvent::Volume {
            percent: 50,
            muted: false,
        });
        assert_eq!(hud.phase(), HudPhase::Opening);
        assert!((hud.morph_progress() - mid_morph).abs() < 1e-5);

        // Switching to Brightness snaps the level to the brightness value.
        hud.trigger(SystemHudEvent::Brightness { percent: 85 });
        assert_eq!(hud.kind(), SystemHudKind::Brightness);
        assert!(!hud.is_muted());
        assert!((hud.display_level() - 0.85).abs() < 1e-5);

        // Muting drives the level target smoothly to 0.
        hud.trigger(SystemHudEvent::Volume {
            percent: 50,
            muted: true,
        });
        assert!(hud.is_muted());
        for _ in 0..120 {
            hud.step(FRAME);
        }
        assert!(hud.display_level() < 0.01);
    }
}

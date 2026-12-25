//! A/V master clock, Bluetooth/manual sync offset, and VFR-safe video frame scheduler.
//!
//! All time inputs are passed explicitly in monotonic microseconds (`i64`) so synchronization
//! behavior is 100% deterministic and unit-testable without real timers or sleeps.

use crate::playback::{MAX_AV_OFFSET_MS, MIN_AV_OFFSET_MS, PlaybackSpeed, SeekGeneration};

/// Which clock drives media synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncSource {
    /// Audio playback hardware clock (default for local files with audio).
    AudioMaster,
    /// Monotonic system clock fallback (used for video-only files without an audio stream).
    ExternalMonotonic,
}

/// Snapshot of the master clock at a given monotonic instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockSnapshot {
    /// Effective presentation timestamp in microseconds (including manual A/V offset).
    pub pts_us: i64,
    /// Active synchronization source.
    pub source: SyncSource,
}

/// Master presentation clock supporting audio-master synchronization with monotonic fallback.
///
/// Audio playback time is estimated as:
/// `audio_written_pts_us - buffered_audio_us - backend_latency_us`,
/// smoothly extrapolated between audio callback updates using the active [`PlaybackSpeed`].
#[derive(Debug, Clone, PartialEq)]
pub struct MasterClock {
    source: SyncSource,
    /// Media PTS (in microseconds) anchored at `anchor_monotonic_us`.
    anchor_pts_us: i64,
    /// Monotonic timestamp (in microseconds) when `anchor_pts_us` was recorded.
    anchor_monotonic_us: i64,
    /// Manual A/V offset in microseconds (positive delays audio relative to video / shifts video
    /// presentation earlier; clamped to `±2000 ms`).
    av_offset_us: i64,
    /// Playback speed multiplier.
    speed: PlaybackSpeed,
    /// Frozen presentation timestamp while paused.
    paused: bool,
}

impl Default for MasterClock {
    fn default() -> Self {
        Self::new(SyncSource::AudioMaster)
    }
}

impl MasterClock {
    /// Creates a new paused clock starting at timestamp `0`.
    pub fn new(source: SyncSource) -> Self {
        Self {
            source,
            anchor_pts_us: 0,
            anchor_monotonic_us: 0,
            av_offset_us: 0,
            speed: PlaybackSpeed::NORMAL,
            paused: true,
        }
    }

    pub const fn source(&self) -> SyncSource {
        self.source
    }

    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    pub const fn speed(&self) -> PlaybackSpeed {
        self.speed
    }

    pub const fn av_offset_ms(&self) -> i32 {
        (self.av_offset_us / 1_000) as i32
    }

    /// Switches synchronization source (e.g. to `ExternalMonotonic` for video-only media) while
    /// keeping the current PTS continuous.
    pub fn set_source(&mut self, source: SyncSource, monotonic_now_us: i64) {
        let current = self.raw_pts_us(monotonic_now_us);
        self.source = source;
        self.anchor_pts_us = current;
        self.anchor_monotonic_us = monotonic_now_us;
    }

    /// Sets manual A/V sync offset in milliseconds (e.g. for Bluetooth latency compensation).
    pub fn set_av_offset_ms(&mut self, offset_ms: i32) {
        let clamped = offset_ms.clamp(MIN_AV_OFFSET_MS, MAX_AV_OFFSET_MS);
        self.av_offset_us = i64::from(clamped) * 1_000;
    }

    /// Updates playback speed while preserving exact continuity at `monotonic_now_us`.
    pub fn set_speed(&mut self, speed: PlaybackSpeed, monotonic_now_us: i64) {
        let current = self.raw_pts_us(monotonic_now_us);
        self.anchor_pts_us = current;
        self.anchor_monotonic_us = monotonic_now_us;
        self.speed = speed;
    }

    /// Freezes or resumes the clock at `monotonic_now_us`.
    pub fn set_paused(&mut self, paused: bool, monotonic_now_us: i64) {
        if self.paused == paused {
            return;
        }
        let current = self.raw_pts_us(monotonic_now_us);
        self.anchor_pts_us = current;
        self.anchor_monotonic_us = monotonic_now_us;
        self.paused = paused;
    }

    /// Resets the clock anchor after a seek or media open.
    pub fn reset_for_seek(&mut self, target_pts_us: i64, monotonic_now_us: i64) {
        self.anchor_pts_us = target_pts_us.max(0);
        self.anchor_monotonic_us = monotonic_now_us;
    }

    /// Updates the audio master clock from the audio sink's latest written sample PTS,
    /// ring-buffer backlog, and reported hardware/driver latency.
    pub fn update_audio_clock(
        &mut self,
        written_pts_us: i64,
        buffered_audio_us: i64,
        backend_latency_us: i64,
        monotonic_now_us: i64,
    ) {
        let audible_pts = written_pts_us
            .saturating_sub(buffered_audio_us.max(0))
            .saturating_sub(backend_latency_us.max(0))
            .max(0);
        self.source = SyncSource::AudioMaster;
        self.anchor_pts_us = audible_pts;
        self.anchor_monotonic_us = monotonic_now_us;
    }

    /// Returns the raw media PTS (without manual A/V video offset).
    pub fn raw_pts_us(&self, monotonic_now_us: i64) -> i64 {
        if self.paused {
            return self.anchor_pts_us;
        }
        let elapsed = monotonic_now_us.saturating_sub(self.anchor_monotonic_us);
        if elapsed <= 0 {
            return self.anchor_pts_us;
        }
        let scaled = (elapsed as f64 * f64::from(self.speed.as_f32())).round() as i64;
        self.anchor_pts_us.saturating_add(scaled)
    }

    /// Returns the effective video presentation clock snapshot (including manual A/V offset).
    pub fn snapshot(&self, monotonic_now_us: i64) -> ClockSnapshot {
        let effective = self
            .raw_pts_us(monotonic_now_us)
            .saturating_add(self.av_offset_us)
            .max(0);
        ClockSnapshot {
            pts_us: effective,
            source: self.source,
        }
    }
}

/// Decision returned by [`FrameScheduler`] for the next queued video frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDecision {
    /// Present this frame on the current vblank.
    PresentNow,
    /// Frame is early; keep it queued and wake after `wait_us` microseconds.
    WaitUs(i64),
    /// Frame is past the late-drop threshold; drop it to catch up with the master clock.
    DropLate { lateness_us: i64 },
    /// Frame belongs to an older seek generation; discard immediately without counting as a drop.
    DropStale,
}

/// Tunable thresholds controlling A/V sync tolerances and frame-drop safeguards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedulerConfig {
    /// Maximum earliness (in microseconds) that still presents on the current vblank.
    /// Typically ~half a display refresh period (or at least 4 ms).
    pub min_early_tolerance_us: i64,
    /// Lateness beyond which a frame is dropped instead of presented late (default 40 ms).
    pub late_drop_threshold_us: i64,
    /// Upper bound on consecutive dropped frames so slow decoders still present progress.
    pub max_consecutive_drops: u32,
    /// Maximum wait interval returned for VFR gaps or sparse keyframes (default 100 ms).
    pub max_wait_clamp_us: i64,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            min_early_tolerance_us: 4_000,
            late_drop_threshold_us: 40_000,
            max_consecutive_drops: 4,
            max_wait_clamp_us: 100_000,
        }
    }
}

/// Telemetry counters tracked by [`FrameScheduler`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncTelemetry {
    /// Latest `video_pts - clock_pts` difference in microseconds (near 0 = locked sync).
    pub last_av_diff_us: i64,
    /// Total frames presented since last reset.
    pub presented_frames: u64,
    /// Total frames dropped due to lateness since last reset.
    pub dropped_frames: u64,
    /// Total stale frames discarded after seeks.
    pub stale_frames_discarded: u64,
}

/// Evaluates decoded video frame timestamps against the [`MasterClock`] for smooth VFR pacing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameScheduler {
    config: SchedulerConfig,
    consecutive_drops: u32,
    telemetry: SyncTelemetry,
}

impl Default for FrameScheduler {
    fn default() -> Self {
        Self::new(SchedulerConfig::default())
    }
}

impl FrameScheduler {
    pub const fn new(config: SchedulerConfig) -> Self {
        Self {
            config,
            consecutive_drops: 0,
            telemetry: SyncTelemetry {
                last_av_diff_us: 0,
                presented_frames: 0,
                dropped_frames: 0,
                stale_frames_discarded: 0,
            },
        }
    }

    pub const fn config(&self) -> &SchedulerConfig {
        &self.config
    }

    pub const fn telemetry(&self) -> SyncTelemetry {
        self.telemetry
    }

    /// Resets drop streaks and telemetry (e.g. on media open).
    pub fn reset(&mut self) {
        self.consecutive_drops = 0;
        self.telemetry = SyncTelemetry::default();
    }

    /// Resets only the consecutive-drop streak (e.g. after a seek).
    pub fn on_seek(&mut self) {
        self.consecutive_drops = 0;
    }

    /// Decides whether to present, wait for, or drop a candidate video frame.
    ///
    /// Works identically for CFR (24/30/60/120 fps) and VFR (phone recordings, screen captures)
    /// because decisions depend purely on `frame_pts_us - clock_pts_us` and `display_period_us`.
    pub fn evaluate(
        &mut self,
        frame_pts_us: i64,
        frame_generation: SeekGeneration,
        current_generation: SeekGeneration,
        clock_pts_us: i64,
        display_period_us: i64,
    ) -> FrameDecision {
        if !frame_generation.is_current(current_generation) {
            self.telemetry.stale_frames_discarded += 1;
            return FrameDecision::DropStale;
        }

        let diff_us = frame_pts_us.saturating_sub(clock_pts_us);
        self.telemetry.last_av_diff_us = diff_us;

        // Present early if within half a display refresh period (at least min_early_tolerance_us).
        let half_vblank = (display_period_us.max(0) / 2).max(self.config.min_early_tolerance_us);
        if diff_us > half_vblank {
            let wait = (diff_us - half_vblank).clamp(1, self.config.max_wait_clamp_us);
            return FrameDecision::WaitUs(wait);
        }

        let lateness = -diff_us;
        if lateness > self.config.late_drop_threshold_us
            && self.consecutive_drops < self.config.max_consecutive_drops
        {
            self.consecutive_drops += 1;
            self.telemetry.dropped_frames += 1;
            return FrameDecision::DropLate {
                lateness_us: lateness,
            };
        }

        self.consecutive_drops = 0;
        self.telemetry.presented_frames += 1;
        FrameDecision::PresentNow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_master_clock_subtracts_buffer_and_hardware_latency() {
        let mut clock = MasterClock::new(SyncSource::AudioMaster);
        clock.set_paused(false, 1_000_000);
        // Written up to 10.0s, with 120ms queued in ring buffer and 30ms WASAPI latency -> 9.85s.
        clock.update_audio_clock(10_000_000, 120_000, 30_000, 1_000_000);
        assert_eq!(clock.snapshot(1_000_000).pts_us, 9_850_000);

        // 20ms later at 1.0x speed -> extrapolated to 9.87s.
        assert_eq!(clock.snapshot(1_020_000).pts_us, 9_870_000);

        // Speed 1.5x over the next 20ms -> +30ms media time.
        clock.set_speed(PlaybackSpeed::new(1.5), 1_020_000);
        assert_eq!(clock.snapshot(1_040_000).pts_us, 9_900_000);
    }

    #[test]
    fn manual_av_offset_and_pause_freeze_behave_deterministically() {
        let mut clock = MasterClock::new(SyncSource::ExternalMonotonic);
        clock.reset_for_seek(5_000_000, 100_000);
        clock.set_paused(false, 100_000);
        clock.set_av_offset_ms(150);
        assert_eq!(clock.snapshot(200_000).pts_us, 5_250_000);

        clock.set_paused(true, 200_000);
        assert_eq!(clock.snapshot(900_000).pts_us, 5_250_000);
    }

    #[test]
    fn scheduler_presents_waits_drops_stale_and_caps_consecutive_drops() {
        let mut sched = FrameScheduler::new(SchedulerConfig {
            min_early_tolerance_us: 4_000,
            late_drop_threshold_us: 40_000,
            max_consecutive_drops: 2,
            max_wait_clamp_us: 100_000,
        });
        let gen1 = SeekGeneration::new(1);
        let gen2 = SeekGeneration::new(2);
        let period_60hz = 16_667;

        // Stale generation is discarded without incrementing dropped_frames.
        assert_eq!(
            sched.evaluate(1_000_000, gen1, gen2, 1_000_000, period_60hz),
            FrameDecision::DropStale
        );
        assert_eq!(sched.telemetry().stale_frames_discarded, 1);
        assert_eq!(sched.telemetry().dropped_frames, 0);

        // Early frame waits.
        assert_eq!(
            sched.evaluate(1_050_000, gen2, gen2, 1_000_000, period_60hz),
            FrameDecision::WaitUs(50_000 - (period_60hz / 2))
        );

        // Within half a vblank -> present now.
        assert_eq!(
            sched.evaluate(1_005_000, gen2, gen2, 1_000_000, period_60hz),
            FrameDecision::PresentNow
        );

        // Late frames drop up to max_consecutive_drops (2), then force a present.
        assert_eq!(
            sched.evaluate(900_000, gen2, gen2, 1_000_000, period_60hz),
            FrameDecision::DropLate {
                lateness_us: 100_000
            }
        );
        assert_eq!(
            sched.evaluate(910_000, gen2, gen2, 1_000_000, period_60hz),
            FrameDecision::DropLate {
                lateness_us: 90_000
            }
        );
        assert_eq!(
            sched.evaluate(920_000, gen2, gen2, 1_000_000, period_60hz),
            FrameDecision::PresentNow
        );
        assert_eq!(sched.telemetry().dropped_frames, 2);
        assert_eq!(sched.telemetry().presented_frames, 2);
    }

    #[test]
    fn vfr_long_gap_wait_is_clamped() {
        let mut sched = FrameScheduler::default();
        let gen1 = SeekGeneration::new(1);
        // Screen recording with 2-second static frame gap should clamp wait to 100ms so UI/seek
        // wakeups remain responsive.
        assert_eq!(
            sched.evaluate(3_000_000, gen1, gen1, 1_000_000, 16_667),
            FrameDecision::WaitUs(100_000)
        );
    }
}

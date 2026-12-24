//! Playback state machine, validated transport values, and monotonic seek generations.
//!
//! Every transition is deterministic and independent of wall-clock time or OS handles so UI,
//! decoder, and audio layers share one unambiguous source of truth.

use std::path::PathBuf;

use crate::MediaError;

/// Minimum supported playback speed multiplier.
pub const MIN_PLAYBACK_SPEED: f32 = 0.25;
/// Maximum supported playback speed multiplier.
pub const MAX_PLAYBACK_SPEED: f32 = 4.0;
/// Standard UI speed presets in ascending order.
pub const PLAYBACK_SPEED_PRESETS: [f32; 8] = [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

/// Volume step used by keyboard/wheel shortcuts (5%).
pub const VOLUME_STEP: f32 = 0.05;

/// Minimum manual A/V sync offset in milliseconds (-2.0 s).
pub const MIN_AV_OFFSET_MS: i32 = -2_000;
/// Maximum manual A/V sync offset in milliseconds (+2.0 s).
pub const MAX_AV_OFFSET_MS: i32 = 2_000;

/// Monotonic generation token incremented on every open or seek.
///
/// Decoded video frames, audio packets, and asynchronous seek completions carry the generation
/// that produced them; any item whose generation differs from the session's current token is
/// discarded cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SeekGeneration(u64);

impl SeekGeneration {
    /// Initial generation before any media has been opened.
    pub const INITIAL: Self = Self(0);

    /// Constructs a generation from a raw counter value.
    pub const fn new(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw monotonic counter value.
    pub const fn as_u64(self) -> u64 {
        self.0
    }

    /// Returns the next monotonic generation.
    pub const fn next(self) -> Self {
        Self(self.0.wrapping_add(1))
    }

    /// Returns whether `self` matches the currently active `expected` generation.
    pub const fn is_current(self, expected: Self) -> bool {
        self.0 == expected.0
    }
}

/// Validated playback speed multiplier clamped to `[MIN_PLAYBACK_SPEED, MAX_PLAYBACK_SPEED]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackSpeed(f32);

impl Default for PlaybackSpeed {
    fn default() -> Self {
        Self::NORMAL
    }
}

impl PlaybackSpeed {
    /// Normal 1.0x playback speed.
    pub const NORMAL: Self = Self(1.0);

    /// Creates a clamped playback speed; non-finite values fall back to `1.0`.
    pub fn new(raw: f32) -> Self {
        if !raw.is_finite() {
            return Self::NORMAL;
        }
        Self(raw.clamp(MIN_PLAYBACK_SPEED, MAX_PLAYBACK_SPEED))
    }

    /// Returns the multiplier as `f32`.
    pub const fn as_f32(self) -> f32 {
        self.0
    }

    /// Returns whether the speed is effectively 1.0x.
    pub fn is_normal(self) -> bool {
        (self.0 - 1.0).abs() < 1e-4
    }

    /// Advances to the next higher standard preset, or stays at the highest preset.
    pub fn step_up(self) -> Self {
        for &preset in &PLAYBACK_SPEED_PRESETS {
            if preset > self.0 + 1e-4 {
                return Self(preset);
            }
        }
        Self(*PLAYBACK_SPEED_PRESETS.last().unwrap_or(&2.0))
    }

    /// Moves to the next lower standard preset, or stays at the lowest preset.
    pub fn step_down(self) -> Self {
        for &preset in PLAYBACK_SPEED_PRESETS.iter().rev() {
            if preset < self.0 - 1e-4 {
                return Self(preset);
            }
        }
        Self(PLAYBACK_SPEED_PRESETS[0])
    }
}

/// Validated linear audio volume clamped to `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Volume(f32);

impl Default for Volume {
    fn default() -> Self {
        Self::FULL
    }
}

impl Volume {
    /// Silent (0%).
    pub const SILENT: Self = Self(0.0);
    /// Full (100%).
    pub const FULL: Self = Self(1.0);

    /// Creates a clamped volume; non-finite values fall back to `1.0`.
    pub fn new(raw: f32) -> Self {
        if !raw.is_finite() {
            return Self::FULL;
        }
        Self(raw.clamp(0.0, 1.0))
    }

    /// Returns the linear volume in `[0.0, 1.0]`.
    pub const fn as_f32(self) -> f32 {
        self.0
    }

    /// Returns the rounded integer percentage in `0..=100`.
    pub fn percent(self) -> u8 {
        (self.0 * 100.0).round().clamp(0.0, 100.0) as u8
    }

    /// Steps volume up by `VOLUME_STEP`.
    pub fn step_up(self) -> Self {
        Self::new(self.0 + VOLUME_STEP)
    }

    /// Steps volume down by `VOLUME_STEP`.
    pub fn step_down(self) -> Self {
        Self::new(self.0 - VOLUME_STEP)
    }
}

/// High-level lifecycle state of a playback session.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PlaybackState {
    /// No media loaded; 0% GPU/CPU idle.
    #[default]
    Idle,
    /// Opening container and probing streams for `generation`.
    Loading { generation: SeekGeneration },
    /// Actively decoding and presenting media.
    Playing,
    /// Loaded and paused at the current frame; 0% GPU/CPU idle once UI settles.
    Paused,
    /// Waiting for decode/source buffer refill; remembers whether to resume playing.
    Buffering { resume_playing: bool },
    /// Reached end of stream cleanly; 0% GPU/CPU idle.
    Ended,
    /// Playback stopped due to a typed error; 0% GPU/CPU idle.
    Error(MediaError),
}

impl PlaybackState {
    /// Whether the video presentation loop should actively request frames.
    ///
    /// Guarantees Mako's 0% GPU at idle rule when paused, idle, ended, or errored.
    pub const fn is_active_rendering(&self) -> bool {
        matches!(self, Self::Playing)
    }

    /// Whether the session currently holds loaded media that can be played or seeked.
    pub const fn has_loaded_media(&self) -> bool {
        matches!(
            self,
            Self::Playing | Self::Paused | Self::Buffering { .. } | Self::Ended
        )
    }

    /// Whether no media is loaded.
    pub const fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }
}

/// Target position for a seek request.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SeekTarget {
    /// Absolute timestamp in microseconds.
    AbsoluteUs(i64),
    /// Relative delta in microseconds from the current position.
    RelativeUs(i64),
    /// Normalized fraction in `[0.0, 1.0]` of the media duration.
    Fraction(f64),
}

impl SeekTarget {
    /// Resolves this target to a clamped timestamp in microseconds.
    pub fn resolve(self, current_us: i64, duration_us: Option<i64>) -> i64 {
        let raw = match self {
            Self::AbsoluteUs(us) => us,
            Self::RelativeUs(delta) => current_us.saturating_add(delta),
            Self::Fraction(frac) => {
                let Some(dur) = duration_us else {
                    return current_us.max(0);
                };
                if !frac.is_finite() || dur <= 0 {
                    return 0;
                }
                (frac.clamp(0.0, 1.0) * dur as f64).round() as i64
            }
        };
        let non_neg = raw.max(0);
        match duration_us {
            Some(dur) if dur > 0 => non_neg.min(dur),
            _ => non_neg,
        }
    }
}

/// User or IPC transport commands applied to [`PlaybackSession`].
#[derive(Debug, Clone, PartialEq)]
pub enum TransportCommand {
    Open { path: PathBuf, autoplay: bool },
    Play,
    Pause,
    TogglePlayPause,
    Stop,
    Seek(SeekTarget),
    StepFrame { forward: bool },
    SetVolume(f32),
    SetMuted(bool),
    ToggleMute,
    SetSpeed(f32),
    SetAvOffsetMs(i32),
}

/// Side effect emitted by [`PlaybackSession::apply`] for the host/backend to execute.
#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackEffect {
    None,
    Open {
        path: PathBuf,
        generation: SeekGeneration,
    },
    ResumeBackend,
    PauseBackend,
    StopBackend,
    SeekBackend {
        target_us: i64,
        generation: SeekGeneration,
    },
    StepFrame {
        forward: bool,
    },
    UpdateAudioGain {
        volume: Volume,
        muted: bool,
    },
    UpdateSpeed(PlaybackSpeed),
    UpdateAvOffsetMs(i32),
}

/// Pure state machine coordinating playback lifecycle, volume/speed, and seek generations.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackSession {
    state: PlaybackState,
    source: Option<PathBuf>,
    autoplay_on_load: bool,
    position_us: i64,
    duration_us: Option<i64>,
    volume: Volume,
    muted: bool,
    speed: PlaybackSpeed,
    av_offset_ms: i32,
    seek_generation: SeekGeneration,
    pending_seek_us: Option<i64>,
    has_video: bool,
    has_audio: bool,
}

impl Default for PlaybackSession {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackSession {
    /// Creates a new idle playback session with default volume (100%) and speed (1.0x).
    pub fn new() -> Self {
        Self {
            state: PlaybackState::Idle,
            source: None,
            autoplay_on_load: true,
            position_us: 0,
            duration_us: None,
            volume: Volume::FULL,
            muted: false,
            speed: PlaybackSpeed::NORMAL,
            av_offset_ms: 0,
            seek_generation: SeekGeneration::INITIAL,
            pending_seek_us: None,
            has_video: false,
            has_audio: false,
        }
    }

    pub const fn state(&self) -> &PlaybackState {
        &self.state
    }

    pub fn source(&self) -> Option<&PathBuf> {
        self.source.as_ref()
    }

    pub const fn position_us(&self) -> i64 {
        self.position_us
    }

    pub const fn duration_us(&self) -> Option<i64> {
        self.duration_us
    }

    pub const fn volume(&self) -> Volume {
        self.volume
    }

    pub const fn is_muted(&self) -> bool {
        self.muted
    }

    pub const fn speed(&self) -> PlaybackSpeed {
        self.speed
    }

    pub const fn av_offset_ms(&self) -> i32 {
        self.av_offset_ms
    }

    pub const fn seek_generation(&self) -> SeekGeneration {
        self.seek_generation
    }

    pub const fn pending_seek_us(&self) -> Option<i64> {
        self.pending_seek_us
    }

    pub const fn has_video(&self) -> bool {
        self.has_video
    }

    pub const fn has_audio(&self) -> bool {
        self.has_audio
    }

    /// Whether the display should be prevented from sleeping (only during active video playback).
    pub const fn should_inhibit_display_sleep(&self) -> bool {
        self.has_video && self.state.is_active_rendering()
    }

    /// Returns normalized playback progress in `[0.0, 1.0]`, or `0.0` when duration is unknown.
    pub fn progress_fraction(&self) -> f64 {
        match self.duration_us {
            Some(dur) if dur > 0 => (self.position_us as f64 / dur as f64).clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// Applies a transport command and returns the backend side effect to execute.
    pub fn apply(&mut self, command: TransportCommand) -> PlaybackEffect {
        match command {
            TransportCommand::Open { path, autoplay } => {
                self.seek_generation = self.seek_generation.next();
                self.source = Some(path.clone());
                self.autoplay_on_load = autoplay;
                self.position_us = 0;
                self.duration_us = None;
                self.pending_seek_us = None;
                self.has_video = false;
                self.has_audio = false;
                self.state = PlaybackState::Loading {
                    generation: self.seek_generation,
                };
                PlaybackEffect::Open {
                    path,
                    generation: self.seek_generation,
                }
            }
            TransportCommand::Play => self.play(),
            TransportCommand::Pause => self.pause(),
            TransportCommand::TogglePlayPause => match self.state {
                PlaybackState::Playing
                | PlaybackState::Buffering {
                    resume_playing: true,
                } => self.pause(),
                PlaybackState::Paused
                | PlaybackState::Ended
                | PlaybackState::Buffering {
                    resume_playing: false,
                } => self.play(),
                PlaybackState::Idle | PlaybackState::Loading { .. } | PlaybackState::Error(_) => {
                    PlaybackEffect::None
                }
            },
            TransportCommand::Stop => {
                if self.state.is_idle() && self.source.is_none() {
                    return PlaybackEffect::None;
                }
                self.seek_generation = self.seek_generation.next();
                self.state = PlaybackState::Idle;
                self.source = None;
                self.position_us = 0;
                self.duration_us = None;
                self.pending_seek_us = None;
                self.has_video = false;
                self.has_audio = false;
                PlaybackEffect::StopBackend
            }
            TransportCommand::Seek(target) => {
                if !self.state.has_loaded_media() {
                    return PlaybackEffect::None;
                }
                let base_us = self.pending_seek_us.unwrap_or(self.position_us);
                let target_us = target.resolve(base_us, self.duration_us);
                self.seek_generation = self.seek_generation.next();
                self.pending_seek_us = Some(target_us);
                self.position_us = target_us;
                if matches!(self.state, PlaybackState::Ended) {
                    self.state = PlaybackState::Paused;
                }
                PlaybackEffect::SeekBackend {
                    target_us,
                    generation: self.seek_generation,
                }
            }
            TransportCommand::StepFrame { forward } => {
                if !self.state.has_loaded_media() || !self.has_video {
                    return PlaybackEffect::None;
                }
                self.state = PlaybackState::Paused;
                PlaybackEffect::StepFrame { forward }
            }
            TransportCommand::SetVolume(raw) => {
                let next = Volume::new(raw);
                if (next.as_f32() - self.volume.as_f32()).abs() < 1e-6 && !self.muted {
                    return PlaybackEffect::None;
                }
                self.volume = next;
                if next.as_f32() > 0.0 && self.muted {
                    self.muted = false;
                }
                PlaybackEffect::UpdateAudioGain {
                    volume: self.volume,
                    muted: self.muted,
                }
            }
            TransportCommand::SetMuted(muted) => {
                if self.muted == muted {
                    return PlaybackEffect::None;
                }
                self.muted = muted;
                PlaybackEffect::UpdateAudioGain {
                    volume: self.volume,
                    muted: self.muted,
                }
            }
            TransportCommand::ToggleMute => {
                self.muted = !self.muted;
                PlaybackEffect::UpdateAudioGain {
                    volume: self.volume,
                    muted: self.muted,
                }
            }
            TransportCommand::SetSpeed(raw) => {
                let next = PlaybackSpeed::new(raw);
                if (next.as_f32() - self.speed.as_f32()).abs() < 1e-5 {
                    return PlaybackEffect::None;
                }
                self.speed = next;
                PlaybackEffect::UpdateSpeed(next)
            }
            TransportCommand::SetAvOffsetMs(raw) => {
                let clamped = raw.clamp(MIN_AV_OFFSET_MS, MAX_AV_OFFSET_MS);
                if clamped == self.av_offset_ms {
                    return PlaybackEffect::None;
                }
                self.av_offset_ms = clamped;
                PlaybackEffect::UpdateAvOffsetMs(clamped)
            }
        }
    }

    fn play(&mut self) -> PlaybackEffect {
        match self.state {
            PlaybackState::Paused => {
                self.state = PlaybackState::Playing;
                PlaybackEffect::ResumeBackend
            }
            PlaybackState::Buffering {
                resume_playing: false,
            } => {
                self.state = PlaybackState::Buffering {
                    resume_playing: true,
                };
                PlaybackEffect::None
            }
            PlaybackState::Ended => {
                // Replaying from end of stream restarts at 0 with a new seek generation.
                self.seek_generation = self.seek_generation.next();
                self.position_us = 0;
                self.pending_seek_us = Some(0);
                self.state = PlaybackState::Playing;
                PlaybackEffect::SeekBackend {
                    target_us: 0,
                    generation: self.seek_generation,
                }
            }
            PlaybackState::Idle
            | PlaybackState::Loading { .. }
            | PlaybackState::Playing
            | PlaybackState::Buffering {
                resume_playing: true,
            }
            | PlaybackState::Error(_) => PlaybackEffect::None,
        }
    }

    fn pause(&mut self) -> PlaybackEffect {
        match self.state {
            PlaybackState::Playing => {
                self.state = PlaybackState::Paused;
                PlaybackEffect::PauseBackend
            }
            PlaybackState::Buffering {
                resume_playing: true,
            } => {
                self.state = PlaybackState::Buffering {
                    resume_playing: false,
                };
                PlaybackEffect::PauseBackend
            }
            PlaybackState::Idle
            | PlaybackState::Loading { .. }
            | PlaybackState::Paused
            | PlaybackState::Buffering {
                resume_playing: false,
            }
            | PlaybackState::Ended
            | PlaybackState::Error(_) => PlaybackEffect::None,
        }
    }

    /// Marks the currently loading source as ready. Ignores stale generations.
    pub fn on_loaded(
        &mut self,
        generation: SeekGeneration,
        duration_us: Option<i64>,
        has_video: bool,
        has_audio: bool,
    ) -> bool {
        if !generation.is_current(self.seek_generation) {
            return false;
        }
        self.duration_us = duration_us.filter(|&d| d > 0);
        self.has_video = has_video;
        self.has_audio = has_audio;
        self.position_us = 0;
        self.pending_seek_us = None;
        self.state = if self.autoplay_on_load {
            PlaybackState::Playing
        } else {
            PlaybackState::Paused
        };
        true
    }

    /// Updates playback position from the master clock. Ignores stale generations.
    pub fn on_progress(&mut self, generation: SeekGeneration, position_us: i64) -> bool {
        if !generation.is_current(self.seek_generation) || self.pending_seek_us.is_some() {
            return false;
        }
        self.position_us = self.clamp_position(position_us);
        true
    }

    /// Marks a pending seek settled at `actual_us`. Ignores stale generations.
    pub fn on_seek_settled(&mut self, generation: SeekGeneration, actual_us: i64) -> bool {
        if !generation.is_current(self.seek_generation) {
            return false;
        }
        self.pending_seek_us = None;
        self.position_us = self.clamp_position(actual_us);
        true
    }

    /// Updates buffering status while keeping the intended play/pause state intact.
    pub fn on_buffering(&mut self, buffering: bool) {
        match (&self.state, buffering) {
            (PlaybackState::Playing, true) => {
                self.state = PlaybackState::Buffering {
                    resume_playing: true,
                };
            }
            (PlaybackState::Paused, true) => {
                self.state = PlaybackState::Buffering {
                    resume_playing: false,
                };
            }
            (PlaybackState::Buffering { resume_playing }, false) => {
                self.state = if *resume_playing {
                    PlaybackState::Playing
                } else {
                    PlaybackState::Paused
                };
            }
            _ => {}
        }
    }

    /// Marks end-of-stream for the current generation.
    pub fn on_end_of_stream(&mut self, generation: SeekGeneration) -> bool {
        if !generation.is_current(self.seek_generation) {
            return false;
        }
        self.pending_seek_us = None;
        if let Some(dur) = self.duration_us {
            self.position_us = dur;
        }
        self.state = PlaybackState::Ended;
        true
    }

    /// Transitions the session into an error state for the current generation.
    pub fn on_error(&mut self, generation: SeekGeneration, error: MediaError) -> bool {
        if !generation.is_current(self.seek_generation) {
            return false;
        }
        self.pending_seek_us = None;
        self.state = PlaybackState::Error(error);
        true
    }

    fn clamp_position(&self, position_us: i64) -> i64 {
        let non_neg = position_us.max(0);
        match self.duration_us {
            Some(dur) if dur > 0 => non_neg.min(dur),
            _ => non_neg,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_load_play_pause_and_idle_invariants() {
        let mut session = PlaybackSession::new();
        assert!(session.state().is_idle());
        assert!(!session.state().is_active_rendering());
        assert!(!session.should_inhibit_display_sleep());

        let effect = session.apply(TransportCommand::Open {
            path: PathBuf::from("movie.mkv"),
            autoplay: true,
        });
        let gen1 = match effect {
            PlaybackEffect::Open { generation, .. } => generation,
            other => panic!("expected Open effect, got {other:?}"),
        };
        assert_eq!(
            session.state(),
            &PlaybackState::Loading { generation: gen1 }
        );
        assert!(!session.state().is_active_rendering());

        assert!(session.on_loaded(gen1, Some(120_000_000), true, true));
        assert_eq!(session.state(), &PlaybackState::Playing);
        assert!(session.state().is_active_rendering());
        assert!(session.should_inhibit_display_sleep());

        assert_eq!(
            session.apply(TransportCommand::TogglePlayPause),
            PlaybackEffect::PauseBackend
        );
        assert_eq!(session.state(), &PlaybackState::Paused);
        assert!(!session.state().is_active_rendering());
        assert!(!session.should_inhibit_display_sleep());

        assert_eq!(
            session.apply(TransportCommand::TogglePlayPause),
            PlaybackEffect::ResumeBackend
        );
        assert_eq!(session.state(), &PlaybackState::Playing);
    }

    #[test]
    fn audio_only_playback_does_not_inhibit_display_sleep() {
        let mut session = PlaybackSession::new();
        let gen1 = match session.apply(TransportCommand::Open {
            path: PathBuf::from("track.flac"),
            autoplay: true,
        }) {
            PlaybackEffect::Open { generation, .. } => generation,
            _ => unreachable!(),
        };
        session.on_loaded(gen1, Some(180_000_000), false, true);
        assert!(session.state().is_active_rendering());
        assert!(!session.should_inhibit_display_sleep());
    }

    #[test]
    fn seek_generation_rejects_stale_progress_and_stale_seek_completions() {
        let mut session = PlaybackSession::new();
        let gen1 = match session.apply(TransportCommand::Open {
            path: PathBuf::from("clip.mp4"),
            autoplay: true,
        }) {
            PlaybackEffect::Open { generation, .. } => generation,
            _ => unreachable!(),
        };
        session.on_loaded(gen1, Some(60_000_000), true, true);
        assert!(session.on_progress(gen1, 10_000_000));
        assert_eq!(session.position_us(), 10_000_000);

        // Two rapid seeks increment the generation twice; only the latest is accepted.
        let gen2 = match session.apply(TransportCommand::Seek(SeekTarget::AbsoluteUs(20_000_000))) {
            PlaybackEffect::SeekBackend { generation, .. } => generation,
            _ => unreachable!(),
        };
        let gen3 = match session.apply(TransportCommand::Seek(SeekTarget::RelativeUs(15_000_000))) {
            PlaybackEffect::SeekBackend {
                target_us,
                generation,
            } => {
                assert_eq!(target_us, 35_000_000);
                generation
            }
            _ => unreachable!(),
        };
        assert!(gen3 > gen2 && gen2 > gen1);

        // Progress from old generation or while seek is pending must be ignored.
        assert!(!session.on_progress(gen1, 11_000_000));
        assert!(!session.on_seek_settled(gen2, 20_000_000));
        assert!(!session.on_progress(gen3, 12_000_000));

        // Latest seek settles cleanly and resumes accepting progress.
        assert!(session.on_seek_settled(gen3, 34_800_000));
        assert_eq!(session.position_us(), 34_800_000);
        assert!(session.on_progress(gen3, 35_000_000));
        assert_eq!(session.position_us(), 35_000_000);
    }

    #[test]
    fn step_frame_pauses_video_and_ignores_audio_only() {
        let mut session = PlaybackSession::new();
        let gen1 = match session.apply(TransportCommand::Open {
            path: PathBuf::from("video.mp4"),
            autoplay: true,
        }) {
            PlaybackEffect::Open { generation, .. } => generation,
            _ => unreachable!(),
        };
        session.on_loaded(gen1, Some(10_000_000), true, true);
        assert_eq!(
            session.apply(TransportCommand::StepFrame { forward: true }),
            PlaybackEffect::StepFrame { forward: true }
        );
        assert_eq!(session.state(), &PlaybackState::Paused);

        let gen2 = match session.apply(TransportCommand::Open {
            path: PathBuf::from("song.opus"),
            autoplay: true,
        }) {
            PlaybackEffect::Open { generation, .. } => generation,
            _ => unreachable!(),
        };
        session.on_loaded(gen2, Some(10_000_000), false, true);
        assert_eq!(
            session.apply(TransportCommand::StepFrame { forward: true }),
            PlaybackEffect::None
        );
    }

    #[test]
    fn replay_from_ended_seeks_back_to_zero() {
        let mut session = PlaybackSession::new();
        let gen1 = match session.apply(TransportCommand::Open {
            path: PathBuf::from("short.mp4"),
            autoplay: true,
        }) {
            PlaybackEffect::Open { generation, .. } => generation,
            _ => unreachable!(),
        };
        session.on_loaded(gen1, Some(5_000_000), true, true);
        assert!(session.on_end_of_stream(gen1));
        assert_eq!(session.state(), &PlaybackState::Ended);
        assert_eq!(session.position_us(), 5_000_000);

        match session.apply(TransportCommand::Play) {
            PlaybackEffect::SeekBackend {
                target_us,
                generation,
            } => {
                assert_eq!(target_us, 0);
                assert!(generation > gen1);
            }
            other => panic!("expected SeekBackend(0), got {other:?}"),
        }
        assert_eq!(session.state(), &PlaybackState::Playing);
    }

    #[test]
    fn volume_speed_and_av_offset_are_clamped_and_sanitized() {
        assert_eq!(Volume::new(f32::NAN), Volume::FULL);
        assert_eq!(Volume::new(-0.5), Volume::SILENT);
        assert_eq!(Volume::new(2.0), Volume::FULL);
        assert_eq!(Volume::new(0.5).percent(), 50);

        assert_eq!(PlaybackSpeed::new(f32::INFINITY), PlaybackSpeed::NORMAL);
        assert_eq!(PlaybackSpeed::new(0.01).as_f32(), MIN_PLAYBACK_SPEED);
        assert_eq!(PlaybackSpeed::new(10.0).as_f32(), MAX_PLAYBACK_SPEED);
        assert_eq!(PlaybackSpeed::NORMAL.step_up().as_f32(), 1.25);
        assert_eq!(PlaybackSpeed::NORMAL.step_down().as_f32(), 0.75);

        let mut session = PlaybackSession::new();
        assert_eq!(
            session.apply(TransportCommand::SetAvOffsetMs(9_999)),
            PlaybackEffect::UpdateAvOffsetMs(MAX_AV_OFFSET_MS)
        );
        assert_eq!(
            session.apply(TransportCommand::SetAvOffsetMs(-9_999)),
            PlaybackEffect::UpdateAvOffsetMs(MIN_AV_OFFSET_MS)
        );
    }
}

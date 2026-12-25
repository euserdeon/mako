//! Hexagonal port traits isolating `media-core` and UI from OS, GPU, and decoder implementations.
//!
//! # Architectural Review Notes
//! - **Decoder backend (PR 4 — FFmpeg + D3D11VA):** Planned as the initial `MediaBackend`
//!   implementation for broad format/HDR coverage. Flagged for **future review in the coming
//!   months** as Media Foundation, Vulkan Video, and pure-Rust decoders mature; keeping all
//!   container/codec concerns behind [`MediaBackend`] ensures any future migration touches zero
//!   domain or UI code.
//! - **Styled subtitles (PR 5 — `libass`):** Planned for ASS/SSA rendering behind the subtitle
//!   compositor boundary. Flagged for **acceptance review** during PR 5.

use std::path::Path;

use crate::color::{AspectRatioMode, ColorDescriptor, PixelFormat};
use crate::error::MediaError;
use crate::metadata::MediaMetadata;
use crate::playback::{PlaybackSpeed, SeekGeneration, Volume};
use crate::tracks::{TrackId, TrackInventory};

/// Default safety ceiling for video width (8K UHD).
pub const DEFAULT_MAX_VIDEO_WIDTH: u32 = 7_680;
/// Default safety ceiling for video height (8K UHD).
pub const DEFAULT_MAX_VIDEO_HEIGHT: u32 = 4_320;
/// Default safety ceiling for decoded picture buffer (DPB) memory (512 MiB).
pub const DEFAULT_MAX_DPB_BYTES: usize = 512 * 1024 * 1024;

/// Reason why hardware video decoding fell back to software decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackReason {
    UnsupportedProfile,
    UnsupportedBitDepth,
    DeviceInitFailed,
    DecodeError,
    UserDisabled,
}

/// Active video decode path reported by a [`MediaBackend`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecoderMode {
    HardwareD3d11Va,
    SoftwareFallback { reason: FallbackReason },
    SoftwareConfigured,
}

/// Resource and security bounds enforced when opening untrusted media files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeLimits {
    pub max_width: u32,
    pub max_height: u32,
    pub max_dpb_bytes: usize,
    /// Disabled by default for local-file playback (`--disable-network`).
    pub allow_network: bool,
    /// Whether hardware acceleration should be attempted before falling back to software.
    pub allow_hardware_decode: bool,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_width: DEFAULT_MAX_VIDEO_WIDTH,
            max_height: DEFAULT_MAX_VIDEO_HEIGHT,
            max_dpb_bytes: DEFAULT_MAX_DPB_BYTES,
            allow_network: false,
            allow_hardware_decode: true,
        }
    }
}

impl DecodeLimits {
    /// Checks whether a stream's dimensions stay within configured safety limits.
    pub const fn accepts_dimensions(&self, width: u32, height: u32) -> bool {
        width > 0 && height > 0 && width <= self.max_width && height <= self.max_height
    }
}

/// Payload emitted when a backend finishes opening and probing a media source.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaOpenResult {
    pub generation: SeekGeneration,
    pub metadata: MediaMetadata,
    pub tracks: TrackInventory,
    pub video_color: Option<ColorDescriptor>,
    pub decoder_mode: DecoderMode,
}

/// Asynchronous event emitted by a [`MediaBackend`] and polled by the session host.
#[derive(Debug, Clone, PartialEq)]
pub enum BackendEvent {
    Opened(Box<MediaOpenResult>),
    SeekCompleted {
        generation: SeekGeneration,
        position_us: i64,
    },
    PositionUpdated {
        generation: SeekGeneration,
        position_us: i64,
    },
    Buffering(bool),
    DecoderModeChanged(DecoderMode),
    EndOfStream {
        generation: SeekGeneration,
    },
    Error {
        generation: SeekGeneration,
        error: MediaError,
    },
}

/// Platform-agnostic metadata for a decoded video frame crossing into presentation scheduling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFrameMeta {
    pub pts_us: i64,
    pub duration_us: Option<i64>,
    pub generation: SeekGeneration,
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub color: ColorDescriptor,
}

/// Audio stream PCM parameters negotiated with an [`AudioSink`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

/// Primary media engine contract implemented by platform/decoder backends (e.g. FFmpeg+D3D11VA).
pub trait MediaBackend {
    /// Begins opening `source` under `limits` tagged with `generation`.
    fn open(&mut self, source: &Path, generation: SeekGeneration, limits: &DecodeLimits);

    /// Stops decoding, flushes queues, and releases all media handles (0% idle resource usage).
    fn close(&mut self);

    /// Resumes active playback.
    fn play(&mut self);

    /// Pauses decoding/presentation cleanly without tearing down the loaded source.
    fn pause(&mut self);

    /// Seeks to `target_us` (microseconds) under `generation`, discarding stale work.
    fn seek(&mut self, target_us: i64, generation: SeekGeneration);

    /// Steps a single video frame forward or backward while paused.
    fn step_frame(&mut self, forward: bool);

    /// Updates playback speed multiplier.
    fn set_speed(&mut self, speed: PlaybackSpeed);

    /// Selects the active audio stream (or mutes/disables audio decoding with `None`).
    fn select_audio_track(&mut self, track: Option<TrackId>);

    /// Selects the active subtitle stream (or disables subtitles with `None`).
    fn select_subtitle_track(&mut self, track: Option<TrackId>);

    /// Drains pending asynchronous backend events into `out`.
    fn poll_events(&mut self, out: &mut Vec<BackendEvent>);
}

/// Presentation target contract for video surfaces (implemented by D3D11 + DirectComposition).
pub trait VideoSink {
    /// Configures presentation dimensions and color/HDR metadata.
    fn configure(&mut self, width: u32, height: u32, color: ColorDescriptor);

    /// Updates aspect-ratio fitting/cropping mode.
    fn set_aspect_mode(&mut self, mode: AspectRatioMode);

    /// Clears the presentation surface when idle or closed.
    fn clear(&mut self);
}

/// Real-time audio output contract (implemented by event-driven WASAPI + SPSC ring buffer).
pub trait AudioSink {
    /// Configures the audio output stream format.
    fn configure(&mut self, format: AudioFormat) -> Result<(), MediaError>;

    /// Updates linear gain and mute state.
    fn set_gain(&mut self, volume: Volume, muted: bool);

    /// Updates DSP playback speed multiplier.
    fn set_speed(&mut self, speed: PlaybackSpeed);

    /// Pauses audio playback so the output thread sleeps at 0% CPU.
    fn pause(&mut self);

    /// Resumes audio playback.
    fn resume(&mut self);

    /// Flushes queued samples (e.g. on seek or track switch).
    fn flush(&mut self);

    /// Estimated duration of samples currently buffered ahead of playback in microseconds.
    fn buffered_duration_us(&self) -> i64;

    /// Reported audio device/driver latency in microseconds.
    fn device_latency_us(&self) -> i64;
}

/// Deterministic in-memory fakes for non-intrusive unit and UI integration tests.
pub mod testing {
    use std::collections::VecDeque;
    use std::path::{Path, PathBuf};

    use super::*;

    /// Recorded commands sent to [`FakeMediaBackend`].
    #[derive(Debug, Clone, PartialEq)]
    pub enum RecordedBackendCall {
        Open {
            path: PathBuf,
            generation: SeekGeneration,
            limits: DecodeLimits,
        },
        Close,
        Play,
        Pause,
        Seek {
            target_us: i64,
            generation: SeekGeneration,
        },
        StepFrame {
            forward: bool,
        },
        SetSpeed(PlaybackSpeed),
        SelectAudioTrack(Option<TrackId>),
        SelectSubtitleTrack(Option<TrackId>),
    }

    /// Deterministic fake [`MediaBackend`] with queued event injection and call recording.
    #[derive(Debug, Default)]
    pub struct FakeMediaBackend {
        pub calls: Vec<RecordedBackendCall>,
        events: VecDeque<BackendEvent>,
    }

    impl FakeMediaBackend {
        pub fn new() -> Self {
            Self::default()
        }

        /// Enqueues a synthetic event to be delivered on the next `poll_events` call.
        pub fn push_event(&mut self, event: BackendEvent) {
            self.events.push_back(event);
        }
    }

    impl MediaBackend for FakeMediaBackend {
        fn open(&mut self, source: &Path, generation: SeekGeneration, limits: &DecodeLimits) {
            self.calls.push(RecordedBackendCall::Open {
                path: source.to_path_buf(),
                generation,
                limits: *limits,
            });
        }

        fn close(&mut self) {
            self.calls.push(RecordedBackendCall::Close);
        }

        fn play(&mut self) {
            self.calls.push(RecordedBackendCall::Play);
        }

        fn pause(&mut self) {
            self.calls.push(RecordedBackendCall::Pause);
        }

        fn seek(&mut self, target_us: i64, generation: SeekGeneration) {
            self.calls.push(RecordedBackendCall::Seek {
                target_us,
                generation,
            });
        }

        fn step_frame(&mut self, forward: bool) {
            self.calls.push(RecordedBackendCall::StepFrame { forward });
        }

        fn set_speed(&mut self, speed: PlaybackSpeed) {
            self.calls.push(RecordedBackendCall::SetSpeed(speed));
        }

        fn select_audio_track(&mut self, track: Option<TrackId>) {
            self.calls
                .push(RecordedBackendCall::SelectAudioTrack(track));
        }

        fn select_subtitle_track(&mut self, track: Option<TrackId>) {
            self.calls
                .push(RecordedBackendCall::SelectSubtitleTrack(track));
        }

        fn poll_events(&mut self, out: &mut Vec<BackendEvent>) {
            out.extend(self.events.drain(..));
        }
    }

    /// Deterministic fake [`VideoSink`] recording configuration and clears.
    #[derive(Debug, Default)]
    pub struct FakeVideoSink {
        pub configured: Option<(u32, u32, ColorDescriptor)>,
        pub aspect_mode: AspectRatioMode,
        pub clear_count: u32,
    }

    impl VideoSink for FakeVideoSink {
        fn configure(&mut self, width: u32, height: u32, color: ColorDescriptor) {
            self.configured = Some((width, height, color));
        }

        fn set_aspect_mode(&mut self, mode: AspectRatioMode) {
            self.aspect_mode = mode;
        }

        fn clear(&mut self) {
            self.configured = None;
            self.clear_count += 1;
        }
    }

    /// Deterministic fake [`AudioSink`] recording state transitions and returning controllable
    /// buffer/latency estimates.
    #[derive(Debug)]
    pub struct FakeAudioSink {
        pub format: Option<AudioFormat>,
        pub volume: Volume,
        pub muted: bool,
        pub speed: PlaybackSpeed,
        pub paused: bool,
        pub flush_count: u32,
        pub buffered_us: i64,
        pub latency_us: i64,
    }

    impl Default for FakeAudioSink {
        fn default() -> Self {
            Self {
                format: None,
                volume: Volume::FULL,
                muted: false,
                speed: PlaybackSpeed::NORMAL,
                paused: true,
                flush_count: 0,
                buffered_us: 0,
                latency_us: 0,
            }
        }
    }

    impl AudioSink for FakeAudioSink {
        fn configure(&mut self, format: AudioFormat) -> Result<(), MediaError> {
            self.format = Some(format);
            Ok(())
        }

        fn set_gain(&mut self, volume: Volume, muted: bool) {
            self.volume = volume;
            self.muted = muted;
        }

        fn set_speed(&mut self, speed: PlaybackSpeed) {
            self.speed = speed;
        }

        fn pause(&mut self) {
            self.paused = true;
        }

        fn resume(&mut self) {
            self.paused = false;
        }

        fn flush(&mut self) {
            self.flush_count += 1;
            self.buffered_us = 0;
        }

        fn buffered_duration_us(&self) -> i64 {
            self.buffered_us
        }

        fn device_latency_us(&self) -> i64 {
            self.latency_us
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::testing::{FakeAudioSink, FakeMediaBackend, FakeVideoSink, RecordedBackendCall};
    use super::*;
    use crate::playback::{
        PlaybackEffect, PlaybackSession, PlaybackState, SeekTarget, TransportCommand,
    };

    #[test]
    fn decode_limits_enforce_local_only_and_resolution_bounds() {
        let limits = DecodeLimits::default();
        assert!(!limits.allow_network);
        assert!(limits.allow_hardware_decode);
        assert!(limits.accepts_dimensions(3840, 2160));
        assert!(limits.accepts_dimensions(7680, 4320));
        assert!(!limits.accepts_dimensions(0, 1080));
        assert!(!limits.accepts_dimensions(16_384, 8_192));
    }

    #[test]
    fn session_and_fake_ports_drive_full_playback_lifecycle_without_os() {
        let mut session = PlaybackSession::new();
        let mut backend = FakeMediaBackend::new();
        let mut video = FakeVideoSink::default();
        let mut audio = FakeAudioSink::default();
        let limits = DecodeLimits::default();

        // 1. Open
        let open_path = PathBuf::from("demo_hdr.mkv");
        let gen1 = match session.apply(TransportCommand::Open {
            path: open_path.clone(),
            autoplay: true,
        }) {
            PlaybackEffect::Open { path, generation } => {
                backend.open(&path, generation, &limits);
                generation
            }
            other => panic!("unexpected effect: {other:?}"),
        };

        // 2. Backend emits Opened with HDR10 color descriptor.
        backend.push_event(BackendEvent::Opened(Box::new(MediaOpenResult {
            generation: gen1,
            metadata: MediaMetadata {
                title: Some("Demo HDR".into()),
                duration_us: Some(90_000_000),
                has_video: true,
                has_audio: true,
                ..MediaMetadata::default()
            },
            tracks: TrackInventory::default(),
            video_color: Some(ColorDescriptor::hdr10_pq()),
            decoder_mode: DecoderMode::HardwareD3d11Va,
        })));

        let mut events = Vec::new();
        backend.poll_events(&mut events);
        for event in events.drain(..) {
            if let BackendEvent::Opened(opened) = event {
                assert!(session.on_loaded(
                    opened.generation,
                    opened.metadata.duration_us,
                    opened.metadata.has_video,
                    opened.metadata.has_audio,
                ));
                if let Some(color) = opened.video_color {
                    video.configure(3840, 2160, color);
                }
                audio
                    .configure(AudioFormat {
                        sample_rate: 48_000,
                        channels: 2,
                    })
                    .unwrap();
                audio.resume();
            }
        }
        assert_eq!(session.state(), &PlaybackState::Playing);
        assert_eq!(
            video.configured,
            Some((3840, 2160, ColorDescriptor::hdr10_pq()))
        );
        assert!(!audio.paused);

        // 3. Seek -> backend flushes and emits completion.
        let gen2 = match session.apply(TransportCommand::Seek(SeekTarget::AbsoluteUs(30_000_000))) {
            PlaybackEffect::SeekBackend {
                target_us,
                generation,
            } => {
                backend.seek(target_us, generation);
                audio.flush();
                generation
            }
            other => panic!("unexpected effect: {other:?}"),
        };
        backend.push_event(BackendEvent::SeekCompleted {
            generation: gen2,
            position_us: 30_000_000,
        });
        backend.poll_events(&mut events);
        assert_eq!(events.len(), 1);
        if let BackendEvent::SeekCompleted {
            generation,
            position_us,
        } = events.remove(0)
        {
            assert!(session.on_seek_settled(generation, position_us));
        }
        assert_eq!(session.position_us(), 30_000_000);
        assert_eq!(audio.flush_count, 1);

        // 4. Pause & Stop -> audio pauses, video clears, session returns to Idle.
        assert_eq!(
            session.apply(TransportCommand::Pause),
            PlaybackEffect::PauseBackend
        );
        backend.pause();
        audio.pause();
        assert!(audio.paused);
        assert!(!session.state().is_active_rendering());

        assert_eq!(
            session.apply(TransportCommand::Stop),
            PlaybackEffect::StopBackend
        );
        backend.close();
        video.clear();
        assert_eq!(video.clear_count, 1);
        assert_eq!(
            backend.calls.first(),
            Some(&RecordedBackendCall::Open {
                path: open_path,
                generation: gen1,
                limits,
            })
        );
    }
}

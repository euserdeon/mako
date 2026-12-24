#![forbid(unsafe_code)]
//! Pure platform-agnostic domain logic for Mako Media (`mako-media.exe`).
//!
//! Zero OS, zero windowing, zero GPU, and zero native decoder dependencies.

pub mod clock;
pub mod color;
pub mod error;
pub mod metadata;
pub mod playback;
pub mod playlist;
pub mod ports;
pub mod prefs;
pub mod tracks;

pub use clock::{
    ClockSnapshot, FrameDecision, FrameScheduler, MasterClock, SchedulerConfig, SyncSource,
    SyncTelemetry,
};
pub use color::{
    AspectRatioMode, ColorDescriptor, ColorPrimaries, ColorRange, ColorSpace, ColorTransfer,
    HdrMetadata, PixelFormat, ToneMappingMode, VideoViewport,
};
pub use error::MediaError;
pub use metadata::{CHAPTER_REWIND_THRESHOLD_US, Chapter, MediaId, MediaMetadata};
pub use playback::{
    PlaybackEffect, PlaybackSession, PlaybackSpeed, PlaybackState, SeekGeneration, SeekTarget,
    TransportCommand, Volume,
};
pub use playlist::{
    PREVIOUS_RESTART_THRESHOLD_US, Playlist, PlaylistItem, PreviousAction, RepeatMode,
};
pub use ports::{
    AudioFormat, AudioSink, BackendEvent, DEFAULT_MAX_DPB_BYTES, DEFAULT_MAX_VIDEO_HEIGHT,
    DEFAULT_MAX_VIDEO_WIDTH, DecodeLimits, DecoderMode, FallbackReason, MediaBackend,
    MediaOpenResult, VideoFrameMeta, VideoSink,
};
pub use prefs::{
    MAX_RESUME_ENTRIES, MAX_SUBTITLE_DELAY_MS, MIN_RESUME_DURATION_US, MIN_SUBTITLE_DELAY_MS,
    MediaPreferences, RESUME_END_MARGIN_US, RESUME_START_MARGIN_US, ResumeEntry,
};
pub use tracks::{
    AudioTrackInfo, SubtitleFormat, SubtitleTrackInfo, TrackId, TrackInventory, TrackKind,
    TrackSelection, VideoTrackInfo,
};

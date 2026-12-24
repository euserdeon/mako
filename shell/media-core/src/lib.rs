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
pub mod scrubbing;
pub mod subtitles;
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
pub use scrubbing::{
    DEFAULT_THUMBNAIL_CACHE_BYTES, DEFAULT_THUMBNAIL_CACHE_ENTRIES, SCRUB_DRAG_COMMIT_INTERVAL_US,
    SCRUB_HOVER_DEBOUNCE_US, ScrubAction, ScrubBucket, ScrubPreviewState, ScrubThumbnailRequest,
    THUMBNAIL_MAX_HEIGHT, THUMBNAIL_MAX_WIDTH, ThumbnailCache, ThumbnailImage,
    fit_thumbnail_dimensions,
};
pub use subtitles::{
    BitmapSubtitleFrame, BitmapSubtitleRect, MAX_TIMELINE_CUES, SidecarSubtitle, SubtitleAlignment,
    SubtitleCue, SubtitleLine, SubtitleSpan, SubtitleStyle, SubtitleTimeline,
    discover_sidecar_candidates, discover_sidecar_subtitles, parse_ass_dialogue_text,
    parse_ass_fallback, parse_srt, parse_subtitles, parse_webvtt,
};
pub use tracks::{
    AudioTrackInfo, SubtitleFormat, SubtitleTrackInfo, TrackId, TrackInventory, TrackKind,
    TrackSelection, VideoTrackInfo,
};

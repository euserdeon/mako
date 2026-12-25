//! Windows 11 native media playback infrastructure for Mako Media (`mako-media.exe`).
//!
//! - [`audio_dsp`]: Drift resampling (`rubato`) and pitch-preserving speed (`wsola`).
//! - [`audio_ring`]: Lock-free SPSC audio ring buffer and [`media_core::MasterClock`] bridge.
//! - [`audio_sink`]: Event-driven WASAPI output sink with live default-device hot-swap.
//! - [`backend`]: Decoder backends (FFmpeg 8.x + `D3D11VA` zero-copy with software fallback).
//! - `runtime_dll`: Where FFmpeg and libass may be loaded from, and nowhere else.
//! - [`shader`]: HLSL compilation (`video_present.hlsl`) and YUV/P010/HDR constant-buffer math.
//! - [`video_pipeline`]: D3D11 flip-model video presenter with zero-copy D3D11VA and software upload.

pub mod audio_dsp;
pub mod audio_ring;
pub mod audio_sink;
pub mod backend;
mod runtime_dll;
pub mod shader;
pub mod smtc;
pub mod subtitles;
pub mod thumbnail_worker;
pub mod ui;
pub mod video_pipeline;

pub use audio_dsp::{AudioDspPipeline, MAX_DRIFT_ADJUSTMENT};
pub use audio_ring::{
    AudioClockShared, AudioRingConsumer, AudioRingProducer, DEFAULT_RING_CAPACITY_MS,
    audio_ring_channel,
};
pub use audio_sink::WasapiAudioSink;
pub use backend::{
    AdaptiveMediaBackend, DecodedVideoFrame, EmbeddedSubtitleMessage, FfmpegMediaBackend,
    MediaFoundationBackend, WakeCallback,
};
pub use shader::VideoShaderParams;
pub use smtc::{MediaSmtcPublisher, SmtcCommand, SmtcMetadata, SmtcNavCaps, SmtcPlaybackState};
pub use subtitles::{
    ActiveSubtitleMode, SubtitleCompositor, SubtitleEngine, SubtitlePaintKey, SubtitleRenderContent,
};
pub use thumbnail_worker::ThumbnailWorker;
pub use ui::{default_media_prefs_path, run_media_app};
pub use video_pipeline::{VideoFrameSurface, VideoPresenter};

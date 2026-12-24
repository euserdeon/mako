//! Media decoder backends implementing [`media_core::MediaBackend`].
//!
//! # Architectural Review Note
//! The initial production backend is [`ffmpeg`] (FFmpeg 8.x `libavformat`/`libavcodec`/
//! `libavutil`/`libswresample` + `D3D11VA` zero-copy with software fallback). Per project plan,
//! this backend choice is **flagged for architectural review in the coming months** as Windows
//! Media Foundation, Vulkan Video, and pure-Rust decoders evolve. All FFmpeg FFI and types stay
//! strictly encapsulated inside `backend::ffmpeg` behind [`media_core::MediaBackend`].

pub mod ffmpeg;

pub use ffmpeg::{DecodedVideoFrame, EmbeddedSubtitleMessage, FfmpegMediaBackend, WakeCallback};

//! Runtime-loaded FFmpeg 8.x (`avutil-60`, `swresample-6`, `avcodec-62`, `avformat-62`) decoder
//! backend with zero-copy `D3D11VA` acceleration and automatic per-stream software fallback.
//!
//! # Architectural Review Note
//! FFmpeg is the initial universal backend chosen for PR 4 to cover MKV, MP4, FLAC, Opus, AV1,
//! HEVC, H.264, HDR10 PQ/HLG, and chapters. It is explicitly marked for **future review over the
//! coming months** — keeping every FFmpeg type private to this module ensures a future backend
//! replacement requires zero changes to `media-core`, the D3D11 presenter, the WASAPI engine, or UI.
//!
//! # Windows Runtime Loading (Zero Build-Time SDK Friction)
//! Shared DLLs (`avutil-60.dll`, `swresample-6.dll`, `avcodec-62.dll`, `avformat-62.dll`) are
//! loaded by their whole path (`media::runtime_dll`) when playback opens media:
//! 1. Next to the running executable (`mako-media.exe`, bundled by `scripts/package-release.ps1`).
//! 2. Directory pointed to by `MAKO_FFMPEG_DIR` (if set, for local development; an absolute path).
//!
//! `PATH` and the current folder are never searched.
//!
//! Major ABI versions (`60 / 6 / 62 / 62`) are verified at load time before any struct access.

pub(crate) mod audio_decoder;
pub(crate) mod demuxer;
pub(crate) mod ffi;
pub mod session;
pub(crate) mod video_decoder;
pub(crate) mod wrappers;

pub use session::{EmbeddedSubtitleMessage, FfmpegMediaBackend, WakeCallback};
pub use video_decoder::DecodedVideoFrame;

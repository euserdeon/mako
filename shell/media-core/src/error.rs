//! Typed domain errors for Mako Media playback and persistence.

use thiserror::Error;

/// Platform-agnostic media errors surfaced from backends and domain operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MediaError {
    #[error("media source not found: {path}")]
    NotFound { path: String },

    #[error("unsupported media container or codec: {detail}")]
    UnsupportedFormat { detail: String },

    #[error("failed to open media source: {detail}")]
    OpenFailed { detail: String },

    #[error("decoder error: {detail}")]
    DecodeFailed { detail: String },

    #[error("seek failed: {detail}")]
    SeekFailed { detail: String },

    #[error("audio output unavailable: {detail}")]
    AudioDeviceUnavailable { detail: String },

    #[error("stream rejected by safety guard: {detail}")]
    StreamLimitExceeded { detail: String },

    #[error("invalid media preferences: {detail}")]
    InvalidPreferences { detail: String },
}

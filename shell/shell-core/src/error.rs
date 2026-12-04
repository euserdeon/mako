use thiserror::Error;

/// Domain-level errors produced by `shell-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("failed to read or write dock config at {path}: {source}")]
    ConfigIo {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to parse dock config JSON: {0}")]
    ConfigParse(#[from] serde_json::Error),

    #[error("invalid dock item index: {0}")]
    InvalidIndex(usize),
}

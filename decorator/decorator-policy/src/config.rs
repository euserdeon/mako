//! Persistent configuration for the optional third-party Win32 titlebar decorator
//! (`%APPDATA%\MakoShell\decorator.json`). Disabled by default (`enabled: false`).

use std::path::{Path, PathBuf};

use mako_chrome::TrafficLightSide;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Errors returned when loading or saving `decorator.json`.
#[derive(Debug, Error)]
pub enum DecoratorConfigError {
    #[error("failed to read or write decorator config at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse or serialize decorator config JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Process filtering strategy applied on top of the immutable safety denylist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterMode {
    /// Only decorate applications explicitly listed in `allowlist` (recommended preview default).
    #[default]
    Allowlist,
    /// Decorate eligible standard Win32 windows except those in the immutable & user denylists.
    Denylist,
}

/// User configuration stored in `%APPDATA%\MakoShell\decorator.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecoratorConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    /// Master opt-in switch. Strictly `false` by default so Mako core stays 100% hook-free.
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub filter_mode: FilterMode,
    #[serde(default)]
    pub traffic_light_side: TrafficLightSide,
    #[serde(default = "default_true")]
    pub sync_theme: bool,
    /// Normalized executable stems (e.g. `"notepad"`, `"7zfm"`) allowed in `Allowlist` mode.
    #[serde(default = "default_allowlist")]
    pub allowlist: Vec<String>,
    /// User-defined executable stems excluded in `Denylist` (and `Allowlist`) modes.
    #[serde(default)]
    pub denylist: Vec<String>,
    /// Automatically exclude binaries launched from common game library directories.
    #[serde(default = "default_true")]
    pub exclude_game_directories: bool,
    /// Automatically exclude processes loading 3D/game/overlay graphics modules (Layer 6).
    #[serde(default = "default_true")]
    pub exclude_3d_graphics_modules: bool,
    /// Number of runtime faults before a `(exe, class)` pair is quarantined for the session.
    #[serde(default = "default_quarantine_threshold")]
    pub max_faults_before_quarantine: u32,
}

const fn default_version() -> u32 {
    1
}

const fn default_true() -> bool {
    true
}

const fn default_quarantine_threshold() -> u32 {
    1
}

fn default_allowlist() -> Vec<String> {
    vec![
        "notepad".to_string(),
        "notepad++".to_string(),
        "7zfm".to_string(),
        "putty".to_string(),
        "winscp".to_string(),
        "totalcmd64".to_string(),
        "wordpad".to_string(),
    ]
}

impl Default for DecoratorConfig {
    fn default() -> Self {
        Self {
            version: default_version(),
            enabled: false,
            filter_mode: FilterMode::Allowlist,
            traffic_light_side: TrafficLightSide::Left,
            sync_theme: true,
            allowlist: default_allowlist(),
            denylist: Vec::new(),
            exclude_game_directories: true,
            exclude_3d_graphics_modules: true,
            max_faults_before_quarantine: default_quarantine_threshold(),
        }
    }
}

impl DecoratorConfig {
    /// Returns the default per-user config path `%APPDATA%\MakoShell\decorator.json`.
    pub fn default_path() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MakoShell")
            .join("decorator.json")
    }

    pub fn from_json_str(raw: &str) -> Result<Self, DecoratorConfigError> {
        Ok(serde_json::from_str(raw)?)
    }

    pub fn to_json_pretty(&self) -> Result<String, DecoratorConfigError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn load_or_create(path: &Path) -> Result<Self, DecoratorConfigError> {
        if path.exists() {
            let raw = std::fs::read_to_string(path).map_err(|source| DecoratorConfigError::Io {
                path: path.display().to_string(),
                source,
            })?;
            Self::from_json_str(&raw)
        } else {
            let cfg = Self::default();
            cfg.save(path)?;
            Ok(cfg)
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), DecoratorConfigError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| DecoratorConfigError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let json = self.to_json_pretty()?;
        std::fs::write(path, json).map_err(|source| DecoratorConfigError::Io {
            path: path.display().to_string(),
            source,
        })
    }
}

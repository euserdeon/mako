//! Persistent Finder preferences stored in `%APPDATA%\MakoShell\finder.json`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shell_core::{CoreError, ScreenRect};

use crate::model::{SortColumn, SortOrder, ViewMode};
use crate::theme::FinderThemeMode;

/// Persistent user configuration for Mako Finder.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FinderConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub theme: FinderThemeMode,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default)]
    pub sort_column: SortColumn,
    #[serde(default)]
    pub sort_order: SortOrder,
    #[serde(default = "default_folders_first")]
    pub folders_first: bool,
    #[serde(default)]
    pub show_hidden: bool,
    #[serde(default = "default_show_path_bar")]
    pub show_path_bar: bool,
    #[serde(default)]
    pub show_preview_pane: bool,
    #[serde(default)]
    pub pinned_favorites: Vec<PathBuf>,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_column_widths")]
    pub list_column_widths: [f32; 4],
    #[serde(default = "default_miller_width")]
    pub miller_column_width: f32,
    #[serde(default = "default_user_zoom_scale")]
    pub user_zoom_scale: f32,
    #[serde(default)]
    pub window_rect: Option<ScreenRect>,
}

const fn default_version() -> u32 {
    1
}

const fn default_folders_first() -> bool {
    true
}

const fn default_show_path_bar() -> bool {
    true
}

const fn default_sidebar_width() -> f32 {
    214.0
}

const fn default_column_widths() -> [f32; 4] {
    // [Name_weight_or_min, Size, Kind, Date Modified]
    [420.0, 96.0, 148.0, 210.0]
}

const fn default_miller_width() -> f32 {
    244.0
}

const fn default_user_zoom_scale() -> f32 {
    1.0
}

impl Default for FinderConfig {
    fn default() -> Self {
        Self {
            version: default_version(),
            theme: FinderThemeMode::Dark,
            view_mode: ViewMode::List,
            sort_column: SortColumn::Name,
            sort_order: SortOrder::Asc,
            folders_first: default_folders_first(),
            show_hidden: false,
            show_path_bar: default_show_path_bar(),
            show_preview_pane: false,
            pinned_favorites: Vec::new(),
            sidebar_width: default_sidebar_width(),
            list_column_widths: default_column_widths(),
            miller_column_width: default_miller_width(),
            user_zoom_scale: default_user_zoom_scale(),
            window_rect: None,
        }
    }
}

impl FinderConfig {
    pub fn load_or_create(path: &Path) -> Self {
        if path.exists()
            && let Ok(raw) = std::fs::read_to_string(path)
            && let Ok(mut cfg) = serde_json::from_str::<Self>(&raw)
        {
            cfg.clamp_geometry();
            return cfg;
        }
        let cfg = Self::default();
        let _ = cfg.save(path);
        cfg
    }

    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| CoreError::ConfigIo {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json).map_err(|source| CoreError::ConfigIo {
            path: path.display().to_string(),
            source,
        })
    }

    pub fn clamp_geometry(&mut self) {
        self.sidebar_width = self.sidebar_width.clamp(168.0, 340.0);
        self.miller_column_width = self.miller_column_width.clamp(180.0, 420.0);
        self.list_column_widths[0] = self.list_column_widths[0].clamp(160.0, 1200.0);
        self.list_column_widths[1] = self.list_column_widths[1].clamp(64.0, 240.0);
        self.list_column_widths[2] = self.list_column_widths[2].clamp(84.0, 320.0);
        self.list_column_widths[3] = self.list_column_widths[3].clamp(130.0, 360.0);
        self.user_zoom_scale = self.user_zoom_scale.clamp(0.75, 2.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_round_trips_and_clamps() {
        let mut cfg = FinderConfig {
            sidebar_width: 999.0,
            ..FinderConfig::default()
        };
        cfg.clamp_geometry();
        assert_eq!(cfg.sidebar_width, 340.0);

        let json = serde_json::to_string(&cfg).expect("serialize");
        let parsed: FinderConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, cfg);

        // Legacy finder.json without new Pro fields loads cleanly with defaults.
        let legacy: FinderConfig = serde_json::from_str(r#"{"version":1}"#).expect("legacy json");
        assert!(legacy.show_path_bar);
        assert!(!legacy.show_preview_pane);
        assert!(legacy.pinned_favorites.is_empty());
    }
}

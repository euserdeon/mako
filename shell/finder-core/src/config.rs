//! Persistent Finder preferences stored in `%APPDATA%\MakoShell\finder.json`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shell_core::{CoreError, ScreenRect};

use crate::group::GroupBy;
use crate::model::{FinderLocation, SortColumn, SortOrder, ViewMode};
use crate::search::SearchFilter;
use crate::theme::FinderThemeMode;

/// Per-folder sort preference persisted inside `FinderConfig::folder_sorts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSortPref {
    pub column: SortColumn,
    pub order: SortOrder,
}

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
    /// Per-folder sort overrides keyed by normalized location (e.g. Downloads sorted by newest).
    #[serde(default)]
    pub folder_sorts: HashMap<String, FolderSortPref>,
    /// What a folder is grouped by when nothing else was chosen for it.
    #[serde(default)]
    pub group_by: GroupBy,
    /// What *Use Groups* goes back to.
    #[serde(default = "default_last_group_by")]
    pub last_group_by: GroupBy,
    /// What each folder is grouped by, by the key of `folder_sorts`.
    #[serde(default)]
    pub folder_groups: HashMap<String, GroupBy>,
    /// The columns of the list after the name, in order.
    #[serde(default = "default_list_columns")]
    pub list_columns: Vec<SortColumn>,
    #[serde(default = "default_tags_column_width")]
    pub tags_column_width: f32,
    #[serde(default = "default_true")]
    pub show_status_bar: bool,
    #[serde(default = "default_true")]
    pub show_sidebar: bool,
    /// The tab bar with a single tab too.
    #[serde(default)]
    pub show_tab_bar: bool,
    /// The size of the files' names, in points.
    #[serde(default = "default_text_size")]
    pub text_size: u8,
    /// Between the icons, 1 as they come.
    #[serde(default = "default_grid_spacing")]
    pub grid_spacing: f32,
    /// The name at the right of the icon, not below it.
    #[serde(default)]
    pub labels_on_the_right: bool,
    /// A line more under the name of an icon: how many items a folder has, how large a picture is.
    #[serde(default)]
    pub show_item_info: bool,
    /// The size of the folders too, in the list.
    #[serde(default)]
    pub calculate_all_sizes: bool,
    /// The last folders visited, the latest first.
    #[serde(default)]
    pub recent_folders: Vec<PathBuf>,
    /// The searches kept in the sidebar, macOS' smart folders.
    #[serde(default)]
    pub saved_searches: Vec<SavedSearch>,
    /// The sections of the sidebar that show only their title.
    #[serde(default)]
    pub folded_sections: Vec<String>,
}

/// A search that is made again each time it is opened.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SavedSearch {
    pub root: PathBuf,
    pub query: String,
    #[serde(default, skip_serializing_if = "SearchFilter::is_none")]
    pub filter: SearchFilter,
}

/// The most folders *Recent Folders* remembers, as on the Mac.
const RECENT_FOLDERS: usize = 10;

pub const TEXT_SIZES: [u8; 7] = [10, 11, 12, 13, 14, 15, 16];

const fn default_true() -> bool {
    true
}

const fn default_last_group_by() -> GroupBy {
    GroupBy::Kind
}

fn default_list_columns() -> Vec<SortColumn> {
    vec![SortColumn::Size, SortColumn::Kind, SortColumn::Modified]
}

const fn default_tags_column_width() -> f32 {
    120.0
}

const fn default_text_size() -> u8 {
    12
}

const fn default_grid_spacing() -> f32 {
    1.0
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
            folder_sorts: HashMap::new(),
            group_by: GroupBy::None,
            last_group_by: default_last_group_by(),
            folder_groups: HashMap::new(),
            list_columns: default_list_columns(),
            tags_column_width: default_tags_column_width(),
            show_status_bar: true,
            show_sidebar: true,
            show_tab_bar: false,
            text_size: default_text_size(),
            grid_spacing: default_grid_spacing(),
            labels_on_the_right: false,
            show_item_info: false,
            calculate_all_sizes: false,
            recent_folders: Vec::new(),
            saved_searches: Vec::new(),
            folded_sections: Vec::new(),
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
        self.tags_column_width = self.tags_column_width.clamp(64.0, 360.0);
        self.text_size = self.text_size.clamp(TEXT_SIZES[0], TEXT_SIZES[TEXT_SIZES.len() - 1]);
        self.grid_spacing = self.grid_spacing.clamp(0.5, 2.0);
        // Each column once, and the name is always there.
        let mut seen = vec![SortColumn::Name];
        self.list_columns.retain(|column| !seen.contains(column) && {
            seen.push(*column);
            true
        });
        self.recent_folders.truncate(RECENT_FOLDERS);
    }

    /// How much larger than as they come the names of the files are.
    pub fn text_scale(&self) -> f32 {
        f32::from(self.text_size) / f32::from(default_text_size())
    }

    /// How wide a column of the list after the name is. The dates share theirs.
    pub fn list_column_width(&self, column: SortColumn) -> f32 {
        match column {
            SortColumn::Name => self.list_column_widths[0],
            SortColumn::Size => self.list_column_widths[1],
            SortColumn::Kind => self.list_column_widths[2],
            SortColumn::Modified | SortColumn::DateAdded | SortColumn::LastOpened => self.list_column_widths[3],
            SortColumn::Tags => self.tags_column_width,
        }
    }

    pub fn set_list_column_width(&mut self, column: SortColumn, width: f32) {
        match column {
            SortColumn::Name => self.list_column_widths[0] = width,
            SortColumn::Size => self.list_column_widths[1] = width,
            SortColumn::Kind => self.list_column_widths[2] = width,
            SortColumn::Modified | SortColumn::DateAdded | SortColumn::LastOpened => {
                self.list_column_widths[3] = width;
            }
            SortColumn::Tags => self.tags_column_width = width,
        }
    }

    /// Shows the column of the list, or takes it out. The name stays.
    pub fn toggle_list_column(&mut self, column: SortColumn) {
        if column == SortColumn::Name {
            return;
        }
        if let Some(at) = self.list_columns.iter().position(|&shown| shown == column) {
            self.list_columns.remove(at);
        } else {
            self.list_columns.push(column);
        }
    }

    /// What `location` is grouped by.
    pub fn group_for_location(&self, location: &FinderLocation) -> GroupBy {
        self.folder_groups.get(&Self::location_sort_key(location)).copied().unwrap_or(self.group_by)
    }

    pub fn set_group_for_location(&mut self, location: &FinderLocation, by: GroupBy) {
        let key = Self::location_sort_key(location);
        if self.folder_groups.len() >= 256 && !self.folder_groups.contains_key(&key) {
            self.folder_groups.clear();
        }
        if by != GroupBy::None {
            self.last_group_by = by;
        }
        self.folder_groups.insert(key, by);
    }

    /// Keeps a search in the sidebar.
    pub fn save_search(&mut self, search: SavedSearch) {
        if !self.saved_searches.contains(&search) {
            self.saved_searches.push(search);
        }
    }

    /// Says that `folder` was visited. Whether the list changed.
    pub fn note_recent_folder(&mut self, folder: &Path) -> bool {
        if self.recent_folders.first().is_some_and(|last| last == folder) {
            return false;
        }
        self.recent_folders.retain(|known| known != folder);
        self.recent_folders.insert(0, folder.to_path_buf());
        self.recent_folders.truncate(RECENT_FOLDERS);
        true
    }

    /// Canonical key used to remember per-folder sort order in `folder_sorts`.
    pub fn location_sort_key(location: &FinderLocation) -> String {
        match location {
            FinderLocation::Directory(p) => p
                .to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase(),
            FinderLocation::Recents => "virtual:recents".to_string(),
            FinderLocation::Applications => "virtual:applications".to_string(),
            FinderLocation::ThisPc => "virtual:this_pc".to_string(),
            FinderLocation::Trash => "virtual:trash".to_string(),
            FinderLocation::Tag(color) => format!("virtual:tag:{color:?}").to_ascii_lowercase(),
            FinderLocation::Search { root, .. } => format!(
                "virtual:search:{}",
                root.to_string_lossy()
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_ascii_lowercase()
            ),
        }
    }

    /// Returns whether `location` is a "most-recent-first" special folder by default (Downloads / Recents).
    pub fn is_recent_first_location(location: &FinderLocation) -> bool {
        match location {
            FinderLocation::Recents => true,
            FinderLocation::Directory(p) => p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("downloads")),
            _ => false,
        }
    }

    /// Effective `(SortColumn, SortOrder)` for `location`: per-folder override first, then
    /// macOS smart defaults (`Downloads` -> Date Added newest first, `Recents` -> Modified newest first),
    /// falling back to the global `(sort_column, sort_order)`.
    pub fn sort_for_location(&self, location: &FinderLocation) -> (SortColumn, SortOrder) {
        let key = Self::location_sort_key(location);
        if let Some(pref) = self.folder_sorts.get(&key) {
            return (pref.column, pref.order);
        }
        match location {
            FinderLocation::Directory(p)
                if p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case("downloads")) =>
            {
                (SortColumn::DateAdded, SortOrder::Desc)
            }
            FinderLocation::Recents => (SortColumn::Modified, SortOrder::Desc),
            _ => (self.sort_column, self.sort_order),
        }
    }

    /// Records a user-selected sort preference for `location` (and updates the global default for
    /// standard directories while keeping special folders like Downloads/Recents independent).
    pub fn set_sort_for_location(
        &mut self,
        location: &FinderLocation,
        column: SortColumn,
        order: SortOrder,
    ) {
        let key = Self::location_sort_key(location);
        if self.folder_sorts.len() >= 256 && !self.folder_sorts.contains_key(&key) {
            self.folder_sorts.clear();
        }
        self.folder_sorts
            .insert(key, FolderSortPref { column, order });
        if !Self::is_recent_first_location(location) {
            self.sort_column = column;
            self.sort_order = order;
        }
    }
}

// Windows alone: only there are folders between the `\` of a path.
#[cfg(all(test, windows))]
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
        assert!(legacy.folder_sorts.is_empty());

        // Downloads defaults to DateAdded Desc (most recently downloaded first) while Documents stays Name Asc.
        let dl = FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Downloads"));
        let docs = FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Documents"));
        assert_eq!(legacy.sort_for_location(&dl), (SortColumn::DateAdded, SortOrder::Desc));
        assert_eq!(legacy.sort_for_location(&docs), (SortColumn::Name, SortOrder::Asc));

        let mut per_dir = legacy;
        per_dir.set_sort_for_location(&dl, SortColumn::Name, SortOrder::Asc);
        assert_eq!(per_dir.sort_for_location(&dl), (SortColumn::Name, SortOrder::Asc));
        assert_eq!(per_dir.sort_column, SortColumn::Name);
    }
}

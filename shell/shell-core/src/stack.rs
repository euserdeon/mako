//! Pure-Rust domain model for Dock Stacks (pinned folders), sorting, view resolution,
//! and subfolder Back/Forward navigation state.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

/// How a Dock Stack's popover presents folder contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackViewMode {
    /// Fan when there are 8 or fewer items, Grid when there are more (macOS Automatic).
    #[default]
    Auto,
    /// Compact vertical stack list anchored above the Dock icon (up to 8 items + "Open in Finder").
    Fan,
    /// Scrollable 4-column icon grid with subfolder drill-down.
    Grid,
    /// Compact scrollable vertical list with small icons and metadata.
    List,
}

/// Concrete view mode resolved from [`StackViewMode`] and the folder's entry count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectiveStackView {
    Fan,
    Grid,
    List,
}

impl StackViewMode {
    /// Maximum items shown inline in Fan view before showing "+N more in Finder".
    pub const FAN_MAX_ITEMS: usize = 8;

    /// Resolves `Auto` into a concrete presentation based on `item_count` and whether the user
    /// has drilled into a subfolder (subfolders always use Grid/List for Back/Forward navigation).
    pub const fn resolve(self, item_count: usize, in_subfolder: bool) -> EffectiveStackView {
        match self {
            Self::Auto => {
                if !in_subfolder && item_count <= Self::FAN_MAX_ITEMS {
                    EffectiveStackView::Fan
                } else {
                    EffectiveStackView::Grid
                }
            }
            Self::Fan => {
                if in_subfolder {
                    EffectiveStackView::List
                } else {
                    EffectiveStackView::Fan
                }
            }
            Self::Grid => EffectiveStackView::Grid,
            Self::List => EffectiveStackView::List,
        }
    }
}

/// Ordering applied to items inside a Dock Stack popover and preview icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackSortBy {
    Name,
    #[default]
    DateModified,
    DateCreated,
    Kind,
}

/// Visual icon style shown on the Dock for a pinned Stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StackDisplayAs {
    /// Classic sculpted folder icon.
    Folder,
    /// Layered fan/pile of the top items inside the folder.
    #[default]
    Stack,
}

/// A user-pinned folder Stack stored in `dock.json` and shown in the right-hand section of the Dock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedStack {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub view_mode: StackViewMode,
    #[serde(default)]
    pub sort_by: StackSortBy,
    #[serde(default)]
    pub display_as: StackDisplayAs,
}

impl PinnedStack {
    /// Builds a `PinnedStack` from a folder path, normalizing trailing separators and deriving a
    /// stable lowercase id and display name. Returns `None` if `raw_path` is empty.
    pub fn from_folder_path(raw_path: &str) -> Option<Self> {
        let path = normalize_folder_path(raw_path)?;
        let name = folder_display_name(&path);
        let id = stack_id_for_path(&path);
        Some(Self {
            id,
            name,
            path,
            view_mode: StackViewMode::default(),
            sort_by: StackSortBy::default(),
            display_as: StackDisplayAs::default(),
        })
    }

    /// Normalizes path, display name, and id after deserializing untrusted or hand-edited JSON.
    pub fn sanitize(self) -> Option<Self> {
        let path = normalize_folder_path(&self.path)?;
        let name = if self.name.trim().is_empty() {
            folder_display_name(&path)
        } else {
            self.name.trim().to_string()
        };
        let id = if self.id.trim().is_empty() {
            stack_id_for_path(&path)
        } else {
            self.id.trim().to_ascii_lowercase()
        };
        Some(Self {
            id,
            name,
            path,
            view_mode: self.view_mode,
            sort_by: self.sort_by,
            display_as: self.display_as,
        })
    }

    /// Case-insensitive comparison key for deduplicating pinned folder paths.
    pub fn normalized_path_key(&self) -> String {
        normalize_folder_path(&self.path)
            .unwrap_or_else(|| self.path.trim().to_string())
            .to_ascii_lowercase()
    }
}

/// Trims whitespace and redundant trailing separators while preserving drive roots (`C:\`).
pub fn normalize_folder_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    // Preserve drive roots such as `C:\` or `D:/`.
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let rest = &trimmed[2..];
        if rest.is_empty() || rest.chars().all(|c| c == '\\' || c == '/') {
            return Some(format!("{}:\\", bytes[0].to_ascii_uppercase() as char));
        }
    }
    let stripped = trimmed.trim_end_matches(['\\', '/']);
    if stripped.is_empty() {
        Some(trimmed.to_string())
    } else {
        Some(stripped.to_string())
    }
}

/// Derives a clean human-readable folder title from a normalized path.
pub fn folder_display_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        return path.to_string();
    }
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        return format!("{trimmed}\\");
    }
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .filter(|seg| !seg.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

/// Builds a deterministic lowercase utility id for a folder path (prefixed with `"stack:"`).
pub fn stack_id_for_path(path: &str) -> String {
    let norm = normalize_folder_path(path)
        .unwrap_or_else(|| path.trim().to_string())
        .to_ascii_lowercase();
    // FNV-1a 64-bit hash keeps ids short and filesystem/key-safe while avoiding collisions.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in norm.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("stack:{hash:016x}")
}

/// Lightweight metadata for a single file or subfolder inside a Stack popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub modified_unix: i64,
    pub created_unix: i64,
    pub extension: String,
}

impl StackEntry {
    /// Stable lowercase extension extracted from `name` (empty for directories or extensionless files).
    pub fn extension_from_name(name: &str, is_dir: bool) -> String {
        if is_dir {
            return String::new();
        }
        match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => ext.to_ascii_lowercase(),
            _ => String::new(),
        }
    }
}

/// Sorts Stack entries in-place according to `sort_by`.
pub fn sort_stack_entries(entries: &mut [StackEntry], sort_by: StackSortBy) {
    entries.sort_by(|a, b| match sort_by {
        StackSortBy::Name => natural_cmp_ascii_ci(&a.name, &b.name),
        StackSortBy::DateModified => b
            .modified_unix
            .cmp(&a.modified_unix)
            .then_with(|| natural_cmp_ascii_ci(&a.name, &b.name)),
        StackSortBy::DateCreated => b
            .created_unix
            .cmp(&a.created_unix)
            .then_with(|| natural_cmp_ascii_ci(&a.name, &b.name)),
        StackSortBy::Kind => b
            .is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.extension.cmp(&b.extension))
            .then_with(|| natural_cmp_ascii_ci(&a.name, &b.name)),
    });
}

/// Case-insensitive natural ordering (`file2.txt` < `file10.txt`).
pub fn natural_cmp_ascii_ci(a: &str, b: &str) -> Ordering {
    let mut ia = a.bytes().peekable();
    let mut ib = b.bytes().peekable();

    loop {
        match (ia.peek().copied(), ib.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ca), Some(cb)) if ca.is_ascii_digit() && cb.is_ascii_digit() => {
                let mut na = 0u128;
                let mut len_a = 0usize;
                while let Some(d) = ia.peek().copied().filter(u8::is_ascii_digit) {
                    ia.next();
                    na = na.saturating_mul(10).saturating_add((d - b'0') as u128);
                    len_a += 1;
                }
                let mut nb = 0u128;
                let mut len_b = 0usize;
                while let Some(d) = ib.peek().copied().filter(u8::is_ascii_digit) {
                    ib.next();
                    nb = nb.saturating_mul(10).saturating_add((d - b'0') as u128);
                    len_b += 1;
                }
                match na.cmp(&nb) {
                    Ordering::Equal => {
                        if len_a != len_b {
                            return len_a.cmp(&len_b);
                        }
                    }
                    ord => return ord,
                }
            }
            (Some(ca), Some(cb)) => {
                ia.next();
                ib.next();
                let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

/// Formats a byte count cleanly (`42 B`, `12 KB`, `3.4 MB`, `1.2 GB`).
pub fn format_stack_file_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.0} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// One visited folder in a Stack popover's Back/Forward navigation history.
#[derive(Debug, Clone, PartialEq)]
pub struct StackHistoryEntry {
    pub path: String,
    pub title: String,
    pub scroll_y: f32,
}

/// Pure Back/Forward navigation state machine for drilling into subfolders inside a Stack popover.
#[derive(Debug, Clone)]
pub struct StackNavState {
    root_path: String,
    history: Vec<StackHistoryEntry>,
    cursor: usize,
}

impl StackNavState {
    pub fn new(root_path: String, root_title: String) -> Self {
        let entry = StackHistoryEntry {
            path: root_path.clone(),
            title: root_title,
            scroll_y: 0.0,
        };
        Self {
            root_path,
            history: vec![entry],
            cursor: 0,
        }
    }

    pub fn current(&self) -> &StackHistoryEntry {
        &self.history[self.cursor]
    }

    pub fn current_path(&self) -> &str {
        &self.history[self.cursor].path
    }

    pub fn current_title(&self) -> &str {
        &self.history[self.cursor].title
    }

    pub fn is_at_root(&self) -> bool {
        self.history[self.cursor]
            .path
            .eq_ignore_ascii_case(&self.root_path)
    }

    pub fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.history.len()
    }

    pub fn save_scroll(&mut self, scroll_y: f32) {
        if let Some(cur) = self.history.get_mut(self.cursor) {
            cur.scroll_y = scroll_y.max(0.0);
        }
    }

    /// Drills into a subfolder, saving the current scroll offset and clearing Forward history.
    pub fn navigate_to(&mut self, path: String, title: String, current_scroll_y: f32) {
        if self.current_path().eq_ignore_ascii_case(&path) {
            return;
        }
        self.save_scroll(current_scroll_y);
        self.history.truncate(self.cursor + 1);
        self.history.push(StackHistoryEntry {
            path,
            title,
            scroll_y: 0.0,
        });
        self.cursor = self.history.len() - 1;
    }

    /// Navigates backward in history, restoring the visited folder's saved scroll offset.
    pub fn go_back(&mut self, current_scroll_y: f32) -> Option<f32> {
        if !self.can_go_back() {
            return None;
        }
        self.save_scroll(current_scroll_y);
        self.cursor -= 1;
        Some(self.history[self.cursor].scroll_y)
    }

    /// Navigates forward in history, restoring the visited folder's saved scroll offset.
    pub fn go_forward(&mut self, current_scroll_y: f32) -> Option<f32> {
        if !self.can_go_forward() {
            return None;
        }
        self.save_scroll(current_scroll_y);
        self.cursor += 1;
        Some(self.history[self.cursor].scroll_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_stack_normalizes_paths_and_drive_roots() {
        let dl = PinnedStack::from_folder_path(r"  C:\Users\Alex\Downloads\  ").unwrap();
        assert_eq!(dl.path, r"C:\Users\Alex\Downloads");
        assert_eq!(dl.name, "Downloads");
        assert!(dl.id.starts_with("stack:"));
        assert_eq!(dl.view_mode, StackViewMode::Auto);
        assert_eq!(dl.sort_by, StackSortBy::DateModified);
        assert_eq!(dl.display_as, StackDisplayAs::Stack);

        let drive = PinnedStack::from_folder_path(r"d:\").unwrap();
        assert_eq!(drive.path, r"D:\");
        assert_eq!(drive.name, r"D:\");

        assert!(PinnedStack::from_folder_path("   ").is_none());
    }

    #[test]
    fn stack_view_mode_auto_resolves_fan_vs_grid_and_subfolders() {
        assert_eq!(
            StackViewMode::Auto.resolve(0, false),
            EffectiveStackView::Fan
        );
        assert_eq!(
            StackViewMode::Auto.resolve(8, false),
            EffectiveStackView::Fan
        );
        assert_eq!(
            StackViewMode::Auto.resolve(9, false),
            EffectiveStackView::Grid
        );
        assert_eq!(
            StackViewMode::Auto.resolve(3, true),
            EffectiveStackView::Grid
        );
        assert_eq!(
            StackViewMode::Fan.resolve(3, true),
            EffectiveStackView::List
        );
        assert_eq!(
            StackViewMode::List.resolve(20, false),
            EffectiveStackView::List
        );
    }

    #[test]
    fn sort_stack_entries_handles_name_dates_and_kind() {
        let mk = |name: &str, is_dir: bool, m: i64, c: i64| StackEntry {
            name: name.to_string(),
            path: format!(r"C:\Dl\{name}"),
            is_dir,
            size_bytes: 100,
            modified_unix: m,
            created_unix: c,
            extension: StackEntry::extension_from_name(name, is_dir),
        };
        let mut items = vec![
            mk("note10.txt", false, 100, 300),
            mk("note2.txt", false, 500, 100),
            mk("Archive", true, 200, 200),
            mk("photo.png", false, 400, 500),
        ];

        sort_stack_entries(&mut items, StackSortBy::Name);
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["Archive", "note2.txt", "note10.txt", "photo.png"]
        );

        sort_stack_entries(&mut items, StackSortBy::DateModified);
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["note2.txt", "photo.png", "Archive", "note10.txt"]
        );

        sort_stack_entries(&mut items, StackSortBy::DateCreated);
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["photo.png", "note10.txt", "Archive", "note2.txt"]
        );

        sort_stack_entries(&mut items, StackSortBy::Kind);
        assert_eq!(
            items.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["Archive", "photo.png", "note2.txt", "note10.txt"]
        );
    }

    #[test]
    fn stack_nav_state_tracks_back_forward_scroll_and_clears_forward_on_new_branch() {
        let mut nav = StackNavState::new(r"C:\Dl".into(), "Downloads".into());
        assert!(nav.is_at_root());
        assert!(!nav.can_go_back());
        assert!(!nav.can_go_forward());

        nav.navigate_to(r"C:\Dl\SubA".into(), "SubA".into(), 120.0);
        assert!(!nav.is_at_root());
        assert!(nav.can_go_back());
        assert!(!nav.can_go_forward());
        assert_eq!(nav.current_title(), "SubA");

        nav.navigate_to(r"C:\Dl\SubA\Deep".into(), "Deep".into(), 64.0);
        assert_eq!(nav.go_back(30.0), Some(64.0));
        assert_eq!(nav.current_title(), "SubA");
        assert!(nav.can_go_forward());

        assert_eq!(nav.go_forward(64.0), Some(30.0));
        assert_eq!(nav.current_title(), "Deep");
        assert!(!nav.can_go_forward());

        assert_eq!(nav.go_back(30.0), Some(64.0));
        assert_eq!(nav.go_back(64.0), Some(120.0));
        assert!(nav.is_at_root());
        assert!(!nav.can_go_back());
        assert!(nav.can_go_forward());

        // Picking a new branch clears Forward history.
        nav.navigate_to(r"C:\Dl\SubB".into(), "SubB".into(), 120.0);
        assert!(!nav.can_go_forward());
        assert!(nav.can_go_back());
        assert_eq!(nav.current_title(), "SubB");
    }
}

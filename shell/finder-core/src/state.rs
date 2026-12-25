//! Complete Finder domain state: multi-tabs, navigation history, selection,
//! Miller columns, inline rename, Quick Look, Drag & Drop, and sidebar model.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use mako_ui::widgets::text_field::TextField;
use shell_core::IconBitmap;
use shell_core::i18n::finder_strings;
use shell_ports::{DiskKind, DriveVolume};

use crate::config::FinderConfig;
use crate::group::{FileGroup, Grouping};
use crate::model::{
    FileEntry, FinderLocation, SidebarIconKind, SidebarItem, SidebarSection, SortColumn, SortOrder,
    ViewMode,
};
use crate::picker::{PickerRule, PickerState};
use crate::search::name_has;
use crate::sort::sort_entries;
use crate::tags::{TagColor, TagStore};
use crate::theme::{FinderTheme, FinderThemeMode};
use crate::undo::{BatchRenameState, UndoStack};

/// Multi-selection state supporting single-click, Ctrl-toggle, Shift-range, and Ctrl+A.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectionState {
    selected: HashSet<usize>,
    pub anchor: Option<usize>,
    pub lead: Option<usize>,
}

impl SelectionState {
    pub fn clear(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.lead = None;
    }

    pub fn is_selected(&self, idx: usize) -> bool {
        self.selected.contains(&idx)
    }

    pub fn len(&self) -> usize {
        self.selected.len()
    }

    pub fn is_empty(&self) -> bool {
        self.selected.is_empty()
    }

    pub fn select_only(&mut self, idx: usize) {
        self.selected.clear();
        self.selected.insert(idx);
        self.anchor = Some(idx);
        self.lead = Some(idx);
    }

    pub fn toggle(&mut self, idx: usize) {
        if !self.selected.remove(&idx) {
            self.selected.insert(idx);
        }
        self.anchor = Some(idx);
        self.lead = Some(idx);
    }

    pub fn select_range_to(&mut self, idx: usize, max_len: usize) {
        if max_len == 0 {
            self.clear();
            return;
        }
        let target = idx.min(max_len - 1);
        let start = self.anchor.unwrap_or(target).min(max_len - 1);
        let (lo, hi) = if start <= target {
            (start, target)
        } else {
            (target, start)
        };
        self.selected.clear();
        for i in lo..=hi {
            self.selected.insert(i);
        }
        self.anchor = Some(start);
        self.lead = Some(target);
    }

    pub fn select_all(&mut self, len: usize) {
        self.selected.clear();
        for i in 0..len {
            self.selected.insert(i);
        }
        if len > 0 {
            self.anchor = Some(0);
            self.lead = Some(len - 1);
        } else {
            self.anchor = None;
            self.lead = None;
        }
    }

    pub fn set_indices(&mut self, indices: impl IntoIterator<Item = usize>) {
        self.selected.clear();
        let mut first = None;
        let mut last = None;
        for idx in indices {
            if first.is_none() {
                first = Some(idx);
            }
            last = Some(idx);
            self.selected.insert(idx);
        }
        self.anchor = first;
        self.lead = last;
    }

    pub fn sorted_indices(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self.selected.iter().copied().collect();
        out.sort_unstable();
        out
    }

    pub fn primary_index(&self) -> Option<usize> {
        self.lead
            .filter(|i| self.selected.contains(i))
            .or_else(|| self.selected.iter().min().copied())
    }
}

/// Single pane inside macOS Miller Column View.
#[derive(Debug, Clone)]
pub struct MillerColumn {
    pub path: PathBuf,
    pub entries: Vec<FileEntry>,
    pub selected_index: Option<usize>,
    /// Per-column smooth vertical scroll (spring + overlay scrollbar fade).
    pub scroll: mako_ui::motion::SmoothScroller,
    pub is_loading: bool,
}

impl MillerColumn {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            entries: Vec::new(),
            selected_index: None,
            scroll: mako_ui::motion::SmoothScroller::new(),
            is_loading: true,
        }
    }

    pub fn selected_entry(&self) -> Option<&FileEntry> {
        self.selected_index.and_then(|i| self.entries.get(i))
    }
}

/// Hidden or illegal Windows filename characters rejected while editing a name.
pub fn is_invalid_filename_char(ch: char) -> bool {
    matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
}

/// Active inline rename editor attached to a visible row/cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameState {
    pub target_path: PathBuf,
    pub entry_index: usize,
    /// Shared single-line text field state (caret, selection, clipboard-aware editing).
    pub field: TextField,
}

impl RenameState {
    /// Creates an inline rename state with macOS-style stem selection (selecting everything
    /// before the last `.ext` for files, or the full name for folders).
    pub fn for_entry(entry_index: usize, entry: &FileEntry) -> Self {
        let char_len = entry.name.chars().count();
        let sel_end = if entry.is_dir {
            char_len
        } else if let Some(dot_byte) = entry.name.rfind('.')
            && dot_byte > 0
        {
            entry.name[..dot_byte].chars().count()
        } else {
            char_len
        };
        let mut field = TextField::new(&entry.name, 0);
        if sel_end > 0 {
            field.select_range(0, sel_end);
        } else {
            field.move_to(0, false);
        }
        Self {
            target_path: entry.path.clone(),
            entry_index,
            field,
        }
    }

    pub fn text(&self) -> &str {
        self.field.text()
    }

    pub fn insert_char(&mut self, ch: char) {
        if !is_invalid_filename_char(ch) {
            self.field.char(ch);
        }
    }

    pub fn insert_str(&mut self, text: &str) -> bool {
        let clean: String = text.chars().filter(|&c| !is_invalid_filename_char(c)).collect();
        self.field.insert(&clean)
    }

    pub fn backspace(&mut self) {
        self.field.delete_back(false);
    }

    pub fn delete_forward(&mut self) {
        self.field.delete_forward(false);
    }

    pub fn move_left(&mut self) {
        let cursor = self.field.cursor().saturating_sub(1);
        self.field.move_to(cursor, false);
    }

    pub fn move_right(&mut self) {
        let cursor = (self.field.cursor() + 1).min(self.field.len());
        self.field.move_to(cursor, false);
    }

    pub fn move_home(&mut self) {
        self.field.move_to(0, false);
    }

    pub fn move_end(&mut self) {
        self.field.move_to(self.field.len(), false);
    }

    pub fn select_all(&mut self) {
        self.field.select_all();
    }
}

/// Decoded content displayed inside the floating Quick Look (`Space`) modal sheet.
#[derive(Debug, Clone)]
pub enum QuickLookContent {
    Loading,
    Image {
        bitmap: IconBitmap,
        natural_width: u32,
        natural_height: u32,
    },
    PdfPage {
        bitmap: IconBitmap,
        page_index: u32,
        page_count: u32,
    },
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    FolderSummary {
        item_count: usize,
    },
    MetadataOnly,
}

/// Floating macOS Quick Look preview overlay state.
#[derive(Debug, Clone)]
pub struct QuickLookState {
    pub entry: FileEntry,
    pub content: QuickLookContent,
    pub scroll_y: f32,
}

/// Clickable breadcrumb segment shown in the Finder Path Bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathSegment {
    pub label: String,
    pub location: FinderLocation,
    pub is_drive: bool,
}

fn is_windows_style_path(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    raw.starts_with(r"\\")
        || raw.contains('\\')
        || (bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
}

fn push_segment_with_sep(base: &mut String, sep: char, part: &str) {
    if !base.is_empty() && !base.ends_with(sep) {
        base.push(sep);
    }
    base.push_str(part);
}

/// Builds clickable breadcrumb segments for the active `FinderLocation`.
pub fn path_breadcrumbs(location: &FinderLocation, drives: &[DriveVolume]) -> Vec<PathSegment> {
    let t = finder_strings();
    match location {
        FinderLocation::Directory(path) => {
            let mut segments = Vec::new();
            let raw = path.to_string_lossy();
            if raw.starts_with(r"\\") {
                // UNC path: \\server\share\sub\dir
                let trimmed = raw.trim_start_matches('\\');
                let parts: Vec<&str> = trimmed.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
                if parts.len() >= 2 {
                    let root = format!(r"\\{}\{}", parts[0], parts[1]);
                    segments.push(PathSegment {
                        label: root.clone(),
                        location: FinderLocation::Directory(PathBuf::from(&root)),
                        is_drive: true,
                    });
                    let mut cur = root;
                    for part in &parts[2..] {
                        push_segment_with_sep(&mut cur, '\\', part);
                        segments.push(PathSegment {
                            label: (*part).to_string(),
                            location: FinderLocation::Directory(PathBuf::from(&cur)),
                            is_drive: false,
                        });
                    }
                    return segments;
                }
            }

            // Drive-rooted Windows path: This PC > Local Disk (C:) > Users > ...
            let bytes = raw.as_bytes();
            if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
                segments.push(PathSegment {
                    label: t.this_pc.to_string(),
                    location: FinderLocation::ThisPc,
                    is_drive: true,
                });
                let letter = (bytes[0] as char).to_ascii_uppercase();
                let root_str = format!("{letter}:\\");
                let root_path = PathBuf::from(&root_str);
                let drive_label = drives
                    .iter()
                    .find(|d| {
                        FinderModel::drive_root_key(&d.root_path).as_deref()
                            == Some(root_str.as_str())
                    })
                    .map(|d| d.display_name.clone())
                    .unwrap_or_else(|| crate::model::directory_display_title(&root_path));
                segments.push(PathSegment {
                    label: drive_label,
                    location: FinderLocation::Directory(root_path),
                    is_drive: true,
                });
                let rest = raw[2..].trim_start_matches(['\\', '/']);
                let mut cur = root_str;
                for part in rest.split(['\\', '/']).filter(|p| !p.is_empty()) {
                    push_segment_with_sep(&mut cur, '\\', part);
                    segments.push(PathSegment {
                        label: part.to_string(),
                        location: FinderLocation::Directory(PathBuf::from(&cur)),
                        is_drive: false,
                    });
                }
                return segments;
            }

            // Generic fallback path (POSIX or relative)
            let mut cur = PathBuf::new();
            for comp in path.components() {
                cur.push(comp.as_os_str());
                let label = comp.as_os_str().to_string_lossy().to_string();
                if !label.is_empty() {
                    segments.push(PathSegment {
                        label,
                        location: FinderLocation::Directory(cur.clone()),
                        is_drive: false,
                    });
                }
            }
            segments
        }
        FinderLocation::Search { root, .. } => {
            let place = if root.as_os_str().is_empty() {
                FinderLocation::ThisPc
            } else {
                FinderLocation::Directory(root.clone())
            };
            let mut segs = path_breadcrumbs(&place, drives);
            segs.push(PathSegment {
                label: location.title(),
                location: location.clone(),
                is_drive: false,
            });
            segs
        }
        FinderLocation::ThisPc => vec![PathSegment {
            label: t.this_pc.to_string(),
            location: FinderLocation::ThisPc,
            is_drive: true,
        }],
        FinderLocation::Recents
        | FinderLocation::Applications
        | FinderLocation::Trash
        | FinderLocation::Tag(_) => vec![PathSegment {
            label: location.title(),
            location: location.clone(),
            is_drive: false,
        }],
    }
}

/// Expands `~`, `~\...`, `%ENV_VAR%`, and `/` separators in a Go to Folder path string.
pub fn expand_folder_input(
    raw: &str,
    home_dir: Option<&Path>,
    env_lookup: impl Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }

    // 1. Expand %VAR% tokens (Windows environment variables like %APPDATA%, %USERPROFILE%).
    let mut expanded = String::with_capacity(trimmed.len() + 16);
    let mut rest = trimmed;
    while let Some(start) = rest.find('%') {
        expanded.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty()
                && let Some(val) = env_lookup(var_name)
            {
                expanded.push_str(&val);
                rest = &after[end + 1..];
                continue;
            }
            expanded.push('%');
            expanded.push_str(var_name);
            expanded.push('%');
            rest = &after[end + 1..];
        } else {
            expanded.push('%');
            rest = after;
        }
    }
    expanded.push_str(rest);

    // 2. Expand leading `~` to user home directory.
    if (expanded == "~" || expanded.starts_with("~/") || expanded.starts_with("~\\"))
        && let Some(home) = home_dir
    {
        let tail = expanded[1..].trim_start_matches(['/', '\\']);
        let home_str = home.to_string_lossy();
        if is_windows_style_path(&home_str) {
            let mut out = home_str.into_owned();
            for part in tail.split(['/', '\\']).filter(|p| !p.is_empty()) {
                push_segment_with_sep(&mut out, '\\', part);
            }
            return Some(PathBuf::from(out));
        }
        let mut out = home.to_path_buf();
        if !tail.is_empty() {
            for part in tail.split(['/', '\\']).filter(|p| !p.is_empty()) {
                out.push(part);
            }
        }
        return Some(out);
    }

    // 3. Normalize forward slashes to Windows backslashes while preserving UNC roots.
    let normalized = expanded.replace('/', "\\");
    if normalized.len() == 2
        && normalized.as_bytes()[0].is_ascii_alphabetic()
        && normalized.as_bytes()[1] == b':'
    {
        return Some(PathBuf::from(format!("{normalized}\\")));
    }
    Some(PathBuf::from(normalized))
}

/// Floating macOS "Go to Folder" (`Ctrl+Shift+G` / `Ctrl+L`) modal state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoToFolderState {
    /// Shared single-line text field state (caret, selection, clipboard-aware editing).
    pub field: TextField,
    pub suggestions: Vec<PathBuf>,
    pub selected_suggestion: Option<usize>,
    pub error: Option<String>,
}

impl GoToFolderState {
    pub fn new(initial_path: &str) -> Self {
        let mut field = TextField::new(initial_path, 0);
        let len = field.len();
        if len > 0 {
            field.select_range(0, len);
        }
        Self {
            field,
            suggestions: Vec::new(),
            selected_suggestion: None,
            error: None,
        }
    }

    pub fn text(&self) -> &str {
        self.field.text()
    }

    fn clear_feedback(&mut self) {
        self.error = None;
        self.selected_suggestion = None;
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.field.char(ch) != mako_ui::widgets::text_field::FieldEvent::Ignored {
            self.clear_feedback();
        }
    }

    pub fn insert_str(&mut self, text: &str) {
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if !clean.is_empty() && self.field.insert(&clean) {
            self.clear_feedback();
        }
    }

    pub fn backspace(&mut self) -> bool {
        let edited = self.field.delete_back(false);
        if edited {
            self.clear_feedback();
        }
        edited
    }

    pub fn delete_forward(&mut self) -> bool {
        let edited = self.field.delete_forward(false);
        if edited {
            self.clear_feedback();
        }
        edited
    }

    pub fn move_left(&mut self) {
        let cursor = self.field.cursor().saturating_sub(1);
        self.field.move_to(cursor, false);
    }

    pub fn move_right(&mut self) {
        let cursor = (self.field.cursor() + 1).min(self.field.len());
        self.field.move_to(cursor, false);
    }

    pub fn move_home(&mut self) {
        self.field.move_to(0, false);
    }

    pub fn move_end(&mut self) {
        self.field.move_to(self.field.len(), false);
    }

    pub fn select_all(&mut self) {
        self.field.select_all();
    }

    pub fn set_suggestions(&mut self, suggestions: Vec<PathBuf>) {
        self.suggestions = suggestions;
        if let Some(sel) = self.selected_suggestion
            && sel >= self.suggestions.len()
        {
            self.selected_suggestion = None;
        }
    }

    pub fn move_suggestion(&mut self, delta: isize) {
        let len = self.suggestions.len();
        if len == 0 {
            self.selected_suggestion = None;
            return;
        }
        let next = match self.selected_suggestion {
            None => {
                if delta >= 0 {
                    0
                } else {
                    len - 1
                }
            }
            Some(cur) => ((cur as isize + delta).rem_euclid(len as isize)) as usize,
        };
        self.selected_suggestion = Some(next);
    }

    /// Replaces the text buffer with the currently highlighted (or first) suggestion,
    /// appending a trailing `\` so the user can keep drilling into subdirectories with Tab.
    pub fn accept_suggestion(&mut self) -> bool {
        let idx = self.selected_suggestion.unwrap_or(0);
        let Some(path) = self.suggestions.get(idx) else {
            return false;
        };
        let mut s = path.to_string_lossy().to_string();
        if !s.ends_with('\\') && !s.ends_with('/') {
            s.push('\\');
        }
        self.field.set_text(&s);
        self.selected_suggestion = None;
        self.error = None;
        true
    }
}

/// Target hovered during an internal Drag & Drop operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTarget {
    SidebarItem {
        section_idx: usize,
        item_idx: usize,
        dir: PathBuf,
    },
    EntryFolder {
        entry_idx: usize,
        dir: PathBuf,
    },
    MillerFolder {
        col_idx: usize,
        entry_idx: usize,
        dir: PathBuf,
    },
    MillerColumnBackground {
        col_idx: usize,
        dir: PathBuf,
    },
    PathBarSegment {
        seg_idx: usize,
        dir: PathBuf,
    },
    /// The folder that is on show, beside its files.
    Here { dir: PathBuf },
}

impl DropTarget {
    /// Whether it is the Recycle Bin of the sidebar, which has no folder.
    pub fn is_the_trash(&self) -> bool {
        self.destination_dir().as_os_str().is_empty()
    }

    pub fn destination_dir(&self) -> &Path {
        match self {
            Self::SidebarItem { dir, .. }
            | Self::EntryFolder { dir, .. }
            | Self::MillerFolder { dir, .. }
            | Self::MillerColumnBackground { dir, .. }
            | Self::PathBarSegment { dir, .. }
            | Self::Here { dir } => dir.as_path(),
        }
    }
}

/// In-flight internal Drag & Drop state (activated after moving > 5px from pointer down).
#[derive(Debug, Clone)]
pub struct DragState {
    pub origin: (f32, f32),
    pub cursor: (f32, f32),
    pub active: bool,
    pub paths: Vec<PathBuf>,
    pub source_dir: Option<PathBuf>,
    pub label: String,
    pub copy_mode: bool,
    pub drop_target: Option<DropTarget>,
    /// It comes from another window, which draws what is carried.
    pub from_outside: bool,
}

/// Live connection state of a mounted volume / network drive shown in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DriveConnectionState {
    #[default]
    Ready,
    Connecting,
    Failed(String),
}

/// Single Finder tab holding location, navigation stacks, entries, selection, and Miller columns.
#[derive(Debug, Clone)]
pub struct FinderTab {
    pub id: u64,
    pub location: FinderLocation,
    pub back_stack: Vec<FinderLocation>,
    pub forward_stack: Vec<FinderLocation>,
    /// Saved vertical scroll offsets matching `back_stack` / `forward_stack` entries.
    pub back_scrolls: Vec<f32>,
    pub forward_scrolls: Vec<f32>,
    pub entries: Vec<FileEntry>,
    /// Indices into `entries` matching the active quick filter (empty filter = all indices).
    pub visible_indices: Vec<usize>,
    /// Which of them a picker lets show; every one without it.
    pub picks: Option<PickerRule>,
    /// What the files that show are grouped by.
    pub grouping: Grouping,
    /// The groups they are in, in order; none when they are not grouped.
    pub groups: Vec<FileGroup>,
    pub selection: SelectionState,
    pub search_query: TextField,
    pub search_active: bool,
    /// The folder the last search was made from, to go back to after one of all the disks.
    pub search_home: Option<PathBuf>,
    pub free_bytes: Option<u64>,
    pub is_loading: bool,
    /// Optional human-readable connecting message shown immediately on click (e.g. network drive).
    pub loading_message: Option<String>,
    /// Non-empty when loading this location failed; renders a Retry card in the content viewport.
    pub load_error: Option<String>,
    pub status_notice: Option<String>,
    /// Miller Column panes active in `ViewMode::Columns`.
    pub miller_columns: Vec<MillerColumn>,
    pub active_miller_col: usize,
}

impl FinderTab {
    pub fn new(id: u64, location: FinderLocation) -> Self {
        let mut tab = Self {
            id,
            location: location.clone(),
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            back_scrolls: Vec::new(),
            forward_scrolls: Vec::new(),
            entries: Vec::new(),
            visible_indices: Vec::new(),
            picks: None,
            grouping: Grouping::default(),
            groups: Vec::new(),
            selection: SelectionState::default(),
            search_query: TextField::new("", 0),
            search_active: false,
            search_home: None,
            free_bytes: None,
            is_loading: true,
            loading_message: None,
            load_error: None,
            status_notice: None,
            miller_columns: Vec::new(),
            active_miller_col: 0,
        };
        if let FinderLocation::Directory(dir) = location {
            tab.miller_columns.push(MillerColumn::new(dir));
        }
        tab
    }

    pub fn title(&self) -> String {
        self.location.title()
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward_stack.is_empty()
    }

    /// Navigates to `next`, pushing the current location onto `back_stack` and clearing `forward_stack`.
    pub fn navigate_to(&mut self, next: FinderLocation) -> bool {
        self.navigate_to_with_scroll(next, 0.0)
    }

    /// Navigates to `next`, saving `cur_scroll_y` alongside the current location in history.
    pub fn navigate_to_with_scroll(&mut self, next: FinderLocation, cur_scroll_y: f32) -> bool {
        if self.location == next && self.load_error.is_none() {
            return false;
        }
        if self.location != next {
            let prev = std::mem::replace(&mut self.location, next.clone());
            self.back_stack.push(prev);
            self.back_scrolls.push(cur_scroll_y.max(0.0));
            if self.back_stack.len() > 128 {
                self.back_stack.remove(0);
                if !self.back_scrolls.is_empty() {
                    self.back_scrolls.remove(0);
                }
            }
            self.forward_stack.clear();
            self.forward_scrolls.clear();
        }
        self.wait_for(&next);
        true
    }

    /// Shows `next` in the place of what is on show, which *Back* does not go back to.
    pub fn show_instead(&mut self, next: FinderLocation) {
        self.location = next.clone();
        self.wait_for(&next);
    }

    /// Has nothing on show until the files of `next` come.
    fn wait_for(&mut self, next: &FinderLocation) {
        self.entries.clear();
        self.visible_indices.clear();
        self.groups.clear();
        self.selection.clear();
        self.free_bytes = None;
        self.load_error = None;
        self.loading_message = None;
        self.status_notice = None;
        self.is_loading = true;
        self.reset_miller_for_location(next);
    }

    pub fn go_back(&mut self) -> Option<FinderLocation> {
        self.go_back_with_scroll(0.0).map(|(loc, _)| loc)
    }

    /// Goes back in history, saving `cur_scroll_y` for Forward and returning `(prev_location, saved_scroll_y)`.
    pub fn go_back_with_scroll(&mut self, cur_scroll_y: f32) -> Option<(FinderLocation, f32)> {
        let prev = self.back_stack.pop()?;
        let saved_scroll = self.back_scrolls.pop().unwrap_or(0.0);
        let cur = std::mem::replace(&mut self.location, prev.clone());
        self.forward_stack.push(cur);
        self.forward_scrolls.push(cur_scroll_y.max(0.0));
        self.entries.clear();
        self.visible_indices.clear();
        self.groups.clear();
        self.selection.clear();
        self.free_bytes = None;
        self.load_error = None;
        self.loading_message = None;
        self.status_notice = None;
        self.is_loading = true;
        self.reset_miller_for_location(&prev);
        Some((prev, saved_scroll))
    }

    pub fn go_forward(&mut self) -> Option<FinderLocation> {
        self.go_forward_with_scroll(0.0).map(|(loc, _)| loc)
    }

    /// Goes forward in history, saving `cur_scroll_y` for Back and returning `(next_location, saved_scroll_y)`.
    pub fn go_forward_with_scroll(&mut self, cur_scroll_y: f32) -> Option<(FinderLocation, f32)> {
        let next = self.forward_stack.pop()?;
        let saved_scroll = self.forward_scrolls.pop().unwrap_or(0.0);
        let cur = std::mem::replace(&mut self.location, next.clone());
        self.back_stack.push(cur);
        self.back_scrolls.push(cur_scroll_y.max(0.0));
        self.entries.clear();
        self.visible_indices.clear();
        self.groups.clear();
        self.selection.clear();
        self.free_bytes = None;
        self.load_error = None;
        self.loading_message = None;
        self.status_notice = None;
        self.is_loading = true;
        self.reset_miller_for_location(&next);
        Some((next, saved_scroll))
    }

    pub fn reset_miller_for_location(&mut self, loc: &FinderLocation) {
        self.miller_columns.clear();
        self.active_miller_col = 0;
        if let FinderLocation::Directory(dir) = loc {
            self.miller_columns.push(MillerColumn::new(dir.clone()));
        }
    }

    pub fn set_entries(
        &mut self,
        mut entries: Vec<FileEntry>,
        sort_col: SortColumn,
        sort_order: SortOrder,
        folders_first: bool,
        free_bytes: Option<u64>,
    ) {
        sort_entries(&mut entries, sort_col, sort_order, folders_first);
        self.entries = entries;
        self.free_bytes = free_bytes;
        self.is_loading = false;
        self.loading_message = None;
        self.load_error = None;
        self.rebuild_visible_indices();

        // Sync first Miller column when anchored at the same directory.
        self.sync_first_miller_column();
    }

    /// Appends a streamed chunk of directory entries so large folders render progressively.
    pub fn append_entries_chunk(
        &mut self,
        chunk: Vec<FileEntry>,
        sort_col: SortColumn,
        sort_order: SortOrder,
        folders_first: bool,
        is_first: bool,
    ) {
        if is_first {
            self.entries.clear();
            self.load_error = None;
        }
        let add = |tab: &mut Self| {
            tab.entries.extend(chunk);
            sort_entries(&mut tab.entries, sort_col, sort_order, folders_first);
        };
        if matches!(self.location, FinderLocation::Search { .. }) {
            // More are found while the first are being chosen from.
            self.keeping_the_selection(add);
        } else {
            add(self);
            self.rebuild_visible_indices();
        }
        if is_first && self.miller_columns.is_empty() {
            self.sync_first_miller_column();
        }
    }

    /// Marks a streamed directory load complete and synchronizes free-space / Miller column state.
    pub fn finish_streaming_load(&mut self, free_bytes: Option<u64>) {
        self.free_bytes = free_bytes;
        self.is_loading = false;
        self.loading_message = None;
        self.load_error = None;
        self.sync_first_miller_column();
    }

    fn sync_first_miller_column(&mut self) {
        if let FinderLocation::Directory(ref dir) = self.location {
            if let Some(col0) = self.miller_columns.first_mut()
                && col0.path == *dir
            {
                col0.entries = self.entries.clone();
                col0.is_loading = false;
            } else if self.miller_columns.is_empty() {
                let mut col0 = MillerColumn::new(dir.clone());
                col0.entries = self.entries.clone();
                col0.is_loading = false;
                self.miller_columns.push(col0);
            }
        }
    }

    pub fn resort(&mut self, sort_col: SortColumn, sort_order: SortOrder, folders_first: bool) {
        self.keeping_the_selection(|tab| {
            sort_entries(&mut tab.entries, sort_col, sort_order, folders_first);
        });
        for col in &mut self.miller_columns {
            sort_entries(&mut col.entries, sort_col, sort_order, folders_first);
        }
    }

    /// Gives the folders of this tab the sizes that were found. Whether any is new.
    pub fn note_folder_sizes(&mut self, found: &HashMap<PathBuf, FolderMeasure>) -> bool {
        let mut changed = false;
        for entry in self.entries.iter_mut().filter(|entry| entry.is_dir && !entry.kind.is_drive()) {
            if let Some(folder) = found.get(&entry.path)
                && entry.size_bytes != folder.bytes
            {
                entry.size_bytes = folder.bytes;
                changed = true;
            }
        }
        changed
    }

    /// Groups the files that show by `grouping`. Whether that is another than before.
    pub fn group(&mut self, grouping: Grouping) -> bool {
        if self.grouping == grouping {
            return false;
        }
        self.keeping_the_selection(|tab| tab.grouping = grouping);
        true
    }

    /// Changes the order of the files; the same ones stay selected.
    fn keeping_the_selection(&mut self, change: impl FnOnce(&mut Self)) {
        let selected_paths: HashSet<PathBuf> = self
            .selected_entries()
            .into_iter()
            .map(|e| e.path.clone())
            .collect();
        change(self);
        self.rebuild_visible_indices();
        self.selection.clear();
        if !selected_paths.is_empty() {
            let new_indices: Vec<usize> = self
                .visible_indices
                .iter()
                .enumerate()
                .filter_map(|(vis_i, &entry_i)| {
                    selected_paths
                        .contains(&self.entries[entry_i].path)
                        .then_some(vis_i)
                })
                .collect();
            self.selection.set_indices(new_indices);
        }
    }

    /// Recomputes `visible_indices` from the inline quick-filter query (case-insensitive substring).
    pub fn rebuild_visible_indices(&mut self) {
        self.visible_indices.clear();
        let query = self.search_query.text().trim();
        let filter_inline = !query.is_empty() && !matches!(self.location, FinderLocation::Search { .. });
        if !filter_inline && self.picks.is_none() {
            self.visible_indices.extend(0..self.entries.len());
        } else {
            for (idx, entry) in self.entries.iter().enumerate() {
                let picked = self.picks.as_ref().is_none_or(|rule| rule.shows(entry));
                if picked && (!filter_inline || name_has(&entry.name, query)) {
                    self.visible_indices.push(idx);
                }
            }
        }
        self.groups = self.grouping.arrange(&self.entries, &mut self.visible_indices);
        let max_vis = self.visible_indices.len();
        if self.selection.sorted_indices().iter().any(|&i| i >= max_vis) {
            self.selection.clear();
        }
    }

    #[inline]
    pub fn visible_len(&self) -> usize {
        self.visible_indices.len()
    }

    #[inline]
    pub fn visible_entry(&self, vis_idx: usize) -> Option<&FileEntry> {
        let &entry_idx = self.visible_indices.get(vis_idx)?;
        self.entries.get(entry_idx)
    }

    pub fn selected_entries(&self) -> Vec<&FileEntry> {
        self.selection
            .sorted_indices()
            .into_iter()
            .filter_map(|vis_idx| self.visible_entry(vis_idx))
            .collect()
    }

    pub fn primary_selected_entry(&self) -> Option<&FileEntry> {
        self.selection
            .primary_index()
            .and_then(|vis_idx| self.visible_entry(vis_idx))
    }

    /// Selects `entry_idx` in Miller column `col_idx`, truncating deeper columns if needed.
    /// Returns the path of a subfolder to load asynchronously into `col_idx + 1`, if any.
    pub fn select_miller_entry(&mut self, col_idx: usize, entry_idx: usize) -> Option<PathBuf> {
        if col_idx >= self.miller_columns.len() {
            return None;
        }
        let entry = self.miller_columns[col_idx].entries.get(entry_idx)?.clone();
        self.miller_columns[col_idx].selected_index = Some(entry_idx);
        self.active_miller_col = col_idx;
        self.miller_columns.truncate(col_idx + 1);

        if entry.is_dir {
            self.miller_columns.push(MillerColumn::new(entry.path.clone()));
            Some(entry.path)
        } else {
            None
        }
    }

    /// Active selected entry across either List/Icon View or Miller Column View.
    pub fn active_entry_for_view(&self, view_mode: ViewMode) -> Option<&FileEntry> {
        match view_mode {
            ViewMode::Columns => self
                .miller_columns
                .get(self.active_miller_col)
                .and_then(MillerColumn::selected_entry)
                .or_else(|| {
                    self.miller_columns
                        .iter()
                        .rev()
                        .find_map(MillerColumn::selected_entry)
                }),
            ViewMode::Icons | ViewMode::List | ViewMode::Gallery => self.primary_selected_entry(),
        }
    }
}

/// Top-level Finder application domain state.
#[derive(Debug, Clone)]
pub struct FinderModel {
    pub config: FinderConfig,
    pub appearance: shell_core::Appearance,
    pub os_dark: bool,
    pub backdrop_luma: Option<f32>,
    pub theme: FinderTheme,
    pub tabs: Vec<FinderTab>,
    pub active_tab: usize,
    pub next_tab_id: u64,
    pub sidebar_sections: Vec<SidebarSection>,
    /// The section that opens or folds now, and how much of it is seen.
    pub folding: Option<(&'static str, f32)>,
    pub drives: Vec<DriveVolume>,
    /// Per-drive live connection status keyed by normalized uppercase root (e.g. `"P:\\"`).
    pub drive_states: HashMap<String, DriveConnectionState>,
    /// The disks that Windows was asked to let go of, until it answers.
    pub ejecting: Vec<PathBuf>,
    pub tag_store: TagStore,
    pub undo_stack: UndoStack,
    pub rename: Option<RenameState>,
    pub batch_rename: Option<BatchRenameState>,
    pub quick_look: Option<QuickLookState>,
    /// The file the gallery shows large, and what is known of it.
    pub gallery: Option<QuickLookState>,
    pub go_to_folder: Option<GoToFolderState>,
    pub drag: Option<DragState>,
    /// Present when Finder runs as a modal Open/Save/Folder picker for another Mako app.
    pub picker: Option<PickerState>,
    pub window_focused: bool,
    pub utc_offset_secs: i32,
    /// What is in the folders that were looked into.
    pub measured: HashMap<PathBuf, FolderMeasure>,
    /// The user's own folders, by the names they have in the sidebar.
    pub known_folders: Vec<(shell_ports::KnownFolderKind, String, PathBuf)>,
}

/// How much is in a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FolderMeasure {
    /// What lies right in it.
    pub items: u64,
    /// All that is in it, however deep.
    pub bytes: u64,
}

impl FinderModel {
    pub fn new(
        config: FinderConfig,
        tag_store: TagStore,
        initial_location: FinderLocation,
        utc_offset_secs: i32,
    ) -> Self {
        let os_dark = config.theme == FinderThemeMode::Dark;
        let appearance = shell_core::Appearance::default();
        let theme = FinderTheme::from_mode(config.theme);
        let tab = FinderTab::new(1, initial_location);
        Self {
            config,
            appearance,
            os_dark,
            backdrop_luma: None,
            theme,
            tabs: vec![tab],
            active_tab: 0,
            next_tab_id: 2,
            sidebar_sections: Vec::new(),
            folding: None,
            drives: Vec::new(),
            drive_states: HashMap::new(),
            ejecting: Vec::new(),
            tag_store,
            undo_stack: UndoStack::new(),
            rename: None,
            batch_rename: None,
            quick_look: None,
            gallery: None,
            go_to_folder: None,
            drag: None,
            picker: None,
            window_focused: true,
            utc_offset_secs,
            measured: HashMap::new(),
            known_folders: Vec::new(),
        }
    }

    /// Updates live Mako `Appearance` (interface theme, accent color, glass profile) and
    /// recomputes `FinderTheme` from `mako_ui::ThemeTokens`. Returns whether the dark polarity changed.
    pub fn apply_appearance(&mut self, appearance: shell_core::Appearance, os_dark: bool) -> bool {
        let was_dark = self.theme.mode == FinderThemeMode::Dark;
        self.appearance = appearance;
        self.os_dark = os_dark;
        let dark = appearance.interface.dark(os_dark);
        self.config.theme = if dark {
            FinderThemeMode::Dark
        } else {
            FinderThemeMode::Light
        };
        self.theme = FinderTheme::from_appearance(&appearance, os_dark);
        was_dark != dark
    }

    /// Shows in every tab only what the picker lets through, or everything without one.
    pub fn refresh_active_visible(&mut self) {
        let rule = self.picker.as_ref().map(PickerState::rule);
        for tab in &mut self.tabs {
            tab.picks.clone_from(&rule);
            tab.rebuild_visible_indices();
        }
    }

    pub fn active_tab(&self) -> &FinderTab {
        &self.tabs[self.active_tab.min(self.tabs.len().saturating_sub(1))]
    }

    /// Effective `(SortColumn, SortOrder)` for the active tab's current location.
    pub fn active_sort(&self) -> (SortColumn, SortOrder) {
        self.config.sort_for_location(&self.active_tab().location)
    }

    /// Effective `(SortColumn, SortOrder)` for the tab matching `tab_id` (or global default).
    pub fn sort_for_tab(&self, tab_id: u64) -> (SortColumn, SortOrder) {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
            self.config.sort_for_location(&tab.location)
        } else {
            (self.config.sort_column, self.config.sort_order)
        }
    }

    /// Groups the active tab as its folder is grouped. Whether anything changed place.
    pub fn sync_grouping(&mut self) -> bool {
        let by = self.config.group_for_location(&self.active_tab().location);
        let utc_offset_secs = self.utc_offset_secs;
        self.active_tab_mut().group(Grouping { by, utc_offset_secs, now: None })
    }

    pub fn active_tab_mut(&mut self) -> &mut FinderTab {
        let idx = self.active_tab.min(self.tabs.len().saturating_sub(1));
        &mut self.tabs[idx]
    }

    pub fn open_new_tab(&mut self, location: FinderLocation) -> usize {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        let mut tab = FinderTab::new(id, location);
        tab.picks = self.picker.as_ref().map(PickerState::rule);
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.active_tab
    }

    pub fn close_tab(&mut self, idx: usize) -> bool {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return false;
        }
        self.tabs.remove(idx);
        if self.active_tab >= self.tabs.len() {
            self.active_tab = self.tabs.len() - 1;
        }
        true
    }

    pub fn set_view_mode(&mut self, mode: ViewMode) {
        self.config.view_mode = mode;
        if mode == ViewMode::Columns {
            let tab = self.active_tab_mut();
            if tab.miller_columns.is_empty()
                && let FinderLocation::Directory(ref dir) = tab.location
            {
                let mut col = MillerColumn::new(dir.clone());
                col.entries = tab.entries.clone();
                col.is_loading = tab.is_loading;
                tab.miller_columns.push(col);
            }
        }
    }

    pub fn toggle_theme(&mut self) {
        self.config.theme = self.config.theme.toggled();
        self.theme = FinderTheme::from_mode(self.config.theme);
    }

    /// Rebuilds the macOS sidebar sections (Recents, `Favorites`, optional `OneDrive`, `Locations`,
    /// `Tags`).
    pub fn rebuild_sidebar(
        &mut self,
        known_folders: &[(shell_ports::KnownFolderKind, String, PathBuf)],
        drives: Vec<DriveVolume>,
    ) {
        self.known_folders = known_folders.to_vec();
        let before = std::mem::replace(&mut self.drives, drives);
        // How much a server has is told later, by itself: until then it is what it said last.
        for disk in self.drives.iter_mut().filter(|disk| disk.kind == DiskKind::Server) {
            let known = before.iter().find(|known| known.root_path == disk.root_path);
            if let Some(known) = known.filter(|_| disk.total_bytes == 0) {
                (disk.total_bytes, disk.free_bytes) = (known.total_bytes, known.free_bytes);
            }
        }
        let drives = &self.drives;
        self.ejecting.retain(|root| drives.iter().any(|disk| disk.root_path == *root));
        self.refresh_sidebar();
    }

    /// How much of a section of the sidebar is seen, from none to all of it.
    pub fn section_open(&self, key: &str) -> f32 {
        match self.folding {
            Some((moving, open)) if moving == key => open,
            _ if self.config.folded_sections.iter().any(|folded| folded == key) => 0.0,
            _ => 1.0,
        }
    }

    /// Puts together what the sidebar has, from the folders and the disks that are known.
    pub fn refresh_sidebar(&mut self) {
        use shell_ports::KnownFolderKind;
        let t = finder_strings();

        // Recents stands alone above the sections, with no title.
        let recents = SidebarItem {
            id: "fav:recents".to_string(),
            label: t.recents.to_string(),
            icon: SidebarIconKind::Recents,
            location: FinderLocation::Recents,
        };
        let mut favorites = Vec::new();
        favorites.push(SidebarItem {
            id: "fav:applications".to_string(),
            label: t.applications.to_string(),
            icon: SidebarIconKind::Applications,
            location: FinderLocation::Applications,
        });

        let mut onedrive_items = Vec::new();
        for (kind, label, path) in &self.known_folders {
            match kind {
                KnownFolderKind::OneDrive => {
                    onedrive_items.push(SidebarItem {
                        id: "cloud:onedrive".to_string(),
                        label: label.clone(),
                        icon: SidebarIconKind::OneDrive,
                        location: FinderLocation::Directory(path.clone()),
                    });
                }
                KnownFolderKind::Desktop
                | KnownFolderKind::Documents
                | KnownFolderKind::Downloads
                | KnownFolderKind::Pictures
                | KnownFolderKind::Music
                | KnownFolderKind::Videos
                | KnownFolderKind::Home => {
                    favorites.push(SidebarItem {
                        id: format!("fav:{kind:?}"),
                        label: label.clone(),
                        icon: SidebarIconKind::from(*kind),
                        location: FinderLocation::Directory(path.clone()),
                    });
                }
                _ => {}
            }
        }

        // Custom user-pinned folders in Favorites (deduplicated case-insensitively).
        for pin in &self.config.pinned_favorites {
            let pin_key = normalize_fav_key(pin);
            let already = favorites.iter().any(|it| {
                it.location
                    .as_dir_path()
                    .is_some_and(|p| normalize_fav_key(p) == pin_key)
            });
            if !already {
                let label = crate::model::directory_display_title(pin);
                favorites.push(SidebarItem {
                    id: format!("fav:pin:{pin_key}"),
                    label,
                    icon: SidebarIconKind::Folder,
                    location: FinderLocation::Directory(pin.clone()),
                });
            }
        }

        for (at, search) in self.config.saved_searches.iter().enumerate() {
            favorites.push(SidebarItem {
                id: format!("fav:search:{at}"),
                label: search.query.clone(),
                icon: SidebarIconKind::SmartFolder,
                location: FinderLocation::Search {
                    root: search.root.clone(),
                    query: search.query.clone(),
                    filter: search.filter,
                },
            });
        }

        let mut locations = Vec::new();
        locations.push(SidebarItem {
            id: "loc:thispc".to_string(),
            label: t.this_pc.to_string(),
            icon: SidebarIconKind::ThisPc,
            location: FinderLocation::ThisPc,
        });
        for drv in &self.drives {
            locations.push(SidebarItem {
                id: format!("loc:{}", drv.root_path.to_string_lossy()),
                label: drv.display_name.clone(),
                icon: drv.kind.into(),
                location: FinderLocation::Directory(drv.root_path.clone()),
            });
        }

        locations.push(SidebarItem {
            id: "loc:trash".to_string(),
            label: t.recycle_bin.to_string(),
            icon: SidebarIconKind::Trash,
            location: FinderLocation::Trash,
        });

        let tags: Vec<SidebarItem> = TagColor::ALL
            .iter()
            .map(|&color| SidebarItem {
                id: format!("tag:{color:?}"),
                label: color.label().to_string(),
                icon: SidebarIconKind::TagDot(color),
                location: FinderLocation::Tag(color),
            })
            .collect();

        let mut sections = vec![
            SidebarSection { key: "", title: String::new(), items: vec![recents] },
            SidebarSection { key: "favorites", title: t.favorites.to_string(), items: favorites },
        ];
        if !onedrive_items.is_empty() {
            sections.push(SidebarSection {
                key: "onedrive",
                title: "OneDrive".to_string(),
                items: onedrive_items,
            });
        }
        sections.push(SidebarSection {
            key: "locations",
            title: t.locations.to_string(),
            items: locations,
        });
        sections.push(SidebarSection {
            key: "tags",
            title: t.tags.to_string(),
            items: tags,
        });
        self.sidebar_sections = sections;
    }

    /// Names every loaded entry's kind again, in the language this process speaks now, and puts
    /// what is sorted by kind in order. Drives are named with their volumes
    /// ([`Self::relabel_drives`]).
    pub fn relabel_entries(&mut self) {
        let relabel = |entry: &mut FileEntry| {
            if !entry.kind.is_drive() {
                entry.kind_label = entry.kind.display_label(&entry.extension);
            }
        };
        let config = &self.config;
        for tab in &mut self.tabs {
            tab.entries.iter_mut().for_each(relabel);
            for column in &mut tab.miller_columns {
                column.entries.iter_mut().for_each(relabel);
            }
            if config.sort_column == SortColumn::Kind {
                tab.resort(config.sort_column, config.sort_order, config.folders_first);
            }
        }
    }

    /// Has the disks on show in "This PC" be as they are now: their names, and how full they are.
    pub fn relabel_drives(&mut self) {
        for tab in &mut self.tabs {
            if tab.location == FinderLocation::ThisPc && tab.free_bytes.is_some() {
                tab.free_bytes = Some(self.drives.iter().map(|disk| disk.free_bytes).sum());
            }
            for entry in &mut tab.entries {
                if entry.kind.is_drive()
                    && let Some(volume) = self.drives.iter().find(|d| d.root_path == entry.path)
                {
                    *entry = FileEntry { tags: std::mem::take(&mut entry.tags), ..FileEntry::from_drive(volume) };
                }
            }
        }
    }

    /// Applies updated tag colors from `self.tag_store` to all loaded entries across tabs.
    pub fn refresh_entry_tags(&mut self) {
        for tab in &mut self.tabs {
            for entry in &mut tab.entries {
                entry.tags = self.tag_store.tags_for(&entry.path);
            }
            for col in &mut tab.miller_columns {
                for entry in &mut col.entries {
                    entry.tags = self.tag_store.tags_for(&entry.path);
                }
            }
        }
    }

    /// Normalizes a drive root key (e.g. `P:\Sub` -> `"P:\\"`).
    pub fn drive_root_key(path: &Path) -> Option<String> {
        let s = path.to_string_lossy();
        let bytes = s.as_bytes();
        if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
            let letter = (bytes[0] as char).to_ascii_uppercase();
            return Some(format!("{letter}:\\"));
        }
        None
    }

    /// The disk whose root `path` is.
    pub fn disk_at(&self, path: &Path) -> Option<&DriveVolume> {
        self.drives.iter().find(|disk| disk.root_path == path)
    }

    /// Returns the matching `DriveVolume` for `path`, if any.
    pub fn drive_for_path(&self, path: &Path) -> Option<&DriveVolume> {
        let key = Self::drive_root_key(path)?;
        self.drives
            .iter()
            .find(|d| Self::drive_root_key(&d.root_path).as_deref() == Some(key.as_str()))
    }

    /// Returns `true` if `path` resides on a mapped network drive (`DRIVE_REMOTE`).
    pub fn is_network_path(&self, path: &Path) -> bool {
        self.drive_for_path(path).is_some_and(|d| d.kind == DiskKind::Server)
            || path.to_string_lossy().starts_with(r"\\")
    }

    pub fn set_drive_state(&mut self, path: &Path, state: DriveConnectionState) {
        if let Some(key) = Self::drive_root_key(path) {
            self.drive_states.insert(key, state);
        }
    }

    pub fn drive_state_for_path(&self, path: &Path) -> Option<&DriveConnectionState> {
        let key = Self::drive_root_key(path)?;
        self.drive_states.get(&key)
    }

    pub fn any_drive_connecting(&self) -> bool {
        self.drive_states
            .values()
            .any(|s| matches!(s, DriveConnectionState::Connecting))
    }

    pub fn is_pinned_favorite(&self, path: &Path) -> bool {
        let key = normalize_fav_key(path);
        self.config
            .pinned_favorites
            .iter()
            .any(|p| normalize_fav_key(p) == key)
    }

    pub fn pin_favorite(&mut self, path: PathBuf) -> bool {
        if self.is_pinned_favorite(&path) {
            return false;
        }
        self.config.pinned_favorites.push(path);
        true
    }

    pub fn unpin_favorite(&mut self, path: &Path) -> bool {
        let key = normalize_fav_key(path);
        let before = self.config.pinned_favorites.len();
        self.config
            .pinned_favorites
            .retain(|p| normalize_fav_key(p) != key);
        self.config.pinned_favorites.len() != before
    }
}

fn normalize_fav_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ports::FsEntryRaw;

    fn raw_dir(name: &str, path: &str) -> FileEntry {
        FileEntry::from_raw(
            FsEntryRaw {
                name: name.to_string(),
                path: PathBuf::from(path),
                is_dir: true,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 0,
                modified_unix_secs: 1_700_000_000,
                created_unix_secs: 1_700_000_000,
                accessed_unix_secs: 0,
                extension: String::new(),
            },
            Vec::new(),
        )
    }

    #[test]
    fn navigation_history_and_selection_work() {
        let mut tab = FinderTab::new(1, FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")));
        assert!(!tab.can_go_back());
        assert!(tab.navigate_to(FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\Docs"))));
        assert!(tab.can_go_back());
        assert!(!tab.can_go_forward());

        let back = tab.go_back().expect("go back");
        assert_eq!(back, FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")));
        assert!(tab.can_go_forward());

        let fwd = tab.go_forward().expect("go forward");
        assert_eq!(fwd, FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\Docs")));

        let mut sel = SelectionState::default();
        sel.select_only(2);
        sel.select_range_to(5, 10);
        assert_eq!(sel.sorted_indices(), vec![2, 3, 4, 5]);
        sel.toggle(3);
        assert_eq!(sel.sorted_indices(), vec![2, 4, 5]);
    }

    #[test]
    fn a_new_language_renames_kinds_and_drives_and_leaves_file_names() {
        use shell_core::i18n::{Language, with_language};

        let drive = |name: &str| DriveVolume {
            root_path: PathBuf::from(r"C:\"),
            label: String::new(),
            display_name: name.to_string(),
            total_bytes: 2,
            free_bytes: 1,
            ..DriveVolume::default()
        };
        let shown = |model: &FinderModel| -> Vec<(String, String)> {
            let entries = &model.active_tab().entries;
            entries
                .iter()
                .map(|e| (e.name.clone(), e.kind_label.clone()))
                .collect()
        };
        let pair = |name: &str, kind: &str| (name.to_string(), kind.to_string());

        let mut model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::ThisPc,
            0,
        );
        model.active_tab_mut().entries = vec![
            FileEntry::from_drive(&drive("Local Disk (C:)")),
            raw_dir("Projects", r"C:\Projects"),
        ];
        assert_eq!(
            shown(&model),
            [
                pair("Local Disk (C:)", "Local Volume"),
                pair("Projects", "Folder")
            ]
        );
        with_language(Language::PtBr, || {
            model.relabel_entries();
            // The drives are named when their volumes are read again.
            model.rebuild_sidebar(&[], vec![drive("Disco Local (C:)")]);
            model.relabel_drives();
            assert_eq!(
                shown(&model),
                [
                    pair("Disco Local (C:)", "Volume Local"),
                    pair("Projects", "Pasta")
                ]
            );
        });
    }

    #[test]
    fn rename_state_selects_stem_for_files_and_full_name_for_folders() {
        let file = FileEntry::from_raw(
            FsEntryRaw {
                name: "report.final.pdf".to_string(),
                path: PathBuf::from(r"C:\report.final.pdf"),
                is_dir: false,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 42,
                modified_unix_secs: 0,
                created_unix_secs: 0,
                accessed_unix_secs: 0,
                extension: "pdf".to_string(),
            },
            Vec::new(),
        );
        let mut r = RenameState::for_entry(0, &file);
        assert_eq!(r.field.selection(), Some((0, 12))); // "report.final"
        r.insert_char('X');
        assert_eq!(r.text(), "X.pdf");
        r.insert_char(':');
        assert_eq!(r.text(), "X.pdf", "illegal filename characters are rejected");

        let dir = raw_dir("Projects", r"C:\Projects");
        let rd = RenameState::for_entry(0, &dir);
        assert_eq!(rd.field.selection(), Some((0, 8)));
    }

    #[test]
    fn miller_columns_advance_and_rewind() {
        let mut tab = FinderTab::new(1, FinderLocation::Directory(PathBuf::from(r"C:\Root")));
        tab.set_entries(
            vec![raw_dir("SubA", r"C:\Root\SubA"), raw_dir("SubB", r"C:\Root\SubB")],
            SortColumn::Name,
            SortOrder::Asc,
            true,
            None,
        );
        let load = tab.select_miller_entry(0, 0);
        assert_eq!(load, Some(PathBuf::from(r"C:\Root\SubA")));
        assert_eq!(tab.miller_columns.len(), 2);

        let load2 = tab.select_miller_entry(0, 1);
        assert_eq!(load2, Some(PathBuf::from(r"C:\Root\SubB")));
        assert_eq!(tab.miller_columns.len(), 2);
        assert_eq!(tab.miller_columns[1].path, PathBuf::from(r"C:\Root\SubB"));
    }

    #[test]
    fn path_breadcrumbs_builds_windows_unc_and_virtual_chains() {
        let drives = vec![DriveVolume {
            root_path: PathBuf::from(r"C:\"),
            label: "System".to_string(),
            display_name: "System (C:)".to_string(),
            total_bytes: 100,
            free_bytes: 50,
            ..DriveVolume::default()
        }];
        let segs = path_breadcrumbs(
            &FinderLocation::Directory(PathBuf::from(r"C:\Users\Daniel\Projects")),
            &drives,
        );
        assert_eq!(segs.len(), 5);
        assert_eq!(segs[0].location, FinderLocation::ThisPc);
        assert_eq!(segs[1].label, "System (C:)");
        assert_eq!(segs[1].location, FinderLocation::Directory(PathBuf::from(r"C:\")));
        assert_eq!(segs[2].label, "Users");
        assert_eq!(segs[3].label, "Daniel");
        assert_eq!(segs[4].label, "Projects");
        assert_eq!(
            segs[4].location,
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Daniel\Projects"))
        );

        let unc = path_breadcrumbs(
            &FinderLocation::Directory(PathBuf::from(r"\\nas\media\movies")),
            &drives,
        );
        assert_eq!(unc.len(), 2);
        assert_eq!(unc[0].label, r"\\nas\media");
        assert_eq!(unc[1].label, "movies");
        assert_eq!(
            unc[1].location,
            FinderLocation::Directory(PathBuf::from(r"\\nas\media\movies"))
        );
    }

    #[test]
    fn expand_folder_input_handles_tilde_env_and_slashes() {
        let home = PathBuf::from(r"C:\Users\Daniel");
        let env = |k: &str| match k {
            "APPDATA" => Some(r"C:\Users\Daniel\AppData\Roaming".to_string()),
            _ => None,
        };
        assert_eq!(
            expand_folder_input("~", Some(&home), env),
            Some(PathBuf::from(r"C:\Users\Daniel"))
        );
        assert_eq!(
            expand_folder_input("~/Downloads/Work", Some(&home), env),
            Some(PathBuf::from(r"C:\Users\Daniel\Downloads\Work"))
        );
        assert_eq!(
            expand_folder_input(r"%APPDATA%\MakoShell", Some(&home), env),
            Some(PathBuf::from(r"C:\Users\Daniel\AppData\Roaming\MakoShell"))
        );
        assert_eq!(
            expand_folder_input("D:", Some(&home), env),
            Some(PathBuf::from(r"D:\"))
        );
        assert_eq!(expand_folder_input("   ", Some(&home), env), None);
    }

    #[test]
    fn go_to_folder_state_edits_and_completes_suggestions() {
        let mut g = GoToFolderState::new(r"C:\Users");
        assert_eq!(g.field.selection(), Some((0, 8)));
        g.insert_char('D');
        assert_eq!(g.text(), "D");
        g.insert_str(r":\Proj");
        assert_eq!(g.text(), r"D:\Proj");
        g.set_suggestions(vec![
            PathBuf::from(r"D:\Projects"),
            PathBuf::from(r"D:\Projects2"),
        ]);
        g.move_suggestion(1);
        assert_eq!(g.selected_suggestion, Some(0));
        g.move_suggestion(1);
        assert_eq!(g.selected_suggestion, Some(1));
        assert!(g.accept_suggestion());
        assert_eq!(g.text(), r"D:\Projects2\");
    }

    #[test]
    fn back_and_forward_history_restore_scroll_positions() {
        let mut tab = FinderTab::new(1, FinderLocation::Directory(PathBuf::from(r"C:\A")));
        assert!(tab.navigate_to_with_scroll(FinderLocation::Directory(PathBuf::from(r"C:\B")), 240.0));
        assert!(tab.navigate_to_with_scroll(FinderLocation::Directory(PathBuf::from(r"C:\C")), 520.0));

        let (loc_b, scroll_b) = tab.go_back_with_scroll(110.0).expect("back to B");
        assert_eq!(loc_b, FinderLocation::Directory(PathBuf::from(r"C:\B")));
        assert!((scroll_b - 520.0).abs() < 1e-3);

        let (loc_a, scroll_a) = tab.go_back_with_scroll(480.0).expect("back to A");
        assert_eq!(loc_a, FinderLocation::Directory(PathBuf::from(r"C:\A")));
        assert!((scroll_a - 240.0).abs() < 1e-3);

        let (fwd_b, fwd_scroll_b) = tab.go_forward_with_scroll(30.0).expect("forward to B");
        assert_eq!(fwd_b, FinderLocation::Directory(PathBuf::from(r"C:\B")));
        assert!((fwd_scroll_b - 480.0).abs() < 1e-3);
    }

    #[test]
    fn recents_stands_alone_above_the_titled_sections() {
        let place = FinderLocation::Directory(PathBuf::from(r"C:\Files"));
        let mut config = FinderConfig::default();
        config.pinned_favorites.push(PathBuf::from(r"C:\Projects"));
        let mut model = FinderModel::new(config, TagStore::new(), place, 0);
        model.rebuild_sidebar(&[], Vec::new());
        let sections = &model.sidebar_sections;
        assert!(sections[0].title.is_empty());
        let first: Vec<_> = sections[0].items.iter().map(|item| item.icon).collect();
        assert_eq!(first, [SidebarIconKind::Recents]);
        assert!(sections[1..].iter().all(|section| !section.title.is_empty()));
        let favorites: Vec<_> = sections[1].items.iter().map(|item| item.icon).collect();
        assert_eq!(favorites, [SidebarIconKind::Applications, SidebarIconKind::Folder]);
    }
}

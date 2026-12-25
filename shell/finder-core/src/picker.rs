//! Pure domain model and extension-filter matching for Mako Finder's modal File/Folder Picker mode.
//!
//! Zero OS or windowing dependencies: shared cleanly between `finder-ui`, `finder-render`,
//! `finder-bin`, and `platform-windows` (JSON request/result protocol).

use std::path::{Path, PathBuf};

use mako_ui::widgets::text_field::TextField;
use serde::{Deserialize, Serialize};
use shell_core::ScreenRect;

use crate::model::{FileEntry, FinderLocation};

/// Operation requested when Mako Finder runs as a modal file/folder picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickerMode {
    OpenFile,
    SaveFile,
    PickFolder,
}

/// One labeled filename extension filter (e.g. `("Images", "*.png;*.jpg;*.webp")`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickerFilter {
    pub label: String,
    pub spec: String,
}

impl PickerFilter {
    pub fn new(label: impl Into<String>, spec: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            spec: spec.into(),
        }
    }

    /// Returns `true` when the filter accepts every file (`""`, `"*"`, `"*.*"`).
    pub fn is_wildcard_all(&self) -> bool {
        let trimmed = self.spec.trim();
        if trimmed.is_empty() {
            return true;
        }
        trimmed
            .split([';', ','])
            .map(str::trim)
            .any(|part| matches!(part, "*" | "*.*" | "."))
    }

    /// Extracts normalized lowercase file extensions without leading dots (e.g. `["png", "jpg"]`).
    pub fn extensions(&self) -> Vec<String> {
        if self.is_wildcard_all() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for raw in self.spec.split([';', ',']) {
            let token = raw.trim();
            if token.is_empty() {
                continue;
            }
            let ext = token
                .strip_prefix("*.")
                .or_else(|| token.strip_prefix('.'))
                .unwrap_or(token)
                .trim()
                .to_ascii_lowercase();
            if !ext.is_empty() && ext != "*" && !out.contains(&ext) {
                out.push(ext);
            }
        }
        out
    }

    /// Returns the first concrete extension of this filter, used for auto-appending on Save.
    pub fn first_extension(&self) -> Option<String> {
        self.extensions().into_iter().next()
    }

    /// Returns whether `entry` matches this filter. Directories always match so the user can
    /// browse into folders.
    pub fn matches_entry(&self, entry: &FileEntry) -> bool {
        if entry.is_dir || self.is_wildcard_all() {
            return true;
        }
        let exts = self.extensions();
        if exts.is_empty() {
            return true;
        }
        let entry_ext = entry.extension.to_ascii_lowercase();
        exts.iter().any(|ext| ext == &entry_ext)
    }

    /// Compact display string shown in the picker filter button (e.g. `"JSON (*.json)"`).
    pub fn display_label(&self) -> String {
        let label = self.label.trim();
        let spec = self.spec.trim();
        if label.is_empty() {
            spec.to_string()
        } else if spec.is_empty() || label.contains('(') {
            label.to_string()
        } else {
            format!("{label} ({spec})")
        }
    }
}

/// JSON-serializable invocation contract passed from `app_kit::file_dialog` into `mako-finder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickerRequest {
    pub mode: PickerMode,
    pub title: Option<String>,
    pub filters: Vec<PickerFilter>,
    pub default_ext: Option<String>,
    pub default_name: Option<String>,
    pub initial_dir: Option<PathBuf>,
    /// The window that asks, for the picker to open over it.
    pub over: Option<ScreenRect>,
    /// More than one file may be opened at once.
    pub multiple: bool,
    /// Which of `filters` it begins with.
    pub active_filter: usize,
}

impl Default for PickerRequest {
    fn default() -> Self {
        Self {
            mode: PickerMode::OpenFile,
            title: None,
            filters: Vec::new(),
            default_ext: None,
            default_name: None,
            initial_dir: None,
            over: None,
            multiple: false,
            active_filter: 0,
        }
    }
}

/// JSON-serializable outcome written by `mako-finder` when the picker closes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickerResult {
    pub chosen: Option<PathBuf>,
    /// The other files, when more than one could be chosen.
    pub also: Vec<PathBuf>,
    /// Which of the filters it was chosen with.
    pub filter: usize,
}

impl PickerResult {
    /// `None` is that nothing was chosen.
    pub fn new(chosen: Option<Vec<PathBuf>>, filter: usize) -> Self {
        let mut chosen = chosen.unwrap_or_default().into_iter();
        Self { chosen: chosen.next(), also: chosen.collect(), filter }
    }

    /// Everything that was chosen, in the order it was shown in.
    pub fn all(self) -> Vec<PathBuf> {
        self.chosen.into_iter().chain(self.also).collect()
    }
}

/// Which files a tab shows while one is picked. Folders always do, to go into them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerRule {
    folders_only: bool,
    /// Of the files that show, in lower case; none is every file.
    extensions: Vec<String>,
}

impl PickerRule {
    pub fn shows(&self, entry: &FileEntry) -> bool {
        entry.is_dir
            || (!self.folders_only
                && (self.extensions.is_empty()
                    || self.extensions.iter().any(|ext| ext.eq_ignore_ascii_case(&entry.extension))))
    }
}

/// Validation failure preventing confirmation in picker mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerError {
    EmptyFileName,
    InvalidFileName,
    NotAFile,
    NotADirectory,
}

/// Interactive picker state owned by [`crate::FinderModel`] when Finder runs in modal picker mode.
#[derive(Debug, Clone)]
pub struct PickerState {
    pub mode: PickerMode,
    pub title: Option<String>,
    pub filters: Vec<PickerFilter>,
    pub active_filter: usize,
    /// More than one file may be opened at once.
    pub multiple: bool,
    pub default_ext: Option<String>,
    /// Editable file name input (active in [`PickerMode::SaveFile`]).
    pub name_field: TextField,
    /// Whether the Save filename field currently owns keyboard input.
    pub name_focused: bool,
    pub validation_error: Option<PickerError>,
}

impl PickerState {
    pub fn from_request(req: PickerRequest) -> Self {
        let initial_name = req.default_name.unwrap_or_default();
        let mut name_field = TextField::new(&initial_name, 255);
        // Pre-select the stem before the extension (macOS Save sheet ergonomics).
        if !initial_name.is_empty() {
            let stem_chars = Path::new(&initial_name)
                .file_stem()
                .and_then(|s| s.to_str())
                .map_or(name_field.len(), |s| s.chars().count());
            name_field.move_to(0, false);
            name_field.move_to(stem_chars, true);
        }
        let default_ext = req
            .default_ext
            .map(|e| e.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|e| !e.is_empty());
        Self {
            mode: req.mode,
            title: req.title.filter(|t| !t.trim().is_empty()),
            active_filter: if req.active_filter < req.filters.len() { req.active_filter } else { 0 },
            filters: req.filters,
            multiple: req.multiple && req.mode == PickerMode::OpenFile,
            default_ext,
            name_field,
            name_focused: req.mode == PickerMode::SaveFile,
            validation_error: None,
        }
    }

    pub fn active_filter(&self) -> Option<&PickerFilter> {
        self.filters.get(self.active_filter)
    }

    /// Switches the active extension filter. In `SaveFile` mode, swaps a known filter extension on
    /// `name_field` to the newly chosen filter's primary extension.
    pub fn set_active_filter(&mut self, idx: usize) -> bool {
        if idx >= self.filters.len() || idx == self.active_filter {
            return false;
        }
        let prev_exts: Vec<String> = self
            .filters
            .iter()
            .flat_map(PickerFilter::extensions)
            .collect();
        self.active_filter = idx;
        self.validation_error = None;

        if self.mode == PickerMode::SaveFile
            && let Some(new_ext) = self.filters[idx].first_extension()
        {
            let cur = self.name_field.text().trim().to_string();
            if !cur.is_empty() {
                let updated = replace_known_extension(&cur, &prev_exts, &new_ext);
                self.name_field.set_text(&updated);
            }
        }
        true
    }

    /// Returns whether `entry` should be shown in the file listing for this picker mode and filter.
    pub fn entry_is_visible(&self, entry: &FileEntry) -> bool {
        self.rule().shows(entry)
    }

    /// What of a folder is on show now.
    pub fn rule(&self) -> PickerRule {
        PickerRule {
            folders_only: self.mode == PickerMode::PickFolder,
            extensions: self.active_filter().map(PickerFilter::extensions).unwrap_or_default(),
        }
    }

    /// Synchronizes the Save filename input when the user selects an existing file in the list.
    pub fn sync_selection_to_name(&mut self, entry: Option<&FileEntry>) {
        if self.mode == PickerMode::SaveFile
            && let Some(entry) = entry
            && !entry.is_dir
        {
            self.name_field.set_text(&entry.name);
            self.validation_error = None;
        }
    }

    /// Resolves the final target path if the user confirms the picker right now.
    pub fn resolve_confirm(
        &self,
        current_location: &FinderLocation,
        selected: Option<&FileEntry>,
    ) -> Result<PathBuf, PickerError> {
        match self.mode {
            PickerMode::OpenFile => {
                let Some(entry) = selected else {
                    return Err(PickerError::NotAFile);
                };
                if entry.is_dir {
                    return Err(PickerError::NotAFile);
                }
                if let Some(filter) = self.active_filter()
                    && !filter.matches_entry(entry)
                {
                    return Err(PickerError::NotAFile);
                }
                Ok(entry.path.clone())
            }
            PickerMode::PickFolder => {
                if let Some(entry) = selected
                    && entry.is_dir
                {
                    return Ok(entry.path.clone());
                }
                if let FinderLocation::Directory(dir) = current_location {
                    return Ok(dir.clone());
                }
                Err(PickerError::NotADirectory)
            }
            PickerMode::SaveFile => {
                let FinderLocation::Directory(dir) = current_location else {
                    return Err(PickerError::NotADirectory);
                };
                let raw = self.name_field.text().trim();
                if raw.is_empty() {
                    return Err(PickerError::EmptyFileName);
                }
                if !is_valid_windows_filename(raw) {
                    return Err(PickerError::InvalidFileName);
                }
                let final_name = self.ensure_save_extension(raw);
                Ok(dir.join(final_name))
            }
        }
    }

    /// [`Self::resolve_confirm`] of everything `selected`, for who may open more than one file.
    /// Folders among the files are left out, as Windows' own dialog does.
    pub fn resolve_all(
        &self,
        current_location: &FinderLocation,
        selected: &[&FileEntry],
    ) -> Result<Vec<PathBuf>, PickerError> {
        let files: Vec<PathBuf> = selected
            .iter()
            .filter_map(|entry| self.resolve_confirm(current_location, Some(entry)).ok())
            .collect();
        if files.is_empty() { Err(PickerError::NotAFile) } else { Ok(files) }
    }

    /// Returns whether the primary Confirm button should be enabled right now.
    pub fn can_confirm(
        &self,
        current_location: &FinderLocation,
        selected: Option<&FileEntry>,
    ) -> bool {
        self.resolve_confirm(current_location, selected).is_ok()
    }

    fn ensure_save_extension(&self, raw_name: &str) -> String {
        let has_ext = Path::new(raw_name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| !e.is_empty());
        if has_ext {
            return raw_name.to_string();
        }
        let ext = self
            .active_filter()
            .and_then(PickerFilter::first_extension)
            .or_else(|| self.default_ext.clone());
        match ext {
            Some(ext) if !ext.is_empty() => format!("{raw_name}.{ext}"),
            _ => raw_name.to_string(),
        }
    }
}

fn replace_known_extension(name: &str, known_exts: &[String], new_ext: &str) -> String {
    let path = Path::new(name);
    if let (Some(stem), Some(ext)) = (
        path.file_stem().and_then(|s| s.to_str()),
        path.extension().and_then(|e| e.to_str()),
    ) && !stem.is_empty()
        && known_exts.iter().any(|k| k.eq_ignore_ascii_case(ext))
    {
        return format!("{stem}.{new_ext}");
    }
    if path.extension().is_none() {
        return format!("{name}.{new_ext}");
    }
    name.to_string()
}

/// Validates a single Windows file name (rejecting path separators, reserved characters, `.`/`..`,
/// and trailing dots/spaces).
pub fn is_valid_windows_filename(name: &str) -> bool {
    if name.is_empty() || matches!(name, "." | "..") {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    !name.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ports::FsEntryRaw;

    fn file(name: &str, ext: &str) -> FileEntry {
        FileEntry::from_raw(
            FsEntryRaw {
                name: name.to_string(),
                path: PathBuf::from(format!(r"C:\Work\{name}")),
                is_dir: false,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 100,
                modified_unix_secs: 0,
                created_unix_secs: 0,
                accessed_unix_secs: 0,
                extension: ext.to_string(),
            },
            Vec::new(),
        )
    }

    fn dir(name: &str) -> FileEntry {
        FileEntry::from_raw(
            FsEntryRaw {
                name: name.to_string(),
                path: PathBuf::from(format!(r"C:\Work\{name}")),
                is_dir: true,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 0,
                modified_unix_secs: 0,
                created_unix_secs: 0,
                accessed_unix_secs: 0,
                extension: String::new(),
            },
            Vec::new(),
        )
    }

    #[test]
    fn filter_parses_patterns_and_matches_case_insensitively() {
        let img = PickerFilter::new("Images", "*.png; *.JPG;*.webp");
        assert!(!img.is_wildcard_all());
        assert_eq!(img.extensions(), vec!["png", "jpg", "webp"]);
        assert_eq!(img.first_extension().as_deref(), Some("png"));
        assert!(img.matches_entry(&file("photo.JPG", "JPG")));
        assert!(img.matches_entry(&dir("Subfolder")));
        assert!(!img.matches_entry(&file("notes.md", "md")));

        let all = PickerFilter::new("All", "*.*");
        assert!(all.is_wildcard_all());
        assert!(all.matches_entry(&file("notes.md", "md")));
    }

    #[test]
    fn open_file_and_pick_folder_confirm_resolution() {
        let loc = FinderLocation::Directory(PathBuf::from(r"C:\Work"));
        let md = file("readme.md", "md");
        let txt = file("log.txt", "txt");
        let sub = dir("Sub");

        let open = PickerState::from_request(PickerRequest {
            mode: PickerMode::OpenFile,
            filters: vec![PickerFilter::new("Markdown", "*.md")],
            ..PickerRequest::default()
        });
        assert!(!open.can_confirm(&loc, None));
        assert!(!open.can_confirm(&loc, Some(&sub)));
        assert!(!open.can_confirm(&loc, Some(&txt)));
        assert_eq!(open.resolve_confirm(&loc, Some(&md)), Ok(md.path.clone()));

        let folder = PickerState::from_request(PickerRequest {
            mode: PickerMode::PickFolder,
            ..PickerRequest::default()
        });
        assert!(folder.entry_is_visible(&sub));
        assert!(!folder.entry_is_visible(&md));
        assert_eq!(
            folder.resolve_confirm(&loc, None),
            Ok(PathBuf::from(r"C:\Work"))
        );
        assert_eq!(
            folder.resolve_confirm(&loc, Some(&sub)),
            Ok(sub.path.clone())
        );
        assert_eq!(
            folder.resolve_confirm(&FinderLocation::ThisPc, None),
            Err(PickerError::NotADirectory)
        );
    }

    #[test]
    fn save_file_validates_name_appends_extension_and_switches_filter() {
        let work = PathBuf::from(r"C:\Work");
        let loc = FinderLocation::Directory(work.clone());
        let mut save = PickerState::from_request(PickerRequest {
            mode: PickerMode::SaveFile,
            filters: vec![
                PickerFilter::new("Markdown", "*.md"),
                PickerFilter::new("PDF", "*.pdf"),
            ],
            default_ext: Some("md".into()),
            default_name: Some("report.md".into()),
            ..PickerRequest::default()
        });
        // Stem "report" pre-selected (0..6).
        assert_eq!(save.name_field.selected_text(), "report");
        assert_eq!(
            save.resolve_confirm(&loc, None),
            Ok(work.join("report.md"))
        );

        // Switching filter from Markdown -> PDF swaps known extension cleanly.
        assert!(save.set_active_filter(1));
        assert_eq!(save.name_field.text(), "report.pdf");
        assert_eq!(
            save.resolve_confirm(&loc, None),
            Ok(work.join("report.pdf"))
        );

        // Name without extension appends active filter extension.
        save.name_field.set_text("draft");
        assert_eq!(
            save.resolve_confirm(&loc, None),
            Ok(work.join("draft.pdf"))
        );

        // Rejects empty and illegal Windows filename characters.
        save.name_field.set_text("   ");
        assert_eq!(
            save.resolve_confirm(&loc, None),
            Err(PickerError::EmptyFileName)
        );
        save.name_field.set_text("bad:name.pdf");
        assert_eq!(
            save.resolve_confirm(&loc, None),
            Err(PickerError::InvalidFileName)
        );
    }

    #[test]
    fn picker_request_and_result_json_round_trip() {
        let req = PickerRequest {
            mode: PickerMode::SaveFile,
            title: Some("Export Note".into()),
            filters: vec![PickerFilter::new("Markdown", "*.md")],
            default_ext: Some("md".into()),
            default_name: Some("nota.md".into()),
            initial_dir: Some(PathBuf::from(r"C:\Users\Daniel\Documents")),
            over: Some(ScreenRect::new(-1300, 40, 900, 600)),
            multiple: true,
            active_filter: 1,
        };
        let json = serde_json::to_string(&req).unwrap();
        let decoded: PickerRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, req);

        let notes = [PathBuf::from(r"C:\Notes\a.md"), PathBuf::from(r"C:\Notes\b.md")];
        let res = PickerResult::new(Some(notes.to_vec()), 1);
        assert_eq!(res.chosen.as_ref(), notes.first(), "who asks for one file reads this one");
        let res_json = serde_json::to_string(&res).unwrap();
        let decoded_res: PickerResult = serde_json::from_str(&res_json).unwrap();
        assert_eq!(decoded_res, res);
        assert_eq!((decoded_res.filter, decoded_res.all()), (1, notes.to_vec()));
        assert!(PickerResult::new(None, 0).all().is_empty());
    }

    #[test]
    fn several_files_are_opened_only_by_who_takes_them() {
        let asks = |mode, multiple, active_filter| {
            let filters = vec![PickerFilter::new("Notes", "*.md"), PickerFilter::new("All", "*.*")];
            let request = PickerRequest { mode, multiple, active_filter, filters, ..Default::default() };
            PickerState::from_request(request)
        };
        assert!(asks(PickerMode::OpenFile, true, 0).multiple);
        assert!(!asks(PickerMode::OpenFile, false, 0).multiple);
        assert!(!asks(PickerMode::SaveFile, true, 0).multiple);
        // It begins with the kind it was told, when there is one.
        assert_eq!(asks(PickerMode::OpenFile, true, 1).active_filter, 1);
        assert_eq!(asks(PickerMode::OpenFile, true, 2).active_filter, 0);

        let loc = FinderLocation::Directory(PathBuf::from(r"C:\Work"));
        let (note, other, picture) = (file("a.md", "md"), file("b.md", "md"), file("c.png", "png"));
        let picker = asks(PickerMode::OpenFile, true, 0);
        let paths = |files: &[&FileEntry]| files.iter().map(|it| it.path.clone()).collect::<Vec<_>>();
        assert_eq!(picker.resolve_all(&loc, &[&note, &other]), Ok(paths(&[&note, &other])));
        assert_eq!(picker.resolve_all(&loc, &[&note, &picture]), Ok(paths(&[&note])));
        assert_eq!(picker.resolve_all(&loc, &[&picture]), Err(PickerError::NotAFile));
        assert_eq!(picker.resolve_all(&loc, &[]), Err(PickerError::NotAFile));
    }
}

//! Pure domain models for Finder Undo/Redo history, collision-free Duplicate naming,
//! and macOS-style Batch Rename (`Replace Text`, `Add Text`, `Format`).

use std::collections::HashSet;
use std::path::PathBuf;

use mako_ui::widgets::text_field::TextField;
use shell_core::i18n::finder_strings;

use crate::model::FileEntry;

/// Maximum number of reversible file operations retained in memory.
pub const MAX_UNDO_HISTORY: usize = 32;

/// A reversible Finder filesystem mutation tracked by [`UndoStack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoAction {
    /// One or more renames recorded as `(original_path, renamed_path)`.
    Rename { pairs: Vec<(PathBuf, PathBuf)> },
    /// One or more moves recorded as `(original_path, moved_path)`.
    Move { pairs: Vec<(PathBuf, PathBuf)> },
    /// Creation of a new folder at `path`.
    CreateFolder { path: PathBuf },
    /// In-place duplication recorded as `(source_path, created_copy_path)` pairs.
    Duplicate { pairs: Vec<(PathBuf, PathBuf)> },
    /// Copies made in another folder, recorded as `Duplicate` is.
    Copy { pairs: Vec<(PathBuf, PathBuf)> },
    /// Files that went to the Recycle Bin, by where they were.
    Trash { paths: Vec<PathBuf> },
}

impl UndoAction {
    /// Localized menu/status label when this action is next on the Undo stack.
    pub fn undo_label(&self) -> &'static str {
        let t = finder_strings();
        match self {
            Self::Rename { .. } => t.undo_rename,
            Self::Move { .. } => t.undo_move,
            Self::CreateFolder { .. } => t.undo_create_folder,
            Self::Duplicate { .. } => t.undo_duplicate,
            Self::Copy { .. } => t.undo_copy,
            Self::Trash { .. } => t.undo_trash,
        }
    }

    /// Localized menu/status label when this action is next on the Redo stack.
    pub fn redo_label(&self) -> &'static str {
        let t = finder_strings();
        match self {
            Self::Rename { .. } => t.redo_rename,
            Self::Move { .. } => t.redo_move,
            Self::CreateFolder { .. } => t.redo_create_folder,
            Self::Duplicate { .. } => t.redo_duplicate,
            Self::Copy { .. } => t.redo_copy,
            Self::Trash { .. } => t.redo_trash,
        }
    }
}

/// Bounded in-memory Undo/Redo history for Finder file operations.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UndoStack {
    undo: Vec<UndoAction>,
    redo: Vec<UndoAction>,
}

impl UndoStack {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a newly performed user action, clearing any pending Redo branch.
    pub fn push(&mut self, action: UndoAction) {
        self.redo.clear();
        self.undo.push(action);
        if self.undo.len() > MAX_UNDO_HISTORY {
            self.undo.remove(0);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn peek_undo_label(&self) -> Option<&'static str> {
        self.undo.last().map(UndoAction::undo_label)
    }

    pub fn peek_redo_label(&self) -> Option<&'static str> {
        self.redo.last().map(UndoAction::redo_label)
    }

    pub fn pop_undo(&mut self) -> Option<UndoAction> {
        self.undo.pop()
    }

    pub fn pop_redo(&mut self) -> Option<UndoAction> {
        self.redo.pop()
    }

    /// Pushes a successfully undone action onto the Redo stack.
    pub fn push_redo(&mut self, action: UndoAction) {
        self.redo.push(action);
        if self.redo.len() > MAX_UNDO_HISTORY {
            self.redo.remove(0);
        }
    }

    /// Pushes a successfully redone action back onto the Undo stack without clearing Redo.
    pub fn push_undo_after_redo(&mut self, action: UndoAction) {
        self.undo.push(action);
        if self.undo.len() > MAX_UNDO_HISTORY {
            self.undo.remove(0);
        }
    }
}

/// Splits a filename into `(stem, dot_extension)`. Folders keep their entire name as `stem`.
pub fn split_stem_ext(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir {
        return (name, "");
    }
    if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        (&name[..dot], &name[dot..])
    } else {
        (name, "")
    }
}

/// Computes a collision-free macOS-style duplicate name:
/// - `report.pdf` -> `report copy.pdf` -> `report copy 2.pdf`
/// - `Photos` (dir) -> `Photos copy` -> `Photos copy 2`
pub fn compute_duplicate_name(
    original_name: &str,
    is_dir: bool,
    copy_word: &str,
    exists: impl Fn(&str) -> bool,
) -> String {
    let (stem, ext) = split_stem_ext(original_name, is_dir);
    let first = format!("{stem} {copy_word}{ext}");
    if !exists(&first) {
        return first;
    }
    for n in 2..=9_999u32 {
        let candidate = format!("{stem} {copy_word} {n}{ext}");
        if !exists(&candidate) {
            return candidate;
        }
    }
    format!("{stem} {copy_word} 10000{ext}")
}

/// Batch Rename mode matching macOS Finder's "Rename Finder Items" sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchRenameMode {
    ReplaceText,
    AddText,
    Format,
}

/// Insertion point for [`BatchRenameMode::AddText`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchRenamePosition {
    BeforeName,
    AfterName,
}

/// Which text field inside the Batch Rename sheet currently holds keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchRenameField {
    Primary,
    Secondary,
}

/// Validated preview and execution plan produced by [`BatchRenameState::plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenamePlan {
    pub pairs: Vec<(PathBuf, String)>,
    pub example_preview: String,
    pub changed_count: usize,
    pub has_conflict: bool,
    pub has_invalid_name: bool,
}

impl BatchRenamePlan {
    pub fn can_apply(&self) -> bool {
        self.changed_count > 0 && !self.has_conflict && !self.has_invalid_name
    }
}

/// Modal state for macOS-style Batch Rename (`F2` or context menu with 2+ items selected).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchRenameState {
    pub entries: Vec<(PathBuf, String, bool)>,
    pub mode: BatchRenameMode,
    pub position: BatchRenamePosition,
    pub active_field: BatchRenameField,
    pub primary_field: TextField,
    pub secondary_field: TextField,
}

impl BatchRenameState {
    pub fn from_entries(entries: &[&FileEntry]) -> Option<Self> {
        if entries.len() < 2 {
            return None;
        }
        let items: Vec<(PathBuf, String, bool)> = entries
            .iter()
            .filter(|e| !e.kind.is_drive())
            .map(|e| (e.path.clone(), e.name.clone(), e.is_dir))
            .collect();
        if items.len() < 2 {
            return None;
        }
        Some(Self {
            entries: items,
            mode: BatchRenameMode::ReplaceText,
            position: BatchRenamePosition::AfterName,
            active_field: BatchRenameField::Primary,
            primary_field: TextField::new("", 0),
            secondary_field: TextField::new("", 0),
        })
    }

    pub fn primary(&self) -> &str {
        self.primary_field.text()
    }

    pub fn secondary(&self) -> &str {
        self.secondary_field.text()
    }

    pub fn set_mode(&mut self, mode: BatchRenameMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.active_field = BatchRenameField::Primary;
        if mode == BatchRenameMode::Format && self.secondary().trim().parse::<u32>().is_err() {
            self.secondary_field.set_text("1");
        }
    }

    pub fn set_active_field(&mut self, field: BatchRenameField) {
        if self.mode == BatchRenameMode::AddText && field == BatchRenameField::Secondary {
            return;
        }
        self.active_field = field;
    }

    pub fn toggle_field(&mut self) {
        if self.mode == BatchRenameMode::AddText {
            self.active_field = BatchRenameField::Primary;
            return;
        }
        self.active_field = match self.active_field {
            BatchRenameField::Primary => BatchRenameField::Secondary,
            BatchRenameField::Secondary => BatchRenameField::Primary,
        };
    }

    pub fn active_text(&self) -> &str {
        match self.active_field {
            BatchRenameField::Primary => self.primary_field.text(),
            BatchRenameField::Secondary => self.secondary_field.text(),
        }
    }

    pub fn active_field_mut(&mut self) -> &mut TextField {
        match self.active_field {
            BatchRenameField::Primary => &mut self.primary_field,
            BatchRenameField::Secondary => &mut self.secondary_field,
        }
    }

    pub fn insert_char(&mut self, ch: char) {
        if self.mode == BatchRenameMode::Format
            && self.active_field == BatchRenameField::Secondary
            && !ch.is_ascii_digit()
        {
            return;
        }
        if matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            return;
        }
        self.active_field_mut().char(ch);
    }

    pub fn insert_str(&mut self, text: &str) {
        let filtered: String = text
            .chars()
            .filter(|&ch| {
                if ch.is_control() {
                    return false;
                }
                if self.mode == BatchRenameMode::Format
                    && self.active_field == BatchRenameField::Secondary
                    && !ch.is_ascii_digit()
                {
                    return false;
                }
                !matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            })
            .collect();
        if !filtered.is_empty() {
            self.active_field_mut().insert(&filtered);
        }
    }

    pub fn select_all(&mut self) {
        self.active_field_mut().select_all();
    }

    pub fn backspace(&mut self) {
        self.active_field_mut().delete_back(false);
    }

    pub fn delete_forward(&mut self) {
        self.active_field_mut().delete_forward(false);
    }

    pub fn move_left(&mut self) {
        let field = self.active_field_mut();
        let cursor = field.cursor().saturating_sub(1);
        field.move_to(cursor, false);
    }

    pub fn move_right(&mut self) {
        let field = self.active_field_mut();
        let cursor = (field.cursor() + 1).min(field.len());
        field.move_to(cursor, false);
    }

    pub fn move_home(&mut self) {
        self.active_field_mut().move_to(0, false);
    }

    pub fn move_end(&mut self) {
        let field = self.active_field_mut();
        field.move_to(field.len(), false);
    }

    /// Evaluates the rename plan across all selected items with collision and validity checks.
    pub fn plan(&self) -> BatchRenamePlan {
        let primary = self.primary();
        let secondary = self.secondary();
        let start_num: u32 = secondary.trim().parse().unwrap_or(1);
        let pad_width = if self.entries.len() >= 100 {
            3
        } else if self.entries.len() >= 10 {
            2
        } else {
            1
        };
        let mut pairs = Vec::with_capacity(self.entries.len());
        let mut seen = HashSet::with_capacity(self.entries.len());
        let mut has_conflict = false;
        let mut has_invalid_name = false;
        let mut changed_count = 0usize;

        for (idx, (path, name, is_dir)) in self.entries.iter().enumerate() {
            let (stem, ext) = split_stem_ext(name, *is_dir);
            let next_name = match self.mode {
                BatchRenameMode::ReplaceText => {
                    if primary.is_empty() {
                        name.clone()
                    } else {
                        name.replace(primary, secondary)
                    }
                }
                BatchRenameMode::AddText => match self.position {
                    BatchRenamePosition::BeforeName => format!("{primary}{name}"),
                    BatchRenamePosition::AfterName => format!("{stem}{primary}{ext}"),
                },
                BatchRenameMode::Format => {
                    let num = start_num.saturating_add(idx as u32);
                    let prefix = primary.trim();
                    if prefix.is_empty() {
                        name.clone()
                    } else if pad_width > 1 {
                        format!("{prefix} {num:0pad_width$}{ext}")
                    } else {
                        format!("{prefix} {num}{ext}")
                    }
                }
            };
            let trimmed = next_name.trim();
            if trimmed.is_empty()
                || trimmed == "."
                || trimmed == ".."
                || trimmed
                    .chars()
                    .any(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
            {
                has_invalid_name = true;
            }
            let key = next_name.to_ascii_lowercase();
            if !seen.insert(key) {
                has_conflict = true;
            }
            if next_name != *name {
                changed_count += 1;
            }
            pairs.push((path.clone(), next_name));
        }

        let example_preview = pairs
            .first()
            .map(|(_, n)| n.clone())
            .unwrap_or_default();

        BatchRenamePlan {
            pairs,
            example_preview,
            changed_count,
            has_conflict,
            has_invalid_name,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ports::FsEntryRaw;

    fn sample_entry(name: &str, is_dir: bool) -> FileEntry {
        let ext = if is_dir {
            String::new()
        } else {
            name.rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default()
        };
        FileEntry::from_raw(
            FsEntryRaw {
                name: name.to_string(),
                path: PathBuf::from(format!(r"C:\Work\{name}")),
                is_dir,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 128,
                modified_unix_secs: 0,
                created_unix_secs: 0,
                accessed_unix_secs: 0,
                extension: ext,
            },
            Vec::new(),
        )
    }

    #[test]
    fn undo_stack_pushes_pops_redoes_and_bounds_history() {
        let mut stack = UndoStack::new();
        assert!(!stack.can_undo());
        assert!(!stack.can_redo());

        let act = UndoAction::CreateFolder {
            path: PathBuf::from(r"C:\Work\New"),
        };
        stack.push(act.clone());
        assert!(stack.can_undo());
        assert_eq!(stack.peek_undo_label(), Some("Undo New Folder"));

        let undone = stack.pop_undo().expect("undo");
        assert_eq!(undone, act);
        stack.push_redo(undone);
        assert!(stack.can_redo());
        assert_eq!(stack.peek_redo_label(), Some("Redo New Folder"));

        let redone = stack.pop_redo().expect("redo");
        stack.push_undo_after_redo(redone);
        assert!(stack.can_undo());

        // New push clears redo branch and caps length at MAX_UNDO_HISTORY
        for i in 0..(MAX_UNDO_HISTORY + 8) {
            stack.push(UndoAction::CreateFolder {
                path: PathBuf::from(format!(r"C:\Work\F{i}")),
            });
        }
        assert!(!stack.can_redo());
        let mut count = 0;
        while stack.pop_undo().is_some() {
            count += 1;
        }
        assert_eq!(count, MAX_UNDO_HISTORY);
    }

    #[test]
    fn duplicate_name_avoids_collisions_for_files_and_folders() {
        let existing: HashSet<&str> = ["report copy.pdf", "report copy 2.pdf", "Photos copy"]
            .into_iter()
            .collect();
        assert_eq!(
            compute_duplicate_name("report.pdf", false, "copy", |n| existing.contains(n)),
            "report copy 3.pdf"
        );
        assert_eq!(
            compute_duplicate_name("notes.md", false, "copy", |n| existing.contains(n)),
            "notes copy.md"
        );
        assert_eq!(
            compute_duplicate_name("Photos", true, "copy", |n| existing.contains(n)),
            "Photos copy 2"
        );
    }

    #[test]
    fn batch_rename_supports_replace_add_format_and_detects_conflicts() {
        let a = sample_entry("IMG_01.png", false);
        let b = sample_entry("IMG_02.png", false);
        let refs = [&a, &b];
        let mut br = BatchRenameState::from_entries(&refs).expect("batch rename");

        // Replace Text
        br.primary_field.set_text("IMG_");
        br.secondary_field.set_text("Photo_");
        let plan = br.plan();
        assert!(plan.can_apply());
        assert_eq!(plan.pairs[0].1, "Photo_01.png");
        assert_eq!(plan.pairs[1].1, "Photo_02.png");
        assert_eq!(plan.example_preview, "Photo_01.png");

        // Add Text after stem preserves extension
        br.set_mode(BatchRenameMode::AddText);
        br.primary_field.set_text("_final");
        br.position = BatchRenamePosition::AfterName;
        let plan = br.plan();
        assert_eq!(plan.pairs[0].1, "IMG_01_final.png");
        assert_eq!(plan.pairs[1].1, "IMG_02_final.png");

        // Format mode numbers sequentially
        br.set_mode(BatchRenameMode::Format);
        br.primary_field.set_text("Vacation");
        br.secondary_field.set_text("10");
        let plan = br.plan();
        assert!(plan.can_apply());
        assert_eq!(plan.pairs[0].1, "Vacation 10.png");
        assert_eq!(plan.pairs[1].1, "Vacation 11.png");

        // Conflict detection when two items map to the same name
        br.set_mode(BatchRenameMode::ReplaceText);
        br.primary_field.set_text("01");
        br.secondary_field.set_text("02");
        let conflict = br.plan();
        assert!(conflict.has_conflict);
        assert!(!conflict.can_apply());
    }
}

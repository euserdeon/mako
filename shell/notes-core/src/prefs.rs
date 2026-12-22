//! Persisted Mako Notes preferences (`notes-prefs.json`) and Back/Forward `PageHistory`.

use serde::{Deserialize, Serialize};

use crate::math::MathMode;
use crate::model::{ParagraphKind, SortOrder, ViewMode};

/// Default paragraph style assigned to the first line of a newly created note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewNoteStartStyle {
    #[default]
    Title,
    Heading,
    Body,
}

impl NewNoteStartStyle {
    pub const fn to_paragraph_kind(self) -> ParagraphKind {
        match self {
            Self::Title => ParagraphKind::Title,
            Self::Heading => ParagraphKind::Heading,
            Self::Body => ParagraphKind::Body,
        }
    }
}

/// Accent palette mode for Mako Notes.
///
/// Architecture decision note (pending review in PR 3 and PR 11):
/// defaults to classic Apple Notes yellow/amber; confirm contrast in Light/Dark snapshots
/// and decide whether to keep NotesYellow as default or follow Mako's global `AccentColor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotesAccentMode {
    #[default]
    NotesYellow,
    SystemAccent,
}

/// Global hotkey for summoning Quick Note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickNoteHotkey {
    #[default]
    CtrlAltN,
    CtrlShiftN,
    AltShiftN,
    Disabled,
}

/// User preferences persisted in `%APPDATA%\MakoShell\notes-prefs.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotesPreferences {
    pub default_sort: SortOrder,
    pub new_note_start: NewNoteStartStyle,
    pub auto_sort_checklists: bool,
    pub math_mode: MathMode,
    pub accent_mode: NotesAccentMode,
    /// Minutes of inactivity before auto-locking unlocked secret notes (`0` = manual only).
    pub auto_lock_minutes: u16,
    /// Opt-in privacy flag for fetching web page title/favicon previews on links.
    pub fetch_link_previews: bool,
    pub view_mode: ViewMode,
    pub sidebar_visible: bool,
    pub sidebar_width_dip: f32,
    pub list_width_dip: f32,
    pub window_rect: Option<(i32, i32, i32, i32)>,
    pub quick_note_hotkey: QuickNoteHotkey,
    pub quick_note_hot_corner: bool,
    /// Whether `mako-notes.exe` is pinned to the Dock by default (confirmed decision #3).
    pub default_pin_to_dock: bool,
}

impl Default for NotesPreferences {
    fn default() -> Self {
        Self {
            default_sort: SortOrder::default(),
            new_note_start: NewNoteStartStyle::Title,
            auto_sort_checklists: true,
            math_mode: MathMode::Suggest,
            accent_mode: NotesAccentMode::NotesYellow,
            auto_lock_minutes: 5,
            fetch_link_previews: false,
            view_mode: ViewMode::List,
            sidebar_visible: true,
            sidebar_width_dip: 220.0,
            list_width_dip: 280.0,
            window_rect: None,
            quick_note_hotkey: QuickNoteHotkey::CtrlAltN,
            quick_note_hot_corner: false,
            default_pin_to_dock: true,
        }
    }
}

impl NotesPreferences {
    /// Clamps and sanitizes numeric boundaries loaded from disk.
    pub fn sanitize(&mut self) {
        self.sidebar_width_dip = self.sidebar_width_dip.clamp(180.0, 360.0);
        self.list_width_dip = self.list_width_dip.clamp(220.0, 480.0);
        self.auto_lock_minutes = self.auto_lock_minutes.min(240);
    }
}

/// Generic Back/Forward navigation stack with per-entry scroll offset restoration.
#[derive(Debug, Clone)]
pub struct PageHistory<T> {
    entries: Vec<(T, f32)>,
    cursor: usize,
    max_entries: usize,
}

impl<T: PartialEq + Clone> PageHistory<T> {
    pub fn new(initial: T) -> Self {
        Self {
            entries: vec![(initial, 0.0)],
            cursor: 0,
            max_entries: 64,
        }
    }

    pub fn current(&self) -> &T {
        &self.entries[self.cursor].0
    }

    pub fn current_scroll(&self) -> f32 {
        self.entries[self.cursor].1
    }

    pub fn set_current_scroll(&mut self, scroll_y: f32) {
        self.entries[self.cursor].1 = scroll_y.max(0.0);
    }

    pub fn can_go_back(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.cursor + 1 < self.entries.len()
    }

    /// Visits `page`, saving `current_scroll` and dropping any Forward history.
    pub fn visit(&mut self, page: T, current_scroll: f32) {
        self.set_current_scroll(current_scroll);
        if self.entries[self.cursor].0 == page {
            return;
        }
        self.entries.truncate(self.cursor + 1);
        if self.entries.len() >= self.max_entries {
            self.entries.remove(0);
            self.cursor = self.cursor.saturating_sub(1);
        }
        self.entries.push((page, 0.0));
        self.cursor = self.entries.len() - 1;
    }

    pub fn go_back(&mut self, current_scroll: f32) -> Option<(T, f32)> {
        if !self.can_go_back() {
            return None;
        }
        self.set_current_scroll(current_scroll);
        self.cursor -= 1;
        Some(self.entries[self.cursor].clone())
    }

    pub fn go_forward(&mut self, current_scroll: f32) -> Option<(T, f32)> {
        if !self.can_go_forward() {
            return None;
        }
        self.set_current_scroll(current_scroll);
        self.cursor += 1;
        Some(self.entries[self.cursor].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_load_legacy_json_and_sanitize() {
        let legacy: NotesPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(legacy, NotesPreferences::default());
        assert_eq!(legacy.accent_mode, NotesAccentMode::NotesYellow);
        assert_eq!(legacy.quick_note_hotkey, QuickNoteHotkey::CtrlAltN);
        assert!(legacy.default_pin_to_dock);
        assert!(!legacy.fetch_link_previews);

        let mut crazy: NotesPreferences =
            serde_json::from_str(r#"{"sidebar_width_dip": 999, "list_width_dip": 5, "auto_lock_minutes": 9999}"#).unwrap();
        crazy.sanitize();
        assert_eq!(crazy.sidebar_width_dip, 360.0);
        assert_eq!(crazy.list_width_dip, 220.0);
        assert_eq!(crazy.auto_lock_minutes, 240);

        let json = serde_json::to_string(&crazy).unwrap();
        let back: NotesPreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(back, crazy);
    }

    #[test]
    fn page_history_restores_scroll_and_clears_forward_on_new_visit() {
        let mut h = PageHistory::new(1u64);
        assert!(!h.can_go_back());
        assert!(!h.can_go_forward());

        h.visit(2, 120.0);
        h.visit(3, 80.0);
        assert_eq!(h.go_back(40.0), Some((2, 80.0)));
        assert_eq!(h.go_back(55.0), Some((1, 120.0)));
        assert_eq!(h.go_forward(0.0), Some((2, 55.0)));
        h.visit(4, 12.0);
        assert!(!h.can_go_forward());
        assert_eq!(h.current(), &4);
    }
}

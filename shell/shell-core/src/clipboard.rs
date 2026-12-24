//! Pure in-memory MRU clipboard history ring buffer for Spotlight search.
//!
//! Zero disk writes and zero idle polling: platform adapters push text entries strictly in
//! response to OS clipboard-change events (`WM_CLIPBOARDUPDATE`).

use crate::i18n::{Language, ui_strings};
use crate::menu_bar::{SpotlightItem, SpotlightItemKind};

/// Maximum number of recent clipboard text entries retained in memory.
pub const MAX_CLIPBOARD_HISTORY: usize = 30;

/// Maximum UTF-8 byte length accepted for a single clipboard entry (32 KiB).
pub const MAX_CLIPBOARD_ENTRY_BYTES: usize = 32 * 1024;

/// Maximum Unicode scalar characters shown in a single-line Spotlight preview.
const PREVIEW_MAX_CHARS: usize = 72;

/// Single captured clipboard text snippet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEntry {
    /// Exact original text restored to the clipboard when selected.
    pub text: String,
    /// Compact single-line preview suitable for Spotlight rows.
    pub preview: String,
}

impl ClipboardEntry {
    /// Builds an entry from raw text, collapsing whitespace into a clean single-line preview.
    pub fn new(text: String) -> Self {
        let preview = collapse_preview(&text, PREVIEW_MAX_CHARS);
        Self { text, preview }
    }
}

/// Bounded in-memory MRU history of copied text snippets.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardHistory {
    entries: Vec<ClipboardEntry>,
}

impl ClipboardHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a newly copied snippet at the front (MRU) of the history.
    ///
    /// Rejects empty, whitespace-only, or oversized (>32 KiB) text. If an identical entry already
    /// exists, promotes it to the front instead of duplicating. Returns `true` when the history
    /// changed.
    pub fn push(&mut self, text: &str) -> bool {
        if text.len() > MAX_CLIPBOARD_ENTRY_BYTES || text.trim().is_empty() {
            return false;
        }
        if let Some(first) = self.entries.first()
            && first.text == text
        {
            return false;
        }
        if let Some(pos) = self.entries.iter().position(|e| e.text == text) {
            let entry = self.entries.remove(pos);
            self.entries.insert(0, entry);
            return true;
        }
        self.entries.insert(0, ClipboardEntry::new(text.to_string()));
        if self.entries.len() > MAX_CLIPBOARD_HISTORY {
            self.entries.truncate(MAX_CLIPBOARD_HISTORY);
        }
        true
    }

    pub fn entries(&self) -> &[ClipboardEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Lets go of the text that starts as `head` does ([`crate::head_of_text`]).
    pub fn forget(&mut self, head: &str) {
        self.entries.retain(|entry| crate::head_of_text(&entry.text) != head);
    }

    /// Converts all captured entries (in MRU order) into Spotlight catalog items.
    pub fn build_spotlight_items(&self, lang: Language) -> Vec<SpotlightItem> {
        let ui = ui_strings(lang);
        let subtitle = format!("{}  •  {}", ui.search_clipboard_category, ui.search_copy_hint);
        self.entries
            .iter()
            .map(|entry| SpotlightItem {
                kind: SpotlightItemKind::Clipboard,
                title: entry.preview.clone(),
                subtitle: subtitle.clone(),
                target: entry.text.clone(),
            })
            .collect()
    }
}

/// Collapses newlines, tabs, and repeated spaces into a single-line preview with an ellipsis
/// when longer than `max_chars`.
pub fn collapse_preview(text: &str, max_chars: usize) -> String {
    let mut collapsed = String::with_capacity(text.len().min(max_chars + 8));
    let mut prev_space = true;
    let mut count = 0usize;
    let mut truncated = false;

    for ch in text.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                if count >= max_chars {
                    truncated = true;
                    break;
                }
                collapsed.push(' ');
                count += 1;
                prev_space = true;
            }
        } else {
            if count >= max_chars {
                truncated = true;
                break;
            }
            collapsed.push(ch);
            count += 1;
            prev_space = false;
        }
    }

    let trimmed = collapsed.trim_end();
    if truncated {
        format!("{trimmed}…")
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_can_be_let_go_of_alone() {
        let mut history = ClipboardHistory::new();
        history.push("one");
        history.push("two");
        history.forget("one");
        history.forget("three");
        assert_eq!(history.len(), 1);
        assert_eq!(history.entries()[0].text, "two");
    }

    #[test]
    fn clipboard_history_deduplicates_promotes_mru_and_caps_at_max() {
        let mut h = ClipboardHistory::new();
        assert!(!h.push(""));
        assert!(!h.push("   \r\n\t  "));
        assert!(!h.push(&"x".repeat(MAX_CLIPBOARD_ENTRY_BYTES + 1)));
        assert!(h.is_empty());

        assert!(h.push("first"));
        assert!(!h.push("first")); // already at front -> no-op
        assert!(h.push("second"));
        assert!(h.push("third"));
        assert_eq!(h.entries()[0].text, "third");
        assert_eq!(h.entries()[2].text, "first");

        // Re-copying an older entry promotes it to front without duplicating.
        assert!(h.push("first"));
        assert_eq!(h.len(), 3);
        assert_eq!(h.entries()[0].text, "first");
        assert_eq!(h.entries()[1].text, "third");

        // Cap at MAX_CLIPBOARD_HISTORY.
        for i in 0..(MAX_CLIPBOARD_HISTORY + 10) {
            h.push(&format!("item-{i}"));
        }
        assert_eq!(h.len(), MAX_CLIPBOARD_HISTORY);
        assert_eq!(
            h.entries()[0].text,
            format!("item-{}", MAX_CLIPBOARD_HISTORY + 9)
        );

        h.clear();
        assert!(h.is_empty());
    }

    #[test]
    fn clipboard_preview_collapses_multiline_whitespace_and_truncates() {
        let mut h = ClipboardHistory::new();
        h.push("  line one\r\n\t  line two   \nline three ");
        assert_eq!(h.entries()[0].preview, "line one line two line three");

        let long = "a".repeat(120);
        h.push(&long);
        assert_eq!(h.entries()[0].preview.chars().count(), PREVIEW_MAX_CHARS + 1);
        assert!(h.entries()[0].preview.ends_with('…'));

        let items = h.build_spotlight_items(Language::PtBr);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].kind, SpotlightItemKind::Clipboard);
        assert_eq!(items[0].target, long);
        assert!(items[0].subtitle.contains("Área de Transferência"));
    }
}

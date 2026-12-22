//! Smart Folder filter rules and pure evaluator (ALL / ANY semantics).

use serde::{Deserialize, Serialize};

use crate::links::normalize_tag;
use crate::model::{AttachmentKind, FolderId, Note, SmartFolderId, SortOrder};

/// How multiple filters in a [`SmartFolder`] combine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchMode {
    #[default]
    All,
    Any,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateFilterKind {
    Created,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum DateFilter {
    LastNDays(u32),
    Between { from_secs: i64, to_secs: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecklistFilter {
    Any,
    WithUnchecked,
    AllChecked,
}

/// A single predicate inside a [`SmartFolder`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "filter", content = "value", rename_all = "snake_case")]
pub enum SmartFilter {
    Tag(String),
    NoTags,
    Date {
        kind: DateFilterKind,
        filter: DateFilter,
    },
    Checklist(ChecklistFilter),
    HasAttachment(Option<AttachmentKind>),
    HasDrawing,
    HasAudio,
    HasLinks,
    Pinned(bool),
    Locked(bool),
    QuickNote(bool),
    InFolder(FolderId),
}

/// Saved dynamic folder matching notes based on [`SmartFilter`] rules.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SmartFolder {
    pub id: SmartFolderId,
    pub name: String,
    pub match_mode: MatchMode,
    pub filters: Vec<SmartFilter>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_override: Option<SortOrder>,
}

/// Evaluates whether `note` belongs to `folder`.
///
/// Deleted notes are always excluded. For locked notes, body-derived filters return `false`
/// so locked content is never leaked by Smart Folder membership.
pub fn matches_smart_folder(note: &Note, folder: &SmartFolder, now_secs: i64) -> bool {
    if note.is_deleted() || folder.filters.is_empty() {
        return false;
    }
    match folder.match_mode {
        MatchMode::All => folder
            .filters
            .iter()
            .all(|f| matches_filter(note, f, now_secs)),
        MatchMode::Any => folder
            .filters
            .iter()
            .any(|f| matches_filter(note, f, now_secs)),
    }
}

fn matches_filter(note: &Note, filter: &SmartFilter, now_secs: i64) -> bool {
    match filter {
        SmartFilter::Tag(tag) => {
            if note.locked {
                return false;
            }
            let Some(norm) = normalize_tag(tag) else {
                return false;
            };
            note.tags.iter().any(|t| normalize_tag(t).as_deref() == Some(norm.as_str()))
        }
        SmartFilter::NoTags => !note.locked && note.tags.is_empty(),
        SmartFilter::Date { kind, filter } => {
            let ts = match kind {
                DateFilterKind::Created => note.created_at,
                DateFilterKind::Modified => note.modified_at,
            };
            match *filter {
                DateFilter::LastNDays(days) => {
                    let window = i64::from(days) * 86_400;
                    now_secs.saturating_sub(ts) <= window && ts <= now_secs + 86_400
                }
                DateFilter::Between { from_secs, to_secs } => ts >= from_secs && ts <= to_secs,
            }
        }
        SmartFilter::Checklist(mode) => {
            if note.locked {
                return false;
            }
            match mode {
                ChecklistFilter::Any => note.doc.has_checklist(),
                ChecklistFilter::WithUnchecked => note.doc.has_open_checklist(),
                ChecklistFilter::AllChecked => {
                    note.doc.has_checklist() && !note.doc.has_open_checklist()
                }
            }
        }
        SmartFilter::HasAttachment(kind) => !note.locked && note.doc.has_attachment(*kind),
        SmartFilter::HasDrawing => !note.locked && note.doc.has_drawing(),
        SmartFilter::HasAudio => !note.locked && note.doc.has_audio(),
        SmartFilter::HasLinks => !note.locked && note.doc.has_links(),
        SmartFilter::Pinned(want) => note.pinned == *want,
        SmartFilter::Locked(want) => note.locked == *want,
        SmartFilter::QuickNote(want) => note.is_quick_note == *want,
        SmartFilter::InFolder(fid) => note.folder_id == Some(*fid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, ParagraphKind};

    #[test]
    fn smart_folder_all_and_any_match_expected_notes() {
        let now = 1_700_000_000;
        let mut n = Note::new(1, Some(10), ParagraphKind::Title, now - 3_600);
        n.doc.blocks[0] = Block::text(1, ParagraphKind::Title, "Soup #recipes");
        n.doc.blocks.push(Block::text(
            2,
            ParagraphKind::Checklist {
                indent: 0,
                checked: false,
            },
            "Carrots",
        ));
        n.sync_derived_metadata();

        let sf = SmartFolder {
            id: 1,
            name: "To Cook".into(),
            match_mode: MatchMode::All,
            filters: vec![
                SmartFilter::Tag("Recipes".into()),
                SmartFilter::Checklist(ChecklistFilter::WithUnchecked),
                SmartFilter::Date {
                    kind: DateFilterKind::Modified,
                    filter: DateFilter::LastNDays(7),
                },
            ],
            sort_override: None,
        };
        assert!(matches_smart_folder(&n, &sf, now));

        // Locked note hides body/tag predicates.
        n.locked = true;
        assert!(!matches_smart_folder(&n, &sf, now));

        let locked_sf = SmartFolder {
            id: 2,
            name: "Locked".into(),
            match_mode: MatchMode::All,
            filters: vec![SmartFilter::Locked(true)],
            sort_override: None,
        };
        assert!(matches_smart_folder(&n, &locked_sf, now));
    }
}

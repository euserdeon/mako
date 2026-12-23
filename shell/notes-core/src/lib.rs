#![forbid(unsafe_code)]
//! Pure platform-agnostic domain logic for Mako Notes (`mako-notes.exe`).
//!
//! Zero OS, windowing, SQLite, networking, or GPU dependencies (enforced by CI tree gate).
//!
//! Architecture decision note (pending review in PR 3 / `feat/notes-app-mvp`):
//! persistence in `platform-windows/src/notes/db.rs` will use SQLite (`rusqlite 0.44` bundled)
//! with FTS5 for instant search and attachment indexing; revisit SQLite vs atomic files during
//! PR 3 review if external folder sync becomes a priority.

pub mod drawing;
pub mod editor;
pub mod grouping;
pub mod links;
pub mod markdown;
pub mod math;
pub mod model;
pub mod prefs;
pub mod search;
pub mod smart_folder;

pub use drawing::{
    DrawingData, DrawingShape, DrawingTextBox, DrawingTool, STROKE_WIDTH_PRESETS, ShapeKind,
    Stroke, StrokePoint,
};
pub use editor::{DocPos, DocSelection, EditorState, UndoStack, find_in_doc};
pub use grouping::{
    DateBucket, civil_date_from_unix, date_bucket_for, group_notes, is_expired_deleted, sort_notes,
};
pub use links::{
    DetectedUrl, backlinks_to, detect_urls, extract_tags, find_note_link_trigger,
    find_tag_trigger, normalize_tag, replace_tag_in_note,
};
pub use markdown::{doc_to_markdown, markdown_to_doc, plain_text_to_doc, selection_to_markdown};
pub use math::{
    MathEvalKind, MathLineResult, MathMode, evaluate_note_math, evaluate_single_expression,
};
pub use model::{
    AttachmentDisplaySize, AttachmentId, AttachmentKind, AttachmentRef, AudioMeta, Block, BlockId,
    BlockKind, Folder, FolderId, HighlightColor, LinkCardMeta, LinkTarget, LockedMetadata, Note,
    NoteDoc, NoteId, NotesError, ParagraphKind, RECENTLY_DELETED_RETENTION_SECS, SidebarSelection,
    SmartFolderId, SortBy, SortDirection, SortOrder, Span, StrokeId, SystemView, TableCell,
    TableData, TextAlign, TextStyle, ViewMode, merge_adjacent_spans,
};
pub use prefs::{
    NewNoteStartStyle, NotesAccentMode, NotesPreferences, PageHistory, QuickNoteHotkey,
};
pub use search::{SearchMatch, SearchQuery, SearchQuickFilter, search_notes};
pub use smart_folder::{
    ChecklistFilter, DateFilter, DateFilterKind, MatchMode, SmartFilter, SmartFolder,
    matches_smart_folder,
};

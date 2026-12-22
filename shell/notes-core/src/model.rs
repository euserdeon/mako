//! Core data model for Mako Notes: documents, rich-text blocks, spans, tables,
//! attachments, folders, notes, sorting, and view modes.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::drawing::DrawingData;
use crate::links::extract_tags;

pub type NoteId = u64;
pub type FolderId = u64;
pub type BlockId = u64;
pub type AttachmentId = u64;
pub type SmartFolderId = u64;
pub type StrokeId = u64;

/// Deleted notes are kept in Recently Deleted for 30 days before automatic purge.
pub const RECENTLY_DELETED_RETENTION_SECS: i64 = 30 * 24 * 60 * 60;

/// Domain errors returned by pure note operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NotesError {
    #[error("note {0} not found")]
    NoteNotFound(NoteId),
    #[error("folder {0} not found")]
    FolderNotFound(FolderId),
    #[error("invalid folder hierarchy: cannot move folder into itself or a descendant")]
    InvalidFolderParent,
    #[error("note is locked")]
    NoteLocked,
}

/// Text highlight colors (macOS Notes palette: Yellow classic + 5 accent highlights).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HighlightColor {
    Yellow,
    Purple,
    Pink,
    Orange,
    Mint,
    Blue,
}

impl HighlightColor {
    pub const ALL: [Self; 6] = [
        Self::Yellow,
        Self::Purple,
        Self::Pink,
        Self::Orange,
        Self::Mint,
        Self::Blue,
    ];
}

/// Horizontal text alignment for a paragraph block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Target of an inline hyperlink inside a note.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum LinkTarget {
    Url(String),
    Note(NoteId),
}

/// Inline character formatting applied to a [`Span`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
    pub mono: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub highlight: Option<HighlightColor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<LinkTarget>,
}

impl TextStyle {
    pub fn is_plain(&self) -> bool {
        !self.bold
            && !self.italic
            && !self.underline
            && !self.strikethrough
            && !self.mono
            && self.highlight.is_none()
            && self.link.is_none()
    }
}

/// A contiguous run of text sharing one [`TextStyle`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    #[serde(default)]
    pub style: TextStyle,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: TextStyle::default(),
        }
    }

    pub fn styled(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            text: text.into(),
            style,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// Merges neighbouring spans that have identical styles and drops empty spans.
/// Always leaves at least zero spans (callers decide whether to keep a trailing empty span).
pub fn merge_adjacent_spans(spans: &mut Vec<Span>) {
    let mut out: Vec<Span> = Vec::with_capacity(spans.len());
    for span in spans.drain(..) {
        if span.text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.style == span.style
        {
            last.text.push_str(&span.text);
        } else {
            out.push(span);
        }
    }
    *spans = out;
}

/// Structural paragraph/list style of a text block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ParagraphKind {
    #[default]
    Body,
    Title,
    Heading,
    Subheading,
    Quote,
    Code,
    BulletList {
        #[serde(default)]
        indent: u8,
    },
    DashedList {
        #[serde(default)]
        indent: u8,
    },
    NumberedList {
        #[serde(default)]
        indent: u8,
    },
    Checklist {
        #[serde(default)]
        indent: u8,
        #[serde(default)]
        checked: bool,
    },
}

impl ParagraphKind {
    pub const fn indent(self) -> u8 {
        match self {
            Self::BulletList { indent }
            | Self::DashedList { indent }
            | Self::NumberedList { indent }
            | Self::Checklist { indent, .. } => indent,
            _ => 0,
        }
    }

    pub const fn with_indent(self, indent: u8) -> Self {
        let indent = if indent > 6 { 6 } else { indent };
        match self {
            Self::BulletList { .. } => Self::BulletList { indent },
            Self::DashedList { .. } => Self::DashedList { indent },
            Self::NumberedList { .. } => Self::NumberedList { indent },
            Self::Checklist { checked, .. } => Self::Checklist { indent, checked },
            other => other,
        }
    }

    pub const fn is_list(self) -> bool {
        matches!(
            self,
            Self::BulletList { .. }
                | Self::DashedList { .. }
                | Self::NumberedList { .. }
                | Self::Checklist { .. }
        )
    }

    pub const fn is_checklist(self) -> bool {
        matches!(self, Self::Checklist { .. })
    }

    pub const fn is_checked(self) -> bool {
        matches!(self, Self::Checklist { checked: true, .. })
    }

    /// Heading level eligible for collapsible sections (`1 = Heading`, `2 = Subheading`).
    pub const fn collapsible_level(self) -> Option<u8> {
        match self {
            Self::Heading => Some(1),
            Self::Subheading => Some(2),
            _ => None,
        }
    }

    /// Heading depth used to find where a collapsible section ends (`0 = Title`, `1 = Heading`, `2 = Subheading`).
    pub const fn section_depth(self) -> Option<u8> {
        match self {
            Self::Title => Some(0),
            Self::Heading => Some(1),
            Self::Subheading => Some(2),
            _ => None,
        }
    }
}

/// Single cell inside a [`TableData`] block.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TableCell {
    pub spans: Vec<Span>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked: Option<bool>,
}

impl TableCell {
    pub fn from_text(text: impl Into<String>) -> Self {
        let text = text.into();
        let spans = if text.is_empty() {
            Vec::new()
        } else {
            vec![Span::plain(text)]
        };
        Self {
            spans,
            checked: None,
        }
    }

    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for s in &self.spans {
            out.push_str(&s.text);
        }
        out
    }
}

/// Native editable table block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableData {
    /// Relative column width weights (normalized on display).
    pub col_widths: Vec<f32>,
    pub rows: Vec<Vec<TableCell>>,
}

impl Default for TableData {
    fn default() -> Self {
        Self::new(2, 2)
    }
}

impl TableData {
    pub fn new(row_count: usize, col_count: usize) -> Self {
        let row_count = row_count.max(1);
        let col_count = col_count.max(1);
        let col_widths = vec![1.0 / col_count as f32; col_count];
        let rows = (0..row_count)
            .map(|_| vec![TableCell::default(); col_count])
            .collect();
        Self { col_widths, rows }
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    pub fn col_count(&self) -> usize {
        self.col_widths.len()
    }

    pub fn add_row(&mut self, at: usize) {
        let idx = at.min(self.rows.len());
        let cols = self.col_count().max(1);
        self.rows.insert(idx, vec![TableCell::default(); cols]);
    }

    pub fn remove_row(&mut self, idx: usize) -> bool {
        if self.rows.len() <= 1 || idx >= self.rows.len() {
            return false;
        }
        self.rows.remove(idx);
        true
    }

    pub fn add_col(&mut self, at: usize) {
        let idx = at.min(self.col_count());
        let w = 1.0 / (self.col_count() + 1) as f32;
        self.col_widths.insert(idx, w);
        for row in &mut self.rows {
            row.insert(idx.min(row.len()), TableCell::default());
        }
        self.normalize_widths();
    }

    pub fn remove_col(&mut self, idx: usize) -> bool {
        if self.col_widths.len() <= 1 || idx >= self.col_widths.len() {
            return false;
        }
        self.col_widths.remove(idx);
        for row in &mut self.rows {
            if idx < row.len() {
                row.remove(idx);
            }
        }
        self.normalize_widths();
        true
    }

    pub fn move_row(&mut self, from: usize, to: usize) -> bool {
        if from >= self.rows.len() || to >= self.rows.len() || from == to {
            return false;
        }
        let row = self.rows.remove(from);
        self.rows.insert(to, row);
        true
    }

    pub fn move_col(&mut self, from: usize, to: usize) -> bool {
        if from >= self.col_widths.len() || to >= self.col_widths.len() || from == to {
            return false;
        }
        let w = self.col_widths.remove(from);
        self.col_widths.insert(to, w);
        for row in &mut self.rows {
            if from < row.len() {
                let cell = row.remove(from);
                row.insert(to.min(row.len()), cell);
            }
        }
        true
    }

    pub fn resize_col(&mut self, idx: usize, delta_weight: f32) -> bool {
        let next = idx + 1;
        if next >= self.col_widths.len() {
            return false;
        }
        let min_w = 0.08_f32;
        let pair_sum = self.col_widths[idx] + self.col_widths[next];
        let new_a = (self.col_widths[idx] + delta_weight).clamp(min_w, (pair_sum - min_w).max(min_w));
        self.col_widths[idx] = new_a;
        self.col_widths[next] = (pair_sum - new_a).max(min_w);
        self.normalize_widths();
        true
    }

    fn normalize_widths(&mut self) {
        let sum: f32 = self.col_widths.iter().sum();
        if sum > f32::EPSILON {
            for w in &mut self.col_widths {
                *w /= sum;
            }
        }
    }

    /// Flattens table content into tab-separated plain text lines.
    pub fn to_tsv(&self) -> String {
        self.rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(TableCell::plain_text)
                    .collect::<Vec<_>>()
                    .join("\t")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Builds a table from tab-separated lines (padded to the widest row).
    pub fn from_tsv(text: &str) -> Self {
        let parsed: Vec<Vec<TableCell>> = text
            .lines()
            .map(|line| line.split('\t').map(TableCell::from_text).collect())
            .collect();
        if parsed.is_empty() {
            return Self::new(2, 2);
        }
        let cols = parsed.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let mut rows = parsed;
        for row in &mut rows {
            while row.len() < cols {
                row.push(TableCell::default());
            }
        }
        Self {
            col_widths: vec![1.0 / cols as f32; cols],
            rows,
        }
    }
}

/// Classification of an attachment for the Attachments Browser and Smart Folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    Pdf,
    Video,
    Audio,
    Document,
    Other,
}

impl AttachmentKind {
    pub fn from_extension(ext: &str) -> Self {
        match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "svg" | "ico" | "tif" | "tiff" => {
                Self::Image
            }
            "pdf" => Self::Pdf,
            "mp4" | "mkv" | "mov" | "avi" | "webm" => Self::Video,
            "wav" | "mp3" | "m4a" | "ogg" | "flac" | "aac" | "opus" => Self::Audio,
            "txt" | "md" | "doc" | "docx" | "rtf" | "xls" | "xlsx" | "csv" | "ppt" | "pptx"
            | "json" | "xml" | "html" | "zip" => Self::Document,
            _ => Self::Other,
        }
    }
}

/// Inline preview size preference for image/PDF attachments.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentDisplaySize {
    #[default]
    Large,
    Small,
}

/// Metadata referencing a content-addressed file under `%APPDATA%\MakoShell\notes-attachments\`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentRef {
    pub id: AttachmentId,
    pub kind: AttachmentKind,
    pub display_name: String,
    /// Relative filename in the attachments folder (e.g. `<sha256>.png`).
    pub file_name: String,
    pub sha256: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_count: Option<u32>,
    #[serde(default)]
    pub inline_size: AttachmentDisplaySize,
}

/// Metadata for an inline audio recording block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioMeta {
    pub attachment_id: AttachmentId,
    pub file_name: String,
    pub title: String,
    pub duration_ms: u64,
    /// Downsampled amplitude peaks (`0..=255`) for zero-decode waveform rendering.
    #[serde(default)]
    pub peaks: Vec<u8>,
}

/// Cached metadata for a rich web link preview card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkCardMeta {
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// Payload of a single document block.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "block_type", rename_all = "snake_case")]
pub enum BlockKind {
    Text {
        #[serde(default)]
        kind: ParagraphKind,
        #[serde(default)]
        align: TextAlign,
        #[serde(default)]
        collapsed: bool,
        #[serde(default)]
        spans: Vec<Span>,
    },
    Divider,
    Table(TableData),
    Attachment(AttachmentRef),
    Drawing(DrawingData),
    Audio(AudioMeta),
    LinkCard(LinkCardMeta),
}

/// One top-level block inside a [`NoteDoc`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Block {
    pub id: BlockId,
    pub kind: BlockKind,
}

impl Block {
    pub fn text(id: BlockId, kind: ParagraphKind, text: impl Into<String>) -> Self {
        let text = text.into();
        let spans = if text.is_empty() {
            Vec::new()
        } else {
            vec![Span::plain(text)]
        };
        Self {
            id,
            kind: BlockKind::Text {
                kind,
                align: TextAlign::Left,
                collapsed: false,
                spans,
            },
        }
    }

    pub fn text_spans(id: BlockId, kind: ParagraphKind, spans: Vec<Span>) -> Self {
        Self {
            id,
            kind: BlockKind::Text {
                kind,
                align: TextAlign::Left,
                collapsed: false,
                spans,
            },
        }
    }

    pub fn plain_text(&self) -> String {
        match &self.kind {
            BlockKind::Text { spans, .. } => {
                let mut out = String::new();
                for s in spans {
                    out.push_str(&s.text);
                }
                out
            }
            BlockKind::Table(table) => table.to_tsv(),
            BlockKind::Attachment(att) => att.display_name.clone(),
            BlockKind::Audio(audio) => audio.title.clone(),
            BlockKind::LinkCard(card) => card.title.clone().unwrap_or_else(|| card.url.clone()),
            BlockKind::Divider | BlockKind::Drawing(_) => String::new(),
        }
    }

    pub fn paragraph_kind(&self) -> Option<ParagraphKind> {
        match &self.kind {
            BlockKind::Text { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    pub fn spans(&self) -> Option<&[Span]> {
        match &self.kind {
            BlockKind::Text { spans, .. } => Some(spans),
            _ => None,
        }
    }

    pub fn spans_mut(&mut self) -> Option<&mut Vec<Span>> {
        match &mut self.kind {
            BlockKind::Text { spans, .. } => Some(spans),
            _ => None,
        }
    }

    pub fn is_collapsed(&self) -> bool {
        matches!(self.kind, BlockKind::Text { collapsed: true, .. })
    }

    pub fn is_text(&self) -> bool {
        matches!(self.kind, BlockKind::Text { .. })
    }

    pub fn text_char_len(&self) -> usize {
        self.spans()
            .map_or(0, |spans| spans.iter().map(|s| s.text.chars().count()).sum())
    }
}

/// Structured content of a note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteDoc {
    pub blocks: Vec<Block>,
    pub next_block_id: BlockId,
}

impl Default for NoteDoc {
    fn default() -> Self {
        Self::new_empty(ParagraphKind::Title)
    }
}

impl NoteDoc {
    pub fn new_empty(first_style: ParagraphKind) -> Self {
        Self {
            blocks: vec![Block::text(1, first_style, "")],
            next_block_id: 2,
        }
    }

    pub fn alloc_block_id(&mut self) -> BlockId {
        let id = self.next_block_id.max(1);
        self.next_block_id = id + 1;
        id
    }

    pub fn ensure_non_empty(&mut self) {
        if self.blocks.is_empty() {
            let id = self.alloc_block_id();
            self.blocks.push(Block::text(id, ParagraphKind::Body, ""));
        }
    }

    pub fn plain_text(&self) -> String {
        self.blocks
            .iter()
            .filter_map(|b| {
                let s = b.plain_text();
                (!s.is_empty() || b.is_text()).then_some(s)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Derives the note title from the first non-empty text block (trimmed, capped at 120 chars).
    pub fn derived_title(&self) -> String {
        for block in &self.blocks {
            if let BlockKind::Text { spans, .. } = &block.kind {
                let line: String = spans.iter().map(|s| s.text.as_str()).collect();
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    return trimmed.chars().take(120).collect();
                }
            }
        }
        String::new()
    }

    /// Second-line preview snippet for the notes list.
    pub fn snippet(&self) -> String {
        let mut skipped_title = false;
        for block in &self.blocks {
            match &block.kind {
                BlockKind::Text { spans, .. } => {
                    let line: String = spans.iter().map(|s| s.text.as_str()).collect();
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    if !skipped_title {
                        skipped_title = true;
                        continue;
                    }
                    return trimmed.chars().take(140).collect();
                }
                BlockKind::Table(t) => {
                    if skipped_title {
                        let first = t
                            .rows
                            .first()
                            .and_then(|r| r.iter().find(|c| !c.plain_text().trim().is_empty()));
                        if let Some(cell) = first {
                            return cell.plain_text().trim().chars().take(140).collect();
                        }
                    }
                }
                BlockKind::Attachment(a) if skipped_title => {
                    return a.display_name.clone();
                }
                BlockKind::Audio(a) if skipped_title => {
                    return a.title.clone();
                }
                BlockKind::LinkCard(c) if skipped_title => {
                    return c.title.clone().unwrap_or_else(|| c.url.clone());
                }
                _ => {}
            }
        }
        String::new()
    }

    /// Extracts deduplicated lowercase `#tags` from every text block and table cell.
    pub fn extract_all_tags(&self) -> Vec<String> {
        let mut out = Vec::new();
        for block in &self.blocks {
            match &block.kind {
                BlockKind::Text { spans, .. } => {
                    let line: String = spans.iter().map(|s| s.text.as_str()).collect();
                    for tag in extract_tags(&line) {
                        if !out.contains(&tag) {
                            out.push(tag);
                        }
                    }
                }
                BlockKind::Table(table) => {
                    for row in &table.rows {
                        for cell in row {
                            for tag in extract_tags(&cell.plain_text()) {
                                if !out.contains(&tag) {
                                    out.push(tag);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn has_checklist(&self) -> bool {
        self.blocks.iter().any(|b| {
            matches!(
                b.kind,
                BlockKind::Text {
                    kind: ParagraphKind::Checklist { .. },
                    ..
                }
            )
        })
    }

    pub fn has_open_checklist(&self) -> bool {
        self.blocks.iter().any(|b| {
            matches!(
                b.kind,
                BlockKind::Text {
                    kind: ParagraphKind::Checklist { checked: false, .. },
                    ..
                }
            )
        })
    }

    pub fn has_attachment(&self, kind: Option<AttachmentKind>) -> bool {
        self.blocks.iter().any(|b| match &b.kind {
            BlockKind::Attachment(att) => kind.is_none_or(|k| att.kind == k),
            BlockKind::Audio(_) => kind.is_none_or(|k| k == AttachmentKind::Audio),
            _ => false,
        })
    }

    pub fn has_drawing(&self) -> bool {
        self.blocks
            .iter()
            .any(|b| matches!(&b.kind, BlockKind::Drawing(d) if !d.is_empty()))
    }

    pub fn has_audio(&self) -> bool {
        self.blocks
            .iter()
            .any(|b| matches!(&b.kind, BlockKind::Audio(_)))
    }

    pub fn has_links(&self) -> bool {
        self.blocks.iter().any(|b| match &b.kind {
            BlockKind::LinkCard(_) => true,
            BlockKind::Text { spans, .. } => spans.iter().any(|s| {
                s.style.link.is_some()
                    || !crate::links::detect_urls(&s.text).is_empty()
            }),
            _ => false,
        })
    }

    /// Returns the block indices visible when respecting collapsed Heading / Subheading sections.
    pub fn visible_block_indices(&self) -> Vec<usize> {
        let mut visible = Vec::with_capacity(self.blocks.len());
        let mut hidden_until_depth: Option<u8> = None;

        for (idx, block) in self.blocks.iter().enumerate() {
            let depth = block.paragraph_kind().and_then(ParagraphKind::section_depth);
            if let Some(limit) = hidden_until_depth {
                if let Some(d) = depth
                    && d <= limit
                {
                    hidden_until_depth = None;
                } else {
                    continue;
                }
            }
            visible.push(idx);
            if let BlockKind::Text {
                kind,
                collapsed: true,
                ..
            } = &block.kind
                && let Some(level) = kind.collapsible_level()
            {
                hidden_until_depth = Some(level);
            }
        }
        visible
    }

    /// Returns the range of child block indices belonging to the heading at `heading_idx`.
    pub fn section_child_range(&self, heading_idx: usize) -> Option<std::ops::Range<usize>> {
        let level = self
            .blocks
            .get(heading_idx)?
            .paragraph_kind()?
            .collapsible_level()?;
        let start = heading_idx + 1;
        let mut end = start;
        while end < self.blocks.len() {
            if let Some(d) = self.blocks[end]
                .paragraph_kind()
                .and_then(ParagraphKind::section_depth)
                && d <= level
            {
                break;
            }
            end += 1;
        }
        Some(start..end)
    }

    /// Collects all internal note-link targets referenced in this document.
    pub fn note_links(&self) -> Vec<NoteId> {
        let mut ids = Vec::new();
        for block in &self.blocks {
            if let BlockKind::Text { spans, .. } = &block.kind {
                for span in spans {
                    if let Some(LinkTarget::Note(id)) = span.style.link
                        && !ids.contains(&id)
                    {
                        ids.push(id);
                    }
                }
            }
        }
        ids
    }
}

/// Complete note entity.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    pub id: NoteId,
    /// `None` means the note lives in the default top-level local Notes bucket.
    pub folder_id: Option<FolderId>,
    pub title: String,
    pub doc: NoteDoc,
    pub created_at: i64,
    pub modified_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deleted_at: Option<i64>,
    pub pinned: bool,
    pub is_quick_note: bool,
    pub locked: bool,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_attachment: Option<AttachmentId>,
}

impl Note {
    pub fn new(
        id: NoteId,
        folder_id: Option<FolderId>,
        first_style: ParagraphKind,
        now_secs: i64,
    ) -> Self {
        Self {
            id,
            folder_id,
            title: String::new(),
            doc: NoteDoc::new_empty(first_style),
            created_at: now_secs,
            modified_at: now_secs,
            deleted_at: None,
            pinned: false,
            is_quick_note: false,
            locked: false,
            tags: Vec::new(),
            preview_attachment: None,
        }
    }

    pub fn is_deleted(&self) -> bool {
        self.deleted_at.is_some()
    }

    /// Recomputes `title`, `tags`, and `preview_attachment` from the document content.
    /// Does not modify locked notes (whose in-memory doc may be empty/scrubbed).
    pub fn sync_derived_metadata(&mut self) {
        if self.locked {
            return;
        }
        self.title = self.doc.derived_title();
        self.tags = self.doc.extract_all_tags();
        self.preview_attachment = self.doc.blocks.iter().find_map(|b| match &b.kind {
            BlockKind::Attachment(a) if matches!(a.kind, AttachmentKind::Image | AttachmentKind::Pdf) => {
                Some(a.id)
            }
            _ => None,
        });
    }

    /// Safe snippet for list/gallery views (never leaks content of locked notes).
    pub fn visible_snippet(&self) -> String {
        if self.locked {
            return String::new();
        }
        self.doc.snippet()
    }
}

/// User-created folder (supports arbitrary nesting via `parent_id`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Folder {
    pub id: FolderId,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<FolderId>,
    pub name: String,
    pub sort_order: i32,
    pub created_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sort_override: Option<SortOrder>,
}

/// Checks whether moving `folder_id` under `new_parent` would create a cycle.
pub fn can_reparent_folder(
    folders: &[Folder],
    folder_id: FolderId,
    new_parent: Option<FolderId>,
) -> bool {
    let Some(mut cursor) = new_parent else {
        return true;
    };
    let mut visited = Vec::with_capacity(folders.len());
    loop {
        if cursor == folder_id {
            return false;
        }
        if visited.contains(&cursor) {
            return false;
        }
        visited.push(cursor);
        match folders.iter().find(|f| f.id == cursor).and_then(|f| f.parent_id) {
            Some(parent) => cursor = parent,
            None => return true,
        }
    }
}

/// Built-in sidebar destinations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemView {
    AllNotes,
    QuickNotes,
    RecentlyDeleted,
    AllTags,
    AttachmentsBrowser,
}

/// Active selection in the Notes sidebar.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum SidebarSelection {
    System(SystemView),
    Folder(FolderId),
    SmartFolder(SmartFolderId),
    /// Multi-tag intersection filter (AND logic).
    Tags(Vec<String>),
}

impl Default for SidebarSelection {
    fn default() -> Self {
        Self::System(SystemView::AllNotes)
    }
}

/// Sort criterion for the notes list / gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortBy {
    #[default]
    DateEdited,
    DateCreated,
    Title,
}

/// Sort direction for the notes list / gallery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    #[default]
    Descending,
    Ascending,
}

/// Combined sorting and date-grouping configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct SortOrder {
    pub by: SortBy,
    pub direction: SortDirection,
    pub group_by_date: bool,
}

impl Default for SortOrder {
    fn default() -> Self {
        Self {
            by: SortBy::DateEdited,
            direction: SortDirection::Descending,
            group_by_date: true,
        }
    }
}

/// Notes pane visualization mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    List,
    Gallery,
}

/// Pure metadata for the user's Locked Notes master password vault.
/// Cryptographic derivation/verification happens strictly inside `platform-windows/src/notes/crypto.rs`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LockedMetadata {
    pub salt_b64: String,
    pub verifier_b64: String,
    pub hint: String,
    pub iterations: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_spans_combines_matching_styles_and_drops_empty() {
        let bold = TextStyle {
            bold: true,
            ..TextStyle::default()
        };
        let mut spans = vec![
            Span::plain("Hello "),
            Span::plain(""),
            Span::plain("world"),
            Span::styled("!", bold.clone()),
            Span::styled("!", bold),
        ];
        merge_adjacent_spans(&mut spans);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text, "Hello world");
        assert_eq!(spans[1].text, "!!");
    }

    #[test]
    fn collapsible_headings_hide_children_until_same_or_higher_heading() {
        let mut doc = NoteDoc::new_empty(ParagraphKind::Title);
        doc.blocks[0] = Block::text(1, ParagraphKind::Title, "Recipe");
        doc.blocks.push(Block {
            id: 2,
            kind: BlockKind::Text {
                kind: ParagraphKind::Heading,
                align: TextAlign::Left,
                collapsed: true,
                spans: vec![Span::plain("Directions")],
            },
        });
        doc.blocks.push(Block::text(3, ParagraphKind::Body, "Step 1"));
        doc.blocks
            .push(Block::text(4, ParagraphKind::Subheading, "Tips"));
        doc.blocks.push(Block::text(5, ParagraphKind::Body, "Tip 1"));
        doc.blocks
            .push(Block::text(6, ParagraphKind::Heading, "Notes"));
        doc.blocks.push(Block::text(7, ParagraphKind::Body, "Enjoy"));
        doc.next_block_id = 8;

        assert_eq!(doc.visible_block_indices(), vec![0, 1, 5, 6]);
        assert_eq!(doc.section_child_range(1), Some(2..5));
    }

    #[test]
    fn table_operations_add_remove_move_resize_and_round_trip_tsv() {
        let mut t = TableData::new(2, 2);
        t.rows[0][0] = TableCell::from_text("A");
        t.rows[0][1] = TableCell::from_text("B");
        t.rows[1][0] = TableCell::from_text("C");
        t.rows[1][1] = TableCell::from_text("D");

        t.add_row(1);
        assert_eq!(t.row_count(), 3);
        t.add_col(1);
        assert_eq!(t.col_count(), 3);
        assert!(t.remove_col(1));
        assert!(t.remove_row(1));
        assert!(t.move_row(0, 1));
        assert_eq!(t.rows[0][0].plain_text(), "C");
        assert!(t.move_col(0, 1));
        assert_eq!(t.rows[0][1].plain_text(), "C");
        assert!(t.resize_col(0, 0.1));
        let sum: f32 = t.col_widths.iter().sum();
        assert!((sum - 1.0).abs() < 1e-4);

        let tsv = t.to_tsv();
        let parsed = TableData::from_tsv(&tsv);
        assert_eq!(parsed.row_count(), 2);
        assert_eq!(parsed.rows[0][1].plain_text(), "C");
    }

    #[test]
    fn folder_cycle_detection_blocks_self_and_descendant_reparenting() {
        let folders = vec![
            Folder { id: 1, parent_id: None, name: "Root".into(), ..Default::default() },
            Folder { id: 2, parent_id: Some(1), name: "Child".into(), ..Default::default() },
            Folder { id: 3, parent_id: Some(2), name: "Leaf".into(), ..Default::default() },
        ];
        assert!(!can_reparent_folder(&folders, 1, Some(1)));
        assert!(!can_reparent_folder(&folders, 1, Some(2)));
        assert!(!can_reparent_folder(&folders, 1, Some(3)));
        assert!(can_reparent_folder(&folders, 3, Some(1)));
        assert!(can_reparent_folder(&folders, 2, None));
    }

    #[test]
    fn locked_note_does_not_leak_snippet_or_sync_body() {
        let mut note = Note::new(1, None, ParagraphKind::Title, 100);
        note.doc.blocks[0] = Block::text(1, ParagraphKind::Title, "Secrets");
        note.doc
            .blocks
            .push(Block::text(2, ParagraphKind::Body, "top secret #private"));
        note.sync_derived_metadata();
        assert_eq!(note.title, "Secrets");
        assert_eq!(note.visible_snippet(), "top secret #private");
        assert_eq!(note.tags, vec!["private"]);

        note.locked = true;
        assert_eq!(note.visible_snippet(), "");
        note.doc.blocks.clear();
        note.sync_derived_metadata();
        assert_eq!(note.title, "Secrets");
        assert_eq!(note.tags, vec!["private"]);
    }
}

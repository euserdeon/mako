//! Pure rich-block document editor state machine: selection, cursor motion, block/span
//! mutations, list/checklist continuation and auto-sorting, collapsible sections, and Undo/Redo.

use std::collections::VecDeque;

use shell_core::{next_cluster_char_offset, prev_cluster_char_offset};

use crate::drawing::DrawingData;
use crate::model::{
    Block, BlockKind, HighlightColor, LinkTarget, NoteDoc, ParagraphKind, Span, TableData,
    TextAlign, TextStyle, merge_adjacent_spans,
};

/// Maximum number of Undo snapshots retained per open note.
pub const MAX_UNDO_SNAPSHOTS: usize = 100;

/// Character-indexed position inside a [`NoteDoc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct DocPos {
    pub block_idx: usize,
    pub char_offset: usize,
}

impl DocPos {
    pub const fn new(block_idx: usize, char_offset: usize) -> Self {
        Self {
            block_idx,
            char_offset,
        }
    }
}

/// Active caret or range selection inside a [`NoteDoc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DocSelection {
    pub anchor: DocPos,
    pub cursor: DocPos,
}

impl DocSelection {
    pub const fn collapsed(pos: DocPos) -> Self {
        Self {
            anchor: pos,
            cursor: pos,
        }
    }

    pub fn is_collapsed(&self) -> bool {
        self.anchor == self.cursor
    }

    pub fn ordered(&self) -> (DocPos, DocPos) {
        if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        }
    }
}

/// Bounded snapshot-based Undo/Redo stack for a note document.
#[derive(Debug, Clone, Default)]
pub struct UndoStack {
    undo: VecDeque<(NoteDoc, DocSelection)>,
    redo: Vec<(NoteDoc, DocSelection)>,
}

impl UndoStack {
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }

    pub fn record(&mut self, doc: &NoteDoc, selection: DocSelection) {
        if self.undo.len() >= MAX_UNDO_SNAPSHOTS {
            self.undo.pop_front();
        }
        self.undo.push_back((doc.clone(), selection));
        self.redo.clear();
    }

    pub fn undo(
        &mut self,
        current_doc: &NoteDoc,
        current_sel: DocSelection,
    ) -> Option<(NoteDoc, DocSelection)> {
        let prev = self.undo.pop_back()?;
        self.redo.push((current_doc.clone(), current_sel));
        Some(prev)
    }

    pub fn redo(
        &mut self,
        current_doc: &NoteDoc,
        current_sel: DocSelection,
    ) -> Option<(NoteDoc, DocSelection)> {
        let next = self.redo.pop()?;
        if self.undo.len() >= MAX_UNDO_SNAPSHOTS {
            self.undo.pop_front();
        }
        self.undo.push_back((current_doc.clone(), current_sel));
        Some(next)
    }
}

/// Complete mutable editing session for a single note.
#[derive(Debug, Clone)]
pub struct EditorState {
    pub doc: NoteDoc,
    pub selection: DocSelection,
    pub undo: UndoStack,
    pub dirty: bool,
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new(NoteDoc::default())
    }
}

impl EditorState {
    pub fn new(mut doc: NoteDoc) -> Self {
        doc.ensure_non_empty();
        Self {
            doc,
            selection: DocSelection::collapsed(DocPos::new(0, 0)),
            undo: UndoStack::default(),
            dirty: false,
        }
    }

    pub fn set_doc(&mut self, mut doc: NoteDoc) {
        doc.ensure_non_empty();
        self.doc = doc;
        self.selection = DocSelection::collapsed(DocPos::new(0, 0));
        self.undo.clear();
        self.dirty = false;
    }

    pub fn clamp_selection(&mut self) {
        self.doc.ensure_non_empty();
        self.selection.anchor = self.clamp_pos(self.selection.anchor);
        self.selection.cursor = self.clamp_pos(self.selection.cursor);
    }

    fn clamp_pos(&self, pos: DocPos) -> DocPos {
        let block_idx = pos.block_idx.min(self.doc.blocks.len().saturating_sub(1));
        let max_char = self.doc.blocks[block_idx].text_char_len();
        DocPos::new(block_idx, pos.char_offset.min(max_char))
    }

    fn checkpoint(&mut self) {
        self.undo.record(&self.doc, self.selection);
    }

    pub fn undo(&mut self) -> bool {
        if let Some((doc, sel)) = self.undo.undo(&self.doc, self.selection) {
            self.doc = doc;
            self.selection = sel;
            self.clamp_selection();
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn redo(&mut self) -> bool {
        if let Some((doc, sel)) = self.undo.redo(&self.doc, self.selection) {
            self.doc = doc;
            self.selection = sel;
            self.clamp_selection();
            self.dirty = true;
            true
        } else {
            false
        }
    }

    pub fn select_all(&mut self) {
        self.doc.ensure_non_empty();
        let last_idx = self.doc.blocks.len() - 1;
        let last_len = self.doc.blocks[last_idx].text_char_len();
        self.selection = DocSelection {
            anchor: DocPos::new(0, 0),
            cursor: DocPos::new(last_idx, last_len),
        };
    }

    pub fn selected_text(&self) -> String {
        let (start, end) = self.selection.ordered();
        if start == end {
            return String::new();
        }
        if start.block_idx == end.block_idx {
            let text = self.doc.blocks[start.block_idx].plain_text();
            return slice_chars(&text, start.char_offset, end.char_offset).to_string();
        }
        let mut parts = Vec::new();
        for idx in start.block_idx..=end.block_idx {
            let Some(block) = self.doc.blocks.get(idx) else {
                break;
            };
            let text = block.plain_text();
            if idx == start.block_idx {
                parts.push(slice_chars(&text, start.char_offset, text.chars().count()).to_string());
            } else if idx == end.block_idx {
                parts.push(slice_chars(&text, 0, end.char_offset).to_string());
            } else {
                parts.push(text);
            }
        }
        parts.join("\n")
    }

    /// Inserts plain text at the caret (replacing any active selection).
    /// Handles embedded newlines via [`Self::insert_newline`].
    pub fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.clamp_selection();
        self.checkpoint();
        self.delete_selection_inner();

        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines = normalized.split('\n');
        if let Some(first) = lines.next() {
            self.insert_single_line(first);
        }
        for line in lines {
            self.insert_newline_inner();
            if !line.is_empty() {
                self.insert_single_line(line);
            }
        }
        self.dirty = true;
    }

    fn insert_single_line(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let pos = self.selection.cursor;
        if let Some(spans) = self.doc.blocks.get_mut(pos.block_idx).and_then(Block::spans_mut) {
            insert_into_spans(spans, pos.char_offset, text);
            let added = text.chars().count();
            self.selection = DocSelection::collapsed(DocPos::new(pos.block_idx, pos.char_offset + added));
        }
    }

    /// Splits the current text block, continuing lists/checklists or exiting empty list items.
    pub fn insert_newline(&mut self) {
        self.clamp_selection();
        self.checkpoint();
        self.delete_selection_inner();
        self.insert_newline_inner();
        self.dirty = true;
    }

    fn insert_newline_inner(&mut self) {
        let pos = self.selection.cursor;
        let Some(block) = self.doc.blocks.get_mut(pos.block_idx) else {
            return;
        };
        let BlockKind::Text { kind, align, spans, .. } = &mut block.kind else {
            let new_id = self.doc.alloc_block_id();
            let insert_at = pos.block_idx + 1;
            self.doc
                .blocks
                .insert(insert_at, Block::text(new_id, ParagraphKind::Body, ""));
            self.selection = DocSelection::collapsed(DocPos::new(insert_at, 0));
            return;
        };

        // Pressing Enter on an empty list/checklist item turns it back into Body (Apple Notes UX).
        let is_empty_line = spans.iter().all(|s| s.text.is_empty());
        if kind.is_list() && is_empty_line {
            *kind = ParagraphKind::Body;
            return;
        }

        let next_kind = match *kind {
            ParagraphKind::Title | ParagraphKind::Heading | ParagraphKind::Subheading => {
                ParagraphKind::Body
            }
            ParagraphKind::Checklist { indent, .. } => ParagraphKind::Checklist {
                indent,
                checked: false,
            },
            other => other,
        };
        let next_align = *align;
        let (left, right) = split_spans_at_char(spans, pos.char_offset);
        *spans = left;
        let new_id = self.doc.alloc_block_id();
        let new_block = Block {
            id: new_id,
            kind: BlockKind::Text {
                kind: next_kind,
                align: next_align,
                collapsed: false,
                spans: right,
            },
        };
        let insert_at = pos.block_idx + 1;
        self.doc.blocks.insert(insert_at, new_block);
        self.selection = DocSelection::collapsed(DocPos::new(insert_at, 0));
    }

    /// Deletes the active selection, or the character/block boundary before the caret.
    pub fn backspace(&mut self) -> bool {
        self.clamp_selection();
        if !self.selection.is_collapsed() {
            self.checkpoint();
            self.delete_selection_inner();
            self.dirty = true;
            return true;
        }
        let pos = self.selection.cursor;
        if pos.char_offset > 0 {
            self.checkpoint();
            let plain = self.doc.blocks[pos.block_idx].plain_text();
            let prev = prev_cluster_char_offset(&plain, pos.char_offset);
            if let Some(spans) = self.doc.blocks[pos.block_idx].spans_mut() {
                remove_char_range_from_spans(spans, prev, pos.char_offset);
            }
            self.selection = DocSelection::collapsed(DocPos::new(pos.block_idx, prev));
            self.dirty = true;
            return true;
        }

        // At start of a list/quote/heading block, Backspace downgrades it to Body first.
        let is_downgradeable = matches!(
            self.doc.blocks.get(pos.block_idx).map(|b| &b.kind),
            Some(BlockKind::Text { kind, .. }) if kind.is_list() || *kind == ParagraphKind::Quote
        );
        if is_downgradeable {
            self.checkpoint();
            if let Some(BlockKind::Text { kind, .. }) =
                self.doc.blocks.get_mut(pos.block_idx).map(|b| &mut b.kind)
            {
                *kind = ParagraphKind::Body;
            }
            self.dirty = true;
            return true;
        }

        if pos.block_idx == 0 {
            return false;
        }

        self.checkpoint();
        let prev_idx = pos.block_idx - 1;
        if self.doc.blocks[prev_idx].is_text() && self.doc.blocks[pos.block_idx].is_text() {
            let prev_len = self.doc.blocks[prev_idx].text_char_len();
            let removed = self.doc.blocks.remove(pos.block_idx);
            if let (Some(dst), Some(src)) = (self.doc.blocks[prev_idx].spans_mut(), removed.spans()) {
                dst.extend(src.iter().cloned());
                merge_adjacent_spans(dst);
            }
            self.selection = DocSelection::collapsed(DocPos::new(prev_idx, prev_len));
        } else {
            // Remove non-text block (divider/table/attachment) directly above the caret.
            self.doc.blocks.remove(prev_idx);
            self.selection = DocSelection::collapsed(DocPos::new(prev_idx, 0));
        }
        self.doc.ensure_non_empty();
        self.dirty = true;
        true
    }

    /// Deletes the active selection, or the character/block boundary after the caret.
    pub fn delete_forward(&mut self) -> bool {
        self.clamp_selection();
        if !self.selection.is_collapsed() {
            self.checkpoint();
            self.delete_selection_inner();
            self.dirty = true;
            return true;
        }
        let pos = self.selection.cursor;
        let len = self.doc.blocks[pos.block_idx].text_char_len();
        if pos.char_offset < len {
            self.checkpoint();
            let plain = self.doc.blocks[pos.block_idx].plain_text();
            let next = next_cluster_char_offset(&plain, pos.char_offset);
            if let Some(spans) = self.doc.blocks[pos.block_idx].spans_mut() {
                remove_char_range_from_spans(spans, pos.char_offset, next);
            }
            self.dirty = true;
            return true;
        }
        if pos.block_idx + 1 >= self.doc.blocks.len() {
            return false;
        }
        self.checkpoint();
        if self.doc.blocks[pos.block_idx].is_text() && self.doc.blocks[pos.block_idx + 1].is_text() {
            let next = self.doc.blocks.remove(pos.block_idx + 1);
            if let (Some(dst), Some(src)) = (self.doc.blocks[pos.block_idx].spans_mut(), next.spans()) {
                dst.extend(src.iter().cloned());
                merge_adjacent_spans(dst);
            }
        } else {
            self.doc.blocks.remove(pos.block_idx + 1);
        }
        self.dirty = true;
        true
    }

    /// Moves the caret left by one visual cluster (keeping multi-codepoint emojis intact).
    pub fn move_cursor_left(&mut self, extend: bool) {
        self.clamp_selection();
        let pos = self.selection.cursor;
        let next = if pos.char_offset > 0 {
            let plain = self.doc.blocks[pos.block_idx].plain_text();
            DocPos::new(pos.block_idx, prev_cluster_char_offset(&plain, pos.char_offset))
        } else if pos.block_idx > 0 {
            let prev = pos.block_idx - 1;
            DocPos::new(prev, self.doc.blocks[prev].text_char_len())
        } else {
            pos
        };
        self.selection = if extend {
            DocSelection {
                anchor: self.selection.anchor,
                cursor: next,
            }
        } else {
            DocSelection::collapsed(next)
        };
    }

    /// Moves the caret right by one visual cluster (keeping multi-codepoint emojis intact).
    pub fn move_cursor_right(&mut self, extend: bool) {
        self.clamp_selection();
        let pos = self.selection.cursor;
        let len = self.doc.blocks[pos.block_idx].text_char_len();
        let next = if pos.char_offset < len {
            let plain = self.doc.blocks[pos.block_idx].plain_text();
            DocPos::new(pos.block_idx, next_cluster_char_offset(&plain, pos.char_offset))
        } else if pos.block_idx + 1 < self.doc.blocks.len() {
            DocPos::new(pos.block_idx + 1, 0)
        } else {
            pos
        };
        self.selection = if extend {
            DocSelection {
                anchor: self.selection.anchor,
                cursor: next,
            }
        } else {
            DocSelection::collapsed(next)
        };
    }

    fn delete_selection_inner(&mut self) {
        let (start, end) = self.selection.ordered();
        if start == end {
            return;
        }
        if start.block_idx == end.block_idx {
            if let Some(spans) = self.doc.blocks[start.block_idx].spans_mut() {
                remove_char_range_from_spans(spans, start.char_offset, end.char_offset);
            }
            self.selection = DocSelection::collapsed(start);
            return;
        }

        // Trim tail of start block and head of end block, drop intermediate blocks, merge.
        let mut tail_spans = Vec::new();
        if let Some(spans) = self.doc.blocks.get(end.block_idx).and_then(Block::spans) {
            let (_, right) = split_spans_at_char(spans, end.char_offset);
            tail_spans = right;
        }
        if let Some(spans) = self.doc.blocks[start.block_idx].spans_mut() {
            let (left, _) = split_spans_at_char(spans, start.char_offset);
            *spans = left;
            spans.extend(tail_spans);
            merge_adjacent_spans(spans);
        }
        let drain_end = (end.block_idx + 1).min(self.doc.blocks.len());
        if start.block_idx + 1 < drain_end {
            self.doc.blocks.drain((start.block_idx + 1)..drain_end);
        }
        self.doc.ensure_non_empty();
        self.selection = DocSelection::collapsed(start);
    }

    /// Applies an inline style transform across the active selection.
    pub fn apply_inline_style(&mut self, mut update: impl FnMut(&mut TextStyle)) -> bool {
        self.clamp_selection();
        let (start, end) = self.selection.ordered();
        if start == end {
            return false;
        }
        self.checkpoint();
        for idx in start.block_idx..=end.block_idx {
            let Some(spans) = self.doc.blocks.get_mut(idx).and_then(Block::spans_mut) else {
                continue;
            };
            let len = spans.iter().map(|s| s.text.chars().count()).sum::<usize>();
            let from = if idx == start.block_idx { start.char_offset } else { 0 };
            let to = if idx == end.block_idx { end.char_offset } else { len };
            if to > from {
                style_span_range(spans, from, to, &mut update);
            }
        }
        self.dirty = true;
        true
    }

    pub fn toggle_bold(&mut self) -> bool {
        let on = !self.selection_all_have(|s| s.bold);
        self.apply_inline_style(|s| s.bold = on)
    }

    pub fn toggle_italic(&mut self) -> bool {
        let on = !self.selection_all_have(|s| s.italic);
        self.apply_inline_style(|s| s.italic = on)
    }

    pub fn toggle_underline(&mut self) -> bool {
        let on = !self.selection_all_have(|s| s.underline);
        self.apply_inline_style(|s| s.underline = on)
    }

    pub fn toggle_strikethrough(&mut self) -> bool {
        let on = !self.selection_all_have(|s| s.strikethrough);
        self.apply_inline_style(|s| s.strikethrough = on)
    }

    pub fn toggle_mono(&mut self) -> bool {
        let on = !self.selection_all_have(|s| s.mono);
        self.apply_inline_style(|s| s.mono = on)
    }

    pub fn set_highlight(&mut self, color: Option<HighlightColor>) -> bool {
        self.apply_inline_style(|s| s.highlight = color)
    }

    pub fn set_link(&mut self, link: Option<LinkTarget>) -> bool {
        self.apply_inline_style(|s| s.link = link.clone())
    }

    fn selection_all_have(&self, pred: impl Fn(&TextStyle) -> bool) -> bool {
        let (start, end) = self.selection.ordered();
        if start == end {
            return false;
        }
        let mut saw_any = false;
        for idx in start.block_idx..=end.block_idx {
            let Some(spans) = self.doc.blocks.get(idx).and_then(Block::spans) else {
                continue;
            };
            let len = spans.iter().map(|s| s.text.chars().count()).sum::<usize>();
            let from = if idx == start.block_idx { start.char_offset } else { 0 };
            let to = if idx == end.block_idx { end.char_offset } else { len };
            let mut offset = 0usize;
            for span in spans {
                let s_len = span.text.chars().count();
                let s_end = offset + s_len;
                if s_end > from && offset < to && !span.text.is_empty() {
                    saw_any = true;
                    if !pred(&span.style) {
                        return false;
                    }
                }
                offset = s_end;
            }
        }
        saw_any
    }

    pub fn set_paragraph_kind(&mut self, new_kind: ParagraphKind) -> bool {
        self.clamp_selection();
        let (start, end) = self.selection.ordered();
        self.checkpoint();
        let mut changed = false;
        for idx in start.block_idx..=end.block_idx {
            if let Some(BlockKind::Text { kind, collapsed, .. }) =
                self.doc.blocks.get_mut(idx).map(|b| &mut b.kind)
                && *kind != new_kind
            {
                *kind = new_kind;
                if new_kind.collapsible_level().is_none() {
                    *collapsed = false;
                }
                changed = true;
            }
        }
        if changed {
            self.dirty = true;
        }
        changed
    }

    pub fn set_align(&mut self, new_align: TextAlign) -> bool {
        self.clamp_selection();
        let (start, end) = self.selection.ordered();
        self.checkpoint();
        let mut changed = false;
        for idx in start.block_idx..=end.block_idx {
            if let Some(BlockKind::Text { align, .. }) =
                self.doc.blocks.get_mut(idx).map(|b| &mut b.kind)
                && *align != new_align
            {
                *align = new_align;
                changed = true;
            }
        }
        if changed {
            self.dirty = true;
        }
        changed
    }

    pub fn indent_blocks(&mut self, delta: i8) -> bool {
        self.clamp_selection();
        let (start, end) = self.selection.ordered();
        self.checkpoint();
        let mut changed = false;
        for idx in start.block_idx..=end.block_idx {
            if let Some(BlockKind::Text { kind, .. }) =
                self.doc.blocks.get_mut(idx).map(|b| &mut b.kind)
                && kind.is_list()
            {
                let cur = kind.indent() as i8;
                let next = (cur + delta).clamp(0, 6) as u8;
                if next != kind.indent() {
                    *kind = kind.with_indent(next);
                    changed = true;
                }
            }
        }
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Toggles a checklist item's checked state. When `auto_sort` is `true`, moves completed
    /// items in that contiguous checklist run to the bottom while preserving relative order.
    pub fn toggle_checklist_item(&mut self, block_idx: usize, auto_sort: bool) -> bool {
        let Some(BlockKind::Text { kind, .. }) = self.doc.blocks.get(block_idx).map(|b| &b.kind) else {
            return false;
        };
        let ParagraphKind::Checklist { indent, checked } = *kind else {
            return false;
        };
        self.checkpoint();
        if let BlockKind::Text { kind, .. } = &mut self.doc.blocks[block_idx].kind {
            *kind = ParagraphKind::Checklist {
                indent,
                checked: !checked,
            };
        }
        if auto_sort {
            self.sort_checklist_run_containing(block_idx);
        }
        self.dirty = true;
        true
    }

    fn sort_checklist_run_containing(&mut self, block_idx: usize) {
        let mut start = block_idx;
        while start > 0 && self.doc.blocks[start - 1].paragraph_kind().is_some_and(ParagraphKind::is_checklist) {
            start -= 1;
        }
        let mut end = block_idx + 1;
        while end < self.doc.blocks.len()
            && self.doc.blocks[end].paragraph_kind().is_some_and(ParagraphKind::is_checklist)
        {
            end += 1;
        }
        let slice = &mut self.doc.blocks[start..end];
        slice.sort_by_key(|b| b.paragraph_kind().is_some_and(ParagraphKind::is_checked));
    }

    /// Toggles collapse on a Heading / Subheading block.
    pub fn toggle_section_collapsed(&mut self, block_idx: usize) -> bool {
        let Some(BlockKind::Text { kind, collapsed, .. }) =
            self.doc.blocks.get_mut(block_idx).map(|b| &mut b.kind)
        else {
            return false;
        };
        if kind.collapsible_level().is_none() {
            return false;
        }
        *collapsed = !*collapsed;
        self.dirty = true;
        true
    }

    pub fn insert_divider(&mut self) {
        self.clamp_selection();
        self.checkpoint();
        let insert_at = (self.selection.cursor.block_idx + 1).min(self.doc.blocks.len());
        let div_id = self.doc.alloc_block_id();
        let body_id = self.doc.alloc_block_id();
        self.doc.blocks.insert(
            insert_at,
            Block {
                id: div_id,
                kind: BlockKind::Divider,
            },
        );
        self.doc
            .blocks
            .insert(insert_at + 1, Block::text(body_id, ParagraphKind::Body, ""));
        self.selection = DocSelection::collapsed(DocPos::new(insert_at + 1, 0));
        self.dirty = true;
    }

    pub fn insert_table(&mut self, rows: usize, cols: usize) {
        self.clamp_selection();
        self.checkpoint();
        let insert_at = (self.selection.cursor.block_idx + 1).min(self.doc.blocks.len());
        let table_id = self.doc.alloc_block_id();
        let body_id = self.doc.alloc_block_id();
        self.doc.blocks.insert(
            insert_at,
            Block {
                id: table_id,
                kind: BlockKind::Table(TableData::new(rows, cols)),
            },
        );
        self.doc
            .blocks
            .insert(insert_at + 1, Block::text(body_id, ParagraphKind::Body, ""));
        self.selection = DocSelection::collapsed(DocPos::new(insert_at + 1, 0));
        self.dirty = true;
    }

    pub fn insert_drawing(&mut self, width: f32, height: f32) {
        self.clamp_selection();
        self.checkpoint();
        let insert_at = (self.selection.cursor.block_idx + 1).min(self.doc.blocks.len());
        let draw_id = self.doc.alloc_block_id();
        let body_id = self.doc.alloc_block_id();
        self.doc.blocks.insert(
            insert_at,
            Block {
                id: draw_id,
                kind: BlockKind::Drawing(DrawingData::new(width, height)),
            },
        );
        self.doc
            .blocks
            .insert(insert_at + 1, Block::text(body_id, ParagraphKind::Body, ""));
        self.selection = DocSelection::collapsed(DocPos::new(insert_at + 1, 0));
        self.dirty = true;
    }

    pub fn insert_attachment(&mut self, att: crate::model::AttachmentRef) {
        self.clamp_selection();
        self.checkpoint();
        let insert_at = (self.selection.cursor.block_idx + 1).min(self.doc.blocks.len());
        let att_id = self.doc.alloc_block_id();
        let body_id = self.doc.alloc_block_id();
        self.doc.blocks.insert(
            insert_at,
            Block {
                id: att_id,
                kind: BlockKind::Attachment(att),
            },
        );
        self.doc
            .blocks
            .insert(insert_at + 1, Block::text(body_id, ParagraphKind::Body, ""));
        self.selection = DocSelection::collapsed(DocPos::new(insert_at + 1, 0));
        self.dirty = true;
    }

    pub fn insert_audio(&mut self, audio: crate::model::AudioMeta) {
        self.clamp_selection();
        self.checkpoint();
        let insert_at = (self.selection.cursor.block_idx + 1).min(self.doc.blocks.len());
        let aud_id = self.doc.alloc_block_id();
        let body_id = self.doc.alloc_block_id();
        self.doc.blocks.insert(
            insert_at,
            Block {
                id: aud_id,
                kind: BlockKind::Audio(audio),
            },
        );
        self.doc
            .blocks
            .insert(insert_at + 1, Block::text(body_id, ParagraphKind::Body, ""));
        self.selection = DocSelection::collapsed(DocPos::new(insert_at + 1, 0));
        self.dirty = true;
    }

    pub fn insert_link_card(&mut self, card: crate::model::LinkCardMeta) {
        self.clamp_selection();
        self.checkpoint();
        let insert_at = (self.selection.cursor.block_idx + 1).min(self.doc.blocks.len());
        let card_id = self.doc.alloc_block_id();
        let body_id = self.doc.alloc_block_id();
        self.doc.blocks.insert(
            insert_at,
            Block {
                id: card_id,
                kind: BlockKind::LinkCard(card),
            },
        );
        self.doc
            .blocks
            .insert(insert_at + 1, Block::text(body_id, ParagraphKind::Body, ""));
        self.selection = DocSelection::collapsed(DocPos::new(insert_at + 1, 0));
        self.dirty = true;
    }

    pub fn toggle_attachment_display_size(&mut self, block_idx: usize) -> bool {
        let is_att = matches!(
            self.doc.blocks.get(block_idx).map(|b| &b.kind),
            Some(BlockKind::Attachment(_))
        );
        if !is_att {
            return false;
        }
        self.checkpoint();
        if let Some(BlockKind::Attachment(att)) =
            self.doc.blocks.get_mut(block_idx).map(|b| &mut b.kind)
        {
            att.inline_size = match att.inline_size {
                crate::model::AttachmentDisplaySize::Large => {
                    crate::model::AttachmentDisplaySize::Small
                }
                crate::model::AttachmentDisplaySize::Small => {
                    crate::model::AttachmentDisplaySize::Large
                }
            };
        }
        self.dirty = true;
        true
    }

    /// Replaces the text of a single table cell (with Undo snapshot).
    pub fn table_set_cell(
        &mut self,
        block_idx: usize,
        row: usize,
        col: usize,
        text: &str,
    ) -> bool {
        let Some(BlockKind::Table(table)) = self.doc.blocks.get(block_idx).map(|b| &b.kind) else {
            return false;
        };
        if row >= table.rows.len() || col >= table.rows[row].len() {
            return false;
        }
        self.checkpoint();
        if let Some(BlockKind::Table(table)) = self.doc.blocks.get_mut(block_idx).map(|b| &mut b.kind)
        {
            table.rows[row][col] = crate::model::TableCell::from_text(text);
        }
        self.dirty = true;
        true
    }

    /// Mutates a table block structurally (add/remove row/col, resize column).
    pub fn table_mutate(
        &mut self,
        block_idx: usize,
        op: impl FnOnce(&mut TableData) -> bool,
    ) -> bool {
        if !matches!(
            self.doc.blocks.get(block_idx).map(|b| &b.kind),
            Some(BlockKind::Table(_))
        ) {
            return false;
        }
        self.checkpoint();
        let changed = match self.doc.blocks.get_mut(block_idx).map(|b| &mut b.kind) {
            Some(BlockKind::Table(table)) => op(table),
            _ => false,
        };
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Converts a table block back into plain `Body` text paragraphs (TSV lines).
    pub fn convert_table_to_text(&mut self, block_idx: usize) -> bool {
        let Some(BlockKind::Table(table)) = self.doc.blocks.get(block_idx).map(|b| &b.kind) else {
            return false;
        };
        let tsv = table.to_tsv();
        self.checkpoint();
        self.doc.blocks.remove(block_idx);
        let lines: Vec<&str> = tsv.lines().collect();
        if lines.is_empty() {
            let id = self.doc.alloc_block_id();
            self.doc
                .blocks
                .insert(block_idx, Block::text(id, ParagraphKind::Body, ""));
        } else {
            for (i, line) in lines.into_iter().enumerate() {
                let id = self.doc.alloc_block_id();
                self.doc
                    .blocks
                    .insert(block_idx + i, Block::text(id, ParagraphKind::Body, line));
            }
        }
        self.selection = DocSelection::collapsed(DocPos::new(block_idx, 0));
        self.dirty = true;
        true
    }

    /// Converts the active multi-line selection (or current block) into a table using TSV rules.
    pub fn convert_selection_to_table(&mut self) -> bool {
        let raw = if !self.selection.is_collapsed() {
            self.selected_text()
        } else {
            self.doc
                .blocks
                .get(self.selection.cursor.block_idx)
                .map_or_else(String::new, Block::plain_text)
        };
        if raw.trim().is_empty() {
            return false;
        }
        self.checkpoint();
        let insert_at = self.selection.ordered().0.block_idx;
        let table = TableData::from_tsv(&raw);
        if !self.selection.is_collapsed() {
            self.delete_selection_inner();
        }
        let table_id = self.doc.alloc_block_id();
        self.doc.blocks.insert(
            insert_at.min(self.doc.blocks.len()),
            Block {
                id: table_id,
                kind: BlockKind::Table(table),
            },
        );
        self.dirty = true;
        true
    }

    /// Returns the paragraph style of the block containing the caret.
    pub fn active_block_kind(&self) -> ParagraphKind {
        self.doc
            .blocks
            .get(self.selection.cursor.block_idx)
            .and_then(Block::paragraph_kind)
            .unwrap_or(ParagraphKind::Body)
    }

    /// Returns the horizontal alignment of the block containing the caret.
    pub fn active_block_align(&self) -> TextAlign {
        match self.doc.blocks.get(self.selection.cursor.block_idx).map(|b| &b.kind) {
            Some(BlockKind::Text { align, .. }) => *align,
            _ => TextAlign::Left,
        }
    }

    /// Returns the inline style at the caret / start of the active selection.
    pub fn active_inline_style(&self) -> TextStyle {
        let (start, end) = self.selection.ordered();
        let Some(spans) = self.doc.blocks.get(start.block_idx).and_then(Block::spans) else {
            return TextStyle::default();
        };
        if start != end {
            return TextStyle {
                bold: self.selection_all_have(|s| s.bold),
                italic: self.selection_all_have(|s| s.italic),
                underline: self.selection_all_have(|s| s.underline),
                strikethrough: self.selection_all_have(|s| s.strikethrough),
                mono: self.selection_all_have(|s| s.mono),
                highlight: spans.iter().find_map(|s| s.style.highlight),
                link: spans.iter().find_map(|s| s.style.link.clone()),
            };
        }
        let target = start.char_offset.saturating_sub(1);
        let mut offset = 0usize;
        for span in spans {
            let len = span.text.chars().count();
            if offset + len > target || (len == 0 && offset == target) {
                return span.style.clone();
            }
            offset += len;
        }
        TextStyle::default()
    }

    /// Moves the active block up (`delta < 0`) or down (`delta > 0`), keeping the caret on it.
    pub fn move_block(&mut self, delta: i8) -> bool {
        self.clamp_selection();
        let idx = self.selection.cursor.block_idx;
        let target = if delta < 0 {
            if idx == 0 {
                return false;
            }
            idx - 1
        } else if delta > 0 {
            if idx + 1 >= self.doc.blocks.len() {
                return false;
            }
            idx + 1
        } else {
            return false;
        };
        self.checkpoint();
        self.doc.blocks.swap(idx, target);
        self.selection = DocSelection::collapsed(DocPos::new(target, self.selection.cursor.char_offset));
        self.dirty = true;
        true
    }

    /// Replaces `[start_char, end_char)` in `block_idx` with a linked span (e.g. `>>` autocomplete).
    pub fn replace_char_range_with_link(
        &mut self,
        block_idx: usize,
        start_char: usize,
        end_char: usize,
        display_text: &str,
        target: LinkTarget,
    ) -> bool {
        if block_idx >= self.doc.blocks.len() || !self.doc.blocks[block_idx].is_text() {
            return false;
        }
        self.checkpoint();
        if let Some(spans) = self.doc.blocks[block_idx].spans_mut() {
            let (mut left, _) = split_spans_at_char(spans, start_char);
            let (_, right) = split_spans_at_char(spans, end_char.max(start_char));
            let style = TextStyle {
                link: Some(target),
                ..Default::default()
            };
            left.push(Span::styled(display_text, style));
            left.push(Span::plain(" "));
            left.extend(right);
            merge_adjacent_spans(&mut left);
            *spans = left;
        }
        let next_col = start_char + display_text.chars().count() + 1;
        self.selection = DocSelection::collapsed(DocPos::new(block_idx, next_col));
        self.dirty = true;
        true
    }

    /// Replaces a single `[start, end)` match range with `replacement` (preserving undo).
    pub fn replace_match(&mut self, start: DocPos, end: DocPos, replacement: &str) -> bool {
        if start == end || start.block_idx != end.block_idx {
            return false;
        }
        self.selection = DocSelection {
            anchor: start,
            cursor: end,
        };
        self.checkpoint();
        self.delete_selection_inner();
        self.insert_single_line(replacement);
        self.dirty = true;
        true
    }

    /// Replaces all case-insensitive occurrences of `query` across text blocks.
    /// Returns the number of replacements performed.
    pub fn replace_all_matches(&mut self, query: &str, replacement: &str) -> usize {
        let matches = find_in_doc(&self.doc, query);
        if matches.is_empty() {
            return 0;
        }
        self.checkpoint();
        let count = matches.len();
        // Apply from end to start so earlier character offsets remain valid.
        for (start, end) in matches.into_iter().rev() {
            if let Some(spans) = self.doc.blocks.get_mut(start.block_idx).and_then(Block::spans_mut)
            {
                remove_char_range_from_spans(spans, start.char_offset, end.char_offset);
                if !replacement.is_empty() {
                    insert_into_spans(spans, start.char_offset, replacement);
                }
            }
        }
        self.clamp_selection();
        self.dirty = true;
        count
    }
}

/// Finds all case-insensitive matches of `query` inside text blocks of `doc`.
pub fn find_in_doc(doc: &NoteDoc, query: &str) -> Vec<(DocPos, DocPos)> {
    let q_chars: Vec<char> = query.to_lowercase().chars().collect();
    if q_chars.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for (block_idx, block) in doc.blocks.iter().enumerate() {
        if !block.is_text() {
            continue;
        }
        let plain = block.plain_text();
        let hay: Vec<char> = plain.to_lowercase().chars().collect();
        if hay.len() < q_chars.len() {
            continue;
        }
        let mut i = 0usize;
        while i + q_chars.len() <= hay.len() {
            if hay[i..i + q_chars.len()] == q_chars[..] {
                matches.push((
                    DocPos::new(block_idx, i),
                    DocPos::new(block_idx, i + q_chars.len()),
                ));
                i += q_chars.len();
            } else {
                i += 1;
            }
        }
    }
    matches
}

fn char_to_byte(text: &str, char_idx: usize) -> usize {
    text.char_indices()
        .nth(char_idx)
        .map_or(text.len(), |(b, _)| b)
}

fn slice_chars(text: &str, start: usize, end: usize) -> &str {
    let b0 = char_to_byte(text, start);
    let b1 = char_to_byte(text, end.max(start));
    &text[b0..b1]
}

fn insert_into_spans(spans: &mut Vec<Span>, char_offset: usize, text: &str) {
    if spans.is_empty() {
        spans.push(Span::plain(text));
        return;
    }
    let mut seen = 0usize;
    for span in spans.iter_mut() {
        let len = span.text.chars().count();
        if char_offset <= seen + len {
            let local = char_to_byte(&span.text, char_offset - seen);
            span.text.insert_str(local, text);
            return;
        }
        seen += len;
    }
    if let Some(last) = spans.last_mut() {
        last.text.push_str(text);
    }
}

fn split_spans_at_char(spans: &[Span], char_offset: usize) -> (Vec<Span>, Vec<Span>) {
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut seen = 0usize;
    for span in spans {
        let len = span.text.chars().count();
        let end = seen + len;
        if end <= char_offset {
            left.push(span.clone());
        } else if seen >= char_offset {
            right.push(span.clone());
        } else {
            let split_byte = char_to_byte(&span.text, char_offset - seen);
            let l = &span.text[..split_byte];
            let r = &span.text[split_byte..];
            if !l.is_empty() {
                left.push(Span::styled(l, span.style.clone()));
            }
            if !r.is_empty() {
                right.push(Span::styled(r, span.style.clone()));
            }
        }
        seen = end;
    }
    merge_adjacent_spans(&mut left);
    merge_adjacent_spans(&mut right);
    (left, right)
}

fn remove_char_range_from_spans(spans: &mut Vec<Span>, from: usize, to: usize) {
    if to <= from {
        return;
    }
    let (mut left, _) = split_spans_at_char(spans, from);
    let (_, right) = split_spans_at_char(spans, to);
    left.extend(right);
    merge_adjacent_spans(&mut left);
    *spans = left;
}

fn style_span_range(
    spans: &mut Vec<Span>,
    from: usize,
    to: usize,
    update: &mut impl FnMut(&mut TextStyle),
) {
    let (mut left, rest) = split_spans_at_char(spans, from);
    let (mut mid, right) = split_spans_at_char(&rest, to - from);
    for span in &mut mid {
        update(&mut span.style);
    }
    left.extend(mid);
    left.extend(right);
    merge_adjacent_spans(&mut left);
    *spans = left;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_newline_backspace_and_undo_redo_work() {
        let mut ed = EditorState::new(NoteDoc::new_empty(ParagraphKind::Title));
        ed.insert_text("Hello\nWorld");
        assert_eq!(ed.doc.blocks.len(), 2);
        assert_eq!(ed.doc.blocks[0].paragraph_kind(), Some(ParagraphKind::Title));
        assert_eq!(ed.doc.blocks[1].paragraph_kind(), Some(ParagraphKind::Body));
        assert_eq!(ed.doc.plain_text(), "Hello\nWorld");

        assert!(ed.undo());
        assert_eq!(ed.doc.plain_text(), "");
        assert!(ed.redo());
        assert_eq!(ed.doc.plain_text(), "Hello\nWorld");

        ed.selection = DocSelection::collapsed(DocPos::new(1, 0));
        assert!(ed.backspace());
        assert_eq!(ed.doc.blocks.len(), 1);
        assert_eq!(ed.doc.plain_text(), "HelloWorld");
    }

    #[test]
    fn checklist_continues_exits_and_auto_sorts_completed() {
        let mut ed = EditorState::new(NoteDoc::new_empty(ParagraphKind::Body));
        ed.set_paragraph_kind(ParagraphKind::Checklist {
            indent: 0,
            checked: false,
        });
        ed.insert_text("Milk\nEggs\nBread");
        assert_eq!(ed.doc.blocks.len(), 3);
        assert!(ed.toggle_checklist_item(0, true));
        assert_eq!(ed.doc.blocks[0].plain_text(), "Eggs");
        assert_eq!(ed.doc.blocks[1].plain_text(), "Bread");
        assert_eq!(ed.doc.blocks[2].plain_text(), "Milk");
        assert!(ed.doc.blocks[2].paragraph_kind().unwrap().is_checked());

        // Enter on empty checklist line reverts to Body.
        ed.selection = DocSelection::collapsed(DocPos::new(2, 5));
        ed.insert_newline();
        ed.insert_newline();
        assert_eq!(ed.doc.blocks[3].paragraph_kind(), Some(ParagraphKind::Body));
    }

    #[test]
    fn inline_styles_and_highlights_split_and_merge_spans() {
        let mut ed = EditorState::new(NoteDoc::new_empty(ParagraphKind::Body));
        ed.insert_text("Strawberry salad");
        ed.selection = DocSelection {
            anchor: DocPos::new(0, 0),
            cursor: DocPos::new(0, 10),
        };
        assert!(ed.toggle_bold());
        assert!(ed.set_highlight(Some(HighlightColor::Yellow)));
        let spans = ed.doc.blocks[0].spans().unwrap();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].text, "Strawberry");
        assert!(spans[0].style.bold);
        assert_eq!(spans[0].style.highlight, Some(HighlightColor::Yellow));
        assert_eq!(spans[1].text, " salad");
        assert!(!spans[1].style.bold);

        // Toggle bold off again.
        assert!(ed.toggle_bold());
        assert!(!ed.doc.blocks[0].spans().unwrap()[0].style.bold);
    }

    #[test]
    fn insert_divider_table_and_drawing_append_trailing_body_block() {
        let mut ed = EditorState::new(NoteDoc::new_empty(ParagraphKind::Title));
        ed.insert_text("Top");
        ed.insert_divider();
        ed.insert_table(2, 3);
        ed.insert_drawing(400.0, 200.0);
        // Each non-text insertion adds a trailing editable Body block and places the caret in it.
        assert_eq!(ed.doc.blocks.len(), 7);
        assert!(matches!(ed.doc.blocks[1].kind, BlockKind::Divider));
        assert!(ed.doc.blocks[2].is_text());
        assert!(matches!(ed.doc.blocks[3].kind, BlockKind::Table(_)));
        assert!(ed.doc.blocks[4].is_text());
        assert!(matches!(ed.doc.blocks[5].kind, BlockKind::Drawing(_)));
        assert!(ed.doc.blocks[6].is_text());
    }

    #[test]
    fn move_block_find_replace_and_link_insertion_work() {
        let mut ed = EditorState::new(NoteDoc::new_empty(ParagraphKind::Body));
        ed.insert_text("Alpha beta\nBeta gamma >>rec");
        assert!(ed.move_block(-1));
        assert_eq!(ed.doc.blocks[0].plain_text(), "Beta gamma >>rec");

        let hits = find_in_doc(&ed.doc, "beta");
        assert_eq!(hits.len(), 2);
        assert_eq!(ed.replace_all_matches("beta", "delta"), 2);
        assert!(ed.doc.blocks[0].plain_text().starts_with("delta"));
        assert!(ed.doc.blocks[1].plain_text().contains("delta"));

        let b0_len = ed.doc.blocks[0].text_char_len();
        assert!(ed.replace_char_range_with_link(
            0,
            b0_len - 5,
            b0_len,
            "Recipes",
            LinkTarget::Note(42),
        ));
        assert_eq!(ed.doc.note_links(), vec![42]);
        assert!(ed.undo());
        assert!(ed.doc.note_links().is_empty());
    }

    #[test]
    fn table_cell_edits_mutations_and_tsv_conversion_work() {
        let mut ed = EditorState::new(NoteDoc::new_empty(ParagraphKind::Title));
        ed.insert_table(2, 2);
        assert!(ed.table_set_cell(1, 0, 0, "Item"));
        assert!(ed.table_set_cell(1, 0, 1, "Price"));
        assert!(ed.table_mutate(1, |t| {
            t.add_row(2);
            true
        }));
        assert!(ed.table_set_cell(1, 2, 0, "Bread"));
        assert!(ed.convert_table_to_text(1));
        assert!(ed.doc.plain_text().contains("Item\tPrice"));
        assert!(ed.doc.plain_text().contains("Bread"));
        assert!(ed.undo());
        assert!(matches!(ed.doc.blocks[1].kind, BlockKind::Table(_)));
    }

    #[test]
    fn emoji_clusters_move_and_delete_atomically() {
        let mut ed = EditorState::new(NoteDoc::new_empty(ParagraphKind::Body));
        ed.insert_text("A👍🏿🧑‍💻❤️🇧🇷B");

        // Cursor at end (after 'B'). Step left across 'B', '🇧🇷', '❤️', '🧑‍💻', '👍🏿', 'A'.
        ed.move_cursor_left(false);
        assert_eq!(ed.selection.cursor.char_offset, 10);
        ed.move_cursor_left(false);
        assert_eq!(ed.selection.cursor.char_offset, 8);
        ed.move_cursor_left(false);
        assert_eq!(ed.selection.cursor.char_offset, 6);
        ed.move_cursor_left(false);
        assert_eq!(ed.selection.cursor.char_offset, 3);
        ed.move_cursor_left(false);
        assert_eq!(ed.selection.cursor.char_offset, 1);

        // Delete forward removes the whole toned emoji '👍🏿'.
        assert!(ed.delete_forward());
        assert_eq!(ed.doc.blocks[0].plain_text(), "A🧑‍💻❤️🇧🇷B");

        // Move right across '🧑‍💻' (to char 4) and backspace removes all of '🧑‍💻'.
        ed.move_cursor_right(false);
        assert_eq!(ed.selection.cursor.char_offset, 4);
        assert!(ed.backspace());
        assert_eq!(ed.doc.blocks[0].plain_text(), "A❤️🇧🇷B");
    }
}

//! Bidirectional Markdown codec for Mako Notes (`Copy as Markdown`, `.md` import/export).

use crate::editor::DocSelection;
use crate::model::{
    Block, BlockKind, HighlightColor, LinkTarget, NoteDoc, ParagraphKind, Span, TableCell,
    TableData, TextStyle, merge_adjacent_spans,
};

/// Serializes an entire [`NoteDoc`] into standard Markdown (GFM tables & task lists).
pub fn doc_to_markdown(doc: &NoteDoc) -> String {
    let mut lines = Vec::new();
    let mut numbered_counter = 0usize;

    for block in &doc.blocks {
        match &block.kind {
            BlockKind::Text { kind, spans, .. } => {
                if !matches!(kind, ParagraphKind::NumberedList { .. }) {
                    numbered_counter = 0;
                }
                let content = spans_to_markdown(spans);
                let line = match *kind {
                    ParagraphKind::Title => format!("# {content}"),
                    ParagraphKind::Heading => format!("## {content}"),
                    ParagraphKind::Subheading => format!("### {content}"),
                    ParagraphKind::Quote => format!("> {content}"),
                    ParagraphKind::Code => format!("```\n{}\n```", block.plain_text()),
                    ParagraphKind::BulletList { indent } => {
                        format!("{}- {content}", "  ".repeat(usize::from(indent)))
                    }
                    ParagraphKind::DashedList { indent } => {
                        format!("{}- {content}", "  ".repeat(usize::from(indent)))
                    }
                    ParagraphKind::NumberedList { indent } => {
                        numbered_counter += 1;
                        format!(
                            "{}{numbered_counter}. {content}",
                            "  ".repeat(usize::from(indent))
                        )
                    }
                    ParagraphKind::Checklist { indent, checked } => {
                        let mark = if checked { "x" } else { " " };
                        format!("{}- [{mark}] {content}", "  ".repeat(usize::from(indent)))
                    }
                    ParagraphKind::Body => content,
                };
                lines.push(line);
            }
            BlockKind::Divider => lines.push("---".to_string()),
            BlockKind::Table(table) => lines.push(table_to_markdown(table)),
            BlockKind::Attachment(att) => {
                if matches!(att.kind, crate::model::AttachmentKind::Image) {
                    lines.push(format!("![{}]({})", att.display_name, att.file_name));
                } else {
                    lines.push(format!("[{}]({})", att.display_name, att.file_name));
                }
            }
            BlockKind::Drawing(_) => lines.push("<!-- drawing -->".to_string()),
            BlockKind::Audio(audio) => lines.push(format!("[{}]({})", audio.title, audio.file_name)),
            BlockKind::LinkCard(card) => {
                let label = card.title.as_deref().unwrap_or(&card.url);
                lines.push(format!("[{label}]({})", card.url));
            }
        }
    }
    lines.join("\n")
}

/// Serializes the active selection as Markdown (for `Edit > Copy as Markdown`).
pub fn selection_to_markdown(doc: &NoteDoc, sel: &DocSelection) -> String {
    let (start, end) = sel.ordered();
    if start == end {
        return doc_to_markdown(doc);
    }
    let mut sub_blocks = Vec::new();
    for idx in start.block_idx..=end.block_idx {
        let Some(block) = doc.blocks.get(idx) else {
            break;
        };
        if let BlockKind::Text {
            kind,
            align,
            collapsed,
            spans,
        } = &block.kind
        {
            let total = block.text_char_len();
            let from = if idx == start.block_idx { start.char_offset } else { 0 };
            let to = if idx == end.block_idx { end.char_offset } else { total };
            let sliced = slice_spans(spans, from, to);
            sub_blocks.push(Block {
                id: block.id,
                kind: BlockKind::Text {
                    kind: *kind,
                    align: *align,
                    collapsed: *collapsed,
                    spans: sliced,
                },
            });
        } else {
            sub_blocks.push(block.clone());
        }
    }
    let sub = NoteDoc {
        blocks: sub_blocks,
        next_block_id: doc.next_block_id,
    };
    doc_to_markdown(&sub)
}

fn spans_to_markdown(spans: &[Span]) -> String {
    let mut out = String::new();
    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        let mut s = span.text.clone();
        if span.style.mono {
            s = format!("`{s}`");
        }
        if span.style.bold && span.style.italic {
            s = format!("***{s}***");
        } else if span.style.bold {
            s = format!("**{s}**");
        } else if span.style.italic {
            s = format!("*{s}*");
        }
        if span.style.strikethrough {
            s = format!("~~{s}~~");
        }
        if span.style.underline {
            s = format!("<u>{s}</u>");
        }
        if span.style.highlight.is_some() {
            s = format!("=={s}==");
        }
        if let Some(link) = &span.style.link {
            match link {
                LinkTarget::Url(url) => s = format!("[{s}]({url})"),
                LinkTarget::Note(id) => s = format!("[[note:{id}|{s}]]"),
            }
        }
        out.push_str(&s);
    }
    out
}

fn table_to_markdown(table: &TableData) -> String {
    if table.rows.is_empty() {
        return String::new();
    }
    let mut out = Vec::with_capacity(table.rows.len() + 1);
    let cols = table.col_count().max(1);
    for (r_idx, row) in table.rows.iter().enumerate() {
        let cells: Vec<String> = (0..cols)
            .map(|c| {
                row.get(c)
                    .map(|cell| spans_to_markdown(&cell.spans).replace('|', "\\|"))
                    .unwrap_or_default()
            })
            .collect();
        out.push(format!("| {} |", cells.join(" | ")));
        if r_idx == 0 {
            let sep = vec!["---"; cols].join(" | ");
            out.push(format!("| {sep} |"));
        }
    }
    out.join("\n")
}

/// Parses plain text into a [`NoteDoc`] (first line as `Title`, rest as `Body`).
pub fn plain_text_to_doc(text: &str) -> NoteDoc {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut doc = NoteDoc {
        blocks: Vec::new(),
        next_block_id: 1,
    };
    for (idx, line) in normalized.split('\n').enumerate() {
        let id = doc.alloc_block_id();
        let kind = if idx == 0 {
            ParagraphKind::Title
        } else {
            ParagraphKind::Body
        };
        doc.blocks.push(Block::text(id, kind, line));
    }
    doc.ensure_non_empty();
    doc
}

/// Parses Markdown (GFM headings, task lists, lists, quotes, fences, dividers, tables, inline styles)
/// into a [`NoteDoc`].
pub fn markdown_to_doc(markdown: &str) -> NoteDoc {
    let normalized = markdown.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut doc = NoteDoc {
        blocks: Vec::new(),
        next_block_id: 1,
    };

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Fenced code block.
        if trimmed.starts_with("```") {
            let mut code_lines = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            let id = doc.alloc_block_id();
            doc.blocks
                .push(Block::text(id, ParagraphKind::Code, code_lines.join("\n")));
            i += 1;
            continue;
        }

        // Divider line.
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            let id = doc.alloc_block_id();
            doc.blocks.push(Block {
                id,
                kind: BlockKind::Divider,
            });
            i += 1;
            continue;
        }

        // GFM table.
        if trimmed.starts_with('|') && i + 1 < lines.len() && is_table_separator(lines[i + 1]) {
            let mut rows = Vec::new();
            rows.push(parse_table_row(line));
            i += 2; // Skip header & separator
            while i < lines.len() && lines[i].trim().starts_with('|') {
                rows.push(parse_table_row(lines[i]));
                i += 1;
            }
            let cols = rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
            for row in &mut rows {
                while row.len() < cols {
                    row.push(TableCell::default());
                }
            }
            let id = doc.alloc_block_id();
            doc.blocks.push(Block {
                id,
                kind: BlockKind::Table(TableData {
                    col_widths: vec![1.0 / cols as f32; cols],
                    rows,
                }),
            });
            continue;
        }

        // Headings.
        if let Some(rest) = trimmed.strip_prefix("### ") {
            let id = doc.alloc_block_id();
            doc.blocks
                .push(Block::text_spans(id, ParagraphKind::Subheading, parse_inline_spans(rest)));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("## ") {
            let id = doc.alloc_block_id();
            doc.blocks
                .push(Block::text_spans(id, ParagraphKind::Heading, parse_inline_spans(rest)));
            i += 1;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let id = doc.alloc_block_id();
            doc.blocks
                .push(Block::text_spans(id, ParagraphKind::Title, parse_inline_spans(rest)));
            i += 1;
            continue;
        }

        // Blockquote.
        if let Some(rest) = trimmed.strip_prefix("> ") {
            let id = doc.alloc_block_id();
            doc.blocks
                .push(Block::text_spans(id, ParagraphKind::Quote, parse_inline_spans(rest)));
            i += 1;
            continue;
        }

        // Lists & checklists with indentation.
        let spaces = line.bytes().take_while(|&b| b == b' ').count();
        let indent = (spaces / 2).min(6) as u8;
        let after_indent = &line[spaces..];

        if let Some(rest) = after_indent
            .strip_prefix("- [ ] ")
            .or_else(|| after_indent.strip_prefix("* [ ] "))
        {
            let id = doc.alloc_block_id();
            doc.blocks.push(Block::text_spans(
                id,
                ParagraphKind::Checklist {
                    indent,
                    checked: false,
                },
                parse_inline_spans(rest),
            ));
            i += 1;
            continue;
        }
        if let Some(rest) = after_indent
            .strip_prefix("- [x] ")
            .or_else(|| after_indent.strip_prefix("- [X] "))
            .or_else(|| after_indent.strip_prefix("* [x] "))
        {
            let id = doc.alloc_block_id();
            doc.blocks.push(Block::text_spans(
                id,
                ParagraphKind::Checklist {
                    indent,
                    checked: true,
                },
                parse_inline_spans(rest),
            ));
            i += 1;
            continue;
        }
        if let Some(rest) = after_indent
            .strip_prefix("- ")
            .or_else(|| after_indent.strip_prefix("* "))
        {
            let id = doc.alloc_block_id();
            doc.blocks.push(Block::text_spans(
                id,
                ParagraphKind::BulletList { indent },
                parse_inline_spans(rest),
            ));
            i += 1;
            continue;
        }
        if let Some(rest) = strip_numbered_prefix(after_indent) {
            let id = doc.alloc_block_id();
            doc.blocks.push(Block::text_spans(
                id,
                ParagraphKind::NumberedList { indent },
                parse_inline_spans(rest),
            ));
            i += 1;
            continue;
        }

        // Plain body line.
        let id = doc.alloc_block_id();
        doc.blocks
            .push(Block::text_spans(id, ParagraphKind::Body, parse_inline_spans(line)));
        i += 1;
    }

    doc.ensure_non_empty();
    doc
}

fn is_table_separator(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with('|')
        && trimmed
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | ' ' | '\t'))
        && trimmed.contains('-')
}

fn parse_table_row(line: &str) -> Vec<TableCell> {
    let inner = line.trim().trim_start_matches('|').trim_end_matches('|');
    inner
        .split('|')
        .map(|cell| TableCell {
            spans: parse_inline_spans(cell.trim()),
            checked: None,
        })
        .collect()
}

fn strip_numbered_prefix(s: &str) -> Option<&str> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    s[digits..].strip_prefix(". ")
}

/// Parses inline Markdown markers (`**bold**`, `*italic*`, `` `code` ``, `~~strike~~`,
/// `==highlight==`, `[label](url)`, `[[note:id|label]]`) into styled [`Span`]s.
fn parse_inline_spans(input: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut i = 0;
    let bytes = input.as_bytes();

    let flush = |buf: &mut String, spans: &mut Vec<Span>| {
        if !buf.is_empty() {
            spans.push(Span::plain(std::mem::take(buf)));
        }
    };

    while i < bytes.len() {
        let rest = &input[i..];

        // Internal note link: [[note:123|Title]]
        if let Some(after) = rest.strip_prefix("[[note:")
            && let Some(end) = after.find("]]")
            && let Some((id_str, label)) = after[..end].split_once('|')
            && let Ok(id) = id_str.parse::<u64>()
        {
            flush(&mut buf, &mut spans);
            spans.push(Span::styled(
                label,
                TextStyle {
                    link: Some(LinkTarget::Note(id)),
                    ..Default::default()
                },
            ));
            i += 7 + end + 2;
            continue;
        }

        // Web link: [label](url)
        if rest.starts_with('[')
            && let Some(mid) = rest.find("](")
            && let Some(close) = rest[mid + 2..].find(')')
        {
            let label = &rest[1..mid];
            let url = &rest[mid + 2..mid + 2 + close];
            if !url.is_empty() {
                flush(&mut buf, &mut spans);
                spans.push(Span::styled(
                    label,
                    TextStyle {
                        link: Some(LinkTarget::Url(url.to_string())),
                        ..Default::default()
                    },
                ));
                i += mid + 2 + close + 1;
                continue;
            }
        }

        // Delimited inline formatting.
        let marker = if rest.starts_with("**") {
            Some(("**", 0u8))
        } else if rest.starts_with("~~") {
            Some(("~~", 1))
        } else if rest.starts_with("==") {
            Some(("==", 2))
        } else if rest.starts_with('`') {
            Some(("`", 3))
        } else if rest.starts_with('*') {
            Some(("*", 4))
        } else {
            None
        };

        if let Some((delim, kind)) = marker
            && let Some(end) = rest[delim.len()..].find(delim)
            && end > 0
        {
            let inner = &rest[delim.len()..delim.len() + end];
            flush(&mut buf, &mut spans);
            let mut style = TextStyle::default();
            match kind {
                0 => style.bold = true,
                1 => style.strikethrough = true,
                2 => style.highlight = Some(HighlightColor::Yellow),
                3 => style.mono = true,
                _ => style.italic = true,
            }
            spans.push(Span::styled(inner, style));
            i += delim.len() + end + delim.len();
            continue;
        }

        let ch = rest.chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }

    flush(&mut buf, &mut spans);
    merge_adjacent_spans(&mut spans);
    spans
}

fn slice_spans(spans: &[Span], from: usize, to: usize) -> Vec<Span> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for span in spans {
        let len = span.text.chars().count();
        let end = offset + len;
        if end > from && offset < to {
            let lo = from.saturating_sub(offset);
            let hi = (to - offset).min(len);
            let b0 = span.text.char_indices().nth(lo).map_or(span.text.len(), |(b, _)| b);
            let b1 = span.text.char_indices().nth(hi).map_or(span.text.len(), |(b, _)| b);
            out.push(Span::styled(&span.text[b0..b1], span.style.clone()));
        }
        offset = end;
    }
    merge_adjacent_spans(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_round_trip_preserves_structure_and_inline_styles() {
        let md = "\
# Strawberry Salad
## Ingredients
- [ ] Pretzels
- [x] Sugar
---
| Item | Qty |
| --- | --- |
| Salt | 1 tsp |
Check **bold** and *italic* and [Mako](https://mako.dev) and ==highlight==";

        let doc = markdown_to_doc(md);
        assert_eq!(doc.blocks[0].paragraph_kind(), Some(ParagraphKind::Title));
        assert_eq!(doc.blocks[1].paragraph_kind(), Some(ParagraphKind::Heading));
        assert!(doc.blocks[2].paragraph_kind().unwrap().is_checklist());
        assert!(doc.blocks[3].paragraph_kind().unwrap().is_checked());
        assert!(matches!(doc.blocks[4].kind, BlockKind::Divider));
        assert!(matches!(doc.blocks[5].kind, BlockKind::Table(_)));

        let out = doc_to_markdown(&doc);
        assert!(out.contains("# Strawberry Salad"));
        assert!(out.contains("- [ ] Pretzels"));
        assert!(out.contains("- [x] Sugar"));
        assert!(out.contains("---"));
        assert!(out.contains("| Item | Qty |"));
        assert!(out.contains("**bold**"));
        assert!(out.contains("*italic*"));
        assert!(out.contains("[Mako](https://mako.dev)"));
        assert!(out.contains("==highlight=="));
    }

    #[test]
    fn selection_to_markdown_slices_single_block() {
        let doc = markdown_to_doc("Hello **world**!");
        let sel = DocSelection {
            anchor: crate::editor::DocPos::new(0, 6),
            cursor: crate::editor::DocPos::new(0, 11),
        };
        assert_eq!(selection_to_markdown(&doc, &sel), "**world**");
    }
}

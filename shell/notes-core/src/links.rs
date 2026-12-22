//! Inline parsing helpers for `#tags`, URLs/emails, `>>` note links, and backlinks.

use crate::model::{BlockKind, Note, NoteId, Span, merge_adjacent_spans};

/// A detected URL or email range (byte offsets) within a line of text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedUrl {
    pub start: usize,
    pub end: usize,
    pub url: String,
}

/// Normalizes a raw tag (with or without leading `#`) into its canonical lowercase form.
/// Rejects empty strings, whitespace, punctuation-only tokens, and pure numbers (`#123`).
pub fn normalize_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.is_empty() || trimmed.chars().count() > 64 {
        return None;
    }
    let mut has_letter = false;
    for ch in trimmed.chars() {
        if ch.is_alphabetic() {
            has_letter = true;
        } else if ch.is_ascii_digit() || matches!(ch, '_' | '-' | '/') {
            continue;
        } else {
            return None;
        }
    }
    if !has_letter || trimmed.starts_with('/') || trimmed.ends_with('/') {
        return None;
    }
    Some(trimmed.to_lowercase())
}

/// Extracts unique canonical `#tags` from `text` in order of appearance.
/// Skips `#` fragments inside detected URLs (e.g. `https://example.com#section`).
pub fn extract_tags(text: &str) -> Vec<String> {
    let urls = detect_urls(text);
    let in_url = |byte: usize| urls.iter().any(|u| byte >= u.start && byte < u.end);

    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut iter = text.char_indices().peekable();
    let mut prev: Option<char> = None;

    while let Some((idx, ch)) = iter.next() {
        let valid_boundary = prev.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ';' | ':'));
        if ch == '#' && valid_boundary && !in_url(idx) {
            let start = idx + 1;
            let mut end = start;
            for (next_idx, next_ch) in text[start..].char_indices() {
                if next_ch.is_alphanumeric() || matches!(next_ch, '_' | '-' | '/') {
                    end = start + next_idx + next_ch.len_utf8();
                } else {
                    break;
                }
            }
            if end > start {
                let candidate = text[start..end].trim_end_matches(['/', '-', '_']);
                if let Some(tag) = normalize_tag(candidate)
                    && !out.contains(&tag)
                {
                    out.push(tag);
                }
                while let Some(&(next_idx, _)) = iter.peek() {
                    if next_idx < bytes.len() && next_idx < end {
                        let (_, consumed) = iter.next().unwrap();
                        prev = Some(consumed);
                    } else {
                        break;
                    }
                }
                continue;
            }
        }
        prev = Some(ch);
    }
    out
}

/// Detects `https://`, `http://`, and `mailto:` links inside `text`.
pub fn detect_urls(text: &str) -> Vec<DetectedUrl> {
    let mut out = Vec::new();
    let mut cursor = 0;

    while cursor < text.len() {
        let rest = &text[cursor..];
        let found = ["https://", "http://", "mailto:"]
            .into_iter()
            .filter_map(|scheme| rest.find(scheme).map(|pos| (pos, scheme)))
            .min_by_key(|(pos, _)| *pos);

        let Some((rel, scheme)) = found else {
            break;
        };
        let start = cursor + rel;
        let before = text[..start].chars().next_back();
        if let Some(prev) = before
            && (prev.is_alphanumeric() || prev == '_')
        {
            cursor = start + scheme.len();
            continue;
        }

        let mut end = start + scheme.len();
        for (i, ch) in text[end..].char_indices() {
            if ch.is_whitespace() || matches!(ch, '<' | '>' | '"' | '`') {
                break;
            }
            end = start + scheme.len() + i + ch.len_utf8();
        }
        // Trim trailing sentence punctuation unless balanced parenthesis.
        while end > start + scheme.len() {
            let last = text[..end].chars().next_back().unwrap_or(' ');
            let is_trailing_punct = matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'');
            let unbalanced_close = last == ')'
                && text[start..end].matches(')').count() > text[start..end].matches('(').count();
            if is_trailing_punct || unbalanced_close {
                end -= last.len_utf8();
            } else {
                break;
            }
        }

        if end > start + scheme.len() {
            out.push(DetectedUrl {
                start,
                end,
                url: text[start..end].to_string(),
            });
        }
        cursor = end.max(start + 1);
    }

    out
}

/// Detects an active `>>query` internal note-link trigger immediately before `cursor_byte`.
/// Returns `(trigger_start_byte, query)`.
pub fn find_note_link_trigger(text: &str, cursor_byte: usize) -> Option<(usize, String)> {
    let cursor = cursor_byte.min(text.len());
    let before = &text[..cursor];
    let pos = before.rfind(">>")?;
    let query = &before[pos + 2..];
    if query.contains('\n') || query.len() > 80 {
        return None;
    }
    Some((pos, query.to_string()))
}

/// Detects an active `#tag` autocomplete trigger immediately before `cursor_byte`.
/// Returns `(hash_start_byte, partial_tag)`.
pub fn find_tag_trigger(text: &str, cursor_byte: usize) -> Option<(usize, String)> {
    let cursor = cursor_byte.min(text.len());
    let before = &text[..cursor];
    let pos = before.rfind('#')?;
    if pos > 0 {
        let prev = before[..pos].chars().next_back()?;
        if !prev.is_whitespace() && !matches!(prev, '(' | '[' | '{' | ',' | ';') {
            return None;
        }
    }
    let partial = &before[pos + 1..];
    if partial
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '/'))
    {
        Some((pos, partial.to_string()))
    } else {
        None
    }
}

/// Finds all non-deleted notes containing an internal link to `target_id`.
pub fn backlinks_to(notes: &[Note], target_id: NoteId) -> Vec<NoteId> {
    notes
        .iter()
        .filter(|n| !n.is_deleted() && !n.locked && n.doc.note_links().contains(&target_id))
        .map(|n| n.id)
        .collect()
}

/// Renames or deletes every occurrence of `#old_tag` in `note` (both text blocks and table cells).
/// Returns `true` when the note was modified.
pub fn replace_tag_in_note(note: &mut Note, old_tag: &str, new_tag: Option<&str>) -> bool {
    let Some(old_norm) = normalize_tag(old_tag) else {
        return false;
    };
    let replacement = new_tag.and_then(normalize_tag).map(|t| format!("#{t}"));
    let mut changed = false;

    for block in &mut note.doc.blocks {
        match &mut block.kind {
            BlockKind::Text { spans, .. } => {
                if replace_tag_in_spans(spans, &old_norm, replacement.as_deref()) {
                    changed = true;
                }
            }
            BlockKind::Table(table) => {
                for row in &mut table.rows {
                    for cell in row {
                        if replace_tag_in_spans(&mut cell.spans, &old_norm, replacement.as_deref())
                        {
                            changed = true;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    if changed {
        note.sync_derived_metadata();
    }
    changed
}

fn replace_tag_in_spans(spans: &mut Vec<Span>, old_norm: &str, replacement: Option<&str>) -> bool {
    let mut changed = false;
    for span in spans.iter_mut() {
        let updated = replace_tag_in_str(&span.text, old_norm, replacement);
        if updated != span.text {
            span.text = updated;
            changed = true;
        }
    }
    if changed {
        merge_adjacent_spans(spans);
    }
    changed
}

fn replace_tag_in_str(text: &str, old_norm: &str, replacement: Option<&str>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut idx = 0;
    let bytes = text.as_bytes();
    let urls = detect_urls(text);
    let in_url = |b: usize| urls.iter().any(|u| b >= u.start && b < u.end);

    while idx < bytes.len() {
        let ch = text[idx..].chars().next().unwrap();
        let prev = text[..idx].chars().next_back();
        let valid_boundary = prev.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | ',' | ';' | ':'));
        if ch == '#' && valid_boundary && !in_url(idx) {
            let start = idx + 1;
            let mut end = start;
            for (ni, nc) in text[start..].char_indices() {
                if nc.is_alphanumeric() || matches!(nc, '_' | '-' | '/') {
                    end = start + ni + nc.len_utf8();
                } else {
                    break;
                }
            }
            if end > start {
                let raw = text[start..end].trim_end_matches(['/', '-', '_']);
                let raw_end = start + raw.len();
                if normalize_tag(raw).as_deref() == Some(old_norm) {
                    if let Some(rep) = replacement {
                        out.push_str(rep);
                    }
                    idx = raw_end;
                    continue;
                }
            }
        }
        out.push(ch);
        idx += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Block, LinkTarget, ParagraphKind, TextStyle};

    #[test]
    fn extract_tags_ignores_numbers_and_url_fragments() {
        let text = "Check #dessert, #slow-cooker #123 #Work/2026 https://a.com/page#anchor (#vegan)";
        assert_eq!(
            extract_tags(text),
            vec!["dessert", "slow-cooker", "work/2026", "vegan"]
        );
    }

    #[test]
    fn detect_urls_trims_trailing_punctuation() {
        let text = "See https://example.com/a(b). Also http://mako.dev, and mailto:hi@mako.dev!";
        let urls = detect_urls(text);
        assert_eq!(urls.len(), 3);
        assert_eq!(urls[0].url, "https://example.com/a(b)");
        assert_eq!(urls[1].url, "http://mako.dev");
        assert_eq!(urls[2].url, "mailto:hi@mako.dev");
    }

    #[test]
    fn triggers_detect_note_links_and_tags() {
        assert_eq!(
            find_note_link_trigger("Open >>recip", 12),
            Some((5, "recip".to_string()))
        );
        assert_eq!(find_tag_trigger("Plan #tra", 9), Some((5, "tra".to_string())));
        assert_eq!(find_tag_trigger("url#frag", 8), None);
    }

    #[test]
    fn replace_tag_and_backlinks_work() {
        let mut a = Note::new(1, None, ParagraphKind::Body, 1);
        a.doc.blocks[0] = Block::text_spans(
            1,
            ParagraphKind::Body,
            vec![
                Span::plain("See #old and "),
                Span::styled(
                    "Note B",
                    TextStyle {
                        link: Some(LinkTarget::Note(2)),
                        ..Default::default()
                    },
                ),
            ],
        );
        a.sync_derived_metadata();
        assert_eq!(backlinks_to(&[a.clone()], 2), vec![1]);

        assert!(replace_tag_in_note(&mut a, "OLD", Some("new")));
        assert_eq!(a.tags, vec!["new"]);
        assert!(a.doc.plain_text().contains("#new"));

        assert!(replace_tag_in_note(&mut a, "new", None));
        assert!(a.tags.is_empty());
    }
}

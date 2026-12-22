//! In-memory search ranking and quick filters reusing `shell_core::menu_bar::{fold_latin_lower, fuzzy_score}`.
//!
//! Locked notes are strictly excluded from body, snippet, and tag matching.

use serde::{Deserialize, Serialize};
use shell_core::{fold_latin_lower, fuzzy_score};

use crate::links::normalize_tag;
use crate::model::{Note, NoteId};

/// Built-in search suggestions shown when the Notes search field is focused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchQuickFilter {
    Checklists,
    Locked,
    Attachments,
    Drawings,
    Audio,
    Links,
    Pinned,
}

/// Structured query for the Notes list / global search bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub tags: Vec<String>,
    pub quick_filters: Vec<SearchQuickFilter>,
    pub include_deleted: bool,
}

/// Ranked match returned by [`search_notes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMatch {
    pub note_id: NoteId,
    pub score: i32,
    pub matched_title: bool,
    pub snippet: String,
}

/// Scores and filters `notes` against `query`, never inspecting locked note bodies or tags.
pub fn search_notes(notes: &[Note], query: &SearchQuery) -> Vec<SearchMatch> {
    let text_q = query.text.trim();
    let folded_q = fold_latin_lower(text_q);
    let mut matches = Vec::new();

    for note in notes {
        if !query.include_deleted && note.is_deleted() {
            continue;
        }
        if !matches_quick_filters(note, &query.quick_filters) {
            continue;
        }
        if !query.tags.is_empty() {
            if note.locked {
                continue;
            }
            let has_all = query.tags.iter().all(|t| {
                normalize_tag(t).is_some_and(|norm| {
                    note.tags
                        .iter()
                        .any(|nt| normalize_tag(nt).as_deref() == Some(norm.as_str()))
                })
            });
            if !has_all {
                continue;
            }
        }

        if text_q.is_empty() {
            matches.push(SearchMatch {
                note_id: note.id,
                score: 0,
                matched_title: false,
                snippet: note.visible_snippet(),
            });
            continue;
        }

        let title_score = fuzzy_score(text_q, &note.title).map(|s| s + 500);
        if note.locked {
            if let Some(score) = title_score {
                matches.push(SearchMatch {
                    note_id: note.id,
                    score,
                    matched_title: true,
                    snippet: String::new(),
                });
            }
            continue;
        }

        let body = note.doc.plain_text();
        let body_score = if fold_latin_lower(&body).contains(&folded_q) {
            Some(400)
        } else {
            fuzzy_score(text_q, &note.tags.join(" "))
        };

        if let Some(score) = title_score.into_iter().chain(body_score).max() {
            let snippet = extract_snippet(&body, &folded_q).unwrap_or_else(|| note.visible_snippet());
            matches.push(SearchMatch {
                note_id: note.id,
                score,
                matched_title: title_score.is_some(),
                snippet,
            });
        }
    }

    matches.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.note_id.cmp(&b.note_id)));
    matches
}

fn matches_quick_filters(note: &Note, filters: &[SearchQuickFilter]) -> bool {
    filters.iter().all(|f| match f {
        SearchQuickFilter::Checklists => !note.locked && note.doc.has_checklist(),
        SearchQuickFilter::Locked => note.locked,
        SearchQuickFilter::Attachments => !note.locked && note.doc.has_attachment(None),
        SearchQuickFilter::Drawings => !note.locked && note.doc.has_drawing(),
        SearchQuickFilter::Audio => !note.locked && note.doc.has_audio(),
        SearchQuickFilter::Links => !note.locked && note.doc.has_links(),
        SearchQuickFilter::Pinned => note.pinned,
    })
}

fn extract_snippet(body: &str, folded_query: &str) -> Option<String> {
    if folded_query.is_empty() {
        return None;
    }
    for line in body.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && fold_latin_lower(trimmed).contains(folded_query) {
            return Some(trimmed.chars().take(140).collect());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::plain_text_to_doc;
    use crate::model::ParagraphKind;

    #[test]
    fn search_ranks_title_higher_and_never_leaks_locked_body() {
        let mut open = Note::new(1, None, ParagraphKind::Title, 1);
        open.doc = plain_text_to_doc("Receita de Bolo\nIngredientes: cenoura e açucar #sobremesa");
        open.sync_derived_metadata();

        let mut locked = Note::new(2, None, ParagraphKind::Title, 2);
        locked.doc = plain_text_to_doc("Cofre\ncenoura secreta");
        locked.sync_derived_metadata();
        locked.locked = true;

        let res = search_notes(
            &[open, locked],
            &SearchQuery {
                text: "acucar".into(), // accent-insensitive match
                ..Default::default()
            },
        );
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].note_id, 1);

        let locked_leak = search_notes(
            &[Note {
                id: 2,
                title: "Cofre".into(),
                doc: plain_text_to_doc("Cofre\ncenoura secreta"),
                locked: true,
                ..Default::default()
            }],
            &SearchQuery {
                text: "cenoura".into(),
                ..Default::default()
            },
        );
        assert!(locked_leak.is_empty());
    }
}

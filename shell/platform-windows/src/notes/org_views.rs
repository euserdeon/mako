//! Bloco 5 organization views & modals for Mako Notes:
//! - Responsive Gallery View card grid (`ViewMode::Gallery`)
//! - Smart Folder rule builder sheet (`MatchMode::All/Any`, tag, quick filter chips, live count)
//! - Inline Rename sheet (Folder / Smart Folder / Tag)
//! - Drag-and-drop note ghost pill

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::text_field::{TextField, TextInputLook, draw_text_input};
use notes_core::{
    ChecklistFilter, DateFilter, DateFilterKind, Folder, MatchMode, Note, NoteId, SmartFilter,
    SmartFolder, SmartFolderId, matches_smart_folder,
};
use shell_core::i18n::NotesStrings;

use super::glyphs::{self, NoteGlyph};
use super::layout::Hit;
use super::rich_view::NotesPalette;

/// A card inside the responsive Gallery View grid.
#[derive(Debug, Clone)]
pub(super) struct GalleryCardLayout {
    pub note_id: NoteId,
    pub rect: RectF,
    pub selected: bool,
}

/// Computes responsive Gallery View cards filling `viewport`.
pub(super) fn compute_gallery_cards(
    viewport: RectF,
    note_ids: &[NoteId],
    selected_note: Option<NoteId>,
    scroll_y: f32,
    s: f32,
) -> (Vec<GalleryCardLayout>, f32) {
    let px = |d: f32| (d * s).round();
    let pad = px(18.0);
    let gap = px(14.0);
    let avail_w = (viewport.width - pad * 2.0).max(px(180.0));
    let cols = ((avail_w + gap) / (px(210.0) + gap)).floor().max(2.0) as usize;
    let card_w = ((avail_w - gap * (cols - 1) as f32) / cols as f32).floor();
    let card_h = px(152.0);

    let mut cards = Vec::with_capacity(note_ids.len());
    for (i, &note_id) in note_ids.iter().enumerate() {
        let col = i % cols;
        let row = i / cols;
        let x = viewport.x + pad + col as f32 * (card_w + gap);
        let y = viewport.y + pad + row as f32 * (card_h + gap) - scroll_y;
        cards.push(GalleryCardLayout {
            note_id,
            rect: RectF::new(x, y, card_w, card_h),
            selected: selected_note == Some(note_id),
        });
    }
    let rows = note_ids.len().div_ceil(cols);
    let total_h = pad * 2.0 + rows as f32 * card_h + rows.saturating_sub(1) as f32 * gap;
    (cards, total_h)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_gallery_view(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    viewport: RectF,
    cards: &[GalleryCardLayout],
    notes: &[Note],
    folders: &[Folder],
    hovered: Option<&Hit>,
    strings: &NotesStrings,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    format_time_fn: &dyn Fn(i64) -> String,
    s: f32,
) {
    let mut sub = canvas.with_clip(ClipRect::from_rect_f(viewport));
    if cards.is_empty() {
        text.draw_text_centered(
            &mut sub,
            strings.empty_no_notes,
            viewport,
            FontFace::Semibold,
            (14.0 * s).round(),
            tokens.muted,
        );
        return;
    }

    let px = |d: f32| (d * s).round();
    let radius = px(12.0);
    for card in cards {
        if card.rect.bottom() < viewport.y - 16.0 || card.rect.y > viewport.bottom() + 16.0 {
            continue;
        }
        let Some(note) = notes.iter().find(|n| n.id == card.note_id) else {
            continue;
        };
        let is_hover = hovered == Some(&Hit::NoteRow(card.note_id));
        let card_bg = if tokens.dark { 0xFF_26262A } else { 0xFF_FAF9F6 };
        sub.drop_shadow(card.rect, radius, 8.0 * s, 3.0 * s, with_alpha(0x00_000000, 0.08));
        sub.fill_rounded_rect(card.rect, radius, card_bg);
        if card.selected {
            sub.focus_ring(card.rect, radius, palette.accent, s);
        } else if is_hover {
            sub.stroke_rounded_rect_specular(
                card.rect,
                radius,
                with_alpha(palette.accent, 0.55),
                with_alpha(palette.accent, 0.35),
            );
        } else {
            sub.stroke_rounded_rect_specular(
                card.rect,
                radius,
                if tokens.dark { 0x33_FFFFFF } else { 0xCC_FFFFFF },
                if tokens.dark { 0x1A_FFFFFF } else { 0x1A_000000 },
            );
        }

        // Top mini paper excerpt area.
        let inner_x = card.rect.x + px(12.0);
        let inner_w = card.rect.width - px(24.0);
        let title = if note.title.trim().is_empty() {
            strings.untitled_note
        } else {
            &note.title
        };
        let mut tx = inner_x;
        if note.pinned {
            let pm = glyphs::mask(NoteGlyph::Pin, px(11.0) as u32);
            sub.blit_centered_mask(&pm, tx + px(5.0), card.rect.y + px(20.0), palette.accent);
            tx += px(14.0);
        }
        if note.locked {
            let lm = glyphs::mask(NoteGlyph::Lock, px(11.0) as u32);
            sub.blit_centered_mask(&lm, tx + px(5.0), card.rect.y + px(20.0), tokens.secondary);
            tx += px(14.0);
        }
        text.draw_text_in_rect(
            &mut sub,
            title,
            RectF::new(tx, card.rect.y + px(10.0), (card.rect.right() - px(12.0) - tx).max(16.0), px(20.0)),
            FontFace::Bold,
            (12.5 * s).round(),
            tokens.primary,
        );

        let body_y = card.rect.y + px(34.0);
        let body_h = (card.rect.height - px(74.0)).max(24.0);
        let snippet = if note.locked {
            strings.locked_note_title.to_string()
        } else {
            note.visible_snippet()
        };
        if !snippet.is_empty() {
            let mut cur_y = body_y;
            let chars: Vec<char> = snippet.chars().collect();
            let approx_chars = ((inner_w / (6.4 * s)).floor() as usize).max(14);
            let mut start = 0usize;
            while start < chars.len() && cur_y + px(16.0) <= body_y + body_h {
                let end = (start + approx_chars).min(chars.len());
                let line: String = chars[start..end].iter().collect();
                text.draw_text_in_rect(
                    &mut sub,
                    line.trim(),
                    RectF::new(inner_x, cur_y, inner_w, px(16.0)),
                    FontFace::Regular,
                    (11.0 * s).round(),
                    tokens.secondary,
                );
                start = end;
                cur_y += px(16.0);
            }
        }

        // Bottom meta footer (divider + date + folder).
        let foot_y = card.rect.bottom() - px(32.0);
        sub.fill_rect(
            RectF::new(inner_x, foot_y, inner_w, s.round().max(1.0)),
            with_alpha(tokens.separator, 0.7),
        );
        let date_str = format_time_fn(note.modified_at);
        let folder_name = note
            .folder_id
            .and_then(|fid| folders.iter().find(|f| f.id == fid))
            .map_or(strings.sidebar_notes_default, |f| f.name.as_str());
        text.draw_text_in_rect(
            &mut sub,
            &date_str,
            RectF::new(inner_x, foot_y + px(7.0), inner_w * 0.48, px(16.0)),
            FontFace::Regular,
            (10.5 * s).round(),
            tokens.muted,
        );
        text.draw_text_right(
            &mut sub,
            folder_name,
            RectF::new(inner_x + inner_w * 0.48, foot_y + px(7.0), inner_w * 0.52, px(16.0)),
            FontFace::Regular,
            (10.5 * s).round(),
            tokens.muted,
        );
    }
}

/// Interactive Smart Folder creation/edit sheet state.
#[derive(Debug, Clone)]
pub(super) struct SmartFolderDraft {
    pub editing_id: Option<SmartFolderId>,
    pub name: TextField,
    pub tag: TextField,
    pub name_focused: bool,
    pub match_mode: MatchMode,
    pub has_checklist: bool,
    pub pinned_only: bool,
    pub has_links: bool,
    pub has_attachments: bool,
    pub has_drawings: bool,
    pub locked_only: bool,
    pub quick_only: bool,
    pub no_tags: bool,
    pub last_7_days: bool,
}

impl SmartFolderDraft {
    pub(super) fn new(default_name: &str) -> Self {
        Self {
            editing_id: None,
            name: TextField::new(default_name, 64),
            tag: TextField::new("", 48),
            name_focused: true,
            match_mode: MatchMode::All,
            has_checklist: false,
            pinned_only: false,
            has_links: false,
            has_attachments: false,
            has_drawings: false,
            locked_only: false,
            quick_only: false,
            no_tags: false,
            last_7_days: false,
        }
    }

    pub(super) fn build(&self, id: SmartFolderId) -> SmartFolder {
        let mut filters = Vec::new();
        let t = self.tag.text().trim();
        if !t.is_empty() {
            filters.push(SmartFilter::Tag(t.to_string()));
        }
        if self.has_checklist {
            filters.push(SmartFilter::Checklist(ChecklistFilter::Any));
        }
        if self.pinned_only {
            filters.push(SmartFilter::Pinned(true));
        }
        if self.has_links {
            filters.push(SmartFilter::HasLinks);
        }
        if self.has_attachments {
            filters.push(SmartFilter::HasAttachment(None));
        }
        if self.has_drawings {
            filters.push(SmartFilter::HasDrawing);
        }
        if self.locked_only {
            filters.push(SmartFilter::Locked(true));
        }
        if self.quick_only {
            filters.push(SmartFilter::QuickNote(true));
        }
        if self.no_tags {
            filters.push(SmartFilter::NoTags);
        }
        if self.last_7_days {
            filters.push(SmartFilter::Date {
                kind: DateFilterKind::Modified,
                filter: DateFilter::LastNDays(7),
            });
        }
        SmartFolder {
            id,
            name: self.name.text().trim().to_string(),
            match_mode: self.match_mode,
            filters,
            sort_override: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SfRuleKey {
    MatchAll,
    MatchAny,
    Checklist,
    Pinned,
    Links,
    Attachments,
    Drawings,
    Locked,
    NoTags,
    Last7Days,
}

#[derive(Debug, Clone, Default)]
pub(super) struct SmartFolderModalLayout {
    pub panel: RectF,
    pub name_input: RectF,
    pub tag_input: RectF,
    pub rules: Vec<(SfRuleKey, RectF, String, bool)>,
    pub save_btn: RectF,
    pub cancel_btn: RectF,
}

impl SmartFolderModalLayout {
    pub(super) fn compute(
        window_w: f32,
        window_h: f32,
        draft: &SmartFolderDraft,
        strings: &NotesStrings,
        s: f32,
    ) -> Self {
        let px = |d: f32| (d * s).round();
        let w = px(470.0).min((window_w - px(40.0)).max(px(300.0)));
        let pad = px(18.0);
        let inner_w = w - pad * 2.0;

        let temp_y = 0.0;
        let name_input_off = px(44.0);
        let mode_off = name_input_off + px(28.0) + px(12.0);
        let tag_off = mode_off + px(38.0);
        let mut cx = pad;
        let mut cy = tag_off + px(28.0) + px(14.0);
        let chip_h = px(24.0);
        let chip_gap = px(6.0);
        let chip_defs = [
            (SfRuleKey::Checklist, strings.search_filter_checklists, draft.has_checklist),
            (SfRuleKey::Pinned, strings.search_filter_pinned, draft.pinned_only),
            (SfRuleKey::Links, strings.search_filter_links, draft.has_links),
            (SfRuleKey::Attachments, strings.search_filter_attachments, draft.has_attachments),
            (SfRuleKey::Drawings, strings.search_filter_drawings, draft.has_drawings),
            (SfRuleKey::Locked, strings.search_filter_locked, draft.locked_only),
            (SfRuleKey::NoTags, strings.smart_filter_no_tags, draft.no_tags),
            (SfRuleKey::Last7Days, strings.smart_filter_last_7_days, draft.last_7_days),
        ];
        let mut chip_pos = Vec::with_capacity(chip_defs.len());
        for (key, label, active) in chip_defs {
            let cw = px((label.chars().count() as f32 * 6.8 + 18.0).max(58.0)).min(inner_w);
            if cx + cw > w - pad && cx > pad {
                cx = pad;
                cy += chip_h + chip_gap;
            }
            chip_pos.push((key, cx, cy, cw, label, active));
            cx += cw + chip_gap;
        }
        let h = temp_y + cy + chip_h + px(22.0) + px(28.0) + pad;
        let x = ((window_w - w) * 0.5).round();
        let y = ((window_h - h) * 0.5).round();

        let name_input = RectF::new(x + pad, y + name_input_off, inner_w, px(28.0));
        let half_w = ((inner_w - px(8.0)) * 0.5).floor();
        let mode_y = y + mode_off;
        let tag_input = RectF::new(x + pad, y + tag_off, inner_w, px(28.0));

        let mut rules = vec![
            (
                SfRuleKey::MatchAll,
                RectF::new(x + pad, mode_y, half_w, px(26.0)),
                strings.smart_match_all.to_string(),
                draft.match_mode == MatchMode::All,
            ),
            (
                SfRuleKey::MatchAny,
                RectF::new(x + pad + half_w + px(8.0), mode_y, half_w, px(26.0)),
                strings.smart_match_any.to_string(),
                draft.match_mode == MatchMode::Any,
            ),
        ];
        for (key, rel_x, rel_y, cw, label, active) in chip_pos {
            rules.push((
                key,
                RectF::new(x + rel_x, y + rel_y, cw, chip_h),
                label.to_string(),
                active,
            ));
        }

        let by = y + h - pad - px(28.0);
        let save_btn = RectF::new(x + w - pad - px(84.0), by, px(84.0), px(28.0));
        let cancel_btn = RectF::new(save_btn.x - px(8.0) - px(80.0), by, px(80.0), px(28.0));

        Self {
            panel: RectF::new(x, y, w, h),
            name_input,
            tag_input,
            rules,
            save_btn,
            cancel_btn,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_smart_folder_modal(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    window_w: f32,
    window_h: f32,
    layout: &SmartFolderModalLayout,
    draft: &SmartFolderDraft,
    notes: &[Note],
    now_secs: i64,
    strings: &NotesStrings,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    let px = |d: f32| (d * s).round();
    canvas.fill_rect(RectF::new(0.0, 0.0, window_w, window_h), with_alpha(0x00_000000, 0.30));
    let radius = px(14.0);
    canvas.drop_shadow(layout.panel, radius, 22.0 * s, 10.0 * s, with_alpha(0x00_000000, 0.28));
    let bg = if tokens.dark { 0xFF_2A2A2E } else { 0xFF_FAF9F6 };
    canvas.fill_rounded_rect(layout.panel, radius, bg);
    canvas.stroke_rounded_rect_specular(
        layout.panel,
        radius,
        if tokens.dark { 0x55_FFFFFF } else { 0xEE_FFFFFF },
        if tokens.dark { 0x22_FFFFFF } else { 0x24_000000 },
    );

    text.draw_text_in_rect(
        canvas,
        strings.sidebar_new_smart_folder,
        RectF::new(layout.panel.x + px(18.0), layout.panel.y + px(14.0), layout.panel.width - px(36.0), px(22.0)),
        FontFace::Bold,
        (14.0 * s).round(),
        tokens.primary,
    );

    draw_text_input(
        canvas,
        text,
        layout.name_input,
        &draft.name,
        strings.smart_folder_name_placeholder,
        TextInputLook {
            focused: draft.name_focused,
            ..TextInputLook::default()
        },
        tokens,
        s,
    );
    draw_text_input(
        canvas,
        text,
        layout.tag_input,
        &draft.tag,
        "#tag",
        TextInputLook {
            focused: !draft.name_focused,
            ..TextInputLook::default()
        },
        tokens,
        s,
    );

    for (_, rect, label, active) in &layout.rules {
        let fill_c = if *active {
            palette.selection_row
        } else if tokens.dark {
            0x18_FFFFFF
        } else {
            0x0E_000000
        };
        let fg = if *active {
            palette.selection_row_ink
        } else {
            tokens.primary
        };
        canvas.fill_rounded_rect(*rect, rect.height * 0.5, fill_c);
        text.draw_text_centered(canvas, label, *rect, FontFace::Regular, (11.0 * s).round(), fg);
    }

    let preview = draft.build(0);
    let matches = notes
        .iter()
        .filter(|n| matches_smart_folder(n, &preview, now_secs))
        .count();
    let count_str = if matches == 1 {
        shell_core::i18n::fill(strings.note_count_one, &[&matches])
    } else {
        shell_core::i18n::fill(strings.note_count_many, &[&matches])
    };
    text.draw_text_in_rect(
        canvas,
        &count_str,
        RectF::new(layout.panel.x + px(18.0), layout.cancel_btn.y, px(120.0), px(28.0)),
        FontFace::Regular,
        (11.5 * s).round(),
        tokens.muted,
    );

    canvas.fill_rounded_rect(layout.cancel_btn, px(7.0), with_alpha(tokens.primary, 0.08));
    text.draw_text_centered(canvas, strings.cancel, layout.cancel_btn, FontFace::Regular, (12.0 * s).round(), tokens.primary);

    let can_save = !draft.name.text().trim().is_empty() && !preview.filters.is_empty();
    canvas.fill_rounded_rect(
        layout.save_btn,
        px(7.0),
        if can_save {
            palette.selection_row
        } else {
            with_alpha(tokens.primary, 0.08)
        },
    );
    text.draw_text_centered(
        canvas,
        strings.save,
        layout.save_btn,
        FontFace::Semibold,
        (12.0 * s).round(),
        if can_save {
            palette.selection_row_ink
        } else {
            tokens.muted
        },
    );
}

/// Target for the lightweight floating rename sheet (Folder / Smart Folder / Tag).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RenameTarget {
    Folder(u64),
    Tag(String),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_rename_modal(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    window_w: f32,
    window_h: f32,
    field: &TextField,
    title: &str,
    strings: &NotesStrings,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) -> (RectF, RectF, RectF) {
    let px = |d: f32| (d * s).round();
    canvas.fill_rect(RectF::new(0.0, 0.0, window_w, window_h), with_alpha(0x00_000000, 0.25));
    let w = px(320.0);
    let h = px(120.0);
    let panel = RectF::new(((window_w - w) * 0.5).round(), ((window_h - h) * 0.5).round(), w, h);
    let r = px(14.0);
    canvas.drop_shadow(panel, r, 18.0 * s, 8.0 * s, with_alpha(0x00_000000, 0.26));
    let bg = if tokens.dark { 0xFF_2A2A2E } else { 0xFF_FAF9F6 };
    canvas.fill_rounded_rect(panel, r, bg);
    text.draw_text_in_rect(
        canvas,
        title,
        RectF::new(panel.x + px(16.0), panel.y + px(12.0), w - px(32.0), px(20.0)),
        FontFace::Bold,
        (13.0 * s).round(),
        tokens.primary,
    );
    let inp = RectF::new(panel.x + px(16.0), panel.y + px(40.0), w - px(32.0), px(28.0));
    draw_text_input(
        canvas,
        text,
        inp,
        field,
        strings.rename_placeholder,
        TextInputLook {
            focused: true,
            ..TextInputLook::default()
        },
        tokens,
        s,
    );
    let save_btn = RectF::new(panel.right() - px(16.0) - px(74.0), panel.bottom() - px(38.0), px(74.0), px(26.0));
    let cancel_btn = RectF::new(save_btn.x - px(8.0) - px(74.0), save_btn.y, px(74.0), px(26.0));
    canvas.fill_rounded_rect(cancel_btn, px(7.0), with_alpha(tokens.primary, 0.08));
    text.draw_text_centered(canvas, strings.cancel, cancel_btn, FontFace::Regular, (11.5 * s).round(), tokens.primary);
    canvas.fill_rounded_rect(save_btn, px(7.0), palette.selection_row);
    text.draw_text_centered(canvas, strings.save, save_btn, FontFace::Semibold, (11.5 * s).round(), palette.selection_row_ink);
    (panel, save_btn, cancel_btn)
}

/// Floating pill shown beneath the cursor while dragging a note row onto a sidebar folder.
pub(super) fn draw_drag_ghost(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    title: &str,
    x: f32,
    y: f32,
    palette: NotesPalette,
    s: f32,
) {
    let px = |d: f32| (d * s).round();
    let label = if title.chars().count() > 24 {
        format!("{}…", title.chars().take(23).collect::<String>())
    } else {
        title.to_string()
    };
    let w = (text.measure_width(&label, FontFace::Semibold, (12.0 * s).round()) + px(28.0)).clamp(px(90.0), px(220.0));
    let h = px(28.0);
    let r = RectF::new((x + px(10.0)).round(), (y - h * 0.5).round(), w, h);
    canvas.drop_shadow(r, h * 0.5, 10.0 * s, 4.0 * s, with_alpha(0x00_000000, 0.25));
    canvas.fill_rounded_rect(r, h * 0.5, palette.selection_row);
    text.draw_text_centered(canvas, &label, r, FontFace::Semibold, (12.0 * s).round(), palette.selection_row_ink);
}

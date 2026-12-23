//! Floating Liquid Glass overlay bars for Mako Notes:
//! - In-note Find & Replace bar (`Ctrl+F` / `Ctrl+H`)
//! - Add/Edit Link sheet (`Ctrl+K`)
//! - Inline `>>` internal note-link autocomplete popup

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::text_field::{TextField, TextInputLook, draw_text_input};
use notes_core::NoteId;
use shell_core::i18n::{NotesStrings, fill};

use super::layout::Hit;
use super::rich_view::NotesPalette;

/// Pixel geometry of the in-note Find & Replace bar pinned at the top of the editor.
#[derive(Debug, Clone, Default)]
pub(super) struct FindBarLayout {
    pub bar: RectF,
    pub find_input: RectF,
    pub count_rect: RectF,
    pub prev_btn: RectF,
    pub next_btn: RectF,
    pub toggle_replace_btn: RectF,
    pub close_btn: RectF,
    pub replace_input: Option<RectF>,
    pub replace_one_btn: Option<RectF>,
    pub replace_all_btn: Option<RectF>,
}

impl FindBarLayout {
    pub(super) fn compute(editor_rect: RectF, top_y: f32, replace_open: bool, s: f32) -> Self {
        let px = |d: f32| (d * s).round();
        let pad = px(10.0);
        let gap = px(6.0);
        let row_h = px(26.0);
        let bar_h = if replace_open {
            pad + row_h + gap + row_h + pad
        } else {
            pad + row_h + pad
        };
        let bar = RectF::new(
            editor_rect.x + px(14.0),
            top_y,
            (editor_rect.width - px(28.0)).max(px(220.0)),
            bar_h,
        );
        let ry = bar.y + pad;
        let btn_sq = row_h;
        let close_btn = RectF::new(bar.right() - pad - btn_sq, ry, btn_sq, row_h);
        let toggle_replace_btn = RectF::new(close_btn.x - gap - btn_sq, ry, btn_sq, row_h);
        let next_btn = RectF::new(toggle_replace_btn.x - gap - btn_sq, ry, btn_sq, row_h);
        let prev_btn = RectF::new(next_btn.x - gap - btn_sq, ry, btn_sq, row_h);
        let count_w = px(56.0);
        let count_rect = RectF::new(prev_btn.x - gap - count_w, ry, count_w, row_h);
        let find_w = (count_rect.x - (bar.x + pad) - gap).max(px(80.0));
        let find_input = RectF::new(bar.x + pad, ry, find_w, row_h);

        let (replace_input, replace_one_btn, replace_all_btn) = if replace_open {
            let r2y = ry + row_h + gap;
            let all_w = px(48.0);
            let one_w = px(78.0);
            let all_btn = RectF::new(bar.right() - pad - all_w, r2y, all_w, row_h);
            let one_btn = RectF::new(all_btn.x - gap - one_w, r2y, one_w, row_h);
            let inp_w = (one_btn.x - (bar.x + pad) - gap).max(px(80.0));
            let inp = RectF::new(bar.x + pad, r2y, inp_w, row_h);
            (Some(inp), Some(one_btn), Some(all_btn))
        } else {
            (None, None, None)
        };

        Self {
            bar,
            find_input,
            count_rect,
            prev_btn,
            next_btn,
            toggle_replace_btn,
            close_btn,
            replace_input,
            replace_one_btn,
            replace_all_btn,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_find_bar(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    layout: &FindBarLayout,
    find_field: &TextField,
    replace_field: &TextField,
    find_focused: bool,
    replace_focused: bool,
    match_count: usize,
    active_match: Option<usize>,
    hovered: Option<&Hit>,
    pressed: Option<&Hit>,
    strings: &NotesStrings,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = (10.0 * s).round();
    canvas.drop_shadow(layout.bar, radius, 12.0 * s, 4.0 * s, with_alpha(0x00_000000, 0.12));
    let bg = if tokens.dark { 0xFF_28282C } else { 0xFF_F7F6F3 };
    canvas.fill_rounded_rect(layout.bar, radius, bg);
    canvas.stroke_rounded_rect_specular(
        layout.bar,
        radius,
        if tokens.dark { 0x44_FFFFFF } else { 0xCC_FFFFFF },
        if tokens.dark { 0x1A_FFFFFF } else { 0x1F_000000 },
    );

    draw_text_input(
        canvas,
        text,
        layout.find_input,
        find_field,
        strings.find_placeholder,
        TextInputLook {
            focused: find_focused,
            ..TextInputLook::default()
        },
        tokens,
        s,
    );

    let count_text = if match_count == 0 {
        strings.find_no_matches.to_string()
    } else {
        let cur = active_match.map_or(0, |i| i + 1);
        fill(strings.find_match_count, &[&cur, &match_count])
    };
    text.draw_text_centered(
        canvas,
        &count_text,
        layout.count_rect,
        FontFace::Regular,
        (11.0 * s).round(),
        tokens.muted,
    );

    let draw_btn = |canvas: &mut Canvas<'_>,
                    text: &mut TextEngine,
                    rect: RectF,
                    label: &str,
                    hit: Hit,
                    enabled: bool,
                    accent: bool| {
        let over = hovered == Some(&hit);
        let held = pressed == Some(&hit) && over;
        let fill_col = if accent && enabled {
            palette.selection_row
        } else if held && enabled {
            with_alpha(tokens.primary, 0.18)
        } else if over && enabled {
            with_alpha(tokens.primary, 0.10)
        } else {
            with_alpha(tokens.primary, 0.05)
        };
        let fg = if !enabled {
            with_alpha(tokens.muted, 0.45)
        } else if accent {
            palette.selection_row_ink
        } else {
            tokens.primary
        };
        canvas.fill_rounded_rect(rect, (6.0 * s).round(), fill_col);
        text.draw_text_centered(canvas, label, rect, FontFace::Semibold, (11.5 * s).round(), fg);
    };

    let has_matches = match_count > 0;
    draw_btn(canvas, text, layout.prev_btn, "‹", Hit::FindPrev, has_matches, false);
    draw_btn(canvas, text, layout.next_btn, "›", Hit::FindNext, has_matches, false);
    draw_btn(
        canvas,
        text,
        layout.toggle_replace_btn,
        if layout.replace_input.is_some() { "▴" } else { "▾" },
        Hit::FindToggleReplace,
        true,
        layout.replace_input.is_some(),
    );
    draw_btn(canvas, text, layout.close_btn, "×", Hit::FindClose, true, false);

    if let (Some(rep_r), Some(one_r), Some(all_r)) = (
        layout.replace_input,
        layout.replace_one_btn,
        layout.replace_all_btn,
    ) {
        draw_text_input(
            canvas,
            text,
            rep_r,
            replace_field,
            strings.replace_placeholder,
            TextInputLook {
                focused: replace_focused,
                ..TextInputLook::default()
            },
            tokens,
            s,
        );
        draw_btn(
            canvas,
            text,
            one_r,
            strings.find_replace,
            Hit::ReplaceOne,
            has_matches,
            true,
        );
        draw_btn(
            canvas,
            text,
            all_r,
            strings.find_replace_all,
            Hit::ReplaceAll,
            has_matches,
            false,
        );
    }
}

/// Floating `Ctrl+K` Link sheet geometry.
#[derive(Debug, Clone, Default)]
pub(super) struct LinkModalLayout {
    pub panel: RectF,
    pub input: RectF,
    pub apply_btn: RectF,
    pub remove_btn: RectF,
    pub cancel_btn: RectF,
}

impl LinkModalLayout {
    pub(super) fn compute(editor_rect: RectF, scale: f32) -> Self {
        let px = |d: f32| (d * scale.max(0.5)).round();
        let w = px(360.0).min((editor_rect.width - px(32.0)).max(px(240.0)));
        let h = px(92.0);
        let x = (editor_rect.center_x() - w * 0.5).round();
        let y = (editor_rect.y + px(84.0)).round();
        let pad = px(12.0);
        let gap = px(8.0);
        let input = RectF::new(x + pad, y + pad, w - pad * 2.0, px(28.0));
        let by = input.bottom() + px(12.0);
        let bh = px(26.0);
        let apply_w = px(88.0);
        let btn_w = px(72.0);
        let apply_btn = RectF::new(x + w - pad - apply_w, by, apply_w, bh);
        let cancel_btn = RectF::new(apply_btn.x - gap - btn_w, by, btn_w, bh);
        let remove_btn = RectF::new(x + pad, by, btn_w, bh);
        Self {
            panel: RectF::new(x, y, w, h),
            input,
            apply_btn,
            remove_btn,
            cancel_btn,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_link_modal(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    layout: &LinkModalLayout,
    field: &TextField,
    has_existing_link: bool,
    hovered: Option<&Hit>,
    strings: &NotesStrings,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = (14.0 * s).round();
    canvas.drop_shadow(layout.panel, radius, 18.0 * s, 8.0 * s, with_alpha(0x00_000000, 0.24));
    let bg = if tokens.dark { 0xFF_2A2A2E } else { 0xFF_FAF9F6 };
    canvas.fill_rounded_rect(layout.panel, radius, bg);
    canvas.stroke_rounded_rect_specular(
        layout.panel,
        radius,
        if tokens.dark { 0x55_FFFFFF } else { 0xCC_FFFFFF },
        if tokens.dark { 0x1A_FFFFFF } else { 0x26_000000 },
    );

    draw_text_input(
        canvas,
        text,
        layout.input,
        field,
        strings.link_placeholder,
        TextInputLook {
            focused: true,
            ..TextInputLook::default()
        },
        tokens,
        s,
    );

    let can_apply = !field.text().trim().is_empty();
    let r = (7.0 * s).round();

    if has_existing_link {
        let over = hovered == Some(&Hit::LinkRemove);
        canvas.fill_rounded_rect(
            layout.remove_btn,
            r,
            with_alpha(tokens.destructive, if over { 0.20 } else { 0.10 }),
        );
        text.draw_text_centered(
            canvas,
            strings.link_remove,
            layout.remove_btn,
            FontFace::Semibold,
            (11.5 * s).round(),
            tokens.destructive,
        );
    }

    let c_over = hovered == Some(&Hit::LinkCancel);
    canvas.fill_rounded_rect(
        layout.cancel_btn,
        r,
        with_alpha(tokens.primary, if c_over { 0.12 } else { 0.06 }),
    );
    text.draw_text_centered(
        canvas,
        strings.cancel,
        layout.cancel_btn,
        FontFace::Regular,
        (11.5 * s).round(),
        tokens.primary,
    );

    canvas.fill_rounded_rect(
        layout.apply_btn,
        r,
        if can_apply {
            palette.selection_row
        } else {
            with_alpha(tokens.primary, 0.08)
        },
    );
    text.draw_text_centered(
        canvas,
        strings.link_apply,
        layout.apply_btn,
        FontFace::Semibold,
        (11.5 * s).round(),
        if can_apply {
            palette.selection_row_ink
        } else {
            tokens.muted
        },
    );
}

/// Floating autocomplete popup triggered by typing `>>` inside the editor.
#[derive(Debug, Clone)]
pub(super) struct LinkSuggestState {
    pub block_idx: usize,
    pub trigger_char: usize,
    pub end_char: usize,
    pub candidates: Vec<(NoteId, String)>,
    pub selected_idx: usize,
    pub anchor: (f32, f32),
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_link_suggest_popup(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    state: &LinkSuggestState,
    window_w: f32,
    window_h: f32,
    strings: &NotesStrings,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    if state.candidates.is_empty() {
        return;
    }
    let px = |d: f32| (d * s).round();
    let row_h = px(26.0);
    let hdr_h = px(20.0);
    let pad = px(6.0);
    let w = px(240.0);
    let visible = state.candidates.len().min(6);
    let h = pad + hdr_h + visible as f32 * row_h + pad;
    let x = state.anchor.0.clamp(px(12.0), (window_w - w - px(12.0)).max(px(12.0)));
    let y = state.anchor.1.min((window_h - h - px(12.0)).max(px(12.0)));
    let panel = RectF::new(x, y, w, h);
    let radius = (10.0 * s).round();

    canvas.drop_shadow(panel, radius, 16.0 * s, 6.0 * s, with_alpha(0x00_000000, 0.22));
    let bg = if tokens.dark { 0xFF_2B2B30 } else { 0xFF_FAF9F6 };
    canvas.fill_rounded_rect(panel, radius, bg);
    canvas.stroke_rounded_rect_specular(
        panel,
        radius,
        if tokens.dark { 0x55_FFFFFF } else { 0xCC_FFFFFF },
        if tokens.dark { 0x1A_FFFFFF } else { 0x26_000000 },
    );

    text.draw_text_in_rect(
        canvas,
        strings.link_notes_section,
        RectF::new(x + px(12.0), y + pad, w - px(24.0), hdr_h),
        FontFace::Semibold,
        (10.5 * s).round(),
        tokens.muted,
    );
    let mut ry = y + pad + hdr_h;
    for (idx, (_, title)) in state.candidates.iter().take(visible).enumerate() {
        let rr = RectF::new(x + pad, ry, w - pad * 2.0, row_h);
        let active = idx == state.selected_idx;
        if active {
            canvas.fill_rounded_rect(rr, (6.0 * s).round(), palette.selection_row);
        }
        let fg = if active {
            palette.selection_row_ink
        } else {
            tokens.primary
        };
        text.draw_text_in_rect(
            canvas,
            title,
            RectF::new(rr.x + px(8.0), rr.y, rr.width - px(16.0), rr.height),
            FontFace::Regular,
            (12.0 * s).round(),
            fg,
        );
        ry += row_h;
    }
}

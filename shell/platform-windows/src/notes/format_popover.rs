//! Floating Liquid Glass `Aa` formatting popover for Mako Notes (Bloco 4).
//!
//! Renders paragraph styles, inline toggles (B/I/U/S/Mono), divider/link actions, lists & indent,
//! alignment, and the 6 Apple Notes highlight swatches + Clear, with full rest/hover/pressed/
//! selected/disabled/focus states and damped-spring open/close motion.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use notes_core::{HighlightColor, ParagraphKind, TextAlign, TextStyle};
use shell_core::i18n::NotesStrings;

use super::rich_view::{NotesPalette, highlight_argb};

/// Actions emitted by controls inside the `Aa` formatting popover.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FormatAction {
    Paragraph(ParagraphKind),
    ToggleBold,
    ToggleItalic,
    ToggleUnderline,
    ToggleStrike,
    Align(TextAlign),
    Indent,
    Outdent,
    Highlight(Option<HighlightColor>),
    InsertDivider,
    OpenLink,
}

#[derive(Debug, Clone)]
pub(super) struct PopoverItem {
    pub action: FormatAction,
    pub rect: RectF,
    pub label: String,
    pub selected: bool,
    pub enabled: bool,
    pub swatch: Option<u32>,
    pub clear_swatch: bool,
    pub face: FontFace,
}

/// Complete pixel-space geometry of the `Aa` formatting popover.
#[derive(Debug, Clone, Default)]
pub(super) struct FormatPopoverLayout {
    pub panel: RectF,
    pub items: Vec<PopoverItem>,
}

impl FormatPopoverLayout {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn compute(
        anchor: RectF,
        window_w: f32,
        window_h: f32,
        scale: f32,
        strings: &NotesStrings,
        active_kind: ParagraphKind,
        active_align: TextAlign,
        active_style: &TextStyle,
        has_selection: bool,
        dark: bool,
    ) -> Self {
        let s = scale.max(0.5);
        let px = |d: f32| (d * s).round();
        let pad = px(12.0);
        let gap = px(6.0);
        let row_h = px(28.0);
        let panel_w = px(340.0).min((window_w - px(24.0)).max(px(240.0)));
        let inner_w = panel_w - pad * 2.0;

        // 5 rows: Title/Heading/Sub/Body/Mono/Quote, B/I/U/S/Div/Link, Lists+Indent, Align+Swatches.
        let r1_h = px(56.0); // 2×3 paragraph grid
        let panel_h = pad + r1_h + gap + row_h + gap + row_h + gap + row_h + gap + row_h + pad;

        let x = (anchor.center_x() - panel_w * 0.5)
            .clamp(px(12.0), (window_w - panel_w - px(12.0)).max(px(12.0)))
            .round();
        let y = (anchor.bottom() + px(8.0))
            .min((window_h - panel_h - px(12.0)).max(px(12.0)))
            .round();
        let panel = RectF::new(x, y, panel_w, panel_h);
        let mut items = Vec::with_capacity(28);
        let mut cy = y + pad;

        // Row 1: Paragraph style 2×3 grid.
        let p_defs = [
            (ParagraphKind::Title, strings.format_title, FontFace::Bold),
            (ParagraphKind::Heading, strings.format_heading, FontFace::Bold),
            (ParagraphKind::Subheading, strings.format_subheading, FontFace::Semibold),
            (ParagraphKind::Body, strings.format_body, FontFace::Regular),
            (ParagraphKind::Code, strings.format_mono, FontFace::Mono),
            (ParagraphKind::Quote, strings.format_quote, FontFace::Italic),
        ];
        let cols3 = 3;
        let p_w = ((inner_w - gap * (cols3 - 1) as f32) / cols3 as f32).floor();
        let p_h = ((r1_h - gap) * 0.5).floor();
        for (i, (kind, label, face)) in p_defs.into_iter().enumerate() {
            let col = i % cols3;
            let row = i / cols3;
            let rx = x + pad + col as f32 * (p_w + gap);
            let ry = cy + row as f32 * (p_h + gap);
            items.push(PopoverItem {
                action: FormatAction::Paragraph(kind),
                rect: RectF::new(rx, ry, p_w, p_h),
                label: label.to_string(),
                selected: active_kind == kind,
                enabled: true,
                swatch: None,
                clear_swatch: false,
                face,
            });
        }
        cy += r1_h + gap;

        // Row 2: Inline styles B / I / U / S + Divider / Link.
        let inline_w = ((inner_w - gap * 5.0) / 6.0).floor();
        let inline_defs = [
            (FormatAction::ToggleBold, "B", active_style.bold, has_selection, FontFace::Bold),
            (FormatAction::ToggleItalic, "I", active_style.italic, has_selection, FontFace::Italic),
            (FormatAction::ToggleUnderline, "U", active_style.underline, has_selection, FontFace::Regular),
            (FormatAction::ToggleStrike, "S", active_style.strikethrough, has_selection, FontFace::Regular),
            (FormatAction::InsertDivider, "—", false, true, FontFace::Semibold),
            (FormatAction::OpenLink, "↗", active_style.link.is_some(), true, FontFace::Semibold),
        ];
        for (i, (action, label, selected, enabled, face)) in inline_defs.into_iter().enumerate() {
            items.push(PopoverItem {
                action,
                rect: RectF::new(x + pad + i as f32 * (inline_w + gap), cy, inline_w, row_h),
                label: label.to_string(),
                selected,
                enabled,
                swatch: None,
                clear_swatch: false,
                face,
            });
        }
        cy += row_h + gap;

        // Row 3: Lists & indent.
        let list_w = ((inner_w - gap * 5.0) / 6.0).floor();
        let list_defs = [
            (
                FormatAction::Paragraph(ParagraphKind::BulletList { indent: 0 }),
                "•",
                matches!(active_kind, ParagraphKind::BulletList { .. }),
            ),
            (
                FormatAction::Paragraph(ParagraphKind::DashedList { indent: 0 }),
                "–",
                matches!(active_kind, ParagraphKind::DashedList { .. }),
            ),
            (
                FormatAction::Paragraph(ParagraphKind::NumberedList { indent: 0 }),
                "1.",
                matches!(active_kind, ParagraphKind::NumberedList { .. }),
            ),
            (
                FormatAction::Paragraph(ParagraphKind::Checklist {
                    indent: 0,
                    checked: false,
                }),
                "✓",
                active_kind.is_checklist(),
            ),
            (FormatAction::Outdent, "⇤", false),
            (FormatAction::Indent, "⇥", false),
        ];
        for (i, (action, label, selected)) in list_defs.into_iter().enumerate() {
            let enabled = match action {
                FormatAction::Outdent => active_kind.is_list() && active_kind.indent() > 0,
                FormatAction::Indent => active_kind.is_list() && active_kind.indent() < 6,
                _ => true,
            };
            items.push(PopoverItem {
                action,
                rect: RectF::new(x + pad + i as f32 * (list_w + gap), cy, list_w, row_h),
                label: label.to_string(),
                selected,
                enabled,
                swatch: None,
                clear_swatch: false,
                face: FontFace::Semibold,
            });
        }
        cy += row_h + gap;

        // Row 4: Alignment segmented pills (Left / Center / Right).
        let al_w = ((inner_w - gap * 2.0) / 3.0).floor();
        let al_defs = [
            (TextAlign::Left, strings.format_align_left),
            (TextAlign::Center, strings.format_align_center),
            (TextAlign::Right, strings.format_align_right),
        ];
        for (i, (align, label)) in al_defs.into_iter().enumerate() {
            items.push(PopoverItem {
                action: FormatAction::Align(align),
                rect: RectF::new(x + pad + i as f32 * (al_w + gap), cy, al_w, row_h),
                label: label.to_string(),
                selected: active_align == align,
                enabled: true,
                swatch: None,
                clear_swatch: false,
                face: FontFace::Regular,
            });
        }
        cy += row_h + gap;

        // Row 5: Highlight color swatches (Yellow, Purple, Pink, Orange, Mint, Blue + Clear).
        let sw_count = 7usize;
        let sw_d = px(22.0);
        let sw_gap = ((inner_w - sw_d * sw_count as f32) / (sw_count - 1) as f32).max(px(4.0));
        let sw_y = cy + ((row_h - sw_d) * 0.5).round();
        for (i, color) in HighlightColor::ALL.into_iter().enumerate() {
            let argb = highlight_argb(color, dark) | 0xFF00_0000;
            items.push(PopoverItem {
                action: FormatAction::Highlight(Some(color)),
                rect: RectF::new(x + pad + i as f32 * (sw_d + sw_gap), sw_y, sw_d, sw_d),
                label: String::new(),
                selected: active_style.highlight == Some(color),
                enabled: has_selection,
                swatch: Some(argb),
                clear_swatch: false,
                face: FontFace::Regular,
            });
        }
        items.push(PopoverItem {
            action: FormatAction::Highlight(None),
            rect: RectF::new(
                x + pad + 6.0 * (sw_d + sw_gap),
                sw_y,
                sw_d,
                sw_d,
            ),
            label: "×".to_string(),
            selected: active_style.highlight.is_none() && has_selection,
            enabled: has_selection,
            swatch: None,
            clear_swatch: true,
            face: FontFace::Semibold,
        });

        Self { panel, items }
    }

    pub(super) fn hit_test(&self, x: f32, y: f32) -> Option<FormatAction> {
        self.items
            .iter()
            .find(|it| it.enabled && it.rect.contains(x, y))
            .map(|it| it.action)
    }

    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        self.panel.contains(x, y)
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_format_popover(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    layout: &FormatPopoverLayout,
    hovered: Option<FormatAction>,
    pressed: Option<FormatAction>,
    focused: Option<FormatAction>,
    progress: f32,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.01 {
        return;
    }
    let radius = (14.0 * s).round();
    let offset_y = (1.0 - p) * (-8.0 * s);
    let panel = RectF::new(
        layout.panel.x,
        layout.panel.y + offset_y,
        layout.panel.width,
        layout.panel.height,
    );

    // Drop shadow + crisp floating card + specular rim (opaque when settled to prevent text ghosting without GPU blur).
    canvas.drop_shadow(panel, radius, 18.0 * s, 8.0 * s, with_alpha(0x00_000000, 0.20 * p));
    let bg = if tokens.dark { 0xFF_2A2A2E } else { 0xFF_FAF9F6 };
    let bg_alpha = if p >= 0.98 { 1.0 } else { p };
    canvas.fill_rounded_rect(panel, radius, with_alpha(bg, bg_alpha));
    let rim_top = if tokens.dark { 0x55_FFFFFF } else { 0xE6_FFFFFF };
    let rim_bot = if tokens.dark { 0x22_FFFFFF } else { 0x24_000000 };
    canvas.stroke_rounded_rect_specular(
        panel,
        radius,
        with_alpha(rim_top, p),
        with_alpha(rim_bot, p),
    );

    let pill_r = (7.0 * s).round();
    for item in &layout.items {
        let r = RectF::new(item.rect.x, item.rect.y + offset_y, item.rect.width, item.rect.height);
        let is_hover = hovered == Some(item.action);
        let is_press = pressed == Some(item.action) && is_hover;
        let is_focus = focused == Some(item.action);

        if let Some(swatch) = item.swatch {
            let alpha = if item.enabled { p } else { p * 0.35 };
            canvas.fill_circle(r.center_x(), r.center_y(), r.width * 0.5, with_alpha(swatch, alpha));
            if item.selected {
                canvas.focus_ring(r, r.width * 0.5, with_alpha(palette.accent, p), s);
            } else if is_hover && item.enabled {
                canvas.focus_ring(r, r.width * 0.5, with_alpha(tokens.primary, 0.4 * p), s);
            }
            if is_focus {
                canvas.focus_ring(r, r.width * 0.5, with_alpha(tokens.blue, p), s);
            }
            continue;
        }

        if item.clear_swatch {
            let bg_c = if is_press {
                with_alpha(tokens.primary, 0.18 * p)
            } else if is_hover && item.enabled {
                with_alpha(tokens.primary, 0.11 * p)
            } else {
                with_alpha(tokens.primary, 0.05 * p)
            };
            canvas.fill_circle(r.center_x(), r.center_y(), r.width * 0.5, bg_c);
            let ink = with_alpha(tokens.secondary, if item.enabled { p } else { p * 0.35 });
            text.draw_text_centered(canvas, &item.label, r, item.face, (13.0 * s).round(), ink);
            if is_focus {
                canvas.focus_ring(r, r.width * 0.5, with_alpha(tokens.blue, p), s);
            }
            continue;
        }

        let fill = if item.selected {
            with_alpha(palette.selection_row, p)
        } else if is_press && item.enabled {
            with_alpha(tokens.primary, 0.18 * p)
        } else if is_hover && item.enabled {
            with_alpha(tokens.primary, 0.10 * p)
        } else if tokens.dark {
            with_alpha(0xFF_FFFFFF, 0.06 * p)
        } else {
            with_alpha(0xFF_000000, 0.045 * p)
        };
        canvas.fill_rounded_rect(r, pill_r, fill);

        let fg = if !item.enabled {
            with_alpha(tokens.muted, 0.45 * p)
        } else if item.selected {
            with_alpha(palette.selection_row_ink, p)
        } else {
            with_alpha(tokens.primary, p)
        };
        let size = (11.5 * s).round().max(9.0);
        text.draw_text_centered(canvas, &item.label, r, item.face, size, fg);

        if is_focus {
            canvas.focus_ring(r, pill_r, with_alpha(tokens.blue, 0.85 * p), s);
        }
    }
}

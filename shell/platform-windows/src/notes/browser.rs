//! Global Attachments Browser (`Ctrl+3`) showing Photos, Documents, PDFs, Audio, Drawings,
//! and Websites collected across all non-deleted, non-locked notes.

use std::collections::HashMap;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use notes_core::{AttachmentKind, BlockKind, Note, NoteId};
use shell_core::IconBitmap;
use shell_core::i18n::NotesStrings;

use super::attachments::format_size;
use super::rich_view::NotesPalette;

/// Filter tabs inside the Attachments Browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum AttachmentTab {
    #[default]
    Photos,
    Documents,
    Pdfs,
    Audio,
    Drawings,
    Links,
}

impl AttachmentTab {
    pub(super) const ALL: [Self; 6] = [
        Self::Photos,
        Self::Documents,
        Self::Pdfs,
        Self::Audio,
        Self::Drawings,
        Self::Links,
    ];

    pub(super) fn label(self, s: &NotesStrings) -> &'static str {
        match self {
            Self::Photos => s.att_photos,
            Self::Documents => s.att_documents,
            Self::Pdfs => s.att_pdfs,
            Self::Audio => s.att_audio,
            Self::Drawings => s.att_drawings,
            Self::Links => s.att_links,
        }
    }
}

/// One indexed item rendered in the Attachments Browser grid.
#[derive(Debug, Clone)]
pub(super) struct BrowserEntry {
    pub note_id: NoteId,
    pub note_title: String,
    pub title: String,
    pub subtitle: String,
    pub badge: String,
    pub cache_key: Option<String>,
}

/// Collects every matching item from non-deleted, non-locked notes.
pub(super) fn collect_browser_entries(notes: &[Note], tab: AttachmentTab) -> Vec<BrowserEntry> {
    let mut out = Vec::new();
    for note in notes {
        if note.is_deleted() || note.locked {
            continue;
        }
        let note_title = note.title.clone();
        for block in &note.doc.blocks {
            match (&block.kind, tab) {
                (BlockKind::Attachment(att), AttachmentTab::Photos)
                    if matches!(att.kind, AttachmentKind::Image | AttachmentKind::Video) =>
                {
                    out.push(BrowserEntry {
                        note_id: note.id,
                        note_title: note_title.clone(),
                        title: att.display_name.clone(),
                        subtitle: format_size(att.size_bytes),
                        badge: if att.kind == AttachmentKind::Image { "IMG" } else { "VID" }.into(),
                        cache_key: Some(att.file_name.clone()),
                    });
                }
                (BlockKind::Attachment(att), AttachmentTab::Pdfs)
                    if att.kind == AttachmentKind::Pdf =>
                {
                    out.push(BrowserEntry {
                        note_id: note.id,
                        note_title: note_title.clone(),
                        title: att.display_name.clone(),
                        subtitle: format_size(att.size_bytes),
                        badge: "PDF".into(),
                        cache_key: None,
                    });
                }
                (BlockKind::Attachment(att), AttachmentTab::Documents)
                    if matches!(att.kind, AttachmentKind::Document | AttachmentKind::Other) =>
                {
                    out.push(BrowserEntry {
                        note_id: note.id,
                        note_title: note_title.clone(),
                        title: att.display_name.clone(),
                        subtitle: format_size(att.size_bytes),
                        badge: "DOC".into(),
                        cache_key: None,
                    });
                }
                (BlockKind::Audio(aud), AttachmentTab::Audio) => {
                    out.push(BrowserEntry {
                        note_id: note.id,
                        note_title: note_title.clone(),
                        title: aud.title.clone(),
                        subtitle: format!("{}s", aud.duration_ms / 1000),
                        badge: "AUD".into(),
                        cache_key: None,
                    });
                }
                (BlockKind::Drawing(_), AttachmentTab::Drawings) => {
                    out.push(BrowserEntry {
                        note_id: note.id,
                        note_title: note_title.clone(),
                        title: note_title.clone(),
                        subtitle: String::new(),
                        badge: "INK".into(),
                        cache_key: None,
                    });
                }
                (BlockKind::LinkCard(card), AttachmentTab::Links) => {
                    out.push(BrowserEntry {
                        note_id: note.id,
                        note_title: note_title.clone(),
                        title: card.title.clone().unwrap_or_else(|| card.url.clone()),
                        subtitle: card.site_name.clone().unwrap_or_else(|| card.url.clone()),
                        badge: "WEB".into(),
                        cache_key: None,
                    });
                }
                _ => {}
            }
        }
    }
    out
}

/// Computes tab button rects and card rects for the full-width Attachments Browser.
pub(super) struct BrowserLayout {
    pub tabs: Vec<(AttachmentTab, RectF)>,
    pub cards: Vec<(NoteId, RectF)>,
    pub grid_viewport: RectF,
}

impl BrowserLayout {
    pub(super) fn compute(
        pane: RectF,
        entries: &[BrowserEntry],
        strings: &NotesStrings,
        s: f32,
    ) -> Self {
        let px = |d: f32| (d * s).round();
        let mut tx = pane.x + px(18.0);
        let ty = pane.y + px(54.0);
        let th = px(26.0);
        let mut tabs = Vec::with_capacity(6);
        for tab in AttachmentTab::ALL {
            let label = tab.label(strings);
            let tw = px((label.chars().count() as f32 * 6.8 + 20.0).max(56.0));
            tabs.push((tab, RectF::new(tx, ty, tw, th)));
            tx += tw + px(6.0);
        }

        let grid_top = ty + th + px(16.0);
        let grid_viewport = RectF::new(pane.x, grid_top, pane.width, (pane.bottom() - grid_top).max(1.0));
        let pad = px(18.0);
        let gap = px(14.0);
        let avail_w = (grid_viewport.width - pad * 2.0).max(px(180.0));
        let cols = ((avail_w + gap) / (px(196.0) + gap)).floor().max(2.0) as usize;
        let cw = ((avail_w - gap * (cols - 1) as f32) / cols as f32).floor();
        let ch = px(142.0);
        let mut cards = Vec::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            cards.push((
                e.note_id,
                RectF::new(
                    grid_viewport.x + pad + col as f32 * (cw + gap),
                    grid_viewport.y + pad + row as f32 * (ch + gap),
                    cw,
                    ch,
                ),
            ));
        }
        Self {
            tabs,
            cards,
            grid_viewport,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_attachments_browser(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    pane: RectF,
    header_left: f32,
    layout: &BrowserLayout,
    active_tab: AttachmentTab,
    entries: &[BrowserEntry],
    thumbs: &HashMap<String, Option<IconBitmap>>,
    strings: &NotesStrings,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    let px = |d: f32| (d * s).round();
    let bg = if tokens.dark { 0xFF_1E1E20 } else { 0xFF_FFFFFF };
    canvas.fill_rect(pane, bg);

    text.draw_text_in_rect(
        canvas,
        strings.sidebar_attachments,
        RectF::new(header_left, pane.y + px(16.0), (pane.right() - header_left - px(18.0)).max(60.0), px(26.0)),
        FontFace::Bold,
        (17.0 * s).round(),
        tokens.primary,
    );

    for (tab, rect) in &layout.tabs {
        let active = *tab == active_tab;
        canvas.fill_rounded_rect(
            *rect,
            rect.height * 0.5,
            if active {
                palette.selection_row
            } else {
                with_alpha(tokens.primary, 0.06)
            },
        );
        text.draw_text_centered(
            canvas,
            tab.label(strings),
            *rect,
            if active { FontFace::Semibold } else { FontFace::Regular },
            (11.5 * s).round(),
            if active {
                palette.selection_row_ink
            } else {
                tokens.primary
            },
        );
    }

    canvas.fill_rect(
        RectF::new(pane.x + px(18.0), layout.grid_viewport.y - s.round().max(1.0), pane.width - px(36.0), s.round().max(1.0)),
        tokens.separator,
    );

    let mut sub = canvas.with_clip(ClipRect::from_rect_f(layout.grid_viewport));
    if entries.is_empty() {
        text.draw_text_centered(
            &mut sub,
            strings.empty_no_notes,
            layout.grid_viewport,
            FontFace::Semibold,
            (13.5 * s).round(),
            tokens.muted,
        );
        return;
    }

    for (entry, (_, rect)) in entries.iter().zip(layout.cards.iter()) {
        let r = px(10.0);
        let card_bg = if tokens.dark { 0xFF_26262A } else { 0xFF_F7F6F3 };
        sub.drop_shadow(*rect, r, 8.0 * s, 3.0 * s, with_alpha(0x00_000000, 0.08));
        sub.fill_rounded_rect(*rect, r, card_bg);
        sub.stroke_rounded_rect_specular(
            *rect,
            r,
            if tokens.dark { 0x33_FFFFFF } else { 0xDD_FFFFFF },
            if tokens.dark { 0x1A_FFFFFF } else { 0x1A_000000 },
        );

        let preview_h = rect.height - px(52.0);
        let preview_r = RectF::new(rect.x + px(8.0), rect.y + px(8.0), rect.width - px(16.0), preview_h);
        if let Some(bmp) = entry
            .cache_key
            .as_deref()
            .and_then(|k| thumbs.get(k))
            .and_then(Option::as_ref)
        {
            sub.fill_rounded_rect(preview_r, px(7.0), with_alpha(tokens.primary, 0.05));
            let iw = bmp.width.max(1) as f32;
            let ih = bmp.height.max(1) as f32;
            let k = (preview_r.width / iw).min(preview_r.height / ih);
            let dw = (iw * k).round();
            let dh = (ih * k).round();
            let dst = RectF::new(
                preview_r.x + ((preview_r.width - dw) * 0.5).round(),
                preview_r.y + ((preview_r.height - dh) * 0.5).round(),
                dw,
                dh,
            );
            sub.blit_bitmap_rounded(bmp, dst, px(6.0), 1.0);
        } else {
            sub.fill_rounded_rect(preview_r, px(7.0), with_alpha(palette.accent, 0.14));
            text.draw_text_centered(
                &mut sub,
                &entry.badge,
                preview_r,
                FontFace::Bold,
                (16.0 * s).round(),
                palette.accent,
            );
        }

        let tx = rect.x + px(10.0);
        let tw = rect.width - px(20.0);
        text.draw_text_in_rect(
            &mut sub,
            &entry.title,
            RectF::new(tx, rect.bottom() - px(38.0), tw, px(17.0)),
            FontFace::Semibold,
            (11.5 * s).round(),
            tokens.primary,
        );
        let meta = if entry.subtitle.is_empty() {
            entry.note_title.clone()
        } else {
            format!("{} · {}", entry.note_title, entry.subtitle)
        };
        text.draw_text_in_rect(
            &mut sub,
            &meta,
            RectF::new(tx, rect.bottom() - px(21.0), tw, px(15.0)),
            FontFace::Regular,
            (10.5 * s).round(),
            tokens.muted,
        );
    }
}

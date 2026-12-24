//! Multi-line word-wrapped rich block layout, hit-testing, and Canvas renderer for Mako Notes.
//!
//! Renders Title, Heading, Subheading, Body, Quote, Code, Lists, Checklists (with interactive
//! circle hit targets), Dividers, inline highlights, `#tags`, links, selection, and caret.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, SpanDecoration, TextEngine};
use mako_ui::tokens::ThemeTokens;
use notes_core::{
    AttachmentDisplaySize, AttachmentKind, BlockKind, DocPos, DocSelection, DrawingShape,
    HighlightColor, LinkTarget, MathLineResult, MathMode, NoteDoc, NoteId, ParagraphKind, Span,
    Stroke, StrokeId, TextAlign, TextStyle, detect_urls, extract_tags,
};
use shell_core::{IconBitmap, next_cluster_char_offset, text_clusters};

/// A single styled fragment placed on a wrapped visual line.
#[derive(Debug, Clone)]
pub(super) struct VisualRun {
    pub char_start: usize,
    pub char_end: usize,
    pub text: String,
    pub face: FontFace,
    pub style: TextStyle,
    pub is_tag: bool,
    pub detected_url: Option<String>,
    pub x: f32,
    pub width: f32,
}

/// One wrapped visual line belonging to a document block.
#[derive(Debug, Clone)]
pub(super) struct VisualLine {
    pub block_idx: usize,
    pub char_start: usize,
    pub char_end: usize,
    pub y: f32,
    pub height: f32,
    pub baseline_y: f32,
    pub text_x: f32,
    pub font_px: f32,
    pub runs: Vec<VisualRun>,
}

/// Geometry for a rendered native Table block (cells, divider resize handles, +row/+col pills).
#[derive(Debug, Clone)]
pub(super) struct TableVisual {
    pub block_idx: usize,
    pub rows: usize,
    pub cols: usize,
    pub rect: RectF,
    /// Row-major cell rectangles (`rows * cols`) in document-space.
    pub cells: Vec<RectF>,
    /// Column divider hit rects (`cols - 1`) in document-space.
    pub col_dividers: Vec<RectF>,
    pub add_row_btn: RectF,
    pub add_col_btn: RectF,
}

impl TableVisual {
    pub(super) fn cell_rect(&self, row: usize, col: usize) -> Option<RectF> {
        if row < self.rows && col < self.cols {
            self.cells.get(row * self.cols + col).copied()
        } else {
            None
        }
    }
}

/// Document-space hit target rects for an inline audio recording card.
#[derive(Debug, Clone)]
pub(super) struct AudioVisual {
    pub block_idx: usize,
    pub block_id: u64,
    pub play_btn: RectF,
    pub speed_btn: RectF,
    pub export_btn: RectF,
    pub waveform_rect: RectF,
}

/// Optional live audio playback context drawn on inline audio cards.
pub(super) struct AudioRenderCtx<'a> {
    pub playing_block_id: Option<u64>,
    pub progress: f32,
    pub current_ms: u64,
    pub speed: f32,
    pub transcript_note: &'a str,
    pub export_label: &'a str,
}

/// Per-block hit target metadata (interactive checkboxes, collapse chevrons, tables, audio).
#[derive(Debug, Clone)]
pub(super) struct BlockVisual {
    pub block_idx: usize,
    pub rect: RectF,
    pub checkbox_rect: Option<RectF>,
    pub chevron_rect: Option<RectF>,
    pub collapsed: bool,
    pub table: Option<TableVisual>,
    pub audio: Option<AudioVisual>,
}

/// Complete wrapped layout of the active note inside the editor viewport.
#[derive(Debug, Clone, Default)]
pub(super) struct DocLayout {
    pub lines: Vec<VisualLine>,
    pub blocks: Vec<BlockVisual>,
    pub content_height: f32,
}

/// Semantic accent palette for Mako Notes (yellow/amber classic or Mako global accent).
#[derive(Debug, Clone, Copy)]
pub(super) struct NotesPalette {
    pub accent: u32,
    pub selection_row: u32,
    pub selection_row_ink: u32,
    pub selection_text_bg: u32,
    pub caret: u32,
    pub tag_ink: u32,
    pub link_ink: u32,
}

impl NotesPalette {
    pub(super) fn from_tokens(tokens: &ThemeTokens, use_notes_yellow: bool) -> Self {
        if use_notes_yellow {
            if tokens.dark {
                Self {
                    accent: 0xFF_E0B524,
                    selection_row: 0xFF_8F6E11,
                    selection_row_ink: 0xFF_FFFFFF,
                    selection_text_bg: 0x66_E0B524,
                    caret: 0xFF_FFD60A,
                    tag_ink: 0xFF_F5C836,
                    link_ink: 0xFF_EAB927,
                }
            } else {
                Self {
                    accent: 0xFF_C79200,
                    selection_row: 0xFF_FDE896,
                    selection_row_ink: 0xFF_1D1D22,
                    selection_text_bg: 0x77_FFD60A,
                    caret: 0xFF_C79200,
                    tag_ink: 0xFF_B07D00,
                    link_ink: 0xFF_B07D00,
                }
            }
        } else {
            Self {
                accent: tokens.blue,
                selection_row: tokens.blue_row,
                selection_row_ink: 0xFF_FFFFFF,
                selection_text_bg: with_alpha(tokens.blue, 0.28),
                caret: tokens.blue,
                tag_ink: tokens.blue,
                link_ink: tokens.blue,
            }
        }
    }
}

pub(super) fn highlight_argb(color: HighlightColor, dark: bool) -> u32 {
    match (color, dark) {
        (HighlightColor::Yellow, false) => 0x66_FFD60A,
        (HighlightColor::Yellow, true) => 0x44_FFD60A,
        (HighlightColor::Purple, false) => 0x44_AF52DE,
        (HighlightColor::Purple, true) => 0x55_BF5AF2,
        (HighlightColor::Pink, false) => 0x44_FF2D55,
        (HighlightColor::Pink, true) => 0x55_FF375F,
        (HighlightColor::Orange, false) => 0x44_FF9500,
        (HighlightColor::Orange, true) => 0x55_FF9F0A,
        (HighlightColor::Mint, false) => 0x44_00C7BE,
        (HighlightColor::Mint, true) => 0x55_63E6E2,
        (HighlightColor::Blue, false) => 0x3D_007AFF,
        (HighlightColor::Blue, true) => 0x55_0A84FF,
    }
}

fn face_for_block(kind: ParagraphKind, style: &TextStyle) -> FontFace {
    if style.mono || kind == ParagraphKind::Code {
        return FontFace::Mono;
    }
    let is_heading = matches!(kind, ParagraphKind::Title | ParagraphKind::Heading);
    let is_sub = kind == ParagraphKind::Subheading;
    let is_quote = kind == ParagraphKind::Quote;
    match (style.bold || is_heading || is_sub, style.italic || is_quote) {
        (true, true) => FontFace::BoldItalic,
        (true, false) => {
            if is_heading || style.bold {
                FontFace::Bold
            } else {
                FontFace::Semibold
            }
        }
        (false, true) => FontFace::Italic,
        (false, false) => FontFace::Regular,
    }
}

fn font_dip_for_block(kind: ParagraphKind) -> f32 {
    match kind {
        ParagraphKind::Title => 23.0,
        ParagraphKind::Heading => 17.0,
        ParagraphKind::Subheading => 15.0,
        ParagraphKind::Code => 12.5,
        _ => 13.5,
    }
}

fn line_height_ratio(kind: ParagraphKind) -> f32 {
    match kind {
        ParagraphKind::Title => 1.28,
        ParagraphKind::Heading => 1.32,
        ParagraphKind::Subheading => 1.35,
        ParagraphKind::Code => 1.48,
        _ => 1.46,
    }
}

/// Computes wrapped visual layout for every visible block of `doc`.
pub(super) fn layout_doc(
    doc: &NoteDoc,
    text: &mut TextEngine,
    origin_x: f32,
    origin_y: f32,
    max_width: f32,
    s: f32,
) -> DocLayout {
    let mut layout = DocLayout::default();
    let visible = doc.visible_block_indices();
    let mut cursor_y = origin_y;
    let mut numbered_idx = 0usize;

    for block_idx in visible {
        let Some(block) = doc.blocks.get(block_idx) else {
            continue;
        };
        let BlockKind::Text {
            kind,
            align,
            collapsed,
            spans,
        } = &block.kind
        else {
            let (h, table_vis, audio_vis) = match &block.kind {
                BlockKind::Divider => ((22.0 * s).round(), None, None),
                BlockKind::Table(tbl) => {
                    let rows = tbl.row_count().max(1);
                    let cols = tbl.col_count().max(1);
                    let row_h = (30.0 * s).round();
                    let table_w = (max_width - (26.0 * s).round()).max(120.0);
                    let tbl_h = row_h * rows as f32;
                    let total_weight: f32 = tbl.col_widths.iter().sum::<f32>().max(0.01);
                    let mut col_xs = Vec::with_capacity(cols + 1);
                    let mut cx = origin_x;
                    col_xs.push(cx);
                    for cw in tbl.col_widths.iter().take(cols) {
                        cx += table_w * (*cw / total_weight);
                        col_xs.push(cx.round());
                    }
                    if let Some(last) = col_xs.last_mut() {
                        *last = origin_x + table_w;
                    }
                    let mut cells = Vec::with_capacity(rows * cols);
                    for r in 0..rows {
                        let ry = cursor_y + (6.0 * s).round() + r as f32 * row_h;
                        for c in 0..cols {
                            let x0 = col_xs[c];
                            let x1 = col_xs[c + 1];
                            cells.push(RectF::new(x0, ry, (x1 - x0).max(20.0), row_h));
                        }
                    }
                    let tbl_top = cursor_y + (6.0 * s).round();
                    let mut col_dividers = Vec::with_capacity(cols.saturating_sub(1));
                    for dx in col_xs.iter().take(cols).skip(1) {
                        col_dividers.push(RectF::new(*dx - 4.0 * s, tbl_top, 8.0 * s, tbl_h));
                    }
                    let add_col_btn = RectF::new(
                        origin_x + table_w + (6.0 * s).round(),
                        tbl_top,
                        (18.0 * s).round(),
                        tbl_h,
                    );
                    let add_row_btn = RectF::new(
                        origin_x,
                        tbl_top + tbl_h + (4.0 * s).round(),
                        table_w,
                        (16.0 * s).round(),
                    );
                    let vis = TableVisual {
                        block_idx,
                        rows,
                        cols,
                        rect: RectF::new(origin_x, tbl_top, table_w, tbl_h),
                        cells,
                        col_dividers,
                        add_row_btn,
                        add_col_btn,
                    };
                    (tbl_h + (28.0 * s).round(), Some(vis), None)
                }
                BlockKind::Drawing(d) => ((d.height * s).min(240.0 * s).round(), None, None),
                BlockKind::Attachment(att) => {
                    let h = if att.kind == AttachmentKind::Image {
                        match att.inline_size {
                            AttachmentDisplaySize::Large => (220.0 * s).round(),
                            AttachmentDisplaySize::Small => (116.0 * s).round(),
                        }
                    } else {
                        (64.0 * s).round()
                    };
                    (h, None, None)
                }
                BlockKind::Audio(_) => {
                    let px = |d: f32| (d * s).round();
                    let h = px(112.0);
                    let card_y = cursor_y + px(4.0);
                    let card_h = h - px(8.0);
                    let play_side = px(32.0);
                    let play_btn = RectF::new(origin_x + px(12.0), card_y + px(12.0), play_side, play_side);
                    let export_w = px(82.0);
                    let export_h = px(22.0);
                    let export_btn = RectF::new(
                        origin_x + max_width - px(12.0) - export_w,
                        card_y + px(16.0),
                        export_w,
                        export_h,
                    );
                    let speed_w = px(44.0);
                    let speed_btn = RectF::new(
                        export_btn.x - px(6.0) - speed_w,
                        card_y + px(16.0),
                        speed_w,
                        export_h,
                    );
                    let waveform_rect = RectF::new(
                        origin_x + px(12.0),
                        card_y + px(52.0),
                        (max_width - px(24.0)).max(60.0),
                        px(28.0),
                    );
                    let _ = card_h;
                    let vis = AudioVisual {
                        block_idx,
                        block_id: block.id,
                        play_btn,
                        speed_btn,
                        export_btn,
                        waveform_rect,
                    };
                    (h, None, Some(vis))
                }
                BlockKind::LinkCard(_) => ((74.0 * s).round(), None, None),
                _ => ((44.0 * s).round(), None, None),
            };
            layout.blocks.push(BlockVisual {
                block_idx,
                rect: RectF::new(origin_x, cursor_y, max_width, h),
                checkbox_rect: None,
                chevron_rect: None,
                collapsed: false,
                table: table_vis,
                audio: audio_vis,
            });
            cursor_y += h + (4.0 * s).round();
            numbered_idx = 0;
            continue;
        };

        if matches!(kind, ParagraphKind::NumberedList { .. }) {
            numbered_idx += 1;
        } else {
            numbered_idx = 0;
        }
        let _ = numbered_idx;

        let top_pad = match kind {
            ParagraphKind::Title => (2.0 * s).round(),
            ParagraphKind::Heading => (14.0 * s).round(),
            ParagraphKind::Subheading => (10.0 * s).round(),
            ParagraphKind::Code | ParagraphKind::Quote => (6.0 * s).round(),
            _ => (2.0 * s).round(),
        };
        cursor_y += top_pad;

        let indent_px = (f32::from(kind.indent()) * 20.0 * s).round();
        let gutter = match kind {
            ParagraphKind::Checklist { .. } => (24.0 * s).round(),
            ParagraphKind::BulletList { .. }
            | ParagraphKind::DashedList { .. }
            | ParagraphKind::NumberedList { .. } => (18.0 * s).round(),
            ParagraphKind::Quote => (14.0 * s).round(),
            ParagraphKind::Code => (12.0 * s).round(),
            _ => 0.0,
        };
        let text_x = origin_x + indent_px + gutter;
        let wrap_w = (max_width - indent_px - gutter - if *kind == ParagraphKind::Code { 12.0 * s } else { 0.0 }).max(60.0);
        let font_px = (font_dip_for_block(*kind) * s).round().max(9.0);
        let line_h = (font_px * line_height_ratio(*kind)).round();

        let block_start_y = cursor_y;
        let full_text: String = spans.iter().map(|sp| sp.text.as_str()).collect();
        let tag_ranges = find_tag_char_ranges(&full_text);
        let url_ranges = find_url_char_ranges(&full_text);

        let flat_spans = flatten_spans_with_tags(spans, &tag_ranges, &url_ranges, *kind);
        let wrapped = wrap_styled_spans(&flat_spans, text, text_x, wrap_w, font_px, line_h, block_idx);

        if wrapped.is_empty() {
            layout.lines.push(VisualLine {
                block_idx,
                char_start: 0,
                char_end: 0,
                y: cursor_y,
                height: line_h,
                baseline_y: cursor_y + (font_px * 0.90).round(),
                text_x,
                font_px,
                runs: Vec::new(),
            });
            cursor_y += line_h;
        } else {
            for mut line in wrapped {
                let line_w: f32 = line.runs.iter().map(|r| r.width).sum();
                let shift = match *align {
                    TextAlign::Left => 0.0,
                    TextAlign::Center => ((wrap_w - line_w) * 0.5).max(0.0).round(),
                    TextAlign::Right => (wrap_w - line_w).max(0.0).round(),
                };
                if shift > 0.0 {
                    line.text_x += shift;
                    for run in &mut line.runs {
                        run.x += shift;
                    }
                }
                line.y = cursor_y;
                line.baseline_y = cursor_y + (font_px * 0.90).round();
                cursor_y += line.height;
                layout.lines.push(line);
            }
        }

        let checkbox_rect = kind.is_checklist().then(|| {
            let side = (15.0 * s).round();
            RectF::new(
                origin_x + indent_px + (2.0 * s).round(),
                block_start_y + ((line_h - side) * 0.5).round(),
                side,
                side,
            )
        });
        let chevron_rect = kind.collapsible_level().map(|_| {
            let side = (16.0 * s).round();
            RectF::new(
                origin_x - (22.0 * s).round(),
                block_start_y + ((line_h - side) * 0.5).round(),
                side,
                side,
            )
        });

        let bot_pad = match kind {
            ParagraphKind::Title => (8.0 * s).round(),
            ParagraphKind::Heading | ParagraphKind::Subheading => (4.0 * s).round(),
            ParagraphKind::Code | ParagraphKind::Quote => (6.0 * s).round(),
            _ => (2.0 * s).round(),
        };
        layout.blocks.push(BlockVisual {
            block_idx,
            rect: RectF::new(origin_x, block_start_y, max_width, cursor_y - block_start_y),
            checkbox_rect,
            chevron_rect,
            collapsed: *collapsed,
            table: None,
            audio: None,
        });
        cursor_y += bot_pad;
    }

    layout.content_height = (cursor_y - origin_y).max(0.0);
    layout
}

/// Maps a document-space point `(x, y)` (already adjusted for scroll) to a [`DocPos`].
pub(super) fn hit_test_pos(layout: &DocLayout, text: &mut TextEngine, x: f32, y: f32) -> DocPos {
    if layout.lines.is_empty() {
        return DocPos::new(0, 0);
    }
    let line = if y < layout.lines[0].y {
        &layout.lines[0]
    } else if let Some(found) = layout.lines.iter().find(|l| y >= l.y && y < l.y + l.height) {
        found
    } else {
        layout.lines.last().unwrap()
    };

    if x <= line.text_x || line.runs.is_empty() {
        return DocPos::new(line.block_idx, line.char_start);
    }
    for run in &line.runs {
        if x < run.x + run.width {
            let offsets = text.measure_char_offsets(&run.text, run.face, line.font_px);
            let rel = x - run.x;
            let mut best = 0usize;
            for cluster in text_clusters(&run.text) {
                let x0 = offsets.get(cluster.char_start).copied().unwrap_or(0.0);
                let x1 = offsets.get(cluster.char_end).copied().unwrap_or(run.width);
                let mid = (x0 + x1) * 0.5;
                if rel >= mid {
                    best = cluster.char_end;
                } else {
                    break;
                }
            }
            return DocPos::new(line.block_idx, run.char_start + best);
        }
    }
    DocPos::new(line.block_idx, line.char_end)
}

/// Finds the screen rect of the caret at `pos` inside `layout`.
pub(super) fn caret_rect(
    layout: &DocLayout,
    text: &mut TextEngine,
    pos: DocPos,
    scroll_y: f32,
) -> Option<RectF> {
    let line = layout
        .lines
        .iter()
        .find(|l| l.block_idx == pos.block_idx && pos.char_offset >= l.char_start && pos.char_offset <= l.char_end)
        .or_else(|| layout.lines.iter().rfind(|l| l.block_idx == pos.block_idx))?;

    let mut x = line.text_x;
    for run in &line.runs {
        if pos.char_offset <= run.char_start {
            x = run.x;
            break;
        }
        if pos.char_offset <= run.char_end {
            let local = pos.char_offset - run.char_start;
            let offsets = text.measure_char_offsets(&run.text, run.face, line.font_px);
            let dx = offsets.get(local).copied().unwrap_or(run.width);
            x = run.x + dx;
            break;
        }
        x = run.x + run.width;
    }
    Some(RectF::new(
        x.round(),
        (line.y - scroll_y + 2.0).round(),
        1.5,
        (line.height - 4.0).max(10.0),
    ))
}

/// Returns the hyperlink target under document-space point `(x, y)` (already scroll-adjusted).
pub(super) fn link_at(layout: &DocLayout, x: f32, y: f32) -> Option<LinkTarget> {
    let line = layout
        .lines
        .iter()
        .find(|l| y >= l.y && y < l.y + l.height)?;
    for run in &line.runs {
        if x >= run.x && x <= run.x + run.width {
            if let Some(ref link) = run.style.link {
                return Some(link.clone());
            }
            if let Some(ref url) = run.detected_url {
                return Some(LinkTarget::Url(url.clone()));
            }
        }
    }
    None
}

/// Optional live overlay state drawn over the active Markup canvas.
pub(super) struct DrawingOverlayCtx<'a> {
    pub active_block_idx: Option<usize>,
    pub active_stroke: Option<&'a Stroke>,
    pub active_shape: Option<&'a DrawingShape>,
    pub lasso_poly: &'a [(f32, f32)],
    pub selected_ids: &'a [StrokeId],
}

/// Renders the note document inside `viewport`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_doc<'n>(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    doc: &NoteDoc,
    layout: &DocLayout,
    viewport: RectF,
    scroll_y: f32,
    selection: DocSelection,
    show_caret: bool,
    find_matches: &[(DocPos, DocPos)],
    active_match: Option<usize>,
    hover_heading_idx: Option<usize>,
    active_table_cell: Option<(usize, usize, usize)>,
    math_mode: MathMode,
    math_results: &[MathLineResult],
    thumbs: &std::collections::HashMap<String, Option<IconBitmap>>,
    drawing_bitmaps: &std::collections::HashMap<u64, IconBitmap>,
    drawing_overlay: DrawingOverlayCtx<'_>,
    audio_ctx: AudioRenderCtx<'_>,
    note_title_fn: &dyn Fn(NoteId) -> Option<&'n str>,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    let mut sub = canvas.with_clip(ClipRect::from_rect_f(viewport));
    let (sel_start, sel_end) = selection.ordered();
    let has_sel = sel_start != sel_end;

    // 1. Block backgrounds (Code, Quote bar, Divider, Checkboxes).
    let mut numbered_counter = 0usize;
    let mut prev_block_kind: Option<ParagraphKind> = None;
    for bv in &layout.blocks {
        let top = bv.rect.y - scroll_y;
        let bot = top + bv.rect.height;
        if bot < viewport.y - 24.0 || top > viewport.bottom() + 24.0 {
            continue;
        }
        let Some(block) = doc.blocks.get(bv.block_idx) else {
            continue;
        };
        let draw_rect = RectF::new(bv.rect.x, top, bv.rect.width, bv.rect.height);

        match &block.kind {
            BlockKind::Divider => {
                let ly = (top + bv.rect.height * 0.5).round();
                sub.fill_rect(
                    RectF::new(draw_rect.x, ly, draw_rect.width, s.round().max(1.0)),
                    tokens.separator,
                );
            }
            BlockKind::Attachment(att) => {
                let card_r = (10.0 * s).round();
                let card_bg = if tokens.dark { 0xFF_26262A } else { 0xFF_F7F6F3 };
                let card = RectF::new(draw_rect.x, top + (4.0 * s).round(), draw_rect.width, (draw_rect.height - (8.0 * s).round()).max(28.0));
                if att.kind == AttachmentKind::Image
                    && let Some(bmp) = thumbs.get(&att.file_name).and_then(Option::as_ref)
                {
                    let iw = bmp.width.max(1) as f32;
                    let ih = bmp.height.max(1) as f32;
                    let k = (card.width / iw).min(card.height / ih);
                    let dst = RectF::new(card.x, card.y, (iw * k).round(), (ih * k).round());
                    sub.fill_rounded_rect(dst, card_r, card_bg);
                    sub.blit_bitmap_rounded(bmp, dst, card_r, 1.0);
                    sub.stroke_rounded_rect_specular(
                        dst,
                        card_r,
                        if tokens.dark { 0x33_FFFFFF } else { 0xDD_FFFFFF },
                        if tokens.dark { 0x1A_FFFFFF } else { 0x1A_000000 },
                    );
                } else {
                    sub.fill_rounded_rect(card, card_r, card_bg);
                    sub.stroke_rounded_rect_specular(
                        card,
                        card_r,
                        if tokens.dark { 0x33_FFFFFF } else { 0xEE_FFFFFF },
                        if tokens.dark { 0x1A_FFFFFF } else { 0x1E_000000 },
                    );
                    let badge = match att.kind {
                        AttachmentKind::Image => "IMG",
                        AttachmentKind::Pdf => "PDF",
                        AttachmentKind::Video => "VID",
                        AttachmentKind::Audio => "AUD",
                        AttachmentKind::Document => "DOC",
                        AttachmentKind::Other => "FILE",
                    };
                    let icon_side = (40.0 * s).round();
                    let icon_r = RectF::new(
                        card.x + (10.0 * s).round(),
                        card.center_y() - icon_side * 0.5,
                        icon_side,
                        icon_side,
                    );
                    sub.fill_rounded_rect(icon_r, (8.0 * s).round(), with_alpha(palette.accent, 0.18));
                    text.draw_text_centered(&mut sub, badge, icon_r, FontFace::Bold, (11.0 * s).round(), palette.accent);

                    let tx = icon_r.right() + (12.0 * s).round();
                    let tw = (card.right() - tx - (12.0 * s).round()).max(20.0);
                    text.draw_text_in_rect(
                        &mut sub,
                        &att.display_name,
                        RectF::new(tx, card.center_y() - (16.0 * s).round(), tw, (18.0 * s).round()),
                        FontFace::Semibold,
                        (12.5 * s).round(),
                        tokens.primary,
                    );
                    let meta = super::attachments::format_size(att.size_bytes);
                    text.draw_text_in_rect(
                        &mut sub,
                        &meta,
                        RectF::new(tx, card.center_y() + (2.0 * s).round(), tw, (15.0 * s).round()),
                        FontFace::Regular,
                        (11.0 * s).round(),
                        tokens.muted,
                    );
                }
            }
            BlockKind::LinkCard(card_meta) => {
                let card_r = (10.0 * s).round();
                let card_bg = if tokens.dark { 0xFF_26262A } else { 0xFF_F7F6F3 };
                let card = RectF::new(draw_rect.x, top + (4.0 * s).round(), draw_rect.width, (draw_rect.height - (8.0 * s).round()).max(36.0));
                sub.fill_rounded_rect(card, card_r, card_bg);
                sub.stroke_rounded_rect_specular(
                    card,
                    card_r,
                    if tokens.dark { 0x33_FFFFFF } else { 0xEE_FFFFFF },
                    if tokens.dark { 0x1A_FFFFFF } else { 0x1E_000000 },
                );
                let icon_side = (44.0 * s).round();
                let icon_r = RectF::new(card.x + (10.0 * s).round(), card.center_y() - icon_side * 0.5, icon_side, icon_side);
                sub.fill_rounded_rect(icon_r, (8.0 * s).round(), with_alpha(palette.accent, 0.16));
                text.draw_text_centered(&mut sub, "WEB", icon_r, FontFace::Bold, (10.5 * s).round(), palette.accent);

                let tx = icon_r.right() + (12.0 * s).round();
                let tw = (card.right() - tx - (12.0 * s).round()).max(20.0);
                let title = card_meta.title.as_deref().unwrap_or(&card_meta.url);
                let sub_txt = card_meta.site_name.as_deref().unwrap_or(&card_meta.url);
                text.draw_text_in_rect(
                    &mut sub,
                    title,
                    RectF::new(tx, card.y + (10.0 * s).round(), tw, (18.0 * s).round()),
                    FontFace::Semibold,
                    (12.5 * s).round(),
                    tokens.primary,
                );
                text.draw_text_in_rect(
                    &mut sub,
                    sub_txt,
                    RectF::new(tx, card.y + (29.0 * s).round(), tw, (15.0 * s).round()),
                    FontFace::Regular,
                    (11.0 * s).round(),
                    palette.link_ink,
                );
                if let Some(ref desc) = card_meta.description {
                    text.draw_text_in_rect(
                        &mut sub,
                        desc,
                        RectF::new(tx, card.y + (45.0 * s).round(), tw, (15.0 * s).round()),
                        FontFace::Regular,
                        (10.5 * s).round(),
                        tokens.muted,
                    );
                }
            }
            BlockKind::Audio(meta) => {
                if let Some(ref av) = bv.audio {
                    let px = |d: f32| (d * s).round();
                    let card_r = px(12.0);
                    let card = RectF::new(
                        draw_rect.x,
                        top + px(4.0),
                        draw_rect.width,
                        (draw_rect.height - px(8.0)).max(80.0),
                    );
                    let card_bg = if tokens.dark { 0xFF_26262A } else { 0xFF_F7F6F3 };
                    sub.fill_rounded_rect(card, card_r, card_bg);
                    sub.stroke_rounded_rect_specular(
                        card,
                        card_r,
                        if tokens.dark { 0x33_FFFFFF } else { 0xEE_FFFFFF },
                        if tokens.dark { 0x1A_FFFFFF } else { 0x1E_000000 },
                    );

                    let is_playing = audio_ctx.playing_block_id == Some(block.id);
                    let prog = if is_playing {
                        audio_ctx.progress.clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let pb = RectF::new(av.play_btn.x, av.play_btn.y - scroll_y, av.play_btn.width, av.play_btn.height);
                    sub.fill_circle(
                        pb.center_x(),
                        pb.center_y(),
                        pb.width * 0.5,
                        if is_playing { palette.accent } else { with_alpha(palette.accent, 0.18) },
                    );
                    let icon_col = if is_playing {
                        if tokens.dark { 0xFF_1D1D22 } else { 0xFF_FFFFFF }
                    } else {
                        palette.accent
                    };
                    let cx = pb.center_x();
                    let cy = pb.center_y();
                    if is_playing {
                        let bw = px(3.0).max(2.0);
                        let bh = px(11.0);
                        sub.fill_rounded_rect(RectF::new(cx - px(4.0), cy - bh * 0.5, bw, bh), 1.0, icon_col);
                        sub.fill_rounded_rect(RectF::new(cx + px(1.5), cy - bh * 0.5, bw, bh), 1.0, icon_col);
                    } else {
                        // Crisp SDF play triangle.
                        let tri_r = px(7.0);
                        sub.fill_sdf(
                            RectF::new(cx - tri_r, cy - tri_r, tri_r * 2.0, tri_r * 2.0),
                            icon_col,
                            |x, y| {
                                let lx = (x - (cx - px(3.5))) / px(10.0).max(1.0);
                                let ly = (y - cy).abs() / px(6.0).max(1.0);
                                if lx < 0.0 {
                                    -lx * px(10.0)
                                } else {
                                    (ly - (1.0 - lx) * 1.05).max(lx - 1.0) * px(6.0)
                                }
                            },
                        );
                    }

                    let tx = pb.right() + px(10.0);
                    let speed_r = RectF::new(av.speed_btn.x, av.speed_btn.y - scroll_y, av.speed_btn.width, av.speed_btn.height);
                    let export_r = RectF::new(av.export_btn.x, av.export_btn.y - scroll_y, av.export_btn.width, av.export_btn.height);
                    let tw = (speed_r.x - tx - px(8.0)).max(40.0);
                    text.draw_text_in_rect(
                        &mut sub,
                        &meta.title,
                        RectF::new(tx, card.y + px(10.0), tw, px(18.0)),
                        FontFace::Semibold,
                        px(12.5),
                        tokens.primary,
                    );
                    let time_str = if is_playing {
                        format!(
                            "{} / {}",
                            super::audio::format_duration_ms(audio_ctx.current_ms),
                            super::audio::format_duration_ms(meta.duration_ms),
                        )
                    } else {
                        super::audio::format_duration_ms(meta.duration_ms)
                    };
                    text.draw_text_in_rect(
                        &mut sub,
                        &time_str,
                        RectF::new(tx, card.y + px(28.0), tw, px(16.0)),
                        FontFace::Regular,
                        px(11.0),
                        tokens.muted,
                    );

                    // Speed & Export pills.
                    let pill_bg = with_alpha(tokens.primary, 0.07);
                    sub.fill_rounded_rect(speed_r, speed_r.height * 0.5, pill_bg);
                    let sp_lbl = if (audio_ctx.speed - 1.25).abs() < 0.01 {
                        "1.25×"
                    } else if (audio_ctx.speed - 1.5).abs() < 0.01 {
                        "1.5×"
                    } else if (audio_ctx.speed - 2.0).abs() < 0.01 {
                        "2×"
                    } else {
                        "1×"
                    };
                    text.draw_text_centered(&mut sub, sp_lbl, speed_r, FontFace::Semibold, px(10.5), tokens.primary);
                    sub.fill_rounded_rect(export_r, export_r.height * 0.5, pill_bg);
                    text.draw_text_centered(&mut sub, audio_ctx.export_label, export_r, FontFace::Semibold, px(10.0), tokens.primary);

                    // Waveform peaks (played bars in amber/accent, remaining muted).
                    let wf = RectF::new(av.waveform_rect.x, av.waveform_rect.y - scroll_y, av.waveform_rect.width, av.waveform_rect.height);
                    let n = meta.peaks.len().max(24);
                    let slot = wf.width / n as f32;
                    let bar_w = (slot * 0.56).clamp(1.5, px(4.0));
                    for i in 0..n {
                        let amp = meta
                            .peaks
                            .get(i)
                            .copied()
                            .map_or(28, |p| p.max(18)) as f32
                            / 255.0;
                        let bh = (amp * wf.height).max(px(3.0));
                        let bx = wf.x + i as f32 * slot + (slot - bar_w) * 0.5;
                        let by = wf.center_y() - bh * 0.5;
                        let frac = i as f32 / n as f32;
                        let col = if frac < prog {
                            palette.accent
                        } else {
                            with_alpha(tokens.muted, 0.45)
                        };
                        sub.fill_rounded_rect(RectF::new(bx, by, bar_w, bh), bar_w * 0.5, col);
                    }

                    // Honest transcription placeholder strip.
                    text.draw_text_in_rect(
                        &mut sub,
                        audio_ctx.transcript_note,
                        RectF::new(card.x + px(12.0), card.bottom() - px(20.0), card.width - px(24.0), px(15.0)),
                        FontFace::Regular,
                        px(10.0),
                        tokens.muted,
                    );
                }
            }
            BlockKind::Drawing(d) => {
                let card_r = (12.0 * s).round();
                let card = RectF::new(
                    draw_rect.x,
                    top + (4.0 * s).round(),
                    draw_rect.width,
                    (draw_rect.height - (8.0 * s).round()).max(80.0),
                );
                let is_active = drawing_overlay.active_block_idx == Some(bv.block_idx);
                let bg = if tokens.dark { 0xFF_232327 } else { 0xFF_FCFBF9 };
                sub.fill_rounded_rect(card, card_r, bg);
                if let Some(bmp) = drawing_bitmaps.get(&block.id) {
                    sub.blit_bitmap_rounded(bmp, card, card_r, 1.0);
                }
                super::drawing_canvas::draw_drawing_overlay(
                    &mut sub,
                    text,
                    d,
                    card,
                    is_active.then_some(drawing_overlay.active_stroke).flatten(),
                    is_active.then_some(drawing_overlay.active_shape).flatten(),
                    if is_active { drawing_overlay.lasso_poly } else { &[] },
                    if is_active { drawing_overlay.selected_ids } else { &[] },
                    palette,
                    tokens.dark,
                    s,
                );
                let border_col = if is_active {
                    palette.accent
                } else if tokens.dark {
                    0x2A_FFFFFF
                } else {
                    0x1A_000000
                };
                sub.stroke_rounded_rect_specular(card, card_r, border_col, border_col);
            }
            BlockKind::Table(tbl) => {
                if let Some(ref tv) = bv.table {
                    let tr = RectF::new(tv.rect.x, tv.rect.y - scroll_y, tv.rect.width, tv.rect.height);
                    let tbl_r = (6.0 * s).round();
                    let bg = if tokens.dark { 0xFF_232327 } else { 0xFF_FFFFFF };
                    let hdr_bg = if tokens.dark { 0xFF_2B2B30 } else { 0xFF_F5F4F0 };
                    let border_col = if tokens.dark { 0xFF_3C3C42 } else { 0xFF_D8D6D0 };
                    sub.fill_rounded_rect(tr, tbl_r, bg);
                    // Header row soft tint.
                    if let Some(first_c) = tv.cell_rect(0, 0) {
                        let hr = RectF::new(tr.x, tr.y, tr.width, first_c.height);
                        sub.fill_rounded_rect(hr, tbl_r, hdr_bg);
                    }
                    // Gridlines.
                    let line_w = s.round().max(1.0);
                    for r in 0..tv.rows {
                        for c in 0..tv.cols {
                            let Some(cr_doc) = tv.cell_rect(r, c) else {
                                continue;
                            };
                            let cr = RectF::new(cr_doc.x, cr_doc.y - scroll_y, cr_doc.width, cr_doc.height);
                            if r > 0 && c == 0 {
                                sub.fill_rect(RectF::new(tr.x, cr.y, tr.width, line_w), border_col);
                            }
                            if c > 0 && r == 0 {
                                sub.fill_rect(RectF::new(cr.x, tr.y, line_w, tr.height), border_col);
                            }
                            let is_active = active_table_cell == Some((bv.block_idx, r, c));
                            let cell_text = tbl
                                .rows
                                .get(r)
                                .and_then(|row| row.get(c))
                                .map(notes_core::TableCell::plain_text)
                                .unwrap_or_default();
                            let pad_x = (8.0 * s).round();
                            let txt_r = RectF::new(cr.x + pad_x, cr.y, (cr.width - pad_x * 2.0).max(8.0), cr.height);
                            let face = if r == 0 { FontFace::Semibold } else { FontFace::Regular };
                            text.draw_text_in_rect(&mut sub, &cell_text, txt_r, face, (12.0 * s).round(), tokens.primary);
                            if is_active {
                                sub.focus_ring(cr, (3.0 * s).round(), palette.accent, s);
                                let tw = text.measure_width(&cell_text, face, (12.0 * s).round());
                                let cx = (txt_r.x + tw + 1.0).min(txt_r.right() - 2.0);
                                sub.fill_rect(
                                    RectF::new(cx, cr.y + (6.0 * s).round(), 1.5, cr.height - (12.0 * s).round()),
                                    palette.caret,
                                );
                            }
                        }
                    }
                    sub.stroke_rounded_rect_specular(tr, tbl_r, border_col, border_col);
                    // Subtle +row and +col handles when table is focused.
                    let table_focused = active_table_cell.is_some_and(|(bi, _, _)| bi == bv.block_idx);
                    if table_focused {
                        let ar = RectF::new(
                            tv.add_row_btn.x,
                            tv.add_row_btn.y - scroll_y,
                            tv.add_row_btn.width,
                            tv.add_row_btn.height,
                        );
                        let ac = RectF::new(
                            tv.add_col_btn.x,
                            tv.add_col_btn.y - scroll_y,
                            tv.add_col_btn.width,
                            tv.add_col_btn.height,
                        );
                        let pill_bg = with_alpha(tokens.primary, 0.06);
                        sub.fill_rounded_rect(ar, (4.0 * s).round(), pill_bg);
                        sub.fill_rounded_rect(ac, (4.0 * s).round(), pill_bg);
                        text.draw_text_centered(&mut sub, "+", ar, FontFace::Semibold, (11.5 * s).round(), tokens.muted);
                        text.draw_text_centered(&mut sub, "+", ac, FontFace::Semibold, (11.5 * s).round(), tokens.muted);
                    }
                }
            }
            BlockKind::Text { kind, .. } => {
                if matches!(kind, ParagraphKind::NumberedList { .. }) {
                    numbered_counter = if matches!(prev_block_kind, Some(ParagraphKind::NumberedList { .. })) {
                        numbered_counter + 1
                    } else {
                        1
                    };
                } else {
                    numbered_counter = 0;
                }
                prev_block_kind = Some(*kind);

                match kind {
                    ParagraphKind::Heading | ParagraphKind::Subheading => {
                        if let Some(cv) = bv.chevron_rect
                            && (bv.collapsed || hover_heading_idx == Some(bv.block_idx))
                        {
                            let glyph = if bv.collapsed {
                                super::glyphs::NoteGlyph::ChevronRight
                            } else {
                                super::glyphs::NoteGlyph::ChevronDown
                            };
                            let cm = super::glyphs::mask(glyph, (11.0 * s).round().max(8.0) as u32);
                            sub.blit_centered_mask(
                                &cm,
                                cv.center_x(),
                                cv.center_y() - scroll_y,
                                if bv.collapsed { palette.accent } else { tokens.muted },
                            );
                        }
                    }
                    ParagraphKind::Code => {
                        let bg = if tokens.dark { 0xFF_262629 } else { 0xFF_F3F3F5 };
                        sub.fill_rounded_rect(
                            RectF::new(draw_rect.x, top - 4.0 * s, draw_rect.width, draw_rect.height + 8.0 * s),
                            (6.0 * s).round(),
                            bg,
                        );
                    }
                    ParagraphKind::Quote => {
                        sub.fill_rounded_rect(
                            RectF::new(draw_rect.x, top, (3.0 * s).round().max(2.0), draw_rect.height),
                            (1.5 * s).round(),
                            palette.accent,
                        );
                    }
                    ParagraphKind::Checklist { checked, .. } => {
                        if let Some(cr) = bv.checkbox_rect {
                            let r = RectF::new(cr.x, cr.y - scroll_y, cr.width, cr.height);
                            if *checked {
                                sub.fill_rounded_rect(r, r.width * 0.5, palette.accent);
                                let check_mask = super::glyphs::mask(
                                    super::glyphs::NoteGlyph::Check,
                                    (r.width * 0.72).round().max(8.0) as u32,
                                );
                                sub.blit_centered_mask(
                                    &check_mask,
                                    r.center_x(),
                                    r.center_y(),
                                    if tokens.dark { 0xFF_1D1D22 } else { 0xFF_FFFFFF },
                                );
                            } else {
                                let radius = r.width * 0.5;
                                let stroke = (1.25 * s).max(1.0);
                                let cx = r.center_x();
                                let cy = r.center_y();
                                let mid = radius - stroke * 0.5;
                                let half = stroke * 0.5;
                                let bounds = RectF::new(
                                    r.x - 1.0,
                                    r.y - 1.0,
                                    r.width + 2.0,
                                    r.height + 2.0,
                                );
                                sub.fill_sdf(bounds, tokens.muted, |x, y| {
                                    let dx = x - cx;
                                    let dy = y - cy;
                                    ((dx * dx + dy * dy).sqrt() - mid).abs() - half
                                });
                            }
                        }
                    }
                    ParagraphKind::BulletList { indent } => {
                        let bx = draw_rect.x + (f32::from(*indent) * 20.0 + 6.0) * s;
                        let by = top + (font_dip_for_block(*kind) * s * 0.72);
                        let dot = (4.5 * s).round().max(3.0);
                        sub.fill_rounded_rect(RectF::new(bx, by, dot, dot), dot * 0.5, tokens.secondary);
                    }
                    ParagraphKind::DashedList { indent } => {
                        let bx = draw_rect.x + (f32::from(*indent) * 20.0 + 4.0) * s;
                        let by = top + (font_dip_for_block(*kind) * s * 0.78);
                        sub.fill_rect(RectF::new(bx, by, (8.0 * s).round(), (1.5 * s).max(1.0)), tokens.secondary);
                    }
                    ParagraphKind::NumberedList { indent } => {
                        let label = format!("{numbered_counter}.");
                        let lx = draw_rect.x + f32::from(*indent) * 20.0 * s;
                        let nr = RectF::new(lx, top, (16.0 * s).round(), (20.0 * s).round());
                        text.draw_text_in_rect(
                            &mut sub,
                            &label,
                            nr,
                            FontFace::Regular,
                            (13.0 * s).round(),
                            tokens.secondary,
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    // 2. Wrapped text lines + selection highlight + decorated spans.
    for line in &layout.lines {
        let ly = line.y - scroll_y;
        if ly + line.height < viewport.y - 8.0 || ly > viewport.bottom() + 8.0 {
            continue;
        }
        let baseline_y = line.baseline_y - scroll_y;
        let is_checked = doc
            .blocks
            .get(line.block_idx)
            .and_then(|b| b.paragraph_kind())
            .is_some_and(ParagraphKind::is_checked);

        // Find & Replace match highlights.
        for (mi, &(m_start, m_end)) in find_matches.iter().enumerate() {
            if line.block_idx >= m_start.block_idx
                && line.block_idx <= m_end.block_idx
                && m_end.char_offset > line.char_start
                && m_start.char_offset < line.char_end
            {
                let x0 = x_for_char(line, text, m_start.char_offset.max(line.char_start));
                let x1 = x_for_char(line, text, m_end.char_offset.min(line.char_end));
                if x1 > x0 + 0.5 {
                    let is_active = active_match == Some(mi);
                    let col = if is_active {
                        if tokens.dark {
                            0xFF_8F6E11
                        } else {
                            0xAA_FFD60A
                        }
                    } else if tokens.dark {
                        0x44_E0B524
                    } else {
                        0x44_FFD60A
                    };
                    sub.fill_rounded_rect(
                        RectF::new(
                            x0 - (1.0 * s).round(),
                            ly + (2.0 * s).round(),
                            (x1 - x0) + (2.0 * s).round(),
                            (line.height - 4.0 * s).max(1.0),
                        ),
                        (3.0 * s).round(),
                        col,
                    );
                }
            }
        }

        // Selection background on this line.
        if has_sel && line.block_idx >= sel_start.block_idx && line.block_idx <= sel_end.block_idx {
            let s_from = if line.block_idx == sel_start.block_idx {
                sel_start.char_offset
            } else {
                0
            };
            let s_to = if line.block_idx == sel_end.block_idx {
                sel_end.char_offset
            } else {
                usize::MAX
            };
            if s_to > line.char_start && s_from <= line.char_end {
                let x0 = x_for_char(line, text, s_from.max(line.char_start));
                let x1 = x_for_char(line, text, s_to.min(line.char_end));
                let w = (x1 - x0).max(if line.char_end == line.char_start { 6.0 * s } else { 0.0 });
                if w > 0.5 {
                    sub.fill_rounded_rect(
                        RectF::new(x0, ly + 1.0, w, line.height - 2.0),
                        (3.0 * s).round(),
                        palette.selection_text_bg,
                    );
                }
            }
        }

        // Coalesce consecutive highlighted runs into one smooth marker band per line.
        let mut hl_open: Option<(HighlightColor, f32, f32)> = None;
        let hl_radius = (3.0 * s).round();
        for run in &line.runs {
            match (hl_open, run.style.highlight) {
                (Some((c, x0, _)), Some(next_c)) if c == next_c => {
                    hl_open = Some((c, x0, run.x + run.width));
                }
                (Some((c, x0, x1)), next) => {
                    let pad = (2.0 * s).round();
                    sub.fill_rounded_rect(
                        RectF::new(x0 - pad, ly + (1.0 * s).round(), (x1 - x0) + pad * 2.0, (line.height - 2.0 * s).max(1.0)),
                        hl_radius,
                        highlight_argb(c, tokens.dark),
                    );
                    hl_open = next.map(|nc| (nc, run.x, run.x + run.width));
                }
                (None, Some(nc)) => {
                    hl_open = Some((nc, run.x, run.x + run.width));
                }
                (None, None) => {}
            }
        }
        if let Some((c, x0, x1)) = hl_open {
            let pad = (2.0 * s).round();
            sub.fill_rounded_rect(
                RectF::new(x0 - pad, ly + (1.0 * s).round(), (x1 - x0) + pad * 2.0, (line.height - 2.0 * s).max(1.0)),
                hl_radius,
                highlight_argb(c, tokens.dark),
            );
        }

        for run in &line.runs {
            let is_link = run.style.link.is_some() || run.detected_url.is_some();
            let in_active_match = active_match
                .and_then(|mi| find_matches.get(mi))
                .is_some_and(|&(ms, me)| {
                    line.block_idx >= ms.block_idx
                        && line.block_idx <= me.block_idx
                        && run.char_end > ms.char_offset
                        && run.char_start < me.char_offset
                });
            let color = if in_active_match && tokens.dark {
                0xFF_FFFFFF
            } else if is_checked {
                tokens.muted
            } else if is_link {
                palette.link_ink
            } else if run.is_tag {
                palette.tag_ink
            } else {
                tokens.primary
            };
            let display_text = match &run.style.link {
                Some(LinkTarget::Note(nid)) => note_title_fn(*nid).unwrap_or(run.text.as_str()),
                _ => run.text.as_str(),
            };
            let decor = SpanDecoration {
                underline: run.style.underline || is_link,
                strikethrough: run.style.strikethrough,
                highlight_argb: None,
            };
            text.draw_decorated_span(
                &mut sub,
                display_text,
                run.x,
                baseline_y,
                run.face,
                line.font_px,
                color,
                decor,
            );
        }
    }

    // 2b. Inline Math Notes suggestions (`=` lines).
    if math_mode == MathMode::Suggest {
        for m in math_results {
            let Some(line) = layout
                .lines
                .iter()
                .rev()
                .find(|l| l.block_idx == m.block_idx)
            else {
                continue;
            };
            let end_x = line
                .runs
                .last()
                .map_or(line.text_x, |r| r.x + r.width);
            let hint = format!(" {}", m.formatted);
            let hw = text.measure_width(&hint, FontFace::Semibold, line.font_px) + (10.0 * s).round();
            let ly = line.y - scroll_y;
            let pill = RectF::new(
                end_x + (4.0 * s).round(),
                ly + (1.0 * s).round(),
                hw,
                (line.height - (2.0 * s).round()).max(12.0),
            );
            sub.fill_rounded_rect(pill, (5.0 * s).round(), with_alpha(palette.accent, 0.16));
            text.draw_text_centered(
                &mut sub,
                &hint,
                pill,
                FontFace::Semibold,
                (line.font_px * 0.92).round().max(9.0),
                palette.accent,
            );
        }
    }

    // 3. Caret.
    if show_caret
        && active_table_cell.is_none()
        && selection.is_collapsed()
        && let Some(cr) = caret_rect(layout, text, selection.cursor, scroll_y)
    {
        sub.fill_rect(cr, palette.caret);
    }
}

fn x_for_char(line: &VisualLine, text: &mut TextEngine, target: usize) -> f32 {
    if target <= line.char_start || line.runs.is_empty() {
        return line.text_x;
    }
    let mut x = line.text_x;
    for run in &line.runs {
        if target <= run.char_start {
            return run.x;
        }
        if target <= run.char_end {
            let offsets = text.measure_char_offsets(&run.text, run.face, line.font_px);
            return run.x + offsets.get(target - run.char_start).copied().unwrap_or(run.width);
        }
        x = run.x + run.width;
    }
    x
}

#[derive(Clone)]
struct FlatRun {
    text: String,
    char_start: usize,
    face: FontFace,
    style: TextStyle,
    is_tag: bool,
    detected_url: Option<String>,
}

fn find_url_char_ranges(line: &str) -> Vec<(usize, usize, String)> {
    detect_urls(line)
        .into_iter()
        .map(|u| {
            let c0 = line[..u.start].chars().count();
            let c1 = c0 + line[u.start..u.end].chars().count();
            (c0, c1, u.url)
        })
        .collect()
}

fn find_tag_char_ranges(line: &str) -> Vec<(usize, usize)> {
    let tags = extract_tags(line);
    if tags.is_empty() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let lower = line.to_lowercase();
    for tag in tags {
        let needle = format!("#{tag}");
        let mut from = 0;
        while let Some(pos) = lower[from..].find(&needle) {
            let b0 = from + pos;
            let b1 = b0 + needle.len();
            let c0 = line[..b0].chars().count();
            let c1 = c0 + needle.chars().count();
            ranges.push((c0, c1));
            from = b1;
        }
    }
    ranges.sort_unstable();
    ranges
}

fn flatten_spans_with_tags(
    spans: &[Span],
    tag_ranges: &[(usize, usize)],
    url_ranges: &[(usize, usize, String)],
    kind: ParagraphKind,
) -> Vec<FlatRun> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for span in spans {
        let face = face_for_block(kind, &span.style);
        let len = span.text.chars().count();
        let span_end = offset + len;

        // Collect all split boundaries from tags and autodetected URLs.
        let mut marks: Vec<(usize, usize, bool, Option<String>)> = Vec::new();
        for &(t0, t1) in tag_ranges {
            if t1 > offset && t0 < span_end {
                marks.push((t0.max(offset), t1.min(span_end), true, None));
            }
        }
        for (u0, u1, url) in url_ranges {
            if *u1 > offset && *u0 < span_end {
                marks.push(((*u0).max(offset), (*u1).min(span_end), false, Some(url.clone())));
            }
        }
        marks.sort_by_key(|m| m.0);

        let mut cur = offset;
        for (m0, m1, is_tag, url) in marks {
            if m1 <= cur {
                continue;
            }
            let hi0 = m0.max(cur);
            if hi0 > cur {
                out.push(FlatRun {
                    text: slice_chars(&span.text, cur - offset, hi0 - offset),
                    char_start: cur,
                    face,
                    style: span.style.clone(),
                    is_tag: false,
                    detected_url: None,
                });
            }
            out.push(FlatRun {
                text: slice_chars(&span.text, hi0 - offset, m1 - offset),
                char_start: hi0,
                face,
                style: span.style.clone(),
                is_tag,
                detected_url: url,
            });
            cur = m1;
        }
        if cur < span_end {
            out.push(FlatRun {
                text: slice_chars(&span.text, cur - offset, len),
                char_start: cur,
                face,
                style: span.style.clone(),
                is_tag: false,
                detected_url: None,
            });
        }
        offset = span_end;
    }
    out
}

fn slice_chars(s: &str, c0: usize, c1: usize) -> String {
    s.chars().skip(c0).take(c1.saturating_sub(c0)).collect()
}

fn wrap_styled_spans(
    runs: &[FlatRun],
    text: &mut TextEngine,
    text_x: f32,
    wrap_w: f32,
    font_px: f32,
    line_h: f32,
    block_idx: usize,
) -> Vec<VisualLine> {
    let mut lines = Vec::new();
    let mut cur_runs: Vec<VisualRun> = Vec::new();
    let mut pen_x = text_x;
    let mut line_char_start = 0usize;
    let mut line_char_end = 0usize;

    let flush = |lines: &mut Vec<VisualLine>,
                 cur_runs: &mut Vec<VisualRun>,
                 start: usize,
                 end: usize| {
        if !cur_runs.is_empty() {
            lines.push(VisualLine {
                block_idx,
                char_start: start,
                char_end: end,
                y: 0.0,
                height: line_h,
                baseline_y: 0.0,
                text_x,
                font_px,
                runs: std::mem::take(cur_runs),
            });
        }
    };

    for run in runs {
        let mut word_start = 0usize;
        let chars: Vec<char> = run.text.chars().collect();
        while word_start < chars.len() {
            let is_space = chars[word_start].is_whitespace();
            let mut word_end = word_start + 1;
            while word_end < chars.len() && chars[word_end].is_whitespace() == is_space {
                word_end += 1;
            }
            let chunk: String = chars[word_start..word_end].iter().collect();
            let chunk_w = text.measure_width(&chunk, run.face, font_px);
            let abs_start = run.char_start + word_start;
            let abs_end = run.char_start + word_end;

            if !cur_runs.is_empty() && !is_space && (pen_x - text_x) + chunk_w > wrap_w {
                flush(&mut lines, &mut cur_runs, line_char_start, line_char_end);
                pen_x = text_x;
                line_char_start = abs_start;
            } else if cur_runs.is_empty() {
                line_char_start = abs_start;
            }

            if !is_space && chunk_w > wrap_w && cur_runs.is_empty() {
                // Hard-break ultra-long token (e.g. long URL).
                let offsets = text.measure_char_offsets(&chunk, run.face, font_px);
                let mut i = 0;
                while i < chunk.chars().count() {
                    let base = offsets[i];
                    let mut j = i + 1;
                    while j < offsets.len() && offsets[j] - base <= wrap_w {
                        j += 1;
                    }
                    let min_end = next_cluster_char_offset(&chunk, i).max(i + 1);
                    let take_end = (j - 1).max(min_end);
                    let piece: String = chars[word_start + i..word_start + take_end].iter().collect();
                    let pw = offsets[take_end] - base;
                    cur_runs.push(VisualRun {
                        char_start: abs_start + i,
                        char_end: abs_start + take_end,
                        text: piece,
                        face: run.face,
                        style: run.style.clone(),
                        is_tag: run.is_tag,
                        detected_url: run.detected_url.clone(),
                        x: text_x,
                        width: pw,
                    });
                    flush(&mut lines, &mut cur_runs, abs_start + i, abs_start + take_end);
                    i = take_end;
                }
                pen_x = text_x;
                line_char_start = abs_end;
                line_char_end = abs_end;
                word_start = word_end;
                continue;
            }

            cur_runs.push(VisualRun {
                char_start: abs_start,
                char_end: abs_end,
                text: chunk,
                face: run.face,
                style: run.style.clone(),
                is_tag: run.is_tag,
                detected_url: run.detected_url.clone(),
                x: pen_x,
                width: chunk_w,
            });
            pen_x += chunk_w;
            line_char_end = abs_end;
            word_start = word_end;
        }
    }

    flush(&mut lines, &mut cur_runs, line_char_start, line_char_end);
    lines
}

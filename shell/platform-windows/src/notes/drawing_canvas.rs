//! Vector Markup rasterizer (cached offscreen bitmap) + Liquid Glass floating toolbar
//! and vertical tool popover matching Apple Notes (macOS Tahoe 26, refs. 4 & 5).
//!
//! Completed strokes render into a cached [`IconBitmap`] keyed by `(block_id, revision)` so
//! scrolling and idle cost **0% GPU/CPU**; only the active drag stroke draws live on top.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use notes_core::{
    DrawingData, DrawingShape, DrawingTool, ShapeKind, Stroke, StrokeId, StrokePoint,
};
use shell_core::IconBitmap;
use shell_core::i18n::NotesStrings;

use super::glyphs::{NoteGlyph, mask as glyph_mask};
use super::rich_view::NotesPalette;

/// Seven curated ink color presets (`0xRRGGBB`); index 0 adapts to Light/Dark ink.
pub(super) const MARKUP_COLORS: [u32; 7] = [
    0x1D_1D22, // Ink (rendered white in Dark mode if chosen as default)
    0x6E_6E73, // Graphite
    0xD4_9B00, // Notes Amber
    0xFF_3B30, // Coral Red
    0xFF_9500, // Orange
    0x00_7AFF, // Blue
    0x34_C759, // Green
];

/// Active tool inside the floating Markup toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkupMode {
    Lasso,
    Tool(DrawingTool),
    Shape(ShapeKind),
    TextBox,
    Signature,
}

impl Default for MarkupMode {
    fn default() -> Self {
        Self::Tool(DrawingTool::Monoline)
    }
}

/// Interactive controls inside the floating bottom Markup bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MarkupBarHit {
    Lasso,
    ToolPicker,
    ColorSwatch,
    Shapes,
    TextBox,
    Signature,
    Done,
}

/// Geometry of the centered floating Liquid Glass Markup bar (ref. 5).
#[derive(Debug, Clone)]
pub(super) struct MarkupBarLayout {
    pub bar_rect: RectF,
    pub lasso_btn: RectF,
    pub tool_btn: RectF,
    pub color_btn: RectF,
    pub shapes_btn: RectF,
    pub text_btn: RectF,
    pub sig_btn: RectF,
    pub done_btn: RectF,
}

impl MarkupBarLayout {
    pub(super) fn compute(pane: RectF, s: f32) -> Self {
        let px = |d: f32| (d * s).round();
        let h = px(44.0);
        let pad = px(6.0);
        let btn = px(32.0);
        let tool_w = px(48.0);
        let gap = px(4.0);
        let sep = px(9.0);
        let total_w = pad * 2.0 + btn * 6.0 + tool_w + gap * 5.0 + sep;
        let x = (pane.center_x() - total_w * 0.5).round();
        let y = (pane.bottom() - h - px(16.0)).round();
        let by = y + (h - btn) * 0.5;

        let mut cx = x + pad;
        let lasso_btn = RectF::new(cx, by, btn, btn);
        cx += btn + gap;
        let tool_btn = RectF::new(cx, by, tool_w, btn);
        cx += tool_w + gap;
        let color_btn = RectF::new(cx, by, btn, btn);
        cx += btn + sep;
        let shapes_btn = RectF::new(cx, by, btn, btn);
        cx += btn + gap;
        let text_btn = RectF::new(cx, by, btn, btn);
        cx += btn + gap;
        let sig_btn = RectF::new(cx, by, btn, btn);
        cx += btn + gap;
        let done_btn = RectF::new(cx, by, btn, btn);

        Self {
            bar_rect: RectF::new(x, y, total_w, h),
            lasso_btn,
            tool_btn,
            color_btn,
            shapes_btn,
            text_btn,
            sig_btn,
            done_btn,
        }
    }

    pub(super) fn hit(&self, x: f32, y: f32) -> Option<MarkupBarHit> {
        let items = [
            (self.lasso_btn, MarkupBarHit::Lasso),
            (self.tool_btn, MarkupBarHit::ToolPicker),
            (self.color_btn, MarkupBarHit::ColorSwatch),
            (self.shapes_btn, MarkupBarHit::Shapes),
            (self.text_btn, MarkupBarHit::TextBox),
            (self.sig_btn, MarkupBarHit::Signature),
            (self.done_btn, MarkupBarHit::Done),
        ];
        items
            .into_iter()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, h)| h)
    }
}

/// Geometry of the vertical Liquid Glass tool popover anchored above `tool_btn` (ref. 5).
#[derive(Debug, Clone)]
pub(super) struct MarkupPopoverLayout {
    pub rect: RectF,
    pub widths: Vec<(usize, RectF)>,
    pub tools: Vec<(DrawingTool, RectF)>,
}

impl MarkupPopoverLayout {
    pub(super) fn compute(anchor: RectF, s: f32) -> Self {
        let px = |d: f32| (d * s).round();
        let w = px(188.0);
        let pad = px(8.0);
        let width_h = px(32.0);
        let row_h = px(28.0);
        let gap_top = px(6.0);
        let h = pad * 2.0 + width_h + gap_top + row_h * DrawingTool::ALL.len() as f32;
        let x = (anchor.center_x() - w * 0.5).max(px(12.0)).round();
        let y = (anchor.y - h - px(10.0)).max(px(12.0)).round();

        let seg_w = ((w - pad * 2.0) / 5.0).floor();
        let mut widths = Vec::with_capacity(5);
        for i in 0..5 {
            widths.push((
                i,
                RectF::new(x + pad + seg_w * i as f32, y + pad, seg_w, width_h),
            ));
        }

        let mut ry = y + pad + width_h + gap_top;
        let mut tools = Vec::with_capacity(DrawingTool::ALL.len());
        for tool in DrawingTool::ALL {
            tools.push((tool, RectF::new(x + px(6.0), ry, w - px(12.0), row_h)));
            ry += row_h;
        }

        Self {
            rect: RectF::new(x, y, w, h),
            widths,
            tools,
        }
    }
}

/// Geometry of the inline horizontal color swatch popover above `color_btn`.
#[derive(Debug, Clone)]
pub(super) struct ColorPopoverLayout {
    pub rect: RectF,
    pub swatches: Vec<(u32, RectF)>,
}

impl ColorPopoverLayout {
    pub(super) fn compute(anchor: RectF, s: f32) -> Self {
        let px = |d: f32| (d * s).round();
        let pad = px(8.0);
        let dot = px(22.0);
        let gap = px(6.0);
        let n = MARKUP_COLORS.len();
        let w = pad * 2.0 + dot * n as f32 + gap * (n - 1) as f32;
        let h = pad * 2.0 + dot;
        let x = (anchor.center_x() - w * 0.5).max(px(12.0)).round();
        let y = (anchor.y - h - px(10.0)).max(px(12.0)).round();
        let mut cx = x + pad;
        let mut swatches = Vec::with_capacity(n);
        for col in MARKUP_COLORS {
            swatches.push((col, RectF::new(cx, y + pad, dot, dot)));
            cx += dot + gap;
        }
        Self {
            rect: RectF::new(x, y, w, h),
            swatches,
        }
    }
}

pub(super) fn tool_label(tool: DrawingTool, s: &NotesStrings) -> &'static str {
    match tool {
        DrawingTool::Pen => s.tool_pen,
        DrawingTool::Monoline => s.tool_monoline,
        DrawingTool::Marker => s.tool_marker,
        DrawingTool::Pencil => s.tool_pencil,
        DrawingTool::Crayon => s.tool_crayon,
        DrawingTool::FountainPen => s.tool_fountain_pen,
        DrawingTool::Reed => s.tool_reed,
        DrawingTool::Watercolor => s.tool_watercolor,
        DrawingTool::Eraser => s.tool_eraser,
    }
}

/// Adapts the default dark ink (`0x1D1D22`) to crisp light ink (`0xF2F2F7`) on Dark canvases.
pub(super) fn display_ink(color: u32, dark: bool) -> u32 {
    let rgb = color & 0x00FF_FFFF;
    if dark && rgb == 0x1D_1D22 {
        0xF2_F2F7
    } else if !dark && rgb == 0xF2_F2F7 {
        0x1D_1D22
    } else {
        rgb
    }
}

/// Builds a small default demo signature if the user has not saved one yet.
pub(super) fn default_signature_strokes(origin_x: f32, origin_y: f32, color: u32) -> Vec<Stroke> {
    let pts = [
        (0.0, 26.0, 0.45),
        (10.0, 6.0, 0.72),
        (18.0, 24.0, 0.55),
        (28.0, 10.0, 0.65),
        (38.0, 22.0, 0.50),
        (52.0, 18.0, 0.55),
        (68.0, 20.0, 0.45),
        (92.0, 16.0, 0.35),
    ];
    vec![Stroke {
        id: 0,
        tool: DrawingTool::FountainPen,
        color,
        width: 2.6,
        opacity: 1.0,
        points: pts
            .iter()
            .enumerate()
            .map(|(i, &(dx, dy, p))| StrokePoint::new(origin_x + dx, origin_y + dy, p, (i * 18) as u32))
            .collect(),
    }]
}

/// Rasterizes all completed strokes and shapes of `data` into a cached premultiplied [`IconBitmap`].
pub(super) fn rasterize_drawing(
    data: &DrawingData,
    out_w: u32,
    out_h: u32,
    dark: bool,
) -> IconBitmap {
    let w = out_w.max(16) as usize;
    let h = out_h.max(16) as usize;
    let mut pixels = vec![0u32; w * h];
    let sx = w as f32 / data.width.max(1.0);
    let sy = h as f32 / data.height.max(1.0);
    let scale = sx.min(sy);

    for sh in &data.shapes {
        paint_shape(&mut pixels, w, h, sh, sx, sy, scale, dark);
    }
    for stroke in &data.strokes {
        paint_stroke(&mut pixels, w, h, stroke, sx, sy, scale, dark);
    }

    IconBitmap::new(w as u32, h as u32, pixels)
}

/// Rasterizes a compact square list-card thumbnail of `data` (ref. 4).
pub(super) fn rasterize_thumbnail(data: &DrawingData, side_px: u32, dark: bool) -> IconBitmap {
    let side = side_px.max(24) as usize;
    let bg = if dark { 0xFF_232327 } else { 0xFF_FFFFFF };
    let mut pixels = vec![bg; side * side];
    let pad = (side as f32 * 0.08).max(2.0);
    let avail = (side as f32 - pad * 2.0).max(4.0);
    let k = (avail / data.width.max(1.0)).min(avail / data.height.max(1.0));
    let ox = (side as f32 - data.width * k) * 0.5;
    let oy = (side as f32 - data.height * k) * 0.5;

    let mut inner = vec![0u32; side * side];
    for sh in &data.shapes {
        let shifted = DrawingShape {
            x0: sh.x0 + ox / k,
            y0: sh.y0 + oy / k,
            x1: sh.x1 + ox / k,
            y1: sh.y1 + oy / k,
            ..sh.clone()
        };
        paint_shape(&mut inner, side, side, &shifted, k, k, k, dark);
    }
    for stroke in &data.strokes {
        let mut s2 = stroke.clone();
        s2.translate(ox / k, oy / k);
        paint_stroke(&mut inner, side, side, &s2, k, k, k, dark);
    }
    for (dst, src) in pixels.iter_mut().zip(inner.iter()) {
        if *src != 0 {
            *dst = blend_over(*dst, *src);
        }
    }
    IconBitmap::new(side as u32, side as u32, pixels)
}

/// Draws live text boxes, active stroke preview, lasso polygon, and selection boxes on `canvas`.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_drawing_overlay(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    data: &DrawingData,
    dst: RectF,
    active_stroke: Option<&Stroke>,
    active_shape: Option<&DrawingShape>,
    lasso_poly: &[(f32, f32)],
    selected_ids: &[StrokeId],
    palette: NotesPalette,
    dark: bool,
    s: f32,
) {
    let sx = dst.width / data.width.max(1.0);
    let sy = dst.height / data.height.max(1.0);
    let mut sub = canvas.with_clip(ClipRect::from_rect_f(dst));

    // Vector-crisp text boxes rendered directly over the cached stroke bitmap.
    for tb in &data.text_boxes {
        let tr = RectF::new(
            dst.x + tb.x * sx,
            dst.y + tb.y * sy,
            (tb.width * sx).max(24.0),
            (tb.font_size * 1.6 * sy).max(18.0),
        );
        let col = 0xFF00_0000 | display_ink(tb.color, dark);
        text.draw_text_in_rect(
            &mut sub,
            &tb.text,
            tr,
            FontFace::Semibold,
            (tb.font_size * sy).round().max(9.0),
            col,
        );
    }

    // Active freehand stroke preview (no re-bake of background strokes).
    if let Some(stroke) = active_stroke {
        let col = with_alpha(0xFF00_0000 | display_ink(stroke.color, dark), stroke.opacity);
        let rad = (stroke.width * sx.min(sy) * 0.5).max(0.8);
        for seg in stroke.points.windows(2) {
            draw_line_capsule(
                &mut sub,
                dst.x + seg[0].x * sx,
                dst.y + seg[0].y * sy,
                dst.x + seg[1].x * sx,
                dst.y + seg[1].y * sy,
                rad,
                col,
            );
        }
        if stroke.points.len() == 1 {
            sub.fill_circle(
                dst.x + stroke.points[0].x * sx,
                dst.y + stroke.points[0].y * sy,
                rad,
                col,
            );
        }
    }

    // Active shape preview during drag.
    if let Some(sh) = active_shape {
        let col = 0xFF00_0000 | display_ink(sh.color, dark);
        let w = (sh.width * sx.min(sy)).max(1.2);
        let x0 = dst.x + sh.x0 * sx;
        let y0 = dst.y + sh.y0 * sy;
        let x1 = dst.x + sh.x1 * sx;
        let y1 = dst.y + sh.y1 * sy;
        match sh.kind {
            ShapeKind::Line | ShapeKind::Arrow => {
                draw_line_capsule(&mut sub, x0, y0, x1, y1, w * 0.5, col);
            }
            ShapeKind::Rect | ShapeKind::Ellipse => {
                let r = RectF::new(x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs());
                sub.stroke_rounded_rect_specular(
                    r,
                    if sh.kind == ShapeKind::Ellipse {
                        r.width.min(r.height) * 0.5
                    } else {
                        (4.0 * s).round()
                    },
                    col,
                    col,
                );
            }
        }
    }

    // Dashed lasso polygon preview.
    if lasso_poly.len() >= 2 {
        let col = with_alpha(palette.accent, 0.85);
        for (i, seg) in lasso_poly.windows(2).enumerate() {
            if i % 2 == 0 {
                draw_line_capsule(
                    &mut sub,
                    dst.x + seg[0].0 * sx,
                    dst.y + seg[0].1 * sy,
                    dst.x + seg[1].0 * sx,
                    dst.y + seg[1].1 * sy,
                    (1.2 * s).max(1.0),
                    col,
                );
            }
        }
    }

    // Highlight bounding boxes for lasso-selected objects.
    if !selected_ids.is_empty() {
        let sel_col = with_alpha(palette.accent, 0.90);
        for st in &data.strokes {
            if selected_ids.contains(&st.id)
                && let Some(b) = st.bounding_box()
            {
                let r = RectF::new(
                    dst.x + b.min_x * sx - 3.0,
                    dst.y + b.min_y * sy - 3.0,
                    (b.max_x - b.min_x) * sx + 6.0,
                    (b.max_y - b.min_y) * sy + 6.0,
                );
                sub.stroke_rounded_rect_specular(r, (4.0 * s).round(), sel_col, sel_col);
            }
        }
        for sh in &data.shapes {
            if selected_ids.contains(&sh.id) {
                let b = sh.bounding_box();
                let r = RectF::new(
                    dst.x + b.min_x * sx - 3.0,
                    dst.y + b.min_y * sy - 3.0,
                    (b.max_x - b.min_x) * sx + 6.0,
                    (b.max_y - b.min_y) * sy + 6.0,
                );
                sub.stroke_rounded_rect_specular(r, (4.0 * s).round(), sel_col, sel_col);
            }
        }
    }
}

/// Renders the centered floating Liquid Glass Markup toolbar (ref. 5).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_markup_bar(
    canvas: &mut Canvas<'_>,
    bar: &MarkupBarLayout,
    mode: MarkupMode,
    active_color: u32,
    popover_open: bool,
    hovered: Option<MarkupBarHit>,
    pressed: Option<MarkupBarHit>,
    palette: NotesPalette,
    tokens: &ThemeTokens,
    s: f32,
) {
    let px = |d: f32| (d * s).round();
    let r = bar.bar_rect.height * 0.5;
    let bg = if tokens.dark { 0xF5_2A2A2E } else { 0xFA_FFFFFF };
    canvas.drop_shadow(bar.bar_rect, r, 16.0 * s, 5.0 * s, with_alpha(0xFF_000000, 0.20));
    canvas.fill_rounded_rect(bar.bar_rect, r, bg);
    canvas.stroke_rounded_rect_specular(
        bar.bar_rect,
        r,
        if tokens.dark { 0x44_FFFFFF } else { 0xFF_FFFFFF },
        if tokens.dark { 0x22_FFFFFF } else { 0x22_000000 },
    );

    let active_pill_bg = if tokens.dark { 0xFF_F2F2F7 } else { 0xFF_1D1D22 };
    let active_pill_ink = if tokens.dark { 0xFF_1D1D22 } else { 0xFF_FFFFFF };

    let draw_btn = |c: &mut Canvas<'_>, rect: RectF, hit: MarkupBarHit, active: bool, glyph: NoteGlyph| {
        let over = hovered == Some(hit);
        let held = pressed == Some(hit);
        if active {
            c.fill_rounded_rect(rect, rect.height * 0.5, active_pill_bg);
        } else if over || held {
            c.fill_rounded_rect(
                rect,
                rect.height * 0.5,
                with_alpha(tokens.primary, if held { 0.14 } else { 0.08 }),
            );
        }
        let m = glyph_mask(glyph, px(17.0).max(12.0) as u32);
        c.blit_centered_mask(
            &m,
            rect.center_x(),
            rect.center_y(),
            if active { active_pill_ink } else { tokens.primary },
        );
    };

    draw_btn(canvas, bar.lasso_btn, MarkupBarHit::Lasso, mode == MarkupMode::Lasso, NoteGlyph::Lasso);

    // Tool button with chevron (ref. 5 centerpiece).
    let tool_active = matches!(mode, MarkupMode::Tool(_)) || popover_open;
    let over_t = hovered == Some(MarkupBarHit::ToolPicker);
    let held_t = pressed == Some(MarkupBarHit::ToolPicker);
    if tool_active {
        canvas.fill_rounded_rect(bar.tool_btn, bar.tool_btn.height * 0.5, active_pill_bg);
    } else if over_t || held_t {
        canvas.fill_rounded_rect(
            bar.tool_btn,
            bar.tool_btn.height * 0.5,
            with_alpha(tokens.primary, if held_t { 0.14 } else { 0.08 }),
        );
    }
    let tool_ink = if tool_active { active_pill_ink } else { tokens.primary };
    let cur_tool = match mode {
        MarkupMode::Tool(t) => t,
        _ => DrawingTool::Monoline,
    };
    draw_tool_mini_icon(
        canvas,
        RectF::new(bar.tool_btn.x + px(4.0), bar.tool_btn.y + px(3.0), px(24.0), px(26.0)),
        cur_tool,
        tool_ink,
        s,
    );
    let chev = glyph_mask(NoteGlyph::ChevronDown, px(9.0).max(8.0) as u32);
    canvas.blit_centered_mask(&chev, bar.tool_btn.right() - px(11.0), bar.tool_btn.center_y(), tool_ink);

    // Color swatch circle.
    let col_over = hovered == Some(MarkupBarHit::ColorSwatch);
    if col_over {
        canvas.fill_circle(
            bar.color_btn.center_x(),
            bar.color_btn.center_y(),
            bar.color_btn.width * 0.48,
            with_alpha(tokens.primary, 0.08),
        );
    }
    canvas.fill_circle(
        bar.color_btn.center_x(),
        bar.color_btn.center_y(),
        px(10.0),
        0xFF00_0000 | display_ink(active_color, tokens.dark),
    );
    let ring = px(10.5);
    let cr = RectF::new(
        bar.color_btn.center_x() - ring,
        bar.color_btn.center_y() - ring,
        ring * 2.0,
        ring * 2.0,
    );
    canvas.stroke_rounded_rect_specular(cr, ring, with_alpha(tokens.primary, 0.25), with_alpha(tokens.primary, 0.25));

    // Hairline separator.
    let sep_x = (bar.color_btn.right() + bar.shapes_btn.x) * 0.5;
    canvas.fill_rect(
        RectF::new(sep_x, bar.bar_rect.y + px(10.0), s.round().max(1.0), bar.bar_rect.height - px(20.0)),
        tokens.separator,
    );

    draw_btn(canvas, bar.shapes_btn, MarkupBarHit::Shapes, matches!(mode, MarkupMode::Shape(_)), NoteGlyph::Shapes);
    draw_btn(canvas, bar.text_btn, MarkupBarHit::TextBox, mode == MarkupMode::TextBox, NoteGlyph::TextBox);
    draw_btn(canvas, bar.sig_btn, MarkupBarHit::Signature, mode == MarkupMode::Signature, NoteGlyph::Signature);

    // Checkmark Done button.
    let done_over = hovered == Some(MarkupBarHit::Done);
    canvas.fill_rounded_rect(
        bar.done_btn,
        bar.done_btn.height * 0.5,
        if done_over {
            palette.accent
        } else {
            with_alpha(palette.accent, 0.16)
        },
    );
    let chk = glyph_mask(NoteGlyph::Check, px(13.0).max(9.0) as u32);
    canvas.blit_centered_mask(
        &chk,
        bar.done_btn.center_x(),
        bar.done_btn.center_y(),
        if done_over {
            0xFF_FFFFFF
        } else {
            palette.accent
        },
    );
}

/// Renders the vertical Markup tool popover (ref. 5): 5 width presets + 9 brushes.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_markup_popover(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    pop: &MarkupPopoverLayout,
    active_tool: DrawingTool,
    active_width_idx: usize,
    hovered_tool: Option<DrawingTool>,
    hovered_width: Option<usize>,
    progress: f32,
    strings: &NotesStrings,
    tokens: &ThemeTokens,
    s: f32,
) {
    let p = progress.clamp(0.0, 1.0);
    if p <= 0.01 {
        return;
    }
    let px = |d: f32| (d * s).round();
    let r = px(16.0);
    let alpha = if p >= 0.98 { 1.0 } else { p };
    let bg = if tokens.dark {
        with_alpha(0xFF_2C2C30, alpha)
    } else {
        with_alpha(0xFF_FFFFFF, alpha)
    };
    canvas.drop_shadow(pop.rect, r, 24.0 * s, 9.0 * s, with_alpha(0xFF_000000, 0.22 * alpha));
    canvas.fill_rounded_rect(pop.rect, r, bg);
    canvas.stroke_rounded_rect_specular(
        pop.rect,
        r,
        with_alpha(0xFF_FFFFFF, if tokens.dark { 0.22 * alpha } else { 0.95 * alpha }),
        with_alpha(if tokens.dark { 0xFF_FFFFFF } else { 0xFF_000000 }, 0.14 * alpha),
    );

    // Top 5 width preset pill track.
    let track = RectF::new(
        pop.rect.x + px(8.0),
        pop.rect.y + px(8.0),
        pop.rect.width - px(16.0),
        px(32.0),
    );
    canvas.fill_rounded_rect(track, track.height * 0.5, with_alpha(tokens.primary, 0.07 * alpha));

    let sel_bg = with_alpha(if tokens.dark { 0xFF_F2F2F7 } else { 0xFF_1D1D22 }, alpha);
    let sel_ink = with_alpha(if tokens.dark { 0xFF_1D1D22 } else { 0xFF_FFFFFF }, alpha);
    let norm_ink = with_alpha(tokens.primary, alpha);

    for (idx, wr) in &pop.widths {
        let is_sel = *idx == active_width_idx;
        let is_hov = hovered_width == Some(*idx);
        if is_sel {
            canvas.fill_rounded_rect(*wr, wr.height * 0.5, sel_bg);
        } else if is_hov {
            canvas.fill_rounded_rect(*wr, wr.height * 0.5, with_alpha(tokens.primary, 0.08 * alpha));
        }
        // Signature S-curve squiggle showing relative stroke thickness (ref. 5).
        let thickness = (0.65 + *idx as f32 * 0.52) * s;
        let col = if is_sel { sel_ink } else { norm_ink };
        draw_squiggle_icon(canvas, *wr, thickness, col, s);
    }

    // 9 drawing tool rows.
    for (tool, tr) in &pop.tools {
        let is_active = *tool == active_tool;
        let is_hov = hovered_tool == Some(*tool);
        if is_hov {
            canvas.fill_rounded_rect(*tr, px(8.0), with_alpha(tokens.primary, 0.09 * alpha));
        }
        if is_active {
            let chk = glyph_mask(NoteGlyph::Check, px(11.0).max(8.0) as u32);
            canvas.blit_centered_mask(&chk, tr.x + px(13.0), tr.center_y(), norm_ink);
        }
        draw_tool_mini_icon(
            canvas,
            RectF::new(tr.x + px(24.0), tr.y + px(3.0), px(18.0), tr.height - px(6.0)),
            *tool,
            norm_ink,
            s,
        );
        text.draw_text_in_rect(
            canvas,
            tool_label(*tool, strings),
            RectF::new(tr.x + px(48.0), tr.y, tr.width - px(56.0), tr.height),
            if is_active { FontFace::Semibold } else { FontFace::Regular },
            px(12.5),
            norm_ink,
        );
    }
}

/// Renders the compact horizontal color swatch popover above `color_btn`.
pub(super) fn draw_color_popover(
    canvas: &mut Canvas<'_>,
    pop: &ColorPopoverLayout,
    active_color: u32,
    tokens: &ThemeTokens,
    s: f32,
) {
    let r = pop.rect.height * 0.5;
    let bg = if tokens.dark { 0xFF_28282C } else { 0xFF_FFFFFF };
    canvas.drop_shadow(pop.rect, r, 14.0 * s, 5.0 * s, with_alpha(0xFF_000000, 0.22));
    canvas.fill_rounded_rect(pop.rect, r, bg);
    canvas.stroke_rounded_rect_specular(
        pop.rect,
        r,
        if tokens.dark { 0x33_FFFFFF } else { 0xEE_FFFFFF },
        if tokens.dark { 0x1A_FFFFFF } else { 0x1E_000000 },
    );
    for (col, sr) in &pop.swatches {
        let shown = 0xFF00_0000 | display_ink(*col, tokens.dark);
        let cx = sr.center_x();
        let cy = sr.center_y();
        if (*col & 0x00FF_FFFF) == (active_color & 0x00FF_FFFF) {
            canvas.fill_circle(cx, cy, sr.width * 0.52, tokens.primary);
            canvas.fill_circle(cx, cy, sr.width * 0.42, bg);
        }
        canvas.fill_circle(cx, cy, sr.width * 0.34, shown);
    }
}

fn draw_squiggle_icon(canvas: &mut Canvas<'_>, rect: RectF, rad: f32, color: u32, s: f32) {
    let cx = rect.center_x();
    let cy = rect.center_y();
    let hw = (7.0 * s).round();
    let hh = (4.5 * s).round();
    let pts = [
        (cx - hw, cy + hh),
        (cx - hw * 0.45, cy - hh),
        (cx + hw * 0.05, cy + hh * 0.65),
        (cx + hw * 0.5, cy - hh * 0.8),
        (cx + hw, cy + hh * 0.4),
    ];
    for seg in pts.windows(2) {
        draw_line_capsule(canvas, seg[0].0, seg[0].1, seg[1].0, seg[1].1, rad, color);
    }
}

fn draw_tool_mini_icon(canvas: &mut Canvas<'_>, rect: RectF, tool: DrawingTool, color: u32, s: f32) {
    let cx = rect.center_x();
    let top = rect.y + (3.0 * s).round();
    let bot = rect.bottom() - (2.0 * s).round();
    let mid = rect.y + rect.height * 0.48;
    let body_w = (4.2 * s).max(3.0);
    let body_h = (bot - mid).max(4.0);
    let stroke_r = (0.9 * s).max(0.75);

    match tool {
        DrawingTool::Eraser => {
            let er = RectF::new(cx - body_w * 0.9, top + 2.0 * s, body_w * 1.8, (bot - top) - 4.0 * s);
            canvas.stroke_rounded_rect_specular(er, (2.0 * s).round(), color, color);
            canvas.fill_rect(RectF::new(er.x + 1.0, mid, er.width - 2.0, er.bottom() - mid - 1.0), with_alpha(color, 0.35));
        }
        DrawingTool::Reed => {
            // Flat angled calligraphic reed nib (ref. 5).
            draw_line_capsule(canvas, cx - 2.5 * s, mid, cx - 0.5 * s, top, stroke_r * 1.1, color);
            draw_line_capsule(canvas, cx + 2.5 * s, mid, cx + 1.5 * s, top + 2.0 * s, stroke_r * 1.1, color);
            draw_line_capsule(canvas, cx - 0.5 * s, top, cx + 1.5 * s, top + 2.0 * s, stroke_r * 1.1, color);
            canvas.stroke_rounded_rect_specular(RectF::new(cx - body_w * 0.7, mid, body_w * 1.4, body_h), 1.5 * s, color, color);
        }
        DrawingTool::Marker => {
            draw_line_capsule(canvas, cx - 2.2 * s, mid, cx - 2.2 * s, top + 2.0 * s, stroke_r, color);
            draw_line_capsule(canvas, cx + 2.2 * s, mid, cx + 2.2 * s, top, stroke_r, color);
            draw_line_capsule(canvas, cx - 2.2 * s, top + 2.0 * s, cx + 2.2 * s, top, stroke_r, color);
            canvas.stroke_rounded_rect_specular(RectF::new(cx - body_w * 0.85, mid, body_w * 1.7, body_h), 1.5 * s, color, color);
        }
        _ => {
            // Pointed nib silhouette + collar + barrel.
            draw_line_capsule(canvas, cx - 2.8 * s, mid, cx, top, stroke_r, color);
            draw_line_capsule(canvas, cx + 2.8 * s, mid, cx, top, stroke_r, color);
            if matches!(tool, DrawingTool::FountainPen | DrawingTool::Watercolor) {
                canvas.fill_circle(cx, top + (mid - top) * 0.55, 1.3 * s, color);
            }
            if matches!(tool, DrawingTool::Crayon | DrawingTool::Pencil) {
                canvas.fill_rect(RectF::new(cx - body_w * 0.65, mid + 1.0, body_w * 1.3, 2.0 * s), with_alpha(color, 0.5));
            }
            canvas.stroke_rounded_rect_specular(
                RectF::new(cx - body_w * 0.72, mid, body_w * 1.44, body_h),
                1.5 * s,
                color,
                color,
            );
        }
    }
}

fn draw_line_capsule(
    canvas: &mut Canvas<'_>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    rad: f32,
    argb: u32,
) {
    let min_x = x0.min(x1) - rad - 1.0;
    let min_y = y0.min(y1) - rad - 1.0;
    let w = (x1 - x0).abs() + (rad + 1.0) * 2.0;
    let h = (y1 - y0).abs() + (rad + 1.0) * 2.0;
    let abx = x1 - x0;
    let aby = y1 - y0;
    let len_sq = abx * abx + aby * aby;
    canvas.fill_sdf(RectF::new(min_x, min_y, w, h), argb, |px, py| {
        let t = if len_sq <= 1e-4 {
            0.0
        } else {
            (((px - x0) * abx + (py - y0) * aby) / len_sq).clamp(0.0, 1.0)
        };
        let dx = px - (x0 + abx * t);
        let dy = py - (y0 + aby * t);
        (dx * dx + dy * dy).sqrt() - rad
    });
}

// --- Software premultiplied ARGB rasterizer for all 9 brushes & shapes ---

#[allow(clippy::too_many_arguments)]
fn paint_stroke(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    stroke: &Stroke,
    sx: f32,
    sy: f32,
    scale: f32,
    dark: bool,
) {
    if stroke.tool.is_eraser() || stroke.points.is_empty() {
        return;
    }
    let rgb = display_ink(stroke.color, dark);
    let base_w = (stroke.width * scale).max(0.8);
    let base_a = stroke.opacity.clamp(0.05, 1.0);

    if stroke.points.len() == 1 {
        let p = stroke.points[0];
        stamp_dab(
            pixels,
            w,
            h,
            p.x * sx,
            p.y * sy,
            base_w * 0.5,
            0.0,
            rgb,
            base_a,
            stroke.tool,
            0,
        );
        return;
    }

    for (seg_idx, seg) in stroke.points.windows(2).enumerate() {
        let p0 = seg[0];
        let p1 = seg[1];
        let x0 = p0.x * sx;
        let y0 = p0.y * sy;
        let x1 = p1.x * sx;
        let y1 = p1.y * sy;
        let dx = x1 - x0;
        let dy = y1 - y0;
        let dist = (dx * dx + dy * dy).sqrt();
        let angle = dy.atan2(dx);
        let step = match stroke.tool {
            DrawingTool::Pencil | DrawingTool::Crayon => (base_w * 0.28).max(1.2),
            DrawingTool::Watercolor => (base_w * 0.25).max(1.4),
            _ => (base_w * 0.22).max(0.8),
        };
        let steps = (dist / step).ceil().max(1.0) as usize;
        let dt_ms = p1.t_ms.saturating_sub(p0.t_ms).max(1) as f32;
        let speed = (dist / dt_ms).clamp(0.05, 2.5);

        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = x0 + dx * t;
            let y = y0 + dy * t;
            let pressure = p0.pressure + (p1.pressure - p0.pressure) * t;
            let rad = match stroke.tool {
                DrawingTool::Monoline => base_w * 0.5,
                DrawingTool::Pen => base_w * 0.5 * (0.78 + 0.44 * pressure),
                DrawingTool::FountainPen => {
                    let taper = (1.18 - speed * 0.24).clamp(0.55, 1.25);
                    let angle_mod = 0.55 + 0.45 * (angle - 0.61).sin().abs();
                    base_w * 0.5 * (0.65 + 0.7 * pressure) * taper * angle_mod
                }
                DrawingTool::Reed => {
                    // Fixed 35° reed nib angle produces classic thick-down / hairline-cross calligraphy.
                    let rib = (angle - 0.61).sin().abs();
                    base_w * 0.5 * (0.28 + 1.15 * rib) * (0.75 + 0.4 * pressure)
                }
                DrawingTool::Marker => base_w * 0.72,
                DrawingTool::Watercolor => base_w * 0.85 * (0.85 + 0.3 * pressure),
                DrawingTool::Crayon => base_w * 0.62,
                DrawingTool::Pencil => base_w * 0.46,
                DrawingTool::Eraser => 0.0,
            };
            // Keep layered translucent tools from saturating immediately on overlapping dabs.
            let dab_a = match stroke.tool {
                DrawingTool::Marker => (base_a * 0.16).max(0.04),
                DrawingTool::Watercolor => (base_a * 0.12).max(0.03),
                DrawingTool::Pencil => (base_a * 0.36).max(0.08),
                DrawingTool::Crayon => (base_a * 0.42).max(0.10),
                _ => base_a,
            };
            stamp_dab(
                pixels,
                w,
                h,
                x,
                y,
                rad.max(0.5),
                angle,
                rgb,
                dab_a,
                stroke.tool,
                (seg_idx * 1024 + i) as u32,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn stamp_dab(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    cx: f32,
    cy: f32,
    rad: f32,
    _angle: f32,
    rgb: u32,
    alpha: f32,
    tool: DrawingTool,
    seed: u32,
) {
    let min_x = (cx - rad - 1.5).floor().max(0.0) as usize;
    let max_x = ((cx + rad + 1.5).ceil().max(0.0) as usize).min(w);
    let min_y = (cy - rad - 1.5).floor().max(0.0) as usize;
    let max_y = ((cy + rad + 1.5).ceil().max(0.0) as usize).min(h);
    let r_col = ((rgb >> 16) & 0xFF) as f32;
    let g_col = ((rgb >> 8) & 0xFF) as f32;
    let b_col = (rgb & 0xFF) as f32;

    for y in min_y..max_y {
        let dy = y as f32 + 0.5 - cy;
        let row = y * w;
        for x in min_x..max_x {
            let dx = x as f32 + 0.5 - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let mut cov = match tool {
                DrawingTool::Watercolor => {
                    let t = (1.0 - dist / (rad + 1.0)).clamp(0.0, 1.0);
                    t * t * (0.85 + 0.3 * hash2d(x as u32, y as u32, seed))
                }
                _ => (rad + 0.5 - dist).clamp(0.0, 1.0),
            };
            if matches!(tool, DrawingTool::Pencil | DrawingTool::Crayon) {
                let grain = hash2d(x as u32, y as u32, 0x9E37_79B9);
                let thresh = if tool == DrawingTool::Crayon { 0.42 } else { 0.30 };
                if grain < thresh {
                    cov *= 0.25;
                }
            }
            let a = (cov * alpha).clamp(0.0, 1.0);
            if a <= 0.004 {
                continue;
            }
            let pa = (a * 255.0 + 0.5) as u32;
            let pr = (r_col * a + 0.5) as u32;
            let pg = (g_col * a + 0.5) as u32;
            let pb = (b_col * a + 0.5) as u32;
            let src = (pa << 24) | (pr << 16) | (pg << 8) | pb;
            pixels[row + x] = blend_over(pixels[row + x], src);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_shape(
    pixels: &mut [u32],
    w: usize,
    h: usize,
    sh: &DrawingShape,
    sx: f32,
    sy: f32,
    scale: f32,
    dark: bool,
) {
    let rgb = display_ink(sh.color, dark);
    let rad = (sh.width * scale * 0.5).max(0.8);
    let x0 = sh.x0 * sx;
    let y0 = sh.y0 * sy;
    let x1 = sh.x1 * sx;
    let y1 = sh.y1 * sy;

    let mut seg_to = |ax: f32, ay: f32, bx: f32, by: f32| {
        let dist = ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
        let steps = (dist / (rad * 0.45).max(0.8)).ceil().max(1.0) as usize;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            stamp_dab(
                pixels,
                w,
                h,
                ax + (bx - ax) * t,
                ay + (by - ay) * t,
                rad,
                0.0,
                rgb,
                1.0,
                DrawingTool::Monoline,
                i as u32,
            );
        }
    };

    match sh.kind {
        ShapeKind::Line => seg_to(x0, y0, x1, y1),
        ShapeKind::Arrow => {
            seg_to(x0, y0, x1, y1);
            let ang = (y1 - y0).atan2(x1 - x0);
            let head = (12.0 * scale).max(6.0);
            seg_to(x1, y1, x1 - head * (ang - 0.52).cos(), y1 - head * (ang - 0.52).sin());
            seg_to(x1, y1, x1 - head * (ang + 0.52).cos(), y1 - head * (ang + 0.52).sin());
        }
        ShapeKind::Rect => {
            seg_to(x0, y0, x1, y0);
            seg_to(x1, y0, x1, y1);
            seg_to(x1, y1, x0, y1);
            seg_to(x0, y1, x0, y0);
        }
        ShapeKind::Ellipse => {
            let cx = (x0 + x1) * 0.5;
            let cy = (y0 + y1) * 0.5;
            let rx = ((x1 - x0) * 0.5).abs().max(2.0);
            let ry = ((y1 - y0) * 0.5).abs().max(2.0);
            let segs = 48usize;
            for i in 0..segs {
                let a0 = (i as f32 / segs as f32) * std::f32::consts::TAU;
                let a1 = ((i + 1) as f32 / segs as f32) * std::f32::consts::TAU;
                seg_to(
                    cx + rx * a0.cos(),
                    cy + ry * a0.sin(),
                    cx + rx * a1.cos(),
                    cy + ry * a1.sin(),
                );
            }
        }
    }
}

fn hash2d(x: u32, y: u32, seed: u32) -> f32 {
    let mut n = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(1_274_126_177));
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    n ^= n >> 16;
    (n & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[inline]
fn blend_over(dst: u32, src: u32) -> u32 {
    let sa = (src >> 24) & 0xFF;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let oa = (sa + (da * inv + 127) / 255).min(255);
    let or = (sr + (dr * inv + 127) / 255).min(255);
    let og = (sg + (dg * inv + 127) / 255).min(255);
    let ob = (sb + (db * inv + 127) / 255).min(255);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

/// Helper returning the closest preset width index (`0..5`) for `width`.
#[cfg(test)]
pub(super) fn closest_width_idx(width: f32) -> usize {
    notes_core::STROKE_WIDTH_PRESETS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| ((*a - width).abs()).total_cmp(&(*b - width).abs()))
        .map_or(1, |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_all_nine_tools_and_shapes_with_visible_ink() {
        for tool in DrawingTool::ALL {
            if tool.is_eraser() {
                continue;
            }
            let mut d = DrawingData::new(200.0, 120.0);
            d.add_stroke(
                tool,
                0xD4_9B00,
                5.5,
                tool.default_opacity(),
                vec![
                    StrokePoint::new(20.0, 60.0, 0.7, 0),
                    StrokePoint::new(100.0, 30.0, 0.85, 40),
                    StrokePoint::new(170.0, 80.0, 0.55, 80),
                ],
            );
            let bmp = rasterize_drawing(&d, 200, 120, false);
            let ink = bmp.bgra_premul.iter().filter(|&&p| (p >> 24) > 20).count();
            assert!(ink > 40, "{tool:?} rendered too little ink ({ink})");
        }

        let mut d = DrawingData::new(240.0, 140.0);
        d.add_shape(DrawingShape {
            id: 0,
            kind: ShapeKind::Arrow,
            color: 0x00_7AFF,
            width: 3.0,
            fill: None,
            x0: 20.0,
            y0: 100.0,
            x1: 200.0,
            y1: 30.0,
        });
        let thumb = rasterize_thumbnail(&d, 64, false);
        assert_eq!(thumb.width, 64);
        assert!(thumb.bgra_premul.iter().any(|&p| p != 0xFF_FFFFFF));
    }
}

//! DPI-aware subtitle overlay compositor for text cues (`SRT`/`WebVTT`/`ASS` fallback) and
//! premultiplied BGRA8 bitmaps (`libass` / `PGS` / `VobSub` / `DVB`).
//!
//! Draws directly onto `MakoAppWindow`'s premultiplied BGRA overlay buffer sitting above
//! `SwapChainLayer`, reusing Mako's shared TrueType + DirectWrite glyph fallback cache
//! (`mako_ui::TextEngine` + `Win32FontSource`) with zero duplicate font allocations.

use mako_ui::{Canvas, ClipRect, FontFace, TextEngine};
use media_core::{
    BitmapSubtitleFrame, BitmapSubtitleRect, SubtitleAlignment, SubtitleCue, SubtitleLine,
    SubtitleSpan, SubtitleStyle, VideoViewport,
};
use shell_ports::FontSourcePort;
use shell_ui::RectF;

use super::SubtitleRenderContent;
use crate::finder_fonts::Win32FontSource;

/// Lightweight signature identifying the last painted subtitle frame so hosts skip redundant
/// overlay uploads when subtitle content is unchanged (0% GPU/CPU when static).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubtitlePaintKey {
    pub content_hash: u64,
    pub viewport_x: i32,
    pub viewport_y: i32,
    pub viewport_w: u32,
    pub viewport_h: u32,
}

/// Unified subtitle overlay compositor painting text cues and premultiplied BGRA8 bitmap frames.
pub struct SubtitleCompositor {
    text_engine: Option<TextEngine>,
    last_paint_key: Option<SubtitlePaintKey>,
}

impl Default for SubtitleCompositor {
    fn default() -> Self {
        Self::new()
    }
}

impl SubtitleCompositor {
    /// Creates a standalone compositor owning its own [`TextEngine`] instance.
    pub fn new() -> Self {
        let fonts = Win32FontSource.load_ui_fonts();
        Self {
            text_engine: Some(TextEngine::from_system_fonts(&fonts)),
            last_paint_key: None,
        }
    }

    /// Creates a lightweight compositor with no owned [`TextEngine`], intended for hosts such as
    /// `MediaScene` that pass their single shared [`TextEngine`] into [`Self::paint_clipped_with_text`].
    pub const fn new_shared() -> Self {
        Self {
            text_engine: None,
            last_paint_key: None,
        }
    }

    /// Returns whether this compositor owns its own [`TextEngine`] instance.
    #[cfg(test)]
    pub const fn has_owned_text_engine(&self) -> bool {
        self.text_engine.is_some()
    }

    /// Resets the dirty-check cache (e.g. when the overlay buffer is resized or cleared).
    pub fn invalidate(&mut self) {
        self.last_paint_key = None;
    }

    /// Computes a deterministic signature for `(content, viewport, style)` and reports whether the
    /// subtitle overlay differs from the previously painted frame.
    pub fn paint_key(
        content: &SubtitleRenderContent<'_>,
        viewport: VideoViewport,
        style: &SubtitleStyle,
    ) -> SubtitlePaintKey {
        let hash = hash_render_content(content, style);
        SubtitlePaintKey {
            content_hash: hash,
            viewport_x: viewport.x.round() as i32,
            viewport_y: viewport.y.round() as i32,
            viewport_w: viewport.width.max(0.0).round() as u32,
            viewport_h: viewport.height.max(0.0).round() as u32,
        }
    }

    /// Returns whether `content` at `viewport` requires repainting relative to the last paint.
    pub fn needs_repaint(
        &self,
        content: &SubtitleRenderContent<'_>,
        viewport: VideoViewport,
        style: &SubtitleStyle,
    ) -> bool {
        let key = Self::paint_key(content, viewport, style);
        self.last_paint_key != Some(key)
    }

    /// Composites `content` into a premultiplied BGRA `&mut [u32]` overlay buffer of size
    /// `(buf_width, buf_height)` aligned to `viewport` at `dpi_scale`.
    ///
    /// Returns `true` if any visible subtitle pixels were drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        pixels: &mut [u32],
        buf_width: usize,
        buf_height: usize,
        viewport: VideoViewport,
        dpi_scale: f32,
        style: &SubtitleStyle,
        content: &SubtitleRenderContent<'_>,
    ) -> bool {
        self.paint_clipped(
            pixels,
            buf_width,
            buf_height,
            viewport,
            dpi_scale,
            style,
            content,
            ClipRect::from_size(buf_width, buf_height),
        )
    }

    /// Composites `content` into `pixels` clipped to `clip`, using this compositor's own
    /// [`TextEngine`] (initializing it lazily if constructed with [`Self::new_shared`]).
    ///
    /// Returns `true` if any visible subtitle pixels were drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_clipped(
        &mut self,
        pixels: &mut [u32],
        buf_width: usize,
        buf_height: usize,
        viewport: VideoViewport,
        dpi_scale: f32,
        style: &SubtitleStyle,
        content: &SubtitleRenderContent<'_>,
        clip: ClipRect,
    ) -> bool {
        let text = self.text_engine.get_or_insert_with(|| {
            let fonts = Win32FontSource.load_ui_fonts();
            TextEngine::from_system_fonts(&fonts)
        });
        paint_clipped_inner(
            &mut self.last_paint_key,
            text,
            pixels,
            buf_width,
            buf_height,
            viewport,
            dpi_scale,
            style,
            content,
            clip,
        )
    }

    /// Composites `content` into `pixels` clipped to `clip` using a caller-owned shared
    /// [`TextEngine`], avoiding a second glyph and DirectWrite cache in `MediaScene`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_clipped_with_text(
        &mut self,
        text: &mut TextEngine,
        pixels: &mut [u32],
        buf_width: usize,
        buf_height: usize,
        viewport: VideoViewport,
        dpi_scale: f32,
        style: &SubtitleStyle,
        content: &SubtitleRenderContent<'_>,
        clip: ClipRect,
    ) -> bool {
        paint_clipped_inner(
            &mut self.last_paint_key,
            text,
            pixels,
            buf_width,
            buf_height,
            viewport,
            dpi_scale,
            style,
            content,
            clip,
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_clipped_inner(
    last_paint_key: &mut Option<SubtitlePaintKey>,
    text_engine: &mut TextEngine,
    pixels: &mut [u32],
    buf_width: usize,
    buf_height: usize,
    viewport: VideoViewport,
    dpi_scale: f32,
    style: &SubtitleStyle,
    content: &SubtitleRenderContent<'_>,
    clip: ClipRect,
) -> bool {
    let key = SubtitleCompositor::paint_key(content, viewport, style);
    *last_paint_key = Some(key);

    let clip = clip.intersect(ClipRect::from_size(buf_width, buf_height));
    if buf_width == 0
        || buf_height == 0
        || clip.is_empty()
        || pixels.len() < buf_width.saturating_mul(buf_height)
        || viewport.width < 16.0
        || viewport.height < 16.0
    {
        return false;
    }

    let mut clean_style = *style;
    clean_style.sanitize();
    let scale = dpi_scale.clamp(1.0, 3.0);

    match content {
        SubtitleRenderContent::Empty => false,
        SubtitleRenderContent::Text(cues) => {
            if cues.is_empty() {
                return false;
            }
            paint_text_cues(
                text_engine,
                pixels,
                buf_width,
                buf_height,
                viewport,
                scale,
                &clean_style,
                cues,
                clip,
            );
            true
        }
        SubtitleRenderContent::Bitmap(frame) => {
            blit_bitmap_subtitle_frame(pixels, buf_width, buf_height, viewport, frame, clip)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_text_cues(
    text_engine: &mut TextEngine,
    pixels: &mut [u32],
    buf_width: usize,
    buf_height: usize,
    viewport: VideoViewport,
    dpi_scale: f32,
    style: &SubtitleStyle,
    cues: &[&SubtitleCue],
    clip: ClipRect,
) {
    let vp_rect = RectF::new(viewport.x, viewport.y, viewport.width, viewport.height);
    let effective_clip = ClipRect::from_rect_f(vp_rect).intersect(clip);
    if effective_clip.is_empty() {
        return;
    }
    let base_px = (viewport.height * 0.046 * style.font_scale)
        .clamp(14.0 * dpi_scale, 76.0 * dpi_scale)
        .round();
    let line_h = (base_px * 1.28).round();
    let max_text_w = (viewport.width * 0.88).max(40.0);
    let horiz_margin = (viewport.width * 0.06).round();
    let vert_margin = (viewport.height * style.vertical_margin_ratio).round();

    let mut full = Canvas::new(&mut pixels[..buf_width * buf_height], buf_width, buf_height);
    let mut canvas = full.with_clip(effective_clip);
    if canvas.clip.is_empty() {
        return;
    }

    // Group cues by vertical anchor so stacked cues never collide.
    let mut bottom_offset = 0.0_f32;
    let mut top_offset = 0.0_f32;

    for cue in cues {
        let wrapped_lines = wrap_cue_lines(text_engine, &cue.lines, base_px, max_text_w);
        if wrapped_lines.is_empty() {
            continue;
        }
        let block_h = wrapped_lines.len() as f32 * line_h;
        let block_max_w = wrapped_lines
            .iter()
            .map(|line| measure_styled_line(text_engine, line, base_px))
            .fold(0.0_f32, f32::max)
            .min(max_text_w);

        let block_y = if cue.alignment.is_top() {
            let y = viewport.y + vert_margin + top_offset;
            top_offset += block_h + (8.0 * dpi_scale).round();
            y
        } else if cue.alignment.is_middle() {
            viewport.y + ((viewport.height - block_h) * 0.5).max(0.0)
        } else {
            let y = viewport.y + viewport.height - vert_margin - block_h - bottom_offset;
            bottom_offset += block_h + (8.0 * dpi_scale).round();
            y
        };

        if style.backdrop_alpha > 0.01 && block_max_w > 1.0 {
            let pad_x = (12.0 * dpi_scale).round();
            let pad_y = (5.0 * dpi_scale).round();
            let pill_x = aligned_x(cue.alignment, viewport, horiz_margin, block_max_w) - pad_x;
            let pill_rect = RectF::new(
                pill_x,
                block_y - pad_y,
                block_max_w + pad_x * 2.0,
                block_h + pad_y * 2.0,
            );
            let bg_alpha = (style.backdrop_alpha * 255.0).round().clamp(0.0, 255.0) as u32;
            canvas.fill_rounded_rect(pill_rect, (8.0 * dpi_scale).round(), bg_alpha << 24);
        }

        let outline_px = (style.outline_width_dip * dpi_scale).round();
        let shadow_alpha = (style.shadow_alpha * 255.0).round().clamp(0.0, 255.0) as u32;

        for (row_idx, line) in wrapped_lines.iter().enumerate() {
            let line_w = measure_styled_line(text_engine, line, base_px);
            let start_x = aligned_x(cue.alignment, viewport, horiz_margin, line_w);
            let row_y = block_y + row_idx as f32 * line_h;

            // 1. Soft drop shadow below-right.
            if shadow_alpha > 0 {
                let shadow_off = (1.8 * dpi_scale).max(1.0).round();
                let shadow_color = shadow_alpha << 24;
                draw_styled_line(
                    text_engine,
                    &mut canvas,
                    line,
                    start_x + shadow_off,
                    row_y + shadow_off,
                    line_h,
                    base_px,
                    Some(shadow_color),
                    style.text_color_rgba,
                    false,
                );
            }

            // 2. Crisp 8-direction outline for high contrast over HDR/bright video.
            if outline_px >= 1.0 {
                let outline_color = 0xE800_0000;
                let diag = (outline_px * 0.72).max(1.0).round();
                let offsets = [
                    (-outline_px, 0.0),
                    (outline_px, 0.0),
                    (0.0, -outline_px),
                    (0.0, outline_px),
                    (-diag, -diag),
                    (diag, -diag),
                    (-diag, diag),
                    (diag, diag),
                ];
                for (dx, dy) in offsets {
                    draw_styled_line(
                        text_engine,
                        &mut canvas,
                        line,
                        start_x + dx,
                        row_y + dy,
                        line_h,
                        base_px,
                        Some(outline_color),
                        style.text_color_rgba,
                        false,
                    );
                }
            }

            // 3. Primary foreground text + optional underline.
            draw_styled_line(
                text_engine,
                &mut canvas,
                line,
                start_x,
                row_y,
                line_h,
                base_px,
                None,
                style.text_color_rgba,
                true,
            );
        }
    }
}

fn wrap_cue_lines(
    text_engine: &mut TextEngine,
    lines: &[SubtitleLine],
    size_px: f32,
    max_w: f32,
) -> Vec<SubtitleLine> {
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        if measure_styled_line(text_engine, line, size_px) <= max_w {
            out.push(line.clone());
            continue;
        }
        let mut cur_line = SubtitleLine::default();
        let mut cur_w = 0.0_f32;
        for span in &line.spans {
            let face = face_for_span(span);
            for word in split_preserving_spaces(&span.text) {
                let w = text_engine.measure_width(word, face, size_px);
                if cur_w > 0.0 && cur_w + w > max_w {
                    if !cur_line.is_empty() {
                        out.push(cur_line);
                    }
                    cur_line = SubtitleLine::default();
                    cur_w = 0.0;
                    let trimmed = word.trim_start();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let tw = text_engine.measure_width(trimmed, face, size_px);
                    cur_line.spans.push(SubtitleSpan {
                        text: trimmed.to_string(),
                        ..span.clone()
                    });
                    cur_w += tw;
                } else {
                    cur_line.spans.push(SubtitleSpan {
                        text: word.to_string(),
                        ..span.clone()
                    });
                    cur_w += w;
                }
            }
        }
        if !cur_line.is_empty() {
            out.push(cur_line);
        }
    }
    out
}

fn measure_styled_line(text_engine: &mut TextEngine, line: &SubtitleLine, size_px: f32) -> f32 {
    line.spans
        .iter()
        .map(|span| text_engine.measure_width(&span.text, face_for_span(span), size_px))
        .sum()
}

#[allow(clippy::too_many_arguments)]
fn draw_styled_line(
    text_engine: &mut TextEngine,
    canvas: &mut Canvas<'_>,
    line: &SubtitleLine,
    x0: f32,
    y0: f32,
    line_h: f32,
    size_px: f32,
    override_argb: Option<u32>,
    default_rgba: [u8; 4],
    draw_underline: bool,
) {
    let mut pen_x = x0;
    for span in &line.spans {
        if span.text.is_empty() {
            continue;
        }
        let face = face_for_span(span);
        let w = text_engine.measure_width(&span.text, face, size_px);
        let argb =
            override_argb.unwrap_or_else(|| rgba_to_argb(span.color_rgba.unwrap_or(default_rgba)));
        let rect = RectF::new(pen_x, y0, (w + 8.0).max(8.0), line_h);
        text_engine.draw_text_in_rect(canvas, &span.text, rect, face, size_px, argb);
        if draw_underline && span.underline && w > 1.0 {
            let uy = (y0 + line_h * 0.86).round();
            let uh = (size_px * 0.06).max(1.0).round();
            canvas.fill_rect(RectF::new(pen_x, uy, w, uh), argb);
        }
        pen_x += w;
    }
}

/// Composites a premultiplied BGRA8 [`BitmapSubtitleFrame`] (`libass`, `PGS`, `VobSub`, `DVB`)
/// scaled cleanly onto `viewport` inside a premultiplied BGRA `&mut [u32]` overlay buffer.
pub(crate) fn blit_bitmap_subtitle_frame(
    dst: &mut [u32],
    dst_width: usize,
    dst_height: usize,
    viewport: VideoViewport,
    frame: &BitmapSubtitleFrame,
    clip: ClipRect,
) -> bool {
    let clip = clip.intersect(ClipRect::from_size(dst_width, dst_height));
    if frame.canvas_width == 0
        || frame.canvas_height == 0
        || viewport.width <= 0.0
        || viewport.height <= 0.0
        || dst_width == 0
        || dst_height == 0
        || clip.is_empty()
        || dst.len() < dst_width.saturating_mul(dst_height)
    {
        return false;
    }

    let scale_x = viewport.width / frame.canvas_width as f32;
    let scale_y = viewport.height / frame.canvas_height as f32;
    let mut drew_any = false;

    for rect in &frame.rects {
        if !rect.is_valid() {
            continue;
        }
        if blit_single_premul_rect(dst, dst_width, viewport, scale_x, scale_y, rect, clip) {
            drew_any = true;
        }
    }
    drew_any
}

fn blit_single_premul_rect(
    dst: &mut [u32],
    dst_width: usize,
    viewport: VideoViewport,
    scale_x: f32,
    scale_y: f32,
    rect: &BitmapSubtitleRect,
    clip: ClipRect,
) -> bool {
    let dx0_f = viewport.x + rect.x as f32 * scale_x;
    let dy0_f = viewport.y + rect.y as f32 * scale_y;
    let dw_f = rect.width as f32 * scale_x;
    let dh_f = rect.height as f32 * scale_y;
    if dw_f <= 0.0 || dh_f <= 0.0 {
        return false;
    }

    let clip_x0 = (dx0_f.floor() as i32).clamp(clip.x0, clip.x1);
    let clip_y0 = (dy0_f.floor() as i32).clamp(clip.y0, clip.y1);
    let clip_x1 = ((dx0_f + dw_f).ceil() as i32).clamp(clip.x0, clip.x1);
    let clip_y1 = ((dy0_f + dh_f).ceil() as i32).clamp(clip.y0, clip.y1);
    if clip_x1 <= clip_x0 || clip_y1 <= clip_y0 {
        return false;
    }

    let sw = rect.width as usize;
    let sh = rect.height as usize;
    let inv_scale_x = 1.0 / scale_x.max(1e-4);
    let inv_scale_y = 1.0 / scale_y.max(1e-4);
    let mut drew = false;

    for dy in clip_y0..clip_y1 {
        let sy_f = ((dy as f32 + 0.5) - dy0_f) * inv_scale_y - 0.5;
        let sy0 = (sy_f.floor() as i32).clamp(0, sh as i32 - 1) as usize;
        let sy1 = (sy0 + 1).min(sh - 1);
        let fy = (sy_f - sy0 as f32).clamp(0.0, 1.0);
        let wy1 = (fy * 256.0).round() as u32;
        let wy0 = 256 - wy1;

        let dst_row = dy as usize * dst_width;
        for dx in clip_x0..clip_x1 {
            let sx_f = ((dx as f32 + 0.5) - dx0_f) * inv_scale_x - 0.5;
            let sx0 = (sx_f.floor() as i32).clamp(0, sw as i32 - 1) as usize;
            let sx1 = (sx0 + 1).min(sw - 1);
            let fx = (sx_f - sx0 as f32).clamp(0.0, 1.0);
            let wx1 = (fx * 256.0).round() as u32;
            let wx0 = 256 - wx1;

            let p00 = read_bgra(&rect.pixels_bgra, sw, sx0, sy0);
            let p10 = read_bgra(&rect.pixels_bgra, sw, sx1, sy0);
            let p01 = read_bgra(&rect.pixels_bgra, sw, sx0, sy1);
            let p11 = read_bgra(&rect.pixels_bgra, sw, sx1, sy1);

            let w00 = wx0 * wy0;
            let w10 = wx1 * wy0;
            let w01 = wx0 * wy1;
            let w11 = wx1 * wy1;

            let sb = (p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11 + 32_768) >> 16;
            let sg = (p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11 + 32_768) >> 16;
            let sr = (p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11 + 32_768) >> 16;
            let sa = (p00[3] * w00 + p10[3] * w10 + p01[3] * w01 + p11[3] * w11 + 32_768) >> 16;
            if sa == 0 {
                continue;
            }

            let dst_px = dst[dst_row + dx as usize];
            let db = dst_px & 0xFF;
            let dg = (dst_px >> 8) & 0xFF;
            let dr = (dst_px >> 16) & 0xFF;
            let da = (dst_px >> 24) & 0xFF;
            let inv_a = 255u32.saturating_sub(sa);

            let ob = (sb + (db * inv_a + 127) / 255).min(255);
            let og = (sg + (dg * inv_a + 127) / 255).min(255);
            let or = (sr + (dr * inv_a + 127) / 255).min(255);
            let oa = (sa + (da * inv_a + 127) / 255).min(255);

            dst[dst_row + dx as usize] = (oa << 24) | (or << 16) | (og << 8) | ob;
            drew = true;
        }
    }
    drew
}

#[inline]
fn read_bgra(buf: &[u8], stride_px: usize, x: usize, y: usize) -> [u32; 4] {
    let i = (y * stride_px + x) * 4;
    [
        u32::from(buf[i]),
        u32::from(buf[i + 1]),
        u32::from(buf[i + 2]),
        u32::from(buf[i + 3]),
    ]
}

fn aligned_x(
    alignment: SubtitleAlignment,
    viewport: VideoViewport,
    horiz_margin: f32,
    content_w: f32,
) -> f32 {
    match alignment {
        SubtitleAlignment::BottomLeft
        | SubtitleAlignment::MiddleLeft
        | SubtitleAlignment::TopLeft => viewport.x + horiz_margin,
        SubtitleAlignment::BottomRight
        | SubtitleAlignment::MiddleRight
        | SubtitleAlignment::TopRight => {
            (viewport.x + viewport.width - horiz_margin - content_w).max(viewport.x)
        }
        SubtitleAlignment::BottomCenter
        | SubtitleAlignment::MiddleCenter
        | SubtitleAlignment::TopCenter => {
            viewport.x + ((viewport.width - content_w) * 0.5).max(0.0)
        }
    }
}

fn face_for_span(span: &SubtitleSpan) -> FontFace {
    match (span.bold, span.italic) {
        (true, true) => FontFace::BoldItalic,
        (true, false) => FontFace::Bold,
        (false, true) => FontFace::Italic,
        (false, false) => FontFace::Semibold,
    }
}

fn rgba_to_argb(rgba: [u8; 4]) -> u32 {
    (u32::from(rgba[3]) << 24)
        | (u32::from(rgba[0]) << 16)
        | (u32::from(rgba[1]) << 8)
        | u32::from(rgba[2])
}

fn split_preserving_spaces(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut in_space = false;
    for (idx, ch) in text.char_indices() {
        let sp = ch.is_whitespace();
        if idx > start && sp != in_space {
            parts.push(&text[start..idx]);
            start = idx;
        }
        in_space = sp;
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }
    parts
}

fn hash_render_content(content: &SubtitleRenderContent<'_>, style: &SubtitleStyle) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mix = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= u64::from(b);
            *h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    mix(&mut h, &style.font_scale.to_bits().to_le_bytes());
    mix(&mut h, &style.vertical_margin_ratio.to_bits().to_le_bytes());
    mix(&mut h, &style.outline_width_dip.to_bits().to_le_bytes());
    mix(&mut h, &style.shadow_alpha.to_bits().to_le_bytes());
    mix(&mut h, &style.backdrop_alpha.to_bits().to_le_bytes());
    mix(&mut h, &style.text_color_rgba);

    match content {
        SubtitleRenderContent::Empty => mix(&mut h, &[0]),
        SubtitleRenderContent::Text(cues) => {
            mix(&mut h, &[1]);
            for cue in cues {
                mix(&mut h, &cue.start_us.to_le_bytes());
                mix(&mut h, &cue.end_us.to_le_bytes());
                mix(&mut h, &[cue.alignment as u8]);
                for line in &cue.lines {
                    for span in &line.spans {
                        mix(&mut h, span.text.as_bytes());
                        mix(
                            &mut h,
                            &[span.italic as u8, span.bold as u8, span.underline as u8],
                        );
                        if let Some(col) = span.color_rgba {
                            mix(&mut h, &col);
                        }
                    }
                    mix(&mut h, b"\n");
                }
            }
        }
        SubtitleRenderContent::Bitmap(frame) => {
            mix(&mut h, &[2]);
            mix(&mut h, &frame.canvas_width.to_le_bytes());
            mix(&mut h, &frame.canvas_height.to_le_bytes());
            mix(&mut h, &frame.start_us.to_le_bytes());
            mix(&mut h, &frame.end_us.to_le_bytes());
            for rect in &frame.rects {
                mix(&mut h, &rect.x.to_le_bytes());
                mix(&mut h, &rect.y.to_le_bytes());
                mix(&mut h, &rect.width.to_le_bytes());
                mix(&mut h, &rect.height.to_le_bytes());
                mix(&mut h, &(rect.pixels_bgra.len() as u64).to_le_bytes());
                if let Some(head) = rect.pixels_bgra.get(..32) {
                    mix(&mut h, head);
                }
            }
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use media_core::parse_srt;

    use super::*;

    #[test]
    fn compositor_renders_text_cues_with_outline_backdrop_and_dirty_caching() {
        let mut comp = SubtitleCompositor::new();
        let tl =
            parse_srt("1\n00:00:01,000 --> 00:00:04,000\n<i>Hello</i> <u>Mako</u>\nSecond line\n");
        let cues = tl.active_cues_at(2_000_000, 0);
        let content = SubtitleRenderContent::Text(cues);
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            width: 640.0,
            height: 360.0,
        };
        let style = SubtitleStyle {
            backdrop_alpha: 0.5,
            ..SubtitleStyle::default()
        };

        assert!(comp.needs_repaint(&content, vp, &style));
        let mut pixels = vec![0u32; 640 * 360];
        assert!(comp.paint(&mut pixels, 640, 360, vp, 1.0, &style, &content));
        assert!(
            pixels.iter().any(|&p| (p >> 24) > 200),
            "subtitle text and outline should produce opaque foreground pixels"
        );
        // Same content + viewport -> zero repaint needed (0% idle GPU/CPU).
        assert!(!comp.needs_repaint(&content, vp, &style));

        // Transitioning to empty triggers repaint cleanly.
        assert!(comp.needs_repaint(&SubtitleRenderContent::Empty, vp, &style));
    }

    #[test]
    fn compositor_scales_and_blits_premultiplied_bgra_bitmap_subtitles() {
        let mut comp = SubtitleCompositor::new();
        // 100x50 canvas with a solid premultiplied white 20x10 rect at (40, 35).
        let frame = BitmapSubtitleFrame {
            canvas_width: 100,
            canvas_height: 50,
            start_us: 0,
            end_us: 1_000_000,
            rects: vec![BitmapSubtitleRect {
                x: 40,
                y: 35,
                width: 20,
                height: 10,
                pixels_bgra: vec![255; 20 * 10 * 4],
            }],
        };
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
        };
        let mut pixels = vec![0u32; 200 * 100];
        assert!(comp.paint(
            &mut pixels,
            200,
            100,
            vp,
            1.0,
            &SubtitleStyle::default(),
            &SubtitleRenderContent::Bitmap(&frame),
        ));
        // Scaled 2x -> rect covers [80..120, 70..90]. Center pixel (100, 80) must be opaque white.
        assert_eq!(pixels[80 * 200 + 100], 0xFFFF_FFFF);
        // Corner (5, 5) outside rect stays transparent.
        assert_eq!(pixels[5 * 200 + 5], 0);
    }

    #[test]
    fn compositor_paint_clipped_respects_clip_bounds() {
        let mut comp = SubtitleCompositor::new();
        let frame = BitmapSubtitleFrame {
            canvas_width: 100,
            canvas_height: 50,
            start_us: 0,
            end_us: 1_000_000,
            rects: vec![BitmapSubtitleRect {
                x: 40,
                y: 35,
                width: 20,
                height: 10,
                pixels_bgra: vec![255; 20 * 10 * 4],
            }],
        };
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 100.0,
        };
        let clip = ClipRect {
            x0: 95,
            y0: 75,
            x1: 110,
            y1: 85,
        };
        let mut pixels = vec![0u32; 200 * 100];
        assert!(comp.paint_clipped(
            &mut pixels,
            200,
            100,
            vp,
            1.0,
            &SubtitleStyle::default(),
            &SubtitleRenderContent::Bitmap(&frame),
            clip,
        ));
        assert_eq!(pixels[80 * 200 + 100], 0xFFFF_FFFF);
        // Inside bitmap rect [80..120, 70..90] but outside clip [95..110, 75..85] stays untouched.
        assert_eq!(pixels[72 * 200 + 85], 0);
        assert_eq!(pixels[88 * 200 + 115], 0);
    }

    #[test]
    fn shared_compositor_renders_with_external_text_engine_without_allocating_duplicate() {
        let fonts = Win32FontSource.load_ui_fonts();
        let mut shared_text = TextEngine::from_system_fonts(&fonts);
        let mut comp = SubtitleCompositor::new_shared();
        assert!(!comp.has_owned_text_engine());

        let tl = parse_srt("1\n00:00:01,000 --> 00:00:04,000\nShared engine\n");
        let content = SubtitleRenderContent::Text(tl.active_cues_at(2_000_000, 0));
        let vp = VideoViewport {
            x: 0.0,
            y: 0.0,
            width: 640.0,
            height: 360.0,
        };
        let mut pixels = vec![0u32; 640 * 360];
        assert!(comp.paint_clipped_with_text(
            &mut shared_text,
            &mut pixels,
            640,
            360,
            vp,
            1.0,
            &SubtitleStyle::default(),
            &content,
            ClipRect::from_size(640, 360),
        ));
        assert!(pixels.iter().any(|&p| (p >> 24) > 200));
        assert!(
            !comp.has_owned_text_engine(),
            "shared compositor must never allocate its own duplicate TextEngine"
        );
    }
}

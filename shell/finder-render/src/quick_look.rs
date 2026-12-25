//! Shared Quick Look layout, geometry, and preview painting helpers used by both
//! Finder's in-window Quick Look sheet and the Desktop's standalone Quick Look window.

use mako_ui::geom::{RectF, inset_rect};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use shell_core::IconBitmap;
use shell_core::i18n::finder_strings;

use crate::primitives::{Canvas, ClipRect};
use crate::syntax::{SyntaxPalette, supports_highlighting, tokenize_line};
use crate::text::{FontFace, TextEngine};

/// Maximum file size eligible for plain-text / source preview.
pub const MAX_PREVIEW_TEXT_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum number of bytes loaded into memory for a text preview.
pub const PREVIEW_READ_LIMIT: usize = 256 * 1024;
/// Maximum number of lines kept for a text preview.
pub const PREVIEW_MAX_LINES: usize = 4_000;
/// Line height in DIPs used by both Finder and Desktop Quick Look text previews.
pub const PREVIEW_LINE_HEIGHT_DIP: f32 = 17.5;

/// Fits a bitmap inside `room` preserving aspect ratio, centered, and never upscaling past 1:1.
pub fn fit_bitmap_in_rect(picture: &IconBitmap, room: RectF) -> RectF {
    let (w, h) = (picture.width.max(1) as f32, picture.height.max(1) as f32);
    let share = (room.width / w).min(room.height / h).min(1.0);
    let (w, h) = ((w * share).round(), (h * share).round());
    RectF::new(
        (room.center_x() - w * 0.5).round(),
        (room.center_y() - h * 0.5).round(),
        w,
        h,
    )
}

/// Total scrollable height (in physical pixels) of a text preview with `line_count` lines.
pub fn text_preview_content_height(line_count: usize, truncated: bool, s: f32) -> f32 {
    let line_h = (PREVIEW_LINE_HEIGHT_DIP * s).round();
    let pad = (16.0 * s).round();
    let extra = if truncated { (24.0 * s).round() } else { 0.0 };
    (line_count as f32) * line_h + pad + extra
}

/// Paints an image or PDF page centered inside `room` with optional white paper backdrop for PDFs.
pub fn draw_media_preview(
    canvas: &mut Canvas<'_>,
    bitmap: &IconBitmap,
    room: RectF,
    is_pdf: bool,
    pad_px: f32,
    s: f32,
) {
    let dst = fit_bitmap_in_rect(bitmap, inset_rect(room, pad_px));
    if is_pdf {
        canvas.draw_rounded_shadow(dst, 2.0 * s, 10.0 * s, 2.0 * s, 0x40_000000);
        canvas.fill_rect(dst, 0xFF_FFFFFF);
    }
    canvas.blit_bitmap(bitmap, dst, 1.0);
}

/// Paints `frame` of a film where its `still` picture is, and nothing else: a frame of the film has
/// no holes, so it can go over the last one. Returns where that is.
pub fn draw_film_frame(canvas: &mut Canvas<'_>, still: &IconBitmap, frame: &IconBitmap, room: RectF, pad_px: f32) -> RectF {
    let dst = film_rect(still, room, pad_px);
    canvas.blit_bitmap(frame, dst, 1.0);
    dst
}

/// Where a film is shown in `room`: as large as its `still` picture fits there, in twos of pixels,
/// as frames come.
pub fn film_rect(still: &IconBitmap, room: RectF, pad_px: f32) -> RectF {
    let fits = fit_bitmap_in_rect(still, inset_rect(room, pad_px));
    let even = |side: f32| ((side * 0.5).floor() * 2.0).max(2.0);
    let (w, h) = (even(fits.width), even(fits.height));
    RectF::new((fits.center_x() - w * 0.5).round(), (fits.center_y() - h * 0.5).round(), w, h)
}

/// Paints a virtualized, syntax-highlighted text preview with line-number gutter, truncation
/// banner, and unified `mako-ui` overlay scrollbar.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_preview(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    viewport: RectF,
    lines: &[String],
    extension: &str,
    truncated: bool,
    scroll_y: f32,
    scrollbar_alpha: f32,
    tokens: &ThemeTokens,
    s: f32,
) {
    let mut body = canvas.with_clip(ClipRect::from_rect_f(viewport));
    let line_h = (PREVIEW_LINE_HEIGHT_DIP * s).round();
    let font_px = (12.0 * s).round();
    let first = (scroll_y / line_h).floor().max(0.0) as usize;
    let visible = (viewport.height / line_h).ceil() as usize + 2;
    let end = (first + visible).min(lines.len());
    let palette = SyntaxPalette::for_theme(tokens.dark, tokens.primary, tokens.secondary);
    let highlight = supports_highlighting(extension);
    let gutter_w = (42.0 * s).round();
    let code_x = viewport.x + gutter_w + (8.0 * s).round();
    let code_w = (viewport.right() - code_x - 10.0 * s).max(20.0);

    // Subtle vertical gutter hairline
    body.fill_rect(
        RectF::new(viewport.x + gutter_w, viewport.y, 1.0, viewport.height),
        tokens.separator,
    );

    for (i, line) in lines.iter().enumerate().take(end).skip(first) {
        let y = viewport.y + (i as f32) * line_h - scroll_y;
        let num_str = format!("{}", i + 1);
        let num_r = RectF::new(viewport.x, y, gutter_w - 8.0 * s, line_h);
        text.draw_text_right(
            &mut body,
            &num_str,
            num_r,
            FontFace::Mono,
            (10.5 * s).round(),
            palette.line_number,
        );
        if highlight {
            let mut x = code_x;
            let max_x = code_x + code_w;
            for (tok, kind) in tokenize_line(line, extension) {
                if x >= max_x {
                    break;
                }
                let tw = text.measure_width(tok, FontFace::Mono, font_px);
                let lr = RectF::new(x, y, (max_x - x).max(1.0), line_h);
                text.draw_text_in_rect(
                    &mut body,
                    tok,
                    lr,
                    FontFace::Mono,
                    font_px,
                    palette.color(kind),
                );
                x += tw;
            }
        } else {
            let lr = RectF::new(code_x, y, code_w, line_h);
            text.draw_text_in_rect(
                &mut body,
                line,
                lr,
                FontFace::Mono,
                font_px,
                tokens.primary,
            );
        }
    }

    if truncated {
        let note_r = RectF::new(
            viewport.x,
            viewport.bottom() - 20.0 * s,
            viewport.width,
            18.0 * s,
        );
        text.draw_text_centered(
            &mut body,
            finder_strings().preview_truncated,
            note_r,
            FontFace::Regular,
            (11.0 * s).round(),
            tokens.secondary,
        );
    }

    let content_h = text_preview_content_height(lines.len(), truncated, s);
    let max_scroll = (content_h - viewport.height).max(0.0);
    draw_overlay_scrollbar(
        &mut body,
        viewport,
        scroll_y,
        max_scroll,
        scrollbar_alpha,
        false,
        tokens,
        s,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_without_upscaling_and_preserves_aspect_ratio() {
        let room = RectF::new(0.0, 0.0, 400.0, 300.0);
        let small = fit_bitmap_in_rect(&IconBitmap::new(40, 20, vec![0; 800]), room);
        assert_eq!((small.width, small.height), (40.0, 20.0));
        assert_eq!((small.center_x(), small.center_y()), (200.0, 150.0));

        let wide = fit_bitmap_in_rect(&IconBitmap::new(800, 400, vec![0; 800 * 400]), room);
        assert_eq!((wide.width, wide.height), (400.0, 200.0));
    }

    #[test]
    fn text_preview_height_scales_with_lines_and_truncation() {
        let plain = text_preview_content_height(100, false, 1.0);
        let trunc = text_preview_content_height(100, true, 1.0);
        assert!(trunc > plain);
        assert!(text_preview_content_height(100, false, 2.0) > plain * 1.9);
    }
}

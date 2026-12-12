//! Unified thin macOS overlay scrollbar pill.

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::tokens::ThemeTokens;

/// Draws a thin rounded overlay scrollbar pill inside `viewport` when `max_scroll > 0.5`.
#[allow(clippy::too_many_arguments)]
pub fn draw_overlay_scrollbar(
    canvas: &mut Canvas<'_>,
    viewport: RectF,
    scroll: f32,
    max_scroll: f32,
    alpha: f32,
    hovered: bool,
    tokens: &ThemeTokens,
    s: f32,
) {
    if max_scroll <= 0.5 || alpha <= 0.01 || viewport.height <= 12.0 {
        return;
    }
    let pad = 4.0 * s;
    let track_h = (viewport.height - pad * 2.0).max(8.0);
    let content_h = viewport.height + max_scroll;
    let thumb_h = ((viewport.height / content_h) * track_h)
        .clamp(24.0 * s, track_h)
        .round();
    let ratio = (scroll / max_scroll).clamp(0.0, 1.0);
    let thumb_y = (viewport.y + pad + ratio * (track_h - thumb_h)).round();
    let width = ((if hovered { 6.0 } else { 4.0 }) * s).round().max(3.0);
    let thumb = RectF::new(
        (viewport.right() - width - 3.0 * s).round(),
        thumb_y,
        width,
        thumb_h,
    );
    let base_alpha = if hovered { 0.68 } else { 0.45 };
    canvas.fill_rounded_rect(
        thumb,
        width * 0.5,
        with_alpha(tokens.secondary, base_alpha * alpha.clamp(0.0, 1.0)),
    );
}

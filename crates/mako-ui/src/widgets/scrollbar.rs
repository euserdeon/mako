//! Unified thin macOS overlay scrollbar pill (vertical and horizontal).
//!
//! The thumb geometry helpers are public so hosts can hit-test exactly what is drawn.

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::tokens::ThemeTokens;

const MIN_THUMB_DP: f32 = 24.0;
const PAD_DP: f32 = 4.0;
const EDGE_INSET_DP: f32 = 3.0;

fn thumb_thickness(hovered: bool, s: f32) -> f32 {
    ((if hovered { 6.0 } else { 4.0 }) * s).round().max(3.0)
}

/// Returns `(thumb_start, thumb_len)` along a track of `viewport_len`, or `None` when nothing scrolls.
fn thumb_span(viewport_len: f32, scroll: f32, max_scroll: f32, s: f32) -> Option<(f32, f32)> {
    if max_scroll <= 0.5 || viewport_len <= 12.0 {
        return None;
    }
    let pad = PAD_DP * s;
    let track = (viewport_len - pad * 2.0).max(8.0);
    let content = viewport_len + max_scroll;
    let len = ((viewport_len / content) * track)
        .clamp(MIN_THUMB_DP * s, track)
        .round();
    let ratio = (scroll / max_scroll).clamp(0.0, 1.0);
    Some(((pad + ratio * (track - len)).round(), len))
}

/// Vertical thumb rect hugging the right edge of `viewport`.
pub fn overlay_scrollbar_thumb(
    viewport: RectF,
    scroll: f32,
    max_scroll: f32,
    hovered: bool,
    s: f32,
) -> Option<RectF> {
    let (start, len) = thumb_span(viewport.height, scroll, max_scroll, s)?;
    let width = thumb_thickness(hovered, s);
    Some(RectF::new(
        (viewport.right() - width - EDGE_INSET_DP * s).round(),
        viewport.y + start,
        width,
        len,
    ))
}

/// Horizontal thumb rect hugging the bottom edge of `viewport`.
pub fn overlay_scrollbar_thumb_horizontal(
    viewport: RectF,
    scroll: f32,
    max_scroll: f32,
    hovered: bool,
    s: f32,
) -> Option<RectF> {
    let (start, len) = thumb_span(viewport.width, scroll, max_scroll, s)?;
    let height = thumb_thickness(hovered, s);
    Some(RectF::new(
        viewport.x + start,
        (viewport.bottom() - height - EDGE_INSET_DP * s).round(),
        len,
        height,
    ))
}

/// Maps a pointer position along the track back to a scroll offset (thumb drag / track click).
/// `grab` is the pointer offset inside the thumb; pass half the thumb length for track clicks.
pub fn overlay_scrollbar_offset_at(
    viewport_len: f32,
    max_scroll: f32,
    pointer: f32,
    grab: f32,
    s: f32,
) -> f32 {
    let Some((_, len)) = thumb_span(viewport_len, 0.0, max_scroll, s) else {
        return 0.0;
    };
    let pad = PAD_DP * s;
    let usable = (viewport_len - pad * 2.0 - len).max(1.0);
    ((pointer - grab - pad) / usable).clamp(0.0, 1.0) * max_scroll
}

fn fill_thumb(canvas: &mut Canvas<'_>, thumb: RectF, alpha: f32, hovered: bool, tokens: &ThemeTokens) {
    let base_alpha = if hovered { 0.68 } else { 0.45 };
    let radius = thumb.width.min(thumb.height) * 0.5;
    canvas.fill_rounded_rect(
        thumb,
        radius,
        with_alpha(tokens.secondary, base_alpha * alpha.clamp(0.0, 1.0)),
    );
}

/// Draws a thin rounded vertical overlay scrollbar pill inside `viewport` when `max_scroll > 0.5`.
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
    if alpha <= 0.01 {
        return;
    }
    if let Some(thumb) = overlay_scrollbar_thumb(viewport, scroll, max_scroll, hovered, s) {
        fill_thumb(canvas, thumb, alpha, hovered, tokens);
    }
}

/// Horizontal counterpart of [`draw_overlay_scrollbar`], drawn along the bottom edge.
#[allow(clippy::too_many_arguments)]
pub fn draw_overlay_scrollbar_horizontal(
    canvas: &mut Canvas<'_>,
    viewport: RectF,
    scroll: f32,
    max_scroll: f32,
    alpha: f32,
    hovered: bool,
    tokens: &ThemeTokens,
    s: f32,
) {
    if alpha <= 0.01 {
        return;
    }
    if let Some(thumb) = overlay_scrollbar_thumb_horizontal(viewport, scroll, max_scroll, hovered, s)
    {
        fill_thumb(canvas, thumb, alpha, hovered, tokens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_thumb_when_content_fits() {
        let vp = RectF::new(0.0, 0.0, 200.0, 400.0);
        assert!(overlay_scrollbar_thumb(vp, 0.0, 0.0, false, 1.0).is_none());
        assert!(overlay_scrollbar_thumb_horizontal(vp, 0.0, 0.2, false, 1.0).is_none());
    }

    #[test]
    fn vertical_thumb_tracks_scroll_and_round_trips_through_offset_at() {
        let vp = RectF::new(10.0, 20.0, 200.0, 400.0);
        let top = overlay_scrollbar_thumb(vp, 0.0, 1600.0, false, 1.0).unwrap();
        let bottom = overlay_scrollbar_thumb(vp, 1600.0, 1600.0, false, 1.0).unwrap();
        assert_eq!(top.y, vp.y + PAD_DP);
        assert!((bottom.bottom() - (vp.bottom() - PAD_DP)).abs() <= 1.0);
        assert!(top.right() <= vp.right());

        let mid = overlay_scrollbar_thumb(vp, 800.0, 1600.0, true, 1.0).unwrap();
        let grab = mid.height * 0.5;
        let back = overlay_scrollbar_offset_at(vp.height, 1600.0, mid.y - vp.y + grab, grab, 1.0);
        assert!((back - 800.0).abs() < 8.0, "round trip drifted: {back}");
    }

    #[test]
    fn horizontal_thumb_hugs_bottom_edge() {
        let vp = RectF::new(0.0, 0.0, 600.0, 300.0);
        let t = overlay_scrollbar_thumb_horizontal(vp, 300.0, 600.0, false, 2.0).unwrap();
        assert!(t.bottom() <= vp.bottom());
        assert!(t.width < vp.width && t.height < 20.0);
    }
}

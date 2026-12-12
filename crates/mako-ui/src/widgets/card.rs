//! Golden Gate grouped cards, hairline separators, and section headers.

use crate::canvas::Canvas;
use crate::geom::RectF;
use crate::text::{FontFace, TextEngine};
use crate::tokens::{CornerRadius, ThemeTokens, Typography};

/// Draws a Golden Gate grouped card (`12dp` radius + specular top/bottom rim).
pub fn draw_card(canvas: &mut Canvas<'_>, rect: RectF, tokens: &ThemeTokens, s: f32) {
    let radius = (CornerRadius::CARD * s).round();
    canvas.fill_rounded_rect(rect, radius, tokens.card);
    canvas.stroke_rounded_rect_specular(rect, radius, tokens.card_rim, tokens.card_rim_low);
}

/// Draws a 1dp hairline horizontal divider aligned to physical pixels.
pub fn draw_divider(
    canvas: &mut Canvas<'_>,
    x: f32,
    y: f32,
    width: f32,
    tokens: &ThemeTokens,
    s: f32,
) {
    canvas.fill_rect(
        RectF::new(x, y, width, (1.0 * s).round().max(1.0)),
        tokens.separator,
    );
}

/// Draws a 13pt semibold section title above a grouped card.
pub fn draw_section_header(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    rect: RectF,
    label: &str,
    tokens: &ThemeTokens,
    s: f32,
) {
    text.draw_text_in_rect(
        canvas,
        label,
        rect,
        FontFace::Semibold,
        (Typography::BODY * s).round(),
        tokens.primary,
    );
}

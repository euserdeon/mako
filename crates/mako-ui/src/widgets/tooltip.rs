//! Canonical Golden Gate floating tooltip pill rendered via `TextEngine` and `ThemeTokens`.

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::text::{FontFace, TextEngine};
use crate::tokens::{CornerRadius, ThemeTokens, Typography};

const PAD_X_DIP: f32 = 9.0;
const HEIGHT_DIP: f32 = 24.0;

/// Measures the physical pixel `(width, height)` required for a tooltip showing `label` at `scale`.
pub fn measure_tooltip(text: &mut TextEngine, label: &str, s: f32) -> (f32, f32) {
    let font_px = (Typography::CAPTION * s).round();
    let tw = text.measure_width(label, FontFace::Semibold, font_px).ceil();
    ((tw + PAD_X_DIP * 2.0 * s).ceil(), (HEIGHT_DIP * s).round())
}

/// Draws a Golden Gate tooltip pill inside `rect` with shadow, specular rim, and centered label.
pub fn draw_tooltip(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    rect: RectF,
    label: &str,
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_tooltip_with_alpha(canvas, text, rect, label, tokens, s, 1.0);
}

/// Draws a Golden Gate tooltip pill faded by `alpha` (`0.0..=1.0`).
#[allow(clippy::too_many_arguments)]
pub fn draw_tooltip_with_alpha(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    rect: RectF,
    label: &str,
    tokens: &ThemeTokens,
    s: f32,
    alpha: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.004 || label.is_empty() || rect.width <= 4.0 || rect.height <= 4.0 {
        return;
    }
    let scale_alpha = |argb: u32| with_alpha(argb, ((argb >> 24) as f32 / 255.0) * a);
    let radius = (CornerRadius::ROW_PILL * s)
        .round()
        .min(rect.height * 0.5);
    canvas.drop_shadow(
        rect,
        radius,
        6.0 * s,
        2.0 * s,
        with_alpha(tokens.panel_shadow, 0.9 * a),
    );
    let fill = if tokens.dark {
        with_alpha(tokens.card, 0.94 * a)
    } else {
        with_alpha(tokens.background, 0.96 * a)
    };
    canvas.fill_rounded_rect(rect, radius, fill);
    canvas.stroke_rounded_rect_specular(
        rect,
        radius,
        scale_alpha(tokens.panel_rim),
        scale_alpha(tokens.panel_rim_low),
    );
    text.draw_text_centered(
        canvas,
        label,
        rect,
        FontFace::Semibold,
        (Typography::CAPTION * s).round(),
        scale_alpha(tokens.primary),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_measures_and_renders_in_light_and_dark() {
        let mut text = TextEngine::default();
        let (w, h) = measure_tooltip(&mut text, "Configurações", 1.5);
        assert!(w > 20.0 && h >= 36.0);
        for dark in [false, true] {
            let tokens = ThemeTokens::new(dark);
            let mut pixels = vec![tokens.background; 240 * 80];
            let mut canvas = Canvas::new(&mut pixels, 240, 80);
            draw_tooltip(
                &mut canvas,
                &mut text,
                RectF::new(16.0, 16.0, w.min(200.0), h),
                "Configurações",
                &tokens,
                1.5,
            );
            assert!(pixels.iter().any(|&p| p != tokens.background));
        }

        // Alpha 0.0 draws nothing; alpha 0.5 fades relative to alpha 1.0.
        let tokens = ThemeTokens::new(true);
        let rect = RectF::new(16.0, 16.0, w.min(200.0), h);
        let mut zero = vec![tokens.background; 240 * 80];
        let mut c0 = Canvas::new(&mut zero, 240, 80);
        draw_tooltip_with_alpha(&mut c0, &mut text, rect, "Configurações", &tokens, 1.5, 0.0);
        assert!(zero.iter().all(|&p| p == tokens.background));
        let mut half = vec![tokens.background; 240 * 80];
        let mut ch = Canvas::new(&mut half, 240, 80);
        draw_tooltip_with_alpha(&mut ch, &mut text, rect, "Configurações", &tokens, 1.5, 0.5);
        assert!(half.iter().any(|&p| p != tokens.background));
        let mut full = vec![tokens.background; 240 * 80];
        let mut cf = Canvas::new(&mut full, 240, 80);
        draw_tooltip_with_alpha(&mut cf, &mut text, rect, "Configurações", &tokens, 1.5, 1.0);
        assert_ne!(half, full);
    }
}

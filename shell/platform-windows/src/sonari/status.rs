//! The status bar, Safari's: where a link goes, in a small pill at the page's bottom-left corner,
//! drawn by Sonari in the layer over the page. It never takes the mouse.

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens, Typography};

/// Room around the pill in its layer, for its shadow.
const PAD: f32 = 8.0;
const HEIGHT: f32 = 22.0;
/// The pill takes no more than this of the page's width.
const MOST: f32 = 0.6;

/// `text` cut to `width` with an ellipsis at the end.
fn fit(text: &str, width: f32, measure: &mut dyn FnMut(&str) -> f32) -> String {
    if measure(text) <= width {
        return text.to_string();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    // The longest start that still fits with the ellipsis after it.
    let (mut low, mut high) = (0, ends.len());
    while low < high {
        let mid = (low + high).div_ceil(2);
        let cut = ends.get(mid).copied().unwrap_or(text.len());
        if measure(&format!("{}…", &text[..cut])) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    format!("{}…", &text[..ends.get(low).copied().unwrap_or(text.len())])
}

/// The layer for `words` over `page`: where it goes in the window, and its pixels.
pub(super) fn draw(
    text: &mut TextEngine,
    words: &str,
    page: RectF,
    palette: &ThemeTokens,
    s: f32,
    pixels: &mut Vec<u32>,
) -> RectF {
    let px = (Typography::FOOTNOTE * s).round();
    let inside = (8.0 * s).round();
    let most = (page.width * MOST - inside * 2.0).max(40.0 * s);
    let shown = fit(words, most, &mut |t| text.measure_width(t, FontFace::Regular, px));
    let width = (text.measure_width(&shown, FontFace::Regular, px) + inside * 2.0).ceil();
    let height = (HEIGHT * s).round();
    let pad = (PAD * s).round();
    let layer = RectF::new(
        (page.x + 4.0 * s).round() - pad,
        (page.bottom() - 4.0 * s).round() - height - pad,
        width + pad * 2.0,
        height + pad * 2.0,
    );
    let (w, h) = (layer.width as usize, layer.height as usize);
    pixels.clear();
    pixels.resize(w * h, 0);
    let mut canvas = Canvas::new(pixels, w, h);
    let pill = RectF::new(pad, pad, width, height);
    let radius = (6.0 * s).round();
    canvas.drop_shadow(pill, radius, 6.0 * s, 1.5 * s, 0x40_000000);
    canvas.fill_rounded_rect(pill, radius, if palette.dark { 0xF2_2C2C2F } else { 0xF5_F6F6F8 });
    canvas.stroke_rounded_rect_specular(pill, radius, palette.panel_rim, palette.panel_rim_low);
    let line = RectF::new(pill.x + inside, pill.y, pill.width - inside * 2.0 + 4.0, pill.height);
    text.draw_text_in_rect(&mut canvas, &shown, line, FontFace::Regular, px, palette.primary);
    layer
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn a_long_address_is_cut_with_an_ellipsis() {
        let mut measure = |t: &str| t.chars().count() as f32;
        assert_eq!(fit("abc", 10.0, &mut measure), "abc");
        assert_eq!(fit("abcdefghij", 5.0, &mut measure), "abcd…");
        assert_eq!(fit("ação é longa", 4.0, &mut measure), "açã…");
    }
}

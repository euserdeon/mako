//! Cached TrueType grayscale text engine backed by `fontdue` with 5x7 bitmap fallback.

use std::cell::OnceCell;
use std::collections::HashMap;

use fontdue::{Font, FontSettings, Metrics};
use shell_ports::{GlyphFallback, MakesFallback, SystemFonts};

use crate::bitmap_font::{
    draw_text_premul as fallback_draw_text, measure_text_width as fallback_measure,
};
use crate::canvas::{Canvas, ClipRect};
use crate::geom::RectF;

/// Typography weight / family slot used across Mako UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    Regular,
    Semibold,
    Bold,
    Italic,
    BoldItalic,
    Mono,
}

/// Optional inline decoration applied when rendering a rich-text span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpanDecoration {
    pub underline: bool,
    pub strikethrough: bool,
    /// Optional straight-ARGB background highlight color behind the span.
    pub highlight_argb: Option<u32>,
}

/// The largest text drawn, in pixels: the launcher's clock on a display at 300%.
const MAX_TEXT_PX: f32 = 240.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: FontFace,
    ch: char,
    /// Size quantized in half-pixels (`(px * 2.0).round() as u16`).
    size_half_px: u16,
}

#[derive(Debug, Clone)]
struct CachedGlyph {
    metrics: Metrics,
    bitmap: Vec<u8>,
}

/// Cached TrueType glyph rasterizer & layout helper.
pub struct TextEngine {
    regular: Option<Font>,
    semibold: Option<Font>,
    bold: Option<Font>,
    italic: Option<Font>,
    bold_italic: Option<Font>,
    mono: Option<Font>,
    cache: HashMap<GlyphKey, CachedGlyph>,
    /// Makes the next, and what draws the characters that none of the fonts has.
    makes_fallback: Option<MakesFallback>,
    fallback: OnceCell<Option<Box<dyn GlyphFallback>>>,
    /// Gentle stem-darkening gamma LUT for crisp macOS-like legibility on dark & light surfaces.
    gamma_lut: [u8; 256],
    /// The texts cut to fit, while a test watches them.
    cut: Option<Vec<String>>,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::from_system_fonts(&SystemFonts::default())
    }
}

impl TextEngine {
    pub fn from_system_fonts(fonts: &SystemFonts) -> Self {
        let settings = FontSettings {
            collection_index: 0,
            scale: 40.0,
            ..FontSettings::default()
        };
        let regular = (!fonts.regular.is_empty())
            .then(|| Font::from_bytes(fonts.regular.as_slice(), settings).ok())
            .flatten();
        let semibold = (!fonts.semibold.is_empty())
            .then(|| Font::from_bytes(fonts.semibold.as_slice(), settings).ok())
            .flatten();
        let bold = (!fonts.bold.is_empty())
            .then(|| Font::from_bytes(fonts.bold.as_slice(), settings).ok())
            .flatten();
        let italic = (!fonts.italic.is_empty())
            .then(|| Font::from_bytes(fonts.italic.as_slice(), settings).ok())
            .flatten();
        let bold_italic = (!fonts.bold_italic.is_empty())
            .then(|| Font::from_bytes(fonts.bold_italic.as_slice(), settings).ok())
            .flatten();
        let mono = (!fonts.mono.is_empty())
            .then(|| Font::from_bytes(fonts.mono.as_slice(), settings).ok())
            .flatten();

        let mut gamma_lut = [0u8; 256];
        for (i, slot) in gamma_lut.iter_mut().enumerate() {
            let v = i as f32 / 255.0;
            *slot = (v.powf(0.86) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }

        Self {
            regular,
            semibold,
            bold,
            italic,
            bold_italic,
            mono,
            cache: HashMap::with_capacity(512),
            makes_fallback: fonts.fallback,
            fallback: OnceCell::new(),
            gamma_lut,
            cut: None,
        }
    }

    pub fn has_truetype(&self) -> bool {
        self.regular.is_some()
    }

    pub fn has_mono(&self) -> bool {
        self.mono.is_some()
    }

    /// Installs the monospace TrueType face lazily on first monospace text preview.
    pub fn set_mono_font(&mut self, bytes: &[u8]) {
        if bytes.is_empty() || self.mono.is_some() {
            return;
        }
        let settings = FontSettings {
            collection_index: 0,
            scale: 40.0,
            ..FontSettings::default()
        };
        if let Ok(font) = Font::from_bytes(bytes, settings) {
            self.mono = Some(font);
        }
    }

    /// Installs the bold TrueType face lazily when first requested by a rich-text view.
    pub fn set_bold_font(&mut self, bytes: &[u8]) {
        Self::install_optional_font(&mut self.bold, bytes);
    }

    /// Installs the italic TrueType face lazily when first requested by a rich-text view.
    pub fn set_italic_font(&mut self, bytes: &[u8]) {
        Self::install_optional_font(&mut self.italic, bytes);
    }

    /// Installs the bold-italic TrueType face lazily when first requested by a rich-text view.
    pub fn set_bold_italic_font(&mut self, bytes: &[u8]) {
        Self::install_optional_font(&mut self.bold_italic, bytes);
    }

    fn install_optional_font(slot: &mut Option<Font>, bytes: &[u8]) {
        if bytes.is_empty() || slot.is_some() {
            return;
        }
        let settings = FontSettings {
            collection_index: 0,
            scale: 40.0,
            ..FontSettings::default()
        };
        if let Ok(font) = Font::from_bytes(bytes, settings) {
            *slot = Some(font);
        }
    }

    fn font_for(&self, face: FontFace) -> Option<&Font> {
        match face {
            FontFace::Regular => self.regular.as_ref(),
            FontFace::Semibold => self.semibold.as_ref().or(self.regular.as_ref()),
            FontFace::Bold => self
                .bold
                .as_ref()
                .or(self.semibold.as_ref())
                .or(self.regular.as_ref()),
            FontFace::Italic => self.italic.as_ref().or(self.regular.as_ref()),
            FontFace::BoldItalic => self
                .bold_italic
                .as_ref()
                .or(self.bold.as_ref())
                .or(self.semibold.as_ref())
                .or(self.italic.as_ref())
                .or(self.regular.as_ref()),
            FontFace::Mono => self.mono.as_ref().or(self.regular.as_ref()),
        }
    }

    /// Whether there is a drawing of `ch`.
    pub fn can_draw(&self, ch: char, face: FontFace) -> bool {
        self.font_for(face).is_none_or(|font| font.lookup_glyph_index(ch) != 0)
            || self.fallback().is_some_and(|fallback| fallback.has(ch))
    }

    fn fallback(&self) -> Option<&dyn GlyphFallback> {
        self.fallback.get_or_init(|| self.makes_fallback.and_then(|make| make())).as_deref()
    }

    /// `text` without what its font has no drawing of (emoji, mostly), which would come out as
    /// empty boxes. All of it when there would be nothing left.
    pub fn without_missing(&self, text: &str, face: FontFace) -> String {
        let there: String =
            text.chars().filter(|ch| ch.is_whitespace() || self.can_draw(*ch, face)).collect();
        let there = there.split_whitespace().collect::<Vec<_>>().join(" ");
        if there.is_empty() { text.to_string() } else { there }
    }

    fn get_or_rasterize(&mut self, face: FontFace, ch: char, size_px: f32) -> Option<&CachedGlyph> {
        let size_half_px = (size_px.clamp(8.0, MAX_TEXT_PX) * 2.0).round() as u16;
        let key = GlyphKey {
            face,
            ch,
            size_half_px,
        };
        if !self.cache.contains_key(&key) {
            if self.cache.len() > 8192 {
                self.cache.clear();
            }
            let font = self.font_for(face)?;
            let actual_px = (size_half_px as f32) * 0.5;
            let drawn = (font.lookup_glyph_index(ch) == 0 && !ch.is_whitespace())
                .then(|| {
                    let is_bold = matches!(
                        face,
                        FontFace::Semibold | FontFace::Bold | FontFace::BoldItalic
                    );
                    self.fallback()?.glyph(ch, is_bold, actual_px)
                })
                .flatten();
            let (metrics, mut bitmap) = match drawn {
                Some(glyph) => {
                    let metrics = Metrics {
                        xmin: glyph.left,
                        ymin: glyph.bottom,
                        width: glyph.width,
                        height: glyph.height,
                        advance_width: glyph.advance,
                        ..Metrics::default()
                    };
                    (metrics, glyph.coverage)
                }
                None => font.rasterize(ch, actual_px),
            };
            for cov in &mut bitmap {
                *cov = self.gamma_lut[*cov as usize];
            }
            self.cache.insert(key, CachedGlyph { metrics, bitmap });
        }
        self.cache.get(&key)
    }

    /// Measures horizontal advance width of `text` in pixels.
    pub fn measure_width(&mut self, text: &str, face: FontFace, size_px: f32) -> f32 {
        if !self.has_truetype() {
            let scale = (size_px / 9.0).round().max(1.0) as usize;
            return fallback_measure(text, scale) as f32;
        }
        let mut width = 0.0_f32;
        for ch in text.chars() {
            if let Some(g) = self.get_or_rasterize(face, ch, size_px) {
                width += g.metrics.advance_width;
            }
        }
        width
    }

    /// Measures cumulative x-offsets (`0..=chars.len()`) for rich-text caret & hit-testing.
    pub fn measure_char_offsets(&mut self, text: &str, face: FontFace, size_px: f32) -> Vec<f32> {
        let mut xs = Vec::with_capacity(text.chars().count() + 1);
        let mut acc = 0.0_f32;
        xs.push(0.0);
        for ch in text.chars() {
            let adv = if self.has_truetype() {
                self.get_or_rasterize(face, ch, size_px)
                    .map_or(size_px * 0.5, |g| g.metrics.advance_width)
            } else {
                let scale = (size_px / 9.0).round().max(1.0) as usize;
                (6 * scale) as f32
            };
            acc += adv;
            xs.push(acc);
        }
        xs
    }

    /// Draws a rich-text span at `(x0, baseline_y)` with optional highlight background, underline,
    /// and strikethrough, returning its horizontal advance width in pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_decorated_span(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        x0: f32,
        baseline_y: f32,
        face: FontFace,
        size_px: f32,
        text_argb: u32,
        decor: SpanDecoration,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let width = self.measure_width(text, face, size_px);
        if let Some(bg) = decor.highlight_argb {
            let top = (baseline_y - size_px * 0.88).round();
            let h = (size_px * 1.18).round().max(1.0);
            canvas.fill_rounded_rect(RectF::new(x0 - 1.0, top, width + 2.0, h), 3.0, bg);
        }
        self.draw_baseline(canvas, text, x0, baseline_y, face, size_px, text_argb);
        let stroke_h = (size_px / 13.0).max(1.0).round();
        if decor.underline {
            let uy = (baseline_y + (size_px * 0.14).max(1.5)).round();
            canvas.fill_rect(RectF::new(x0, uy, width, stroke_h), text_argb);
        }
        if decor.strikethrough {
            let sy = (baseline_y - size_px * 0.28).round();
            canvas.fill_rect(RectF::new(x0, sy, width, stroke_h), text_argb);
        }
        width
    }

    /// Draws single-line text clipped to `rect` (with automatic `"..."` truncation), vertically
    /// centered inside `rect`.
    pub fn draw_text_in_rect(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        if text.is_empty() || rect.width <= 4.0 || rect.height <= 4.0 || !canvas.is_visible(rect) {
            return;
        }
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        let display = self.ellipsize(text, face, size_px, rect.width);
        let baseline_y = rect.center_y() + size_px * 0.34;
        self.draw_baseline(&mut sub, &display, rect.x, baseline_y, face, size_px, argb);
    }

    /// Draws right-aligned single-line text vertically centered inside `rect`.
    pub fn draw_text_right(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        if text.is_empty() || rect.width <= 4.0 || !canvas.is_visible(rect) {
            return;
        }
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        let display = self.ellipsize(text, face, size_px, rect.width);
        let tw = self.measure_width(&display, face, size_px);
        let x = (rect.right() - tw).max(rect.x);
        let baseline_y = rect.center_y() + size_px * 0.34;
        self.draw_baseline(&mut sub, &display, x, baseline_y, face, size_px, argb);
    }

    /// Draws horizontally & vertically centered single-line text inside `rect`.
    pub fn draw_text_centered(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        if text.is_empty() || rect.width <= 4.0 || !canvas.is_visible(rect) {
            return;
        }
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        let display = self.ellipsize(text, face, size_px, rect.width);
        let tw = self.measure_width(&display, face, size_px);
        let x = rect.x + ((rect.width - tw) * 0.5).max(0.0);
        let baseline_y = rect.center_y() + size_px * 0.34;
        self.draw_baseline(&mut sub, &display, x, baseline_y, face, size_px, argb);
    }

    /// Draws up to 2 centered lines of text (used for Icon/Grid View labels).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_two_lines_centered(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
        selected_pill_bg: Option<u32>,
    ) {
        if text.is_empty() || rect.width <= 8.0 {
            return;
        }
        let max_w = rect.width;
        let (line1, line2) = self.split_two_lines(text, face, size_px, max_w);
        let line_h = (size_px * 1.28).round();

        for (i, line) in [&line1, &line2].iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let tw = self.measure_width(line, face, size_px).min(max_w);
            let lx = rect.x + ((max_w - tw) * 0.5).max(0.0);
            let ly = rect.y + (i as f32) * line_h;
            if let Some(pill_bg) = selected_pill_bg {
                let pad_x = 5.0;
                canvas.fill_rounded_rect(
                    RectF::new(
                        (lx - pad_x).max(rect.x),
                        ly,
                        (tw + pad_x * 2.0).min(rect.width),
                        line_h,
                    ),
                    4.0,
                    pill_bg,
                );
            }
            let mut sub = canvas.with_clip(ClipRect::from_rect_f(RectF::new(
                rect.x,
                ly,
                rect.width,
                line_h + 2.0,
            )));
            self.draw_baseline(&mut sub, line, lx, ly + size_px * 0.92, face, size_px, argb);
        }
    }

    /// Draws an editable text field with optional selection highlight and caret.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_editable_text(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        text_argb: u32,
        selection: Option<(usize, usize)>,
        selection_bg: u32,
        cursor_char: usize,
        caret_argb: u32,
    ) {
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        let mut char_xs = Vec::with_capacity(text.chars().count() + 1);
        let mut x_acc = 0.0_f32;
        char_xs.push(0.0);
        for ch in text.chars() {
            let adv = if self.has_truetype() {
                self.get_or_rasterize(face, ch, size_px)
                    .map_or(size_px * 0.5, |g| g.metrics.advance_width)
            } else {
                6.0
            };
            x_acc += adv;
            char_xs.push(x_acc);
        }

        let cur_idx = cursor_char.min(char_xs.len().saturating_sub(1));
        let caret_rel_x = char_xs[cur_idx];
        let scroll_x = (caret_rel_x - (rect.width - 8.0)).max(0.0);
        let draw_x = rect.x + 4.0 - scroll_x;

        if let Some((a, b)) = selection {
            let lo = a.min(b).min(char_xs.len().saturating_sub(1));
            let hi = a.max(b).min(char_xs.len().saturating_sub(1));
            if hi > lo {
                let sx0 = draw_x + char_xs[lo];
                let sx1 = draw_x + char_xs[hi];
                sub.fill_rounded_rect(
                    RectF::new(
                        sx0,
                        rect.y + 2.0,
                        (sx1 - sx0).max(2.0),
                        (rect.height - 4.0).max(6.0),
                    ),
                    3.0,
                    selection_bg,
                );
            }
        }

        let baseline_y = rect.center_y() + size_px * 0.34;
        self.draw_baseline(&mut sub, text, draw_x, baseline_y, face, size_px, text_argb);

        let cx = (draw_x + caret_rel_x).round();
        sub.fill_rect(
            RectF::new(cx, rect.y + 3.0, 1.5, (rect.height - 6.0).max(8.0)),
            caret_argb,
        );
    }

    /// From here on, keeps the texts that had to be cut to fit: a test reads them to find the
    /// labels a translation made too long.
    pub fn watch_cut(&mut self) {
        self.cut = Some(Vec::new());
    }

    /// The texts cut since the last call, when they are being watched.
    pub fn take_cut(&mut self) -> Vec<String> {
        self.cut.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Truncates `text` to fit within `max_width`, appending `"..."` if truncated.
    pub fn ellipsize(&mut self, text: &str, face: FontFace, size_px: f32, max_width: f32) -> String {
        if self.measure_width(text, face, size_px) <= max_width {
            return text.to_string();
        }
        if let Some(cut) = &mut self.cut {
            cut.push(text.to_string());
        }
        let ellipsis = "...";
        let ell_w = self.measure_width(ellipsis, face, size_px);
        let budget = (max_width - ell_w).max(0.0);
        let mut out = String::new();
        let mut acc = 0.0_f32;
        for ch in text.chars() {
            let w = if self.has_truetype() {
                self.get_or_rasterize(face, ch, size_px)
                    .map_or(size_px * 0.5, |g| g.metrics.advance_width)
            } else {
                6.0
            };
            if acc + w > budget {
                break;
            }
            acc += w;
            out.push(ch);
        }
        out.push_str(ellipsis);
        out
    }

    fn split_two_lines(
        &mut self,
        text: &str,
        face: FontFace,
        size_px: f32,
        max_w: f32,
    ) -> (String, String) {
        if self.measure_width(text, face, size_px) <= max_w {
            return (text.to_string(), String::new());
        }
        let mut split_byte = 0usize;
        let mut last_space = None;
        let mut acc = 0.0_f32;
        for (byte_idx, ch) in text.char_indices() {
            let w = if self.has_truetype() {
                self.get_or_rasterize(face, ch, size_px)
                    .map_or(size_px * 0.5, |g| g.metrics.advance_width)
            } else {
                6.0
            };
            if acc + w > max_w && byte_idx > 0 {
                split_byte = last_space.unwrap_or(byte_idx);
                break;
            }
            if ch == ' ' || ch == '-' || ch == '_' {
                last_space = Some(byte_idx + ch.len_utf8());
            }
            acc += w;
            split_byte = byte_idx + ch.len_utf8();
        }
        let line1 = text[..split_byte].trim_end().to_string();
        let rest = text[split_byte..].trim_start();
        let line2 = if rest.is_empty() {
            String::new()
        } else {
            self.ellipsize(rest, face, size_px, max_w)
        };
        (line1, line2)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_baseline(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        x0: f32,
        baseline_y: f32,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        if !self.has_truetype() {
            let scale = (size_px / 9.0).round().max(1.0) as usize;
            let ty = (baseline_y - (7 * scale) as f32).round() as i32;
            fallback_draw_text(
                canvas.pixels,
                (canvas.width, canvas.height),
                text,
                (x0.round() as i32, ty),
                argb,
                1.0,
                scale,
            );
            return;
        }

        let mut pen_x = x0;
        for ch in text.chars() {
            if pen_x > canvas.clip.x1 as f32 {
                break;
            }
            let glyph = match self.get_or_rasterize(face, ch, size_px) {
                Some(g) => g,
                None => continue,
            };
            let gx = (pen_x + glyph.metrics.xmin as f32).round() as i32;
            let gy = (baseline_y - glyph.metrics.height as f32 - glyph.metrics.ymin as f32).round()
                as i32;
            let gw = glyph.metrics.width;
            let gh = glyph.metrics.height;
            let adv = glyph.metrics.advance_width;

            if gw > 0 && gh > 0 && gx + gw as i32 > canvas.clip.x0 {
                canvas.blit_alpha_mask(&glyph.bitmap, gw, gh, gx, gy, argb);
            }
            pen_x += adv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_text_measures_and_ellipsizes_safely() {
        let mut engine = TextEngine::default();
        let w = engine.measure_width("Documents", FontFace::Regular, 13.0);
        assert!(w > 10.0);
        let truncated =
            engine.ellipsize("A_Very_Long_Filename_Example.txt", FontFace::Regular, 13.0, 50.0);
        assert!(truncated.ends_with("..."));
    }

    #[test]
    fn rich_font_faces_fall_back_cleanly_and_draw_decorations() {
        let mut engine = TextEngine::default();
        for face in [
            FontFace::Regular,
            FontFace::Semibold,
            FontFace::Bold,
            FontFace::Italic,
            FontFace::BoldItalic,
            FontFace::Mono,
        ] {
            let offsets = engine.measure_char_offsets("Notes", face, 14.0);
            assert_eq!(offsets.len(), 6);
            assert!(offsets[5] > offsets[0]);
        }

        let mut pixels = vec![0xFF_FFFFFFu32; 120 * 40];
        let mut canvas = Canvas::new(&mut pixels, 120, 40);
        let adv = engine.draw_decorated_span(
            &mut canvas,
            "Hi",
            10.0,
            24.0,
            FontFace::BoldItalic,
            14.0,
            0xFF_1D1D22,
            SpanDecoration {
                underline: true,
                strikethrough: true,
                highlight_argb: Some(0x88_FFD60A),
            },
        );
        assert!(adv > 0.0);
        assert!(pixels.iter().any(|&p| p != 0xFF_FFFFFF));
    }
}

//! Crisp text for the shell's own glass surfaces: the top menu bar and its panels.
//!
//! The same `fontdue` engine as Settings and the Finder (gamma-shaped grayscale coverage, glyphs
//! cached after the first frame), drawn into the surfaces' premultiplied BGRA buffers. GDI's
//! grayscale antialiasing looked soft and smeared beside them.

use std::cell::RefCell;

use mako_ui::{Canvas, ClipRect, FontFace, TextEngine};
use shell_ports::FontSourcePort;
use shell_ui::RectF;

use crate::finder_fonts::Win32FontSource;

thread_local! {
    /// One engine per UI thread: its glyph cache makes every later frame free of rasterizing.
    static ENGINE: RefCell<Option<TextEngine>> = const { RefCell::new(None) };
}

/// Runs `f` with this thread's text engine, loading the UI fonts the first time.
fn with_engine<R>(f: impl FnOnce(&mut TextEngine) -> R) -> R {
    ENGINE.with(|cell| {
        let mut slot = cell.borrow_mut();
        let engine = slot
            .get_or_insert_with(|| TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts()));
        f(engine)
    })
}

/// How a line sits in its box, horizontally (it is always centered vertically).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Align {
    Left,
    Center,
    Right,
}

/// A text style: face and size in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct TextStyle {
    pub face: FontFace,
    pub size_px: f32,
}

impl TextStyle {
    pub(crate) fn new(semibold: bool, size_dip: f32, scale: f32) -> Self {
        Self {
            face: if semibold {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            size_px: (size_dip * scale).max(6.0),
        }
    }
}

/// Straight-alpha `0xAARRGGBB` for the engine.
pub(crate) fn argb(rgb: (u8, u8, u8), alpha: f32) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    (a << 24) | (u32::from(rgb.0) << 16) | (u32::from(rgb.1) << 8) | u32::from(rgb.2)
}

/// Draws one line in `rect` (pixels of a `width` x `height` premultiplied buffer), cut short with
/// an ellipsis if it does not fit.
pub(crate) fn draw_line(
    pixels: &mut [u32],
    (width, height): (usize, usize),
    text: &str,
    rect: RectF,
    style: TextStyle,
    align: Align,
    color: u32,
) {
    draw_line_clipped(
        pixels,
        (width, height),
        text,
        rect,
        None,
        style,
        align,
        color,
    );
}

/// `draw_line`, drawing nothing outside `clip` (pixels) when given.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_line_clipped(
    pixels: &mut [u32],
    (width, height): (usize, usize),
    text: &str,
    rect: RectF,
    clip: Option<RectF>,
    style: TextStyle,
    align: Align,
    color: u32,
) {
    if text.is_empty() || width == 0 || height == 0 || pixels.len() < width * height {
        return;
    }
    let mut full = Canvas::new(&mut pixels[..width * height], width, height);
    let mut canvas = match clip {
        Some(clip) => full.with_clip(ClipRect::from_rect_f(clip)),
        None => full.with_clip(ClipRect::from_size(width, height)),
    };
    if canvas.clip.is_empty() {
        return;
    }
    with_engine(|engine| match align {
        Align::Left => {
            engine.draw_text_in_rect(&mut canvas, text, rect, style.face, style.size_px, color);
        }
        Align::Center => {
            engine.draw_text_centered(&mut canvas, text, rect, style.face, style.size_px, color);
        }
        Align::Right => {
            engine.draw_text_right(&mut canvas, text, rect, style.face, style.size_px, color);
        }
    });
}

/// The width of `text` in pixels.
pub(crate) fn measure(text: &str, style: TextStyle) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    with_engine(|engine| engine.measure_width(text, style.face, style.size_px))
}

/// Whether `text` is wider than `most` pixels, at little cost: none of its letters is drawn.
pub(crate) fn is_wider(text: &str, style: TextStyle, most: f32) -> bool {
    with_engine(|engine| engine.is_wider(text, style.face, style.size_px, most))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_alpha_packs_as_the_engine_reads_it() {
        assert_eq!(argb((0x12, 0x34, 0x56), 1.0), 0xFF12_3456);
        assert_eq!(argb((0xFF, 0xFF, 0xFF), 0.0) >> 24, 0);
        assert_eq!(argb((0, 0, 0), 2.0) >> 24, 0xFF);
    }

    #[test]
    fn what_is_wider_is_known_without_drawing_it() {
        let style = TextStyle::new(false, 13.0, 1.25);
        for text in ["Relatório do cliente", "iiii", "a b\tc"] {
            let wide = measure(text, style);
            assert!(is_wider(text, style, wide - 0.1), "{text:?}");
            assert!(!is_wider(text, style, wide + 0.1), "{text:?}");
        }
        assert!(!is_wider("", style, 0.0));
        // Drawn by another font, each is a square.
        let (ten, px) = ("漢字漢字漢字漢字漢字", 16.5);
        assert!(is_wider(ten, style, 9.5 * px) && !is_wider(ten, style, 10.5 * px));
    }

    #[test]
    fn a_style_is_sized_in_physical_pixels() {
        let style = TextStyle::new(true, 13.0, 1.5);
        assert_eq!(style.face, FontFace::Semibold);
        assert!((style.size_px - 19.5).abs() < f32::EPSILON);
    }

    #[test]
    fn nothing_is_drawn_outside_a_buffer_too_small_for_its_size() {
        let mut pixels = vec![0u32; 4];
        draw_line(
            &mut pixels,
            (10, 10),
            "Wi-Fi",
            RectF::new(0.0, 0.0, 10.0, 10.0),
            TextStyle::new(false, 13.0, 1.0),
            Align::Left,
            0xFF00_0000,
        );
        assert!(pixels.iter().all(|&p| p == 0));
    }
}

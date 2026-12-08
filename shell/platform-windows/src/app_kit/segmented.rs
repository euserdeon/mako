//! The segmented control: a capsule track whose selected segment is a lifted pill.

use finder_render::primitives::Canvas;
use finder_render::text::{FontFace, TextEngine};
use shell_ui::RectF;

use super::paint::with_alpha;
use super::palette::Palette;

/// One segment as it is drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Segment<'a> {
    pub rect: RectF,
    pub label: &'a str,
    pub selected: bool,
    pub hovered: bool,
    /// Has the keyboard focus (draws the focus ring).
    pub focused: bool,
    /// Recedes: the option does not apply right now.
    pub dimmed: bool,
}

/// Draws the track and its segments, left to right.
pub(crate) fn draw_segmented(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[Segment<'_>],
    palette: &Palette,
    s: f32,
) {
    let fade = |color: u32, dimmed: bool| {
        if dimmed {
            with_alpha(color, 0.45)
        } else {
            color
        }
    };
    canvas.fill_rounded_rect(track, track.height * 0.5, palette.track_fill);
    for pair in segments.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if !left.selected && !right.selected {
            let a = left.rect;
            canvas.fill_rect(
                RectF::new(
                    a.right().round(),
                    a.y + 5.0 * s,
                    s.round().max(1.0),
                    a.height - 10.0 * s,
                ),
                palette.segment_divider,
            );
        }
    }
    for segment in segments {
        let rect = segment.rect;
        let radius = rect.height * 0.5;
        if segment.selected {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, palette.button_shadow);
            canvas.fill_rounded_rect(rect, radius, fade(palette.segment, segment.dimmed));
            canvas.stroke_rounded_rect_specular(rect, radius, palette.button_rim, 0x0C_000000);
        } else if segment.hovered {
            canvas.fill_rounded_rect(rect, radius, palette.segment_hover);
        }
        if segment.focused {
            canvas.stroke_rounded_rect_specular(rect, radius, palette.blue, palette.blue);
        }
        text.draw_text_centered(
            canvas,
            segment.label,
            rect,
            if segment.selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (12.0 * s).round(),
            fade(palette.primary, segment.dimmed),
        );
    }
}

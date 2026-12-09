//! Golden Gate segmented control: capsule track with lifted selected pill (text or icon).

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use crate::text::{FontFace, TextEngine};
use crate::tokens::{ThemeTokens, Typography};

/// One text segment drawn this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment<'a> {
    pub rect: RectF,
    pub label: &'a str,
    pub selected: bool,
    pub hovered: bool,
    /// Has keyboard focus (draws outer focus ring).
    pub focused: bool,
    /// Recedes when the option does not apply right now.
    pub dimmed: bool,
}

/// One monochrome icon segment drawn this frame (e.g., Finder's View Switcher).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconSegment {
    pub rect: RectF,
    pub icon: ToolbarIconKind,
    pub selected: bool,
    pub hovered: bool,
    pub focused: bool,
    pub dimmed: bool,
}

/// Draws a Golden Gate text segmented control at the standard 12pt caption size.
pub fn draw_segmented(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[Segment<'_>],
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_segmented_sized(
        canvas,
        text,
        track,
        segments,
        Typography::CAPTION,
        tokens,
        s,
    );
}

/// Draws a Golden Gate text segmented control with an explicit DIP font size (e.g., 11pt presets).
#[allow(clippy::too_many_arguments)]
pub fn draw_segmented_sized(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    track: RectF,
    segments: &[Segment<'_>],
    font_dip: f32,
    tokens: &ThemeTokens,
    s: f32,
) {
    let fade = |color: u32, dimmed: bool| {
        if dimmed {
            with_alpha(color, 0.45)
        } else {
            color
        }
    };
    canvas.fill_rounded_rect(track, track.height * 0.5, tokens.track_fill);
    for pair in segments.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if !left.selected && !right.selected {
            let a = left.rect;
            canvas.fill_rect(
                RectF::new(
                    a.right().round(),
                    a.y + 5.0 * s,
                    s.round().max(1.0),
                    (a.height - 10.0 * s).max(1.0),
                ),
                tokens.segment_divider,
            );
        }
    }
    for segment in segments {
        let rect = segment.rect;
        let radius = rect.height * 0.5;
        if segment.selected {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, tokens.button_shadow);
            canvas.fill_rounded_rect(rect, radius, fade(tokens.segment, segment.dimmed));
            canvas.stroke_rounded_rect_specular(rect, radius, tokens.button_rim, 0x0C_000000);
        } else if segment.hovered {
            canvas.fill_rounded_rect(rect, radius, tokens.segment_hover);
        }
        if segment.focused {
            canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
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
            (font_dip * s).round(),
            fade(tokens.primary, segment.dimmed),
        );
    }
}

/// Draws a Golden Gate icon segmented control (capsule track + lifted active segment + icons).
pub fn draw_icon_segmented(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    track: RectF,
    segments: &[IconSegment],
    icon_dip: f32,
    tokens: &ThemeTokens,
    s: f32,
) {
    let fade = |color: u32, dimmed: bool| {
        if dimmed {
            with_alpha(color, 0.45)
        } else {
            color
        }
    };
    canvas.fill_rounded_rect(track, track.height * 0.5, tokens.track_fill);
    for pair in segments.windows(2) {
        let (left, right) = (pair[0], pair[1]);
        if !left.selected && !right.selected {
            let a = left.rect;
            canvas.fill_rect(
                RectF::new(
                    a.right().round(),
                    a.y + 5.0 * s,
                    s.round().max(1.0),
                    (a.height - 10.0 * s).max(1.0),
                ),
                tokens.segment_divider,
            );
        }
    }
    let icon_px = (icon_dip * s).round().max(10.0) as u32;
    for segment in segments {
        let rect = segment.rect;
        let radius = rect.height * 0.5;
        if segment.selected {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, tokens.button_shadow);
            canvas.fill_rounded_rect(rect, radius, fade(tokens.segment, segment.dimmed));
            canvas.stroke_rounded_rect_specular(rect, radius, tokens.button_rim, 0x0C_000000);
        } else if segment.hovered {
            canvas.fill_rounded_rect(rect, radius, tokens.segment_hover);
        }
        if segment.focused {
            canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
        }
        let icon_color = if segment.selected {
            fade(tokens.primary, segment.dimmed)
        } else {
            fade(with_alpha(tokens.primary, 0.72), segment.dimmed)
        };
        blit_toolbar_icon(
            canvas,
            icons,
            segment.icon,
            icon_px,
            rect.center_x(),
            rect.center_y(),
            icon_color,
        );
    }
}

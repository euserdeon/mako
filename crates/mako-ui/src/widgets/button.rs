//! Golden Gate capsule push buttons, Liquid Glass toolbar buttons, primary & destructive actions.

use shell_core::GlassProfile;

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::{RectF, inset_rect};
use crate::glass_surface::glass_capsule;
use crate::text::{FontFace, TextEngine};
use crate::tokens::{ThemeTokens, Typography};

/// Visual role of a Golden Gate button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    /// Standard capsule button on cards/sheets (e.g., Settings "Reset", "Cancel").
    Secondary,
    /// Liquid Glass toolbar capsule (e.g., Calendar "+", "Today", Finder actions).
    Glass,
    /// High-emphasis accent capsule (e.g., "Save", "Try Again").
    Primary,
    /// Destructive red capsule (e.g., "Delete", "Force Quit").
    Destructive,
}

/// Interactive state flags for a button this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ButtonLook {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub disabled: bool,
}

/// Draws the Liquid Glass capsule shell of a toolbar button (usable with an icon or text).
pub fn draw_glass_button_shell(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    look: ButtonLook,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = (rect.height * 0.5).round();
    canvas.draw_rounded_shadow(rect, radius, 5.0 * s, 1.0 * s, tokens.panel_shadow);
    glass_capsule(canvas, rect, s, glass, tokens.glass_tint);
    canvas.stroke_rounded_rect_specular(rect, radius, tokens.panel_rim, tokens.panel_rim_low);
    if !look.disabled && (look.hovered || look.pressed) {
        let well = inset_rect(rect, 3.0 * s);
        canvas.fill_rounded_rect(
            well,
            (well.height * 0.5).round(),
            with_alpha(tokens.primary, if look.pressed { 0.16 } else { 0.08 }),
        );
    }
    if !look.disabled && look.focused {
        canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
    }
}

/// Draws a complete Golden Gate capsule button with centered label across all interactive states.
#[allow(clippy::too_many_arguments)]
pub fn draw_button(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    rect: RectF,
    label: &str,
    variant: ButtonVariant,
    look: ButtonLook,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = (rect.height * 0.5).round();
    let fade = |c: u32| {
        if look.disabled {
            with_alpha(c, 0.45)
        } else {
            c
        }
    };

    let (label_color, face) = match variant {
        ButtonVariant::Glass => {
            draw_glass_button_shell(canvas, rect, look, glass, tokens, s);
            (fade(tokens.primary), FontFace::Regular)
        }
        ButtonVariant::Secondary => {
            canvas.draw_rounded_shadow(rect, radius, 1.5 * s, 0.5 * s, tokens.button_shadow);
            let bg = if look.disabled {
                fade(tokens.control)
            } else if look.pressed {
                tokens.control_pressed
            } else if look.hovered {
                tokens.control_hover
            } else {
                tokens.control
            };
            canvas.fill_rounded_rect(rect, radius, bg);
            canvas.stroke_rounded_rect_specular(rect, radius, tokens.button_rim, 0x10_000000);
            if !look.disabled && look.focused {
                canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
            }
            (fade(tokens.primary), FontFace::Regular)
        }
        ButtonVariant::Primary => {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, tokens.button_shadow);
            let bg = if look.disabled {
                fade(tokens.blue)
            } else if look.pressed {
                tokens.blue_row
            } else if look.hovered {
                tokens.blue_hover
            } else {
                tokens.blue
            };
            canvas.fill_rounded_rect(rect, radius, bg);
            canvas.stroke_rounded_rect_specular(rect, radius, 0x38_FFFFFF, 0x14_000000);
            if !look.disabled && look.focused {
                canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.85), s);
            }
            (fade(0xFF_FFFFFF), FontFace::Semibold)
        }
        ButtonVariant::Destructive => {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, tokens.button_shadow);
            let bg = if look.disabled {
                fade(tokens.destructive)
            } else if look.pressed {
                with_alpha(tokens.destructive, 0.82)
            } else if look.hovered {
                tokens.destructive_hover
            } else {
                tokens.destructive
            };
            canvas.fill_rounded_rect(rect, radius, bg);
            canvas.stroke_rounded_rect_specular(rect, radius, 0x38_FFFFFF, 0x14_000000);
            if !look.disabled && look.focused {
                canvas.focus_ring(rect, radius, with_alpha(tokens.destructive, 0.85), s);
            }
            (fade(0xFF_FFFFFF), FontFace::Semibold)
        }
    };

    if !label.is_empty() {
        text.draw_text_centered(
            canvas,
            label,
            rect,
            face,
            (Typography::CAPTION * s).round(),
            label_color,
        );
    }
}

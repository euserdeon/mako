//! Window chrome shared by Finder and Settings.

use finder_core::{FinderTheme, FinderThemeMode};
use shell_ui::RectF;

use crate::primitives::Canvas;

pub fn draw_sidebar(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    scale: f32,
    theme: &FinderTheme,
    backdrop: bool,
) {
    let fill = if backdrop {
        match theme.mode {
            FinderThemeMode::Dark => 0x54_24242C,
            FinderThemeMode::Light => 0x6E_FFFFFF,
        }
    } else {
        theme.sidebar_bg
    };
    canvas.draw_rounded_shadow(
        rect,
        radius,
        10.0 * scale,
        3.0 * scale,
        theme.sidebar_shadow,
    );
    canvas.fill_rounded_rect(rect, radius, fill);
    canvas.stroke_rounded_rect_specular(
        rect,
        radius,
        theme.sidebar_border_top,
        theme.sidebar_border_bottom,
    );
}

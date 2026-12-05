//! Window chrome shared by Finder and Settings.

use finder_core::{FinderTheme, FinderThemeMode};
use finder_ui::TrafficLightsLayout;
use shell_ui::RectF;

use crate::icons::{MacIconAtlas, ToolbarIconKind};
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

pub fn draw_traffic_lights(
    canvas: &mut Canvas<'_>,
    icons: &mut MacIconAtlas,
    layout: &TrafficLightsLayout,
    theme: &FinderTheme,
    focused: bool,
    hovered: bool,
) {
    let size = (layout.close.width * 0.85).round().clamp(10.0, 32.0) as u32;
    for (rect, color, kind) in [
        (
            layout.close,
            theme.traffic_close,
            ToolbarIconKind::TrafficClose,
        ),
        (
            layout.minimize,
            theme.traffic_minimize,
            ToolbarIconKind::TrafficMinimize,
        ),
        (
            layout.maximize,
            theme.traffic_maximize,
            ToolbarIconKind::TrafficMaximize,
        ),
    ] {
        let fill = if focused || hovered {
            color
        } else {
            theme.traffic_unfocused
        };
        canvas.fill_circle(rect.center_x(), rect.center_y(), rect.width * 0.5, fill);
        if hovered {
            let mask = icons.toolbar_mask(kind, size);
            let side = mask.len().isqrt();
            let x = (rect.center_x() - side as f32 * 0.5).round() as i32;
            let y = (rect.center_y() - side as f32 * 0.5).round() as i32;
            canvas.blit_alpha_mask(mask, side, side, x, y, theme.traffic_glyph);
        }
    }
}

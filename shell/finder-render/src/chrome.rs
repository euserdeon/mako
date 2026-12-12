//! Golden Gate window sidebar material shared across Finder, Settings, and Calendar via `mako-ui`.

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::sidebar::draw_sidebar_material;

pub fn draw_sidebar(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    scale: f32,
    tokens: &ThemeTokens,
    backdrop: Option<Option<f32>>,
) {
    draw_sidebar_material(canvas, rect, tokens, backdrop, scale);
}

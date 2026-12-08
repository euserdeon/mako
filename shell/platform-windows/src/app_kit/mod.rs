//! What Mako's own apps (Settings, Calendar) are built from: the palette, the Liquid Glass
//! paint helpers, the switch, the sidebar's gliding pills and the springs behind them.
//!
//! Everything draws on the CPU `Canvas` and holds no window, so it is tested off screen.

pub(crate) mod chrome;
pub(crate) mod clipboard;
pub(crate) mod glass;
pub(crate) mod glass_button;
pub(crate) mod glass_segmented;
pub(crate) mod glide;
pub(crate) mod paint;
pub(crate) mod palette;
pub(crate) mod sdf;
pub(crate) mod segmented;
pub(crate) mod sidebar;
pub(crate) mod switch;
pub(crate) mod text_field;
pub(crate) mod wallpaper;

/// One semi-implicit Euler step of a damped spring (`zeta` < 1 overshoots).
pub(crate) fn spring(x: &mut f32, v: &mut f32, target: f32, stiffness: f32, zeta: f32, dt: f32) {
    let damping = 2.0 * zeta * stiffness.sqrt();
    *v += (stiffness * (target - *x) - damping * *v) * dt;
    *x += *v * dt;
}

/// `rect` grown by `by` on every side.
pub(crate) fn inflate(rect: shell_ui::RectF, by: f32) -> shell_ui::RectF {
    shell_ui::RectF::new(
        rect.x - by,
        rect.y - by,
        rect.width + by * 2.0,
        rect.height + by * 2.0,
    )
}

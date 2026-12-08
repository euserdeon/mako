//! Window chrome of Mako's own apps: the traffic lights (shared with the Finder) and the
//! toolbar's glass `< >` pill.

use finder_core::FinderTheme;
use finder_render::icons::{MacIconAtlas, ToolbarIconKind};
use finder_render::primitives::Canvas;
use mako_chrome::{
    ChromeAnimSnapshot, ChromeClipRect, TrafficLightRasterCache, TrafficLightsLayout,
    WindowCapabilities, WindowChromeState, render_traffic_lights_animated,
};
use shell_core::GlassProfile;
use shell_ui::RectF;

use super::glass::glass_capsule;
use super::paint::with_alpha;
use super::palette::Palette;

/// The halves of the toolbar's `< >` pill: page history, as in macOS System Settings.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum NavButton {
    Back,
    Forward,
}

/// The toolbar's `< >` pill: which way history can go and what the pointer is doing on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NavState {
    pub can_back: bool,
    pub can_forward: bool,
    pub hovered: Option<NavButton>,
    pub pressed: Option<NavButton>,
}

impl NavState {
    pub const fn enabled(self, button: NavButton) -> bool {
        match button {
            NavButton::Back => self.can_back,
            NavButton::Forward => self.can_forward,
        }
    }
}

/// Traffic light state and the spring values it is drawn with, shared with the Finder.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Lights {
    pub state: WindowChromeState,
    pub anim: ChromeAnimSnapshot,
}

impl Default for Lights {
    fn default() -> Self {
        let state = WindowChromeState::new(WindowCapabilities::STANDARD);
        Self {
            state,
            anim: ChromeAnimSnapshot::from_state(&state),
        }
    }
}

/// The traffic lights, with their hover, press and focus motion.
pub(crate) fn draw_traffic_lights(
    canvas: &mut Canvas<'_>,
    layout: &TrafficLightsLayout,
    lights: &Lights,
    finder: &FinderTheme,
    cache: &mut TrafficLightRasterCache,
) {
    let clip = ChromeClipRect {
        x0: canvas.clip.x0,
        y0: canvas.clip.y0,
        x1: canvas.clip.x1,
        y1: canvas.clip.y1,
    };
    render_traffic_lights_animated(
        canvas.pixels,
        canvas.width,
        canvas.height,
        clip,
        layout,
        &lights.state,
        &lights.anim,
        &finder.traffic_lights,
        cache,
    );
}

/// The toolbar's `< >` pill: one Liquid Glass capsule whose live half lights up under the
/// pointer. `back` and `forward` are its halves.
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_nav_pill(
    canvas: &mut Canvas<'_>,
    icons: &mut MacIconAtlas,
    pill: RectF,
    back: RectF,
    forward: RectF,
    nav: NavState,
    glass: GlassProfile,
    palette: &Palette,
    s: f32,
) {
    let radius = (pill.height * 0.5).round();
    canvas.draw_rounded_shadow(pill, radius, 5.0 * s, 1.0 * s, palette.panel_shadow);
    glass_capsule(canvas, pill, s, glass, palette.glass_tint);
    canvas.stroke_rounded_rect_specular(pill, radius, palette.panel_rim, palette.panel_rim_low);
    canvas.fill_rect(
        RectF::new(
            pill.center_x().round(),
            pill.y + 8.0 * s,
            1.0,
            pill.height - 16.0 * s,
        ),
        with_alpha(palette.secondary, 0.15),
    );
    for (button, half, kind) in [
        (NavButton::Back, back, ToolbarIconKind::Back),
        (NavButton::Forward, forward, ToolbarIconKind::Forward),
    ] {
        let enabled = nav.enabled(button);
        if enabled && (nav.hovered == Some(button) || nav.pressed == Some(button)) {
            // Tahoe: the hovered half lights up as its own capsule inside the glass.
            let pressed = nav.pressed == Some(button) && nav.hovered == Some(button);
            let inset = 3.0 * s;
            let well = RectF::new(
                half.x + inset,
                half.y + inset,
                half.width - inset * 2.0,
                half.height - inset * 2.0,
            );
            canvas.fill_rounded_rect(
                well,
                (well.height * 0.5).round(),
                with_alpha(palette.primary, if pressed { 0.16 } else { 0.08 }),
            );
        }
        blit_toolbar_icon(
            canvas,
            icons,
            kind,
            (13.0 * s).round() as u32,
            half.center_x(),
            pill.center_y(),
            if enabled {
                with_alpha(palette.primary, 0.82)
            } else {
                with_alpha(palette.secondary, 0.32)
            },
        );
    }
}

/// A toolbar icon from the Finder's atlas, centred on `(cx, cy)`.
pub(crate) fn blit_toolbar_icon(
    canvas: &mut Canvas<'_>,
    icons: &mut MacIconAtlas,
    icon: ToolbarIconKind,
    size: u32,
    cx: f32,
    cy: f32,
    color: u32,
) {
    let mask = icons.toolbar_mask(icon, size);
    let side = mask.len().isqrt();
    let x = (cx - side as f32 * 0.5).round() as i32;
    let y = (cy - side as f32 * 0.5).round() as i32;
    canvas.blit_alpha_mask(mask, side, side, x, y, color);
}

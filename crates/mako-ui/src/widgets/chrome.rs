//! Window chrome: standardized macOS traffic lights (`mako-chrome`) and the toolbar's
//! Liquid Glass `< >` history pill.

use mako_chrome::{
    ChromeAnimSnapshot, ChromeClipRect, TrafficLightRasterCache, TrafficLightsLayout,
    WindowCapabilities, WindowChromeState, render_traffic_lights_animated,
};
use shell_core::GlassProfile;

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::glass_surface::glass_capsule;
use crate::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use crate::tokens::ThemeTokens;

/// The halves of the toolbar's `< >` history pill.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NavButton {
    Back,
    Forward,
}

/// State of the toolbar's `< >` history pill.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavState {
    pub can_back: bool,
    pub can_forward: bool,
    pub hovered: Option<NavButton>,
    pub pressed: Option<NavButton>,
    pub focused: Option<NavButton>,
}

impl NavState {
    pub const fn enabled(self, button: NavButton) -> bool {
        match button {
            NavButton::Back => self.can_back,
            NavButton::Forward => self.can_forward,
        }
    }
}

/// Traffic light state and spring animation snapshot shared across all Mako windows.
#[derive(Debug, Clone, Copy)]
pub struct Lights {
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

/// Draws the animated traffic lights using the canonical `mako-chrome` rasterizer.
pub fn draw_traffic_lights(
    canvas: &mut Canvas<'_>,
    layout: &TrafficLightsLayout,
    lights: &Lights,
    tokens: &ThemeTokens,
    cache: &mut TrafficLightRasterCache,
) {
    let clip = ChromeClipRect {
        x0: canvas.clip.x0,
        y0: canvas.clip.y0,
        x1: canvas.clip.x1,
        y1: canvas.clip.y1,
    };
    let palette = tokens.traffic_lights();
    render_traffic_lights_animated(
        canvas.pixels,
        canvas.width,
        canvas.height,
        clip,
        layout,
        &lights.state,
        &lights.anim,
        &palette,
        cache,
    );
}

/// Draws the Golden Gate toolbar `< >` Liquid Glass pill whose active half lights up as an inset
/// capsule under pointer hover/press and shows a focus ring on keyboard focus.
#[allow(clippy::too_many_arguments)]
pub fn draw_nav_pill(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    pill: RectF,
    back: RectF,
    forward: RectF,
    nav: NavState,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = (pill.height * 0.5).round();
    canvas.draw_rounded_shadow(pill, radius, 5.0 * s, 1.0 * s, tokens.panel_shadow);
    glass_capsule(canvas, pill, s, glass, tokens.glass_tint);
    canvas.stroke_rounded_rect_specular(pill, radius, tokens.panel_rim, tokens.panel_rim_low);
    canvas.fill_rect(
        RectF::new(
            pill.center_x().round(),
            pill.y + 8.0 * s,
            s.round().max(1.0),
            pill.height - 16.0 * s,
        ),
        with_alpha(tokens.secondary, 0.15),
    );
    for (button, half, kind) in [
        (NavButton::Back, back, ToolbarIconKind::Back),
        (NavButton::Forward, forward, ToolbarIconKind::Forward),
    ] {
        let enabled = nav.enabled(button);
        let inset = 3.0 * s;
        let well = RectF::new(
            half.x + inset,
            half.y + inset,
            (half.width - inset * 2.0).max(1.0),
            (half.height - inset * 2.0).max(1.0),
        );
        if enabled && (nav.hovered == Some(button) || nav.pressed == Some(button)) {
            let pressed = nav.pressed == Some(button) && nav.hovered == Some(button);
            canvas.fill_rounded_rect(
                well,
                (well.height * 0.5).round(),
                with_alpha(tokens.primary, if pressed { 0.16 } else { 0.08 }),
            );
        }
        if enabled && nav.focused == Some(button) {
            canvas.focus_ring(well, (well.height * 0.5).round(), with_alpha(tokens.blue, 0.75), s);
        }
        blit_toolbar_icon(
            canvas,
            icons,
            kind,
            (13.0 * s).round() as u32,
            half.center_x(),
            pill.center_y(),
            if enabled {
                with_alpha(tokens.primary, 0.82)
            } else {
                with_alpha(tokens.secondary, 0.32)
            },
        );
    }
}

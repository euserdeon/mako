//! Window chrome: standardized macOS traffic lights (`mako-chrome`) and the toolbar's
//! Liquid Glass `< >` history pill.

use mako_chrome::{
    ChromeAnimSnapshot, ChromeClipRect, TrafficLightRasterCache, TrafficLightsLayout,
    WindowCapabilities, WindowChromeState, render_traffic_lights_animated,
};
use shell_core::GlassProfile;

use crate::canvas::Canvas;
use crate::geom::RectF;
use crate::icons::{ToolbarIconAtlas, ToolbarIconKind};
use crate::tokens::ThemeTokens;
use crate::widgets::toolbar::{ToolbarCell, draw_toolbar_group};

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

/// Draws the toolbar's `< >` capsule as macOS 27 does: its glass, a line between the halves
/// while neither is lit, a pill under the half that is hovered or held, a focus ring on
/// keyboard focus, and each chevron full or faint as there is history to go to.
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
    let cell = |button: NavButton, rect: RectF, icon: ToolbarIconKind| {
        let held = nav.pressed == Some(button);
        let over = nav.hovered == Some(button);
        ToolbarCell {
            enabled: nav.enabled(button),
            hover: f32::from(u8::from(over)),
            press: f32::from(u8::from(held && over)),
            focused: nav.focused == Some(button),
            ..ToolbarCell::new(rect, icon)
        }
    };
    let cells = [
        cell(NavButton::Back, back, ToolbarIconKind::Back),
        cell(NavButton::Forward, forward, ToolbarIconKind::Forward),
    ];
    draw_toolbar_group(canvas, icons, pill, &cells, true, glass, tokens, s);
}

//! Platform-agnostic interaction state machine for Mako Window Chrome.

use crate::layout::{ChromeLayout, ResizeEdge, TrafficLightsLayout};
use crate::spec::{TrafficLightKind, WindowCapabilities};

/// Target beneath a pointer coordinate inside window chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeHitTarget {
    None,
    Resize(ResizeEdge),
    TrafficLight(TrafficLightKind),
    DragArea,
    Client,
}

/// Visual rendering state for a single traffic light button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrafficLightVisualState {
    Disabled,
    Unfocused,
    Idle,
    GroupHover,
    ButtonHover,
    Pressed,
}

/// Window command emitted when the user completes a chrome gesture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeAction {
    Close,
    Minimize,
    ToggleMaximize,
}

/// Outcome of a chrome pointer interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChromeUpdate {
    /// `true` when traffic light visuals changed and require repainting.
    pub dirty: bool,
    /// Optional window command triggered by this event (e.g., on release inside a traffic light).
    pub action: Option<ChromeAction>,
}

/// Stateful controller for traffic light focus, hover, press-capture, and double-click maximize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowChromeState {
    pub focused: bool,
    pub maximized: bool,
    pub alt_held: bool,
    pub group_hovered: bool,
    pub hovered: Option<TrafficLightKind>,
    pub pressed: Option<TrafficLightKind>,
    pub capabilities: WindowCapabilities,
}

impl Default for WindowChromeState {
    fn default() -> Self {
        Self::new(WindowCapabilities::STANDARD)
    }
}

impl WindowChromeState {
    pub const fn new(capabilities: WindowCapabilities) -> Self {
        Self {
            focused: true,
            maximized: false,
            alt_held: false,
            group_hovered: false,
            hovered: None,
            pressed: None,
            capabilities,
        }
    }

    /// Returns `true` while a left-button press on a traffic light is actively being tracked.
    #[inline]
    pub const fn is_capturing(&self) -> bool {
        self.pressed.is_some()
    }

    /// Resolves the exact visual state for `kind` given current focus, hover, press, and capabilities.
    pub const fn visual_state(&self, kind: TrafficLightKind) -> TrafficLightVisualState {
        if !self.capabilities.is_enabled(kind) {
            return TrafficLightVisualState::Disabled;
        }
        if matches!(self.pressed, Some(p) if p as u8 == kind as u8) {
            if matches!(self.hovered, Some(h) if h as u8 == kind as u8) {
                return TrafficLightVisualState::Pressed;
            }
            // Dragged outside the pressed button: show hover-group preview without active press darkening.
            return TrafficLightVisualState::GroupHover;
        }
        if matches!(self.hovered, Some(h) if h as u8 == kind as u8) {
            return TrafficLightVisualState::ButtonHover;
        }
        if self.group_hovered {
            return TrafficLightVisualState::GroupHover;
        }
        if !self.focused {
            return TrafficLightVisualState::Unfocused;
        }
        TrafficLightVisualState::Idle
    }

    /// Returns `true` when the hover glyph symbols (`×`, `−`, `+`/`⤢`) should be shown.
    #[inline]
    pub const fn show_glyphs(&self) -> bool {
        self.group_hovered || self.pressed.is_some()
    }

    pub fn on_focus_changed(&mut self, focused: bool) -> bool {
        if self.focused == focused {
            return false;
        }
        self.focused = focused;
        if !focused {
            self.pressed = None;
        }
        true
    }

    pub fn on_maximized_changed(&mut self, maximized: bool) -> bool {
        if self.maximized == maximized {
            return false;
        }
        self.maximized = maximized;
        true
    }

    pub fn on_alt_changed(&mut self, alt_held: bool) -> bool {
        if self.alt_held == alt_held {
            return false;
        }
        self.alt_held = alt_held;
        self.show_glyphs()
    }

    pub fn on_pointer_move(&mut self, tl: &TrafficLightsLayout, x: f32, y: f32) -> bool {
        let next_group = tl.contains_group(x, y);
        let next_hover = tl.hit_button(x, y).filter(|&k| self.capabilities.is_enabled(k));
        if next_group != self.group_hovered || next_hover != self.hovered {
            self.group_hovered = next_group;
            self.hovered = next_hover;
            true
        } else {
            false
        }
    }

    /// Begins a traffic light press gesture. Does NOT trigger the action until `on_pointer_up`
    /// confirms the pointer is still inside the same button.
    pub fn on_pointer_down(&mut self, tl: &TrafficLightsLayout, x: f32, y: f32) -> bool {
        let hit = tl.hit_button(x, y).filter(|&k| self.capabilities.is_enabled(k));
        let next_group = tl.contains_group(x, y);
        let changed = self.pressed != hit || self.hovered != hit || self.group_hovered != next_group;
        self.group_hovered = next_group;
        self.hovered = hit;
        self.pressed = hit;
        changed
    }

    /// Completes a pointer press gesture. Fires `ChromeAction` only if released on the same button.
    pub fn on_pointer_up(&mut self, tl: &TrafficLightsLayout, x: f32, y: f32) -> ChromeUpdate {
        let prev_pressed = self.pressed.take();
        let hit = tl.hit_button(x, y).filter(|&k| self.capabilities.is_enabled(k));
        let next_group = tl.contains_group(x, y);
        let state_changed =
            prev_pressed.is_some() || self.hovered != hit || self.group_hovered != next_group;
        self.group_hovered = next_group;
        self.hovered = hit;

        let action = match (prev_pressed, hit) {
            (Some(p), Some(h)) if p == h => Some(match p {
                TrafficLightKind::Close => ChromeAction::Close,
                TrafficLightKind::Minimize => ChromeAction::Minimize,
                TrafficLightKind::Maximize => ChromeAction::ToggleMaximize,
            }),
            _ => None,
        };

        ChromeUpdate {
            dirty: state_changed,
            action,
        }
    }

    /// Handles a left double-click on the titlebar drag area.
    pub fn on_double_click(
        &self,
        chrome: &ChromeLayout,
        x: f32,
        y: f32,
        interactive_exclusions: &[crate::spec::ChromeRect],
        extra_drag_rects: &[crate::spec::ChromeRect],
    ) -> Option<ChromeAction> {
        if !self.capabilities.maximizable {
            return None;
        }
        match chrome.hit_test(x, y, interactive_exclusions, extra_drag_rects) {
            ChromeHitTarget::DragArea => Some(ChromeAction::ToggleMaximize),
            _ => None,
        }
    }

    pub fn on_pointer_leave(&mut self) -> bool {
        let changed = self.group_hovered || self.hovered.is_some() || self.pressed.is_some();
        self.group_hovered = false;
        self.hovered = None;
        self.pressed = None;
        changed
    }
}

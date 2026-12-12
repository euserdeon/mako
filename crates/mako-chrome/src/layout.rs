//! Chrome geometry layout and hit-testing for traffic lights, titlebar drag areas, and 8-edge resize borders.

use crate::spec::{
    ChromeRect, TrafficLightKind, TrafficLightMetrics, TrafficLightSide, WindowCapabilities,
};
use crate::state::ChromeHitTarget;

/// Outer window resize edge or corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ResizeEdge {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Computed physical-pixel rectangles for the 3 traffic lights and their shared hover envelope.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TrafficLightsLayout {
    pub group_rect: ChromeRect,
    pub close: ChromeRect,
    pub minimize: ChromeRect,
    pub maximize: ChromeRect,
    pub scale: f32,
    pub side: TrafficLightSide,
}

impl TrafficLightsLayout {
    /// Computes pixel-aligned traffic light rectangles starting from `(origin_x, origin_y)`.
    ///
    /// - When `side == Left`: order left-to-right is `Close`, `Minimize`, `Maximize`.
    /// - When `side == Right`: order left-to-right is `Minimize`, `Maximize`, `Close`
    ///   (so Close stays on the outer corner, matching right-aligned Windows expectation).
    pub fn compute_at(
        origin_x: f32,
        origin_y: f32,
        scale: f32,
        metrics: TrafficLightMetrics,
        side: TrafficLightSide,
    ) -> Self {
        let s = scale.clamp(0.75, 4.0);
        let radius = (metrics.diameter * 0.5 * s).round().max(3.0);
        let d = radius * 2.0;
        let step = (metrics.spacing * s).round().max(d + 2.0);
        let pad = (metrics.group_pad * s).round().max(2.0);
        let x0 = origin_x.round();
        let y0 = origin_y.round();

        let b0 = ChromeRect::new(x0, y0, d, d);
        let b1 = ChromeRect::new(x0 + step, y0, d, d);
        let b2 = ChromeRect::new(x0 + step * 2.0, y0, d, d);

        let (close, minimize, maximize) = match side {
            TrafficLightSide::Left => (b0, b1, b2),
            TrafficLightSide::Right => (b2, b0, b1),
        };

        let group_rect = ChromeRect::new(x0 - pad, y0 - pad, step * 2.0 + d + pad * 2.0, d + pad * 2.0);

        Self {
            group_rect,
            close,
            minimize,
            maximize,
            scale: s,
            side,
        }
    }

    /// Computes traffic lights vertically centered inside `band_rect` on the chosen `side`.
    pub fn compute_centered_in_band(
        band_rect: ChromeRect,
        side: TrafficLightSide,
        margin_x_dip: f32,
        scale: f32,
        metrics: TrafficLightMetrics,
    ) -> Self {
        let s = scale.clamp(0.75, 4.0);
        let radius = (metrics.diameter * 0.5 * s).round().max(3.0);
        let d = radius * 2.0;
        let step = (metrics.spacing * s).round().max(d + 2.0);
        let total_w = step * 2.0 + d;
        let margin = (margin_x_dip * s).round();

        let origin_x = match side {
            TrafficLightSide::Left => band_rect.x + margin,
            TrafficLightSide::Right => (band_rect.right() - margin - total_w).max(band_rect.x),
        };
        let origin_y = band_rect.y + ((band_rect.height - d) * 0.5).round();

        Self::compute_at(origin_x, origin_y, s, metrics, side)
    }

    #[inline]
    pub const fn rect_for(&self, kind: TrafficLightKind) -> ChromeRect {
        match kind {
            TrafficLightKind::Close => self.close,
            TrafficLightKind::Minimize => self.minimize,
            TrafficLightKind::Maximize => self.maximize,
        }
    }

    /// Returns which traffic light button (if any) contains `(x, y)`.
    #[inline]
    pub fn hit_button(&self, x: f32, y: f32) -> Option<TrafficLightKind> {
        if self.close.contains(x, y) {
            return Some(TrafficLightKind::Close);
        }
        if self.minimize.contains(x, y) {
            return Some(TrafficLightKind::Minimize);
        }
        if self.maximize.contains(x, y) {
            return Some(TrafficLightKind::Maximize);
        }
        None
    }

    /// Returns `true` when `(x, y)` lies inside the shared hover envelope that reveals glyphs.
    #[inline]
    pub fn contains_group(&self, x: f32, y: f32) -> bool {
        self.group_rect.contains(x, y)
    }
}

/// High-level placement style for Mako native application chrome.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChromeStyle {
    /// Traffic lights nestled in the top-left of a floating sidebar (Finder, Settings).
    SidebarIntegrated {
        sidebar_rect: ChromeRect,
        inset_x_dip: f32,
        inset_y_dip: f32,
        titlebar_rect: ChromeRect,
    },
    /// Full-width classic macOS titlebar strip across the top of the window.
    UnifiedTitlebar {
        height_dip: f32,
        side: TrafficLightSide,
        margin_x_dip: f32,
    },
}

/// Complete computed window chrome geometry for hit-testing and rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChromeLayout {
    pub window_width: f32,
    pub window_height: f32,
    pub scale: f32,
    pub resize_border_px: f32,
    pub titlebar_rect: ChromeRect,
    pub traffic_lights: TrafficLightsLayout,
    pub maximized: bool,
    pub capabilities: WindowCapabilities,
}

impl ChromeLayout {
    pub fn compute(
        window_width: f32,
        window_height: f32,
        scale: f32,
        style: ChromeStyle,
        capabilities: WindowCapabilities,
        maximized: bool,
        metrics: TrafficLightMetrics,
    ) -> Self {
        let s = scale.clamp(0.75, 4.0);
        let resize_border_px = (metrics.resize_border * s).round().max(4.0);

        let (titlebar_rect, traffic_lights) = match style {
            ChromeStyle::SidebarIntegrated {
                sidebar_rect,
                inset_x_dip,
                inset_y_dip,
                titlebar_rect,
            } => {
                let tl = TrafficLightsLayout::compute_at(
                    sidebar_rect.x + (inset_x_dip * s).round(),
                    sidebar_rect.y + (inset_y_dip * s).round(),
                    s,
                    metrics,
                    TrafficLightSide::Left,
                );
                (titlebar_rect, tl)
            }
            ChromeStyle::UnifiedTitlebar {
                height_dip,
                side,
                margin_x_dip,
            } => {
                let bar_h = (height_dip * s).round().max(24.0);
                let titlebar_rect = ChromeRect::new(0.0, 0.0, window_width.max(0.0), bar_h);
                let tl = TrafficLightsLayout::compute_centered_in_band(
                    titlebar_rect,
                    side,
                    margin_x_dip,
                    s,
                    metrics,
                );
                (titlebar_rect, tl)
            }
        };

        Self {
            window_width: window_width.max(0.0),
            window_height: window_height.max(0.0),
            scale: s,
            resize_border_px,
            titlebar_rect,
            traffic_lights,
            maximized,
            capabilities,
        }
    }

    /// Stateless 8-edge resize hit-test for a window of `window_width x window_height`.
    pub fn hit_test_resize_edge_bounds(
        window_width: f32,
        window_height: f32,
        resize_border_px: f32,
        x: f32,
        y: f32,
    ) -> Option<ResizeEdge> {
        if x < 0.0 || y < 0.0 || x >= window_width || y >= window_height {
            return None;
        }
        let b = resize_border_px;
        let on_l = x < b;
        let on_r = x >= window_width - b;
        let on_t = y < b;
        let on_b = y >= window_height - b;

        match (on_t, on_b, on_l, on_r) {
            (true, _, true, _) => Some(ResizeEdge::TopLeft),
            (true, _, _, true) => Some(ResizeEdge::TopRight),
            (_, true, true, _) => Some(ResizeEdge::BottomLeft),
            (_, true, _, true) => Some(ResizeEdge::BottomRight),
            (_, _, true, _) => Some(ResizeEdge::Left),
            (_, _, _, true) => Some(ResizeEdge::Right),
            (true, _, _, _) => Some(ResizeEdge::Top),
            (_, true, _, _) => Some(ResizeEdge::Bottom),
            _ => None,
        }
    }

    /// Hit-tests the 8 outer window resize borders (disabled when maximized or non-resizable).
    pub fn hit_test_resize_edge(&self, x: f32, y: f32) -> Option<ResizeEdge> {
        if self.maximized || !self.capabilities.resizable {
            return None;
        }
        Self::hit_test_resize_edge_bounds(
            self.window_width,
            self.window_height,
            self.resize_border_px,
            x,
            y,
        )
    }

    /// Full chrome hit-test in priority order:
    /// 1. 8-edge resize borders (if unmaximized & resizable)
    /// 2. Traffic light buttons
    /// 3. Interactive exclusions inside the titlebar (app buttons, search fields, tabs -> `Client`)
    /// 4. Titlebar drag area (plus optional `extra_drag_rects`) -> `DragArea`
    /// 5. Otherwise `Client` (or `None` if outside window bounds)
    pub fn hit_test(
        &self,
        x: f32,
        y: f32,
        interactive_exclusions: &[ChromeRect],
        extra_drag_rects: &[ChromeRect],
    ) -> ChromeHitTarget {
        if x < 0.0 || y < 0.0 || x >= self.window_width || y >= self.window_height {
            return ChromeHitTarget::None;
        }

        if let Some(edge) = self.hit_test_resize_edge(x, y) {
            return ChromeHitTarget::Resize(edge);
        }

        if let Some(kind) = self.traffic_lights.hit_button(x, y) {
            return ChromeHitTarget::TrafficLight(kind);
        }

        for rect in interactive_exclusions {
            if rect.contains(x, y) {
                return ChromeHitTarget::Client;
            }
        }

        if self.titlebar_rect.contains(x, y) {
            return ChromeHitTarget::DragArea;
        }

        for rect in extra_drag_rects {
            if rect.contains(x, y) {
                return ChromeHitTarget::DragArea;
            }
        }

        ChromeHitTarget::Client
    }
}

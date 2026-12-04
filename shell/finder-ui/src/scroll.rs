//! Smooth spring-damped scrolling and overlay scrollbar fade state.

use tidal_glass::math::{Spring1D, SpringParams};

/// Smooth vertical or horizontal scroller driven by a critically damped `Spring1D`.
#[derive(Debug, Clone)]
pub struct SmoothScroller {
    spring: Spring1D,
    pub max_offset: f32,
    pub scrollbar_alpha: f32,
    fade_hold_secs: f32,
}

impl Default for SmoothScroller {
    fn default() -> Self {
        Self::new()
    }
}

impl SmoothScroller {
    pub fn new() -> Self {
        Self {
            spring: Spring1D::new(0.0),
            max_offset: 0.0,
            scrollbar_alpha: 0.0,
            fade_hold_secs: 0.0,
        }
    }

    #[inline]
    pub fn offset(&self) -> f32 {
        self.spring.value.clamp(0.0, self.max_offset)
    }

    #[inline]
    pub fn target(&self) -> f32 {
        self.spring.target.clamp(0.0, self.max_offset)
    }

    pub fn set_bounds(&mut self, content_extent: f32, viewport_extent: f32) {
        self.max_offset = (content_extent - viewport_extent).max(0.0);
        self.spring.target = self.spring.target.clamp(0.0, self.max_offset);
        self.spring.value = self.spring.value.clamp(0.0, self.max_offset);
    }

    pub fn jump_to(&mut self, offset: f32) {
        let clamped = offset.clamp(0.0, self.max_offset);
        self.spring.value = clamped;
        self.spring.target = clamped;
        self.spring.velocity = 0.0;
    }

    pub fn scroll_by(&mut self, delta: f32) {
        if self.max_offset <= 0.5 {
            return;
        }
        let next = (self.spring.target + delta).clamp(0.0, self.max_offset);
        self.spring.target = next;
        self.scrollbar_alpha = 1.0;
        self.fade_hold_secs = 0.85;
    }

    pub fn ensure_visible(&mut self, item_start: f32, item_end: f32, viewport_extent: f32) {
        if viewport_extent <= 1.0 {
            return;
        }
        let cur = self.spring.target;
        if item_start < cur {
            self.spring.target = item_start.clamp(0.0, self.max_offset);
            self.scrollbar_alpha = 1.0;
            self.fade_hold_secs = 0.65;
        } else if item_end > cur + viewport_extent {
            self.spring.target = (item_end - viewport_extent).clamp(0.0, self.max_offset);
            self.scrollbar_alpha = 1.0;
            self.fade_hold_secs = 0.65;
        }
    }

    /// Advances spring physics and overlay scrollbar fade. Returns `true` if still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        let params = SpringParams {
            stiffness: 340.0,
            damping: 36.0,
        };
        let prev = self.spring.value;
        self.spring.step(dt, params);
        self.spring.value = self.spring.value.clamp(0.0, self.max_offset);

        let spring_moving = !self.spring.is_settled() || (self.spring.value - prev).abs() > 0.05;
        if !spring_moving {
            let clamped = self.spring.target.clamp(0.0, self.max_offset);
            self.spring.value = clamped;
            self.spring.target = clamped;
            self.spring.velocity = 0.0;
        }

        let mut fading = false;
        if self.fade_hold_secs > 0.0 {
            self.fade_hold_secs = (self.fade_hold_secs - dt).max(0.0);
            fading = self.max_offset > 0.5;
        } else if self.scrollbar_alpha > 0.01 {
            self.scrollbar_alpha = (self.scrollbar_alpha - dt * 2.4).max(0.0);
            fading = self.scrollbar_alpha > 0.01;
        }

        spring_moving || fading
    }

    pub fn is_animating(&self) -> bool {
        !self.spring.is_settled() || self.fade_hold_secs > 0.0 || self.scrollbar_alpha > 0.01
    }
}

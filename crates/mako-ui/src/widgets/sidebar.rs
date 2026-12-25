//! Golden Gate translucent sidebar: wallpaper-adaptive glass material, gliding selection and
//! hover pills, lit icon squircles, and sidebar search pill.

use std::time::Instant;

use crate::canvas::Canvas;
use crate::color::{adaptive_veil, blend_straight, with_alpha};
use crate::geom::RectF;
use crate::motion::spring_step;
use crate::tokens::{CornerRadius, ThemeTokens};

/// Where the sidebar's gliding pills are this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SidebarMotion {
    /// Center line of the selection pill in pixels; `None` draws on the active row directly.
    pub selection_y: Option<f32>,
    /// Center line of the hover pill in pixels, and its visibility (`0..=1`).
    pub hover_y: f32,
    pub hover_alpha: f32,
}

/// What the sidebar's springs need from an app's layout. `P` identifies a selectable row.
pub trait SidebarRows<P> {
    fn current(&self) -> P;
    fn row_center(&self, page: P) -> Option<f32>;
}

/// Spring physics driving the sidebar's gliding accent selection pill and subtle hover pill.
pub struct SidebarPhysics<P> {
    pub selection: Option<(f32, f32)>,
    pub hover_y: f32,
    pub hover_velocity: f32,
    pub hover_alpha: f32,
    pub hover_alpha_velocity: f32,
    pub hovered: Option<P>,
    pub last_step: Option<Instant>,
    reduced_motion: bool,
}

impl<P: Copy + PartialEq> SidebarPhysics<P> {
    /// Matches `glass_menu`'s hover spring: stiffness 880, zeta ~0.978 (snappy, zero wobble).
    pub const STIFFNESS: f32 = 880.0;
    pub const ZETA: f32 = 0.978;

    pub fn row_center(layout: &impl SidebarRows<P>, page: P) -> Option<f32> {
        layout.row_center(page)
    }

    pub fn targets(&self, layout: &impl SidebarRows<P>) -> (Option<f32>, Option<f32>) {
        let selection = Self::row_center(layout, layout.current());
        let hover = self
            .hovered
            .filter(|&page| page != layout.current())
            .and_then(|page| Self::row_center(layout, page));
        (selection, hover)
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.hover_velocity = 0.0;
            self.hover_alpha_velocity = 0.0;
            self.last_step = None;
        }
    }

    /// Snaps immediately to the layout (use on resize or DPI change).
    pub fn snap(&mut self, layout: &impl SidebarRows<P>) {
        let (selection, hover) = self.targets(layout);
        self.selection = selection.map(|y| (y, 0.0));
        if let Some(y) = hover {
            self.hover_y = y;
        }
        self.hover_velocity = 0.0;
        self.last_step = None;
    }

    pub fn set_hovered(&mut self, page: Option<P>) -> bool {
        let changed = self.hovered != page;
        self.hovered = page;
        changed
    }

    pub fn is_moving(&self, layout: &impl SidebarRows<P>) -> bool {
        let (selection, hover) = self.targets(layout);
        let settled = |x: f32, v: f32, target: f32| (x - target).abs() < 0.3 && v.abs() < 2.0;
        let selection_settled = match (self.selection, selection) {
            (Some((y, v)), Some(target)) => settled(y, v, target),
            (None, Some(_)) => false,
            _ => true,
        };
        let alpha_target = if hover.is_some() { 1.0 } else { 0.0 };
        let hover_settled = (self.hover_alpha - alpha_target).abs() < 0.004
            && self.hover_alpha_velocity.abs() < 0.05
            && (self.hover_alpha < 0.004
                || hover.is_none_or(|t| settled(self.hover_y, self.hover_velocity, t)));
        !(selection_settled && hover_settled)
    }

    /// Integrates to `now`. Returns whether a pill moved.
    pub fn step(&mut self, now: Instant, layout: &impl SidebarRows<P>) -> bool {
        if !self.is_moving(layout) {
            self.last_step = None;
            return false;
        }
        let dt = self
            .last_step
            .map_or(1.0 / 120.0, |then| now.duration_since(then).as_secs_f32())
            .min(1.0 / 30.0);
        self.last_step = Some(now);
        self.step_dt(dt, layout)
    }

    /// Integrates by an explicit `dt` in seconds. Returns whether a pill moved.
    pub fn step_dt(&mut self, dt: f32, layout: &impl SidebarRows<P>) -> bool {
        if !self.is_moving(layout) {
            self.last_step = None;
            return false;
        }
        if self.reduced_motion {
            let (selection, hover) = self.targets(layout);
            self.selection = selection.map(|y| (y, 0.0));
            if let Some(y) = hover {
                self.hover_y = y;
                self.hover_alpha = 1.0;
            } else {
                self.hover_alpha = 0.0;
            }
            self.hover_velocity = 0.0;
            self.hover_alpha_velocity = 0.0;
            self.last_step = None;
            return true;
        }
        let dt = dt.clamp(0.0, 1.0 / 30.0);
        let (selection, hover) = self.targets(layout);
        let (mut y, mut v) = match (self.selection, selection) {
            (Some(current), _) => current,
            (None, Some(target)) => (target, 0.0),
            (None, None) => (0.0, 0.0),
        };
        let alpha_target = if hover.is_some() { 1.0 } else { 0.0 };
        if let Some(target) = hover
            && self.hover_alpha < 0.015
        {
            self.hover_y = target;
            self.hover_velocity = 0.0;
        }
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            left -= h;
            if let Some(target) = selection {
                spring_step(&mut y, &mut v, target, Self::STIFFNESS, Self::ZETA, h);
            }
            if let Some(target) = hover {
                spring_step(
                    &mut self.hover_y,
                    &mut self.hover_velocity,
                    target,
                    Self::STIFFNESS,
                    Self::ZETA,
                    h,
                );
            }
            spring_step(
                &mut self.hover_alpha,
                &mut self.hover_alpha_velocity,
                alpha_target,
                Self::STIFFNESS,
                Self::ZETA,
                h,
            );
        }
        self.hover_alpha = self.hover_alpha.clamp(0.0, 1.0);
        self.selection = selection.map(|_| (y, v));
        if !self.is_moving(layout) {
            if let (Some((y, v)), Some(target)) = (self.selection.as_mut(), selection) {
                *y = target;
                *v = 0.0;
            }
            self.hover_alpha = alpha_target;
            self.hover_alpha_velocity = 0.0;
            self.last_step = None;
        }
        true
    }

    pub fn motion(&self) -> SidebarMotion {
        SidebarMotion {
            selection_y: self.selection.map(|(y, _)| y),
            hover_y: self.hover_y,
            hover_alpha: self.hover_alpha,
        }
    }
}

impl<P> Default for SidebarPhysics<P> {
    fn default() -> Self {
        Self {
            selection: None,
            hover_y: 0.0,
            hover_velocity: 0.0,
            hover_alpha: 0.0,
            hover_alpha_velocity: 0.0,
            hovered: None,
            last_step: None,
            reduced_motion: false,
        }
    }
}

/// Draws the Golden Gate edge-to-edge translucent sidebar column (or solid fallback) + right edge.
pub fn draw_sidebar_material(
    canvas: &mut Canvas<'_>,
    column: RectF,
    tokens: &ThemeTokens,
    backdrop: Option<Option<f32>>,
    s: f32,
) {
    if let Some(luma) = backdrop {
        let panel = adaptive_veil(tokens.panel, tokens.dark, luma);
        let bounds = crate::canvas::ClipRect::from_rect_f(column).intersect(canvas.clip);
        if !bounds.is_empty() {
            let height = column.height.max(1.0);
            let x0 = bounds.x0 as usize;
            let x1 = bounds.x1 as usize;
            for y in bounds.y0..bounds.y1 {
                let t = (y as f32 + 0.5 - column.y) / height;
                let sheen = (1.0 - t).powi(2) * tokens.panel_sheen;
                let veil = blend_straight(panel, 0xFF_FFFFFF, sheen);
                let premul = crate::color::straight_to_premul(veil);
                let row = (y as usize) * canvas.width;
                canvas.pixels[row + x0..row + x1].fill(premul);
            }
        }
    } else {
        canvas.fill_rect(column, tokens.sidebar);
    }
    canvas.fill_rect(
        RectF::new(
            column.right() - s.round().max(1.0),
            column.y,
            s.round().max(1.0),
            column.height,
        ),
        tokens.sidebar_edge,
    );
}

/// Draws the unified Golden Gate keyboard focus ring around a sidebar row.
pub fn draw_sidebar_focus_ring(
    canvas: &mut Canvas<'_>,
    row: RectF,
    tokens: &ThemeTokens,
    s: f32,
) {
    canvas.focus_ring(
        row,
        (CornerRadius::ROW_PILL * s).round(),
        with_alpha(tokens.blue, 0.75),
        s,
    );
}

/// Draws the gliding hover and accent selection pills behind sidebar rows.
pub fn draw_sidebar_pills(
    canvas: &mut Canvas<'_>,
    model: RectF,
    motion: &SidebarMotion,
    selection_y: Option<f32>,
    tokens: &ThemeTokens,
    s: f32,
) {
    let look = SidebarPills {
        selection: tokens.blue_row,
        hover: with_alpha(tokens.primary, 0.08),
        radius: (CornerRadius::ROW_PILL * s).round(),
    };
    look.draw(canvas, model, motion, selection_y);
}

/// The look of a sidebar's gliding selection and hover pills.
#[derive(Debug, Clone, Copy)]
pub struct SidebarPills {
    pub selection: u32,
    pub hover: u32,
    pub radius: f32,
}

impl SidebarPills {
    /// Draws both pills, each as large as the row `model`.
    pub fn draw(
        self,
        canvas: &mut Canvas<'_>,
        model: RectF,
        motion: &SidebarMotion,
        selection_y: Option<f32>,
    ) {
        let pill = |center: f32| {
            RectF::new(model.x, center - model.height * 0.5, model.width, model.height)
        };
        if motion.hover_alpha > 0.002 {
            let color = with_alpha(self.hover, motion.hover_alpha.min(1.0));
            canvas.fill_rounded_rect(pill(motion.hover_y), self.radius, color);
        }
        if let Some(y) = selection_y {
            canvas.fill_rounded_rect(pill(y), self.radius, self.selection);
        }
    }
}

/// Draws the softly lit color squircle tile behind a sidebar row glyph.
pub fn draw_sidebar_tile(canvas: &mut Canvas<'_>, icon: RectF, color: u32, s: f32) {
    let radius = (CornerRadius::ICON_TILE * s).round();
    canvas.draw_rounded_shadow(icon, radius, 1.5 * s, 0.5 * s, 0x2A_000000);
    canvas.fill_rounded_gradient(
        icon,
        radius,
        blend_straight(color, 0xFF_FFFFFF, 0.22),
        blend_straight(color, 0xFF_000000, 0.10),
    );
    canvas.stroke_rounded_rect_specular(icon, radius, 0x55_FFFFFF, 0x1A_000000);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct DummyRows(u8);
    impl SidebarRows<u8> for DummyRows {
        fn current(&self) -> u8 {
            self.0
        }
        fn row_center(&self, page: u8) -> Option<f32> {
            Some(100.0 + page as f32 * 30.0)
        }
    }

    #[test]
    fn sidebar_physics_glides_and_settles_to_zero_idle() {
        let mut phys = SidebarPhysics::default();
        let mut rows = DummyRows(0);
        phys.snap(&rows);
        assert!(!phys.is_moving(&rows));

        rows.0 = 2;
        assert!(phys.is_moving(&rows));
        let start = Instant::now();
        for i in 1..=200 {
            phys.step(start + Duration::from_millis(i * 8), &rows);
        }
        assert!(!phys.is_moving(&rows));
        assert_eq!(phys.motion().selection_y, Some(160.0));
    }

    #[test]
    fn sidebar_reduced_motion_snaps_in_single_step() {
        let mut phys = SidebarPhysics::default();
        phys.set_reduced_motion(true);
        let mut rows = DummyRows(0);
        phys.snap(&rows);
        rows.0 = 3;
        assert!(phys.step_dt(1.0 / 120.0, &rows));
        assert!(!phys.is_moving(&rows));
        assert_eq!(phys.motion().selection_y, Some(190.0));
    }
}

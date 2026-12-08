//! The sidebar of Mako's own apps: its translucent material, the gliding selection and hover
//! pills (the context menu's hover spring) and the coloured icon tile of a row.

use std::time::Instant;

use finder_render::primitives::Canvas;
use shell_ui::RectF;

use super::paint::{adaptive_veil, blend_straight, fill_rounded_gradient, with_alpha};
use super::palette::Palette;
use super::spring;

/// Where the sidebar's gliding pills are, as in the context menu: the blue selection slides to
/// the page on show and a faint hover pill follows the pointer, fading in and out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SidebarMotion {
    /// Centre line of the selection pill, in pixels; `None` draws it on the active row.
    pub selection_y: Option<f32>,
    /// Centre line of the hover pill, in pixels, and how visible it is (0..=1).
    pub hover_y: f32,
    pub hover_alpha: f32,
}

/// What the sidebar's springs need from an app's layout. `P` names a row that can be shown.
pub(crate) trait SidebarRows<P> {
    /// The row that is selected.
    fn current(&self) -> P;
    /// Centre line, in pixels, of `page`'s row; `None` when it has none.
    fn row_center(&self, page: P) -> Option<f32>;
}

/// The sidebar's pills, on the context menu's hover spring: the blue selection glides to the
/// page on show; a faint pill follows the pointer over rows that open a page.
pub(crate) struct SidebarPhysics<P> {
    /// Selection centre and velocity (pixels); `None` until laid out, then it snaps.
    pub(crate) selection: Option<(f32, f32)>,
    pub(crate) hover_y: f32,
    pub(crate) hover_velocity: f32,
    pub(crate) hover_alpha: f32,
    pub(crate) hover_alpha_velocity: f32,
    /// The page row under the pointer.
    pub(crate) hovered: Option<P>,
    pub(crate) last_step: Option<Instant>,
}

impl<P: Copy + PartialEq> SidebarPhysics<P> {
    /// `glass_menu`'s hover spring: stiffness 880, damping 58 (zeta ~0.98, no wobble).
    pub(crate) const STIFFNESS: f32 = 880.0;
    pub(crate) const ZETA: f32 = 0.978;

    /// Centre line, in pixels, of `page`'s row.
    pub(crate) fn row_center(layout: &impl SidebarRows<P>, page: P) -> Option<f32> {
        layout.row_center(page)
    }

    pub(crate) fn targets(&self, layout: &impl SidebarRows<P>) -> (Option<f32>, Option<f32>) {
        let selection = Self::row_center(layout, layout.current());
        let hover = self
            .hovered
            .filter(|&page| page != layout.current())
            .and_then(|page| Self::row_center(layout, page));
        (selection, hover)
    }

    /// Jumps to where the layout says (a resize or DPI change must not glide).
    pub(crate) fn snap(&mut self, layout: &impl SidebarRows<P>) {
        let (selection, hover) = self.targets(layout);
        self.selection = selection.map(|y| (y, 0.0));
        if let Some(y) = hover {
            self.hover_y = y;
        }
        self.hover_velocity = 0.0;
        self.last_step = None;
    }

    /// Pointer over the sidebar: returns whether the hovered row changed.
    pub(crate) fn set_hovered(&mut self, page: Option<P>) -> bool {
        let changed = self.hovered != page;
        self.hovered = page;
        changed
    }

    pub(crate) fn is_moving(&self, layout: &impl SidebarRows<P>) -> bool {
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
    pub(crate) fn step(&mut self, now: Instant, layout: &impl SidebarRows<P>) -> bool {
        if !self.is_moving(layout) {
            self.last_step = None;
            return false;
        }
        let dt = self
            .last_step
            .map_or(1.0 / 120.0, |then| now.duration_since(then).as_secs_f32())
            .min(1.0 / 30.0);
        self.last_step = Some(now);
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
            // Appearing from nothing: it fades in on its row rather than sliding from the last.
            self.hover_y = target;
            self.hover_velocity = 0.0;
        }
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            left -= h;
            if let Some(target) = selection {
                spring(&mut y, &mut v, target, Self::STIFFNESS, Self::ZETA, h);
            }
            if let Some(target) = hover {
                spring(
                    &mut self.hover_y,
                    &mut self.hover_velocity,
                    target,
                    Self::STIFFNESS,
                    Self::ZETA,
                    h,
                );
            }
            spring(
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
            // Land exactly, so the settled frame matches the static drawing.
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

    pub(crate) fn motion(&self) -> SidebarMotion {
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
        }
    }
}

/// The sidebar column's material: the window's blurred backdrop under a veil with a soft
/// sheen (a flat fill without a backdrop), closed by a hairline on its right edge.
pub(crate) fn draw_sidebar_material(
    canvas: &mut Canvas<'_>,
    column: RectF,
    palette: &Palette,
    backdrop: Option<Option<f32>>,
    dark: bool,
    s: f32,
) {
    // The Tahoe sidebar is the window's own translucent material from edge to edge:
    // Finder's HostBackdrop (blurred desktop) under a light veil with a soft sheen.
    if let Some(luma) = backdrop {
        // Like Apple's material, the veil thickens where the wallpaper fights the text:
        // over bright wallpaper in dark mode, over dark wallpaper in light mode.
        let panel = adaptive_veil(palette.panel, dark, luma);
        canvas.clear_rect(column);
        let (top, bottom) = (canvas.clip.y0.max(0), canvas.clip.y1);
        let height = column.height.max(1.0);
        for y in top..bottom {
            let t = (y as f32 + 0.5 - column.y) / height;
            let sheen = (1.0 - t).powi(2) * palette.panel_sheen;
            let veil = blend_straight(panel, 0xFF_FFFFFF, sheen);
            canvas.fill_rect(RectF::new(column.x, y as f32, column.width, 1.0), veil);
        }
    } else {
        canvas.fill_rect(column, palette.sidebar);
    }
    canvas.fill_rect(
        RectF::new(
            column.right() - s.round().max(1.0),
            column.y,
            s.round().max(1.0),
            column.height,
        ),
        palette.sidebar_edge,
    );
}

/// The gliding pills. Every row shares one x, width and height, so both are drawn from
/// `model`, any one row's rectangle: the faint hover pill under the blue selection.
pub(crate) fn draw_sidebar_pills(
    canvas: &mut Canvas<'_>,
    model: RectF,
    motion: &SidebarMotion,
    selection_y: Option<f32>,
    palette: &Palette,
    s: f32,
) {
    let radius = (7.0 * s).round();
    let pill = |center: f32| {
        RectF::new(
            model.x,
            center - model.height * 0.5,
            model.width,
            model.height,
        )
    };
    if motion.hover_alpha > 0.002 {
        canvas.fill_rounded_rect(
            pill(motion.hover_y),
            radius,
            with_alpha(palette.primary, 0.08 * motion.hover_alpha.min(1.0)),
        );
    }
    if let Some(y) = selection_y {
        canvas.fill_rounded_rect(pill(y), radius, palette.blue_row);
    }
}

/// The rounded, softly lit colour tile behind a sidebar row's glyph.
pub(crate) fn draw_sidebar_tile(canvas: &mut Canvas<'_>, icon: RectF, color: u32, s: f32) {
    let radius = (5.5 * s).round();
    canvas.draw_rounded_shadow(icon, radius, 1.5 * s, 0.5 * s, 0x2A_000000);
    fill_rounded_gradient(
        canvas,
        icon,
        radius,
        blend_straight(color, 0xFF_FFFFFF, 0.22),
        blend_straight(color, 0xFF_000000, 0.10),
    );
    canvas.stroke_rounded_rect_specular(icon, radius, 0x55_FFFFFF, 0x1A_000000);
}

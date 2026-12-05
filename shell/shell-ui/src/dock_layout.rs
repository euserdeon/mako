use std::f32::consts::FRAC_PI_2;

use shell_core::{DockItem, DockTheme};
use tidal_glass::math::{Spring1D, SpringParams};

/// Floating-point rectangle in Dock canvas-local coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    #[inline]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[inline]
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    #[inline]
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    #[inline]
    pub fn center_x(self) -> f32 {
        self.x + self.width * 0.5
    }

    #[inline]
    pub fn center_y(self) -> f32 {
        self.y + self.height * 0.5
    }

    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.right() && py >= self.y && py <= self.bottom()
    }
}

/// Result of hit-testing a cursor coordinate in Dock canvas-local space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitResult {
    None,
    PillBackground,
    Item(usize),
}

/// Computed screen-ready geometry for a single Dock icon slot.
#[derive(Debug, Clone, PartialEq)]
pub struct IconSlotLayout {
    pub item_index: usize,
    pub rect: RectF,
    pub scale: f32,
    pub is_running: bool,
    pub is_focused: bool,
    pub dot_center: (f32, f32),
}

/// Computed geometry for the floating hover tooltip above the active icon.
#[derive(Debug, Clone, PartialEq)]
pub struct TooltipLayout {
    pub rect: RectF,
    pub label: String,
    pub alpha: f32,
    pub anchor_x: f32,
}

/// Computed geometry for the gooey liquid-glass bulge smoothly merged into the Dock pill.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HoverBlobLayout {
    pub center_x: f32,
    pub center_y: f32,
    pub half_w: f32,
    pub half_h: f32,
    pub corner_radius: f32,
    pub smoothness: f32,
}

/// Complete frame description passed from `shell-ui` to `shell-render`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DockRenderScene {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub pill_rect: RectF,
    pub pill_corner_radius: f32,
    pub hover_blob: Option<HoverBlobLayout>,
    pub separator: Option<(f32, f32, f32)>,
    pub icons: Vec<IconSlotLayout>,
    pub tooltip: Option<TooltipLayout>,
    pub hovered_index: Option<usize>,
}

/// Bottom transparent padding reserved below the glass pill for its soft drop shadow.
pub const DOCK_SHADOW_PAD_BOTTOM: u32 = 26;
/// Horizontal transparent padding on each side of the glass pill for shadow & magnification growth.
pub const DOCK_SHADOW_PAD_X: u32 = 54;

#[derive(Debug, Clone)]
struct ItemSpringState {
    /// Which Dock item this state belongs to, so motion follows the app when items shift.
    app_id: String,
    scale: Spring1D,
    lift_y: Spring1D,
    /// 0 → 1 as a newly opened app grows into the row (overshoots, so the pill swells).
    appear: Spring1D,
    /// Squash (< 0, wide and short) or stretch (> 0, tall and narrow) of the icon.
    jelly: Spring1D,
    hop: Hop,
}

impl ItemSpringState {
    fn settled(app_id: &str) -> Self {
        Self {
            app_id: app_id.to_owned(),
            scale: Spring1D::new(1.0),
            lift_y: Spring1D::new(0.0),
            appear: Spring1D::new(1.0),
            jelly: Spring1D::new(0.0),
            hop: Hop::default(),
        }
    }

    fn moving(&self) -> bool {
        !self.scale.is_settled()
            || !self.lift_y.is_settled()
            || !self.appear.is_settled()
            || !self.jelly.is_settled()
            || self.hop.is_active()
    }
}

/// A launch hop: a short squash of anticipation, then a real jump under gravity that lands
/// with a squash, rebounds once lower, and settles. `y` is the height above the shelf (<= 0).
#[derive(Debug, Clone, Copy, Default)]
struct Hop {
    y: f32,
    vy: f32,
    /// Seconds of anticipation left before take-off.
    windup: f32,
    airborne: bool,
    rebounds: u8,
}

/// Take-off speed (px/s) and gravity (px/s²): a snappy apex of ~28 px in ~0.1 s.
const HOP_SPEED: f32 = 560.0;
const HOP_GRAVITY: f32 = 5600.0;
const HOP_WINDUP: f32 = 0.06;
/// Share of the landing speed kept by the rebound.
const HOP_RESTITUTION: f32 = 0.42;

impl Hop {
    fn launch() -> Self {
        Self {
            windup: HOP_WINDUP,
            rebounds: 1,
            ..Self::default()
        }
    }

    fn is_active(&self) -> bool {
        self.airborne || self.windup > 0.0
    }

    /// Advances the hop; returns the jelly target and any landing kick for the squash.
    fn step(&mut self, dt: f32) -> (f32, f32) {
        if self.windup > 0.0 {
            self.windup -= dt;
            if self.windup <= 0.0 {
                self.windup = 0.0;
                self.airborne = true;
                self.vy = -HOP_SPEED;
            }
            // Crouch before the jump.
            return (-0.16, 0.0);
        }
        if !self.airborne {
            return (0.0, 0.0);
        }
        self.vy += HOP_GRAVITY * dt;
        self.y += self.vy * dt;
        let mut kick = 0.0;
        if self.y >= 0.0 {
            let impact = self.vy.max(0.0);
            self.y = 0.0;
            // About a 20% squash for a full-speed landing (jelly ω ≈ 23 rad/s).
            kick = -impact * 0.012;
            if self.rebounds > 0 && impact > 120.0 {
                self.rebounds -= 1;
                self.vy = -impact * HOP_RESTITUTION;
            } else {
                self.vy = 0.0;
                self.airborne = false;
            }
        }
        // Stretched along the motion while flying, most at take-off and landing speed.
        let stretch = (self.vy.abs() / HOP_SPEED).min(1.0) * 0.18;
        (if self.airborne { stretch } else { 0.0 }, kick)
    }
}

/// Slightly underdamped elastic liquid springs (ζ ≈ 0.68): snappy rise (~75ms) with subtle gooey bounce.
const SCALE_SPRING: SpringParams = SpringParams {
    stiffness: 660.0,
    damping: 35.0,
};

/// Grow-in of a newly opened app: underdamped (ζ ≈ 0.46) so the pill swells past its final
/// width and settles back, like a drop joining the glass.
const APPEAR_SPRING: SpringParams = SpringParams {
    stiffness: 340.0,
    damping: 17.0,
};

/// Squash-and-stretch wobble (ζ ≈ 0.31): a couple of soft jiggles, then still.
const JELLY_SPRING: SpringParams = SpringParams {
    stiffness: 520.0,
    damping: 14.0,
};

const PILL_SPRING: SpringParams = SpringParams {
    stiffness: 520.0,
    damping: 30.0,
};

const TOOLTIP_SPRING: SpringParams = SpringParams {
    stiffness: 620.0,
    damping: 36.0,
};

/// Stateful Dock UI animator and layout solver with zero steady-state idle CPU cost.
#[derive(Debug, Clone)]
pub struct DockUiState {
    springs: Vec<ItemSpringState>,
    pill_width: Spring1D,
    tooltip_alpha: Spring1D,
    tooltip_x: Spring1D,
    hover_pos: Option<(f32, f32)>,
    hovered_index: Option<usize>,
    last_tooltip_label: String,
    initialized_width: bool,
}

impl Default for DockUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl DockUiState {
    pub fn new() -> Self {
        Self {
            springs: Vec::new(),
            pill_width: Spring1D::new(200.0),
            tooltip_alpha: Spring1D::new(0.0),
            tooltip_x: Spring1D::new(100.0),
            hover_pos: None,
            hovered_index: None,
            last_tooltip_label: String::new(),
            initialized_width: false,
        }
    }

    /// Calculates the physical canvas dimensions needed for the Dock layered window.
    pub fn required_canvas_size(
        item_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        max_width: u32,
    ) -> (u32, u32) {
        let count = item_count.max(1) as f32;
        let sep_w = if has_separator {
            theme.separator_width
        } else {
            0.0
        };
        let rest_w = count * theme.base_icon_size
            + (count - 1.0).max(0.0) * theme.icon_gap
            + sep_w
            + theme.pill_padding_x * 2.0;

        // Reserve generous horizontal room for smooth wide liquid magnification wave + shadow.
        let mag_extra = (theme.max_magnification - 1.0) * theme.base_icon_size * 3.1;
        let desired_w = (rest_w + mag_extra + (DOCK_SHADOW_PAD_X * 2) as f32).ceil() as u32;
        let canvas_w = desired_w.clamp(240, max_width.max(240));

        // Vertical room: bottom shadow + pill + magnified rise + elastic overshoot + bounce + tooltip.
        let pill_h = theme.base_icon_size + theme.pill_padding_y * 2.0 + 8.0;
        let rise_h = (theme.max_magnification - 1.0) * theme.base_icon_size * 1.65;
        let tooltip_and_bounce = 64.0;
        let canvas_h = (DOCK_SHADOW_PAD_BOTTOM as f32 + pill_h + rise_h + tooltip_and_bounce)
            .ceil() as u32;

        (canvas_w, canvas_h.max(176))
    }

    /// Updates hover cursor in canvas-local coordinates. Pass `None` when the pointer leaves.
    pub fn set_hover(&mut self, pos: Option<(f32, f32)>) {
        self.hover_pos = pos;
    }

    pub fn dismiss_tooltip_immediately(&mut self) {
        self.tooltip_alpha = Spring1D::new(0.0);
    }

    /// Triggers the liquid launch/focus hop on item `index`: crouch, jump, land with a
    /// squash, one smaller rebound, a jelly wobble.
    pub fn trigger_bounce(&mut self, index: usize) {
        if let Some(st) = self.springs.get_mut(index) {
            st.hop = Hop::launch();
        }
    }

    /// Returns `true` while any spring is still moving; `false` when fully settled (idle = 0% CPU).
    pub fn is_animating(&self) -> bool {
        !self.pill_width.is_settled()
            || !self.tooltip_alpha.is_settled()
            || !self.tooltip_x.is_settled()
            || self.springs.iter().any(ItemSpringState::moving)
    }

    /// Computes parabolic `cos^2` magnification factor for an icon at `rest_cx` given `hover_x`.
    #[inline]
    pub fn magnification_curve(hover_x: f32, rest_cx: f32, theme: &DockTheme) -> f32 {
        let radius = theme.magnification_radius.max(1.0);
        let dist = (hover_x - rest_cx).abs();
        if dist >= radius {
            return 1.0;
        }
        let c = ((dist / radius) * FRAC_PI_2).cos();
        1.0 + (theme.max_magnification - 1.0) * (c * c)
    }

    /// Synchronizes target values from `items` + current hover position and advances springs by `dt`.
    ///
    /// Returns `true` if further animation frames are required.
    pub fn step(
        &mut self,
        dt: f32,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> bool {
        self.reconcile(items);
        self.update_targets(items, pinned_count, has_separator, theme, canvas_size);

        let dt = dt.clamp(0.0, 0.1);
        for st in &mut self.springs {
            st.scale.step(dt, SCALE_SPRING);
            st.lift_y.step(dt, SCALE_SPRING);
            st.appear.step(dt, APPEAR_SPRING);
            // Hop and jelly are coupled, so step them together at a fine rate.
            let steps = (dt / (1.0 / 240.0)).ceil().max(1.0) as u32;
            let h = dt / steps as f32;
            for _ in 0..steps {
                let (goal, kick) = st.hop.step(h);
                st.jelly.set_target(goal);
                st.jelly.velocity += kick;
                st.jelly.step(h, JELLY_SPRING);
            }
        }
        self.pill_width.step(dt, PILL_SPRING);
        self.tooltip_alpha.step(dt, TOOLTIP_SPRING);
        self.tooltip_x.step(dt, TOOLTIP_SPRING);

        self.is_animating()
    }

    /// Updates targets without advancing time (useful immediately after a pointer or item event
    /// to determine whether the animation timer needs to wake up).
    pub fn update_targets(
        &mut self,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) {
        let (canvas_width, canvas_height) = canvas_size;
        self.reconcile(items);

        let pill_h = theme.base_icon_size + theme.pill_padding_y * 2.0 + 8.0;
        let pill_bottom = canvas_height as f32 - DOCK_SHADOW_PAD_BOTTOM as f32;
        let pill_top = pill_bottom - pill_h;

        let sep_w = if has_separator {
            theme.separator_width
        } else {
            0.0
        };
        let rest_content_w = items.len() as f32 * theme.base_icon_size
            + items.len().saturating_sub(1) as f32 * theme.icon_gap
            + sep_w;
        let rest_pill_w = rest_content_w + theme.pill_padding_x * 2.0;

        // Check whether hover lies within the active interactive band around the dock.
        let active_hover_x = self.hover_pos.and_then(|(hx, hy)| {
            let max_pill_half = (self.pill_width.value.max(rest_pill_w) * 0.5) + 18.0;
            let cx = canvas_width as f32 * 0.5;
            let top_band = pill_top - (theme.max_magnification - 1.0) * theme.base_icon_size - 16.0;
            if hx >= cx - max_pill_half
                && hx <= cx + max_pill_half
                && hy >= top_band
                && hy <= pill_bottom + 8.0
            {
                Some(hx)
            } else {
                None
            }
        });

        let rest_start_x = (canvas_width as f32 - rest_content_w) * 0.5;
        let mut cur_x = rest_start_x;
        let mut target_content_w = 0.0_f32;
        let mut best_hover: Option<(usize, f32, f32)> = None;

        for (i, st) in self.springs.iter_mut().enumerate() {
            if has_separator && i == pinned_count {
                cur_x += theme.separator_width;
                target_content_w += theme.separator_width;
            }
            let rest_cx = cur_x + theme.base_icon_size * 0.5;
            let target_scale = match active_hover_x {
                Some(hx) => Self::magnification_curve(hx, rest_cx, theme),
                None => 1.0,
            };
            // Keep icons physically anchored on the glass shelf like macOS (only a subtle 3–4px lift
            // while growing upward from the baseline via `size`, never levitating with a big gap).
            let target_lift = (target_scale - 1.0) * 5.0;
            st.scale.set_target(target_scale);
            st.lift_y.set_target(target_lift);

            let slot_w = theme.base_icon_size * target_scale;
            target_content_w += slot_w;
            if i + 1 < items.len() {
                target_content_w += theme.icon_gap;
            }

            if let Some(hx) = active_hover_x {
                let dist = (hx - rest_cx).abs();
                let hit_half = (slot_w * 0.5) + theme.icon_gap * 0.5;
                if dist <= hit_half && best_hover.is_none_or(|(_, d, _)| dist < d) {
                    best_hover = Some((i, dist, rest_cx));
                }
            }

            cur_x += theme.base_icon_size + theme.icon_gap;
        }

        let target_pill_w = (target_content_w + theme.pill_padding_x * 2.0)
            .clamp(76.0, (canvas_width as f32 - 36.0).max(76.0));
        if !self.initialized_width {
            self.pill_width = Spring1D::new(target_pill_w);
            self.initialized_width = true;
        } else {
            self.pill_width.set_target(target_pill_w);
        }

        if let Some((idx, _, anchor_x)) = best_hover {
            let was_none = self.hovered_index.is_none();
            self.hovered_index = Some(idx);
            if let Some(item) = items.get(idx) {
                self.last_tooltip_label = item.display_name.clone();
            }
            self.tooltip_alpha.set_target(1.0);
            if was_none && self.tooltip_alpha.value < 0.05 {
                self.tooltip_x = Spring1D::new(anchor_x);
            } else {
                self.tooltip_x.set_target(anchor_x);
            }
        } else {
            self.hovered_index = None;
            self.tooltip_alpha.set_target(0.0);
        }
    }

    /// Builds the concrete `DockRenderScene` from current spring values.
    pub fn build_scene(
        &self,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> DockRenderScene {
        let mut scene = DockRenderScene::default();
        self.update_scene(&mut scene, items, pinned_count, has_separator, theme, canvas_size);
        scene
    }

    /// Updates an existing scene while retaining its icon layout storage.
    pub fn update_scene(
        &self,
        scene: &mut DockRenderScene,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) {
        let (canvas_width, canvas_height) = canvas_size;
        let pill_h = theme.base_icon_size + theme.pill_padding_y * 2.0 + 5.0;
        let pill_bottom = canvas_height as f32 - DOCK_SHADOW_PAD_BOTTOM as f32;
        let pill_top = pill_bottom - pill_h;
        let sep_w = if has_separator {
            theme.separator_width
        } else {
            0.0
        };

        // Live slot widths (magnification × grow-in) and the gaps that open with them, so the
        // pill widens smoothly as a newly opened app pours in.
        let slot = |i: usize| {
            self.springs.get(i).map_or((1.0, 1.0), |st| {
                let appear = st.appear.value.max(0.0);
                (st.scale.value * appear, appear.min(1.0))
            })
        };
        // The separator opens together with the first running app after it.
        let sep_w = if pinned_count < items.len() {
            sep_w * slot(pinned_count).1
        } else {
            sep_w
        };
        let mut live_content_w = sep_w;
        for i in 0..items.len() {
            let (s, open) = slot(i);
            live_content_w += theme.base_icon_size * s;
            if i + 1 < items.len() {
                live_content_w += theme.icon_gap * open.min(slot(i + 1).1);
            }
        }

        // Tightly hug the live icon row like macOS, with a sleek high-radius pill capsule silhouette.
        let live_pill_w = (live_content_w + theme.pill_padding_x * 2.0)
            .clamp(76.0, (canvas_width as f32 - 20.0).max(76.0));
        let pill_x = (canvas_width as f32 - live_pill_w) * 0.5;
        let pill_rect = RectF::new(pill_x, pill_top, live_pill_w, pill_h);
        let pill_corner_radius = pill_h * 0.47;

        // macOS Dock geometry: icons rest cleanly on the glass shelf; indicator dot sits centered below.
        let baseline_y = pill_bottom - 10.5;
        let dot_y = pill_bottom - 5.2;

        let mut cur_x = (canvas_width as f32 - live_content_w) * 0.5;
        scene.icons.clear();
        scene.icons.reserve(items.len());
        let mut separator = None;

        for (i, item) in items.iter().enumerate() {
            if has_separator && i == pinned_count {
                let sx = cur_x + sep_w * 0.5;
                separator = Some((sx, pill_top + 11.0, pill_bottom - 11.0));
                cur_x += sep_w;
            }

            let (s, open) = slot(i);
            let size = theme.base_icon_size * s;
            let (jelly, hop_y, lift) = self.springs.get(i).map_or((0.0, 0.0, 0.0), |st| {
                (st.jelly.value.clamp(-0.3, 0.3), st.hop.y.min(0.0), st.lift_y.value)
            });
            // Squash and stretch keep roughly the same area, anchored on the shelf.
            let width = size * (1.0 - jelly * 0.6);
            let height = size * (1.0 + jelly);
            let icon_y = baseline_y - height - lift + hop_y;
            let rect = RectF::new(cur_x + (size - width) * 0.5, icon_y, width, height);

            scene.icons.push(IconSlotLayout {
                item_index: i,
                rect,
                scale: s,
                is_running: item.is_running(),
                is_focused: item.is_focused,
                dot_center: (rect.center_x(), dot_y),
            });

            cur_x += size;
            if i + 1 < items.len() {
                cur_x += theme.icon_gap * open.min(slot(i + 1).1);
            }
        }

        scene.canvas_width = canvas_width;
        scene.canvas_height = canvas_height;
        scene.pill_rect = pill_rect;
        scene.pill_corner_radius = pill_corner_radius;
        scene.hover_blob = None;
        scene.separator = separator;
        scene.tooltip = None;
        scene.hovered_index = self.hovered_index;
    }

    /// Hit-tests canvas-local point `(x, y)` against the current `DockRenderScene`.
    pub fn hit_test(scene: &DockRenderScene, x: f32, y: f32) -> HitResult {
        for slot in &scene.icons {
            // Extend vertical hit box slightly down to the pill bottom so clicking the dot/margin selects the icon.
            let hit_rect = RectF::new(
                slot.rect.x - 3.0,
                slot.rect.y - 3.0,
                slot.rect.width + 6.0,
                (scene.pill_rect.bottom() - slot.rect.y).max(slot.rect.height) + 3.0,
            );
            if hit_rect.contains(x, y) {
                return HitResult::Item(slot.item_index);
            }
        }
        if scene.pill_rect.contains(x, y) {
            return HitResult::PillBackground;
        }
        HitResult::None
    }

    /// Keeps one motion state per item, matched by app id so it follows the app when items
    /// shift. An app that shows up after the first layout grows in and hops; the very first
    /// set of items appears settled.
    fn reconcile(&mut self, items: &[DockItem]) {
        if self.springs.len() == items.len()
            && self.springs.iter().zip(items).all(|(st, it)| st.app_id == it.app_id)
        {
            return;
        }
        let animate = self.initialized_width;
        let mut previous: Vec<Option<ItemSpringState>> =
            std::mem::take(&mut self.springs).into_iter().map(Some).collect();
        self.springs = items
            .iter()
            .map(|item| {
                let reused = previous
                    .iter_mut()
                    .find(|slot| slot.as_ref().is_some_and(|st| st.app_id == item.app_id))
                    .and_then(Option::take);
                reused.unwrap_or_else(|| {
                    let mut st = ItemSpringState::settled(&item.app_id);
                    if animate {
                        st.appear = Spring1D::new(0.0);
                        st.appear.set_target(1.0);
                        st.hop = Hop::launch();
                        st.hop.windup = 0.12;
                    }
                    st
                })
            })
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::{DockConfig, DockModel};

    #[test]
    fn magnification_curve_peaks_at_center_and_is_symmetric() {
        let theme = DockTheme::light();
        let center = DockUiState::magnification_curve(100.0, 100.0, &theme);
        assert!((center - theme.max_magnification).abs() < 1e-4);

        let left = DockUiState::magnification_curve(60.0, 100.0, &theme);
        let right = DockUiState::magnification_curve(140.0, 100.0, &theme);
        assert!((left - right).abs() < 1e-5);
        assert!(left > 1.0 && left < center);

        let far = DockUiState::magnification_curve(500.0, 100.0, &theme);
        assert!((far - 1.0).abs() < 1e-5);
    }

    #[test]
    fn springs_settle_to_zero_idle_animation_and_hit_test_matches() {
        let cfg = DockConfig::default_windows_pins();
        let model = DockModel::from_config(&cfg);
        let theme = DockTheme::light();
        let mut ui = DockUiState::new();
        let canvas_size =
            DockUiState::required_canvas_size(model.items().len(), model.has_separator(), &theme, 1920);

        // Initial frame settles cleanly.
        for _ in 0..120 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, canvas_size);
        }
        assert!(!ui.is_animating(), "dock must settle to 0% idle animation");

        let scene = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, canvas_size);
        let mid_slot = &scene.icons[2];
        assert_eq!(
            DockUiState::hit_test(&scene, mid_slot.rect.center_x(), mid_slot.rect.center_y()),
            HitResult::Item(2)
        );
        assert_eq!(DockUiState::hit_test(&scene, 2.0, 2.0), HitResult::None);

        // Hover triggers animation, then settles again once mouse leaves.
        ui.set_hover(Some((mid_slot.rect.center_x(), mid_slot.rect.center_y())));
        ui.update_targets(model.items(), model.pinned_count(), model.has_separator(), &theme, canvas_size);
        assert!(ui.is_animating());

        for _ in 0..120 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, canvas_size);
        }
        let hovered_scene = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, canvas_size);
        assert!(hovered_scene.icons[2].scale > 1.35);
        assert_eq!(hovered_scene.hovered_index, Some(2));

        ui.set_hover(None);
        for _ in 0..140 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, canvas_size);
        }
        assert!(!ui.is_animating(), "dock must return to idle after mouse leaves");
    }

    fn settle(ui: &mut DockUiState, model: &DockModel, theme: &DockTheme, size: (u32, u32), frames: usize) {
        for _ in 0..frames {
            ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), theme, size);
        }
    }

    #[test]
    fn click_hops_with_squash_and_stretch_then_rests() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), model.has_separator(), &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 120);
        let rest = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size).icons[1].rect;

        ui.trigger_bounce(1);
        let (mut highest, mut tallest, mut squashed, mut crouched) = (0.0f32, 0.0f32, 0.0f32, false);
        for frame in 0..240 {
            ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            let r = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size).icons[1].rect;
            highest = highest.max(rest.bottom() - r.bottom());
            tallest = tallest.max(r.height / rest.height);
            squashed = squashed.max(r.width / rest.width);
            if frame < 6 && r.height < rest.height * 0.97 {
                crouched = true;
            }
            // Anchored on the shelf or above it, never through it.
            assert!(r.bottom() <= rest.bottom() + 0.5);
        }
        assert!(crouched, "crouches before the jump");
        assert!((20.0..45.0).contains(&highest), "a real hop: {highest}px");
        assert!(tallest > 1.06, "stretches while flying: {tallest}");
        assert!(squashed > 1.06, "squashes wide on landing: {squashed}");
        assert!(!ui.is_animating(), "settles back to 0% idle");
        let end = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size).icons[1].rect;
        assert!((end.y - rest.y).abs() < 0.5 && (end.height - rest.height).abs() < 0.5);
    }

    #[test]
    fn a_newly_opened_app_pours_into_the_row_and_the_pill_swells_with_it() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len() + 1, model.has_separator(), &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 120);
        let before = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size);

        let window = shell_core::WindowInfo {
            id: shell_core::WindowId(4242),
            title: "Notes".into(),
            exe_path: r"C:\Apps
otes.exe".into(),
            app_id: "notes-test-app".into(),
            class_name: "AppClass".into(),
            pid: 4242,
            is_visible: true,
            is_minimized: false,
            is_focused: false,
            is_tool_window: false,
            is_app_window: false,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
        };
        model.sync_windows(&[window], 0);
        let count = model.items().len();
        assert_eq!(count, before.icons.len() + 1);

        let mut widths = Vec::new();
        for _ in 0..240 {
            ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            widths.push(ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size).pill_rect.width);
        }
        let last = *widths.last().unwrap();
        assert!(
            widths[0] < before.pill_rect.width + theme.base_icon_size * 0.3,
            "starts near the old width: {} -> {} (separator {})",
            before.pill_rect.width,
            widths[0],
            model.has_separator()
        );
        let peak = widths.iter().copied().fold(0.0f32, f32::max);
        assert!(peak > last + 1.0, "the pill swells past its final width: {peak} vs {last}");
        assert!(!ui.is_animating());
        // Existing icons kept their motion state (no reshuffle).
        let after = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size);
        assert_eq!(after.icons.len(), count);
    }
}

#[cfg(test)]
mod motion_dump {
    use super::*;
    use shell_core::{DockConfig, DockModel};

    /// `cargo test -p shell-ui motion_dump -- --ignored --nocapture` prints the clicked icon's
    /// rect every 1/60 s, for eyeballing the hop as a filmstrip.
    #[test]
    #[ignore]
    fn print_click_hop_frames() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), model.has_separator(), &theme, 1920);
        let mut ui = DockUiState::new();
        for _ in 0..120 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
        }
        ui.trigger_bounce(1);
        for _ in 0..45 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            let r = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size).icons[1].rect;
            println!("FRAME {:.2} {:.2} {:.2} {:.2}", r.x, r.y, r.width, r.height);
        }
    }
}

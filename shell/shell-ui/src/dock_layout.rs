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
    /// `Some(app_id)` for an app that just closed and is shrinking out of the row; its
    /// `item_index` is `usize::MAX` and it never takes clicks.
    pub leaving: Option<String>,
    /// How far a press has pulled each edge of `rect` in; clicks still use the full icon.
    pub press_inset: f32,
}

impl IconSlotLayout {
    pub fn is_leaving(&self) -> bool {
        self.leaving.is_some()
    }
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
    pinned: bool,
    scale: Spring1D,
    lift_y: Spring1D,
    /// 0 → 1 while a newly opened app grows into the row, 1 → 0 while a closed one leaves.
    appear: Spring1D,
    /// Seconds before the grow-in starts: the new app's own window burst passes first.
    appear_delay: f32,
    /// Whether the app has a window, which ends a launch bounce.
    running: bool,
    /// The mouse button is down on this icon: it shrinks.
    pressed: bool,
    /// How far the press has shrunk the icon, 0 (rest) to 1 (fully pressed).
    press: f32,
    /// Seconds into the launch bounce, while the app is starting.
    bounce: Option<f32>,
}

impl ItemSpringState {
    fn settled(item: &DockItem) -> Self {
        Self {
            app_id: item.app_id.clone(),
            pinned: item.pinned,
            scale: Spring1D::new(1.0),
            lift_y: Spring1D::new(0.0),
            appear: Spring1D::new(1.0),
            appear_delay: 0.0,
            running: item.is_running(),
            pressed: false,
            press: 0.0,
            bounce: None,
        }
    }

    fn moving(&self) -> bool {
        !self.scale.is_settled()
            || !self.lift_y.is_settled()
            || !self.appear.is_settled()
            || self.appear_delay > 0.0
            || self.bounce.is_some()
            || (self.pressed && self.press < 1.0)
            || (!self.pressed && self.press > 0.0)
    }

    /// Height of the launch bounce above the shelf, as a fraction of the icon size.
    fn bounce_height(&self) -> f32 {
        let Some(t) = self.bounce else { return 0.0 };
        let s = (t / BOUNCE_PERIOD).fract();
        // A thrown ball: rises decelerating, falls accelerating, lands hard.
        4.0 * BOUNCE_HEIGHT * s * (1.0 - s)
    }

    /// Advances every spring of this icon by `dt`.
    fn advance(&mut self, dt: f32) {
        self.scale.step(dt, SCALE_SPRING);
        self.lift_y.step(dt, SCALE_SPRING);
        if self.appear_delay > 0.0 {
            self.appear_delay -= dt;
            if self.appear_delay <= 0.0 {
                self.appear_delay = 0.0;
                self.appear.set_target(1.0);
            }
        } else {
            self.appear.step(dt, APPEAR_SPRING);
        }
        // Pressing shrinks the icon quickly; letting go grows it back a little slower.
        if self.pressed {
            self.press = (self.press + dt / PRESS_IN).min(1.0);
        } else if self.press > 0.0 {
            self.press = (self.press - dt / PRESS_OUT).max(0.0);
        }
        if let Some(t) = self.bounce {
            let next = t + dt;
            let landed = (next / BOUNCE_PERIOD).floor() > (t / BOUNCE_PERIOD).floor();
            // Once the app is up (or the launch has taken too long) the icon stops the next
            // time it lands, never in mid-air.
            if landed && (self.running || next >= BOUNCE_LIMIT) {
                self.bounce = None;
            } else {
                self.bounce = Some(next);
            }
        }
    }
}

/// An app that closed, shrinking out of the row next to the item it used to follow.
#[derive(Debug, Clone)]
struct LeavingItem {
    state: ItemSpringState,
    /// App id of the nearest earlier item that is still in the Dock (`None`: first).
    after: Option<String>,
}

/// Click: the icon shrinks around its centre while the button is held and grows back when it
/// is released. Fully pressed it is drawn at `1 - PRESS_SHRINK` of its size.
pub const PRESS_SHRINK: f32 = 0.16;
/// Seconds to shrink on press, and to grow back on release.
const PRESS_IN: f32 = 0.07;
const PRESS_OUT: f32 = 0.14;
/// Launching an app that is not running: the icon bounces on the shelf until the app has a
/// window. One bounce takes `BOUNCE_PERIOD` seconds and reaches `BOUNCE_HEIGHT` icons up.
const BOUNCE_PERIOD: f32 = 0.64;
const BOUNCE_HEIGHT: f32 = 0.5;
/// A launch that never shows a window stops bouncing after this many seconds.
const BOUNCE_LIMIT: f32 = 10.0;
/// Grow-in waits for the new app's window to finish appearing (when the system is busiest).
const APPEAR_DELAY: f32 = 0.14;

/// Slightly underdamped elastic liquid springs (ζ ≈ 0.68): snappy rise (~75ms) with subtle gooey bounce.
const SCALE_SPRING: SpringParams = SpringParams {
    stiffness: 660.0,
    damping: 35.0,
};

/// Grow-in and shrink-out: nearly critically damped (ζ ≈ 0.87), a smooth glide with only a
/// hint of settle, so the pill widens and closes without lurching.
const APPEAR_SPRING: SpringParams = SpringParams {
    stiffness: 240.0,
    damping: 27.0,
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
    leaving: Vec<LeavingItem>,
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
            leaving: Vec::new(),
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

    /// Marks item `index` as held down (it shrinks), or no item with `None`.
    pub fn set_pressed(&mut self, index: Option<usize>) {
        for (i, st) in self.springs.iter_mut().enumerate() {
            st.pressed = Some(i) == index;
        }
    }

    /// Starts the launch bounce on item `index`: it keeps bouncing until the app has a
    /// window. A bounce already under way carries on.
    pub fn start_launch_bounce(&mut self, index: usize) {
        if let Some(st) = self.springs.get_mut(index)
            && st.bounce.is_none()
        {
            st.running = false;
            st.bounce = Some(0.0);
        }
    }

    /// Returns `true` while any spring is still moving; `false` when fully settled (idle = 0% CPU).
    pub fn is_animating(&self) -> bool {
        !self.pill_width.is_settled()
            || !self.tooltip_alpha.is_settled()
            || !self.tooltip_x.is_settled()
            || !self.leaving.is_empty()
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
            st.advance(dt);
        }
        for gone in &mut self.leaving {
            gone.state.scale.set_target(1.0);
            gone.state.lift_y.set_target(0.0);
            gone.state.advance(dt);
        }
        self.leaving.retain(|gone| gone.state.appear.value > 0.01);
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
        // Row order: items as they are, with each leaving app still next to the item it used to
        // follow; the separator sits before the first unpinned entry.
        #[derive(Clone, Copy)]
        enum Entry {
            Item(usize),
            Gone(usize),
        }
        let mut order: Vec<Entry> = Vec::with_capacity(items.len() + self.leaving.len());
        let mut placed = vec![false; self.leaving.len()];
        let mut place_after = |order: &mut Vec<Entry>, after: Option<&str>| {
            for (g, gone) in self.leaving.iter().enumerate() {
                if !placed[g] && gone.after.as_deref() == after {
                    placed[g] = true;
                    order.push(Entry::Gone(g));
                }
            }
        };
        place_after(&mut order, None);
        for (i, item) in items.iter().enumerate() {
            order.push(Entry::Item(i));
            place_after(&mut order, Some(&item.app_id));
        }
        for (g, done) in placed.iter().enumerate() {
            if !done {
                order.push(Entry::Gone(g));
            }
        }
        let state = |entry: Entry| match entry {
            Entry::Item(i) => self.springs.get(i),
            Entry::Gone(g) => self.leaving.get(g).map(|gone| &gone.state),
        };
        let pinned = |entry: Entry| match entry {
            Entry::Item(i) => i < pinned_count,
            Entry::Gone(g) => self.leaving[g].state.pinned,
        };
        // Live slot widths (magnification × grow-in) and how far each entry's gaps are open.
        let slot = |entry: Entry| {
            state(entry).map_or((1.0, 1.0), |st| {
                let appear = st.appear.value.max(0.0);
                (st.scale.value * appear, appear.min(1.0))
            })
        };
        // The separator opens and closes with the running apps after it.
        let first_unpinned = order.iter().position(|&e| !pinned(e));
        let sep_open = order
            .iter()
            .filter(|&&e| !pinned(e))
            .map(|&e| slot(e).1)
            .fold(0.0f32, f32::max);
        let sep_w = if first_unpinned.is_some() && (has_separator || sep_open > 0.0) {
            theme.separator_width * sep_open
        } else {
            0.0
        };
        let gap_after = |k: usize| -> f32 {
            match order.get(k + 1) {
                Some(&next) => theme.icon_gap * slot(order[k]).1.min(slot(next).1),
                None => 0.0,
            }
        };
        let mut live_content_w = sep_w;
        for (k, &entry) in order.iter().enumerate() {
            live_content_w += theme.base_icon_size * slot(entry).0 + gap_after(k);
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
        scene.icons.reserve(order.len());
        let mut separator = None;

        for (k, &entry) in order.iter().enumerate() {
            if Some(k) == first_unpinned && sep_w > 0.0 {
                let sx = cur_x + sep_w * 0.5;
                separator = Some((sx, pill_top + 11.0, pill_bottom - 11.0));
                cur_x += sep_w;
            }
            let (s, _) = slot(entry);
            let size = theme.base_icon_size * s;
            let Some(st) = state(entry) else {
                continue;
            };
            let leaving = matches!(entry, Entry::Gone(_));
            // The icon itself never shrinks below half size while its slot opens (it reads as
            // the app arriving, not a speck), and shrinks fully when leaving. Hidden until the
            // grow-in starts.
            let appear = st.appear.value.max(0.0);
            let presence = if st.appear_delay > 0.0 {
                0.0
            } else if leaving {
                appear
            } else {
                0.5 + 0.5 * appear.min(1.0) + (appear - 1.0).max(0.0)
            };
            let icon = theme.base_icon_size * st.scale.value * presence;
            // The launch bounce lifts the whole icon, rigidly; its dot stays on the shelf.
            let bounce = st.bounce_height() * theme.base_icon_size;
            let icon_y = baseline_y - icon - st.lift_y.value - bounce;
            let full = RectF::new(cur_x + (size - icon) * 0.5, icon_y, icon, icon);
            // The press shrinks the icon around its centre, eased at both ends.
            let pk = st.press.clamp(0.0, 1.0);
            let pressed = icon * (1.0 - PRESS_SHRINK * pk * pk * (3.0 - 2.0 * pk));
            let rect = RectF::new(
                full.x + (icon - pressed) * 0.5,
                full.y + (icon - pressed) * 0.5,
                pressed,
                pressed,
            );

            scene.icons.push(match entry {
                Entry::Item(i) => IconSlotLayout {
                    item_index: i,
                    rect,
                    scale: s,
                    is_running: items[i].is_running(),
                    is_focused: items[i].is_focused,
                    dot_center: (rect.center_x(), dot_y),
                    leaving: None,
                    press_inset: (icon - pressed) * 0.5,
                },
                Entry::Gone(g) => IconSlotLayout {
                    item_index: usize::MAX,
                    rect,
                    scale: s,
                    is_running: false,
                    is_focused: false,
                    dot_center: (rect.center_x(), dot_y),
                    leaving: Some(self.leaving[g].state.app_id.clone()),
                    press_inset: 0.0,
                },
            });
            cur_x += size + gap_after(k);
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
    ///
    /// As on macOS, the Dock reaches down to the edge of the screen (the bottom of its canvas):
    /// the pointer thrown against the edge stays on the Dock, still magnifying, and a click
    /// there opens the icon above it.
    pub fn hit_test(scene: &DockRenderScene, x: f32, y: f32) -> HitResult {
        let edge = (scene.canvas_height as f32).max(scene.pill_rect.bottom());
        for slot in scene.icons.iter().filter(|slot| !slot.is_leaving()) {
            let m = 3.0 + slot.press_inset;
            let hit_rect = RectF::new(
                slot.rect.x - m,
                slot.rect.y - m,
                slot.rect.width + 2.0 * m,
                (edge - slot.rect.y).max(slot.rect.height) + m,
            );
            if hit_rect.contains(x, y) {
                return HitResult::Item(slot.item_index);
            }
        }
        let pill = scene.pill_rect;
        if RectF::new(pill.x, pill.y, pill.width, (edge - pill.y).max(pill.height)).contains(x, y) {
            return HitResult::PillBackground;
        }
        HitResult::None
    }

    /// Hit-tests a Dock still sliding in, drawn `below` canvas pixels under where it comes to
    /// rest. What is drawn under the point counts, and so does what will rest there: a click
    /// aimed at an icon's place acts at once, before the slide ends. An icon wins over the
    /// glass between icons.
    pub fn hit_test_arriving(scene: &DockRenderScene, x: f32, y: f32, below: f32) -> HitResult {
        let drawn = Self::hit_test(scene, x, y);
        if below <= 0.0 || matches!(drawn, HitResult::Item(_)) {
            return drawn;
        }
        match (drawn, Self::hit_test(scene, x, y + below)) {
            (_, HitResult::Item(idx)) => HitResult::Item(idx),
            (HitResult::None, resting) => resting,
            (drawn, _) => drawn,
        }
    }

    /// Keeps one motion state per item, matched by app id so it follows the app when items
    /// shift. After the first layout, an app that shows up grows in (after a short delay) and
    /// one that goes away shrinks out where it was.
    fn reconcile(&mut self, items: &[DockItem]) {
        if self.springs.len() == items.len()
            && self.springs.iter().zip(items).all(|(st, it)| st.app_id == it.app_id)
        {
            for (st, it) in self.springs.iter_mut().zip(items) {
                st.pinned = it.pinned;
                st.running = it.is_running();
            }
            return;
        }
        let animate = self.initialized_width;
        let old = std::mem::take(&mut self.springs);
        let kept = |id: &str| items.iter().any(|it| it.app_id == id);
        let mut previous: Vec<Option<ItemSpringState>> = old.into_iter().map(Some).collect();
        // A returning app (closed and reopened quickly) picks up its leaving state.
        let mut returning: Vec<Option<LeavingItem>> =
            std::mem::take(&mut self.leaving).into_iter().map(Some).collect();
        // Apps that are gone start leaving, remembering their earlier neighbour still present.
        let mut last_kept: Option<String> = None;
        for slot in &mut previous {
            let Some(st) = slot.as_ref() else { continue };
            if kept(&st.app_id) {
                last_kept = Some(st.app_id.clone());
            } else if let Some(mut st) = slot.take()
                && animate
            {
                st.appear_delay = 0.0;
                st.appear.set_target(0.0);
                st.pressed = false;
                st.bounce = None;
                self.leaving.push(LeavingItem {
                    state: st,
                    after: last_kept.clone(),
                });
            }
        }
        self.springs = items
            .iter()
            .map(|item| {
                let reused = previous
                    .iter_mut()
                    .find(|slot| slot.as_ref().is_some_and(|st| st.app_id == item.app_id))
                    .and_then(Option::take)
                    .or_else(|| {
                        returning
                            .iter_mut()
                            .find(|g| g.as_ref().is_some_and(|g| g.state.app_id == item.app_id))
                            .and_then(Option::take)
                            .map(|g| {
                                let mut st = g.state;
                                st.appear.set_target(1.0);
                                st
                            })
                    });
                let mut st = reused.unwrap_or_else(|| {
                    let mut st = ItemSpringState::settled(item);
                    if animate {
                        st.appear = Spring1D::new(0.0);
                        st.appear_delay = APPEAR_DELAY;
                    }
                    st
                });
                st.pinned = item.pinned;
                st.running = item.is_running();
                st
            })
            .collect();
        // Earlier leavers that did not come back keep leaving where they were.
        self.leaving.extend(returning.into_iter().flatten());
    }
}

impl DockRenderScene {
    /// Moves everything drawn down by `dy` canvas pixels: the Dock sliding off its edge when it
    /// hides. The tooltip goes (nothing is hovered on a Dock that leaves).
    pub fn shift_down(&mut self, dy: f32) {
        if dy == 0.0 {
            return;
        }
        self.pill_rect.y += dy;
        if let Some(blob) = &mut self.hover_blob {
            blob.center_y += dy;
        }
        if let Some((_, y0, y1)) = &mut self.separator {
            *y0 += dy;
            *y1 += dy;
        }
        for slot in &mut self.icons {
            slot.rect.y += dy;
            slot.dot_center.1 += dy;
        }
        self.tooltip = None;
    }

    /// Everything the Dock draws, in canvas pixels: its glass, every icon (a magnified or a
    /// bouncing one rises above the glass) and the tooltip. A window animation's screen copy
    /// leaves all of it out: a part left in shows a stale Dock around the real one.
    pub fn drawn_bounds(&self) -> RectF {
        let rects = std::iter::once(self.pill_rect)
            .chain(self.icons.iter().map(|slot| slot.rect))
            .chain(self.tooltip.as_ref().map(|tip| tip.rect))
            .filter(|rect| rect.width > 0.0 && rect.height > 0.0);
        rects
            .reduce(|a, b| {
                let (x, y) = (a.x.min(b.x), a.y.min(b.y));
                RectF::new(
                    x,
                    y,
                    a.right().max(b.right()) - x,
                    a.bottom().max(b.bottom()) - y,
                )
            })
            .unwrap_or_default()
    }

    /// How far `shift_down` must move the Dock for all of it to be out of its canvas.
    pub fn slide_travel(&self) -> f32 {
        let top = self
            .icons
            .iter()
            .map(|slot| slot.rect.y)
            .fold(self.pill_rect.y, f32::min);
        (self.canvas_height as f32 - top).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::{DockConfig, DockModel};

    #[test]
    fn a_sliding_dock_moves_as_one_piece_and_leaves_its_canvas_whole() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        model.sync_windows(&[], 0);
        let theme = DockTheme::light();
        let mut ui = DockUiState::new();
        let canvas = DockUiState::required_canvas_size(model.items().len(), true, &theme, 1920);
        for _ in 0..90 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, canvas);
        }
        let rest = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, canvas);
        let travel = rest.slide_travel();
        assert!(travel > rest.pill_rect.height, "past the whole pill: {travel}");

        let mut gone = rest.clone();
        gone.shift_down(travel);
        assert!(gone.pill_rect.y >= canvas.1 as f32);
        assert!(gone.icons.iter().all(|slot| slot.rect.y >= canvas.1 as f32));
        // Everything keeps its place relative to the pill.
        let moved = |from: f32, to: f32| (to - from - travel).abs() < 1e-3;
        for (a, b) in rest.icons.iter().zip(&gone.icons) {
            assert!(moved(a.rect.y, b.rect.y) && moved(a.dot_center.1, b.dot_center.1));
            assert_eq!((a.rect.x, a.rect.width), (b.rect.x, b.rect.width));
        }
        if let (Some((x0, a0, a1)), Some((x1, b0, b1))) = (rest.separator, gone.separator) {
            assert!(x0 == x1 && moved(a0, b0) && moved(a1, b1));
        }
        let mut still = rest.clone();
        still.shift_down(0.0);
        assert_eq!(still, rest, "at rest nothing moves");
    }

    #[test]
    fn what_the_dock_draws_takes_in_icons_that_rise_above_its_glass() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        model.sync_windows(&[], 0);
        let theme = DockTheme::light();
        let mut ui = DockUiState::new();
        let canvas = DockUiState::required_canvas_size(model.items().len(), true, &theme, 1920);
        let settle = |ui: &mut DockUiState, frames: usize| {
            for _ in 0..frames {
                ui.step(
                    1.0 / 60.0,
                    model.items(),
                    model.pinned_count(),
                    model.has_separator(),
                    &theme,
                    canvas,
                );
            }
            ui.build_scene(
                model.items(),
                model.pinned_count(),
                model.has_separator(),
                &theme,
                canvas,
            )
        };
        let covers = |bounds: RectF, rect: RectF| {
            bounds.x <= rect.x + 1e-3
                && bounds.y <= rect.y + 1e-3
                && bounds.right() >= rect.right() - 1e-3
                && bounds.bottom() >= rect.bottom() - 1e-3
        };
        let rest = settle(&mut ui, 90);
        let bounds = rest.drawn_bounds();
        assert!(covers(bounds, rest.pill_rect));
        assert!(rest.icons.iter().all(|slot| covers(bounds, slot.rect)));

        // Under the pointer the icons grow out of the top of the glass.
        let icon = rest.icons[1].rect;
        ui.set_hover(Some((icon.center_x(), icon.center_y())));
        let hovered = settle(&mut ui, 90);
        let bounds = hovered.drawn_bounds();
        assert!(
            hovered
                .icons
                .iter()
                .any(|slot| slot.rect.y < hovered.pill_rect.y),
            "a magnified icon rises above the glass"
        );
        assert!(bounds.y < hovered.pill_rect.y);
        assert!(hovered.icons.iter().all(|slot| covers(bounds, slot.rect)));
        if let Some(tip) = &hovered.tooltip {
            assert!(covers(bounds, tip.rect));
        }

        // A launching icon bounces above it too.
        ui.set_hover(None);
        settle(&mut ui, 90);
        ui.start_launch_bounce(1);
        let bouncing = settle(&mut ui, 12);
        assert!(bouncing.icons[1].rect.y < bouncing.pill_rect.y);
        assert!(covers(bouncing.drawn_bounds(), bouncing.icons[1].rect));

        assert_eq!(
            DockRenderScene::default().drawn_bounds(),
            RectF::default(),
            "nothing laid out, nothing drawn"
        );
    }

    #[test]
    fn the_dock_reaches_down_to_the_edge_of_the_screen() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        model.sync_windows(&[], 0);
        let theme = DockTheme::light();
        let mut ui = DockUiState::new();
        let canvas = DockUiState::required_canvas_size(model.items().len(), true, &theme, 1920);
        for _ in 0..90 {
            ui.step(
                1.0 / 60.0,
                model.items(),
                model.pinned_count(),
                model.has_separator(),
                &theme,
                canvas,
            );
        }
        let scene = ui.build_scene(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            canvas,
        );
        let edge = scene.canvas_height as f32 - 0.5;
        assert!(
            edge > scene.pill_rect.bottom() + 1.0,
            "room below the glass"
        );
        let icon = &scene.icons[1];
        assert_eq!(
            DockUiState::hit_test(&scene, icon.rect.center_x(), edge),
            HitResult::Item(icon.item_index),
            "the pointer against the edge under an icon is on that icon"
        );
        let pill = scene.pill_rect;
        assert_eq!(
            DockUiState::hit_test(&scene, pill.x + 1.0, edge),
            HitResult::PillBackground,
            "and under the glass's end, on the Dock"
        );
        assert_eq!(
            DockUiState::hit_test(&scene, pill.x - 20.0, edge),
            HitResult::None,
            "beside the Dock the edge is not the Dock"
        );
    }

    #[test]
    fn a_dock_sliding_in_takes_a_click_where_an_icon_is_drawn_and_where_it_will_rest() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        model.sync_windows(&[], 0);
        let theme = DockTheme::light();
        let mut ui = DockUiState::new();
        let canvas = DockUiState::required_canvas_size(model.items().len(), true, &theme, 1920);
        for _ in 0..90 {
            ui.step(
                1.0 / 60.0,
                model.items(),
                model.pinned_count(),
                model.has_separator(),
                &theme,
                canvas,
            );
        }
        let rest = ui.build_scene(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            canvas,
        );
        let icon = rest.icons[0].rect;
        let (x, y) = (icon.center_x(), icon.y + 4.0);

        // A quarter of the way still to go: the icon is drawn lower than where it rests.
        let below = rest.slide_travel() * 0.25;
        let mut sliding = rest.clone();
        sliding.shift_down(below);
        assert_eq!(
            DockUiState::hit_test(&sliding, x, y),
            HitResult::None,
            "the top of its place is still empty"
        );
        let first = HitResult::Item(rest.icons[0].item_index);
        assert_eq!(DockUiState::hit_test_arriving(&sliding, x, y, below), first);
        // Where it is drawn now counts as well.
        let drawn = sliding.icons[0].rect;
        assert_eq!(
            DockUiState::hit_test_arriving(&sliding, drawn.center_x(), drawn.center_y(), below),
            first
        );
        // In place, or sliding away, only what is drawn counts.
        assert_eq!(
            DockUiState::hit_test_arriving(&sliding, x, y, 0.0),
            HitResult::None
        );
        assert_eq!(
            DockUiState::hit_test_arriving(&rest, x, y, 0.0),
            DockUiState::hit_test(&rest, x, y)
        );
    }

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

    fn notes_window() -> shell_core::WindowInfo {
        shell_core::WindowInfo {
            id: shell_core::WindowId(4242),
            title: "Notes".into(),
            exe_path: r"C:\Apps\notes.exe".into(),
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
        }
    }

    fn scene(ui: &DockUiState, model: &DockModel, theme: &DockTheme, size: (u32, u32)) -> DockRenderScene {
        ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), theme, size)
    }

    #[test]
    fn pressing_shrinks_the_icon_and_release_grows_it_back() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), model.has_separator(), &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 120);
        let rest = scene(&ui, &model, &theme, size);

        // Held down: the icon shrinks around its centre within a few frames, then holds still.
        ui.set_pressed(Some(1));
        assert!(ui.is_animating());
        settle(&mut ui, &model, &theme, size, 30);
        let held = scene(&ui, &model, &theme, size);
        let (a, b) = (held.icons[1].rect, rest.icons[1].rect);
        assert!((a.width - b.width * (1.0 - PRESS_SHRINK)).abs() < 0.01);
        assert!((a.center_x() - b.center_x()).abs() < 0.01 && (a.center_y() - b.center_y()).abs() < 0.01);
        assert_eq!(held.icons[0].rect, rest.icons[0].rect, "only the pressed icon changes");
        assert!(!ui.is_animating(), "holding the button costs nothing");
        // A release near the edge of the full icon still lands on it.
        let edge = (b.x + 1.0, b.center_y());
        assert_eq!(DockUiState::hit_test(&held, edge.0, edge.1), HitResult::Item(1));

        // Released: it grows back to full size and the Dock goes idle again.
        ui.set_pressed(None);
        assert!(ui.is_animating());
        settle(&mut ui, &model, &theme, size, 30);
        assert_eq!(scene(&ui, &model, &theme, size).icons[1].rect, b);
        assert!(!ui.is_animating());
    }

    #[test]
    fn launching_bounces_rigidly_until_the_app_is_up() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), model.has_separator(), &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 120);
        let rest = scene(&ui, &model, &theme, size);
        let r0 = rest.icons[1].rect;

        ui.start_launch_bounce(1);
        let mut peak = 0.0f32;
        let mut landings = 0;
        let mut was_up = false;
        // Three seconds of an app that has not shown a window yet.
        for _ in 0..360 {
            ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            let now = scene(&ui, &model, &theme, size);
            let r = now.icons[1].rect;
            // Rigid: same size, straight up, neighbours and the dot never move.
            assert!((r.width - r0.width).abs() < 1e-3 && (r.height - r0.height).abs() < 1e-3);
            assert!((r.center_x() - r0.center_x()).abs() < 1e-3);
            assert!(r.y <= r0.y + 1e-3, "never sinks into the shelf");
            assert_eq!(now.icons[1].dot_center.1, rest.icons[1].dot_center.1);
            assert_eq!(now.icons[0].rect, rest.icons[0].rect);
            let up = r0.y - r.y;
            peak = peak.max(up);
            if was_up && up < 2.0 {
                landings += 1;
            }
            was_up = up > 2.0;
        }
        assert!(ui.is_animating(), "keeps bouncing while the app starts");
        assert!(landings >= 4, "bounces repeatedly: {landings}");
        let h = theme.base_icon_size * BOUNCE_HEIGHT;
        assert!((peak - h).abs() < 1.0, "jumps half an icon: {peak}");

        // Gives up on a launch that never shows a window.
        settle(&mut ui, &model, &theme, size, 120 * 9);
        assert!(!ui.is_animating(), "stops after the time limit");
        assert_eq!(scene(&ui, &model, &theme, size).icons[1].rect, r0, "lands back on the shelf");
    }

    #[test]
    fn a_bouncing_app_stops_when_it_lands_once_its_window_is_up() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len() + 1, true, &theme, 1920);
        let mut ui = DockUiState::new();
        model.sync_windows(&[notes_window()], 0);
        settle(&mut ui, &model, &theme, size, 120);
        let last = model.items().len() - 1;
        let r0 = scene(&ui, &model, &theme, size).icons[last].rect;

        // The app is already running, so it finishes the bounce it started and stops.
        ui.start_launch_bounce(last);
        settle(&mut ui, &model, &theme, size, 40);
        assert!(scene(&ui, &model, &theme, size).icons[last].rect.y < r0.y - 5.0, "in the air");
        settle(&mut ui, &model, &theme, size, 60);
        assert!(!ui.is_animating(), "one bounce, then still");
        assert_eq!(scene(&ui, &model, &theme, size).icons[last].rect, r0);
    }

    #[test]
    fn a_newly_opened_app_glides_into_the_row_at_a_readable_size() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len() + 1, model.has_separator(), &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 120);
        let before = scene(&ui, &model, &theme, size);

        model.sync_windows(&[notes_window()], 0);
        let count = model.items().len();
        assert_eq!(count, before.icons.len() + 1);

        let mut widths = Vec::new();
        let mut first_visible = None;
        for frame in 0..300 {
            ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            let now = scene(&ui, &model, &theme, size);
            widths.push(now.pill_rect.width);
            let icon = now.icons[count - 1].rect;
            if first_visible.is_none() && icon.height > 0.0 {
                first_visible = Some((frame, icon.height));
            }
        }
        // Waits for the app's own window to appear, then shows up already readable.
        let (frame, height) = first_visible.expect("the icon appears");
        assert!(frame >= 12, "starts after the window burst: frame {frame}");
        assert!(height >= theme.base_icon_size * 0.45, "never a speck: {height}");
        // The pill widens smoothly: no jump, no lurch past its final width.
        let last = *widths.last().unwrap();
        assert!((widths[0] - before.pill_rect.width).abs() < 0.5);
        for pair in widths.windows(2) {
            assert!(pair[1] - pair[0] < 6.0, "no jump between frames");
        }
        let peak = widths.iter().copied().fold(0.0f32, f32::max);
        assert!(peak - last < 2.0, "only a hint of settle: {peak} vs {last}");
        assert!(!ui.is_animating());
        let after = scene(&ui, &model, &theme, size);
        assert!((after.icons[count - 1].rect.height - theme.base_icon_size).abs() < 0.5, "full size");
    }

    #[test]
    fn a_closed_app_shrinks_out_and_the_pill_closes_around_it() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len() + 1, true, &theme, 1920);
        let mut ui = DockUiState::new();
        model.sync_windows(&[notes_window()], 0);
        settle(&mut ui, &model, &theme, size, 120);
        let open = scene(&ui, &model, &theme, size);
        let gone_x = open.icons.last().unwrap().rect.center_x();

        model.sync_windows(&[], 0);
        ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
        let first = scene(&ui, &model, &theme, size);
        let ghost = first.icons.iter().find(|s| s.is_leaving()).expect("still drawn while leaving");
        assert_eq!(ghost.leaving.as_deref(), Some("notes-test-app"));
        assert!((ghost.rect.center_x() - gone_x).abs() < 2.0, "leaves from where it was");
        assert_eq!(
            DockUiState::hit_test(&first, ghost.rect.center_x(), ghost.rect.center_y()),
            HitResult::PillBackground,
            "a leaving icon takes no clicks"
        );

        let mut widths = vec![first.pill_rect.width];
        for _ in 0..300 {
            ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            widths.push(scene(&ui, &model, &theme, size).pill_rect.width);
        }
        for pair in widths.windows(2) {
            assert!(pair[0] - pair[1] < 6.0, "closes smoothly");
        }
        let end = scene(&ui, &model, &theme, size);
        assert!(end.icons.iter().all(|s| !s.is_leaving()), "gone at the end");
        assert!(end.separator.is_none(), "the separator closed with it");
        assert!(!ui.is_animating());
    }
}

#[cfg(test)]
mod motion_dump {
    use super::*;
    use shell_core::{DockConfig, DockModel};

    /// `cargo test -p shell-ui motion_dump -- --ignored --nocapture` prints a launching
    /// icon's rect every 1/60 s, for eyeballing the bounce as a filmstrip.
    #[test]
    #[ignore]
    fn print_launch_bounce_frames() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), model.has_separator(), &theme, 1920);
        let mut ui = DockUiState::new();
        for _ in 0..120 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
        }
        ui.start_launch_bounce(1);
        for _ in 0..90 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            let r = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size).icons[1].rect;
            println!("FRAME {:.2} {:.2} {:.2} {:.2}", r.x, r.y, r.width, r.height);
        }
    }
}

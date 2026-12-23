use std::f32::consts::FRAC_PI_2;

use shell_core::{
    DockItem, DockModel, DockPosition, DockTheme, DockUtilityItem, DockUtilityKind, WindowId,
};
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
    /// Hit a right-hand utility slot (index into `DockModel::utilities()`).
    Utility(usize),
}

/// Computed screen-ready geometry for a single Dock icon slot.
#[derive(Debug, Clone, PartialEq)]
pub struct IconSlotLayout {
    pub item_index: usize,
    /// `Some(u)` for right-hand utility slots (Trash, and future Stacks); `item_index` is `usize::MAX`.
    pub utility_index: Option<usize>,
    pub rect: RectF,
    pub scale: f32,
    pub is_running: bool,
    pub is_focused: bool,
    pub needs_attention: bool,
    pub dot_center: (f32, f32),
    /// `Some(app_id)` for an app that just closed and is shrinking out of the row; its
    /// `item_index` is `usize::MAX` and it never takes clicks.
    pub leaving: Option<String>,
    /// How far a press has pulled each edge of `rect` in; clicks still use the full icon.
    pub press_inset: f32,
    /// Per-icon opacity multiplier in `0.0..=1.0` (fades softly when tearing a pinned icon off).
    pub opacity: f32,
    /// `true` while this icon is lifted and being dragged by the pointer.
    pub is_dragged: bool,
    /// `0.0..=1.0` spring intensity while files (or a torn-off pin) hover over this drop target.
    pub drop_highlight: f32,
}

/// Outcome committed when the user finishes dragging a Dock icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockDragOutcome {
    /// Drag was cancelled or dropped back onto its original slot.
    Cancelled,
    /// A pinned item moved to `to` within the pinned section.
    MovePinned { app_id: String, to: usize },
    /// An unpinned running item was dragged into the pinned section at `to`.
    PinAt { app_id: String, to: usize },
    /// An unpinned running item moved to `to` (item index) within the unpinned section.
    MoveUnpinned { app_id: String, to: usize },
    /// A pinned item was dragged off the Dock and released to unpin it.
    Unpin { app_id: String },
    /// A pinned Stack was reordered to `to` within the Stacks section.
    MoveStack { stack_id: String, to: usize },
    /// A pinned Stack was dragged off the Dock or onto Trash to unpin it (folder is not deleted).
    UnpinStack { stack_id: String },
}

impl IconSlotLayout {
    pub fn is_leaving(&self) -> bool {
        self.leaving.is_some()
    }

    pub fn is_utility(&self) -> bool {
        self.utility_index.is_some()
    }

    /// Top-right attention badge `(center, radius)` in Dock canvas pixels when `needs_attention`.
    pub fn attention_badge(&self) -> Option<([f32; 2], f32)> {
        if !self.needs_attention || self.is_dragged || self.is_utility() || self.is_leaving() {
            return None;
        }
        let r = (self.rect.width * 0.135).clamp(4.5, 9.5);
        let cx = self.rect.right() - r * 0.65;
        let cy = self.rect.y + r * 0.65;
        Some(([cx, cy], r))
    }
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
    pub position: DockPosition,
    pub pill_rect: RectF,
    pub pill_corner_radius: f32,
    pub hover_blob: Option<HoverBlobLayout>,
    /// Separator line bounds (`[x, y, w, h]`): vertical (`w = 3`) on Bottom Dock, horizontal
    /// (`h = 3`) on Left/Right Docks.
    pub separators: Vec<RectF>,
    pub icons: Vec<IconSlotLayout>,
    pub hovered_index: Option<usize>,
}

#[inline]
fn horiz_canvas(position: DockPosition, canvas_size: (u32, u32)) -> (u32, u32) {
    if position.is_vertical() {
        (canvas_size.1, canvas_size.0)
    } else {
        canvas_size
    }
}

#[inline]
fn to_horiz_point(position: DockPosition, canvas_size: (u32, u32), pt: (f32, f32)) -> (f32, f32) {
    match position {
        DockPosition::Bottom => pt,
        DockPosition::Left => (pt.1, canvas_size.0 as f32 - pt.0),
        DockPosition::Right => (pt.1, pt.0),
    }
}

#[inline]
fn from_horiz_point(position: DockPosition, canvas_size: (u32, u32), pt: (f32, f32)) -> (f32, f32) {
    match position {
        DockPosition::Bottom => pt,
        DockPosition::Left => (canvas_size.0 as f32 - pt.1, pt.0),
        DockPosition::Right => (pt.1, pt.0),
    }
}

#[inline]
/// The line in the middle of the gap `room` wide between two parts of the Dock: a whole pixel wide
/// and 0.74 of the glass long, as on macOS Tahoe and 27. It grows as its gap opens.
fn parting_line(theme: &DockTheme, middle: f32, room: f32, top: f32, bottom: f32) -> RectF {
    let open = (room / theme.separator_width.max(1.0)).clamp(0.0, 1.0);
    let length = ((bottom - top) * 0.74 * open).round().max(1.0);
    let y = ((top + bottom - length) * 0.5).round();
    RectF::new((middle - 0.5).round(), y, 1.0, length)
}

fn from_horiz_rect(position: DockPosition, canvas_size: (u32, u32), r: RectF) -> RectF {
    match position {
        DockPosition::Bottom => r,
        DockPosition::Left => RectF::new(canvas_size.0 as f32 - r.bottom(), r.x, r.height, r.width),
        DockPosition::Right => RectF::new(r.y, r.x, r.height, r.width),
    }
}

/// How far off the glass's edge the icons stand: they rest on it as on a shelf.
pub(crate) const DOCK_SHELF_INSET: f32 = 10.5;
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
    /// Horizontal/vertical glide offsets used during drag neighbor-parting and drop landing.
    offset_x: Spring1D,
    offset_y: Spring1D,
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
    /// Seconds into the current bounce (launch or attention hop).
    bounce: Option<f32>,
    /// `None` = launch bounce (runs until app window opens); `Some(n)` = finite attention hops.
    bounce_hops_left: Option<u8>,
}

impl ItemSpringState {
    fn settled(item: &DockItem) -> Self {
        Self {
            app_id: item.app_id.clone(),
            pinned: item.pinned,
            scale: Spring1D::new(1.0),
            lift_y: Spring1D::new(0.0),
            offset_x: Spring1D::new(0.0),
            offset_y: Spring1D::new(0.0),
            appear: Spring1D::new(1.0),
            appear_delay: 0.0,
            running: item.is_running(),
            pressed: false,
            press: 0.0,
            bounce: None,
            bounce_hops_left: None,
        }
    }

    fn moving(&self) -> bool {
        !self.scale.is_settled()
            || !self.lift_y.is_settled()
            || !self.offset_x.is_settled()
            || !self.offset_y.is_settled()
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
        self.offset_x.step(dt, DRAG_SLIDE_SPRING);
        self.offset_y.step(dt, DRAG_SLIDE_SPRING);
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
            if let Some(hops) = self.bounce_hops_left {
                if landed {
                    let remaining = hops.saturating_sub(1);
                    if remaining == 0 {
                        self.bounce = None;
                        self.bounce_hops_left = None;
                    } else {
                        self.bounce_hops_left = Some(remaining);
                        self.bounce = Some(next);
                    }
                } else {
                    self.bounce = Some(next);
                }
            } else {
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragTarget {
    /// Previewing insertion at index `0..=pinned_after_remove` inside the pinned section.
    Pinned(usize),
    /// Previewing insertion at offset `0..=unpinned_after_remove` inside the unpinned section.
    Unpinned(usize),
    /// Pulled far enough off the Dock to unpin (only valid when `origin_pinned == true`).
    Remove,
}

#[derive(Debug, Clone)]
struct DragState {
    app_id: String,
    origin_pinned: bool,
    pointer: (f32, f32),
    grab_offset: (f32, f32),
    target: DragTarget,
    scale: Spring1D,
    opacity: Spring1D,
}

impl DragState {
    fn moving(&self) -> bool {
        !self.scale.is_settled() || !self.opacity.is_settled()
    }

    fn advance(&mut self, dt: f32) {
        self.scale.step(dt, DRAG_ICON_SPRING);
        self.opacity.step(dt, DRAG_ICON_SPRING);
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

/// A minimized window's picture showing in its tile once the genie has landed: a soft fade
/// and settle, critically damped (no overshoot of the opacity), about a fifth of a second.
const REVEAL_SPRING: SpringParams = SpringParams {
    stiffness: 300.0,
    damping: 35.0,
};
/// How small a picture starts as it shows in its tile, of the tile.
const REVEAL_FROM_SCALE: f32 = 0.9;

const PILL_SPRING: SpringParams = SpringParams {
    stiffness: 520.0,
    damping: 30.0,
};

/// Minimum pointer travel (canvas pixels) before a press turns into an icon drag.
pub const DRAG_THRESHOLD_PX: f32 = 6.0;
/// Subtle lift scale applied to an icon while dragged over the Dock.
const DRAG_LIFT_SCALE: f32 = 1.12;
/// Subtle shrink and fade applied when a pinned icon is pulled off the Dock to unpin it.
const DRAG_REMOVE_SCALE: f32 = 0.86;
const DRAG_REMOVE_OPACITY: f32 = 0.52;

/// Neighbor parting and drop landing: viscous liquid glide (ζ ≈ 0.86) with no rubbery bounce.
const DRAG_SLIDE_SPRING: SpringParams = SpringParams {
    stiffness: 460.0,
    damping: 37.0,
};

const DRAG_ICON_SPRING: SpringParams = SpringParams {
    stiffness: 520.0,
    damping: 38.0,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackDragTarget {
    /// Previewing insertion at index `0..stack_count` within the Stacks section.
    Slot(usize),
    /// Pulled far enough off the Dock (or onto Trash) to unpin this Stack.
    Remove,
}

#[derive(Debug, Clone)]
struct StackDragState {
    stack_id: String,
    pointer: (f32, f32),
    grab_offset: (f32, f32),
    target: StackDragTarget,
    scale: Spring1D,
    opacity: Spring1D,
}

impl StackDragState {
    fn moving(&self) -> bool {
        !self.scale.is_settled() || !self.opacity.is_settled()
    }

    fn advance(&mut self, dt: f32) {
        self.scale.step(dt, DRAG_ICON_SPRING);
        self.opacity.step(dt, DRAG_ICON_SPRING);
    }
}

#[derive(Debug, Clone)]
struct UtilitySpringState {
    id: String,
    display_name: String,
    is_trash: bool,
    /// A pinned folder Stack: the only utility that can be dragged.
    is_stack: bool,
    scale: Spring1D,
    lift_y: Spring1D,
    offset_x: Spring1D,
    offset_y: Spring1D,
    appear: Spring1D,
    /// How far its picture shows (a minimized window's tile, while the window is still
    /// going in, is held at `0`).
    reveal: Spring1D,
    pressed: bool,
    press: f32,
    drop_highlight: Spring1D,
}

impl UtilitySpringState {
    fn settled(item: &DockUtilityItem) -> Self {
        Self {
            id: item.id.clone(),
            display_name: item.display_name.clone(),
            is_trash: matches!(item.kind, DockUtilityKind::Trash { .. }),
            is_stack: matches!(item.kind, DockUtilityKind::Stack(_)),
            scale: Spring1D::new(1.0),
            lift_y: Spring1D::new(0.0),
            offset_x: Spring1D::new(0.0),
            offset_y: Spring1D::new(0.0),
            appear: Spring1D::new(1.0),
            reveal: Spring1D::new(1.0),
            pressed: false,
            press: 0.0,
            drop_highlight: Spring1D::new(0.0),
        }
    }

    fn moving(&self) -> bool {
        !self.scale.is_settled()
            || !self.lift_y.is_settled()
            || !self.offset_x.is_settled()
            || !self.offset_y.is_settled()
            || !self.appear.is_settled()
            || !self.reveal.is_settled()
            || !self.drop_highlight.is_settled()
            || (self.pressed && self.press < 1.0)
            || (!self.pressed && self.press > 0.0)
    }

    fn advance(&mut self, dt: f32) {
        self.scale.step(dt, SCALE_SPRING);
        self.lift_y.step(dt, SCALE_SPRING);
        self.offset_x.step(dt, DRAG_SLIDE_SPRING);
        self.offset_y.step(dt, DRAG_SLIDE_SPRING);
        self.appear.step(dt, APPEAR_SPRING);
        self.reveal.step(dt, REVEAL_SPRING);
        self.drop_highlight.step(dt, DRAG_ICON_SPRING);
        if self.pressed {
            self.press = (self.press + dt / PRESS_IN).min(1.0);
        } else if self.press > 0.0 {
            self.press = (self.press - dt / PRESS_OUT).max(0.0);
        }
    }
}

/// A utility that went away (a restored window's tile, an unpinned Stack), shrinking out of
/// the row next to the utility it used to follow.
#[derive(Debug, Clone)]
struct LeavingUtility {
    state: UtilitySpringState,
    /// Id of the nearest earlier utility still in the Dock (`None`: first).
    after: Option<String>,
}

/// Subtle swell scale applied to a utility drop target (e.g. Trash) while files hover over it.
const DROP_HOVER_SCALE: f32 = 1.18;

/// Stateful Dock UI animator and layout solver with zero steady-state idle CPU cost.
#[derive(Debug, Clone)]
pub struct DockUiState {
    position: DockPosition,
    springs: Vec<ItemSpringState>,
    utilities: Vec<UtilitySpringState>,
    leaving: Vec<LeavingItem>,
    leaving_utilities: Vec<LeavingUtility>,
    pill_width: Spring1D,
    hover_pos: Option<(f32, f32)>,
    hovered_index: Option<usize>,
    initialized_width: bool,
    drag: Option<DragState>,
    stack_drag: Option<StackDragState>,
    drag_sep_scale: Spring1D,
    sep_offset_x: Spring1D,
    drop_hover_utility: Option<usize>,
    /// Captured `(app_id, drawn_cx, drawn_cy, drawn_scale)` right before a drag ends so every
    /// icon lands/glides from its exact visual position with zero single-frame jump.
    pending_glide: Vec<(String, f32, f32, f32)>,
    pending_util_glide: Vec<(String, f32, f32, f32)>,
    pending_sep_x: Option<f32>,
    /// Prevents a torn-off unpinned icon from spawning a leaving ghost inside the closed row.
    suppress_leaving_app: Option<String>,
    reduced_motion: bool,
}

impl Default for DockUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl DockUiState {
    pub fn new() -> Self {
        Self {
            position: DockPosition::Bottom,
            springs: Vec::new(),
            utilities: Vec::new(),
            leaving: Vec::new(),
            leaving_utilities: Vec::new(),
            pill_width: Spring1D::new(200.0),
            hover_pos: None,
            hovered_index: None,
            initialized_width: false,
            drag: None,
            stack_drag: None,
            drag_sep_scale: Spring1D::new(1.0),
            sep_offset_x: Spring1D::new(0.0),
            drop_hover_utility: None,
            pending_glide: Vec::new(),
            pending_util_glide: Vec::new(),
            pending_sep_x: None,
            suppress_leaving_app: None,
            reduced_motion: false,
        }
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.snap_springs_to_targets();
        }
    }

    fn snap_springs_to_targets(&mut self) {
        let snap = |sp: &mut Spring1D| {
            sp.value = sp.target;
            sp.velocity = 0.0;
        };
        for st in &mut self.springs {
            snap(&mut st.scale);
            snap(&mut st.lift_y);
            snap(&mut st.offset_x);
            snap(&mut st.offset_y);
            snap(&mut st.appear);
            st.appear_delay = 0.0;
            st.bounce = None;
            st.bounce_hops_left = None;
            st.press = if st.pressed { 1.0 } else { 0.0 };
        }
        self.leaving.clear();
        for st in &mut self.utilities {
            snap(&mut st.scale);
            snap(&mut st.lift_y);
            snap(&mut st.offset_x);
            snap(&mut st.offset_y);
            snap(&mut st.appear);
            snap(&mut st.drop_highlight);
            st.press = if st.pressed { 1.0 } else { 0.0 };
        }
        self.leaving_utilities.clear();
        snap(&mut self.drag_sep_scale);
        snap(&mut self.sep_offset_x);
        snap(&mut self.pill_width);
    }

    pub const fn position(&self) -> DockPosition {
        self.position
    }

    /// Switches which screen edge the Dock sits on (`Left`, `Bottom`, `Right`).
    pub fn set_position(&mut self, position: DockPosition) {
        if self.position != position {
            self.position = position;
            self.hover_pos = None;
            self.hovered_index = None;
            self.drag = None;
            self.stack_drag = None;
            self.initialized_width = false;
        }
    }

    /// Calculates the physical canvas dimensions needed for the Dock at `position`, where
    /// `max_extent` is the maximum screen width (Bottom) or maximum screen height (Left/Right).
    pub fn required_canvas_size_for_position(
        item_count: usize,
        utility_count: usize,
        separator_count: usize,
        theme: &DockTheme,
        max_extent: u32,
        position: DockPosition,
    ) -> (u32, u32) {
        let (length, thickness) = Self::required_canvas_size_with_utilities(
            item_count,
            utility_count,
            separator_count,
            theme,
            max_extent,
        );
        if position.is_vertical() {
            (thickness, length)
        } else {
            (length, thickness)
        }
    }

    /// Calculates the physical canvas dimensions needed for the Dock layered window.
    pub fn required_canvas_size(
        item_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        max_width: u32,
    ) -> (u32, u32) {
        Self::required_canvas_size_with_utilities(
            item_count,
            0,
            usize::from(has_separator),
            theme,
            max_width,
        )
    }

    /// Calculates the physical canvas dimensions needed for the Dock including right-hand utilities
    /// and multiple separators (app separator + utility separator).
    pub fn required_canvas_size_with_utilities(
        item_count: usize,
        utility_count: usize,
        separator_count: usize,
        theme: &DockTheme,
        max_width: u32,
    ) -> (u32, u32) {
        let count = (item_count + utility_count).max(1) as f32;
        let sep_w = separator_count as f32 * theme.separator_width;
        let rest_w = count * theme.base_icon_size
            + (count - 1.0).max(0.0) * theme.icon_gap
            + sep_w
            + theme.pill_padding_x * 2.0;

        // Reserve generous horizontal room for smooth wide liquid magnification wave + shadow.
        let mag_extra = (theme.max_magnification - 1.0) * theme.base_icon_size * 3.1;
        let desired_w = (rest_w + mag_extra + (DOCK_SHADOW_PAD_X * 2) as f32).ceil() as u32;
        let canvas_w = desired_w.clamp(240, max_width.max(240));

        // Vertical room: bottom shadow + pill + magnified rise + elastic overshoot + bounce.
        let pill_h = theme.base_icon_size + theme.pill_padding_y * 2.0 + 8.0;
        let rise_h = (theme.max_magnification - 1.0) * theme.base_icon_size * 1.65;
        let bounce = 64.0;
        let below = DOCK_SHADOW_PAD_BOTTOM as f32 + theme.raised().max(0.0);
        let canvas_h = (below + pill_h + rise_h + bounce)
            .ceil() as u32;

        (canvas_w, canvas_h.max(176))
    }

    /// Holds the picture of utility `id` unseen (a minimized window's tile, its window still
    /// on its way in): its slot opens, empty. Returns whether there is such a utility.
    pub fn hold_utility_unseen(&mut self, id: &str) -> bool {
        let Some(st) = self.utilities.iter_mut().find(|st| st.id == id) else {
            return false;
        };
        if st.reveal.value != 0.0 || st.reveal.target != 0.0 {
            st.reveal = Spring1D::new(0.0);
        }
        true
    }

    /// Shows the picture of utility `id`, fading and settling in (the window has landed in its
    /// tile). Returns whether it starts to show now.
    pub fn reveal_utility(&mut self, id: &str) -> bool {
        match self.utilities.iter_mut().find(|st| st.id == id) {
            Some(st) if st.reveal.target != 1.0 => {
                st.reveal.set_target(1.0);
                true
            }
            _ => false,
        }
    }

    /// Synchronizes right-hand utility slots (Stacks, minimized windows, Trash) by stable `id`.
    /// After the first layout one that shows up grows in, and one that goes away shrinks out
    /// where it was, the glass opening and closing around them.
    pub fn set_utilities(&mut self, utilities: &[DockUtilityItem]) {
        if self.utilities.len() == utilities.len()
            && self
                .utilities
                .iter()
                .zip(utilities)
                .all(|(st, u)| st.id == u.id)
        {
            for (st, u) in self.utilities.iter_mut().zip(utilities) {
                st.display_name.clone_from(&u.display_name);
                st.is_trash = matches!(u.kind, DockUtilityKind::Trash { .. });
                st.is_stack = matches!(u.kind, DockUtilityKind::Stack(_));
            }
            return;
        }
        let animate = self.initialized_width;
        let mut old: Vec<Option<UtilitySpringState>> =
            std::mem::take(&mut self.utilities).into_iter().map(Some).collect();
        // A utility that comes back while still leaving picks up where it was.
        let mut returning: Vec<Option<LeavingUtility>> =
            std::mem::take(&mut self.leaving_utilities).into_iter().map(Some).collect();
        let kept = |id: &str| utilities.iter().any(|u| u.id == id);
        let mut last_kept: Option<String> = None;
        for slot in &mut old {
            let Some(st) = slot.as_ref() else { continue };
            if kept(&st.id) {
                last_kept = Some(st.id.clone());
            } else if let Some(mut st) = slot.take()
                && animate
            {
                st.appear.set_target(0.0);
                st.pressed = false;
                st.drop_highlight.set_target(0.0);
                returning.push(Some(LeavingUtility {
                    state: st,
                    after: last_kept.clone(),
                }));
            }
        }
        self.utilities = utilities
            .iter()
            .map(|u| {
                let reused = old
                    .iter_mut()
                    .find(|slot| slot.as_ref().is_some_and(|s| s.id == u.id))
                    .and_then(Option::take)
                    .or_else(|| {
                        returning
                            .iter_mut()
                            .find(|g| g.as_ref().is_some_and(|g| g.state.id == u.id))
                            .and_then(Option::take)
                            .map(|g| {
                                let mut st = g.state;
                                st.appear.set_target(1.0);
                                st
                            })
                    });
                let mut st = reused.unwrap_or_else(|| {
                    let mut st = UtilitySpringState::settled(u);
                    if animate {
                        st.appear = Spring1D::new(0.0);
                        st.appear.set_target(1.0);
                    }
                    st
                });
                st.display_name.clone_from(&u.display_name);
                st.is_trash = matches!(u.kind, DockUtilityKind::Trash { .. });
                st.is_stack = matches!(u.kind, DockUtilityKind::Stack(_));
                st
            })
            .collect();
        self.leaving_utilities = returning.into_iter().flatten().collect();
        if self
            .drop_hover_utility
            .is_some_and(|idx| idx >= self.utilities.len())
        {
            self.drop_hover_utility = None;
        }
    }

    /// Where `window` lands when it is minimized: the tile it has, or is about to have, or its
    /// app's icon while windows minimize into it. `None` when the Dock does not list it.
    ///
    /// It is where that comes to rest with the pointer where it is now. On the Dock, the icons
    /// near it are larger and push the others out, and one more tile moves them all: the row is
    /// laid out as it will be, not told from how it is.
    pub fn landing(
        &self,
        model: &DockModel,
        window: WindowId,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> Option<RectF> {
        let item = model.items().iter().position(|item| item.windows.contains(&window))?;
        if !model.minimize_into_app_icon() {
            return self.tile_landing(model, window, theme, canvas_size);
        }
        let settled = self.settled(model, model.utilities(), theme, canvas_size);
        let slot = settled.icons.iter().find(|slot| slot.item_index == item && !slot.is_utility());
        slot.map(|slot| slot.rect)
    }

    /// As `landing`, for the tile of any `window`, also of one the Dock does not know.
    pub fn tile_landing(
        &self,
        model: &DockModel,
        window: WindowId,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> Option<RectF> {
        let utilities = model.utilities_with_tile(window);
        let tile = utilities.iter().position(
            |u| matches!(u.kind, DockUtilityKind::Minimized { window: w, .. } if w == window),
        )?;
        let settled = self.settled(model, &utilities, theme, canvas_size);
        let slot = settled.icons.iter().find(|slot| slot.utility_index == Some(tile));
        slot.map(|slot| slot.rect)
    }

    /// The row at rest with `utilities` in it, the pointer where it is now.
    fn settled(
        &self,
        model: &DockModel,
        utilities: &[DockUtilityItem],
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> DockRenderScene {
        let (items, pinned) = (model.items(), model.pinned_count());
        let mut row = self.clone();
        row.drag = None;
        row.stack_drag = None;
        row.set_drop_hover_utility(None);
        row.set_pressed(None);
        row.set_utilities(utilities);
        row.update_targets(items, pinned, model.has_separator(), theme, canvas_size);
        row.snap_springs_to_targets();
        for tile in &mut row.utilities {
            tile.reveal = Spring1D::new(1.0);
        }
        row.build_scene(items, pinned, model.has_separator(), theme, canvas_size)
    }

    /// Marks right-hand utility `index` as held down, or releases all utility presses with `None`.
    pub fn set_pressed_utility(&mut self, index: Option<usize>) {
        if index.is_some() {
            for st in &mut self.springs {
                st.pressed = false;
            }
        }
        for (i, st) in self.utilities.iter_mut().enumerate() {
            st.pressed = Some(i) == index;
        }
    }

    /// Highlights right-hand utility `index` while external files hover over it via OLE drag-drop.
    pub fn set_drop_hover_utility(&mut self, index: Option<usize>) {
        self.drop_hover_utility = index.filter(|&i| i < self.utilities.len());
    }

    /// Updates hover cursor in canvas-local coordinates. Pass `None` when the pointer leaves.
    pub fn set_hover(&mut self, pos: Option<(f32, f32)>) {
        self.hover_pos = pos;
    }

    /// Where the pointer is, in canvas-local coordinates, while it is on the Dock.
    pub fn hover(&self) -> Option<(f32, f32)> {
        self.hover_pos
    }

    /// Whether item `index` is jumping, as its app starts or asks for attention.
    pub fn is_bouncing(&self, index: usize) -> bool {
        self.springs.get(index).is_some_and(|st| st.bounce.is_some())
    }

    /// Marks item `index` as held down (it shrinks), or releases all presses with `None`.
    pub fn set_pressed(&mut self, index: Option<usize>) {
        for (i, st) in self.springs.iter_mut().enumerate() {
            st.pressed = Some(i) == index;
        }
        for st in &mut self.utilities {
            st.pressed = false;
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
            st.bounce_hops_left = None;
        }
    }

    /// Starts a brief 2-hop attention bounce on item `index` (`HSHELL_FLASH`), settling cleanly
    /// back to 0% idle on landing so the static badge remains with zero GPU cost.
    pub fn start_attention_bounce(&mut self, index: usize) {
        if let Some(st) = self.springs.get_mut(index)
            && st.bounce.is_none()
        {
            st.bounce = Some(0.0);
            st.bounce_hops_left = Some(2);
        }
    }

    /// Returns `true` while any spring is still moving; `false` when fully settled (idle = 0% CPU).
    pub fn is_animating(&self) -> bool {
        !self.pill_width.is_settled()
            || !self.drag_sep_scale.is_settled()
            || !self.sep_offset_x.is_settled()
            || !self.leaving.is_empty()
            || !self.leaving_utilities.is_empty()
            || self.drag.as_ref().is_some_and(DragState::moving)
            || self.stack_drag.as_ref().is_some_and(StackDragState::moving)
            || self.springs.iter().any(ItemSpringState::moving)
            || self.utilities.iter().any(UtilitySpringState::moving)
    }

    /// Returns `true` while an icon or Stack is being dragged on the Dock.
    pub fn is_dragging(&self) -> bool {
        self.drag.is_some() || self.stack_drag.is_some()
    }

    /// App id of the icon currently being dragged, if any.
    pub fn dragged_app_id(&self) -> Option<&str> {
        self.drag.as_ref().map(|d| d.app_id.as_str())
    }

    /// Utility id of the Stack currently being dragged, if any.
    pub fn dragged_stack_id(&self) -> Option<&str> {
        self.stack_drag.as_ref().map(|d| d.stack_id.as_str())
    }

    /// Returns `true` when a dragged pinned icon or Stack is pulled far enough off the Dock that
    /// releasing will unpin/remove it.
    pub fn is_drag_removing(&self) -> bool {
        matches!(self.drag.as_ref().map(|d| d.target), Some(DragTarget::Remove))
            || matches!(
                self.stack_drag.as_ref().map(|d| d.target),
                Some(StackDragTarget::Remove)
            )
    }

    /// Starts dragging the icon at `index` from canvas-local `pointer`.
    ///
    /// Preserves the grab offset from the icon's current center so crossing the drag threshold
    /// never causes a visual jump.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_drag(
        &mut self,
        index: usize,
        pointer: (f32, f32),
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> bool {
        let Some(item) = items.get(index) else {
            return false;
        };
        let pointer = to_horiz_point(self.position, canvas_size, pointer);
        self.reconcile(items);
        let current =
            self.build_scene_horizontal(items, pinned_count, has_separator, theme, canvas_size);
        let slot = current
            .icons
            .iter()
            .find(|s| s.item_index == index && !s.is_leaving());
        let (grab_offset, initial_scale) = match slot {
            Some(s) => (
                (s.rect.center_x() - pointer.0, s.rect.center_y() - pointer.1),
                (s.rect.width / theme.base_icon_size.max(1.0)).max(0.5),
            ),
            None => ((0.0, 0.0), 1.0),
        };
        for st in &mut self.springs {
            st.pressed = false;
            st.press = 0.0;
        }
        self.hovered_index = None;
        let origin_pinned = index < pinned_count;
        let initial_target = if origin_pinned {
            DragTarget::Pinned(index)
        } else {
            DragTarget::Unpinned(index.saturating_sub(pinned_count))
        };
        let mut scale = Spring1D::new(initial_scale);
        scale.set_target(DRAG_LIFT_SCALE);
        self.stack_drag = None;
        self.drag = Some(DragState {
            app_id: item.app_id.clone(),
            origin_pinned,
            pointer,
            grab_offset,
            target: initial_target,
            scale,
            opacity: Spring1D::new(1.0),
        });
        self.update_targets(items, pinned_count, has_separator, theme, canvas_size);
        true
    }

    /// Starts dragging a pinned Stack utility slot at `utility_index` from canvas-local `pointer`.
    /// Returns `false` for Trash or out-of-range indices.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_utility_drag(
        &mut self,
        utility_index: usize,
        pointer: (f32, f32),
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> bool {
        let Some(util) = self.utilities.get(utility_index) else {
            return false;
        };
        if !util.is_stack {
            return false;
        }
        let stack_id = util.id.clone();
        let pointer = to_horiz_point(self.position, canvas_size, pointer);
        self.reconcile(items);
        let current =
            self.build_scene_horizontal(items, pinned_count, has_separator, theme, canvas_size);
        let slot = current
            .icons
            .iter()
            .find(|s| s.utility_index == Some(utility_index));
        let (grab_offset, initial_scale) = match slot {
            Some(s) => (
                (s.rect.center_x() - pointer.0, s.rect.center_y() - pointer.1),
                (s.rect.width / theme.base_icon_size.max(1.0)).max(0.5),
            ),
            None => ((0.0, 0.0), 1.0),
        };
        for st in &mut self.springs {
            st.pressed = false;
            st.press = 0.0;
        }
        for st in &mut self.utilities {
            st.pressed = false;
            st.press = 0.0;
        }
        self.hovered_index = None;
        let mut scale = Spring1D::new(initial_scale);
        scale.set_target(DRAG_LIFT_SCALE);
        self.drag = None;
        self.stack_drag = Some(StackDragState {
            stack_id,
            pointer,
            grab_offset,
            target: StackDragTarget::Slot(utility_index),
            scale,
            opacity: Spring1D::new(1.0),
        });
        self.update_targets(items, pinned_count, has_separator, theme, canvas_size);
        true
    }

    /// Updates the live pointer position of an active icon or Stack drag.
    pub fn update_drag(
        &mut self,
        pointer: (f32, f32),
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) {
        let pointer = to_horiz_point(self.position, canvas_size, pointer);
        if let Some(drag) = &mut self.drag {
            drag.pointer = pointer;
            self.update_targets(items, pinned_count, has_separator, theme, canvas_size);
        } else if let Some(sdrag) = &mut self.stack_drag {
            sdrag.pointer = pointer;
            self.update_targets(items, pinned_count, has_separator, theme, canvas_size);
        }
    }

    /// Ends an active drag on pointer release and returns the model mutation to commit.
    ///
    /// Captures each icon's live drawn center so the next `update_targets` (after the caller
    /// applies the returned mutation) smoothly glides the dropped icon into its slot with zero
    /// single-frame jump.
    pub fn finish_drag(
        &mut self,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> DockDragOutcome {
        if self.stack_drag.is_some() {
            self.capture_glide_snapshot(items, pinned_count, has_separator, theme, canvas_size);
            let sdrag = self.stack_drag.take().expect("checked above");
            let origin_idx = self.utilities.iter().position(|u| u.id == sdrag.stack_id);
            let outcome = match sdrag.target {
                StackDragTarget::Remove => DockDragOutcome::UnpinStack {
                    stack_id: sdrag.stack_id,
                },
                StackDragTarget::Slot(to) => {
                    if origin_idx == Some(to) {
                        DockDragOutcome::Cancelled
                    } else {
                        DockDragOutcome::MoveStack {
                            stack_id: sdrag.stack_id,
                            to,
                        }
                    }
                }
            };
            for st in &mut self.utilities {
                st.appear.set_target(1.0);
                st.drop_highlight.set_target(0.0);
            }
            if outcome == DockDragOutcome::Cancelled {
                self.update_targets(items, pinned_count, has_separator, theme, canvas_size);
            }
            return outcome;
        }
        if self.drag.is_none() {
            return DockDragOutcome::Cancelled;
        }
        self.capture_glide_snapshot(items, pinned_count, has_separator, theme, canvas_size);
        let drag = self.drag.take().expect("checked above");
        let drag_idx = items.iter().position(|it| it.app_id == drag.app_id);

        let outcome = match drag.target {
            DragTarget::Remove if drag.origin_pinned => {
                self.suppress_leaving_app = Some(drag.app_id.clone());
                DockDragOutcome::Unpin {
                    app_id: drag.app_id,
                }
            }
            DragTarget::Pinned(to) => {
                if drag.origin_pinned {
                    if drag_idx == Some(to) {
                        DockDragOutcome::Cancelled
                    } else {
                        DockDragOutcome::MovePinned {
                            app_id: drag.app_id,
                            to,
                        }
                    }
                } else {
                    DockDragOutcome::PinAt {
                        app_id: drag.app_id,
                        to,
                    }
                }
            }
            DragTarget::Unpinned(u) if !drag.origin_pinned => {
                let to = pinned_count + u;
                if drag_idx == Some(to) {
                    DockDragOutcome::Cancelled
                } else {
                    DockDragOutcome::MoveUnpinned {
                        app_id: drag.app_id,
                        to,
                    }
                }
            }
            _ => DockDragOutcome::Cancelled,
        };

        for st in &mut self.springs {
            st.appear.set_target(1.0);
        }
        self.drag_sep_scale.set_target(1.0);
        self.sep_offset_x.set_target(0.0);
        if outcome == DockDragOutcome::Cancelled {
            self.update_targets(items, pinned_count, has_separator, theme, canvas_size);
        }
        outcome
    }

    /// Cancels an active drag (e.g. Escape, right-click, or lost mouse capture) and glides every
    /// icon smoothly back to its original slot.
    pub fn cancel_drag(
        &mut self,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> bool {
        if self.drag.is_none() && self.stack_drag.is_none() {
            return false;
        }
        self.capture_glide_snapshot(items, pinned_count, has_separator, theme, canvas_size);
        self.drag = None;
        self.stack_drag = None;
        for st in &mut self.springs {
            st.appear.set_target(1.0);
        }
        for st in &mut self.utilities {
            st.appear.set_target(1.0);
            st.drop_highlight.set_target(0.0);
        }
        self.drag_sep_scale.set_target(1.0);
        self.sep_offset_x.set_target(0.0);
        self.update_targets(items, pinned_count, has_separator, theme, canvas_size);
        true
    }

    fn capture_glide_snapshot(
        &mut self,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) {
        let current =
            self.build_scene_horizontal(items, pinned_count, has_separator, theme, canvas_size);
        self.pending_glide.clear();
        self.pending_util_glide.clear();
        let base = theme.base_icon_size.max(1.0);
        for slot in &current.icons {
            if slot.is_leaving() {
                continue;
            }
            if let Some(u) = slot.utility_index {
                if let Some(util) = self.utilities.get(u) {
                    self.pending_util_glide.push((
                        util.id.clone(),
                        slot.rect.center_x(),
                        slot.rect.center_y(),
                        (slot.rect.width / base).max(0.25),
                    ));
                }
            } else if let Some(item) = items.get(slot.item_index) {
                self.pending_glide.push((
                    item.app_id.clone(),
                    slot.rect.center_x(),
                    slot.rect.center_y(),
                    (slot.rect.width / base).max(0.25),
                ));
            }
        }
        self.pending_sep_x = if has_separator {
            current.separators.first().map(|r| r.center_x())
        } else {
            None
        };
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

        if self.reduced_motion {
            self.snap_springs_to_targets();
            return self.is_animating();
        }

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
        for st in &mut self.utilities {
            st.advance(dt);
        }
        for gone in &mut self.leaving_utilities {
            gone.state.scale.set_target(1.0);
            gone.state.lift_y.set_target(0.0);
            gone.state.advance(dt);
        }
        self.leaving_utilities
            .retain(|gone| gone.state.appear.value > 0.01);
        if let Some(drag) = &mut self.drag {
            drag.advance(dt);
        }
        if let Some(sdrag) = &mut self.stack_drag {
            sdrag.advance(dt);
        }
        self.drag_sep_scale.step(dt, APPEAR_SPRING);
        self.sep_offset_x.step(dt, DRAG_SLIDE_SPRING);
        self.pill_width.step(dt, PILL_SPRING);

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
        let raw_canvas_size = canvas_size;
        let canvas_size = horiz_canvas(self.position, raw_canvas_size);
        let (canvas_width, canvas_height) = canvas_size;
        self.reconcile(items);

        let pill_h = theme.base_icon_size + theme.pill_padding_y * 2.0 + 8.0;
        let pill_bottom = canvas_height as f32 - DOCK_SHADOW_PAD_BOTTOM as f32 - theme.raised();
        let pill_top = pill_bottom - pill_h;

        let sep_w = if has_separator {
            theme.separator_width
        } else {
            0.0
        };
        let util_count = self.utilities.len();
        let has_util_sep = util_count > 0 && !items.is_empty();
        let util_sep_w = if has_util_sep {
            theme.separator_width
        } else {
            0.0
        };
        let total_count = items.len() + util_count;
        let rest_content_w = total_count as f32 * theme.base_icon_size
            + total_count.saturating_sub(1) as f32 * theme.icon_gap
            + sep_w
            + util_sep_w;
        let rest_pill_w = rest_content_w + theme.pill_padding_x * 2.0;
        let rest_start_x = (canvas_width as f32 - rest_content_w) * 0.5;

        // If a drag just ended, seed every surviving icon's glide spring from its live drawn
        // position before the model changed so nothing jumps on release or cancel.
        if !self.pending_glide.is_empty() || !self.pending_util_glide.is_empty() {
            let pending = std::mem::take(&mut self.pending_glide);
            let pending_util = std::mem::take(&mut self.pending_util_glide);
            let pending_sep = self.pending_sep_x.take();
            let baseline_y = pill_bottom - DOCK_SHELF_INSET;
            for st in &mut self.springs {
                if let Some(&(_, _, _, drawn_scale)) =
                    pending.iter().find(|(id, ..)| id == &st.app_id)
                {
                    st.appear = Spring1D::new(1.0);
                    st.appear_delay = 0.0;
                    st.scale = Spring1D::new(drawn_scale);
                }
            }
            for st in &mut self.utilities {
                if let Some(&(_, _, _, drawn_scale)) =
                    pending_util.iter().find(|(id, ..)| id == &st.id)
                {
                    st.appear = Spring1D::new(1.0);
                    st.scale = Spring1D::new(drawn_scale);
                }
            }
            let live_w: f32 = self
                .springs
                .iter()
                .map(|st| theme.base_icon_size * st.scale.value)
                .sum::<f32>()
                + self
                    .utilities
                    .iter()
                    .map(|st| theme.base_icon_size * st.scale.value)
                    .sum::<f32>()
                + total_count.saturating_sub(1) as f32 * theme.icon_gap
                + sep_w
                + util_sep_w;
            let mut x = (canvas_width as f32 - live_w) * 0.5;
            let mut new_sep_x = None;
            for (i, st) in self.springs.iter_mut().enumerate() {
                if has_separator && i == pinned_count {
                    new_sep_x = Some(x + sep_w * 0.5);
                    x += sep_w;
                }
                let size = theme.base_icon_size * st.scale.value;
                let nom_cx = x + size * 0.5;
                let nom_cy = baseline_y - size * 0.5 - st.lift_y.value;
                if let Some(&(_, drawn_cx, drawn_cy, _)) =
                    pending.iter().find(|(id, ..)| id == &st.app_id)
                {
                    st.offset_x = Spring1D::new(drawn_cx - nom_cx);
                    st.offset_y = Spring1D::new(drawn_cy - nom_cy);
                }
                x += size + theme.icon_gap;
            }
            if has_util_sep {
                x += util_sep_w;
            }
            for st in &mut self.utilities {
                let size = theme.base_icon_size * st.scale.value;
                let nom_cx = x + size * 0.5;
                let nom_cy = baseline_y - size * 0.5 - st.lift_y.value;
                if let Some(&(_, drawn_cx, drawn_cy, _)) =
                    pending_util.iter().find(|(id, ..)| id == &st.id)
                {
                    st.offset_x = Spring1D::new(drawn_cx - nom_cx);
                    st.offset_y = Spring1D::new(drawn_cy - nom_cy);
                }
                x += size + theme.icon_gap;
            }
            if let (Some(old_sx), Some(new_sx)) = (pending_sep, new_sep_x) {
                self.sep_offset_x = Spring1D::new(old_sx - new_sx);
            } else {
                self.sep_offset_x = Spring1D::new(0.0);
            }
            self.drag_sep_scale = Spring1D::new(1.0);
        }

        // If the dragged app disappeared from the Dock mid-drag (e.g. an unpinned app exited),
        // cleanly drop drag state and settle everything back to rest.
        if let Some(drag) = &self.drag
            && !items.iter().any(|it| it.app_id == drag.app_id)
        {
            self.drag = None;
        }
        if let Some(sdrag) = &self.stack_drag
            && !self
                .utilities
                .iter()
                .any(|u| u.is_stack && u.id == sdrag.stack_id)
        {
            self.stack_drag = None;
        }

        if let Some(drag_idx) = self
            .drag
            .as_ref()
            .and_then(|d| items.iter().position(|it| it.app_id == d.app_id))
        {
            self.update_drag_targets(
                drag_idx,
                items,
                pinned_count,
                has_separator,
                theme,
                canvas_size,
                pill_top,
                rest_start_x,
                rest_pill_w,
            );
            return;
        }

        if let Some(drag_util_idx) = self
            .stack_drag
            .as_ref()
            .and_then(|d| self.utilities.iter().position(|u| u.id == d.stack_id))
        {
            self.update_stack_drag_targets(
                drag_util_idx,
                items,
                has_separator,
                theme,
                canvas_size,
                pill_top,
                rest_start_x,
                rest_pill_w,
            );
            return;
        }

        self.drag_sep_scale.set_target(1.0);
        self.sep_offset_x.set_target(0.0);

        // Check whether hover lies within the active interactive band around the dock.
        let active_hover_x = self
            .hover_pos
            .map(|p| to_horiz_point(self.position, raw_canvas_size, p))
            .and_then(|(hx, hy)| {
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

        let mut cur_x = rest_start_x;
        let mut target_content_w = 0.0_f32;
        let mut best_hover: Option<(Option<usize>, f32)> = None;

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
            st.offset_x.set_target(0.0);
            st.offset_y.set_target(0.0);

            let slot_w = theme.base_icon_size * target_scale;
            target_content_w += slot_w;
            if i + 1 < total_count {
                target_content_w += theme.icon_gap;
            }

            if let Some(hx) = active_hover_x {
                let dist = (hx - rest_cx).abs();
                let hit_half = (slot_w * 0.5) + theme.icon_gap * 0.5;
                if dist <= hit_half && best_hover.is_none_or(|(_, d)| dist < d) {
                    best_hover = Some((Some(i), dist));
                }
            }

            cur_x += theme.base_icon_size + theme.icon_gap;
        }

        if has_util_sep {
            cur_x += theme.separator_width;
            target_content_w += theme.separator_width;
        }
        for (u, st) in self.utilities.iter_mut().enumerate() {
            let rest_cx = cur_x + theme.base_icon_size * 0.5;
            let drop_active = self.drop_hover_utility == Some(u);
            let mut target_scale = match active_hover_x {
                Some(hx) => Self::magnification_curve(hx, rest_cx, theme),
                None => 1.0,
            };
            if drop_active {
                target_scale = target_scale.max(DROP_HOVER_SCALE);
            }
            let target_lift = (target_scale - 1.0) * 5.0 + if drop_active { 2.5 } else { 0.0 };
            st.scale.set_target(target_scale);
            st.lift_y.set_target(target_lift);
            st.offset_x.set_target(0.0);
            st.offset_y.set_target(0.0);
            st.appear.set_target(1.0);
            st.drop_highlight
                .set_target(if drop_active { 1.0 } else { 0.0 });

            let slot_w = theme.base_icon_size * target_scale;
            target_content_w += slot_w;
            if items.len() + u + 1 < total_count {
                target_content_w += theme.icon_gap;
            }

            if let Some(hx) = active_hover_x {
                let dist = (hx - rest_cx).abs();
                let hit_half = (slot_w * 0.5) + theme.icon_gap * 0.5;
                if dist <= hit_half && best_hover.is_none_or(|(_, d)| dist < d) {
                    best_hover = Some((None, dist));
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

        self.hovered_index = best_hover.and_then(|(item_idx, _)| item_idx);
    }

    #[allow(clippy::too_many_arguments)]
    fn update_drag_targets(
        &mut self,
        drag_idx: usize,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
        pill_top: f32,
        rest_start_x: f32,
        rest_pill_w: f32,
    ) {
        let (canvas_width, _) = canvas_size;
        let step = theme.base_icon_size + theme.icon_gap;
        let unpinned_count = items.len().saturating_sub(pinned_count);
        let pill_left = (canvas_width as f32 - rest_pill_w) * 0.5;
        let pill_right = pill_left + rest_pill_w;
        let sep_w = if has_separator {
            theme.separator_width
        } else {
            0.0
        };

        let util_count = self.utilities.len();
        let has_util_sep = util_count > 0 && !items.is_empty();
        let util_sep_w = if has_util_sep {
            theme.separator_width
        } else {
            0.0
        };
        let trash_idx = self.utilities.iter().position(|u| u.is_trash);
        let trash_start_x = trash_idx.map(|ti| {
            rest_start_x + items.len() as f32 * step + sep_w + util_sep_w + ti as f32 * step
        });

        let (target, origin_pinned, over_trash) = {
            let drag = self.drag.as_mut().expect("drag active");
            let px = drag.pointer.0 + drag.grab_offset.0;
            let py = drag.pointer.1 + drag.grab_offset.1;

            let over_trash = drag.origin_pinned
                && trash_start_x.is_some_and(|tx| {
                    px >= tx - theme.icon_gap * 0.5
                        && px <= tx + theme.base_icon_size + theme.icon_gap
                        && py >= pill_top - theme.base_icon_size * 0.5
                });

            // Tear-off hysteresis for pinned icons pulled clear of the Dock pill or onto Trash.
            let removing = if drag.origin_pinned {
                let (up_dist, side_dist) = if drag.target == DragTarget::Remove {
                    (
                        (theme.base_icon_size * 0.85).max(38.0),
                        (theme.base_icon_size * 1.0).max(48.0),
                    )
                } else {
                    (
                        (theme.base_icon_size * 1.15).max(52.0),
                        (theme.base_icon_size * 1.4).max(68.0),
                    )
                };
                over_trash
                    || py < pill_top - up_dist
                    || px < pill_left - side_dist
                    || px > pill_right + side_dist
            } else {
                false
            };

            let next_target = if removing {
                DragTarget::Remove
            } else if drag.origin_pinned {
                let raw = ((px - (rest_start_x - theme.icon_gap * 0.5)) / step).floor() as isize;
                let slot = raw.clamp(0, pinned_count.saturating_sub(1) as isize) as usize;
                DragTarget::Pinned(slot)
            } else {
                let sep_center_x = rest_start_x + pinned_count as f32 * step + sep_w * 0.5;
                if pinned_count > 0 && px < sep_center_x {
                    let raw =
                        ((px - (rest_start_x - theme.icon_gap * 0.5)) / step).floor() as isize;
                    let slot = raw.clamp(0, pinned_count as isize) as usize;
                    DragTarget::Pinned(slot)
                } else {
                    let unpinned_start_x = rest_start_x + pinned_count as f32 * step + sep_w;
                    let raw = ((px - (unpinned_start_x - theme.icon_gap * 0.5)) / step).floor()
                        as isize;
                    let slot = raw.clamp(0, unpinned_count.saturating_sub(1) as isize) as usize;
                    DragTarget::Unpinned(slot)
                }
            };

            drag.target = next_target;
            if next_target == DragTarget::Remove {
                drag.scale.set_target(DRAG_REMOVE_SCALE);
                drag.opacity.set_target(DRAG_REMOVE_OPACITY);
            } else {
                drag.scale.set_target(DRAG_LIFT_SCALE);
                drag.opacity.set_target(1.0);
            }
            (next_target, drag.origin_pinned, over_trash)
        };

        // Relax normal hover/magnification while aiming a dragged icon; swell Trash if targeted.
        self.hovered_index = None;
        for st in &mut self.springs {
            st.scale.set_target(1.0);
            st.lift_y.set_target(0.0);
            st.pressed = false;
        }
        for (u, st) in self.utilities.iter_mut().enumerate() {
            let trash_hit = over_trash && Some(u) == trash_idx;
            st.scale
                .set_target(if trash_hit { DROP_HOVER_SCALE } else { 1.0 });
            st.lift_y.set_target(if trash_hit { 3.0 } else { 0.0 });
            st.offset_x.set_target(0.0);
            st.offset_y.set_target(0.0);
            st.appear.set_target(1.0);
            st.drop_highlight
                .set_target(if trash_hit { 1.0 } else { 0.0 });
            st.pressed = false;
        }

        // Collapse the separator smoothly if dragging the sole unpinned app into pinned, or
        // tearing off the sole pinned app while unpinned apps exist.
        let collapse_sep = (!origin_pinned
            && unpinned_count == 1
            && matches!(target, DragTarget::Pinned(_)))
            || (origin_pinned
                && pinned_count == 1
                && has_separator
                && target == DragTarget::Remove);
        self.drag_sep_scale
            .set_target(if collapse_sep { 0.0 } else { 1.0 });

        if target == DragTarget::Remove {
            self.springs[drag_idx].appear.set_target(0.0);
            for st in &mut self.springs {
                st.offset_x.set_target(0.0);
                st.offset_y.set_target(0.0);
            }
            self.sep_offset_x.set_target(0.0);
            let rem_apps = items.len().saturating_sub(1);
            let rem_total = rem_apps + util_count;
            let rem_sep = if has_separator && !collapse_sep {
                theme.separator_width
            } else {
                0.0
            };
            let rem_util_sep = if util_count > 0 && rem_apps > 0 {
                theme.separator_width
            } else {
                0.0
            };
            let rem_w = rem_total as f32 * theme.base_icon_size
                + rem_total.saturating_sub(1) as f32 * theme.icon_gap
                + rem_sep
                + rem_util_sep;
            let target_pill_w = (rem_w + theme.pill_padding_x * 2.0)
                .clamp(76.0, (canvas_width as f32 - 36.0).max(76.0));
            self.pill_width.set_target(target_pill_w);
            return;
        }

        self.springs[drag_idx].appear.set_target(1.0);

        // Compute nominal model-order x positions with the target separator width (including utilities).
        let effective_sep_w = if collapse_sep { 0.0 } else { sep_w };
        let total_with_utils = items.len() + util_count;
        let base_content_w = total_with_utils as f32 * theme.base_icon_size
            + total_with_utils.saturating_sub(1) as f32 * theme.icon_gap
            + effective_sep_w
            + util_sep_w;
        let base_start_x = (canvas_width as f32 - base_content_w) * 0.5;
        let mut base_x = vec![0.0_f32; items.len()];
        let mut base_sep_x = None;
        let mut bx = base_start_x;
        for (i, slot_x) in base_x.iter_mut().enumerate() {
            if effective_sep_w > 0.0 && i == pinned_count {
                base_sep_x = Some(bx + effective_sep_w * 0.5);
                bx += effective_sep_w;
            }
            *slot_x = bx;
            bx += step;
        }

        // Build preview slot order (None = open placeholder gap for the dragged icon).
        let mut preview_pinned: Vec<Option<usize>> = (0..pinned_count)
            .filter(|&i| i != drag_idx)
            .map(Some)
            .collect();
        let mut preview_unpinned: Vec<Option<usize>> = (pinned_count..items.len())
            .filter(|&i| i != drag_idx)
            .map(Some)
            .collect();
        match target {
            DragTarget::Pinned(slot) => {
                let at = slot.min(preview_pinned.len());
                preview_pinned.insert(at, None);
            }
            DragTarget::Unpinned(slot) => {
                let at = slot.min(preview_unpinned.len());
                preview_unpinned.insert(at, None);
            }
            DragTarget::Remove => unreachable!(),
        }

        let preview_has_sep = !preview_pinned.is_empty() && !preview_unpinned.is_empty();
        let preview_sep_w = if preview_has_sep {
            theme.separator_width
        } else {
            0.0
        };
        let total_slots = preview_pinned.len() + preview_unpinned.len() + util_count;
        let preview_content_w = total_slots as f32 * theme.base_icon_size
            + total_slots.saturating_sub(1) as f32 * theme.icon_gap
            + preview_sep_w
            + util_sep_w;
        let mut px = (canvas_width as f32 - preview_content_w) * 0.5;
        let mut preview_sep_x = None;

        for entry in &preview_pinned {
            if let Some(i) = *entry {
                self.springs[i].offset_x.set_target(px - base_x[i]);
                self.springs[i].offset_y.set_target(0.0);
            }
            px += step;
        }
        if preview_has_sep {
            preview_sep_x = Some(px + preview_sep_w * 0.5);
            px += preview_sep_w;
        }
        for entry in &preview_unpinned {
            if let Some(i) = *entry {
                self.springs[i].offset_x.set_target(px - base_x[i]);
                self.springs[i].offset_y.set_target(0.0);
            }
            px += step;
        }
        self.springs[drag_idx].offset_x.set_target(0.0);
        self.springs[drag_idx].offset_y.set_target(0.0);

        if let (Some(bsx), Some(psx)) = (base_sep_x, preview_sep_x) {
            self.sep_offset_x.set_target(psx - bsx);
        } else {
            self.sep_offset_x.set_target(0.0);
        }

        let target_pill_w = (preview_content_w + theme.pill_padding_x * 2.0)
            .clamp(76.0, (canvas_width as f32 - 36.0).max(76.0));
        if !self.initialized_width {
            self.pill_width = Spring1D::new(target_pill_w);
            self.initialized_width = true;
        } else {
            self.pill_width.set_target(target_pill_w);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_stack_drag_targets(
        &mut self,
        drag_util_idx: usize,
        items: &[DockItem],
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
        pill_top: f32,
        rest_start_x: f32,
        rest_pill_w: f32,
    ) {
        let (canvas_width, _) = canvas_size;
        let step = theme.base_icon_size + theme.icon_gap;
        let pill_left = (canvas_width as f32 - rest_pill_w) * 0.5;
        let pill_right = pill_left + rest_pill_w;
        let sep_w = if has_separator {
            theme.separator_width
        } else {
            0.0
        };
        let util_count = self.utilities.len();
        let stack_count = self.utilities.iter().filter(|u| u.is_stack).count();
        let trash_idx = self.utilities.iter().position(|u| u.is_trash);
        let has_util_sep = util_count > 0 && !items.is_empty();
        let util_sep_w = if has_util_sep {
            theme.separator_width
        } else {
            0.0
        };
        let util_start_x = rest_start_x + items.len() as f32 * step + sep_w + util_sep_w;
        let trash_start_x = trash_idx.map(|ti| util_start_x + ti as f32 * step);

        let (target, over_trash) = {
            let sdrag = self.stack_drag.as_mut().expect("stack drag active");
            let px = sdrag.pointer.0 + sdrag.grab_offset.0;
            let py = sdrag.pointer.1 + sdrag.grab_offset.1;

            let over_trash = trash_start_x.is_some_and(|tx| {
                px >= tx - theme.icon_gap * 0.5
                    && px <= tx + theme.base_icon_size + theme.icon_gap
                    && py >= pill_top - theme.base_icon_size * 0.5
            });
            let (up_dist, side_dist) = if sdrag.target == StackDragTarget::Remove {
                (
                    (theme.base_icon_size * 0.85).max(38.0),
                    (theme.base_icon_size * 1.0).max(48.0),
                )
            } else {
                (
                    (theme.base_icon_size * 1.15).max(52.0),
                    (theme.base_icon_size * 1.4).max(68.0),
                )
            };
            let removing = over_trash
                || py < pill_top - up_dist
                || px < pill_left - side_dist
                || px > pill_right + side_dist;

            let next_target = if removing {
                StackDragTarget::Remove
            } else {
                let raw = ((px - (util_start_x - theme.icon_gap * 0.5)) / step).floor() as isize;
                let slot = raw.clamp(0, stack_count.saturating_sub(1) as isize) as usize;
                StackDragTarget::Slot(slot)
            };
            sdrag.target = next_target;
            if next_target == StackDragTarget::Remove {
                sdrag.scale.set_target(DRAG_REMOVE_SCALE);
                sdrag.opacity.set_target(DRAG_REMOVE_OPACITY);
            } else {
                sdrag.scale.set_target(DRAG_LIFT_SCALE);
                sdrag.opacity.set_target(1.0);
            }
            (next_target, over_trash)
        };

        self.hovered_index = None;
        self.drag_sep_scale.set_target(1.0);
        self.sep_offset_x.set_target(0.0);
        for st in &mut self.springs {
            st.scale.set_target(1.0);
            st.lift_y.set_target(0.0);
            st.offset_x.set_target(0.0);
            st.offset_y.set_target(0.0);
            st.pressed = false;
        }
        for (u, st) in self.utilities.iter_mut().enumerate() {
            let trash_hit = over_trash && Some(u) == trash_idx;
            st.scale
                .set_target(if trash_hit { DROP_HOVER_SCALE } else { 1.0 });
            st.lift_y.set_target(if trash_hit { 3.0 } else { 0.0 });
            st.drop_highlight
                .set_target(if trash_hit { 1.0 } else { 0.0 });
            st.pressed = false;
        }

        if target == StackDragTarget::Remove {
            self.utilities[drag_util_idx].appear.set_target(0.0);
            for st in &mut self.utilities {
                st.offset_x.set_target(0.0);
                st.offset_y.set_target(0.0);
            }
            let rem_utils = util_count.saturating_sub(1);
            let rem_total = items.len() + rem_utils;
            let rem_util_sep = if rem_utils > 0 && !items.is_empty() {
                theme.separator_width
            } else {
                0.0
            };
            let rem_w = rem_total as f32 * theme.base_icon_size
                + rem_total.saturating_sub(1) as f32 * theme.icon_gap
                + sep_w
                + rem_util_sep;
            let target_pill_w = (rem_w + theme.pill_padding_x * 2.0)
                .clamp(76.0, (canvas_width as f32 - 36.0).max(76.0));
            self.pill_width.set_target(target_pill_w);
            return;
        }

        self.utilities[drag_util_idx].appear.set_target(1.0);

        // Part neighboring Stacks around the preview slot while keeping Trash pinned on the right.
        let mut preview_stacks: Vec<Option<usize>> = (0..stack_count)
            .filter(|&u| u != drag_util_idx)
            .map(Some)
            .collect();
        if let StackDragTarget::Slot(slot) = target {
            let at = slot.min(preview_stacks.len());
            preview_stacks.insert(at, None);
        }
        for (preview_pos, entry) in preview_stacks.iter().enumerate() {
            if let Some(orig_u) = *entry {
                let delta_x = (preview_pos as f32 - orig_u as f32) * step;
                self.utilities[orig_u].offset_x.set_target(delta_x);
                self.utilities[orig_u].offset_y.set_target(0.0);
            }
        }
        self.utilities[drag_util_idx].offset_x.set_target(0.0);
        self.utilities[drag_util_idx].offset_y.set_target(0.0);
        if let Some(ti) = trash_idx {
            self.utilities[ti].offset_x.set_target(0.0);
            self.utilities[ti].offset_y.set_target(0.0);
        }

        let target_pill_w = rest_pill_w.clamp(76.0, (canvas_width as f32 - 36.0).max(76.0));
        if !self.initialized_width {
            self.pill_width = Spring1D::new(target_pill_w);
            self.initialized_width = true;
        } else {
            self.pill_width.set_target(target_pill_w);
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

    fn build_scene_horizontal(
        &self,
        items: &[DockItem],
        pinned_count: usize,
        has_separator: bool,
        theme: &DockTheme,
        canvas_size: (u32, u32),
    ) -> DockRenderScene {
        let mut scene = DockRenderScene::default();
        self.update_scene_horizontal(
            &mut scene,
            items,
            pinned_count,
            has_separator,
            theme,
            horiz_canvas(self.position, canvas_size),
        );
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
        let h_canvas = horiz_canvas(self.position, canvas_size);
        self.update_scene_horizontal(scene, items, pinned_count, has_separator, theme, h_canvas);
        if self.position.is_vertical() {
            let pos = self.position;
            scene.canvas_width = canvas_size.0;
            scene.canvas_height = canvas_size.1;
            scene.position = pos;
            scene.pill_rect = from_horiz_rect(pos, canvas_size, scene.pill_rect);
            if let Some(blob) = &mut scene.hover_blob {
                let (cx, cy) = from_horiz_point(pos, canvas_size, (blob.center_x, blob.center_y));
                blob.center_x = cx;
                blob.center_y = cy;
                std::mem::swap(&mut blob.half_w, &mut blob.half_h);
            }
            for sep in &mut scene.separators {
                *sep = from_horiz_rect(pos, canvas_size, *sep);
            }
            for slot in &mut scene.icons {
                slot.rect = from_horiz_rect(pos, canvas_size, slot.rect);
                slot.dot_center = from_horiz_point(pos, canvas_size, slot.dot_center);
            }
        } else {
            scene.position = DockPosition::Bottom;
        }
    }

    fn update_scene_horizontal(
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
        let pill_bottom = canvas_height as f32 - DOCK_SHADOW_PAD_BOTTOM as f32 - theme.raised();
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
            .fold(0.0f32, f32::max)
            * self.drag_sep_scale.value.clamp(0.0, 1.0);
        let sep_w = if first_unpinned.is_some() && (has_separator || sep_open > 0.0) {
            theme.separator_width * sep_open
        } else {
            0.0
        };
        // The right-hand section, with each utility that is leaving still next to the one it
        // used to follow.
        #[derive(Clone, Copy)]
        enum UtilEntry {
            Live(usize),
            Gone(usize),
        }
        let mut util_order: Vec<UtilEntry> =
            Vec::with_capacity(self.utilities.len() + self.leaving_utilities.len());
        let mut util_placed = vec![false; self.leaving_utilities.len()];
        let mut place_util_after = |order: &mut Vec<UtilEntry>, after: Option<&str>| {
            for (g, gone) in self.leaving_utilities.iter().enumerate() {
                if !util_placed[g] && gone.after.as_deref() == after {
                    util_placed[g] = true;
                    order.push(UtilEntry::Gone(g));
                }
            }
        };
        place_util_after(&mut util_order, None);
        for (u, st) in self.utilities.iter().enumerate() {
            util_order.push(UtilEntry::Live(u));
            place_util_after(&mut util_order, Some(&st.id));
        }
        for (g, done) in util_placed.iter().enumerate() {
            if !done {
                util_order.push(UtilEntry::Gone(g));
            }
        }
        let util_state = |entry: UtilEntry| match entry {
            UtilEntry::Live(u) => &self.utilities[u],
            UtilEntry::Gone(g) => &self.leaving_utilities[g].state,
        };
        let gap_after = |k: usize| -> f32 {
            match order.get(k + 1) {
                Some(&next) => theme.icon_gap * slot(order[k]).1.min(slot(next).1),
                None if !util_order.is_empty() => theme.icon_gap * slot(order[k]).1,
                None => 0.0,
            }
        };
        let app_open = order
            .iter()
            .map(|&e| slot(e).1)
            .fold(0.0f32, f32::max);
        let util_open = util_order
            .iter()
            .map(|&e| util_state(e).appear.value.clamp(0.0, 1.0))
            .fold(0.0f32, f32::max);
        let util_sep_w = if !util_order.is_empty() && app_open > 0.0 && util_open > 0.0 {
            theme.separator_width * app_open.min(util_open)
        } else {
            0.0
        };
        let mut live_content_w = sep_w + util_sep_w;
        for (k, &entry) in order.iter().enumerate() {
            live_content_w += theme.base_icon_size * slot(entry).0 + gap_after(k);
        }
        let util_gap_after = |k: usize| -> f32 {
            util_order.get(k + 1).map_or(0.0, |&next| {
                let here = util_state(util_order[k]).appear.value.clamp(0.0, 1.0);
                theme.icon_gap * here.min(util_state(next).appear.value.clamp(0.0, 1.0))
            })
        };
        for (k, &entry) in util_order.iter().enumerate() {
            let st = util_state(entry);
            let appear = st.appear.value.max(0.0);
            live_content_w += theme.base_icon_size * st.scale.value * appear + util_gap_after(k);
        }

        // Tightly hug the live icon row like macOS, with a sleek high-radius pill capsule silhouette.
        let live_pill_w = (live_content_w + theme.pill_padding_x * 2.0)
            .clamp(76.0, (canvas_width as f32 - 20.0).max(76.0));
        let pill_x = (canvas_width as f32 - live_pill_w) * 0.5;
        let pill_rect = RectF::new(pill_x, pill_top, live_pill_w, pill_h);
        let pill_corner_radius = theme.edge.corner_radius(pill_h);

        // macOS Dock geometry: icons rest cleanly on the glass shelf; indicator dot sits centered below.
        let baseline_y = pill_bottom - DOCK_SHELF_INSET;
        let dot_y = pill_bottom - 5.2;

        let mut cur_x = (canvas_width as f32 - live_content_w) * 0.5;
        scene.icons.clear();
        scene.icons.reserve(order.len() + util_order.len());
        scene.separators.clear();
        let drag_idx = self
            .drag
            .as_ref()
            .and_then(|d| items.iter().position(|it| it.app_id == d.app_id));
        let mut dragged_slot: Option<IconSlotLayout> = None;

        for (k, &entry) in order.iter().enumerate() {
            if Some(k) == first_unpinned && sep_w > 0.0 {
                if sep_w >= 0.5 {
                    let sx = cur_x + sep_w * 0.5 + self.sep_offset_x.value;
                    scene
                        .separators
                        .push(parting_line(theme, sx, sep_w, pill_top, pill_bottom));
                }
                cur_x += sep_w;
            }
            let (s, _) = slot(entry);
            let size = theme.base_icon_size * s;
            let Some(st) = state(entry) else {
                continue;
            };
            if let (Entry::Item(i), Some(drag)) = (entry, self.drag.as_ref())
                && Some(i) == drag_idx
            {
                let icon = theme.base_icon_size * drag.scale.value.max(0.25);
                let half = icon * 0.5;
                let cx = (drag.pointer.0 + drag.grab_offset.0)
                    .clamp(half + 4.0, (canvas_width as f32 - half - 4.0).max(half + 4.0));
                let cy = (drag.pointer.1 + drag.grab_offset.1)
                    .clamp(half + 4.0, (baseline_y - half).max(half + 4.0));
                let rect = RectF::new(cx - half, cy - half, icon, icon);
                dragged_slot = Some(IconSlotLayout {
                    item_index: i,
                    utility_index: None,
                    rect,
                    scale: drag.scale.value,
                    is_running: items[i].is_running(),
                    is_focused: items[i].is_focused,
                    needs_attention: false,
                    dot_center: (rect.center_x(), dot_y),
                    leaving: None,
                    press_inset: 0.0,
                    opacity: drag.opacity.value.clamp(0.0, 1.0),
                    is_dragged: true,
                    drop_highlight: 0.0,
                });
                cur_x += size + gap_after(k);
                continue;
            }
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
                full.x + (icon - pressed) * 0.5 + st.offset_x.value,
                full.y + (icon - pressed) * 0.5 + st.offset_y.value,
                pressed,
                pressed,
            );

            scene.icons.push(match entry {
                Entry::Item(i) => IconSlotLayout {
                    item_index: i,
                    utility_index: None,
                    rect,
                    scale: s,
                    is_running: items[i].is_running(),
                    is_focused: items[i].is_focused,
                    needs_attention: items[i].needs_attention,
                    dot_center: (rect.center_x(), dot_y),
                    leaving: None,
                    press_inset: (icon - pressed) * 0.5,
                    opacity: 1.0,
                    is_dragged: false,
                    drop_highlight: 0.0,
                },
                Entry::Gone(g) => IconSlotLayout {
                    item_index: usize::MAX,
                    utility_index: None,
                    rect,
                    scale: s,
                    is_running: false,
                    is_focused: false,
                    needs_attention: false,
                    dot_center: (rect.center_x(), dot_y),
                    leaving: Some(self.leaving[g].state.app_id.clone()),
                    press_inset: 0.0,
                    opacity: 1.0,
                    is_dragged: false,
                    drop_highlight: 0.0,
                },
            });
            cur_x += size + gap_after(k);
        }

        // Right-hand utility section (separator + Stacks + Trash).
        let stack_drag_idx = self
            .stack_drag
            .as_ref()
            .and_then(|d| self.utilities.iter().position(|u| u.id == d.stack_id));
        if util_sep_w > 0.0 {
            if util_sep_w >= 0.5 {
                let sx = cur_x + util_sep_w * 0.5;
                scene.separators.push(parting_line(
                    theme,
                    sx,
                    util_sep_w,
                    pill_top,
                    pill_bottom,
                ));
            }
            cur_x += util_sep_w;
        }
        for (k, &entry) in util_order.iter().enumerate() {
            let st = util_state(entry);
            let appear = st.appear.value.max(0.0);
            let slot_w = theme.base_icon_size * st.scale.value * appear;
            let next_gap = util_gap_after(k);
            let live = match entry {
                UtilEntry::Live(u) => Some(u),
                UtilEntry::Gone(_) => None,
            };
            if let Some(sdrag) = self.stack_drag.as_ref()
                && let Some(u) = live
                && Some(u) == stack_drag_idx
            {
                let icon = theme.base_icon_size * sdrag.scale.value.max(0.25);
                let half = icon * 0.5;
                let cx = (sdrag.pointer.0 + sdrag.grab_offset.0)
                    .clamp(half + 4.0, (canvas_width as f32 - half - 4.0).max(half + 4.0));
                let cy = (sdrag.pointer.1 + sdrag.grab_offset.1)
                    .clamp(half + 4.0, (baseline_y - half).max(half + 4.0));
                let rect = RectF::new(cx - half, cy - half, icon, icon);
                dragged_slot = Some(IconSlotLayout {
                    item_index: usize::MAX,
                    utility_index: Some(u),
                    rect,
                    scale: sdrag.scale.value,
                    is_running: false,
                    is_focused: false,
                    needs_attention: false,
                    dot_center: (rect.center_x(), dot_y),
                    leaving: None,
                    press_inset: 0.0,
                    opacity: sdrag.opacity.value.clamp(0.0, 1.0),
                    is_dragged: true,
                    drop_highlight: 0.0,
                });
                cur_x += slot_w + next_gap;
                continue;
            }
            // As an app's icon: never below half size while its slot opens, and all the way
            // down when it leaves.
            let presence = if live.is_some() {
                0.5 + 0.5 * appear.min(1.0) + (appear - 1.0).max(0.0)
            } else {
                appear
            };
            // A picture showing in its tile grows the last bit about its middle as it fades in.
            let reveal = st.reveal.value.clamp(0.0, 1.0);
            let whole = theme.base_icon_size * st.scale.value * presence;
            let icon = whole * (REVEAL_FROM_SCALE + (1.0 - REVEAL_FROM_SCALE) * reveal);
            let icon_y = baseline_y - whole - st.lift_y.value + (whole - icon) * 0.5;
            let full = RectF::new(cur_x + (slot_w - icon) * 0.5, icon_y, icon, icon);
            let pk = st.press.clamp(0.0, 1.0);
            let pressed = icon * (1.0 - PRESS_SHRINK * pk * pk * (3.0 - 2.0 * pk));
            let rect = RectF::new(
                full.x + (icon - pressed) * 0.5 + st.offset_x.value,
                full.y + (icon - pressed) * 0.5 + st.offset_y.value,
                pressed,
                pressed,
            );
            scene.icons.push(IconSlotLayout {
                item_index: usize::MAX,
                utility_index: live,
                rect,
                scale: st.scale.value,
                is_running: false,
                is_focused: false,
                needs_attention: false,
                dot_center: (rect.center_x(), dot_y),
                leaving: live.is_none().then(|| st.id.clone()),
                press_inset: (icon - pressed) * 0.5,
                opacity: reveal,
                is_dragged: false,
                drop_highlight: st.drop_highlight.value.clamp(0.0, 1.0),
            });
            cur_x += slot_w + next_gap;
        }

        // Draw the dragged icon last so it floats cleanly above every neighbor and utility.
        if let Some(dragged) = dragged_slot {
            scene.icons.push(dragged);
        }

        scene.canvas_width = canvas_width;
        scene.canvas_height = canvas_height;
        scene.pill_rect = pill_rect;
        scene.pill_corner_radius = pill_corner_radius;
        scene.hover_blob = None;
        scene.hovered_index = self.hovered_index;
    }

    /// Hit-tests canvas-local point `(x, y)` against the current `DockRenderScene`.
    ///
    /// As on macOS, the Dock reaches down to the edge of the screen (the bottom of its canvas):
    /// the pointer thrown against the edge stays on the Dock, still magnifying, and a click
    /// there opens the icon above it.
    pub fn hit_test(scene: &DockRenderScene, x: f32, y: f32) -> HitResult {
        match scene.position {
            DockPosition::Bottom => {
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
                        return match slot.utility_index {
                            Some(u) => HitResult::Utility(u),
                            None => HitResult::Item(slot.item_index),
                        };
                    }
                }
                let pill = scene.pill_rect;
                if RectF::new(pill.x, pill.y, pill.width, (edge - pill.y).max(pill.height))
                    .contains(x, y)
                {
                    return HitResult::PillBackground;
                }
            }
            DockPosition::Left => {
                for slot in scene.icons.iter().filter(|slot| !slot.is_leaving()) {
                    let m = 3.0 + slot.press_inset;
                    let hit_rect = RectF::new(
                        0.0,
                        slot.rect.y - m,
                        slot.rect.right() + m,
                        slot.rect.height + 2.0 * m,
                    );
                    if hit_rect.contains(x, y) {
                        return match slot.utility_index {
                            Some(u) => HitResult::Utility(u),
                            None => HitResult::Item(slot.item_index),
                        };
                    }
                }
                let pill = scene.pill_rect;
                if RectF::new(0.0, pill.y, pill.right(), pill.height).contains(x, y) {
                    return HitResult::PillBackground;
                }
            }
            DockPosition::Right => {
                let edge = (scene.canvas_width as f32).max(scene.pill_rect.right());
                for slot in scene.icons.iter().filter(|slot| !slot.is_leaving()) {
                    let m = 3.0 + slot.press_inset;
                    let hit_rect = RectF::new(
                        slot.rect.x - m,
                        slot.rect.y - m,
                        (edge - slot.rect.x).max(slot.rect.width) + m,
                        slot.rect.height + 2.0 * m,
                    );
                    if hit_rect.contains(x, y) {
                        return match slot.utility_index {
                            Some(u) => HitResult::Utility(u),
                            None => HitResult::Item(slot.item_index),
                        };
                    }
                }
                let pill = scene.pill_rect;
                if RectF::new(pill.x, pill.y, (edge - pill.x).max(pill.width), pill.height)
                    .contains(x, y)
                {
                    return HitResult::PillBackground;
                }
            }
        }
        HitResult::None
    }

    /// The icon the pointer at canvas-local `(x, y)` has named: the one a click there opens, and
    /// up to `gap` pixels beside one still that one, so that along the row there is always one.
    pub fn named_at(scene: &DockRenderScene, x: f32, y: f32, gap: f32) -> Option<&IconSlotLayout> {
        let mut there = scene.icons.iter().filter(|slot| !slot.is_leaving() && !slot.is_dragged);
        match Self::hit_test(scene, x, y) {
            HitResult::None => None,
            HitResult::Item(index) => {
                there.find(|slot| slot.utility_index.is_none() && slot.item_index == index)
            }
            HitResult::Utility(index) => there.find(|slot| slot.utility_index == Some(index)),
            HitResult::PillBackground => {
                let beside = |slot: &IconSlotLayout| {
                    let r = slot.rect;
                    let (at, from, to) = if scene.position.is_vertical() {
                        (y, r.y, r.bottom())
                    } else {
                        (x, r.x, r.right())
                    };
                    (from - at).max(at - to).max(0.0) - slot.press_inset
                };
                there
                    .map(|slot| (slot, beside(slot)))
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .filter(|&(_, far)| far <= gap)
                    .map(|(slot, _)| slot)
            }
        }
    }

    /// Hit-tests a Dock still sliding in, drawn `offset` canvas pixels off where it comes to
    /// rest. What is drawn under the point counts, and so does what will rest there: a click
    /// aimed at an icon's place acts at once, before the slide ends. An icon wins over the
    /// glass between icons.
    pub fn hit_test_arriving(scene: &DockRenderScene, x: f32, y: f32, offset: f32) -> HitResult {
        let drawn = Self::hit_test(scene, x, y);
        if offset <= 0.0 || matches!(drawn, HitResult::Item(_) | HitResult::Utility(_)) {
            return drawn;
        }
        let (rx, ry) = match scene.position {
            DockPosition::Bottom => (x, y + offset),
            DockPosition::Left => (x - offset, y),
            DockPosition::Right => (x + offset, y),
        };
        match (drawn, Self::hit_test(scene, rx, ry)) {
            (_, HitResult::Item(idx)) => HitResult::Item(idx),
            (_, HitResult::Utility(idx)) => HitResult::Utility(idx),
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
        let suppressed = self.suppress_leaving_app.take();
        // Apps that are gone start leaving, remembering their earlier neighbour still present.
        let mut last_kept: Option<String> = None;
        for slot in &mut previous {
            let Some(st) = slot.as_ref() else { continue };
            if kept(&st.app_id) {
                last_kept = Some(st.app_id.clone());
            } else if let Some(mut st) = slot.take()
                && animate
                && suppressed.as_deref() != Some(st.app_id.as_str())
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
    /// Moves everything drawn off the Dock's screen edge by `px` canvas pixels when it hides.
    /// Returns the `(dx, dy)` pixel shift applied.
    pub fn shift_off_edge(&mut self, px: f32) -> (f32, f32) {
        if px == 0.0 {
            return (0.0, 0.0);
        }
        let (dx, dy) = match self.position {
            DockPosition::Bottom => (0.0, px),
            DockPosition::Left => (-px, 0.0),
            DockPosition::Right => (px, 0.0),
        };
        self.pill_rect.x += dx;
        self.pill_rect.y += dy;
        if let Some(blob) = &mut self.hover_blob {
            blob.center_x += dx;
            blob.center_y += dy;
        }
        for sep in &mut self.separators {
            sep.x += dx;
            sep.y += dy;
        }
        for slot in &mut self.icons {
            slot.rect.x += dx;
            slot.rect.y += dy;
            slot.dot_center.0 += dx;
            slot.dot_center.1 += dy;
        }
        (dx, dy)
    }

    /// Moves everything drawn down by `dy` canvas pixels (convenience alias for Bottom Dock).
    pub fn shift_down(&mut self, dy: f32) {
        let _ = self.shift_off_edge(dy);
    }

    /// Everything the Dock draws, in canvas pixels: its glass, every icon (a magnified or a
    /// bouncing one rises above the glass). A window animation's screen copy
    /// leaves all of it out: a part left in shows a stale Dock around the real one.
    pub fn drawn_bounds(&self) -> RectF {
        let rects = std::iter::once(self.pill_rect)
            .chain(self.icons.iter().map(|slot| slot.rect))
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

    /// How far `shift_off_edge` must move the Dock for all of it to be out of its canvas.
    pub fn slide_travel(&self) -> f32 {
        match self.position {
            DockPosition::Bottom => {
                let top = self
                    .icons
                    .iter()
                    .map(|slot| slot.rect.y)
                    .fold(self.pill_rect.y, f32::min);
                (self.canvas_height as f32 - top).max(0.0)
            }
            DockPosition::Left => {
                let right = self
                    .icons
                    .iter()
                    .map(|slot| slot.rect.right())
                    .fold(self.pill_rect.right(), f32::max);
                right.max(0.0)
            }
            DockPosition::Right => {
                let left = self
                    .icons
                    .iter()
                    .map(|slot| slot.rect.x)
                    .fold(self.pill_rect.x, f32::min);
                (self.canvas_width as f32 - left).max(0.0)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::{DockConfig, DockModel, DockPreferences};

    /// Further from its edge the whole Dock is that much higher in a window that stays where it
    /// is, sized for the furthest, and still reached from the very edge.
    #[test]
    fn a_raised_dock_moves_whole_in_its_canvas() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        model.sync_windows(&[], 0);
        let most = DockTheme { edge_gap: DockPreferences::MAX_EDGE_GAP, ..DockTheme::light() };
        let canvas = DockUiState::required_canvas_size(model.items().len(), true, &most, 1920);
        let scene = |edge_gap: f32| {
            let theme = DockTheme { edge_gap, ..DockTheme::light() };
            let mut ui = DockUiState::new();
            let (items, pins, separator) = (model.items(), model.pinned_count(), model.has_separator());
            for _ in 0..90 {
                ui.step(1.0 / 60.0, items, pins, separator, &theme, canvas);
            }
            ui.build_scene(items, pins, separator, &theme, canvas)
        };
        let rest = scene(DockPreferences::EDGE_GAP);
        for gap in [0.0, 24.0, DockPreferences::MAX_EDGE_GAP] {
            let up = gap - DockPreferences::EDGE_GAP;
            let scene = scene(gap);
            assert!((rest.pill_rect.y - scene.pill_rect.y - up).abs() < 0.01, "{gap}");
            for (a, b) in rest.icons.iter().zip(&scene.icons) {
                assert!((a.rect.y - b.rect.y - up).abs() < 0.01 && a.rect.x == b.rect.x);
            }
            assert!(scene.pill_rect.bottom() <= canvas.1 as f32);
            let icon = scene.icons[0].rect;
            let edge = canvas.1 as f32 - 0.5;
            assert_eq!(DockUiState::hit_test(&scene, icon.center_x(), edge), HitResult::Item(0));
        }
    }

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
        for (a, b) in rest.separators.iter().zip(&gone.separators) {
            assert!(a.x == b.x && moved(a.y, b.y) && (a.height - b.height).abs() < 1e-3);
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
            is_topmost: false,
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
        assert!(end.separators.is_empty(), "the separator closed with it");
        assert!(!ui.is_animating());
    }

    #[test]
    fn a_minimized_windows_tile_opens_before_trash_and_closes_when_it_comes_back() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size_with_utilities(
            model.items().len() + 1,
            2,
            2,
            &theme,
            1920,
        );
        let mut ui = DockUiState::new();
        let window = notes_window();
        model.sync_windows(std::slice::from_ref(&window), 0);
        ui.set_utilities(model.utilities());
        settle(&mut ui, &model, &theme, size, 120);
        let before = scene(&ui, &model, &theme, size);
        let trash_x = before.icons.last().unwrap().rect.x;

        let mut minimized = window.clone();
        minimized.is_minimized = true;
        model.sync_windows(std::slice::from_ref(&minimized), 0);
        ui.set_utilities(model.utilities());
        assert!(ui.is_animating(), "the tile grows in");
        let mut widths = vec![before.pill_rect.width];
        for _ in 0..240 {
            ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            widths.push(scene(&ui, &model, &theme, size).pill_rect.width);
        }
        for pair in widths.windows(2) {
            assert!((pair[1] - pair[0]).abs() < 6.0, "opens smoothly");
        }
        assert!(!ui.is_animating(), "and settles");
        let open = scene(&ui, &model, &theme, size);
        let tile = open
            .icons
            .iter()
            .find(|s| s.utility_index == Some(0))
            .expect("the tile");
        // Where the Dock says it will be before it opens: where Trash was, half a slot back.
        let step = theme.base_icon_size + theme.icon_gap;
        assert!((tile.rect.x - (trash_x - step * 0.5)).abs() < 0.5, "{} vs {trash_x}", tile.rect.x);
        assert!((tile.rect.width - theme.base_icon_size).abs() < 0.5);
        assert!((open.pill_rect.width - before.pill_rect.width - step).abs() < 0.5);
        assert_eq!(
            DockUiState::hit_test(&open, tile.rect.center_x(), tile.rect.center_y()),
            HitResult::Utility(0)
        );

        // Restored: the tile shrinks out where it was, taking no clicks, and the Dock closes.
        model.sync_windows(std::slice::from_ref(&window), 0);
        ui.set_utilities(model.utilities());
        ui.step(1.0 / 120.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
        let first = scene(&ui, &model, &theme, size);
        let ghost = first.icons.iter().find(|s| s.is_leaving()).expect("still drawn while leaving");
        assert_eq!(
            ghost.leaving.as_deref(),
            Some(shell_core::minimized_utility_id(window.id).as_str())
        );
        assert!((ghost.rect.center_x() - tile.rect.center_x()).abs() < 2.0);
        assert_ne!(
            DockUiState::hit_test(&first, ghost.rect.center_x(), ghost.rect.center_y()),
            HitResult::Utility(0)
        );
        settle(&mut ui, &model, &theme, size, 300);
        let end = scene(&ui, &model, &theme, size);
        assert!(end.icons.iter().all(|s| !s.is_leaving()), "gone at the end");
        assert!((end.pill_rect.width - before.pill_rect.width).abs() < 0.5);
        assert!(!ui.is_animating(), "idle again");
    }

    /// A window minimized by a click on the Dock went for where its tile is with the pointer
    /// away: 93 points short of it, as the icons under the pointer are larger and widen the row.
    #[test]
    fn a_window_lands_in_its_tile_or_its_icon_wherever_the_pointer_is() {
        use DockPosition::{Bottom, Left, Right};
        let window = notes_window();
        let mut minimized = window.clone();
        minimized.is_minimized = true;
        let mut widest = 0.0f32;
        for (position, trash, into_icon) in [
            (Bottom, true, false),
            (Bottom, false, false),
            (Bottom, true, true),
            (Left, true, false),
            (Right, true, true),
        ] {
            let mut config = DockConfig::default_windows_pins();
            config.show_trash = trash;
            config.minimize_into_app_icon = into_icon;
            let mut model = DockModel::from_config(&config);
            model.sync_windows(std::slice::from_ref(&window), 0);
            let theme = DockTheme { max_magnification: 2.25, ..DockTheme::light() };
            let size = DockUiState::required_canvas_size_for_position(
                model.items().len(),
                3,
                2,
                &theme,
                1920,
                position,
            );
            let mut ui = DockUiState::new();
            ui.set_position(position);
            ui.set_utilities(model.utilities());
            settle(&mut ui, &model, &theme, size, 200);
            let row = scene(&ui, &model, &theme, size);
            let mut pointers = vec![None];
            pointers.extend(row.icons.iter().map(|s| Some((s.rect.center_x(), s.rect.center_y()))));
            let mut at_rest = None;
            for pointer in pointers {
                let what = format!("{position:?}, trash {trash}, into the icon {into_icon}, {pointer:?}");
                let (mut ui, mut model) = (ui.clone(), model.clone());
                ui.set_hover(pointer);
                // Clicked before the icons have grown, and still held down.
                settle(&mut ui, &model, &theme, size, 5);
                ui.set_pressed(Some(1));
                let said = ui.landing(&model, window.id, &theme, size).expect("where it lands");
                ui.set_pressed(None);

                model.sync_windows(std::slice::from_ref(&minimized), 0);
                ui.set_utilities(model.utilities());
                ui.hold_utility_unseen(&shell_core::minimized_utility_id(window.id));
                settle(&mut ui, &model, &theme, size, 20);
                let later = ui.landing(&model, window.id, &theme, size).expect("on its way still");
                ui.reveal_utility(&shell_core::minimized_utility_id(window.id));
                settle(&mut ui, &model, &theme, size, 400);
                let tile = model.minimized_tile_index(window.id);
                assert_eq!(tile.is_none(), into_icon);
                let item = model.items().iter().position(|i| i.windows.contains(&window.id));
                let there = scene(&ui, &model, &theme, size)
                    .icons
                    .iter()
                    .find(|s| match tile {
                        Some(_) => s.utility_index == tile,
                        None => !s.is_utility() && Some(s.item_index) == item,
                    })
                    .expect("its tile or icon")
                    .rect;
                for (when, said) in [("asked", said), ("on its way", later)] {
                    let off = [
                        said.x - there.x,
                        said.y - there.y,
                        said.width - there.width,
                        said.height - there.height,
                    ];
                    assert!(off.iter().all(|d| d.abs() < 0.5), "{what}, {when}: {said:?} for {there:?}");
                }
                let rest = *at_rest.get_or_insert(there);
                widest = widest.max((there.x - rest.x).abs());
            }
            let stranger = WindowId(1);
            assert_eq!(ui.landing(&model, stranger, &theme, size), None, "not in this Dock");
            assert!(ui.tile_landing(&model, stranger, &theme, size).is_some());
        }
        assert!(widest > 60.0, "the pointer moves the tile: {widest}");
    }

    #[test]
    fn a_tiles_picture_waits_unseen_for_its_window_then_fades_and_settles_in() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size_with_utilities(
            model.items().len() + 1,
            2,
            2,
            &theme,
            1920,
        );
        let mut ui = DockUiState::new();
        let mut window = notes_window();
        model.sync_windows(std::slice::from_ref(&window), 0);
        ui.set_utilities(model.utilities());
        settle(&mut ui, &model, &theme, size, 120);
        window.is_minimized = true;
        model.sync_windows(std::slice::from_ref(&window), 0);
        ui.set_utilities(model.utilities());
        let id = shell_core::minimized_utility_id(window.id);
        assert!(ui.hold_utility_unseen(&id));
        assert!(!ui.hold_utility_unseen("no such tile"));
        let tile = |ui: &DockUiState| {
            scene(ui, &model, &theme, size)
                .icons
                .into_iter()
                .find(|s| s.utility_index == Some(0))
                .expect("the tile")
        };

        // The window is still flying in: its slot opens, its picture is not drawn.
        settle(&mut ui, &model, &theme, size, 120);
        assert_eq!(tile(&ui).opacity, 0.0);
        assert!(!ui.is_animating(), "nothing moves while it waits");
        let rest = tile(&ui);

        // Landed: the picture fades in about its middle, smoothly, and the Dock goes idle.
        assert!(ui.reveal_utility(&id));
        assert!(!ui.reveal_utility(&id), "once");
        assert!(ui.is_animating());
        let mut last = tile(&ui);
        let mut at_a_fifth = 0.0;
        for frame in 1..=60 {
            ui.step(
                1.0 / 120.0,
                model.items(),
                model.pinned_count(),
                model.has_separator(),
                &theme,
                size,
            );
            let now = tile(&ui);
            assert!(now.opacity >= last.opacity - 1e-4, "never fades back");
            assert!(now.opacity - last.opacity < 0.12, "a fade, not a cut");
            assert!((now.rect.center_x() - rest.rect.center_x()).abs() < 0.01);
            assert!((now.rect.center_y() - rest.rect.center_y()).abs() < 0.01);
            assert!(now.rect.width >= last.rect.width - 1e-3, "grows into place");
            if frame == 24 {
                at_a_fifth = now.opacity;
            }
            last = now;
        }
        assert!(
            at_a_fifth > 0.8,
            "mostly in by a fifth of a second: {at_a_fifth}"
        );
        settle(&mut ui, &model, &theme, size, 120);
        let end = tile(&ui);
        assert!((end.opacity - 1.0).abs() < 1e-3);
        assert!((end.rect.width - theme.base_icon_size).abs() < 0.5);
        assert!(!ui.is_animating(), "idle again");
    }

    #[test]
    fn dragging_a_pinned_icon_parts_neighbors_commits_without_jump_and_settles_idle() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), false, &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 120);
        let rest = scene(&ui, &model, &theme, size);
        assert!(!ui.is_animating());

        let first_id = model.items()[0].app_id.clone();
        let start_center = (rest.icons[0].rect.center_x(), rest.icons[0].rect.center_y());
        let slot2_center = (rest.icons[2].rect.center_x(), rest.icons[2].rect.center_y());

        // Start drag slightly off-center: icon stays under cursor without jumping.
        let grab = (start_center.0 + 4.0, start_center.1 - 2.0);
        assert!(ui.begin_drag(
            0,
            grab,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));
        assert!(ui.is_dragging());
        let just_grabbed = scene(&ui, &model, &theme, size);
        let dragged = just_grabbed.icons.last().expect("dragged icon drawn last");
        assert!(dragged.is_dragged);
        assert_eq!(dragged.item_index, 0);
        assert!((dragged.rect.center_x() - start_center.0).abs() < 0.5);

        // Move past slot 2 and let neighbor-parting springs settle.
        ui.update_drag(
            (slot2_center.0 + 6.0, slot2_center.1 - 10.0),
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        settle(&mut ui, &model, &theme, size, 180);
        assert!(
            !ui.is_animating(),
            "holding a dragged icon still must settle to 0% idle animation"
        );
        let mid = scene(&ui, &model, &theme, size);
        let dragged_mid = mid.icons.last().unwrap();
        assert!(dragged_mid.is_dragged && dragged_mid.scale > 1.08);
        assert!((dragged_mid.opacity - 1.0).abs() < 0.01);
        // Item 1 glided left into slot 0's resting center.
        let item1_slot = mid.icons.iter().find(|s| s.item_index == 1).unwrap();
        assert!((item1_slot.rect.center_x() - rest.icons[0].rect.center_x()).abs() < 1.0);

        // Release commits MovePinned { to: 2 } and glides smoothly into place without jumping neighbors.
        let outcome = ui.finish_drag(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert_eq!(
            outcome,
            DockDragOutcome::MovePinned {
                app_id: first_id.clone(),
                to: 2,
            }
        );
        assert!(!ui.is_dragging());
        assert!(model.move_pinned(0, 2));
        ui.update_targets(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        let frame0 = scene(&ui, &model, &theme, size);
        // Item 0 in new order (was item 1) stays at slot 0 with zero jump!
        assert!((frame0.icons[0].rect.center_x() - item1_slot.rect.center_x()).abs() < 1.0);

        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating(), "dock must settle to 0% idle after drop");
        assert_eq!(model.items()[2].app_id, first_id);
        let settled = scene(&ui, &model, &theme, size);
        assert!(settled.icons.iter().all(|s| !s.is_dragged && (s.opacity - 1.0).abs() < 1e-4));
        assert!((settled.icons[2].rect.center_x() - rest.icons[2].rect.center_x()).abs() < 0.5);
    }

    #[test]
    fn dragging_a_pinned_icon_off_the_dock_fades_closes_gap_and_unpins_cleanly() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), false, &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 120);
        let rest = scene(&ui, &model, &theme, size);
        let removed_id = model.items()[1].app_id.clone();
        let c = (rest.icons[1].rect.center_x(), rest.icons[1].rect.center_y());

        assert!(ui.begin_drag(1, c, model.items(), model.pinned_count(), false, &theme, size));
        // Pull far above the pill -> tear-off state.
        ui.update_drag(
            (c.0, rest.pill_rect.y - theme.base_icon_size * 1.5),
            model.items(),
            model.pinned_count(),
            false,
            &theme,
            size,
        );
        assert!(ui.is_drag_removing());
        settle(&mut ui, &model, &theme, size, 180);
        let removing_scene = scene(&ui, &model, &theme, size);
        let dragged = removing_scene.icons.last().unwrap();
        assert!(dragged.opacity < 0.6, "fades while tearing off: {}", dragged.opacity);
        assert!(
            removing_scene.pill_rect.width < rest.pill_rect.width - theme.base_icon_size * 0.8,
            "pill shrinks to close the gap while tearing off"
        );

        // Bringing it back down over the Dock cancels tear-off.
        ui.update_drag(c, model.items(), model.pinned_count(), false, &theme, size);
        assert!(!ui.is_drag_removing());

        // Pull back up and drop to unpin.
        ui.update_drag(
            (c.0, rest.pill_rect.y - theme.base_icon_size * 1.6),
            model.items(),
            model.pinned_count(),
            false,
            &theme,
            size,
        );
        settle(&mut ui, &model, &theme, size, 120);
        let outcome = ui.finish_drag(model.items(), model.pinned_count(), false, &theme, size);
        assert_eq!(outcome, DockDragOutcome::Unpin { app_id: removed_id });
        assert!(model.unpin_item(1));
        ui.update_targets(model.items(), model.pinned_count(), false, &theme, size);
        let after = scene(&ui, &model, &theme, size);
        assert!(
            after.icons.iter().all(|s| !s.is_leaving()),
            "torn-off icon does not leave a ghost reopening the pill"
        );
        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating());
    }

    /// The Mac's Dock is 69 points thick and its line 51, nine from either edge.
    #[test]
    fn the_line_between_two_parts_is_a_pixel_wide_and_as_long_as_tahoes() {
        let theme = DockTheme::light();
        let room = theme.separator_width;
        let line = parting_line(&theme, 100.3, room, 20.0, 89.0);
        assert_eq!((line.x, line.y, line.width, line.height), (100.0, 29.0, 1.0, 51.0));
        // Half open, it is half as long and still in the middle.
        let half = parting_line(&theme, 100.3, room * 0.5, 20.0, 89.0);
        assert!((half.height - 25.5).abs() <= 1.0 && (half.center_y() - 54.5).abs() <= 1.0);

        for position in [DockPosition::Bottom, DockPosition::Left, DockPosition::Right] {
            let on_side = from_horiz_rect(position, (400, 120), line);
            let (across, along) = if position.is_vertical() {
                (on_side.height, on_side.width)
            } else {
                (on_side.width, on_side.height)
            };
            assert_eq!((across, along), (1.0, 51.0), "{position:?}");
            assert_eq!((on_side.x.fract(), on_side.y.fract()), (0.0, 0.0), "{position:?}");
        }
    }

    #[test]
    fn dragging_an_unpinned_app_into_pinned_collapses_separator_and_pins_at_slot() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        model.sync_windows(&[notes_window()], 0);
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), true, &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 180);
        let rest = scene(&ui, &model, &theme, size);
        assert_eq!(rest.separators.len(), 1);

        let unpinned_idx = model.items().len() - 1;
        let u_center = (
            rest.icons[unpinned_idx].rect.center_x(),
            rest.icons[unpinned_idx].rect.center_y(),
        );
        let slot1_center = (rest.icons[1].rect.center_x(), rest.icons[1].rect.center_y());

        assert!(ui.begin_drag(
            unpinned_idx,
            u_center,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));
        ui.update_drag(
            slot1_center,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        settle(&mut ui, &model, &theme, size, 180);
        let preview = scene(&ui, &model, &theme, size);
        assert!(
            preview.separators.is_empty(),
            "sole unpinned app dragged into pinned collapses separator smoothly"
        );

        let outcome = ui.finish_drag(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert_eq!(
            outcome,
            DockDragOutcome::PinAt {
                app_id: "notes-test-app".into(),
                to: 1,
            }
        );
        assert!(model.pin_item_at(unpinned_idx, 1));
        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating());
        assert_eq!(model.items()[1].app_id, "notes-test-app");
    }

    #[test]
    fn cancelling_drag_or_losing_dragged_app_returns_cleanly_to_idle() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        model.sync_windows(&[notes_window()], 0);
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(model.items().len(), true, &theme, 1920);
        let mut ui = DockUiState::new();
        settle(&mut ui, &model, &theme, size, 180);
        let rest = scene(&ui, &model, &theme, size);

        // Start dragging pinned item 0 over slot 3, then cancel (Escape / capture lost).
        let c0 = (rest.icons[0].rect.center_x(), rest.icons[0].rect.center_y());
        let c3 = (rest.icons[3].rect.center_x(), rest.icons[3].rect.center_y());
        assert!(ui.begin_drag(0, c0, model.items(), model.pinned_count(), true, &theme, size));
        ui.update_drag(c3, model.items(), model.pinned_count(), true, &theme, size);
        settle(&mut ui, &model, &theme, size, 60);
        assert!(ui.cancel_drag(model.items(), model.pinned_count(), true, &theme, size));
        assert!(!ui.is_dragging());
        assert!(ui.is_animating());
        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating());
        let restored = scene(&ui, &model, &theme, size);
        assert!((restored.icons[0].rect.center_x() - c0.0).abs() < 0.5);

        // Start dragging the unpinned app, then close its window mid-drag.
        let last = model.items().len() - 1;
        let cu = (restored.icons[last].rect.center_x(), restored.icons[last].rect.center_y());
        assert!(ui.begin_drag(last, cu, model.items(), model.pinned_count(), true, &theme, size));
        model.sync_windows(&[], 0);
        ui.update_targets(model.items(), model.pinned_count(), false, &theme, size);
        assert!(!ui.is_dragging());
        settle(&mut ui, &model, &theme, size, 240);
        assert!(!ui.is_animating());
    }

    #[test]
    fn utility_section_renders_multiple_separators_drop_swell_and_drag_to_trash_unpin() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size_with_utilities(
            model.items().len() + 1,
            model.utilities().len(),
            2,
            &theme,
            1920,
        );
        let mut ui = DockUiState::new();
        ui.set_utilities(model.utilities());
        settle(&mut ui, &model, &theme, size, 120);

        // Pinned + Trash -> 1 separator (before Trash).
        let pinned_only = scene(&ui, &model, &theme, size);
        assert_eq!(pinned_only.separators.len(), 1);
        let trash_slot = pinned_only.icons.last().expect("trash slot at far right");
        assert_eq!(trash_slot.utility_index, Some(0));
        assert_eq!(
            DockUiState::hit_test(&pinned_only, trash_slot.rect.center_x(), trash_slot.rect.center_y()),
            HitResult::Utility(0)
        );
        // Edge-of-screen hit reaches Trash too.
        assert_eq!(
            DockUiState::hit_test(&pinned_only, trash_slot.rect.center_x(), size.1 as f32 - 0.5),
            HitResult::Utility(0)
        );

        // Adding a running unpinned app -> 2 separators: [Pinned] | [Running] | [Trash].
        model.sync_windows(&[notes_window()], 0);
        settle(&mut ui, &model, &theme, size, 180);
        let with_running = scene(&ui, &model, &theme, size);
        assert_eq!(with_running.separators.len(), 2);
        assert!(with_running.separators[0].x < with_running.separators[1].x);

        // External file drag over Trash swells it and settles back to 0% idle on leave.
        ui.set_drop_hover_utility(Some(0));
        settle(&mut ui, &model, &theme, size, 180);
        let highlighted = scene(&ui, &model, &theme, size);
        let trash_hi = highlighted.icons.iter().find(|s| s.utility_index == Some(0)).unwrap();
        assert!(trash_hi.scale > 1.15 && trash_hi.drop_highlight > 0.9);
        assert!(!ui.is_animating());

        ui.set_drop_hover_utility(None);
        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating());

        // Dragging a pinned icon directly onto Trash triggers tear-off unpin and swells Trash.
        let rest2 = scene(&ui, &model, &theme, size);
        let c0 = (rest2.icons[0].rect.center_x(), rest2.icons[0].rect.center_y());
        let trash_c = rest2
            .icons
            .iter()
            .find(|s| s.utility_index == Some(0))
            .map(|s| (s.rect.center_x(), s.rect.center_y()))
            .unwrap();
        let target_id = model.items()[0].app_id.clone();
        assert!(ui.begin_drag(
            0,
            c0,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));
        ui.update_drag(
            trash_c,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert!(ui.is_drag_removing());
        settle(&mut ui, &model, &theme, size, 160);
        let over_trash = scene(&ui, &model, &theme, size);
        let trash_swollen = over_trash.icons.iter().find(|s| s.utility_index == Some(0)).unwrap();
        assert!(trash_swollen.drop_highlight > 0.8);

        let outcome = ui.finish_drag(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert_eq!(outcome, DockDragOutcome::Unpin { app_id: target_id });
        assert!(model.unpin_item(0));
        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating());
    }

    #[test]
    fn stacks_reorder_tear_off_and_never_trigger_trash_for_app_drag() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let dl = shell_core::PinnedStack::from_folder_path(r"C:\Users\Alex\Downloads").unwrap();
        let docs = shell_core::PinnedStack::from_folder_path(r"C:\Users\Alex\Documents").unwrap();
        assert!(model.pin_stack(dl.clone()));
        assert!(model.pin_stack(docs.clone()));

        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size_with_utilities(
            model.items().len(),
            model.utilities().len(),
            2,
            &theme,
            1920,
        );
        let mut ui = DockUiState::new();
        ui.set_utilities(model.utilities());
        settle(&mut ui, &model, &theme, size, 120);

        // Trash cannot be dragged; Stacks can.
        let rest = scene(&ui, &model, &theme, size);
        let stack0_c = rest
            .icons
            .iter()
            .find(|s| s.utility_index == Some(0))
            .map(|s| (s.rect.center_x(), s.rect.center_y()))
            .unwrap();
        let stack1_c = rest
            .icons
            .iter()
            .find(|s| s.utility_index == Some(1))
            .map(|s| (s.rect.center_x(), s.rect.center_y()))
            .unwrap();
        let trash_c = rest
            .icons
            .iter()
            .find(|s| s.utility_index == Some(2))
            .map(|s| (s.rect.center_x(), s.rect.center_y()))
            .unwrap();
        assert!(!ui.begin_utility_drag(
            2,
            trash_c,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));

        // Dragging a pinned app onto a Stack does NOT mark it as Trash remove.
        let app0_c = (rest.icons[0].rect.center_x(), rest.icons[0].rect.center_y());
        assert!(ui.begin_drag(
            0,
            app0_c,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));
        ui.update_drag(
            stack0_c,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert!(!ui.is_drag_removing());
        assert!(ui.cancel_drag(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));
        settle(&mut ui, &model, &theme, size, 180);

        // Drag Stack 0 onto Stack 1 -> MoveStack { to: 1 } and zero-idle settle.
        assert!(ui.begin_utility_drag(
            0,
            stack0_c,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));
        assert!(ui.is_dragging());
        ui.update_drag(
            stack1_c,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        settle(&mut ui, &model, &theme, size, 120);
        let outcome = ui.finish_drag(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert_eq!(
            outcome,
            DockDragOutcome::MoveStack {
                stack_id: dl.id.clone(),
                to: 1,
            }
        );
        assert!(model.move_stack(0, 1));
        ui.set_utilities(model.utilities());
        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating());

        // Drag Stack onto Trash -> swells Trash and UnpinStack.
        let rest2 = scene(&ui, &model, &theme, size);
        let s0 = rest2
            .icons
            .iter()
            .find(|s| s.utility_index == Some(0))
            .map(|s| (s.rect.center_x(), s.rect.center_y()))
            .unwrap();
        let tr = rest2
            .icons
            .iter()
            .find(|s| s.utility_index == Some(2))
            .map(|s| (s.rect.center_x(), s.rect.center_y()))
            .unwrap();
        assert!(ui.begin_utility_drag(
            0,
            s0,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        ));
        ui.update_drag(
            tr,
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        settle(&mut ui, &model, &theme, size, 120);
        assert!(ui.is_drag_removing());
        let over_tr = scene(&ui, &model, &theme, size);
        let trash_hi = over_tr
            .icons
            .iter()
            .find(|s| s.utility_index == Some(2))
            .unwrap();
        assert!(trash_hi.drop_highlight > 0.8);
        let unpin = ui.finish_drag(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert_eq!(
            unpin,
            DockDragOutcome::UnpinStack {
                stack_id: docs.id.clone(),
            }
        );
        assert!(model.unpin_stack(&docs.id));
        ui.set_utilities(model.utilities());
        settle(&mut ui, &model, &theme, size, 180);
        assert!(!ui.is_animating());
    }
}

#[cfg(test)]
mod motion_dump {
    use super::*;
    use shell_core::{DockConfig, DockModel};

    #[test]
    fn attention_bounce_completes_two_hops_and_settles_to_zero_idle() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        let size = DockUiState::required_canvas_size(
            model.items().len(),
            model.has_separator(),
            &theme,
            1920,
        );
        let mut ui = DockUiState::new();
        for _ in 0..120 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
        }
        assert!(!ui.is_animating());

        let rest_y = ui
            .build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size)
            .icons[0]
            .rect
            .y;
        ui.start_attention_bounce(0);
        assert!(ui.is_animating());
        let mut min_y = rest_y;
        let mut frames = 0;
        while ui.is_animating() && frames < 240 {
            ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, size);
            let y = ui
                .build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, size)
                .icons[0]
                .rect
                .y;
            min_y = min_y.min(y);
            frames += 1;
        }
        assert!(min_y < rest_y - 4.0, "attention bounce must lift the icon");
        assert!(!ui.is_animating(), "attention bounce must settle back to 0% idle");
    }

    #[test]
    fn left_and_right_dock_positions_layout_vertically_hit_edge_and_slide_off_edge() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let theme = DockTheme::light();
        for pos in [DockPosition::Left, DockPosition::Right] {
            let mut ui = DockUiState::new();
            ui.set_position(pos);
            let canvas = DockUiState::required_canvas_size_for_position(
                model.items().len(),
                model.utilities().len(),
                1,
                &theme,
                1080,
                pos,
            );
            assert!(canvas.1 > canvas.0, "{pos:?} canvas must be taller than wide");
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
            assert_eq!(rest.position, pos);
            assert!(rest.pill_rect.height > rest.pill_rect.width);
            assert!(rest.icons.len() >= 2);
            assert!(
                rest.icons[1].rect.y > rest.icons[0].rect.y,
                "{pos:?} icons stack top-to-bottom"
            );

            // Throwing pointer flush against the outer screen edge hits the icon beside it.
            let edge_x = if pos == DockPosition::Left {
                0.0
            } else {
                canvas.0 as f32 - 0.5
            };
            assert_eq!(
                DockUiState::hit_test(&rest, edge_x, rest.icons[0].rect.center_y()),
                HitResult::Item(0)
            );

            // Sliding off-edge pushes the pill completely past the left or right edge.
            let travel = rest.slide_travel();
            assert!(travel > rest.pill_rect.width);
            let mut gone = rest.clone();
            let (dx, dy) = gone.shift_off_edge(travel);
            assert_eq!(dy, 0.0);
            if pos == DockPosition::Left {
                assert!(dx < 0.0 && gone.pill_rect.right() <= 0.5);
            } else {
                assert!(dx > 0.0 && gone.pill_rect.x >= canvas.0 as f32 - 0.5);
            }
        }
    }

    #[test]
    fn hover_without_magnification_stays_zero_gpu_idle() {
        let model = DockModel::from_config(&DockConfig::default_windows_pins());
        let mut theme = DockTheme::light();
        theme.max_magnification = 1.0;
        let size = DockUiState::required_canvas_size(
            model.items().len(),
            model.has_separator(),
            &theme,
            1920,
        );
        let mut ui = DockUiState::new();
        for _ in 0..120 {
            ui.step(
                1.0 / 60.0,
                model.items(),
                model.pinned_count(),
                model.has_separator(),
                &theme,
                size,
            );
        }
        assert!(!ui.is_animating(), "dock must settle at rest");
        let scene = ui.build_scene(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        let icon = scene.icons[1].rect;
        ui.set_hover(Some((icon.center_x(), icon.center_y())));
        ui.update_targets(
            model.items(),
            model.pinned_count(),
            model.has_separator(),
            &theme,
            size,
        );
        assert_eq!(ui.hovered_index, Some(1));
        assert!(
            !ui.is_animating(),
            "hovering must not wake GPU animation when magnification is off"
        );
    }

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

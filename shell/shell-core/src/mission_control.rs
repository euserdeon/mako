//! Mission Control, App Exposé and the hot corners, without a window or a system call.
//!
//! - [`MissionControlPreferences`]: Settings → Desktop & Dock → Mission Control and Hot Corners.
//! - [`choose_expose_windows`]: which windows enter, and on which display each is shown.
//! - [`layout_expose`]: where each goes, in rows that keep the windows roughly where they were and
//!   never overlap, all of them at one scale (`group_by_app` puts an app's windows side by side).
//! - [`ExposeMotion`]: every window goes there from where it is on a spring and back again; the
//!   backdrop follows. It settles and asks for no frame once it is there.
//! - [`step_selection`] and [`reading_order`]: the arrow keys and Tab.
//! - [`corner_at`] and [`HotCornerWatch`]: a pointer that rests in a hard corner of a display.

use serde::{Deserialize, Serialize};

use crate::policy::should_show_in_dock;
use crate::window::{ScreenRect, WindowId, WindowInfo, display_name_from_exe, normalize_app_id};

// ---- Preferences ---------------------------------------------------------------------------

/// What a hot corner does when the pointer rests in it (`Settings → Desktop & Dock → Hot
/// Corners`), as macOS offers.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotCornerAction {
    #[default]
    Nothing,
    MissionControl,
    /// App Exposé of the app in front.
    AppWindows,
    /// Puts every window out of the way; a second time brings them back.
    Desktop,
    NotificationCenter,
    Launcher,
    LockScreen,
}

impl HotCornerAction {
    pub const ALL: [Self; 7] = [
        Self::Nothing,
        Self::MissionControl,
        Self::AppWindows,
        Self::Desktop,
        Self::NotificationCenter,
        Self::Launcher,
        Self::LockScreen,
    ];
}

/// The four corners of a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenCorner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl ScreenCorner {
    pub const ALL: [Self; 4] = [Self::TopLeft, Self::TopRight, Self::BottomLeft, Self::BottomRight];

    const fn is_left(self) -> bool {
        matches!(self, Self::TopLeft | Self::BottomLeft)
    }

    const fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopRight)
    }

    /// The pixel of `display` in this corner.
    const fn pixel(self, display: ScreenRect) -> (i32, i32) {
        (
            if self.is_left() { display.x } else { display.right() - 1 },
            if self.is_top() { display.y } else { display.bottom() - 1 },
        )
    }
}

/// What each corner does. All off by default.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotCorners {
    pub top_left: HotCornerAction,
    pub top_right: HotCornerAction,
    pub bottom_left: HotCornerAction,
    pub bottom_right: HotCornerAction,
}

impl HotCorners {
    pub const fn get(self, corner: ScreenCorner) -> HotCornerAction {
        match corner {
            ScreenCorner::TopLeft => self.top_left,
            ScreenCorner::TopRight => self.top_right,
            ScreenCorner::BottomLeft => self.bottom_left,
            ScreenCorner::BottomRight => self.bottom_right,
        }
    }

    pub const fn set(&mut self, corner: ScreenCorner, action: HotCornerAction) {
        match corner {
            ScreenCorner::TopLeft => self.top_left = action,
            ScreenCorner::TopRight => self.top_right = action,
            ScreenCorner::BottomLeft => self.bottom_left = action,
            ScreenCorner::BottomRight => self.bottom_right = action,
        }
    }

    /// Whether any corner does something: with none, nothing watches the pointer.
    pub fn any(self) -> bool {
        ScreenCorner::ALL
            .iter()
            .any(|corner| self.get(*corner) != HotCornerAction::Nothing)
    }
}

/// The keys that open Mission Control and App Exposé.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissionControlKeys {
    /// `Ctrl+↑` and `Ctrl+↓`, as on the Mac.
    #[default]
    CtrlArrows,
    /// `Ctrl+Win+↑` and `Ctrl+Win+↓`, which no app uses.
    CtrlWinArrows,
    /// `F3` and `Ctrl+F3`, the Mac's Mission Control key.
    FunctionKey,
    /// No key of its own.
    Off,
}

impl MissionControlKeys {
    pub const ALL: [Self; 4] = [Self::CtrlArrows, Self::CtrlWinArrows, Self::FunctionKey, Self::Off];
}

/// `Settings → Desktop & Dock → Mission Control` and `Hot Corners`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MissionControlPreferences {
    /// "Group windows by application".
    pub group_by_app: bool,
    pub keys: MissionControlKeys,
    /// `Win+Tab` opens Mission Control in place of Windows' Task View.
    pub win_tab: bool,
    pub hot_corners: HotCorners,
}

// ---- Geometry ------------------------------------------------------------------------------

/// A rectangle in screen pixels, with fractions while it moves.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct ExposeRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl ExposeRect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn from_screen(rect: ScreenRect) -> Self {
        Self::new(rect.x as f32, rect.y as f32, rect.width as f32, rect.height as f32)
    }

    pub fn right(self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(self) -> f32 {
        self.y + self.h
    }

    pub fn center(self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    pub fn contains(self, (px, py): (f32, f32)) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }

    /// Grown by `by` on every side, around its middle.
    pub fn grown(self, by: f32) -> Self {
        Self::new(self.x - by, self.y - by, self.w + by * 2.0, self.h + by * 2.0)
    }

    /// Scaled by `scale` around its middle.
    pub fn scaled(self, scale: f32) -> Self {
        let (cx, cy) = self.center();
        let (w, h) = (self.w * scale, self.h * scale);
        Self::new(cx - w * 0.5, cy - h * 0.5, w, h)
    }

    /// `t` of the way from `self` to `to` (past either end while a spring overshoots).
    pub fn lerp(self, to: Self, t: f32) -> Self {
        Self::new(
            self.x + (to.x - self.x) * t,
            self.y + (to.y - self.y) * t,
            self.w + (to.w - self.w) * t,
            self.h + (to.h - self.h) * t,
        )
    }

    /// Whole pixels, for the system.
    pub fn snapped(self) -> ScreenRect {
        let (left, top) = (self.x.round() as i32, self.y.round() as i32);
        let (right, bottom) = (self.right().round() as i32, self.bottom().round() as i32);
        ScreenRect::new(left, top, (right - left).max(1), (bottom - top).max(1))
    }
}

fn overlap_area(a: ScreenRect, b: ScreenRect) -> i64 {
    let w = (a.right().min(b.right()) - a.x.max(b.x)).max(0);
    let h = (a.bottom().min(b.bottom()) - a.y.max(b.y)).max(0);
    i64::from(w) * i64::from(h)
}

/// The display that holds most of `frame`, by its place in `displays`.
pub fn display_of(frame: ScreenRect, displays: &[ScreenRect]) -> Option<usize> {
    displays
        .iter()
        .enumerate()
        .map(|(index, display)| (index, overlap_area(frame, *display)))
        .filter(|(_, area)| *area > 0)
        .max_by_key(|(index, area)| (*area, std::cmp::Reverse(*index)))
        .map(|(index, _)| index)
}

// ---- Which windows ---------------------------------------------------------------------------

/// What opens: every window, or one app's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExposeScope {
    All,
    /// App Exposé, by the app's key (`WindowInfo::app_id`, lowercase).
    App(String),
}

impl ExposeScope {
    pub const fn is_app(&self) -> bool {
        matches!(self, Self::App(_))
    }
}

/// A window as it is now, for [`choose_expose_windows`]: what the tracker knows of it, where its
/// visible frame is (`None` when it has none) and its place from the front (0 is the frontmost).
#[derive(Debug, Clone, Copy)]
pub struct ExposeCandidate<'a> {
    pub info: &'a WindowInfo,
    pub frame: Option<ScreenRect>,
    pub z: usize,
}

/// A window that enters, on one display.
#[derive(Debug, Clone, PartialEq)]
pub struct ExposeWindow {
    pub id: WindowId,
    /// Its visible frame, where it is.
    pub frame: ScreenRect,
    /// The app it belongs to (lowercase key).
    pub app: String,
    /// What is written under it: its title, or its app's name when it has none.
    pub title: String,
    /// Its place from the front (0 is the frontmost).
    pub z: usize,
    pub minimized: bool,
}

/// The app key of a window, as the Dock and the switcher group them.
pub fn app_key(info: &WindowInfo) -> String {
    if info.app_id.trim().is_empty() {
        normalize_app_id(&info.exe_path, &info.title)
    } else {
        info.app_id.to_ascii_lowercase()
    }
}

/// The windows that enter, for each display of `displays` (the same order): those the Dock would
/// show, not minimized, with a frame, on the display holding most of them, front to back. In App
/// Exposé, only the app's, and its minimized windows too, which go in the row along the bottom of
/// the display the pointer is on (`home`).
///
/// A window that fills its display (full screen) enters like the others: Mako has no Spaces yet
/// to give it one of its own, and this is the way to reach it.
pub fn choose_expose_windows(
    candidates: &[ExposeCandidate<'_>],
    shell_pid: u32,
    displays: &[ScreenRect],
    home: usize,
    scope: &ExposeScope,
) -> Vec<Vec<ExposeWindow>> {
    let mut by_display: Vec<Vec<ExposeWindow>> = vec![Vec::new(); displays.len()];
    for candidate in candidates {
        let info = candidate.info;
        if !should_show_in_dock(info, shell_pid) {
            continue;
        }
        let app = app_key(info);
        if let ExposeScope::App(only) = scope
            && !only.eq_ignore_ascii_case(&app)
        {
            continue;
        }
        let title = if info.title.trim().is_empty() {
            display_name_from_exe(&info.exe_path, &info.title)
        } else {
            info.title.trim().to_string()
        };
        let minimized = info.is_minimized;
        let display = if minimized {
            if !scope.is_app() {
                continue;
            }
            Some(home)
        } else {
            candidate
                .frame
                .filter(|frame| !frame.is_empty())
                .and_then(|frame| display_of(frame, displays))
        };
        let Some(display) = display.filter(|index| *index < displays.len()) else {
            continue;
        };
        let frame = candidate.frame.filter(|frame| !frame.is_empty() && !minimized);
        by_display[display].push(ExposeWindow {
            id: info.id,
            frame: frame.unwrap_or_default(),
            app,
            title,
            z: candidate.z,
            minimized,
        });
    }
    for windows in &mut by_display {
        windows.sort_by_key(|window| (window.minimized, window.z));
    }
    by_display
}

// ---- Where each goes -------------------------------------------------------------------------

/// The room the windows are laid out in, in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExposeArea {
    /// Where the windows may go: the display, less its margins, the Dock and (later) the Spaces.
    pub rect: ExposeRect,
    /// Between two windows, across and down.
    pub gap: f32,
    /// Kept free under each row for the name of the window the pointer is on.
    pub caption: f32,
    /// The largest a window is drawn, as a share of its size (it never grows).
    pub max_scale: f32,
}

/// Where each of `windows` goes (in the same order) in `area`: in rows, from the top, each row
/// from the left, at one scale for all of them, as large as fits. Without `group_by_app` a window
/// goes in the row and place nearest where it is; with it, an app's windows go side by side, the
/// apps in the order of their frontmost window.
pub fn layout_expose(windows: &[ExposeWindow], area: ExposeArea, group_by_app: bool) -> Vec<ExposeRect> {
    let n = windows.len();
    if n == 0 {
        return Vec::new();
    }
    let sizes: Vec<(f32, f32)> = windows
        .iter()
        .map(|window| (window.frame.width.max(1) as f32, window.frame.height.max(1) as f32))
        .collect();
    let order = reading_sequence(windows, group_by_app);

    let mut best: Option<(f32, Vec<Vec<usize>>)> = None;
    for row_count in 1..=n {
        let rows = split_rows(&order, windows, row_count, group_by_app);
        let scale = fitting_scale(&rows, &sizes, area);
        // More rows only when they make the windows larger.
        if best.as_ref().is_none_or(|(kept, _)| scale > *kept * 1.0001) {
            best = Some((scale, rows));
        }
    }
    let Some((scale, rows)) = best else {
        return Vec::new();
    };

    let row_heights: Vec<f32> = rows
        .iter()
        .map(|row| row.iter().map(|&i| sizes[i].1 * scale).fold(0.0, f32::max))
        .collect();
    let total_h = row_heights.iter().sum::<f32>()
        + area.caption * rows.len() as f32
        + area.gap * (rows.len().saturating_sub(1)) as f32;
    let mut out = vec![ExposeRect::default(); n];
    let mut y = area.rect.y + ((area.rect.h - total_h) * 0.5).max(0.0);
    for (row, row_h) in rows.iter().zip(&row_heights) {
        let row_w = row.iter().map(|&i| sizes[i].0 * scale).sum::<f32>()
            + area.gap * row.len().saturating_sub(1) as f32;
        let mut x = area.rect.x + ((area.rect.w - row_w) * 0.5).max(0.0);
        for &i in row {
            let (w, h) = (sizes[i].0 * scale, sizes[i].1 * scale);
            out[i] = ExposeRect::new(x, y + (row_h - h) * 0.5, w, h);
            x += w + area.gap;
        }
        y += row_h + area.caption + area.gap;
    }
    out
}

/// The order the windows are laid out in, before they are cut into rows.
fn reading_sequence(windows: &[ExposeWindow], group_by_app: bool) -> Vec<usize> {
    let mut order: Vec<usize> = (0..windows.len()).collect();
    let center = |i: usize| ExposeRect::from_screen(windows[i].frame).center();
    if group_by_app {
        // Apps by their frontmost window, each app's windows from the left.
        let rank = |i: usize| {
            windows
                .iter()
                .filter(|other| other.app == windows[i].app)
                .map(|other| other.z)
                .min()
                .unwrap_or(usize::MAX)
        };
        order.sort_by(|&a, &b| {
            (rank(a), windows[a].app.as_str())
                .cmp(&(rank(b), windows[b].app.as_str()))
                .then(center(a).0.total_cmp(&center(b).0))
                .then(windows[a].z.cmp(&windows[b].z))
        });
    } else {
        order.sort_by(|&a, &b| {
            center(a)
                .1
                .total_cmp(&center(b).1)
                .then(center(a).0.total_cmp(&center(b).0))
                .then(windows[a].z.cmp(&windows[b].z))
        });
    }
    order
}

/// `order` cut into `row_count` rows as even as they go, each row from the left.
fn split_rows(
    order: &[usize],
    windows: &[ExposeWindow],
    row_count: usize,
    group_by_app: bool,
) -> Vec<Vec<usize>> {
    let n = order.len();
    let mut rows = Vec::with_capacity(row_count);
    let mut start = 0;
    for row in 0..row_count {
        let end = (n * (row + 1)).div_ceil(row_count).min(n);
        let mut cut: Vec<usize> = order[start..end].to_vec();
        if !group_by_app {
            cut.sort_by(|&a, &b| {
                let (ax, bx) = (
                    ExposeRect::from_screen(windows[a].frame).center().0,
                    ExposeRect::from_screen(windows[b].frame).center().0,
                );
                ax.total_cmp(&bx).then(windows[a].z.cmp(&windows[b].z))
            });
        }
        if !cut.is_empty() {
            rows.push(cut);
        }
        start = end;
    }
    rows
}

/// The largest scale at which `rows` fit in `area`.
fn fitting_scale(rows: &[Vec<usize>], sizes: &[(f32, f32)], area: ExposeArea) -> f32 {
    let rows_h: f32 = rows
        .iter()
        .map(|row| row.iter().map(|&i| sizes[i].1).fold(0.0, f32::max))
        .sum();
    let free_h = area.rect.h - area.caption * rows.len() as f32
        - area.gap * rows.len().saturating_sub(1) as f32;
    let mut scale = (free_h / rows_h.max(1.0)).min(area.max_scale);
    for row in rows {
        let row_w: f32 = row.iter().map(|&i| sizes[i].0).sum();
        let free_w = area.rect.w - area.gap * row.len().saturating_sub(1) as f32;
        scale = scale.min(free_w / row_w.max(1.0));
    }
    scale.max(0.01)
}

/// The row of minimized windows along the bottom of App Exposé: squares of `side` pixels,
/// `gap` apart, centred in `strip`, as many as fit (the rest are left out).
pub fn layout_minimized_row(count: usize, strip: ExposeRect, side: f32, gap: f32) -> Vec<ExposeRect> {
    if count == 0 || side <= 0.0 {
        return Vec::new();
    }
    let fits = (((strip.w + gap) / (side + gap)).floor() as usize).max(1);
    let shown = count.min(fits);
    let row_w = shown as f32 * side + (shown - 1) as f32 * gap;
    let x0 = strip.x + ((strip.w - row_w) * 0.5).max(0.0);
    let y = strip.y + ((strip.h - side) * 0.5).max(0.0);
    (0..shown)
        .map(|i| ExposeRect::new(x0 + i as f32 * (side + gap), y, side, side))
        .collect()
}

// ---- Keyboard --------------------------------------------------------------------------------

/// An arrow key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowKey {
    Left,
    Right,
    Up,
    Down,
}

/// The window an arrow key goes to from `from`: the nearest whose middle lies that way, the
/// distance across the way counting double. `None` at the edge. With nothing chosen yet, the
/// first in reading order.
pub fn step_selection(rects: &[ExposeRect], from: Option<usize>, key: ArrowKey) -> Option<usize> {
    let Some(from) = from.filter(|i| *i < rects.len()) else {
        return reading_order(rects).first().copied();
    };
    let (fx, fy) = rects[from].center();
    rects
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != from)
        .filter_map(|(i, rect)| {
            let (x, y) = rect.center();
            let (dx, dy) = (x - fx, y - fy);
            let (along, across) = match key {
                ArrowKey::Left => (-dx, dy),
                ArrowKey::Right => (dx, dy),
                ArrowKey::Up => (-dy, dx),
                ArrowKey::Down => (dy, dx),
            };
            (along > 1.0).then_some((i, along + across.abs() * 2.0))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// The windows from the top left, row by row, as Tab goes through them: two windows are in one
/// row when their middles are less than half the smaller one's height apart.
pub fn reading_order(rects: &[ExposeRect]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..rects.len()).collect();
    order.sort_by(|&a, &b| rects[a].center().1.total_cmp(&rects[b].center().1));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let (_, cy) = rects[i].center();
        match rows.last_mut() {
            Some(row)
                if row.iter().all(|&j| {
                    (rects[j].center().1 - cy).abs() < rects[j].h.min(rects[i].h) * 0.5
                }) =>
            {
                row.push(i);
            }
            _ => rows.push(vec![i]),
        }
    }
    rows.into_iter()
        .flat_map(|mut row| {
            row.sort_by(|&a, &b| rects[a].x.total_cmp(&rects[b].x));
            row
        })
        .collect()
}

/// Tab (`back` for Shift+Tab) from `from`, round the ends.
pub fn tab_selection(rects: &[ExposeRect], from: Option<usize>, back: bool) -> Option<usize> {
    let order = reading_order(rects);
    if order.is_empty() {
        return None;
    }
    let at = from.and_then(|from| order.iter().position(|&i| i == from));
    let next = match (at, back) {
        (None, false) => 0,
        (None, true) => order.len() - 1,
        (Some(at), false) => (at + 1) % order.len(),
        (Some(at), true) => (at + order.len() - 1) % order.len(),
    };
    Some(order[next])
}

/// The window under `point`: the frontmost when they overlap (on the way), by `draw_order`, the
/// windows from the back to the front.
pub fn hit_expose(rects: &[ExposeRect], draw_order: &[usize], point: (f32, f32)) -> Option<usize> {
    draw_order
        .iter()
        .rev()
        .copied()
        .find(|&i| rects.get(i).is_some_and(|rect| rect.contains(point)))
}

// ---- Motion ----------------------------------------------------------------------------------

/// One value on a spring, which moves something `span` pixels (or levels) per unit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
    span: f32,
}

impl Spring {
    const fn at(value: f32, span: f32) -> Self {
        Self { value, velocity: 0.0, target: value, span }
    }

    /// There: under a third of a pixel off and barely moving, so its last frames are not spent
    /// on movements nobody sees.
    fn settled(&self) -> bool {
        let span = self.span.max(1.0);
        (self.value - self.target).abs() * span < SETTLE_PIXELS
            && self.velocity.abs() * span < SETTLE_PIXELS_PER_SECOND
    }

    fn step(&mut self, dt: f32, stiffness: f32, damping: f32) {
        if self.settled() {
            self.value = self.target;
            self.velocity = 0.0;
            return;
        }
        let substeps = ((dt / 0.004).ceil() as usize).clamp(1, 16);
        let h = dt / substeps as f32;
        for _ in 0..substeps {
            let accel = -stiffness * (self.value - self.target) - damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
        if self.settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// How the windows go out and back: viscous (damping ratio 0.86 at 21 rad/s), a little past the
/// grid and back, settled in about a third of a second.
const MOTION_STIFFNESS: f32 = 441.0;
const MOTION_DAMPING: f32 = 36.1;
/// Going back is firmer and quicker (damping ratio 0.92 at 26 rad/s): it lands without a tail, and
/// passes the window's own place by under half a pixel.
const RETURN_STIFFNESS: f32 = 676.0;
const RETURN_DAMPING: f32 = 47.8;
/// The window the pointer is on grows a little (`HOVER_GROWTH`), quickly and with a little give.
const HOVER_STIFFNESS: f32 = 900.0;
const HOVER_DAMPING: f32 = 48.0;
pub const HOVER_GROWTH: f32 = 0.025;
/// Within this much of the end, and this slow, it is there (as the glass's morphs settle).
const SETTLE_PIXELS: f32 = 0.3;
const SETTLE_PIXELS_PER_SECOND: f32 = 3.0;
/// The backdrop's opacity, in levels of 255.
const BACKDROP_LEVELS: f32 = 255.0;

/// How far a window goes on its way, in pixels: what a unit of its progress moves.
fn way_span(from: ExposeRect, to: ExposeRect) -> f32 {
    [to.x - from.x, to.y - from.y, to.right() - from.right(), to.bottom() - from.bottom()]
        .into_iter()
        .map(f32::abs)
        .fold(0.0, f32::max)
}

/// Whether the windows are going out to the grid, are there, or going back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExposePhase {
    Opening,
    Open,
    Closing,
    Closed,
}

/// The way of one window between its own place (`from`) and the grid (`to`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Way {
    from: ExposeRect,
    to: ExposeRect,
    /// 0 at its own place, 1 in the grid.
    progress: Spring,
    hover: Spring,
}

/// Every window's way out and back, and the backdrop's.
#[derive(Debug, Clone, PartialEq)]
pub struct ExposeMotion {
    ways: Vec<Way>,
    backdrop: Spring,
    phase: ExposePhase,
}

impl ExposeMotion {
    /// Each window at its own place (`from`), on its way to `to`.
    pub fn open(ways: &[(ExposeRect, ExposeRect)]) -> Self {
        Self {
            ways: ways
                .iter()
                .map(|&(from, to)| Way {
                    from,
                    to,
                    progress: Spring { target: 1.0, ..Spring::at(0.0, way_span(from, to)) },
                    hover: Spring::at(0.0, to.w.max(to.h) * HOVER_GROWTH),
                })
                .collect(),
            backdrop: Spring { target: 1.0, ..Spring::at(0.0, BACKDROP_LEVELS) },
            phase: ExposePhase::Opening,
        }
    }

    /// Opened at once, without its motion (reduced motion).
    pub fn snap_open(&mut self) {
        for way in &mut self.ways {
            way.progress = Spring::at(1.0, way.progress.span);
        }
        self.backdrop = Spring::at(1.0, BACKDROP_LEVELS);
        self.phase = ExposePhase::Open;
    }

    /// Every window back to its place.
    pub fn close(&mut self) {
        for way in &mut self.ways {
            way.progress.target = 0.0;
            way.hover.target = 0.0;
        }
        self.backdrop.target = 0.0;
        self.phase = ExposePhase::Closing;
    }

    /// Closed at once (reduced motion).
    pub fn snap_closed(&mut self) {
        for way in &mut self.ways {
            way.progress = Spring::at(0.0, way.progress.span);
            way.hover = Spring::at(0.0, way.hover.span);
        }
        self.backdrop = Spring::at(0.0, BACKDROP_LEVELS);
        self.phase = ExposePhase::Closed;
    }

    /// Window `index` goes to `to` from where it is now (the others moved or went away).
    pub fn retarget(&mut self, index: usize, to: ExposeRect) {
        if let Some(way) = self.ways.get_mut(index) {
            let now = way.from.lerp(way.to, way.progress.value);
            // The way starts again from where it is, at its pace.
            let speed = way.progress.velocity;
            way.from = now;
            way.to = to;
            way.progress = Spring { value: 0.0, velocity: speed, target: 1.0, span: way_span(now, to) };
            if self.phase == ExposePhase::Open {
                self.phase = ExposePhase::Opening;
            }
        }
    }

    /// The pointer is on `hovered`, or on none of them.
    pub fn set_hover(&mut self, hovered: Option<usize>) {
        if self.phase == ExposePhase::Closing || self.phase == ExposePhase::Closed {
            return;
        }
        for (i, way) in self.ways.iter_mut().enumerate() {
            way.hover.target = if Some(i) == hovered { 1.0 } else { 0.0 };
        }
    }

    pub const fn phase(&self) -> ExposePhase {
        self.phase
    }

    pub fn len(&self) -> usize {
        self.ways.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ways.is_empty()
    }

    /// Where window `index` is drawn now.
    pub fn rect(&self, index: usize) -> Option<ExposeRect> {
        let way = self.ways.get(index)?;
        let place = way.from.lerp(way.to, way.progress.value);
        Some(place.scaled(1.0 + HOVER_GROWTH * way.hover.value))
    }

    /// Where window `index` ends up in the grid.
    pub fn grid_rect(&self, index: usize) -> Option<ExposeRect> {
        self.ways.get(index).map(|way| way.to)
    }

    /// How far out the windows are, 0..=1, for what fades with them.
    pub fn backdrop(&self) -> f32 {
        self.backdrop.value.clamp(0.0, 1.0)
    }

    /// Whether every window is in the grid, so the pointer may pick one.
    pub fn is_open(&self) -> bool {
        self.phase == ExposePhase::Open
    }

    /// Whether it still moves: a frame is wanted only then.
    pub fn is_moving(&self) -> bool {
        matches!(self.phase, ExposePhase::Opening | ExposePhase::Closing)
            || !self.backdrop.settled()
            || self.ways.iter().any(|way| !way.progress.settled() || !way.hover.settled())
    }

    /// Steps it `dt` seconds. Returns whether it still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.05) } else { 0.0 };
        let closing = self.phase == ExposePhase::Closing;
        let (k, c) = if closing {
            (RETURN_STIFFNESS, RETURN_DAMPING)
        } else {
            (MOTION_STIFFNESS, MOTION_DAMPING)
        };
        for way in &mut self.ways {
            way.progress.step(dt, k, c);
            way.hover.step(dt, HOVER_STIFFNESS, HOVER_DAMPING);
        }
        self.backdrop.step(dt, k, c);
        let all_there = self.backdrop.settled() && self.ways.iter().all(|way| way.progress.settled());
        if all_there {
            self.phase = match self.phase {
                ExposePhase::Opening => ExposePhase::Open,
                ExposePhase::Closing => ExposePhase::Closed,
                other => other,
            };
        }
        self.is_moving()
    }
}

// ---- Hot corners -----------------------------------------------------------------------------

/// How near a corner the pointer has to be, in pixels from its last pixel: where a pushed pointer
/// stops, and no further, so a click near it is not taken.
pub const CORNER_REACH: i32 = 2;
/// How long the pointer rests in a corner before it acts: long enough that one passing through
/// it on its way to a button at the edge does not, short enough to feel at once.
pub const CORNER_DWELL_MS: u64 = 250;
/// How far the pointer goes from the corner before the corner can act again.
pub const CORNER_REARM: i32 = 40;

/// Whether the pixel at `(x, y)` is on a display.
fn on_a_display(x: i32, y: i32, displays: &[ScreenRect]) -> bool {
    displays.iter().any(|display| display.contains(x, y))
}

/// A corner where the pointer stops: past it, either way along the edges or across, there is no
/// display. Between two displays the pointer goes on, and the corner is none.
pub fn is_hard_corner(display: ScreenRect, corner: ScreenCorner, displays: &[ScreenRect]) -> bool {
    let (px, py) = corner.pixel(display);
    let out_x = if corner.is_left() { px - 1 } else { px + 1 };
    let out_y = if corner.is_top() { py - 1 } else { py + 1 };
    !on_a_display(out_x, py, displays)
        && !on_a_display(px, out_y, displays)
        && !on_a_display(out_x, out_y, displays)
}

/// The hard corner `point` is in, with the display it is of.
pub fn corner_at(point: (i32, i32), displays: &[ScreenRect]) -> Option<(usize, ScreenCorner)> {
    let (x, y) = point;
    for (index, display) in displays.iter().enumerate() {
        if !display.contains(x, y) {
            continue;
        }
        for corner in ScreenCorner::ALL {
            let (px, py) = corner.pixel(*display);
            if (x - px).abs() < CORNER_REACH
                && (y - py).abs() < CORNER_REACH
                && is_hard_corner(*display, corner, displays)
            {
                return Some((index, corner));
            }
        }
    }
    None
}

/// What [`HotCornerWatch`] asks for after the pointer moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CornerWatch {
    /// Nothing to do.
    Idle,
    /// The pointer came into a corner: look again in [`CORNER_DWELL_MS`].
    Wait,
    /// It left before: forget the look.
    Cancel,
}

/// Follows the pointer into and out of the hot corners: a corner acts once the pointer has
/// rested in it, never while a button is held (a drag going by), and again only once the pointer
/// has gone well away from it.
#[derive(Debug, Clone, Default)]
pub struct HotCornerWatch {
    corners: HotCorners,
    displays: Vec<ScreenRect>,
    /// The corner the pointer came into, when, and where that corner's pixel is.
    entered: Option<(ScreenCorner, u64, (i32, i32))>,
    /// A corner that acted: it waits for the pointer to go away.
    spent: Option<(i32, i32)>,
}

impl HotCornerWatch {
    pub fn new(corners: HotCorners, displays: Vec<ScreenRect>) -> Self {
        Self { corners, displays, entered: None, spent: None }
    }

    pub fn set_corners(&mut self, corners: HotCorners) {
        self.corners = corners;
        self.entered = None;
    }

    pub fn set_displays(&mut self, displays: Vec<ScreenRect>) {
        self.displays = displays;
        self.entered = None;
        self.spent = None;
    }

    /// Whether anything is watched.
    pub fn is_watching(&self) -> bool {
        self.corners.any() && !self.displays.is_empty()
    }

    /// The pointer is at `point` at `now_ms`, with a button held or not.
    pub fn moved(&mut self, point: (i32, i32), button_held: bool, now_ms: u64) -> CornerWatch {
        if let Some(spent) = self.spent
            && ((point.0 - spent.0).abs() > CORNER_REARM || (point.1 - spent.1).abs() > CORNER_REARM)
        {
            self.spent = None;
        }
        let corner = corner_at(point, &self.displays)
            .filter(|(_, corner)| self.corners.get(*corner) != HotCornerAction::Nothing)
            .filter(|_| !button_held && self.spent.is_none());
        match (corner, self.entered) {
            (Some((display, corner)), None) => {
                let pixel = corner.pixel(self.displays[display]);
                self.entered = Some((corner, now_ms, pixel));
                CornerWatch::Wait
            }
            (Some((_, corner)), Some((was, ..))) if corner == was => CornerWatch::Idle,
            (Some((display, corner)), Some(_)) => {
                let pixel = corner.pixel(self.displays[display]);
                self.entered = Some((corner, now_ms, pixel));
                CornerWatch::Wait
            }
            (None, Some(_)) => {
                self.entered = None;
                CornerWatch::Cancel
            }
            (None, None) => CornerWatch::Idle,
        }
    }

    /// The look [`CornerWatch::Wait`] asked for, at `now_ms` with the pointer at `point`: the
    /// corner's action when the pointer is still in that corner and has rested there long enough.
    pub fn due(&mut self, point: (i32, i32), button_held: bool, now_ms: u64) -> Option<(ScreenCorner, HotCornerAction)> {
        let (corner, since, pixel) = self.entered?;
        let still = corner_at(point, &self.displays).is_some_and(|(_, at)| at == corner);
        if !still || button_held {
            self.entered = None;
            return None;
        }
        if now_ms.saturating_sub(since) < CORNER_DWELL_MS {
            return None;
        }
        self.entered = None;
        self.spent = Some(pixel);
        Some((corner, self.corners.get(corner)))
    }

    /// How long until the look is due, from `now_ms`.
    pub fn wait_ms(&self, now_ms: u64) -> Option<u64> {
        self.entered
            .map(|(_, since, _)| CORNER_DWELL_MS.saturating_sub(now_ms.saturating_sub(since)))
    }
}

// ---- Desktop (windows out of the way) --------------------------------------------------------

/// The windows a hot corner put out of the way, to bring back the next time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopPeek {
    /// Front to back.
    put_away: Vec<WindowId>,
}

/// What [`DesktopPeek::toggle`] asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PeekStep {
    /// Minimize these (front to back).
    PutAway(Vec<WindowId>),
    /// Bring these back, back to front, so the frontmost ends in front.
    BringBack(Vec<WindowId>),
}

impl DesktopPeek {
    /// The windows that show now are `shown` (front to back, those the Dock shows); of the ones it
    /// put away, `still_minimized` still are. A second time brings back those still put away;
    /// when the user brought them all back already, it puts away again.
    pub fn toggle(&mut self, shown: &[WindowId], still_minimized: &[WindowId]) -> PeekStep {
        let back: Vec<WindowId> = self
            .put_away
            .iter()
            .rev()
            .copied()
            .filter(|id| still_minimized.contains(id))
            .collect();
        self.put_away.clear();
        if back.is_empty() {
            self.put_away = shown.to_vec();
            PeekStep::PutAway(shown.to_vec())
        } else {
            PeekStep::BringBack(back)
        }
    }

    /// Whether it holds windows to bring back.
    pub fn is_peeking(&self) -> bool {
        !self.put_away.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: u64, app: &str, title: &str) -> WindowInfo {
        WindowInfo {
            id: WindowId(id),
            title: title.into(),
            exe_path: format!("C:\\Apps\\{app}.exe"),
            app_id: app.into(),
            class_name: "AppWindow".into(),
            pid: 100 + id as u32,
            is_visible: true,
            is_minimized: false,
            is_focused: false,
            is_tool_window: false,
            is_app_window: true,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        }
    }

    fn window(id: u64, app: &str, frame: ScreenRect, z: usize) -> ExposeWindow {
        ExposeWindow {
            id: WindowId(id),
            frame,
            app: app.into(),
            title: format!("w{id}"),
            z,
            minimized: false,
        }
    }

    const HD: ScreenRect = ScreenRect::new(0, 0, 1920, 1080);
    const LEFT: ScreenRect = ScreenRect::new(-1366, 312, 1366, 768);

    fn area() -> ExposeArea {
        ExposeArea {
            rect: ExposeRect::new(48.0, 64.0, 1824.0, 880.0),
            gap: 32.0,
            caption: 28.0,
            max_scale: 0.85,
        }
    }

    #[test]
    fn only_the_windows_the_dock_shows_enter_each_on_its_own_display() {
        let mut minimized = info(3, "notes", "Notes");
        minimized.is_minimized = true;
        let mut hidden = info(4, "tool", "Tool");
        hidden.is_visible = false;
        let ours = WindowInfo { pid: 7, ..info(5, "mako", "Mako") };
        let infos = [info(1, "web", "Page"), info(2, "code", "Editor"), minimized, hidden, ours];
        let frames = [
            Some(ScreenRect::new(100, 100, 800, 600)),
            Some(ScreenRect::new(-1200, 400, 700, 500)),
            None,
            Some(ScreenRect::new(0, 0, 10, 10)),
            Some(ScreenRect::new(0, 0, 400, 400)),
        ];
        let candidates: Vec<ExposeCandidate<'_>> = infos
            .iter()
            .zip(frames)
            .enumerate()
            .map(|(z, (info, frame))| ExposeCandidate { info, frame, z })
            .collect();
        let chosen = choose_expose_windows(&candidates, 7, &[HD, LEFT], 0, &ExposeScope::All);
        assert_eq!(chosen[0].iter().map(|w| w.id).collect::<Vec<_>>(), vec![WindowId(1)]);
        assert_eq!(chosen[1].iter().map(|w| w.id).collect::<Vec<_>>(), vec![WindowId(2)]);

        // App Exposé: the app's own only, its minimized ones on the pointer's display, last.
        let mut more = info(6, "notes", "Notes 2");
        more.is_minimized = false;
        let infos = [infos[2].clone(), more, infos[0].clone()];
        let candidates: Vec<ExposeCandidate<'_>> = infos
            .iter()
            .enumerate()
            .map(|(z, info)| ExposeCandidate {
                info,
                frame: (!info.is_minimized).then_some(ScreenRect::new(-1000, 500, 600, 400)),
                z,
            })
            .collect();
        let app = ExposeScope::App("NOTES".into());
        let chosen = choose_expose_windows(&candidates, 7, &[HD, LEFT], 0, &app);
        assert!(chosen[0].iter().all(|w| w.minimized && w.id == WindowId(3)));
        assert_eq!(chosen[1].len(), 1);
        assert_eq!(chosen[1][0].id, WindowId(6));
    }

    #[test]
    fn the_grid_never_overlaps_stays_in_its_room_and_keeps_every_shape() {
        for count in 1..=14 {
            let windows: Vec<ExposeWindow> = (0..count)
                .map(|i| {
                    let frame = ScreenRect::new(
                        (i as i32 * 137) % 1300,
                        (i as i32 * 89) % 600,
                        400 + (i as i32 * 53) % 900,
                        300 + (i as i32 * 71) % 500,
                    );
                    window(i as u64, if i % 3 == 0 { "a" } else { "b" }, frame, i)
                })
                .collect();
            for group in [false, true] {
                let rects = layout_expose(&windows, area(), group);
                assert_eq!(rects.len(), count);
                for (i, rect) in rects.iter().enumerate() {
                    let room = area().rect;
                    assert!(rect.x >= room.x - 0.01 && rect.right() <= room.right() + 0.01, "{count} {i}");
                    assert!(rect.y >= room.y - 0.01 && rect.bottom() <= room.bottom() + 0.01, "{count} {i}");
                    let (fw, fh) = (windows[i].frame.width as f32, windows[i].frame.height as f32);
                    assert!((rect.w / rect.h - fw / fh).abs() < 0.001, "shape {count} {i}");
                    assert!(rect.w <= fw * area().max_scale + 0.01, "never grows {count} {i}");
                    for (j, other) in rects.iter().enumerate().skip(i + 1) {
                        assert!(!rect.grown(area().gap * 0.49).overlaps(other.grown(area().gap * 0.49)), "{count}: {i} and {j}");
                    }
                }
                // One scale for all.
                let scale = rects[0].w / windows[0].frame.width as f32;
                for (rect, window) in rects.iter().zip(&windows) {
                    assert!((rect.w / window.frame.width as f32 - scale).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn windows_keep_their_places_and_an_apps_windows_go_together() {
        // Two side by side, one under them.
        let windows = vec![
            window(1, "a", ScreenRect::new(1000, 50, 800, 500), 0),
            window(2, "b", ScreenRect::new(50, 60, 800, 500), 1),
            window(3, "a", ScreenRect::new(500, 600, 800, 400), 2),
        ];
        let rects = layout_expose(&windows, area(), false);
        assert!(rects[1].x < rects[0].x, "left stays left");
        assert!(rects[2].y > rects[0].y && rects[2].y > rects[1].y, "below stays below");

        let grouped = layout_expose(&windows, area(), true);
        let order = reading_order(&grouped);
        let apps: Vec<&str> = order.iter().map(|&i| windows[i].app.as_str()).collect();
        assert_eq!(apps, vec!["a", "a", "b"], "the front app's windows first, together");
    }

    #[test]
    fn a_single_window_is_shrunk_into_the_room_in_the_middle() {
        let windows = vec![window(1, "a", HD, 0)];
        let rects = layout_expose(&windows, area(), false);
        let (cx, _) = rects[0].center();
        assert!((cx - area().rect.center().0).abs() < 0.5);
        assert!(rects[0].w < 1920.0 * 0.86);
    }

    #[test]
    fn the_windows_go_out_from_where_they_are_and_come_back_and_then_stop() {
        let from = ExposeRect::new(100.0, 100.0, 800.0, 600.0);
        let to = ExposeRect::new(400.0, 300.0, 400.0, 300.0);
        let mut motion = ExposeMotion::open(&[(from, to)]);
        assert_eq!(motion.rect(0), Some(from), "it starts where the window is");
        assert_eq!(motion.backdrop(), 0.0);
        let mut frames = 0;
        let mut farthest = 0.0f32;
        while motion.step(1.0 / 120.0) {
            frames += 1;
            farthest = farthest.max(motion.rect(0).unwrap().x);
            assert!(frames < 240, "it settles");
        }
        assert!(motion.is_open());
        assert_eq!(motion.rect(0), Some(to));
        assert_eq!(motion.backdrop(), 1.0);
        assert!((20..90).contains(&frames), "about a third of a second at 120 Hz: {frames}");
        assert!(farthest > to.x && farthest < to.x + 0.05 * (to.x - from.x), "a little past, no more");
        assert!(!motion.step(1.0 / 120.0), "no frame once there");

        motion.close();
        let mut frames = 0;
        while motion.step(1.0 / 120.0) {
            frames += 1;
            let rect = motion.rect(0).unwrap();
            assert!(rect.x >= from.x - 0.5, "back never passes its place by a pixel");
            assert!(frames < 240);
        }
        assert_eq!(motion.phase(), ExposePhase::Closed);
        assert_eq!(motion.rect(0), Some(from));
        assert_eq!(motion.backdrop(), 0.0);
        assert!(!motion.is_moving());
    }

    #[test]
    fn closing_halfway_goes_back_from_where_it_is() {
        let from = ExposeRect::new(0.0, 0.0, 1000.0, 800.0);
        let to = ExposeRect::new(500.0, 400.0, 500.0, 400.0);
        let mut motion = ExposeMotion::open(&[(from, to)]);
        for _ in 0..6 {
            motion.step(1.0 / 120.0);
        }
        let midway = motion.rect(0).unwrap();
        motion.close();
        motion.step(1.0 / 120.0);
        let next = motion.rect(0).unwrap();
        assert!((next.x - midway.x).abs() < 40.0, "no jump");
        while motion.step(1.0 / 120.0) {}
        assert_eq!(motion.rect(0), Some(from));
    }

    #[test]
    fn the_hovered_window_grows_a_little_and_settles() {
        let to = ExposeRect::new(100.0, 100.0, 400.0, 300.0);
        let mut motion = ExposeMotion::open(&[(to, to)]);
        motion.snap_open();
        motion.set_hover(Some(0));
        while motion.step(1.0 / 120.0) {}
        let grown = motion.rect(0).unwrap();
        assert!((grown.w - 400.0 * (1.0 + HOVER_GROWTH)).abs() < 0.5);
        assert_eq!(grown.center(), to.center());
        motion.set_hover(None);
        while motion.step(1.0 / 120.0) {}
        assert_eq!(motion.rect(0), Some(to));
    }

    #[test]
    fn arrows_and_tab_go_through_the_grid() {
        // 0 1
        // 2 3
        let rects = [
            ExposeRect::new(0.0, 0.0, 100.0, 80.0),
            ExposeRect::new(200.0, 10.0, 100.0, 80.0),
            ExposeRect::new(0.0, 200.0, 100.0, 80.0),
            ExposeRect::new(220.0, 190.0, 100.0, 80.0),
        ];
        assert_eq!(step_selection(&rects, None, ArrowKey::Down), Some(0));
        assert_eq!(step_selection(&rects, Some(0), ArrowKey::Right), Some(1));
        assert_eq!(step_selection(&rects, Some(0), ArrowKey::Down), Some(2));
        assert_eq!(step_selection(&rects, Some(1), ArrowKey::Down), Some(3));
        assert_eq!(step_selection(&rects, Some(3), ArrowKey::Left), Some(2));
        assert_eq!(step_selection(&rects, Some(0), ArrowKey::Left), None, "edge");
        assert_eq!(reading_order(&rects), vec![0, 1, 2, 3]);
        assert_eq!(tab_selection(&rects, Some(3), false), Some(0), "round the end");
        assert_eq!(tab_selection(&rects, Some(0), true), Some(3));
        assert_eq!(tab_selection(&[], None, false), None);
        assert_eq!(hit_expose(&rects, &[0, 1, 2, 3], (250.0, 50.0)), Some(1));
        assert_eq!(hit_expose(&rects, &[0, 1, 2, 3], (150.0, 150.0)), None);
    }

    #[test]
    fn hot_corners_are_the_hard_corners_of_the_displays() {
        let displays = [HD, LEFT];
        // The right display's bottom left goes on into the left one: not a corner. Its top left is
        // above the left display, where the pointer stops.
        assert!(is_hard_corner(HD, ScreenCorner::TopLeft, &displays));
        assert!(!is_hard_corner(HD, ScreenCorner::BottomLeft, &displays));
        assert!(is_hard_corner(HD, ScreenCorner::TopRight, &displays));
        assert!(is_hard_corner(HD, ScreenCorner::BottomRight, &displays));
        // Both right corners of the left display go on into the right one.
        assert!(!is_hard_corner(LEFT, ScreenCorner::TopRight, &displays));
        assert!(!is_hard_corner(LEFT, ScreenCorner::BottomRight, &displays));
        assert!(is_hard_corner(LEFT, ScreenCorner::TopLeft, &displays));
        assert!(is_hard_corner(LEFT, ScreenCorner::BottomLeft, &displays));
        assert_eq!(corner_at((1919, 0), &displays), Some((0, ScreenCorner::TopRight)));
        assert_eq!(corner_at((1918, 1), &displays), Some((0, ScreenCorner::TopRight)));
        assert_eq!(corner_at((1917, 0), &displays), None, "a step in from the corner");
        assert_eq!(corner_at((-1366, 1079), &displays), Some((1, ScreenCorner::BottomLeft)));
        assert_eq!(corner_at((0, 1079), &displays), None);
        assert_eq!(corner_at((0, 0), &displays), Some((0, ScreenCorner::TopLeft)));
    }

    #[test]
    fn a_corner_acts_after_the_pointer_rests_once_until_it_goes_away() {
        let corners = HotCorners { top_right: HotCornerAction::MissionControl, ..Default::default() };
        let mut watch = HotCornerWatch::new(corners, vec![HD]);
        assert!(watch.is_watching());
        assert_eq!(watch.moved((1000, 500), false, 0), CornerWatch::Idle);
        assert_eq!(watch.moved((1919, 0), false, 10), CornerWatch::Wait);
        assert_eq!(watch.wait_ms(10), Some(CORNER_DWELL_MS));
        assert_eq!(watch.due((1919, 0), false, 100), None, "not yet");
        assert_eq!(
            watch.due((1919, 0), false, 10 + CORNER_DWELL_MS),
            Some((ScreenCorner::TopRight, HotCornerAction::MissionControl))
        );
        // Spent until it goes well away.
        assert_eq!(watch.moved((1910, 5), false, 400), CornerWatch::Idle);
        assert_eq!(watch.moved((1919, 0), false, 450), CornerWatch::Idle);
        assert_eq!(watch.moved((1700, 300), false, 500), CornerWatch::Idle);
        assert_eq!(watch.moved((1919, 0), false, 600), CornerWatch::Wait);

        // Passing through, or with a button held (a drag), it does nothing.
        let mut watch = HotCornerWatch::new(corners, vec![HD]);
        assert_eq!(watch.moved((1919, 0), false, 0), CornerWatch::Wait);
        assert_eq!(watch.moved((1900, 20), false, 50), CornerWatch::Cancel);
        assert_eq!(watch.due((1900, 20), false, 400), None);
        assert_eq!(watch.moved((1919, 0), true, 500), CornerWatch::Idle);
        // A corner that does nothing is never watched.
        assert_eq!(watch.moved((1919, 1079), false, 600), CornerWatch::Idle);
        assert!(!HotCornerWatch::new(HotCorners::default(), vec![HD]).is_watching());
    }

    #[test]
    fn the_desktop_corner_puts_away_and_brings_back() {
        let mut peek = DesktopPeek::default();
        let shown = [WindowId(1), WindowId(2), WindowId(3)];
        assert_eq!(peek.toggle(&shown, &[]), PeekStep::PutAway(shown.to_vec()));
        assert!(peek.is_peeking());
        // The user brought one back by hand: the others come back, the frontmost last.
        assert_eq!(
            peek.toggle(&[WindowId(2)], &[WindowId(1), WindowId(3)]),
            PeekStep::BringBack(vec![WindowId(3), WindowId(1)])
        );
        assert!(!peek.is_peeking());
        // All brought back by hand already: it puts them away again.
        peek.toggle(&shown, &[]);
        assert_eq!(peek.toggle(&shown, &[]), PeekStep::PutAway(shown.to_vec()));
    }

    #[test]
    fn the_minimized_row_is_centred_and_never_wider_than_its_strip() {
        let strip = ExposeRect::new(0.0, 900.0, 1000.0, 120.0);
        let row = layout_minimized_row(3, strip, 100.0, 20.0);
        assert_eq!(row.len(), 3);
        assert!((row[0].x - (1000.0 - 340.0) / 2.0).abs() < 0.01);
        assert_eq!(layout_minimized_row(50, strip, 100.0, 20.0).len(), 8);
        assert!(layout_minimized_row(0, strip, 100.0, 20.0).is_empty());
    }

    #[test]
    fn old_settings_files_load_with_everything_off() {
        let prefs: MissionControlPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(prefs, MissionControlPreferences::default());
        assert!(!prefs.hot_corners.any());
        assert_eq!(prefs.keys, MissionControlKeys::CtrlArrows);
        let mut set = prefs;
        set.group_by_app = true;
        set.hot_corners.set(ScreenCorner::BottomLeft, HotCornerAction::LockScreen);
        let json = serde_json::to_string(&set).unwrap();
        assert_eq!(serde_json::from_str::<MissionControlPreferences>(&json).unwrap(), set);
        let partial: MissionControlPreferences =
            serde_json::from_str(r#"{"hot_corners":{"top_left":"launcher"}}"#).unwrap();
        assert_eq!(partial.hot_corners.top_left, HotCornerAction::Launcher);
        assert_eq!(partial.hot_corners.top_right, HotCornerAction::Nothing);
    }
}

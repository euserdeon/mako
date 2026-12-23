//! Pure window-tiling layout engine and pre-tile restore history.
//!
//! Zero OS or windowing dependencies: computes exact pixel rectangles for halves, thirds,
//! two-thirds, quarters, center, maximize, restore, and cross-monitor moves.

use std::collections::VecDeque;

use crate::window::{ScreenRect, WindowId};

/// Standard global tiling actions exposed via `Ctrl+Alt+...` shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TileAction {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    LeftThird,
    CenterThird,
    RightThird,
    LeftTwoThirds,
    RightTwoThirds,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
    Maximize,
    Restore,
    MoveNextMonitor,
    MovePrevMonitor,
}

impl TileAction {
    pub const ALL: [Self; 18] = [
        Self::LeftHalf,
        Self::RightHalf,
        Self::TopHalf,
        Self::BottomHalf,
        Self::LeftThird,
        Self::CenterThird,
        Self::RightThird,
        Self::LeftTwoThirds,
        Self::RightTwoThirds,
        Self::TopLeft,
        Self::TopRight,
        Self::BottomLeft,
        Self::BottomRight,
        Self::Center,
        Self::Maximize,
        Self::Restore,
        Self::MoveNextMonitor,
        Self::MovePrevMonitor,
    ];

    pub const fn hotkey_offset(self) -> usize {
        self as usize
    }

    pub const fn from_hotkey_offset(offset: usize) -> Option<Self> {
        if offset < Self::ALL.len() {
            Some(Self::ALL[offset])
        } else {
            None
        }
    }
}

/// Computes the destination rectangle for `action` inside `work_area` with uniform `gap_px`
/// outer & inner spacing.
pub fn compute_tile_rect(
    action: TileAction,
    work_area: ScreenRect,
    current_rect: ScreenRect,
    gap_px: i32,
) -> ScreenRect {
    let g = gap_px.max(0);
    let inner_x = work_area.x + g;
    let inner_y = work_area.y + g;
    let inner_w = (work_area.width - g * 2).max(160);
    let inner_h = (work_area.height - g * 2).max(120);

    let half_w = (inner_w - g) / 2;
    let right_half_x = inner_x + half_w + g;
    let right_half_w = inner_x + inner_w - right_half_x;

    let half_h = (inner_h - g) / 2;
    let bottom_half_y = inner_y + half_h + g;
    let bottom_half_h = inner_y + inner_h - bottom_half_y;

    let third_w = (inner_w - g * 2) / 3;
    let mid_third_x = inner_x + third_w + g;
    let right_third_x = mid_third_x + third_w + g;
    let right_third_w = inner_x + inner_w - right_third_x;

    match action {
        TileAction::LeftHalf => ScreenRect::new(inner_x, inner_y, half_w, inner_h),
        TileAction::RightHalf => ScreenRect::new(right_half_x, inner_y, right_half_w, inner_h),
        TileAction::TopHalf => ScreenRect::new(inner_x, inner_y, inner_w, half_h),
        TileAction::BottomHalf => ScreenRect::new(inner_x, bottom_half_y, inner_w, bottom_half_h),
        TileAction::LeftThird => ScreenRect::new(inner_x, inner_y, third_w, inner_h),
        TileAction::CenterThird => ScreenRect::new(mid_third_x, inner_y, third_w, inner_h),
        TileAction::RightThird => ScreenRect::new(right_third_x, inner_y, right_third_w, inner_h),
        TileAction::LeftTwoThirds => {
            ScreenRect::new(inner_x, inner_y, third_w * 2 + g, inner_h)
        }
        TileAction::RightTwoThirds => {
            let w = inner_x + inner_w - mid_third_x;
            ScreenRect::new(mid_third_x, inner_y, w, inner_h)
        }
        TileAction::TopLeft => ScreenRect::new(inner_x, inner_y, half_w, half_h),
        TileAction::TopRight => ScreenRect::new(right_half_x, inner_y, right_half_w, half_h),
        TileAction::BottomLeft => ScreenRect::new(inner_x, bottom_half_y, half_w, bottom_half_h),
        TileAction::BottomRight => {
            ScreenRect::new(right_half_x, bottom_half_y, right_half_w, bottom_half_h)
        }
        TileAction::Center => {
            // The window keeps its size, up to a share of the display that fits it (72% wide
            // and 78% high): on a small display a large window is brought down to it.
            let inner = ScreenRect::new(inner_x, inner_y, inner_w, inner_h);
            let (share_w, share_h) = crate::window_rules::mako_size(
                inner,
                crate::window_rules::WindowPreferences::DEFAULT_SIZE_PERCENT,
            );
            let w = if current_rect.width <= 120 {
                share_w
            } else {
                current_rect.width.min(share_w)
            };
            let h = if current_rect.height <= 120 {
                share_h
            } else {
                current_rect.height.min(share_h)
            };
            crate::window_rules::centered_in(inner, w, h)
        }
        TileAction::Maximize => work_area,
        TileAction::Restore => current_rect,
        TileAction::MoveNextMonitor | TileAction::MovePrevMonitor => current_rect,
    }
}

/// Transfers `current_rect` proportionally from `from_work` into `to_work`, clamping cleanly
/// inside the destination monitor's work area.
pub fn compute_cross_monitor_rect(
    current_rect: ScreenRect,
    from_work: ScreenRect,
    to_work: ScreenRect,
) -> ScreenRect {
    let fw = from_work.width.max(1) as f32;
    let fh = from_work.height.max(1) as f32;
    let tw = to_work.width.max(1) as f32;
    let th = to_work.height.max(1) as f32;

    let rx = (current_rect.x - from_work.x) as f32 / fw;
    let ry = (current_rect.y - from_work.y) as f32 / fh;
    let rw = current_rect.width as f32 / fw;
    let rh = current_rect.height as f32 / fh;

    let w = (rw * tw).round().clamp(160.0, tw) as i32;
    let h = (rh * th).round().clamp(120.0, th) as i32;
    let x = to_work.x + (rx * tw).round().clamp(0.0, (to_work.width - w).max(0) as f32) as i32;
    let y = to_work.y + (ry * th).round().clamp(0.0, (to_work.height - h).max(0) as f32) as i32;
    ScreenRect::new(x, y, w, h)
}

/// Bounded history remembering each window's pre-tile bounds so `TileAction::Restore` returns it
/// cleanly to where it lived before snapping.
#[derive(Debug, Clone, Default)]
pub struct TileHistory {
    entries: VecDeque<(WindowId, ScreenRect)>,
}

impl TileHistory {
    const MAX_ENTRIES: usize = 64;

    /// Records `rect` as `window`'s original un-tiled bounds if not already recorded.
    pub fn record_before_tile(&mut self, window: WindowId, rect: ScreenRect) {
        if self.entries.iter().any(|(id, _)| *id == window) {
            return;
        }
        if self.entries.len() >= Self::MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back((window, rect));
    }

    /// Removes and returns `window`'s original pre-tile bounds, if any.
    pub fn take_restore(&mut self, window: WindowId) -> Option<ScreenRect> {
        let pos = self.entries.iter().position(|(id, _)| *id == window)?;
        self.entries.remove(pos).map(|(_, rect)| rect)
    }

    pub fn forget(&mut self, window: WindowId) {
        self.entries.retain(|(id, _)| *id != window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: ScreenRect = ScreenRect::new(0, 28, 1920, 1052);
    const CUR: ScreenRect = ScreenRect::new(200, 140, 960, 680);

    #[test]
    fn halves_thirds_and_quarters_fit_work_area_without_overlap() {
        let gap = 8;
        let left = compute_tile_rect(TileAction::LeftHalf, WORK, CUR, gap);
        let right = compute_tile_rect(TileAction::RightHalf, WORK, CUR, gap);
        assert_eq!(left.x, WORK.x + gap);
        assert_eq!(right.x, left.x + left.width + gap);
        assert_eq!(right.x + right.width, WORK.x + WORK.width - gap);

        let t1 = compute_tile_rect(TileAction::LeftThird, WORK, CUR, gap);
        let t2 = compute_tile_rect(TileAction::CenterThird, WORK, CUR, gap);
        let t3 = compute_tile_rect(TileAction::RightThird, WORK, CUR, gap);
        assert_eq!(t2.x, t1.x + t1.width + gap);
        assert_eq!(t3.x, t2.x + t2.width + gap);
        assert_eq!(t3.x + t3.width, WORK.x + WORK.width - gap);

        let two_l = compute_tile_rect(TileAction::LeftTwoThirds, WORK, CUR, gap);
        assert_eq!(two_l.x + two_l.width, t2.x + t2.width);

        let tl = compute_tile_rect(TileAction::TopLeft, WORK, CUR, gap);
        let br = compute_tile_rect(TileAction::BottomRight, WORK, CUR, gap);
        assert!(tl.x + tl.width + gap <= br.x);
        assert!(tl.y + tl.height + gap <= br.y);
    }

    #[test]
    fn center_preserves_size_unless_already_maximized_and_cross_monitor_scales() {
        let centered = compute_tile_rect(TileAction::Center, WORK, CUR, 8);
        assert_eq!((centered.width, centered.height), (CUR.width, CUR.height));

        let from_max = compute_tile_rect(TileAction::Center, WORK, WORK, 8);
        assert!(from_max.width < WORK.width && from_max.height < WORK.height);

        // On a small display a large window comes down to the share that fits it.
        let small = ScreenRect::new(0, 30, 1366, 738);
        let large = ScreenRect::new(20, 40, 1300, 700);
        let fitted = compute_tile_rect(TileAction::Center, small, large, 8);
        assert_eq!((fitted.width, fitted.height), (972, 563));

        let second = ScreenRect::new(1920, 28, 2560, 1412);
        let moved = compute_cross_monitor_rect(
            compute_tile_rect(TileAction::LeftHalf, WORK, CUR, 0),
            WORK,
            second,
        );
        assert_eq!(moved.x, second.x);
        assert_eq!(moved.width, second.width / 2);
        assert_eq!(moved.height, second.height);
    }

    #[test]
    fn tile_history_preserves_first_untiled_bounds_and_restores_once() {
        let mut hist = TileHistory::default();
        hist.record_before_tile(WindowId(7), CUR);
        // Subsequent re-tiling keeps the original pre-tile rect instead of overwriting it.
        hist.record_before_tile(WindowId(7), ScreenRect::new(0, 28, 960, 1052));
        assert_eq!(hist.take_restore(WindowId(7)), Some(CUR));
        assert_eq!(hist.take_restore(WindowId(7)), None);
    }

    #[test]
    fn every_tile_action_round_trips_hotkey_offset() {
        for action in TileAction::ALL {
            assert_eq!(TileAction::from_hotkey_offset(action.hotkey_offset()), Some(action));
        }
        assert_eq!(TileAction::from_hotkey_offset(TileAction::ALL.len()), None);
    }
}

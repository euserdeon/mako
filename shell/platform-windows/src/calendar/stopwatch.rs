//! The Stopwatch section: the readout, its two round buttons and the laps under them, where
//! they are and what the pointer is over; and which laps were the best and the worst. No
//! window in here.

use shell_core::calendar::{Stopwatch, StopwatchState};
use shell_ui::RectF;

use super::layout::pixels;

/// What a point of the Stopwatch section is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StopwatchHit {
    /// Lap while it runs, Reset while it is stopped.
    Left,
    /// Start or Stop.
    Right,
}

/// The best and the worst of the laps marked (their places among them, oldest first), once
/// there are two to compare.
pub(super) fn best_and_worst(laps: &[u64]) -> Option<(usize, usize)> {
    if laps.len() < 2 {
        return None;
    }
    let best = (0..laps.len()).min_by_key(|&index| laps[index])?;
    let worst = (0..laps.len()).max_by_key(|&index| laps[index])?;
    (laps[best] != laps[worst]).then_some((best, worst))
}

/// Whether the stopwatch shows a lap under way: from start until it is reset.
pub(super) const fn has_current_lap(stopwatch: &Stopwatch) -> bool {
    !matches!(stopwatch.state, StopwatchState::Idle)
}

// Everything below is in DIPs.
const COLUMN_MAX_W: f32 = 560.0;
const READOUT_H: f32 = 104.0;
pub(super) const BUTTON: f32 = 78.0;
pub(super) const LAP_H: f32 = 44.0;

/// A lap's line: its number (from 1) and where it is; `current` is the one under way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LapRow {
    pub number: usize,
    pub rect: RectF,
    pub current: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct StopwatchLayout {
    pub readout: RectF,
    pub left: RectF,
    pub right: RectF,
    /// Whether the left button does anything (not at zero).
    pub left_enabled: bool,
    /// Where the laps scroll.
    pub laps: RectF,
    /// The lap under way, then the laps marked, newest first.
    pub rows: Vec<LapRow>,
    /// How far the laps can scroll, in DIPs.
    pub max_scroll: f32,
}

impl StopwatchLayout {
    /// In `area` (DIPs): `marked` laps, and the one under way when `current`, scrolled by
    /// `scroll` DIPs.
    pub fn new(area: RectF, marked: usize, current: bool, scroll: f32, scale: f32) -> Self {
        let px = |r: RectF| pixels(r, scale);
        let width = area.width.min(COLUMN_MAX_W);
        let x = area.x + ((area.width - width) * 0.5).round();
        let readout = RectF::new(x, area.y, width, READOUT_H);
        let buttons_y = readout.bottom() + 8.0;
        let left = RectF::new(x + 20.0, buttons_y, BUTTON, BUTTON);
        let right = RectF::new(x + width - 20.0 - BUTTON, buttons_y, BUTTON, BUTTON);
        let laps_top = buttons_y + BUTTON + 18.0;
        let laps = RectF::new(x, laps_top, width, (area.bottom() - laps_top).max(1.0));
        let count = marked + usize::from(current);
        let max_scroll = (count as f32 * LAP_H - laps.height).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let rows = (0..count)
            .map(|index| LapRow {
                number: count - index,
                rect: px(RectF::new(
                    x,
                    laps_top + index as f32 * LAP_H - scroll,
                    width,
                    LAP_H,
                )),
                current: current && index == 0,
            })
            .collect();
        Self {
            readout: px(readout),
            left: px(left),
            right: px(right),
            left_enabled: current,
            laps: px(laps),
            rows,
            max_scroll,
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<StopwatchHit> {
        let inside = |rect: RectF| {
            let (dx, dy) = (x - rect.center_x(), y - rect.center_y());
            dx * dx + dy * dy <= (rect.width * 0.5) * (rect.width * 0.5)
        };
        if self.left_enabled && inside(self.left) {
            Some(StopwatchHit::Left)
        } else if inside(self.right) {
            Some(StopwatchHit::Right)
        } else {
            None
        }
    }

    pub fn rect_of(&self, hit: StopwatchHit) -> RectF {
        match hit {
            StopwatchHit::Left => self.left,
            StopwatchHit::Right => self.right,
        }
    }

    /// What Tab walks through: the buttons that do something now.
    pub fn focus_order(&self) -> Vec<StopwatchHit> {
        if self.left_enabled {
            vec![StopwatchHit::Left, StopwatchHit::Right]
        } else {
            vec![StopwatchHit::Right]
        }
    }

    /// What changes while it runs: the readout and the lap under way.
    pub fn live_rect(&self) -> RectF {
        match self.rows.first().filter(|row| row.current) {
            Some(row) if row.rect.bottom() > self.laps.y && row.rect.y < self.laps.bottom() => {
                let bottom = row.rect.bottom().min(self.laps.bottom());
                RectF::new(
                    self.readout.x,
                    self.readout.y,
                    self.readout.width,
                    bottom - self.readout.y,
                )
            }
            _ => self.readout,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_and_the_worst_lap_need_two_that_differ() {
        assert_eq!(best_and_worst(&[]), None);
        assert_eq!(best_and_worst(&[1200]), None);
        assert_eq!(best_and_worst(&[1200, 1200]), None);
        assert_eq!(best_and_worst(&[1500, 900, 2100, 1000]), Some((1, 2)));
        let mut stopwatch = Stopwatch::default();
        assert!(!has_current_lap(&stopwatch));
        stopwatch.start(0);
        stopwatch.lap(1500);
        stopwatch.lap(2400);
        stopwatch.lap(4500);
        assert_eq!(best_and_worst(&stopwatch.lap_times()), Some((1, 2)));
        stopwatch.pause(5000);
        assert!(has_current_lap(&stopwatch));
    }

    #[test]
    fn the_buttons_are_round_and_the_laps_list_the_newest_first() {
        let area = RectF::new(240.0, 100.0, 760.0, 560.0);
        for scale in [1.0, 1.5, 2.0] {
            let layout = StopwatchLayout::new(area, 12, true, 0.0, scale);
            assert_eq!(layout.rows.len(), 13);
            assert!(layout.rows[0].current && layout.rows[0].number == 13);
            assert_eq!(layout.rows[12].number, 1);
            assert!(layout.max_scroll > 0.0);
            let left = layout.left;
            assert_eq!(
                layout.hit(left.center_x(), left.center_y()),
                Some(StopwatchHit::Left)
            );
            // The corner of the square is outside the circle.
            assert_eq!(layout.hit(left.x + 1.0, left.y + 1.0), None);
            let right = layout.right;
            assert_eq!(
                layout.hit(right.center_x(), right.center_y()),
                Some(StopwatchHit::Right)
            );
            assert!(layout.readout.bottom() <= left.y);
            assert!(layout.laps.y >= left.bottom());
            let live = layout.live_rect();
            assert!(
                live.y == layout.readout.y && live.bottom() >= layout.rows[0].rect.bottom() - 1.0
            );
            // Scrolled to its end, the first lap is at the bottom of the list.
            let end = StopwatchLayout::new(area, 12, true, f32::MAX, scale);
            assert!((end.rows[12].rect.bottom() - end.laps.bottom()).abs() <= 1.0);
            assert_eq!(
                end.live_rect(),
                end.readout,
                "the lap under way scrolled away"
            );
        }
        // At zero there are no laps and Reset does nothing.
        let zero = StopwatchLayout::new(area, 0, false, 0.0, 1.0);
        assert!(zero.rows.is_empty() && !zero.left_enabled);
        assert_eq!(zero.hit(zero.left.center_x(), zero.left.center_y()), None);
        assert_eq!(zero.focus_order(), [StopwatchHit::Right]);
    }
}

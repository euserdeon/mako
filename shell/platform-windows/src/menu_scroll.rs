//! Which part of a menu shows when it is taller than its display allows.
//!
//! As on the Mac: an arrow at the end where more rows are, and those scroll under the wheel, while
//! the pointer rests on the arrow, or as the keys reach them. Positions are from the top of the
//! first row.

use tidal_glass::math::{Spring1D, SpringParams};

const SPRING: SpringParams = SpringParams { stiffness: 520.0, damping: 44.0 };
/// How fast the rows go by with the pointer on an arrow, in rows a second.
const ROWS_PER_SECOND: f32 = 14.0;
/// How many rows a notch of the wheel is.
const ROWS_PER_NOTCH: f32 = 3.0;
/// Of a row, how much has to show for it to be read and chosen.
const READABLE: f32 = 0.9;
/// Of a row, how much shows when it is no more than a trace.
const FADES_FROM: f32 = 0.72;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum End {
    Top,
    Bottom,
}

pub(crate) struct MenuScroll {
    /// How tall the part that shows is.
    view: f32,
    /// How tall all the rows are.
    content: f32,
    row: f32,
    /// How tall an arrow is, once there is as much beyond it.
    arrow: f32,
    offset: Spring1D,
}

impl MenuScroll {
    pub(crate) fn new(view: f32, content: f32, row: f32) -> Self {
        Self { view, content, row, arrow: row * 0.8, offset: Spring1D::new(0.0) }
    }

    pub(crate) fn offset(&self) -> f32 {
        self.offset.value
    }

    pub(crate) fn scrolls(&self) -> bool {
        self.limit() > 0.5
    }

    fn limit(&self) -> f32 {
        (self.content - self.view).max(0.0)
    }

    /// How much of the arrow at `end` there is: it grows as the first rows go under it.
    pub(crate) fn arrow(&self, end: End) -> f32 {
        self.arrow_at(end, self.offset.value)
    }

    fn arrow_at(&self, end: End, offset: f32) -> f32 {
        let beyond = match end {
            End::Top => offset,
            End::Bottom => self.limit() - offset,
        };
        beyond.clamp(0.0, self.arrow)
    }

    /// How strongly the arrow at `end` shows, and where its middle is from the top of what shows.
    pub(crate) fn mark(&self, end: End) -> (f32, f32) {
        let middle = match end {
            End::Top => self.arrow * 0.5,
            End::Bottom => self.view - self.arrow * 0.5,
        };
        (self.arrow(end) / self.arrow, middle)
    }

    /// How clearly the row from `y`, `height` tall, shows: 0 to 1. One that the arrows cut into
    /// goes before it is over them.
    pub(crate) fn clarity(&self, y: f32, height: f32) -> f32 {
        if !self.scrolls() {
            return 1.0;
        }
        let t = ((self.shown(y, height) - FADES_FROM) / (1.0 - FADES_FROM)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    pub(crate) fn can_be_chosen(&self, y: f32, height: f32) -> bool {
        !self.scrolls() || self.shown(y, height) >= READABLE
    }

    fn shown(&self, y: f32, height: f32) -> f32 {
        let offset = self.offset.value;
        let top = offset + self.arrow(End::Top);
        let bottom = offset + self.view - self.arrow(End::Bottom);
        ((y + height).min(bottom) - y.max(top)).max(0.0) / height.max(1.0)
    }

    /// The arrow at `y` from the top of what shows.
    pub(crate) fn arrow_under(&self, y: f32) -> Option<End> {
        if !self.scrolls() || y < 0.0 || y > self.view {
            None
        } else if y < self.arrow(End::Top) {
            Some(End::Top)
        } else {
            (y > self.view - self.arrow(End::Bottom)).then_some(End::Bottom)
        }
    }

    /// Where the row from `y` is the first that shows whole.
    fn with_first(&self, y: f32) -> f32 {
        // The arrow over it is as tall as what is beyond it, up to its own height.
        (y * 0.5).max(y - self.arrow).clamp(0.0, self.limit())
    }

    /// Where the row that ends at `end` is the last that shows whole.
    fn with_last(&self, end: f32) -> f32 {
        let beyond = self.content - end;
        self.limit() - (beyond * 0.5).max(beyond - self.arrow).clamp(0.0, self.limit())
    }

    /// Goes to the row from `y`, `height` tall, if it does not show whole.
    pub(crate) fn reveal(&mut self, y: f32, height: f32) {
        let (first, last) = (self.with_first(y), self.with_last(y + height));
        let target = self.offset.target;
        if target > first {
            self.offset.set_target(first);
        } else if target < last {
            self.offset.set_target(last);
        }
    }

    /// `notches` of the wheel, up being more than 0. `rows` is where each row begins and ends.
    /// Whether there was anywhere to go.
    pub(crate) fn wheel(&mut self, notches: f32, rows: impl Iterator<Item = (f32, f32)>) -> bool {
        let was = self.offset.target;
        let end = if notches > 0.0 { End::Top } else { End::Bottom };
        let to = was - notches * ROWS_PER_NOTCH * self.row;
        self.offset.set_target(self.whole_rows(to, end, rows));
        self.offset.target != was
    }

    /// The place nearest to `offset` where the row at `end` is whole.
    fn whole_rows(&self, offset: f32, end: End, rows: impl Iterator<Item = (f32, f32)>) -> f32 {
        let offset = offset.clamp(0.0, self.limit());
        let places = rows.map(|(top, bottom)| match end {
            End::Top => self.with_first(top),
            End::Bottom => self.with_last(bottom),
        });
        places
            .chain([0.0, self.limit()])
            .min_by(|a, b| (a - offset).abs().total_cmp(&(b - offset).abs()))
            .unwrap_or(offset)
    }

    /// Moves on by `dt` seconds, the pointer being on the arrow at `held`, and says whether it is
    /// still on its way.
    pub(crate) fn step(&mut self, dt: f32, held: Option<End>) -> bool {
        if let Some(end) = held {
            let by = ROWS_PER_SECOND * self.row * dt;
            let to = match end {
                End::Top => self.offset.value - by,
                End::Bottom => self.offset.value + by,
            };
            self.offset = Spring1D::new(to.clamp(0.0, self.limit()));
            return self.arrow(end) > 0.0;
        }
        self.offset.step(dt, SPRING);
        !self.offset.is_settled()
    }

    /// The pointer left the arrow at `end`: the row there is left whole.
    pub(crate) fn let_go(&mut self, end: End, rows: impl Iterator<Item = (f32, f32)>) {
        self.offset.set_target(self.whole_rows(self.offset.value, end, rows));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: f32 = 28.0;

    fn rows(count: usize) -> impl Iterator<Item = (f32, f32)> {
        (0..count).map(|row| (row as f32 * ROW, (row + 1) as f32 * ROW))
    }

    fn settle(scroll: &mut MenuScroll) {
        let frames = (0..400).take_while(|_| scroll.step(1.0 / 120.0, None)).count();
        assert!(frames < 200, "it comes to rest");
    }

    /// The rows that can be chosen.
    fn whole(scroll: &MenuScroll, count: usize) -> Vec<usize> {
        let whole = |&(row, (top, bottom)): &(usize, (f32, f32))| scroll.can_be_chosen(top, bottom - top) && row < count;
        rows(count).enumerate().filter(whole).map(|(row, _)| row).collect()
    }

    #[test]
    fn a_menu_that_fits_has_no_arrows_and_stays() {
        let mut scroll = MenuScroll::new(10.0 * ROW, 10.0 * ROW, ROW);
        assert!(!scroll.scrolls() && !scroll.wheel(-1.0, rows(10)));
        assert_eq!((scroll.arrow(End::Top), scroll.arrow(End::Bottom)), (0.0, 0.0));
        assert_eq!(whole(&scroll, 10).len(), 10);
        assert_eq!(scroll.arrow_under(1.0), None);
        assert!(!scroll.step(0.01, None));
    }

    #[test]
    fn the_wheel_stops_at_whole_rows_and_at_the_ends() {
        let mut scroll = MenuScroll::new(10.0 * ROW, 40.0 * ROW, ROW);
        assert_eq!((scroll.arrow(End::Top), scroll.arrow(End::Bottom)), (0.0, 0.8 * ROW));
        assert_eq!(whole(&scroll, 40), (0..9).collect::<Vec<_>>());

        assert!(scroll.wheel(-1.0, rows(40)));
        settle(&mut scroll);
        // The last whole row ends where the arrow begins.
        let last = *whole(&scroll, 40).last().unwrap();
        let bottom = (last + 1) as f32 * ROW - scroll.offset();
        assert!((bottom - (10.0 * ROW - scroll.arrow(End::Bottom))).abs() < 0.5, "{bottom}");
        assert_eq!(scroll.arrow(End::Top), 0.8 * ROW);

        while scroll.wheel(-5.0, rows(40)) {}
        settle(&mut scroll);
        assert_eq!(scroll.arrow(End::Bottom), 0.0);
        assert_eq!(whole(&scroll, 40).last(), Some(&39));
        while scroll.wheel(5.0, rows(40)) {}
        settle(&mut scroll);
        assert_eq!(scroll.offset(), 0.0);
    }

    /// Every row can be reached by the keys, one after the other and from an end to the other.
    #[test]
    fn a_row_the_keys_reach_is_shown_whole() {
        let mut scroll = MenuScroll::new(7.3 * ROW, 23.0 * ROW, ROW);
        for row in (0..23).chain((0..23).rev()).chain([22, 0, 11, 1, 21]) {
            scroll.reveal(row as f32 * ROW, ROW);
            settle(&mut scroll);
            assert!(whole(&scroll, 23).contains(&row), "{row}: {}", scroll.offset());
            assert!(scroll.clarity(row as f32 * ROW, ROW) > 0.99);
        }
    }

    #[test]
    fn resting_on_an_arrow_scrolls_to_the_end_and_no_further() {
        let mut scroll = MenuScroll::new(10.0 * ROW, 40.0 * ROW, ROW);
        assert_eq!(scroll.arrow_under(9.9 * ROW), Some(End::Bottom));
        assert_eq!(scroll.arrow_under(0.1 * ROW), None);
        assert!(scroll.step(0.5, Some(End::Bottom)));
        assert_eq!(scroll.arrow_under(0.1 * ROW), Some(End::Top));
        scroll.let_go(End::Bottom, rows(40));
        settle(&mut scroll);
        assert!(whole(&scroll, 40).len() >= 8);
        assert!(!(0..100).all(|_| scroll.step(0.1, Some(End::Bottom))));
        assert_eq!(scroll.offset(), 30.0 * ROW);
        assert_eq!(scroll.arrow_under(9.9 * ROW), None);
    }
}

//! Geometry of the year: its twelve months, small, in rows.

use shell_core::calendar::{Date, Weekday, month_grid};
use shell_ui::RectF;

use super::layout::Hit;

// Everything below is in DIPs.
const PAD: f32 = 16.0;
const GAP_X: f32 = 22.0;
const GAP_Y: f32 = 8.0;
const TITLE_H: f32 = 24.0;
const WEEKDAYS_H: f32 = 16.0;
/// The tallest a week is: a tall window spreads the months out instead of stretching them.
const MAX_DAY_H: f32 = 30.0;

/// One month of the year.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct YearMonth {
    /// Its first day.
    pub month: Date,
    pub rect: RectF,
    pub title: RectF,
    pub weekdays: [RectF; 7],
    /// Its six weeks; days of its neighbours are there but not shown.
    pub days: [(Date, RectF); 42],
}

impl YearMonth {
    fn has(&self, date: Date) -> bool {
        date.year == self.month.year && date.month == self.month.month
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct YearLayout {
    pub year: i32,
    pub area: RectF,
    pub months: Vec<YearMonth>,
    /// The year's days that have events, in order, each with the colour of its first.
    pub marks: Vec<(Date, u32)>,
    pub scale: f32,
}

impl YearLayout {
    /// The months of `year` in `area` (DIPs).
    pub fn new(area: RectF, year: i32, week_start: Weekday, scale: f32) -> Self {
        let px = |r: RectF| {
            let (x, y) = ((r.x * scale).round(), (r.y * scale).round());
            RectF::new(
                x,
                y,
                ((r.right() * scale).round() - x).max(1.0),
                ((r.bottom() * scale).round() - y).max(1.0),
            )
        };
        let inner_w = (area.width - PAD * 2.0).max(1.0);
        let inner_h = (area.height - PAD * 2.0).max(1.0);
        // Four months across or three, whichever leaves the days more room.
        let sizes = |columns: usize| {
            let rows = 12 / columns;
            let month_w = (inner_w - GAP_X * (columns - 1) as f32) / columns as f32;
            let month_h = (inner_h - GAP_Y * (rows - 1) as f32) / rows as f32;
            let day_w = (month_w / 7.0).max(1.0);
            let day_h = ((month_h - TITLE_H - WEEKDAYS_H) / 6.0).clamp(1.0, MAX_DAY_H);
            (month_w, month_h, day_w, day_h)
        };
        let room = |columns: usize| {
            let (_, _, day_w, day_h) = sizes(columns);
            day_w.min(day_h)
        };
        let columns = if room(4) >= room(3) { 4 } else { 3 };
        let (month_w, month_h, day_w, day_h) = sizes(columns);
        let months = (0..12)
            .map(|index| {
                let (row, col) = (index / columns, index % columns);
                let x = area.x + PAD + col as f32 * (month_w + GAP_X);
                let y = area.y + PAD + row as f32 * (month_h + GAP_Y);
                let month = Date::new(year, index as u8 + 1, 1);
                let dates = month_grid(year, index as u8 + 1, week_start);
                let days_top = y + TITLE_H + WEEKDAYS_H;
                // The month holds its last day whole, whichever way its edges round.
                let mut rect = px(RectF::new(x, y, month_w, month_h));
                let last = px(RectF::new(
                    x + 6.0 * day_w,
                    days_top + 5.0 * day_h,
                    day_w,
                    day_h,
                ));
                rect.width = rect.width.max(last.right() - rect.x);
                rect.height = rect.height.max(last.bottom() - rect.y);
                YearMonth {
                    month,
                    rect,
                    title: px(RectF::new(x, y, month_w, TITLE_H)),
                    weekdays: std::array::from_fn(|day| {
                        px(RectF::new(
                            x + day as f32 * day_w,
                            y + TITLE_H,
                            day_w,
                            WEEKDAYS_H,
                        ))
                    }),
                    days: std::array::from_fn(|cell| {
                        let (week, day) = (cell / 7, cell % 7);
                        (
                            dates[cell],
                            px(RectF::new(
                                x + day as f32 * day_w,
                                days_top + week as f32 * day_h,
                                day_w,
                                day_h,
                            )),
                        )
                    }),
                }
            })
            .collect();
        Self {
            year,
            area: px(area),
            months,
            marks: Vec::new(),
            scale,
        }
    }

    /// The colour of a day's first event, when it has one.
    pub fn mark(&self, day: Date) -> Option<u32> {
        self.marks
            .binary_search_by(|(date, _)| date.cmp(&day))
            .ok()
            .map(|index| self.marks[index].1)
    }

    /// A month's title, or one of its own days.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        let month = self.months.iter().find(|month| month.rect.contains(x, y))?;
        if month.title.contains(x, y) {
            return Some(Hit::YearMonth(month.month));
        }
        month
            .days
            .iter()
            .find(|(date, rect)| month.has(*date) && rect.contains(x, y))
            .map(|&(date, _)| Hit::YearDay(date))
    }

    pub fn month(&self, month: Date) -> Option<&YearMonth> {
        self.months.iter().find(|placed| placed.has(month))
    }

    /// Where a day is, in its own month.
    pub fn day(&self, day: Date) -> Option<RectF> {
        self.month(day)?
            .days
            .iter()
            .find(|(date, _)| *date == day)
            .map(|&(_, rect)| rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn year_in(width: f32, height: f32, scale: f32) -> YearLayout {
        YearLayout::new(
            RectF::new(254.0, 100.0, width, height),
            2026,
            Weekday::Sunday,
            scale,
        )
    }

    fn inside(outer: RectF, inner: RectF) -> bool {
        inner.x >= outer.x - 0.5
            && inner.y >= outer.y - 0.5
            && inner.right() <= outer.right() + 0.5
            && inner.bottom() <= outer.bottom() + 0.5
    }

    #[test]
    fn twelve_months_fit_the_page_at_every_size_and_scale() {
        // The default window, the smallest one, a wide one and a tall narrow one.
        for (width, height, columns) in [
            (772.0, 586.0, 4),
            (641.0, 446.0, 4),
            (1400.0, 900.0, 4),
            (641.0, 900.0, 3),
        ] {
            for scale in [1.0, 1.5, 2.0] {
                let year = year_in(width, height, scale);
                assert_eq!(year.months.len(), 12);
                let first_row = year
                    .months
                    .iter()
                    .filter(|month| month.rect.y == year.months[0].rect.y)
                    .count();
                assert_eq!(first_row, columns, "{width}x{height} at {scale}");
                for (index, month) in year.months.iter().enumerate() {
                    assert_eq!(month.month, Date::new(2026, index as u8 + 1, 1));
                    assert!(inside(year.area, month.rect), "month {index} at {scale}");
                    assert!(inside(month.rect, month.title));
                    assert!(
                        inside(month.rect, month.days[41].1),
                        "{width}x{height} at {scale}: the last week of month {index} fits: {:?} {:?}",
                        month.rect,
                        month.days[41].1
                    );
                    assert!(month.days[0].1.y >= month.weekdays[0].bottom() - 0.5);
                }
                for pair in year.months.windows(2) {
                    if pair[0].rect.y == pair[1].rect.y {
                        assert!(pair[0].rect.right() < pair[1].rect.x, "months do not touch");
                    }
                }
            }
        }
    }

    #[test]
    fn a_point_is_a_month_or_one_of_its_own_days() {
        let year = year_in(772.0, 586.0, 1.0);
        let december = year
            .month(Date::new(2026, 12, 7))
            .expect("December")
            .clone();
        assert_eq!(december.month, Date::new(2026, 12, 1));
        assert_eq!(
            year.hit(december.title.center_x(), december.title.center_y()),
            Some(Hit::YearMonth(Date::new(2026, 12, 1)))
        );
        let seventh = year.day(Date::new(2026, 12, 7)).expect("the 7th");
        assert_eq!(
            year.hit(seventh.center_x(), seventh.center_y()),
            Some(Hit::YearDay(Date::new(2026, 12, 7)))
        );
        // December's first week starts on 29 November: that cell is not December's to click.
        let (before, cell) = december.days[0];
        assert_eq!(before, Date::new(2026, 11, 29));
        assert_eq!(year.hit(cell.center_x(), cell.center_y()), None);
        // And the 29th itself is found in November.
        let november = year.month(Date::new(2026, 11, 1)).expect("November");
        let own = year.day(before).expect("the 29th");
        assert!(inside(november.rect, own));
        // Between two months there is nothing.
        let gap_x = (year.months[0].rect.right() + year.months[1].rect.x) * 0.5;
        assert_eq!(year.hit(gap_x, year.months[0].rect.center_y()), None);
        assert_eq!(year.day(Date::new(2027, 1, 1)), None);
    }
}

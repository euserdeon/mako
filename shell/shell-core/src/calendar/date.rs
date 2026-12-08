//! Civil dates and wall-clock times: what a calendar shows, with no time zone and no clock of
//! its own. The month lengths and leap years are `CalendarMonth`'s, the ones the top bar's
//! calendar already uses.

use serde::{Deserialize, Serialize};

use crate::menu_bar::CalendarMonth;

pub const MINUTES_PER_DAY: i64 = 24 * 60;

/// A day of the week, Sunday first as `CalendarMonth::weekday_sun0` counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Weekday {
    Sunday,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
}

impl Weekday {
    pub const ALL: [Self; 7] = [
        Self::Sunday,
        Self::Monday,
        Self::Tuesday,
        Self::Wednesday,
        Self::Thursday,
        Self::Friday,
        Self::Saturday,
    ];

    /// `0 = Sunday .. 6 = Saturday`.
    pub const fn index(self) -> u8 {
        self as u8
    }

    /// The day `index` days after Sunday, wrapping.
    pub const fn from_index(index: u8) -> Self {
        Self::ALL[(index % 7) as usize]
    }
}

/// Which days of the week something happens on. Empty means "no day in particular".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct WeekdaySet(u8);

impl WeekdaySet {
    pub const EMPTY: Self = Self(0);
    pub const EVERY_DAY: Self = Self(0b111_1111);
    /// Monday to Friday.
    pub const WEEKDAYS: Self = Self(0b011_1110);
    /// Saturday and Sunday.
    pub const WEEKENDS: Self = Self(0b100_0001);

    pub const fn contains(self, day: Weekday) -> bool {
        self.0 & (1 << day.index()) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 & 0b111_1111 == 0
    }

    pub const fn with(self, day: Weekday, on: bool) -> Self {
        if on {
            Self(self.0 | (1 << day.index()))
        } else {
            Self(self.0 & !(1 << day.index()))
        }
    }

    pub const fn toggled(self, day: Weekday) -> Self {
        self.with(day, !self.contains(day))
    }

    pub fn len(self) -> u32 {
        (self.0 & 0b111_1111).count_ones()
    }
}

/// A day on the Gregorian calendar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Default for Date {
    fn default() -> Self {
        Self::new(1970, 1, 1)
    }
}

impl Date {
    pub const fn new(year: i32, month: u8, day: u8) -> Self {
        Self { year, month, day }
    }

    /// Whether this day exists (a 31 April or a 29 February off a leap year does not).
    pub const fn is_valid(self) -> bool {
        self.month >= 1
            && self.month <= 12
            && self.day >= 1
            && self.day <= CalendarMonth::days_in_month(self.year, self.month)
    }

    /// Days since 1 January 1970 (negative before it).
    pub const fn to_days(self) -> i64 {
        // Howard Hinnant's `days_from_civil`: years start in March, so the leap day comes last.
        let y = if self.month <= 2 {
            self.year as i64 - 1
        } else {
            self.year as i64
        };
        let era = (if y >= 0 { y } else { y - 399 }) / 400;
        let year_of_era = y - era * 400;
        let month_from_march = if self.month > 2 {
            self.month as i64 - 3
        } else {
            self.month as i64 + 9
        };
        let day_of_year = (153 * month_from_march + 2) / 5 + self.day as i64 - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        era * 146_097 + day_of_era - 719_468
    }

    /// The day `days` after 1 January 1970.
    pub const fn from_days(days: i64) -> Self {
        let z = days + 719_468;
        let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
        let day_of_era = z - era * 146_097;
        let year_of_era =
            (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
        let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
        let month_from_march = (5 * day_of_year + 2) / 153;
        let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
        let month = if month_from_march < 10 {
            month_from_march + 3
        } else {
            month_from_march - 9
        };
        let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
        Self::new(year as i32, month as u8, day as u8)
    }

    pub const fn weekday(self) -> Weekday {
        Weekday::from_index(CalendarMonth::weekday_sun0(self.year, self.month, self.day))
    }

    pub const fn add_days(self, days: i64) -> Self {
        Self::from_days(self.to_days() + days)
    }

    /// Months since year 0, to step whole months with plain arithmetic.
    const fn month_index(self) -> i64 {
        self.year as i64 * 12 + self.month as i64 - 1
    }

    const fn from_month_index(index: i64, day: u8) -> Self {
        let year = index.div_euclid(12) as i32;
        let month = index.rem_euclid(12) as u8 + 1;
        Self::new(year, month, day)
    }

    /// The same day `months` later, or the month's last day when it has no such day (31 January
    /// plus one month is the last day of February).
    pub const fn add_months(self, months: i64) -> Self {
        let moved = Self::from_month_index(self.month_index() + months, 1);
        let last = CalendarMonth::days_in_month(moved.year, moved.month);
        Self::new(
            moved.year,
            moved.month,
            if self.day < last { self.day } else { last },
        )
    }

    /// The same day `months` later, or `None` when that month has no such day: how a repeating
    /// event on the 31st skips the short months.
    pub const fn checked_add_months(self, months: i64) -> Option<Self> {
        let moved = Self::from_month_index(self.month_index() + months, self.day);
        if moved.is_valid() { Some(moved) } else { None }
    }

    pub const fn first_of_month(self) -> Self {
        Self::new(self.year, self.month, 1)
    }

    /// The first day of the week this day is in, for weeks that start on `first`.
    pub const fn start_of_week(self, first: Weekday) -> Self {
        let back = (self.weekday().index() + 7 - first.index()) % 7;
        self.add_days(-(back as i64))
    }

    /// Whole months from `self` to `other` (negative when `other` is earlier), ignoring days.
    pub const fn months_until(self, other: Self) -> i64 {
        other.month_index() - self.month_index()
    }

    pub const fn at(self, hour: u8, minute: u8) -> DateTime {
        DateTime {
            date: self,
            time: TimeOfDay::new(hour, minute),
        }
    }

    pub const fn midnight(self) -> DateTime {
        self.at(0, 0)
    }
}

/// A time on the wall clock, to the minute.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct TimeOfDay {
    pub hour: u8,
    pub minute: u8,
}

impl TimeOfDay {
    pub const fn new(hour: u8, minute: u8) -> Self {
        Self { hour, minute }
    }

    pub const fn minutes(self) -> i64 {
        self.hour as i64 * 60 + self.minute as i64
    }

    /// The time `minutes` after midnight, wrapping around the day.
    pub const fn from_minutes(minutes: i64) -> Self {
        let m = minutes.rem_euclid(MINUTES_PER_DAY);
        Self::new((m / 60) as u8, (m % 60) as u8)
    }
}

/// A day and a time on the wall clock where the user is: what they typed, whatever the time
/// zone or daylight saving does (turning it into an instant is the platform's job).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct DateTime {
    pub date: Date,
    pub time: TimeOfDay,
}

impl DateTime {
    /// Minutes since midnight of 1 January 1970 on the wall clock.
    pub const fn to_minutes(self) -> i64 {
        self.date.to_days() * MINUTES_PER_DAY + self.time.minutes()
    }

    pub const fn from_minutes(minutes: i64) -> Self {
        Self {
            date: Date::from_days(minutes.div_euclid(MINUTES_PER_DAY)),
            time: TimeOfDay::from_minutes(minutes),
        }
    }

    pub const fn add_minutes(self, minutes: i64) -> Self {
        Self::from_minutes(self.to_minutes() + minutes)
    }

    pub const fn minutes_until(self, later: Self) -> i64 {
        later.to_minutes() - self.to_minutes()
    }
}

/// The six weeks a month's page shows: 42 days from the start of the week the 1st is in.
pub fn month_grid(year: i32, month: u8, first: Weekday) -> [Date; 42] {
    let start = Date::new(year, month, 1).start_of_week(first);
    std::array::from_fn(|i| start.add_days(i as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_dates_round_trip_across_leap_years_and_eras() {
        assert_eq!(Date::new(1970, 1, 1).to_days(), 0);
        assert_eq!(Date::new(2000, 3, 1).to_days(), 11_017);
        assert_eq!(Date::new(1969, 12, 31).to_days(), -1);
        let mut day = Date::new(1899, 12, 25);
        let first = day.to_days();
        for days in first..first + 366 * 140 {
            assert_eq!(Date::from_days(days), day);
            assert_eq!(day.to_days(), days);
            assert!(day.is_valid(), "{day:?}");
            let next = Date::from_days(days + 1);
            // The next day is the next number, a new month, or a new year.
            assert!(
                (next.day == day.day + 1 && next.month == day.month)
                    || (next.day == 1
                        && day.day == CalendarMonth::days_in_month(day.year, day.month)),
                "{day:?} -> {next:?}"
            );
            day = next;
        }
    }

    #[test]
    fn weekdays_follow_the_calendar() {
        // 7 December 2026 is a Monday; 29 February 2024 a Thursday.
        assert_eq!(Date::new(2026, 12, 7).weekday(), Weekday::Monday);
        assert_eq!(Date::new(2024, 2, 29).weekday(), Weekday::Thursday);
        assert_eq!(Date::new(1970, 1, 1).weekday(), Weekday::Thursday);
    }

    #[test]
    fn a_month_later_keeps_the_day_or_stops_at_the_months_end() {
        assert_eq!(Date::new(2026, 1, 31).add_months(1), Date::new(2026, 2, 28));
        assert_eq!(Date::new(2024, 1, 31).add_months(1), Date::new(2024, 2, 29));
        assert_eq!(
            Date::new(2026, 11, 15).add_months(3),
            Date::new(2027, 2, 15)
        );
        assert_eq!(
            Date::new(2026, 1, 15).add_months(-2),
            Date::new(2025, 11, 15)
        );
        // A repeating event skips the months that lack its day instead.
        assert_eq!(Date::new(2026, 1, 31).checked_add_months(1), None);
        assert_eq!(
            Date::new(2026, 1, 31).checked_add_months(2),
            Some(Date::new(2026, 3, 31))
        );
        assert_eq!(Date::new(2024, 2, 29).checked_add_months(12), None);
        assert_eq!(
            Date::new(2024, 2, 29).checked_add_months(48),
            Some(Date::new(2028, 2, 29))
        );
    }

    #[test]
    fn weeks_start_on_the_day_asked_for() {
        let monday = Date::new(2026, 12, 7);
        assert_eq!(
            monday.start_of_week(Weekday::Sunday),
            Date::new(2026, 12, 6)
        );
        assert_eq!(monday.start_of_week(Weekday::Monday), monday);
        assert_eq!(
            Date::new(2026, 12, 6).start_of_week(Weekday::Monday),
            Date::new(2026, 11, 30)
        );
    }

    #[test]
    fn the_month_grid_is_six_whole_weeks_around_the_month() {
        let grid = month_grid(2026, 12, Weekday::Sunday);
        assert_eq!(grid[0], Date::new(2026, 11, 29));
        assert_eq!(grid[2], Date::new(2026, 12, 1));
        assert_eq!(grid[41], Date::new(2027, 1, 9));
        // The same cells the top bar's calendar shows.
        let panel = CalendarMonth::build(2026, 12, (2026, 12, 7));
        for (date, cell) in grid.iter().zip(panel.cells.iter()) {
            assert_eq!(
                (date.year, date.month, date.day),
                (cell.year, cell.month, cell.day)
            );
        }
        let from_monday = month_grid(2026, 12, Weekday::Monday);
        assert_eq!(from_monday[0], Date::new(2026, 11, 30));
        assert_eq!(from_monday[0].weekday(), Weekday::Monday);
    }

    #[test]
    fn wall_clock_minutes_cross_midnight_both_ways() {
        let late = Date::new(2026, 12, 31).at(23, 30);
        assert_eq!(late.add_minutes(45), Date::new(2027, 1, 1).at(0, 15));
        assert_eq!(
            late.add_minutes(-24 * 60),
            Date::new(2026, 12, 30).at(23, 30)
        );
        assert_eq!(late.minutes_until(Date::new(2027, 1, 1).midnight()), 30);
        assert_eq!(TimeOfDay::from_minutes(-1), TimeOfDay::new(23, 59));
    }

    #[test]
    fn weekday_sets_hold_the_days_put_in() {
        let set = WeekdaySet::EMPTY
            .with(Weekday::Monday, true)
            .with(Weekday::Friday, true);
        assert!(set.contains(Weekday::Monday) && set.contains(Weekday::Friday));
        assert!(!set.contains(Weekday::Sunday));
        assert_eq!(set.len(), 2);
        assert!(
            set.toggled(Weekday::Monday)
                .toggled(Weekday::Friday)
                .is_empty()
        );
        assert!(
            Weekday::ALL
                .iter()
                .all(|&d| WeekdaySet::EVERY_DAY.contains(d))
        );
        assert!(!WeekdaySet::WEEKDAYS.contains(Weekday::Saturday));
    }
}

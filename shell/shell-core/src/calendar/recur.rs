//! When an event happens: once, or again every so many days, weeks, months or years.
//!
//! A monthly event keeps its day of the month and skips the months that lack it (the 31st has
//! no February); a yearly one on 29 February happens in leap years only.

use super::date::{DateTime, MINUTES_PER_DAY};
use super::model::{Event, ItemId, RepeatUnit};

/// The most repetitions looked through in one search: years of a daily event, and a bound for
/// a file with nonsense in it.
const MAX_STEPS: i64 = 20_000;

/// One time an event happens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Occurrence {
    pub event: ItemId,
    pub start: DateTime,
    /// Not included.
    pub end: DateTime,
}

impl Occurrence {
    /// Whether any of it falls in `[from, to)`.
    pub fn overlaps(&self, from: DateTime, to: DateTime) -> bool {
        self.start < to && self.end > from
    }
}

fn interval(event: &Event) -> i64 {
    i64::from(event.repeat.interval.max(1))
}

/// When the `n`th repetition starts (0 is the event itself), or `None` when the calendar has
/// no such day.
fn nth_start(event: &Event, n: i64) -> Option<DateTime> {
    let step = n * interval(event);
    let date = match event.repeat.unit {
        RepeatUnit::Never => (n == 0).then_some(event.start.date)?,
        RepeatUnit::Day => event.start.date.add_days(step),
        RepeatUnit::Week => event.start.date.add_days(step * 7),
        RepeatUnit::Month => event.start.date.checked_add_months(step)?,
        RepeatUnit::Year => event.start.date.checked_add_months(step * 12)?,
    };
    Some(DateTime {
        date,
        time: event.start.time,
    })
}

/// A repetition number at or just before the one that starts at `when`: where a search from
/// `when` begins, without walking there from the event's first day.
fn step_near(event: &Event, when: DateTime) -> i64 {
    let ahead = match event.repeat.unit {
        RepeatUnit::Never => 0,
        RepeatUnit::Day => event.start.minutes_until(when) / MINUTES_PER_DAY,
        RepeatUnit::Week => event.start.minutes_until(when) / (MINUTES_PER_DAY * 7),
        RepeatUnit::Month => event.start.date.months_until(when.date),
        RepeatUnit::Year => event.start.date.months_until(when.date) / 12,
    };
    // One early: the division rounds toward the event's own time of day.
    (ahead / interval(event) - 1).max(0)
}

/// When the event starts, from the repetition near `from` on, in order: ends with the
/// repetition (`until`), and after the one start of an event that does not repeat.
fn starts_from(event: &Event, from: DateTime) -> impl Iterator<Item = DateTime> + '_ {
    let first = step_near(event, from);
    let last = if event.repeat.repeats() {
        first + MAX_STEPS
    } else {
        0
    };
    (first..=last)
        .filter_map(|n| nth_start(event, n))
        .take_while(|start| event.repeat.until.is_none_or(|until| start.date <= until))
        .filter(|start| !event.skipped.contains(&start.date))
}

/// The event's occurrences with any part in `[from, to)`, in order.
pub fn occurrences(event: &Event, from: DateTime, to: DateTime) -> Vec<Occurrence> {
    let duration = event.duration_minutes();
    // An occurrence that started before `from` may still be going on.
    starts_from(event, from.add_minutes(-duration))
        .take_while(|&start| start < to)
        .map(|start| Occurrence {
            event: event.id,
            start,
            end: start.add_minutes(duration),
        })
        .filter(|occurrence| occurrence.overlaps(from, to))
        .collect()
}

/// When the event next starts after `after` (not at it).
pub fn next_start_after(event: &Event, after: DateTime) -> Option<DateTime> {
    starts_from(event, after).find(|&start| start > after)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::date::Date;
    use crate::calendar::model::Repeat;

    fn event(start: DateTime, minutes: i64, repeat: Repeat) -> Event {
        Event {
            id: 7,
            start,
            end: start.add_minutes(minutes),
            repeat,
            ..Event::default()
        }
    }

    fn starts(event: &Event, from: DateTime, to: DateTime) -> Vec<DateTime> {
        occurrences(event, from, to)
            .into_iter()
            .map(|o| o.start)
            .collect()
    }

    fn day(year: i32, month: u8, day: u8) -> DateTime {
        Date::new(year, month, day).midnight()
    }

    #[test]
    fn an_event_that_does_not_repeat_happens_once() {
        let lunch = event(Date::new(2026, 12, 7).at(12, 0), 60, Repeat::default());
        assert_eq!(
            starts(&lunch, day(2026, 12, 1), day(2027, 1, 1)),
            vec![Date::new(2026, 12, 7).at(12, 0)]
        );
        assert!(starts(&lunch, day(2026, 12, 8), day(2027, 1, 1)).is_empty());
        // Still going at the window's start, or ending exactly there (not included).
        assert_eq!(
            occurrences(
                &lunch,
                Date::new(2026, 12, 7).at(12, 30),
                Date::new(2026, 12, 7).at(12, 31)
            )
            .len(),
            1
        );
        assert!(occurrences(&lunch, Date::new(2026, 12, 7).at(13, 0), day(2026, 12, 8)).is_empty());
        assert_eq!(
            next_start_after(&lunch, day(2026, 12, 7)),
            Some(lunch.start)
        );
        assert_eq!(next_start_after(&lunch, lunch.start), None);
    }

    #[test]
    fn daily_and_weekly_events_repeat_at_their_interval_until_the_last_day() {
        let run = event(
            Date::new(2026, 12, 1).at(6, 0),
            30,
            Repeat {
                unit: RepeatUnit::Day,
                interval: 2,
                until: Some(Date::new(2026, 12, 9)),
            },
        );
        let days: Vec<u8> = starts(&run, day(2026, 11, 1), day(2027, 1, 1))
            .iter()
            .map(|s| s.date.day)
            .collect();
        assert_eq!(days, vec![1, 3, 5, 7, 9]);
        let class = event(
            Date::new(2020, 1, 6).at(19, 0),
            90,
            Repeat::every(RepeatUnit::Week),
        );
        // Years later, found without walking every week since 2020: the Mondays of the month.
        let mondays: Vec<u8> = starts(&class, day(2026, 12, 1), day(2027, 1, 1))
            .iter()
            .map(|s| s.date.day)
            .collect();
        assert_eq!(mondays, vec![7, 14, 21, 28]);
        assert_eq!(
            next_start_after(&class, Date::new(2026, 12, 7).at(19, 0)),
            Some(Date::new(2026, 12, 14).at(19, 0))
        );
        assert_eq!(
            next_start_after(&class, Date::new(2026, 12, 7).at(18, 59)),
            Some(Date::new(2026, 12, 7).at(19, 0))
        );
    }

    #[test]
    fn monthly_and_yearly_events_skip_the_months_and_years_without_their_day() {
        let rent = event(day(2026, 1, 31), 60, Repeat::every(RepeatUnit::Month));
        let months: Vec<u8> = starts(&rent, day(2026, 1, 1), day(2027, 1, 1))
            .iter()
            .map(|s| s.date.month)
            .collect();
        assert_eq!(months, vec![1, 3, 5, 7, 8, 10, 12]);
        let leap = event(day(2024, 2, 29), 60, Repeat::every(RepeatUnit::Year));
        assert_eq!(
            starts(&leap, day(2024, 3, 1), day(2033, 1, 1)),
            vec![day(2028, 2, 29), day(2032, 2, 29)]
        );
        let birthday = event(day(1990, 12, 7), 24 * 60, Repeat::every(RepeatUnit::Year));
        assert_eq!(
            next_start_after(&birthday, day(2026, 12, 7)),
            Some(day(2027, 12, 7))
        );
        assert_eq!(
            starts(&birthday, day(2026, 12, 7), day(2026, 12, 8)).len(),
            1
        );
    }

    #[test]
    fn an_occurrence_taken_out_is_gone_and_the_others_stay() {
        let mut daily = event(
            Date::new(2026, 12, 1).at(9, 0),
            15,
            Repeat::every(RepeatUnit::Day),
        );
        daily.skipped.push(Date::new(2026, 12, 3));
        let days: Vec<u8> = starts(&daily, day(2026, 12, 1), day(2026, 12, 6))
            .iter()
            .map(|s| s.date.day)
            .collect();
        assert_eq!(days, vec![1, 2, 4, 5]);
        assert_eq!(
            next_start_after(&daily, Date::new(2026, 12, 2).at(9, 0)),
            Some(Date::new(2026, 12, 4).at(9, 0))
        );
    }

    #[test]
    fn an_event_over_several_days_shows_on_each_and_overnight_ones_carry_over() {
        let trip = event(day(2026, 12, 24), 3 * 24 * 60, Repeat::default());
        for d in 24..=26 {
            assert_eq!(
                starts(&trip, day(2026, 12, d), day(2026, 12, d + 1)).len(),
                1
            );
        }
        assert!(starts(&trip, day(2026, 12, 27), day(2026, 12, 28)).is_empty());
        let night = event(
            Date::new(2026, 12, 1).at(22, 0),
            4 * 60,
            Repeat::every(RepeatUnit::Day),
        );
        // The night of the 4th is still going on the morning of the 5th.
        assert_eq!(
            starts(&night, day(2026, 12, 5), Date::new(2026, 12, 5).at(1, 0)),
            vec![Date::new(2026, 12, 4).at(22, 0)]
        );
    }

    #[test]
    fn a_file_with_a_zero_interval_repeats_every_one() {
        let odd = event(
            day(2026, 12, 1),
            60,
            Repeat {
                unit: RepeatUnit::Day,
                interval: 0,
                until: None,
            },
        );
        assert_eq!(starts(&odd, day(2026, 12, 1), day(2026, 12, 4)).len(), 3);
    }
}

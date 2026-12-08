//! What a day or a week shows by the hour: each day's timed events, side by side where they
//! overlap, and the whole-day ones in a strip of lanes above them.

use super::date::{Date, DateTime, MINUTES_PER_DAY};
use super::model::{CalendarData, Event, ItemId};
use super::month_view::{WeekRow, lay_days};
use super::recur::{Occurrence, occurrences};

/// The shortest an event is drawn, and the room it takes beside its neighbours, in minutes.
pub const MIN_BLOCK_MINUTES: u16 = 20;

const DAY_MINUTES: u16 = MINUTES_PER_DAY as u16;

/// One day's piece of a timed event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedBlock {
    pub event: ItemId,
    /// The occurrence it is a piece of.
    pub start: DateTime,
    pub end: DateTime,
    /// The day it is on, counted from the grid's first.
    pub day: u8,
    /// Where the piece starts and ends, in minutes from that day's midnight.
    pub from: u16,
    pub to: u16,
    /// Its place among the events it overlaps, and how many places they share.
    pub column: u8,
    pub columns: u8,
    /// The occurrence begins / ends on this day.
    pub opens: bool,
    pub closes: bool,
}

impl TimedBlock {
    /// Where the piece ends as drawn: never shorter than [`MIN_BLOCK_MINUTES`].
    pub fn drawn_to(&self) -> u16 {
        self.to
            .max(self.from.saturating_add(MIN_BLOCK_MINUTES))
            .min(DAY_MINUTES)
    }
}

/// Whether an occurrence belongs in the whole-day strip: marked all day, or a day long or more.
pub fn whole_day(event: &Event, occurrence: &Occurrence) -> bool {
    event.all_day || occurrence.start.minutes_until(occurrence.end) >= MINUTES_PER_DAY
}

/// A run of days, by the hour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeGrid {
    pub first: Date,
    /// How many days it shows: one, or a week's seven.
    pub days: usize,
    /// The whole-day events, in lanes over the hours.
    pub strip: WeekRow,
    /// The timed events, day by day and then by the clock.
    pub blocks: Vec<TimedBlock>,
}

impl TimeGrid {
    /// The `days` days from `first`, with room for `strip_lanes` whole-day events on each.
    pub fn new(data: &CalendarData, first: Date, days: usize, strip_lanes: usize) -> Self {
        let days = days.clamp(1, 7);
        let strip = lay_days(data, first, days, strip_lanes, |event, occurrence| {
            whole_day(event, occurrence).then_some(true)
        });
        let (from, to) = (first.midnight(), first.add_days(days as i64).midnight());
        let mut found: Vec<(TimedBlock, String)> = Vec::new();
        for event in data.events.iter().filter(|event| data.shows(event)) {
            for occurrence in occurrences(event, from, to) {
                if whole_day(event, &occurrence) {
                    continue;
                }
                for day in 0..days {
                    let date = first.add_days(day as i64);
                    let (open, close) = (date.midnight(), date.add_days(1).midnight());
                    let (piece_from, piece_to) =
                        (occurrence.start.max(open), occurrence.end.min(close));
                    // An event with no length still shows, on the day it is on.
                    let instant = occurrence.start == occurrence.end && piece_from == piece_to;
                    if piece_from >= close || (piece_to <= piece_from && !instant) {
                        continue;
                    }
                    found.push((
                        TimedBlock {
                            event: occurrence.event,
                            start: occurrence.start,
                            end: occurrence.end,
                            day: day as u8,
                            from: open.minutes_until(piece_from) as u16,
                            to: open.minutes_until(piece_to) as u16,
                            column: 0,
                            columns: 1,
                            opens: occurrence.start >= open,
                            closes: occurrence.end <= close,
                        },
                        event.title.to_lowercase(),
                    ));
                }
            }
        }
        // Each day's events by the clock; of two that start together, the longer goes first.
        found.sort_by(|(a, a_title), (b, b_title)| {
            a.day
                .cmp(&b.day)
                .then(a.from.cmp(&b.from))
                .then(b.drawn_to().cmp(&a.drawn_to()))
                .then_with(|| a_title.cmp(b_title))
                .then(a.event.cmp(&b.event))
        });
        let mut blocks: Vec<TimedBlock> = found.into_iter().map(|(block, _)| block).collect();
        for day in 0..days as u8 {
            let from = blocks.partition_point(|block| block.day < day);
            let to = blocks.partition_point(|block| block.day <= day);
            pack(&mut blocks[from..to]);
        }
        Self {
            first,
            days,
            strip,
            blocks,
        }
    }

    /// The date of a day of the grid.
    pub fn date(&self, day: u8) -> Date {
        self.first.add_days(i64::from(day))
    }

    /// Where `date` is in the grid, when it is one of its days.
    pub fn day_of(&self, date: Date) -> Option<u8> {
        let day = date.to_days() - self.first.to_days();
        (0..self.days as i64).contains(&day).then_some(day as u8)
    }

    /// How many lanes of the whole-day strip hold something, "+N more" included.
    pub fn strip_lanes(&self, shown: usize) -> usize {
        if self.strip.hidden.iter().any(|&hidden| hidden > 0) {
            return shown;
        }
        self.strip
            .chips
            .iter()
            .map(|chip| usize::from(chip.lane) + 1)
            .max()
            .unwrap_or(0)
    }
}

/// Gives one day's events, in order, their places side by side: events that overlap (directly
/// or through others) share the day's width in as few columns as keep them apart.
fn pack(blocks: &mut [TimedBlock]) {
    let mut group_start = 0;
    let mut group_end = 0u16;
    // Where the last event of each column ends.
    let mut columns: Vec<u16> = Vec::new();
    for index in 0..blocks.len() {
        let (from, to) = (blocks[index].from, blocks[index].drawn_to());
        if from >= group_end && index > group_start {
            for block in &mut blocks[group_start..index] {
                block.columns = columns.len() as u8;
            }
            group_start = index;
            columns.clear();
        }
        let column = columns
            .iter()
            .position(|&end| end <= from)
            .unwrap_or_else(|| {
                columns.push(0);
                columns.len() - 1
            });
        columns[column] = to;
        blocks[index].column = column as u8;
        group_end = if index == group_start {
            to
        } else {
            group_end.max(to)
        };
    }
    for block in &mut blocks[group_start..] {
        block.columns = columns.len().max(1) as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::model::{Repeat, RepeatUnit};

    /// Monday.
    const MON: Date = Date::new(2026, 12, 7);

    fn data_with(events: Vec<Event>) -> CalendarData {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0xFF_0A84FF), ("Trabalho", 0xFF_AF52DE)]);
        for mut event in events {
            event.id = data.new_id();
            if event.calendar == 0 {
                event.calendar = data.calendars[0].id;
            }
            data.events.push(event);
        }
        data
    }

    fn timed(title: &str, from: DateTime, to: DateTime) -> Event {
        Event {
            title: title.into(),
            start: from,
            end: to,
            ..Event::default()
        }
    }

    fn places(grid: &TimeGrid, data: &CalendarData, day: u8) -> Vec<(String, u8, u8)> {
        grid.blocks
            .iter()
            .filter(|block| block.day == day)
            .map(|block| {
                (
                    data.event(block.event).unwrap().title.clone(),
                    block.column,
                    block.columns,
                )
            })
            .collect()
    }

    #[test]
    fn events_that_overlap_share_the_day_side_by_side() {
        let data = data_with(vec![
            timed("a", MON.at(9, 0), MON.at(11, 0)),
            timed("b", MON.at(10, 0), MON.at(12, 0)),
            timed("c", MON.at(11, 0), MON.at(13, 0)),
            timed("alone", MON.at(15, 0), MON.at(16, 0)),
        ]);
        let grid = TimeGrid::new(&data, MON, 1, 2);

        assert_eq!(
            places(&grid, &data, 0),
            [
                ("a".to_string(), 0, 2),
                ("b".to_string(), 1, 2),
                // Free again once "a" is over, but still sharing the width with "b".
                ("c".to_string(), 0, 2),
                ("alone".to_string(), 0, 1),
            ]
        );
    }

    #[test]
    fn the_longer_of_two_that_start_together_goes_first() {
        let data = data_with(vec![
            timed("short", MON.at(9, 0), MON.at(9, 30)),
            timed("long", MON.at(9, 0), MON.at(12, 0)),
            timed("third", MON.at(9, 15), MON.at(10, 0)),
        ]);
        let grid = TimeGrid::new(&data, MON, 1, 2);

        assert_eq!(
            places(&grid, &data, 0),
            [
                ("long".to_string(), 0, 3),
                ("short".to_string(), 1, 3),
                ("third".to_string(), 2, 3),
            ]
        );
    }

    #[test]
    fn a_short_event_takes_the_room_it_is_drawn_in() {
        let data = data_with(vec![
            timed("five minutes", MON.at(10, 0), MON.at(10, 5)),
            timed("right after", MON.at(10, 10), MON.at(10, 40)),
            timed("clear of it", MON.at(10, 20), MON.at(10, 50)),
        ]);
        let grid = TimeGrid::new(&data, MON, 1, 2);
        let short = grid.blocks[0];

        assert_eq!((short.from, short.to), (600, 605));
        assert_eq!(short.drawn_to(), 620);
        assert_eq!(
            places(&grid, &data, 0),
            [
                ("five minutes".to_string(), 0, 2),
                ("right after".to_string(), 1, 2),
                ("clear of it".to_string(), 0, 2),
            ]
        );
    }

    #[test]
    fn an_event_past_midnight_is_a_piece_on_each_day() {
        let data = data_with(vec![timed(
            "party",
            MON.at(22, 0),
            MON.add_days(1).at(2, 30),
        )]);
        let grid = TimeGrid::new(&data, MON, 7, 2);

        assert_eq!(grid.blocks.len(), 2);
        let (first, second) = (grid.blocks[0], grid.blocks[1]);
        assert_eq!((first.day, first.from, first.to), (0, 22 * 60, 24 * 60));
        assert!(first.opens && !first.closes);
        assert_eq!((second.day, second.from, second.to), (1, 0, 150));
        assert!(!second.opens && second.closes);
        // Both pieces name the occurrence they are of.
        assert_eq!(first.start, second.start);
        assert!(grid.strip.chips.is_empty());

        // On the day view of the second day only its piece shows.
        let day = TimeGrid::new(&data, MON.add_days(1), 1, 2);
        assert_eq!(day.blocks.len(), 1);
        assert_eq!((day.blocks[0].day, day.blocks[0].to), (0, 150));
    }

    #[test]
    fn whole_days_go_to_the_strip_and_not_among_the_hours() {
        let data = data_with(vec![
            Event {
                title: "fair".into(),
                start: MON.add_days(1).midnight(),
                end: MON.add_days(4).midnight(),
                all_day: true,
                ..Event::default()
            },
            // Not marked all day, but two days long.
            timed("trip", MON.at(8, 0), MON.add_days(2).at(8, 0)),
            timed("gym", MON.at(7, 0), MON.at(8, 0)),
        ]);
        let grid = TimeGrid::new(&data, MON, 7, 3);

        assert_eq!(places(&grid, &data, 0), [("gym".to_string(), 0, 1)]);
        assert_eq!(grid.blocks.len(), 1);
        let mut strip: Vec<(u8, u8, u8)> = grid
            .strip
            .chips
            .iter()
            .map(|chip| (chip.first_col, chip.last_col, chip.lane))
            .collect();
        strip.sort_unstable();
        assert_eq!(strip, [(0, 2, 0), (1, 3, 1)]);
        assert!(grid.strip.chips.iter().all(|chip| chip.bar));
        assert_eq!(grid.strip_lanes(3), 2);

        // A day's strip keeps only what is on that day.
        let day = TimeGrid::new(&data, MON.add_days(3), 1, 3);
        assert_eq!(day.strip.chips.len(), 1);
        assert_eq!(
            (day.strip.chips[0].first_col, day.strip.chips[0].last_col),
            (0, 0)
        );
        assert!(!day.strip.chips[0].opens && day.strip.chips[0].closes);
        assert_eq!(day.strip_lanes(3), 1);
    }

    #[test]
    fn a_full_strip_counts_what_it_leaves_out() {
        let all_day = |title: &str| Event {
            title: title.into(),
            start: MON.midnight(),
            end: MON.add_days(1).midnight(),
            all_day: true,
            ..Event::default()
        };
        let data = data_with(vec![all_day("a"), all_day("b"), all_day("c")]);
        let grid = TimeGrid::new(&data, MON, 7, 2);

        assert_eq!(grid.strip.chips.len(), 1);
        assert_eq!(grid.strip.hidden[0], 2);
        assert_eq!(grid.strip_lanes(2), 2);
        assert_eq!(
            TimeGrid::new(&data, MON.add_days(1), 7, 2).strip_lanes(2),
            0
        );
    }

    #[test]
    fn repeats_and_hidden_calendars_follow_the_same_rules_as_the_month() {
        let mut data = data_with(vec![Event {
            repeat: Repeat::every(RepeatUnit::Day),
            ..timed("class", MON.at(19, 0), MON.at(20, 0))
        }]);
        let grid = TimeGrid::new(&data, MON, 7, 2);
        assert_eq!(grid.blocks.len(), 7);
        assert_eq!(
            grid.blocks.iter().map(|b| b.day).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5, 6]
        );
        assert_eq!(grid.date(3), MON.add_days(3));
        assert_eq!(grid.day_of(MON.add_days(6)), Some(6));
        assert_eq!(grid.day_of(MON.add_days(7)), None);
        assert_eq!(grid.day_of(MON.add_days(-1)), None);

        data.calendars[0].visible = false;
        assert!(TimeGrid::new(&data, MON, 7, 2).blocks.is_empty());
    }
}

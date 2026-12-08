//! What the month page shows: each week's events laid in lanes, so one that lasts several days
//! is a single bar across them, and what does not fit becomes "+N more".

use super::date::{Date, DateTime, Weekday, month_grid};
use super::model::{CalendarData, Event, ItemId};
use super::recur::{Occurrence, occurrences};

/// One piece of an event in one week of the page: a run of days in one lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonthChip {
    pub event: ItemId,
    /// The occurrence it is a piece of.
    pub start: DateTime,
    pub end: DateTime,
    /// Columns of the week it covers, both included (0 is the week's first day).
    pub first_col: u8,
    pub last_col: u8,
    pub lane: u8,
    /// Drawn as a filled bar (all day, or lasting past midnight) rather than a dot and a title.
    pub bar: bool,
    /// The occurrence begins / ends inside this piece, so that end of the bar is rounded.
    pub opens: bool,
    pub closes: bool,
}

/// One week of the page.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeekRow {
    pub chips: Vec<MonthChip>,
    /// Events left out of each day for lack of room.
    pub hidden: [u16; 7],
}

/// A month's page: its 42 days and what each week shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthPage {
    /// First day of the month on show.
    pub month: Date,
    pub days: [Date; 42],
    pub weeks: [WeekRow; 6],
}

impl MonthPage {
    /// The page of `month` (any day in it) with room for `lanes` events per day.
    pub fn new(data: &CalendarData, month: Date, first: Weekday, lanes: usize) -> Self {
        let month = month.first_of_month();
        let days = month_grid(month.year, month.month, first);
        let weeks = std::array::from_fn(|week| week_row(data, days[week * 7], lanes));
        Self { month, days, weeks }
    }

    /// Where `date` is on the page: (week, column).
    pub fn position(&self, date: Date) -> Option<(usize, usize)> {
        let offset = self.days[0].to_days();
        let index = usize::try_from(date.to_days() - offset).ok()?;
        (index < 42).then_some((index / 7, index % 7))
    }
}

/// The last day an occurrence touches: one that ends at midnight does not reach the next day.
pub(super) fn last_day(occurrence: &Occurrence) -> Date {
    if occurrence.end > occurrence.start {
        occurrence.end.add_minutes(-1).date
    } else {
        occurrence.start.date
    }
}

struct Piece {
    occurrence: Occurrence,
    first_col: u8,
    last_col: u8,
    bar: bool,
    opens: bool,
    closes: bool,
    title: String,
}

fn week_row(data: &CalendarData, week_start: Date, lanes: usize) -> WeekRow {
    lay_days(data, week_start, 7, lanes, |event, occurrence| {
        Some(event.all_day || occurrence.start.date != last_day(occurrence))
    })
}

/// Lays the events of the `days` days from `first` (seven at most) in lanes, `lanes` of them
/// on show. `bar` says how an occurrence is drawn: `None` leaves it out, `Some(true)` is a
/// filled bar, `Some(false)` a dot and a title.
pub(super) fn lay_days(
    data: &CalendarData,
    first: Date,
    days: usize,
    lanes: usize,
    bar: impl Fn(&Event, &Occurrence) -> Option<bool>,
) -> WeekRow {
    let days = days.clamp(1, 7) as i64;
    let after = first.add_days(days);
    let (from, to) = (first.midnight(), after.midnight());
    let mut pieces: Vec<Piece> = Vec::new();
    for event in data.events.iter().filter(|event| data.shows(event)) {
        for occurrence in occurrences(event, from, to) {
            let Some(bar) = bar(event, &occurrence) else {
                continue;
            };
            let (start, last) = (occurrence.start.date, last_day(&occurrence));
            let first_col = (start.to_days() - first.to_days()).clamp(0, days - 1) as u8;
            let last_col = (last.to_days() - first.to_days()).clamp(0, days - 1) as u8;
            pieces.push(Piece {
                occurrence,
                first_col,
                last_col,
                bar,
                opens: start >= first,
                closes: last < after,
                title: event.title.to_lowercase(),
            });
        }
    }
    // Bars first, the longest and earliest on top, so they run unbroken; then the day's own
    // events by the clock.
    pieces.sort_by(|a, b| {
        b.bar
            .cmp(&a.bar)
            .then(a.first_col.cmp(&b.first_col))
            .then((b.last_col - b.first_col).cmp(&(a.last_col - a.first_col)))
            .then(a.occurrence.start.cmp(&b.occurrence.start))
            .then_with(|| a.title.cmp(&b.title))
            .then(a.occurrence.event.cmp(&b.occurrence.event))
    });

    let mut taken: Vec<[bool; 7]> = Vec::new();
    let mut placed: Vec<(usize, &Piece)> = Vec::with_capacity(pieces.len());
    for piece in &pieces {
        let span = usize::from(piece.first_col)..=usize::from(piece.last_col);
        let lane = taken
            .iter()
            .position(|days| span.clone().all(|col| !days[col]))
            .unwrap_or_else(|| {
                taken.push([false; 7]);
                taken.len() - 1
            });
        for col in span {
            taken[lane][col] = true;
        }
        placed.push((lane, piece));
    }

    // A day with more than fits gives its last lane to "+N more".
    let overflows: [bool; 7] = std::array::from_fn(|col| {
        taken
            .iter()
            .enumerate()
            .any(|(lane, days)| lane >= lanes && days[col])
    });
    let shows = |lane: usize, col: usize| {
        lanes > 0 && (lane + 1 < lanes || (lane + 1 == lanes && !overflows[col]))
    };
    let mut row = WeekRow::default();
    for (lane, piece) in placed {
        let mut run: Option<(u8, u8)> = None;
        let flush = |run: &mut Option<(u8, u8)>, chips: &mut Vec<MonthChip>| {
            if let Some((first_col, last_col)) = run.take() {
                chips.push(MonthChip {
                    event: piece.occurrence.event,
                    start: piece.occurrence.start,
                    end: piece.occurrence.end,
                    first_col,
                    last_col,
                    lane: lane as u8,
                    bar: piece.bar,
                    opens: piece.opens && first_col == piece.first_col,
                    closes: piece.closes && last_col == piece.last_col,
                });
            }
        };
        for col in piece.first_col..=piece.last_col {
            if shows(lane, usize::from(col)) {
                run = Some(run.map_or((col, col), |(first, _)| (first, col)));
            } else {
                row.hidden[usize::from(col)] += 1;
                flush(&mut run, &mut row.chips);
            }
        }
        flush(&mut run, &mut row.chips);
    }
    row
}

/// What happens on `day`, as the agenda lists it: whole-day events first, then by the clock.
pub fn day_agenda(data: &CalendarData, day: Date) -> Vec<Occurrence> {
    let (from, to) = (day.midnight(), day.add_days(1).midnight());
    let mut found: Vec<(bool, Occurrence, String)> = Vec::new();
    for event in data.events.iter().filter(|event| data.shows(event)) {
        for occurrence in occurrences(event, from, to) {
            let whole = event.all_day || (occurrence.start <= from && occurrence.end >= to);
            found.push((whole, occurrence, event.title.to_lowercase()));
        }
    }
    found.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(a.1.start.cmp(&b.1.start))
            .then_with(|| a.2.cmp(&b.2))
            .then(a.1.event.cmp(&b.1.event))
    });
    found
        .into_iter()
        .map(|(_, occurrence, _)| occurrence)
        .collect()
}

/// Which of the days in `[from, to)` have something on them, as a colour each: that of the
/// day's first event (ARGB). For the dots under a small month's days.
pub fn marked_days(data: &CalendarData, from: Date, to: Date) -> Vec<(Date, u32)> {
    let mut marks: Vec<(Date, DateTime, u32)> = Vec::new();
    for event in data.events.iter().filter(|event| data.shows(event)) {
        let color = data.calendar_color(event.calendar);
        for occurrence in occurrences(event, from.midnight(), to.midnight()) {
            let mut day = occurrence.start.date.max(from);
            let last = last_day(&occurrence);
            while day <= last && day < to {
                marks.push((day, occurrence.start, color));
                day = day.add_days(1);
            }
        }
    }
    marks.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    marks.dedup_by_key(|mark| mark.0);
    marks
        .into_iter()
        .map(|(day, _, color)| (day, color))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::model::{Event, Repeat, RepeatUnit};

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

    fn timed(title: &str, day: Date, hour: u8) -> Event {
        Event {
            title: title.into(),
            start: day.at(hour, 0),
            end: day.at(hour + 1, 0),
            ..Event::default()
        }
    }

    fn whole_days(title: &str, first: Date, days: i64) -> Event {
        Event {
            title: title.into(),
            start: first.midnight(),
            end: first.add_days(days).midnight(),
            all_day: true,
            ..Event::default()
        }
    }

    // December 2026 starts on a Tuesday; with weeks from Sunday the page opens on Nov 29.
    const DEC: Date = Date::new(2026, 12, 1);

    #[test]
    fn the_page_has_six_weeks_from_the_week_of_the_first() {
        let page = MonthPage::new(
            &CalendarData::default(),
            Date::new(2026, 12, 17),
            Weekday::Sunday,
            3,
        );
        assert_eq!(page.month, DEC);
        assert_eq!(page.days[0], Date::new(2026, 11, 29));
        assert_eq!(page.days[41], Date::new(2027, 1, 9));
        assert_eq!(page.position(Date::new(2026, 12, 7)), Some((1, 1)));
        assert_eq!(page.position(Date::new(2026, 11, 28)), None);
        assert_eq!(page.position(Date::new(2027, 1, 10)), None);
        let monday = MonthPage::new(&CalendarData::default(), DEC, Weekday::Monday, 3);
        assert_eq!(monday.days[0], Date::new(2026, 11, 30));
    }

    #[test]
    fn a_day_lists_its_events_by_the_clock_under_the_whole_day_ones() {
        let day = Date::new(2026, 12, 7);
        let data = data_with(vec![
            timed("Dentista", day, 15),
            timed("Academia", day, 7),
            whole_days("Feriado", day, 1),
        ]);
        let page = MonthPage::new(&data, DEC, Weekday::Sunday, 4);
        let chips = &page.weeks[1].chips;
        let titles: Vec<(&str, u8, bool)> = chips
            .iter()
            .map(|chip| {
                (
                    data.event(chip.event).unwrap().title.as_str(),
                    chip.lane,
                    chip.bar,
                )
            })
            .collect();
        assert_eq!(
            titles,
            [
                ("Feriado", 0, true),
                ("Academia", 1, false),
                ("Dentista", 2, false)
            ]
        );
        assert!(
            chips
                .iter()
                .all(|chip| (chip.first_col, chip.last_col) == (1, 1))
        );
        assert_eq!(page.weeks[1].hidden, [0; 7]);
        let agenda: Vec<&str> = day_agenda(&data, day)
            .iter()
            .map(|o| data.event(o.event).unwrap().title.as_str())
            .collect();
        assert_eq!(agenda, ["Feriado", "Academia", "Dentista"]);
    }

    #[test]
    fn an_event_over_several_days_is_one_bar_cut_at_the_week() {
        // Friday the 4th to Tuesday the 8th.
        let data = data_with(vec![whole_days("Viagem", Date::new(2026, 12, 4), 5)]);
        let page = MonthPage::new(&data, DEC, Weekday::Sunday, 3);
        let first = page.weeks[0].chips[0];
        assert_eq!((first.first_col, first.last_col), (5, 6));
        assert!(first.opens && !first.closes && first.bar);
        let second = page.weeks[1].chips[0];
        assert_eq!((second.first_col, second.last_col), (0, 2));
        assert!(!second.opens && second.closes);
        assert!(page.weeks[2].chips.is_empty());
    }

    #[test]
    fn a_timed_event_past_midnight_is_a_bar_but_one_ending_at_midnight_is_not() {
        let day = Date::new(2026, 12, 9);
        let data = data_with(vec![
            Event {
                title: "Festa".into(),
                start: day.at(22, 0),
                end: day.add_days(1).at(2, 0),
                ..Event::default()
            },
            Event {
                title: "Cinema".into(),
                start: day.at(22, 0),
                end: day.add_days(1).midnight(),
                ..Event::default()
            },
        ]);
        let page = MonthPage::new(&data, DEC, Weekday::Sunday, 3);
        let chip = |title: &str| {
            *page.weeks[1]
                .chips
                .iter()
                .find(|chip| data.event(chip.event).unwrap().title == title)
                .unwrap()
        };
        assert_eq!(
            (
                chip("Festa").first_col,
                chip("Festa").last_col,
                chip("Festa").bar
            ),
            (3, 4, true)
        );
        assert_eq!(
            (
                chip("Cinema").first_col,
                chip("Cinema").last_col,
                chip("Cinema").bar
            ),
            (3, 3, false)
        );
        // The agenda of the 10th has the party's tail, not the film.
        let next: Vec<ItemId> = day_agenda(&data, day.add_days(1))
            .iter()
            .map(|o| o.event)
            .collect();
        assert_eq!(next, [chip("Festa").event]);
    }

    #[test]
    fn what_does_not_fit_is_counted_and_the_last_lane_is_left_for_the_count() {
        let day = Date::new(2026, 12, 10);
        let data = data_with(
            (0..5)
                .map(|i| timed(&format!("Evento {i}"), day, 8 + i))
                .collect(),
        );
        let page = MonthPage::new(&data, DEC, Weekday::Sunday, 3);
        let row = &page.weeks[1];
        // Three lanes: two events and "+3 more".
        assert_eq!(row.chips.len(), 2);
        assert_eq!(row.hidden[4], 3);
        // Exactly three events fill the three lanes, with nothing hidden.
        let data = data_with(
            (0..3)
                .map(|i| timed(&format!("Evento {i}"), day, 8 + i))
                .collect(),
        );
        let row = &MonthPage::new(&data, DEC, Weekday::Sunday, 3).weeks[1];
        assert_eq!((row.chips.len(), row.hidden[4]), (3, 0));
        // No room at all: everything is counted.
        let row = &MonthPage::new(&data, DEC, Weekday::Sunday, 0).weeks[1];
        assert_eq!((row.chips.len(), row.hidden[4]), (0, 3));
    }

    #[test]
    fn a_bar_is_cut_only_on_the_days_that_overflow() {
        let monday = Date::new(2026, 12, 7);
        // Two bars over Monday and Tuesday take lanes 0 and 1; Monday then gets two more.
        let data = data_with(vec![
            whole_days("A", monday, 2),
            whole_days("B", monday, 2),
            timed("C", monday, 9),
            timed("D", monday, 10),
        ]);
        let row = &MonthPage::new(&data, DEC, Weekday::Sunday, 2).weeks[1];
        // Monday overflows (4 events, 2 lanes): one bar and "+3". Tuesday shows both bars.
        assert_eq!(row.hidden[1], 3);
        assert_eq!(row.hidden[2], 0);
        let spans: Vec<(u8, u8, u8)> = row
            .chips
            .iter()
            .map(|chip| (chip.lane, chip.first_col, chip.last_col))
            .collect();
        assert_eq!(spans, [(0, 1, 2), (1, 2, 2)]);
        let cut = row.chips[1];
        assert!(!cut.opens && cut.closes);
    }

    #[test]
    fn hidden_calendars_and_skipped_days_do_not_show() {
        let day = Date::new(2026, 12, 7);
        let mut weekly = timed("Aula", day, 19);
        weekly.repeat = Repeat::every(RepeatUnit::Week);
        weekly.skipped = vec![day.add_days(7)];
        let mut data = data_with(vec![weekly, timed("Reunião", day, 10)]);
        data.events[1].calendar = data.calendars[1].id;
        data.calendars[1].visible = false;
        let page = MonthPage::new(&data, DEC, Weekday::Sunday, 3);
        let count = |week: usize| page.weeks[week].chips.len();
        assert_eq!((count(1), count(2), count(3)), (1, 0, 1));
        let marks = marked_days(&data, DEC, DEC.add_months(1));
        let days: Vec<u8> = marks.iter().map(|(date, _)| date.day).collect();
        assert_eq!(days, [7, 21, 28]);
        assert!(marks.iter().all(|&(_, color)| color == 0xFF_0A84FF));
    }
}

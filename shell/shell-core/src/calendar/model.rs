//! What the Calendar app keeps: events, alarms, timers, the stopwatch and world clocks
//! (`CalendarData`, written only by the app), and what the shell keeps about ringing them
//! (`Runtime`, written only by the shell). Two files with one writer each, so neither side
//! ever overwrites the other's change.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::date::{Date, DateTime, TimeOfDay, Weekday, WeekdaySet};
use super::strings::{DEFAULT_CALENDAR_COLORS, calendar_strings};
use crate::i18n::Language;

/// Identifies an event, alarm, timer, calendar or world clock within `CalendarData`.
pub type ItemId = u64;

pub const DATA_VERSION: u32 = 1;
/// The most alerts one event keeps.
pub const MAX_REMINDERS: usize = 2;
/// How long a snoozed alarm waits, in minutes.
pub const SNOOZE_MINUTES: i64 = 9;

/// A named group of events with its colour (Personal, Work).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarInfo {
    pub id: ItemId,
    pub name: String,
    /// `0xRRGGBB`.
    pub color: u32,
    /// Whether its events show.
    pub visible: bool,
}

impl Default for CalendarInfo {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            color: 0x0A_84_FF,
            visible: true,
        }
    }
}

/// How often an event repeats.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatUnit {
    #[default]
    Never,
    Day,
    Week,
    Month,
    Year,
}

/// An event's repetition: every `interval` units, until `until` (included) when set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Repeat {
    pub unit: RepeatUnit,
    pub interval: u16,
    pub until: Option<Date>,
}

impl Default for Repeat {
    fn default() -> Self {
        Self {
            unit: RepeatUnit::Never,
            interval: 1,
            until: None,
        }
    }
}

impl Repeat {
    pub const fn every(unit: RepeatUnit) -> Self {
        Self {
            unit,
            interval: 1,
            until: None,
        }
    }

    pub const fn repeats(self) -> bool {
        !matches!(self.unit, RepeatUnit::Never)
    }
}

/// Something marked on the calendar.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    pub id: ItemId,
    pub calendar: ItemId,
    pub title: String,
    pub location: String,
    pub notes: String,
    /// When its first occurrence starts.
    pub start: DateTime,
    /// When its first occurrence ends, not included. An all-day event starts at midnight and
    /// ends at midnight after its last day.
    pub end: DateTime,
    pub all_day: bool,
    pub repeat: Repeat,
    /// Alerts, in minutes before each occurrence starts (0: when it starts).
    pub reminders: Vec<u32>,
    /// Start days of occurrences taken out ("delete only this one").
    pub skipped: Vec<Date>,
}

impl Event {
    /// How long each occurrence lasts, at least one minute.
    pub fn duration_minutes(&self) -> i64 {
        self.start.minutes_until(self.end).max(1)
    }
}

/// An alarm clock: rings at `time` on `days`, or once when `days` is empty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alarm {
    pub id: ItemId,
    pub label: String,
    pub time: TimeOfDay,
    pub days: WeekdaySet,
    pub enabled: bool,
    /// When it was last switched on or edited: an alarm with no days rings once after this.
    pub armed_at: DateTime,
    /// Which of the system's alarm sounds, 1 to 10.
    pub sound: u8,
    pub snooze: bool,
}

impl Default for Alarm {
    fn default() -> Self {
        Self {
            id: 0,
            label: String::new(),
            time: TimeOfDay::new(7, 0),
            days: WeekdaySet::EMPTY,
            enabled: true,
            armed_at: DateTime::default(),
            sound: 1,
            snooze: true,
        }
    }
}

impl Alarm {
    /// Whether it still has a ring ahead: switched on and, with no days, not rung since.
    pub fn is_active(&self, runtime: &Runtime) -> bool {
        self.enabled
            && (!self.days.is_empty()
                || runtime
                    .alarm_fired
                    .get(&self.id)
                    .is_none_or(|&fired| fired < self.armed_at))
    }

    /// The first ring after `after` (not at it), or `None` when it has none left. `after` is
    /// usually now; an alarm with no days rings at its time today if still ahead, else tomorrow.
    pub fn next_ring(&self, runtime: &Runtime, after: DateTime) -> Option<DateTime> {
        if !self.is_active(runtime) {
            return None;
        }
        // Never before it was switched on: an alarm set for 7:00 at 8:00 waits for tomorrow.
        let after = after.max(self.armed_at);
        (0..=7)
            .map(|ahead| DateTime {
                date: after.date.add_days(ahead),
                time: self.time,
            })
            .find(|&ring| {
                ring > after && (self.days.is_empty() || self.days.contains(ring.date.weekday()))
            })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerState {
    #[default]
    Idle,
    /// Counting down to `ends_at_ms` (milliseconds since the Unix epoch).
    Running {
        ends_at_ms: u64,
    },
    Paused {
        remaining_ms: u64,
    },
}

/// A countdown.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Timer {
    pub id: ItemId,
    pub label: String,
    pub duration_ms: u64,
    pub state: TimerState,
    pub sound: u8,
}

impl Timer {
    /// What is left at `now_ms`: the whole duration before it starts, nothing once it ended.
    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        match self.state {
            TimerState::Idle => self.duration_ms,
            TimerState::Running { ends_at_ms } => ends_at_ms.saturating_sub(now_ms),
            TimerState::Paused { remaining_ms } => remaining_ms,
        }
    }

    pub fn start(&mut self, now_ms: u64) {
        let remaining = match self.state {
            TimerState::Paused { remaining_ms } => remaining_ms,
            _ => self.duration_ms,
        };
        self.state = TimerState::Running {
            ends_at_ms: now_ms + remaining,
        };
    }

    pub fn pause(&mut self, now_ms: u64) {
        if let TimerState::Running { ends_at_ms } = self.state {
            self.state = TimerState::Paused {
                remaining_ms: ends_at_ms.saturating_sub(now_ms),
            };
        }
    }

    pub fn reset(&mut self) {
        self.state = TimerState::Idle;
    }

    /// Whether it ran out: it was running and its end came.
    pub const fn is_finished(&self, now_ms: u64) -> bool {
        matches!(self.state, TimerState::Running { ends_at_ms } if ends_at_ms <= now_ms)
    }

    /// Whether it is counting down now.
    pub const fn is_counting(&self, now_ms: u64) -> bool {
        matches!(self.state, TimerState::Running { ends_at_ms } if ends_at_ms > now_ms)
    }

    /// How much of it is left, from 1 (all of it) to 0.
    pub fn left(&self, now_ms: u64) -> f32 {
        if self.duration_ms == 0 {
            return 0.0;
        }
        (self.remaining_ms(now_ms) as f64 / self.duration_ms as f64).clamp(0.0, 1.0) as f32
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopwatchState {
    #[default]
    Idle,
    /// Running since `started_ms`, on top of `carried_ms` from before the last pause.
    Running {
        started_ms: u64,
        carried_ms: u64,
    },
    Paused {
        elapsed_ms: u64,
    },
}

/// The stopwatch, kept in the file so it keeps counting with the app closed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stopwatch {
    pub state: StopwatchState,
    /// The total time at each lap mark, oldest first.
    pub laps: Vec<u64>,
}

impl Stopwatch {
    pub fn elapsed_ms(&self, now_ms: u64) -> u64 {
        match self.state {
            StopwatchState::Idle => 0,
            StopwatchState::Running {
                started_ms,
                carried_ms,
            } => carried_ms + now_ms.saturating_sub(started_ms),
            StopwatchState::Paused { elapsed_ms } => elapsed_ms,
        }
    }

    pub const fn is_running(&self) -> bool {
        matches!(self.state, StopwatchState::Running { .. })
    }

    pub fn start(&mut self, now_ms: u64) {
        if !self.is_running() {
            self.state = StopwatchState::Running {
                started_ms: now_ms,
                carried_ms: self.elapsed_ms(now_ms),
            };
        }
    }

    pub fn pause(&mut self, now_ms: u64) {
        if self.is_running() {
            self.state = StopwatchState::Paused {
                elapsed_ms: self.elapsed_ms(now_ms),
            };
        }
    }

    /// Marks a lap while running.
    pub fn lap(&mut self, now_ms: u64) {
        if self.is_running() {
            self.laps.push(self.elapsed_ms(now_ms));
        }
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Each lap's own time, oldest first.
    pub fn lap_times(&self) -> Vec<u64> {
        let mut last = 0;
        self.laps
            .iter()
            .map(|&mark| {
                let lap = mark.saturating_sub(last);
                last = mark;
                lap
            })
            .collect()
    }
}

/// A city on the world clock: `zone` is the platform's time zone name for it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorldClock {
    pub id: ItemId,
    pub city: String,
    pub zone: String,
}

/// The app's sections, in the order its sidebar lists them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    #[default]
    Calendar,
    Alarms,
    Timer,
    Stopwatch,
    WorldClock,
}

impl Section {
    pub const ALL: [Self; 5] = [
        Self::Calendar,
        Self::Alarms,
        Self::Timer,
        Self::Stopwatch,
        Self::WorldClock,
    ];

    /// Its place in [`Self::ALL`].
    pub const fn index(self) -> usize {
        self as usize
    }
}

/// How the calendar is looked at.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarView {
    Day,
    Week,
    #[default]
    Month,
    Year,
}

/// The app's own choices, kept with the data.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarSettings {
    /// The day weeks start on; `None` follows the system.
    pub week_start: Option<Weekday>,
    pub view: CalendarView,
    /// The window's place and size when last closed (`x, y, width, height` in pixels).
    pub window: Option<(i32, i32, i32, i32)>,
}

/// Everything the Calendar app keeps (`calendar.json`). Only the app writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarData {
    pub version: u32,
    /// The id the next new item gets.
    pub next_id: ItemId,
    pub calendars: Vec<CalendarInfo>,
    pub events: Vec<Event>,
    pub alarms: Vec<Alarm>,
    pub timers: Vec<Timer>,
    pub stopwatch: Stopwatch,
    pub world_clocks: Vec<WorldClock>,
    pub settings: CalendarSettings,
}

impl Default for CalendarData {
    fn default() -> Self {
        Self {
            version: DATA_VERSION,
            next_id: 1,
            calendars: Vec::new(),
            events: Vec::new(),
            alarms: Vec::new(),
            timers: Vec::new(),
            stopwatch: Stopwatch::default(),
            world_clocks: Vec::new(),
            settings: CalendarSettings::default(),
        }
    }
}

impl CalendarData {
    /// A new id, never handed out before in this file.
    pub fn new_id(&mut self) -> ItemId {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    /// Makes sure there is a calendar to put events in: the given ones when none exists.
    pub fn ensure_calendars(&mut self, defaults: &[(&str, u32)]) {
        if !self.calendars.is_empty() {
            return;
        }
        for &(name, color) in defaults {
            let id = self.new_id();
            self.calendars.push(CalendarInfo {
                id,
                name: name.to_string(),
                color,
                visible: true,
            });
        }
    }

    /// Names the calendars a new file starts with in `lang`. Only those still as they were made,
    /// by name and colour: one the user named is theirs.
    pub fn translate_default_calendars(&mut self, lang: Language) {
        let names = calendar_strings(lang).default_calendars;
        for calendar in &mut self.calendars {
            let made_as = Language::ALL.into_iter().find_map(|from| {
                calendar_strings(from)
                    .default_calendars
                    .into_iter()
                    .zip(DEFAULT_CALENDAR_COLORS)
                    .position(|(name, color)| calendar.name == name && calendar.color == color)
            });
            if let Some(index) = made_as {
                calendar.name = names[index].to_string();
            }
        }
    }

    pub fn calendar(&self, id: ItemId) -> Option<&CalendarInfo> {
        self.calendars.iter().find(|c| c.id == id)
    }

    /// The calendar's colour, or the first calendar's for an event whose calendar is gone.
    pub fn calendar_color(&self, id: ItemId) -> u32 {
        self.calendar(id)
            .or(self.calendars.first())
            .map_or(CalendarInfo::default().color, |c| c.color)
    }

    /// Whether an event shows: its calendar is visible, or no longer exists.
    pub fn shows(&self, event: &Event) -> bool {
        self.calendar(event.calendar).is_none_or(|c| c.visible)
    }

    pub fn event(&self, id: ItemId) -> Option<&Event> {
        self.events.iter().find(|e| e.id == id)
    }

    pub fn event_mut(&mut self, id: ItemId) -> Option<&mut Event> {
        self.events.iter_mut().find(|e| e.id == id)
    }

    pub fn alarm(&self, id: ItemId) -> Option<&Alarm> {
        self.alarms.iter().find(|a| a.id == id)
    }

    pub fn timer(&self, id: ItemId) -> Option<&Timer> {
        self.timers.iter().find(|t| t.id == id)
    }
}

/// What the shell remembers about ringing (`calendar-runtime.json`). Only the shell writes it;
/// the app reads it to show which one-time alarms already rang.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Runtime {
    /// Everything due up to this minute was dealt with.
    pub checked_until: Option<DateTime>,
    /// When each alarm last rang.
    pub alarm_fired: BTreeMap<ItemId, DateTime>,
    /// Alarms waiting out a snooze, and when (milliseconds since the Unix epoch) each rings.
    pub snoozed: BTreeMap<ItemId, u64>,
    /// Timers already announced, by the instant each ended.
    pub timers_done: BTreeMap<ItemId, u64>,
    /// How many times in a row each alarm snoozed itself, rung with nobody there to answer.
    pub auto_snoozes: BTreeMap<ItemId, u8>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u8, hour: u8, minute: u8) -> DateTime {
        // December 2026: the 7th is a Monday.
        Date::new(2026, 12, day).at(hour, minute)
    }

    #[test]
    fn a_one_time_alarm_rings_once_then_counts_as_off() {
        let alarm = Alarm {
            id: 3,
            time: TimeOfDay::new(7, 0),
            armed_at: at(7, 8, 0),
            ..Alarm::default()
        };
        let mut runtime = Runtime::default();
        // Set at 8:00 for 7:00: tomorrow, not the 7:00 already gone.
        assert_eq!(alarm.next_ring(&runtime, at(7, 8, 0)), Some(at(8, 7, 0)));
        assert_eq!(alarm.next_ring(&runtime, at(8, 6, 59)), Some(at(8, 7, 0)));
        runtime.alarm_fired.insert(3, at(8, 7, 0));
        assert!(!alarm.is_active(&runtime));
        assert_eq!(alarm.next_ring(&runtime, at(8, 7, 0)), None);
        // Switched on again later: one more ring.
        let again = Alarm {
            armed_at: at(8, 9, 0),
            ..alarm
        };
        assert!(again.is_active(&runtime));
        assert_eq!(again.next_ring(&runtime, at(8, 9, 0)), Some(at(9, 7, 0)));
    }

    #[test]
    fn a_weekday_alarm_rings_on_its_days_only_and_keeps_ringing() {
        let alarm = Alarm {
            id: 1,
            time: TimeOfDay::new(6, 30),
            days: WeekdaySet::WEEKDAYS,
            ..Alarm::default()
        };
        let mut runtime = Runtime::default();
        // Friday the 11th after its ring: Monday the 14th, over the weekend.
        assert_eq!(
            alarm.next_ring(&runtime, at(11, 6, 30)),
            Some(at(14, 6, 30))
        );
        assert_eq!(
            alarm.next_ring(&runtime, at(11, 6, 29)),
            Some(at(11, 6, 30))
        );
        runtime.alarm_fired.insert(1, at(11, 6, 30));
        assert!(alarm.is_active(&runtime));
        let off = Alarm {
            enabled: false,
            ..alarm
        };
        assert_eq!(off.next_ring(&runtime, at(11, 0, 0)), None);
    }

    #[test]
    fn a_timer_counts_down_pauses_and_starts_again_from_what_was_left() {
        let mut timer = Timer {
            duration_ms: 60_000,
            ..Timer::default()
        };
        assert_eq!(timer.remaining_ms(5), 60_000);
        timer.start(1_000);
        assert_eq!(timer.remaining_ms(21_000), 40_000);
        timer.pause(21_000);
        assert_eq!(timer.remaining_ms(99_000), 40_000);
        timer.start(100_000);
        assert_eq!(
            timer.state,
            TimerState::Running {
                ends_at_ms: 140_000
            }
        );
        assert_eq!(timer.remaining_ms(200_000), 0);
        timer.reset();
        assert_eq!(timer.remaining_ms(0), 60_000);
    }

    #[test]
    fn the_stopwatch_keeps_its_time_over_pauses_and_splits_laps() {
        let mut watch = Stopwatch::default();
        watch.lap(10);
        assert!(watch.laps.is_empty(), "no lap before it runs");
        watch.start(1_000);
        watch.lap(4_000);
        watch.pause(6_000);
        assert_eq!(watch.elapsed_ms(60_000), 5_000);
        watch.start(10_000);
        watch.lap(12_500);
        assert_eq!(watch.elapsed_ms(13_000), 8_000);
        assert_eq!(watch.laps, vec![3_000, 7_500]);
        assert_eq!(watch.lap_times(), vec![3_000, 4_500]);
        watch.reset();
        assert_eq!(watch, Stopwatch::default());
    }

    #[test]
    fn ids_are_never_reused_and_default_calendars_come_once() {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Personal", 0x0A84FF), ("Work", 0xBF5AF2)]);
        data.ensure_calendars(&[("Again", 0)]);
        assert_eq!(data.calendars.len(), 2);
        let id = data.new_id();
        assert!(data.calendars.iter().all(|c| c.id != id));
        assert_eq!(data.calendar_color(data.calendars[1].id), 0xBF5AF2);
        // An event whose calendar was removed still shows, in the first calendar's colour.
        let orphan = Event {
            calendar: 999,
            ..Event::default()
        };
        assert!(data.shows(&orphan));
        assert_eq!(data.calendar_color(999), 0x0A84FF);
        data.calendars[0].visible = false;
        let hidden = Event {
            calendar: data.calendars[0].id,
            ..Event::default()
        };
        assert!(!data.shows(&hidden));
    }

    #[test]
    fn the_calendars_mako_made_follow_the_language_and_the_users_own_do_not() {
        let names = |data: &CalendarData| -> Vec<String> {
            data.calendars.iter().map(|c| c.name.clone()).collect()
        };
        let mut data = CalendarData::default();
        let [blue, purple, green] = DEFAULT_CALENDAR_COLORS;
        data.ensure_calendars(&[
            ("Pessoal", blue),
            ("Trabalho", purple),
            ("Escola", green),
            // Someone's own calendar that happens to have a default's name.
            ("Família", 0xFF_FF9500),
        ]);
        data.translate_default_calendars(Language::EnUs);
        assert_eq!(names(&data), ["Personal", "Work", "Escola", "Família"]);
        data.translate_default_calendars(Language::PtBr);
        assert_eq!(names(&data), ["Pessoal", "Trabalho", "Escola", "Família"]);
    }

    #[test]
    fn an_older_file_with_missing_fields_still_loads() {
        let data: CalendarData =
            serde_json::from_str(r#"{"events":[{"id":4,"title":"Dentista"}]}"#).unwrap();
        assert_eq!(data.version, DATA_VERSION);
        assert_eq!(data.events[0].title, "Dentista");
        assert_eq!(data.events[0].repeat, Repeat::default());
        let runtime: Runtime = serde_json::from_str("{}").unwrap();
        assert_eq!(runtime, Runtime::default());
    }

    #[test]
    fn a_timer_counts_down_pauses_and_finishes() {
        let mut timer = Timer {
            duration_ms: 60_000,
            ..Timer::default()
        };
        assert_eq!(timer.left(0), 1.0);
        assert!(!timer.is_counting(0) && !timer.is_finished(0));
        timer.start(1_000);
        assert!(timer.is_counting(31_000));
        assert_eq!(timer.left(31_000), 0.5);
        timer.pause(31_000);
        assert_eq!(timer.remaining_ms(90_000), 30_000);
        assert!(!timer.is_counting(90_000));
        timer.start(100_000);
        assert!(timer.is_finished(130_000) && !timer.is_counting(130_000));
        assert_eq!(timer.left(140_000), 0.0);
        timer.reset();
        assert_eq!(timer.remaining_ms(140_000), 60_000);
    }
}

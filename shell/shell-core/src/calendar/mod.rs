//! The Calendar app's data and rules: dates, events and their repetition, alarms, timers, the
//! stopwatch, world clocks, what is due when, and the files they live in.
//!
//! No clock and no time zone in here: callers pass the time, so every rule runs the same in a
//! test as on the desktop.

pub mod alerts;
pub mod cities;
pub mod clocks;
pub mod date;
pub mod live;
pub mod model;
pub mod month_view;
pub mod recur;
pub mod schedule;
pub mod store;
pub mod strings;
pub mod text;
pub mod time_grid;

pub use alerts::{Alert, AlertAction, AlertKind, AlertSound, AlertWords, alert_for};
pub use date::{Date, DateTime, MINUTES_PER_DAY, TimeOfDay, Weekday, WeekdaySet, month_grid};
pub use live::{
    AgendaKind, AgendaLine,    DEFAULT_EVENT_REMINDER_MINUTES, DEFAULT_MENUBAR_EVENT_LOOKAHEAD_MINUTES,
    DEFAULT_QUICK_EVENT_MINUTES, LiveTimer, MAX_QUICK_EVENT_MINUTES, MAX_TIMER_DURATION_MS,
    MIN_TIMER_DURATION_MS, MenuBarLiveKind, MenuBarLivePill, UpcomingEvent, active_timers, agenda,
    compute_menu_bar_live_pill, day_events, format_compact_event_lead, format_timer_countdown,
    next_timed_event, next_timer_tick_ms, primary_live_timer, search_events, upcoming_events,
};
pub use model::{
    Alarm, CalendarData, CalendarInfo, CalendarSettings, CalendarView, Event, ItemId, Repeat,
    RepeatUnit, Runtime, Section, Stopwatch, StopwatchState, Timer, TimerState, WorldClock,
};
pub use month_view::{MonthChip, MonthPage, WeekRow, day_agenda, marked_days};
pub use recur::{Occurrence, next_start_after, occurrences};
pub use schedule::{Due, DueKind, DueTime, Now, due_now, mark_handled, next_due};
pub use strings::{ALERT_CHOICES, CalendarStrings, DEFAULT_CALENDAR_COLORS, calendar_strings};
pub use time_grid::{MIN_BLOCK_MINUTES, TimeGrid, TimedBlock, whole_day};

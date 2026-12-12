//! What the Calendar says. Its texts are in each language's file, in [`crate::i18n`]; weekday and
//! month names come from [`crate::UiStrings`], shared with the top bar.

use crate::Language;
use crate::i18n::{en_us, pt_br};

/// Alerts an event can have: `None`, or minutes before it starts.
pub const ALERT_CHOICES: [Option<u32>; 7] = [
    None,
    Some(0),
    Some(5),
    Some(15),
    Some(30),
    Some(60),
    Some(24 * 60),
];

#[derive(Debug, Clone, Copy)]
pub struct CalendarStrings {
    pub lang: Language,
    pub app_name: &'static str,
    /// Calendar, Alarms, Timer, Stopwatch, World Clock.
    pub sections: [&'static str; 5],
    /// Day, Week, Month, Year.
    pub views: [&'static str; 4],
    pub today: &'static str,
    pub calendars: &'static str,
    /// Names of the calendars a new data file starts with.
    pub default_calendars: [&'static str; 3],
    pub new_event: &'static str,
    pub no_events: &'static str,
    pub all_day: &'static str,
    /// Beside the strip of whole-day events, over the hours of a day or a week.
    pub all_day_short: &'static str,
    pub starts: &'static str,
    pub ends: &'static str,
    pub repeat: &'static str,
    /// Never, every day, every week, every month, every year.
    pub repeat_units: [&'static str; 5],
    pub alert: &'static str,
    /// One per [`ALERT_CHOICES`].
    pub alerts: [&'static str; 7],
    pub calendar: &'static str,
    pub location: &'static str,
    pub notes: &'static str,
    pub title: &'static str,
    pub save: &'static str,
    pub cancel: &'static str,
    pub delete: &'static str,
    /// Asked before deleting an event that repeats; the two answers follow.
    pub delete_which: &'static str,
    pub delete_this: &'static str,
    pub delete_all: &'static str,
    /// After a count: "+3 more".
    pub more: &'static str,
    /// Joins a day and its month in a long date: "7 de dezembro".
    pub day_month_joiner: &'static str,

    // Alarms, and the banners the shell shows when something comes due.
    pub alarm: &'static str,
    pub new_alarm: &'static str,
    pub no_alarms: &'static str,
    pub no_alarms_hint: &'static str,
    /// The alarm's name, in its editor.
    pub label: &'static str,
    pub time: &'static str,
    pub days: &'static str,
    pub sound: &'static str,
    /// Before a number: "Alarme 3".
    pub sound_name: &'static str,
    pub snooze: &'static str,
    /// What an alarm with no days says: it rings once.
    pub once: &'static str,
    pub every_day: &'static str,
    pub weekdays: &'static str,
    pub weekends: &'static str,
    /// Before how long until it rings: "Toca em 7 h 12 min".
    pub rings_in: &'static str,
    pub under_a_minute: &'static str,
    pub off: &'static str,
    pub stop: &'static str,
    pub open: &'static str,
    pub close: &'static str,
    /// A timer's banner: start it again.
    pub restart: &'static str,
    pub timer: &'static str,
    pub timer_done: &'static str,
    /// An alarm ringing again after a snooze.
    pub snoozed: &'static str,
    /// Something that came due while the computer slept, shown without a sound.
    pub missed: &'static str,
    pub now: &'static str,
    /// Before how long until an event: "Em 15 min".
    pub in_prefix: &'static str,
    pub tomorrow: &'static str,

    // The timer, the stopwatch and the world clock.
    pub start: &'static str,
    pub pause: &'static str,
    pub resume: &'static str,
    pub paused: &'static str,
    pub no_timers: &'static str,
    pub no_timers_hint: &'static str,
    /// What the timer's duration field shows while empty.
    pub duration_placeholder: &'static str,
    pub lap: &'static str,
    pub reset: &'static str,
    pub add_city: &'static str,
    pub search_city: &'static str,
    pub no_cities: &'static str,
    pub no_cities_hint: &'static str,
    pub no_results: &'static str,
    pub yesterday: &'static str,
    /// A city whose clock reads as the local one: "Hoje, mesmo horário".
    pub same_time: &'static str,
    pub remove: &'static str,
}

pub const fn calendar_strings(lang: Language) -> &'static CalendarStrings {
    match lang {
        Language::PtBr => &pt_br::CALENDAR,
        Language::EnUs => &en_us::CALENDAR,
    }
}

/// Colours of the calendars a new data file starts with (ARGB), in the order of
/// [`CalendarStrings::default_calendars`]: blue, purple, green.
pub const DEFAULT_CALENDAR_COLORS: [u32; 3] = [0xFF_0A84FF, 0xFF_AF52DE, 0xFF_34C759];

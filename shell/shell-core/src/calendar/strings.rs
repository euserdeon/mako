//! What the Calendar says. Its texts are in each language's file, in [`crate::i18n`]; weekday and
//! month names come from [`crate::UiStrings`], shared with the top bar.

use crate::Language;
use crate::i18n::{catalog, de_de, en_us, es_es, fr_fr, it_it, pt_br};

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

catalog! {
    /// Localized copy for Calendar, Alarms, Timer, Stopwatch, and World Clock.
    pub struct CalendarStrings (lang) {
        app_name,
        /// Calendar, Alarms, Timer, Stopwatch, World Clock.
        sections: [5],
        /// Day, Week, Month, Year.
        views: [4],
        today,
        calendars,
        /// Names of the calendars a new data file starts with.
        default_calendars: [3],
        new_event,
        no_events,
        all_day,
        /// Beside the strip of whole-day events, over the hours of a day or a week.
        all_day_short,
        starts,
        ends,
        repeat,
        /// Never, every day, every week, every month, every year.
        repeat_units: [5],
        alert,
        /// One per [`ALERT_CHOICES`].
        alerts: [7],
        calendar,
        location,
        notes,
        title,
        save,
        cancel,
        delete,
        /// Asked before deleting an event that repeats; the two answers follow.
        delete_which,
        delete_this,
        delete_all,
        /// After a count: "+3 more".
        more,
        /// Joins a day and its month in a long date: "7 de dezembro".
        day_month_joiner,

        // Alarms, and the banners the shell shows when something comes due.
        alarm,
        new_alarm,
        new_timer,
        no_alarms,
        no_alarms_hint,
        /// The alarm's name, in its editor.
        label,
        time,
        days,
        sound,
        /// Before a number: "Alarme 3".
        sound_name,
        snooze,
        /// What an alarm with no days says: it rings once.
        once,
        every_day,
        weekdays,
        weekends,
        /// Before how long until it rings: "Toca em 7 h 12 min".
        rings_in,
        under_a_minute,
        off,
        stop,
        open,
        close,
        /// A timer's banner: start it again.
        restart,
        timer,
        timer_done,
        /// An alarm ringing again after a snooze.
        snoozed,
        /// Something that came due while the computer slept, shown without a sound.
        missed,
        now,
        /// Before how long until an event: "Em 15 min".
        in_prefix,
        tomorrow,

        // The timer, the stopwatch and the world clock.
        start,
        pause,
        resume,
        paused,
        no_timers,
        no_timers_hint,
        /// What the timer's duration field shows while empty.
        duration_placeholder,
        lap,
        reset,
        add_city,
        search_city,
        no_cities,
        no_cities_hint,
        no_results,
        yesterday,
        /// A city whose clock reads as the local one: "Hoje, mesmo horário".
        same_time,
        remove,
    }
}

pub const fn calendar_strings(lang: Language) -> &'static CalendarStrings {
    match lang {
        Language::PtBr => &pt_br::CALENDAR,
        Language::EnUs => &en_us::CALENDAR,
        Language::EsEs => &es_es::CALENDAR,
        Language::FrFr => &fr_fr::CALENDAR,
        Language::DeDe => &de_de::CALENDAR,
        Language::ItIt => &it_it::CALENDAR,
    }
}

/// Colours of the calendars a new data file starts with (ARGB), in the order of
/// [`CalendarStrings::default_calendars`]: blue, purple, green.
pub const DEFAULT_CALENDAR_COLORS: [u32; 3] = [0xFF_0A84FF, 0xFF_AF52DE, 0xFF_34C759];

//! The Calendar app's own words, in Portuguese and English. Weekday and month names come
//! from [`crate::UiStrings`], shared with the top bar.

use crate::Language;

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
}

pub const CALENDAR_PT_BR: CalendarStrings = CalendarStrings {
    lang: Language::PtBr,
    app_name: "Calendário",
    sections: [
        "Calendário",
        "Alarmes",
        "Timer",
        "Cronômetro",
        "Relógio Mundial",
    ],
    views: ["Dia", "Semana", "Mês", "Ano"],
    today: "Hoje",
    calendars: "Calendários",
    default_calendars: ["Pessoal", "Trabalho", "Família"],
    new_event: "Novo evento",
    no_events: "Sem eventos",
    all_day: "Dia inteiro",
    all_day_short: "dia inteiro",
    starts: "Início",
    ends: "Fim",
    repeat: "Repetir",
    repeat_units: ["Nunca", "Todo dia", "Toda semana", "Todo mês", "Todo ano"],
    alert: "Alerta",
    alerts: [
        "Nenhum",
        "Na hora",
        "5 min antes",
        "15 min antes",
        "30 min antes",
        "1 hora antes",
        "1 dia antes",
    ],
    calendar: "Calendário",
    location: "Local",
    notes: "Notas",
    title: "Título",
    save: "Salvar",
    cancel: "Cancelar",
    delete: "Apagar",
    delete_which: "Este evento se repete. Apagar qual?",
    delete_this: "Só este",
    delete_all: "Todos",
    more: "mais",
    day_month_joiner: " de ",
    alarm: "Alarme",
    new_alarm: "Novo alarme",
    no_alarms: "Nenhum alarme",
    no_alarms_hint: "Clique em + para criar um.",
    label: "Nome",
    time: "Hora",
    days: "Dias",
    sound: "Som",
    sound_name: "Alarme",
    snooze: "Soneca",
    once: "Uma vez",
    every_day: "Todo dia",
    weekdays: "Dias úteis",
    weekends: "Fim de semana",
    rings_in: "Toca em",
    under_a_minute: "menos de 1 min",
    off: "Desligado",
    stop: "Parar",
    open: "Abrir",
    close: "Fechar",
    restart: "Repetir",
    timer: "Timer",
    timer_done: "Terminou",
    snoozed: "Soneca",
    missed: "Perdido",
    now: "Agora",
    in_prefix: "Em",
    tomorrow: "Amanhã",
};

pub const CALENDAR_EN_US: CalendarStrings = CalendarStrings {
    lang: Language::EnUs,
    app_name: "Calendar",
    sections: ["Calendar", "Alarms", "Timer", "Stopwatch", "World Clock"],
    views: ["Day", "Week", "Month", "Year"],
    today: "Today",
    calendars: "Calendars",
    default_calendars: ["Personal", "Work", "Family"],
    new_event: "New event",
    no_events: "No events",
    all_day: "All day",
    all_day_short: "all-day",
    starts: "Starts",
    ends: "Ends",
    repeat: "Repeat",
    repeat_units: [
        "Never",
        "Every day",
        "Every week",
        "Every month",
        "Every year",
    ],
    alert: "Alert",
    alerts: [
        "None",
        "At time of event",
        "5 min before",
        "15 min before",
        "30 min before",
        "1 hour before",
        "1 day before",
    ],
    calendar: "Calendar",
    location: "Location",
    notes: "Notes",
    title: "Title",
    save: "Save",
    cancel: "Cancel",
    delete: "Delete",
    delete_which: "This event repeats. Delete which?",
    delete_this: "Only this one",
    delete_all: "All of them",
    more: "more",
    day_month_joiner: " ",
    alarm: "Alarm",
    new_alarm: "New alarm",
    no_alarms: "No alarms",
    no_alarms_hint: "Click + to add one.",
    label: "Label",
    time: "Time",
    days: "Days",
    sound: "Sound",
    sound_name: "Alarm",
    snooze: "Snooze",
    once: "Once",
    every_day: "Every day",
    weekdays: "Weekdays",
    weekends: "Weekends",
    rings_in: "Rings in",
    under_a_minute: "under 1 min",
    off: "Off",
    stop: "Stop",
    open: "Open",
    close: "Close",
    restart: "Repeat",
    timer: "Timer",
    timer_done: "Done",
    snoozed: "Snoozed",
    missed: "Missed",
    now: "Now",
    in_prefix: "In",
    tomorrow: "Tomorrow",
};

pub const fn calendar_strings(lang: Language) -> &'static CalendarStrings {
    match lang {
        Language::PtBr => &CALENDAR_PT_BR,
        Language::EnUs => &CALENDAR_EN_US,
    }
}

/// Colours of the calendars a new data file starts with (ARGB), in the order of
/// [`CalendarStrings::default_calendars`]: blue, purple, green.
pub const DEFAULT_CALENDAR_COLORS: [u32; 3] = [0xFF_0A84FF, 0xFF_AF52DE, 0xFF_34C759];

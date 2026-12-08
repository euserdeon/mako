//! How the shell announces what comes due: which banner, which words, which buttons and which
//! sound. Nothing here touches a window or a speaker; the platform shows and plays what this
//! decides, and says what time it is.

use crate::{Language, UiStrings};

use super::date::Date;
use super::model::{CalendarData, ItemId};
use super::schedule::{Due, DueKind, DueTime, Now};
use super::strings::CalendarStrings;
use super::text::{day_and_month, format_span, format_time, occurrence_span};

/// An alarm or a timer that came due longer ago than this (the computer slept or was off)
/// does not ring: it shows without a sound, so the user sees what they missed.
pub const RING_LATE_MS: u64 = 10 * 60_000;
/// A ringing alarm nobody answers snoozes itself after this long, and a timer falls silent.
pub const RING_FOR_MS: u64 = 2 * 60_000;
/// How many times in a row an alarm snoozes itself before it falls silent and waits.
pub const MAX_AUTO_SNOOZES: u8 = 3;
/// An event's alert closes itself after this long.
pub const REMINDER_SHOWS_MS: u64 = 8_000;
/// How many banners show at once; an older one gives way to a new one.
pub const MAX_BANNERS: usize = 3;
/// How many alarm sounds there are to choose from (the system's `Alarm01` to `Alarm10`).
pub const ALARM_SOUNDS: u8 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    Alarm,
    Timer,
    Reminder,
}

/// What a banner plays when it comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertSound {
    Silent,
    /// The system's calendar chime, once.
    Chime,
    /// One of the alarm sounds (1 to [`ALARM_SOUNDS`]), over and over until answered.
    Ring(u8),
}

/// What a banner's button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertAction {
    Snooze,
    Stop,
    /// Starts the timer again.
    Restart,
    /// Opens the event in the Calendar.
    Open,
    Close,
}

impl AlertAction {
    pub const fn label(self, strings: &CalendarStrings) -> &'static str {
        match self {
            Self::Snooze => strings.snooze,
            Self::Stop => strings.stop,
            Self::Restart => strings.restart,
            Self::Open => strings.open,
            Self::Close => strings.close,
        }
    }
}

/// One banner, ready to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    pub due: Due,
    pub kind: AlertKind,
    /// The alarm, timer or event it is about.
    pub item: ItemId,
    pub title: String,
    pub detail: String,
    pub sound: AlertSound,
    /// Came due long enough ago that it does not ring.
    pub late: bool,
    /// The event's calendar colour (ARGB); `None` takes the accent.
    pub color: Option<u32>,
    /// The buttons, left to right; the last one is the main one (Enter).
    pub actions: Vec<AlertAction>,
    /// The day of the event's occurrence, for Open.
    pub date: Option<Date>,
}

impl Alert {
    /// Whether it rings until answered (and snoozes itself, for an alarm).
    pub const fn rings(&self) -> bool {
        matches!(self.sound, AlertSound::Ring(_))
    }

    /// Whether it closes itself after [`REMINDER_SHOWS_MS`].
    pub fn closes_itself(&self) -> bool {
        self.kind == AlertKind::Reminder && !self.late
    }
}

/// The instant `due` came due, given the instant of a minute on the wall clock.
pub fn due_instant(due: Due, to_unix_ms: impl Fn(super::date::DateTime) -> u64) -> u64 {
    match due.time {
        DueTime::Local(at) => to_unix_ms(at),
        DueTime::Instant(at) => at,
    }
}

/// How the words of a banner are chosen.
#[derive(Debug, Clone, Copy)]
pub struct AlertWords<'a> {
    pub strings: &'a CalendarStrings,
    pub ui: &'a UiStrings,
    pub h24: bool,
}

/// The banner for `due`, which came due at the instant `due_ms`; `None` when there is nothing
/// to show (what it was about is gone, or the event is already over). `quiet` is Do Not
/// Disturb: an event's alert comes without its chime, while alarms and timers still ring.
pub fn alert_for(
    due: Due,
    due_ms: u64,
    data: &CalendarData,
    now: Now,
    quiet: bool,
    words: AlertWords<'_>,
) -> Option<Alert> {
    let AlertWords { strings, ui, h24 } = words;
    let late = now.unix_ms.saturating_sub(due_ms) > RING_LATE_MS;
    let titled = |label: &str, fallback: &str| match label.trim() {
        "" => fallback.to_string(),
        label => label.to_string(),
    };
    let missed = |detail: String| {
        if late {
            format!("{} · {detail}", strings.missed)
        } else {
            detail
        }
    };
    match due.kind {
        DueKind::Alarm(id) | DueKind::Snooze(id) => {
            let alarm = data.alarm(id)?;
            let time = format_time(alarm.time, h24);
            let detail = if matches!(due.kind, DueKind::Snooze(_)) {
                format!("{time} · {}", strings.snoozed)
            } else {
                time
            };
            let actions = if late {
                vec![AlertAction::Close]
            } else if alarm.snooze {
                vec![AlertAction::Snooze, AlertAction::Stop]
            } else {
                vec![AlertAction::Stop]
            };
            Some(Alert {
                due,
                kind: AlertKind::Alarm,
                item: id,
                title: titled(&alarm.label, strings.alarm),
                detail: missed(detail),
                sound: if late {
                    AlertSound::Silent
                } else {
                    AlertSound::Ring(alarm.sound.clamp(1, ALARM_SOUNDS))
                },
                late,
                color: None,
                actions,
                date: None,
            })
        }
        DueKind::Timer(id) => {
            let timer = data.timer(id)?;
            let length = format_span((timer.duration_ms / 60_000) as i64, strings.lang);
            Some(Alert {
                due,
                kind: AlertKind::Timer,
                item: id,
                title: titled(&timer.label, strings.timer),
                detail: missed(format!("{} · {length}", strings.timer_done)),
                sound: if late {
                    AlertSound::Silent
                } else {
                    AlertSound::Ring(timer.sound.clamp(1, ALARM_SOUNDS))
                },
                late,
                color: None,
                actions: vec![
                    AlertAction::Restart,
                    if late {
                        AlertAction::Close
                    } else {
                        AlertAction::Stop
                    },
                ],
                date: None,
            })
        }
        DueKind::Reminder { event, start, .. } => {
            let stored = data.event(event)?;
            let end = start.add_minutes(stored.duration_minutes());
            // An alert for something already over (the computer was off all day) is noise.
            if end <= now.local {
                return None;
            }
            let span = occurrence_span(start, end, stored.all_day, start.date, h24, strings);
            let ahead = now.local.minutes_until(start);
            let when = if start.date == now.local.date.add_days(1) && ahead >= 6 * 60 {
                strings.tomorrow.to_string()
            } else if start.date > now.local.date.add_days(1) {
                day_and_month(start.date, ui, strings)
            } else if ahead > 0 {
                format!("{} {}", strings.in_prefix, format_span(ahead, strings.lang))
            } else {
                strings.now.to_string()
            };
            Some(Alert {
                due,
                kind: AlertKind::Reminder,
                item: event,
                title: titled(&stored.title, strings.new_event),
                detail: missed(format!("{when} · {span}")),
                sound: if quiet || late {
                    AlertSound::Silent
                } else {
                    AlertSound::Chime
                },
                late,
                color: Some(data.calendar_color(stored.calendar)),
                actions: vec![AlertAction::Close, AlertAction::Open],
                date: Some(start.date),
            })
        }
    }
}

/// "Toca em 7 h 12 min" / "Rings in 7 hr 12 min", from now to the next ring.
pub fn rings_in(minutes: i64, strings: &CalendarStrings) -> String {
    if minutes < 1 {
        return format!("{} {}", strings.rings_in, strings.under_a_minute);
    }
    format!(
        "{} {}",
        strings.rings_in,
        format_span(minutes, strings.lang)
    )
}

/// The system sound file of alarm sound `sound` (1 to [`ALARM_SOUNDS`]).
pub fn alarm_sound_file(sound: u8) -> String {
    format!("Alarm{:02}.wav", sound.clamp(1, ALARM_SOUNDS))
}

/// The name of alarm sound `sound` in the editor: "Alarme 3".
pub fn alarm_sound_name(sound: u8, strings: &CalendarStrings) -> String {
    format!("{} {}", strings.sound_name, sound.clamp(1, ALARM_SOUNDS))
}

/// The language the banner speaks, for callers that only have a [`Language`].
pub const fn words_for(lang: Language, h24: bool) -> AlertWords<'static> {
    AlertWords {
        strings: super::strings::calendar_strings(lang),
        ui: crate::ui_strings(lang),
        h24,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::date::{DateTime, TimeOfDay, WeekdaySet};
    use crate::calendar::model::{Alarm, Event, Timer, TimerState};

    fn at(day: u8, hour: u8, minute: u8) -> DateTime {
        Date::new(2026, 12, day).at(hour, minute)
    }

    fn ms(local: DateTime) -> u64 {
        local.to_minutes() as u64 * 60_000
    }

    fn now(day: u8, hour: u8, minute: u8) -> Now {
        let local = at(day, hour, minute);
        Now {
            local,
            unix_ms: ms(local),
        }
    }

    fn data() -> CalendarData {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0xFF_0A84FF)]);
        let calendar = data.calendars[0].id;
        data.alarms.push(Alarm {
            id: 1,
            label: "Academia".into(),
            time: TimeOfDay::new(7, 0),
            days: WeekdaySet::WEEKDAYS,
            sound: 4,
            ..Alarm::default()
        });
        data.alarms.push(Alarm {
            id: 2,
            time: TimeOfDay::new(6, 30),
            snooze: false,
            ..Alarm::default()
        });
        data.events.push(Event {
            id: 3,
            calendar,
            title: "Dentista".into(),
            start: at(7, 15, 0),
            end: at(7, 16, 0),
            reminders: vec![15],
            ..Event::default()
        });
        data.timers.push(Timer {
            id: 4,
            duration_ms: 5 * 60_000,
            state: TimerState::Running { ends_at_ms: 0 },
            sound: 2,
            ..Timer::default()
        });
        data
    }

    fn pt() -> AlertWords<'static> {
        words_for(Language::PtBr, true)
    }

    fn alarm(id: ItemId, ring: DateTime) -> Due {
        Due {
            kind: DueKind::Alarm(id),
            time: DueTime::Local(ring),
        }
    }

    #[test]
    fn an_alarm_rings_with_its_sound_and_offers_a_snooze() {
        let data = data();
        let due = alarm(1, at(7, 7, 0));
        let alert = alert_for(due, ms(at(7, 7, 0)), &data, now(7, 7, 0), true, pt()).unwrap();
        assert_eq!(alert.kind, AlertKind::Alarm);
        assert_eq!(alert.title, "Academia");
        assert_eq!(alert.detail, "07:00");
        assert_eq!(
            alert.sound,
            AlertSound::Ring(4),
            "Do Not Disturb lets alarms ring"
        );
        assert_eq!(alert.actions, [AlertAction::Snooze, AlertAction::Stop]);
        assert!(alert.rings() && !alert.closes_itself());
        // Without a snooze, and without a name.
        let ring = at(7, 6, 30);
        let plain = alert_for(alarm(2, ring), ms(ring), &data, now(7, 6, 30), false, pt());
        let plain = plain.unwrap();
        assert_eq!(plain.title, "Alarme");
        assert_eq!(plain.actions, [AlertAction::Stop]);
        // A snooze says so.
        let again = Due {
            kind: DueKind::Snooze(1),
            time: DueTime::Instant(ms(at(7, 7, 9))),
        };
        let again = alert_for(again, ms(at(7, 7, 9)), &data, now(7, 7, 9), false, pt()).unwrap();
        assert_eq!(again.detail, "07:00 · Soneca");
    }

    #[test]
    fn what_was_missed_while_asleep_shows_without_a_sound() {
        let data = data();
        let due = alarm(1, at(7, 7, 0));
        // Ten minutes late still rings; eleven does not.
        let ten = alert_for(due, ms(at(7, 7, 0)), &data, now(7, 7, 10), false, pt()).unwrap();
        assert!(ten.rings() && !ten.late);
        let late = alert_for(due, ms(at(7, 7, 0)), &data, now(7, 7, 11), false, pt()).unwrap();
        assert!(late.late);
        assert_eq!(late.sound, AlertSound::Silent);
        assert_eq!(late.detail, "Perdido · 07:00");
        assert_eq!(late.actions, [AlertAction::Close]);
    }

    #[test]
    fn an_event_alert_says_when_and_hushes_for_do_not_disturb() {
        let data = data();
        let due = Due {
            kind: DueKind::Reminder {
                event: 3,
                start: at(7, 15, 0),
                minutes_before: 15,
            },
            time: DueTime::Local(at(7, 14, 45)),
        };
        let words = words_for(Language::EnUs, false);
        let alert = alert_for(due, ms(at(7, 14, 45)), &data, now(7, 14, 45), false, words);
        let alert = alert.unwrap();
        assert_eq!(alert.title, "Dentista");
        assert_eq!(alert.detail, "In 15 min · 3:00 PM – 4:00 PM");
        assert_eq!(alert.sound, AlertSound::Chime);
        assert_eq!(alert.color, Some(0xFF_0A84FF));
        assert_eq!(alert.actions, [AlertAction::Close, AlertAction::Open]);
        assert_eq!(alert.date, Some(Date::new(2026, 12, 7)));
        assert!(alert.closes_itself());
        let quiet = alert_for(due, ms(at(7, 14, 45)), &data, now(7, 14, 45), true, pt()).unwrap();
        assert_eq!(quiet.sound, AlertSound::Silent);
        assert_eq!(quiet.detail, "Em 15 min · 15:00 – 16:00");
        // At the start, "now"; once the event is over, nothing.
        let start = alert_for(due, ms(at(7, 15, 0)), &data, now(7, 15, 0), false, pt()).unwrap();
        assert!(start.detail.starts_with("Agora"));
        assert_eq!(alert_for(due, 0, &data, now(7, 16, 0), false, pt()), None);
    }

    #[test]
    fn a_timer_offers_to_start_again() {
        let data = data();
        let due = Due {
            kind: DueKind::Timer(4),
            time: DueTime::Instant(ms(at(7, 9, 0))),
        };
        let alert = alert_for(due, ms(at(7, 9, 0)), &data, now(7, 9, 0), false, pt()).unwrap();
        assert_eq!(alert.title, "Timer");
        assert_eq!(alert.detail, "Terminou · 5 min");
        assert_eq!(alert.sound, AlertSound::Ring(2));
        assert_eq!(alert.actions, [AlertAction::Restart, AlertAction::Stop]);
        // Something deleted since is not announced.
        let mut gone = data.clone();
        gone.timers.clear();
        assert_eq!(alert_for(due, 0, &gone, now(7, 9, 0), false, pt()), None);
    }

    #[test]
    fn spans_and_sounds_read_as_people_say_them() {
        let strings = pt().strings;
        assert_eq!(rings_in(0, strings), "Toca em menos de 1 min");
        assert_eq!(rings_in(432, strings), "Toca em 7 h 12 min");
        assert_eq!(rings_in(60, strings), "Toca em 1 h");
        assert_eq!(rings_in(3 * 24 * 60 + 125, strings), "Toca em 3 d 2 h");
        assert_eq!(
            rings_in(432, words_for(Language::EnUs, true).strings),
            "Rings in 7 hr 12 min"
        );
        assert_eq!(alarm_sound_file(3), "Alarm03.wav");
        assert_eq!(alarm_sound_file(0), "Alarm01.wav");
        assert_eq!(alarm_sound_file(12), "Alarm10.wav");
        assert_eq!(alarm_sound_name(10, strings), "Alarme 10");
    }
}

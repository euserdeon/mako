//! What rings and when: alarms, snoozed alarms, the alerts of events and timers running out.
//!
//! The shell asks two things. `due_now`: what came due since it last looked (it then rings
//! them and calls `mark_handled`). `next_due`: the single next thing, to sleep until exactly
//! then. Nothing here reads a clock: the caller says what time it is.

use super::date::DateTime;
use super::model::{CalendarData, ItemId, Runtime, SNOOZE_MINUTES, TimerState};
use super::recur::next_start_after;

/// The furthest back `due_now` looks, in minutes: after a week switched off, last week's
/// alarms do not all go off at once.
const LOOK_BACK_MINUTES: i64 = 24 * 60;

/// What time it is, both ways: on the wall clock (to the minute) and as an instant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Now {
    pub local: DateTime,
    /// Milliseconds since the Unix epoch.
    pub unix_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueKind {
    Alarm(ItemId),
    /// An alarm ringing again after its snooze.
    Snooze(ItemId),
    /// The alert `minutes_before` the occurrence of `event` that starts at `start`.
    Reminder {
        event: ItemId,
        start: DateTime,
        minutes_before: u32,
    },
    Timer(ItemId),
}

/// When something is due: a minute on the wall clock (alarms and alerts follow the clock the
/// user sees) or an instant (a timer or a snooze runs a fixed time whatever the clock does).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DueTime {
    Local(DateTime),
    Instant(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Due {
    pub kind: DueKind,
    pub time: DueTime,
}

/// Everything that came due since `runtime.checked_until`, up to and including now. Nothing on
/// the wall clock the first time ever (there is no "since").
pub fn due_now(data: &CalendarData, runtime: &Runtime, now: Now) -> Vec<Due> {
    let mut due = Vec::new();
    let since = runtime
        .checked_until
        .unwrap_or(now.local)
        .max(now.local.add_minutes(-LOOK_BACK_MINUTES))
        .min(now.local);
    for alarm in &data.alarms {
        let Some(mut ring) = alarm.next_ring(runtime, since).filter(|&r| r <= now.local) else {
            continue;
        };
        if !alarm.days.is_empty() {
            // Several rings missed (switched off overnight): only the latest counts.
            while let Some(later) = alarm.next_ring(runtime, ring).filter(|&r| r <= now.local) {
                ring = later;
            }
        }
        due.push(Due {
            kind: DueKind::Alarm(alarm.id),
            time: DueTime::Local(ring),
        });
    }
    for event in data.events.iter().filter(|event| data.shows(event)) {
        for &minutes_before in &event.reminders {
            let lead = i64::from(minutes_before);
            // The alert is due at `start - lead`: in `(since, now]` when the start is in
            // `(since + lead, now + lead]`.
            let mut after = since.add_minutes(lead);
            while let Some(start) =
                next_start_after(event, after).filter(|&s| s <= now.local.add_minutes(lead))
            {
                due.push(Due {
                    kind: DueKind::Reminder {
                        event: event.id,
                        start,
                        minutes_before,
                    },
                    time: DueTime::Local(start.add_minutes(-lead)),
                });
                after = start;
            }
        }
    }
    for (&alarm, &at) in &runtime.snoozed {
        if at <= now.unix_ms && data.alarm(alarm).is_some() {
            due.push(Due {
                kind: DueKind::Snooze(alarm),
                time: DueTime::Instant(at),
            });
        }
    }
    for timer in &data.timers {
        if let TimerState::Running { ends_at_ms } = timer.state
            && ends_at_ms <= now.unix_ms
            && runtime.timers_done.get(&timer.id) != Some(&ends_at_ms)
        {
            due.push(Due {
                kind: DueKind::Timer(timer.id),
                time: DueTime::Instant(ends_at_ms),
            });
        }
    }
    due
}

/// The next thing due after now and the instant it is due at. `to_unix_ms` turns a minute on
/// the wall clock into an instant (the platform knows the time zone).
pub fn next_due(
    data: &CalendarData,
    runtime: &Runtime,
    now: Now,
    to_unix_ms: impl Fn(DateTime) -> u64,
) -> Option<(Due, u64)> {
    let local = |kind: DueKind, at: DateTime| {
        (
            Due {
                kind,
                time: DueTime::Local(at),
            },
            to_unix_ms(at),
        )
    };
    let instant = |kind: DueKind, at: u64| {
        (
            Due {
                kind,
                time: DueTime::Instant(at),
            },
            at,
        )
    };
    let alarms = data.alarms.iter().filter_map(|alarm| {
        alarm
            .next_ring(runtime, now.local)
            .map(|ring| local(DueKind::Alarm(alarm.id), ring))
    });
    let reminders = data
        .events
        .iter()
        .filter(|event| data.shows(event))
        .flat_map(|event| {
            event.reminders.iter().filter_map(|&minutes_before| {
                let lead = i64::from(minutes_before);
                next_start_after(event, now.local.add_minutes(lead)).map(|start| {
                    local(
                        DueKind::Reminder {
                            event: event.id,
                            start,
                            minutes_before,
                        },
                        start.add_minutes(-lead),
                    )
                })
            })
        });
    let snoozes = runtime
        .snoozed
        .iter()
        .filter(|&(&alarm, _)| data.alarm(alarm).is_some())
        .map(|(&alarm, &at)| instant(DueKind::Snooze(alarm), at));
    let timers = data.timers.iter().filter_map(|timer| match timer.state {
        TimerState::Running { ends_at_ms }
            if runtime.timers_done.get(&timer.id) != Some(&ends_at_ms) =>
        {
            Some(instant(DueKind::Timer(timer.id), ends_at_ms))
        }
        _ => None,
    });
    alarms
        .chain(reminders)
        .chain(snoozes)
        .chain(timers)
        .min_by_key(|&(_, at)| at)
}

/// Records that `due` was rung or shown, so it is not again.
pub fn mark_handled(runtime: &mut Runtime, due: Due) {
    match (due.kind, due.time) {
        (DueKind::Alarm(alarm), DueTime::Local(ring)) => {
            runtime.alarm_fired.insert(alarm, ring);
            // A new ring replaces a snooze still waiting from the one before.
            runtime.snoozed.remove(&alarm);
            runtime.auto_snoozes.remove(&alarm);
        }
        (DueKind::Snooze(alarm), _) => {
            runtime.snoozed.remove(&alarm);
        }
        (DueKind::Timer(timer), DueTime::Instant(ended)) => {
            runtime.timers_done.insert(timer, ended);
        }
        // An alert is not due twice: `checked_until` moves past it.
        _ => {}
    }
}

/// Everything due up to `now` was looked at: the next look starts from here.
pub fn advance(runtime: &mut Runtime, now: Now) {
    runtime.checked_until = Some(now.local);
}

/// The alarm rings again in `SNOOZE_MINUTES`.
pub fn snooze(runtime: &mut Runtime, alarm: ItemId, now: Now) {
    runtime
        .snoozed
        .insert(alarm, now.unix_ms + (SNOOZE_MINUTES * 60_000) as u64);
    runtime.auto_snoozes.remove(&alarm);
}

/// Nobody answered the ringing alarm: it snoozes itself, at most `limit` times in a row, and
/// tells whether it did (past that it falls silent and waits on screen).
pub fn auto_snooze(runtime: &mut Runtime, alarm: ItemId, now: Now, limit: u8) -> bool {
    let count = runtime.auto_snoozes.get(&alarm).copied().unwrap_or(0);
    if count >= limit {
        return false;
    }
    snooze(runtime, alarm, now);
    runtime.auto_snoozes.insert(alarm, count + 1);
    true
}

/// The user stopped the alarm: no snooze waits and the count of unanswered ones starts over.
pub fn stop(runtime: &mut Runtime, alarm: ItemId) {
    runtime.snoozed.remove(&alarm);
    runtime.auto_snoozes.remove(&alarm);
}

/// Forgets alarms and timers that no longer exist, the snooze of an alarm switched off, and
/// timers started again since.
pub fn prune(runtime: &mut Runtime, data: &CalendarData) {
    runtime
        .alarm_fired
        .retain(|&id, _| data.alarm(id).is_some());
    runtime
        .snoozed
        .retain(|&id, _| data.alarm(id).is_some_and(|alarm| alarm.enabled));
    runtime
        .auto_snoozes
        .retain(|&id, _| data.alarm(id).is_some());
    runtime.timers_done.retain(|&id, &mut ended| {
        data.timer(id).is_some_and(
            |timer| matches!(timer.state, TimerState::Running { ends_at_ms } if ends_at_ms == ended),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::date::{Date, TimeOfDay, WeekdaySet};
    use crate::calendar::model::{Alarm, Event, Repeat, RepeatUnit, Timer};

    /// December 2026 (the 7th is a Monday), with the wall clock running on UTC.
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
        data.alarms.push(Alarm {
            id: 1,
            time: TimeOfDay::new(7, 0),
            days: WeekdaySet::WEEKDAYS,
            ..Alarm::default()
        });
        data.events.push(Event {
            id: 2,
            title: "Reunião".into(),
            start: at(8, 15, 0),
            end: at(8, 16, 0),
            reminders: vec![10, 0],
            ..Event::default()
        });
        data
    }

    #[test]
    fn the_next_thing_due_is_the_earliest_of_alarms_alerts_snoozes_and_timers() {
        let mut data = data();
        let mut runtime = Runtime::default();
        // Monday evening: Tuesday's 7:00 alarm comes before Tuesday's 14:50 alert.
        let (due, at_ms) = next_due(&data, &runtime, now(7, 20, 0), ms).unwrap();
        assert_eq!(due.kind, DueKind::Alarm(1));
        assert_eq!(at_ms, ms(at(8, 7, 0)));
        // After the alarm: the alert ten minutes before the meeting, then the one at its start.
        let (due, at_ms) = next_due(&data, &runtime, now(8, 7, 0), ms).unwrap();
        assert_eq!(
            due.kind,
            DueKind::Reminder {
                event: 2,
                start: at(8, 15, 0),
                minutes_before: 10
            }
        );
        assert_eq!(at_ms, ms(at(8, 14, 50)));
        let (due, _) = next_due(&data, &runtime, now(8, 14, 50), ms).unwrap();
        assert_eq!(due.time, DueTime::Local(at(8, 15, 0)));
        // A timer and a snooze are instants, in between.
        data.timers.push(Timer {
            id: 5,
            duration_ms: 60_000,
            state: TimerState::Running {
                ends_at_ms: ms(at(8, 7, 1)),
            },
            ..Timer::default()
        });
        snooze(&mut runtime, 1, now(8, 7, 0));
        let (due, at_ms) = next_due(&data, &runtime, now(8, 7, 0), ms).unwrap();
        assert_eq!(due.kind, DueKind::Timer(5));
        assert_eq!(at_ms, ms(at(8, 7, 1)));
        runtime.timers_done.insert(5, ms(at(8, 7, 1)));
        let (due, at_ms) = next_due(&data, &runtime, now(8, 7, 2), ms).unwrap();
        assert_eq!(due.kind, DueKind::Snooze(1));
        assert_eq!(at_ms, ms(at(8, 7, 9)));
    }

    #[test]
    fn what_came_due_since_the_last_look_is_reported_once() {
        let data = data();
        let mut runtime = Runtime::default();
        // The first look ever: nothing is "since".
        assert!(due_now(&data, &runtime, now(8, 6, 59)).is_empty());
        advance(&mut runtime, now(8, 6, 59));
        let due = due_now(&data, &runtime, now(8, 7, 0));
        assert_eq!(
            due,
            vec![Due {
                kind: DueKind::Alarm(1),
                time: DueTime::Local(at(8, 7, 0))
            }]
        );
        for &d in &due {
            mark_handled(&mut runtime, d);
        }
        advance(&mut runtime, now(8, 7, 0));
        assert!(due_now(&data, &runtime, now(8, 7, 0)).is_empty());
        assert!(due_now(&data, &runtime, now(8, 14, 49)).is_empty());
        // Woken late (asleep through both alerts): both come, each with its own time.
        let late = due_now(&data, &runtime, now(8, 15, 5));
        let times: Vec<DueTime> = late.iter().map(|d| d.time).collect();
        assert_eq!(
            times,
            vec![DueTime::Local(at(8, 14, 50)), DueTime::Local(at(8, 15, 0))]
        );
        advance(&mut runtime, now(8, 15, 5));
        assert!(due_now(&data, &runtime, now(8, 15, 6)).is_empty());
    }

    #[test]
    fn a_week_switched_off_rings_only_the_latest_alarm_of_the_last_day() {
        let data = data();
        let mut runtime = Runtime::default();
        advance(&mut runtime, now(7, 6, 0));
        // Back on Friday at 7:30: Monday to Friday rang nowhere; only today's is reported.
        let due = due_now(&data, &runtime, now(11, 7, 30));
        assert_eq!(
            due,
            vec![Due {
                kind: DueKind::Alarm(1),
                time: DueTime::Local(at(11, 7, 0))
            }]
        );
    }

    #[test]
    fn a_one_time_alarm_is_due_once_and_a_snooze_brings_it_back() {
        let mut data = CalendarData::default();
        data.alarms.push(Alarm {
            id: 9,
            time: TimeOfDay::new(12, 0),
            armed_at: at(7, 11, 0),
            ..Alarm::default()
        });
        let mut runtime = Runtime::default();
        advance(&mut runtime, now(7, 11, 0));
        let due = due_now(&data, &runtime, now(7, 12, 0));
        assert_eq!(due.len(), 1);
        mark_handled(&mut runtime, due[0]);
        advance(&mut runtime, now(7, 12, 0));
        snooze(&mut runtime, 9, now(7, 12, 0));
        assert!(due_now(&data, &runtime, now(7, 12, 8)).is_empty());
        let again = due_now(&data, &runtime, now(7, 12, 9));
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].kind, DueKind::Snooze(9));
        mark_handled(&mut runtime, again[0]);
        assert!(due_now(&data, &runtime, now(8, 12, 0)).is_empty());
        assert_eq!(next_due(&data, &runtime, now(8, 12, 0), ms), None);
    }

    #[test]
    fn an_unanswered_alarm_snoozes_itself_a_few_times_then_stops() {
        let data = data();
        let mut runtime = Runtime::default();
        for round in 1..=3 {
            assert!(auto_snooze(&mut runtime, 1, now(7, 7, 0), 3));
            assert_eq!(runtime.auto_snoozes.get(&1), Some(&round));
        }
        assert!(
            !auto_snooze(&mut runtime, 1, now(7, 7, 30), 3),
            "three is the most"
        );
        assert_eq!(runtime.snoozed.get(&1), Some(&(ms(at(7, 7, 9)))));
        // Answered (a snooze asked for, or stopped), the count starts over.
        snooze(&mut runtime, 1, now(7, 7, 40));
        assert!(runtime.auto_snoozes.is_empty());
        assert!(auto_snooze(&mut runtime, 1, now(7, 7, 49), 3));
        stop(&mut runtime, 1);
        assert!(runtime.snoozed.is_empty() && runtime.auto_snoozes.is_empty());
        // The next day's ring starts over too.
        runtime.auto_snoozes.insert(1, 3);
        mark_handled(
            &mut runtime,
            Due {
                kind: DueKind::Alarm(1),
                time: DueTime::Local(at(8, 7, 0)),
            },
        );
        assert!(runtime.auto_snoozes.is_empty());
        runtime.auto_snoozes.insert(77, 1);
        prune(&mut runtime, &data);
        assert!(runtime.auto_snoozes.is_empty());
    }

    #[test]
    fn a_finished_timer_is_announced_once_and_again_after_a_restart() {
        let mut data = CalendarData::default();
        data.timers.push(Timer {
            id: 4,
            duration_ms: 1_000,
            state: TimerState::Running { ends_at_ms: 5_000 },
            ..Timer::default()
        });
        let mut runtime = Runtime::default();
        let clock = |unix_ms| Now {
            local: at(7, 0, 0),
            unix_ms,
        };
        assert!(due_now(&data, &runtime, clock(4_999)).is_empty());
        let due = due_now(&data, &runtime, clock(5_000));
        assert_eq!(due.len(), 1);
        mark_handled(&mut runtime, due[0]);
        assert!(due_now(&data, &runtime, clock(9_000)).is_empty());
        // Started again: a new end, so a new announcement, and the old mark is forgotten.
        data.timers[0].state = TimerState::Running { ends_at_ms: 20_000 };
        prune(&mut runtime, &data);
        assert!(runtime.timers_done.is_empty());
        assert_eq!(due_now(&data, &runtime, clock(20_000)).len(), 1);
    }

    #[test]
    fn hidden_calendars_and_repeating_events_alert_as_they_should() {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Personal", 1)]);
        let calendar = data.calendars[0].id;
        data.events.push(Event {
            id: 3,
            calendar,
            start: at(1, 9, 0),
            end: at(1, 9, 30),
            repeat: Repeat::every(RepeatUnit::Day),
            reminders: vec![5],
            ..Event::default()
        });
        let runtime = Runtime::default();
        let (due, at_ms) = next_due(&data, &runtime, now(7, 8, 55), ms).unwrap();
        assert_eq!(at_ms, ms(at(8, 8, 55)), "today's alert is now, not ahead");
        assert!(matches!(due.kind, DueKind::Reminder { event: 3, .. }));
        data.calendars[0].visible = false;
        assert_eq!(next_due(&data, &runtime, now(7, 8, 0), ms), None);
    }

    #[test]
    fn forgetting_what_no_longer_exists_keeps_the_rest() {
        let data = data();
        let mut runtime = Runtime::default();
        runtime.alarm_fired.insert(1, at(7, 7, 0));
        runtime.alarm_fired.insert(77, at(7, 7, 0));
        runtime.snoozed.insert(77, 5);
        runtime.timers_done.insert(8, 5);
        prune(&mut runtime, &data);
        assert_eq!(runtime.alarm_fired.len(), 1);
        assert!(runtime.snoozed.is_empty() && runtime.timers_done.is_empty());
    }
}

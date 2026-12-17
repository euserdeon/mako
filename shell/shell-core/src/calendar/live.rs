//! Pure live queries and quick mutations over [`CalendarData`] and [`Runtime`].
//!
//! Shared by Spotlight (quick timers/alarms/events and event search), the Menu Bar live pill
//! (running timer countdown and upcoming event), and `mako-calendar` IPC handlers. Zero OS or
//! clock access: callers pass `now` / `now_ms`.

use std::collections::HashSet;

use crate::i18n::{Language, fill, ui_strings};
use crate::menu_bar::fuzzy_score;

use super::date::{Date, DateTime, TimeOfDay};
use super::model::{Alarm, CalendarData, Event, ItemId, Runtime, Timer, TimerState};
use super::recur::occurrences;
use super::strings::{DEFAULT_CALENDAR_COLORS, calendar_strings};

/// Shortest timer allowed by quick-create helpers (1 second).
pub const MIN_TIMER_DURATION_MS: u64 = 1_000;
/// Longest timer allowed by quick-create helpers (24 hours).
pub const MAX_TIMER_DURATION_MS: u64 = 24 * 60 * 60 * 1_000;
/// Default duration of a quick-created calendar event when the user does not specify one.
pub const DEFAULT_QUICK_EVENT_MINUTES: i64 = 60;
/// Maximum duration of a quick-created calendar event (24 hours).
pub const MAX_QUICK_EVENT_MINUTES: i64 = 24 * 60;
/// Default reminder lead time for quick-created events (10 minutes before start).
pub const DEFAULT_EVENT_REMINDER_MINUTES: u32 = 10;
/// Imminent-event lookahead where an upcoming timed meeting takes priority over a running one.
const IMMINENT_EVENT_MINUTES: i64 = 15;
/// Default lookahead window (minutes) for surfacing the next timed event on the Menu Bar.
pub const DEFAULT_MENUBAR_EVENT_LOOKAHEAD_MINUTES: i64 = 120;
/// Maximum character length for an event title shown inside the compact Menu Bar live pill.
const MAX_MENUBAR_EVENT_TITLE_CHARS: usize = 18;

/// Category of dynamic live indicator rendered in the top Menu Bar's `Live` slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarLiveKind {
    TimerRunning,
    TimerPaused,
    EventInProgress,
    EventUpcoming,
}

/// Compact live status pill rendered in the top Menu Bar (`04:32` or `Daily · 12m`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuBarLivePill {
    pub kind: MenuBarLiveKind,
    pub label: String,
    /// Optional accent colour (`0xRRGGBB`, e.g. the event's calendar colour).
    pub accent_rgb: Option<u32>,
}

/// Formats a compact event lead-time badge (`now` / `agora`, `12m`, `1h 15m`, `2h`).
pub fn format_compact_event_lead(minutes_until: i64, lang: Language) -> String {
    let ui = ui_strings(lang);
    if minutes_until <= 0 {
        return ui.menubar_live_now.to_string();
    }
    let hours = minutes_until / 60;
    let mins = minutes_until % 60;
    if hours == 0 {
        let m = mins.to_string();
        fill(ui.menubar_live_in_minutes, &[&m])
    } else if mins == 0 {
        let h = hours.to_string();
        fill(ui.menubar_live_in_hours, &[&h])
    } else {
        let h = hours.to_string();
        let m = mins.to_string();
        fill(ui.menubar_live_in_hours_mins, &[&h, &m])
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Computes the compact live pill to show in the top Menu Bar, or `None` when nothing active or
/// imminent needs attention.
///
/// Running/paused timers take priority over upcoming events so a live countdown is never hidden.
pub fn compute_menu_bar_live_pill(
    data: &CalendarData,
    runtime: &Runtime,
    now: DateTime,
    now_ms: u64,
    lang: Language,
    show_timer: bool,
    event_lookahead_minutes: i64,
) -> Option<MenuBarLivePill> {
    if show_timer && let Some(timer) = primary_live_timer(data, runtime, now_ms) {
        let kind = if timer.is_running() {
            MenuBarLiveKind::TimerRunning
        } else {
            MenuBarLiveKind::TimerPaused
        };
        return Some(MenuBarLivePill {
            kind,
            label: timer.formatted_remaining(),
            accent_rgb: None,
        });
    }

    if event_lookahead_minutes > 0
        && let Some(ev) = next_timed_event(data, now, event_lookahead_minutes)
    {
        let title = truncate_chars(&ev.title, MAX_MENUBAR_EVENT_TITLE_CHARS);
        let lead = format_compact_event_lead(ev.minutes_until_start, lang);
        let kind = if ev.is_in_progress() {
            MenuBarLiveKind::EventInProgress
        } else {
            MenuBarLiveKind::EventUpcoming
        };
        return Some(MenuBarLivePill {
            kind,
            label: format!("{title} · {lead}"),
            accent_rgb: Some(ev.color & 0x00FF_FFFF),
        });
    }

    None
}

/// Snapshot of a running or paused timer for the Menu Bar pill and Spotlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveTimer {
    pub id: ItemId,
    pub label: String,
    pub duration_ms: u64,
    pub remaining_ms: u64,
    pub state: TimerState,
}

impl LiveTimer {
    pub const fn is_running(&self) -> bool {
        matches!(self.state, TimerState::Running { .. })
    }

    pub const fn is_paused(&self) -> bool {
        matches!(self.state, TimerState::Paused { .. })
    }

    /// Whole remaining seconds rounded up (`500 ms` -> `1`, `60_000 ms` -> `60`).
    pub const fn remaining_secs_ceil(&self) -> u64 {
        self.remaining_ms.div_ceil(1_000)
    }

    /// Compact countdown text (`MM:SS`, or `H:MM:SS` once at or above one hour).
    pub fn formatted_remaining(&self) -> String {
        format_timer_countdown(self.remaining_ms)
    }
}

/// Formats remaining timer milliseconds as `MM:SS` or `H:MM:SS` (rounding partial seconds up).
pub fn format_timer_countdown(remaining_ms: u64) -> String {
    let total_secs = remaining_ms.div_ceil(1_000);
    let hours = total_secs / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// All currently running or paused timers with time remaining.
///
/// Ordered with counting timers first (soonest to finish first), then paused timers (shortest
/// remaining time first), tie-broken by `id`.
pub fn active_timers(data: &CalendarData, runtime: &Runtime, now_ms: u64) -> Vec<LiveTimer> {
    let mut out = Vec::new();
    for timer in &data.timers {
        let remaining_ms = match timer.state {
            TimerState::Idle => continue,
            TimerState::Running { ends_at_ms } => {
                if ends_at_ms <= now_ms || runtime.timers_done.get(&timer.id) == Some(&ends_at_ms) {
                    continue;
                }
                ends_at_ms - now_ms
            }
            TimerState::Paused { remaining_ms } => {
                if remaining_ms == 0 {
                    continue;
                }
                remaining_ms
            }
        };
        out.push(LiveTimer {
            id: timer.id,
            label: timer.label.clone(),
            duration_ms: timer.duration_ms,
            remaining_ms,
            state: timer.state,
        });
    }
    out.sort_by(|a, b| {
        (!a.is_running())
            .cmp(&!b.is_running())
            .then_with(|| a.remaining_ms.cmp(&b.remaining_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

/// The single highest-priority active timer (soonest running timer, or shortest paused timer).
pub fn primary_live_timer(data: &CalendarData, runtime: &Runtime, now_ms: u64) -> Option<LiveTimer> {
    active_timers(data, runtime, now_ms).into_iter().next()
}

/// Milliseconds until the next displayed second flips on any counting timer, or `None` when
/// no timer is actively counting down (allowing callers to stay completely idle at 0% GPU/CPU).
pub fn next_timer_tick_ms(data: &CalendarData, runtime: &Runtime, now_ms: u64) -> Option<u64> {
    active_timers(data, runtime, now_ms)
        .into_iter()
        .filter(LiveTimer::is_running)
        .map(|timer| {
            let rem = timer.remaining_ms % 1_000;
            if rem == 0 { 1_000 } else { rem }
        })
        .min()
}

/// A visible calendar occurrence relative to `now`, ready for Menu Bar and Spotlight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpcomingEvent {
    pub event_id: ItemId,
    pub title: String,
    pub location: String,
    pub color: u32,
    pub start: DateTime,
    pub end: DateTime,
    pub all_day: bool,
    /// Minutes from `now` until `start`: negative when already in progress, `0` when starting now.
    pub minutes_until_start: i64,
}

impl UpcomingEvent {
    pub const fn is_in_progress(&self) -> bool {
        self.minutes_until_start <= 0
    }
}

/// Visible events on `date` (all-day first, then chronological), annotated relative to `now`.
pub fn day_events(data: &CalendarData, date: Date, now: DateTime) -> Vec<UpcomingEvent> {
    let from = date.midnight();
    let to = date.add_days(1).midnight();
    let mut out = Vec::new();
    for event in data.events.iter().filter(|event| data.shows(event)) {
        let color = data.calendar_color(event.calendar);
        for occ in occurrences(event, from, to) {
            out.push(UpcomingEvent {
                event_id: event.id,
                title: event.title.clone(),
                location: event.location.clone(),
                color,
                start: occ.start,
                end: occ.end,
                all_day: event.all_day,
                minutes_until_start: now.minutes_until(occ.start),
            });
        }
    }
    out.sort_by(|a, b| {
        (!a.all_day)
            .cmp(&!b.all_day)
            .then_with(|| a.start.cmp(&b.start))
            .then_with(|| a.end.cmp(&b.end))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.event_id.cmp(&b.event_id))
    });
    out
}

/// Visible events still active or starting within `horizon_days` days from `now`.
pub fn upcoming_events(
    data: &CalendarData,
    now: DateTime,
    horizon_days: i64,
    limit: usize,
) -> Vec<UpcomingEvent> {
    if limit == 0 {
        return Vec::new();
    }
    let from = now;
    let to = now.date.add_days(horizon_days.max(0) + 1).midnight();
    let mut out = Vec::new();
    for event in data.events.iter().filter(|event| data.shows(event)) {
        let color = data.calendar_color(event.calendar);
        for occ in occurrences(event, from, to) {
            if occ.end <= now {
                continue;
            }
            out.push(UpcomingEvent {
                event_id: event.id,
                title: event.title.clone(),
                location: event.location.clone(),
                color,
                start: occ.start,
                end: occ.end,
                all_day: event.all_day,
                minutes_until_start: now.minutes_until(occ.start),
            });
        }
    }
    out.sort_by(|a, b| {
        a.start
            .date
            .cmp(&b.start.date)
            .then_with(|| (!a.all_day).cmp(&!b.all_day))
            .then_with(|| a.start.time.cmp(&b.start.time))
            .then_with(|| a.end.cmp(&b.end))
            .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            .then_with(|| a.event_id.cmp(&b.event_id))
    });
    out.truncate(limit);
    out
}

/// A line of what is ahead: an event, an alarm or a timer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgendaLine {
    pub kind: AgendaKind,
    pub title: String,
    /// When: `15:00 – 15:30`, or nothing to add.
    pub when: String,
    /// How long until then, or the time it rings at.
    pub lead: String,
    /// The calendar's colour (`0xRRGGBB`).
    pub color: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgendaKind {
    Event,
    Alarm,
    Timer,
}

/// What is ahead within a day, the soonest first, timers that run before all.
pub fn agenda(
    data: &CalendarData,
    runtime: &Runtime,
    now: DateTime,
    now_ms: u64,
    lang: Language,
    limit: usize,
) -> Vec<AgendaLine> {
    let hour = |time: TimeOfDay| format!("{:02}:{:02}", time.hour, time.minute);
    let mut lines: Vec<AgendaLine> = active_timers(data, runtime, now_ms)
        .into_iter()
        .map(|timer| AgendaLine {
            kind: AgendaKind::Timer,
            title: timer.label.clone(),
            when: String::new(),
            lead: timer.formatted_remaining(),
            color: None,
        })
        .collect();
    let mut ahead: Vec<(DateTime, AgendaLine)> = upcoming_events(data, now, 1, limit)
        .into_iter()
        .filter(|event| !event.all_day && event.minutes_until_start < 24 * 60)
        .map(|event| {
            let line = AgendaLine {
                kind: AgendaKind::Event,
                title: event.title.clone(),
                when: format!("{} – {}", hour(event.start.time), hour(event.end.time)),
                lead: format_compact_event_lead(event.minutes_until_start, lang),
                color: Some(event.color & 0x00FF_FFFF),
            };
            (event.start, line)
        })
        .collect();
    let rings = data.alarms.iter().filter_map(|alarm| {
        let ring = alarm.next_ring(runtime, now)?;
        (now.minutes_until(ring) < 24 * 60).then(|| {
            let line = AgendaLine {
                kind: AgendaKind::Alarm,
                title: alarm.label.clone(),
                when: String::new(),
                lead: hour(alarm.time),
                color: None,
            };
            (ring, line)
        })
    });
    ahead.extend(rings);
    ahead.sort_by_key(|(at, _)| *at);
    lines.extend(ahead.into_iter().map(|(_, line)| line));
    lines.truncate(limit);
    lines
}

/// Best timed (non-all-day) visible event to surface in the Menu Bar live pill.
///
/// Priority:
/// 1. An imminent timed event starting within `0..=15` minutes (soonest first).
/// 2. A timed event currently in progress (soonest to end first).
/// 3. The next timed event starting within `max_ahead_minutes` (soonest first).
pub fn next_timed_event(
    data: &CalendarData,
    now: DateTime,
    max_ahead_minutes: i64,
) -> Option<UpcomingEvent> {
    let ahead = max_ahead_minutes.max(0);
    let from = now;
    let to = now.add_minutes(ahead + 1);
    let mut candidates = Vec::new();
    for event in data
        .events
        .iter()
        .filter(|event| !event.all_day && data.shows(event))
    {
        let color = data.calendar_color(event.calendar);
        for occ in occurrences(event, from, to) {
            if occ.end <= now {
                continue;
            }
            let minutes_until_start = now.minutes_until(occ.start);
            if minutes_until_start > ahead {
                continue;
            }
            candidates.push(UpcomingEvent {
                event_id: event.id,
                title: event.title.clone(),
                location: event.location.clone(),
                color,
                start: occ.start,
                end: occ.end,
                all_day: false,
                minutes_until_start,
            });
        }
    }
    candidates.sort_by(|a, b| {
        let bucket = |ev: &UpcomingEvent| -> u8 {
            if ev.minutes_until_start >= 0 && ev.minutes_until_start <= IMMINENT_EVENT_MINUTES {
                0
            } else if ev.minutes_until_start < 0 {
                1
            } else {
                2
            }
        };
        bucket(a)
            .cmp(&bucket(b))
            .then_with(|| {
                if bucket(a) == 1 {
                    a.end.cmp(&b.end)
                } else {
                    a.start.cmp(&b.start)
                }
            })
            .then_with(|| a.event_id.cmp(&b.event_id))
    });
    candidates.into_iter().next()
}

/// Searches visible upcoming events (from today through `horizon_days`) using fuzzy scoring on
/// title and location, keeping only the soonest matching occurrence of each repeating event.
pub fn search_events(
    data: &CalendarData,
    query: &str,
    now: DateTime,
    horizon_days: i64,
    limit: usize,
) -> Vec<UpcomingEvent> {
    let trimmed = query.trim();
    if trimmed.is_empty() || limit == 0 {
        return Vec::new();
    }
    let from = now.date.midnight();
    let to = now.date.add_days(horizon_days.max(0) + 1).midnight();
    let mut scored: Vec<(i32, i64, UpcomingEvent)> = Vec::new();
    for event in data.events.iter().filter(|event| data.shows(event)) {
        let title_score = fuzzy_score(trimmed, &event.title);
        let loc_score = if event.location.is_empty() {
            None
        } else {
            fuzzy_score(trimmed, &event.location).map(|s| s - 200)
        };
        let Some(score) = title_score.into_iter().chain(loc_score).max() else {
            continue;
        };
        let color = data.calendar_color(event.calendar);
        let mut occs = occurrences(event, from, to);
        occs.sort_by_key(|o| o.start);
        // Prefer the earliest occurrence that hasn't ended yet; fall back to today's occurrence.
        let picked = occs
            .iter()
            .find(|o| o.end > now)
            .or_else(|| occs.first())
            .copied();
        let Some(occ) = picked else {
            continue;
        };
        let minutes_until_start = now.minutes_until(occ.start);
        scored.push((
            score,
            minutes_until_start.abs(),
            UpcomingEvent {
                event_id: event.id,
                title: event.title.clone(),
                location: event.location.clone(),
                color,
                start: occ.start,
                end: occ.end,
                all_day: event.all_day,
                minutes_until_start,
            },
        ));
    }
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.start.cmp(&b.2.start))
            .then_with(|| a.2.event_id.cmp(&b.2.event_id))
    });
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(limit.min(scored.len()));
    for (_, _, ev) in scored {
        if seen.insert(ev.event_id) {
            out.push(ev);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

impl CalendarData {
    /// Creates and immediately starts a new countdown timer, returning its [`ItemId`].
    pub fn start_quick_timer(&mut self, duration_ms: u64, label: String, now_ms: u64) -> ItemId {
        let duration_ms = duration_ms.clamp(MIN_TIMER_DURATION_MS, MAX_TIMER_DURATION_MS);
        let id = self.new_id();
        let mut timer = Timer {
            id,
            label: label.trim().to_string(),
            duration_ms,
            state: TimerState::Idle,
            sound: 1,
        };
        timer.start(now_ms);
        self.timers.push(timer);
        id
    }

    /// Pauses a running timer. Returns `true` when state changed.
    pub fn pause_timer(&mut self, id: ItemId, now_ms: u64) -> bool {
        let Some(timer) = self.timers.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if !matches!(timer.state, TimerState::Running { .. }) {
            return false;
        }
        timer.pause(now_ms);
        true
    }

    /// Resumes a paused timer or starts an idle one. Returns `true` when state changed.
    pub fn resume_timer(&mut self, id: ItemId, now_ms: u64) -> bool {
        let Some(timer) = self.timers.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if matches!(timer.state, TimerState::Running { ends_at_ms } if ends_at_ms > now_ms) {
            return false;
        }
        timer.start(now_ms);
        true
    }

    /// Adds `extra_ms` (e.g. `+1 min`) to a running or paused timer, clamping to 24 hours.
    pub fn add_timer_time(&mut self, id: ItemId, extra_ms: u64, now_ms: u64) -> bool {
        if extra_ms == 0 {
            return false;
        }
        let Some(timer) = self.timers.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        match timer.state {
            TimerState::Running { ends_at_ms } => {
                let remaining = ends_at_ms.saturating_sub(now_ms);
                let next_remaining = remaining.saturating_add(extra_ms).min(MAX_TIMER_DURATION_MS);
                timer.duration_ms = timer
                    .duration_ms
                    .max(next_remaining)
                    .min(MAX_TIMER_DURATION_MS);
                timer.state = TimerState::Running {
                    ends_at_ms: now_ms.saturating_add(next_remaining),
                };
                true
            }
            TimerState::Paused { remaining_ms } => {
                let next_remaining = remaining_ms
                    .saturating_add(extra_ms)
                    .min(MAX_TIMER_DURATION_MS);
                timer.duration_ms = timer
                    .duration_ms
                    .max(next_remaining)
                    .min(MAX_TIMER_DURATION_MS);
                timer.state = TimerState::Paused {
                    remaining_ms: next_remaining,
                };
                true
            }
            TimerState::Idle => false,
        }
    }

    /// Resets a timer back to [`TimerState::Idle`]. Returns `true` when state changed.
    pub fn reset_timer(&mut self, id: ItemId) -> bool {
        let Some(timer) = self.timers.iter_mut().find(|t| t.id == id) else {
            return false;
        };
        if matches!(timer.state, TimerState::Idle) {
            return false;
        }
        timer.reset();
        true
    }

    /// Deletes a timer by id. Returns `true` if a timer was removed.
    pub fn remove_timer(&mut self, id: ItemId) -> bool {
        let before = self.timers.len();
        self.timers.retain(|t| t.id != id);
        self.timers.len() != before
    }

    /// Creates and arms a one-shot alarm at `time`, returning its [`ItemId`].
    pub fn create_quick_alarm(&mut self, time: TimeOfDay, label: String, now: DateTime) -> ItemId {
        let id = self.new_id();
        let clamped_time = TimeOfDay::new(time.hour.min(23), time.minute.min(59));
        self.alarms.push(Alarm {
            id,
            label: label.trim().to_string(),
            time: clamped_time,
            days: super::date::WeekdaySet::EMPTY,
            enabled: true,
            armed_at: now,
            sound: 1,
            snooze: true,
        });
        id
    }

    /// Creates a quick timed event in the first visible calendar (initializing default calendars
    /// in `lang` if none exist yet), returning its [`ItemId`].
    pub fn create_quick_event(
        &mut self,
        title: String,
        start: DateTime,
        duration_minutes: i64,
        lang: Language,
    ) -> ItemId {
        let names = calendar_strings(lang).default_calendars;
        let defaults: [(&str, u32); 3] = [
            (names[0], DEFAULT_CALENDAR_COLORS[0]),
            (names[1], DEFAULT_CALENDAR_COLORS[1]),
            (names[2], DEFAULT_CALENDAR_COLORS[2]),
        ];
        self.ensure_calendars(&defaults);
        let calendar = self
            .calendars
            .iter()
            .find(|c| c.visible)
            .or_else(|| self.calendars.first())
            .map_or(1, |c| c.id);
        let duration = duration_minutes.clamp(1, MAX_QUICK_EVENT_MINUTES);
        let id = self.new_id();
        self.events.push(Event {
            id,
            calendar,
            title: title.trim().to_string(),
            location: String::new(),
            notes: String::new(),
            start,
            end: start.add_minutes(duration),
            all_day: false,
            repeat: super::model::Repeat::default(),
            reminders: vec![DEFAULT_EVENT_REMINDER_MINUTES],
            skipped: Vec::new(),
        });
        id
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::model::{Repeat, RepeatUnit};

    fn base_data() -> CalendarData {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Personal", 0x0A_84_FF), ("Work", 0x30_D1_58)]);
        data
    }

    #[test]
    fn timer_countdown_formats_mm_ss_and_h_mm_ss_rounding_up() {
        assert_eq!(format_timer_countdown(0), "00:00");
        assert_eq!(format_timer_countdown(1), "00:01");
        assert_eq!(format_timer_countdown(999), "00:01");
        assert_eq!(format_timer_countdown(1_000), "00:01");
        assert_eq!(format_timer_countdown(1_001), "00:02");
        assert_eq!(format_timer_countdown(5 * 60_000), "05:00");
        assert_eq!(format_timer_countdown(3_600_000), "1:00:00");
        assert_eq!(format_timer_countdown(3_661_000), "1:01:01");
    }

    #[test]
    fn active_timers_orders_running_before_paused_and_computes_exact_next_tick() {
        let mut data = base_data();
        let runtime = Runtime::default();
        let now_ms = 1_000_000;

        let paused_id = data.start_quick_timer(60_000, "Tea".into(), now_ms);
        assert!(data.pause_timer(paused_id, now_ms + 10_000)); // 50s remaining

        let long_id = data.start_quick_timer(300_000, "Focus".into(), now_ms);
        let short_id = data.start_quick_timer(120_000, "Coffee".into(), now_ms);
        let idle_id = data.start_quick_timer(30_000, "Idle".into(), now_ms);
        assert!(data.reset_timer(idle_id));

        let active = active_timers(&data, &runtime, now_ms + 10_400);
        assert_eq!(active.len(), 3);
        assert_eq!(active[0].id, short_id);
        assert!(active[0].is_running());
        assert_eq!(active[0].remaining_ms, 109_600);
        assert_eq!(active[1].id, long_id);
        assert_eq!(active[2].id, paused_id);
        assert!(active[2].is_paused());

        let primary = primary_live_timer(&data, &runtime, now_ms + 10_400).unwrap();
        assert_eq!(primary.id, short_id);
        assert_eq!(primary.formatted_remaining(), "01:50");
        // 109_600 -> flips to 109_000 ("01:49") in 600 ms.
        assert_eq!(next_timer_tick_ms(&data, &runtime, now_ms + 10_400), Some(600));

        // When only paused/idle timers remain, next tick is None (0% idle cost).
        assert!(data.pause_timer(short_id, now_ms + 11_000));
        assert!(data.pause_timer(long_id, now_ms + 11_000));
        assert_eq!(next_timer_tick_ms(&data, &runtime, now_ms + 11_000), None);
    }

    #[test]
    fn add_timer_time_extends_running_and_paused_timers_and_clamps() {
        let mut data = base_data();
        let now_ms = 50_000;
        let id = data.start_quick_timer(60_000, "Pasta".into(), now_ms);
        assert!(data.add_timer_time(id, 60_000, now_ms + 20_000));
        assert_eq!(data.timer(id).unwrap().remaining_ms(now_ms + 20_000), 100_000);
        assert!(data.pause_timer(id, now_ms + 20_000));
        assert!(data.add_timer_time(id, 30_000, now_ms + 25_000));
        assert_eq!(data.timer(id).unwrap().remaining_ms(now_ms + 25_000), 130_000);
        assert!(data.remove_timer(id));
        assert!(data.timer(id).is_none());
    }

    #[test]
    fn next_timed_event_prioritizes_imminent_over_in_progress_and_skips_all_day() {
        let mut data = base_data();
        let today = Date::new(2026, 12, 13);
        let cal_id = data.calendars[0].id;

        // All-day holiday should never replace timed meetings in Menu Bar live pill.
        let id_all_day = data.new_id();
        data.events.push(Event {
            id: id_all_day,
            calendar: cal_id,
            title: "Holiday".into(),
            start: today.midnight(),
            end: today.add_days(1).midnight(),
            all_day: true,
            ..Event::default()
        });

        let id_standup = data.create_quick_event("Standup".into(), today.at(10, 0), 30, Language::EnUs);
        let id_review = data.create_quick_event("Design Review".into(), today.at(10, 30), 60, Language::EnUs);

        // At 10:05: Standup is in progress, Design Review is 25m away (> 15m) -> Standup wins.
        let ev = next_timed_event(&data, today.at(10, 5), 180).unwrap();
        assert_eq!(ev.event_id, id_standup);
        assert!(ev.is_in_progress());

        // At 10:20: Design Review is 10m away (<= 15m) -> Design Review wins.
        let ev = next_timed_event(&data, today.at(10, 20), 180).unwrap();
        assert_eq!(ev.event_id, id_review);
        assert_eq!(ev.minutes_until_start, 10);

        // At 06:00 with 60m lookahead: nothing within 60m -> None.
        assert_eq!(next_timed_event(&data, today.at(6, 0), 60), None);
    }

    #[test]
    fn search_events_deduplicates_repeating_events_and_matches_location() {
        let mut data = base_data();
        let today = Date::new(2026, 12, 13);
        let cal_id = data.calendars[0].id;
        let daily_id = data.new_id();
        data.events.push(Event {
            id: daily_id,
            calendar: cal_id,
            title: "Daily Standup".into(),
            location: "Room Alpha".into(),
            start: today.at(9, 30),
            end: today.at(9, 45),
            repeat: Repeat::every(RepeatUnit::Day),
            ..Event::default()
        });
        let dentist_id = data.create_quick_event(
            "Dentist".into(),
            today.add_days(2).at(14, 0),
            45,
            Language::EnUs,
        );

        let by_title = search_events(&data, "daily", today.at(8, 0), 14, 5);
        assert_eq!(by_title.len(), 1, "repeating event appears once");
        assert_eq!(by_title[0].event_id, daily_id);
        assert_eq!(by_title[0].start, today.at(9, 30));

        let by_location = search_events(&data, "alpha", today.at(8, 0), 14, 5);
        assert_eq!(by_location.len(), 1);
        assert_eq!(by_location[0].event_id, daily_id);

        let dentist = search_events(&data, "dent", today.at(8, 0), 14, 5);
        assert_eq!(dentist.len(), 1);
        assert_eq!(dentist[0].event_id, dentist_id);
    }

    #[test]
    fn quick_alarm_arms_for_next_occurrence() {
        let mut data = base_data();
        let now = Date::new(2026, 12, 13).at(8, 0);
        let id = data.create_quick_alarm(TimeOfDay::new(7, 30), "Wake up".into(), now);
        let alarm = data.alarm(id).unwrap();
        assert_eq!(
            alarm.next_ring(&Runtime::default(), now),
            Some(Date::new(2026, 12, 14).at(7, 30))
        );
    }

    #[test]
    fn menu_bar_live_pill_prioritizes_timer_over_event_and_is_none_when_idle() {
        let mut data = base_data();
        let runtime = Runtime::default();
        let now = Date::new(2026, 12, 13).at(10, 0);
        let now_ms = 2_000_000;

        // Nothing active or upcoming -> None (zero clutter).
        assert_eq!(
            compute_menu_bar_live_pill(&data, &runtime, now, now_ms, Language::EnUs, true, 120),
            None
        );

        // Upcoming event within 120m surfaces with compact lead time.
        data.create_quick_event("Design Review".into(), now.date.at(10, 25), 30, Language::EnUs);
        let ev_pill =
            compute_menu_bar_live_pill(&data, &runtime, now, now_ms, Language::EnUs, true, 120)
                .unwrap();
        assert_eq!(ev_pill.kind, MenuBarLiveKind::EventUpcoming);
        assert_eq!(ev_pill.label, "Design Review · 25m");

        // In-progress event shows localized "agora" in PT-BR.
        let in_prog = compute_menu_bar_live_pill(
            &data,
            &runtime,
            now.date.at(10, 30),
            now_ms,
            Language::PtBr,
            true,
            120,
        )
        .unwrap();
        assert_eq!(in_prog.kind, MenuBarLiveKind::EventInProgress);
        assert_eq!(in_prog.label, "Design Review · agora");

        // Active timer takes priority over the event.
        let id = data.start_quick_timer(272_000, "Coffee".into(), now_ms);
        let timer_pill =
            compute_menu_bar_live_pill(&data, &runtime, now, now_ms, Language::EnUs, true, 120)
                .unwrap();
        assert_eq!(timer_pill.kind, MenuBarLiveKind::TimerRunning);
        assert_eq!(timer_pill.label, "04:32");

        // Pausing flips kind to TimerPaused while keeping countdown visible.
        assert!(data.pause_timer(id, now_ms + 2_000));
        let paused_pill = compute_menu_bar_live_pill(
            &data,
            &runtime,
            now,
            now_ms + 5_000,
            Language::EnUs,
            true,
            120,
        )
        .unwrap();
        assert_eq!(paused_pill.kind, MenuBarLiveKind::TimerPaused);
        assert_eq!(paused_pill.label, "04:30");

        // Disabling timers falls back to the upcoming event.
        let fallback = compute_menu_bar_live_pill(
            &data,
            &runtime,
            now,
            now_ms + 5_000,
            Language::EnUs,
            false,
            120,
        )
        .unwrap();
        assert_eq!(fallback.kind, MenuBarLiveKind::EventUpcoming);
    }
}

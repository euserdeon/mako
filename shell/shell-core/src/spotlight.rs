//! Spotlight quick-command parsing and typed ecosystem actions.
//!
//! Pure, clock-free domain logic shared between Spotlight search (PR 2) and shell dispatch.
//! Supports natural English and Portuguese (PT-BR) quick timers, alarms, and calendar events
//! without colliding with calculator expressions or ordinary app/file queries.

use crate::appearance::{InterfaceTheme, SettingsPage};
use crate::calendar::{
    DEFAULT_QUICK_EVENT_MINUTES, Date, DateTime, ItemId, MAX_QUICK_EVENT_MINUTES,
    MAX_TIMER_DURATION_MS, MIN_TIMER_DURATION_MS, Section, TimeOfDay,
};
use crate::menu_bar::evaluate_calculator_expr;

/// Structured executable action returned by Spotlight items and quick commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotlightAction {
    /// Launch an executable, shortcut, URL, or file path.
    LaunchTarget(String),
    /// Copy text (for example a calculator result) to the clipboard.
    CopyText(String),
    /// Create and immediately start a countdown timer in Mako Calendar.
    StartTimer { duration_ms: u64, label: String },
    /// Pause an active timer by id.
    PauseTimer { timer_id: ItemId },
    /// Resume a paused timer (or start an idle one) by id.
    ResumeTimer { timer_id: ItemId },
    /// Extend a running or paused timer by `extra_ms`.
    AddTimerTime { timer_id: ItemId, extra_ms: u64 },
    /// Reset a timer back to idle.
    ResetTimer { timer_id: ItemId },
    /// Remove a timer completely.
    RemoveTimer { timer_id: ItemId },
    /// Create and arm a one-shot alarm in Mako Calendar.
    CreateAlarm { time: TimeOfDay, label: String },
    /// Create a timed calendar event in Mako Calendar.
    CreateEvent {
        title: String,
        start: DateTime,
        duration_minutes: i64,
    },
    /// Open Mako Calendar directly on a sidebar section.
    OpenCalendarSection(Section),
    /// Open Mako Calendar focused on a specific event occurrence.
    OpenCalendarEvent { event_id: ItemId, date: Date },
    /// Open Mako Settings directly on a specific sidebar page.
    OpenSettingsPage(SettingsPage),
    /// Open a folder directly inside Mako Finder.
    OpenFinderPath(String),
    /// Switch Mako's interface theme live.
    SetTheme(InterfaceTheme),
    /// Toggle Do Not Disturb / Focus Assist.
    ToggleDnd,
    /// Open the Empty Trash flow.
    EmptyTrash,
    /// Lock the Windows workstation.
    LockScreen,
    /// Put the computer to sleep.
    Sleep,
}

/// Natural-language quick command recognized from the Spotlight search bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotlightCommand {
    StartTimer { duration_ms: u64, label: String },
    CreateAlarm { time: TimeOfDay, label: String },
    CreateEvent {
        title: String,
        start: DateTime,
        duration_minutes: i64,
    },
}

impl SpotlightCommand {
    pub fn into_action(self) -> SpotlightAction {
        match self {
            Self::StartTimer { duration_ms, label } => {
                SpotlightAction::StartTimer { duration_ms, label }
            }
            Self::CreateAlarm { time, label } => SpotlightAction::CreateAlarm { time, label },
            Self::CreateEvent {
                title,
                start,
                duration_minutes,
            } => SpotlightAction::CreateEvent {
                title,
                start,
                duration_minutes,
            },
        }
    }
}

/// Parses a Spotlight query into a quick timer, alarm, or calendar event command.
///
/// Examples:
/// - Timers: `"timer 10m"`, `"timer 1h 30m focus"`, `"timer 1:30 tea"`, `"temporizador 5m"`,
///   `"25m pomodoro"`, `"90s"`.
/// - Alarms: `"alarm 7:30"`, `"alarme 07:30 acordar"`, `"alarm 8pm gym"`, `"alarme 14h30 reunião"`.
/// - Events: `"event 15:00 Daily"`, `"evento 14:30 Dentista 45m"`, `"evento amanhã 9h Sync"`.
pub fn parse_spotlight_command(query: &str, now: DateTime) -> Option<SpotlightCommand> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((keyword, rest)) = split_first_word(trimmed) {
        let lower = keyword.to_lowercase();
        if matches!(lower.as_str(), "timer" | "temporizador" | "contagem") {
            return parse_timer_body(rest);
        }
        if matches!(lower.as_str(), "alarm" | "alarme" | "despertador") {
            return parse_alarm_body(rest);
        }
        if matches!(lower.as_str(), "event" | "evento" | "agendar") {
            return parse_event_body(rest, now);
        }
    }

    // Bare duration shorthand ("5m", "10 min café", "1h30m foco"), but never hijack math.
    if evaluate_calculator_expr(trimmed).is_none()
        && let Some((duration_ms, rest)) = parse_duration_prefix(trimmed)
    {
        return Some(SpotlightCommand::StartTimer {
            duration_ms,
            label: clean_label(rest),
        });
    }

    None
}

fn parse_timer_body(body: &str) -> Option<SpotlightCommand> {
    let body = strip_leading_preposition(body.trim());
    if body.is_empty() {
        return None;
    }
    let (duration_ms, rest) =
        parse_colon_duration_prefix(body).or_else(|| parse_duration_prefix(body))?;
    Some(SpotlightCommand::StartTimer {
        duration_ms,
        label: clean_label(rest),
    })
}

fn parse_alarm_body(body: &str) -> Option<SpotlightCommand> {
    let body = strip_leading_preposition(body.trim());
    if body.is_empty() {
        return None;
    }
    let (time, rest) = parse_time_prefix(body)?;
    Some(SpotlightCommand::CreateAlarm {
        time,
        label: clean_label(rest),
    })
}

fn parse_event_body(body: &str, now: DateTime) -> Option<SpotlightCommand> {
    let mut rest = body.trim();
    if rest.is_empty() {
        return None;
    }
    let mut day_offset: Option<i64> = None;
    if let Some((word, after)) = split_first_word(rest) {
        match word.to_lowercase().as_str() {
            "today" | "hoje" => {
                day_offset = Some(0);
                rest = after.trim_start();
            }
            "tomorrow" | "amanha" | "amanhã" => {
                day_offset = Some(1);
                rest = after.trim_start();
            }
            _ => {}
        }
    }
    rest = strip_leading_preposition(rest);
    let (time, after_time) = parse_time_prefix(rest)?;
    let (title, duration_minutes) = split_trailing_duration(after_time.trim());
    let title = clean_label(title);
    if title.is_empty() {
        return None;
    }
    let date = match day_offset {
        Some(offset) => now.date.add_days(offset),
        None => {
            if time > now.time {
                now.date
            } else {
                now.date.add_days(1)
            }
        }
    };
    Some(SpotlightCommand::CreateEvent {
        title,
        start: DateTime { date, time },
        duration_minutes,
    })
}

/// If `text` has at least two whitespace-separated parts and its final token is a standalone
/// duration (e.g. `"Dentist 45m"`), extracts `(title_without_duration, minutes)`.
fn split_trailing_duration(text: &str) -> (&str, i64) {
    if let Some(last_ws) = text.rfind(char::is_whitespace) {
        let head = text[..last_ws].trim();
        let tail = text[last_ws..].trim();
        if !head.is_empty()
            && let Some((ms, leftover)) = parse_duration_prefix(tail)
            && leftover.trim().is_empty()
        {
            let mins = ms.div_ceil(60_000) as i64;
            if (1..=MAX_QUICK_EVENT_MINUTES).contains(&mins) {
                return (head, mins);
            }
        }
    }
    (text, DEFAULT_QUICK_EVENT_MINUTES)
}

fn split_first_word(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_start();
    if s.is_empty() {
        return None;
    }
    match s.find(char::is_whitespace) {
        Some(idx) => Some((&s[..idx], s[idx..].trim_start())),
        None => Some((s, "")),
    }
}

fn strip_leading_preposition(s: &str) -> &str {
    if let Some((word, rest)) = split_first_word(s)
        && !rest.is_empty()
        && matches!(
            word.to_lowercase().as_str(),
            "for" | "at" | "de" | "para" | "as" | "às"
        )
    {
        return rest;
    }
    s
}

fn clean_label(s: &str) -> String {
    s.trim()
        .trim_start_matches(['-', ':', '–', '—'])
        .trim()
        .to_string()
}

/// Parses a `MM:SS` or `HH:MM:SS` timer duration prefix (used after an explicit timer keyword).
pub fn parse_colon_duration_prefix(input: &str) -> Option<(u64, &str)> {
    let (token, rest) = split_first_word(input)?;
    if !token.contains(':') {
        return None;
    }
    let parts: Vec<&str> = token.split(':').collect();
    if parts.len() != 2 && parts.len() != 3 {
        return None;
    }
    let nums: Option<Vec<u64>> = parts
        .iter()
        .map(|p| {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                None
            } else {
                p.parse::<u64>().ok()
            }
        })
        .collect();
    let nums = nums?;
    let total_secs = match nums.as_slice() {
        [m, s] if *s < 60 => m.checked_mul(60)?.checked_add(*s)?,
        [h, m, s] if *m < 60 && *s < 60 => h
            .checked_mul(3_600)?
            .checked_add(m.checked_mul(60)?)?
            .checked_add(*s)?,
        _ => return None,
    };
    let ms = total_secs.checked_mul(1_000)?;
    if !(MIN_TIMER_DURATION_MS..=MAX_TIMER_DURATION_MS).contains(&ms) {
        return None;
    }
    Some((ms, rest))
}

/// Parses one or more duration components at the start of `input` (e.g. `"1h 30m"`, `"25m foco"`,
/// `"90 seg"`), returning `(duration_ms, remaining_text)`.
pub fn parse_duration_prefix(input: &str) -> Option<(u64, &str)> {
    let mut cursor = input.trim_start();
    let mut total_ms: u64 = 0;
    let mut matched_any = false;

    while !cursor.is_empty() {
        let Some((amount, after_num)) = take_ascii_u64(cursor) else {
            break;
        };
        let after_ws = after_num.trim_start();
        let Some((unit_word, after_unit)) = take_ascii_alpha(after_ws) else {
            break;
        };
        let Some(unit_ms) = unit_to_ms(unit_word) else {
            break;
        };
        // Next character after unit must be whitespace, punctuation separator, or a new digit
        // (for compact forms like "1h30m"), never part of a longer word.
        let part_ms = amount.checked_mul(unit_ms)?;
        total_ms = total_ms.checked_add(part_ms)?;
        matched_any = true;
        cursor = after_unit.trim_start();
        // Allow optional connector "e"/"and" between compound duration parts ("1h e 30m").
        if let Some((word, after_conn)) = split_first_word(cursor)
            && matches!(word.to_lowercase().as_str(), "e" | "and")
            && parse_duration_component_ahead(after_conn)
        {
            cursor = after_conn;
        }
    }

    if !matched_any || !(MIN_TIMER_DURATION_MS..=MAX_TIMER_DURATION_MS).contains(&total_ms) {
        return None;
    }
    Some((total_ms, cursor))
}

fn parse_duration_component_ahead(s: &str) -> bool {
    let Some((_, after_num)) = take_ascii_u64(s.trim_start()) else {
        return false;
    };
    let Some((unit, _)) = take_ascii_alpha(after_num.trim_start()) else {
        return false;
    };
    unit_to_ms(unit).is_some()
}

fn take_ascii_u64(s: &str) -> Option<(u64, &str)> {
    let digits_len = s.bytes().take_while(u8::is_ascii_digit).count();
    if digits_len == 0 {
        return None;
    }
    let val = s[..digits_len].parse::<u64>().ok()?;
    Some((val, &s[digits_len..]))
}

fn take_ascii_alpha(s: &str) -> Option<(&str, &str)> {
    let len = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if len == 0 {
        return None;
    }
    Some((&s[..len], &s[len..]))
}

fn unit_to_ms(unit: &str) -> Option<u64> {
    match unit.to_ascii_lowercase().as_str() {
        "s" | "sec" | "secs" | "second" | "seconds" | "seg" | "segs" | "segundo" | "segundos" => {
            Some(1_000)
        }
        "m" | "min" | "mins" | "minute" | "minutes" | "minuto" | "minutos" => Some(60_000),
        "h" | "hr" | "hrs" | "hour" | "hours" | "hora" | "horas" => Some(3_600_000),
        _ => None,
    }
}

/// Parses a wall-clock time prefix (`7:30`, `14:05`, `8pm`, `7:30 am`, `14h30`, `7h`), returning
/// `(TimeOfDay, remaining_text)`.
pub fn parse_time_prefix(input: &str) -> Option<(TimeOfDay, &str)> {
    let s = input.trim_start();
    let (raw_hour, after_hour) = take_ascii_u64(s)?;
    if raw_hour > 23 {
        return None;
    }
    let mut hour = raw_hour as u8;
    let mut minute: u8 = 0;
    let mut cursor = after_hour;
    let mut has_explicit_sep = false;

    if let Some(after_colon) = cursor.strip_prefix(':') {
        let (m, after_min) = take_ascii_u64(after_colon)?;
        if m > 59 {
            return None;
        }
        minute = m as u8;
        cursor = after_min;
        has_explicit_sep = true;
    } else if let Some(after_h) = cursor
        .strip_prefix('h')
        .or_else(|| cursor.strip_prefix('H'))
    {
        // Only treat `h` as Portuguese time separator if followed by whitespace, end, or 2 digits.
        if let Some((m, after_min)) = take_ascii_u64(after_h) {
            if m > 59 {
                return None;
            }
            // Reject "1h30m" which is a duration, not a wall-clock time.
            if after_min
                .bytes()
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic())
            {
                return None;
            }
            minute = m as u8;
            cursor = after_min;
            has_explicit_sep = true;
        } else if after_h.is_empty() || after_h.starts_with(char::is_whitespace) {
            cursor = after_h;
            has_explicit_sep = true;
        } else {
            return None;
        }
    }

    // Optional `am` / `pm` suffix (attached or separated by whitespace).
    let after_ws = cursor.trim_start();
    let mut saw_ampm = false;
    if let Some((suffix, after_suffix)) = take_ascii_alpha(after_ws) {
        let lower = suffix.to_ascii_lowercase();
        if lower == "am" || lower == "pm" {
            // Ensure suffix isn't followed immediately by another letter/digit.
            if after_suffix.is_empty() || after_suffix.starts_with(char::is_whitespace) {
                if hour == 0 || hour > 12 {
                    return None;
                }
                hour = match (hour, lower.as_str()) {
                    (12, "am") => 0,
                    (12, "pm") => 12,
                    (h, "pm") => h + 12,
                    (h, _) => h,
                };
                cursor = after_suffix;
                saw_ampm = true;
            }
        }
    }

    if !has_explicit_sep && !saw_ampm {
        return None;
    }
    if !cursor.is_empty() && !cursor.starts_with(char::is_whitespace) {
        return None;
    }

    Some((TimeOfDay::new(hour, minute), cursor.trim_start()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime {
        Date::new(2026, 12, 13).at(10, 0)
    }

    #[test]
    fn parses_explicit_and_shorthand_timers_in_en_and_pt() {
        assert_eq!(
            parse_spotlight_command("timer 10m", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 600_000,
                label: String::new(),
            })
        );
        assert_eq!(
            parse_spotlight_command("temporizador 1h 30m foco profundo", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 5_400_000,
                label: "foco profundo".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("timer 1:30 café", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 90_000,
                label: "café".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("25m pomodoro", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 1_500_000,
                label: "pomodoro".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("1h e 15 min macarrão", now()),
            Some(SpotlightCommand::StartTimer {
                duration_ms: 4_500_000,
                label: "macarrão".into(),
            })
        );
    }

    #[test]
    fn does_not_misparse_math_or_app_names_as_timers() {
        assert_eq!(parse_spotlight_command("5", now()), None);
        assert_eq!(parse_spotlight_command("2 + 2", now()), None);
        assert_eq!(parse_spotlight_command("10 * 5", now()), None);
        assert_eq!(parse_spotlight_command("firefox", now()), None);
        assert_eq!(parse_spotlight_command("timer 0m", now()), None);
        assert_eq!(parse_spotlight_command("timer 25h", now()), None);
    }

    #[test]
    fn parses_alarms_in_24h_12h_and_pt_h_notation() {
        assert_eq!(
            parse_spotlight_command("alarm 7:30", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(7, 30),
                label: String::new(),
            })
        );
        assert_eq!(
            parse_spotlight_command("alarme às 14h30 reunião", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(14, 30),
                label: "reunião".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("alarm 8 pm gym", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(20, 0),
                label: "gym".into(),
            })
        );
        assert_eq!(
            parse_spotlight_command("despertador 7h acordar", now()),
            Some(SpotlightCommand::CreateAlarm {
                time: TimeOfDay::new(7, 0),
                label: "acordar".into(),
            })
        );
        assert_eq!(parse_spotlight_command("alarm 13pm", now()), None);
        assert_eq!(parse_spotlight_command("alarm 25:00", now()), None);
    }

    #[test]
    fn parses_quick_events_with_day_rollover_and_optional_duration() {
        // 15:00 is ahead of 10:00 -> scheduled today with default 60m duration.
        assert_eq!(
            parse_spotlight_command("event 15:00 Design Review", now()),
            Some(SpotlightCommand::CreateEvent {
                title: "Design Review".into(),
                start: Date::new(2026, 12, 13).at(15, 0),
                duration_minutes: 60,
            })
        );
        // 09:00 already passed at 10:00 -> rolls over to tomorrow; explicit 30m duration.
        assert_eq!(
            parse_spotlight_command("evento 9h Standup 30m", now()),
            Some(SpotlightCommand::CreateEvent {
                title: "Standup".into(),
                start: Date::new(2026, 12, 14).at(9, 0),
                duration_minutes: 30,
            })
        );
        // Explicit tomorrow in PT-BR.
        assert_eq!(
            parse_spotlight_command("evento amanhã 14h30 Dentista 45m", now()),
            Some(SpotlightCommand::CreateEvent {
                title: "Dentista".into(),
                start: Date::new(2026, 12, 14).at(14, 30),
                duration_minutes: 45,
            })
        );
        // Missing title should not emit an empty event.
        assert_eq!(parse_spotlight_command("evento 15:00", now()), None);
    }
}

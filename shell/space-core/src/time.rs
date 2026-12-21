//! Pure-Rust ISO-8601 UTC parsing, local offset date formatting, and T-minus countdown helpers.

/// Decomposed countdown timer (`T−` when `future` is true, `T+` when elapsed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountdownParts {
    pub future: bool,
    pub days: u64,
    pub hours: u64,
    pub minutes: u64,
    pub seconds: u64,
}

impl CountdownParts {
    /// Computes the countdown between `now_unix_ms` and `target_unix_ms`.
    pub fn between(now_unix_ms: i64, target_unix_ms: i64) -> Self {
        let diff_ms = target_unix_ms.saturating_sub(now_unix_ms);
        let future = diff_ms >= 0;
        let total_secs = diff_ms.unsigned_abs() / 1_000;
        let days = total_secs / 86_400;
        let hours = (total_secs % 86_400) / 3_600;
        let minutes = (total_secs % 3_600) / 60;
        let seconds = total_secs % 60;
        Self {
            future,
            days,
            hours,
            minutes,
            seconds,
        }
    }
}

/// Full countdown string for hero/detail views: `T− 02d 04:12:33` or `T− 04:12:33`.
pub fn format_countdown_full(now_unix_ms: i64, target_unix_ms: i64) -> String {
    let p = CountdownParts::between(now_unix_ms, target_unix_ms);
    let sign = if p.future { "T\u{2212}" } else { "T+" };
    if p.days > 0 {
        format!(
            "{sign} {:02}d {:02}:{:02}:{:02}",
            p.days, p.hours, p.minutes, p.seconds
        )
    } else {
        format!("{sign} {:02}:{:02}:{:02}", p.hours, p.minutes, p.seconds)
    }
}

/// Compact countdown for list rows: `T− 14d 03h`, `T− 04:12:33`, or `T+ 12m`.
pub fn format_countdown_compact(now_unix_ms: i64, target_unix_ms: i64) -> String {
    let p = CountdownParts::between(now_unix_ms, target_unix_ms);
    let sign = if p.future { "T\u{2212}" } else { "T+" };
    if p.days >= 2 {
        format!("{sign} {}d {:02}h", p.days, p.hours)
    } else if p.days == 1 {
        format!("{sign} 1d {:02}h {:02}m", p.hours, p.minutes)
    } else {
        format!("{sign} {:02}:{:02}:{:02}", p.hours, p.minutes, p.seconds)
    }
}

/// Parses an ISO-8601 UTC timestamp such as `"2026-12-16T20:39:00Z"` or
/// `"2026-12-16T20:39:00.123+00:00"` into Unix epoch milliseconds.
pub fn parse_iso8601_utc_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    let hour: i64 = s[11..13].parse().ok()?;
    let minute: i64 = s[14..16].parse().ok()?;
    let second: i64 = s[17..19].parse().ok()?;

    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }

    let mut rest = &s[19..];
    let mut millis: i64 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits_len = after_dot
            .bytes()
            .take_while(|b| b.is_ascii_digit())
            .count();
        let frac = &after_dot[..digits_len];
        millis = match frac.len() {
            0 => 0,
            1 => frac.parse::<i64>().ok()? * 100,
            2 => frac.parse::<i64>().ok()? * 10,
            _ => frac[..3].parse::<i64>().ok()?,
        };
        rest = &after_dot[digits_len..];
    }

    let tz_offset_secs: i64 = if rest.is_empty() || rest == "Z" || rest == "z" {
        0
    } else if rest.len() >= 6 && (rest.starts_with('+') || rest.starts_with('-')) {
        let sign = if rest.starts_with('+') { 1 } else { -1 };
        let tz_h: i64 = rest[1..3].parse().ok()?;
        let tz_m: i64 = if rest.as_bytes()[3] == b':' {
            rest[4..6].parse().ok()?
        } else {
            rest[3..5].parse().ok()?
        };
        sign * (tz_h * 3_600 + tz_m * 60)
    } else {
        0
    };

    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3_600 + minute * 60 + second - tz_offset_secs;
    Some(secs * 1_000 + millis)
}

/// Formats Unix ms shifted by `tz_offset_minutes` (e.g. `-180` for BRT) into `"DD Mon YYYY · HH:MM"`.
pub fn format_utc_datetime(
    unix_ms: i64,
    tz_offset_minutes: i32,
    months_short: &[&str; 12],
) -> String {
    let shifted_secs = unix_ms.div_euclid(1_000) + i64::from(tz_offset_minutes) * 60;
    let days = shifted_secs.div_euclid(86_400);
    let secs_of_day = shifted_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let mon = months_short
        .get((month as usize).saturating_sub(1))
        .copied()
        .unwrap_or("???");
    format!("{day:02} {mon} {year} \u{00b7} {hour:02}:{minute:02}")
}

/// Formats only the time `"HH:MM"` for a Unix ms shifted by `tz_offset_minutes`.
pub fn format_local_hm(unix_ms: i64, tz_offset_minutes: i32) -> String {
    let shifted_secs = unix_ms.div_euclid(1_000) + i64::from(tz_offset_minutes) * 60;
    let secs_of_day = shifted_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    format!("{hour:02}:{minute:02}")
}

/// Human-friendly formatting for ISO-8601 duration strings like `"P188DT12H39M"` or `"-PT00H01M00S"`.
pub fn format_iso_duration(raw: &str) -> String {
    let s = raw.trim();
    if s.is_empty() {
        return String::new();
    }
    let (sign, body) = if let Some(rest) = s.strip_prefix('-') {
        ("\u{2212}", rest)
    } else if let Some(rest) = s.strip_prefix('+') {
        ("+", rest)
    } else {
        ("", s)
    };
    let Some(body) = body.strip_prefix('P') else {
        return s.to_string();
    };
    let mut parts = Vec::new();
    let mut num = String::new();
    let mut in_time = false;
    for ch in body.chars() {
        if ch == 'T' {
            in_time = true;
            num.clear();
            continue;
        }
        if ch.is_ascii_digit() {
            num.push(ch);
            continue;
        }
        if let Ok(val) = num.parse::<u64>()
            && val > 0
        {
            let unit = match (in_time, ch) {
                (false, 'Y') => "y",
                (false, 'M') => "mo",
                (false, 'D') => "d",
                (true, 'H') => "h",
                (true, 'M') => "m",
                (true, 'S') => "s",
                _ => "",
            };
            if !unit.is_empty() {
                parts.push(format!("{val}{unit}"));
            }
        }
        num.clear();
    }
    if parts.is_empty() {
        "0s".to_string()
    } else {
        format!("{sign}{}", parts.join(" "))
    }
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let m = u64::from(month);
    let d = u64::from(day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Howard Hinnant's days-to-civil algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_iso8601_utc_and_offsets() {
        assert_eq!(parse_iso8601_utc_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            parse_iso8601_utc_ms("2026-12-16T20:39:00Z"),
            parse_iso8601_utc_ms("2026-12-16T17:39:00-03:00")
        );
        assert_eq!(parse_iso8601_utc_ms("invalid"), None);
    }

    #[test]
    fn formats_countdown_future_and_elapsed() {
        let target = 1_000_000_000_000i64;
        let now = target - (2 * 86_400 + 4 * 3_600 + 12 * 60 + 33) * 1_000;
        assert_eq!(format_countdown_full(now, target), "T\u{2212} 02d 04:12:33");
        assert_eq!(format_countdown_compact(now, target), "T\u{2212} 2d 04h");
        assert_eq!(
            format_countdown_full(target + 65_000, target),
            "T+ 00:01:05"
        );
    }

    #[test]
    fn formats_iso_duration_cleanly() {
        assert_eq!(format_iso_duration("P188DT12H39M"), "188d 12h 39m");
        assert_eq!(format_iso_duration("-PT00H01M00S"), "\u{2212}1m");
    }
}

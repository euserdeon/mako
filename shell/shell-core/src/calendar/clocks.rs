//! The timer, the stopwatch and the world clock as people read and type them: countdowns,
//! hundredths of a second, durations typed in many ways, and how far a city's clock is from
//! the local one.

use crate::Language;

/// The longest timer, in milliseconds: 99 hours.
pub const MAX_TIMER_MS: u64 = 99 * 3_600_000;

/// What a countdown shows: "04:59", "1:02:03". Seconds round up, so it reads "00:00" only once
/// it is over.
pub fn format_countdown(ms: u64) -> String {
    let total = ms.div_ceil(1000);
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// The stopwatch to the hundredth: "00:12,34" ("00:12.34" in English), and "1:02:03,45" once
/// it passes an hour.
pub fn format_stopwatch(ms: u64, lang: Language) -> String {
    let mark = match lang {
        Language::EnUs => '.',
        _ => ',',
    };
    let hundredths = ms / 10;
    let (hours, minutes, seconds, rest) = (
        hundredths / 360_000,
        hundredths / 6000 % 60,
        hundredths / 100 % 60,
        hundredths % 100,
    );
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}{mark}{rest:02}")
    } else {
        format!("{minutes:02}:{seconds:02}{mark}{rest:02}")
    }
}

/// How long a timer is, in words: "5 min", "1 h 30 min", "45 s", "1 min 30 s" (English
/// "1 hr 30 min", "45 sec").
pub fn format_duration(ms: u64, lang: Language) -> String {
    let (hour, second) = match lang {
        Language::EnUs => ("hr", "sec"),
        _ => ("h", "s"),
    };
    let total = ms.div_ceil(1000);
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    let mut parts = Vec::new();
    if hours > 0 {
        parts.push(format!("{hours} {hour}"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes} min"));
    }
    if seconds > 0 || parts.is_empty() {
        parts.push(format!("{seconds} {second}"));
    }
    parts.join(" ")
}

/// Reads a duration typed for a timer, in milliseconds:
/// - a number alone is minutes: "5", "2,5";
/// - with colons, "1:30" is minutes and seconds and "1:02:03" hours, minutes and seconds;
/// - with units: "90s", "25 min", "1h30", "1 h 30 m", "2 horas", "1m30".
///
/// `None` for nothing, for zero, for more than [`MAX_TIMER_MS`] and for text that is not a
/// duration.
pub fn parse_duration(text: &str) -> Option<u64> {
    let text = text.trim().to_lowercase().replace(',', ".");
    if text.is_empty() {
        return None;
    }
    let ms = if text.contains(':') {
        by_colons(&text)?
    } else if text.chars().all(|ch| ch.is_ascii_digit() || ch == '.') {
        let minutes: f64 = text.parse().ok()?;
        (minutes * 60_000.0).round() as u64
    } else {
        by_units(&text)?
    };
    (ms > 0 && ms <= MAX_TIMER_MS).then_some(ms)
}

/// "1:30" (minutes and seconds) or "1:02:03" (hours, minutes and seconds). A missing first
/// part is zero: ":45".
fn by_colons(text: &str) -> Option<u64> {
    let parts: Vec<&str> = text.split(':').map(str::trim).collect();
    let number = |part: &str| -> Option<u64> {
        if part.is_empty() {
            Some(0)
        } else if part.chars().all(|ch| ch.is_ascii_digit()) && part.len() <= 4 {
            part.parse().ok()
        } else {
            None
        }
    };
    let seconds = match parts.as_slice() {
        [minutes, seconds] => {
            let seconds = number(seconds)?;
            (seconds < 60).then_some(())?;
            number(minutes)? * 60 + seconds
        }
        [hours, minutes, seconds] => {
            let (minutes, seconds) = (number(minutes)?, number(seconds)?);
            (minutes < 60 && seconds < 60).then_some(())?;
            number(hours)? * 3600 + minutes * 60 + seconds
        }
        _ => return None,
    };
    Some(seconds * 1000)
}

/// Numbers each followed by a unit; a bare number after hours is minutes ("1h30"), after
/// minutes seconds ("1m30").
fn by_units(text: &str) -> Option<u64> {
    let mut ms = 0.0f64;
    let mut chars = text.chars().peekable();
    // What a number with no unit of its own counts in: minutes, until a unit says otherwise.
    let mut next_unit = 60_000.0;
    let mut seen_unit = false;
    loop {
        while chars.next_if(|ch| ch.is_whitespace()).is_some() {}
        if chars.peek().is_none() {
            break;
        }
        let mut number = String::new();
        while let Some(ch) = chars.next_if(|ch| ch.is_ascii_digit() || *ch == '.') {
            number.push(ch);
        }
        let value: f64 = number.parse().ok()?;
        while chars.next_if(|ch| ch.is_whitespace()).is_some() {}
        let mut word = String::new();
        while let Some(ch) = chars.next_if(|ch| ch.is_alphabetic()) {
            word.push(ch);
        }
        let unit = match word.as_str() {
            "" if seen_unit => next_unit,
            "" => return None,
            "h" | "hr" | "hrs" | "hora" | "horas" | "hour" | "hours" | "heure" | "heures" | "std"
            | "stunde" | "stunden" | "ora" | "ore" => 3_600_000.0,
            "m" | "min" | "mins" | "minuto" | "minutos" | "minute" | "minutes" | "minuten" | "minuti" => 60_000.0,
            "s" | "seg" | "sec" | "secs" | "segundo" | "segundos" | "second" | "seconds" | "seconde"
            | "secondes" | "sek" | "sekunde" | "sekunden" | "secondo" | "secondi" => 1_000.0,
            _ => return None,
        };
        next_unit = if unit >= 3_600_000.0 {
            60_000.0
        } else {
            1_000.0
        };
        seen_unit = true;
        ms += value * unit;
    }
    seen_unit.then(|| ms.round() as u64)
}

/// How far a city's clock is from the local one, `minutes` ahead (negative: behind):
/// "+3 h", "−4 h 30 min", "+45 min" (English "+3 hrs"). Zero is the caller's to word.
pub fn format_offset(minutes: i64, lang: Language) -> String {
    let sign = if minutes < 0 { '\u{2212}' } else { '+' };
    let (hours, rest) = (minutes.abs() / 60, minutes.abs() % 60);
    let hour = match (lang, hours) {
        (Language::EnUs, 1) => "hr",
        (Language::EnUs, _) => "hrs",
        _ => "h",
    };
    match (hours, rest) {
        (0, rest) => format!("{sign}{rest} min"),
        (hours, 0) => format!("{sign}{hours} {hour}"),
        (hours, rest) => format!("{sign}{hours} {hour} {rest} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_countdown_rounds_its_seconds_up_and_grows_hours() {
        assert_eq!(format_countdown(300_000), "05:00");
        assert_eq!(format_countdown(299_001), "05:00");
        assert_eq!(format_countdown(299_000), "04:59");
        assert_eq!(format_countdown(1), "00:01");
        assert_eq!(format_countdown(0), "00:00");
        assert_eq!(format_countdown(3_723_000), "1:02:03");
    }

    #[test]
    fn the_stopwatch_shows_hundredths_with_the_language_s_mark() {
        assert_eq!(format_stopwatch(0, Language::PtBr), "00:00,00");
        assert_eq!(format_stopwatch(12_345, Language::PtBr), "00:12,34");
        assert_eq!(format_stopwatch(12_345, Language::EnUs), "00:12.34");
        assert_eq!(format_stopwatch(61_999, Language::PtBr), "01:01,99");
        assert_eq!(format_stopwatch(3_723_450, Language::EnUs), "1:02:03.45");
    }

    #[test]
    fn a_duration_reads_in_words() {
        assert_eq!(format_duration(300_000, Language::PtBr), "5 min");
        assert_eq!(format_duration(5_400_000, Language::PtBr), "1 h 30 min");
        assert_eq!(format_duration(5_400_000, Language::EnUs), "1 hr 30 min");
        assert_eq!(format_duration(45_000, Language::EnUs), "45 sec");
        assert_eq!(format_duration(90_000, Language::PtBr), "1 min 30 s");
        assert_eq!(format_duration(0, Language::PtBr), "0 s");
    }

    #[test]
    fn a_typed_duration_is_minutes_colons_or_units() {
        let min = |m: u64| Some(m * 60_000);
        assert_eq!(parse_duration("5"), min(5));
        assert_eq!(parse_duration(" 2,5 "), Some(150_000));
        assert_eq!(parse_duration("1:30"), Some(90_000));
        assert_eq!(parse_duration(":45"), Some(45_000));
        assert_eq!(parse_duration("05:00"), min(5));
        assert_eq!(parse_duration("1:02:03"), Some(3_723_000));
        assert_eq!(parse_duration("90s"), Some(90_000));
        assert_eq!(parse_duration("25 min"), min(25));
        assert_eq!(parse_duration("1h30"), min(90));
        assert_eq!(parse_duration("1 h 30 m"), min(90));
        assert_eq!(parse_duration("1m30"), Some(90_000));
        assert_eq!(parse_duration("2 horas"), min(120));
        assert_eq!(parse_duration("1 hour 5 minutes"), min(65));
        // Not durations, nothing, zero and too long.
        for text in [
            "", "  ", "abc", "5 dias", "1:75", "1:2:3:4", "0", "0:00", "100h", "1h 2x", "h",
        ] {
            assert_eq!(parse_duration(text), None, "{text:?}");
        }
        assert_eq!(parse_duration("99:00:00"), Some(MAX_TIMER_MS));
    }

    #[test]
    fn an_offset_is_signed_hours_and_minutes() {
        assert_eq!(format_offset(180, Language::PtBr), "+3 h");
        assert_eq!(format_offset(-270, Language::PtBr), "\u{2212}4 h 30 min");
        assert_eq!(format_offset(45, Language::PtBr), "+45 min");
        assert_eq!(format_offset(60, Language::EnUs), "+1 hr");
        assert_eq!(format_offset(-600, Language::EnUs), "\u{2212}10 hrs");
    }
}

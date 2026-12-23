//! Dates and times as people read and type them, in both languages.

use crate::i18n::format::month_in_a_sentence;
use crate::{Language, UiStrings};

use super::date::{Date, DateTime, TimeOfDay, Weekday, WeekdaySet};
use super::model::CalendarView;
use super::strings::CalendarStrings;

/// "09:30", or "9:30 AM" on a 12-hour clock.
pub fn format_time(time: TimeOfDay, h24: bool) -> String {
    crate::i18n::format::format_clock_time(time.hour, time.minute, h24)
}

/// A time as typed: "9", "930", "0930", "9:30", "9h30", "9h", "21.15", "9pm", "9:30 am".
pub fn parse_time(text: &str) -> Option<TimeOfDay> {
    let lower = text.trim().to_lowercase();
    let (body, half) = if let Some(body) = lower.strip_suffix("am") {
        (body, Some(false))
    } else if let Some(body) = lower.strip_suffix("pm") {
        (body, Some(true))
    } else if let Some(body) = lower.strip_suffix('a') {
        (body, Some(false))
    } else if let Some(body) = lower.strip_suffix('p') {
        (body, Some(true))
    } else {
        (lower.as_str(), None)
    };
    let body = body.trim();
    let digits = |part: &str| -> Option<u32> {
        (!part.is_empty() && part.len() <= 2 && part.chars().all(|c| c.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let (hour, minute) = match body.split_once([':', 'h', '.', ' ']) {
        Some((hour, minute)) => {
            let minute = minute.trim().trim_end_matches(['m', 'i', 'n']);
            (
                digits(hour.trim())?,
                if minute.is_empty() {
                    0
                } else {
                    digits(minute)?
                },
            )
        }
        None if body.chars().all(|c| c.is_ascii_digit()) => match body.len() {
            1 | 2 => (body.parse().ok()?, 0),
            3 => (body[..1].parse().ok()?, body[1..].parse().ok()?),
            4 => (body[..2].parse().ok()?, body[2..].parse().ok()?),
            _ => return None,
        },
        None => return None,
    };
    let hour = match half {
        Some(_) if hour == 0 || hour > 12 => return None,
        Some(pm) => hour % 12 + if pm { 12 } else { 0 },
        None => hour,
    };
    (hour < 24 && minute < 60).then(|| TimeOfDay::new(hour as u8, minute as u8))
}

/// "07/12/2026" in Portuguese, "12/07/2026" in English, "07.12.2026" in German.
pub fn format_date(date: Date, lang: Language) -> String {
    match lang {
        Language::EnUs => format!("{:02}/{:02}/{}", date.month, date.day, date.year),
        Language::DeDe => format!("{:02}.{:02}.{}", date.day, date.month, date.year),
        _ => format!("{:02}/{:02}/{}", date.day, date.month, date.year),
    }
}

/// A date as typed, in the language's order: "7/12/2026", "7/12" (the year of `near`),
/// "07-12-26", "7.12.2026"; and "2026-12-07" in either language.
pub fn parse_date(text: &str, lang: Language, near: Date) -> Option<Date> {
    let parts: Vec<&str> = text
        .trim()
        .split(['/', '-', '.', ' '])
        .filter(|part| !part.is_empty())
        .collect();
    let number = |part: &str| -> Option<i64> {
        (part.len() <= 4 && part.chars().all(|c| c.is_ascii_digit()))
            .then(|| part.parse().ok())
            .flatten()
    };
    let (year, month, day) = match parts.as_slice() {
        [year, month, day] if year.len() == 4 => (number(year)?, number(month)?, number(day)?),
        [first, second, rest @ ..] if rest.len() <= 1 => {
            let year = match rest.first() {
                Some(year) if year.len() <= 2 => 2000 + number(year)?,
                Some(year) => number(year)?,
                None => i64::from(near.year),
            };
            let (first, second) = (number(first)?, number(second)?);
            match lang {
                Language::EnUs => (year, first, second),
                _ => (year, second, first),
            }
        }
        _ => return None,
    };
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let date = Date::new(year as i32, month as u8, day as u8);
    date.is_valid().then_some(date)
}

/// The month and the year as two words, for a title: ("Dezembro", "2026").
pub fn month_title(date: Date, ui: &UiStrings) -> (&'static str, String) {
    (
        ui.months_full[usize::from(date.month.clamp(1, 12)) - 1],
        date.year.to_string(),
    )
}

/// The toolbar's title for what a view shows around `day`: the part in full weight, and the
/// part written beside it, lighter. A week that runs into another month names both.
pub fn period_title(
    view: CalendarView,
    day: Date,
    week_start: Weekday,
    ui: &UiStrings,
    strings: &CalendarStrings,
) -> (String, String) {
    let short = |date: Date| ui.months_short[usize::from(date.month.clamp(1, 12)) - 1];
    match view {
        CalendarView::Year => (day.year.to_string(), String::new()),
        CalendarView::Month => {
            let (month, year) = month_title(day, ui);
            (month.to_string(), year)
        }
        CalendarView::Day => (day_and_month(day, ui, strings), day.year.to_string()),
        CalendarView::Week => {
            let first = day.start_of_week(week_start);
            let last = first.add_days(6);
            if first.month == last.month {
                let (month, year) = month_title(first, ui);
                (month.to_string(), year)
            } else if first.year == last.year {
                (
                    format!("{} \u{2013} {}", short(first), short(last)),
                    last.year.to_string(),
                )
            } else {
                (
                    format!("{} {} \u{2013} {}", short(first), first.year, short(last)),
                    last.year.to_string(),
                )
            }
        }
    }
}

/// "7 de dezembro" / "December 7".
pub fn day_and_month(date: Date, ui: &UiStrings, strings: &CalendarStrings) -> String {
    let month = ui.months_full[usize::from(date.month.clamp(1, 12)) - 1];
    match strings.lang {
        Language::EnUs => format!("{month}{}{}", strings.day_month_joiner, date.day),
        lang => format!(
            "{}{}{}",
            date.day,
            strings.day_month_joiner,
            month_in_a_sentence(month, lang)
        ),
    }
}

/// "Segunda-feira, 7 de dezembro" / "Monday, December 7".
pub fn long_date(date: Date, ui: &UiStrings, strings: &CalendarStrings) -> String {
    let weekday = ui.weekdays_full[usize::from(date.weekday().index())];
    let day = day_and_month(date, ui, strings);
    match strings.lang {
        Language::FrFr | Language::ItIt => format!("{weekday} {day}"),
        _ => format!("{weekday}, {day}"),
    }
}

/// How long, to the minute: "45 min", "7 h 12 min", "2 d 5 h" (English "7 hr 12 min").
pub fn format_span(minutes: i64, lang: Language) -> String {
    let minutes = minutes.max(0);
    let hour = match lang {
        Language::EnUs => "hr",
        _ => "h",
    };
    let (days, hours, mins) = (minutes / (24 * 60), minutes / 60 % 24, minutes % 60);
    match (days, hours, mins) {
        (0, 0, mins) => format!("{mins} min"),
        (0, hours, 0) => format!("{hours} {hour}"),
        (0, hours, mins) => format!("{hours} {hour} {mins} min"),
        (days, 0, _) => format!("{days} d"),
        (days, hours, _) => format!("{days} d {hours} {hour}"),
    }
}

/// The days an alarm rings on: "Todo dia", "Dias úteis", "Fim de semana", "Uma vez", or the
/// days themselves in the order of a week that starts on `first`: "Seg, Qua, Sex".
pub fn alarm_days(
    days: WeekdaySet,
    first: Weekday,
    ui: &UiStrings,
    strings: &CalendarStrings,
) -> String {
    match days {
        _ if days.is_empty() => strings.once.to_string(),
        WeekdaySet::EVERY_DAY => strings.every_day.to_string(),
        WeekdaySet::WEEKDAYS => strings.weekdays.to_string(),
        WeekdaySet::WEEKENDS => strings.weekends.to_string(),
        _ => (0..7)
            .map(|step| Weekday::from_index((first.index() + step) % 7))
            .filter(|&day| days.contains(day))
            .map(|day| ui.weekdays_short[usize::from(day.index())])
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// When an occurrence happens, as the agenda says it for `day`: "Dia inteiro", "09:00 – 10:30",
/// or only the end that falls on that day when it spans several.
pub fn occurrence_span(
    start: DateTime,
    end: DateTime,
    all_day: bool,
    day: Date,
    h24: bool,
    strings: &CalendarStrings,
) -> String {
    let covers_day = start <= day.midnight() && end >= day.add_days(1).midnight();
    if all_day || covers_day {
        return strings.all_day.to_string();
    }
    let from = (start.date == day).then(|| format_time(start.time, h24));
    let to = (end <= day.add_days(1).midnight()).then(|| format_time(end.time, h24));
    match (from, to) {
        (Some(from), Some(to)) if start != end => format!("{from} – {to}"),
        (Some(from), _) => from,
        (None, Some(to)) => format!("– {to}"),
        (None, None) => strings.all_day.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::en_us::{CALENDAR as CALENDAR_EN_US, SHELL as STRINGS_EN_US};
    use crate::i18n::pt_br::{CALENDAR as CALENDAR_PT_BR, SHELL as STRINGS_PT_BR};

    #[test]
    fn each_view_titles_the_period_it_shows() {
        let title =
            |view, day| period_title(view, day, Weekday::Sunday, &STRINGS_PT_BR, &CALENDAR_PT_BR);
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let day = Date::new(2026, 12, 7);

        assert_eq!(title(CalendarView::Month, day), pair("Dezembro", "2026"));
        assert_eq!(title(CalendarView::Year, day), pair("2026", ""));
        assert_eq!(title(CalendarView::Day, day), pair("7 de dezembro", "2026"));
        assert_eq!(title(CalendarView::Week, day), pair("Dezembro", "2026"));
        // The week of 29 November to 5 December, and the one that crosses into 2027.
        assert_eq!(
            title(CalendarView::Week, Date::new(2026, 12, 1)),
            pair("Nov \u{2013} Dez", "2026")
        );
        assert_eq!(
            title(CalendarView::Week, Date::new(2026, 12, 30)),
            pair("Dez 2026 \u{2013} Jan", "2027")
        );
        assert_eq!(
            period_title(
                CalendarView::Day,
                day,
                Weekday::Sunday,
                &STRINGS_EN_US,
                &CALENDAR_EN_US
            ),
            pair("December 7", "2026")
        );
    }

    #[test]
    fn times_are_written_for_both_clocks() {
        assert_eq!(format_time(TimeOfDay::new(9, 5), true), "09:05");
        assert_eq!(format_time(TimeOfDay::new(0, 0), false), "12:00 AM");
        assert_eq!(format_time(TimeOfDay::new(12, 30), false), "12:30 PM");
        assert_eq!(format_time(TimeOfDay::new(23, 59), false), "11:59 PM");
    }

    #[test]
    fn typed_times_are_understood() {
        let time = |hour, minute| Some(TimeOfDay::new(hour, minute));
        assert_eq!(parse_time("9"), time(9, 0));
        assert_eq!(parse_time("930"), time(9, 30));
        assert_eq!(parse_time("0930"), time(9, 30));
        assert_eq!(parse_time(" 9:30 "), time(9, 30));
        assert_eq!(parse_time("9h30"), time(9, 30));
        assert_eq!(parse_time("21h"), time(21, 0));
        assert_eq!(parse_time("21.15"), time(21, 15));
        assert_eq!(parse_time("9pm"), time(21, 0));
        assert_eq!(parse_time("9:30 AM"), time(9, 30));
        assert_eq!(parse_time("12am"), time(0, 0));
        assert_eq!(parse_time("12:10 pm"), time(12, 10));
        for bad in ["", "25", "9:75", "abc", "13pm", "12345", ":30", "0am"] {
            assert_eq!(parse_time(bad), None, "{bad:?}");
        }
        // What the field shows always reads back.
        for (hour, minute) in [(0, 0), (9, 5), (12, 0), (23, 59)] {
            let shown = TimeOfDay::new(hour, minute);
            assert_eq!(parse_time(&format_time(shown, true)), Some(shown));
            assert_eq!(parse_time(&format_time(shown, false)), Some(shown));
        }
    }

    #[test]
    fn typed_dates_follow_the_language() {
        let near = Date::new(2026, 12, 7);
        let pt = |text| parse_date(text, Language::PtBr, near);
        let en = |text| parse_date(text, Language::EnUs, near);
        assert_eq!(pt("7/12/2026"), Some(Date::new(2026, 12, 7)));
        assert_eq!(en("7/12/2026"), Some(Date::new(2026, 7, 12)));
        assert_eq!(pt("25/12"), Some(Date::new(2026, 12, 25)));
        assert_eq!(pt("1-2-27"), Some(Date::new(2027, 2, 1)));
        assert_eq!(pt("2027-02-01"), Some(Date::new(2027, 2, 1)));
        assert_eq!(en("2027-02-01"), Some(Date::new(2027, 2, 1)));
        assert_eq!(pt("29/02/2028"), Some(Date::new(2028, 2, 29)));
        for bad in [
            "",
            "31/02/2026",
            "29/02/2027",
            "13/13/2026",
            "x/y",
            "7",
            "1/2/3/4",
        ] {
            assert_eq!(pt(bad), None, "{bad:?}");
        }
        for date in [Date::new(2026, 1, 9), Date::new(2028, 2, 29)] {
            for lang in [Language::PtBr, Language::EnUs] {
                assert_eq!(parse_date(&format_date(date, lang), lang, near), Some(date));
            }
        }
    }

    #[test]
    fn long_dates_read_naturally_in_both_languages() {
        let date = Date::new(2026, 12, 7);
        assert_eq!(
            long_date(date, &STRINGS_PT_BR, &CALENDAR_PT_BR),
            "Segunda-feira, 7 de dezembro"
        );
        for (lang, said) in [
            (Language::FrFr, "lundi 7 décembre"),
            (Language::ItIt, "lunedì 7 dicembre"),
            (Language::DeDe, "Montag, 7. Dezember"),
            (Language::EsEs, "lunes, 7 de diciembre"),
        ] {
            let ui = crate::i18n::ui_strings(lang);
            let calendar = super::super::strings::calendar_strings(lang);
            assert_eq!(long_date(date, ui, calendar).to_lowercase(), said.to_lowercase());
        }
        assert_eq!(
            long_date(date, &STRINGS_EN_US, &CALENDAR_EN_US),
            "Monday, December 7"
        );
        assert_eq!(
            month_title(date, &STRINGS_PT_BR),
            ("Dezembro", "2026".into())
        );
    }

    #[test]
    fn the_agenda_says_when_each_piece_of_an_event_happens() {
        let day = Date::new(2026, 12, 7);
        let s = &CALENDAR_PT_BR;
        let span = |start: DateTime, end: DateTime, all_day| {
            occurrence_span(start, end, all_day, day, true, s)
        };
        assert_eq!(span(day.at(9, 0), day.at(10, 30), false), "09:00 – 10:30");
        assert_eq!(span(day.at(9, 0), day.at(9, 0), false), "09:00");
        assert_eq!(
            span(day.midnight(), day.add_days(1).midnight(), true),
            "Dia inteiro"
        );
        // A timed event over three days: starts the day before, ends the day after.
        let (start, end) = (day.add_days(-1).at(22, 0), day.add_days(1).at(6, 0));
        assert_eq!(span(start, end, false), "Dia inteiro");
        assert_eq!(span(day.at(22, 0), end, false), "22:00");
        assert_eq!(span(start, day.at(6, 0), false), "– 06:00");
    }
}

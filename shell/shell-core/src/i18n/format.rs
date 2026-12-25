//! Centralized localized formatters shared across Mako Shell, Finder, Activity Monitor,
//! Calendar, Spotlight, and Dock Stacks.

use crate::calendar::calendar_strings;
use crate::i18n::{Language, ui_strings};

const KB: f64 = 1024.0;
const MB: f64 = KB * 1024.0;
const GB: f64 = MB * 1024.0;
const TB: f64 = GB * 1024.0;

/// Formats a byte count in human-readable binary units (`"42 B"`, `"12 KB"`, `"3.4 MB"`, `"1.42 GB"`, `"2.05 TB"`).
pub fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= TB {
        format!("{:.2} TB", b / TB)
    } else if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// A percentage, its number written already: "20%", with the space some languages put before the sign.
pub fn format_percent(number: &str, lang: Language) -> String {
    match lang {
        Language::FrFr | Language::DeDe => format!("{number}\u{a0}%"),
        _ => format!("{number}%"),
    }
}

/// Formats a byte count in Finder's compact readable style (`"420 B"`, `"1.4 KB"`, `"120 KB"`, `"104 GB"`),
/// using one decimal digit for values below 100 and zero decimals from 100 upward. The mark between
/// them is the active language's: `"1,4 KB"`.
pub fn format_bytes_compact(bytes: u64) -> String {
    let mark = crate::i18n::sonari_strings_in(crate::i18n::active_language()).decimal_mark;
    compact(bytes).replace('.', mark)
}

fn compact(bytes: u64) -> String {
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        let v = b / KB;
        if v >= 100.0 {
            format!("{v:.0} KB")
        } else {
            format!("{v:.1} KB")
        }
    } else if b < GB {
        let v = b / MB;
        if v >= 100.0 {
            format!("{v:.0} MB")
        } else {
            format!("{v:.1} MB")
        }
    } else if b < TB {
        let v = b / GB;
        if v >= 100.0 {
            format!("{v:.0} GB")
        } else {
            format!("{v:.1} GB")
        }
    } else {
        format!("{:.2} TB", b / TB)
    }
}

/// Formats a wall-clock `(hour, minute)` in 24-hour (`"09:30"`) or 12-hour (`"9:30 AM"`) style.
pub fn format_clock_time(hour: u8, minute: u8, use_24h: bool) -> String {
    if use_24h {
        return format!("{hour:02}:{minute:02}");
    }
    let suffix = if hour < 12 { "AM" } else { "PM" };
    let h12 = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{h12}:{minute:02} {suffix}")
}

/// Formats estimated remaining battery time (`"3h 42m"`, `"15 min"`).
pub fn format_remaining_duration(secs: u32) -> String {
    let total_mins = secs / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours > 0 {
        format!("{hours}h {mins:02}m")
    } else {
        format!("{mins} min")
    }
}

/// Formats a duration in `H:MM` form (`"3:45"`).
pub fn format_duration_hm(secs: u32) -> String {
    let mins = secs / 60;
    let h = mins / 60;
    let m = mins % 60;
    format!("{h}:{m:02}")
}

/// A day and its month as a language writes them side by side: `"7 dez"`, `"Dec 7"`, `"7. Dez"`.
pub fn format_day_month(day: u8, month: &str, lang: Language) -> String {
    match lang {
        Language::EnUs => format!("{month} {day}"),
        Language::DeDe => format!("{day}. {month}"),
        _ => format!("{day} {month}"),
    }
}

/// A month within a sentence: only English and German keep its capital.
pub fn month_in_a_sentence(month: &str, lang: Language) -> String {
    match lang {
        Language::EnUs | Language::DeDe => month.to_string(),
        _ => month.to_lowercase(),
    }
}

/// `noun` within a sentence: German nouns keep their capital.
pub fn noun_in_a_sentence(noun: &str, lang: Language) -> String {
    match lang {
        Language::DeDe => noun.to_string(),
        _ => noun.to_lowercase(),
    }
}

/// Formats a full localized date heading (e.g., `"Quarta-feira, 1 de Abril"` or `"Wednesday, April 1"`).
pub fn format_calendar_heading(
    month: u8,
    day: u8,
    weekday_sun0: u8,
    lang: Language,
) -> String {
    let s = ui_strings(lang);
    let joiner = calendar_strings(lang).day_month_joiner;
    let wd = s.weekdays_full[(weekday_sun0 as usize) % 7];
    let mo = s.months_full[(month.saturating_sub(1) as usize) % 12];
    match lang {
        Language::PtBr => format!("{wd}, {day}{joiner}{mo}"),
        Language::EnUs => format!("{wd}, {mo}{joiner}{day}"),
        // Neither has a comma there.
        Language::FrFr | Language::ItIt => format!("{wd} {day}{joiner}{}", month_in_a_sentence(mo, lang)),
        _ => format!("{wd}, {day}{joiner}{}", month_in_a_sentence(mo, lang)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_formatters_cover_all_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024), "2.00 GB");
        assert_eq!(format_bytes(2 * 1024 * 1024 * 1024 * 1024), "2.00 TB");

        assert_eq!(format_bytes_compact(420), "420 B");
        assert_eq!(format_bytes_compact(1536), "1.5 KB");
        crate::i18n::with_language(Language::PtBr, || assert_eq!(format_bytes_compact(1536), "1,5 KB"));
        assert_eq!(format_bytes_compact(120 * 1024), "120 KB");
        assert_eq!(format_bytes_compact(104 * 1024 * 1024 * 1024), "104 GB");
    }

    #[test]
    fn clock_and_duration_formatters_match_12h_24h_and_locales() {
        assert_eq!(format_clock_time(0, 5, true), "00:05");
        assert_eq!(format_clock_time(0, 5, false), "12:05 AM");
        assert_eq!(format_clock_time(12, 30, false), "12:30 PM");
        assert_eq!(format_clock_time(14, 7, false), "2:07 PM");

        assert_eq!(format_remaining_duration(45 * 60), "45 min");
        assert_eq!(format_remaining_duration(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(format_duration_hm(3 * 3600 + 45 * 60), "3:45");
        assert_eq!(format_percent("20", Language::PtBr), "20%");
        assert_eq!(format_percent("0,2", Language::FrFr), "0,2\u{a0}%");

        assert_eq!(
            format_calendar_heading(4, 1, 3, Language::PtBr),
            "Quarta-feira, 1 de Abril"
        );
        assert_eq!(
            format_calendar_heading(4, 1, 3, Language::EnUs),
            "Wednesday, April 1"
        );
        assert_eq!(format_calendar_heading(4, 1, 3, Language::DeDe), "Mittwoch, 1. April");
        assert_eq!(format_calendar_heading(4, 1, 3, Language::EsEs).to_lowercase(), "mi\u{e9}rcoles, 1 de abril");
        assert_eq!(format_calendar_heading(4, 1, 3, Language::FrFr).to_lowercase(), "mercredi 1 avril");
        assert_eq!(format_calendar_heading(4, 1, 3, Language::ItIt).to_lowercase(), "mercoled\u{ec} 1 aprile");
        assert_eq!(noun_in_a_sentence("Landungen", Language::DeDe), "Landungen");
        assert_eq!(noun_in_a_sentence("Landings", Language::EnUs), "landings");
        assert_eq!(format_day_month(7, "Dez", Language::DeDe), "7. Dez");
        assert_eq!(format_day_month(7, "d\u{e9}c.", Language::FrFr), "7 d\u{e9}c.");
        assert_eq!(format_day_month(7, "Dec", Language::EnUs), "Dec 7");
    }
}

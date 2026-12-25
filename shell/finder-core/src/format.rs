//! macOS Finder formatting helpers for file sizes, timestamps, and status bar.

use shell_core::i18n::{active_language, fill, finder_strings, ui_strings};

/// Decomposed local civil date/time (no external chrono/time crate required).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl LocalDateTime {
    /// Day index since Unix epoch (used for Today / Yesterday comparisons).
    #[inline]
    pub fn days_since_epoch(self) -> i64 {
        days_from_civil(self.year, self.month as u32, self.day as u32)
    }
}

/// Converts a UTC Unix timestamp + `utc_offset_secs` into a civil `LocalDateTime`.
///
/// Uses Howard Hinnant's exact civil-from-days algorithm (zero heap allocations, exact across
/// leap years and centuries).
pub fn unix_secs_to_local_datetime(unix_secs: i64, utc_offset_secs: i32) -> LocalDateTime {
    let local = unix_secs.saturating_add(utc_offset_secs as i64);
    let days = local.div_euclid(86_400);
    let secs_of_day = local.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    LocalDateTime {
        year,
        month: month as u8,
        day: day as u8,
        hour: (secs_of_day / 3600) as u8,
        minute: ((secs_of_day % 3600) / 60) as u8,
        second: (secs_of_day % 60) as u8,
    }
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year as i32, m as u32, d as u32)
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = u64::from(m);
    let d = u64::from(d);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Formats a Unix timestamp in macOS Finder style (in English):
/// - `"Today at 14:27"`
/// - `"Yesterday at 09:15"`
/// - `"May 5, 2026 at 15:26"`
pub fn format_macos_date(
    unix_secs: i64,
    utc_offset_secs: i32,
    now_local: LocalDateTime,
) -> String {
    if unix_secs <= 0 {
        return "--".to_string();
    }
    let dt = unix_secs_to_local_datetime(unix_secs, utc_offset_secs);
    let delta_days = now_local.days_since_epoch() - dt.days_since_epoch();

    let t = finder_strings();
    let time = format!("{:02}:{:02}", dt.hour, dt.minute);
    match delta_days {
        0 => fill(t.today_at, &[&time]),
        1 => fill(t.yesterday_at, &[&time]),
        _ => {
            let months = ui_strings(active_language()).months_short;
            let month = months[(dt.month.clamp(1, 12) - 1) as usize];
            let month = shell_core::i18n::format::month_in_a_sentence(month, active_language());
            fill(t.date_at, &[&month, &dt.day, &dt.year, &time])
        }
    }
}

/// Formats a Finder Size column cell (`"--"` for folders, human-readable units for files).
pub fn format_file_size(size_bytes: u64, is_dir: bool) -> String {
    if is_dir {
        return "--".to_string();
    }
    format_bytes_short(size_bytes)
}

/// Formats a byte count using crisp Finder SI/binary-friendly readable units (`420 B`, `1.4 KB`, `104 GB`).
pub fn format_bytes_short(bytes: u64) -> String {
    shell_core::i18n::format::format_bytes_compact(bytes)
}

/// Formats the centered bottom status bar text matching macOS Finder:
/// - `"56 items, 104 GB available"`
/// - `"1 of 56 selected, 104 GB available"`
pub fn format_status_bar(total_items: usize, selected_count: usize, free_bytes: Option<u64>) -> String {
    let t = finder_strings();
    let count_part = if selected_count > 0 {
        fill(t.selected, &[&selected_count, &total_items])
    } else if total_items == 1 {
        t.one_item.to_string()
    } else {
        fill(t.items, &[&total_items])
    };

    match free_bytes {
        Some(free) => fill(t.available, &[&count_part, &format_bytes_short(free)]),
        None => count_part,
    }
}

/// The most letters `short_name` leaves.
pub const SHORT_NAME: usize = 36;

/// `name` with its middle left out where it is too long for a sentence: its start and its extension
/// are what tell it.
pub fn short_name(name: &str) -> String {
    let letters: Vec<char> = name.chars().collect();
    if letters.len() <= SHORT_NAME {
        return name.to_string();
    }
    let end = SHORT_NAME / 3;
    let start: String = letters[..SHORT_NAME - end - 1].iter().collect();
    let end: String = letters[letters.len() - end..].iter().collect();
    format!("{}\u{2026}{}", start.trim_end(), end.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_name_keeps_its_start_and_its_extension() {
        assert_eq!(short_name("Relatório.pdf"), "Relatório.pdf");
        let long = short_name(&format!("Relatório {} final.pdf", "muito ".repeat(20)));
        assert!(long.starts_with("Relatório muito") && long.ends_with("final.pdf"), "{long}");
        assert!(long.chars().count() <= SHORT_NAME);
    }
    use shell_core::i18n::{Language, with_language};

    #[test]
    fn formats_today_yesterday_and_full_dates() {
        // 2026-12-04 18:00:00 UTC
        let now = LocalDateTime {
            year: 2026,
            month: 12,
            day: 4,
            hour: 18,
            minute: 0,
            second: 0,
        };
        let today_secs = now.days_since_epoch() * 86_400 + 14 * 3600 + 27 * 60;
        assert_eq!(format_macos_date(today_secs, 0, now), "Today at 14:27");

        let yest_secs = (now.days_since_epoch() - 1) * 86_400 + 9 * 3600 + 5 * 60;
        assert_eq!(format_macos_date(yest_secs, 0, now), "Yesterday at 09:05");

        let may5_days = days_from_civil(2026, 5, 5);
        let may5_secs = may5_days * 86_400 + 15 * 3600 + 26 * 60;
        assert_eq!(
            format_macos_date(may5_secs, 0, now),
            "May 5, 2026 at 15:26"
        );
    }

    #[test]
    fn dates_and_counts_read_naturally_in_portuguese() {
        with_language(Language::PtBr, || {
            let now = unix_secs_to_local_datetime(days_from_civil(2026, 12, 4) * 86_400, 0);
            let at = |y, m, d| days_from_civil(y, m, d) * 86_400 + 15 * 3600 + 26 * 60;
            assert_eq!(
                format_macos_date(at(2026, 12, 4), 0, now),
                "Hoje às 15:26"
            );
            assert_eq!(
                format_macos_date(at(2026, 5, 5), 0, now),
                "5 de mai de 2026 às 15:26"
            );
            assert_eq!(
                format_status_bar(56, 3, Some(104 * 1024 * 1024 * 1024)),
                "3 de 56 selecionados, 104 GB disponíveis"
            );
        });
    }

    #[test]
    fn formats_sizes_and_status_bar() {
        assert_eq!(format_file_size(0, true), "--");
        assert_eq!(format_file_size(512, false), "512 B");
        assert_eq!(format_file_size(1536, false), "1.5 KB");
        assert_eq!(
            format_status_bar(56, 0, Some(104 * 1024 * 1024 * 1024)),
            "56 items, 104 GB available"
        );
        assert_eq!(format_status_bar(1, 0, None), "1 item");
        assert_eq!(
            format_status_bar(56, 3, Some(104 * 1024 * 1024 * 1024)),
            "3 of 56 selected, 104 GB available"
        );
    }
}

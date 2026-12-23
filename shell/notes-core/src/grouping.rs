//! Sorting, civil date conversion, relative date bucketing, and 30-day retention checks.

use shell_core::calendar::Date;

use crate::model::{Note, RECENTLY_DELETED_RETENTION_SECS, SortBy, SortDirection, SortOrder};

/// Visual section headers in the Notes list (matching Apple Notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DateBucket {
    Pinned,
    Today,
    Yesterday,
    Previous7Days,
    Previous30Days,
    Month { year: i32, month: u8 },
    Year { year: i32 },
}

/// Converts a Unix timestamp (seconds) plus UTC offset (seconds) into a civil [`Date`].
/// Uses Howard Hinnant's exact `civil_from_days` algorithm (zero OS or external crate deps).
pub fn civil_date_from_unix(unix_secs: i64, utc_offset_secs: i32) -> Date {
    let local_secs = unix_secs.saturating_add(i64::from(utc_offset_secs));
    let days = local_secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    Date::new(year as i32, m as u8, d as u8)
}

/// Converts a civil [`Date`] to days since Unix epoch (1970-01-01).
fn days_from_civil(date: Date) -> i64 {
    let y = i64::from(date.year) - i64::from(date.month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(date.month);
    let d = i64::from(date.day);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Assigns a timestamp to the Apple Notes relative date bucket relative to `today`.
pub fn date_bucket_for(unix_secs: i64, utc_offset_secs: i32, today: Date) -> DateBucket {
    let date = civil_date_from_unix(unix_secs, utc_offset_secs);
    let diff = days_from_civil(today) - days_from_civil(date);
    if diff <= 0 {
        DateBucket::Today
    } else if diff == 1 {
        DateBucket::Yesterday
    } else if diff <= 7 {
        DateBucket::Previous7Days
    } else if diff <= 30 {
        DateBucket::Previous30Days
    } else if date.year == today.year {
        DateBucket::Month {
            year: date.year,
            month: date.month,
        }
    } else {
        DateBucket::Year { year: date.year }
    }
}

/// Sorts note references according to `order`, keeping pinned notes first unless viewing deleted.
pub fn sort_notes(notes: &mut [&Note], order: SortOrder, pins_first: bool) {
    notes.sort_by(|a, b| {
        if pins_first && a.pinned != b.pinned {
            return b.pinned.cmp(&a.pinned);
        }
        let cmp = match order.by {
            SortBy::DateEdited => a.modified_at.cmp(&b.modified_at),
            SortBy::DateCreated => a.created_at.cmp(&b.created_at),
            SortBy::Title => {
                let ta = shell_core::menu_bar::fold_latin_lower(&a.title);
                let tb = shell_core::menu_bar::fold_latin_lower(&b.title);
                ta.cmp(&tb)
            }
        };
        let ordered = match order.direction {
            SortDirection::Ascending => cmp,
            SortDirection::Descending => cmp.reverse(),
        };
        ordered.then_with(|| a.id.cmp(&b.id))
    });
}

/// Sorts and groups `notes` into `(DateBucket, Vec<&Note>)` sections.
pub fn group_notes<'a>(
    notes: &'a [&'a Note],
    order: SortOrder,
    today: Date,
    utc_offset_secs: i32,
    pins_first: bool,
) -> Vec<(DateBucket, Vec<&'a Note>)> {
    let mut sorted = notes.to_vec();
    sort_notes(&mut sorted, order, pins_first);

    let mut sections: Vec<(DateBucket, Vec<&'a Note>)> = Vec::new();
    for note in sorted {
        let bucket = if pins_first && note.pinned {
            DateBucket::Pinned
        } else if !order.group_by_date || order.by == SortBy::Title {
            // When sorting by title or with date grouping disabled, keep one flat group
            // (pinned still sits in its own top section when enabled).
            if let Some((last_bucket, list)) = sections.last_mut()
                && *last_bucket != DateBucket::Pinned
            {
                list.push(note);
                continue;
            }
            DateBucket::Today
        } else {
            let ts = match order.by {
                SortBy::DateCreated => note.created_at,
                _ => note.modified_at,
            };
            date_bucket_for(ts, utc_offset_secs, today)
        };

        if let Some((last_bucket, list)) = sections.last_mut()
            && *last_bucket == bucket
        {
            list.push(note);
        } else {
            sections.push((bucket, vec![note]));
        }
    }
    sections
}

/// Returns `true` if a deleted note has passed the 30-day retention window.
pub fn is_expired_deleted(note: &Note, now_secs: i64) -> bool {
    note.deleted_at
        .is_some_and(|deleted| now_secs.saturating_sub(deleted) >= RECENTLY_DELETED_RETENTION_SECS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ParagraphKind;

    #[test]
    fn civil_date_matches_known_timestamps() {
        assert_eq!(civil_date_from_unix(0, 0), Date::new(1970, 1, 1));
        // 2026-12-22 03:00:00 UTC -> in UTC-3 it is 2026-12-22 00:00:00
        let ts = 1_797_908_400;
        let utc = civil_date_from_unix(ts, 0);
        let br = civil_date_from_unix(ts, -3 * 3600);
        assert_eq!(utc, br);
        // Crossing midnight backwards into previous day in UTC-3
        let early_utc = ts - 3600;
        assert_eq!(days_from_civil(civil_date_from_unix(early_utc, -3 * 3600)), days_from_civil(utc) - 1);
    }

    #[test]
    fn grouping_puts_pinned_first_and_buckets_dates() {
        let today_ts = 1_797_908_400;
        let today = civil_date_from_unix(today_ts, 0);
        let mut n_pin = Note::new(1, None, ParagraphKind::Title, today_ts - 86_400 * 40);
        n_pin.pinned = true;
        n_pin.title = "Pinned".into();
        let mut n_today = Note::new(2, None, ParagraphKind::Title, today_ts);
        n_today.title = "Today".into();
        let mut n_week = Note::new(3, None, ParagraphKind::Title, today_ts - 86_400 * 5);
        n_week.title = "Week".into();
        let mut n_old = Note::new(4, None, ParagraphKind::Title, today_ts - 86_400 * 400);
        n_old.title = "Old".into();

        let refs = vec![&n_old, &n_week, &n_today, &n_pin];
        let grouped = group_notes(&refs, SortOrder::default(), today, 0, true);
        assert_eq!(grouped[0].0, DateBucket::Pinned);
        assert_eq!(grouped[0].1[0].id, 1);
        assert_eq!(grouped[1].0, DateBucket::Today);
        assert_eq!(grouped[2].0, DateBucket::Previous7Days);
        assert!(matches!(grouped[3].0, DateBucket::Year { .. }));
    }

    #[test]
    fn deleted_note_expires_after_30_days() {
        let mut note = Note::new(1, None, ParagraphKind::Title, 0);
        note.deleted_at = Some(1_000);
        assert!(!is_expired_deleted(&note, 1_000 + RECENTLY_DELETED_RETENTION_SECS - 1));
        assert!(is_expired_deleted(&note, 1_000 + RECENTLY_DELETED_RETENTION_SECS));
    }
}

//! Bounded calculation history (`<= 200` FIFO entries) with pure calendar bucketing and
//! atomic JSON persistence (`%APPDATA%\MakoShell\calculator-history.json`).

use std::path::Path;

use serde::{Deserialize, Serialize};
use shell_core::Language;

use crate::decimal::{CalcDecimal, FormatOptions};
use crate::expr::Token;
use crate::prefs::CalcMode;

pub const HISTORY_FILE: &str = "calculator-history.json";
/// Hard cap keeping persisted & in-memory history under ~32 KiB.
pub const MAX_HISTORY_ENTRIES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: u64,
    pub timestamp_unix_s: i64,
    pub expr_plain: String,
    #[serde(default)]
    pub tokens: Vec<Token>,
    /// Canonical invariant decimal string (e.g. `27399e-1`, `314285714...e-33`) for exact restore.
    pub result_exact: String,
    #[serde(default)]
    pub mode: CalcMode,
}

impl HistoryEntry {
    /// Parses the stored exact value back into a 24-byte `CalcDecimal`.
    pub fn result_decimal(&self) -> CalcDecimal {
        CalcDecimal::parse_ascii(&self.result_exact).unwrap_or(CalcDecimal::ERROR)
    }

    /// Formats the compact sidebar preview: preserves short exact values (e.g. `2.739,9`,
    /// `8.219,7`) and compacts long/scientific values to 4 significant digits (`3,143`, `6,914e23`).
    pub fn compact_result(&self, lang: Language, use_thousands: bool) -> Option<String> {
        let dec = self.result_decimal();
        let full = dec.format(FormatOptions::basic(lang, use_thousands, None))?;
        let digit_count = full.chars().filter(char::is_ascii_digit).count();
        if digit_count <= 5 && !full.contains('e') {
            return Some(full);
        }
        dec.format(FormatOptions::history(lang, use_thousands))
    }

    /// Formats the full result for clipboard copy or restore.
    pub fn full_result(&self, lang: Language, use_thousands: bool) -> Option<String> {
        let opts = match self.mode {
            CalcMode::Scientific => FormatOptions::scientific(lang, use_thousands, None),
            _ => FormatOptions::basic(lang, use_thousands, None),
        };
        self.result_decimal().format(opts)
    }
}

/// Chronological sidebar section header computed without OS clock calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryBucket {
    Today,
    Yesterday,
    Last7Days,
    Last30Days,
    MonthYear { year: i32, month: u8 },
}

/// Converts Unix timestamp (seconds) adjusted by local `utc_offset_secs` to civil `(year, month, day_index)`.
fn local_day_and_ym(unix_s: i64, utc_offset_secs: i32) -> (i64, i32, u8) {
    let local_s = unix_s.saturating_add(i64::from(utc_offset_secs));
    let days = local_s.div_euclid(86_400);
    // Howard Hinnant's civil-from-days algorithm (exact proleptic Gregorian calendar).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (days, year, m as u8)
}

pub fn bucket_for(entry_unix_s: i64, now_unix_s: i64, utc_offset_secs: i32) -> HistoryBucket {
    let (entry_day, year, month) = local_day_and_ym(entry_unix_s, utc_offset_secs);
    let (now_day, _, _) = local_day_and_ym(now_unix_s, utc_offset_secs);
    let diff = now_day - entry_day;
    if diff <= 0 {
        HistoryBucket::Today
    } else if diff == 1 {
        HistoryBucket::Yesterday
    } else if diff < 7 {
        HistoryBucket::Last7Days
    } else if diff < 30 {
        HistoryBucket::Last30Days
    } else {
        HistoryBucket::MonthYear { year, month }
    }
}

/// In-memory bounded history store (newest entry at index 0).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryStore {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    entries: Vec<HistoryEntry>,
}

impl HistoryStore {
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn get(&self, id: u64) -> Option<&HistoryEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    pub fn push(
        &mut self,
        timestamp_unix_s: i64,
        expr_plain: String,
        tokens: Vec<Token>,
        result: CalcDecimal,
        mode: CalcMode,
    ) -> u64 {
        if !result.is_finite() {
            return 0;
        }
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let entry = HistoryEntry {
            id,
            timestamp_unix_s,
            expr_plain,
            tokens,
            result_exact: result.to_exact_string(),
            mode,
        };
        self.entries.insert(0, entry);
        if self.entries.len() > MAX_HISTORY_ENTRIES {
            self.entries.truncate(MAX_HISTORY_ENTRIES);
        }
        id
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Groups entries chronologically (newest bucket first, preserving newest-first order inside each).
    pub fn grouped(
        &self,
        now_unix_s: i64,
        utc_offset_secs: i32,
    ) -> Vec<(HistoryBucket, Vec<&HistoryEntry>)> {
        let mut groups: Vec<(HistoryBucket, Vec<&HistoryEntry>)> = Vec::new();
        for entry in &self.entries {
            let bucket = bucket_for(entry.timestamp_unix_s, now_unix_s, utc_offset_secs);
            if let Some((_, items)) = groups.last_mut().filter(|(b, _)| *b == bucket) {
                items.push(entry);
            } else {
                groups.push((bucket, vec![entry]));
            }
        }
        groups
    }

    /// Exports the history tape as clean plain text (`expr = result`, newest first).
    pub fn export_plain_text(&self, lang: Language, use_thousands: bool) -> String {
        let mut out = String::new();
        for entry in &self.entries {
            if let Some(res) = entry.full_result(lang, use_thousands) {
                out.push_str(&entry.expr_plain);
                out.push_str(" = ");
                out.push_str(&res);
                out.push('\n');
            }
        }
        out
    }

    pub fn load(path: &Path) -> Self {
        let mut store = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default();
        if store.entries.len() > MAX_HISTORY_ENTRIES {
            store.entries.truncate(MAX_HISTORY_ENTRIES);
        }
        let max_existing = store.entries.iter().map(|e| e.id).max().unwrap_or(0);
        if store.next_id <= max_existing {
            store.next_id = max_existing + 1;
        }
        store
    }

    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_200_entry_cap_and_groups_by_date_buckets() {
        let mut store = HistoryStore::default();
        let now = 1_766_700_000i64; // 2025-12-26 UTC
        for i in 0..(MAX_HISTORY_ENTRIES + 25) {
            store.push(
                now - (i as i64) * 10,
                format!("{i}+1"),
                Vec::new(),
                CalcDecimal::from_i64(i as i64 + 1),
                CalcMode::Basic,
            );
        }
        assert_eq!(store.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(store.entries()[0].expr_plain, "224+1");

        let mut dated = HistoryStore::default();
        dated.push(now, "1+1".into(), vec![], CalcDecimal::TWO, CalcMode::Basic);
        dated.push(now - 86_400, "2+2".into(), vec![], CalcDecimal::from_i64(4), CalcMode::Basic);
        dated.push(
            now - 3 * 86_400,
            "3+3".into(),
            vec![],
            CalcDecimal::from_i64(6),
            CalcMode::Basic,
        );
        dated.push(
            now - 14 * 86_400,
            "4+4".into(),
            vec![],
            CalcDecimal::from_i64(8),
            CalcMode::Basic,
        );
        dated.push(
            now - 60 * 86_400,
            "5+5".into(),
            vec![],
            CalcDecimal::from_i64(10),
            CalcMode::Basic,
        );
        let groups = dated.grouped(now, 0);
        assert_eq!(groups.len(), 5);
        assert_eq!(groups[0].0, HistoryBucket::MonthYear { year: 2025, month: 10 });
        assert_eq!(groups[4].0, HistoryBucket::Today);
    }

    #[test]
    fn compact_history_formatting_matches_reference_screenshot() {
        let mut store = HistoryStore::default();
        let div = CalcDecimal::from_i64(22) / CalcDecimal::from_i64(7);
        let id = store.push(1000, "22÷7".into(), vec![], div, CalcMode::Basic);
        let entry = store.get(id).unwrap();
        assert_eq!(entry.compact_result(Language::PtBr, true).as_deref(), Some("3,143"));
        assert_eq!(entry.full_result(Language::PtBr, true).as_deref(), Some("3,14285714"));
        let exact = CalcDecimal::parse_ascii("8219.7").unwrap();
        let id2 = store.push(1001, "2.739,9×3".into(), vec![], exact, CalcMode::Basic);
        assert_eq!(
            store.get(id2).unwrap().compact_result(Language::PtBr, true).as_deref(),
            Some("8.219,7")
        );
    }
}

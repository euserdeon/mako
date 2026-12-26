#![allow(dead_code)] // Consumed by calculator/mod.rs in Commit 5.4.
//! Offline-first currency exchange-rate cache and on-demand ephemeral WinHTTP fetcher.
//!
//! Zero background threads and zero network activity outside the *Currency* category:
//! - Cached atomically in `%APPDATA%\MakoShell\calculator-rates.json` (TTL `6 h`).
//! - Only when the user opens *Currency* with a stale/missing cache (or clicks *Refresh*),
//!   a single short-lived thread calls [`crate::web::get`], atomically writes the JSON,
//!   wakes the UI thread, and exits immediately.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use calc_core::RATES_STALE_SECS;

use super::layered_host::CalcWakeHandle;

pub(crate) const RATES_FILE: &str = "calculator-rates.json";
const RATES_HOST: &str = "api.frankfurter.app";
const RATES_PATH: &str = "/latest?from=USD";

/// Validated currency rate snapshot storing `USD per 1 unit` for each ISO code.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CachedRates {
    pub(crate) updated_unix_s: i64,
    pub(crate) date: Option<String>,
    pub(crate) rates_usd_per_unit: Vec<(String, f64)>,
}

impl CachedRates {
    pub(crate) fn is_stale(&self, now_unix_s: i64) -> bool {
        now_unix_s.saturating_sub(self.updated_unix_s) >= RATES_STALE_SECS
    }

    pub(crate) fn to_json(&self) -> Option<String> {
        let mut map = serde_json::Map::new();
        for (code, rate) in &self.rates_usd_per_unit {
            if rate.is_finite() && *rate > 0.0 {
                map.insert(code.clone(), serde_json::Value::from(*rate));
            }
        }
        let mut root = serde_json::Map::new();
        root.insert(
            "updated_unix_s".to_string(),
            serde_json::Value::from(self.updated_unix_s),
        );
        if let Some(d) = &self.date {
            root.insert("date".to_string(), serde_json::Value::from(d.clone()));
        }
        root.insert(
            "rates_usd_per_unit".to_string(),
            serde_json::Value::Object(map),
        );
        serde_json::to_string(&serde_json::Value::Object(root)).ok()
    }

    pub(crate) fn from_json(raw: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(raw).ok()?;
        let updated_unix_s = v.get("updated_unix_s")?.as_i64()?;
        let date = v.get("date").and_then(|d| d.as_str()).map(str::to_string);
        let obj = v.get("rates_usd_per_unit")?.as_object()?;
        let mut rates = Vec::with_capacity(obj.len());
        for (code, num) in obj {
            if let Some(r) = num.as_f64()
                && r.is_finite()
                && r > 0.0
                && code.len() == 3
            {
                rates.push((code.to_ascii_uppercase(), r));
            }
        }
        if rates.is_empty() {
            return None;
        }
        Some(Self {
            updated_unix_s,
            date,
            rates_usd_per_unit: rates,
        })
    }
}

/// Parses a Frankfurter/ECB JSON response (`units per 1 base`) into `USD per 1 unit`.
pub(crate) fn parse_frankfurter_rates(body: &str, now_unix_s: i64) -> Option<CachedRates> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let base = v
        .get("base")
        .and_then(|b| b.as_str())
        .unwrap_or("USD")
        .to_ascii_uppercase();
    let date = v.get("date").and_then(|d| d.as_str()).map(str::to_string);
    let obj = v.get("rates")?.as_object()?;

    let mut per_base: BTreeMap<String, f64> = BTreeMap::new();
    per_base.insert(base.clone(), 1.0);
    for (code, num) in obj {
        if let Some(r) = num.as_f64()
            && r.is_finite()
            && r > 0.0
            && code.len() == 3
        {
            per_base.insert(code.to_ascii_uppercase(), r);
        }
    }
    let usd_per_base = *per_base.get("USD")?;
    if !usd_per_base.is_finite() || usd_per_base <= 0.0 {
        return None;
    }

    let mut rates_usd_per_unit = Vec::with_capacity(per_base.len());
    for (code, units_per_base) in per_base {
        let usd_per_unit = usd_per_base / units_per_base;
        if usd_per_unit.is_finite() && usd_per_unit > 0.0 {
            rates_usd_per_unit.push((code, usd_per_unit));
        }
    }
    (!rates_usd_per_unit.is_empty()).then_some(CachedRates {
        updated_unix_s: now_unix_s,
        date,
        rates_usd_per_unit,
    })
}

/// Loads cached rates from disk without any network call.
pub(crate) fn load_rates_cache(path: &Path) -> Option<CachedRates> {
    let raw = std::fs::read_to_string(path).ok()?;
    CachedRates::from_json(&raw)
}

/// Writes cached rates atomically (`.tmp` + `rename`).
pub(crate) fn save_rates_cache(path: &Path, cached: &CachedRates) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = cached
        .to_json()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "encode rates"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

fn unix_now_s() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Spawns one short-lived thread that refreshes rates over HTTPS via WinHTTP and immediately exits.
pub(crate) fn spawn_refresh_thread(
    cache_path: PathBuf,
    tx: Sender<CachedRates>,
    wake: CalcWakeHandle,
) {
    let _ = std::thread::Builder::new()
        .name("mako-calc-rates".to_string())
        .spawn(move || {
            let crate::web::Answer::Text(body) = crate::web::get(RATES_HOST, RATES_PATH) else {
                return;
            };
            if let Some(cached) = parse_frankfurter_rates(&body, unix_now_s()) {
                let _ = save_rates_cache(&cache_path, &cached);
                let _ = tx.send(cached);
                wake.wake();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frankfurter_usd_and_eur_base_payloads_and_rejects_bad_data() {
        let usd_json = r#"{"amount":1.0,"base":"USD","date":"2026-12-26","rates":{"BRL":5.75,"EUR":0.92,"ZERO":0.0,"NEG":-2.0}}"#;
        let parsed = parse_frankfurter_rates(usd_json, 10_000).expect("valid USD payload");
        assert_eq!(parsed.date.as_deref(), Some("2026-12-26"));
        assert!(!parsed.is_stale(10_000 + 3600));
        assert!(parsed.is_stale(10_000 + RATES_STALE_SECS));

        let get = |code: &str| {
            parsed
                .rates_usd_per_unit
                .iter()
                .find(|(c, _)| c == code)
                .map(|(_, r)| *r)
        };
        assert!((get("USD").unwrap() - 1.0).abs() < 1e-12);
        assert!((get("BRL").unwrap() - (1.0 / 5.75)).abs() < 1e-9);
        assert!((get("EUR").unwrap() - (1.0 / 0.92)).abs() < 1e-9);
        assert!(get("ZERO").is_none());
        assert!(get("NEG").is_none());

        // EUR-base normalization (`1 EUR = 1.08 USD, 6.21 BRL` -> `1 BRL = 1.08/6.21 USD`).
        let eur_json = r#"{"base":"EUR","date":"2026-12-26","rates":{"USD":1.08,"BRL":6.21}}"#;
        let eur = parse_frankfurter_rates(eur_json, 20_000).expect("valid EUR payload");
        let brl = eur
            .rates_usd_per_unit
            .iter()
            .find(|(c, _)| c == "BRL")
            .unwrap()
            .1;
        assert!((brl - (1.08 / 6.21)).abs() < 1e-9);

        // Malformed or empty payloads return None.
        assert!(parse_frankfurter_rates("{", 1).is_none());
        assert!(parse_frankfurter_rates(r#"{"base":"EUR","rates":{"BRL":6.0}}"#, 1).is_none());
        assert!(CachedRates::from_json(r#"{"updated_unix_s":1,"rates_usd_per_unit":{}}"#).is_none());
    }

    #[test]
    fn cache_round_trips_atomically_on_disk() {
        let dir = std::env::temp_dir().join(format!("mako-calc-rates-test-{}", std::process::id()));
        let path = dir.join(RATES_FILE);
        let sample = CachedRates {
            updated_unix_s: 123_456,
            date: Some("2026-12-26".to_string()),
            rates_usd_per_unit: vec![("BRL".to_string(), 0.175), ("USD".to_string(), 1.0)],
        };
        save_rates_cache(&path, &sample).expect("save cache");
        let loaded = load_rates_cache(&path).expect("load cache");
        assert_eq!(loaded, sample);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

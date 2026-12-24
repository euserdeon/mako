//! The weather of a city, from Open-Meteo: what is asked of it and how its answers are read. No
//! account and no key; it is told the city's name when one is looked for, and after that only its
//! place, to a tenth of a degree (some ten kilometres).

use serde_json::Value;

use crate::i18n::Language;

pub const FORECAST_HOST: &str = "api.open-meteo.com";
pub const CITIES_HOST: &str = "geocoding-api.open-meteo.com";
/// The hours after this one that are kept.
pub const HOURS: usize = 12;

/// How the sky is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Sky {
    #[default]
    Clear,
    ClearNight,
    Partly,
    PartlyNight,
    Cloudy,
    Fog,
    Drizzle,
    Rain,
    Snow,
    Storm,
}

impl Sky {
    pub const ALL: [Self; 10] = [
        Self::Clear,
        Self::ClearNight,
        Self::Partly,
        Self::PartlyNight,
        Self::Cloudy,
        Self::Fog,
        Self::Drizzle,
        Self::Rain,
        Self::Snow,
        Self::Storm,
    ];

    /// The World Meteorological Organization's code for it.
    pub const fn of_code(code: u64, day: bool) -> Self {
        match (code, day) {
            (0 | 1, true) => Self::Clear,
            (0 | 1, false) => Self::ClearNight,
            (2, true) => Self::Partly,
            (2, false) => Self::PartlyNight,
            (45 | 48, _) => Self::Fog,
            (51..=57, _) => Self::Drizzle,
            (61..=67 | 80..=82, _) => Self::Rain,
            (71..=77 | 85 | 86, _) => Self::Snow,
            (95..=99, _) => Self::Storm,
            _ => Self::Cloudy,
        }
    }
}

/// An hour to come, in the city's own time.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hour {
    pub hour: u8,
    pub sky: Sky,
    /// In degrees Celsius.
    pub warm: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Forecast {
    pub sky: Sky,
    pub warm: f32,
    /// The day's warmest and coldest.
    pub most: f32,
    pub least: f32,
    pub hours: Vec<Hour>,
}

/// A city found by its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    /// What tells it from others of the name: its region and country.
    pub detail: String,
    /// In tenths of a degree.
    pub place: (i32, i32),
}

pub fn forecast_path((latitude, longitude): (i32, i32)) -> String {
    let degrees = |tenths: i32| format!("{:.1}", f64::from(tenths) / 10.0);
    format!(
        "/v1/forecast?latitude={}&longitude={}&current=temperature_2m,weather_code,is_day&hourly=temperature_2m,weather_code,is_day&daily=temperature_2m_max,temperature_2m_min&forecast_days=2&timezone=auto",
        degrees(latitude),
        degrees(longitude)
    )
}

/// `name` is to be ready for an address.
pub fn cities_path(name: &str, lang: Language) -> String {
    let lang = match lang {
        Language::PtBr => "pt",
        Language::EnUs => "en",
        Language::DeDe => "de",
        Language::EsEs => "es",
        Language::FrFr => "fr",
        Language::ItIt => "it",
    };
    format!("/v1/search?name={name}&count=6&format=json&language={lang}")
}

pub fn read_forecast(raw: &[u8]) -> Option<Forecast> {
    let v: Value = serde_json::from_slice(raw).ok()?;
    let number = |at: &str| v.pointer(at).and_then(Value::as_f64).map(|n| n as f32);
    let now = v.pointer("/current/time")?.as_str()?;
    let times = v.pointer("/hourly/time")?.as_array()?;
    // The hours are written as `2026-12-22T09:00`, which are in order as words are.
    let first = times.iter().position(|t| t.as_str().is_some_and(|t| t > now)).unwrap_or(times.len());
    let hours = (first..times.len())
        .take(HOURS)
        .filter_map(|n| {
            Some(Hour {
                hour: times[n].as_str()?.get(11..13)?.parse().ok()?,
                sky: Sky::of_code(v.pointer(&format!("/hourly/weather_code/{n}"))?.as_u64()?, number(&format!("/hourly/is_day/{n}"))? > 0.0),
                warm: number(&format!("/hourly/temperature_2m/{n}"))?,
            })
        })
        .collect();
    Some(Forecast {
        sky: Sky::of_code(v.pointer("/current/weather_code")?.as_u64()?, number("/current/is_day")? > 0.0),
        warm: number("/current/temperature_2m")?,
        most: number("/daily/temperature_2m_max/0")?,
        least: number("/daily/temperature_2m_min/0")?,
        hours,
    })
}

pub fn read_cities(raw: &[u8]) -> Vec<Found> {
    let v: Value = serde_json::from_slice(raw).unwrap_or_default();
    let text = |item: &Value, key: &str| item.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let tenths = |item: &Value, key: &str| item.get(key).and_then(Value::as_f64).map(|d| (d * 10.0).round() as i32);
    v.get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let parts = [text(item, "admin1"), text(item, "country")];
            Some(Found {
                name: text(item, "name"),
                detail: parts.into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(", "),
                place: (tenths(item, "latitude")?, tenths(item, "longitude")?),
            })
        })
        .filter(|f| !f.name.is_empty())
        .collect()
}

/// Degrees Celsius as they are said, whole.
pub fn degrees(celsius: f32, fahrenheit: bool) -> String {
    let warm = if fahrenheit { celsius * 1.8 + 32.0 } else { celsius };
    // Never "-0°".
    format!("{}\u{00B0}", warm.round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forecast_is_read_from_the_hour_after_this_one() {
        let raw = r#"{"current":{"time":"2026-12-22T22:45","temperature_2m":24.6,"weather_code":2,"is_day":0},
            "hourly":{"time":["2026-12-22T22:00","2026-12-22T23:00","2026-12-23T00:00"],"temperature_2m":[25.0,23.4,-0.3],
            "weather_code":[2,61,95],"is_day":[0,0,0]},
            "daily":{"temperature_2m_max":[31.2,30.0],"temperature_2m_min":[19.8,19.0]}}"#;
        let forecast = read_forecast(raw.as_bytes()).expect("read");
        assert_eq!((forecast.sky, forecast.most, forecast.least), (Sky::PartlyNight, 31.2, 19.8));
        assert_eq!(forecast.hours.iter().map(|h| (h.hour, h.sky)).collect::<Vec<_>>(), [(23, Sky::Rain), (0, Sky::Storm)]);
        assert_eq!((degrees(forecast.warm, false), degrees(forecast.warm, true), degrees(-0.3, false)), ("25°".into(), "76°".into(), "0°".into()));
        assert_eq!(read_forecast(b"{}"), None);
        assert_eq!(read_forecast(b"<html>"), None);
    }

    #[test]
    fn only_a_place_to_a_tenth_of_a_degree_is_told() {
        let raw = r#"{"results":[{"name":"Santos","latitude":-23.96083,"longitude":-46.33361,"country":"Brasil","admin1":"São Paulo"},{"name":"X"}]}"#;
        let found = read_cities(raw.as_bytes());
        assert_eq!(found, [Found { name: "Santos".into(), detail: "São Paulo, Brasil".into(), place: (-240, -463) }]);
        assert!(forecast_path(found[0].place).starts_with("/v1/forecast?latitude=-24.0&longitude=-46.3&"));
        assert!(read_cities(b"{}").is_empty());
    }
}

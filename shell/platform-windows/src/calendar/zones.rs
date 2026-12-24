//! Time zones by their Windows key name: how far a zone's clock is from UTC at an instant,
//! daylight saving included. The zones are read once and kept.

use std::collections::HashMap;
use std::sync::LazyLock;

use shell_core::calendar::Date;
use windows::Win32::Foundation::SYSTEMTIME;
use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, SystemTimeToTzSpecificLocalTime,
    SystemTimeToTzSpecificLocalTimeEx,
};

/// Minutes east of UTC of a zone (`None`: the local one) at `utc_ms`, milliseconds since the
/// Unix epoch; `None` for a zone this system does not know.
pub(super) type ZoneOffset = fn(Option<&str>, u64) -> Option<i32>;

const MINUTE_MS: u64 = 60_000;

static ZONES: LazyLock<HashMap<String, DYNAMIC_TIME_ZONE_INFORMATION>> = LazyLock::new(load_zones);

/// Reads the zones on a thread of its own, which takes some tens of milliseconds: before a window
/// that shows other cities' time is drawn.
pub(super) fn read_ahead() {
    let _ = std::thread::Builder::new().name("time-zones".into()).spawn(|| LazyLock::force(&ZONES).len());
}

/// Every zone the system has, by key name.
fn load_zones() -> HashMap<String, DYNAMIC_TIME_ZONE_INFORMATION> {
    let mut zones = HashMap::new();
    for index in 0.. {
        let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
        // SAFETY: `info` is a valid out pointer for the duration of the call.
        if unsafe { EnumDynamicTimeZoneInformation(index, &mut info) } != 0 {
            break;
        }
        let name = &info.TimeZoneKeyName;
        let len = name
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(name.len());
        zones.insert(String::from_utf16_lossy(&name[..len]), info);
    }
    zones
}

fn system_time(utc_ms: u64) -> SYSTEMTIME {
    let minutes = (utc_ms / MINUTE_MS) as i64;
    let date = Date::from_days(minutes.div_euclid(1440));
    let minute = minutes.rem_euclid(1440);
    SYSTEMTIME {
        wYear: date.year as u16,
        wMonth: u16::from(date.month),
        wDayOfWeek: u16::from(date.weekday().index()),
        wDay: u16::from(date.day),
        wHour: (minute / 60) as u16,
        wMinute: (minute % 60) as u16,
        wSecond: 0,
        wMilliseconds: 0,
    }
}

fn minutes_of(time: &SYSTEMTIME) -> i64 {
    let date = Date::new(i32::from(time.wYear), time.wMonth as u8, time.wDay as u8);
    date.to_days() * 1440 + i64::from(time.wHour) * 60 + i64::from(time.wMinute)
}

/// The Windows zones: see [`ZoneOffset`].
pub(super) fn zone_offset(zone: Option<&str>, utc_ms: u64) -> Option<i32> {
    let utc = system_time(utc_ms);
    let mut local = SYSTEMTIME::default();
    match zone {
        // SAFETY: both pointers are valid for the duration of the call.
        None => unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.ok()?,
        Some(key) => {
            let info = ZONES.get(key)?;
            // SAFETY: `info`, `utc` and `local` are valid for the duration of the call.
            unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(info), &utc, &mut local) }.ok()?
        }
    }
    Some((minutes_of(&local) - minutes_of(&utc)) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_are_found_by_key_and_follow_their_own_daylight_saving() {
        // 15 January and 15 July 2026, noon UTC.
        let january = (Date::new(2026, 1, 15).to_days() as u64 * 1440 + 720) * MINUTE_MS;
        let july = (Date::new(2026, 7, 15).to_days() as u64 * 1440 + 720) * MINUTE_MS;
        assert_eq!(zone_offset(Some("UTC"), july), Some(0));
        assert_eq!(zone_offset(Some("Tokyo Standard Time"), january), Some(540));
        assert_eq!(zone_offset(Some("India Standard Time"), july), Some(330));
        // London is on summer time in July, New York too; Brasília has none.
        assert_eq!(zone_offset(Some("GMT Standard Time"), january), Some(0));
        assert_eq!(zone_offset(Some("GMT Standard Time"), july), Some(60));
        assert_eq!(zone_offset(Some("Eastern Standard Time"), july), Some(-240));
        assert_eq!(
            zone_offset(Some("E. South America Standard Time"), july),
            Some(-180)
        );
        assert_eq!(zone_offset(Some("Nowhere Standard Time"), july), None);
        let local = zone_offset(None, july).unwrap();
        assert!((-12 * 60..=14 * 60).contains(&local));
    }

    #[test]
    fn every_city_of_the_world_clock_has_a_zone_on_this_system() {
        for city in shell_core::calendar::cities::CITIES {
            assert!(
                zone_offset(Some(city.zone), 1_800_000_000_000).is_some(),
                "{} ({})",
                city.name_en,
                city.zone
            );
        }
    }
}

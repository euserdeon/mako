//! Resilient Launch Library 2 (v2.3.0 / v2.2.0) JSON parser.
//!
//! Uses tolerant `serde_json::Value` extraction so optional, null, or evolving API fields
//! never break parsing of the rest of a launch record.

use serde_json::Value;

use crate::model::{
    AgencyInfo, InfoLink, Launch, LaunchStatus, LaunchStatusKind, LaunchUpdate, LauncherStage,
    MissionInfo, PadInfo, ProgramInfo, RocketConfig, RocketInfo, SpacecraftStage, TimelineEvent,
    VideoLink,
};
use crate::time::parse_iso8601_utc_ms;

/// One page returned by `GET /2.3.0/launches/upcoming/?mode=detailed&limit=100`.
#[derive(Debug, Clone, Default)]
pub struct Ll2Page {
    pub count: usize,
    pub next: Option<String>,
    pub launches: Vec<Launch>,
}

/// Parses a Launch Library 2 paginated launches response JSON string.
pub fn parse_ll2_page(json: &str) -> Result<Ll2Page, serde_json::Error> {
    let root: Value = serde_json::from_str(json)?;
    let count = root
        .get("count")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let next = root
        .get("next")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let results = root
        .get("results")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().map(parse_launch).collect())
        .unwrap_or_default();
    Ok(Ll2Page {
        count,
        next,
        launches: results,
    })
}

fn s(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn opt_u32(v: &Value, key: &str) -> Option<u32> {
    v.get(key).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok())
}

fn opt_i32(v: &Value, key: &str) -> Option<i32> {
    v.get(key).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok())
}

fn opt_f64(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(|val| {
        val.as_f64()
            .or_else(|| val.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
    })
}

fn opt_bool(v: &Value, key: &str) -> Option<bool> {
    v.get(key).and_then(Value::as_bool)
}

fn nested_str(v: &Value, k1: &str, k2: &str) -> String {
    v.get(k1).map(|sub| s(sub, k2)).unwrap_or_default()
}

fn parse_image_urls(v: Option<&Value>) -> (String, String, String) {
    let Some(img) = v else {
        return (String::new(), String::new(), String::new());
    };
    if let Some(direct) = img.as_str() {
        return (direct.trim().to_string(), String::new(), String::new());
    }
    (s(img, "image_url"), s(img, "thumbnail_url"), s(img, "credit"))
}

fn parse_agency(v: &Value) -> AgencyInfo {
    let agency_type = v
        .get("type")
        .and_then(|t| t.as_str().or_else(|| t.get("name").and_then(Value::as_str)))
        .unwrap_or("")
        .to_string();

    let mut countries = Vec::new();
    let mut country_codes = Vec::new();
    if let Some(arr) = v.get("country").and_then(Value::as_array) {
        for c in arr {
            let name = s(c, "name");
            let code = s(c, "alpha_2_code");
            if !name.is_empty() {
                countries.push(name);
            }
            if !code.is_empty() {
                country_codes.push(code);
            }
        }
    } else if let Some(code) = v.get("country_code").and_then(Value::as_str)
        && !code.is_empty()
    {
        country_codes.push(code.to_string());
    }

    let (logo_url, _, _) = parse_image_urls(v.get("logo"));

    AgencyInfo {
        id: opt_u32(v, "id").unwrap_or(0),
        name: s(v, "name"),
        abbrev: s(v, "abbrev"),
        agency_type,
        countries,
        country_codes,
        administrator: s(v, "administrator"),
        founding_year: opt_i32(v, "founding_year").or_else(|| {
            v.get("founding_year")
                .and_then(Value::as_str)
                .and_then(|s| s.trim().parse::<i32>().ok())
        }),
        description: s(v, "description"),
        launchers: s(v, "launchers"),
        spacecraft: s(v, "spacecraft"),
        total_launch_count: opt_u32(v, "total_launch_count"),
        successful_launches: opt_u32(v, "successful_launches"),
        failed_launches: opt_u32(v, "failed_launches"),
        pending_launches: opt_u32(v, "pending_launches"),
        consecutive_successful_launches: opt_u32(v, "consecutive_successful_launches"),
        successful_landings: opt_u32(v, "successful_landings"),
        failed_landings: opt_u32(v, "failed_landings"),
        wiki_url: s(v, "wiki_url"),
        info_url: s(v, "info_url"),
        logo_url,
    }
}

fn parse_rocket(v: &Value) -> RocketInfo {
    let cfg = v.get("configuration").unwrap_or(&Value::Null);
    let family = {
        let direct = s(cfg, "family");
        if !direct.is_empty() {
            direct
        } else {
            cfg.get("families")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .map(|f| s(f, "name"))
                .unwrap_or_default()
        }
    };
    let launch_cost = cfg
        .get("launch_cost")
        .map(|val| {
            if let Some(text) = val.as_str() {
                text.trim().to_string()
            } else if let Some(num) = val.as_u64() {
                format!("${num}")
            } else {
                String::new()
            }
        })
        .unwrap_or_default();

    let configuration = RocketConfig {
        id: opt_u32(cfg, "id").unwrap_or(0),
        name: s(cfg, "name"),
        full_name: s(cfg, "full_name"),
        family,
        variant: s(cfg, "variant"),
        active: opt_bool(cfg, "active").unwrap_or(false),
        reusable: opt_bool(cfg, "reusable").unwrap_or(false),
        description: s(cfg, "description"),
        maiden_flight: s(cfg, "maiden_flight"),
        manufacturer_name: nested_str(cfg, "manufacturer", "name"),
        total_launch_count: opt_u32(cfg, "total_launch_count"),
        successful_launches: opt_u32(cfg, "successful_launches"),
        failed_launches: opt_u32(cfg, "failed_launches"),
        consecutive_successful_launches: opt_u32(cfg, "consecutive_successful_launches"),
        pending_launches: opt_u32(cfg, "pending_launches"),
        attempted_landings: opt_u32(cfg, "attempted_landings"),
        successful_landings: opt_u32(cfg, "successful_landings"),
        failed_landings: opt_u32(cfg, "failed_landings"),
        length_m: opt_f64(cfg, "length"),
        diameter_m: opt_f64(cfg, "diameter"),
        launch_mass_t: opt_f64(cfg, "launch_mass"),
        leo_capacity_kg: opt_f64(cfg, "leo_capacity"),
        gto_capacity_kg: opt_f64(cfg, "gto_capacity"),
        to_thrust_kn: opt_f64(cfg, "to_thrust"),
        apogee_km: opt_f64(cfg, "apogee"),
        min_stage: opt_u32(cfg, "min_stage"),
        max_stage: opt_u32(cfg, "max_stage"),
        launch_cost,
        wiki_url: s(cfg, "wiki_url"),
        info_url: s(cfg, "info_url"),
    };

    let launcher_stages = v
        .get("launcher_stage")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|st| {
                    let launcher = st.get("launcher").unwrap_or(&Value::Null);
                    let landing = st.get("landing").unwrap_or(&Value::Null);
                    let landing_loc = landing
                        .get("landing_location")
                        .or_else(|| landing.get("location"))
                        .unwrap_or(&Value::Null);
                    let landing_type = landing
                        .get("landing_type")
                        .or_else(|| landing.get("type"))
                        .unwrap_or(&Value::Null);
                    let status = launcher
                        .get("status")
                        .and_then(|sv| {
                            sv.as_str()
                                .or_else(|| sv.get("name").and_then(Value::as_str))
                        })
                        .unwrap_or("")
                        .to_string();
                    LauncherStage {
                        stage_type: s(st, "type"),
                        reused: opt_bool(st, "reused"),
                        launcher_flight_number: opt_u32(st, "launcher_flight_number"),
                        serial_number: s(launcher, "serial_number"),
                        status,
                        details: s(launcher, "details"),
                        landing_attempt: opt_bool(landing, "attempt"),
                        landing_success: opt_bool(landing, "success"),
                        landing_description: s(landing, "description"),
                        landing_location: s(landing_loc, "name"),
                        landing_type: s(landing_type, "name"),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let spacecraft_stage = v
        .get("spacecraft_stage")
        .and_then(|val| {
            if val.is_null() {
                None
            } else if let Some(arr) = val.as_array() {
                arr.first()
            } else {
                Some(val)
            }
        })
        .map(|sc| {
            let craft = sc.get("spacecraft").unwrap_or(&Value::Null);
            let cfg = craft.get("spacecraft_config").unwrap_or(&Value::Null);
            let status = craft
                .get("status")
                .and_then(|sv| {
                    sv.as_str()
                        .or_else(|| sv.get("name").and_then(Value::as_str))
                })
                .unwrap_or("")
                .to_string();
            let crew_count = sc
                .get("launch_crew")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            SpacecraftStage {
                destination: s(sc, "destination"),
                spacecraft_name: s(craft, "name"),
                spacecraft_serial: s(craft, "serial_number"),
                spacecraft_status: status,
                spacecraft_type: nested_str(cfg, "type", "name"),
                crew_count,
            }
        });

    RocketInfo {
        configuration,
        launcher_stages,
        spacecraft_stage,
    }
}

fn parse_mission(v: &Value) -> Option<MissionInfo> {
    if v.is_null() {
        return None;
    }
    let agencies = v
        .get("agencies")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|a| s(a, "name"))
                .filter(|n| !n.is_empty())
                .collect()
        })
        .unwrap_or_default();
    Some(MissionInfo {
        name: s(v, "name"),
        mission_type: s(v, "type"),
        description: s(v, "description"),
        orbit_name: nested_str(v, "orbit", "name"),
        orbit_abbrev: nested_str(v, "orbit", "abbrev"),
        agencies,
    })
}

fn parse_pad(v: &Value) -> PadInfo {
    let loc = v.get("location").unwrap_or(&Value::Null);
    let country = v
        .get("country")
        .filter(|c| !c.is_null())
        .or_else(|| loc.get("country"))
        .unwrap_or(&Value::Null);
    let country_name = s(country, "name");
    let country_code = {
        let c = s(country, "alpha_2_code");
        if !c.is_empty() {
            c
        } else {
            s(v, "country_code")
        }
    };
    PadInfo {
        name: s(v, "name"),
        location_name: s(loc, "name"),
        country_name,
        country_code,
        latitude: opt_f64(v, "latitude").or_else(|| opt_f64(loc, "latitude")),
        longitude: opt_f64(v, "longitude").or_else(|| opt_f64(loc, "longitude")),
        timezone_name: s(loc, "timezone_name"),
        total_launch_count: opt_u32(v, "total_launch_count"),
        orbital_launch_attempt_count: opt_u32(v, "orbital_launch_attempt_count"),
        location_total_launches: opt_u32(loc, "total_launch_count"),
        map_url: s(v, "map_url"),
        wiki_url: s(v, "wiki_url"),
    }
}

fn parse_launch(v: &Value) -> Launch {
    let status_val = v.get("status").unwrap_or(&Value::Null);
    let status_id = opt_u32(status_val, "id").unwrap_or(0);
    let status = LaunchStatus {
        id: status_id,
        name: s(status_val, "name"),
        abbrev: s(status_val, "abbrev"),
        description: s(status_val, "description"),
        kind: LaunchStatusKind::from_ll2_id(status_id),
    };

    let net_iso = s(v, "net");
    let window_start_iso = s(v, "window_start");
    let window_end_iso = s(v, "window_end");
    let net_unix_ms = parse_iso8601_utc_ms(&net_iso);
    let window_start_unix_ms = parse_iso8601_utc_ms(&window_start_iso);
    let window_end_unix_ms = parse_iso8601_utc_ms(&window_end_iso);

    let (image_url, thumbnail_url, image_credit) = parse_image_urls(v.get("image"));

    let vid_urls = v
        .get("vid_urls")
        .or_else(|| v.get("vidURLs"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|item| VideoLink {
                    title: s(item, "title"),
                    publisher: s(item, "publisher"),
                    source: s(item, "source"),
                    url: s(item, "url"),
                    link_type: nested_str(item, "type", "name"),
                    live: opt_bool(item, "live").unwrap_or(false),
                    priority: opt_i32(item, "priority").unwrap_or(10),
                })
                .filter(|link| !link.url.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let info_urls = v
        .get("info_urls")
        .or_else(|| v.get("infoURLs"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|item| InfoLink {
                    title: s(item, "title"),
                    source: s(item, "source"),
                    url: s(item, "url"),
                    link_type: nested_str(item, "type", "name"),
                    priority: opt_i32(item, "priority").unwrap_or(10),
                })
                .filter(|link| !link.url.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let updates = v
        .get("updates")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|u| LaunchUpdate {
                    comment: s(u, "comment"),
                    created_by: s(u, "created_by"),
                    created_on: s(u, "created_on"),
                    info_url: s(u, "info_url"),
                })
                .filter(|u| !u.comment.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let timeline = v
        .get("timeline")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|ev| TimelineEvent {
                    relative_time: s(ev, "relative_time"),
                    event_type: nested_str(ev, "type", "abbrev"),
                    description: nested_str(ev, "type", "description"),
                })
                .collect()
        })
        .unwrap_or_default();

    let programs = v
        .get("program")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|p| ProgramInfo {
                    name: s(p, "name"),
                    description: s(p, "description"),
                    info_url: s(p, "info_url"),
                    wiki_url: s(p, "wiki_url"),
                })
                .filter(|p| !p.name.is_empty())
                .collect()
        })
        .unwrap_or_default();

    Launch {
        id: s(v, "id"),
        slug: s(v, "slug"),
        name: s(v, "name"),
        status,
        net_iso,
        net_unix_ms,
        net_precision_name: nested_str(v, "net_precision", "name"),
        net_precision_abbrev: nested_str(v, "net_precision", "abbrev"),
        net_precision_description: nested_str(v, "net_precision", "description"),
        window_start_iso,
        window_start_unix_ms,
        window_end_iso,
        window_end_unix_ms,
        last_updated_iso: s(v, "last_updated"),
        probability: opt_i32(v, "probability"),
        weather_concerns: s(v, "weather_concerns"),
        holdreason: s(v, "holdreason"),
        failreason: s(v, "failreason"),
        hashtag: s(v, "hashtag"),
        webcast_live: opt_bool(v, "webcast_live").unwrap_or(false),
        image_url,
        thumbnail_url,
        image_credit,
        pad_turnaround: s(v, "pad_turnaround"),
        orbital_launch_attempt_count: opt_u32(v, "orbital_launch_attempt_count"),
        location_launch_attempt_count: opt_u32(v, "location_launch_attempt_count"),
        pad_launch_attempt_count: opt_u32(v, "pad_launch_attempt_count"),
        agency_launch_attempt_count: opt_u32(v, "agency_launch_attempt_count"),
        orbital_launch_attempt_count_year: opt_u32(v, "orbital_launch_attempt_count_year"),
        location_launch_attempt_count_year: opt_u32(v, "location_launch_attempt_count_year"),
        pad_launch_attempt_count_year: opt_u32(v, "pad_launch_attempt_count_year"),
        agency_launch_attempt_count_year: opt_u32(v, "agency_launch_attempt_count_year"),
        provider: parse_agency(v.get("launch_service_provider").unwrap_or(&Value::Null)),
        rocket: parse_rocket(v.get("rocket").unwrap_or(&Value::Null)),
        mission: parse_mission(v.get("mission").unwrap_or(&Value::Null)),
        pad: parse_pad(v.get("pad").unwrap_or(&Value::Null)),
        vid_urls,
        info_urls,
        updates,
        timeline,
        programs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ll2_detailed_sample() {
        let json = r#"{
            "count": 471,
            "next": "https://ll.thespacedevs.com/2.3.0/launches/upcoming/?limit=100&mode=detailed&offset=100",
            "results": [{
                "id": "abc-123",
                "slug": "falcon-9-starlink-1",
                "name": "Falcon 9 Block 5 | Starlink Group 12-1",
                "status": { "id": 1, "name": "Go for Launch", "abbrev": "Go", "description": "Current T-0 confirmed." },
                "net": "2026-12-20T15:30:00Z",
                "window_start": "2026-12-20T15:30:00Z",
                "window_end": "2026-12-20T19:30:00Z",
                "probability": 85,
                "webcast_live": false,
                "image": { "image_url": "https://example.com/full.jpg", "thumbnail_url": "https://example.com/thumb.jpg" },
                "launch_service_provider": {
                    "id": 121, "name": "SpaceX", "abbrev": "SpX",
                    "type": { "id": 3, "name": "Commercial" },
                    "founding_year": 2002, "total_launch_count": 450, "successful_launches": 445
                },
                "rocket": {
                    "configuration": {
                        "id": 164, "name": "Falcon 9", "full_name": "Falcon 9 Block 5",
                        "family": "Falcon", "variant": "Block 5", "reusable": true,
                        "length": 70.0, "diameter": 3.7, "leo_capacity": 22800
                    },
                    "launcher_stage": [{
                        "type": "Core", "reused": true, "launcher_flight_number": 18,
                        "launcher": { "serial_number": "B1062", "status": "Active" },
                        "landing": { "attempt": true, "landing_location": { "name": "ASOG" }, "landing_type": { "name": "ASDS" } }
                    }]
                },
                "mission": {
                    "name": "Starlink Group 12-1", "type": "Communications",
                    "description": "A batch of Starlink satellites.",
                    "orbit": { "name": "Low Earth Orbit", "abbrev": "LEO" }
                },
                "pad": {
                    "name": "SLC-40", "latitude": 28.5619, "longitude": -80.5772,
                    "location": { "name": "Cape Canaveral SFS, FL, USA", "country": { "name": "United States", "alpha_2_code": "US" } }
                },
                "vid_urls": [{ "title": "SpaceX Webcast", "url": "https://youtube.com/watch?v=1", "live": true, "priority": 1 }]
            }]
        }"#;

        let page = parse_ll2_page(json).expect("valid ll2 json");
        assert_eq!(page.count, 471);
        assert!(page.next.is_some());
        assert_eq!(page.launches.len(), 1);
        let l = &page.launches[0];
        assert_eq!(l.split_titles(), ("Falcon 9 Block 5", "Starlink Group 12-1"));
        assert_eq!(l.status.kind, LaunchStatusKind::Go);
        assert_eq!(l.probability, Some(85));
        assert!(l.is_reusable());
        assert_eq!(l.rocket.launcher_stages[0].serial_number, "B1062");
        assert_eq!(l.rocket.launcher_stages[0].landing_location, "ASOG");
        assert_eq!(l.pad.name, "SLC-40");
        assert_eq!(l.primary_webcast().unwrap().url, "https://youtube.com/watch?v=1");
    }
}

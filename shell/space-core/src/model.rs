//! Domain types for space launches, rockets, missions, pads, agencies, and cached feeds.

use serde::{Deserialize, Serialize};

/// Semantic launch status category derived from Launch Library 2 status IDs/abbreviations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchStatusKind {
    Go,
    Tbc,
    #[default]
    Tbd,
    InFlight,
    Success,
    Failure,
    Hold,
    PartialFailure,
    Deployed,
    Unknown,
}

impl LaunchStatusKind {
    /// Maps a Launch Library 2 status ID to a semantic kind.
    pub const fn from_ll2_id(id: u32) -> Self {
        match id {
            1 => Self::Go,
            2 => Self::Tbd,
            3 => Self::Success,
            4 => Self::Failure,
            5 => Self::Hold,
            6 => Self::InFlight,
            7 => Self::PartialFailure,
            8 => Self::Tbc,
            9 => Self::Deployed,
            _ => Self::Unknown,
        }
    }

    pub const fn is_confirmed(self) -> bool {
        matches!(self, Self::Go | Self::InFlight | Self::Success | Self::Deployed)
    }

    pub const fn is_live_or_active(self) -> bool {
        matches!(self, Self::InFlight)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchStatus {
    pub id: u32,
    pub name: String,
    pub abbrev: String,
    pub description: String,
    pub kind: LaunchStatusKind,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgencyInfo {
    pub id: u32,
    pub name: String,
    pub abbrev: String,
    pub agency_type: String,
    pub countries: Vec<String>,
    pub country_codes: Vec<String>,
    pub administrator: String,
    pub founding_year: Option<i32>,
    pub description: String,
    pub launchers: String,
    pub spacecraft: String,
    pub total_launch_count: Option<u32>,
    pub successful_launches: Option<u32>,
    pub failed_launches: Option<u32>,
    pub pending_launches: Option<u32>,
    pub consecutive_successful_launches: Option<u32>,
    pub successful_landings: Option<u32>,
    pub failed_landings: Option<u32>,
    pub wiki_url: String,
    pub info_url: String,
    pub logo_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RocketConfig {
    pub id: u32,
    pub name: String,
    pub full_name: String,
    pub family: String,
    pub variant: String,
    pub active: bool,
    pub reusable: bool,
    pub description: String,
    pub maiden_flight: String,
    pub manufacturer_name: String,
    pub total_launch_count: Option<u32>,
    pub successful_launches: Option<u32>,
    pub failed_launches: Option<u32>,
    pub consecutive_successful_launches: Option<u32>,
    pub pending_launches: Option<u32>,
    pub attempted_landings: Option<u32>,
    pub successful_landings: Option<u32>,
    pub failed_landings: Option<u32>,
    pub length_m: Option<f64>,
    pub diameter_m: Option<f64>,
    pub launch_mass_t: Option<f64>,
    pub leo_capacity_kg: Option<f64>,
    pub gto_capacity_kg: Option<f64>,
    pub to_thrust_kn: Option<f64>,
    pub apogee_km: Option<f64>,
    pub min_stage: Option<u32>,
    pub max_stage: Option<u32>,
    pub launch_cost: String,
    pub wiki_url: String,
    pub info_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherStage {
    pub stage_type: String,
    pub reused: Option<bool>,
    pub launcher_flight_number: Option<u32>,
    pub serial_number: String,
    pub status: String,
    pub details: String,
    pub landing_attempt: Option<bool>,
    pub landing_success: Option<bool>,
    pub landing_description: String,
    pub landing_location: String,
    pub landing_type: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpacecraftStage {
    pub destination: String,
    pub spacecraft_name: String,
    pub spacecraft_serial: String,
    pub spacecraft_status: String,
    pub spacecraft_type: String,
    pub crew_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RocketInfo {
    pub configuration: RocketConfig,
    pub launcher_stages: Vec<LauncherStage>,
    pub spacecraft_stage: Option<SpacecraftStage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MissionInfo {
    pub name: String,
    pub mission_type: String,
    pub description: String,
    pub orbit_name: String,
    pub orbit_abbrev: String,
    pub agencies: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PadInfo {
    pub name: String,
    pub location_name: String,
    pub country_name: String,
    pub country_code: String,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub timezone_name: String,
    pub total_launch_count: Option<u32>,
    pub orbital_launch_attempt_count: Option<u32>,
    pub location_total_launches: Option<u32>,
    pub map_url: String,
    pub wiki_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoLink {
    pub title: String,
    pub publisher: String,
    pub source: String,
    pub url: String,
    pub link_type: String,
    pub live: bool,
    pub priority: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InfoLink {
    pub title: String,
    pub source: String,
    pub url: String,
    pub link_type: String,
    pub priority: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchUpdate {
    pub comment: String,
    pub created_by: String,
    pub created_on: String,
    pub info_url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimelineEvent {
    pub relative_time: String,
    pub event_type: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProgramInfo {
    pub name: String,
    pub description: String,
    pub info_url: String,
    pub wiki_url: String,
}

/// One space launch record parsed from Launch Library 2 `mode=detailed`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Launch {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub status: LaunchStatus,
    pub net_iso: String,
    pub net_unix_ms: Option<i64>,
    pub net_precision_name: String,
    pub net_precision_abbrev: String,
    pub net_precision_description: String,
    pub window_start_iso: String,
    pub window_start_unix_ms: Option<i64>,
    pub window_end_iso: String,
    pub window_end_unix_ms: Option<i64>,
    pub last_updated_iso: String,
    pub probability: Option<i32>,
    pub weather_concerns: String,
    pub holdreason: String,
    pub failreason: String,
    pub hashtag: String,
    pub webcast_live: bool,
    pub image_url: String,
    pub thumbnail_url: String,
    pub image_credit: String,
    pub pad_turnaround: String,
    pub orbital_launch_attempt_count: Option<u32>,
    pub location_launch_attempt_count: Option<u32>,
    pub pad_launch_attempt_count: Option<u32>,
    pub agency_launch_attempt_count: Option<u32>,
    pub orbital_launch_attempt_count_year: Option<u32>,
    pub location_launch_attempt_count_year: Option<u32>,
    pub pad_launch_attempt_count_year: Option<u32>,
    pub agency_launch_attempt_count_year: Option<u32>,
    pub provider: AgencyInfo,
    pub rocket: RocketInfo,
    pub mission: Option<MissionInfo>,
    pub pad: PadInfo,
    pub vid_urls: Vec<VideoLink>,
    pub info_urls: Vec<InfoLink>,
    pub updates: Vec<LaunchUpdate>,
    pub timeline: Vec<TimelineEvent>,
    pub programs: Vec<ProgramInfo>,
}

impl Launch {
    /// Splits `"Rocket | Mission"` cleanly into `(rocket_title, mission_title)`.
    pub fn split_titles(&self) -> (&str, &str) {
        if let Some((left, right)) = self.name.split_once('|') {
            (left.trim(), right.trim())
        } else if let Some(mission) = &self.mission {
            let rocket = if !self.rocket.configuration.full_name.is_empty() {
                self.rocket.configuration.full_name.as_str()
            } else {
                self.name.as_str()
            };
            (rocket, mission.name.as_str())
        } else {
            (self.name.as_str(), "")
        }
    }

    /// Best image URL for hero display (full image falling back to thumbnail).
    pub fn best_image_url(&self) -> Option<&str> {
        if !self.image_url.is_empty() {
            Some(self.image_url.as_str())
        } else if !self.thumbnail_url.is_empty() {
            Some(self.thumbnail_url.as_str())
        } else {
            None
        }
    }

    /// Best image URL for list thumbnails (thumbnail falling back to full image).
    pub fn best_thumbnail_url(&self) -> Option<&str> {
        if !self.thumbnail_url.is_empty() {
            Some(self.thumbnail_url.as_str())
        } else if !self.image_url.is_empty() {
            Some(self.image_url.as_str())
        } else {
            None
        }
    }

    /// Primary webcast URL if available (preferring live streams and lowest priority number).
    pub fn primary_webcast(&self) -> Option<&VideoLink> {
        self.vid_urls
            .iter()
            .filter(|v| !v.url.is_empty())
            .min_by_key(|v| (!v.live, v.priority))
    }

    /// Whether this launch has a reusable vehicle or booster stage.
    pub fn is_reusable(&self) -> bool {
        self.rocket.configuration.reusable
            || self
                .rocket
                .launcher_stages
                .iter()
                .any(|s| s.reused == Some(true) || s.landing_attempt == Some(true))
    }
}

/// On-disk cached snapshot of fetched launches.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpaceCache {
    pub version: u32,
    pub fetched_at_unix_ms: i64,
    pub total_count: usize,
    pub launches: Vec<Launch>,
}

impl SpaceCache {
    pub const CURRENT_VERSION: u32 = 1;
}

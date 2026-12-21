#![forbid(unsafe_code)]
//! Pure domain model, Launch Library 2 v2.3.0 parser, countdown formatting, filtering,
//! navigation history, and disk cache store for Mako Space (`mako-space.exe`).
//!
//! Zero OS, windowing, networking, or GPU dependencies.

pub mod ll2;
pub mod model;
pub mod state;
pub mod store;
pub mod time;

pub use ll2::{Ll2Page, parse_ll2_page};
pub use model::{
    AgencyInfo, InfoLink, Launch, LaunchStatus, LaunchStatusKind, LaunchUpdate, LauncherStage,
    MissionInfo, PadInfo, ProgramInfo, RocketConfig, RocketInfo, SpaceCache, SpacecraftStage,
    TimelineEvent, VideoLink,
};
pub use state::{LaunchFilter, NavHistory, SpaceViewRoute, filter_launches, merge_launches};
pub use store::{CACHE_FILE, PREFS_FILE, SpacePrefs, load_cache, load_prefs, save_cache, save_prefs};
pub use time::{
    CountdownParts, format_countdown_compact, format_countdown_full, format_iso_duration,
    format_utc_datetime, parse_iso8601_utc_ms,
};

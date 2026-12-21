//! Atomic on-disk persistence for the launch cache and Mako Space window preferences.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::SpaceCache;

pub const CACHE_FILE: &str = "space_cache.json";
pub const PREFS_FILE: &str = "space.json";

/// Persisted Mako Space window state (remembered bounds across restarts).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpacePrefs {
    pub window_rect: Option<(i32, i32, i32, i32)>,
}

pub fn load_cache(path: &Path) -> Option<SpaceCache> {
    let raw = fs::read_to_string(path).ok()?;
    let cache: SpaceCache = serde_json::from_str(&raw).ok()?;
    Some(cache)
}

pub fn save_cache(path: &Path, cache: &SpaceCache) -> io::Result<()> {
    write_atomic_json(path, cache)
}

pub fn load_prefs(path: &Path) -> SpacePrefs {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_prefs(path: &Path, prefs: &SpacePrefs) -> io::Result<()> {
    write_atomic_json(path, prefs)
}

fn write_atomic_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec(value)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    fs::write(&tmp, data)?;
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Launch;

    #[test]
    fn cache_and_prefs_round_trip() {
        let dir = std::env::temp_dir().join(format!("mako-space-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);

        let cache_path = dir.join(CACHE_FILE);
        let launch = Launch {
            id: "l-1".into(),
            name: "Electron | Test".into(),
            ..Default::default()
        };
        let cache = SpaceCache {
            version: SpaceCache::CURRENT_VERSION,
            fetched_at_unix_ms: 1_700_000_000_000,
            total_count: 1,
            launches: vec![launch],
        };
        save_cache(&cache_path, &cache).expect("save cache");
        assert_eq!(load_cache(&cache_path), Some(cache));

        let prefs_path = dir.join(PREFS_FILE);
        let prefs = SpacePrefs {
            window_rect: Some((100, 120, 1180, 840)),
        };
        save_prefs(&prefs_path, &prefs).expect("save prefs");
        assert_eq!(load_prefs(&prefs_path), prefs);

        let _ = fs::remove_dir_all(&dir);
    }
}

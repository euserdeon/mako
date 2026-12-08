//! Reading and writing the calendar's files, so that a crash or a bad file never costs the
//! user their events: a save replaces the file in one step, and a file that does not parse is
//! set aside (`.bad`) instead of being overwritten by an empty one.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::error::CoreError;

/// What the Calendar app keeps (`CalendarData`); only the app writes it.
pub const DATA_FILE: &str = "calendar.json";
/// What the shell remembers about ringing (`Runtime`); only the shell writes it.
pub const RUNTIME_FILE: &str = "calendar-runtime.json";

/// What `load` found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded<T> {
    pub value: T,
    /// The file did not parse and was set aside here; `value` is the default.
    pub set_aside: Option<PathBuf>,
}

fn io_error(path: &Path, source: std::io::Error) -> CoreError {
    CoreError::ConfigIo {
        path: path.display().to_string(),
        source,
    }
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    path.with_file_name(name)
}

/// Reads `path`. A missing file is the default; one that does not parse is renamed to
/// `<name>.bad` (replacing an older one) and the default returned, with where it went.
pub fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<Loaded<T>, CoreError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Loaded {
                value: T::default(),
                set_aside: None,
            });
        }
        Err(err) => return Err(io_error(path, err)),
    };
    match serde_json::from_str(&text) {
        Ok(value) => Ok(Loaded {
            value,
            set_aside: None,
        }),
        Err(_) => {
            let bad = beside(path, ".bad");
            let _ = std::fs::remove_file(&bad);
            std::fs::rename(path, &bad).map_err(|err| io_error(path, err))?;
            Ok(Loaded {
                value: T::default(),
                set_aside: Some(bad),
            })
        }
    }
}

/// Reads `path` without ever touching it, for a reader that does not own the file (the shell
/// reading what the app saved). A missing file is the default; one that does not parse is an
/// error, and stays where it is for its owner to set aside.
pub fn peek<T: DeserializeOwned + Default>(path: &Path) -> Result<T, CoreError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(err) => Err(io_error(path, err)),
    }
}

/// Writes `value` to `path` whole or not at all: to a temporary file beside it first, then
/// renamed over it.
pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| io_error(parent, err))?;
    }
    let text = serde_json::to_string_pretty(value)?;
    let temp = beside(path, ".tmp");
    std::fs::write(&temp, text).map_err(|err| io_error(&temp, err))?;
    std::fs::rename(&temp, path).map_err(|err| io_error(path, err))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::model::{CalendarData, Event, Runtime};

    /// A folder of this test's own under the system's temporary one, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("mako-calendar-test-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_is_saved_loads_back_the_same() {
        let dir = TempDir::new("round-trip");
        let path = dir.0.join("nested").join(DATA_FILE);
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0x0A84FF)]);
        data.events.push(Event {
            id: data.next_id,
            title: "Aniversário da Júlia".into(),
            ..Event::default()
        });
        save(&path, &data).unwrap();
        let loaded: Loaded<CalendarData> = load(&path).unwrap();
        assert_eq!(loaded.value, data);
        assert_eq!(loaded.set_aside, None);
        assert!(
            !beside(&path, ".tmp").exists(),
            "no temporary file left behind"
        );
        // Saving again replaces it.
        data.events.clear();
        save(&path, &data).unwrap();
        assert_eq!(load::<CalendarData>(&path).unwrap().value, data);
    }

    #[test]
    fn a_missing_file_is_empty_and_a_broken_one_is_set_aside_not_lost() {
        let dir = TempDir::new("broken");
        let path = dir.0.join(RUNTIME_FILE);
        let missing: Loaded<Runtime> = load(&path).unwrap();
        assert_eq!(missing.value, Runtime::default());
        assert_eq!(missing.set_aside, None);
        std::fs::write(&path, "{ not json").unwrap();
        let broken: Loaded<Runtime> = load(&path).unwrap();
        assert_eq!(broken.value, Runtime::default());
        let bad = broken.set_aside.expect("the broken file was kept");
        assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{ not json");
        assert!(!path.exists());
        // A second broken file replaces the first one set aside.
        std::fs::write(&path, "[").unwrap();
        let again: Loaded<Runtime> = load(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(again.set_aside.unwrap()).unwrap(),
            "["
        );
    }

    #[test]
    fn a_peek_never_moves_the_file() {
        let dir = TempDir::new("peek");
        let path = dir.0.join(DATA_FILE);
        assert_eq!(
            peek::<CalendarData>(&path).unwrap(),
            CalendarData::default()
        );
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0x0A84FF)]);
        save(&path, &data).unwrap();
        assert_eq!(peek::<CalendarData>(&path).unwrap(), data);
        // Half written by its owner, or broken: an error, and the file stays for the owner.
        std::fs::write(&path, "{ \"events\": [").unwrap();
        assert!(peek::<CalendarData>(&path).is_err());
        assert!(path.exists());
        assert!(!beside(&path, ".bad").exists());
    }
}

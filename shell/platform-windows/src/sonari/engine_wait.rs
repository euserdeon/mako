//! The engine of the Sonari before this one, which ends a little after it does. Asked for pages
//! meanwhile it refuses them, or makes them and takes them with it: this one waits for its end, and
//! asks again for what was refused.

use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a Sonari that starts again waits for the engine of the one before.
const ENDS_WITHIN: Duration = Duration::from_secs(5);
const LOOKS_EVERY: Duration = Duration::from_millis(20);
/// How often what the engine refused is asked for again: for some ten seconds, less and less often.
const MOST: u32 = 9;
const STEP: Duration = Duration::from_millis(250);
const LONGEST: Duration = Duration::from_millis(1500);

/// Waits for the engine of `folder`, whose Sonari has ended, to end too.
pub(super) fn for_end(folder: &Path) {
    ends(&folder.join("EBWebView").join("lockfile"), ENDS_WITHIN);
}

/// Whether nobody holds `lock` any more, looked at for `within`.
fn ends(lock: &Path, within: Duration) -> bool {
    let since = Instant::now();
    while is_held(lock) {
        if since.elapsed() >= within {
            return false;
        }
        std::thread::sleep(LOOKS_EVERY);
    }
    true
}

/// An engine that runs lets others read the file, not write it, and the file goes with it. One that
/// can be written was left by a PC that went off.
fn is_held(lock: &Path) -> bool {
    let opened = std::fs::OpenOptions::new().write(true).open(lock);
    opened.is_err_and(|error| error.kind() != ErrorKind::NotFound)
}

/// The times in a row that the engine refused.
#[derive(Debug, Default)]
pub(super) struct Refusals(u32);

impl Refusals {
    /// Refused once more: how long until it is asked again, or `None` to give up. The count then
    /// begins anew, for when the person asks.
    pub(super) fn another(&mut self) -> Option<Duration> {
        self.0 += 1;
        if self.0 > MOST {
            self.0 = 0;
            return None;
        }
        Some((STEP * self.0).min(LONGEST))
    }

    /// It gave what was asked.
    pub(super) fn end(&mut self) {
        self.0 = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

    #[test]
    fn it_asks_again_for_a_while_and_then_gives_up() {
        let mut refusals = Refusals::default();
        let waits: Vec<Duration> = std::iter::from_fn(|| refusals.another()).collect();
        assert_eq!(waits.len(), MOST as usize);
        assert_eq!((waits[0], *waits.last().unwrap()), (STEP, LONGEST));
        assert!(waits.is_sorted());
        let all: Duration = waits.iter().sum();
        assert!((Duration::from_secs(8)..Duration::from_secs(15)).contains(&all), "{all:?}");
        assert_eq!(refusals.another(), Some(STEP), "asked by the person, it begins anew");
        refusals.end();
        assert_eq!(refusals.another(), Some(STEP));
    }

    #[test]
    fn an_engine_that_ends_is_waited_for_and_one_long_gone_is_not() {
        let folder = std::env::temp_dir().join(format!("sonari-engine-wait-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let lock = folder.join("lockfile");
        assert!(ends(&lock, Duration::ZERO), "there is none");
        std::fs::write(&lock, "").unwrap();
        assert!(ends(&lock, Duration::ZERO), "left behind, nobody has it");
        // As the engine has it.
        let held = std::fs::OpenOptions::new().write(true).share_mode(FILE_SHARE_READ.0).open(&lock).unwrap();
        assert!(std::fs::read(&lock).is_ok());
        assert!(!ends(&lock, Duration::from_millis(60)), "it still runs");
        let engine = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(80));
            drop(held);
        });
        assert!(ends(&lock, Duration::from_secs(20)));
        engine.join().unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

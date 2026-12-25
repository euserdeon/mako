//! Looks into folders for how many items each has and how much is in it, for *Show Item Info* and
//! *Calculate All Sizes*. One round at a time, on a thread that gives way to all else and ends
//! with it; a new round ends the one before.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use finder_core::FolderMeasure;

/// How long what was found waits for more to go with it.
const TOGETHER: Duration = Duration::from_millis(120);

/// What is to be found of the folders of a round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Depth {
    /// All that is in them, and not only what lies right in them.
    pub sizes: bool,
    /// Hidden items count too.
    pub hidden: bool,
}

/// A folder that was looked into, with the date it had when that was asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct Found {
    pub folder: PathBuf,
    pub date: i64,
    pub measure: FolderMeasure,
}

#[derive(Default)]
pub struct Measurer {
    round: Arc<AtomicU64>,
}

impl Measurer {
    /// Measures `folders` in this order and tells of them a few at a time, the last time with
    /// `true`. `begin` runs first on the thread.
    pub fn measure(
        &self,
        folders: Vec<(PathBuf, i64)>,
        depth: Depth,
        begin: impl FnOnce() + Send + 'static,
        tell: impl Fn(Vec<Found>, bool) + Send + 'static,
    ) {
        let round = self.round.fetch_add(1, Ordering::Relaxed) + 1;
        let latest = Arc::clone(&self.round);
        let _ = std::thread::Builder::new().name("mako-finder-measure".to_string()).spawn(move || {
            begin();
            let goes_on = || latest.load(Ordering::Relaxed) == round;
            let (mut found, mut told) = (Vec::new(), Instant::now());
            for (folder, date) in folders {
                let Some(measure) = measured(&folder, depth, &goes_on) else { return };
                found.push(Found { folder, date, measure });
                if told.elapsed() >= TOGETHER {
                    tell(std::mem::take(&mut found), false);
                    told = Instant::now();
                }
            }
            if goes_on() {
                tell(found, true);
            }
        });
    }

    /// Ends the round there is, if any.
    pub fn stop(&self) {
        self.round.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(windows)]
fn is_hidden(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    meta.file_attributes() & HIDDEN != 0
}

/// How much is in `folder`, or nothing when the round ended on the way. A link to a folder is not
/// gone into: what it leads to is somewhere else, or in a circle.
fn measured(folder: &Path, depth: Depth, goes_on: &impl Fn() -> bool) -> Option<FolderMeasure> {
    let mut measure = FolderMeasure::default();
    let mut left = vec![folder.to_path_buf()];
    while let Some(dir) = left.pop() {
        let is_top = dir == folder;
        let Ok(items) = std::fs::read_dir(&dir) else { continue };
        for item in items.flatten() {
            if !goes_on() {
                return None;
            }
            // Windows gives this with the name: no file is opened.
            let Ok(meta) = item.metadata() else { continue };
            if is_top && (depth.hidden || !is_hidden(&meta)) {
                measure.items += 1;
            }
            if !depth.sizes {
                continue;
            }
            if meta.is_dir() {
                left.push(item.path());
            } else if !meta.is_symlink() {
                measure.bytes += meta.len();
            }
        }
    }
    goes_on().then_some(measure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_counted_and_added_up_and_a_round_can_be_ended() {
        let root = std::env::temp_dir().join(format!("mako-measure-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inner/deeper")).unwrap();
        std::fs::write(root.join("one.bin"), [0u8; 100]).unwrap();
        std::fs::write(root.join("inner/two.bin"), [0u8; 20]).unwrap();
        std::fs::write(root.join("inner/deeper/three.bin"), [0u8; 3]).unwrap();

        let whole = measured(&root, Depth { sizes: true, hidden: false }, &|| true);
        assert_eq!(whole, Some(FolderMeasure { items: 2, bytes: 123 }));
        let count = measured(&root, Depth { sizes: false, hidden: false }, &|| true);
        assert_eq!(count, Some(FolderMeasure { items: 2, bytes: 0 }));
        assert_eq!(measured(&root, Depth { sizes: true, hidden: false }, &|| false), None);

        let (tell, hear) = std::sync::mpsc::channel();
        let folders = ["inner", "inner/deeper", "not there"].map(|name| (root.join(name), 7)).to_vec();
        let depth = Depth { sizes: true, hidden: true };
        Measurer::default().measure(folders, depth, || {}, move |found, done| {
            let _ = tell.send((found, done));
        });
        let heard: Vec<_> = hear.iter().collect();
        assert!(heard.last().unwrap().1);
        let bytes: Vec<u64> = heard.iter().flat_map(|(found, _)| found).map(|one| one.measure.bytes).collect();
        assert_eq!(bytes, [23, 3, 0]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}

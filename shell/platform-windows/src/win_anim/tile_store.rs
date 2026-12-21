//! The pictures of minimized windows for their Dock tiles, kept on disk as well: a shell started
//! again (an update, a crash) finds them there and shows its tiles as they were, not as their
//! apps' icons. Each is a few dozen KB, written once as its window goes in and deleted once it
//! comes back or closes, by one thread that sleeps when there is nothing to do.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};

use shell_core::{IconBitmap, MINIMIZED_PICTURE_SIDE, WindowId};

/// Starts every file, with the version of what follows.
const MAGIC: &[u8; 4] = b"MKT1";
/// Bytes before the picture's points: magic, window, process, width, height.
const HEADER: usize = 4 + 8 + 4 + 4 + 4;

/// A picture found on disk, of a window of a process, as it went into the Dock.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SavedTile {
    pub window: WindowId,
    pub pid: u32,
    pub picture: IconBitmap,
}

/// The file's bytes for the picture of `window`, of process `pid`.
pub(crate) fn encode(window: WindowId, pid: u32, picture: &IconBitmap) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + picture.bgra_premul.len() * 4);
    bytes.extend_from_slice(MAGIC);
    bytes.extend_from_slice(&window.0.to_le_bytes());
    bytes.extend_from_slice(&pid.to_le_bytes());
    bytes.extend_from_slice(&picture.width.to_le_bytes());
    bytes.extend_from_slice(&picture.height.to_le_bytes());
    for px in &picture.bgra_premul {
        bytes.extend_from_slice(&px.to_le_bytes());
    }
    bytes
}

/// The picture in a file's bytes; `None` for anything but a whole one of this version, of a
/// size the shell keeps.
pub(crate) fn decode(bytes: &[u8]) -> Option<SavedTile> {
    let header = bytes.get(..HEADER)?;
    if &header[..4] != MAGIC {
        return None;
    }
    let u32_at = |at: usize| Some(u32::from_le_bytes(header.get(at..at + 4)?.try_into().ok()?));
    let window = WindowId(u64::from_le_bytes(header[4..12].try_into().ok()?));
    let (pid, width, height) = (u32_at(12)?, u32_at(16)?, u32_at(20)?);
    let fits = (1..=MINIMIZED_PICTURE_SIDE).contains(&width)
        && (1..=MINIMIZED_PICTURE_SIDE).contains(&height);
    let points = &bytes[HEADER..];
    if !fits || points.len() != (width * height) as usize * 4 {
        return None;
    }
    let bgra = points
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| u32::from_le_bytes(*px))
        .collect();
    Some(SavedTile {
        window,
        pid,
        picture: IconBitmap::new(width, height, bgra),
    })
}

/// The file of the picture of `window` in `folder`.
fn file_of(folder: &Path, window: WindowId) -> PathBuf {
    folder.join(format!("{:x}.tile", window.0))
}

/// Every picture in `folder`; a file that is not one is deleted.
pub(crate) fn load_all(folder: &Path) -> Vec<SavedTile> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.extension().is_none_or(|ext| ext != "tile") {
            continue;
        }
        let saved = std::fs::read(&path).ok().and_then(|bytes| decode(&bytes));
        match saved.filter(|saved| file_of(folder, saved.window) == path) {
            Some(saved) => found.push(saved),
            None => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    found
}

/// Where the shell keeps them: `%LOCALAPPDATA%\MakoShell\tiles`.
pub(crate) fn folder() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("MakoShell")
            .join("tiles"),
    )
}

enum Job {
    Save(WindowId, u32, Arc<IconBitmap>),
    Forget(WindowId),
}

/// Hands `job` to the thread that writes and deletes the files, started the first time.
fn send(job: Job) {
    static JOBS: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let folder = folder()?;
        let (tx, rx) = mpsc::channel::<Job>();
        std::thread::Builder::new()
            .name("mako-tile-store".into())
            .spawn(move || {
                let _ = std::fs::create_dir_all(&folder);
                // Sleeps on `recv` while there is nothing to write.
                while let Ok(job) = rx.recv() {
                    match job {
                        Job::Save(window, pid, picture) => {
                            let path = file_of(&folder, window);
                            let fresh = path.with_extension("new");
                            if std::fs::write(&fresh, encode(window, pid, &picture)).is_ok() {
                                let _ = std::fs::rename(&fresh, &path);
                            }
                        }
                        Job::Forget(window) => {
                            let _ = std::fs::remove_file(file_of(&folder, window));
                        }
                    }
                }
            })
            .ok()?;
        Some(Mutex::new(tx))
    });
    if let Some(jobs) = jobs
        && let Ok(tx) = jobs.lock()
    {
        let _ = tx.send(job);
    }
}

/// Keeps the picture of `window` (of process `pid`) on disk, off this thread.
pub(crate) fn save(window: WindowId, pid: u32, picture: Arc<IconBitmap>) {
    send(Job::Save(window, pid, picture));
}

/// Deletes the picture of `window` from disk, off this thread.
pub(crate) fn forget(window: WindowId) {
    send(Job::Forget(window));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> IconBitmap {
        let points = (0..width * height).map(|i| 0xFF00_0000 | i).collect();
        IconBitmap::new(width, height, points)
    }

    #[test]
    fn a_picture_comes_back_from_its_bytes_as_it_was() {
        let saved = picture(111, 62);
        let bytes = encode(WindowId(0x1a2b3c), 4242, &saved);
        assert_eq!(bytes.len(), HEADER + 111 * 62 * 4);
        let back = decode(&bytes).expect("a whole picture");
        assert_eq!(back.window, WindowId(0x1a2b3c));
        assert_eq!(back.pid, 4242);
        assert_eq!(back.picture, saved);
    }

    #[test]
    fn bytes_cut_short_of_another_version_or_too_large_are_not_a_picture() {
        let bytes = encode(WindowId(7), 1, &picture(20, 10));
        assert!(decode(&bytes[..bytes.len() - 1]).is_none(), "cut short");
        assert!(decode(&bytes[..HEADER - 1]).is_none(), "no header");
        let mut other = bytes.clone();
        other[3] = b'9';
        assert!(decode(&other).is_none(), "another version");
        let large = MINIMIZED_PICTURE_SIDE + 1;
        let too_large = encode(WindowId(7), 1, &picture(large, 4));
        assert!(decode(&too_large).is_none(), "larger than a tile keeps");
    }

    #[test]
    fn the_pictures_in_a_folder_are_found_and_whatever_else_is_there_deleted() {
        let folder = std::env::temp_dir().join(format!("mako-tiles-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let kept = picture(30, 20);
        std::fs::write(
            file_of(&folder, WindowId(0xabc)),
            encode(WindowId(0xabc), 9, &kept),
        )
        .unwrap();
        let broken = folder.join("def.tile");
        std::fs::write(&broken, b"not a picture").unwrap();
        // A picture under another window's name is not trusted either.
        let misnamed = folder.join("123.tile");
        std::fs::write(&misnamed, encode(WindowId(0x456), 9, &kept)).unwrap();
        let other = folder.join("notes.txt");
        std::fs::write(&other, b"left alone").unwrap();

        let found = load_all(&folder);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].window, WindowId(0xabc));
        assert_eq!(found[0].picture, kept);
        assert!(!broken.exists() && !misnamed.exists());
        assert!(other.exists());
        let _ = std::fs::remove_dir_all(&folder);
    }
}

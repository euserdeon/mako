//! What Mako writes down of itself, for when something is looked into.
//!
//! One thread writes all of it: whoever has something to say, the thread of the Dock or a hook that
//! holds up the pointer of the whole system, only hands the line over, and loses it rather than
//! wait. Each file is kept short: past `MOST_BYTES` it becomes the `.old` one and starts again.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

/// How large a file gets before it starts again; the one before it is kept beside it.
const MOST_BYTES: u64 = 1024 * 1024;
/// How many lines may wait to be written.
const MOST_WAITING: usize = 1024;

/// Which file a line goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Log {
    /// What the shell does: `mako-shell.log`.
    Shell,
    /// When the Dock's thread stood still: `sentinel.log`.
    Sentinel,
    /// What the captures and the surfaces made of glass do: `capture.log`.
    Capture,
    /// The frames of the glass, one by one, when asked for: `glass_trace.log`.
    GlassTrace,
    /// The launches of the Dock, when asked for: `dock_launch.log`.
    LaunchTrace,
}

impl Log {
    const ALL: [Self; 5] =
        [Self::Shell, Self::Sentinel, Self::Capture, Self::GlassTrace, Self::LaunchTrace];

    fn path(self) -> Option<PathBuf> {
        let (base, file) = match self {
            Self::Shell => ("LOCALAPPDATA", "mako-shell.log"),
            Self::Sentinel => ("LOCALAPPDATA", "sentinel.log"),
            Self::Capture => ("APPDATA", "capture.log"),
            Self::GlassTrace => ("APPDATA", "glass_trace.log"),
            Self::LaunchTrace => ("APPDATA", "dock_launch.log"),
        };
        Some(PathBuf::from(std::env::var_os(base)?).join("MakoShell").join(file))
    }
}

/// Writes `line`, which ends with its own line break, to `log` in a moment. Never waits.
pub fn write(log: Log, line: String) {
    static WRITER: OnceLock<Option<SyncSender<(Log, String)>>> = OnceLock::new();
    let writer = WRITER.get_or_init(|| {
        let (sender, lines) = sync_channel(MOST_WAITING);
        std::thread::Builder::new()
            .name("mako-log".into())
            .stack_size(256 * 1024)
            .spawn(move || keep_writing(&lines))
            .ok()?;
        Some(sender)
    });
    if let Some(writer) = writer {
        let _ = writer.try_send((log, line));
    }
}

fn keep_writing(lines: &Receiver<(Log, String)>) {
    while let Ok(first) = lines.recv() {
        // What came together is written together.
        let waiting: Vec<_> =
            std::iter::once(first).chain(lines.try_iter().take(MOST_WAITING)).collect();
        for log in Log::ALL {
            let text: String = waiting
                .iter()
                .filter(|(of, _)| *of == log)
                .map(|(_, line)| line.as_str())
                .collect();
            if !text.is_empty()
                && let Some(path) = log.path()
            {
                let _ = append(&path, &text, MOST_BYTES);
            }
        }
    }
}

/// Adds `text` to the file at `path`. It is not held open in between: the Dock, the desktop and the
/// Finder write to the same one, and any of them may have it start again.
fn append(path: &Path, text: &str, most: u64) -> std::io::Result<()> {
    if fs::metadata(path).is_ok_and(|file| file.len() + text.len() as u64 > most) {
        // With someone else reading it, it grows until the next time.
        let _ = fs::rename(path, path.with_extension("log.old"));
    }
    let open = || OpenOptions::new().create(true).append(true).open(path);
    let mut file = open().or_else(|error| {
        fs::create_dir_all(path.parent().ok_or(error)?)?;
        open()
    })?;
    file.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_starts_again_once_it_is_long_and_keeps_the_one_before() {
        let dir = std::env::temp_dir().join(format!("mako-logs-{}", std::process::id()));
        let path = dir.join("deeper").join("some.log");
        let line = "0123456789\n";
        for _ in 0..100 {
            append(&path, line, 64).expect("written, its folder made too");
        }
        let (now, before) = (path.clone(), path.with_extension("log.old"));
        let size = |path: &Path| fs::metadata(path).expect("there").len();
        assert!(size(&now) > 0 && size(&now) <= 64, "{}", size(&now));
        assert!(size(&before) <= 64, "{}", size(&before));
        assert_eq!(fs::read_dir(path.parent().expect("a folder")).expect("read").count(), 2);
        assert!(fs::read_to_string(&now).expect("read").ends_with(line), "the last line is there");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn one_that_grew_before_there_was_a_limit_starts_again_too() {
        let dir = std::env::temp_dir().join(format!("mako-logs-grown-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder");
        let path = dir.join("some.log");
        fs::write(&path, vec![b'x'; 5000]).expect("a long one");
        append(&path, "new\n", 64).expect("written");
        assert_eq!(fs::read_to_string(&path).expect("read"), "new\n");
        let _ = fs::remove_dir_all(dir);
    }

    /// What a hook of the mouse, or the Dock's thread, pays for a line.
    #[test]
    fn whoever_writes_does_not_wait_for_the_disk() {
        let (sender, lines) = sync_channel(4);
        for n in 0..4 {
            sender.try_send((Log::Capture, format!("{n}\n"))).expect("there is room");
        }
        // Nobody takes them: the next is lost, and at once.
        assert!(sender.try_send((Log::Capture, "late\n".into())).is_err());
        drop(sender);
        assert_eq!(lines.iter().count(), 4);
    }
}

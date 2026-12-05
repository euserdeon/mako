use std::fmt;
use std::fs::{OpenOptions, create_dir_all};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::time::{SystemTime, UNIX_EPOCH};

/// Carries the same click ID from the Dock message loop to its launch worker.
#[derive(Clone, Copy)]
pub struct DockLaunchTrace(u64);

impl DockLaunchTrace {
    pub fn begin() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub fn record(self, event: fmt::Arguments<'_>) {
        static LOGGER: OnceLock<Option<SyncSender<String>>> = OnceLock::new();
        let Some(sender) = LOGGER.get_or_init(start_writer) else {
            return;
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        // SAFETY: Reads only the current thread's ID.
        let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let _ = sender.try_send(format!(
            "{ts} pid={} tid={tid} click={} {event}\n",
            std::process::id(),
            self.0,
        ));
    }
}

/// Starts the background writer for `%APPDATA%\MakoShell\dock_launch.log`. Tracing is opt-in
/// (`MAKO_DOCK_TRACE=1`) so normal use never writes to disk on every Dock click.
fn start_writer() -> Option<SyncSender<String>> {
    if std::env::var_os("MAKO_DOCK_TRACE").is_none_or(|value| value != "1") {
        return None;
    }
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("MakoShell");
    let (sender, receiver) = sync_channel::<String>(256);
    std::thread::Builder::new()
        .name("mako-dock-launch-log".into())
        .spawn(move || {
            if create_dir_all(&dir).is_err() {
                return;
            }
            let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join("dock_launch.log"))
            else {
                return;
            };
            while let Ok(line) = receiver.recv() {
                let _ = file.write_all(line.as_bytes());
            }
        })
        .ok()?;
    Some(sender)
}

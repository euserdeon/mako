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
        let Some(sender) =
            LOGGER.get_or_init(|| start_writer("MAKO_DOCK_TRACE", "dock_launch.log"))
        else {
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

/// Records one line of the Liquid Glass capture timeline to `%APPDATA%\MakoShell\glass_trace.log`
/// when `MAKO_GLASS_TRACE=1`. Disabled, it costs one cached check per call.
pub(crate) fn glass_trace(event: fmt::Arguments<'_>) {
    static LOGGER: OnceLock<Option<SyncSender<String>>> = OnceLock::new();
    let Some(sender) = LOGGER.get_or_init(|| start_writer("MAKO_GLASS_TRACE", "glass_trace.log"))
    else {
        return;
    };
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    let _ = sender.try_send(format!("{ts} {event}\n"));
}

/// Starts a background writer for `%APPDATA%\MakoShell\<file>`. Tracing is opt-in (`<env>=1`)
/// so normal use never writes to disk.
fn start_writer(env: &str, file: &'static str) -> Option<SyncSender<String>> {
    if std::env::var_os(env).is_none_or(|value| value != "1") {
        return None;
    }
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("MakoShell");
    let (sender, receiver) = sync_channel::<String>(256);
    std::thread::Builder::new()
        .name("mako-trace-log".into())
        .spawn(move || {
            if create_dir_all(&dir).is_err() {
                return;
            }
            let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(dir.join(file))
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

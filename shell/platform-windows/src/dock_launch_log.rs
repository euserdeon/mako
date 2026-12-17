use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::logs::{self, Log};

/// Carries the same click ID from the Dock message loop to its launch worker.
#[derive(Clone, Copy)]
pub struct DockLaunchTrace(u64);

impl DockLaunchTrace {
    pub fn begin() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    pub fn record(self, event: fmt::Arguments<'_>) {
        static WANTED: OnceLock<bool> = OnceLock::new();
        if !*WANTED.get_or_init(|| is_on("MAKO_DOCK_TRACE")) {
            return;
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        // SAFETY: Reads only the current thread's ID.
        let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        let line =
            format!("{ts} pid={} tid={tid} click={} {event}\n", std::process::id(), self.0);
        logs::write(Log::LaunchTrace, line);
    }
}

/// Records one line of the Liquid Glass capture timeline to `%APPDATA%\MakoShell\glass_trace.log`
/// when `MAKO_GLASS_TRACE=1`. Disabled, it costs one cached check per call.
pub(crate) fn glass_trace(event: fmt::Arguments<'_>) {
    static WANTED: OnceLock<bool> = OnceLock::new();
    if !*WANTED.get_or_init(|| is_on("MAKO_GLASS_TRACE")) {
        return;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    logs::write(Log::GlassTrace, format!("{ts} {event}\n"));
}

/// Tracing is asked for (`<env>=1`), so normal use never writes it to disk.
fn is_on(env: &str) -> bool {
    std::env::var_os(env).is_some_and(|value| value == "1")
}

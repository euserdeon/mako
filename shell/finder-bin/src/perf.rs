//! Zero-overhead opt-in performance tracing (`MAKO_PERF_TRACE=1` or `--perf-trace`).
//!
//! Emits parseable lines in the form `perf <phase> <duration_us>` using monotonic
//! `std::time::Instant` measurements.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static ENABLED: AtomicBool = AtomicBool::new(false);
static SINK: OnceLock<Mutex<TraceSink>> = OnceLock::new();

enum TraceSink {
    Stdout,
    File(BufWriter<File>),
}

/// Enables tracing if `cli_flag` is set or `MAKO_PERF_TRACE` is truthy (`1`/`true`/`yes`).
pub fn init(cli_flag: bool, file_override: Option<PathBuf>) {
    let env_enabled = std::env::var("MAKO_PERF_TRACE")
        .ok()
        .is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    if !cli_flag && !env_enabled {
        return;
    }

    let path = file_override.or_else(|| {
        std::env::var_os("MAKO_PERF_TRACE_FILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });

    let sink = match path {
        Some(p) => {
            if let Some(parent) = p.parent()
                && !parent.as_os_str().is_empty()
            {
                let _ = std::fs::create_dir_all(parent);
            }
            match OpenOptions::new().create(true).write(true).truncate(true).open(&p) {
                Ok(f) => TraceSink::File(BufWriter::new(f)),
                Err(_) => TraceSink::Stdout,
            }
        }
        None => TraceSink::Stdout,
    };

    let _ = SINK.set(Mutex::new(sink));
    ENABLED.store(true, Ordering::Release);
}

#[inline]
pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Records a phase duration in microseconds (`perf <phase> <duration_us>`).
#[inline]
pub fn record_us(phase: &str, duration_us: u64) {
    if !is_enabled() {
        return;
    }
    if let Some(mutex) = SINK.get()
        && let Ok(mut sink) = mutex.lock()
    {
        match &mut *sink {
            TraceSink::Stdout => {
                println!("perf {phase} {duration_us}");
            }
            TraceSink::File(writer) => {
                let _ = writeln!(writer, "perf {phase} {duration_us}");
            }
        }
    }
}

#[inline]
pub fn record(phase: &str, dur: Duration) {
    if is_enabled() {
        record_us(phase, dur.as_micros() as u64);
    }
}

/// Flushes buffered trace output on clean shutdown.
pub fn flush() {
    if !is_enabled() {
        return;
    }
    if let Some(mutex) = SINK.get()
        && let Ok(mut sink) = mutex.lock()
        && let TraceSink::File(writer) = &mut *sink
    {
        let _ = writer.flush();
    }
}

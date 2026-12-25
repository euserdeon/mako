#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Media entry point (`mako-media.exe`).
//!
//! Single-instance native media player: a second launch forwards any CLI media/subtitle file paths
//! (or focuses the running window) over `\\.\pipe\mako-media-<user>` and exits. All OS, GPU,
//! audio, and decoder interop lives inside `platform-windows`.
//!
//! `--smoke-test-ms <ms>` is for tests: an instance of its own, which hears nobody and ends by itself.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-media currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::path::PathBuf;
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{SingleInstanceGuard, enable_per_monitor_v2, run_media_app};
    use shell_ipc::{MediaMessage, default_media_pipe_name, once_it_listens, send_media_message};
    use shell_ports::PortError;

    enable_per_monitor_v2();

    let mut enqueue = false;
    let mut test_ms = None;
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--enqueue" || arg == "-e" {
            enqueue = true;
        } else if arg == "--smoke-test-ms" {
            let ms = args.next().and_then(|ms| ms.to_str()?.parse::<u32>().ok());
            test_ms = Some(ms.unwrap_or(1_000).clamp(50, 120_000));
        } else if !arg.is_empty() {
            // Whole, as the one that runs may have been started in another folder.
            paths.push(std::path::absolute(&arg).unwrap_or_else(|_| PathBuf::from(&arg)));
        }
    }

    let instance = match test_ms {
        Some(_) => format!(r"Local\MakoMedia_Test_{}", std::process::id()),
        None => r"Local\MakoMedia_SingleInstance_v1".to_string(),
    };
    let _instance = match SingleInstanceGuard::acquire_named(&instance) {
        Ok(guard) => guard,
        Err(PortError::AlreadyRunning) => {
            let pipe = default_media_pipe_name();
            let msg = if paths.is_empty() {
                MediaMessage::Focus
            } else {
                MediaMessage::OpenFiles { paths, enqueue }
            };
            let _ = once_it_listens(Duration::from_secs(1), || send_media_message(&pipe, &msg));
            return Ok(());
        }
        Err(err) => return Err(err).context("acquiring the Mako Media instance lock"),
    };

    run_media_app(paths, test_ms).context("running Mako Media")
}

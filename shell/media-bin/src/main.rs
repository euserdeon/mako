#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Media entry point (`mako-media.exe`).
//!
//! Single-instance native media player: a second launch forwards any CLI media/subtitle file paths
//! (or focuses the running window) over `\\.\pipe\mako-media-<user>` and exits. All OS, GPU,
//! audio, and decoder interop lives inside `platform-windows`.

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
    let mut paths: Vec<PathBuf> = Vec::new();
    for arg in std::env::args_os().skip(1) {
        if arg == "--enqueue" || arg == "-e" {
            enqueue = true;
            continue;
        }
        let p = PathBuf::from(arg);
        if !p.as_os_str().is_empty() {
            paths.push(p);
        }
    }

    let _instance = match SingleInstanceGuard::acquire_named(r"Local\MakoMedia_SingleInstance_v1") {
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

    run_media_app(paths).context("running Mako Media")
}

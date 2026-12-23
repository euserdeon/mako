#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Notes entry point (`mako-notes.exe`).
//!
//! A single-instance app: a second launch asks the running one to come forward over
//! `\\.\pipe\mako-notes-<user>` and exits. All OS interop lives in `platform-windows`.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-notes currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{SingleInstanceGuard, enable_per_monitor_v2, run_notes_app};
    use shell_ipc::{NotesMessage, default_notes_pipe_name, once_it_listens, send_notes_message};
    use shell_ports::PortError;

    enable_per_monitor_v2();
    let _instance = match SingleInstanceGuard::acquire_named(r"Local\MakoNotes_SingleInstance_v1") {
        Ok(guard) => guard,
        Err(PortError::AlreadyRunning) => {
            let pipe = default_notes_pipe_name();
            let _ = once_it_listens(Duration::from_secs(1), || {
                send_notes_message(&pipe, &NotesMessage::Focus)
            });
            return Ok(());
        }
        Err(err) => return Err(err).context("acquiring the Mako Notes instance lock"),
    };
    run_notes_app().context("running Mako Notes")
}

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Calendar entry point (`mako-calendar.exe`).
//!
//! A single-instance app: a second launch asks the running one to come forward over
//! `\.\pipe\mako-calendar-<user>` and exits. All OS interop lives in `platform-windows`.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-calendar currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{SingleInstanceGuard, enable_per_monitor_v2, run_calendar_app};
    use shell_ipc::{
        CalendarMessage, default_calendar_pipe_name, once_it_listens, send_calendar_message,
    };
    use shell_ports::PortError;

    enable_per_monitor_v2();
    let _instance =
        match SingleInstanceGuard::acquire_named(r"Local\MakoCalendar_SingleInstance_v1") {
            Ok(guard) => guard,
            Err(PortError::AlreadyRunning) => {
                // The running instance may still be creating its pipe; give it a moment.
                let pipe = default_calendar_pipe_name();
                let _ = once_it_listens(Duration::from_secs(1), || {
                    send_calendar_message(&pipe, &CalendarMessage::Focus)
                });
                return Ok(());
            }
            Err(err) => return Err(err).context("acquiring the Mako Calendar instance lock"),
        };
    run_calendar_app().context("running Mako Calendar")
}

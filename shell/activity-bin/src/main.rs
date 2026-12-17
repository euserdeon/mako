#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Activity Monitor entry point (`mako-activity.exe`).
//!
//! Single-instance app: a second launch asks the running instance to come forward over
//! `\\.\pipe\mako-activity-<user>` and exits. All OS interop lives in `platform-windows`.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-activity currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{SingleInstanceGuard, enable_per_monitor_v2, run_activity_app};
    use shell_ipc::{ActivityMessage, default_activity_pipe_name, send_activity_message};
    use shell_ports::PortError;

    enable_per_monitor_v2();
    let _instance =
        match SingleInstanceGuard::acquire_named(r"Local\MakoActivity_SingleInstance_v1") {
            Ok(guard) => guard,
            Err(PortError::AlreadyRunning) => {
                let pipe = default_activity_pipe_name();
                for _ in 0..20 {
                    if send_activity_message(&pipe, &ActivityMessage::Focus).is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                return Ok(());
            }
            Err(err) => {
                return Err(err).context("acquiring the Mako Activity Monitor instance lock");
            }
        };
    run_activity_app().context("running Mako Activity Monitor")
}

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Space entry point (`mako-space.exe`).
//!
//! A single-instance app: a second launch asks the running one to come forward over
//! `\\.\pipe\mako-space-<user>` and exits. All OS interop lives in `platform-windows`.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-space currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{SingleInstanceGuard, enable_per_monitor_v2, run_space_app};
    use shell_ipc::{SpaceMessage, default_space_pipe_name, send_space_message};
    use shell_ports::PortError;

    enable_per_monitor_v2();
    let _instance = match SingleInstanceGuard::acquire_named(r"Local\MakoSpace_SingleInstance_v1") {
        Ok(guard) => guard,
        Err(PortError::AlreadyRunning) => {
            let pipe = default_space_pipe_name();
            for _ in 0..20 {
                if send_space_message(&pipe, &SpaceMessage::Focus).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            return Ok(());
        }
        Err(err) => return Err(err).context("acquiring the Mako Space instance lock"),
    };
    run_space_app().context("running Mako Space")
}

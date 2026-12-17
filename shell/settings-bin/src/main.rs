#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Settings entry point (`mako-settings.exe`).
//!
//! A single-instance app: a second launch asks the running one to come forward over
//! `\.\pipe\mako-settings-<user>` and exits. All OS interop lives in `platform-windows`.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-settings currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{
        SingleInstanceGuard, enable_per_monitor_v2, handle_default_apps_cli, run_settings_app,
    };
    use shell_ipc::{SettingsMessage, default_settings_pipe_name, send_settings_message};
    use shell_ports::PortError;

    // One-shot elevated helper path (e.g. `--apply-taskmgr-default on|off`) exits before acquiring
    // the single-instance lock so Settings can invoke it while already open.
    let cli_args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(outcome) = handle_default_apps_cli(&cli_args) {
        return outcome.map_err(|err| anyhow::anyhow!(err));
    }

    enable_per_monitor_v2();
    let _instance =
        match SingleInstanceGuard::acquire_named(r"Local\MakoSettings_SingleInstance_v1") {
            Ok(guard) => guard,
            Err(PortError::AlreadyRunning) => {
                // The running instance may still be creating its pipe; give it a moment.
                let pipe = default_settings_pipe_name();
                for _ in 0..20 {
                    if send_settings_message(&pipe, &SettingsMessage::Focus).is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                return Ok(());
            }
            Err(err) => return Err(err).context("acquiring the Mako Settings instance lock"),
        };
    run_settings_app().context("running Mako Settings")
}

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Calculator entry point (`mako-calculator.exe`).
//!
//! A single-instance ultra-light app (zero D3D11, zero WinRT, zero OLE): a second launch asks
//! the running instance to come forward over `\\.\pipe\mako-calculator-<user>` and exits.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-calculator currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{SingleInstanceGuard, enable_per_monitor_v2, run_calculator_app};
    use shell_ipc::{
        CalculatorMessage, default_calculator_pipe_name, once_it_listens, send_calculator_message,
    };
    use shell_ports::PortError;

    enable_per_monitor_v2();
    let _instance =
        match SingleInstanceGuard::acquire_named(r"Local\MakoCalculator_SingleInstance_v1") {
            Ok(guard) => guard,
            Err(PortError::AlreadyRunning) => {
                let pipe = default_calculator_pipe_name();
                let _ = once_it_listens(Duration::from_secs(1), || {
                    send_calculator_message(&pipe, &CalculatorMessage::Focus)
                });
                return Ok(());
            }
            Err(err) => return Err(err).context("acquiring the Mako Calculator instance lock"),
        };
    run_calculator_app().map_err(|why| anyhow::anyhow!(why)).context("running Mako Calculator")
}

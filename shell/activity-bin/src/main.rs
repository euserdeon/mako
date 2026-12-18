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
fn invoked_via_taskmgr_ifeo<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|arg| {
        let trimmed = arg.as_ref().trim().trim_matches('"');
        std::path::Path::new(trimmed)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("taskmgr.exe"))
    })
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::time::Duration;

    use anyhow::Context;
    use platform_windows::{SingleInstanceGuard, enable_per_monitor_v2, run_activity_app};
    use shell_ipc::{ActivityMessage, default_activity_pipe_name, send_activity_message};
    use shell_ports::PortError;

    // When registered as the IFEO `Debugger` for `taskmgr.exe`, Windows appends
    // `"C:\Windows\System32\Taskmgr.exe"` (and optional flags like `/4` or `/7`) to our command
    // line. Accept and ignore those arguments cleanly before focusing or launching.
    let _from_ifeo = invoked_via_taskmgr_ifeo(std::env::args().skip(1));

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

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn recognizes_taskmgr_ifeo_command_lines() {
        assert!(!invoked_via_taskmgr_ifeo::<[&str; 0], &str>([]));
        assert!(invoked_via_taskmgr_ifeo([
            r"C:\Windows\System32\Taskmgr.exe",
            "/4"
        ]));
        assert!(invoked_via_taskmgr_ifeo([r#""C:\Windows\system32\taskmgr.exe""#]));
        assert!(!invoked_via_taskmgr_ifeo(["--focus"]));
    }
}

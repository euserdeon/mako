#![forbid(unsafe_code)]
//! `mako-ctl`: asks the running Mako for what is on a closed list (`shell_ipc::control`), while the
//! user has it on in Settings. It has no rights of its own and never asks for any.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-ctl currently targets Windows");
}

#[cfg(windows)]
mod ask;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows_app::run()
}

#[cfg(windows)]
mod windows_app {
    use std::io::ErrorKind;
    use std::process::ExitCode;
    use std::time::{Duration, Instant};

    use platform_windows::control::{pipe_name, wait_for_exit};
    use platform_windows::system_ui_language;
    use shell_core::ui_strings;
    use shell_ipc::IpcError;
    use shell_ipc::control::{ControlCommand, ControlReply, ControlStatus, Refusal, ask_control};

    use crate::ask::command;

    /// Longer than Mako takes to say it is busy.
    const ANSWER: Duration = Duration::from_secs(8);
    /// Longer than Mako ever takes to quit, stuck or not.
    const QUIT: Duration = Duration::from_secs(15);
    /// For the next one to be listening; Windows may be asking the user about it.
    const BACK: Duration = Duration::from_secs(45);

    const REFUSED: u8 = 1;
    const NOT_A_COMMAND: u8 = 2;
    const NOT_LISTENING: u8 = 3;

    pub fn run() -> ExitCode {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let mut words: Vec<&str> = args.iter().map(String::as_str).collect();
        let texts = ui_strings(system_ui_language());
        // For tests, against a pipe of their own.
        let pipe = match words[..] {
            ["--pipe", name, ..] if name.starts_with(r"\\.\pipe\") => {
                words.drain(..2);
                name.to_string()
            }
            _ => pipe_name(),
        };
        if matches!(words[..], ["help" | "--help" | "-h"]) {
            println!("{}", texts.ctl_usage);
            return ExitCode::SUCCESS;
        }
        let Some(command) = command(&words) else {
            eprintln!("{}", texts.ctl_usage);
            return ExitCode::from(NOT_A_COMMAND);
        };
        match ask(&pipe, command) {
            Ok(reply) => {
                if let Ok(said) = serde_json::to_string_pretty(&reply) {
                    println!("{said}");
                }
                match reply {
                    ControlReply::Refused { .. } => ExitCode::from(REFUSED),
                    _ => ExitCode::SUCCESS,
                }
            }
            Err(failed) => {
                let (said, code) = match failed {
                    Failed::Off => (texts.ctl_off, NOT_LISTENING),
                    Failed::NoAnswer => (texts.ctl_no_answer, REFUSED),
                    Failed::StillRunning => (texts.ctl_still_running, REFUSED),
                    Failed::NotBack => (texts.ctl_not_back, REFUSED),
                };
                eprintln!("{said}");
                ExitCode::from(code)
            }
        }
    }

    enum Failed {
        Off,
        NoAnswer,
        StillRunning,
        NotBack,
    }

    /// Asks, and sees through what goes on after the answer: Mako quitting, and the next one.
    fn ask(pipe: &str, command: ControlCommand) -> Result<ControlReply, Failed> {
        let again = matches!(command, ControlCommand::Restart { .. });
        if !again && command != (ControlCommand::Quit {}) {
            return say(pipe, command);
        }
        // Whose end to wait for.
        let before = status(pipe)?;
        let reply = say(pipe, command)?;
        if reply != ControlReply::Done {
            return Ok(reply);
        }
        if !wait_for_exit(before.pid, QUIT) {
            return Err(Failed::StillRunning);
        }
        if !again {
            return Ok(reply);
        }
        let until = Instant::now() + BACK;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
            if let Ok(after) = status(pipe)
                && after.pid != before.pid
            {
                return Ok(ControlReply::Status(Box::new(after)));
            }
        }
        Err(Failed::NotBack)
    }

    fn status(pipe: &str) -> Result<ControlStatus, Failed> {
        match say(pipe, ControlCommand::Status {})? {
            ControlReply::Status(status) => Ok(*status),
            _ => Err(Failed::NoAnswer),
        }
    }

    fn say(pipe: &str, command: ControlCommand) -> Result<ControlReply, Failed> {
        ask_control(pipe, command, ANSWER).or_else(|error| match error {
            IpcError::Io { source, .. } if source.kind() == ErrorKind::NotFound => Err(Failed::Off),
            // Windows itself turned this program away: another user's, or one in a sandbox.
            IpcError::Io { source, .. } if source.kind() == ErrorKind::PermissionDenied => {
                Ok(ControlReply::Refused { why: Refusal::NotAllowed })
            }
            _ => Err(Failed::NoAnswer),
        })
    }
}

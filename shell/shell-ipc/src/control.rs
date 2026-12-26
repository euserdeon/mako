//! What `mako-ctl` may ask of the running Dock, over a pipe of its own
//! (`\\.\pipe\mako-control-<user>-<session>`), and what it is told back.
//!
//! The Dock may run as an administrator while who asks does not, so this is a closed list: every
//! command is `Copy`, which leaves no room in one for a path, a command line or any other text,
//! and what is not on the list is refused. One command a connection, on one line.

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use shell_core::{ScreenRect, SettingsPage};

use crate::{IpcError, current_user, encode_line, sanitize_username};

/// The longest command taken, its line break included. The longest there is takes under half.
pub const MAX_COMMAND_BYTES: usize = 256;
/// The longest answer read.
const MAX_REPLY_BYTES: u64 = 256 * 1024;
/// The longest a detailed frame log runs.
pub const MAX_TRACE_SECONDS: u8 = 60;

/// Rights on the pipe a client asks for: to read, and to write data. Less than `GENERIC_WRITE`,
/// which would also let it make another pipe of the same name.
pub const CLIENT_ACCESS: u32 = 0x0012_008B;

/// All there is to ask. A new one must be as harmless in the hands of any program of the user:
/// nothing to run, nothing to read or write, nothing that lowers a protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ControlCommand {
    /// What runs and how it is.
    Status {},
    /// How long each thread of the Dock's process has run.
    Threads {},
    /// Quits as from its menu: everything it changed is put back.
    Quit {},
    /// Quits, and starts the same program from the same place with the arguments it had. It comes
    /// back with the rights of any app: to be an administrator again it asks the user, as at
    /// every start, unless `without_admin` has it not ask this once.
    Restart {
        #[serde(default)]
        without_admin: bool,
    },
    MissionControl { open: bool },
    /// The launcher, on a display by its place in `ControlStatus::docks` (the main one's).
    Launcher {
        open: bool,
        #[serde(default)]
        display: Option<u8>,
    },
    /// `Alt+Tab`, without a key pressed.
    Switcher {
        step: SwitcherStep,
        #[serde(default)]
        display: Option<u8>,
    },
    Settings {
        open: bool,
        #[serde(default)]
        page: Option<SettingsPage>,
    },
    /// Opens or closes Mako Calculator.
    Calculator { open: bool },
    /// What a click in the Dock does to a window, one of those the Dock lists.
    Window { action: WindowAction, hwnd: u64 },
    Dock { hold: DockHold },
    /// Writes every frame down for a while (`glass_trace.log`, `dock_launch.log`).
    Trace { seconds: u8 },
}

impl ControlCommand {
    const NAMES: [&str; 12] = [
        "status",
        "threads",
        "quit",
        "restart",
        "mission_control",
        "launcher",
        "switcher",
        "settings",
        "calculator",
        "window",
        "dock",
        "trace",
    ];

    /// The command `line` holds, or why it is refused.
    pub fn decode(line: &[u8]) -> Result<Self, Refusal> {
        let line = one_object(line, MAX_COMMAND_BYTES)?;
        let command = serde_json::from_slice::<Self>(line).map_err(|_| {
            let named = serde_json::from_slice::<serde_json::Value>(line).ok();
            let name = named.as_ref().and_then(|value| value.get("type")?.as_str());
            match name {
                Some(name) if !Self::NAMES.contains(&name) => Refusal::Unknown,
                _ => Refusal::Malformed,
            }
        })?;
        command.within_bounds().then_some(command).ok_or(Refusal::OutOfRange)
    }

    fn within_bounds(self) -> bool {
        match self {
            Self::Trace { seconds } => (1..=MAX_TRACE_SECONDS).contains(&seconds),
            Self::Window { hwnd, .. } => hwnd != 0,
            _ => true,
        }
    }
}

/// `line` without its break, when it is one line, of `longest` bytes at most, and may be an object.
pub(crate) fn one_object(line: &[u8], longest: usize) -> Result<&[u8], Refusal> {
    if line.len() > longest {
        return Err(Refusal::TooLong);
    }
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    // `serde` would read a command out of a list too.
    if line.contains(&b'\n') || !line.starts_with(b"{") {
        return Err(Refusal::Malformed);
    }
    Ok(line)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SwitcherStep {
    Open,
    Next,
    Previous,
    /// Goes to the app chosen, as letting go of `Alt` does.
    Pick,
    /// Closes it with nothing chosen.
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowAction {
    Activate,
    Minimize,
    Restore,
}

/// How the Dock hides for now, whatever Settings say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockHold {
    Show,
    Hide,
    /// As Settings say.
    Auto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlReply {
    /// Taken by the Dock: what it starts may still be moving.
    Done,
    Status(Box<ControlStatus>),
    Threads { threads: Vec<ThreadTime> },
    Refused { why: Refusal },
}

/// Why a command was not done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// Longer than any command is.
    TooLong,
    /// Not a command, or one with something in it that does not belong.
    Malformed,
    /// Not on the list.
    Unknown,
    /// A number no such command takes.
    OutOfRange,
    /// From another user, another session of Windows, or a program in a sandbox.
    NotAllowed,
    /// Not a window the Dock lists.
    NoSuchWindow,
    NotMinimized,
    NoSuchDisplay,
    /// Turned off in Settings, or not open.
    Unavailable,
    /// The Dock's thread did not answer in time.
    Busy,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlStatus {
    pub version: String,
    pub pid: u32,
    /// Where the program was started from.
    pub exe: String,
    /// When that file was made, as the program started (milliseconds since 1970).
    pub exe_made_ms: u64,
    /// Another file is there by now: what runs is the one before it.
    pub exe_replaced: bool,
    pub elevated: bool,
    pub uptime_ms: u64,
    /// The main one first.
    pub docks: Vec<DockState>,
    pub mission_control: bool,
    pub launcher: bool,
    pub switcher: bool,
    /// How much longer every frame is written down.
    pub trace_ms: u64,
    /// The last line written of the frames of a Dock's motion.
    pub dock_frames: Option<String>,
    /// The last line written of the frames of a window's motion.
    pub window_frames: Option<String>,
}

/// The Dock of one display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DockState {
    pub display: ScreenRect,
    pub main: bool,
    pub hidden: bool,
    pub covered: bool,
    /// The window filling that display.
    pub full_screen: Option<u64>,
    pub moving: bool,
    /// How long ago its thread last took an event. One at rest takes one now and then; one that
    /// is stuck, none.
    pub silent_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadTime {
    pub id: u32,
    pub name: String,
    pub cpu_ms: u64,
}

/// The pipe of the shell `username` runs in `session` of Windows.
pub fn control_pipe_name_for(username: &str, session: u32) -> String {
    let user = sanitize_username(username);
    format!(r"\\.\pipe\mako-control-{user}-{session}")
}

/// The pipe of the shell of this user in `session`.
pub fn control_pipe_name(session: u32) -> String {
    control_pipe_name_for(&current_user(), session)
}

/// Asks `command` of the shell listening on `pipe`, giving up after `patience`.
pub fn ask_control(
    pipe: &str,
    command: ControlCommand,
    patience: Duration,
) -> Result<ControlReply, IpcError> {
    within(pipe, patience, move |pipe, until| ask(pipe, command, until))
}

/// What comes of `talk` on `pipe`, giving up after `patience`.
pub(crate) fn within<T: Send + 'static>(
    pipe: &str,
    patience: Duration,
    talk: impl FnOnce(&str, Instant) -> Result<T, IpcError> + Send + 'static,
) -> Result<T, IpcError> {
    let (tell, told) = mpsc::channel();
    let name = pipe.to_string();
    let until = Instant::now() + patience;
    // Of its own: a pipe that never answers cannot be read with a deadline from here.
    std::thread::spawn(move || {
        let _ = tell.send(talk(&name, until));
    });
    told.recv_timeout(patience).unwrap_or_else(|_| {
        Err(IpcError::Io {
            pipe: pipe.to_string(),
            source: std::io::ErrorKind::TimedOut.into(),
        })
    })
}

fn ask(pipe: &str, command: ControlCommand, until: Instant) -> Result<ControlReply, IpcError> {
    let failed = |source| IpcError::Io { pipe: pipe.to_string(), source };
    let line = encode_line(&command)?;
    let mut stream = open(pipe, until).map_err(failed)?;
    stream.write_all(line.as_bytes()).map_err(failed)?;
    let mut reply = String::new();
    BufReader::new(stream.take(MAX_REPLY_BYTES)).read_line(&mut reply).map_err(failed)?;
    if reply.is_empty() {
        return Err(IpcError::EmptyReply);
    }
    Ok(serde_json::from_str(reply.trim())?)
}

/// Opens `pipe`, waiting for its turn while another client is at it.
pub(crate) fn open(pipe: &str, until: Instant) -> std::io::Result<std::fs::File> {
    const ERROR_PIPE_BUSY: i32 = 231;
    let mut options = OpenOptions::new();
    options.read(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// The shell may see who asks, and not act in their name.
        const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
        options.access_mode(CLIENT_ACCESS).security_qos_flags(SECURITY_IDENTIFICATION);
    }
    loop {
        match options.open(pipe) {
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < until =>
            {
                // A turn takes much less than this.
                std::thread::sleep(Duration::from_millis(2));
            }
            // Its turn never came: not the same as a pipe to try again in a moment.
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            opened => return opened,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_command() -> Vec<ControlCommand> {
        let mut all = vec![
            ControlCommand::Status {},
            ControlCommand::Threads {},
            ControlCommand::Quit {},
            ControlCommand::Restart { without_admin: false },
            ControlCommand::Restart { without_admin: true },
            ControlCommand::MissionControl { open: true },
            ControlCommand::Launcher { open: true, display: Some(1) },
            ControlCommand::Launcher { open: false, display: None },
            ControlCommand::Settings { open: true, page: None },
            ControlCommand::Calculator { open: true },
            ControlCommand::Calculator { open: false },
            ControlCommand::Trace { seconds: MAX_TRACE_SECONDS },
        ];
        all.extend(
            [
                SwitcherStep::Open,
                SwitcherStep::Next,
                SwitcherStep::Previous,
                SwitcherStep::Pick,
                SwitcherStep::Close,
            ]
            .map(|step| ControlCommand::Switcher { step, display: Some(u8::MAX) }),
        );
        all.extend(
            [WindowAction::Activate, WindowAction::Minimize, WindowAction::Restore]
                .map(|action| ControlCommand::Window { action, hwnd: u64::MAX }),
        );
        all.extend(
            [DockHold::Show, DockHold::Hide, DockHold::Auto]
                .map(|hold| ControlCommand::Dock { hold }),
        );
        all.extend(
            SettingsPage::ALL.map(|page| ControlCommand::Settings { open: true, page: Some(page) }),
        );
        all
    }

    #[test]
    fn every_command_arrives_as_it_was_sent_and_is_short() {
        for command in every_command() {
            let line = encode_line(&command).unwrap();
            assert!(line.len() <= MAX_COMMAND_BYTES / 2, "{line}");
            assert_eq!(ControlCommand::decode(line.as_bytes()), Ok(command));
            let name = serde_json::to_value(command).unwrap()["type"].as_str().unwrap().to_string();
            assert!(ControlCommand::NAMES.contains(&name.as_str()), "{name} is not among the names");
        }
    }

    /// A command with text in it, whatever for, could not be `Copy`.
    #[test]
    fn no_command_has_room_for_text() {
        fn holds_no_text<T: Copy>() {}
        holds_no_text::<ControlCommand>();
    }

    #[test]
    fn what_is_not_on_the_list_is_refused() {
        for unknown in [
            r#"{"type":"run","path":"C:\\Windows\\System32\\cmd.exe"}"#,
            r#"{"type":"load_dll","path":"evil.dll"}"#,
            r#"{"type":"Status"}"#,
            r#"{"type":"set_run_as_admin","enabled":true}"#,
            r#"{"type":""}"#,
        ] {
            assert_eq!(ControlCommand::decode(unknown.as_bytes()), Err(Refusal::Unknown), "{unknown}");
        }
    }

    /// The commands without options are the ones most easily let through with something extra.
    #[test]
    fn a_known_command_with_anything_more_in_it_is_refused() {
        for extra in [
            r#"{"type":"status","path":"C:\\"}"#,
            r#"{"type":"quit","force":true}"#,
            r#"{"type":"restart","exe":"C:\\evil.exe"}"#,
            r#"{"type":"restart","without_admin":false,"args":["--config","x"]}"#,
            r#"{"type":"window","action":"activate","hwnd":1,"title":"x"}"#,
            r#"{"type":"window","action":"close","hwnd":1}"#,
            r#"{"type":"window","action":"activate","hwnd":"1"}"#,
            r#"{"type":"window","action":"activate","hwnd":-1}"#,
            r#"{"type":"settings","open":true,"page":"../../x"}"#,
            r#"{"type":"calculator","open":true,"expr":"1+1"}"#,
            r#"{"type":"calculator","path":"x"}"#,
            r#"{"type":"status"} {"type":"quit"}"#,
            "{\"type\":\"status\"}\n{\"type\":\"quit\"}\n",
            r#"{"type":"status","type":"quit"}"#,
            r#"["status"]"#,
            r#""quit""#,
            "quit",
            "{",
            "",
            "\n",
            "\0\0\0\0",
        ] {
            assert_eq!(ControlCommand::decode(extra.as_bytes()), Err(Refusal::Malformed), "{extra}");
        }
        assert_eq!(ControlCommand::decode(b"\xFF\xFE{}"), Err(Refusal::Malformed), "not UTF-8");
    }

    #[test]
    fn what_is_too_long_is_refused_even_when_it_would_read_as_a_command() {
        let padded = format!("{{\"type\":\"quit\"{}}}", " ".repeat(MAX_COMMAND_BYTES));
        assert_eq!(ControlCommand::decode(padded.as_bytes()), Err(Refusal::TooLong));
        let nested = "[".repeat(1 << 20);
        assert_eq!(ControlCommand::decode(nested.as_bytes()), Err(Refusal::TooLong));
    }

    #[test]
    fn numbers_out_of_bounds_are_refused() {
        for (line, why) in [
            (r#"{"type":"trace","seconds":0}"#, Refusal::OutOfRange),
            (r#"{"type":"trace","seconds":61}"#, Refusal::OutOfRange),
            (r#"{"type":"trace","seconds":100000}"#, Refusal::Malformed),
            (r#"{"type":"window","action":"activate","hwnd":0}"#, Refusal::OutOfRange),
        ] {
            assert_eq!(ControlCommand::decode(line.as_bytes()), Err(why), "{line}");
        }
    }

    #[test]
    fn answers_arrive_as_they_were_sent() {
        let status = ControlStatus {
            version: "0.1.0".into(),
            pid: 7,
            exe: r"C:\Mako\mako-shell.exe".into(),
            exe_made_ms: 1,
            exe_replaced: false,
            elevated: true,
            uptime_ms: 2,
            docks: vec![DockState {
                display: ScreenRect::new(-1920, 0, 1920, 1080),
                main: false,
                hidden: true,
                covered: false,
                full_screen: Some(0x1234),
                moving: false,
                silent_ms: 12,
            }],
            mission_control: false,
            launcher: true,
            switcher: false,
            trace_ms: 0,
            dock_frames: Some("frames=84".into()),
            window_frames: None,
        };
        for reply in [
            ControlReply::Done,
            ControlReply::Status(Box::new(status)),
            ControlReply::Threads {
                threads: vec![ThreadTime { id: 1, name: "mako-log".into(), cpu_ms: 3 }],
            },
            ControlReply::Refused { why: Refusal::NotAllowed },
        ] {
            let line = encode_line(&reply).unwrap();
            assert_eq!(serde_json::from_str::<ControlReply>(&line).unwrap(), reply);
        }
    }

    #[test]
    fn each_session_of_a_user_has_a_pipe_of_its_own() {
        assert_eq!(control_pipe_name_for("Ada L", 3), r"\\.\pipe\mako-control-ada_l-3");
        assert_ne!(control_pipe_name_for("ada", 1), control_pipe_name_for("ada", 2));
        // A name cannot lead the pipe to another computer.
        assert_eq!(
            control_pipe_name_for(r"..\..\host\pipe\x", 1),
            r"\\.\pipe\mako-control-______host_pipe_x-1"
        );
    }
}

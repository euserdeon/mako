//! The program itself, against a pipe made as Mako makes its own (`ControlServer`), with nobody
//! doing what it asks. The one of the Mako that may be running is never opened.
#![cfg(windows)]

use std::process::{Command, Output};
use std::sync::mpsc::{Receiver, channel};

use platform_windows::control::ControlServer;
use shell_core::ScreenRect;
use shell_ipc::control::{
    ControlCommand, ControlReply, ControlStatus, DockHold, DockState, Refusal, WindowAction,
};

struct Pipe {
    name: String,
    told: Receiver<ControlCommand>,
    _server: ControlServer,
}

impl Pipe {
    fn new(
        name: &str,
        mut answer: impl FnMut(ControlCommand) -> ControlReply + Send + 'static,
    ) -> Self {
        let name = format!(r"\\.\pipe\mako-ctl-test-{name}-{}", std::process::id());
        let (tell, told) = channel();
        let server = ControlServer::start_on_pipe(&name, move |command| {
            let _ = tell.send(command);
            answer(command)
        });
        Self { name, told, _server: server.expect("a pipe") }
    }

    fn ctl(&self, words: &str) -> Output {
        ctl(&self.name, words)
    }

    fn told(&self) -> Vec<ControlCommand> {
        self.told.try_iter().collect()
    }
}

fn ctl(pipe: &str, words: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mako-ctl"))
        .args(["--pipe", pipe])
        .args(words.split_whitespace())
        .output()
        .expect("mako-ctl runs")
}

fn reply(output: &Output) -> ControlReply {
    serde_json::from_slice(&output.stdout).expect("JSON on stdout")
}

/// A Mako that is the process `pid`.
fn status(pid: u32) -> ControlReply {
    ControlReply::Status(Box::new(ControlStatus {
        version: "1.2.3".into(),
        pid,
        exe: r"C:\Mako\mako-shell.exe".into(),
        exe_made_ms: 1,
        exe_replaced: false,
        elevated: true,
        uptime_ms: 2,
        docks: vec![DockState {
            display: ScreenRect::new(0, 0, 1920, 1080),
            main: true,
            hidden: false,
            covered: false,
            full_screen: Some(9),
            moving: false,
            silent_ms: 3,
        }],
        mission_control: false,
        launcher: false,
        switcher: false,
        trace_ms: 0,
        dock_frames: Some("dock_telemetry: frames=9".into()),
        window_frames: None,
    }))
}

#[test]
fn what_is_typed_arrives_and_what_is_said_is_printed() {
    let pipe = Pipe::new("typed", |command| match command {
        ControlCommand::Status {} => status(7),
        ControlCommand::Window { .. } => ControlReply::Refused { why: Refusal::NoSuchWindow },
        _ => ControlReply::Done,
    });
    let said = pipe.ctl("status");
    assert_eq!(said.status.code(), Some(0));
    assert_eq!(reply(&said), status(7));

    let said = pipe.ctl("dock hide");
    assert_eq!((said.status.code(), reply(&said)), (Some(0), ControlReply::Done));

    let said = pipe.ctl("window restore 0x10");
    assert_eq!(said.status.code(), Some(1), "refused");
    assert_eq!(reply(&said), ControlReply::Refused { why: Refusal::NoSuchWindow });

    assert_eq!(
        pipe.told(),
        [
            ControlCommand::Status {},
            ControlCommand::Dock { hold: DockHold::Hide },
            ControlCommand::Window { action: WindowAction::Restore, hwnd: 16 },
        ]
    );
}

#[test]
fn what_is_not_on_the_list_is_not_even_sent() {
    let pipe = Pipe::new("unknown", |_| ControlReply::Done);
    for words in ["", "run notepad.exe", "restart --config other.json", "window close 5"] {
        let said = pipe.ctl(words);
        assert_eq!(said.status.code(), Some(2), "{words}");
        assert!(said.stdout.is_empty() && !said.stderr.is_empty(), "{words}");
    }
    assert!(pipe.told().is_empty());
}

/// Off in Settings there is no pipe, and that is all there is to it.
#[test]
fn a_mako_that_does_not_listen_is_told_apart() {
    let said = ctl(r"\\.\pipe\mako-ctl-test-nobody", "status");
    assert_eq!(said.status.code(), Some(3));
    assert!(said.stdout.is_empty() && !said.stderr.is_empty());
}

/// Done only once it is gone. The Mako that quits here is a program of the test's own.
#[test]
fn quitting_is_seen_through() {
    let mut mako =
        Command::new("findstr").arg("x").stdin(std::process::Stdio::piped()).spawn().unwrap();
    let pid = mako.id();
    let mut input = mako.stdin.take();
    let pipe = Pipe::new("quit", move |command| match command {
        ControlCommand::Status {} => status(pid),
        ControlCommand::Quit {} => {
            // With nothing more to read, it ends.
            drop(input.take());
            ControlReply::Done
        }
        _ => ControlReply::Refused { why: Refusal::Unavailable },
    });
    let said = pipe.ctl("quit");
    assert_eq!((said.status.code(), reply(&said)), (Some(0), ControlReply::Done));
    assert!(mako.try_wait().unwrap().is_some(), "it was still running");
    assert_eq!(pipe.told(), [ControlCommand::Status {}, ControlCommand::Quit {}]);
}

/// And a restart once the next one answers, which is another process.
#[test]
fn a_restart_is_seen_through() {
    let mut mako = Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
    let (before, after) = (mako.id(), std::process::id());
    let mut asked = 0;
    let pipe = Pipe::new("restart", move |command| match command {
        ControlCommand::Status {} => {
            asked += 1;
            // The one that goes may still answer for a moment.
            status(if asked < 3 { before } else { after })
        }
        _ => ControlReply::Done,
    });
    let said = pipe.ctl("restart --without-admin");
    assert_eq!((said.status.code(), reply(&said)), (Some(0), status(after)));
    assert_eq!(pipe.told()[1], ControlCommand::Restart { without_admin: true });
    mako.wait().unwrap();
}

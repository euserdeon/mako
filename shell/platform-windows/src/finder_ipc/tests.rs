//! Who gets through to the Dock, and with what. Every pipe here has a name of its own: the one of
//! the Mako that may be running is never opened.

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use shell_core::Appearance;
use shell_ipc::control::{CLIENT_ACCESS, Refusal};
use shell_ipc::send_finder_message;
use windows::Win32::Security::{RevertToSelf, WinLowLabelSid, WinMediumLabelSid};

use super::*;
use crate::control::tests::{ERROR_ACCESS_DENIED, SOON, go_down_to, open_with};

/// More than anything here takes, and less than a client that says nothing is waited for.
const AT_ONCE: Duration = Duration::from_millis(1500);

/// A pipe name nobody else has.
fn name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nth = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(r"\\.\pipe\mako-dock-test-{}-{nth}", std::process::id())
}

/// The Dock's end, and what it is told.
fn dock(name: &str) -> (DockIpcServer, Receiver<FinderMessage>) {
    let (tell, told) = channel();
    let server = DockIpcServer::listen(
        name,
        move |message| {
            let _ = tell.send(message);
        },
        |_| {},
    )
    .expect("a server");
    // It makes its pipe on a thread of its own.
    let until = Instant::now() + SOON;
    while !is_there(name) {
        assert!(Instant::now() < until, "no pipe");
        std::thread::sleep(Duration::from_millis(1));
    }
    (server, told)
}

/// Looks for the pipe without opening it.
fn is_there(name: &str) -> bool {
    let name = name.trim_start_matches(r"\\.\pipe\");
    std::fs::read_dir(r"\\.\pipe\")
        .is_ok_and(|pipes| pipes.flatten().any(|pipe| pipe.file_name() == name))
}

/// Everything Settings, the Calendar, the desktop and the island tell the Dock.
fn all_there_is_to_say() -> Vec<FinderMessage> {
    let appearance = Appearance::default();
    vec![
        FinderMessage::AppearancePreview { appearance },
        FinderMessage::SetReplaceTaskbar { enabled: true },
        FinderMessage::SetRunAsAdmin { enabled: false },
        FinderMessage::SetToolControl { enabled: false },
        FinderMessage::SetDynamicWallpaper {
            enabled: true,
            light_path: Some(r"C:\Users\someone\Pictures\dia de sol é.jpg".into()),
            dark_path: Some(r"\\nas\pictures\night.webp".into()),
        },
        FinderMessage::CalendarChanged,
        FinderMessage::SetDesktop { desktop: appearance.desktop },
        FinderMessage::SetIslandLyrics { on: true },
        FinderMessage::CustomIconsChanged,
    ]
}

#[test]
fn what_makos_own_programs_say_gets_through() {
    let name = name();
    let (_server, told) = dock(&name);
    for message in all_there_is_to_say() {
        send_finder_message(&name, &message).unwrap();
        assert_eq!(told.recv_timeout(SOON).unwrap(), message);
    }
}

/// As from Settings with a knob being dragged: nothing is lost, and in order.
#[test]
fn one_message_after_another_is_heard() {
    let name = name();
    let (_server, told) = dock(&name);
    for on in (0..200).map(|nth| nth % 3 == 0) {
        send_finder_message(&name, &FinderMessage::SetIslandLyrics { on }).unwrap();
        assert_eq!(told.recv_timeout(SOON).unwrap(), FinderMessage::SetIslandLyrics { on });
    }
}

/// An app that closes right after its last word still had it heard: it does not go before that.
#[test]
fn whoever_speaks_waits_to_be_heard() {
    let name = name();
    let (hold, held) = channel::<()>();
    let (tell, told) = channel();
    let hear = move |message| {
        let _ = held.recv_timeout(SOON);
        let _ = tell.send(message);
    };
    let _server = DockIpcServer::listen(&name, hear, |_| {}).unwrap();
    while !is_there(&name) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let there = name.clone();
    let sent = std::thread::spawn(move || {
        send_finder_message(&there, &FinderMessage::CalendarChanged).unwrap();
        Instant::now()
    });
    std::thread::sleep(Duration::from_millis(100));
    let heard = Instant::now();
    hold.send(()).unwrap();
    assert!(sent.join().unwrap() >= heard, "it went before it was heard");
    assert_eq!(told.recv_timeout(SOON).unwrap(), FinderMessage::CalendarChanged);
}

/// Another program of the same folder, which is what Mako's own are to the Dock. It closes right
/// after its last word.
#[test]
fn a_program_of_makos_own_is_heard_though_it_closes() {
    let name = name();
    let (_server, told) = dock(&name);
    let said = quiet(Command::new(std::env::current_exe().unwrap()))
        .args(["--exact", "finder_ipc::tests::says_one_thing_and_closes", "--ignored"])
        .env(SPEAKS_ON, &name)
        .status()
        .expect("this program again");
    assert!(said.success());
    assert_eq!(told.recv_timeout(SOON).unwrap(), FinderMessage::CalendarChanged);
}

const SPEAKS_ON: &str = "MAKO_TEST_SPEAKS_ON";

#[test]
#[ignore = "the other end of `a_program_of_makos_own_is_heard_though_it_closes`"]
fn says_one_thing_and_closes() {
    if let Ok(name) = std::env::var(SPEAKS_ON) {
        let sent = send_finder_message(&name, &FinderMessage::CalendarChanged);
        std::process::exit(i32::from(sent.is_err()));
    }
}

/// A Mako that is an administrator hears apps that are not. That is what these tests run as where
/// there is no UAC, as on GitHub; elsewhere both ends have the usual rights.
#[test]
fn an_app_with_the_usual_rights_is_heard() {
    let name = name();
    let (_server, told) = dock(&name);
    let there = name.clone();
    std::thread::spawn(move || {
        go_down_to(WinMediumLabelSid);
        let mut app = open_with(&there, CLIENT_ACCESS).expect("let in");
        app.write_all(b"{\"type\":\"calendar_changed\"}\n").unwrap();
        // SAFETY: Back to the token of the process.
        unsafe { RevertToSelf() }.unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(told.recv_timeout(SOON).unwrap(), FinderMessage::CalendarChanged);
}

/// Without a window, and with nothing to say on this one's.
fn quiet(mut program: Command) -> Command {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    program
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    program
}

/// One of the user's that is not Mako's, with the pipe open and nothing to say: it is let go
/// before a word of it is waited for.
#[test]
fn another_program_is_turned_away_at_once() {
    let (name, stop) = (name(), Stop::new().unwrap());
    let mut listener = Listener::<FinderMessage>::create(&name, &stop, |_| {}).unwrap();
    let mut stranger = quiet(Command::new("cmd.exe"))
        .raw_arg(format!("/d /c set /p said=<{name}"))
        .spawn()
        .expect("cmd.exe");
    // It is waited for here only until it opens the pipe: a silent one that may speak is `Nobody`.
    let turn = listener.next(Some(Instant::now() + SOON));
    drop(listener);
    let _ = stranger.wait();
    assert_eq!(turn, Turn::Refused(Refusal::NotAllowed));
}

#[test]
fn one_that_says_nothing_holds_nobody_up_for_long() {
    let name = name();
    let (_server, told) = dock(&name);
    let silent = open_with(&name, CLIENT_ACCESS).unwrap();
    let (there, began) = (name.clone(), Instant::now());
    let next =
        std::thread::spawn(move || send_finder_message(&there, &FinderMessage::CalendarChanged));
    let heard = told.recv_timeout(SOON);
    let took = began.elapsed();
    // Before anything can fail: whoever waits for it is let go.
    drop(silent);
    assert_eq!(heard.expect("the silent one kept it"), FinderMessage::CalendarChanged);
    assert!(took < Duration::from_secs(4), "it waited {took:?}");
    next.join().unwrap().unwrap();
}

#[test]
fn it_stops_at_once_whoever_is_on_the_line() {
    let name = name();
    let (server, _told) = dock(&name);
    let silent = open_with(&name, CLIENT_ACCESS).unwrap();
    // It is by then being listened to.
    std::thread::sleep(Duration::from_millis(50));
    let (tell, stopped) = channel();
    let stopping = std::thread::spawn(move || {
        drop(server);
        let _ = tell.send(());
    });
    let at_once = stopped.recv_timeout(AT_ONCE).is_ok();
    drop(silent);
    stopping.join().unwrap();
    assert!(at_once, "a client that says nothing kept it");
    assert!(send_finder_message(&name, &FinderMessage::CalendarChanged).is_err());
}

/// By the network, even from this computer: the share of its own pipes.
#[test]
fn nobody_comes_through_the_network() {
    let name = name();
    let (_server, told) = dock(&name);
    let remote = name.replace(r"\\.\", r"\\localhost\");
    if let Ok(mut opened) = open_with(&remote, CLIENT_ACCESS) {
        let _ = opened.write_all(b"{\"type\":\"calendar_changed\"}\n");
        drop(opened);
        assert_eq!(told.recv_timeout(AT_ONCE).ok(), None, "it was heard");
        panic!("it was let in");
    }
    send_finder_message(&name, &FinderMessage::CalendarChanged).unwrap();
    assert_eq!(told.recv_timeout(SOON).unwrap(), FinderMessage::CalendarChanged);
}

/// Windows turns a program in a sandbox away, also one that would only read and say nothing.
#[test]
fn a_sandbox_is_turned_away() {
    const GENERIC_READ: u32 = 0x8000_0000;
    let name = name();
    let (_server, told) = dock(&name);
    let there = name.clone();
    let opened = std::thread::spawn(move || {
        go_down_to(WinLowLabelSid);
        let opened = [CLIENT_ACCESS, GENERIC_READ, 0x0010_0002]
            .map(|access| open_with(&there, access).map_err(|error| error.raw_os_error()).err());
        // SAFETY: Back to the token of the process.
        unsafe { RevertToSelf() }.unwrap();
        opened
    });
    assert_eq!(opened.join().unwrap(), [Some(Some(ERROR_ACCESS_DENIED)); 3]);
    assert!(told.try_recv().is_err());
}

/// None of it reaches the Dock, and the next one is served all the same.
#[test]
fn what_is_too_long_or_malformed_does_not_get_through() {
    let name = name();
    let (_server, told) = dock(&name);
    let padded = [&b"{\"type\":\"calendar_changed\""[..], &vec![b' '; 70 * 1024], b"}\n"].concat();
    let device = br#"{"type":"set_dynamic_wallpaper","enabled":true,"light_path":"\\\\.\\pipe\\x"}"#;
    for bytes in [
        &padded[..],
        &[&device[..], b"\n"].concat(),
        b"{\"type\":\"calendar_changed\"}\n{\"type\":\"set_run_as_admin\",\"enabled\":true}\n",
        b"[\"calendar_changed\"]\n",
        b"{\"type\":\"calendar_changed\"\n",
        b"{\"type\":\"run\",\"path\":\"C:\\\\x.exe\"}\n",
        b"\xff\xfe\0\0\n",
        b"\n",
    ] {
        let mut stream = open_with(&name, CLIENT_ACCESS).unwrap();
        // One far too long is let go before all of it is read.
        let _ = stream.write_all(bytes);
        drop(stream);
        let heard = told.recv_timeout(Duration::from_millis(50)).ok();
        assert_eq!(heard, None, "{}", String::from_utf8_lossy(&bytes[..bytes.len().min(80)]));
    }
    send_finder_message(&name, &FinderMessage::CalendarChanged).unwrap();
    assert_eq!(told.recv_timeout(SOON).unwrap(), FinderMessage::CalendarChanged);
}

/// The one before may still be on its way out as the next starts.
#[test]
fn a_dock_whose_name_is_taken_waits_for_it() {
    let name = name();
    let (first, before) = dock(&name);
    let (_second, after) = dock(&name);
    send_finder_message(&name, &FinderMessage::CalendarChanged).unwrap();
    assert_eq!(before.recv_timeout(SOON).unwrap(), FinderMessage::CalendarChanged);
    drop(first);
    let until = Instant::now() + SOON;
    while send_finder_message(&name, &FinderMessage::CustomIconsChanged).is_err() {
        assert!(Instant::now() < until, "the second never came");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(after.recv_timeout(SOON).unwrap(), FinderMessage::CustomIconsChanged);
}

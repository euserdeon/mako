//! Who gets through to Mako's programs, and with what. Every pipe here has a name of its own: the
//! ones of the Mako that may be running are never opened.

use std::fmt::Debug;
use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use shell_core::Appearance;
use shell_ipc::control::{CLIENT_ACCESS, Refusal};
use shell_ipc::{
    IpcError, encode_line, send_activity_message, send_calendar_message, send_desktop_message,
    send_dock_message, send_finder_message, send_notes_message, send_settings_message,
    send_space_message,
};
use windows::Win32::Security::{RevertToSelf, WinLowLabelSid, WinMediumLabelSid};

use super::*;
use crate::control::tests::{ERROR_ACCESS_DENIED, SOON, go_down_to, open_with};

/// More than anything here takes, and less than a client that says nothing is waited for.
const AT_ONCE: Duration = Duration::from_millis(1500);

/// A pipe name nobody else has.
fn name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nth = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(r"\\.\pipe\mako-ipc-test-{}-{nth}", std::process::id())
}

/// What one of Mako's programs is told, and how the others say it.
trait Told: Message + Debug + PartialEq + Send + 'static {
    /// The longest there is, which is also the one said most often.
    fn look() -> Self;
    fn line(&self) -> String;
    fn say(&self, name: &str) -> Result<(), IpcError>;
}

macro_rules! told {
    ($($message:ident: $look:ident, $send:expr;)*) => {
        $(impl Told for $message {
            fn look() -> Self {
                Self::$look { appearance: Appearance::default() }
            }

            fn line(&self) -> String {
                encode_line(self).unwrap()
            }

            fn say(&self, name: &str) -> Result<(), IpcError> {
                $send(name, self)
            }
        })*

        /// Runs `$test` for each of Mako's pipes, all at the same time.
        macro_rules! on_every_pipe {
            ($test:ident) => {
                std::thread::scope(|all| {
                    $(std::thread::Builder::new()
                        .name(<$message>::PIPE.into())
                        .spawn_scoped(all, $test::<$message>)
                        .unwrap();)*
                })
            };
        }
    };
}

told! {
    FinderMessage: AppearancePreview, send_finder_message;
    DockMessage: AppearanceChanged, |name, message| send_dock_message(name, message).map(|_| ());
    SettingsMessage: AppearanceChanged, send_settings_message;
    DesktopMessage: AppearanceChanged, send_desktop_message;
    CalendarMessage: AppearanceChanged, send_calendar_message;
    NotesMessage: AppearanceChanged, send_notes_message;
    ActivityMessage: AppearanceChanged, send_activity_message;
    SpaceMessage: AppearanceChanged, send_space_message;
}

/// The end of the program that is told, and what it hears.
fn listening<T: Told>(name: &str) -> (PipeListener, Receiver<T>) {
    let (tell, told) = channel();
    let listener = PipeListener::start(name, hand_over(tell, || {}), |_| {}).expect("a listener");
    // It makes its pipe on a thread of its own.
    let until = Instant::now() + SOON;
    while !is_there(name) {
        assert!(Instant::now() < until, "no pipe");
        std::thread::sleep(Duration::from_millis(1));
    }
    (listener, told)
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
        FinderMessage::ClearClipboard,
        FinderMessage::ShowClipboard,
        FinderMessage::AddFolder { path: r"C:\Users\someone\Fotos é".into() },
    ]
}

#[test]
fn what_makos_own_programs_say_gets_through() {
    let name = name();
    let (_listener, told) = listening::<FinderMessage>(&name);
    for message in all_there_is_to_say() {
        send_finder_message(&name, &message).unwrap();
        assert_eq!(told.recv_timeout(SOON).unwrap(), message);
    }
}

/// As from Settings with a knob being dragged: nothing is lost, and in order.
#[test]
fn one_message_after_another_is_heard() {
    let name = name();
    let (_listener, told) = listening::<FinderMessage>(&name);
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
    let hear = move |message: CalendarMessage| {
        let _ = held.recv_timeout(SOON);
        let _ = tell.send(message);
    };
    let _listener = PipeListener::start(&name, hear, |_| {}).unwrap();
    while !is_there(&name) {
        std::thread::sleep(Duration::from_millis(1));
    }
    let there = name.clone();
    let sent = std::thread::spawn(move || {
        send_calendar_message(&there, &CalendarMessage::Focus).unwrap();
        Instant::now()
    });
    std::thread::sleep(Duration::from_millis(100));
    let heard = Instant::now();
    hold.send(()).unwrap();
    assert!(sent.join().unwrap() >= heard, "it went before it was heard");
    assert_eq!(told.recv_timeout(SOON).unwrap(), CalendarMessage::Focus);
}

const SPEAKS_ON: &str = "MAKO_TEST_SPEAKS_ON";

/// The pipe of `T` among those a program speaks on.
fn one_of<T: Told>(names: &str) -> String {
    format!("{names}-{}", T::PIPE)
}

/// Another program, which says one thing on each of the pipes `names` and closes right after its
/// last word.
#[test]
#[ignore = "the other end of `who_is_heard_on_which_pipe`"]
fn says_one_thing_on_each_and_closes() {
    fn say_it<T: Told>() {
        let names = std::env::var(SPEAKS_ON).unwrap();
        // Who is turned away may see it as an error, or not: it is the other end that knows.
        let _ = T::look().say(&one_of::<T>(&names));
    }
    if std::env::var_os(SPEAKS_ON).is_some() {
        on_every_pipe!(say_it);
        std::process::exit(0);
    }
}

/// Who is heard on each pipe: a program of Mako's own folder on all; one of another folder, as a
/// second start of another copy of Mako is, on those that take it from anybody of the user's.
#[test]
fn who_is_heard_on_which_pipe() {
    fn heard<T: Told>(names: &str, from_mako: bool) {
        let expected = from_mako || !T::FROM_MAKO;
        let (listener, told) = listening::<T>(&one_of::<T>(names));
        HEARD.with_borrow_mut(|all| {
            all.push(Box::new(move || {
                let said = told.recv_timeout(if expected { SOON } else { Duration::ZERO }).ok();
                assert_eq!(said, expected.then(T::look), "{}, from Mako: {from_mako}", T::PIPE);
                drop(listener);
            }));
        });
    }
    thread_local! {
        static HEARD: std::cell::RefCell<Vec<Box<dyn FnOnce()>>> = const {
            std::cell::RefCell::new(Vec::new())
        };
    }
    let own = std::env::current_exe().unwrap();
    let elsewhere = own.with_file_name(format!("elsewhere-{}", std::process::id()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let stranger = elsewhere.join("stranger.exe");
    std::fs::hard_link(&own, &stranger).unwrap();
    let speaks = |exe: &Path, from_mako| {
        let names = name();
        heard::<FinderMessage>(&names, from_mako);
        heard::<DockMessage>(&names, from_mako);
        heard::<SettingsMessage>(&names, from_mako);
        heard::<DesktopMessage>(&names, from_mako);
        heard::<CalendarMessage>(&names, from_mako);
        heard::<NotesMessage>(&names, from_mako);
        heard::<ActivityMessage>(&names, from_mako);
        heard::<SpaceMessage>(&names, from_mako);
        let said = quiet(Command::new(exe))
            .args(["--exact", "finder_ipc::tests::says_one_thing_on_each_and_closes", "--ignored"])
            .env(SPEAKS_ON, &names)
            .status();
        (said, HEARD.take())
    };
    let told = [speaks(&own, true), speaks(&stranger, false)];
    // Before anything can fail.
    let _ = std::fs::remove_dir_all(&elsewhere);
    for (said, heard) in told {
        assert!(said.expect("this program again").success());
        heard.into_iter().for_each(|check| check());
    }
}

/// What the Dock is, what is said of it, and what only Mako has a word for.
#[test]
fn three_pipes_are_for_makos_own_programs() {
    fn pipe<T: Message>() -> (&'static str, bool) {
        (T::PIPE, T::FROM_MAKO)
    }
    let pipes = [
        pipe::<FinderMessage>(),
        pipe::<SettingsMessage>(),
        pipe::<DesktopMessage>(),
        pipe::<DockMessage>(),
        pipe::<CalendarMessage>(),
        pipe::<NotesMessage>(),
        pipe::<ActivityMessage>(),
        pipe::<SpaceMessage>(),
    ];
    let strict: Vec<_> = pipes.iter().filter(|pipe| pipe.1).map(|pipe| pipe.0).collect();
    assert_eq!(strict, ["dock", "settings", "desktop"]);
}

/// Mako as an administrator and its apps not: whoever has the usual rights is heard. That is what
/// these tests run as where there is no UAC, as on GitHub; elsewhere both ends have the usual ones.
#[test]
fn an_app_with_the_usual_rights_is_heard() {
    fn heard<T: Told>() {
        let name = name();
        let (_listener, told) = listening::<T>(&name);
        std::thread::scope(|app| {
            app.spawn(|| {
                go_down_to(WinMediumLabelSid);
                let mut app = open_with(&name, CLIENT_ACCESS).expect("let in");
                app.write_all(T::look().line().as_bytes()).unwrap();
                // SAFETY: Back to the token of the process.
                unsafe { RevertToSelf() }.unwrap();
            });
        });
        assert_eq!(told.recv_timeout(SOON).unwrap(), T::look());
    }
    on_every_pipe!(heard);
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

/// One of the user's that is not Mako's, with the pipe open and nothing to say, where only Mako's
/// own may speak: it is let go before a word of it is waited for.
#[test]
fn another_program_is_turned_away_at_once() {
    fn turned_away<T: Told>() {
        if !T::FROM_MAKO {
            return;
        }
        let (name, stop) = (name(), Stop::new().unwrap());
        let mut listener = Listener::<T>::create(&name, &stop, |_| {}).unwrap();
        let mut stranger = quiet(Command::new("cmd.exe"))
            .raw_arg(format!("/d /c set /p said=<{name}"))
            .spawn()
            .expect("cmd.exe");
        // It is waited for here only until it opens the pipe: a silent one that may speak is
        // `Nobody`.
        let turn = listener.next(Some(Instant::now() + SOON));
        drop(listener);
        let _ = stranger.wait();
        assert_eq!(turn, Turn::Refused(Refusal::NotAllowed), "{}", T::PIPE);
    }
    on_every_pipe!(turned_away);
}

#[test]
fn one_that_says_nothing_holds_nobody_up_for_long() {
    fn held<T: Told>() {
        let name = name();
        let (_listener, told) = listening::<T>(&name);
        let silent = open_with(&name, CLIENT_ACCESS).unwrap();
        let (there, began) = (name.clone(), Instant::now());
        let next = std::thread::spawn(move || T::look().say(&there));
        let heard = told.recv_timeout(SOON);
        let took = began.elapsed();
        // Before anything can fail: whoever waits for it is let go.
        drop(silent);
        assert_eq!(heard.expect("the silent one kept it"), T::look());
        assert!(took < Duration::from_secs(4), "it waited {took:?}");
        next.join().unwrap().unwrap();
    }
    on_every_pipe!(held);
}

/// Whether `listener` is gone at once.
fn stops_at_once(listener: PipeListener) -> bool {
    let (tell, stopped) = channel();
    std::thread::spawn(move || {
        drop(listener);
        let _ = tell.send(());
    });
    stopped.recv_timeout(AT_ONCE).is_ok()
}

#[test]
fn it_stops_at_once_whoever_is_on_the_line() {
    fn stops<T: Told>() {
        let name = name();
        let (listener, _told) = listening::<T>(&name);
        let silent = open_with(&name, CLIENT_ACCESS).unwrap();
        // It is by then being listened to.
        std::thread::sleep(Duration::from_millis(50));
        assert!(stops_at_once(listener), "a client that says nothing kept it");
        drop(silent);
        assert!(T::look().say(&name).is_err_and(|error| error.is_nobody()));
    }
    on_every_pipe!(stops);
}

#[test]
fn a_ping_is_answered_and_told_to_nobody() {
    let name = name();
    let (listener, told) = listening::<DockMessage>(&name);
    let answer = send_dock_message(&name, &DockMessage::Ping).unwrap();
    assert_eq!(answer, Some(FinderMessage::Pong));
    assert_eq!(send_dock_message(&name, &DockMessage::FocusWindow).unwrap(), None);
    assert_eq!(told.recv_timeout(SOON).unwrap(), DockMessage::FocusWindow);
    assert!(told.try_recv().is_err());

    // One that asks and does not stay for the answer keeps nobody either.
    let mut asks = open_with(&name, CLIENT_ACCESS).unwrap();
    asks.write_all(b"{\"type\":\"ping\"}\n").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(stops_at_once(listener), "it waited for its answer to be read");
}

/// By the network, even from this computer: the share of its own pipes.
#[test]
fn nobody_comes_through_the_network() {
    fn stays_out<T: Told>() {
        let name = name();
        let (_listener, told) = listening::<T>(&name);
        let remote = name.replace(r"\\.\", r"\\localhost\");
        if let Ok(mut opened) = open_with(&remote, CLIENT_ACCESS) {
            let _ = opened.write_all(T::look().line().as_bytes());
            drop(opened);
            assert_eq!(told.recv_timeout(AT_ONCE).ok(), None, "it was heard");
            panic!("it was let in");
        }
        T::look().say(&name).unwrap();
        assert_eq!(told.recv_timeout(SOON).unwrap(), T::look());
    }
    on_every_pipe!(stays_out);
}

/// Windows turns a program in a sandbox away, also one that would only read and say nothing.
#[test]
fn a_sandbox_is_turned_away() {
    fn turned_away<T: Told>() {
        const GENERIC_READ: u32 = 0x8000_0000;
        let name = name();
        let (_listener, told) = listening::<T>(&name);
        let there = name.clone();
        let opened = std::thread::spawn(move || {
            go_down_to(WinLowLabelSid);
            let opened = [CLIENT_ACCESS, GENERIC_READ, 0x0010_0002].map(|access| {
                open_with(&there, access).map_err(|error| error.raw_os_error()).err()
            });
            // SAFETY: Back to the token of the process.
            unsafe { RevertToSelf() }.unwrap();
            opened
        });
        assert_eq!(opened.join().unwrap(), [Some(Some(ERROR_ACCESS_DENIED)); 3]);
        assert!(told.try_recv().is_err());
    }
    on_every_pipe!(turned_away);
}

/// None of it reaches the program, and the next one is served all the same.
#[test]
fn what_is_too_long_or_malformed_does_not_get_through() {
    fn stays_out<T: Told>() {
        let name = name();
        let (_listener, told) = listening::<T>(&name);
        let line = T::look().line();
        let object = line.trim_end();
        let open = object.strip_suffix('}').unwrap();
        let device =
            r#"{"type":"set_dynamic_wallpaper","enabled":true,"light_path":"\\\\.\\pipe\\x"}"#;
        for bytes in [
            format!("{open}{}}}\n", " ".repeat(70 * 1024)).as_bytes(),
            format!("{device}\n").as_bytes(),
            format!("{line}{line}").as_bytes(),
            format!("[{object}]\n").as_bytes(),
            format!("{open}\n").as_bytes(),
            b"{\"type\":\"run\",\"path\":\"C:\\\\x.exe\"}\n",
            b"\xff\xfe\0\0\n",
            b"\n",
        ] {
            let mut stream = open_with(&name, CLIENT_ACCESS).unwrap();
            // One far too long is let go before all of it is read.
            let _ = stream.write_all(bytes);
            drop(stream);
            let heard = told.recv_timeout(Duration::from_millis(50)).ok();
            let said = String::from_utf8_lossy(&bytes[..bytes.len().min(80)]);
            assert_eq!(heard, None, "{}: {said}", T::PIPE);
        }
        T::look().say(&name).unwrap();
        assert_eq!(told.recv_timeout(SOON).unwrap(), T::look());
    }
    on_every_pipe!(stays_out);
}

/// The one before may still be on its way out as the next starts.
#[test]
fn a_program_whose_pipe_is_taken_waits_for_it() {
    let name = name();
    let (first, before) = listening::<NotesMessage>(&name);
    let (_second, after) = listening::<NotesMessage>(&name);
    send_notes_message(&name, &NotesMessage::Focus).unwrap();
    assert_eq!(before.recv_timeout(SOON).unwrap(), NotesMessage::Focus);
    drop(first);
    let again = NotesMessage::ReloadData;
    shell_ipc::once_it_listens(SOON, || send_notes_message(&name, &again)).unwrap();
    assert_eq!(after.recv_timeout(SOON).unwrap(), again);
}

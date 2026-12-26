//! Who gets through to the shell, and with what. Every pipe here has a name of its own: the one of
//! the Mako that may be running is never opened.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::sync::atomic::AtomicU32;
use std::sync::mpsc::{Receiver, channel};
use std::sync::Arc;

use shell_ipc::control::{CLIENT_ACCESS, MAX_COMMAND_BYTES, WindowAction, ask_control};
use windows::Win32::Foundation::{HANDLE, WIN32_ERROR};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    CreateWellKnownSid, DACL_SECURITY_INFORMATION, DuplicateTokenEx, LABEL_SECURITY_INFORMATION,
    OBJECT_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, RevertToSelf, SID_AND_ATTRIBUTES, SecurityImpersonation,
    SetTokenInformation, TOKEN_ALL_ACCESS, TOKEN_DUPLICATE, TOKEN_MANDATORY_LABEL,
    TokenImpersonation, TokenIntegrityLevel, WELL_KNOWN_SID_TYPE, WinLowLabelSid,
};
use windows::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE};
use windows::Win32::System::SystemServices::SE_GROUP_INTEGRITY;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThreadId, OpenProcessToken, SetThreadToken,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::pipe::{MEDIUM, PATIENCE, Who};
use super::*;

pub(crate) const SOON: Duration = Duration::from_secs(10);
pub(crate) const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_PIPE_BUSY: i32 = 231;

/// A pipe name nobody else has.
fn name() -> String {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let nth = NEXT.fetch_add(1, Ordering::Relaxed);
    format!(r"\\.\pipe\mako-control-test-{}-{nth}", std::process::id())
}

/// A server that does what it is told, and says what that was.
fn server(name: &str) -> (ControlServer, Receiver<ControlCommand>) {
    let (tell, told) = channel();
    let server = ControlServer::start_on_pipe(name, move |command| {
        let _ = tell.send(command);
        ControlReply::Done
    });
    (server.expect("a pipe"), told)
}

pub(crate) fn open_with(name: &str, access: u32) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).access_mode(access);
    let until = Instant::now() + SOON;
    loop {
        match options.open(name) {
            Err(error)
                if error.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < until =>
            {
                std::thread::sleep(Duration::from_millis(5));
            }
            opened => return opened,
        }
    }
}

/// What the server answers to `bytes`, sent as they are.
fn said_to(name: &str, bytes: &[u8]) -> ControlReply {
    let mut stream = open_with(name, CLIENT_ACCESS).expect("open");
    // One far too long is answered before all of it is read.
    let _ = stream.write_all(bytes);
    let mut reply = String::new();
    BufReader::new(stream).read_line(&mut reply).expect("an answer");
    serde_json::from_str(&reply).expect("one of ours")
}

fn refused(why: Refusal) -> ControlReply {
    ControlReply::Refused { why }
}

#[test]
fn a_command_on_the_list_gets_through_and_is_answered() {
    let name = name();
    let (_server, told) = server(&name);
    let command = ControlCommand::Window { action: WindowAction::Activate, hwnd: 7 };
    assert_eq!(ask_control(&name, command, SOON).unwrap(), ControlReply::Done);
    assert_eq!(told.recv_timeout(SOON).unwrap(), command);
    // And the next.
    let command = ControlCommand::Status {};
    assert_eq!(ask_control(&name, command, SOON).unwrap(), ControlReply::Done);
    assert_eq!(told.recv_timeout(SOON).unwrap(), command);
}

/// None of it reaches what does the commands, and the next client is served all the same.
#[test]
fn what_is_unknown_too_long_or_malformed_does_not_get_through() {
    let name = name();
    let (_server, told) = server(&name);
    let mut long = vec![b' '; 64 * 1024];
    long[0] = b'{';
    long.push(b'\n');
    let padded = format!("{{\"type\":\"quit\"}}{}\n", " ".repeat(MAX_COMMAND_BYTES));
    for (bytes, why) in [
        (&br#"{"type":"run","path":"C:\\Windows\\notepad.exe"}"#[..], Refusal::Unknown),
        (br#"{"type":"set_run_as_admin","enabled":true}"#, Refusal::Unknown),
        (br#"{"type":"quit","exe":"other.exe"}"#, Refusal::Malformed),
        (br#"{"type":"restart","args":["--config","x"]}"#, Refusal::Malformed),
        (br#"{"type":"calculator","open":true,"expr":"1+1"}"#, Refusal::Malformed),
        (br#"{"type":"calculator","path":"x"}"#, Refusal::Malformed),
        (br#"["quit"]"#, Refusal::Malformed),
        (br#""quit""#, Refusal::Malformed),
        (br#"{"type":"quit""#, Refusal::Malformed),
        (b"\0\0\0\0", Refusal::Malformed),
        (b"\xff\xfe{\0", Refusal::Malformed),
        (br#"{"type":"trace","seconds":61}"#, Refusal::OutOfRange),
        (br#"{"type":"window","action":"activate","hwnd":0}"#, Refusal::OutOfRange),
    ] {
        let line = [bytes, b"\n"].concat();
        assert_eq!(said_to(&name, &line), refused(why), "{}", String::from_utf8_lossy(bytes));
    }
    assert_eq!(said_to(&name, &long), refused(Refusal::TooLong));
    assert_eq!(said_to(&name, padded.as_bytes()), refused(Refusal::TooLong));
    assert!(told.try_recv().is_err(), "one of them got through");
    assert_eq!(said_to(&name, b"{\"type\":\"quit\"}\n"), ControlReply::Done);
    assert_eq!(told.recv_timeout(SOON).unwrap(), ControlCommand::Quit {});
}

/// Two lines at once are not two commands.
#[test]
fn one_client_asks_one_thing() {
    let name = name();
    let (_server, told) = server(&name);
    let both = b"{\"type\":\"status\"}\n{\"type\":\"quit\"}\n";
    assert_eq!(said_to(&name, both), refused(Refusal::Malformed));
    let mut stream = open_with(&name, CLIENT_ACCESS).unwrap();
    stream.write_all(b"{\"type\":\"status\"}\n").unwrap();
    let mut reply = [0u8; 256];
    assert!(stream.read(&mut reply).unwrap() > 0);
    let _ = stream.write_all(b"{\"type\":\"quit\"}\n");
    drop(stream);
    assert_eq!(told.recv_timeout(SOON).unwrap(), ControlCommand::Status {});
    assert!(told.recv_timeout(Duration::from_millis(200)).is_err());
}

/// One that opens it before the shell is waiting is heard, not let go.
#[test]
fn a_client_that_is_early_is_heard() {
    let (name, stop) = (name(), Stop::new().unwrap());
    let mut listener = Listener::create(&name, &stop, |_| {}).unwrap();
    for _ in 0..2 {
        let mut early = open_with(&name, CLIENT_ACCESS).unwrap();
        early.write_all(b"{\"type\":\"status\"}\n").unwrap();
        assert_eq!(listener.next(None), Turn::Asked(ControlCommand::Status {}));
        drop(early);
        // Nobody else comes, and the wait for them runs out before the next one does.
        let soon = Instant::now() + Duration::from_millis(5);
        assert_eq!(listener.next(Some(soon)), Turn::Nobody);
    }
}

#[test]
fn a_client_that_says_nothing_holds_nobody_up_for_long() {
    let name = name();
    let (_server, told) = server(&name);
    let silent = open_with(&name, CLIENT_ACCESS).unwrap();
    let began = Instant::now();
    assert_eq!(ask_control(&name, ControlCommand::Status {}, SOON).unwrap(), ControlReply::Done);
    assert!(began.elapsed() < PATIENCE * 2, "it waited {:?}", began.elapsed());
    drop(silent);
    // One that leaves halfway through.
    let mut halfway = open_with(&name, CLIENT_ACCESS).unwrap();
    halfway.write_all(b"{\"type\":").unwrap();
    drop(halfway);
    assert_eq!(ask_control(&name, ControlCommand::Status {}, SOON).unwrap(), ControlReply::Done);
    assert_eq!(told.try_iter().count(), 2);
}

#[test]
fn it_stops_at_once_whoever_is_on_the_line() {
    for opens in [false, true] {
        let name = name();
        let (server, _told) = server(&name);
        let client = opens.then(|| open_with(&name, CLIENT_ACCESS).unwrap());
        let began = Instant::now();
        drop(server);
        assert!(began.elapsed() < Duration::from_secs(1), "with a client: {opens}");
        drop(client);
        assert!(!std::path::Path::new(&name).exists());
        let gone = ask_control(&name, ControlCommand::Status {}, SOON);
        assert!(gone.is_err(), "with it off there is nothing to ask");
    }
}

/// By the network, even from this computer: the share of its own pipes.
#[test]
fn nobody_comes_through_the_network() {
    let name = name();
    let (_server, told) = server(&name);
    let remote = name.replace(r"\\.\", r"\\localhost\");
    assert!(open_with(&remote, CLIENT_ACCESS).is_err());
    assert!(told.try_recv().is_err());
    assert_eq!(ask_control(&name, ControlCommand::Status {}, SOON).unwrap(), ControlReply::Done);
}

/// Windows turns a program in a sandbox away before a byte of it is read.
#[test]
fn a_sandbox_is_turned_away() {
    let name = name();
    let (_server, told) = server(&name);
    let there = name.clone();
    let opened = std::thread::spawn(move || {
        go_down_to(WinLowLabelSid);
        let opened = [CLIENT_ACCESS, 0x0012_0089, 0x0010_0002]
            .map(|access| open_with(&there, access).map_err(|error| error.raw_os_error()));
        // SAFETY: Back to the token of the process.
        unsafe { RevertToSelf() }.unwrap();
        opened
    });
    for opened in opened.join().unwrap() {
        assert_eq!(opened.err(), Some(Some(ERROR_ACCESS_DENIED)));
    }
    assert!(told.try_recv().is_err());
}

/// This thread goes on with less integrity: `WinLowLabelSid` is that of a program in a sandbox.
pub(crate) fn go_down_to(integrity: WELL_KNOWN_SID_TYPE) {
    let mut token = HANDLE::default();
    let mut low = HANDLE::default();
    let mut sid = [0u32; 17];
    let mut size = size_of_val(&sid) as u32;
    // SAFETY: Our own token is copied, and the copy lowered; every buffer outlives its call.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE, &raw mut token).unwrap();
        let token = Owned(token);
        DuplicateTokenEx(
            token.0,
            TOKEN_ALL_ACCESS,
            None,
            SecurityImpersonation,
            TokenImpersonation,
            &raw mut low,
        )
        .unwrap();
        let low = Owned(low);
        let place = PSID(sid.as_mut_ptr().cast());
        CreateWellKnownSid(integrity, None, Some(place), &raw mut size).unwrap();
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES { Sid: place, Attributes: SE_GROUP_INTEGRITY as u32 },
        };
        SetTokenInformation(
            low.0,
            TokenIntegrityLevel,
            (&raw const label).cast(),
            size_of_val(&label) as u32 + size,
        )
        .unwrap();
        SetThreadToken(None, Some(low.0)).unwrap();
    }
}

/// Nobody can stand beside it and be taken for Mako, nor be there first without it knowing.
#[test]
fn there_is_one_pipe_of_the_name() {
    let name = name();
    let (_server, _told) = server(&name);
    let again = ControlServer::start_on_pipe(&name, |_| ControlReply::Done);
    assert!(again.is_none());
    let wide = crate::tracker::to_wide_null(&name);
    // SAFETY: A name that ends in NUL.
    let beside = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE,
            2,
            64,
            64,
            0,
            None,
        )
    };
    assert!(beside.is_invalid());
    // What it takes to make another (`GENERIC_WRITE` has it) is more than a client is given.
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const WRITE_DAC: u32 = 0x0004_0000;
    for access in [GENERIC_WRITE, CLIENT_ACCESS | WRITE_DAC] {
        let opened = open_with(&name, access).map_err(|error| error.raw_os_error());
        assert_eq!(opened.err(), Some(Some(ERROR_ACCESS_DENIED)), "{access:#x}");
    }
}

/// `what` of `rights` as Windows writes it down; frees them.
///
/// # Safety
/// `rights` are an allocation of Windows' that nobody else frees.
unsafe fn written(rights: PSECURITY_DESCRIPTOR, what: OBJECT_SECURITY_INFORMATION) -> String {
    let mut said = PWSTR::null();
    // SAFETY: Both are allocations of Windows', copied and freed.
    unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            rights,
            SDDL_REVISION_1,
            what,
            &raw mut said,
            None,
        )
        .unwrap();
        let text = said.to_string().unwrap();
        LocalFree(Some(HLOCAL(said.0.cast())));
        LocalFree(Some(HLOCAL(rights.0)));
        text
    }
}

/// As Windows has it: this user and no other, not from the network, nothing below the usual rights.
#[test]
fn only_this_user_is_let_in() {
    let stop = Stop::new().unwrap();
    let listener = Listener::<ControlCommand>::create(&name(), &stop, |_| {}).unwrap();
    let mut rights = PSECURITY_DESCRIPTOR::default();
    let what = DACL_SECURITY_INFORMATION | LABEL_SECURITY_INFORMATION;
    // SAFETY: Windows' own allocation, which `written` frees.
    let said = unsafe {
        let read = GetSecurityInfo(
            listener.handle(),
            SE_KERNEL_OBJECT,
            what,
            None,
            None,
            None,
            None,
            Some(&raw mut rights),
        );
        assert_eq!(read, WIN32_ERROR(0));
        written(rights, what)
    };
    // Some accounts have a short name there: the administrator Windows comes with is `LA`.
    let user = crate::settings::user_profile::current_user_sid_string().unwrap();
    let rule = HSTRING::from(format!("D:(A;;0x12008b;;;{user})"));
    let mut wanted = PSECURITY_DESCRIPTOR::default();
    // SAFETY: As above.
    let wanted = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &rule,
            SDDL_REVISION_1,
            &raw mut wanted,
            None,
        )
        .unwrap();
        written(wanted, DACL_SECURITY_INFORMATION)
    };
    let rule = wanted.trim_start_matches("D:");
    assert!(said.starts_with("D:P"), "nothing inherited: {said}");
    assert!(said.contains(";;;NU)"), "{said}");
    assert!(said.contains("(ML;;NWNR;;;ME)"), "{said}");
    assert!(said.contains("(A;;RC;;;OW)"), "its owner may read this, and no more: {said}");
    assert_eq!(said.matches("(A;").count(), 2, "one other is let in: {said}");
    assert!(rule.starts_with("(A;;0x12008b;;;") && said.contains(rule), "{rule} of {said}");
}

#[test]
fn a_client_is_the_same_user_in_the_same_session_with_the_usual_rights() {
    let shell = Who { user: vec![1, 2, 3], session: 1, integrity: 0x3000, sandboxed: false };
    let app = Who { integrity: MEDIUM, ..shell.clone() };
    assert!(app.may_ask(&shell), "an app may ask a shell that is an administrator");
    assert!(shell.may_ask(&app));
    for stranger in [
        Who { user: vec![1, 2, 4], ..app.clone() },
        Who { session: 2, ..app.clone() },
        Who { integrity: 0x1000, ..app.clone() },
        Who { sandboxed: true, ..app.clone() },
    ] {
        assert!(!stranger.may_ask(&shell), "{stranger:?}");
    }
    let me = Who::this_process().unwrap();
    assert!(me.user.len() >= 8 && me.may_ask(&me), "{me:?}");
}

// ---- What becomes of a command ------------------------------------------------------------------

#[test]
fn a_command_for_the_dock_waits_for_its_answer() {
    let quit = ControlCommand::MissionControl { open: true };
    let answered = hear(quit, SOON, |request| {
        assert_eq!(request.command, quit);
        assert!(!request.is_late());
        request.answer(refused(Refusal::Unavailable));
        true
    });
    assert_eq!(answered, refused(Refusal::Unavailable));
    let nobody = hear(quit, SOON, |_| false);
    assert_eq!(nobody, refused(Refusal::Unavailable));
}

/// Who asked was told so: it must not happen later, behind their back.
#[test]
fn a_command_the_dock_does_not_take_in_time_is_dropped() {
    let command = ControlCommand::Restart { without_admin: false };
    let (keep, kept) = channel();
    let reply = hear(command, Duration::from_millis(20), |request| keep.send(request).is_ok());
    assert_eq!(reply, refused(Refusal::Busy));
    assert!(kept.recv().unwrap().is_late());
}

#[test]
fn what_only_reads_does_not_wait_for_the_dock() {
    let nobody = |_: ControlRequest| -> bool { panic!("the Dock was asked") };
    let ControlReply::Status(status) = hear(ControlCommand::Status {}, SOON, nobody) else {
        panic!("not a status");
    };
    assert_eq!(status.pid, std::process::id());
    assert!(!status.exe_replaced && status.exe_made_ms > 0, "{status:?}");
    assert!(PathBuf::from(&status.exe).is_file());

    // SAFETY: Reads the number of this thread.
    let me = unsafe { GetCurrentThreadId() };
    let ControlReply::Threads { threads } = hear(ControlCommand::Threads {}, SOON, nobody) else {
        panic!("not the threads");
    };
    assert!(threads.iter().any(|thread| thread.id == me && !thread.name.is_empty()));
    assert!(threads.is_sorted_by_key(|thread| std::cmp::Reverse(thread.cpu_ms)));
}

#[test]
fn the_docks_are_told_apart_and_forgotten_as_they_go() {
    let dock = |x: i32, main: bool| DockState {
        display: ScreenRect::new(x, 0, 100, 100),
        main,
        hidden: false,
        covered: false,
        full_screen: None,
        moving: false,
        silent_ms: 0,
    };
    let (right, main, left) = (DockWord::new(), DockWord::new(), DockWord::new());
    right.say(dock(500, false));
    main.say(dock(0, true));
    left.say(dock(-500, false));
    left.say(DockState { hidden: true, ..dock(-500, false) });
    let places: Vec<(i32, bool)> =
        docks().iter().map(|dock| (dock.display.x, dock.hidden)).collect();
    assert_eq!(places, [(0, false), (-500, true), (500, false)]);
    assert_eq!(display_at(1), Some(ScreenRect::new(-500, 0, 100, 100)));
    assert_eq!(display_at(3), None);
    drop(left);
    assert_eq!(display_at(1), Some(ScreenRect::new(500, 0, 100, 100)));
}

#[test]
fn a_tool_that_goes_leaves_nothing_behind() {
    let now = Instant::now();
    let hold = |hold| ControlCommand::Dock { hold };
    let switcher = |step| ControlCommand::Switcher { step, display: None };
    let mut later = Later::default();
    later.note(ControlCommand::Status {}, now);
    assert_eq!(later.first(), None);

    later.note(hold(DockHold::Hide), now);
    later.note(switcher(SwitcherStep::Open), now);
    assert_eq!(later.first(), Some(now + SWITCHER_FOR));
    // Each step starts its time anew.
    let next = now + SWITCHER_FOR / 2;
    later.note(switcher(SwitcherStep::Next), next);
    assert!(later.due(now + SWITCHER_FOR).is_empty());
    assert_eq!(later.due(next + SWITCHER_FOR), [switcher(SwitcherStep::Close)]);
    assert_eq!(later.due(now + HOLD_FOR), [hold(DockHold::Auto)]);
    assert_eq!(later.first(), None);

    // A tool that does it itself leaves nothing to do.
    later.note(hold(DockHold::Show), now);
    later.note(hold(DockHold::Auto), now);
    later.note(switcher(SwitcherStep::Open), now);
    later.note(switcher(SwitcherStep::Pick), now);
    assert_eq!(later.first(), None);
}

/// A Dock that has no time to be put back is asked until it has.
#[test]
fn a_busy_dock_is_put_back_all_the_same() {
    let mut later = Later::default();
    let now = Instant::now();
    later.note(ControlCommand::Dock { hold: DockHold::Hide }, now);
    let due = now + HOLD_FOR;
    for command in later.due(due) {
        later.again(command, due);
    }
    assert_eq!(later.first(), Some(due + AGAIN_AFTER));
    // Unless a tool has it do something else meanwhile.
    later.note(ControlCommand::Dock { hold: DockHold::Auto }, due);
    assert_eq!(later.first(), None);
}

/// The server itself does it, with nobody asking anything more.
#[test]
fn what_is_due_is_done_with_nobody_on_the_line() {
    let stop = Stop::new().unwrap();
    let mut listener = Listener::<ControlCommand>::create(&name(), &stop, |_| {}).unwrap();
    let began = Instant::now();
    let turn = listener.next(Some(began + Duration::from_millis(60)));
    assert_eq!(turn, Turn::Nobody);
    let waited = began.elapsed();
    // Windows may be back a moment early; the server then waits for what is left.
    assert!(waited >= Duration::from_millis(50) && waited < Duration::from_secs(1), "{waited:?}");
    stop.set();
    assert_eq!(listener.next(None), Turn::Stop);
}

#[test]
fn the_end_of_a_process_is_seen() {
    assert!(!wait_for_exit(std::process::id(), Duration::from_millis(10)));
    let mut child = std::process::Command::new("cmd").args(["/c", "exit"]).spawn().unwrap();
    assert!(wait_for_exit(child.id(), SOON));
    child.wait().unwrap();
}

/// Several at once each get their own answer, whatever order they come in.
#[test]
fn clients_wait_their_turn() {
    let name = Arc::new(name());
    let (_server, told) = server(&name);
    let clients: Vec<_> = (1..=6u64)
        .map(|hwnd| {
            let name = Arc::clone(&name);
            std::thread::spawn(move || {
                let command = ControlCommand::Window { action: WindowAction::Restore, hwnd };
                ask_control(&name, command, SOON).unwrap()
            })
        })
        .collect();
    for client in clients {
        assert_eq!(client.join().unwrap(), ControlReply::Done);
    }
    assert_eq!(told.try_iter().count(), 6);
}

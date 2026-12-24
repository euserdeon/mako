//! The whole way of a copy through Windows' own clipboard, by hand:
//!
//! `cargo test -p platform-windows --lib a_copy_goes_through_windows -- --ignored`
//!
//! It runs again as a process on a window station of its own, which has a clipboard of its own and
//! no screen: what the user copied stays as it was, and nothing is seen.

use std::ffi::c_void;
use std::mem::size_of;
use std::time::{Duration, Instant};

use shell_core::{ClipContents, ClipKind, ClipboardPreferences};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, SendMessageW, WINDOW_EX_STYLE, WM_GETTEXT, WM_PASTE, WS_POPUP,
};
use windows::core::{PCWSTR, PWSTR, w};

use super::board::OpenBoard;
use super::formats::{Format, forms_of, is_private, take, text_of};
use super::picture::tests::{dib, four_dots, with_com};
use super::vault::tests::TestFolder;
use super::{ClipboardHistoryService, Clips, clear_on_disk, put_back};

const STATION: &str = "MAKO_TEST_STATION";
/// The file in which it says what went wrong: it has nowhere to print.
const SAYS: &str = "MAKO_TEST_SAYS";
const ALL_ACCESS: u32 = 0x000F_037F;
const DESKTOP_ACCESS: u32 = 0x000F_01FF;
const UOI_NAME: i32 = 2;

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowStationW(name: PCWSTR, flags: u32, access: u32, who: *const c_void)
    -> *mut c_void;
    fn GetProcessWindowStation() -> *mut c_void;
    fn SetProcessWindowStation(station: *mut c_void) -> i32;
    fn CloseWindowStation(station: *mut c_void) -> i32;
    fn CreateDesktopW(
        name: PCWSTR,
        device: PCWSTR,
        mode: *const c_void,
        flags: u32,
        access: u32,
        who: *const c_void,
    ) -> *mut c_void;
    fn CloseDesktop(desktop: *mut c_void) -> i32;
    fn GetUserObjectInformationW(
        object: *mut c_void,
        what: i32,
        into: *mut c_void,
        size: u32,
        needed: *mut u32,
    ) -> i32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn name_of(station: *mut c_void) -> String {
    let mut name = [0u16; 128];
    let size = size_of::<[u16; 128]>() as u32;
    // SAFETY: Fills a local of the given size.
    let known = unsafe {
        GetUserObjectInformationW(station, UOI_NAME, name.as_mut_ptr().cast(), size, &mut 0)
    };
    assert_ne!(known, 0, "a window station has a name");
    String::from_utf16_lossy(&name).trim_end_matches('\0').to_owned()
}

#[test]
#[ignore = "runs as a process of its own, on a clipboard of its own"]
fn a_copy_goes_through_windows_and_back() {
    if let Ok(station) = std::env::var(STATION) {
        let says = std::env::var(SAYS).unwrap();
        std::panic::set_hook(Box::new(move |info| _ = std::fs::write(&says, info.to_string())));
        // SAFETY: Read-only query.
        let here = name_of(unsafe { GetProcessWindowStation() });
        assert_eq!(here, station, "never on the user's clipboard");
        assert_ne!(here, "WinSta0", "never on the user's clipboard");
        return through_windows();
    }
    let says = std::env::temp_dir().join(format!("mako-clips-says-{}.txt", std::process::id()));
    // SAFETY: The handles live until the process on them is over, and this one is back on its own
    // window station before anything else asks for it.
    unsafe {
        let own = GetProcessWindowStation();
        let station = CreateWindowStationW(PCWSTR::null(), 0, ALL_ACCESS, std::ptr::null());
        assert!(!station.is_null(), "{}", windows::core::Error::from_thread());
        let name = name_of(station);
        assert_ne!(SetProcessWindowStation(station), 0);
        let desk = wide("mako-clips");
        let (none, any) = (PCWSTR::null(), std::ptr::null());
        let desktop =
            CreateDesktopW(PCWSTR(desk.as_ptr()), none, any, 0, DESKTOP_ACCESS, std::ptr::null());
        assert_ne!(SetProcessWindowStation(own), 0);
        assert!(!desktop.is_null(), "{}", windows::core::Error::from_thread());

        let test = std::thread::current().name().expect("a test has a name").to_owned();
        let exe = std::env::current_exe().unwrap();
        let mut line =
            wide(&format!("\"{}\" --exact {test} --ignored --nocapture", exe.display()));
        let mut place = wide(&format!("{name}\\mako-clips"));
        let startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            lpDesktop: PWSTR(place.as_mut_ptr()),
            ..Default::default()
        };
        let mut started = PROCESS_INFORMATION::default();
        std::env::set_var(STATION, &name);
        std::env::set_var(SAYS, &says);
        let line = Some(PWSTR(line.as_mut_ptr()));
        CreateProcessW(
            None,
            line,
            None,
            None,
            true,
            CREATE_NO_WINDOW,
            None,
            None,
            &startup,
            &mut started,
        )
        .unwrap();
        std::env::remove_var(STATION);
        std::env::remove_var(SAYS);
        let ended = WaitForSingleObject(started.hProcess, 60_000) == WAIT_OBJECT_0;
        let mut code = u32::MAX;
        if ended {
            GetExitCodeProcess(started.hProcess, &mut code).unwrap();
        } else {
            let _ = TerminateProcess(started.hProcess, 1);
        }
        let _ = CloseHandle(started.hThread);
        let _ = CloseHandle(started.hProcess);
        CloseDesktop(desktop);
        CloseWindowStation(station);
        let why = std::fs::read_to_string(&says).unwrap_or_default();
        let _ = std::fs::remove_file(&says);
        assert!(ended && code == 0, "ended: {ended}, {code}: {why}");
    }
}

fn until(what: &str, mut is: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is() {
        assert!(start.elapsed() < Duration::from_secs(5), "never: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// An unseen window with a text field's manners, on this thread.
fn field() -> HWND {
    let style = WINDOW_EX_STYLE(0);
    // SAFETY: Creates a window of a class Windows has, and nothing else.
    unsafe {
        CreateWindowExW(style, w!("EDIT"), None, WS_POPUP, 0, 0, 200, 40, None, None, None, None)
    }
    .unwrap()
}

/// Copies as an app does, from the window `app`.
fn copy(app: HWND, forms: &[(Format, Vec<u8>)]) {
    assert!(OpenBoard::open(Some(app)).expect("the clipboard opens").put(forms));
}

/// An app's copy of `contents`, with none of the marks Mako adds to its own.
fn from_app(contents: &ClipContents) -> Vec<(Format, Vec<u8>)> {
    let marks = [Format::FromMako, Format::WindowsHistory, Format::WindowsCloud];
    forms_of(contents, false).into_iter().filter(|(form, _)| !marks.contains(form)).collect()
}

/// What an ordinary text field gets when Ctrl+V reaches it.
fn pasted_in_a_field() -> String {
    let mut text = [0u16; 256];
    let field = field();
    // SAFETY: A window of this thread, gone before the end, that fills a local.
    let len = unsafe {
        SendMessageW(field, WM_PASTE, None, None);
        let into = LPARAM(text.as_mut_ptr() as isize);
        let len = SendMessageW(field, WM_GETTEXT, Some(WPARAM(text.len())), Some(into));
        DestroyWindow(field).unwrap();
        len.0 as usize
    };
    String::from_utf16_lossy(&text[..len])
}

fn through_windows() {
    with_com();
    let folder = TestFolder::new("live");
    // SAFETY: The only thread that reads the environment here is this one.
    unsafe { std::env::set_var("LOCALAPPDATA", &folder.0) };
    let rules = ClipboardPreferences::default();
    let service = ClipboardHistoryService::start(true, rules).expect("it listens");
    let clips = service.clips();
    let app = field();
    let count = |clips: &Clips, n: usize| clips.list().len() == n;

    // A formatted text, a picture, and files.
    let rich = ClipContents {
        text: Some("Olá, mundo".into()),
        html: Some(b"Version:0.9\r\nStartHTML:00000000\r\n<b>Ol\xC3\xA1</b>".to_vec()),
        ..Default::default()
    };
    copy(app, &from_app(&rich));
    until("the text", || count(&clips, 1));
    copy(app, &[(Format::Dib, dib(&four_dots()))]);
    until("the picture", || count(&clips, 2));
    let here = std::env::current_exe().unwrap().display().to_string();
    let files = ClipContents { files: vec![here], ..Default::default() };
    copy(app, &from_app(&files));
    until("the files", || count(&clips, 3));
    let kinds: Vec<ClipKind> = clips.list().iter().map(|clip| clip.kind).collect();
    assert_eq!(kinds, [ClipKind::Files, ClipKind::Image, ClipKind::Text]);
    let id = clips.list()[2].id;
    assert_eq!(clips.contents(id).unwrap(), rich);
    assert!(clips.list()[2].app.is_some(), "it says where it is from");

    // What is marked as nobody's to keep.
    for mark in [Format::Excluded, Format::Ignored, Format::WindowsHistory] {
        let secret = ClipContents { text: Some("hunter2".into()), ..Default::default() };
        let mut forms = from_app(&secret);
        forms.push((mark, vec![0; 4]));
        copy(app, &forms);
        std::thread::sleep(Duration::from_millis(200));
        assert!(count(&clips, 3), "{mark:?} was kept");
        assert!(service.feed().last(9).iter().all(|entry| entry.text != "hunter2"));
    }

    // Chosen again: whole, or only its text, and it is no new copy.
    assert!(put_back(&clips, id, false));
    let board = OpenBoard::open(None).unwrap();
    assert!(is_private(&board), "Windows' own history leaves it alone");
    assert!(super::formats::Board::has(&board, Format::Html));
    assert!(take(&board).is_none());
    drop(board);
    assert_eq!(pasted_in_a_field(), "Olá, mundo");
    assert!(put_back(&clips, id, true));
    let board = OpenBoard::open(None).unwrap();
    assert!(!super::formats::Board::has(&board, Format::Html));
    assert_eq!(text_of(&board).as_deref(), Some("Olá, mundo"));
    drop(board);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(clips.list()[2].id, id, "it stays where it was");

    // It is all there after a restart, and nobody else can read it.
    assert!(clips.pin(id, true));
    drop(clips);
    drop(service);
    let kept = TestFolder(folder.0.join("MakoShell").join("clipboard"));
    let secret: Vec<u8> = "mundo".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(kept.names().len() > 3, "{:?}", kept.names());
    for name in kept.names() {
        let bytes = std::fs::read(kept.0.join(&name)).unwrap();
        let has = |what: &[u8]| bytes.windows(what.len()).any(|part| part == what);
        assert!(!has(b"mundo") && !has(&secret), "{name} can be read");
    }
    let service = ClipboardHistoryService::start(true, rules).expect("it listens again");
    let clips = service.clips();
    until("the ones of before", || count(&clips, 3));
    assert_eq!(clips.contents(id).unwrap(), rich);
    let picture = clips.list().iter().find(|clip| clip.kind == ClipKind::Image).unwrap().id;
    assert!(clips.thumb(picture).is_some());
    drop(clips);
    drop(service);

    // Emptied with no Dock running, then turned off.
    clear_on_disk(rules);
    let service = ClipboardHistoryService::start(true, rules).expect("it listens again");
    let clips = service.clips();
    until("the pinned one", || count(&clips, 1));
    assert_eq!(clips.list()[0].id, id);
    service.set_rules(ClipboardPreferences { win_v: false, ..rules });
    assert!(count(&clips, 0));
    copy(app, &from_app(&rich));
    until("nothing on the disk", || kept.names().is_empty());
    std::thread::sleep(Duration::from_millis(200));
    assert!(count(&clips, 0), "off, it keeps nothing");
}

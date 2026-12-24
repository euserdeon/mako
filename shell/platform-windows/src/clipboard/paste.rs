//! Around the panel of Win+V: where one is typing, which is where it opens, and what is done with
//! the copy that is chosen in it.

use std::ffi::c_void;
use std::mem::size_of;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use shell_core::ScreenRect;
use shell_ipc::DockMessage;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetCursorPos, GetForegroundWindow, GetGUIThreadInfo, GetWindowRect,
    GetWindowThreadProcessId, IsHungAppWindow, OBJID_CARET,
};
use windows::core::Interface;

use super::board::OpenBoard;
use super::{Clips, formats};
use crate::emoji::OnScreen;
use crate::tracker::app_to_return_to;

/// How long an app may take to say where its text cursor is.
const LONGEST_ANSWER: Duration = Duration::from_millis(70);
/// A text cursor is as high as a line of text, in pixels.
const CARET_HEIGHTS: std::ops::RangeInclusive<i32> = 4..=300;

static OPEN: AtomicBool = AtomicBool::new(false);

/// Whether the clipboard history is on screen.
pub fn clipboard_panel_open() -> bool {
    OPEN.load(Ordering::Acquire)
}

/// It is for as long as what this returns lives.
pub(crate) fn panel_on_screen() -> OnScreen {
    OnScreen::of(&OPEN)
}

/// Where a copy is for, the app in front, and where the panel opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClipAim {
    app: Option<isize>,
    /// The text cursor, on screen.
    pub(crate) caret: Option<ScreenRect>,
    pub(crate) pointer: Option<(i32, i32)>,
}

impl ClipAim {
    pub(crate) fn app(self) -> Option<HWND> {
        self.app.map(|app| HWND(app as *mut c_void))
    }

    /// The place on screen it opens at.
    pub fn place(self) -> Option<(i32, i32)> {
        let caret = self.caret.map(|r| (r.x + r.width / 2, r.y + r.height / 2));
        caret.or(self.pointer)
    }
}

/// Reads which app is in front, where one types in it, and where the pointer is, now.
pub fn clip_aim() -> ClipAim {
    let mut at = POINT::default();
    // SAFETY: Read-only queries, one into a local.
    let (front, known) = unsafe { (GetForegroundWindow(), GetCursorPos(&raw mut at).is_ok()) };
    let app = app_to_return_to(front);
    ClipAim {
        app: app.map(|app| app.0 as isize),
        caret: app.and_then(caret_in),
        pointer: known.then_some((at.x, at.y)),
    }
}

/// Where the text cursor of the app at `window` is: as Windows knows it, or else as the app says
/// (browsers and the like draw their own).
fn caret_in(window: HWND) -> Option<ScreenRect> {
    let mut frame = RECT::default();
    let mut about = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Reads into locals, one of which says its size.
    let known = unsafe {
        GetWindowRect(window, &raw mut frame).ok()?;
        GetGUIThreadInfo(GetWindowThreadProcessId(window, None), &raw mut about).is_ok()
    };
    if !known {
        return None;
    }
    let r = about.rcCaret;
    let mut corner = POINT { x: r.left, y: r.top };
    // SAFETY: Turns a local into a place of the screen.
    let own = !about.hwndCaret.is_invalid()
        && unsafe { ClientToScreen(about.hwndCaret, &raw mut corner) }.as_bool();
    let own = own.then(|| ScreenRect::new(corner.x, corner.y, r.right - r.left, r.bottom - r.top));
    own.and_then(|caret| in_window(caret, frame)).or_else(|| {
        let focus = if about.hwndFocus.is_invalid() { window } else { about.hwndFocus };
        in_window(caret_said_by(focus)?, frame)
    })
}

/// The caret, if it is one: some apps say it is nowhere, or somewhere it cannot be.
fn in_window(caret: ScreenRect, frame: RECT) -> Option<ScreenRect> {
    let (x, y) = (caret.x + caret.width / 2, caret.y + caret.height / 2);
    let is_in = (frame.left..frame.right).contains(&x) && (frame.top..frame.bottom).contains(&y);
    (is_in && CARET_HEIGHTS.contains(&caret.height)).then_some(caret)
}

/// Asks the app, for a moment: one that is busy does not keep the panel waiting.
fn caret_said_by(window: HWND) -> Option<ScreenRect> {
    // SAFETY: Read-only query.
    if unsafe { IsHungAppWindow(window) }.as_bool() {
        return None;
    }
    let (say, said) = mpsc::channel();
    let window = window.0 as isize;
    std::thread::Builder::new()
        .name("mako-clip-caret".into())
        .spawn(move || {
            let caret = with_com(|| {
                let mut found = std::ptr::null_mut();
                // SAFETY: Plain reads, through an object released before COM ends here.
                unsafe {
                    let (window, id) = (HWND(window as *mut c_void), OBJID_CARET.0 as u32);
                    AccessibleObjectFromWindow(window, id, &IAccessible::IID, &mut found).ok()?;
                    let caret = (!found.is_null()).then(|| IAccessible::from_raw(found))?;
                    let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
                    let whole = VARIANT::from(0i32);
                    caret.accLocation(&mut x, &mut y, &mut w, &mut h, &whole).ok()?;
                    Some(ScreenRect::new(x, y, w, h))
                }
            });
            let _ = say.send(caret);
        })
        .ok()?;
    said.recv_timeout(LONGEST_ANSWER).ok().flatten()
}

fn with_com<T>(what: impl FnOnce() -> T) -> T {
    // SAFETY: Paired with the call below, on this thread.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let done = what();
    if com {
        // SAFETY: As above.
        unsafe { CoUninitialize() };
    }
    done
}

/// Puts a copy on the clipboard, without its format when `plain`. It may read a file and turn a
/// picture into another form: not for a thread that draws.
pub(crate) fn put_back(clips: &Clips, id: u64, plain: bool) -> bool {
    let Some(contents) = clips.contents(id) else {
        return false;
    };
    let forms = with_com(|| formats::forms_of(&contents, plain));
    OpenBoard::open(None).is_some_and(|board| board.put(&forms))
}

/// Shows the first of `files` that is still there in the Finder. As [`put_back`].
pub(crate) fn reveal(files: &[PathBuf]) {
    let Some(path) = files.iter().find(|path| path.exists()) else {
        return;
    };
    let message = DockMessage::RevealPath { path: path.clone() };
    if shell_ipc::send_dock_message(&shell_ipc::default_pipe_name(), &message).is_err() {
        with_com(|| crate::finder_fs::reveal_path_in_explorer(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_caret_is_in_the_window_and_as_high_as_a_line() {
        let frame = RECT { left: -1366, top: 0, right: -366, bottom: 700 };
        let caret = ScreenRect::new(-900, 300, 1, 18);
        assert_eq!(in_window(caret, frame), Some(caret));
        for no in [
            ScreenRect::new(0, 0, 0, 0),
            ScreenRect::new(-900, 300, 1, 0),
            ScreenRect::new(-900, 300, 1, 600),
            ScreenRect::new(200, 300, 1, 18),
        ] {
            assert_eq!(in_window(no, frame), None, "{no:?}");
        }
    }

    /// Only reads. With another app in front:
    /// `cargo test -p platform-windows --lib where_one_types_now -- --ignored --nocapture`
    #[test]
    #[ignore = "says where the text cursor of the app in front is"]
    fn where_one_types_now() {
        let since = std::time::Instant::now();
        let aim = clip_aim();
        println!("{:?} or {:?}, in {:?}", aim.caret, aim.pointer, since.elapsed());
        assert!(since.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn it_opens_by_the_caret_and_else_by_the_pointer() {
        let aim = ClipAim { app: None, caret: None, pointer: Some((5, 6)) };
        assert_eq!(aim.place(), Some((5, 6)));
        let caret = Some(ScreenRect::new(100, 200, 2, 20));
        assert_eq!(ClipAim { caret, ..aim }.place(), Some((101, 210)));
        assert_eq!(ClipAim::default().place(), None);
    }
}

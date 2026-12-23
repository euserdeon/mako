//! Where the text cursor of the app in front is, so that the picker opens beside it.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::mpsc;
use std::time::Duration;

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId, IsHungAppWindow, OBJID_CARET,
};
use windows::core::Interface;

/// An app that takes longer than this to say is not waited for: the picker opens in the middle.
const PATIENCE: Duration = Duration::from_millis(60);
/// Taller than any line of text: it is not a cursor.
const TALLEST: i32 = 300;

/// The text cursor of `app` on screen, or nothing when it has none, or does not say so in time.
pub(crate) fn caret_of(app: HWND) -> Option<ScreenRect> {
    let raw = app.0 as isize;
    let (tell, told) = mpsc::sync_channel(1);
    // On a thread of its own, which an app that never answers holds instead of the picker.
    std::thread::Builder::new()
        .name("mako-emoji-caret".into())
        .spawn(move || {
            // SAFETY: Ended below on the same thread.
            let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
            let _ = tell.send(ask(HWND(raw as *mut c_void)));
            if com {
                // SAFETY: Pairs with the start; every object of `ask` is released.
                unsafe { CoUninitialize() };
            }
        })
        .ok()?;
    told.recv_timeout(PATIENCE).ok().flatten()
}

fn ask(app: HWND) -> Option<ScreenRect> {
    let mut about = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Read-only queries into a struct with its size set.
    unsafe {
        if IsHungAppWindow(app).as_bool() {
            return None;
        }
        // Of thread 0, it would be told of whichever app is in front.
        let thread = GetWindowThreadProcessId(app, None);
        if thread == 0 {
            return None;
        }
        let _ = GetGUIThreadInfo(thread, &raw mut about);
    }
    let focused = Some(about.hwndFocus).filter(|hwnd| !hwnd.is_invalid());
    focused
        .and_then(accessible)
        .or_else(|| accessible(app))
        .or_else(|| drawn_by_windows(&about))
        .filter(is_cursor)
}

/// The cursor as the app tells it to who reads the screen aloud: also those Windows does not draw.
fn accessible(hwnd: HWND) -> Option<ScreenRect> {
    let mut found = std::ptr::null_mut();
    // SAFETY: Plain reads, through an object released at the end of this function.
    unsafe {
        AccessibleObjectFromWindow(hwnd, OBJID_CARET.0 as u32, &IAccessible::IID, &mut found)
            .ok()?;
        let caret = (!found.is_null()).then(|| IAccessible::from_raw(found))?;
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        caret
            .accLocation(&mut x, &mut y, &mut w, &mut h, &VARIANT::from(0i32))
            .ok()?;
        Some(ScreenRect::new(x, y, w.max(1), h))
    }
}

fn drawn_by_windows(about: &GUITHREADINFO) -> Option<ScreenRect> {
    if about.hwndCaret.is_invalid() {
        return None;
    }
    let inside = about.rcCaret;
    let mut at = POINT {
        x: inside.left,
        y: inside.top,
    };
    // SAFETY: Converts a point in place; a window already gone just fails.
    unsafe { ClientToScreen(about.hwndCaret, &mut at) }
        .as_bool()
        .then(|| {
            ScreenRect::new(
                at.x,
                at.y,
                (inside.right - inside.left).max(1),
                inside.bottom - inside.top,
            )
        })
}

/// Apps with no cursor tell of one with no height, or at the corner of everything.
fn is_cursor(rect: &ScreenRect) -> bool {
    (1..=TALLEST).contains(&rect.height) && (rect.x, rect.y) != (0, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_no_cursor_is_not_taken_for_one() {
        assert!(is_cursor(&ScreenRect::new(400, 300, 1, 18)));
        assert!(is_cursor(&ScreenRect::new(-900, 300, 2, 18)));
        assert!(!is_cursor(&ScreenRect::new(400, 300, 1, 0)));
        assert!(!is_cursor(&ScreenRect::new(400, 300, 1, 900)));
        assert!(!is_cursor(&ScreenRect::new(0, 0, 1, 18)));
    }

    #[test]
    fn a_window_that_is_not_there_has_none() {
        assert_eq!(caret_of(HWND(std::ptr::null_mut())), None);
    }
}

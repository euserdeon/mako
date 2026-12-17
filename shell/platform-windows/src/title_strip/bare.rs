//! Windows whose buttons Windows itself draws, over the app's bar: the Task Manager has such ones.
//! They are there because the window says it has a system menu, and go when it no longer does. Then
//! there is nothing to cover, in no colour and at no cost, however the window moves.
//!
//! The window is marked, so that whoever finds it like that knows it was Mako, and gives it back what
//! it had: as the marbles are turned off, as Mako ends, or as it starts after it was cut short.

use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnableMenuItem, GWL_STYLE, GetCursorPos, GetPropW,
    GetSystemMenu, GetWindowLongPtrW, IsIconic, IsZoomed, MF_BYCOMMAND, MF_ENABLED, MF_GRAYED,
    PostMessageW, RemovePropW, SC_CLOSE, SC_MAXIMIZE, SC_MINIMIZE, SC_MOVE, SC_RESTORE, SC_SIZE,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SetForegroundWindow, SetPropW, SetWindowLongPtrW, SetWindowPos, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, TrackPopupMenu, WM_SYSCOMMAND, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{PCWSTR, w};

use super::probe::{answers, hit, is_button};
use crate::window_query::{alive, frame_rect, window_rect};

const MARK: PCWSTR = w!("MakoTitleBare");

/// How wide its buttons were and how far down they went, in points.
fn pack(own: i32, bottom: i32) -> usize {
    (own.clamp(1, 0x7FFF) as usize) << 16 | bottom.clamp(1, 0x7FFF) as usize
}

fn unpack(value: usize) -> (i32, i32) {
    ((value >> 16 & 0x7FFF) as i32, (value & 0x7FFF) as i32)
}

pub(super) fn is(hwnd: HWND) -> bool {
    mark(hwnd) != 0
}

fn mark(hwnd: HWND) -> usize {
    // SAFETY: Reads a number kept with the window.
    unsafe { GetPropW(hwnd, MARK) }.0 as usize
}

fn style(hwnd: HWND) -> isize {
    // SAFETY: Plain read.
    unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) }
}

fn set_style(hwnd: HWND, style: isize) {
    let flags = SWP_FRAMECHANGED
        | SWP_NOMOVE
        | SWP_NOSIZE
        | SWP_NOZORDER
        | SWP_NOACTIVATE
        | SWP_NOOWNERZORDER;
    // SAFETY: One bit of the window's style, and the word that its frame is another.
    unsafe {
        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, flags);
    }
}

/// Where Windows draws the buttons of a window, from the corner of its frame. Apps that draw their
/// own have such a place too.
pub(super) fn drawn_at(hwnd: HWND) -> Option<RECT> {
    let mut at = RECT::default();
    // SAFETY: Reads one rectangle of the window's frame.
    unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&raw mut at).cast(),
            size_of::<RECT>() as u32,
        )
    }
    .ok()?;
    let (window, frame) = (window_rect(hwnd)?, frame_rect(hwnd)?);
    let (dx, dy) = (window.x - frame.x, window.y - frame.y);
    (at.right - at.left > 20 && at.bottom > at.top).then_some(RECT {
        left: at.left + dx,
        top: at.top + dy,
        right: at.right + dx,
        bottom: at.bottom + dy,
    })
}

/// What its buttons were, where they are gone: how wide, and how far down. An app that gave itself a
/// system menu again loses it again.
pub(super) fn was(hwnd: HWND, scale: f32) -> Option<(i32, i32)> {
    let value = mark(hwnd);
    if value == 0 {
        return None;
    }
    let now = style(hwnd);
    if now & WS_SYSMENU.0 as isize != 0 {
        set_style(hwnd, now & !(WS_SYSMENU.0 as isize));
    }
    let (own, bottom) = unpack(value);
    let px = |points: i32| (points as f32 * scale).round() as i32;
    Some((px(own), px(bottom)))
}

/// Whether an app gave itself its buttons back, as with a new style for its window.
pub(super) fn came_back(hwnd: HWND) -> bool {
    style(hwnd) & WS_SYSMENU.0 as isize != 0
}

/// Takes the buttons from a window, `own` wide and down to `bottom`. `false` when they are still
/// there after all, as those an app draws itself: it is left as it was.
pub(super) fn undress(hwnd: HWND, (own, bottom): (i32, i32), scale: f32) -> bool {
    let before = style(hwnd);
    if before & WS_SYSMENU.0 as isize == 0 {
        return false;
    }
    let points = |px: i32| (px as f32 / scale).round() as i32;
    let value = HANDLE(std::ptr::without_provenance_mut(pack(points(own), points(bottom))));
    // SAFETY: A number kept with the window, before it is changed: whatever happens next, it is known.
    if unsafe { SetPropW(hwnd, MARK, Some(value)) }.is_err() {
        return false;
    }
    set_style(hwnd, before & !(WS_SYSMENU.0 as isize));
    let pressed = frame_rect(hwnd).is_some_and(|frame| {
        let (x, y) = (frame.right() - (20.0 * scale) as i32, frame.y + (12.0 * scale) as i32);
        hit(hwnd, x, y).is_some_and(is_button)
    });
    if drawn_at(hwnd).is_some() || pressed || style(hwnd) & WS_SYSMENU.0 as isize != 0 {
        dress(hwnd);
        return false;
    }
    true
}

/// Gives a window back what was taken from it.
pub(super) fn dress(hwnd: HWND) {
    // One that does not answer would hold up who asks; it is marked still, for the next time.
    if !is(hwnd) || !alive(hwnd) || !answers(hwnd) {
        return;
    }
    set_style(hwnd, style(hwnd) | WS_SYSMENU.0 as isize);
    // SAFETY: Takes our own mark off.
    let _ = unsafe { RemovePropW(hwnd, MARK) };
}

/// The system menu of a window that has none by now: that of a window of ours, which Windows gives
/// the same, in its own words. On a thread of its own, as it is up for as long as the user takes.
pub(super) fn menu(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let _ = std::thread::Builder::new()
        .name("mako-title-menu".into())
        .spawn(move || show_menu(super::window(raw)));
}

fn show_menu(target: HWND) {
    let mut at = POINT::default();
    // SAFETY: A window of ours on this thread, gone with it, and a command for the app's own.
    unsafe {
        let _ = GetCursorPos(&mut at);
        let Ok(ours) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("Static"),
            None,
            WS_POPUP | WS_SYSMENU | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX,
            at.x,
            at.y,
            1,
            1,
            None,
            None,
            None,
            None,
        ) else {
            return;
        };
        let menu = GetSystemMenu(ours, false);
        let has = style(target) as u32;
        let (zoomed, iconic) = (IsZoomed(target).as_bool(), IsIconic(target).as_bool());
        for (command, can) in [
            (SC_RESTORE, zoomed || iconic),
            (SC_MOVE, !zoomed && !iconic),
            (SC_SIZE, !zoomed && !iconic && has & WS_THICKFRAME.0 != 0),
            (SC_MINIMIZE, !iconic && has & WS_MINIMIZEBOX.0 != 0),
            (SC_MAXIMIZE, !zoomed && has & WS_MAXIMIZEBOX.0 != 0),
            (SC_CLOSE, true),
        ] {
            let state = if can { MF_ENABLED } else { MF_GRAYED };
            let _ = EnableMenuItem(menu, command, MF_BYCOMMAND | state);
        }
        // It closes as the user presses elsewhere only if it is of the window in front.
        let _ = SetForegroundWindow(ours);
        let flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
        let chosen = TrackPopupMenu(menu, flags, at.x, at.y, None, ours, None);
        let _ = SetForegroundWindow(target);
        let _ = DestroyWindow(ours);
        if chosen.0 != 0 {
            let place = (at.y << 16 | at.x & 0xFFFF) as isize;
            let command = WPARAM(chosen.0 as usize);
            let _ = PostMessageW(Some(target), WM_SYSCOMMAND, command, LPARAM(place));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_window_had_is_kept_with_it() {
        for (own, bottom) in [(140, 42), (1, 1), (414, 126)] {
            assert_eq!(unpack(pack(own, bottom)), (own, bottom));
            assert_ne!(pack(own, bottom), 0, "nothing kept means nothing taken");
        }
        assert_ne!(pack(0, 0), 0);
    }
}

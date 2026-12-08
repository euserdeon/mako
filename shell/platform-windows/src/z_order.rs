//! Keeps Mako's always-on-top windows above the apps.
//!
//! Windows stacks always-on-top windows in a band above every other window, and brings an app
//! forward by putting it right below that band: it walks down from the top of the z-order and
//! stops at the first window that is not always on top. Once such a window sits inside the band
//! (seen with the hidden input-method windows that apps own), every app brought forward lands
//! above the always-on-top windows below that one: the Dock, its edge strip, a top bar. They
//! keep their always-on-top style and no message tells them, so the Dock looks when the apps
//! change places (`keep_on_top`) and puts them back at the top of the band.

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GetWindow, GetWindowLongW, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
};

/// The most windows looked at above one: far more than a desktop stacks there, so a z-order
/// that changes under the walk cannot keep it going.
const MAX_WALK: usize = 2048;

/// Whether an always-on-top window fell under the apps: one of the windows `above` it (each
/// `true` when always on top itself) is not.
fn buried(above: impl IntoIterator<Item = bool>) -> bool {
    above.into_iter().any(|topmost| !topmost)
}

fn is_topmost(hwnd: HWND) -> bool {
    // SAFETY: Plain read.
    unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// Whether each window above `hwnd` is always on top, from the nearest up, shown or not (a
/// hidden one splits the band just the same).
fn windows_above(hwnd: HWND) -> impl Iterator<Item = bool> {
    let mut at = hwnd;
    std::iter::from_fn(move || {
        // SAFETY: Plain read of the z-order.
        at = unsafe { GetWindow(at, GW_HWNDPREV) }
            .ok()
            .filter(|above| !above.is_invalid())?;
        Some(is_topmost(at))
    })
    .take(MAX_WALK)
}

/// Puts `hwnd`, an always-on-top window of this thread, back above the apps when one got above
/// it, and tells whether it had to. It keeps its place, its size and whether it shows, and
/// takes no activation. A few plain reads when all is well.
pub(crate) fn keep_on_top(hwnd: HWND) -> bool {
    if hwnd.is_invalid() || (is_topmost(hwnd) && !buried(windows_above(hwnd))) {
        return false;
    }
    // SAFETY: Restacks one of this process's own windows; nothing else about it changes.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_buried_once_any_window_above_it_is_not_always_on_top() {
        // Alone at the top, or under always-on-top windows only: where it belongs.
        assert!(!buried([]));
        assert!(!buried([true, true, true]));
        // An app right above it, or far above with always-on-top windows in between (the band
        // split in two): under the apps either way.
        assert!(buried([false]));
        assert!(buried([true, true, false, true]));
    }

    #[test]
    fn a_window_that_is_no_window_is_left_alone() {
        assert!(!keep_on_top(HWND::default()));
    }
}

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
    GW_HWNDNEXT, GW_HWNDPREV, GWL_EXSTYLE, GetWindow, GetWindowLongW, HWND_TOPMOST,
    IsWindowVisible, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos, WS_EX_TOPMOST,
};

/// The most windows looked at above one: far more than a desktop stacks there, so a z-order
/// that changes under the walk cannot keep it going.
const MAX_WALK: usize = 2048;

/// Whether an always-on-top window fell under the apps: one of the windows `above` it (each
/// `true` when always on top itself) is not.
fn buried(above: impl IntoIterator<Item = bool>) -> bool {
    above.into_iter().any(|topmost| !topmost)
}

pub(crate) fn is_topmost(hwnd: HWND) -> bool {
    // SAFETY: Plain read.
    unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// The windows above `hwnd`, from the nearest up, shown or not (a hidden one splits the band just
/// the same).
fn windows_above(hwnd: HWND) -> impl Iterator<Item = HWND> {
    let mut at = hwnd;
    std::iter::from_fn(move || {
        // SAFETY: Plain read of the z-order.
        at = unsafe { GetWindow(at, GW_HWNDPREV) }
            .ok()
            .filter(|above| !above.is_invalid())?;
        Some(at)
    })
    .take(MAX_WALK)
}

/// Puts `hwnd`, an always-on-top window of this thread, back above the apps when one got above
/// it, and tells whether it had to. It keeps its place, its size and whether it shows, and
/// takes no activation. A few plain reads when all is well.
pub(crate) fn keep_on_top(hwnd: HWND) -> bool {
    if hwnd.is_invalid() || (is_topmost(hwnd) && !buried(windows_above(hwnd).map(is_topmost))) {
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

/// Puts `hwnd`, an always-on-top window of this thread, over every other.
pub(crate) fn raise(hwnd: HWND) {
    // SAFETY: Restacks one of this process's own windows; nothing else about it changes.
    let _ = unsafe {
        SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)
    };
}

/// Whether one of `others` is above `hwnd`, or an app is.
pub(crate) fn is_covered(hwnd: HWND, others: &[HWND]) -> bool {
    !is_topmost(hwnd)
        || buried(windows_above(hwnd).map(|above| is_topmost(above) && !others.contains(&above)))
}

/// The last of `wanted` met going down from one of them, `first`, through what is `below` it.
fn lowest<T: Copy + PartialEq>(first: T, below: impl IntoIterator<Item = T>, wanted: &[T]) -> T {
    below
        .into_iter()
        .filter(|window| wanted.contains(window))
        .last()
        .unwrap_or(first)
}

/// Whether all of `fronts` are above `hwnd`.
fn is_under(hwnd: HWND, fronts: &[HWND]) -> bool {
    let met = windows_above(hwnd).filter(|window| fronts.contains(window));
    met.take(fronts.len()).count() == fronts.len()
}

/// Puts `hwnd` right behind all of `fronts` that show and are always on top, so behind the
/// lowest of them. Leaves it where it is when there is none.
pub(crate) fn put_behind(hwnd: HWND, fronts: &[HWND]) {
    let fronts: Vec<HWND> = fronts
        .iter()
        .copied()
        // SAFETY: Plain read; a window that is gone does not show.
        .filter(|&front| unsafe { IsWindowVisible(front) }.as_bool() && is_topmost(front))
        .collect();
    if fronts.is_empty() || is_under(hwnd, &fronts) {
        return;
    }
    let front = match fronts[..] {
        [] => return,
        [only] => only,
        [first, ..] => {
            let mut at = first;
            let below = std::iter::from_fn(|| {
                // SAFETY: Plain read of the z-order.
                at = unsafe { GetWindow(at, GW_HWNDNEXT) }
                    .ok()
                    .filter(|next| !next.is_invalid())?;
                Some(at)
            });
            lowest(first, below.take(MAX_WALK), &fronts)
        }
    };
    // SAFETY: Restacks one of this process's own windows; nothing else about it changes.
    let _ = unsafe {
        SetWindowPos(
            hwnd,
            Some(front),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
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
    fn the_lowest_of_several_windows_is_the_last_one_met_going_down() {
        let docks = ['a', 'b'];
        assert_eq!(lowest('a', ['x', 'b', 'y'], &docks), 'b');
        assert_eq!(lowest('b', ['y', 'z'], &docks), 'b', "the other is above");
    }

    #[test]
    fn a_window_that_is_no_window_is_left_alone() {
        assert!(!keep_on_top(HWND::default()));
    }
}

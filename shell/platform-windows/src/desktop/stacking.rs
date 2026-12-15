//! Where the desktop's windows are in the stack of windows: right above Explorer's desktop,
//! whatever Explorer does with it.
//!
//! Explorer keeps its desktop under every window, and lifts it over them for Win+D and "Show
//! Desktop". One rule covers both: Mako's windows sit right above the highest desktop window
//! Explorer shows. It is looked at when the foreground changes, never on a timer of its own.

use shell_core::ScreenRect;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDNEXT, GWL_EXSTYLE, GetTopWindow, GetWindow, GetWindowLongW, HWND_TOP, IsWindowVisible,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SetWindowPos,
    WS_EX_TOPMOST,
};

use crate::window_query::{class_name, window_pid, window_rect};

/// What a window in the stack is, for this.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    /// One of Mako's desktop windows.
    Ours,
    /// A desktop window of Explorer's that shows.
    Explorer,
    /// An always-on-top window.
    Topmost,
    /// Any other window that shows.
    App,
}

/// Where Mako's windows have to go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// They are right.
    Stay,
    /// Right under the window at this place of the list.
    Under(usize),
    /// Over every window that is not always on top.
    Top,
}

/// What to do with a stack, from the top down, that holds `ours` windows of Mako's.
fn place(stack: &[Layer], ours: usize) -> Place {
    let Some(explorer) = stack.iter().position(|layer| *layer == Layer::Explorer) else {
        // Explorer is away, or between two desktops: there is nothing to sit on.
        return Place::Stay;
    };
    let right = explorer >= ours
        && stack[explorer - ours..explorer]
            .iter()
            .all(|layer| *layer == Layer::Ours);
    if right {
        return Place::Stay;
    }
    let above = stack[..explorer]
        .iter()
        .rposition(|layer| *layer != Layer::Ours);
    match above {
        // Under an always-on-top window a window would join those.
        Some(at) if stack[at] == Layer::App => Place::Under(at),
        _ => Place::Top,
    }
}

/// The most windows looked at: far more than there are, so that a stack that changes under the
/// walk cannot keep it going.
const MOST: usize = 4096;

/// Puts `ours`, this process's desktop windows, where they belong. A few hundred plain reads
/// when all is well. Returns whether they had to move.
pub(super) fn restack(ours: &[HWND]) -> bool {
    let Some(explorer) = super::explorer_icons::progman().map(window_pid) else {
        return false;
    };
    let mut windows = Vec::new();
    let mut stack = Vec::new();
    // SAFETY: Plain reads of the z-order of the top-level windows.
    let mut next = unsafe { GetTopWindow(None) }.ok();
    while let Some(hwnd) = next.filter(|hwnd| !hwnd.is_invalid())
        && windows.len() < MOST
    {
        // SAFETY: Plain reads; a window that went away does not show.
        unsafe {
            next = GetWindow(hwnd, GW_HWNDNEXT).ok();
            let layer = if ours.contains(&hwnd) {
                Some(Layer::Ours)
            } else if !IsWindowVisible(hwnd).as_bool() {
                None
            } else if is_explorers_desktop(hwnd, explorer) {
                Some(Layer::Explorer)
            } else if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 {
                Some(Layer::Topmost)
            } else {
                Some(Layer::App)
            };
            if let Some(layer) = layer {
                windows.push(hwnd);
                stack.push(layer);
            }
        }
    }
    let count = stack.iter().filter(|layer| **layer == Layer::Ours).count();
    let after = match place(&stack, count) {
        Place::Stay => return false,
        Place::Under(at) => windows[at],
        Place::Top => HWND_TOP,
    };
    for &hwnd in ours {
        // SAFETY: Restacks this process's own windows. `SWP_NOSENDCHANGING` passes the window
        // procedure that otherwise keeps them where they are.
        let _ = unsafe {
            SetWindowPos(
                hwnd,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOACTIVATE
                    | SWP_NOOWNERZORDER
                    | SWP_NOSENDCHANGING,
            )
        };
    }
    true
}

/// `Progman`, or a `WorkerW` as large as a display: Explorer has small ones too.
fn is_explorers_desktop(hwnd: HWND, explorer: u32) -> bool {
    window_pid(hwnd) == explorer
        && match class_name(hwnd).as_str() {
            "Progman" => true,
            "WorkerW" => window_rect(hwnd).is_some_and(is_desktop_size),
            _ => false,
        }
}

fn is_desktop_size(rect: ScreenRect) -> bool {
    rect.width >= 640 && rect.height >= 400
}

#[cfg(test)]
mod tests {
    use super::*;
    use Layer::{App, Explorer, Ours, Topmost};

    #[test]
    fn over_explorers_desktop_and_under_every_app_they_stay() {
        assert_eq!(place(&[Topmost, App, App, Ours, Ours, Explorer], 2), Place::Stay);
        assert_eq!(place(&[Ours, Explorer], 1), Place::Stay);
    }

    #[test]
    fn a_lifted_desktop_takes_them_along() {
        // Win+D: Explorer's desktop is over the apps, and Mako's still at the bottom.
        assert_eq!(place(&[Topmost, Explorer, App, App, Ours, Explorer], 1), Place::Top);
        assert_eq!(place(&[App, Explorer, App, Ours], 1), Place::Under(0));
        // Once over it, they stay for as long as it is lifted.
        assert_eq!(place(&[Topmost, Ours, Explorer, App, Explorer], 1), Place::Stay);
    }

    #[test]
    fn when_the_desktop_goes_back_down_so_do_they() {
        assert_eq!(place(&[Topmost, Ours, App, App, Explorer], 1), Place::Under(3));
        // One of two was left behind.
        assert_eq!(place(&[App, Ours, App, Ours, Explorer], 2), Place::Under(2));
    }

    #[test]
    fn without_explorer_nothing_moves() {
        assert_eq!(place(&[App, Ours], 1), Place::Stay);
        assert_eq!(place(&[], 0), Place::Stay);
    }
}

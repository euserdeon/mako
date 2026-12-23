//! Where the desktop's windows are in the stack of windows: right above Explorer's desktop,
//! whatever Explorer does with it.
//!
//! Explorer keeps its desktop under every window, and lifts it over them for Win+D and "Show
//! Desktop". One rule covers both: Mako's windows sit right above the highest desktop window
//! Explorer shows. It is looked at when the foreground changes or Windows hides a window, never
//! on a timer of its own.
//!
//! A web page drawn into an app's own window (WebView2's visual hosting) leaves an invisible
//! window of the engine's where the page is. It has no owner, so Windows shows it on every
//! desktop: when the app goes to another one, it stays over what is in front and takes the
//! clicks. The engine names the app's window on it; when that one is not on screen, the page's
//! goes under Mako's desktop. Nothing else of the app is touched, and the page works the same
//! from there when the app is back.

use shell_core::ScreenRect;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GW_HWNDNEXT, GWL_EXSTYLE, GetAncestor, GetPropW, GetTopWindow, GetWindow,
    GetWindowLongW, HWND_BOTTOM, HWND_TOP, IsIconic, IsWindowVisible, SWP_ASYNCWINDOWPOS,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE, SetWindowPos,
    WS_EX_TOPMOST,
};
use windows::core::w;

use crate::window_query::{class_name, is_cloaked, window_pid, window_rect};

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
    /// What a web engine keeps where an app's page is, with the app on screen.
    Page,
    /// The same, with the app on another desktop, minimized or hidden.
    LeftBehind,
}

impl Layer {
    /// A window that shows something: an engine's own window does not.
    fn is_seen(self) -> bool {
        !matches!(self, Layer::Page | Layer::LeftBehind)
    }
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

/// The pages left behind that are over a window of Mako's once those are at `place`.
fn left_over(stack: &[Layer], place: Place) -> Vec<usize> {
    let lowest = match place {
        Place::Stay => stack.iter().rposition(|layer| *layer == Layer::Ours),
        Place::Under(at) => Some(at),
        Place::Top => None,
    };
    (0..lowest.unwrap_or(0))
        .filter(|&at| stack[at] == Layer::LeftBehind)
        .collect()
}

/// What to do with a stack, from the top down, that holds `ours` windows of Mako's.
fn place(stack: &[Layer], ours: usize) -> Place {
    let Some(explorer) = stack.iter().position(|layer| *layer == Layer::Explorer) else {
        // Explorer is away, or between two desktops: there is nothing to sit on.
        return Place::Stay;
    };
    let under = stack[..explorer].iter().rev().filter(|layer| layer.is_seen());
    if under.take_while(|layer| **layer == Layer::Ours).count() >= ours {
        return Place::Stay;
    }
    let above = stack[..explorer]
        .iter()
        .rposition(|layer| layer.is_seen() && *layer != Layer::Ours);
    match above {
        // Under an always-on-top window a window would join those.
        Some(at) if stack[at] == Layer::App => Place::Under(at),
        _ => Place::Top,
    }
}

/// The most windows looked at: far more than there are, so that a stack that changes under the
/// walk cannot keep it going.
const MOST: usize = 4096;

/// The app's window a web engine's own top-level window stands for, if it is one: the engine
/// names the window the page is in, which is the app's or inside it.
fn page_of(hwnd: HWND) -> Option<HWND> {
    // SAFETY: Plain reads; the handle is only looked at, and one of a window gone has no root.
    unsafe {
        let inside = HWND(GetPropW(hwnd, w!("CrossProcessParentHWND")).0);
        if inside.is_invalid() {
            return None;
        }
        let app = GetAncestor(inside, GA_ROOT);
        (!app.is_invalid() && app != hwnd).then_some(app)
    }
}

/// Whether a window is on the desktop in front, neither minimized nor hidden.
fn is_on_screen(hwnd: HWND) -> bool {
    // SAFETY: Plain reads.
    unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() && !is_cloaked(hwnd) }
}

/// Puts `ours`, this process's desktop windows, where they belong, and under them the pages apps
/// left behind. A few hundred plain reads when all is well. Returns whether ours had to move.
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
                Some(match page_of(hwnd) {
                    Some(app) if is_on_screen(app) => Layer::Page,
                    Some(_) => Layer::LeftBehind,
                    None => Layer::App,
                })
            };
            if let Some(layer) = layer {
                windows.push(hwnd);
                stack.push(layer);
            }
        }
    }
    let count = stack.iter().filter(|layer| **layer == Layer::Ours).count();
    let place = place(&stack, count);
    for at in left_over(&stack, place) {
        // SAFETY: Only the order changes, and without waiting for the other program. One this
        // process may not touch stays where it is.
        let _ = unsafe {
            SetWindowPos(
                windows[at],
                Some(HWND_BOTTOM),
                0,
                0,
                0,
                0,
                SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOACTIVATE
                    | SWP_NOOWNERZORDER
                    | SWP_ASYNCWINDOWPOS,
            )
        };
    }
    let after = match place {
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
    use Layer::{App, Explorer, LeftBehind, Ours, Page, Topmost};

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
    fn a_page_left_by_an_app_on_another_desktop_goes_under_ours() {
        // The app is away, and what its web engine keeps where the page was still shows.
        assert_eq!(left_over(&[App, LeftBehind, App, Ours, Ours, Explorer], Place::Stay), vec![1]);
        assert_eq!(left_over(&[LeftBehind, LeftBehind, Ours, Explorer], Place::Stay), vec![0, 1]);
        // Between two of ours it is over the lower one.
        assert_eq!(left_over(&[Ours, LeftBehind, Ours, Explorer], Place::Stay), vec![1]);
    }

    #[test]
    fn a_page_ours_go_down_past_goes_down_too() {
        // It was under ours, lifted by Win+D, and would be over them once they are back.
        let stack = [Ours, LeftBehind, App, LeftBehind, Explorer];
        assert_eq!(place(&stack, 1), Place::Under(2));
        assert_eq!(left_over(&stack, Place::Under(2)), vec![1]);
        // Lifted, ours are over every page.
        assert_eq!(left_over(&[Explorer, LeftBehind, App, Ours], Place::Top), Vec::<usize>::new());
    }

    #[test]
    fn a_page_already_under_ours_is_left_alone() {
        assert_eq!(left_over(&[App, Ours, Ours, LeftBehind, Explorer], Place::Stay), Vec::<usize>::new());
        // Without a desktop of Mako's there is nothing to go under.
        assert_eq!(left_over(&[App, LeftBehind, Explorer], Place::Stay), Vec::<usize>::new());
    }

    #[test]
    fn a_page_is_no_app_to_stay_under() {
        // Under ours, whether its app is back or not: ours do not go down after it.
        assert_eq!(place(&[App, Ours, LeftBehind, Explorer], 1), Place::Stay);
        assert_eq!(place(&[App, Ours, Page, Explorer], 1), Place::Stay);
        assert_eq!(place(&[App, Page, Ours, Explorer], 1), Place::Stay);
        // Going down, they go under the lowest app.
        assert_eq!(place(&[Ours, App, Page, LeftBehind, Explorer], 1), Place::Under(1));
    }

    #[test]
    fn without_explorer_nothing_moves() {
        assert_eq!(place(&[App, Ours], 1), Place::Stay);
        assert_eq!(place(&[], 0), Place::Stay);
    }
}

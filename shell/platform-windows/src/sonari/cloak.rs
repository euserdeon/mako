//! Hears Windows hide a window and show it again (`EVENT_OBJECT_CLOAKED`), as it does to the
//! windows of a desktop when another desktop comes in front.
//!
//! The hook is out of context: Windows tells this thread with a message, and nothing goes into
//! another process. It listens to every process, as the shell may be the one said to cloak; the
//! window's own watcher is found by its handle.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED, OBJID_WINDOW, WINEVENT_OUTOFCONTEXT,
};

use crate::app_window::AppWakeHandle;

/// A window of this thread listened for, what is marked when Windows hides or shows it, and the
/// window to wake.
type Watcher = (isize, Rc<Cell<bool>>, AppWakeHandle);

thread_local! {
    static WATCHERS: RefCell<Vec<Watcher>> = const { RefCell::new(Vec::new()) };
}

/// Listens, until dropped, for Windows hiding one window or showing it again.
pub(super) struct CloakWatch {
    hook: HWINEVENTHOOK,
    heard: Rc<Cell<bool>>,
}

impl CloakWatch {
    /// Listens for `hwnd`, a window of this thread; `wake` is woken each time.
    pub(super) fn new(hwnd: HWND, wake: AppWakeHandle) -> Option<Self> {
        // SAFETY: An out-of-context hook, called on this thread and removed on it when dropped.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_OBJECT_CLOAKED,
                EVENT_OBJECT_UNCLOAKED,
                None,
                Some(on_cloak),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_invalid() {
            return None;
        }
        Some(Self {
            hook,
            heard: listen(hwnd.0 as isize, wake),
        })
    }

    /// Whether Windows hid the window or showed it again since the last time asked.
    pub(super) fn heard(&self) -> bool {
        self.heard.replace(false)
    }
}

impl Drop for CloakWatch {
    fn drop(&mut self) {
        // SAFETY: Set by this thread.
        let _ = unsafe { UnhookWinEvent(self.hook) };
        forget(&self.heard);
    }
}

/// Marks window `raw` as told of from now on; what is marked is returned.
fn listen(raw: isize, wake: AppWakeHandle) -> Rc<Cell<bool>> {
    let heard = Rc::new(Cell::new(false));
    WATCHERS.with(|all| all.borrow_mut().push((raw, heard.clone(), wake)));
    heard
}

fn forget(heard: &Rc<Cell<bool>>) {
    WATCHERS.with(|all| {
        all.borrow_mut()
            .retain(|(_, mark, _)| !Rc::ptr_eq(mark, heard))
    });
}

unsafe extern "system" fn on_cloak(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }
    let raw = hwnd.0 as isize;
    WATCHERS.with(|all| {
        let Ok(all) = all.try_borrow() else {
            return;
        };
        for (watched, mark, wake) in all.iter() {
            if *watched == raw {
                mark.set(true);
                wake.wake();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tell(raw: isize, object: i32, child: i32) {
        // SAFETY: The hook's own function, called as Windows would; it only reads its arguments.
        unsafe {
            on_cloak(
                HWINEVENTHOOK::default(),
                EVENT_OBJECT_CLOAKED,
                HWND(raw as *mut std::ffi::c_void),
                object,
                child,
                0,
                0,
            );
        }
    }

    #[test]
    fn windows_hiding_a_window_reaches_its_watcher_only() {
        let wake = AppWakeHandle::noop_for_test();
        let mine = listen(0x51, wake);
        let other = listen(0x52, wake);
        tell(0x51, OBJID_WINDOW.0, CHILDID_SELF as i32);
        assert!(mine.replace(false), "the window's watcher hears it");
        assert!(!other.get(), "another window's does not");
        forget(&mine);
        forget(&other);
    }

    #[test]
    fn what_is_inside_a_window_is_not_the_window() {
        let mine = listen(0x61, AppWakeHandle::noop_for_test());
        tell(0x61, OBJID_WINDOW.0, 3);
        tell(0x61, -4, CHILDID_SELF as i32); // OBJID_CLIENT
        assert!(!mine.get(), "a part of the window, not the window");
        forget(&mine);
    }

    #[test]
    fn a_watcher_forgotten_hears_nothing() {
        let mine = listen(0x71, AppWakeHandle::noop_for_test());
        forget(&mine);
        tell(0x71, OBJID_WINDOW.0, CHILDID_SELF as i32);
        assert!(!mine.get());
        assert!(WATCHERS.with(|all| all.borrow().iter().all(|(raw, _, _)| *raw != 0x71)));
    }
}

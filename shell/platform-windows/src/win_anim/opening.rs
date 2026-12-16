//! Mako's own apps (Finder, Settings) opening with the same animation as a window brought
//! forward from the Dock, however they were opened.
//!
//! From outside, a new window can only be seen once it is on screen, which is too late to
//! cover it without a flash. Mako's apps cooperate instead: each draws its first frame while
//! its window is still hidden, then posts [`ask_message`] to the shell's animation overlay with
//! its window, and waits (at most [`REPLY_WAIT`]) for [`reply_message`]. By then the shell has
//! put a copy of the screen on the overlay, so the window shows under it and the shell grows it
//! in over the copy. Without the shell, or with the animation off, the reply says so (or never
//! comes) and the window simply shows.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, MSG, MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, PostMessageW, QS_POSTMESSAGE, QS_SENDMESSAGE,
    RegisterWindowMessageW,
};
use windows::core::{PCWSTR, w};

/// Window class of the shell's animation overlay, which takes the requests.
pub(super) const OVERLAY_CLASS: PCWSTR = w!("MakoWinAnimOverlay");

/// The longest an app holds its window back waiting for the shell. Covering takes one screen
/// copy and one composed frame, a few tens of milliseconds.
pub(crate) const REPLY_WAIT: Duration = Duration::from_millis(250);

/// App to shell: `WPARAM` is the window about to show.
pub(crate) fn ask_message() -> u32 {
    static MSG_ID: OnceLock<u32> = OnceLock::new();
    // SAFETY: Registers (or looks up) a system-wide message name.
    *MSG_ID.get_or_init(|| unsafe { RegisterWindowMessageW(w!("Mako.WinAnim.WindowOpening.v1")) })
}

/// Shell to app: `WPARAM` is 1 when the cover is up, 0 when the window should just show.
fn reply_message() -> u32 {
    static MSG_ID: OnceLock<u32> = OnceLock::new();
    // SAFETY: Registers (or looks up) a system-wide message name.
    *MSG_ID.get_or_init(|| unsafe {
        RegisterWindowMessageW(w!("Mako.WinAnim.WindowOpeningReply.v1"))
    })
}

/// App side: asks the shell to cover the screen for `hwnd`, which is hidden and has its first
/// frame drawn, and waits for the answer. Call right before showing it. Returns whether the
/// cover is up; either way the caller shows the window next.
pub(crate) fn request_cover(hwnd: HWND) -> bool {
    let (ask, reply) = (ask_message(), reply_message());
    if ask == 0 || reply == 0 {
        return false;
    }
    // SAFETY: Looks up the shell's overlay window by class; posts to it if found.
    let posted = unsafe {
        FindWindowW(OVERLAY_CLASS, PCWSTR::null()).is_ok_and(|overlay| {
            PostMessageW(Some(overlay), ask, WPARAM(hwnd.0 as usize), LPARAM(0)).is_ok()
        })
    };
    if !posted {
        return false;
    }
    let deadline = Instant::now() + REPLY_WAIT;
    loop {
        let mut msg = MSG::default();
        // SAFETY: Takes only the reply addressed to this window; sent messages are delivered.
        if unsafe { PeekMessageW(&mut msg, Some(hwnd), reply, reply, PM_REMOVE) }.as_bool() {
            return msg.wParam.0 != 0;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        // SAFETY: Sleeps until a message arrives for this thread or the time is up.
        unsafe {
            MsgWaitForMultipleObjectsEx(
                None,
                (left.as_millis() as u32).max(1),
                QS_POSTMESSAGE | QS_SENDMESSAGE,
                MSG_WAIT_FOR_MULTIPLE_OBJECTS_EX_FLAGS(0),
            );
        }
    }
}

thread_local! {
    /// Windows that asked for a cover, queued by the overlay's window procedure for the worker.
    static REQUESTS: RefCell<Vec<isize>> = const { RefCell::new(Vec::new()) };
}

/// Shell side, from the overlay's window procedure: queues a request. Returns whether `msg`
/// was one.
pub(super) fn take_overlay_message(msg: u32, wparam: WPARAM) -> bool {
    let ask = ask_message();
    if ask == 0 || msg != ask {
        return false;
    }
    REQUESTS.with(|q| q.borrow_mut().push(wparam.0 as isize));
    true
}

/// Shell side: the windows that asked since last time.
pub(super) fn drain_requests() -> Vec<isize> {
    REQUESTS.with(|q| std::mem::take(&mut *q.borrow_mut()))
}

/// Shell side: lets the app show its window.
pub(super) fn reply(raw: isize, covered: bool) {
    let reply = reply_message();
    if reply == 0 {
        return;
    }
    // SAFETY: Posts to a window that may already be gone (then it simply fails).
    let _ = unsafe {
        PostMessageW(
            Some(HWND(raw as *mut c_void)),
            reply,
            WPARAM(usize::from(covered)),
            LPARAM(0),
        )
    };
}

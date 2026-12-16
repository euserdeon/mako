//! Keeps a process of the desktop's until what it began is done: a copy, a move, a box of the
//! shell's. Ending it earlier would leave half a file behind.

use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::UI::Shell::{SHCreateThreadRef, SHSetInstanceExplorer, SHSetThreadRef};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, EnumWindows, GetWindowThreadProcessId, IsWindowVisible, MSG,
    MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
};
use windows::core::{BOOL, IUnknown};

/// The desktop's own deeds that are going on, each on a thread of its own.
static DEEDS: AtomicI32 = AtomicI32::new(0);

/// Counts a deed for as long as it lives.
pub(super) struct Deed(());

impl Deed {
    pub(super) fn begin() -> Self {
        DEEDS.fetch_add(1, Ordering::AcqRel);
        Self(())
    }
}

impl Drop for Deed {
    fn drop(&mut self) {
        DEEDS.fetch_sub(1, Ordering::AcqRel);
    }
}

/// What the shell holds on to while it works in this process: a copy it makes for a drop, or
/// for an entry of its menu, runs on threads of its own that nothing else tells of.
pub(super) struct ShellHold {
    count: &'static AtomicI32,
    held: Option<IUnknown>,
}

impl ShellHold {
    /// For the thread that asks the shell for things, which has COM.
    pub(super) fn new() -> Self {
        // The shell may let go of it after everything else here is gone, so it stays for good.
        let count: &'static AtomicI32 = Box::leak(Box::new(AtomicI32::new(0)));
        let mut held = None;
        // SAFETY: The counter lives as long as the process, and the shell counts in it with
        // atomic operations, as this does.
        unsafe {
            if SHCreateThreadRef(count.as_ptr(), &raw mut held).is_ok()
                && let Some(held) = &held
            {
                let _ = SHSetThreadRef(held);
                SHSetInstanceExplorer(held);
            }
        }
        Self { count, held }
    }

    /// Handles this thread's messages until the shell let go, the desktop's own deeds are done
    /// and no window of this process shows, and for at least `least`.
    pub(super) fn wait(mut self, least: Duration) {
        // SAFETY: This hold is given up first, so that only the shell's are counted.
        unsafe {
            let _ = SHSetThreadRef(None::<&IUnknown>);
            SHSetInstanceExplorer(None::<&IUnknown>);
        }
        self.held = None;
        let began = Instant::now();
        loop {
            pump();
            let working = self.count.load(Ordering::Acquire) > 0
                || DEEDS.load(Ordering::Acquire) > 0
                || shows_a_window();
            if !working && began.elapsed() >= least {
                return;
            }
            // The shell posts a message as it lets go; a window or a deed that ends does not.
            // SAFETY: Waits for this thread's messages.
            unsafe { MsgWaitForMultipleObjects(None, false, 200, QS_ALLINPUT) };
        }
    }
}

fn pump() {
    let mut message = MSG::default();
    // SAFETY: The usual message loop of this thread.
    unsafe {
        while PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
    }
}

/// Whether any window of this process shows, on any of its threads.
fn shows_a_window() -> bool {
    unsafe extern "system" fn look(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut owner = 0;
        // SAFETY: Plain reads; `found` is the flag below, alive for the whole enumeration.
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return true.into();
            }
            GetWindowThreadProcessId(hwnd, Some(&raw mut owner));
            if owner == std::process::id() {
                *(found.0 as *mut c_void).cast::<bool>() = true;
                return false.into();
            }
        }
        true.into()
    }
    let mut found = false;
    // SAFETY: The callback only writes the flag, which outlives the call.
    let _ = unsafe { EnumWindows(Some(look), LPARAM(&raw mut found as isize)) };
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tracker::ComStaGuard;

    #[test]
    fn it_waits_for_what_was_begun_and_no_longer() {
        let _com = ComStaGuard::init();
        let hold = ShellHold::new();
        let deed = Deed::begin();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(deed);
        });
        let began = Instant::now();
        hold.wait(Duration::ZERO);
        assert!(began.elapsed() >= Duration::from_millis(250));
        worker.join().unwrap();
        let began = Instant::now();
        ShellHold::new().wait(Duration::ZERO);
        assert!(began.elapsed() < Duration::from_secs(2));
    }
}

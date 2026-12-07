//! Waiting on another thread without hanging this thread's windows.
//!
//! Other threads and processes send messages to a thread's windows and wait for the answer:
//! Explorer tells every window the work area changed when an appbar goes, and a settings change
//! (`SPIF_SENDCHANGE`) is told to every window. A thread that sleeps or joins while the thread it
//! waits on is waiting for such an answer never gets it: both hang, and the windows stay frozen
//! on screen. These waits answer those messages while they wait. Posted messages stay queued for
//! the thread's own loop.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, MWMO_NONE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_QS_SENDMESSAGE, PeekMessageW,
    QS_SENDMESSAGE,
};

/// The longest a wait sleeps before checking again.
const POLL: Duration = Duration::from_millis(10);

/// Waits until `done` holds or `deadline` passes. Returns whether `done` held in time.
pub fn wait_answering_messages(deadline: Instant, mut done: impl FnMut() -> bool) -> bool {
    loop {
        if done() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let slice = (deadline - now).min(POLL);
        // SAFETY: Waits on no handles; wakes early when a message is sent to this thread.
        unsafe {
            MsgWaitForMultipleObjectsEx(None, slice.as_millis() as u32, QS_SENDMESSAGE, MWMO_NONE);
        }
        answer_sent_messages();
    }
}

/// Joins `thread`, for at most until `deadline`. A thread still running then is left to end on
/// its own, or with the process. Returns whether it ended.
pub fn join_answering_messages<T>(thread: JoinHandle<T>, deadline: Instant) -> bool {
    if !wait_answering_messages(deadline, || thread.is_finished()) {
        return false;
    }
    let _ = thread.join();
    true
}

/// Answers the messages other threads sent this thread's windows (only those).
fn answer_sent_messages() {
    let mut msg = MSG::default();
    // SAFETY: With `PM_QS_SENDMESSAGE` the call only delivers sent messages to their windows;
    // `PM_NOREMOVE` leaves the posted ones in the queue.
    unsafe {
        let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
    }
}

/// Ends the process if it is still running `after` from now: a shell that quits must never stay
/// behind, frozen on screen or holding the single-instance lock, whatever it waits on. What it
/// did not put back, the recovery watchdog does (it is told only once the shell put it back).
pub fn end_process_after(after: Duration) {
    let _ = std::thread::Builder::new()
        .name("mako-exit-guard".to_string())
        .spawn(move || {
            std::thread::sleep(after);
            // SAFETY: Ends this process, as a crash would.
            unsafe {
                let _ = TerminateProcess(GetCurrentProcess(), 0);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_ends_when_done_or_at_its_deadline() {
        let start = Instant::now();
        assert!(wait_answering_messages(
            start + Duration::from_secs(5),
            || true
        ));
        assert!(start.elapsed() < Duration::from_secs(1));

        let start = Instant::now();
        assert!(!wait_answering_messages(
            start + Duration::from_millis(30),
            || false
        ));
        assert!(start.elapsed() >= Duration::from_millis(30));

        let mut checks = 0;
        assert!(wait_answering_messages(
            Instant::now() + Duration::from_secs(5),
            || {
                checks += 1;
                checks == 3
            }
        ));
    }

    #[test]
    fn a_join_gives_up_on_a_thread_that_does_not_end() {
        let quick = std::thread::spawn(|| {});
        assert!(join_answering_messages(
            quick,
            Instant::now() + Duration::from_secs(5)
        ));

        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let stuck = std::thread::spawn(move || {
            let _ = stop_rx.recv();
        });
        let start = Instant::now();
        assert!(!join_answering_messages(
            stuck,
            start + Duration::from_millis(30)
        ));
        assert!(start.elapsed() >= Duration::from_millis(30));
        drop(stop_tx);
    }
}

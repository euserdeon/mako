//! Waiting on another thread without hanging this thread's windows.
//!
//! Other threads and processes send messages to a thread's windows and wait for the answer:
//! Explorer tells every window the work area changed when an appbar goes, and a settings change
//! (`SPIF_SENDCHANGE`) is told to every window. A thread that sleeps or joins while the thread it
//! waits on is waiting for such an answer never gets it: both hang, and the windows stay frozen
//! on screen. These waits answer those messages while they wait. Posted messages stay queued for
//! the thread's own loop.
//!
//! Frame loops (a panel's or a menu's animation) also dispatch the thread's messages between
//! frames: `pump_for_frame` does it for a bounded time, so a queue that never empties cannot
//! starve the frames.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, MWMO_NONE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE, PM_QS_SENDMESSAGE, PM_REMOVE,
    PeekMessageW, PostQuitMessage, QS_SENDMESSAGE, WM_QUIT,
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

/// How long a frame loop dispatches messages before it draws its next frame. The queue can stay
/// full for as long as the pointer moves over the Dock, which draws on every move: a pump that
/// waited for it to empty froze a closing panel mid-fade for 18 s.
pub(crate) const FRAME_PUMP_BUDGET: Duration = Duration::from_millis(4);

/// What `pump_for_frame` did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pump {
    /// It dispatched everything queued.
    Drained,
    /// Its time ran out with messages still queued: draw the frame, they come next.
    OutOfTime,
    /// `handle` asked it to stop.
    Stopped,
    /// `WM_QUIT` came; it is posted again for the outer loop.
    Quit,
}

/// Hands this thread's queued messages to `handle` (which dispatches them, and returns `false`
/// to stop) for at most `FRAME_PUMP_BUDGET`, as a frame loop does between frames.
pub(crate) fn pump_for_frame(mut handle: impl FnMut(&MSG) -> bool) -> Pump {
    let deadline = Instant::now() + FRAME_PUMP_BUDGET;
    let mut msg = MSG::default();
    // SAFETY: Takes this thread's own queued messages; `handle` dispatches them.
    while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
        if msg.message == WM_QUIT {
            // SAFETY: Posts the quit again for the thread's outer loop.
            unsafe { PostQuitMessage(msg.wParam.0 as i32) };
            return Pump::Quit;
        }
        if !handle(&msg) {
            return Pump::Stopped;
        }
        if Instant::now() >= deadline {
            return Pump::OutOfTime;
        }
    }
    Pump::Drained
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

    /// Runs `f` on a thread of its own, so it has its own message queue (no windows).
    fn on_own_queue<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: Creates this thread's message queue.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            }
            f()
        })
        .join()
        .unwrap()
    }

    fn post_to_self(message: u32) {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW;
        // SAFETY: A message to this thread's own queue.
        unsafe {
            PostThreadMessageW(GetCurrentThreadId(), message, WPARAM(0), LPARAM(0)).unwrap();
        }
    }

    const WM_TEST: u32 = 0x8000 + 200;

    #[test]
    fn a_frame_pump_gives_way_to_the_frame_when_the_queue_never_empties() {
        let (pump, took, handled) = on_own_queue(|| {
            post_to_self(WM_TEST);
            let mut handled = 0;
            let start = Instant::now();
            // Every message brings another, as moving the pointer over the Dock does.
            let pump = pump_for_frame(|_| {
                handled += 1;
                post_to_self(WM_TEST);
                std::thread::sleep(Duration::from_millis(1));
                true
            });
            (pump, start.elapsed(), handled)
        });
        assert_eq!(pump, Pump::OutOfTime);
        assert!(handled >= 1);
        assert!(took < Duration::from_millis(100), "{took:?}");
    }

    #[test]
    fn a_frame_pump_drains_stops_and_passes_quit_on() {
        let drained = on_own_queue(|| {
            post_to_self(WM_TEST);
            post_to_self(WM_TEST);
            let mut handled = 0;
            let pump = pump_for_frame(|_| {
                handled += 1;
                true
            });
            (pump, handled)
        });
        assert_eq!(drained, (Pump::Drained, 2));

        let stopped = on_own_queue(|| {
            post_to_self(WM_TEST);
            pump_for_frame(|_| false)
        });
        assert_eq!(stopped, Pump::Stopped);

        let (quit, again) = on_own_queue(|| {
            // SAFETY: Posts a quit to this test thread's own queue.
            unsafe { PostQuitMessage(7) };
            let quit = pump_for_frame(|_| true);
            let mut msg = MSG::default();
            // SAFETY: Reads this thread's own queue.
            let again = unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool()
                && msg.message == WM_QUIT
                && msg.wParam.0 == 7;
            (quit, again)
        });
        assert_eq!(quit, Pump::Quit);
        assert!(again, "the quit is posted again for the outer loop");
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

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
//! starve the frames. At rest they sleep in `wait_and_pump`.

use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::WAIT_FAILED;
use windows::Win32::System::Threading::{GetCurrentProcess, INFINITE, TerminateProcess};
use windows::Win32::UI::WindowsAndMessaging::{
    MSG, MWMO_INPUTAVAILABLE, MWMO_NONE, MsgWaitForMultipleObjectsEx, PM_NOREMOVE,
    PM_QS_SENDMESSAGE, PM_REMOVE, PeekMessageW, PostQuitMessage, QS_ALLINPUT, QS_SENDMESSAGE,
    WM_QUIT,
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
    /// `handle` asked it to stop, or it could not wait.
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

/// Sleeps until this thread has a message, posted to it or sent to one of its windows, then hands
/// what is queued to `handle` as [`pump_for_frame`] does: for a loop at rest that looks at what
/// its windows were told. `GetMessageW` answers a sent message within itself and sleeps on.
pub(crate) fn wait_and_pump(handle: impl FnMut(&MSG) -> bool) -> Pump {
    // SAFETY: Waits on no handles, for this thread's messages alone.
    let woken = unsafe { MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
    if woken == WAIT_FAILED {
        return Pump::Stopped;
    }
    pump_for_frame(handle)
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

    /// `GetMessageW` answers a sent message within itself and sleeps on. A menu told that way that
    /// another window came forward was closing, and stood there until the mouse went over it.
    #[test]
    fn a_loop_at_rest_wakes_for_a_sent_message_too() {
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, HWND_MESSAGE, PostThreadMessageW, SMTO_NORMAL,
            SendMessageTimeoutW, WM_NULL, WS_POPUP,
        };
        use windows::core::w;
        let (tell, told) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            // SAFETY: A window for messages alone: never on a screen, never in front. This thread
            // makes it and takes it away.
            unsafe {
                let none = Default::default();
                let hwnd = CreateWindowExW(none, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None).unwrap();
                tell.send((hwnd.0 as isize, GetCurrentThreadId())).unwrap();
                let mut posted = 0;
                let pump = wait_and_pump(|_| {
                    posted += 1;
                    true
                });
                let _ = DestroyWindow(hwnd);
                (pump, posted)
            }
        });
        let (hwnd, thread) = told.recv().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        // SAFETY: An empty message to that window, given up on in time.
        unsafe { SendMessageTimeoutW(HWND(hwnd as *mut _), WM_NULL, WPARAM(0), LPARAM(0), SMTO_NORMAL, 2000, None) };
        let slept_on = Instant::now() + Duration::from_secs(2);
        while !waiter.is_finished() && Instant::now() < slept_on {
            std::thread::sleep(Duration::from_millis(5));
        }
        // One that sleeps on is woken all the same, and counts it.
        // SAFETY: A message to the thread, which may be over by now.
        let _ = unsafe { PostThreadMessageW(thread, WM_TEST, WPARAM(0), LPARAM(0)) };
        assert_eq!(waiter.join().unwrap(), (Pump::Drained, 0));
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

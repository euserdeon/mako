//! Takes a frozen animation off the screen if the animation worker stops responding.
//!
//! The overlay sits topmost over the desktop. If the worker gets stuck mid-animation (a
//! deadlock, a driver call that never returns), the overlay would show its last frame forever.
//! The worker marks when it starts working on a wake-up and when it goes back to waiting.
//! While it is working, a small thread checks on it. If one round of work runs past
//! `STALL_AFTER`, that thread hides the overlay; the worker clears its animations if it ever
//! comes back. Once the worker has done nothing for a whole check, the thread is parked, so an
//! idle desktop costs nothing; until then it looks on its own, and is not woken for every round.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, ShowWindowAsync};

#[cfg(not(test))]
use crate::probe_dwm_visual::capture_log;

/// One round of the worker's loop taking longer than this means it is stuck.
const STALL_AFTER: Duration = Duration::from_secs(2);
const CHECK_EVERY: Duration = Duration::from_millis(500);

struct Shared {
    base: Instant,
    /// When the current round of work started (ms since `base`, plus one), or 0 while waiting.
    busy_since: AtomicU64,
    /// Rounds started so far.
    rounds: AtomicU64,
    /// The watch thread is parked until a round starts.
    parked: AtomicBool,
    overlay: AtomicIsize,
    fired: AtomicBool,
}

pub(super) struct Watchdog {
    shared: Arc<Shared>,
    thread: Option<Thread>,
}

impl Watchdog {
    pub(super) fn start(overlay: HWND) -> Self {
        let shared = Arc::new(Shared {
            base: Instant::now(),
            busy_since: AtomicU64::new(0),
            rounds: AtomicU64::new(0),
            parked: AtomicBool::new(false),
            overlay: AtomicIsize::new(overlay.0 as isize),
            fired: AtomicBool::new(false),
        });
        let watched = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("mako-win-anim-watchdog".into())
            .spawn(move || watch(&watched))
            .ok()
            .map(|handle| handle.thread().clone());
        Self { shared, thread }
    }

    /// The worker woke up and is working.
    pub(super) fn busy(&self) {
        let since = self.shared.base.elapsed().as_millis() as u64 + 1;
        self.shared.busy_since.store(since, Ordering::Release);
        // Before looking at `parked`, which the watch thread sets before it looks at `rounds`:
        // one of the two sees the other.
        self.shared.rounds.fetch_add(1, Ordering::SeqCst);
        if self.shared.parked.load(Ordering::SeqCst)
            && self.shared.parked.swap(false, Ordering::SeqCst)
            && let Some(t) = &self.thread
        {
            t.unpark();
        }
    }

    /// The worker is going back to waiting.
    pub(super) fn idle(&self) {
        self.shared.busy_since.store(0, Ordering::Release);
    }

    /// Whether the overlay was hidden because the worker was stuck (once per stall).
    pub(super) fn take_fired(&self) -> bool {
        self.shared.fired.swap(false, Ordering::AcqRel)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        // Ends the watch thread: an overlay of 0 tells it to stop.
        self.shared.overlay.store(0, Ordering::Release);
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }
}

fn watch(shared: &Shared) {
    let mut fired_for = 0u64;
    let mut seen_rounds = None;
    loop {
        let overlay = shared.overlay.load(Ordering::Acquire);
        if overlay == 0 {
            return;
        }
        let since = shared.busy_since.load(Ordering::Acquire);
        let rounds = shared.rounds.load(Ordering::SeqCst);
        if since == 0 && seen_rounds == Some(rounds) {
            // Nothing since the last check: parked until the worker's next round.
            shared.parked.store(true, Ordering::SeqCst);
            if shared.rounds.load(Ordering::SeqCst) == rounds {
                thread::park();
            }
            shared.parked.store(false, Ordering::SeqCst);
            continue;
        }
        seen_rounds = Some(rounds);
        let busy_for = (shared.base.elapsed().as_millis() as u64 + 1).saturating_sub(since);
        if since != 0 && busy_for >= STALL_AFTER.as_millis() as u64 && since != fired_for {
            fired_for = since;
            // SAFETY: Posts a hide to the overlay window; does not wait for its (stuck) thread.
            let _ = unsafe { ShowWindowAsync(HWND(overlay as *mut c_void), SW_HIDE) };
            shared.fired.store(true, Ordering::Release);
            #[cfg(not(test))]
            capture_log(&format!(
                "genie: worker stuck for {busy_for} ms, overlay hidden"
            ));
        }
        thread::park_timeout(CHECK_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stuck_round_is_reported_once_and_a_quick_one_never() {
        // A window handle that is not a window: hiding it does nothing.
        let dog = Watchdog::start(HWND(std::ptr::null_mut::<c_void>().wrapping_add(1)));
        dog.busy();
        dog.idle();
        thread::sleep(STALL_AFTER + CHECK_EVERY);
        assert!(!dog.take_fired(), "a quick round must not count as stuck");

        dog.busy();
        thread::sleep(STALL_AFTER + CHECK_EVERY * 2);
        assert!(dog.take_fired(), "a round past the limit must be reported");
        thread::sleep(CHECK_EVERY * 2);
        assert!(!dog.take_fired(), "the same stall is reported once");
        dog.idle();
    }

    #[test]
    fn the_watch_sleeps_through_rounds_and_parks_once_they_stop() {
        let dog = Watchdog::start(HWND(std::ptr::null_mut::<c_void>().wrapping_add(1)));
        let parked = || dog.shared.parked.load(Ordering::SeqCst);
        thread::sleep(CHECK_EVERY * 3);
        assert!(parked(), "nothing to watch yet");

        dog.busy();
        dog.idle();
        assert!(!parked(), "the first round wakes it");
        let until = Instant::now() + CHECK_EVERY * 3;
        while Instant::now() < until {
            thread::sleep(Duration::from_millis(8));
            assert!(
                !parked(),
                "between rounds it looks on its own: they need not wake it"
            );
            dog.busy();
            dog.idle();
        }
        thread::sleep(CHECK_EVERY * 3);
        assert!(parked(), "rounds stopped");
        assert!(!dog.take_fired());
    }
}

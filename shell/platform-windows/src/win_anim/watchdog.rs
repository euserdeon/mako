//! Takes a frozen animation off the screen if the animation worker stops responding.
//!
//! The overlay sits topmost over the desktop. If the worker gets stuck mid-animation (a
//! deadlock, a driver call that never returns), the overlay would show its last frame forever.
//! The worker marks when it starts working on a wake-up and when it goes back to waiting.
//! While it is working, a small thread checks on it. If one round of work runs past
//! `STALL_AFTER`, that thread hides the overlay; the worker clears its animations if it ever
//! comes back. While the worker waits, the thread is parked, so an idle desktop costs nothing.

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
    /// Monotonic counter bumped on every `busy()` call so the watch thread stays awake for one
    /// grace period (`CHECK_EVERY`) during active animations instead of parking and being
    /// unparked 120 times per second.
    busy_epoch: AtomicU64,
    /// `true` while the watch thread is parked indefinitely waiting for the next `idle -> busy`
    /// transition (Dekker `SeqCst` handshake with `busy_since`).
    parked: AtomicBool,
    overlay: AtomicIsize,
    /// The worker is stuck. The Dock looks at it too, to do without the worker meanwhile.
    fired: Arc<AtomicBool>,
    #[cfg(test)]
    unparks: AtomicU64,
}

pub(super) struct Watchdog {
    shared: Arc<Shared>,
    thread: Option<Thread>,
}

impl Watchdog {
    pub(super) fn start(overlay: HWND, fired: Arc<AtomicBool>) -> Self {
        let shared = Arc::new(Shared {
            base: Instant::now(),
            busy_since: AtomicU64::new(0),
            busy_epoch: AtomicU64::new(0),
            parked: AtomicBool::new(false),
            overlay: AtomicIsize::new(overlay.0 as isize),
            fired,
            #[cfg(test)]
            unparks: AtomicU64::new(0),
        });
        let watched = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("mako-win-anim-watchdog".into())
            .spawn(move || watch(&watched))
            .ok()
            .map(|handle| handle.thread().clone());
        Self { shared, thread }
    }

    /// The worker woke up and is working. Only unparks the watchdog thread when it is actually
    /// parked indefinitely (the `idle -> busy` transition); during a 120 Hz animation this is
    /// purely atomic stores with zero kernel wakeups.
    pub(super) fn busy(&self) {
        let since = self.shared.base.elapsed().as_millis() as u64 + 1;
        self.shared.busy_epoch.fetch_add(1, Ordering::Relaxed);
        self.shared.busy_since.store(since, Ordering::SeqCst);
        if self.shared.parked.load(Ordering::SeqCst)
            && self.shared.parked.swap(false, Ordering::SeqCst)
            && let Some(t) = &self.thread
        {
            #[cfg(test)]
            self.shared.unparks.fetch_add(1, Ordering::Relaxed);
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

    #[cfg(test)]
    fn unpark_count(&self) -> u64 {
        self.shared.unparks.load(Ordering::Relaxed)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        // Ends the watch thread: an overlay of 0 tells it to stop.
        self.shared.overlay.store(0, Ordering::SeqCst);
        if let Some(t) = &self.thread {
            t.unpark();
        }
    }
}

fn watch(shared: &Shared) {
    let mut fired_for = 0u64;
    let mut last_epoch = 0u64;
    loop {
        let overlay = shared.overlay.load(Ordering::Acquire);
        if overlay == 0 {
            return;
        }
        let since = shared.busy_since.load(Ordering::Acquire);
        if since == 0 {
            let epoch = shared.busy_epoch.load(Ordering::Acquire);
            if epoch != last_epoch {
                // Activity happened since our last check: keep polling at `CHECK_EVERY` for one
                // grace interval so 120 Hz frames don't re-park and unpark on every tick.
                last_epoch = epoch;
                thread::park_timeout(CHECK_EVERY);
                continue;
            }
            // Truly idle: park indefinitely (0% CPU) using a SeqCst Dekker check against `busy`.
            shared.parked.store(true, Ordering::SeqCst);
            if shared.busy_since.load(Ordering::SeqCst) == 0
                && shared.overlay.load(Ordering::SeqCst) != 0
            {
                thread::park();
            }
            shared.parked.store(false, Ordering::Release);
            continue;
        }
        last_epoch = shared.busy_epoch.load(Ordering::Relaxed);
        let busy_for = (shared.base.elapsed().as_millis() as u64 + 1).saturating_sub(since);
        if busy_for >= STALL_AFTER.as_millis() as u64 && since != fired_for {
            fired_for = since;
            // SAFETY: Posts a hide to the overlay window; does not wait for its (stuck) thread.
            let _ = unsafe { ShowWindowAsync(HWND(overlay as *mut c_void), SW_HIDE) };
            shared.fired.store(true, Ordering::Release);
            #[cfg(not(test))]
            capture_log(&format!("genie: worker stuck for {busy_for} ms, overlay hidden"));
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
        let dog = Watchdog::start(HWND(std::ptr::null_mut::<c_void>().wrapping_add(1)), Arc::default());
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
    fn rapid_frames_unpark_watchdog_at_most_once_per_burst() {
        let dog = Watchdog::start(HWND(std::ptr::null_mut::<c_void>().wrapping_add(1)), Arc::default());
        // Let the watchdog thread park initially.
        thread::sleep(Duration::from_millis(30));
        for _ in 0..120 {
            dog.busy();
            dog.idle();
            thread::sleep(Duration::from_millis(2));
        }
        let unparks = dog.unpark_count();
        assert!(
            unparks <= 2,
            "120 rapid busy/idle frames should not unpark on every tick (got {unparks})"
        );
    }
}

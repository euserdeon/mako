//! A message for each refresh of the display while something moves, and none at rest. A message,
//! as a menu or a drag runs a loop of its own, under which the desktop goes on moving.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use shell_core::ScreenRect;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::window::WM_APP_FRAME;
use crate::display_clock::{DisplayClock, Refreshes, display_holding};

#[derive(Default)]
struct Wanted {
    /// Where things move. `None` at rest.
    place: Option<ScreenRect>,
    stop: bool,
}

struct Shared {
    wanted: Mutex<Wanted>,
    changed: Condvar,
    /// A message is on its way: a busy desktop gets one for all the refreshes it missed.
    asked: AtomicBool,
    /// When the last refresh was, in microseconds since `began`.
    last: AtomicU64,
    began: Instant,
}

/// The thread that waits for the refreshes. It sleeps while nothing moves.
pub(super) struct Frames {
    shared: Arc<Shared>,
    /// The refresh the last frame was for.
    before: Option<u64>,
}

impl Frames {
    /// `hub` gets a `WM_APP_FRAME` for each refresh.
    pub(super) fn new(hub: HWND) -> Self {
        let shared = Arc::new(Shared {
            wanted: Mutex::default(),
            changed: Condvar::new(),
            asked: AtomicBool::new(false),
            last: AtomicU64::new(0),
            began: Instant::now(),
        });
        let (own, hub) = (Arc::clone(&shared), hub.0 as isize);
        let _ = std::thread::Builder::new()
            .name("mako-desktop-frames".into())
            .stack_size(256 * 1024)
            .spawn(move || run(&own, hub));
        Self { shared, before: None }
    }

    /// Something moves in this part of the screen from now on, or nothing does.
    pub(super) fn follow(&mut self, place: Option<ScreenRect>) {
        let Ok(mut wanted) = self.shared.wanted.lock() else {
            return;
        };
        if wanted.place != place {
            if wanted.place.is_none() {
                self.before = None;
            }
            wanted.place = place;
            self.shared.changed.notify_one();
        }
    }

    /// A message came. Returns the seconds from the refresh of the last frame to the newest one,
    /// which are even where the times at which messages are handled are not.
    pub(super) fn next(&mut self) -> f32 {
        self.shared.asked.store(false, Ordering::Release);
        let now = self.shared.last.load(Ordering::Acquire);
        let before = self.before.replace(now);
        // The first one after a rest counts as a refresh of 120 Hz.
        before.map_or(1.0 / 120.0, |before| now.saturating_sub(before) as f32 / 1e6)
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        if let Ok(mut wanted) = self.shared.wanted.lock() {
            wanted.stop = true;
            self.shared.changed.notify_one();
        }
    }
}

fn run(shared: &Shared, hub: isize) {
    loop {
        let place = {
            let Ok(wanted) = shared.wanted.lock() else {
                return;
            };
            let still = |wanted: &mut Wanted| wanted.place.is_none() && !wanted.stop;
            let Ok(wanted) = shared.changed.wait_while(wanted, still) else {
                return;
            };
            if wanted.stop {
                return;
            }
            wanted.place
        };
        let clock = place.and_then(DisplayClock::of);
        // On DWM's own display its refreshes are waited for here: `DwmFlush` comes late.
        let mut refreshes = Refreshes::default();
        if let Some(display) = place.and_then(display_holding) {
            refreshes.follow(display);
        }
        while shared.wanted.lock().is_ok_and(|wanted| !wanted.stop && wanted.place == place) {
            if let Some(clock) = &clock {
                clock.arm();
                // SAFETY: The clock owns its event. A display being turned off may never refresh.
                let _ = unsafe { WaitForSingleObject(clock.handle(), 100) };
            } else {
                refreshes.wait();
            }
            let now = shared.began.elapsed().as_micros() as u64;
            shared.last.store(now, Ordering::Release);
            if !shared.asked.swap(true, Ordering::AcqRel) {
                let hub = HWND(hub as *mut std::ffi::c_void);
                // SAFETY: A message to the desktop's own window; one that is gone gets none.
                if unsafe { PostMessageW(Some(hub), WM_APP_FRAME, WPARAM(0), LPARAM(0)) }.is_err() {
                    shared.asked.store(false, Ordering::Release);
                }
            }
        }
    }
}

//! The window that comes forward next, looked at before it is asked for.
//!
//! A window comes forward in an animation of its picture, and Windows takes two to ten refreshes to
//! give the first one of a window. While the switcher is on the screen the window it would open is
//! known: its capture begins there and then, and letting go of `Alt` finds the picture made.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};

use shell_core::WindowId;

use crate::dwm_capture::WakeEvent;

use super::capture::Elsewhere;

/// Tells the window animations which window may be asked to come forward next.
#[derive(Clone, Default)]
pub struct NextForward(Arc<Next>);

#[derive(Default)]
struct Next {
    /// The window, 0 for none.
    window: AtomicIsize,
    /// What wakes the animations, while they run.
    wake: Mutex<Option<Arc<WakeEvent>>>,
}

impl NextForward {
    /// `window` is the one that would come forward now, or none would.
    pub(crate) fn choose(&self, window: Option<WindowId>) {
        let raw = window.map_or(0, |window| window.0 as isize);
        if self.0.window.swap(raw, Ordering::AcqRel) != raw
            && let Ok(wake) = self.0.wake.lock()
            && let Some(wake) = wake.as_ref()
        {
            wake.signal();
        }
    }

    pub(super) fn chosen(&self) -> Option<isize> {
        Some(self.0.window.load(Ordering::Acquire)).filter(|&raw| raw != 0)
    }

    /// Who is told of the next choice.
    pub(super) fn wakes(&self, wake: Arc<WakeEvent>) {
        if let Ok(mut told) = self.0.wake.lock() {
            *told = Some(wake);
        }
    }

    /// The animations that had `wake` ended. Those that began meanwhile, as one that was stuck took
    /// its time to end, are told still.
    pub(super) fn wakes_no_more(&self, wake: &Arc<WakeEvent>) {
        if let Ok(mut told) = self.0.wake.lock()
            && told.as_ref().is_some_and(|told| Arc::ptr_eq(told, wake))
        {
            *told = None;
        }
    }
}

/// A capture made on a thread of its own (`PendingWgcSession::start_apart`).
pub(super) type Starting<S> = Receiver<Option<Elsewhere<S>>>;

/// What there is of the window that comes forward, as it does.
pub(super) enum Seen<S> {
    There(S),
    /// Its capture is being made.
    Starting(Starting<S>),
}

/// The capture of the window chosen now.
pub(super) struct Ahead<S> {
    of: Option<isize>,
    starting: Option<Starting<S>>,
    session: Option<S>,
}

impl<S> Default for Ahead<S> {
    fn default() -> Self {
        Self { of: None, starting: None, session: None }
    }
}

impl<S> Ahead<S> {
    /// Follows the choice: `start` begins the capture of a window, if that one is worth it. One at a
    /// time is begun, however fast the windows are gone through.
    pub(super) fn tend(
        &mut self,
        chosen: Option<isize>,
        start: impl FnOnce(isize) -> Option<Starting<S>>,
    ) {
        if let Some(starting) = &self.starting {
            match starting.try_recv() {
                Ok(made) => self.session = made.map(Elsewhere::here),
                Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => return,
            }
            self.starting = None;
        }
        if chosen != self.of {
            self.of = chosen;
            self.session = None;
            self.starting = chosen.and_then(start);
        }
    }

    pub(super) fn session(&self) -> Option<&S> {
        self.session.as_ref()
    }

    /// Hands over what there is of `window`, which comes forward now. It is looked at anew only once
    /// another was chosen, or none: the switcher that chose it is still going.
    pub(super) fn take(&mut self, window: isize) -> Option<Seen<S>> {
        if self.of != Some(window) {
            return None;
        }
        match self.starting.take() {
            Some(starting) => Some(Seen::Starting(starting)),
            None => self.session.take().map(Seen::There),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Sender, channel};

    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::WaitForSingleObject;

    type Made = Sender<Option<Elsewhere<&'static str>>>;

    fn begin(ahead: &mut Ahead<&'static str>, window: isize) -> Made {
        let (made, starting) = channel();
        ahead.tend(Some(window), |asked| {
            assert_eq!(asked, window);
            Some(starting)
        });
        made
    }

    fn none(_: isize) -> Option<Starting<&'static str>> {
        panic!("a capture was begun again");
    }

    #[test]
    fn the_window_chosen_is_seen_by_the_time_it_comes_forward() {
        let mut ahead = Ahead::default();
        let made = begin(&mut ahead, 7);
        made.send(Some(Elsewhere::of("seven"))).unwrap();
        ahead.tend(Some(7), none);
        assert_eq!(ahead.session(), Some(&"seven"));
        assert!(ahead.take(8).is_none(), "of another window");
        assert!(matches!(ahead.take(7), Some(Seen::There("seven"))));
        // The switcher is still on its way out, with the same window chosen.
        ahead.tend(Some(7), none);
        assert!(ahead.session().is_none() && ahead.take(7).is_none());
    }

    #[test]
    fn letting_go_at_once_waits_for_the_capture_that_was_begun() {
        let mut ahead = Ahead::default();
        let made = begin(&mut ahead, 7);
        let Some(Seen::Starting(starting)) = ahead.take(7) else {
            panic!("it was begun");
        };
        made.send(Some(Elsewhere::of("seven"))).unwrap();
        assert_eq!(starting.recv().unwrap().map(Elsewhere::here), Some("seven"));
    }

    #[test]
    fn going_through_the_windows_begins_one_capture_at_a_time() {
        let mut ahead = Ahead::default();
        let made = begin(&mut ahead, 1);
        for passed in 2..6 {
            ahead.tend(Some(passed), none);
        }
        assert!(ahead.take(5).is_none(), "nothing was seen of it yet");
        made.send(Some(Elsewhere::of("one"))).unwrap();
        // The one it stopped at, and not those passed over: what came of the first goes.
        let made = begin(&mut ahead, 5);
        assert!(ahead.session().is_none());
        made.send(Some(Elsewhere::of("five"))).unwrap();
        ahead.tend(Some(5), none);
        assert_eq!(ahead.session(), Some(&"five"));
    }

    #[test]
    fn nothing_is_captured_once_the_switcher_is_gone() {
        let mut ahead = Ahead::default();
        let made = begin(&mut ahead, 7);
        made.send(Some(Elsewhere::of("seven"))).unwrap();
        ahead.tend(Some(7), none);
        ahead.tend(None, none);
        assert!(ahead.session().is_none());
        // One whose capture could not be made is not tried again and again.
        drop(begin(&mut ahead, 9));
        ahead.tend(Some(9), none);
        ahead.tend(Some(9), none);
        assert!(ahead.take(9).is_none());
    }

    #[test]
    fn the_animations_are_woken_once_for_each_choice() {
        let next = NextForward::default();
        // With no animations to tell, it is only kept.
        next.choose(Some(WindowId(3)));
        assert_eq!(next.chosen(), Some(3));
        let wake = Arc::new(WakeEvent::new().unwrap());
        next.wakes(Arc::new(WakeEvent::new().unwrap()));
        let before = next.0.wake.lock().unwrap().clone().unwrap();
        next.wakes(Arc::clone(&wake));
        // Those from before end only now.
        next.wakes_no_more(&before);
        let woken = || {
            // SAFETY: Looks at a live event of this test's, which that resets.
            let seen = unsafe { WaitForSingleObject(wake.handle(), 0) };
            seen == WAIT_OBJECT_0
        };
        next.choose(Some(WindowId(3)));
        assert!(!woken(), "nothing changed");
        next.choose(Some(WindowId(4)));
        assert!(woken());
        assert!(!woken());
        next.choose(None);
        assert!(woken() && next.chosen().is_none());
        next.wakes_no_more(&wake);
        next.choose(Some(WindowId(5)));
        assert!(!woken(), "nobody is there to be told");
    }
}

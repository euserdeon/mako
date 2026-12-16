//! One listener for top-level windows that change place, size or state, for every part of Mako
//! that needs to know.
//!
//! Windows reports a change of place (`EVENT_OBJECT_LOCATIONCHANGE`) for the pointer too, and for
//! text cursors, controls and whatever scrolls: up to hundreds of times a second while someone
//! works. Each thread with a hook of its own wakes for every one of them. Here one thread does,
//! drops all that is not a window, and tells the rest. The same thread hears when a window starts
//! and stops being dragged, so that comes in order with the moves of the drag.

use std::sync::{Mutex, mpsc};
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_MOVESIZEEND,
    EVENT_SYSTEM_MOVESIZESTART, GA_ROOT, GetAncestor, GetMessageW, MSG, OBJID_CARET, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_QUIT,
};

/// Called on the listener's thread: it has to be quick, and not add or drop a `WindowMoves`.
type Told = Box<dyn Fn(WindowMove) + Send>;

/// What a top-level window of another app did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowMove {
    /// It moved, or was resized, maximized or restored: dragged or not.
    Moved(HWND),
    /// The user took hold of it, to move or to resize it.
    DragStarted(HWND),
    /// The user let go of it.
    DragEnded(HWND),
    /// Its text cursor went elsewhere in it: the window inside of it that has the cursor.
    Caret(HWND),
}

struct Listeners {
    next_id: u64,
    told: Vec<(u64, Told)>,
    /// The thread with the hook, while anyone listens.
    thread_id: Option<u32>,
}

impl Listeners {
    const fn new() -> Self {
        Self {
            next_id: 0,
            told: Vec::new(),
            thread_id: None,
        }
    }

    fn add(&mut self, told: Told) -> u64 {
        self.next_id += 1;
        self.told.push((self.next_id, told));
        self.next_id
    }

    /// Whether that was the last one.
    fn remove(&mut self, id: u64) -> bool {
        self.told.retain(|(other, _)| *other != id);
        self.told.is_empty()
    }

    fn tell(&self, what: WindowMove) {
        for (_, told) in &self.told {
            told(what);
        }
    }
}

static LISTENERS: Mutex<Listeners> = Mutex::new(Listeners::new());

/// Tells what other apps' top-level windows do (`WindowMove`), until dropped. Once the drop returns, nothing more is told.
pub(crate) struct WindowMoves {
    id: u64,
}

impl WindowMoves {
    pub(crate) fn watch(told: impl Fn(WindowMove) + Send + 'static) -> Option<Self> {
        let mut listeners = LISTENERS.lock().ok()?;
        if listeners.thread_id.is_none() {
            listeners.thread_id = Some(start_thread()?);
        }
        Some(Self {
            id: listeners.add(Box::new(told)),
        })
    }
}

impl Drop for WindowMoves {
    fn drop(&mut self) {
        let Ok(mut listeners) = LISTENERS.lock() else {
            return;
        };
        if listeners.remove(self.id)
            && let Some(thread_id) = listeners.thread_id.take()
        {
            // SAFETY: Ends that thread's message loop; it takes its hook with it.
            let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        }
    }
}

fn start_thread() -> Option<u32> {
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("mako-window-moves".into())
        .spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: Out-of-context hooks, called by the message loop below and removed after
            // it. The peek gives this thread its message queue before anyone posts to it.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let hook = |first, last| {
                    SetWinEventHook(
                        first,
                        last,
                        None,
                        Some(moved),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    )
                };
                let moves = hook(EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE);
                let _ = tx.send((!moves.is_invalid()).then(|| GetCurrentThreadId()));
                if moves.is_invalid() {
                    return;
                }
                // Without this one a drag is told as any other move.
                let drags = hook(EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND);
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWinEvent(moves);
                if !drags.is_invalid() {
                    let _ = UnhookWinEvent(drags);
                }
            }
        })
        .ok()?;
    rx.recv().ok().flatten()
}

unsafe extern "system" fn moved(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _thread: u32,
    _time: u32,
) {
    if id_object == OBJID_CARET.0 && !hwnd.0.is_null() {
        if let Ok(listeners) = LISTENERS.lock() {
            listeners.tell(WindowMove::Caret(hwnd));
        }
        return;
    }
    if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.0.is_null() {
        return;
    }
    // SAFETY: Plain read.
    if unsafe { GetAncestor(hwnd, GA_ROOT) } != hwnd {
        return;
    }
    let what = match event {
        EVENT_SYSTEM_MOVESIZESTART => WindowMove::DragStarted(hwnd),
        EVENT_SYSTEM_MOVESIZEEND => WindowMove::DragEnded(hwnd),
        _ => WindowMove::Moved(hwnd),
    };
    if let Ok(listeners) = LISTENERS.lock() {
        listeners.tell(what);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn everyone_listening_is_told_and_nobody_after_leaving() {
        let count = || Arc::new(AtomicUsize::new(0));
        let (dock, capture) = (count(), count());
        let mut listeners = Listeners::new();
        let add = |listeners: &mut Listeners, to: &Arc<AtomicUsize>| {
            let to = Arc::clone(to);
            listeners.add(Box::new(move |_| {
                to.fetch_add(1, Ordering::Relaxed);
            }))
        };
        let first = add(&mut listeners, &dock);
        let second = add(&mut listeners, &capture);
        assert_ne!(first, second);
        listeners.tell(WindowMove::Moved(HWND::default()));
        assert!(!listeners.remove(first), "one is left");
        listeners.tell(WindowMove::DragEnded(HWND::default()));
        assert_eq!(dock.load(Ordering::Relaxed), 1);
        assert_eq!(capture.load(Ordering::Relaxed), 2);
        assert!(listeners.remove(second), "the last one ends the thread");
    }
}

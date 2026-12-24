//! The engine's own tooltip, kept off the screen, and told of.
//!
//! WebView2 has no setting, flag or DevTools method against it. It is a small window of the
//! engine's process, made anew for each tooltip half a second after the mouse stops, and gone as
//! soon as the mouse, a key or the page ends it. Windows tells of both here (`EVENT_OBJECT_CREATE`
//! and `_DESTROY`, out of context: a message to this program, nothing goes into the engine's), and
//! the window is hidden as it is made, before the engine has drawn anything in it.
//!
//! The hook has a thread of its own, as the window's may be busy with a frame just then. It sleeps
//! until Windows has something to tell. Pages are not touched at all.

use std::cell::RefCell;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CHILDID_SELF, DispatchMessageW, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetMessageW,
    GetWindow, GetWindowLongPtrW, MSG, OBJID_WINDOW, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindowAsync,
    WINEVENT_OUTOFCONTEXT, WM_QUIT, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};

use crate::app_window::AppWakeHandle;

/// What became of a tooltip of the engine's, by its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Told {
    Came(isize),
    Gone(isize),
}

/// One Sonari window told of the engine's tooltips.
struct Ear {
    id: u64,
    wake: AppWakeHandle,
    told: Vec<Told>,
}

#[derive(Default)]
struct Heard {
    ears: Vec<Ear>,
    next: u64,
    /// The engine's tooltips there are now.
    tips: Vec<isize>,
    /// Those of them left as they are ([`Hearing::let_be`]).
    left: Vec<isize>,
}

impl Heard {
    fn tell(&mut self, what: Told) {
        for ear in &mut self.ears {
            ear.told.push(what);
            ear.wake.wake();
        }
    }

    /// The engine made window `tip`, a tooltip, or shows it: whether it is to be hidden.
    fn came(&mut self, tip: isize) -> bool {
        if self.left.contains(&tip) {
            return false;
        }
        if !self.tips.contains(&tip) {
            self.tips.push(tip);
            self.tell(Told::Came(tip));
        }
        true
    }

    /// Window `raw` of the engine's is gone, a tooltip or not.
    fn gone(&mut self, raw: isize) {
        self.left.retain(|w| *w != raw);
        let before = self.tips.len();
        self.tips.retain(|w| *w != raw);
        if self.tips.len() != before {
            self.tell(Told::Gone(raw));
        }
    }
}

/// An engine listened to: its process, the hook's thread and what it heard.
struct Engine {
    process: u32,
    thread: u32,
    heard: Arc<Mutex<Heard>>,
}

/// Windows of one engine share its hook.
static ENGINES: Mutex<Vec<Engine>> = Mutex::new(Vec::new());

thread_local! {
    /// What the hook of this thread tells.
    static HEARD: RefCell<Option<Arc<Mutex<Heard>>>> = const { RefCell::new(None) };
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps an engine's own tooltips off the screen, and tells of them, until dropped.
pub(super) struct Hearing {
    id: u64,
    heard: Arc<Mutex<Heard>>,
}

impl Hearing {
    /// Of the engine that is `process`; `wake` is woken with each thing told. `None` when Windows
    /// gives no hook: the engine's tooltips stay as they are.
    pub(super) fn new(process: u32, wake: AppWakeHandle) -> Option<Self> {
        let mut engines = lock(&ENGINES);
        let known = engines.iter().find(|e| e.process == process).map(|e| e.heard.clone());
        let heard = match known {
            Some(heard) => heard,
            None => {
                let heard = Arc::new(Mutex::new(Heard::default()));
                let thread = listen(process, heard.clone())?;
                engines.push(Engine { process, thread, heard: heard.clone() });
                heard
            }
        };
        let id = {
            let mut heard = lock(&heard);
            heard.next += 1;
            let id = heard.next;
            heard.ears.push(Ear { id, wake, told: Vec::new() });
            id
        };
        Some(Self { id, heard })
    }

    /// What was told since the last time.
    pub(super) fn take(&self) -> Vec<Told> {
        let mut heard = lock(&self.heard);
        heard.ears.iter_mut().find(|e| e.id == self.id).map(|e| std::mem::take(&mut e.told)).unwrap_or_default()
    }

    /// Shows the engine's tooltip `tip` after all: what it says could not be read.
    pub(super) fn let_be(&self, tip: isize) {
        let mut heard = lock(&self.heard);
        if heard.tips.contains(&tip) && !heard.left.contains(&tip) {
            heard.left.push(tip);
            // SAFETY: Asks a window to show; one gone meanwhile answers with an error.
            let _ = unsafe { ShowWindowAsync(HWND(tip as *mut core::ffi::c_void), SW_SHOWNOACTIVATE) };
        }
    }
}

impl Drop for Hearing {
    fn drop(&mut self) {
        let mut engines = lock(&ENGINES);
        let mut heard = lock(&self.heard);
        heard.ears.retain(|e| e.id != self.id);
        if !heard.ears.is_empty() {
            return;
        }
        engines.retain(|e| {
            let mine = Arc::ptr_eq(&e.heard, &self.heard);
            if mine {
                // SAFETY: A message to a thread of this program: it unhooks and ends.
                let _ = unsafe { PostThreadMessageW(e.thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
            }
            !mine
        });
    }
}

/// Starts the thread that listens to `process`, and gives its number once it does.
fn listen(process: u32, heard: Arc<Mutex<Heard>>) -> Option<u32> {
    let (ready, started) = channel();
    std::thread::Builder::new()
        .name("sonari-tooltips".into())
        .spawn(move || {
            HEARD.with(|mine| *mine.borrow_mut() = Some(heard));
            let mut msg = MSG::default();
            // SAFETY: An out-of-context hook called on this thread, by its messages, and removed on
            // it. The queue is made before anybody is told where to post.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                let hook = SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_SHOW, None, Some(on_window), process, 0, WINEVENT_OUTOFCONTEXT);
                let hooked = !hook.is_invalid();
                let _ = ready.send(hooked.then(|| GetCurrentThreadId()));
                if !hooked {
                    return;
                }
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWinEvent(hook);
            }
        })
        .ok()?;
    started.recv_timeout(Duration::from_secs(2)).ok().flatten()
}

unsafe extern "system" fn on_window(_hook: HWINEVENTHOOK, event: u32, hwnd: HWND, object: i32, child: i32, _thread: u32, _time: u32) {
    if object != OBJID_WINDOW.0 || child != CHILDID_SELF as i32 {
        return;
    }
    let raw = hwnd.0 as isize;
    // Out of the cell first: what is told may come back here.
    let Some(heard) = HEARD.with(|mine| mine.borrow().clone()) else {
        return;
    };
    if event == EVENT_OBJECT_DESTROY {
        lock(&heard).gone(raw);
    } else if is_tooltip(hwnd) && lock(&heard).came(raw) {
        // SAFETY: Asks another window to hide; it does so on its own thread, before it draws.
        let _ = unsafe { ShowWindowAsync(hwnd, SW_HIDE) };
    }
}

/// Whether window `hwnd` of the engine's is a page's tooltip.
fn is_tooltip(hwnd: HWND) -> bool {
    let mut name = [0u16; 32];
    // SAFETY: Reads of a window, which may be gone by now: they say nothing then.
    unsafe {
        let length = GetClassNameW(hwnd, &mut name).max(0) as usize;
        let style = |hwnd: HWND| GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let owner = GetWindow(hwnd, GW_OWNER).ok().filter(|owner| !owner.is_invalid()).map(style);
        looks_like_tooltip(&String::from_utf16_lossy(&name[..length]), style(hwnd), owner)
    }
}

/// Of the windows the engine makes, only a tooltip lets the mouse through: lists, calendars and the
/// like do not. One of a window that can be in front (DevTools') is not a page's.
fn looks_like_tooltip(class: &str, style: u32, owner: Option<u32>) -> bool {
    class == "Chrome_WidgetWin_1" && style & WS_EX_TRANSPARENT.0 != 0 && owner.is_some_and(|owner| owner & WS_EX_NOACTIVATE.0 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pages_tooltip_is_taken_for_one() {
        // As measured on WebView2 159: a tooltip just made, a `<select>`'s list, a page's own window.
        assert!(looks_like_tooltip("Chrome_WidgetWin_1", 0x0820_0028, Some(0x0828_0080)));
        assert!(!looks_like_tooltip("Chrome_WidgetWin_1", 0x0828_0080, Some(0x0828_0080)));
        assert!(!looks_like_tooltip("OleMainThreadWndClass", 0x20, Some(0x0828_0080)));
        // DevTools' tooltips are its own business, and a window of nobody's is no tooltip.
        assert!(!looks_like_tooltip("Chrome_WidgetWin_1", 0x0820_0028, Some(0x0000_0100)));
        assert!(!looks_like_tooltip("Chrome_WidgetWin_1", 0x0820_0028, None));
    }

    fn heard_by(ears: u64) -> Heard {
        let ears = (0..ears).map(|id| Ear { id, wake: AppWakeHandle::noop_for_test(), told: Vec::new() }).collect();
        Heard { ears, ..Heard::default() }
    }

    #[test]
    fn a_tooltip_is_told_of_once_and_hidden_each_time_it_shows() {
        let mut heard = heard_by(2);
        assert!(heard.came(7), "as it is made");
        assert!(heard.came(7), "as it is shown");
        heard.gone(7);
        heard.gone(9);
        for ear in &heard.ears {
            assert_eq!(ear.told, [Told::Came(7), Told::Gone(7)], "every window is told, of tooltips only");
        }
    }

    #[test]
    fn one_let_be_is_not_hidden_again_until_it_is_gone() {
        let mut heard = heard_by(1);
        heard.came(7);
        heard.left.push(7);
        assert!(!heard.came(7));
        heard.gone(7);
        assert!(heard.came(7), "the number may be another tooltip's later");
    }
}

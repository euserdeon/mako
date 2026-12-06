//! Catches a click on a window's own minimize button a moment before the app sees it.
//!
//! Windows only reports a minimize (`EVENT_SYSTEM_MINIMIZESTART`) once the window is already
//! gone, so a genie started from that event always shows one empty frame first. A low-level
//! mouse hook (it runs in this process, nothing is injected into the apps) sees the release on
//! the minimize button before the app processes it: the worker then puts the genie's first
//! frame on screen over the still-visible window, and holds it until the window minimizes.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GA_ROOT, GetAncestor, GetMessageW, GetWindowRect,
    GetWindowThreadProcessId, HC_ACTION, HHOOK, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCHITTEST, WM_QUIT,
    WindowFromPoint,
};

use super::WorkerCmd;
use crate::dwm_capture::WakeEvent;

const HTMINBUTTON: isize = 8;
/// Longest the hook holds the mouse release while the first genie frame goes up.
const ACK_WAIT: Duration = Duration::from_millis(45);

pub(super) type Ack = Arc<(Mutex<bool>, Condvar)>;

struct HookState {
    queue: Arc<Mutex<VecDeque<WorkerCmd>>>,
    wake: Arc<WakeEvent>,
    armed: Option<isize>,
}

thread_local! {
    static STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

pub(super) struct CaptionWatch {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl CaptionWatch {
    pub(super) fn start(
        queue: Arc<Mutex<VecDeque<WorkerCmd>>>,
        wake: Arc<WakeEvent>,
    ) -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = thread::Builder::new()
            .name("mako-caption-watch".into())
            .spawn(move || {
                STATE.with(|s| {
                    *s.borrow_mut() = Some(HookState {
                        queue,
                        wake,
                        armed: None,
                    });
                });
                // SAFETY: Low-level hook on this thread, removed before it exits.
                let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) };
                let tid = unsafe { GetCurrentThreadId() };
                let _ = tx.send(hook.is_ok().then_some(tid));
                let Ok(hook) = hook else {
                    return;
                };
                let mut msg = MSG::default();
                // SAFETY: Standard message loop; the hook is called from inside it.
                unsafe {
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let _ = UnhookWindowsHookEx(hook);
                }
            })
            .ok()?;
        let thread_id = rx.recv().ok().flatten()?;
        Some(Self {
            thread_id,
            thread: Some(thread),
        })
    }
}

impl Drop for CaptionWatch {
    fn drop(&mut self) {
        // SAFETY: Ends the hook thread's message loop.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let msg = wparam.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP {
            // SAFETY: For `WH_MOUSE_LL`, `lparam` points to an `MSLLHOOKSTRUCT`.
            let pt = unsafe { (*(lparam.0 as *const MSLLHOOKSTRUCT)).pt };
            on_button(msg, pt);
        }
    }
    // SAFETY: Always pass the event on unchanged.
    unsafe { CallNextHookEx(Some(HHOOK::default()), code, wparam, lparam) }
}

fn on_button(msg: u32, pt: POINT) {
    let target = minimize_button_under(pt);
    STATE.with(|s| {
        let mut state = s.borrow_mut();
        let Some(state) = state.as_mut() else {
            return;
        };
        if msg == WM_LBUTTONDOWN {
            state.armed = target;
            if let Some(hwnd) = target {
                push(state, WorkerCmd::CaptionArm { hwnd });
            }
            return;
        }
        let armed = state.armed.take();
        let Some(hwnd) = target.filter(|h| Some(*h) == armed) else {
            return;
        };
        let ack: Ack = Arc::new((Mutex::new(false), Condvar::new()));
        push(
            state,
            WorkerCmd::CaptionMinimize {
                hwnd,
                ack: Arc::clone(&ack),
            },
        );
        let (lock, cv) = &*ack;
        if let Ok(done) = lock.lock() {
            let _ = cv.wait_timeout_while(done, ACK_WAIT, |done| !*done);
        }
    });
}

fn push(state: &HookState, cmd: WorkerCmd) {
    if let Ok(mut q) = state.queue.lock() {
        q.push_back(cmd);
    }
    state.wake.signal();
}

/// The top-level window whose minimize button is under `pt`, if any. Asks the window itself
/// (`WM_NCHITTEST`, bounded and hang-aware) only when `pt` is near its caption buttons.
fn minimize_button_under(pt: POINT) -> Option<isize> {
    // SAFETY: Read-only window queries; the hit test is a bounded `SendMessageTimeoutW`.
    unsafe {
        let child = WindowFromPoint(pt);
        if child.is_invalid() {
            return None;
        }
        let root = GetAncestor(child, GA_ROOT);
        if root.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(root, Some(&mut pid));
        if pid == std::process::id() {
            return None;
        }
        let mut win = RECT::default();
        GetWindowRect(root, &mut win).ok()?;
        let mut buttons = RECT::default();
        let near = if DwmGetWindowAttribute(
            root,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&mut buttons as *mut RECT).cast::<c_void>(),
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            && buttons.right > buttons.left
        {
            pt.x >= win.left + buttons.left - 12
                && pt.x <= win.left + buttons.right + 12
                && pt.y >= win.top + buttons.top - 8
                && pt.y <= win.top + buttons.bottom + 12
        } else {
            pt.y <= win.top + 64 && pt.x >= win.right - 320
        };
        if !near {
            return None;
        }
        let mut hit = 0usize;
        let lparam = LPARAM(((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize));
        let sent = SendMessageTimeoutW(
            root,
            WM_NCHITTEST,
            WPARAM(0),
            lparam,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            25,
            Some(&mut hit),
        );
        (sent.0 != 0 && hit as isize == HTMINBUTTON).then_some(root.0 as isize)
    }
}

pub(super) fn signal(ack: &Ack) {
    let (lock, cv) = &**ack;
    if let Ok(mut done) = lock.lock() {
        *done = true;
        cv.notify_all();
    }
}


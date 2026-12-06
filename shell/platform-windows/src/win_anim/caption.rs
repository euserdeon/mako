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
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GA_ROOT, GetAncestor, GetClassNameW, GetMessageW,
    GetWindowRect,
    GetWindowThreadProcessId, HC_ACTION, HHOOK, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_MOUSE_LL, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCHITTEST, WM_QUIT,
    WindowFromPoint,
};

use super::WorkerCmd;
use crate::dwm_capture::WakeEvent;

const HTCLIENT: isize = 1;
const HTCAPTION: isize = 2;
const HTMINBUTTON: isize = 8;
const HTMAXBUTTON: isize = 9;
/// Longest the hook holds the mouse release while a fresh capture is taken and the first
/// genie frame goes up (well under the system's low-level hook timeout).
const ACK_WAIT: Duration = Duration::from_millis(90);
/// Widest caption button searched for when an app draws its own (Firefox: 46 px at 100%).
const MAX_BUTTON_PX: i32 = 140;
/// Firefox's own caption buttons at 100% scale: 46 px wide, at most this tall.
const MOZILLA_BUTTON_W: f32 = 46.0;
const MOZILLA_BUTTON_H: f32 = 44.0;
/// Most time spent asking an app where its maximize button is, per click.
const PROBE_BUDGET: Duration = Duration::from_millis(20);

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
    // A release matters only after a press on a minimize button: skip the probing otherwise.
    if msg == WM_LBUTTONUP
        && STATE.with(|s| s.borrow().as_ref().is_none_or(|st| st.armed.is_none()))
    {
        return;
    }
    let under = caption_under(pt);
    let target = under.filter(|c| c.minimize).map(|c| c.hwnd);
    STATE.with(|s| {
        let mut state = s.borrow_mut();
        let Some(state) = state.as_mut() else {
            return;
        };
        if msg == WM_LBUTTONDOWN {
            state.armed = target;
            // Any press in the caption buttons' corner refreshes the window's snapshot, so a
            // minimize that follows animates the window as it looks now.
            if let Some(c) = under {
                push(
                    state,
                    WorkerCmd::CaptionArm {
                        hwnd: c.hwnd,
                        hit: c.hit,
                        minimize: c.minimize,
                    },
                );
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

/// A press near the caption buttons of a top-level window.
#[derive(Clone, Copy)]
struct CaptionHit {
    hwnd: isize,
    /// What the window said is under the cursor (`WM_NCHITTEST`).
    hit: isize,
    /// It is on the window's minimize button.
    minimize: bool,
}

/// Asks `root` what is at `pt` (`WM_NCHITTEST`, bounded and hang-aware).
///
/// SAFETY: `root` is a window handle; the call is a bounded `SendMessageTimeoutW`.
unsafe fn hit_test(root: HWND, pt: POINT) -> Option<isize> {
    let mut hit = 0usize;
    let lparam = LPARAM(((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize));
    // SAFETY: See the function contract.
    let sent = unsafe {
        SendMessageTimeoutW(
            root,
            WM_NCHITTEST,
            WPARAM(0),
            lparam,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            25,
            Some(&mut hit),
        )
    };
    (sent.0 != 0).then_some(hit as isize)
}

/// The top-level window whose caption buttons are near `pt`, if any, and whether `pt` is on
/// its minimize button. Only windows that say so are asked: `HTMINBUTTON` from the window, or,
/// for apps that draw their own buttons and only report the maximize button (Firefox), a
/// button-sized slot just left of that maximize button.
fn caption_under(pt: POINT) -> Option<CaptionHit> {
    // SAFETY: Read-only window queries; hit tests are bounded `SendMessageTimeoutW` calls.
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
        let near_dwm = DwmGetWindowAttribute(
            root,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            (&mut buttons as *mut RECT).cast::<c_void>(),
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            && buttons.right > buttons.left
            && pt.x >= win.left + buttons.left - 12
            && pt.x <= win.left + buttons.right + 12
            && pt.y >= win.top + buttons.top - 8
            && pt.y <= win.top + buttons.bottom + 12;
        let near_corner = pt.y <= win.top + 88 && pt.x >= win.right - 420;
        if !near_dwm && !near_corner {
            return None;
        }
        let hwnd = root.0 as isize;
        let hit = hit_test(root, pt)?;
        let drawn_by_app = hit == HTCLIENT || hit == HTCAPTION;
        let minimize = hit == HTMINBUTTON
            || (drawn_by_app
                && match mozilla_minimize_slot(root, pt) {
                    Some(on_slot) => on_slot,
                    None => left_of_maximize_button(root, pt),
                });
        Some(CaptionHit {
            hwnd,
            hit,
            minimize,
        })
    }
}

/// For Firefox and Thunderbird, which draw their own buttons and may not report any of them:
/// whether `pt` is on the minimize button, the third 46 px slot from the right of the visible
/// frame's top edge. `None` for other apps.
///
/// SAFETY: `root` is a window handle.
unsafe fn mozilla_minimize_slot(root: HWND, pt: POINT) -> Option<bool> {
    let mut class = [0u16; 64];
    // SAFETY: Valid buffer for the class name.
    let len = unsafe { GetClassNameW(root, &mut class) }.max(0) as usize;
    if String::from_utf16_lossy(&class[..len]) != "MozillaWindowClass" {
        return None;
    }
    let mut frame = RECT::default();
    // SAFETY: Read-only DWM query into a RECT-sized buffer.
    unsafe {
        DwmGetWindowAttribute(
            root,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut frame as *mut RECT).cast::<c_void>(),
            std::mem::size_of::<RECT>() as u32,
        )
    }
    .ok()?;
    // SAFETY: Read-only query.
    let dpi = unsafe { GetDpiForWindow(root) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let w = (MOZILLA_BUTTON_W * scale).round() as i32;
    let h = (MOZILLA_BUTTON_H * scale).round() as i32;
    Some(
        pt.y >= frame.top
            && pt.y < frame.top + h
            && pt.x >= frame.right - 3 * w
            && pt.x < frame.right - 2 * w,
    )
}

/// Whether `pt` sits in the button-sized slot just left of the window's maximize button,
/// found by asking the window along the row to the right of `pt`.
///
/// SAFETY: `root` is a window handle; every probe is a bounded `SendMessageTimeoutW`.
unsafe fn left_of_maximize_button(root: HWND, pt: POINT) -> bool {
    const STEP: i32 = 2;
    // A slow app never holds the mouse up for long: give up past this budget.
    let budget = Instant::now() + PROBE_BUDGET;
    let at = |x: i32| {
        if Instant::now() >= budget {
            return None;
        }
        // SAFETY: See the function contract.
        unsafe { hit_test(root, POINT { x, y: pt.y }) }
    };
    // Start of the maximize button, within one button's width to the right.
    let mut start = None;
    let mut x = pt.x + STEP;
    while x <= pt.x + MAX_BUTTON_PX {
        match at(x) {
            Some(HTMAXBUTTON) => {
                start = Some(x);
                break;
            }
            Some(HTCLIENT | HTCAPTION) => {}
            _ => return false,
        }
        x += STEP;
    }
    let Some(start) = start else {
        return false;
    };
    // Its width; the minimize button left of it is the same size.
    let mut end = start;
    while end < start + MAX_BUTTON_PX && at(end + STEP) == Some(HTMAXBUTTON) {
        end += STEP;
    }
    let width = end + STEP - start;
    width >= 16 && start - pt.x <= width
}

pub(super) fn signal(ack: &Ack) {
    let (lock, cv) = &**ack;
    if let Ok(mut done) = lock.lock() {
        *done = true;
        cv.notify_all();
    }
}



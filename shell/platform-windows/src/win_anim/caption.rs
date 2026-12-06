//! Catches a click on a window's own minimize or close button a moment before the app sees it.
//!
//! Windows only reports a minimize (`EVENT_SYSTEM_MINIMIZESTART`) or a close (`EVENT_OBJECT_HIDE`)
//! once the window is already gone, so an animation started from that event always shows an
//! empty frame first, from whatever snapshot was cached. A low-level mouse hook (it runs in this
//! process, nothing is injected into the apps) sees the press and the release on the button
//! before the app does: the press starts a fresh capture of the window, and the release puts the
//! animation's first frame on screen over the still-visible window, held until it really goes.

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
use crate::probe_dwm_visual::capture_log;

const HTCLIENT: isize = 1;
const HTCAPTION: isize = 2;
const HTMINBUTTON: isize = 8;
const HTMAXBUTTON: isize = 9;
const HTCLOSE: isize = 20;
/// Longest the hook holds the mouse release while a fresh capture is taken and the first
/// animation frame goes up (well under the system's low-level hook timeout).
const ACK_WAIT: Duration = Duration::from_millis(90);
/// Widest caption button searched for when an app draws its own (Firefox: 46 px at 100%).
const MAX_BUTTON_PX: i32 = 140;
/// How far in from the window's left edge Mac-style buttons are looked for.
const LEFT_BUTTONS_SCAN_PX: i32 = 180;
/// How far the release may drift up or down from the press and still count as a click.
const RELEASE_SLOP_PX: i32 = 12;
/// Most time spent asking an app where its buttons are, per click.
const PROBE_BUDGET: Duration = Duration::from_millis(20);

/// A window button the hook acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptionButton {
    Minimize,
    Close,
}

pub(super) type Ack = Arc<(Mutex<bool>, Condvar)>;

struct HookState {
    queue: Arc<Mutex<VecDeque<WorkerCmd>>>,
    wake: Arc<WakeEvent>,
    armed: Option<Armed>,
}

/// The button the mouse went down on.
#[derive(Clone, Copy)]
struct Armed {
    hwnd: isize,
    button: CaptionButton,
    /// Where an app's self-drawn button is: `(left, right, press y)`. The release is checked
    /// against it, because right after the press the app is busy and too slow to ask again.
    zone: Option<(i32, i32, i32)>,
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
    if msg == WM_LBUTTONUP {
        on_release(pt);
        return;
    }
    let under = caption_under(pt);
    STATE.with(|s| {
        let mut state = s.borrow_mut();
        let Some(state) = state.as_mut() else {
            return;
        };
        state.armed = under.and_then(|c| {
            c.button.map(|button| Armed {
                hwnd: c.hwnd,
                button,
                zone: c.zone.map(|(l, r)| (l, r, pt.y)),
            })
        });
        // Any press near the caption buttons refreshes the window's snapshot, so a minimize
        // or close that follows animates the window as it looks now.
        if let Some(c) = under {
            push(
                state,
                WorkerCmd::CaptionArm {
                    hwnd: c.hwnd,
                    hit: c.hit,
                    button: c.button,
                },
            );
        }
    });
}

/// The mouse came up: if it is still on the button it went down on, the app is about to act
/// on it, so the worker puts the animation's first frame up now (the hook holds the release
/// until it is on screen, at most `ACK_WAIT`).
fn on_release(pt: POINT) {
    let Some(armed) = STATE.with(|s| s.borrow_mut().as_mut().and_then(|st| st.armed.take())) else {
        return;
    };
    let still_on = released_on(armed, pt);
    capture_log(&format!(
        "genie: caption release hwnd={:#x} button={:?} on_button={still_on}",
        armed.hwnd, armed.button
    ));
    if !still_on {
        return;
    }
    let (hwnd, button) = (armed.hwnd, armed.button);
    STATE.with(|s| {
        let state = s.borrow();
        let Some(state) = state.as_ref() else {
            return;
        };
        let ack: Ack = Arc::new((Mutex::new(false), Condvar::new()));
        push(
            state,
            WorkerCmd::CaptionRelease {
                hwnd,
                button,
                ack: Arc::clone(&ack),
            },
        );
        let (lock, cv) = &*ack;
        if let Ok(done) = lock.lock() {
            let _ = cv.wait_timeout_while(done, ACK_WAIT, |done| !*done);
        }
    });
}

/// Whether the release at `pt` is on the armed button. A self-drawn button is checked against
/// where it was found on the press, with no call into the app; a button the window reports
/// itself takes one hit test.
fn released_on(armed: Armed, pt: POINT) -> bool {
    // SAFETY: Read-only window queries; the hit test is a bounded `SendMessageTimeoutW`.
    unsafe {
        let child = WindowFromPoint(pt);
        if child.is_invalid() {
            return false;
        }
        let root = GetAncestor(child, GA_ROOT);
        if root.0 as isize != armed.hwnd {
            return false;
        }
        if let Some((left, right, y)) = armed.zone {
            return pt.x >= left && pt.x < right && (pt.y - y).abs() <= RELEASE_SLOP_PX;
        }
        let want = match armed.button {
            CaptionButton::Minimize => HTMINBUTTON,
            CaptionButton::Close => HTCLOSE,
        };
        hit_test(root, pt) == Some(want)
    }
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
    /// The minimize or close button under the cursor, if any.
    button: Option<CaptionButton>,
    /// The x range of that button when the app draws it itself (found by probing its row).
    zone: Option<(i32, i32)>,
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

/// The top-level window whose caption buttons are near `pt`, if any, and which of its buttons
/// `pt` is on. Windows that report their buttons (`HTMINBUTTON`, `HTCLOSE`) are taken at their
/// word. Apps that draw their own are read from the shape of their caption row: three
/// button-sized client islands at the left edge (Mac-style, close first), or the button-sized
/// slot just left of a reported maximize button.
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
        let mut frame = win;
        let _ = DwmGetWindowAttribute(
            root,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut frame as *mut RECT).cast::<c_void>(),
            std::mem::size_of::<RECT>() as u32,
        );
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
        let top_row = pt.y <= frame.top + 88;
        let near_corner = top_row
            && (pt.x >= frame.right - 420 || pt.x <= frame.left + LEFT_BUTTONS_SCAN_PX);
        if !near_dwm && !near_corner {
            return None;
        }
        let hwnd = root.0 as isize;
        let hit = hit_test(root, pt)?;
        let (button, zone) = match hit {
            HTMINBUTTON => (Some(CaptionButton::Minimize), None),
            HTCLOSE => (Some(CaptionButton::Close), None),
            HTCLIENT if pt.x <= frame.left + LEFT_BUTTONS_SCAN_PX => {
                match left_button_islands(root, pt, frame.left) {
                    Some((b, l, r)) => (Some(b), Some((l, r))),
                    None => (None, None),
                }
            }
            HTCLIENT | HTCAPTION => match left_of_maximize_button(root, pt) {
                Some(zone) => (Some(CaptionButton::Minimize), Some(zone)),
                None => (None, None),
            },
            _ => (None, None),
        };
        Some(CaptionHit {
            hwnd,
            hit,
            button,
            zone,
        })
    }
}

/// Runs of one hit-test answer along the row of `pt` from `x0` to `x1`: `(start, end, hit)`,
/// `end` exclusive. `None` if the app is too slow to map the row.
///
/// SAFETY: `root` is a window handle; every probe is a bounded `SendMessageTimeoutW`.
unsafe fn row_runs(root: HWND, y: i32, x0: i32, x1: i32) -> Option<Vec<(i32, i32, isize)>> {
    const STEP: i32 = 2;
    let budget = Instant::now() + PROBE_BUDGET;
    let mut runs: Vec<(i32, i32, isize)> = Vec::new();
    let mut x = x0;
    while x < x1 {
        if Instant::now() >= budget {
            return None;
        }
        // SAFETY: See the function contract.
        let hit = unsafe { hit_test(root, POINT { x, y }) }?;
        match runs.last_mut() {
            Some(run) if run.2 == hit => run.1 = x + STEP,
            _ => runs.push((x, x + STEP, hit)),
        }
        x += STEP;
    }
    Some(runs)
}

/// Mac-style buttons an app draws at the left of its caption (Firefox themes, some Electron
/// apps): exactly three button-sized client islands, each between caption, before anything
/// else in the row. They are close, minimize and maximize, in that order.
///
/// SAFETY: `root` is a window handle; every probe is a bounded `SendMessageTimeoutW`.
unsafe fn left_button_islands(
    root: HWND,
    pt: POINT,
    left: i32,
) -> Option<(CaptionButton, i32, i32)> {
    // SAFETY: See the function contract.
    let runs = unsafe { row_runs(root, pt.y, left, left + LEFT_BUTTONS_SCAN_PX) }?;
    islands_button(&runs, pt.x)
}

/// See [`left_button_islands`]: which of three leading button islands `x` is on, and where
/// that island starts and ends.
fn islands_button(runs: &[(i32, i32, isize)], x: i32) -> Option<(CaptionButton, i32, i32)> {
    let mut islands = Vec::new();
    for (i, &(start, end, hit)) in runs.iter().enumerate() {
        if hit != HTCLIENT {
            continue;
        }
        let bounded = i > 0 && i + 1 < runs.len() && runs[i + 1].2 != HTCLIENT;
        if !bounded || !(6..=60).contains(&(end - start)) {
            // The rest of the row (tabs, toolbar): the buttons come before it.
            break;
        }
        islands.push((start, end));
    }
    if islands.len() != 3 {
        return None;
    }
    let k = islands.iter().position(|&(s, e)| x >= s && x < e)?;
    let (start, end) = islands[k];
    match k {
        0 => Some((CaptionButton::Close, start, end)),
        1 => Some((CaptionButton::Minimize, start, end)),
        _ => None,
    }
}

/// The x range of the button-sized slot just left of the window's maximize button, if `pt` is
/// in it, found by asking the window along the row to the right of `pt`.
///
/// SAFETY: `root` is a window handle; every probe is a bounded `SendMessageTimeoutW`.
unsafe fn left_of_maximize_button(root: HWND, pt: POINT) -> Option<(i32, i32)> {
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
            _ => return None,
        }
        x += STEP;
    }
    let start = start?;
    // Its width; the minimize button left of it is the same size.
    let mut end = start;
    while end < start + MAX_BUTTON_PX && at(end + STEP) == Some(HTMAXBUTTON) {
        end += STEP;
    }
    let width = end + STEP - start;
    (width >= 16 && start - pt.x <= width).then_some((start - width, start))
}

pub(super) fn signal(ack: &Ack) {
    let (lock, cv) = &**ack;
    if let Ok(mut done) = lock.lock() {
        *done = true;
        cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_leading_islands_are_close_minimize_maximize() {
        // The row of a Firefox theme with Mac-style buttons, as the window reports it.
        let runs = [
            (0, 12, HTCAPTION),
            (12, 24, HTCLIENT),
            (24, 32, HTCAPTION),
            (32, 44, HTCLIENT),
            (44, 52, HTCAPTION),
            (52, 64, HTCLIENT),
            (64, 74, HTCAPTION),
            (74, 180, HTCLIENT),
        ];
        assert_eq!(islands_button(&runs, 17), Some((CaptionButton::Close, 12, 24)));
        assert_eq!(islands_button(&runs, 38), Some((CaptionButton::Minimize, 32, 44)));
        assert_eq!(islands_button(&runs, 58), None, "maximize is left alone");
        assert_eq!(islands_button(&runs, 28), None, "caption between the buttons");
        assert_eq!(islands_button(&runs, 100), None, "the tab strip");
    }

    #[test]
    fn a_plain_tab_row_has_no_buttons() {
        let runs = [(0, 74, HTCAPTION), (74, 120, HTCLIENT), (120, 130, HTCAPTION), (130, 180, HTCLIENT)];
        assert_eq!(islands_button(&runs, 100), None);
        let two = [(0, 12, HTCAPTION), (12, 24, HTCLIENT), (24, 32, HTCAPTION), (32, 44, HTCLIENT), (44, 180, HTCAPTION)];
        assert_eq!(islands_button(&two, 17), None, "two islands are not a button set");
    }
}

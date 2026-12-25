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
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GA_ROOT, GetAncestor, GetForegroundWindow, GetMessageW,
    GetWindowRect, GetWindowThreadProcessId, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT,
    KBDLLHOOKSTRUCT_FLAGS, LLKHF_ALTDOWN, MSG, MSLLHOOKSTRUCT, PostThreadMessageW,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_NCHITTEST, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WindowFromPoint,
    GWL_STYLE, GetClassNameW, GetWindowLongW, WS_MINIMIZEBOX,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_F4, VK_LWIN, VK_RWIN, VK_W,
};

use super::WorkerCmd;
use crate::dwm_capture::WakeEvent;
use crate::app_window::{WindowButtonKind, window_button_query_message};
use crate::probe_dwm_visual::capture_log;

const HTCLIENT: isize = 1;
const HTCAPTION: isize = 2;
const HTMINBUTTON: isize = 8;
const HTMAXBUTTON: isize = 9;
const HTCLOSE: isize = 20;
/// While a hook runs, no input reaches any app: these three are the longest it ever takes.
///
/// A press is let through after this long even if the app under it has not said yet what was
/// pressed; the answer is still taken when it comes, in time for the release.
const PRESS_WAIT: Duration = Duration::from_millis(8);
/// A mouse release, all told: finding it still on the button, and the first animation frame
/// going up over the window (11 ms in the median, 18 ms for nine in ten).
const RELEASE_WAIT: Duration = Duration::from_millis(50);
/// A shortcut key: as a release, but the window's capture may have to be started too.
const KEY_WAIT: Duration = Duration::from_millis(60);
/// How far the mouse may move between press and release and still be on the very same spot of
/// the button, with no need to ask the app again.
const SAME_SPOT_PX: i32 = 2;
/// Widest caption button searched for when an app draws its own (Firefox: 46 px at 100%).
const MAX_BUTTON_PX: i32 = 140;
/// How far in from the window's left edge Mac-style buttons are looked for.
const LEFT_BUTTONS_SCAN_PX: i32 = 180;
/// The buttons corner at 100% scale: as tall as a caption, three Windows buttons wide.
const CORNER_H: f32 = 40.0;
const CORNER_W: f32 = 140.0;
/// How far the release may drift up or down from the press and still count as a click.
const RELEASE_SLOP_PX: i32 = 12;
/// Most time spent mapping an app's caption row, per click (on the probe's thread).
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
    /// What the last press near some caption buttons was on.
    probe: Option<Probe>,
    /// A shortcut key is held down: its auto-repeat is not a new shortcut.
    key_held: bool,
}

/// A screen rectangle `(left, top, right, bottom)`, right and bottom exclusive.
type Zone = (i32, i32, i32, i32);

fn zone_contains(z: Zone, pt: POINT) -> bool {
    pt.x >= z.0 && pt.y >= z.1 && pt.x < z.2 && pt.y < z.3
}

/// What the mouse went down on: a known minimize or close button, or (`button: None`) the
/// corner where an app that tells Windows nothing draws its own buttons.
#[derive(Clone, Copy, Debug)]
struct Armed {
    hwnd: isize,
    /// Where the press was.
    at: POINT,
    button: Option<CaptionButton>,
    /// Where the release must land, for anything the app draws itself. The release is checked
    /// against it, because right after the press the app is busy and too slow to ask again.
    zone: Option<Zone>,
}

/// Asks apps what a press was on, on a thread of its own: an app slow to answer must not hold
/// up the mouse for everyone.
struct Probe {
    jobs: Sender<(u64, POINT)>,
    answer: Arc<(Mutex<Answer>, Condvar)>,
    thread: JoinHandle<()>,
}

/// The answer about one press.
#[derive(Default)]
struct Answer {
    press: u64,
    ready: bool,
    armed: Option<Armed>,
}

impl Probe {
    /// `look` finds what is at a point and tells the worker about it.
    fn start(look: impl Fn(POINT) -> Option<Armed> + Send + 'static) -> Option<Self> {
        let (jobs, queue) = mpsc::channel::<(u64, POINT)>();
        let answer = Arc::new((Mutex::new(Answer::default()), Condvar::new()));
        let out = Arc::clone(&answer);
        let thread = thread::Builder::new()
            .name("mako-caption-probe".into())
            .spawn(move || {
                while let Ok(mut job) = queue.recv() {
                    // Only the last press matters.
                    while let Ok(newer) = queue.try_recv() {
                        job = newer;
                    }
                    let (press, pt) = job;
                    let armed = look(pt);
                    let (lock, cv) = &*out;
                    if let Ok(mut answer) = lock.lock()
                        && answer.press == press
                    {
                        answer.ready = true;
                        answer.armed = armed;
                        cv.notify_all();
                    }
                }
            })
            .ok()?;
        Some(Self {
            jobs,
            answer,
            thread,
        })
    }

    /// Asks about a press at `pt`, and gives the answer up to `wait` to come.
    fn press(&self, pt: POINT, wait: Duration) {
        let (lock, cv) = &*self.answer;
        let Ok(mut answer) = lock.lock() else {
            return;
        };
        *answer = Answer {
            press: answer.press.wrapping_add(1),
            ..Answer::default()
        };
        if self.jobs.send((answer.press, pt)).is_ok() {
            let _ = cv.wait_timeout_while(answer, wait, |answer| !answer.ready);
        }
    }

    /// A press on nothing of interest: whatever was known of the one before is over.
    fn forget(&self) {
        if let Ok(mut answer) = self.answer.0.lock() {
            *answer = Answer {
                press: answer.press.wrapping_add(1),
                ready: true,
                armed: None,
            };
        }
    }

    /// What the last press was on, once: an answer still to come is given up to `wait`.
    fn take(&self, wait: Duration) -> Option<Armed> {
        let (lock, cv) = &*self.answer;
        let answer = lock.lock().ok()?;
        // Nothing pressed yet, and nothing on its way.
        if answer.press == 0 {
            return None;
        }
        let (mut answer, _) = cv
            .wait_timeout_while(answer, wait, |answer| !answer.ready)
            .ok()?;
        answer.armed.take()
    }

    fn stop(self) {
        drop(self.jobs);
        let _ = self.thread.join();
    }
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
                let (to, waker) = (Arc::clone(&queue), Arc::clone(&wake));
                let probe = Probe::start(move |pt| {
                    let hit = caption_under(pt)?;
                    // Any press near the caption buttons refreshes the window's snapshot, so a
                    // minimize or close that follows animates the window as it looks now.
                    push(
                        &to,
                        &waker,
                        WorkerCmd::CaptionArm {
                            hwnd: hit.hwnd,
                            hit: hit.hit,
                            button: hit.button,
                        },
                    );
                    let buttons = hit.button.is_some() || hit.zone.is_some();
                    // Something of the app's own, as a tab with its close button.
                    if !buttons && hit.hit == HTCLIENT {
                        push(&to, &waker, WorkerCmd::MayClose { hwnd: hit.hwnd });
                    }
                    buttons.then_some(Armed {
                        hwnd: hit.hwnd,
                        at: pt,
                        button: hit.button,
                        zone: hit.zone,
                    })
                });
                STATE.with(|s| {
                    *s.borrow_mut() = Some(HookState {
                        queue,
                        wake,
                        probe,
                        key_held: false,
                    });
                });
                // The pointer waits for this thread on every move, however busy the machine is.
                // SAFETY: Raises the current thread's own priority.
                let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) };
                // SAFETY: Low-level hooks on this thread, removed before it exits.
                let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) };
                let keys = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), None, 0) }.ok();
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
                    if let Some(keys) = keys {
                        let _ = UnhookWindowsHookEx(keys);
                    }
                }
                let state = STATE.with(|s| s.borrow_mut().take());
                if let Some(probe) = state.and_then(|state| state.probe) {
                    probe.stop();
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

unsafe extern "system" fn key_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: For `WH_KEYBOARD_LL`, `lparam` points to a `KBDLLHOOKSTRUCT`.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        on_key(wparam.0 as u32, key.vkCode, key.flags);
    }
    // SAFETY: Always pass the event on unchanged.
    unsafe { CallNextHookEx(Some(HHOOK::default()), code, wparam, lparam) }
}

/// What pressing a key does to the foreground window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyMeans {
    /// It closes (Alt+F4).
    Close,
    /// It minimizes (Win+Down).
    Minimize,
    /// It closes what the window shows, and the window with it when that was all it had (Ctrl+W
    /// and Ctrl+F4 on a tab, Ctrl+Shift+W).
    MayClose,
}

fn key_means(vk: u32, ctrl: bool, alt: bool, win: bool) -> Option<KeyMeans> {
    let is = |key: VIRTUAL_KEY| vk == u32::from(key.0);
    match (ctrl, alt, win) {
        (_, true, false) if is(VK_F4) => Some(KeyMeans::Close),
        (_, _, true) if is(VK_DOWN) => Some(KeyMeans::Minimize),
        (true, false, false) if is(VK_W) || is(VK_F4) => Some(KeyMeans::MayClose),
        _ => None,
    }
}

/// Alt+F4 closes and Win+Down minimizes the foreground window: like a caption click, the
/// window is captured and the animation's first frame put over it before the app acts. A key that
/// only may close it has its close drawn ahead, unseen, and is not held back.
fn on_key(msg: u32, vk: u32, flags: KBDLLHOOKSTRUCT_FLAGS) {
    let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    if ![VK_F4, VK_DOWN, VK_W].iter().any(|key| vk == u32::from(key.0)) {
        return;
    }
    if up {
        STATE.with(|s| {
            if let Some(st) = s.borrow_mut().as_mut() {
                st.key_held = false;
            }
        });
        return;
    }
    if !down {
        return;
    }
    // SAFETY: Read-only key state queries.
    let held = |key: VIRTUAL_KEY| unsafe { (GetAsyncKeyState(i32::from(key.0)) as u16 & 0x8000) != 0 };
    let win = held(VK_LWIN) || held(VK_RWIN);
    let button = match key_means(vk, held(VK_CONTROL), (flags.0 & LLKHF_ALTDOWN.0) != 0, win) {
        Some(KeyMeans::Close) => CaptionButton::Close,
        Some(KeyMeans::Minimize) => CaptionButton::Minimize,
        // Held down it closes one tab after another: each may be the last.
        Some(KeyMeans::MayClose) => {
            if let Some(hwnd) = foreground_of_another() {
                STATE.with(|s| {
                    if let Some(st) = s.borrow().as_ref() {
                        push(&st.queue, &st.wake, WorkerCmd::MayClose { hwnd });
                    }
                });
            }
            return;
        }
        None => return,
    };
    let repeat = STATE.with(|s| {
        s.borrow_mut()
            .as_mut()
            .is_none_or(|st| std::mem::replace(&mut st.key_held, true))
    });
    if repeat {
        return;
    }
    let Some(hwnd) = foreground_of_another() else {
        return;
    };
    send_and_wait(
        |ack| WorkerCmd::KeyShortcut { hwnd, button, ack },
        KEY_WAIT,
    );
}

/// The foreground window, when it is not one of the shell's.
fn foreground_of_another() -> Option<isize> {
    // SAFETY: Read-only window queries.
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_invalid() {
            return None;
        }
        let root = GetAncestor(fg, GA_ROOT);
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(root, Some(&mut pid));
        (!root.is_invalid() && pid != std::process::id()).then_some(root.0 as isize)
    }
}

/// Queues `make(ack)` for the worker and waits (at most `wait`) until it has put the
/// animation's first frame on screen, holding the input event back from the app meanwhile.
fn send_and_wait(make: impl FnOnce(Ack) -> WorkerCmd, wait: Duration) {
    let ack: Ack = Arc::new((Mutex::new(false), Condvar::new()));
    let sent = STATE.with(|s| {
        let state = s.borrow();
        let Some(state) = state.as_ref() else {
            return false;
        };
        push(&state.queue, &state.wake, make(Arc::clone(&ack)));
        true
    });
    if !sent {
        return;
    }
    let (lock, cv) = &*ack;
    if let Ok(done) = lock.lock() {
        let _ = cv.wait_timeout_while(done, wait, |done| !*done);
    }
}

fn on_button(msg: u32, pt: POINT) {
    if msg == WM_LBUTTONUP {
        on_release(pt);
        return;
    }
    // Most presses are nowhere near a caption: those are not even asked about.
    let near = near_caption(pt).is_some();
    STATE.with(|s| {
        let state = s.borrow();
        let Some(probe) = state.as_ref().and_then(|state| state.probe.as_ref()) else {
            return;
        };
        if near {
            probe.press(pt, PRESS_WAIT);
        } else {
            probe.forget();
        }
    });
}

/// The mouse came up: if it is still on the button it went down on, the app is about to act
/// on it, so the worker puts the animation's first frame up now (the hook holds the release
/// until it is on screen, at most `RELEASE_WAIT` from now).
fn on_release(pt: POINT) {
    let until = Instant::now() + RELEASE_WAIT;
    let Some(armed) = STATE.with(|s| {
        let state = s.borrow();
        state.as_ref()?.probe.as_ref()?.take(PRESS_WAIT)
    }) else {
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
    send_and_wait(
        |ack| WorkerCmd::CaptionRelease { hwnd, button, ack },
        until.saturating_duration_since(Instant::now()),
    );
}

/// Whether the release at `pt` is on the armed button. A self-drawn button is checked against
/// where it was found on the press, with no call into the app; a button the window reports
/// itself takes one hit test, unless the mouse never left the spot.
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
        if let Some(zone) = armed.zone {
            return zone_contains(zone, pt);
        }
        let want = match armed.button {
            Some(CaptionButton::Minimize) => HTMINBUTTON,
            Some(CaptionButton::Close) => HTCLOSE,
            None => return false,
        };
        same_spot(armed.at, pt) || hit_test(root, pt) == Some(want)
    }
}

/// Whether a release at `b` is where the press at `a` was, to a pixel or two.
fn same_spot(a: POINT, b: POINT) -> bool {
    (a.x - b.x).abs() <= SAME_SPOT_PX && (a.y - b.y).abs() <= SAME_SPOT_PX
}

pub(super) fn push(queue: &Mutex<VecDeque<WorkerCmd>>, wake: &WakeEvent, cmd: WorkerCmd) {
    if let Ok(mut q) = queue.lock() {
        q.push_back(cmd);
    }
    wake.signal();
}

/// A press near the caption buttons of a top-level window.
#[derive(Clone, Copy)]
struct CaptionHit {
    hwnd: isize,
    /// What the window said is under the cursor (`WM_NCHITTEST`).
    hit: isize,
    /// The minimize or close button under the cursor, if any.
    button: Option<CaptionButton>,
    /// Where the release must land when the app draws its buttons itself: the button found by
    /// probing its row, or, when nothing could be told, the whole buttons corner.
    zone: Option<Zone>,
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
    let (root, frame) = near_caption(pt)?;
    // SAFETY: A window handle just found; hit tests are bounded `SendMessageTimeoutW` calls.
    unsafe { classify(root, frame, pt) }
}

/// The top-level window of another app whose caption buttons may be near `pt`, and its frame:
/// told from where things are alone, with no call into the app.
fn near_caption(pt: POINT) -> Option<(HWND, RECT)> {
    // SAFETY: Read-only window queries.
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
        Some((root, buttons_near(root, pt)?))
    }
}

/// The frame of `root`, if `pt` is near where its caption buttons may be.
///
/// SAFETY: `root` is a window handle; the queries only read.
unsafe fn buttons_near(root: HWND, pt: POINT) -> Option<RECT> {
    // SAFETY: See the function contract.
    unsafe {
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
        (near_dwm || near_corner).then_some(frame)
    }
}

/// [`caption_under`] for a known top-level window `root` with its frame, `pt` near its buttons.
///
/// SAFETY: `root` is a window handle; hit tests are bounded `SendMessageTimeoutW` calls.
unsafe fn classify(root: HWND, frame: RECT, pt: POINT) -> Option<CaptionHit> {
    // SAFETY: See the function contract.
    unsafe {
        let hwnd = root.0 as isize;
        let dpi = GetDpiForWindow(root);
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        // Mako's own apps (Finder, Settings) draw their traffic lights in the client area and
        // say which is where when asked.
        if let Some(button) = mako_app_button(root, pt) {
            let pad = (10.0 * scale).round() as i32;
            return Some(CaptionHit {
                hwnd,
                hit: HTCLIENT,
                button,
                zone: button.map(|_| (pt.x - pad, pt.y - pad, pt.x + pad + 1, pt.y + pad + 1)),
            });
        }
        let hit = hit_test(root, pt)?;
        let row = |(l, r): (i32, i32)| (l, pt.y - RELEASE_SLOP_PX, r, pt.y + RELEASE_SLOP_PX + 1);
        let (button, mut zone) = match hit {
            HTMINBUTTON => (Some(CaptionButton::Minimize), None),
            HTCLOSE => (Some(CaptionButton::Close), None),
            HTCLIENT if pt.x <= frame.left + LEFT_BUTTONS_SCAN_PX => {
                match left_button_islands(root, pt, frame.left, scale) {
                    Some((b, l, r)) => (Some(b), Some(row((l, r)))),
                    None => (None, None),
                }
            }
            HTCLIENT | HTCAPTION => match left_of_maximize_button(root, pt) {
                Some(slot) => (Some(CaptionButton::Minimize), Some(row(slot))),
                None => (None, None),
            },
            _ => (None, None),
        };
        // An app that draws its own buttons at the top right and tells Windows nothing about
        // them (Discord, Explorer, Steam): a click in that corner may be a minimize or a close.
        // Not for windows without a minimize box (the desktop, dialogs), nor for those whose
        // buttons are known to be elsewhere: reported at the far right (the click is on some
        // other button of the app's) or Mac-style at the left.
        if button.is_none() && hit == HTCLIENT {
            let style = GetWindowLongW(root, GWL_STYLE) as u32;
            let corner = buttons_corner(frame, scale);
            let far_right = POINT {
                x: frame.right - (8.0 * scale).round() as i32,
                y: pt.y,
            };
            if style & WS_MINIMIZEBOX.0 != 0
                && zone_contains(corner, pt)
                && hit_test(root, far_right) == Some(HTCLIENT)
                && !has_mac_buttons(root, pt.y, frame.left, scale)
            {
                zone = Some(corner);
            }
        }
        Some(CaptionHit {
            hwnd,
            hit,
            button,
            zone,
        })
    }
}

/// For a window of Mako's own apps: `Some(button)` (`None` when `pt` is on no minimize or
/// close button). `None` for any other window.
///
/// SAFETY: `root` is a window handle; the query is a bounded `SendMessageTimeoutW`.
unsafe fn mako_app_button(root: HWND, pt: POINT) -> Option<Option<CaptionButton>> {
    let mut class = [0u16; 32];
    // SAFETY: Valid buffer for the class name.
    let len = unsafe { GetClassNameW(root, &mut class) }.max(0) as usize;
    let name = String::from_utf16_lossy(&class[..len]);
    if !super::launch::is_mako_class(&name) && name != "MakoQuickLook" {
        return None;
    }
    let msg = window_button_query_message();
    let mut answer = 0usize;
    let lparam = LPARAM(((pt.y as u16 as isize) << 16) | (pt.x as u16 as isize));
    // SAFETY: Bounded, hang-aware query of a Mako app window.
    let sent = unsafe {
        SendMessageTimeoutW(
            root,
            msg,
            WPARAM(0),
            lparam,
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            25,
            Some(&mut answer),
        )
    };
    if sent.0 == 0 {
        return Some(None);
    }
    Some(match answer {
        a if a == WindowButtonKind::Close as usize => Some(CaptionButton::Close),
        a if a == WindowButtonKind::Minimize as usize => Some(CaptionButton::Minimize),
        _ => None,
    })
}

/// The top-right corner where a window's own buttons are, at `scale`: as tall as a caption,
/// three Windows buttons wide.
fn buttons_corner(frame: RECT, scale: f32) -> Zone {
    let h = (CORNER_H * scale).round() as i32;
    let w = (CORNER_W * scale).round() as i32;
    (frame.right - w, frame.top, frame.right, frame.top + h)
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
    scale: f32,
) -> Option<(CaptionButton, i32, i32)> {
    // SAFETY: See the function contract.
    let runs = unsafe { row_runs(root, pt.y, left, left + LEFT_BUTTONS_SCAN_PX) }?;
    islands_button(&runs, pt.x, scale)
}

/// Whether the window has Mac-style buttons at the left of the row at `y`.
///
/// SAFETY: `root` is a window handle; every probe is a bounded `SendMessageTimeoutW`.
unsafe fn has_mac_buttons(root: HWND, y: i32, left: i32, scale: f32) -> bool {
    // SAFETY: See the function contract.
    unsafe { row_runs(root, y, left, left + LEFT_BUTTONS_SCAN_PX) }
        .is_some_and(|runs| mac_buttons(&runs, scale).is_some())
}

/// See [`left_button_islands`]: the three Mac-style buttons at the start of a caption row,
/// if the row has them, at `scale`. They are small (a 12 px dot at 100%), the same size, evenly
/// spaced and close to the window's edge, which tells them apart from an app's own toolbar
/// buttons there (menu, sidebar, back: wider and further apart).
fn mac_buttons(runs: &[(i32, i32, isize)], scale: f32) -> Option<[(i32, i32); 3]> {
    let row_start = runs.first()?.0;
    let max_w = (22.0 * scale).round() as i32;
    let max_gap = (16.0 * scale).round() as i32;
    let max_inset = (30.0 * scale).round() as i32;
    let mut islands = Vec::new();
    for (i, &(start, end, hit)) in runs.iter().enumerate() {
        if hit != HTCLIENT {
            continue;
        }
        let bounded = i > 0 && i + 1 < runs.len() && runs[i + 1].2 != HTCLIENT;
        if !bounded || !(6..=max_w).contains(&(end - start)) {
            // The rest of the row (tabs, toolbar): the buttons come before it.
            break;
        }
        islands.push((start, end));
        if islands.len() == 3 {
            break;
        }
    }
    let [a, b, c]: [(i32, i32); 3] = islands.try_into().ok()?;
    let widths = [a.1 - a.0, b.1 - b.0, c.1 - c.0];
    let gaps = [b.0 - a.1, c.0 - b.1];
    let even = widths.iter().max()? - widths.iter().min()? <= 3 && (gaps[0] - gaps[1]).abs() <= 3;
    let close_together = gaps.iter().all(|g| (2..=max_gap).contains(g));
    (even && close_together && a.0 - row_start <= max_inset).then_some([a, b, c])
}

/// Which Mac-style button `x` is on (close, minimize; maximize is left alone) and where it is.
fn islands_button(runs: &[(i32, i32, isize)], x: i32, scale: f32) -> Option<(CaptionButton, i32, i32)> {
    let islands = mac_buttons(runs, scale)?;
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

    /// A probe whose app takes `delay` to answer that the close button was pressed.
    fn probe(delay: Duration) -> Probe {
        Probe::start(move |at| {
            thread::sleep(delay);
            Some(Armed {
                hwnd: 7,
                at,
                button: Some(CaptionButton::Close),
                zone: None,
            })
        })
        .unwrap()
    }

    #[test]
    fn a_slow_app_holds_up_neither_the_press_nor_a_release_elsewhere() {
        let pt = POINT { x: 10, y: 20 };
        let slow = probe(Duration::from_millis(400));
        assert!(slow.take(PRESS_WAIT).is_none(), "nothing pressed yet");
        let start = Instant::now();
        slow.press(pt, PRESS_WAIT);
        assert!(slow.take(PRESS_WAIT).is_none(), "let go before the answer");
        assert!(start.elapsed() < Duration::from_millis(250), "{:?}", start.elapsed());

        // The answer that then comes is still good for a release after it, once.
        let armed = slow.take(Duration::from_secs(5)).unwrap();
        assert_eq!((armed.hwnd, armed.at.x), (7, 10));
        assert!(slow.take(PRESS_WAIT).is_none());

        // The answer about a press that another one followed is not about that one.
        slow.press(pt, Duration::ZERO);
        slow.forget();
        thread::sleep(Duration::from_millis(500));
        assert!(slow.take(PRESS_WAIT).is_none());
        slow.stop();
    }

    #[test]
    fn a_quick_app_has_answered_by_the_time_the_press_goes_through() {
        let quick = probe(Duration::ZERO);
        quick.press(POINT { x: 1, y: 1 }, Duration::from_secs(5));
        assert!(quick.take(Duration::ZERO).is_some());
        quick.press(POINT { x: 5, y: 1 }, Duration::from_secs(5));
        assert_eq!(quick.take(Duration::ZERO).unwrap().at.x, 5);
        quick.stop();
    }

    #[test]
    fn a_click_that_does_not_move_is_on_the_same_spot() {
        let at = POINT { x: -100, y: 40 };
        assert!(same_spot(at, at) && same_spot(at, POINT { x: -98, y: 39 }));
        assert!(!same_spot(at, POINT { x: -97, y: 40 }));
    }

    #[test]
    fn a_key_closes_minimizes_or_may_close() {
        let [w, f4, down] = [VK_W, VK_F4, VK_DOWN].map(|key| u32::from(key.0));
        let means = |vk, held: &str| {
            key_means(vk, held.contains('c'), held.contains('a'), held.contains('w'))
        };
        assert_eq!(means(f4, "a"), Some(KeyMeans::Close));
        assert_eq!(means(down, "w"), Some(KeyMeans::Minimize));
        assert_eq!(means(w, "c"), Some(KeyMeans::MayClose));
        assert_eq!(means(f4, "c"), Some(KeyMeans::MayClose));
        // Typing, the widgets, and AltGr (which is Ctrl and Alt) close nothing.
        for (vk, held) in [(w, ""), (w, "w"), (w, "ca"), (w, "cw"), (f4, ""), (f4, "aw"), (down, "c"), (down, "")] {
            assert_eq!(means(vk, held), None, "{vk:#x} with {held:?}");
        }
    }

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
        assert_eq!(islands_button(&runs, 17, 1.0), Some((CaptionButton::Close, 12, 24)));
        assert_eq!(islands_button(&runs, 38, 1.0), Some((CaptionButton::Minimize, 32, 44)));
        assert_eq!(islands_button(&runs, 58, 1.0), None, "maximize is left alone");
        assert_eq!(islands_button(&runs, 28, 1.0), None, "caption between the buttons");
        assert_eq!(islands_button(&runs, 100, 1.0), None, "the tab strip");
    }

    #[test]
    fn a_plain_tab_row_has_no_buttons() {
        let runs = [(0, 74, HTCAPTION), (74, 120, HTCLIENT), (120, 130, HTCAPTION), (130, 180, HTCLIENT)];
        assert_eq!(islands_button(&runs, 100, 1.0), None);
        let two = [(0, 12, HTCAPTION), (12, 24, HTCLIENT), (24, 32, HTCAPTION), (32, 44, HTCLIENT), (44, 180, HTCAPTION)];
        assert_eq!(islands_button(&two, 17, 1.0), None, "two islands are not a button set");
        // Claude's and ChatGPT's own toolbar at the left (menu, sidebar, back): wide buttons.
        let toolbar = [
            (0, 6, HTCAPTION),
            (6, 34, HTCLIENT),
            (34, 40, HTCAPTION),
            (40, 68, HTCLIENT),
            (68, 74, HTCAPTION),
            (74, 102, HTCLIENT),
            (102, 106, HTCAPTION),
            (106, 180, HTCLIENT),
        ];
        assert_eq!(islands_button(&toolbar, 20, 1.0), None, "app buttons are not Mac buttons");
    }

    #[test]
    fn the_buttons_corners_scale_with_the_window() {
        let frame = RECT { left: -1920, top: 94, right: 0, bottom: 1126 };
        let right = buttons_corner(frame, 1.0);
        assert_eq!(right, (-140, 94, 0, 134));
        assert_eq!(buttons_corner(frame, 1.5), (-210, 94, 0, 154));
        assert!(zone_contains(right, POINT { x: -10, y: 100 }));
        assert!(!zone_contains(right, POINT { x: -10, y: 134 }));
    }
}

#[cfg(test)]
mod live_survey {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, IsIconic, IsWindowVisible};
    use windows::core::BOOL;

    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> BOOL {
        // SAFETY: Read-only window queries and bounded hit tests.
        unsafe {
            if !IsWindowVisible(h).as_bool() || IsIconic(h).as_bool() {
                return true.into();
            }
            let mut f = RECT::default();
            if DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, (&mut f as *mut RECT).cast::<c_void>(), 16).is_err()
                || f.right - f.left < 300
            {
                return true.into();
            }
            let mut title = [0u16; 40];
            let n = windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(h, &mut title).max(0) as usize;
            if n == 0 {
                return true.into();
            }
            let name = String::from_utf16_lossy(&title[..n]);
            let mut out = Vec::new();
            for (label, x) in [("R-15", f.right - 15), ("R-60", f.right - 60), ("R-105", f.right - 105), ("L+18", f.left + 18), ("L+38", f.left + 38)] {
                let pt = POINT { x, y: f.top + 16 };
                let c = buttons_near(h, pt).and_then(|frame| classify(h, frame, pt));
                out.push(format!(
                    "{label}:{}",
                    match c {
                        None => "-".to_string(),
                        Some(c) => match (c.button, c.zone) {
                            (Some(b), _) => format!("{b:?}"),
                            (None, Some(_)) => "corner".to_string(),
                            (None, None) => format!("hit{}", c.hit),
                        },
                    }
                ));
            }
            eprintln!("{name:<40} {}", out.join(" "));
        }
        true.into()
    }

    /// What a press would arm at each caption button spot of every open window.
    #[test]
    #[ignore = "read-only survey of the live desktop"]
    fn print_caption_arming_for_open_windows() {
        // SAFETY: Enumerates top-level windows with a callback that only reads.
        unsafe {
            let _ = EnumWindows(Some(each), LPARAM(0));
        }
    }
}

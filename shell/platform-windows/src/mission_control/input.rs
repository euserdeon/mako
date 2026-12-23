//! What Mission Control hears from the keyboard and the pointer outside its own windows.
//!
//! - [`KeyHook`]: while it is open, the arrows, Tab, Enter, Space and Esc are its own (the app in
//!   front keeps the keyboard focus, and gets them back as soon as it closes). Only while open.
//! - [`CornerWatcher`]: a thread of its own with a low-level mouse hook that tells when the
//!   pointer rests in a hot corner. It runs only while a corner does something, and its hook
//!   only reads where the pointer is, so the pointer never waits for Mission Control's frames.

use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Instant;

use shell_core::{CornerWatch, HotCornerAction, HotCornerWatch, HotCorners, ScreenRect};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_LWIN, VK_MENU, VK_RETURN,
    VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, HC_ACTION, HHOOK,
    KBDLLHOOKSTRUCT, KillTimer, MSG, MSLLHOOKSTRUCT, PostMessageW, PostThreadMessageW, SetTimer,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN,
    WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_QUIT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

/// A key for Mission Control: `wParam` its virtual key, `lParam` 1 with Shift held, 2 with Ctrl.
pub(super) const WM_MC_KEY: u32 = WM_APP + 91;
/// A hot corner acts: `wParam` its [`HotCornerAction`] (its place in `HotCornerAction::ALL`).
pub(super) const WM_MC_CORNER: u32 = WM_APP + 92;

// ---- Keys while open -------------------------------------------------------------------------

/// The service window the keys go to while Mission Control is open (0 while it is not).
static KEY_TARGET: AtomicIsize = AtomicIsize::new(0);
/// The keys whose press was taken, so their release is taken too (one bit each, by `key_bit`).
static TAKEN: AtomicU32 = AtomicU32::new(0);

/// Which of Mission Control's keys `vk` is, as a bit.
const fn key_bit(vk: u16) -> Option<u32> {
    Some(match vk {
        v if v == VK_ESCAPE.0 => 1,
        v if v == VK_RETURN.0 => 1 << 1,
        v if v == VK_SPACE.0 => 1 << 2,
        v if v == VK_TAB.0 => 1 << 3,
        v if v == VK_LEFT.0 => 1 << 4,
        v if v == VK_RIGHT.0 => 1 << 5,
        v if v == VK_UP.0 => 1 << 6,
        v if v == VK_DOWN.0 => 1 << 7,
        _ => return None,
    })
}

fn held(vk: u16) -> bool {
    // SAFETY: Plain read of the key's state.
    unsafe { GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000 != 0 }
}

/// What the hook does with a key: Mission Control's keys, pressed alone or with Shift, are its
/// own, and so are `Ctrl+←/→` (the desktop beside, as on the Mac); with Alt or Win, or Ctrl and
/// another key, they are a shortcut (its own toggle among them) and go on.
pub(super) fn takes_key(vk: u16, ctrl: bool, other_modifier: bool) -> bool {
    if other_modifier {
        return false;
    }
    if ctrl {
        return vk == VK_LEFT.0 || vk == VK_RIGHT.0;
    }
    key_bit(vk).is_some()
}

unsafe extern "system" fn key_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let target = KEY_TARGET.load(Ordering::Acquire);
    if code == HC_ACTION as i32 && target != 0 {
        // SAFETY: For `WH_KEYBOARD_LL`, `lparam` points at a `KBDLLHOOKSTRUCT`.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = key.vkCode as u16;
        if let Some(bit) = key_bit(vk) {
            let msg = wparam.0 as u32;
            let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            if down {
                let ctrl = held(VK_CONTROL.0);
                let other = [VK_MENU, VK_LWIN, VK_RWIN].iter().any(|vk| held(vk.0));
                if takes_key(vk, ctrl, other) {
                    TAKEN.fetch_or(bit, Ordering::AcqRel);
                    let shift = usize::from(held(VK_SHIFT.0)) | (usize::from(ctrl) << 1);
                    // SAFETY: Posts to Mission Control's own service window.
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(target as *mut _)),
                            WM_MC_KEY,
                            WPARAM(usize::from(vk)),
                            LPARAM(shift as isize),
                        )
                    };
                    return LRESULT(1);
                }
            } else if up && TAKEN.fetch_and(!bit, Ordering::AcqRel) & bit != 0 {
                return LRESULT(1);
            }
        }
    }
    // SAFETY: Passes every other key on.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// The keys are Mission Control's while this lives.
pub(super) struct KeyHook(HHOOK);

impl KeyHook {
    pub(super) fn install(service: HWND) -> Option<Self> {
        KEY_TARGET.store(service.0 as isize, Ordering::Release);
        TAKEN.store(0, Ordering::Release);
        // SAFETY: A low-level hook of this thread's module, removed in `Drop`.
        let hook = unsafe {
            let module = GetModuleHandleW(None).ok()?;
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), Some(module.into()), 0).ok()
        };
        if hook.is_none() {
            KEY_TARGET.store(0, Ordering::Release);
        }
        hook.map(Self)
    }
}

impl Drop for KeyHook {
    fn drop(&mut self) {
        KEY_TARGET.store(0, Ordering::Release);
        // SAFETY: Balances `SetWindowsHookExW`.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

// ---- Hot corners -----------------------------------------------------------------------------

/// Posted to the watcher's thread: the corners or the displays changed.
const WM_CORNERS_CHANGED: u32 = WM_APP + 1;
/// Windows quietly drops a low-level hook that once answered late (sleep, a debugger): it is put
/// in again this often.
const RENEW_MS: u32 = 60_000;

struct CornerShared {
    corners: HotCorners,
    displays: Vec<ScreenRect>,
}

/// The thread that watches the hot corners.
pub(super) struct CornerWatcher {
    thread_id: u32,
    shared: Arc<Mutex<CornerShared>>,
    thread: Option<JoinHandle<()>>,
}

impl CornerWatcher {
    /// Watches `corners` of `displays`, and tells the service window `target` when one acts.
    pub(super) fn start(target: HWND, corners: HotCorners, displays: Vec<ScreenRect>) -> Option<Self> {
        let shared = Arc::new(Mutex::new(CornerShared { corners, displays }));
        let (ready_tx, ready) = std::sync::mpsc::sync_channel(1);
        let raw_target = target.0 as isize;
        let theirs = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("mako-hot-corners".into())
            .stack_size(256 * 1024)
            .spawn(move || run_corners(raw_target, &theirs, &ready_tx))
            .ok()?;
        let thread_id = ready.recv().ok().filter(|id| *id != 0)?;
        Some(Self { thread_id, shared, thread: Some(thread) })
    }

    pub(super) fn update(&self, corners: HotCorners, displays: Vec<ScreenRect>) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.corners = corners;
            shared.displays = displays;
        }
        // SAFETY: Posts to the watcher's own thread.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_CORNERS_CHANGED, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for CornerWatcher {
    fn drop(&mut self) {
        // SAFETY: Posts to the watcher's own thread, which then ends.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The watcher thread's own state, which its hook reads and writes.
struct Corners {
    target: isize,
    watch: HotCornerWatch,
    since: Instant,
    buttons: u8,
    /// The timer of the look the watch asked for.
    timer: usize,
}

thread_local! {
    static CORNERS: std::cell::RefCell<Option<Corners>> = const { std::cell::RefCell::new(None) };
}

fn now_ms(since: Instant) -> u64 {
    since.elapsed().as_millis() as u64
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: For `WH_MOUSE_LL`, `lparam` points at an `MSLLHOOKSTRUCT`.
        let at = unsafe { (*(lparam.0 as *const MSLLHOOKSTRUCT)).pt };
        let msg = wparam.0 as u32;
        CORNERS.with(|cell| {
            let mut cell = cell.borrow_mut();
            let Some(state) = cell.as_mut() else {
                return;
            };
            match msg {
                WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => state.buttons += 1,
                WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                    state.buttons = state.buttons.saturating_sub(1);
                }
                _ => {}
            }
            if msg != WM_MOUSEMOVE && msg != WM_LBUTTONDOWN && msg != WM_RBUTTONDOWN {
                return;
            }
            let now = now_ms(state.since);
            match state.watch.moved((at.x, at.y), state.buttons > 0, now) {
                CornerWatch::Wait => {
                    let wait = state.watch.wait_ms(now).unwrap_or(0) as u32;
                    // SAFETY: A timer of this thread.
                    state.timer = unsafe { SetTimer(None, state.timer, wait.max(1), None) };
                }
                CornerWatch::Cancel => {
                    if state.timer != 0 {
                        // SAFETY: This thread's own timer.
                        let _ = unsafe { KillTimer(None, state.timer) };
                        state.timer = 0;
                    }
                }
                CornerWatch::Idle => {}
            }
        });
    }
    // SAFETY: The pointer goes on as ever.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn install_mouse_hook() -> Option<HHOOK> {
    // SAFETY: A low-level hook of this thread's module, removed before the thread ends.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(module.into()), 0).ok()
    }
}

fn run_corners(target: isize, shared: &Mutex<CornerShared>, ready: &std::sync::mpsc::SyncSender<u32>) {
    let (corners, displays) = match shared.lock() {
        Ok(shared) => (shared.corners, shared.displays.clone()),
        Err(_) => (HotCorners::default(), Vec::new()),
    };
    CORNERS.with(|cell| {
        *cell.borrow_mut() = Some(Corners {
            target,
            watch: HotCornerWatch::new(corners, displays),
            since: Instant::now(),
            buttons: 0,
            timer: 0,
        });
    });
    let mut hook = install_mouse_hook();
    // SAFETY: Plain reads; a timer of this thread.
    let (thread_id, renew) = unsafe { (GetCurrentThreadId(), SetTimer(None, 0, RENEW_MS, None)) };
    let _ = ready.send(if hook.is_some() { thread_id } else { 0 });
    if hook.is_none() {
        return;
    }
    let mut msg = MSG::default();
    // SAFETY: This thread's own message loop.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        match msg.message {
            WM_CORNERS_CHANGED => {
                if let Ok(shared) = shared.lock() {
                    let (corners, displays) = (shared.corners, shared.displays.clone());
                    CORNERS.with(|cell| {
                        if let Some(state) = cell.borrow_mut().as_mut() {
                            state.watch.set_corners(corners);
                            state.watch.set_displays(displays);
                        }
                    });
                }
            }
            WM_TIMER if msg.wParam.0 == renew => {
                if let Some(old) = hook.take() {
                    // SAFETY: Balances its `SetWindowsHookExW`.
                    let _ = unsafe { UnhookWindowsHookEx(old) };
                }
                hook = install_mouse_hook();
            }
            WM_TIMER => {
                let mut at = POINT::default();
                // SAFETY: Plain read of the pointer, into a local.
                let _ = unsafe { GetCursorPos(&mut at) };
                CORNERS.with(|cell| {
                    let mut cell = cell.borrow_mut();
                    let Some(state) = cell.as_mut() else {
                        return;
                    };
                    // SAFETY: This thread's own timer.
                    let _ = unsafe { KillTimer(None, msg.wParam.0) };
                    state.timer = 0;
                    let now = now_ms(state.since);
                    if let Some((_, action)) = state.watch.due((at.x, at.y), state.buttons > 0, now) {
                        let index = HotCornerAction::ALL.iter().position(|a| *a == action).unwrap_or(0);
                        // SAFETY: Posts to Mission Control's service window.
                        let _ = unsafe {
                            PostMessageW(
                                Some(HWND(state.target as *mut _)),
                                WM_MC_CORNER,
                                WPARAM(index),
                                LPARAM(0),
                            )
                        };
                    }
                });
            }
            _ => {
                // SAFETY: Standard dispatch of this thread's messages.
                unsafe { DispatchMessageW(&msg) };
            }
        }
    }
    if let Some(hook) = hook {
        // SAFETY: Balances its `SetWindowsHookExW`.
        let _ = unsafe { UnhookWindowsHookEx(hook) };
    }
    // SAFETY: This thread's own timer.
    let _ = unsafe { KillTimer(None, renew) };
    CORNERS.with(|cell| *cell.borrow_mut() = None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mission_controls_own_keys_alone_are_taken() {
        for vk in [VK_ESCAPE, VK_RETURN, VK_SPACE, VK_TAB, VK_LEFT, VK_RIGHT, VK_UP, VK_DOWN] {
            assert!(takes_key(vk.0, false, false), "{vk:?}");
            // `Alt+Tab` switches apps, `Win+←` snaps: they go on.
            assert!(!takes_key(vk.0, false, true), "{vk:?}");
        }
        // `Ctrl+←/→` go to the desktop beside; `Ctrl+↑`, its own key, and the rest go on.
        assert!(takes_key(VK_LEFT.0, true, false) && takes_key(VK_RIGHT.0, true, false));
        assert!(!takes_key(VK_UP.0, true, false) && !takes_key(VK_ESCAPE.0, true, false));
        assert!(!takes_key(VK_LEFT.0, true, true), "Ctrl+Win+←: Windows' own");
        assert!(!takes_key(u16::from(b'A'), false, false));
        assert!(!takes_key(0x72, false, false), "F3, its own key, goes to its hotkey");
    }
}

//! A lone tap of the Windows key opens Mako's launcher in place of Windows' Start.
//!
//! Safety invariants:
//! - The key going down always passes through, so `Win+L`, `Win+E`, `Win+Shift+S`, the Game Bar
//!   and every other shortcut keep working: any other key meanwhile makes it no lone tap.
//! - Only the release of a lone tap is held back, and given again at once after an unassigned
//!   key: Windows then sees a shortcut nobody uses instead of a lone tap, and Start stays shut.
//!   When that cannot be given, the release passes as it came: the key can never stay down.
//! - The callback only looks at the key and posts a message. It has a thread of its own, which
//!   draws nothing, so typing never waits for a frame.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU,
    VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG,
    PostMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_TIMER,
};

/// Posted to the Dock's window for a lone tap of the Windows key.
pub(crate) const WM_APP_LAUNCHER_KEY: u32 = 0x8000 + 57;

/// A key no keyboard has and Windows assigns to nothing (as AutoHotkey suggests for this).
const MASK_VK: u16 = 0xE8;

/// Marks the keys given here, so they are not taken for the user's.
const OURS: usize = 0x4D41_4B4C;

/// How often the hook is put up again: Windows takes down, without a word, one that once
/// answered late (the PC asleep, a debugger).
const RENEW_MS: u32 = 60_000;

/// One key going down or up, as the hook hears of it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyStroke {
    pub(crate) vk: u16,
    pub(crate) down: bool,
    /// The key was already down before this: it repeats.
    pub(crate) was_down: bool,
    /// Ctrl, Alt or Shift is held.
    pub(crate) modifiers: bool,
    /// Given by this very hook.
    pub(crate) ours: bool,
}

/// Tells a lone tap of the Windows key from its shortcuts.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WinTap {
    held: Option<u16>,
    lone: bool,
}

impl WinTap {
    /// Follows `key`; true when it is the release that ends a lone tap.
    pub(crate) fn ends_lone_tap(&mut self, key: KeyStroke) -> bool {
        if key.ours {
            return false;
        }
        if key.vk != VK_LWIN.0 && key.vk != VK_RWIN.0 {
            if key.down {
                self.lone = false;
            }
            return false;
        }
        if key.down {
            // Held from before, it only repeats. A release never heard of (`Win+L` ends on the
            // lock screen) leaves `held` behind: pressed anew, it starts over.
            if self.held == Some(key.vk) && key.was_down {
                return false;
            }
            let other_held = self.held.is_some_and(|vk| vk != key.vk) && key.was_down;
            self.held = Some(key.vk);
            self.lone = !key.modifiers && !other_held;
            return false;
        }
        if self.held != Some(key.vk) {
            return false;
        }
        self.held = None;
        std::mem::take(&mut self.lone)
    }

    fn is_held(self) -> bool {
        self.held.is_some()
    }
}

/// The Dock window told of a tap (`0`: none).
static TARGET: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static TAP: Cell<WinTap> = const { Cell::new(WinTap { held: None, lone: false }) };
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

fn is_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: Read-only key state query.
    (unsafe { GetAsyncKeyState(i32::from(vk.0)) } as u16 & 0x8000) != 0
}

/// Gives the unassigned key, then the release of the Windows key `key` was. False when Windows
/// took none of it.
fn release_masked(key: &KBDLLHOOKSTRUCT) -> bool {
    let give = |vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: OURS,
            },
        },
    };
    let keys = [
        give(MASK_VK, 0, KEYBD_EVENT_FLAGS(0)),
        give(MASK_VK, 0, KEYEVENTF_KEYUP),
        give(
            key.vkCode as u16,
            key.scanCode as u16,
            KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY,
        ),
    ];
    // SAFETY: A contiguous `INPUT` slice of the size given.
    let given = unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
    if given > 0 && (given as usize) < keys.len() {
        // Cut short: the release must get through whatever else did not.
        // SAFETY: As above.
        unsafe { SendInput(&keys[2..], size_of::<INPUT>() as i32) };
    }
    given > 0
}

unsafe extern "system" fn win_key_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: Windows passes a valid `KBDLLHOOKSTRUCT` with `HC_ACTION`.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let vk = key.vkCode as u16;
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let is_win = vk == VK_LWIN.0 || vk == VK_RWIN.0;
        let mut tap = TAP.get();
        // Nothing to look at for any other key while the Windows key is up.
        if is_win || tap.is_held() {
            let ends = tap.ends_lone_tap(KeyStroke {
                vk,
                down,
                was_down: is_win && (is_down(VK_LWIN) || is_down(VK_RWIN)),
                modifiers: is_win
                    && down
                    && (is_down(VK_CONTROL) || is_down(VK_MENU) || is_down(VK_SHIFT)),
                ours: key.dwExtraInfo == OURS,
            });
            TAP.set(tap);
            let target = TARGET.load(Ordering::Acquire);
            if ends && target != 0 && release_masked(key) {
                // SAFETY: Posts to the Dock's own window, which may be gone (then it fails).
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(target as *mut c_void)),
                        WM_APP_LAUNCHER_KEY,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
                return LRESULT(1);
            }
        }
    }
    // SAFETY: Hands the key to the next hook.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

struct Hook(HHOOK);

impl Hook {
    fn install() -> Option<Self> {
        // SAFETY: Installed on a thread that pumps messages, and taken down in `Drop`.
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(win_key_proc), Some(module.into()), 0).ok()
        }
        .map(Self)
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: Balances `SetWindowsHookExW`.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// While it lives, a lone tap of the Windows key posts `WM_APP_LAUNCHER_KEY` to the Dock and
/// Start does not open (`Ctrl+Esc` still opens it).
pub struct LauncherKey {
    thread_id: u32,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LauncherKey {
    pub fn start(dock: HWND) -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        TARGET.store(dock.0 as isize, Ordering::Release);
        let thread = std::thread::Builder::new()
            .name("mako-launcher-key".into())
            .stack_size(256 * 1024)
            .spawn(move || run(&tx))
            .ok()?;
        let Some(thread_id) = rx.recv().ok().flatten() else {
            let _ = thread.join();
            return None;
        };
        Some(Self {
            thread_id,
            thread: Some(thread),
        })
    }
}

impl Drop for LauncherKey {
    fn drop(&mut self) {
        TARGET.store(0, Ordering::Release);
        // SAFETY: Ends this hook's own thread, which is in its message loop.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(started: &mpsc::Sender<Option<u32>>) {
    let hook = Hook::install();
    let up = hook.is_some();
    HOOK.with_borrow_mut(|slot| *slot = hook);
    // SAFETY: A thread timer, gone with the thread; the message queue exists from here on.
    unsafe { SetTimer(None, 0, RENEW_MS, None) };
    // SAFETY: Reads this thread's id.
    let id = unsafe { GetCurrentThreadId() };
    if started.send(up.then_some(id)).is_err() || !up {
        HOOK.with_borrow_mut(Option::take);
        return;
    }
    let mut msg = MSG::default();
    // SAFETY: This thread's own message loop, until `WM_QUIT`.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == WM_TIMER && !TAP.get().is_held() {
            // The new one first: no key goes by in between. Both would hear a key then, and
            // the second finds nothing left to end.
            let renewed = Hook::install();
            if renewed.is_some() {
                HOOK.with_borrow_mut(|slot| *slot = renewed);
            }
        }
        // SAFETY: Dispatches this thread's own message.
        unsafe { DispatchMessageW(&msg) };
    }
    HOOK.with_borrow_mut(Option::take);
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN: u16 = VK_LWIN.0;
    const KEY_E: u16 = 0x45;

    fn press(vk: u16) -> KeyStroke {
        KeyStroke {
            vk,
            down: true,
            was_down: false,
            modifiers: false,
            ours: false,
        }
    }

    fn release(vk: u16) -> KeyStroke {
        KeyStroke {
            down: false,
            was_down: true,
            ..press(vk)
        }
    }

    fn repeat(vk: u16) -> KeyStroke {
        KeyStroke {
            was_down: true,
            ..press(vk)
        }
    }

    /// Follows `keys`; whether each of them ended a lone tap.
    fn follow(keys: &[KeyStroke]) -> Vec<bool> {
        let mut tap = WinTap::default();
        keys.iter().map(|&key| tap.ends_lone_tap(key)).collect()
    }

    #[test]
    fn a_lone_tap_ends_on_its_release_however_long_it_is_held() {
        assert_eq!(follow(&[press(WIN), release(WIN)]), [false, true]);
        assert_eq!(
            follow(&[press(WIN), repeat(WIN), repeat(WIN), release(WIN)]),
            [false, false, false, true]
        );
        // Either Windows key, and again right after.
        let right = VK_RWIN.0;
        assert_eq!(
            follow(&[press(right), release(right), press(WIN), release(WIN)]),
            [false, true, false, true]
        );
    }

    #[test]
    fn any_other_key_makes_it_a_shortcut() {
        for other in [KEY_E, 0x4C, 0x1B, VK_SHIFT.0] {
            let keys = [press(WIN), press(other), release(other), release(WIN)];
            assert_eq!(follow(&keys), [false; 4]);
        }
        // Let go of first, the Windows key still ended a shortcut.
        assert_eq!(
            follow(&[press(WIN), press(KEY_E), release(WIN), release(KEY_E)]),
            [false; 4]
        );
        // Pressed with Ctrl already held, it is no lone tap either.
        let with_ctrl = KeyStroke {
            modifiers: true,
            ..press(WIN)
        };
        assert_eq!(follow(&[with_ctrl, release(WIN)]), [false; 2]);
    }

    #[test]
    fn a_key_let_go_of_meanwhile_does_not_count() {
        // Walking in a game: W is let go of while the Windows key is down.
        assert_eq!(
            follow(&[press(0x57), press(WIN), release(0x57), release(WIN)]),
            [false, false, false, true]
        );
    }

    #[test]
    fn its_own_keys_are_not_the_users() {
        let mut tap = WinTap::default();
        assert!(!tap.ends_lone_tap(press(WIN)));
        assert!(tap.ends_lone_tap(release(WIN)));
        for key in [press(MASK_VK), release(MASK_VK), release(WIN)] {
            assert!(!tap.ends_lone_tap(KeyStroke { ours: true, ..key }));
        }
        assert!(!tap.is_held());
    }

    #[test]
    fn a_release_never_heard_of_does_not_spoil_the_next_tap() {
        // `Win+L`: the lock screen takes both releases.
        let keys = [press(WIN), press(0x4C), press(WIN), release(WIN)];
        assert_eq!(follow(&keys), [false, false, false, true]);
    }

    #[test]
    fn both_windows_keys_together_are_no_tap() {
        let right_too = KeyStroke {
            was_down: true,
            ..press(VK_RWIN.0)
        };
        let keys = [press(WIN), right_too, release(VK_RWIN.0), release(WIN)];
        assert_eq!(follow(&keys), [false; 4]);
    }
}

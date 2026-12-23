//! Ultra-lightweight, fail-safe `WH_KEYBOARD_LL` hook for Mako's Liquid Glass `Alt+Tab` Switcher.
//!
//! Safety invariants:
//! - Intercepts every `Alt+Tab` and `Alt+Shift+Tab`, whatever else is held (leaving `Win+Tab` and the
//!   `Ctrl+Alt+Shift+F11` emergency exit untouched). `Win` is right beside `Alt`, and `Ctrl` is held
//!   down in games: left to Windows for either, `Alt+Tab` would bring up its own switcher.
//! - Always passes `Alt` key-up through to the OS so modifier state can NEVER get stuck.
//! - Self-heals if `Alt` is physically released out-of-band (e.g. UAC elevation screen).
//! - Masks the held `Alt` when the switcher opens (an unassigned key, injected), so its release
//!   is not a lone `Alt` tap: that opens the window menu, or Firefox's hidden menu bar, which
//!   slides its page down and back up. Sent once the hook has answered, never from within it:
//!   it only returns after every other keyboard hook of the system has seen it, and one of those
//!   that is slow would make this one answer too late.
//! - Numbers each opening ([`HookSession`]): what the switcher's thread still does about the one
//!   before never lets go of the keyboard of the next.
//! - Never blocks inside the hook callback — performs only atomic loads/stores and non-blocking
//!   `PostMessageW`.
//! - Lives on a thread of its own that does nothing else. Every key of the system waits for the
//!   hook to answer, and the switcher's thread is often busy for a while: drawing a frame while a
//!   game keeps the GPU busy, making its window. Windows also drops a hook that once answers too
//!   late, and `Alt+Tab` would then be its own again; it is put back now and then all the same.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_DOWN, VK_ESCAPE, VK_H, VK_LEFT, VK_LMENU, VK_MENU,
    VK_Q, VK_RETURN, VK_RIGHT, VK_RMENU, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG,
    PostMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_APP, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER,
};

use super::WM_SWITCHER_KEY;

const LLKHF_INJECTED_MASK: u32 = 0x10;
const LLKHF_ALTDOWN_MASK: u32 = 0x20;
/// An unassigned virtual key: pressed between `Alt`'s down and up, it makes `Alt` no lone tap
/// while meaning nothing to any app.
const ALT_MASK_VK: u16 = 0xE8;

/// Whether consuming `action` should mask the held `Alt` (`ALT_MASK_VK`): when the switcher
/// opens, the first key `Alt+Tab` swallows from the app in front.
pub(crate) fn masks_held_alt(action: SwitcherKeyAction) -> bool {
    matches!(
        action,
        SwitcherKeyAction::OpenForward | SwitcherKeyAction::OpenReverse
    )
}

/// Presses and releases `ALT_MASK_VK` (injected, so this hook passes it on). It waits for the
/// other keyboard hooks of the system: never from within a hook.
fn inject_alt_mask() {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(ALT_MASK_VK),
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let inputs = [key(Default::default()), key(KEYEVENTF_KEYUP)];
    // SAFETY: Two well-formed keyboard inputs.
    let _ = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
}

/// Encoded `WPARAM` actions posted from the low-level hook to the switcher service thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum SwitcherKeyAction {
    OpenForward = 1,
    OpenReverse = 2,
    Next = 3,
    Prev = 4,
    CloseSelected = 5,
    HideSelected = 6,
    Commit = 7,
    Cancel = 8,
}

impl SwitcherKeyAction {
    pub(crate) fn from_wparam(raw: usize) -> Option<Self> {
        match raw {
            1 => Some(Self::OpenForward),
            2 => Some(Self::OpenReverse),
            3 => Some(Self::Next),
            4 => Some(Self::Prev),
            5 => Some(Self::CloseSelected),
            6 => Some(Self::HideSelected),
            7 => Some(Self::Commit),
            8 => Some(Self::Cancel),
            _ => None,
        }
    }
}

/// Pure snapshot of a keyboard event passed to [`classify_switcher_key`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyHookInput {
    pub(crate) active: bool,
    pub(crate) vk: u32,
    pub(crate) msg: u32,
    pub(crate) injected: bool,
    pub(crate) alt_down: bool,
    pub(crate) shift_down: bool,
}

/// Pure decision returned by [`classify_switcher_key`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HookDecision {
    /// Let the OS/app process the key normally.
    PassThrough,
    /// Swallow the key and notify the switcher thread (optionally updating `active`).
    Consume {
        action: SwitcherKeyAction,
        next_active: bool,
    },
    /// Notify the switcher thread AND pass the key through to the OS (always used for `Alt` up).
    PassAndNotify {
        action: SwitcherKeyAction,
        next_active: bool,
    },
}

#[inline]
fn is_alt_vk(vk: u32) -> bool {
    vk == u32::from(VK_MENU.0) || vk == u32::from(VK_LMENU.0) || vk == u32::from(VK_RMENU.0)
}

/// Pure classifier for `Alt+Tab` Window Switcher keyboard events.
pub(crate) fn classify_switcher_key(inp: KeyHookInput) -> HookDecision {
    if inp.injected {
        return HookDecision::PassThrough;
    }
    let is_down = inp.msg == WM_KEYDOWN || inp.msg == WM_SYSKEYDOWN;
    let is_up = inp.msg == WM_KEYUP || inp.msg == WM_SYSKEYUP;

    if !inp.active {
        if is_down
            && inp.vk == u32::from(VK_TAB.0)
            && inp.alt_down
        {
            let action = if inp.shift_down {
                SwitcherKeyAction::OpenReverse
            } else {
                SwitcherKeyAction::OpenForward
            };
            return HookDecision::Consume {
                action,
                next_active: true,
            };
        }
        return HookDecision::PassThrough;
    }

    // Active switcher: releasing Alt commits selection and ALWAYS passes Alt-up through to OS.
    if is_up && is_alt_vk(inp.vk) {
        return HookDecision::PassAndNotify {
            action: SwitcherKeyAction::Commit,
            next_active: false,
        };
    }

    // Fail-safe self-heal: if Alt is somehow no longer physically held when another key arrives,
    // commit and immediately release keyboard capture.
    if !inp.alt_down && !is_alt_vk(inp.vk) {
        return HookDecision::PassAndNotify {
            action: SwitcherKeyAction::Commit,
            next_active: false,
        };
    }

    if !is_down {
        return HookDecision::PassThrough;
    }

    if inp.vk == u32::from(VK_TAB.0) {
        let action = if inp.shift_down {
            SwitcherKeyAction::Prev
        } else {
            SwitcherKeyAction::Next
        };
        HookDecision::Consume {
            action,
            next_active: true,
        }
    } else if inp.vk == u32::from(VK_RIGHT.0) || inp.vk == u32::from(VK_DOWN.0) {
        HookDecision::Consume {
            action: SwitcherKeyAction::Next,
            next_active: true,
        }
    } else if inp.vk == u32::from(VK_LEFT.0) || inp.vk == u32::from(VK_UP.0) {
        HookDecision::Consume {
            action: SwitcherKeyAction::Prev,
            next_active: true,
        }
    } else if inp.vk == u32::from(VK_Q.0) {
        HookDecision::Consume {
            action: SwitcherKeyAction::CloseSelected,
            next_active: true,
        }
    } else if inp.vk == u32::from(VK_H.0) {
        HookDecision::Consume {
            action: SwitcherKeyAction::HideSelected,
            next_active: true,
        }
    } else if inp.vk == u32::from(VK_ESCAPE.0) {
        HookDecision::Consume {
            action: SwitcherKeyAction::Cancel,
            next_active: false,
        }
    } else if inp.vk == u32::from(VK_RETURN.0) || inp.vk == u32::from(VK_SPACE.0) {
        HookDecision::Consume {
            action: SwitcherKeyAction::Commit,
            next_active: false,
        }
    } else {
        HookDecision::PassThrough
    }
}

static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
/// The opening the keys go to now.
static SESSION: HookSession = HookSession::new();

/// Which opening of the switcher has the keyboard, by number: 0 for none. The hook gives and takes
/// it as the keys come. The switcher's thread is always a little behind the keys, and takes it only
/// from the opening it means: letting go of `Alt` and pressing `Alt+Tab` again at once, it was still
/// closing the first, and took the keyboard from the second, which then never heard `Alt` come up
/// and stayed on the screen.
pub(crate) struct HookSession {
    now: AtomicU32,
    last: AtomicU32,
}

impl HookSession {
    const fn new() -> Self {
        Self {
            now: AtomicU32::new(0),
            last: AtomicU32::new(0),
        }
    }

    fn is_active(&self) -> bool {
        self.now.load(Ordering::Acquire) != 0
    }

    /// Takes in what a key did (`next_active`): the number of the opening it was for.
    fn key(&self, action: SwitcherKeyAction, next_active: bool) -> u32 {
        let opens = masks_held_alt(action);
        let session = if opens {
            // Never 0, which is none.
            (self.last.load(Ordering::Relaxed).wrapping_add(1)).max(1)
        } else {
            self.now.load(Ordering::Acquire)
        };
        if opens {
            self.last.store(session, Ordering::Relaxed);
        }
        self.now.store(if next_active { session } else { 0 }, Ordering::Release);
        session
    }

    /// Lets go of the keyboard for the opening `session`, if that one still has it.
    fn release(&self, session: u32) {
        if session != 0 {
            let _ = self.now.compare_exchange(session, 0, Ordering::AcqRel, Ordering::Relaxed);
        }
    }

    fn clear(&self) {
        self.now.store(0, Ordering::Release);
    }
}

/// The switcher's thread is done with the opening `session`: the keys are the apps' again, unless
/// they have opened it once more meanwhile.
pub(crate) fn release_keys(session: u32) {
    SESSION.release(session);
}

/// Whether `Alt` is held down now.
pub(crate) fn alt_is_held() -> bool {
    key_is_down(VK_MENU.0)
}

/// Posted by the hook to its own thread, to mask the held `Alt`.
const WM_MASK_ALT: u32 = WM_APP + 1;
/// So is how late (ms, in `WPARAM`) a key came to the hook: every program that listens to the
/// keyboard or the mouse is asked in turn, and one of them held it up, not the switcher.
const WM_LATE_KEY: u32 = WM_APP + 3;
/// What is late.
const LATE_KEY: u32 = 60;

#[inline]
fn key_is_down(vk: u16) -> bool {
    // SAFETY: Read-only async key state query.
    (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0
}

/// What goes with a key to the switcher's thread, in one `LPARAM`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyStamp {
    /// The opening it is for (`HookSession`).
    pub(crate) session: u32,
    /// When Windows had it, by its tick count.
    pub(crate) pressed: u32,
}

impl KeyStamp {
    fn to_lparam(self) -> isize {
        (u64::from(self.pressed) << 32 | u64::from(self.session)) as isize
    }

    pub(crate) fn from_lparam(raw: isize) -> Self {
        let raw = raw as u64;
        Self { session: raw as u32, pressed: (raw >> 32) as u32 }
    }

    /// How long ago it was pressed (ms).
    pub(crate) fn waited(self) -> u32 {
        // SAFETY: Plain read.
        let waited = unsafe { GetTickCount() }.wrapping_sub(self.pressed);
        // Pressed after that: the two clocks are read at different steps.
        if waited > u32::MAX / 2 { 0 } else { waited }
    }
}

/// Takes in what the key did and hands it to the switcher's thread, with the opening it is for.
fn hand_over(target: isize, action: SwitcherKeyAction, next_active: bool, pressed: u32) {
    let session = SESSION.key(action, next_active);
    let late = KeyStamp { session, pressed }.waited();
    if late >= LATE_KEY {
        tell_own_thread(WM_LATE_KEY, late as usize);
    }
    // SAFETY: Posts two numbers to a window that may be gone by now, which only fails.
    let _ = unsafe {
        PostMessageW(
            Some(HWND(target as *mut c_void)),
            WM_SWITCHER_KEY,
            WPARAM(action as usize),
            LPARAM(KeyStamp { session, pressed }.to_lparam()),
        )
    };
}

/// From the hook, which is called on its own thread, for once it has answered.
fn tell_own_thread(msg: u32, what: usize) {
    // SAFETY: Posts a plain message to this same thread, whose loop takes it.
    let _ = unsafe { PostThreadMessageW(GetCurrentThreadId(), msg, WPARAM(what), LPARAM(0)) };
}

unsafe extern "system" fn switcher_keyboard_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode == HC_ACTION as i32 && lparam.0 != 0 {
        let target_raw = HOOK_TARGET_HWND.load(Ordering::Acquire);
        if target_raw != 0 {
            // SAFETY: Win32 guarantees `lparam` points to a valid `KBDLLHOOKSTRUCT`.
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            let active = SESSION.is_active();
            let msg = wparam.0 as u32;
            let injected = (kb.flags.0 & LLKHF_INJECTED_MASK) != 0;
            let alt_down = (kb.flags.0 & LLKHF_ALTDOWN_MASK) != 0 || key_is_down(VK_MENU.0);
            // Fast path: when inactive and not Tab, skip extra GetAsyncKeyState calls completely.
            if !active && (injected || kb.vkCode != u32::from(VK_TAB.0) || !alt_down) {
                return unsafe { CallNextHookEx(None, ncode, wparam, lparam) };
            }
            let inp = KeyHookInput {
                active,
                vk: kb.vkCode,
                msg,
                injected,
                alt_down,
                shift_down: key_is_down(VK_SHIFT.0),
            };
            match classify_switcher_key(inp) {
                HookDecision::PassThrough => {}
                HookDecision::Consume {
                    action,
                    next_active,
                } => {
                    hand_over(target_raw, action, next_active, kb.time);
                    if masks_held_alt(action) {
                        tell_own_thread(WM_MASK_ALT, 0);
                    }
                    return LRESULT(1);
                }
                HookDecision::PassAndNotify {
                    action,
                    next_active,
                } => hand_over(target_raw, action, next_active, kb.time),
            }
        }
    }
    // SAFETY: Pass event to next hook in chain.
    unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
}

/// How often the hook is put back: Windows silently removes a low-level hook that once answered
/// late (sleep and resume, a game that has every core), and tells nobody: until it is back,
/// `Alt+Tab` is Windows' own.
const RENEW_MS: u32 = 5_000;

/// The hook itself, on the thread that answers it.
struct Hook(HHOOK);

impl Hook {
    fn install() -> Option<Self> {
        // SAFETY: Installed on a thread that pumps messages, and removed in `Drop` on it.
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(switcher_keyboard_proc),
                Some(module.into()),
                0,
            )
            .ok()
        }
        .map(Self)
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: Balances `SetWindowsHookExW`, on the thread that installed it.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// The low-level `Alt+Tab` keyboard hook, on a thread of its own (see the module's notes), until
/// dropped. It hands the keys to `target_hwnd`'s thread with `WM_SWITCHER_KEY`.
pub(crate) struct SwitcherKeyHook {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl SwitcherKeyHook {
    pub(crate) fn install(target_hwnd: HWND) -> Option<Self> {
        SESSION.clear();
        HOOK_TARGET_HWND.store(target_hwnd.0 as isize, Ordering::Release);
        let (started, up) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("mako-switcher-keys".into())
            .stack_size(256 * 1024)
            .spawn(move || answer_keys(&started))
            .ok();
        let thread_id = thread
            .as_ref()
            .and_then(|_| up.recv().ok().flatten());
        let Some(thread_id) = thread_id else {
            HOOK_TARGET_HWND.store(0, Ordering::Release);
            if let Some(thread) = thread {
                let _ = thread.join();
            }
            return None;
        };
        Some(Self {
            thread_id,
            thread,
        })
    }
}

impl Drop for SwitcherKeyHook {
    fn drop(&mut self) {
        SESSION.clear();
        HOOK_TARGET_HWND.store(0, Ordering::Release);
        // SAFETY: Ends the hook's own thread, which is in its message loop and takes the hook
        // with it.
        let _ = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The hook's thread: answers it, and nothing else, until `WM_QUIT`.
fn answer_keys(started: &mpsc::Sender<Option<u32>>) {
    let Some(mut hook) = Hook::install() else {
        let _ = started.send(None);
        return;
    };
    // SAFETY: This thread's own priority, and a timer gone with it. It works for a few
    // microseconds a key, and each key of the system waits for that.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        SetTimer(None, 0, RENEW_MS, None);
    }
    // SAFETY: Reads this thread's id; its message queue exists from the timer on.
    if started.send(Some(unsafe { GetCurrentThreadId() })).is_err() {
        return;
    }
    let mut msg = MSG::default();
    // SAFETY: This thread's own message loop.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        match msg.message {
            WM_TIMER if !SESSION.is_active() => {
                // The new one first, so that no key passes unseen in between.
                if let Some(renewed) = Hook::install() {
                    hook = renewed;
                }
            }
            WM_MASK_ALT => inject_alt_mask(),
            WM_LATE_KEY => crate::shell_diag(&format!(
                "switcher: a key came {} ms late from Windows, before Mako had it",
                msg.wParam.0
            )),
            _ => {}
        }
        // SAFETY: Dispatches this thread's own message.
        unsafe { DispatchMessageW(&msg) };
    }
    drop(hook);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(vk: u16, msg: u32, active: bool, alt: bool) -> KeyHookInput {
        KeyHookInput {
            active,
            vk: u32::from(vk),
            msg,
            injected: false,
            alt_down: alt,
            shift_down: false,
        }
    }

    #[test]
    fn alt_tab_opens_and_win_tab_passes_through() {
        assert_eq!(
            classify_switcher_key(key(VK_TAB.0, WM_SYSKEYDOWN, false, true)),
            HookDecision::Consume {
                action: SwitcherKeyAction::OpenForward,
                next_active: true,
            }
        );

        let mut rev = key(VK_TAB.0, WM_SYSKEYDOWN, false, true);
        rev.shift_down = true;
        assert_eq!(
            classify_switcher_key(rev),
            HookDecision::Consume {
                action: SwitcherKeyAction::OpenReverse,
                next_active: true,
            }
        );

        // With no `Alt`, `Tab` is not the switcher's, `Win` held or not.
        assert_eq!(
            classify_switcher_key(key(VK_TAB.0, WM_KEYDOWN, false, false)),
            HookDecision::PassThrough
        );
    }

    /// `Alt` let go and `Alt+Tab` pressed again while the switcher's thread still closes the first:
    /// what it does about that one leaves the second its keyboard, or `Alt` coming up would go
    /// unheard and the switcher stay on the screen.
    #[test]
    fn a_key_goes_with_its_opening_and_when_it_was_pressed() {
        for stamp in [
            KeyStamp { session: 1, pressed: 0 },
            KeyStamp { session: u32::MAX, pressed: u32::MAX },
            KeyStamp { session: 7, pressed: 0x8000_0001 },
        ] {
            assert_eq!(KeyStamp::from_lparam(stamp.to_lparam()), stamp);
        }
        // SAFETY: Plain read.
        let now = unsafe { GetTickCount() };
        let ago = KeyStamp { session: 1, pressed: now.wrapping_sub(500) }.waited();
        assert!((500..5000).contains(&ago), "{ago} ms");
        assert_eq!(KeyStamp { session: 1, pressed: now.wrapping_add(10_000) }.waited(), 0);
    }

    #[test]
    fn closing_one_opening_never_takes_the_keyboard_from_the_next() {
        let keys = HookSession::new();
        let first = keys.key(SwitcherKeyAction::OpenForward, true);
        assert_eq!(keys.key(SwitcherKeyAction::Next, true), first);
        assert_eq!(keys.key(SwitcherKeyAction::Commit, false), first);
        assert!(!keys.is_active());
        let second = keys.key(SwitcherKeyAction::OpenForward, true);
        assert_ne!(first, second);
        keys.release(first);
        assert!(keys.is_active(), "the thread is only now done with the first");
        assert_eq!(keys.key(SwitcherKeyAction::Commit, false), second, "and Alt up is heard");
        // Closed by the mouse with Alt still held: the keys are the apps' again.
        let third = keys.key(SwitcherKeyAction::OpenReverse, true);
        keys.release(third);
        assert!(!keys.is_active());
        // Whatever the thread says of none, or after so many that the numbers start over.
        keys.release(0);
        keys.last.store(u32::MAX, Ordering::Relaxed);
        assert_ne!(keys.key(SwitcherKeyAction::OpenForward, true), 0);
    }

    #[test]
    fn active_switcher_handles_navigation_q_h_esc_alt_up_and_self_heal() {
        assert_eq!(
            classify_switcher_key(key(VK_TAB.0, WM_SYSKEYDOWN, true, true)),
            HookDecision::Consume {
                action: SwitcherKeyAction::Next,
                next_active: true,
            }
        );
        assert_eq!(
            classify_switcher_key(key(VK_LEFT.0, WM_SYSKEYDOWN, true, true)),
            HookDecision::Consume {
                action: SwitcherKeyAction::Prev,
                next_active: true,
            }
        );
        assert_eq!(
            classify_switcher_key(key(VK_Q.0, WM_SYSKEYDOWN, true, true)),
            HookDecision::Consume {
                action: SwitcherKeyAction::CloseSelected,
                next_active: true,
            }
        );
        assert_eq!(
            classify_switcher_key(key(VK_H.0, WM_SYSKEYDOWN, true, true)),
            HookDecision::Consume {
                action: SwitcherKeyAction::HideSelected,
                next_active: true,
            }
        );
        assert_eq!(
            classify_switcher_key(key(VK_ESCAPE.0, WM_SYSKEYDOWN, true, true)),
            HookDecision::Consume {
                action: SwitcherKeyAction::Cancel,
                next_active: false,
            }
        );
        // Alt release MUST pass through to OS while committing.
        assert_eq!(
            classify_switcher_key(key(VK_LMENU.0, WM_KEYUP, true, false)),
            HookDecision::PassAndNotify {
                action: SwitcherKeyAction::Commit,
                next_active: false,
            }
        );
        // Only opening masks the held Alt; later keys come after it.
        assert!(masks_held_alt(SwitcherKeyAction::OpenForward));
        assert!(masks_held_alt(SwitcherKeyAction::OpenReverse));
        assert!(!masks_held_alt(SwitcherKeyAction::Next));
        assert!(!masks_held_alt(SwitcherKeyAction::Commit));
        // The mask key is injected, so the hook lets it through even while active.
        let mut mask = key(ALT_MASK_VK, WM_SYSKEYDOWN, true, true);
        mask.injected = true;
        assert_eq!(classify_switcher_key(mask), HookDecision::PassThrough);
        // Self-heal when Alt was lost out-of-band.
        assert_eq!(
            classify_switcher_key(key(0x41, WM_KEYDOWN, true, false)),
            HookDecision::PassAndNotify {
                action: SwitcherKeyAction::Commit,
                next_active: false,
            }
        );
    }
}

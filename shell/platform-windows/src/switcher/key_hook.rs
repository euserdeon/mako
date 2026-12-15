//! Ultra-lightweight, fail-safe `WH_KEYBOARD_LL` hook for Mako's Liquid Glass `Alt+Tab` Switcher.
//!
//! Safety invariants:
//! - Only intercepts `Alt+Tab` / `Alt+Shift+Tab` when neither `Ctrl` nor `Win` is held (leaving
//!   `Ctrl+Alt+Shift+F11` emergency exit, `Ctrl+Alt+Tab`, and `Win+Tab` untouched).
//! - Always passes `Alt` key-up through to the OS so modifier state can NEVER get stuck.
//! - Self-heals if `Alt` is physically released out-of-band (e.g. UAC elevation screen).
//! - Masks the held `Alt` when the switcher opens (an unassigned key, injected), so its release
//!   is not a lone `Alt` tap: that opens the window menu, or Firefox's hidden menu bar, which
//!   slides its page down and back up.
//! - Never blocks inside the hook callback — performs only atomic loads/stores and non-blocking
//!   `PostMessageW`.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_H, VK_LEFT, VK_LMENU, VK_LWIN, VK_MENU,
    VK_Q, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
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

/// Presses and releases `ALT_MASK_VK` (injected, so this hook passes it on).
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
    // SAFETY: Two well-formed keyboard inputs; queued, never blocking the hook.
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
    pub(crate) ctrl_down: bool,
    pub(crate) win_down: bool,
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
            && !inp.ctrl_down
            && !inp.win_down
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
static SWITCHER_ACTIVE: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_hook_active(active: bool) {
    SWITCHER_ACTIVE.store(active, Ordering::Release);
}

#[inline]
fn key_is_down(vk: u16) -> bool {
    // SAFETY: Read-only async key state query.
    (unsafe { GetAsyncKeyState(i32::from(vk)) } as u16 & 0x8000) != 0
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
            let active = SWITCHER_ACTIVE.load(Ordering::Acquire);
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
                ctrl_down: key_is_down(VK_CONTROL.0),
                win_down: key_is_down(VK_LWIN.0) || key_is_down(VK_RWIN.0),
            };
            match classify_switcher_key(inp) {
                HookDecision::PassThrough => {}
                HookDecision::Consume {
                    action,
                    next_active,
                } => {
                    SWITCHER_ACTIVE.store(next_active, Ordering::Release);
                    if masks_held_alt(action) {
                        inject_alt_mask();
                    }
                    let target = HWND(target_raw as *mut c_void);
                    let _ = unsafe {
                        PostMessageW(
                            Some(target),
                            WM_SWITCHER_KEY,
                            WPARAM(action as usize),
                            LPARAM(0),
                        )
                    };
                    return LRESULT(1);
                }
                HookDecision::PassAndNotify {
                    action,
                    next_active,
                } => {
                    SWITCHER_ACTIVE.store(next_active, Ordering::Release);
                    let target = HWND(target_raw as *mut c_void);
                    let _ = unsafe {
                        PostMessageW(
                            Some(target),
                            WM_SWITCHER_KEY,
                            WPARAM(action as usize),
                            LPARAM(0),
                        )
                    };
                }
            }
        }
    }
    // SAFETY: Pass event to next hook in chain.
    unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
}

/// RAII guard for the low-level `Alt+Tab` keyboard hook.
pub(crate) struct SwitcherKeyHook {
    hook: HHOOK,
}

impl SwitcherKeyHook {
    pub(crate) fn install(target_hwnd: HWND) -> Option<Self> {
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        SWITCHER_ACTIVE.store(false, Ordering::Release);
        HOOK_TARGET_HWND.store(target_hwnd.0 as isize, Ordering::Release);
        // SAFETY: Installed on a thread running a live Win32 message loop; unhooked in `Drop`.
        let hook = unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(switcher_keyboard_proc),
                Some(module.into()),
                0,
            )
        }
        .ok()?;
        Some(Self { hook })
    }
}

impl Drop for SwitcherKeyHook {
    fn drop(&mut self) {
        SWITCHER_ACTIVE.store(false, Ordering::Release);
        HOOK_TARGET_HWND.store(0, Ordering::Release);
        if !self.hook.is_invalid() {
            // SAFETY: Balances `SetWindowsHookExW`.
            let _ = unsafe { UnhookWindowsHookEx(self.hook) };
        }
    }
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
            ctrl_down: false,
            win_down: false,
        }
    }

    #[test]
    fn alt_tab_opens_and_ctrl_or_win_combos_pass_through() {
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

        let mut ctrl_alt_tab = key(VK_TAB.0, WM_SYSKEYDOWN, false, true);
        ctrl_alt_tab.ctrl_down = true;
        assert_eq!(
            classify_switcher_key(ctrl_alt_tab),
            HookDecision::PassThrough
        );

        let mut win_tab = key(VK_TAB.0, WM_SYSKEYDOWN, false, true);
        win_tab.win_down = true;
        assert_eq!(classify_switcher_key(win_tab), HookDecision::PassThrough);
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

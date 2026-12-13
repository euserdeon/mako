//! Ultra-lightweight `WH_KEYBOARD_LL` hook that intercepts hardware volume keys (`VK_VOLUME_UP`,
//! `VK_VOLUME_DOWN`, `VK_VOLUME_MUTE`) so Mako's Liquid Glass HUD replaces the native Windows 11
//! volume flyout cleanly with zero process injection.

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, PostMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::WM_HUD_VOLUME_KEY;

/// Encoded `WPARAM` actions posted from the hook callback to the HUD service thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub(crate) enum HudKeyAction {
    Up = 1,
    Down = 2,
    Mute = 3,
}

impl HudKeyAction {
    pub(crate) fn from_wparam(raw: usize) -> Option<Self> {
        match raw {
            1 => Some(Self::Up),
            2 => Some(Self::Down),
            3 => Some(Self::Mute),
            _ => None,
        }
    }
}

/// Pure decision for a low-level keyboard event in the Volume HUD hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HudKeyDecision {
    /// Unrelated key: pass straight through to Windows.
    PassThrough,
    /// Swallow key-up of a volume key so Windows never sees a stray release and opens its flyout.
    ConsumeOnly,
    /// Swallow key-down and step volume/mute via Core Audio.
    ConsumeAndTrigger(HudKeyAction),
}

/// Pure classifier deciding whether a low-level keyboard event belongs to the Volume HUD.
///
/// Consumes both key-down and key-up (and both physical and driver/software-injected volume keys,
/// such as keyboard dials/Fn utilities, since Mako itself adjusts volume via Core Audio and never
/// injects `VK_VOLUME_*`).
#[inline]
pub(crate) fn classify_hud_key(vk: u32, msg: u32) -> HudKeyDecision {
    let action = if vk == u32::from(VK_VOLUME_UP.0) {
        HudKeyAction::Up
    } else if vk == u32::from(VK_VOLUME_DOWN.0) {
        HudKeyAction::Down
    } else if vk == u32::from(VK_VOLUME_MUTE.0) {
        HudKeyAction::Mute
    } else {
        return HudKeyDecision::PassThrough;
    };

    if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
        HudKeyDecision::ConsumeAndTrigger(action)
    } else if msg == WM_KEYUP || msg == WM_SYSKEYUP {
        HudKeyDecision::ConsumeOnly
    } else {
        HudKeyDecision::PassThrough
    }
}

static HOOK_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn hud_keyboard_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode == HC_ACTION as i32 && lparam.0 != 0 {
        let target_raw = HOOK_TARGET_HWND.load(Ordering::Acquire);
        if target_raw != 0 {
            // SAFETY: Win32 guarantees `lparam` points to a valid `KBDLLHOOKSTRUCT` when `ncode == HC_ACTION`.
            let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
            match classify_hud_key(kb.vkCode, wparam.0 as u32) {
                HudKeyDecision::PassThrough => {}
                HudKeyDecision::ConsumeOnly => return LRESULT(1),
                HudKeyDecision::ConsumeAndTrigger(action) => {
                    let target = HWND(target_raw as *mut c_void);
                    // Non-blocking post keeps the low-level hook callback under ~1 µs; swallowing
                    // both key-down and key-up prevents Windows 11's native volume flyout from
                    // appearing alongside Mako's Liquid Glass HUD.
                    let _ = unsafe {
                        PostMessageW(
                            Some(target),
                            WM_HUD_VOLUME_KEY,
                            WPARAM(action as usize),
                            LPARAM(0),
                        )
                    };
                    return LRESULT(1);
                }
            }
        }
    }
    // SAFETY: Pass every non-volume key immediately to the next hook in the chain.
    unsafe { CallNextHookEx(None, ncode, wparam, lparam) }
}

/// RAII guard for the low-level volume key hook (installed on the HUD thread's message loop).
pub(crate) struct VolumeKeyHook {
    hook: HHOOK,
}

impl VolumeKeyHook {
    pub(crate) fn install(target_hwnd: HWND) -> Option<Self> {
        let module = unsafe { GetModuleHandleW(None) }.ok()?;
        HOOK_TARGET_HWND.store(target_hwnd.0 as isize, Ordering::Release);
        // SAFETY: Installed on a thread with an active Win32 message loop; unhooked in `Drop`.
        let hook = unsafe {
            SetWindowsHookExW(WH_KEYBOARD_LL, Some(hud_keyboard_proc), Some(module.into()), 0)
        }
        .ok()?;
        Some(Self { hook })
    }
}

impl Drop for VolumeKeyHook {
    fn drop(&mut self) {
        HOOK_TARGET_HWND.store(0, Ordering::Release);
        if !self.hook.is_invalid() {
            // SAFETY: Unhooks the exact `HHOOK` returned by `SetWindowsHookExW`.
            let _ = unsafe { UnhookWindowsHookEx(self.hook) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::WM_KEYUP;

    #[test]
    fn classify_hud_key_consumes_down_and_up_volume_keys_and_ignores_others() {
        assert_eq!(
            classify_hud_key(u32::from(VK_VOLUME_UP.0), WM_KEYDOWN),
            HudKeyDecision::ConsumeAndTrigger(HudKeyAction::Up)
        );
        assert_eq!(
            classify_hud_key(u32::from(VK_VOLUME_DOWN.0), WM_SYSKEYDOWN),
            HudKeyDecision::ConsumeAndTrigger(HudKeyAction::Down)
        );
        assert_eq!(
            classify_hud_key(u32::from(VK_VOLUME_MUTE.0), WM_KEYDOWN),
            HudKeyDecision::ConsumeAndTrigger(HudKeyAction::Mute)
        );
        // Key-up of volume keys is swallowed silently so Windows never shows a stray flyout.
        assert_eq!(
            classify_hud_key(u32::from(VK_VOLUME_UP.0), WM_KEYUP),
            HudKeyDecision::ConsumeOnly
        );
        assert_eq!(
            classify_hud_key(u32::from(VK_VOLUME_MUTE.0), WM_SYSKEYUP),
            HudKeyDecision::ConsumeOnly
        );
        // Unrelated keys pass straight through.
        assert_eq!(
            classify_hud_key(0x41, WM_KEYDOWN),
            HudKeyDecision::PassThrough
        );
    }
}

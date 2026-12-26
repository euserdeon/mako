//! Unified low-level keyboard hook for Mako's system-shortcut replacements:
//! - Lone tap of the Windows key → Mako Launcher (in place of Windows Start)
//! - `Win+E` → Mako Finder (in place of Windows File Explorer)
//! - `Ctrl+Shift+Esc` → Mako Activity Monitor (in place of Windows Task Manager)
//! - `Win+Tab` → Mission Control (in place of Windows Task View), only when asked for in Settings
//! - `Win+.` → Mako's emojis (Windows' own stay at `Win+;`)
//! - `Win+V` → Mako's clipboard history (in place of Windows' own)
//! - Calculator key (`VK_LAUNCH_APP2`) → Mako Calculator (opt-in in Settings)
//!
//! Safety invariants:
//! - One lightweight `WH_KEYBOARD_LL` thread handles all enabled shortcuts; when every toggle is
//!   off, no hook or thread runs (`0%` overhead).
//! - The Windows key going down always passes through, so `Win+L`, `Win+Shift+S`, Game Bar and
//!   every unintercepted shortcut keep working untouched.
//! - Whenever a lone `Win` tap or `Win+E` is intercepted, the release of the Windows key is
//!   preceded by an unassigned key (`MASK_VK`) so Windows never opens Start. If `SendInput`
//!   cannot deliver that sequence, the release passes through unchanged so `Win` never sticks.
//! - Swallowing `E` or `Esc` never touches modifier keys (`Ctrl`, `Shift`, `Alt`), and any
//!   non-matching press clears stale swallowed state if a key-up was lost across a secure desktop.
//! - The callback only inspects key codes and posts a message to the Dock's HWND; it never
//!   allocates or draws, so typing never waits for a frame.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::mpsc;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_E, VK_ESCAPE,
    VK_LWIN, VK_MENU, VK_OEM_PERIOD, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG,
    PostMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN, WM_TIMER,
};

/// Posted to the Dock's window for a lone tap of the Windows key.
pub const WM_APP_LAUNCHER_KEY: u32 = 0x8000 + 57;
/// Posted to the Dock's window for `Win+E`.
pub const WM_APP_FINDER_KEY: u32 = 0x8000 + 59;
/// Posted to the Dock's window for `Ctrl+Shift+Esc`.
pub const WM_APP_ACTIVITY_KEY: u32 = 0x8000 + 60;
/// Posted to the Dock's window for `Win+Tab`.
pub const WM_APP_MISSION_KEY: u32 = 0x8000 + 61;
/// Posted to the Dock's window for `Win+.`.
pub const WM_APP_EMOJI_KEY: u32 = 0x8000 + 62;
/// Posted to the Dock's window for `Win+V`.
pub const WM_APP_CLIPBOARD_KEY: u32 = 0x8000 + 63;
/// Posted to the Dock's window for the keyboard's Calculator key (`VK_LAUNCH_APP2`).
pub const WM_APP_CALCULATOR_KEY: u32 = 0x8000 + 64;

/// A key no keyboard has and Windows assigns to nothing (as AutoHotkey suggests for masking Win).
const MASK_VK: u16 = 0xE8;

/// Marks synthetic keys injected by this hook so they are never treated as user input.
const OURS: usize = 0x4D41_4B4C;

/// How often the hook is reinstalled: Windows silently removes a low-level hook that once
/// answered late (sleep/resume, debugger pause).
const RENEW_MS: u32 = 60_000;

const FLAG_LAUNCHER_WIN_TAP: u8 = 1 << 0;
const FLAG_FINDER_WIN_E: u8 = 1 << 1;
const FLAG_ACTIVITY_CTRL_SHIFT_ESC: u8 = 1 << 2;
const FLAG_MISSION_WIN_TAB: u8 = 1 << 3;
const FLAG_EMOJI_WIN_DOT: u8 = 1 << 4;
const FLAG_CLIPBOARD_WIN_V: u8 = 1 << 5;
const FLAG_CALCULATOR_KEY: u8 = 1 << 6;

/// The V key.
const KEY_V: u16 = 0x56;
/// The hardware Calculator media key (`VK_LAUNCH_APP2`).
const VK_LAUNCH_APP2: u16 = 0xB7;

/// Which system shortcuts Mako should currently intercept.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShortcutConfig {
    /// A lone tap of the Windows key opens Mako's launcher instead of Start.
    pub launcher_win_tap: bool,
    /// `Win+E` opens Mako Finder instead of Windows File Explorer.
    pub finder_win_e: bool,
    /// `Ctrl+Shift+Esc` opens Mako Activity Monitor instead of Windows Task Manager.
    pub activity_ctrl_shift_esc: bool,
    /// `Win+Tab` opens Mission Control instead of Windows Task View.
    pub mission_win_tab: bool,
    /// `Win+.` opens Mako's emojis instead of Windows' panel.
    pub emoji_win_dot: bool,
    /// `Win+V` opens Mako's clipboard history instead of Windows' own.
    pub clipboard_win_v: bool,
    /// The keyboard's Calculator key (`VK_LAUNCH_APP2`) opens Mako Calculator.
    pub calculator_key: bool,
}

impl ShortcutConfig {
    /// Whether at least one shortcut is enabled and requires the low-level hook.
    pub const fn any_enabled(self) -> bool {
        self.launcher_win_tap
            || self.finder_win_e
            || self.activity_ctrl_shift_esc
            || self.mission_win_tab
            || self.emoji_win_dot
            || self.clipboard_win_v
            || self.calculator_key
    }

    const fn to_bits(self) -> u8 {
        (if self.launcher_win_tap {
            FLAG_LAUNCHER_WIN_TAP
        } else {
            0
        }) | (if self.finder_win_e {
            FLAG_FINDER_WIN_E
        } else {
            0
        }) | (if self.activity_ctrl_shift_esc {
            FLAG_ACTIVITY_CTRL_SHIFT_ESC
        } else {
            0
        }) | (if self.mission_win_tab {
            FLAG_MISSION_WIN_TAB
        } else {
            0
        }) | (if self.emoji_win_dot {
            FLAG_EMOJI_WIN_DOT
        } else {
            0
        }) | (if self.clipboard_win_v {
            FLAG_CLIPBOARD_WIN_V
        } else {
            0
        }) | (if self.calculator_key {
            FLAG_CALCULATOR_KEY
        } else {
            0
        })
    }

    const fn from_bits(bits: u8) -> Self {
        Self {
            launcher_win_tap: (bits & FLAG_LAUNCHER_WIN_TAP) != 0,
            finder_win_e: (bits & FLAG_FINDER_WIN_E) != 0,
            activity_ctrl_shift_esc: (bits & FLAG_ACTIVITY_CTRL_SHIFT_ESC) != 0,
            mission_win_tab: (bits & FLAG_MISSION_WIN_TAB) != 0,
            emoji_win_dot: (bits & FLAG_EMOJI_WIN_DOT) != 0,
            clipboard_win_v: (bits & FLAG_CLIPBOARD_WIN_V) != 0,
            calculator_key: (bits & FLAG_CALCULATOR_KEY) != 0,
        }
    }
}

/// One key going down or up, as the hook observes it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct KeyStroke {
    pub(crate) vk: u16,
    pub(crate) down: bool,
    /// The key was already down before this event (auto-repeat).
    pub(crate) was_down: bool,
    pub(crate) ctrl: bool,
    pub(crate) shift: bool,
    pub(crate) alt: bool,
    /// Synthetic event injected by this hook.
    pub(crate) ours: bool,
}

/// Action the hook callback should take for a [`KeyStroke`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShortcutDecision {
    /// Forward the event unchanged to the next hook.
    Pass,
    /// Suppress the event without emitting a Dock action (key repeat or release of swallowed key).
    Swallow,
    /// Suppress a lone `Win` release, inject a masked release, and toggle the Launcher.
    TriggerLauncherMasked,
    /// Suppress `E` down during `Win+E` and open Finder (the upcoming `Win` release will be masked).
    TriggerFinder,
    /// Suppress `Esc` down during `Ctrl+Shift+Esc` and open Activity Monitor.
    TriggerActivity,
    /// Suppress `Tab` down during `Win+Tab` and open Mission Control (the `Win` release is masked).
    TriggerMission,
    /// Suppress `.` down during `Win+.` and open the emojis (the `Win` release is masked).
    TriggerEmoji,
    /// Suppress `V` down during `Win+V` and open the clipboard history (the `Win` release is
    /// masked).
    TriggerClipboard,
    /// Suppress `VK_LAUNCH_APP2` down and open Mako Calculator.
    TriggerCalculator,
    /// Suppress `Win` release after an intercepted `Win+E` chord and inject a masked release so
    /// Start stays shut.
    MaskWinReleaseOnly,
}

/// Pure, Win32-free state machine that classifies key strokes into [`ShortcutDecision`]s.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ShortcutTracker {
    win_held: Option<u16>,
    win_lone: bool,
    /// True if we swallowed a `Win+<key>` chord (so Windows never saw `<key>` and releasing `Win`
    /// would otherwise trigger Start).
    win_swallowed_chord: bool,
    swallowed_e: bool,
    swallowed_esc: bool,
    swallowed_tab: bool,
    swallowed_dot: bool,
    swallowed_v: bool,
    swallowed_calc: bool,
}

impl ShortcutTracker {
    pub(crate) const fn is_win_held(self) -> bool {
        self.win_held.is_some()
    }

    pub(crate) const fn has_swallowed(self) -> bool {
        self.swallowed_e
            || self.swallowed_esc
            || self.swallowed_tab
            || self.swallowed_dot
            || self.swallowed_v
            || self.swallowed_calc
    }

    /// Updates state for `key` under `config` and returns what the hook should do.
    pub(crate) fn handle(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.ours {
            return ShortcutDecision::Pass;
        }

        let is_win = key.vk == VK_LWIN.0 || key.vk == VK_RWIN.0;
        if is_win {
            return self.handle_win_key(key, config);
        }

        if key.vk == VK_E.0 {
            return self.handle_e_key(key, config);
        }

        if key.vk == VK_ESCAPE.0 {
            return self.handle_escape_key(key, config);
        }

        if key.vk == VK_TAB.0 {
            return self.handle_tab_key(key, config);
        }

        if key.vk == VK_OEM_PERIOD.0 {
            return self.handle_dot_key(key, config);
        }

        if key.vk == KEY_V {
            return self.handle_v_key(key, config);
        }

        if key.vk == VK_LAUNCH_APP2 {
            return self.handle_calc_key(key, config);
        }

        // Any other key pressed while Win is held turns it into a normal Windows shortcut.
        if self.win_held.is_some() && key.down {
            self.win_lone = false;
            self.win_swallowed_chord = false;
        }
        ShortcutDecision::Pass
    }

    fn handle_win_key(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.down {
            // Held from before: auto-repeat. If a release was lost (e.g. `Win+L` lock screen),
            // `was_down` is false when pressed anew, so state resets cleanly.
            if self.win_held == Some(key.vk) && key.was_down {
                return ShortcutDecision::Pass;
            }
            let other_held = self.win_held.is_some_and(|vk| vk != key.vk) && key.was_down;
            self.win_held = Some(key.vk);
            self.win_lone = !(key.ctrl || key.alt || key.shift) && !other_held;
            self.win_swallowed_chord = false;
            return ShortcutDecision::Pass;
        }

        if self.win_held != Some(key.vk) {
            return ShortcutDecision::Pass;
        }
        self.win_held = None;
        let was_lone = std::mem::take(&mut self.win_lone);
        let swallowed_chord = std::mem::take(&mut self.win_swallowed_chord);

        if swallowed_chord {
            ShortcutDecision::MaskWinReleaseOnly
        } else if was_lone && config.launcher_win_tap {
            ShortcutDecision::TriggerLauncherMasked
        } else {
            ShortcutDecision::Pass
        }
    }

    fn handle_e_key(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.down {
            if self.win_held.is_some() {
                self.win_lone = false;
                if config.finder_win_e && !key.ctrl && !key.alt && !key.shift {
                    self.win_swallowed_chord = true;
                    if self.swallowed_e {
                        return ShortcutDecision::Swallow;
                    }
                    self.swallowed_e = true;
                    return ShortcutDecision::TriggerFinder;
                }
                self.win_swallowed_chord = false;
            }
            // Self-heal if an earlier `E` key-up was lost across a secure desktop.
            self.swallowed_e = false;
            ShortcutDecision::Pass
        } else if self.swallowed_e {
            self.swallowed_e = false;
            ShortcutDecision::Swallow
        } else {
            ShortcutDecision::Pass
        }
    }

    fn handle_tab_key(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.down {
            if self.win_held.is_some() {
                self.win_lone = false;
                if config.mission_win_tab && !key.ctrl && !key.alt && !key.shift {
                    self.win_swallowed_chord = true;
                    if self.swallowed_tab {
                        return ShortcutDecision::Swallow;
                    }
                    self.swallowed_tab = true;
                    return ShortcutDecision::TriggerMission;
                }
                self.win_swallowed_chord = false;
            }
            // Self-heal if an earlier `Tab` key-up was lost across a secure desktop.
            self.swallowed_tab = false;
            ShortcutDecision::Pass
        } else if self.swallowed_tab {
            self.swallowed_tab = false;
            ShortcutDecision::Swallow
        } else {
            ShortcutDecision::Pass
        }
    }

    fn handle_dot_key(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.down {
            if self.win_held.is_some() {
                self.win_lone = false;
                if config.emoji_win_dot && !key.ctrl && !key.alt && !key.shift {
                    self.win_swallowed_chord = true;
                    if self.swallowed_dot {
                        return ShortcutDecision::Swallow;
                    }
                    self.swallowed_dot = true;
                    return ShortcutDecision::TriggerEmoji;
                }
                self.win_swallowed_chord = false;
            }
            // Self-heal if an earlier `.` key-up was lost across a secure desktop.
            self.swallowed_dot = false;
            ShortcutDecision::Pass
        } else if self.swallowed_dot {
            self.swallowed_dot = false;
            ShortcutDecision::Swallow
        } else {
            ShortcutDecision::Pass
        }
    }

    fn handle_v_key(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.down {
            if self.win_held.is_some() {
                self.win_lone = false;
                if config.clipboard_win_v && !key.ctrl && !key.alt && !key.shift {
                    self.win_swallowed_chord = true;
                    if self.swallowed_v {
                        return ShortcutDecision::Swallow;
                    }
                    self.swallowed_v = true;
                    return ShortcutDecision::TriggerClipboard;
                }
                self.win_swallowed_chord = false;
            }
            // Self-heal if an earlier `V` key-up was lost across a secure desktop.
            self.swallowed_v = false;
            ShortcutDecision::Pass
        } else if self.swallowed_v {
            self.swallowed_v = false;
            ShortcutDecision::Swallow
        } else {
            ShortcutDecision::Pass
        }
    }

    fn handle_escape_key(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.down {
            if self.win_held.is_some() {
                self.win_lone = false;
                self.win_swallowed_chord = false;
                self.swallowed_esc = false;
                return ShortcutDecision::Pass;
            }
            if config.activity_ctrl_shift_esc && key.ctrl && key.shift && !key.alt {
                if self.swallowed_esc {
                    return ShortcutDecision::Swallow;
                }
                self.swallowed_esc = true;
                return ShortcutDecision::TriggerActivity;
            }
            // Self-heal if an earlier `Esc` key-up was lost across a secure desktop.
            self.swallowed_esc = false;
            ShortcutDecision::Pass
        } else if self.swallowed_esc {
            self.swallowed_esc = false;
            ShortcutDecision::Swallow
        } else {
            ShortcutDecision::Pass
        }
    }

    fn handle_calc_key(&mut self, key: KeyStroke, config: ShortcutConfig) -> ShortcutDecision {
        if key.down {
            if self.win_held.is_some() {
                self.win_lone = false;
                self.win_swallowed_chord = false;
                self.swallowed_calc = false;
                return ShortcutDecision::Pass;
            }
            if config.calculator_key && !key.ctrl && !key.alt && !key.shift {
                if self.swallowed_calc {
                    return ShortcutDecision::Swallow;
                }
                self.swallowed_calc = true;
                return ShortcutDecision::TriggerCalculator;
            }
            // Self-heal if an earlier Calculator key-up was lost across a secure desktop.
            self.swallowed_calc = false;
            ShortcutDecision::Pass
        } else if self.swallowed_calc {
            self.swallowed_calc = false;
            ShortcutDecision::Swallow
        } else {
            ShortcutDecision::Pass
        }
    }
}

/// The Dock window notified of intercepted shortcuts (`0`: none).
static TARGET: AtomicIsize = AtomicIsize::new(0);
/// Live bitmask of [`ShortcutConfig`] flags read inside the hook callback.
static CONFIG_BITS: AtomicU8 = AtomicU8::new(0);

/// Whether `Win+.` opens Mako's emojis now.
pub(crate) fn emoji_key_on() -> bool {
    ShortcutConfig::from_bits(CONFIG_BITS.load(Ordering::Acquire)).emoji_win_dot
}

/// Whether `Win+V` opens Mako's clipboard history now.
pub(crate) fn clipboard_key_on() -> bool {
    ShortcutConfig::from_bits(CONFIG_BITS.load(Ordering::Acquire)).clipboard_win_v
}

thread_local! {
    static TRACKER: Cell<ShortcutTracker> = const {
        Cell::new(ShortcutTracker {
            win_held: None,
            win_lone: false,
            win_swallowed_chord: false,
            swallowed_e: false,
            swallowed_esc: false,
            swallowed_tab: false,
            swallowed_dot: false,
            swallowed_v: false,
            swallowed_calc: false,
        })
    };
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

fn is_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: Read-only key state query.
    (unsafe { GetAsyncKeyState(i32::from(vk.0)) } as u16 & 0x8000) != 0
}

/// Injects an unassigned key tap followed by the Windows key release so Start stays shut.
/// Returns `false` when Windows accepted no events (caller must let the original release pass).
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
    // SAFETY: A contiguous `INPUT` slice of the given element size.
    let given = unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
    if given > 0 && (given as usize) < keys.len() {
        // Cut short: the release must still get through so Win can never remain stuck.
        // SAFETY: As above.
        unsafe { SendInput(&keys[2..], size_of::<INPUT>() as i32) };
    }
    given > 0
}

fn post_to_dock(target: isize, msg: u32) {
    if target == 0 {
        return;
    }
    // SAFETY: Posts to the Dock's own window; harmlessly fails if it is closing.
    let _ = unsafe {
        PostMessageW(
            Some(HWND(target as *mut c_void)),
            msg,
            WPARAM(0),
            LPARAM(0),
        )
    };
}

unsafe extern "system" fn keyboard_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        // SAFETY: Windows passes a valid `KBDLLHOOKSTRUCT` with `HC_ACTION`.
        let key = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if key.dwExtraInfo == OURS {
            // SAFETY: Hands synthetic keys straight through.
            return unsafe { CallNextHookEx(None, code, wparam, lparam) };
        }
        let vk = key.vkCode as u16;
        let is_win = vk == VK_LWIN.0 || vk == VK_RWIN.0;
        let mut tracker = TRACKER.get();

        // Fast path: regular typing does 0 `GetAsyncKeyState` calls when neither Win nor a tracked
        // key is involved.
        let relevant = is_win
            || tracker.is_win_held()
            || vk == VK_ESCAPE.0
            || vk == VK_LAUNCH_APP2
            || ([VK_E.0, VK_TAB.0, VK_OEM_PERIOD.0, KEY_V].contains(&vk) && tracker.has_swallowed());

        if relevant {
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let ours = [VK_E.0, VK_ESCAPE.0, VK_TAB.0, VK_OEM_PERIOD.0, KEY_V, VK_LAUNCH_APP2].contains(&vk);
            let need_mods = down && (is_win || ours);
            let stroke = KeyStroke {
                vk,
                down,
                was_down: is_win && (is_down(VK_LWIN) || is_down(VK_RWIN)),
                ctrl: need_mods && is_down(VK_CONTROL),
                shift: need_mods && is_down(VK_SHIFT),
                alt: need_mods && is_down(VK_MENU),
                ours: false,
            };
            let config = ShortcutConfig::from_bits(CONFIG_BITS.load(Ordering::Acquire));
            let decision = tracker.handle(stroke, config);
            TRACKER.set(tracker);

            let target = TARGET.load(Ordering::Acquire);
            match decision {
                ShortcutDecision::Pass => {}
                ShortcutDecision::Swallow => return LRESULT(1),
                ShortcutDecision::TriggerLauncherMasked => {
                    if target != 0 && release_masked(key) {
                        post_to_dock(target, WM_APP_LAUNCHER_KEY);
                        return LRESULT(1);
                    }
                }
                ShortcutDecision::MaskWinReleaseOnly => {
                    if release_masked(key) {
                        return LRESULT(1);
                    }
                }
                ShortcutDecision::TriggerFinder => {
                    post_to_dock(target, WM_APP_FINDER_KEY);
                    return LRESULT(1);
                }
                ShortcutDecision::TriggerActivity => {
                    post_to_dock(target, WM_APP_ACTIVITY_KEY);
                    return LRESULT(1);
                }
                ShortcutDecision::TriggerMission => {
                    post_to_dock(target, WM_APP_MISSION_KEY);
                    return LRESULT(1);
                }
                ShortcutDecision::TriggerEmoji => {
                    post_to_dock(target, WM_APP_EMOJI_KEY);
                    return LRESULT(1);
                }
                ShortcutDecision::TriggerClipboard => {
                    post_to_dock(target, WM_APP_CLIPBOARD_KEY);
                    return LRESULT(1);
                }
                ShortcutDecision::TriggerCalculator => {
                    post_to_dock(target, WM_APP_CALCULATOR_KEY);
                    return LRESULT(1);
                }
            }
        }
    }
    // SAFETY: Hands the key to the next hook.
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

struct Hook(HHOOK);

impl Hook {
    fn install() -> Option<Self> {
        // SAFETY: Installed on a thread that pumps messages, and uninstalled in `Drop`.
        unsafe {
            let module = GetModuleHandleW(None).ok()?;
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keyboard_hook_proc),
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
        // SAFETY: Balances `SetWindowsHookExW`.
        let _ = unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// Manages Mako's unified low-level keyboard hook for enabled system shortcuts.
///
/// While alive, posts [`WM_APP_LAUNCHER_KEY`], [`WM_APP_FINDER_KEY`], and/or
/// [`WM_APP_ACTIVITY_KEY`] to the Dock window according to [`ShortcutConfig`].
pub struct SystemShortcuts {
    thread_id: u32,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl SystemShortcuts {
    /// Starts the hook thread if at least one shortcut in `config` is enabled.
    pub fn start(dock: HWND, config: ShortcutConfig) -> Option<Self> {
        if !config.any_enabled() {
            return None;
        }
        let (tx, rx) = mpsc::channel();
        TARGET.store(dock.0 as isize, Ordering::Release);
        CONFIG_BITS.store(config.to_bits(), Ordering::Release);
        let thread = std::thread::Builder::new()
            .name("mako-system-shortcuts".into())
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

    /// Updates which shortcuts are active live without restarting the hook thread.
    pub fn set_config(&self, config: ShortcutConfig) {
        CONFIG_BITS.store(config.to_bits(), Ordering::Release);
    }

    /// Applies `config` to an optional running service: starts it when needed, updates live when
    /// already running, or tears it down cleanly when every shortcut is disabled.
    pub fn sync(slot: &mut Option<Self>, dock: HWND, config: ShortcutConfig) {
        if !config.any_enabled() {
            *slot = None;
        } else if let Some(running) = slot.as_ref() {
            running.set_config(config);
        } else {
            *slot = Self::start(dock, config);
        }
    }
}

impl Drop for SystemShortcuts {
    fn drop(&mut self) {
        TARGET.store(0, Ordering::Release);
        CONFIG_BITS.store(0, Ordering::Release);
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
        if msg.message == WM_TIMER && !TRACKER.get().is_win_held() {
            // Install the replacement first so no key passes unobserved in between.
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
    const RWIN: u16 = VK_RWIN.0;
    const KEY_E: u16 = VK_E.0;
    const KEY_ESC: u16 = VK_ESCAPE.0;
    const KEY_L: u16 = 0x4C;
    const KEY_W: u16 = 0x57;

    const ALL: ShortcutConfig = ShortcutConfig {
        launcher_win_tap: true,
        finder_win_e: true,
        activity_ctrl_shift_esc: true,
        mission_win_tab: true,
        emoji_win_dot: true,
        clipboard_win_v: true,
        calculator_key: true,
    };
    const KEY_TAB: u16 = VK_TAB.0;
    const KEY_DOT: u16 = VK_OEM_PERIOD.0;

    fn press(vk: u16) -> KeyStroke {
        KeyStroke {
            vk,
            down: true,
            was_down: false,
            ctrl: false,
            shift: false,
            alt: false,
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

    fn follow(keys: &[KeyStroke], config: ShortcutConfig) -> Vec<ShortcutDecision> {
        let mut tracker = ShortcutTracker::default();
        keys.iter().map(|&key| tracker.handle(key, config)).collect()
    }

    #[test]
    fn config_bits_round_trip_every_combination() {
        for bits in 0..1u8 << 7 {
            let cfg = ShortcutConfig::from_bits(bits);
            assert_eq!(cfg.to_bits(), bits);
            assert_eq!(cfg.any_enabled(), bits != 0);
        }
        assert_eq!(ALL.to_bits(), (1 << 7) - 1);
    }

    #[test]
    fn calculator_key_triggers_only_when_enabled_and_unmodified() {
        use ShortcutDecision::*;
        assert_eq!(
            follow(&[press(VK_LAUNCH_APP2), repeat(VK_LAUNCH_APP2), release(VK_LAUNCH_APP2)], ALL),
            [TriggerCalculator, Swallow, Swallow]
        );
        let off = ShortcutConfig { calculator_key: false, ..ALL };
        assert_eq!(follow(&[press(VK_LAUNCH_APP2), release(VK_LAUNCH_APP2)], off), [Pass, Pass]);
        let shifted = KeyStroke { shift: true, ..press(VK_LAUNCH_APP2) };
        assert_eq!(follow(&[shifted, release(VK_LAUNCH_APP2)], ALL), [Pass, Pass]);
        assert_eq!(
            follow(&[press(WIN), press(VK_LAUNCH_APP2), release(VK_LAUNCH_APP2), release(WIN)], ALL),
            [Pass, Pass, Pass, Pass]
        );
    }

    #[test]
    fn lone_win_tap_triggers_launcher_only_when_enabled() {
        use ShortcutDecision::*;
        assert_eq!(
            follow(&[press(WIN), release(WIN)], ALL),
            [Pass, TriggerLauncherMasked]
        );
        assert_eq!(
            follow(&[press(WIN), repeat(WIN), repeat(WIN), release(WIN)], ALL),
            [Pass, Pass, Pass, TriggerLauncherMasked]
        );
        assert_eq!(
            follow(&[press(RWIN), release(RWIN)], ALL),
            [Pass, TriggerLauncherMasked]
        );

        let finder_only = ShortcutConfig {
            finder_win_e: true,
            ..ShortcutConfig::default()
        };
        assert_eq!(
            follow(&[press(WIN), release(WIN)], finder_only),
            [Pass, Pass]
        );
    }

    #[test]
    fn win_tab_opens_mission_control_only_when_asked_for() {
        use ShortcutDecision::*;
        let keys = [press(WIN), press(KEY_TAB), repeat(KEY_TAB), release(KEY_TAB), release(WIN)];
        assert_eq!(
            follow(&keys, ALL),
            [Pass, TriggerMission, Swallow, Swallow, MaskWinReleaseOnly]
        );
        // Off (the default): Windows' Task View, untouched; and Tab alone is only Tab.
        let off = ShortcutConfig { mission_win_tab: false, ..ALL };
        assert_eq!(
            follow(&[press(WIN), press(KEY_TAB), release(KEY_TAB), release(WIN)], off),
            [Pass, Pass, Pass, Pass]
        );
        assert_eq!(follow(&[press(KEY_TAB), release(KEY_TAB)], ALL), [Pass, Pass]);
        // With Shift (Win+Shift+Tab) it stays Windows'.
        let shifted = KeyStroke { shift: true, ..press(KEY_TAB) };
        assert_eq!(follow(&[press(WIN), shifted], ALL), [Pass, Pass]);
    }

    #[test]
    fn win_v_opens_the_clipboard_and_leaves_the_letter_alone_otherwise() {
        use ShortcutDecision::*;
        let keys = [press(WIN), press(KEY_V), repeat(KEY_V), release(KEY_V), release(WIN)];
        assert_eq!(
            follow(&keys, ALL),
            [Pass, TriggerClipboard, Swallow, Swallow, MaskWinReleaseOnly]
        );
        // Windows' own when it is off, with nothing of it held back.
        let off = ShortcutConfig { clipboard_win_v: false, ..ALL };
        assert_eq!(follow(&[press(WIN), press(KEY_V), release(KEY_V), release(WIN)], off), [Pass; 4]);
        // Typing, pasting, and Windows' sound output (`Ctrl+Win+V`).
        assert_eq!(follow(&[press(KEY_V), release(KEY_V)], ALL), [Pass; 2]);
        let ctrl = KeyStroke { ctrl: true, ..press(KEY_V) };
        assert_eq!(follow(&[ctrl, release(KEY_V)], ALL), [Pass; 2]);
        assert_eq!(follow(&[press(WIN), ctrl, release(KEY_V), release(WIN)], ALL), [Pass; 4]);
    }

    #[test]
    fn win_dot_opens_the_emojis_and_leaves_the_dot_alone_otherwise() {
        use ShortcutDecision::*;
        let keys = [press(WIN), press(KEY_DOT), repeat(KEY_DOT), release(KEY_DOT), release(WIN)];
        assert_eq!(follow(&keys, ALL), [Pass, TriggerEmoji, Swallow, Swallow, MaskWinReleaseOnly]);
        // Off: Windows' own panel; a dot by itself is a dot; with Shift it is another shortcut.
        let off = ShortcutConfig { emoji_win_dot: false, ..ALL };
        assert_eq!(follow(&[press(WIN), press(KEY_DOT), release(KEY_DOT), release(WIN)], off), [Pass; 4]);
        assert_eq!(follow(&[press(KEY_DOT), release(KEY_DOT)], ALL), [Pass; 2]);
        let shifted = KeyStroke { shift: true, ..press(KEY_DOT) };
        assert_eq!(follow(&[press(WIN), shifted, release(KEY_DOT), release(WIN)], ALL), [Pass; 4]);
    }

    #[test]
    fn win_e_triggers_finder_swallows_repeats_and_masks_win_release() {
        use ShortcutDecision::*;
        let keys = [press(WIN), press(KEY_E), repeat(KEY_E), release(KEY_E), release(WIN)];
        assert_eq!(
            follow(&keys, ALL),
            [Pass, TriggerFinder, Swallow, Swallow, MaskWinReleaseOnly]
        );

        // Works even when Launcher Win-tap is disabled.
        let finder_only = ShortcutConfig {
            finder_win_e: true,
            ..ShortcutConfig::default()
        };
        assert_eq!(
            follow(&[press(WIN), press(KEY_E), release(KEY_E), release(WIN)], finder_only),
            [Pass, TriggerFinder, Swallow, MaskWinReleaseOnly]
        );

        // Releasing Win before releasing E still masks Win and swallows the trailing E up.
        assert_eq!(
            follow(&[press(WIN), press(KEY_E), release(WIN), release(KEY_E)], ALL),
            [Pass, TriggerFinder, MaskWinReleaseOnly, Swallow]
        );

        // Pressing E twice while holding Win fires Finder twice and masks Win once on release.
        assert_eq!(
            follow(
                &[
                    press(WIN),
                    press(KEY_E),
                    release(KEY_E),
                    press(KEY_E),
                    release(KEY_E),
                    release(WIN),
                ],
                ALL
            ),
            [Pass, TriggerFinder, Swallow, TriggerFinder, Swallow, MaskWinReleaseOnly]
        );
    }

    #[test]
    fn win_e_passes_through_when_disabled_or_with_extra_modifiers() {
        use ShortcutDecision::*;
        let launcher_only = ShortcutConfig {
            launcher_win_tap: true,
            ..ShortcutConfig::default()
        };
        assert_eq!(
            follow(&[press(WIN), press(KEY_E), release(KEY_E), release(WIN)], launcher_only),
            [Pass, Pass, Pass, Pass]
        );

        let shift_e = KeyStroke {
            shift: true,
            ..press(KEY_E)
        };
        assert_eq!(
            follow(&[press(WIN), shift_e, release(KEY_E), release(WIN)], ALL),
            [Pass, Pass, Pass, Pass]
        );
    }

    #[test]
    fn ctrl_shift_esc_triggers_activity_and_ignores_other_escape_combos() {
        use ShortcutDecision::*;
        let esc_cs = KeyStroke {
            ctrl: true,
            shift: true,
            ..press(KEY_ESC)
        };
        assert_eq!(
            follow(&[esc_cs, esc_cs, release(KEY_ESC)], ALL),
            [TriggerActivity, Swallow, Swallow]
        );

        // Plain Esc, Ctrl+Esc (Windows Start), Ctrl+Alt+Esc, Win+Ctrl+Shift+Esc all pass through.
        let ctrl_esc = KeyStroke {
            ctrl: true,
            ..press(KEY_ESC)
        };
        let ctrl_shift_alt_esc = KeyStroke {
            ctrl: true,
            shift: true,
            alt: true,
            ..press(KEY_ESC)
        };
        assert_eq!(follow(&[press(KEY_ESC), release(KEY_ESC)], ALL), [Pass, Pass]);
        assert_eq!(follow(&[ctrl_esc, release(KEY_ESC)], ALL), [Pass, Pass]);
        assert_eq!(
            follow(&[ctrl_shift_alt_esc, release(KEY_ESC)], ALL),
            [Pass, Pass]
        );
        assert_eq!(
            follow(&[press(WIN), esc_cs, release(KEY_ESC), release(WIN)], ALL),
            [Pass, Pass, Pass, Pass]
        );

        let without_activity = ShortcutConfig {
            launcher_win_tap: true,
            finder_win_e: true,
            activity_ctrl_shift_esc: false,
            mission_win_tab: false,
            emoji_win_dot: false,
            clipboard_win_v: false,
            calculator_key: false,
        };
        assert_eq!(
            follow(&[esc_cs, release(KEY_ESC)], without_activity),
            [Pass, Pass]
        );
    }

    #[test]
    fn other_win_shortcuts_games_synthetic_keys_and_lost_releases_stay_safe() {
        use ShortcutDecision::*;
        // Win+L loses both releases to lock screen; next Win tap still works.
        assert_eq!(
            follow(&[press(WIN), press(KEY_L), press(WIN), release(WIN)], ALL),
            [Pass, Pass, Pass, TriggerLauncherMasked]
        );

        // Walking in a game: releasing W while Win is held does not spoil a lone Win tap.
        assert_eq!(
            follow(&[press(KEY_W), press(WIN), release(KEY_W), release(WIN)], ALL),
            [Pass, Pass, Pass, TriggerLauncherMasked]
        );

        // Both Windows keys held together are not a lone tap.
        let right_too = KeyStroke {
            was_down: true,
            ..press(RWIN)
        };
        assert_eq!(
            follow(&[press(WIN), right_too, release(RWIN), release(WIN)], ALL),
            [Pass, Pass, Pass, Pass]
        );

        // Synthetic keys injected by this hook never alter state.
        let mut tracker = ShortcutTracker::default();
        assert_eq!(tracker.handle(press(WIN), ALL), Pass);
        assert_eq!(tracker.handle(release(WIN), ALL), TriggerLauncherMasked);
        for k in [press(MASK_VK), release(MASK_VK), release(WIN)] {
            assert_eq!(tracker.handle(KeyStroke { ours: true, ..k }, ALL), Pass);
        }
        assert!(!tracker.is_win_held());

        // Lost key-up for E or Esc self-heals on next regular press.
        let mut tracker = ShortcutTracker::default();
        assert_eq!(tracker.handle(press(WIN), ALL), Pass);
        assert_eq!(tracker.handle(press(KEY_E), ALL), TriggerFinder);
        assert_eq!(tracker.handle(release(WIN), ALL), MaskWinReleaseOnly);
        // Suppose E up was lost; typing normal 'e' passes through cleanly.
        assert_eq!(tracker.handle(press(KEY_E), ALL), Pass);

        let esc_cs = KeyStroke {
            ctrl: true,
            shift: true,
            ..press(KEY_ESC)
        };
        assert_eq!(tracker.handle(esc_cs, ALL), TriggerActivity);
        // Suppose Esc up was lost; pressing normal Esc passes through cleanly.
        assert_eq!(tracker.handle(press(KEY_ESC), ALL), Pass);
    }
}

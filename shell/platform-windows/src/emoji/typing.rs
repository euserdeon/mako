//! Types text into the app in front, as a keyboard with those keys would.

use std::mem::size_of;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN,
    VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

/// Held for longer than this, a key is on something else than the picker.
const LONGEST_PRESS: Duration = Duration::from_millis(1200);
/// How long the app may take to be in front again.
const LONGEST_RETURN: Duration = Duration::from_millis(600);
const STEP: Duration = Duration::from_millis(4);

/// Waits for the keys that picked an emoji to be let go. Enter still down would repeat in the app,
/// and send a message that is not done; Shift or Ctrl would make a shortcut of what is typed.
pub(crate) fn keys_let_go() {
    const KEYS: [VIRTUAL_KEY; 7] = [
        VK_RETURN, VK_SPACE, VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN,
    ];
    // SAFETY: Read-only key state query.
    let down =
        |key: &VIRTUAL_KEY| (unsafe { GetAsyncKeyState(i32::from(key.0)) } as u16 & 0x8000) != 0;
    until(LONGEST_PRESS, || !KEYS.iter().any(down));
}

/// Waits for `app` to be in front again. `false` when it does not come.
pub(crate) fn in_front_again(app: HWND) -> bool {
    // SAFETY: Read-only query.
    until(LONGEST_RETURN, || unsafe { GetForegroundWindow() } == app)
}

/// Types `text` once `app` is in front. `false`, with nothing typed, when it is not: the text is
/// never for another window.
pub(crate) fn type_into(app: HWND, text: &str) -> bool {
    send_to(app, &strokes(text))
}

/// Pastes what is on the clipboard once `app` is in front, as [`type_into`] types.
pub(crate) fn paste_into(app: HWND) -> bool {
    send_to(app, &paste_strokes())
}

fn send_to(app: HWND, keys: &[INPUT]) -> bool {
    if !in_front_again(app) {
        return false;
    }
    // The window is in front before what had the keyboard in it has it again.
    std::thread::sleep(Duration::from_millis(30));
    // SAFETY: A contiguous `INPUT` slice of the given element size.
    let sent = unsafe { SendInput(keys, size_of::<INPUT>() as i32) };
    sent as usize == keys.len()
}

fn until(longest: Duration, done: impl Fn() -> bool) -> bool {
    let began = Instant::now();
    loop {
        if done() {
            return true;
        }
        if began.elapsed() >= longest {
            return false;
        }
        std::thread::sleep(STEP);
    }
}

/// Ctrl+V, by the keys' places on the keyboard too: a remote desktop or a game reads those.
fn paste_strokes() -> [INPUT; 4] {
    const KEY_V: VIRTUAL_KEY = VIRTUAL_KEY(0x56);
    [(VK_CONTROL, false), (KEY_V, false), (KEY_V, true), (VK_CONTROL, true)].map(|(key, up)| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                // SAFETY: Looks a key up in the keyboard's layout.
                wScan: unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC) } as u16,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    })
}

/// Each half of a character is a key of its own, down and up: Windows puts them together.
fn strokes(text: &str) -> Vec<INPUT> {
    let key = |unit: u16, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    text.encode_utf16()
        .flat_map(|unit| {
            [
                key(unit, KEYEVENTF_UNICODE),
                key(unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasting_lets_every_key_go_again() {
        // SAFETY: All of them were made as keyboard inputs.
        let keys = paste_strokes().map(|key| unsafe {
            let key = key.Anonymous.ki;
            (key.wVk.0, key.dwFlags.contains(KEYEVENTF_KEYUP))
        });
        let ctrl = VK_CONTROL.0;
        assert_eq!(keys, [(ctrl, false), (0x56, false), (0x56, true), (ctrl, true)]);
    }

    #[test]
    fn every_half_goes_down_and_up_in_order() {
        let text = "👍🏿a";
        let keys = strokes(text);
        // SAFETY: All of them were made as keyboard inputs above.
        let sent: Vec<(u16, bool)> = keys
            .iter()
            .map(|key| unsafe {
                (
                    key.Anonymous.ki.wScan,
                    key.Anonymous.ki.dwFlags.contains(KEYEVENTF_KEYUP),
                )
            })
            .collect();
        let expected: Vec<(u16, bool)> = text
            .encode_utf16()
            .flat_map(|unit| [(unit, false), (unit, true)])
            .collect();
        assert_eq!(sent, expected);
        assert_eq!(sent.len(), 10);
    }
}

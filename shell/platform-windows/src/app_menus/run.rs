//! Runs a row of an app's menu on the app.

use std::time::Duration;

use shell_core::WindowId;
use shell_core::app_menus::{AppCommand, Key, KeyCombo};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC_EX, MapVirtualKeyW, SendInput, VIRTUAL_KEY, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_F1, VK_HOME, VK_LEFT, VK_MENU, VK_NEXT, VK_OEM_5,
    VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PLUS, VK_PRIOR, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_COMMAND, WM_MENUCOMMAND};

use super::{hwnd, office};
use crate::emoji::{in_front_again, keys_let_go};
use crate::system_status::focus_window_id;

/// Runs `command` on `window`, which comes to the front: what it does is seen there.
///
/// On a thread of its own, as it waits for the window to be in front and for the keys that chose
/// the row to be let go, which would make another shortcut of what is sent.
pub(crate) fn run(window: WindowId, command: AppCommand) {
    focus_window_id(window);
    let _ = std::thread::Builder::new().name("mako-app-command".into()).spawn(move || {
        let app = hwnd(window);
        keys_let_go();
        let front = in_front_again(app);
        match command {
            // Only for the app in front: keys go to whatever that is.
            AppCommand::Keys(keys) if front => send_keys(keys),
            AppCommand::Keys(_) => {}
            // Office does it wherever it is.
            AppCommand::Office(name) => office::run(app, name),
            AppCommand::Command(id) => {
                // Of the number, a window gets the lower half; the upper would say it came of a key.
                let _ = post(window, WM_COMMAND, (id & 0xffff) as usize, 0);
            }
            AppCommand::Place { menu, at } => {
                let _ = post(window, WM_MENUCOMMAND, at as usize, menu);
            }
        }
    });
}

fn post(window: WindowId, message: u32, wparam: usize, lparam: isize) -> windows::core::Result<()> {
    // SAFETY: The message its own menu would send, with plain numbers in it. A window that is gone
    // just fails.
    unsafe { PostMessageW(Some(hwnd(window)), message, WPARAM(wparam), LPARAM(lparam)) }
}

/// The key of the keyboard that `key` is. A sign is where its country's keyboard has it.
pub(crate) const fn key_of(key: Key) -> Option<VIRTUAL_KEY> {
    Some(match key {
        Key::Types(letter @ ('A'..='Z' | '0'..='9')) => VIRTUAL_KEY(letter as u16),
        Key::Types('+') => VK_OEM_PLUS,
        Key::Types('-') => VK_OEM_MINUS,
        Key::Types(',') => VK_OEM_COMMA,
        // Not a sign's own key: where Sonari looks for it.
        Key::Types('\\') => VK_OEM_5,
        Key::Types(_) => return None,
        Key::F(number) => VIRTUAL_KEY(VK_F1.0 + number as u16 - 1),
        Key::Up => VK_UP,
        Key::Down => VK_DOWN,
        Key::Left => VK_LEFT,
        Key::Right => VK_RIGHT,
        Key::Home => VK_HOME,
        Key::PageUp => VK_PRIOR,
        Key::PageDown => VK_NEXT,
        Key::Delete => VK_DELETE,
        Key::Escape => VK_ESCAPE,
        Key::Tab => VK_TAB,
    })
}

fn send_keys(keys: KeyCombo) {
    let Some(key) = key_of(keys.key) else { return };
    let held = [(keys.ctrl, VK_CONTROL), (keys.shift, VK_SHIFT), (keys.alt, VK_MENU)];
    let held = held.into_iter().filter_map(|(on, key)| on.then_some(key));
    let mut strokes: Vec<INPUT> = held.clone().map(|key| stroke(key, false)).collect();
    strokes.extend([stroke(key, false), stroke(key, true)]);
    strokes.extend(held.rev().map(|key| stroke(key, true)));
    // The window is in front before what had the keyboard in it has it again.
    std::thread::sleep(Duration::from_millis(30));
    // SAFETY: A contiguous `INPUT` slice of the given element size.
    unsafe { SendInput(&strokes, size_of::<INPUT>() as i32) };
}

/// A key as a keyboard sends it, with its place too: some apps go by that.
fn stroke(key: VIRTUAL_KEY, up: bool) -> INPUT {
    // SAFETY: A plain table of the keyboard's layout.
    let place = unsafe { MapVirtualKeyW(u32::from(key.0), MAPVK_VK_TO_VSC_EX) };
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if place & 0xff00 != 0 {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: (place & 0xff) as u16,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use shell_core::Language;
    use shell_core::app_menus::AppMenuRow;
    use shell_core::app_menus::listed::ListedApp;

    use super::super::testing::is_makos;
    use super::*;

    /// Every keyboard has the keys of every row, and none is one Mako keeps for itself.
    #[test]
    fn every_listed_shortcut_reaches_the_app() {
        for app in ListedApp::ALL {
            for menu in app.menus() {
                for row in menu.rows(Language::EnUs, |_| None) {
                    let AppMenuRow::Item { label, run: AppCommand::Keys(keys), .. } = row else {
                        continue;
                    };
                    assert!(key_of(keys.key).is_some(), "{app:?}: {label}");
                    assert!(!is_makos(keys), "{app:?}: {label} is on keys of Mako's");
                }
            }
        }
    }
}

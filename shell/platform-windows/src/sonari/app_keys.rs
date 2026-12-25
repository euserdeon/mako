//! The keys that call an app from anywhere in Windows, while Sonari runs. What a key asks for goes
//! the way of what another launch does (`desk`).

use std::cell::RefCell;

use shell_core::sonari::web_apps::CallKeys;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_HOTKEY, WNDCLASSW};
use windows::core::{PCWSTR, w};

use super::app_identity::APP_ARG;

const CLASS: PCWSTR = w!("MakoSonariKeys");

thread_local! {
    /// The app each held key calls.
    static CALLS: RefCell<Vec<(i32, String)>> = const { RefCell::new(Vec::new()) };
}

struct Held {
    n: i32,
    app: String,
    keys: CallKeys,
    /// Windows gave them: no other program had them.
    ours: bool,
}

/// The keys held now, until dropped.
#[derive(Default)]
pub(super) struct Keys {
    window: Option<HWND>,
    held: Vec<Held>,
    last: i32,
}

impl Keys {
    /// Holds the keys of `apps`, and no others.
    pub(super) fn hold(&mut self, apps: impl Iterator<Item = (String, CallKeys)>) {
        let wanted: Vec<_> = apps.filter(|(_, keys)| keys.is_fit()).collect();
        let (stay, go): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held).into_iter().partition(|held| held.ours && wanted.iter().any(|(app, keys)| *app == held.app && *keys == held.keys));
        go.iter().for_each(|held| self.let_go(held));
        self.held = stay;
        for (app, keys) in wanted {
            if self.held.iter().any(|held| held.app == app) {
                continue;
            }
            let Some(window) = self.window() else {
                return;
            };
            self.last += 1;
            // SAFETY: Asks for keys for this thread's own window, given back when they are let go.
            let ours = unsafe { RegisterHotKey(Some(window), self.last, modifiers(keys), u32::from(keys.key)) }.is_ok();
            self.held.push(Held { n: self.last, app, keys, ours });
        }
        CALLS.set(self.held.iter().map(|held| (held.n, held.app.clone())).collect());
    }

    /// Whether another program has the keys of `app`.
    pub(super) fn are_taken(&self, app: &str) -> bool {
        self.held.iter().any(|held| held.app == app && !held.ours)
    }

    fn let_go(&self, held: &Held) {
        if held.ours
            && let Some(window) = self.window
        {
            // SAFETY: Gives back what `hold` was given.
            let _ = unsafe { UnregisterHotKey(Some(window), held.n) };
        }
    }

    fn window(&mut self) -> Option<HWND> {
        if self.window.is_none() {
            // SAFETY: A window of this thread's that only gets messages, of a class with no resources.
            self.window = unsafe {
                let module = GetModuleHandleW(None).unwrap_or_default();
                let class = WNDCLASSW { lpfnWndProc: Some(keys_proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() };
                // Refused when it is known already.
                let _ = RegisterClassW(&class);
                CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, None, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(module.into()), None).ok()
            };
        }
        self.window
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.held.iter().for_each(|held| self.let_go(held));
        if let Some(window) = self.window.take() {
            // SAFETY: This thread's own window.
            let _ = unsafe { DestroyWindow(window) };
        }
    }
}

fn modifiers(keys: CallKeys) -> HOT_KEY_MODIFIERS {
    [(keys.ctrl, MOD_CONTROL), (keys.alt, MOD_ALT), (keys.shift, MOD_SHIFT)].into_iter().filter(|(held, _)| *held).fold(MOD_NOREPEAT, |all, (_, one)| all | one)
}

unsafe extern "system" fn keys_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_HOTKEY {
        let app = CALLS.with_borrow(|calls| calls.iter().find(|(n, _)| *n as usize == wparam.0).map(|(_, app)| app.clone()));
        if let Some(app) = app {
            // The loop comes round for this message, which was in its queue.
            super::desk::ask(vec![format!("{APP_ARG}{app}")]);
        }
        return LRESULT(0);
    }
    // SAFETY: What any window does.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

    #[test]
    fn a_held_key_asks_for_its_app() {
        let mut keys = Keys::default();
        // F24 with all three: nobody has it.
        let call = CallKeys { ctrl: true, alt: true, shift: true, key: 0x87 };
        keys.hold([("a1".to_string(), call)].into_iter());
        let first = keys.held[0].n;
        // SAFETY: This thread's own window.
        unsafe { SendMessageW(keys.window.unwrap(), WM_HOTKEY, Some(WPARAM(first as usize)), Some(LPARAM(0))) };
        assert_eq!(super::super::desk::arrived(), [["--app=a1".to_string()]]);
        keys.hold([("a1".to_string(), call)].into_iter());
        if !keys.are_taken("a1") {
            assert_eq!(keys.held[0].n, first, "it is held as it was");
        }
        keys.hold(std::iter::empty());
        assert!(keys.held.is_empty());
        assert!(CALLS.with_borrow(Vec::is_empty));
    }

    #[test]
    fn all_that_is_held_is_asked_of_windows() {
        let all = modifiers(CallKeys { ctrl: true, alt: true, shift: true, key: 0x41 });
        assert_eq!(all, MOD_NOREPEAT | MOD_CONTROL | MOD_ALT | MOD_SHIFT);
        assert_eq!(modifiers(CallKeys { ctrl: true, alt: false, shift: false, key: 0x41 }), MOD_NOREPEAT | MOD_CONTROL);
    }
}

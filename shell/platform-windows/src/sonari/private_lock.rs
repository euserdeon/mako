//! Private windows that lock: when Windows does, and once they were left alone for a while. A locked
//! one shows nothing of what it has, not even that there are tabs, until Windows says who is there.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::Credentials::{
    CRED_PACK_PROTECTED_CREDENTIALS, CREDUI_INFOW, CREDUIWIN_ENUMERATE_CURRENT_USER, CredUIPromptForWindowsCredentialsW,
    CredUnPackAuthenticationBufferW,
};
use windows::Win32::Security::{LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, LogonUserW};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::RemoteDesktop::{NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification};
use windows::Win32::System::WinRT::{IUserConsentVerifierInterop, RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use super::{Command, Damage, SonariApp, Surface, VK_N, VK_OEM_COMMA, is_own_page};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// How long a window is left before it locks, in milliseconds.
const LEFT_FOR: u32 = 10 * 60 * 1000;
const LEFT_TIMER: usize = 0x50_4C;

const WM_TIMER: u32 = 0x0113;
const WM_WTSSESSION_CHANGE: u32 = 0x02B1;
const WTS_SESSION_LOCK: usize = 7;

const NO_ANSWER: u8 = 0;
const IS_THERE: u8 = 1;
const IS_NOT: u8 = 2;

/// Whether a private window is locked, and whom Windows says is there.
#[derive(Default)]
pub(super) struct Lock {
    on: bool,
    /// Windows is asking.
    asking: bool,
    answer: Arc<AtomicU8>,
    hears: Option<Hears>,
}

impl Lock {
    pub(super) fn locked(&self) -> bool {
        self.on
    }
}

/// A window told when Windows locks, until this is let go.
struct Hears(HWND);

impl Hears {
    fn new(window: HWND) -> Option<Self> {
        // SAFETY: A window of this thread's.
        unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) }.is_ok().then_some(Self(window))
    }
}

impl Drop for Hears {
    fn drop(&mut self) {
        // SAFETY: What `new` asked for; a window that is gone already is told nothing.
        let _ = unsafe { WTSUnRegisterSessionNotification(self.0) };
    }
}

impl SonariApp {
    pub(super) fn is_locked(&self) -> bool {
        self.lock.on
    }

    /// Whether the window has no toolbar: the settings, and a locked one.
    pub(super) fn is_bare(&self) -> bool {
        self.is_settings() || self.lock.on
    }

    /// Has Windows tell the window when it locks.
    pub(super) fn hear_locks(&mut self, window: &MakoAppWindow) {
        self.lock.hears = if self.private { Hears::new(window.hwnd()) } else { None };
    }

    /// Whether there is anything in the window to lock.
    fn may_lock(&self) -> bool {
        self.private && self.settings().lock_private && self.tabs.all().iter().any(|tab| !is_own_page(&tab.url))
    }

    /// The window came to the front, or was left.
    pub(super) fn lock_left(&mut self, window: &MakoAppWindow, active: bool) {
        // SAFETY: A timer of this thread's window.
        unsafe {
            if !active && !self.lock.on && self.may_lock() {
                SetTimer(Some(window.hwnd()), LEFT_TIMER, LEFT_FOR, None);
            } else if self.private {
                let _ = KillTimer(Some(window.hwnd()), LEFT_TIMER);
            }
        }
    }

    /// Whether the message was this module's: Windows locked, or the window was left for long.
    pub(super) fn lock_message(&mut self, window: &mut MakoAppWindow, msg: u32, wparam: usize) -> bool {
        let ours = matches!((msg, wparam), (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) | (WM_TIMER, LEFT_TIMER));
        if ours {
            // SAFETY: As above.
            let _ = unsafe { KillTimer(Some(window.hwnd()), LEFT_TIMER) };
            self.lock_private(window);
        }
        ours
    }

    fn lock_private(&mut self, window: &mut MakoAppWindow) {
        if self.lock.on || !self.may_lock() {
            return;
        }
        if let Some(id) = self.full_screen {
            self.web.exit_full_screen(id);
        }
        self.end_naming(false);
        self.close_find(window, false);
        self.blur_address();
        self.put_away();
        (self.overview, self.pressed, self.drag, self.hovered) = (false, None, None, None);
        self.lock.on = true;
        self.relayout();
        self.show_active(window);
        if self.active {
            window.take_keyboard_focus();
        }
        self.paint(window);
    }

    /// Asks Windows who is there; the answer comes with a wake.
    pub(super) fn ask_to_unlock(&mut self, window: &MakoAppWindow) {
        if !self.lock.on || std::mem::replace(&mut self.lock.asking, true) {
            return;
        }
        let t = self.strings();
        let (title, says) = (t.private_browsing.to_string(), t.lock_asks.to_string());
        let (answer, wake, over) = (self.lock.answer.clone(), window.wake_handle(), window.hwnd().0 as isize);
        std::thread::spawn(move || {
            let there = who_is_there(HWND(over as *mut _), &title, &says);
            answer.store(if there { IS_THERE } else { IS_NOT }, Ordering::Release);
            wake.wake();
        });
    }

    /// Windows may have answered.
    pub(super) fn lock_answered(&mut self, window: &mut MakoAppWindow) {
        if !self.lock.asking {
            return;
        }
        match self.lock.answer.swap(NO_ANSWER, Ordering::AcqRel) {
            NO_ANSWER => {}
            answer => {
                self.lock.asking = false;
                if answer == IS_THERE {
                    self.lock.on = false;
                    self.relayout();
                    self.show_active(window);
                    self.focus_page(window);
                }
            }
        }
    }

    /// A key in a locked window: it unlocks it, or opens another window.
    pub(super) fn locked_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) {
        match key {
            vk::ENTER | vk::SPACE if !mods.ctrl && !mods.alt => self.ask_to_unlock(window),
            VK_N if mods.ctrl => self.run(window, if mods.shift { Command::NewPrivateWindow } else { Command::NewWindow }),
            VK_OEM_COMMA if mods.ctrl => self.run(window, Command::Settings),
            _ => {}
        }
    }

    /// The pointer is over the button that unlocks.
    pub(super) fn over_unlock(&self, x: f32, y: f32) -> bool {
        self.lock.on && self.surface() == Surface::Private && self.surfaces.private.as_ref().is_some_and(|geom| geom.unlock.is_some_and(|r| r.contains(x, y)))
    }

    /// A press in a locked window: only the button, and what every window has.
    pub(super) fn locked_press(&mut self, window: &MakoAppWindow, x: f32, y: f32) {
        if self.over_unlock(x, y) {
            self.ask_to_unlock(window);
            self.damage.mark(Damage::Full);
        }
    }
}

/// Whether the person there is the one of this Windows account: with Windows Hello, or its password
/// where there is none. It waits for them, on a thread of its own.
fn who_is_there(over: HWND, title: &str, says: &str) -> bool {
    // SAFETY: This thread's own apartment, for as long as it lasts.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    by_hello(over, says).unwrap_or_else(|| by_password(over, title, says))
}

/// What Windows Hello says; none when it is not set up here.
fn by_hello(over: HWND, says: &str) -> Option<bool> {
    let asks = windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>().ok()?;
    // SAFETY: A window of this process, which Windows asks over.
    let asked = unsafe { asks.RequestVerificationForWindowAsync::<windows_future::IAsyncOperation<UserConsentVerificationResult>>(over, &HSTRING::from(says)) };
    match asked.and_then(|asked| asked.join()).ok()? {
        UserConsentVerificationResult::Verified => Some(true),
        UserConsentVerificationResult::DeviceNotPresent
        | UserConsentVerificationResult::NotConfiguredForUser
        | UserConsentVerificationResult::DisabledByPolicy => None,
        _ => Some(false),
    }
}

/// Windows' own question for the account's password. Sonari hands what it answers back to Windows,
/// to say whether it is right, and wipes it.
fn by_password(over: HWND, title: &str, says: &str) -> bool {
    const TRIES: usize = 3;
    const WRONG: u32 = 1326;
    let (title, says) = (HSTRING::from(title), HSTRING::from(says));
    let mut error = 0;
    for _ in 0..TRIES {
        let info = CREDUI_INFOW {
            cbSize: size_of::<CREDUI_INFOW>() as u32,
            hwndParent: over,
            pszMessageText: PCWSTR(says.as_ptr()),
            pszCaptionText: PCWSTR(title.as_ptr()),
            ..Default::default()
        };
        let (mut package, mut packed, mut size) = (0u32, std::ptr::null_mut(), 0u32);
        // SAFETY: Every pointer is to a local that outlives the call; the answer is Windows' to give.
        let asked = unsafe {
            CredUIPromptForWindowsCredentialsW(Some(&info), error, &mut package, None, 0, &mut packed, &mut size, None, CREDUIWIN_ENUMERATE_CURRENT_USER)
        };
        if asked != 0 || packed.is_null() {
            return false;
        }
        let right = is_right(packed.cast(), size);
        // SAFETY: The answer, of `size` bytes, is ours: wiped, then given back.
        unsafe {
            for n in 0..size as usize {
                packed.cast::<u8>().add(n).write_volatile(0);
            }
            CoTaskMemFree(Some(packed.cast_const()));
        }
        if right {
            return true;
        }
        error = WRONG;
    }
    false
}

/// Whether Windows takes the account and password packed in `packed`.
fn is_right(packed: *const std::ffi::c_void, size: u32) -> bool {
    /// More than Windows takes in any of them.
    const MOST: usize = 516;
    const NO_PASSWORD: u32 = 0x8007_052F;
    let (mut user, mut domain, mut password) = ([0u16; MOST], [0u16; MOST], [0u16; MOST]);
    let (mut users, mut domains, mut passwords) = (MOST as u32, MOST as u32, MOST as u32);
    // SAFETY: Buffers of this function's with their sizes, and what Windows packed.
    let right = unsafe {
        CredUnPackAuthenticationBufferW(
            CRED_PACK_PROTECTED_CREDENTIALS,
            packed,
            size,
            Some(PWSTR(user.as_mut_ptr())),
            &mut users,
            Some(PWSTR(domain.as_mut_ptr())),
            Some(&mut domains),
            Some(PWSTR(password.as_mut_ptr())),
            &mut passwords,
        )
        .is_ok()
            && {
                let mut token = HANDLE::default();
                let logged = LogonUserW(PCWSTR(user.as_ptr()), PCWSTR(domain.as_ptr()), PCWSTR(password.as_ptr()), LOGON32_LOGON_NETWORK, LOGON32_PROVIDER_DEFAULT, &mut token);
                let _ = CloseHandle(token);
                // An account with no password is let in only at the machine itself, and says so.
                logged.as_ref().is_ok_and(|()| true) || password[0] == 0 && logged.is_err_and(|e| e.code().0 as u32 == NO_PASSWORD)
            }
    };
    for unit in &mut password {
        // SAFETY: This function's own buffer.
        unsafe { std::ptr::from_mut(unit).write_volatile(0) };
    }
    right
}

//! One Sonari for all its windows.
//!
//! A launch (from the Dock, from a link in another program) that finds a Sonari running hands it
//! what it was asked to open and ends: every window lives in the first one, so that a tab can go
//! from one to another with its page alive. The first keeps a window nobody sees, by which it is
//! found. Two Sonaris that keep their things in different folders do not know of each other.

use std::cell::RefCell;
use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE,
    PostMessageW, RegisterClassW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COPYDATA, WM_NULL, WNDCLASSW,
};
use windows::core::{HSTRING, PCWSTR, w};

const CLASS: PCWSTR = w!("MakoSonariDesk");
/// Marks what is handed over as a launch's arguments.
const ARGUMENTS: usize = 0x4D53_4152;
/// How long a running Sonari has to answer before this launch goes on by itself.
const PATIENCE_MS: u32 = 5_000;
/// The most that is taken in from another launch.
const MOST_BYTES: u32 = 1 << 20;

thread_local! {
    /// What other launches asked for, until the loop comes round.
    static ARRIVED: RefCell<Vec<Vec<String>>> = const { RefCell::new(Vec::new()) };
}

/// Where other launches find this Sonari, until dropped.
pub(super) struct Desk(HWND);

impl Desk {
    /// The Sonari of the folders in `name`: `None` once a running one took `args`.
    pub(super) fn take(name: &str, args: &[String]) -> Option<Self> {
        // Two launches at once: one at a time looks for the other, or both would be the first.
        let turn = Turn::wait(name);
        if hand_over(name, args) {
            return None;
        }
        let desk = Self::open(name);
        drop(turn);
        Some(desk)
    }

    /// Opened again after one was closed while something still arrived.
    pub(super) fn open(name: &str) -> Self {
        // SAFETY: A window of this thread's that only gets messages, of a class with no resources.
        unsafe {
            let module = GetModuleHandleW(None).unwrap_or_default();
            let class = WNDCLASSW { lpfnWndProc: Some(desk_proc), hInstance: module.into(), lpszClassName: CLASS, ..Default::default() };
            // Refused when it is known already.
            let _ = RegisterClassW(&class);
            let title = HSTRING::from(name);
            let made = CreateWindowExW(WINDOW_EX_STYLE(0), CLASS, &title, WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(module.into()), None);
            Self(made.unwrap_or_default())
        }
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: This thread's own window.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }
}

/// What other launches asked for since the last time, each with its own arguments.
pub(super) fn arrived() -> Vec<Vec<String>> {
    ARRIVED.with_borrow_mut(std::mem::take)
}

/// Asks for what a launch with `args` would.
pub(super) fn ask(args: Vec<String>) {
    ARRIVED.with_borrow_mut(|arrived| arrived.push(args));
}

/// This launch's turn to look for a running Sonari, or to become it.
struct Turn(windows::Win32::Foundation::HANDLE);

impl Turn {
    fn wait(name: &str) -> Option<Self> {
        let name = HSTRING::from(turn_name(name));
        // SAFETY: A named lock of this session's, held until dropped and let go by Windows if this
        // launch ends first.
        unsafe {
            let lock = CreateMutexW(None, false, &name).ok()?;
            let _ = WaitForSingleObject(lock, PATIENCE_MS * 2);
            Some(Self(lock))
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: The lock `wait` made, let go and closed once.
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

/// The lock's name: folders have what a kernel object's name may not.
fn turn_name(name: &str) -> String {
    // FNV-1a.
    let hash = name.to_lowercase().bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
    format!("Local\\MakoSonari-{hash:016x}")
}

/// Gives `args` to the running Sonari of `name`. False when there is none, or it does not answer.
fn hand_over(name: &str, args: &[String]) -> bool {
    let title = HSTRING::from(name);
    // SAFETY: Looks for a window by its class and title.
    let Ok(desk) = (unsafe { FindWindowExW(Some(HWND_MESSAGE), None, CLASS, &title) }) else {
        return false;
    };
    let Ok(mut text) = serde_json::to_vec(args) else {
        return false;
    };
    let data = COPYDATASTRUCT { dwData: ARGUMENTS, cbData: text.len() as u32, lpData: text.as_mut_ptr().cast() };
    let mut answer = 0usize;
    // SAFETY: The text lives until the other side has read it: the message is answered, or given up,
    // before this returns. The other Sonari may come to the front, as this launch might have.
    unsafe {
        let mut process = 0u32;
        GetWindowThreadProcessId(desk, Some(&mut process));
        let _ = AllowSetForegroundWindow(process);
        SendMessageTimeoutW(desk, WM_COPYDATA, WPARAM(0), LPARAM(&raw const data as isize), SMTO_ABORTIFHUNG, PATIENCE_MS, Some(&mut answer));
    }
    answer == ARGUMENTS
}

/// A file named from the folder this launch started in, named in full.
pub(super) fn from_anywhere(arg: &str) -> String {
    let path = Path::new(arg);
    if path.is_relative()
        && path.exists()
        && let Ok(full) = std::path::absolute(path)
    {
        return full.to_string_lossy().into_owned();
    }
    arg.to_string()
}

unsafe extern "system" fn desk_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA && lparam.0 != 0 {
        // SAFETY: Windows copied what the other launch sent into this process, for this call.
        let args = unsafe {
            let data = &*(lparam.0 as *const COPYDATASTRUCT);
            (data.dwData == ARGUMENTS && !data.lpData.is_null() && data.cbData <= MOST_BYTES)
                .then(|| std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize))
                .and_then(|text| serde_json::from_slice::<Vec<String>>(text).ok())
        };
        let Some(args) = args else {
            return LRESULT(0);
        };
        ARRIVED.with_borrow_mut(|arrived| arrived.push(args));
        // The loop only comes round for a message of its queue, which this was not.
        // SAFETY: A message to this thread's own window.
        let _ = unsafe { PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
        return LRESULT(ARGUMENTS as isize);
    }
    // SAFETY: What any window does.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_launch_gives_its_arguments_to_the_first_of_the_same_folders() {
        let name = format!("test desk {}", std::process::id());
        let desk = Desk::take(&name, &[]).expect("nobody else has this name");
        assert!(arrived().is_empty());
        // The same thread answers itself, as the first Sonari's loop would.
        let asked = vec!["https://example.com/?q=\u{e9}".to_string(), "--private".to_string()];
        assert!(Desk::take(&name, &asked).is_none());
        assert!(Desk::take(&name, &[]).is_none());
        assert_eq!(arrived(), [asked, Vec::new()]);
        assert!(arrived().is_empty(), "taken once");

        let other = Desk::take(&format!("{name} of another folder"), &[]);
        assert!(other.is_some());
        drop(desk);
        assert!(Desk::take(&name, &[]).is_some(), "free again once the first is gone");
    }

    #[test]
    fn the_lock_has_no_folder_in_its_name() {
        let one = turn_name(r"C:\Users\A\AppData\Roaming\MakoShell");
        assert_eq!(one, turn_name(r"c:\users\a\appdata\roaming\makoshell"));
        assert_ne!(one, turn_name(r"C:\Users\B\AppData\Roaming\MakoShell"));
        assert_eq!(one.matches('\\').count(), 1);
    }

    #[test]
    fn addresses_are_handed_over_as_they_are() {
        assert_eq!(from_anywhere("https://example.com/a"), "https://example.com/a");
        assert_eq!(from_anywhere("--private"), "--private");
        // Tests run in the package's folder.
        assert!(Path::new(&from_anywhere("Cargo.toml")).is_absolute());
    }
}

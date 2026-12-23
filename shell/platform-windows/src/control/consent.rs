//! Whether the user let tools control a shell that is an administrator.
//!
//! The switch in Settings is a line in a file of the user's, and a message on a pipe of theirs: any
//! program they run can write either. So a shell with more rights than those programs asks for
//! itself, in a window of its own that Windows lets none of them click, and keeps the answer where
//! only an administrator writes: `HKLM\SOFTWARE\Mako\ToolControl`, by user.
//!
//! With the rights of any app there is nothing to guard, and the switch is enough.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, REG_DWORD, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegGetValueW,
    RegSetKeyValueW,
};
use windows::core::PCWSTR;

use crate::elevation::is_elevated;
use crate::settings::user_profile::current_user_sid_string;
use crate::tracker::to_wide_null;

const KEY: &str = r"SOFTWARE\Mako\ToolControl";

/// What a shell does about the switch in Settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leave {
    Given,
    /// Only the user can say, and they were not asked yet.
    Ask,
    Off,
}

/// `wanted`: the switch is on. `consented`: the user said yes to a shell that was an administrator.
const fn leave(wanted: bool, elevated: bool, consented: bool) -> Leave {
    match (wanted, elevated, consented) {
        (false, ..) => Leave::Off,
        (true, true, false) => Leave::Ask,
        (true, ..) => Leave::Given,
    }
}

/// What this shell does with the switch at `wanted`.
pub fn leave_now(wanted: bool) -> Leave {
    let consented =
        || current_user_sid_string().is_some_and(|user| read(HKEY_LOCAL_MACHINE, KEY, &user));
    leave(wanted, is_elevated(), consented())
}

/// Keeps the user's answer. `false` where it was not kept, as with the rights of any app.
pub fn keep(given: bool) -> bool {
    current_user_sid_string().is_some_and(|user| write(HKEY_LOCAL_MACHINE, KEY, &user, given))
}

fn read(root: HKEY, key: &str, user: &str) -> bool {
    let (key, user) = (to_wide_null(key), to_wide_null(user));
    let (mut said, mut size) = (0u32, size_of::<u32>() as u32);
    // SAFETY: The names end in NUL, and `said` is of the size given.
    let read = unsafe {
        RegGetValueW(
            root,
            PCWSTR(key.as_ptr()),
            PCWSTR(user.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut said).cast()),
            Some(&raw mut size),
        )
    };
    read == ERROR_SUCCESS && said == 1
}

fn write(root: HKEY, key: &str, user: &str, given: bool) -> bool {
    let (key, user) = (to_wide_null(key), to_wide_null(user));
    let (key, user) = (PCWSTR(key.as_ptr()), PCWSTR(user.as_ptr()));
    // SAFETY: The names end in NUL and outlive the calls; the value is of the size given.
    unsafe {
        if given {
            let yes = 1u32;
            let size = size_of::<u32>() as u32;
            let yes = Some((&raw const yes).cast());
            return RegSetKeyValueW(root, key, user, REG_DWORD.0, yes, size) == ERROR_SUCCESS;
        }
        matches!(RegDeleteKeyValueW(root, key, user), ERROR_SUCCESS | ERROR_FILE_NOT_FOUND)
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Registry::{KEY_ALL_ACCESS, RegCloseKey, RegLoadAppKeyW};

    use super::*;

    #[test]
    fn it_is_off_until_asked_for() {
        for (elevated, consented) in [(false, false), (false, true), (true, false), (true, true)] {
            assert_eq!(leave(false, elevated, consented), Leave::Off);
        }
    }

    /// The switch alone, which any program can flip, opens nothing in an administrator.
    #[test]
    fn an_administrator_waits_for_the_users_own_yes() {
        assert_eq!(leave(true, true, false), Leave::Ask);
        assert_eq!(leave(true, true, true), Leave::Given);
        assert_eq!(leave(true, false, false), Leave::Given);
    }

    /// In a registry of its own, in a file of its own: the user's is not touched.
    #[test]
    fn an_answer_is_kept_by_user_and_taken_back() {
        let file = std::env::temp_dir().join(format!("mako-consent-{}.dat", std::process::id()));
        let name = to_wide_null(&file.to_string_lossy());
        let mut root = HKEY::default();
        // SAFETY: A name that ends in NUL; the key is closed below.
        let loaded = unsafe {
            RegLoadAppKeyW(PCWSTR(name.as_ptr()), &raw mut root, KEY_ALL_ACCESS.0, 0, None)
        };
        assert_eq!(loaded, ERROR_SUCCESS);

        let (one, other) = ("S-1-5-21-1", "S-1-5-21-2");
        assert!(!read(root, KEY, one));
        assert!(write(root, KEY, one, true));
        assert!(read(root, KEY, one));
        assert!(!read(root, KEY, other));
        assert!(write(root, KEY, one, false));
        assert!(!read(root, KEY, one));
        assert!(write(root, KEY, one, false), "nothing to take back");

        // SAFETY: Opened above.
        let _ = unsafe { RegCloseKey(root) };
        for left in ["", ".LOG1", ".LOG2"] {
            let _ = std::fs::remove_file(format!("{}{left}", file.display()));
        }
    }
}

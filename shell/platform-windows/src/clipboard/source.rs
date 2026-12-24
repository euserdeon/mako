//! Which app a copy came from.

use std::ffi::c_void;

use shell_core::{ClipApp, display_name_from_exe, normalize_app_id};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::DataExchange::GetClipboardOwner;
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
use windows::core::PCWSTR;

use crate::tracker::{to_wide_null, window_exe_path};

/// The app of the last copy: the one that has the clipboard, or the one in front when that is
/// nobody, or a part of Windows that copies for others.
pub(crate) fn source() -> Option<ClipApp> {
    // SAFETY: Ask which windows these are.
    let (owner, front) = unsafe { (GetClipboardOwner().ok(), GetForegroundWindow()) };
    let owner = owner.filter(|window| !window.is_invalid()).and_then(window_exe_path);
    let front = Some(front).filter(|window| !window.is_invalid()).and_then(window_exe_path);
    let path = choose(owner, front, &windows_folder())?;
    Some(ClipApp { name: name_of(&path), path })
}

fn windows_folder() -> String {
    std::env::var("SystemRoot").unwrap_or_default().to_lowercase() + "\\system32\\"
}

fn choose(owner: Option<String>, front: Option<String>, windows: &str) -> Option<String> {
    match (owner, front) {
        (Some(owner), Some(front)) if owner.to_lowercase().starts_with(windows) => Some(front),
        (owner, front) => owner.or(front),
    }
}

/// What the app calls itself.
fn name_of(path: &str) -> String {
    let ours = normalize_app_id(path, "").starts_with("mako-");
    let own = if ours { None } else { described(path) };
    own.unwrap_or_else(|| display_name_from_exe(path, ""))
}

/// The description in the program's file, in the first language it has.
fn described(path: &str) -> Option<String> {
    const MOST: usize = 40;
    let path = to_wide_null(path);
    // SAFETY: The block has the size Windows asked for and outlives the pointers into it, and
    // each value is read up to the length given with it.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, block.as_mut_ptr().cast()).ok()?;
        let value = |name: &str| -> Option<(*const c_void, usize)> {
            let name = to_wide_null(name);
            let mut start = std::ptr::null_mut();
            let mut length = 0;
            let found = VerQueryValueW(
                block.as_ptr().cast(),
                PCWSTR(name.as_ptr()),
                &mut start,
                &mut length,
            );
            (found.as_bool() && !start.is_null() && length > 0)
                .then_some((start.cast_const(), length as usize))
        };
        let (languages, length) = value(r"\VarFileInfo\Translation")?;
        if length < 4 {
            return None;
        }
        let [language, page] = languages.cast::<[u16; 2]>().read_unaligned();
        let (text, length) =
            value(&format!(r"\StringFileInfo\{language:04x}{page:04x}\FileDescription"))?;
        let units = std::slice::from_raw_parts(text.cast::<u16>(), length);
        let end = units.iter().position(|unit| *unit == 0).unwrap_or(length);
        let name = String::from_utf16_lossy(&units[..end]).trim().to_string();
        (!name.is_empty() && name.chars().count() <= MOST).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_in_front_answers_for_what_windows_copies() {
        let windows = r"c:\windows\system32\";
        let some = |path: &str| Some(path.to_string());
        let choose = |owner, front| choose(owner, front, windows);
        assert_eq!(choose(some(r"C:\A\a.exe"), some(r"C:\B\b.exe")), some(r"C:\A\a.exe"));
        assert_eq!(choose(None, some(r"C:\B\b.exe")), some(r"C:\B\b.exe"));
        let host = r"C:\Windows\System32\svchost.exe";
        assert_eq!(choose(some(host), some(r"C:\B\b.exe")), some(r"C:\B\b.exe"));
        assert_eq!(choose(some(host), None), some(host));
        assert_eq!(choose(None, None), None);
    }

    #[test]
    fn a_program_is_called_as_it_calls_itself() {
        let folder = windows_folder();
        assert!(described(&format!("{folder}cmd.exe")).is_some_and(|name| !name.contains(".exe")));
        assert!(described(r"C:\Invented\nothing.exe").is_none());
        assert_eq!(name_of(r"C:\Invented\nothing.exe"), "Nothing");
        assert_eq!(name_of(r"C:\Mako\mako-notes.exe"), "Notes");
    }
}

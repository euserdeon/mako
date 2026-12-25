//! The folder that one of Windows' dialogs is in, from what its address says.

use std::path::{Path, PathBuf};

use windows::Win32::Storage::FileSystem::GetLogicalDrives;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Profile, FOLDERID_Videos, IShellItem, KF_FLAG_DEFAULT, SHCreateItemFromParsingName,
    SHGetKnownFolderPath, SIGDN_NORMALDISPLAY,
};
use windows::core::{GUID, HSTRING, PWSTR};

const KNOWN: [GUID; 7] = [
    FOLDERID_Downloads,
    FOLDERID_Desktop,
    FOLDERID_Documents,
    FOLDERID_Pictures,
    FOLDERID_Videos,
    FOLDERID_Music,
    FOLDERID_Profile,
];

/// Where `address` is: `Endereço: C:\Work`, or only a name for the folders Windows has one for.
pub(super) fn folder_of(address: &str) -> Option<PathBuf> {
    let shown = shown_in(address);
    let path = Path::new(shown);
    if path.is_absolute() {
        return path.is_dir().then(|| path.to_path_buf());
    }
    named().find(|(name, _)| name.eq_ignore_ascii_case(shown)).map(|(_, path)| path)
}

/// `address` without the word that Windows begins it with, in whatever language.
pub(super) fn shown_in(address: &str) -> &str {
    address.split_once(": ").map_or(address, |(_, shown)| shown).trim()
}

/// The folders shown by a name instead of where they are, and the drives.
fn named() -> impl Iterator<Item = (String, PathBuf)> {
    // SAFETY: A plain query.
    let drives = unsafe { GetLogicalDrives() };
    let drives = (0..26u8)
        .filter(move |at| drives & (1 << at) != 0)
        .map(|at| PathBuf::from(format!("{}:\\", char::from(b'A' + at))));
    let known = KNOWN.iter().filter_map(path_of);
    known.chain(drives).filter_map(|path| Some((name_of(&path)?, path)))
}

fn path_of(folder: &GUID) -> Option<PathBuf> {
    // SAFETY: The path is Windows' to give and ours to free, once copied.
    unsafe { taken(SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None).ok()?) }.map(PathBuf::from)
}

/// The name Windows shows `path` by.
fn name_of(path: &Path) -> Option<String> {
    // SAFETY: COM is initialized on this thread; the name is ours to free, once copied.
    unsafe {
        let item: IShellItem =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        taken(item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?)
    }
}

/// # Safety
/// `text` is a string that a call of the shell's just gave away.
unsafe fn taken(text: PWSTR) -> Option<String> {
    unsafe {
        let copy = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const _));
        copy
    }
}

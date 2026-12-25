//! The one place where the player loads a library that does not come with Windows (FFmpeg, libass).
//!
//! Each is optional and looked for in a few folders, and nowhere else. It is never asked for by its
//! bare name: Windows would then search the current folder and every folder in `PATH`, and a file
//! with that name left in any of them (a download folder, say) would run inside Mako.

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf, Prefix};

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LoadLibraryExW,
};
use windows::core::PCWSTR;

/// A library that was loaded, freed on drop.
pub(crate) struct RuntimeDll(HMODULE);

// SAFETY: a module handle belongs to the whole process, and no thread owns it.
unsafe impl Send for RuntimeDll {}
// SAFETY: `GetProcAddress`, all that is ever done with it, may be called from any thread.
unsafe impl Sync for RuntimeDll {}

impl RuntimeDll {
    pub(crate) fn module(&self) -> HMODULE {
        self.0
    }
}

impl Drop for RuntimeDll {
    fn drop(&mut self) {
        // SAFETY: the handle came from `LoadLibraryExW` and is freed only here.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

/// The folders a library may come from, in order: the one of the program, then those that the
/// variables in `overrides` name. One that is not whole, or is on another computer, is ignored.
pub(crate) fn search_dirs(overrides: &[&str]) -> Vec<PathBuf> {
    let exe = std::env::current_exe().ok();
    dirs_from(
        exe.as_deref().and_then(Path::parent),
        overrides.iter().filter_map(std::env::var_os),
    )
}

fn dirs_from(program: Option<&Path>, overrides: impl Iterator<Item = OsString>) -> Vec<PathBuf> {
    let overrides = overrides.map(|dir| match dir.to_str() {
        Some(text) => PathBuf::from(text.trim()),
        None => PathBuf::from(dir),
    });
    program
        .map(Path::to_path_buf)
        .into_iter()
        .chain(overrides)
        .filter(|dir| dir.is_absolute() && on_a_drive(dir))
        .collect()
}

fn on_a_drive(dir: &Path) -> bool {
    matches!(
        dir.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))
    )
}

/// Loads the first `file_name` that one of `dirs` holds and Windows accepts. The libraries it needs
/// in turn come from its own folder, the program's or Windows'.
pub(crate) fn load_from(dirs: &[PathBuf], file_name: &str) -> Option<RuntimeDll> {
    dirs.iter().find_map(|dir| load(&dir.join(file_name)))
}

fn load(path: &Path) -> Option<RuntimeDll> {
    if !path.is_absolute() || !path.is_file() {
        return None;
    }
    // Windows wants the whole path with its own separators, or it refuses these flags.
    let whole = std::path::absolute(path).ok()?;
    let wide: Vec<u16> = whole.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` ends in NUL and outlives the call; the handle is freed by `RuntimeDll`.
    let module = unsafe {
        LoadLibraryExW(
            PCWSTR(wide.as_ptr()),
            None,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        )
    };
    module.ok().map(RuntimeDll)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In every Windows, and found by its bare name wherever a program runs.
    const ANY_DLL: &str = "version.dll";

    fn system_folder() -> PathBuf {
        PathBuf::from(std::env::var_os("SystemRoot").expect("Windows says where it is"))
            .join("System32")
    }

    #[test]
    fn a_library_is_loaded_only_from_the_folders_given() {
        assert!(load_from(&[system_folder()], ANY_DLL).is_some());
        // Its bare name would be enough for Windows to find it.
        assert!(load_from(&[], ANY_DLL).is_none());
        assert!(load_from(&[PathBuf::new()], ANY_DLL).is_none());
        assert!(load_from(&[PathBuf::from(".")], ANY_DLL).is_none());
    }

    #[test]
    fn forward_slashes_in_a_folder_do_not_matter() {
        let slashes = system_folder().to_string_lossy().replace('\\', "/");
        assert!(load_from(&[PathBuf::from(slashes)], ANY_DLL).is_some());
    }

    #[test]
    fn a_folder_that_is_not_whole_or_is_on_another_computer_is_ignored() {
        let given = [
            "",
            "  ",
            ".",
            "ffmpeg",
            r"..\ffmpeg",
            r"\ffmpeg",
            "D:ffmpeg",
            r"\\server\share\ffmpeg",
            r"\\?\UNC\server\share\ffmpeg",
            r"\\.\pipe\ffmpeg",
            r" D:\ffmpeg ",
        ];
        let dirs = dirs_from(
            Some(Path::new(r"C:\Mako")),
            given.into_iter().map(OsString::from),
        );
        assert_eq!(
            dirs,
            [PathBuf::from(r"C:\Mako"), PathBuf::from(r"D:\ffmpeg")]
        );
    }
}

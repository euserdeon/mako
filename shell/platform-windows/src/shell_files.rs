//! What the Finder has Windows do with files, the same way the desktop does: the programs that
//! open them, shortcuts, archives and printing. Each call may take its time, so each is
//! made on a worker's thread.

use std::path::{Path, PathBuf};

use shell_core::i18n::{desktop_strings, fill};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_BELOW_NORMAL,
    THREAD_PRIORITY_NORMAL,
};
use windows::core::w;

use crate::desktop::{files, shell_open};
use crate::tracker::ComStaGuard;

/// Has the thread that calls it give way to all others, on the processor and on the disk.
pub fn give_way() {
    // SAFETY: The pseudo handle is of the calling thread.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN) };
}

/// Has the thread that calls it come after those that draw, when what it does can wait for them.
pub fn let_others_first(can_wait: bool) {
    let priority = if can_wait { THREAD_PRIORITY_BELOW_NORMAL } else { THREAD_PRIORITY_NORMAL };
    // SAFETY: The pseudo handle is of the calling thread.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), priority) };
}

/// The programs that open files like this one, by name, the usual one first.
pub fn programs(path: &Path) -> Vec<String> {
    let _com = ComStaGuard::init();
    shell_open::programs(path)
}

/// Opens `paths` with the program called `name` in [`programs`].
pub fn open_with(paths: &[PathBuf], name: &str) {
    let _com = ComStaGuard::init();
    shell_open::open_with(paths, name);
}

/// Windows' own list of every program.
pub fn open_with_other(path: &Path) {
    let _com = ComStaGuard::init();
    shell_open::open_with_other(path);
}

/// Has each file's program print it. Returns whether all of them have one that does.
pub fn print(paths: &[PathBuf]) -> bool {
    let _com = ComStaGuard::init();
    paths.iter().all(|path| shell_open::run_verb(path, w!("print")))
}

/// Makes a shortcut to `path` next to it.
pub fn make_alias(path: &Path) -> Result<PathBuf, String> {
    let _com = ComStaGuard::init();
    let name = path.file_stem().or(path.file_name()).unwrap_or_default().to_string_lossy();
    let name = fill(desktop_strings().alias_name, &[&name]);
    let link = files::free_name(path.parent().unwrap_or(path), &name, ".lnk");
    shell_open::make_shortcut(path, &link)
        .map_err(|why| fill(desktop_strings().could_not, &[&why]))?;
    Ok(link)
}

/// What the shortcut `link` opens, if it is still there.
pub fn original_of(link: &Path) -> Option<PathBuf> {
    let _com = ComStaGuard::init();
    shell_open::original_of(link).filter(|path| path.exists())
}

/// Makes a ZIP of `paths` next to the first one.
pub fn compress(paths: &[PathBuf]) -> Result<PathBuf, String> {
    let name = match paths {
        [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        _ => desktop_strings().archive_name.to_string(),
    };
    let folder = paths.first().and_then(|path| path.parent()).unwrap_or(Path::new(""));
    let archive = files::free_name(folder, &name, ".zip");
    files::compress(paths, &archive)?;
    Ok(archive)
}

/// Opens an archive next to it. Returns what came out of it.
pub fn extract(archive: &Path) -> Result<PathBuf, String> {
    files::extract(archive)
}

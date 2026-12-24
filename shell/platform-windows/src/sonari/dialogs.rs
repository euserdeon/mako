//! The Windows dialogs Sonari asks with: where a download goes (Ask where to save each file)
//! and which folder downloads go to.
//!
//! Each is shown on a thread of its own ([`ask`]): the window it belongs to waits, the others go on.

use std::ffi::c_void;
use std::path::Path;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
    FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::HSTRING;

use crate::app_window::AppWakeHandle;

/// What a dialog answered, for the window that asked to take once.
pub(super) struct Reply<T>(Arc<Mutex<Option<T>>>);

impl<T> Clone for Reply<T> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<T> Default for Reply<T> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

impl<T> Reply<T> {
    pub(super) fn set(&self, answer: T) {
        if let Ok(mut held) = self.0.lock() {
            *held = Some(answer);
        }
    }

    pub(super) fn take(&self) -> Option<T> {
        self.0.lock().ok()?.take()
    }
}

/// Runs `work`, which shows a dialog over `owner`, on a thread of its own, then wakes the window.
pub(super) fn ask(owner: HWND, wake: AppWakeHandle, work: impl FnOnce(HWND) + Send + 'static) {
    let owner = owner.0 as isize;
    let _ = std::thread::Builder::new().name("sonari-dialog".into()).spawn(move || {
        // The shell's dialogs want an apartment of their own.
        let _ole = crate::ole_drag::OleInitGuard::init();
        work(HWND(owner as *mut c_void));
        wake.wake();
    });
}

fn path_of(item: &IShellItem) -> Option<String> {
    // SAFETY: The name is allocated by the shell and freed here.
    unsafe {
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast::<c_void>()));
        text
    }
}

/// Asks where `suggested` (a full path) should be saved; `None` when the dialog was dismissed.
pub(super) fn save_file(owner: HWND, suggested: &str) -> Option<String> {
    let path = Path::new(suggested);
    // SAFETY: A modal dialog of this thread's apartment, owned by the window that asked.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            let _ = dialog.SetFileName(&HSTRING::from(name));
        }
        if let Some(folder) = path.parent().and_then(|p| p.to_str()).filter(|p| !p.is_empty())
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder), None)
        {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(owner)).ok()?;
        path_of(&dialog.GetResult().ok()?)
    }
}

/// Asks for a folder; `None` when the dialog was dismissed.
pub(super) fn pick_folder(owner: HWND) -> Option<String> {
    // SAFETY: A modal dialog of this thread's apartment, owned by the window that asked.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        dialog.Show(Some(owner)).ok()?;
        let path = path_of(&dialog.GetResult().ok()?)?;
        Path::new(&path).is_dir().then_some(path)
    }
}

/// Asks for a file to open of the kind `name` (`*.html;*.htm`, shown as `name`).
pub(super) fn open_file(owner: HWND, name: &str, spec: &str) -> Option<String> {
    let (name, spec) = (HSTRING::from(name), HSTRING::from(spec));
    // SAFETY: A modal dialog of this thread's apartment, owned by the window that asked; the filter's
    // strings live through `Show`.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
        let filter = [windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC {
            pszName: windows::core::PCWSTR(name.as_ptr()),
            pszSpec: windows::core::PCWSTR(spec.as_ptr()),
        }];
        let _ = dialog.SetFileTypes(&filter);
        dialog.Show(Some(owner)).ok()?;
        let path = path_of(&dialog.GetResult().ok()?)?;
        Path::new(&path).is_file().then_some(path)
    }
}

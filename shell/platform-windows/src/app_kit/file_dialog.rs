//! Reusable off-thread Win32 COM Open/Save File dialogs shared across native Mako apps.

use std::ffi::c_void;
use std::path::PathBuf;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FileOpenDialog,
    FileSaveDialog, IFileOpenDialog, IFileSaveDialog, SIGDN_FILESYSPATH,
};
use windows::core::PCWSTR;

use crate::tracker::to_wide_null;

struct StaGuard(bool);

impl StaGuard {
    fn init() -> Self {
        // SAFETY: Thread-local STA initialization balanced in `Drop`.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for StaGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Matches `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

/// Shows a native Win32 Save File dialog with custom `(label, pattern)` filters.
pub(crate) fn pick_save_path(
    filters: &[(&str, &str)],
    default_ext: Option<&str>,
    default_name: Option<&str>,
) -> Option<PathBuf> {
    let _com = StaGuard::init();
    let owned: Vec<(Vec<u16>, Vec<u16>)> = filters
        .iter()
        .map(|(name, spec)| (to_wide_null(name), to_wide_null(spec)))
        .collect();
    let specs: Vec<COMDLG_FILTERSPEC> = owned
        .iter()
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();
    let ext_w = default_ext.map(to_wide_null);
    let name_w = default_name.map(to_wide_null);

    // SAFETY: Standard Win32 COM `FileSaveDialog` lifecycle on an STA thread; all wide buffers
    // outlive the dialog calls.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT)
            .ok()?;
        if !specs.is_empty() {
            let _ = dialog.SetFileTypes(&specs);
        }
        if let Some(ext) = &ext_w {
            let _ = dialog.SetDefaultExtension(PCWSTR(ext.as_ptr()));
        }
        if let Some(name) = &name_w {
            let _ = dialog.SetFileName(PCWSTR(name.as_ptr()));
        }
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast::<c_void>()));
        path_str.map(PathBuf::from)
    }
}

/// Shows a native Win32 Open File dialog with custom `(label, pattern)` filters.
pub(crate) fn pick_open_path(filters: &[(&str, &str)]) -> Option<PathBuf> {
    let _com = StaGuard::init();
    let owned: Vec<(Vec<u16>, Vec<u16>)> = filters
        .iter()
        .map(|(name, spec)| (to_wide_null(name), to_wide_null(spec)))
        .collect();
    let specs: Vec<COMDLG_FILTERSPEC> = owned
        .iter()
        .map(|(name, spec)| COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        })
        .collect();

    // SAFETY: Standard Win32 COM `FileOpenDialog` lifecycle on an STA thread; all wide buffers
    // outlive the dialog calls.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST)
            .ok()?;
        if !specs.is_empty() {
            let _ = dialog.SetFileTypes(&specs);
        }
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast::<c_void>()));
        path_str.map(PathBuf::from)
    }
}

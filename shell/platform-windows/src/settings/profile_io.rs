//! Off-thread Win32 COM file picker helpers for Settings (JSON profiles & wallpaper images).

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
use windows::core::{PCWSTR, w};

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

/// Shows a native Win32 Save File dialog for exporting a `.json` Mako profile.
pub(super) fn pick_export_json_path() -> Option<PathBuf> {
    let _com = StaGuard::init();
    // SAFETY: Standard Win32 COM `FileSaveDialog` lifecycle on a dedicated STA thread.
    unsafe {
        let dialog: IFileSaveDialog =
            CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT)
            .ok()?;
        let filter = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(w!("JSON").as_ptr()),
            pszSpec: PCWSTR(w!("*.json").as_ptr()),
        }];
        let _ = dialog.SetFileTypes(&filter);
        let _ = dialog.SetDefaultExtension(w!("json"));
        let _ = dialog.SetFileName(w!("mako-profile.json"));
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast::<c_void>()));
        path_str.map(PathBuf::from)
    }
}

/// Shows a native Win32 Open File dialog for importing a `.json` Mako profile or `dock.json`.
pub(super) fn pick_import_json_path() -> Option<PathBuf> {
    let _com = StaGuard::init();
    // SAFETY: Standard Win32 COM `FileOpenDialog` lifecycle on a dedicated STA thread.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST)
            .ok()?;
        let filter = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(w!("JSON").as_ptr()),
            pszSpec: PCWSTR(w!("*.json").as_ptr()),
        }];
        let _ = dialog.SetFileTypes(&filter);
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast::<c_void>()));
        path_str.map(PathBuf::from)
    }
}

/// Shows a native Win32 Open File dialog for picking a desktop wallpaper image.
pub(super) fn pick_wallpaper_image_path() -> Option<PathBuf> {
    let _com = StaGuard::init();
    // SAFETY: Standard Win32 COM `FileOpenDialog` lifecycle on a dedicated STA thread.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST)
            .ok()?;
        let filter = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(w!("Images").as_ptr()),
            pszSpec: PCWSTR(w!("*.jpg;*.jpeg;*.png;*.bmp;*.webp").as_ptr()),
        }];
        let _ = dialog.SetFileTypes(&filter);
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast::<c_void>()));
        path_str.map(PathBuf::from)
    }
}

//! Reusable Win32 file and folder dialog abstraction shared across all native Mako apps.
//!
//! Centralizes Open File, Save File, and Pick Folder requests into a single typed
//! [`FileDialogRequest`] entry point so Notes, Settings, Sonari, Custom Icons, and Dock Stacks
//! share one consistent dialog pipeline (no duplicated COM `IFileDialog` code).

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog,
    IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::tracker::to_wide_null;

/// Kind of filesystem selection requested by a Mako app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileDialogMode {
    OpenFile,
    SaveFile,
    PickFolder,
}

/// One labeled filename extension filter (e.g. `("Images", "*.png;*.jpg;*.webp")`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileFilter {
    pub label: String,
    pub spec: String,
}

impl FileFilter {
    pub(crate) fn new(label: impl Into<String>, spec: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            spec: spec.into(),
        }
    }
}

/// Complete, typed description of a file or folder dialog request.
#[derive(Debug, Clone)]
pub(crate) struct FileDialogRequest {
    pub mode: FileDialogMode,
    pub title: Option<String>,
    pub filters: Vec<FileFilter>,
    pub default_ext: Option<String>,
    pub default_name: Option<String>,
    pub initial_dir: Option<PathBuf>,
    pub owner: Option<HWND>,
    pub client_guid: Option<GUID>,
}

impl FileDialogRequest {
    pub(crate) fn open_file(filters: &[(&str, &str)]) -> Self {
        Self {
            mode: FileDialogMode::OpenFile,
            title: None,
            filters: filters
                .iter()
                .map(|(label, spec)| FileFilter::new(*label, *spec))
                .collect(),
            default_ext: None,
            default_name: None,
            initial_dir: None,
            owner: None,
            client_guid: None,
        }
    }

    pub(crate) fn save_file(
        filters: &[(&str, &str)],
        default_ext: Option<&str>,
        default_name: Option<&str>,
    ) -> Self {
        Self {
            mode: FileDialogMode::SaveFile,
            title: None,
            filters: filters
                .iter()
                .map(|(label, spec)| FileFilter::new(*label, *spec))
                .collect(),
            default_ext: default_ext.map(str::to_string),
            default_name: default_name.map(str::to_string),
            initial_dir: None,
            owner: None,
            client_guid: None,
        }
    }

    pub(crate) fn pick_folder(owner: Option<HWND>) -> Self {
        Self {
            mode: FileDialogMode::PickFolder,
            title: None,
            filters: Vec::new(),
            default_ext: None,
            default_name: None,
            initial_dir: None,
            owner,
            client_guid: None,
        }
    }
}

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

fn shell_item_path(item: &IShellItem) -> Option<PathBuf> {
    // SAFETY: `GetDisplayName` allocates a task-memory wide string which we free below.
    unsafe {
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast::<c_void>()));
        path_str.map(PathBuf::from)
    }
}

fn configure_common(dialog: &IFileDialog, req: &FileDialogRequest) {
    // SAFETY: All wide buffers outlive the COM method calls within this scope.
    unsafe {
        if let Some(guid) = &req.client_guid {
            let _ = dialog.SetClientGuid(guid);
        }
        if let Some(title) = &req.title {
            let title_w = HSTRING::from(title.as_str());
            let _ = dialog.SetTitle(&title_w);
        }
        if let Some(dir) = &req.initial_dir
            && let Some(dir_str) = dir.to_str().filter(|s| !s.is_empty())
            && let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir_str), None)
        {
            let _ = dialog.SetFolder(&item);
        }
        if !req.filters.is_empty() && req.mode != FileDialogMode::PickFolder {
            let owned: Vec<(Vec<u16>, Vec<u16>)> = req
                .filters
                .iter()
                .map(|f| (to_wide_null(&f.label), to_wide_null(&f.spec)))
                .collect();
            let specs: Vec<COMDLG_FILTERSPEC> = owned
                .iter()
                .map(|(name, spec)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(spec.as_ptr()),
                })
                .collect();
            let _ = dialog.SetFileTypes(&specs);
        }
        if let Some(ext) = &req.default_ext {
            let ext_w = to_wide_null(ext);
            let _ = dialog.SetDefaultExtension(PCWSTR(ext_w.as_ptr()));
        }
        if let Some(name) = &req.default_name {
            let name_w = to_wide_null(name);
            let _ = dialog.SetFileName(PCWSTR(name_w.as_ptr()));
        }
    }
}

/// Shows the native Win32 COM Common Item Dialog (`IFileOpenDialog` / `IFileSaveDialog`).
pub(crate) fn show_native(req: &FileDialogRequest) -> Option<PathBuf> {
    let _com = StaGuard::init();
    // SAFETY: Standard Win32 COM file dialog lifecycle on an STA thread.
    unsafe {
        match req.mode {
            FileDialogMode::SaveFile => {
                let dialog: IFileSaveDialog =
                    CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                let opts = dialog.GetOptions().unwrap_or_default();
                dialog
                    .SetOptions(
                        opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT,
                    )
                    .ok()?;
                configure_common(&dialog.clone().into(), req);
                dialog.Show(req.owner).ok()?;
                shell_item_path(&dialog.GetResult().ok()?)
            }
            FileDialogMode::OpenFile => {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                let opts = dialog.GetOptions().unwrap_or_default();
                dialog
                    .SetOptions(opts | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST)
                    .ok()?;
                configure_common(&dialog.clone().into(), req);
                dialog.Show(req.owner).ok()?;
                let path = shell_item_path(&dialog.GetResult().ok()?)?;
                path.is_file().then_some(path)
            }
            FileDialogMode::PickFolder => {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
                let opts = dialog.GetOptions().unwrap_or_default();
                dialog
                    .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                    .ok()?;
                configure_common(&dialog.clone().into(), req);
                dialog.Show(req.owner).ok()?;
                let path = shell_item_path(&dialog.GetResult().ok()?)?;
                path.is_dir().then_some(path)
            }
        }
    }
}

/// Executes a file or folder dialog request.
pub(crate) fn show(req: &FileDialogRequest) -> Option<PathBuf> {
    show_native(req)
}

/// Shows a Save File dialog with custom `(label, pattern)` filters.
pub(crate) fn pick_save_path(
    filters: &[(&str, &str)],
    default_ext: Option<&str>,
    default_name: Option<&str>,
) -> Option<PathBuf> {
    show(&FileDialogRequest::save_file(
        filters,
        default_ext,
        default_name,
    ))
}

/// Shows an Open File dialog with custom `(label, pattern)` filters.
pub(crate) fn pick_open_path(filters: &[(&str, &str)]) -> Option<PathBuf> {
    show(&FileDialogRequest::open_file(filters))
}

/// Shows a Folder Picker dialog optionally owned by `owner`.
pub(crate) fn pick_folder_path(owner: Option<HWND>) -> Option<PathBuf> {
    show(&FileDialogRequest::pick_folder(owner))
}

/// Splits a suggested full save path into `(initial_dir, default_name)` for [`FileDialogRequest`].
pub(crate) fn split_suggested_save_path(suggested: &Path) -> (Option<PathBuf>, Option<String>) {
    let dir = suggested
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf);
    let name = suggested
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (dir, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_builders_populate_expected_modes_and_fields() {
        let open = FileDialogRequest::open_file(&[("JSON", "*.json")]);
        assert_eq!(open.mode, FileDialogMode::OpenFile);
        assert_eq!(open.filters, vec![FileFilter::new("JSON", "*.json")]);

        let save =
            FileDialogRequest::save_file(&[("Markdown", "*.md")], Some("md"), Some("note.md"));
        assert_eq!(save.mode, FileDialogMode::SaveFile);
        assert_eq!(save.default_ext.as_deref(), Some("md"));
        assert_eq!(save.default_name.as_deref(), Some("note.md"));

        let folder = FileDialogRequest::pick_folder(None);
        assert_eq!(folder.mode, FileDialogMode::PickFolder);
        assert!(folder.filters.is_empty());

        let (dir, name) = split_suggested_save_path(Path::new(r"C:\Users\Test\Downloads\file.zip"));
        assert_eq!(dir, Some(PathBuf::from(r"C:\Users\Test\Downloads")));
        assert_eq!(name.as_deref(), Some("file.zip"));
    }
}

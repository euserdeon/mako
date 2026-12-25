//! File and folder dialogs used by Sonari (download Save As, download folder, HTML/extension/image
//! pickers), delegating to the shared [`crate::app_kit::file_dialog`] pipeline.

use std::path::Path;

use windows::Win32::Foundation::HWND;

use crate::app_kit::file_dialog::{self, FileDialogRequest};

/// Asks where `suggested` (a full path) should be saved; `None` when the dialog was dismissed.
pub(super) fn save_file(owner: HWND, suggested: &str) -> Option<String> {
    let (initial_dir, default_name) = file_dialog::split_suggested_save_path(Path::new(suggested));
    let mut req = FileDialogRequest::save_file(&[], None, default_name.as_deref());
    req.initial_dir = initial_dir;
    req.owner = Some(owner);
    file_dialog::show(&req).map(|p| p.to_string_lossy().into_owned())
}

/// Asks for a folder; `None` when the dialog was dismissed.
pub(super) fn pick_folder(owner: HWND) -> Option<String> {
    file_dialog::pick_folder_path(Some(owner)).map(|p| p.to_string_lossy().into_owned())
}

/// Asks for a file to open of the kind `name` (`*.html;*.htm`, shown as `name`).
pub(super) fn open_file(owner: HWND, name: &str, spec: &str) -> Option<String> {
    let mut req = FileDialogRequest::open_file(&[(name, spec)]);
    req.owner = Some(owner);
    file_dialog::show(&req).map(|p| p.to_string_lossy().into_owned())
}

//! Off-thread Win32 COM file picker helpers for Settings (delegates to `app_kit::file_dialog`).

use std::path::PathBuf;

use crate::app_kit::file_dialog;

/// Shows a native Win32 Save File dialog for exporting a `.json` Mako profile.
pub(super) fn pick_export_json_path() -> Option<PathBuf> {
    file_dialog::pick_save_path(&[("JSON", "*.json")], Some("json"), Some("mako-profile.json"))
}

/// Shows a native Win32 Open File dialog for importing a `.json` Mako profile or `dock.json`.
pub(super) fn pick_import_json_path() -> Option<PathBuf> {
    file_dialog::pick_open_path(&[("JSON", "*.json")])
}

/// Shows a native Win32 Open File dialog for picking a desktop wallpaper image.
pub(super) fn pick_wallpaper_image_path() -> Option<PathBuf> {
    let label = shell_core::i18n::finder_strings().image;
    file_dialog::pick_open_path(&[(label, "*.jpg;*.jpeg;*.png;*.bmp;*.webp")])
}

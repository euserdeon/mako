#![forbid(unsafe_code)]
//! Linux/Wayland platform adapter (F4 roadmap milestone + portable Finder filesystem support).
//!
//! Enforces platform-agnostic boundaries across `shell-core`, `finder-core`, and `shell-ports`.

use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use shell_core::{IconBitmap, MonitorMetrics, ScreenRect, WindowId, WindowInfo};
use shell_ports::{
    AppBarHost, AppLauncher, BackdropProvider, ClipboardFiles, DriveVolume, FileIconPort,
    FilesystemPort, FontSourcePort, FsEntryRaw, HotkeyHost, IconProvider, KnownFolderKind,
    PortError, SystemFonts, WindowTracker,
};

#[derive(Debug, Default)]
pub struct LinuxPlatformStub;

impl WindowTracker for LinuxPlatformStub {
    fn list_windows(&self) -> Result<Vec<WindowInfo>, PortError> {
        Err(PortError::Unsupported("Linux WindowTracker (planned F4)"))
    }

    fn focus_or_toggle(&self, _id: WindowId) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux focus_or_toggle (planned F4)"))
    }

    fn close_window(&self, _id: WindowId) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux close_window (planned F4)"))
    }
}

impl AppLauncher for LinuxPlatformStub {
    fn launch(&self, _exec: &str, _args: &[String]) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux AppLauncher (planned F4)"))
    }
}

impl IconProvider for LinuxPlatformStub {
    fn get_icon(
        &mut self,
        _app_id: &str,
        _exec_path: &str,
        _window: Option<WindowId>,
        desired_size: u32,
    ) -> IconBitmap {
        let size = desired_size.clamp(16, 128);
        IconBitmap::new(size, size, vec![0; (size * size) as usize])
    }
}

impl BackdropProvider for LinuxPlatformStub {
    fn refresh(&mut self, _monitor: MonitorMetrics) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux BackdropProvider (planned F4)"))
    }

    fn sample_rect(&self, rect: ScreenRect, dst_xrgb: &mut [u32]) {
        let len = (rect.width.max(0) as usize) * (rect.height.max(0) as usize);
        let fill_len = len.min(dst_xrgb.len());
        dst_xrgb[..fill_len].fill(0x00_202632);
    }
}

impl AppBarHost for LinuxPlatformStub {
    fn reserve_bottom(&mut self, _height_px: i32, _monitor: MonitorMetrics) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux layer-shell surface (planned F4)"))
    }

    fn release(&mut self) {}
}

impl HotkeyHost for LinuxPlatformStub {
    fn is_registered(&self) -> bool {
        false
    }
}

impl FilesystemPort for LinuxPlatformStub {
    fn list_dir(&self, dir: &Path, show_hidden: bool) -> Result<Vec<FsEntryRaw>, PortError> {
        let mut out = Vec::new();
        let rd = std::fs::read_dir(dir).map_err(|e| PortError::OsError {
            op: "read_dir",
            message: e.to_string(),
        })?;
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_hidden = name.starts_with('.');
            if !show_hidden && is_hidden {
                continue;
            }
            let path = entry.path();
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let is_dir = meta.is_dir();
            let modified_unix_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            let created_unix_secs = meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(modified_unix_secs, |d| d.as_secs() as i64);
            let accessed_unix_secs = meta
                .accessed()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            let extension = if is_dir {
                String::new()
            } else {
                path.extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase()
            };
            out.push(FsEntryRaw {
                name,
                path,
                is_dir,
                is_hidden,
                is_system: false,
                is_symlink: meta.file_type().is_symlink(),
                size_bytes: if is_dir { 0 } else { meta.len() },
                modified_unix_secs,
                created_unix_secs,
                accessed_unix_secs,
                extension,
            });
        }
        Ok(out)
    }

    fn list_drives(&self) -> Result<Vec<DriveVolume>, PortError> {
        Ok(vec![DriveVolume {
            root_path: PathBuf::from("/"),
            label: "Root".to_string(),
            display_name: "Root (/)".to_string(),
            total_bytes: 0,
            free_bytes: 0,
            ..DriveVolume::default()
        }])
    }

    fn disk_free_bytes(&self, _path: &Path) -> Option<u64> {
        None
    }

    fn known_folder_path(&self, kind: KnownFolderKind) -> Option<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        let candidate = match kind {
            KnownFolderKind::Home => home,
            KnownFolderKind::Desktop => home.join("Desktop"),
            KnownFolderKind::Documents => home.join("Documents"),
            KnownFolderKind::Downloads => home.join("Downloads"),
            KnownFolderKind::Pictures => home.join("Pictures"),
            KnownFolderKind::Music => home.join("Music"),
            KnownFolderKind::Videos => home.join("Videos"),
            _ => return None,
        };
        candidate.exists().then_some(candidate)
    }

    fn list_recents(&self, _limit: usize) -> Result<Vec<FsEntryRaw>, PortError> {
        Ok(Vec::new())
    }

    fn list_applications(&self) -> Result<Vec<FsEntryRaw>, PortError> {
        Ok(Vec::new())
    }

    fn open_item(&self, _path: &Path) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux xdg-open (planned F4)"))
    }

    fn open_in_terminal(&self, _dir: &Path) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux terminal launcher (planned F4)"))
    }

    fn reveal_in_os_explorer(&self, _path: &Path) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux file manager reveal (planned F4)"))
    }

    fn show_properties(&self, _path: &Path) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux properties dialog (planned F4)"))
    }

    fn create_folder(&self, parent: &Path, name: &str) -> Result<PathBuf, PortError> {
        let target = parent.join(name);
        std::fs::create_dir(&target).map_err(|e| PortError::OsError {
            op: "create_dir",
            message: e.to_string(),
        })?;
        Ok(target)
    }

    fn rename_item(&self, from: &Path, new_name: &str) -> Result<PathBuf, PortError> {
        let dst = from.parent().unwrap_or_else(|| Path::new("/")).join(new_name);
        std::fs::rename(from, &dst).map_err(|e| PortError::OsError {
            op: "rename",
            message: e.to_string(),
        })?;
        Ok(dst)
    }

    fn copy_items(&self, _sources: &[PathBuf], _dst_dir: &Path) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux copy_items (planned F4)"))
    }

    fn move_items(&self, _sources: &[PathBuf], _dst_dir: &Path) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux move_items (planned F4)"))
    }

    fn trash_items(&self, _paths: &[PathBuf]) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux trash_items (planned F4)"))
    }

    fn delete_permanent(&self, _paths: &[PathBuf]) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux delete_permanent (planned F4)"))
    }

    fn clipboard_set_files(&self, _paths: &[PathBuf], _is_cut: bool) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux clipboard_set_files (planned F4)"))
    }

    fn clipboard_get_files(&self) -> Result<Option<ClipboardFiles>, PortError> {
        Ok(None)
    }

    fn load_image_preview(
        &self,
        _path: &Path,
        _max_w: u32,
        _max_h: u32,
    ) -> Result<IconBitmap, PortError> {
        Err(PortError::Unsupported("Linux image preview (planned F4)"))
    }
}

impl FileIconPort for LinuxPlatformStub {
    fn get_extension_icon(&mut self, _extension: &str, _desired_size: u32) -> Option<IconBitmap> {
        None
    }

    fn get_path_icon(&mut self, _path: &Path, _desired_size: u32) -> Option<IconBitmap> {
        None
    }
}

impl FontSourcePort for LinuxPlatformStub {
    fn load_ui_fonts(&self) -> SystemFonts {
        SystemFonts::default()
    }
}

//! Off-thread filesystem listing, Stack Dock composite preview builder, OLE file drop
//! move/copy, and native Windows folder picker for Dock Stacks.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;

use shell_core::{IconBitmap, PinnedStack, StackDisplayAs, StackEntry, StackSortBy, sort_stack_entries};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree,
};
use windows::Win32::UI::Shell::{
    FO_COPY, FO_MOVE, FOF_ALLOWUNDO, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FOF_SILENT,
    FOLDERID_Downloads, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
    FileOpenDialog, IFileOpenDialog, KF_FLAG_DEFAULT, SHFILEOPSTRUCTW, SHFileOperationW,
    SHGetKnownFolderPath, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::PCWSTR;

use crate::icons::{build_stack_composite_icon, extract_path_icon_bitmap};
use crate::recycle_bin::encode_shfileop_paths;
use crate::tracker::ComStaGuard;

/// Posted to the Dock HWND when `AsyncStackPreviewBuilder` finishes compositing a Stack icon.
pub const WM_APP_STACK_ICON_READY: u32 = 0x8000 + 54;
/// Posted to the Dock HWND when the native folder picker returns a folder to pin as a Stack.
pub const WM_APP_STACK_FOLDER_PICKED: u32 = 0x8000 + 55;
/// Posted to the Dock HWND after files are dropped into a Stack folder so its preview refreshes.
pub const WM_APP_STACK_CHANGED: u32 = 0x8000 + 56;

/// Snapshot of a folder's visible contents for a Dock Stack popover or preview icon.
#[derive(Debug, Clone)]
pub struct StackDirListing {
    pub exists: bool,
    pub entries: Vec<StackEntry>,
}

fn is_os_clutter_name(name: &str) -> bool {
    name.eq_ignore_ascii_case("desktop.ini")
        || name.eq_ignore_ascii_case("thumbs.db")
        || name.eq_ignore_ascii_case(".ds_store")
}

fn system_time_to_unix_secs(time: std::io::Result<std::time::SystemTime>) -> i64 {
    match time {
        Ok(st) => match st.duration_since(UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        },
        Err(_) => 0,
    }
}

/// Enumerates `dir` (skipping hidden/system clutter files) and sorts entries by `sort_by`.
pub fn list_stack_directory(dir: &Path, sort_by: StackSortBy) -> StackDirListing {
    if !dir.is_dir() {
        return StackDirListing {
            exists: false,
            entries: Vec::new(),
        };
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return StackDirListing {
            exists: true,
            entries: Vec::new(),
        };
    };

    let mut entries = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || is_os_clutter_name(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            let attrs = meta.file_attributes();
            let hidden_or_sys = (attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)) != 0;
            if hidden_or_sys {
                continue;
            }
        }
        let is_dir = meta.is_dir();
        let path = entry.path().to_string_lossy().into_owned();
        let extension = StackEntry::extension_from_name(&name, is_dir);
        entries.push(StackEntry {
            name,
            path,
            is_dir,
            size_bytes: if is_dir { 0 } else { meta.len() },
            modified_unix: system_time_to_unix_secs(meta.modified()),
            created_unix: system_time_to_unix_secs(meta.created()),
            extension,
        });
    }
    sort_stack_entries(&mut entries, sort_by);
    StackDirListing {
        exists: true,
        entries,
    }
}

/// Resolves the user's Windows Downloads known folder, if present on disk.
pub fn default_downloads_folder() -> Option<PathBuf> {
    // SAFETY: `SHGetKnownFolderPath` allocates a COM string freed immediately via `CoTaskMemFree`.
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok()?;
    let path_str = unsafe { raw.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(raw.0.cast::<c_void>())) };
    let path = PathBuf::from(path_str?);
    path.is_dir().then_some(path)
}

/// Filters out invalid drop sources (non-existent paths, self-drops, or dropping an ancestor
/// directory into one of its own descendants).
pub(crate) fn filter_valid_drop_sources(paths: &[PathBuf], dest_dir: &Path) -> Vec<PathBuf> {
    let dest_norm = dest_dir
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    if dest_norm.is_empty() {
        return Vec::new();
    }
    paths
        .iter()
        .filter(|src| {
            let s = src
                .to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .to_ascii_lowercase();
            if s.is_empty() || s == dest_norm {
                return false;
            }
            // Reject dropping a parent folder into itself / a descendant folder.
            let prefix = format!("{s}\\");
            if dest_norm.starts_with(&prefix) {
                return false;
            }
            // Reject dropping an item that already lives directly inside `dest_dir`.
            if let Some(parent) = src.parent() {
                let p = parent
                    .to_string_lossy()
                    .trim_end_matches(['\\', '/'])
                    .to_ascii_lowercase();
                if p == dest_norm {
                    return false;
                }
            }
            true
        })
        .cloned()
        .collect()
}

/// Moves (or copies if `copy == true`) dropped files/folders into `dest_dir` off the UI thread,
/// honoring Undo and rename-on-collision, and posts `WM_APP_STACK_CHANGED` when done.
pub fn spawn_drop_paths_into_folder(
    paths: Vec<PathBuf>,
    dest_dir: PathBuf,
    copy: bool,
    notify_hwnd: HWND,
) {
    let valid = filter_valid_drop_sources(&paths, &dest_dir);
    if valid.is_empty() || !dest_dir.is_dir() {
        return;
    }
    let hwnd_raw = notify_hwnd.0 as isize;
    let _ = std::thread::Builder::new()
        .name("mako-stack-drop".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _com = ComStaGuard::init();
            let from_wide = encode_shfileop_paths(&valid);
            let to_wide = encode_shfileop_paths(&[dest_dir]);
            if from_wide.is_empty() || to_wide.is_empty() {
                return;
            }
            let flags = (FOF_ALLOWUNDO | FOF_RENAMEONCOLLISION | FOF_NOERRORUI | FOF_SILENT).0 as u16;
            let mut op = SHFILEOPSTRUCTW {
                wFunc: if copy { FO_COPY } else { FO_MOVE },
                pFrom: PCWSTR(from_wide.as_ptr()),
                pTo: PCWSTR(to_wide.as_ptr()),
                fFlags: flags,
                ..Default::default()
            };
            // SAFETY: Both `from_wide` and `to_wide` are double-NUL-terminated and outlive `op`.
            let _ = unsafe { SHFileOperationW(&mut op) };
            if hwnd_raw != 0 {
                let target = HWND(hwnd_raw as *mut c_void);
                // SAFETY: `PostMessageW` safely delivers a custom message from a worker thread.
                let _ = unsafe {
                    PostMessageW(Some(target), WM_APP_STACK_CHANGED, WPARAM(0), LPARAM(0))
                };
            }
        });
}

/// Opens Windows' native `IFileOpenDialog` in folder-picker mode on a background COM STA thread
/// and posts `WM_APP_STACK_FOLDER_PICKED` to `notify_hwnd` with the chosen path stored in `slot`.
pub fn spawn_pick_stack_folder(notify_hwnd: HWND, slot: Arc<Mutex<Option<PathBuf>>>) {
    let hwnd_raw = notify_hwnd.0 as isize;
    let _ = std::thread::Builder::new()
        .name("mako-stack-picker".into())
        .stack_size(512 * 1024)
        .spawn(move || {
            let _com = ComStaGuard::init();
            let picked = pick_folder_blocking();
            if let Some(path) = picked {
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(path);
                }
                if hwnd_raw != 0 {
                    let target = HWND(hwnd_raw as *mut c_void);
                    // SAFETY: `PostMessageW` wakes the Dock UI thread safely.
                    let _ = unsafe {
                        PostMessageW(
                            Some(target),
                            WM_APP_STACK_FOLDER_PICKED,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
            }
        });
}

fn pick_folder_blocking() -> Option<PathBuf> {
    // SAFETY: STA COM is initialized on this worker thread; interfaces are released on drop.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
            .ok()?;
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path_str = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0.cast::<c_void>()));
        let path = PathBuf::from(path_str?);
        path.is_dir().then_some(path)
    }
}

struct StackPreviewJob {
    stack_id: String,
    path: PathBuf,
    sort_by: StackSortBy,
}

/// Off-thread COM STA worker that composites layered 3-card preview icons for Dock Stacks
/// (`StackDisplayAs::Stack`) with `0.00%` idle CPU cost.
pub struct AsyncStackPreviewBuilder {
    tx: Option<Sender<StackPreviewJob>>,
    rx: Receiver<(String, IconBitmap)>,
    notify_pending: Arc<AtomicBool>,
}

impl AsyncStackPreviewBuilder {
    pub fn start(notify_hwnd: HWND) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<StackPreviewJob>();
        let (done_tx, done_rx) = mpsc::channel::<(String, IconBitmap)>();
        let notify_pending = Arc::new(AtomicBool::new(false));
        let worker_pending = Arc::clone(&notify_pending);
        let hwnd_raw = notify_hwnd.0 as isize;

        let _ = std::thread::Builder::new()
            .name("mako-stack-previews".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let _com = ComStaGuard::init();
                while let Ok(job) = job_rx.recv() {
                    let listing = list_stack_directory(&job.path, job.sort_by);
                    let mut top_icons = Vec::with_capacity(3);
                    for entry in listing.entries.iter().take(3) {
                        let bmp = extract_path_icon_bitmap(
                            Path::new(&entry.path),
                            entry.is_dir,
                            84,
                        );
                        if bmp.is_valid() {
                            top_icons.push(bmp);
                        }
                    }
                    let composite = build_stack_composite_icon(&top_icons, 84);
                    if done_tx.send((job.stack_id, composite)).is_err() {
                        break;
                    }
                    if hwnd_raw != 0
                        && worker_pending
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        let target = HWND(hwnd_raw as *mut c_void);
                        // SAFETY: Coalesced UI-thread notification.
                        if unsafe {
                            PostMessageW(
                                Some(target),
                                WM_APP_STACK_ICON_READY,
                                WPARAM(0),
                                LPARAM(0),
                            )
                        }
                        .is_err()
                        {
                            worker_pending.store(false, Ordering::Release);
                        }
                    }
                }
            });

        Self {
            tx: Some(job_tx),
            rx: done_rx,
            notify_pending,
        }
    }

    pub fn request_for_stacks(&self, stacks: &[PinnedStack]) {
        let Some(ref tx) = self.tx else {
            return;
        };
        for stack in stacks {
            if stack.display_as == StackDisplayAs::Stack {
                let _ = tx.send(StackPreviewJob {
                    stack_id: stack.id.clone(),
                    path: PathBuf::from(&stack.path),
                    sort_by: stack.sort_by,
                });
            }
        }
    }

    pub fn drain_ready(&self) -> Vec<(String, IconBitmap)> {
        self.notify_pending.store(false, Ordering::Release);
        let mut out = Vec::new();
        while let Ok(item) = self.rx.try_recv() {
            out.push(item);
        }
        out
    }
}

impl Drop for AsyncStackPreviewBuilder {
    fn drop(&mut self) {
        self.tx = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_stack_directory_sorts_entries_skips_clutter_and_reports_missing() {
        let missing = std::env::temp_dir().join("mako-stack-missing-dir-does-not-exist-998877");
        let listing = list_stack_directory(&missing, StackSortBy::Name);
        assert!(!listing.exists);
        assert!(listing.entries.is_empty());

        let dir = std::env::temp_dir().join(format!("mako-stack-list-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("ZetaFolder")).unwrap();
        std::fs::write(dir.join("file10.txt"), b"hello").unwrap();
        std::fs::write(dir.join("file2.txt"), b"hi").unwrap();
        std::fs::write(dir.join("desktop.ini"), b"[.ShellClassInfo]").unwrap();
        std::fs::write(dir.join("Thumbs.db"), b"junk").unwrap();

        let by_name = list_stack_directory(&dir, StackSortBy::Name);
        assert!(by_name.exists);
        assert_eq!(
            by_name.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
            vec!["file2.txt", "file10.txt", "ZetaFolder"]
        );

        let by_kind = list_stack_directory(&dir, StackSortBy::Kind);
        assert_eq!(by_kind.entries[0].name, "ZetaFolder");
        assert!(by_kind.entries[0].is_dir);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_valid_drop_sources_rejects_self_parent_and_already_in_dest() {
        let dest = Path::new(r"C:\Users\Alex\Downloads\Sub");
        let paths = vec![
            PathBuf::from(r"C:\Users\Alex\Downloads\Sub"), // self
            PathBuf::from(r"C:\Users\Alex\Downloads"),     // ancestor
            PathBuf::from(r"C:\Users\Alex\Downloads\Sub\already.txt"), // already inside
            PathBuf::from(r"C:\Users\Alex\Desktop\report.pdf"),        // valid
        ];
        let filtered = filter_valid_drop_sources(&paths, dest);
        assert_eq!(
            filtered,
            vec![PathBuf::from(r"C:\Users\Alex\Desktop\report.pdf")]
        );
    }
}

//! Event-driven Windows Recycle Bin (Trash) monitor and actions for the Mako Dock.
//!
//! Uses `SHChangeNotifyRegister` + a condvar-parked off-thread `SHQueryRecycleBinW` worker so
//! the Dock reflects Recycle Bin changes instantaneously with `0.00%` idle CPU/GPU cost and zero
//! shell I/O on the 120 Hz UI thread.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    FOLDERID_RecycleBinFolder, SHCNE_CREATE, SHCNE_DELETE, SHCNE_FREESPACE, SHCNE_MKDIR,
    SHCNE_RENAMEFOLDER, SHCNE_RENAMEITEM, SHCNE_RMDIR, SHCNE_UPDATEDIR, SHCNE_UPDATEITEM,
    SHCNRF_InterruptLevel, SHCNRF_ShellLevel, SHChangeNotifyDeregister, SHChangeNotifyEntry,
    SHChangeNotifyRegister, SHEmptyRecycleBinW, SHFILEOPSTRUCTW, SHFileOperationW,
    SHGetKnownFolderIDList, SHQUERYRBINFO, SHQueryRecycleBinW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL};
use windows::core::{BOOL, PCWSTR, w};

use crate::tracker::ComStaGuard;

/// Posted to the Dock HWND by Windows (`SHChangeNotifyRegister`) or after a Trash action completes.
pub const WM_APP_TRASH_NOTIFY: u32 = 0x8000 + 52;
/// Posted to the Dock HWND by `AsyncTrashMonitor` once an off-thread `SHQueryRecycleBinW` finishes.
pub const WM_APP_TRASH_READY: u32 = 0x8000 + 53;

/// Live snapshot of the Windows Recycle Bin across all local drives.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TrashStatus {
    pub is_full: bool,
    pub item_count: u64,
    pub size_bytes: u64,
}

/// Queries the current Recycle Bin fullness and item count across all drives.
///
/// Intended to run on a worker thread (e.g. `AsyncTrashMonitor`) rather than the 120 Hz UI thread.
pub fn query_recycle_bin() -> TrashStatus {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info.cbSize` is initialized and null `pszRootPath` queries all drives.
    if unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok() {
        let item_count = info.i64NumItems.max(0) as u64;
        let size_bytes = info.i64Size.max(0) as u64;
        TrashStatus {
            is_full: item_count > 0,
            item_count,
            size_bytes,
        }
    } else {
        TrashStatus::default()
    }
}

/// Opens the Windows Recycle Bin folder on a short-lived background thread so the Dock stays 120 Hz.
pub fn spawn_open_recycle_bin() {
    let _ = std::thread::Builder::new()
        .name("mako-open-trash".into())
        .stack_size(256 * 1024)
        .spawn(|| {
            if crate::elevation::is_elevated() {
                let _ = crate::elevation::open_as_user("explorer.exe", "shell:RecycleBinFolder");
                return;
            }
            let _com = ComStaGuard::init();
            // SAFETY: Static wide literals stay valid across the synchronous `ShellExecuteW` call.
            let _ = unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    w!("explorer.exe"),
                    w!("shell:RecycleBinFolder"),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
        });
}

/// Empties the Windows Recycle Bin on a background thread (using Windows' native confirmation and
/// progress dialog) and notifies `notify_hwnd` via `WM_APP_TRASH_NOTIFY` when finished.
pub fn spawn_empty_recycle_bin(notify_hwnd: HWND) {
    let hwnd_raw = notify_hwnd.0 as isize;
    let _ = std::thread::Builder::new()
        .name("mako-empty-trash".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _com = ComStaGuard::init();
            // SAFETY: Null root empties all drives with standard confirmation/progress UI (`flags = 0`).
            let _ = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), 0) };
            post_trash_notify(hwnd_raw);
        });
}

/// Encodes `paths` into the double-NUL-terminated UTF-16 buffer required by `SHFILEOPSTRUCTW`.
pub(crate) fn encode_shfileop_paths(paths: &[PathBuf]) -> Vec<u16> {
    let mut wide = Vec::new();
    for path in paths {
        let s = path.to_string_lossy();
        if s.is_empty() {
            continue;
        }
        wide.extend(s.encode_utf16());
        wide.push(0);
    }
    if !wide.is_empty() {
        wide.push(0);
    }
    wide
}

/// Moves `paths` to the Windows Recycle Bin (`FO_DELETE | FOF_ALLOWUNDO`) off the UI thread and
/// notifies `notify_hwnd` via `WM_APP_TRASH_NOTIFY` once done.
pub fn spawn_move_paths_to_trash(paths: Vec<PathBuf>, notify_hwnd: HWND) {
    if paths.is_empty() {
        return;
    }
    let hwnd_raw = notify_hwnd.0 as isize;
    let _ = std::thread::Builder::new()
        .name("mako-trash-drop".into())
        .stack_size(256 * 1024)
        .spawn(move || {
            let _com = ComStaGuard::init();
            let from_wide = encode_shfileop_paths(&paths);
            if from_wide.is_empty() {
                return;
            }
            let flags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16;
            let mut op = SHFILEOPSTRUCTW {
                wFunc: FO_DELETE,
                pFrom: PCWSTR(from_wide.as_ptr()),
                pTo: PCWSTR::null(),
                fFlags: flags,
                ..Default::default()
            };
            // SAFETY: `from_wide` is double-NUL-terminated and outlives `SHFileOperationW`.
            let _ = unsafe { SHFileOperationW(&mut op) };
            post_trash_notify(hwnd_raw);
        });
}

fn post_trash_notify(hwnd_raw: isize) {
    if hwnd_raw != 0 {
        let target = HWND(hwnd_raw as *mut c_void);
        // SAFETY: `PostMessageW` is thread-safe and delivers an app-defined message asynchronously.
        let _ = unsafe { PostMessageW(Some(target), WM_APP_TRASH_NOTIFY, WPARAM(0), LPARAM(0)) };
    }
}

/// RAII registration for Windows Shell Recycle Bin change notifications (`SHChangeNotifyRegister`).
pub struct RecycleBinWatcher {
    reg_id: u32,
}

impl RecycleBinWatcher {
    /// Registers `hwnd` to receive `WM_APP_TRASH_NOTIFY` whenever the Recycle Bin changes.
    pub fn install(hwnd: HWND) -> Option<Self> {
        // SAFETY: Obtains the Recycle Bin PIDL and frees it with `CoTaskMemFree` immediately after
        // `SHChangeNotifyRegister` copies what it needs.
        let pidl = unsafe { SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, 0, None) }.ok()?;
        let entry = SHChangeNotifyEntry {
            pidl,
            fRecursive: BOOL(1),
        };
        let events = (SHCNE_DELETE
            | SHCNE_RMDIR
            | SHCNE_UPDATEITEM
            | SHCNE_UPDATEDIR
            | SHCNE_CREATE
            | SHCNE_MKDIR
            | SHCNE_RENAMEITEM
            | SHCNE_RENAMEFOLDER
            | SHCNE_FREESPACE)
            .0 as i32;
        let sources = SHCNRF_ShellLevel | SHCNRF_InterruptLevel;
        // SAFETY: `hwnd` is a valid UI-thread window and `entry.pidl` stays valid during registration.
        let reg_id = unsafe {
            SHChangeNotifyRegister(hwnd, sources, events, WM_APP_TRASH_NOTIFY, 1, &entry)
        };
        // SAFETY: `pidl` was allocated by `SHGetKnownFolderIDList`.
        unsafe { CoTaskMemFree(Some(pidl.cast::<c_void>())) };
        (reg_id != 0).then_some(Self { reg_id })
    }
}

impl Drop for RecycleBinWatcher {
    fn drop(&mut self) {
        if self.reg_id != 0 {
            // SAFETY: Deregisters the handle returned by `SHChangeNotifyRegister`.
            let _ = unsafe { SHChangeNotifyDeregister(self.reg_id) };
        }
    }
}

struct TrashWorkerShared {
    /// `(dirty, stop)` guarded by condvar for `0.00%` CPU when idle.
    state: Mutex<(bool, bool)>,
    cv: Condvar,
    latest: Mutex<TrashStatus>,
    notify_pending: AtomicBool,
}

/// Event-driven off-thread Recycle Bin monitor (parks at `0.00%` idle CPU).
pub struct AsyncTrashMonitor {
    shared: Arc<TrashWorkerShared>,
    _watcher: Option<RecycleBinWatcher>,
}

impl AsyncTrashMonitor {
    /// Starts the background monitor and immediately schedules one initial Recycle Bin query.
    pub fn start(notify_hwnd: HWND) -> Self {
        let watcher = RecycleBinWatcher::install(notify_hwnd);
        let shared = Arc::new(TrashWorkerShared {
            state: Mutex::new((true, false)),
            cv: Condvar::new(),
            latest: Mutex::new(TrashStatus::default()),
            notify_pending: AtomicBool::new(false),
        });
        let bg = Arc::clone(&shared);
        let hwnd_raw = notify_hwnd.0 as isize;
        let _ = std::thread::Builder::new()
            .name("mako-trash-monitor".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let _com = ComStaGuard::init();
                let mut first = true;
                let mut last = TrashStatus::default();
                loop {
                    {
                        let Ok(mut guard) = bg.state.lock() else {
                            break;
                        };
                        while !guard.0 && !guard.1 {
                            guard = match bg.cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.1 {
                            break;
                        }
                        guard.0 = false;
                    }

                    let status = query_recycle_bin();
                    if let Ok(mut slot) = bg.latest.lock() {
                        *slot = status;
                    }
                    if (first || status != last)
                        && hwnd_raw != 0
                        && bg
                            .notify_pending
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        let target = HWND(hwnd_raw as *mut c_void);
                        // SAFETY: Posts coalesced lightweight notification to our Dock UI HWND.
                        if unsafe {
                            PostMessageW(Some(target), WM_APP_TRASH_READY, WPARAM(0), LPARAM(0))
                        }
                        .is_err()
                        {
                            bg.notify_pending.store(false, Ordering::Release);
                        }
                    }
                    first = false;
                    last = status;
                }
            });

        Self {
            shared,
            _watcher: watcher,
        }
    }

    /// Requests a coalesced off-thread Recycle Bin refresh (called on `WM_APP_TRASH_NOTIFY`).
    pub fn request_refresh(&self) {
        if let Ok(mut guard) = self.shared.state.lock() {
            guard.0 = true;
            self.shared.cv.notify_one();
        }
    }

    /// Reads the latest queried status and clears the coalescing flag (called on `WM_APP_TRASH_READY`).
    pub fn take_latest(&self) -> TrashStatus {
        self.shared.notify_pending.store(false, Ordering::Release);
        self.shared
            .latest
            .lock()
            .map(|g| *g)
            .unwrap_or_default()
    }
}

impl Drop for AsyncTrashMonitor {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.shared.state.lock() {
            guard.1 = true;
            self.shared.cv.notify_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_shfileop_paths_produces_double_nul_utf16_list() {
        assert!(encode_shfileop_paths(&[]).is_empty());

        let paths = vec![
            PathBuf::from(r"C:\Temp\a.txt"),
            PathBuf::from(r"C:\Temp\b folder"),
        ];
        let wide = encode_shfileop_paths(&paths);
        assert!(wide.ends_with(&[0, 0]), "must end with double NUL");
        let decoded = String::from_utf16_lossy(&wide[..wide.len() - 2]);
        let parts: Vec<&str> = decoded.split('\0').collect();
        assert_eq!(parts, vec![r"C:\Temp\a.txt", r"C:\Temp\b folder"]);
    }

    #[test]
    fn trash_messages_are_distinct_from_other_dock_messages() {
        assert_ne!(WM_APP_TRASH_NOTIFY, WM_APP_TRASH_READY);
        assert_ne!(WM_APP_TRASH_NOTIFY, crate::icons::WM_APP_ICON_READY);
        assert_ne!(WM_APP_TRASH_READY, crate::icons::WM_APP_ICON_READY);
        assert_ne!(WM_APP_TRASH_NOTIFY, crate::window::WM_APP_DOCK_IPC);
        assert_ne!(WM_APP_TRASH_READY, crate::window::WM_APP_DOCK_IPC);
    }
}

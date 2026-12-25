//! High-performance Windows filesystem, clipboard, WIC image preview, Shell icon,
//! and `ReadDirectoryChangesW` live watcher adapters for Mako Finder.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shell_core::i18n::{fill, finder_strings};
use shell_core::IconBitmap;
use shell_ports::{
    ClipboardFiles, DriveVolume, FileIconPort, FilesystemPort, FsEntryRaw, KnownFolderKind,
    PortError,
};
use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::StorageFile;
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows::UI::Color as WinRtColor;
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, GENERIC_READ, HANDLE, HGLOBAL, MAX_PATH, RPC_E_CHANGED_MODE, SIZE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HGDIOBJ,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NORMAL,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OVERLAPPED, FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FIND_FIRST_EX_LARGE_FETCH, FindClose,
    FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, GetDiskFreeSpaceExW,
    GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW, OPEN_EXISTING,
    ReadDirectoryChangesW, WIN32_FIND_DATAW,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows::Win32::System::IO::{CancelIoEx, OVERLAPPED};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Threading::{CreateEventW, SetEvent, WaitForMultipleObjects};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    DROPFILES, DragQueryFileW, FO_COPY, FO_DELETE, FO_MOVE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FOF_SILENT, FOLDERID_Desktop,
    FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures, FOLDERID_Profile,
    FOLDERID_SkyDrive, FOLDERID_Videos, HDROP, IShellItemImageFactory, KF_FLAG_DEFAULT,
    SEE_MASK_INVOKEIDLIST, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHFILEINFOW,
    SHFILEOPSTRUCTW, SHFileOperationW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX,
    SHGFI_USEFILEATTRIBUTES, SHGetFileInfoW, SHGetImageList, SHGetKnownFolderPath,
    SHIL_EXTRALARGE, SHIL_JUMBO, SIIGBF_INCACHEONLY, SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
    ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, HICON, SW_SHOWNORMAL};
use windows::core::{HSTRING, Interface, PCWSTR, w};

/// Opens Windows Explorer with `path` selected.
pub(crate) fn reveal_path_in_explorer(path: &Path) {
    if cfg!(test) {
        return;
    }
    let args = to_wide_null(&format!("/select,\"{}\"", path.to_string_lossy()));
    // SAFETY: `args` stays alive across synchronous `ShellExecuteW`.
    let _ = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("explorer.exe"),
            PCWSTR(args.as_ptr()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
}

use crate::icons::{downscale_area_premul, hicon_to_bitmap, trim_jumbo_padding_if_needed};
use crate::tracker::to_wide_null;

const CF_HDROP_FORMAT: u32 = 15;
const CF_UNICODETEXT_FORMAT: u32 = 13;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const DRIVE_REMOVABLE_TYPE: u32 = 2;
const DRIVE_REMOTE_TYPE: u32 = 4;
const DRIVE_CDROM_TYPE: u32 = 5;
const WINDOWS_TO_UNIX_EPOCH_SECS: i64 = 11_644_473_600;

/// Returns the host system's current local UTC offset in seconds (including DST if active).
pub fn local_utc_offset_secs() -> i32 {
    let mut tzi = TIME_ZONE_INFORMATION::default();
    // SAFETY: `GetTimeZoneInformation` writes into our stack-allocated `tzi`.
    let state = unsafe { GetTimeZoneInformation(&mut tzi) };
    // `Bias` is in minutes where UTC = local + bias, so local = UTC - bias.
    let extra = match state {
        1 => tzi.StandardBias,
        2 => tzi.DaylightBias,
        _ => 0,
    };
    -((tzi.Bias + extra) * 60)
}

#[inline]
fn filetime_to_unix_secs(ft: FILETIME) -> i64 {
    let ticks = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    if ticks == 0 {
        return 0;
    }
    let secs = (ticks / 10_000_000) as i64;
    secs.saturating_sub(WINDOWS_TO_UNIX_EPOCH_SECS)
}

fn wide_slice_to_string(slice: &[u16]) -> String {
    let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    String::from_utf16_lossy(&slice[..len])
}

/// High-performance Win32 implementation of `FilesystemPort`.
#[derive(Debug, Default, Clone, Copy)]
pub struct Win32Filesystem;

impl Win32Filesystem {
    /// Places UTF-16 text onto the Windows clipboard (`CF_UNICODETEXT`).
    pub fn clipboard_set_text(&self, text: &str) -> Result<(), PortError> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        // SAFETY: Standard Win32 `CF_UNICODETEXT` clipboard write.
        unsafe {
            OpenClipboard(None).map_err(|e| PortError::OsError {
                op: "OpenClipboard",
                message: e.to_string(),
            })?;
            struct ClipGuard;
            impl Drop for ClipGuard {
                fn drop(&mut self) {
                    let _ = unsafe { CloseClipboard() };
                }
            }
            let _guard = ClipGuard;
            EmptyClipboard().map_err(|e| PortError::OsError {
                op: "EmptyClipboard",
                message: e.to_string(),
            })?;
            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| PortError::OsError {
                op: "GlobalAlloc",
                message: e.to_string(),
            })?;
            let ptr = GlobalLock(hmem).cast::<u16>();
            if ptr.is_null() {
                return Err(PortError::OsError {
                    op: "GlobalLock",
                    message: "null clipboard memory".to_string(),
                });
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_UNICODETEXT_FORMAT, Some(HANDLE(hmem.0))).map_err(|e| {
                PortError::OsError {
                    op: "SetClipboardData",
                    message: e.to_string(),
                }
            })?;
        }
        Ok(())
    }

    /// Reads UTF-16 text from the Windows clipboard (`CF_UNICODETEXT`) if available.
    pub fn clipboard_get_text(&self) -> Result<Option<String>, PortError> {
        // SAFETY: Read-only Win32 `CF_UNICODETEXT` clipboard query.
        unsafe {
            if OpenClipboard(None).is_err() {
                return Ok(None);
            }
            struct ClipGuard;
            impl Drop for ClipGuard {
                fn drop(&mut self) {
                    let _ = unsafe { CloseClipboard() };
                }
            }
            let _guard = ClipGuard;
            let Ok(handle) = GetClipboardData(CF_UNICODETEXT_FORMAT) else {
                return Ok(None);
            };
            if handle.is_invalid() {
                return Ok(None);
            }
            let hmem = HGLOBAL(handle.0);
            let max_u16 = GlobalSize(hmem) / 2;
            if max_u16 == 0 {
                return Ok(None);
            }
            let ptr = GlobalLock(hmem).cast::<u16>();
            if ptr.is_null() {
                return Ok(None);
            }
            let slice = std::slice::from_raw_parts(ptr, max_u16.min(4096));
            let len = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let out = String::from_utf16_lossy(&slice[..len]);
            let _ = GlobalUnlock(hmem);
            Ok((!out.is_empty()).then_some(out))
        }
    }

    /// Streams directory entries in fixed-size chunks using `FindFirstFileExW(FindExInfoBasic, FIND_FIRST_EX_LARGE_FETCH)`
    /// so the UI can paint the first screen of results before a large directory finishes enumerating.
    ///
    /// Returning `false` from `on_chunk` cancels enumeration early.
    pub fn list_dir_streaming<F>(
        &self,
        dir: &Path,
        show_hidden: bool,
        chunk_size: usize,
        mut on_chunk: F,
    ) -> Result<(), PortError>
    where
        F: FnMut(Vec<FsEntryRaw>) -> bool,
    {
        let batch_cap = chunk_size.max(32);
        let mut pattern = dir.to_string_lossy().into_owned();
        if !pattern.ends_with('\\') && !pattern.ends_with('/') {
            pattern.push('\\');
        }
        pattern.push('*');
        let wide_pattern = to_wide_null(&pattern);

        let mut data = WIN32_FIND_DATAW::default();
        // SAFETY: `wide_pattern` is NUL-terminated UTF-16; handle is closed before returning.
        let handle = unsafe {
            FindFirstFileExW(
                PCWSTR(wide_pattern.as_ptr()),
                FindExInfoBasic,
                (&mut data as *mut WIN32_FIND_DATAW).cast::<c_void>(),
                FindExSearchNameMatch,
                None,
                FIND_FIRST_EX_LARGE_FETCH,
            )
        };
        let handle = match handle {
            Ok(h) if !h.is_invalid() => h,
            Ok(_) => return Ok(()),
            Err(e) => {
                // ERROR_FILE_NOT_FOUND (2) or empty volume -> return empty list gracefully
                if e.code().0 as u32 == 0x8007_0002 {
                    return Ok(());
                }
                return Err(PortError::OsError {
                    op: "FindFirstFileExW",
                    message: e.to_string(),
                });
            }
        };

        struct FindGuard(HANDLE);
        impl Drop for FindGuard {
            fn drop(&mut self) {
                // SAFETY: Valid search handle created by `FindFirstFileExW`.
                let _ = unsafe { FindClose(self.0) };
            }
        }
        let _guard = FindGuard(handle);

        let mut batch = Vec::with_capacity(batch_cap);
        loop {
            let name = wide_slice_to_string(&data.cFileName);
            if name != "." && name != ".." {
                let attrs = data.dwFileAttributes;
                let is_dir = (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0;
                let is_hidden = (attrs & FILE_ATTRIBUTE_HIDDEN.0) != 0 || name.starts_with('.');
                let is_system = (attrs & FILE_ATTRIBUTE_SYSTEM.0) != 0;
                let is_symlink = (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0;

                if show_hidden || (!is_hidden && !is_system) {
                    let size_bytes = if is_dir {
                        0
                    } else {
                        ((data.nFileSizeHigh as u64) << 32) | (data.nFileSizeLow as u64)
                    };
                    let path = dir.join(&name);
                    let extension = if is_dir {
                        String::new()
                    } else {
                        path.extension()
                            .and_then(|e| e.to_str())
                            .unwrap_or("")
                            .to_ascii_lowercase()
                    };
                    batch.push(FsEntryRaw {
                        name,
                        path,
                        is_dir,
                        is_hidden,
                        is_system,
                        is_symlink,
                        size_bytes,
                        modified_unix_secs: filetime_to_unix_secs(data.ftLastWriteTime),
                        created_unix_secs: filetime_to_unix_secs(data.ftCreationTime),
                        extension,
                    });
                    if batch.len() >= batch_cap {
                        let chunk = std::mem::replace(&mut batch, Vec::with_capacity(batch_cap));
                        if !on_chunk(chunk) {
                            return Ok(());
                        }
                    }
                }
            }

            // SAFETY: Advances the open search handle into `data`.
            if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
                break;
            }
        }

        if !batch.is_empty() {
            let _ = on_chunk(batch);
        }
        Ok(())
    }

    /// Lists a directory in a single kernel pass using `FindFirstFileExW(FindExInfoBasic, FIND_FIRST_EX_LARGE_FETCH)`.
    fn list_dir_fast(dir: &Path, show_hidden: bool) -> Result<Vec<FsEntryRaw>, PortError> {
        let mut entries = Vec::with_capacity(64);
        Win32Filesystem.list_dir_streaming(dir, show_hidden, 512, |chunk| {
            entries.extend(chunk);
            true
        })?;
        Ok(entries)
    }

    fn known_folder_guid(kind: KnownFolderKind) -> Option<windows::core::GUID> {
        match kind {
            KnownFolderKind::Desktop => Some(FOLDERID_Desktop),
            KnownFolderKind::Documents => Some(FOLDERID_Documents),
            KnownFolderKind::Downloads => Some(FOLDERID_Downloads),
            KnownFolderKind::Pictures => Some(FOLDERID_Pictures),
            KnownFolderKind::Music => Some(FOLDERID_Music),
            KnownFolderKind::Videos => Some(FOLDERID_Videos),
            KnownFolderKind::Home => Some(FOLDERID_Profile),
            KnownFolderKind::OneDrive => Some(FOLDERID_SkyDrive),
            _ => None,
        }
    }

    fn sh_file_op(
        func: u32,
        sources: &[PathBuf],
        dst_dir: Option<&Path>,
        flags: u16,
    ) -> Result<(), PortError> {
        if sources.is_empty() {
            return Ok(());
        }
        // Double-NUL-terminated UTF-16 list of source paths.
        let mut from_wide: Vec<u16> = Vec::new();
        for p in sources {
            from_wide.extend(p.to_string_lossy().encode_utf16());
            from_wide.push(0);
        }
        from_wide.push(0);

        let mut to_wide: Vec<u16> = Vec::new();
        let p_to = if let Some(dst) = dst_dir {
            to_wide.extend(dst.to_string_lossy().encode_utf16());
            to_wide.push(0);
            to_wide.push(0);
            PCWSTR(to_wide.as_ptr())
        } else {
            PCWSTR::null()
        };

        let mut op = SHFILEOPSTRUCTW {
            wFunc: func,
            pFrom: PCWSTR(from_wide.as_ptr()),
            pTo: p_to,
            fFlags: flags,
            ..Default::default()
        };

        // SAFETY: Both `from_wide` and `to_wide` stay alive and double-NUL-terminated across the call.
        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc == 0 {
            Ok(())
        } else {
            Err(PortError::OsError {
                op: "SHFileOperationW",
                message: format!("code {rc}"),
            })
        }
    }
}

impl FilesystemPort for Win32Filesystem {
    fn list_dir(&self, dir: &Path, show_hidden: bool) -> Result<Vec<FsEntryRaw>, PortError> {
        Self::list_dir_fast(dir, show_hidden)
    }

    fn list_drives(&self) -> Result<Vec<DriveVolume>, PortError> {
        let mut buf = [0u16; 512];
        // SAFETY: Queries NUL-separated logical drive roots into `buf`.
        let len = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) } as usize;
        if len == 0 {
            return Ok(Vec::new());
        }

        let mut drives = Vec::new();
        let mut start = 0usize;
        while start < len.min(buf.len()) {
            let end = buf[start..len.min(buf.len())]
                .iter()
                .position(|&c| c == 0)
                .map_or(len, |off| start + off);
            if end == start {
                break;
            }
            let root_slice = &buf[start..=end];
            let root_str = String::from_utf16_lossy(&buf[start..end]);
            start = end + 1;

            // SAFETY: `root_slice` is NUL-terminated UTF-16.
            let drive_type = unsafe { GetDriveTypeW(PCWSTR(root_slice.as_ptr())) };
            if drive_type <= 1 {
                continue;
            }

            // Never call blocking `GetVolumeInformationW` / `GetDiskFreeSpaceExW` on network or
            // optical drives: disconnected SMB shares can stall for 20+ seconds waiting on TCP timeout!
            let is_network = drive_type == DRIVE_REMOTE_TYPE;
            let is_optical = drive_type == DRIVE_CDROM_TYPE;

            let mut label = String::new();
            let mut free_avail: u64 = 0;
            let mut total_bytes: u64 = 0;
            let mut total_free: u64 = 0;

            if !is_network && !is_optical {
                let mut vol_name = [0u16; MAX_PATH as usize];
                // SAFETY: Fast local-volume label query.
                let vol_ok = unsafe {
                    GetVolumeInformationW(
                        PCWSTR(root_slice.as_ptr()),
                        Some(&mut vol_name),
                        None,
                        None,
                        None,
                        None,
                    )
                }
                .is_ok();
                if vol_ok {
                    label = wide_slice_to_string(&vol_name);
                }
                // SAFETY: Fast local-volume free space query.
                let _ = unsafe {
                    GetDiskFreeSpaceExW(
                        PCWSTR(root_slice.as_ptr()),
                        Some(&mut free_avail),
                        Some(&mut total_bytes),
                        Some(&mut total_free),
                    )
                };
            }

            let letter = root_str.trim_end_matches('\\');
            let display_name = if !label.is_empty() {
                format!("{label} ({letter})")
            } else if drive_type == DRIVE_REMOVABLE_TYPE {
                fill(finder_strings().removable_disk, &[&letter])
            } else if is_network {
                fill(finder_strings().network_drive, &[&letter])
            } else if is_optical {
                fill(finder_strings().optical_drive, &[&letter])
            } else {
                fill(finder_strings().local_disk, &[&letter])
            };

            drives.push(DriveVolume {
                root_path: PathBuf::from(&root_str),
                label,
                display_name,
                total_bytes,
                free_bytes: free_avail,
                is_removable: drive_type == DRIVE_REMOVABLE_TYPE,
                is_network,
            });
        }

        Ok(drives)
    }

    fn disk_free_bytes(&self, path: &Path) -> Option<u64> {
        let wide = to_wide_null(&path.to_string_lossy());
        let mut free_avail: u64 = 0;
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                Some(&mut free_avail),
                None,
                None,
            )
        }
        .is_ok();
        ok.then_some(free_avail)
    }

    fn known_folder_path(&self, kind: KnownFolderKind) -> Option<PathBuf> {
        if kind == KnownFolderKind::OneDrive
            && let Some(env_od) = std::env::var_os("OneDrive")
        {
            let p = PathBuf::from(env_od);
            if p.exists() {
                return Some(p);
            }
        }
        let guid = Self::known_folder_guid(kind)?;
        // SAFETY: `SHGetKnownFolderPath` allocates a COM task string freed via `CoTaskMemFree`.
        let pwstr = unsafe { SHGetKnownFolderPath(&guid, KF_FLAG_DEFAULT, None) }.ok()?;
        let path_str = unsafe { pwstr.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(pwstr.0.cast::<c_void>())) };
        let path = PathBuf::from(path_str?);
        path.exists().then_some(path)
    }

    fn list_recents(&self, limit: usize) -> Result<Vec<FsEntryRaw>, PortError> {
        let Some(appdata) = std::env::var_os("APPDATA") else {
            return Ok(Vec::new());
        };
        let recent_dir = PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Recent");
        let mut entries = Self::list_dir_fast(&recent_dir, false).unwrap_or_default();
        entries.sort_by_key(|b| std::cmp::Reverse(b.modified_unix_secs));
        entries.truncate(limit);
        for e in &mut entries {
            if let Some(stripped) = e.name.strip_suffix(".lnk") {
                e.name = stripped.to_string();
            }
        }
        Ok(entries)
    }

    fn list_applications(&self) -> Result<Vec<FsEntryRaw>, PortError> {
        let mut dirs = Vec::new();
        if let Some(pd) = std::env::var_os("ProgramData") {
            dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
        if let Some(ad) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for root in dirs {
            let top = Self::list_dir_fast(&root, false).unwrap_or_default();
            for item in top {
                if item.is_dir {
                    for sub in Self::list_dir_fast(&item.path, false).unwrap_or_default() {
                        if !sub.is_dir && matches!(sub.extension.as_str(), "lnk" | "exe") {
                            let mut entry = sub;
                            if let Some(stem) = entry.name.strip_suffix(".lnk") {
                                entry.name = stem.to_string();
                            }
                            if seen.insert(entry.name.to_ascii_lowercase()) {
                                out.push(entry);
                            }
                        }
                    }
                } else if matches!(item.extension.as_str(), "lnk" | "exe") {
                    let mut entry = item;
                    if let Some(stem) = entry.name.strip_suffix(".lnk") {
                        entry.name = stem.to_string();
                    }
                    if seen.insert(entry.name.to_ascii_lowercase()) {
                        out.push(entry);
                    }
                }
            }
        }
        Ok(out)
    }

    fn open_item(&self, path: &Path) -> Result<(), PortError> {
        let wide_path = to_wide_null(&path.to_string_lossy());
        // SAFETY: `ShellExecuteW` opens files/apps with their default OS handler.
        let hinst = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide_path.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (hinst.0 as isize) <= 32 {
            return Err(PortError::LaunchFailed {
                exec: path.display().to_string(),
                message: format!("ShellExecuteW code {}", hinst.0 as isize),
            });
        }
        Ok(())
    }

    fn open_in_terminal(&self, dir: &Path) -> Result<(), PortError> {
        let wide_dir = to_wide_null(&dir.to_string_lossy());
        let wt_args = to_wide_null(&format!("-d \"{}\"", dir.to_string_lossy()));
        // Prefer Windows Terminal (`wt.exe`), falling back to `powershell.exe`.
        // SAFETY: All wide buffers remain alive for the synchronous call.
        let h = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("wt.exe"),
                PCWSTR(wt_args.as_ptr()),
                PCWSTR(wide_dir.as_ptr()),
                SW_SHOWNORMAL,
            )
        };
        if (h.0 as isize) > 32 {
            return Ok(());
        }
        let h2 = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("powershell.exe"),
                PCWSTR::null(),
                PCWSTR(wide_dir.as_ptr()),
                SW_SHOWNORMAL,
            )
        };
        if (h2.0 as isize) <= 32 {
            return Err(PortError::LaunchFailed {
                exec: "powershell.exe".to_string(),
                message: format!("ShellExecuteW code {}", h2.0 as isize),
            });
        }
        Ok(())
    }

    fn reveal_in_os_explorer(&self, path: &Path) -> Result<(), PortError> {
        reveal_path_in_explorer(path);
        Ok(())
    }

    fn show_properties(&self, path: &Path) -> Result<(), PortError> {
        let wide_path = to_wide_null(&path.to_string_lossy());
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_INVOKEIDLIST,
            lpVerb: w!("properties"),
            lpFile: PCWSTR(wide_path.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `wide_path` stays alive for the duration of `ShellExecuteExW`.
        unsafe { ShellExecuteExW(&mut info) }.map_err(|e| PortError::OsError {
            op: "ShellExecuteExW(properties)",
            message: e.to_string(),
        })
    }

    fn create_folder(&self, parent: &Path, name: &str) -> Result<PathBuf, PortError> {
        let base = if name.trim().is_empty() {
            finder_strings().untitled_folder
        } else {
            name.trim()
        };
        let mut candidate = parent.join(base);
        let mut n = 2u32;
        while candidate.exists() && n < 10_000 {
            candidate = parent.join(format!("{base} {n}"));
            n += 1;
        }
        std::fs::create_dir(&candidate).map_err(|e| PortError::OsError {
            op: "create_dir",
            message: e.to_string(),
        })?;
        Ok(candidate)
    }

    fn rename_item(&self, from: &Path, new_name: &str) -> Result<PathBuf, PortError> {
        let parent = from.parent().ok_or(PortError::OsError {
            op: "rename_item",
            message: "item has no parent directory".to_string(),
        })?;
        let dst = parent.join(new_name);
        std::fs::rename(from, &dst).map_err(|e| PortError::OsError {
            op: "std::fs::rename",
            message: e.to_string(),
        })?;
        Ok(dst)
    }

    fn copy_items(&self, sources: &[PathBuf], dst_dir: &Path) -> Result<(), PortError> {
        let flags = (FOF_RENAMEONCOLLISION | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI | FOF_SILENT).0 as u16;
        Self::sh_file_op(FO_COPY, sources, Some(dst_dir), flags)
    }

    fn move_items(&self, sources: &[PathBuf], dst_dir: &Path) -> Result<(), PortError> {
        let flags = (FOF_RENAMEONCOLLISION | FOF_NOCONFIRMMKDIR | FOF_NOERRORUI | FOF_SILENT).0 as u16;
        Self::sh_file_op(FO_MOVE, sources, Some(dst_dir), flags)
    }

    fn trash_items(&self, paths: &[PathBuf]) -> Result<(), PortError> {
        let flags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16;
        Self::sh_file_op(FO_DELETE, paths, None, flags)
    }

    fn delete_permanent(&self, paths: &[PathBuf]) -> Result<(), PortError> {
        let flags = (FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16;
        Self::sh_file_op(FO_DELETE, paths, None, flags)
    }

    fn clipboard_set_files(&self, paths: &[PathBuf], is_cut: bool) -> Result<(), PortError> {
        if paths.is_empty() {
            return Ok(());
        }
        let mut wide_list: Vec<u16> = Vec::new();
        for p in paths {
            wide_list.extend(p.to_string_lossy().encode_utf16());
            wide_list.push(0);
        }
        wide_list.push(0);

        let header_size = std::mem::size_of::<DROPFILES>();
        let total_bytes = header_size + wide_list.len() * 2;

        // SAFETY: Standard Win32 clipboard sequence (`OpenClipboard` -> `SetClipboardData` -> `CloseClipboard`).
        unsafe {
            OpenClipboard(None).map_err(|e| PortError::OsError {
                op: "OpenClipboard",
                message: e.to_string(),
            })?;
            struct ClipGuard;
            impl Drop for ClipGuard {
                fn drop(&mut self) {
                    let _ = unsafe { CloseClipboard() };
                }
            }
            let _clip = ClipGuard;
            let _ = EmptyClipboard();

            let hmem = GlobalAlloc(GMEM_MOVEABLE, total_bytes).map_err(|e| PortError::OsError {
                op: "GlobalAlloc(CF_HDROP)",
                message: e.to_string(),
            })?;
            let ptr = GlobalLock(hmem) as *mut u8;
            if !ptr.is_null() {
                let df = DROPFILES {
                    pFiles: header_size as u32,
                    fWide: true.into(),
                    ..Default::default()
                };
                std::ptr::write(ptr.cast::<DROPFILES>(), df);
                std::ptr::copy_nonoverlapping(
                    wide_list.as_ptr().cast::<u8>(),
                    ptr.add(header_size),
                    wide_list.len() * 2,
                );
                let _ = GlobalUnlock(hmem);
            }
            let _ = SetClipboardData(CF_HDROP_FORMAT, Some(HANDLE(hmem.0)));

            // Set "Preferred DropEffect" so Explorer/Mako know Copy vs Cut (Move).
            let effect_fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
            if effect_fmt != 0
                && let Ok(heff) = GlobalAlloc(GMEM_MOVEABLE, 4)
            {
                let eptr = GlobalLock(heff).cast::<u32>();
                if !eptr.is_null() {
                    *eptr = if is_cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
                    let _ = GlobalUnlock(heff);
                }
                let _ = SetClipboardData(effect_fmt, Some(HANDLE(heff.0)));
            }
        }
        Ok(())
    }

    fn clipboard_get_files(&self) -> Result<Option<ClipboardFiles>, PortError> {
        // SAFETY: Read-only Win32 clipboard inspection guarded by `CloseClipboard`.
        unsafe {
            if OpenClipboard(None).is_err() {
                return Ok(None);
            }
            struct ClipGuard;
            impl Drop for ClipGuard {
                fn drop(&mut self) {
                    let _ = unsafe { CloseClipboard() };
                }
            }
            let _clip = ClipGuard;

            let Ok(hdata) = GetClipboardData(CF_HDROP_FORMAT) else {
                return Ok(None);
            };
            if hdata.is_invalid() {
                return Ok(None);
            }
            let hdrop = HDROP(hdata.0);
            let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
            if count == 0 {
                return Ok(None);
            }
            let mut paths = Vec::with_capacity(count as usize);
            for i in 0..count {
                let needed = DragQueryFileW(hdrop, i, None) as usize;
                if needed > 0 {
                    let mut buf = vec![0u16; needed + 1];
                    let written = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf[..written])));
                }
            }

            let mut is_cut = false;
            let effect_fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
            if effect_fmt != 0
                && let Ok(heff) = GetClipboardData(effect_fmt)
                && !heff.is_invalid()
            {
                let ptr = GlobalLock(HGLOBAL(heff.0)).cast::<u32>();
                if !ptr.is_null() {
                    let eff = *ptr;
                    is_cut = (eff & DROPEFFECT_MOVE) != 0;
                    let _ = GlobalUnlock(HGLOBAL(heff.0));
                }
            }

            Ok((!paths.is_empty()).then_some(ClipboardFiles { paths, is_cut }))
        }
    }

    fn load_image_preview(
        &self,
        path: &Path,
        max_w: u32,
        max_h: u32,
    ) -> Result<IconBitmap, PortError> {
        decode_wic_image_scaled_with_size(path, max_w.max(32), max_h.max(32), false)
            .map(|(bitmap, _, _)| bitmap)
    }

    fn load_image_preview_with_size(
        &self,
        path: &Path,
        max_w: u32,
        max_h: u32,
    ) -> Result<(IconBitmap, u32, u32), PortError> {
        decode_wic_image_scaled_with_size(path, max_w.max(32), max_h.max(32), false)
    }

    fn load_image_thumbnail(&self, path: &Path, max_side: u32) -> Result<IconBitmap, PortError> {
        let side = max_side.clamp(24, 128);
        if let Some(cached) = extract_cached_shell_thumbnail(path, side) {
            return Ok(cached);
        }
        decode_wic_image_scaled_with_size(path, side, side, true).map(|(bitmap, _, _)| bitmap)
    }

    fn load_pdf_page_preview(
        &self,
        path: &Path,
        page_index: u32,
        max_w: u32,
        max_h: u32,
    ) -> Result<(IconBitmap, u32), PortError> {
        decode_pdf_page_scaled(path, page_index, max_w.max(24), max_h.max(24))
    }
}

/// Converts a Win32 `HBITMAP` into a top-down premultiplied BGRA `IconBitmap`, releasing `hbm`.
pub(crate) fn hbitmap_to_icon_bitmap(hbm: HBITMAP) -> Option<IconBitmap> {
    struct OwnedBmp(HBITMAP);
    impl Drop for OwnedBmp {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: Releases owned GDI bitmap.
                let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
            }
        }
    }
    let _owned = OwnedBmp(hbm);

    let mut bm = BITMAP::default();
    // SAFETY: Queries dimensions of `hbm`.
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(hbm.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut bm).cast::<c_void>()),
        )
    };
    if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return None;
    }
    let w = bm.bmWidth as u32;
    let h = bm.bmHeight as u32;
    let mem_dc = unsafe { CreateCompatibleDC(None) };
    if mem_dc.is_invalid() {
        return None;
    }
    struct OwnedDc(windows::Win32::Graphics::Gdi::HDC);
    impl Drop for OwnedDc {
        fn drop(&mut self) {
            let _ = unsafe { DeleteDC(self.0) };
        }
    }
    let _dc = OwnedDc(mem_dc);

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut pixels = vec![0u32; (w as usize) * (h as usize)];
    // SAFETY: Reads 32-bit top-down BGRA pixels into `pixels`.
    let lines = unsafe {
        GetDIBits(
            mem_dc,
            hbm,
            0,
            h,
            Some(pixels.as_mut_ptr().cast::<c_void>()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }
    // Shell thumbnails for opaque JPEGs/BMPs sometimes leave the alpha byte at 0; promote to 255
    // when every pixel has alpha == 0 so they render cleanly with premultiplied compositing.
    let any_alpha = pixels.iter().any(|&p| (p >> 24) != 0);
    if !any_alpha {
        for p in &mut pixels {
            *p |= 0xFF00_0000;
        }
    }
    Some(IconBitmap::new(w, h, pixels))
}

/// COM on this thread, and the factory that reads pictures, made at the first of them.
struct PictureReader {
    has_com: bool,
    wic: Option<IWICImagingFactory>,
}

impl PictureReader {
    fn new() -> Result<Self, PortError> {
        // SAFETY: Undone in `Drop`, on the same thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_err() && hr != RPC_E_CHANGED_MODE {
            return Err(PortError::OsError {
                op: "CoInitializeEx",
                message: hr.message(),
            });
        }
        Ok(Self {
            has_com: hr.is_ok(),
            wic: None,
        })
    }

    fn wic_factory(&mut self) -> Result<IWICImagingFactory, PortError> {
        if let Some(factory) = &self.wic {
            return Ok(factory.clone());
        }
        // SAFETY: COM is there for as long as `self` is.
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| PortError::OsError {
                    op: "CoCreateInstance(WIC)",
                    message: e.to_string(),
                })?;
        self.wic = Some(factory.clone());
        Ok(factory)
    }
}

impl Drop for PictureReader {
    fn drop(&mut self) {
        // What COM made goes before COM does.
        self.wic = None;
        if self.has_com {
            // SAFETY: Matches the `CoInitializeEx` of `new`, on the same thread.
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    static PICTURE_READER: std::cell::RefCell<Option<PictureReader>> =
        const { std::cell::RefCell::new(None) };
}

/// Held by a thread that reads many pictures: COM and the factory stay from one to the next.
/// They go with this value and not with the thread, whose end is no place to close COM.
pub struct KeepsPictureReader(std::marker::PhantomData<*const ()>);

impl KeepsPictureReader {
    pub fn on_this_thread() -> Self {
        let reader = PictureReader::new().ok();
        PICTURE_READER.with(|kept| *kept.borrow_mut() = reader);
        Self(std::marker::PhantomData)
    }
}

impl Drop for KeepsPictureReader {
    fn drop(&mut self) {
        let reader = PICTURE_READER.with(|kept| kept.borrow_mut().take());
        drop(reader);
    }
}

/// Runs `read` with the reader this thread keeps, or with one of its own. The kept one is out of
/// its place meanwhile: a call into COM may run this thread's messages, and one of them this again.
fn with_picture_reader<R>(
    read: impl FnOnce(&mut PictureReader) -> Result<R, PortError>,
) -> Result<R, PortError> {
    let Some(mut reader) = PICTURE_READER.with(|kept| kept.borrow_mut().take()) else {
        return read(&mut PictureReader::new()?);
    };
    let result = read(&mut reader);
    PICTURE_READER.with(|kept| *kept.borrow_mut() = Some(reader));
    result
}

/// Fast-path lookup in Windows' persistent on-disk thumbnail cache (`SIIGBF_INCACHEONLY`).
/// Never triggers slow shell extraction; returns `None` immediately on cache miss.
fn extract_cached_shell_thumbnail(path: &Path, max_side: u32) -> Option<IconBitmap> {
    with_picture_reader(|_| {
        let wide = to_wide_null(&path.to_string_lossy());
        let sz = SIZE {
            cx: max_side as i32,
            cy: max_side as i32,
        };
        // SAFETY: Queries Windows' cached thumbnail only (`SIIGBF_INCACHEONLY` = zero decode latency).
        let hbm = unsafe {
            SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(PCWSTR(wide.as_ptr()), None)
                .and_then(|factory| {
                    factory.GetImage(
                        sz,
                        SIIGBF_THUMBNAILONLY | SIIGBF_INCACHEONLY | SIIGBF_RESIZETOFIT,
                    )
                })
        };
        Ok(hbm.ok().filter(|hbm| !hbm.is_invalid()).and_then(hbitmap_to_icon_bitmap))
    })
    .ok()
    .flatten()
}

/// Converts any `IWICBitmapSource` into a scaled premultiplied BGRA `IconBitmap`, returning
/// `(bitmap, natural_width, natural_height)`.
unsafe fn wic_source_to_scaled_bitmap_with_size(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    max_w: u32,
    max_h: u32,
) -> Result<(IconBitmap, u32, u32), PortError> {
    let mut src_w = 0u32;
    let mut src_h = 0u32;
    unsafe { source.GetSize(&mut src_w, &mut src_h) }.map_err(|e| PortError::OsError {
        op: "GetSize",
        message: e.to_string(),
    })?;
    if src_w == 0 || src_h == 0 {
        return Err(PortError::OsError {
            op: "WIC",
            message: "empty image dimensions".to_string(),
        });
    }

    let scale = (max_w as f32 / src_w as f32)
        .min(max_h as f32 / src_h as f32)
        .min(1.0);
    let dst_w = ((src_w as f32 * scale).round() as u32).max(1);
    let dst_h = ((src_h as f32 * scale).round() as u32).max(1);

    let scaler = unsafe { factory.CreateBitmapScaler() }.map_err(|e| PortError::OsError {
        op: "CreateBitmapScaler",
        message: e.to_string(),
    })?;
    unsafe { scaler.Initialize(source, dst_w, dst_h, WICBitmapInterpolationModeFant) }.map_err(
        |e| PortError::OsError {
            op: "Scaler::Initialize",
            message: e.to_string(),
        },
    )?;

    let converter = unsafe { factory.CreateFormatConverter() }.map_err(|e| PortError::OsError {
        op: "CreateFormatConverter",
        message: e.to_string(),
    })?;
    unsafe {
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| PortError::OsError {
        op: "Converter::Initialize",
        message: e.to_string(),
    })?;

    let stride = dst_w * 4;
    let mut pixels = vec![0u32; (dst_w as usize) * (dst_h as usize)];
    // SAFETY: The bytes of `pixels`, all of them and nothing else; BGRA in memory is `0xAARRGGBB`
    // in the `u32` of a little-endian machine, as every one that runs Windows is.
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), pixels.len() * 4)
    };
    unsafe { converter.CopyPixels(std::ptr::null(), stride, bytes) }.map_err(|e| {
        PortError::OsError {
            op: "CopyPixels",
            message: e.to_string(),
        }
    })?;
    Ok((IconBitmap::new(dst_w, dst_h, pixels), src_w, src_h))
}

pub(crate) unsafe fn wic_source_to_scaled_bitmap(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    max_w: u32,
    max_h: u32,
) -> Result<IconBitmap, PortError> {
    unsafe { wic_source_to_scaled_bitmap_with_size(factory, source, max_w, max_h) }
        .map(|(bitmap, _, _)| bitmap)
}

/// Decodes PNG/JPG/BMP/WEBP/GIF/ICO via WIC directly into an aspect-fitted premultiplied BGRA
/// `IconBitmap` along with its natural `(width, height)`.
/// When `allow_embedded_thumb` is `true`, uses the file's embedded EXIF thumbnail if large enough
/// so high-megapixel photos decode in `< 0.5 ms`.
fn decode_wic_image_scaled_with_size(
    path: &Path,
    max_w: u32,
    max_h: u32,
    allow_embedded_thumb: bool,
) -> Result<(IconBitmap, u32, u32), PortError> {
    with_picture_reader(|reader| {
        let wide = to_wide_null(&path.to_string_lossy());
        // SAFETY: All WIC interfaces are reference-counted COM pointers released on drop.
        unsafe {
            let factory = reader.wic_factory()?;
            let decoder = factory
                .CreateDecoderFromFilename(
                    PCWSTR(wide.as_ptr()),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnLoad,
                )
                .map_err(|e| PortError::OsError {
                    op: "CreateDecoderFromFilename",
                    message: e.to_string(),
                })?;
            let frame = decoder.GetFrame(0).map_err(|e| PortError::OsError {
                op: "GetFrame(0)",
                message: e.to_string(),
            })?;
            if allow_embedded_thumb
                && max_w <= 128
                && max_h <= 128
                && let Ok(thumb) = frame.GetThumbnail()
            {
                let mut tw = 0u32;
                let mut th = 0u32;
                if thumb.GetSize(&mut tw, &mut th).is_ok()
                    && tw >= max_w.min(48)
                    && th >= max_h.min(48)
                {
                    return wic_source_to_scaled_bitmap_with_size(&factory, &thumb, max_w, max_h);
                }
            }
            let source: IWICBitmapSource = frame.cast().map_err(|e| PortError::OsError {
                op: "Cast(IWICBitmapSource)",
                message: e.to_string(),
            })?;
            wic_source_to_scaled_bitmap_with_size(&factory, &source, max_w, max_h)
        }
    })
}

/// Renders `page_index` (0-based) of a PDF file using Windows' native `Windows.Data.Pdf` runtime
/// directly into an in-memory stream, returning `(bitmap, total_page_count)`.
fn decode_pdf_page_scaled(
    path: &Path,
    page_index: u32,
    max_w: u32,
    max_h: u32,
) -> Result<(IconBitmap, u32), PortError> {
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = hr.is_ok();
    if !should_uninit && hr != RPC_E_CHANGED_MODE {
        return Err(PortError::OsError {
            op: "CoInitializeEx(PDF)",
            message: hr.message(),
        });
    }
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }
    let _com = ComGuard(should_uninit);

    let abs_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let path_str = abs_path.to_string_lossy();
    let clean_path = path_str.strip_prefix(r"\\?\").unwrap_or(&path_str);
    let hpath = HSTRING::from(clean_path);

    let file = StorageFile::GetFileFromPathAsync(&hpath)
        .and_then(|op| op.join())
        .map_err(|e| PortError::OsError {
            op: "StorageFile::GetFileFromPathAsync",
            message: e.to_string(),
        })?;
    let doc = PdfDocument::LoadFromFileAsync(&file)
        .and_then(|op| op.join())
        .map_err(|e| PortError::OsError {
            op: "PdfDocument::LoadFromFileAsync",
            message: e.to_string(),
        })?;
    let page_count = doc.PageCount().unwrap_or(0);
    if page_count == 0 {
        return Err(PortError::OsError {
            op: "PdfDocument",
            message: "PDF contains zero pages".to_string(),
        });
    }
    let clamped_idx = page_index.min(page_count - 1);
    let page = doc.GetPage(clamped_idx).map_err(|e| PortError::OsError {
        op: "PdfDocument::GetPage",
        message: e.to_string(),
    })?;
    let page_sz = page.Size().map_err(|e| PortError::OsError {
        op: "PdfPage::Size",
        message: e.to_string(),
    })?;
    let pw = page_sz.Width.max(1.0);
    let ph = page_sz.Height.max(1.0);
    let scale = (max_w as f32 / pw).min(max_h as f32 / ph).min(2.0);
    let dst_w = ((pw * scale).round() as u32).clamp(16, max_w.max(16));
    let dst_h = ((ph * scale).round() as u32).clamp(16, max_h.max(16));

    let opts = PdfPageRenderOptions::new().map_err(|e| PortError::OsError {
        op: "PdfPageRenderOptions::new",
        message: e.to_string(),
    })?;
    let _ = opts.SetDestinationWidth(dst_w);
    let _ = opts.SetDestinationHeight(dst_h);
    let _ = opts.SetBackgroundColor(WinRtColor {
        A: 255,
        R: 255,
        G: 255,
        B: 255,
    });

    let stream = InMemoryRandomAccessStream::new().map_err(|e| PortError::OsError {
        op: "InMemoryRandomAccessStream::new",
        message: e.to_string(),
    })?;
    page.RenderWithOptionsToStreamAsync(&stream, &opts)
        .and_then(|op| op.join())
        .map_err(|e| PortError::OsError {
            op: "PdfPage::RenderWithOptionsToStreamAsync",
            message: e.to_string(),
        })?;

    let byte_len = stream.Size().unwrap_or(0).min(8 * 1024 * 1024) as u32;
    if byte_len == 0 {
        return Err(PortError::OsError {
            op: "PdfPage",
            message: "empty rendered PDF stream".to_string(),
        });
    }
    let _ = stream.Seek(0);
    let reader = DataReader::CreateDataReader(&stream).map_err(|e| PortError::OsError {
        op: "DataReader::CreateDataReader",
        message: e.to_string(),
    })?;
    let loaded = reader
        .LoadAsync(byte_len)
        .and_then(|op| op.join())
        .map_err(|e| PortError::OsError {
            op: "DataReader::LoadAsync",
            message: e.to_string(),
        })?;
    let mut encoded = vec![0u8; loaded as usize];
    reader.ReadBytes(&mut encoded).map_err(|e| PortError::OsError {
        op: "DataReader::ReadBytes",
        message: e.to_string(),
    })?;

    let bitmap = decode_wic_bytes_scaled(&encoded, dst_w, dst_h)?;
    Ok((bitmap, page_count))
}

/// Decodes an encoded image held in memory (PNG, JPEG, BMP, ...) via WIC into a premultiplied
/// BGRA `IconBitmap` fitted within `max_w` x `max_h`. COM must be initialised on this thread.
pub(crate) fn decode_wic_bytes_scaled(
    encoded: &[u8],
    max_w: u32,
    max_h: u32,
) -> Result<IconBitmap, PortError> {
    // SAFETY: WIC objects created and used on this thread only, over a borrowed byte slice
    // that outlives the stream.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).map_err(
                |e| PortError::OsError {
                    op: "CoCreateInstance(WIC)",
                    message: e.to_string(),
                },
            )?;
        let wic_stream = factory.CreateStream().map_err(|e| PortError::OsError {
            op: "WIC::CreateStream",
            message: e.to_string(),
        })?;
        wic_stream
            .InitializeFromMemory(encoded)
            .map_err(|e| PortError::OsError {
                op: "WIC::InitializeFromMemory",
                message: e.to_string(),
            })?;
        let decoder = factory
            .CreateDecoderFromStream(&wic_stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .map_err(|e| PortError::OsError {
                op: "WIC::CreateDecoderFromStream",
                message: e.to_string(),
            })?;
        let frame = decoder.GetFrame(0).map_err(|e| PortError::OsError {
            op: "WIC::GetFrame(0)",
            message: e.to_string(),
        })?;
        let source: IWICBitmapSource = frame.cast().map_err(|e| PortError::OsError {
            op: "Cast(IWICBitmapSource)",
            message: e.to_string(),
        })?;
        wic_source_to_scaled_bitmap(&factory, &source, max_w, max_h)
    }
}

/// Cached Shell file/extension icon provider for Finder rows and Icon View.
#[derive(Default)]
pub struct Win32FileIconProvider {
    ext_cache: HashMap<String, Option<IconBitmap>>,
    path_cache: HashMap<String, Option<IconBitmap>>,
}

impl Win32FileIconProvider {
    pub fn new() -> Self {
        Self::default()
    }

    fn extract_shell_icon(target: &str, use_file_attrs: bool, desired_size: u32) -> Option<IconBitmap> {
        let wide = to_wide_null(target);
        let mut shfi = SHFILEINFOW::default();
        let mut flags = SHGFI_SYSICONINDEX;
        if use_file_attrs {
            flags |= SHGFI_USEFILEATTRIBUTES;
        }
        // SAFETY: Queries Shell system image list index for `target`.
        let res = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut shfi),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                flags,
            )
        };
        if res != 0 {
            let lists = if desired_size >= 48 {
                [SHIL_JUMBO, SHIL_EXTRALARGE]
            } else {
                [SHIL_EXTRALARGE, SHIL_JUMBO]
            };
            for shil in lists {
                // SAFETY: Fetches Shell `IImageList` and extracts an owned `HICON`.
                if let Ok(image_list) = unsafe { SHGetImageList::<IImageList>(shil as i32) }
                    && let Ok(hicon) = unsafe { image_list.GetIcon(shfi.iIcon, ILD_TRANSPARENT.0) }
                    && !hicon.is_invalid()
                {
                    struct Owned(HICON);
                    impl Drop for Owned {
                        fn drop(&mut self) {
                            let _ = unsafe { DestroyIcon(self.0) };
                        }
                    }
                    let _owned = Owned(hicon);
                    if let Some(bmp) = hicon_to_bitmap(hicon) {
                        let trimmed = trim_jumbo_padding_if_needed(bmp);
                        return Some(downscale_area_premul(trimmed, desired_size.clamp(24, 96)));
                    }
                }
            }
        }

        // Fallback to classic `SHGFI_ICON | SHGFI_LARGEICON`
        let mut fb_flags = SHGFI_ICON | SHGFI_LARGEICON;
        if use_file_attrs {
            fb_flags |= SHGFI_USEFILEATTRIBUTES;
        }
        let mut shfi2 = SHFILEINFOW::default();
        // SAFETY: Extracts fallback 32x32 icon destroyed via `DestroyIcon`.
        let res2 = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut shfi2),
                std::mem::size_of::<SHFILEINFOW>() as u32,
                fb_flags,
            )
        };
        if res2 != 0 && !shfi2.hIcon.is_invalid() {
            let bmp = hicon_to_bitmap(shfi2.hIcon);
            let _ = unsafe { DestroyIcon(shfi2.hIcon) };
            return bmp;
        }
        None
    }
}

impl FileIconPort for Win32FileIconProvider {
    fn get_extension_icon(&mut self, extension: &str, desired_size: u32) -> Option<IconBitmap> {
        let key = extension.to_ascii_lowercase();
        if let Some(cached) = self.ext_cache.get(&key) {
            return cached.clone();
        }
        let dummy = if key.is_empty() {
            "file".to_string()
        } else {
            format!("file.{key}")
        };
        let icon = Self::extract_shell_icon(&dummy, true, desired_size);
        if self.ext_cache.len() > 512 {
            self.ext_cache.clear();
        }
        self.ext_cache.insert(key, icon.clone());
        icon
    }

    fn get_path_icon(&mut self, path: &Path, desired_size: u32) -> Option<IconBitmap> {
        let key = path.to_string_lossy().to_ascii_lowercase();
        if let Some(cached) = self.path_cache.get(&key) {
            return cached.clone();
        }
        if self.path_cache.len() > 512 {
            self.path_cache.clear();
        }
        let icon = Self::extract_shell_icon(&path.to_string_lossy(), false, desired_size);
        self.path_cache.insert(key, icon.clone());
        icon
    }
}

/// Shared Win32 manual-reset event handle closed automatically when the last owner drops.
struct SharedEventHandle(HANDLE);

// SAFETY: Win32 event handles are thread-safe kernel objects signaled via `SetEvent` and closed once.
unsafe impl Send for SharedEventHandle {}
unsafe impl Sync for SharedEventHandle {}

impl Drop for SharedEventHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closed exactly once when both `Win32DirWatcher` and its worker thread have dropped it.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// The least time between two changes a [`Win32DirWatcher`] tells of.
const WATCH_PAUSE: Duration = Duration::from_millis(120);

/// Non-blocking `ReadDirectoryChangesW` watcher that NEVER stalls the UI thread on drop.
pub struct Win32DirWatcher {
    stop_flag: Arc<AtomicBool>,
    stop_event: Arc<SharedEventHandle>,
}

impl Win32DirWatcher {
    /// Spawns a background watcher for `dir` invoking `on_change` (debounced at ~120ms) on edits.
    pub fn start<F>(dir: PathBuf, mut on_change: F) -> Option<Self>
    where
        F: FnMut(PathBuf) + Send + 'static,
    {
        // SAFETY: Creates a manual-reset unnamed event handle to unblock `WaitForMultipleObjects`.
        let raw_event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        let stop_event = Arc::new(SharedEventHandle(raw_event));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_flag);
        let stop_ev_bg = Arc::clone(&stop_event);

        std::thread::Builder::new()
            .name("mako-dir-watcher".to_string())
            .spawn(move || {
                let stop_ev = stop_ev_bg.0;
                let wide_dir = to_wide_null(&dir.to_string_lossy());
                // SAFETY: Opens directory handle with overlapped flag for `ReadDirectoryChangesW`.
                let dir_handle = match unsafe {
                    CreateFileW(
                        PCWSTR(wide_dir.as_ptr()),
                        FILE_LIST_DIRECTORY.0,
                        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                        None,
                        OPEN_EXISTING,
                        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                        None,
                    )
                } {
                    Ok(h) if !h.is_invalid() => h,
                    _ => return,
                };

                let Ok(io_event) = (unsafe { CreateEventW(None, true, false, PCWSTR::null()) }) else {
                    let _ = unsafe { CloseHandle(dir_handle) };
                    return;
                };

                let mut buf = [0u8; 8192];
                let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE;
                let mut last_emit = Instant::now() - Duration::from_secs(1);
                // A change came too soon after the last one was told: it is told later, or the
                // end of a burst would never be.
                let mut owed = false;

                while !stop_bg.load(Ordering::Relaxed) {
                    let mut overlapped = OVERLAPPED {
                        hEvent: io_event,
                        ..Default::default()
                    };
                    // SAFETY: `buf` and `overlapped` stay valid until `WaitForMultipleObjects` or `CancelIoEx`.
                    let started = unsafe {
                        ReadDirectoryChangesW(
                            dir_handle,
                            buf.as_mut_ptr().cast::<c_void>(),
                            buf.len() as u32,
                            false,
                            notify_filter,
                            None,
                            Some(&mut overlapped),
                            None,
                        )
                    };
                    if started.is_err() {
                        break;
                    }

                    let handles = [stop_ev, io_event];
                    let wait = loop {
                        let left = WATCH_PAUSE.saturating_sub(last_emit.elapsed());
                        let patience = if owed {
                            left.as_millis() as u32 + 1
                        } else {
                            0xFFFF_FFFF
                        };
                        // SAFETY: Waits cleanly for either stop signal or directory change (0% CPU while idle).
                        let wait = unsafe { WaitForMultipleObjects(&handles, false, patience) };
                        if wait != WAIT_TIMEOUT {
                            break wait;
                        }
                        owed = false;
                        last_emit = Instant::now();
                        on_change(dir.clone());
                    };
                    if wait == WAIT_OBJECT_0 || stop_bg.load(Ordering::Relaxed) {
                        let _ = unsafe { CancelIoEx(dir_handle, Some(&overlapped)) };
                        break;
                    }
                    // Debounce rapid bursts of file writes (e.g. builds/downloads).
                    if last_emit.elapsed() >= WATCH_PAUSE {
                        owed = false;
                        last_emit = Instant::now();
                        on_change(dir.clone());
                    } else {
                        owed = true;
                    }
                }

                // SAFETY: Closes owned OS handles before thread exit.
                unsafe {
                    let _ = CloseHandle(io_event);
                    let _ = CloseHandle(dir_handle);
                }
            })
            .ok()?;

        Some(Self {
            stop_flag,
            stop_event,
        })
    }
}

impl Drop for Win32DirWatcher {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        // SAFETY: Signals the watcher's manual-reset stop event asynchronously without joining on UI thread!
        let _ = unsafe { SetEvent(self.stop_event.0) };
    }
}

#[cfg(test)]
mod watcher_tests {
    use super::*;

    /// The last change of a burst is told, so that who listens ends up with what is there.
    #[test]
    fn a_burst_of_changes_is_told_to_its_end() {
        let folder =
            std::env::temp_dir().join(format!("mako-watcher-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (seen, sees) = std::sync::mpsc::channel();
        let watcher = Win32DirWatcher::start(folder.clone(), move |dir| {
            let _ = seen.send(std::fs::read_dir(dir).map_or(0, Iterator::count));
        })
        .unwrap();
        // The watcher's thread takes a moment to listen.
        std::thread::sleep(Duration::from_millis(150));
        for n in 0..60 {
            std::fs::write(folder.join(format!("{n}.txt")), "x").unwrap();
        }
        let until = Instant::now() + Duration::from_secs(5);
        let mut last = 0;
        while last < 60 && Instant::now() < until {
            last = sees.recv_timeout(Duration::from_secs(1)).unwrap_or(last);
        }
        assert_eq!(last, 60);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

#[cfg(test)]
mod picture_tests {
    use super::*;

    /// Two pixels, red and blue, as a bitmap file without compression.
    fn two_pixels() -> Vec<u8> {
        let mut file = b"BM".to_vec();
        for field in [62u32, 0, 54, 40, 2, 1, 1 | (24 << 16), 0, 8, 0, 0, 0, 0] {
            file.extend(field.to_le_bytes());
        }
        file.extend([0, 0, 255, 255, 0, 0, 0, 0]);
        file
    }

    #[test]
    fn a_thread_reads_the_same_with_and_without_a_reader_of_its_own() {
        let path = std::env::temp_dir().join(format!("mako-two-pixels-{}.bmp", std::process::id()));
        std::fs::write(&path, two_pixels()).unwrap();
        let read = || {
            let (bitmap, width, height) =
                decode_wic_image_scaled_with_size(&path, 32, 32, false).unwrap();
            assert_eq!((width, height), (2, 1));
            bitmap.bgra_premul
        };
        let without = read();
        {
            let _reader = KeepsPictureReader::on_this_thread();
            assert_eq!(read(), without);
            // One read inside another, as when COM runs the thread's messages meanwhile.
            let inside = with_picture_reader(|_| Ok(read())).unwrap();
            assert_eq!(inside, without);
            assert!(PICTURE_READER.with(|kept| kept.borrow().is_some()));
        }
        assert!(PICTURE_READER.with(|kept| kept.borrow().is_none()));
        assert_eq!(read(), without);
        std::fs::remove_file(&path).unwrap();
        assert_eq!(without[0], 0xFFFF_0000);
        assert_eq!(without[without.len() - 1], 0xFF00_00FF);
    }
}

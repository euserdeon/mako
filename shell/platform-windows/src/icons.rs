use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use shell_core::{IconBitmap, WindowId};
use shell_ports::IconProvider;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON,
    SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList, SHIL_EXTRALARGE, SHIL_JUMBO,
    SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GCLP_HICON, GCLP_HICONSM, GetClassLongPtrW, GetIconInfo, GetWindowThreadProcessId,
    HICON, ICON_BIG, ICON_SMALL2, ICONINFO, PostMessageW, PrivateExtractIconsW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WM_GETICON,
};
use windows::core::{PCWSTR, PWSTR};

use crate::tracker::{ComStaGuard, to_wide_null};

/// Custom window message posted to the Dock HWND whenever `AsyncDockIconLoader` finishes extracting icons.
pub const WM_APP_ICON_READY: u32 = 0x8000 + 12;
/// Cache key for the procedural empty Trash icon in `Win32IconProvider`.
pub const TRASH_EMPTY_ICON_KEY: &str = "mako-trash-empty";
/// Cache key for the procedural full Trash icon in `Win32IconProvider`.
pub const TRASH_FULL_ICON_KEY: &str = "mako-trash-full";

struct OwnedIcon(HICON);
impl Drop for OwnedIcon {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was created by Win32 icon extraction APIs and is owned exclusively here.
            let _ = unsafe { DestroyIcon(self.0) };
        }
    }
}

struct OwnedBitmap(HBITMAP);
impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was returned by `GetIconInfo` and must be deleted via `DeleteObject`.
            let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
        }
    }
}

struct OwnedDc(HDC);
impl Drop for OwnedDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` was created by `CreateCompatibleDC`.
            let _ = unsafe { DeleteDC(self.0) };
        }
    }
}

struct IconJob {
    key: String,
    app_id: String,
    exec_path: String,
    window: Option<WindowId>,
    desired_size: u32,
}

/// Offloads PE/Shell/WM_GETICON extraction and area downscaling off the 120 Hz Dock UI thread.
///
/// Parks at `0.00%` CPU on `Receiver::recv()` when idle, initializes COM STA for `SHGetImageList`,
/// and drops its sender without blocking `join()` so slow Shell/Defender I/O never stalls exit.
struct AsyncDockIconLoader {
    tx: Option<Sender<IconJob>>,
    rx: Receiver<(String, IconBitmap)>,
    notify_pending: Arc<AtomicBool>,
}

impl AsyncDockIconLoader {
    fn start(notify_hwnd: HWND) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<IconJob>();
        let (done_tx, done_rx) = mpsc::channel::<(String, IconBitmap)>();
        let notify_pending = Arc::new(AtomicBool::new(false));
        let worker_pending = Arc::clone(&notify_pending);
        let hwnd_raw = notify_hwnd.0 as isize;

        let _ = std::thread::Builder::new()
            .name("mako-dock-icons".into())
            .spawn(move || {
                let _com = ComStaGuard::init();
                while let Ok(job) = job_rx.recv() {
                    let raw = extract_best_icon_standalone(
                        &job.app_id,
                        &job.exec_path,
                        job.window,
                        job.desired_size,
                    );
                    let mip = downscale_area_premul(raw, 84);
                    if done_tx.send((job.key, mip)).is_err() {
                        break;
                    }
                    if hwnd_raw != 0
                        && worker_pending
                            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                    {
                        let target = HWND(hwnd_raw as *mut c_void);
                        // SAFETY: Posts coalesced lightweight notification to our Dock UI HWND.
                        if unsafe {
                            PostMessageW(Some(target), WM_APP_ICON_READY, WPARAM(0), LPARAM(0))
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

    fn enqueue(&self, job: IconJob) {
        if let Some(ref tx) = self.tx {
            let _ = tx.send(job);
        }
    }
}

impl Drop for AsyncDockIconLoader {
    fn drop(&mut self) {
        // Drop sender so the worker exits cleanly once any in-flight Shell/PE query completes;
        // intentionally do NOT join() so shutdown of the Dock never stalls on Defender/Shell I/O.
        self.tx = None;
    }
}

/// High-DPI Win32 application icon extractor with per-`app_id` premultiplied BGRA cache
/// and generation counter for reliable in-place GPU texture updates.
///
/// Prefers native 256x256 / 128x128 executable & Shell Jumbo icons so magnified Dock icons stay
/// Retina-sharp instead of upscaling blurry 32x32 icons.
pub struct Win32IconProvider {
    cache: HashMap<String, (IconBitmap, u64)>,
    next_gen: u64,
    in_flight: HashSet<String>,
    loader: Option<AsyncDockIconLoader>,
}

impl Default for Win32IconProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32IconProvider {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            next_gen: 1,
            in_flight: HashSet::new(),
            loader: None,
        }
    }

    /// Attaches the background COM STA icon extraction worker targeting `notify_hwnd`.
    pub fn attach_async_loader(&mut self, notify_hwnd: HWND) {
        self.loader = Some(AsyncDockIconLoader::start(notify_hwnd));
    }

    fn bump_gen(&mut self) -> u64 {
        let g = self.next_gen;
        self.next_gen = self.next_gen.wrapping_add(1).max(1);
        g
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
        self.cache.shrink_to_fit();
        self.in_flight.clear();
    }

    /// Evicts cached icons and pending jobs for closed unpinned apps so RAM never grows unbounded.
    pub fn retain_keys(&mut self, active_keys: &[String]) {
        let before = self.cache.len();
        self.cache
            .retain(|k, _| active_keys.iter().any(|ak| ak == k));
        self.in_flight
            .retain(|k| active_keys.iter().any(|ak| ak == k));
        if self.cache.len() + 4 < before {
            self.cache.shrink_to_fit();
        }
    }

    /// Synchronously ensures the procedural Retina Trash icon (empty or full) is cached with zero I/O.
    pub fn ensure_trash_icon(&mut self, full: bool, desired_size: u32) -> String {
        let key = if full {
            TRASH_FULL_ICON_KEY
        } else {
            TRASH_EMPTY_ICON_KEY
        }
        .to_string();
        if !self.cache.contains_key(&key) {
            let raw = generate_mako_trash_icon(desired_size.max(128), full);
            let mip = downscale_area_premul(raw, 84);
            let generation = self.bump_gen();
            self.cache.insert(key.clone(), (mip, generation));
        }
        key
    }

    /// Synchronously ensures the icon for `app_id` is cached (used during initial startup so Frame #0
    /// has real icons with zero pop-in).
    pub fn ensure_icon(
        &mut self,
        app_id: &str,
        exec_path: &str,
        window: Option<WindowId>,
        desired_size: u32,
    ) -> String {
        let key = app_id.to_ascii_lowercase();
        if !self.cache.contains_key(&key) {
            let raw = extract_best_icon_standalone(app_id, exec_path, window, desired_size);
            // Pre-filter large 256px icons down to an exact 84x84 Retina mip once at cache
            // time (matches max 1.75x magnification 1:1 while keeping RAM tiny and blit 6x faster).
            let mip = downscale_area_premul(raw, 84);
            let generation = self.bump_gen();
            self.cache.insert(key.clone(), (mip, generation));
        }
        key
    }

    /// Non-blocking runtime icon lookup for the 120 Hz Dock UI thread:
    /// - Returns immediately if cached.
    /// - Synthesizes `mako-finder` synchronously in memory (zero I/O, zero placeholder flash).
    /// - Otherwise inserts a lightweight monogram placeholder and offloads PE/Shell/`WM_GETICON`
    ///   extraction to `mako-dock-icons`.
    pub fn ensure_icon_async(
        &mut self,
        app_id: &str,
        exec_path: &str,
        window: Option<WindowId>,
        desired_size: u32,
    ) -> String {
        let key = app_id.to_ascii_lowercase();
        if self.cache.contains_key(&key) {
            return key;
        }
        if app_id.eq_ignore_ascii_case("mako-finder") {
            let raw = generate_mako_finder_icon(desired_size.max(96));
            let mip = downscale_area_premul(raw, 84);
            let generation = self.bump_gen();
            self.cache.insert(key.clone(), (mip, generation));
            return key;
        }
        if self.loader.is_some() {
            let placeholder =
                downscale_area_premul(generate_monogram_icon(app_id, desired_size.max(96)), 84);
            let generation = self.bump_gen();
            self.cache.insert(key.clone(), (placeholder, generation));
            if self.in_flight.insert(key.clone())
                && let Some(ref loader) = self.loader
            {
                loader.enqueue(IconJob {
                    key: key.clone(),
                    app_id: app_id.to_string(),
                    exec_path: exec_path.to_string(),
                    window,
                    desired_size,
                });
            }
            return key;
        }
        self.ensure_icon(app_id, exec_path, window, desired_size)
    }

    /// Drains finished icons from `mako-dock-icons`, clearing the coalescing flag BEFORE draining
    /// so concurrent completions never drop a wakeup, and ignoring apps that already closed.
    pub fn drain_ready(&mut self, active_keys: &[String]) -> bool {
        let mut ready = Vec::new();
        if let Some(ref loader) = self.loader {
            loader.notify_pending.store(false, Ordering::Release);
            while let Ok(item) = loader.rx.try_recv() {
                ready.push(item);
            }
        }
        let mut updated = false;
        for (key, mip) in ready {
            self.in_flight.remove(&key);
            if active_keys.iter().any(|ak| ak == &key) {
                let generation = self.bump_gen();
                self.cache.insert(key, (mip, generation));
                updated = true;
            }
        }
        updated
    }

    /// Zero-allocation lookup of a previously ensured cached icon.
    pub fn get_cached(&self, normalized_key: &str) -> Option<&IconBitmap> {
        self.cache.get(normalized_key).map(|(bmp, _)| bmp)
    }

    /// Zero-allocation lookup returning both the cached icon bitmap and its monotonic generation.
    pub fn get_cached_with_gen(&self, normalized_key: &str) -> Option<(&IconBitmap, u64)> {
        self.cache.get(normalized_key).map(|(bmp, g)| (bmp, *g))
    }
}

/// Extracts a crisp premultiplied BGRA bitmap sized for System Tray & Menu Bar icons
/// (`desired_size` physical px, typically 32–48 px). Safe to call on a COM-initialized worker thread.
pub(crate) fn extract_tray_icon_bitmap(
    app_id: &str,
    exec_path: &str,
    desired_size: u32,
) -> IconBitmap {
    let target = desired_size.clamp(16, 64);
    let raw = extract_best_icon_standalone(app_id, exec_path, None, target.max(48));
    downscale_area_premul(raw, target)
}

fn extract_best_icon_standalone(
    app_id: &str,
    exec_path: &str,
    window: Option<WindowId>,
    desired_size: u32,
) -> IconBitmap {
    if app_id.eq_ignore_ascii_case("mako-finder") {
        return generate_mako_finder_icon(desired_size.max(96));
    }
    let packaged = exec_path.to_ascii_lowercase().contains("\\windowsapps\\");
    if packaged {
        // Packaged EXEs often embed only a generic document placeholder. The real logo lives in
        // the package's asset catalog, reachable through the window process's AUMID.
        if let Some(bmp) = packaged_app_icon(exec_path, window, desired_size) {
            return bmp;
        }
        if let Some(bmp) = window.and_then(extract_icon_from_window) {
            return bmp;
        }
    }
    // 1. Prefer high-resolution (256x256 / 128x128) icons from the executable / Shell Jumbo list
    //    over `WM_GETICON`, which typically returns low-res 32x32 icons.
    if let Some(bmp) = extract_high_res_icon_from_exec(exec_path) {
        return bmp;
    }
    // 2. Fallback to window-reported icon (handles UWP / dynamic icons without a direct exe icon).
    if let Some(win_id) = window
        && let Some(bmp) = extract_icon_from_window(win_id)
    {
        return bmp;
    }
    // 3. Final crisp 128x128 squircle monogram fallback.
    generate_monogram_icon(app_id, desired_size.max(96))
}

struct OwnedProcess(HANDLE);

impl Drop for OwnedProcess {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle returned by `OpenProcess` and exclusively owned here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Resolves the MSIX package identity of a window's process and loads the icon registered for
/// that package in `shell:AppsFolder`. Packaged applications ship their logo in the package
/// manifest, not in the executable's resources.
fn packaged_app_icon(
    exec_path: &str,
    window: Option<WindowId>,
    desired_size: u32,
) -> Option<IconBitmap> {
    if !exec_path.to_ascii_lowercase().contains("\\windowsapps\\") {
        return None;
    }
    let hwnd = HWND(window?.0 as *mut c_void);
    let mut pid = 0u32;
    // SAFETY: Read-only query on a window that is still enumerated by the Dock.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == 0 {
        return None;
    }
    // SAFETY: Limited query access is enough for the AppModel API; handle closed by the guard.
    let process =
        OwnedProcess(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?);
    let mut len = 512u32;
    let mut buffer = vec![0u16; len as usize];
    let error = loop {
        // SAFETY: `buffer` has room for `len` UTF-16 characters.
        let error = unsafe {
            GetApplicationUserModelId(process.0, &mut len, Some(PWSTR(buffer.as_mut_ptr())))
        };
        if error == windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER {
            buffer.resize(len as usize, 0);
            continue;
        }
        break error;
    };
    if error.0 != 0 || len <= 1 {
        return None;
    }
    let aumid = String::from_utf16_lossy(&buffer[..len as usize - 1]);
    let path = to_wide_null(&format!("shell:AppsFolder\\{aumid}"));
    let _com = ComStaGuard::init();
    // SAFETY: The shell item is read-only; COM is initialized above (or already owned by the caller).
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None) }.ok()?;
    let side = desired_size.clamp(48, 256) as i32;
    // SAFETY: Asking the Shell for the package's registered icon at the requested size.
    let hbm = unsafe {
        factory.GetImage(
            SIZE { cx: side, cy: side },
            SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK | SIIGBF_RESIZETOFIT,
        )
    }
    .ok()?;
    crate::finder_fs::hbitmap_to_icon_bitmap(hbm)
}

impl IconProvider for Win32IconProvider {
    fn get_icon(
        &mut self,
        app_id: &str,
        exec_path: &str,
        window: Option<WindowId>,
        desired_size: u32,
    ) -> IconBitmap {
        let key = self.ensure_icon(app_id, exec_path, window, desired_size);
        self.cache
            .get(&key)
            .map(|(bmp, _)| bmp.clone())
            .unwrap_or_else(|| generate_monogram_icon(app_id, desired_size.max(96)))
    }
}

fn extract_high_res_icon_from_exec(exec_path: &str) -> Option<IconBitmap> {
    let resolved = resolve_exec_path(exec_path)?;
    let wide = to_wide_null(&resolved);

    // Priority A: `PrivateExtractIconsW` requesting native 256x256, then 128x128 directly from PE resources.
    if wide.len() <= 260 {
        let mut path_fixed = [0u16; 260];
        path_fixed[..wide.len()].copy_from_slice(&wide);
        for size in [256i32, 128i32] {
            let mut hicon = HICON::default();
            let mut icon_id: u32 = 0;
            // SAFETY: `path_fixed` is a NUL-terminated 260-element UTF-16 buffer matching Win32 signature.
            let count = unsafe {
                PrivateExtractIconsW(
                    &path_fixed,
                    0,
                    size,
                    size,
                    Some(std::slice::from_mut(&mut hicon)),
                    Some(&mut icon_id),
                    0,
                )
            };
            if count > 0 && !hicon.is_invalid() {
                let owned = OwnedIcon(hicon);
                if let Some(bmp) = hicon_to_bitmap(owned.0)
                    && bmp.width >= 64
                {
                    return Some(trim_jumbo_padding_if_needed(bmp));
                }
            }
        }
    }

    // Priority B: Shell Jumbo (256x256) and ExtraLarge (48x48) system image lists.
    let mut shfi = SHFILEINFOW::default();
    // SAFETY: Queries the system image list index for `resolved`.
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        )
    };
    if res != 0 {
        for shil in [SHIL_JUMBO, SHIL_EXTRALARGE] {
            // SAFETY: Fetches the standard shell `IImageList` COM interface.
            if let Ok(image_list) = unsafe { SHGetImageList::<IImageList>(shil as i32) } {
                // SAFETY: Extracts an owned `HICON` for `shfi.iIcon`.
                if let Ok(hicon) = unsafe { image_list.GetIcon(shfi.iIcon, ILD_TRANSPARENT.0) }
                    && !hicon.is_invalid()
                {
                    let owned = OwnedIcon(hicon);
                    if let Some(bmp) = hicon_to_bitmap(owned.0) {
                        return Some(trim_jumbo_padding_if_needed(bmp));
                    }
                }
            }
        }
    }

    // Priority C: Classic `SHGetFileInfoW(SHGFI_ICON | SHGFI_LARGEICON)` fallback.
    let mut shfi_fb = SHFILEINFOW::default();
    // SAFETY: `wide` is NUL-terminated UTF-16 and `shfi_fb` size matches `SHFILEINFOW`.
    let res_fb = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut shfi_fb),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if res_fb != 0 && !shfi_fb.hIcon.is_invalid() {
        let owned = OwnedIcon(shfi_fb.hIcon);
        return hicon_to_bitmap(owned.0);
    }

    None
}

/// Detects the classic Windows `SHIL_JUMBO` quirk where a legacy 48x48 icon sits in the top-left
/// corner of a 256x256 transparent canvas, and crops tightly to the real icon square.
pub(crate) fn trim_jumbo_padding_if_needed(bmp: IconBitmap) -> IconBitmap {
    let w = bmp.width as usize;
    let h = bmp.height as usize;
    if w < 128 || h < 128 {
        return bmp;
    }

    let mut max_x = 0usize;
    let mut max_y = 0usize;
    let mut any_opaque = false;
    for y in 0..h {
        let row = &bmp.bgra_premul[y * w..(y + 1) * w];
        for (x, &px) in row.iter().enumerate() {
            if (px >> 24) > 8 {
                any_opaque = true;
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
            }
        }
    }

    if !any_opaque {
        return bmp;
    }

    // If all non-transparent pixels live strictly in the top-left <= 42% of the 256x256 canvas,
    // crop down to that exact square so the icon renders at full size in the Dock.
    let used = (max_x + 1).max(max_y + 1);
    if used <= (w * 42) / 100 && used >= 16 {
        let side = used.min(w).min(h);
        let mut cropped = Vec::with_capacity(side * side);
        for y in 0..side {
            cropped.extend_from_slice(&bmp.bgra_premul[y * w..y * w + side]);
        }
        return IconBitmap::new(side as u32, side as u32, cropped);
    }

    bmp
}

fn extract_icon_from_window(id: WindowId) -> Option<IconBitmap> {
    let hwnd = HWND(id.0 as *mut c_void);

    for icon_type in [ICON_BIG as usize, ICON_SMALL2 as usize] {
        let mut result: usize = 0;
        // SAFETY: `SendMessageTimeoutW` safely bounds blocking time when querying another process.
        let ok = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(icon_type),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                40,
                Some(&mut result),
            )
        };
        if ok.0 != 0 && result != 0 {
            let hicon = HICON(result as *mut c_void);
            if let Some(bmp) = hicon_to_bitmap(hicon) {
                return Some(bmp);
            }
        }
    }

    for idx in [GCLP_HICON, GCLP_HICONSM] {
        // SAFETY: Read-only window class icon query; returned HICON is borrowed (not destroyed).
        let raw = unsafe { GetClassLongPtrW(hwnd, idx) };
        if raw != 0 {
            let hicon = HICON(raw as *mut c_void);
            if let Some(bmp) = hicon_to_bitmap(hicon) {
                return Some(bmp);
            }
        }
    }

    None
}

/// One of Mako's own apps, named by file name alone (`mako-calendar.exe`), as it sits in `dir`.
///
/// Only bare `mako-` names qualify: a pin such as `calc.exe` keeps meaning the system's.
fn beside(dir: &Path, exec: &str) -> Option<PathBuf> {
    let name = exec.trim().trim_matches('"');
    let mut parts = Path::new(name).components();
    let bare = matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none();
    let ours = name
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mako-"));
    if !bare || !ours {
        return None;
    }
    let path = dir.join(name);
    path.is_file().then_some(path)
}

/// The full path of a Mako app pinned by file name alone: they live beside the Dock's own
/// executable, wherever the user keeps the folder, and not on `PATH`.
pub(crate) fn companion_exe(exec: &str) -> Option<String> {
    let own = std::env::current_exe().ok()?;
    beside(own.parent()?, exec).map(|path| path.to_string_lossy().into_owned())
}

fn resolve_exec_path(exec_path: &str) -> Option<String> {
    let trimmed = exec_path.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    if let Some(companion) = companion_exe(trimmed) {
        return Some(companion);
    }
    if Path::new(trimmed).exists() {
        return Some(trimmed.to_string());
    }

    let lower = trimmed.to_ascii_lowercase();
    let candidates: Vec<String> = match lower.as_str() {
        "msedge.exe" | "msedge" => vec![
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe".to_string(),
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe".to_string(),
        ],
        _ => vec![
            format!(r"C:\Windows\System32\{trimmed}"),
            format!(r"C:\Windows\{trimmed}"),
        ],
    };

    candidates.into_iter().find(|p| Path::new(p).exists())
}

pub(crate) fn hicon_to_bitmap(hicon: HICON) -> Option<IconBitmap> {
    if hicon.is_invalid() {
        return None;
    }

    let mut info = ICONINFO::default();
    // SAFETY: `info` is initialized and `hicon` is non-null.
    unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
    let color_bmp = OwnedBitmap(info.hbmColor);
    let mask_bmp = OwnedBitmap(info.hbmMask);

    if color_bmp.0.is_invalid() {
        return None;
    }

    let mut bm = BITMAP::default();
    // SAFETY: Queries metadata of a valid `HBITMAP`.
    let got = unsafe {
        GetObjectW(
            HGDIOBJ(color_bmp.0.0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bm as *mut BITMAP).cast::<c_void>()),
        )
    };
    if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return None;
    }

    let w = bm.bmWidth as usize;
    let h = bm.bmHeight as usize;
    if w > 512 || h > 512 {
        return None;
    }

    // SAFETY: Creates a temporary memory DC for `GetDIBits`, released by `OwnedDc`.
    let dc = OwnedDc(unsafe { CreateCompatibleDC(None) });
    if dc.0.is_invalid() {
        return None;
    }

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

    let mut pixels = vec![0u32; w * h];
    // SAFETY: `pixels` holds `w * h` 32-bit BGRA pixels matching `bmi`.
    let lines = unsafe {
        GetDIBits(
            dc.0,
            color_bmp.0,
            0,
            h as u32,
            Some(pixels.as_mut_ptr().cast::<c_void>()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }

    let has_alpha = pixels.iter().any(|&px| (px >> 24) != 0);
    if has_alpha {
        for px in &mut pixels {
            let a = (*px >> 24) & 0xFF;
            if a == 0 {
                *px = 0;
            } else if a < 255 {
                let r = (((*px >> 16) & 0xFF) * a + 127) / 255;
                let g = (((*px >> 8) & 0xFF) * a + 127) / 255;
                let b = ((*px & 0xFF) * a + 127) / 255;
                *px = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    } else if !mask_bmp.0.is_invalid() {
        let mut mask_pixels = vec![0u32; w * h];
        // SAFETY: `mask_pixels` matches `w * h` 32-bit pixels.
        let m_lines = unsafe {
            GetDIBits(
                dc.0,
                mask_bmp.0,
                0,
                h as u32,
                Some(mask_pixels.as_mut_ptr().cast::<c_void>()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if m_lines > 0 {
            for (px, &m) in pixels.iter_mut().zip(mask_pixels.iter()) {
                if (m & 0x00FF_FFFF) == 0 {
                    *px |= 0xFF00_0000;
                } else {
                    *px = 0;
                }
            }
        } else {
            for px in &mut pixels {
                *px |= 0xFF00_0000;
            }
        }
    }

    Some(IconBitmap::new(w as u32, h as u32, pixels))
}

/// Crisp high-DPI macOS-inspired Finder squircle icon for the Mako Dock.
fn generate_mako_finder_icon(size: u32) -> IconBitmap {
    let size = size.clamp(48, 256);
    let s = size as f32;
    let half = s * 0.44;
    let rad = s * 0.20;
    let inner = half - rad;
    let center = s * 0.5;
    let mut pixels = vec![0u32; (size * size) as usize];

    let seg = |px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32| -> f32 {
        let pax = px - ax;
        let pay = py - ay;
        let bax = bx - ax;
        let bay = by - ay;
        let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay).max(1e-6)).clamp(0.0, 1.0);
        let dx = pax - bax * h;
        let dy = pay - bay * h;
        (dx * dx + dy * dy).sqrt()
    };

    for y in 0..size {
        let fy = y as f32 + 0.5;
        let vt = (fy / s).clamp(0.0, 1.0);
        let l = [
            0.28 + (0.10 - 0.28) * vt,
            0.68 + (0.44 - 0.68) * vt,
            1.0 + (0.94 - 1.0) * vt,
        ];
        let r_side = [
            0.96 + (0.82 - 0.96) * vt,
            0.98 + (0.89 - 0.98) * vt,
            1.0 + (0.98 - 1.0) * vt,
        ];
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let qx = (fx - center).abs() - inner;
            let qy = (fy - center).abs() - inner;
            let d = if qx > 0.0 && qy > 0.0 {
                (qx * qx + qy * qy).sqrt() - rad
            } else {
                qx.max(qy) - rad
            };
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 1e-3 {
                continue;
            }
            let nx = (fx - center) / half;
            let ny = (fy - center) / half;
            let split_x =
                -0.02 - 0.14 * (1.0 - ny * ny).max(0.0) + if ny > 0.18 { 0.10 } else { 0.0 };
            let t_side = ((nx - split_x) * (s * 0.25) + 0.5).clamp(0.0, 1.0);
            let mut rgb = [
                l[0] + (r_side[0] - l[0]) * t_side,
                l[1] + (r_side[1] - l[1]) * t_side,
                l[2] + (r_side[2] - l[2]) * t_side,
            ];
            let eye_l = seg(nx, ny, -0.36, -0.26, -0.36, -0.08) - 0.055;
            let eye_r = seg(nx, ny, 0.36, -0.26, 0.36, -0.08) - 0.055;
            let smile_r = (nx * nx + (ny - 0.02).powi(2)).sqrt();
            let smile = if ny > 0.20 && nx.abs() < 0.46 {
                (smile_r - 0.46).abs() - 0.048
            } else {
                1.0
            };
            let d_feat = eye_l.min(eye_r).min(smile) * half;
            let f_cov = (0.5 - d_feat).clamp(0.0, 1.0) * 0.85;
            if f_cov > 1e-3 {
                rgb[0] = rgb[0] * (1.0 - f_cov) + 0.08 * f_cov;
                rgb[1] = rgb[1] * (1.0 - f_cov) + 0.22 * f_cov;
                rgb[2] = rgb[2] * (1.0 - f_cov) + 0.48 * f_cov;
            }
            let a = (cov * 255.0 + 0.5) as u32;
            let rc = (rgb[0] * cov * 255.0 + 0.5) as u32;
            let gc = (rgb[1] * cov * 255.0 + 0.5) as u32;
            let bc = (rgb[2] * cov * 255.0 + 0.5) as u32;
            pixels[(y * size + x) as usize] = (a << 24) | (rc << 16) | (gc << 8) | bc;
        }
    }
    IconBitmap::new(size, size, pixels)
}

/// Crisp high-DPI macOS-inspired frosted metallic/glass wastebasket icon (empty or full).
pub(crate) fn generate_mako_trash_icon(size: u32, full: bool) -> IconBitmap {
    let size = size.clamp(48, 256);
    let s = size as f32;
    let mut pixels = vec![0u32; (size * size) as usize];

    let blend_over = |dst: &mut [f32; 4], r: f32, g: f32, b: f32, a: f32| {
        let a = a.clamp(0.0, 1.0);
        if a <= 1e-4 {
            return;
        }
        let inv = 1.0 - a;
        dst[0] = r * a + dst[0] * inv;
        dst[1] = g * a + dst[1] * inv;
        dst[2] = b * a + dst[2] * inv;
        dst[3] = a + dst[3] * inv;
    };

    // Normalized coordinates in [-1, 1] x [-1, 1], with basket centered horizontally.
    let top_y = -0.60_f32;
    let bot_y = 0.78_f32;
    let top_rx = 0.66_f32;
    let bot_rx = 0.48_f32;
    let rim_ry = 0.145_f32;
    let bot_ry = 0.105_f32;
    let px_scale = 2.0 / s;

    for y in 0..size {
        let ny = ((y as f32 + 0.5) / s) * 2.0 - 1.0;
        for x in 0..size {
            let nx = ((x as f32 + 0.5) / s) * 2.0 - 1.0;
            let mut acc = [0.0_f32; 4]; // premultiplied (r, g, b, a)

            // 1. Back rim + dark inner well ellipse at the mouth of the basket.
            let well_d = (((nx / top_rx).powi(2) + ((ny - top_y) / rim_ry).powi(2)).sqrt() - 1.0)
                * rim_ry;
            let well_cov = (0.5 - well_d / px_scale).clamp(0.0, 1.0);
            if well_cov > 1e-3 {
                let depth = ((ny - (top_y - rim_ry)) / (2.0 * rim_ry)).clamp(0.0, 1.0);
                let lum = 0.24 + 0.22 * (1.0 - depth) - 0.08 * (nx / top_rx).abs();
                blend_over(&mut acc, lum * 0.96, lum * 0.98, lum * 1.02, well_cov * 0.96);
            }

            // 2. When full, draw layered crumpled paper tucked inside and peeking above the rim.
            if full {
                // 4 overlapping organic paper mounds (back-to-front).
                let papers: [(f32, f32, f32, f32, f32); 4] = [
                    (-0.24, -0.56, 0.27, 0.21, 0.90),
                    (0.24, -0.58, 0.28, 0.22, 0.93),
                    (0.02, -0.64, 0.30, 0.24, 0.98),
                    (-0.08, -0.46, 0.34, 0.19, 0.95),
                ];
                for &(cx, cy, rx, ry, base_lum) in &papers {
                    let dx = (nx - cx) / rx;
                    let dy = (ny - cy) / ry;
                    let angle = dy.atan2(dx);
                    let crinkle = 1.0 + 0.09 * (angle * 3.0 + cx * 5.0).sin()
                        + 0.05 * (angle * 5.0 - cy * 4.0).cos();
                    let d = ((dx * dx + dy * dy).sqrt() - crinkle) * rx.min(ry);
                    let cov = (0.5 - d / px_scale).clamp(0.0, 1.0);
                    if cov > 1e-3 && ny <= top_y + 0.30 {
                        // Subtle paper fold lighting (bright upper-left, soft cool crease lower-right).
                        let fold = (0.5 + 0.5 * ((nx * 9.0 + ny * 7.0 + cx * 4.0).sin()))
                            .clamp(0.0, 1.0);
                        let shade = (base_lum - 0.12 * dy.clamp(-0.5, 1.0) - 0.08 * fold)
                            .clamp(0.68, 0.99);
                        let rim_dark = (1.0 - (-d / (px_scale * 2.5)).clamp(0.0, 1.0)) * 0.14;
                        let r = (shade - rim_dark).clamp(0.0, 1.0);
                        let g = (shade - rim_dark * 0.96).clamp(0.0, 1.0);
                        let b = (shade + 0.015 - rim_dark * 0.85).clamp(0.0, 1.0);
                        blend_over(&mut acc, r, g, b, cov);
                    }
                }
            }

            // 3. Tapered front frosted-glass / brushed-silver basket body.
            let vt = ((ny - top_y) / (bot_y - top_y)).clamp(0.0, 1.0);
            let half_w = top_rx + (bot_rx - top_rx) * vt;
            // Front lip arc along top of body, rounded ellipse along bottom of body.
            let front_top_y = top_y + rim_ry * (1.0 - (nx / top_rx).clamp(-1.0, 1.0).powi(2)).max(0.0).sqrt();
            let front_bot_y = bot_y + bot_ry * (1.0 - (nx / bot_rx).clamp(-1.0, 1.0).powi(2)).max(0.0).sqrt();
            let d_side = nx.abs() - half_w;
            let d_top = front_top_y - ny;
            let d_bot = ny - front_bot_y;
            let body_d = d_side.max(d_top).max(d_bot);
            let body_cov = (0.5 - body_d / px_scale).clamp(0.0, 1.0);

            if body_cov > 1e-3 {
                let u = (nx / half_w.max(0.01)).clamp(-1.0, 1.0);
                // Cylindrical 3D metallic-glass lighting + subtle vertical frosted mesh ribs.
                let cyl = (1.0 - u * u).max(0.0).sqrt();
                let spec_band = (-((u + 0.34) / 0.24).powi(2)).exp() * 0.22;
                let rib = ((u * 7.5 * std::f32::consts::PI).cos() * 0.5 + 0.5).powf(2.0);
                let mut lum = 0.62 + 0.24 * cyl + spec_band - 0.14 * vt - 0.08 * rib;

                // If full, subtle frosted translucency reveals soft bright paper silhouette inside.
                if full && vt < 0.72 {
                    let paper_glow = (1.0 - vt / 0.72) * (1.0 - u.abs() * 0.65).max(0.0) * 0.16;
                    lum += paper_glow;
                }
                // Crisp bottom base cap & subtle outer edge definition (legible on white & dark glass).
                if vt > 0.88 {
                    let base_t = ((vt - 0.88) / 0.12).clamp(0.0, 1.0);
                    lum = lum * (1.0 - 0.22 * base_t) + 0.45 * base_t;
                }
                let edge_dark = (1.0 - (-d_side / (px_scale * 2.2)).clamp(0.0, 1.0)) * 0.22;
                let lum = (lum - edge_dark).clamp(0.18, 0.99);
                let body_alpha = if full { 0.92 } else { 0.86 };
                blend_over(
                    &mut acc,
                    lum * 0.97,
                    lum * 0.99,
                    (lum * 1.03).min(1.0),
                    body_cov * body_alpha,
                );
            }

            // 4. Sculpted metallic top rim ring (wraps cleanly around mouth, over paper in front).
            let rim_thick = 0.042_f32;
            let rim_d = well_d.abs() - rim_thick;
            let rim_cov = (0.5 - rim_d / px_scale).clamp(0.0, 1.0);
            if rim_cov > 1e-3 {
                let is_front = ny >= top_y - 0.01;
                if is_front || !full {
                    let highlight = if is_front { 0.96 } else { 0.80 };
                    let side_shade = (1.0 - 0.18 * (nx / top_rx).abs()).clamp(0.7, 1.0);
                    let lum = (highlight * side_shade).clamp(0.0, 1.0);
                    blend_over(&mut acc, lum * 0.97, lum * 0.99, (lum * 1.02).min(1.0), rim_cov);
                }
            }

            if acc[3] > 1e-4 {
                let a = (acc[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
                let r = (acc[0].clamp(0.0, acc[3]) * 255.0 + 0.5) as u32;
                let g = (acc[1].clamp(0.0, acc[3]) * 255.0 + 0.5) as u32;
                let b = (acc[2].clamp(0.0, acc[3]) * 255.0 + 0.5) as u32;
                pixels[(y * size + x) as usize] =
                    (a.min(255) << 24) | (r.min(a) << 16) | (g.min(a) << 8) | b.min(a);
            }
        }
    }

    IconBitmap::new(size, size, pixels)
}

/// Crisp high-res Apple-free squircle fallback badge when an app exposes no Win32 icon.
fn generate_monogram_icon(label: &str, size: u32) -> IconBitmap {
    let size = size.clamp(48, 256);
    let mut pixels = vec![0u32; (size * size) as usize];

    let mut hash: u32 = 2166136261;
    for b in label.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let palette: [([f32; 3], [f32; 3]); 5] = [
        ([0.24, 0.56, 0.96], [0.13, 0.34, 0.78]),
        ([0.18, 0.74, 0.56], [0.09, 0.50, 0.40]),
        ([0.92, 0.46, 0.24], [0.74, 0.26, 0.16]),
        ([0.56, 0.38, 0.92], [0.36, 0.20, 0.74]),
        ([0.26, 0.66, 0.84], [0.14, 0.44, 0.64]),
    ];
    let (top, bot) = palette[(hash as usize) % palette.len()];

    let s = size as f32;
    let half = s * 0.44;
    let rad = s * 0.18;
    let inner = half - rad;
    let center = s * 0.5;

    for y in 0..size {
        let fy = y as f32 + 0.5;
        let vt = (fy / s).clamp(0.0, 1.0);
        let r_c = top[0] + (bot[0] - top[0]) * vt;
        let g_c = top[1] + (bot[1] - top[1]) * vt;
        let b_c = top[2] + (bot[2] - top[2]) * vt;
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let qx = (fx - center).abs() - inner;
            let qy = (fy - center).abs() - inner;
            let d = if qx > 0.0 && qy > 0.0 {
                (qx * qx + qy * qy).sqrt() - rad
            } else {
                qx.max(qy) - rad
            };
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let a = (cov * 255.0 + 0.5) as u32;
                let r = (r_c * cov * 255.0 + 0.5) as u32;
                let g = (g_c * cov * 255.0 + 0.5) as u32;
                let b = (b_c * cov * 255.0 + 0.5) as u32;
                pixels[(y * size + x) as usize] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }

    IconBitmap::new(size, size, pixels)
}

/// One-time exact area-integrated downscaler for premultiplied `0xAARRGGBB` icons (`256px -> 96px`).
pub(crate) fn downscale_area_premul(src: IconBitmap, max_side: u32) -> IconBitmap {
    if !src.is_valid() || (src.width <= max_side && src.height <= max_side) {
        return src;
    }
    let sw = src.width as usize;
    let sh = src.height as usize;
    let dw = max_side as usize;
    let dh = max_side as usize;
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;
    let mut dst = vec![0u32; dw * dh];

    for y in 0..dh {
        let sy0 = y as f32 * scale_y;
        let sy1 = ((y + 1) as f32 * scale_y).min(sh as f32);
        let iy0 = (sy0.floor() as usize).min(sh - 1);
        let iy1 = (sy1.ceil() as usize).clamp(iy0 + 1, sh);
        for x in 0..dw {
            let sx0 = x as f32 * scale_x;
            let sx1 = ((x + 1) as f32 * scale_x).min(sw as f32);
            let ix0 = (sx0.floor() as usize).min(sw - 1);
            let ix1 = (sx1.ceil() as usize).clamp(ix0 + 1, sw);

            let mut sum_w = 0.0_f32;
            let mut sum_a = 0.0_f32;
            let mut sum_r = 0.0_f32;
            let mut sum_g = 0.0_f32;
            let mut sum_b = 0.0_f32;

            for iy in iy0..iy1 {
                let wy = ((iy + 1) as f32).min(sy1) - (iy as f32).max(sy0);
                let row = &src.bgra_premul[iy * sw..(iy + 1) * sw];
                for (ix, &px) in row.iter().enumerate().take(ix1).skip(ix0) {
                    let wx = ((ix + 1) as f32).min(sx1) - (ix as f32).max(sx0);
                    let w = wx * wy;
                    sum_w += w;
                    if px != 0 {
                        sum_a += ((px >> 24) & 0xFF) as f32 * w;
                        sum_r += ((px >> 16) & 0xFF) as f32 * w;
                        sum_g += ((px >> 8) & 0xFF) as f32 * w;
                        sum_b += (px & 0xFF) as f32 * w;
                    }
                }
            }
            if sum_w > 1e-6 && sum_a > 1e-3 {
                let inv = sum_w.recip();
                let a = ((sum_a * inv + 0.5) as i32 as u32).min(255);
                let r = ((sum_r * inv + 0.5) as i32 as u32).min(a);
                let g = ((sum_g * inv + 0.5) as i32 as u32).min(a);
                let b = ((sum_b * inv + 0.5) as i32 as u32).min(a);
                dst[y * dw + x] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }

    IconBitmap::new(max_side, max_side, dst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ports::WindowTracker;

    #[test]
    fn only_a_bare_mako_name_resolves_beside_the_dock() {
        let dir = std::env::temp_dir().join(format!("mako-beside-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        for name in ["mako-calendar.exe", "calc.exe"] {
            std::fs::write(dir.join(name), b"").expect("temp file");
        }

        assert_eq!(
            beside(&dir, "mako-calendar.exe"),
            Some(dir.join("mako-calendar.exe"))
        );
        assert_eq!(
            beside(&dir, "\"MAKO-Calendar.exe\" "),
            Some(dir.join("MAKO-Calendar.exe"))
        );
        // Not ours, not there, or not a bare name: left to the usual lookup.
        assert_eq!(beside(&dir, "calc.exe"), None);
        assert_eq!(beside(&dir, "mako-missing.exe"), None);
        assert_eq!(beside(&dir, r"sub\mako-calendar.exe"), None);
        assert_eq!(beside(&dir, r"C:\mako-calendar.exe"), None);
        assert_eq!(beside(&dir, ""), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn procedural_trash_icons_render_distinct_empty_and_full_bitmaps() {
        let mut provider = Win32IconProvider::new();
        let empty_key = provider.ensure_trash_icon(false, 128);
        let full_key = provider.ensure_trash_icon(true, 128);
        assert_eq!(empty_key, TRASH_EMPTY_ICON_KEY);
        assert_eq!(full_key, TRASH_FULL_ICON_KEY);

        let empty = provider.get_cached(&empty_key).expect("empty trash icon");
        let full = provider.get_cached(&full_key).expect("full trash icon");
        assert!(empty.is_valid() && full.is_valid());
        assert_eq!((empty.width, empty.height), (84, 84));
        assert_eq!((full.width, full.height), (84, 84));
        // Corners outside the basket remain transparent.
        assert_eq!(empty.bgra_premul[0], 0);
        assert_eq!(full.bgra_premul[0], 0);
        // Full icon shows paper peeking above the rim, visibly distinct from empty.
        let diff_px = empty
            .bgra_premul
            .iter()
            .zip(&full.bgra_premul)
            .filter(|(a, b)| a != b)
            .count();
        assert!(diff_px > 250, "empty and full trash icons must differ clearly: {diff_px}");
    }

    #[test]
    fn packaged_icon_fast_path_skips_shell_lookup_for_unpackaged_executables() {
        assert!(packaged_app_icon(r"C:\Windows\System32\notepad.exe", None, 84).is_none());
        assert!(
            packaged_app_icon(
                r"C:\Program Files\WindowsApps\Vendor.App_1.0_x64__hash\App.exe",
                None,
                84,
            )
            .is_none()
        );
    }

    #[test]
    #[ignore = "requires a running packaged (WindowsApps) window, such as WhatsApp"]
    fn packaged_window_icon_comes_from_the_package_not_the_exe_placeholder() {
        let windows = crate::tracker::Win32WindowTracker.list_windows().unwrap();
        let win = windows
            .iter()
            .find(|w| w.exe_path.to_ascii_lowercase().contains("\\windowsapps\\"))
            .expect("run a packaged app such as WhatsApp before this test");
        let packaged =
            packaged_app_icon(&win.exe_path, Some(win.id), 96).expect("resolve the package icon");
        let exe = extract_high_res_icon_from_exec(&win.exe_path)
            .expect("the packaged executable still exposes its embedded placeholder");
        let packaged = downscale_area_premul(packaged, 84);
        let exe = downscale_area_premul(exe, 84);
        assert!(
            packaged
                .bgra_premul
                .iter()
                .filter(|p| **p >> 24 > 32)
                .count()
                > 1000
        );
        let different = packaged
            .bgra_premul
            .iter()
            .zip(&exe.bgra_premul)
            .filter(|(a, b)| {
                let distance: u32 = (0..3)
                    .map(|shift| {
                        (((*a >> shift) & 255) as i32 - ((*b >> shift) & 255) as i32).unsigned_abs()
                    })
                    .sum();
                distance > 90
            })
            .count();
        assert!(
            different > packaged.bgra_premul.len() / 4,
            "package icon must differ substantially from the executable placeholder"
        );
    }
}

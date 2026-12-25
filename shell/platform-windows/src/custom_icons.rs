//! The icons people give apps themselves: Dock → right-click an app → Change Icon…, as on macOS.
//!
//! The picture chosen (PNG, JPEG, ICO, BMP, GIF, TIFF, WebP and whatever else Windows has a
//! decoder for, or a Mac `.icns`) is read once to know it is good, then copied into
//! `%LOCALAPPDATA%\MakoShell\icons` and listed in `custom-icons.json` there under the app's Dock
//! id (`shell_core::custom_icons`). It goes before every other icon of the app, wherever Mako
//! shows one: the Dock (with its magnification, indicators and minimized tiles), `Alt+Tab`, the
//! launcher and the menu bar's tray.
//!
//! Whoever keeps icons of apps hears of a change twice: `changes` counts them (with which apps
//! each touched), and each `Win32IconProvider` with a worker has its window told
//! (`WM_APP_ICON_READY`), so the Dock reads those apps again while still showing the old icon.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use shell_core::custom_icons::{
    CUSTOM_ICON_EXTENSIONS, CustomIconStore, custom_icon_file_name, fit_square, rgba_to_bitmap,
};
use shell_core::i18n::fill;
use shell_core::icns::{IcnsImage, is_icns, read_icns};
use shell_core::{
    DockTheme, IconBitmap, Language, ScreenRect, StartedApp, normalize_app_id, ui_strings,
};
use shell_ipc::{
    FinderMessage, SettingsMessage, default_dock_pipe_name, default_settings_pipe_name,
    send_finder_message, send_settings_message,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, IWICBitmapCodecInfo, IWICBitmapSource, IWICImagingFactory,
    WICComponentEnumerateDefault, WICDecodeMetadataCacheOnLoad, WICDecoder,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FileOpenDialog, IFileOpenDialog,
    SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::glass_menu::GlassBackdropContext;
use crate::icons::{WM_APP_ICON_READY, downscale_area_premul};
use crate::tracker::ComStaGuard;

/// The side a custom icon is kept at once read: the largest any of Mako's surfaces draws one.
const KEPT_SIDE: u32 = 256;
/// The side a picture is decoded at before it is fitted and made smaller.
const DECODED_SIDE: u32 = 1024;
/// The largest picture file taken: anything bigger is no icon.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// How many changes are remembered app by app; a provider further behind reads all again.
const CHANGES_KEPT: usize = 256;
/// The longest file name shown in the error, in characters.
const SHOWN_NAME_CHARS: usize = 24;
/// The picker remembers its own last folder, apart from other pickers.
const PICKER_GUID: GUID = GUID::from_u128(0x6d61_6b6f_6963_6f6e_9a5e_44c1_7b2f_0e31);

/// Why a picture was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CustomIconError {
    /// It is no picture Windows (or the `.icns` reader) can read, or it is damaged.
    Unreadable,
    /// Its copy could not be written.
    NotKept,
}

/// The folder the copies and their list are in.
pub fn folder() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(Path::new(&base).join("MakoShell").join("icons"))
}

/// The list as last read, and when its file was written then.
struct Kept {
    folder: PathBuf,
    written: Option<SystemTime>,
    store: CustomIconStore,
}

static KEPT: LazyLock<Mutex<Option<Kept>>> = LazyLock::new(Mutex::default);
/// Pictures already read, by their copy's file name, at `KEPT_SIDE`.
static READ: LazyLock<Mutex<Vec<(String, IconBitmap)>>> = LazyLock::new(Mutex::default);
static CHANGES: AtomicU32 = AtomicU32::new(0);
/// Which apps each change touched, the oldest first.
static CHANGED: LazyLock<Mutex<Vec<(u32, String)>>> = LazyLock::new(Mutex::default);
/// The windows of the icon workers, told when icons change.
static LISTENERS: LazyLock<Mutex<Vec<isize>>> = LazyLock::new(Mutex::default);
static PICKING: AtomicBool = AtomicBool::new(false);

fn written(folder: &Path) -> Option<SystemTime> {
    std::fs::metadata(folder.join(shell_core::custom_icons::CUSTOM_ICONS_FILE))
        .and_then(|data| data.modified())
        .ok()
}

/// The list as it is on disk now. When it changed since last read (another process wrote it),
/// the apps it changed are counted as changed.
fn store() -> CustomIconStore {
    folder().map_or_else(CustomIconStore::default, |folder| store_in(&folder))
}

/// The list in `folder`, as `store` reads it.
fn store_in(folder: &Path) -> CustomIconStore {
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let now = written(folder);
    if let Some(kept) = kept.as_ref()
        && kept.folder == folder
        && kept.written == now
    {
        return kept.store.clone();
    }
    let store = CustomIconStore::load(folder);
    if let Some(before) = kept.as_ref()
        && before.folder == folder
    {
        record(store.changed_apps(&before.store));
    }
    *kept = Some(Kept {
        folder: folder.to_path_buf(),
        written: now,
        store: store.clone(),
    });
    store
}

/// Keeps `store`, just written into `folder`, as the list.
fn keep(folder: &Path, store: CustomIconStore) {
    let written = written(folder);
    *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Kept {
        folder: folder.to_path_buf(),
        written,
        store,
    });
}

fn record(apps: Vec<String>) {
    if apps.is_empty() {
        return;
    }
    let mut log = CHANGED.lock().unwrap_or_else(PoisonError::into_inner);
    let change = CHANGES.fetch_add(1, Ordering::AcqRel) + 1;
    log.extend(apps.into_iter().map(|app| (change, app)));
    let over = log.len().saturating_sub(CHANGES_KEPT);
    log.drain(..over);
}

/// How many times apps' own icons changed in this process.
pub fn changes() -> u32 {
    CHANGES.load(Ordering::Acquire)
}

/// The apps whose icon changed after change `seen`; `None` when that is too long ago to tell.
pub fn changed_since(seen: u32) -> Option<Vec<String>> {
    let log = CHANGED.lock().unwrap_or_else(PoisonError::into_inner);
    let now = CHANGES.load(Ordering::Acquire);
    if now == seen {
        return Some(Vec::new());
    }
    let oldest = log.first().map_or(now + 1, |(change, _)| *change);
    if oldest > seen.wrapping_add(1) {
        return None;
    }
    Some(
        log.iter()
            .filter(|(change, _)| *change > seen)
            .map(|(_, app)| app.clone())
            .collect(),
    )
}

/// `hwnd` is told (`WM_APP_ICON_READY`) whenever apps' own icons change.
pub(crate) fn listen(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let mut listeners = LISTENERS.lock().unwrap_or_else(PoisonError::into_inner);
    if raw != 0 && !listeners.contains(&raw) {
        listeners.push(raw);
    }
}

/// `hwnd` is no longer told.
pub(crate) fn forget(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    LISTENERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&listener| listener != raw);
}

fn tell_listeners() {
    let listeners = LISTENERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    for raw in listeners {
        // SAFETY: Posts a message with no pointers in it; a window gone since makes it fail.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_APP_ICON_READY,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

/// The icons of `apps` are to be read again: they are drawn another way now.
pub(crate) fn changed(apps: Vec<String>) {
    if !apps.is_empty() {
        record(apps);
        tell_listeners();
    }
}

/// Another process changed the list (Settings restored icons): it is read again, and whoever
/// keeps icons is told.
pub fn reload() {
    let before = changes();
    let _ = store();
    if changes() != before {
        tell_listeners();
    }
}

/// Whether `app_id` has an icon given to it.
pub fn has(app_id: &str) -> bool {
    store().get(app_id).is_some()
}

/// The names of the apps with an icon given to them, as Settings lists them.
pub fn names() -> Vec<String> {
    store().names()
}

/// The icon given to `app_id`, at most `side` pixels wide, if it has one that reads.
pub(crate) fn icon_for(app_id: &str, side: u32) -> Option<IconBitmap> {
    icon_in(&folder()?, app_id, side)
}

fn icon_in(folder: &Path, app_id: &str, side: u32) -> Option<IconBitmap> {
    let store = store_in(folder);
    let icon = store.get(app_id)?;
    let file = icon.file.clone();
    let path = store.path_of(folder, app_id)?;
    let kept = READ
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(name, _)| *name == file)
        .map(|(_, bitmap)| bitmap.clone());
    let bitmap = match kept {
        Some(bitmap) => bitmap,
        None => {
            let bitmap = read_file(&path).ok()?;
            let mut read = READ.lock().unwrap_or_else(PoisonError::into_inner);
            let listed: Vec<&str> = store.icons.iter().map(|icon| icon.file.as_str()).collect();
            read.retain(|(name, _)| listed.contains(&name.as_str()));
            read.push((file, bitmap.clone()));
            bitmap
        }
    };
    Some(downscale_area_premul(bitmap, side.max(16)))
}

/// The icon given to the app `target` starts (a launcher entry: a shortcut or a program), if it
/// has one. COM is to be started on this thread.
pub(crate) fn icon_for_target(target: &str, side: u32) -> Option<IconBitmap> {
    if store().icons.is_empty() {
        return None;
    }
    let app_id = match crate::started_app::started_app(target)? {
        StartedApp::Program(path) => normalize_app_id(&path, ""),
        StartedApp::Updated { exe, .. } => normalize_app_id(&exe, ""),
        StartedApp::Package { .. } => return None,
    };
    icon_for(&app_id, side)
}

fn read_file(path: &Path) -> Result<IconBitmap, CustomIconError> {
    let size = std::fs::metadata(path)
        .map_err(|_| CustomIconError::Unreadable)?
        .len();
    if size == 0 || size > MAX_FILE_BYTES {
        return Err(CustomIconError::Unreadable);
    }
    let bytes = std::fs::read(path).map_err(|_| CustomIconError::Unreadable)?;
    read_picture(&bytes).ok_or(CustomIconError::Unreadable)
}

/// The picture in `bytes` as an icon: square (a picture that is not is centred whole), at most
/// `KEPT_SIDE` wide. `None` when it is no picture that reads. COM is to be started on this
/// thread.
pub(crate) fn read_picture(bytes: &[u8]) -> Option<IconBitmap> {
    let picture = if is_icns(bytes) {
        // The largest picture in it that reads: a JPEG 2000 one may have no decoder here.
        read_icns(bytes)
            .ok()?
            .into_iter()
            .find_map(|image| match image {
                IcnsImage::Encoded { data, .. } => decode(&data),
                IcnsImage::Rgba { side, rgba } => rgba_to_bitmap(side, &rgba),
            })?
    } else {
        decode(bytes)?
    };
    let square = fit_square(picture);
    square
        .is_valid()
        .then(|| downscale_area_premul(crate::app_icons::without_margin(square), KEPT_SIDE))
}

/// Decodes a picture with Windows' decoders: of the pictures in it (an `.ico` has several), the
/// largest.
fn decode(bytes: &[u8]) -> Option<IconBitmap> {
    // SAFETY: WIC objects are made and used on this thread only, over a slice that outlives
    // the stream.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let count = decoder.GetFrameCount().ok()?.clamp(1, 64);
        let mut best: Option<(u64, u32)> = None;
        for index in 0..count {
            let Ok(frame) = decoder.GetFrame(index) else {
                continue;
            };
            let (mut w, mut h) = (0u32, 0u32);
            if frame.GetSize(&mut w, &mut h).is_ok() {
                let area = u64::from(w) * u64::from(h);
                if best.is_none_or(|(kept, _)| area > kept) {
                    best = Some((area, index));
                }
            }
        }
        let frame = decoder.GetFrame(best?.1).ok()?;
        let source: IWICBitmapSource = frame.cast().ok()?;
        let bitmap = crate::finder_fs::wic_source_to_scaled_bitmap(
            &factory,
            &source,
            DECODED_SIDE,
            DECODED_SIDE,
        )
        .ok()?;
        bitmap.is_valid().then_some(bitmap)
    }
}

/// A new name for each copy, so a picture in use is never written over.
fn stamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64)
}

/// Gives `app_id` (called `name` in the Dock) the picture at `source`: read to know it is good,
/// copied into the icons folder and listed. COM is to be started on this thread.
pub fn set_from_file(app_id: &str, name: &str, source: &Path) -> Result<(), CustomIconError> {
    set_in(
        &folder().ok_or(CustomIconError::NotKept)?,
        app_id,
        name,
        source,
    )
}

fn set_in(folder: &Path, app_id: &str, name: &str, source: &Path) -> Result<(), CustomIconError> {
    let size = std::fs::metadata(source)
        .map_err(|_| CustomIconError::Unreadable)?
        .len();
    if size == 0 || size > MAX_FILE_BYTES {
        return Err(CustomIconError::Unreadable);
    }
    let bytes = std::fs::read(source).map_err(|_| CustomIconError::Unreadable)?;
    let bitmap = read_picture(&bytes).ok_or(CustomIconError::Unreadable)?;
    std::fs::create_dir_all(folder).map_err(|_| CustomIconError::NotKept)?;
    let ext = source
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| if is_icns(&bytes) { "icns" } else { "img" }.to_string());
    let file = custom_icon_file_name(app_id, &ext, stamp());
    let copy = folder.join(&file);
    std::fs::write(&copy, &bytes).map_err(|_| CustomIconError::NotKept)?;

    let mut store = store_in(folder);
    let replaced = store.set(app_id, name, &file);
    if store.save(folder).is_err() {
        let _ = std::fs::remove_file(&copy);
        return Err(CustomIconError::NotKept);
    }
    if let Some(old) = replaced {
        let _ = std::fs::remove_file(folder.join(old));
    }
    READ.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((file, bitmap));
    keep(folder, store);
    record(vec![app_id.to_ascii_lowercase()]);
    tell_listeners();
    Ok(())
}

/// Gives `app_id` its own icon back. Returns whether it had another.
pub fn restore(app_id: &str) -> bool {
    restore_where(|icon_app| icon_app.eq_ignore_ascii_case(app_id))
}

/// Gives every app its own icon back. Returns whether any had another.
pub fn restore_all() -> bool {
    restore_where(|_| true)
}

fn restore_where(which: impl Fn(&str) -> bool) -> bool {
    folder().is_some_and(|folder| restore_in(&folder, which))
}

fn restore_in(folder: &Path, which: impl Fn(&str) -> bool) -> bool {
    let mut store = store_in(folder);
    let apps: Vec<String> = store
        .icons
        .iter()
        .filter(|icon| which(&icon.app_id))
        .map(|icon| icon.app_id.clone())
        .collect();
    if apps.is_empty() {
        return false;
    }
    let files: Vec<String> = apps.iter().filter_map(|app| store.remove(app)).collect();
    if store.save(folder).is_err() {
        return false;
    }
    for file in &files {
        let _ = std::fs::remove_file(folder.join(file));
    }
    READ.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|(name, _)| !files.contains(name));
    keep(folder, store);
    record(apps);
    tell_listeners();
    true
}

/// Tells Settings, if it is open, that the list changed.
fn tell_settings() {
    let _ = send_settings_message(
        &default_settings_pipe_name(),
        &SettingsMessage::CustomIconsChanged,
    );
}

/// Tells the Dock (from Settings) that the list changed.
pub fn tell_dock() {
    let _ = send_finder_message(
        &default_dock_pipe_name(),
        &FinderMessage::CustomIconsChanged,
    );
}

/// What the Dock asks for when an app's icon is to be changed.
pub struct ChangeIconRequest {
    pub app_id: String,
    pub app_name: String,
    /// Where an error shows: the Dock's display.
    pub monitor_rect: ScreenRect,
    pub dpi_scale: f32,
    pub theme: DockTheme,
    pub lang: Language,
    /// The Dock's glass, for the error to be carved from.
    pub capture: Option<CaptureSource>,
}

/// Asks for a picture with Windows' file picker and gives it to the app, on a thread of its own:
/// the Dock goes on meanwhile. A picture that cannot be used says why on the Dock's glass. Only
/// one picker is open at a time.
pub fn spawn_change_icon(request: ChangeIconRequest) {
    if PICKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("mako-icon-picker".into())
        .stack_size(1024 * 1024)
        .spawn(move || {
            let _com = ComStaGuard::init();
            let strings = ui_strings(request.lang);
            let title = fill(strings.custom_icon_choose_title, &[&request.app_name]);
            if let Some(path) = pick_picture(&title, strings.custom_icon_pictures) {
                match set_from_file(&request.app_id, &request.app_name, &path) {
                    Ok(()) => tell_settings(),
                    Err(error) => show_error(&request, &path, error),
                }
            }
            PICKING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        PICKING.store(false, Ordering::Release);
    }
}

/// Gives `app_id` its own icon back, off the Dock's thread.
pub fn spawn_restore_icon(app_id: String) {
    let _ = std::thread::Builder::new()
        .name("mako-icon-restore".into())
        .spawn(move || {
            if restore(&app_id) {
                tell_settings();
            }
        });
}

fn show_error(request: &ChangeIconRequest, path: &Path, error: CustomIconError) {
    let strings = ui_strings(request.lang);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = if name.chars().count() > SHOWN_NAME_CHARS {
        let mut short: String = name.chars().take(SHOWN_NAME_CHARS - 1).collect();
        short.push('…');
        short
    } else {
        name
    };
    let title = fill(strings.custom_icon_error_title, &[&name]);
    let body = match error {
        CustomIconError::Unreadable => strings.custom_icon_error_unreadable,
        CustomIconError::NotKept => strings.custom_icon_error_keep,
    };
    let dcomp = DCompContext::new();
    let _ = crate::glass_panels::show_confirm_dialog(
        request.monitor_rect,
        &request.theme,
        request.dpi_scale,
        &title,
        body,
        strings.ok_btn,
        "",
        false,
        GlassBackdropContext {
            dcomp_ctx: dcomp.as_ref(),
            capture_source: request.capture.as_ref(),
            host_backdrop: None,
            liquid_droplet: false,
            dock_material: true,
            hands_back_foreground: false,
            instant_open: false,
        },
    );
}

/// The file kinds the picker offers: every kind Windows has a decoder for, and `.icns`.
fn picture_patterns() -> String {
    let mut ends: Vec<String> = decoder_extensions();
    if ends.is_empty() {
        ends = CUSTOM_ICON_EXTENSIONS
            .iter()
            .map(|end| (*end).to_string())
            .collect();
    }
    ends.push("icns".into());
    ends.sort();
    ends.dedup();
    ends.iter()
        .map(|end| format!("*.{end}"))
        .collect::<Vec<_>>()
        .join(";")
}

/// The extensions of the pictures Windows' decoders read, lowercase, without the dot.
fn decoder_extensions() -> Vec<String> {
    let mut ends = Vec::new();
    // SAFETY: WIC objects are made and used on this thread only; each buffer outlives its call.
    unsafe {
        let Ok(factory) = CoCreateInstance::<_, IWICImagingFactory>(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        ) else {
            return ends;
        };
        let Ok(decoders) = factory
            .CreateComponentEnumerator(WICDecoder.0 as u32, WICComponentEnumerateDefault.0 as u32)
        else {
            return ends;
        };
        loop {
            let mut item = [None];
            let mut fetched = 0u32;
            if decoders.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(info) = item[0]
                .take()
                .and_then(|unknown| unknown.cast::<IWICBitmapCodecInfo>().ok())
            else {
                continue;
            };
            let mut text = [0u16; 512];
            let mut len = 0u32;
            if info.GetFileExtensions(&mut text, &mut len).is_err() {
                continue;
            }
            let len = (len as usize).min(text.len());
            let list = String::from_utf16_lossy(&text[..len]);
            for end in list.trim_end_matches('\0').split(',') {
                let end = end.trim().trim_start_matches('.').to_ascii_lowercase();
                if !end.is_empty() && end.chars().all(|c| c.is_ascii_alphanumeric()) {
                    ends.push(end);
                }
            }
        }
    }
    ends
}

/// Windows' file picker for one picture; `None` when it is closed without one.
fn pick_picture(title: &str, kinds: &str) -> Option<PathBuf> {
    let patterns = HSTRING::from(picture_patterns());
    let kinds = HSTRING::from(kinds);
    let title = HSTRING::from(title);
    // SAFETY: COM STA is started on this thread; the strings outlive the dialog.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let options = dialog.GetOptions().unwrap_or_default();
        dialog
            .SetOptions(options | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST)
            .ok()?;
        let _ = dialog.SetClientGuid(&PICKER_GUID);
        let _ = dialog.SetTitle(&title);
        let filter = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(kinds.as_ptr()),
            pszSpec: PCWSTR(patterns.as_ptr()),
        }];
        let _ = dialog.SetFileTypes(&filter);
        dialog.Show(None).ok()?;
        let item = dialog.GetResult().ok()?;
        let text = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = text.to_string().ok();
        CoTaskMemFree(Some(text.0.cast::<c_void>()));
        path.map(PathBuf::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests that count changes or use the list one at a time: both are the process's own.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn temp_folder(tag: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "mako-custom-icons-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        folder
    }

    #[test]
    fn changes_say_which_apps_until_they_are_too_old_to_tell() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = changes();
        record(vec!["one".into()]);
        record(vec!["two".into(), "three".into()]);
        let mut apps = changed_since(seen).unwrap();
        apps.sort();
        assert_eq!(apps, ["one", "three", "two"]);
        assert_eq!(changed_since(changes()).unwrap(), Vec::<String>::new());
        record(Vec::new());
        assert_eq!(changed_since(changes()).unwrap(), Vec::<String>::new());
        for n in 0..CHANGES_KEPT + 1 {
            record(vec![format!("app{n}")]);
        }
        assert_eq!(changed_since(seen), None);
    }

    #[test]
    fn a_picture_given_to_an_app_is_kept_read_and_given_back() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let _com = ComStaGuard::init();
        let folder = temp_folder("keep");
        let source_dir = temp_folder("source");
        std::fs::create_dir_all(&source_dir).unwrap();
        let picture = source_dir.join("Blue Square.PNG");
        std::fs::write(
            &picture,
            crate::test_png::encode_png(4, 4, &[0, 0, 255].repeat(16)),
        )
        .unwrap();
        let broken = source_dir.join("broken.icns");
        std::fs::write(&broken, b"icns\0\0\0\x10ic08\0\0\0\x20").unwrap();

        let seen = changes();
        set_in(&folder, "Notes", "Notes", &picture).unwrap();
        assert!(changed_since(seen).unwrap().contains(&"notes".to_string()));
        // Copied under a name of its own, listed by the app's id, and read back from disk.
        let listed = CustomIconStore::load(&folder);
        let file = listed.get("notes").unwrap().file.clone();
        assert!(file.starts_with("notes-") && file.ends_with(".png"));
        assert!(folder.join(&file).is_file());
        assert_eq!(listed.get("notes").unwrap().name, "Notes");
        let icon = icon_in(&folder, "NOTES", 84).unwrap();
        assert_eq!((icon.width, icon.height), (4, 4));
        assert_eq!(icon.bgra_premul[0], 0xFF00_00FF);

        // Given another: the first copy goes.
        set_in(&folder, "notes", "Notes", &picture).unwrap();
        let second = CustomIconStore::load(&folder)
            .get("notes")
            .unwrap()
            .file
            .clone();
        assert_ne!(second, file);
        assert!(!folder.join(&file).exists());

        // A damaged picture is turned down and leaves nothing behind.
        assert_eq!(
            set_in(&folder, "other", "Other", &broken),
            Err(CustomIconError::Unreadable)
        );
        assert_eq!(
            set_in(&folder, "other", "Other", &source_dir.join("missing.png")),
            Err(CustomIconError::Unreadable)
        );
        assert!(CustomIconStore::load(&folder).get("other").is_none());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);

        // Given back: listed no more, its copy gone, no icon to read.
        assert!(restore_in(&folder, |app| app == "notes"));
        assert!(!restore_in(&folder, |app| app == "notes"));
        assert!(CustomIconStore::load(&folder).icons.is_empty());
        assert!(!folder.join(&second).exists());
        assert!(icon_in(&folder, "notes", 84).is_none());

        let _ = std::fs::remove_dir_all(&folder);
        let _ = std::fs::remove_dir_all(&source_dir);
    }

    #[test]
    fn pictures_read_whole_and_damaged_ones_do_not() {
        let _com = ComStaGuard::init();
        // A 3 × 1 PNG of red: centred on a 3 × 3 square.
        let png = crate::test_png::encode_png(3, 1, &[255, 0, 0].repeat(3));
        let icon = read_picture(&png).unwrap();
        assert_eq!((icon.width, icon.height), (3, 3));
        assert_eq!(icon.bgra_premul[0] >> 24, 0);
        assert_eq!(icon.bgra_premul[4], 0xFFFF_0000);

        // The same PNG inside an `.icns`.
        let mut part = b"ic07".to_vec();
        part.extend_from_slice(&((png.len() + 8) as u32).to_be_bytes());
        part.extend_from_slice(&png);
        let mut icns = b"icns".to_vec();
        icns.extend_from_slice(&((part.len() + 8) as u32).to_be_bytes());
        icns.extend_from_slice(&part);
        assert_eq!(read_picture(&icns).unwrap(), icon);

        assert!(read_picture(b"not a picture").is_none());
        assert!(read_picture(&png[..png.len() / 2]).is_none());
        assert!(read_picture(&icns[..20]).is_none());
        assert!(read_picture(&[]).is_none());
    }

    /// Reads the picture at `MAKO_ICON_FILE` as an app's icon and writes what the Dock gets, over
    /// a checkerboard, to `MAKO_ICON_OUT` (PNG):
    /// `MAKO_ICON_FILE=<in> MAKO_ICON_OUT=<out.png> cargo test -p platform-windows custom_icon_preview -- --ignored`
    #[test]
    #[ignore = "writes a PNG for manual review"]
    fn custom_icon_preview() {
        let (Some(file), Some(out)) = (
            std::env::var_os("MAKO_ICON_FILE"),
            std::env::var_os("MAKO_ICON_OUT"),
        ) else {
            return;
        };
        let _com = ComStaGuard::init();
        let icon = read_picture(&std::fs::read(file).unwrap()).expect("a picture that reads");
        let mut rgb = Vec::with_capacity(icon.bgra_premul.len() * 3);
        for (i, &pixel) in icon.bgra_premul.iter().enumerate() {
            let (x, y) = (i as u32 % icon.width, i as u32 / icon.width);
            let back: u32 = if (x / 16 + y / 16) % 2 == 0 {
                0xCC
            } else {
                0x88
            };
            let alpha = pixel >> 24;
            for shift in [16, 8, 0] {
                let channel = (pixel >> shift) & 0xFF;
                rgb.push((channel + back * (255 - alpha) / 255).min(255) as u8);
            }
        }
        std::fs::write(
            out,
            crate::test_png::encode_png(icon.width, icon.height, &rgb),
        )
        .unwrap();
    }

    #[test]
    fn the_picker_offers_pictures_and_mac_icons() {
        let _com = ComStaGuard::init();
        let patterns = picture_patterns();
        assert!(patterns.contains("*.icns"));
        assert!(patterns.contains("*.png"));
        assert!(!patterns.contains(' '));
    }
}

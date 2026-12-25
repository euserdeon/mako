//! Reusable Win32 file and folder dialog abstraction shared across all native Mako apps.
//!
//! Centralizes Open File, Save File, and Pick Folder requests into a single typed
//! [`FileDialogRequest`] entry point so Notes, Settings, Sonari, Custom Icons, and Dock Stacks
//! share one consistent dialog pipeline (no duplicated COM `IFileDialog` code).

use std::ffi::{OsString, c_void};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicU64, Ordering};

use finder_core::{PickerFilter, PickerMode, PickerRequest, PickerResult};
use shell_core::{DockConfig, ScreenRect};
use windows::Win32::Foundation::{HANDLE, HWND, RECT, WAIT_FAILED, WAIT_OBJECT_0};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetActiveWindow, IsWindowEnabled};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST,
    FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog,
    IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetWindowRect, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, PostQuitMessage, QS_ALLINPUT, SetForegroundWindow, TranslateMessage,
    WM_QUIT,
};
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::app_window::allow_foreground_handoff;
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

pub(crate) struct StaGuard(bool);

impl StaGuard {
    pub(crate) fn init() -> Self {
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

/// What is asked of a Finder that is opened to choose, and where it leaves the answer. Gone with this.
pub(crate) struct Exchange {
    request: TempFileGuard,
    result: TempFileGuard,
}

impl Exchange {
    pub(crate) fn new(asks: &PickerRequest) -> Option<Self> {
        let nonce = PICKER_NONCE.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let place = |what: &str| {
            TempFileGuard(std::env::temp_dir().join(format!("mako-picker-{what}-{pid}-{nonce}.json")))
        };
        let exchange = Self { request: place("req"), result: place("res") };
        std::fs::write(&exchange.request.0, serde_json::to_string(asks).ok()?).ok()?;
        Some(exchange)
    }

    pub(crate) fn args(&self) -> [OsString; 4] {
        [
            "--picker-request".into(),
            self.request.0.clone().into(),
            "--picker-result".into(),
            self.result.0.clone().into(),
        ]
    }

    /// `None` when the Finder ended with no answer, as when it fails. That nothing was chosen is one.
    pub(crate) fn answer(&self) -> Option<PickerResult> {
        serde_json::from_str(&std::fs::read_to_string(&self.result.0).ok()?).ok()
    }
}

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

static PICKER_NONCE: AtomicU64 = AtomicU64::new(1);

fn to_picker_request(req: &FileDialogRequest) -> PickerRequest {
    let mode = match req.mode {
        FileDialogMode::OpenFile => PickerMode::OpenFile,
        FileDialogMode::SaveFile => PickerMode::SaveFile,
        FileDialogMode::PickFolder => PickerMode::PickFolder,
    };
    let filters = req
        .filters
        .iter()
        .map(|f| PickerFilter::new(&f.label, &f.spec))
        .collect();
    PickerRequest {
        mode,
        title: req.title.clone(),
        filters,
        default_ext: req.default_ext.clone(),
        default_name: req.default_name.clone(),
        initial_dir: req.initial_dir.clone(),
        over: req.owner.or_else(window_of_this_thread).and_then(rect_of),
        ..Default::default()
    }
}

/// The window this thread has in front, for a request that names none.
fn window_of_this_thread() -> Option<HWND> {
    // SAFETY: a pure query of this thread's own input state.
    let window = unsafe { GetActiveWindow() };
    (!window.is_invalid()).then_some(window)
}

pub(crate) fn rect_of(window: HWND) -> Option<ScreenRect> {
    let mut rect = RECT::default();
    // SAFETY: a pure query into a stack local; a window that is gone only makes it fail.
    unsafe { GetWindowRect(window, &mut rect) }.ok()?;
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    (width > 0 && height > 0).then(|| ScreenRect::new(rect.left, rect.top, width, height))
}

/// A window that takes no input while a picker it asked for is open, as under Windows' own dialog.
struct Held(HWND);

impl Held {
    fn window(window: HWND) -> Option<Self> {
        // SAFETY: plain calls on a window of this process. One already held stays with who did it.
        unsafe {
            if !IsWindowEnabled(window).as_bool() {
                return None;
            }
            let _ = EnableWindow(window, false);
        }
        Some(Self(window))
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: as above. The picker gave the right to come forward away before it closed.
        unsafe {
            let _ = EnableWindow(self.0, true);
            let _ = SetForegroundWindow(self.0);
        }
    }
}

/// Waits for the picker to end while the windows of this thread go on drawing: most of those who
/// ask do it from the thread of their window, which would freeze (and a video in Sonari with it).
fn wait_alive(picker: &mut Child) -> Option<ExitStatus> {
    let ended = [HANDLE(picker.as_raw_handle())];
    loop {
        // SAFETY: the handle is the child's, which outlives the wait.
        let woke = unsafe {
            MsgWaitForMultipleObjectsEx(Some(&ended), INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
        };
        if woke == WAIT_OBJECT_0 || woke == WAIT_FAILED {
            return picker.wait().ok();
        }
        let mut msg = MSG::default();
        // SAFETY: takes and dispatches this thread's own messages.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == WM_QUIT {
                // The program ends: its own loop has to hear it, and nobody waits for an answer.
                let _ = picker.kill();
                let _ = picker.wait();
                // SAFETY: posts to this thread's own queue.
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
                return None;
            }
            // SAFETY: as above.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

fn prefers_mako_finder_for_dialogs() -> bool {
    let path = crate::chosen_dock_config().unwrap_or_else(|| {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MakoShell")
            .join("dock.json")
    });
    let Ok(raw) = std::fs::read_to_string(path) else {
        return true;
    };
    DockConfig::from_json_str(&raw).map_or(true, |cfg| {
        cfg.appearance().defaults.finder_for_mako_folders
    })
}

fn resolve_finder_picker_exe() -> Option<PathBuf> {
    prefers_mako_finder_for_dialogs()
        .then(crate::default_apps::finder_exe_path)
        .flatten()
}

/// Runs `mako-finder.exe` in modal picker mode and parses its JSON result.
///
/// Returns `Ok(Some(path))` on confirm, `Ok(None)` when the user cancelled, or `Err(())` when
/// spawning or protocol exchange failed (triggering transparent fallback to `show_native`).
fn show_finder_picker(finder_exe: &Path, req: &FileDialogRequest) -> Result<Option<PathBuf>, ()> {
    let exchange = Exchange::new(&to_picker_request(req)).ok_or(())?;
    allow_foreground_handoff();
    let mut picker = Command::new(finder_exe).args(exchange.args()).spawn().map_err(|_| ())?;
    let held = req
        .owner
        .or_else(window_of_this_thread)
        .and_then(Held::window);
    let status = wait_alive(&mut picker);
    drop(held);
    match status {
        Some(status) if status.success() => {}
        Some(_) => return Err(()),
        None => return Ok(None),
    }

    let parsed = exchange.answer().ok_or(())?;
    Ok(validate_picker_result(req.mode, parsed.chosen))
}

fn validate_picker_result(mode: FileDialogMode, chosen: Option<PathBuf>) -> Option<PathBuf> {
    let path = chosen?;
    match mode {
        FileDialogMode::OpenFile => path.is_file().then_some(path),
        FileDialogMode::PickFolder => path.is_dir().then_some(path),
        FileDialogMode::SaveFile => Some(path),
    }
}

/// Executes a file or folder dialog request, preferring Mako Finder's modal Picker when enabled
/// and available, with transparent fallback to Windows' native `IFileDialog`.
pub(crate) fn show(req: &FileDialogRequest) -> Option<PathBuf> {
    if let Some(finder_exe) = resolve_finder_picker_exe()
        && let Ok(outcome) = show_finder_picker(&finder_exe, req)
    {
        return outcome;
    }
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

    #[test]
    fn converts_request_to_finder_picker_protocol_and_falls_back_on_missing_exe() {
        let mut req = FileDialogRequest::save_file(
            &[("Markdown", "*.md"), ("HTML", "*.html")],
            Some("md"),
            Some("nota.md"),
        );
        req.title = Some("Export".into());
        req.initial_dir = Some(PathBuf::from(r"C:\Temp"));

        let converted = to_picker_request(&req);
        assert_eq!(converted.mode, PickerMode::SaveFile);
        assert_eq!(converted.title.as_deref(), Some("Export"));
        assert_eq!(converted.default_ext.as_deref(), Some("md"));
        assert_eq!(converted.default_name.as_deref(), Some("nota.md"));
        assert_eq!(converted.initial_dir, Some(PathBuf::from(r"C:\Temp")));
        assert_eq!(converted.filters.len(), 2);

        // A missing Finder executable must return Err so callers transparently fall back to native.
        let missing = Path::new(r"C:\__mako_nonexistent__\mako-finder.exe");
        assert!(show_finder_picker(missing, &req).is_err());

        // Validation enforces mode semantics without touching the UI.
        let existing_dir = std::env::temp_dir();
        assert_eq!(
            validate_picker_result(FileDialogMode::PickFolder, Some(existing_dir.clone())),
            Some(existing_dir.clone())
        );
        assert_eq!(
            validate_picker_result(FileDialogMode::OpenFile, Some(existing_dir.clone())),
            None
        );
        assert_eq!(
            validate_picker_result(FileDialogMode::SaveFile, Some(existing_dir.join("out.md"))),
            Some(existing_dir.join("out.md"))
        );
    }
}

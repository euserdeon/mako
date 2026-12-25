#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Finder entry point (`mako-finder.exe`).
//!
//! Zero `unsafe` in this binary crate; all OS interop lives strictly inside `platform-windows`.

#[cfg(windows)]
mod measure;
#[cfg(windows)]
mod perf;

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-finder currently targets Windows (Linux Wayland window host planned for F4)");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    windows_finder::run()
}

#[cfg(windows)]
mod windows_finder {
    use std::collections::{HashMap, HashSet, VecDeque};
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::ops::Range;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    use anyhow::Context;
    use finder_core::{
        DriveConnectionState, FileEntry, FileKind, FinderConfig, FinderLocation, FinderModel,
        FinderThemeMode, LocalDateTime, PickerMode, PickerRequest, PickerResult, PickerState,
        QuickLookContent, SearchTerms, TagStore, UndoAction, ViewMode,
        TRASH_NAME, compute_duplicate_name, expand_folder_input, is_in_the_trash,
        unix_secs_to_local_datetime,
    };
    use finder_render::quick_look::film_rect;
    use finder_render::{
        FileIconVariant, FinderRenderContext, FinderRenderer, IconLruCache, PlayingFilm, frame_film_thumbnail,
        frame_image_thumbnail, frame_pdf_thumbnail,
    };
    use finder_ui::{
        ChromeHitTarget, ContextMenuKind, DirtyRegion, FinderCommand, FinderController,
        FinderEffect, KeyCode, ListRowLayout, MenuFacts, Modifiers, MouseButton, UiInput, controller::CursorShape,
    };
    use platform_windows::finder_fs::{KeepsPictureReader, raw_entry_at};
    use platform_windows::transfer::{self, Outcome, Transfer};
    use platform_windows::video_pictures::{Film, FilmPlayer, Shown};
    use platform_windows::{Answer, disks, file_info, quick_actions, shell_files, trash};
    use platform_windows::{
        FinderBarMenu, FinderIpcServer, FinderMenuFrom, FinderMenuSpec, FinderQuestion, FinderShellWindow,
        FinderWakeHandle, FinderWindow, FinderWindowCtx, FinderWindowEvent, FinderWindowHandler, MakoAppWindow,
        SingleInstanceGuard, WallpaperProbe, Win32DirWatcher, Win32FileIconProvider,
        allow_foreground_handoff, chosen_dock_config, dialog_rect,
        Win32Filesystem, Win32FontSource, WinCursor, WinModifiers, enable_per_monitor_v2,
        finder_vk, local_utc_offset_secs, primary_monitor_metrics, system_ui_language,
        windows_apps_use_dark_theme,
    };
    use shell_core::i18n::{active_language, desktop_strings, fill, finder_strings, ui_strings};
    use shell_core::{
        Appearance, DockConfig, GlassProfile, IconBitmap, Language, LanguagePreference, ScreenRect,
        set_active_language,
    };
    use shell_ipc::{FinderMessage, 
        DesktopMessage, DockMessage, IpcThemeMode, default_desktop_pipe_name, default_pipe_name,
        once_it_listens, send_desktop_message, send_dock_message,
    };
    use shell_ports::{FileIconPort, FilesystemPort, FontSourcePort, FsEntryRaw, KnownFolderKind, PortError, DiskKind, DriveVolume};

    use crate::measure::{Depth, Found, Measurer};
    use crate::perf;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum LaunchTarget {
        /// Open Finder at a regular directory (or default Home when `None`).
        OpenDir(PathBuf),
        /// Open the item's parent directory and highlight the item (`/select,` or `--select`).
        Reveal(PathBuf),
        /// Virtual Windows shell URI / CLSID (e.g. `shell:::{...}`, `::{CLSID}`, `search-ms:`)
        /// that must be forwarded transparently to `explorer.exe`.
        FallbackExplorer(Vec<String>),
    }

    #[derive(Debug, Default, PartialEq, Eq)]
    struct CliArgs {
        target: Option<LaunchTarget>,
        /// Optional Liquid Glass context-menu theme passed by the Dock (`--dark`/`--light`).
        glass_theme_override: Option<bool>,
        smoke_test_ms: Option<u32>,
        /// One more window beside the Finder that is open, as the *File* menu asks for.
        new_window: bool,
        perf_trace: bool,
        perf_trace_file: Option<PathBuf>,
        /// What another program of Mako's asks to have picked, and where the answer goes.
        picker_request: Option<PathBuf>,
        picker_result: Option<PathBuf>,
    }

    fn is_virtual_shell_target(raw: &str) -> bool {
        let trimmed = raw.trim().trim_matches('"');
        if trimmed.starts_with("::") {
            return true;
        }
        let lower = trimmed.to_ascii_lowercase();
        lower.starts_with("shell:")
            || lower.starts_with("search-ms:")
            || lower.starts_with("ms-settings:")
    }

    /// Whether it is Windows' name of the Recycle Bin, or its number.
    fn is_the_trash(raw: &str) -> bool {
        let name = raw.trim().trim_matches('"');
        let number = name.strip_prefix("shell:").unwrap_or(name);
        name.eq_ignore_ascii_case(TRASH_NAME)
            || number.eq_ignore_ascii_case("::{645FF040-5081-101B-9F08-00AA002F954E}")
    }

    fn clean_cli_path(raw: &str) -> PathBuf {
        let trimmed = raw.trim().trim_matches('"');
        PathBuf::from(trimmed)
    }

    fn strip_explorer_select_prefix(arg: &str) -> Option<&str> {
        let lower = arg.to_ascii_lowercase();
        if lower == "/select" || lower == "/select," {
            Some("")
        } else if lower.starts_with("/select,") {
            Some(&arg["/select,".len()..])
        } else {
            None
        }
    }

    fn strip_explorer_switch_prefix(arg: &str) -> Option<&str> {
        let lower = arg.to_ascii_lowercase();
        for prefix in ["/root,", "/e,", "/n,"] {
            if lower.starts_with(prefix) {
                return Some(&arg[prefix.len()..]);
            }
        }
        if matches!(lower.as_str(), "/e" | "/n" | "/separate") {
            return Some("");
        }
        None
    }

    /// Whether there is something to show at `path`.
    fn is_a_place(path: &Path) -> bool {
        path.exists() || FinderLocation::of_path(path.to_path_buf()) == FinderLocation::Trash
    }

    impl CliArgs {
        fn parse() -> Self {
            Self::parse_from(std::env::args().skip(1))
        }

        fn parse_from<I, S>(args: I) -> Self
        where
            I: IntoIterator<Item = S>,
            S: Into<String>,
        {
            let raw_args: Vec<String> = args.into_iter().map(Into::into).collect();
            let mut out = Self::default();
            let mut fallback_args: Vec<String> = Vec::new();
            let mut saw_virtual_target = false;
            let mut it = raw_args.iter().peekable();

            while let Some(arg) = it.next() {
                match arg.as_str() {
                    "--dark" => out.glass_theme_override = Some(true),
                    "--light" => out.glass_theme_override = Some(false),
                    "--new-window" => out.new_window = true,
                    "--perf-trace" => out.perf_trace = true,
                    "--perf-trace-file" => {
                        if let Some(p) = it.next() {
                            out.perf_trace = true;
                            out.perf_trace_file = Some(PathBuf::from(p));
                        }
                    }
                    "--smoke-test-ms" => {
                        if let Some(ms) = it.next().and_then(|v| v.parse::<u32>().ok()) {
                            out.smoke_test_ms = Some(ms.clamp(50, 30_000));
                        }
                    }
                    "--picker-request" => out.picker_request = it.next().map(PathBuf::from),
                    "--picker-result" => out.picker_result = it.next().map(PathBuf::from),
                    "--select" => {
                        if let Some(next) = it.next() {
                            fallback_args.push(format!("/select,{next}"));
                            if is_virtual_shell_target(next) {
                                saw_virtual_target = true;
                            } else if out.target.is_none() {
                                let p = clean_cli_path(next);
                                if !p.as_os_str().is_empty() {
                                    out.target = Some(LaunchTarget::Reveal(p));
                                }
                            }
                        }
                    }
                    other => {
                        fallback_args.push(other.to_string());
                        if let Some(rest) = strip_explorer_select_prefix(other) {
                            let target_raw = if rest.trim().is_empty() {
                                if let Some(next) = it.next() {
                                    fallback_args.push(next.to_string());
                                    next.as_str()
                                } else {
                                    ""
                                }
                            } else {
                                rest
                            };
                            if is_virtual_shell_target(target_raw) {
                                saw_virtual_target = true;
                            } else if out.target.is_none() {
                                let p = clean_cli_path(target_raw);
                                if !p.as_os_str().is_empty() {
                                    out.target = Some(LaunchTarget::Reveal(p));
                                }
                            }
                        } else if let Some(rest) = strip_explorer_switch_prefix(other) {
                            let rest = rest.trim();
                            if !rest.is_empty() {
                                if is_virtual_shell_target(rest) {
                                    saw_virtual_target = true;
                                } else if out.target.is_none() {
                                    out.target = Some(LaunchTarget::OpenDir(clean_cli_path(rest)));
                                }
                            }
                        } else if is_the_trash(other) {
                            out.target = out.target.or(Some(LaunchTarget::OpenDir(TRASH_NAME.into())));
                        } else if is_virtual_shell_target(other) {
                            saw_virtual_target = true;
                        } else if !other.starts_with('-') && out.target.is_none() {
                            let p = clean_cli_path(other);
                            if !p.as_os_str().is_empty() {
                                out.target = Some(LaunchTarget::OpenDir(p));
                            }
                        }
                    }
                }
            }

            if saw_virtual_target {
                out.target = Some(LaunchTarget::FallbackExplorer(fallback_args));
            }
            out
        }
    }

    fn launch_windows_explorer_fallback(args: &[String]) {
        let explorer = std::env::var_os("WINDIR")
            .map(|dir| PathBuf::from(dir).join("explorer.exe"))
            .filter(|exe| exe.is_file())
            .unwrap_or_else(|| PathBuf::from("explorer.exe"));
        let _ = std::process::Command::new(explorer).args(args).spawn();
    }

    fn appdata_dir() -> PathBuf {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join("MakoShell")
    }

    fn load_global_dock_dark_mode(base_dir: &Path) -> Option<bool> {
        let (appearance, os_dark) = load_global_dock_glass(base_dir)?;
        Some(appearance.glass_mode(os_dark).is_dark())
    }

    /// The Dock's glass settings (`dock.json`) and whether Windows is dark, so Finder's menus
    /// wear the same glass: read fresh as each menu opens, a settings change shows at once.
    fn load_global_dock_glass(base_dir: &Path) -> Option<(Appearance, bool)> {
        let path = chosen_dock_config().unwrap_or_else(|| base_dir.join("dock.json"));
        let raw = std::fs::read_to_string(path).ok()?;
        let dock_cfg = DockConfig::from_json_str(&raw).ok()?;
        Some((dock_cfg.appearance(), windows_apps_use_dark_theme()))
    }

    /// The language chosen for Mako in Settings (`dock.json`).
    fn chosen_language(base_dir: &Path) -> Language {
        load_global_dock_glass(base_dir)
            .map_or_else(LanguagePreference::default, |(appearance, _)| {
                appearance.menu_bar.language
            })
            .resolve(system_ui_language())
    }

    fn read_picker_request(path: &Path) -> anyhow::Result<PickerRequest> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read picker request {}", path.display()))?;
        serde_json::from_str(&raw).with_context(|| format!("failed to parse picker request {}", path.display()))
    }

    fn window_title(model: &FinderModel) -> String {
        if let Some(ref picker) = model.picker {
            let t = finder_strings();
            let prefix = picker.title.as_deref().unwrap_or(match picker.mode {
                PickerMode::OpenFile => t.picker_open_title,
                PickerMode::SaveFile => t.picker_save_title,
                PickerMode::PickFolder => t.picker_choose_folder_title,
            });
            return format!("{prefix} — {}", model.active_tab().title());
        }
        fill(finder_strings().window_title, &[&model.active_tab().title()])
    }

    /// The user's own folders, each by its name in the language Finder is in.
    fn discover_known_folders(fs: &Win32Filesystem) -> Vec<(KnownFolderKind, String, PathBuf)> {
        let t = finder_strings();
        [
            (KnownFolderKind::Desktop, t.desktop),
            (KnownFolderKind::Documents, t.documents),
            (KnownFolderKind::Downloads, t.downloads),
            (KnownFolderKind::Pictures, t.pictures),
            (KnownFolderKind::Music, t.music),
            (KnownFolderKind::Videos, t.videos),
            (KnownFolderKind::Home, t.home),
            (KnownFolderKind::OneDrive, "OneDrive"),
        ]
        .into_iter()
        .filter_map(|(kind, name)| {
            let path = fs.known_folder_path(kind)?;
            // Home goes by the user's name.
            let own = path.file_name().and_then(|n| n.to_str());
            let label = match kind {
                KnownFolderKind::Home => own.unwrap_or(name),
                _ => name,
            };
            Some((kind, label.to_string(), path))
        })
        .collect()
    }

    fn now_local_datetime(utc_offset_secs: i32) -> LocalDateTime {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        unix_secs_to_local_datetime(secs, utc_offset_secs)
    }

    fn friendly_location_error(location: &FinderLocation, raw: &str) -> String {
        let title = location.title();
        let lower = raw.to_ascii_lowercase();
        if lower.contains("network")
            || lower.contains("0x80070035")
            || lower.contains("0x800704cf")
            || lower.contains("0x8007003b")
            || lower.contains("0x800704b3")
        {
            fill(finder_strings().unreachable, &[&title])
        } else if lower.contains("access is denied") || lower.contains("0x80070005") {
            fill(finder_strings().access_denied, &[&title])
        } else if lower.contains("0x80070003") || lower.contains("path not found") {
            fill(finder_strings().not_found, &[&title])
        } else {
            fill(finder_strings().could_not_open, &[&title])
        }
    }

    enum FsJob {
        LoadSidebarDrives,
        LoadLocation {
            tab_id: u64,
            generation: u64,
            location: FinderLocation,
            show_hidden: bool,
            tagged_paths: Vec<PathBuf>,
        },
        LoadMillerColumn {
            tab_id: u64,
            col_idx: usize,
            dir: PathBuf,
            show_hidden: bool,
        },
        CreateFolder {
            parent: PathBuf,
        },
        /// A new folder with these files in it.
        CreateFolderWith {
            parent: PathBuf,
            paths: Vec<PathBuf>,
        },
        Rename {
            from: PathBuf,
            new_name: String,
        },
        BatchRename {
            pairs: Vec<(PathBuf, String)>,
        },
        DuplicateItems {
            sources: Vec<PathBuf>,
            copy_word: String,
        },
        ExecuteUndo {
            action: UndoAction,
        },
        ExecuteRedo {
            action: UndoAction,
        },
        TrashItems {
            paths: Vec<PathBuf>,
        },
        DeletePermanent {
            paths: Vec<PathBuf>,
        },
        PutBack {
            files: Vec<PathBuf>,
            into: Option<PathBuf>,
        },
        PathCompletions {
            input: String,
            home_dir: Option<PathBuf>,
            generation: u64,
        },
    }

    enum IconJob {
        Extension {
            key: String,
            ext: String,
            size: u32,
        },
        Path {
            key: String,
            path: PathBuf,
            size: u32,
        },
        ImageThumb {
            key: String,
            path: PathBuf,
            size: u32,
            generation: u64,
        },
        PdfThumb {
            key: String,
            path: PathBuf,
            size: u32,
            generation: u64,
        },
        FilmThumb {
            key: String,
            path: PathBuf,
            size: u32,
            generation: u64,
        },
        QuickLook {
            entry: FileEntry,
            max_w: u32,
            max_h: u32,
        },
        QuickLookPdfPage {
            path: PathBuf,
            page_index: u32,
            max_w: u32,
            max_h: u32,
        },
    }

    impl IconJob {
        /// What the picture it makes is kept under, for one of a file on show.
        fn key(&self) -> Option<&str> {
            match self {
                Self::Extension { key, .. }
                | Self::Path { key, .. }
                | Self::ImageThumb { key, .. }
                | Self::PdfThumb { key, .. }
                | Self::FilmThumb { key, .. } => Some(key),
                Self::QuickLook { .. } | Self::QuickLookPdfPage { .. } => None,
            }
        }
    }

    enum WorkerMsg {
        /// Files to copy or move, and those whose names are taken where they go.
        NamesTaken { order: Transfer, taken: Vec<PathBuf> },
        DrivesLoaded(Vec<shell_ports::DriveVolume>),
        LocationChunk {
            tab_id: u64,
            generation: u64,
            location: FinderLocation,
            entries: Vec<FsEntryRaw>,
            is_first: bool,
        },
        LocationComplete {
            tab_id: u64,
            generation: u64,
            location: FinderLocation,
            had_entries: bool,
            free_bytes: Option<u64>,
            error: Option<String>,
        },
        LocationLoaded {
            tab_id: u64,
            generation: u64,
            location: FinderLocation,
            entries: Vec<FsEntryRaw>,
            drives: Option<Vec<shell_ports::DriveVolume>>,
            free_bytes: Option<u64>,
            error: Option<String>,
        },
        MillerColumnLoaded {
            tab_id: u64,
            col_idx: usize,
            dir: PathBuf,
            entries: Vec<FsEntryRaw>,
        },
        MutationDone {
            renamed_pairs: Vec<(PathBuf, PathBuf)>,
            created_folder: Option<PathBuf>,
            undo_record: Option<UndoAction>,
            redo_record: Option<UndoAction>,
            undo_after_redo: Option<UndoAction>,
            status_notice: Option<String>,
            error_notice: Option<String>,
        },
        /// How much is in some folders; `true` with the last of them.
        Measured { found: Vec<Found>, depth: Depth, done: bool },
        /// Something new is in the folder: it is selected, and its name can be typed at once.
        Made {
            path: PathBuf,
            rename: bool,
        },
        /// Goes to a file and selects it.
        Reveal(PathBuf),
        /// Goes into a disk that was just opened.
        Enter(PathBuf),
        Ejected(PathBuf),
        NotEjected { root: PathBuf, why: String },
        /// How many bytes a server has, and how many are free.
        ServerSpace { root: PathBuf, space: Option<(u64, u64)> },
        /// A disk has another name, or nothing in it.
        DisksChanged,
        Failed(String),
        IconReady {
            key: String,
            bitmap: IconBitmap,
        },
        QuickLookReady {
            path: PathBuf,
            content: QuickLookContent,
        },
        PathCompletionsReady {
            generation: u64,
            suggestions: Vec<PathBuf>,
        },
        DirectoryChanged(PathBuf),
    }

    /// Something was done to files: what can be undone of it, and why it was not done.
    fn deed_done(undo_record: Option<UndoAction>, error_notice: Option<String>) -> WorkerMsg {
        WorkerMsg::MutationDone {
            renamed_pairs: Vec::new(),
            created_folder: None,
            undo_record,
            redo_record: None,
            undo_after_redo: None,
            status_notice: None,
            error_notice,
        }
    }

    /// What waits for the user to say that it can be done.
    enum Asked {
        Delete(Vec<PathBuf>),
        EmptyTrash,
        /// Some of the names are taken where the files go.
        NamesTaken(Transfer),
        /// The name chosen to save with is that of a file that is there.
        SaveOver(PathBuf),
    }

    /// What to do once files were copied or moved.
    fn transferred(order: &Transfer, Outcome { pairs, failed }: Outcome) -> WorkerMsg {
        let t = finder_strings();
        let failed = failed.map(|why| fill(if order.moves { t.move_failed } else { t.copy_failed }, &[&why]));
        let moved = if order.moves { pairs.clone() } else { Vec::new() };
        // What was replaced does not come back, so that copy is not undone.
        let undo = match pairs {
            pairs if pairs.is_empty() => None,
            pairs if order.moves => Some(UndoAction::Move { pairs }),
            pairs => order.keep_both.then_some(UndoAction::Copy { pairs }),
        };
        let mut done = deed_done(undo, failed);
        if let WorkerMsg::MutationDone { renamed_pairs, .. } = &mut done {
            *renamed_pairs = moved;
        }
        done
    }

    fn execute_load_location(
        fs: &Win32Filesystem,
        location: &FinderLocation,
        show_hidden: bool,
        tagged_paths: Vec<PathBuf>,
    ) -> (Vec<FsEntryRaw>, Option<Vec<shell_ports::DriveVolume>>, Option<u64>, Option<String>) {
        match location {
            FinderLocation::Directory(dir) => match fs.list_dir(dir, show_hidden) {
                Ok(list) => (list, None, fs.disk_free_bytes(dir), None),
                Err(e) => (Vec::new(), None, None, Some(e.to_string())),
            },
            FinderLocation::Recents => match fs.list_recents(120) {
                Ok(list) => (list, None, None, None),
                Err(e) => (Vec::new(), None, None, Some(e.to_string())),
            },
            FinderLocation::Applications => match fs.list_applications() {
                Ok(list) => (list, None, None, None),
                Err(e) => (Vec::new(), None, None, Some(e.to_string())),
            },
            FinderLocation::ThisPc => match fs.list_drives() {
                Ok(drvs) => {
                    let free: u64 = drvs.iter().map(|d| d.free_bytes).sum();
                    (Vec::new(), Some(drvs), Some(free), None)
                }
                Err(e) => (Vec::new(), None, None, Some(e.to_string())),
            },
            FinderLocation::Trash => (trash::list(), None, None, None),
            FinderLocation::Tag(_) => {
                let mut list = Vec::new();
                for p in tagged_paths {
                    if let Ok(meta) = std::fs::metadata(&p) {
                        let is_dir = meta.is_dir();
                        let name = p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("")
                            .to_string();
                        let ext = if is_dir {
                            String::new()
                        } else {
                            p.extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase()
                        };
                        let modified = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map_or(0, |d| d.as_secs() as i64);
                        list.push(FsEntryRaw {
                            name,
                            path: p,
                            is_dir,
                            is_hidden: false,
                            is_system: false,
                            is_symlink: meta.file_type().is_symlink(),
                            size_bytes: if is_dir { 0 } else { meta.len() },
                            modified_unix_secs: modified,
                            created_unix_secs: modified,
                            accessed_unix_secs: 0,
                            extension: ext,
                        });
                    }
                }
                (list, None, None, None)
            }
            FinderLocation::Search { .. } => (Vec::new(), None, None, None),
        }
    }

    fn spawn_isolated_location_load(
        tab_id: u64,
        generation: u64,
        location: FinderLocation,
        show_hidden: bool,
        tx: Sender<WorkerMsg>,
        wake: FinderWakeHandle,
    ) {
        let _ = std::thread::Builder::new()
            .name("mako-net-connect".to_string())
            .spawn(move || {
                let fs = Win32Filesystem;
                let (entries, drives, free_bytes, error) =
                    execute_load_location(&fs, &location, show_hidden, Vec::new());
                let _ = tx.send(WorkerMsg::LocationLoaded {
                    tab_id,
                    generation,
                    location,
                    entries,
                    drives,
                    free_bytes,
                    error,
                });
                wake.wake();
            });
    }

    fn compute_path_completions(
        fs: &Win32Filesystem,
        input: &str,
        home_dir: Option<&Path>,
    ) -> Vec<PathBuf> {
        let Some(expanded) = expand_folder_input(input, home_dir, |k| std::env::var(k).ok())
        else {
            return Vec::new();
        };
        let raw = expanded.to_string_lossy();
        let trailing_sep = raw.ends_with('\\') || raw.ends_with('/');
        let (scan_dir, prefix) = if trailing_sep {
            (expanded.clone(), String::new())
        } else {
            let parent = expanded.parent().map(Path::to_path_buf);
            let stem = expanded
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            match parent {
                Some(p) if !p.as_os_str().is_empty() => (p, stem),
                _ => return Vec::new(),
            }
        };
        let Ok(entries) = fs.list_dir(&scan_dir, false) else {
            return Vec::new();
        };
        let mut starts: Vec<PathBuf> = Vec::new();
        let mut contains: Vec<PathBuf> = Vec::new();
        for entry in entries {
            if !entry.is_dir {
                continue;
            }
            if prefix.is_empty() {
                starts.push(entry.path);
            } else {
                let lower = entry.name.to_ascii_lowercase();
                if lower.starts_with(&prefix) {
                    starts.push(entry.path);
                } else if lower.contains(&prefix) {
                    contains.push(entry.path);
                }
            }
        }
        starts.sort();
        contains.sort();
        starts.extend(contains);
        starts.truncate(6);
        starts
    }

    fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            let dst_child = dst.join(entry.file_name());
            if ty.is_dir() {
                copy_dir_recursive(&entry.path(), &dst_child)?;
            } else {
                std::fs::copy(entry.path(), dst_child)?;
            }
        }
        Ok(())
    }

    fn duplicate_single_path(src: &Path, dst: &Path) -> std::io::Result<()> {
        if src.is_dir() {
            copy_dir_recursive(src, dst)
        } else {
            std::fs::copy(src, dst).map(|_| ())
        }
    }

    /// Executes a batch of `(from_path, new_name)` renames safely using a two-phase temporary
    /// pass when a target name matches another source in the same batch.
    fn execute_batch_rename(
        fs: &Win32Filesystem,
        pairs: &[(PathBuf, String)],
    ) -> Result<Vec<(PathBuf, PathBuf)>, String> {
        let mut staged: Vec<(PathBuf, PathBuf, String)> = Vec::with_capacity(pairs.len());
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        for (idx, (from, new_name)) in pairs.iter().enumerate() {
            let tmp_name = format!(".mako-tmp-{nonce}-{idx}");
            match fs.rename_item(from, &tmp_name) {
                Ok(tmp_path) => staged.push((from.clone(), tmp_path, new_name.clone())),
                Err(e) => {
                    // Roll back any already-staged items.
                    for (orig, tmp, _) in staged.into_iter().rev() {
                        if let Some(orig_name) = orig.file_name().and_then(|n| n.to_str()) {
                            let _ = fs.rename_item(&tmp, orig_name);
                        }
                    }
                    return Err(e.to_string());
                }
            }
        }
        let mut done: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(staged.len());
        for (orig, tmp, final_name) in staged {
            match fs.rename_item(&tmp, &final_name) {
                Ok(final_path) => done.push((orig, final_path)),
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(done)
    }

    const FS_WORKER_COUNT: usize = 3;
    const STREAM_CHUNK_SIZE: usize = 256;
    /// The pixels across of the pictures of files, whatever the view: 128 stays crisp in all.
    const THUMB_SIZE: u32 = 128;

    /// The files that have pictures asked for: those on the screen, and some around them.
    #[derive(Debug, Clone, Default, PartialEq)]
    struct InView {
        /// The folder, as it was last read.
        generation: u64,
        tab_id: u64,
        view: ViewMode,
        /// Which files the first, the last and the middle ones are: another order has others there.
        ends: u64,
        /// Those that the layout has, by place: of the tab, or of each of its columns.
        seen: Vec<Range<usize>>,
        /// Where the last scroll went, if there was one: the files there come next.
        way: Option<Way>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Way {
        Up,
        Down,
    }

    impl InView {
        /// What is on the screen now, when `self` was before it.
        fn after(&self, controller: &FinderController, generation: u64) -> Self {
            let (layout, tab) = (&controller.layout, controller.model.active_tab());
            let view = controller.model.config.view_mode;
            let span = |rows: &[ListRowLayout]| {
                rows.first().zip(rows.last()).map_or(0..0, |(first, last)| first.visible_idx..last.visible_idx + 1)
            };
            let seen = match view {
                ViewMode::List => vec![span(&layout.list_rows)],
                ViewMode::Icons | ViewMode::Gallery => {
                    let cells = &layout.icon_cells;
                    let ends = cells.first().zip(cells.last());
                    vec![ends.map_or(0..0, |(first, last)| first.visible_idx..last.visible_idx + 1)]
                }
                ViewMode::Columns => layout.miller_columns.iter().map(|column| span(&column.rows)).collect(),
            };
            let mut now = Self { generation, tab_id: tab.id, view, ends: 0, seen, way: None };
            let mut ends = DefaultHasher::new();
            for (at, seen) in now.seen.iter().enumerate().filter(|(_, seen)| !seen.is_empty()) {
                for idx in [seen.start, (seen.start + seen.end) / 2, seen.end - 1] {
                    now.file(controller, at, idx).map(|entry| &entry.path).hash(&mut ends);
                }
            }
            now.ends = ends.finish();
            let place = |of: &Self| (of.generation, of.tab_id, of.view, of.seen.len());
            if place(&now) == place(self) {
                let moves = now.seen.iter().zip(&self.seen).find(|(now, before)| now.start != before.start);
                now.way = moves.map(|(now, before)| if now.start < before.start { Way::Up } else { Way::Down });
                now.way = now.way.or(self.way);
            }
            now
        }

        /// The file at the place `idx` of the tab, or of its column `at`.
        fn file<'a>(&self, controller: &'a FinderController, at: usize, idx: usize) -> Option<&'a FileEntry> {
            let tab = controller.model.active_tab();
            match self.view {
                ViewMode::Columns => tab.miller_columns.get(at)?.entries.get(idx),
                _ => tab.visible_entry(idx),
            }
        }

        /// The files, the ones that matter most first.
        fn files<'a>(&'a self, controller: &'a FinderController) -> impl Iterator<Item = &'a FileEntry> {
            let tab = controller.model.active_tab();
            // A row of icons, or a few files of a list.
            let few = Some(controller.layout.icon_grid_cols).filter(|&columns| columns > 1).unwrap_or(8);
            let around = self.seen.iter().enumerate().flat_map(move |(at, seen)| {
                let total = match self.view {
                    ViewMode::Columns => tab.miller_columns.get(at).map_or(0, |column| column.entries.len()),
                    _ => tab.visible_len(),
                };
                let places = nearest_first(seen.clone(), total, few, self.way).into_iter();
                places.filter_map(move |idx| self.file(controller, at, idx))
            });
            // And the one that is shown at the side, wherever it is.
            around.chain(tab.active_entry_for_view(self.view))
        }
    }

    /// The places of the files `seen`, and after them those around, up to `total`: as many as are on
    /// the screen where the scroll goes, and a `few` where it comes from. Those that go away first
    /// come last.
    fn nearest_first(seen: Range<usize>, total: usize, few: usize, way: Option<Way>) -> Vec<usize> {
        let screen = seen.len().max(few);
        let (above, below) = match way {
            Some(Way::Up) => (screen, few),
            Some(Way::Down) => (few, screen),
            None => (few, few),
        };
        let above = (seen.start.saturating_sub(above)..seen.start).rev();
        let below = seen.end..(seen.end + below).min(total);
        let mut places: Vec<usize> = seen.collect();
        if way == Some(Way::Up) {
            places.extend(above);
            places.extend(below);
        } else {
            places.extend(below);
            places.extend(above);
        }
        places
    }

    /// Coalesced thread-safe wake handle so bursts of 60+ completed icons/thumbnails post ONE
    /// `WM_APP_FINDER_WAKE` instead of flooding the Win32 message queue.
    #[derive(Clone)]
    struct CoalescedWake {
        raw: FinderWakeHandle,
        pending: Arc<AtomicBool>,
    }

    impl CoalescedWake {
        fn new(raw: FinderWakeHandle) -> Self {
            Self {
                raw,
                pending: Arc::new(AtomicBool::new(false)),
            }
        }

        #[inline]
        fn wake(&self) {
            if self
                .pending
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                self.raw.wake();
            }
        }

        #[inline]
        fn clear_pending(&self) {
            self.pending.store(false, Ordering::Release);
        }
    }

    /// Priority work queue for background icon/thumbnail/Quick Look workers:
    /// 1. Quick Look previews (instant, FIFO)
    /// 2. Image/PDF thumbnails
    /// 3. Shell extension/path icons
    /// 4. Films' thumbnails, one at a time: each takes much longer, and nothing waits for it
    ///
    /// The last three have only the files that are wanted now, the first of them at the end.
    struct IconQueueInner {
        quick_look: VecDeque<IconJob>,
        thumbs: Vec<IconJob>,
        icons: Vec<IconJob>,
        films: Vec<IconJob>,
        is_filming: bool,
        /// The files are going by, and the graphics card is theirs: no film is begun.
        is_scrolling: bool,
    }

    #[derive(Clone)]
    struct IconJobQueue {
        inner: Arc<(Mutex<IconQueueInner>, Condvar)>,
    }

    impl IconJobQueue {
        fn new() -> Self {
            Self {
                inner: Arc::new((
                    Mutex::new(IconQueueInner {
                        quick_look: VecDeque::new(),
                        thumbs: Vec::with_capacity(128),
                        icons: Vec::with_capacity(64),
                        films: Vec::new(),
                        is_filming: false,
                        is_scrolling: false,
                    }),
                    Condvar::new(),
                )),
            }
        }

        /// Has the file of `job` read, to be shown large.
        fn look_at(&self, job: IconJob) {
            let (lock, cv) = &*self.inner;
            if let Ok(mut q) = lock.lock() {
                if matches!(job, IconJob::QuickLook { .. }) {
                    // Only the last file asked for is still shown.
                    q.quick_look.retain(|waiting| !matches!(waiting, IconJob::QuickLook { .. }));
                }
                q.quick_look.push_back(job);
                cv.notify_one();
            }
        }

        /// Adds `jobs` and leaves in the queue only the files that `places` has, in that order.
        /// Returns the keys of the rest: nobody makes those now, so they have to be asked for
        /// again when they are seen.
        fn want(&self, jobs: Vec<IconJob>, places: &HashMap<String, usize>) -> Vec<String> {
            let mut dropped = Vec::new();
            let (lock, cv) = &*self.inner;
            let Ok(mut q) = lock.lock() else { return dropped };
            for job in jobs {
                match job {
                    IconJob::FilmThumb { .. } => q.films.push(job),
                    IconJob::Extension { .. } | IconJob::Path { .. } => q.icons.push(job),
                    _ => q.thumbs.push(job),
                }
            }
            let IconQueueInner { thumbs, icons, films, .. } = &mut *q;
            let place = |job: &IconJob| job.key().and_then(|key| places.get(key)).copied();
            for waiting in [thumbs, icons, films] {
                let is_gone = |job: &IconJob| place(job).is_none();
                dropped.extend(waiting.iter().filter(|job| is_gone(job)).filter_map(|job| job.key().map(str::to_string)));
                waiting.retain(|job| !is_gone(job));
                waiting.sort_by_key(|job| std::cmp::Reverse(place(job)));
            }
            cv.notify_all();
            dropped
        }

        /// Whether the files are going by: films wait until they stop.
        fn set_scrolling(&self, is_scrolling: bool) {
            let (lock, cv) = &*self.inner;
            if let Ok(mut q) = lock.lock()
                && std::mem::replace(&mut q.is_scrolling, is_scrolling) != is_scrolling
            {
                cv.notify_one();
            }
        }

        fn clear_stale_thumbs(&self) {
            let (lock, _) = &*self.inner;
            if let Ok(mut q) = lock.lock() {
                q.thumbs.clear();
                q.films.clear();
            }
        }

        /// The film that was taken from the queue is done with, and the next can be.
        fn film_is_done(&self) {
            let (lock, cv) = &*self.inner;
            if let Ok(mut q) = lock.lock() {
                q.is_filming = false;
                cv.notify_one();
            }
        }

        fn pop_blocking(&self) -> Option<IconJob> {
            let (lock, cv) = &*self.inner;
            let mut q = lock.lock().ok()?;
            loop {
                if let Some(j) = q.quick_look.pop_front() {
                    return Some(j);
                }
                if let Some(j) = q.thumbs.pop() {
                    return Some(j);
                }
                if let Some(j) = q.icons.pop() {
                    return Some(j);
                }
                if !q.is_filming
                    && !q.is_scrolling
                    && let Some(j) = q.films.pop()
                {
                    q.is_filming = true;
                    return Some(j);
                }
                q = cv.wait(q).ok()?;
            }
        }
    }

    fn icon_worker_count() -> usize {
        std::thread::available_parallelism()
            .map(|n| n.get().clamp(4, 8))
            .unwrap_or(4)
    }

    fn spawn_fs_worker_pool(
        rx: Receiver<FsJob>,
        tx: Sender<WorkerMsg>,
        wake: FinderWakeHandle,
        active_load_gen: Arc<AtomicU64>,
    ) {
        let shared_rx = Arc::new(Mutex::new(rx));
        for worker_idx in 0..FS_WORKER_COUNT {
            let rx_worker = Arc::clone(&shared_rx);
            let tx_worker = tx.clone();
            let active_load_gen_w = Arc::clone(&active_load_gen);
            let _ = std::thread::Builder::new()
                .name(format!("mako-finder-fs-{worker_idx}"))
                .spawn(move || {
                    let fs = Win32Filesystem;
                    loop {
                        let job = {
                            let Ok(guard) = rx_worker.lock() else {
                                break;
                            };
                            match guard.recv() {
                                Ok(j) => j,
                                Err(_) => break,
                            }
                        };
                        match job {
                            FsJob::LoadSidebarDrives => {
                                let drives = fs.list_drives().unwrap_or_default();
                                let _ = tx_worker.send(WorkerMsg::DrivesLoaded(drives));
                                wake.wake();
                            }
                            FsJob::LoadLocation {
                                tab_id,
                                generation,
                                location,
                                show_hidden,
                                tagged_paths,
                            } => {
                                let t0 = perf::is_enabled().then(Instant::now);
                                if let FinderLocation::Directory(ref dir) = location {
                                    let mut is_first = true;
                                    let mut canceled = false;
                                    let res = fs.list_dir_streaming(
                                        dir,
                                        show_hidden,
                                        STREAM_CHUNK_SIZE,
                                        |chunk| {
                                            if active_load_gen_w.load(Ordering::Relaxed) != generation {
                                                canceled = true;
                                                return false;
                                            }
                                            if is_first && let Some(start) = t0 {
                                                perf::record("list_dir_first_chunk", start.elapsed());
                                            }
                                            let _ = tx_worker.send(WorkerMsg::LocationChunk {
                                                tab_id,
                                                generation,
                                                location: location.clone(),
                                                entries: chunk,
                                                is_first,
                                            });
                                            is_first = false;
                                            wake.wake();
                                            true
                                        },
                                    );
                                    if !canceled {
                                        let (free_bytes, error) = match res {
                                            Ok(()) => (fs.disk_free_bytes(dir), None),
                                            Err(e) => (None, Some(e.to_string())),
                                        };
                                        if let Some(start) = t0 {
                                            perf::record("list_dir", start.elapsed());
                                        }
                                        let _ = tx_worker.send(WorkerMsg::LocationComplete {
                                            tab_id,
                                            generation,
                                            location,
                                            had_entries: !is_first,
                                            free_bytes,
                                            error,
                                        });
                                        wake.wake();
                                    }
                                } else {
                                    let (entries, drives, free_bytes, error) =
                                        execute_load_location(&fs, &location, show_hidden, tagged_paths);
                                    if let Some(start) = t0 {
                                        perf::record("list_dir", start.elapsed());
                                    }
                                    let _ = tx_worker.send(WorkerMsg::LocationLoaded {
                                        tab_id,
                                        generation,
                                        location,
                                        entries,
                                        drives,
                                        free_bytes,
                                        error,
                                    });
                                    wake.wake();
                                }
                            }
                            FsJob::LoadMillerColumn {
                                tab_id,
                                col_idx,
                                dir,
                                show_hidden,
                            } => {
                                let entries = fs.list_dir(&dir, show_hidden).unwrap_or_default();
                                let _ = tx_worker.send(WorkerMsg::MillerColumnLoaded {
                                    tab_id,
                                    col_idx,
                                    dir,
                                    entries,
                                });
                                wake.wake();
                            }
                            FsJob::CreateFolder { parent } => {
                                let res = fs.create_folder(&parent, finder_strings().untitled_folder);
                                let (created_folder, undo_record, error_notice) = match res {
                                    Ok(p) => (
                                        Some(p.clone()),
                                        Some(UndoAction::CreateFolder { path: p }),
                                        None,
                                    ),
                                    Err(e) => (
                                        None,
                                        None,
                                        Some(fill(finder_strings().create_folder_failed, &[&e])),
                                    ),
                                };
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs: Vec::new(),
                                    created_folder,
                                    undo_record,
                                    redo_record: None,
                                    undo_after_redo: None,
                                    status_notice: None,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::CreateFolderWith { parent, paths } => {
                                let name = desktop_strings().new_folder_with_items;
                                let made = fs.create_folder(&parent, name).and_then(|folder| {
                                    fs.move_items(&paths, &folder).map(|()| folder)
                                });
                                let mut told = Vec::new();
                                match made {
                                    Ok(folder) => {
                                        let pairs: Vec<_> = paths
                                            .iter()
                                            .filter_map(|from| {
                                                Some((from.clone(), folder.join(from.file_name()?)))
                                            })
                                            .collect();
                                        // Undone in two steps: the files go back, then the folder goes.
                                        told.push((
                                            Vec::new(),
                                            None,
                                            Some(UndoAction::CreateFolder { path: folder.clone() }),
                                            None,
                                        ));
                                        let undo = UndoAction::Move { pairs: pairs.clone() };
                                        told.push((pairs, Some(folder), Some(undo), None));
                                    }
                                    Err(e) => {
                                        let why = fill(finder_strings().create_folder_failed, &[&e]);
                                        told.push((Vec::new(), None, None, Some(why)));
                                    }
                                }
                                for (renamed_pairs, created_folder, undo_record, error_notice) in told {
                                    let _ = tx_worker.send(WorkerMsg::MutationDone {
                                        renamed_pairs,
                                        created_folder,
                                        undo_record,
                                        redo_record: None,
                                        undo_after_redo: None,
                                        status_notice: None,
                                        error_notice,
                                    });
                                }
                                wake.wake();
                            }
                            FsJob::Rename { from, new_name } => {
                                let res = fs.rename_item(&from, &new_name);
                                let (renamed_pairs, undo_record, error_notice) = match res {
                                    Ok(to) => {
                                        let pairs = vec![(from, to)];
                                        (
                                            pairs.clone(),
                                            Some(UndoAction::Rename { pairs }),
                                            None,
                                        )
                                    }
                                    Err(e) => (
                                        Vec::new(),
                                        None,
                                        Some(fill(finder_strings().rename_failed, &[&e])),
                                    ),
                                };
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs,
                                    created_folder: None,
                                    undo_record,
                                    redo_record: None,
                                    undo_after_redo: None,
                                    status_notice: None,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::BatchRename { pairs } => {
                                let (renamed_pairs, undo_record, status_notice, error_notice) =
                                    match execute_batch_rename(&fs, &pairs) {
                                        Ok(done) => {
                                            let count = done.len();
                                            (
                                                done.clone(),
                                                Some(UndoAction::Rename { pairs: done }),
                                                Some(fill(
                                                    finder_strings().batch_renamed_count,
                                                    &[&count],
                                                )),
                                                None,
                                            )
                                        }
                                        Err(e) => (
                                            Vec::new(),
                                            None,
                                            None,
                                            Some(fill(finder_strings().rename_failed, &[&e])),
                                        ),
                                    };
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs,
                                    created_folder: None,
                                    undo_record,
                                    redo_record: None,
                                    undo_after_redo: None,
                                    status_notice,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::DuplicateItems { sources, copy_word } => {
                                let mut created_pairs = Vec::new();
                                let mut error_notice = None;
                                for src in sources {
                                    let Some(parent) = src.parent() else {
                                        continue;
                                    };
                                    let Some(orig_name) = src.file_name().and_then(|n| n.to_str())
                                    else {
                                        continue;
                                    };
                                    let dup_name = compute_duplicate_name(
                                        orig_name,
                                        src.is_dir(),
                                        &copy_word,
                                        |cand| parent.join(cand).exists(),
                                    );
                                    let dst = parent.join(dup_name);
                                    match duplicate_single_path(&src, &dst) {
                                        Ok(()) => created_pairs.push((src, dst)),
                                        Err(e) => {
                                            error_notice = Some(fill(
                                                finder_strings().duplicate_failed,
                                                &[&e],
                                            ));
                                            break;
                                        }
                                    }
                                }
                                let undo_record = (!created_pairs.is_empty())
                                    .then_some(UndoAction::Duplicate { pairs: created_pairs });
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs: Vec::new(),
                                    created_folder: None,
                                    undo_record,
                                    redo_record: None,
                                    undo_after_redo: None,
                                    status_notice: None,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::ExecuteUndo { action } => {
                                let label = action.undo_label();
                                let mut renamed_pairs = Vec::new();
                                let mut err: Option<String> = None;
                                match &action {
                                    UndoAction::Rename { pairs } => {
                                        let rev: Vec<(PathBuf, String)> = pairs
                                            .iter()
                                            .rev()
                                            .filter_map(|(orig, to)| {
                                                let name = orig.file_name()?.to_str()?.to_string();
                                                Some((to.clone(), name))
                                            })
                                            .collect();
                                        match execute_batch_rename(&fs, &rev) {
                                            Ok(done) => renamed_pairs = done,
                                            Err(e) => err = Some(e),
                                        }
                                    }
                                    UndoAction::Move { pairs } => {
                                        for (orig, moved) in pairs.iter().rev() {
                                            if let Some(orig_parent) = orig.parent() {
                                                if let Err(e) =
                                                    fs.move_items(std::slice::from_ref(moved), orig_parent)
                                                {
                                                    err = Some(e.to_string());
                                                    break;
                                                }
                                                renamed_pairs.push((moved.clone(), orig.clone()));
                                            }
                                        }
                                    }
                                    UndoAction::CreateFolder { path } => {
                                        if let Err(e) = fs.trash_items(std::slice::from_ref(path)) {
                                            err = Some(e.to_string());
                                        }
                                    }
                                    UndoAction::Duplicate { pairs } | UndoAction::Copy { pairs } => {
                                        let created: Vec<PathBuf> =
                                            pairs.iter().map(|(_, dst)| dst.clone()).collect();
                                        if let Err(e) = fs.trash_items(&created) {
                                            err = Some(e.to_string());
                                        }
                                    }
                                    UndoAction::Trash { paths } => err = trash::put_back_from(paths).err(),
                                }
                                let (redo_record, status_notice, error_notice) = match err {
                                    None => (
                                        Some(action),
                                        Some(fill(finder_strings().undid_action, &[&label])),
                                        None,
                                    ),
                                    Some(e) => (None, None, Some(e)),
                                };
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs,
                                    created_folder: None,
                                    undo_record: None,
                                    redo_record,
                                    undo_after_redo: None,
                                    status_notice,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::ExecuteRedo { action } => {
                                let label = action.redo_label();
                                let mut renamed_pairs = Vec::new();
                                let mut err: Option<String> = None;
                                match &action {
                                    UndoAction::Rename { pairs } => {
                                        let fwd: Vec<(PathBuf, String)> = pairs
                                            .iter()
                                            .filter_map(|(orig, to)| {
                                                let name = to.file_name()?.to_str()?.to_string();
                                                Some((orig.clone(), name))
                                            })
                                            .collect();
                                        match execute_batch_rename(&fs, &fwd) {
                                            Ok(done) => renamed_pairs = done,
                                            Err(e) => err = Some(e),
                                        }
                                    }
                                    UndoAction::Move { pairs } => {
                                        for (orig, moved) in pairs {
                                            if let Some(dst_parent) = moved.parent() {
                                                if let Err(e) =
                                                    fs.move_items(std::slice::from_ref(orig), dst_parent)
                                                {
                                                    err = Some(e.to_string());
                                                    break;
                                                }
                                                renamed_pairs.push((orig.clone(), moved.clone()));
                                            }
                                        }
                                    }
                                    UndoAction::CreateFolder { path } => {
                                        if let Err(e) = std::fs::create_dir_all(path) {
                                            err = Some(e.to_string());
                                        }
                                    }
                                    UndoAction::Duplicate { pairs } | UndoAction::Copy { pairs } => {
                                        for (src, dst) in pairs {
                                            if let Err(e) = duplicate_single_path(src, dst) {
                                                err = Some(e.to_string());
                                                break;
                                            }
                                        }
                                    }
                                    UndoAction::Trash { paths } => {
                                        err = fs.trash_items(paths).err().map(|e| e.to_string());
                                    }
                                }
                                let (undo_after_redo, status_notice, error_notice) = match err {
                                    None => (
                                        Some(action),
                                        Some(fill(finder_strings().redid_action, &[&label])),
                                        None,
                                    ),
                                    Some(e) => (None, None, Some(e)),
                                };
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs,
                                    created_folder: None,
                                    undo_record: None,
                                    redo_record: None,
                                    undo_after_redo,
                                    status_notice,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::TrashItems { paths } => {
                                let done = fs.trash_items(&paths);
                                let gone: Vec<PathBuf> =
                                    paths.into_iter().filter(|path| path.symlink_metadata().is_err()).collect();
                                let undo = (!gone.is_empty()).then_some(UndoAction::Trash { paths: gone });
                                let failed = done.err().map(|e| fill(finder_strings().trash_failed, &[&e]));
                                let _ = tx_worker.send(deed_done(undo, failed));
                                wake.wake();
                            }
                            FsJob::DeletePermanent { paths } => {
                                let (thrown, others): (Vec<_>, Vec<_>) =
                                    paths.into_iter().partition(|path| is_in_the_trash(path));
                                let others = fs.delete_permanent(&others).map_err(|e| e.to_string());
                                let thrown = if thrown.is_empty() { Ok(()) } else { trash::delete(&thrown) };
                                let failed = others.and(thrown).err();
                                let failed = failed.map(|e| fill(finder_strings().delete_failed, &[&e]));
                                let _ = tx_worker.send(deed_done(None, failed));
                                wake.wake();
                            }
                            FsJob::PutBack { files, into } => {
                                let failed = trash::put_back(&files, into.as_deref()).err();
                                // With no text Windows already said it.
                                let failed = failed.filter(|e| !e.is_empty());
                                let failed = failed.map(|e| fill(finder_strings().put_back_failed, &[&e]));
                                let _ = tx_worker.send(deed_done(None, failed));
                                wake.wake();
                            }
                            FsJob::PathCompletions {
                                input,
                                home_dir,
                                generation,
                            } => {
                                let suggestions =
                                    compute_path_completions(&fs, &input, home_dir.as_deref());
                                let _ = tx_worker.send(WorkerMsg::PathCompletionsReady {
                                    generation,
                                    suggestions,
                                });
                                wake.wake();
                            }
                        }
                    }
                });
        }
    }

    fn spawn_icon_worker_pool(
        queue: IconJobQueue,
        tx: Sender<WorkerMsg>,
        wake: CoalescedWake,
        active_thumb_gen: Arc<AtomicU64>,
    ) {
        let count = icon_worker_count();
        for worker_idx in 0..count {
            let q_worker = queue.clone();
            let tx_worker = tx.clone();
            let wake_worker = wake.clone();
            let thumb_gen = Arc::clone(&active_thumb_gen);
            let _ = std::thread::Builder::new()
                .name(format!("mako-finder-icons-{worker_idx}"))
                .spawn(move || {
                    let mut icons = Win32FileIconProvider::new();
                    let fs = Win32Filesystem;
                    let _reader = KeepsPictureReader::on_this_thread();
                    while let Some(job) = q_worker.pop_blocking() {
                        // Someone waits for Quick Look; the rest must not take a frame from the scroll.
                        shell_files::let_others_first(job.key().is_some());
                        match job {
                            IconJob::Extension { key, ext, size } => {
                                let t0 = perf::is_enabled().then(Instant::now);
                                let bmp = icons.get_extension_icon(&ext, size);
                                if let Some(start) = t0 {
                                    perf::record("icon_extract", start.elapsed());
                                }
                                if let Some(bitmap) = bmp {
                                    let _ = tx_worker.send(WorkerMsg::IconReady { key, bitmap });
                                    wake_worker.wake();
                                }
                            }
                            IconJob::Path { key, path, size } => {
                                let t0 = perf::is_enabled().then(Instant::now);
                                let bmp = icons.get_path_icon(&path, size);
                                if let Some(start) = t0 {
                                    perf::record("icon_extract", start.elapsed());
                                }
                                if let Some(bitmap) = bmp {
                                    let _ = tx_worker.send(WorkerMsg::IconReady { key, bitmap });
                                    wake_worker.wake();
                                }
                            }
                            IconJob::ImageThumb {
                                key,
                                path,
                                size,
                                generation,
                            } => {
                                if generation != thumb_gen.load(Ordering::Relaxed) {
                                    continue;
                                }
                                let t0 = perf::is_enabled().then(Instant::now);
                                let bmp = fs
                                    .load_image_thumbnail(&path, size)
                                    .ok()
                                    .map(|raw| frame_image_thumbnail(&raw, size));
                                if let Some(start) = t0 {
                                    perf::record("thumb_image", start.elapsed());
                                }
                                if generation != thumb_gen.load(Ordering::Relaxed) {
                                    continue;
                                }
                                if let Some(bitmap) = bmp {
                                    let _ = tx_worker.send(WorkerMsg::IconReady { key, bitmap });
                                    wake_worker.wake();
                                }
                            }
                            IconJob::PdfThumb {
                                key,
                                path,
                                size,
                                generation,
                            } => {
                                if generation != thumb_gen.load(Ordering::Relaxed) {
                                    continue;
                                }
                                let t0 = perf::is_enabled().then(Instant::now);
                                let bmp = fs
                                    .load_pdf_preview(&path, size, size)
                                    .ok()
                                    .map(|raw| frame_pdf_thumbnail(&raw, size));
                                if let Some(start) = t0 {
                                    perf::record("thumb_pdf", start.elapsed());
                                }
                                if generation != thumb_gen.load(Ordering::Relaxed) {
                                    continue;
                                }
                                if let Some(bitmap) = bmp {
                                    let _ = tx_worker.send(WorkerMsg::IconReady { key, bitmap });
                                    wake_worker.wake();
                                }
                            }
                            IconJob::FilmThumb { key, path, size, generation } => {
                                if generation == thumb_gen.load(Ordering::Relaxed) {
                                    let t0 = perf::is_enabled().then(Instant::now);
                                    // Twice as large, to be made small well.
                                    let still = fs.load_film_still(&path, size * 2, size * 2);
                                    if let Some(start) = t0 {
                                        perf::record("thumb_film", start.elapsed());
                                    }
                                    if generation == thumb_gen.load(Ordering::Relaxed)
                                        && let Ok((raw, _, _)) = still
                                    {
                                        let bitmap = frame_film_thumbnail(&raw, size);
                                        let _ = tx_worker.send(WorkerMsg::IconReady { key, bitmap });
                                        wake_worker.wake();
                                    }
                                }
                                q_worker.film_is_done();
                            }
                            IconJob::QuickLook {
                                entry,
                                max_w,
                                max_h,
                            } => {
                                let content = if entry.is_dir {
                                    let count =
                                        fs.list_dir(&entry.path, false).map_or(0, |v| v.len());
                                    QuickLookContent::FolderSummary { item_count: count }
                                } else if FileKind::is_previewable_image(&entry.extension) {
                                    match fs.load_image_preview_with_size(&entry.path, max_w, max_h)
                                    {
                                        Ok((bitmap, natural_width, natural_height)) => {
                                            QuickLookContent::Image {
                                                bitmap,
                                                natural_width,
                                                natural_height,
                                            }
                                        }
                                        Err(_) => QuickLookContent::MetadataOnly,
                                    }
                                } else if FileKind::is_previewable_film(&entry.extension) {
                                    match fs.load_film_still(&entry.path, max_w, max_h) {
                                        Ok((bitmap, natural_width, natural_height)) => {
                                            QuickLookContent::Image {
                                                bitmap,
                                                natural_width,
                                                natural_height,
                                            }
                                        }
                                        Err(_) => QuickLookContent::MetadataOnly,
                                    }
                                } else if FileKind::is_previewable_pdf(&entry.extension) {
                                    match fs.load_pdf_page_preview(&entry.path, 0, max_w, max_h) {
                                        Ok((bitmap, page_count)) => QuickLookContent::PdfPage {
                                            bitmap,
                                            page_index: 0,
                                            page_count,
                                        },
                                        Err(_) => QuickLookContent::MetadataOnly,
                                    }
                                } else if entry.kind.is_previewable_text(&entry.extension)
                                    && entry.size_bytes
                                        <= finder_render::quick_look::MAX_PREVIEW_TEXT_BYTES
                                {
                                    match fs.load_text_preview(
                                        &entry.path,
                                        finder_render::quick_look::PREVIEW_READ_LIMIT,
                                        finder_render::quick_look::PREVIEW_MAX_LINES,
                                    ) {
                                        Ok((lines, truncated)) => {
                                            QuickLookContent::Text { lines, truncated }
                                        }
                                        Err(_) => QuickLookContent::MetadataOnly,
                                    }
                                } else {
                                    QuickLookContent::MetadataOnly
                                };
                                let _ = tx_worker.send(WorkerMsg::QuickLookReady {
                                    path: entry.path,
                                    content,
                                });
                                wake_worker.wake();
                            }
                            IconJob::QuickLookPdfPage {
                                path,
                                page_index,
                                max_w,
                                max_h,
                            } => {
                                if let Ok((bitmap, page_count)) =
                                    fs.load_pdf_page_preview(&path, page_index, max_w, max_h)
                                {
                                    let clamped = page_index.min(page_count.saturating_sub(1));
                                    let _ = tx_worker.send(WorkerMsg::QuickLookReady {
                                        path,
                                        content: QuickLookContent::PdfPage {
                                            bitmap,
                                            page_index: clamped,
                                            page_count,
                                        },
                                    });
                                    wake_worker.wake();
                                }
                            }
                        }
                    }
                });
        }
    }

    struct PendingMenu {
        commands: Vec<FinderCommand>,
        paths: Vec<PathBuf>,
        facts: MenuFacts,
    }

    /// When a file was last written.
    fn written_at(path: &Path) -> Option<SystemTime> {
        std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
    }

    struct FinderApp {
        config_path: PathBuf,
        tags_path: PathBuf,
        /// Independent Liquid Glass theme for Finder's context menus/submenus (synced from Dock).
        glass_dark_mode: bool,
        /// The menus follow the Dock's glass settings (no `--dark`/`--light` override).
        glass_follows_dock: bool,
        controller: FinderController,
        renderer: FinderRenderer,
        fs: Win32Filesystem,
        fs_tx: Sender<FsJob>,
        icon_queue: IconJobQueue,
        worker_rx: Receiver<WorkerMsg>,
        ipc_rx: Receiver<DockMessage>,
        worker_tx_clone: Sender<WorkerMsg>,
        wake: FinderWakeHandle,
        coalesced_wake: CoalescedWake,
        wallpaper_dirty: Arc<AtomicBool>,
        last_glass_width: f32,
        /// The searches that go on, by tab, and what stops each.
        searches: HashMap<u64, Arc<AtomicBool>>,
        active_load_gen: Arc<AtomicU64>,
        active_thumb_gen: Arc<AtomicU64>,
        path_comp_gen: u64,
        home_dir: PathBuf,
        /// Monotonic per-tab navigation generation so abandoned/stale async loads are ignored.
        tab_load_gen: HashMap<u64, u64>,
        next_load_gen: u64,
        /// One for the folder on show, or one for the bin of each disk.
        watchers: Vec<Win32DirWatcher>,
        watched: Option<FinderLocation>,
        /// What the question on the screen is about.
        asked: Option<Asked>,
        shell_window: Option<FinderShellWindow>,
        known_folders: Vec<(KnownFolderKind, String, PathBuf)>,
        os_icons: IconLruCache,
        requested_icons: HashSet<String>,
        /// What the pictures were last asked for.
        in_view: InView,
        pending_select_and_rename: Option<PathBuf>,
        pending_reveal_path: Option<PathBuf>,
        /// What the menu that is open does by the number of its rows, and for which files.
        pending_menu: Option<PendingMenu>,
        /// The programs that open each kind of file, by its extension.
        programs: HashMap<String, Vec<String>>,
        measurer: Measurer,
        /// The servers that were asked how full they are, and did not answer yet.
        asked_servers: std::collections::HashSet<PathBuf>,
        /// The round of measures that was asked for last: of which files, and how deep.
        measured_for: Option<(u64, u64, usize, Depth)>,
        /// When each folder was measured, and its date then.
        measured_when: HashMap<PathBuf, (Instant, i64, Depth)>,
        /// One of the windows opened beside the first: nobody tells it what changed.
        is_alone: bool,
        /// When the settings and the tags on the disk were as this window has them.
        config_seen: Option<SystemTime>,
        tags_seen: Option<SystemTime>,
        frame_buf: Vec<u32>,
        width: usize,
        height: usize,
        last_tick: Instant,
        animating: bool,
        system_reduce_motion: bool,
        wallpaper: WallpaperProbe,
        /// Where the answer of a picker goes, until it is there.
        picker_result: Option<PathBuf>,
        player: FilmPlayer,
        /// The film that plays, and where.
        film: Option<PlayingFilm>,
    }

    impl Drop for FinderApp {
        fn drop(&mut self) {
            self.write_picker_result(None);
        }
    }

    impl FinderApp {
        /// Tells who asked what was picked, once: nothing, when it was given up.
        fn write_picker_result(&mut self, chosen: Option<Vec<PathBuf>>) {
            let Some(dest) = self.picker_result.take() else { return };
            let filter = self.controller.model.picker.as_ref().map_or(0, |picker| picker.active_filter);
            if let Ok(json) = serde_json::to_string(&PickerResult::new(chosen, filter)) {
                let _ = std::fs::write(dest, json);
            }
        }

        fn end_picker(&mut self, window: &mut MakoAppWindow, chosen: Option<Vec<PathBuf>>) {
            self.write_picker_result(chosen);
            // Who asked comes forward again once this window is gone.
            allow_foreground_handoff();
            window.request_close();
        }

        fn sample_wallpaper(&mut self, window: &MakoAppWindow) {
            let frame = window.window_rect();
            let sb_w = (self.controller.layout.sidebar_rect.right().round() as i32)
                .clamp(1, frame.width.max(1));
            let col = ScreenRect::new(frame.x, frame.y, sb_w, frame.height);
            let luma = self.wallpaper.luminance(col);
            if luma.is_some() && luma != self.controller.model.backdrop_luma {
                self.controller.model.backdrop_luma = luma;
                self.controller.mark_dirty(DirtyRegion::SIDEBAR);
            }
        }

        fn apply_appearance(
            &mut self,
            appearance: Appearance,
            os_dark: bool,
            window: &mut MakoAppWindow,
        ) {
            let dark_changed = self.controller.model.apply_appearance(appearance, os_dark);
            self.controller
                .set_reduced_motion(appearance.reduce_motion || self.system_reduce_motion);
            if dark_changed {
                let dark = self.controller.model.theme.mode == FinderThemeMode::Dark;
                window.set_dark_mode(dark);
            }
            let dark = self.controller.model.theme.mode == FinderThemeMode::Dark;
            window.set_glass(appearance.glass, dark);
            if self.glass_follows_dock {
                self.glass_dark_mode = appearance.glass_mode(os_dark).is_dark();
            }
            self.controller.mark_dirty(DirtyRegion::FULL);
        }
        fn save_config(&mut self, window: &MakoAppWindow) {
            // Its size and its view are its own, and not the Finder's.
            if self.controller.model.picker.is_some() {
                return;
            }
            if !window.is_maximized() && !self.is_alone {
                self.controller.model.config.window_rect = Some(window.window_rect());
            }
            let _ = self.controller.model.config.save(&self.config_path);
            self.config_seen = written_at(&self.config_path);
        }

        /// Saves the settings as the window goes. When another window changed them after this one
        /// had them, theirs stay, and only the window's place is this one's.
        fn save_as_it_goes(&mut self, window: &MakoAppWindow) {
            if written_at(&self.config_path) == self.config_seen {
                self.save_config(window);
            } else if !self.is_alone && !window.is_maximized() {
                let mut theirs = FinderConfig::load_or_create(&self.config_path);
                theirs.window_rect = Some(window.window_rect());
                let _ = theirs.save(&self.config_path);
                self.config_seen = written_at(&self.config_path);
            }
        }

        /// Takes what another window of the Finder changed while this one was behind.
        fn catch_up(&mut self, window: &mut FinderWindowCtx<'_>) {
            let mut effects = Vec::new();
            let written = written_at(&self.config_path);
            if written != self.config_seen {
                self.config_seen = written;
                let now = &self.controller.model.config;
                let mut theirs = FinderConfig::load_or_create(&self.config_path);
                theirs.theme = now.theme;
                theirs.window_rect = now.window_rect;
                self.controller.model.config = theirs;
                self.controller.model.refresh_sidebar();
                self.controller.reload_active_tab(&mut effects);
                self.controller.recompute_layout();
                self.controller.mark_dirty(DirtyRegion::FULL);
            }
            let written = written_at(&self.tags_path);
            if written != self.tags_seen {
                self.tags_seen = written;
                self.controller.model.tag_store = TagStore::load_or_default(&self.tags_path);
                self.controller.model.refresh_entry_tags();
                self.controller.mark_dirty(DirtyRegion::CONTENT);
            }
            if self.is_alone
                && let Some(base_dir) = self.config_path.parent().map(Path::to_path_buf)
            {
                if let Some((appearance, os_dark)) = load_global_dock_glass(&base_dir)
                    && appearance != self.controller.model.appearance
                {
                    self.apply_appearance(appearance, os_dark, window);
                }
                if set_active_language(chosen_language(&base_dir)) {
                    self.speak_again(window);
                }
            }
            self.dispatch_effects(window, effects);
        }

        fn save_tags(&mut self) {
            if self.controller.model.tag_store.save(&self.tags_path).is_ok() {
                self.tags_seen = written_at(&self.tags_path);
                // The desktop shows the same tags.
                let _ = std::thread::Builder::new()
                    .name("mako-finder-tags".to_string())
                    .spawn(|| {
                        let _ = send_desktop_message(
                            &default_desktop_pipe_name(),
                            &DesktopMessage::TagsChanged,
                        );
                    });
            }
        }

        /// Has a thread ask Windows for something that may take its time, and hears from it.
        fn ask_windows(&self, deed: impl FnOnce() -> Option<WorkerMsg> + Send + 'static) {
            let (tell, wake) = (self.worker_tx_clone.clone(), self.wake);
            let _ = std::thread::Builder::new().name("mako-finder-shell".to_string()).spawn(move || {
                if let Some(news) = deed() {
                    let _ = tell.send(news);
                    wake.wake();
                }
            });
        }

        /// Puts the disks that are in where they are shown, and leaves those that are gone.
        fn take_disks(&mut self, disks: Vec<shell_ports::DriveVolume>, effects: &mut Vec<FinderEffect>) {
            let model = &mut self.controller.model;
            let before: Vec<PathBuf> = model.drives.iter().map(|disk| disk.root_path.clone()).collect();
            model.rebuild_sidebar(&self.known_folders, disks);
            model.relabel_drives();
            let servers: Vec<PathBuf> = model
                .drives
                .iter()
                .filter(|disk| disk.kind == shell_ports::DiskKind::Server)
                .map(|disk| disk.root_path.clone())
                .collect();
            self.controller.disks_changed(&before, effects);
            // One that is out of reach takes long to say so: nothing waits for it.
            for root in servers {
                if self.asked_servers.insert(root.clone()) {
                    self.ask_windows(move || {
                        let space = disks::space(&root);
                        Some(WorkerMsg::ServerSpace { root, space })
                    });
                }
            }
        }

        /// Lets go of what this window has open on the disk at `root`: Windows does not eject or
        /// erase one with a folder of it being watched.
        fn let_go_of(&mut self, root: &Path) {
            self.measurer.stop();
            let lets_go = match &self.watched {
                Some(FinderLocation::Directory(dir)) => dir.starts_with(root),
                watched => watched.is_some(),
            };
            if lets_go {
                self.watchers.clear();
                self.watched = None;
            }
        }

        /// The programs that open a file. The first time for each kind they are looked for on a
        /// thread, which the menu waits for a moment only; the next menu has them.
        fn programs_for(&mut self, path: &Path) -> Vec<String> {
            let kind = path
                .extension()
                .map(|extension| extension.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if kind.is_empty() {
                return Vec::new();
            }
            if let Some(known) = self.programs.get(&kind) {
                return known.clone();
            }
            let (tell, hear) = mpsc::channel();
            let path = path.to_path_buf();
            self.ask_windows(move || {
                let _ = tell.send(shell_files::programs(&path));
                None
            });
            let Ok(found) = hear.recv_timeout(std::time::Duration::from_millis(250)) else {
                return Vec::new();
            };
            self.programs.insert(kind, found.clone());
            found
        }

        /// What a menu or a command for `paths` has to know from Windows.
        fn facts_for(&mut self, paths: &[PathBuf], with_programs: bool) -> MenuFacts {
            let can_paste = self.controller.current_writable_dir().is_some()
                && self.fs.clipboard_get_files().ok().flatten().is_some();
            let programs = match paths.first() {
                Some(first) if with_programs => self.programs_for(first),
                _ => Vec::new(),
            };
            MenuFacts { can_paste, programs }
        }

        fn next_generation_for_tab(&mut self, tab_id: u64) -> u64 {
            self.next_load_gen = self.next_load_gen.wrapping_add(1).max(1);
            self.tab_load_gen.insert(tab_id, self.next_load_gen);
            self.active_load_gen.store(self.next_load_gen, Ordering::Relaxed);
            // Cancel any in-flight thumbnail decodes from the previous directory and allow
            // uncached items to be re-requested if the user navigates back later.
            self.active_thumb_gen.fetch_add(1, Ordering::Relaxed);
            self.icon_queue.clear_stale_thumbs();
            let cached = self.os_icons.as_map();
            self.requested_icons.retain(|k| cached.contains_key(k));
            self.next_load_gen
        }

        fn sync_shell_window(&mut self) {
            if let Some(shell_window) = self.shell_window.as_mut() {
                let dir = self.controller.model.active_tab().location.as_dir_path();
                shell_window.set_directory(dir);
            }
        }

        fn sync_watcher(&mut self) {
            // Update Windows' `IShellWindows` entry immediately (even while loading) so
            // `SHOpenFolderAndSelectItems` matches this window without waiting for disk IO.
            self.sync_shell_window();
            let tab = self.controller.model.active_tab();
            // Never attach `ReadDirectoryChangesW` while loading, failed, or pointing at a network share.
            let desired = if tab.is_loading || tab.load_error.is_some() {
                None
            } else {
                let changes = match &tab.location {
                    FinderLocation::Directory(dir) => !self.controller.model.is_network_path(dir),
                    location => *location == FinderLocation::Trash,
                };
                changes.then(|| tab.location.clone())
            };
            if desired == self.watched {
                return;
            }
            let dirs = match &desired {
                Some(FinderLocation::Directory(dir)) => vec![dir.clone()],
                Some(FinderLocation::Trash) => trash::folders(),
                _ => Vec::new(),
            };
            self.watched = desired;
            self.watchers.clear();
            self.watchers.extend(dirs.into_iter().filter_map(|dir| {
                let tx = self.worker_tx_clone.clone();
                let wake = self.wake;
                Win32DirWatcher::start(dir, move |changed_dir| {
                    let _ = tx.send(WorkerMsg::DirectoryChanged(changed_dir));
                    wake.wake();
                })
            }));
        }

        fn flush_layout_perf(&mut self) {
            if perf::is_enabled() {
                for us in self.controller.drain_layout_samples_us() {
                    perf::record_us("layout_compute", us);
                }
            }
        }

        /// What makes the picture or the icon that `entry` shows, when it is not one of Mako's own.
        fn icon_job_for(entry: &FileEntry, size: u32, is_network: bool, generation: u64) -> Option<IconJob> {
            const MAX_IMAGE_THUMB_BYTES: u64 = 25 * 1024 * 1024;
            const MAX_PDF_THUMB_BYTES: u64 = 40 * 1024 * 1024;
            if entry.is_dir {
                return None;
            }
            // Local images and PDFs that are not too large, and films, of which only one place is
            // read, however long they are.
            if let Some(key) = entry.thumbnail_cache_key() {
                let (path, bytes) = (entry.path.clone(), entry.size_bytes);
                let size = THUMB_SIZE;
                return if is_network {
                    None
                } else if FileKind::is_previewable_image(&entry.extension) {
                    (bytes <= MAX_IMAGE_THUMB_BYTES).then_some(IconJob::ImageThumb { key, path, size, generation })
                } else if FileKind::is_previewable_pdf(&entry.extension) {
                    (bytes <= MAX_PDF_THUMB_BYTES).then_some(IconJob::PdfThumb { key, path, size, generation })
                } else {
                    Some(IconJob::FilmThumb { key, path, size, generation })
                };
            }
            if FileIconVariant::from_kind_and_ext(entry.kind, &entry.extension).is_macos_styled() {
                return None;
            }
            let key = entry.icon_cache_key();
            Some(if matches!(entry.extension.as_str(), "exe" | "ico" | "lnk") {
                IconJob::Path { key, path: entry.path.clone(), size }
            } else {
                IconJob::Extension { key, ext: entry.extension.clone(), size }
            })
        }

        /// Has the folders of the tab measured, when what shows says how much is in them.
        fn measure_folders(&mut self) {
            // A folder that did not change is not looked into again for this long: one that has
            // others changing deep in it all the time would never let the disk rest.
            const GOOD_FOR: std::time::Duration = std::time::Duration::from_secs(300);
            let model = &self.controller.model;
            let config = &model.config;
            let sizes = config.view_mode == finder_core::ViewMode::List && config.calculate_all_sizes;
            let counts = config.view_mode == finder_core::ViewMode::Icons && config.show_item_info;
            if !sizes && !counts {
                if self.measured_for.take().is_some() {
                    self.measurer.stop();
                }
                return;
            }
            let tab = model.active_tab();
            if tab.is_loading {
                return;
            }
            let depth = Depth { sizes, hidden: config.show_hidden };
            let generation = self.tab_load_gen.get(&tab.id).copied().unwrap_or(0);
            let round = Some((tab.id, generation, tab.entries.len(), depth));
            if self.measured_for == round {
                return;
            }
            self.measured_for = round;
            if self.measured_when.len() > 20_000 {
                self.measured_when.clear();
                self.controller.model.measured.clear();
            }
            let model = &self.controller.model;
            let tab = model.active_tab();
            let now = Instant::now();
            let mut folders = Vec::new();
            for at in 0..tab.visible_len() {
                let Some(entry) = tab.visible_entry(at) else { continue };
                if !entry.is_dir || entry.kind.is_drive() || entry.is_symlink || model.is_network_path(&entry.path) {
                    continue;
                }
                let is_known = self.measured_when.get(&entry.path).is_some_and(|(when, date, how)| {
                    *date == entry.modified_unix_secs
                        && how.hidden == depth.hidden
                        && (how.sizes || !depth.sizes)
                        && now.duration_since(*when) < GOOD_FOR
                });
                if !is_known {
                    folders.push((entry.path.clone(), entry.modified_unix_secs));
                }
            }
            if sizes {
                self.show_folder_sizes();
            }
            if folders.is_empty() {
                self.measurer.stop();
                return;
            }
            let (tell, wake) = (self.worker_tx_clone.clone(), self.wake);
            self.measurer.measure(folders, depth, shell_files::give_way, move |found, done| {
                let _ = tell.send(WorkerMsg::Measured { found, depth, done });
                wake.wake();
            });
        }

        /// Gives the folders that show the sizes that are known, in the order they have by them.
        fn show_folder_sizes(&mut self) {
            let model = &mut self.controller.model;
            let measured = std::mem::take(&mut model.measured);
            let changed = model.active_tab_mut().note_folder_sizes(&measured);
            model.measured = measured;
            let (column, order) = model.active_sort();
            if changed && column == finder_core::SortColumn::Size {
                let folders_first = model.config.folders_first;
                model.active_tab_mut().resort(column, order, folders_first);
                self.controller.recompute_layout();
            }
            self.controller.mark_dirty(DirtyRegion::CONTENT);
        }

        /// Asks for the pictures of the files on the screen and of those that come next, and for no
        /// others: the ones that went by before theirs was made are let go of.
        fn queue_visible_icons(&mut self, force: bool) {
            self.measure_folders();
            let generation = self.active_thumb_gen.load(Ordering::Relaxed);
            let now = self.in_view.after(&self.controller, generation);
            if !force && now == self.in_view {
                return;
            }
            let t0 = perf::is_enabled().then(Instant::now);
            self.in_view = now;
            let model = &self.controller.model;
            let is_large = matches!(model.config.view_mode, ViewMode::Icons | ViewMode::Gallery);
            let icon_size = if is_large { 128 } else { 48 };
            let (mut places, mut jobs) = (HashMap::new(), Vec::new());
            let (mut pictures, mut asked) = (0, 0);
            for entry in self.in_view.files(&self.controller) {
                let is_network = model.is_network_path(&entry.path);
                let Some(job) = Self::icon_job_for(entry, icon_size, is_network, generation) else {
                    continue;
                };
                let Some(key) = job.key().map(str::to_string) else { continue };
                pictures += 1;
                if self.os_icons.contains_and_touch(&key) || places.contains_key(&key) {
                    continue;
                }
                if self.requested_icons.insert(key.clone()) {
                    jobs.push(job);
                }
                places.insert(key, asked);
                asked += 1;
            }
            let gone = self.icon_queue.want(jobs, &places);
            for key in gone.into_iter().chain(self.os_icons.fit(pictures)) {
                self.requested_icons.remove(&key);
            }
            if let Some(start_t) = t0 {
                perf::record("queue_icons", start_t.elapsed());
            }
        }

        /// Has what is in a file read, to be shown large.
        fn load_preview(&self, entry: FileEntry) {
            let max_w = (self.width as u32 * 70 / 100).clamp(240, 1280);
            let max_h = (self.height as u32 * 70 / 100).clamp(200, 960);
            self.icon_queue.look_at(IconJob::QuickLook { entry, max_w, max_h });
        }

        /// Has the search of `tab_id` stop, and those of tabs that are closed.
        fn stop_search(&mut self, tab_id: u64) {
            let tabs = &self.controller.model.tabs;
            self.searches.retain(|&id, stop| {
                let goes_on = id != tab_id && tabs.iter().any(|tab| tab.id == id);
                stop.store(!goes_on, Ordering::Relaxed);
                goes_on
            });
        }

        /// Looks for the files of `location`, a search, on a thread of its own: all the disks can
        /// take a minute. They show as they are found.
        fn search(&mut self, tab_id: u64, generation: u64, location: FinderLocation) {
            let FinderLocation::Search { root, query, filter } = &location else {
                return;
            };
            let model = &self.controller.model;
            let show_hidden = model.config.show_hidden;
            let (mut roots, mut skip) = (vec![root.clone()], Vec::new());
            if root.as_os_str().is_empty() {
                // The user's own files first. Windows' come only with the hidden ones.
                roots = vec![self.home_dir.clone()];
                skip.push(self.home_dir.clone());
                let here = |disk: &&DriveVolume| {
                    matches!(disk.kind, DiskKind::Hard | DiskKind::External)
                };
                roots.extend(model.drives.iter().filter(here).map(|disk| disk.root_path.clone()));
                if !show_hidden {
                    skip.extend(std::env::var_os("SystemRoot").map(PathBuf::from));
                }
            }
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
            let terms = SearchTerms::new(query, *filter, model.utc_offset_secs, now);
            let stop = Arc::new(AtomicBool::new(false));
            self.searches.insert(tab_id, Arc::clone(&stop));
            let (tx, wake) = (self.worker_tx_clone.clone(), self.wake);
            let _ = std::thread::Builder::new().name("mako-finder-search".to_string()).spawn(move || {
                let stopped = || stop.load(Ordering::Relaxed);
                let mut had_entries = false;
                let list = |folder: &Path| Win32Filesystem.list_dir(folder, show_hidden).unwrap_or_default();
                terms.look_in(roots, &skip, list, stopped, |entries| {
                    let (location, is_first) = (location.clone(), !had_entries);
                    had_entries = true;
                    let _ = tx.send(WorkerMsg::LocationChunk { tab_id, generation, location, entries, is_first });
                    wake.wake();
                });
                if !stopped() {
                    let _ = tx.send(WorkerMsg::LocationComplete {
                        tab_id,
                        generation,
                        location,
                        had_entries,
                        free_bytes: None,
                        error: None,
                    });
                    wake.wake();
                }
            });
        }

        fn dispatch_effects(&mut self, window: &mut FinderWindowCtx<'_>, effects: Vec<FinderEffect>) {
            for eff in effects {
                match eff {
                    FinderEffect::LoadLocation { tab_id, location } => {
                        let generation = self.next_generation_for_tab(tab_id);
                        self.stop_search(tab_id);
                        let is_network = location
                            .as_dir_path()
                            .is_some_and(|p| self.controller.model.is_network_path(p));
                        if matches!(location, FinderLocation::Search { .. }) {
                            self.search(tab_id, generation, location);
                        } else if is_network {
                            if let Some(dir) = location.as_dir_path() {
                                self.controller
                                    .model
                                    .set_drive_state(dir, DriveConnectionState::Connecting);
                            }
                            // Run slow/potentially disconnected network shares on an isolated thread
                            // so local browsing on `fs-worker` stays 100% instant and unblocked!
                            spawn_isolated_location_load(
                                tab_id,
                                generation,
                                location,
                                self.controller.model.config.show_hidden,
                                self.worker_tx_clone.clone(),
                                self.wake,
                            );
                        } else {
                            let tagged_paths = if let FinderLocation::Tag(color) = location {
                                self.controller.model.tag_store.paths_with_tag(color)
                            } else {
                                Vec::new()
                            };
                            let _ = self.fs_tx.send(FsJob::LoadLocation {
                                tab_id,
                                generation,
                                location,
                                show_hidden: self.controller.model.config.show_hidden,
                                tagged_paths,
                            });
                        }
                        window.set_title(&window_title(&self.controller.model));
                        self.sync_watcher();
                        self.ensure_animation_timer(window);
                    }
                    FinderEffect::LoadMillerColumn {
                        tab_id,
                        col_idx,
                        dir,
                    } => {
                        let _ = self.fs_tx.send(FsJob::LoadMillerColumn {
                            tab_id,
                            col_idx,
                            dir,
                            show_hidden: self.controller.model.config.show_hidden,
                        });
                    }
                    FinderEffect::OpenPath(path) if disks::is_image(&path) => self.ask_windows(move || {
                        Some(match disks::open_image(&path) {
                            Ok(root) => WorkerMsg::Enter(root),
                            Err(why) => WorkerMsg::Failed(why),
                        })
                    }),
                    FinderEffect::OpenPath(path) => {
                        let _ = self.fs.open_item(&path);
                    }
                    FinderEffect::CreateFolder { parent } => {
                        let _ = self.fs_tx.send(FsJob::CreateFolder { parent });
                    }
                    FinderEffect::CreateFolderWith { parent, paths } => {
                        let _ = self.fs_tx.send(FsJob::CreateFolderWith { parent, paths });
                    }
                    FinderEffect::OpenNewWindow(folder) => {
                        let folder = folder.unwrap_or_else(|| self.home_dir.clone());
                        allow_foreground_handoff();
                        if let Ok(finder) = std::env::current_exe() {
                            let _ = std::process::Command::new(finder).arg("--new-window").arg(folder).spawn();
                        }
                    }
                    FinderEffect::OpenWith { paths, program } => {
                        allow_foreground_handoff();
                        self.ask_windows(move || {
                            shell_files::open_with(&paths, &program);
                            None
                        });
                    }
                    FinderEffect::OpenWithOther(path) => {
                        allow_foreground_handoff();
                        self.ask_windows(move || {
                            shell_files::open_with_other(&path);
                            None
                        });
                    }
                    FinderEffect::Print(paths) => {
                        allow_foreground_handoff();
                        self.ask_windows(move || {
                            let why = finder_strings().print_failed.to_string();
                            (!shell_files::print(&paths)).then_some(WorkerMsg::Failed(why))
                        });
                    }
                    FinderEffect::Compress(paths) => self.ask_windows(move || {
                        Some(match shell_files::compress(&paths) {
                            Ok(path) => WorkerMsg::Made { path, rename: false },
                            Err(why) => WorkerMsg::Failed(why),
                        })
                    }),
                    FinderEffect::Extract(archive) => self.ask_windows(move || {
                        Some(match shell_files::extract(&archive) {
                            Ok(path) => WorkerMsg::Made { path, rename: false },
                            Err(why) => WorkerMsg::Failed(fill(finder_strings().extract_failed, &[&why])),
                        })
                    }),
                    FinderEffect::TurnPictures { paths, right } => self.ask_windows(move || {
                        quick_actions::turn(&paths, right).err().map(WorkerMsg::Failed)
                    }),
                    FinderEffect::MakePdf(paths) => self.ask_windows(move || {
                        Some(match quick_actions::make_pdf(&paths) {
                            Ok(path) => WorkerMsg::Made { path, rename: true },
                            Err(why) => WorkerMsg::Failed(why),
                        })
                    }),
                    FinderEffect::ConvertPictures { paths, to } => self.ask_windows(move || {
                        Some(match quick_actions::convert(&paths, to) {
                            Ok(path) => WorkerMsg::Made { path, rename: false },
                            Err(why) => WorkerMsg::Failed(why),
                        })
                    }),
                    FinderEffect::AddToDock(path) => {
                        self.tell_the_dock(FinderMessage::AddFolder { path: path.to_string_lossy().into_owned() });
                    }
                    FinderEffect::ShowClipboard => {
                        allow_foreground_handoff();
                        self.tell_the_dock(FinderMessage::ShowClipboard);
                    }
                    FinderEffect::MakeAliases(paths) => self.ask_windows(move || {
                        let mut last = None;
                        for path in &paths {
                            match shell_files::make_alias(path) {
                                Ok(link) => last = Some(link),
                                Err(why) => return Some(WorkerMsg::Failed(why)),
                            }
                        }
                        last.map(|path| WorkerMsg::Made { path, rename: paths.len() == 1 })
                    }),
                    FinderEffect::ShowOriginal(link) => self.ask_windows(move || {
                        Some(match shell_files::original_of(&link) {
                            Some(original) => WorkerMsg::Reveal(original),
                            None => WorkerMsg::Failed(finder_strings().original_not_found.to_string()),
                        })
                    }),
                    FinderEffect::Eject(root) => {
                        let model = &self.controller.model;
                        let name = model
                            .drive_for_path(&root)
                            .map_or_else(|| root.to_string_lossy().into_owned(), |drive| drive.display_name.clone());
                        self.let_go_of(&root);
                        self.ask_windows(move || {
                            Some(match disks::eject(&root, &name) {
                                Ok(()) => WorkerMsg::Ejected(root),
                                Err(why) => WorkerMsg::NotEjected { root, why },
                            })
                        });
                    }
                    FinderEffect::UnlockDisk(root) => {
                        self.ask_windows(move || disks::unlock(&root).then_some(WorkerMsg::Enter(root)));
                    }
                    FinderEffect::EraseDisk(root) => {
                        self.let_go_of(&root);
                        let owner = self.wake;
                        self.ask_windows(move || {
                            disks::erase(&root, owner);
                            Some(WorkerMsg::DisksChanged)
                        });
                    }
                    FinderEffect::RenameDisk { root, name } => {
                        let owner = self.wake;
                        self.ask_windows(move || {
                            Some(match disks::rename(&root, &name, owner) {
                                Ok(()) => WorkerMsg::DisksChanged,
                                Err(why) => WorkerMsg::Failed(why),
                            })
                        });
                    }
                    FinderEffect::Run(command) => {
                        let paths = self.controller.selected_paths_for_active_view();
                        self.run_command(window, command, &paths);
                    }
                    FinderEffect::MoveFromClipboard { dst_dir } => {
                        if let Ok(Some(clip)) = self.fs.clipboard_get_files() {
                            self.transfer(window, clip.paths, dst_dir, true);
                        }
                    }
                    FinderEffect::RenamePath { from, new_name } => {
                        let _ = self.fs_tx.send(FsJob::Rename { from, new_name });
                    }
                    FinderEffect::BatchRename { pairs } => {
                        let _ = self.fs_tx.send(FsJob::BatchRename { pairs });
                    }
                    FinderEffect::DuplicateItems { sources } => {
                        let copy_word = finder_strings().duplicate_suffix.to_string();
                        let _ = self
                            .fs_tx
                            .send(FsJob::DuplicateItems { sources, copy_word });
                    }
                    FinderEffect::PerformUndo(action) => {
                        let _ = self.fs_tx.send(FsJob::ExecuteUndo { action });
                    }
                    FinderEffect::PerformRedo(action) => {
                        let _ = self.fs_tx.send(FsJob::ExecuteRedo { action });
                    }
                    FinderEffect::CopyToClipboard(paths) => {
                        let _ = self.fs.clipboard_set_files(&paths, false);
                    }
                    FinderEffect::CutToClipboard(paths) => {
                        let _ = self.fs.clipboard_set_files(&paths, true);
                    }
                    FinderEffect::PasteFromClipboard { dst_dir } => {
                        if let Ok(Some(clip)) = self.fs.clipboard_get_files() {
                            self.transfer(window, clip.paths, dst_dir, clip.is_cut);
                        }
                    }
                    FinderEffect::CopyItems { sources, dst_dir } => {
                        self.transfer(window, sources, dst_dir, false);
                    }
                    FinderEffect::MoveItems { sources, dst_dir } => {
                        self.transfer(window, sources, dst_dir, true);
                    }
                    FinderEffect::TrashItems(paths) => {
                        // Where there is no bin it is for good, which is asked first.
                        let (paths, lost): (Vec<_>, Vec<_>) = paths.into_iter().partition(|path| trash::has_bin(path));
                        if !paths.is_empty() {
                            let _ = self.fs_tx.send(FsJob::TrashItems { paths });
                        }
                        if !lost.is_empty() {
                            self.ask(window, Asked::Delete(lost));
                        }
                    }
                    FinderEffect::DeletePermanent(paths) => {
                        if !paths.is_empty() {
                            self.ask(window, Asked::Delete(paths));
                        }
                    }
                    FinderEffect::PutBack { files, into } => {
                        let _ = self.fs_tx.send(FsJob::PutBack { files, into });
                    }
                    FinderEffect::EmptyTrash => self.ask(window, Asked::EmptyTrash),
                    FinderEffect::LoadQuickLook(entry) => self.load_preview(entry),
                    FinderEffect::QuickLookFolder(path) => {
                        let entry = FileEntry::from_raw(raw_entry_at(&path), Vec::new());
                        let mut loads = Vec::new();
                        self.controller.open_quick_look_for(entry, &mut loads);
                        self.dispatch_effects(window, loads);
                    }
                    FinderEffect::LoadQuickLookPdfPage { path, page_index } => {
                        let max_w = (self.width as u32 * 70 / 100).clamp(240, 1280);
                        let max_h = (self.height as u32 * 70 / 100).clamp(200, 960);
                        self.icon_queue.look_at(IconJob::QuickLookPdfPage {
                            path,
                            page_index,
                            max_w,
                            max_h,
                        });
                    }
                    FinderEffect::QueryPathCompletions { input } => {
                        self.path_comp_gen = self.path_comp_gen.wrapping_add(1).max(1);
                        let _ = self.fs_tx.send(FsJob::PathCompletions {
                            input,
                            home_dir: Some(self.home_dir.clone()),
                            generation: self.path_comp_gen,
                        });
                    }
                    FinderEffect::SubmitGoToFolder { input } => {
                        let resolved = expand_folder_input(&input, Some(&self.home_dir), |k| {
                            std::env::var(k).ok()
                        });
                        if let Some(path) = resolved
                            && path.is_dir()
                        {
                            self.controller.close_go_to_folder();
                            let mut nav_eff = Vec::new();
                            self.controller
                                .navigate_to(FinderLocation::Directory(path), &mut nav_eff);
                            self.dispatch_effects(window, nav_eff);
                        } else if let Some(ref mut gtf) = self.controller.model.go_to_folder {
                            let shown = input.trim();
                            gtf.error = Some(fill(
                                finder_strings().go_to_folder_not_found,
                                &[&shown],
                            ));
                            self.controller.recompute_layout();
                            self.controller.mark_dirty(DirtyRegion::FULL);
                        }
                    }
                    FinderEffect::PasteClipboardText => {
                        if let Ok(Some(text)) = self.fs.clipboard_get_text() {
                            let needs_completions = self.controller.paste_into_focused_field(&text);
                            if needs_completions
                                && let Some(gtf) = self.controller.model.go_to_folder.as_ref()
                            {
                                let next_input = gtf.text().to_string();
                                self.path_comp_gen = self.path_comp_gen.wrapping_add(1).max(1);
                                let _ = self.fs_tx.send(FsJob::PathCompletions {
                                    input: next_input,
                                    home_dir: Some(self.home_dir.clone()),
                                    generation: self.path_comp_gen,
                                });
                            }
                        }
                    }
                    FinderEffect::SetClipboardText(text) => {
                        let _ = self.fs.clipboard_set_text(&text);
                    }
                    FinderEffect::CopyTextToClipboard { text, notice } => {
                        if self.fs.clipboard_set_text(&text).is_ok() {
                            self.controller.model.active_tab_mut().status_notice = Some(notice);
                            self.controller.mark_dirty(DirtyRegion::STATUS);
                        }
                    }
                    FinderEffect::ShowContextMenu {
                        kind,
                        window_x,
                        window_y,
                    } => {
                        self.queue_context_menu(window, kind, window_x, window_y);
                    }
                    FinderEffect::OpenInTerminal(dir) => {
                        let _ = self.fs.open_in_terminal(&dir);
                    }
                    FinderEffect::RevealInExplorer(path) => {
                        let _ = self.fs.reveal_in_os_explorer(&path);
                    }
                    FinderEffect::GetInfo { paths, together } => file_info::show(&paths, together, Some(window.window_rect())),
                    FinderEffect::StartExternalDrag { paths, copy_mode } => {
                        self.render_if_dirty(window);
                        window.queue_external_drag(paths, copy_mode);
                    }
                    FinderEffect::MinimizeWindow => window.minimize(),
                    FinderEffect::ToggleMaximizeWindow => window.toggle_maximize(),
                    FinderEffect::CloseWindow => {
                        self.save_as_it_goes(window);
                        window.request_close();
                    }
                    FinderEffect::PickerConfirm(paths) => {
                        // To save over a file is to lose it: who asked for the name does not ask.
                        let saves = |picker: &PickerState| picker.mode == PickerMode::SaveFile;
                        let saves = self.controller.model.picker.as_ref().is_some_and(saves);
                        match paths.first().filter(|path| saves && path.exists()) {
                            Some(path) => self.ask(window, Asked::SaveOver(path.clone())),
                            None => self.end_picker(window, Some(paths)),
                        }
                    }
                    FinderEffect::PickerCancel => self.end_picker(window, None),
                    FinderEffect::SaveConfig => {
                        self.save_config(window);
                    }
                    FinderEffect::SaveTags => {
                        self.save_tags();
                    }
                }
            }
        }

        fn queue_context_menu(
            &mut self,
            window: &mut FinderWindowCtx<'_>,
            kind: ContextMenuKind,
            wx: f32,
            wy: f32,
        ) {
            let paths = match &kind {
                ContextMenuKind::Item { paths, .. }
                | ContextMenuKind::ToolbarTags { paths, .. }
                | ContextMenuKind::ToolbarMore { paths, .. } => paths.clone(),
                ContextMenuKind::PathBarSegment { dir } => vec![dir.clone()],
                ContextMenuKind::SidebarFavorite { path } => vec![path.clone()],
                ContextMenuKind::Background { .. }
                | ContextMenuKind::SidebarTrash
                | ContextMenuKind::SearchFilter
                | ContextMenuKind::PickerFilters
                | ContextMenuKind::SavedSearch { .. } => Vec::new(),
            };
            let is_file = matches!(
                &kind,
                ContextMenuKind::Item { is_single_dir: false, .. }
                    | ContextMenuKind::ToolbarMore { is_single_dir: false, .. }
            );
            let facts = self.facts_for(&paths, is_file);
            let (entries, commands) = self.controller.context_menu(&kind, &paths, &facts);
            let from = match &kind {
                ContextMenuKind::ToolbarTags { .. }
                | ContextMenuKind::ToolbarMore { .. }
                | ContextMenuKind::SearchFilter => FinderMenuFrom::Toolbar,
                ContextMenuKind::PickerFilters => FinderMenuFrom::Foot,
                _ => FinderMenuFrom::Pointer,
            };
            let glass_appearance = self.menu_appearance();
            let glass_dark_mode = self.glass_dark_mode;
            let spec = FinderMenuSpec { entries, from, glass_dark_mode, glass_appearance };
            if window.queue_context_menu(wx, wy, spec) {
                self.pending_menu = Some(PendingMenu { commands, paths, facts });
            }
        }

        /// Has the Dock do something, or says that it is not there.
        fn tell_the_dock(&self, message: FinderMessage) {
            self.ask_windows(move || {
                let heard = shell_ipc::send_finder_message(&shell_ipc::default_dock_pipe_name(), &message);
                heard.is_err().then(|| WorkerMsg::Failed(finder_strings().dock_closed.to_string()))
            });
        }

        /// Copies or moves `from` into a folder, once it is known what to do about the names that are
        /// taken there.
        fn transfer(&self, window: &FinderWindowCtx<'_>, from: Vec<PathBuf>, into: PathBuf, moves: bool) {
            let asked_in = Some(window.window_rect());
            let order = Transfer { from, into, moves, keep_both: true, asked_in };
            self.ask_windows(move || {
                let taken = transfer::taken(&order.from, &order.into);
                Some(if taken.is_empty() {
                    transferred(&order, order.carry())
                } else {
                    WorkerMsg::NamesTaken { order, taken }
                })
            });
        }

        fn carry(&self, order: Transfer) {
            self.ask_windows(move || Some(transferred(&order, order.carry())));
        }

        /// Asks what to do about `taken`, the items whose names are taken where they go.
        fn ask_about_names(&mut self, window: &mut FinderWindowCtx<'_>, order: Transfer, taken: &[PathBuf]) {
            let t = finder_strings();
            let into = self.name_of(&order.into);
            let (title, body) = match taken {
                [one] => (t.clash_title, fill(t.clash_one, &[&self.name_of(one), &into])),
                many => (t.clash_title_many, fill(t.clash_many, &[&many.len(), &into])),
            };
            let question = FinderQuestion {
                title: title.to_string(),
                body,
                confirm: t.replace_word,
                cancel: t.stop_word,
                other: Some(t.keep_both),
                glass_dark_mode: self.glass_dark_mode,
                glass_appearance: self.menu_appearance(),
            };
            if window.queue_question(question) {
                self.asked = Some(Asked::NamesTaken(order));
            } else {
                // Something else is being asked: nothing is lost this way.
                self.carry(order);
            }
        }

        /// Asks the user before something that cannot be undone.
        fn ask(&mut self, window: &mut FinderWindowCtx<'_>, about: Asked) {
            let t = finder_strings();
            let (title, body, confirm) = match &about {
                Asked::EmptyTrash => (t.empty_trash_question, t.empty_trash_body.to_string(), t.empty),
                Asked::Delete(paths) => {
                    let body = match paths.as_slice() {
                        [one] => fill(t.delete_one_body, &[&self.name_of(one)]),
                        many => fill(t.delete_many_body, &[&many.len()]),
                    };
                    (t.delete_question, body, t.delete_word)
                }
                Asked::SaveOver(path) => {
                    let folder = path.parent().map(|folder| self.name_of(folder)).unwrap_or_default();
                    (t.clash_title, fill(t.clash_one, &[&self.name_of(path), &folder]), t.replace_word)
                }
                Asked::NamesTaken(_) => return,
            };
            let question = FinderQuestion {
                title: title.to_string(),
                body,
                confirm,
                cancel: ui_strings(active_language()).cancel_btn,
                other: None,
                glass_dark_mode: self.glass_dark_mode,
                glass_appearance: self.menu_appearance(),
            };
            if window.queue_question(question) {
                self.asked = Some(about);
            }
        }

        /// The name of a file as the list has it: in the Recycle Bin its path has another.
        fn name_of(&self, path: &Path) -> String {
            let entries = &self.controller.model.active_tab().entries;
            let known = entries.iter().find(|entry| entry.path == path).map(|entry| entry.name.to_string());
            let name = known
                .unwrap_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned());
            finder_core::format::short_name(&name)
        }

        fn answered(&mut self, window: &mut MakoAppWindow, answer: Answer) {
            let Some(about) = self.asked.take().filter(|_| answer != Answer::No) else { return };
            match about {
                Asked::NamesTaken(order) => {
                    self.carry(Transfer { keep_both: answer == Answer::Other, ..order });
                }
                Asked::Delete(paths) => {
                    let _ = self.fs_tx.send(FsJob::DeletePermanent { paths });
                }
                Asked::SaveOver(path) => self.end_picker(window, Some(vec![path])),
                Asked::EmptyTrash => self.ask_windows(|| {
                    trash::empty();
                    Some(deed_done(None, None))
                }),
            }
        }

        fn menu_appearance(&self) -> Option<(Appearance, bool)> {
            let base_dir = self.config_path.parent().filter(|_| self.glass_follows_dock)?;
            load_global_dock_glass(base_dir)
        }

        /// Does what the row `number` of the menu that was open says.
        fn choose_in_menu(&mut self, window: &mut FinderWindowCtx<'_>, number: u32) {
            let Some(menu) = self.pending_menu.take() else { return };
            let command = (number as usize).checked_sub(1).and_then(|at| menu.commands.get(at));
            if let Some(&command) = command {
                let mut effects = Vec::new();
                self.controller.run_command(command, &menu.paths, &menu.facts, &mut effects);
                self.dispatch_effects(window, effects);
                self.ensure_animation_timer(window);
                self.render_if_dirty(window);
            }
        }

        fn run_command(
            &mut self,
            window: &mut FinderWindowCtx<'_>,
            command: FinderCommand,
            paths: &[PathBuf],
        ) {
            let facts = self.facts_for(paths, matches!(command, FinderCommand::OpenWith(_)));
            let mut effects = Vec::new();
            self.controller.run_command(command, paths, &facts, &mut effects);
            self.dispatch_effects(window, effects);
        }

        /// Goes to the folder of a file and selects it.
        fn reveal(&mut self, path: PathBuf, effects: &mut Vec<FinderEffect>) {
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                let same_dir = matches!(
                    &self.controller.model.active_tab().location,
                    FinderLocation::Directory(cur)
                        if cur.as_os_str().eq_ignore_ascii_case(parent.as_os_str())
                );
                let is_loading = self.controller.model.active_tab().is_loading;
                let immediate_idx = if same_dir {
                    let tab = self.controller.model.active_tab();
                    tab.visible_indices.iter().position(|&ei| {
                        tab.entries[ei]
                            .path
                            .as_os_str()
                            .eq_ignore_ascii_case(path.as_os_str())
                    })
                } else {
                    None
                };
                if let Some(vis_idx) = immediate_idx {
                    self.pending_reveal_path = None;
                    self.controller
                        .model
                        .active_tab_mut()
                        .selection
                        .select_only(vis_idx);
                    self.controller.ensure_entry_visible(vis_idx);
                    self.controller.mark_dirty(DirtyRegion::FULL);
                } else if parent.exists() {
                    let parent_dir = parent.to_path_buf();
                    self.pending_reveal_path = Some(path);
                    if same_dir {
                        // If a load is already in flight (e.g. cold-start or `OpenAt`
                        // followed milliseconds later by `IShellView::SelectItem`),
                        // let that load finish and apply `pending_reveal_path`.
                        // Otherwise reload so a brand-new download appears and selects.
                        if !is_loading {
                            self.controller.reload_active_tab(effects);
                        }
                    } else {
                        self.controller.navigate_to(
                            FinderLocation::Directory(parent_dir),
                            effects,
                        );
                        self.sync_shell_window();
                    }
                }
            } else if path.exists() {
                self.pending_reveal_path = None;
                self.controller
                    .navigate_to(FinderLocation::Directory(path), effects);
                self.sync_shell_window();
            }
        }

        fn drain_worker_messages(&mut self, window: &mut FinderWindowCtx<'_>) -> bool {
            let mut reload_effects = Vec::new();
            let mut streamed_tab_needs_sort: Option<(u64, bool)> = None;
            let mut has_urgent_update = false;
            let mut arrived = HashSet::new();
            while let Ok(msg) = self.worker_rx.try_recv() {
                match msg {
                    WorkerMsg::DrivesLoaded(drives) => {
                        has_urgent_update = true;
                        self.take_disks(drives, &mut reload_effects);
                        self.controller.recompute_layout();
                        self.controller
                            .mark_dirty(DirtyRegion::SIDEBAR.union(DirtyRegion::CONTENT));
                    }
                    WorkerMsg::LocationChunk {
                        tab_id,
                        generation,
                        location,
                        entries,
                        is_first,
                    } => {
                        let latest_gen = self.tab_load_gen.get(&tab_id).copied().unwrap_or(0);
                        if generation != 0 && generation != latest_gen {
                            continue;
                        }
                        let domain_entries: Vec<FileEntry> = entries
                            .into_iter()
                            .map(|raw| {
                                let tags = self.controller.model.tag_store.tags_for(&raw.path);
                                FileEntry::from_raw(raw, tags)
                            })
                            .collect();
                        if let Some(tab) = self.controller.model.tabs.iter_mut().find(|t| t.id == tab_id)
                            && tab.location == location
                        {
                            if is_first {
                                if matches!(location, FinderLocation::Search { .. }) {
                                    // Made again: what was chosen is not in the same place.
                                    tab.selection.clear();
                                }
                                tab.entries.clear();
                                tab.load_error = None;
                                has_urgent_update = true;
                            }
                            tab.entries.extend(domain_entries);
                            let was_first = streamed_tab_needs_sort.is_some_and(|(id, f)| id == tab_id && f);
                            streamed_tab_needs_sort = Some((tab_id, is_first || was_first));
                        }
                    }
                    WorkerMsg::LocationComplete {
                        tab_id,
                        generation,
                        location,
                        had_entries,
                        free_bytes,
                        error,
                    } => {
                        has_urgent_update = true;
                        if let Some(dir) = location.as_dir_path() {
                            if let Some(ref err_msg) = error {
                                self.controller
                                    .model
                                    .set_drive_state(dir, DriveConnectionState::Failed(err_msg.clone()));
                            } else {
                                self.controller
                                    .model
                                    .set_drive_state(dir, DriveConnectionState::Ready);
                            }
                            self.controller.mark_dirty(DirtyRegion::SIDEBAR);
                        }
                        let latest_gen = self.tab_load_gen.get(&tab_id).copied().unwrap_or(0);
                        if generation != 0 && generation != latest_gen {
                            continue;
                        }
                        let (sc, so) = self.controller.model.sort_for_tab(tab_id);
                        let ff = self.controller.model.config.folders_first;
                        let mut renamed_vis_idx = None;
                        if let Some(tab) = self.controller.model.tabs.iter_mut().find(|t| t.id == tab_id)
                            && tab.location == location
                        {
                            if let Some(err_msg) = error {
                                tab.is_loading = false;
                                tab.loading_message = None;
                                tab.entries.clear();
                                tab.visible_indices.clear();
                                tab.load_error = Some(friendly_location_error(&location, &err_msg));
                            } else {
                                if !had_entries {
                                    tab.entries.clear();
                                    tab.visible_indices.clear();
                                    tab.selection.clear();
                                    streamed_tab_needs_sort = None;
                                } else if streamed_tab_needs_sort.is_some_and(|(id, _)| id == tab_id)
                                    || tab.visible_indices.len() != tab.entries.len()
                                {
                                    tab.append_entries_chunk(Vec::new(), sc, so, ff, false);
                                    streamed_tab_needs_sort = None;
                                }
                                tab.finish_streaming_load(free_bytes);
                                if let Some(target_path) = self.pending_select_and_rename.take()
                                    && let Some(vis_idx) = tab
                                        .visible_indices
                                        .iter()
                                        .position(|&ei| tab.entries[ei].path == target_path)
                                {
                                    tab.selection.select_only(vis_idx);
                                    self.controller.start_inline_rename();
                                    renamed_vis_idx = Some(vis_idx);
                                } else if let Some(reveal_path) = self.pending_reveal_path.take()
                                    && let Some(vis_idx) = tab.visible_indices.iter().position(
                                        |&ei| {
                                            tab.entries[ei]
                                                .path
                                                .as_os_str()
                                                .eq_ignore_ascii_case(reveal_path.as_os_str())
                                        },
                                    )
                                {
                                    tab.selection.select_only(vis_idx);
                                    renamed_vis_idx = Some(vis_idx);
                                }
                            }
                        }
                        self.controller.recompute_layout();
                        self.controller.apply_pending_restore_for_tab(tab_id);
                        if let Some(vis_idx) = renamed_vis_idx
                            && self.controller.model.active_tab().id == tab_id
                        {
                            self.controller
                                .model
                                .active_tab_mut()
                                .selection
                                .select_only(vis_idx);
                            self.controller.ensure_entry_visible(vis_idx);
                        }
                        self.controller.mark_dirty(DirtyRegion::FULL);
                        self.sync_watcher();
                        self.ensure_animation_timer(window);
                        self.queue_visible_icons(true);
                    }
                    WorkerMsg::LocationLoaded {
                        tab_id,
                        generation,
                        location,
                        entries,
                        drives,
                        free_bytes,
                        error,
                    } => {
                        has_urgent_update = true;
                        // Always record live drive status even if the user navigated elsewhere while connecting!
                        if let Some(dir) = location.as_dir_path() {
                            if let Some(ref err_msg) = error {
                                self.controller
                                    .model
                                    .set_drive_state(dir, DriveConnectionState::Failed(err_msg.clone()));
                            } else {
                                self.controller
                                    .model
                                    .set_drive_state(dir, DriveConnectionState::Ready);
                            }
                            self.controller.mark_dirty(DirtyRegion::SIDEBAR);
                        }

                        // Ignore stale responses from earlier abandoned/canceled navigations on this tab.
                        let latest_gen = self.tab_load_gen.get(&tab_id).copied().unwrap_or(0);
                        if generation != 0 && generation != latest_gen {
                            continue;
                        }

                        let (sc, so) = self.controller.model.sort_for_tab(tab_id);
                        let ff = self.controller.model.config.folders_first;
                        let domain_entries: Vec<FileEntry> = if let Some(drvs) = drives {
                            self.take_disks(drvs, &mut reload_effects);
                            self.controller.model.drives.iter().map(FileEntry::from_drive).collect()
                        } else {
                            entries
                                .into_iter()
                                .map(|raw| {
                                    let tags = self.controller.model.tag_store.tags_for(&raw.path);
                                    FileEntry::from_raw(raw, tags)
                                })
                                .collect()
                        };
                        let mut renamed_vis_idx = None;
                        if let Some(tab) = self.controller.model.tabs.iter_mut().find(|t| t.id == tab_id)
                            && tab.location == location
                        {
                            if let Some(err_msg) = error {
                                tab.is_loading = false;
                                tab.loading_message = None;
                                tab.entries.clear();
                                tab.visible_indices.clear();
                                tab.load_error = Some(friendly_location_error(&location, &err_msg));
                            } else {
                                tab.set_entries(domain_entries, sc, so, ff, free_bytes);
                                if let Some(target_path) = self.pending_select_and_rename.take()
                                    && let Some(vis_idx) = tab
                                        .visible_indices
                                        .iter()
                                        .position(|&ei| tab.entries[ei].path == target_path)
                                {
                                    tab.selection.select_only(vis_idx);
                                    self.controller.start_inline_rename();
                                    renamed_vis_idx = Some(vis_idx);
                                } else if let Some(reveal_path) = self.pending_reveal_path.take()
                                    && let Some(vis_idx) = tab.visible_indices.iter().position(
                                        |&ei| {
                                            tab.entries[ei]
                                                .path
                                                .as_os_str()
                                                .eq_ignore_ascii_case(reveal_path.as_os_str())
                                        },
                                    )
                                {
                                    tab.selection.select_only(vis_idx);
                                    renamed_vis_idx = Some(vis_idx);
                                }
                            }
                        }
                        self.controller.recompute_layout();
                        self.controller.apply_pending_restore_for_tab(tab_id);
                        if let Some(vis_idx) = renamed_vis_idx
                            && self.controller.model.active_tab().id == tab_id
                        {
                            self.controller
                                .model
                                .active_tab_mut()
                                .selection
                                .select_only(vis_idx);
                            self.controller.ensure_entry_visible(vis_idx);
                        }
                        self.controller.mark_dirty(DirtyRegion::FULL);
                        self.sync_watcher();
                        self.ensure_animation_timer(window);
                        self.queue_visible_icons(true);
                    }
                    WorkerMsg::MillerColumnLoaded {
                        tab_id,
                        col_idx,
                        dir,
                        entries,
                    } => {
                        let (sc, so) = self
                            .controller
                            .model
                            .config
                            .sort_for_location(&FinderLocation::Directory(dir.clone()));
                        let ff = self.controller.model.config.folders_first;
                        let mut domain_entries: Vec<FileEntry> = entries
                            .into_iter()
                            .map(|raw| {
                                let tags = self.controller.model.tag_store.tags_for(&raw.path);
                                FileEntry::from_raw(raw, tags)
                            })
                            .collect();
                        finder_core::sort_entries(&mut domain_entries, sc, so, ff);
                        if let Some(tab) = self.controller.model.tabs.iter_mut().find(|t| t.id == tab_id)
                            && let Some(col) = tab.miller_columns.get_mut(col_idx)
                            && col.path == dir
                        {
                            col.entries = domain_entries;
                            col.is_loading = false;
                        }
                        self.controller.recompute_layout();
                        self.controller.mark_dirty(DirtyRegion::CONTENT);
                        self.queue_visible_icons(true);
                    }
                    WorkerMsg::MutationDone {
                        renamed_pairs,
                        created_folder,
                        undo_record,
                        redo_record,
                        undo_after_redo,
                        status_notice,
                        error_notice,
                    } => {
                        if !renamed_pairs.is_empty() {
                            for (from, to) in &renamed_pairs {
                                self.controller.model.tag_store.update_path(from, to);
                            }
                            self.save_tags();
                        }
                        if let Some(action) = undo_record {
                            self.controller.model.undo_stack.push(action);
                        }
                        if let Some(action) = redo_record {
                            self.controller.model.undo_stack.push_redo(action);
                        }
                        if let Some(action) = undo_after_redo {
                            self.controller.model.undo_stack.push_undo_after_redo(action);
                        }
                        if let Some(new_dir) = created_folder {
                            self.pending_select_and_rename = Some(new_dir);
                        }
                        if let Some(msg) = error_notice {
                            self.controller.model.active_tab_mut().status_notice = Some(msg);
                            self.controller.mark_dirty(DirtyRegion::STATUS);
                        } else {
                            self.controller.reload_active_tab(&mut reload_effects);
                            self.controller.remap_pending_selection(&renamed_pairs);
                            if let Some(msg) = status_notice {
                                self.controller.model.active_tab_mut().status_notice = Some(msg);
                                self.controller.mark_dirty(DirtyRegion::STATUS);
                            }
                        }
                    }
                    WorkerMsg::NamesTaken { order, taken } => self.ask_about_names(window, order, &taken),
                    WorkerMsg::Measured { found, depth, done } => {
                        has_urgent_update = true;
                        let now = Instant::now();
                        for Found { folder, date, measure } in found {
                            self.measured_when.insert(folder.clone(), (now, date, depth));
                            self.controller.model.measured.insert(folder, measure);
                        }
                        self.controller.mark_dirty(DirtyRegion::CONTENT);
                        if done && self.controller.model.config.calculate_all_sizes {
                            self.show_folder_sizes();
                        }
                    }
                    WorkerMsg::Made { path, rename } => {
                        has_urgent_update = true;
                        let here = self.controller.model.active_tab().location.as_dir_path();
                        if here.is_some() && here == path.parent() {
                            if rename {
                                self.pending_select_and_rename = Some(path);
                            } else {
                                self.pending_reveal_path = Some(path);
                            }
                            self.controller.reload_active_tab(&mut reload_effects);
                        }
                    }
                    WorkerMsg::Reveal(path) => {
                        has_urgent_update = true;
                        self.reveal(path, &mut reload_effects);
                    }
                    WorkerMsg::Enter(root) => {
                        has_urgent_update = true;
                        let disks = &mut self.controller.model.drives;
                        if let Some(disk) = disks.iter_mut().find(|disk| disk.root_path == root) {
                            disk.state = shell_ports::DiskState::Ready;
                        }
                        self.controller.navigate_to(FinderLocation::Directory(root), &mut reload_effects);
                        let _ = self.fs_tx.send(FsJob::LoadSidebarDrives);
                    }
                    WorkerMsg::DisksChanged => {
                        self.sync_watcher();
                        let _ = self.fs_tx.send(FsJob::LoadSidebarDrives);
                    }
                    WorkerMsg::ServerSpace { root, space } => {
                        self.asked_servers.remove(&root);
                        let disks = &mut self.controller.model.drives;
                        let disk = disks.iter_mut().find(|disk| disk.root_path == root);
                        if let (Some(disk), Some(space)) = (disk, space)
                            && (disk.total_bytes, disk.free_bytes) != space
                        {
                            (disk.total_bytes, disk.free_bytes) = space;
                            self.controller.model.relabel_drives();
                            self.controller.mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                        }
                    }
                    WorkerMsg::NotEjected { root, why } => {
                        has_urgent_update = true;
                        self.controller.model.ejecting.retain(|disk| *disk != root);
                        self.controller.model.active_tab_mut().status_notice = Some(why);
                        self.controller.mark_dirty(DirtyRegion::SIDEBAR.union(DirtyRegion::STATUS));
                        self.sync_watcher();
                    }
                    WorkerMsg::Ejected(root) => {
                        has_urgent_update = true;
                        self.controller.model.ejecting.retain(|disk| *disk != root);
                        let _ = self.fs_tx.send(FsJob::LoadSidebarDrives);
                        let here = self.controller.model.active_tab().location.as_dir_path();
                        if here.is_some_and(|dir| dir.starts_with(&root)) {
                            self.controller.navigate_to(FinderLocation::ThisPc, &mut reload_effects);
                        }
                    }
                    WorkerMsg::Failed(why) => {
                        has_urgent_update = true;
                        self.controller.model.active_tab_mut().status_notice = Some(why);
                        self.controller.mark_dirty(DirtyRegion::STATUS);
                        self.sync_watcher();
                    }
                    WorkerMsg::IconReady { key, bitmap } => {
                        if let Some(evicted) = self.os_icons.insert(key.clone(), bitmap) {
                            self.requested_icons.remove(&evicted);
                        }
                        arrived.insert(key);
                    }
                    WorkerMsg::QuickLookReady { path, content } => {
                        has_urgent_update = true;
                        if matches!(content, QuickLookContent::Text { .. })
                            && !self.renderer.text.has_mono()
                        {
                            let mono = Win32FontSource.load_mono_font();
                            self.renderer.text.set_mono_font(&mono);
                        }
                        let model = &mut self.controller.model;
                        if let Some(shown) = &mut model.gallery
                            && shown.entry.path == path
                            && matches!(shown.content, QuickLookContent::Loading)
                        {
                            shown.content = content.clone();
                            self.controller.mark_dirty(DirtyRegion::CONTENT);
                        }
                        if let Some(ref mut ql) = self.controller.model.quick_look
                            && ql.entry.path == path
                        {
                            ql.content = content;
                            self.controller.recompute_layout();
                            self.controller.mark_dirty(DirtyRegion::FULL);
                        }
                    }
                    WorkerMsg::PathCompletionsReady {
                        generation,
                        suggestions,
                    } => {
                        if generation == self.path_comp_gen
                            && let Some(ref mut gtf) = self.controller.model.go_to_folder
                        {
                            gtf.set_suggestions(suggestions);
                            self.controller.recompute_layout();
                            self.controller.mark_dirty(DirtyRegion::FULL);
                        }
                    }
                    WorkerMsg::DirectoryChanged(changed_dir) => {
                        let is_on_show = match &self.controller.model.active_tab().location {
                            FinderLocation::Directory(dir) => *dir == changed_dir,
                            location => *location == FinderLocation::Trash && is_in_the_trash(&changed_dir),
                        };
                        if is_on_show {
                            self.controller.reload_active_tab(&mut reload_effects);
                        }
                    }
                }
            }
            if !arrived.is_empty() {
                self.controller.mark_files(|entry| {
                    entry.thumbnail_cache_key().is_some_and(|key| arrived.contains(&key))
                        || arrived.contains(&entry.icon_cache_key())
                });
            }
            if let Some((tab_id, is_first)) = streamed_tab_needs_sort {
                // Sort and paint immediately on the first chunk for instant time-to-first-frame;
                // defer full re-sorts of subsequent chunks until `LocationComplete` (or every 2048
                // items) so huge directories never pay O(N^2) sorts on the UI thread.
                let (sc, so) = self.controller.model.sort_for_tab(tab_id);
                let ff = self.controller.model.config.folders_first;
                let model = &self.controller.model;
                let should_sort_now = is_first
                    || model.tabs.iter().find(|t| t.id == tab_id).is_some_and(|t| {
                        // What a search finds shows as it comes, but not under a name being written.
                        let is_search = matches!(t.location, FinderLocation::Search { .. });
                        (is_search && model.rename.is_none())
                            || t.entries.len().saturating_sub(t.visible_indices.len()) >= 2048
                    });
                if should_sort_now {
                    if let Some(tab) = self.controller.model.tabs.iter_mut().find(|t| t.id == tab_id) {
                        tab.append_entries_chunk(Vec::new(), sc, so, ff, false);
                    }
                    self.controller.recompute_layout();
                    self.controller
                        .mark_dirty(DirtyRegion::CONTENT.union(DirtyRegion::STATUS));
                    self.queue_visible_icons(is_first);
                    has_urgent_update = true;
                }
            }
            if !reload_effects.is_empty() {
                has_urgent_update = true;
                self.dispatch_effects(window, reload_effects);
            }

            let mut ipc_effects = Vec::new();
            while let Ok(ipc_msg) = self.ipc_rx.try_recv() {
                has_urgent_update = true;
                match ipc_msg {
                    DockMessage::OpenAt { path } => {
                        if is_a_place(&path) {
                            self.pending_reveal_path = None;
                            self.controller
                                .navigate_to(FinderLocation::of_path(path), &mut ipc_effects);
                            self.sync_shell_window();
                        }
                        window.focus_and_restore();
                    }
                    DockMessage::RevealPath { path } => {
                        self.reveal(path, &mut ipc_effects);
                        window.focus_and_restore();
                    }
                    DockMessage::ThemeChanged { mode } => {
                        self.glass_dark_mode = matches!(mode, IpcThemeMode::Dark);
                    }
                    DockMessage::AppearanceChanged { appearance } => {
                        let os_dark = self.controller.model.os_dark;
                        self.apply_appearance(appearance, os_dark, window);
                    }
                    DockMessage::LanguageChanged { language } => {
                        if set_active_language(language) {
                            self.speak_again(window);
                        }
                    }
                    DockMessage::FocusWindow => {
                        window.focus_and_restore();
                    }
                    DockMessage::NewFolder => {
                        if let Some(parent) = self.controller.current_writable_dir() {
                            ipc_effects.push(FinderEffect::CreateFolder { parent });
                        }
                        window.focus_and_restore();
                    }
                    DockMessage::SetViewMode { mode } => {
                        let next_view = match mode.as_str() {
                            "icons" => finder_core::ViewMode::Icons,
                            "columns" => finder_core::ViewMode::Columns,
                            "gallery" => finder_core::ViewMode::Gallery,
                            _ => finder_core::ViewMode::List,
                        };
                        self.controller.switch_view_mode(next_view, &mut ipc_effects);
                        window.focus_and_restore();
                    }
                    DockMessage::ToggleHiddenFiles => {
                        self.controller.model.config.show_hidden =
                            !self.controller.model.config.show_hidden;
                        ipc_effects.push(FinderEffect::SaveConfig);
                        self.controller.reload_active_tab(&mut ipc_effects);
                        window.focus_and_restore();
                    }
                    DockMessage::Refresh => {
                        // The desktop may have changed the tags.
                        self.tags_seen = written_at(&self.tags_path);
                        self.controller.model.tag_store = TagStore::load_or_default(&self.tags_path);
                        self.controller.model.refresh_entry_tags();
                        self.controller.reload_active_tab(&mut ipc_effects);
                    }
                    DockMessage::OpenThisPc => {
                        self.controller
                            .navigate_to(FinderLocation::ThisPc, &mut ipc_effects);
                        window.focus_and_restore();
                    }
                    DockMessage::OpenRecents => {
                        self.controller
                            .navigate_to(FinderLocation::Recents, &mut ipc_effects);
                        window.focus_and_restore();
                    }
                    DockMessage::Ping => {}
                }
            }
            if !ipc_effects.is_empty() {
                self.dispatch_effects(window, ipc_effects);
            }
            has_urgent_update
        }

        /// Says everything again after the language changed: what is drawn reads the new texts
        /// by itself, and the names kept in the model are made anew. Drives are named by a
        /// worker, and take their names when it answers.
        fn speak_again(&mut self, window: &mut FinderWindowCtx<'_>) {
            self.known_folders = discover_known_folders(&self.fs);
            let model = &mut self.controller.model;
            let drives = std::mem::take(&mut model.drives);
            model.rebuild_sidebar(&self.known_folders, drives);
            model.relabel_entries();
            let _ = self.fs_tx.send(FsJob::LoadSidebarDrives);
            window.set_title(&window_title(&self.controller.model));
            self.controller.recompute_layout();
            self.controller.mark_dirty(DirtyRegion::FULL);
        }

        fn ensure_animation_timer(&mut self, window: &mut MakoAppWindow) {
            let needs = self.controller.is_animating();
            if needs != self.animating {
                if needs {
                    self.last_tick = Instant::now();
                }
                self.animating = needs;
                window.set_animating(needs);
            }
        }

        /// Shows what an input changed: now, or with the next frame when things are moving. Each
        /// refresh of the display has one frame then, whatever the mouse sends between two.
        fn show_answer(&mut self, window: &mut MakoAppWindow) {
            let was_moving = self.animating;
            self.ensure_animation_timer(window);
            if !was_moving || !self.animating {
                self.render_if_dirty(window);
            }
        }

        /// Has the film under the pointer play, if there is one, and the one that did stop.
        fn follow_film(&mut self) {
            let place = self.controller.film_to_play();
            // One that has no picture cannot be read.
            let place = place.filter(|film| {
                film.is_large || film.entry.thumbnail_cache_key().is_some_and(|key| self.os_icons.as_map().contains_key(&key))
            });
            let now = place.map(|film| {
                // In Quick Look, of the size its still picture has there: the frames go over it.
                let rect = match self.controller.model.quick_look.as_ref().map(|shown| &shown.content) {
                    Some(QuickLookContent::Image { bitmap: still, .. }) => film_rect(still, film.rect, 0.0),
                    _ => film.rect,
                };
                let (wide, high) = (rect.width.round() as u32, rect.height.round() as u32);
                let most = if film.is_large { (wide, high) } else { (THUMB_SIZE * 2, THUMB_SIZE * 2) };
                (Film { path: film.entry.path.clone(), most }, film.rect, film.is_large)
            });
            let is_same = match (&self.film, &now) {
                (Some(before), Some((film, rect, _))) => before.path == film.path && before.rect == *rect,
                (before, now) => before.is_none() && now.is_none(),
            };
            if is_same {
                return;
            }
            let before = self.film.take();
            if let Some(before) = before.as_ref().filter(|before| before.picture.is_some()) {
                self.controller.mark_film(before.rect);
            }
            self.film = now.as_ref().map(|(film, rect, is_large)| PlayingFilm {
                path: film.path.clone(),
                rect: *rect,
                is_large: *is_large,
                // The same one somewhere else, as while the files scroll, goes on from where it is.
                picture: before
                    .filter(|before| before.path == film.path && before.is_large == *is_large)
                    .and_then(|before| before.picture),
            });
            if let Some(film) = self.film.as_ref().filter(|film| film.picture.is_some()) {
                self.controller.mark_film(film.rect);
            }
            self.player.show(now.map(|(film, ..)| film));
        }

        /// Puts the frame that the player is at where the film plays.
        fn take_frame(&mut self) {
            let (Some(shown), Some(film)) = (self.player.take(), &mut self.film) else {
                return;
            };
            film.picture = match shown {
                Shown::Picture(frame) if film.is_large => Some(frame),
                Shown::Picture(frame) => Some(frame_film_thumbnail(&frame, THUMB_SIZE)),
                Shown::Over => None,
            };
            let rect = film.rect;
            self.controller.mark_film(rect);
        }

        fn render_if_dirty(&mut self, window: &mut MakoAppWindow) {
            self.queue_visible_icons(false);
            self.follow_film();
            if let Some(entry) = self.controller.follow_gallery() {
                self.load_preview(entry);
            }
            self.flush_layout_perf();
            // Keep DWM's live HostBackdrop blur strictly clipped to the translucent sidebar
            // (cuts GPU backdrop blur area by ~80% behind the opaque right content pane!).
            let glass_w = self.controller.layout.sidebar_rect.right();
            if (glass_w - self.last_glass_width).abs() > 0.5 {
                self.last_glass_width = glass_w;
                window.set_glass_width(glass_w);
            }
            let dirty = self.controller.take_dirty();
            if dirty.is_empty() || self.width == 0 || self.height == 0 {
                return;
            }
            self.sync_shell_window();
            let needed = self.width * self.height;
            if self.frame_buf.len() != needed {
                self.frame_buf.resize(needed, 0);
            }
            let now_local = now_local_datetime(self.controller.model.utc_offset_secs);
            let ctx = FinderRenderContext {
                controller: &self.controller,
                os_icons: self.os_icons.as_map(),
                now_local,
                glass_backdrop: window.has_glass_backdrop(),
                film: self.film.as_ref(),
            };
            let t_render = perf::is_enabled().then(Instant::now);
            let painted = self
                .renderer
                .paint(&ctx, dirty, self.width, self.height, &mut self.frame_buf);
            if let Some(start) = t_render {
                perf::record("render", start.elapsed());
            }
            let t_blt = perf::is_enabled().then(Instant::now);
            let (width, height) = (self.width as u32, self.height as u32);
            let shown = window.present_moved(width, height, &self.frame_buf, &painted.moved, &painted.rects);
            if shown.is_err() {
                // The next frame goes over this one, which is not there.
                self.controller.mark_dirty(DirtyRegion::FULL);
            }
            if let Some(start) = t_blt {
                perf::record("bitblt", start.elapsed());
            }
        }
    }

    impl FinderWindowHandler for FinderApp {
        fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget {
            self.controller.chrome_hit_test(local_x, local_y)
        }

        fn cursor_shape(&self) -> WinCursor {
            match self.controller.cursor_shape {
                CursorShape::Arrow => WinCursor::Arrow,
                CursorShape::ResizeEw => WinCursor::ResizeEw,
                CursorShape::Text => WinCursor::Text,
            }
        }

        fn menus(&mut self) -> Vec<FinderBarMenu> {
            let paths = self.controller.selected_paths_for_active_view();
            let facts = self.facts_for(&paths, true);
            self.controller.bar_menus(&facts)
        }

        fn on_event(&mut self, window: &mut FinderWindowCtx<'_>, event: FinderWindowEvent) {
            match event {
                FinderWindowEvent::WorkerWake => {
                    let t_wake = perf::is_enabled().then(Instant::now);
                    self.coalesced_wake.clear_pending();
                    if self.wallpaper_dirty.swap(false, Ordering::AcqRel) {
                        self.sample_wallpaper(window);
                    }
                    let urgent = self.drain_worker_messages(window);
                    self.take_frame();
                    // While a 120/144 Hz VSync animation (smooth scroll / pill glide) is active,
                    // let the next VSync `AnimationTick` paint newly arrived thumbnails once per
                    // refresh instead of interrupting mid-frame between VSyncs!
                    if urgent || !self.animating {
                        self.render_if_dirty(window);
                    }
                    if let Some(start) = t_wake {
                        perf::record("wake_to_present", start.elapsed());
                    }
                }
                FinderWindowEvent::AnimationTick => {
                    let now = window.refreshed_at();
                    let dt = now.saturating_duration_since(self.last_tick).as_secs_f32().clamp(0.004, 0.05);
                    self.last_tick = now;
                    perf::record("tick_gap", std::time::Duration::from_secs_f32(dt));
                    let late = self.controller.after_a_while(dt);
                    if !late.is_empty() {
                        self.dispatch_effects(window, late);
                    }
                    let still = self.controller.step_animations(dt);
                    self.icon_queue.set_scrolling(self.controller.is_scrolling());
                    self.render_if_dirty(window);
                    if !still {
                        self.animating = false;
                        window.set_animating(false);
                    }
                }
                FinderWindowEvent::PaintRequested => {
                    self.controller.mark_dirty(DirtyRegion::FULL);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::SmokeTimeout | FinderWindowEvent::CloseRequested => {
                    self.save_as_it_goes(window);
                    window.request_close();
                }
                FinderWindowEvent::ExternalDrop(paths) => {
                    if self.controller.drops_go_to_the_trash() {
                        self.dispatch_effects(window, vec![FinderEffect::TrashItems(paths)]);
                        return;
                    }
                    let sources = paths;
                    let folder = self.controller.folder_for_a_drop();
                    // Let go of where they already are, files stay as they are.
                    let is_new = |dir: &PathBuf| sources.iter().any(|path| path.parent() != Some(dir));
                    if let Some(dst_dir) = folder.filter(is_new) {
                        self.transfer(window, sources, dst_dir, false);
                    }
                }
                FinderWindowEvent::FilesOver(at) => {
                    self.controller.files_over(at);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::Resized {
                    width,
                    height,
                    dpi_scale,
                    maximized,
                } => {
                    self.width = width as usize;
                    self.height = height as usize;
                    self.controller.set_maximized(maximized);
                    let effects = self.controller.handle_input(UiInput::Resized {
                        width: width as f32,
                        height: height as f32,
                        dpi_scale,
                    });
                    self.dispatch_effects(window, effects);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::FocusChanged(focused) => {
                    if focused {
                        self.catch_up(window);
                    }
                    let effects = self.controller.handle_input(UiInput::FocusChanged(focused));
                    self.dispatch_effects(window, effects);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::SystemThemeChanged(dark) => {
                    let appearance = self.controller.model.appearance;
                    self.apply_appearance(appearance, dark, window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::SystemMotionChanged(reduced) => {
                    self.system_reduce_motion = reduced;
                    self.controller.set_reduced_motion(
                        self.controller.model.appearance.reduce_motion || reduced,
                    );
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::DisksChanged => {
                    let _ = self.fs_tx.send(FsJob::LoadSidebarDrives);
                }
                FinderWindowEvent::WallpaperChanged => {
                    let wake = self.coalesced_wake.clone();
                    let wp_dirty = Arc::clone(&self.wallpaper_dirty);
                    self.wallpaper.load_with_wake(move || {
                        wp_dirty.store(true, Ordering::Release);
                        wake.wake();
                    });
                }
                FinderWindowEvent::MoveFinished => {
                    self.sample_wallpaper(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::MouseMove { x, y, mods } => {
                    let effects = self.controller.handle_input(UiInput::PointerMove {
                        x,
                        y,
                        mods: to_mods(mods),
                    });
                    self.dispatch_effects(window, effects);
                    self.show_answer(window);
                }
                FinderWindowEvent::MouseLeave => {
                    let effects = self.controller.handle_input(UiInput::PointerLeave);
                    self.dispatch_effects(window, effects);
                    self.show_answer(window);
                }
                FinderWindowEvent::CaptureLost => {
                    let effects = self.controller.handle_input(UiInput::CaptureLost);
                    self.dispatch_effects(window, effects);
                    self.show_answer(window);
                }
                FinderWindowEvent::MouseDown { x, y, button, mods } => {
                    let btn = match button {
                        0 => MouseButton::Left,
                        1 => MouseButton::Right,
                        2 => MouseButton::Middle,
                        3 => MouseButton::Back,
                        _ => MouseButton::Forward,
                    };
                    let effects = self.controller.handle_input(UiInput::PointerDown {
                        x,
                        y,
                        button: btn,
                        mods: to_mods(mods),
                    });
                    self.dispatch_effects(window, effects);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::MouseUp { x, y, button, mods } => {
                    let btn = if button == 0 {
                        MouseButton::Left
                    } else {
                        MouseButton::Right
                    };
                    let effects = self.controller.handle_input(UiInput::PointerUp {
                        x,
                        y,
                        button: btn,
                        mods: to_mods(mods),
                    });
                    self.dispatch_effects(window, effects);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::DoubleClick { x, y, mods } => {
                    let effects = self.controller.handle_input(UiInput::DoubleClick {
                        x,
                        y,
                        mods: to_mods(mods),
                    });
                    self.dispatch_effects(window, effects);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::Wheel {
                    x,
                    y,
                    delta_x,
                    delta_y,
                    mods,
                } => {
                    let effects = self.controller.handle_input(UiInput::Wheel {
                        x,
                        y,
                        delta_x,
                        delta_y,
                        mods: to_mods(mods),
                    });
                    self.dispatch_effects(window, effects);
                    // At rest, the first step is taken now, so that nothing is waited for. On the
                    // way each refresh draws one frame, whatever the wheel sends between two: a
                    // step and a frame more for each notch had the list go in jumps.
                    if !self.animating {
                        let _ = self.controller.step_animations(1.0 / 120.0);
                        self.ensure_animation_timer(window);
                        self.render_if_dirty(window);
                    }
                }
                FinderWindowEvent::KeyDown { vk, mods } => {
                    if let Some(key) = map_vk(vk) {
                        let effects = self.controller.handle_input(UiInput::KeyDown {
                            key,
                            mods: to_mods(mods),
                        });
                        self.dispatch_effects(window, effects);
                        self.show_answer(window);
                    }
                }
                FinderWindowEvent::Char(ch) => {
                    let effects = self.controller.handle_input(UiInput::CharInput(ch));
                    self.dispatch_effects(window, effects);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::ContextMenuSelected(action) => {
                    self.choose_in_menu(window, action);
                }
                FinderWindowEvent::ContextMenuDismissed => self.pending_menu = None,
                FinderWindowEvent::Answered(answer) => self.answered(window, answer),
                FinderWindowEvent::BarCommand(command) => {
                    let paths = self.controller.selected_paths_for_active_view();
                    self.run_command(window, command, &paths);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
            }
        }
    }

    fn to_mods(m: WinModifiers) -> Modifiers {
        Modifiers {
            ctrl: m.ctrl,
            shift: m.shift,
            alt: m.alt,
        }
    }

    fn map_vk(vk: u16) -> Option<KeyCode> {
        match vk {
            finder_vk::UP => Some(KeyCode::Up),
            finder_vk::DOWN => Some(KeyCode::Down),
            finder_vk::LEFT => Some(KeyCode::Left),
            finder_vk::RIGHT => Some(KeyCode::Right),
            finder_vk::HOME => Some(KeyCode::Home),
            finder_vk::END => Some(KeyCode::End),
            finder_vk::PAGE_UP => Some(KeyCode::PageUp),
            finder_vk::PAGE_DOWN => Some(KeyCode::PageDown),
            finder_vk::ENTER => Some(KeyCode::Enter),
            finder_vk::ESCAPE => Some(KeyCode::Escape),
            finder_vk::BACKSPACE => Some(KeyCode::Backspace),
            finder_vk::DELETE => Some(KeyCode::Delete),
            finder_vk::SPACE => Some(KeyCode::Space),
            finder_vk::TAB => Some(KeyCode::Tab),
            finder_vk::F2 => Some(KeyCode::F2),
            finder_vk::F5 => Some(KeyCode::F5),
            finder_vk::BROWSER_BACK => Some(KeyCode::BrowserBack),
            finder_vk::BROWSER_FORWARD => Some(KeyCode::BrowserForward),
            finder_vk::OEM_OPEN_BRACKET => Some(KeyCode::Char('[')),
            finder_vk::OEM_CLOSE_BRACKET => Some(KeyCode::Char(']')),
            finder_vk::OEM_PLUS | finder_vk::ADD => Some(KeyCode::Char('+')),
            finder_vk::OEM_MINUS | finder_vk::SUBTRACT => Some(KeyCode::Char('-')),
            finder_vk::NUMPAD0 => Some(KeyCode::Char('0')),
            0x30..=0x39 => Some(KeyCode::Char((vk as u8) as char)),
            0x41..=0x5A => Some(KeyCode::Char(((vk as u8) as char).to_ascii_lowercase())),
            0xBE => Some(KeyCode::Char('.')),
            // The slash of the keyboards that have it there, of the Brazilian one and of the numbers.
            0xBF | 0xC1 | 0x6F => Some(KeyCode::Char('/')),
            _ => None,
        }
    }

    pub fn run() -> anyhow::Result<()> {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if transfer::run(&args) || file_info::run(&args) {
            return Ok(());
        }
        let cli = CliArgs::parse();
        if let Some(LaunchTarget::FallbackExplorer(ref args)) = cli.target {
            launch_windows_explorer_fallback(args);
            return Ok(());
        }

        let picker_request = cli.picker_request.as_deref().map(read_picker_request).transpose()?;
        let is_picker = picker_request.is_some();

        let fallback_home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\"));
        let target = match &picker_request {
            Some(request) => request.initial_dir.clone().filter(|dir| dir.is_dir()).map(LaunchTarget::OpenDir),
            None => cli.target,
        };
        let (target_dir, initial_reveal) = match target {
            Some(LaunchTarget::Reveal(path)) => {
                let parent = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty() && p.exists())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| fallback_home.clone());
                (Some(parent), Some(path))
            }
            Some(LaunchTarget::OpenDir(path)) if path.is_file() => {
                let parent = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty() && p.exists())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| fallback_home.clone());
                (Some(parent), Some(path))
            }
            Some(LaunchTarget::OpenDir(path)) if is_a_place(&path) => (Some(path), None),
            _ => (None, None),
        };

        // Acquire the single-instance lock BEFORE reading configs or enumerating known folders so
        // secondary invocations ("Show in folder", Win+E) hand off to the running Finder in <2ms.
        // A test's window is an instance of its own, which hears nobody: it never drives the Finder
        // the user has open, and is never driven by "Show in folder".
        let is_test = cli.smoke_test_ms.is_some();
        // So is one more window: "Show in folder" and Win+E stay with the first one. And so is one
        // where a file is picked for another program.
        let is_alone = is_test || cli.new_window || is_picker;
        let instance = if is_alone {
            let kind = if is_test { "Test" } else { "Window" };
            format!("Local\\MakoFinder_{kind}_{}", std::process::id())
        } else {
            "Local\\MakoFinder_SingleInstance_v1".to_string()
        };
        let _instance_guard = match SingleInstanceGuard::acquire_named(&instance) {
            Ok(guard) => guard,
            Err(PortError::AlreadyRunning) => {
                allow_foreground_handoff();
                let pipe = default_pipe_name();
                let nav_msg = match initial_reveal {
                    Some(path) => DockMessage::RevealPath { path },
                    None => DockMessage::OpenAt {
                        path: target_dir.unwrap_or(fallback_home),
                    },
                };
                let _ = once_it_listens(std::time::Duration::from_millis(500), || {
                    send_dock_message(&pipe, &nav_msg).map(|_| ())
                });
                if let Some(dark) = cli.glass_theme_override {
                    let mode = if dark {
                        IpcThemeMode::Dark
                    } else {
                        IpcThemeMode::Light
                    };
                    let _ = send_dock_message(&pipe, &DockMessage::ThemeChanged { mode });
                }
                return Ok(());
            }
            Err(e) => return Err(anyhow::anyhow!(e)),
        };

        enable_per_monitor_v2();
        perf::init(cli.perf_trace, cli.perf_trace_file.clone());

        let base_dir = appdata_dir();
        set_active_language(chosen_language(&base_dir));
        let config_path = base_dir.join("finder.json");
        let tags_path = base_dir.join("finder_tags.json");

        let mut config = FinderConfig::load_or_create(&config_path);
        let (config_seen, tags_seen) = (written_at(&config_path), written_at(&tags_path));
        // Finder window always follows Windows' App Theme (`AppsUseLightTheme`) without overwriting finder.json.
        let system_dark = windows_apps_use_dark_theme();
        config.theme = if system_dark {
            FinderThemeMode::Dark
        } else {
            FinderThemeMode::Light
        };
        // Context menus / submenus follow the Dock's Liquid Glass theme (`--dark`/`--light` -> dock.json -> Light).
        let glass_dark_mode = cli
            .glass_theme_override
            .or_else(|| load_global_dock_dark_mode(&base_dir))
            .unwrap_or(false);
        let tag_store = TagStore::load_or_default(&tags_path);
        let fs = Win32Filesystem;

        // Discover well-known user folders and live volumes for the sidebar.
        let known_folders = discover_known_folders(&fs);
        let home_dir = fs
            .known_folder_path(KnownFolderKind::Home)
            .unwrap_or(fallback_home);
        let start_dir = target_dir.unwrap_or_else(|| home_dir.clone());

        let initial_location = FinderLocation::of_path(start_dir.clone());

        let monitor = primary_monitor_metrics();
        let default_w = 1140;
        let default_h = 700;
        let mut win_rect = config.window_rect.filter(|r| r.width >= 680 && r.height >= 420).unwrap_or_else(|| {
            ScreenRect::new(
                monitor.work_area.x + (monitor.work_area.width - default_w) / 2,
                monitor.work_area.y + (monitor.work_area.height - default_h) / 2,
                default_w,
                default_h,
            )
        });
        if let Some(request) = &picker_request {
            win_rect = dialog_rect(request.over, 940, 620);
        }

        if cli.new_window && !is_test {
            // Not right over the other one.
            win_rect.x += 28;
            win_rect.y += 28;
        }

        let mut model = FinderModel::new(
            config,
            tag_store,
            initial_location.clone(),
            local_utc_offset_secs(),
        );
        if let Some(request) = picker_request {
            model.picker = Some(PickerState::from_request(request));
            model.refresh_active_visible();
        }
        let mut glass = GlassProfile::default();
        if let Some((appearance, os_dark)) = load_global_dock_glass(&base_dir) {
            model.apply_appearance(appearance, os_dark);
            glass = appearance.glass;
        }
        // Populate Favorites/OneDrive/Tags immediately; drives stream in asynchronously via `fs-worker`.
        model.rebuild_sidebar(&known_folders, Vec::new());

        let dark_mode = model.config.theme == FinderThemeMode::Dark;
        let mut window = FinderWindow::create(
            win_rect,
            &window_title(&model),
            dark_mode,
        )
        .context("failed to create Finder window")?;
        window.set_glass(glass, dark_mode);

        if let Some(ms) = cli.smoke_test_ms {
            window.start_smoke_timer(ms);
        }

        let (cw, ch, dpi_scale) = window.client_size_and_dpi();
        let fonts = Win32FontSource.load_ui_fonts();
        let renderer = FinderRenderer::new(&fonts);
        let system_reduce_motion = platform_windows::system_prefers_reduced_motion();
        let mut controller = FinderController::new(model, cw as f32, ch as f32, dpi_scale);
        controller.set_reduced_motion(
            controller.model.appearance.reduce_motion || system_reduce_motion,
        );
        controller.set_perf_trace(perf::is_enabled());

        let wake = window.wake_handle();
        let coalesced_wake = CoalescedWake::new(wake);
        let wallpaper_dirty = Arc::new(AtomicBool::new(true));
        let (worker_tx, worker_rx) = mpsc::channel();
        let (ipc_tx, ipc_rx) = mpsc::channel();
        // Register with Windows' `IShellWindows` right after window creation so cold-start
        // `SHOpenFolderAndSelectItems` callers immediately discover Finder and deliver `SelectItem`.
        let shell_window = (!is_alone)
            .then(|| window.register_shell_window(initial_location.as_dir_path(), ipc_tx.clone()))
            .flatten();
        let _ipc_server = (!is_alone).then(|| FinderIpcServer::start(ipc_tx, wake)).flatten();
        let (fs_tx, fs_rx) = mpsc::channel();
        let icon_queue = IconJobQueue::new();
        let active_load_gen = Arc::new(AtomicU64::new(1));
        let active_thumb_gen = Arc::new(AtomicU64::new(1));

        spawn_fs_worker_pool(
            fs_rx,
            worker_tx.clone(),
            wake,
            Arc::clone(&active_load_gen),
        );
        spawn_icon_worker_pool(
            icon_queue.clone(),
            worker_tx.clone(),
            coalesced_wake.clone(),
            Arc::clone(&active_thumb_gen),
        );

        let initial_tab_id = controller.model.active_tab().id;
        let show_hidden = controller.model.config.show_hidden;
        let mut tab_load_gen = HashMap::new();
        tab_load_gen.insert(initial_tab_id, 1);
        let _ = fs_tx.send(FsJob::LoadLocation {
            tab_id: initial_tab_id,
            generation: 1,
            location: initial_location,
            show_hidden,
            tagged_paths: Vec::new(),
        });
        let _ = fs_tx.send(FsJob::LoadSidebarDrives);

        let mut app = FinderApp {
            config_path,
            tags_path,
            glass_dark_mode,
            glass_follows_dock: cli.glass_theme_override.is_none(),
            controller,
            renderer,
            fs,
            fs_tx,
            icon_queue,
            worker_rx,
            ipc_rx,
            worker_tx_clone: worker_tx,
            wake,
            coalesced_wake: coalesced_wake.clone(),
            wallpaper_dirty: Arc::clone(&wallpaper_dirty),
            last_glass_width: -1.0,
            searches: HashMap::new(),
            active_load_gen,
            active_thumb_gen,
            path_comp_gen: 0,
            home_dir,
            tab_load_gen,
            next_load_gen: 1,
            watchers: Vec::new(),
            watched: None,
            asked: None,
            shell_window,
            known_folders,
            os_icons: IconLruCache::new(384),
            requested_icons: HashSet::with_capacity(128),
            in_view: InView::default(),
            pending_select_and_rename: None,
            pending_reveal_path: initial_reveal,
            pending_menu: None,
            programs: HashMap::new(),
            measurer: Measurer::default(),
            asked_servers: std::collections::HashSet::new(),
            measured_for: None,
            measured_when: HashMap::new(),
            is_alone,
            config_seen,
            tags_seen,
            frame_buf: vec![0u32; (cw as usize) * (ch as usize)],
            width: cw as usize,
            height: ch as usize,
            last_tick: Instant::now(),
            animating: false,
            system_reduce_motion,
            wallpaper: WallpaperProbe::default(),
            picker_result: cli.picker_result,
            player: {
                let wake = coalesced_wake.clone();
                FilmPlayer::new(move || wake.wake())
            },
            film: None,
        };
        {
            let wake_handle = coalesced_wake;
            let wp_dirty = wallpaper_dirty;
            app.wallpaper.load_with_wake(move || {
                wp_dirty.store(true, Ordering::Release);
                wake_handle.wake();
            });
        }
        app.sync_watcher();
        app.ensure_animation_timer(&mut window);
        app.render_if_dirty(&mut window);
        window.run_event_loop(&mut app);
        app.flush_layout_perf();
        perf::flush();
        Ok(())
    }

    #[cfg(test)]
    mod cli_tests {
        use super::*;

        #[test]
        fn parses_folder_and_select_arguments() {
            let dir = CliArgs::parse_from(["--dark", r"C:\Users\Daniel\Downloads"]);
            assert_eq!(dir.glass_theme_override, Some(true));
            assert_eq!(
                dir.target,
                Some(LaunchTarget::OpenDir(PathBuf::from(
                    r"C:\Users\Daniel\Downloads"
                )))
            );

            let inline_select =
                CliArgs::parse_from([r"/select,C:\Users\Daniel\Downloads\report.pdf"]);
            assert_eq!(
                inline_select.target,
                Some(LaunchTarget::Reveal(PathBuf::from(
                    r"C:\Users\Daniel\Downloads\report.pdf"
                )))
            );

            let split_select =
                CliArgs::parse_from(["/select,", r"C:\Users\Daniel\My Docs\notes.txt"]);
            assert_eq!(
                split_select.target,
                Some(LaunchTarget::Reveal(PathBuf::from(
                    r"C:\Users\Daniel\My Docs\notes.txt"
                )))
            );

            let picker = CliArgs::parse_from([
                "--picker-request",
                r"C:\Temp\req.json",
                "--picker-result",
                r"C:\Temp\res.json",
            ]);
            assert_eq!(picker.picker_request, Some(PathBuf::from(r"C:\Temp\req.json")));
            assert_eq!(picker.picker_result, Some(PathBuf::from(r"C:\Temp\res.json")));

            let long_select = CliArgs::parse_from(["--select", r"C:\temp\archive.zip"]);
            assert_eq!(
                long_select.target,
                Some(LaunchTarget::Reveal(PathBuf::from(r"C:\temp\archive.zip")))
            );

            let explorer_switch = CliArgs::parse_from(["/e,", r"D:\Projects"]);
            assert_eq!(
                explorer_switch.target,
                Some(LaunchTarget::OpenDir(PathBuf::from(r"D:\Projects")))
            );
        }

        #[test]
        fn virtual_shell_uris_and_clsids_fall_back_to_explorer() {
            let control_panel =
                CliArgs::parse_from(["shell:::{26EE0668-A00A-44D7-9371-BEB064C98683}"]);
            assert_eq!(
                control_panel.target,
                Some(LaunchTarget::FallbackExplorer(vec![
                    "shell:::{26EE0668-A00A-44D7-9371-BEB064C98683}".to_string()
                ]))
            );

            let bare_clsid =
                CliArgs::parse_from(["::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"]);
            assert!(matches!(
                bare_clsid.target,
                Some(LaunchTarget::FallbackExplorer(_))
            ));

            let search_uri = CliArgs::parse_from(["search-ms:query=invoice"]);
            assert!(matches!(
                search_uri.target,
                Some(LaunchTarget::FallbackExplorer(_))
            ));

            // UNC network paths are regular filesystem paths, NOT virtual shell URIs.
            for name in ["shell:RecycleBinFolder", "::{645FF040-5081-101B-9F08-00AA002F954E}"] {
                let bin = CliArgs::parse_from([name]);
                assert_eq!(bin.target, Some(LaunchTarget::OpenDir(TRASH_NAME.into())), "{name}");
            }

            let unc = CliArgs::parse_from([r"\\nas\media"]);
            assert_eq!(
                unc.target,
                Some(LaunchTarget::OpenDir(PathBuf::from(r"\\nas\media")))
            );
        }

        fn thumb(index: usize) -> IconJob {
            IconJob::ImageThumb { key: format!("thumb:{index}"), path: PathBuf::new(), size: 128, generation: 1 }
        }

        fn film(index: usize) -> IconJob {
            IconJob::FilmThumb { key: format!("film:{index}"), path: PathBuf::new(), size: 128, generation: 1 }
        }

        fn places<'a>(jobs: impl IntoIterator<Item = &'a IconJob>) -> HashMap<String, usize> {
            let keys = jobs.into_iter().filter_map(IconJob::key);
            keys.enumerate().map(|(place, key)| (key.to_string(), place)).collect()
        }

        fn next(queue: &IconJobQueue) -> Option<String> {
            queue.pop_blocking()?.key().map(str::to_string)
        }

        #[test]
        fn a_thumbnail_that_lost_its_place_can_be_asked_for_again() {
            let queue = IconJobQueue::new();
            let first: Vec<IconJob> = (0..40).map(thumb).collect();
            let wanted = places(&first);
            assert!(queue.want(first, &wanted).is_empty());
            // Scrolled by half a screen: what is on it is made first, and what left it is not made.
            let now: Vec<IconJob> = (20..60).map(thumb).collect();
            let wanted = places(&now);
            let dropped = queue.want(now.into_iter().skip(20).collect(), &wanted);
            let dropped: HashSet<String> = dropped.into_iter().collect();
            assert_eq!(dropped, (0..20).map(|index| format!("thumb:{index}")).collect());
            for index in 20..60 {
                assert_eq!(next(&queue).as_deref(), Some(format!("thumb:{index}").as_str()));
            }
        }

        #[test]
        fn films_wait_for_the_scroll_to_stop() {
            let queue = IconJobQueue::new();
            let jobs = vec![film(1), film(2), thumb(3)];
            let wanted = places(&jobs);
            queue.set_scrolling(true);
            queue.want(jobs, &wanted);
            assert_eq!(next(&queue).as_deref(), Some("thumb:3"));
            let waiting = {
                let queue = queue.clone();
                std::thread::spawn(move || (next(&queue), queue.film_is_done(), next(&queue)))
            };
            queue.set_scrolling(false);
            let (one, (), two) = waiting.join().expect("the worker ends");
            assert_eq!((one.as_deref(), two.as_deref()), (Some("film:1"), Some("film:2")));
        }

        #[test]
        fn pictures_are_asked_for_where_the_scroll_goes() {
            // At rest, a few to each side of the ten on the screen.
            assert_eq!(nearest_first(50..60, 1000, 2, None), (50..62).chain([49, 48]).collect::<Vec<_>>());
            // On the way down, one screen more of them, and the nearest first.
            assert_eq!(nearest_first(50..60, 1000, 2, Some(Way::Down)), (50..70).chain([49, 48]).collect::<Vec<_>>());
            let up: Vec<usize> = (50..60).chain((40..50).rev()).chain([60, 61]).collect();
            assert_eq!(nearest_first(50..60, 1000, 2, Some(Way::Up)), up);
            // Never one that is not there, nor all of a large folder.
            assert_eq!(nearest_first(0..5, 6, 8, Some(Way::Down)), (0..6).collect::<Vec<_>>());
            assert!(nearest_first(0..0, 0, 8, None).is_empty());
            assert!(nearest_first(9_000..9_040, 100_000, 8, Some(Way::Down)).len() <= 88);
        }

        #[test]
        fn a_picture_is_asked_for_only_near_the_screen() {
            use finder_core::{SortColumn, SortOrder};
            let file = |index: u32| FsEntryRaw {
                name: format!("{index:05}.jpg"),
                path: PathBuf::from(format!(r"C:\Files\{index:05}.jpg")),
                is_dir: false,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 1000,
                modified_unix_secs: 1_796_397_960,
                created_unix_secs: 0,
                accessed_unix_secs: 0,
                extension: "jpg".to_string(),
            };
            let entries: Vec<FileEntry> = (0..5000).map(|index| FileEntry::from_raw(file(index), Vec::new())).collect();
            for view_mode in ViewMode::ALL {
                let config = FinderConfig { view_mode, ..Default::default() };
                let place = FinderLocation::Directory(PathBuf::from(r"C:\Files"));
                let model = FinderModel::new(config, TagStore::new(), place, 0);
                let mut controller = FinderController::new(model, 1140.0, 650.0, 1.0);
                controller.model.active_tab_mut().set_entries(entries.clone(), SortColumn::Name, SortOrder::Asc, true, None);
                controller.recompute_layout();
                let mut seen = InView::default().after(&controller, 1);
                assert_eq!(seen.way, None);
                assert_eq!(seen.after(&controller, 1), seen);
                let places: HashSet<PathBuf> = seen.files(&controller).map(|entry| entry.path.clone()).collect();
                assert!(places.len() < 120, "{view_mode:?}: {}", places.len());
                if view_mode == ViewMode::Columns {
                    continue;
                }
                // The other way round, others are in the same places.
                controller.model.active_tab_mut().resort(SortColumn::Name, SortOrder::Desc, true);
                controller.recompute_layout();
                assert_ne!(seen.after(&controller, 1), seen, "{view_mode:?}");
                let (x, y) = (controller.layout.content_viewport.center_x(), controller.layout.content_viewport.bottom() - 40.0);
                for _ in 0..6 {
                    controller.handle_input(UiInput::Wheel { x, y, delta_x: 0.0, delta_y: -3.0, mods: Modifiers::default() });
                    controller.step_animations(1.0 / 60.0);
                    seen = seen.after(&controller, 1);
                }
                assert_eq!(seen.way, Some(Way::Down), "{view_mode:?}");
                assert!(seen.files(&controller).count() < 200, "{view_mode:?}");
            }
        }
    }
}

#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Mako Finder entry point (`mako-finder.exe`).
//!
//! Zero `unsafe` in this binary crate; all OS interop lives strictly inside `platform-windows`.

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
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    use anyhow::Context;
    use finder_core::{
        DriveConnectionState, FileEntry, FileKind, FinderConfig, FinderLocation, FinderModel,
        FinderThemeMode, LocalDateTime, QuickLookContent, TagColor, TagStore, UndoAction,
        compute_duplicate_name, expand_folder_input, unix_secs_to_local_datetime,
    };
    use finder_render::{
        FileIconVariant, FinderRenderContext, FinderRenderer, IconLruCache, frame_image_thumbnail,
        frame_pdf_thumbnail,
    };
    use finder_ui::{
        ChromeHitTarget, ContextMenuKind, DirtyRegion, FinderController, FinderEffect, KeyCode,
        Modifiers, MouseButton, UiInput, controller::CursorShape, visible_index_range,
    };
    use platform_windows::finder_fs::KeepsPictureReader;
    use platform_windows::{
        FinderIpcServer, FinderMenuAction, FinderMenuSpec, FinderShellWindow, FinderWakeHandle,
        FinderWindow, FinderWindowCtx, FinderWindowEvent, FinderWindowHandler, MakoAppWindow,
        SingleInstanceGuard, WallpaperProbe, Win32DirWatcher, Win32FileIconProvider,
        allow_foreground_handoff, chosen_dock_config,
        Win32Filesystem, Win32FontSource, WinCursor, WinModifiers, enable_per_monitor_v2,
        finder_vk, local_utc_offset_secs, primary_monitor_metrics, system_ui_language,
        windows_apps_use_dark_theme,
    };
    use shell_core::i18n::{fill, finder_strings};
    use shell_core::{
        Appearance, DockConfig, GlassProfile, IconBitmap, Language, LanguagePreference, ScreenRect,
        set_active_language,
    };
    use shell_ipc::{
        DesktopMessage, DockMessage, IpcThemeMode, default_desktop_pipe_name, default_pipe_name,
        once_it_listens, send_desktop_message, send_dock_message,
    };
    use shell_ports::{FileIconPort, FilesystemPort, FontSourcePort, FsEntryRaw, KnownFolderKind, PortError};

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
        perf_trace: bool,
        perf_trace_file: Option<PathBuf>,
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

    fn window_title(model: &FinderModel) -> String {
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
        RecursiveSearch {
            tab_id: u64,
            root: PathBuf,
            query: String,
            show_hidden: bool,
            generation: u64,
        },
        CreateFolder {
            parent: PathBuf,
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
        CopyItems {
            sources: Vec<PathBuf>,
            dst_dir: PathBuf,
        },
        MoveItems {
            sources: Vec<PathBuf>,
            dst_dir: PathBuf,
        },
        TrashItems {
            paths: Vec<PathBuf>,
        },
        DeletePermanent {
            paths: Vec<PathBuf>,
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
        fn into_thumb_key(self) -> Option<String> {
            match self {
                Self::ImageThumb { key, .. } | Self::PdfThumb { key, .. } => Some(key),
                _ => None,
            }
        }
    }

    enum WorkerMsg {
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
    /// 2. Viewport image/PDF thumbnails (LIFO so visible photos ALWAYS decode before scrolled-past ones!)
    /// 3. Shell extension/path icons (FIFO)
    struct IconQueueInner {
        quick_look: VecDeque<IconJob>,
        thumbs: Vec<IconJob>,
        icons: VecDeque<IconJob>,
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
                        icons: VecDeque::with_capacity(64),
                    }),
                    Condvar::new(),
                )),
            }
        }

        /// Puts `job` in the queue and returns the keys of the thumbnails that lost their place
        /// to it: nobody makes those now, so they have to be asked for again when they are seen.
        fn push(&self, job: IconJob) -> Vec<String> {
            let mut dropped = Vec::new();
            let (lock, cv) = &*self.inner;
            if let Ok(mut q) = lock.lock() {
                match job {
                    IconJob::QuickLook { .. } | IconJob::QuickLookPdfPage { .. } => {
                        q.quick_look.push_back(job);
                    }
                    IconJob::ImageThumb { .. } | IconJob::PdfThumb { .. } => {
                        // Cap queued thumbnails so fast scrolling through 10k photos never balloons RAM.
                        if q.thumbs.len() >= 512 {
                            dropped.extend(q.thumbs.drain(..256).filter_map(IconJob::into_thumb_key));
                        }
                        q.thumbs.push(job);
                    }
                    IconJob::Extension { .. } | IconJob::Path { .. } => {
                        q.icons.push_back(job);
                    }
                }
                cv.notify_one();
            }
            dropped
        }

        fn clear_stale_thumbs(&self) {
            let (lock, _) = &*self.inner;
            if let Ok(mut q) = lock.lock() {
                q.thumbs.clear();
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
                if let Some(j) = q.icons.pop_front() {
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
        search_gen: Arc<AtomicU64>,
        active_load_gen: Arc<AtomicU64>,
    ) {
        let shared_rx = Arc::new(Mutex::new(rx));
        for worker_idx in 0..FS_WORKER_COUNT {
            let rx_worker = Arc::clone(&shared_rx);
            let tx_worker = tx.clone();
            let search_gen_w = Arc::clone(&search_gen);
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
                            FsJob::RecursiveSearch {
                                tab_id,
                                root,
                                query,
                                show_hidden,
                                generation,
                            } => {
                                let q_lower = query.to_ascii_lowercase();
                                let mut matches = Vec::new();
                                let mut stack = vec![(root.clone(), 0usize)];
                                const MAX_RESULTS: usize = 500;
                                const MAX_DEPTH: usize = 6;

                                while let Some((dir, depth)) = stack.pop() {
                                    if search_gen_w.load(Ordering::Relaxed) != generation {
                                        break;
                                    }
                                    if matches.len() >= MAX_RESULTS {
                                        break;
                                    }
                                    let Ok(items) = fs.list_dir(&dir, show_hidden) else {
                                        continue;
                                    };
                                    for item in items {
                                        if item.name.to_ascii_lowercase().contains(&q_lower) {
                                            matches.push(item.clone());
                                            if matches.len() >= MAX_RESULTS {
                                                break;
                                            }
                                        }
                                        if item.is_dir && !item.is_symlink && depth < MAX_DEPTH {
                                            stack.push((item.path, depth + 1));
                                        }
                                    }
                                }
                                if search_gen_w.load(Ordering::Relaxed) == generation {
                                    let _ = tx_worker.send(WorkerMsg::LocationLoaded {
                                        tab_id,
                                        generation: 0,
                                        location: FinderLocation::Search { root, query },
                                        entries: matches,
                                        drives: None,
                                        free_bytes: None,
                                        error: None,
                                    });
                                    wake.wake();
                                }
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
                                    UndoAction::Duplicate { pairs } => {
                                        let created: Vec<PathBuf> =
                                            pairs.iter().map(|(_, dst)| dst.clone()).collect();
                                        if let Err(e) = fs.trash_items(&created) {
                                            err = Some(e.to_string());
                                        }
                                    }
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
                                    UndoAction::Duplicate { pairs } => {
                                        for (src, dst) in pairs {
                                            if let Err(e) = duplicate_single_path(src, dst) {
                                                err = Some(e.to_string());
                                                break;
                                            }
                                        }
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
                            FsJob::CopyItems { sources, dst_dir } => {
                                let error_notice = fs
                                    .copy_items(&sources, &dst_dir)
                                    .err()
                                    .map(|e| fill(finder_strings().copy_failed, &[&e]));
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs: Vec::new(),
                                    created_folder: None,
                                    undo_record: None,
                                    redo_record: None,
                                    undo_after_redo: None,
                                    status_notice: None,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::MoveItems { sources, dst_dir } => {
                                let planned_pairs: Vec<(PathBuf, PathBuf)> = sources
                                    .iter()
                                    .filter_map(|s| {
                                        let name = s.file_name()?;
                                        Some((s.clone(), dst_dir.join(name)))
                                    })
                                    .collect();
                                let res = fs.move_items(&sources, &dst_dir);
                                let (renamed_pairs, undo_record, error_notice) = match res {
                                    Ok(()) => (
                                        planned_pairs.clone(),
                                        (!planned_pairs.is_empty())
                                            .then_some(UndoAction::Move { pairs: planned_pairs }),
                                        None,
                                    ),
                                    Err(e) => (
                                        Vec::new(),
                                        None,
                                        Some(fill(finder_strings().move_failed, &[&e])),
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
                            FsJob::TrashItems { paths } => {
                                let error_notice = fs
                                    .trash_items(&paths)
                                    .err()
                                    .map(|e| fill(finder_strings().trash_failed, &[&e]));
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs: Vec::new(),
                                    created_folder: None,
                                    undo_record: None,
                                    redo_record: None,
                                    undo_after_redo: None,
                                    status_notice: None,
                                    error_notice,
                                });
                                wake.wake();
                            }
                            FsJob::DeletePermanent { paths } => {
                                let error_notice = fs
                                    .delete_permanent(&paths)
                                    .err()
                                    .map(|e| fill(finder_strings().delete_failed, &[&e]));
                                let _ = tx_worker.send(WorkerMsg::MutationDone {
                                    renamed_pairs: Vec::new(),
                                    created_folder: None,
                                    undo_record: None,
                                    redo_record: None,
                                    undo_after_redo: None,
                                    status_notice: None,
                                    error_notice,
                                });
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
        search_gen: Arc<AtomicU64>,
        active_load_gen: Arc<AtomicU64>,
        active_thumb_gen: Arc<AtomicU64>,
        path_comp_gen: u64,
        home_dir: PathBuf,
        /// Monotonic per-tab navigation generation so abandoned/stale async loads are ignored.
        tab_load_gen: HashMap<u64, u64>,
        next_load_gen: u64,
        watcher: Option<Win32DirWatcher>,
        watched_dir: Option<PathBuf>,
        shell_window: Option<FinderShellWindow>,
        known_folders: Vec<(KnownFolderKind, String, PathBuf)>,
        os_icons: IconLruCache,
        requested_icons: HashSet<String>,
        last_icon_viewport: Option<(u64, u8, usize, usize)>,
        pending_select_and_rename: Option<PathBuf>,
        pending_reveal_path: Option<PathBuf>,
        pending_menu_targets: Vec<PathBuf>,
        frame_buf: Vec<u32>,
        width: usize,
        height: usize,
        last_tick: Instant,
        animating: bool,
        system_reduce_motion: bool,
        wallpaper: WallpaperProbe,
    }

    impl FinderApp {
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
            if !window.is_maximized() {
                self.controller.model.config.window_rect = Some(window.window_rect());
            }
            let _ = self.controller.model.config.save(&self.config_path);
        }

        fn save_tags(&self) {
            if self.controller.model.tag_store.save(&self.tags_path).is_ok() {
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
                tab.location
                    .as_dir_path()
                    .filter(|p| !self.controller.model.is_network_path(p))
                    .map(PathBuf::from)
            };
            if desired == self.watched_dir {
                return;
            }
            self.watcher = None;
            self.watched_dir = desired.clone();
            if let Some(dir) = desired {
                let tx = self.worker_tx_clone.clone();
                let wake = self.wake;
                self.watcher = Win32DirWatcher::start(dir, move |changed_dir| {
                    let _ = tx.send(WorkerMsg::DirectoryChanged(changed_dir));
                    wake.wake();
                });
            }
        }

        fn flush_layout_perf(&mut self) {
            if perf::is_enabled() {
                for us in self.controller.drain_layout_samples_us() {
                    perf::record_us("layout_compute", us);
                }
            }
        }

        fn enqueue_icon_for_entry(
            entry: &FileEntry,
            icon_size: u32,
            is_network: bool,
            active_thumb_gen: u64,
            os_icons: &mut IconLruCache,
            requested_icons: &mut HashSet<String>,
            icon_queue: &IconJobQueue,
        ) {
            if entry.is_dir {
                return;
            }
            // Lightweight async thumbnail previews for local images (<= 25 MB) and PDFs (<= 40 MB).
            if let Some(thumb_key) = entry.thumbnail_cache_key() {
                const MAX_IMAGE_THUMB_BYTES: u64 = 25 * 1024 * 1024;
                const MAX_PDF_THUMB_BYTES: u64 = 40 * 1024 * 1024;
                if !is_network && !os_icons.contains_and_touch(&thumb_key) {
                    // 128x128 stays crisp across List, Columns, zoomed Icon & Inspector views
                    // without ever decoding the same file twice on view/zoom changes.
                    const THUMB_SIZE: u32 = 128;
                    if FileKind::is_previewable_image(&entry.extension)
                        && entry.size_bytes <= MAX_IMAGE_THUMB_BYTES
                        && requested_icons.insert(thumb_key.clone())
                    {
                        let dropped = icon_queue.push(IconJob::ImageThumb {
                            key: thumb_key,
                            path: entry.path.clone(),
                            size: THUMB_SIZE,
                            generation: active_thumb_gen,
                        });
                        for key in dropped {
                            requested_icons.remove(&key);
                        }
                    } else if FileKind::is_previewable_pdf(&entry.extension)
                        && entry.size_bytes <= MAX_PDF_THUMB_BYTES
                        && requested_icons.insert(thumb_key.clone())
                    {
                        let dropped = icon_queue.push(IconJob::PdfThumb {
                            key: thumb_key,
                            path: entry.path.clone(),
                            size: THUMB_SIZE,
                            generation: active_thumb_gen,
                        });
                        for key in dropped {
                            requested_icons.remove(&key);
                        }
                    }
                }
                return;
            }
            if FileIconVariant::from_kind_and_ext(entry.kind, &entry.extension).is_macos_styled() {
                return;
            }
            let key = entry.icon_cache_key();
            if os_icons.contains_and_touch(&key) || !requested_icons.insert(key.clone()) {
                return;
            }
            if matches!(entry.extension.as_str(), "exe" | "ico" | "lnk") {
                icon_queue.push(IconJob::Path {
                    key,
                    path: entry.path.clone(),
                    size: icon_size,
                });
            } else {
                icon_queue.push(IconJob::Extension {
                    key,
                    ext: entry.extension.clone(),
                    size: icon_size,
                });
            }
        }

        fn queue_visible_icons(&mut self, force: bool) {
            let view_mode = self.controller.model.config.view_mode;
            let tab_id = self.controller.model.active_tab().id;
            let total = self.controller.model.active_tab().visible_len();
            let mode_tag = match view_mode {
                finder_core::ViewMode::Icons => 0u8,
                finder_core::ViewMode::List => 1u8,
                finder_core::ViewMode::Columns => 2u8,
            };
            let icon_size = if view_mode == finder_core::ViewMode::Icons {
                128
            } else {
                48
            };

            let (start, end) = match view_mode {
                finder_core::ViewMode::List => visible_index_range(
                    total,
                    self.controller.content_scroll.offset(),
                    self.controller.layout.content_viewport.height,
                    self.controller.layout.row_height,
                    8,
                ),
                finder_core::ViewMode::Icons => {
                    let cols = self.controller.layout.icon_grid_cols.max(1);
                    let total_rows = total.div_ceil(cols);
                    let (r0, r1) = visible_index_range(
                        total_rows,
                        self.controller.content_scroll.offset(),
                        self.controller.layout.content_viewport.height,
                        self.controller.layout.icon_cell_height,
                        2,
                    );
                    ((r0 * cols).min(total), (r1 * cols).min(total))
                }
                finder_core::ViewMode::Columns => {
                    let col_count = self.controller.layout.miller_columns.len();
                    (0, col_count)
                }
            };

            let viewport_sig = (tab_id, mode_tag, start, end);
            if !force && self.last_icon_viewport == Some(viewport_sig) {
                return;
            }
            self.last_icon_viewport = Some(viewport_sig);

            let t0 = perf::is_enabled().then(Instant::now);
            let active_gen = self.active_thumb_gen.load(Ordering::Relaxed);
            let model = &self.controller.model;
            let tab = model.active_tab();
            match view_mode {
                finder_core::ViewMode::List | finder_core::ViewMode::Icons => {
                    // Push in reverse order onto the LIFO thumb stack so top-of-viewport items pop FIRST!
                    for vis_idx in (start..end).rev() {
                        if let Some(entry) = tab.visible_entry(vis_idx) {
                            let is_net = model.is_network_path(&entry.path);
                            Self::enqueue_icon_for_entry(
                                entry,
                                icon_size,
                                is_net,
                                active_gen,
                                &mut self.os_icons,
                                &mut self.requested_icons,
                                &self.icon_queue,
                            );
                        }
                    }
                }
                finder_core::ViewMode::Columns => {
                    for col_layout in &self.controller.layout.miller_columns {
                        if let Some(col) = tab.miller_columns.get(col_layout.col_idx) {
                            for row in col_layout.rows.iter().rev() {
                                if let Some(entry) = col.entries.get(row.visible_idx) {
                                    let is_net = model.is_network_path(&entry.path);
                                    Self::enqueue_icon_for_entry(
                                        entry,
                                        icon_size,
                                        is_net,
                                        active_gen,
                                        &mut self.os_icons,
                                        &mut self.requested_icons,
                                        &self.icon_queue,
                                    );
                                }
                            }
                        }
                    }
                }
            }
            if let Some(start_t) = t0 {
                perf::record("queue_icons", start_t.elapsed());
            }
        }

        fn dispatch_effects(&mut self, window: &mut FinderWindowCtx<'_>, effects: Vec<FinderEffect>) {
            for eff in effects {
                match eff {
                    FinderEffect::LoadLocation { tab_id, location } => {
                        let generation = self.next_generation_for_tab(tab_id);
                        let is_network = location
                            .as_dir_path()
                            .is_some_and(|p| self.controller.model.is_network_path(p));
                        if is_network {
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
                    FinderEffect::OpenPath(path) => {
                        let _ = self.fs.open_item(&path);
                    }
                    FinderEffect::CreateFolder { parent } => {
                        let _ = self.fs_tx.send(FsJob::CreateFolder { parent });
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
                            if clip.is_cut {
                                let _ = self.fs_tx.send(FsJob::MoveItems {
                                    sources: clip.paths,
                                    dst_dir,
                                });
                            } else {
                                let _ = self.fs_tx.send(FsJob::CopyItems {
                                    sources: clip.paths,
                                    dst_dir,
                                });
                            }
                        }
                    }
                    FinderEffect::CopyItems { sources, dst_dir } => {
                        let _ = self.fs_tx.send(FsJob::CopyItems { sources, dst_dir });
                    }
                    FinderEffect::MoveItems { sources, dst_dir } => {
                        let _ = self.fs_tx.send(FsJob::MoveItems { sources, dst_dir });
                    }
                    FinderEffect::TrashItems(paths) => {
                        let _ = self.fs_tx.send(FsJob::TrashItems { paths });
                    }
                    FinderEffect::DeletePermanent(paths) => {
                        let _ = self.fs_tx.send(FsJob::DeletePermanent { paths });
                    }
                    FinderEffect::StartRecursiveSearch {
                        tab_id,
                        root,
                        query,
                    } => {
                        let generation = self.search_gen.fetch_add(1, Ordering::Relaxed) + 1;
                        let _ = self.fs_tx.send(FsJob::RecursiveSearch {
                            tab_id,
                            root,
                            query,
                            show_hidden: self.controller.model.config.show_hidden,
                            generation,
                        });
                    }
                    FinderEffect::LoadQuickLook(entry) => {
                        let max_w = (self.width as u32 * 70 / 100).clamp(240, 1280);
                        let max_h = (self.height as u32 * 70 / 100).clamp(200, 960);
                        self.icon_queue.push(IconJob::QuickLook {
                            entry,
                            max_w,
                            max_h,
                        });
                    }
                    FinderEffect::LoadQuickLookPdfPage { path, page_index } => {
                        let max_w = (self.width as u32 * 70 / 100).clamp(240, 1280);
                        let max_h = (self.height as u32 * 70 / 100).clamp(200, 960);
                        self.icon_queue.push(IconJob::QuickLookPdfPage {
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
                    FinderEffect::ShowProperties(path) => {
                        let _ = self.fs.show_properties(&path);
                    }
                    FinderEffect::StartExternalDrag { paths, copy_mode } => {
                        self.render_if_dirty(window);
                        window.queue_external_drag(paths, copy_mode);
                    }
                    FinderEffect::MinimizeWindow => window.minimize(),
                    FinderEffect::ToggleMaximizeWindow => window.toggle_maximize(),
                    FinderEffect::CloseWindow => {
                        self.save_config(window);
                        window.request_close();
                    }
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
            let can_paste = self.controller.current_writable_dir().is_some()
                && self.fs.clipboard_get_files().ok().flatten().is_some();
            let can_create = self.controller.current_writable_dir().is_some();
            let (
                is_item_menu,
                is_single_item,
                is_single_dir,
                is_toolbar_tags_only,
                is_toolbar_more_only,
                is_path_bar_menu,
                is_sidebar_favorite_menu,
                active_tags,
                target_paths,
            ) = match &kind {
                ContextMenuKind::Item {
                    paths,
                    is_single_dir,
                    active_tags,
                } => (
                    true,
                    paths.len() == 1,
                    *is_single_dir,
                    false,
                    false,
                    false,
                    false,
                    active_tags.clone(),
                    paths.clone(),
                ),
                ContextMenuKind::Background { .. } => (
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    false,
                    Vec::new(),
                    Vec::new(),
                ),
                ContextMenuKind::ToolbarTags { paths, active_tags } => (
                    false,
                    paths.len() == 1,
                    false,
                    true,
                    false,
                    false,
                    false,
                    active_tags.clone(),
                    paths.clone(),
                ),
                ContextMenuKind::ToolbarMore => (
                    false,
                    false,
                    false,
                    false,
                    true,
                    false,
                    false,
                    Vec::new(),
                    Vec::new(),
                ),
                ContextMenuKind::PathBarSegment { dir } => (
                    false,
                    true,
                    true,
                    false,
                    false,
                    true,
                    false,
                    Vec::new(),
                    vec![dir.clone()],
                ),
                ContextMenuKind::SidebarFavorite { path } => (
                    false,
                    true,
                    true,
                    false,
                    false,
                    false,
                    true,
                    Vec::new(),
                    vec![path.clone()],
                ),
            };
            let is_pinned_favorite = target_paths
                .first()
                .is_some_and(|p| self.controller.model.is_pinned_favorite(p));
            let mut mask = 0u8;
            for (i, &c) in TagColor::ALL.iter().enumerate() {
                if active_tags.contains(&c) {
                    mask |= 1 << i;
                }
            }

            let spec = FinderMenuSpec {
                is_item_menu,
                is_single_item,
                is_single_dir,
                is_pinned_favorite,
                selected_count: target_paths.len(),
                is_toolbar_tags_only,
                is_toolbar_more_only,
                is_path_bar_menu,
                is_sidebar_favorite_menu,
                can_paste,
                can_create_folder: can_create,
                show_hidden: self.controller.model.config.show_hidden,
                show_path_bar: self.controller.model.config.show_path_bar,
                show_preview_pane: self.controller.model.config.show_preview_pane,
                folders_first: self.controller.model.config.folders_first,
                undo_label: self
                    .controller
                    .model
                    .undo_stack
                    .peek_undo_label()
                    .map(str::to_string),
                redo_label: self
                    .controller
                    .model
                    .undo_stack
                    .peek_redo_label()
                    .map(str::to_string),
                glass_dark_mode: self.glass_dark_mode,
                glass_appearance: if self.glass_follows_dock {
                    self.config_path.parent().and_then(load_global_dock_glass)
                } else {
                    None
                },
                active_tags_mask: mask,
                sort_column: self.controller.model.active_sort().0,
            };

            if window.queue_context_menu(wx, wy, spec) {
                self.pending_menu_targets = target_paths;
            }
        }

        fn handle_context_menu_action(&mut self, window: &mut FinderWindowCtx<'_>, action: FinderMenuAction) {
            let target_paths = std::mem::take(&mut self.pending_menu_targets);
            let mut effects = Vec::new();
            match action {
                FinderMenuAction::Open => {
                    if let Some(p) = target_paths.first()
                        && p.is_dir()
                    {
                        self.controller
                            .navigate_to(FinderLocation::Directory(p.clone()), &mut effects);
                    } else if let Some(entry) = self
                        .controller
                        .model
                        .active_tab()
                        .active_entry_for_view(self.controller.model.config.view_mode)
                        .cloned()
                    {
                        if entry.is_dir {
                            self.controller
                                .navigate_to(FinderLocation::Directory(entry.path), &mut effects);
                        } else {
                            effects.push(FinderEffect::OpenPath(entry.path));
                        }
                    }
                }
                FinderMenuAction::OpenInNewTab => {
                    if let Some(p) = target_paths.first()
                        && p.is_dir()
                    {
                        let loc = FinderLocation::Directory(p.clone());
                        let idx = self.controller.model.open_new_tab(loc.clone());
                        let tab_id = self.controller.model.tabs[idx].id;
                        effects.push(FinderEffect::LoadLocation {
                            tab_id,
                            location: loc,
                        });
                        self.controller.recompute_layout();
                        self.controller.mark_dirty(DirtyRegion::FULL);
                    }
                }
                FinderMenuAction::CopyPath => {
                    if !target_paths.is_empty() {
                        let text = target_paths
                            .iter()
                            .map(|p| p.to_string_lossy().into_owned())
                            .collect::<Vec<_>>()
                            .join("\r\n");
                        effects.push(FinderEffect::CopyTextToClipboard {
                            text,
                            notice: finder_strings().path_copied.to_string(),
                        });
                    } else {
                        self.controller.copy_selected_paths_as_text(&mut effects);
                    }
                }
                FinderMenuAction::TogglePathBar => {
                    self.controller.toggle_path_bar(&mut effects);
                }
                FinderMenuAction::TogglePreviewPane => {
                    self.controller.toggle_preview_pane(&mut effects);
                }
                FinderMenuAction::AddToSidebar => {
                    if let Some(p) = target_paths.first()
                        && p.is_dir()
                        && self.controller.model.pin_favorite(p.clone())
                    {
                        let drives = std::mem::take(&mut self.controller.model.drives);
                        self.controller
                            .model
                            .rebuild_sidebar(&self.known_folders, drives);
                        self.controller.model.active_tab_mut().status_notice =
                            Some(finder_strings().pinned_to_sidebar.to_string());
                        self.controller.recompute_layout();
                        self.controller
                            .mark_dirty(DirtyRegion::SIDEBAR.union(DirtyRegion::STATUS));
                        effects.push(FinderEffect::SaveConfig);
                    }
                }
                FinderMenuAction::RemoveFromSidebar => {
                    if let Some(p) = target_paths.first()
                        && self.controller.model.unpin_favorite(p)
                    {
                        let drives = std::mem::take(&mut self.controller.model.drives);
                        self.controller
                            .model
                            .rebuild_sidebar(&self.known_folders, drives);
                        self.controller.model.active_tab_mut().status_notice =
                            Some(finder_strings().removed_from_sidebar.to_string());
                        self.controller.recompute_layout();
                        self.controller
                            .mark_dirty(DirtyRegion::SIDEBAR.union(DirtyRegion::STATUS));
                        effects.push(FinderEffect::SaveConfig);
                    }
                }
                FinderMenuAction::GoToFolder => {
                    self.controller.open_go_to_folder(&mut effects);
                }
                FinderMenuAction::QuickLook => {
                    if let Some(entry) = self
                        .controller
                        .model
                        .active_tab()
                        .active_entry_for_view(self.controller.model.config.view_mode)
                        .cloned()
                    {
                        self.controller.open_quick_look_for(entry, &mut effects);
                    }
                }
                FinderMenuAction::NewFolder => {
                    if let Some(parent) = self.controller.current_writable_dir() {
                        effects.push(FinderEffect::CreateFolder { parent });
                    }
                }
                FinderMenuAction::Cut => {
                    if !target_paths.is_empty() {
                        effects.push(FinderEffect::CutToClipboard(target_paths));
                    }
                }
                FinderMenuAction::Copy => {
                    if !target_paths.is_empty() {
                        effects.push(FinderEffect::CopyToClipboard(target_paths));
                    }
                }
                FinderMenuAction::Duplicate => {
                    if !target_paths.is_empty() {
                        effects.push(FinderEffect::DuplicateItems {
                            sources: target_paths,
                        });
                    }
                }
                FinderMenuAction::Paste => {
                    if let Some(dst_dir) = self.controller.current_writable_dir() {
                        effects.push(FinderEffect::PasteFromClipboard { dst_dir });
                    }
                }
                FinderMenuAction::Rename => {
                    self.controller.start_inline_rename();
                }
                FinderMenuAction::BatchRename => {
                    self.controller.start_batch_rename();
                }
                FinderMenuAction::Undo => {
                    self.controller.request_undo(&mut effects);
                }
                FinderMenuAction::Redo => {
                    self.controller.request_redo(&mut effects);
                }
                FinderMenuAction::Trash => {
                    if !target_paths.is_empty() {
                        effects.push(FinderEffect::TrashItems(target_paths));
                    }
                }
                FinderMenuAction::DeletePermanent => {
                    if !target_paths.is_empty() {
                        effects.push(FinderEffect::DeletePermanent(target_paths));
                    }
                }
                FinderMenuAction::OpenInTerminal => {
                    let dir = target_paths
                        .first()
                        .and_then(|p| if p.is_dir() { Some(p.clone()) } else { p.parent().map(Path::to_path_buf) })
                        .or_else(|| self.controller.current_writable_dir());
                    if let Some(d) = dir {
                        effects.push(FinderEffect::OpenInTerminal(d));
                    }
                }
                FinderMenuAction::RevealInExplorer => {
                    let target = target_paths
                        .first()
                        .cloned()
                        .or_else(|| self.controller.current_writable_dir());
                    if let Some(p) = target {
                        effects.push(FinderEffect::RevealInExplorer(p));
                    }
                }
                FinderMenuAction::Properties => {
                    if let Some(p) = target_paths.first() {
                        effects.push(FinderEffect::ShowProperties(p.clone()));
                    }
                }
                FinderMenuAction::ToggleHidden => {
                    self.controller.model.config.show_hidden = !self.controller.model.config.show_hidden;
                    effects.push(FinderEffect::SaveConfig);
                    self.controller.reload_active_tab(&mut effects);
                }
                FinderMenuAction::ToggleFoldersFirst => {
                    self.controller.model.config.folders_first = !self.controller.model.config.folders_first;
                    let (sc, so) = self.controller.model.active_sort();
                    let ff = self.controller.model.config.folders_first;
                    self.controller.model.active_tab_mut().resort(sc, so, ff);
                    self.controller.recompute_layout();
                    self.controller.mark_dirty(DirtyRegion::CONTENT);
                    effects.push(FinderEffect::SaveConfig);
                }
                FinderMenuAction::SortBy(col) => {
                    self.controller.select_sort_column(col, &mut effects);
                }
                FinderMenuAction::NewTab => {
                    let loc = self.controller.model.active_tab().location.clone();
                    let idx = self.controller.model.open_new_tab(loc.clone());
                    let tab_id = self.controller.model.tabs[idx].id;
                    effects.push(FinderEffect::LoadLocation { tab_id, location: loc });
                    self.controller.recompute_layout();
                    self.controller.mark_dirty(DirtyRegion::FULL);
                }
                FinderMenuAction::ToggleTag(idx) => {
                    if let Some(&color) = TagColor::ALL.get(idx as usize) {
                        for p in &target_paths {
                            self.controller.model.tag_store.toggle_tag(p, color);
                        }
                        self.controller.model.refresh_entry_tags();
                        self.controller.mark_dirty(DirtyRegion::CONTENT);
                        effects.push(FinderEffect::SaveTags);
                    }
                }
            }
            self.dispatch_effects(window, effects);
            self.render_if_dirty(window);
        }

        fn drain_worker_messages(&mut self, window: &mut FinderWindowCtx<'_>) -> bool {
            let mut reload_effects = Vec::new();
            let mut streamed_tab_needs_sort: Option<(u64, bool)> = None;
            let mut has_urgent_update = false;
            while let Ok(msg) = self.worker_rx.try_recv() {
                match msg {
                    WorkerMsg::DrivesLoaded(drives) => {
                        has_urgent_update = true;
                        self.controller
                            .model
                            .rebuild_sidebar(&self.known_folders, drives);
                        self.controller.model.relabel_drives();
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
                            drvs.iter().map(FileEntry::from_drive).collect()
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
                    WorkerMsg::IconReady { key, bitmap } => {
                        if let Some(evicted) = self.os_icons.insert(key, bitmap) {
                            self.requested_icons.remove(&evicted);
                        }
                        self.controller.mark_dirty(DirtyRegion::CONTENT);
                    }
                    WorkerMsg::QuickLookReady { path, content } => {
                        has_urgent_update = true;
                        if matches!(content, QuickLookContent::Text { .. })
                            && !self.renderer.text.has_mono()
                        {
                            let mono = Win32FontSource.load_mono_font();
                            self.renderer.text.set_mono_font(&mono);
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
                        if self.controller.model.active_tab().location.as_dir_path()
                            == Some(changed_dir.as_path())
                        {
                            self.controller.reload_active_tab(&mut reload_effects);
                        }
                    }
                }
            }
            if let Some((tab_id, is_first)) = streamed_tab_needs_sort {
                // Sort and paint immediately on the first chunk for instant time-to-first-frame;
                // defer full re-sorts of subsequent chunks until `LocationComplete` (or every 2048
                // items) so huge directories never pay O(N^2) sorts on the UI thread.
                let (sc, so) = self.controller.model.sort_for_tab(tab_id);
                let ff = self.controller.model.config.folders_first;
                let should_sort_now = is_first
                    || self
                        .controller
                        .model
                        .tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .is_some_and(|t| t.entries.len().saturating_sub(t.visible_indices.len()) >= 2048);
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
                        if path.exists() {
                            self.pending_reveal_path = None;
                            self.controller
                                .navigate_to(FinderLocation::Directory(path), &mut ipc_effects);
                            self.sync_shell_window();
                        }
                        window.focus_and_restore();
                    }
                    DockMessage::RevealPath { path } => {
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
                                        self.controller.reload_active_tab(&mut ipc_effects);
                                    }
                                } else {
                                    self.controller.navigate_to(
                                        FinderLocation::Directory(parent_dir),
                                        &mut ipc_effects,
                                    );
                                    self.sync_shell_window();
                                }
                            }
                        } else if path.exists() {
                            self.pending_reveal_path = None;
                            self.controller
                                .navigate_to(FinderLocation::Directory(path), &mut ipc_effects);
                            self.sync_shell_window();
                        }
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

        fn render_if_dirty(&mut self, window: &mut MakoAppWindow) {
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
            };
            let t_render = perf::is_enabled().then(Instant::now);
            let rects = self
                .renderer
                .render(&ctx, dirty, self.width, self.height, &mut self.frame_buf);
            if let Some(start) = t_render {
                perf::record("render", start.elapsed());
            }
            let t_blt = perf::is_enabled().then(Instant::now);
            let _ = window.present_rects(self.width as u32, self.height as u32, &self.frame_buf, &rects);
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

        fn on_event(&mut self, window: &mut FinderWindowCtx<'_>, event: FinderWindowEvent) {
            match event {
                FinderWindowEvent::WorkerWake => {
                    let t_wake = perf::is_enabled().then(Instant::now);
                    self.coalesced_wake.clear_pending();
                    if self.wallpaper_dirty.swap(false, Ordering::AcqRel) {
                        self.sample_wallpaper(window);
                    }
                    let urgent = self.drain_worker_messages(window);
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
                    let now = Instant::now();
                    let dt = (now - self.last_tick).as_secs_f32().clamp(0.004, 0.05);
                    self.last_tick = now;
                    let still = self.controller.step_animations(dt);
                    self.queue_visible_icons(false);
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
                    self.save_config(window);
                    window.request_close();
                }
                FinderWindowEvent::ExternalDrop(paths) => {
                    if let Some(dst_dir) = self.controller.current_writable_dir() {
                        let _ = self.fs_tx.send(FsJob::CopyItems {
                            sources: paths,
                            dst_dir,
                        });
                    }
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
                    self.queue_visible_icons(false);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::FocusChanged(focused) => {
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
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::MouseLeave => {
                    let effects = self.controller.handle_input(UiInput::PointerLeave);
                    self.dispatch_effects(window, effects);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::CaptureLost => {
                    let effects = self.controller.handle_input(UiInput::CaptureLost);
                    self.dispatch_effects(window, effects);
                    self.ensure_animation_timer(window);
                    self.render_if_dirty(window);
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
                    // Advance one immediate 120 Hz step so scroll begins moving on the very same
                    // frame with zero latency, then keep the VSync pacer running until settled.
                    let _ = self.controller.step_animations(1.0 / 120.0);
                    self.ensure_animation_timer(window);
                    self.queue_visible_icons(false);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::KeyDown { vk, mods } => {
                    if let Some(key) = map_vk(vk) {
                        let effects = self.controller.handle_input(UiInput::KeyDown {
                            key,
                            mods: to_mods(mods),
                        });
                        self.dispatch_effects(window, effects);
                        self.ensure_animation_timer(window);
                        self.queue_visible_icons(false);
                        self.render_if_dirty(window);
                    }
                }
                FinderWindowEvent::Char(ch) => {
                    let effects = self.controller.handle_input(UiInput::CharInput(ch));
                    self.dispatch_effects(window, effects);
                    self.render_if_dirty(window);
                }
                FinderWindowEvent::ContextMenuSelected(action) => {
                    self.handle_context_menu_action(window, action);
                }
                FinderWindowEvent::ContextMenuDismissed => {
                    self.pending_menu_targets.clear();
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
            _ => None,
        }
    }

    pub fn run() -> anyhow::Result<()> {
        let cli = CliArgs::parse();
        if let Some(LaunchTarget::FallbackExplorer(ref args)) = cli.target {
            launch_windows_explorer_fallback(args);
            return Ok(());
        }

        let fallback_home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\"));
        let (target_dir, initial_reveal) = match cli.target {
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
            Some(LaunchTarget::OpenDir(path)) if path.exists() => (Some(path), None),
            _ => (None, None),
        };

        // Acquire the single-instance lock BEFORE reading configs or enumerating known folders so
        // secondary invocations ("Show in folder", Win+E) hand off to the running Finder in <2ms.
        let _instance_guard = match SingleInstanceGuard::acquire_named("Local\\MakoFinder_SingleInstance_v1") {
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

        let initial_location = FinderLocation::Directory(start_dir.clone());

        let monitor = primary_monitor_metrics();
        let default_w = 1140;
        let default_h = 700;
        let win_rect = config.window_rect.filter(|r| r.width >= 680 && r.height >= 420).unwrap_or_else(|| {
            ScreenRect::new(
                monitor.work_area.x + (monitor.work_area.width - default_w) / 2,
                monitor.work_area.y + (monitor.work_area.height - default_h) / 2,
                default_w,
                default_h,
            )
        });

        let mut model = FinderModel::new(
            config,
            tag_store,
            initial_location.clone(),
            local_utc_offset_secs(),
        );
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
        let shell_window = window.register_shell_window(Some(&start_dir), ipc_tx.clone());
        let _ipc_server = FinderIpcServer::start(ipc_tx, wake);
        let (fs_tx, fs_rx) = mpsc::channel();
        let icon_queue = IconJobQueue::new();
        let search_gen = Arc::new(AtomicU64::new(0));
        let active_load_gen = Arc::new(AtomicU64::new(1));
        let active_thumb_gen = Arc::new(AtomicU64::new(1));

        spawn_fs_worker_pool(
            fs_rx,
            worker_tx.clone(),
            wake,
            Arc::clone(&search_gen),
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
            search_gen,
            active_load_gen,
            active_thumb_gen,
            path_comp_gen: 0,
            home_dir,
            tab_load_gen,
            next_load_gen: 1,
            watcher: None,
            watched_dir: None,
            shell_window,
            known_folders,
            os_icons: IconLruCache::new(384),
            requested_icons: HashSet::with_capacity(128),
            last_icon_viewport: None,
            pending_select_and_rename: None,
            pending_reveal_path: initial_reveal,
            pending_menu_targets: Vec::new(),
            frame_buf: vec![0u32; (cw as usize) * (ch as usize)],
            width: cw as usize,
            height: ch as usize,
            last_tick: Instant::now(),
            animating: false,
            system_reduce_motion,
            wallpaper: WallpaperProbe::default(),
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
            let unc = CliArgs::parse_from([r"\\nas\media"]);
            assert_eq!(
                unc.target,
                Some(LaunchTarget::OpenDir(PathBuf::from(r"\\nas\media")))
            );
        }

        #[test]
        fn a_thumbnail_that_lost_its_place_can_be_asked_for_again() {
            let queue = IconJobQueue::new();
            let thumb = |index: usize| IconJob::ImageThumb {
                key: format!("thumb:{index}"),
                path: PathBuf::new(),
                size: 128,
                generation: 1,
            };
            for index in 0..512 {
                assert!(queue.push(thumb(index)).is_empty());
            }
            let dropped = queue.push(thumb(512));
            assert_eq!(dropped.len(), 256);
            assert_eq!(dropped[0], "thumb:0");
            // The last one asked for is what is on the screen now, so it is made first.
            let next = queue.pop_blocking().and_then(IconJob::into_thumb_key);
            assert_eq!(next.as_deref(), Some("thumb:512"));
        }
    }
}

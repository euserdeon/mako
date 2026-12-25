//! Native borderless Win32 window for Mako Finder, built on top of `MakoAppWindow`.
//!
//! Reuses all standardized window framing, DWM rounded corners, `WM_NCHITTEST` chrome routing,
//! DirectComposition Tidal Glass `HostBackdrop`, dirty-rect GDI fallback, and 120 Hz VSync pacing
//! from `MakoAppWindow`, adding only Finder-specific Liquid Glass context menus and OLE drag-out.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use mako_chrome::{ChromeHitTarget, WindowCapabilities};
use shell_core::i18n::{active_language, fill, finder_strings, ui_strings};
use shell_core::{Appearance, DockTheme, DockThemeMode, ScreenRect};
use shell_ports::PortError;

use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask,
    WinCursor, WinModifiers,
};
use crate::dcomp::DCompContext;
use crate::dock_capture::{CaptureSource, menu_adapter};
use crate::glass_menu::{
    AnchorPlacement, GlassBackdropContext, GlassMenuEntry, GlassMenuIcon, show_glass_menu,
};
use crate::ole_drag::start_ole_file_drag;

pub use crate::app_window::{WM_APP_WINDOW_WAKE as WM_APP_FINDER_WAKE, vk};

/// Thread-safe handle allowing Finder worker threads to wake the Win32 `GetMessageW` loop.
pub type FinderWakeHandle = AppWakeHandle;

/// High-level events dispatched by `FinderWindow`.
#[derive(Debug, Clone)]
pub enum FinderWindowEvent {
    MouseMove { x: f32, y: f32, mods: WinModifiers },
    MouseLeave,
    CaptureLost,
    MouseDown { x: f32, y: f32, button: u8, mods: WinModifiers },
    MouseUp { x: f32, y: f32, button: u8, mods: WinModifiers },
    DoubleClick { x: f32, y: f32, mods: WinModifiers },
    Wheel { x: f32, y: f32, delta_x: f32, delta_y: f32, mods: WinModifiers },
    KeyDown { vk: u16, mods: WinModifiers },
    Char(char),
    Resized { width: u32, height: u32, dpi_scale: f32, maximized: bool },
    FocusChanged(bool),
    SystemThemeChanged(bool),
    SystemMotionChanged(bool),
    WallpaperChanged,
    MoveFinished,
    ExternalDrop(Vec<PathBuf>),
    WorkerWake,
    AnimationTick,
    SmokeTimeout,
    PaintRequested,
    CloseRequested,
    ContextMenuSelected(FinderMenuAction),
    ContextMenuDismissed,
}

impl FinderWindowEvent {
    fn from_app_event(ev: AppWindowEvent) -> Option<Self> {
        Some(match ev {
            AppWindowEvent::MouseMove { x, y, mods } => Self::MouseMove { x, y, mods },
            AppWindowEvent::MouseLeave => Self::MouseLeave,
            AppWindowEvent::CaptureLost => Self::CaptureLost,
            AppWindowEvent::Minimized | AppWindowEvent::KeyUp { .. } => return None,
            AppWindowEvent::MouseDown { x, y, button, mods } => {
                Self::MouseDown { x, y, button, mods }
            }
            AppWindowEvent::MouseUp { x, y, button, mods } => Self::MouseUp { x, y, button, mods },
            AppWindowEvent::DoubleClick { x, y, mods } => Self::DoubleClick { x, y, mods },
            AppWindowEvent::Wheel {
                x,
                y,
                delta_x,
                delta_y,
                mods,
            } => Self::Wheel {
                x,
                y,
                delta_x,
                delta_y,
                mods,
            },
            AppWindowEvent::KeyDown { vk, mods } => Self::KeyDown { vk, mods },
            AppWindowEvent::Char(ch) => Self::Char(ch),
            AppWindowEvent::Resized {
                width,
                height,
                dpi_scale,
                maximized,
            } => Self::Resized {
                width,
                height,
                dpi_scale,
                maximized,
            },
            AppWindowEvent::FocusChanged(focused) => Self::FocusChanged(focused),
            AppWindowEvent::SystemThemeChanged(dark) => Self::SystemThemeChanged(dark),
            AppWindowEvent::SystemMotionChanged(reduced) => Self::SystemMotionChanged(reduced),
            AppWindowEvent::WallpaperChanged => Self::WallpaperChanged,
            AppWindowEvent::MoveFinished => Self::MoveFinished,
            AppWindowEvent::ExternalDrop(paths) => Self::ExternalDrop(paths),
            AppWindowEvent::WorkerWake => Self::WorkerWake,
            AppWindowEvent::AnimationTick => Self::AnimationTick,
            AppWindowEvent::SmokeTimeout => Self::SmokeTimeout,
            AppWindowEvent::PaintRequested => Self::PaintRequested,
            AppWindowEvent::CloseRequested => Self::CloseRequested,
        })
    }
}

/// Menu actions returned by `FinderWindowCtx::queue_context_menu`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderMenuAction {
    Open,
    OpenInNewTab,
    QuickLook,
    NewFolder,
    Cut,
    Copy,
    CopyPath,
    Duplicate,
    Paste,
    Rename,
    BatchRename,
    Undo,
    Redo,
    Trash,
    DeletePermanent,
    OpenInTerminal,
    RevealInExplorer,
    Properties,
    ToggleHidden,
    ToggleFoldersFirst,
    TogglePathBar,
    TogglePreviewPane,
    AddToSidebar,
    RemoveFromSidebar,
    GoToFolder,
    NewTab,
    ToggleTag(u8),
    SortBy(finder_core::SortColumn),
}

/// Configuration for building the Finder Tidal Glass popup menu.
#[derive(Debug, Clone)]
pub struct FinderMenuSpec {
    pub is_item_menu: bool,
    pub is_single_item: bool,
    pub is_single_dir: bool,
    pub is_pinned_favorite: bool,
    pub selected_count: usize,
    pub is_toolbar_tags_only: bool,
    pub is_toolbar_more_only: bool,
    pub is_path_bar_menu: bool,
    pub is_sidebar_favorite_menu: bool,
    pub can_paste: bool,
    pub can_create_folder: bool,
    pub show_hidden: bool,
    pub show_path_bar: bool,
    pub show_preview_pane: bool,
    pub folders_first: bool,
    pub undo_label: Option<String>,
    pub redo_label: Option<String>,
    pub glass_dark_mode: bool,
    /// The Dock's whole glass settings and whether Windows is dark, read as the menu opens, so
    /// Finder's menus wear the same glass as the Dock's; `None` keeps `glass_dark_mode` alone.
    pub glass_appearance: Option<(Appearance, bool)>,
    /// Bitmask for the 7 macOS tag colors (bit 0 = Red .. bit 6 = Gray).
    pub active_tags_mask: u8,
    /// Active sort column for the current folder (used to checkmark "Sort By" submenu).
    pub sort_column: finder_core::SortColumn,
}

/// Callback handler implemented by `finder-bin` to drive `FinderWindow` without `unsafe`.
pub trait FinderWindowHandler {
    fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget;
    fn cursor_shape(&self) -> WinCursor;
    fn on_event(&mut self, window: &mut FinderWindowCtx<'_>, event: FinderWindowEvent);
}

struct PendingFinderMenu {
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    placement: AnchorPlacement,
    dpi_scale: f32,
    spec: FinderMenuSpec,
    dcomp_ctx: Option<Arc<DCompContext>>,
    capture: Option<MenuCapture>,
}

/// What the menus' glass sees what is behind through, started once for the process
/// (`CaptureSource::for_menus`): empty until it is there.
pub(crate) type MenuCapture = Arc<OnceLock<Option<CaptureSource>>>;

/// Starts it on a thread of its own, as that takes longer than a frame.
pub(crate) fn start_menu_capture(ctx: &DCompContext) -> MenuCapture {
    let capture = MenuCapture::default();
    let into = Arc::clone(&capture);
    let started = menu_adapter(ctx).is_some_and(|adapter| {
        std::thread::Builder::new()
            .name("mako-menu-capture".into())
            .spawn(move || {
                crate::glass_menu::prewarm_shader();
                let _ = into.set(CaptureSource::for_menus(adapter));
            })
            .is_ok()
    });
    if !started {
        // There will be none, and nobody is to wait for it.
        let _ = capture.set(None);
    }
    capture
}

/// How long the first menu waits for a capture that was started for it, which takes some 80 ms.
const CAPTURE_STARTS_WITHIN: Duration = Duration::from_millis(250);

/// The capture, once it is there.
pub(crate) fn wait_for_menu_capture(capture: &MenuCapture) -> Option<CaptureSource> {
    let until = Instant::now() + CAPTURE_STARTS_WITHIN;
    while capture.get().is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
    capture.get().cloned().flatten()
}

/// Refreshes the cached desktop wallpaper on an already-started menu capture without starting one.
pub(crate) fn refresh_menu_capture_wallpaper(capture: &MenuCapture) {
    if let Some(Some(source)) = capture.get() {
        source.request_wallpaper_refresh();
    }
}

#[derive(Default)]
struct PendingFinderOps {
    pending_context_menu: Option<PendingFinderMenu>,
    context_menu_open: bool,
    pending_external_drag: Option<(Vec<PathBuf>, bool)>,
    completed_menu_result: Option<Option<FinderMenuAction>>,
    /// Started lazily on first context menu open so apps do not spin up a DWM capture session
    /// or compile menu shaders until a menu is actually opened.
    menu_capture: Option<MenuCapture>,
}

/// Mutable view of `MakoAppWindow` + Finder modal queues passed into `FinderWindowHandler`.
pub struct FinderWindowCtx<'a> {
    app: &'a mut MakoAppWindow,
    ops: &'a RefCell<PendingFinderOps>,
}

impl Deref for FinderWindowCtx<'_> {
    type Target = MakoAppWindow;

    fn deref(&self) -> &Self::Target {
        self.app
    }
}

impl DerefMut for FinderWindowCtx<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.app
    }
}

impl FinderWindowCtx<'_> {
    /// Queues a Win32 OLE drag-out session to run outside `DispatchMessageW`.
    pub fn queue_external_drag(&mut self, paths: Vec<PathBuf>, copy_mode: bool) {
        if !paths.is_empty() {
            self.ops.borrow_mut().pending_external_drag = Some((paths, copy_mode));
        }
    }

    /// Queues the shared Tidal Glass context menu at client coordinates `(local_x, local_y)` to
    /// open cleanly outside `DispatchMessageW` (zero re-entrancy into `app_wnd_proc`).
    pub fn queue_context_menu(
        &mut self,
        local_x: f32,
        local_y: f32,
        spec: FinderMenuSpec,
    ) -> bool {
        if self.ops.borrow().context_menu_open {
            return false;
        }
        let anchor = self.app.client_to_screen(local_x, local_y);
        let monitor_rect = self.app.monitor_rect();
        let (_, _, dpi_scale) = self.app.client_size_and_dpi();
        let dcomp_ctx = self.app.ensure_dcomp_ctx();
        let placement = if spec.is_toolbar_tags_only || spec.is_toolbar_more_only {
            AnchorPlacement::Below
        } else {
            AnchorPlacement::Cursor
        };
        let capture = {
            let mut ops = self.ops.borrow_mut();
            if ops.menu_capture.is_none() {
                ops.menu_capture = dcomp_ctx.as_deref().map(start_menu_capture);
            }
            ops.menu_capture.clone()
        };
        self.ops.borrow_mut().pending_context_menu = Some(PendingFinderMenu {
            anchor,
            monitor_rect,
            placement,
            dpi_scale,
            spec,
            dcomp_ctx,
            capture,
        });
        true
    }
}

/// Finder window wrapping the standardized `MakoAppWindow`.
pub struct FinderWindow {
    app: MakoAppWindow,
    ops: Rc<RefCell<PendingFinderOps>>,
}

impl Deref for FinderWindow {
    type Target = MakoAppWindow;

    fn deref(&self) -> &Self::Target {
        &self.app
    }
}

impl DerefMut for FinderWindow {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.app
    }
}

impl FinderWindow {
    pub fn create(rect: ScreenRect, title: &str, dark_mode: bool) -> Result<Self, PortError> {
        let cfg = AppWindowConfig {
            class_name: "MakoFinderWindow".to_string(),
            title: title.to_string(),
            initial_rect: rect,
            min_size: (680, 420),
            dark_mode,
            enable_glass_backdrop: true,
            golden_gate_frame: true,
            accept_drops: true,
            auto_capture_on_lbutton: true,
            capabilities: WindowCapabilities::STANDARD,
        };
        let app = MakoAppWindow::create(&cfg)?;
        Ok(Self {
            app,
            ops: Rc::new(RefCell::new(PendingFinderOps::default())),
        })
    }

    /// Registers this Finder window in Windows' `IShellWindows` table so
    /// `SHOpenFolderAndSelectItems` ("Show in folder" from browsers/IDEs) finds Finder
    /// immediately and delivers the target file path for selection.
    pub fn register_shell_window(
        &self,
        initial_dir: Option<&std::path::Path>,
        ipc_tx: std::sync::mpsc::Sender<shell_ipc::DockMessage>,
    ) -> Option<crate::finder_shell_window::FinderShellWindow> {
        crate::finder_shell_window::FinderShellWindow::register(
            self.app.hwnd(),
            initial_dir,
            ipc_tx,
            self.app.wake_handle(),
        )
    }

    pub fn run_event_loop<H: FinderWindowHandler>(&mut self, handler: &mut H) {
        let mut bridge = FinderLoopBridge {
            handler,
            ops: Rc::clone(&self.ops),
        };
        self.app.run_event_loop(&mut bridge);
    }
}

struct FinderLoopBridge<'a, H: FinderWindowHandler> {
    handler: &'a mut H,
    ops: Rc<RefCell<PendingFinderOps>>,
}

impl<H: FinderWindowHandler> AppWindowHandler for FinderLoopBridge<'_, H> {
    fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget {
        self.handler.chrome_hit_test(local_x, local_y)
    }

    fn cursor_shape(&self) -> WinCursor {
        self.handler.cursor_shape()
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        if matches!(event, AppWindowEvent::WallpaperChanged)
            && let Some(capture) = self.ops.borrow().menu_capture.as_ref()
        {
            refresh_menu_capture_wallpaper(capture);
        }
        let mut ctx = FinderWindowCtx {
            app: window,
            ops: &self.ops,
        };
        if let Some(finder_ev) = FinderWindowEvent::from_app_event(event) {
            self.handler.on_event(&mut ctx, finder_ev);
        }
    }

    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        // First deliver any finished menu outcome queued by the previous modal continuation.
        let finished_menu = self.ops.borrow_mut().completed_menu_result.take();
        if let Some(outcome) = finished_menu {
            let ev = match outcome {
                Some(action) => FinderWindowEvent::ContextMenuSelected(action),
                None => FinderWindowEvent::ContextMenuDismissed,
            };
            let mut ctx = FinderWindowCtx {
                app: window,
                ops: &self.ops,
            };
            self.handler.on_event(&mut ctx, ev);
        }

        let pending_drag = self.ops.borrow_mut().pending_external_drag.take();
        if let Some((paths, copy_mode)) = pending_drag {
            window.release_pointer();
            return Some(Box::new(move || {
                let _ = start_ole_file_drag(&paths, copy_mode);
                None
            }));
        }

        let pending_menu = self.ops.borrow_mut().pending_context_menu.take();
        if let Some(menu) = pending_menu {
            self.ops.borrow_mut().context_menu_open = true;
            window.release_pointer();
            let ops_done = Rc::clone(&self.ops);
            return Some(Box::new(move || {
                let action = menu.show();
                {
                    let mut guard = ops_done.borrow_mut();
                    guard.context_menu_open = false;
                    guard.completed_menu_result = Some(action);
                }
                // Trigger an immediate continuation pass to dispatch `ContextMenuSelected`/`Dismissed`.
                Some(Box::new(|win, handler| {
                    let _ = handler.take_deferred_modal(win);
                }))
            }));
        }

        None
    }
}

impl PendingFinderMenu {
    fn show(self) -> Option<FinderMenuAction> {
        let Self {
            anchor,
            monitor_rect,
            placement,
            dpi_scale,
            spec,
            dcomp_ctx,
            capture,
        } = self;
        let capture = capture.as_ref().and_then(wait_for_menu_capture);

        const ID_OPEN: u32 = 101;
        const ID_QUICKLOOK: u32 = 102;
        const ID_NEW_FOLDER: u32 = 103;
        const ID_CUT: u32 = 104;
        const ID_COPY: u32 = 105;
        const ID_PASTE: u32 = 106;
        const ID_RENAME: u32 = 107;
        const ID_TRASH: u32 = 108;
        const ID_DELETE_PERM: u32 = 109;
        const ID_TERMINAL: u32 = 110;
        const ID_EXPLORER: u32 = 111;
        const ID_PROPS: u32 = 112;
        const ID_HIDDEN: u32 = 114;
        const ID_FOLDERS_FIRST: u32 = 115;
        const ID_NEW_TAB: u32 = 116;
        const ID_PATH_BAR: u32 = 117;
        const ID_GO_TO_FOLDER: u32 = 118;
        const ID_OPEN_NEW_TAB: u32 = 119;
        const ID_COPY_PATH: u32 = 120;
        const ID_DUPLICATE: u32 = 121;
        const ID_BATCH_RENAME: u32 = 122;
        const ID_UNDO: u32 = 123;
        const ID_REDO: u32 = 124;
        const ID_PREVIEW_PANE: u32 = 125;
        const ID_ADD_SIDEBAR: u32 = 126;
        const ID_REMOVE_SIDEBAR: u32 = 127;
        const ID_SORT_NAME: u32 = 130;
        const ID_SORT_DATE_ADDED: u32 = 131;
        const ID_SORT_DATE_MODIFIED: u32 = 132;
        const ID_SORT_SIZE: u32 = 133;
        const ID_SORT_KIND: u32 = 134;
        const ID_TAG_BASE: u32 = 200;

        let t = finder_strings();
        // In the order of `active_tags_mask`.
        let tag_names = [t.red, t.orange, t.yellow, t.green, t.blue, t.purple, t.gray];
        let build_tag_items = || -> Vec<GlassMenuEntry> {
            tag_names
                .iter()
                .enumerate()
                .map(|(i, &label)| GlassMenuEntry::Item {
                    id: ID_TAG_BASE + i as u32,
                    label: label.to_string(),
                    icon: GlassMenuIcon::Tag,
                    shortcut_text: None,
                    checked: (spec.active_tags_mask & (1 << i)) != 0,
                    destructive: false,
                    enabled: true,
                })
                .collect()
        };

        let item = |id: u32,
                    label: &str,
                    icon: GlassMenuIcon,
                    shortcut: Option<&str>,
                    checked: bool,
                    destructive: bool| GlassMenuEntry::Item {
            id,
            label: label.to_string(),
            icon,
            shortcut_text: shortcut.map(str::to_string),
            checked,
            destructive,
            enabled: true,
        };

        let build_sort_items = || -> Vec<GlassMenuEntry> {
            use finder_core::SortColumn;
            vec![
                item(ID_SORT_NAME, t.name, GlassMenuIcon::None, None, spec.sort_column == SortColumn::Name, false),
                item(ID_SORT_DATE_ADDED, t.date_added, GlassMenuIcon::None, None, spec.sort_column == SortColumn::DateAdded, false),
                item(ID_SORT_DATE_MODIFIED, t.date_modified, GlassMenuIcon::None, None, spec.sort_column == SortColumn::Modified, false),
                item(ID_SORT_SIZE, t.size, GlassMenuIcon::None, None, spec.sort_column == SortColumn::Size, false),
                item(ID_SORT_KIND, t.kind, GlassMenuIcon::None, None, spec.sort_column == SortColumn::Kind, false),
            ]
        };

        let mut entries = Vec::with_capacity(16);
        if spec.is_toolbar_tags_only {
            entries.extend(build_tag_items());
        } else if spec.is_sidebar_favorite_menu {
            entries.push(item(ID_OPEN, t.open, GlassMenuIcon::Open, None, false, false));
            entries.push(item(
                ID_OPEN_NEW_TAB,
                t.open_in_new_tab,
                GlassMenuIcon::NewTab,
                None,
                false,
                false,
            ));
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_REMOVE_SIDEBAR,
                t.remove_from_sidebar,
                GlassMenuIcon::Unpin,
                None,
                false,
                false,
            ));
        } else if spec.is_path_bar_menu {
            entries.push(item(ID_OPEN, t.open, GlassMenuIcon::Open, None, false, false));
            entries.push(item(
                ID_OPEN_NEW_TAB,
                t.open_in_new_tab,
                GlassMenuIcon::NewTab,
                None,
                false,
                false,
            ));
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_COPY_PATH,
                t.copy_path,
                GlassMenuIcon::Copy,
                Some("Ctrl+Alt+C"),
                false,
                false,
            ));
            entries.push(item(
                ID_TERMINAL,
                t.open_in_terminal,
                GlassMenuIcon::Terminal,
                None,
                false,
                false,
            ));
            entries.push(item(
                ID_EXPLORER,
                t.reveal_in_explorer,
                GlassMenuIcon::Reveal,
                None,
                false,
                false,
            ));
        } else if spec.is_toolbar_more_only {
            entries.push(item(ID_NEW_TAB, t.new_tab, GlassMenuIcon::NewTab, Some("Ctrl+T"), false, false));
            entries.push(item(
                ID_GO_TO_FOLDER,
                t.go_to_folder,
                GlassMenuIcon::Open,
                Some("Ctrl+Shift+G"),
                false,
                false,
            ));
            if spec.can_create_folder {
                entries.push(item(
                    ID_NEW_FOLDER,
                    t.new_folder,
                    GlassMenuIcon::NewFolder,
                    Some("Ctrl+Shift+N"),
                    false,
                    false,
                ));
            }
            if spec.undo_label.is_some() || spec.redo_label.is_some() {
                entries.push(GlassMenuEntry::Separator);
                if let Some(ref lbl) = spec.undo_label {
                    entries.push(item(ID_UNDO, lbl, GlassMenuIcon::Undo, Some("Ctrl+Z"), false, false));
                }
                if let Some(ref lbl) = spec.redo_label {
                    entries.push(item(ID_REDO, lbl, GlassMenuIcon::Redo, Some("Ctrl+Y"), false, false));
                }
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(GlassMenuEntry::Submenu {
                label: t.sort_by.to_string(),
                icon: GlassMenuIcon::None,
                items: build_sort_items(),
            });
            entries.push(item(
                ID_PATH_BAR,
                t.show_path_bar,
                GlassMenuIcon::Folder,
                Some("Ctrl+Shift+P"),
                spec.show_path_bar,
                false,
            ));
            entries.push(item(
                ID_PREVIEW_PANE,
                t.show_preview,
                GlassMenuIcon::QuickLook,
                Some("Ctrl+Shift+I"),
                spec.show_preview_pane,
                false,
            ));
            entries.push(item(
                ID_FOLDERS_FIRST,
                t.folders_on_top,
                GlassMenuIcon::Folder,
                None,
                spec.folders_first,
                false,
            ));
            entries.push(item(
                ID_HIDDEN,
                t.show_hidden,
                GlassMenuIcon::QuickLook,
                Some("Ctrl+H"),
                spec.show_hidden,
                false,
            ));
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_TERMINAL,
                t.open_in_terminal,
                GlassMenuIcon::Terminal,
                None,
                false,
                false,
            ));
            entries.push(item(
                ID_EXPLORER,
                t.reveal_in_explorer,
                GlassMenuIcon::Reveal,
                None,
                false,
                false,
            ));
        } else if spec.is_item_menu {
            entries.push(item(ID_OPEN, t.open, GlassMenuIcon::Open, Some("Enter"), false, false));
            if spec.is_single_item {
                entries.push(item(
                    ID_QUICKLOOK,
                    t.quick_look,
                    GlassMenuIcon::QuickLook,
                    Some(ui_strings(active_language()).key_space),
                    false,
                    false,
                ));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(ID_CUT, t.cut, GlassMenuIcon::Cut, Some("Ctrl+X"), false, false));
            entries.push(item(ID_COPY, t.copy, GlassMenuIcon::Copy, Some("Ctrl+C"), false, false));
            entries.push(item(
                ID_COPY_PATH,
                t.copy_path,
                GlassMenuIcon::Copy,
                Some("Ctrl+Alt+C"),
                false,
                false,
            ));
            entries.push(item(
                ID_DUPLICATE,
                t.duplicate,
                GlassMenuIcon::Copy,
                Some("Ctrl+D"),
                false,
                false,
            ));
            if spec.can_paste {
                entries.push(item(ID_PASTE, t.paste, GlassMenuIcon::Paste, Some("Ctrl+V"), false, false));
            }
            if spec.is_single_item {
                entries.push(item(ID_RENAME, t.rename, GlassMenuIcon::Rename, Some("F2"), false, false));
            } else if spec.selected_count >= 2 {
                let lbl = fill(t.batch_rename_menu, &[&spec.selected_count]);
                entries.push(item(
                    ID_BATCH_RENAME,
                    &lbl,
                    GlassMenuIcon::Rename,
                    Some("F2"),
                    false,
                    false,
                ));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(GlassMenuEntry::Submenu {
                label: t.tags.to_string(),
                icon: GlassMenuIcon::Tag,
                items: build_tag_items(),
            });
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_TERMINAL,
                t.open_in_terminal,
                GlassMenuIcon::Terminal,
                None,
                false,
                false,
            ));
            entries.push(item(
                ID_EXPLORER,
                t.reveal_in_explorer,
                GlassMenuIcon::Reveal,
                None,
                false,
                false,
            ));
            if spec.is_single_dir {
                if spec.is_pinned_favorite {
                    entries.push(item(
                        ID_REMOVE_SIDEBAR,
                        t.remove_from_sidebar,
                        GlassMenuIcon::Unpin,
                        None,
                        false,
                        false,
                    ));
                } else {
                    entries.push(item(
                        ID_ADD_SIDEBAR,
                        t.add_to_sidebar,
                        GlassMenuIcon::Folder,
                        None,
                        false,
                        false,
                    ));
                }
            }
            if spec.is_single_item {
                entries.push(item(
                    ID_PROPS,
                    t.get_info,
                    GlassMenuIcon::Info,
                    None,
                    false,
                    false,
                ));
            }
            entries.push(GlassMenuEntry::Separator);
            entries.push(item(
                ID_TRASH,
                t.move_to_trash,
                GlassMenuIcon::Trash,
                Some("Del"),
                false,
                true,
            ));
            entries.push(item(
                ID_DELETE_PERM,
                t.delete_permanently,
                GlassMenuIcon::Delete,
                Some("Shift+Del"),
                false,
                true,
            ));
        } else {
            if spec.can_create_folder {
                entries.push(item(
                    ID_NEW_FOLDER,
                    t.new_folder,
                    GlassMenuIcon::NewFolder,
                    Some("Ctrl+Shift+N"),
                    false,
                    false,
                ));
            }
            if spec.can_paste {
                entries.push(item(ID_PASTE, t.paste, GlassMenuIcon::Paste, Some("Ctrl+V"), false, false));
            }
            if let Some(ref lbl) = spec.undo_label {
                entries.push(item(ID_UNDO, lbl, GlassMenuIcon::Undo, Some("Ctrl+Z"), false, false));
            }
            if let Some(ref lbl) = spec.redo_label {
                entries.push(item(ID_REDO, lbl, GlassMenuIcon::Redo, Some("Ctrl+Y"), false, false));
            }
            if !entries.is_empty() {
                entries.push(GlassMenuEntry::Separator);
            }
            entries.push(item(
                ID_TERMINAL,
                t.open_in_terminal,
                GlassMenuIcon::Terminal,
                None,
                false,
                false,
            ));
            entries.push(item(
                ID_EXPLORER,
                t.reveal_in_explorer,
                GlassMenuIcon::Reveal,
                None,
                false,
                false,
            ));
            entries.push(GlassMenuEntry::Separator);
            entries.push(GlassMenuEntry::Submenu {
                label: t.sort_by.to_string(),
                icon: GlassMenuIcon::None,
                items: build_sort_items(),
            });
            entries.push(item(
                ID_HIDDEN,
                t.show_hidden,
                GlassMenuIcon::QuickLook,
                Some("Ctrl+H"),
                spec.show_hidden,
                false,
            ));
        }

        let theme = match spec.glass_appearance {
            Some((appearance, os_dark)) => DockTheme::from_mode(appearance.glass_mode(os_dark))
                .with_appearance(appearance, os_dark),
            None => DockTheme::from_mode(if spec.glass_dark_mode {
                DockThemeMode::Dark
            } else {
                DockThemeMode::Light
            }),
        };
        let backdrop = GlassBackdropContext {
            dcomp_ctx: dcomp_ctx.as_deref(),
            // The Dock's own glass, as every other menu; the system's blur until that is there.
            capture_source: capture.as_ref(),
            host_backdrop: None,
            liquid_droplet: false,
            dock_material: true,
            hands_back_foreground: false,
            instant_open: false,
        };

        let cmd = show_glass_menu(
            anchor,
            monitor_rect,
            placement,
            &theme,
            dpi_scale,
            &entries,
            backdrop,
        )?;
        match cmd {
            ID_OPEN => Some(FinderMenuAction::Open),
            ID_OPEN_NEW_TAB => Some(FinderMenuAction::OpenInNewTab),
            ID_QUICKLOOK => Some(FinderMenuAction::QuickLook),
            ID_NEW_FOLDER => Some(FinderMenuAction::NewFolder),
            ID_CUT => Some(FinderMenuAction::Cut),
            ID_COPY => Some(FinderMenuAction::Copy),
            ID_COPY_PATH => Some(FinderMenuAction::CopyPath),
            ID_DUPLICATE => Some(FinderMenuAction::Duplicate),
            ID_PASTE => Some(FinderMenuAction::Paste),
            ID_RENAME => Some(FinderMenuAction::Rename),
            ID_BATCH_RENAME => Some(FinderMenuAction::BatchRename),
            ID_UNDO => Some(FinderMenuAction::Undo),
            ID_REDO => Some(FinderMenuAction::Redo),
            ID_TRASH => Some(FinderMenuAction::Trash),
            ID_DELETE_PERM => Some(FinderMenuAction::DeletePermanent),
            ID_TERMINAL => Some(FinderMenuAction::OpenInTerminal),
            ID_EXPLORER => Some(FinderMenuAction::RevealInExplorer),
            ID_PROPS => Some(FinderMenuAction::Properties),
            ID_HIDDEN => Some(FinderMenuAction::ToggleHidden),
            ID_FOLDERS_FIRST => Some(FinderMenuAction::ToggleFoldersFirst),
            ID_PATH_BAR => Some(FinderMenuAction::TogglePathBar),
            ID_PREVIEW_PANE => Some(FinderMenuAction::TogglePreviewPane),
            ID_ADD_SIDEBAR => Some(FinderMenuAction::AddToSidebar),
            ID_REMOVE_SIDEBAR => Some(FinderMenuAction::RemoveFromSidebar),
            ID_GO_TO_FOLDER => Some(FinderMenuAction::GoToFolder),
            ID_NEW_TAB => Some(FinderMenuAction::NewTab),
            ID_SORT_NAME => Some(FinderMenuAction::SortBy(finder_core::SortColumn::Name)),
            ID_SORT_DATE_ADDED => Some(FinderMenuAction::SortBy(finder_core::SortColumn::DateAdded)),
            ID_SORT_DATE_MODIFIED => Some(FinderMenuAction::SortBy(finder_core::SortColumn::Modified)),
            ID_SORT_SIZE => Some(FinderMenuAction::SortBy(finder_core::SortColumn::Size)),
            ID_SORT_KIND => Some(FinderMenuAction::SortBy(finder_core::SortColumn::Kind)),
            id if (ID_TAG_BASE..ID_TAG_BASE + 7).contains(&id) => {
                Some(FinderMenuAction::ToggleTag((id - ID_TAG_BASE) as u8))
            }
            _ => None,
        }
    }
}

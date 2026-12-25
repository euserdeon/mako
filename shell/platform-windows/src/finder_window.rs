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
use finder_ui::FinderCommand;
use shell_core::app_menus::{AppCommand, AppMenu, AppMenuRow};
use shell_core::{Appearance, DockTheme, DockThemeMode, ScreenRect};
use shell_ports::PortError;

use crate::app_menus::Actions;
use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask,
    WinCursor, WinModifiers,
};
use crate::dcomp::DCompContext;
use crate::dock_capture::{CaptureSource, menu_adapter};
use crate::glass_menu::{
    AnchorPlacement, GlassBackdropContext, GlassMenuEntry, show_glass_menu,
};
use crate::glass_panels::{Answer, show_choice_dialog};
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
    /// A disk was put in or taken out.
    DisksChanged,
    MoveFinished,
    ExternalDrop(Vec<PathBuf>),
    FilesOver(Option<(f32, f32)>),
    WorkerWake,
    AnimationTick,
    SmokeTimeout,
    PaintRequested,
    CloseRequested,
    /// The number of the row that was chosen.
    ContextMenuSelected(u32),
    ContextMenuDismissed,
    /// What the user said to a question: whether to go ahead.
    Answered(Answer),
    /// A row of the menu bar's menus was chosen.
    BarCommand(FinderCommand),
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
            AppWindowEvent::DisksChanged => Self::DisksChanged,
            AppWindowEvent::MoveFinished => Self::MoveFinished,
            AppWindowEvent::ExternalDrop(paths) => Self::ExternalDrop(paths),
            AppWindowEvent::FilesOver(at) => Self::FilesOver(at),
            AppWindowEvent::WorkerWake => Self::WorkerWake,
            AppWindowEvent::AnimationTick => Self::AnimationTick,
            AppWindowEvent::SmokeTimeout => Self::SmokeTimeout,
            AppWindowEvent::PaintRequested => Self::PaintRequested,
            AppWindowEvent::CloseRequested => Self::CloseRequested,
        })
    }
}

/// What a menu of the Finder's opens from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderMenuFrom {
    Pointer,
    /// It hangs from a button of the toolbar.
    Toolbar,
    /// It stands on a button at the foot of the window.
    Foot,
}

/// A menu of the Finder's, on the Dock's glass.
#[derive(Debug, Clone)]
pub struct FinderMenuSpec {
    /// Its rows; the number of the one that is chosen comes back.
    pub entries: Vec<GlassMenuEntry>,
    /// Where it opens from the point it is given.
    pub from: FinderMenuFrom,
    pub glass_dark_mode: bool,
    /// The Dock's whole glass settings and whether Windows is dark, read as the menu opens, so
    /// Finder's menus wear the same glass as the Dock's; `None` keeps `glass_dark_mode` alone.
    pub glass_appearance: Option<(Appearance, bool)>,
}

/// Something the user is asked before it is done, on the Dock's glass.
#[derive(Debug, Clone)]
pub struct FinderQuestion {
    pub title: String,
    pub body: String,
    /// The button that goes ahead, which cannot be undone.
    pub confirm: &'static str,
    pub cancel: &'static str,
    /// A third answer, which then has the focus: the one that loses nothing.
    pub other: Option<&'static str>,
    pub glass_dark_mode: bool,
    /// As [`FinderMenuSpec::glass_appearance`].
    pub glass_appearance: Option<(Appearance, bool)>,
}

/// A menu of the menu bar: its name, its rows, and what each does by its number, from 1.
pub type FinderBarMenu = (&'static str, Vec<GlassMenuEntry>, Vec<FinderCommand>);

/// Callback handler implemented by `finder-bin` to drive `FinderWindow` without `unsafe`.
pub trait FinderWindowHandler {
    fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget;
    fn cursor_shape(&self) -> WinCursor;
    fn on_event(&mut self, window: &mut FinderWindowCtx<'_>, event: FinderWindowEvent);
    /// The Finder's menus as they are now, for the menu bar.
    fn menus(&mut self) -> Vec<FinderBarMenu>;
}

/// The rows of a glass menu as the menu bar takes them.
fn bar_rows(
    entries: &[GlassMenuEntry],
    commands: &[FinderCommand],
    known: &mut Actions<FinderCommand>,
) -> Vec<AppMenuRow> {
    let mut rows = Vec::with_capacity(entries.len());
    for entry in entries {
        rows.push(match entry {
            GlassMenuEntry::Separator => AppMenuRow::Separator,
            GlassMenuEntry::Section { .. } => continue,
            GlassMenuEntry::Submenu { label, items, .. } => {
                AppMenuRow::Submenu { label: label.clone(), rows: bar_rows(items, commands, known) }
            }
            GlassMenuEntry::Item { id, label, shortcut_text, checked, enabled, .. } => {
                let Some(command) = (*id as usize).checked_sub(1).and_then(|at| commands.get(at)) else {
                    continue;
                };
                AppMenuRow::Item {
                    label: label.clone(),
                    shortcut: shortcut_text.clone(),
                    checked: *checked,
                    enabled: *enabled,
                    run: AppCommand::Command(known.number(command)),
                }
            }
        });
    }
    rows
}

struct PendingFinderMenu {
    anchor: (i32, i32),
    placement: AnchorPlacement,
    spec: FinderMenuSpec,
    glass: MenuGlass,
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
    pending_question: Option<PendingFinderQuestion>,
    answer: Option<Answer>,
    context_menu_open: bool,
    pending_external_drag: Option<(Vec<PathBuf>, bool)>,
    completed_menu_result: Option<Option<u32>>,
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
        let glass = self.menu_glass();
        let placement = match spec.from {
            FinderMenuFrom::Pointer => AnchorPlacement::Cursor,
            FinderMenuFrom::Toolbar => AnchorPlacement::Below,
            FinderMenuFrom::Foot => AnchorPlacement::Above,
        };
        self.ops.borrow_mut().pending_context_menu =
            Some(PendingFinderMenu { anchor, placement, spec, glass });
        true
    }

    /// Asks something over the window, once what it is doing is done; `Answered` says what was
    /// chosen. False while a menu or another question is open.
    pub fn queue_question(&mut self, question: FinderQuestion) -> bool {
        {
            let ops = self.ops.borrow();
            if ops.context_menu_open || ops.pending_question.is_some() {
                return false;
            }
        }
        let glass = self.menu_glass();
        self.ops.borrow_mut().pending_question = Some(PendingFinderQuestion { question, glass });
        true
    }

    /// What a menu or a question of this window needs to be glass, from the display it is on.
    fn menu_glass(&mut self) -> MenuGlass {
        let monitor_rect = self.app.monitor_rect();
        let (_, _, dpi_scale) = self.app.client_size_and_dpi();
        let dcomp_ctx = self.app.ensure_dcomp_ctx();
        let mut ops = self.ops.borrow_mut();
        if ops.menu_capture.is_none() {
            ops.menu_capture = dcomp_ctx.as_deref().map(start_menu_capture);
        }
        MenuGlass { monitor_rect, dpi_scale, dcomp_ctx, capture: ops.menu_capture.clone() }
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
            bar: Actions::default(),
        };
        self.app.run_event_loop(&mut bridge);
    }
}

struct FinderLoopBridge<'a, H: FinderWindowHandler> {
    handler: &'a mut H,
    ops: Rc<RefCell<PendingFinderOps>>,
    bar: Actions<FinderCommand>,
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

    fn menus(&mut self) -> Vec<AppMenu> {
        let menus = self.handler.menus();
        menus
            .into_iter()
            .map(|(title, entries, commands)| {
                AppMenu::new(title, bar_rows(&entries, &commands, &mut self.bar))
            })
            .collect()
    }

    fn menu_command(&mut self, window: &mut MakoAppWindow, command: u32) {
        let Some(command) = self.bar.get(command) else { return };
        let mut ctx = FinderWindowCtx { app: window, ops: &self.ops };
        self.handler.on_event(&mut ctx, FinderWindowEvent::BarCommand(command));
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

        let answer = self.ops.borrow_mut().answer.take();
        if let Some(goes_ahead) = answer {
            let mut ctx = FinderWindowCtx { app: window, ops: &self.ops };
            self.handler.on_event(&mut ctx, FinderWindowEvent::Answered(goes_ahead));
        }

        let pending_question = self.ops.borrow_mut().pending_question.take();
        if let Some(question) = pending_question {
            self.ops.borrow_mut().context_menu_open = true;
            window.release_pointer();
            let ops_done = Rc::clone(&self.ops);
            return Some(Box::new(move || {
                let answer = question.show();
                {
                    let mut guard = ops_done.borrow_mut();
                    guard.context_menu_open = false;
                    guard.answer = Some(answer);
                }
                Some(Box::new(|win, handler| {
                    let _ = handler.take_deferred_modal(win);
                }))
            }));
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

/// The display a menu opens on and what it is glass with.
struct MenuGlass {
    monitor_rect: ScreenRect,
    dpi_scale: f32,
    dcomp_ctx: Option<Arc<DCompContext>>,
    capture: Option<MenuCapture>,
}

impl MenuGlass {
    /// Has `show` open something on this glass.
    fn with<T>(self, show: impl FnOnce(ScreenRect, f32, GlassBackdropContext<'_>) -> T) -> T {
        let capture = self.capture.as_ref().and_then(wait_for_menu_capture);
        let backdrop = GlassBackdropContext {
            dcomp_ctx: self.dcomp_ctx.as_deref(),
            // The Dock's own glass, as every other menu; the system's blur until that is there.
            capture_source: capture.as_ref(),
            host_backdrop: None,
            liquid_droplet: false,
            dock_material: true,
            hands_back_foreground: false,
            instant_open: false,
        };
        show(self.monitor_rect, self.dpi_scale, backdrop)
    }
}

fn menu_theme(dark: bool, appearance: Option<(Appearance, bool)>) -> DockTheme {
    match appearance {
        Some((appearance, os_dark)) => DockTheme::from_mode(appearance.glass_mode(os_dark))
            .with_appearance(appearance, os_dark),
        None => DockTheme::from_mode(if dark { DockThemeMode::Dark } else { DockThemeMode::Light }),
    }
}

struct PendingFinderQuestion {
    question: FinderQuestion,
    glass: MenuGlass,
}

impl PendingFinderQuestion {
    fn show(self) -> Answer {
        let Self { question, glass } = self;
        let theme = menu_theme(question.glass_dark_mode, question.glass_appearance);
        glass.with(|monitor_rect, dpi_scale, backdrop| {
            if let Some(other) = question.other {
                let labels = [question.confirm, question.cancel, other];
                let words = (question.title.as_str(), question.body.as_str());
                return show_choice_dialog(monitor_rect, &theme, dpi_scale, words, labels, backdrop);
            }
            let goes_ahead = crate::glass_panels::show_confirm_dialog(
                monitor_rect,
                &theme,
                dpi_scale,
                &question.title,
                &question.body,
                question.confirm,
                question.cancel,
                true,
                backdrop,
            );
            if goes_ahead { Answer::Yes } else { Answer::No }
        })
    }
}

impl PendingFinderMenu {
    fn show(self) -> Option<u32> {
        let Self { anchor, placement, spec, glass } = self;
        let theme = menu_theme(spec.glass_dark_mode, spec.glass_appearance);
        glass.with(|monitor_rect, dpi_scale, backdrop| {
            show_glass_menu(anchor, monitor_rect, placement, &theme, dpi_scale, &spec.entries, backdrop)
        })
    }
}

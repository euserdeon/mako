//! `mako-desktop.exe`: joins the desktop's windows, its files and what `desktop-ui` makes of
//! them.
//!
//! Everything happens on one thread, in messages. A message that comes while another is being
//! handled waits its turn; a menu or a drag, which have message loops of their own, run between
//! two messages (`WM_APP_JOBS`), so that the desktop keeps answering meanwhile.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use desktop_ui::menu::MenuFacts;
use desktop_ui::scene::PREVIEW_SIZE;
use desktop_ui::stacks::Today;
use desktop_ui::{
    DesktopMenu, DesktopUi, Display, DropPlan, Effect, ItemKey, Key, Look, MenuAction, MenuKind,
    Mods, Places, Scene,
};
use finder_render::frame_film_thumbnail;
use mako_ui::{RectF, TextEngine};
use shell_core::{
    Appearance, DesktopPreferences, DockConfig, DockTheme, ScreenRect, SettingsPage,
    set_active_language,
};
use shell_ipc::{DesktopMessage, FinderMessage};
use shell_ports::{FilesystemPort, FontSourcePort, PortError};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, ReleaseCapture, SetCapture, SetFocus,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, DispatchMessageW, EVENT_OBJECT_CLOAKED,
    EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetMessageW, KillTimer, MSG, OBJID_WINDOW,
    PostMessageW, PostQuitMessage, SetTimer, TranslateMessage, WINEVENT_OUTOFCONTEXT,
};

use super::explorer_icons::ExplorerIconsHidden;
use super::files::{Files, News, Teller};
use super::frames::Frames;
use super::keep_alive::ShellHold;
use super::surface::Surface;
use super::window::{self, DesktopWindow, WM_APP_JOBS, WM_APP_NEWS};
use super::{quick_look, shell_open, stacking};
use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::dpi::{
    displays, enable_per_monitor_v2, system_ui_language, trim_process_working_set,
};
use crate::finder_fonts::Win32FontSource;
use crate::app_window::windows_apps_use_dark_theme;
use crate::finder_fs::{Win32DirWatcher, Win32Filesystem, local_utc_offset_secs};
use crate::finder_ipc::DesktopIpcServer;
use crate::finder_window::{MenuCapture, start_menu_capture, wait_for_menu_capture};
use crate::glass_menu::{AnchorPlacement, GlassBackdropContext, show_glass_menu};
use crate::ole_drag::{OleInitGuard, dress, start_ole_drag_dressed};
use crate::single_instance::SingleInstanceGuard;
use crate::tracker::spawn_open_settings_page;
use crate::video_pictures::{Film, FilmPlayer, Shown};

/// What the windows hear.
pub(super) enum Input {
    Down(usize, (i32, i32), Mods, u8),
    Move(usize, (i32, i32)),
    /// The pointer is over a display's desktop no more.
    Leave(usize),
    Up,
    CaptureLost,
    Menu(usize, (i32, i32)),
    Key(u16, Mods),
    /// One UTF-16 unit of what was typed.
    Letter(u16),
    /// Whether a window of the desktop got the keyboard, and the window on the other side.
    Active(bool, isize),
    News,
    /// The display refreshed, and something moves.
    Frame,
    Timer(usize),
    DisplaysChanged,
    SettingsChanged,
    DevicesChanged,
    ClockChanged,
    ExplorerStarted,
    ShutDown,
    /// Another window came to the front.
    Foreground,
    /// Windows hid a window, as it does to all of a desktop's when another comes in front.
    Cloaked,
    /// A window is to show its picture, which Windows also says when the graphics card is lost.
    Paint,
    Quit,
}

/// What runs a message loop of its own.
enum Job {
    Menu {
        kind: MenuKind,
        display: usize,
        at: (f32, f32),
    },
    Drag(Vec<PathBuf>),
    ErrorDialog(String),
}

const TIMER_RENAME: usize = 1;
const TIMER_DISPLAYS: usize = 2;
const TIMER_STACK: usize = 3;
const TIMER_ICONS: usize = 4;
const TIMER_DAY: usize = 5;
const TIMER_DISKS: usize = 6;
const TIMER_GPU: usize = 7;
/// How often a graphics card that does not come back is tried, a second apart.
const MOST_GPU_TRIES: u8 = 30;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static WAITING: RefCell<VecDeque<Input>> = const { RefCell::new(VecDeque::new()) };
    static JOBS: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    /// A menu or a drag is on.
    static BUSY: Cell<bool> = const { Cell::new(false) };
    static HUB: Cell<isize> = const { Cell::new(0) };
}

fn hub() -> HWND {
    HWND(HUB.get() as *mut std::ffi::c_void)
}

/// Runs `act` with the app, unless something is using it.
fn with_app<T>(act: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| Some(act(app.try_borrow_mut().ok()?.as_mut()?)))
}

/// Hands the app something that happened, now or as soon as it is free.
pub(super) fn input(input: Input) {
    WAITING.with_borrow_mut(|waiting| waiting.push_back(input));
    loop {
        let handled = with_app(|app| {
            while let Some(next) = WAITING.with_borrow_mut(VecDeque::pop_front) {
                app.handle(next);
            }
            app.draw();
        });
        // What came meanwhile was put in the list by a call that found the app in use.
        if handled.is_none() || WAITING.with_borrow(VecDeque::is_empty) {
            break;
        }
    }
    if JOBS.with_borrow(|jobs| !jobs.is_empty()) && !BUSY.get() {
        // SAFETY: A message to this thread's own window.
        let _ = unsafe { PostMessageW(Some(hub()), WM_APP_JOBS, WPARAM(0), LPARAM(0)) };
    }
}

/// A drag is over a window, at a point of the screen.
pub(super) fn drag_over(hwnd: HWND, at: (i32, i32), own: bool) -> DropPlan {
    with_app(|app| {
        let plan = app
            .on_screen(hwnd, at)
            .map(|(display, at)| app.ui.drag_over(display, at, own));
        app.draw();
        plan
    })
    .flatten()
    .unwrap_or(DropPlan::Refuse)
}

pub(super) fn drag_left(_hwnd: HWND) {
    with_app(|app| {
        app.ui.drag_left();
        app.draw();
    });
}

/// It was let go. The names are those of the files the desktop's folder is about to get.
pub(super) fn dropped(hwnd: HWND, at: (i32, i32), own: bool, names: &[String]) {
    with_app(|app| {
        let Some((display, at)) = app.on_screen(hwnd, at) else {
            return;
        };
        app.ui.await_drop(names, display, at);
        let (_, effects) = app.ui.dropped(display, at, own);
        app.follow(effects);
        app.draw();
    });
}

/// Whether `(x, y)` (in client pixels of `display`) lies inside the active inline rename field.
pub(super) fn is_over_rename_field(display: usize, at: (i32, i32)) -> bool {
    with_app(|app| {
        let Some((rename_display, rect)) = app.ui.rename_field() else {
            return false;
        };
        if rename_display != display {
            return false;
        }
        let scale = app.ui.displays.get(display).map_or(1.0, |d| d.scale).max(0.5);
        rect.contains(at.0 as f32 / scale, at.1 as f32 / scale)
    })
    .unwrap_or(false)
}

/// Runs the menus and drags that were asked for.
pub(super) fn run_jobs() {
    if BUSY.replace(true) {
        return;
    }
    with_app(|app| app.ui.hold(true));
    while let Some(job) = JOBS.with_borrow_mut(VecDeque::pop_front) {
        match job {
            Job::Menu { kind, display, at } => run_menu(&kind, display, at),
            Job::Drag(paths) => run_drag(&paths),
            Job::ErrorDialog(message) => run_error_dialog(&message),
        }
    }
    BUSY.set(false);
    // The keyboard may have gone elsewhere under the menu.
    with_app(|app| {
        app.ui.hold(false);
        app.read_active();
        app.draw();
    });
}

fn run_menu(kind: &MenuKind, display: usize, at: (f32, f32)) {
    let Some(ready) = with_app(|app| app.menu_ready(kind, display, at)).flatten() else {
        return;
    };
    let chosen = show_glass_menu(
        ready.anchor,
        ready.monitor,
        AnchorPlacement::Cursor,
        &ready.theme,
        ready.scale,
        &ready.menu.entries,
        GlassBackdropContext {
            dcomp_ctx: ready.gpu.as_deref(),
            capture_source: ready.capture.as_ref(),
            host_backdrop: None,
            liquid_droplet: false,
            dock_material: true,
            hands_back_foreground: false,
            instant_open: false,
        },
    );
    if let Some(action) = chosen.and_then(|id| ready.menu.action(id)) {
        with_app(|app| {
            // A file may have gone, or been renamed, while the menu was open: then it does
            // nothing, rather than something to another one.
            if app.ui.still_chosen(&ready.chosen) {
                app.act(&action, &ready, display, at);
            }
            app.draw();
        });
    }
}

fn run_error_dialog(message: &str) {
    let Some(ready) = with_app(|app| app.error_dialog_ready()).flatten() else {
        return;
    };
    let lang = shell_core::i18n::active_language();
    let _ = crate::glass_panels::show_confirm_dialog(
        ready.rect,
        &ready.theme,
        ready.scale,
        shell_core::i18n::desktop_strings().title,
        message,
        shell_core::i18n::ui_strings(lang).ok_btn,
        "",
        false,
        GlassBackdropContext {
            dcomp_ctx: ready.gpu.as_deref(),
            capture_source: ready.capture.as_ref(),
            host_backdrop: None,
            liquid_droplet: false,
            dock_material: true,
            hands_back_foreground: false,
            instant_open: false,
        },
    );
}

fn run_drag(paths: &[PathBuf]) {
    let picture = with_app(|app| {
        let look = app.look.clone();
        app.scene.drag_picture(&mut app.ui, &look)
    })
    .flatten();
    let _ = super::drop_target::as_own_drag(|| {
        start_ole_drag_dressed(paths, false, |data| {
            if let Some((picture, hot)) = &picture {
                dress(data, picture, *hot);
            }
        })
    });
    with_app(|app| {
        app.ui.drag_ended();
        app.draw();
    });
}

/// A menu about to open.
struct MenuReady {
    menu: DesktopMenu,
    anchor: (i32, i32),
    monitor: ScreenRect,
    scale: f32,
    theme: DockTheme,
    gpu: Option<std::sync::Arc<DCompContext>>,
    capture: Option<CaptureSource>,
    programs: Vec<String>,
    /// What it was opened for.
    chosen: std::collections::BTreeSet<desktop_ui::NodeKey>,
}

/// An error alert about to open outside the `APP` borrow.
struct ErrorDialogReady {
    rect: ScreenRect,
    scale: f32,
    theme: DockTheme,
    gpu: Option<std::sync::Arc<DCompContext>>,
    capture: Option<CaptureSource>,
}

/// How the process was started.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(super) struct Options {
    /// The Dock that started it: when that goes, so does the desktop.
    parent: Option<u32>,
    config: Option<PathBuf>,
    /// The Dock turned it on, though `dock.json` may not say so yet.
    on: bool,
    /// For tries: this folder in place of the user's, on this display alone, with Explorer's
    /// icons left as they are.
    test_folder: Option<PathBuf>,
    test_display: Option<String>,
}

impl Options {
    fn read(args: &[OsString]) -> Self {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--parent") => {
                    options.parent = args.next().and_then(|pid| pid.to_str()?.parse().ok());
                }
                Some("--config") => options.config = args.next().map(PathBuf::from),
                Some("--on") => options.on = true,
                Some("--test-folder") => options.test_folder = args.next().map(PathBuf::from),
                Some("--test-display") => {
                    options.test_display =
                        args.next().map(|name| name.to_string_lossy().into_owned());
                }
                _ => {}
            }
        }
        options
    }

    const fn is_test(&self) -> bool {
        self.test_folder.is_some()
    }
}

struct App {
    ui: DesktopUi,
    scene: Scene,
    look: Look,
    appearance: Appearance,
    os_dark: bool,
    options: Options,
    files: Files,
    news: Receiver<News>,
    /// Kept for as long as the desktop shows.
    _watchers: Vec<Win32DirWatcher>,
    places_path: PathBuf,
    windows: Vec<DesktopWindow>,
    surfaces: Vec<Option<Surface>>,
    frames: Frames,
    gpu: Option<std::sync::Arc<DCompContext>>,
    /// What the menus' glass sees what is behind through, as Finder's. It takes some 20 MB, and
    /// there is none until the pointer moves over the desktop: the first menu finds it there.
    menu_capture: Option<MenuCapture>,
    /// The display the pointer was last over, and where.
    pointer_on: Option<(usize, (i32, i32))>,
    /// Where the pointer is now, in points: nowhere once another window comes in front, until it
    /// moves again.
    over: Option<(usize, (f32, f32))>,
    player: FilmPlayer,
    /// The film that plays: the display it is on, and the name of its still picture.
    film: Option<(usize, String)>,
    hidden: Option<ExplorerIconsHidden>,
    captured: bool,
    /// The display of the last press.
    pressed_on: usize,
    /// The first half of a letter outside the basic plane.
    half: Option<u16>,
    started: Instant,
    /// The programs that open each kind of file, as they were last found.
    programs: HashMap<String, Vec<String>>,
    /// Where the menu a new folder came from was opened.
    menu_at: Option<(usize, (f32, f32))>,
    stack_checks: u8,
    icon_tries: u8,
    gpu_tries: u8,
}

/// How long after the desktop of Windows comes forward the stack is looked at again: Explorer
/// lifts it some time after it says so.
const STACK_CHECKS_MS: [u32; 4] = [40, 120, 300, 700];

impl App {
    // What happened.

    fn handle(&mut self, input: Input) {
        let effects = match input {
            Input::Down(display, at, mods, clicks) => {
                self.take_keyboard(display);
                self.pressed_on = display;
                let at = self.points(display, at);
                self.ui.pointer_down(display, at, mods, clicks)
            }
            Input::Move(display, at) => {
                let has_moved = self.pointer_on != Some((display, at));
                self.expect_menu(display, at);
                let at = self.points(display, at);
                if has_moved {
                    self.over = Some((display, at));
                }
                self.ui.pointer_move(display, at)
            }
            Input::Leave(display) => {
                // It may be told of after the first move over another display.
                self.over = self.over.filter(|over| over.0 != display);
                Vec::new()
            }
            Input::Up => self.ui.pointer_up(),
            Input::CaptureLost => {
                if self.captured {
                    self.captured = false;
                    self.ui.pointer_cancel();
                }
                Vec::new()
            }
            Input::Menu(display, at) => {
                self.take_keyboard(display);
                let at = self.points(display, at);
                self.ui.menu_at(display, at)
            }
            Input::Key(code, mods) => self.key(code, mods),
            Input::Letter(unit) => {
                self.letter(unit);
                Vec::new()
            }
            Input::Active(active, other) => {
                // Between two windows of the desktop nothing changes, nor under its own menu.
                let ours = self
                    .windows
                    .iter()
                    .any(|window| window.hwnd.0 as isize == other);
                if active || (!ours && !BUSY.get()) {
                    self.ui.set_active(active)
                } else {
                    Vec::new()
                }
            }
            Input::News => return self.hear(),
            Input::Frame => {
                let dt = self.frames.next();
                self.ui.tick(dt);
                Vec::new()
            }
            Input::Timer(which) => return self.timer(which),
            Input::DisplaysChanged => {
                self.set_timer(TIMER_DISPLAYS, 120);
                Vec::new()
            }
            Input::SettingsChanged => {
                // The space the bars leave, the theme: both come as this one message.
                self.set_timer(TIMER_DISPLAYS, 120);
                self.read_theme();
                self.ui.set_reduced_motion(
                    self.appearance.reduce_motion
                        || crate::app_kit::input::system_prefers_reduced_motion(),
                );
                // And another wallpaper, which the glass of the menus shows.
                if let Some(Some(capture)) = self.menu_capture.as_ref().and_then(|made| made.get()) {
                    capture.request_wallpaper_refresh();
                }
                Vec::new()
            }
            Input::DevicesChanged => {
                self.set_timer(TIMER_DISKS, 400);
                Vec::new()
            }
            Input::ClockChanged => {
                self.new_day();
                Vec::new()
            }
            Input::ExplorerStarted => {
                self.icon_tries = 0;
                self.set_timer(TIMER_ICONS, 50);
                Vec::new()
            }
            Input::Paint => {
                // SAFETY: Asks the device whether it is still there.
                let there = self.gpu.as_ref().is_some_and(|gpu| unsafe {
                    gpu.composition()
                        .CheckDeviceState()
                        .is_ok_and(|there| there.as_bool())
                });
                if !there {
                    self.forget_gpu();
                }
                Vec::new()
            }
            Input::Foreground => {
                self.over = None;
                self.foreground_changed();
                Vec::new()
            }
            Input::Cloaked => {
                // Many come at once: they are looked at together.
                self.stack_checks = 0;
                self.set_timer(TIMER_STACK, STACK_CHECKS_MS[0]);
                Vec::new()
            }
            Input::ShutDown => {
                self.files.ask_shell(shell_open::ask_to_shut_down);
                Vec::new()
            }
            Input::Quit => {
                // Explorer has its icons back before anything else is taken down.
                self.hidden = None;
                // SAFETY: Ends this thread's message loop.
                unsafe { PostQuitMessage(0) };
                Vec::new()
            }
        };
        self.follow(effects);
    }

    fn timer(&mut self, which: usize) {
        // SAFETY: A timer of this thread's window. Each is for one time only.
        let _ = unsafe { KillTimer(Some(hub()), which) };
        match which {
            TIMER_RENAME => self.ui.rename_due(),
            TIMER_DISPLAYS => self.read_displays(),
            TIMER_STACK => {
                self.restack();
                self.stack_checks += 1;
                if let Some(&next) = STACK_CHECKS_MS.get(usize::from(self.stack_checks)) {
                    self.set_timer(TIMER_STACK, next);
                }
            }
            TIMER_ICONS => {
                let found = self.hidden.as_mut().is_none_or(ExplorerIconsHidden::hide_now);
                self.restack();
                // A slow Explorer takes some seconds to make its desktop.
                if !found && self.icon_tries < 60 {
                    self.icon_tries += 1;
                    self.set_timer(TIMER_ICONS, 500);
                }
            }
            TIMER_DAY => self.new_day(),
            TIMER_DISKS => self.files.look_at_disks(),
            TIMER_GPU => self.forget_gpu(),
            _ => {}
        }
    }

    fn set_timer(&self, which: usize, ms: u32) {
        // SAFETY: A timer of this thread's window; one with the same number starts over.
        unsafe { SetTimer(Some(hub()), which, ms, None) };
    }

    /// Reads what the workers found.
    fn hear(&mut self) {
        while let Ok(news) = self.news.try_recv() {
            let effects = match news {
                News::Files(files) => {
                    let effects = self.ui.set_files(files);
                    self.ask_for_infos();
                    effects
                }
                News::Disks(disks) => {
                    let effects = self.ui.set_disks(disks);
                    self.ask_for_infos();
                    effects
                }
                News::Icon(key, bitmap) => {
                    self.scene.put_icon(key, bitmap);
                    self.ui.draw_all();
                    Vec::new()
                }
                News::Info(key, info) => {
                    self.ui.set_info(&key, info);
                    Vec::new()
                }
                News::Renamed(from, to) => {
                    let (from, to) = (ItemKey::of(&from), ItemKey::of(&to));
                    self.ui.renamed(&from, &to);
                    self.files.look_at_files();
                    vec![Effect::SavePlaces]
                }
                News::Made(path, rename) => {
                    if let Some((display, at)) = self.menu_at.take()
                        && let Some(name) = path.file_name()
                    {
                        let names = [name.to_string_lossy().into_owned()];
                        self.ui.await_drop(&names, display, at);
                    }
                    let effects = self.ui.expect(ItemKey::of(&path), rename);
                    self.files.look_at_files();
                    effects
                }
                News::LookAgain => {
                    self.files.look_at_files();
                    self.files.look_at_disks();
                    Vec::new()
                }
                News::FolderChanged => {
                    self.files.look_at_files();
                    Vec::new()
                }
                News::Heard(message) => {
                    self.heard(message);
                    Vec::new()
                }
                News::Film => {
                    self.take_frame();
                    Vec::new()
                }
                News::Error(message) => {
                    JOBS.with_borrow_mut(|jobs| jobs.push_back(Job::ErrorDialog(message)));
                    Vec::new()
                }
            };
            self.follow(effects);
        }
    }

    fn error_dialog_ready(&mut self) -> Option<ErrorDialogReady> {
        let (window, display) = (self.windows.first()?, self.ui.displays.first()?);
        let rect = window.rect;
        let scale = display.scale;
        let theme = DockTheme::from_appearance(self.appearance, self.os_dark);
        let gpu = self.gpu.clone();
        let capture = self
            .start_menu_capture()
            .and_then(|made| wait_for_menu_capture(&made));
        Some(ErrorDialogReady {
            rect,
            scale,
            theme,
            gpu,
            capture,
        })
    }

    fn heard(&mut self, message: DesktopMessage) {
        match message {
            DesktopMessage::AppearanceChanged { appearance } => {
                if !appearance.desktop.enabled && !self.options.is_test() {
                    WAITING.with_borrow_mut(|waiting| waiting.push_back(Input::Quit));
                    return;
                }
                let language = appearance.menu_bar.language.resolve(system_ui_language());
                let spoke = set_active_language(language);
                self.appearance = appearance;
                self.look = Look::new(&appearance, self.os_dark);
                self.ui.set_reduced_motion(
                    appearance.reduce_motion || crate::app_kit::input::system_prefers_reduced_motion(),
                );
                self.ui.draw_all();
                let effects = self.ui.set_prefs(appearance.desktop);
                self.follow(effects);
                self.ask_for_infos();
                if spoke {
                    // Kinds, stacks and disks say their names again.
                    self.files.look_at_files();
                    self.files.look_at_disks();
                }
            }
            DesktopMessage::TagsChanged => self.files.look_at_files(),
            DesktopMessage::Quit => {
                WAITING.with_borrow_mut(|waiting| waiting.push_back(Input::Quit));
            }
        }
    }

    // What to do about it.

    fn follow(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Open(paths) => self.open(paths),
                Effect::Rename { from, to } => self.files.rename(from, to),
                Effect::PasteText => {
                    if let Ok(Some(text)) = Win32Filesystem.clipboard_get_text() {
                        self.ui.paste_text(&text);
                    }
                }
                Effect::CopyText(text) => {
                    let _ = Win32Filesystem.clipboard_set_text(&text);
                }
                Effect::NewFolder => {
                    self.menu_at = None;
                    self.files.new_folder(Vec::new());
                }
                Effect::NewFolderWith(paths) => self.files.new_folder(paths),
                Effect::Trash(paths) => self.files.trash(paths),
                Effect::DeleteForGood(paths) => self.files.delete_for_good(paths),
                Effect::Duplicate(paths) => self.files.duplicate(paths),
                Effect::Copy { paths, cut } => {
                    if Win32Filesystem.clipboard_set_files(&paths, cut).is_ok() {
                        self.ui.cut = if cut {
                            paths.iter().map(|path| ItemKey::of(path)).collect()
                        } else {
                            Default::default()
                        };
                        self.ui.draw_all();
                    }
                }
                Effect::Paste { moving } => {
                    if let Ok(Some(files)) = Win32Filesystem.clipboard_get_files() {
                        self.ui.cut.clear();
                        self.files.paste(files.paths, moving || files.is_cut);
                    }
                }
                Effect::Undo => self.files.undo(false),
                Effect::Redo => self.files.undo(true),
                Effect::QuickLook(paths) => quick_look::show(&paths),
                Effect::GetInfo(paths) => crate::file_info::show(&paths, false, None),
                Effect::Eject(roots) => self.files.eject(roots),
                Effect::Refresh => {
                    self.scene.forget_asked();
                    self.files.look_at_files();
                    self.files.look_at_disks();
                }
                Effect::Menu { kind, display, at } => {
                    JOBS.with_borrow_mut(|jobs| jobs.push_back(Job::Menu { kind, display, at }));
                }
                Effect::Drag { paths } => {
                    JOBS.with_borrow_mut(|jobs| jobs.push_back(Job::Drag(paths)));
                }
                Effect::RenameSoon => {
                    // SAFETY: Reads the user's own setting.
                    let wait = unsafe { GetDoubleClickTime() };
                    self.set_timer(TIMER_RENAME, wait + 50);
                }
                Effect::NoRename => {
                    // SAFETY: A timer of this thread's window, or none.
                    let _ = unsafe { KillTimer(Some(hub()), TIMER_RENAME) };
                }
                Effect::SavePlaces => self.save_places(),
                Effect::SetPrefs(desktop) => self.choose(desktop),
                Effect::ViewOptions => spawn_open_settings_page(SettingsPage::Desktop),
                Effect::RevealDesktop => self.files.ask_shell(shell_open::toggle_desktop),
                Effect::Capture(hold) => self.capture(hold),
            }
        }
    }

    fn open(&self, paths: Vec<PathBuf>) {
        // SAFETY: Hands on the right to come to the front, which this click gave.
        let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let use_finder = self.appearance.defaults.finder_for_mako_folders;
        self.files.ask_shell(move || {
            for path in &paths {
                if path.is_dir() {
                    shell_open::open_folder(path, use_finder);
                } else {
                    shell_open::open(path);
                }
            }
        });
    }

    /// The view options are kept by the Dock, which tells everybody.
    fn choose(&mut self, desktop: DesktopPreferences) {
        self.appearance.desktop = desktop;
        self.ask_for_infos();
        if self.options.is_test() {
            return;
        }
        let pipe = shell_ipc::default_dock_pipe_name();
        self.files.ask_shell(move || {
            let _ = shell_ipc::send_finder_message(&pipe, &FinderMessage::SetDesktop { desktop });
        });
    }

    fn save_places(&self) {
        let (path, text) = (self.places_path.clone(), self.ui.places.to_json());
        // Written beside and then put in place, so that it is never half there.
        let beside = path.with_extension("json.new");
        if std::fs::write(&beside, text).is_ok() {
            let _ = std::fs::rename(&beside, &path);
        }
    }

    fn capture(&mut self, hold: bool) {
        if hold == self.captured {
            return;
        }
        // Told first: letting go says so in a message at once.
        self.captured = hold;
        // SAFETY: The window that was pressed is this thread's.
        unsafe {
            if !hold {
                let _ = ReleaseCapture();
            } else if let Some(window) = self.windows.get(self.pressed_on) {
                SetCapture(window.hwnd);
            }
        }
    }

    /// A click on a display's window: the keyboard is there from now on.
    fn take_keyboard(&self, display: usize) {
        if let Some(window) = self.windows.get(display) {
            // SAFETY: This thread's own window, which the click activated.
            let _ = unsafe { SetFocus(Some(window.hwnd)) };
        }
    }

    fn read_active(&mut self) {
        // SAFETY: Plain read.
        let front = unsafe { GetForegroundWindow() };
        let place = self.windows.iter().position(|window| window.hwnd == front);
        if let Some(display) = place {
            self.take_keyboard(display);
        }
        let active = place.is_some();
        let effects = self.ui.set_active(active);
        self.follow(effects);
    }

    // The keyboard.

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn key(&mut self, code: u16, mods: Mods) -> Vec<Effect> {
        let typing = self.ui.is_typing(self.now_ms());
        key_of(code, mods, typing).map_or_else(Vec::new, |key| self.ui.key(key, mods))
    }

    fn letter(&mut self, unit: u16) {
        let units = match (self.half.take(), unit) {
            (_, 0xD800..=0xDBFF) => {
                self.half = Some(unit);
                return;
            }
            (Some(first), 0xDC00..=0xDFFF) => vec![first, unit],
            _ => vec![unit],
        };
        let now = self.now_ms();
        for letter in char::decode_utf16(units).flatten() {
            self.ui.letter(letter, now);
        }
    }

    // Menus.

    fn menu_ready(&mut self, kind: &MenuKind, display: usize, at: (f32, f32)) -> Option<MenuReady> {
        let programs = match kind {
            MenuKind::File { path, .. } => self.programs_for(path),
            _ => Vec::new(),
        };
        let window = self.windows.get(display)?;
        let shown = self.ui.displays.get(display)?;
        let (undo, redo) = self.files.undo_labels();
        let pasteable = Win32Filesystem
            .clipboard_get_files()
            .ok()
            .flatten()
            .map_or(0, |files| files.paths.len());
        let facts = MenuFacts {
            prefs: self.ui.prefs,
            pasteable,
            undo,
            redo,
            open_with: programs.clone(),
        };
        Some(MenuReady {
            menu: DesktopMenu::new(kind, &facts),
            anchor: (
                window.rect.x + (at.0 * shown.scale) as i32,
                window.rect.y + (at.1 * shown.scale) as i32,
            ),
            monitor: window.rect,
            scale: shown.scale,
            theme: DockTheme::from_mode(self.appearance.glass_mode(self.os_dark))
                .with_appearance(self.appearance, self.os_dark),
            gpu: self.gpu.clone(),
            capture: self.start_menu_capture().and_then(|made| wait_for_menu_capture(&made)),
            programs,
            chosen: self.ui.chosen.clone(),
        })
    }

    /// The programs that open a file. The first time for each kind they are looked for on a
    /// worker, which the menu waits for a moment only; the next menu has them.
    fn programs_for(&mut self, path: &Path) -> Vec<String> {
        let kind = path
            .extension()
            .map(|ext| ext.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if let Some(known) = self.programs.get(&kind) {
            return known.clone();
        }
        let (to, from) = channel();
        let path = path.to_path_buf();
        self.files.ask_shell(move || {
            let _ = to.send(shell_open::programs(&path));
        });
        match from.recv_timeout(Duration::from_millis(250)) {
            Ok(found) => {
                self.programs.insert(kind, found.clone());
                found
            }
            Err(_) => Vec::new(),
        }
    }

    fn act(&mut self, action: &MenuAction, ready: &MenuReady, display: usize, at: (f32, f32)) {
        let files = self.ui.chosen_files();
        match action {
            MenuAction::NewFolder => {
                self.files.new_folder(Vec::new());
                self.menu_at = Some((display, at));
            }
            MenuAction::GetInfo if files.is_empty() && self.ui.chosen.is_empty() => {
                crate::file_info::show(std::slice::from_ref(&self.files.folder), false, None);
            }
            MenuAction::OpenWith(which) => {
                let Some(name) = ready.programs.get(*which).cloned() else {
                    return;
                };
                // SAFETY: As in `open`.
                let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
                self.files
                    .ask_shell(move || shell_open::open_with(&files, &name));
            }
            MenuAction::OpenWithOther => {
                if let Some(path) = files.into_iter().next() {
                    self.files
                        .ask_shell(move || shell_open::open_with_other(&path));
                }
            }
            MenuAction::Tag(tag) => self.files.tag(files, *tag),
            MenuAction::Compress => self.files.compress(files),
            MenuAction::MakeAlias => self.files.make_aliases(files),
            MenuAction::ChangeWallpaper => spawn_open_settings_page(SettingsPage::Wallpaper),
            MenuAction::Terminal => {
                let folder = files
                    .first()
                    .filter(|path| path.is_dir())
                    .cloned()
                    .unwrap_or_else(|| self.files.folder.clone());
                let _ = Win32Filesystem.open_in_terminal(&folder);
            }
            MenuAction::MoreOptions => {
                let mut paths = files;
                if paths.is_empty() {
                    // A disk has a menu too.
                    let items = self.ui.chosen_items();
                    paths = items.iter().map(|item| item.path().clone()).collect();
                }
                shell_open::show_windows_menu(&self.files.folder, &paths, ready.anchor);
            }
            _ => {
                let effects = self.ui.act(action);
                self.follow(effects);
            }
        }
    }

    // Displays and drawing.

    /// From pixels of a window to points.
    fn points(&self, display: usize, at: (i32, i32)) -> (f32, f32) {
        let scale = self.ui.displays.get(display).map_or(1.0, |d| d.scale);
        (at.0 as f32 / scale, at.1 as f32 / scale)
    }

    /// From a point of the screen over `hwnd` to a display and points on it.
    fn on_screen(&self, hwnd: HWND, at: (i32, i32)) -> Option<(usize, (f32, f32))> {
        let display = self.windows.iter().position(|window| window.hwnd == hwnd)?;
        let rect = self.windows[display].rect;
        Some((display, self.points(display, (at.0 - rect.x, at.1 - rect.y))))
    }

    /// Gives each display its window, and the desktop the space on each.
    fn read_displays(&mut self) {
        let mut found = displays();
        if let Some(only) = &self.options.test_display {
            found.retain(|display| display.device == *only);
        }
        if found.is_empty() {
            // Between two layouts, or with the screens off.
            return;
        }
        found.sort_by_key(|display| {
            let rect = display.metrics.screen_rect;
            (!display.primary, rect.x, rect.y)
        });
        self.windows.truncate(found.len());
        self.surfaces.truncate(found.len());
        for (place, display) in found.iter().enumerate() {
            let rect = display.metrics.screen_rect;
            if let Some(window) = self.windows.get_mut(place) {
                window.place(rect);
            } else if let Ok(window) =
                DesktopWindow::new(place, rect, self.files.folder.clone())
            {
                self.windows.push(window);
                self.surfaces.push(None);
            }
        }
        let only_one = found.len() == 1;
        let shown = found
            .iter()
            .map(|display| {
                let scale = display.metrics.dpi_scale.max(0.5);
                let (screen, work) = (display.metrics.screen_rect, display.metrics.work_area);
                Display {
                    id: display.device.clone(),
                    width: screen.width as f32 / scale,
                    height: screen.height as f32 / scale,
                    area: RectF::new(
                        (work.x - screen.x) as f32 / scale,
                        (work.y - screen.y) as f32 / scale,
                        work.width as f32 / scale,
                        work.height as f32 / scale,
                    ),
                    scale,
                    main: display.primary || only_one,
                }
            })
            .collect();
        let effects = self.ui.set_displays(shown);
        self.follow(effects);
        self.draw();
        for window in &self.windows {
            window.show();
        }
        self.restack();
    }

    fn restack(&self) {
        let ours: Vec<HWND> = self.windows.iter().map(|window| window.hwnd).collect();
        stacking::restack(&ours);
    }

    /// An app came forward, or the desktop of Windows did.
    fn foreground_changed(&mut self) {
        self.restack();
        self.stack_checks = 0;
        self.set_timer(TIMER_STACK, STACK_CHECKS_MS[0]);
    }

    fn read_theme(&mut self) {
        let dark = windows_apps_use_dark_theme();
        if dark != self.os_dark {
            self.os_dark = dark;
            self.look = Look::new(&self.appearance, dark);
            self.ui.draw_all();
        }
    }

    /// Asks for what the lines under the names say, when they show.
    fn ask_for_infos(&mut self) {
        if self.ui.prefs.item_info {
            for item in &self.ui.items {
                self.files.get_info(item.clone());
            }
        }
    }

    fn new_day(&mut self) {
        self.ui.today = today();
        if self.ui.prefs.use_stacks {
            self.ui.lay_out();
        }
        self.set_timer(TIMER_DAY, ms_to_midnight(self.ui.today));
    }

    /// Has frames follow for as long as something moves.
    fn pace(&mut self) {
        let mut place: Option<ScreenRect> = None;
        for display in self.ui.moving_displays() {
            if let Some(rect) = self.windows.get(display).map(|window| window.rect) {
                // On two displays at once it goes by no single one's refresh.
                place = Some(place.map_or(rect, |_| ScreenRect::new(0, 0, 0, 0)));
            }
        }
        self.frames.follow(place);
    }

    /// Has the film under the pointer play, if there is one, and the one that did stop.
    fn follow_film(&mut self) {
        let preview = self.ui.prefs.icon_preview;
        let now = self.over.and_then(|(display, at)| {
            let item = self.ui.at_rest_under(display, at)?;
            let (key, path) = self.scene.film_of(item, preview)?;
            Some((display, key, path))
        });
        let is_same = match (&self.film, &now) {
            (Some((_, playing)), Some((_, key, _))) => playing == key,
            (playing, now) => playing.is_none() && now.is_none(),
        };
        if is_same {
            return;
        }
        if let Some((display, _)) = self.film.take()
            && self.scene.show_frame(None)
        {
            self.ui.draw_one(display);
        }
        let most = (PREVIEW_SIZE * 2, PREVIEW_SIZE * 2);
        self.player.show(now.as_ref().map(|(_, _, path)| Film { path: path.clone(), most }));
        self.film = now.map(|(display, key, _)| (display, key));
    }

    /// Puts the frame that the player is at on the icon.
    fn take_frame(&mut self) {
        let (Some(shown), Some((display, key))) = (self.player.take(), &self.film) else {
            return;
        };
        let frame = match shown {
            Shown::Picture(frame) => Some((key.clone(), frame_film_thumbnail(&frame, PREVIEW_SIZE))),
            Shown::Over => None,
        };
        if self.scene.show_frame(frame) {
            self.ui.draw_one(*display);
        }
    }

    /// Draws what changed, and nothing when nothing did.
    fn draw(&mut self) {
        self.follow_film();
        self.pace();
        if (0..self.windows.len()).all(|display| !self.ui.take_dirty(display)) {
            return;
        }
        for want in self.scene.wants(&self.ui) {
            self.files.get_icon(want);
        }
        if self.send_frames() {
            self.gpu_tries = 0;
            return;
        }
        // The graphics card was lost (a driver that starts again): everything is made anew.
        self.forget_gpu();
        if self.send_frames() {
            self.gpu_tries = 0;
        } else if self.gpu_tries < MOST_GPU_TRIES {
            self.gpu_tries += 1;
            self.set_timer(TIMER_GPU, 1000);
        }
    }

    fn forget_gpu(&mut self) {
        self.surfaces.iter_mut().for_each(|surface| *surface = None);
        self.scene.forget_frames();
        self.gpu = DCompContext::new().map(std::sync::Arc::new);
        if self.menu_capture.take().is_some() {
            self.start_menu_capture();
        }
        self.ui.draw_all();
    }

    fn start_menu_capture(&mut self) -> Option<MenuCapture> {
        if self.menu_capture.is_none() {
            static PREWARMED: std::sync::Once = std::sync::Once::new();
            PREWARMED.call_once(crate::glass_menu::prewarm_shader);
            self.menu_capture = self.gpu.as_deref().map(start_menu_capture);
        }
        self.menu_capture.clone()
    }

    /// The pointer moved over the desktop, where a right click may come next: what a menu's glass
    /// needs is made ready, with the wallpaper of that display. Windows also tells of a move as a
    /// window comes under a pointer that is still, which starts nothing.
    fn expect_menu(&mut self, display: usize, at: (i32, i32)) {
        let before = self.pointer_on.replace((display, at));
        if before.is_none_or(|before| before == (display, at)) {
            return;
        }
        let Some(rect) = self.windows.get(display).map(|window| window.rect) else {
            return;
        };
        if let Some(Some(capture)) = self.start_menu_capture().as_ref().and_then(|made| made.get()) {
            capture.expect_on(rect);
        }
    }

    fn send_frames(&mut self) -> bool {
        let Some(gpu) = self.gpu.clone() else {
            return false;
        };
        for display in 0..self.windows.len() {
            let (pixels, size, parts) = self.scene.draw(&mut self.ui, display, &self.look);
            if size.0 == 0 {
                continue;
            }
            let surface = &mut self.surfaces[display];
            let whole = [mako_ui::ClipRect::from_size(size.0, size.1)];
            let parts = if surface.as_ref().is_some_and(|surface| surface.size() == size) {
                &parts[..]
            } else {
                *surface = Surface::new(&gpu, self.windows[display].hwnd, size).ok();
                &whole[..]
            };
            let sent = surface
                .as_ref()
                .is_some_and(|surface| parts.is_empty() || surface.send(&gpu, pixels, parts).is_ok());
            if !sent {
                return false;
            }
        }
        true
    }
}

/// The key of the desktop's a Windows key is. A space belongs to a name that is being typed, and
/// Ctrl+Alt is how some keyboards write `@` or `{`.
fn key_of(code: u16, mods: Mods, typing: bool) -> Option<Key> {
    Some(match code {
        0x08 => Key::Backspace,
        0x09 => Key::Tab,
        0x0D => Key::Enter,
        0x1B => Key::Escape,
        0x20 if typing => return None,
        0x20 => Key::Space,
        0x23 => Key::End,
        0x24 => Key::Home,
        0x25 => Key::Left,
        0x26 => Key::Up,
        0x27 => Key::Right,
        0x28 => Key::Down,
        0x2E => Key::Delete,
        0x5D => Key::Menu,
        0x79 if mods.shift => Key::Menu,
        0x71 => Key::F2,
        0x74 => Key::F5,
        0x56 if mods.ctrl && mods.alt => Key::Letter('v'),
        0x41..=0x5A if mods.ctrl && !mods.alt => {
            Key::Letter(char::from(code as u8).to_ascii_lowercase())
        }
        _ => return None,
    })
}

fn today() -> Today {
    Today {
        unix_secs: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs() as i64),
        utc_offset_secs: local_utc_offset_secs(),
    }
}

/// Until shortly after the next midnight, when "Today" is another day.
fn ms_to_midnight(today: Today) -> u32 {
    const DAY: i64 = 86_400;
    let local = today.unix_secs + i64::from(today.utc_offset_secs);
    ((DAY - local.rem_euclid(DAY) + 2) * 1000) as u32
}

unsafe extern "system" fn on_foreground(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    input(Input::Foreground);
}

unsafe extern "system" fn on_cloaked(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _hwnd: HWND,
    object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if object == OBJID_WINDOW.0 {
        input(Input::Cloaked);
    }
}

/// Ends the desktop when the Dock that started it is gone, however it went.
fn follow_parent(pid: u32) {
    let hub = HUB.get();
    let _ = std::thread::Builder::new()
        .name("mako-desktop-parent".into())
        .spawn(move || {
            // SAFETY: Waits on the process without any other right, and posts to a window that
            // lives as long as this process.
            unsafe {
                if let Ok(parent) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                    WaitForSingleObject(parent, INFINITE);
                    let _ = CloseHandle(parent);
                }
                let _ = PostMessageW(
                    Some(HWND(hub as *mut std::ffi::c_void)),
                    windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        });
}

/// The whole life of `mako-desktop.exe`.
pub fn run_desktop_app() -> Result<(), PortError> {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    enable_per_monitor_v2();
    if crate::transfer::run(&args) || shell_open::run_helper(&args) || quick_look::run(&args) {
        return Ok(());
    }
    let options = Options::read(&args);
    let name = if options.is_test() {
        r"Local\MakoDesktop_Test"
    } else {
        r"Local\MakoDesktop_SingleInstance_v1"
    };
    // The one before, turned off a moment ago, may still be on its way out.
    let mut tries = if options.parent.is_some() { 50 } else { 1 };
    let only_one = loop {
        tries -= 1;
        match SingleInstanceGuard::acquire_named(name) {
            Ok(guard) => break guard,
            Err(PortError::AlreadyRunning) if tries > 0 => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(PortError::AlreadyRunning) => return Ok(()),
            Err(why) => return Err(why),
        }
    };
    let os = |op: &'static str| {
        move |why: windows::core::Error| PortError::OsError {
            op,
            message: why.to_string(),
        }
    };
    let _ole = OleInitGuard::init();
    let hold = ShellHold::new();
    let hub = window::make_hub().map_err(os("CreateWindowExW"))?;
    HUB.set(hub.0 as isize);

    let config = options
        .config
        .clone()
        .unwrap_or_else(crate::settings::default_dock_config_path);
    let base = if options.is_test() {
        options.test_folder.clone().unwrap_or_default().join(".mako")
    } else {
        config.parent().map(Path::to_path_buf).unwrap_or_default()
    };
    let _ = std::fs::create_dir_all(&base);
    let appearance = std::fs::read_to_string(&config)
        .ok()
        .and_then(|text| DockConfig::from_json_str(&text).ok())
        .unwrap_or_default()
        .appearance();
    set_active_language(appearance.menu_bar.language.resolve(system_ui_language()));
    if !appearance.desktop.enabled && !options.on && !options.is_test() {
        return Ok(());
    }
    if let Some(parent) = options.parent {
        follow_parent(parent);
    }

    let hub_raw = hub.0 as isize;
    let (teller, news) = Teller::new(move || {
        // SAFETY: A message to a window that lives as long as this process.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(hub_raw as *mut std::ffi::c_void)),
                WM_APP_NEWS,
                WPARAM(0),
                LPARAM(0),
            )
        };
    });
    let player = FilmPlayer::new({
        let teller = teller.clone();
        move || teller.tell(News::Film)
    });
    let folders = match &options.test_folder {
        Some(folder) => vec![folder.clone()],
        None => desktop_folders(),
    };
    let watchers = folders
        .iter()
        .filter_map(|folder| {
            let teller = teller.clone();
            Win32DirWatcher::start(folder.clone(), move |_| teller.tell(News::FolderChanged))
        })
        .collect();
    let ipc = (!options.is_test())
        .then(|| {
            let teller = teller.clone();
            DesktopIpcServer::start(move |message| teller.tell(News::Heard(message)))
        })
        .flatten();

    let places_path = base.join("desktop.json");
    let places = std::fs::read_to_string(&places_path)
        .map(|text| Places::from_json(&text))
        .unwrap_or_default();
    let os_dark = windows_apps_use_dark_theme();
    let fonts = Win32FontSource.load_ui_fonts();
    let gpu = DCompContext::new().map(std::sync::Arc::new);
    let mut ui = DesktopUi::new(
        TextEngine::from_system_fonts(&fonts),
        appearance.desktop,
        places,
        today(),
    );
    ui.set_reduced_motion(
        appearance.reduce_motion || crate::app_kit::input::system_prefers_reduced_motion(),
    );
    let app = App {
        ui,
        scene: Scene::new(),
        look: Look::new(&appearance, os_dark),
        appearance,
        os_dark,
        files: Files::start(folders, base.join("finder_tags.json"), teller),
        news,
        _watchers: watchers,
        places_path,
        windows: Vec::new(),
        surfaces: Vec::new(),
        menu_capture: None,
        pointer_on: None,
        over: None,
        player,
        film: None,
        gpu,
        hidden: None,
        captured: false,
        pressed_on: 0,
        half: None,
        started: Instant::now(),
        programs: HashMap::new(),
        menu_at: None,
        stack_checks: 0,
        icon_tries: 0,
        gpu_tries: 0,
        frames: Frames::new(hub),
        options,
    };
    // Disks first: they take the first places.
    app.files.look_at_disks();
    app.files.look_at_files();
    app.set_timer(TIMER_DAY, ms_to_midnight(app.ui.today));
    APP.set(Some(app));

    // The desktop shows before Explorer's icons go, so that there is never none.
    with_app(App::read_displays);
    with_app(|app| {
        if !app.options.is_test() {
            super::service::arm_recovery();
            app.hidden = Some(ExplorerIconsHidden::new());
            app.set_timer(TIMER_ICONS, 500);
        }
    });
    // SAFETY: Out of context: the events come to this thread's queue, and nothing is loaded
    // into any other program.
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            None,
            Some(on_foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    // SAFETY: As above.
    let cloak_hook = unsafe {
        SetWinEventHook(
            EVENT_OBJECT_CLOAKED,
            EVENT_OBJECT_CLOAKED,
            None,
            Some(on_cloaked),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    // What the driver makes of the glass it keeps, for each program apart: the first time after an
    // install that takes seconds, which the first menu would wait for.
    crate::glass_menu::prewarm_shader();
    trim_process_working_set();

    let mut message = MSG::default();
    // SAFETY: The usual message loop, until `Input::Quit`.
    unsafe {
        while GetMessageW(&raw mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&raw const message);
            DispatchMessageW(&raw const message);
        }
        let _ = UnhookWinEvent(hook);
        let _ = UnhookWinEvent(cloak_hook);
    }
    // The windows go while OLE is still there, and another desktop may begin.
    drop(APP.take());
    drop(ipc);
    drop(only_one);
    // A copy or a move that is going on is finished first.
    hold.wait(Duration::ZERO);
    Ok(())
}

/// The user's own Desktop folder, and the one all users share.
fn desktop_folders() -> Vec<PathBuf> {
    let own = Win32Filesystem.known_folder_path(shell_ports::KnownFolderKind::Desktop);
    let shared = shell_open::shared_desktop();
    own.into_iter().chain(shared).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arguments_are_read_in_any_order() {
        let args = |list: &[&str]| list.iter().map(OsString::from).collect::<Vec<_>>();
        let options = Options::read(&args(&["--config", r"C:\x\dock.json", "--parent", "42"]));
        assert_eq!(options.parent, Some(42));
        assert_eq!(options.config, Some(PathBuf::from(r"C:\x\dock.json")));
        assert!(!options.is_test());
        let odd = Options::read(&args(&["--parent", "x", "--unknown", "--test-folder", r"C:\t"]));
        assert_eq!(odd.parent, None);
        assert!(odd.is_test());
    }

    #[test]
    fn keys_are_told_from_what_is_typed() {
        let none = Mods::default();
        let ctrl = Mods { ctrl: true, ..none };
        let altgr = Mods { alt: true, ..ctrl };
        assert_eq!(key_of(0x20, none, false), Some(Key::Space));
        assert_eq!(key_of(0x20, none, true), None, "part of a name");
        assert_eq!(key_of(0x41, none, false), None, "comes as a letter");
        assert_eq!(key_of(0x41, ctrl, false), Some(Key::Letter('a')));
        assert_eq!(key_of(0x51, altgr, false), None, "AltGr writes");
        assert_eq!(key_of(0x56, altgr, false), Some(Key::Letter('v')));
        let shift = Mods { shift: true, ..none };
        assert_eq!(key_of(0x79, shift, false), Some(Key::Menu));
        assert_eq!(key_of(0x79, none, false), None);
    }

    #[test]
    fn today_ends_shortly_after_midnight() {
        let at = |unix_secs, utc_offset_secs| Today {
            unix_secs,
            utc_offset_secs,
        };
        assert_eq!(ms_to_midnight(at(86_400 - 10, 0)), 12_000);
        assert_eq!(ms_to_midnight(at(0, 0)), 86_402_000);
        // 23:00 in São Paulo.
        assert_eq!(ms_to_midnight(at(2 * 3600, -3 * 3600)), 3_602_000);
    }
}

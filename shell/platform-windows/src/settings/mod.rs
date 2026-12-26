//! Mako Settings: its own process (`mako-settings.exe`) hosted by its own window and
//! compositor. Edits stream live to the Dock over `\\.\pipe\mako-dock-<user>`; the Dock
//! applies and persists them. When the Dock is not running, Settings saves `dock.json`.

mod clips_card;
mod defaults_page;
mod desktop_page;
mod island_page;
mod mission_control_page;
mod windows_page;
mod glyphs;
mod layout;
mod menus;
mod profile_io;
mod scene;
mod search;
pub(crate) mod user_profile;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mako_chrome::{ChromeAction, ChromeAnimation, ChromeHitTarget, TrafficLightKind};
use mako_ui::Canvas;
use mako_ui::geom::inflate;
use mako_ui::motion::SmoothScroller;
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::widgets::segmented::PillGlide;
use mako_ui::widgets::sidebar::SidebarRows;
use shell_core::app_menus::AppMenu;
use shell_core::i18n::{SettingsStrings, settings_strings};
use shell_core::{
    AppExe, Appearance, AppsLeftOut, DockConfig, DockEdge, GlassProfile,
    LauncherPreferences, ScreenRect,
};
use shell_ipc::{
    FinderMessage, IpcError, SettingsMessage, default_dock_pipe_name, send_finder_message,
};
use shell_ports::{FontSourcePort, PortError};
use shell_ui::RectF;

use mako_ui::widgets::popup::Release;
use mako_ui::widgets::text_field::{FieldEvent, FieldStyle, TextField};
use crate::app_menus::Actions;
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::damage::Damage;
use crate::app_kit::input::{system_prefers_reduced_motion, to_ui_key, to_ui_modifiers};
use crate::app_kit::wallpaper::WallpaperProbe;
use crate::finder_fonts::Win32FontSource;
use crate::finder_ipc::SettingsIpcServer;
use crate::app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, WinCursor,
    standard_chrome_hit_test, vk, windows_apps_use_dark_theme,
};
use crate::default_apps::{
    activity_exe_path, finder_exe_path, is_activity_default_task_manager,
    is_finder_default_folder_handler, is_media_registered_default_app, media_exe_path,
    restore_all_windows_default_apps, set_activity_default_task_manager,
    set_finder_default_folder_handler, set_media_registered_default_app,
};
use crate::taskbar::{is_autostart_enabled, is_recovery_watchdog_present, set_autostart_enabled};
use crate::wallpaper::{apply_desktop_wallpaper, apply_wallpaper_fit, current_wallpaper_info};
use crate::dpi::pointer_monitor_metrics;
use crate::elevation::open_as_user;
use crate::system_ui_language;

use self::clips_card::ClipsControl;
use self::defaults_page::{DefaultsControl, EmojiPack};
use self::island_page::IslandControl;
use self::layout::{
    Control, GeneralState, Layout, MinimizeEffect, NavButton, Page, Popup, SliderId, WindowButton,
    switch,
};
use self::profile_io::{
    pick_export_json_path, pick_import_json_path, pick_wallpaper_image_path,
};
use self::scene::{Lights, Scene, View};
use self::search::search_settings;

const VK_F: u16 = b'F' as u16;
const MAX_SEARCH_QUERY_CHARS: usize = 64;

/// The Liquid Glass switch's springs, one switch (a `Control`) at a time.
type SwitchPhysics = mako_ui::widgets::switch::SwitchPhysics<Control>;
/// The sidebar's gliding pills, over the rows that open a `Page`.
type SidebarPhysics = mako_ui::widgets::sidebar::SidebarPhysics<Page>;
/// Damped springs behind the liquid slider knob.
type KnobPhysics = mako_ui::widgets::slider::KnobPhysics<SliderId>;
/// Back / Forward page history remembering each visited pane's scroll offset.
type PageHistory = mako_ui::widgets::state::PageHistory<(Page, f32)>;

impl SidebarRows<Page> for Layout {
    fn current(&self) -> Page {
        self.page
    }

    fn row_center(&self, page: Page) -> Option<f32> {
        self.sidebar_rows
            .iter()
            .find(|row| row.page == Some(page))
            .map(|row| row.rect.center_y())
    }
}

const PRESENT_ATTEMPTS: u8 = 3;
/// Writes to `dock.json` happen this long after the last edit when Settings saves itself.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
/// The Dock pipe briefly has no listening instance between two connections.
const SEND_RETRIES: u32 = 25;
const SEND_RETRY_DELAY: Duration = Duration::from_millis(4);

/// `%APPDATA%\MakoShell\dock.json`, the file the Dock reads and writes.
pub fn default_dock_config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MakoShell").join("dock.json")
}

/// The file a Dock started with `--config` keeps its settings in, for the apps it opens.
const DOCK_CONFIG_VAR: &str = "MAKO_DOCK_CONFIG";

/// The file the Dock this app was opened from was told to use, if it was.
pub fn chosen_dock_config() -> Option<PathBuf> {
    chosen_config(std::env::var_os(DOCK_CONFIG_VAR))
}

fn chosen_config(path: Option<std::ffi::OsString>) -> Option<PathBuf> {
    path.filter(|path| !path.is_empty()).map(PathBuf::from)
}

/// The file the Dock this app was opened from reads and writes: an app that looked elsewhere
/// would show settings the Dock does not have.
pub fn dock_config_path() -> PathBuf {
    chosen_dock_config().unwrap_or_else(default_dock_config_path)
}

/// Has the apps opened from this process use the Dock settings kept at `path`.
pub fn share_dock_config_path(path: &Path) {
    let whole = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // SAFETY: On Windows `set_var` may be called with other threads running (its documentation).
    unsafe { std::env::set_var(DOCK_CONFIG_VAR, whole) };
}

#[derive(Default)]
struct PreviewState {
    latest: Option<Appearance>,
    stop: bool,
}

/// Latest-wins delivery of live edits to the Dock on a background thread, so a slow or
/// missing Dock never stalls the Settings UI.
struct PreviewSender {
    state: Arc<(Mutex<PreviewState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl PreviewSender {
    fn start(config_path: PathBuf) -> Self {
        let state = Arc::new((Mutex::new(PreviewState::default()), Condvar::new()));
        let worker = state.clone();
        let thread = thread::Builder::new()
            .name("mako-settings-preview".into())
            .spawn(move || run_preview_sender(&worker, &config_path, &default_dock_pipe_name()))
            .ok();
        Self { state, thread }
    }

    fn send(&self, appearance: Appearance) {
        let (lock, wake) = &*self.state;
        lock.lock().unwrap().latest = Some(appearance);
        wake.notify_one();
    }
}

impl Drop for PreviewSender {
    fn drop(&mut self) {
        let (lock, wake) = &*self.state;
        lock.lock().unwrap().stop = true;
        wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_preview_sender(state: &(Mutex<PreviewState>, Condvar), config_path: &Path, pipe: &str) {
    let (lock, wake) = state;
    let mut unsaved: Option<(Appearance, Instant)> = None;
    loop {
        let (next, stop) = {
            let mut guard = lock.lock().unwrap();
            loop {
                if guard.stop || guard.latest.is_some() {
                    break;
                }
                match unsaved {
                    Some((_, due)) => {
                        let now = Instant::now();
                        if now >= due {
                            break;
                        }
                        guard = wake.wait_timeout(guard, due - now).unwrap().0;
                    }
                    None => guard = wake.wait(guard).unwrap(),
                }
            }
            (guard.latest.take(), guard.stop)
        };
        if let Some(appearance) = next {
            if deliver_to_dock(pipe, appearance) {
                unsaved = None;
            } else {
                unsaved = Some((appearance, Instant::now() + SAVE_DEBOUNCE));
            }
        }
        if let Some((appearance, due)) = unsaved
            && (stop || Instant::now() >= due)
        {
            save_appearance(config_path, appearance);
            unsaved = None;
        }
        if stop {
            return;
        }
    }
}

fn deliver_to_dock(pipe: &str, appearance: Appearance) -> bool {
    let message = FinderMessage::AppearancePreview { appearance };
    for _ in 0..SEND_RETRIES {
        match send_finder_message(pipe, &message) {
            Ok(()) => return true,
            // 2 = no listening instance right now, 231 = all instances busy.
            Err(IpcError::Io { source, .. })
                if matches!(source.raw_os_error(), Some(2) | Some(231)) =>
            {
                thread::sleep(SEND_RETRY_DELAY);
            }
            Err(_) => return false,
        }
    }
    false
}

/// Persists `appearance` into `dock.json` for when the Dock is not running.
fn save_appearance(config_path: &Path, appearance: Appearance) {
    let result = DockConfig::load_or_create(config_path).and_then(|mut config| {
        let mode = appearance.glass_mode(windows_apps_use_dark_theme());
        config.set_appearance(appearance, mode);
        config.save(config_path)
    });
    if let Err(err) = result {
        eprintln!("saving Mako Settings: {err}");
    }
}

/// The apps in `open` and `left_out`, each once: those left out first, then by name. The ones
/// `listed` already keep their places, so that none moves from under the pointer.
fn listed_apps(
    open: impl IntoIterator<Item = AppExe>,
    left_out: AppsLeftOut,
    listed: &[AppExe],
) -> Vec<AppExe> {
    let mut apps: Vec<AppExe> = open.into_iter().chain(left_out.iter()).collect();
    let place = |app: &AppExe| listed.iter().position(|old| old == app).unwrap_or(usize::MAX);
    apps.sort_by_cached_key(|app| {
        (place(app), !left_out.contains(*app), app.label().to_lowercase(), *app)
    });
    apps.dedup();
    apps
}

/// What Settings says with `appearance`'s language.
fn strings_for(appearance: &Appearance) -> &'static SettingsStrings {
    settings_strings(appearance.menu_bar.language.resolve(system_ui_language()))
}

/// Runs the Settings app on the calling thread until its window closes.
pub fn run_settings_app() -> Result<(), PortError> {
    let config_path = dock_config_path();
    let loaded_config = DockConfig::load_or_create(&config_path).unwrap_or_default();
    let appearance = loaded_config.appearance();
    let (current_wp_path, wallpaper_fit) = current_wallpaper_info();
    let initial_general = GeneralState {
        autostart: is_autostart_enabled(),
        replace_taskbar: loaded_config.replace_taskbar,
        run_as_admin: loaded_config.run_as_admin,
        tool_control: loaded_config.tool_control,
        may_be_admin: crate::elevation::is_elevated() || crate::elevation::can_elevate(),
        recovery_ready: is_recovery_watchdog_present(),
        wallpaper_fit,
        dynamic_wallpaper: loaded_config.dynamic_wallpaper,
        finder_system_default: is_finder_default_folder_handler(),
        activity_system_default: is_activity_default_task_manager(),
        media_system_default: is_media_registered_default_app(),
        finder_available: finder_exe_path().is_some(),
        activity_available: activity_exe_path().is_some(),
        media_available: media_exe_path().is_some(),
        emoji_pack: EmojiPack::now(),
    };
    let monitor = pointer_monitor_metrics();
    let area = monitor.work_area;
    let scale = monitor.dpi_scale;
    let width = ((782.0 * scale).round() as i32).min(area.width - 20);
    let height = ((720.0 * scale).round() as i32).min(area.height - 20);
    let rect = ScreenRect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let os_dark = windows_apps_use_dark_theme();
    let mut window = MakoAppWindow::create(&AppWindowConfig::settings(
        rect,
        appearance.interface.dark(os_dark),
        true,
    ))?;
    let (tx, rx) = mpsc::channel();
    let size = window.client_size_and_dpi();
    let mut app = SettingsApp::new(
        PreviewSender::start(config_path.clone()),
        rx,
        size,
        appearance,
        os_dark,
    );
    app.system_reduce_motion = system_prefers_reduced_motion();
    app.sync_motion_preference();
    app.view.general = initial_general;
    app.view.user_profile = user_profile::load_windows_user_profile();
    app.light_wallpaper = loaded_config.light_wallpaper;
    app.dark_wallpaper = loaded_config.dark_wallpaper;
    app.view.wallpaper.current_name = wallpaper_display_name(current_wp_path.as_deref());
    app.view.wallpaper.light_name =
        wallpaper_display_name(app.light_wallpaper.as_deref().map(Path::new));
    app.view.wallpaper.dark_name =
        wallpaper_display_name(app.dark_wallpaper.as_deref().map(Path::new));
    app.config_path = config_path;
    app.view.custom_icons = crate::custom_icons::names();
    app.os_side_effects = true;
    app.wake_handle = Some(window.wake_handle());
    app.wallpaper.load(window.window_rect(), window.wake_handle());
    loop {
        let server = SettingsIpcServer::start(tx.clone(), window.wake_handle());
        // A new window is drawn while hidden and shown by the event loop (with the opening
        // animation); it comes up focused.
        let opening = !window.is_visible();
        if !opening {
            window.focus_and_restore();
        }
        app.set_focused(opening || window.is_active());
        app.paint(&mut window);
        window.run_event_loop(&mut app);
        drop(server);
        if app.closing || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS {
            return Ok(());
        }
        // A lost compositor surface needs a new HWND to restore the normal redirection bitmap.
        let rect = window.window_rect();
        drop(window);
        window = MakoAppWindow::create(&AppWindowConfig::settings(rect, app.host_dark, false))?;
        app.present_failures = 0;
        app.damage = Damage::FULL;
    }
}

/// Asynchronous wallpaper picker completion message delivered to `SettingsApp`.
enum WallpaperPickResult {
    Current(PathBuf),
    Light(PathBuf),
    Dark(PathBuf),
}

/// Verified OS-level default-app states returned from background registry/UAC workers.
struct DefaultsSyncResult {
    finder_system_default: Option<bool>,
    activity_system_default: Option<bool>,
    media_system_default: Option<bool>,
}

fn wallpaper_display_name(path: Option<&Path>) -> String {
    path.and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .unwrap_or_default()
}

struct SettingsApp {
    preview: PreviewSender,
    inbox: Receiver<SettingsMessage>,
    scene: Scene,
    view: View,
    /// The pane on show.
    page: Page,
    /// Panes the toolbar's `< >` pill can return to.
    history: PageHistory,
    layout: Layout,
    /// The apps that have a switch of their own under `Window buttons`.
    window_apps: Vec<AppExe>,
    size: (u32, u32, f32),
    frame: Vec<u32>,
    damage: Damage,
    present_failures: u8,
    /// Critically-damped smooth scroll controller + auto-fading overlay scrollbar (in DIPs).
    scroller: SmoothScroller,
    /// When the scroll last stepped toward its goal, while it glides or its scrollbar fades.
    scroll_tick: Option<Instant>,
    drag: Option<Control>,
    pressed: Option<Control>,
    /// Springs behind the traffic lights (the Finder's hover, press and focus motion).
    lights_anim: ChromeAnimation,
    /// When the traffic light springs last stepped, while they move.
    lights_tick: Option<Instant>,
    host_dark: bool,
    maximized: bool,
    closing: bool,
    /// What the rows of its menus on the menu bar do.
    menu_actions: Actions<Page>,
    /// Spring physics of the liquid slider knob.
    knob: KnobPhysics,
    /// Spring physics of the Liquid Glass switch knob.
    switch: SwitchPhysics,
    /// The sidebar's gliding selection and hover pills.
    sidebar: SidebarPhysics,
    /// Gliding Liquid Glass selection pill for the Appearance glass presets segmented control.
    preset_pill: PillGlide<Control>,
    /// Pointer is hovering the sidebar search text region (shows `WinCursor::Text`).
    pointer_in_search: bool,
    /// `true` in the live app, `false` in unit tests so tests never touch Registry or file dialogs.
    os_side_effects: bool,
    /// Windows OS "Reduce Motion" (`SPI_GETCLIENTAREAANIMATION == 0`), sampled at startup.
    system_reduce_motion: bool,
    config_path: PathBuf,
    wake_handle: Option<AppWakeHandle>,
    import_tx: mpsc::Sender<Appearance>,
    import_rx: Receiver<Appearance>,
    wp_pick_tx: mpsc::Sender<WallpaperPickResult>,
    wp_pick_rx: Receiver<WallpaperPickResult>,
    defaults_tx: mpsc::Sender<DefaultsSyncResult>,
    defaults_rx: Receiver<DefaultsSyncResult>,
    /// How the download of Google's emojis goes, while one does.
    emoji_rx: Option<Receiver<EmojiPack>>,
    light_wallpaper: Option<String>,
    dark_wallpaper: Option<String>,
    wallpaper: WallpaperProbe,
}

impl SettingsApp {
    fn new(
        preview: PreviewSender,
        inbox: Receiver<SettingsMessage>,
        size: (u32, u32, f32),
        appearance: Appearance,
        os_dark: bool,
    ) -> Self {
        let (import_tx, import_rx) = mpsc::channel();
        let (wp_pick_tx, wp_pick_rx) = mpsc::channel();
        let (defaults_tx, defaults_rx) = mpsc::channel();
        let mut app = Self {
            preview,
            inbox,
            size,
            scene: Scene::new(&Win32FontSource.load_ui_fonts()),
            page: Page::default(),
            history: PageHistory::default(),
            window_apps: Vec::new(),
            layout: Layout::new(size.0, size.1, size.2, 0.0, Page::default(), strings_for(&appearance)),
            view: View {
                appearance,
                os_dark,
                dock_has_optics: true,
                general: GeneralState {
                    autostart: false,
                    replace_taskbar: false,
                    run_as_admin: false,
                    tool_control: false,
                    may_be_admin: true,
                    recovery_ready: true,
                    wallpaper_fit: shell_core::WallpaperFit::Fill,
                    dynamic_wallpaper: false,
                    finder_system_default: false,
                    activity_system_default: false,
                    media_system_default: false,
                    finder_available: true,
                    activity_available: true,
                    media_available: true,
                    emoji_pack: EmojiPack::Missing,
                },
                search: scene::SearchView {
                    field: TextField::new("", MAX_SEARCH_QUERY_CHARS),
                    ..Default::default()
                },
                ..View::default()
            },
            frame: Vec::new(),
            damage: Damage::FULL,
            present_failures: 0,
            scroller: SmoothScroller::new(),
            scroll_tick: None,
            drag: None,
            pressed: None,
            lights_anim: ChromeAnimation::from_state(&Lights::default().state),
            lights_tick: None,
            host_dark: appearance.interface.dark(os_dark),
            maximized: false,
            closing: false,
            menu_actions: Actions::default(),
            knob: KnobPhysics::default(),
            switch: SwitchPhysics::default(),
            sidebar: SidebarPhysics::default(),
            preset_pill: PillGlide::default(),
            pointer_in_search: false,
            os_side_effects: false,
            system_reduce_motion: false,
            config_path: PathBuf::new(),
            wake_handle: None,
            import_tx,
            import_rx,
            wp_pick_tx,
            wp_pick_rx,
            defaults_tx,
            defaults_rx,
            emoji_rx: None,
            light_wallpaper: None,
            dark_wallpaper: None,
            wallpaper: WallpaperProbe::default(),
        };
        app.sync_scroller_bounds();
        app.fit_popups();
        app.sync_preset_pill();
        app.sync_motion_preference();
        app
    }

    fn reduced_motion(&self) -> bool {
        self.view.appearance.reduce_motion || self.system_reduce_motion
    }

    fn sync_motion_preference(&mut self) {
        let reduced = self.reduced_motion();
        self.scroller.set_reduced_motion(reduced);
        self.view.buttons.set_reduced_motion(reduced);
        self.preset_pill.set_reduced_motion(reduced);
        self.sidebar.set_reduced_motion(reduced);
        self.knob.set_reduced_motion(reduced);
        self.switch.set_reduced_motion(reduced);
        self.lights_anim.set_reduced_motion(reduced);
        if let Some(list) = &mut self.view.list {
            list.set_reduced_motion(reduced);
        }
    }

    fn set_appearance(&mut self, appearance: Appearance) {
        if self.view.appearance != appearance {
            let chrome = self.view.appearance.accent != appearance.accent
                || self.view.appearance.interface != appearance.interface;
            let language = self.view.appearance.menu_bar.language != appearance.menu_bar.language;
            let before = std::mem::replace(&mut self.view.appearance, appearance);
            if language {
                // What an open list says is in the old language: it goes, as it is.
                self.close_list();
                self.update_layout(self.layout.scroll);
                if !self.view.search.field.is_empty() {
                    self.refresh_search_results();
                }
            } else {
                self.fit_popups();
                if let Some(list) = self.view.list.as_mut().filter(|list| list.is_open()) {
                    list.checked = self
                        .layout
                        .popup(list.id)
                        .and_then(|row| row.chosen_with(&appearance, self.view.general));
                }
            }
            if chrome || language {
                self.damage = Damage::FULL;
            } else if before.glass != appearance.glass {
                // The toolbar's pill, the knobs and the pictures are made of it.
                self.mark_pane();
            } else {
                self.mark_changed_rows(&before);
                self.mark_list();
            }
            self.sync_preset_pill();
            self.sync_motion_preference();
        }
    }

    fn mark_pane(&mut self) {
        self.damage.mark(self.layout.pane);
    }

    fn mark_sidebar(&mut self) {
        self.damage
            .mark(RectF::new(0.0, 0.0, self.layout.pane.x, self.layout.pane.height));
    }

    fn focus_search(&mut self) {
        self.close_list();
        self.set_keyboard_focus(None);
        if !self.view.search.focused {
            self.view.search.focused = true;
            self.mark_sidebar();
        }
    }

    fn unfocus_search(&mut self) {
        if self.view.search.focused {
            self.view.search.focused = false;
            self.mark_sidebar();
        }
    }

    fn refresh_search_results(&mut self) {
        self.view.search.results =
            search_settings(self.view.search.field.text(), self.layout.strings);
        self.view.search.selected = 0;
        self.view.search.hovered = None;
        if self.view.search.field.is_empty() {
            self.view.search.hovered_clear = false;
            self.view.search.pressed_clear = false;
        }
        self.mark_sidebar();
    }

    fn set_search_query(&mut self, query: String) {
        if self.view.search.field.text() == query {
            return;
        }
        self.view.search.field.set_text(&query);
        self.refresh_search_results();
    }

    fn activate_search_result(&mut self, index: usize) {
        let Some(&entry) = self.view.search.results.get(index) else {
            return;
        };
        self.view.search.field.set_text("");
        self.view.search.results.clear();
        self.view.search.focused = false;
        self.view.search.selected = 0;
        self.view.search.hovered = None;
        self.view.search.hovered_clear = false;
        self.view.search.pressed_clear = false;
        self.navigate(entry.page);
        self.sidebar.snap(&self.layout);
        self.view.sidebar = self.sidebar.motion();
        if let Some(control) = entry.control {
            self.focus_and_scroll_to(control);
        }
        self.damage = Damage::FULL;
    }

    fn focus_and_scroll_to(&mut self, control: Control) {
        let Some(&(_, rect)) = self.layout.controls.iter().find(|(id, _)| *id == control) else {
            return;
        };
        self.set_keyboard_focus(Some(control));
        let viewport = self.layout.viewport;
        let shift = if rect.y < viewport.y {
            rect.y - viewport.y - 16.0 * self.layout.scale
        } else if rect.bottom() > viewport.bottom() {
            rect.bottom() - viewport.bottom() + 16.0 * self.layout.scale
        } else {
            0.0
        };
        if shift != 0.0 {
            self.scroller.jump_to(self.layout.scroll);
            self.scroll_by(shift / self.layout.scale);
        }
    }

    /// The strip over the pane with its title and the `< >` pill, as far as it fades out.
    fn header(&self) -> RectF {
        let Layout {
            pane,
            viewport,
            scale,
            ..
        } = &self.layout;
        RectF::new(pane.x, 0.0, pane.width, viewport.y + 4.0 * scale)
    }

    fn mark_lights(&mut self) {
        let group = self.layout.lights.group_rect;
        self.damage
            .mark(RectF::new(group.x, group.y, group.width, group.height));
    }

    fn mark_in_pane_padded(&mut self, rect: RectF, pad_dip: f32) {
        let around = inflate(rect, pad_dip * self.layout.scale);
        let x = around.x.max(self.layout.pane.x);
        self.damage
            .mark(RectF::new(x, around.y, around.right() - x, around.height));
    }

    /// A part of the pane, with room for the rings, shadows and lenses around it.
    fn mark_in_pane(&mut self, rect: RectF) {
        self.mark_in_pane_padded(rect, 12.0);
    }

    fn mark_control(&mut self, control: Option<Control>) {
        if matches!(control, Some(Control::Preset(_))) {
            self.mark_in_pane_padded(self.layout.preset_track, 16.0);
            return;
        }
        let place = self
            .layout
            .controls
            .iter()
            .find(|(id, _)| Some(*id) == control);
        if let Some(&(id, rect)) = place {
            let pad = if self.is_glass_button(id) { 18.0 } else { 12.0 };
            self.mark_in_pane_padded(rect, pad);
        }
    }

    fn is_glass_button(&self, control: Control) -> bool {
        control == Control::Reset
            || self
                .layout
                .actions
                .iter()
                .any(|row| row.buttons.iter().any(|&(c, _, _)| c == control))
    }

    fn is_button_or_preset(&self, control: Control) -> bool {
        matches!(control, Control::Preset(_)) || self.is_glass_button(control)
    }

    fn sync_preset_pill(&mut self) {
        let active = self.layout.presets.iter().find_map(|&(control, rect)| {
            if let Control::Preset(preset) = control
                && preset.apply(self.view.appearance.glass) == self.view.appearance.glass
            {
                Some((control, rect))
            } else {
                None
            }
        });
        match active {
            Some((control, rect)) => self.preset_pill.aim(control, rect),
            None => {
                self.preset_pill = PillGlide::default();
                self.preset_pill.set_reduced_motion(self.reduced_motion());
            }
        }
        let motion = self.preset_pill.motion();
        if self.view.preset_pill != motion {
            self.view.preset_pill = motion;
            if self.layout.preset_track.width > 0.0 {
                self.mark_in_pane(self.layout.preset_track);
            }
        }
    }

    /// The open list, and the button it fades in over.
    fn mark_list(&mut self) {
        if let Some(list) = &self.view.list {
            let (id, region) = (list.id, list.region());
            self.mark_in_pane(region);
            self.mark_control(Some(Control::Popup(id)));
        }
    }

    /// The rows that do not show what they did with the appearance `before`.
    fn mark_changed_rows(&mut self, before: &Appearance) {
        let (now, dark) = (&self.view.appearance, self.view.os_dark);
        let layout = &self.layout;
        let switches = layout
            .toggles
            .iter()
            .filter(|row| {
                let shows = |a| row.control.toggle_state_with(a, self.view.general);
                shows(before) != shows(now)
            })
            .map(|row| row.rect);
        let sliders = layout
            .sliders
            .iter()
            .filter(|row| {
                let shows = |a| (row.id.fraction(a, dark), row.id.matters(a));
                shows(before) != shows(now)
            })
            .map(|row| row.rect);
        let popups = layout
            .popups
            .iter()
            .filter(|row| {
                let shows = |a| (row.chosen(a), row.dimmed(a));
                shows(before) != shows(now)
            })
            .map(|row| row.rect);
        let changed: Vec<RectF> = switches.chain(sliders).chain(popups).collect();
        for rect in changed {
            self.mark_in_pane(rect);
        }
    }

    /// The sidebar's rows under its pills, as `view` has them.
    fn mark_pills(&mut self) {
        let Some(row) = self.layout.sidebar_rows.first().map(|row| row.rect) else {
            return;
        };
        let motion = self.view.sidebar;
        let hover = (motion.hover_alpha > 0.0).then_some(motion.hover_y);
        for center in motion.selection_y.into_iter().chain(hover) {
            // The whole of every row that it touches: their labels change as it passes.
            self.damage.mark(RectF::new(
                0.0,
                center - row.height * 1.5 - 2.0,
                self.layout.pane.x,
                row.height * 3.0 + 4.0,
            ));
        }
    }

    fn change(&mut self, update: impl FnOnce(&mut Appearance)) {
        let mut appearance = self.view.appearance;
        update(&mut appearance);
        if appearance != self.view.appearance {
            self.preview.send(appearance);
            self.set_appearance(appearance);
        }
    }

    /// Re-reads how bright the wallpaper is behind the sidebar.
    fn sample_wallpaper(&mut self, window: &MakoAppWindow) {
        let frame = window.window_rect();
        self.wallpaper.follow(frame, window.wake_handle());
        let column = ScreenRect::new(
            frame.x,
            frame.y,
            (self.layout.pane.x as i32).min(frame.width),
            frame.height,
        );
        let luma = self.wallpaper.luminance(column);
        if luma.is_some() && luma != self.view.backdrop_luma {
            self.view.backdrop_luma = luma;
            let pane = self.layout.pane;
            self.damage.mark(RectF::new(0.0, 0.0, pane.x, pane.height));
        }
        if let Some(thumb) = self.wallpaper.thumbnail(320, 186) {
            let changed = self.view.wallpaper.preview.as_ref() != Some(&thumb);
            if changed {
                self.view.wallpaper.preview = Some(thumb);
                if self.page == Page::Wallpaper {
                    self.mark_pane();
                }
            }
        }
    }

    fn sync_dynamic_wallpaper(&self) {
        if !self.os_side_effects {
            return;
        }
        let enabled = self.view.general.dynamic_wallpaper;
        let light_path = self.light_wallpaper.clone();
        let dark_path = self.dark_wallpaper.clone();
        let config_path = self.config_path.clone();
        let _ = thread::Builder::new()
            .name("mako-settings-dyn-wp".into())
            .spawn(move || {
                let pipe = default_dock_pipe_name();
                if send_finder_message(
                    &pipe,
                    &FinderMessage::SetDynamicWallpaper {
                        enabled,
                        light_path: light_path.clone(),
                        dark_path: dark_path.clone(),
                    },
                )
                .is_err()
                    && let Ok(mut cfg) = DockConfig::load_or_create(&config_path)
                {
                    cfg.dynamic_wallpaper = enabled;
                    cfg.light_wallpaper = light_path;
                    cfg.dark_wallpaper = dark_path;
                    let _ = cfg.save(&config_path);
                }
            });
    }

    /// Processes one IPC message; returns `true` when the window should be brought forward.
    fn apply_ipc_message(&mut self, message: SettingsMessage) -> bool {
        match message {
            SettingsMessage::Focus => true,
            SettingsMessage::ShowPage { page } => {
                self.navigate(page);
                true
            }
            SettingsMessage::AppearanceChanged { appearance } => {
                self.set_appearance(appearance);
                false
            }
            SettingsMessage::CustomIconsChanged => {
                self.view.custom_icons = crate::custom_icons::names();
                if self.page == Page::DesktopDock {
                    self.mark_pane();
                }
                false
            }
            SettingsMessage::ToolControlChanged { enabled } => {
                let general = &mut self.view.general;
                if general.tool_control != enabled {
                    let control = Control::GeneralTools;
                    self.switch.begin(control, general.tool_control);
                    general.tool_control = enabled;
                    self.mark_control(Some(control));
                }
                false
            }
            // For the window to do (`handle_inbox`).
            SettingsMessage::Close => false,
        }
    }

    fn handle_inbox(&mut self, window: &MakoAppWindow) {
        self.sample_wallpaper(window);
        while let Ok(imported) = self.import_rx.try_recv() {
            self.preview.send(imported);
            self.set_appearance(imported);
        }
        while let Ok(pick) = self.wp_pick_rx.try_recv() {
            match pick {
                WallpaperPickResult::Current(path) => {
                    self.view.wallpaper.current_name = wallpaper_display_name(Some(&path));
                    self.wallpaper.load(window.window_rect(), window.wake_handle());
                    if self.page == Page::Wallpaper {
                        self.mark_pane();
                    }
                }
                WallpaperPickResult::Light(path) => {
                    self.view.wallpaper.light_name = wallpaper_display_name(Some(&path));
                    self.light_wallpaper = Some(path.to_string_lossy().into_owned());
                    self.sync_dynamic_wallpaper();
                    if self.page == Page::Wallpaper {
                        self.mark_pane();
                    }
                }
                WallpaperPickResult::Dark(path) => {
                    self.view.wallpaper.dark_name = wallpaper_display_name(Some(&path));
                    self.dark_wallpaper = Some(path.to_string_lossy().into_owned());
                    self.sync_dynamic_wallpaper();
                    if self.page == Page::Wallpaper {
                        self.mark_pane();
                    }
                }
            }
        }
        while let Ok(sync) = self.defaults_rx.try_recv() {
            let mut changed = false;
            if let Some(finder_on) = sync.finder_system_default
                && self.view.general.finder_system_default != finder_on
            {
                let ctrl = Control::Defaults(DefaultsControl::FinderSystem);
                self.switch.begin(ctrl, self.view.general.finder_system_default);
                self.view.general.finder_system_default = finder_on;
                self.mark_control(Some(ctrl));
                changed = true;
            }
            if let Some(activity_on) = sync.activity_system_default
                && self.view.general.activity_system_default != activity_on
            {
                let ctrl = Control::Defaults(DefaultsControl::ActivitySystem);
                self.switch.begin(ctrl, self.view.general.activity_system_default);
                self.view.general.activity_system_default = activity_on;
                self.mark_control(Some(ctrl));
                changed = true;
            }
            if let Some(media_on) = sync.media_system_default
                && self.view.general.media_system_default != media_on
            {
                let ctrl = Control::Defaults(DefaultsControl::MediaSystem);
                self.switch.begin(ctrl, self.view.general.media_system_default);
                self.view.general.media_system_default = media_on;
                self.mark_control(Some(ctrl));
                changed = true;
            }
            if changed && self.page == Page::Defaults {
                self.mark_pane();
            }
        }
        self.follow_emoji_pack();
        while let Ok(message) = self.inbox.try_recv() {
            if message == SettingsMessage::Close {
                window.request_close();
                continue;
            }
            if self.apply_ipc_message(message) {
                window.focus_and_restore();
                self.set_focused(window.is_active());
                self.present_failures = 0;
                self.damage = Damage::FULL;
            }
        }
    }

    /// Shows what there is of Google's emojis: their row, its button and their switch.
    fn show_emoji_pack(&mut self, now: EmojiPack) {
        if self.view.general.emoji_pack == now {
            return;
        }
        let switch = Control::Defaults(DefaultsControl::EmojiNoto);
        let was = switch.toggle_state_with(&self.view.appearance, self.view.general);
        self.view.general.emoji_pack = now;
        if self.page != Page::Defaults {
            return;
        }
        let shows = switch.toggle_state_with(&self.view.appearance, self.view.general);
        if was != shows {
            if let (Some((on, _)), Some((next, _))) = (was, shows)
                && on != next
            {
                self.switch.begin(switch, on);
            }
            self.mark_control(Some(switch));
        }
        let button = Control::Defaults(DefaultsControl::EmojiPack);
        let row = self.layout.actions.iter().find(|row| row.buttons.iter().any(|&(control, ..)| control == button));
        if let Some(rect) = row.map(|row| row.rect) {
            self.mark_in_pane(rect);
        }
        self.mark_control(Some(button));
    }

    /// Google's emojis may have come or gone with the picker since they were last looked for.
    fn refresh_emoji_pack(&mut self) {
        if !self.os_side_effects || self.emoji_rx.is_some() {
            return;
        }
        let now = EmojiPack::now();
        self.show_emoji_pack(now);
        if matches!(now, EmojiPack::Coming(_)) {
            self.watch_emoji_pack();
        }
    }

    /// Hears how the download goes until it ends, whoever asked for it.
    fn watch_emoji_pack(&mut self) {
        let (tx, rx) = mpsc::channel();
        let wake = self.wake_handle;
        let started = thread::Builder::new().name("mako-settings-emoji".into()).spawn(move || {
            let mut told = None;
            loop {
                let now = EmojiPack::now();
                if told != Some(now) {
                    told = Some(now);
                    if tx.send(now).is_err() {
                        return;
                    }
                    if let Some(wake) = wake {
                        wake.wake();
                    }
                }
                if !matches!(now, EmojiPack::Coming(_)) {
                    return;
                }
                thread::sleep(Duration::from_millis(120));
            }
        });
        self.emoji_rx = started.is_ok().then_some(rx);
    }

    fn follow_emoji_pack(&mut self) {
        let Some(rx) = &self.emoji_rx else { return };
        let Some(now) = rx.try_iter().last() else { return };
        if !matches!(now, EmojiPack::Coming(_)) {
            self.emoji_rx = None;
        }
        self.show_emoji_pack(now);
    }

    /// Downloads Google's emojis, gives that up, or deletes them, as its button says.
    fn press_emoji_pack(&mut self) {
        use crate::emoji::pack;
        match self.view.general.emoji_pack {
            EmojiPack::Missing | EmojiPack::Failed => {
                self.change(|appearance| appearance.defaults.emoji_noto = true);
                if self.os_side_effects {
                    pack::download();
                    self.watch_emoji_pack();
                }
                self.show_emoji_pack(EmojiPack::Coming(0));
            }
            EmojiPack::Coming(_) => {
                if self.os_side_effects {
                    pack::cancel();
                } else {
                    self.show_emoji_pack(EmojiPack::Missing);
                }
            }
            EmojiPack::Ready => {
                if self.os_side_effects {
                    pack::remove();
                    self.refresh_emoji_pack();
                } else {
                    self.show_emoji_pack(EmojiPack::Missing);
                }
            }
        }
    }

    /// Opens a row's list over its button: from the keyboard, or by a press at `pointer`.
    fn open_list(&mut self, id: Popup, pointer: Option<(f32, f32)>) {
        // The page holds still under an open list.
        match pointer {
            Some(_) => self.scroller.jump_to(self.layout.scroll),
            None => self.update_layout(self.scroller.target()),
        }
        let Some(row) = self.layout.popup(id) else {
            return;
        };
        let now = Instant::now();
        let mut list = self.scene.open_list(
            &self.layout,
            row,
            &self.view.appearance,
            self.view.general,
            now,
        );
        list.set_reduced_motion(self.reduced_motion());
        match pointer {
            Some((x, y)) => {
                list.press(x, y, true, now);
            }
            None => {
                list.highlight(list.checked);
            }
        }
        // One still fading out elsewhere goes at once.
        self.mark_list();
        self.view.list = Some(list);
        self.mark_list();
        self.set_hovered(None);
        self.pressed = None;
    }

    /// Fades the open list out, if there is one.
    fn close_list(&mut self) {
        if let Some(list) = &mut self.view.list {
            list.close(Instant::now());
            self.mark_list();
        }
    }

    /// Picks the choice at `index` of the open list.
    fn choose(&mut self, index: usize) {
        let control = self
            .view
            .list
            .as_ref()
            .and_then(|list| self.layout.popup(list.id))
            .and_then(|row| row.choices.get(index))
            .map(|&(control, _)| control);
        self.close_list();
        if let Some(control) = control {
            self.activate(control);
        }
    }

    fn list_is_open(&self) -> bool {
        self.view.list.as_ref().is_some_and(|list| list.is_open())
    }

    /// Input while a list is open goes to it alone, as in any menu: a press elsewhere closes it
    /// and does nothing more. Whether `event` was such input.
    fn list_event(&mut self, event: &AppWindowEvent) -> bool {
        let Some(list) = self.view.list.as_mut().filter(|list| list.is_open()) else {
            return false;
        };
        let now = Instant::now();
        let mut changed = false;
        let mut picked = Release::Keep;
        match *event {
            AppWindowEvent::MouseMove { x, y, .. } => changed = list.point_at(x, y),
            AppWindowEvent::MouseLeave => changed = list.highlight(None),
            AppWindowEvent::MouseDown { x, y, .. }
            | AppWindowEvent::DoubleClick { x, y, .. } => {
                changed = true;
                if !list.press(x, y, false, now) {
                    picked = Release::Dismiss;
                }
            }
            AppWindowEvent::MouseUp {
                x, y, button: 0, ..
            } => picked = list.release(x, y, now),
            AppWindowEvent::MouseUp { .. } | AppWindowEvent::Wheel { .. } => {}
            AppWindowEvent::KeyDown { vk, .. } => match vk {
                vk::UP => changed = list.step_highlight(false),
                vk::DOWN => changed = list.step_highlight(true),
                vk::HOME | vk::PAGE_UP => changed = list.step_to_edge(false),
                vk::END | vk::PAGE_DOWN => changed = list.step_to_edge(true),
                vk::ENTER | vk::SPACE => {
                    picked = list.highlighted().map_or(Release::Dismiss, Release::Choose);
                }
                vk::ESCAPE | vk::TAB => picked = Release::Dismiss,
                _ => {}
            },
            AppWindowEvent::Char(typed) => changed = list.type_to(typed),
            _ => return false,
        }
        if changed {
            self.mark_list();
        }
        match picked {
            Release::Keep => {}
            Release::Choose(index) => self.choose(index),
            Release::Dismiss => self.close_list(),
        }
        true
    }

    fn activate(&mut self, control: Control) {
        if let Control::Popup(id) = control {
            self.open_list(id, None);
            return;
        }
        if let Control::Open(page) = control {
            self.navigate(page);
            return;
        }
        if let Some((on, _)) = control.toggle_state_with(&self.view.appearance, self.view.general) {
            // The knob slides over from where it is drawn (keyboard flips included).
            self.switch.begin(control, on);
        }
        match control {
            Control::Clips(ClipsControl::Clear) => {
                self.clear_clips();
                return;
            }
            Control::RestoreCustomIcons => {
                if self.view.custom_icons.is_empty() {
                    return;
                }
                self.view.custom_icons.clear();
                self.mark_pane();
                if self.os_side_effects {
                    let _ = thread::Builder::new()
                        .name("mako-settings-icons".into())
                        .spawn(|| {
                            if crate::custom_icons::restore_all() {
                                crate::custom_icons::tell_dock();
                            }
                        });
                }
                return;
            }
            Control::GeneralAutostart => {
                let next = !self.view.general.autostart;
                self.view.general.autostart = next;
                self.mark_control(Some(control));
                if self.os_side_effects {
                    let _ = thread::Builder::new()
                        .name("mako-settings-autostart".into())
                        .spawn(move || {
                            let _ = set_autostart_enabled(next);
                        });
                }
                return;
            }
            Control::GeneralRunAsAdmin => {
                if !self.view.general.may_be_admin {
                    return;
                }
                let next = !self.view.general.run_as_admin;
                self.view.general.run_as_admin = next;
                self.mark_control(Some(control));
                if self.os_side_effects {
                    let config_path = self.config_path.clone();
                    let _ = thread::Builder::new()
                        .name("mako-settings-admin".into())
                        .spawn(move || {
                            let pipe = default_dock_pipe_name();
                            if send_finder_message(
                                &pipe,
                                &FinderMessage::SetRunAsAdmin { enabled: next },
                            )
                            .is_err()
                                && let Ok(mut cfg) = DockConfig::load_or_create(&config_path)
                            {
                                cfg.run_as_admin = next;
                                let _ = cfg.save(&config_path);
                            }
                        });
                }
                return;
            }
            Control::GeneralTools => {
                let next = !self.view.general.tool_control;
                self.view.general.tool_control = next;
                self.mark_control(Some(control));
                if self.os_side_effects {
                    let config_path = self.config_path.clone();
                    let _ = thread::Builder::new()
                        .name("mako-settings-tools".into())
                        .spawn(move || {
                            // A Mako that is an administrator asks the user itself, and says
                            // back what they chose (`ToolControlChanged`).
                            let message = FinderMessage::SetToolControl { enabled: next };
                            if send_finder_message(&default_dock_pipe_name(), &message).is_err()
                                && let Ok(mut cfg) = DockConfig::load_or_create(&config_path)
                            {
                                cfg.tool_control = next;
                                let _ = cfg.save(&config_path);
                            }
                        });
                }
                return;
            }
            Control::GeneralReplaceTaskbar => {
                let next = !self.view.general.replace_taskbar;
                self.view.general.replace_taskbar = next;
                self.mark_control(Some(control));
                if self.os_side_effects {
                    let config_path = self.config_path.clone();
                    let _ = thread::Builder::new()
                        .name("mako-settings-taskbar".into())
                        .spawn(move || {
                            let pipe = default_dock_pipe_name();
                            if send_finder_message(
                                &pipe,
                                &FinderMessage::SetReplaceTaskbar { enabled: next },
                            )
                            .is_err()
                                && let Ok(mut cfg) = DockConfig::load_or_create(&config_path)
                            {
                                cfg.replace_taskbar = next;
                                let _ = cfg.save(&config_path);
                            }
                        });
                }
                return;
            }
            Control::GeneralExportProfile => {
                if self.os_side_effects {
                    let appearance = self.view.appearance;
                    let _ = thread::Builder::new()
                        .name("mako-settings-export".into())
                        .spawn(move || {
                            if let Some(path) = pick_export_json_path()
                                && let Ok(json) = appearance.to_profile_json()
                            {
                                let _ = std::fs::write(path, json);
                            }
                        });
                }
                return;
            }
            Control::GeneralImportProfile => {
                if self.os_side_effects {
                    let tx = self.import_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-import".into())
                        .spawn(move || {
                            if let Some(path) = pick_import_json_path()
                                && let Ok(raw) = std::fs::read_to_string(path)
                                && let Ok(imported) = Appearance::from_profile_json(&raw)
                                && tx.send(imported).is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                }
                return;
            }
            Control::WallpaperFit(fit) => {
                if self.view.general.wallpaper_fit != fit {
                    self.view.general.wallpaper_fit = fit;
                    self.fit_popups();
                    self.mark_pane();
                    if self.os_side_effects {
                        let _ = thread::Builder::new()
                            .name("mako-settings-wp-fit".into())
                            .spawn(move || {
                                let _ = apply_wallpaper_fit(fit);
                            });
                    }
                }
                return;
            }
            Control::WallpaperDynamic => {
                self.view.general.dynamic_wallpaper = !self.view.general.dynamic_wallpaper;
                self.mark_control(Some(control));
                self.sync_dynamic_wallpaper();
                return;
            }
            Control::WallpaperBrowse => {
                if self.os_side_effects {
                    let tx = self.wp_pick_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-wp-browse".into())
                        .spawn(move || {
                            if let Some(path) = pick_wallpaper_image_path()
                                && apply_desktop_wallpaper(&path).is_ok()
                                && tx.send(WallpaperPickResult::Current(path)).is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                }
                return;
            }
            Control::Island(IslandControl::AllowNotices) => {
                if self.os_side_effects {
                    let _ = thread::Builder::new()
                        .name("mako-settings-privacy".into())
                        .spawn(|| open_as_user("ms-settings:privacy-notifications", ""));
                }
                return;
            }
            Control::WallpaperPickLight => {
                if self.os_side_effects {
                    let tx = self.wp_pick_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-wp-light".into())
                        .spawn(move || {
                            if let Some(path) = pick_wallpaper_image_path()
                                && tx.send(WallpaperPickResult::Light(path)).is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                }
                return;
            }
            Control::WallpaperPickDark => {
                if self.os_side_effects {
                    let tx = self.wp_pick_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-wp-dark".into())
                        .spawn(move || {
                            if let Some(path) = pick_wallpaper_image_path()
                                && tx.send(WallpaperPickResult::Dark(path)).is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                }
                return;
            }
            Control::Defaults(DefaultsControl::FinderSystem) => {
                if !self.view.general.finder_available && !self.view.general.finder_system_default {
                    self.switch.cancel();
                    return;
                }
                let next = !self.view.general.finder_system_default;
                self.view.general.finder_system_default = next;
                self.mark_control(Some(control));
                if self.os_side_effects {
                    let tx = self.defaults_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-finder-default".into())
                        .spawn(move || {
                            let _ = set_finder_default_folder_handler(next);
                            let actual = is_finder_default_folder_handler();
                            if tx
                                .send(DefaultsSyncResult {
                                    finder_system_default: Some(actual),
                                    activity_system_default: None,
                                    media_system_default: None,
                                })
                                .is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                }
                return;
            }
            Control::Defaults(DefaultsControl::ActivitySystem) => {
                if !self.view.general.activity_available
                    && !self.view.general.activity_system_default
                {
                    self.switch.cancel();
                    return;
                }
                let next = !self.view.general.activity_system_default;
                self.view.general.activity_system_default = next;
                self.mark_control(Some(control));
                if self.os_side_effects {
                    let tx = self.defaults_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-taskmgr-default".into())
                        .spawn(move || {
                            let _ = set_activity_default_task_manager(next);
                            let actual = is_activity_default_task_manager();
                            if tx
                                .send(DefaultsSyncResult {
                                    finder_system_default: None,
                                    activity_system_default: Some(actual),
                                    media_system_default: None,
                                })
                                .is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                }
                return;
            }
            Control::Defaults(DefaultsControl::MediaSystem) => {
                if !self.view.general.media_available && !self.view.general.media_system_default {
                    self.switch.cancel();
                    return;
                }
                let next = !self.view.general.media_system_default;
                self.view.general.media_system_default = next;
                self.mark_control(Some(control));
                if self.os_side_effects {
                    let tx = self.defaults_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-media-default".into())
                        .spawn(move || {
                            let _ = set_media_registered_default_app(next);
                            let actual = is_media_registered_default_app();
                            if tx
                                .send(DefaultsSyncResult {
                                    finder_system_default: None,
                                    activity_system_default: None,
                                    media_system_default: Some(actual),
                                })
                                .is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                }
                return;
            }
            Control::Defaults(DefaultsControl::EmojiPack) => {
                self.press_emoji_pack();
                return;
            }
            Control::Defaults(DefaultsControl::EmojiNoto) if self.view.general.emoji_pack != EmojiPack::Ready => {
                self.switch.cancel();
                return;
            }
            Control::Defaults(DefaultsControl::RestoreWindows) => {
                self.change(|appearance| {
                    appearance.defaults = appearance.defaults.windows_defaults();
                    appearance.clipboard.win_v = false;
                });
                if self.os_side_effects {
                    let tx = self.defaults_tx.clone();
                    let wake = self.wake_handle;
                    let _ = thread::Builder::new()
                        .name("mako-settings-restore-defaults".into())
                        .spawn(move || {
                            let _ = restore_all_windows_default_apps();
                            if tx
                                .send(DefaultsSyncResult {
                                    finder_system_default: Some(is_finder_default_folder_handler()),
                                    activity_system_default: Some(is_activity_default_task_manager()),
                                    media_system_default: Some(is_media_registered_default_app()),
                                })
                                .is_ok()
                                && let Some(w) = wake
                            {
                                w.wake();
                            }
                        });
                } else {
                    self.view.general.finder_system_default = false;
                    self.view.general.activity_system_default = false;
                    self.view.general.media_system_default = false;
                    self.mark_pane();
                }
                return;
            }
            _ => {}
        }
        self.change(|appearance| match control {
            Control::GeneralAutostart
            | Control::GeneralReplaceTaskbar
            | Control::GeneralRunAsAdmin
            | Control::GeneralTools
            | Control::GeneralExportProfile
            | Control::GeneralImportProfile
            | Control::WallpaperBrowse
            | Control::WallpaperFit(_)
            | Control::WallpaperDynamic
            | Control::WallpaperPickLight
            | Control::WallpaperPickDark
            | Control::RestoreCustomIcons
            | Control::Open(_) => {}
            Control::Interface(value) => appearance.interface = value,
            Control::Accent(value) => appearance.accent = value,
            Control::Mode(value) => appearance.glass.style = value,
            Control::Tint(value) => appearance.glass.tint_color = value,
            Control::Preset(value) => appearance.glass = value.apply(appearance.glass),
            Control::Reset => appearance.glass = GlassProfile::default(),
            Control::Slider(_) | Control::Popup(_) | Control::Unavailable(_) => {}
            Control::ToggleAnimations => {
                appearance.animations.enabled = !appearance.animations.enabled;
            }
            Control::ToggleReduceMotion => {
                appearance.reduce_motion = !appearance.reduce_motion;
            }
            Control::Minimize(effect) => {
                appearance.animations.genie_minimize = effect == MinimizeEffect::Genie;
            }
            Control::ToggleLaunchBounce => {
                appearance.dock.animate_launch = !appearance.dock.animate_launch;
            }
            Control::ToggleIndicators => {
                appearance.dock.show_indicators = !appearance.dock.show_indicators;
            }
            Control::ToggleAppIcons => appearance.dock.app_icons = !appearance.dock.app_icons,
            Control::ToggleRecents => {
                appearance.dock.show_recents = !appearance.dock.show_recents;
            }
            Control::ToggleMinimizeIntoIcon => {
                appearance.dock.minimize_into_app_icon = !appearance.dock.minimize_into_app_icon;
            }
            Control::ToggleTopScale => {
                appearance.animations.top_scale_transitions =
                    !appearance.animations.top_scale_transitions;
            }
            Control::ToggleSystemHud => {
                appearance.dock.show_system_hud = !appearance.dock.show_system_hud;
            }
            Control::ToggleMediaHud => {
                appearance.dock.show_media_hud = !appearance.dock.show_media_hud;
            }
            Control::ToggleWindowSwitcher => {
                appearance.dock.show_window_switcher = !appearance.dock.show_window_switcher;
            }
            Control::ToggleLauncherKey => {
                appearance.dock.launcher_key = !appearance.dock.launcher_key;
            }
            Control::ToggleLauncherBlur => {
                appearance.launcher.blur_dynamic = !appearance.launcher.blur_dynamic;
            }
            Control::ToggleLauncherAround => {
                appearance.launcher.blur_around = !appearance.launcher.blur_around;
            }
            Control::ToggleLauncherPower => {
                appearance.launcher.show_power = !appearance.launcher.show_power;
            }
            Control::ToggleLauncherIcon => {
                appearance.dock.launcher_icon = !appearance.dock.launcher_icon;
            }
            Control::ToggleLauncherMostUsed => appearance.launcher.toggle_most_used(),
            Control::ToggleLauncherRecentFiles => appearance.launcher.toggle_recent_files(),
            Control::ToggleLauncherColumn => {
                appearance.launcher.show_column = !appearance.launcher.show_column;
            }
            Control::LauncherStyle(style) => appearance.launcher.style = style,
            Control::LauncherSize(size) => appearance.launcher.size = size,
            Control::LauncherTab(at, tab) => appearance.launcher.put_tab(usize::from(at), tab),
            Control::LauncherCard(at, card) => appearance.launcher.put_card(usize::from(at), card),
            Control::ResetLauncher => appearance.launcher = LauncherPreferences::default(),
            Control::ToggleWindowButtons => {
                let buttons = &mut appearance.window_buttons;
                buttons.on_the_left = !buttons.on_the_left;
            }
            Control::WindowButtonsIn(app) => {
                let left_out = &mut appearance.window_buttons.left_out;
                left_out.set(app, !left_out.contains(app));
            }
            Control::ToggleWindowTiling => {
                appearance.dock.show_window_tiling = !appearance.dock.show_window_tiling;
            }
            Control::DockPosition(position) => appearance.dock.position = position,
            Control::DockHide(mode) => appearance.dock.hide_mode = mode,
            Control::DockDisplays(displays) => appearance.dock.displays = displays,
            Control::DockApps(scope) => appearance.dock.apps_scope = scope,
            Control::DockEdgeLight(light) => appearance.dock.edge.light = light,
            Control::ResetDockEdge => appearance.dock.edge = DockEdge::default(),
            Control::MenuBarShow => appearance.menu_bar.enabled = !appearance.menu_bar.enabled,
            Control::MenuBarHide(mode) => appearance.menu_bar.set_hide_mode(mode),
            Control::MenuBarDisplays(all) => appearance.menu_bar.multi_monitor = all,
            Control::MenuBarStyle(style) => appearance.menu_bar.look.style = style,
            Control::MenuBarShape(shape) => appearance.menu_bar.look.shape = shape,
            Control::MenuBarBackground(when) => appearance.menu_bar.look.background = when,
            Control::MenuBarTint(tint) => appearance.menu_bar.look.tint = tint,
            Control::MenuBarTone(tone) => appearance.menu_bar.look.tone = tone,
            Control::MenuBarBattery(mode) => appearance.menu_bar.show_battery = mode,
            Control::MenuBarBatteryPercentage => {
                appearance.menu_bar.show_battery_percentage =
                    !appearance.menu_bar.show_battery_percentage;
            }
            Control::MenuBarTray(mode) => appearance.menu_bar.show_tray = mode,
            Control::MenuBarClock(format) => appearance.menu_bar.clock_24h = format,
            Control::MenuBarLiveTimer => {
                appearance.menu_bar.show_live_timer = !appearance.menu_bar.show_live_timer;
            }
            Control::MenuBarNextEvent(mode) => appearance.menu_bar.show_next_event = mode,
            Control::MenuBarNowPlaying => {
                appearance.menu_bar.show_now_playing = !appearance.menu_bar.show_now_playing;
            }
            Control::Language(language) => appearance.menu_bar.language = language,
            Control::Desktop(control) => control.activate(&mut appearance.desktop),
            Control::Defaults(control) => {
                control.toggle_runtime(&mut appearance.defaults);
            }
            Control::Clips(control) => control.activate(&mut appearance.clipboard),
            Control::Island(control) => control.activate(&mut appearance.island),
            Control::Mission(control) => control.activate(&mut appearance.mission_control),
            Control::Windows(control) => control.activate(&mut appearance.windows),
            Control::SpotlightHotkey => {
                appearance.menu_bar.search_hotkey_enabled =
                    !appearance.menu_bar.search_hotkey_enabled;
            }
            Control::SpotlightShortcut(hotkey) => {
                appearance.menu_bar.spotlight_hotkey = hotkey;
            }
            Control::SpotlightQuickActions => {
                appearance.menu_bar.spotlight_quick_actions =
                    !appearance.menu_bar.spotlight_quick_actions;
            }
            Control::SpotlightOpenWindows => {
                appearance.menu_bar.spotlight_open_windows =
                    !appearance.menu_bar.spotlight_open_windows;
            }
            Control::SpotlightClipboardHistory => {
                appearance.menu_bar.spotlight_clipboard_history =
                    !appearance.menu_bar.spotlight_clipboard_history;
            }
        });
    }

    fn drag_to(&mut self, control: Control, x: f32) {
        if let Control::Slider(slider) = control
            && let Some(&(_, row)) = self.layout.controls.iter().find(|(id, _)| *id == control)
        {
            let track = self.layout.slider_track(row);
            self.knob.track_pointer(Instant::now(), x);
            self.change(|a| slider.set_fraction(a, (x - track.x) / track.width));
        }
    }

    /// Opens another pane from the sidebar, from its top; the one on show joins history.
    /// Empties the clipboard history, but for what is pinned.
    fn clear_clips(&mut self) {
        let rules = self.view.appearance.clipboard;
        if !rules.win_v {
            return;
        }
        self.view.clips_cleared = true;
        self.mark_pane();
        if self.os_side_effects {
            let _ = thread::Builder::new().name("mako-settings-clips".into()).spawn(move || {
                // The Dock has it; without one there is only what is in the file.
                let message = FinderMessage::ClearClipboard;
                if send_finder_message(&default_dock_pipe_name(), &message).is_err() {
                    crate::clipboard::clear_on_disk(rules);
                }
            });
        }
    }

    fn navigate(&mut self, page: Page) {
        if self.page == page {
            return;
        }
        self.history.visit((self.page, self.scroller.target()));
        self.show_page(page, 0.0);
    }

    /// The toolbar's Back / Forward: returns to a pane where it was left.
    fn go(&mut self, direction: NavButton) {
        let current = (self.page, self.scroller.target());
        if let Some((page, scroll)) = self.history.step(direction, current) {
            self.show_page(page, scroll);
        }
    }

    fn show_page(&mut self, page: Page, scroll: f32) {
        if self.os_side_effects && page == Page::DesktopDock {
            // The Dock may have given apps icons since this was last read.
            self.view.custom_icons = crate::custom_icons::names();
        }
        if page == Page::Defaults {
            self.refresh_emoji_pack();
        }
        self.view.clips_cleared = false;
        self.page = page;
        self.drag = None;
        self.pressed = None;
        self.view.pressed = None;
        self.view.hovered = None;
        self.view.keyboard_focus = None;
        self.view.list = None;
        self.view.slider_motion = None;
        self.view.switch_motion = None;
        self.knob = KnobPhysics::default();
        self.switch = SwitchPhysics::default();
        self.view.buttons = ButtonPhysics::default();
        self.preset_pill = PillGlide::default();
        self.sync_motion_preference();
        // Put in order anew.
        self.window_apps.clear();
        self.refresh_window_apps();
        self.update_layout(scroll);
        self.sync_preset_pill();
        self.scroller.jump_to(self.layout.scroll);
        self.scroller.scrollbar_alpha = 0.0;
        self.view.scrollbar_alpha = 0.0;
        self.scroll_tick = None;
        self.sync_nav();
        self.damage = Damage::FULL;
    }

    /// Mirrors history onto the pill: which halves are live.
    fn sync_nav(&mut self) {
        let nav = &mut self.view.nav;
        let before = *nav;
        nav.can_back = self.history.can(NavButton::Back);
        nav.can_forward = self.history.can(NavButton::Forward);
        if *nav != before {
            self.damage.mark(self.header());
        }
    }

    /// The pointer is over `control`, or over nothing.
    fn set_hovered(&mut self, control: Option<Control>) {
        let hover_btn = control.filter(|&c| self.is_button_or_preset(c));
        let btn_changed = self.view.buttons.set_hovered(hover_btn);
        let before = std::mem::replace(&mut self.view.hovered, control);
        if before != control || btn_changed {
            self.mark_control(before);
            self.mark_control(control);
        }
    }

    /// The keyboard is on `control`, or on nothing.
    fn set_keyboard_focus(&mut self, control: Option<Control>) {
        let before = std::mem::replace(&mut self.view.keyboard_focus, control);
        if before != control {
            self.mark_control(before);
            self.mark_control(control);
        }
    }

    /// Pointer over the pill: hover and press follow it like any toolbar button.
    fn set_nav_pointer(&mut self, hovered: Option<NavButton>, pressed: Option<NavButton>) {
        let nav = &mut self.view.nav;
        if nav.hovered != hovered || nav.pressed != pressed {
            nav.hovered = hovered;
            nav.pressed = pressed;
            self.damage.mark(self.header());
        }
    }

    fn mark_scrollbar(&mut self) {
        let s = self.layout.scale;
        self.damage.mark(RectF::new(
            self.layout.pane.right() - 14.0 * s,
            self.layout.viewport.y,
            14.0 * s,
            self.layout.viewport.height,
        ));
    }

    fn sync_scroller_bounds(&mut self) {
        let vp_dips = (self.layout.viewport.height / self.layout.scale.max(0.5)).max(1.0);
        self.scroller
            .set_bounds(vp_dips + self.layout.max_scroll, vp_dips);
    }

    fn scroll_by(&mut self, amount: f32) {
        if amount.abs() < 1e-4 {
            return;
        }
        if !self.scroller.is_animating() {
            // A glide starting from rest times its first step afresh.
            self.scroll_tick = None;
        }
        let before_alpha = self.view.scrollbar_alpha;
        self.sync_scroller_bounds();
        self.scroller.scroll_by(amount);
        self.view.scrollbar_alpha = self.scroller.scrollbar_alpha;
        if (self.view.scrollbar_alpha - before_alpha).abs() > 1e-4 {
            self.mark_scrollbar();
        }
        if self.scroller.reduced_motion() {
            self.update_layout(self.scroller.offset());
            self.mark_pane();
        }
    }

    fn update_layout(&mut self, scroll: f32) {
        let (w, h, dpi) = self.size;
        self.layout = Layout::with_apps(
            w,
            h,
            dpi,
            scroll,
            self.page,
            strings_for(&self.view.appearance),
            &self.window_apps,
        );
        self.sync_scroller_bounds();
        self.fit_popups();
        self.sync_preset_pill();
    }

    fn fit_popups(&mut self) {
        self.scene
            .fit_popups(&mut self.layout, &self.view.appearance, self.view.general);
    }

    /// Lists the apps that have a window now, and those that were left out, on the page with a
    /// switch for each.
    fn refresh_window_apps(&mut self) {
        if !self.os_side_effects || self.page != Page::WindowButtons {
            return;
        }
        let left_out = self.view.appearance.window_buttons.left_out;
        let apps = listed_apps(crate::title_strip::open_apps(), left_out, &self.window_apps);
        if apps != self.window_apps {
            self.window_apps = apps;
            self.update_layout(self.layout.scroll);
            self.damage = Damage::FULL;
        }
    }

    fn set_focused(&mut self, focused: bool) {
        self.view.focused = focused;
        if focused {
            self.refresh_window_apps();
            self.refresh_emoji_pack();
        }
        let changed = self.view.lights.state.on_focus_changed(focused);
        self.lights_changed(changed);
    }

    /// Retargets the traffic light springs after their state changed.
    fn lights_changed(&mut self, changed: bool) {
        if changed {
            self.lights_anim.sync_targets(&self.view.lights.state);
            self.view.lights.anim = self.lights_anim.snapshot();
            self.mark_lights();
        }
    }

    /// Advances the springs to now; marks what moves.
    fn step_motion(&mut self) {
        let now = Instant::now();
        let dt = self
            .lights_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(0.05));
        if self.lights_anim.step(dt) {
            self.view.lights.anim = self.lights_anim.snapshot();
            self.mark_lights();
        }
        self.lights_tick = self.lights_anim.is_animating().then_some(now);
        let dragging = match self.drag {
            Some(Control::Slider(slider)) => Some(slider),
            _ => None,
        };
        let moved = self.knob.step(Instant::now(), dragging, self.layout.scale);
        let before = std::mem::replace(&mut self.view.slider_motion, self.knob.motion());
        if moved || before != self.view.slider_motion {
            for motion in [before, self.view.slider_motion].into_iter().flatten() {
                self.mark_control(Some(Control::Slider(motion.id)));
            }
        }
        let on = self
            .switch
            .control
            .and_then(|control| control.toggle_state_with(&self.view.appearance, self.view.general))
            .map(|(on, _)| on);
        let moved = self.switch.step(now, on);
        let before = std::mem::replace(&mut self.view.switch_motion, self.switch.motion());
        if moved || before != self.view.switch_motion {
            for motion in [before, self.view.switch_motion].into_iter().flatten() {
                self.mark_control(Some(motion.control));
            }
        }
        self.sidebar.step(now, &self.layout);
        if self.view.sidebar != self.sidebar.motion() {
            self.mark_pills();
            self.view.sidebar = self.sidebar.motion();
            self.mark_pills();
        }
        if let Some(list) = &mut self.view.list {
            let (changed, gone) = (list.step(now), list.is_gone());
            if changed || gone {
                self.mark_list();
            }
            if gone {
                self.view.list = None;
            }
        }
        if self.view.buttons.is_moving() {
            let keys: Vec<Control> = self.view.buttons.moving().collect();
            self.view.buttons.step(now);
            for key in keys {
                self.mark_control(Some(key));
            }
        }
        if self.preset_pill.is_moving() {
            self.preset_pill.step(now);
            self.view.preset_pill = self.preset_pill.motion();
            if self.layout.preset_track.width > 0.0 {
                self.mark_in_pane(self.layout.preset_track);
            }
        }
        if self.scroller.is_animating() {
            let dt = self
                .scroll_tick
                .map_or(1.0 / 60.0, |then| now.duration_since(then).as_secs_f32().min(0.05));
            let before_off = self.scroller.offset();
            let before_alpha = self.view.scrollbar_alpha;
            self.scroller.step(dt);
            self.view.scrollbar_alpha = self.scroller.scrollbar_alpha;
            if (self.scroller.offset() - before_off).abs() > 1e-4 {
                self.update_layout(self.scroller.offset());
                self.mark_pane();
            } else if (self.view.scrollbar_alpha - before_alpha).abs() > 1e-4 {
                self.mark_scrollbar();
            }
            self.scroll_tick = self.scroller.is_animating().then_some(now);
        } else {
            self.scroll_tick = None;
            if (self.view.scrollbar_alpha - self.scroller.scrollbar_alpha).abs() > 1e-4 {
                self.view.scrollbar_alpha = self.scroller.scrollbar_alpha;
                self.mark_scrollbar();
            }
        }
    }

    fn needs_frame(&self, minimized: bool) -> bool {
        !self.closing
            && !minimized
            && (self.knob.is_moving()
                || self.switch.is_moving()
                || self.sidebar.is_moving(&self.layout)
                || self.view.buttons.is_moving()
                || self.preset_pill.is_moving()
                || self.lights_anim.is_animating()
                || self.scroller.is_animating()
                || self.view.list.as_ref().is_some_and(|list| list.is_moving())
                || self.needs_paint())
    }

    fn needs_paint(&self) -> bool {
        self.present_failures < PRESENT_ATTEMPTS && self.damage.is_dirty()
    }

    fn select_next_control(&mut self, reverse: bool) {
        let n = self.layout.controls.len();
        if n == 0 {
            return;
        }
        let current = self.view.keyboard_focus.and_then(|id| {
            self.layout
                .controls
                .iter()
                .position(|(control, _)| *control == id)
        });
        let index = match current {
            Some(i) if reverse => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if reverse => n - 1,
            None => 0,
        };
        let (id, rect) = self.layout.controls[index];
        self.set_keyboard_focus(Some(id));
        let viewport = self.layout.viewport;
        let shift = if rect.y < viewport.y {
            rect.y - viewport.y - 4.0
        } else if rect.bottom() > viewport.bottom() {
            rect.bottom() - viewport.bottom() + 4.0
        } else {
            0.0
        };
        if shift.abs() > 0.5 {
            self.scroller.jump_to(self.layout.scroll);
            self.scroll_by(shift / self.layout.scale);
        }
    }

    fn close(&mut self, window: &MakoAppWindow) {
        self.closing = true;
        self.drag = None;
        self.pressed = None;
        window.request_close();
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        let size = window.client_size_and_dpi();
        if self.size != size {
            self.size = size;
            // An open list was placed in the old size.
            self.view.list = None;
            self.update_layout(self.layout.scroll);
            self.sidebar.snap(&self.layout);
            self.view.sidebar = self.sidebar.motion();
            self.damage = Damage::FULL;
        }
        if self.closing || window.is_minimized() {
            return;
        }
        let dark = self.view.appearance.interface.dark(self.view.os_dark);
        window.set_glass(self.view.appearance.glass, dark);
        let rects = self.draw_frame(window.has_glass_backdrop());
        if rects.is_empty() {
            return;
        }
        if self.host_dark != dark {
            window.set_dark_mode(dark);
            self.host_dark = dark;
        }
        let (w, h, _) = self.size;
        window.set_glass_width(self.layout.pane.x);
        match window.present_rects(w, h, &self.frame, &rects) {
            Ok(()) => self.present_failures = 0,
            Err(err) => {
                self.damage = Damage::FULL;
                self.present_failures += 1;
                if self.present_failures == PRESENT_ATTEMPTS {
                    eprintln!("presenting Mako Settings: {err}");
                    if window.has_glass_backdrop() {
                        window.request_close();
                    }
                }
            }
        }
    }

    /// Brings what moves to now and draws what changed into `frame`; the rectangles it drew.
    fn draw_frame(&mut self, backdrop: bool) -> Vec<ScreenRect> {
        self.step_motion();
        let (w, h, _) = self.size;
        let (w, h) = (w as usize, h as usize);
        let mut glass = vec![self.header()];
        if self.layout.preset_track.width > 0.0 {
            glass.push(inflate(self.layout.preset_track, 16.0 * self.layout.scale));
        }
        for &(control, rect) in &self.layout.presets {
            if control == Control::Reset {
                glass.push(inflate(rect, 18.0 * self.layout.scale));
            }
        }
        for row in &self.layout.actions {
            for &(_, _, rect) in &row.buttons {
                glass.push(inflate(rect, 18.0 * self.layout.scale));
            }
        }
        glass.extend(self.view.list.as_ref().map(|list| {
            let (region, pane) = (list.region(), self.layout.pane);
            let x = region.x.max(pane.x);
            RectF::new(x, region.y, region.right() - x, region.height)
        }));
        let rects = std::mem::take(&mut self.damage).rects((w as i32, h as i32), &glass);
        self.frame.resize(w * h, 0);
        for &rect in &rects {
            self.scene.draw(
                &mut Canvas::new(&mut self.frame, w, h),
                &self.layout,
                &self.view,
                backdrop,
                rect,
            );
        }
        rects
    }

    /// The pointer moved to (`x`, `y`): what is under it lights up, and what it holds follows.
    fn pointer_moved(&mut self, x: f32, y: f32, alt: bool) {
        self.set_hovered(self.layout.hit(x, y));
        let pressed = self.view.nav.pressed;
        self.set_nav_pointer(self.layout.nav_at(x, y), pressed);

        let has_query = !self.view.search.field.is_empty();
        let over_clear = !self.layout.compact
            && has_query
            && self.layout.search_clear_rect().contains(x, y);
        let over_search = !self.layout.compact && self.layout.search.contains(x, y);
        self.pointer_in_search = over_search && !over_clear;
        if self.view.search.hovered_clear != over_clear {
            self.view.search.hovered_clear = over_clear;
            self.mark_sidebar();
        }
        if !self.layout.compact && has_query {
            let hit_res = self
                .layout
                .search_result_at(self.view.search.results.len(), x, y);
            if self.view.search.hovered != hit_res {
                self.view.search.hovered = hit_res;
                self.mark_sidebar();
            }
            self.sidebar.set_hovered(None);
        } else {
            self.sidebar.set_hovered(self.layout.page_at(x, y));
        }

        let lights = &mut self.view.lights.state;
        let changed = lights.on_pointer_move(&self.layout.lights, x, y) | lights.on_alt_changed(alt);
        self.lights_changed(changed);
        if let Some(drag) = self.drag {
            self.drag_to(drag, x);
        }
        let travel = switch::TRAVEL * self.layout.scale;
        if self.switch.drag(x, travel, self.layout.scale) {
            self.mark_control(self.switch.control);
        }
    }
    fn is_drag_area(&self, x: f32, y: f32) -> bool {
        // A press on the title bar with a list open only closes the list.
        !self.list_is_open()
            && x >= self.layout.sidebar.right()
            && y < self.layout.viewport.y
            && !self.layout.nav_pill.contains(x, y)
    }
}

impl AppWindowHandler for SettingsApp {
    fn menus(&mut self) -> Vec<AppMenu> {
        self.app_menus()
    }

    fn menu_command(&mut self, window: &mut MakoAppWindow, command: u32) {
        if let Some(page) = self.menu_actions.get(command) {
            self.unfocus_search();
            self.navigate(page);
        }
        window.set_animating(self.needs_frame(window.is_minimized()));
    }

    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        let light = self.layout.window_button(x, y).map(|button| match button {
            WindowButton::Close => TrafficLightKind::Close,
            WindowButton::Minimize => TrafficLightKind::Minimize,
            WindowButton::Maximize => TrafficLightKind::Maximize,
        });
        standard_chrome_hit_test(
            self.size.0 as f32,
            self.size.1 as f32,
            self.layout.scale,
            true,
            self.maximized,
            x,
            y,
            light,
            self.is_drag_area(x, y),
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        if self.pointer_in_search {
            WinCursor::Text
        } else {
            WinCursor::Arrow
        }
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        if self.list_event(&event) {
            window.set_animating(self.needs_frame(window.is_minimized()));
            return;
        }
        match event {
            AppWindowEvent::MouseMove { x, y, mods } => self.pointer_moved(x, y, mods.alt),
            AppWindowEvent::MouseLeave => {
                self.set_hovered(None);
                self.set_nav_pointer(None, None);
                self.sidebar.set_hovered(None);
                self.pointer_in_search = false;
                if self.view.search.hovered.take().is_some()
                    || self.view.search.hovered_clear
                    || self.view.search.pressed_clear
                {
                    self.view.search.hovered_clear = false;
                    self.view.search.pressed_clear = false;
                    self.mark_sidebar();
                }
                let changed = self.view.lights.state.on_pointer_leave();
                self.lights_changed(changed);
            }
            AppWindowEvent::DoubleClick { x, y, .. }
                if !self.layout.compact && self.layout.search.contains(x, y) =>
            {
                self.focus_search();
                self.view.search.field.select_all();
                self.mark_sidebar();
            }
            AppWindowEvent::MouseDown {
                x, y, button: 0, mods,
            } => {
                // Sidebar search capsule and live search results take priority in the sidebar.
                if !self.layout.compact && self.layout.search.contains(x, y) {
                    if !self.view.search.field.is_empty()
                        && self.layout.search_clear_rect().contains(x, y)
                    {
                        self.view.search.pressed_clear = true;
                        self.set_search_query(String::new());
                        self.focus_search();
                    } else {
                        self.focus_search();
                        let style = FieldStyle {
                            face: mako_ui::text::FontFace::Regular,
                            size_px: (mako_ui::tokens::Typography::CAPTION * self.layout.scale)
                                .round(),
                            text: 0,
                            placeholder: 0,
                            selection: 0,
                            caret: 0,
                        };
                        let text_rect = self
                            .layout
                            .search_text_rect(!self.view.search.field.is_empty());
                        let idx = self.view.search.field.index_at(
                            &mut self.scene.text,
                            text_rect,
                            x,
                            &style,
                        );
                        self.view.search.field.move_to(idx, mods.shift);
                        self.mark_sidebar();
                    }
                    window.set_animating(self.needs_frame(window.is_minimized()));
                    return;
                }
                if !self.layout.compact && !self.view.search.field.is_empty() {
                    if let Some(idx) = self
                        .layout
                        .search_result_at(self.view.search.results.len(), x, y)
                    {
                        self.activate_search_result(idx);
                        window.set_animating(self.needs_frame(window.is_minimized()));
                        return;
                    }
                    // Clicking outside the search area dismisses focus cleanly.
                    self.unfocus_search();
                } else {
                    self.unfocus_search();
                    // The sidebar selects on press, as on macOS.
                    if let Some(page) = self.layout.page_at(x, y) {
                        self.navigate(page);
                    }
                }
                let nav = self.layout.nav_at(x, y);
                self.set_nav_pointer(nav, nav.filter(|&button| self.view.nav.enabled(button)));
                self.pressed = self.layout.hit(x, y);
                let press_btn = self.pressed.filter(|&c| self.is_glass_button(c));
                if self.view.buttons.set_pressed(press_btn) {
                    self.mark_control(press_btn);
                }
                if self
                    .preset_pill
                    .set_held(matches!(self.pressed, Some(Control::Preset(_))))
                {
                    self.mark_in_pane(self.layout.preset_track);
                }
                if self.view.pressed != self.pressed {
                    let prev = std::mem::replace(&mut self.view.pressed, self.pressed);
                    self.mark_control(prev);
                    self.mark_control(self.view.pressed);
                }
                let changed = self.view.lights.state.on_pointer_down(&self.layout.lights, x, y);
                self.lights_changed(changed);
                self.set_keyboard_focus(None);
                // A menu opens on the press, and can be dragged through until the release.
                if let Some(Control::Popup(id)) = self.pressed {
                    window.capture_pointer();
                    self.open_list(id, Some((x, y)));
                }
                if let Some(control) = self.pressed
                    && let Some((on, _)) =
                        control.toggle_state_with(&self.view.appearance, self.view.general)
                    && let Some(&(_, row)) =
                        self.layout.controls.iter().find(|(id, _)| *id == control)
                {
                    // Pressed on the knob's track it can be dragged across, as on iOS.
                    let grip = inflate(self.layout.switch_rect(row), 6.0 * self.layout.scale);
                    let grab = grip.contains(x, y).then_some(x);
                    if grab.is_some() {
                        window.capture_pointer();
                    }
                    self.switch.press(control, on, grab);
                    self.mark_control(Some(control));
                }
                if let Some(control @ Control::Slider(_)) = self.pressed {
                    let row = self
                        .layout
                        .controls
                        .iter()
                        .find(|(id, _)| *id == control)
                        .unwrap()
                        .1;
                    let rail = self.layout.slider_track(row);
                    if x >= rail.x - 7.0 * self.layout.scale
                        && x <= rail.right() + 7.0 * self.layout.scale
                    {
                        self.scroller.jump_to(self.layout.scroll);
                        self.drag = Some(control);
                        window.capture_pointer();
                        self.drag_to(control, x);
                    }
                }
            }
            // The mouse's side buttons walk history, as in a browser.
            AppWindowEvent::MouseDown { button: 3, .. } => self.go(NavButton::Back),
            AppWindowEvent::MouseDown { button: 4, .. } => self.go(NavButton::Forward),
            AppWindowEvent::MouseUp {
                x, y, button: 0, ..
            } => {
                if self.view.search.pressed_clear {
                    self.view.search.pressed_clear = false;
                    self.mark_sidebar();
                }
                let nav = self.view.nav.pressed.take();
                self.set_nav_pointer(self.layout.nav_at(x, y), None);
                let switch = self.switch.pressed.then(|| self.switch.release());
                if let Some(button) = nav
                    && self.layout.nav_at(x, y) == Some(button)
                {
                    self.go(button);
                } else if let Some(Some(on)) = switch {
                    // A drag decides by where the knob was let go.
                    if let Some(control) = self.pressed
                        && control
                            .toggle_state_with(&self.view.appearance, self.view.general)
                            .map(|(was, _)| was)
                            != Some(on)
                    {
                        self.activate(control);
                    }
                } else if let Some(drag) = self.drag.take() {
                    self.drag_to(drag, x);
                } else if let Some(control) = self.pressed
                    && self.layout.hit(x, y) == Some(control)
                {
                    self.activate(control);
                } else if self.view.lights.state.is_capturing() {
                    let update = self.view.lights.state.on_pointer_up(&self.layout.lights, x, y);
                    self.lights_changed(update.dirty);
                    match update.action {
                        Some(ChromeAction::Close) => self.close(window),
                        Some(ChromeAction::Minimize) => window.minimize(),
                        Some(ChromeAction::ToggleMaximize) => {
                            window.toggle_maximize();
                            self.damage = Damage::FULL;
                        }
                        _ => {}
                    }
                }
                self.pressed = None;
                if self.view.buttons.set_pressed(None) {
                    self.mark_control(self.view.pressed);
                }
                if self.preset_pill.set_held(false) {
                    self.mark_in_pane(self.layout.preset_track);
                }
                if let Some(prev) = self.view.pressed.take() {
                    self.mark_control(Some(prev));
                }
            }
            AppWindowEvent::CaptureLost => {
                if self.view.search.pressed_clear {
                    self.view.search.pressed_clear = false;
                    self.mark_sidebar();
                }
                self.drag = None;
                self.pressed = None;
                if self.view.buttons.set_pressed(None) {
                    self.mark_control(self.view.pressed);
                }
                if self.preset_pill.set_held(false) {
                    self.mark_in_pane(self.layout.preset_track);
                }
                if let Some(prev) = self.view.pressed.take() {
                    self.mark_control(Some(prev));
                }
                self.switch.cancel();
                let hovered = self.view.nav.hovered;
                self.set_nav_pointer(hovered, None);
                let changed = self.view.lights.state.on_pointer_leave();
                self.lights_changed(changed);
            }
            AppWindowEvent::Wheel { x, y, delta_y, .. }
                if self.layout.viewport.contains(x, y) && self.drag.is_none() =>
            {
                self.scroll_by(-delta_y * 54.0);
            }
            AppWindowEvent::KeyDown { vk, mods } => {
                if vk == VK_F && mods.ctrl && !self.layout.compact {
                    self.focus_search();
                    self.view.search.field.select_all();
                } else if self.view.search.focused {
                    match vk {
                        vk::ESCAPE => {
                            if !self.view.search.field.is_empty() {
                                self.set_search_query(String::new());
                            } else {
                                self.unfocus_search();
                            }
                        }
                        vk::UP => {
                            let n = self.view.search.results.len();
                            if n > 0 {
                                self.view.search.selected = (self.view.search.selected + n - 1) % n;
                                self.mark_sidebar();
                            }
                        }
                        vk::DOWN => {
                            let n = self.view.search.results.len();
                            if n > 0 {
                                self.view.search.selected = (self.view.search.selected + 1) % n;
                                self.mark_sidebar();
                            }
                        }
                        vk::ENTER => {
                            if !self.view.search.results.is_empty() {
                                let idx = self.view.search.selected;
                                self.activate_search_result(idx);
                            }
                        }
                        vk::TAB => {
                            self.unfocus_search();
                            self.select_next_control(mods.shift);
                        }
                        _ => {
                            let mut cb = SystemClipboard;
                            match self.view.search.field.key(
                                to_ui_key(vk),
                                to_ui_modifiers(mods),
                                &mut cb,
                            ) {
                                FieldEvent::Edited => self.refresh_search_results(),
                                FieldEvent::Moved | FieldEvent::Kept => self.mark_sidebar(),
                                FieldEvent::Ignored => {}
                            }
                        }
                    }
                } else {
                    match vk {
                        // macOS's Cmd+[ / Cmd+], Windows' Alt+Left / Alt+Right and the keyboard's own
                        // Back / Forward keys.
                        vk::OEM_OPEN_BRACKET if mods.ctrl => self.go(NavButton::Back),
                        vk::OEM_CLOSE_BRACKET if mods.ctrl => self.go(NavButton::Forward),
                        vk::LEFT if mods.alt => self.go(NavButton::Back),
                        vk::RIGHT if mods.alt => self.go(NavButton::Forward),
                        vk::BROWSER_BACK => self.go(NavButton::Back),
                        vk::BROWSER_FORWARD => self.go(NavButton::Forward),
                        vk::TAB => self.select_next_control(mods.shift),
                        vk::PAGE_UP => {
                            self.scroll_by(-self.layout.viewport.height / self.layout.scale * 0.85)
                        }
                        vk::PAGE_DOWN => {
                            self.scroll_by(self.layout.viewport.height / self.layout.scale * 0.85)
                        }
                        vk::ENTER | vk::SPACE => {
                            if let Some(control) = self.view.keyboard_focus {
                                if self.is_glass_button(control) {
                                    self.view.buttons.kick(control);
                                    self.mark_control(Some(control));
                                }
                                self.activate(control);
                            }
                        }
                        vk::UP | vk::DOWN => {
                            if let Some(Control::Popup(id)) = self.view.keyboard_focus {
                                self.open_list(id, None);
                            }
                        }
                        vk::LEFT | vk::RIGHT => {
                            if let Some(Control::Slider(slider)) = self.view.keyboard_focus {
                                let dark = self.view.os_dark;
                                let step = if vk == vk::LEFT { -0.025 } else { 0.025 };
                                self.change(|a| {
                                    let fraction = slider.fraction(a, dark);
                                    slider.set_fraction(a, fraction + step);
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            AppWindowEvent::Char(ch) if self.view.search.focused => {
                if self.view.search.field.char(ch) == FieldEvent::Edited {
                    self.refresh_search_results();
                }
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.view.os_dark = dark;
                self.damage = Damage::FULL;
            }
            AppWindowEvent::SystemMotionChanged(reduced) => {
                self.system_reduce_motion = reduced;
                self.sync_motion_preference();
            }
            AppWindowEvent::MoveFinished => self.sample_wallpaper(window),
            AppWindowEvent::WallpaperChanged => {
                self.wallpaper.load(window.window_rect(), window.wake_handle());
            }
            AppWindowEvent::FocusChanged(focused) => {
                if focused && self.os_side_effects {
                    let finder_on = is_finder_default_folder_handler();
                    let activity_on = is_activity_default_task_manager();
                    let media_on = is_media_registered_default_app();
                    let finder_avail = finder_exe_path().is_some();
                    let activity_avail = activity_exe_path().is_some();
                    let media_avail = media_exe_path().is_some();
                    if self.view.general.finder_system_default != finder_on
                        || self.view.general.activity_system_default != activity_on
                        || self.view.general.media_system_default != media_on
                        || self.view.general.finder_available != finder_avail
                        || self.view.general.activity_available != activity_avail
                        || self.view.general.media_available != media_avail
                    {
                        self.view.general.finder_system_default = finder_on;
                        self.view.general.activity_system_default = activity_on;
                        self.view.general.media_system_default = media_on;
                        self.view.general.finder_available = finder_avail;
                        self.view.general.activity_available = activity_avail;
                        self.view.general.media_available = media_avail;
                        if self.page == Page::Defaults {
                            self.mark_pane();
                        }
                    }
                }
                if !focused {
                    window.release_pointer();
                    self.drag = None;
                    self.pressed = None;
                    if let Some(prev) = self.view.pressed.take() {
                        self.mark_control(Some(prev));
                    }
                    self.view.buttons.set_pressed(None);
                    if self.preset_pill.set_held(false) {
                        self.mark_in_pane(self.layout.preset_track);
                    }
                    self.switch.cancel();
                    self.close_list();
                    self.unfocus_search();
                    self.set_nav_pointer(None, None);
                }
                self.set_focused(focused);
                self.mark_control(self.view.keyboard_focus);
            }
            AppWindowEvent::Minimized => {
                // Release the CPU framebuffer while minimized; reallocated cleanly on restore.
                self.frame = Vec::new();
                self.damage = Damage::FULL;
            }
            AppWindowEvent::PaintRequested => {
                self.damage = Damage::FULL;
            }
            AppWindowEvent::Resized { maximized, .. } => {
                self.maximized = maximized;
                if !window.has_glass_backdrop() {
                    self.present_failures = 0;
                }
                self.damage = Damage::FULL;
            }
            AppWindowEvent::AnimationTick => self.paint(window),
            AppWindowEvent::WorkerWake => self.handle_inbox(window),
            AppWindowEvent::CloseRequested => self.close(window),
            _ => {}
        }
        window.set_animating(self.needs_frame(window.is_minimized()));
    }
}

#[cfg(test)]
mod tests {
    use super::scene::{SidebarMotion, SliderMotion, SwitchMotion};
    use super::*;
    use shell_core::{DefaultsPreferences, DockEdgeLight};
    use shell_core::i18n::en_us::SETTINGS;

    const ENGLISH: &SettingsStrings = &SETTINGS;

    /// An app opened from a Dock started with `--config` shows and saves that Dock's settings.
    #[test]
    fn an_app_uses_the_settings_of_the_dock_it_was_opened_from() {
        let own = r"D:\elsewhere\dock.json";
        assert_eq!(chosen_config(Some(own.into())), Some(PathBuf::from(own)));
        assert_eq!(chosen_config(Some("".into())), None);
        assert_eq!(chosen_config(None), None);
    }

    #[test]
    fn liquid_knob_pops_stretches_with_speed_and_settles_solid() {
        let parameter = SliderId::Glass(shell_core::GlassParameter::Blur);
        let mut knob = KnobPhysics::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        knob.track_pointer(at(0), 100.0);
        let mut peak: f32 = 0.0;
        let mut t = 0;
        for _ in 0..60 {
            t += 8;
            knob.step(at(t), Some(parameter), 1.0);
            peak = peak.max(knob.morph);
        }
        assert!(peak > 1.03, "the swell overshoots like liquid: {peak}");
        assert!((knob.morph - 1.0).abs() < 0.02);
        // A fast drag stretches the knob along the motion.
        let mut widest: f32 = 0.0;
        for i in 1..=12 {
            t += 8;
            knob.track_pointer(at(t), 100.0 + 12.0 * i as f32);
            knob.step(at(t), Some(parameter), 1.0);
            widest = widest.max(knob.stretch);
        }
        assert!(
            (0.1..=0.25).contains(&widest),
            "drag speed stretches the knob, gently: {widest}"
        );
        // Released: it wobbles back to a solid knob and stops animating.
        let mut steps = 0;
        while knob.motion().is_some() && steps < 400 {
            t += 8;
            knob.step(at(t), None, 1.0);
            steps += 1;
        }
        assert!(knob.motion().is_none(), "settles within {steps} frames");
        assert!(!knob.is_moving());
    }

    /// Settings with no window, whose edits go nowhere.
    fn offscreen_app(page: Page) -> SettingsApp {
        let preview = PreviewSender {
            state: Arc::new((Mutex::new(PreviewState::default()), Condvar::new())),
            thread: None,
        };
        let mut appearance = Appearance::default();
        appearance.menu_bar.language = shell_core::LanguagePreference::EnUs;
        let mut app =
            SettingsApp::new(preview, mpsc::channel().1, (782, 720, 1.0), appearance, true);
        app.show_page(page, 0.0);
        app.sidebar.snap(&app.layout);
        app.damage = Damage::CLEAN;
        app
    }

    fn key(vk: u16) -> AppWindowEvent {
        AppWindowEvent::KeyDown {
            vk,
            mods: Default::default(),
        }
    }

    /// Lets the list's fade run its course, as the window's frames would.
    fn settle(app: &mut SettingsApp) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            app.damage = Damage::CLEAN;
            app.step_motion();
            if app.damage == Damage::CLEAN && !app.needs_frame(false) {
                return;
            }
            assert!(Instant::now() < deadline, "the list never comes to rest");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn a_list_is_worked_from_the_keyboard_and_rests_open_and_closed() {
        let mut app = offscreen_app(Page::General);
        assert!(!app.list_event(&key(vk::DOWN)), "nothing is open yet");
        app.select_next_control(false);
        assert_eq!(
            app.view.keyboard_focus,
            Some(Control::Popup(Popup::Language))
        );
        app.activate(Control::Popup(Popup::Language));
        assert!(app.list_is_open() && app.needs_frame(false));
        settle(&mut app);
        assert!(app.list_is_open(), "open, it asks for no frames");

        // Escape leaves the choice as it was.
        app.list_event(&key(vk::DOWN));
        assert!(app.list_event(&key(vk::ESCAPE)));
        assert!(!app.list_is_open());
        settle(&mut app);
        assert!(app.view.list.is_none());
        assert_eq!(app.layout.strings.general, "General");

        // Down from English, and Enter: all of Settings is in Portuguese at once.
        app.activate(Control::Popup(Popup::Language));
        let place = |lang| shell_core::Language::ALL.iter().position(|&l| l == lang);
        let steps = place(shell_core::Language::PtBr).zip(place(shell_core::Language::EnUs)).map(|(to, from)| to - from);
        for _ in 0..steps.unwrap() {
            app.list_event(&key(vk::DOWN));
        }
        app.list_event(&key(vk::ENTER));
        assert_eq!(
            app.view.appearance.menu_bar.language,
            shell_core::LanguagePreference::PtBr
        );
        assert_eq!(app.layout.strings.general, "Geral");
        assert!(!app.list_is_open());
        settle(&mut app);
        assert!(app.view.list.is_none());
        assert_eq!(
            app.view.keyboard_focus,
            Some(Control::Popup(Popup::Language)),
            "the keyboard is back on the button"
        );
    }

    #[test]
    fn an_open_list_takes_the_input_until_a_press_elsewhere_closes_it() {
        let mods = Default::default();
        let mut app = offscreen_app(Page::DesktopDock);
        let button = app.layout.popup(Popup::DockHide).unwrap().button;
        let (x, y) = (button.center_x(), button.center_y());
        app.open_list(Popup::DockHide, Some((x, y)));
        let click = AppWindowEvent::MouseUp {
            x,
            y,
            button: 0,
            mods,
        };
        assert!(app.list_event(&click) && app.list_is_open());

        // The page neither scrolls nor lights up under it.
        let wheel = AppWindowEvent::Wheel {
            x,
            y,
            delta_x: 0.0,
            delta_y: -3.0,
            mods,
        };
        assert!(app.list_event(&wheel));
        assert_eq!(app.scroller.target(), app.layout.scroll);
        let (_, switch) = *app
            .layout
            .controls
            .iter()
            .find(|(control, _)| *control == Control::ToggleLaunchBounce)
            .unwrap();
        let (x, y) = (switch.x + 4.0, switch.center_y());
        assert!(app.list_event(&AppWindowEvent::MouseMove { x, y, mods }));
        assert_eq!(app.view.hovered, None);
        assert!(!app.is_drag_area(app.layout.title.center_x(), 4.0));

        // A press on a switch closes the list and leaves the switch alone.
        let before = app.view.appearance;
        assert!(app.list_event(&AppWindowEvent::MouseDown {
            x,
            y,
            button: 0,
            mods,
        }));
        assert!(!app.list_is_open() && app.pressed.is_none());
        assert_eq!(app.view.appearance, before);
        assert!(app.is_drag_area(app.layout.title.center_x(), 4.0));
    }

    #[test]
    fn a_list_follows_the_dock_and_goes_with_its_pane() {
        let mut app = offscreen_app(Page::DesktopDock);
        app.activate(Control::Popup(Popup::DockHide));
        // Changed elsewhere, the check moves and the list stays.
        let mut appearance = app.view.appearance;
        appearance.dock.hide_mode = shell_core::DockHideMode::WhenCovered;
        app.set_appearance(appearance);
        assert!(app.list_is_open());
        assert_eq!(app.view.list.as_ref().unwrap().checked, Some(2));
        // In another language it would say the wrong thing: it closes.
        appearance.menu_bar.language = shell_core::LanguagePreference::PtBr;
        app.set_appearance(appearance);
        assert!(!app.list_is_open());

        app.activate(Control::Popup(Popup::DockHide));
        app.navigate(Page::General);
        assert!(app.view.list.is_none());
    }

    /// Renders Settings offscreen to PNGs for visual review (no window is created):
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows settings_snapshot -- --ignored`
    /// `MAKO_SETTINGS_SNAPSHOT_LANG=pt-BR` draws them in another language, and
    /// `MAKO_SETTINGS_SNAPSHOT_ONLY=defaults` only those with that in their names.
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn settings_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let lang = std::env::var("MAKO_SETTINGS_SNAPSHOT_LANG").map_or_else(
            |_| shell_core::Language::default(),
            |tag| shell_core::Language::from_locale_tag(&tag),
        );
        let strings = settings_strings(lang);
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let now = Instant::now();
        for (name, interface, scale, scroll, sliding, page) in [
            (
                "general-list-dark",
                shell_core::InterfaceTheme::Dark,
                1.0f32,
                0.0f32,
                false,
                Page::General,
            ),
            (
                "general-list-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                0.0,
                false,
                Page::General,
            ),
            (
                "dock-list-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-list-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-list-fading-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                0.0,
                false,
                Page::Appearance,
            ),
            (
                "light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::Appearance,
            ),
            (
                "dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::Appearance,
            ),
            (
                "dock-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                0.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-dark-sliding-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                true,
                Page::DesktopDock,
            ),
            (
                "dock-light-sliding-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                0.0,
                true,
                Page::DesktopDock,
            ),
            (
                "dock-overlays-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                9999.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-overlays-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                9999.0,
                false,
                Page::DesktopDock,
            ),
            // Windows and New windows, centered at Mako's size and one app at a time on.
            (
                "dock-edge-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                700.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-edge-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                700.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-edge-off-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                700.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-windows-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                990.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-windows-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                990.0,
                false,
                Page::DesktopDock,
            ),
            // Mission Control and Hot Corners, with a corner's list open.
            (
                "dock-corners-list-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                9999.0,
                false,
                Page::DesktopDock,
            ),
            (
                "dock-corners-list-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                9999.0,
                false,
                Page::DesktopDock,
            ),
            (
                "general-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                0.0,
                false,
                Page::General,
            ),
            (
                "general-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                0.0,
                false,
                Page::General,
            ),
            (
                "menubar-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                0.0,
                false,
                Page::MenuBar,
            ),
            (
                "menubar-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::MenuBar,
            ),
            (
                "menubar-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::MenuBar,
            ),
            (
                "menubar-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                0.0,
                false,
                Page::MenuBar,
            ),
            (
                "menubar-live-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                900.0,
                false,
                Page::MenuBar,
            ),
            (
                "menubar-live-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                900.0,
                false,
                Page::MenuBar,
            ),
            (
                "dark-scrolled",
                shell_core::InterfaceTheme::Dark,
                1.0,
                400.0,
                false,
                Page::Appearance,
            ),
            (
                "dark-sliding-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                400.0,
                true,
                Page::Appearance,
            ),
            (
                "light-sliding-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                400.0,
                true,
                Page::Appearance,
            ),
            (
                "light-maximized",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::Appearance,
            ),
            (
                "dock-dark-maximized",
                shell_core::InterfaceTheme::Dark,
                1.0,
                0.0,
                false,
                Page::DesktopDock,
            ),
            (
                "general-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::General,
            ),
            (
                "spotlight-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::Spotlight,
            ),
            (
                "spotlight-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                0.0,
                false,
                Page::Spotlight,
            ),
            (
                "wallpaper-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::Wallpaper,
            ),
            (
                "wallpaper-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                0.0,
                false,
                Page::Wallpaper,
            ),
            ("launcher-light", shell_core::InterfaceTheme::Light, 1.0, 0.0, false, Page::Launcher),
            ("launcher-dark", shell_core::InterfaceTheme::Dark, 1.0, 0.0, false, Page::Launcher),
            ("launcher-light-mid", shell_core::InterfaceTheme::Light, 1.0, 560.0, false, Page::Launcher),
            ("launcher-dark-end", shell_core::InterfaceTheme::Dark, 1.0, 9999.0, false, Page::Launcher),
            ("launcher-list-light", shell_core::InterfaceTheme::Light, 1.0, 200.0, false, Page::Launcher),
            ("launcher-style-list-dark@2x", shell_core::InterfaceTheme::Dark, 2.0, 0.0, false, Page::Launcher),
            ("launcher-floats-light@2x", shell_core::InterfaceTheme::Light, 2.0, 0.0, false, Page::Launcher),
            ("launcher-floats-dark", shell_core::InterfaceTheme::Dark, 1.0, 9999.0, false, Page::Launcher),
            (
                "desktop-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::Desktop,
            ),
            (
                "desktop-dark-end",
                shell_core::InterfaceTheme::Dark,
                1.0,
                9999.0,
                false,
                Page::Desktop,
            ),
            ("island-light", shell_core::InterfaceTheme::Light, 1.0, 0.0, false, Page::Island),
            ("island-dark", shell_core::InterfaceTheme::Dark, 1.0, 420.0, false, Page::Island),
            ("island-dark-2x", shell_core::InterfaceTheme::Dark, 2.0, 9999.0, false, Page::Island),
            ("island-off-light", shell_core::InterfaceTheme::Light, 1.0, 9999.0, false, Page::Island),
            (
                "desktop-off-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::Desktop,
            ),
            (
                "desktop-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::Desktop,
            ),
            (
                "window-buttons-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                930.0,
                false,
                Page::DesktopDock,
            ),
            (
                "window-buttons-dark@2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                930.0,
                false,
                Page::DesktopDock,
            ),
            (
                "window-buttons-off-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                930.0,
                false,
                Page::DesktopDock,
            ),
            (
                "custom-icons-on-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                420.0,
                false,
                Page::DesktopDock,
            ),
            (
                "custom-icons-on-dark@2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                420.0,
                false,
                Page::DesktopDock,
            ),
            (
                "custom-icons-none-dark@2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                420.0,
                false,
                Page::DesktopDock,
            ),
            (
                "custom-icons-none-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                420.0,
                false,
                Page::DesktopDock,
            ),
            (
                "defaults-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                0.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-dark-end",
                shell_core::InterfaceTheme::Dark,
                1.0,
                9999.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-light-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                0.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-dark-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-clips-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                640.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-clips-off-dark@2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                640.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-clips-list-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                640.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-emoji-missing-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                9999.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-emoji-coming-dark@2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                9999.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-emoji-failed-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                9999.0,
                false,
                Page::Defaults,
            ),
            (
                "defaults-emoji-ready-light@2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                9999.0,
                false,
                Page::Defaults,
            ),
            (
                "window-buttons-apps-light",
                shell_core::InterfaceTheme::Light,
                1.0,
                0.0,
                false,
                Page::WindowButtons,
            ),
            (
                "window-buttons-apps-dark@2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                0.0,
                false,
                Page::WindowButtons,
            ),
            (
                "window-buttons-apps-none-dark",
                shell_core::InterfaceTheme::Dark,
                1.0,
                0.0,
                false,
                Page::WindowButtons,
            ),
        ] {
            if std::env::var("MAKO_SETTINGS_SNAPSHOT_ONLY").is_ok_and(|only| !name.contains(&only)) {
                continue;
            }
            let window_buttons = name.starts_with("window-buttons-");
            let apps: Vec<AppExe> = ["notepad.exe", "code.exe", "firefox.exe", "explorer.exe"]
                .into_iter()
                .filter(|_| window_buttons && !name.contains("-none-"))
                .filter_map(AppExe::new)
                .collect();
            let (w, h) = if name.ends_with("maximized") {
                (1920, 1052)
            } else {
                ((782.0 * scale) as u32, (720.0 * scale) as u32)
            };
            let mut layout = Layout::with_apps(w, h, scale, 0.0, page, strings, &apps);
            let scroll = scroll.min(layout.max_scroll);
            layout = Layout::with_apps(w, h, scale, scroll, page, strings, &apps);
            let mut appearance = Appearance {
                interface,
                ..Appearance::default()
            };
            appearance.menu_bar.language = lang.into();
            appearance.desktop.enabled = !name.starts_with("desktop-off");
            if name.starts_with("dock-edge-off") {
                appearance.dock.edge.light = DockEdgeLight::Off;
            }
            if page == Page::Defaults {
                appearance.defaults.finder_win_e = true;
                appearance.clipboard.win_v = !name.starts_with("defaults-clips-off");
                appearance.defaults.activity_ctrl_shift_esc = true;
            }
            appearance.island.enabled = !name.starts_with("island-off");
            appearance.window_buttons.on_the_left =
                window_buttons && !name.starts_with("window-buttons-off");
            if let Some(app) = apps.get(2) {
                appearance.window_buttons.left_out.set(*app, true);
            }
            // The dock "sliding" shots also catch a switch mid-flip (glass), a hovered off
            // switch and live history on the toolbar pill.
            let dock_motion = sliding && page == Page::DesktopDock;
            let dock_overlays = name.starts_with("dock-overlays-");
            let menubar_live = name.starts_with("menubar-live-");
            if dock_motion {
                appearance.dock.animate_launch = false;
                appearance.dock.hide_mode = shell_core::DockHideMode::WhenCovered;
            }
            if dock_overlays {
                appearance.dock.show_system_hud = false;
            }
            if name.starts_with("dock-windows") {
                let windows = &mut appearance.windows;
                windows.center_new = true;
                windows.new_size = shell_core::NewWindowSize::Mako;
                windows.one_app = true;
            }
            if name.starts_with("launcher-floats") {
                appearance.launcher.style = shell_core::LauncherStyle::Spotlight;
            }
            if name.starts_with("dock-corners") {
                let mission = &mut appearance.mission_control;
                mission.group_by_app = true;
                mission.hot_corners.top_right = shell_core::HotCornerAction::MissionControl;
                mission.hot_corners.bottom_left = shell_core::HotCornerAction::LockScreen;
            }
            if menubar_live {
                appearance.menu_bar.show_next_event = shell_core::MenuBarEventMode::Soon;
            }
            let general = GeneralState {
                autostart: true,
                replace_taskbar: true,
                run_as_admin: false,
                tool_control: true,
                may_be_admin: true,
                recovery_ready: true,
                wallpaper_fit: shell_core::WallpaperFit::Fill,
                dynamic_wallpaper: true,
                finder_system_default: false,
                activity_system_default: false,
                media_system_default: false,
                finder_available: true,
                activity_available: true,
                media_available: true,
                emoji_pack: match name.strip_prefix("defaults-emoji-").and_then(|state| state.split('-').next()) {
                    Some("coming") => EmojiPack::Coming(42),
                    Some("failed") => EmojiPack::Failed,
                    Some("ready") => EmojiPack::Ready,
                    _ => EmojiPack::Missing,
                },
            };
            scene.fit_popups(&mut layout, &appearance, general);
            let list = name.contains("-list").then(|| {
                let id = match page {
                    Page::DesktopDock if name.starts_with("dock-corners") => Popup::Mission(
                        super::mission_control_page::MissionPopup::Corner(
                            shell_core::ScreenCorner::TopRight,
                        ),
                    ),
                    Page::DesktopDock => Popup::DockHide,
                    Page::Launcher if name.starts_with("launcher-style") => Popup::LauncherStyle,
                    Page::Launcher => Popup::LauncherTab(1),
                    Page::Defaults => Popup::ClipsKeep,
                    _ => Popup::Language,
                };
                let row = layout.popup(id).unwrap();
                let mut list = scene.open_list(&layout, row, &appearance, general, now);
                list.highlight(Some(1));
                let shown = if name.contains("fading") { 55 } else { 1000 };
                list.step(now + Duration::from_millis(shown));
                list
            });
            let view = View {
                appearance,
                general,
                list,
                // The button under the pointer, and the one with the keyboard.
                keyboard_focus: if dock_overlays {
                    Some(Control::ToggleWindowSwitcher)
                } else if menubar_live {
                    Some(Control::MenuBarNowPlaying)
                } else if name == "window-buttons-dark@2x" {
                    Some(Control::Open(Page::WindowButtons))
                } else if name.starts_with("custom-icons-on-dark") {
                    Some(Control::RestoreCustomIcons)
                } else if name.starts_with("defaults-emoji-coming") {
                    Some(Control::Defaults(DefaultsControl::EmojiPack))
                } else {
                    name.ends_with("list-light")
                        .then_some(Control::Popup(Popup::DockDisplays))
                },
                // Apps given icons of their own, or none: the button is dimmed then.
                custom_icons: if name.starts_with("custom-icons-on") {
                    vec!["Notes".into(), "Terminal".into(), "Paint".into()]
                } else {
                    Vec::new()
                },
                dock_has_optics: true,
                focused: true,
                slider_motion: sliding.then(|| SliderMotion {
                    id: layout.sliders[1].id,
                    morph: 1.0,
                    stretch: 0.25,
                }),
                switch_motion: if dock_motion {
                    Some(SwitchMotion {
                        control: Control::ToggleIndicators,
                        position: 0.55,
                        morph: 1.0,
                        stretch: 0.12,
                    })
                } else if dock_overlays {
                    Some(SwitchMotion {
                        control: Control::ToggleWindowSwitcher,
                        position: 0.55,
                        morph: 1.0,
                        stretch: 0.12,
                    })
                } else if menubar_live {
                    Some(SwitchMotion {
                        control: Control::MenuBarNowPlaying,
                        position: 0.55,
                        morph: 1.0,
                        stretch: 0.12,
                    })
                } else {
                    None
                },
                hovered: if dock_motion {
                    Some(Control::ToggleLaunchBounce)
                } else if dock_overlays {
                    Some(Control::ToggleSystemHud)
                } else if menubar_live {
                    Some(Control::MenuBarLiveTimer)
                } else if window_buttons && page == Page::DesktopDock {
                    Some(Control::Open(Page::WindowButtons))
                } else {
                    None
                },
                // Mid-glide from Appearance to Desktop & Dock, the hover pill on Appearance.
                sidebar: if dock_motion {
                    let from = SidebarPhysics::row_center(&layout, Page::Appearance).unwrap();
                    let to = SidebarPhysics::row_center(&layout, Page::DesktopDock).unwrap();
                    SidebarMotion {
                        selection_y: Some(from + (to - from) * 0.45),
                        hover_y: from,
                        hover_alpha: 1.0,
                    }
                } else {
                    SidebarMotion::default()
                },
                nav: scene::NavState {
                    can_back: dock_motion,
                    hovered: dock_motion.then_some(NavButton::Back),
                    ..scene::NavState::default()
                },
                search: scene::SearchView {
                    field: TextField::new("", MAX_SEARCH_QUERY_CHARS),
                    ..Default::default()
                },
                ..View::default()
            };
            let mut frame = vec![0u32; (w * h) as usize];
            scene.draw(
                &mut Canvas::new(&mut frame, w as usize, h as usize),
                &layout,
                &view,
                true,
                ScreenRect::new(0, 0, w as i32, h as i32),
            );
            let backdrop = |x: u32, y: u32| -> [f32; 3] {
                // Stand-in for the blurred desktop seen through the host backdrop.
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let base: f32 = if interface == shell_core::InterfaceTheme::Dark {
                    34.0
                } else {
                    226.0
                };
                [base + 30.0 * u, base + 10.0 * v, base + 30.0 * (1.0 - u)]
            };
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    let px = frame[(y * w + x) as usize];
                    let a = (px >> 24) as f32 / 255.0;
                    let bg = backdrop(x, y);
                    for (i, shift) in [16u32, 8, 0].into_iter().enumerate() {
                        let c = ((px >> shift) & 0xFF) as f32 + bg[i].min(255.0) * (1.0 - a);
                        rgb.push(c.round().clamp(0.0, 255.0) as u8);
                    }
                }
            }
            std::fs::write(
                dir.join(format!("settings-{name}.png")),
                crate::test_png::encode_png(w, h, &rgb),
            )
            .unwrap();
        }
    }

    #[test]
    fn page_history_goes_back_and_forward_and_forgets_forward_on_a_new_visit() {
        let mut history = PageHistory::default();
        assert!(!history.can(NavButton::Back) && !history.can(NavButton::Forward));

        // Appearance (scrolled 120) -> Desktop & Dock from the sidebar.
        history.visit((Page::Appearance, 120.0));
        assert!(history.can(NavButton::Back) && !history.can(NavButton::Forward));

        // Back returns to Appearance where it was left; Forward now leads to the dock pane.
        let back = history.step(NavButton::Back, (Page::DesktopDock, 40.0));
        assert_eq!(back, Some((Page::Appearance, 120.0)));
        assert!(!history.can(NavButton::Back) && history.can(NavButton::Forward));
        assert_eq!(history.step(NavButton::Back, (Page::Appearance, 0.0)), None);

        let forward = history.step(NavButton::Forward, (Page::Appearance, 120.0));
        assert_eq!(forward, Some((Page::DesktopDock, 40.0)));
        assert!(history.can(NavButton::Back) && !history.can(NavButton::Forward));

        // Going back and then picking a pane from the sidebar drops the Forward trail.
        history.step(NavButton::Back, (Page::DesktopDock, 40.0));
        history.visit((Page::Appearance, 0.0));
        assert!(!history.can(NavButton::Forward));
    }

    /// Steps `physics` at 120 Hz until it settles; returns the frames taken and the most
    /// liquid the knob got.
    fn run_switch(physics: &mut SwitchPhysics, on: bool) -> (usize, f32) {
        let start = Instant::now();
        let mut peak: f32 = 0.0;
        for frame in 1..600 {
            physics.step(start + Duration::from_micros(frame as u64 * 8_333), Some(on));
            peak = peak.max(physics.morph);
            if !physics.is_moving() {
                return (frame, peak);
            }
        }
        panic!("switch never settled");
    }

    #[test]
    fn liquid_switch_flips_as_glass_and_lands_solid() {
        let control = Control::ToggleIndicators;
        let mut physics = SwitchPhysics::default();
        // A click: press swells the knob into glass, release flips it over.
        physics.press(control, false, None);
        let start = Instant::now();
        for frame in 1..30 {
            physics.step(start + Duration::from_micros(frame * 8_333), Some(false));
        }
        assert!(physics.morph > 0.8, "held knob is glass: {}", physics.morph);
        assert_eq!(physics.release(), None, "a click is not a drag");
        let (frames, peak) = run_switch(&mut physics, true);
        assert!(peak > 0.8);
        assert!(frames < 120, "settles within a second: {frames}");
        assert!(physics.motion().is_none(), "settled switch is drawn from its state");
    }

    #[test]
    fn liquid_switch_drags_and_decides_by_where_it_is_let_go() {
        let control = Control::ToggleLaunchBounce;
        let mut physics = SwitchPhysics::default();
        physics.press(control, false, Some(100.0));
        assert!(!physics.drag(101.0, 16.0, 1.0), "inside the slop it is still a click");
        assert!(physics.drag(112.0, 16.0, 1.0));
        assert!((physics.position - 0.75).abs() < 1e-4);
        assert_eq!(physics.release(), Some(true));

        physics.press(control, true, Some(100.0));
        physics.drag(94.0, 16.0, 1.0);
        assert_eq!(physics.release(), Some(false), "let go short of halfway, it goes back");
        // Keyboard flips animate too: `begin` keeps the knob where it is drawn.
        let mut keyboard = SwitchPhysics::default();
        keyboard.begin(control, true);
        assert!(keyboard.is_moving());
        let (_, peak) = run_switch(&mut keyboard, false);
        assert!(peak > 0.5, "flipping knob turns to glass on the way: {peak}");
    }

    #[test]
    fn held_switch_rests_until_dragged_or_released() {
        let control = Control::ToggleIndicators;
        let mut physics = SwitchPhysics::default();
        physics.press(control, false, Some(100.0));
        assert!(
            physics.is_moving(),
            "the knob swells into glass when pressed"
        );
        let start = Instant::now();
        let at = |frame: u64| start + Duration::from_micros(frame * 8_333);
        let mut frame = 0;
        while physics.is_moving() {
            frame += 1;
            assert!(frame < 240, "a held switch settles into glass");
            physics.step(at(frame), Some(false));
        }
        assert_eq!(physics.morph, 1.0);
        assert!(
            !physics.step(at(frame + 1), Some(false)),
            "held still, a step changes nothing, so it asks for no frame"
        );
        assert!(!physics.is_moving());

        // A drag moves it but keeps it held; it stays at rest under the pointer.
        // (The drag marks the pane dirty, so the window paints it.)
        assert!(physics.drag(110.0, 16.0, 1.0));
        assert!(
            !physics.is_moving(),
            "held under the pointer it does not animate"
        );
        assert!(!physics.step(at(frame + 2), Some(false)));
        assert!(!physics.is_moving());

        // Long after, the release slides it from where it is, with no jump for the pause.
        assert_eq!(physics.release(), Some(true));
        assert!(physics.is_moving(), "released, the knob moves again");
        let before = physics.position;
        physics.step(at(frame + 600), Some(true));
        assert!(
            (physics.position - before).abs() < 0.02,
            "first step after a pause is a short one: {before} -> {}",
            physics.position
        );
        let mut frames = 0;
        while physics.is_moving() {
            frames += 1;
            assert!(frames < 120, "settles within a second once let go");
            physics.step(at(frame + 600 + frames), Some(true));
        }
        assert!(
            physics.motion().is_none(),
            "settled switch is drawn from its state"
        );
    }

    #[test]
    fn scroll_glides_at_the_same_speed_at_any_refresh_rate() {
        let run = |hz: u32| {
            let mut scroller = SmoothScroller::new();
            scroller.set_bounds(2000.0, 400.0);
            scroller.scroll_by(1000.0);
            for _ in 0..hz {
                scroller.step(1.0 / hz as f32);
            }
            scroller.offset()
        };
        let (at_60, at_120, at_240) = (run(60), run(120), run(240));
        assert!((at_60 - at_120).abs() < 2.0, "{at_60} vs {at_120}");
        assert!((at_60 - at_240).abs() < 2.0, "{at_60} vs {at_240}");
        assert!((at_60 - 1000.0).abs() < 2.0, "converged at 1s: {at_60}");
    }

    #[test]
    fn sidebar_selection_glides_to_the_new_page_and_settles() {
        let (w, h, dpi) = (782, 720, 1.0);
        let appearance_page = Layout::new(w, h, dpi, 0.0, Page::Appearance, ENGLISH);
        let dock_page = Layout::new(w, h, dpi, 0.0, Page::DesktopDock, ENGLISH);
        let from = SidebarPhysics::row_center(&appearance_page, Page::Appearance).unwrap();
        let to = SidebarPhysics::row_center(&dock_page, Page::DesktopDock).unwrap();

        let mut physics = SidebarPhysics::default();
        let start = Instant::now();
        // First layout: it snaps onto the active row, nothing to animate.
        physics.step(start, &appearance_page);
        assert_eq!(physics.motion().selection_y, Some(from));
        assert!(!physics.is_moving(&appearance_page));

        // The page changes: the pill slides between the rows, no overshoot past the target.
        assert!(physics.is_moving(&dock_page));
        let mut frames = 0;
        let mut farthest = from;
        while physics.is_moving(&dock_page) {
            frames += 1;
            assert!(frames < 120, "settles within a second");
            physics.step(start + Duration::from_micros(frames * 8_333), &dock_page);
            let y = physics.motion().selection_y.unwrap();
            assert!(y >= from - 0.01, "never backs off");
            farthest = farthest.max(y);
        }
        assert!(frames > 6, "it glides rather than jumps: {frames} frames");
        assert!(farthest <= to + 0.5, "no visible overshoot: {farthest} vs {to}");
        assert_eq!(physics.motion().selection_y, Some(to));
    }

    #[test]
    fn sidebar_hover_fades_in_on_its_row_and_out_on_leave() {
        let layout = Layout::new(782, 720, 1.0, 0.0, Page::Appearance, ENGLISH);
        let dock_row = SidebarPhysics::row_center(&layout, Page::DesktopDock).unwrap();
        let mut physics = SidebarPhysics::default();
        let start = Instant::now();
        physics.step(start, &layout);
        // The active row gets no hover pill.
        assert!(!physics.set_hovered(None));
        assert!(physics.set_hovered(Some(Page::Appearance)));
        assert!(!physics.is_moving(&layout));

        assert!(physics.set_hovered(Some(Page::DesktopDock)));
        let mut t = 0;
        while physics.is_moving(&layout) {
            t += 1;
            physics.step(start + Duration::from_micros(t * 8_333), &layout);
            assert_eq!(physics.motion().hover_y, dock_row, "fades in where it is, no slide");
        }
        assert_eq!(physics.motion().hover_alpha, 1.0);

        physics.set_hovered(None);
        while physics.is_moving(&layout) {
            t += 1;
            assert!(t < 400);
            physics.step(start + Duration::from_micros(t * 8_333), &layout);
        }
        assert_eq!(physics.motion().hover_alpha, 0.0);
    }

    /// Draws what `app` changed, and checks that the window is then, to the pixel, as if all of
    /// it had been drawn. The share of the window that was drawn.
    fn draw_and_check(app: &mut SettingsApp, what: &str) -> f32 {
        let rects = app.draw_frame(true);
        let (w, h) = (app.size.0 as usize, app.size.1 as usize);
        let mut whole = vec![0u32; w * h];
        app.scene.forget_pictures();
        app.scene.draw(
            &mut Canvas::new(&mut whole, w, h),
            &app.layout,
            &app.view,
            true,
            ScreenRect::new(0, 0, w as i32, h as i32),
        );
        if let Some(at) = whole.iter().zip(&app.frame).position(|(a, b)| a != b) {
            panic!(
                "{what}: pixel ({}, {}) is {:08x}, not {:08x}, after drawing {rects:?}; {} differ",
                at % w,
                at / w,
                app.frame[at],
                whole[at],
                whole.iter().zip(&app.frame).filter(|(a, b)| a != b).count()
            );
        }
        let drawn: i32 = rects.iter().map(|rect| rect.width * rect.height).sum();
        drawn as f32 / (w * h) as f32
    }

    /// Frames until nothing moves, each checked; the largest share of the window drawn.
    fn run_and_check(app: &mut SettingsApp, what: &str) -> f32 {
        let mut most: f32 = 0.0;
        for _ in 0..400 {
            most = most.max(draw_and_check(app, what));
            if !app.needs_frame(false) {
                return most;
            }
            thread::sleep(Duration::from_millis(12));
        }
        panic!("{what}: never comes to rest");
    }

    #[test]
    fn drawing_only_what_changed_leaves_the_window_as_drawing_it_all() {
        for page in [Page::Appearance, Page::DesktopDock, Page::MenuBar] {
            for (scale, scroll) in [(1.0, 0.0f32), (1.25, 61.0)] {
                let mut app = offscreen_app(page);
                app.size = ((782.0 * scale) as u32, (720.0 * scale) as u32, scale);
                app.update_layout(0.0);
                app.sidebar.snap(&app.layout);
                app.view.focused = true;
                app.scroller.scroll_by(scroll.min(app.layout.max_scroll));
                app.damage = Damage::FULL;
                run_and_check(&mut app, "first");
                // The window blurs what is behind the sidebar only (`set_glass_width`).
                let pane = app.layout.pane.x.ceil() as usize;
                let mut rows = app.frame.chunks_exact(app.size.0 as usize);
                assert!(rows.all(|row| row[pane..].iter().all(|px| px >> 24 == 0xFF)));
                // The pointer passes over every control, the sidebar, the lights and the pill.
                let controls = app.layout.controls.clone();
                let back = app.layout.nav_back;
                let over = controls
                    .iter()
                    .map(|(_, rect)| (rect.center_x(), rect.center_y()))
                    .chain([(60.0, 200.0), (60.0, 290.0), (24.0, 24.0)])
                    .chain([(back.center_x(), back.center_y())]);
                for (x, y) in over {
                    app.pointer_moved(x, y, false);
                    let share = draw_and_check(&mut app, "hover");
                    assert!(share < 0.4, "{page:?}: {share} of the window at ({x}, {y})");
                }
                run_and_check(&mut app, "hover at rest");
                // So does the keyboard, scrolling along.
                for _ in 0..controls.len().min(12) {
                    app.select_next_control(false);
                    draw_and_check(&mut app, "focus");
                }
                run_and_check(&mut app, "focus at rest");
            }
        }
    }

    #[test]
    fn controls_at_work_draw_little_more_than_themselves() {
        let mut app = offscreen_app(Page::DesktopDock);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "first");

        // Two switches flipped, the second while the first still slides.
        app.activate(Control::ToggleLaunchBounce);
        draw_and_check(&mut app, "switch");
        app.activate(Control::ToggleIndicators);
        let share = run_and_check(&mut app, "switches");
        assert!(share < 0.2, "a switch drew {share} of the window");

        // A slider dragged and let go.
        let (slider, track) = {
            let row = &app.layout.sliders[0];
            (Control::Slider(row.id), app.layout.slider_track(row.rect))
        };
        app.drag = Some(slider);
        for step in 0..6 {
            app.pointer_moved(track.x + track.width * step as f32 / 6.0, track.y, false);
            thread::sleep(Duration::from_millis(8));
            let share = draw_and_check(&mut app, "slider");
            assert!(share < 0.3, "a slider drew {share} of the window");
        }
        app.drag = None;
        run_and_check(&mut app, "slider let go");

        // Lists: one closed by choosing, which changes other rows too, and one right after.
        app.activate(Control::Popup(Popup::DockHide));
        run_and_check(&mut app, "list");
        app.list_event(&key(vk::DOWN));
        draw_and_check(&mut app, "list highlight");
        app.list_event(&key(vk::ENTER));
        draw_and_check(&mut app, "list closing");
        app.activate(Control::Popup(Popup::DockDisplays));
        run_and_check(&mut app, "next list");
        app.close_list();
        run_and_check(&mut app, "list gone");

        // Glass is everywhere in the pane.
        let mut appearance = app.view.appearance;
        appearance.glass.shadow_strength *= 0.5;
        appearance.glass.tint_color = shell_core::AccentColor::Green;
        app.set_appearance(appearance);
        run_and_check(&mut app, "glass");
    }

    #[test]
    fn damage_takes_in_the_glass_it_meets_and_never_overlaps() {
        let glass = [RectF::new(0.0, 0.0, 100.0, 20.0)];
        let mut damage = Damage::default();
        damage.mark(RectF::new(0.0, 50.0, 10.0, 10.0));
        damage.mark(RectF::new(50.0, 50.0, 10.5, 10.0));
        assert_eq!(
            damage.rects((100, 100), &glass),
            [
                ScreenRect::new(0, 50, 10, 10),
                ScreenRect::new(50, 50, 11, 10)
            ]
        );
        // This one joins the two, and reaches the glass.
        damage.mark(RectF::new(5.0, 15.0, 50.0, 40.0));
        assert_eq!(
            damage.rects((100, 100), &glass),
            [ScreenRect::new(0, 0, 100, 60)]
        );
        damage.mark(RectF::new(-9.0, 90.0, 300.0, 300.0));
        assert_eq!(
            damage.rects((100, 100), &glass)[1],
            ScreenRect::new(0, 90, 100, 10)
        );
        assert_eq!(
            Damage::FULL.rects((100, 100), &glass),
            [ScreenRect::new(0, 0, 100, 100)]
        );
    }

    #[test]
    fn page_history_is_bounded() {
        let mut history = PageHistory::default();
        for _ in 0..PageHistory::DEFAULT_LIMIT * 2 {
            history.visit((Page::Appearance, 0.0));
        }
        assert_eq!(history.back_len(), PageHistory::DEFAULT_LIMIT);
    }

    #[test]
    fn settled_settings_does_not_request_another_frame() {
        let mut damage = Damage::CLEAN;
        assert!(!damage.is_dirty());
        damage.mark(RectF::new(0.0, 0.0, 9.0, 9.0));
        assert!(damage.is_dirty());
        let _ = std::mem::take(&mut damage);
        assert!(!damage.is_dirty());
    }

    #[test]
    fn menu_bar_page_includes_system_tray_in_hit_list_and_tab_order() {
        let layout = Layout::new(782, 720, 1.0, 0.0, Page::MenuBar, ENGLISH);
        assert!(
            layout
                .controls
                .iter()
                .any(|(c, _)| *c == Control::Popup(Popup::MenuBarTray)),
            "missing MenuBarTray popup from Menu Bar controls"
        );
        let row = layout
            .popup(Popup::MenuBarTray)
            .expect("missing MenuBarTray popup row");
        for mode in [
            shell_core::TrayDisplayMode::Auto,
            shell_core::TrayDisplayMode::Always,
            shell_core::TrayDisplayMode::Never,
        ] {
            let ctrl = Control::MenuBarTray(mode);
            assert!(
                row.choices.iter().any(|(c, _)| *c == ctrl),
                "missing {ctrl:?} from MenuBarTray choices"
            );
        }
    }

    #[test]
    fn edits_without_a_dock_are_saved_once_with_the_last_value() {
        let dir = std::env::temp_dir().join(format!("mako-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dock.json");
        let pipe = format!(r"\.\pipe\mako-settings-test-missing-{}", std::process::id());
        let state = Arc::new((Mutex::new(PreviewState::default()), Condvar::new()));
        let worker = {
            let (state, path) = (state.clone(), path.clone());
            thread::spawn(move || run_preview_sender(&state, &path, &pipe))
        };
        for level in [0.28, 0.35] {
            let mut appearance = Appearance::default();
            appearance.glass.tint_level = Some(level);
            state.0.lock().unwrap().latest = Some(appearance);
            state.1.notify_one();
        }
        state.0.lock().unwrap().stop = true;
        state.1.notify_one();
        worker.join().unwrap();
        let saved = DockConfig::load_or_create(&path).unwrap().appearance();
        assert_eq!(saved.glass.tint_level, Some(0.35));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn toggling_system_hud_and_window_switcher_animates_and_settles_to_idle() {
        let mut app = offscreen_app(Page::DesktopDock);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial");
        assert!(app.view.appearance.dock.show_system_hud);
        assert!(app.view.appearance.dock.show_media_hud);
        assert!(app.view.appearance.dock.show_window_switcher);
        assert!(app.view.appearance.dock.show_window_tiling);

        app.activate(Control::ToggleSystemHud);
        assert!(!app.view.appearance.dock.show_system_hud);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle system hud");
        assert!(share < 0.25, "toggling HUD drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::ToggleMediaHud);
        assert!(!app.view.appearance.dock.show_media_hud);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle media hud");
        assert!(share < 0.25, "toggling media HUD drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::ToggleWindowSwitcher);
        assert!(!app.view.appearance.dock.show_window_switcher);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle window switcher");
        assert!(share < 0.25, "toggling switcher drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::ToggleWindowButtons);
        assert!(app.view.appearance.window_buttons.on_the_left, "off until asked for");
        assert!(app.needs_frame(false));
        run_and_check(&mut app, "toggle window buttons");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::ToggleLauncherKey);
        assert!(!app.view.appearance.dock.launcher_key);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle launcher key");
        assert!(share < 0.25, "toggling the launcher drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::ToggleWindowTiling);
        assert!(!app.view.appearance.dock.show_window_tiling);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle window tiling");
        assert!(share < 0.25, "toggling tiling drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");
    }

    /// Every part of the launcher can be chosen, moved and left out, and comes back at once.
    #[test]
    fn the_launcher_page_chooses_everything_it_shows() {
        use shell_core::{LauncherCard, LauncherSize, LauncherStyle, LauncherTab};

        let mut app = offscreen_app(Page::Launcher);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial");
        let layout = Layout::new(782, 720, 1.0, 0.0, Page::Launcher, settings_strings(shell_core::Language::EnUs));
        let there: Vec<Control> = layout.controls.iter().map(|&(control, _)| control).collect();
        for wanted in [
            Control::ToggleLauncherKey,
            Control::ToggleLauncherIcon,
            Control::ToggleLauncherBlur,
            Control::ToggleLauncherAround,
            Control::ToggleLauncherPower,
            Control::ToggleLauncherMostUsed,
            Control::ToggleLauncherRecentFiles,
            Control::ToggleLauncherColumn,
            Control::Slider(SliderId::LauncherBlur),
            Control::Popup(Popup::LauncherStyle),
            Control::Popup(Popup::LauncherSize),
            Control::ResetLauncher,
        ] {
            assert!(there.contains(&wanted), "{wanted:?} is interactive");
        }
        for at in 0..5 {
            assert!(there.contains(&Control::Popup(Popup::LauncherTab(at))));
            assert!(there.contains(&Control::Popup(Popup::LauncherCard(at))));
        }

        app.activate(Control::LauncherTab(4, Some(LauncherTab::Clipboard)));
        // A tab chosen where another is trades places with it.
        app.activate(Control::LauncherTab(0, Some(LauncherTab::Actions)));
        let shown = app.view.appearance.launcher.shown_tabs();
        assert_eq!(shown[0], LauncherTab::Actions);
        assert_eq!(shown.len(), 5, "none is lost: {shown:?}");
        // All can go but the last.
        for _ in 0..5 {
            for at in 0..5 {
                app.activate(Control::LauncherTab(at, None));
            }
        }
        assert_eq!(app.view.appearance.launcher.shown_tabs().len(), 1);

        app.activate(Control::LauncherSize(LauncherSize::Large));
        app.activate(Control::LauncherCard(3, Some(LauncherCard::Levels)));
        assert!(app.view.appearance.launcher.shown_cards().contains(&LauncherCard::Levels));
        app.activate(Control::ToggleLauncherColumn);
        assert!(app.view.appearance.launcher.shown_cards().is_empty());
        app.activate(Control::ToggleLauncherAround);
        // What a style has no use for recedes, and is there again with the next one.
        app.activate(Control::ToggleLauncherColumn);
        let dimmed = |app: &SettingsApp| {
            let appearance = &app.view.appearance;
            let size = app.layout.popup(Popup::LauncherSize).unwrap().dimmed(appearance);
            let card = app.layout.popup(Popup::LauncherCard(0)).unwrap().dimmed(appearance);
            let power = Control::ToggleLauncherPower.toggle_state(appearance).unwrap().1;
            assert_eq!((size, card), (power, power));
            size
        };
        for style in LauncherStyle::ALL {
            app.activate(Control::LauncherStyle(style));
            assert_eq!(app.view.appearance.launcher.style, style);
            assert_eq!(dimmed(&app), style.floats(), "{style:?}");
        }
        run_and_check(&mut app, "everything changed");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::ResetLauncher);
        assert_eq!(app.view.appearance.launcher, LauncherPreferences::default());
    }

    #[test]
    fn the_docks_edge_is_set_and_given_back_as_it_came() {
        let mut app = offscreen_app(Page::DesktopDock);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial");
        let own = DockEdge::default();
        assert_eq!(app.view.appearance.dock.edge, own);
        for light in DockEdgeLight::ALL {
            app.activate(Control::DockEdgeLight(light));
            assert_eq!(app.view.appearance.dock.edge, DockEdge { light, ..own });
        }
        SliderId::DockEdgeCorners.set_fraction(&mut app.view.appearance, 0.1);
        run_and_check(&mut app, "another edge");
        assert!(!app.needs_frame(false), "settled to 0% idle");
        app.activate(Control::ResetDockEdge);
        assert_eq!(app.view.appearance.dock.edge, own);
        run_and_check(&mut app, "the edge as it came");
        assert!(!app.needs_frame(false), "settled to 0% idle");
    }

    #[test]
    fn custom_icons_are_listed_and_given_back_all_at_once() {
        let mut app = offscreen_app(Page::DesktopDock);
        let there: Vec<Control> = app.layout.controls.iter().map(|&(c, _)| c).collect();
        assert!(there.contains(&Control::RestoreCustomIcons), "in the Tab order");

        app.damage = Damage::FULL;
        // With none, the button is dimmed and does nothing.
        app.view.custom_icons.clear();
        app.activate(Control::RestoreCustomIcons);
        assert!(app.view.custom_icons.is_empty());
        run_and_check(&mut app, "no custom icons");

        // With some, every one is given back at once (an offscreen app touches no file).
        app.view.custom_icons = vec!["One".into(), "Two".into()];
        app.mark_pane();
        run_and_check(&mut app, "custom icons listed");
        app.activate(Control::RestoreCustomIcons);
        assert!(app.view.custom_icons.is_empty());
        run_and_check(&mut app, "custom icons given back");
        assert!(!app.needs_frame(false), "settled to 0% idle");
    }

    #[test]
    fn each_app_is_listed_once_by_name_and_switched_on_its_own() {
        let app_of = |name: &str| AppExe::new(name).unwrap();
        let open = ["notepad.exe", "code.exe", "notepad.exe"].map(app_of);
        let mut left_out = AppsLeftOut::default();
        left_out.set(app_of("zed.exe"), true);
        let names = |apps: &[AppExe]| apps.iter().map(|app| app.as_str()).collect::<Vec<_>>();
        let apps = listed_apps(open, left_out, &[]);
        assert_eq!(
            names(&apps),
            ["zed.exe", "notepad.exe", "code.exe"],
            "those left out, then by the name people know"
        );
        // Switched with the list in sight, and another opened: each stays where it was.
        left_out.set(app_of("zed.exe"), false);
        left_out.set(app_of("code.exe"), true);
        let open = ["alpha.exe", "zed.exe", "code.exe", "notepad.exe"].map(app_of);
        let after = listed_apps(open, left_out, &apps);
        assert_eq!(names(&after), ["zed.exe", "notepad.exe", "code.exe", "alpha.exe"]);

        let mut app = offscreen_app(Page::WindowButtons);
        app.window_apps = apps;
        app.update_layout(f32::MAX);
        app.scroller.jump_to(app.layout.scroll);
        app.sidebar.snap(&app.layout);
        app.view.focused = true;
        app.damage = Damage::FULL;
        let code = Control::WindowButtonsIn(app_of("code.exe"));
        let controls: Vec<_> = app.layout.controls.iter().map(|(control, _)| *control).collect();
        assert!(controls.contains(&code), "reached by pointer and keyboard");

        let state = |app: &SettingsApp| code.toggle_state(&app.view.appearance).unwrap();
        assert_eq!(state(&app), (true, true), "dimmed while the lights are off");
        run_and_check(&mut app, "as it opens");
        app.change(|a| a.window_buttons.on_the_left = true);
        app.damage = Damage::FULL;
        assert_eq!(state(&app), (true, false));
        run_and_check(&mut app, "the apps light up with the switch they depend on");
        app.activate(code);
        assert_eq!(state(&app), (false, false));
        let notepad = Control::WindowButtonsIn(app_of("notepad.exe"));
        assert_eq!(notepad.toggle_state(&app.view.appearance), Some((true, false)));
        app.activate(code);
        assert_eq!(state(&app), (true, false));
    }

    #[test]
    fn the_apps_open_on_a_page_of_their_own_and_desktop_and_dock_stays_as_it_is() {
        let apps: Vec<AppExe> =
            (0..40).map(|n| AppExe::new(&format!("app{n:02}.exe")).unwrap()).collect();
        let t = strings_for(&Appearance::default());
        let page = |page, apps: &[AppExe]| Layout::with_apps(782, 720, 1.0, 0.0, page, t, apps);
        let long = page(Page::DesktopDock, &apps).max_scroll;
        assert_eq!(long, page(Page::DesktopDock, &[]).max_scroll, "however many are open");
        let list = page(Page::WindowButtons, &apps);
        assert!(list.max_scroll > 0.0, "they scroll on their own page");
        let listed = list.controls.iter().filter(|(c, _)| matches!(c, Control::WindowButtonsIn(_)));
        assert_eq!(listed.count(), apps.len());

        let mut app = offscreen_app(Page::DesktopDock);
        app.view.focused = true;
        app.sidebar.snap(&app.layout);
        app.damage = Damage::FULL;
        run_and_check(&mut app, "as it opens");
        let open = Control::Open(Page::WindowButtons);
        app.focus_and_scroll_to(open);
        let (_, row) = *app.layout.controls.iter().find(|(c, _)| *c == open).unwrap();
        assert!(row.width > app.layout.viewport.width * 0.8, "pressed anywhere on it");
        run_and_check(&mut app, "the keyboard on the row");
        app.set_hovered(Some(open));
        run_and_check(&mut app, "and the pointer");
        let left_at = app.scroller.target();

        app.activate(open);
        assert_eq!((app.page, app.scroller.target()), (Page::WindowButtons, 0.0));
        let lit: Vec<_> = app.layout.sidebar_rows.iter().filter(|r| r.active).collect();
        assert_eq!(lit.iter().map(|r| r.page).collect::<Vec<_>>(), [Some(Page::DesktopDock)]);
        run_and_check(&mut app, "its page");
        assert!(!app.needs_frame(false), "settled to 0% idle");
        app.go(NavButton::Back);
        assert_eq!((app.page, app.scroller.target()), (Page::DesktopDock, left_at));
        // The sidebar's own row goes back there as well.
        app.go(NavButton::Forward);
        assert_eq!(app.page, Page::WindowButtons);
        app.navigate(Page::DesktopDock);
        assert_eq!(app.page, Page::DesktopDock);
    }

    #[test]
    fn how_the_menu_bar_hides_is_set_and_its_delay_goes_with_it() {
        use shell_core::MenuBarHideMode;
        let mut app = offscreen_app(Page::MenuBar);
        let delay = SliderId::MenuBarRevealDelay;
        for mode in MenuBarHideMode::ALL {
            app.activate(Control::MenuBarHide(mode));
            let appearance = &app.view.appearance;
            assert_eq!(appearance.menu_bar.hide_mode(), mode);
            let row = app.layout.popup(Popup::MenuBarHide).unwrap();
            assert_eq!(row.choices[row.chosen(appearance).unwrap()].0, Control::MenuBarHide(mode));
            assert_eq!(delay.matters(appearance), mode != MenuBarHideMode::Never);
        }
        app.change(|a| delay.set_fraction(a, 0.0));
        let t = settings_strings(shell_core::Language::PtBr);
        let said = |app: &SettingsApp| delay.value_text(&app.view.appearance, false, t);
        assert_eq!(said(&app), t.instant);
        app.change(|a| delay.set_fraction(a, 0.31));
        assert_eq!(said(&app), "300 ms");
    }

    #[test]
    fn the_look_of_the_menu_bar_is_set_and_recedes_when_there_is_nothing_behind_it() {
        use shell_core::{AccentColor, MenuBarBackground, MenuBarShape, MenuBarStyle, MenuBarTone};
        let mut app = offscreen_app(Page::MenuBar);
        app.view.focused = true;
        app.sidebar.snap(&app.layout);
        app.damage = Damage::FULL;
        run_and_check(&mut app, "as it opens");
        for control in [
            Control::MenuBarStyle(MenuBarStyle::LiquidGlass),
            Control::MenuBarShape(MenuBarShape::Floating),
            Control::MenuBarBackground(MenuBarBackground::Always),
            Control::MenuBarTint(Some(AccentColor::Blue)),
            Control::MenuBarTone(MenuBarTone::Dark),
        ] {
            app.activate(control);
            app.damage = Damage::FULL;
        }
        app.change(|a| SliderId::MenuBarOpacity.set_fraction(a, 0.2));
        app.change(|a| SliderId::MenuBarBlur.set_fraction(a, 0.75));
        app.damage = Damage::FULL;
        run_and_check(&mut app, "all of it set");
        let look = app.view.appearance.menu_bar.look;
        let mut asked = shell_core::MenuBarLook {
            style: MenuBarStyle::LiquidGlass,
            shape: MenuBarShape::Floating,
            background: MenuBarBackground::Always,
            tone: MenuBarTone::Dark,
            tint: Some(AccentColor::Blue),
            ..Default::default()
        };
        asked.set_opacity(0.2);
        asked.set_blur(0.75);
        assert_eq!(look, asked);

        let behind = [Popup::MenuBarBackground, Popup::MenuBarTint, Popup::MenuBarTone];
        let dimmed = |app: &SettingsApp, id| {
            app.layout.popup(id).unwrap().dimmed(&app.view.appearance)
        };
        assert!(behind.iter().all(|&id| !dimmed(&app, id)));
        app.activate(Control::MenuBarStyle(MenuBarStyle::Clear));
        assert!(behind.iter().all(|&id| dimmed(&app, id)), "nothing there to set");
        assert!(!SliderId::MenuBarBlur.matters(&app.view.appearance));
        assert!(!dimmed(&app, Popup::MenuBarShape) && !dimmed(&app, Popup::MenuBarStyle));
        app.activate(Control::MenuBarShow);
        assert!(dimmed(&app, Popup::MenuBarStyle), "with no bar at all");
    }

    #[test]
    fn the_row_says_how_many_apps_are_off() {
        let mut appearance = Appearance::default();
        let t = settings_strings(shell_core::Language::PtBr);
        let layout = Layout::new(782, 720, 1.0, 0.0, Page::DesktopDock, t);
        let row = layout.links[0];
        assert!(row.dimmed(&appearance), "nothing to choose while no app has them");
        appearance.window_buttons.on_the_left = true;
        assert!(!row.dimmed(&appearance));
        let mut said = vec![row.value(&appearance, t)];
        for name in ["a.exe", "b.exe"] {
            appearance.window_buttons.left_out.set(AppExe::new(name).unwrap(), true);
            said.push(row.value(&appearance, t));
        }
        assert_eq!(said, ["Todos", "1 desligado", "2 desligados"]);
    }

    #[test]
    fn show_page_ipc_navigates_with_history_and_clears_transient_state() {
        let mut app = offscreen_app(Page::Appearance);
        app.scroller.jump_to(96.0);
        app.set_hovered(Some(Control::Reset));
        app.set_keyboard_focus(Some(Control::Reset));
        assert!(!app.view.nav.can_back);

        assert!(app.apply_ipc_message(SettingsMessage::ShowPage {
            page: Page::MenuBar,
        }));
        assert_eq!(app.page, Page::MenuBar);
        assert_eq!(app.scroller.target(), 0.0);
        assert!(app.view.hovered.is_none());
        assert!(app.view.keyboard_focus.is_none());
        assert!(app.view.nav.can_back);
        assert!(!app.view.nav.can_forward);

        // Back returns to Appearance at its previous scroll offset; Forward returns to MenuBar.
        app.go(NavButton::Back);
        assert_eq!(app.page, Page::Appearance);
        assert_eq!(app.scroller.target(), 96.0);
        assert!(app.view.nav.can_forward);

        app.go(NavButton::Forward);
        assert_eq!(app.page, Page::MenuBar);
        assert!(!app.view.nav.can_forward);
    }

    #[test]
    fn toggling_live_timer_and_spotlight_actions_animates_and_settles_to_idle() {
        let mut app = offscreen_app(Page::MenuBar);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial");
        assert!(app.view.appearance.menu_bar.show_live_timer);
        assert_eq!(
            app.view.appearance.menu_bar.show_next_event,
            shell_core::MenuBarEventMode::Upcoming
        );
        assert!(app.view.appearance.menu_bar.spotlight_quick_actions);

        // Scroll to the lower half of the Menu Bar pane so the live controls are in view.
        app.update_layout(app.layout.max_scroll);
        app.scroller.jump_to(app.layout.scroll);
        app.damage = Damage::FULL;
        run_and_check(&mut app, "scrolled");

        app.activate(Control::MenuBarLiveTimer);
        assert!(!app.view.appearance.menu_bar.show_live_timer);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle live timer");
        assert!(share < 0.25, "toggling live timer drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::MenuBarNextEvent(shell_core::MenuBarEventMode::Soon));
        assert_eq!(
            app.view.appearance.menu_bar.show_next_event,
            shell_core::MenuBarEventMode::Soon
        );

        app.activate(Control::MenuBarNowPlaying);
        assert!(!app.view.appearance.menu_bar.show_now_playing);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle menu bar now playing");
        assert!(
            share < 0.25,
            "toggling now playing drew {share} of the window"
        );
        assert!(!app.needs_frame(false), "settled to 0% idle");

        // Dimming invariant: disabling Menu Bar dims Now Playing while keeping Spotlight controls active.
        app.activate(Control::MenuBarShow);
        assert!(!app.view.appearance.menu_bar.enabled);
        assert_eq!(
            Control::MenuBarNowPlaying.toggle_state(&app.view.appearance),
            Some((false, true))
        );
        assert_eq!(
            Control::SpotlightClipboardHistory.toggle_state(&app.view.appearance),
            Some((true, false))
        );

        // Spotlight dedicated pane controls animate and settle cleanly to 0% idle.
        app.navigate(Page::Spotlight);
        app.damage = Damage::FULL;
        run_and_check(&mut app, "spotlight pane");
        app.activate(Control::SpotlightQuickActions);
        assert!(!app.view.appearance.menu_bar.spotlight_quick_actions);
        let share = run_and_check(&mut app, "toggle spotlight quick actions");
        assert!(share < 0.25);
        assert!(!app.needs_frame(false));

        app.activate(Control::SpotlightOpenWindows);
        assert!(!app.view.appearance.menu_bar.spotlight_open_windows);
        run_and_check(&mut app, "toggle spotlight open windows");
        assert!(!app.needs_frame(false));

        app.activate(Control::SpotlightClipboardHistory);
        assert!(!app.view.appearance.menu_bar.spotlight_clipboard_history);
        run_and_check(&mut app, "toggle spotlight clipboard history");
        assert!(!app.needs_frame(false));

        app.activate(Control::SpotlightShortcut(
            shell_core::SpotlightHotkey::CtrlSpace,
        ));
        assert_eq!(
            app.view.appearance.menu_bar.spotlight_hotkey,
            shell_core::SpotlightHotkey::CtrlSpace
        );
        // Disabling Spotlight shortcut dims the shortcut selector popup.
        app.activate(Control::SpotlightHotkey);
        assert!(
            app.layout
                .popup(Popup::SpotlightShortcut)
                .unwrap()
                .dimmed(&app.view.appearance)
        );
    }

    #[test]
    fn wallpaper_pane_controls_fit_mode_and_dynamic_toggle_settle_idle() {
        let mut app = offscreen_app(Page::Wallpaper);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial wallpaper");

        app.activate(Control::WallpaperFit(shell_core::WallpaperFit::Fit));
        assert_eq!(app.view.general.wallpaper_fit, shell_core::WallpaperFit::Fit);
        run_and_check(&mut app, "wallpaper fit");
        assert!(!app.needs_frame(false));

        app.activate(Control::WallpaperDynamic);
        assert!(app.view.general.dynamic_wallpaper);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle dynamic wallpaper");
        assert!(share < 0.25);
        assert!(!app.needs_frame(false), "settled to 0% idle");
    }

    #[test]
    fn sidebar_search_filters_jumps_to_control_records_history_and_settles_idle() {
        let mut app = offscreen_app(Page::Appearance);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial");

        // Focus search and type "clipboard history".
        app.focus_search();
        assert!(app.view.search.focused);
        app.set_search_query("clipboard history".into());
        assert!(!app.view.search.results.is_empty());
        assert_eq!(app.view.search.results[0].page, Page::Spotlight);
        assert_eq!(
            app.view.search.results[0].control,
            Some(Control::SpotlightClipboardHistory)
        );
        run_and_check(&mut app, "search results rendered");
        assert!(!app.needs_frame(false), "search view settles to 0% idle");

        // Activating the result jumps to Spotlight, focuses Clipboard History, scrolls it into view,
        // clears search, and records Back history to Appearance.
        app.activate_search_result(0);
        assert_eq!(app.page, Page::Spotlight);
        assert!(app.view.search.field.is_empty());
        assert!(!app.view.search.focused);
        assert_eq!(
            app.view.keyboard_focus,
            Some(Control::SpotlightClipboardHistory)
        );
        assert!(app.view.nav.can_back);
        run_and_check(&mut app, "jumped to searched control");
        assert!(!app.needs_frame(false), "post-jump settles to 0% idle");

        // Back button returns cleanly to Appearance.
        app.go(NavButton::Back);
        assert_eq!(app.page, Page::Appearance);
    }

    #[test]
    fn general_pane_toggles_and_profile_buttons_work_and_settle_idle() {
        let mut app = offscreen_app(Page::General);
        app.view.focused = true;
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial general");

        assert!(
            app.layout
                .controls
                .iter()
                .any(|(c, _)| *c == Control::GeneralAutostart)
        );
        assert!(
            app.layout
                .controls
                .iter()
                .any(|(c, _)| *c == Control::GeneralReplaceTaskbar)
        );
        assert!(
            app.layout
                .controls
                .iter()
                .any(|(c, _)| *c == Control::GeneralExportProfile)
        );
        assert!(
            app.layout
                .controls
                .iter()
                .any(|(c, _)| *c == Control::GeneralImportProfile)
        );

        app.activate(Control::GeneralAutostart);
        assert!(app.view.general.autostart);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle autostart");
        assert!(share < 0.25, "toggling autostart drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");

        app.activate(Control::GeneralReplaceTaskbar);
        assert!(app.view.general.replace_taskbar);
        app.activate(Control::GeneralRunAsAdmin);
        assert!(app.view.general.run_as_admin);
        // An account that cannot be an administrator's has nothing to switch on.
        app.view.general.run_as_admin = false;
        app.view.general.may_be_admin = false;
        app.activate(Control::GeneralRunAsAdmin);
        assert!(!app.view.general.run_as_admin);
        app.activate(Control::GeneralTools);
        assert!(app.view.general.tool_control);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle replace taskbar");
        assert!(share < 0.25, "toggling replace taskbar drew {share} of the window");
        assert!(!app.needs_frame(false), "settled to 0% idle");
    }

    /// Mako asked the user, who said no: the switch they had just turned on goes back.
    #[test]
    fn a_no_to_tools_turns_the_switch_back_off() {
        let mut app = offscreen_app(Page::General);
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial general");
        app.activate(Control::GeneralTools);
        run_and_check(&mut app, "tools on");

        let forward =
            app.apply_ipc_message(SettingsMessage::ToolControlChanged { enabled: false });
        assert!(!forward, "Settings stays where it is");
        assert!(!app.view.general.tool_control);
        assert!(app.needs_frame(false), "the knob goes back");
        let share = run_and_check(&mut app, "tools refused");
        assert!(share < 0.25, "it drew {share} of the window");

        app.apply_ipc_message(SettingsMessage::ToolControlChanged { enabled: false });
        assert!(!app.needs_frame(false), "nothing to draw for what it knew");
    }

    #[test]
    fn defaults_pane_navigation_toggles_restore_and_settle_idle() {
        let mut app = offscreen_app(Page::Appearance);
        app.view.focused = true;
        app.navigate(Page::Defaults);
        assert_eq!(app.page, Page::Defaults);
        assert!(app.view.nav.can_back);
        assert!(!app.view.nav.can_forward);
        app.damage = Damage::FULL;
        run_and_check(&mut app, "initial defaults");

        for expected in [
            Control::Defaults(DefaultsControl::FinderWinE),
            Control::Defaults(DefaultsControl::FinderMakoFolders),
            Control::Defaults(DefaultsControl::FinderEveryApp),
            Control::Defaults(DefaultsControl::FinderSystem),
            Control::Defaults(DefaultsControl::ActivityShortcut),
            Control::Defaults(DefaultsControl::CalculatorKey),
            Control::Defaults(DefaultsControl::ActivitySystem),
            Control::Defaults(DefaultsControl::MediaSystem),
            Control::GeneralReplaceTaskbar,
            Control::ToggleLauncherKey,
            Control::ToggleWindowSwitcher,
            Control::Clips(ClipsControl::WinV),
            Control::Popup(Popup::ClipsKeep),
            Control::Clips(ClipsControl::AcrossRestarts),
            Control::Clips(ClipsControl::Clear),
            Control::Defaults(DefaultsControl::EmojiKey),
            Control::Defaults(DefaultsControl::EmojiPack),
            Control::Defaults(DefaultsControl::EmojiNoto),
            Control::Defaults(DefaultsControl::RestoreWindows),
        ] {
            assert!(
                app.layout.controls.iter().any(|(c, _)| *c == expected),
                "expected {expected:?} in Default Apps hit list and Tab order"
            );
        }

        // Runtime toggles flip, animate with localized damage, and settle to 0% idle.
        app.activate(Control::Defaults(DefaultsControl::FinderWinE));
        assert!(app.view.appearance.defaults.finder_win_e);
        assert!(app.needs_frame(false));
        let share = run_and_check(&mut app, "toggle Win+E");
        assert!(share < 0.25, "toggling Win+E drew {share} of the window");
        assert!(!app.needs_frame(false), "Win+E settled to 0% idle");

        app.activate(Control::Defaults(DefaultsControl::FinderMakoFolders));
        assert!(!app.view.appearance.defaults.finder_for_mako_folders);
        app.activate(Control::Defaults(DefaultsControl::ActivityShortcut));
        assert!(app.view.appearance.defaults.activity_ctrl_shift_esc);
        app.activate(Control::Defaults(DefaultsControl::CalculatorKey));
        assert!(app.view.appearance.defaults.calculator_key);
        run_and_check(&mut app, "toggle folders and activity shortcut");
        assert!(!app.needs_frame(false), "runtime toggles settled to 0% idle");

        // OS-backed switches toggle when binaries are present.
        app.activate(Control::Defaults(DefaultsControl::FinderSystem));
        assert!(app.view.general.finder_system_default);
        app.activate(Control::Defaults(DefaultsControl::ActivitySystem));
        assert!(app.view.general.activity_system_default);
        app.activate(Control::Defaults(DefaultsControl::MediaSystem));
        assert!(app.view.general.media_system_default);
        run_and_check(&mut app, "toggle OS default handlers");
        assert!(!app.needs_frame(false), "OS toggles settled to 0% idle");

        // The clipboard: emptying it says so, and off there is nothing to set.
        app.activate(Control::Clips(ClipsControl::Clear));
        assert!(app.view.clips_cleared);
        run_and_check(&mut app, "empty the clipboard history");
        app.activate(Control::Clips(ClipsControl::Keep(shell_core::ClipKeep::Day)));
        assert_eq!(app.view.appearance.clipboard.keep, shell_core::ClipKeep::Day);
        run_and_check(&mut app, "keep it for a day");
        app.view.clips_cleared = false;
        app.activate(Control::Clips(ClipsControl::WinV));
        run_and_check(&mut app, "toggle Win+V");
        app.activate(Control::Clips(ClipsControl::Clear));
        app.activate(Control::Clips(ClipsControl::AcrossRestarts));
        assert!(!app.view.clips_cleared, "a dimmed button does nothing");
        assert!(app.view.appearance.clipboard.across_restarts);
        let keep = app.layout.popup(Popup::ClipsKeep).unwrap();
        assert!(keep.dimmed(&app.view.appearance));
        run_and_check(&mut app, "press what is dimmed");
        assert!(!app.needs_frame(false), "the clipboard's rows settled to 0% idle");
        app.activate(Control::Clips(ClipsControl::WinV));
        run_and_check(&mut app, "toggle Win+V back");

        // Google's emojis: nothing to choose until they are here, then the switch comes on.
        let (pack, noto) = (
            Control::Defaults(DefaultsControl::EmojiPack),
            Control::Defaults(DefaultsControl::EmojiNoto),
        );
        let noto_shows = |app: &SettingsApp| noto.toggle_state_with(&app.view.appearance, app.view.general);
        app.activate(noto);
        assert_eq!(noto_shows(&app), Some((false, true)));
        assert!(app.view.appearance.defaults.emoji_noto, "a dimmed switch changes nothing");
        app.activate(pack);
        assert_eq!(app.view.general.emoji_pack, EmojiPack::Coming(0));
        run_and_check(&mut app, "start the download");
        app.show_emoji_pack(EmojiPack::Coming(42));
        let share = run_and_check(&mut app, "the download goes on");
        assert!(share < 0.25, "a step of the download drew {share} of the window");
        assert!(!app.needs_frame(false), "nothing moves between two steps");
        app.activate(pack);
        assert_eq!(app.view.general.emoji_pack, EmojiPack::Missing, "the same button gives it up");
        app.show_emoji_pack(EmojiPack::Failed);
        app.activate(pack);
        app.show_emoji_pack(EmojiPack::Ready);
        assert_eq!(noto_shows(&app), Some((true, false)));
        run_and_check(&mut app, "the download ends");
        app.activate(noto);
        assert_eq!(noto_shows(&app), Some((false, false)));
        run_and_check(&mut app, "back to Windows' emojis");
        app.activate(pack);
        assert_eq!(app.view.general.emoji_pack, EmojiPack::Missing);
        run_and_check(&mut app, "delete them");
        app.activate(Control::Defaults(DefaultsControl::EmojiKey));
        assert!(!app.view.appearance.defaults.emoji_win_dot);
        run_and_check(&mut app, "toggle Win+.");
        assert!(!app.needs_frame(false), "the emojis' rows settled to 0% idle");

        // Restore Windows defaults clears both runtime overrides and OS states.
        app.activate(Control::Defaults(DefaultsControl::RestoreWindows));
        assert_eq!(
            app.view.appearance.defaults,
            DefaultsPreferences { emoji_noto: false, ..DefaultsPreferences::default() }.windows_defaults()
        );
        assert!(!app.view.appearance.clipboard.win_v, "Win+V is Windows' again");
        assert!(!app.view.general.finder_system_default);
        assert!(!app.view.general.activity_system_default);
        assert!(!app.view.general.media_system_default);
        run_and_check(&mut app, "restore Windows defaults");
        assert!(!app.needs_frame(false), "restore settled to 0% idle");

        // Missing sibling binaries block enabling, while still allowing turning off an active one.
        app.view.general.finder_available = false;
        app.view.general.activity_available = false;
        app.view.general.media_available = false;
        app.activate(Control::Defaults(DefaultsControl::FinderSystem));
        app.activate(Control::Defaults(DefaultsControl::ActivitySystem));
        app.activate(Control::Defaults(DefaultsControl::MediaSystem));
        assert!(!app.view.general.finder_system_default);
        assert!(!app.view.general.activity_system_default);
        assert!(!app.view.general.media_system_default);

        app.view.general.finder_system_default = true;
        app.activate(Control::Defaults(DefaultsControl::FinderSystem));
        assert!(!app.view.general.finder_system_default);

        // Back / Forward history returns cleanly between Appearance and Defaults.
        app.go(NavButton::Back);
        assert_eq!(app.page, Page::Appearance);
        assert!(app.view.nav.can_forward);
        app.go(NavButton::Forward);
        assert_eq!(app.page, Page::Defaults);
    }

    #[test]
    fn sidebar_search_text_field_supports_caret_selection_and_editing() {
        let mut app = offscreen_app(Page::Appearance);
        app.focus_search();
        assert!(app.view.search.focused);
        for ch in "dock".chars() {
            assert_eq!(app.view.search.field.char(ch), FieldEvent::Edited);
        }
        app.refresh_search_results();
        assert_eq!(app.view.search.field.text(), "dock");
        assert!(!app.view.search.results.is_empty());

        // Select all & replace via TextField (previously impossible with raw String push/pop).
        app.view.search.field.select_all();
        assert_eq!(app.view.search.field.selected_text(), "dock");
        assert_eq!(app.view.search.field.char('g'), FieldEvent::Edited);
        app.refresh_search_results();
        assert_eq!(app.view.search.field.text(), "g");

        // Clearing resets query and results cleanly.
        app.set_search_query(String::new());
        assert!(app.view.search.field.is_empty());
        assert!(app.view.search.results.is_empty());
    }

    #[test]
    fn glass_buttons_and_preset_pill_animate_and_settle_idle() {
        let mut app = offscreen_app(Page::Appearance);
        app.damage = Damage::FULL;
        draw_and_check(&mut app, "initial Appearance frame");
        let reset_rect = app
            .layout
            .presets
            .iter()
            .find_map(|&(c, r)| (c == Control::Reset).then_some(r))
            .expect("Reset button on Appearance pane");
        app.pointer_moved(reset_rect.center_x(), reset_rect.center_y(), false);
        assert!(app.view.buttons.is_moving());
        run_and_check(&mut app, "hover glass Reset button");
        assert!(!app.needs_frame(false), "Reset button settles to 0% idle");

        // Switch preset and verify gliding pill animates and settles cleanly.
        let frosted = app
            .layout
            .presets
            .iter()
            .find_map(|&(c, _)| match c {
                Control::Preset(p) if p.apply(app.view.appearance.glass) != app.view.appearance.glass => {
                    Some(c)
                }
                _ => None,
            })
            .expect("another glass preset on Appearance pane");
        app.activate(frosted);
        assert!(app.preset_pill.is_moving());
        run_and_check(&mut app, "glide glass preset pill");
        assert!(!app.needs_frame(false), "preset pill settles to 0% idle");
    }

    #[test]
    fn reduced_motion_snaps_scroller_presets_and_buttons_immediately() {
        let mut app = offscreen_app(Page::Appearance);
        let mut appearance = app.view.appearance;
        appearance.reduce_motion = true;
        app.set_appearance(appearance);
        assert!(app.reduced_motion());

        // Scrolling snaps immediately to the target offset.
        app.scroll_by(40.0);
        assert!((app.scroller.offset() - app.scroller.target()).abs() < 1e-3);

        // Switching presets snaps the gliding pill immediately without requesting frames.
        let other = app
            .layout
            .presets
            .iter()
            .find_map(|&(c, _)| match c {
                Control::Preset(p) if p.apply(app.view.appearance.glass) != app.view.appearance.glass => {
                    Some(c)
                }
                _ => None,
            })
            .expect("another glass preset");
        app.activate(other);
        assert!(!app.preset_pill.is_moving());

        // Hovering and kicking a glass button does not start spring loops under reduced motion.
        let reset_rect = app
            .layout
            .presets
            .iter()
            .find_map(|&(c, r)| (c == Control::Reset).then_some(r))
            .expect("Reset button");
        app.pointer_moved(reset_rect.center_x(), reset_rect.center_y(), false);
        app.view.buttons.kick(Control::Reset);
        assert!(!app.view.buttons.is_moving());
    }

    #[test]
    fn tab_on_empty_control_list_does_not_panic() {
        let mut app = offscreen_app(Page::WindowButtons);
        app.layout.controls.clear();
        app.select_next_control(false);
        app.select_next_control(true);
        assert!(app.view.keyboard_focus.is_none());
    }
    #[test]
    fn the_menu_bar_lists_the_panes_and_opens_them() {
        use crate::app_menus::testing::{assert_sound, can, command, is_on};

        let mut app = offscreen_app(Page::General);
        let (s, t) = (app.layout.strings, shell_core::i18n::app_menu_strings(shell_core::Language::EnUs));
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(is_on(&menus, s.general) && !can(&menus, t.back));

        let dock = command(&menus, s.desktop_dock);
        app.navigate(app.menu_actions.get(dock).unwrap());
        let menus = app.app_menus();
        assert!(is_on(&menus, s.desktop_dock) && can(&menus, t.back));
        assert!(!can(&menus, t.forward));
    }
}

//! Mako Space (`mako-space.exe`): native macOS-style space launch tracker powered by
//! Launch Library 2 v2.3.0 with minimalist Apple list view and rich mission detail view.

mod http;
mod layout;
mod map;
mod menus;
mod scene;
mod worker;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use mako_chrome::{ChromeAction, ChromeAnimation};
use mako_ui::canvas::ClipRect;
use mako_ui::geom::RectF;
use mako_ui::widgets::chrome::{Lights, NavButton, NavState};
use shell_core::app_menus::AppMenu;
use shell_core::i18n::{Language, space_strings, ui_strings};
use shell_core::{Appearance, DockConfig, IconBitmap, MonitorMetrics, ScreenRect};
use shell_ports::{FontSourcePort, PortError, SystemFonts};
use space_core::{
    Launch, LaunchFilter, NavHistory, PREFS_FILE, SpacePrefs, SpaceViewRoute, filter_launches,
    load_prefs, save_prefs,
};
use windows::Win32::System::Time::{DYNAMIC_TIME_ZONE_INFORMATION, GetDynamicTimeZoneInformation};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

use crate::app_menus::Actions;
use crate::app_kit::wallpaper::WallpaperProbe;
use crate::app_window::{WinModifiers, vk, windows_apps_use_dark_theme};
use crate::dpi::pointer_monitor_metrics;
use crate::finder_fonts::Win32FontSource;
use crate::finder_ipc::SpaceIpcServer;
use crate::settings::{default_dock_config_path, dock_config_path};
use crate::app_window::{
    AppWindowConfig, AppWakeHandle, MakoAppWindow, AppWindowEvent, AppWindowHandler,
    WinCursor,
};
use crate::tracker::to_wide_null;
use crate::{all_monitors_metrics, system_ui_language};

use self::layout::{Control, Layout, build_layout};
use self::map::{MapViewport, TileKey};
use self::scene::{Scene, SpaceView};
use self::worker::{SpaceWorker, WorkerEvent, unix_ms_now};

const DEFAULT_SIZE: (f32, f32) = (1060.0, 720.0);
const WHEEL_STEP: f32 = 64.0;
const PRESENT_ATTEMPTS: u8 = 3;

/// Dirty region tracker so hover, traffic lights, scroll, and 1 Hz countdown ticks
/// only redraw and upload the exact changed pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Damage {
    #[default]
    Clean,
    Lights,
    Sidebar,
    Toolbar,
    Content,
    Full,
}

impl Damage {
    fn mark(&mut self, next: Self) {
        *self = match (*self, next) {
            (Self::Clean, n) => n,
            (cur, n) if cur == n => cur,
            _ => Self::Full,
        };
    }

    fn is_dirty(self) -> bool {
        self != Self::Clean
    }
}

fn outer_screen_rect(rect: RectF, max_w: u32, max_h: u32) -> ScreenRect {
    let x0 = (rect.x.floor() as i32).clamp(0, max_w as i32);
    let y0 = (rect.y.floor() as i32).clamp(0, max_h as i32);
    let x1 = (rect.right().ceil() as i32).clamp(x0, max_w as i32);
    let y1 = (rect.bottom().ceil() as i32).clamp(y0, max_h as i32);
    ScreenRect::new(x0, y0, (x1 - x0).max(1), (y1 - y0).max(1))
}

const VK_BACK: u16 = 0x08;
const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_ESCAPE: u16 = 0x1B;
const VK_SPACE: u16 = 0x20;
const VK_PRIOR: u16 = 0x21;
const VK_NEXT: u16 = 0x22;
const VK_END: u16 = 0x23;
const VK_HOME: u16 = 0x24;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_F: u16 = 0x46;
const VK_OEM_4: u16 = 0xDB; // '['
const VK_OEM_6: u16 = 0xDD; // ']'
const VK_BROWSER_BACK: u16 = 0xA6;
const VK_BROWSER_FORWARD: u16 = 0xA7;

fn default_prefs_path() -> PathBuf {
    default_dock_config_path().with_file_name(PREFS_FILE)
}

/// Local timezone offset from UTC in minutes (e.g. `-180` for UTC-3).
fn local_tz_offset_minutes() -> i32 {
    let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
    // SAFETY: `info` is a valid zero-initialized `DYNAMIC_TIME_ZONE_INFORMATION`.
    let state = unsafe { GetDynamicTimeZoneInformation(&mut info) };
    let bias = match state {
        1 => info.Bias + info.StandardBias,
        2 => info.Bias + info.DaylightBias,
        _ => info.Bias,
    };
    // Windows Bias is UTC = local + bias, so local = UTC - bias.
    -bias
}

fn open_external_url(url: &str) {
    let trimmed = url.trim();
    if !(trimmed.starts_with("https://") || trimmed.starts_with("http://")) {
        return;
    }
    let op = to_wide_null("open");
    let target = to_wide_null(trimmed);
    // SAFETY: Standard Win32 ShellExecuteW with validated http/https URL.
    unsafe {
        let _ = ShellExecuteW(
            None,
            PCWSTR(op.as_ptr()),
            PCWSTR(target.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn load_shell_appearance() -> Appearance {
    DockConfig::load_or_create(&dock_config_path())
        .map(|cfg| cfg.appearance())
        .unwrap_or_default()
}

fn opening_rect(
    stored: Option<(i32, i32, i32, i32)>,
    work_areas: &[ScreenRect],
    primary: MonitorMetrics,
) -> ScreenRect {
    if let Some((x, y, w, h)) = stored {
        let r = ScreenRect::new(x, y, w.max(720), h.max(480));
        if work_areas.iter().any(|wa| {
            r.x < wa.x + wa.width - 80
                && r.x + r.width > wa.x + 80
                && r.y < wa.y + wa.height - 60
                && r.y + r.height > wa.y
        }) {
            return r;
        }
    }
    let s = primary.dpi_scale.max(1.0);
    let w = (DEFAULT_SIZE.0 * s).round() as i32;
    let h = (DEFAULT_SIZE.1 * s).round() as i32;
    let wa = primary.work_area;
    let w = w.min(wa.width - 40).max(720);
    let h = h.min(wa.height - 40).max(480);
    ScreenRect::new(wa.x + (wa.width - w) / 2, wa.y + (wa.height - h) / 2, w, h)
}

/// Runs the native Mako Space application (`mako-space.exe`).
pub fn run_space_app() -> Result<(), PortError> {
    let appearance = load_shell_appearance();
    let os_dark = windows_apps_use_dark_theme();
    let host_dark = appearance.interface.dark(os_dark);
    let system_lang = system_ui_language();

    let prefs_path = default_prefs_path();
    let prefs = load_prefs(&prefs_path);
    let monitors = all_monitors_metrics();
    let work_areas: Vec<ScreenRect> = monitors.iter().map(|m| m.metrics.work_area).collect();
    let primary = pointer_monitor_metrics();
    let rect = opening_rect(prefs.window_rect, &work_areas, primary);

    let fonts: SystemFonts = Win32FontSource.load_ui_fonts();
    let mut window = MakoAppWindow::create(&AppWindowConfig::space(rect, host_dark, true))?;
    let (w, h, scale) = window.client_size_and_dpi();

    let (ipc_tx, ipc_rx) = mpsc::channel();
    let mut app = SpaceApp::new(
        &fonts,
        appearance,
        os_dark,
        system_lang,
        prefs,
        prefs_path,
        w,
        h,
        scale,
        ipc_rx,
    );

    loop {
        let wake = window.wake_handle();
        let _ipc = SpaceIpcServer::start(ipc_tx.clone(), wake);
        app.start_workers(window.window_rect(), wake);
        let (cw, ch, cs) = window.client_size_and_dpi();
        app.set_size_and_scale(cw, ch, cs);

        let opening = !window.is_visible();
        if !opening {
            window.focus_and_restore();
        }
        app.focused = opening || window.is_active();
        let changed = app.lights.state.on_focus_changed(app.focused)
            | app.lights.state.on_maximized_changed(window.is_maximized());
        app.lights_changed(changed);
        app.damage = Damage::Full;
        app.paint(&mut window);
        window.run_event_loop(&mut app);
        app.stop_ticker();

        if app.closing || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS {
            return Ok(());
        }
        let cur_rect = window.window_rect();
        drop(window);
        window = MakoAppWindow::create(&AppWindowConfig::space(cur_rect, app.is_dark(), false))?;
        app.present_failures = 0;
        app.damage = Damage::Full;
    }
}

/// 1 Hz wake ticker for live countdowns — sleeps cleanly between whole seconds (0% idle CPU/GPU).
struct SecondTicker {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl SecondTicker {
    fn start(wake: AppWakeHandle) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("mako-space-clock".into())
            .spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    let now_ms = unix_ms_now().max(0) as u64;
                    let wait_ms = (1_000 - (now_ms % 1_000)).clamp(50, 1_000);
                    thread::sleep(Duration::from_millis(wait_ms));
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    wake.wake();
                }
            })
            .ok();
        Self { stop, handle }
    }
}

impl Drop for SecondTicker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.handle.take();
    }
}

struct SpaceApp {
    scene: Scene,
    appearance: Appearance,
    os_dark: bool,
    system_lang: Language,
    prefs: SpacePrefs,
    prefs_path: PathBuf,
    width: u32,
    height: u32,
    /// The window fills its monitor's work area.
    maximized: bool,
    scale: f32,
    focused: bool,
    closing: bool,
    /// What the rows of its menus on the menu bar do.
    menu_actions: Actions<Control>,
    lights: Lights,
    chrome_anim: ChromeAnimation,
    lights_tick: Option<Instant>,
    nav: NavHistory,
    filter: LaunchFilter,
    active_provider: Option<String>,
    search_query: String,
    search_focused: bool,
    hovered: Option<Control>,
    pressed: Option<Control>,
    keyboard_focus: Option<Control>,
    scroll_y: f32,
    launches: Vec<Launch>,
    filtered_indices: Vec<usize>,
    top_providers: Vec<(String, usize)>,
    total_count: usize,
    syncing: bool,
    sync_failed: bool,
    rate_limited: bool,
    fetched_at_unix_ms: i64,
    last_tick_sec: i64,
    tz_offset_minutes: i32,
    images: HashMap<String, IconBitmap>,
    map_tiles: HashMap<TileKey, IconBitmap>,
    map_viewport: MapViewport,
    map_drag: Option<(f32, f32)>,
    worker: Option<SpaceWorker>,
    ticker: Option<SecondTicker>,
    ipc_rx: Receiver<shell_ipc::SpaceMessage>,
    wallpaper_probe: WallpaperProbe,
    wallpaper_dirty: bool,
    backdrop_luma: Option<f32>,
    layout: Option<Layout>,
    pixels: Vec<u32>,
    damage: Damage,
    present_failures: u8,
    cursor: WinCursor,
}

impl SpaceApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        fonts: &SystemFonts,
        appearance: Appearance,
        os_dark: bool,
        system_lang: Language,
        prefs: SpacePrefs,
        prefs_path: PathBuf,
        width: u32,
        height: u32,
        scale: f32,
        ipc_rx: Receiver<shell_ipc::SpaceMessage>,
    ) -> Self {
        let lights = Lights::default();
        let chrome_anim = ChromeAnimation::from_state(&lights.state);
        let mut app = Self {
            scene: Scene::new(fonts),
            appearance,
            os_dark,
            system_lang,
            prefs,
            prefs_path,
            width: width.max(1),
            height: height.max(1),
            maximized: false,
            scale: scale.max(1.0),
            focused: true,
            closing: false,
            menu_actions: Actions::default(),
            lights,
            chrome_anim,
            lights_tick: None,
            nav: NavHistory::default(),
            filter: LaunchFilter::All,
            active_provider: None,
            search_query: String::new(),
            search_focused: false,
            hovered: None,
            pressed: None,
            keyboard_focus: None,
            scroll_y: 0.0,
            launches: Vec::new(),
            filtered_indices: Vec::new(),
            top_providers: Vec::new(),
            total_count: 0,
            syncing: true,
            sync_failed: false,
            rate_limited: false,
            fetched_at_unix_ms: 0,
            last_tick_sec: unix_ms_now() / 1_000,
            tz_offset_minutes: local_tz_offset_minutes(),
            images: HashMap::new(),
            map_tiles: HashMap::new(),
            map_viewport: MapViewport::default(),
            map_drag: None,
            worker: None,
            ticker: None,
            ipc_rx,
            wallpaper_probe: WallpaperProbe::default(),
            wallpaper_dirty: true,
            backdrop_luma: None,
            layout: None,
            pixels: Vec::new(),
            damage: Damage::Full,
            present_failures: 0,
            cursor: WinCursor::Arrow,
        };
        app.rebuild_layout();
        app
    }

    fn lights_changed(&mut self, changed: bool) {
        if changed {
            self.chrome_anim.sync_targets(&self.lights.state);
            self.lights.anim = self.chrome_anim.snapshot();
            self.damage.mark(Damage::Lights);
        }
    }

    fn mark_control(&mut self, ctrl: Option<&Control>) {
        match ctrl {
            None => {}
            Some(Control::SidebarLaunches | Control::SidebarProvider(_)) => {
                self.damage.mark(Damage::Sidebar);
            }
            Some(
                Control::Nav(_)
                | Control::Filter(_)
                | Control::SearchField
                | Control::SearchClear,
            ) => {
                self.damage.mark(Damage::Toolbar);
            }
            Some(
                Control::HeroLaunch(_)
                | Control::LaunchRow(_)
                | Control::Retry
                | Control::OpenUrl(_)
                | Control::MapStyle(_)
                | Control::MapZoomIn
                | Control::MapZoomOut
                | Control::MapRecenter
                | Control::MapExpand,
            ) => {
                self.damage.mark(Damage::Content);
            }
        }
    }

    fn scroll_to(&mut self, next_y: f32) {
        let Some(max_scroll) = self.layout.as_ref().map(|l| l.max_scroll) else {
            return;
        };
        let clamped = next_y.clamp(0.0, max_scroll);
        let delta = self.scroll_y - clamped;
        if delta.abs() < 0.25 {
            return;
        }
        self.scroll_y = clamped;
        if let Some(layout) = self.layout.as_mut() {
            layout.shift_scroll(delta);
        }
        self.queue_visible_images();
        self.damage.mark(Damage::Content);
    }

    fn language(&self) -> Language {
        self.appearance.menu_bar.language.resolve(self.system_lang)
    }

    fn is_dark(&self) -> bool {
        self.appearance.interface.dark(self.os_dark)
    }

    fn start_workers(&mut self, win_rect: ScreenRect, wake: AppWakeHandle) {
        if self.worker.is_none() {
            self.worker = Some(SpaceWorker::spawn(wake));
        }
        if self.ticker.is_none() {
            self.ticker = Some(SecondTicker::start(wake));
        }
        self.wallpaper_dirty = true;
        self.wallpaper_probe.load(win_rect, wake);
    }

    fn stop_ticker(&mut self) {
        self.ticker = None;
    }

    fn set_size_and_scale(&mut self, w: u32, h: u32, scale: f32) {
        self.width = w.max(1);
        self.height = h.max(1);
        self.scale = scale.max(1.0);
        self.rebuild_layout();
        self.damage = Damage::Full;
    }

    fn refilter(&mut self, reset_scroll: bool) {
        self.filtered_indices = filter_launches(
            &self.launches,
            self.filter,
            self.active_provider.as_deref(),
            &self.search_query,
        );
        self.top_providers = space_core::state::top_agencies(&self.launches, 6);
        if reset_scroll {
            self.scroll_y = 0.0;
        }
        self.rebuild_layout();
        self.queue_visible_images();
        self.damage = Damage::Full;
    }

    fn rebuild_layout(&mut self) {
        let lang = self.language();
        shell_core::set_active_language(lang);
        let strings = space_strings(lang);
        let ui = ui_strings(lang);
        let layout = build_layout(
            self.width,
            self.height,
            self.scale,
            self.nav.current_route(),
            &self.launches,
            &self.filtered_indices,
            &self.top_providers,
            self.active_provider.as_deref(),
            !self.search_query.is_empty(),
            self.map_viewport.expanded,
            self.scroll_y,
            self.tz_offset_minutes,
            &ui.months_short,
            strings,
            &mut self.scene.text,
        );
        self.scroll_y = self.scroll_y.clamp(0.0, layout.max_scroll);
        self.layout = Some(layout);
    }

    /// Requests asynchronous image downloads only for visible cards + detail hero.
    fn queue_visible_images(&mut self) {
        let (Some(worker), Some(layout)) = (self.worker.as_mut(), self.layout.as_ref()) else {
            return;
        };
        let vp = layout.content_viewport;
        if let Some((_, idx, hr)) = &layout.hero_rect
            && hr.bottom() >= vp.y - 200.0
            && hr.y <= vp.bottom() + 200.0
            && let Some(url) = self.launches[*idx].best_image_url()
        {
            let key = format!("hero:{}", self.launches[*idx].id);
            worker.request_image(
                key,
                url,
                (hr.width.round() as u32).clamp(320, 1280),
                (hr.height.round() as u32).clamp(160, 560),
            );
        }
        for row in &layout.rows {
            if row.rect.bottom() >= vp.y - 240.0
                && row.rect.y <= vp.bottom() + 240.0
                && let Some(url) = self.launches[row.launch_idx].best_thumbnail_url()
            {
                let key = format!("thumb:{}", row.launch_id);
                let px = (row.thumb_rect.width.round() as u32).clamp(48, 128);
                worker.request_image(key, url, px, px);
            }
        }
        if let Some(detail) = &layout.detail {
            let launch = &self.launches[detail.launch_idx];
            if let Some(url) = launch.best_image_url() {
                let key = format!("hero:{}", launch.id);
                worker.request_image(
                    key,
                    url,
                    (detail.hero_rect.width.round() as u32).clamp(480, 1280),
                    (detail.hero_rect.height.round() as u32).clamp(220, 560),
                );
            }
            if let Some(map) = &detail.map_card {
                self.map_viewport.focus_launch(&launch.id, map.lat, map.lon);
                let dark = self.appearance.interface.dark(self.os_dark);
                let needed: Vec<TileKey> = self
                    .map_viewport
                    .visible_tiles(map.rect, self.scale, dark)
                    .into_iter()
                    .filter(|t| !self.map_tiles.contains_key(t))
                    .collect();
                if !needed.is_empty() {
                    worker.request_visible_tiles(&needed);
                }
            }
        }
    }

    fn navigate_to(&mut self, route: SpaceViewRoute) {
        self.nav.navigate(route, self.scroll_y);
        self.reset_transient_state(0.0);
    }

    fn go_back(&mut self) {
        if let Some((_, restored_scroll)) = self.nav.go_back(self.scroll_y) {
            self.reset_transient_state(restored_scroll);
        }
    }

    fn go_forward(&mut self) {
        if let Some((_, restored_scroll)) = self.nav.go_forward(self.scroll_y) {
            self.reset_transient_state(restored_scroll);
        }
    }

    fn reset_transient_state(&mut self, scroll: f32) {
        self.hovered = None;
        self.pressed = None;
        self.map_drag = None;
        self.keyboard_focus = None;
        self.search_focused = false;
        self.scroll_y = scroll;
        if let Some(worker) = self.worker.as_mut() {
            let keep: HashSet<TileKey> = self.map_tiles.keys().copied().collect();
            worker.clear_pending_tiles(&keep);
        }
        self.rebuild_layout();
        self.queue_visible_images();
        self.damage = Damage::Full;
    }

    fn activate_control(&mut self, ctrl: Control) {
        match ctrl {
            Control::Nav(NavButton::Back) => self.go_back(),
            Control::Nav(NavButton::Forward) => self.go_forward(),
            Control::SidebarLaunches => {
                self.active_provider = None;
                self.search_query.clear();
                self.filter = LaunchFilter::All;
                self.navigate_to(SpaceViewRoute::List);
                self.refilter(true);
            }
            Control::SidebarProvider(agency) => {
                self.active_provider = agency;
                if !matches!(self.nav.current_route(), SpaceViewRoute::List) {
                    self.navigate_to(SpaceViewRoute::List);
                }
                self.refilter(true);
            }
            Control::Retry => {
                if self.launches.is_empty() {
                    self.syncing = true;
                    self.sync_failed = false;
                    self.rate_limited = false;
                    if let Some(worker) = &self.worker {
                        worker.request_retry_if_empty();
                    }
                    self.damage.mark(Damage::Content);
                }
            }
            Control::Filter(f) => {
                if self.filter != f {
                    self.filter = f;
                    self.refilter(true);
                }
            }
            Control::SearchField => {
                self.search_focused = true;
                self.keyboard_focus = Some(Control::SearchField);
                self.damage.mark(Damage::Toolbar);
            }
            Control::SearchClear => {
                self.search_query.clear();
                self.search_focused = true;
                self.refilter(true);
            }
            Control::HeroLaunch(id) | Control::LaunchRow(id) => {
                self.navigate_to(SpaceViewRoute::Detail(id));
            }
            Control::OpenUrl(url) => {
                open_external_url(&url);
            }
            Control::MapStyle(style) => {
                if self.map_viewport.style != style {
                    self.map_viewport.style = style;
                    if let Some(worker) = self.worker.as_mut() {
                        let keep: HashSet<TileKey> = self.map_tiles.keys().copied().collect();
                        worker.clear_pending_tiles(&keep);
                    }
                    self.queue_visible_images();
                    self.damage.mark(Damage::Content);
                }
            }
            Control::MapZoomIn => {
                if let Some(map_rect) = self
                    .layout
                    .as_ref()
                    .and_then(|l| l.detail.as_ref())
                    .and_then(|d| d.map_card.as_ref())
                    .map(|m| m.rect)
                {
                    self.map_viewport
                        .zoom_at(1.0, map_rect.center_x(), map_rect.center_y(), map_rect, self.scale);
                    self.queue_visible_images();
                    self.damage.mark(Damage::Content);
                }
            }
            Control::MapZoomOut => {
                if let Some(map_rect) = self
                    .layout
                    .as_ref()
                    .and_then(|l| l.detail.as_ref())
                    .and_then(|d| d.map_card.as_ref())
                    .map(|m| m.rect)
                {
                    self.map_viewport
                        .zoom_at(-1.0, map_rect.center_x(), map_rect.center_y(), map_rect, self.scale);
                    self.queue_visible_images();
                    self.damage.mark(Damage::Content);
                }
            }
            Control::MapRecenter => {
                self.map_viewport.recenter();
                self.queue_visible_images();
                self.damage.mark(Damage::Content);
            }
            Control::MapExpand => {
                self.map_viewport.expanded = !self.map_viewport.expanded;
                self.rebuild_layout();
                self.queue_visible_images();
                self.damage.mark(Damage::Content);
            }
        }
    }

    fn is_animating(&self) -> bool {
        self.chrome_anim.is_animating()
    }

    fn step_animations(&mut self) {
        let now = Instant::now();
        let dt = self
            .lights_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(0.05));
        if self.chrome_anim.step(dt) {
            self.lights.anim = self.chrome_anim.snapshot();
            self.damage.mark(Damage::Lights);
        }
        self.lights_tick = self.chrome_anim.is_animating().then_some(now);
    }

    fn drain_background(&mut self, window: &mut MakoAppWindow) {
        // Only probe wallpaper luminance when requested (startup, monitor move, wallpaper change),
        // NEVER on every 1-second countdown tick.
        if self.wallpaper_dirty {
            let win_rect = window.window_rect();
            if let Some(luma) = self.wallpaper_probe.luminance(win_rect) {
                self.wallpaper_dirty = false;
                if self.backdrop_luma != Some(luma) {
                    self.backdrop_luma = Some(luma);
                    self.damage.mark(Damage::Sidebar);
                }
            }
        }

        while let Ok(msg) = self.ipc_rx.try_recv() {
            match msg {
                shell_ipc::SpaceMessage::Focus => {
                    window.focus_and_restore();
                }
                shell_ipc::SpaceMessage::AppearanceChanged { appearance } => {
                    self.appearance = appearance;
                    window.set_dark_mode(self.is_dark());
                    self.rebuild_layout();
                    self.queue_visible_images();
                    self.damage = Damage::Full;
                }
            }
        }

        let mut events = Vec::new();
        if let Some(worker) = &self.worker {
            while let Ok(ev) = worker.events.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            match ev {
                WorkerEvent::CacheLoaded {
                    launches,
                    total_count,
                    fetched_at_unix_ms,
                } => {
                    self.launches = launches;
                    self.total_count = total_count;
                    self.fetched_at_unix_ms = fetched_at_unix_ms;
                    self.syncing = false;
                    self.refilter(false);
                }
                WorkerEvent::SyncStarted => {
                    self.syncing = true;
                    self.sync_failed = false;
                    self.rate_limited = false;
                    self.damage.mark(Damage::Sidebar);
                }
                WorkerEvent::PageLoaded {
                    launches,
                    total_count,
                    fetched_at_unix_ms,
                    done,
                } => {
                    self.launches = launches;
                    self.total_count = total_count;
                    self.fetched_at_unix_ms = fetched_at_unix_ms;
                    if done {
                        self.syncing = false;
                    }
                    self.refilter(false);
                }
                WorkerEvent::RateLimited => {
                    self.syncing = false;
                    self.rate_limited = true;
                    self.damage.mark(Damage::Sidebar);
                }
                WorkerEvent::SyncFailed => {
                    self.syncing = false;
                    self.sync_failed = true;
                    self.damage = Damage::Full;
                }
                WorkerEvent::ImageReady { key, bitmap } => {
                    self.images.insert(key, bitmap);
                    self.damage.mark(Damage::Content);
                }
                WorkerEvent::TileReady { tile, bitmap } => {
                    // Cap in-memory tile cache cleanly and keep worker dedup set in sync!
                    if self.map_tiles.len() > 260 {
                        let dark = self.appearance.interface.dark(self.os_dark);
                        let visible: HashSet<TileKey> = self
                            .layout
                            .as_ref()
                            .and_then(|l| l.detail.as_ref())
                            .and_then(|d| d.map_card.as_ref())
                            .map(|m| {
                                self.map_viewport
                                    .visible_tiles(m.rect, self.scale, dark)
                                    .into_iter()
                                    .collect()
                            })
                            .unwrap_or_default();
                        self.map_tiles.retain(|k, _| visible.contains(k));
                        if let Some(worker) = self.worker.as_mut() {
                            let keep: HashSet<TileKey> = self.map_tiles.keys().copied().collect();
                            worker.clear_pending_tiles(&keep);
                        }
                    }
                    self.map_tiles.insert(tile, bitmap);
                    self.damage.mark(Damage::Content);
                }
            }
        }

        // 1 Hz countdown tick: only redraw the content pane (never sidebar or toolbar!).
        let now_sec = unix_ms_now() / 1_000;
        if now_sec != self.last_tick_sec {
            let prev_min = self.last_tick_sec / 60;
            self.last_tick_sec = now_sec;
            if !self.launches.is_empty() {
                self.damage.mark(Damage::Content);
                if now_sec / 60 != prev_min {
                    self.damage.mark(Damage::Sidebar);
                }
            }
        }
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        if self.closing || window.is_minimized() || !self.damage.is_dirty() {
            return;
        }
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 {
            return;
        }
        if self.pixels.len() != w * h {
            self.pixels.resize(w * h, 0);
            self.damage = Damage::Full;
        }
        if self.layout.is_none() {
            self.rebuild_layout();
            self.damage = Damage::Full;
        }
        let Some(layout) = self.layout.as_ref() else {
            return;
        };

        let dirty_screen = match self.damage {
            Damage::Clean => return,
            Damage::Lights => outer_screen_rect(layout.lights_dirty_rect(), self.width, self.height),
            Damage::Sidebar => outer_screen_rect(layout.sidebar_rect, self.width, self.height),
            Damage::Toolbar => outer_screen_rect(layout.toolbar_rect, self.width, self.height),
            Damage::Content => outer_screen_rect(layout.content_viewport, self.width, self.height),
            Damage::Full => ScreenRect::new(0, 0, self.width as i32, self.height as i32),
        };
        let dirty_clip = ClipRect {
            x0: dirty_screen.x,
            y0: dirty_screen.y,
            x1: dirty_screen.x + dirty_screen.width,
            y1: dirty_screen.y + dirty_screen.height,
        };

        let nav_state = NavState {
            can_back: self.nav.can_go_back(),
            can_forward: self.nav.can_go_forward(),
            hovered: match self.hovered {
                Some(Control::Nav(b)) => Some(b),
                _ => None,
            },
            pressed: match self.pressed {
                Some(Control::Nav(b)) => Some(b),
                _ => None,
            },
            focused: match self.keyboard_focus {
                Some(Control::Nav(b)) => Some(b),
                _ => None,
            },
        };

        let view = SpaceView {
            appearance: self.appearance,
            os_dark: self.os_dark,
            has_glass_backdrop: window.has_glass_backdrop(),
            language: self.language(),
            lights: self.lights,
            nav: nav_state,
            route: self.nav.current_route(),
            filter: self.filter,
            search_query: &self.search_query,
            search_focused: self.search_focused,
            hovered: self.hovered.as_ref(),
            pressed: self.pressed.as_ref(),
            keyboard_focus: self.keyboard_focus.as_ref(),
            launches: &self.launches,
            total_count: self.total_count,
            syncing: self.syncing,
            sync_failed: self.sync_failed,
            rate_limited: self.rate_limited,
            fetched_at_unix_ms: self.fetched_at_unix_ms,
            now_unix_ms: unix_ms_now(),
            tz_offset_minutes: self.tz_offset_minutes,
            images: &self.images,
            map_tiles: &self.map_tiles,
            map_viewport: &self.map_viewport,
            backdrop_luma: self.backdrop_luma,
        };

        self.scene.draw(&mut self.pixels, w, h, dirty_clip, layout, &view);
        if window
            .present_rects(self.width, self.height, &self.pixels, &[dirty_screen])
            .is_err()
        {
            self.present_failures = self.present_failures.saturating_add(1);
        } else {
            self.present_failures = 0;
        }
        self.damage = Damage::Clean;
    }

    fn move_keyboard_focus(&mut self, reverse: bool) {
        let Some(layout) = self.layout.as_ref() else {
            return;
        };
        if layout.controls.is_empty() {
            return;
        }
        let len = layout.controls.len();
        let next_idx = match self.keyboard_focus.as_ref() {
            Some(cur) => {
                if let Some(pos) = layout.controls.iter().position(|(c, _)| c == cur) {
                    if reverse {
                        (pos + len - 1) % len
                    } else {
                        (pos + 1) % len
                    }
                } else {
                    0
                }
            }
            None => if reverse { len - 1 } else { 0 },
        };
        let (ctrl, rect) = layout.controls[next_idx].clone();
        let vp = layout.content_viewport;
        let prev = self.keyboard_focus.clone();
        self.search_focused = ctrl == Control::SearchField;
        self.keyboard_focus = Some(ctrl.clone());
        self.mark_control(prev.as_ref());
        self.mark_control(Some(&ctrl));

        if rect.y >= vp.y - self.scroll_y && rect.x >= vp.x {
            if rect.y < vp.y + 12.0 {
                self.scroll_to(self.scroll_y - (vp.y + 12.0 - rect.y));
            } else if rect.bottom() > vp.bottom() - 12.0 {
                self.scroll_to(self.scroll_y + (rect.bottom() - (vp.bottom() - 12.0)));
            }
        }
    }

    fn persist_window_rect(&mut self, window: &MakoAppWindow) {
        if window.is_maximized() {
            return;
        }
        let r = window.window_rect();
        if r.width >= 400 && r.height >= 300 {
            self.prefs.window_rect = Some((r.x, r.y, r.width, r.height));
            let _ = save_prefs(&self.prefs_path, &self.prefs);
        }
    }
}

impl SpaceApp {
    fn is_drag_area(&self, local_x: f32, local_y: f32) -> bool {
        self.layout
            .as_ref()
            .is_some_and(|l| l.is_drag_area(local_x, local_y))
    }
}

impl AppWindowHandler for SpaceApp {
    fn menus(&mut self) -> Vec<AppMenu> {
        self.app_menus()
    }

    fn menu_command(&mut self, window: &mut MakoAppWindow, command: u32) {
        if let Some(control) = self.menu_actions.get(command) {
            self.activate_control(control);
        }
        if self.damage.is_dirty() {
            self.paint(window);
        }
        window.set_animating(self.is_animating());
    }

    /// The marbles, the bar that drags the window, and the edges that size it, as every Mako app
    /// has them on `MakoAppWindow`.
    fn chrome_hit_test(&self, x: f32, y: f32) -> mako_chrome::ChromeHitTarget {
        let light = self.layout.as_ref().and_then(|l| l.lights.hit_button(x, y));
        crate::app_window::standard_chrome_hit_test(
            self.width as f32,
            self.height as f32,
            self.scale,
            true,
            self.maximized,
            x,
            y,
            light,
            self.is_drag_area(x, y),
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        self.cursor
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        match event {
            AppWindowEvent::MouseMove { x, y, .. } => {
                if let Some((lx, ly)) = self.map_drag {
                    let dx = x - lx;
                    let dy = y - ly;
                    self.map_drag = Some((x, y));
                    self.map_viewport.pan_by_pixels(dx, dy, self.scale);
                    self.queue_visible_images();
                    self.damage.mark(Damage::Content);
                } else {
                    let (light_changed, hit) = match self.layout.as_ref() {
                        Some(layout) => (
                            self.lights.state.on_pointer_move(&layout.lights, x, y),
                            layout.hit_test(x, y),
                        ),
                        None => (false, None),
                    };
                    self.lights_changed(light_changed);
                    self.cursor = if hit == Some(Control::SearchField) {
                        WinCursor::Text
                    } else {
                        WinCursor::Arrow
                    };
                    if hit != self.hovered {
                        let prev = std::mem::replace(&mut self.hovered, hit);
                        self.mark_control(prev.as_ref());
                        let cur = self.hovered.clone();
                        self.mark_control(cur.as_ref());
                    }
                }
            }
            AppWindowEvent::MouseLeave => {
                let changed = self.lights.state.on_pointer_leave();
                self.lights_changed(changed);
                let prev = self.hovered.take();
                self.mark_control(prev.as_ref());
                self.cursor = WinCursor::Arrow;
            }
            AppWindowEvent::CaptureLost => {
                self.map_drag = None;
                let prev = self.pressed.take();
                self.mark_control(prev.as_ref());
                if self.lights.state.pressed.take().is_some() {
                    self.lights_changed(true);
                }
            }
            AppWindowEvent::MouseDown { x, y, button, .. } => {
                // Mouse side buttons (XBUTTON1 = 3 -> Back, XBUTTON2 = 4 -> Forward)
                if button == 3 {
                    self.go_back();
                } else if button == 4 {
                    self.go_forward();
                } else if button == 0 {
                    let (light_down, hit, on_map_surface) = match self.layout.as_ref() {
                        Some(layout) => {
                            let h = layout.hit_test(x, y);
                            let in_map = h.is_none()
                                && layout.content_viewport.contains(x, y)
                                && layout
                                    .detail
                                    .as_ref()
                                    .and_then(|d| d.map_card.as_ref())
                                    .is_some_and(|m| m.rect.contains(x, y));
                            (
                                self.lights.state.on_pointer_down(&layout.lights, x, y),
                                h,
                                in_map,
                            )
                        }
                        None => (false, None, false),
                    };
                    if light_down {
                        self.lights_changed(true);
                    } else if on_map_surface {
                        self.map_drag = Some((x, y));
                        window.capture_pointer();
                    } else {
                        if hit != Some(Control::SearchField) && hit != Some(Control::SearchClear) && self.search_focused {
                            self.search_focused = false;
                            self.damage.mark(Damage::Toolbar);
                        }
                        // Sidebar rows & search capsule respond immediately on press, as on macOS.
                        match &hit {
                            Some(Control::SearchField) => {
                                self.search_focused = true;
                                self.keyboard_focus = Some(Control::SearchField);
                                self.pressed = None;
                                self.damage.mark(Damage::Toolbar);
                            }
                            Some(Control::SearchClear) => {
                                self.activate_control(Control::SearchClear);
                                self.pressed = None;
                            }
                            Some(Control::SidebarLaunches)
                            | Some(Control::SidebarProvider(_)) => {
                                if let Some(ctrl) = hit {
                                    self.activate_control(ctrl);
                                }
                                self.pressed = None;
                            }
                            _ => {
                                let prev = std::mem::replace(&mut self.pressed, hit);
                                self.mark_control(prev.as_ref());
                                let cur = self.pressed.clone();
                                self.mark_control(cur.as_ref());
                            }
                        }
                    }
                }
            }
            AppWindowEvent::MouseUp { x, y, button, .. } => {
                if button == 0 {
                    if self.map_drag.take().is_some() {
                        // Pointer already released by MakoAppWindow on WM_LBUTTONUP.
                    } else if self.lights.state.pressed.is_some() {
                        if let Some(layout) = self.layout.as_ref() {
                            let update = self.lights.state.on_pointer_up(&layout.lights, x, y);
                            self.lights_changed(update.dirty);
                            match update.action {
                                Some(ChromeAction::Close) => {
                                    self.closing = true;
                                    self.persist_window_rect(window);
                                    window.request_close();
                                    return;
                                }
                                Some(ChromeAction::Minimize) => window.minimize(),
                                Some(ChromeAction::ToggleMaximize) => {
                                    window.toggle_maximize();
                                    let ch = self.lights.state.on_maximized_changed(window.is_maximized());
                                    self.lights_changed(ch);
                                }
                                _ => {}
                            }
                        }
                    } else if let Some(pressed_ctrl) = self.pressed.take() {
                        self.mark_control(Some(&pressed_ctrl));
                        let hit = self.layout.as_ref().and_then(|l| l.hit_test(x, y));
                        if hit.as_ref() == Some(&pressed_ctrl) {
                            self.activate_control(pressed_ctrl);
                        }
                    }
                }
            }
            AppWindowEvent::DoubleClick { x, y, .. } => {
                if self.is_drag_area(x, y) {
                    window.toggle_maximize();
                    let ch = self.lights.state.on_maximized_changed(window.is_maximized());
                    self.lights_changed(ch);
                } else if let Some(hit) = self.layout.as_ref().and_then(|l| l.hit_test(x, y)) {
                    self.activate_control(hit);
                } else if let Some(map_rect) = self
                    .layout
                    .as_ref()
                    .filter(|l| l.content_viewport.contains(x, y))
                    .and_then(|l| l.detail.as_ref())
                    .and_then(|d| d.map_card.as_ref())
                    .map(|m| m.rect)
                    .filter(|r| r.contains(x, y))
                {
                    self.map_viewport.zoom_at(1.5, x, y, map_rect, self.scale);
                    self.queue_visible_images();
                    self.damage.mark(Damage::Content);
                }
            }
            AppWindowEvent::Wheel { x, y, delta_y, mods, .. } => {
                if let Some(layout) = self.layout.as_ref()
                    && layout.content_viewport.contains(x, y)
                    && self.pressed.is_none()
                    && self.map_drag.is_none()
                {
                    if mods.ctrl
                        && let Some(map_rect) = layout
                            .detail
                            .as_ref()
                            .and_then(|d| d.map_card.as_ref())
                            .map(|m| m.rect)
                            .filter(|r| r.contains(x, y))
                    {
                        self.map_viewport
                            .zoom_at(delta_y.signum(), x, y, map_rect, self.scale);
                        self.queue_visible_images();
                        self.damage.mark(Damage::Content);
                    } else {
                        let step = -delta_y * WHEEL_STEP * self.scale;
                        self.scroll_to(self.scroll_y + step);
                    }
                }
            }
            AppWindowEvent::KeyDown { vk: key, mods } => {
                self.handle_key_down(key, mods);
            }
            AppWindowEvent::Char(ch) => {
                if self.search_focused && !ch.is_control() {
                    self.search_query.push(ch);
                    self.refilter(true);
                }
            }
            AppWindowEvent::Resized { width, height, dpi_scale, maximized } => {
                self.maximized = maximized;
                let ch = self.lights.state.on_maximized_changed(window.is_maximized());
                self.lights_changed(ch);
                self.set_size_and_scale(width, height, dpi_scale);
            }
            AppWindowEvent::FocusChanged(focused) => {
                self.focused = focused;
                let ch = self.lights.state.on_focus_changed(focused);
                self.lights_changed(ch);
                if !focused {
                    let prev = self.pressed.take();
                    self.mark_control(prev.as_ref());
                    if self.lights.state.pressed.take().is_some() {
                        self.lights_changed(true);
                    }
                }
            }
            AppWindowEvent::SystemThemeChanged(dark) => {
                self.os_dark = dark;
                window.set_dark_mode(self.is_dark());
                self.queue_visible_images();
                self.damage = Damage::Full;
            }
            AppWindowEvent::MoveFinished => {
                self.persist_window_rect(window);
                self.wallpaper_dirty = true;
                self.wallpaper_probe.follow(window.window_rect(), window.wake_handle());
            }
            AppWindowEvent::DisksChanged | AppWindowEvent::FilesOver(_) => {}
            AppWindowEvent::WallpaperChanged => {
                self.wallpaper_dirty = true;
                self.wallpaper_probe.load(window.window_rect(), window.wake_handle());
            }
            AppWindowEvent::WorkerWake => {
                self.drain_background(window);
            }
            AppWindowEvent::AnimationTick => {
                self.step_animations();
            }
            AppWindowEvent::PaintRequested => {
                self.damage = Damage::Full;
            }
            AppWindowEvent::CloseRequested => {
                self.closing = true;
                self.persist_window_rect(window);
                window.request_close();
                return;
            }
            AppWindowEvent::SmokeTimeout => {}
            AppWindowEvent::Minimized => {
                // Release the CPU framebuffer while minimized; reallocated cleanly on restore.
                self.pixels = Vec::new();
                self.damage = Damage::Clean;
            }
            // Space keeps nothing dropped on it.
            AppWindowEvent::ExternalDrop(_)
            | AppWindowEvent::KeyUp { .. }
            | AppWindowEvent::SystemMotionChanged(_) => {}
        }

        if self.damage.is_dirty() {
            self.paint(window);
        }
        window.set_animating(self.is_animating());
    }
}

impl SpaceApp {
    fn handle_key_down(&mut self, key: u16, mods: WinModifiers) {
        // Navigation shortcuts: Alt+Left/Right, Ctrl+[/], Browser Back/Forward
        if (mods.alt && key == VK_LEFT)
            || (mods.ctrl && key == VK_OEM_4)
            || key == VK_BROWSER_BACK
        {
            self.go_back();
            return;
        }
        if (mods.alt && key == VK_RIGHT)
            || (mods.ctrl && key == VK_OEM_6)
            || key == VK_BROWSER_FORWARD
        {
            self.go_forward();
            return;
        }
        if mods.ctrl && key == VK_F {
            if !matches!(self.nav.current_route(), SpaceViewRoute::List) {
                self.navigate_to(SpaceViewRoute::List);
            }
            self.search_focused = true;
            self.keyboard_focus = Some(Control::SearchField);
            self.damage.mark(Damage::Toolbar);
            return;
        }

        if self.search_focused && key == VK_BACK {
            if self.search_query.pop().is_some() {
                self.refilter(true);
            }
            return;
        }

        match key {
            VK_ESCAPE => {
                if self.search_focused || !self.search_query.is_empty() {
                    self.search_query.clear();
                    self.search_focused = false;
                    self.refilter(true);
                } else if self.nav.can_go_back() {
                    self.go_back();
                }
            }
            VK_TAB => {
                self.move_keyboard_focus(mods.shift);
            }
            VK_RETURN | VK_SPACE if !self.search_focused => {
                if let Some(ctrl) = self.keyboard_focus.clone() {
                    self.activate_control(ctrl);
                }
            }
            VK_PRIOR => {
                if let Some(h) = self.layout.as_ref().map(|l| (l.content_viewport.height * 0.85).max(120.0)) {
                    self.scroll_to(self.scroll_y - h);
                }
            }
            VK_NEXT => {
                if let Some(h) = self.layout.as_ref().map(|l| (l.content_viewport.height * 0.85).max(120.0)) {
                    self.scroll_to(self.scroll_y + h);
                }
            }
            VK_HOME if !self.search_focused => {
                self.scroll_to(0.0);
            }
            VK_END if !self.search_focused => {
                if let Some(max) = self.layout.as_ref().map(|l| l.max_scroll) {
                    self.scroll_to(max);
                }
            }
            VK_UP if !self.search_focused => {
                self.scroll_to(self.scroll_y - WHEEL_STEP * self.scale);
            }
            VK_DOWN if !self.search_focused => {
                self.scroll_to(self.scroll_y + WHEEL_STEP * self.scale);
            }
            _ => {
                let _ = vk::TAB;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::InterfaceTheme;
    use space_core::{AgencyInfo, LaunchStatus, LaunchStatusKind, LauncherStage, MissionInfo, PadInfo, RocketConfig, RocketInfo, VideoLink};

    fn sample_launches() -> Vec<Launch> {
        let now = 1_800_000_000_000i64;
        let l1 = Launch {
            id: "launch-1".into(),
            slug: "falcon-9-starlink".into(),
            name: "Falcon 9 Block 5 | Starlink Group 12-4".into(),
            status: LaunchStatus {
                id: 1,
                name: "Go for Launch".into(),
                abbrev: "Go".into(),
                description: "Current T-0 confirmed by official or reliable sources.".into(),
                kind: LaunchStatusKind::Go,
            },
            net_iso: "2026-12-20T18:30:00Z".into(),
            net_unix_ms: Some(now + 2 * 86_400_000 + 15_000_000),
            net_precision_name: "Minute".into(),
            window_start_unix_ms: Some(now + 2 * 86_400_000 + 15_000_000),
            window_end_unix_ms: Some(now + 2 * 86_400_000 + 29_400_000),
            probability: Some(90),
            provider: AgencyInfo {
                name: "SpaceX".into(),
                abbrev: "SpX".into(),
                agency_type: "Commercial".into(),
                countries: vec!["United States of America".into()],
                founding_year: Some(2002),
                administrator: "CEO: Elon Musk".into(),
                total_launch_count: Some(460),
                successful_launches: Some(455),
                failed_launches: Some(5),
                description: "Space Exploration Technologies Corp. designs, manufactures and launches advanced rockets and spacecraft.".into(),
                ..Default::default()
            },
            rocket: RocketInfo {
                configuration: RocketConfig {
                    name: "Falcon 9".into(),
                    full_name: "Falcon 9 Block 5".into(),
                    family: "Falcon".into(),
                    variant: "Block 5".into(),
                    reusable: true,
                    manufacturer_name: "SpaceX".into(),
                    length_m: Some(70.0),
                    diameter_m: Some(3.7),
                    launch_mass_t: Some(549.0),
                    leo_capacity_kg: Some(22800.0),
                    gto_capacity_kg: Some(8300.0),
                    to_thrust_kn: Some(7607.0),
                    min_stage: Some(2),
                    max_stage: Some(2),
                    maiden_flight: "2018-05-11".into(),
                    launch_cost: "$67,000,000".into(),
                    total_launch_count: Some(390),
                    successful_launches: Some(389),
                    failed_launches: Some(1),
                    successful_landings: Some(350),
                    ..Default::default()
                },
                launcher_stages: vec![LauncherStage {
                    stage_type: "Core".into(),
                    reused: Some(true),
                    launcher_flight_number: Some(21),
                    serial_number: "B1062".into(),
                    landing_attempt: Some(true),
                    landing_location: "A Shortfall of Gravitas".into(),
                    landing_type: "ASDS".into(),
                    ..Default::default()
                }],
                spacecraft_stage: None,
            },
            mission: Some(MissionInfo {
                name: "Starlink Group 12-4".into(),
                mission_type: "Communications".into(),
                description: "A batch of Starlink v2 Mini satellites for SpaceX's global broadband constellation in Low Earth Orbit.".into(),
                orbit_name: "Low Earth Orbit".into(),
                orbit_abbrev: "LEO".into(),
                agencies: vec!["SpaceX".into()],
            }),
            pad: PadInfo {
                name: "Space Launch Complex 40".into(),
                location_name: "Cape Canaveral SFS, FL, USA".into(),
                country_name: "United States of America".into(),
                latitude: Some(28.5619),
                longitude: Some(-80.5772),
                timezone_name: "America/New_York".into(),
                total_launch_count: Some(275),
                map_url: "https://www.google.com/maps?q=28.5619,-80.5772".into(),
                ..Default::default()
            },
            vid_urls: vec![VideoLink {
                title: "SpaceX Starlink Group 12-4 Webcast".into(),
                publisher: "SpaceX".into(),
                url: "https://www.youtube.com/watch?v=example".into(),
                link_type: "Official Webcast".into(),
                live: true,
                priority: 1,
                ..Default::default()
            }],
            ..Default::default()
        };

        let l2 = Launch {
            id: "launch-2".into(),
            name: "Electron | Symphony In The Stars".into(),
            status: LaunchStatus {
                id: 8,
                name: "To Be Confirmed".into(),
                abbrev: "TBC".into(),
                kind: LaunchStatusKind::Tbc,
                ..Default::default()
            },
            net_unix_ms: Some(now + 4 * 86_400_000),
            provider: AgencyInfo {
                name: "Rocket Lab".into(),
                ..Default::default()
            },
            pad: PadInfo {
                name: "Rocket Lab Launch Complex 1B".into(),
                location_name: "Mahia Peninsula, New Zealand".into(),
                ..Default::default()
            },
            ..Default::default()
        };

        vec![l1, l2]
    }

    #[test]
    fn traffic_lights_animate_and_settle_to_zero_idle() {
        let fonts = SystemFonts::default();
        let (_tx, rx) = mpsc::channel();
        let mut app = SpaceApp::new(
            &fonts,
            Appearance::default(),
            true,
            Language::EnUs,
            SpacePrefs::default(),
            std::env::temp_dir().join("mako-space-idle-test.json"),
            1060,
            720,
            1.0,
            rx,
        );
        app.launches = sample_launches();
        app.refilter(true);

        // Hover over the Close traffic light -> triggers spring animation via sync_targets
        let close = app.layout.as_ref().unwrap().lights.close;
        let changed = app
            .lights
            .state
            .on_pointer_move(&app.layout.as_ref().unwrap().lights, close.center_x(), close.center_y());
        app.lights_changed(changed);
        assert!(app.is_animating(), "traffic lights should animate on hover");

        for _ in 0..120 {
            app.chrome_anim.step(1.0 / 60.0);
        }
        assert!(
            !app.is_animating(),
            "traffic lights spring must settle cleanly to 0% idle"
        );
    }

    #[test]
    fn left_click_opens_detail_and_back_returns_to_list() {
        let fonts = SystemFonts::default();
        let (_tx, rx) = mpsc::channel();
        let mut app = SpaceApp::new(
            &fonts,
            Appearance::default(),
            true,
            Language::PtBr,
            SpacePrefs::default(),
            std::env::temp_dir().join("mako-space-click-test.json"),
            1060,
            720,
            1.0,
            rx,
        );
        app.launches = sample_launches();
        app.refilter(true);

        // Click on the Hero launch card
        let hero_rect = app.layout.as_ref().unwrap().hero_rect.as_ref().unwrap().2;
        let hit = app
            .layout
            .as_ref()
            .unwrap()
            .hit_test(hero_rect.center_x(), hero_rect.center_y());
        assert_eq!(hit, Some(Control::HeroLaunch("launch-1".into())));
        app.activate_control(hit.unwrap());
        assert_eq!(
            app.nav.current_route(),
            &SpaceViewRoute::Detail("launch-1".into())
        );

        // Click Back button in toolbar
        let back_rect = app.layout.as_ref().unwrap().nav_back;
        let back_hit = app
            .layout
            .as_ref()
            .unwrap()
            .hit_test(back_rect.center_x(), back_rect.center_y());
        assert_eq!(back_hit, Some(Control::Nav(NavButton::Back)));
        app.activate_control(back_hit.unwrap());
        assert_eq!(app.nav.current_route(), &SpaceViewRoute::List);
    }

    /// Renders Light & Dark snapshots of both List and Detail views at 1x and 2x DPI.
    #[test]
    #[ignore = "writes PNG snapshots when MAKO_SPACE_SNAPSHOT_DIR is set"]
    fn space_snapshot() {
        let dir = std::env::var("MAKO_SPACE_SNAPSHOT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir().join("mako-space-snap"));
        let _ = std::fs::create_dir_all(&dir);

        let fonts = Win32FontSource.load_ui_fonts();
        let launches = sample_launches();
        let now = 1_800_000_000_000i64;
        let images = HashMap::new();
        let providers = space_core::state::top_agencies(&launches, 6);
        let filtered = vec![0, 1];

        for (theme_name, theme) in [("dark", InterfaceTheme::Dark), ("light", InterfaceTheme::Light)] {
            for (scale_name, scale) in [("1x", 1.0f32), ("2x", 2.0f32)] {
                let w = (1060.0 * scale) as u32;
                let h = (720.0 * scale) as u32;
                let mut scene = Scene::new(&fonts);
                let appearance = Appearance {
                    interface: theme,
                    ..Appearance::default()
                };
                let lang = Language::PtBr;
                let strings = space_strings(lang);
                let ui = ui_strings(lang);

                for (view_name, route) in [
                    ("list", SpaceViewRoute::List),
                    ("detail", SpaceViewRoute::Detail("launch-1".into())),
                ] {
                    let layout = build_layout(
                        w,
                        h,
                        scale,
                        &route,
                        &launches,
                        &filtered,
                        &providers,
                        None,
                        false,
                        false,
                        0.0,
                        -180,
                        &ui.months_short,
                        strings,
                        &mut scene.text,
                    );
                    let mut pixels = vec![0u32; (w * h) as usize];
                    let empty_tiles = HashMap::new();
                    let mut demo_vp = MapViewport::default();
                    demo_vp.focus_launch("launch-1", 28.5619, -80.5772);
                    let view = SpaceView {
                        appearance,
                        os_dark: theme == InterfaceTheme::Dark,
                        has_glass_backdrop: false,
                        language: lang,
                        lights: Lights::default(),
                        nav: NavState {
                            can_back: matches!(route, SpaceViewRoute::Detail(_)),
                            can_forward: false,
                            ..Default::default()
                        },
                        route: &route,
                        filter: LaunchFilter::All,
                        search_query: "",
                        search_focused: false,
                        hovered: None,
                        pressed: None,
                        keyboard_focus: None,
                        launches: &launches,
                        total_count: 471,
                        syncing: false,
                        sync_failed: false,
                        rate_limited: false,
                        fetched_at_unix_ms: now - 120_000,
                        now_unix_ms: now,
                        tz_offset_minutes: -180,
                        images: &images,
                        map_tiles: &empty_tiles,
                        map_viewport: &demo_vp,
                        backdrop_luma: None,
                    };
                    scene.draw(
                        &mut pixels,
                        w as usize,
                        h as usize,
                        ClipRect::from_size(w as usize, h as usize),
                        &layout,
                        &view,
                    );

                    let path = dir.join(format!("space_{view_name}_{theme_name}_{scale_name}.bmp"));
                    write_bmp_bgra(&path, w, h, &pixels);
                }
            }
        }
    }

    fn write_bmp_bgra(path: &std::path::Path, width: u32, height: u32, bgra: &[u32]) {
        let row_bytes = width * 4;
        let pixel_bytes = row_bytes * height;
        let file_size = 54 + pixel_bytes;
        let mut out = Vec::with_capacity(file_size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&file_size.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(width as i32).to_le_bytes());
        out.extend_from_slice(&(-(height as i32)).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&pixel_bytes.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        for &px in bgra {
            out.extend_from_slice(&px.to_le_bytes());
        }
        let _ = std::fs::write(path, out);
    }

    #[test]
    fn the_menu_bar_says_what_can_be_done_and_does_it() {
        use crate::app_menus::testing::{assert_sound, can, command, is_on};

        let (_tx, rx) = mpsc::channel();
        let mut app = SpaceApp::new(
            &SystemFonts::default(),
            Appearance::default(),
            true,
            Language::EnUs,
            SpacePrefs::default(),
            std::env::temp_dir().join("mako-space-menus-test.json"),
            1060,
            720,
            1.0,
            rx,
        );
        app.launches = sample_launches();
        app.refilter(true);
        let lang = app.appearance.menu_bar.language.resolve(app.system_lang);
        let (s, t) = (space_strings(lang), shell_core::i18n::app_menu_strings(lang));
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(is_on(&menus, s.filter_all) && !can(&menus, t.back));

        let confirmed = command(&menus, s.filter_confirmed);
        app.activate_control(app.menu_actions.get(confirmed).unwrap());
        assert!(is_on(&app.app_menus(), s.filter_confirmed));

        // With a launch open there is a way back, and no list to filter.
        app.activate_control(Control::LaunchRow("launch-1".into()));
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(can(&menus, t.back) && !can(&menus, s.filter_confirmed));
    }
}

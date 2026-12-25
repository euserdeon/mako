//! Mako Activity Monitor: its own process (`mako-activity.exe`) in the Golden Gate window and
//! compositor host shared with Settings and Calendar.
//!
//! Layout, rendering, and native Win32 telemetry sampling live in dedicated submodules:
//! - `layout.rs`: pixel-snapped DIP geometry, virtualized table slicing, and hit-testing.
//! - `scene.rs`: CPU `Canvas` rendering with Liquid Glass widgets and live telemetry graphs.
//! - `sampler.rs`: `NtQuerySystemInformation` / `GetSystemTimes` / `K32GetPerformanceInfo`
//!   background worker, icon extraction, and Quit / Force Quit actions.

mod energy;
mod gpu;
mod layout;
mod menus;
mod network;
mod sampler;
mod scene;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use mako_chrome::{
    ChromeAction, ChromeAnimation, ChromeHitTarget, WindowCapabilities, WindowChromeState,
};
use mako_ui::geom::inflate;
use mako_ui::motion::SmoothScroller;
use mako_ui::widgets::chrome::Lights;
use mako_ui::widgets::text_field::{Clipboard, FieldEvent, FieldStyle, TextField};
use shell_core::app_menus::AppMenu;
use shell_core::activity::{
    ActivityPreferences, ActivitySnapshot, ActivityTab, ColumnId, DisplayRow, HistorySample,
    ProcessEntry, ProcessFilter, ProcessKey, RefreshInterval, SystemSummary, TelemetryHistory,
    build_visible_rows,
};
use shell_core::i18n::{activity_strings_in, fill};
use shell_core::{
    ActivityStrings, Appearance, DockConfig, DockTheme, IconBitmap, Language, MonitorMetrics,
    ScreenRect, set_active_language,
};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, RectF};
use shell_ipc::ActivityMessage;
use shell_ports::{FontSourcePort, PortError, SystemFonts};

use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::widgets::segmented::PillGlide;
use crate::app_menus::Actions;
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::damage::Damage;
use crate::app_kit::input::{system_prefers_reduced_motion, to_ui_key, to_ui_modifiers};
use crate::app_window::{
    AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask, WinCursor,
    WinModifiers, standard_chrome_hit_test, vk, windows_apps_use_dark_theme,
};
use crate::dpi::{all_monitors_metrics, pointer_monitor_metrics};
use crate::finder_fonts::Win32FontSource;
use crate::finder_ipc::ActivityIpcServer;
use crate::finder_window::{
    MenuCapture, refresh_menu_capture_wallpaper, start_menu_capture, wait_for_menu_capture,
};
use crate::glass_menu::{GlassBackdropContext, show_glass_menu};
use crate::settings::dock_config_path;
use crate::system_ui_language;

use self::layout::{ButtonKey, Hit, Layout, LayoutInput, MenuAction, ROW_H};
use self::sampler::{
    ActivitySampler, QuitOutcome, SamplerUpdate, force_quit_process, quit_process_graceful,
    reveal_process_in_explorer,
};
use self::scene::{RenderView, Scene};

const DEFAULT_SIZE: (f32, f32) = (1060.0, 660.0);
const PRESENT_ATTEMPTS: u8 = 3;
const WHEEL_STEP: f32 = 72.0;
const STATUS_DURATION: Duration = Duration::from_secs(4);
const VK_C: u16 = b'C' as u16;
const VK_F: u16 = b'F' as u16;
const VK_I: u16 = b'I' as u16;
const VK_R: u16 = b'R' as u16;
const VK_1: u16 = b'1' as u16;
const VK_2: u16 = b'2' as u16;
const VK_3: u16 = b'3' as u16;
const VK_4: u16 = b'4' as u16;
const VK_5: u16 = b'5' as u16;

/// `%APPDATA%\MakoShell\activity.json`: persisted tab, filter, columns, refresh cadence, and bounds.
pub fn default_activity_prefs_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MakoShell").join("activity.json")
}

fn load_preferences(path: &Path) -> ActivityPreferences {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| ActivityPreferences::from_json(&s))
        .unwrap_or_default()
}

fn save_preferences(path: &Path, prefs: &ActivityPreferences) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Some(json) = prefs.to_json_pretty() {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

fn load_appearance() -> Appearance {
    DockConfig::load_or_create(&dock_config_path())
        .map(|cfg| cfg.appearance())
        .unwrap_or_default()
}

fn resolve_language(appearance: Appearance) -> Language {
    let resolved = appearance.menu_bar.language.resolve(system_ui_language());
    set_active_language(resolved);
    resolved
}

fn opening_rect(
    stored: Option<(i32, i32, i32, i32)>,
    work_areas: &[ScreenRect],
    primary: MonitorMetrics,
) -> ScreenRect {
    if let Some((x, y, width, height)) = stored {
        let reachable = work_areas.iter().any(|area| {
            let across = (x + width).min(area.x + area.width) - x.max(area.x);
            let down = (y + 48).min(area.y + area.height) - y.max(area.y);
            across >= 160 && down >= 24
        });
        if reachable && width >= 640 && height >= 420 {
            return ScreenRect::new(x, y, width, height);
        }
    }
    let area = primary.work_area;
    let width = ((DEFAULT_SIZE.0 * primary.dpi_scale).round() as i32).min(area.width - 24);
    let height = ((DEFAULT_SIZE.1 * primary.dpi_scale).round() as i32).min(area.height - 24);
    ScreenRect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    )
}

#[derive(Clone, Copy, Debug)]
struct ColumnDrag {
    column: ColumnId,
    start_x: f32,
    start_width_dips: f32,
}

#[derive(Clone, Debug)]
struct StatusBanner {
    text: String,
    expires_at: Instant,
}

/// Runs the native Mako Activity Monitor window until closed.
pub fn run_activity_app() -> Result<(), PortError> {
    let prefs_path = default_activity_prefs_path();
    let prefs = load_preferences(&prefs_path);
    let appearance = load_appearance();
    let lang = resolve_language(appearance);
    let os_dark = windows_apps_use_dark_theme();
    let dark = appearance.interface.dark(os_dark);

    let monitors = all_monitors_metrics();
    let work_areas: Vec<ScreenRect> = monitors.iter().map(|m| m.metrics.work_area).collect();
    let primary = pointer_monitor_metrics();
    let rect = opening_rect(prefs.window_rect, &work_areas, primary);

    let fonts = Win32FontSource.load_ui_fonts();
    let (ipc_tx, ipc_rx) = mpsc::channel();
    let (sample_tx, sample_rx) = mpsc::channel();

    let mut window = MakoAppWindow::create(&AppWindowConfig::activity(rect, dark, true))?;
    let (w, h, scale) = window.client_size_and_dpi();

    let mut app = ActivityApp::new(
        prefs_path,
        prefs,
        appearance,
        lang,
        os_dark,
        fonts,
        w,
        h,
        scale,
        ipc_rx,
        sample_rx,
    );
    app.system_reduce_motion = system_prefers_reduced_motion();
    app.sync_motion_preference();

    loop {
        let server = ActivityIpcServer::start(ipc_tx.clone(), window.wake_handle());
        let sampler = ActivitySampler::start(
            app.prefs.refresh,
            sample_tx.clone(),
            window.wake_handle(),
        );
        app.sampler = Some(sampler);

        let opening = !window.is_visible();
        if !opening {
            window.focus_and_restore();
        }
        app.focused = opening || window.is_active();
        app.paint(&mut window);
        window.run_event_loop(&mut app);

        app.sampler = None;
        drop(server);

        if app.closing || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS {
            app.persist_preferences(&window);
            return Ok(());
        }
        let rect = window.window_rect();
        drop(window);
        window = MakoAppWindow::create(&AppWindowConfig::activity(rect, app.host_dark, false))?;
        app.present_failures = 0;
        app.mark_full();
    }
}

/// Deferred native `glass_menu` request dequeued outside `DispatchMessageW` via
/// [`AppWindowHandler::take_deferred_modal`].
#[derive(Clone, Debug)]
struct PendingActivityMenu {
    client_anchor: (f32, f32),
    placement: AnchorPlacement,
    entries: Vec<GlassMenuEntry>,
    actions: Vec<(u32, MenuAction)>,
}

impl PendingActivityMenu {
    fn resolve(&self, cmd_id: u32) -> Option<MenuAction> {
        self.actions
            .iter()
            .find_map(|&(id, action)| (id == cmd_id).then_some(action))
    }
}

struct MenuBuilder {
    next_id: u32,
    actions: Vec<(u32, MenuAction)>,
}

impl MenuBuilder {
    fn new() -> Self {
        Self {
            next_id: 1,
            actions: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn item(
        &mut self,
        label: &str,
        action: MenuAction,
        icon: GlassMenuIcon,
        shortcut: Option<&str>,
        checked: bool,
        enabled: bool,
        destructive: bool,
    ) -> GlassMenuEntry {
        let id = self.next_id;
        self.next_id += 1;
        self.actions.push((id, action));
        GlassMenuEntry::Item {
            id,
            label: label.to_string(),
            icon,
            shortcut_text: shortcut.map(str::to_string),
            checked,
            destructive,
            enabled,
        }
    }
}

struct ActivityApp {
    prefs_path: PathBuf,
    prefs: ActivityPreferences,
    prefs_dirty: bool,
    appearance: Appearance,
    lang: Language,
    os_dark: bool,
    host_dark: bool,
    system_reduce_motion: bool,
    focused: bool,
    minimized: bool,
    maximized: bool,
    closing: bool,
    /// What the rows of its menus on the menu bar do.
    menu_actions: Actions<MenuAction>,
    present_failures: u8,

    width: u32,
    height: u32,
    scale: f32,
    frame: Vec<u32>,
    damage: Damage,
    scene: Scene,
    layout: Layout,

    ipc_rx: Receiver<ActivityMessage>,
    sample_rx: Receiver<SamplerUpdate>,
    sampler: Option<ActivitySampler>,

    processes: Vec<ProcessEntry>,
    summary: SystemSummary,
    history: TelemetryHistory,
    icons: HashMap<String, IconBitmap>,
    visible_rows: Vec<DisplayRow>,
    collapsed_pids: HashSet<u32>,
    sampled_once: bool,

    selected_pid: Option<u32>,
    hovered: Option<Hit>,
    pressed: Option<Hit>,
    keyboard_focus: Option<Hit>,
    search: TextField,
    search_focused: bool,
    column_drag: Option<ColumnDrag>,

    /// The very process asked about: Windows gives a dead one's number to a new one.
    quit_dialog: Option<ProcessKey>,
    inspect_pid: Option<u32>,
    pending_menu: Option<PendingActivityMenu>,
    /// The Dock's glass for the menus, as Finder's have it; started with the first window.
    menu_capture: Option<MenuCapture>,
    completed_menu_action: Rc<Cell<Option<Option<MenuAction>>>>,
    status: Option<StatusBanner>,

    chrome_state: WindowChromeState,
    chrome_anim: ChromeAnimation,
    tab_glide: PillGlide<ActivityTab>,
    buttons: ButtonPhysics<ButtonKey>,
    scroller: SmoothScroller,
    last_anim_tick: Option<Instant>,
}

impl ActivityApp {
    #[allow(clippy::too_many_arguments)]
    fn new(
        prefs_path: PathBuf,
        mut prefs: ActivityPreferences,
        appearance: Appearance,
        lang: Language,
        os_dark: bool,
        fonts: SystemFonts,
        width: u32,
        height: u32,
        scale: f32,
        ipc_rx: Receiver<ActivityMessage>,
        sample_rx: Receiver<SamplerUpdate>,
    ) -> Self {
        prefs.sanitize();
        let dark = appearance.interface.dark(os_dark);
        let layout = Layout::compute(LayoutInput {
            width,
            height,
            scale,
            prefs: &prefs,
            rows: &[],
            scroll: 0.0,
            search_non_empty: false,
            has_status_banner: false,
            quit_dialog_protected: None,
            inspect_children: None,
        });
        let mut tab_glide = PillGlide::default();
        tab_glide.aim(prefs.tab, layout.tab_rect(prefs.tab));

        let mut app = Self {
            prefs_path,
            prefs,
            prefs_dirty: false,
            appearance,
            lang,
            os_dark,
            host_dark: dark,
            system_reduce_motion: false,
            focused: true,
            minimized: false,
            maximized: false,
            closing: false,
            menu_actions: Actions::default(),
            present_failures: 0,
            width,
            height,
            scale,
            frame: vec![0; (width.max(1) as usize) * (height.max(1) as usize)],
            damage: Damage::FULL,
            scene: Scene::new(&fonts),
            layout,
            ipc_rx,
            sample_rx,
            sampler: None,
            processes: Vec::new(),
            summary: SystemSummary::default(),
            history: TelemetryHistory::default(),
            icons: HashMap::new(),
            visible_rows: Vec::new(),
            collapsed_pids: HashSet::new(),
            sampled_once: false,
            selected_pid: None,
            hovered: None,
            pressed: None,
            keyboard_focus: None,
            search: TextField::new("", 80),
            search_focused: false,
            column_drag: None,
            quit_dialog: None,
            inspect_pid: None,
            pending_menu: None,
            menu_capture: None,
            completed_menu_action: Rc::new(Cell::new(None)),
            status: None,
            chrome_state: WindowChromeState::new(WindowCapabilities::STANDARD),
            chrome_anim: ChromeAnimation::default(),
            tab_glide,
            buttons: ButtonPhysics::default(),
            scroller: SmoothScroller::default(),
            last_anim_tick: None,
        };
        app.sync_motion_preference();
        app
    }

    fn reduced_motion(&self) -> bool {
        self.appearance.reduce_motion || self.system_reduce_motion
    }

    fn sync_motion_preference(&mut self) {
        let reduced = self.reduced_motion();
        self.scroller.set_reduced_motion(reduced);
        self.tab_glide.set_reduced_motion(reduced);
        self.buttons.set_reduced_motion(reduced);
        self.chrome_anim.set_reduced_motion(reduced);
    }

    fn strings(&self) -> &'static ActivityStrings {
        activity_strings_in(self.lang)
    }

    fn persist_preferences(&mut self, window: &MakoAppWindow) {
        if !window.is_minimized() && !window.is_maximized() {
            let r = window.window_rect();
            if r.width >= 640 && r.height >= 420 {
                self.prefs.window_rect = Some((r.x, r.y, r.width, r.height));
            }
        }
        save_preferences(&self.prefs_path, &self.prefs);
        self.prefs_dirty = false;
    }

    fn rebuild_rows(&mut self) {
        let sort = self.prefs.sort_for(self.prefs.tab);
        self.visible_rows = build_visible_rows(
            &self.processes,
            self.prefs.filter,
            self.search.text(),
            sort,
            &self.collapsed_pids,
        );
        if let Some(pid) = self.selected_pid
            && !self
                .visible_rows
                .iter()
                .any(|r| self.processes.get(r.index).is_some_and(|p| p.pid == pid))
        {
            self.selected_pid = None;
        }
        self.recompute_layout();
    }

    fn inspect_children(&self) -> Option<Vec<u32>> {
        let pid = self.inspect_pid?;
        let mut children: Vec<u32> = self
            .processes
            .iter()
            .filter(|p| p.parent_pid == pid && p.pid != pid)
            .map(|p| p.pid)
            .collect();
        children.sort_unstable();
        Some(children)
    }

    fn recompute_layout(&mut self) {
        let quit_protected = self.quit_dialog.map(|key| {
            self.processes
                .iter()
                .find(|p| p.key() == key)
                .is_some_and(ProcessEntry::is_kernel_pseudo)
        });
        let children = self.inspect_children();
        self.layout = Layout::compute(LayoutInput {
            width: self.width,
            height: self.height,
            scale: self.scale,
            prefs: &self.prefs,
            rows: &self.visible_rows,
            scroll: self.scroller.offset(),
            search_non_empty: !self.search.is_empty(),
            has_status_banner: self.status.is_some(),
            quit_dialog_protected: quit_protected,
            inspect_children: children.as_deref(),
        });
        let content_h = self.visible_rows.len() as f32 * (ROW_H * self.scale).round();
        self.scroller
            .set_bounds(content_h, self.layout.table_viewport.height);
        self.tab_glide
            .aim(self.prefs.tab, self.layout.tab_rect(self.prefs.tab));
    }

    fn mark_full(&mut self) {
        self.damage.mark_full();
        self.scene.forget_overlay_glass();
    }

    fn mark_rect(&mut self, rect: RectF) {
        self.damage.mark(rect);
    }

    fn lights_damage_rect(&self) -> RectF {
        inflate(
            RectF::new(
                self.layout.lights.group_rect.x,
                self.layout.lights.group_rect.y,
                self.layout.lights.group_rect.width,
                self.layout.lights.group_rect.height,
            ),
            8.0 * self.scale,
        )
    }

    fn button_damage_rect(&self, key: ButtonKey) -> Option<RectF> {
        let pad = 14.0 * self.scale;
        let rect = match key {
            ButtonKey::Quit => self.layout.quit_btn,
            ButtonKey::Inspect => self.layout.inspect_btn,
            ButtonKey::More => self.layout.more_btn,
            ButtonKey::QuitDialogCancel => self.layout.quit_dialog?.cancel_btn,
            ButtonKey::QuitDialogQuit => self.layout.quit_dialog?.quit_btn?,
            ButtonKey::QuitDialogForce => self.layout.quit_dialog?.force_btn?,
            ButtonKey::InspectClose => self.layout.inspect_sheet.as_ref()?.close_btn,
            ButtonKey::InspectCopyPath => self.layout.inspect_sheet.as_ref()?.copy_path_btn,
            ButtonKey::InspectReveal => self.layout.inspect_sheet.as_ref()?.reveal_btn,
            ButtonKey::InspectQuit => self.layout.inspect_sheet.as_ref()?.quit_btn,
        };
        Some(inflate(rect, pad))
    }

    fn hit_damage_rect(&self, hit: Hit) -> Option<RectF> {
        match hit {
            Hit::QuitBtn => self.button_damage_rect(ButtonKey::Quit),
            Hit::InspectBtn => self.button_damage_rect(ButtonKey::Inspect),
            Hit::MoreBtn => self.button_damage_rect(ButtonKey::More),
            Hit::Tab(_) => Some(inflate(self.layout.tabs_track, 16.0 * self.scale)),
            Hit::SearchField | Hit::SearchClear => {
                Some(inflate(self.layout.search_pill, 6.0 * self.scale))
            }
            Hit::ColumnHeader(_) | Hit::ColumnResize(_) => Some(self.layout.table_header),
            Hit::Row(vidx) | Hit::Disclosure(vidx) => self
                .layout
                .visible_rows
                .iter()
                .find(|r| r.visible_idx == vidx)
                .map(|r| r.rect)
                .or(Some(self.layout.table_viewport)),
            Hit::QuitDialogCancel => self.button_damage_rect(ButtonKey::QuitDialogCancel),
            Hit::QuitDialogQuit => self.button_damage_rect(ButtonKey::QuitDialogQuit),
            Hit::QuitDialogForce => self.button_damage_rect(ButtonKey::QuitDialogForce),
            Hit::InspectClose => self.button_damage_rect(ButtonKey::InspectClose),
            Hit::InspectCopyPath => self.button_damage_rect(ButtonKey::InspectCopyPath),
            Hit::InspectReveal => self.button_damage_rect(ButtonKey::InspectReveal),
            Hit::InspectQuit => self.button_damage_rect(ButtonKey::InspectQuit),
            Hit::InspectChild(pid) => self
                .layout
                .inspect_sheet
                .as_ref()
                .and_then(|ins| ins.child_rows.iter().find(|&&(p, _)| p == pid).map(|&(_, r)| r)),
        }
    }

    fn mark_hit(&mut self, hit: Option<Hit>) {
        if let Some(h) = hit
            && let Some(rect) = self.hit_damage_rect(h)
        {
            self.mark_rect(rect);
        }
    }

    fn mark_row_by_pid(&mut self, pid: Option<u32>) {
        let Some(pid) = pid else {
            return;
        };
        if let Some(row) = self
            .layout
            .visible_rows
            .iter()
            .find(|r| self.processes.get(r.process_idx).is_some_and(|p| p.pid == pid))
        {
            self.mark_rect(row.rect);
        }
    }

    fn set_status(&mut self, text: String) {
        self.status = Some(StatusBanner {
            text,
            expires_at: Instant::now() + STATUS_DURATION,
        });
        self.recompute_layout();
        self.mark_full();
    }

    fn selected_process(&self) -> Option<&ProcessEntry> {
        let pid = self.selected_pid?;
        self.processes.iter().find(|p| p.pid == pid)
    }

    fn select_tab(&mut self, tab: ActivityTab) {
        if !tab.is_ready() {
            self.set_status(self.strings().not_available_yet.to_string());
            return;
        }
        if self.prefs.tab == tab {
            return;
        }
        self.prefs.tab = tab;
        self.prefs_dirty = true;
        self.pending_menu = None;
        self.hovered = None;
        self.pressed = None;
        self.keyboard_focus = None;
        self.column_drag = None;
        self.tab_glide.set_held(false);
        self.scroller.jump_to(0.0);
        self.rebuild_rows();
        self.tab_glide.aim(tab, self.layout.tab_rect(tab));
        self.mark_full();
    }

    fn apply_snapshot(&mut self, snapshot: ActivitySnapshot, new_icons: Vec<(String, IconBitmap)>) {
        self.sampled_once = true;
        self.summary = snapshot.summary;
        self.processes = snapshot.processes;
        self.history.push(HistorySample {
            cpu_system_pct: self.summary.cpu_system_pct,
            cpu_user_pct: self.summary.cpu_user_pct,
            memory_pressure_pct: self.summary.memory_pressure_pct,
            energy_impact: self.summary.energy_impact_total,
            disk_read_per_sec: self.summary.disk_read_per_sec,
            disk_write_per_sec: self.summary.disk_write_per_sec,
            net_rcvd_per_sec: self.summary.net_rcvd_per_sec,
            net_sent_per_sec: self.summary.net_sent_per_sec,
        });
        for (k, bmp) in new_icons {
            self.icons.insert(k, bmp);
        }
        if let Some(ref banner) = self.status
            && Instant::now() >= banner.expires_at
        {
            self.status = None;
        }
        self.rebuild_rows();
        self.mark_full();
    }

    fn drain_background(&mut self, window: &mut MakoAppWindow) {
        let mut latest_snap = None;
        let mut collected_icons = Vec::new();
        while let Ok(update) = self.sample_rx.try_recv() {
            latest_snap = Some(update.snapshot);
            collected_icons.extend(update.new_icons);
        }
        if let Some(snap) = latest_snap {
            self.apply_snapshot(snap, collected_icons);
        }

        let mut messages = Vec::new();
        while let Ok(msg) = self.ipc_rx.try_recv() {
            messages.push(msg);
        }
        for msg in messages {
            self.apply_ipc_message(msg, Some(window));
        }
    }

    fn apply_ipc_message(
        &mut self,
        msg: ActivityMessage,
        mut window: Option<&mut MakoAppWindow>,
    ) -> bool {
        match msg {
            ActivityMessage::Focus => {
                if let Some(w) = window.as_deref_mut() {
                    w.focus_and_restore();
                }
                true
            }
            ActivityMessage::ShowTab { tab } => {
                self.select_tab(tab);
                if let Some(w) = window.as_deref_mut() {
                    w.focus_and_restore();
                }
                true
            }
            ActivityMessage::AppearanceChanged { appearance } => {
                self.appearance = appearance;
                self.sync_motion_preference();
                self.lang = resolve_language(appearance);
                let dark = appearance.interface.dark(self.os_dark);
                if dark != self.host_dark {
                    self.host_dark = dark;
                    if let Some(w) = window.as_deref_mut() {
                        w.set_dark_mode(dark);
                    }
                }
                if let Some(w) = window {
                    w.set_glass(appearance.glass, dark);
                }
                self.mark_full();
                false
            }
        }
    }

    fn needs_animation(&self) -> bool {
        self.chrome_anim.is_animating()
            || self.tab_glide.is_moving()
            || self.buttons.is_moving()
            || self.scroller.is_animating()
    }

    fn needs_frame(&self) -> bool {
        !self.minimized && (self.damage.is_dirty() || self.needs_animation())
    }

    fn step_animations(&mut self, now: Instant) -> bool {
        let dt = self
            .last_anim_tick
            .map_or(1.0 / 120.0, |last| now.duration_since(last).as_secs_f32().min(0.05));
        self.last_anim_tick = Some(now);

        let mut moved = false;
        if self.chrome_anim.is_animating() {
            self.chrome_anim.step(dt);
            self.mark_rect(self.lights_damage_rect());
            moved = true;
        }
        if self.tab_glide.step(now) {
            self.mark_rect(inflate(self.layout.tabs_track, 16.0 * self.scale));
            moved = true;
        }
        if self.buttons.is_moving() {
            let moving_rects: Vec<RectF> = self
                .buttons
                .moving()
                .filter_map(|k| self.button_damage_rect(k))
                .collect();
            if self.buttons.step(now) {
                for r in moving_rects {
                    self.mark_rect(r);
                }
                moved = true;
            }
        }
        let before_scroll = self.scroller.offset();
        let before_alpha = self.scroller.scrollbar_alpha;
        if self.scroller.step(dt) {
            let off_changed = (self.scroller.offset() - before_scroll).abs() > 1e-4;
            if off_changed {
                self.recompute_layout();
                self.scene.forget_overlay_glass();
                self.mark_rect(self.layout.table_viewport);
            } else if (self.scroller.scrollbar_alpha - before_alpha).abs() > 1e-4 {
                let s = self.scale;
                let vp = self.layout.table_viewport;
                self.mark_rect(RectF::new(vp.right() - 14.0 * s, vp.y, 14.0 * s, vp.height));
            }
            moved = true;
        }
        if !self.needs_animation() {
            self.last_anim_tick = None;
        }
        moved
    }

    #[cfg(test)]
    fn render_frame(&mut self) {
        let full = ScreenRect::new(0, 0, self.width as i32, self.height as i32);
        self.render_rect(full);
    }

    fn render_rect(&mut self, dirty: ScreenRect) {
        let len = (self.width.max(1) as usize) * (self.height.max(1) as usize);
        if self.frame.len() != len {
            self.frame.resize(len, 0);
        }
        let strings = self.strings();
        let lights = Lights {
            state: self.chrome_state,
            anim: self.chrome_anim.snapshot(),
        };
        let view = RenderView {
            appearance: self.appearance,
            os_dark: self.os_dark,
            focused: self.focused,
            lights,
            strings,
            prefs: &self.prefs,
            processes: &self.processes,
            summary: &self.summary,
            history: &self.history,
            icons: &self.icons,
            selected_pid: self.selected_pid,
            hovered: self.hovered,
            pressed: self.pressed,
            keyboard_focus: self.keyboard_focus,
            search: &self.search,
            search_focused: self.search_focused,
            scroll: self.scroller.offset(),
            scrollbar_alpha: self.scroller.scrollbar_alpha,
            status_message: self.status.as_ref().map(|s| s.text.as_str()),
            tab_pill: self.tab_glide.motion(),
            buttons: &self.buttons,
            quit_dialog: self.quit_dialog,
            inspect_pid: self.inspect_pid,
            sampled_once: self.sampled_once,
        };
        self.scene.render_rect(
            &mut self.frame,
            self.width as usize,
            self.height as usize,
            &self.layout,
            &view,
            dirty,
        );
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        if self.closing || window.is_minimized() {
            window.set_animating(false);
            return;
        }
        let pad = 14.0 * self.scale;
        let whole_glass = [
            inflate(self.layout.quit_btn, pad),
            inflate(self.layout.inspect_btn, pad),
            inflate(self.layout.more_btn, pad),
            inflate(self.layout.tabs_track, 16.0 * self.scale),
        ];
        let rects = self
            .damage
            .take_rects((self.width as i32, self.height as i32), &whole_glass);
        if rects.is_empty() {
            window.set_animating(self.needs_frame());
            return;
        }
        for &rect in &rects {
            self.render_rect(rect);
        }
        match window.present_rects(self.width, self.height, &self.frame, &rects) {
            Ok(()) => {
                self.present_failures = 0;
            }
            Err(_) => {
                self.mark_full();
                self.present_failures = self.present_failures.saturating_add(1);
                if self.present_failures >= PRESENT_ATTEMPTS {
                    window.request_close();
                }
            }
        }
        window.set_animating(self.needs_frame());
    }

    fn button_key_for(hit: Option<Hit>) -> Option<ButtonKey> {
        match hit? {
            Hit::QuitBtn => Some(ButtonKey::Quit),
            Hit::InspectBtn => Some(ButtonKey::Inspect),
            Hit::MoreBtn => Some(ButtonKey::More),
            Hit::QuitDialogCancel => Some(ButtonKey::QuitDialogCancel),
            Hit::QuitDialogQuit => Some(ButtonKey::QuitDialogQuit),
            Hit::QuitDialogForce => Some(ButtonKey::QuitDialogForce),
            Hit::InspectClose => Some(ButtonKey::InspectClose),
            Hit::InspectCopyPath => Some(ButtonKey::InspectCopyPath),
            Hit::InspectReveal => Some(ButtonKey::InspectReveal),
            Hit::InspectQuit => Some(ButtonKey::InspectQuit),
            _ => None,
        }
    }

    fn open_more_menu(&mut self) {
        let s = self.strings();
        let has_sel = self.selected_pid.is_some();
        let sel_proc = self.selected_process();
        let has_path = sel_proc.and_then(|p| p.exe_path.as_ref()).is_some();
        let can_quit = sel_proc.is_some_and(|p| !p.is_kernel_pseudo());

        let mut b = MenuBuilder::new();
        let mut view_items: Vec<GlassMenuEntry> = ProcessFilter::ALL
            .into_iter()
            .map(|filter| {
                b.item(
                    filter.label(s),
                    MenuAction::SetFilter(filter),
                    GlassMenuIcon::None,
                    None,
                    self.prefs.filter == filter,
                    true,
                    false,
                )
            })
            .collect();
        if self.prefs.filter == ProcessFilter::Hierarchical {
            view_items.push(GlassMenuEntry::Separator);
            view_items.push(b.item(
                s.menu_expand_all,
                MenuAction::ExpandAll,
                GlassMenuIcon::None,
                None,
                false,
                !self.collapsed_pids.is_empty(),
                false,
            ));
            view_items.push(b.item(
                s.menu_collapse_all,
                MenuAction::CollapseAll,
                GlassMenuIcon::None,
                None,
                false,
                true,
                false,
            ));
        }
        let refresh_items: Vec<GlassMenuEntry> = RefreshInterval::ALL
            .into_iter()
            .map(|refresh| {
                b.item(
                    refresh.label(s),
                    MenuAction::SetRefresh(refresh),
                    GlassMenuIcon::None,
                    None,
                    self.prefs.refresh == refresh,
                    true,
                    false,
                )
            })
            .collect();

        let entries = vec![
            b.item(
                s.menu_refresh_now,
                MenuAction::RefreshNow,
                GlassMenuIcon::Refresh,
                Some("Ctrl+R"),
                false,
                true,
                false,
            ),
            GlassMenuEntry::Separator,
            b.item(
                s.menu_inspect,
                MenuAction::InspectSelected,
                GlassMenuIcon::Info,
                Some("Ctrl+I"),
                false,
                has_sel,
                false,
            ),
            b.item(
                s.menu_quit_process,
                MenuAction::QuitSelected,
                GlassMenuIcon::ForceQuit,
                Some("Del"),
                false,
                can_quit,
                true,
            ),
            b.item(
                s.menu_copy_pid,
                MenuAction::CopyPid,
                GlassMenuIcon::Copy,
                Some("Ctrl+C"),
                false,
                has_sel,
                false,
            ),
            b.item(
                s.menu_copy_path,
                MenuAction::CopyPath,
                GlassMenuIcon::CopyPath,
                None,
                false,
                has_path,
                false,
            ),
            b.item(
                s.menu_open_location,
                MenuAction::RevealSelected,
                GlassMenuIcon::Reveal,
                None,
                false,
                has_path,
                false,
            ),
            GlassMenuEntry::Separator,
            GlassMenuEntry::Submenu {
                label: s.menu_view_section.to_string(),
                icon: GlassMenuIcon::ViewList,
                items: view_items,
            },
            GlassMenuEntry::Submenu {
                label: s.menu_refresh_section.to_string(),
                icon: GlassMenuIcon::Pace,
                items: refresh_items,
            },
            GlassMenuEntry::Separator,
            b.item(
                s.menu_reset_columns,
                MenuAction::ResetColumnWidths,
                GlassMenuIcon::ViewColumns,
                None,
                false,
                !self.prefs.column_widths.is_empty() || !self.prefs.hidden_columns.is_empty(),
                false,
            ),
        ];

        self.pending_menu = Some(PendingActivityMenu {
            client_anchor: (
                self.layout.more_btn.x,
                self.layout.more_btn.bottom() + 4.0 * self.scale,
            ),
            placement: AnchorPlacement::BelowLeft,
            entries,
            actions: b.actions,
        });
    }

    fn open_row_context_menu(&mut self, x: f32, y: f32) {
        let s = self.strings();
        let Some(proc) = self.selected_process() else {
            return;
        };
        let has_path = proc.exe_path.is_some();
        let can_quit = !proc.is_kernel_pseudo();
        let mut b = MenuBuilder::new();
        let entries = vec![
            b.item(
                s.menu_inspect,
                MenuAction::InspectSelected,
                GlassMenuIcon::Info,
                Some("Ctrl+I"),
                false,
                true,
                false,
            ),
            b.item(
                s.menu_quit_process,
                MenuAction::QuitSelected,
                GlassMenuIcon::ForceQuit,
                Some("Del"),
                false,
                can_quit,
                true,
            ),
            GlassMenuEntry::Separator,
            b.item(
                s.menu_copy_pid,
                MenuAction::CopyPid,
                GlassMenuIcon::Copy,
                Some("Ctrl+C"),
                false,
                true,
                false,
            ),
            b.item(
                s.menu_copy_path,
                MenuAction::CopyPath,
                GlassMenuIcon::CopyPath,
                None,
                false,
                has_path,
                false,
            ),
            b.item(
                s.menu_open_location,
                MenuAction::RevealSelected,
                GlassMenuIcon::Reveal,
                None,
                false,
                has_path,
                false,
            ),
        ];
        self.pending_menu = Some(PendingActivityMenu {
            client_anchor: (x, y),
            placement: AnchorPlacement::Cursor,
            entries,
            actions: b.actions,
        });
    }

    fn open_columns_menu(&mut self, x: f32, y: f32) {
        let s = self.strings();
        let mut b = MenuBuilder::new();
        let mut entries = vec![GlassMenuEntry::section(s.menu_columns_section)];
        for &col in self.prefs.tab.available_columns() {
            entries.push(b.item(
                col.label(s),
                MenuAction::ToggleColumn(col),
                GlassMenuIcon::None,
                None,
                self.prefs.is_column_visible(col),
                col.can_hide(),
                false,
            ));
        }
        entries.push(GlassMenuEntry::Separator);
        entries.push(b.item(
            s.menu_reset_columns,
            MenuAction::ResetColumnWidths,
            GlassMenuIcon::None,
            None,
            false,
            !self.prefs.column_widths.is_empty() || !self.prefs.hidden_columns.is_empty(),
            false,
        ));
        self.pending_menu = Some(PendingActivityMenu {
            client_anchor: (x, y),
            placement: AnchorPlacement::Cursor,
            entries,
            actions: b.actions,
        });
    }

    fn execute_menu_action(&mut self, action: MenuAction) {
        self.pending_menu = None;
        let mut full_repaint = false;
        match action {
            MenuAction::InspectSelected => {
                if let Some(pid) = self.selected_pid {
                    self.open_inspect(pid);
                    return;
                }
            }
            MenuAction::QuitSelected => {
                if let Some(pid) = self.selected_pid {
                    self.ask_to_quit(pid);
                    return;
                }
            }
            MenuAction::RevealSelected => {
                if let Some(path) = self
                    .selected_process()
                    .and_then(|p| p.exe_path.as_deref())
                    .map(str::to_owned)
                {
                    reveal_process_in_explorer(&path);
                }
            }
            MenuAction::CopyPid => {
                if let Some(pid) = self.selected_pid {
                    let mut cb = SystemClipboard;
                    cb.set_text(&pid.to_string());
                    self.set_status(self.strings().status_copied.to_string());
                }
            }
            MenuAction::CopyPath => {
                if let Some(path) = self
                    .selected_process()
                    .and_then(|p| p.exe_path.as_deref())
                    .map(str::to_owned)
                {
                    let mut cb = SystemClipboard;
                    cb.set_text(&path);
                    self.set_status(self.strings().status_copied.to_string());
                }
            }
            MenuAction::RefreshNow => {
                if let Some(ref sampler) = self.sampler {
                    sampler.refresh_now();
                }
            }
            MenuAction::SetFilter(filter) => {
                if self.prefs.filter != filter {
                    self.prefs.filter = filter;
                    self.prefs_dirty = true;
                    self.scroller.jump_to(0.0);
                    self.rebuild_rows();
                    full_repaint = true;
                }
            }
            MenuAction::SetRefresh(refresh) => {
                if self.prefs.refresh != refresh {
                    self.prefs.refresh = refresh;
                    self.prefs_dirty = true;
                    if let Some(ref sampler) = self.sampler {
                        sampler.set_interval(refresh);
                    }
                }
            }
            MenuAction::ToggleColumn(col) => {
                if self.prefs.toggle_column(col) {
                    self.prefs_dirty = true;
                    full_repaint = true;
                }
            }
            MenuAction::ResetColumnWidths => {
                self.prefs.column_widths.clear();
                self.prefs.hidden_columns.clear();
                self.prefs_dirty = true;
                full_repaint = true;
            }
            MenuAction::ExpandAll => {
                self.collapsed_pids.clear();
                self.rebuild_rows();
                full_repaint = true;
            }
            MenuAction::CollapseAll => {
                let parents: HashSet<u32> = self.processes.iter().map(|p| p.parent_pid).collect();
                self.collapsed_pids = parents;
                self.rebuild_rows();
                full_repaint = true;
            }
        }
        if full_repaint {
            self.recompute_layout();
            self.mark_full();
        }
    }

    fn toggle_disclosure(&mut self, visible_idx: usize) {
        let Some(row) = self.visible_rows.get(visible_idx) else {
            return;
        };
        if !row.has_children {
            return;
        }
        if let Some(proc) = self.processes.get(row.index) {
            let pid = proc.pid;
            if !self.collapsed_pids.remove(&pid) {
                self.collapsed_pids.insert(pid);
            }
            self.rebuild_rows();
            self.mark_full();
        }
    }

    /// Opens the Process Inspector `(i)` sheet and focuses its primary Close button.
    fn open_inspect(&mut self, pid: u32) {
        self.inspect_pid = Some(pid);
        self.search_focused = false;
        self.recompute_layout();
        self.keyboard_focus = Some(Hit::InspectClose);
        self.mark_full();
    }

    /// Closes the Process Inspector `(i)` sheet and clears any modal focus left inside it.
    fn close_inspect(&mut self) {
        self.inspect_pid = None;
        if matches!(
            self.keyboard_focus,
            Some(
                Hit::InspectClose
                    | Hit::InspectCopyPath
                    | Hit::InspectReveal
                    | Hit::InspectQuit
                    | Hit::InspectChild(_)
            )
        ) {
            self.keyboard_focus = None;
        }
        self.recompute_layout();
        self.mark_full();
    }

    /// Opens the question for the process that has this number now and focuses its default button.
    fn ask_to_quit(&mut self, pid: u32) {
        let Some(proc) = self.processes.iter().find(|p| p.pid == pid) else {
            return;
        };
        let protected = proc.is_kernel_pseudo();
        self.quit_dialog = Some(proc.key());
        self.search_focused = false;
        self.recompute_layout();
        self.keyboard_focus = Some(if protected {
            Hit::QuitDialogCancel
        } else {
            Hit::QuitDialogQuit
        });
        self.mark_full();
    }

    /// Closes the Quit dialog and clears any focus trapped inside it (restoring Inspect focus if
    /// opened from the Inspector sheet).
    fn close_quit_dialog(&mut self) {
        self.quit_dialog = None;
        if matches!(
            self.keyboard_focus,
            Some(Hit::QuitDialogCancel | Hit::QuitDialogQuit | Hit::QuitDialogForce)
        ) {
            self.keyboard_focus = self.inspect_pid.map(|_| Hit::InspectClose);
        }
        self.recompute_layout();
        self.mark_full();
    }

    /// Whether an interactive hit is currently enabled (not dimmed).
    fn is_hit_enabled(&self, hit: Hit) -> bool {
        match hit {
            Hit::QuitBtn | Hit::InspectBtn => self.selected_pid.is_some(),
            Hit::InspectCopyPath | Hit::InspectReveal => self
                .inspect_pid
                .and_then(|pid| self.processes.iter().find(|p| p.pid == pid))
                .and_then(|p| p.exe_path.as_ref())
                .is_some(),
            Hit::InspectQuit => self
                .inspect_pid
                .and_then(|pid| self.processes.iter().find(|p| p.pid == pid))
                .is_some_and(|p| !p.is_kernel_pseudo()),
            _ => true,
        }
    }

    fn perform_quit(&mut self, force: bool) {
        let Some(key) = self.quit_dialog.take() else {
            return;
        };
        if matches!(
            self.keyboard_focus,
            Some(Hit::QuitDialogCancel | Hit::QuitDialogQuit | Hit::QuitDialogForce)
        ) {
            self.keyboard_focus = self.inspect_pid.map(|_| Hit::InspectClose);
        }
        let pid = key.pid;
        let name = self
            .processes
            .iter()
            .find(|p| p.key() == key)
            .map(|p| p.name.clone())
            .unwrap_or_else(|| format!("PID {pid}"));
        let outcome = if force {
            force_quit_process(key)
        } else {
            quit_process_graceful(key)
        };
        let s = self.strings();
        let msg = match outcome {
            QuitOutcome::QuitSent => fill(s.status_quit_sent, &[&name]),
            QuitOutcome::ForceClosed => fill(s.status_force_quit_done, &[&name, &pid]),
            QuitOutcome::Protected => fill(s.quit_dialog_protected, &[&name]),
            QuitOutcome::AccessDenied => fill(s.status_access_denied, &[&name]),
            QuitOutcome::NotFound => fill(s.status_not_found, &[&name]),
            QuitOutcome::NoWindow => fill(s.status_no_window, &[&name]),
            QuitOutcome::Failed => fill(s.status_access_denied, &[&name]),
        };
        if matches!(outcome, QuitOutcome::ForceClosed | QuitOutcome::QuitSent)
            && let Some(ref sampler) = self.sampler
        {
            sampler.refresh_now();
        }
        self.set_status(msg);
    }

    fn scroll_selected_into_view(&mut self) {
        let Some(pid) = self.selected_pid else {
            return;
        };
        let Some(idx) = self
            .visible_rows
            .iter()
            .position(|r| self.processes.get(r.index).is_some_and(|p| p.pid == pid))
        else {
            return;
        };
        let row_h = (ROW_H * self.scale).round();
        let top = idx as f32 * row_h;
        let bottom = top + row_h;
        self.scroller
            .ensure_visible(top, bottom, self.layout.table_viewport.height);
    }

    fn move_selection(&mut self, delta: isize) {
        if self.visible_rows.is_empty() {
            return;
        }
        let cur = self.selected_pid.and_then(|pid| {
            self.visible_rows
                .iter()
                .position(|r| self.processes.get(r.index).is_some_and(|p| p.pid == pid))
        });
        let last = self.visible_rows.len() - 1;
        let next = match cur {
            Some(i) => (i as isize + delta).clamp(0, last as isize) as usize,
            None if delta >= 0 => 0,
            None => last,
        };
        if let Some(proc) = self.processes.get(self.visible_rows[next].index) {
            let prev = self.selected_pid;
            self.selected_pid = Some(proc.pid);
            let prev_scroll = self.scroller.offset();
            self.scroll_selected_into_view();
            if prev.is_none() {
                if let Some(r) = self.button_damage_rect(ButtonKey::Quit) {
                    self.mark_rect(r);
                }
                if let Some(r) = self.button_damage_rect(ButtonKey::Inspect) {
                    self.mark_rect(r);
                }
            }
            if (self.scroller.offset() - prev_scroll).abs() > 0.5 || self.scroller.is_animating() {
                self.mark_rect(self.layout.table_viewport);
            } else {
                self.mark_row_by_pid(prev);
                self.mark_row_by_pid(self.selected_pid);
            }
        }
    }

    fn activate_hit(&mut self, hit: Hit) {
        match hit {
            Hit::QuitBtn => {
                if let Some(pid) = self.selected_pid {
                    self.ask_to_quit(pid);
                }
            }
            Hit::InspectBtn => {
                if let Some(pid) = self.selected_pid {
                    self.open_inspect(pid);
                }
            }
            Hit::MoreBtn => self.open_more_menu(),
            Hit::Tab(tab) => self.select_tab(tab),
            Hit::SearchField => {
                self.search_focused = true;
                let prev = self.keyboard_focus.replace(Hit::SearchField);
                self.mark_hit(prev);
                self.mark_hit(Some(Hit::SearchField));
            }
            Hit::SearchClear => {
                self.search.set_text("");
                self.rebuild_rows();
                self.mark_full();
            }
            Hit::ColumnHeader(col) => {
                let next = self.prefs.sort_for(self.prefs.tab).clicked(col);
                *self.prefs.sort_mut(self.prefs.tab) = next;
                self.prefs_dirty = true;
                self.rebuild_rows();
                self.mark_full();
            }
            Hit::ColumnResize(_) => {}
            Hit::Disclosure(vidx) => self.toggle_disclosure(vidx),
            Hit::Row(vidx) => {
                if let Some(row) = self.visible_rows.get(vidx)
                    && let Some(proc) = self.processes.get(row.index)
                {
                    let prev_sel = self.selected_pid;
                    let had_search = self.search_focused;
                    let prev_focus = self.keyboard_focus;
                    self.selected_pid = Some(proc.pid);
                    self.search_focused = false;
                    self.keyboard_focus = Some(Hit::Row(vidx));
                    self.mark_row_by_pid(prev_sel);
                    self.mark_row_by_pid(self.selected_pid);
                    if prev_sel.is_none() {
                        if let Some(r) = self.button_damage_rect(ButtonKey::Quit) {
                            self.mark_rect(r);
                        }
                        if let Some(r) = self.button_damage_rect(ButtonKey::Inspect) {
                            self.mark_rect(r);
                        }
                    }
                    if had_search || prev_focus == Some(Hit::SearchField) {
                        self.mark_hit(Some(Hit::SearchField));
                    }
                    if prev_focus != Some(Hit::Row(vidx)) {
                        self.mark_hit(prev_focus);
                    }
                }
            }
            Hit::QuitDialogCancel => self.close_quit_dialog(),
            Hit::QuitDialogQuit => self.perform_quit(false),
            Hit::QuitDialogForce => self.perform_quit(true),
            Hit::InspectClose => self.close_inspect(),
            Hit::InspectCopyPath => {
                if let Some(pid) = self.inspect_pid
                    && let Some(path) = self
                        .processes
                        .iter()
                        .find(|p| p.pid == pid)
                        .and_then(|p| p.exe_path.as_deref())
                        .map(str::to_owned)
                {
                    let mut cb = SystemClipboard;
                    cb.set_text(&path);
                    self.set_status(self.strings().status_copied.to_string());
                }
            }
            Hit::InspectReveal => {
                if let Some(pid) = self.inspect_pid
                    && let Some(path) = self
                        .processes
                        .iter()
                        .find(|p| p.pid == pid)
                        .and_then(|p| p.exe_path.as_deref())
                        .map(str::to_owned)
                {
                    reveal_process_in_explorer(&path);
                }
            }
            Hit::InspectQuit => {
                if let Some(pid) = self.inspect_pid
                    && self
                        .processes
                        .iter()
                        .find(|p| p.pid == pid)
                        .is_some_and(|p| !p.is_kernel_pseudo())
                {
                    self.ask_to_quit(pid);
                }
            }
            Hit::InspectChild(cpid) => {
                self.inspect_pid = Some(cpid);
                self.selected_pid = Some(cpid);
                self.recompute_layout();
                self.mark_full();
            }
        }
    }

    fn handle_key_down(&mut self, key: u16, mods: WinModifiers) {
        // Escape closes overlays top-down, then clears search.
        if key == vk::ESCAPE {
            if self.quit_dialog.is_some() {
                self.close_quit_dialog();
            } else if self.inspect_pid.is_some() {
                self.close_inspect();
            } else if self.search_focused || !self.search.is_empty() {
                self.search_focused = false;
                self.search.set_text("");
                self.rebuild_rows();
                self.mark_full();
            }
            return;
        }

        // Modal Quit dialog traps all keyboard navigation (Tab/Shift+Tab/Arrows/Enter/Space).
        if self.quit_dialog.is_some() {
            let controls = self.layout.quit_dialog_focus_controls();
            match key {
                vk::TAB | vk::LEFT | vk::RIGHT => {
                    let reverse = (key == vk::TAB && mods.shift) || key == vk::LEFT;
                    self.step_focus_in(&controls, reverse);
                }
                vk::ENTER | vk::SPACE => {
                    let target = self
                        .keyboard_focus
                        .filter(|f| controls.contains(f))
                        .or_else(|| {
                            (key == vk::ENTER).then(|| {
                                if controls.contains(&Hit::QuitDialogQuit) {
                                    Hit::QuitDialogQuit
                                } else {
                                    Hit::QuitDialogCancel
                                }
                            })
                        });
                    if let Some(hit) = target {
                        if let Some(bk) = Self::button_key_for(Some(hit)) {
                            self.buttons.kick(bk);
                            if let Some(r) = self.button_damage_rect(bk) {
                                self.mark_rect(r);
                            }
                        }
                        self.activate_hit(hit);
                    }
                }
                _ => {}
            }
            return;
        }

        // Modal Process Inspector `(i)` sheet traps keyboard focus inside its controls.
        if let Some(pid) = self.inspect_pid {
            let proc = self.processes.iter().find(|p| p.pid == pid);
            let has_path = proc.and_then(|p| p.exe_path.as_ref()).is_some();
            let can_quit = proc.is_some_and(|p| !p.is_kernel_pseudo());
            let controls = self.layout.inspect_sheet_focus_controls(has_path, can_quit);
            match key {
                vk::TAB => self.step_focus_in(&controls, mods.shift),
                vk::ENTER | vk::SPACE => {
                    let target = self
                        .keyboard_focus
                        .filter(|f| controls.contains(f))
                        .or_else(|| (key == vk::ENTER).then_some(Hit::InspectClose));
                    if let Some(hit) = target {
                        if let Some(bk) = Self::button_key_for(Some(hit)) {
                            self.buttons.kick(bk);
                            if let Some(r) = self.button_damage_rect(bk) {
                                self.mark_rect(r);
                            }
                        }
                        self.activate_hit(hit);
                    }
                }
                _ => {}
            }
            return;
        }

        // Search text field consumes typing/navigation when focused.
        if self.search_focused {
            if key == vk::DOWN {
                self.search_focused = false;
                self.mark_hit(Some(Hit::SearchField));
                self.move_selection(1);
                return;
            }
            if key == vk::TAB {
                self.search_focused = false;
                self.mark_hit(Some(Hit::SearchField));
                self.step_focus(mods.shift);
                return;
            }
            let mut cb = SystemClipboard;
            match self
                .search
                .key(to_ui_key(key), to_ui_modifiers(mods), &mut cb)
            {
                FieldEvent::Edited => {
                    self.scroller.jump_to(0.0);
                    self.rebuild_rows();
                    self.mark_full();
                    return;
                }
                FieldEvent::Moved | FieldEvent::Kept => {
                    self.mark_hit(Some(Hit::SearchField));
                    return;
                }
                FieldEvent::Ignored => {}
            }
        }

        // Global shortcuts.
        if mods.ctrl && !mods.alt {
            match key {
                VK_F => {
                    self.search_focused = true;
                    self.search.select_all();
                    let prev = self.keyboard_focus.replace(Hit::SearchField);
                    self.mark_hit(prev);
                    self.mark_hit(Some(Hit::SearchField));
                    return;
                }
                VK_R => {
                    if let Some(ref sampler) = self.sampler {
                        sampler.refresh_now();
                    }
                    return;
                }
                VK_I => {
                    if let Some(pid) = self.selected_pid {
                        self.open_inspect(pid);
                    }
                    return;
                }
                VK_C => {
                    if let Some(pid) = self.selected_pid {
                        let mut cb = SystemClipboard;
                        cb.set_text(&pid.to_string());
                        self.set_status(self.strings().status_copied.to_string());
                    }
                    return;
                }
                VK_1 => {
                    self.select_tab(ActivityTab::Cpu);
                    return;
                }
                VK_2 => {
                    self.select_tab(ActivityTab::Memory);
                    return;
                }
                VK_3 => {
                    self.select_tab(ActivityTab::Energy);
                    return;
                }
                VK_4 => {
                    self.select_tab(ActivityTab::Disk);
                    return;
                }
                VK_5 => {
                    self.select_tab(ActivityTab::Network);
                    return;
                }
                _ => {}
            }
        }

        if key == vk::F5 {
            if let Some(ref sampler) = self.sampler {
                sampler.refresh_now();
            }
            return;
        }

        if mods.alt && matches!(key, vk::LEFT | vk::RIGHT) {
            let delta = if key == vk::RIGHT { 1 } else { -1 };
            self.select_tab(self.prefs.tab.step_ready(delta));
            return;
        }

        match key {
            vk::TAB => self.step_focus(mods.shift),
            vk::UP => self.move_selection(-1),
            vk::DOWN => self.move_selection(1),
            vk::PAGE_UP => {
                let page = (self.layout.table_viewport.height / (ROW_H * self.scale)).floor() as isize;
                self.move_selection(-page.max(1));
            }
            vk::PAGE_DOWN => {
                let page = (self.layout.table_viewport.height / (ROW_H * self.scale)).floor() as isize;
                self.move_selection(page.max(1));
            }
            vk::HOME => self.move_selection(isize::MIN / 2),
            vk::END => self.move_selection(isize::MAX / 2),
            vk::LEFT | vk::RIGHT => {
                if matches!(self.keyboard_focus, Some(Hit::Tab(_))) {
                    let delta = if key == vk::RIGHT { 1 } else { -1 };
                    let next = self.prefs.tab.step_ready(delta);
                    self.select_tab(next);
                    self.keyboard_focus = Some(Hit::Tab(next));
                } else if self.prefs.filter == ProcessFilter::Hierarchical
                    && let Some(pid) = self.selected_pid
                {
                    if key == vk::LEFT {
                        self.collapsed_pids.insert(pid);
                    } else {
                        self.collapsed_pids.remove(&pid);
                    }
                    self.rebuild_rows();
                    self.mark_full();
                }
            }
            vk::DELETE => {
                if let Some(pid) = self.selected_pid {
                    self.ask_to_quit(pid);
                }
            }
            vk::ENTER | vk::SPACE => {
                if let Some(focus) = self.keyboard_focus {
                    if let Some(bk) = Self::button_key_for(Some(focus)) {
                        self.buttons.kick(bk);
                        if let Some(r) = self.button_damage_rect(bk) {
                            self.mark_rect(r);
                        }
                    }
                    match focus {
                        Hit::Row(_) if key == vk::ENTER => {
                            if let Some(pid) = self.selected_pid {
                                self.open_inspect(pid);
                            }
                        }
                        other => self.activate_hit(other),
                    }
                } else if key == vk::ENTER
                    && let Some(pid) = self.selected_pid
                {
                    self.open_inspect(pid);
                }
            }
            _ => {}
        }
    }

    fn step_focus(&mut self, reverse: bool) {
        let controls = self.layout.focus_ring_controls(self.selected_pid.is_some());
        self.step_focus_in(&controls, reverse);
    }

    fn step_focus_in(&mut self, controls: &[Hit], reverse: bool) {
        if controls.is_empty() {
            return;
        }
        let cur = self
            .keyboard_focus
            .and_then(|f| controls.iter().position(|&c| c == f));
        let next = match (cur, reverse) {
            (Some(i), false) => (i + 1) % controls.len(),
            (Some(i), true) => (i + controls.len() - 1) % controls.len(),
            (None, false) => 0,
            (None, true) => controls.len() - 1,
        };
        let target = controls[next];
        let prev = self.keyboard_focus.replace(target);
        self.search_focused = target == Hit::SearchField;
        if matches!(target, Hit::Row(_)) && self.selected_pid.is_none() {
            self.move_selection(1);
        }
        self.mark_hit(prev);
        self.mark_hit(Some(target));
    }

    /// Handles a left mouse press (`WM_LBUTTONDOWN` with `double_click = false`, or
    /// `WM_LBUTTONDBLCLK` with `double_click = true`, which Windows sends instead of
    /// `WM_LBUTTONDOWN` on rapid repeated clicks under `CS_DBLCLKS`).
    ///
    /// Returns `true` when the host window should capture the pointer for the press.
    fn handle_left_press(
        &mut self,
        x: f32,
        y: f32,
        mods: WinModifiers,
        double_click: bool,
    ) -> bool {
        // Traffic lights press.
        if self.layout.lights.hit_button(x, y).is_some() {
            if self.chrome_state.on_pointer_down(&self.layout.lights, x, y) {
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            self.mark_rect(self.lights_damage_rect());
            return true;
        }

        let hit = self.layout.hit_test(x, y);

        // Clicking the backdrop scrim outside a modal sheet/dialog dismisses it cleanly.
        if hit.is_none() {
            if let Some(qd) = self.layout.quit_dialog {
                if !qd.card.contains(x, y) {
                    self.close_quit_dialog();
                }
                return false;
            }
            if let Some(ref ins) = self.layout.inspect_sheet {
                if !ins.card.contains(x, y) {
                    self.close_inspect();
                }
                return false;
            }
        }

        // Start column resize drag with pointer capture.
        if let Some(Hit::ColumnResize(col)) = hit {
            self.column_drag = Some(ColumnDrag {
                column: col,
                start_x: x,
                start_width_dips: self.prefs.column_width(col),
            });
            self.mark_rect(self.layout.table_header);
            return true;
        }

        // Immediate row selection & search field focus on mouse down (macOS feel).
        match hit {
            Some(Hit::Row(vidx)) => {
                self.activate_hit(Hit::Row(vidx));
                if double_click
                    && self.quit_dialog.is_none()
                    && self.inspect_pid.is_none()
                    && let Some(pid) = self.selected_pid
                {
                    self.open_inspect(pid);
                    self.pressed = None;
                } else {
                    self.pressed = hit;
                }
                false
            }
            Some(Hit::SearchField) => {
                self.search_focused = true;
                let prev = self.keyboard_focus.replace(Hit::SearchField);
                if double_click {
                    self.search.select_all();
                } else {
                    let style = FieldStyle {
                        face: mako_ui::text::FontFace::Regular,
                        size_px: (mako_ui::tokens::Typography::CAPTION * self.scale).round(),
                        text: 0,
                        placeholder: 0,
                        selection: 0,
                        caret: 0,
                    };
                    let idx = self.search.index_at(
                        &mut self.scene.text,
                        self.layout.search_text,
                        x,
                        &style,
                    );
                    self.search.move_to(idx, mods.shift);
                }
                self.pressed = hit;
                self.mark_hit(prev);
                self.mark_hit(Some(Hit::SearchField));
                false
            }
            Some(Hit::Tab(tab)) if tab.is_ready() => {
                self.tab_glide.set_held(true);
                self.pressed = hit;
                self.mark_rect(inflate(self.layout.tabs_track, 16.0 * self.scale));
                true
            }
            other => {
                let had_search = self.search_focused;
                self.search_focused = false;
                if had_search {
                    self.mark_hit(Some(Hit::SearchField));
                }
                self.pressed = other;
                if let Some(h) = other
                    && let Some(bk) = Self::button_key_for(Some(h))
                    && self.is_hit_enabled(h)
                {
                    self.buttons.set_pressed(Some(bk));
                    if let Some(r) = self.button_damage_rect(bk) {
                        self.mark_rect(r);
                    }
                    return true;
                }
                if other == Some(Hit::SearchClear) {
                    self.mark_hit(other);
                    return true;
                }
                false
            }
        }
    }

    /// Completes a left-button release on non-drag/non-chrome controls.
    fn handle_left_release(&mut self, x: f32, y: f32) {
        let released_on = self.layout.hit_test(x, y);
        let pressed = self.pressed.take();
        self.buttons.set_pressed(None);
        self.tab_glide.set_held(false);
        self.mark_hit(pressed);

        // Press-and-release on the same control activates; releasing elsewhere cancels.
        if let (Some(p), Some(r)) = (pressed, released_on)
            && p == r
            && !matches!(p, Hit::Row(_) | Hit::SearchField)
            && self.is_hit_enabled(r)
        {
            self.activate_hit(r);
        }
    }
}

impl AppWindowHandler for ActivityApp {
    fn menus(&mut self) -> Vec<AppMenu> {
        self.app_menus()
    }

    fn menu_command(&mut self, window: &mut MakoAppWindow, command: u32) {
        if let Some(action) = self.menu_actions.get(command) {
            self.execute_menu_action(action);
        }
        window.set_animating(self.needs_frame());
    }

    fn chrome_hit_test(&self, local_x: f32, local_y: f32) -> ChromeHitTarget {
        standard_chrome_hit_test(
            self.width as f32,
            self.height as f32,
            self.layout.scale,
            true,
            self.maximized,
            local_x,
            local_y,
            self.layout.lights.hit_button(local_x, local_y),
            self.layout.is_toolbar_drag_area(local_x, local_y),
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        if self.column_drag.is_some() || matches!(self.hovered, Some(Hit::ColumnResize(_))) {
            return WinCursor::ResizeEw;
        }
        if matches!(self.hovered, Some(Hit::SearchField)) {
            return WinCursor::Text;
        }
        WinCursor::Arrow
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        match event {
            AppWindowEvent::WorkerWake => {
                self.drain_background(window);
            }
            AppWindowEvent::AnimationTick => {
                self.step_animations(Instant::now());
                self.paint(window);
                return;
            }
            AppWindowEvent::PaintRequested => {
                self.mark_full();
                self.paint(window);
                return;
            }
            AppWindowEvent::Minimized => {
                if !self.minimized {
                    self.minimized = true;
                    if let Some(ref sampler) = self.sampler {
                        sampler.set_paused(true);
                    }
                }
                // Release the CPU framebuffer while minimized; reallocated on restore.
                self.frame = Vec::new();
                self.mark_full();
            }
            AppWindowEvent::Resized {
                width,
                height,
                dpi_scale,
                maximized,
            } => {
                self.maximized = maximized;
                let min_now = window.is_minimized();
                if min_now != self.minimized {
                    self.minimized = min_now;
                    if let Some(ref sampler) = self.sampler {
                        sampler.set_paused(min_now);
                    }
                }
                if width > 0 && height > 0 {
                    self.width = width;
                    self.height = height;
                    self.scale = dpi_scale;
                    self.recompute_layout();
                    self.mark_full();
                    self.paint(window);
                    return;
                }
            }
            AppWindowEvent::MoveFinished => {
                self.persist_preferences(window);
            }
            AppWindowEvent::FocusChanged(focused) => {
                self.focused = focused;
                if self.chrome_state.on_focus_changed(focused) {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                if !focused {
                    self.column_drag = None;
                    self.pressed = None;
                    self.buttons.set_pressed(None);
                    self.tab_glide.set_held(false);
                    if self.chrome_state.on_pointer_leave() {
                        self.chrome_anim.sync_targets(&self.chrome_state);
                    }
                }
                self.mark_full();
            }
            AppWindowEvent::SystemThemeChanged(os_dark) => {
                self.os_dark = os_dark;
                let dark = self.appearance.interface.dark(os_dark);
                if dark != self.host_dark {
                    self.host_dark = dark;
                    window.set_dark_mode(dark);
                    window.set_glass(self.appearance.glass, dark);
                }
                self.mark_full();
            }
            AppWindowEvent::SystemMotionChanged(reduced) => {
                self.system_reduce_motion = reduced;
                self.sync_motion_preference();
            }
            AppWindowEvent::MouseMove { x, y, .. } => {
                if let Some(drag) = self.column_drag {
                    let delta_dips = (x - drag.start_x) / self.scale.max(0.5);
                    self.prefs
                        .set_column_width(drag.column, drag.start_width_dips + delta_dips);
                    self.prefs_dirty = true;
                    self.recompute_layout();
                    self.mark_full();
                    window.set_animating(self.needs_frame());
                    return;
                }

                if self.chrome_state.on_pointer_move(&self.layout.lights, x, y) {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                    self.mark_rect(self.lights_damage_rect());
                }

                let hit = self.layout.hit_test(x, y);
                if hit != self.hovered {
                    let prev_hit = self.hovered;
                    self.hovered = hit;
                    let enabled_btn = hit
                        .filter(|&h| self.is_hit_enabled(h))
                        .and_then(|h| Self::button_key_for(Some(h)));
                    self.buttons.set_hovered(enabled_btn);
                    self.mark_hit(prev_hit);
                    self.mark_hit(hit);
                }
            }
            AppWindowEvent::MouseLeave => {
                if self.chrome_state.on_pointer_leave() {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                    self.mark_rect(self.lights_damage_rect());
                }
                if let Some(prev) = self.hovered.take() {
                    self.buttons.set_hovered(None);
                    self.mark_hit(Some(prev));
                }
            }
            AppWindowEvent::CaptureLost => {
                self.column_drag = None;
                let prev_pressed = self.pressed.take();
                self.buttons.set_pressed(None);
                self.tab_glide.set_held(false);
                if self.chrome_state.on_pointer_leave() {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                    self.mark_rect(self.lights_damage_rect());
                }
                self.mark_hit(prev_pressed);
            }
            AppWindowEvent::MouseDown {
                x,
                y,
                button,
                mods,
            } => {
                // Right click (`button == 1` in `MakoAppWindow`): row context menu or column picker.
                if button == 1 {
                    if self.quit_dialog.is_none() && self.inspect_pid.is_none() {
                        if self.layout.table_header.contains(x, y) {
                            self.open_columns_menu(x, y);
                        } else if let Some(Hit::Row(vidx) | Hit::Disclosure(vidx)) =
                            self.layout.hit_test(x, y)
                        {
                            self.activate_hit(Hit::Row(vidx));
                            self.open_row_context_menu(x, y);
                        }
                    }
                    window.set_animating(self.needs_frame());
                    return;
                }
                if button != 0 {
                    return;
                }
                if self.handle_left_press(x, y, mods, false) {
                    window.capture_pointer();
                }
            }
            AppWindowEvent::MouseUp { x, y, button, .. } => {
                if button != 0 {
                    return;
                }
                if self.column_drag.take().is_some() {
                    window.release_pointer();
                    if self.prefs_dirty {
                        self.persist_preferences(window);
                    }
                    self.mark_rect(self.layout.table_header);
                    window.set_animating(self.needs_frame());
                    return;
                }

                if self.chrome_state.is_capturing() {
                    let update = self.chrome_state.on_pointer_up(&self.layout.lights, x, y);
                    if update.dirty {
                        self.chrome_anim.sync_targets(&self.chrome_state);
                    }
                    window.release_pointer();
                    match update.action {
                        Some(ChromeAction::Close) => {
                            self.closing = true;
                            window.request_close();
                        }
                        Some(ChromeAction::Minimize) => window.minimize(),
                        Some(ChromeAction::ToggleMaximize) => {
                            window.toggle_maximize();
                            self.mark_full();
                        }
                        None => {}
                    }
                    self.mark_rect(self.lights_damage_rect());
                    window.set_animating(self.needs_frame());
                    return;
                }

                window.release_pointer();
                self.handle_left_release(x, y);
                if self.prefs_dirty {
                    self.persist_preferences(window);
                }
            }
            AppWindowEvent::DoubleClick { x, y, mods } => {
                if self.handle_left_press(x, y, mods, true) {
                    window.capture_pointer();
                }
            }
            AppWindowEvent::Wheel { x, y, delta_y, .. } => {
                if self.column_drag.is_some()
                    || self.quit_dialog.is_some()
                    || self.inspect_pid.is_some()
                {
                    return;
                }
                if self.layout.table_viewport.contains(x, y) && self.layout.max_scroll > 0.0 {
                    let step = -delta_y * WHEEL_STEP * self.scale;
                    self.scroller.scroll_by(step);
                    self.recompute_layout();
                    self.scene.forget_overlay_glass();
                    self.mark_rect(self.layout.table_viewport);
                }
            }
            AppWindowEvent::KeyDown { vk: key, mods } => {
                self.handle_key_down(key, mods);
                if self.prefs_dirty {
                    self.persist_preferences(window);
                }
            }
            AppWindowEvent::Char(ch) => {
                if self.search_focused
                    && self.quit_dialog.is_none()
                    && self.inspect_pid.is_none()
                    && self.search.char(ch) == FieldEvent::Edited
                {
                    self.scroller.jump_to(0.0);
                    self.rebuild_rows();
                    self.mark_full();
                }
            }
            AppWindowEvent::CloseRequested | AppWindowEvent::SmokeTimeout => {
                self.closing = true;
                self.persist_preferences(window);
                window.request_close();
                return;
            }
            AppWindowEvent::DisksChanged | AppWindowEvent::FilesOver(_) => {}
            AppWindowEvent::WallpaperChanged => {
                if let Some(ref capture) = self.menu_capture {
                    refresh_menu_capture_wallpaper(capture);
                }
            }
            AppWindowEvent::ExternalDrop(_) | AppWindowEvent::KeyUp { .. } => {}
        }
        window.set_animating(self.needs_frame());
    }

    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        if let Some(outcome) = self.completed_menu_action.take() {
            if let Some(action) = outcome {
                self.execute_menu_action(action);
                if self.prefs_dirty {
                    self.persist_preferences(window);
                }
            }
            self.paint(window);
            window.set_animating(self.needs_frame());
        }

        let menu = self.pending_menu.take()?;
        window.release_pointer();
        let anchor = window.client_to_screen(menu.client_anchor.0, menu.client_anchor.1);
        let monitor_rect = window.monitor_rect();
        let theme = DockTheme::from_mode(self.appearance.glass_mode(self.os_dark))
            .with_appearance(self.appearance, self.os_dark);
        let scale = self.scale;
        let dcomp_ctx = window.ensure_dcomp_ctx();
        let completed = Rc::clone(&self.completed_menu_action);
        if self.menu_capture.is_none() {
            self.menu_capture = dcomp_ctx.as_deref().map(start_menu_capture);
        }
        let capture = self.menu_capture.clone();
        Some(Box::new(move || {
            // The system's blur only if the Dock's glass is not there by now.
            let capture = capture.as_ref().and_then(wait_for_menu_capture);
            let cmd = show_glass_menu(
                anchor,
                monitor_rect,
                menu.placement,
                &theme,
                scale,
                &menu.entries,
                GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture.as_ref(),
                    dock_material: true,
                    ..Default::default()
                },
            );
            completed.set(Some(cmd.and_then(|id| menu.resolve(id))));
            Some(Box::new(|win, handler| {
                let _ = handler.take_deferred_modal(win);
            }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::InterfaceTheme;
    use shell_core::activity::ProcessKind;

    fn mock_snapshot() -> ActivitySnapshot {
        let mut procs = vec![
            ProcessEntry {
                pid: 4,
                parent_pid: 0,
                create_time: 1,
                name: "System".into(),
                exe_path: None,
                user: "SYSTEM".into(),
                kind: ProcessKind::System,
                has_window: false,
                is_current_user: false,
                cpu_percent: 4.8,
                cpu_time_secs: 14.0 * 3600.0 + 27.0 * 60.0 + 20.04,
                gpu_percent: 0.4,
                gpu_time_secs: 45.2,
                energy_impact: 8.6,
                avg_energy_impact: 7.4,
                eco_qos: false,
                threads: 312,
                handles: 4820,
                wake_ups_per_sec: 1458,
                memory_private_bytes: 18 * 1024 * 1024,
                memory_commit_bytes: 24 * 1024 * 1024,
                memory_shared_bytes: 6 * 1024 * 1024,
                memory_peak_bytes: 30 * 1024 * 1024,
                read_bytes: 180 * 1024 * 1024,
                write_bytes: 95 * 1024 * 1024,
                read_bytes_per_sec: 1_240 * 1024,
                write_bytes_per_sec: 480 * 1024,
                io_ops: 84_210,
                net_sent_bytes: 0,
                net_rcvd_bytes: 0,
                net_sent_per_sec: 0,
                net_rcvd_per_sec: 0,
                net_connections: 6,
                base_priority: 8,
                session_id: 0,
            },
            ProcessEntry {
                pid: 1024,
                parent_pid: 4,
                create_time: 100,
                name: "mako-shell.exe".into(),
                exe_path: Some(r"C:\Program Files\Mako\mako-shell.exe".into()),
                user: "Daniel".into(),
                kind: ProcessKind::X64,
                has_window: true,
                is_current_user: true,
                cpu_percent: 12.4,
                cpu_time_secs: 35.0 * 60.0 + 12.40,
                gpu_percent: 6.2,
                gpu_time_secs: 5.0 * 60.0 + 35.43,
                energy_impact: 29.8,
                avg_energy_impact: 24.1,
                eco_qos: false,
                threads: 28,
                handles: 642,
                wake_ups_per_sec: 325,
                memory_private_bytes: 142 * 1024 * 1024,
                memory_commit_bytes: 196 * 1024 * 1024,
                memory_shared_bytes: 48 * 1024 * 1024,
                memory_peak_bytes: 180 * 1024 * 1024,
                read_bytes: 42 * 1024 * 1024,
                write_bytes: 12 * 1024 * 1024,
                read_bytes_per_sec: 320 * 1024,
                write_bytes_per_sec: 84 * 1024,
                io_ops: 14_320,
                net_sent_bytes: 0,
                net_rcvd_bytes: 0,
                net_sent_per_sec: 0,
                net_rcvd_per_sec: 0,
                net_connections: 4,
                base_priority: 8,
                session_id: 1,
            },
            ProcessEntry {
                pid: 2048,
                parent_pid: 1024,
                create_time: 200,
                name: "mako-finder.exe".into(),
                exe_path: Some(r"C:\Program Files\Mako\mako-finder.exe".into()),
                user: "Daniel".into(),
                kind: ProcessKind::X64,
                has_window: true,
                is_current_user: true,
                cpu_percent: 3.2,
                cpu_time_secs: 4.0 * 60.0 + 18.10,
                gpu_percent: 0.8,
                gpu_time_secs: 18.4,
                energy_impact: 6.2,
                avg_energy_impact: 5.1,
                eco_qos: false,
                threads: 14,
                handles: 280,
                wake_ups_per_sec: 92,
                memory_private_bytes: 84 * 1024 * 1024,
                memory_commit_bytes: 112 * 1024 * 1024,
                memory_shared_bytes: 22 * 1024 * 1024,
                memory_peak_bytes: 96 * 1024 * 1024,
                read_bytes: 14 * 1024 * 1024,
                write_bytes: 4 * 1024 * 1024,
                read_bytes_per_sec: 128 * 1024,
                write_bytes_per_sec: 16 * 1024,
                io_ops: 6_180,
                net_sent_bytes: 0,
                net_rcvd_bytes: 0,
                net_sent_per_sec: 0,
                net_rcvd_per_sec: 0,
                net_connections: 2,
                base_priority: 8,
                session_id: 1,
            },
            ProcessEntry {
                pid: 3072,
                parent_pid: 1024,
                create_time: 300,
                name: "mako-activity.exe".into(),
                exe_path: Some(r"C:\Program Files\Mako\mako-activity.exe".into()),
                user: "Daniel".into(),
                kind: ProcessKind::X64,
                has_window: true,
                is_current_user: true,
                cpu_percent: 1.9,
                cpu_time_secs: 2.26,
                gpu_percent: 0.2,
                gpu_time_secs: 0.90,
                energy_impact: 3.1,
                avg_energy_impact: 2.8,
                eco_qos: false,
                threads: 10,
                handles: 194,
                wake_ups_per_sec: 14,
                memory_private_bytes: 58 * 1024 * 1024,
                memory_commit_bytes: 72 * 1024 * 1024,
                memory_shared_bytes: 18 * 1024 * 1024,
                memory_peak_bytes: 64 * 1024 * 1024,
                read_bytes: 6 * 1024 * 1024,
                write_bytes: 1024 * 1024,
                read_bytes_per_sec: 0,
                write_bytes_per_sec: 0,
                io_ops: 840,
                net_sent_bytes: 0,
                net_rcvd_bytes: 0,
                net_sent_per_sec: 0,
                net_rcvd_per_sec: 0,
                net_connections: 1,
                base_priority: 8,
                session_id: 1,
            },
            ProcessEntry {
                pid: 4096,
                parent_pid: 4,
                create_time: 400,
                name: "Code.exe".into(),
                exe_path: Some(r"C:\Apps\VSCode\Code.exe".into()),
                user: "Daniel".into(),
                kind: ProcessKind::X64,
                has_window: true,
                is_current_user: true,
                cpu_percent: 18.7,
                cpu_time_secs: 6.0 * 3600.0 + 18.0 * 60.0 + 4.16,
                gpu_percent: 9.4,
                gpu_time_secs: 14.0 * 60.0 + 12.23,
                energy_impact: 46.2,
                avg_energy_impact: 38.5,
                eco_qos: false,
                threads: 46,
                handles: 1210,
                wake_ups_per_sec: 410,
                memory_private_bytes: 1_280 * 1024 * 1024,
                memory_commit_bytes: 1_640 * 1024 * 1024,
                memory_shared_bytes: 210 * 1024 * 1024,
                memory_peak_bytes: 1_520 * 1024 * 1024,
                read_bytes: 420 * 1024 * 1024,
                write_bytes: 190 * 1024 * 1024,
                read_bytes_per_sec: 4_820 * 1024,
                write_bytes_per_sec: 2_310 * 1024,
                io_ops: 245_900,
                net_sent_bytes: 18 * 1024 * 1024,
                net_rcvd_bytes: 142 * 1024 * 1024,
                net_sent_per_sec: 48 * 1024,
                net_rcvd_per_sec: 612 * 1024,
                net_connections: 24,
                base_priority: 8,
                session_id: 1,
            },
        ];
        // Add extra background processes so the table fills the viewport realistically.
        for i in 0..18 {
            procs.push(ProcessEntry {
                pid: 5000 + i,
                parent_pid: 4,
                create_time: 500 + u64::from(i),
                name: format!("svchost-worker-{i:02}.exe"),
                exe_path: None,
                user: if i % 3 == 0 {
                    "LOCAL SERVICE".into()
                } else {
                    "Daniel".into()
                },
                kind: ProcessKind::X64,
                has_window: false,
                is_current_user: i % 3 != 0,
                cpu_percent: (1.5 - i as f32 * 0.06).max(0.0),
                cpu_time_secs: 120.0 + f64::from(i) * 37.2,
                gpu_percent: 0.0,
                gpu_time_secs: 0.0,
                energy_impact: (2.2 - i as f32 * 0.08).max(0.1),
                avg_energy_impact: (1.9 - i as f32 * 0.07).max(0.1),
                eco_qos: i % 2 == 0,
                threads: 6 + (i % 7),
                handles: 90 + i * 17,
                wake_ups_per_sec: u64::from(12 + i * 5),
                memory_private_bytes: (24 + u64::from(i) * 9) * 1024 * 1024,
                memory_commit_bytes: (32 + u64::from(i) * 11) * 1024 * 1024,
                memory_shared_bytes: 8 * 1024 * 1024,
                memory_peak_bytes: (40 + u64::from(i) * 10) * 1024 * 1024,
                read_bytes: (u64::from(i) + 1) * 1024 * 1024,
                write_bytes: (u64::from(i) + 1) * 512 * 1024,
                read_bytes_per_sec: u64::from(i % 4) * 24 * 1024,
                write_bytes_per_sec: u64::from(i % 3) * 12 * 1024,
                io_ops: u64::from(300 + i * 45),
                net_sent_bytes: 0,
                net_rcvd_bytes: 0,
                net_sent_per_sec: 0,
                net_rcvd_per_sec: 0,
                net_connections: i % 5,
                base_priority: 8,
                session_id: 1,
            });
        }
        ActivitySnapshot {
            processes: procs,
            summary: SystemSummary {
                cpu_system_pct: 14.25,
                cpu_user_pct: 24.60,
                cpu_idle_pct: 61.15,
                total_threads: 5_509,
                total_processes: 312,
                total_handles: 142_880,
                logical_cpus: 16,
                physical_memory_bytes: 32 * 1024 * 1024 * 1024,
                memory_used_bytes: 17_400 * 1024 * 1024,
                memory_cached_bytes: 6_200 * 1024 * 1024,
                swap_used_bytes: 1_240 * 1024 * 1024,
                app_memory_bytes: 13_600 * 1024 * 1024,
                wired_memory_bytes: 3_800 * 1024 * 1024,
                commit_total_bytes: 21_500 * 1024 * 1024,
                commit_limit_bytes: 38 * 1024 * 1024 * 1024,
                memory_pressure_pct: 55.0,
                energy_impact_total: 104.2,
                battery_present: true,
                battery_percent: Some(84),
                battery_charging: false,
                battery_plugged_in: false,
                battery_remaining_secs: Some(4 * 3600 + 18 * 60),
                disk_reads_in: 412_890,
                disk_writes_out: 219_450,
                disk_data_read: 4_820 * 1024 * 1024,
                disk_data_written: 1_940 * 1024 * 1024,
                disk_read_per_sec: 6_540 * 1024,
                disk_write_per_sec: 2_890 * 1024,
                disk_reads_ops_per_sec: 184,
                disk_writes_ops_per_sec: 92,
                net_packets_in: 1_240_910,
                net_packets_out: 682_400,
                net_data_rcvd: 1_420 * 1024 * 1024,
                net_data_sent: 248 * 1024 * 1024,
                net_rcvd_per_sec: 1_840 * 1024,
                net_sent_per_sec: 420 * 1024,
                net_packets_in_per_sec: 1_420,
                net_packets_out_per_sec: 610,
                net_etw_active: false,
            },
        }
    }

    fn test_app(width: u32, height: u32, scale: f32, dark: bool) -> ActivityApp {
        let (_ipc_tx, ipc_rx) = mpsc::channel();
        let (_s_tx, sample_rx) = mpsc::channel();
        let appearance = Appearance {
            interface: if dark {
                InterfaceTheme::Dark
            } else {
                InterfaceTheme::Light
            },
            ..Appearance::default()
        };
        let fonts = Win32FontSource.load_ui_fonts();
        let mut app = ActivityApp::new(
            std::env::temp_dir().join("mako-activity-test.json"),
            ActivityPreferences::default(),
            appearance,
            Language::EnUs,
            dark,
            fonts,
            width,
            height,
            scale,
            ipc_rx,
            sample_rx,
        );
        let snap = mock_snapshot();
        // Seed a realistic 48-point telemetry wave for graph verification.
        for i in 0..48 {
            let t = i as f32 * 0.28;
            app.history.push(HistorySample {
                cpu_system_pct: (11.0 + (t * 0.7).sin() * 5.0 + (t * 1.9).cos() * 2.0).clamp(4.0, 28.0),
                cpu_user_pct: (22.0 + (t * 0.5).cos() * 11.0 + (t * 1.3).sin() * 6.0).clamp(8.0, 48.0),
                memory_pressure_pct: (50.0 + (t * 0.4).sin() * 9.0).clamp(25.0, 75.0),
                energy_impact: (64.0 + (t * 0.6).sin() * 28.0 + (t * 1.4).cos() * 14.0).clamp(12.0, 120.0),
                disk_read_per_sec: ((4.0 + (t * 0.8).sin() * 3.2).max(0.2) * 1024.0 * 1024.0) as u64,
                disk_write_per_sec: ((2.0 + (t * 1.1).cos() * 1.6).max(0.1) * 1024.0 * 1024.0) as u64,
                net_rcvd_per_sec: ((1.8 + (t * 0.9).sin() * 1.2).max(0.1) * 1024.0 * 1024.0) as u64,
                net_sent_per_sec: ((0.5 + (t * 1.3).cos() * 0.35).max(0.05) * 1024.0 * 1024.0) as u64,
            });
        }
        app.apply_snapshot(snap, Vec::new());
        app
    }

    #[test]
    fn tab_switch_animates_and_settles_to_zero_idle() {
        let mut app = test_app(1060, 660, 1.0, false);
        assert!(!app.needs_animation(), "rest state requests zero frames");

        app.select_tab(ActivityTab::Memory);
        assert!(app.needs_animation(), "tab pill glides on springs");

        let mut now = Instant::now();
        let mut frames = 0;
        while app.needs_animation() {
            now += Duration::from_millis(8);
            app.step_animations(now);
            frames += 1;
            assert!(frames < 300, "springs must settle quickly");
        }
        assert!(!app.needs_animation(), "0% GPU at idle after settling");
        assert!(!app.step_animations(now + Duration::from_millis(8)));
    }

    #[test]
    fn all_five_tabs_switch_via_shortcuts_and_settle_to_zero_idle() {
        let mut app = test_app(1060, 660, 1.0, false);
        let ctrl = WinModifiers {
            ctrl: true,
            ..Default::default()
        };
        let cases = [
            (VK_2, ActivityTab::Memory),
            (VK_3, ActivityTab::Energy),
            (VK_4, ActivityTab::Disk),
            (VK_5, ActivityTab::Network),
            (VK_1, ActivityTab::Cpu),
        ];
        let mut now = Instant::now();
        for (key, expected) in cases {
            app.handle_key_down(key, ctrl);
            assert_eq!(app.prefs.tab, expected);
            assert_eq!(app.layout.columns.len(), expected.available_columns().len());
            let mut frames = 0;
            while app.needs_animation() {
                now += Duration::from_millis(8);
                app.step_animations(now);
                frames += 1;
                assert!(frames < 300, "{expected:?} springs must settle quickly");
            }
            assert!(!app.needs_animation());
        }
    }

    #[test]
    fn keyboard_navigation_search_inspect_and_quit_flow_work() {
        let mut app = test_app(1060, 660, 1.0, true);
        let none = WinModifiers::default();
        let ctrl = WinModifiers {
            ctrl: true,
            ..Default::default()
        };

        // Arrow down selects first row (highest CPU = Code.exe PID 4096).
        app.handle_key_down(vk::DOWN, none);
        assert_eq!(app.selected_pid, Some(4096));

        // Ctrl+I opens Inspector sheet; Escape closes it.
        app.handle_key_down(VK_I, ctrl);
        assert_eq!(app.inspect_pid, Some(4096));
        app.handle_key_down(vk::ESCAPE, none);
        assert_eq!(app.inspect_pid, None);

        // Delete opens Quit confirmation; Escape dismisses it.
        app.handle_key_down(vk::DELETE, none);
        assert_eq!(app.quit_dialog.map(|key| key.pid), Some(4096));
        app.handle_key_down(vk::ESCAPE, none);
        assert_eq!(app.quit_dialog, None);

        // Ctrl+F focuses search and typing narrows the list to mako-finder.
        app.handle_key_down(VK_F, ctrl);
        assert!(app.search_focused);
        for ch in "finder".chars() {
            app.search.char(ch);
        }
        app.rebuild_rows();
        assert_eq!(app.visible_rows.len(), 1);
        assert_eq!(app.processes[app.visible_rows[0].index].pid, 2048);
    }

    #[test]
    fn hierarchical_expand_collapse_and_column_toggle_work() {
        let mut app = test_app(1060, 660, 1.0, false);
        app.execute_menu_action(MenuAction::SetFilter(ProcessFilter::Hierarchical));
        let expanded_count = app.visible_rows.len();

        // Collapse PID 1024 (mako-shell, which has 2 children: finder & activity).
        let shell_row = app
            .visible_rows
            .iter()
            .position(|r| app.processes[r.index].pid == 1024)
            .unwrap();
        app.toggle_disclosure(shell_row);
        assert_eq!(app.visible_rows.len(), expanded_count - 2);

        app.execute_menu_action(MenuAction::ExpandAll);
        assert_eq!(app.visible_rows.len(), expanded_count);

        // Hiding Handles removes it from visible columns; ProcessName cannot be hidden.
        let before_cols = app.layout.columns.len();
        app.execute_menu_action(MenuAction::ToggleColumn(ColumnId::Handles));
        assert_eq!(app.layout.columns.len(), before_cols - 1);
        app.execute_menu_action(MenuAction::ToggleColumn(ColumnId::ProcessName));
        assert_eq!(app.layout.columns.len(), before_cols - 1);
    }

    /// Renders offscreen PNG snapshots for visual verification across Light, Dark, 2x DPI,
    /// Memory tab, Hierarchical + Inspect sheet, and Quit dialog.
    ///
    /// Run with:
    /// `$env:MAKO_ACTIVITY_SNAPSHOT_DIR = "$env:TEMP\mako-activity-snap"; cargo test -p platform-windows activity_snapshot -- --ignored`
    #[test]
    #[ignore]
    fn activity_snapshot() {
        let dir = std::env::var_os("MAKO_ACTIVITY_SNAPSHOT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("mako-activity-snap"));
        std::fs::create_dir_all(&dir).unwrap();

        let write_shot = |name: &str, app: &mut ActivityApp| {
            app.render_frame();
            let (w, h) = (app.width, app.height);
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for &px in &app.frame {
                rgb.push(((px >> 16) & 0xFF) as u8);
                rgb.push(((px >> 8) & 0xFF) as u8);
                rgb.push((px & 0xFF) as u8);
            }
            std::fs::write(
                dir.join(format!("activity-{name}.png")),
                crate::test_png::encode_png(w, h, &rgb),
            )
            .unwrap();
        };

        // 1. Light CPU (selected row + hover)
        let mut light_cpu = test_app(1060, 660, 1.0, false);
        light_cpu.selected_pid = Some(1024);
        light_cpu.hovered = Some(Hit::Row(0));
        write_shot("light-cpu", &mut light_cpu);

        // 2. Dark CPU
        let mut dark_cpu = test_app(1060, 660, 1.0, true);
        dark_cpu.selected_pid = Some(4096);
        write_shot("dark-cpu", &mut dark_cpu);

        // 3. Dark Memory tab
        let mut dark_mem = test_app(1060, 660, 1.0, true);
        dark_mem.select_tab(ActivityTab::Memory);
        let mut now = Instant::now();
        while dark_mem.needs_animation() {
            now += Duration::from_millis(8);
            dark_mem.step_animations(now);
        }
        dark_mem.selected_pid = Some(4096);
        write_shot("dark-memory", &mut dark_mem);

        // 4. Light Hierarchical + Process Inspector `(i)` sheet
        let mut light_inspect = test_app(1060, 660, 1.0, false);
        light_inspect.execute_menu_action(MenuAction::SetFilter(ProcessFilter::Hierarchical));
        light_inspect.selected_pid = Some(1024);
        light_inspect.inspect_pid = Some(1024);
        light_inspect.recompute_layout();
        write_shot("light-inspect", &mut light_inspect);

        // 5. Dark Quit / Force Quit confirmation dialog
        let mut dark_quit = test_app(1060, 660, 1.0, true);
        dark_quit.selected_pid = Some(4096);
        dark_quit.ask_to_quit(4096);
        dark_quit.recompute_layout();
        write_shot("dark-quit-dialog", &mut dark_quit);

        // 6. Light 2x DPI (HiDPI crispness check)
        let mut light_2x = test_app(2120, 1320, 2.0, false);
        light_2x.selected_pid = Some(1024);
        write_shot("light-2x-cpu", &mut light_2x);

        // 7. Light Energy tab (EcoQoS, Preventing Sleep, Battery, Energy Impact graph)
        let mut light_energy = test_app(1060, 660, 1.0, false);
        light_energy.select_tab(ActivityTab::Energy);
        let mut now = Instant::now();
        while light_energy.needs_animation() {
            now += Duration::from_millis(8);
            light_energy.step_animations(now);
        }
        light_energy.selected_pid = Some(4096);
        write_shot("light-energy", &mut light_energy);

        // 8. Dark Disk tab (Read/Write rates + dual Disk Activity graph)
        let mut dark_disk = test_app(1060, 660, 1.0, true);
        dark_disk.select_tab(ActivityTab::Disk);
        let mut now = Instant::now();
        while dark_disk.needs_animation() {
            now += Duration::from_millis(8);
            dark_disk.step_animations(now);
        }
        dark_disk.selected_pid = Some(4096);
        write_shot("dark-disk", &mut dark_disk);

        // 9. Dark Network tab (Connections, rates, dual Network graph + ETW hint)
        let mut dark_net = test_app(1060, 660, 1.0, true);
        dark_net.select_tab(ActivityTab::Network);
        let mut now = Instant::now();
        while dark_net.needs_animation() {
            now += Duration::from_millis(8);
            dark_net.step_animations(now);
        }
        dark_net.selected_pid = Some(4096);
        write_shot("dark-network", &mut dark_net);
    }

    #[test]
    fn native_glass_menus_queue_for_more_row_and_columns_with_submenus_and_sections() {
        let mut app = test_app(1060, 660, 1.0, true);
        app.selected_pid = Some(4096);
        // Paint initial full frame and verify idle rest state.
        let initial_rects = app.damage.take_rects((app.width as i32, app.height as i32), &[]);
        assert_eq!(initial_rects.len(), 1);
        app.render_rect(initial_rects[0]);
        assert!(!app.needs_frame(), "rest state must not request frames");

        // 1. More (...) menu queues a native BelowLeft glass_menu with View & Update submenus.
        app.open_more_menu();
        let more = app.pending_menu.take().expect("More menu queued");
        assert_eq!(more.placement, AnchorPlacement::BelowLeft);
        assert!(
            more.entries
                .iter()
                .any(|e| matches!(e, GlassMenuEntry::Submenu { .. })),
            "More menu must organize View & Refresh as native submenus"
        );
        // Inspect action resolves cleanly and opens the Inspect sheet.
        let inspect_id = more
            .actions
            .iter()
            .find_map(|&(id, act)| (act == MenuAction::InspectSelected).then_some(id))
            .expect("Inspect action present");
        app.execute_menu_action(more.resolve(inspect_id).unwrap());
        assert_eq!(app.inspect_pid, Some(4096));
        app.inspect_pid = None;

        // 2. Row context menu queues a Cursor-anchored glass_menu with destructive Quit.
        app.open_row_context_menu(120.0, 140.0);
        let row_menu = app.pending_menu.take().expect("Row context menu queued");
        assert_eq!(row_menu.placement, AnchorPlacement::Cursor);
        assert!(row_menu.entries.iter().any(|e| matches!(
            e,
            GlassMenuEntry::Item {
                destructive: true,
                enabled: true,
                ..
            }
        )));

        // 3. Column header menu uses Section header + disabled ProcessName column.
        app.open_columns_menu(240.0, 60.0);
        let col_menu = app.pending_menu.take().expect("Columns menu queued");
        assert_eq!(col_menu.placement, AnchorPlacement::Cursor);
        assert!(matches!(
            col_menu.entries.first(),
            Some(GlassMenuEntry::Section { .. })
        ));
        assert!(col_menu.entries.iter().any(|e| matches!(
            e,
            GlassMenuEntry::Item {
                checked: true,
                enabled: false,
                ..
            }
        )));
    }

    #[test]
    fn rapid_repeated_clicks_on_more_button_and_headers_have_no_cooldown() {
        let mut app = test_app(1060, 660, 1.0, true);
        let none = WinModifiers::default();
        let mx = app.layout.more_btn.center_x();
        let my = app.layout.more_btn.center_y();

        // Click 1 (WM_LBUTTONDOWN + WM_LBUTTONUP): queues native menu.
        assert!(app.handle_left_press(mx, my, none, false));
        app.handle_left_release(mx, my);
        assert!(app.pending_menu.take().is_some());

        // Click 2 within double-click window (WM_LBUTTONDBLCLK + WM_LBUTTONUP): re-queues immediately.
        assert!(app.handle_left_press(mx, my, none, true));
        app.handle_left_release(mx, my);
        assert!(app.pending_menu.take().is_some());

        // Rapid-click a column header twice to flip sort direction.
        let col = app.layout.columns[1];
        let initial_dir = app.prefs.sort_for(app.prefs.tab).direction;
        app.handle_left_press(col.rect.center_x(), col.rect.center_y(), none, false);
        app.handle_left_release(col.rect.center_x(), col.rect.center_y());
        let after_first = app.prefs.sort_for(app.prefs.tab).direction;
        assert_ne!(after_first, initial_dir);
        app.handle_left_press(col.rect.center_x(), col.rect.center_y(), none, true);
        app.handle_left_release(col.rect.center_x(), col.rect.center_y());
        assert_eq!(app.prefs.sort_for(app.prefs.tab).direction, initial_dir);

        // Double-clicking a table row still opens the Process Inspector `(i)`.
        let row = app.layout.visible_rows[0];
        app.handle_left_press(row.rect.center_x(), row.rect.center_y(), none, true);
        app.handle_left_release(row.rect.center_x(), row.rect.center_y());
        assert!(app.inspect_pid.is_some());
    }

    #[test]
    fn modal_dialogs_trap_keyboard_focus_and_dismiss_on_scrim_click() {
        let mut app = test_app(1060, 660, 1.0, true);
        let none = WinModifiers::default();
        let shift = WinModifiers {
            shift: true,
            ..Default::default()
        };
        app.selected_pid = Some(4096);

        // 1. Inspect sheet traps Tab focus inside its own controls and never switches tabs behind it.
        app.open_inspect(4096);
        assert_eq!(app.keyboard_focus, Some(Hit::InspectClose));
        app.handle_key_down(vk::TAB, none);
        assert!(matches!(
            app.keyboard_focus,
            Some(
                Hit::InspectCopyPath
                    | Hit::InspectReveal
                    | Hit::InspectQuit
                    | Hit::InspectClose
            )
        ));
        let tab_before = app.prefs.tab;
        app.handle_key_down(VK_2, WinModifiers { ctrl: true, ..Default::default() });
        assert_eq!(app.prefs.tab, tab_before, "Ctrl+2 must not leak behind modal Inspect sheet");

        // Clicking outside the Inspect card on the scrim dismisses it cleanly.
        assert!(!app.handle_left_press(8.0, 60.0, none, false));
        assert_eq!(app.inspect_pid, None);

        // 2. Quit dialog traps Tab/Shift+Tab/Arrows and activating Cancel via Space closes it safely.
        app.ask_to_quit(4096);
        assert_eq!(app.keyboard_focus, Some(Hit::QuitDialogQuit));
        app.handle_key_down(vk::TAB, shift);
        assert_eq!(app.keyboard_focus, Some(Hit::QuitDialogCancel));
        app.handle_key_down(vk::SPACE, none);
        assert_eq!(app.quit_dialog, None);

        // 3. Protected process Quit dialog only focuses Cancel/Close and Enter closes instead of quitting.
        app.selected_pid = Some(4);
        app.ask_to_quit(4);
        assert_eq!(app.keyboard_focus, Some(Hit::QuitDialogCancel));
        app.handle_key_down(vk::ENTER, none);
        assert_eq!(app.quit_dialog, None);
    }

    #[test]
    fn reduced_motion_snaps_scroller_and_tab_switch_immediately() {
        let mut app = test_app(1060, 660, 1.0, true);
        let mut appearance = app.appearance;
        appearance.reduce_motion = true;
        app.apply_ipc_message(ActivityMessage::AppearanceChanged { appearance }, None);

        // Switching tabs with reduced motion settles immediately without requesting animation frames.
        app.select_tab(ActivityTab::Memory);
        assert!(
            !app.tab_glide.is_moving(),
            "tab pill must snap immediately when reduce_motion is active"
        );
        app.buttons.set_hovered(Some(ButtonKey::More));
        app.buttons.kick(ButtonKey::More);
        assert!(
            !app.buttons.is_moving(),
            "button springs must stay settled under reduce_motion"
        );
        app.scroller.set_bounds(2000.0, 400.0);
        app.scroller.scroll_by(144.0);
        assert_eq!(
            app.scroller.offset(),
            144.0,
            "scroller offset must snap immediately under reduce_motion"
        );
        assert_eq!(app.scroller.offset(), app.scroller.target());

        // Overlay scrollbar fades out cleanly and returns to 0% GPU idle.
        let mut sim_now = Instant::now();
        for _ in 0..200 {
            if !app.scroller.is_animating() {
                break;
            }
            sim_now += Duration::from_millis(16);
            app.step_animations(sim_now);
        }
        assert!(!app.scroller.is_animating());
        let rects = app.damage.take_rects((app.width as i32, app.height as i32), &[]);
        for r in rects {
            app.render_rect(r);
        }
        assert!(!app.needs_frame(), "0% GPU at idle under reduce_motion");
    }

    #[test]
    #[ignore = "diagnostic timing for More (...) menu click"]
    fn activity_click_more_perf() {
        // Full hidden MakoAppWindow click + button release animation timing
        let cfg = AppWindowConfig::activity(ScreenRect::new(0, 0, 1060, 660), true, true);
        let mut window =
            MakoAppWindow::create_hidden(&cfg).expect("create hidden activity window");
        let (w, h, scale) = window.client_size_and_dpi();
        let mut app = test_app(w, h, scale, true);
        app.selected_pid = Some(4096);
        let t0 = Instant::now();
        app.paint(&mut window);
        eprintln!(
            "hidden window first paint ({w}x{h} @{scale}x): {:.2}ms",
            t0.elapsed().as_secs_f64() * 1000.0
        );

        let mx = app.layout.more_btn.center_x();
        let my = app.layout.more_btn.center_y();
        let t1 = Instant::now();
        app.on_event(
            &mut window,
            AppWindowEvent::MouseMove {
                x: mx,
                y: my,
                mods: WinModifiers::default(),
            },
        );
        app.paint(&mut window);
        let move_ms = t1.elapsed().as_secs_f64() * 1000.0;
        let t2 = Instant::now();
        app.on_event(
            &mut window,
            AppWindowEvent::MouseDown {
                x: mx,
                y: my,
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        app.paint(&mut window);
        let down_ms = t2.elapsed().as_secs_f64() * 1000.0;
        let t3 = Instant::now();
        app.on_event(
            &mut window,
            AppWindowEvent::MouseUp {
                x: mx,
                y: my,
                button: 0,
                mods: WinModifiers::default(),
            },
        );
        app.paint(&mut window);
        let up_ms = t3.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "click MoreBtn: move={move_ms:.2}ms down={down_ms:.2}ms up={up_ms:.2}ms menu_queued={}",
            app.pending_menu.is_some()
        );
        assert!(app.pending_menu.is_some());

        // Simulate animation ticks until settled
        let t4 = Instant::now();
        let mut ticks = 0;
        let mut sim_now = Instant::now();
        while app.needs_animation() {
            sim_now += Duration::from_millis(8);
            if app.step_animations(sim_now) {
                app.paint(&mut window);
                ticks += 1;
            }
            if ticks > 200 {
                break;
            }
        }
        eprintln!(
            "button release animation: {ticks} frames in {:.2}ms ({:.2}ms/frame)",
            t4.elapsed().as_secs_f64() * 1000.0,
            (t4.elapsed().as_secs_f64() * 1000.0) / ticks.max(1) as f64
        );
    }
    #[test]
    fn the_menu_bar_says_what_can_be_done_and_does_it() {
        use crate::app_menus::testing::{assert_sound, can, command, is_on};

        let mut app = test_app(1100, 700, 1.0, false);
        let s = app.strings();
        app.selected_pid = None;
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(!can(&menus, s.menu_inspect) && !can(&menus, s.menu_quit_process));
        assert!(is_on(&menus, s.tab_cpu) && is_on(&menus, s.filter_all));

        let tree = command(&menus, s.filter_hierarchical);
        app.execute_menu_action(app.menu_actions.get(tree).unwrap());
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(is_on(&menus, s.filter_hierarchical) && !is_on(&menus, s.filter_all));
        assert!(can(&menus, s.menu_collapse_all));

        // With the search in use, the copy is the text's.
        app.search_focused = true;
        let menus = app.app_menus();
        assert_sound(&menus);
        assert!(can(&menus, shell_core::ui_strings(app.lang).paste));
    }
}

//! Menu builder, action dispatcher, and seamless horizontal menu-scrubbing controller
//! for the Mako top menu bar.

use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;

use shell_core::{
    ActiveAppInfo, BatteryStatus, ControlCenterState, DockTheme, DockThemeMode, Language,
    MenuBarConfig, NetworkStatus, PinnedApp, SpotlightItem, TopBarItemId, TopBarMenuKind,
    TopBarSystemItem, WindowId, WindowInfo, display_name_from_exe, normalize_app_id,
    should_show_in_dock, ui_strings,
};
use shell_ipc::{DockMessage, IpcThemeMode, default_pipe_name, send_dock_message};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_0, VK_A, VK_C, VK_F, VK_F1, VK_F4, VK_F5, VK_F11, VK_N, VK_O, VK_OEM_MINUS, VK_OEM_PLUS,
    VK_P, VK_S, VK_V, VK_W, VK_X, VK_Y, VK_Z,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::dpi::MonitorEntry;
use crate::glass_menu::{GlassBackdropContext, GlassMenuOutcome, show_glass_menu_with_scrub};
use crate::glass_panels::{
    ForceQuitAppEntry, PanelOutcome, PreferencesDraft, show_about_mako_dialog, show_battery_panel,
    show_clock_calendar_panel, show_confirm_dialog, show_control_center_panel,
    show_force_quit_dialog, show_info_card_dialog, show_network_panel, show_preferences_dialog,
    show_spotlight_search,
};
use crate::menu_bar_window::BarScrubTarget;
use crate::system_status::{
    WindowSnapMode, bring_app_windows_to_front, focus_window_id, hide_app_windows,
    hide_other_apps, lock_workstation, minimize_window_id, open_shell_target,
    query_battery_status_fast, query_system_info, quit_app_windows, restart_system,
    send_shortcut_to_window, show_all_windows, shutdown_system, sleep_system, snap_window_id,
    toggle_maximize_window_id,
};

/// Message posted by an out-of-borrow `TopBarModalJob` to update the active highlight pill
/// on a monitor's top menu bar during seamless horizontal menu scrubbing.
pub const WM_APP_MENUBAR_SET_ACTIVE: u32 = 0x8000 + 43;

pub fn encode_top_bar_item(item: Option<TopBarItemId>) -> isize {
    match item {
        None => 0,
        Some(TopBarItemId::Left(kind)) => {
            let idx = TopBarMenuKind::ALL
                .iter()
                .position(|&k| k == kind)
                .unwrap_or(0) as isize;
            1 + idx
        }
        Some(TopBarItemId::Right(sys)) => {
            let idx = TopBarSystemItem::ALL
                .iter()
                .position(|&k| k == sys)
                .unwrap_or(0) as isize;
            100 + idx
        }
    }
}

pub fn decode_top_bar_item(raw: isize) -> Option<TopBarItemId> {
    if raw <= 0 {
        None
    } else if raw < 100 {
        TopBarMenuKind::ALL
            .get((raw - 1) as usize)
            .copied()
            .map(TopBarItemId::Left)
    } else {
        TopBarSystemItem::ALL
            .get((raw - 100) as usize)
            .copied()
            .map(TopBarItemId::Right)
    }
}

// Command IDs for left-side top menu bar dropdowns
const CMD_MAKO_ABOUT: u32 = 100;
const CMD_MAKO_PREFS: u32 = 101;
const CMD_MAKO_THEME_LIGHT: u32 = 102;
const CMD_MAKO_THEME_DARK: u32 = 103;
const CMD_MAKO_THEME_DYN_LIGHT: u32 = 104;
const CMD_MAKO_THEME_DYN_DARK: u32 = 105;
const CMD_MAKO_FORCE_QUIT: u32 = 106;
const CMD_MAKO_SLEEP: u32 = 107;
const CMD_MAKO_RESTART: u32 = 108;
const CMD_MAKO_SHUTDOWN: u32 = 109;
const CMD_MAKO_LOCK: u32 = 110;
const CMD_MAKO_QUIT_SHELL: u32 = 111;

const CMD_APP_ABOUT: u32 = 200;
const CMD_APP_HIDE: u32 = 201;
const CMD_APP_HIDE_OTHERS: u32 = 202;
const CMD_APP_SHOW_ALL: u32 = 203;
const CMD_APP_QUIT: u32 = 204;

const CMD_FILE_NEW_WINDOW: u32 = 300;
const CMD_FILE_NEW_FOLDER: u32 = 301;
const CMD_FILE_OPEN: u32 = 302;
const CMD_FILE_SAVE: u32 = 303;
const CMD_FILE_PRINT: u32 = 304;
const CMD_FILE_CLOSE: u32 = 305;

const CMD_EDIT_UNDO: u32 = 400;
const CMD_EDIT_REDO: u32 = 401;
const CMD_EDIT_CUT: u32 = 402;
const CMD_EDIT_COPY: u32 = 403;
const CMD_EDIT_PASTE: u32 = 404;
const CMD_EDIT_SELECT_ALL: u32 = 405;
const CMD_EDIT_FIND: u32 = 406;

const CMD_VIEW_ICONS: u32 = 500;
const CMD_VIEW_LIST: u32 = 501;
const CMD_VIEW_COLUMNS: u32 = 502;
const CMD_VIEW_HIDDEN: u32 = 503;
const CMD_VIEW_REFRESH: u32 = 504;
const CMD_VIEW_ZOOM_IN: u32 = 505;
const CMD_VIEW_ZOOM_OUT: u32 = 506;
const CMD_VIEW_ACTUAL: u32 = 507;
const CMD_VIEW_FULLSCREEN: u32 = 508;

const CMD_GO_RECENTS: u32 = 600;
const CMD_GO_HOME: u32 = 601;
const CMD_GO_DESKTOP: u32 = 602;
const CMD_GO_DOCUMENTS: u32 = 603;
const CMD_GO_DOWNLOADS: u32 = 604;
const CMD_GO_PICTURES: u32 = 605;
const CMD_GO_MUSIC: u32 = 606;
const CMD_GO_THIS_PC: u32 = 607;
const CMD_GO_TERMINAL: u32 = 608;

const CMD_WIN_MINIMIZE: u32 = 700;
const CMD_WIN_MAXIMIZE: u32 = 701;
const CMD_WIN_TILE_LEFT: u32 = 702;
const CMD_WIN_TILE_RIGHT: u32 = 703;
const CMD_WIN_CENTER: u32 = 704;
const CMD_WIN_BRING_ALL: u32 = 705;
const CMD_WIN_FOCUS_BASE: u32 = 720;

const CMD_HELP_APP: u32 = 800;
const CMD_HELP_SEARCH: u32 = 801;
const CMD_HELP_SHORTCUTS: u32 = 802;
const CMD_HELP_ABOUT: u32 = 803;

/// Effect returned to `DockApp` after a top menu bar interaction completes.
#[derive(Debug, Clone, PartialEq)]
pub enum TopBarEffect {
    None,
    SetTheme(DockThemeMode),
    ApplyPreferences(PreferencesDraft),
    OpenFinderAt(PathBuf),
    LaunchTarget(String),
    QuitMako,
}

/// Snapshot of state passed into a modal top-bar popup/scrub session.
pub struct TopBarSessionContext<'a> {
    pub monitor: MonitorEntry,
    pub theme: &'a DockTheme,
    pub lang: Language,
    pub use_24h: bool,
    pub gpu_active: bool,
    pub active_app: &'a ActiveAppInfo,
    pub all_windows: &'a [WindowInfo],
    pub shell_pid: u32,
    pub pinned_apps: &'a [PinnedApp],
    pub menu_bar_cfg: &'a MenuBarConfig,
    pub replace_taskbar: bool,
    pub autostart: bool,
    pub battery: BatteryStatus,
    pub network: &'a NetworkStatus,
    pub control_center: &'a ControlCenterState,
    pub spotlight_catalog: &'a [SpotlightItem],
    pub scrub_targets: &'a [BarScrubTarget],
    pub backdrop: GlassBackdropContext<'a>,
}

/// Owned payload for `TopBarModalJob::BarItem` (boxed to keep `TopBarModalJob` compact).
pub struct BarItemJob {
    pub monitor_idx: usize,
    pub initial_item: TopBarItemId,
    pub notify_hwnd_raw: isize,
    pub monitor: MonitorEntry,
    pub theme: DockTheme,
    pub lang: Language,
    pub use_24h: bool,
    pub gpu_active: bool,
    pub active_app: ActiveAppInfo,
    pub all_windows: Vec<WindowInfo>,
    pub shell_pid: u32,
    pub pinned_apps: Vec<PinnedApp>,
    pub menu_bar_cfg: MenuBarConfig,
    pub replace_taskbar: bool,
    pub autostart: bool,
    pub battery: BatteryStatus,
    pub network: NetworkStatus,
    pub control_center: ControlCenterState,
    pub spotlight_catalog: Vec<SpotlightItem>,
    pub scrub_targets: Vec<BarScrubTarget>,
    pub dcomp_ctx: Option<Rc<DCompContext>>,
    pub capture_source: Option<CaptureSource>,
}

/// Self-contained modal job executed completely OUTSIDE `LayeredDockWindow`'s `RefCell` borrow
/// so nested Win32 messages (`WM_TIMER`, `WM_APP_ANIM_VSYNC`, `WM_HOTKEY`, etc.) NEVER re-enter
/// or stall the shell!
pub enum TopBarModalJob {
    BarItem(Box<BarItemJob>),
    Spotlight {
        monitor: MonitorEntry,
        theme: DockTheme,
        lang: Language,
        spotlight_catalog: Vec<SpotlightItem>,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
    Preferences {
        monitor: MonitorEntry,
        theme: DockTheme,
        lang: Language,
        initial: PreferencesDraft,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
}

impl TopBarModalJob {
    pub fn run(self) -> TopBarEffect {
        match self {
            Self::BarItem(job) => {
                let BarItemJob {
                    monitor_idx,
                    initial_item,
                    notify_hwnd_raw,
                    monitor,
                    theme,
                    lang,
                    use_24h,
                    gpu_active,
                    active_app,
                    all_windows,
                    shell_pid,
                    pinned_apps,
                    menu_bar_cfg,
                    replace_taskbar,
                    autostart,
                    battery,
                    network,
                    control_center,
                    spotlight_catalog,
                    scrub_targets,
                    dcomp_ctx,
                    capture_source,
                } = *job;
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                };
                let ctx = TopBarSessionContext {
                    monitor,
                    theme: &theme,
                    lang,
                    use_24h,
                    gpu_active,
                    active_app: &active_app,
                    all_windows: &all_windows,
                    shell_pid,
                    pinned_apps: &pinned_apps,
                    menu_bar_cfg: &menu_bar_cfg,
                    replace_taskbar,
                    autostart,
                    battery,
                    network: &network,
                    control_center: &control_center,
                    spotlight_catalog: &spotlight_catalog,
                    scrub_targets: &scrub_targets,
                    backdrop,
                };
                run_top_bar_item_session(initial_item, &ctx, |active_opt| {
                    if notify_hwnd_raw != 0 {
                        let hwnd = HWND(notify_hwnd_raw as *mut c_void);
                        let encoded = encode_top_bar_item(active_opt);
                        // SAFETY: Thread-safe message to our own Dock HWND to update the active pill.
                        let _ = unsafe {
                            PostMessageW(
                                Some(hwnd),
                                WM_APP_MENUBAR_SET_ACTIVE,
                                WPARAM(monitor_idx),
                                LPARAM(encoded),
                            )
                        };
                    }
                })
            }
            Self::Spotlight {
                monitor,
                theme,
                lang,
                spotlight_catalog,
                dcomp_ctx,
                capture_source,
            } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                };
                run_spotlight_dialog(monitor, &theme, lang, spotlight_catalog, backdrop)
            }
            Self::Preferences {
                monitor,
                theme,
                lang,
                initial,
                dcomp_ctx,
                capture_source,
            } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                };
                let next = run_preferences_modal(monitor, &theme, lang, initial.clone(), backdrop);
                if next != initial {
                    TopBarEffect::ApplyPreferences(next)
                } else {
                    TopBarEffect::None
                }
            }
        }
    }
}

/// Runs a complete interactive session starting at `initial_item`, supporting instant
/// zero-click horizontal scrubbing across ALL left menus and right system panels!
pub fn run_top_bar_item_session(
    initial_item: TopBarItemId,
    ctx: &TopBarSessionContext<'_>,
    mut on_active_changed: impl FnMut(Option<TopBarItemId>),
) -> TopBarEffect {
    let mut current = Some(initial_item);
    let mut effect = TopBarEffect::None;

    while let Some(item_id) = current.take() {
        if item_id == TopBarItemId::Right(TopBarSystemItem::Search) {
            on_active_changed(None);
            effect = run_spotlight_dialog(
                ctx.monitor,
                ctx.theme,
                ctx.lang,
                ctx.spotlight_catalog.to_vec(),
                ctx.backdrop,
            );
            break;
        }
        on_active_changed(Some(item_id));
        let Some(target) = ctx.scrub_targets.iter().find(|t| t.item_id == item_id) else {
            break;
        };
        let mon_rect = ctx.monitor.metrics.screen_rect;
        let dpi = ctx.monitor.metrics.dpi_scale;

        match item_id {
            TopBarItemId::Left(kind) => {
                let entries = build_left_menu_entries(kind, ctx);
                let anchor = (target.screen_rect.x, target.screen_rect.bottom());
                let outcome = show_glass_menu_with_scrub(
                    anchor,
                    mon_rect,
                    AnchorPlacement::BelowLeft,
                    ctx.theme,
                    dpi,
                    &entries,
                    ctx.backdrop,
                    ctx.scrub_targets,
                    Some(item_id),
                );
                match outcome {
                    GlassMenuOutcome::ScrubTo(next_id) => {
                        current = Some(next_id);
                    }
                    GlassMenuOutcome::NavigateHorizontal(delta) => {
                        current = step_scrub_target(ctx.scrub_targets, item_id, delta);
                    }
                    GlassMenuOutcome::Selected(cmd) => {
                        on_active_changed(None);
                        effect = execute_left_command(cmd, ctx);
                        break;
                    }
                    GlassMenuOutcome::Dismissed => break,
                }
            }
            TopBarItemId::Right(sys_item) => {
                let anchor = (target.screen_rect.right(), target.screen_rect.bottom());
                let outcome = match sys_item {
                    TopBarSystemItem::Battery => {
                        let fresh = query_battery_status_fast(ctx.battery.power_mode);
                        show_battery_panel(
                            anchor,
                            mon_rect,
                            ctx.theme,
                            dpi,
                            fresh,
                            ctx.lang,
                            ctx.backdrop,
                            ctx.scrub_targets,
                            Some(item_id),
                        )
                    }
                    TopBarSystemItem::Network => show_network_panel(
                        anchor,
                        mon_rect,
                        ctx.theme,
                        dpi,
                        ctx.network.clone(),
                        ctx.lang,
                        ctx.backdrop,
                        ctx.scrub_targets,
                        Some(item_id),
                    ),
                    TopBarSystemItem::Search => {
                        on_active_changed(None);
                        show_spotlight_search(
                            mon_rect,
                            ctx.theme,
                            dpi,
                            ctx.spotlight_catalog.to_vec(),
                            ctx.lang,
                            ctx.backdrop,
                        )
                    }
                    TopBarSystemItem::ControlCenter => show_control_center_panel(
                        anchor,
                        mon_rect,
                        ctx.monitor.hmon_raw,
                        ctx.theme,
                        dpi,
                        ctx.control_center.clone(),
                        ctx.lang,
                        ctx.backdrop,
                        ctx.scrub_targets,
                        Some(item_id),
                    ),
                    TopBarSystemItem::Clock => show_clock_calendar_panel(
                        anchor,
                        mon_rect,
                        ctx.theme,
                        dpi,
                        ctx.lang,
                        ctx.use_24h,
                        ctx.backdrop,
                        ctx.scrub_targets,
                        Some(item_id),
                    ),
                };
                match outcome {
                    PanelOutcome::ScrubTo(next_id) => {
                        current = Some(next_id);
                    }
                    PanelOutcome::NavigateHorizontal(delta) => {
                        current = step_scrub_target(ctx.scrub_targets, item_id, delta);
                    }
                    PanelOutcome::ThemeChanged(next_mode) => {
                        effect = TopBarEffect::SetTheme(next_mode);
                        break;
                    }
                    PanelOutcome::OpenFinderFolder(path) => {
                        effect = TopBarEffect::OpenFinderAt(PathBuf::from(path));
                        break;
                    }
                    PanelOutcome::LaunchApp(target_str) => {
                        effect = TopBarEffect::LaunchTarget(target_str);
                        break;
                    }
                    PanelOutcome::Closed => break,
                }
            }
        }
    }

    on_active_changed(None);
    effect
}

/// Opens the standalone Spotlight Universal Search floating bar (triggered via `Alt+Space`).
pub fn run_spotlight_dialog(
    monitor: MonitorEntry,
    theme: &DockTheme,
    lang: Language,
    catalog: Vec<SpotlightItem>,
    backdrop: GlassBackdropContext<'_>,
) -> TopBarEffect {
    match show_spotlight_search(
        monitor.metrics.screen_rect,
        theme,
        monitor.metrics.dpi_scale,
        catalog,
        lang,
        backdrop,
    ) {
        PanelOutcome::OpenFinderFolder(path) => TopBarEffect::OpenFinderAt(PathBuf::from(path)),
        PanelOutcome::LaunchApp(t) => TopBarEffect::LaunchTarget(t),
        _ => TopBarEffect::None,
    }
}

/// Opens the interactive Liquid Glass Mako Preferences dialog (callable from Mako menu or Dock menu).
pub fn run_preferences_modal(
    monitor: MonitorEntry,
    theme: &DockTheme,
    lang: Language,
    initial: PreferencesDraft,
    backdrop: GlassBackdropContext<'_>,
) -> PreferencesDraft {
    show_preferences_dialog(
        monitor.metrics.screen_rect,
        theme,
        monitor.metrics.dpi_scale,
        initial,
        lang,
        backdrop,
    )
}

fn step_scrub_target(targets: &[BarScrubTarget], current: TopBarItemId, delta: i32) -> Option<TopBarItemId> {
    if targets.is_empty() {
        return None;
    }
    let idx = targets.iter().position(|t| t.item_id == current)?;
    let next = (idx as i32 + delta).rem_euclid(targets.len() as i32) as usize;
    Some(targets[next].item_id)
}

fn item(
    id: u32,
    label: impl Into<String>,
    icon: GlassMenuIcon,
    shortcut: Option<&str>,
    checked: bool,
    destructive: bool,
) -> GlassMenuEntry {
    GlassMenuEntry::Item {
        id,
        label: label.into(),
        icon,
        shortcut_text: shortcut.map(str::to_string),
        checked,
        destructive,
    }
}

fn build_left_menu_entries(kind: TopBarMenuKind, ctx: &TopBarSessionContext<'_>) -> Vec<GlassMenuEntry> {
    let s = ui_strings(ctx.lang);
    let app_name = &ctx.active_app.display_name;
    let is_finder = ctx.active_app.is_finder_or_desktop;

    match kind {
        TopBarMenuKind::Mako => vec![
            item(CMD_MAKO_ABOUT, s.about_mako, GlassMenuIcon::Info, None, false, false),
            GlassMenuEntry::Separator,
            item(CMD_MAKO_PREFS, s.mako_preferences, GlassMenuIcon::Settings, Some("Ctrl+,"), false, false),
            GlassMenuEntry::Submenu {
                label: s.appearance.to_string(),
                icon: GlassMenuIcon::Appearance,
                items: vec![
                    item(
                        CMD_MAKO_THEME_LIGHT,
                        s.theme_light,
                        GlassMenuIcon::Appearance,
                        None,
                        ctx.theme.mode == DockThemeMode::Light,
                        false,
                    ),
                    item(
                        CMD_MAKO_THEME_DARK,
                        s.theme_dark,
                        GlassMenuIcon::Appearance,
                        None,
                        ctx.theme.mode == DockThemeMode::Dark,
                        false,
                    ),
                    item(
                        CMD_MAKO_THEME_DYN_LIGHT,
                        s.theme_dynamic_light,
                        GlassMenuIcon::Appearance,
                        None,
                        ctx.theme.mode == DockThemeMode::DynamicLight,
                        false,
                    ),
                    item(
                        CMD_MAKO_THEME_DYN_DARK,
                        s.theme_dynamic_dark,
                        GlassMenuIcon::Appearance,
                        None,
                        ctx.theme.mode == DockThemeMode::DynamicDark,
                        false,
                    ),
                ],
            },
            GlassMenuEntry::Separator,
            item(CMD_MAKO_FORCE_QUIT, s.force_quit, GlassMenuIcon::ForceQuit, Some("Ctrl+Alt+Esc"), false, false),
            GlassMenuEntry::Separator,
            item(CMD_MAKO_SLEEP, s.sleep, GlassMenuIcon::Sleep, None, false, false),
            item(CMD_MAKO_RESTART, s.restart, GlassMenuIcon::Restart, None, false, false),
            item(CMD_MAKO_SHUTDOWN, s.shutdown, GlassMenuIcon::Shutdown, None, false, true),
            GlassMenuEntry::Separator,
            item(CMD_MAKO_LOCK, s.lock_screen, GlassMenuIcon::Lock, Some("Win+L"), false, false),
            item(CMD_MAKO_QUIT_SHELL, s.quit_mako_restore, GlassMenuIcon::Quit, None, false, true),
        ],
        TopBarMenuKind::App => vec![
            item(
                CMD_APP_ABOUT,
                format!("{} {app_name}", s.about_prefix),
                GlassMenuIcon::Info,
                None,
                false,
                false,
            ),
            GlassMenuEntry::Separator,
            item(
                CMD_APP_HIDE,
                format!("{} {app_name}", s.hide_prefix),
                GlassMenuIcon::Hide,
                None,
                false,
                false,
            ),
            item(CMD_APP_HIDE_OTHERS, s.hide_others, GlassMenuIcon::Hide, None, false, false),
            item(CMD_APP_SHOW_ALL, s.show_all, GlassMenuIcon::ShowAll, None, false, false),
            GlassMenuEntry::Separator,
            item(
                CMD_APP_QUIT,
                format!("{} {app_name}", s.quit_prefix),
                GlassMenuIcon::Close,
                Some("Alt+F4"),
                false,
                true,
            ),
        ],
        TopBarMenuKind::File => {
            if is_finder {
                vec![
                    item(CMD_FILE_NEW_WINDOW, s.new_finder_window, GlassMenuIcon::NewTab, Some("Ctrl+N"), false, false),
                    item(CMD_FILE_NEW_FOLDER, s.new_folder, GlassMenuIcon::NewFolder, Some("Ctrl+Shift+N"), false, false),
                    GlassMenuEntry::Separator,
                    item(CMD_GO_HOME, s.go_home, GlassMenuIcon::Home, None, false, false),
                    GlassMenuEntry::Separator,
                    item(CMD_FILE_CLOSE, s.close_window, GlassMenuIcon::Close, Some("Ctrl+W"), false, false),
                ]
            } else {
                vec![
                    item(CMD_FILE_NEW_WINDOW, s.new_window, GlassMenuIcon::NewTab, Some("Ctrl+N"), false, false),
                    item(CMD_FILE_OPEN, s.open, GlassMenuIcon::Open, Some("Ctrl+O"), false, false),
                    GlassMenuEntry::Separator,
                    item(CMD_FILE_SAVE, s.save, GlassMenuIcon::File, Some("Ctrl+S"), false, false),
                    item(CMD_FILE_PRINT, s.print, GlassMenuIcon::File, Some("Ctrl+P"), false, false),
                    GlassMenuEntry::Separator,
                    item(CMD_FILE_CLOSE, s.close_window, GlassMenuIcon::Close, Some("Ctrl+W"), false, false),
                ]
            }
        }
        TopBarMenuKind::Edit => vec![
            item(CMD_EDIT_UNDO, s.undo, GlassMenuIcon::Undo, Some("Ctrl+Z"), false, false),
            item(CMD_EDIT_REDO, s.redo, GlassMenuIcon::Redo, Some("Ctrl+Y"), false, false),
            GlassMenuEntry::Separator,
            item(CMD_EDIT_CUT, s.cut, GlassMenuIcon::Cut, Some("Ctrl+X"), false, false),
            item(CMD_EDIT_COPY, s.copy, GlassMenuIcon::Copy, Some("Ctrl+C"), false, false),
            item(CMD_EDIT_PASTE, s.paste, GlassMenuIcon::Paste, Some("Ctrl+V"), false, false),
            item(CMD_EDIT_SELECT_ALL, s.select_all, GlassMenuIcon::SelectAll, Some("Ctrl+A"), false, false),
            GlassMenuEntry::Separator,
            item(CMD_EDIT_FIND, s.find, GlassMenuIcon::Search, Some("Ctrl+F"), false, false),
        ],
        TopBarMenuKind::View => {
            if is_finder {
                vec![
                    item(CMD_VIEW_ICONS, s.as_icons, GlassMenuIcon::ViewIcons, Some("Ctrl+1"), false, false),
                    item(CMD_VIEW_LIST, s.as_list, GlassMenuIcon::ViewList, Some("Ctrl+2"), false, false),
                    item(CMD_VIEW_COLUMNS, s.as_columns, GlassMenuIcon::ViewColumns, Some("Ctrl+3"), false, false),
                    GlassMenuEntry::Separator,
                    item(CMD_VIEW_HIDDEN, s.show_hidden_files, GlassMenuIcon::Reveal, Some("Ctrl+H"), false, false),
                    item(CMD_VIEW_REFRESH, s.refresh, GlassMenuIcon::Refresh, Some("F5"), false, false),
                ]
            } else {
                vec![
                    item(CMD_VIEW_ZOOM_IN, s.zoom_in, GlassMenuIcon::NewTab, Some("Ctrl++"), false, false),
                    item(CMD_VIEW_ZOOM_OUT, s.zoom_out, GlassMenuIcon::Minimize, Some("Ctrl+-"), false, false),
                    item(CMD_VIEW_ACTUAL, s.actual_size, GlassMenuIcon::Center, Some("Ctrl+0"), false, false),
                    GlassMenuEntry::Separator,
                    item(CMD_VIEW_REFRESH, s.refresh, GlassMenuIcon::Refresh, Some("F5"), false, false),
                    item(CMD_VIEW_FULLSCREEN, s.toggle_fullscreen, GlassMenuIcon::Maximize, Some("F11"), false, false),
                ]
            }
        }
        TopBarMenuKind::Go => vec![
            item(CMD_GO_RECENTS, s.go_recents, GlassMenuIcon::File, None, false, false),
            item(CMD_GO_HOME, s.go_home, GlassMenuIcon::Home, None, false, false),
            item(CMD_GO_DESKTOP, s.go_desktop, GlassMenuIcon::Desktop, None, false, false),
            item(CMD_GO_DOCUMENTS, s.go_documents, GlassMenuIcon::Folder, None, false, false),
            item(CMD_GO_DOWNLOADS, s.go_downloads, GlassMenuIcon::Downloads, None, false, false),
            item(CMD_GO_PICTURES, s.go_pictures, GlassMenuIcon::Folder, None, false, false),
            item(CMD_GO_MUSIC, s.go_music, GlassMenuIcon::Folder, None, false, false),
            GlassMenuEntry::Separator,
            item(CMD_GO_THIS_PC, s.go_this_pc, GlassMenuIcon::Computer, None, false, false),
            item(CMD_GO_TERMINAL, s.go_terminal, GlassMenuIcon::Terminal, None, false, false),
        ],
        TopBarMenuKind::Window => {
            let mut entries = vec![
                item(CMD_WIN_MINIMIZE, s.minimize, GlassMenuIcon::Minimize, None, false, false),
                item(CMD_WIN_MAXIMIZE, s.maximize_restore, GlassMenuIcon::Maximize, None, false, false),
                GlassMenuEntry::Separator,
                item(CMD_WIN_TILE_LEFT, s.tile_left, GlassMenuIcon::TileLeft, None, false, false),
                item(CMD_WIN_TILE_RIGHT, s.tile_right, GlassMenuIcon::TileRight, None, false, false),
                item(CMD_WIN_CENTER, s.center_window, GlassMenuIcon::Center, None, false, false),
                GlassMenuEntry::Separator,
                item(CMD_WIN_BRING_ALL, s.bring_all_to_front, GlassMenuIcon::ShowAll, None, false, false),
            ];
            if !ctx.active_app.windows.is_empty() {
                entries.push(GlassMenuEntry::Separator);
                for (idx, w) in ctx.active_app.windows.iter().take(10).enumerate() {
                    let short_title = if w.title.chars().count() > 34 {
                        let t: String = w.title.chars().take(33).collect();
                        format!("{t}…")
                    } else {
                        w.title.clone()
                    };
                    entries.push(item(
                        CMD_WIN_FOCUS_BASE + idx as u32,
                        short_title,
                        GlassMenuIcon::None,
                        None,
                        w.is_focused,
                        false,
                    ));
                }
            }
            entries
        }
        TopBarMenuKind::Help => vec![
            item(CMD_HELP_SEARCH, s.mako_search, GlassMenuIcon::Search, Some("Alt+Space"), false, false),
            item(CMD_HELP_SHORTCUTS, s.mako_shortcuts, GlassMenuIcon::Help, None, false, false),
            GlassMenuEntry::Separator,
            item(CMD_HELP_APP, s.app_help, GlassMenuIcon::Help, Some("F1"), false, false),
            item(CMD_HELP_ABOUT, s.about_mako, GlassMenuIcon::Info, None, false, false),
        ],
    }
}

fn user_folder(sub: Option<&str>) -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\"));
    match sub {
        Some(s) => base.join(s),
        None => base,
    }
}

fn send_finder_ipc_or_launch(msg: DockMessage, theme: &DockTheme) -> TopBarEffect {
    let pipe = default_pipe_name();
    if send_dock_message(&pipe, &msg).is_ok() {
        return TopBarEffect::None;
    }
    match msg {
        DockMessage::OpenAt { path } => TopBarEffect::OpenFinderAt(path),
        DockMessage::OpenThisPc | DockMessage::OpenRecents | DockMessage::FocusWindow => {
            let _ = theme;
            TopBarEffect::OpenFinderAt(user_folder(None))
        }
        _ => TopBarEffect::None,
    }
}

fn execute_left_command(cmd: u32, ctx: &TopBarSessionContext<'_>) -> TopBarEffect {
    let s = ui_strings(ctx.lang);
    let mon_rect = ctx.monitor.metrics.screen_rect;
    let dpi = ctx.monitor.metrics.dpi_scale;
    let target_hwnd = ctx.active_app.hwnd;
    let is_finder = ctx.active_app.is_finder_or_desktop;

    match cmd {
        // --- Mako Shark Menu ---
        CMD_MAKO_ABOUT | CMD_HELP_ABOUT => {
            let info = query_system_info(mon_rect, dpi, ctx.gpu_active);
            show_about_mako_dialog(mon_rect, ctx.theme, dpi, info, ctx.lang, ctx.backdrop);
            TopBarEffect::None
        }
        CMD_MAKO_PREFS => {
            let initial = PreferencesDraft {
                theme_mode: ctx.theme.mode,
                menu_bar: ctx.menu_bar_cfg.clone(),
                replace_taskbar: ctx.replace_taskbar,
                autostart: ctx.autostart,
            };
            let next = show_preferences_dialog(
                mon_rect,
                ctx.theme,
                dpi,
                initial.clone(),
                ctx.lang,
                ctx.backdrop,
            );
            if next != initial {
                TopBarEffect::ApplyPreferences(next)
            } else {
                TopBarEffect::None
            }
        }
        CMD_MAKO_THEME_LIGHT => TopBarEffect::SetTheme(DockThemeMode::Light),
        CMD_MAKO_THEME_DARK => TopBarEffect::SetTheme(DockThemeMode::Dark),
        CMD_MAKO_THEME_DYN_LIGHT => TopBarEffect::SetTheme(DockThemeMode::DynamicLight),
        CMD_MAKO_THEME_DYN_DARK => TopBarEffect::SetTheme(DockThemeMode::DynamicDark),
        CMD_MAKO_FORCE_QUIT => {
            let mut by_app: HashMap<String, ForceQuitAppEntry> = HashMap::new();
            for w in ctx.all_windows {
                if !should_show_in_dock(w, ctx.shell_pid) || w.pid == 0 {
                    continue;
                }
                let id = if !w.app_id.trim().is_empty() {
                    w.app_id.to_ascii_lowercase()
                } else {
                    normalize_app_id(&w.exe_path, &w.title)
                };
                let entry = by_app.entry(id.clone()).or_insert_with(|| ForceQuitAppEntry {
                    app_id: id,
                    name: display_name_from_exe(&w.exe_path, &w.title),
                    pid: w.pid,
                    window_count: 0,
                });
                entry.window_count += 1;
            }
            let mut apps: Vec<ForceQuitAppEntry> = by_app.into_values().collect();
            apps.sort_by_key(|a| a.name.to_lowercase());
            show_force_quit_dialog(mon_rect, ctx.theme, dpi, apps, ctx.lang, ctx.backdrop);
            TopBarEffect::None
        }
        CMD_MAKO_SLEEP => {
            if show_confirm_dialog(
                mon_rect,
                ctx.theme,
                dpi,
                s.confirm_sleep_title,
                s.confirm_sleep_body,
                s.sleep,
                s.cancel_btn,
                false,
                ctx.backdrop,
            ) {
                sleep_system();
            }
            TopBarEffect::None
        }
        CMD_MAKO_RESTART => {
            if show_confirm_dialog(
                mon_rect,
                ctx.theme,
                dpi,
                s.confirm_restart_title,
                s.confirm_restart_body,
                s.confirm_btn,
                s.cancel_btn,
                true,
                ctx.backdrop,
            ) {
                restart_system();
            }
            TopBarEffect::None
        }
        CMD_MAKO_SHUTDOWN => {
            if show_confirm_dialog(
                mon_rect,
                ctx.theme,
                dpi,
                s.confirm_shutdown_title,
                s.confirm_shutdown_body,
                s.confirm_btn,
                s.cancel_btn,
                true,
                ctx.backdrop,
            ) {
                shutdown_system();
            }
            TopBarEffect::None
        }
        CMD_MAKO_LOCK => {
            lock_workstation();
            TopBarEffect::None
        }
        CMD_MAKO_QUIT_SHELL => TopBarEffect::QuitMako,

        // --- App Lifecycle Menu ---
        CMD_APP_ABOUT => {
            if is_finder {
                let info = query_system_info(mon_rect, dpi, ctx.gpu_active);
                show_about_mako_dialog(mon_rect, ctx.theme, dpi, info, ctx.lang, ctx.backdrop);
            } else {
                let lines = vec![
                    ("ID".to_string(), ctx.active_app.app_id.clone()),
                    ("PID".to_string(), ctx.active_app.pid.to_string()),
                    (
                        s.menu_window.to_string(),
                        ctx.active_app.windows.len().max(1).to_string(),
                    ),
                ];
                show_info_card_dialog(
                    mon_rect,
                    ctx.theme,
                    dpi,
                    format!("{} {}", s.about_prefix, ctx.active_app.display_name),
                    lines,
                    ctx.lang,
                    ctx.backdrop,
                );
            }
            TopBarEffect::None
        }
        CMD_APP_HIDE => {
            let ids: Vec<WindowId> = ctx.active_app.windows.iter().map(|w| w.id).collect();
            hide_app_windows(&ids);
            TopBarEffect::None
        }
        CMD_APP_HIDE_OTHERS => {
            hide_other_apps(ctx.all_windows, &ctx.active_app.app_id, ctx.shell_pid);
            TopBarEffect::None
        }
        CMD_APP_SHOW_ALL => {
            show_all_windows(ctx.all_windows, ctx.shell_pid);
            TopBarEffect::None
        }
        CMD_APP_QUIT => {
            let ids: Vec<WindowId> = ctx.active_app.windows.iter().map(|w| w.id).collect();
            if ids.is_empty() {
                if let Some(h) = target_hwnd {
                    quit_app_windows(&[h]);
                }
            } else {
                quit_app_windows(&ids);
            }
            TopBarEffect::None
        }

        // --- File Menu ---
        CMD_FILE_NEW_WINDOW => {
            if is_finder {
                TopBarEffect::OpenFinderAt(user_folder(None))
            } else {
                send_shortcut_to_window(target_hwnd, VK_N.0, true, false, false);
                TopBarEffect::None
            }
        }
        CMD_FILE_NEW_FOLDER => {
            if is_finder {
                send_finder_ipc_or_launch(DockMessage::NewFolder, ctx.theme)
            } else {
                send_shortcut_to_window(target_hwnd, VK_N.0, true, true, false);
                TopBarEffect::None
            }
        }
        CMD_FILE_OPEN => {
            send_shortcut_to_window(target_hwnd, VK_O.0, true, false, false);
            TopBarEffect::None
        }
        CMD_FILE_SAVE => {
            send_shortcut_to_window(target_hwnd, VK_S.0, true, false, false);
            TopBarEffect::None
        }
        CMD_FILE_PRINT => {
            send_shortcut_to_window(target_hwnd, VK_P.0, true, false, false);
            TopBarEffect::None
        }
        CMD_FILE_CLOSE => {
            if is_finder {
                if let Some(h) = target_hwnd {
                    quit_app_windows(&[h]);
                }
            } else {
                send_shortcut_to_window(target_hwnd, VK_W.0, true, false, false);
            }
            TopBarEffect::None
        }

        // --- Edit Menu ---
        CMD_EDIT_UNDO => {
            send_shortcut_to_window(target_hwnd, VK_Z.0, true, false, false);
            TopBarEffect::None
        }
        CMD_EDIT_REDO => {
            send_shortcut_to_window(target_hwnd, VK_Y.0, true, false, false);
            TopBarEffect::None
        }
        CMD_EDIT_CUT => {
            send_shortcut_to_window(target_hwnd, VK_X.0, true, false, false);
            TopBarEffect::None
        }
        CMD_EDIT_COPY => {
            send_shortcut_to_window(target_hwnd, VK_C.0, true, false, false);
            TopBarEffect::None
        }
        CMD_EDIT_PASTE => {
            send_shortcut_to_window(target_hwnd, VK_V.0, true, false, false);
            TopBarEffect::None
        }
        CMD_EDIT_SELECT_ALL => {
            send_shortcut_to_window(target_hwnd, VK_A.0, true, false, false);
            TopBarEffect::None
        }
        CMD_EDIT_FIND => {
            send_shortcut_to_window(target_hwnd, VK_F.0, true, false, false);
            TopBarEffect::None
        }

        // --- View Menu ---
        CMD_VIEW_ICONS => send_finder_ipc_or_launch(
            DockMessage::SetViewMode {
                mode: "icons".to_string(),
            },
            ctx.theme,
        ),
        CMD_VIEW_LIST => send_finder_ipc_or_launch(
            DockMessage::SetViewMode {
                mode: "list".to_string(),
            },
            ctx.theme,
        ),
        CMD_VIEW_COLUMNS => send_finder_ipc_or_launch(
            DockMessage::SetViewMode {
                mode: "columns".to_string(),
            },
            ctx.theme,
        ),
        CMD_VIEW_HIDDEN => send_finder_ipc_or_launch(DockMessage::ToggleHiddenFiles, ctx.theme),
        CMD_VIEW_REFRESH => {
            if is_finder {
                send_finder_ipc_or_launch(DockMessage::Refresh, ctx.theme)
            } else {
                send_shortcut_to_window(target_hwnd, VK_F5.0, false, false, false);
                TopBarEffect::None
            }
        }
        CMD_VIEW_ZOOM_IN => {
            send_shortcut_to_window(target_hwnd, VK_OEM_PLUS.0, true, false, false);
            TopBarEffect::None
        }
        CMD_VIEW_ZOOM_OUT => {
            send_shortcut_to_window(target_hwnd, VK_OEM_MINUS.0, true, false, false);
            TopBarEffect::None
        }
        CMD_VIEW_ACTUAL => {
            send_shortcut_to_window(target_hwnd, VK_0.0, true, false, false);
            TopBarEffect::None
        }
        CMD_VIEW_FULLSCREEN => {
            send_shortcut_to_window(target_hwnd, VK_F11.0, false, false, false);
            TopBarEffect::None
        }

        // --- Go Menu ---
        CMD_GO_RECENTS => send_finder_ipc_or_launch(DockMessage::OpenRecents, ctx.theme),
        CMD_GO_HOME => TopBarEffect::OpenFinderAt(user_folder(None)),
        CMD_GO_DESKTOP => TopBarEffect::OpenFinderAt(user_folder(Some("Desktop"))),
        CMD_GO_DOCUMENTS => TopBarEffect::OpenFinderAt(user_folder(Some("Documents"))),
        CMD_GO_DOWNLOADS => TopBarEffect::OpenFinderAt(user_folder(Some("Downloads"))),
        CMD_GO_PICTURES => TopBarEffect::OpenFinderAt(user_folder(Some("Pictures"))),
        CMD_GO_MUSIC => TopBarEffect::OpenFinderAt(user_folder(Some("Music"))),
        CMD_GO_THIS_PC => send_finder_ipc_or_launch(DockMessage::OpenThisPc, ctx.theme),
        CMD_GO_TERMINAL => {
            open_shell_target("wt.exe");
            TopBarEffect::None
        }

        // --- Window Menu ---
        CMD_WIN_MINIMIZE => {
            if let Some(h) = target_hwnd {
                minimize_window_id(h);
            }
            TopBarEffect::None
        }
        CMD_WIN_MAXIMIZE => {
            if let Some(h) = target_hwnd {
                toggle_maximize_window_id(h);
            }
            TopBarEffect::None
        }
        CMD_WIN_TILE_LEFT => {
            if let Some(h) = target_hwnd {
                snap_window_id(h, WindowSnapMode::LeftHalf);
            }
            TopBarEffect::None
        }
        CMD_WIN_TILE_RIGHT => {
            if let Some(h) = target_hwnd {
                snap_window_id(h, WindowSnapMode::RightHalf);
            }
            TopBarEffect::None
        }
        CMD_WIN_CENTER => {
            if let Some(h) = target_hwnd {
                snap_window_id(h, WindowSnapMode::Center);
            }
            TopBarEffect::None
        }
        CMD_WIN_BRING_ALL => {
            let ids: Vec<WindowId> = ctx.active_app.windows.iter().map(|w| w.id).collect();
            bring_app_windows_to_front(&ids);
            TopBarEffect::None
        }
        id if id >= CMD_WIN_FOCUS_BASE => {
            let idx = (id - CMD_WIN_FOCUS_BASE) as usize;
            if let Some(win) = ctx.active_app.windows.get(idx) {
                focus_window_id(win.id);
            }
            TopBarEffect::None
        }

        // --- Help Menu ---
        CMD_HELP_SEARCH => run_spotlight_dialog(
            ctx.monitor,
            ctx.theme,
            ctx.lang,
            ctx.spotlight_catalog.to_vec(),
            ctx.backdrop,
        ),
        CMD_HELP_APP => {
            send_shortcut_to_window(target_hwnd, VK_F1.0, false, false, false);
            TopBarEffect::None
        }
        CMD_HELP_SHORTCUTS => {
            let lines = vec![
                (s.mako_search.to_string(), "Alt + Space".to_string()),
                (s.quit_mako_restore.to_string(), "Ctrl + Alt + Shift + F11".to_string()),
                (s.close_window.to_string(), "Alt + F4 / Ctrl + W".to_string()),
                (s.new_finder_window.to_string(), "Ctrl + N".to_string()),
                (s.lock_screen.to_string(), "Win + L".to_string()),
            ];
            show_info_card_dialog(
                mon_rect,
                ctx.theme,
                dpi,
                s.shortcuts_title.to_string(),
                lines,
                ctx.lang,
                ctx.backdrop,
            );
            TopBarEffect::None
        }
        _ => {
            let _ = (VK_F4, IpcThemeMode::Dark);
            TopBarEffect::None
        }
    }
}

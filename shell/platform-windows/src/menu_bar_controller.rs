//! Menu builder, action dispatcher, and seamless horizontal menu-scrubbing controller
//! for the Mako top menu bar.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use shell_core::{
    ActiveAppInfo, BatteryStatus, ControlCenterState, DockTheme, DockThemeMode, InterfaceTheme,
    Language, LauncherPreferences, MAX_PINNED_TRAY_BAR_ICONS, MediaPlaybackState, MenuBarConfig,
    NetworkStatus, PinnedApp, SettingsPage, SpotlightAction, SpotlightItem, TopBarItemId, TopBarMenuKind,
    TopBarSystemItem, TrayIconEntry, WindowId, WindowInfo, display_name_from_exe, normalize_app_id,
    should_show_in_dock, ui_strings,
};
use shell_core::i18n::settings_strings;
use shell_ipc::{ActivityMessage, CalendarMessage, DockMessage, MediaMessage};
use shell_core::app_menus::{
    AppCommand, AppMenuRow, AppMenus, BarMenu, KeyCombo, MAX_OWN_MENUS, bar_menus, own_named,
};
use shell_core::i18n::{UiStrings, app_menu_strings, finder_strings_in};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetShellWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
    IsWindowVisible, PostMessageW, SetForegroundWindow,
};

use crate::app_menus;
use crate::dcomp::DCompContext;
use crate::dock_capture::CaptureSource;
use crate::dpi::MonitorEntry;
use crate::ecosystem::{CalendarCommand, spawn_calendar_command};
use crate::clipboard::{ClipAim, Clips, put_back, reveal};
use crate::emoji::{EmojiAim, keys_let_go, paste_into, type_into};
use crate::glass_menu::{
    GlassBackdropContext, GlassMenuOutcome, show_glass_menu, show_glass_menu_with_scrub,
};
use crate::glass_panels::{
    ClipAsk, ForceQuitAppEntry, LauncherOpening, PanelOutcome, PowerAction, WelcomeOutcome, show_about_mako_dialog, show_allow_tools_dialog, show_battery_panel,
    show_clipboard_panel, show_clock_calendar_panel, show_confirm_dialog, show_control_center_panel, show_emoji_picker,
    show_force_quit_dialog, show_info_card_dialog, show_launcher_panel, show_live_agenda_timer_panel,
    show_network_panel, show_now_playing_panel, show_spotlight_search, show_tray_panel,
    show_welcome_dialog,
};
use crate::menu_bar_window::BarScrubTarget;
use crate::system_shortcuts::{clipboard_key_on, emoji_key_on};
use crate::system_tray::{TrayAction, invoke_tray_icon, query_tray_icons};
use crate::system_status::{
    CatalogUpdates,
    MediaCommand, WindowSnapMode, bring_app_windows_to_front, copy_text_to_clipboard, focus_window_id, hide_app_windows,
    hide_other_apps, lock_workstation, minimize_window_id, open_shell_target,
    query_battery_status_fast, query_dnd_enabled, query_system_info, quit_app_windows,
    restart_system, send_media_command, set_dnd_enabled,
    show_all_windows, shutdown_system, sleep_system, snap_window_id, toggle_maximize_window_id,
};
use crate::tracker::{
    Front, app_to_return_to, grant_foreground_for_click, spawn_open_activity, spawn_open_calendar,
    spawn_open_media, spawn_open_settings_page, spawn_tell_finder,
};

/// Message posted by an out-of-borrow `TopBarModalJob` to update the active highlight pill
/// on a monitor's top menu bar during seamless horizontal menu scrubbing.
pub const WM_APP_MENUBAR_SET_ACTIVE: u32 = 0x8000 + 43;

/// Message posted by an out-of-borrow `TopBarModalJob` when Control Center's Appearance switch
/// picks a theme (`WPARAM`: `encode_theme_mode`), applied at once while the panel stays open.
pub const WM_APP_MENUBAR_SET_THEME: u32 = 0x8000 + 46;

/// Message posted by an out-of-borrow `TopBarModalJob` when the System Tray popover or a pinned
/// tray icon menu updates `pinned_tray_items` / live tray entries while the session is active.
pub const WM_APP_MENUBAR_TRAY_SYNC: u32 = 0x8000 + 48;

/// Shared mailbox used to stream live System Tray pin changes and snapshots back to `DockApp`.
pub type TraySyncSlot = Arc<Mutex<Option<(Vec<String>, Vec<TrayIconEntry>)>>>;

const THEME_MODES: [DockThemeMode; 4] = [
    DockThemeMode::Light,
    DockThemeMode::Dark,
    DockThemeMode::DynamicLight,
    DockThemeMode::DynamicDark,
];

pub fn encode_theme_mode(mode: DockThemeMode) -> usize {
    THEME_MODES.iter().position(|&m| m == mode).unwrap_or(0)
}

pub fn decode_theme_mode(raw: usize) -> Option<DockThemeMode> {
    THEME_MODES.get(raw).copied()
}

/// Where the app's own menus start, in the numbers a bar's item is sent as.
const OWN_MENU_BASE: isize = 20;
const MORE_MENUS: isize = OWN_MENU_BASE + MAX_OWN_MENUS as isize;

pub fn encode_top_bar_item(item: Option<TopBarItemId>) -> isize {
    match item {
        None => 0,
        Some(TopBarItemId::Left(kind)) => {
            match kind {
                TopBarMenuKind::Own(at) => OWN_MENU_BASE + isize::from(at),
                TopBarMenuKind::More => MORE_MENUS,
                fixed => {
                    let at = TopBarMenuKind::FIXED.iter().position(|&kind| kind == fixed);
                    1 + at.unwrap_or(0) as isize
                }
            }
        }
        Some(TopBarItemId::Right(sys)) => {
            let idx = TopBarSystemItem::ALL
                .iter()
                .position(|&k| k == sys)
                .unwrap_or(0) as isize;
            100 + idx
        }
        Some(TopBarItemId::TrayPin(idx)) => 200 + isize::from(idx),
    }
}

pub fn decode_top_bar_item(raw: isize) -> Option<TopBarItemId> {
    if raw <= 0 {
        None
    } else if raw == MORE_MENUS {
        Some(TopBarItemId::Left(TopBarMenuKind::More))
    } else if (OWN_MENU_BASE..MORE_MENUS).contains(&raw) {
        Some(TopBarItemId::Left(TopBarMenuKind::Own((raw - OWN_MENU_BASE) as u8)))
    } else if raw < 100 {
        TopBarMenuKind::FIXED
            .get((raw - 1) as usize)
            .copied()
            .map(TopBarItemId::Left)
    } else if raw < 200 {
        TopBarSystemItem::ALL
            .get((raw - 100) as usize)
            .copied()
            .map(TopBarItemId::Right)
    } else {
        let idx = (raw - 200) as usize;
        (idx < MAX_PINNED_TRAY_BAR_ICONS).then_some(TopBarItemId::TrayPin(idx as u8))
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
const CMD_MAKO_ACTIVITY_MONITOR: u32 = 112;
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
const CMD_FILE_CLOSE: u32 = 305;

const CMD_EDIT_EMOJI: u32 = 407;
const CMD_EDIT_CLIPBOARD: u32 = 408;

const CMD_VIEW_ICONS: u32 = 500;
const CMD_VIEW_LIST: u32 = 501;
const CMD_VIEW_COLUMNS: u32 = 502;
const CMD_VIEW_HIDDEN: u32 = 503;
const CMD_VIEW_REFRESH: u32 = 504;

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

const CMD_HELP_SEARCH: u32 = 801;
const CMD_HELP_SHORTCUTS: u32 = 802;
const CMD_HELP_ABOUT: u32 = 803;
const CMD_HELP_WELCOME: u32 = 804;

const CMD_TRAY_PIN_OPEN: u32 = 900;
const CMD_TRAY_PIN_NATIVE_MENU: u32 = 901;
const CMD_TRAY_PIN_UNPIN: u32 = 902;
const CMD_TRAY_PIN_OPEN_PANEL: u32 = 903;

/// Where the rows start that the app itself carries out, in the order of [`LeftMenu::commands`].
const CMD_APP_ROWS: u32 = 10_000;

/// Effect returned to `DockApp` after a top menu bar interaction completes.
#[derive(Debug, Clone, PartialEq)]
pub enum TopBarEffect {
    None,
    /// An external or companion Mako window was opened/activated: do not restore previous focus.
    ActivatedExternal,
    SetTheme(DockThemeMode),
    SetInterfaceTheme(InterfaceTheme),
    /// Open Mako's Settings app, which owns every preference (the menu bar's included).
    OpenSettings,
    /// Open Mako's Settings app directly on a specific sidebar page.
    OpenSettingsPage(SettingsPage),
    OpenFinderAt(PathBuf),
    /// Have an open Finder show one of its own places, or else open the user's folder.
    ShowInFinder(Box<DockMessage>),
    LaunchTarget(String),
    /// A window picked by itself: it comes forward as from the Dock.
    FocusWindow(WindowId),
    EmptyTrash,
    ClearClipboardHistory,
    /// First-run Welcome dialog finished (optionally opening Mako Settings).
    WelcomeCompleted { open_settings: bool },
    /// What the user said to tools controlling a Mako that is an administrator.
    ToolsAllowed(bool),
    QuitMako,
    /// Open Mission Control (Spotlight's or the launcher's action).
    MissionControl,
    /// Open the emojis, over the app that was in front.
    Emojis,
    /// Open the clipboard history, over the app that was in front.
    Clipboard,
}

/// Which asynchronous background refreshes should be kicked off when a top-bar item is clicked.
///
/// Clicking unrelated menus (File, Edit, Clock, Battery, etc.) must NOT trigger WLAN scans,
/// `powercfg.exe`, Bluetooth/DDC-CI probes, or Start Menu indexing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TopBarRefreshScope {
    pub network_scan: bool,
    pub control_center: bool,
    pub spotlight: bool,
}

pub const fn refresh_scope_for_item(item: TopBarItemId) -> TopBarRefreshScope {
    match item {
        TopBarItemId::Right(TopBarSystemItem::Network) => TopBarRefreshScope {
            network_scan: true,
            control_center: false,
            spotlight: false,
        },
        TopBarItemId::Right(TopBarSystemItem::ControlCenter) => TopBarRefreshScope {
            network_scan: false,
            control_center: true,
            spotlight: false,
        },
        TopBarItemId::Right(TopBarSystemItem::Search) => TopBarRefreshScope {
            network_scan: false,
            control_center: false,
            spotlight: true,
        },
        TopBarItemId::Left(_)
        | TopBarItemId::TrayPin(_)
        | TopBarItemId::Right(
            TopBarSystemItem::Battery
            | TopBarSystemItem::Clock
            | TopBarSystemItem::Tray
            | TopBarSystemItem::NowPlaying
            | TopBarSystemItem::Live,
        ) => TopBarRefreshScope {
            network_scan: false,
            control_center: false,
            spotlight: false,
        },
    }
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
    pub battery: BatteryStatus,
    pub network: &'a NetworkStatus,
    pub control_center: Option<&'a ControlCenterState>,
    pub now_playing_media: &'a MediaPlaybackState,
    pub spotlight_catalog: &'a Arc<[SpotlightItem]>,
    pub pinned_tray_keys: &'a [String],
    pub pinned_tray_items: &'a [TrayIconEntry],
    pub secondary_click: bool,
    pub scrub_targets: &'a [BarScrubTarget],
    pub backdrop: GlassBackdropContext<'a>,
}

/// Owned payload for `TopBarModalJob::BarItem` (boxed to keep `TopBarModalJob` compact).
pub struct BarItemJob {
    pub monitor_idx: usize,
    pub initial_item: TopBarItemId,
    pub secondary_click: bool,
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
    pub battery: BatteryStatus,
    pub network: NetworkStatus,
    pub control_center: Option<ControlCenterState>,
    pub now_playing_media: MediaPlaybackState,
    pub spotlight_catalog: Arc<[SpotlightItem]>,
    pub pinned_tray_keys: Vec<String>,
    pub pinned_tray_items: Vec<TrayIconEntry>,
    pub tray_sync_slot: TraySyncSlot,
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
        /// Boxed, like `BarItem`'s payload, so the job stays small to move.
        theme: Box<DockTheme>,
        lang: Language,
        use_24h: bool,
        quick_actions: bool,
        spotlight_catalog: Arc<[SpotlightItem]>,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
    /// What was copied, by the text cursor of the app in front.
    Clipboard {
        aim: ClipAim,
        monitor: MonitorEntry,
        theme: Box<DockTheme>,
        lang: Language,
        use_24h: bool,
        clips: Clips,
        animated: bool,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
    /// The emojis, under the pointer, for the app in front.
    Emojis {
        aim: EmojiAim,
        monitor: MonitorEntry,
        theme: Box<DockTheme>,
        lang: Language,
        /// Google's 3D ones are wanted, once downloaded.
        wants_pack: bool,
        animated: bool,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
    /// The launcher, out of the Dock of `monitor`.
    Launcher {
        monitor: MonitorEntry,
        theme: Box<DockTheme>,
        lang: Language,
        use_24h: bool,
        quick_actions: bool,
        preferences: LauncherPreferences,
        keeps_clips: bool,
        catalog: Arc<[SpotlightItem]>,
        updates: CatalogUpdates,
        control_center: Box<ControlCenterState>,
        /// Mako's animations are on.
        animated: bool,
        /// The Dock's window, told of an appearance picked in it.
        notify_hwnd_raw: isize,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
    Welcome {
        monitor: MonitorEntry,
        theme: Box<DockTheme>,
        lang: Language,
        spotlight_hotkey: String,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
    /// Whether tools may control this Mako (`control::consent`).
    AllowTools {
        monitor: MonitorEntry,
        theme: Box<DockTheme>,
        lang: Language,
        dcomp_ctx: Option<Rc<DCompContext>>,
        capture_source: Option<CaptureSource>,
    },
}

impl TopBarModalJob {
    /// Whether the Dock stays, or comes, for as long as it is open.
    pub(crate) const fn comes_out_of_the_dock(&self) -> bool {
        matches!(self, Self::Launcher { .. })
    }

    pub fn run(self) -> TopBarEffect {
        match self {
            Self::BarItem(job) => {
                let BarItemJob {
                    monitor_idx,
                    initial_item,
                    secondary_click,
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
                    battery,
                    network,
                    control_center,
                    now_playing_media,
                    spotlight_catalog,
                    pinned_tray_keys,
                    pinned_tray_items,
                    tray_sync_slot,
                    scrub_targets,
                    dcomp_ctx,
                    capture_source,
                } = *job;
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    // The top bar's popups fade in, in the Dock's glass, without its droplet.
                    liquid_droplet: false,
                    dock_material: true,
                    hands_back_foreground: true,
                    instant_open: false,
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
                    battery,
                    network: &network,
                    control_center: control_center.as_ref(),
                    now_playing_media: &now_playing_media,
                    spotlight_catalog: &spotlight_catalog,
                    pinned_tray_keys: &pinned_tray_keys,
                    pinned_tray_items: &pinned_tray_items,
                    secondary_click,
                    scrub_targets: &scrub_targets,
                    backdrop,
                };
                let notify = |msg: u32, wparam: usize, lparam: isize| {
                    if notify_hwnd_raw != 0 {
                        let hwnd = HWND(notify_hwnd_raw as *mut c_void);
                        // SAFETY: Thread-safe message to our own Dock HWND.
                        let _ = unsafe {
                            PostMessageW(Some(hwnd), msg, WPARAM(wparam), LPARAM(lparam))
                        };
                    }
                };
                run_top_bar_item_session(
                    initial_item,
                    &ctx,
                    // The active pill follows scrubbing along the bar.
                    |active_opt| {
                        let encoded = encode_top_bar_item(active_opt);
                        notify(WM_APP_MENUBAR_SET_ACTIVE, monitor_idx, encoded);
                    },
                    |mode| notify(WM_APP_MENUBAR_SET_THEME, encode_theme_mode(mode), 0),
                    |pins, items| {
                        if let Ok(mut guard) = tray_sync_slot.lock() {
                            *guard = Some((pins.to_vec(), items.to_vec()));
                        }
                        notify(WM_APP_MENUBAR_TRAY_SYNC, 0, 0);
                    },
                )
            }
            Self::Clipboard { aim, monitor, theme, lang, use_24h, clips, animated, dcomp_ctx, capture_source } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                    dock_material: true,
                    hands_back_foreground: true,
                    instant_open: !animated,
                };
                run_clipboard_panel(aim, monitor, &theme, (lang, use_24h), &clips, backdrop);
                TopBarEffect::None
            }
            Self::Emojis { aim, monitor, theme, lang, wants_pack, animated, dcomp_ctx, capture_source } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                    dock_material: true,
                    hands_back_foreground: true,
                    instant_open: !animated,
                };
                run_emoji_picker(aim, monitor, &theme, lang, wants_pack, backdrop);
                TopBarEffect::None
            }
            Self::Spotlight {
                monitor,
                theme,
                lang,
                use_24h,
                quick_actions,
                spotlight_catalog,
                dcomp_ctx,
                capture_source,
            } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    // The top bar's popups fade in, in the Dock's glass, without its droplet.
                    liquid_droplet: false,
                    dock_material: true,
                    hands_back_foreground: true,
                    instant_open: false,
                };
                run_spotlight_dialog(
                    monitor,
                    &theme,
                    lang,
                    use_24h,
                    quick_actions,
                    spotlight_catalog,
                    backdrop,
                )
            }
            Self::Launcher {
                monitor,
                theme,
                lang,
                use_24h,
                quick_actions,
                preferences,
                keeps_clips,
                catalog,
                updates,
                control_center,
                animated,
                notify_hwnd_raw,
                dcomp_ctx,
                capture_source,
            } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                    dock_material: true,
                    hands_back_foreground: true,
                    instant_open: false,
                };
                let opening = LauncherOpening {
                    monitor_rect: monitor.metrics.screen_rect,
                    hmon_raw: monitor.hmon_raw,
                    dpi_scale: monitor.metrics.dpi_scale,
                    lang,
                    use_24h,
                    quick_actions,
                    preferences,
                    keeps_clips,
                    catalog,
                    updates,
                    control_center: *control_center,
                    animated,
                };
                run_launcher(&opening, &theme, backdrop, &|mode| {
                    if notify_hwnd_raw == 0 {
                        return;
                    }
                    let hwnd = HWND(notify_hwnd_raw as *mut c_void);
                    let mode = WPARAM(encode_theme_mode(mode));
                    // SAFETY: Thread-safe message to our own Dock HWND.
                    let _ = unsafe {
                        PostMessageW(Some(hwnd), WM_APP_MENUBAR_SET_THEME, mode, LPARAM(0))
                    };
                })
            }
            Self::Welcome {
                monitor,
                theme,
                lang,
                spotlight_hotkey,
                dcomp_ctx,
                capture_source,
            } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                    dock_material: true,
                    hands_back_foreground: true,
                    instant_open: false,
                };
                let outcome = show_welcome_dialog(
                    monitor.metrics.screen_rect,
                    &theme,
                    monitor.metrics.dpi_scale,
                    lang,
                    spotlight_hotkey,
                    backdrop,
                );
                TopBarEffect::WelcomeCompleted {
                    open_settings: outcome == WelcomeOutcome::OpenSettings,
                }
            }
            Self::AllowTools {
                monitor,
                theme,
                lang,
                dcomp_ctx,
                capture_source,
            } => {
                let backdrop = GlassBackdropContext {
                    dcomp_ctx: dcomp_ctx.as_deref(),
                    capture_source: capture_source.as_ref(),
                    host_backdrop: None,
                    liquid_droplet: false,
                    dock_material: true,
                    hands_back_foreground: true,
                    instant_open: false,
                };
                TopBarEffect::ToolsAllowed(show_allow_tools_dialog(
                    monitor.metrics.screen_rect,
                    &theme,
                    monitor.metrics.dpi_scale,
                    lang,
                    backdrop,
                ))
            }
        }
    }
}

/// Whether `item` opens as the pointer moves onto it while another popup of the bar is open,
/// or as ← and → move along the bar: the menus and the status menus do, as on macOS.
/// Spotlight is a button, not a menu; Control Center and the clock's calendar are panels that
/// open only on a click, and while open they keep the bar's other items from opening under the
/// pointer too.
pub(crate) fn scrubs_to(item: TopBarItemId) -> bool {
    !matches!(
        item,
        TopBarItemId::TrayPin(_)
            | TopBarItemId::Right(
                TopBarSystemItem::Search | TopBarSystemItem::ControlCenter | TopBarSystemItem::Clock
            )
    )
}

/// Runs a complete interactive session starting at `initial_item`, moving at once, with no
/// click, along the bar's menus under the pointer (`scrubs_to`).
///
/// `on_theme` applies a theme picked in Control Center at once (the Dock, the bars, Settings),
/// the panel staying open; `on_tray_sync` applies System Tray pin edits live while the popover
/// stays open.
pub fn run_top_bar_item_session(
    initial_item: TopBarItemId,
    ctx: &TopBarSessionContext<'_>,
    mut on_active_changed: impl FnMut(Option<TopBarItemId>),
    on_theme: impl Fn(DockThemeMode),
    on_tray_sync: impl Fn(&[String], &[TrayIconEntry]),
) -> TopBarEffect {
    let mut current = Some(initial_item);
    let mut effect = TopBarEffect::None;
    let live_pins = RefCell::new(ctx.pinned_tray_keys.to_vec());
    let sync_pins = |pins: &[String], items: &[TrayIconEntry]| {
        *live_pins.borrow_mut() = pins.to_vec();
        on_tray_sync(pins, items);
    };
    // Scrubbing along the bar passes over what opens only on a click.
    let scrub_targets: Vec<BarScrubTarget> = ctx
        .scrub_targets
        .iter()
        .filter(|t| scrubs_to(t.item_id))
        .copied()
        .collect();

    let live_theme = RefCell::new(ctx.theme.clone());
    let set_theme = |mode: DockThemeMode| {
        let next = live_theme.borrow().with_mode(mode);
        *live_theme.borrow_mut() = next;
        on_theme(mode);
    };
    let mut first_popup = true;
    while let Some(item_id) = current.take() {
        let theme = live_theme.borrow().clone();
        let ctx = &TopBarSessionContext {
            theme: &theme,
            ..*ctx
        };
        on_active_changed(Some(item_id));
        // The first popup fades in; scrubbing then swaps popups at once, as macOS swaps menus,
        // so the glass never blinks out and back between two of them.
        let backdrop = GlassBackdropContext {
            instant_open: !first_popup,
            ..ctx.backdrop
        };
        first_popup = false;
        let Some(target) = ctx.scrub_targets.iter().find(|t| t.item_id == item_id) else {
            break;
        };
        let mon_rect = ctx.monitor.metrics.screen_rect;
        let dpi = ctx.monitor.metrics.dpi_scale;

        match item_id {
            TopBarItemId::Left(kind) => {
                let LeftMenu { entries, commands } = LeftMenu::of(kind, ctx);
                let anchor = (target.screen_rect.x, target.screen_rect.bottom());
                let outcome = show_glass_menu_with_scrub(
                    anchor,
                    mon_rect,
                    AnchorPlacement::BelowLeft,
                    ctx.theme,
                    dpi,
                    &entries,
                    backdrop,
                    &scrub_targets,
                    Some(item_id),
                );
                match outcome {
                    GlassMenuOutcome::ScrubTo(next_id) => {
                        current = Some(next_id);
                    }
                    GlassMenuOutcome::NavigateHorizontal(delta) => {
                        current = step_scrub_target(&scrub_targets, item_id, delta);
                    }
                    GlassMenuOutcome::Selected(cmd) => {
                        on_active_changed(None);
                        effect = match commands.get(cmd.wrapping_sub(CMD_APP_ROWS) as usize) {
                            Some(command) => run_in_the_app(command, ctx),
                            None => execute_left_command(cmd, ctx),
                        };
                        break;
                    }
                    GlassMenuOutcome::Dismissed | GlassMenuOutcome::LostFront => break,
                }
            }
            TopBarItemId::TrayPin(idx) => {
                let Some(entry) = ctx.pinned_tray_items.get(usize::from(idx)) else {
                    break;
                };
                if !ctx.secondary_click {
                    on_active_changed(None);
                    let _ = invoke_tray_icon(
                        &entry.uia_name,
                        entry.exe_path.as_deref(),
                        TrayAction::Primary,
                    );
                    break;
                }
                let strings = ui_strings(ctx.lang);
                let open_label = format!("{} {}", strings.tray_open_app, entry.title);
                let entries = vec![
                    item(
                        CMD_TRAY_PIN_OPEN,
                        &open_label,
                        GlassMenuIcon::None,
                        None,
                        false,
                        false,
                    ),
                    item(
                        CMD_TRAY_PIN_NATIVE_MENU,
                        strings.tray_native_menu,
                        GlassMenuIcon::None,
                        None,
                        false,
                        false,
                    ),
                    GlassMenuEntry::Separator,
                    item(
                        CMD_TRAY_PIN_UNPIN,
                        strings.tray_unpin_bar,
                        GlassMenuIcon::Unpin,
                        None,
                        false,
                        false,
                    ),
                    item(
                        CMD_TRAY_PIN_OPEN_PANEL,
                        strings.tray_open_panel,
                        GlassMenuIcon::None,
                        None,
                        false,
                        false,
                    ),
                ];
                let anchor = (target.screen_rect.right(), target.screen_rect.bottom());
                if let Some(cmd) = show_glass_menu(
                    anchor,
                    mon_rect,
                    AnchorPlacement::BelowRight,
                    ctx.theme,
                    dpi,
                    &entries,
                    backdrop,
                ) {
                    match cmd {
                        CMD_TRAY_PIN_OPEN => {
                            on_active_changed(None);
                            let _ = invoke_tray_icon(
                                &entry.uia_name,
                                entry.exe_path.as_deref(),
                                TrayAction::Primary,
                            );
                        }
                        CMD_TRAY_PIN_NATIVE_MENU => {
                            on_active_changed(None);
                            let _ = invoke_tray_icon(
                                &entry.uia_name,
                                entry.exe_path.as_deref(),
                                TrayAction::ContextMenu,
                            );
                        }
                        CMD_TRAY_PIN_UNPIN => {
                            let mut next_pins = live_pins.borrow().clone();
                            next_pins.retain(|k| !k.trim().eq_ignore_ascii_case(&entry.id));
                            let remaining: Vec<TrayIconEntry> = ctx
                                .pinned_tray_items
                                .iter()
                                .filter(|it| !it.id.eq_ignore_ascii_case(&entry.id))
                                .cloned()
                                .collect();
                            sync_pins(&next_pins, &remaining);
                        }
                        CMD_TRAY_PIN_OPEN_PANEL => {
                            current = Some(TopBarItemId::Right(TopBarSystemItem::Tray));
                            continue;
                        }
                        _ => {}
                    }
                }
                break;
            }
            TopBarItemId::Right(sys_item) => {
                let anchor = (target.screen_rect.right(), target.screen_rect.bottom());
                let outcome = match sys_item {
                    TopBarSystemItem::Tray => {
                        let pins = live_pins.borrow().clone();
                        let fresh = query_tray_icons(&pins);
                        // Also keep the menu bar's live pinned icons fresh on open.
                        sync_pins(&pins, &fresh);
                        show_tray_panel(
                            anchor,
                            mon_rect,
                            ctx.theme,
                            dpi,
                            fresh,
                            pins,
                            ctx.lang,
                            backdrop,
                            &scrub_targets,
                            Some(item_id),
                            &sync_pins,
                        )
                    }
                    TopBarSystemItem::NowPlaying => {
                        if ctx.secondary_click {
                            on_active_changed(None);
                            send_media_command(MediaCommand::PlayPause);
                            PanelOutcome::Closed
                        } else {
                            show_now_playing_panel(
                                anchor,
                                mon_rect,
                                ctx.theme,
                                dpi,
                                ctx.now_playing_media.clone(),
                                ctx.lang,
                                backdrop,
                                &scrub_targets,
                                Some(item_id),
                            )
                        }
                    }
                    TopBarSystemItem::Live => show_live_agenda_timer_panel(
                        anchor,
                        mon_rect,
                        ctx.theme,
                        dpi,
                        ctx.lang,
                        ctx.use_24h,
                        backdrop,
                        &scrub_targets,
                        Some(item_id),
                    ),
                    TopBarSystemItem::Battery => {
                        let fresh = query_battery_status_fast(ctx.battery.power_mode);
                        show_battery_panel(
                            anchor,
                            mon_rect,
                            ctx.theme,
                            dpi,
                            fresh,
                            ctx.lang,
                            backdrop,
                            &scrub_targets,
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
                        backdrop,
                        &scrub_targets,
                        Some(item_id),
                    ),
                    TopBarSystemItem::Search => {
                        on_active_changed(None);
                        show_spotlight_search(
                            mon_rect,
                            ctx.theme,
                            dpi,
                            Arc::clone(ctx.spotlight_catalog),
                            ctx.lang,
                            ctx.use_24h,
                            ctx.menu_bar_cfg.spotlight_quick_actions,
                            backdrop,
                        )
                    }
                    TopBarSystemItem::ControlCenter => show_control_center_panel(
                        // Its glass pours out from under the middle of its icon.
                        (
                            target.screen_rect.x + target.screen_rect.width / 2,
                            target.screen_rect.bottom(),
                        ),
                        mon_rect,
                        ctx.monitor.hmon_raw,
                        ctx.theme,
                        dpi,
                        ctx.control_center.cloned().unwrap_or_default(),
                        ctx.lang,
                        backdrop,
                        &scrub_targets,
                        Some(item_id),
                        &set_theme,
                    ),
                    TopBarSystemItem::Clock => show_clock_calendar_panel(
                        anchor,
                        // Its glass pours out from under the middle of the clock.
                        (
                            target.screen_rect.x + target.screen_rect.width / 2,
                            target.screen_rect.bottom(),
                        ),
                        mon_rect,
                        ctx.theme,
                        dpi,
                        ctx.lang,
                        ctx.use_24h,
                        backdrop,
                        &scrub_targets,
                        Some(item_id),
                    ),
                };
                match outcome {
                    PanelOutcome::ScrubTo(next_id) => {
                        current = Some(next_id);
                    }
                    PanelOutcome::NavigateHorizontal(delta) => {
                        current = step_scrub_target(&scrub_targets, item_id, delta);
                    }
                    PanelOutcome::OpenFinderFolder(path) => {
                        effect = TopBarEffect::OpenFinderAt(PathBuf::from(path));
                        break;
                    }
                    PanelOutcome::LaunchApp(target_str) => {
                        effect = TopBarEffect::LaunchTarget(target_str);
                        break;
                    }
                    PanelOutcome::SpotlightAction(action) => {
                        effect = execute_spotlight_action(action, ctx.lang);
                        break;
                    }
                    PanelOutcome::Closed
                    | PanelOutcome::RemoveStack(_)
                    | PanelOutcome::Power(_) => break,
                }
            }
        }
    }

    on_active_changed(None);
    // A launch or a window being opened takes the foreground over from Mako's keeper; anything
    // else hands it back to the app, as macOS menus never took it away.
    if matches!(
        effect,
        TopBarEffect::None
            | TopBarEffect::SetTheme(_)
            | TopBarEffect::SetInterfaceTheme(_)
            | TopBarEffect::Emojis
            | TopBarEffect::Clipboard
    ) {
        let app = ctx
            .active_app
            .hwnd
            .map(|id| HWND(id.0 as usize as *mut c_void));
        hand_foreground_back(app);
    }
    effect
}

/// Gives the foreground back to `app` once a top-bar popup has closed, or to the desktop when
/// that window is gone, hidden or minimised.
///
/// Top-bar popups park the foreground on a hidden Mako window as they close, so it never
/// bounces through other apps while scrubbing. This acts only while Mako still holds it, and not
/// for a click on the Dock, so it never undoes an app the chosen command or that click activated.
fn hand_foreground_back(app: Option<HWND>) {
    // SAFETY: Read-only window queries; `SetForegroundWindow` on a stale HWND just fails.
    unsafe {
        if !Front::now().can_be_handed_back() {
            return;
        }
        let app = app.filter(|&hwnd| {
            IsWindow(Some(hwnd)).as_bool()
                && IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
        });
        if let Some(target) = app.or_else(|| Some(GetShellWindow()).filter(|h| !h.is_invalid())) {
            let _ = SetForegroundWindow(target);
        }
    }
}

/// The process that owns `hwnd`, or 0 when it is gone.
fn window_pid(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    // SAFETY: Read-only query; a stale HWND leaves `pid` at 0.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    pid
}

/// Dispatches a typed [`SpotlightAction`] returned by Spotlight search.
fn execute_spotlight_action(action: SpotlightAction, lang: Language) -> TopBarEffect {
    match action {
        SpotlightAction::CopyText(_) => TopBarEffect::None,
        SpotlightAction::LaunchTarget(target) => TopBarEffect::LaunchTarget(target),
        SpotlightAction::FocusWindow(wid) => TopBarEffect::FocusWindow(wid),
        SpotlightAction::OpenFinderPath(path) => TopBarEffect::OpenFinderAt(PathBuf::from(path)),
        SpotlightAction::StartTimer { duration_ms, label } => {
            spawn_calendar_command(CalendarCommand::StartTimer { duration_ms, label }, lang);
            TopBarEffect::None
        }
        SpotlightAction::PauseTimer { timer_id } => {
            spawn_calendar_command(CalendarCommand::PauseTimer { timer: timer_id }, lang);
            TopBarEffect::None
        }
        SpotlightAction::ResumeTimer { timer_id } => {
            spawn_calendar_command(CalendarCommand::ResumeTimer { timer: timer_id }, lang);
            TopBarEffect::None
        }
        SpotlightAction::AddTimerTime { timer_id, extra_ms } => {
            spawn_calendar_command(
                CalendarCommand::AddTimerTime {
                    timer: timer_id,
                    extra_ms,
                },
                lang,
            );
            TopBarEffect::None
        }
        SpotlightAction::ResetTimer { timer_id } => {
            spawn_calendar_command(CalendarCommand::ResetTimer { timer: timer_id }, lang);
            TopBarEffect::None
        }
        SpotlightAction::RemoveTimer { timer_id } => {
            spawn_calendar_command(CalendarCommand::RemoveTimer { timer: timer_id }, lang);
            TopBarEffect::None
        }
        SpotlightAction::CreateAlarm { time, label } => {
            spawn_calendar_command(CalendarCommand::CreateAlarm { time, label }, lang);
            TopBarEffect::None
        }
        SpotlightAction::CreateEvent {
            title,
            start,
            duration_minutes,
        } => {
            spawn_calendar_command(
                CalendarCommand::CreateEvent {
                    title,
                    start,
                    duration_minutes,
                },
                lang,
            );
            TopBarEffect::None
        }
        SpotlightAction::OpenCalendarSection(section) => {
            spawn_open_calendar(CalendarMessage::ShowSection { section });
            TopBarEffect::ActivatedExternal
        }
        SpotlightAction::OpenCalendarEvent { event_id, date } => {
            spawn_open_calendar(CalendarMessage::ShowEvent {
                event: event_id,
                date,
            });
            TopBarEffect::ActivatedExternal
        }
        SpotlightAction::OpenSettingsPage(page) => TopBarEffect::OpenSettingsPage(page),
        SpotlightAction::OpenActivityMonitor => {
            spawn_open_activity(ActivityMessage::Focus);
            TopBarEffect::ActivatedExternal
        }
        SpotlightAction::OpenMediaPlayer => {
            spawn_open_media(MediaMessage::Focus);
            TopBarEffect::ActivatedExternal
        }
        SpotlightAction::OpenCalculator { expr } => {
            crate::tracker::spawn_open_calculator(shell_ipc::CalculatorMessage::OpenExpression { expr });
            TopBarEffect::ActivatedExternal
        }
        SpotlightAction::SetTheme(interface) => TopBarEffect::SetInterfaceTheme(interface),
        SpotlightAction::ToggleDnd => {
            let next = !query_dnd_enabled();
            set_dnd_enabled(next);
            TopBarEffect::None
        }
        SpotlightAction::EmptyTrash => TopBarEffect::EmptyTrash,
        SpotlightAction::ClearClipboardHistory => TopBarEffect::ClearClipboardHistory,
        SpotlightAction::LockScreen => {
            lock_workstation();
            TopBarEffect::None
        }
        SpotlightAction::MissionControl => TopBarEffect::MissionControl,
        SpotlightAction::Emojis => TopBarEffect::Emojis,
        SpotlightAction::Clipboard => TopBarEffect::Clipboard,
        SpotlightAction::Sleep => {
            sleep_system();
            TopBarEffect::None
        }
    }
}

/// Opens the standalone Spotlight Universal Search floating bar (triggered via `Alt+Space`).
///
/// Closed without a choice, it gives the foreground back to the window that had it, rather than
/// to whichever window Windows would pick next.
pub fn run_spotlight_dialog(
    monitor: MonitorEntry,
    theme: &DockTheme,
    lang: Language,
    use_24h: bool,
    quick_actions: bool,
    catalog: Arc<[SpotlightItem]>,
    backdrop: GlassBackdropContext<'_>,
) -> TopBarEffect {
    over_the_app_in_front(|| {
        match show_spotlight_search(
            monitor.metrics.screen_rect,
            theme,
            monitor.metrics.dpi_scale,
            catalog,
            lang,
            use_24h,
            quick_actions,
            GlassBackdropContext {
                hands_back_foreground: true,
                ..backdrop
            },
        ) {
            PanelOutcome::OpenFinderFolder(path) => TopBarEffect::OpenFinderAt(PathBuf::from(path)),
            PanelOutcome::LaunchApp(t) => TopBarEffect::LaunchTarget(t),
            PanelOutcome::SpotlightAction(action) => execute_spotlight_action(action, lang),
            _ => TopBarEffect::None,
        }
    })
}

/// Opens the emojis under the pointer, and types what is picked in the app in front.
fn run_emoji_picker(
    aim: EmojiAim,
    monitor: MonitorEntry,
    theme: &DockTheme,
    lang: Language,
    wants_pack: bool,
    backdrop: GlassBackdropContext<'_>,
) {
    let (screen, scale) = (monitor.metrics.screen_rect, monitor.metrics.dpi_scale);
    // On a thread of its own: the keys may be held for a while, and neither the Dock nor the
    // picker on its way out waits for them.
    let insert = |picked: String| {
        let typed = std::thread::Builder::new().name("mako-emoji-typing".into()).spawn(move || {
            keys_let_go();
            hand_foreground_back(aim.app());
            // With nowhere to type it, it is ready to be pasted.
            if !aim.app().is_some_and(|app| type_into(app, &picked)) {
                copy_text_to_clipboard(&picked);
            }
        });
        if typed.is_err() {
            hand_foreground_back(aim.app());
        }
    };
    if !show_emoji_picker(aim.pointer, screen, theme, scale, (lang, wants_pack), &insert, backdrop) {
        hand_foreground_back(aim.app());
    }
}

/// Opens what was copied where one is typing, and pastes what is chosen in the app in front.
fn run_clipboard_panel(
    aim: ClipAim,
    monitor: MonitorEntry,
    theme: &DockTheme,
    says: (Language, bool),
    clips: &Clips,
    backdrop: GlassBackdropContext<'_>,
) {
    let screen = (monitor.metrics.screen_rect, monitor.metrics.dpi_scale);
    // On a thread of its own, as an emoji is typed: a copy may be a large file, too.
    let apart = |what: Box<dyn FnOnce() + Send>| {
        let started = std::thread::Builder::new().name("mako-clip-paste".into()).spawn(what);
        if started.is_err() {
            hand_foreground_back(aim.app());
        }
    };
    let ask = |asked: ClipAsk| match asked {
        ClipAsk::Paste { id, plain } => {
            let clips = clips.clone();
            apart(Box::new(move || {
                // With nowhere to paste it, it stays there to be.
                let is_there = put_back(&clips, id, plain);
                keys_let_go();
                hand_foreground_back(aim.app());
                if let Some(app) = aim.app().filter(|_| is_there) {
                    paste_into(app);
                }
            }));
        }
        ClipAsk::Copy(id) => {
            hand_foreground_back(aim.app());
            let clips = clips.clone();
            apart(Box::new(move || _ = put_back(&clips, id, false)));
        }
        ClipAsk::OpenLink(address) => open_shell_target(&address),
        ClipAsk::Reveal(files) => {
            grant_foreground_for_click();
            apart(Box::new(move || reveal(&files)));
        }
        ClipAsk::Settings => spawn_open_settings_page(SettingsPage::Defaults),
    };
    if !show_clipboard_panel(aim, screen, theme, says, clips, &ask, backdrop) {
        hand_foreground_back(aim.app());
    }
}

/// Opens the launcher and does what is picked in it. Closed without a choice, the app it opened
/// over (a game, say) has the keyboard again.
fn run_launcher(
    opening: &LauncherOpening,
    theme: &DockTheme,
    backdrop: GlassBackdropContext<'_>,
    on_theme: &dyn Fn(DockThemeMode),
) -> TopBarEffect {
    over_the_app_in_front(|| match show_launcher_panel(opening, theme, backdrop, on_theme) {
        PanelOutcome::OpenFinderFolder(path) => TopBarEffect::OpenFinderAt(PathBuf::from(path)),
        PanelOutcome::LaunchApp(target) => TopBarEffect::LaunchTarget(target),
        PanelOutcome::SpotlightAction(action) => execute_spotlight_action(action, opening.lang),
        PanelOutcome::Power(action) => {
            match action {
                PowerAction::Lock => lock_workstation(),
                PowerAction::Sleep => sleep_system(),
                PowerAction::Restart => restart_system(),
                PowerAction::ShutDown => shutdown_system(),
                PowerAction::SignOut => crate::system_status::sign_out(),
            }
            TopBarEffect::None
        }
        _ => TopBarEffect::None,
    })
}

/// Runs a panel that opens over an app, and hands the foreground back to that app unless what
/// was picked takes it.
fn over_the_app_in_front(panel: impl FnOnce() -> TopBarEffect) -> TopBarEffect {
    let shell_pid = std::process::id();
    // SAFETY: Read-only query of the window the panel opens over.
    let previous = Some(unsafe { GetForegroundWindow() }).filter(|h| !h.is_invalid());
    let effect = panel();
    // Opened from a top-bar menu (Help > Search), the foreground was already parked on Mako's
    // hidden keeper, and the top-bar session hands it back once it ends.
    // SAFETY: Read-only visibility query.
    let parked = previous.is_some_and(|hwnd| {
        window_pid(hwnd) == shell_pid && !unsafe { IsWindowVisible(hwnd) }.as_bool()
    });
    if matches!(
        effect,
        TopBarEffect::None
            | TopBarEffect::SetTheme(_)
            | TopBarEffect::SetInterfaceTheme(_)
            | TopBarEffect::Emojis
            | TopBarEffect::Clipboard
    ) && !parked
    {
        hand_foreground_back(previous.and_then(app_to_return_to));
    }
    effect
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
        enabled: true,
    }
}

/// Same, that can only be chosen when `enabled`.
fn item_if(enabled: bool, entry: GlassMenuEntry) -> GlassMenuEntry {
    match entry {
        GlassMenuEntry::Item { id, label, icon, shortcut_text, checked, destructive, .. } => {
            GlassMenuEntry::Item { id, label, icon, shortcut_text, checked, destructive, enabled }
        }
        other => other,
    }
}

/// A menu of the left of the bar, as it is now.
#[derive(Default)]
struct LeftMenu {
    entries: Vec<GlassMenuEntry>,
    /// What the rows do that the app carries out itself, by their number from [`CMD_APP_ROWS`].
    commands: Vec<AppCommand>,
}

impl LeftMenu {
    fn of(kind: TopBarMenuKind, ctx: &TopBarSessionContext<'_>) -> Self {
        let mut menu = Self::default();
        let app = ctx.active_app;
        // The rows of its own that the app has to be asked for, all at once: it is waited for once.
        let hidden: Vec<BarMenu> = match kind {
            TopBarMenuKind::More => bar_menus(app, ctx.lang)
                .into_iter()
                .filter(|menu| {
                    !ctx.scrub_targets.iter().any(|t| t.item_id == TopBarItemId::Left(menu.kind))
                })
                .collect(),
            _ => Vec::new(),
        };
        let shown: Vec<TopBarMenuKind> = match kind {
            TopBarMenuKind::More => hidden.iter().map(|menu| menu.kind).collect(),
            kind => vec![kind],
        };
        let places: Vec<Option<usize>> = shown.iter().map(|&kind| own_place(app, kind)).collect();
        let asked: Vec<usize> = places.iter().copied().flatten().collect();
        let mut own = app_menus::rows_of(app, &asked, ctx.lang).into_iter();
        let mut all: Vec<Vec<GlassMenuEntry>> = Vec::with_capacity(shown.len());
        for (&kind, place) in shown.iter().zip(places) {
            let rows = place.and_then(|_| own.next()).unwrap_or_default();
            all.push(menu.entries_of(kind, rows, ctx));
        }
        menu.entries = match kind {
            TopBarMenuKind::More => hidden
                .into_iter()
                .zip(all)
                .map(|(menu, items)| GlassMenuEntry::Submenu {
                    label: menu.title,
                    icon: GlassMenuIcon::None,
                    items,
                })
                .collect(),
            _ => all.pop().unwrap_or_default(),
        };
        menu
    }

    /// The rows of one menu: the app's `own`, and Mako's where it has something to add.
    fn entries_of(
        &mut self,
        kind: TopBarMenuKind,
        own: Vec<AppMenuRow>,
        ctx: &TopBarSessionContext<'_>,
    ) -> Vec<GlassMenuEntry> {
        let app = ctx.active_app;
        let rows = match kind {
            TopBarMenuKind::Edit if !app.is_finder_or_desktop => app_menus::plain_edit(ctx.lang),
            _ => own,
        };
        let edits = match (kind, &app.menus) {
            (TopBarMenuKind::Edit, _) => true,
            (TopBarMenuKind::Own(at), AppMenus::Own(_)) => {
                own_named(app, |ui| ui.menu_edit) == Some(usize::from(at))
            }
            (TopBarMenuKind::Own(at), AppMenus::Listed(listed)) => listed
                .menus()
                .get(usize::from(at))
                .is_some_and(|menu| (menu.title)(ctx.lang) == ui_strings(ctx.lang).menu_edit),
            _ => false,
        };
        let mut entries = self.rows(rows, ui_strings(ctx.lang));
        let added = match kind {
            TopBarMenuKind::Own(_) | TopBarMenuKind::More => Vec::new(),
            TopBarMenuKind::Edit if !app.is_finder_or_desktop => Vec::new(),
            kind => self.makos(kind, ctx),
        };
        if !entries.is_empty() && !added.is_empty() {
            entries.push(GlassMenuEntry::Separator);
        }
        entries.extend(added);
        if edits {
            if !entries.is_empty() {
                entries.push(GlassMenuEntry::Separator);
            }
            let s = ui_strings(ctx.lang);
            let keys = clipboard_key_on().then_some("Win+V");
            let label = s.search_clipboard_category;
            entries.push(item(CMD_EDIT_CLIPBOARD, label, GlassMenuIcon::ViewList, keys, false, false));
            let keys = emoji_key_on().then_some("Win+.");
            entries.push(item(CMD_EDIT_EMOJI, s.emoji_title, GlassMenuIcon::Emoji, keys, false, false));
        }
        if entries.is_empty() {
            // It is still there, on the app's own window.
            let nothing = app_menu_strings(ctx.lang).nothing_here;
            entries.push(item_if(false, item(0, nothing, GlassMenuIcon::None, None, false, false)));
        }
        entries
    }

    /// The app's rows as the glass menu has them, each with a number of its own.
    fn rows(&mut self, rows: Vec<AppMenuRow>, ui: &UiStrings) -> Vec<GlassMenuEntry> {
        rows.into_iter()
            .map(|row| match row {
                AppMenuRow::Item { label, shortcut, checked, enabled, run } => {
                    self.commands.push(run);
                    GlassMenuEntry::Item {
                        id: CMD_APP_ROWS + self.commands.len() as u32 - 1,
                        icon: icon_for(&label, ui),
                        label,
                        shortcut_text: shortcut,
                        checked,
                        destructive: false,
                        enabled,
                    }
                }
                AppMenuRow::Submenu { label, rows } => {
                    GlassMenuEntry::Submenu { label, icon: GlassMenuIcon::None, items: self.rows(rows, ui) }
                }
                AppMenuRow::Separator => GlassMenuEntry::Separator,
            })
            .collect()
    }

    /// A row of the Finder's that it does on `keys`; with no window of its, nobody is there to.
    fn finder(&mut self, label: &str, icon: GlassMenuIcon, keys: &str, open: bool) -> GlassMenuEntry {
        let Some(combo) = KeyCombo::parse(keys) else {
            return GlassMenuEntry::Separator;
        };
        self.commands.push(AppCommand::Keys(combo));
        let id = CMD_APP_ROWS + self.commands.len() as u32 - 1;
        item_if(open, item(id, label, icon, Some(keys), false, false))
    }

    /// What Mako itself does, and the Finder.
    fn makos(&mut self, kind: TopBarMenuKind, ctx: &TopBarSessionContext<'_>) -> Vec<GlassMenuEntry> {
        let s = ui_strings(ctx.lang);
        let (t, f) = (app_menu_strings(ctx.lang), finder_strings_in(ctx.lang));
        let app_name = &ctx.active_app.display_name;
        let open = ctx.active_app.hwnd.is_some();

        match kind {
            TopBarMenuKind::Own(_) | TopBarMenuKind::More => Vec::new(),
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
                            GlassMenuIcon::Light,
                            None,
                            ctx.theme.mode == DockThemeMode::Light,
                            false,
                        ),
                        item(
                            CMD_MAKO_THEME_DARK,
                            s.theme_dark,
                            GlassMenuIcon::Dark,
                            None,
                            ctx.theme.mode == DockThemeMode::Dark,
                            false,
                        ),
                        item(
                            CMD_MAKO_THEME_DYN_LIGHT,
                            s.theme_dynamic_light,
                            GlassMenuIcon::GlassLight,
                            None,
                            ctx.theme.mode == DockThemeMode::DynamicLight,
                            false,
                        ),
                        item(
                            CMD_MAKO_THEME_DYN_DARK,
                            s.theme_dynamic_dark,
                            GlassMenuIcon::GlassDark,
                            None,
                            ctx.theme.mode == DockThemeMode::DynamicDark,
                            false,
                        ),
                    ],
                },
                GlassMenuEntry::Separator,
                item(CMD_MAKO_ACTIVITY_MONITOR, s.activity_monitor, GlassMenuIcon::Computer, None, false, false),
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
                item(CMD_APP_HIDE_OTHERS, s.hide_others, GlassMenuIcon::HideOthers, None, false, false),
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
            TopBarMenuKind::File => vec![
                item(CMD_FILE_NEW_WINDOW, s.new_finder_window, GlassMenuIcon::NewWindow, None, false, false),
                self.finder(f.new_tab, GlassMenuIcon::NewTab, "Ctrl+T", open),
                item_if(open, item(CMD_FILE_NEW_FOLDER, s.new_folder, GlassMenuIcon::NewFolder, Some("Ctrl+Shift+N"), false, false)),
                GlassMenuEntry::Separator,
                self.finder(f.duplicate, GlassMenuIcon::Duplicate, "Ctrl+D", open),
                self.finder(f.rename, GlassMenuIcon::Rename, "F2", open),
                self.finder(f.move_to_trash, GlassMenuIcon::Trash, "Del", open),
                GlassMenuEntry::Separator,
                item_if(open, item(CMD_FILE_CLOSE, s.close_window, GlassMenuIcon::CloseWindow, None, false, false)),
            ],
            TopBarMenuKind::Edit => vec![
                self.finder(s.undo, GlassMenuIcon::Undo, "Ctrl+Z", open),
                self.finder(s.redo, GlassMenuIcon::Redo, "Ctrl+Y", open),
                GlassMenuEntry::Separator,
                self.finder(s.cut, GlassMenuIcon::Cut, "Ctrl+X", open),
                self.finder(s.copy, GlassMenuIcon::Copy, "Ctrl+C", open),
                self.finder(s.paste, GlassMenuIcon::Paste, "Ctrl+V", open),
                self.finder(s.select_all, GlassMenuIcon::SelectAll, "Ctrl+A", open),
                GlassMenuEntry::Separator,
                self.finder(s.find, GlassMenuIcon::Search, "Ctrl+F", open),
            ],
            TopBarMenuKind::View => vec![
                item_if(open, item(CMD_VIEW_ICONS, s.as_icons, GlassMenuIcon::ViewIcons, Some("Ctrl+1"), false, false)),
                item_if(open, item(CMD_VIEW_LIST, s.as_list, GlassMenuIcon::ViewList, Some("Ctrl+2"), false, false)),
                item_if(open, item(CMD_VIEW_COLUMNS, s.as_columns, GlassMenuIcon::ViewColumns, Some("Ctrl+3"), false, false)),
                GlassMenuEntry::Separator,
                item_if(open, item(CMD_VIEW_HIDDEN, s.show_hidden_files, GlassMenuIcon::HiddenFiles, Some("Ctrl+H"), false, false)),
                self.finder(f.show_path_bar, GlassMenuIcon::None, "Ctrl+Shift+P", open),
                self.finder(f.show_preview, GlassMenuIcon::PreviewPane, "Ctrl+Shift+I", open),
                GlassMenuEntry::Separator,
                self.finder(s.actual_size, GlassMenuIcon::ActualSize, "Ctrl+0", open),
                self.finder(s.zoom_in, GlassMenuIcon::ZoomIn, "Ctrl++", open),
                self.finder(s.zoom_out, GlassMenuIcon::ZoomOut, "Ctrl+-", open),
                GlassMenuEntry::Separator,
                item_if(open, item(CMD_VIEW_REFRESH, s.refresh, GlassMenuIcon::Refresh, Some("F5"), false, false)),
            ],
            TopBarMenuKind::Go => vec![
                self.finder(t.back, GlassMenuIcon::Back, "Alt+Left", open),
                self.finder(t.forward, GlassMenuIcon::Forward, "Alt+Right", open),
                self.finder(t.enclosing_folder, GlassMenuIcon::ParentFolder, "Alt+Up", open),
                GlassMenuEntry::Separator,
                item(CMD_GO_RECENTS, s.go_recents, GlassMenuIcon::Recents, None, false, false),
                item(CMD_GO_HOME, s.go_home, GlassMenuIcon::Home, None, false, false),
                item(CMD_GO_DESKTOP, s.go_desktop, GlassMenuIcon::Desktop, None, false, false),
                item(CMD_GO_DOCUMENTS, s.go_documents, GlassMenuIcon::File, None, false, false),
                item(CMD_GO_DOWNLOADS, s.go_downloads, GlassMenuIcon::Downloads, None, false, false),
                item(CMD_GO_PICTURES, s.go_pictures, GlassMenuIcon::Pictures, None, false, false),
                item(CMD_GO_MUSIC, s.go_music, GlassMenuIcon::Music, None, false, false),
                GlassMenuEntry::Separator,
                item(CMD_GO_THIS_PC, s.go_this_pc, GlassMenuIcon::Computer, None, false, false),
                item(CMD_GO_TERMINAL, s.go_terminal, GlassMenuIcon::Terminal, None, false, false),
                GlassMenuEntry::Separator,
                self.finder(f.go_to_folder, GlassMenuIcon::GoToFolder, "Ctrl+Shift+G", open),
            ],
            TopBarMenuKind::Window => {
                let mut entries = vec![
                    item_if(open, item(CMD_WIN_MINIMIZE, s.minimize, GlassMenuIcon::Minimize, None, false, false)),
                    item_if(open, item(CMD_WIN_MAXIMIZE, s.maximize_restore, GlassMenuIcon::Maximize, None, false, false)),
                    GlassMenuEntry::Separator,
                    item_if(open, item(CMD_WIN_TILE_LEFT, s.tile_left, GlassMenuIcon::TileLeft, None, false, false)),
                    item_if(open, item(CMD_WIN_TILE_RIGHT, s.tile_right, GlassMenuIcon::TileRight, None, false, false)),
                    item_if(open, item(CMD_WIN_CENTER, s.center_window, GlassMenuIcon::Center, None, false, false)),
                    GlassMenuEntry::Separator,
                    item_if(open, item(CMD_WIN_BRING_ALL, s.bring_all_to_front, GlassMenuIcon::ShowAll, None, false, false)),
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
            TopBarMenuKind::Help => {
                let spotlight_key = ctx
                    .menu_bar_cfg
                    .spotlight_hotkey
                    .label(settings_strings(ctx.lang));
                vec![
                    item(
                        CMD_HELP_SEARCH,
                        s.mako_search,
                        GlassMenuIcon::Search,
                        Some(spotlight_key),
                        false,
                        false,
                    ),
                    item(CMD_HELP_SHORTCUTS, s.mako_shortcuts, GlassMenuIcon::Help, None, false, false),
                    item(CMD_HELP_WELCOME, s.welcome_menu, GlassMenuIcon::Emoji, None, false, false),
                    GlassMenuEntry::Separator,
                    item(CMD_HELP_ABOUT, s.about_mako, GlassMenuIcon::Info, None, false, false),
                ]
            }
        }
    }
}

/// The place among `app`'s own menus of the one the bar calls `kind`.
fn own_place(app: &ActiveAppInfo, kind: TopBarMenuKind) -> Option<usize> {
    if app.is_finder_or_desktop {
        return None;
    }
    match kind {
        TopBarMenuKind::Own(at) => Some(usize::from(at)),
        TopBarMenuKind::Window => own_named(app, |ui| ui.menu_window),
        TopBarMenuKind::Help => own_named(app, |ui| ui.menu_help),
        _ => None,
    }
}

/// The picture of a row of an app's by what it says, for the few every app has.
fn icon_for(label: &str, ui: &UiStrings) -> GlassMenuIcon {
    let label = label.trim_end_matches(['…', '.']);
    let known = [
        (ui.undo, GlassMenuIcon::Undo),
        (ui.redo, GlassMenuIcon::Redo),
        (ui.cut, GlassMenuIcon::Cut),
        (ui.copy, GlassMenuIcon::Copy),
        (ui.paste, GlassMenuIcon::Paste),
        (ui.select_all, GlassMenuIcon::SelectAll),
        (ui.find, GlassMenuIcon::Search),
        (ui.close_window, GlassMenuIcon::CloseWindow),
        (ui.new_window, GlassMenuIcon::NewWindow),
    ];
    let of = |&(name, icon): &(&str, GlassMenuIcon)| {
        (name.trim_end_matches('…') == label).then_some(icon)
    };
    known.iter().find_map(of).unwrap_or(GlassMenuIcon::None)
}

fn run_in_the_app(command: &AppCommand, ctx: &TopBarSessionContext<'_>) -> TopBarEffect {
    if let Some(window) = ctx.active_app.hwnd {
        app_menus::run(window, command.clone());
    }
    TopBarEffect::None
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

/// Of what only an open Finder can do. It is told from another thread: this one is the bar's.
fn tell_finder(message: DockMessage) -> TopBarEffect {
    spawn_tell_finder(message);
    TopBarEffect::None
}

fn execute_left_command(cmd: u32, ctx: &TopBarSessionContext<'_>) -> TopBarEffect {
    let s = ui_strings(ctx.lang);
    let mon_rect = ctx.monitor.metrics.screen_rect;
    let dpi = ctx.monitor.metrics.dpi_scale;
    let target_hwnd = ctx.active_app.hwnd;

    match cmd {
        // --- Mako Menu ---
        CMD_MAKO_ABOUT | CMD_HELP_ABOUT => {
            let info = query_system_info(mon_rect, dpi, ctx.gpu_active);
            show_about_mako_dialog(mon_rect, ctx.theme, dpi, info, ctx.lang, ctx.backdrop);
            TopBarEffect::None
        }
        CMD_MAKO_PREFS => TopBarEffect::OpenSettings,
        CMD_MAKO_THEME_LIGHT => TopBarEffect::SetTheme(DockThemeMode::Light),
        CMD_MAKO_THEME_DARK => TopBarEffect::SetTheme(DockThemeMode::Dark),
        CMD_MAKO_THEME_DYN_LIGHT => TopBarEffect::SetTheme(DockThemeMode::DynamicLight),
        CMD_MAKO_THEME_DYN_DARK => TopBarEffect::SetTheme(DockThemeMode::DynamicDark),
        CMD_MAKO_ACTIVITY_MONITOR => {
            spawn_open_activity(ActivityMessage::Focus);
            TopBarEffect::ActivatedExternal
        }
        CMD_MAKO_FORCE_QUIT => {
            let mut by_app: HashMap<String, ForceQuitAppEntry> = HashMap::new();
            for w in ctx.all_windows {
                if !should_show_in_dock(w, ctx.shell_pid) || w.pid == 0 {
                    continue;
                }
                // A site's app goes with the browser that runs it: ending one ends the other.
                let id = if !w.app_id.trim().is_empty() && !shell_core::is_site_app(&w.app_id) {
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
            if ctx.active_app.app_id == "mako-finder" {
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
        CMD_FILE_NEW_WINDOW => TopBarEffect::OpenFinderAt(user_folder(None)),
        CMD_FILE_NEW_FOLDER => tell_finder(DockMessage::NewFolder),
        CMD_FILE_CLOSE => {
            if let Some(h) = target_hwnd {
                quit_app_windows(&[h]);
            }
            TopBarEffect::None
        }

        // --- Edit Menu ---
        CMD_EDIT_EMOJI => TopBarEffect::Emojis,
        CMD_EDIT_CLIPBOARD => TopBarEffect::Clipboard,

        // --- View Menu ---
        CMD_VIEW_ICONS => tell_finder(DockMessage::SetViewMode { mode: "icons".to_string() }),
        CMD_VIEW_LIST => tell_finder(DockMessage::SetViewMode { mode: "list".to_string() }),
        CMD_VIEW_COLUMNS => tell_finder(DockMessage::SetViewMode { mode: "columns".to_string() }),
        CMD_VIEW_HIDDEN => tell_finder(DockMessage::ToggleHiddenFiles),
        CMD_VIEW_REFRESH => tell_finder(DockMessage::Refresh),
        // --- Go Menu ---
        CMD_GO_RECENTS => TopBarEffect::ShowInFinder(Box::new(DockMessage::OpenRecents)),
        CMD_GO_HOME => TopBarEffect::OpenFinderAt(user_folder(None)),
        CMD_GO_DESKTOP => TopBarEffect::OpenFinderAt(user_folder(Some("Desktop"))),
        CMD_GO_DOCUMENTS => TopBarEffect::OpenFinderAt(user_folder(Some("Documents"))),
        CMD_GO_DOWNLOADS => TopBarEffect::OpenFinderAt(user_folder(Some("Downloads"))),
        CMD_GO_PICTURES => TopBarEffect::OpenFinderAt(user_folder(Some("Pictures"))),
        CMD_GO_MUSIC => TopBarEffect::OpenFinderAt(user_folder(Some("Music"))),
        CMD_GO_THIS_PC => TopBarEffect::ShowInFinder(Box::new(DockMessage::OpenThisPc)),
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
        id if (CMD_WIN_FOCUS_BASE..CMD_HELP_SEARCH).contains(&id) => {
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
            ctx.use_24h,
            ctx.menu_bar_cfg.spotlight_quick_actions,
            Arc::clone(ctx.spotlight_catalog),
            ctx.backdrop,
        ),
        CMD_HELP_WELCOME => {
            let outcome = show_welcome_dialog(
                mon_rect,
                ctx.theme,
                dpi,
                ctx.lang,
                ctx.menu_bar_cfg
                    .spotlight_hotkey
                    .label(settings_strings(ctx.lang))
                    .to_string(),
                ctx.backdrop,
            );
            if outcome == WelcomeOutcome::OpenSettings {
                TopBarEffect::OpenSettings
            } else {
                TopBarEffect::None
            }
        }
        CMD_HELP_SHORTCUTS => {
            let spotlight_key = ctx
                .menu_bar_cfg
                .spotlight_hotkey
                .label(settings_strings(ctx.lang))
                .to_string();
            let mut lines = vec![
                (s.mako_search.to_string(), spotlight_key),
                (s.shortcut_window_switcher.to_string(), "Alt + Tab".to_string()),
                (
                    s.shortcut_window_tiling.to_string(),
                    "Ctrl + Alt + ←/→/↑/C".to_string(),
                ),
                (
                    s.shortcut_finder_goto.to_string(),
                    "Ctrl + Shift + G / Ctrl + L".to_string(),
                ),
                (
                    s.shortcut_finder_bars.to_string(),
                    "Ctrl + Shift + P / I".to_string(),
                ),
                (
                    s.shortcut_finder_quicklook.to_string(),
                    format!("{} / F2", s.key_space),
                ),
                (
                    s.shortcut_finder_ops.to_string(),
                    "Ctrl + Z / D / Alt + C".to_string(),
                ),
                (
                    s.quit_mako_restore.to_string(),
                    "Ctrl + Alt + Shift + F11".to_string(),
                ),
            ];
            if clipboard_key_on() {
                lines.insert(1, (s.search_clipboard_category.to_string(), "Win + V".to_string()));
            }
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
            TopBarEffect::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn every_menu() -> impl Iterator<Item = TopBarMenuKind> {
        let own = (0..MAX_OWN_MENUS as u8).map(TopBarMenuKind::Own);
        TopBarMenuKind::FIXED.into_iter().chain(own).chain([TopBarMenuKind::More])
    }

    #[test]
    fn every_menu_survives_its_message() {
        let mut seen = std::collections::HashSet::new();
        for kind in every_menu() {
            let item = TopBarItemId::Left(kind);
            let raw = encode_top_bar_item(Some(item));
            assert!(raw < 100 && seen.insert(raw), "{kind:?}");
            assert_eq!(decode_top_bar_item(raw), Some(item));
        }
    }

    /// The rows of `kind` for `app`, with the bar showing `targets`.
    fn rows_for(kind: TopBarMenuKind, app: &ActiveAppInfo, targets: &[BarScrubTarget]) -> LeftMenu {
        let screen_rect = shell_core::ScreenRect::new(0, 0, 1920, 1080);
        let ctx = TopBarSessionContext {
            monitor: MonitorEntry {
                metrics: shell_core::MonitorMetrics { screen_rect, work_area: screen_rect, dpi_scale: 1.0 },
                is_primary: true,
                hmon_raw: 0,
            },
            theme: &DockTheme::default(),
            lang: Language::EnUs,
            use_24h: true,
            gpu_active: false,
            active_app: app,
            all_windows: &[],
            shell_pid: 0,
            pinned_apps: &[],
            menu_bar_cfg: &MenuBarConfig::default(),
            battery: BatteryStatus::default(),
            network: &NetworkStatus::default(),
            control_center: None,
            now_playing_media: &MediaPlaybackState::default(),
            spotlight_catalog: &Arc::from(Vec::new()),
            pinned_tray_keys: &[],
            pinned_tray_items: &[],
            secondary_click: false,
            scrub_targets: targets,
            backdrop: GlassBackdropContext::default(),
        };
        LeftMenu::of(kind, &ctx)
    }

    /// What the rows say, those that cannot be chosen in brackets.
    fn said(entries: &[GlassMenuEntry]) -> Vec<String> {
        let row = |entry: &GlassMenuEntry| match entry {
            GlassMenuEntry::Item { label, enabled: true, .. } => Some(label.clone()),
            GlassMenuEntry::Item { label, .. } => Some(format!("({label})")),
            GlassMenuEntry::Submenu { label, .. } => Some(format!("{label} >")),
            _ => None,
        };
        entries.iter().filter_map(row).collect()
    }

    #[test]
    fn no_two_rows_of_a_menu_show_the_same_icon() {
        for app in [ActiveAppInfo::finder_desktop(), an_app(AppMenus::None)] {
            for kind in TopBarMenuKind::FIXED {
                let menu = rows_for(kind, &app, &[]);
                assert_eq!(GlassMenuEntry::same_icon_twice(&menu.entries), None, "{kind:?}");
            }
        }
    }

    fn an_app(menus: AppMenus) -> ActiveAppInfo {
        ActiveAppInfo { is_finder_or_desktop: false, menus, ..ActiveAppInfo::default() }
    }

    #[test]
    fn an_app_that_says_nothing_gets_nothing_made_up() {
        let menu = rows_for(TopBarMenuKind::Edit, &an_app(AppMenus::None), &[]);
        let ui = ui_strings(Language::EnUs);
        let rows = said(&menu.entries);
        let makos = [ui.search_clipboard_category, ui.emoji_title];
        assert_eq!(rows, [&[ui.undo, ui.cut, ui.copy, ui.paste, ui.select_all][..], &makos].concat());
        assert_eq!(menu.commands.len(), rows.len() - makos.len());
    }

    #[test]
    fn without_a_window_of_its_the_finder_does_only_what_needs_none() {
        let ui = ui_strings(Language::EnUs);
        let rows = said(&rows_for(TopBarMenuKind::File, &ActiveAppInfo::finder_desktop(), &[]).entries);
        assert_eq!(rows[0], ui.new_finder_window);
        assert!(rows[1..].iter().all(|row| row.starts_with('(')), "{rows:?}");
        let go = said(&rows_for(TopBarMenuKind::Go, &ActiveAppInfo::finder_desktop(), &[]).entries);
        assert!(go.contains(&ui.go_downloads.to_string()), "{go:?}");
    }

    #[test]
    fn the_menus_with_no_room_are_all_in_the_last() {
        let app = an_app(AppMenus::Listed(shell_core::app_menus::ListedApp::Chromium));
        let shown = |kind| BarScrubTarget {
            item_id: TopBarItemId::Left(kind),
            screen_rect: shell_core::ScreenRect::default(),
        };
        let menu = rows_for(TopBarMenuKind::More, &app, &[shown(TopBarMenuKind::Own(0)), shown(TopBarMenuKind::More)]);
        let titles: Vec<_> = bar_menus(&app, Language::EnUs).into_iter().skip(1).collect();
        assert_eq!(said(&menu.entries), titles.iter().map(|menu| format!("{} >", menu.title)).collect::<Vec<_>>());
        // Each row has a number of its own over all of them.
        fn numbers(entries: &[GlassMenuEntry], all: &mut Vec<u32>) {
            for entry in entries {
                match entry {
                    GlassMenuEntry::Item { id, .. } if *id >= CMD_APP_ROWS => all.push(*id),
                    GlassMenuEntry::Submenu { items, .. } => numbers(items, all),
                    _ => {}
                }
            }
        }
        let mut all = Vec::new();
        numbers(&menu.entries, &mut all);
        assert_eq!(all, (0..menu.commands.len() as u32).map(|n| CMD_APP_ROWS + n).collect::<Vec<_>>());
    }

    #[test]
    fn a_theme_mode_survives_its_message() {
        for mode in THEME_MODES {
            assert_eq!(decode_theme_mode(encode_theme_mode(mode)), Some(mode));
        }
        assert_eq!(decode_theme_mode(THEME_MODES.len()), None);
    }

    /// What opens where one is looking leaves a hidden Dock hidden.
    #[test]
    fn the_dock_stays_away_from_the_emojis_and_the_clipboard() {
        let screen_rect = shell_core::ScreenRect::new(0, 0, 1920, 1080);
        let monitor = MonitorEntry {
            metrics: shell_core::MonitorMetrics {
                screen_rect,
                work_area: screen_rect,
                dpi_scale: 1.0,
            },
            is_primary: true,
            hmon_raw: 0,
        };
        let clipboard = TopBarModalJob::Clipboard {
            aim: ClipAim::default(),
            monitor,
            theme: Box::default(),
            lang: Language::default(),
            use_24h: true,
            clips: Clips::made_up(),
            animated: true,
            dcomp_ctx: None,
            capture_source: None,
        };
        assert!(!clipboard.comes_out_of_the_dock());
        let emojis = TopBarModalJob::Emojis {
            aim: EmojiAim::default(),
            monitor,
            theme: Box::default(),
            lang: Language::default(),
            wants_pack: false,
            animated: true,
            dcomp_ctx: None,
            capture_source: None,
        };
        assert!(!emojis.comes_out_of_the_dock());
    }

    #[test]
    fn only_the_menus_open_under_the_pointer() {
        for kind in every_menu() {
            assert!(scrubs_to(TopBarItemId::Left(kind)), "{kind:?}");
        }
        for (item, scrubs) in [
            (TopBarSystemItem::Live, true),
            (TopBarSystemItem::Battery, true),
            (TopBarSystemItem::Network, true),
            (TopBarSystemItem::Search, false),
            (TopBarSystemItem::ControlCenter, false),
            (TopBarSystemItem::Clock, false),
        ] {
            assert_eq!(scrubs_to(TopBarItemId::Right(item)), scrubs, "{item:?}");
        }
    }

    #[test]
    fn refresh_scope_only_triggers_for_matching_top_bar_item() {
        let none = TopBarRefreshScope::default();
        for kind in every_menu() {
            assert_eq!(refresh_scope_for_item(TopBarItemId::Left(kind)), none);
        }
        assert_eq!(
            refresh_scope_for_item(TopBarItemId::Right(TopBarSystemItem::Battery)),
            none
        );
        assert_eq!(
            refresh_scope_for_item(TopBarItemId::Right(TopBarSystemItem::Clock)),
            none
        );
        assert_eq!(
            refresh_scope_for_item(TopBarItemId::Right(TopBarSystemItem::Network)),
            TopBarRefreshScope {
                network_scan: true,
                control_center: false,
                spotlight: false,
            }
        );
        assert_eq!(
            refresh_scope_for_item(TopBarItemId::Right(TopBarSystemItem::ControlCenter)),
            TopBarRefreshScope {
                network_scan: false,
                control_center: true,
                spotlight: false,
            }
        );
        assert_eq!(
            refresh_scope_for_item(TopBarItemId::Right(TopBarSystemItem::Search)),
            TopBarRefreshScope {
                network_scan: false,
                control_center: false,
                spotlight: true,
            }
        );
    }

    #[test]
    fn help_menu_commands_are_not_shadowed_by_window_focus_range() {
        let win_range = CMD_WIN_FOCUS_BASE..CMD_HELP_SEARCH;
        for cmd in [
            CMD_HELP_SEARCH,
            CMD_HELP_SHORTCUTS,
            CMD_HELP_ABOUT,
            CMD_HELP_WELCOME,
        ] {
            assert!(
                !win_range.contains(&cmd),
                "Help command {cmd} must not fall inside Window focus range {win_range:?}"
            );
        }
        // Up to 10 active windows fit cleanly inside the Window focus range.
        for idx in 0..10u32 {
            assert!(win_range.contains(&(CMD_WIN_FOCUS_BASE + idx)));
        }
    }
}

//! Windows Win32 platform adapter for Mako Shell.
//!
//! All `unsafe` OS interop is isolated within this crate behind RAII guards and `shell-ports` traits.

#[cfg(windows)]
mod activity;
#[cfg(windows)]
mod alerts;
#[cfg(windows)]
pub mod app_icons;
#[cfg(windows)]
mod app_kit;
#[cfg(windows)]
mod app_menus;
#[cfg(windows)]
pub mod custom_icons;
#[cfg(windows)]
pub mod app_window;
#[cfg(windows)]
pub mod appbar;
#[cfg(windows)]
mod audio_device_watch;
#[cfg(windows)]
mod calendar;
#[cfg(windows)]
mod calculator;
#[cfg(windows)]
mod sonari;
#[cfg(windows)]
mod space;
#[cfg(windows)]
pub mod clipboard;
#[cfg(windows)]
mod comp_backdrop;
#[cfg(windows)]
pub mod control;
#[cfg(windows)]
mod crew;
#[cfg(windows)]
pub mod dcomp;
#[cfg(windows)]
pub mod default_apps;
#[cfg(windows)]
pub mod desktop;
#[cfg(windows)]
pub mod shell_files;
#[cfg(windows)]
pub mod disks;
#[cfg(windows)]
pub mod trash;
#[cfg(windows)]
pub mod file_dialogs;
pub mod file_info;
#[cfg(windows)]
pub mod quick_actions;
#[cfg(windows)]
pub mod transfer;
#[cfg(windows)]
mod display_clock;
#[cfg(all(test, windows))]
mod pace_live_tests;
#[cfg(windows)]
pub mod trial;
#[cfg(windows)]
mod dock_capture;
#[cfg(windows)]
mod dock_drop;
#[cfg(windows)]
pub mod dock_edge;
#[cfg(windows)]
mod dock_glass;
#[cfg(windows)]
mod dock_launch_log;
#[cfg(windows)]
pub mod dock_name;
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
pub mod logs;
#[cfg(windows)]
pub mod dpi;
#[cfg(windows)]
mod dwm_capture;
#[cfg(windows)]
pub mod ecosystem;
#[cfg(windows)]
pub mod elevation;
#[cfg(windows)]
mod emoji;
#[cfg(windows)]
pub mod finder_fonts;
#[cfg(windows)]
pub mod finder_fs;
#[cfg(windows)]
pub mod finder_ipc;
#[cfg(windows)]
pub mod finder_shell_window;
#[cfg(windows)]
pub mod finder_window;
#[cfg(windows)]
mod foreign_window;
#[cfg(windows)]
mod front_pass;
#[cfg(windows)]
mod gdi_dib;
#[cfg(windows)]
mod glass_blur;
#[cfg(windows)]
mod glyph_fallback;
#[cfg(windows)]
mod glass_ink;
#[cfg(windows)]
pub mod glass_menu;
#[cfg(windows)]
pub mod glass_panels;
#[cfg(windows)]
mod glass_popup;
#[cfg(windows)]
pub mod hotkey;
#[cfg(windows)]
mod hud;
#[cfg(windows)]
mod island;
#[cfg(windows)]
mod icon_square;
#[cfg(windows)]
pub mod icons;
#[cfg(windows)]
mod installed_apps;
#[cfg(windows)]
pub mod launcher;
#[cfg(windows)]
pub mod live_backdrop;
#[cfg(windows)]
pub mod media;
#[cfg(windows)]
pub mod menu_bar_controller;
#[cfg(windows)]
pub mod menu_bar_icons;
#[cfg(windows)]
pub mod menu_bar_window;
#[cfg(windows)]
mod menu_scroll;
#[cfg(windows)]
pub mod menu_styler;
#[cfg(windows)]
mod mission_control;
#[cfg(windows)]
mod msg_wait;
#[cfg(windows)]
pub mod ole_drag;
#[cfg(windows)]
mod panel_glyphs;
#[cfg(windows)]
pub mod probe_dwm_visual;
#[cfg(windows)]
pub mod recycle_bin;
#[cfg(windows)]
mod notes;
#[cfg(windows)]
mod settings;
#[cfg(windows)]
mod settings_shadow;
#[cfg(windows)]
pub mod single_instance;
#[cfg(windows)]
pub mod site_apps;
#[cfg(windows)]
pub mod stack_fs;
#[cfg(windows)]
mod started_app;
#[cfg(windows)]
mod switcher;
#[cfg(windows)]
pub mod system_shortcuts;
#[cfg(windows)]
pub mod system_status;
#[cfg(windows)]
pub mod system_tray;
#[cfg(windows)]
pub mod taskbar;
#[cfg(windows)]
pub mod tiling;

#[cfg(windows)]
mod title_strip;
#[cfg(all(test, windows))]
mod finder_snapshot;
#[cfg(all(test, windows))]
mod test_png;
#[cfg(windows)]
pub mod tracker;
#[cfg(windows)]
mod trash_icon;
#[cfg(windows)]
mod ui_text;
#[cfg(windows)]
pub mod wallpaper;
#[cfg(windows)]
pub mod win_anim;
#[cfg(windows)]
pub mod window;
#[cfg(windows)]
mod window_drop;
#[cfg(windows)]
mod window_moves;
#[cfg(windows)]
mod window_query;
#[cfg(windows)]
pub mod window_rules;
#[cfg(windows)]
mod window_shadows;
#[cfg(windows)]
pub mod video_pictures;
#[cfg(windows)]
mod web;
#[cfg(windows)]
mod z_order;

#[cfg(windows)]
pub use activity::{default_activity_prefs_path, run_activity_app};
#[cfg(windows)]
pub use sonari::{default_sonari_prefs_path, run_sonari_app};
#[cfg(windows)]
pub use alerts::{AlertLook, AlertService};

#[cfg(windows)]
pub use title_strip::{zoom_now, TitleStripAction, TitleStripLook, TitleStripService};
#[cfg(windows)]
pub use app_kit::wallpaper::WallpaperProbe;
#[cfg(windows)]
pub use app_kit::input::system_prefers_reduced_motion;
#[cfg(windows)]
pub use app_window::{
    AppWakeHandle, AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow,
    ModalContinuation, ModalTask, WinCursor, WinModifiers, WindowButtonKind,
    allow_foreground_handoff, vk as app_vk, windows_apps_use_dark_theme,
};
#[cfg(windows)]
pub use appbar::{AppBarEdge, AppBarNotice, Win32AppBarHost};
#[cfg(windows)]
pub use clipboard::{
    ClipAim, ClipboardHistoryService, Clips, clip_aim, clipboard_panel_open,
};
#[cfg(windows)]
pub use calculator::{default_calculator_prefs_path, run_calculator_app};
#[cfg(windows)]
pub use calendar::{default_calendar_data_path, run_calendar_app};
#[cfg(windows)]
pub use comp_backdrop::HostBackdrop;
#[cfg(windows)]
pub use dcomp::DCompContext;
#[cfg(windows)]
pub use default_apps::{
    activity_exe_path, finder_exe_path, handle_default_apps_cli, is_activity_default_task_manager,
    is_finder_default_folder_handler, is_media_registered_default_app, media_exe_path,
    open_folder_in_explorer, restore_all_windows_default_apps, set_activity_default_task_manager,
    set_finder_default_folder_handler, set_media_registered_default_app,
};
#[cfg(windows)]
pub use desktop::{DesktopService, restore_explorer_icons, run_desktop_app};
#[cfg(windows)]
pub use dock_capture::{CaptureSource, GlassCaptures};
#[cfg(windows)]
pub use dock_glass::{GpuDockIcon, GpuDockOverlay};
#[cfg(windows)]
pub use dock_launch_log::{DockLaunchTrace, trace_dock_frame, tracing};
#[cfg(windows)]
pub use dpi::{
    DisplayInfo, MonitorEntry, all_monitors_metrics, dialog_rect, display_metrics, display_rect_of_window,
    displays, displays_changed, enable_per_monitor_v2, monitor_at, pointer_monitor, primary_monitor_metrics,
    system_prefers_24h_clock, system_ui_language, trim_process_working_set,
};
#[cfg(windows)]
pub use ecosystem::{
    CalendarCommand, apply_calendar_command, apply_calendar_command_to_file,
    load_calendar_snapshot, spawn_calendar_command,
};
#[cfg(windows)]
pub use finder_fonts::Win32FontSource;
#[cfg(windows)]
pub use finder_fs::{
    Win32DirWatcher, Win32FileIconProvider, Win32Filesystem, local_utc_offset_secs,
};
#[cfg(windows)]
pub use finder_ipc::{
    ActivityIpcServer, CalculatorIpcServer, CalendarIpcServer, DockIpcServer, FinderIpcServer,
    NotesIpcServer, SettingsIpcServer,
};
#[cfg(windows)]
pub use finder_shell_window::FinderShellWindow;
#[cfg(windows)]
pub use finder_window::{
    FinderBarMenu, FinderMenuFrom, FinderMenuSpec, FinderQuestion, FinderWakeHandle, FinderWindow,
    FinderWindowCtx, FinderWindowEvent, FinderWindowHandler, vk as finder_vk,
};
#[cfg(windows)]
pub use glass_menu::{
    AnchorPlacement, GlassBackdropContext, GlassMenuEntry, GlassMenuIcon, GlassMenuOutcome,
    show_glass_context_menu, show_glass_menu, show_glass_menu_with_scrub,
};
#[cfg(windows)]
pub use glass_panels::{Answer, PanelOutcome, prepare_emoji_picker, show_stack_panel};
#[cfg(windows)]
pub use hotkey::{
    EMERGENCY_HOTKEY_ID, EmergencyHotkeyGuard, SPOTLIGHT_HOTKEY_ID, SpotlightHotkeyGuard,
};
#[cfg(windows)]
pub use hud::SystemHudService;
#[cfg(windows)]
pub use island::{CARRIES_FOR_ISLAND, IslandHandle, IslandService, carry_for_island};
#[cfg(windows)]
pub use icons::{
    STACK_FOLDER_ICON_KEY, STACK_PILE_ICON_KEY, TRASH_EMPTY_ICON_KEY, TRASH_FULL_ICON_KEY,
    Win32IconProvider,
};
#[cfg(windows)]
pub use live_backdrop::{DxgiLiveBackdrop, DxgiLiveStats, LiveCaptureStatus, WM_APP_LIVE_FRAME};
#[cfg(windows)]
pub use media::{default_media_prefs_path, run_media_app};
#[cfg(windows)]
pub use menu_bar_controller::{
    BarItemJob, TopBarEffect, TopBarModalJob, TopBarRefreshScope, TopBarSessionContext,
    TraySyncSlot, WM_APP_MENUBAR_TRAY_SYNC, refresh_scope_for_item, run_spotlight_dialog,
    run_top_bar_item_session,
};
#[cfg(windows)]
pub use menu_bar_window::{
    BarScrubTarget, MENUBAR_EV_RIGHT_CLICK, MonitorMenuBar, TopMenuBarHost,
};
#[cfg(windows)]
pub use menu_styler::Win32MenuStylerGuard;
#[cfg(windows)]
pub use msg_wait::{end_process_after, join_answering_messages, wait_answering_messages};
#[cfg(windows)]
pub use probe_dwm_visual::run_probe_dwm_visual;
#[cfg(windows)]
pub use recycle_bin::{
    AsyncTrashMonitor, TrashStatus, spawn_empty_recycle_bin, spawn_move_paths_to_trash,
    spawn_open_recycle_bin,
};
#[cfg(windows)]
pub use settings::{
    chosen_dock_config, default_dock_config_path, dock_config_path, run_settings_app,
    share_dock_config_path,
};
#[cfg(windows)]
pub use single_instance::SingleInstanceGuard;
#[cfg(windows)]
pub use stack_fs::{
    AsyncStackPreviewBuilder, WM_APP_STACK_CHANGED, WM_APP_STACK_FOLDER_PICKED,
    WM_APP_STACK_ICON_READY, default_downloads_folder, spawn_drop_paths_into_folder,
    spawn_pick_stack_folder,
};
#[cfg(windows)]
pub use started_app::started_app;
#[cfg(windows)]
pub use switcher::{SwitcherAction, WindowSwitcherService};
#[cfg(windows)]
pub use emoji::{EmojiAim, emoji_aim, emoji_picker_open, finish_emoji_download};
#[cfg(windows)]
pub use mission_control::{MissionAction, MissionControlService, MissionRequest};
#[cfg(windows)]
pub use system_shortcuts::{
    ShortcutConfig, SystemShortcuts, WM_APP_ACTIVITY_KEY, WM_APP_CALCULATOR_KEY, WM_APP_FINDER_KEY,
    WM_APP_LAUNCHER_KEY, WM_APP_CLIPBOARD_KEY, WM_APP_EMOJI_KEY, WM_APP_MISSION_KEY,
};
#[cfg(windows)]
pub use notes::{default_notes_data_path, run_notes_app};
#[cfg(windows)]
pub use space::run_space_app;
#[cfg(windows)]
pub use system_status::{
    CatalogUpdates, MediaWatcher, SystemStatusSnapshot, SystemStatusWorker, WindowTopSettleAnimator,
    open_shell_target, probe_monitors_window_context, query_battery_status,
    query_battery_status_fast, query_network_status,
};
#[cfg(windows)]
pub use system_tray::{
    AsyncTrayRefresher, TrayAction, TrayInvokeOutcome, WM_APP_TRAY_READY, invoke_tray_icon,
    open_native_tray_overflow, query_tray_icons,
};
#[cfg(windows)]
pub use taskbar::{
    TaskbarEnforceHandle, TaskbarReplacementGuard, is_autostart_enabled,
    restore_leftover_taskbar_state, set_autostart_enabled, shutdown_recovery_watchdog,
};
#[cfg(windows)]
pub use tiling::{
    TILING_HOTKEY_BASE, TilingHotkeysGuard, execute_tile_action, show_tile_preview,
    tile_action_from_hotkey_id,
};
#[cfg(windows)]
pub use tracker::{
    AsyncWindowTracker, Win32WindowTracker, WinEventHookGuard, is_active_window, spawn_launch_app,
    spawn_notify_activity, spawn_notify_calendar, spawn_notify_finder,
    spawn_notify_finder_language, spawn_notify_calculator, spawn_notify_media, spawn_notify_notes,
    spawn_notify_settings, spawn_open_activity, spawn_open_calculator, spawn_open_calendar,
    spawn_open_media, spawn_open_notes, spawn_tell_settings,
    spawn_open_or_launch_finder, spawn_open_settings, spawn_open_settings_page,
    spawn_show_in_finder_or_explorer,
};
#[cfg(windows)]
pub use wallpaper::{
    Win32WallpaperBackdrop, apply_desktop_wallpaper, apply_wallpaper_fit, current_wallpaper_info,
};
#[cfg(windows)]
pub use win_anim::{DockIconTargets, DockPlace, NextForward, WindowAnimator};
#[cfg(windows)]
pub use window::{
    ContextMenuAction, ContextMenuState, ContextMenuWindowEntry, DockWakeHandle, DockWindowEvent,
    DockWindowHandler, FocusReturn, LayeredDockWindow, TickClock,
};
#[cfg(windows)]
pub use window_shadows::WindowShadowGuard;

/// Writes one diagnostic line to `%APPDATA%\MakoShell\capture.log`.
pub fn shell_diag(line: &str) {
    #[cfg(windows)]
    probe_dwm_visual::capture_log(line);
    #[cfg(not(windows))]
    let _ = line;
}

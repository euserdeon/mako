//! Windows Win32 platform adapter for Mako Shell.
//!
//! All `unsafe` OS interop is isolated within this crate behind RAII guards and `shell-ports` traits.

#[cfg(windows)]
pub mod appbar;
#[cfg(windows)]
mod comp_backdrop;
#[cfg(windows)]
pub mod dcomp;
#[cfg(windows)]
mod dock_capture;
#[cfg(windows)]
mod dock_glass;
#[cfg(windows)]
mod dwm_capture;
#[cfg(windows)]
pub mod dpi;
#[cfg(windows)]
pub mod finder_fonts;
#[cfg(windows)]
pub mod finder_fs;
#[cfg(windows)]
pub mod finder_ipc;
#[cfg(windows)]
pub mod finder_window;
#[cfg(windows)]
pub mod glass_menu;
#[cfg(windows)]
pub mod glass_panels;
#[cfg(windows)]
pub mod hotkey;
#[cfg(windows)]
pub mod icons;
#[cfg(windows)]
pub mod live_backdrop;
#[cfg(windows)]
pub mod menu_bar_controller;
#[cfg(windows)]
pub mod menu_bar_icons;
#[cfg(windows)]
pub mod menu_bar_window;
#[cfg(windows)]
pub mod menu_styler;
#[cfg(windows)]
pub mod ole_drag;
#[cfg(windows)]
pub mod probe_dwm_visual;
#[cfg(windows)]
pub mod single_instance;
#[cfg(windows)]
pub mod system_status;
#[cfg(windows)]
pub mod taskbar;
#[cfg(windows)]
pub mod tracker;
#[cfg(windows)]
pub mod wallpaper;
#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub use appbar::Win32AppBarHost;
#[cfg(windows)]
pub use comp_backdrop::HostBackdrop;
#[cfg(windows)]
pub use dcomp::DCompContext;
#[cfg(windows)]
pub use dock_capture::CaptureSource;
#[cfg(windows)]
pub use dock_glass::{GpuDockIcon, GpuDockOverlay};
#[cfg(windows)]
pub use dpi::{
    MonitorEntry, all_monitors_metrics, enable_per_monitor_v2, primary_monitor_metrics,
    system_prefers_24h_clock, system_ui_language, trim_process_working_set,
};
#[cfg(windows)]
pub use finder_fonts::Win32FontSource;
#[cfg(windows)]
pub use finder_fs::{Win32DirWatcher, Win32FileIconProvider, Win32Filesystem, local_utc_offset_secs};
#[cfg(windows)]
pub use finder_ipc::{DockIpcServer, FinderIpcServer};
#[cfg(windows)]
pub use finder_window::{
    FinderMenuAction, FinderMenuSpec, FinderWakeHandle, FinderWindow, FinderWindowEvent,
    FinderWindowHandler, WinCursor, WinModifiers, vk as finder_vk,
};
#[cfg(windows)]
pub use glass_menu::{
    AnchorPlacement, GlassBackdropContext, GlassMenuEntry, GlassMenuIcon, GlassMenuOutcome,
    show_glass_context_menu, show_glass_menu, show_glass_menu_with_scrub,
};
#[cfg(windows)]
pub use glass_panels::{PanelOutcome, PreferencesDraft};
#[cfg(windows)]
pub use hotkey::{
    EMERGENCY_HOTKEY_ID, EmergencyHotkeyGuard, SPOTLIGHT_HOTKEY_ID, SpotlightHotkeyGuard,
};
#[cfg(windows)]
pub use icons::Win32IconProvider;
#[cfg(windows)]
pub use live_backdrop::{DxgiLiveBackdrop, DxgiLiveStats, LiveCaptureStatus, WM_APP_LIVE_FRAME};
#[cfg(windows)]
pub use menu_bar_controller::{
    BarItemJob, TopBarEffect, TopBarModalJob, TopBarSessionContext, run_preferences_modal,
    run_spotlight_dialog, run_top_bar_item_session,
};
#[cfg(windows)]
pub use menu_bar_window::{BarScrubTarget, MonitorMenuBar, TopMenuBarHost};
#[cfg(windows)]
pub use menu_styler::Win32MenuStylerGuard;
#[cfg(windows)]
pub use probe_dwm_visual::run_probe_dwm_visual;
#[cfg(windows)]
pub use single_instance::SingleInstanceGuard;
#[cfg(windows)]
pub use system_status::{
    SystemStatusSnapshot, SystemStatusWorker, WindowTopSettleAnimator, open_shell_target,
    probe_monitors_window_context, query_battery_status, query_battery_status_fast,
    query_network_status, resolve_active_app,
};
#[cfg(windows)]
pub use taskbar::{TaskbarReplacementGuard, is_autostart_enabled, set_autostart_enabled};
#[cfg(windows)]
pub use tracker::{Win32WindowTracker, WinEventHookGuard};
#[cfg(windows)]
pub use wallpaper::Win32WallpaperBackdrop;
#[cfg(windows)]
pub use window::{
    ContextMenuAction, ContextMenuState, DockWakeHandle, DockWindowEvent, DockWindowHandler,
    LayeredDockWindow,
};

//! Localized full-catalog search index for Mako Settings' sidebar search bar.
//!
//! Indexes every interactive page and control using [`SettingsStrings`] directly (title,
//! hint, section, and choice labels across EN-US and PT-BR), ranked with [`shell_core::fuzzy_score`].

use shell_core::i18n::{SettingsStrings, en_us, pt_br};
use shell_core::{GlassParameter, IslandModule, ScreenCorner, fuzzy_score};

use super::clips_card::ClipsControl;
use super::defaults_page::DefaultsControl;
use super::desktop_page::{DesktopControl, DesktopPopup, DesktopSlider};
use super::glyphs::SidebarGlyph;
use super::island_page::{IslandControl, IslandPopup, IslandSlider};
use super::mission_control_page::{MissionControl, MissionPopup};
use super::windows_page::{WindowsControl, WindowsPopup, WindowsSlider};
use super::layout::{Control, Page, Popup, SliderId};

/// Maximum number of results displayed inside the sidebar search list.
pub(super) const MAX_SEARCH_RESULTS: usize = 9;

/// Single indexed setting or pane entry returned by [`search_settings`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SearchEntry {
    pub page: Page,
    pub control: Option<Control>,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub glyph: SidebarGlyph,
    pub color: u32,
}

fn page_icon(page: Page) -> (SidebarGlyph, u32) {
    super::layout::page_icon_spec(page)
}

struct IndexedItem {
    page: Page,
    control: Option<Control>,
    title: fn(&SettingsStrings) -> &'static str,
    extras: &'static [fn(&SettingsStrings) -> &'static str],
}

const INDEX: &[IndexedItem] = &[
    // General
    IndexedItem {
        page: Page::General,
        control: Some(Control::Popup(Popup::Language)),
        title: |t| t.language,
        extras: &[|t| t.language_region, |t| t.language_hint, |t| t.language_system],
    },
    IndexedItem {
        page: Page::General,
        control: Some(Control::GeneralAutostart),
        title: |t| t.general_autostart,
        extras: &[|t| t.general_startup, |t| t.general_autostart_hint],
    },
    IndexedItem {
        page: Page::General,
        control: Some(Control::GeneralReplaceTaskbar),
        title: |t| t.general_replace_taskbar,
        extras: &[|t| t.general_startup, |t| t.general_replace_taskbar_hint],
    },
    IndexedItem {
        page: Page::General,
        control: Some(Control::GeneralRunAsAdmin),
        title: |t| t.general_run_as_admin,
        extras: &[|t| t.general_startup, |t| t.general_run_as_admin_hint],
    },
    IndexedItem {
        page: Page::General,
        control: Some(Control::GeneralTools),
        title: |t| t.general_tool_control,
        extras: &[|t| t.general_startup, |t| t.general_tool_control_hint],
    },
    IndexedItem {
        page: Page::General,
        control: Some(Control::GeneralExportProfile),
        title: |t| t.general_export,
        extras: &[|t| t.general_profile, |t| t.general_profile_row, |t| t.general_profile_hint],
    },
    IndexedItem {
        page: Page::General,
        control: Some(Control::GeneralImportProfile),
        title: |t| t.general_import,
        extras: &[|t| t.general_profile, |t| t.general_profile_row, |t| t.general_profile_hint],
    },
    // Appearance
    IndexedItem {
        page: Page::Appearance,
        control: None,
        title: |t| t.appearance,
        extras: &[|t| t.light, |t| t.dark, |t| t.auto, |t| t.theme, |t| t.color],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Tint))),
        title: |t| t.tint,
        extras: &[|t| t.liquid_glass, |t| t.tint_color, |t| t.low_tint, |t| t.high_tint],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Blur))),
        title: |t| t.blur,
        extras: &[|t| t.liquid_glass, |t| t.low_blur, |t| t.high_blur],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Saturation))),
        title: |t| t.saturation,
        extras: &[|t| t.liquid_glass, |t| t.low_saturation, |t| t.high_saturation],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Refraction))),
        title: |t| t.refraction,
        extras: &[|t| t.liquid_glass, |t| t.low_refraction, |t| t.high_refraction],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Bevel))),
        title: |t| t.bevel,
        extras: &[|t| t.liquid_glass, |t| t.low_bevel, |t| t.high_bevel],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Dispersion))),
        title: |t| t.dispersion,
        extras: &[|t| t.liquid_glass, |t| t.low_dispersion, |t| t.high_dispersion],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Rim))),
        title: |t| t.rim,
        extras: &[|t| t.liquid_glass, |t| t.low_rim, |t| t.high_rim],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Slider(SliderId::Glass(GlassParameter::Shadow))),
        title: |t| t.shadow,
        extras: &[|t| t.liquid_glass, |t| t.low_shadow, |t| t.high_shadow],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::Reset),
        title: |t| t.reset,
        extras: &[|t| t.liquid_glass, |t| t.material],
    },
    IndexedItem {
        page: Page::Appearance,
        control: Some(Control::ToggleReduceMotion),
        title: |t| t.reduce_motion,
        extras: &[|t| t.motion, |t| t.reduce_motion_hint],
    },
    // Desktop & Dock
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::DockSize)),
        title: |t| t.size,
        extras: &[|t| t.dock, |t| t.small, |t| t.large],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::DockMagnification)),
        title: |t| t.magnification,
        extras: &[|t| t.dock, |t| t.off, |t| t.large],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::DockEdgeGap)),
        title: |t| t.edge_gap,
        extras: &[|t| t.dock, |t| t.position, |t| t.near, |t| t.far],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::DockEdgeLight)),
        title: |t| t.dock_edge_light,
        extras: &[
            |t| t.dock,
            |t| t.dock_edge,
            |t| t.dock_edge_around,
            |t| t.dock_edge_top_and_foot,
            |t| t.dock_edge_off,
        ],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::DockEdgeBrightness)),
        title: |t| t.dock_edge_brightness,
        extras: &[|t| t.dock, |t| t.dock_edge, |t| t.low_rim, |t| t.high_rim],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::DockEdgeWidth)),
        title: |t| t.dock_edge_width,
        extras: &[|t| t.dock, |t| t.dock_edge, |t| t.low_bevel, |t| t.high_bevel],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::DockEdgeCorners)),
        title: |t| t.dock_edge_corners,
        extras: &[|t| t.dock, |t| t.dock_edge, |t| t.dock_edge_square, |t| t.dock_edge_round],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ResetDockEdge),
        title: |t| t.dock_edge_reset,
        extras: &[|t| t.dock, |t| t.dock_edge, |t| t.reset, |t| t.dock_edge_reset_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::DockPosition)),
        title: |t| t.position,
        extras: &[|t| t.dock, |t| t.left, |t| t.bottom, |t| t.right],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::Minimize)),
        title: |t| t.minimize_using,
        extras: &[|t| t.genie_effect, |t| t.scale_effect],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::DockHide)),
        title: |t| t.hide_dock,
        extras: &[|t| t.never, |t| t.always, |t| t.when_covered],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::DockRevealDelay)),
        title: |t| t.reveal_delay,
        extras: &[|t| t.hide_dock, |t| t.instant],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::DockDisplays)),
        title: |t| t.show_dock_on,
        extras: &[|t| t.main_display, |t| t.all_displays],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::DockApps)),
        title: |t| t.show_apps_from,
        extras: &[|t| t.all_displays, |t| t.this_display],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleLaunchBounce),
        title: |t| t.animate_opening,
        extras: &[|t| t.dock],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleIndicators),
        title: |t| t.show_indicators,
        extras: &[|t| t.dock],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleRecents),
        title: |t| t.show_recents,
        extras: &[|t| t.dock],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleMinimizeIntoIcon),
        title: |t| t.minimize_into_icon,
        extras: &[|t| t.dock, |t| t.minimize],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleAppIcons),
        title: |t| t.app_icons,
        extras: &[|t| t.dock, |t| t.launcher, |t| t.window_switcher],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::RestoreCustomIcons),
        title: |t| t.custom_icons_row,
        extras: &[|t| t.dock, |t| t.custom_icons_restore_all, |t| t.custom_icons_none],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleAnimations),
        title: |t| t.window_animations,
        extras: &[|t| t.windows, |t| t.window_animations_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleTopScale),
        title: |t| t.top_scale,
        extras: &[|t| t.windows, |t| t.top_scale_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleSystemHud),
        title: |t| t.system_hud,
        extras: &[|t| t.system_overlays, |t| t.system_hud_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleMediaHud),
        title: |t| t.media_hud,
        extras: &[|t| t.system_overlays, |t| t.media_hud_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleWindowSwitcher),
        title: |t| t.window_switcher,
        extras: &[|t| t.system_overlays, |t| t.window_switcher_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleWindowTiling),
        title: |t| t.window_tiling,
        extras: &[|t| t.system_overlays, |t| t.window_tiling_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::ToggleWindowButtons),
        title: |t| t.window_buttons_left,
        extras: &[|t| t.window_buttons, |t| t.window_buttons_left_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Open(Page::WindowButtons)),
        title: |t| t.window_buttons_apps,
        extras: &[|t| t.window_buttons, |t| t.window_buttons_apps_listed],
    },
    // Launcher
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherKey),
        title: |t| t.launcher_key,
        extras: &[|t| t.launcher, |t| t.launcher_key_hint],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherIcon),
        title: |t| t.launcher_icon,
        extras: &[|t| t.launcher, |t| t.dock, |t| t.launcher_icon_hint],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::Popup(Popup::LauncherStyle)),
        title: |t| t.launcher_style,
        extras: &[
            |t| t.launcher,
            |t| t.launcher_style_classic,
            |t| t.launcher_style_bar,
            |t| t.launcher_style_sidebar,
            |t| t.launcher_style_spotlight,
            |t| t.launcher_style_tahoe,
        ],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::Popup(Popup::LauncherSize)),
        title: |t| t.launcher_size,
        extras: &[|t| t.launcher, |t| t.launcher_size_compact, |t| t.launcher_size_large],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherBlur),
        title: |t| t.launcher_blur_dynamic,
        extras: &[|t| t.launcher, |t| t.blur, |t| t.launcher_blur_dynamic_hint],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::Slider(SliderId::LauncherBlur)),
        title: |t| t.launcher_blur,
        extras: &[|t| t.launcher, |t| t.blur, |t| t.launcher_look],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherAround),
        title: |t| t.launcher_blur_around,
        extras: &[|t| t.launcher, |t| t.launcher_blur_around_hint],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherPower),
        title: |t| t.launcher_show_power,
        extras: &[|t| t.launcher],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::Popup(Popup::LauncherTab(0))),
        title: |t| t.launcher_tabs,
        extras: &[|t| t.launcher, |t| t.launcher_tab_home, |t| t.launcher_tab_files, |t| t.launcher_tab_actions],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherMostUsed),
        title: |t| t.launcher_show_most_used,
        extras: &[|t| t.launcher, |t| t.launcher_home_section],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherRecentFiles),
        title: |t| t.launcher_show_recent_files,
        extras: &[|t| t.launcher, |t| t.launcher_home_section],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ToggleLauncherColumn),
        title: |t| t.launcher_show_column,
        extras: &[|t| t.launcher, |t| t.launcher_column, |t| t.launcher_card_clock, |t| t.launcher_card_music, |t| t.launcher_card_controls, |t| t.launcher_card_upcoming, |t| t.launcher_card_levels],
    },
    IndexedItem {
        page: Page::Launcher,
        control: Some(Control::ResetLauncher),
        title: |t| t.launcher_reset_row,
        extras: &[|t| t.launcher, |t| t.reset, |t| t.launcher_reset_hint],
    },
    // Menu Bar & Spotlight
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Slider(SliderId::MenuBarRevealDelay)),
        title: |t| t.menu_bar_reveal_delay,
        extras: &[|t| t.menu_bar, |t| t.hide_menu_bar, |t| t.instant],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarStyle)),
        title: |t| t.menu_bar_style,
        extras: &[|t| t.menu_bar, |t| t.menu_bar_look, |t| t.menu_bar_clear, |t| t.menu_bar_frosted, |t| t.liquid_glass],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarShape)),
        title: |t| t.menu_bar_shape,
        extras: &[|t| t.menu_bar, |t| t.menu_bar_look, |t| t.menu_bar_attached, |t| t.menu_bar_floating],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarBackground)),
        title: |t| t.menu_bar_background,
        extras: &[|t| t.menu_bar, |t| t.menu_bar_look, |t| t.menu_bar_with_window],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Slider(SliderId::MenuBarOpacity)),
        title: |t| t.menu_bar_opacity,
        extras: &[|t| t.menu_bar, |t| t.menu_bar_look, |t| t.menu_bar_clear],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Slider(SliderId::MenuBarBlur)),
        title: |t| t.blur,
        extras: &[|t| t.menu_bar, |t| t.menu_bar_look],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarTint)),
        title: |t| t.menu_bar_tint,
        extras: &[|t| t.menu_bar, |t| t.menu_bar_look],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarTone)),
        title: |t| t.menu_bar_tone,
        extras: &[|t| t.menu_bar, |t| t.menu_bar_look, |t| t.light, |t| t.dark],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::MenuBarShow),
        title: |t| t.show_menu_bar,
        extras: &[|t| t.show_menu_bar_hint, |t| t.menu_bar_controls],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarHide)),
        title: |t| t.hide_menu_bar,
        extras: &[|t| t.in_full_screen, |t| t.never],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarDisplays)),
        title: |t| t.show_menu_bar_on,
        extras: &[|t| t.main_display, |t| t.all_displays],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarBattery)),
        title: |t| t.show_battery,
        extras: &[|t| t.battery, |t| t.automatic],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::MenuBarBatteryPercentage),
        title: |t| t.show_battery_percentage,
        extras: &[|t| t.battery],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarTray)),
        title: |t| t.system_tray,
        extras: &[|t| t.menu_bar_controls],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarClock)),
        title: |t| t.clock,
        extras: &[|t| t.clock_12, |t| t.clock_24],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::MenuBarLiveTimer),
        title: |t| t.show_live_timer,
        extras: &[|t| t.show_live_timer_hint],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::Popup(Popup::MenuBarNextEvent)),
        title: |t| t.show_next_event,
        extras: &[|t| t.event_within_2h, |t| t.event_within_15m],
    },
    IndexedItem {
        page: Page::MenuBar,
        control: Some(Control::MenuBarNowPlaying),
        title: |t| t.show_now_playing,
        extras: &[|t| t.show_now_playing_hint],
    },
    // Spotlight
    IndexedItem {
        page: Page::Spotlight,
        control: Some(Control::SpotlightHotkey),
        title: |t| t.open_spotlight,
        extras: &[|t| t.spotlight, |t| t.open_spotlight_hint, |t| t.spotlight_shortcut_section],
    },
    IndexedItem {
        page: Page::Spotlight,
        control: Some(Control::Popup(Popup::SpotlightShortcut)),
        title: |t| t.spotlight_shortcut_key,
        extras: &[|t| t.spotlight, |t| t.shortcut_alt_space, |t| t.shortcut_ctrl_space],
    },
    IndexedItem {
        page: Page::Spotlight,
        control: Some(Control::SpotlightQuickActions),
        title: |t| t.spotlight_quick_actions,
        extras: &[|t| t.spotlight, |t| t.spotlight_quick_actions_hint, |t| t.spotlight_categories],
    },
    IndexedItem {
        page: Page::Spotlight,
        control: Some(Control::SpotlightOpenWindows),
        title: |t| t.spotlight_open_windows,
        extras: &[|t| t.spotlight, |t| t.spotlight_open_windows_hint, |t| t.spotlight_categories],
    },
    IndexedItem {
        page: Page::Spotlight,
        control: Some(Control::SpotlightClipboardHistory),
        title: |t| t.spotlight_clipboard_history,
        extras: &[|t| t.spotlight, |t| t.spotlight_clipboard_history_hint, |t| t.spotlight_categories],
    },
    // Desktop
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Desktop(DesktopControl::Enabled)),
        title: |t| t.desktop_draw,
        extras: &[|t| t.desktop, |t| t.desktop_draw_hint],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Desktop(DesktopControl::ClickReveals)),
        title: |t| t.desktop_reveal,
        extras: &[|t| t.desktop, |t| t.desktop_reveal_hint],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Desktop(DesktopControl::UseStacks)),
        title: |t| t.desktop_stacks,
        extras: &[|t| t.desktop],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Popup(Popup::Desktop(DesktopPopup::Label))),
        title: |t| t.desktop_label,
        extras: &[|t| t.desktop, |t| t.desktop_view, |t| t.desktop_label_right],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Slider(SliderId::Desktop(DesktopSlider::IconSize))),
        title: |t| t.desktop_icon_size,
        extras: &[|t| t.desktop, |t| t.desktop_view],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Slider(SliderId::Desktop(DesktopSlider::Grid))),
        title: |t| t.desktop_grid,
        extras: &[|t| t.desktop, |t| t.desktop_view],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Slider(SliderId::Desktop(DesktopSlider::TextSize))),
        title: |t| t.desktop_text_size,
        extras: &[|t| t.desktop, |t| t.desktop_view],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Desktop(DesktopControl::ItemInfo)),
        title: |t| t.desktop_info,
        extras: &[|t| t.desktop, |t| t.desktop_info_hint],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Desktop(DesktopControl::IconPreview)),
        title: |t| t.desktop_preview,
        extras: &[|t| t.desktop, |t| t.desktop_preview_hint],
    },
    IndexedItem {
        page: Page::Desktop,
        control: Some(Control::Desktop(DesktopControl::ExternalDisks)),
        title: |t| t.desktop_shown,
        extras: &[|t| t.desktop, |t| t.desktop_external_disks, |t| t.desktop_hard_disks, |t| t.desktop_optical_disks, |t| t.desktop_servers],
    },
    // Wallpaper
    IndexedItem {
        page: Page::Wallpaper,
        control: Some(Control::WallpaperBrowse),
        title: |t| t.wallpaper_picture,
        extras: &[|t| t.wallpaper, |t| t.wallpaper_desktop, |t| t.wallpaper_choose],
    },
    IndexedItem {
        page: Page::Wallpaper,
        control: Some(Control::Popup(Popup::WallpaperFit)),
        title: |t| t.wallpaper_fit,
        extras: &[|t| t.wallpaper, |t| t.wallpaper_fit_fill, |t| t.wallpaper_fit_fit],
    },
    IndexedItem {
        page: Page::Wallpaper,
        control: Some(Control::WallpaperDynamic),
        title: |t| t.wallpaper_dynamic,
        extras: &[|t| t.wallpaper, |t| t.wallpaper_dynamic_section, |t| t.wallpaper_dynamic_hint],
    },
    IndexedItem {
        page: Page::Wallpaper,
        control: Some(Control::WallpaperPickLight),
        title: |t| t.wallpaper_light_row,
        extras: &[|t| t.wallpaper, |t| t.light],
    },
    IndexedItem {
        page: Page::Wallpaper,
        control: Some(Control::WallpaperPickDark),
        title: |t| t.wallpaper_dark_row,
        extras: &[|t| t.wallpaper, |t| t.dark],
    },
    // Default Apps
    IndexedItem {
        page: Page::Defaults,
        control: None,
        title: |t| t.defaults,
        extras: &[
            |t| t.defaults_file_manager,
            |t| t.defaults_activity_section,
            |t| t.defaults_media_section,
            |t| t.defaults_shell_section,
        ],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::FinderWinE)),
        title: |t| t.defaults_finder_win_e,
        extras: &[|t| t.defaults, |t| t.defaults_file_manager, |t| t.defaults_finder_win_e_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::FinderMakoFolders)),
        title: |t| t.defaults_finder_mako_folders,
        extras: &[
            |t| t.defaults,
            |t| t.defaults_file_manager,
            |t| t.defaults_finder_mako_folders_hint,
        ],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::FinderEveryApp)),
        title: |t| t.defaults_finder_every_app,
        extras: &[|t| t.defaults, |t| t.defaults_file_manager, |t| t.defaults_finder_every_app_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::FinderSystem)),
        title: |t| t.defaults_finder_system,
        extras: &[|t| t.defaults, |t| t.defaults_file_manager, |t| t.defaults_finder_system_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::ActivityShortcut)),
        title: |t| t.defaults_activity_shortcut,
        extras: &[
            |t| t.defaults,
            |t| t.defaults_activity_section,
            |t| t.defaults_activity_shortcut_hint,
        ],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::CalculatorKey)),
        title: |t| t.defaults_calculator_key,
        extras: &[
            |t| t.defaults,
            |t| t.defaults_shell_section,
            |t| t.defaults_calculator_key_hint,
        ],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::ActivitySystem)),
        title: |t| t.defaults_activity_system,
        extras: &[
            |t| t.defaults,
            |t| t.defaults_activity_section,
            |t| t.defaults_activity_system_hint,
        ],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Clips(ClipsControl::WinV)),
        title: |t| t.defaults_clips_key,
        extras: &[|t| t.defaults, |t| t.defaults_clips_section, |t| t.defaults_clips_key_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Popup(Popup::ClipsKeep)),
        title: |t| t.defaults_clips_keep,
        extras: &[|t| t.defaults, |t| t.defaults_clips_section],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Clips(ClipsControl::AcrossRestarts)),
        title: |t| t.defaults_clips_restart,
        extras: &[|t| t.defaults, |t| t.defaults_clips_section, |t| t.defaults_clips_restart_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Clips(ClipsControl::Clear)),
        title: |t| t.defaults_clips_clear,
        extras: &[|t| t.defaults, |t| t.defaults_clips_section, |t| t.defaults_clips_clear_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::MediaSystem)),
        title: |t| t.defaults_media_system,
        extras: &[
            |t| t.defaults,
            |t| t.defaults_media_section,
            |t| t.defaults_media_system_hint,
        ],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::EmojiKey)),
        title: |t| t.defaults_emoji_key,
        extras: &[|t| t.defaults, |t| t.defaults_emoji_section, |t| t.defaults_emoji_key_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::EmojiPack)),
        title: |t| t.defaults_emoji_pack,
        extras: &[|t| t.defaults, |t| t.defaults_emoji_section, |t| t.defaults_emoji_download],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::EmojiNoto)),
        title: |t| t.defaults_emoji_noto,
        extras: &[|t| t.defaults, |t| t.defaults_emoji_section, |t| t.defaults_emoji_noto_hint],
    },
    IndexedItem {
        page: Page::Defaults,
        control: Some(Control::Defaults(DefaultsControl::RestoreWindows)),
        title: |t| t.defaults_restore_windows,
        extras: &[
            |t| t.defaults,
            |t| t.defaults_reset_section,
            |t| t.defaults_restore_windows_hint,
            |t| t.defaults_restore_button,
        ],
    },
    // Island
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Enabled)),
        title: |t| t.island_show,
        extras: &[|t| t.island, |t| t.island_show_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Popup(Popup::Island(IslandPopup::Idle))),
        title: |t| t.island_idle,
        extras: &[|t| t.island, |t| t.island_idle_hidden, |t| t.island_idle_small, |t| t.island_idle_clock, |t| t.island_idle_system],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Popup(Popup::Island(IslandPopup::Hide))),
        title: |t| t.island_hide,
        extras: &[|t| t.island, |t| t.in_full_screen, |t| t.menu_bar_with_window],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Popup(Popup::Island(IslandPopup::Opening))),
        title: |t| t.island_opening,
        extras: &[|t| t.island, |t| t.island_opening_click, |t| t.island_opening_hover],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Popup(Popup::Island(IslandPopup::Display))),
        title: |t| t.island_display,
        extras: &[|t| t.island, |t| t.island_display_main, |t| t.island_display_pointer],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Popup(Popup::Island(IslandPopup::Look))),
        title: |t| t.island_material,
        extras: &[|t| t.island, |t| t.island_black, |t| t.liquid_glass],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Popup(Popup::Island(IslandPopup::Shape))),
        title: |t| t.island_shape,
        extras: &[|t| t.island, |t| t.island_notch, |t| t.island_pill],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Slider(SliderId::Island(IslandSlider::Size))),
        title: |t| t.size,
        extras: &[|t| t.island],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Slider(SliderId::Island(IslandSlider::Corners))),
        title: |t| t.island_corners,
        extras: &[|t| t.island],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Slider(SliderId::Island(IslandSlider::Bounce))),
        title: |t| t.island_bounce,
        extras: &[|t| t.island],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::CoverColor)),
        title: |t| t.island_cover_color,
        extras: &[|t| t.island, |t| t.island_cover_color_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Shows(IslandModule::Music))),
        title: |t| t.island_music,
        extras: &[|t| t.island, |t| t.island_music_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Lyrics)),
        title: |t| t.island_lyrics,
        extras: &[|t| t.island, |t| t.island_music, |t| t.island_lyrics_about],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::LyricsSmall)),
        title: |t| t.island_lyrics_small,
        extras: &[|t| t.island, |t| t.island_lyrics, |t| t.island_lyrics_small_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Shows(IslandModule::Notices))),
        title: |t| t.island_notices,
        extras: &[|t| t.island, |t| t.island_notices_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Shows(IslandModule::Levels))),
        title: |t| t.island_levels,
        extras: &[|t| t.island, |t| t.island_levels_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Shows(IslandModule::Timers))),
        title: |t| t.island_timers,
        extras: &[|t| t.island, |t| t.island_timers_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Shows(IslandModule::Clipboard))),
        title: |t| t.island_clipboard,
        extras: &[|t| t.island, |t| t.island_clipboard_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Shows(IslandModule::Files))),
        title: |t| t.island_files,
        extras: &[|t| t.island, |t| t.island_files_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::Shows(IslandModule::System))),
        title: |t| t.island_system,
        extras: &[|t| t.island, |t| t.island_system_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::OverFullScreen)),
        title: |t| t.island_over_full_screen,
        extras: &[|t| t.island, |t| t.island_over_full_screen_hint],
    },
    IndexedItem {
        page: Page::Island,
        control: Some(Control::Island(IslandControl::AllowNotices)),
        title: |t| t.island_allow,
        extras: &[|t| t.island, |t| t.island_allow_hint, |t| t.notifications],
    },
    // Desktop & Dock → Windows
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Windows(WindowsControl::CenterNew)),
        title: |t| t.windows_center_new,
        extras: &[|t| t.windows_new_section, |t| t.windows_center_new_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::Windows(WindowsPopup::Size))),
        title: |t| t.windows_size,
        extras: &[|t| t.windows_new_section, |t| t.windows_size_app, |t| t.windows_size_mako],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Slider(SliderId::Windows(WindowsSlider::SizePercent))),
        title: |t| t.windows_size_percent,
        extras: &[|t| t.windows_new_section, |t| t.windows_size_mako],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Windows(WindowsControl::CenterMaximized)),
        title: |t| t.windows_center_maximized,
        extras: &[|t| t.windows_new_section, |t| t.windows_center_maximized_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Windows(WindowsControl::OneApp)),
        title: |t| t.windows_one_app,
        extras: &[|t| t.windows_new_section, |t| t.windows_one_app_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Windows(WindowsControl::OneAppDockOnly)),
        title: |t| t.windows_one_app_dock,
        extras: &[|t| t.windows_new_section, |t| t.windows_one_app_dock_hint, |t| t.dock],
    },
    // Desktop & Dock → Mission Control and Hot Corners
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Mission(MissionControl::GroupByApp)),
        title: |t| t.mission_control_group,
        extras: &[|t| t.mission_control, |t| t.mission_control_group_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::Mission(MissionPopup::Keys))),
        title: |t| t.mission_control_keys,
        extras: &[
            |t| t.mission_control,
            |t| t.mission_control_keys_hint,
            |t| t.hot_corner_app_windows,
        ],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Mission(MissionControl::WinTab)),
        title: |t| t.mission_control_win_tab,
        extras: &[|t| t.mission_control, |t| t.mission_control_win_tab_hint],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::Mission(MissionPopup::Corner(ScreenCorner::TopLeft)))),
        title: |t| t.hot_corner_top_left,
        extras: &[
            |t| t.hot_corners,
            |t| t.mission_control,
            |t| t.hot_corner_app_windows,
            |t| t.hot_corner_desktop,
            |t| t.hot_corner_notification_center,
            |t| t.hot_corner_lock_screen,
        ],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::Mission(MissionPopup::Corner(ScreenCorner::TopRight)))),
        title: |t| t.hot_corner_top_right,
        extras: &[
            |t| t.hot_corners,
            |t| t.mission_control,
            |t| t.hot_corner_app_windows,
            |t| t.hot_corner_desktop,
            |t| t.hot_corner_notification_center,
            |t| t.hot_corner_lock_screen,
        ],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::Mission(MissionPopup::Corner(ScreenCorner::BottomLeft)))),
        title: |t| t.hot_corner_bottom_left,
        extras: &[
            |t| t.hot_corners,
            |t| t.mission_control,
            |t| t.hot_corner_app_windows,
            |t| t.hot_corner_desktop,
            |t| t.hot_corner_notification_center,
            |t| t.hot_corner_lock_screen,
        ],
    },
    IndexedItem {
        page: Page::DesktopDock,
        control: Some(Control::Popup(Popup::Mission(MissionPopup::Corner(ScreenCorner::BottomRight)))),
        title: |t| t.hot_corner_bottom_right,
        extras: &[
            |t| t.hot_corners,
            |t| t.mission_control,
            |t| t.hot_corner_app_windows,
            |t| t.hot_corner_desktop,
            |t| t.hot_corner_notification_center,
            |t| t.hot_corner_lock_screen,
        ],
    },
];

/// Returns up to [`MAX_SEARCH_RESULTS`] ranked Settings matches for `query`.
pub(super) fn search_settings(query: &str, t: &'static SettingsStrings) -> Vec<SearchEntry> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let all_langs: [&SettingsStrings; 2] = [&en_us::SETTINGS, &pt_br::SETTINGS];
    let mut scored: Vec<(i32, usize, SearchEntry)> = Vec::new();

    for (idx, item) in INDEX.iter().enumerate() {
        let title = (item.title)(t);
        let subtitle = item.page.title(t);
        let mut best: Option<i32> = None;

        // Primary language gets top ranking; secondary languages still match cleanly so users
        // can search e.g. "genie" or "clipboard" regardless of active UI language.
        let mut consider = |score: Option<i32>, offset: i32| {
            if let Some(s) = score {
                let adj = s + offset;
                best = Some(best.map_or(adj, |cur| cur.max(adj)));
            }
        };

        consider(fuzzy_score(trimmed, title), 240);
        consider(fuzzy_score(trimmed, subtitle), -220);
        for extra in item.extras {
            consider(fuzzy_score(trimmed, extra(t)), -60);
        }
        for lang_tbl in all_langs {
            consider(fuzzy_score(trimmed, (item.title)(lang_tbl)), 80);
            consider(fuzzy_score(trimmed, item.page.title(lang_tbl)), -300);
            for extra in item.extras {
                consider(fuzzy_score(trimmed, extra(lang_tbl)), -140);
            }
        }

        if let Some(score) = best {
            let (glyph, color) = page_icon(item.page);
            scored.push((
                score,
                idx,
                SearchEntry {
                    page: item.page,
                    control: item.control,
                    title,
                    subtitle,
                    glyph,
                    color,
                },
            ));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(MAX_SEARCH_RESULTS)
        .map(|(_, _, entry)| entry)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_finds_controls_across_en_and_pt_catalogs() {
        assert!(search_settings("", &en_us::SETTINGS).is_empty());
        assert!(search_settings("   ", &en_us::SETTINGS).is_empty());

        let genie = search_settings("genie", &en_us::SETTINGS);
        assert_eq!(genie[0].page, Page::DesktopDock);
        assert_eq!(genie[0].control, Some(Control::Popup(Popup::Minimize)));

        // What is called just that comes first, and the other is there.
        let clips = search_settings("clipboard", &en_us::SETTINGS);
        assert_eq!(clips[0].page, Page::Island);
        assert!(clips.iter().any(|found| found.page == Page::Spotlight));

        let clip = search_settings("clipboard history", &en_us::SETTINGS);
        assert_eq!(clip[0].page, Page::Spotlight);
        assert_eq!(clip[0].control, Some(Control::SpotlightClipboardHistory));

        let wall = search_settings("wallpaper", &en_us::SETTINGS);
        assert_eq!(wall[0].page, Page::Wallpaper);

        let idioma = search_settings("idioma", &pt_br::SETTINGS);
        assert_eq!(idioma[0].page, Page::General);
        assert_eq!(idioma[0].control, Some(Control::Popup(Popup::Language)));

        let musica = search_settings("música", &pt_br::SETTINGS);
        assert!(musica.iter().any(|e| e.control == Some(Control::ToggleMediaHud)));

        let win_e = search_settings("win+e", &en_us::SETTINGS);
        assert_eq!(win_e[0].page, Page::Defaults);
        assert_eq!(
            win_e[0].control,
            Some(Control::Defaults(DefaultsControl::FinderWinE))
        );

        let taskmgr = search_settings("task manager", &en_us::SETTINGS);
        assert!(taskmgr.iter().any(|e| {
            e.page == Page::Defaults
                && e.control == Some(Control::Defaults(DefaultsControl::ActivitySystem))
        }));

        let pt_defaults = search_settings("apps padrão", &pt_br::SETTINGS);
        assert_eq!(pt_defaults[0].page, Page::Defaults);

        let pt_taskmgr = search_settings("gerenciador de tarefas", &pt_br::SETTINGS);
        assert!(pt_taskmgr.iter().any(|e| e.page == Page::Defaults));

        assert!(search_settings("zzzz_no_match_999", &en_us::SETTINGS).is_empty());
    }
}

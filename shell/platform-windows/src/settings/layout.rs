use mako_chrome::{TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout};
use shell_core::i18n::SettingsStrings;
use shell_core::{
    AccentColor, AppExe, Appearance, BatteryDisplayMode, DockAppsScope, DockDisplays, DockEdge,
    DockEdgeLight, DockHideMode, DockPosition, DockPreferences, GlassMode, GlassParameter, GlassPreset, InterfaceTheme,
    LAUNCHER_PLACES, Language, LanguagePreference, LauncherCard, LauncherSize, LauncherStyle, LauncherTab,
    MenuBarBackground, MenuBarEventMode, MenuBarHideMode, MenuBarShape, MenuBarStyle, MenuBarTone, SpotlightHotkey,
    TrayDisplayMode, WallpaperFit,
};
use mako_ui::widgets::toolbar::ToolbarMetrics;
use shell_ui::RectF;

use super::clips_card::ClipsControl;
use super::defaults_page::{self, DefaultsControl, EmojiPack};
use super::desktop_page::{self, DesktopControl, DesktopPopup, DesktopSlider};
use super::island_page::{self, IslandControl, IslandPopup, IslandSlider};
use super::mission_control_page::{self, MissionControl, MissionPopup};
use super::windows_page::{self, WindowsControl, WindowsPopup, WindowsSlider};
use super::glyphs::SidebarGlyph;

/// The panes Settings can show (shared with `shell-core` and `shell-ipc` for deep linking).
pub(super) use shell_core::SettingsPage as Page;

/// A slider: one of the Liquid Glass parameters, one of the Dock's sizes, how far from its edge it
/// floats, how long a hidden
/// Dock waits at its edge, or how blurred the launcher's glass is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SliderId {
    Glass(GlassParameter),
    DockSize,
    DockMagnification,
    DockEdgeGap,
    DockRevealDelay,
    /// The light on the edge of the Dock's glass: how bright, and how wide its line.
    DockEdgeBrightness,
    DockEdgeWidth,
    /// How round the Dock's corners are.
    DockEdgeCorners,
    LauncherBlur,
    /// How long a hidden menu bar waits for the pointer at the top of the display.
    MenuBarRevealDelay,
    /// How much of its colour the menu bar has over what is behind it.
    MenuBarOpacity,
    /// How far the menu bar blurs what is behind it.
    MenuBarBlur,
    /// One of Settings → Desktop.
    Desktop(DesktopSlider),
    /// One of Settings → Island.
    Island(IslandSlider),
    /// Desktop & Dock → Windows.
    Windows(WindowsSlider),
}

/// The steps of `SliderId::DockRevealDelay`, in milliseconds (also one arrow key press).
const REVEAL_DELAY_STEP_MS: f32 = 25.0;

fn reveal_delay_at(fraction: f32) -> u32 {
    let ms = fraction * DockPreferences::MAX_REVEAL_DELAY_MS as f32;
    ((ms / REVEAL_DELAY_STEP_MS).round() * REVEAL_DELAY_STEP_MS) as u32
}

fn reveal_delay_text(ms: u32, t: &SettingsStrings) -> String {
    if ms == 0 { t.instant.to_string() } else { format!("{ms} ms") }
}

impl SliderId {
    pub fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Glass(parameter) => parameter.label(t),
            Self::DockSize => t.size,
            Self::DockMagnification => t.magnification,
            Self::DockEdgeGap => t.edge_gap,
            Self::DockRevealDelay => t.reveal_delay,
            Self::DockEdgeBrightness => t.dock_edge_brightness,
            Self::DockEdgeWidth => t.dock_edge_width,
            Self::DockEdgeCorners => t.dock_edge_corners,
            Self::LauncherBlur => t.launcher_blur,
            Self::MenuBarRevealDelay => t.menu_bar_reveal_delay,
            Self::MenuBarOpacity => t.menu_bar_opacity,
            Self::MenuBarBlur => t.blur,
            Self::Desktop(slider) => slider.label(t),
            Self::Island(slider) => slider.label(t),
            Self::Windows(slider) => slider.label(t),
        }
    }

    /// Whether the slider changes anything with the other settings as they are (it is drawn
    /// dimmed otherwise, and still moves).
    pub fn matters(self, appearance: &Appearance) -> bool {
        match self {
            // Only a Dock that hides comes back from its edge.
            Self::DockRevealDelay => appearance.dock.hide_mode != DockHideMode::Never,
            // An edge with no light has none to set.
            Self::DockEdgeBrightness | Self::DockEdgeWidth => {
                appearance.dock.edge.light != DockEdgeLight::Off
            }
            // Moved, it is the one that counts again.
            Self::LauncherBlur => !appearance.launcher.blur_dynamic,
            Self::MenuBarRevealDelay => {
                let bar = &appearance.menu_bar;
                bar.enabled && bar.hide_mode() != MenuBarHideMode::Never
            }
            Self::MenuBarOpacity | Self::MenuBarBlur => bar_has_background(appearance),
            Self::Desktop(_) => appearance.desktop.enabled,
            Self::Island(_) => appearance.island.enabled,
            Self::Windows(slider) => slider.matters(&appearance.windows),
            _ => true,
        }
    }

    /// Where the knob sits, 0..=1.
    pub fn fraction(self, appearance: &Appearance, os_dark: bool) -> f32 {
        let dock = appearance.dock;
        match self {
            Self::Glass(parameter) => {
                parameter.fraction(appearance.glass, appearance.glass_mode(os_dark))
            }
            Self::DockSize => {
                (dock.icon_size - DockPreferences::MIN_ICON_SIZE)
                    / (DockPreferences::MAX_ICON_SIZE - DockPreferences::MIN_ICON_SIZE)
            }
            Self::DockMagnification => {
                (dock.magnification - DockPreferences::MIN_MAGNIFICATION)
                    / (DockPreferences::MAX_MAGNIFICATION - DockPreferences::MIN_MAGNIFICATION)
            }
            Self::DockEdgeGap => dock.edge_gap / DockPreferences::MAX_EDGE_GAP,
            Self::DockEdgeBrightness => dock.edge.brightness / DockEdge::MAX_BRIGHTNESS,
            Self::DockEdgeWidth => {
                (dock.edge.width - DockEdge::MIN_WIDTH) / (DockEdge::MAX_WIDTH - DockEdge::MIN_WIDTH)
            }
            Self::DockEdgeCorners => dock.edge.corner,
            Self::DockRevealDelay => {
                dock.reveal_delay_ms as f32 / DockPreferences::MAX_REVEAL_DELAY_MS as f32
            }
            Self::LauncherBlur => appearance.launcher.blur,
            Self::MenuBarRevealDelay => {
                appearance.menu_bar.reveal_delay_ms as f32 / DockPreferences::MAX_REVEAL_DELAY_MS as f32
            }
            Self::MenuBarOpacity => appearance.menu_bar.look.opacity(),
            Self::MenuBarBlur => appearance.menu_bar.look.blur(),
            Self::Desktop(slider) => slider.fraction(&appearance.desktop),
            Self::Island(slider) => slider.fraction(&appearance.island),
            Self::Windows(slider) => slider.fraction(&appearance.windows),
        }
        .clamp(0.0, 1.0)
    }

    pub fn set_fraction(self, appearance: &mut Appearance, fraction: f32) {
        let fraction = fraction.clamp(0.0, 1.0);
        let dock = &mut appearance.dock;
        match self {
            Self::Glass(parameter) => parameter.set_fraction(&mut appearance.glass, fraction),
            Self::Desktop(slider) => slider.set_fraction(&mut appearance.desktop, fraction),
            Self::Island(slider) => slider.set_fraction(&mut appearance.island, fraction),
            Self::Windows(slider) => slider.set_fraction(&mut appearance.windows, fraction),
            // Whole points, as the macOS slider steps.
            Self::DockSize => {
                dock.icon_size = (DockPreferences::MIN_ICON_SIZE
                    + fraction * (DockPreferences::MAX_ICON_SIZE - DockPreferences::MIN_ICON_SIZE))
                    .round();
            }
            Self::DockMagnification => {
                let range = DockPreferences::MAX_MAGNIFICATION - DockPreferences::MIN_MAGNIFICATION;
                dock.magnification =
                    ((DockPreferences::MIN_MAGNIFICATION + fraction * range) * 100.0).round()
                        / 100.0;
            }
            Self::DockEdgeGap => {
                dock.edge_gap = (fraction * DockPreferences::MAX_EDGE_GAP).round();
            }
            Self::DockRevealDelay => dock.reveal_delay_ms = reveal_delay_at(fraction),
            Self::DockEdgeBrightness => {
                dock.edge.brightness = (fraction * DockEdge::MAX_BRIGHTNESS * 100.0).round() / 100.0;
            }
            // In tenths of a point.
            Self::DockEdgeWidth => {
                let range = DockEdge::MAX_WIDTH - DockEdge::MIN_WIDTH;
                dock.edge.width = ((DockEdge::MIN_WIDTH + fraction * range) * 10.0).round() / 10.0;
            }
            Self::DockEdgeCorners => dock.edge.corner = (fraction * 100.0).round() / 100.0,
            Self::MenuBarRevealDelay => {
                appearance.menu_bar.reveal_delay_ms = reveal_delay_at(fraction);
            }
            Self::LauncherBlur => {
                appearance.launcher.blur_dynamic = false;
                appearance.launcher.blur = (fraction * 100.0).round() / 100.0;
            }
            Self::MenuBarOpacity => appearance.menu_bar.look.set_opacity(fraction),
            Self::MenuBarBlur => appearance.menu_bar.look.set_blur(fraction),
        }
    }

    /// What the two ends of the track mean, written under them as macOS does.
    pub const fn captions(self, t: &SettingsStrings) -> (&'static str, &'static str) {
        match self {
            Self::Glass(GlassParameter::Tint) => (t.low_tint, t.high_tint),
            Self::Glass(GlassParameter::Blur) => (t.low_blur, t.high_blur),
            Self::Glass(GlassParameter::Saturation) => (t.low_saturation, t.high_saturation),
            Self::Glass(GlassParameter::Refraction) => (t.low_refraction, t.high_refraction),
            Self::Glass(GlassParameter::Bevel) => (t.low_bevel, t.high_bevel),
            Self::Glass(GlassParameter::Dispersion) => (t.low_dispersion, t.high_dispersion),
            Self::Glass(GlassParameter::Rim) => (t.low_rim, t.high_rim),
            Self::Glass(GlassParameter::Shadow) => (t.low_shadow, t.high_shadow),
            Self::DockSize => (t.small, t.large),
            Self::DockMagnification => (t.off, t.large),
            Self::DockEdgeGap => (t.near, t.far),
            Self::DockEdgeBrightness => (t.low_rim, t.high_rim),
            Self::DockEdgeWidth => (t.low_bevel, t.high_bevel),
            Self::DockEdgeCorners => (t.dock_edge_square, t.dock_edge_round),
            Self::DockRevealDelay | Self::MenuBarRevealDelay => (t.instant, "1 s"),
            Self::LauncherBlur | Self::MenuBarBlur => (t.low_blur, t.high_blur),
            Self::MenuBarOpacity => (t.menu_bar_low_opacity, t.menu_bar_high_opacity),
            Self::Desktop(slider) => slider.captions(t),
            Self::Island(slider) => slider.captions(t),
            Self::Windows(slider) => slider.captions(t),
        }
    }

    /// The value shown at the end of the row.
    pub fn value_text(self, appearance: &Appearance, os_dark: bool, t: &SettingsStrings) -> String {
        match self {
            Self::Glass(parameter) => {
                let value = parameter.value(appearance.glass, appearance.glass_mode(os_dark));
                match parameter {
                    GlassParameter::Bevel => format!("{value:.0}"),
                    GlassParameter::Blur => format!("{value:.2}"),
                    _ => format!("{:.0}%", value * 100.0),
                }
            }
            Self::DockSize => format!("{:.0} pt", appearance.dock.icon_size),
            Self::DockMagnification if !appearance.dock.magnifies() => t.off.to_string(),
            Self::DockMagnification => format!("{:.2}\u{d7}", appearance.dock.magnification),
            Self::DockEdgeGap => format!("{:.0} pt", appearance.dock.edge_gap),
            Self::DockEdgeBrightness => format!("{:.0}%", appearance.dock.edge.brightness * 100.0),
            Self::DockEdgeWidth => format!("{:.1} pt", appearance.dock.edge.width),
            Self::DockEdgeCorners => format!("{:.0}%", appearance.dock.edge.corner * 100.0),
            Self::DockRevealDelay => reveal_delay_text(appearance.dock.reveal_delay_ms, t),
            Self::MenuBarRevealDelay => reveal_delay_text(appearance.menu_bar.reveal_delay_ms, t),
            Self::LauncherBlur if appearance.launcher.blur_dynamic => {
                t.launcher_blur_auto.to_string()
            }
            Self::LauncherBlur => format!("{:.0}%", appearance.launcher.blur * 100.0),
            Self::MenuBarOpacity | Self::MenuBarBlur => {
                format!("{:.0}%", self.fraction(appearance, os_dark) * 100.0)
            }
            Self::Desktop(slider) => slider.value_text(&appearance.desktop),
            Self::Island(slider) => slider.value_text(&appearance.island),
            Self::Windows(slider) => slider.value_text(&appearance.windows),
        }
    }
}

/// Whether the menu bar shows, and has something behind its text to set.
fn bar_has_background(appearance: &Appearance) -> bool {
    appearance.menu_bar.enabled && appearance.menu_bar.look.style != MenuBarStyle::Clear
}

/// How windows minimize into the Dock.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum MinimizeEffect {
    Genie,
    Scale,
}

/// macOS options Mako does not have yet: drawn (dimmed) so the pane reads complete, never
/// interactive.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Unavailable {
    TitleBarZoom,
    TitleBarMinimize,
}

impl Unavailable {
    /// What Mako does today, shown as the (fixed) choice.
    pub const fn is_on(self) -> bool {
        matches!(self, Self::TitleBarZoom)
    }
}

/// A row whose choices are in the list its pop-up button opens.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Popup {
    DockPosition,
    Minimize,
    TitleBarDoubleClick,
    DockHide,
    DockDisplays,
    DockApps,
    DockEdgeLight,
    MenuBarHide,
    MenuBarDisplays,
    MenuBarStyle,
    MenuBarShape,
    MenuBarBackground,
    MenuBarTint,
    MenuBarTone,
    MenuBarBattery,
    MenuBarTray,
    MenuBarClock,
    MenuBarNextEvent,
    SpotlightShortcut,
    WallpaperFit,
    Language,
    LauncherStyle,
    LauncherSize,
    /// What one of the launcher's tab places holds, by its number from 0.
    LauncherTab(u8),
    /// What one of the launcher's card places holds, by its number from 0.
    LauncherCard(u8),
    /// One of Settings → Desktop.
    Desktop(DesktopPopup),
    /// One of Settings → Island.
    Island(IslandPopup),
    /// Default Apps → Clipboard: for how long a copy is kept.
    ClipsKeep,
    /// Desktop & Dock → Mission Control's keys, or what a hot corner does.
    Mission(MissionPopup),
    /// Desktop & Dock → Windows: the size of new windows.
    Windows(WindowsPopup),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Control {
    Interface(InterfaceTheme),
    Accent(AccentColor),
    Mode(GlassMode),
    Tint(AccentColor),
    Preset(GlassPreset),
    Reset,
    Slider(SliderId),
    ToggleAnimations,
    ToggleTopScale,
    /// Appearance → `Reduce motion`.
    ToggleReduceMotion,
    /// Desktop & Dock → `Volume & brightness HUD`.
    ToggleSystemHud,
    /// Desktop & Dock → `Now Playing HUD`.
    ToggleMediaHud,
    /// Desktop & Dock → `Window Switcher (Alt+Tab)`.
    ToggleWindowSwitcher,
    /// Desktop & Dock → `Window tiling shortcuts`.
    ToggleWindowTiling,
    /// Mako's traffic lights on other apps' windows.
    ToggleWindowButtons,
    /// Whether one app gets them.
    WindowButtonsIn(AppExe),
    /// A row that opens a page of its own.
    Open(Page),
    /// The button that opens a row's list. The choices in it are controls of their own.
    Popup(Popup),
    Minimize(MinimizeEffect),
    ToggleLaunchBounce,
    ToggleIndicators,
    /// Desktop & Dock → `Show suggested and recent apps in Dock`.
    ToggleRecents,
    /// `Minimize windows into application icon`.
    ToggleMinimizeIntoIcon,
    /// Desktop & Dock: Mako's own icons for other apps.
    ToggleAppIcons,
    Unavailable(Unavailable),
    /// `Position on screen`: Left, Bottom, or Right.
    DockPosition(DockPosition),
    /// `Automatically hide the Dock` (macOS: "Automatically hide and show the Dock").
    DockHide(DockHideMode),
    /// `Show Dock on`: the main display or every display.
    DockDisplays(DockDisplays),
    /// `Show apps from`: what each display's Dock lists.
    DockApps(DockAppsScope),
    /// `Light along the edge`: where light falls on the edge of the Dock's glass.
    DockEdgeLight(DockEdgeLight),
    /// The edge of the Dock's glass as it came.
    ResetDockEdge,
    /// Menu Bar → `Show menu bar`.
    MenuBarShow,
    /// Menu Bar → `Automatically hide the menu bar`.
    MenuBarHide(MenuBarHideMode),
    /// Menu Bar → `Show menu bar on`: every display (`true`) or the main one.
    MenuBarDisplays(bool),
    /// Menu Bar → Appearance: what it is made of.
    MenuBarStyle(MenuBarStyle),
    /// Attached to the top, or floating.
    MenuBarShape(MenuBarShape),
    /// When what it is made of shows.
    MenuBarBackground(MenuBarBackground),
    /// Its colour: the Dock's (`None`) or its own.
    MenuBarTint(Option<AccentColor>),
    /// Light, dark, or as the rest of Mako.
    MenuBarTone(MenuBarTone),
    /// Menu Bar → `Show battery`.
    MenuBarBattery(BatteryDisplayMode),
    /// Menu Bar → `Show battery percentage`.
    MenuBarBatteryPercentage,
    /// Menu Bar → `System tray`.
    MenuBarTray(TrayDisplayMode),
    /// Menu Bar → `Clock`: Windows' own format (`None`), or 24-hour (`Some(true)`) / 12-hour.
    MenuBarClock(Option<bool>),
    /// Menu Bar → `Show active timer` live countdown pill.
    MenuBarLiveTimer,
    /// Menu Bar → `Show next event` lookahead mode.
    MenuBarNextEvent(MenuBarEventMode),
    /// Menu Bar → `Show Now Playing` compact media pill.
    MenuBarNowPlaying,
    /// General → the language all of Mako speaks.
    Language(LanguagePreference),
    /// General → `Start Mako at login`.
    GeneralAutostart,
    /// General → `Replace Windows taskbar`.
    GeneralReplaceTaskbar,
    GeneralRunAsAdmin,
    GeneralTools,
    /// General → `Export…` glass & settings profile.
    GeneralExportProfile,
    /// General → `Import…` glass & settings profile.
    GeneralImportProfile,
    /// Spotlight → open with global keyboard shortcut.
    SpotlightHotkey,
    /// Spotlight → chosen global shortcut key combination.
    SpotlightShortcut(SpotlightHotkey),
    /// Spotlight → quick actions, timers, alarms and Calendar search.
    SpotlightQuickActions,
    /// Spotlight → open windows search.
    SpotlightOpenWindows,
    /// Spotlight → in-memory clipboard history.
    SpotlightClipboardHistory,
    /// Wallpaper → choose desktop wallpaper image.
    WallpaperBrowse,
    /// Wallpaper → fit mode choice.
    WallpaperFit(WallpaperFit),
    /// Wallpaper → switch wallpaper automatically with Light & Dark appearance.
    WallpaperDynamic,
    /// Wallpaper → choose Light appearance wallpaper.
    WallpaperPickLight,
    /// Wallpaper → choose Dark appearance wallpaper.
    WallpaperPickDark,
    /// Launcher → `Open the launcher with the Windows key`.
    ToggleLauncherKey,
    /// Launcher: its icon in the Dock.
    ToggleLauncherIcon,
    /// Launcher → how large it opens.
    LauncherStyle(LauncherStyle),
    LauncherSize(LauncherSize),
    /// Launcher → `Dynamic blur`.
    ToggleLauncherBlur,
    /// Launcher → `Blur the rest of the display`.
    ToggleLauncherAround,
    /// Launcher → `Show the power button`.
    ToggleLauncherPower,
    /// Launcher → what a tab place holds.
    LauncherTab(u8, Option<LauncherTab>),
    /// Launcher → `Show most used apps`.
    ToggleLauncherMostUsed,
    /// Launcher → `Show recent files`.
    ToggleLauncherRecentFiles,
    /// Launcher → `Show the side column`.
    ToggleLauncherColumn,
    /// Launcher → what a card place holds.
    LauncherCard(u8, Option<LauncherCard>),
    /// Launcher → back to how it came.
    ResetLauncher,
    /// Desktop & Dock → `Custom app icons` → every app gets its own icon back.
    RestoreCustomIcons,
    /// Settings → Desktop.
    Desktop(DesktopControl),
    /// Settings → Default Apps.
    Defaults(DefaultsControl),
    /// Default Apps → Clipboard.
    Clips(ClipsControl),
    /// Settings → Island.
    Island(IslandControl),
    /// Desktop & Dock → Mission Control and Hot Corners.
    Mission(MissionControl),
    /// Desktop & Dock → Windows.
    Windows(WindowsControl),
}

/// The halves of the toolbar's `< >` pill: page history, as in macOS System Settings.
pub(super) use mako_ui::widgets::chrome::NavButton;

/// OS/shell-level General & Wallpaper pane state held outside `Appearance`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct GeneralState {
    pub autostart: bool,
    pub replace_taskbar: bool,
    pub run_as_admin: bool,
    /// `mako-ctl` is answered.
    pub tool_control: bool,
    /// Whether this account can be an administrator's at all.
    pub may_be_admin: bool,
    pub recovery_ready: bool,
    pub wallpaper_fit: WallpaperFit,
    pub dynamic_wallpaper: bool,
    /// Whether Mako Finder is registered in `HKCU\Software\Classes\Folder\shell\open\command`.
    pub finder_system_default: bool,
    /// Whether Mako Activity Monitor is registered as IFEO `Debugger` for `taskmgr.exe`.
    pub activity_system_default: bool,
    /// Whether Mako Media is registered in `HKCU` for Open With and Windows Default Apps.
    pub media_system_default: bool,
    /// Whether `mako-finder.exe` exists next to this executable.
    pub finder_available: bool,
    /// Whether `mako-activity.exe` exists next to this executable.
    pub activity_available: bool,
    /// Whether `mako-media.exe` exists next to this executable.
    pub media_available: bool,
    /// Google's emojis on this PC.
    pub emoji_pack: EmojiPack,
}

impl Control {
    /// A switch's state, `(on, dimmed)`: `None` for controls that are not switches.
    #[cfg(test)]
    pub fn toggle_state(self, appearance: &Appearance) -> Option<(bool, bool)> {
        self.toggle_state_with(appearance, GeneralState::default())
    }

    /// A switch's state, `(on, dimmed)`, including OS/shell General switches.
    pub fn toggle_state_with(
        self,
        appearance: &Appearance,
        general: GeneralState,
    ) -> Option<(bool, bool)> {
        let anims = appearance.animations;
        let dock = appearance.dock;
        let bar = appearance.menu_bar;
        let launcher = appearance.launcher;
        Some(match self {
            Self::GeneralAutostart => (general.autostart, false),
            Self::GeneralReplaceTaskbar => (general.replace_taskbar, false),
            Self::GeneralRunAsAdmin => (general.run_as_admin, !general.may_be_admin),
            Self::GeneralTools => (general.tool_control, false),
            Self::ToggleAnimations => (anims.enabled, false),
            Self::ToggleReduceMotion => (appearance.reduce_motion, false),
            Self::MenuBarShow => (bar.enabled, false),
            // Only a bar that shows its battery can print the percentage beside it.
            Self::MenuBarBatteryPercentage => (
                bar.show_battery_percentage,
                !bar.enabled || bar.show_battery == BatteryDisplayMode::Never,
            ),
            Self::MenuBarLiveTimer => (bar.show_live_timer, !bar.enabled),
            Self::MenuBarNowPlaying => (bar.show_now_playing, !bar.enabled),
            Self::SpotlightHotkey => (bar.search_hotkey_enabled, false),
            Self::SpotlightQuickActions => (bar.spotlight_quick_actions, false),
            Self::SpotlightOpenWindows => (bar.spotlight_open_windows, false),
            Self::SpotlightClipboardHistory => (bar.spotlight_clipboard_history, false),
            Self::WallpaperDynamic => (general.dynamic_wallpaper, false),
            Self::ToggleTopScale => (anims.top_scale_transitions, !anims.enabled),
            Self::ToggleSystemHud => (dock.show_system_hud, false),
            Self::ToggleMediaHud => (dock.show_media_hud, false),
            Self::ToggleWindowSwitcher => (dock.show_window_switcher, false),
            Self::ToggleLauncherKey => (dock.launcher_key, false),
            Self::ToggleLauncherIcon => (dock.launcher_icon, false),
            Self::ToggleLauncherBlur => (launcher.blur_dynamic, false),
            Self::ToggleLauncherAround => (launcher.blur_around, false),
            Self::ToggleLauncherPower => (launcher.show_power, launcher.style.floats()),
            // Both are on the first tab, when it is there.
            Self::ToggleLauncherMostUsed => {
                (launcher.show_most_used, launcher.style.floats() || !launcher.has_tab(LauncherTab::Home))
            }
            Self::ToggleLauncherRecentFiles => {
                (launcher.show_recent_files, launcher.style.floats() || !launcher.has_tab(LauncherTab::Home))
            }
            Self::ToggleLauncherColumn => (launcher.show_column, launcher.style.floats()),
            Self::ToggleWindowTiling => (dock.show_window_tiling, false),
            Self::ToggleWindowButtons => (appearance.window_buttons.on_the_left, false),
            Self::WindowButtonsIn(app) => (
                !appearance.window_buttons.left_out.contains(app),
                !appearance.window_buttons.on_the_left,
            ),
            Self::ToggleLaunchBounce => (dock.animate_launch, false),
            Self::ToggleIndicators => (dock.show_indicators, false),
            Self::ToggleRecents => (dock.show_recents, false),
            Self::ToggleMinimizeIntoIcon => (dock.minimize_into_app_icon, false),
            Self::ToggleAppIcons => (dock.app_icons, false),
            Self::Desktop(control) => return control.toggle_state(&appearance.desktop),
            Self::Defaults(control) => {
                return control.toggle_state(&appearance.defaults, general);
            }
            Self::Clips(control) => return control.toggle_state(&appearance.clipboard),
            Self::Island(control) => return control.toggle_state(&appearance.island),
            Self::Mission(control) => return control.toggle_state(&appearance.mission_control),
            Self::Windows(control) => return control.toggle_state(&appearance.windows),
            _ => return None,
        })
    }

    /// Whether `appearance` has this choice of a list.
    fn is_chosen(self, appearance: &Appearance, general: GeneralState) -> bool {
        let bar = appearance.menu_bar;
        match self {
            Self::Minimize(effect) => {
                appearance.animations.genie_minimize == (effect == MinimizeEffect::Genie)
            }
            Self::Unavailable(option) => option.is_on(),
            Self::DockPosition(pos) => appearance.dock.position == pos,
            Self::DockHide(mode) => appearance.dock.hide_mode == mode,
            Self::DockDisplays(displays) => appearance.dock.displays == displays,
            Self::DockApps(scope) => appearance.dock.apps_scope == scope,
            Self::DockEdgeLight(light) => appearance.dock.edge.light == light,
            Self::MenuBarHide(mode) => bar.hide_mode() == mode,
            Self::MenuBarDisplays(all) => bar.multi_monitor == all,
            Self::MenuBarStyle(style) => bar.look.style == style,
            Self::MenuBarShape(shape) => bar.look.shape == shape,
            Self::MenuBarBackground(when) => bar.look.background == when,
            Self::MenuBarTint(tint) => bar.look.tint == tint,
            Self::MenuBarTone(tone) => bar.look.tone == tone,
            Self::MenuBarBattery(mode) => bar.show_battery == mode,
            Self::MenuBarTray(mode) => bar.show_tray == mode,
            Self::MenuBarClock(format) => bar.clock_24h == format,
            Self::MenuBarNextEvent(mode) => bar.show_next_event == mode,
            Self::SpotlightShortcut(hotkey) => bar.spotlight_hotkey == hotkey,
            Self::WallpaperFit(fit) => general.wallpaper_fit == fit,
            Self::Language(language) => bar.language == language,
            Self::LauncherStyle(style) => appearance.launcher.style == style,
            Self::LauncherSize(size) => appearance.launcher.size == size,
            Self::LauncherTab(at, tab) => appearance.launcher.tabs[usize::from(at)] == tab,
            Self::LauncherCard(at, card) => appearance.launcher.cards[usize::from(at)] == card,
            Self::Desktop(control) => control.is_chosen(&appearance.desktop),
            Self::Clips(control) => control.is_chosen(&appearance.clipboard),
            Self::Island(control) => control.is_chosen(&appearance.island),
            Self::Mission(control) => control.is_chosen(&appearance.mission_control),
            Self::Windows(control) => control.is_chosen(&appearance.windows),
            _ => false,
        }
    }
}

use mako_ui::widgets::popup;
/// Size of the iOS 26 / Tahoe switch: a capsule track holding a capsule knob.
pub(super) use mako_ui::widgets::switch;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowButton {
    Close,
    Minimize,
    Maximize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CardKind {
    Language,
    GeneralStartup,
    GeneralProfile,
    Appearance,
    Theme,
    GlassOptions,
    Material,
    Motion,
    Dock,
    DockEdge,
    Windows,
    WindowButtons,
    SystemOverlays,
    MenuBar,
    MenuBarLook,
    MenuBarControls,
    Spotlight,
    SpotlightCategories,
    WallpaperDesktop,
    WallpaperDynamic,
    LauncherLook,
    LauncherTabs,
    LauncherHome,
    LauncherColumn,
    LauncherReset,
    Desktop,
    DesktopStacks,
    DesktopView,
    DesktopDisks,
    DefaultsFileManager,
    DefaultsActivity,
    DefaultsMedia,
    DefaultsShell,
    DefaultsClips,
    DefaultsEmoji,
    DefaultsRecovery,
    Island,
    IslandLook,
    IslandShows,
    IslandLyrics,
    IslandMore,
    MissionControl,
    HotCorners,
    NewWindows,
}

#[derive(Clone)]
pub(super) struct SidebarRow {
    pub label: &'static str,
    pub glyph: SidebarGlyph,
    pub color: u32,
    /// The pane this row opens, when Settings has it.
    pub page: Option<Page>,
    pub active: bool,
    pub rect: RectF,
}

#[derive(Clone, Copy)]
pub(super) struct TileChoice {
    pub control: Control,
    pub tile: RectF,
    pub label: RectF,
}

#[derive(Clone, Copy)]
pub(super) struct SliderRow {
    pub id: SliderId,
    pub rect: RectF,
    pub divider: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ToggleRow {
    pub control: Control,
    pub label: &'static str,
    pub subtitle: &'static str,
    pub rect: RectF,
    pub divider: bool,
    pub enabled: bool,
}

/// A row with a label and, on its right, a pop-up button that opens the list of its choices.
#[derive(Clone)]
pub(super) struct PopupRow {
    pub id: Popup,
    pub label: &'static str,
    pub rect: RectF,
    /// The widest the button may be.
    column: RectF,
    /// The button, around its choice once [`Layout::fit_popups`] knows how wide that is.
    pub button: RectF,
    pub choices: Vec<(Control, &'static str)>,
    pub divider: bool,
    pub enabled: bool,
}

impl PopupRow {
    /// The choice `appearance` has, by its place in the list.
    pub fn chosen(&self, appearance: &Appearance) -> Option<usize> {
        self.chosen_with(appearance, GeneralState::default())
    }

    /// The choice `appearance` + `general` has, by its place in the list.
    pub fn chosen_with(&self, appearance: &Appearance, general: GeneralState) -> Option<usize> {
        self.choices
            .iter()
            .position(|(control, _)| control.is_chosen(appearance, general))
    }

    /// Whether the row recedes: it is not there yet, or what it sets does not apply right now.
    pub fn dimmed(&self, appearance: &Appearance) -> bool {
        !self.enabled
            || match self.id {
                // Genie / Scale only matters while window animations are on.
                Popup::Minimize => !appearance.animations.enabled,
                // In the middle of the display it has a size of its own, and nothing beside it.
                Popup::LauncherSize => appearance.launcher.style.floats(),
                // Which apps each Dock shows only matters with a Dock on every display.
                Popup::DockApps => appearance.dock.displays == DockDisplays::Main,
                // The bar's own options only matter while it shows.
                Popup::MenuBarBackground | Popup::MenuBarTint | Popup::MenuBarTone => {
                    !bar_has_background(appearance)
                }
                Popup::MenuBarHide
                | Popup::MenuBarDisplays
                | Popup::MenuBarStyle
                | Popup::MenuBarShape
                | Popup::MenuBarBattery
                | Popup::MenuBarTray
                | Popup::MenuBarClock
                | Popup::MenuBarNextEvent => !appearance.menu_bar.enabled,
                // Spotlight shortcut choice only applies while the shortcut is enabled.
                Popup::SpotlightShortcut => !appearance.menu_bar.search_hotkey_enabled,
                // Its cards only show in a column, which it does not have by itself.
                Popup::LauncherCard(_) => {
                    !appearance.launcher.show_column || appearance.launcher.style.floats()
                }
                Popup::Desktop(list) => !list.matters(&appearance.desktop),
                Popup::Island(_) => !appearance.island.enabled,
                // Nothing is kept while it is off.
                Popup::ClipsKeep => !appearance.clipboard.win_v,
                // The size of new windows only matters while they are centered.
                Popup::Windows(_) => !appearance.windows.center_new,
                _ => false,
            }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ColorKind {
    Accent,
    Tint,
}

#[derive(Clone)]
pub(super) struct ColorRow {
    pub kind: ColorKind,
    pub label: &'static str,
    pub row: RectF,
    pub swatches: Vec<(Control, RectF)>,
}

/// What an `ActionRow` says under its name when that changes (resolved at draw time).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DynamicSubtitle {
    Current,
    Light,
    Dark,
    /// The apps given an icon of their own in the Dock.
    CustomIcons,
    /// How the download of Google's emojis goes; the row's button follows it too.
    EmojiPack,
    /// That the clipboard history was just emptied.
    ClipsCleared,
}

/// A row with a label, optional subtitle, and one or more push buttons aligned on its right.
#[derive(Clone)]
pub(super) struct ActionRow {
    pub label: &'static str,
    pub subtitle: &'static str,
    pub dynamic_sub: Option<DynamicSubtitle>,
    pub rect: RectF,
    pub buttons: Vec<(Control, &'static str, RectF)>,
    pub divider: bool,
}

/// A row that opens a page of its own: what is set there on its right, then an arrow. All of it
/// is pressed.
#[derive(Clone, Copy)]
pub(super) struct LinkRow {
    pub opens: Page,
    pub label: &'static str,
    /// Where its label starts and its arrow ends.
    pub rect: RectF,
    /// What lights up under the pointer, out to near the card's edges.
    pub press: RectF,
    pub divider: bool,
}

impl LinkRow {
    /// What is set on the page it opens.
    pub fn value(&self, appearance: &Appearance, t: &SettingsStrings) -> String {
        match self.opens {
            Page::WindowButtons => match appearance.window_buttons.left_out.iter().count() {
                0 => t.window_buttons_apps_all.to_string(),
                1 => t.window_buttons_apps_one_off.to_string(),
                many => format!("{many} {}", t.window_buttons_apps_off),
            },
            _ => String::new(),
        }
    }

    /// Whether it recedes: what is set there does not apply right now.
    pub fn dimmed(&self, appearance: &Appearance) -> bool {
        self.opens == Page::WindowButtons && !appearance.window_buttons.on_the_left
    }
}

/// A read-only informational row with a right-aligned status pill (e.g. Recovery watchdog).
#[derive(Clone, Copy)]
pub(super) struct StatusRow {
    pub label: &'static str,
    pub subtitle: &'static str,
    pub rect: RectF,
    pub divider: bool,
}

pub(super) struct Layout {
    /// What it says, in the language Settings is in.
    pub strings: &'static SettingsStrings,
    pub page: Page,
    pub scale: f32,
    pub compact: bool,
    pub sidebar: RectF,
    pub lights: TrafficLightsLayout,
    pub search: RectF,
    pub avatar: RectF,
    pub profile_name: RectF,
    pub profile_subtitle: RectF,
    pub sidebar_rows: Vec<SidebarRow>,
    pub pane: RectF,
    pub nav_pill: RectF,
    /// The pill's Back and Forward halves.
    pub nav_back: RectF,
    pub nav_forward: RectF,
    pub title: RectF,
    pub viewport: RectF,
    pub sections: Vec<(&'static str, RectF)>,
    pub cards: Vec<(CardKind, RectF)>,
    pub interface: Vec<TileChoice>,
    pub appearance_divider: RectF,
    pub hero: RectF,
    pub wallpaper_hero: RectF,
    pub modes: Vec<TileChoice>,
    pub presets: Vec<(Control, RectF)>,
    pub preset_track: RectF,
    pub colors: Vec<ColorRow>,
    pub sliders: Vec<SliderRow>,
    pub toggles: Vec<ToggleRow>,
    pub popups: Vec<PopupRow>,
    pub actions: Vec<ActionRow>,
    pub statuses: Vec<StatusRow>,
    pub links: Vec<LinkRow>,
    pub controls: Vec<(Control, RectF)>,
    pub scroll: f32,
    pub max_scroll: f32,
}

struct SidebarEntry {
    label: fn(&SettingsStrings) -> &'static str,
    /// The pane it opens, when Settings has it.
    page: Option<Page>,
    glyph: SidebarGlyph,
    color: u32,
}

/// A pane of macOS that Settings does not have yet.
const fn absent(
    label: fn(&SettingsStrings) -> &'static str,
    glyph: SidebarGlyph,
    color: u32,
) -> SidebarEntry {
    SidebarEntry {
        label,
        page: None,
        glyph,
        color,
    }
}

const fn opens(page: Page, glyph: SidebarGlyph, color: u32) -> SidebarEntry {
    SidebarEntry {
        label: match page {
            Page::General => |t| t.general,
            Page::Defaults => |t| t.defaults,
            Page::Appearance => |t| t.appearance,
            Page::DesktopDock => |t| t.desktop_dock,
            Page::Launcher => |t| t.launcher,
            Page::Desktop => |t| t.desktop,
            Page::MenuBar => |t| t.menu_bar,
            Page::Island => |t| t.island,
            Page::Spotlight => |t| t.spotlight,
            Page::Wallpaper => |t| t.wallpaper,
            Page::WindowButtons => |t| t.window_buttons_apps,
        },
        page: Some(page),
        glyph,
        color,
    }
}

const SIDEBAR_GROUPS: [&[SidebarEntry]; 3] = [
    &[
        absent(|t| t.wifi, SidebarGlyph::Wifi, 0xFF_0A84FF),
        absent(|t| t.bluetooth, SidebarGlyph::Bluetooth, 0xFF_0A84FF),
        absent(|t| t.network, SidebarGlyph::Network, 0xFF_2E8BFF),
        absent(|t| t.vpn, SidebarGlyph::Vpn, 0xFF_3478F6),
        absent(|t| t.battery, SidebarGlyph::Battery, 0xFF_34C759),
    ],
    &[
        opens(Page::General, SidebarGlyph::General, 0xFF_8E8E93),
        opens(Page::Defaults, SidebarGlyph::Defaults, 0xFF_007AFF),
        absent(
            |t| t.accessibility,
            SidebarGlyph::Accessibility,
            0xFF_0A84FF,
        ),
        opens(Page::Appearance, SidebarGlyph::Appearance, 0xFF_1C1C1E),
        opens(Page::DesktopDock, SidebarGlyph::DesktopDock, 0xFF_3A3A3C),
        opens(Page::Launcher, SidebarGlyph::Launcher, 0xFF_5E5CE6),
        opens(Page::Desktop, SidebarGlyph::Desktop, 0xFF_34AADC),
        absent(|t| t.displays, SidebarGlyph::Displays, 0xFF_0A84FF),
        opens(Page::MenuBar, SidebarGlyph::MenuBar, 0xFF_8E8E93),
        opens(Page::Island, SidebarGlyph::Island, 0xFF_1C1C1E),
        opens(Page::Spotlight, SidebarGlyph::Spotlight, 0xFF_0A84FF),
        opens(Page::Wallpaper, SidebarGlyph::Wallpaper, 0xFF_30B0C7),
    ],
    &[
        absent(
            |t| t.notifications,
            SidebarGlyph::Notifications,
            0xFF_FF3B30,
        ),
        absent(|t| t.sound, SidebarGlyph::Sound, 0xFF_FF3B30),
    ],
];

/// The panes there are, as the sidebar lists them, and what they are called.
pub(super) fn panes() -> impl Iterator<Item = (Page, fn(&SettingsStrings) -> &'static str)> {
    let entries = SIDEBAR_GROUPS.iter().flat_map(|group| group.iter());
    entries.filter_map(|entry| Some((entry.page?, entry.label)))
}

pub(super) fn page_icon_spec(page: Page) -> (SidebarGlyph, u32) {
    let lookup = match page {
        Page::WindowButtons => Page::DesktopDock,
        other => other,
    };
    SIDEBAR_GROUPS
        .iter()
        .flat_map(|g| g.iter())
        .find(|entry| entry.page == Some(lookup))
        .map(|entry| (entry.glyph, entry.color))
        .unwrap_or((SidebarGlyph::General, 0xFF_8E8E93))
}

impl Layout {
    pub fn new(
        width: u32,
        height: u32,
        scale: f32,
        scroll: f32,
        page: Page,
        t: &'static SettingsStrings,
    ) -> Self {
        Self::with_apps(width, height, scale, scroll, page, t, &[])
    }

    /// With a switch for each of `apps` where Settings lists them.
    pub fn with_apps(
        width: u32,
        height: u32,
        scale: f32,
        scroll: f32,
        page: Page,
        t: &'static SettingsStrings,
        apps: &[AppExe],
    ) -> Self {
        let w = width as f32 / scale;
        let h = height as f32 / scale;
        let compact = w < 560.0;
        let column_width = if compact {
            86.0
        } else {
            (w * 0.315).clamp(210.0, 250.0)
        };
        let sidebar = pixels(
            RectF::new(8.0, 8.0, column_width - 16.0, (h - 16.0).max(0.0)),
            scale,
        );
        let lights = TrafficLightsLayout::compute_at(
            sidebar.x + (15.0 * scale).round(),
            sidebar.y + (16.0 * scale).round(),
            scale,
            TrafficLightMetrics::MACOS_STANDARD,
            TrafficLightSide::Left,
        );
        let pad = 14.0 * scale;
        // Tahoe: a full-width capsule tucked right under the traffic lights.
        let search_pad = 10.0 * scale;
        let search = snap(RectF::new(
            if compact {
                sidebar.center_x() - 16.0 * scale
            } else {
                sidebar.x + search_pad
            },
            lights.close.bottom() + 14.0 * scale,
            if compact {
                32.0 * scale
            } else {
                sidebar.width - search_pad * 2.0
            },
            32.0 * scale,
        ));
        let avatar_size = 40.0 * scale;
        let avatar = snap(RectF::new(
            sidebar.x
                + if compact {
                    (sidebar.width - avatar_size) * 0.5
                } else {
                    pad
                },
            search.bottom() + 16.0 * scale,
            avatar_size,
            avatar_size,
        ));
        let profile_left = avatar.right() + 11.0 * scale;
        let profile_name = snap(RectF::new(
            profile_left,
            avatar.y + 1.0 * scale,
            (sidebar.right() - profile_left - pad).max(1.0),
            18.0 * scale,
        ));
        let profile_subtitle = snap(RectF::new(
            profile_left,
            avatar.y + 20.0 * scale,
            (sidebar.right() - profile_left - pad).max(1.0),
            15.0 * scale,
        ));

        // Sidebar rows: grouped macOS Tahoe panes sized to fit cleanly inside the sidebar card.
        let row_count: usize = SIDEBAR_GROUPS.iter().map(|group| group.len()).sum();
        let group_gap = 10.0 * scale;
        let mut row_y = avatar.bottom() + 18.0 * scale;
        let group_gaps = (SIDEBAR_GROUPS.len().saturating_sub(1) as f32) * group_gap;
        let avail_dips = ((sidebar.bottom() - 6.0 * scale - row_y - group_gaps) / scale).max(1.0);
        let stride = (avail_dips / row_count as f32).clamp(24.0, 34.0) * scale;
        let row_h = (28.0 * scale).min(stride - scale);
        let mut sidebar_rows = Vec::with_capacity(row_count);
        for (group_index, group) in SIDEBAR_GROUPS.iter().enumerate() {
            if group_index > 0 {
                row_y += group_gap;
            }
            for entry in group.iter() {
                sidebar_rows.push(SidebarRow {
                    label: (entry.label)(t),
                    glyph: entry.glyph,
                    color: entry.color,
                    page: entry.page,
                    active: entry.page == Some(page.in_sidebar()),
                    rect: snap(RectF::new(
                        sidebar.x + 8.0 * scale,
                        row_y,
                        (sidebar.width - 16.0 * scale).max(1.0),
                        row_h,
                    )),
                });
                row_y += stride;
            }
        }

        // Content column: a single airy macOS preferences pane.
        let pane_x = column_width;
        let pane = pixels(RectF::new(pane_x, 0.0, (w - pane_x).max(1.0), h), scale);
        // In a wide window the cards keep a width that can be read across, in the middle.
        let room = (w - pane_x - 36.0).max(1.0);
        let card_w = room.min(CONTENT_MAX_WIDTH);
        let content_x = pane_x + 16.0 + ((room - card_w) * 0.5).floor();
        // Toolbar row: the glass `< >` pill and the title share the traffic lights' centre
        // line, with the pill clear of the floating sidebar like a Tahoe toolbar item.
        let toolbar_center = (lights.close.center_y() / scale).round();
        let item = ToolbarMetrics::ITEM;
        let nav_pill = pixels(
            RectF::new(
                pane_x + 6.0,
                toolbar_center - item * 0.5,
                ToolbarMetrics::CELL * 2.0,
                item,
            ),
            scale,
        );
        let nav_half = (nav_pill.width * 0.5).round();
        let nav_back = RectF::new(nav_pill.x, nav_pill.y, nav_half, nav_pill.height);
        let nav_forward = RectF::new(
            nav_pill.x + nav_half,
            nav_pill.y,
            nav_pill.width - nav_half,
            nav_pill.height,
        );
        let title_x = pane_x + 6.0 + ToolbarMetrics::CELL * 2.0 + ToolbarMetrics::TITLE_GAP;
        let title = pixels(
            RectF::new(
                title_x,
                toolbar_center - item * 0.5,
                (room - 76.0).max(1.0),
                item,
            ),
            scale,
        );
        let viewport = pixels(
            RectF::new(pane_x, 58.0, (w - pane_x).max(1.0), (h - 58.0).max(0.0)),
            scale,
        );

        let mut sections = Vec::with_capacity(6);
        let mut cards = Vec::with_capacity(4);
        let mut interface = Vec::with_capacity(3);
        let mut modes = Vec::with_capacity(5);
        let mut presets = Vec::with_capacity(5);
        let mut colors = Vec::with_capacity(2);
        let mut sliders = Vec::with_capacity(8);

        let card_pad = 16.0;
        let inner_x = content_x + card_pad;
        let inner_w = (card_w - card_pad * 2.0).max(1.0);
        let mut appearance_divider = RectF::new(0.0, 0.0, 0.0, 0.0);
        let mut hero = RectF::new(0.0, 0.0, 0.0, 0.0);
        let mut wallpaper_hero = RectF::new(0.0, 0.0, 0.0, 0.0);
        let mut preset_track = RectF::new(0.0, 0.0, 0.0, 0.0);
        let mut toggles: Vec<ToggleRow> = Vec::with_capacity(8);
        let mut popups: Vec<PopupRow> = Vec::with_capacity(6);
        let mut actions: Vec<ActionRow> = Vec::with_capacity(4);
        let mut statuses: Vec<StatusRow> = Vec::with_capacity(2);
        let mut links: Vec<LinkRow> = Vec::with_capacity(1);
        let y = if page == Page::Appearance {
            let appearance_top = 68.0;
            let mut y = appearance_top + 12.0;
            let stacked = inner_w < 290.0;
            let tile_gap = 8.0;
            let right = inner_x + inner_w;
            let preview_width = if stacked {
                inner_w
            } else {
                (inner_w - 115.0).min(258.0)
            };
            let preview_x = right - preview_width;
            let tile_w = ((preview_width - tile_gap * 2.0) / 3.0).max(1.0);
            let tile_h = (tile_w * 0.65).min(50.0);
            let label_width = if stacked {
                inner_w
            } else {
                preview_x - inner_x - 10.0
            };
            sections.push((t.appearance, RectF::new(inner_x, y, label_width, 20.0)));
            let tile_y = y + if stacked { 24.0 } else { 0.0 };
            for (index, theme) in InterfaceTheme::ALL.into_iter().enumerate() {
                let x = preview_x + index as f32 * (tile_w + tile_gap);
                interface.push(TileChoice {
                    control: Control::Interface(theme),
                    tile: RectF::new(x, tile_y, tile_w, tile_h),
                    label: RectF::new(x, tile_y + tile_h + 2.0, tile_w, 16.0),
                });
            }
            y = tile_y + tile_h + 32.0;
            appearance_divider = RectF::new(inner_x, y - 7.0, inner_w, 1.0 / scale);
            sections.push((t.liquid_glass, RectF::new(inner_x, y, label_width, 20.0)));
            let hero_y = y + if stacked { 24.0 } else { 0.0 };
            hero = RectF::new(
                preview_x,
                hero_y,
                preview_width,
                (preview_width * 0.57).min(142.0),
            );
            y = hero.bottom() + 9.0;
            sliders.push(SliderRow {
                id: SliderId::Glass(GlassParameter::Tint),
                rect: RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT),
                divider: true,
            });
            let appearance_bottom = y + SLIDER_ROW_HEIGHT + 4.0;
            cards.push((
                CardKind::Appearance,
                RectF::new(
                    content_x,
                    appearance_top,
                    card_w,
                    appearance_bottom - appearance_top,
                ),
            ));
            y = appearance_bottom + 16.0;
            sections.push((t.theme, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let theme_top = y;
            let theme_inner = inner_w;
            let mut theme_y = theme_top + 8.0;
            for (kind, label) in [
                (ColorKind::Accent, t.color),
                (ColorKind::Tint, t.tint_color),
            ] {
                let (row, bottom) = color_row(kind, label, inner_x, theme_y, theme_inner, 88.0);
                colors.push(row);
                theme_y = bottom;
            }
            theme_y += 6.0;
            cards.push((
                CardKind::Theme,
                RectF::new(content_x, theme_top, card_w, theme_y - theme_top),
            ));

            y = theme_y + 16.0;
            sections.push((t.glass_options, RectF::new(content_x, y, card_w, 18.0)));
            let options_top = y + 24.0;
            y = options_top + 12.0;
            let (mode_choices, mode_bottom) = tile_grid(
                &GlassMode::ALL.map(Control::Mode),
                inner_x,
                y,
                inner_w,
                72.0,
                12.0,
                48.0,
                16.0,
                10.0,
            );
            modes.extend(mode_choices);
            y = mode_bottom + 10.0;
            sections.push((t.presets, RectF::new(inner_x, y, inner_w, 18.0)));
            y += 20.0;
            // A Tahoe segmented control for the presets, with Reset as its own push button.
            let reset_w = 76.0;
            preset_track = RectF::new(inner_x, y, (inner_w - reset_w - 10.0).max(1.0), 24.0);
            let segments = [
                GlassPreset::Tahoe,
                GlassPreset::Crystal,
                GlassPreset::Frosted,
                GlassPreset::WetIce,
            ];
            let segment_w = (preset_track.width - 4.0) / segments.len() as f32;
            for (index, preset) in segments.into_iter().enumerate() {
                presets.push((
                    Control::Preset(preset),
                    RectF::new(
                        preset_track.x + 2.0 + index as f32 * segment_w,
                        y + 2.0,
                        segment_w,
                        20.0,
                    ),
                ));
            }
            presets.push((
                Control::Reset,
                RectF::new(inner_x + inner_w - reset_w, y, reset_w, 24.0),
            ));
            let preset_bottom = preset_track.bottom();
            let options_bottom = preset_bottom + 12.0;
            cards.push((
                CardKind::GlassOptions,
                RectF::new(content_x, options_top, card_w, options_bottom - options_top),
            ));

            y = options_bottom + 16.0;
            sections.push((t.material, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let material_top = y;
            for (index, parameter) in GlassParameter::ALL
                .into_iter()
                .filter(|parameter| *parameter != GlassParameter::Tint)
                .enumerate()
            {
                sliders.push(SliderRow {
                    id: SliderId::Glass(parameter),
                    rect: RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT),
                    divider: index > 0,
                });
                y += SLIDER_ROW_HEIGHT;
            }
            y += 6.0;
            cards.push((
                CardKind::Material,
                RectF::new(content_x, material_top, card_w, y - material_top),
            ));

            y += 16.0;
            sections.push((t.motion, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let motion_top = y;
            toggles.push(ToggleRow {
                control: Control::ToggleReduceMotion,
                label: t.reduce_motion,
                subtitle: t.reduce_motion_hint,
                rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT_WITH_SUBTITLE),
                divider: false,
                enabled: true,
            });
            y += TOGGLE_ROW_HEIGHT_WITH_SUBTITLE + 4.0;
            cards.push((
                CardKind::Motion,
                RectF::new(content_x, motion_top, card_w, y - motion_top),
            ));

            y
        } else if page == Page::DesktopDock {
            let mut y = 68.0;
            sections.push((t.dock, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let dock_top = y;
            y += 4.0;
            let ids = [SliderId::DockSize, SliderId::DockMagnification, SliderId::DockEdgeGap];
            for (index, id) in ids.into_iter().enumerate() {
                sliders.push(SliderRow {
                    id,
                    rect: RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT),
                    divider: index > 0,
                });
                y += SLIDER_ROW_HEIGHT;
            }
            for (id, label, enabled, choices) in [
                (
                    Popup::DockPosition,
                    t.position,
                    true,
                    &DockPosition::ALL.map(|pos| (Control::DockPosition(pos), pos.label(t)))[..],
                ),
                (
                    Popup::Minimize,
                    t.minimize_using,
                    true,
                    &[
                        (Control::Minimize(MinimizeEffect::Genie), t.genie_effect),
                        (Control::Minimize(MinimizeEffect::Scale), t.scale_effect),
                    ][..],
                ),
                (
                    Popup::TitleBarDoubleClick,
                    t.double_click_title,
                    false,
                    &[
                        (Control::Unavailable(Unavailable::TitleBarZoom), t.zoom),
                        (
                            Control::Unavailable(Unavailable::TitleBarMinimize),
                            t.minimize,
                        ),
                    ][..],
                ),
            ] {
                let (row, bottom) =
                    popup_row(id, label, choices, inner_x, y, inner_w, enabled, true);
                popups.push(row);
                y = bottom;
            }
            let mut add_toggle = |control, label, subtitle: &'static str, y: &mut f32| {
                let height = if subtitle.is_empty() {
                    TOGGLE_ROW_HEIGHT
                } else {
                    TOGGLE_ROW_HEIGHT_WITH_SUBTITLE
                };
                toggles.push(ToggleRow {
                    control,
                    label,
                    subtitle,
                    rect: RectF::new(inner_x, *y, inner_w, height),
                    divider: true,
                    enabled: !matches!(control, Control::Unavailable(_)),
                });
                *y += height;
            };
            add_toggle(Control::ToggleMinimizeIntoIcon, t.minimize_into_icon, "", &mut y);
            // macOS has a switch; Mako also hides the Dock only while a window covers it.
            let (row, bottom) = popup_row(
                Popup::DockHide,
                t.hide_dock,
                &DockHideMode::ALL.map(|mode| (Control::DockHide(mode), mode.label(t))),
                inner_x,
                y,
                inner_w,
                true,
                true,
            );
            popups.push(row);
            y = bottom;
            // Not on macOS (its delay is a hidden `defaults` key): how long the pointer rests at
            // the edge before a hidden Dock comes back.
            sliders.push(SliderRow {
                id: SliderId::DockRevealDelay,
                rect: RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT),
                divider: true,
            });
            y += SLIDER_ROW_HEIGHT;
            // Not on macOS (its Dock follows the pointer between displays): a Dock on every
            // display, each with its own apps or all of them.
            for (id, label, choices) in [
                (
                    Popup::DockDisplays,
                    t.show_dock_on,
                    &DockDisplays::ALL.map(|d| (Control::DockDisplays(d), d.label(t)))[..],
                ),
                (
                    Popup::DockApps,
                    t.show_apps_from,
                    &DockAppsScope::ALL.map(|s| (Control::DockApps(s), s.label(t)))[..],
                ),
            ] {
                let (row, bottom) = popup_row(id, label, choices, inner_x, y, inner_w, true, true);
                popups.push(row);
                y = bottom;
            }
            for (control, label, subtitle) in [
                (Control::ToggleLaunchBounce, t.animate_opening, ""),
                (Control::ToggleIndicators, t.show_indicators, ""),
                (Control::ToggleRecents, t.show_recents, ""),
                (Control::ToggleAppIcons, t.app_icons, ""),
            ] {
                add_toggle(control, label, subtitle, &mut y);
            }
            // The icons given to apps with Dock → Change Icon…: which, and all back at once.
            let height = TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            let button_w = 128.0;
            actions.push(ActionRow {
                label: t.custom_icons_row,
                subtitle: t.custom_icons_none,
                dynamic_sub: Some(DynamicSubtitle::CustomIcons),
                rect: RectF::new(inner_x, y, inner_w, height),
                buttons: vec![(
                    Control::RestoreCustomIcons,
                    t.custom_icons_restore_all,
                    RectF::new(
                        inner_x + inner_w - button_w,
                        y + (height - 26.0) * 0.5,
                        button_w,
                        26.0,
                    ),
                )],
                divider: true,
            });
            y += height;
            y += 6.0;
            cards.push((
                CardKind::Dock,
                RectF::new(content_x, dock_top, card_w, y - dock_top),
            ));

            // Not on macOS: the edge of the Dock's glass, which comes as Tahoe's.
            y += 16.0;
            sections.push((t.dock_edge, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let edge_top = y;
            let (row, bottom) = popup_row(
                Popup::DockEdgeLight,
                t.dock_edge_light,
                &DockEdgeLight::ALL.map(|light| (Control::DockEdgeLight(light), light.label(t))),
                inner_x,
                y,
                inner_w,
                true,
                false,
            );
            popups.push(row);
            y = bottom;
            for id in [
                SliderId::DockEdgeBrightness,
                SliderId::DockEdgeWidth,
                SliderId::DockEdgeCorners,
            ] {
                sliders.push(SliderRow {
                    id,
                    rect: RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT),
                    divider: true,
                });
                y += SLIDER_ROW_HEIGHT;
            }
            let height = TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            actions.push(ActionRow {
                label: t.dock_edge_reset,
                subtitle: t.dock_edge_reset_hint,
                dynamic_sub: None,
                rect: RectF::new(inner_x, y, inner_w, height),
                buttons: vec![(
                    Control::ResetDockEdge,
                    t.reset,
                    RectF::new(inner_x + inner_w - 92.0, y + (height - 26.0) * 0.5, 92.0, 26.0),
                )],
                divider: true,
            });
            y += height;
            cards.push((
                CardKind::DockEdge,
                RectF::new(content_x, edge_top, card_w, y - edge_top),
            ));

            y += 16.0;
            sections.push((t.windows, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let windows_top = y;
            for (index, (control, label, subtitle)) in [
                (
                    Control::ToggleAnimations,
                    t.window_animations,
                    t.window_animations_hint,
                ),
                (Control::ToggleTopScale, t.top_scale, t.top_scale_hint),
                (
                    Control::Windows(WindowsControl::OneApp),
                    t.windows_one_app,
                    t.windows_one_app_hint,
                ),
                (
                    Control::Windows(WindowsControl::OneAppDockOnly),
                    t.windows_one_app_dock,
                    t.windows_one_app_dock_hint,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                toggles.push(ToggleRow {
                    control,
                    label,
                    subtitle,
                    rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT_WITH_SUBTITLE),
                    divider: index > 0,
                    enabled: true,
                });
                y += TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            }
            y += 6.0;
            cards.push((
                CardKind::Windows,
                RectF::new(content_x, windows_top, card_w, y - windows_top),
            ));
            // Where an app's new window opens.
            y = lay_out_parts(
                Vec::from(windows_page::parts(t)),
                y + 16.0,
                (content_x, card_w, inner_x, inner_w),
                &mut PartSinks {
                    sections: &mut sections,
                    cards: &mut cards,
                    toggles: &mut toggles,
                    popups: &mut popups,
                    sliders: &mut sliders,
                    actions: &mut actions,
                },
            );

            y += 16.0;
            sections.push((t.window_buttons, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            toggles.push(ToggleRow {
                control: Control::ToggleWindowButtons,
                label: t.window_buttons_left,
                subtitle: t.window_buttons_left_hint,
                rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT_WITH_SUBTITLE),
                divider: false,
                enabled: true,
            });
            let buttons_top = y;
            y += TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            links.push(LinkRow {
                opens: Page::WindowButtons,
                label: t.window_buttons_apps,
                rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT),
                press: RectF::new(inner_x - 10.0, y + 4.0, inner_w + 20.0, TOGGLE_ROW_HEIGHT - 4.0),
                divider: true,
            });
            y += TOGGLE_ROW_HEIGHT + 4.0;
            cards.push((
                CardKind::WindowButtons,
                RectF::new(content_x, buttons_top, card_w, y - buttons_top),
            ));

            y += 16.0;
            sections.push((t.system_overlays, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let overlays_top = y;
            for (index, (control, label, subtitle)) in [
                (Control::ToggleSystemHud, t.system_hud, t.system_hud_hint),
                (Control::ToggleMediaHud, t.media_hud, t.media_hud_hint),
                (
                    Control::ToggleWindowSwitcher,
                    t.window_switcher,
                    t.window_switcher_hint,
                ),
                (
                    Control::ToggleWindowTiling,
                    t.window_tiling,
                    t.window_tiling_hint,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                toggles.push(ToggleRow {
                    control,
                    label,
                    subtitle,
                    rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT_WITH_SUBTITLE),
                    divider: index > 0,
                    enabled: true,
                });
                y += TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            }
            y += 6.0;
            cards.push((
                CardKind::SystemOverlays,
                RectF::new(content_x, overlays_top, card_w, y - overlays_top),
            ));
            y += 16.0;
            lay_out_parts(
                Vec::from(mission_control_page::parts(t)),
                y,
                (content_x, card_w, inner_x, inner_w),
                &mut PartSinks {
                    sections: &mut sections,
                    cards: &mut cards,
                    toggles: &mut toggles,
                    popups: &mut popups,
                    sliders: &mut sliders,
                    actions: &mut actions,
                },
            )
        } else if page == Page::WindowButtons {
            let top = 68.0;
            actions.push(ActionRow {
                label: t.window_buttons_apps_listed,
                subtitle: t.window_buttons_apps_hint,
                dynamic_sub: None,
                rect: RectF::new(inner_x, top, inner_w, TOGGLE_ROW_HEIGHT_WITH_SUBTITLE),
                buttons: Vec::new(),
                divider: false,
            });
            let mut y = top + TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            for app in apps {
                toggles.push(ToggleRow {
                    control: Control::WindowButtonsIn(*app),
                    label: app.label(),
                    subtitle: "",
                    rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT),
                    divider: true,
                    enabled: true,
                });
                y += TOGGLE_ROW_HEIGHT;
            }
            cards.push((
                CardKind::WindowButtons,
                RectF::new(content_x, top, card_w, y - top),
            ));
            y
        } else if page == Page::General {
            let mut y = 68.0;
            sections.push((t.language_region, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let top = y;
            let mut choices = vec![(
                Control::Language(LanguagePreference::Auto),
                t.language_system,
            )];
            // Each by its own name, so it is found from a language one cannot read.
            choices.extend(
                Language::ALL.map(|lang| (Control::Language(lang.into()), lang.native_name())),
            );
            let (row, bottom) = popup_row(
                Popup::Language,
                t.language,
                &choices,
                inner_x,
                y,
                inner_w,
                true,
                false,
            );
            popups.push(row);
            y = bottom;
            y += 6.0;
            cards.push((
                CardKind::Language,
                RectF::new(content_x, top, card_w, y - top),
            ));

            // Card 2: Startup & Shell
            y += 16.0;
            sections.push((t.general_startup, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let startup_top = y;
            let mut gen_toggle = |control, label, subtitle: &'static str, divider, y: &mut f32| {
                let height = if subtitle.is_empty() {
                    TOGGLE_ROW_HEIGHT
                } else {
                    TOGGLE_ROW_HEIGHT_WITH_SUBTITLE
                };
                toggles.push(ToggleRow {
                    control,
                    label,
                    subtitle,
                    rect: RectF::new(inner_x, *y, inner_w, height),
                    divider,
                    enabled: true,
                });
                *y += height;
            };
            gen_toggle(
                Control::GeneralAutostart,
                t.general_autostart,
                t.general_autostart_hint,
                false,
                &mut y,
            );
            gen_toggle(
                Control::GeneralReplaceTaskbar,
                t.general_replace_taskbar,
                t.general_replace_taskbar_hint,
                true,
                &mut y,
            );
            gen_toggle(
                Control::GeneralRunAsAdmin,
                t.general_run_as_admin,
                t.general_run_as_admin_hint,
                true,
                &mut y,
            );
            gen_toggle(
                Control::GeneralTools,
                t.general_tool_control,
                t.general_tool_control_hint,
                true,
                &mut y,
            );
            y += 6.0;
            cards.push((
                CardKind::GeneralStartup,
                RectF::new(content_x, startup_top, card_w, y - startup_top),
            ));

            // Card 3: Profile & Recovery
            y += 16.0;
            sections.push((t.general_profile, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let profile_top = y;
            let action_h = TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            let btn_h = 26.0;
            let btn_w = 82.0;
            let btn_gap = 8.0;
            let btn_y = y + (action_h - btn_h) * 0.5;
            let import_x = inner_x + inner_w - btn_w;
            let export_x = import_x - btn_gap - btn_w;
            actions.push(ActionRow {
                label: t.general_profile_row,
                subtitle: t.general_profile_hint,
                dynamic_sub: None,
                rect: RectF::new(inner_x, y, inner_w, action_h),
                buttons: vec![
                    (
                        Control::GeneralExportProfile,
                        t.general_export,
                        RectF::new(export_x, btn_y, btn_w, btn_h),
                    ),
                    (
                        Control::GeneralImportProfile,
                        t.general_import,
                        RectF::new(import_x, btn_y, btn_w, btn_h),
                    ),
                ],
                divider: false,
            });
            y += action_h;
            statuses.push(StatusRow {
                label: t.general_recovery,
                subtitle: t.general_recovery_hint,
                rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT_WITH_SUBTITLE),
                divider: true,
            });
            y += TOGGLE_ROW_HEIGHT_WITH_SUBTITLE + 6.0;
            cards.push((
                CardKind::GeneralProfile,
                RectF::new(content_x, profile_top, card_w, y - profile_top),
            ));
            y
        } else if page == Page::MenuBar {
            // Menu Bar, after macOS Tahoe's own pane; Mako's bar has the options below.
            let mut toggle = |control, label, subtitle: &'static str, divider, y: &mut f32| {
                let height = if subtitle.is_empty() {
                    TOGGLE_ROW_HEIGHT
                } else {
                    TOGGLE_ROW_HEIGHT_WITH_SUBTITLE
                };
                toggles.push(ToggleRow {
                    control,
                    label,
                    subtitle,
                    rect: RectF::new(inner_x, *y, inner_w, height),
                    divider,
                    enabled: true,
                });
                *y += height;
            };
            let mut y = 68.0;
            sections.push((t.menu_bar, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let bar_top = y;
            toggle(
                Control::MenuBarShow,
                t.show_menu_bar,
                t.show_menu_bar_hint,
                false,
                &mut y,
            );
            for (id, label, choices) in [
                (
                    Popup::MenuBarHide,
                    t.hide_menu_bar,
                    &[
                        (Control::MenuBarHide(MenuBarHideMode::Always), t.always),
                        (
                            Control::MenuBarHide(MenuBarHideMode::WithWindow),
                            t.menu_bar_with_window,
                        ),
                        (Control::MenuBarHide(MenuBarHideMode::FullScreen), t.in_full_screen),
                        (Control::MenuBarHide(MenuBarHideMode::Never), t.never),
                    ][..],
                ),
                (
                    Popup::MenuBarDisplays,
                    t.show_menu_bar_on,
                    &[
                        (Control::MenuBarDisplays(false), t.main_display),
                        (Control::MenuBarDisplays(true), t.all_displays),
                    ][..],
                ),
            ] {
                let (row, bottom) = popup_row(id, label, choices, inner_x, y, inner_w, true, true);
                popups.push(row);
                y = bottom;
                if id == Popup::MenuBarHide {
                    let rect = RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT);
                    sliders.push(SliderRow {
                        id: SliderId::MenuBarRevealDelay,
                        rect,
                        divider: true,
                    });
                    y += SLIDER_ROW_HEIGHT;
                }
            }
            y += 6.0;
            cards.push((
                CardKind::MenuBar,
                RectF::new(content_x, bar_top, card_w, y - bar_top),
            ));

            // Not on macOS, which has one switch for a background: what the bar is made of.
            y += 16.0;
            sections.push((t.menu_bar_look, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let look_top = y;
            for (id, label, choices) in [
                (
                    Popup::MenuBarStyle,
                    t.menu_bar_style,
                    &[
                        (Control::MenuBarStyle(MenuBarStyle::Clear), t.menu_bar_clear),
                        (Control::MenuBarStyle(MenuBarStyle::Frosted), t.menu_bar_frosted),
                        (Control::MenuBarStyle(MenuBarStyle::LiquidGlass), t.liquid_glass),
                    ][..],
                ),
                (
                    Popup::MenuBarShape,
                    t.menu_bar_shape,
                    &[
                        (Control::MenuBarShape(MenuBarShape::Attached), t.menu_bar_attached),
                        (Control::MenuBarShape(MenuBarShape::Floating), t.menu_bar_floating),
                    ][..],
                ),
                (
                    Popup::MenuBarBackground,
                    t.menu_bar_background,
                    &[
                        (
                            Control::MenuBarBackground(MenuBarBackground::WithWindow),
                            t.menu_bar_with_window,
                        ),
                        (Control::MenuBarBackground(MenuBarBackground::Always), t.always),
                    ][..],
                ),
            ] {
                let divider = id != Popup::MenuBarStyle;
                let (row, bottom) =
                    popup_row(id, label, choices, inner_x, y, inner_w, true, divider);
                popups.push(row);
                y = bottom;
            }
            for id in [SliderId::MenuBarOpacity, SliderId::MenuBarBlur] {
                let rect = RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT);
                sliders.push(SliderRow { id, rect, divider: true });
                y += SLIDER_ROW_HEIGHT;
            }
            let mut colours = vec![(Control::MenuBarTint(None), t.menu_bar_as_dock)];
            // `Multicolor` is no colour of its own: the Dock's, with none chosen, is as neutral.
            colours.extend(
                AccentColor::ALL[1..].iter().map(|&c| (Control::MenuBarTint(Some(c)), c.label(t))),
            );
            let tones = [
                (Control::MenuBarTone(MenuBarTone::Mako), t.menu_bar_as_mako),
                (Control::MenuBarTone(MenuBarTone::Light), t.light),
                (Control::MenuBarTone(MenuBarTone::Dark), t.dark),
            ];
            for (id, label, choices) in [
                (Popup::MenuBarTint, t.menu_bar_tint, &colours[..]),
                (Popup::MenuBarTone, t.menu_bar_tone, &tones[..]),
            ] {
                let (row, bottom) = popup_row(id, label, choices, inner_x, y, inner_w, true, true);
                popups.push(row);
                y = bottom;
            }
            y += 6.0;
            cards.push((
                CardKind::MenuBarLook,
                RectF::new(content_x, look_top, card_w, y - look_top),
            ));

            y += 16.0;
            sections.push((t.menu_bar_controls, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let controls_top = y;
            let (row, bottom) = popup_row(
                Popup::MenuBarBattery,
                t.show_battery,
                &[
                    (
                        Control::MenuBarBattery(BatteryDisplayMode::Auto),
                        t.automatic,
                    ),
                    (
                        Control::MenuBarBattery(BatteryDisplayMode::Always),
                        t.always,
                    ),
                    (Control::MenuBarBattery(BatteryDisplayMode::Never), t.never),
                ],
                inner_x,
                y,
                inner_w,
                true,
                false,
            );
            popups.push(row);
            y = bottom;
            toggle(
                Control::MenuBarBatteryPercentage,
                t.show_battery_percentage,
                "",
                true,
                &mut y,
            );
            let (row, bottom) = popup_row(
                Popup::MenuBarTray,
                t.system_tray,
                &[
                    (Control::MenuBarTray(TrayDisplayMode::Auto), t.automatic),
                    (Control::MenuBarTray(TrayDisplayMode::Always), t.always),
                    (Control::MenuBarTray(TrayDisplayMode::Never), t.never),
                ],
                inner_x,
                y,
                inner_w,
                true,
                true,
            );
            popups.push(row);
            y = bottom;
            let (row, bottom) = popup_row(
                Popup::MenuBarClock,
                t.clock,
                &[
                    (Control::MenuBarClock(None), t.automatic),
                    (Control::MenuBarClock(Some(false)), t.clock_12),
                    (Control::MenuBarClock(Some(true)), t.clock_24),
                ],
                inner_x,
                y,
                inner_w,
                true,
                true,
            );
            popups.push(row);
            y = bottom;
            toggle(
                Control::MenuBarLiveTimer,
                t.show_live_timer,
                t.show_live_timer_hint,
                true,
                &mut y,
            );
            let (row, bottom) = popup_row(
                Popup::MenuBarNextEvent,
                t.show_next_event,
                &[
                    (
                        Control::MenuBarNextEvent(MenuBarEventMode::Upcoming),
                        t.event_within_2h,
                    ),
                    (
                        Control::MenuBarNextEvent(MenuBarEventMode::Soon),
                        t.event_within_15m,
                    ),
                    (Control::MenuBarNextEvent(MenuBarEventMode::Never), t.never),
                ],
                inner_x,
                y,
                inner_w,
                true,
                true,
            );
            popups.push(row);
            y = bottom;
            toggle(
                Control::MenuBarNowPlaying,
                t.show_now_playing,
                t.show_now_playing_hint,
                true,
                &mut y,
            );
            y += 6.0;
            cards.push((
                CardKind::MenuBarControls,
                RectF::new(content_x, controls_top, card_w, y - controls_top),
            ));
            y
        } else if page == Page::Desktop || page == Page::Island {
            let parts = if page == Page::Desktop {
                Vec::from(desktop_page::parts(t))
            } else {
                Vec::from(island_page::parts(t))
            };
            lay_out_parts(
                parts,
                68.0,
                (content_x, card_w, inner_x, inner_w),
                &mut PartSinks {
                    sections: &mut sections,
                    cards: &mut cards,
                    toggles: &mut toggles,
                    popups: &mut popups,
                    sliders: &mut sliders,
                    actions: &mut actions,
                },
            )
        } else if page == Page::Spotlight {
            let mut toggle = |control, label, subtitle: &'static str, divider, y: &mut f32| {
                let height = if subtitle.is_empty() {
                    TOGGLE_ROW_HEIGHT
                } else {
                    TOGGLE_ROW_HEIGHT_WITH_SUBTITLE
                };
                toggles.push(ToggleRow {
                    control,
                    label,
                    subtitle,
                    rect: RectF::new(inner_x, *y, inner_w, height),
                    divider,
                    enabled: true,
                });
                *y += height;
            };
            let mut y = 68.0;
            sections.push((
                t.spotlight_shortcut_section,
                RectF::new(content_x, y, card_w, 18.0),
            ));
            y += 24.0;
            let shortcut_top = y;
            toggle(
                Control::SpotlightHotkey,
                t.open_spotlight,
                t.open_spotlight_hint,
                false,
                &mut y,
            );
            let shortcut_choices: Vec<(Control, &'static str)> = SpotlightHotkey::ALL
                .into_iter()
                .map(|hk| (Control::SpotlightShortcut(hk), hk.label(t)))
                .collect();
            let (row, bottom) = popup_row(
                Popup::SpotlightShortcut,
                t.spotlight_shortcut_key,
                &shortcut_choices,
                inner_x,
                y,
                inner_w,
                true,
                true,
            );
            popups.push(row);
            y = bottom + 6.0;
            cards.push((
                CardKind::Spotlight,
                RectF::new(content_x, shortcut_top, card_w, y - shortcut_top),
            ));

            y += 16.0;
            sections.push((t.spotlight_categories, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let cats_top = y;
            toggle(
                Control::SpotlightQuickActions,
                t.spotlight_quick_actions,
                t.spotlight_quick_actions_hint,
                false,
                &mut y,
            );
            toggle(
                Control::SpotlightOpenWindows,
                t.spotlight_open_windows,
                t.spotlight_open_windows_hint,
                true,
                &mut y,
            );
            toggle(
                Control::SpotlightClipboardHistory,
                t.spotlight_clipboard_history,
                t.spotlight_clipboard_history_hint,
                true,
                &mut y,
            );
            y += 6.0;
            cards.push((
                CardKind::SpotlightCategories,
                RectF::new(content_x, cats_top, card_w, y - cats_top),
            ));
            y
        } else if page == Page::Launcher {
            let mut y = 68.0;
            let mut toggle = |control, label, subtitle: &'static str, divider, y: &mut f32| {
                let height = if subtitle.is_empty() {
                    TOGGLE_ROW_HEIGHT
                } else {
                    TOGGLE_ROW_HEIGHT_WITH_SUBTITLE
                };
                toggles.push(ToggleRow {
                    control,
                    label,
                    subtitle,
                    rect: RectF::new(inner_x, *y, inner_w, height),
                    divider,
                    enabled: true,
                });
                *y += height;
            };
            let mut section = |title: &'static str, y: &mut f32| {
                sections.push((title, RectF::new(content_x, *y, card_w, 18.0)));
                *y += 24.0;
                *y
            };
            let mut card = |kind, top: f32, y: &mut f32| {
                *y += 6.0;
                cards.push((kind, RectF::new(content_x, top, card_w, *y - top)));
                *y += 16.0;
            };

            let top = section(t.launcher_look, &mut y);
            let styles = LauncherStyle::ALL.map(|style| (Control::LauncherStyle(style), style.label(t)));
            let (row, bottom) = popup_row(
                Popup::LauncherStyle,
                t.launcher_style,
                &styles,
                inner_x,
                y,
                inner_w,
                true,
                false,
            );
            popups.push(row);
            y = bottom;
            toggle(
                Control::ToggleLauncherKey,
                t.launcher_key,
                t.launcher_key_hint,
                true,
                &mut y,
            );
            toggle(
                Control::ToggleLauncherIcon,
                t.launcher_icon,
                t.launcher_icon_hint,
                true,
                &mut y,
            );
            let sizes = LauncherSize::ALL.map(|size| (Control::LauncherSize(size), size.label(t)));
            let (row, bottom) = popup_row(
                Popup::LauncherSize,
                t.launcher_size,
                &sizes,
                inner_x,
                y,
                inner_w,
                true,
                true,
            );
            popups.push(row);
            y = bottom;
            toggle(
                Control::ToggleLauncherBlur,
                t.launcher_blur_dynamic,
                t.launcher_blur_dynamic_hint,
                true,
                &mut y,
            );
            sliders.push(SliderRow {
                id: SliderId::LauncherBlur,
                rect: RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT),
                divider: true,
            });
            y += SLIDER_ROW_HEIGHT;
            toggle(
                Control::ToggleLauncherAround,
                t.launcher_blur_around,
                t.launcher_blur_around_hint,
                true,
                &mut y,
            );
            toggle(
                Control::ToggleLauncherPower,
                t.launcher_show_power,
                "",
                true,
                &mut y,
            );
            card(CardKind::LauncherLook, top, &mut y);

            // A place for each tab: what is in it is picked there, so they are put in any order,
            // and left out, with no list to drag.
            let top = section(t.launcher_tabs, &mut y);
            let labels: [&'static str; LAUNCHER_PLACES] = [
                t.launcher_tab_first,
                t.launcher_tab_second,
                t.launcher_tab_third,
                t.launcher_tab_fourth,
                t.launcher_tab_fifth,
            ];
            for (at, label) in (0u8..).zip(labels) {
                let mut choices: Vec<_> = LauncherTab::ALL
                    .map(|tab| (Control::LauncherTab(at, Some(tab)), tab.label(t)))
                    .into();
                choices.push((Control::LauncherTab(at, None), t.launcher_tab_none));
                let id = Popup::LauncherTab(at);
                let (row, bottom) =
                    popup_row(id, label, &choices, inner_x, y, inner_w, true, at > 0);
                popups.push(row);
                y = bottom;
            }
            card(CardKind::LauncherTabs, top, &mut y);

            let top = section(t.launcher_home_section, &mut y);
            toggle(
                Control::ToggleLauncherMostUsed,
                t.launcher_show_most_used,
                "",
                false,
                &mut y,
            );
            toggle(
                Control::ToggleLauncherRecentFiles,
                t.launcher_show_recent_files,
                "",
                true,
                &mut y,
            );
            card(CardKind::LauncherHome, top, &mut y);

            let top = section(t.launcher_column, &mut y);
            toggle(
                Control::ToggleLauncherColumn,
                t.launcher_show_column,
                t.launcher_show_column_hint,
                false,
                &mut y,
            );
            let labels: [&'static str; LAUNCHER_PLACES] = [
                t.launcher_card_first,
                t.launcher_card_second,
                t.launcher_card_third,
                t.launcher_card_fourth,
                t.launcher_card_fifth,
            ];
            for (at, label) in (0u8..).zip(labels) {
                let mut choices: Vec<_> = LauncherCard::ALL
                    .map(|card| (Control::LauncherCard(at, Some(card)), card.label(t)))
                    .into();
                choices.push((Control::LauncherCard(at, None), t.launcher_card_none));
                let id = Popup::LauncherCard(at);
                let (row, bottom) = popup_row(id, label, &choices, inner_x, y, inner_w, true, true);
                popups.push(row);
                y = bottom;
            }
            card(CardKind::LauncherColumn, top, &mut y);

            let top = y;
            let height = TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            actions.push(ActionRow {
                label: t.launcher_reset_row,
                subtitle: t.launcher_reset_hint,
                dynamic_sub: None,
                rect: RectF::new(inner_x, y, inner_w, height),
                buttons: vec![(
                    Control::ResetLauncher,
                    t.reset,
                    RectF::new(inner_x + inner_w - 92.0, y + (height - 26.0) * 0.5, 92.0, 26.0),
                )],
                divider: false,
            });
            y += height;
            card(CardKind::LauncherReset, top, &mut y);
            y - 16.0
        } else if page == Page::Defaults {
            let mut y = 68.0;
            let btn_h = 26.0;
            for part in defaults_page::parts(t) {
                sections.push((part.title, RectF::new(content_x, y, card_w, 18.0)));
                y += 24.0;
                let top = y;
                for (index, row) in part.rows.into_iter().enumerate() {
                    let divider = index > 0;
                    match row {
                        defaults_page::Row::Switch {
                            control,
                            label,
                            subtitle,
                        } => {
                            let height = if subtitle.is_empty() {
                                TOGGLE_ROW_HEIGHT
                            } else {
                                TOGGLE_ROW_HEIGHT_WITH_SUBTITLE
                            };
                            toggles.push(ToggleRow {
                                control,
                                label,
                                subtitle,
                                rect: RectF::new(inner_x, y, inner_w, height),
                                divider,
                                enabled: true,
                            });
                            y += height;
                        }
                        defaults_page::Row::List { id, label, choices } => {
                            let (row, bottom) =
                                popup_row(id, label, &choices, inner_x, y, inner_w, true, divider);
                            popups.push(row);
                            y = bottom;
                        }
                        defaults_page::Row::Action {
                            control,
                            label,
                            subtitle,
                            dynamic_sub,
                            button,
                            width: btn_w,
                        } => {
                            let height = TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
                            let btn_y = y + (height - btn_h) * 0.5;
                            actions.push(ActionRow {
                                label,
                                subtitle,
                                dynamic_sub,
                                rect: RectF::new(inner_x, y, inner_w, height),
                                buttons: vec![(
                                    control,
                                    button,
                                    RectF::new(inner_x + inner_w - btn_w, btn_y, btn_w, btn_h),
                                )],
                                divider,
                            });
                            y += height;
                        }
                    }
                }
                y += 6.0;
                cards.push((part.card, RectF::new(content_x, top, card_w, y - top)));
                y += 16.0;
            }
            y - 16.0
        } else {
            // Wallpaper pane: live desktop wallpaper preview, image picker, fit mode & Light/Dark pair.
            let mut y = 68.0;
            sections.push((t.wallpaper_desktop, RectF::new(content_x, y, card_w, 18.0)));
            y += 24.0;
            let desktop_top = y;
            y += 14.0;
            let preview_w = inner_w.min(264.0);
            let preview_h = (preview_w * 0.58).round();
            let preview_x = inner_x + ((inner_w - preview_w) * 0.5).floor();
            wallpaper_hero = RectF::new(preview_x, y, preview_w, preview_h);
            y += preview_h + 12.0;

            let action_h = TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
            let btn_h = 26.0;
            let btn_w = 92.0;
            let btn_y = y + (action_h - btn_h) * 0.5;
            actions.push(ActionRow {
                label: t.wallpaper_picture,
                subtitle: "",
                dynamic_sub: Some(DynamicSubtitle::Current),
                rect: RectF::new(inner_x, y, inner_w, action_h),
                buttons: vec![(
                    Control::WallpaperBrowse,
                    t.wallpaper_choose,
                    RectF::new(inner_x + inner_w - btn_w, btn_y, btn_w, btn_h),
                )],
                divider: true,
            });
            y += action_h;

            let fit_choices: Vec<(Control, &'static str)> = WallpaperFit::ALL
                .into_iter()
                .map(|fit| (Control::WallpaperFit(fit), fit.label(t)))
                .collect();
            let (row, bottom) = popup_row(
                Popup::WallpaperFit,
                t.wallpaper_fit,
                &fit_choices,
                inner_x,
                y,
                inner_w,
                true,
                true,
            );
            popups.push(row);
            y = bottom + 6.0;
            cards.push((
                CardKind::WallpaperDesktop,
                RectF::new(content_x, desktop_top, card_w, y - desktop_top),
            ));

            y += 16.0;
            sections.push((
                t.wallpaper_dynamic_section,
                RectF::new(content_x, y, card_w, 18.0),
            ));
            y += 24.0;
            let dyn_top = y;
            toggles.push(ToggleRow {
                control: Control::WallpaperDynamic,
                label: t.wallpaper_dynamic,
                subtitle: t.wallpaper_dynamic_hint,
                rect: RectF::new(inner_x, y, inner_w, TOGGLE_ROW_HEIGHT_WITH_SUBTITLE),
                divider: false,
                enabled: true,
            });
            y += TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;

            for (control, label, sub_kind) in [
                (
                    Control::WallpaperPickLight,
                    t.wallpaper_light_row,
                    DynamicSubtitle::Light,
                ),
                (
                    Control::WallpaperPickDark,
                    t.wallpaper_dark_row,
                    DynamicSubtitle::Dark,
                ),
            ] {
                let by = y + (action_h - btn_h) * 0.5;
                actions.push(ActionRow {
                    label,
                    subtitle: "",
                    dynamic_sub: Some(sub_kind),
                    rect: RectF::new(inner_x, y, inner_w, action_h),
                    buttons: vec![(
                        control,
                        t.wallpaper_choose,
                        RectF::new(inner_x + inner_w - btn_w, by, btn_w, btn_h),
                    )],
                    divider: true,
                });
                y += action_h;
            }
            y += 6.0;
            cards.push((
                CardKind::WallpaperDynamic,
                RectF::new(content_x, dyn_top, card_w, y - dyn_top),
            ));
            y
        };

        let max_scroll = (y + 18.0 - h).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let map = |rect: RectF| {
            pixels(
                RectF::new(rect.x, rect.y - scroll, rect.width, rect.height),
                scale,
            )
        };
        for (_, rect) in &mut sections {
            *rect = map(*rect);
        }
        for (_, rect) in &mut cards {
            *rect = map(*rect);
        }
        for choice in &mut interface {
            choice.tile = map(choice.tile);
            choice.label = map(choice.label);
        }
        let appearance_divider = map(appearance_divider);
        let hero = map(hero);
        let wallpaper_hero = map(wallpaper_hero);
        for choice in &mut modes {
            choice.tile = map(choice.tile);
            choice.label = map(choice.label);
        }
        for (_, rect) in &mut presets {
            *rect = map(*rect);
        }
        preset_track = map(preset_track);
        for row in &mut colors {
            row.row = map(row.row);
            for (_, rect) in &mut row.swatches {
                *rect = map(*rect);
            }
        }
        for row in &mut sliders {
            row.rect = map(row.rect);
        }
        for row in &mut toggles {
            row.rect = map(row.rect);
        }
        for row in &mut popups {
            row.rect = map(row.rect);
            row.column = map(row.column);
            row.button = row.column;
        }
        for row in &mut actions {
            row.rect = map(row.rect);
            for (_, _, rect) in &mut row.buttons {
                *rect = map(*rect);
            }
        }
        for row in &mut statuses {
            row.rect = map(row.rect);
        }
        for row in &mut links {
            row.rect = map(row.rect);
            row.press = map(row.press);
        }

        let mut controls = Vec::with_capacity(42);
        for choice in &interface {
            controls.push((choice.control, choice_hit_rect(*choice)));
        }
        for choice in &modes {
            controls.push((choice.control, choice_hit_rect(*choice)));
        }
        controls.extend(presets.iter().copied());
        controls.extend(
            sliders
                .iter()
                .map(|row| (Control::Slider(row.id), row.rect)),
        );
        for row in &colors {
            controls.extend(row.swatches.iter().copied());
        }
        controls.extend(
            toggles
                .iter()
                .filter(|row| row.enabled)
                .map(|row| (row.control, row.rect)),
        );
        controls.extend(
            popups
                .iter()
                .filter(|row| row.enabled)
                .map(|row| (Control::Popup(row.id), row.button)),
        );
        for row in &actions {
            for &(control, _, rect) in &row.buttons {
                controls.push((control, rect));
            }
        }
        controls.extend(links.iter().map(|row| (Control::Open(row.opens), row.press)));
        controls.sort_unstable_by_key(|(_, rect)| (rect.y as i32, rect.x as i32));

        Self {
            strings: t,
            page,
            scale,
            compact,
            sidebar,
            lights,
            search,
            avatar,
            profile_name,
            profile_subtitle,
            sidebar_rows,
            pane,
            nav_pill,
            nav_back,
            nav_forward,
            title,
            viewport,
            sections,
            cards,
            interface,
            appearance_divider,
            hero,
            wallpaper_hero,
            modes,
            presets,
            preset_track,
            colors,
            sliders,
            toggles,
            popups,
            actions,
            statuses,
            links,
            controls,
            scroll,
            max_scroll,
        }
    }

    /// Draws each pop-up button in around the choice `appearance` has, given how wide a button
    /// is around a label.
    #[cfg(test)]
    pub fn fit_popups(&mut self, appearance: &Appearance, mut width: impl FnMut(&str) -> f32) {
        self.fit_popups_with(appearance, GeneralState::default(), &mut width);
    }

    /// Draws each pop-up button in around the choice `appearance` + `general` has.
    pub fn fit_popups_with(
        &mut self,
        appearance: &Appearance,
        general: GeneralState,
        mut width: impl FnMut(&str) -> f32,
    ) {
        for row in &mut self.popups {
            let Some(index) = row.chosen_with(appearance, general) else {
                continue;
            };
            let width = width(row.choices[index].1).min(row.column.width);
            row.button.x = row.column.right() - width;
            row.button.width = width;
            let button = Control::Popup(row.id);
            if let Some((_, rect)) = self.controls.iter_mut().find(|(id, _)| *id == button) {
                *rect = row.button;
            }
        }
    }

    pub fn popup(&self, id: Popup) -> Option<&PopupRow> {
        self.popups.iter().find(|row| row.id == id)
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Control> {
        self.viewport.contains(x, y).then_some(())?;
        self.controls
            .iter()
            .find_map(|&(control, rect)| rect.contains(x, y).then_some(control))
    }

    /// The pane a sidebar row under the pointer opens.
    pub fn page_at(&self, x: f32, y: f32) -> Option<Page> {
        self.sidebar_rows
            .iter()
            .find(|row| row.rect.contains(x, y))
            .and_then(|row| row.page)
    }

    /// Circular `×` clear button inside the right edge of the sidebar search capsule
    /// (matches [`mako_ui::widgets::text_field::draw_search_field`]).
    pub fn search_clear_rect(&self) -> RectF {
        mako_ui::widgets::text_field::search_clear_rect(self.search, self.scale)
    }

    /// Editable text rectangle inside the sidebar search capsule
    /// (matches [`mako_ui::widgets::text_field::draw_search_field`]).
    pub fn search_text_rect(&self, has_query: bool) -> RectF {
        mako_ui::widgets::text_field::search_text_rect(self.search, has_query, self.scale)
    }

    /// Bounding rectangle for the `index`-th search result row inside the sidebar, or `None` if
    /// compact or outside the sidebar's bottom edge.
    pub fn search_result_rect(&self, index: usize) -> Option<RectF> {
        if self.compact {
            return None;
        }
        let s = self.scale;
        let row_h = (40.0 * s).round();
        let stride = row_h + (3.0 * s).round();
        let y = self.search.bottom() + (12.0 * s).round() + index as f32 * stride;
        if y + row_h > self.sidebar.bottom() - 6.0 * s {
            return None;
        }
        Some(snap(RectF::new(
            self.sidebar.x + 8.0 * s,
            y,
            (self.sidebar.width - 16.0 * s).max(1.0),
            row_h,
        )))
    }

    /// Hit-tests `count` search results inside the sidebar and returns the matching result index.
    pub fn search_result_at(&self, count: usize, x: f32, y: f32) -> Option<usize> {
        for index in 0..count {
            let rect = self.search_result_rect(index)?;
            if rect.contains(x, y) {
                return Some(index);
            }
        }
        None
    }

    /// The history button of the toolbar pill under the pointer.
    pub fn nav_at(&self, x: f32, y: f32) -> Option<NavButton> {
        if self.nav_back.contains(x, y) {
            Some(NavButton::Back)
        } else if self.nav_forward.contains(x, y) {
            Some(NavButton::Forward)
        } else {
            None
        }
    }

    pub fn window_button(&self, x: f32, y: f32) -> Option<WindowButton> {
        [
            (self.lights.close, WindowButton::Close),
            (self.lights.minimize, WindowButton::Minimize),
            (self.lights.maximize, WindowButton::Maximize),
        ]
        .into_iter()
        .find_map(|(rect, button)| rect.contains(x, y).then_some(button))
    }

    /// The switch at the end of a toggle row.
    pub fn switch_rect(&self, row: RectF) -> RectF {
        let w = (switch::TRACK_WIDTH * self.scale).round();
        let h = (switch::TRACK_HEIGHT * self.scale).round();
        RectF::new(row.right() - w, (row.center_y() - h * 0.5).round(), w, h)
    }

    /// The rail of a slider row; its `y` is the rail's centre line, which the row's label and
    /// value share.
    pub fn slider_track(&self, row: RectF) -> RectF {
        let x = (row.x + (row.width * 0.42).min(190.0 * self.scale)).round();
        let available = row.right() - x;
        let value_width = (60.0 * self.scale).min(available * 0.35);
        RectF::new(
            x,
            (row.y + SLIDER_RAIL_Y * self.scale).round(),
            (available - value_width).max(1.0).round(),
            3.5 * self.scale,
        )
    }
}

/// The widest the cards get, however wide the window.
const CONTENT_MAX_WIDTH: f32 = 720.0;
/// A slider row: label, value and rail on one line, the end captions under the rail.
const SLIDER_ROW_HEIGHT: f32 = 54.0;
/// Where the rail runs, down from the top of its row.
const SLIDER_RAIL_Y: f32 = 21.0;
const TOGGLE_ROW_HEIGHT: f32 = 42.0;
const TOGGLE_ROW_HEIGHT_WITH_SUBTITLE: f32 = 54.0;

/// Where a page made of parts (`desktop_page::Part`) puts what it lays out.
struct PartSinks<'a> {
    sections: &'a mut Vec<(&'static str, RectF)>,
    cards: &'a mut Vec<(CardKind, RectF)>,
    toggles: &'a mut Vec<ToggleRow>,
    popups: &'a mut Vec<PopupRow>,
    sliders: &'a mut Vec<SliderRow>,
    actions: &'a mut Vec<ActionRow>,
}

/// Lays `parts` out from `y` down, each a titled card of rows, and returns where they end.
/// `columns` is where the cards are and where their rows are: `(card_x, card_w, row_x, row_w)`.
fn lay_out_parts(
    parts: Vec<desktop_page::Part>,
    mut y: f32,
    (content_x, card_w, inner_x, inner_w): (f32, f32, f32, f32),
    sink: &mut PartSinks<'_>,
) -> f32 {
    for (index, part) in parts.into_iter().enumerate() {
        if index > 0 {
            y += 16.0;
        }
        sink.sections.push((part.title, RectF::new(content_x, y, card_w, 18.0)));
        y += 24.0;
        let top = y;
        if matches!(part.rows.first(), Some(desktop_page::Row::Slider(_))) {
            y += 4.0;
        }
        for (index, row) in part.rows.into_iter().enumerate() {
            let divider = index > 0;
            match row {
                desktop_page::Row::Switch(control, label, subtitle) => {
                    let height = if subtitle.is_empty() {
                        TOGGLE_ROW_HEIGHT
                    } else {
                        TOGGLE_ROW_HEIGHT_WITH_SUBTITLE
                    };
                    sink.toggles.push(ToggleRow {
                        control,
                        label,
                        subtitle,
                        rect: RectF::new(inner_x, y, inner_w, height),
                        divider,
                        enabled: true,
                    });
                    y += height;
                }
                desktop_page::Row::List(id, label, choices) => {
                    let (row, bottom) =
                        popup_row(id, label, &choices, inner_x, y, inner_w, true, divider);
                    sink.popups.push(row);
                    y = bottom;
                }
                desktop_page::Row::Slider(id) => {
                    sink.sliders.push(SliderRow {
                        id,
                        rect: RectF::new(inner_x, y, inner_w, SLIDER_ROW_HEIGHT),
                        divider,
                    });
                    y += SLIDER_ROW_HEIGHT;
                }
                desktop_page::Row::Button(control, label, subtitle, says) => {
                    let height = TOGGLE_ROW_HEIGHT_WITH_SUBTITLE;
                    let button = RectF::new(
                        inner_x + inner_w - 92.0,
                        y + (height - 26.0) * 0.5,
                        92.0,
                        26.0,
                    );
                    sink.actions.push(ActionRow {
                        label,
                        subtitle,
                        dynamic_sub: None,
                        rect: RectF::new(inner_x, y, inner_w, height),
                        buttons: vec![(control, says, button)],
                        divider,
                    });
                    y += height;
                }
            }
        }
        y += 6.0;
        sink.cards.push((part.card, RectF::new(content_x, top, card_w, y - top)));
    }
    y
}

/// A label on the left and a pop-up button on the right of one row.
#[allow(clippy::too_many_arguments)]
fn popup_row(
    id: Popup,
    label: &'static str,
    choices: &[(Control, &'static str)],
    x: f32,
    y: f32,
    width: f32,
    enabled: bool,
    divider: bool,
) -> (PopupRow, f32) {
    let height = TOGGLE_ROW_HEIGHT;
    let column_w = width * 0.56;
    let column = RectF::new(
        // The chevrons line up with the switches: the capsule around them reaches past.
        x + width + popup::CHEVRON_PAD - column_w,
        y + (height - popup::BUTTON_HEIGHT) * 0.5,
        column_w,
        popup::BUTTON_HEIGHT,
    );
    let row = PopupRow {
        id,
        label,
        rect: RectF::new(x, y, width, height),
        column,
        button: column,
        choices: choices.to_vec(),
        divider,
        enabled,
    };
    (row, y + height)
}

fn choice_hit_rect(choice: TileChoice) -> RectF {
    RectF::new(
        choice.tile.x,
        choice.tile.y,
        choice.tile.width,
        choice.label.bottom() - choice.tile.y,
    )
}

/// Builds a responsive row of miniature visual tiles with captions underneath.
#[allow(clippy::too_many_arguments)]
fn tile_grid(
    controls: &[Control],
    x: f32,
    y: f32,
    width: f32,
    min_tile: f32,
    gap: f32,
    tile_h: f32,
    label_h: f32,
    row_gap: f32,
) -> (Vec<TileChoice>, f32) {
    let columns = (((width + gap) / (min_tile + gap)).floor() as usize).clamp(1, controls.len());
    let cell = (width - gap * (columns - 1) as f32) / columns as f32;
    let mut choices = Vec::with_capacity(controls.len());
    for (index, control) in controls.iter().copied().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let tile = RectF::new(
            x + column as f32 * (cell + gap),
            y + row as f32 * (tile_h + label_h + row_gap),
            cell,
            tile_h,
        );
        choices.push(TileChoice {
            control,
            tile,
            // A long name goes a little into the gap to each side.
            label: RectF::new(tile.x - gap * 0.4, tile.bottom() + 2.0, tile.width + gap * 0.8, label_h),
        });
    }
    let rows = controls.len().div_ceil(columns) as f32;
    (
        choices,
        y + rows * (tile_h + label_h) + (rows - 1.0).max(0.0) * row_gap,
    )
}

fn color_row(
    kind: ColorKind,
    label: &'static str,
    x: f32,
    y: f32,
    width: f32,
    label_width: f32,
) -> (ColorRow, f32) {
    let value_width = 72.0;
    let stride = 21.0;
    let available = (width - label_width - value_width - 10.0).max(stride);
    let columns = ((available / stride).floor() as usize).clamp(1, 9);
    let rows = 9usize.div_ceil(columns);
    let height = (14.0 + rows as f32 * stride).max(42.0);
    let swatch_x = x + (width - value_width - columns as f32 * stride - 8.0).max(label_width);
    let swatch_y = y + (height - (rows as f32 * stride - 6.0)) * 0.5;
    let mut swatches = Vec::with_capacity(9);
    for (index, color) in AccentColor::ALL.into_iter().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let control = match kind {
            ColorKind::Accent => Control::Accent(color),
            ColorKind::Tint => Control::Tint(color),
        };
        swatches.push((
            control,
            RectF::new(
                swatch_x + column as f32 * stride,
                swatch_y + row as f32 * stride,
                18.0,
                18.0,
            ),
        ));
    }
    let row = ColorRow {
        kind,
        label,
        row: RectF::new(x, y, width, height),
        swatches,
    };
    (row, y + height)
}

fn pixels(r: RectF, scale: f32) -> RectF {
    let x = (r.x * scale).round();
    let y = (r.y * scale).round();
    RectF::new(
        x,
        y,
        (r.right() * scale).round() - x,
        (r.bottom() * scale).round() - y,
    )
}

fn snap(r: RectF) -> RectF {
    let x = r.x.round();
    let y = r.y.round();
    RectF::new(
        x,
        y,
        (r.right().round() - x).max(1.0),
        (r.bottom().round() - y).max(1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::i18n::en_us::SETTINGS;

    const ENGLISH: &SettingsStrings = &SETTINGS;

    #[test]
    fn sidebar_contents_are_inset_and_appearance_thumbnails_stay_in_one_right_aligned_row() {
        for (width, height, dpi) in [(780, 720, 1.0), (975, 900, 1.25), (680, 420, 1.0)] {
            let layout = Layout::new(width, height, dpi, 0.0, Page::Appearance, ENGLISH);
            assert!(layout.sidebar.x >= 6.0 * dpi && layout.sidebar.y >= 6.0 * dpi);
            assert!(layout.sidebar.bottom() <= height as f32 - 6.0 * dpi);
            assert!(layout.pane.x > layout.sidebar.right());
            let [light, dark, auto] = layout.interface.as_slice() else {
                panic!("expected three appearance thumbnails");
            };
            assert_eq!(light.tile.y, dark.tile.y);
            assert_eq!(dark.tile.y, auto.tile.y);
            assert!(light.tile.x > layout.pane.x + 80.0 * dpi);
            assert!(auto.tile.right() > width as f32 - 40.0 * dpi);
            assert!(light.tile.width <= 86.0 * dpi);
            assert!(layout.hero.width < layout.pane.width * 0.66);
            assert!((layout.hero.right() - auto.tile.right()).abs() <= 1.0);
            let color = &layout.colors[0];
            assert!(color.row.y > layout.sliders[0].rect.bottom());
            assert!(layout.modes[0].tile.y > color.row.bottom());
        }
    }

    #[test]
    fn controls_and_titlebar_share_physical_pixels_at_each_dpi() {
        for dpi in [1.0, 1.25, 1.5, 2.0] {
            let width = (780.0 * dpi) as u32;
            let height = (720.0 * dpi) as u32;
            let layout = Layout::new(width, height, dpi, 0.0, Page::Appearance, ENGLISH);
            let light = layout.lights.close;
            assert!((light.center_y() - 30.0 * dpi).abs() <= 1.0);
            for &(control, rect) in &layout.controls {
                assert_eq!(rect.x.fract(), 0.0);
                assert_eq!(rect.y.fract(), 0.0);
                assert!(rect.right() <= width as f32);
                if layout.viewport.contains(rect.center_x(), rect.center_y()) {
                    assert_eq!(layout.hit(rect.center_x(), rect.center_y()), Some(control));
                }
            }
            let end = Layout::new(width, height, dpi, f32::MAX, Page::Appearance, ENGLISH);
            let &(control, shadow) = end.controls.last().unwrap();
            assert_eq!(end.hit(shadow.center_x(), shadow.center_y()), Some(control));
            assert!(end.hit(shadow.center_x(), end.viewport.y - 1.0).is_none());
            assert_eq!(layout.sidebar_rows.len(), 19);
            assert!(
                layout
                    .sidebar_rows
                    .iter()
                    .all(|row| row.rect.bottom() <= layout.sidebar.bottom() - 4.0 * dpi)
            );
            assert_eq!(
                layout
                    .sidebar_rows
                    .iter()
                    .filter(|row| row.active)
                    .map(|row| row.label)
                    .collect::<Vec<_>>(),
                vec!["Appearance"]
            );
            assert!(layout.search.bottom() > layout.lights.close.bottom());
            assert!(layout.avatar.bottom() < layout.sidebar_rows[0].rect.y);
            assert_eq!(layout.interface.len(), 3);
            assert_eq!(layout.modes.len(), 5);
            assert_eq!(layout.presets.len(), 5);
            assert_eq!(layout.sliders.len(), 8);
            assert_eq!(layout.colors.len(), 2);
            // The window animation switches live in Desktop & Dock now; Motion has Reduce motion.
            assert_eq!(layout.toggles.len(), 1);
            assert_eq!(layout.toggles[0].control, Control::ToggleReduceMotion);
            assert!(layout.popups.is_empty());
            assert_eq!(layout.controls.len(), 40);
        }
    }

    #[test]
    fn desktop_and_dock_opens_from_the_sidebar_with_only_working_options_interactive() {
        for dpi in [1.0, 1.5, 2.0] {
            let (width, height) = ((780.0 * dpi) as u32, (720.0 * dpi) as u32);
            let appearance = Layout::new(width, height, dpi, 0.0, Page::Appearance, ENGLISH);
            let row = appearance
                .sidebar_rows
                .iter()
                .find(|row| row.label == "Desktop & Dock")
                .unwrap();
            assert_eq!(
                appearance.page_at(row.rect.center_x(), row.rect.center_y()),
                Some(Page::DesktopDock)
            );
            // Panes Settings does not have yet open nothing.
            let wifi = &appearance.sidebar_rows[0];
            assert_eq!(
                appearance.page_at(wifi.rect.center_x(), wifi.rect.center_y()),
                None
            );

            let dock = Layout::new(width, height, dpi, 0.0, Page::DesktopDock, ENGLISH);
            let active: Vec<_> = dock
                .sidebar_rows
                .iter()
                .filter(|row| row.active)
                .map(|row| row.label)
                .collect();
            assert_eq!(active, vec!["Desktop & Dock"]);
            assert!(dock.interface.is_empty() && dock.modes.is_empty() && dock.colors.is_empty());
            assert_eq!(
                dock.sliders.iter().map(|row| row.id).collect::<Vec<_>>(),
                vec![
                    SliderId::DockSize,
                    SliderId::DockMagnification,
                    SliderId::DockEdgeGap,
                    SliderId::DockRevealDelay,
                    SliderId::DockEdgeBrightness,
                    SliderId::DockEdgeWidth,
                    SliderId::DockEdgeCorners,
                    SliderId::Windows(WindowsSlider::SizePercent),
                ]
            );
            let controls: Vec<_> = dock.controls.iter().map(|&(control, _)| control).collect();
            for wanted in [
                Control::Slider(SliderId::DockSize),
                Control::Slider(SliderId::DockMagnification),
                Control::Slider(SliderId::DockEdgeGap),
                Control::Slider(SliderId::DockRevealDelay),
                Control::Popup(Popup::DockPosition),
                Control::Popup(Popup::Minimize),
                Control::Popup(Popup::DockHide),
                Control::Popup(Popup::DockDisplays),
                Control::Popup(Popup::DockApps),
                Control::Popup(Popup::DockEdgeLight),
                Control::Slider(SliderId::DockEdgeBrightness),
                Control::Slider(SliderId::DockEdgeWidth),
                Control::Slider(SliderId::DockEdgeCorners),
                Control::ResetDockEdge,
                Control::ToggleLaunchBounce,
                Control::ToggleIndicators,
                Control::ToggleRecents,
                Control::ToggleMinimizeIntoIcon,
                Control::ToggleAppIcons,
                Control::ToggleAnimations,
                Control::ToggleTopScale,
                Control::ToggleSystemHud,
                Control::ToggleMediaHud,
                Control::ToggleWindowSwitcher,
                Control::ToggleWindowTiling,
                Control::ToggleWindowButtons,
                Control::Windows(WindowsControl::CenterNew),
                Control::Windows(WindowsControl::OneApp),
                Control::Popup(Popup::Windows(WindowsPopup::Size)),
                Control::Mission(MissionControl::GroupByApp),
                Control::Mission(MissionControl::WinTab),
                Control::Popup(Popup::Mission(MissionPopup::Keys)),
                Control::Popup(Popup::Mission(MissionPopup::Corner(shell_core::ScreenCorner::TopLeft))),
                Control::Popup(Popup::Mission(MissionPopup::Corner(
                    shell_core::ScreenCorner::BottomRight,
                ))),
            ] {
                assert!(controls.contains(&wanted), "{wanted:?} is interactive");
            }
            // What Mako cannot do yet is shown but never hit or focused.
            assert!(!controls.iter().any(|control| {
                matches!(
                    control,
                    Control::Unavailable(_) | Control::Popup(Popup::TitleBarDoubleClick)
                )
            }));
            // Its own seven, the size of new windows, Mission Control's keys and the four corners.
            assert_eq!(dock.popups.len(), 13);
            for (id, choices) in [
                (
                    Popup::DockPosition,
                    &[DockPosition::Left, DockPosition::Bottom, DockPosition::Right]
                        .map(Control::DockPosition)[..],
                ),
                (
                    Popup::Minimize,
                    &[MinimizeEffect::Genie, MinimizeEffect::Scale].map(Control::Minimize)[..],
                ),
                (
                    Popup::DockHide,
                    &[
                        DockHideMode::Never,
                        DockHideMode::Always,
                        DockHideMode::WhenCovered,
                    ]
                    .map(Control::DockHide)[..],
                ),
                (
                    Popup::DockDisplays,
                    &[DockDisplays::Main, DockDisplays::All].map(Control::DockDisplays)[..],
                ),
                (
                    Popup::DockApps,
                    &[DockAppsScope::AllDisplays, DockAppsScope::ThisDisplay]
                        .map(Control::DockApps)[..],
                ),
            ] {
                assert_eq!(listed(&dock, id), choices);
            }
            assert!(
                dock.toggles.iter().all(|row| row.enabled),
                "every switch works, minimizing into the app's icon too"
            );
            assert!(
                dock.toggles
                    .iter()
                    .any(|row| row.control == Control::ToggleMinimizeIntoIcon),
                "minimizing into the app's icon is a switch"
            );
            // Auto-hide sits where macOS has it: after minimizing into the icon, before the
            // launch animation.
            let row_y = |label: &str| {
                dock.toggles
                    .iter()
                    .find(|row| row.label == label)
                    .map(|row| row.rect.y)
                    .unwrap()
            };
            let hide = dock.popup(Popup::DockHide).unwrap();
            assert_eq!(hide.label, "Automatically hide the Dock");
            assert!(row_y("Minimize windows into application icon") < hide.rect.y);
            assert!(hide.rect.bottom() <= row_y("Animate opening applications"));
            // The displays rows follow it, still inside the Dock card.
            let popup_y = |id: Popup| dock.popup(id).unwrap().rect.y;
            assert!(hide.rect.y < popup_y(Popup::DockDisplays));
            assert!(popup_y(Popup::DockDisplays) < popup_y(Popup::DockApps));
            assert!(popup_y(Popup::DockApps) < row_y("Animate opening applications"));
            for &(control, rect) in &dock.controls {
                assert_eq!(rect.x.fract(), 0.0);
                assert!(rect.right() <= width as f32);
                if dock.viewport.contains(rect.center_x(), rect.center_y()) {
                    assert_eq!(dock.hit(rect.center_x(), rect.center_y()), Some(control));
                }
            }
            // Buttons stay on the right of the label, in the middle of their row.
            for row in &dock.popups {
                assert!(row.button.x > row.rect.x + row.rect.width * 0.3);
                assert!((row.button.center_y() - row.rect.center_y()).abs() <= 1.0);
            }
        }
    }

    #[test]
    fn menu_bar_opens_from_the_sidebar_with_every_bar_option() {
        for dpi in [1.0, 1.5, 2.0] {
            let (width, height) = ((780.0 * dpi) as u32, (720.0 * dpi) as u32);
            let appearance = Layout::new(width, height, dpi, 0.0, Page::Appearance, ENGLISH);
            let row = appearance
                .sidebar_rows
                .iter()
                .find(|row| row.label == "Menu Bar")
                .unwrap();
            assert_eq!(
                appearance.page_at(row.rect.center_x(), row.rect.center_y()),
                Some(Page::MenuBar)
            );

            let bar = Layout::new(width, height, dpi, 0.0, Page::MenuBar, ENGLISH);
            let active: Vec<_> = bar
                .sidebar_rows
                .iter()
                .filter(|row| row.active)
                .map(|row| row.label)
                .collect();
            assert_eq!(active, vec!["Menu Bar"]);
            assert!(bar.interface.is_empty() && bar.colors.is_empty());
            let controls: Vec<_> = bar.controls.iter().map(|&(control, _)| control).collect();
            for wanted in [
                Control::MenuBarShow,
                Control::Slider(SliderId::MenuBarRevealDelay),
                Control::Popup(Popup::MenuBarStyle),
                Control::Popup(Popup::MenuBarShape),
                Control::Popup(Popup::MenuBarBackground),
                Control::Slider(SliderId::MenuBarOpacity),
                Control::Slider(SliderId::MenuBarBlur),
                Control::Popup(Popup::MenuBarTint),
                Control::Popup(Popup::MenuBarTone),
                Control::Popup(Popup::MenuBarHide),
                Control::Popup(Popup::MenuBarDisplays),
                Control::Popup(Popup::MenuBarBattery),
                Control::MenuBarBatteryPercentage,
                Control::Popup(Popup::MenuBarClock),
                Control::MenuBarLiveTimer,
                Control::MenuBarNowPlaying,
            ] {
                assert_eq!(
                    controls
                        .iter()
                        .filter(|&&control| control == wanted)
                        .count(),
                    1,
                    "{wanted:?} is interactive once"
                );
                let rect = bar.controls.iter().find(|(c, _)| *c == wanted).unwrap().1;
                assert!(rect.width > 0.0 && rect.height > 0.0);
                if bar.viewport.contains(rect.center_x(), rect.center_y()) {
                    assert_eq!(bar.hit(rect.center_x(), rect.center_y()), Some(wanted));
                }
            }
            for (id, choices) in [
                (
                    Popup::MenuBarHide,
                    &MenuBarHideMode::ALL.map(Control::MenuBarHide)[..],
                ),
                (
                    Popup::MenuBarDisplays,
                    &[false, true].map(Control::MenuBarDisplays)[..],
                ),
                (
                    Popup::MenuBarBattery,
                    &[
                        BatteryDisplayMode::Auto,
                        BatteryDisplayMode::Always,
                        BatteryDisplayMode::Never,
                    ]
                    .map(Control::MenuBarBattery)[..],
                ),
                (
                    Popup::MenuBarClock,
                    &[None, Some(false), Some(true)].map(Control::MenuBarClock)[..],
                ),
            ] {
                assert_eq!(listed(&bar, id), choices);
            }
            // Every row sits inside its card.
            for row in &bar.popups {
                let (x, y) = (row.button.center_x(), row.button.center_y());
                assert!(
                    bar.cards.iter().any(|(_, card)| card.contains(x, y)),
                    "{} is inside a card",
                    row.label
                );
            }
        }
    }

    #[test]
    fn spotlight_and_wallpaper_pages_open_from_sidebar_with_all_controls() {
        for dpi in [1.0, 1.5, 2.0] {
            let (width, height) = ((780.0 * dpi) as u32, (720.0 * dpi) as u32);
            let appearance = Layout::new(width, height, dpi, 0.0, Page::Appearance, ENGLISH);
            for (label, page) in [("Spotlight", Page::Spotlight), ("Wallpaper", Page::Wallpaper)] {
                let row = appearance
                    .sidebar_rows
                    .iter()
                    .find(|row| row.label == label)
                    .unwrap();
                assert_eq!(
                    appearance.page_at(row.rect.center_x(), row.rect.center_y()),
                    Some(page)
                );
            }

            let spot = Layout::new(width, height, dpi, 0.0, Page::Spotlight, ENGLISH);
            for wanted in [
                Control::SpotlightHotkey,
                Control::Popup(Popup::SpotlightShortcut),
                Control::SpotlightQuickActions,
                Control::SpotlightOpenWindows,
                Control::SpotlightClipboardHistory,
            ] {
                assert!(
                    spot.controls.iter().any(|(c, _)| *c == wanted),
                    "missing {wanted:?} on Spotlight page"
                );
            }

            let wall = Layout::new(width, height, dpi, 0.0, Page::Wallpaper, ENGLISH);
            assert!(wall.wallpaper_hero.width > 0.0 && wall.wallpaper_hero.height > 0.0);
            for wanted in [
                Control::WallpaperBrowse,
                Control::Popup(Popup::WallpaperFit),
                Control::WallpaperDynamic,
                Control::WallpaperPickLight,
                Control::WallpaperPickDark,
            ] {
                assert!(
                    wall.controls.iter().any(|(c, _)| *c == wanted),
                    "missing {wanted:?} on Wallpaper page"
                );
            }
        }
    }

    #[test]
    fn general_chooses_the_language_by_names_one_can_read_from_any_other() {
        for lang in Language::ALL {
            let t = shell_core::i18n::settings_strings(lang);
            let start = Layout::new(780, 720, 1.0, 0.0, Page::default(), t);
            let row = start
                .sidebar_rows
                .iter()
                .find(|row| row.label == t.general)
                .unwrap();
            assert_eq!(
                start.page_at(row.rect.center_x(), row.rect.center_y()),
                Some(Page::General)
            );

            let general = Layout::new(780, 720, 1.0, 0.0, Page::General, t);
            assert_eq!(
                general.popup(Popup::Language).unwrap().choices,
                [
                    (
                        Control::Language(LanguagePreference::Auto),
                        t.language_system
                    ),
                    (Control::Language(LanguagePreference::EnUs), "English"),
                    (Control::Language(LanguagePreference::DeDe), "Deutsch"),
                    (
                        Control::Language(LanguagePreference::EsEs),
                        Language::EsEs.native_name()
                    ),
                    (
                        Control::Language(LanguagePreference::FrFr),
                        Language::FrFr.native_name()
                    ),
                    (Control::Language(LanguagePreference::ItIt), "Italiano"),
                    (
                        Control::Language(LanguagePreference::PtBr),
                        Language::PtBr.native_name()
                    ),
                ]
            );
            for (control, rect) in &general.controls {
                assert_eq!(
                    general.hit(rect.center_x(), rect.center_y()),
                    Some(*control)
                );
            }
        }
    }

    #[test]
    fn every_pane_has_the_same_shape_in_every_language() {
        for page in [
            Page::General,
            Page::Appearance,
            Page::DesktopDock,
            Page::Desktop,
            Page::MenuBar,
            Page::Island,
        ] {
            let [first, rest @ ..] = Language::ALL.map(|lang| {
                let t = shell_core::i18n::settings_strings(lang);
                Layout::new(780, 720, 1.0, 0.0, page, t)
            });
            for other in rest {
                assert_eq!(first.controls, other.controls, "{page:?}");
                assert_eq!(first.max_scroll, other.max_scroll, "{page:?}");
            }
        }
    }

    #[test]
    fn a_maximized_window_keeps_the_cards_readable_and_in_the_middle() {
        for (scale, page) in [1.0f32, 1.25, 2.0]
            .into_iter()
            .flat_map(|s| [(s, Page::Appearance), (s, Page::MenuBar)])
        {
            let layout = Layout::new(
                (1920.0 * scale) as u32,
                (1052.0 * scale) as u32,
                scale,
                0.0,
                page,
                ENGLISH,
            );
            let pane = layout.pane;
            for (_, card) in &layout.cards {
                assert!(
                    (card.width - CONTENT_MAX_WIDTH * scale).abs() <= 1.0,
                    "{page:?}"
                );
                let (left, right) = (card.x - pane.x, pane.right() - card.right());
                // The margins of a narrow window differ by 4, as the scroll bar is on the right.
                assert!((left - right).abs() <= 6.0 * scale, "{left} and {right}");
            }
            for (control, rect) in &layout.controls {
                let card = layout.cards[0].1;
                assert!(
                    rect.x >= card.x && rect.right() <= card.right(),
                    "{control:?} is outside the cards"
                );
            }
        }
        // As wide as it opens, they still reach both margins.
        let layout = Layout::new(782, 720, 1.0, 0.0, Page::Appearance, ENGLISH);
        assert_eq!(layout.cards[0].1.x, layout.pane.x + 16.0);
        assert_eq!(layout.cards[0].1.right(), layout.pane.right() - 20.0);
    }

    #[test]
    fn menu_bar_switches_read_the_bar_settings() {
        let mut appearance = Appearance::default();
        assert_eq!(
            Control::MenuBarShow.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::SpotlightHotkey.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::SpotlightQuickActions.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::MenuBarLiveTimer.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::MenuBarBatteryPercentage.toggle_state(&appearance),
            Some((false, false))
        );
        // No battery shown, or no bar at all: the percentage switch dims.
        appearance.menu_bar.show_battery = BatteryDisplayMode::Never;
        assert_eq!(
            Control::MenuBarBatteryPercentage.toggle_state(&appearance),
            Some((false, true))
        );
        appearance.menu_bar.show_battery = BatteryDisplayMode::Always;
        appearance.menu_bar.enabled = false;
        assert_eq!(
            Control::MenuBarShow.toggle_state(&appearance),
            Some((false, false))
        );
        assert_eq!(
            Control::MenuBarBatteryPercentage.toggle_state(&appearance),
            Some((false, true))
        );
        assert_eq!(
            Control::MenuBarLiveTimer.toggle_state(&appearance),
            Some((true, true))
        );
        // Spotlight quick actions remain usable via Alt+Space even with the menu bar hidden.
        assert_eq!(
            Control::SpotlightQuickActions.toggle_state(&appearance),
            Some((true, false))
        );
        // Choices are not switches.
        assert_eq!(Control::MenuBarClock(None).toggle_state(&appearance), None);
        assert_eq!(
            Control::MenuBarNextEvent(MenuBarEventMode::Upcoming).toggle_state(&appearance),
            None
        );
    }

    #[test]
    fn system_overlay_switches_read_state_and_stay_independent_of_animations() {
        let mut appearance = Appearance::default();
        assert_eq!(
            Control::ToggleSystemHud.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::ToggleMediaHud.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::ToggleWindowSwitcher.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::ToggleWindowTiling.toggle_state(&appearance),
            Some((true, false))
        );
        // Turning off window animations does not dim the HUD, Media, Switcher, or Tiling toggles.
        appearance.animations.enabled = false;
        assert_eq!(
            Control::ToggleTopScale.toggle_state(&appearance),
            Some((true, true))
        );
        assert_eq!(
            Control::ToggleSystemHud.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::ToggleMediaHud.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::ToggleWindowSwitcher.toggle_state(&appearance),
            Some((true, false))
        );
        assert_eq!(
            Control::ToggleWindowTiling.toggle_state(&appearance),
            Some((true, false))
        );
        appearance.dock.show_system_hud = false;
        appearance.dock.show_media_hud = false;
        appearance.dock.show_window_switcher = false;
        appearance.dock.show_window_tiling = false;
        assert_eq!(
            Control::ToggleLauncherKey.toggle_state(&appearance),
            Some((true, false))
        );
        appearance.dock.launcher_key = false;
        assert_eq!(
            Control::ToggleLauncherKey.toggle_state(&appearance),
            Some((false, false))
        );
        assert_eq!(
            Control::ToggleSystemHud.toggle_state(&appearance),
            Some((false, false))
        );
        assert_eq!(
            Control::ToggleMediaHud.toggle_state(&appearance),
            Some((false, false))
        );
        assert_eq!(
            Control::ToggleWindowSwitcher.toggle_state(&appearance),
            Some((false, false))
        );
        assert_eq!(
            Control::ToggleWindowTiling.toggle_state(&appearance),
            Some((false, false))
        );
    }

    /// The choices of a row's list.
    fn listed(layout: &Layout, id: Popup) -> Vec<Control> {
        let choices = &layout.popup(id).unwrap().choices;
        choices.iter().map(|&(control, _)| control).collect()
    }

    #[test]
    fn popup_buttons_shrink_around_their_choice_and_are_hit_only_there() {
        let mut appearance = Appearance::default();
        for scale in [1.0, 1.5, 2.0] {
            let (width, height) = ((782.0 * scale) as u32, (720.0 * scale) as u32);
            let mut layout = Layout::new(width, height, scale, 0.0, Page::DesktopDock, ENGLISH);
            let column = layout.popup(Popup::DockHide).unwrap().button;
            for mode in DockHideMode::ALL {
                appearance.dock.hide_mode = mode;
                let fitted = |label: &str| label.len() as f32 * 7.0 * scale;
                layout.fit_popups(&appearance, fitted);
                let button = layout.popup(Popup::DockHide).unwrap().button;
                assert_eq!(button.width, fitted(mode.label(ENGLISH)));
                assert_eq!(button.right(), column.right(), "kept to the right");
                assert_eq!(
                    layout.hit(button.center_x(), button.center_y()),
                    Some(Control::Popup(Popup::DockHide))
                );
                assert_eq!(layout.hit(button.x - 2.0, button.center_y()), None);
            }
            // Never wider than its column, whatever it says.
            layout.fit_popups(&appearance, |_| 9000.0);
            assert_eq!(layout.popup(Popup::DockHide).unwrap().button, column);
        }
    }

    #[test]
    fn every_list_has_its_choice_and_dims_when_it_does_not_apply() {
        let mut appearance = Appearance::default();
        appearance.dock.displays = DockDisplays::All;
        appearance.windows.center_new = true;
        let rows: Vec<PopupRow> = [Page::General, Page::DesktopDock, Page::MenuBar]
            .into_iter()
            .flat_map(|page| Layout::new(782, 720, 1.0, 0.0, page, ENGLISH).popups)
            .collect();
        for row in &rows {
            assert!(row.chosen(&appearance).is_some(), "{:?}", row.id);
            assert_eq!(row.dimmed(&appearance), !row.enabled, "{:?}", row.id);
        }
        appearance.animations.enabled = false;
        appearance.dock.displays = DockDisplays::Main;
        appearance.menu_bar.enabled = false;
        let live: Vec<_> = rows
            .iter()
            .filter(|row| !row.dimmed(&appearance))
            .map(|row| row.id)
            .collect();
        assert_eq!(
            live,
            [
                Popup::Language,
                Popup::DockPosition,
                Popup::DockHide,
                Popup::DockDisplays,
                Popup::DockEdgeLight,
                Popup::Windows(WindowsPopup::Size),
                Popup::Mission(MissionPopup::Keys),
                Popup::Mission(MissionPopup::Corner(shell_core::ScreenCorner::TopLeft)),
                Popup::Mission(MissionPopup::Corner(shell_core::ScreenCorner::TopRight)),
                Popup::Mission(MissionPopup::Corner(shell_core::ScreenCorner::BottomLeft)),
                Popup::Mission(MissionPopup::Corner(shell_core::ScreenCorner::BottomRight)),
            ]
        );
    }

    #[test]
    fn dock_sliders_map_onto_what_the_dock_draws() {
        let mut appearance = Appearance::default();
        let size = SliderId::DockSize;
        let magnification = SliderId::DockMagnification;
        size.set_fraction(&mut appearance, 0.0);
        assert_eq!(appearance.dock.icon_size, DockPreferences::MIN_ICON_SIZE);
        size.set_fraction(&mut appearance, 2.0);
        assert_eq!(appearance.dock.icon_size, DockPreferences::MAX_ICON_SIZE);
        size.set_fraction(&mut appearance, 0.5);
        assert_eq!(appearance.dock.icon_size, 52.0);
        assert_eq!(size.value_text(&appearance, false, ENGLISH), "52 pt");
        assert!((size.fraction(&appearance, false) - 0.5).abs() < 1e-6);

        magnification.set_fraction(&mut appearance, 0.0);
        assert!(!appearance.dock.magnifies());
        assert_eq!(magnification.value_text(&appearance, false, ENGLISH), "Off");
        magnification.set_fraction(&mut appearance, 1.0);
        assert_eq!(
            appearance.dock.magnification,
            DockPreferences::MAX_MAGNIFICATION
        );
        assert_eq!(
            magnification.value_text(&appearance, false, ENGLISH),
            "2.25\u{d7}"
        );
        // The default Dock sits where the knobs start.
        let default = Appearance::default();
        assert!((magnification.fraction(&default, false) - 0.6).abs() < 1e-6);

        // The Dock's edge: each slider lands on what it says, and with no light there is none to set.
        let (light, wide, round) = (
            SliderId::DockEdgeBrightness,
            SliderId::DockEdgeWidth,
            SliderId::DockEdgeCorners,
        );
        assert_eq!(light.value_text(&default, false, ENGLISH), "100%");
        assert_eq!(wide.value_text(&default, false, ENGLISH), "1.0 pt");
        assert_eq!(round.value_text(&default, false, ENGLISH), "77%");
        for slider in [light, wide, round] {
            assert!(slider.matters(&default));
            for at in [0.0, 0.2, 1.0] {
                slider.set_fraction(&mut appearance, at);
                assert!((slider.fraction(&appearance, false) - at).abs() < 1e-3, "{slider:?}");
                assert_eq!(appearance.dock.edge, appearance.dock.edge.sanitize(), "{slider:?}");
            }
        }
        assert_eq!(appearance.dock.edge.width, DockEdge::MAX_WIDTH);
        appearance.dock.edge.light = DockEdgeLight::Off;
        assert!(!light.matters(&appearance) && !wide.matters(&appearance));
        assert!(round.matters(&appearance), "corners need no light");

        let delay = SliderId::DockRevealDelay;
        assert_eq!(
            delay.fraction(&default, false),
            0.0,
            "a hidden Dock comes at once"
        );
        assert_eq!(delay.value_text(&default, false, ENGLISH), "Instant");
        delay.set_fraction(&mut appearance, 1.0);
        assert_eq!(
            appearance.dock.reveal_delay_ms,
            DockPreferences::MAX_REVEAL_DELAY_MS
        );
        assert_eq!(delay.value_text(&appearance, false, ENGLISH), "1000 ms");
        // Steps of 25 ms: one arrow key press is one step.
        delay.set_fraction(&mut appearance, 0.0);
        let next = delay.fraction(&appearance, false) + 0.025;
        delay.set_fraction(&mut appearance, next);
        assert_eq!(appearance.dock.reveal_delay_ms, 25);
        delay.set_fraction(&mut appearance, 0.161);
        assert_eq!(appearance.dock.reveal_delay_ms, 150);
        assert_eq!(delay.value_text(&appearance, false, ENGLISH), "150 ms");
        delay.set_fraction(&mut appearance, -1.0);
        assert_eq!(appearance.dock.reveal_delay_ms, 0);
        // It only matters while the Dock hides.
        assert!(!delay.matters(&appearance));
        appearance.dock.hide_mode = DockHideMode::Always;
        assert!(delay.matters(&appearance));
        assert!(SliderId::DockSize.matters(&default));
    }
}

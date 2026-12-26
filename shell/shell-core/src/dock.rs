use crate::i18n::{Language, LanguagePreference, ui_strings};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::appearance::{
    DockEdge,
    AccentColor, Appearance, DockPreferences, GlassMode, GlassProfile, InterfaceTheme,
    WindowAnimationSettings,
};
use crate::defaults::DefaultsPreferences;
use crate::desktop::DesktopPreferences;
use crate::display::{DockAppsScope, DockDisplays, DockPosition};
use crate::dock_visibility::DockHideMode;
use crate::error::CoreError;
use crate::launcher::LauncherPreferences;
use crate::window_buttons::WindowButtonsPreferences;
use crate::menu_bar::MenuBarConfig;
use crate::policy::should_show_in_dock;
use crate::site_app::{SiteAppState, site_app_args, site_app_name};
use crate::stack::{PinnedStack, StackDisplayAs, StackSortBy, StackViewMode};
use crate::theme::DockThemeMode;
use crate::window::{
    WindowId, WindowInfo, app_windows_focused, display_name_from_exe, normalize_app_id,
    order_app_window_ids, primary_app_window, runs_from_temp,
};

/// A user-pinned application entry persisted in `dock.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedApp {
    pub id: String,
    pub name: String,
    pub exec: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// Persistent Dock configuration stored in `%APPDATA%\MakoShell\dock.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockConfig {
    #[serde(default = "default_config_version")]
    pub version: u32,
    #[serde(default)]
    pub pinned: Vec<PinnedApp>,
    #[serde(default)]
    pub theme: DockThemeMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint_level: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_appearance: Option<InterfaceTheme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquid_glass: Option<GlassProfile>,
    #[serde(default)]
    pub accent_color: AccentColor,
    #[serde(default)]
    pub window_animations: WindowAnimationSettings,
    #[serde(default = "default_icon_size")]
    pub icon_size: f32,
    #[serde(default = "default_max_magnification")]
    pub max_magnification: f32,
    /// How far from its edge of the screen the Dock floats, in points.
    #[serde(default = "DockPreferences::default_edge_gap")]
    pub edge_gap: f32,
    /// The light along the edge of the Dock's glass, and its corners.
    #[serde(default)]
    pub edge: DockEdge,
    #[serde(default)]
    pub reserve_appbar: bool,
    #[serde(default = "default_replace_taskbar")]
    pub replace_taskbar: bool,
    /// `Settings → General → Run as administrator`.
    #[serde(default)]
    pub run_as_admin: bool,
    /// `Settings → General → Let tools control Mako`: `mako-ctl` is answered.
    #[serde(default)]
    pub tool_control: bool,
    #[serde(default = "default_true")]
    pub animate_launch: bool,
    #[serde(default = "default_true")]
    pub show_indicators: bool,
    /// `Settings → Desktop & Dock → Show suggested and recent apps in Dock`.
    #[serde(default)]
    pub show_recents: bool,
    /// Up to 3 recently closed unpinned apps remembered across restarts.
    #[serde(default)]
    pub recent_apps: Vec<PinnedApp>,
    /// `Settings → Desktop & Dock → Position on screen`.
    #[serde(default)]
    pub position: DockPosition,
    /// `Settings → Desktop & Dock → Automatically hide and show the Dock`.
    #[serde(default)]
    pub hide_mode: DockHideMode,
    /// `Settings → Desktop & Dock → Show Dock on`.
    #[serde(default)]
    pub displays: DockDisplays,
    /// `Settings → Desktop & Dock → Show apps from`.
    #[serde(default)]
    pub apps_scope: DockAppsScope,
    /// `Settings → Desktop & Dock → Delay before showing`, in milliseconds.
    #[serde(default)]
    pub reveal_delay_ms: u32,
    #[serde(default)]
    pub menu_bar: MenuBarConfig,
    /// `Settings → Desktop`.
    #[serde(default)]
    pub desktop: DesktopPreferences,
    /// Normalized keys of System Tray apps pinned directly onto the top menu bar.
    #[serde(default)]
    pub pinned_tray_items: Vec<String>,
    /// Whether the right-hand Trash (Recycle Bin) icon is shown in the Dock.
    #[serde(default = "default_true")]
    pub show_trash: bool,
    /// User-pinned folder Stacks shown in the right-hand section of the Dock before Trash.
    #[serde(default)]
    pub stacks: Vec<PinnedStack>,
    /// Whether Mako shows its floating Liquid Glass Volume/Mute/Brightness HUD.
    #[serde(default = "default_true")]
    pub show_system_hud: bool,
    /// Whether Mako shows its floating Liquid Glass Media Track HUD on song changes.
    #[serde(default = "default_true")]
    pub show_media_hud: bool,
    /// Whether Mako replaces Windows `Alt+Tab` with its Liquid Glass Window Switcher.
    #[serde(default = "default_true")]
    pub show_window_switcher: bool,
    /// Whether Mako enables global `Ctrl+Alt` window tiling shortcuts and glass snap preview.
    #[serde(default = "default_true")]
    pub show_window_tiling: bool,
    /// A tap of the Windows key opens the launcher in place of Start.
    #[serde(default = "default_true")]
    pub launcher_key: bool,
    /// Mako's own icons for the apps it has one for.
    #[serde(default = "default_true")]
    pub app_icons: bool,
    /// `Settings → Desktop & Dock → Minimize windows into application icon`.
    #[serde(default)]
    pub minimize_into_app_icon: bool,
    /// `Settings → Launcher`: what it shows, in which order, and its look.
    #[serde(default)]
    pub launcher: LauncherPreferences,
    /// The island at the top of the display.
    #[serde(default)]
    pub island: crate::island::IslandPreferences,
    /// Where the buttons of other apps' windows are.
    #[serde(default)]
    pub window_buttons: WindowButtonsPreferences,
    /// Settings → Default Apps: runtime shortcut and folder overrides.
    #[serde(default)]
    pub defaults: DefaultsPreferences,
    /// Settings → Default Apps → Clipboard.
    #[serde(default)]
    pub clipboard: crate::clips::ClipboardPreferences,
    /// Settings → Desktop & Dock → Mission Control and Hot Corners.
    #[serde(default)]
    pub mission_control: crate::mission_control::MissionControlPreferences,
    /// Settings → Desktop & Dock → Windows: where new windows open, one app at a time.
    #[serde(default)]
    pub windows: crate::window_rules::WindowPreferences,
    /// Automatically swap Windows desktop wallpaper when switching between Light and Dark themes.
    #[serde(default)]
    pub dynamic_wallpaper: bool,
    /// Wallpaper file path applied in Light appearance when `dynamic_wallpaper` is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_wallpaper: Option<String>,
    /// Wallpaper file path applied in Dark appearance when `dynamic_wallpaper` is enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dark_wallpaper: Option<String>,
    /// Accessibility preference: replaces spring/liquid morphs with immediate settles or crisp fades.
    #[serde(default)]
    pub reduce_motion: bool,
    /// Whether the first-run Liquid Glass Welcome dialog has been completed.
    /// Legacy configs without this field default to `true` so existing users are not interrupted.
    #[serde(default = "default_true")]
    pub onboarding_completed: bool,
}

const fn default_true() -> bool {
    true
}

const fn default_config_version() -> u32 {
    9
}

/// The Calendar app's id in the Dock: its executable's name without the extension.
const CALENDAR_APP_ID: &str = "mako-calendar";

/// The pin of Mako's own Calendar app. Its executable sits beside the Dock's.
fn calendar_pin() -> PinnedApp {
    PinnedApp {
        id: CALENDAR_APP_ID.to_string(),
        name: "Calendar".to_string(),
        exec: "mako-calendar.exe".to_string(),
        args: Vec::new(),
    }
}

/// The Notes app's id in the Dock: its executable's name without the extension.
const NOTES_APP_ID: &str = "mako-notes";

/// The pin of Mako's own Notes app. Its executable sits beside the Dock's.
fn notes_pin() -> PinnedApp {
    PinnedApp {
        id: NOTES_APP_ID.to_string(),
        name: "Notes".to_string(),
        exec: "mako-notes.exe".to_string(),
        args: Vec::new(),
    }
}

/// The launcher's id in the Dock. It is no program: the Dock opens it.
const LAUNCHER_APP_ID: &str = "mako-launcher";

/// Puts the launcher's icon after Finder, or takes it out.
fn show_launcher(pinned: &mut Vec<PinnedApp>, shown: bool) {
    if !shown {
        pinned.retain(|pin| !pin.is_launcher());
    } else if !pinned.iter().any(PinnedApp::is_launcher) {
        let finder = pinned.iter().position(|pin| pin.id.eq_ignore_ascii_case("mako-finder"));
        pinned.insert(finder.map_or(0, |at| at + 1), launcher_pin());
    }
}

fn launcher_pin() -> PinnedApp {
    PinnedApp {
        id: LAUNCHER_APP_ID.to_string(),
        name: "Launcher".to_string(),
        exec: LAUNCHER_APP_ID.to_string(),
        args: Vec::new(),
    }
}

impl PinnedApp {
    pub fn is_launcher(&self) -> bool {
        self.id.eq_ignore_ascii_case(LAUNCHER_APP_ID)
    }
}

const fn default_icon_size() -> f32 {
    48.0
}

const fn default_max_magnification() -> f32 {
    1.75
}

const fn default_replace_taskbar() -> bool {
    true
}

impl DockConfig {
    /// Default set of universally available Windows applications for first launch.
    pub fn default_windows_pins() -> Self {
        Self {
            version: default_config_version(),
            pinned: vec![
                PinnedApp {
                    id: "mako-finder".to_string(),
                    name: "Finder".to_string(),
                    exec: "mako-finder.exe".to_string(),
                    args: Vec::new(),
                },
                launcher_pin(),
                PinnedApp {
                    id: "msedge".to_string(),
                    name: "Microsoft Edge".to_string(),
                    exec: "msedge.exe".to_string(),
                    args: Vec::new(),
                },
                calendar_pin(),
                notes_pin(),
                PinnedApp {
                    id: "notepad".to_string(),
                    name: "Notepad".to_string(),
                    exec: r"C:\Windows\System32\notepad.exe".to_string(),
                    args: Vec::new(),
                },
                PinnedApp {
                    id: "powershell".to_string(),
                    name: "PowerShell".to_string(),
                    exec: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".to_string(),
                    args: Vec::new(),
                },
                PinnedApp {
                    id: "calc".to_string(),
                    name: "Calculator".to_string(),
                    exec: r"C:\Windows\System32\calc.exe".to_string(),
                    args: Vec::new(),
                },
            ],
            theme: DockThemeMode::Light,
            tint_level: None,
            system_appearance: Some(InterfaceTheme::Auto),
            liquid_glass: Some(GlassProfile::default()),
            accent_color: AccentColor::default(),
            window_animations: WindowAnimationSettings::default(),
            icon_size: default_icon_size(),
            max_magnification: default_max_magnification(),
            edge_gap: DockPreferences::EDGE_GAP,
            edge: DockEdge::default(),
            reserve_appbar: false,
            replace_taskbar: default_replace_taskbar(),
            run_as_admin: false,
            tool_control: false,
            animate_launch: true,
            show_indicators: true,
            show_recents: false,
            recent_apps: Vec::new(),
            position: DockPosition::Bottom,
            hide_mode: DockHideMode::Never,
            displays: DockDisplays::Main,
            apps_scope: DockAppsScope::AllDisplays,
            reveal_delay_ms: 0,
            menu_bar: MenuBarConfig::default(),
            desktop: DesktopPreferences::default(),
            pinned_tray_items: Vec::new(),
            show_trash: true,
            stacks: Vec::new(),
            show_system_hud: true,
            show_media_hud: true,
            show_window_switcher: true,
            show_window_tiling: true,
            launcher_key: true,
            app_icons: true,
            minimize_into_app_icon: false,
            launcher: LauncherPreferences::default(),
            island: Default::default(),
            window_buttons: WindowButtonsPreferences::default(),
            defaults: DefaultsPreferences::default(),
            clipboard: Default::default(),
            mission_control: Default::default(),
            windows: Default::default(),
            dynamic_wallpaper: false,
            light_wallpaper: None,
            dark_wallpaper: None,
            reduce_motion: false,
            onboarding_completed: false,
        }
    }

    /// Returns whether `tray_key` is pinned directly onto the top menu bar.
    pub fn is_tray_pinned(&self, tray_key: &str) -> bool {
        let norm = tray_key.trim().to_ascii_lowercase();
        !norm.is_empty()
            && self
                .pinned_tray_items
                .iter()
                .any(|k| k.eq_ignore_ascii_case(&norm))
    }

    /// Toggles pinning `tray_key` on the top menu bar and returns the new pinned state.
    pub fn toggle_tray_pin(&mut self, tray_key: &str) -> bool {
        let norm = tray_key.trim().to_ascii_lowercase();
        if norm.is_empty() {
            return false;
        }
        if let Some(pos) = self
            .pinned_tray_items
            .iter()
            .position(|k| k.eq_ignore_ascii_case(&norm))
        {
            self.pinned_tray_items.remove(pos);
            false
        } else {
            self.pinned_tray_items.push(norm);
            true
        }
    }

    pub fn from_json_str(raw: &str) -> Result<Self, CoreError> {
        Self::parse_config(raw).map(|(config, _)| config)
    }

    fn parse_config(raw: &str) -> Result<(Self, bool), CoreError> {
        #[derive(Deserialize)]
        struct ConfigWithLegacy {
            #[serde(flatten)]
            config: DockConfig,
            appearance: Option<serde_json::Value>,
        }

        let ConfigWithLegacy {
            mut config,
            appearance,
        } = serde_json::from_str(raw)?;
        config.stacks = sanitize_stacks(config.stacks);
        let mut migrated = false;
        if let Some(old) = appearance
            && config.liquid_glass.is_none()
            && old.is_object()
        {
            let mut appearance = config.appearance();
            let read_number = |key| {
                old.get(key)
                    .and_then(serde_json::Value::as_f64)
                    .map(|x| x as f32)
            };
            appearance.glass.blur_radius =
                read_number("blur").map(|blur| appearance.glass.blur(config.theme) * blur);
            appearance.glass.refraction_strength = read_number("depth").unwrap_or(1.0);
            if let Some(accent) = old
                .get("accent")
                .and_then(|value| AccentColor::deserialize(value).ok())
            {
                appearance.glass.tint_color = accent;
                appearance.accent = accent;
            }
            appearance.glass = appearance.glass.sanitize();
            config.set_appearance(appearance, config.theme);
            migrated = true;
        }
        Ok((config, migrated))
    }

    pub fn appearance(&self) -> Appearance {
        Appearance {
            interface: self.system_appearance.unwrap_or_else(|| {
                if self.theme.is_dark() {
                    InterfaceTheme::Dark
                } else {
                    InterfaceTheme::Light
                }
            }),
            accent: self.accent_color,
            glass: self
                .liquid_glass
                .unwrap_or(GlassProfile {
                    style: GlassMode::fixed(self.theme),
                    tint_level: self.tint_level,
                    ..GlassProfile::default()
                })
                .sanitize(),
            animations: self.window_animations,
            reduce_motion: self.reduce_motion,
            dock: DockPreferences {
                icon_size: self.icon_size,
                magnification: self.max_magnification,
                edge_gap: self.edge_gap,
                edge: self.edge,
                animate_launch: self.animate_launch,
                show_indicators: self.show_indicators,
                show_recents: self.show_recents,
                position: self.position,
                hide_mode: self.hide_mode,
                displays: self.displays,
                apps_scope: self.apps_scope,
                reveal_delay_ms: self.reveal_delay_ms,
                show_system_hud: self.show_system_hud,
                show_media_hud: self.show_media_hud,
                show_window_switcher: self.show_window_switcher,
                show_window_tiling: self.show_window_tiling,
                launcher_key: self.launcher_key,
                app_icons: self.app_icons,
                launcher_icon: self.pinned.iter().any(PinnedApp::is_launcher),
                minimize_into_app_icon: self.minimize_into_app_icon,
            }
            .sanitize(),
            menu_bar: self.menu_bar,
            launcher: self.launcher.sanitize(),
            island: self.island.sanitize(),
            desktop: self.desktop.sanitize(),
            window_buttons: self.window_buttons,
            defaults: self.defaults,
            clipboard: self.clipboard,
            mission_control: self.mission_control,
            windows: self.windows.sanitize(),
        }
    }

    pub fn set_appearance(&mut self, appearance: Appearance, mode: DockThemeMode) {
        self.system_appearance = Some(appearance.interface);
        self.liquid_glass = Some(appearance.glass);
        self.accent_color = appearance.accent;
        self.window_animations = appearance.animations;
        self.reduce_motion = appearance.reduce_motion;
        let dock = appearance.dock.sanitize();
        self.icon_size = dock.icon_size;
        self.max_magnification = dock.magnification;
        self.edge_gap = dock.edge_gap;
        self.edge = dock.edge;
        self.animate_launch = dock.animate_launch;
        self.show_indicators = dock.show_indicators;
        self.show_recents = dock.show_recents;
        self.position = dock.position;
        self.hide_mode = dock.hide_mode;
        self.displays = dock.displays;
        self.apps_scope = dock.apps_scope;
        self.reveal_delay_ms = dock.reveal_delay_ms;
        self.show_system_hud = dock.show_system_hud;
        self.show_media_hud = dock.show_media_hud;
        self.show_window_switcher = dock.show_window_switcher;
        self.show_window_tiling = dock.show_window_tiling;
        self.launcher_key = dock.launcher_key;
        self.app_icons = dock.app_icons;
        self.minimize_into_app_icon = dock.minimize_into_app_icon;
        show_launcher(&mut self.pinned, dock.launcher_icon);
        self.menu_bar = appearance.menu_bar;
        self.launcher = appearance.launcher.sanitize();
        self.island = appearance.island.sanitize();
        self.window_buttons = appearance.window_buttons;
        self.defaults = appearance.defaults;
        self.clipboard = appearance.clipboard;
        self.mission_control = appearance.mission_control;
        self.windows = appearance.windows.sanitize();
        self.desktop = appearance.desktop.sanitize();
        self.theme = mode;
        self.tint_level = appearance.glass.tint_level;
    }

    pub fn to_json_pretty(&self) -> Result<String, CoreError> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    /// Brings a `dock.json` written by an older version up to this one. Returns whether it changed.
    fn migrate(&mut self) -> bool {
        if self.version >= default_config_version() {
            return false;
        }
        if self.version < 2 && (self.max_magnification - 1.45).abs() < 0.02 {
            self.max_magnification = default_max_magnification();
        }
        if self.version < 3 {
            self.replace_taskbar = true;
        }
        if self.version < 4
            && let Some(first) = self.pinned.first_mut()
            && first.id.eq_ignore_ascii_case("explorer")
        {
            *first = PinnedApp {
                id: "mako-finder".to_string(),
                name: "Finder".to_string(),
                exec: "mako-finder.exe".to_string(),
                args: Vec::new(),
            };
        }
        // Version 6 brought the Calendar app. A Dock set up before it gets the pin once, at the
        // end, so nothing the user arranged moves; unpinning it afterwards sticks.
        if self.version < 6
            && !self
                .pinned
                .iter()
                .any(|pin| pin.id.eq_ignore_ascii_case(CALENDAR_APP_ID))
        {
            self.pinned.push(calendar_pin());
        }
        // Until version 7 Mako followed Windows' language unasked, and only in part. Now all of
        // it is in English unless another language is chosen in Settings.
        if self.version < 7 && self.menu_bar.language == LanguagePreference::Auto {
            self.menu_bar.language = LanguagePreference::EnUs;
        }
        // Version 8 brought the launcher's icon, which sticks out of the Dock once taken out too.
        if self.version < 8 {
            show_launcher(&mut self.pinned, true);
        }
        // Version 9 brought the Notes app. A Dock set up before it gets the pin once, at the end,
        // so nothing the user arranged moves; unpinning it afterwards sticks.
        if self.version < 9
            && !self
                .pinned
                .iter()
                .any(|pin| pin.id.eq_ignore_ascii_case(NOTES_APP_ID))
        {
            self.pinned.push(notes_pin());
        }
        self.version = default_config_version();
        true
    }

    /// Loads `dock.json` from `path`, or writes and returns `default_windows_pins()` if missing.
    pub fn load_or_create(path: &Path) -> Result<Self, CoreError> {
        if path.exists() {
            let text = std::fs::read_to_string(path).map_err(|source| CoreError::ConfigIo {
                path: path.display().to_string(),
                source,
            })?;
            let (mut cfg, mut migrated) = Self::parse_config(&text)?;
            migrated |= cfg.migrate();
            if migrated {
                let _ = cfg.save(path);
            }
            Ok(cfg)
        } else {
            let cfg = Self::default_windows_pins();
            cfg.save(path)?;
            Ok(cfg)
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| CoreError::ConfigIo {
                path: parent.display().to_string(),
                source,
            })?;
        }
        let json = self.to_json_pretty()?;
        static WRITE_ID: AtomicU64 = AtomicU64::new(0);
        let id = WRITE_ID.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_file_name(format!(".dock-{}-{id}.tmp", std::process::id()));
        let write = || -> std::io::Result<()> {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            let result = file.write_all(json.as_bytes());
            drop(file);
            result
                .and_then(|()| std::fs::rename(&temp, path))
                .inspect_err(|_| {
                    let _ = std::fs::remove_file(&temp);
                })
        };
        write().map_err(|source| CoreError::ConfigIo {
            path: path.display().to_string(),
            source,
        })
    }
}

impl Default for DockConfig {
    fn default() -> Self {
        Self::default_windows_pins()
    }
}

/// Live merged representation of a single icon slot in the Dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockItem {
    pub app_id: String,
    pub display_name: String,
    pub exec: String,
    pub args: Vec<String>,
    pub pinned: bool,
    /// `true` when this slot represents a recently closed unpinned app shown in the Recents section.
    pub is_recent: bool,
    pub windows: Vec<WindowId>,
    pub active_window: Option<WindowId>,
    pub is_focused: bool,
    /// `true` while a background window belonging to this app requested user attention (`FLASHW`).
    pub needs_attention: bool,
}

impl DockItem {
    /// The launcher's own icon, which opens no program.
    pub fn is_launcher(&self) -> bool {
        self.app_id.eq_ignore_ascii_case(LAUNCHER_APP_ID)
    }

    pub fn is_running(&self) -> bool {
        !self.windows.is_empty()
    }

    pub fn primary_window(&self) -> Option<WindowId> {
        self.active_window.or_else(|| self.windows.first().copied())
    }
}

/// Maximum number of recently closed unpinned apps kept in the Dock's Recents section.
pub const MAX_RECENT_DOCK_APPS: usize = 3;

/// Maximum number of individual open windows listed in an app's Dock right-click menu.
pub const MAX_DOCK_MENU_WINDOWS: usize = 12;

/// Formats a window title for an app's Dock right-click menu, falling back to `app_name` when
/// empty, truncating long UTF-8 titles cleanly with `…`, and tagging minimized windows.
pub fn format_dock_window_label(
    title: &str,
    app_name: &str,
    is_minimized: bool,
    minimized_tag: &str,
) -> String {
    const MAX_CHARS: usize = 42;
    let raw = title.trim();
    let base = if raw.is_empty() {
        app_name.trim()
    } else {
        raw
    };
    let mut out: String = if base.chars().count() > MAX_CHARS {
        let mut s: String = base.chars().take(MAX_CHARS - 1).collect();
        while s.ends_with(' ') {
            s.pop();
        }
        s.push('…');
        s
    } else {
        base.to_string()
    };
    if is_minimized && !minimized_tag.trim().is_empty() {
        out.push_str(" · ");
        out.push_str(minimized_tag.trim());
    }
    out
}

/// Stable identifier for the Dock's right-hand Trash utility slot.
pub const TRASH_UTILITY_ID: &str = "mako-trash";

/// Kind of utility slot living in the right-hand section of the Dock (Stacks first, Trash last).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockUtilityKind {
    /// A pinned folder Stack shown before Trash.
    Stack(PinnedStack),
    /// System Recycle Bin / Trash anchored at the far right of the Dock.
    Trash {
        /// Whether the Recycle Bin currently contains at least one item.
        is_full: bool,
        /// Total item count reported by the OS Recycle Bin.
        item_count: u64,
    },
    /// A minimized window in a tile of its own, as on macOS with `Minimize windows into
    /// application icon` off: after the Stacks, before Trash, in the order they were minimized.
    Minimized {
        window: WindowId,
        /// The app it belongs to, as its Dock item has it: its icon is the tile's badge.
        app_id: String,
    },
}

/// Longer side, in pixels, of the picture of a minimized window kept for its tile: the room
/// inside the largest tile the Dock draws (128 pixels) at its 7% margin. Nothing larger is read
/// back or kept.
pub const MINIMIZED_PICTURE_SIDE: u32 = 111;

/// The id of the tile of a minimized window.
pub fn minimized_utility_id(window: WindowId) -> String {
    format!("mako-minimized-{:x}", window.0)
}

/// A window in a tile of its own, as the model keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct MinimizedWindow {
    window: WindowId,
    app_id: String,
    title: String,
}

/// A single slot in the right-hand utility section of the Dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockUtilityItem {
    pub id: String,
    pub display_name: String,
    pub kind: DockUtilityKind,
}

/// High-level command emitted by user interaction on the Dock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockCommand {
    LaunchApp { exec: String, args: Vec<String> },
    FocusOrToggleWindow(WindowId),
    CloseWindow(WindowId),
    PinChanged,
    ExitShell,
}

/// Pure-Rust Dock state machine merging pinned apps, live OS windows, and right-hand utilities.
#[derive(Debug, Clone, Default)]
pub struct DockModel {
    pinned: Vec<PinnedApp>,
    items: Vec<DockItem>,
    /// Preserves discovery order for unpinned running apps across syncs.
    unpinned_order: Vec<String>,
    /// Whether recently closed unpinned apps are shown after running unpinned apps.
    show_recents: bool,
    /// Up to `MAX_RECENT_DOCK_APPS` recently closed unpinned apps, newest first.
    recent_apps: Vec<PinnedApp>,
    /// Windows that have requested user attention (`HSHELL_FLASH`) and haven't been focused yet.
    attention_windows: HashSet<WindowId>,
    stacks: Vec<PinnedStack>,
    show_trash: bool,
    trash_label: String,
    trash_full: bool,
    trash_count: u64,
    utilities: Vec<DockUtilityItem>,
    /// Minimized windows go into their app's icon, not into tiles of their own.
    minimize_into_app_icon: bool,
    /// The windows in tiles, oldest minimized first.
    minimized: Vec<MinimizedWindow>,
}

/// Whether `app` is still there, as `state` tells it of sites' apps; one that is run from elsewhere
/// now is started there.
fn stands(app: &mut PinnedApp, state: impl Fn(&str) -> SiteAppState) -> bool {
    match state(&app.id) {
        SiteAppState::Untold => true,
        SiteAppState::Gone => false,
        SiteAppState::RunBy(program) => {
            if !program.is_empty() {
                app.exec = program;
            }
            true
        }
    }
}

fn sanitize_recent_apps(raw: Vec<PinnedApp>, pinned: &[PinnedApp]) -> Vec<PinnedApp> {
    let mut out = Vec::with_capacity(MAX_RECENT_DOCK_APPS);
    for entry in raw {
        let key = entry.id.trim().to_ascii_lowercase();
        if key.is_empty() || entry.exec.trim().is_empty() {
            continue;
        }
        if pinned.iter().any(|p| p.id.eq_ignore_ascii_case(&key)) {
            continue;
        }
        if out
            .iter()
            .any(|existing: &PinnedApp| existing.id.eq_ignore_ascii_case(&key))
        {
            continue;
        }
        out.push(PinnedApp {
            id: key,
            name: if entry.name.trim().is_empty() {
                display_name_from_exe(&entry.exec, "")
            } else {
                entry.name
            },
            exec: entry.exec,
            args: entry.args,
        });
        if out.len() >= MAX_RECENT_DOCK_APPS {
            break;
        }
    }
    out
}

fn sanitize_stacks(raw: Vec<PinnedStack>) -> Vec<PinnedStack> {
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        let Some(clean) = entry.sanitize() else {
            continue;
        };
        let key = clean.normalized_path_key();
        if !out
            .iter()
            .any(|existing: &PinnedStack| existing.normalized_path_key() == key)
        {
            out.push(clean);
        }
    }
    out
}

impl DockModel {
    pub fn from_config(config: &DockConfig) -> Self {
        let mut model = Self {
            pinned: config.pinned.clone(),
            items: Vec::new(),
            unpinned_order: Vec::new(),
            show_recents: config.show_recents,
            recent_apps: sanitize_recent_apps(config.recent_apps.clone(), &config.pinned),
            attention_windows: HashSet::new(),
            stacks: sanitize_stacks(config.stacks.clone()),
            show_trash: config.show_trash,
            trash_label: ui_strings(Language::default()).dock_trash.to_string(),
            trash_full: false,
            trash_count: 0,
            utilities: Vec::new(),
            minimize_into_app_icon: config.minimize_into_app_icon,
            minimized: Vec::new(),
        };
        model.rebuild_items(&[], 0);
        model.rebuild_utilities();
        model
    }

    pub fn show_recents(&self) -> bool {
        self.show_recents
    }

    pub fn recent_apps(&self) -> &[PinnedApp] {
        &self.recent_apps
    }

    /// Toggles whether recently closed unpinned apps are shown in the Dock.
    pub fn set_show_recents(
        &mut self,
        show: bool,
        windows: &[WindowInfo],
        shell_pid: u32,
    ) -> bool {
        if self.show_recents == show {
            return false;
        }
        self.show_recents = show;
        let prev = self.items.clone();
        self.rebuild_items(windows, shell_pid);
        self.items != prev
    }

    /// Replaces the recent-apps list (e.g. from another monitor's Dock sync).
    pub fn set_recent_apps(
        &mut self,
        recents: Vec<PinnedApp>,
        windows: &[WindowInfo],
        shell_pid: u32,
    ) -> bool {
        let clean = sanitize_recent_apps(recents, &self.pinned);
        if self.recent_apps == clean {
            return false;
        }
        self.recent_apps = clean;
        let prev = self.items.clone();
        self.rebuild_items(windows, shell_pid);
        self.items != prev
    }

    /// Removes `app_id` from the Recents section immediately.
    pub fn remove_recent(&mut self, app_id: &str) -> bool {
        let before = self.recent_apps.len();
        self.recent_apps
            .retain(|r| !r.id.eq_ignore_ascii_case(app_id));
        let removed_item = self.items.len();
        self.items
            .retain(|it| !(it.is_recent && it.app_id.eq_ignore_ascii_case(app_id)));
        self.recent_apps.len() != before || self.items.len() != removed_item
    }

    pub fn items(&self) -> &[DockItem] {
        &self.items
    }

    pub fn pinned(&self) -> &[PinnedApp] {
        &self.pinned
    }

    pub fn pinned_count(&self) -> usize {
        self.pinned.len()
    }

    /// Items in the right-hand utility section (Stacks first, Trash always last when shown).
    pub fn utilities(&self) -> &[DockUtilityItem] {
        &self.utilities
    }

    /// Pinned folder Stacks in their configured order.
    pub fn stacks(&self) -> &[PinnedStack] {
        &self.stacks
    }

    /// Number of pinned folder Stacks.
    pub fn stack_count(&self) -> usize {
        self.stacks.len()
    }

    /// Looks up a pinned Stack by its stable utility `id`.
    pub fn stack_by_id(&self, id: &str) -> Option<&PinnedStack> {
        self.stacks.iter().find(|s| s.id.eq_ignore_ascii_case(id))
    }

    /// Returns the index in `utilities()` for `id`, if present.
    pub fn utility_index_of(&self, id: &str) -> Option<usize> {
        self.utilities
            .iter()
            .position(|u| u.id.eq_ignore_ascii_case(id))
    }

    /// Pins a folder Stack at the end of the Stacks section (immediately before Trash).
    /// Returns `false` if a Stack for the same folder path is already pinned.
    pub fn pin_stack(&mut self, stack: PinnedStack) -> bool {
        self.pin_stack_at(stack, self.stacks.len())
    }

    /// Pins a folder Stack at `index` within the Stacks section (deduplicated by normalized path).
    pub fn pin_stack_at(&mut self, stack: PinnedStack, index: usize) -> bool {
        let Some(clean) = stack.sanitize() else {
            return false;
        };
        let key = clean.normalized_path_key();
        if self
            .stacks
            .iter()
            .any(|s| s.normalized_path_key() == key)
        {
            return false;
        }
        let at = index.min(self.stacks.len());
        self.stacks.insert(at, clean);
        self.rebuild_utilities();
        true
    }

    /// Removes the pinned Stack with `id`. Returns `true` if a Stack was removed.
    pub fn unpin_stack(&mut self, id: &str) -> bool {
        let before = self.stacks.len();
        self.stacks.retain(|s| !s.id.eq_ignore_ascii_case(id));
        if self.stacks.len() == before {
            return false;
        }
        self.rebuild_utilities();
        true
    }

    /// Reorders a pinned Stack from `from` to `to` within the Stacks section (never displacing Trash).
    pub fn move_stack(&mut self, from: usize, to: usize) -> bool {
        let n = self.stacks.len();
        if from >= n || n < 2 {
            return false;
        }
        let target = to.min(n - 1);
        if from == target {
            return false;
        }
        let stack = self.stacks.remove(from);
        self.stacks.insert(target, stack);
        self.rebuild_utilities();
        true
    }

    /// Updates presentation/sorting options for the Stack with `id`.
    pub fn update_stack_options(
        &mut self,
        id: &str,
        sort_by: Option<StackSortBy>,
        display_as: Option<StackDisplayAs>,
        view_mode: Option<StackViewMode>,
    ) -> bool {
        let Some(stack) = self
            .stacks
            .iter_mut()
            .find(|s| s.id.eq_ignore_ascii_case(id))
        else {
            return false;
        };
        let mut changed = false;
        if let Some(s) = sort_by
            && stack.sort_by != s
        {
            stack.sort_by = s;
            changed = true;
        }
        if let Some(d) = display_as
            && stack.display_as != d
        {
            stack.display_as = d;
            changed = true;
        }
        if let Some(v) = view_mode
            && stack.view_mode != v
        {
            stack.view_mode = v;
            changed = true;
        }
        if changed {
            self.rebuild_utilities();
        }
        changed
    }

    /// Replaces pinned Stacks from another monitor's Dock sync (`DockNote::Stacks`).
    pub fn set_stacks(&mut self, stacks: Vec<PinnedStack>) -> bool {
        let clean = sanitize_stacks(stacks);
        if self.stacks == clean {
            return false;
        }
        self.stacks = clean;
        self.rebuild_utilities();
        true
    }

    pub fn show_trash(&self) -> bool {
        self.show_trash
    }

    pub fn set_show_trash(&mut self, show: bool) -> bool {
        if self.show_trash == show {
            return false;
        }
        self.show_trash = show;
        self.rebuild_utilities();
        true
    }

    pub fn trash_is_full(&self) -> bool {
        self.trash_full
    }

    pub fn trash_item_count(&self) -> u64 {
        self.trash_count
    }

    /// Updates live Recycle Bin state. Returns `true` when visibility/fullness or item count changed.
    pub fn set_trash_state(&mut self, is_full: bool, item_count: u64) -> bool {
        if self.trash_full == is_full && self.trash_count == item_count {
            return false;
        }
        self.trash_full = is_full;
        self.trash_count = item_count;
        self.rebuild_utilities();
        true
    }

    /// Updates the localized display name of the Trash utility slot.
    pub fn set_trash_label(&mut self, label: &str) {
        if self.trash_label != label {
            self.trash_label = label.to_string();
            self.rebuild_utilities();
        }
    }

    /// Whether minimized windows go into their app's icon rather than tiles of their own.
    pub fn minimize_into_app_icon(&self) -> bool {
        self.minimize_into_app_icon
    }

    /// Switches where windows minimize to. Returns `true` if the utility row changed; the
    /// windows already minimized move at the next `sync_windows` (`windows` here).
    pub fn set_minimize_into_app_icon(
        &mut self,
        into_icon: bool,
        windows: &[WindowInfo],
        shell_pid: u32,
    ) -> bool {
        if self.minimize_into_app_icon == into_icon {
            return false;
        }
        self.minimize_into_app_icon = into_icon;
        self.rebuild_items(windows, shell_pid);
        self.rebuild_utilities();
        true
    }

    /// The window in utility slot `index`, when that slot is a minimized window's tile.
    pub fn minimized_window_at(&self, index: usize) -> Option<WindowId> {
        match self.utilities.get(index)?.kind {
            DockUtilityKind::Minimized { window, .. } => Some(window),
            _ => None,
        }
    }

    /// The utility slot of `window`'s tile, when it has one.
    pub fn minimized_tile_index(&self, window: WindowId) -> Option<usize> {
        self.utilities.iter().position(
            |u| matches!(u.kind, DockUtilityKind::Minimized { window: w, .. } if w == window),
        )
    }

    /// The windows in tiles of their own, oldest minimized first.
    pub fn minimized_windows(&self) -> impl Iterator<Item = WindowId> + '_ {
        self.minimized.iter().map(|m| m.window)
    }

    /// The utilities as they will be once `window` has a tile: after the others, before Trash. As
    /// they are when it has one already.
    pub fn utilities_with_tile(&self, window: WindowId) -> Vec<DockUtilityItem> {
        let mut utilities = self.utilities.clone();
        if self.minimized_tile_index(window).is_none() {
            let trash = |u: &DockUtilityItem| matches!(u.kind, DockUtilityKind::Trash { .. });
            let at = utilities.iter().position(trash).unwrap_or(utilities.len());
            utilities.insert(
                at,
                DockUtilityItem {
                    id: minimized_utility_id(window),
                    display_name: String::new(),
                    kind: DockUtilityKind::Minimized { window, app_id: String::new() },
                },
            );
        }
        utilities
    }

    fn rebuild_utilities(&mut self) {
        self.utilities.clear();
        for stack in &self.stacks {
            self.utilities.push(DockUtilityItem {
                id: stack.id.clone(),
                display_name: stack.name.clone(),
                kind: DockUtilityKind::Stack(stack.clone()),
            });
        }
        for min in &self.minimized {
            self.utilities.push(DockUtilityItem {
                id: minimized_utility_id(min.window),
                display_name: min.title.clone(),
                kind: DockUtilityKind::Minimized {
                    window: min.window,
                    app_id: min.app_id.clone(),
                },
            });
        }
        if self.show_trash {
            let label = if self.trash_label.is_empty() {
                ui_strings(Language::default()).dock_trash.to_string()
            } else {
                self.trash_label.clone()
            };
            self.utilities.push(DockUtilityItem {
                id: TRASH_UTILITY_ID.to_string(),
                display_name: label,
                kind: DockUtilityKind::Trash {
                    is_full: self.trash_full,
                    item_count: self.trash_count,
                },
            });
        }
    }

    /// Returns `true` if there is at least one pinned app AND at least one unpinned running app.
    pub fn has_separator(&self) -> bool {
        let pinned_n = self.pinned.len();
        pinned_n > 0 && self.items.len() > pinned_n
    }

    /// Returns `true` if the right-hand utility section should be separated from the app row.
    pub fn has_utility_separator(&self) -> bool {
        !self.utilities.is_empty() && !self.items.is_empty()
    }

    /// Marks `window_id` as demanding user attention (`HSHELL_FLASH` / `FLASHW`).
    ///
    /// Returns `Some(item_index)` when a background Dock item owns `window_id` and is not
    /// currently focused (so the Dock can show its badge and play a brief attention bounce), the
    /// first time it asks. An app that flashes on and on asks every second or two: the badge says
    /// it, and the icon does not jump for each until the app has been looked at.
    pub fn mark_window_attention(&mut self, window_id: WindowId) -> Option<usize> {
        let idx = self
            .items
            .iter()
            .position(|item| item.windows.contains(&window_id))?;
        if self.items[idx].is_focused {
            return None;
        }
        self.items[idx].needs_attention = true;
        self.attention_windows.insert(window_id).then_some(idx)
    }

    /// Clears any pending attention badge for `app_id`. Returns `true` if state changed.
    pub fn clear_app_attention(&mut self, app_id: &str) -> bool {
        let Some(item) = self
            .items
            .iter_mut()
            .find(|item| item.app_id.eq_ignore_ascii_case(app_id))
        else {
            return false;
        };
        let mut changed = item.needs_attention;
        item.needs_attention = false;
        for w in &item.windows {
            changed |= self.attention_windows.remove(w);
        }
        changed
    }

    /// Reconciles live top-level windows against pinned entries.
    ///
    /// Returns `true` if the visible dock item list or running/focus/attention state changed.
    pub fn sync_windows(&mut self, windows: &[WindowInfo], shell_pid: u32) -> bool {
        let prev = self.items.clone();
        let prev_minimized = self.minimized.clone();
        self.rebuild_items(windows, shell_pid);
        if self.minimized != prev_minimized {
            self.rebuild_utilities();
            return true;
        }
        self.items != prev
    }

    /// Keeps the tiles of minimized windows: ones newly minimized go after the others, ones
    /// restored or closed go. A tile says its window's title, or its app's name without one.
    fn sync_minimized(&mut self, minimized_now: &[(WindowId, String, String)]) {
        if self.minimize_into_app_icon {
            self.minimized.clear();
            return;
        }
        self.minimized
            .retain(|m| minimized_now.iter().any(|(id, ..)| *id == m.window));
        for (window, app_id, title) in minimized_now {
            let name = || {
                self.items
                    .iter()
                    .find(|it| it.app_id == *app_id)
                    .map(|it| it.display_name.clone())
                    .unwrap_or_default()
            };
            let title = if title.trim().is_empty() {
                name()
            } else {
                title.trim().to_string()
            };
            match self.minimized.iter_mut().find(|m| m.window == *window) {
                Some(known) => {
                    known.app_id.clone_from(app_id);
                    known.title = title;
                }
                None => self.minimized.push(MinimizedWindow {
                    window: *window,
                    app_id: app_id.clone(),
                    title,
                }),
            }
        }
    }

    fn rebuild_items(&mut self, windows: &[WindowInfo], shell_pid: u32) {
        let mut grouped: HashMap<String, Vec<&WindowInfo>> = HashMap::new();
        let mut live_ids: HashSet<WindowId> = HashSet::new();
        let mut minimized_now: Vec<(WindowId, String, String)> = Vec::new();
        for win in windows {
            if !should_show_in_dock(win, shell_pid) {
                continue;
            }
            live_ids.insert(win.id);
            let key = if !win.app_id.trim().is_empty() {
                win.app_id.to_ascii_lowercase()
            } else {
                normalize_app_id(&win.exe_path, &win.title)
            };
            if win.is_minimized {
                minimized_now.push((win.id, key.clone(), win.title.clone()));
            }
            grouped.entry(key).or_default().push(win);
        }
        // Drop attention for windows that closed or just gained focus.
        self.attention_windows.retain(|id| live_ids.contains(id));

        // Capture any previously running unpinned app that just closed into `recent_apps` (MRU, max 3).
        let mut newly_closed: Vec<PinnedApp> = Vec::new();
        for prev in &self.items {
            if !prev.pinned
                && prev.is_running()
                && !prev.exec.trim().is_empty()
                && !runs_from_temp(&prev.exec)
                && !grouped.contains_key(&prev.app_id)
                && !self
                    .pinned
                    .iter()
                    .any(|p| p.id.eq_ignore_ascii_case(&prev.app_id))
            {
                newly_closed.push(PinnedApp {
                    id: prev.app_id.clone(),
                    name: prev.display_name.clone(),
                    exec: prev.exec.clone(),
                    args: prev.args.clone(),
                });
            }
        }
        for app in newly_closed {
            self.recent_apps
                .retain(|r| !r.id.eq_ignore_ascii_case(&app.id));
            self.recent_apps.insert(0, app);
        }
        self.recent_apps.retain(|r| {
            !self
                .pinned
                .iter()
                .any(|p| p.id.eq_ignore_ascii_case(&r.id))
        });
        self.recent_apps.truncate(MAX_RECENT_DOCK_APPS);

        let mut next_items =
            Vec::with_capacity(self.pinned.len() + grouped.len() + self.recent_apps.len());

        // 1. Pinned apps in their configured order.
        for pin in &self.pinned {
            let key = pin.id.to_ascii_lowercase();
            let wins = grouped.remove(&key).unwrap_or_default();
            let primary = primary_app_window(&wins);
            let active_window = primary.map(|w| w.id);
            let is_focused = app_windows_focused(&wins);
            let window_ids = order_app_window_ids(&wins);
            if is_focused {
                for w in &window_ids {
                    self.attention_windows.remove(w);
                }
            }
            let needs_attention =
                !is_focused && window_ids.iter().any(|w| self.attention_windows.contains(w));
            let exec = if !pin.exec.is_empty() {
                pin.exec.clone()
            } else {
                primary.map(|w| w.exe_path.clone()).unwrap_or_default()
            };

            next_items.push(DockItem {
                // A site's app may have been given another name since.
                display_name: site_app_name(&key).unwrap_or_else(|| pin.name.clone()),
                app_id: key,
                exec,
                args: pin.args.clone(),
                pinned: true,
                is_recent: false,
                windows: window_ids,
                active_window,
                is_focused,
                needs_attention,
            });
        }

        // 2. Retain stable order for already-known unpinned apps, append newly discovered ones.
        self.unpinned_order.retain(|id| grouped.contains_key(id));
        let mut new_keys: Vec<String> = grouped
            .keys()
            .filter(|k| !self.unpinned_order.contains(*k))
            .cloned()
            .collect();
        new_keys.sort();
        self.unpinned_order.extend(new_keys);

        for key in &self.unpinned_order {
            if let Some(wins) = grouped.remove(key) {
                let primary = primary_app_window(&wins).unwrap_or(wins[0]);
                let active_window = Some(primary.id);
                let is_focused = app_windows_focused(&wins);
                let window_ids = order_app_window_ids(&wins);
                if is_focused {
                    for w in &window_ids {
                        self.attention_windows.remove(w);
                    }
                }
                let needs_attention = !is_focused
                    && window_ids.iter().any(|w| self.attention_windows.contains(w));

                next_items.push(DockItem {
                    app_id: key.clone(),
                    display_name: primary.app_name(),
                    exec: primary.exe_path.clone(),
                    args: site_app_args(key),
                    pinned: false,
                    is_recent: false,
                    windows: window_ids,
                    active_window,
                    is_focused,
                    needs_attention,
                });
            }
        }

        // 3. Recently closed unpinned apps (when `show_recents` is enabled and not running/pinned).
        if self.show_recents {
            for recent in &self.recent_apps {
                let key = recent.id.to_ascii_lowercase();
                if next_items
                    .iter()
                    .any(|it| it.app_id.eq_ignore_ascii_case(&key))
                {
                    continue;
                }
                next_items.push(DockItem {
                    app_id: key,
                    display_name: recent.name.clone(),
                    exec: recent.exec.clone(),
                    args: recent.args.clone(),
                    pinned: false,
                    is_recent: true,
                    windows: Vec::new(),
                    active_window: None,
                    is_focused: false,
                    needs_attention: false,
                });
            }
        }

        self.items = next_items;
        self.sync_minimized(&minimized_now);
    }

    /// Computes the left-click action for the item at `index`.
    pub fn click_action(&self, index: usize) -> Option<DockCommand> {
        let item = self.items.get(index)?;
        if let Some(win_id) = item.primary_window() {
            Some(DockCommand::FocusOrToggleWindow(win_id))
        } else if !item.exec.is_empty() {
            Some(DockCommand::LaunchApp {
                exec: item.exec.clone(),
                args: item.args.clone(),
            })
        } else {
            None
        }
    }

    /// Takes the kept apps another Dock changed (every display's Dock keeps the same ones) and
    /// lays the row out again over `windows`. Returns whether the row changed.
    pub fn set_pinned(
        &mut self,
        pinned: Vec<PinnedApp>,
        windows: &[WindowInfo],
        shell_pid: u32,
    ) -> bool {
        if self.pinned == pinned {
            return false;
        }
        for pin in &pinned {
            self.unpinned_order
                .retain(|id| !id.eq_ignore_ascii_case(&pin.id));
        }
        self.pinned = pinned;
        let prev = self.items.clone();
        self.rebuild_items(windows, shell_pid);
        self.items != prev
    }

    /// Sites' apps were installed, taken away, or are run from elsewhere now: `came` are kept in the
    /// Dock from now on, after the others, and `state` tells how each of those in it stands. Returns
    /// whether the kept ones changed.
    pub fn site_apps_changed(
        &mut self,
        came: Vec<PinnedApp>,
        state: impl Fn(&str) -> SiteAppState,
        windows: &[WindowInfo],
        shell_pid: u32,
    ) -> bool {
        let mut pinned = self.pinned.clone();
        for app in came {
            if !pinned.iter().any(|pin| pin.id.eq_ignore_ascii_case(&app.id)) {
                pinned.push(app);
            }
        }
        pinned.retain_mut(|app| stands(app, &state));
        self.set_pinned(pinned, windows, shell_pid)
    }

    /// Leaves out of the recent apps the sites' apps that are gone: one that ran when it was taken
    /// away has only now closed. Returns whether the row changed.
    pub fn recent_site_apps_changed(
        &mut self,
        state: impl Fn(&str) -> SiteAppState,
        windows: &[WindowInfo],
        shell_pid: u32,
    ) -> bool {
        let mut recent = self.recent_apps.clone();
        recent.retain_mut(|app| stands(app, &state));
        self.set_recent_apps(recent, windows, shell_pid)
    }

    /// The kept apps with the launcher's icon among them, or without it.
    pub fn pinned_with_launcher(&self, shown: bool) -> Vec<PinnedApp> {
        let mut pinned = self.pinned.clone();
        show_launcher(&mut pinned, shown);
        pinned
    }

    /// Returns the live slot index for `app_id`, if present in the Dock.
    pub fn index_of(&self, app_id: &str) -> Option<usize> {
        self.items
            .iter()
            .position(|it| it.app_id.eq_ignore_ascii_case(app_id))
    }

    /// Reorders a pinned item from `from` to `to` within the pinned section.
    ///
    /// Returns `true` if the order changed.
    pub fn move_pinned(&mut self, from: usize, to: usize) -> bool {
        let pinned_n = self.pinned.len();
        if from >= pinned_n || pinned_n < 2 {
            return false;
        }
        let target = to.min(pinned_n - 1);
        if from == target {
            return false;
        }
        let pin = self.pinned.remove(from);
        self.pinned.insert(target, pin);
        if from < self.items.len() && target < self.items.len() {
            let item = self.items.remove(from);
            self.items.insert(target, item);
        }
        true
    }

    /// Pins an unpinned running item at `index` directly into `target_pinned_index` so it persists
    /// in `dock.json` at that exact position.
    pub fn pin_item_at(&mut self, index: usize, target_pinned_index: usize) -> bool {
        let Some(item) = self.items.get(index).cloned() else {
            return false;
        };
        if item.pinned {
            return false;
        }
        let insert_at = target_pinned_index.min(self.pinned.len());
        self.pinned.insert(
            insert_at,
            PinnedApp {
                id: item.app_id.clone(),
                name: item.display_name.clone(),
                exec: item.exec.clone(),
                args: item.args.clone(),
            },
        );
        self.unpinned_order
            .retain(|id| !id.eq_ignore_ascii_case(&item.app_id));
        self.recent_apps
            .retain(|r| !r.id.eq_ignore_ascii_case(&item.app_id));
        let mut slot = self.items.remove(index);
        slot.pinned = true;
        slot.is_recent = false;
        self.items.insert(insert_at, slot);
        true
    }

    /// Reorders an unpinned running item within the unpinned section (`from` and `to` are indices
    /// in `items()` at or after `pinned_count()`).
    pub fn move_unpinned(&mut self, from: usize, to: usize) -> bool {
        let pinned_n = self.pinned.len();
        let total = self.items.len();
        if from < pinned_n || from >= total || total.saturating_sub(pinned_n) < 2 {
            return false;
        }
        let target = to.clamp(pinned_n, total - 1);
        if from == target {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(target, item);
        self.unpinned_order = self.items[pinned_n..]
            .iter()
            .map(|it| it.app_id.clone())
            .collect();
        true
    }

    /// Pins an unpinned running item so it persists in `dock.json`.
    pub fn pin_item(&mut self, index: usize) -> bool {
        self.pin_item_at(index, self.pinned.len())
    }

    /// Unpins a pinned item. If it has no running windows, it is immediately removed from the dock.
    pub fn unpin_item(&mut self, index: usize) -> bool {
        let Some(item) = self.items.get(index).cloned() else {
            return false;
        };
        if !item.pinned {
            return false;
        }
        self.pinned
            .retain(|p| !p.id.eq_ignore_ascii_case(&item.app_id));
        if item.is_running() {
            if let Some(slot) = self.items.get_mut(index) {
                slot.pinned = false;
            }
            if !self.unpinned_order.contains(&item.app_id) {
                self.unpinned_order.push(item.app_id);
            }
            self.items.sort_by_key(|it| !it.pinned);
        } else {
            self.items.remove(index);
        }
        true
    }

    /// Builds an updated `DockConfig` preserving current pins.
    pub fn to_config(
        &self,
        theme: DockThemeMode,
        icon_size: f32,
        max_magnification: f32,
        reserve_appbar: bool,
        replace_taskbar: bool,
    ) -> DockConfig {
        DockConfig {
            version: default_config_version(),
            pinned: self.pinned.clone(),
            theme,
            tint_level: None,
            system_appearance: None,
            liquid_glass: None,
            accent_color: AccentColor::default(),
            window_animations: WindowAnimationSettings::default(),
            icon_size,
            max_magnification,
            edge_gap: DockPreferences::EDGE_GAP,
            edge: DockEdge::default(),
            reserve_appbar,
            replace_taskbar,
            run_as_admin: false,
            tool_control: false,
            animate_launch: true,
            show_indicators: true,
            show_recents: self.show_recents,
            recent_apps: self.recent_apps.clone(),
            position: DockPosition::Bottom,
            hide_mode: DockHideMode::Never,
            displays: DockDisplays::Main,
            apps_scope: DockAppsScope::AllDisplays,
            reveal_delay_ms: 0,
            menu_bar: MenuBarConfig::default(),
            desktop: DesktopPreferences::default(),
            pinned_tray_items: Vec::new(),
            show_trash: self.show_trash,
            stacks: self.stacks.clone(),
            show_system_hud: true,
            show_media_hud: true,
            show_window_switcher: true,
            show_window_tiling: true,
            launcher_key: true,
            app_icons: true,
            minimize_into_app_icon: false,
            launcher: LauncherPreferences::default(),
            island: Default::default(),
            window_buttons: WindowButtonsPreferences::default(),
            defaults: DefaultsPreferences::default(),
            clipboard: Default::default(),
            mission_control: Default::default(),
            windows: Default::default(),
            dynamic_wallpaper: false,
            light_wallpaper: None,
            dark_wallpaper: None,
            reduce_motion: false,
            onboarding_completed: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nobody controls Mako but the user until they say so, in a file from before there was a
    /// say too.
    #[test]
    fn tools_are_let_in_only_by_the_user() {
        let mut config = DockConfig::default_windows_pins();
        assert!(!config.tool_control);
        let mut old: serde_json::Value =
            serde_json::from_str(&config.to_json_pretty().unwrap()).unwrap();
        old.as_object_mut().unwrap().remove("tool_control").expect("it is written");
        assert!(!DockConfig::from_json_str(&old.to_string()).unwrap().tool_control);

        config.tool_control = true;
        let saved = DockConfig::from_json_str(&config.to_json_pretty().unwrap()).unwrap();
        assert!(saved.tool_control);
    }

    #[test]
    fn dock_preferences_round_trip_through_dock_json_and_default_on_old_files() {
        let mut config = DockConfig::default_windows_pins();
        let mut appearance = config.appearance();
        appearance.dock = DockPreferences {
            icon_size: 64.0,
            magnification: 1.0,
            edge_gap: 40.0,
            edge: DockEdge {
                light: crate::DockEdgeLight::TopAndFoot,
                brightness: 1.5,
                width: 2.0,
                corner: 0.25,
            },
            animate_launch: false,
            show_indicators: false,
            show_recents: true,
            position: DockPosition::Left,
            hide_mode: DockHideMode::WhenCovered,
            displays: DockDisplays::All,
            apps_scope: DockAppsScope::ThisDisplay,
            reveal_delay_ms: 250,
            show_system_hud: false,
            show_media_hud: false,
            show_window_switcher: false,
            show_window_tiling: false,
            launcher_key: false,
            app_icons: false,
            launcher_icon: false,
            minimize_into_app_icon: true,
        };
        config.set_appearance(appearance, config.theme);
        let saved = DockConfig::from_json_str(&config.to_json_pretty().unwrap()).unwrap();
        assert_eq!(saved.appearance().dock, appearance.dock);
        assert_eq!((saved.icon_size, saved.max_magnification), (64.0, 1.0));
        assert!(!saved.appearance().dock.magnifies());

        // Files written before these options keep the Dock as it was.
        let old =
            DockConfig::from_json_str(r#"{"version":4,"icon_size":40.0,"max_magnification":2.0}"#)
                .unwrap()
                .appearance()
                .dock;
        assert_eq!((old.icon_size, old.magnification), (40.0, 2.0));
        assert_eq!(old.edge_gap, DockPreferences::EDGE_GAP, "as near its edge as ever");
        assert_eq!(old.edge, DockEdge::default(), "macOS Tahoe's edge, as the Dock comes");
        let part = DockConfig::from_json_str(r#"{"edge":{"light":"off"}}"#).unwrap();
        assert_eq!(
            part.appearance().dock.edge,
            DockEdge { light: crate::DockEdgeLight::Off, ..DockEdge::default() }
        );
        assert!(
            old.animate_launch
                && old.show_indicators
                && !old.show_recents
                && old.show_window_tiling
                && old.show_media_hud
        );
        assert_eq!(old.position, DockPosition::Bottom);
        assert_eq!(
            old.hide_mode,
            DockHideMode::Never,
            "the Dock stays, as it always did"
        );
        assert_eq!(
            old.displays,
            DockDisplays::Main,
            "one Dock, on the main display"
        );
        assert_eq!(old.apps_scope, DockAppsScope::AllDisplays);
        assert_eq!(old.reveal_delay_ms, 0, "a hidden Dock comes back at once");
        assert!(
            !old.minimize_into_app_icon,
            "windows minimize into tiles of their own, as on macOS"
        );
        let json = config.to_json_pretty().unwrap();
        assert!(json.contains(r#""reveal_delay_ms": 250"#), "{json}");
        assert!(json.contains(r#""hide_mode": "when_covered""#), "{json}");
        assert!(json.contains(r#""displays": "all""#), "{json}");
        assert!(json.contains(r#""apps_scope": "this_display""#), "{json}");
        let auto = DockConfig::from_json_str(r#"{"hide_mode":"always"}"#).unwrap();
        assert_eq!(auto.appearance().dock.hide_mode, DockHideMode::Always);

        // Out-of-range values are brought back to what the Dock draws.
        appearance.dock.icon_size = 500.0;
        appearance.dock.magnification = f32::NAN;
        appearance.dock.edge_gap = 900.0;
        appearance.dock.reveal_delay_ms = 60_000;
        appearance.dock.edge = DockEdge {
            light: crate::DockEdgeLight::Around,
            brightness: f32::NAN,
            width: 40.0,
            corner: -3.0,
        };
        config.set_appearance(appearance, config.theme);
        let dock = config.appearance().dock;
        assert_eq!(dock.icon_size, DockPreferences::MAX_ICON_SIZE);
        assert!(dock.magnification.is_finite());
        assert_eq!(dock.edge_gap, DockPreferences::MAX_EDGE_GAP);
        assert_eq!(
            (dock.edge.brightness, dock.edge.width, dock.edge.corner),
            (1.0, DockEdge::MAX_WIDTH, 0.0)
        );
        assert_eq!(dock.reveal_delay_ms, DockPreferences::MAX_REVEAL_DELAY_MS);
    }

    #[test]
    fn menu_bar_settings_travel_with_the_appearance_and_save_in_dock_json() {
        let mut config = DockConfig::default_windows_pins();
        let mut appearance = config.appearance();
        assert_eq!(appearance.menu_bar, MenuBarConfig::default());
        appearance.menu_bar.multi_monitor = false;
        appearance.menu_bar.show_battery = crate::menu_bar::BatteryDisplayMode::Always;
        appearance.menu_bar.show_battery_percentage = true;
        appearance.menu_bar.clock_24h = Some(true);
        appearance.menu_bar.language = LanguagePreference::PtBr;
        appearance.menu_bar.search_hotkey_enabled = false;
        config.set_appearance(appearance, config.theme);
        assert_eq!(config.menu_bar, appearance.menu_bar);
        let saved = DockConfig::from_json_str(&config.to_json_pretty().unwrap()).unwrap();
        assert_eq!(saved.appearance().menu_bar, appearance.menu_bar);

        // Settings and the Dock exchange the appearance as JSON; an older peer that does not
        // know the menu bar leaves it at its defaults.
        let mut json = serde_json::to_value(appearance).unwrap();
        json.as_object_mut().unwrap().remove("menu_bar");
        let old: Appearance = serde_json::from_value(json).unwrap();
        assert_eq!(old.menu_bar, MenuBarConfig::default());
        assert_eq!(old.dock, appearance.dock);
    }

    #[test]
    fn serialized_settings_keep_interface_separate_from_glass() {
        let config = DockConfig::from_json_str(
            r#"{"theme":"light","system_appearance":"dark","liquid_glass":{"style":"dynamic_light","blur_radius":2.5}}"#,
        ).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&config.to_json_pretty().unwrap()).unwrap();
        assert_eq!(json["system_appearance"], "dark");
        assert_eq!(json["liquid_glass"]["style"], "dynamic_light");
        assert_eq!(json["liquid_glass"]["blur_radius"], 2.5);
        assert_eq!(
            config.appearance().glass_mode(true),
            DockThemeMode::DynamicLight
        );
        assert_eq!(config.appearance().interface, InterfaceTheme::Dark);
    }

    #[test]
    fn match_system_does_not_follow_the_settings_interface_override() {
        let config = DockConfig::from_json_str(
            r#"{"system_appearance":"dark","liquid_glass":{"style":"match_system"}}"#,
        )
        .unwrap();
        assert!(config.appearance().interface.dark(false));
        assert_eq!(config.appearance().glass_mode(false), DockThemeMode::Light);
        assert_eq!(config.appearance().glass_mode(true), DockThemeMode::Dark);
    }

    #[test]
    fn migrates_the_previous_appearance_schema_without_changing_the_saved_theme() {
        let cfg = DockConfig::from_json_str(
            r#"{"theme":"dynamic_dark","tint_level":0.055,"appearance":{"accent":"purple","blur":1.5,"depth":0.75}}"#,
        ).unwrap();
        let appearance = cfg.appearance();
        assert_eq!(appearance.glass_mode(false), DockThemeMode::DynamicDark);
        assert_eq!(appearance.glass.tint_level, Some(0.055));
        assert_eq!(appearance.accent, AccentColor::Purple);
        assert_eq!(appearance.glass.tint_color, AccentColor::Purple);
        assert_eq!(appearance.glass.refraction_strength, 0.75);
        assert!((appearance.glass.blur_radius.unwrap() - 1.17).abs() < 1e-6);
    }

    #[test]
    fn invalid_legacy_values_do_not_hide_a_new_profile_or_valid_legacy_fields() {
        let new = DockConfig::from_json_str(
            r#"{"liquid_glass":{"style":"dark_glass"},"appearance":{"accent":"retired","blur":"invalid"}}"#,
        )
        .unwrap();
        assert_eq!(new.appearance().glass.style, GlassMode::DarkGlass);
        let old = DockConfig::from_json_str(
            r#"{"theme":"dark","appearance":{"accent":"retired","blur":"invalid","depth":0.75}}"#,
        )
        .unwrap();
        assert_eq!(old.appearance().glass.refraction_strength, 0.75);
        assert_eq!(old.appearance().glass.blur_radius, None);
    }

    #[test]
    fn legacy_config_defaults_window_animations_enabled_and_roundtrips_toggles() {
        let legacy = DockConfig::from_json_str(r#"{"theme":"light"}"#).expect("legacy parse");
        assert_eq!(legacy.window_animations, WindowAnimationSettings::default());
        assert!(legacy.appearance().animations.genie_active());
        assert!(legacy.appearance().animations.top_scale_active());

        let mut custom = legacy;
        let mut appearance = custom.appearance();
        appearance.animations = WindowAnimationSettings {
            enabled: false,
            genie_minimize: true,
            top_scale_transitions: false,
        };
        custom.set_appearance(appearance, DockThemeMode::Light);
        let reparsed =
            DockConfig::from_json_str(&custom.to_json_pretty().unwrap()).expect("reparse");
        assert_eq!(reparsed.window_animations, appearance.animations);
        assert!(!reparsed.appearance().animations.any_active());
    }

    #[test]
    fn config_round_trips_dynamic_modes_and_leaves_legacy_tint_unset() {
        let existing = DockConfig::from_json_str(r#"{"theme":"light"}"#).unwrap();
        assert_eq!(existing.tint_level, None);
        let dynamic =
            DockConfig::from_json_str(r#"{"theme":"dynamic_dark","tint_level":0.4}"#).unwrap();
        assert_eq!(dynamic.theme, DockThemeMode::DynamicDark);
        assert_eq!(dynamic.tint_level, Some(0.4));
        assert_eq!(
            DockConfig::from_json_str(&dynamic.to_json_pretty().unwrap()).unwrap(),
            dynamic
        );
    }

    fn mk_win(id: u64, app_id: &str, exe: &str, focused: bool) -> WindowInfo {
        WindowInfo {
            id: WindowId(id),
            title: format!("{app_id} window {id}"),
            exe_path: exe.to_string(),
            app_id: app_id.to_string(),
            class_name: "AppClass".to_string(),
            pid: 1000 + id as u32,
            is_visible: true,
            is_minimized: false,
            is_focused: focused,
            is_tool_window: false,
            is_app_window: false,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        }
    }

    #[test]
    fn a_sites_app_is_an_item_of_its_own_and_not_the_browser() {
        const SONARI: &str = r"C:\Sonari\mako-sonari.exe";
        let mut model = DockModel::from_config(&DockConfig { pinned: Vec::new(), ..DockConfig::default() });
        let windows = [
            mk_win(1, "mako-sonari", SONARI, true),
            mk_win(2, "mako.sonari.app.a1", SONARI, false),
            mk_win(3, "mako.sonari.app.a2", SONARI, false),
        ];
        model.sync_windows(&windows, 1);
        let args = |id: &str| model.items().iter().find(|item| item.app_id == id).map(|item| item.args.clone());
        assert_eq!(args("mako-sonari"), Some(Vec::new()));
        assert_eq!(args("mako.sonari.app.a1"), Some(vec!["--app=a1".to_owned()]));
        assert_eq!(args("mako.sonari.app.a2"), Some(vec!["--app=a2".to_owned()]));
    }

    #[test]
    fn a_sites_app_comes_into_the_dock_when_installed_and_leaves_it_when_taken_away() {
        let app = |id: &str| PinnedApp {
            id: id.to_owned(),
            name: "Chat".to_owned(),
            exec: r"C:\Old\mako-sonari.exe".to_owned(),
            args: site_app_args(id),
        };
        let mut model = DockModel::from_config(&DockConfig { pinned: Vec::new(), ..DockConfig::default() });
        let there = |id: &str| match id {
            "mako.sonari.app.a1" => SiteAppState::RunBy(r"D:\New\mako-sonari.exe".to_owned()),
            id if id.starts_with("mako.sonari.app.") => SiteAppState::Gone,
            _ => SiteAppState::Untold,
        };
        let others = model.pinned().len();
        assert!(model.site_apps_changed(vec![app("mako.sonari.app.a1")], there, &[], 1));
        assert_eq!(model.pinned().len(), others + 1);
        let kept = model.pinned().last().cloned().expect("the app");
        assert_eq!((kept.id.as_str(), kept.exec.as_str()), ("mako.sonari.app.a1", r"D:\New\mako-sonari.exe"), "run from where it is now");
        assert!(!model.site_apps_changed(vec![app("mako.sonari.app.a1")], there, &[], 1), "not twice");
        assert!(!model.site_apps_changed(Vec::new(), |_| SiteAppState::Untold, &[], 1), "what cannot be told changes nothing");
        assert!(model.site_apps_changed(Vec::new(), |id| if id.starts_with("mako.sonari") { SiteAppState::Gone } else { SiteAppState::Untold }, &[], 1));
        assert_eq!(model.pinned().len(), others);
        // One that is only among the recent ones, as when its window closed after it was taken away.
        let known = |_: &str| SiteAppState::RunBy(String::new());
        model.set_show_recents(true, &[], 1);
        assert!(model.set_recent_apps(vec![app("mako.sonari.app.a2"), app("mako.sonari.app.a1")], &[], 1));
        assert!(!model.recent_site_apps_changed(known, &[], 1), "both are there");
        assert!(model.recent_site_apps_changed(there, &[], 1), "the row is laid out again");
        let recent: Vec<&str> = model.recent_apps().iter().map(|app| app.id.as_str()).collect();
        assert_eq!(recent, ["mako.sonari.app.a1"]);
        assert!(!model.items().iter().any(|item| item.app_id == "mako.sonari.app.a2"));
    }

    #[test]
    fn dock_groups_windows_and_separates_pinned_from_running() {
        let cfg = DockConfig {
            pinned: vec![PinnedApp {
                id: "notepad".to_string(),
                name: "Notepad".to_string(),
                exec: r"C:\Windows\System32\notepad.exe".to_string(),
                args: vec![],
            }],
            ..DockConfig::default_windows_pins()
        };
        let mut model = DockModel::from_config(&cfg);
        assert_eq!(model.items().len(), 1);
        assert!(!model.has_separator());
        assert_eq!(
            model.click_action(0),
            Some(DockCommand::LaunchApp {
                exec: r"C:\Windows\System32\notepad.exe".to_string(),
                args: vec![],
            })
        );

        let wins = vec![
            mk_win(10, "notepad", r"C:\Windows\System32\notepad.exe", false),
            mk_win(11, "notepad", r"C:\Windows\System32\notepad.exe", true),
            mk_win(20, "code", r"C:\Program Files\VS Code\Code.exe", false),
        ];
        assert!(model.sync_windows(&wins, 9999));
        // Second identical sync reports no change (avoids unnecessary redraws).
        assert!(!model.sync_windows(&wins, 9999));

        assert_eq!(model.items().len(), 2);
        assert!(model.has_separator());
        assert!(model.items()[0].pinned);
        assert_eq!(model.items()[0].windows.len(), 2);
        assert_eq!(model.items()[0].active_window, Some(WindowId(11)));
        assert_eq!(
            model.click_action(0),
            Some(DockCommand::FocusOrToggleWindow(WindowId(11)))
        );
        assert!(!model.items()[1].pinned);
        assert_eq!(model.items()[1].display_name, "VS Code");
    }

    #[test]
    fn a_dock_takes_the_apps_another_dock_kept() {
        let wins = vec![
            mk_win(10, "notepad", r"C:\Windows\System32\notepad.exe", false),
            mk_win(20, "code", r"C:\Program Files\VS Code\Code.exe", true),
        ];
        let cfg = DockConfig {
            pinned: vec![],
            ..DockConfig::default_windows_pins()
        };
        let mut here = DockModel::from_config(&cfg);
        let mut there = DockModel::from_config(&cfg);
        here.sync_windows(&wins, 9999);
        there.sync_windows(&wins, 9999);

        // Kept in the Dock on the other display...
        let code = there
            .items()
            .iter()
            .position(|item| item.app_id == "code")
            .unwrap();
        assert!(there.pin_item(code));
        // ...and so in this one too, in the same place.
        assert!(here.set_pinned(there.pinned().to_vec(), &wins, 9999));
        assert_eq!(here.items(), there.items());
        assert!(here.items()[0].pinned && here.items()[0].app_id == "code");
        assert!(
            !here.set_pinned(there.pinned().to_vec(), &wins, 9999),
            "the same apps again change nothing"
        );

        // Let go of while not running: it leaves the row.
        assert!(here.set_pinned(Vec::new(), &wins[..1], 9999));
        assert_eq!(here.items().len(), 1);
        assert_eq!(here.items()[0].app_id, "notepad");
    }

    #[test]
    fn pin_and_unpin_update_items_and_config() {
        let cfg = DockConfig {
            pinned: vec![],
            ..DockConfig::default_windows_pins()
        };
        let mut model = DockModel::from_config(&cfg);
        let wins = vec![mk_win(
            42,
            "code",
            r"C:\Program Files\VS Code\Code.exe",
            true,
        )];
        model.sync_windows(&wins, 1);
        assert_eq!(model.items().len(), 1);
        assert!(!model.items()[0].pinned);

        assert!(model.pin_item(0));
        assert!(model.items()[0].pinned);
        assert_eq!(model.pinned().len(), 1);

        // Close window -> pinned item stays.
        model.sync_windows(&[], 1);
        assert_eq!(model.items().len(), 1);
        assert!(!model.items()[0].is_running());

        // Unpin closed app -> removed immediately.
        assert!(model.unpin_item(0));
        assert!(model.items().is_empty());
    }

    #[test]
    fn an_older_dock_gets_the_calendar_pin_once_and_at_the_end() {
        let mut cfg = DockConfig::default_windows_pins();
        cfg.pinned
            .retain(|pin| !pin.id.eq_ignore_ascii_case(CALENDAR_APP_ID));
        let before = cfg.pinned.clone();
        cfg.version = 5;

        assert!(cfg.migrate());
        assert_eq!(cfg.version, default_config_version());
        assert_eq!(cfg.pinned[..before.len()], before[..]);
        assert_eq!(cfg.pinned.len(), before.len() + 1);
        let added = cfg.pinned.last().expect("the Calendar pin");
        assert_eq!(added.id, CALENDAR_APP_ID);
        assert_eq!(added.exec, "mako-calendar.exe");

        // Unpinned by the user afterwards: it is not put back.
        cfg.pinned.pop();
        assert!(!cfg.migrate());
        assert_eq!(cfg.pinned, before);
    }

    #[test]
    fn an_older_dock_gets_the_notes_pin_once_and_at_the_end() {
        let mut cfg = DockConfig::default_windows_pins();
        cfg.pinned
            .retain(|pin| !pin.id.eq_ignore_ascii_case(NOTES_APP_ID));
        let before = cfg.pinned.clone();
        cfg.version = 8;

        assert!(cfg.migrate());
        assert_eq!(cfg.version, default_config_version());
        assert_eq!(cfg.pinned[..before.len()], before[..]);
        assert_eq!(cfg.pinned.len(), before.len() + 1);
        let added = cfg.pinned.last().expect("the Notes pin");
        assert_eq!(added.id, NOTES_APP_ID);
        assert_eq!(added.exec, "mako-notes.exe");

        // Unpinned by the user afterwards: it is not put back.
        cfg.pinned.pop();
        assert!(!cfg.migrate());
        assert_eq!(cfg.pinned, before);
    }

    #[test]
    fn the_launcher_comes_after_finder_once_and_goes_and_returns_from_settings() {
        let mut cfg = DockConfig::default_windows_pins();
        assert!(cfg.pinned[1].is_launcher());
        show_launcher(&mut cfg.pinned, false);
        let before = cfg.pinned.clone();
        cfg.version = 7;
        assert!(cfg.migrate());
        assert_eq!((cfg.pinned.len(), cfg.pinned[1].is_launcher()), (before.len() + 1, true));

        // Taken out of the Dock afterwards, it stays out, and Settings says so.
        cfg.pinned.remove(1);
        let mut cfg = DockConfig::from_json_str(&cfg.to_json_pretty().unwrap()).unwrap();
        assert_eq!(cfg.pinned, before);
        let mut appearance = cfg.appearance();
        assert!(!appearance.dock.launcher_icon);
        appearance.dock.launcher_icon = true;
        cfg.set_appearance(appearance, DockThemeMode::Light);
        assert!(cfg.pinned[1].is_launcher());

        // Without Finder it is the first, and it stays where it was moved to.
        let mut pinned = vec![calendar_pin()];
        show_launcher(&mut pinned, true);
        assert!(pinned[0].is_launcher());
        pinned.swap(0, 1);
        show_launcher(&mut pinned, true);
        assert_eq!((pinned.len(), pinned[1].is_launcher()), (2, true));
    }

    #[test]
    fn unpinning_the_calendar_survives_the_update_that_brings_the_launcher() {
        let mut cfg = DockConfig::default_windows_pins();
        cfg.pinned.retain(|pin| !pin.id.eq_ignore_ascii_case(CALENDAR_APP_ID));
        cfg.version = 7;
        assert!(cfg.migrate());
        assert!(!cfg.pinned.iter().any(|pin| pin.id == CALENDAR_APP_ID));
    }

    #[test]
    fn an_older_dock_comes_to_english_once_and_a_choice_made_since_stays() {
        let mut cfg = DockConfig::default_windows_pins();
        cfg.version = 6;
        cfg.menu_bar.language = LanguagePreference::Auto;
        assert!(cfg.migrate());
        assert_eq!(cfg.menu_bar.language, LanguagePreference::EnUs);

        // Asked to follow Windows afterwards, it does.
        cfg.menu_bar.language = LanguagePreference::Auto;
        assert!(!cfg.migrate());
        assert_eq!(cfg.menu_bar.language, LanguagePreference::Auto);

        // A language someone had chosen is kept.
        cfg.version = 6;
        cfg.menu_bar.language = LanguagePreference::PtBr;
        assert!(cfg.migrate());
        assert_eq!(cfg.menu_bar.language, LanguagePreference::PtBr);
    }

    #[test]
    fn migrating_never_pins_the_calendar_twice() {
        let mut cfg = DockConfig::default_windows_pins();
        let before = cfg.pinned.clone();
        cfg.version = 5;

        assert!(cfg.migrate());
        assert_eq!(cfg.pinned, before);
    }

    #[test]
    fn the_default_dock_has_the_calendar() {
        let cfg = DockConfig::default_windows_pins();
        assert_eq!(
            cfg.pinned
                .iter()
                .filter(|pin| pin.id == CALENDAR_APP_ID)
                .count(),
            1
        );
        assert_eq!(cfg.pinned[0].id, "mako-finder");
    }

    #[test]
    fn move_pinned_reorders_items_and_persists_through_dock_json() {
        let cfg = DockConfig::default_windows_pins();
        let mut model = DockModel::from_config(&cfg);
        let initial_ids: Vec<String> = model.items().iter().map(|i| i.app_id.clone()).collect();
        assert!(initial_ids.len() >= 4);

        // No-op moves return false.
        assert!(!model.move_pinned(1, 1));
        assert!(!model.move_pinned(99, 0));

        // Move first item forward to index 2.
        assert!(model.move_pinned(0, 2));
        assert_eq!(model.items()[0].app_id, initial_ids[1]);
        assert_eq!(model.items()[1].app_id, initial_ids[2]);
        assert_eq!(model.items()[2].app_id, initial_ids[0]);
        assert_eq!(model.pinned()[2].id, initial_ids[0]);
        assert_eq!(model.index_of(&initial_ids[0]), Some(2));

        // Move item backward to index 0, clamping out-of-range targets on the high end too.
        assert!(model.move_pinned(2, 0));
        assert_eq!(model.items()[0].app_id, initial_ids[0]);
        assert!(model.move_pinned(0, 999));
        assert_eq!(
            model.items().last().unwrap().app_id,
            initial_ids[0],
            "target past pinned len clamps to last pinned slot"
        );

        // Persisted order survives JSON round-trip.
        let saved_cfg = model.to_config(DockThemeMode::Light, 48.0, 1.75, false, true);
        let restored = DockConfig::from_json_str(&saved_cfg.to_json_pretty().unwrap()).unwrap();
        let restored_ids: Vec<String> = restored.pinned.iter().map(|p| p.id.clone()).collect();
        let expected_ids: Vec<String> = model.pinned().iter().map(|p| p.id.clone()).collect();
        assert_eq!(restored_ids, expected_ids);
    }

    #[test]
    fn pin_item_at_inserts_running_app_at_exact_pinned_slot() {
        let cfg = DockConfig::default_windows_pins();
        let mut model = DockModel::from_config(&cfg);
        let initial_pinned = model.pinned_count();

        let running = WindowInfo {
            id: WindowId(77),
            title: "Code".into(),
            exe_path: r"C:\Apps\Code.exe".into(),
            app_id: "code".into(),
            class_name: "Chrome_WidgetWin_1".into(),
            pid: 77,
            is_visible: true,
            is_minimized: false,
            is_focused: true,
            is_tool_window: false,
            is_app_window: true,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        };
        model.sync_windows(std::slice::from_ref(&running), 1);
        assert!(model.has_separator());
        let unpinned_idx = model.index_of("code").expect("code is in dock");
        assert_eq!(unpinned_idx, initial_pinned);

        // Pin directly into slot 1.
        assert!(model.pin_item_at(unpinned_idx, 1));
        assert_eq!(model.pinned_count(), initial_pinned + 1);
        assert!(!model.has_separator());
        assert_eq!(model.items()[1].app_id, "code");
        assert!(model.items()[1].pinned);
        assert!(model.items()[1].is_running());
        assert_eq!(model.pinned()[1].id, "code");

        // Subsequent window sync preserves the new pinned slot.
        model.sync_windows(&[running], 1);
        assert_eq!(model.items()[1].app_id, "code");
        assert!(!model.pin_item_at(1, 0), "already pinned returns false");
    }

    #[test]
    fn move_unpinned_reorders_running_apps_and_survives_window_sync() {
        let cfg = DockConfig::default_windows_pins();
        let mut model = DockModel::from_config(&cfg);
        let p = model.pinned_count();
        let mk_win = |id: u64, app: &str| WindowInfo {
            id: WindowId(id),
            title: app.into(),
            exe_path: format!(r"C:\Apps\{app}.exe"),
            app_id: app.into(),
            class_name: "App".into(),
            pid: id as u32,
            is_visible: true,
            is_minimized: false,
            is_focused: false,
            is_tool_window: false,
            is_app_window: true,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        };
        let wins = vec![mk_win(1, "alpha"), mk_win(2, "beta"), mk_win(3, "gamma")];
        model.sync_windows(&wins, 999);
        assert_eq!(model.items()[p].app_id, "alpha");
        assert_eq!(model.items()[p + 1].app_id, "beta");
        assert_eq!(model.items()[p + 2].app_id, "gamma");

        // Cannot move pinned via move_unpinned.
        assert!(!model.move_unpinned(0, p));
        // Move gamma to first unpinned slot.
        assert!(model.move_unpinned(p + 2, p));
        assert_eq!(model.items()[p].app_id, "gamma");
        assert_eq!(model.items()[p + 1].app_id, "alpha");
        assert_eq!(model.items()[p + 2].app_id, "beta");

        // Subsequent sync preserves the user's unpinned order.
        assert!(!model.sync_windows(&wins, 999));
        assert_eq!(model.items()[p].app_id, "gamma");
        assert_eq!(model.items()[p + 1].app_id, "alpha");
        assert_eq!(model.items()[p + 2].app_id, "beta");
    }

    fn minimized(mut win: WindowInfo) -> WindowInfo {
        win.is_minimized = true;
        win
    }

    fn tile_windows(model: &DockModel) -> Vec<u64> {
        model.minimized_windows().map(|w| w.0).collect()
    }

    #[test]
    fn minimized_windows_get_tiles_after_the_stacks_before_trash_in_the_order_minimized() {
        let mut cfg = DockConfig::default_windows_pins();
        cfg.stacks = vec![PinnedStack::from_folder_path(r"C:\Users\Test\Downloads").unwrap()];
        let mut model = DockModel::from_config(&cfg);
        let a = mk_win(1, "notes", "notes.exe", false);
        let b = mk_win(2, "paint", "paint.exe", true);
        let c = mk_win(3, "notes", "notes.exe", false);
        model.sync_windows(&[a.clone(), b.clone(), c.clone()], 99);
        assert!(tile_windows(&model).is_empty());

        // The second window, then the first: tiles in that order.
        assert!(model.sync_windows(&[a.clone(), minimized(b.clone()), c.clone()], 99));
        assert!(model.sync_windows(&[minimized(a.clone()), minimized(b.clone()), c.clone()], 99));
        assert_eq!(tile_windows(&model), [2, 1]);
        let kinds: Vec<&str> = model
            .utilities()
            .iter()
            .map(|u| match u.kind {
                DockUtilityKind::Stack(_) => "stack",
                DockUtilityKind::Minimized { .. } => "window",
                DockUtilityKind::Trash { .. } => "trash",
            })
            .collect();
        assert_eq!(kinds, ["stack", "window", "window", "trash"]);
        // The next one goes after them, and one that has its tile changes nothing.
        let ids = |utilities: &[DockUtilityItem]| {
            utilities.iter().map(|u| u.id.clone()).collect::<Vec<_>>()
        };
        let now = ids(model.utilities());
        assert_eq!(ids(&model.utilities_with_tile(WindowId(1))), now);
        let next = ids(&model.utilities_with_tile(WindowId(3)));
        assert_eq!(next[..3], now[..3]);
        assert_eq!(next[3..], [minimized_utility_id(WindowId(3)), now[3].clone()]);
        // A tile says its window's title, and keeps its app for the badge.
        let tile = &model.utilities()[1];
        assert_eq!(tile.display_name, "paint window 2");
        assert_eq!(tile.id, minimized_utility_id(WindowId(2)));
        assert!(
            matches!(&tile.kind, DockUtilityKind::Minimized { window, app_id }
                if *window == WindowId(2) && app_id == "paint")
        );
        assert_eq!(model.minimized_window_at(1), Some(WindowId(2)));
        assert_eq!(model.minimized_tile_index(WindowId(1)), Some(2));
        // Its app still lists it, running.
        let paint = model.index_of("paint").unwrap();
        assert_eq!(model.items()[paint].windows, [WindowId(2)]);

        // Restored: its tile goes. Closed: the same. Nothing else moves.
        assert!(model.sync_windows(&[minimized(a.clone()), b.clone(), c.clone()], 99));
        assert_eq!(tile_windows(&model), [1]);
        assert!(model.sync_windows(&[b.clone(), c.clone()], 99));
        assert!(tile_windows(&model).is_empty());
        assert_eq!(model.utilities().len(), 2, "the stack and Trash");
    }

    #[test]
    fn minimizing_into_the_app_icon_keeps_no_tiles_and_switching_moves_them_live() {
        let mut cfg = DockConfig::default_windows_pins();
        cfg.minimize_into_app_icon = true;
        let mut model = DockModel::from_config(&cfg);
        assert!(model.minimize_into_app_icon());
        let wins = [minimized(mk_win(5, "notes", "notes.exe", false))];
        model.sync_windows(&wins, 99);
        assert!(tile_windows(&model).is_empty());
        assert!(model.set_minimize_into_app_icon(false, &wins, 99));
        assert_eq!(tile_windows(&model), [5]);
        assert!(!model.set_minimize_into_app_icon(false, &wins, 99), "no change");
        assert!(model.set_minimize_into_app_icon(true, &wins, 99));
        assert!(tile_windows(&model).is_empty());
        assert!(
            model
                .utilities()
                .iter()
                .all(|u| !matches!(u.kind, DockUtilityKind::Minimized { .. }))
        );
    }

    #[test]
    fn a_tile_follows_its_windows_title() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let mut win = minimized(mk_win(7, "paint", r"C:\Apps\paint.exe", false));
        model.sync_windows(std::slice::from_ref(&win), 99);
        assert_eq!(model.utilities()[0].display_name, "paint window 7");
        win.title = "  Untitled - Paint ".to_string();
        assert!(model.sync_windows(&[win], 99));
        assert_eq!(model.utilities()[0].display_name, "Untitled - Paint");
    }

    #[test]
    fn utility_section_tracks_trash_state_localization_and_legacy_config_default() {
        // Legacy dock.json without `show_trash` defaults to showing Trash.
        let legacy = DockConfig::from_json_str(r#"{"version":7,"pinned":[]}"#).unwrap();
        assert!(legacy.show_trash);

        let mut cfg = DockConfig::default_windows_pins();
        let mut model = DockModel::from_config(&cfg);
        assert_eq!(model.utilities().len(), 1);
        assert!(model.has_utility_separator());
        assert!(!model.trash_is_full());
        assert_eq!(model.utilities()[0].id, TRASH_UTILITY_ID);
        assert_eq!(
            model.utilities()[0].kind,
            DockUtilityKind::Trash {
                is_full: false,
                item_count: 0,
            }
        );

        assert!(model.set_trash_state(true, 7));
        assert!(!model.set_trash_state(true, 7));
        assert!(model.trash_is_full());
        assert_eq!(model.trash_item_count(), 7);
        assert_eq!(
            model.utilities()[0].kind,
            DockUtilityKind::Trash {
                is_full: true,
                item_count: 7,
            }
        );

        model.set_trash_label(ui_strings(Language::PtBr).dock_trash);
        assert_eq!(model.utilities()[0].display_name, "Lixeira");

        // Hiding Trash removes the utility slot and round-trips through JSON.
        assert!(model.set_show_trash(false));
        assert!(model.utilities().is_empty());
        assert!(!model.has_utility_separator());
        cfg = model.to_config(DockThemeMode::Light, 48.0, 1.75, false, true);
        let restored = DockConfig::from_json_str(&cfg.to_json_pretty().unwrap()).unwrap();
        assert!(!restored.show_trash);
    }

    #[test]
    fn config_roundtrip_json() {
        let mut cfg = DockConfig::default_windows_pins();
        assert!(cfg.toggle_tray_pin("Discord"));
        assert!(cfg.is_tray_pinned("discord"));
        let json = cfg.to_json_pretty().expect("serialize");
        let parsed = DockConfig::from_json_str(&json).expect("deserialize");
        assert_eq!(cfg, parsed);
        assert!(!cfg.toggle_tray_pin("discord"));
        assert!(!cfg.is_tray_pinned("discord"));
    }

    #[test]
    fn stacks_sit_before_trash_persist_deduplicate_reorder_and_default_on_legacy_json() {
        // Legacy dock.json without `stacks`, `show_system_hud`, or `show_window_switcher` loads with defaults.
        let legacy = DockConfig::from_json_str(r#"{"version":7,"pinned":[]}"#).unwrap();
        assert!(legacy.stacks.is_empty());
        assert!(legacy.show_system_hud);
        assert!(legacy.show_window_switcher);

        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let downloads = PinnedStack::from_folder_path(r"C:\Users\Alex\Downloads\").unwrap();
        let docs = PinnedStack::from_folder_path(r"C:\Users\Alex\Documents").unwrap();

        assert!(model.pin_stack(downloads.clone()));
        // Case-insensitive duplicate path is rejected.
        assert!(!model.pin_stack(PinnedStack::from_folder_path(r"c:\users\alex\downloads").unwrap()));
        assert!(model.pin_stack(docs.clone()));

        // Utilities order: [Downloads, Documents, Trash].
        assert_eq!(model.utilities().len(), 3);
        assert_eq!(model.utilities()[0].display_name, "Downloads");
        assert_eq!(model.utilities()[1].display_name, "Documents");
        assert_eq!(model.utilities()[2].id, TRASH_UTILITY_ID);

        // Reorder stacks keeps Trash at the far right.
        assert!(model.move_stack(0, 1));
        assert_eq!(model.utilities()[0].display_name, "Documents");
        assert_eq!(model.utilities()[1].display_name, "Downloads");
        assert_eq!(model.utilities()[2].id, TRASH_UTILITY_ID);

        // Update stack options.
        assert!(model.update_stack_options(
            &downloads.id,
            Some(StackSortBy::Name),
            Some(StackDisplayAs::Folder),
            Some(StackViewMode::Grid),
        ));
        let updated = model.stack_by_id(&downloads.id).unwrap();
        assert_eq!(updated.sort_by, StackSortBy::Name);
        assert_eq!(updated.display_as, StackDisplayAs::Folder);
        assert_eq!(updated.view_mode, StackViewMode::Grid);

        // Round-trip through dock.json.
        let cfg = model.to_config(DockThemeMode::Dark, 48.0, 1.75, false, true);
        let parsed = DockConfig::from_json_str(&cfg.to_json_pretty().unwrap()).unwrap();
        assert_eq!(parsed.stacks, model.stacks());

        // Multi-monitor sync and unpin.
        let mut other = DockModel::from_config(&DockConfig::default_windows_pins());
        assert!(other.set_stacks(model.stacks().to_vec()));
        assert!(!other.set_stacks(model.stacks().to_vec()));
        assert_eq!(other.utilities().len(), 3);

        assert!(model.unpin_stack(&docs.id));
        assert_eq!(model.stacks().len(), 1);
        assert_eq!(model.utilities().len(), 2);
        assert_eq!(model.utilities()[1].id, TRASH_UTILITY_ID);
    }

    #[test]
    fn appearance_roundtrips_system_hud_and_window_switcher() {
        let mut cfg = DockConfig::default_windows_pins();
        assert!(cfg.appearance().dock.show_system_hud);
        assert!(cfg.appearance().dock.show_window_switcher);

        let mut appearance = cfg.appearance();
        appearance.dock.show_system_hud = false;
        appearance.dock.show_window_switcher = false;
        appearance.dock.launcher_key = false;
        cfg.set_appearance(appearance, DockThemeMode::Dark);
        assert!(!cfg.show_system_hud);
        assert!(!cfg.show_window_switcher);
        assert!(!cfg.launcher_key);

        let restored = DockConfig::from_json_str(&cfg.to_json_pretty().unwrap()).unwrap();
        assert!(!restored.appearance().dock.show_system_hud);
        assert!(!restored.appearance().dock.show_window_switcher);
        assert!(!restored.appearance().dock.launcher_key);

        // Legacy JSON missing both keys still resolves to enabled.
        let legacy = DockConfig::from_json_str(r#"{"version":7,"pinned":[]}"#).unwrap();
        assert!(legacy.appearance().dock.show_system_hud);
        assert!(legacy.appearance().dock.show_window_switcher);
        assert!(legacy.appearance().dock.launcher_key);
    }

    #[test]
    fn attention_badge_marks_background_app_and_clears_on_focus_or_close() {
        let mut model = DockModel::from_config(&DockConfig::default_windows_pins());
        let make = |id: u64, app_id: &str, exe: &str, title: &str, pid: u32, focused: bool| {
            WindowInfo {
                id: WindowId(id),
                app_id: app_id.into(),
                exe_path: exe.into(),
                title: title.into(),
                class_name: "Chrome_WidgetWin_1".into(),
                pid,
                is_visible: true,
                is_minimized: false,
                is_focused: focused,
                is_tool_window: false,
                is_app_window: false,
                is_cloaked: false,
                is_no_activate: false,
                is_bare_popup: false,
                is_topmost: false,
                has_owner: false,
            }
        };
        let w1 = make(101, "discord", r"C:\Apps\Discord.exe", "Discord", 500, false);
        let w2 = make(102, "code", r"C:\Apps\Code.exe", "VS Code", 501, true);
        model.sync_windows(&[w1.clone(), w2.clone()], 1);

        // Focused app ignores flash; background app gets marked.
        assert_eq!(model.mark_window_attention(WindowId(102)), None);
        let idx = model.mark_window_attention(WindowId(101)).unwrap();
        assert!(model.items()[idx].needs_attention);
        assert_eq!(model.mark_window_attention(WindowId(101)), None, "still flashing: no second jump");
        assert!(model.items()[idx].needs_attention);

        // Re-syncing while still unfocused preserves the badge.
        assert!(!model.sync_windows(&[w1.clone(), w2.clone()], 1));
        assert!(model.items()[idx].needs_attention);

        // Focusing Discord clears the badge automatically.
        let mut w1_focused = w1.clone();
        w1_focused.is_focused = true;
        let mut w2_bg = w2.clone();
        w2_bg.is_focused = false;
        assert!(model.sync_windows(&[w1_focused, w2_bg], 1));
        assert!(!model.items()[idx].needs_attention);

        // Flashing again and closing the window also clears the badge.
        model.sync_windows(&[w1, w2.clone()], 1);
        assert!(model.mark_window_attention(WindowId(101)).is_some());
        assert!(model.sync_windows(&[w2], 1));
        assert!(model.items().iter().all(|it| !it.needs_attention));
    }

    #[test]
    fn format_dock_window_label_handles_fallback_truncation_and_minimized_tag() {
        assert_eq!(
            format_dock_window_label("  ", "Chrome", false, "Minimized"),
            "Chrome"
        );
        assert_eq!(
            format_dock_window_label("Inbox - Mail", "Mail", true, "Minimized"),
            "Inbox - Mail · Minimized"
        );
        let long = "A".repeat(60);
        let formatted = format_dock_window_label(&long, "Browser", false, "Minimized");
        assert!(formatted.ends_with('…'));
        assert!(formatted.chars().count() <= 42);
    }

    #[test]
    fn recents_tracks_closed_unpinned_apps_caps_at_three_and_respects_toggle() {
        let mut cfg = DockConfig::default_windows_pins();
        cfg.pinned.truncate(1); // Keep only Finder pinned.
        cfg.show_recents = true;
        let mut model = DockModel::from_config(&cfg);
        assert!(model.show_recents());

        let win = |id: u64, app: &str, exe: &str, title: &str| WindowInfo {
            id: WindowId(id),
            title: title.to_string(),
            exe_path: exe.to_string(),
            app_id: app.to_string(),
            class_name: "AppWindow".to_string(),
            pid: 500 + id as u32,
            is_visible: true,
            is_minimized: false,
            is_focused: false,
            is_tool_window: false,
            is_app_window: true,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        };

        let a = win(1, "alpha", r"C:\Apps\Alpha.exe", "Alpha");
        let b = win(2, "beta", r"C:\Apps\Beta.exe", "Beta");
        let c = win(3, "gamma", r"C:\Apps\Gamma.exe", "Gamma");
        let d = win(4, "delta", r"C:\Apps\Delta.exe", "Delta");

        // Open and close 4 unpinned apps one by one -> only newest 3 stay in Recents.
        model.sync_windows(&[a], 1);
        model.sync_windows(&[b], 1);
        model.sync_windows(&[c], 1);
        model.sync_windows(&[d], 1);
        model.sync_windows(&[], 1);

        let recents: Vec<&str> = model.recent_apps().iter().map(|r| r.id.as_str()).collect();
        assert_eq!(recents, vec!["delta", "gamma", "beta"]);
        assert_eq!(model.items().iter().filter(|i| i.is_recent).count(), 3);
        assert!(model.has_separator());

        // An installer unpacked to the temporary folder is in the Dock while it is open, and is
        // not remembered: its file goes with it.
        let mut setup = win(5, "setup.tmp", r"C:\Users\me\Temp\is-1.tmp\setup.tmp", "Setup");
        setup.class_name = "#32770".to_string();
        setup.is_app_window = false;
        model.sync_windows(&[setup], 1);
        let item = &model.items()[model.index_of("setup.tmp").unwrap()];
        assert!(item.is_running() && !item.is_recent);
        assert_eq!(item.display_name, "Setup");
        model.sync_windows(&[], 1);
        assert!(model.index_of("setup.tmp").is_none());
        assert_eq!(model.recent_apps().len(), 3);

        // Toggling show_recents off hides them without wiping the remembered list.
        assert!(model.set_show_recents(false, &[], 1));
        assert_eq!(model.items().iter().filter(|i| i.is_recent).count(), 0);
        assert!(model.set_show_recents(true, &[], 1));
        assert_eq!(model.items().iter().filter(|i| i.is_recent).count(), 3);

        // Pinning a recent app moves it to pinned and removes it from recent_apps.
        let gamma_idx = model.index_of("gamma").unwrap();
        assert!(model.pin_item(gamma_idx));
        assert!(!model.recent_apps().iter().any(|r| r.id == "gamma"));
        assert!(model.pinned().iter().any(|p| p.id == "gamma"));

        // Removing a recent app drops it immediately.
        assert!(model.remove_recent("beta"));
        assert!(!model.recent_apps().iter().any(|r| r.id == "beta"));
        assert!(model.index_of("beta").is_none());
    }

    #[test]
    fn onboarding_completed_defaults_false_for_fresh_install_and_true_for_legacy_json() {
        let fresh = DockConfig::default_windows_pins();
        assert!(!fresh.onboarding_completed);

        let json = serde_json::to_string(&fresh).expect("serialize");
        let parsed: DockConfig = serde_json::from_str(&json).expect("deserialize");
        assert!(!parsed.onboarding_completed);

        // Legacy dock.json without `onboarding_completed` assumes an existing user (true).
        let legacy: DockConfig = serde_json::from_str(r#"{"version":7}"#).expect("legacy");
        assert!(legacy.onboarding_completed);
    }

    #[test]
    fn defaults_preferences_persist_and_survive_legacy_dock_json() {
        let legacy: DockConfig = serde_json::from_str(r#"{"version":8}"#).expect("legacy");
        assert_eq!(legacy.defaults, DefaultsPreferences::default());
        assert_eq!(legacy.appearance().defaults, DefaultsPreferences::default());

        let mut cfg = DockConfig::default();
        let mut app = cfg.appearance();
        app.defaults = DefaultsPreferences {
            finder_win_e: true,
            finder_for_mako_folders: false,
            finder_in_every_app: false,
            activity_ctrl_shift_esc: true,
            calculator_key: true,
            emoji_win_dot: false,
            emoji_noto: false,
        };
        cfg.set_appearance(app, DockThemeMode::Dark);
        assert_eq!(cfg.defaults, app.defaults);

        let raw = cfg.to_json_pretty().expect("serialize");
        let parsed = DockConfig::from_json_str(&raw).expect("parse");
        assert_eq!(parsed.defaults, app.defaults);
        assert_eq!(parsed.appearance().defaults, app.defaults);
    }

    #[test]
    fn the_clipboards_choices_persist_and_survive_an_older_dock_json() {
        use crate::clips::{ClipKeep, ClipboardPreferences};
        let older: DockConfig = serde_json::from_str(r#"{"version":8}"#).expect("older");
        assert_eq!(older.appearance().clipboard, ClipboardPreferences::default());
        assert!(older.clipboard.win_v && older.clipboard.across_restarts);
        assert_eq!(older.clipboard.keep, ClipKeep::Week);

        let mut cfg = DockConfig::default();
        let mut app = cfg.appearance();
        app.clipboard =
            ClipboardPreferences { win_v: false, keep: ClipKeep::HalfHour, across_restarts: false };
        cfg.set_appearance(app, DockThemeMode::Dark);
        let raw = cfg.to_json_pretty().expect("serialize");
        let parsed = DockConfig::from_json_str(&raw).expect("parse");
        assert_eq!(parsed.appearance().clipboard, app.clipboard);
    }

    #[test]
    fn dock_prefers_main_window_over_topmost_pip_for_pinned_and_unpinned_apps() {
        let cfg = DockConfig {
            pinned: vec![PinnedApp {
                id: "chrome".to_string(),
                name: "Google Chrome".to_string(),
                exec: r"C:\Program Files\Google\Chrome\Application\chrome.exe".to_string(),
                args: vec![],
            }],
            ..DockConfig::default_windows_pins()
        };
        let mut model = DockModel::from_config(&cfg);

        // Topmost PiP appears before the minimized main window in EnumWindows Z-order.
        let mut chrome_pip = mk_win(10, "chrome", r"C:\Apps\chrome.exe", true);
        chrome_pip.title = "Picture in picture".into();
        chrome_pip.is_app_window = true;
        chrome_pip.is_topmost = true;
        let mut chrome_main = mk_win(11, "chrome", r"C:\Apps\chrome.exe", false);
        chrome_main.is_minimized = true;

        let mut ff_pip = mk_win(20, "firefox", r"C:\Apps\firefox.exe", false);
        ff_pip.title = "Picture-in-Picture".into();
        ff_pip.is_app_window = true;
        ff_pip.is_topmost = true;
        let mut ff_main = mk_win(21, "firefox", r"C:\Apps\firefox.exe", false);
        ff_main.is_minimized = true;

        model.sync_windows(&[chrome_pip, chrome_main, ff_pip, ff_main], 999);

        // Pinned Chrome: clicking targets minimized main window (11), not the focused PiP (10).
        let chrome_idx = model.index_of("chrome").unwrap();
        assert_eq!(
            model.click_action(chrome_idx),
            Some(DockCommand::FocusOrToggleWindow(WindowId(11)))
        );
        assert!(!model.items()[chrome_idx].is_focused);
        assert_eq!(
            model.items()[chrome_idx].windows,
            vec![WindowId(11), WindowId(10)]
        );

        // Unpinned Firefox: clicking targets minimized main window (21), not PiP (20).
        let ff_idx = model.index_of("firefox").unwrap();
        assert_eq!(
            model.click_action(ff_idx),
            Some(DockCommand::FocusOrToggleWindow(WindowId(21)))
        );
        assert_eq!(model.items()[ff_idx].windows, vec![WindowId(21), WindowId(20)]);
    }
}

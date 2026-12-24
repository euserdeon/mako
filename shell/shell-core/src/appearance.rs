use crate::i18n::SettingsStrings;
use serde::{Deserialize, Serialize};

use crate::theme::DockThemeMode;

/// The pages of Mako Settings: those in its sidebar, and those that open from one of them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsPage {
    General,
    /// Which Windows apps, shortcuts and shell surfaces Mako replaces.
    Defaults,
    #[default]
    Appearance,
    DesktopDock,
    Launcher,
    /// The desktop Mako draws in place of Explorer's.
    Desktop,
    MenuBar,
    /// The island at the top of the display.
    Island,
    Spotlight,
    Wallpaper,
    /// Which apps get Mako's marbles. Opens from Desktop & Dock.
    WindowButtons,
}

impl SettingsPage {
    /// Those in the sidebar.
    pub const ALL: [Self; 10] = [
        Self::General,
        Self::Defaults,
        Self::Appearance,
        Self::DesktopDock,
        Self::Launcher,
        Self::Desktop,
        Self::MenuBar,
        Self::Island,
        Self::Spotlight,
        Self::Wallpaper,
    ];

    pub const fn title(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::General => t.general,
            Self::Defaults => t.defaults,
            Self::Appearance => t.appearance,
            Self::DesktopDock => t.desktop_dock,
            Self::Launcher => t.launcher,
            Self::Desktop => t.desktop,
            Self::MenuBar => t.menu_bar,
            Self::Island => t.island,
            Self::Spotlight => t.spotlight,
            Self::Wallpaper => t.wallpaper,
            Self::WindowButtons => t.window_buttons_apps,
        }
    }

    /// The page of the sidebar it is in: itself, or the one it opens from.
    pub const fn in_sidebar(self) -> Self {
        match self {
            Self::WindowButtons => Self::DesktopDock,
            page => page,
        }
    }
}

/// How the desktop wallpaper image is fitted onto the monitor.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WallpaperFit {
    #[default]
    Fill,
    Fit,
    Stretch,
    Center,
    Span,
}

impl WallpaperFit {
    pub const ALL: [Self; 5] = [
        Self::Fill,
        Self::Fit,
        Self::Stretch,
        Self::Center,
        Self::Span,
    ];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Fill => t.wallpaper_fit_fill,
            Self::Fit => t.wallpaper_fit_fit,
            Self::Stretch => t.wallpaper_fit_stretch,
            Self::Center => t.wallpaper_fit_center,
            Self::Span => t.wallpaper_fit_span,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceTheme {
    Light,
    Dark,
    #[default]
    Auto,
}

impl InterfaceTheme {
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::Auto];

    pub const fn dark(self, os_dark: bool) -> bool {
        match self {
            Self::Light => false,
            Self::Dark => true,
            Self::Auto => os_dark,
        }
    }

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Light => t.light,
            Self::Dark => t.dark,
            Self::Auto => t.auto,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassMode {
    #[default]
    MatchSystem,
    LightGlass,
    DarkGlass,
    DynamicLight,
    DynamicDark,
}

impl GlassMode {
    pub const ALL: [Self; 5] = [
        Self::MatchSystem,
        Self::LightGlass,
        Self::DarkGlass,
        Self::DynamicLight,
        Self::DynamicDark,
    ];

    pub const fn resolve(self, interface_dark: bool) -> DockThemeMode {
        match self {
            Self::MatchSystem if interface_dark => DockThemeMode::Dark,
            Self::MatchSystem | Self::LightGlass => DockThemeMode::Light,
            Self::DarkGlass => DockThemeMode::Dark,
            Self::DynamicLight => DockThemeMode::DynamicLight,
            Self::DynamicDark => DockThemeMode::DynamicDark,
        }
    }

    pub const fn fixed(mode: DockThemeMode) -> Self {
        match mode {
            DockThemeMode::Light => Self::LightGlass,
            DockThemeMode::Dark => Self::DarkGlass,
            DockThemeMode::DynamicLight => Self::DynamicLight,
            DockThemeMode::DynamicDark => Self::DynamicDark,
        }
    }

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::MatchSystem => t.match_system,
            Self::LightGlass => t.light_glass,
            Self::DarkGlass => t.dark_glass,
            Self::DynamicLight => t.dynamic_light,
            Self::DynamicDark => t.dynamic_dark,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccentColor {
    #[default]
    Multicolor,
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Graphite,
}

impl AccentColor {
    pub const ALL: [Self; 9] = [
        Self::Multicolor,
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Graphite,
    ];

    pub const fn rgb(self) -> u32 {
        match self {
            Self::Multicolor => 0x89919B,
            Self::Blue => 0x087CFA,
            Self::Purple => 0xAD54C9,
            Self::Pink => 0xE14E9B,
            Self::Red => 0xE94650,
            Self::Orange => 0xED812D,
            Self::Yellow => 0xEFB723,
            Self::Green => 0x5CAF50,
            Self::Graphite => 0x676D77,
        }
    }

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Multicolor => t.multicolor,
            Self::Blue => t.blue,
            Self::Purple => t.purple,
            Self::Pink => t.pink,
            Self::Red => t.red,
            Self::Orange => t.orange,
            Self::Yellow => t.yellow,
            Self::Green => t.green,
            Self::Graphite => t.graphite,
        }
    }

    // Saturated variants deep enough for white text on selection.
    pub const fn selection(self) -> u32 {
        match self {
            Self::Multicolor | Self::Blue => 0x006ADE,
            Self::Purple => 0x7636A3,
            Self::Pink => 0x9D285F,
            Self::Red => 0xB12A3B,
            Self::Orange => 0x994809,
            Self::Yellow => 0x806000,
            Self::Green => 0x367122,
            Self::Graphite => 0x60636D,
        }
    }
}

/// Controls are bounded to the existing capture crop and shader sampling budgets.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlassProfile {
    pub style: GlassMode,
    pub tint_color: AccentColor,
    pub tint_level: Option<f32>,
    pub blur_radius: Option<f32>,
    pub saturation_boost: f32,
    pub refraction_strength: f32,
    pub ior: f32,
    pub bevel_width: f32,
    pub chromatic_dispersion: f32,
    pub rim_light_intensity: f32,
    pub shadow_strength: f32,
}

impl Default for GlassProfile {
    fn default() -> Self {
        Self {
            style: GlassMode::MatchSystem,
            tint_color: AccentColor::Multicolor,
            tint_level: None,
            blur_radius: None,
            saturation_boost: 1.0,
            refraction_strength: 1.0,
            ior: 1.52,
            bevel_width: 24.0,
            chromatic_dispersion: 0.18,
            rim_light_intensity: 1.0,
            shadow_strength: 1.0,
        }
    }
}

impl GlassProfile {
    pub fn sanitize(mut self) -> Self {
        fn optional(x: Option<f32>, max: f32) -> Option<f32> {
            x.filter(|x| x.is_finite()).map(|x| x.clamp(0.0, max))
        }
        self.tint_level = optional(self.tint_level, 1.0);
        self.blur_radius = optional(self.blur_radius, 3.0);
        for parameter in GlassParameter::ALL.into_iter().skip(2) {
            let value = parameter.value(self, DockThemeMode::Light);
            parameter.set_value(&mut self, value);
        }
        self.ior = if self.ior.is_finite() {
            self.ior.clamp(1.0, 1.75)
        } else {
            1.52
        };
        self
    }

    pub fn tint(self, mode: DockThemeMode) -> f32 {
        self.tint_level.unwrap_or_else(|| mode.default_tint_level())
    }

    pub fn blur(self, mode: DockThemeMode) -> f32 {
        let nominal = if mode.is_dark() { 0.78 } else { 1.20 };
        self.blur_radius
            .unwrap_or_else(|| self.tint_ramp(mode, nominal, 3.0).max(nominal))
    }

    /// What a blur of `base` is with this setting: all of it at the default, next to none with the
    /// slider at its start, twice as much at its end.
    pub fn blurred(self, mode: DockThemeMode, base: f32) -> f32 {
        let nominal = if mode.is_dark() { 0.78 } else { 1.20 };
        let blur = self.blur(mode);
        let much = if blur <= nominal {
            0.15 + 0.85 * blur / nominal
        } else {
            1.0 + (blur - nominal) / (3.0 - nominal)
        };
        base * much.clamp(0.15, 2.0)
    }

    pub(crate) fn tint_ramp(self, mode: DockThemeMode, nominal: f32, max: f32) -> f32 {
        let default = mode.default_tint_level();
        let tint = self.tint(mode);
        if tint <= default {
            nominal * tint / default
        } else {
            nominal + (max - nominal) * (tint - default) / (1.0 - default)
        }
    }

    pub fn colorize(self, neutral: [f32; 3], strength: f32) -> [f32; 3] {
        if self.tint_color == AccentColor::Multicolor {
            return neutral;
        }
        let rgb = self.tint_color.rgb();
        let color = [16, 8, 0].map(|shift| ((rgb >> shift) & 255) as f32 / 255.0);
        std::array::from_fn(|i| neutral[i] + (color[i] - neutral[i]) * strength.clamp(0.0, 1.0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassParameter {
    Tint,
    Blur,
    Saturation,
    Refraction,
    Bevel,
    Dispersion,
    Rim,
    Shadow,
}

impl GlassParameter {
    pub const ALL: [Self; 8] = [
        Self::Tint,
        Self::Blur,
        Self::Saturation,
        Self::Refraction,
        Self::Bevel,
        Self::Dispersion,
        Self::Rim,
        Self::Shadow,
    ];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Tint => t.tint,
            Self::Blur => t.blur,
            Self::Saturation => t.saturation,
            Self::Refraction => t.refraction,
            Self::Bevel => t.bevel,
            Self::Dispersion => t.dispersion,
            Self::Rim => t.rim,
            Self::Shadow => t.shadow,
        }
    }

    const fn limits(self) -> (f32, f32) {
        match self {
            Self::Tint => (0.0, 1.0),
            Self::Blur => (0.0, 3.0),
            Self::Bevel => (8.0, 36.0),
            Self::Dispersion => (0.0, 0.40),
            _ => (0.0, 1.60),
        }
    }

    pub fn value(self, profile: GlassProfile, mode: DockThemeMode) -> f32 {
        match self {
            Self::Tint => profile.tint(mode),
            Self::Blur => profile.blur(mode),
            Self::Saturation => profile.saturation_boost,
            Self::Refraction => profile.refraction_strength,
            Self::Bevel => profile.bevel_width,
            Self::Dispersion => profile.chromatic_dispersion,
            Self::Rim => profile.rim_light_intensity,
            Self::Shadow => profile.shadow_strength,
        }
    }

    pub fn fraction(self, profile: GlassProfile, mode: DockThemeMode) -> f32 {
        let (lo, hi) = self.limits();
        ((self.value(profile, mode) - lo) / (hi - lo)).clamp(0.0, 1.0)
    }

    pub fn set_fraction(self, profile: &mut GlassProfile, amount: f32) {
        let (lo, hi) = self.limits();
        let value = lo + (hi - lo) * amount.clamp(0.0, 1.0);
        self.set_value(profile, (value * 100.0).round() / 100.0);
    }

    pub fn set_value(self, profile: &mut GlassProfile, value: f32) {
        let value = if value.is_finite() {
            value
        } else {
            self.value(GlassProfile::default(), DockThemeMode::Light)
        };
        let (lo, hi) = self.limits();
        let value = value.clamp(lo, hi);
        match self {
            Self::Tint => profile.tint_level = Some(value),
            Self::Blur => profile.blur_radius = Some(value),
            Self::Saturation => profile.saturation_boost = value,
            Self::Refraction => profile.refraction_strength = value,
            Self::Bevel => profile.bevel_width = value,
            Self::Dispersion => profile.chromatic_dispersion = value,
            Self::Rim => profile.rim_light_intensity = value,
            Self::Shadow => profile.shadow_strength = value,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlassPreset {
    Tahoe,
    Crystal,
    Frosted,
    WetIce,
}

impl GlassPreset {
    pub const ALL: [Self; 4] = [Self::Tahoe, Self::Crystal, Self::Frosted, Self::WetIce];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Tahoe => t.preset_tahoe,
            Self::Crystal => t.preset_crystal,
            Self::Frosted => t.preset_frosted,
            Self::WetIce => t.preset_wet_ice,
        }
    }

    pub fn apply(self, previous: GlassProfile) -> GlassProfile {
        let base = GlassProfile {
            style: previous.style,
            tint_color: previous.tint_color,
            ..GlassProfile::default()
        };
        match self {
            Self::Tahoe => base,
            Self::Crystal => GlassProfile {
                tint_level: Some(0.03),
                blur_radius: Some(0.20),
                refraction_strength: 1.12,
                chromatic_dispersion: 0.08,
                ..base
            },
            Self::Frosted => GlassProfile {
                tint_level: Some(0.48),
                blur_radius: Some(2.80),
                saturation_boost: 0.77,
                refraction_strength: 0.58,
                chromatic_dispersion: 0.04,
                rim_light_intensity: 0.72,
                ..base
            },
            Self::WetIce => GlassProfile {
                tint_level: Some(0.14),
                blur_radius: Some(0.55),
                saturation_boost: 1.22,
                refraction_strength: 1.45,
                ior: 1.63,
                bevel_width: 30.0,
                chromatic_dispersion: 0.28,
                rim_light_intensity: 1.42,
                shadow_strength: 1.19,
                ..base
            },
        }
    }
}

const fn default_true() -> bool {
    true
}

/// User-configurable GPU window transition animations controlled from `Settings -> Desktop & Dock`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowAnimationSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub genie_minimize: bool,
    #[serde(default = "default_true")]
    pub top_scale_transitions: bool,
}

impl Default for WindowAnimationSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            genie_minimize: true,
            top_scale_transitions: true,
        }
    }
}

impl WindowAnimationSettings {
    pub const fn genie_active(self) -> bool {
        self.enabled && self.genie_minimize
    }

    pub const fn top_scale_active(self) -> bool {
        self.enabled && self.top_scale_transitions
    }

    pub const fn any_active(self) -> bool {
        self.enabled && (self.genie_minimize || self.top_scale_transitions)
    }
}

/// Where light falls along the edge of the Dock's glass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdgeLight {
    /// All the way round, as on macOS Tahoe: brightest at the corner the light comes from and at
    /// the one across, next to none at the other two.
    #[default]
    Around,
    /// Along its top and its foot, with a fine dark line at its sides.
    TopAndFoot,
    /// Nowhere: the glass just ends.
    Off,
}

impl DockEdgeLight {
    pub const ALL: [Self; 3] = [Self::Around, Self::TopAndFoot, Self::Off];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Around => t.dock_edge_around,
            Self::TopAndFoot => t.dock_edge_top_and_foot,
            Self::Off => t.dock_edge_off,
        }
    }
}

/// The edge of the Dock's glass: the light along it and how round its corners are. As it comes it
/// is macOS Tahoe's, measured on its screen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockEdge {
    pub light: DockEdgeLight,
    /// How bright that light is, times what it is on macOS.
    pub brightness: f32,
    /// How wide its line is, in points.
    pub width: f32,
    /// How round the corners are: `0` square, `1` the round ends of a capsule.
    pub corner: f32,
}

impl DockEdge {
    pub const MAX_BRIGHTNESS: f32 = 2.0;
    pub const MIN_WIDTH: f32 = 0.5;
    pub const MAX_WIDTH: f32 = 3.0;

    /// The corners' radius on a Dock `across` thick.
    pub fn corner_radius(self, across: f32) -> f32 {
        across * 0.5 * self.corner
    }

    /// The same edge within what the Dock can draw.
    pub fn sanitize(self) -> Self {
        let own = Self::default();
        let within = |value: f32, least: f32, most: f32, own: f32| {
            if value.is_finite() { value.clamp(least, most) } else { own }
        };
        Self {
            light: self.light,
            brightness: within(self.brightness, 0.0, Self::MAX_BRIGHTNESS, own.brightness),
            width: within(self.width, Self::MIN_WIDTH, Self::MAX_WIDTH, own.width),
            corner: within(self.corner, 0.0, 1.0, own.corner),
        }
    }
}

impl Default for DockEdge {
    fn default() -> Self {
        Self {
            light: DockEdgeLight::Around,
            brightness: 1.0,
            width: 1.0,
            // Within a tenth of a pixel of the outline of Tahoe's Dock, 69 points thick.
            corner: 0.77,
        }
    }
}

/// Dock options controlled from `Settings -> Desktop & Dock`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DockPreferences {
    /// Resting icon size, in points.
    #[serde(default = "DockPreferences::default_icon_size")]
    pub icon_size: f32,
    /// How much the icon under the pointer grows (`1.0` = magnification off).
    #[serde(default = "DockPreferences::default_magnification")]
    pub magnification: f32,
    /// How far from its edge of the screen the Dock floats, in points.
    #[serde(default = "DockPreferences::default_edge_gap")]
    pub edge_gap: f32,
    /// The light along the edge of its glass, and its corners.
    #[serde(default)]
    pub edge: DockEdge,
    /// Bounce the icon of an app while it launches.
    #[serde(default = "default_true")]
    pub animate_launch: bool,
    /// Dots under the icons of running apps.
    #[serde(default = "default_true")]
    pub show_indicators: bool,
    /// Show up to 3 recently closed unpinned apps in the Dock.
    #[serde(default)]
    pub show_recents: bool,
    /// Which edge of the screen the Dock sits on (`Left`, `Bottom`, `Right`).
    #[serde(default)]
    pub position: crate::display::DockPosition,
    /// Automatically hide and show the Dock.
    #[serde(default)]
    pub hide_mode: crate::dock_visibility::DockHideMode,
    /// Which displays have a Dock.
    #[serde(default)]
    pub displays: crate::display::DockDisplays,
    /// Which running apps each Dock shows when every display has one.
    #[serde(default)]
    pub apps_scope: crate::display::DockAppsScope,
    /// How long the pointer rests at the Dock's edge before a hidden Dock comes back, in
    /// milliseconds: `0` brings it back the moment the pointer touches the edge.
    #[serde(default)]
    pub reveal_delay_ms: u32,
    /// Floating Liquid Glass System HUD for volume, mute, and brightness keys.
    #[serde(default = "default_true")]
    pub show_system_hud: bool,
    /// Floating Liquid Glass Media Track HUD when the active song changes.
    #[serde(default = "default_true")]
    pub show_media_hud: bool,
    /// Replace Windows `Alt+Tab` with the Liquid Glass Window Switcher.
    #[serde(default = "default_true")]
    pub show_window_switcher: bool,
    /// Enable global `Ctrl+Alt` window tiling shortcuts and glass snap preview.
    #[serde(default = "default_true")]
    pub show_window_tiling: bool,
    /// A tap of the Windows key opens the launcher in place of Start.
    #[serde(default = "default_true")]
    pub launcher_key: bool,
    /// Mako's own icons for the apps it has one for, in the Dock, the launcher and `Alt+Tab`.
    #[serde(default = "default_true")]
    pub app_icons: bool,
    /// The launcher's icon in the Dock: whether it is among the kept apps, which say where.
    #[serde(default = "default_true")]
    pub launcher_icon: bool,
    /// `Minimize windows into application icon`: off (as on macOS) a minimized window gets a
    /// tile of its own at the right of the Dock.
    #[serde(default)]
    pub minimize_into_app_icon: bool,
}

impl DockPreferences {
    pub const MIN_ICON_SIZE: f32 = 32.0;
    pub const MAX_ICON_SIZE: f32 = 72.0;
    pub const MIN_MAGNIFICATION: f32 = 1.0;
    pub const MAX_MAGNIFICATION: f32 = 2.25;
    /// How far from its edge the Dock floats unless it is moved, and the furthest it goes.
    pub const EDGE_GAP: f32 = 8.0;
    pub const MAX_EDGE_GAP: f32 = 72.0;
    /// The longest `reveal_delay_ms` Settings offers.
    pub const MAX_REVEAL_DELAY_MS: u32 = 1_000;

    const fn default_icon_size() -> f32 {
        48.0
    }

    const fn default_magnification() -> f32 {
        1.75
    }

    pub(crate) const fn default_edge_gap() -> f32 {
        Self::EDGE_GAP
    }

    /// In whole points, so the Dock is as sharp wherever it floats.
    pub fn clamp_edge_gap(gap: f32) -> f32 {
        if gap.is_finite() {
            gap.clamp(0.0, Self::MAX_EDGE_GAP).round()
        } else {
            Self::EDGE_GAP
        }
    }

    pub fn clamp_icon_size(size: f32) -> f32 {
        if size.is_finite() {
            size.clamp(Self::MIN_ICON_SIZE, Self::MAX_ICON_SIZE)
        } else {
            Self::default_icon_size()
        }
    }

    pub fn clamp_magnification(magnification: f32) -> f32 {
        if magnification.is_finite() {
            magnification.clamp(Self::MIN_MAGNIFICATION, Self::MAX_MAGNIFICATION)
        } else {
            Self::default_magnification()
        }
    }

    /// The same preferences with sizes inside what the Dock can draw.
    pub fn sanitize(self) -> Self {
        Self {
            icon_size: Self::clamp_icon_size(self.icon_size),
            magnification: Self::clamp_magnification(self.magnification),
            edge_gap: Self::clamp_edge_gap(self.edge_gap),
            edge: self.edge.sanitize(),
            reveal_delay_ms: self.reveal_delay_ms.min(Self::MAX_REVEAL_DELAY_MS),
            ..self
        }
    }

    /// How long the pointer rests at the edge before a hidden Dock comes back.
    pub fn reveal_delay(self) -> std::time::Duration {
        std::time::Duration::from_millis(u64::from(
            self.reveal_delay_ms.min(Self::MAX_REVEAL_DELAY_MS),
        ))
    }

    pub fn magnifies(self) -> bool {
        self.magnification > Self::MIN_MAGNIFICATION + 0.005
    }
}

impl Default for DockPreferences {
    fn default() -> Self {
        Self {
            icon_size: Self::default_icon_size(),
            magnification: Self::default_magnification(),
            edge_gap: Self::EDGE_GAP,
            edge: DockEdge::default(),
            animate_launch: true,
            show_indicators: true,
            show_recents: false,
            position: crate::display::DockPosition::Bottom,
            hide_mode: crate::dock_visibility::DockHideMode::Never,
            displays: crate::display::DockDisplays::Main,
            apps_scope: crate::display::DockAppsScope::AllDisplays,
            reveal_delay_ms: 0,
            show_system_hud: true,
            show_media_hud: true,
            show_window_switcher: true,
            show_window_tiling: true,
            launcher_key: true,
            app_icons: true,
            launcher_icon: true,
            minimize_into_app_icon: false,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    pub interface: InterfaceTheme,
    pub accent: AccentColor,
    pub glass: GlassProfile,
    pub animations: WindowAnimationSettings,
    /// Accessibility preference: replaces spring/liquid morphs with immediate settles or crisp fades.
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default)]
    pub dock: DockPreferences,
    /// Settings → Menu Bar.
    #[serde(default)]
    pub menu_bar: crate::menu_bar::MenuBarConfig,
    /// Settings → Launcher.
    #[serde(default)]
    pub launcher: crate::launcher::LauncherPreferences,
    /// Settings → Desktop.
    #[serde(default)]
    pub desktop: crate::desktop::DesktopPreferences,
    /// Settings → Island.
    #[serde(default)]
    pub island: crate::island::IslandPreferences,
    /// Where the buttons of other apps' windows are.
    #[serde(default)]
    pub window_buttons: crate::window_buttons::WindowButtonsPreferences,
    /// Settings → Default Apps: runtime shortcut and folder overrides.
    #[serde(default)]
    pub defaults: crate::defaults::DefaultsPreferences,
    /// Settings → Default Apps → Clipboard.
    #[serde(default)]
    pub clipboard: crate::clips::ClipboardPreferences,
    /// Settings → Desktop & Dock → Mission Control and Hot Corners.
    #[serde(default)]
    pub mission_control: crate::mission_control::MissionControlPreferences,
    /// Settings → Desktop & Dock → Windows: where new windows open, one app at a time.
    #[serde(default)]
    pub windows: crate::window_rules::WindowPreferences,
}

impl Appearance {
    pub const fn glass_mode(self, os_dark: bool) -> DockThemeMode {
        self.glass.style.resolve(os_dark)
    }

    /// Serializes this appearance & shell settings profile as pretty JSON for export.
    pub fn to_profile_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Parses an imported JSON profile (accepting either a standalone [`Appearance`] or a full
    /// `dock.json` [`crate::DockConfig`]) and sanitizes numeric parameters.
    pub fn from_profile_json(raw: &str) -> Result<Self, serde_json::Error> {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw)
            && (val.get("pinned").is_some()
                || val.get("replace_taskbar").is_some()
                || val.get("stacks").is_some()
                || val.get("glass_profile").is_some())
            && let Ok(config) = serde_json::from_str::<crate::DockConfig>(raw)
        {
            let mut app = config.appearance();
            app.glass = app.glass.sanitize();
            app.dock = app.dock.sanitize();
            app.launcher = app.launcher.sanitize();
            app.island = app.island.sanitize();
            app.desktop = app.desktop.sanitize();
            app.windows = app.windows.sanitize();
            return Ok(app);
        }
        let mut app: Self = serde_json::from_str(raw)?;
        app.glass = app.glass.sanitize();
        app.dock = app.dock.sanitize();
        app.launcher = app.launcher.sanitize();
        app.desktop = app.desktop.sanitize();
        app.windows = app.windows.sanitize();
        Ok(app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One Blur setting for everything: what has a blur of its own has more or less of it.
    #[test]
    fn every_blur_follows_the_setting() {
        for mode in [DockThemeMode::Light, DockThemeMode::Dark] {
            let at = |blur| GlassProfile { blur_radius: blur, ..GlassProfile::default() }.blurred(mode, 28.0);
            assert!((at(None) - 28.0).abs() < 0.01, "{mode:?}: {}", at(None));
            let steps = [0.0, 0.5, 1.5, 2.2, 3.0].map(|blur| at(Some(blur)));
            assert!(steps.windows(2).all(|pair| pair[1] > pair[0] + 3.0), "{mode:?}: {steps:?}");
            assert!(steps[0] < 5.0 && (steps[4] - 56.0).abs() < 0.01);
        }
    }

    #[test]
    fn appearance_profile_json_round_trips_and_imports_full_dock_config() {
        let mut custom = Appearance {
            interface: InterfaceTheme::Dark,
            accent: AccentColor::Purple,
            ..Appearance::default()
        };
        custom.dock.icon_size = 58.0;
        custom.menu_bar.show_now_playing = false;
        custom.launcher.put_tab(0, None);
        custom.launcher.blur_around = true;
        custom.desktop.use_stacks = true;
        custom.window_buttons.on_the_left = true;
        let app = crate::AppExe::new("notepad.exe").unwrap();
        custom.window_buttons.left_out.set(app, true);
        custom.defaults.finder_win_e = true;
        custom.defaults.finder_for_mako_folders = false;
        custom.defaults.activity_ctrl_shift_esc = true;
        custom.reduce_motion = true;

        let json = custom.to_profile_json().unwrap();
        let imported = Appearance::from_profile_json(&json).unwrap();
        assert_eq!(imported, custom);

        let mut dock_cfg = crate::DockConfig::default();
        dock_cfg.set_appearance(custom, custom.glass_mode(true));
        let full_json = serde_json::to_string_pretty(&dock_cfg).unwrap();
        let imported_from_dock = Appearance::from_profile_json(&full_json).unwrap();
        assert_eq!(imported_from_dock, custom);

        // Legacy profile without `reduce_motion` must default to false.
        let legacy = Appearance::from_profile_json(r#"{"interface":"dark","accent":"blue","glass":{},"animations":{}}"#).unwrap();
        assert!(!legacy.reduce_motion);

        assert!(Appearance::from_profile_json("{not-json").is_err());
    }
}

use serde::{Deserialize, Serialize};

use crate::theme::DockThemeMode;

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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Auto => "Auto",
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::MatchSystem => "Match System",
            Self::LightGlass => "Light Glass",
            Self::DarkGlass => "Dark Glass",
            Self::DynamicLight => "Dynamic Light",
            Self::DynamicDark => "Dynamic Dark",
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Multicolor => "Multicolor",
            Self::Blue => "Blue",
            Self::Purple => "Purple",
            Self::Pink => "Pink",
            Self::Red => "Red",
            Self::Orange => "Orange",
            Self::Yellow => "Yellow",
            Self::Green => "Green",
            Self::Graphite => "Graphite",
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
        self.blur_radius
            .unwrap_or_else(|| self.tint_ramp(mode, if mode.is_dark() { 0.78 } else { 1.20 }, 3.0))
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tint => "Tint Level",
            Self::Blur => "Blur Intensity",
            Self::Saturation => "Saturation",
            Self::Refraction => "Refraction Strength",
            Self::Bevel => "Bevel Width",
            Self::Dispersion => "RGB Dispersion",
            Self::Rim => "Rim / Specular",
            Self::Shadow => "Shadow",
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

    pub const fn label(self) -> &'static str {
        match self {
            Self::Tahoe => "Tahoe Default",
            Self::Crystal => "Crystal Clear",
            Self::Frosted => "Frosted",
            Self::WetIce => "Wet Ice",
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

/// User-configurable GPU window transition animations controlled from `Settings -> Appearance`.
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    pub interface: InterfaceTheme,
    pub accent: AccentColor,
    pub glass: GlassProfile,
    pub animations: WindowAnimationSettings,
}

impl Appearance {
    pub const fn glass_mode(self, os_dark: bool) -> DockThemeMode {
        self.glass.style.resolve(os_dark)
    }
}

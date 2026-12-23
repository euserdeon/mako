use serde::{Deserialize, Serialize};

use crate::{AccentColor, Appearance, DockEdge, DockEdgeLight, DockPreferences, GlassMode, GlassProfile};

/// Visual theme mode for the Dock glass capsule and chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockThemeMode {
    #[default]
    Light,
    Dark,
    DynamicLight,
    DynamicDark,
}

impl DockThemeMode {
    pub const fn is_dark(self) -> bool {
        matches!(self, Self::Dark | Self::DynamicDark)
    }

    pub const fn is_dynamic(self) -> bool {
        matches!(self, Self::DynamicLight | Self::DynamicDark)
    }

    pub const fn default_tint_level(self) -> f32 {
        if self.is_dark() { 0.055 } else { 0.12 }
    }
}

/// Complete styling tokens for the Tidal Glass Dock.
#[derive(Debug, Clone, PartialEq)]
pub struct DockTheme {
    pub mode: DockThemeMode,
    pub glass: GlassProfile,
    pub accent: AccentColor,
    pub tint_level: f32,
    pub base_icon_size: f32,
    pub max_magnification: f32,
    pub magnification_radius: f32,
    pub icon_gap: f32,
    pub pill_padding_x: f32,
    pub pill_padding_y: f32,
    /// How far from its edge of the screen it floats (`DockPreferences::edge_gap`).
    pub edge_gap: f32,
    /// The light along the edge of its glass, and its corners (`DockPreferences::edge`).
    pub edge: DockEdge,
    pub separator_width: f32,
    pub dot_radius: f32,
    /// Dots under the icons of running apps (`Settings -> Desktop & Dock`).
    pub show_indicators: bool,
    pub tint_rgba: [f32; 4],
    pub pill_blur_radius: f32,
    pub pill_bevel_width: f32,
    pub pill_refraction_strength: f32,
    pub pill_dispersion: f32,
    pub pill_specular_intensity: f32,
    pub pill_shadow_opacity: f32,
    pub tooltip_bg_argb: u32,
    pub tooltip_border_argb: u32,
    pub tooltip_text_argb: u32,
    /// How much light, `-1..=1`, the dot under a running app adds to the glass or, below zero,
    /// takes from it: on macOS Tahoe's Dock as much whatever is behind, in every colour.
    pub dot_light: f32,
    /// As much for the line between two parts of the Dock.
    pub separator_light: f32,
}

impl DockTheme {
    pub fn from_mode(mode: DockThemeMode) -> Self {
        let mut theme = if mode.is_dark() {
            Self::dark()
        } else {
            Self::light()
        };
        theme.mode = mode;
        theme
    }

    pub fn light() -> Self {
        Self {
            mode: DockThemeMode::Light,
            glass: GlassProfile::default(),
            accent: AccentColor::default(),
            tint_level: DockThemeMode::Light.default_tint_level(),
            base_icon_size: 48.0,
            max_magnification: 1.75,
            magnification_radius: 168.0,
            icon_gap: 6.5,
            pill_padding_x: 15.0,
            pill_padding_y: 6.5,
            edge_gap: DockPreferences::EDGE_GAP,
            edge: DockEdge::default(),
            separator_width: 14.0,
            dot_radius: 2.0,
            show_indicators: true,
            tint_rgba: [0.96, 0.98, 1.0, 0.16],
            pill_blur_radius: 2.2,
            pill_bevel_width: 24.0,
            pill_refraction_strength: 1.10,
            pill_dispersion: 0.0,
            pill_specular_intensity: 0.34,
            pill_shadow_opacity: 0.30,
            tooltip_bg_argb: 0xDC_F6F8FC,
            tooltip_border_argb: 0x60_FFFFFF,
            tooltip_text_argb: 0xFF_161A22,
            dot_light: -0.495,
            separator_light: -0.228,
        }
    }

    pub fn dark() -> Self {
        Self {
            mode: DockThemeMode::Dark,
            glass: GlassProfile::default(),
            accent: AccentColor::default(),
            tint_level: DockThemeMode::Dark.default_tint_level(),
            base_icon_size: 48.0,
            max_magnification: 1.75,
            magnification_radius: 168.0,
            icon_gap: 6.5,
            pill_padding_x: 15.0,
            pill_padding_y: 6.5,
            edge_gap: DockPreferences::EDGE_GAP,
            edge: DockEdge::default(),
            separator_width: 14.0,
            dot_radius: 2.0,
            show_indicators: true,
            tint_rgba: [0.09, 0.11, 0.15, 0.30],
            pill_blur_radius: 2.2,
            pill_bevel_width: 24.0,
            pill_refraction_strength: 1.10,
            pill_dispersion: 0.0,
            pill_specular_intensity: 0.30,
            pill_shadow_opacity: 0.42,
            tooltip_bg_argb: 0xE2_1A1E26,
            tooltip_border_argb: 0x48_FFFFFF,
            tooltip_text_argb: 0xFF_F2F5FA,
            dot_light: 0.475,
            separator_light: 0.265,
        }
    }

    pub fn with_overrides(mut self, icon_size: f32, max_magnification: f32) -> Self {
        self.base_icon_size = DockPreferences::clamp_icon_size(icon_size);
        self.max_magnification = DockPreferences::clamp_magnification(max_magnification);
        self
    }

    /// How much further from its edge than it is by default the Dock floats (less: nearer).
    pub fn raised(&self) -> f32 {
        self.edge_gap - DockPreferences::EDGE_GAP
    }

    pub fn with_tint_level(mut self, level: Option<f32>) -> Self {
        if let Some(level) = level.filter(|level| level.is_finite()) {
            self.tint_level = level.clamp(0.0, 1.0);
        }
        self
    }

    /// The theme `appearance` gives the Dock and its chrome, the OS in dark mode or not.
    pub fn from_appearance(appearance: Appearance, os_dark: bool) -> Self {
        Self::from_mode(appearance.glass_mode(os_dark))
            .with_overrides(appearance.dock.icon_size, appearance.dock.magnification)
            .with_appearance(appearance, os_dark)
    }

    pub fn with_appearance(mut self, appearance: Appearance, os_dark: bool) -> Self {
        let dark = appearance.interface.dark(os_dark);
        self.mode = appearance.glass_mode(os_dark);
        self.accent = appearance.accent;
        self.show_indicators = appearance.dock.show_indicators;
        self.edge_gap = DockPreferences::clamp_edge_gap(appearance.dock.edge_gap);
        self.edge = appearance.dock.edge.sanitize();
        self = self.with_glass(appearance.glass.sanitize());
        let chrome = Self::from_mode(if dark { DockThemeMode::Dark } else { DockThemeMode::Light });
        self.tooltip_bg_argb = chrome.tooltip_bg_argb;
        self.tooltip_border_argb = chrome.tooltip_border_argb;
        self.tooltip_text_argb = chrome.tooltip_text_argb;
        self
    }

    /// This theme with its glass in `mode` instead (Control Center's Appearance switch):
    /// the same glass settings, accent, sizes and chrome, as `from_appearance` gives once the
    /// glass style is fixed to `mode`.
    pub fn with_mode(&self, mode: DockThemeMode) -> Self {
        let mut next = Self::from_mode(mode)
            .with_overrides(self.base_icon_size, self.max_magnification)
            .with_glass(GlassProfile {
                style: GlassMode::fixed(mode),
                ..self.glass
            });
        next.accent = self.accent;
        next.show_indicators = self.show_indicators;
        next.edge_gap = self.edge_gap;
        next.edge = self.edge;
        next.tooltip_bg_argb = self.tooltip_bg_argb;
        next.tooltip_border_argb = self.tooltip_border_argb;
        next.tooltip_text_argb = self.tooltip_text_argb;
        next
    }

    /// The glass settings `glass` on this mode's defaults.
    pub fn with_glass(mut self, glass: GlassProfile) -> Self {
        self.glass = glass;
        self.tint_level = glass.tint(self.mode);
        self.pill_specular_intensity *= glass.rim_light_intensity;
        self.pill_shadow_opacity *= glass.shadow_strength;
        self.pill_bevel_width = glass.bevel_width;
        self.pill_refraction_strength *= glass.refraction_strength;
        self.pill_dispersion = glass.chromatic_dispersion;
        self.pill_blur_radius = glass.blur_radius.unwrap_or(self.pill_blur_radius);
        self
    }

    pub fn gpu_blur_dips(&self) -> f32 {
        let nominal_blur = if self.mode.is_dark() { 0.78 } else { 1.20 };
        // Less tone is clearer glass, not sharper: only a thicker one brings more blur with it.
        self.glass
            .blur_radius
            .unwrap_or_else(|| self.tint_ramp(nominal_blur, 3.0).max(nominal_blur))
    }

    /// How far what is seen through a sheet of this glass is blurred, at least: a Gaussian's
    /// deviation in DIPs, as macOS 27's at the theme's own blur (1.6 pt, measured as its glass blurs
    /// a line). The Dock's own is `dock_blur_dips`.
    pub fn soft_dips(&self) -> f32 {
        let nominal = if self.mode.is_dark() { 0.78 } else { 1.20 };
        1.76 * self.gpu_blur_dips() / nominal
    }

    /// How dark the Dock's own shadow is. macOS's casts none, and neither does this one at the
    /// setting's default; more of it is there for who asks for it.
    pub fn dock_shadow(&self) -> f32 {
        let own = if self.mode.is_dark() { 0.42 } else { 0.30 };
        own * 3.0 * (self.glass.shadow_strength - 1.0).max(0.0)
    }

    /// The light on the Dock's edge, as its shaders take it (`dock_rim`): where it falls (0 along
    /// the top and the foot, 1 all round, 2 nowhere), how bright, how wide (DIPs), and how much
    /// light the glass setting gives any rim.
    pub fn edge_light(&self) -> [f32; 4] {
        let falls = match self.edge.light {
            DockEdgeLight::TopAndFoot => 0.0,
            DockEdgeLight::Around => 1.0,
            DockEdgeLight::Off => 2.0,
        };
        [falls, self.edge.brightness, self.edge.width, self.glass.rim_light_intensity]
    }

    /// How wide the bevel of a sheet of this glass is, in DIPs (the Dock's own is `dock_lens`):
    /// macOS 27's bends what is behind it in a band this narrow
    /// (six at the setting's default), and past that the setting widens it faster and faster.
    pub fn dock_bevel(&self) -> f32 {
        let asked = self.glass.bevel_width / 24.0;
        6.0 * asked * asked.max(1.0).powi(2)
    }

    /// How far that bevel bends it at the very edge, in DIPs: the further the wider it is.
    pub fn dock_bend(&self) -> f32 {
        let wide = (self.glass.bevel_width / 24.0).max(1.0);
        16.0 * wide * self.glass.refraction_strength
    }

    /// How much of the light (or the shade) glass takes on for its text is left at this tone, over
    /// `0..=1`: all of it from the default up, none at the start of the slider, where the glass is
    /// clear and its text follows what is behind instead.
    pub fn tone_kept(&self) -> f32 {
        (self.tint_level / self.mode.default_tint_level()).clamp(0.0, 1.0)
    }

    /// How far the glass blurs what is behind it: a Gaussian's deviation, in DIPs. Next to none
    /// up to the default, then more and more to the end of the Blur slider.
    pub fn frost_dips(&self) -> f32 {
        Self::frost_at(self.gpu_blur_dips())
    }

    fn frost_at(blur: f32) -> f32 {
        14.0 * (blur / 3.0).clamp(0.0, 1.0).powf(2.4)
    }

    /// How far the Dock's own glass blurs what is behind it, the same way: four points at the
    /// setting's default, as measured on macOS Tahoe's Dock, and from there to clear glass at one
    /// end of the slider and as frosted as any at the other.
    pub fn dock_blur_dips(&self) -> f32 {
        // Where on the scale of `frost_at` those four points are.
        const TAHOE: f32 = 1.78;
        let nominal = if self.mode.is_dark() { 0.78 } else { 1.20 };
        let blur = self.gpu_blur_dips();
        Self::frost_at(if blur <= nominal {
            TAHOE * blur / nominal
        } else {
            TAHOE + (3.0 - TAHOE) * (blur - nominal) / (3.0 - nominal)
        })
    }

    /// How much of the Dock (`0..=1`) shows that blur in place of the few taps that are enough for
    /// a slight one: all of it at the default.
    pub fn dock_frost(&self) -> f32 {
        let t = ((self.dock_blur_dips() - 1.6) / 2.2).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// The Dock's lens, in DIPs: how wide the round of its edge is, and how much further in the
    /// very edge looks. Measured on macOS Tahoe's Dock, row by row, it is a quarter of a circle 20
    /// points wide that looks 60 in; the glass settings start from there.
    pub fn dock_lens(&self) -> [f32; 2] {
        let asked = self.glass.bevel_width / 24.0;
        let bends = self.glass.refraction_strength * (self.glass.ior - 1.0) / 0.52;
        [20.0 * asked, 60.0 * asked.min(1.0) * asked.max(1.0).sqrt() * bends]
    }

    /// How much of the glass (`0..=1`) shows that blur in place of the few taps that are enough
    /// for a slight one.
    pub fn frost(&self) -> f32 {
        Self::frost_of(self.frost_dips())
    }

    /// The same for a blur of `dips`.
    pub fn frost_of(dips: f32) -> f32 {
        let t = ((dips - 1.6) / 2.9).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    /// The blur of a sheet of this glass that is read all over, in DIPs, over something as
    /// `busy` (`0..=1`) as that: the Dock's own over what is calm, and as much more as it takes
    /// for the letters over what is not.
    pub fn sheet_blur_dips(&self, busy: f32) -> f32 {
        let own = self.frost_dips();
        own + (own.max(Self::BUSY_BLUR) - own) * busy.clamp(0.0, 1.0)
    }

    /// The blur it takes to read over a page of text, in DIPs.
    const BUSY_BLUR: f32 = 10.0;

    pub fn flat_glass_opacity(&self) -> f32 {
        self.tint_ramp(0.30, 1.0)
    }

    fn tint_ramp(&self, nominal: f32, max: f32) -> f32 {
        let default = self.mode.default_tint_level();
        if self.tint_level <= default {
            nominal * (self.tint_level / default)
        } else {
            nominal + (max - nominal) * ((self.tint_level - default) / (1.0 - default))
        }
    }

    pub fn dock_glass_tint(&self) -> [f32; 4] {
        let [r, g, b, opacity] = self.tint_rgba;
        let gray = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        let [r, g, b] = self.glass.colorize([gray; 3], 0.28);
        [r, g, b, opacity]
    }

    pub fn dock_glass_blur_radius(&self) -> f32 {
        (self.pill_blur_radius + 1.5).min(5.0)
    }
}

impl Default for DockTheme {
    fn default() -> Self {
        Self::light()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tint_ranges_from_clear_to_opaque_and_keeps_fixed_defaults() {
        for (mode, level, blur) in [
            (DockThemeMode::Light, 0.12, 1.20),
            (DockThemeMode::Dark, 0.055, 0.78),
            (DockThemeMode::DynamicLight, 0.12, 1.20),
            (DockThemeMode::DynamicDark, 0.055, 0.78),
        ] {
            let theme = DockTheme::from_mode(mode);
            assert_eq!(
                (theme.mode, theme.tint_level, theme.gpu_blur_dips()),
                (mode, level, blur)
            );
            assert_eq!(theme.flat_glass_opacity(), 0.30);
            let clear = theme.clone().with_tint_level(Some(-1.0));
            assert_eq!(
                (
                    clear.tint_level,
                    clear.gpu_blur_dips(),
                    clear.flat_glass_opacity()
                ),
                (0.0, blur, 0.0)
            );
            assert_eq!((clear.tone_kept(), theme.tone_kept()), (0.0, 1.0));
            let opaque = theme.with_tint_level(Some(2.0));
            assert_eq!(
                (
                    opaque.tint_level,
                    opaque.gpu_blur_dips(),
                    opaque.flat_glass_opacity()
                ),
                (1.0, 3.0, 1.0)
            );
        }
    }

    /// The whole of the Blur slider past the default shows, and the default is as clear as ever.
    #[test]
    fn the_blur_slider_goes_from_clear_to_frosted() {
        for mode in [DockThemeMode::Light, DockThemeMode::Dark] {
            assert_eq!(DockTheme::from_mode(mode).frost(), 0.0, "{mode:?}");
        }
        let at = |blur: f32| {
            let glass = GlassProfile {
                blur_radius: Some(blur),
                ..GlassProfile::default()
            };
            DockTheme::from_mode(DockThemeMode::Light).with_glass(glass)
        };
        assert_eq!((at(0.0).frost_dips(), at(0.0).frost()), (0.0, 0.0));
        let steps: Vec<f32> = [1.2, 1.6, 2.0, 2.4, 3.0].map(|blur| at(blur).frost_dips()).into();
        assert!(steps.windows(2).all(|pair| pair[1] > pair[0] * 1.4), "{steps:?}");
        assert!(at(1.6).frost() > 0.3 && at(3.0).frost() == 1.0);
        assert!(at(3.0).frost_dips() > 12.0);
    }

    /// The Dock is macOS Tahoe's as it comes, and every setting still moves it from there.
    #[test]
    fn the_docks_glass_starts_as_tahoes_and_follows_the_settings() {
        for mode in [DockThemeMode::Light, DockThemeMode::Dark] {
            let theme = DockTheme::from_mode(mode);
            assert!((theme.dock_blur_dips() - 4.0).abs() < 0.02, "{}", theme.dock_blur_dips());
            assert_eq!(theme.dock_frost(), 1.0);
            let [wide, bend] = theme.dock_lens();
            assert!((wide - 20.0).abs() < 0.01 && (bend - 60.0).abs() < 0.01, "{wide} {bend}");

            let with = |glass: GlassProfile| theme.clone().with_glass(glass);
            let own = GlassProfile::default();
            let blurs: Vec<f32> = [0.0, 0.4, 1.2, 2.0, 3.0]
                .map(|blur| with(GlassProfile { blur_radius: Some(blur), ..own }).dock_blur_dips())
                .into();
            assert!(blurs[0] == 0.0 && blurs[4] > 12.0, "{blurs:?}");
            assert!(blurs.windows(2).all(|pair| pair[1] > pair[0]), "{blurs:?}");
            let lens = |glass| with(glass).dock_lens();
            assert!(lens(GlassProfile { bevel_width: 8.0, ..own })[0] < wide);
            assert!(lens(GlassProfile { bevel_width: 36.0, ..own })[0] > wide);
            assert!(lens(GlassProfile { refraction_strength: 0.5, ..own })[1] < bend);
            assert!(lens(GlassProfile { refraction_strength: 1.5, ..own })[1] > bend);
        }
    }

    #[test]
    fn another_glass_mode_keeps_every_other_setting() {
        let appearance = Appearance {
            interface: crate::InterfaceTheme::Dark,
            accent: AccentColor::Pink,
            glass: GlassProfile {
                style: GlassMode::MatchSystem,
                bevel_width: 30.0,
                rim_light_intensity: 0.7,
                shadow_strength: 1.3,
                tint_level: Some(0.4),
                ..GlassProfile::default()
            },
            dock: DockPreferences {
                icon_size: 56.0,
                show_indicators: false,
                ..DockPreferences::default()
            },
            ..Appearance::default()
        };
        for os_dark in [false, true] {
            let theme = DockTheme::from_appearance(appearance, os_dark);
            for mode in [
                DockThemeMode::Light,
                DockThemeMode::Dark,
                DockThemeMode::DynamicLight,
                DockThemeMode::DynamicDark,
            ] {
                let mut fixed = appearance;
                fixed.glass.style = GlassMode::fixed(mode);
                assert_eq!(
                    theme.with_mode(mode),
                    DockTheme::from_appearance(fixed, os_dark),
                    "{mode:?}, OS dark {os_dark}"
                );
            }
        }
    }
}

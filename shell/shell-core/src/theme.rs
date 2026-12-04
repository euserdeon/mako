use serde::{Deserialize, Serialize};

/// Visual theme mode for the Dock glass capsule and chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockThemeMode {
    #[default]
    Light,
    Dark,
}

/// Complete styling tokens for the Tidal Glass Dock.
#[derive(Debug, Clone, PartialEq)]
pub struct DockTheme {
    pub mode: DockThemeMode,
    pub base_icon_size: f32,
    pub max_magnification: f32,
    pub magnification_radius: f32,
    pub icon_gap: f32,
    pub pill_padding_x: f32,
    pub pill_padding_y: f32,
    pub bottom_margin: f32,
    pub separator_width: f32,
    pub dot_radius: f32,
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
    pub dot_active_argb: u32,
    pub dot_running_argb: u32,
    pub separator_argb: u32,
}

impl DockTheme {
    pub fn from_mode(mode: DockThemeMode) -> Self {
        match mode {
            DockThemeMode::Light => Self::light(),
            DockThemeMode::Dark => Self::dark(),
        }
    }

    pub fn light() -> Self {
        Self {
            mode: DockThemeMode::Light,
            base_icon_size: 48.0,
            max_magnification: 1.75,
            magnification_radius: 168.0,
            icon_gap: 6.5,
            pill_padding_x: 15.0,
            pill_padding_y: 6.5,
            bottom_margin: 8.0,
            separator_width: 14.0,
            dot_radius: 1.9,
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
            // Crisp luminous white dot (with subtle dark backing shadow in renderer for any background).
            dot_active_argb: 0xF5_FFFFFF,
            dot_running_argb: 0xC8_E8F0FA,
            separator_argb: 0x42_FFFFFF,
        }
    }

    pub fn dark() -> Self {
        Self {
            mode: DockThemeMode::Dark,
            base_icon_size: 48.0,
            max_magnification: 1.75,
            magnification_radius: 168.0,
            icon_gap: 6.5,
            pill_padding_x: 15.0,
            pill_padding_y: 6.5,
            bottom_margin: 8.0,
            separator_width: 14.0,
            dot_radius: 1.9,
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
            // Crisp luminous white dot (with subtle dark backing shadow in renderer for any background).
            dot_active_argb: 0xF5_FFFFFF,
            dot_running_argb: 0xC4_DCE6F4,
            separator_argb: 0x42_FFFFFF,
        }
    }

    pub fn with_overrides(mut self, icon_size: f32, max_magnification: f32) -> Self {
        self.base_icon_size = icon_size.clamp(32.0, 72.0);
        self.max_magnification = max_magnification.clamp(1.0, 2.25);
        self
    }

    pub fn dock_glass_tint(&self) -> [f32; 4] {
        let [r, g, b, opacity] = self.tint_rgba;
        let gray = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        [gray, gray, gray, opacity]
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

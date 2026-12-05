//! Dark (macOS Tahoe reference) and Light visual design tokens for Mako Finder.

use serde::{Deserialize, Serialize};

/// Visual theme mode for Mako Finder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FinderThemeMode {
    #[default]
    Dark,
    Light,
}

impl FinderThemeMode {
    #[inline]
    pub const fn toggled(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Complete palette and geometry tokens for the Finder window, floating Liquid Glass sidebar,
/// toolbar capsules, zebra rows, Miller columns, and Quick Look sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct FinderTheme {
    pub mode: FinderThemeMode,

    // Window & content surfaces (`0xAA_RRGGBB`)
    pub window_bg: u32,
    pub content_bg: u32,
    pub row_alt_bg: u32,
    pub row_hover_bg: u32,
    pub row_selected_focused_bg: u32,
    pub row_selected_unfocused_bg: u32,
    pub row_selected_text: u32,
    pub drop_target_ring: u32,
    pub drop_target_fill: u32,
    pub marquee_fill: u32,
    pub marquee_border: u32,

    // Floating inset Liquid Glass sidebar
    pub sidebar_bg: u32,
    pub sidebar_border_top: u32,
    pub sidebar_border_bottom: u32,
    pub sidebar_shadow: u32,
    pub sidebar_item_active_bg: u32,
    pub sidebar_item_hover_bg: u32,
    pub sidebar_section_text: u32,
    pub sidebar_item_text: u32,
    pub sidebar_icon_tint: u32,

    // Top Liquid Glass toolbar capsules & tabs
    pub toolbar_pill_bg: u32,
    pub toolbar_pill_hover_bg: u32,
    pub toolbar_pill_active_bg: u32,
    pub toolbar_pill_border_top: u32,
    pub toolbar_pill_border_bottom: u32,
    pub toolbar_icon_color: u32,
    pub toolbar_icon_disabled: u32,
    pub tab_bar_bg: u32,
    pub tab_active_bg: u32,
    pub tab_inactive_bg: u32,

    // Typography & dividers
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub header_text: u32,
    pub divider_hairline: u32,
    pub scrollbar_thumb: u32,
    pub scrollbar_thumb_hover: u32,

    // Inline edit / search field
    pub input_bg: u32,
    pub input_border_focus: u32,
    pub input_selection_bg: u32,

    // Quick Look modal sheet
    pub quicklook_scrim: u32,
    pub quicklook_bg: u32,
    pub quicklook_header_bg: u32,
    pub quicklook_border: u32,

    // macOS Traffic Lights
    pub traffic_close: u32,
    pub traffic_minimize: u32,
    pub traffic_maximize: u32,
    pub traffic_unfocused: u32,
    pub traffic_glyph: u32,

    // Folder gradient colors (authentic macOS blue)
    pub folder_top: u32,
    pub folder_bottom: u32,
    pub folder_tab: u32,
    pub folder_highlight: u32,
    pub folder_glyph_tint: u32,
}

impl FinderTheme {
    pub fn from_mode(mode: FinderThemeMode) -> Self {
        match mode {
            FinderThemeMode::Dark => Self::dark(),
            FinderThemeMode::Light => Self::light(),
        }
    }

    /// Reference-matched macOS Tahoe Dark palette.
    pub fn dark() -> Self {
        Self {
            mode: FinderThemeMode::Dark,

            window_bg: 0xFF_1C1B22,
            content_bg: 0xFF_1C1B22,
            row_alt_bg: 0xFF_24232B,
            row_hover_bg: 0x10_FFFFFF,
            row_selected_focused_bg: 0xFF_0A64DC,
            row_selected_unfocused_bg: 0xFF_383742,
            row_selected_text: 0xFF_FFFFFF,
            drop_target_ring: 0xFF_3898FF,
            drop_target_fill: 0x26_0A84FF,
            marquee_fill: 0x28_0A84FF,
            marquee_border: 0x99_3898FF,

            sidebar_bg: 0xF0_26262B,
            sidebar_border_top: 0x26_FFFFFF,
            sidebar_border_bottom: 0x12_FFFFFF,
            sidebar_shadow: 0x54_000000,
            sidebar_item_active_bg: 0x22_FFFFFF,
            sidebar_item_hover_bg: 0x10_FFFFFF,
            sidebar_section_text: 0xFF_7A7A84,
            sidebar_item_text: 0xFF_E6E6EC,
            sidebar_icon_tint: 0xFF_B4B4BE,

            toolbar_pill_bg: 0xEB_2B2A32,
            toolbar_pill_hover_bg: 0xF2_373640,
            toolbar_pill_active_bg: 0xFF_42414E,
            toolbar_pill_border_top: 0x28_FFFFFF,
            toolbar_pill_border_bottom: 0x10_FFFFFF,
            toolbar_icon_color: 0xFF_E4E4EC,
            toolbar_icon_disabled: 0xFF_60606A,
            tab_bar_bg: 0xFF_18171E,
            tab_active_bg: 0xFF_292832,
            tab_inactive_bg: 0x00_000000,

            text_primary: 0xFF_EFEFF5,
            text_secondary: 0xFF_9B9BA6,
            text_muted: 0xFF_747480,
            header_text: 0xFF_9E9EA8,
            divider_hairline: 0x16_FFFFFF,
            scrollbar_thumb: 0x58_FFFFFF,
            scrollbar_thumb_hover: 0x8C_FFFFFF,

            input_bg: 0xFF_16151C,
            input_border_focus: 0xCC_0A84FF,
            input_selection_bg: 0x66_0A84FF,

            quicklook_scrim: 0x80_09090D,
            quicklook_bg: 0xF5_222129,
            quicklook_header_bg: 0xFA_2A2932,
            quicklook_border: 0x30_FFFFFF,

            traffic_close: 0xFF_FF5F57,
            traffic_minimize: 0xFF_FEBC2E,
            traffic_maximize: 0xFF_28C840,
            traffic_unfocused: 0xFF_4B4B52,
            traffic_glyph: 0xCC_380E0A,

            folder_top: 0xFF_66CCFF,
            folder_bottom: 0xFF_2B92F6,
            folder_tab: 0xFF_4EB2F4,
            folder_highlight: 0x55_FFFFFF,
            folder_glyph_tint: 0x90_14579E,
        }
    }

    /// Clean macOS Tahoe Light palette.
    pub fn light() -> Self {
        Self {
            mode: FinderThemeMode::Light,

            window_bg: 0xFF_FFFFFF,
            content_bg: 0xFF_FFFFFF,
            row_alt_bg: 0xFF_F4F5F8,
            row_hover_bg: 0x0C_000000,
            row_selected_focused_bg: 0xFF_0068E8,
            row_selected_unfocused_bg: 0xFF_DCDDE2,
            row_selected_text: 0xFF_FFFFFF,
            drop_target_ring: 0xFF_007AFF,
            drop_target_fill: 0x1F_007AFF,
            marquee_fill: 0x22_007AFF,
            marquee_border: 0x99_007AFF,

            sidebar_bg: 0xF2_EEF0F5,
            sidebar_border_top: 0xCC_FFFFFF,
            sidebar_border_bottom: 0x22_000000,
            sidebar_shadow: 0x22_000000,
            sidebar_item_active_bg: 0x18_000000,
            sidebar_item_hover_bg: 0x0B_000000,
            sidebar_section_text: 0xFF_7A7D87,
            sidebar_item_text: 0xFF_1D1D22,
            sidebar_icon_tint: 0xFF_525660,

            toolbar_pill_bg: 0xF2_F1F2F6,
            toolbar_pill_hover_bg: 0xFF_E6E8EE,
            toolbar_pill_active_bg: 0xFF_DCDFE8,
            toolbar_pill_border_top: 0xDD_FFFFFF,
            toolbar_pill_border_bottom: 0x20_000000,
            toolbar_icon_color: 0xFF_2B2D34,
            toolbar_icon_disabled: 0xFF_A8ACB6,
            tab_bar_bg: 0xFF_ECEEF3,
            tab_active_bg: 0xFF_FFFFFF,
            tab_inactive_bg: 0x00_000000,

            text_primary: 0xFF_1D1D22,
            text_secondary: 0xFF_60636D,
            text_muted: 0xFF_868994,
            header_text: 0xFF_626570,
            divider_hairline: 0x1A_000000,
            scrollbar_thumb: 0x45_000000,
            scrollbar_thumb_hover: 0x72_000000,

            input_bg: 0xFF_FFFFFF,
            input_border_focus: 0xCC_007AFF,
            input_selection_bg: 0x44_007AFF,

            quicklook_scrim: 0x52_101218,
            quicklook_bg: 0xFA_F8F9FC,
            quicklook_header_bg: 0xFF_EEF0F5,
            quicklook_border: 0x28_000000,

            traffic_close: 0xFF_FF5F57,
            traffic_minimize: 0xFF_FEBC2E,
            traffic_maximize: 0xFF_28C840,
            traffic_unfocused: 0xFF_D0D2D8,
            traffic_glyph: 0xCC_380E0A,

            folder_top: 0xFF_6DCFFF,
            folder_bottom: 0xFF_2A92F6,
            folder_tab: 0xFF_50B4F5,
            folder_highlight: 0x66_FFFFFF,
            folder_glyph_tint: 0x92_14579E,
        }
    }
}

impl Default for FinderTheme {
    fn default() -> Self {
        Self::dark()
    }
}

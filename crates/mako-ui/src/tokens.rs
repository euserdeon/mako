//! macOS 27 Golden Gate semantic design tokens: palette, typography scale, and radii.

use mako_chrome::TrafficLightPalette;
use shell_core::{AccentColor, Appearance};

use crate::color::mix_rgb;

/// Canonical macOS 27 Golden Gate corner radii in DIPs.
pub struct CornerRadius;

impl CornerRadius {
    pub const WINDOW: f32 = 26.0;
    pub const SHEET: f32 = 14.0;
    pub const CARD: f32 = 12.0;
    pub const ROW_PILL: f32 = 7.0;
    pub const ICON_TILE: f32 = 5.5;
    pub const TAG: f32 = 4.0;
}

/// Canonical macOS 27 Golden Gate typography scale in DIPs.
pub struct Typography;

impl Typography {
    pub const PAGE_TITLE: f32 = 17.0;
    pub const CARD_TITLE: f32 = 14.0;
    pub const SIDEBAR: f32 = 13.5;
    pub const BODY: f32 = 13.0;
    pub const VALUE: f32 = 12.5;
    pub const CAPTION: f32 = 12.0;
    pub const FOOTNOTE: f32 = 11.0;
    pub const MICRO: f32 = 10.0;
}

/// The glass of toolbar items (`widgets::toolbar`), measured on macOS 27 Finder captures in both
/// themes: a flat frosted body, a fine light line along the top and a fainter one along the
/// bottom, a dark hairline outside that is strongest at the sides, and a soft shadow in light.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolbarTokens {
    /// The body's tint over the blurred toolbar behind it.
    pub tint: u32,
    /// Shadow under the glass (none in dark: the toolbar shows no shade between items).
    pub shadow: u32,
    /// The light line one point wide along the top, and along the bottom.
    pub top_line: u32,
    pub bottom_line: u32,
    /// The hairline just outside the glass: at the top and bottom, and at the sides.
    pub edge: u32,
    pub edge_side: u32,
    /// A soft glow a few points in from the top, and from the bottom.
    pub top_glow: u32,
    pub bottom_glow: u32,
    /// The pill under a selected item (and, fainter, under a hovered one).
    pub selected: u32,
    /// The line between two neighbouring items that are not selected.
    pub divider: u32,
    /// Glyph ink, and the share of it a disabled item keeps.
    pub ink: u32,
    pub disabled: f32,
}

impl ToolbarTokens {
    pub const fn new(dark: bool) -> Self {
        if dark {
            Self {
                tint: 0x12_FFFFFF,
                shadow: 0x00_000000,
                top_line: 0x47_FFFFFF,
                bottom_line: 0x2E_FFFFFF,
                edge: 0x21_000000,
                edge_side: 0x2E_000000,
                top_glow: 0x18_FFFFFF,
                bottom_glow: 0x10_FFFFFF,
                selected: 0x1C_FFFFFF,
                divider: 0x4C_FFFFFF,
                ink: 0xFF_FFFFFF,
                disabled: 0.3,
            }
        } else {
            Self {
                tint: 0xEB_FFFFFF,
                shadow: 0x09_000000,
                top_line: 0x99_FFFFFF,
                bottom_line: 0x00_FFFFFF,
                edge: 0x03_000000,
                edge_side: 0x04_000000,
                top_glow: 0x00_FFFFFF,
                bottom_glow: 0x00_FFFFFF,
                selected: 0x1A_000000,
                divider: 0x10_000000,
                ink: 0xFF_1D1D22,
                disabled: 0.3,
            }
        }
    }
}

/// Complete semantic color palette for Mako's macOS 27 Golden Gate UI, light and dark, with
/// live user `AccentColor` support.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeTokens {
    pub dark: bool,
    /// Toolbar items' glass.
    pub toolbar: ToolbarTokens,

    // Window & sidebar surfaces
    pub background: u32,
    pub sidebar: u32,
    pub sidebar_edge: u32,
    pub panel: u32,
    pub panel_sheen: f32,
    pub panel_shadow: u32,
    pub panel_rim: u32,
    pub panel_rim_low: u32,
    pub glass_tint: u32,
    /// Frosted glass backdrop tint for in-window pop-up pickers (`PopupList`).
    pub popup_tint: u32,

    // Segmented controls & push buttons
    pub track_fill: u32,
    pub segment: u32,
    pub segment_hover: u32,
    pub segment_divider: u32,
    pub button_rim: u32,
    pub button_shadow: u32,

    // Cards & controls
    pub card: u32,
    pub card_rim: u32,
    pub card_rim_low: u32,
    pub control: u32,
    pub control_hover: u32,
    pub control_pressed: u32,
    pub separator: u32,
    pub track: u32,
    pub knob: u32,

    /// Off switch track (and hover step that stays distinct from `card` on both light and dark).
    pub switch_off: u32,
    pub switch_off_hover: u32,

    // Dynamic accent tokens (default to macOS system blue; overridden by `with_accent`).
    pub blue: u32,
    pub blue_hover: u32,
    pub blue_row: u32,

    // Search field
    pub search: u32,
    pub search_top: u32,
    pub search_rim: u32,
    pub search_rim_low: u32,

    // Text hierarchy
    pub primary: u32,
    pub secondary: u32,
    pub muted: u32,

    // Lists, tables & sheets
    pub row_alt: u32,
    pub row_hover: u32,
    pub row_selected_unfocused: u32,
    pub scrim: u32,

    // Semantic status colors
    pub destructive: u32,
    pub destructive_hover: u32,
    pub warning: u32,
    pub success: u32,
}

impl ThemeTokens {
    /// Builds the Golden Gate palette for `dark` with the default macOS system blue accent.
    pub const fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                toolbar: ToolbarTokens::new(true),
                background: 0xFF_1C1C1E,
                sidebar: 0xFF_2A2A2C,
                sidebar_edge: 0x48_000000,
                panel: 0x40_1C1C20,
                panel_sheen: 0.03,
                panel_shadow: 0x40_000000,
                panel_rim: 0x30_FFFFFF,
                panel_rim_low: 0x14_FFFFFF,
                glass_tint: 0x1A_FFFFFF,
                popup_tint: 0xB8_2C2C30,
                track_fill: 0xFF_323236,
                segment: 0xFF_636366,
                segment_hover: 0x14_FFFFFF,
                segment_divider: 0x26_FFFFFF,
                button_rim: 0x26_FFFFFF,
                button_shadow: 0x40_000000,
                card: 0xFF_2A2A2C,
                card_rim: 0x24_FFFFFF,
                card_rim_low: 0x0A_FFFFFF,
                control: 0xFF_414145,
                control_hover: 0xFF_4C4C50,
                control_pressed: 0xFF_58585D,
                separator: 0xFF_3A3A3C,
                track: 0xFF_4A4A4E,
                knob: 0xFF_F2F2F2,
                switch_off: 0xFF_48484D,
                switch_off_hover: 0xFF_5E5E64,
                blue: 0xFF_0A84FF,
                blue_hover: 0xFF_3D9BFF,
                blue_row: 0xFF_0058D0,
                search: 0xD8_2C2C30,
                search_top: 0xD8_45454A,
                search_rim: 0x5C_FFFFFF,
                search_rim_low: 0x1A_FFFFFF,
                primary: 0xFF_EFEFF5,
                secondary: 0xFF_9B9BA6,
                muted: 0xFF_747480,
                row_alt: 0xFF_232326,
                row_hover: 0x10_FFFFFF,
                row_selected_unfocused: 0xFF_3A3A3E,
                scrim: 0x80_09090D,
                destructive: 0xFF_FF453A,
                destructive_hover: 0xFF_FF6961,
                warning: 0xFF_FF9F0A,
                success: 0xFF_30D158,
            }
        } else {
            Self {
                dark: false,
                toolbar: ToolbarTokens::new(false),
                background: 0xFF_FBFBFB,
                sidebar: 0xFF_EEEEF0,
                sidebar_edge: 0x14_000000,
                panel: 0x8C_F4F4F6,
                panel_sheen: 0.10,
                panel_shadow: 0x1E_000000,
                panel_rim: 0xB0_FFFFFF,
                panel_rim_low: 0x12_000000,
                glass_tint: 0x66_FFFFFF,
                popup_tint: 0xB4_FAFAFC,
                track_fill: 0xFF_E4E4E7,
                segment: 0xFF_FFFFFF,
                segment_hover: 0x0D_000000,
                segment_divider: 0x1F_000000,
                button_rim: 0x14_000000,
                button_shadow: 0x26_000000,
                card: 0xFF_F2F2F2,
                card_rim: 0x0A_000000,
                card_rim_low: 0x0F_000000,
                control: 0xFF_FFFFFF,
                control_hover: 0xFF_E8E8EC,
                control_pressed: 0xFF_DCDCE2,
                separator: 0xFF_E3E3E3,
                track: 0xFF_D9D9D9,
                knob: 0xFF_FFFFFF,
                switch_off: 0xFF_D4D4D8,
                switch_off_hover: 0xFF_BDBDC3,
                blue: 0xFF_007AFF,
                blue_hover: 0xFF_0066DB,
                blue_row: 0xFF_0064E1,
                search: 0xE6_F2F2F5,
                search_top: 0xF5_FFFFFF,
                search_rim: 0xFF_FFFFFF,
                search_rim_low: 0x1F_000000,
                primary: 0xFF_1D1D22,
                secondary: 0xFF_60636D,
                muted: 0xFF_868994,
                row_alt: 0xFF_F4F4F6,
                row_hover: 0x0C_000000,
                row_selected_unfocused: 0xFF_DCDDE2,
                scrim: 0x52_101218,
                destructive: 0xFF_FF3B30,
                destructive_hover: 0xFF_D72E25,
                warning: 0xFF_FF9500,
                success: 0xFF_34C759,
            }
        }
    }

    pub const fn dark() -> Self {
        Self::new(true)
    }

    pub const fn light() -> Self {
        Self::new(false)
    }

    /// Derives the complete Golden Gate palette from Mako's live `Appearance` and OS dark flag.
    pub fn from_appearance(appearance: &Appearance, os_dark: bool) -> Self {
        let dark = appearance.interface.dark(os_dark);
        let base = Self::new(dark);
        match appearance.accent {
            AccentColor::Multicolor => base,
            accent => base.with_accent(accent.rgb()),
        }
    }

    /// Replaces the accent color (`0xRRGGBB`) across interactive highlights and selection pills.
    pub fn with_accent(mut self, accent: u32) -> Self {
        self.blue = 0xFF00_0000 | (accent & 0x00FF_FFFF);
        self.blue_hover = if self.dark {
            mix_rgb(accent, 0xFF_FFFF, 0.20)
        } else {
            mix_rgb(accent, 0x00_0000, 0.14)
        };
        self.blue_row = mix_rgb(accent, 0x00_0000, 0.18);
        self
    }

    /// Canonical `mako-chrome` traffic-light palette for this theme polarity.
    pub fn traffic_lights(&self) -> TrafficLightPalette {
        if self.dark {
            TrafficLightPalette::dark()
        } else {
            TrafficLightPalette::light()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_never_matches_card_in_either_theme() {
        for dark in [false, true] {
            let t = ThemeTokens::new(dark);
            assert_ne!(t.control_hover, t.card);
            assert_ne!(t.control_pressed, t.control_hover);
            assert_ne!(t.switch_off_hover, t.switch_off);
            assert_ne!(t.switch_off_hover, t.card);
            assert_ne!(t.blue_hover, t.blue);
        }
    }

    #[test]
    fn appearance_applies_custom_accent_and_keeps_system_blue_for_multicolor() {
        let mut appearance = Appearance {
            accent: AccentColor::Multicolor,
            ..Appearance::default()
        };
        let def = ThemeTokens::from_appearance(&appearance, true);
        assert_eq!(def.blue, ThemeTokens::dark().blue);

        appearance.accent = AccentColor::Purple;
        let purple = ThemeTokens::from_appearance(&appearance, true);
        assert_eq!(purple.blue, 0xFF00_0000 | AccentColor::Purple.rgb());
        assert_ne!(purple.blue_row, ThemeTokens::dark().blue_row);
    }
}

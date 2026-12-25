//! Dark (macOS Tahoe reference) and Light visual design tokens for Mako Finder.

use mako_chrome::TrafficLightPalette;
use mako_ui::color::with_alpha;
use mako_ui::tokens::ThemeTokens;
use serde::{Deserialize, Serialize};
use shell_core::{AccentColor, Appearance};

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
    /// A row's icon and name.
    pub sidebar_item_text: u32,
    /// The pill under the row of the folder on screen, and its icon and name.
    pub sidebar_selected_bg: u32,
    pub sidebar_selected_text: u32,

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

    // Standardized macOS Traffic Lights (from `mako-chrome`)
    pub traffic_lights: TrafficLightPalette,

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

    /// Derives the complete Finder palette from Mako's unified Golden Gate `ThemeTokens`
    /// (neutral macOS 27 grays + user `AccentColor`), keeping Finder visually locked to Settings
    /// and Calendar.
    pub fn from_tokens(tokens: &ThemeTokens) -> Self {
        let mode = if tokens.dark {
            FinderThemeMode::Dark
        } else {
            FinderThemeMode::Light
        };
        let accent = tokens.blue;
        let neutral =
            |alpha| with_alpha(if tokens.dark { 0xFF_FFFFFF } else { 0xFF_000000 }, alpha);
        Self {
            mode,
            window_bg: tokens.background,
            content_bg: tokens.background,
            row_alt_bg: tokens.row_alt,
            row_hover_bg: tokens.row_hover,
            row_selected_focused_bg: tokens.blue_row,
            row_selected_unfocused_bg: tokens.row_selected_unfocused,
            row_selected_text: 0xFF_FFFFFF,
            drop_target_ring: accent,
            drop_target_fill: with_alpha(accent, if tokens.dark { 0.16 } else { 0.12 }),
            marquee_fill: with_alpha(accent, if tokens.dark { 0.16 } else { 0.13 }),
            marquee_border: with_alpha(accent, 0.65),

            sidebar_bg: tokens.sidebar,
            sidebar_border_top: tokens.panel_rim,
            sidebar_border_bottom: tokens.panel_rim_low,
            sidebar_shadow: tokens.panel_shadow,
            sidebar_item_active_bg: tokens.blue_row,
            sidebar_item_hover_bg: neutral(if tokens.dark { 0.045 } else { 0.028 }),
            sidebar_section_text: tokens.secondary,
            sidebar_item_text: tokens.primary,
            sidebar_selected_bg: neutral(if tokens.dark { 0.07 } else { 0.042 }),
            sidebar_selected_text: accent,

            toolbar_pill_bg: tokens.control,
            toolbar_pill_hover_bg: tokens.control_hover,
            toolbar_pill_active_bg: tokens.segment,
            toolbar_pill_border_top: tokens.panel_rim,
            toolbar_pill_border_bottom: tokens.panel_rim_low,
            toolbar_icon_color: tokens.primary,
            toolbar_icon_disabled: tokens.muted,
            tab_bar_bg: if tokens.dark { 0xFF_161618 } else { 0xFF_ECECEF },
            tab_active_bg: tokens.card,
            tab_inactive_bg: 0x00_000000,

            text_primary: tokens.primary,
            text_secondary: tokens.secondary,
            text_muted: tokens.muted,
            header_text: tokens.secondary,
            divider_hairline: with_alpha(tokens.separator, if tokens.dark { 0.72 } else { 0.85 }),
            scrollbar_thumb: with_alpha(tokens.secondary, 0.45),
            scrollbar_thumb_hover: with_alpha(tokens.secondary, 0.72),

            input_bg: tokens.search,
            input_border_focus: with_alpha(accent, 0.85),
            input_selection_bg: with_alpha(accent, 0.36),

            quicklook_scrim: tokens.scrim,
            quicklook_bg: with_alpha(tokens.background, 0.96),
            quicklook_header_bg: tokens.card,
            quicklook_border: tokens.card_rim,

            traffic_lights: tokens.traffic_lights(),

            folder_top: if tokens.dark { 0xFF_66CCFF } else { 0xFF_6DCFFF },
            folder_bottom: if tokens.dark { 0xFF_2B92F6 } else { 0xFF_2A92F6 },
            folder_tab: if tokens.dark { 0xFF_4EB2F4 } else { 0xFF_50B4F5 },
            folder_highlight: if tokens.dark { 0x55_FFFFFF } else { 0x66_FFFFFF },
            folder_glyph_tint: if tokens.dark { 0x90_14579E } else { 0x92_14579E },
        }
    }

    /// Derives the Finder palette directly from Mako's live `Appearance` and OS dark mode.
    pub fn from_appearance(appearance: &Appearance, os_dark: bool) -> Self {
        let tokens = ThemeTokens::from_appearance(appearance, os_dark);
        let mut theme = Self::from_tokens(&tokens);
        // Graphite's own grey would leave the selected row dimmer than the others.
        if appearance.accent == AccentColor::Graphite {
            theme.sidebar_selected_text = tokens.primary;
        }
        theme
    }

    /// Reference-matched macOS 27 Golden Gate Dark palette.
    pub fn dark() -> Self {
        Self::from_tokens(&ThemeTokens::dark())
    }

    /// Clean macOS 27 Golden Gate Light palette.
    pub fn light() -> Self {
        Self::from_tokens(&ThemeTokens::light())
    }
}

impl Default for FinderTheme {
    fn default() -> Self {
        Self::dark()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphite_keeps_the_selected_sidebar_row_legible() {
        let app = Appearance { accent: AccentColor::Graphite, ..Appearance::default() };
        for dark in [false, true] {
            let tokens = ThemeTokens::from_appearance(&app, dark);
            assert_eq!(FinderTheme::from_appearance(&app, dark).sidebar_selected_text, tokens.primary);
        }
    }

    #[test]
    fn finder_theme_follows_mako_ui_tokens_and_accent() {
        let app = Appearance {
            accent: AccentColor::Purple,
            ..Appearance::default()
        };
        let theme = FinderTheme::from_appearance(&app, true);
        let tokens = ThemeTokens::from_appearance(&app, true);
        assert_eq!(theme.window_bg, tokens.background);
        assert_eq!(theme.row_selected_focused_bg, tokens.blue_row);
        assert_eq!(theme.drop_target_ring, tokens.blue);
        assert_eq!(theme.sidebar_selected_text, 0xFF00_0000 | AccentColor::Purple.rgb());
        assert_eq!(theme.sidebar_item_text, tokens.primary);
    }
}

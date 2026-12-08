//! The colours Mako's own apps are drawn in, light and dark.

use finder_core::FinderTheme;

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(crate) background: u32,
    pub(crate) sidebar: u32,
    pub(crate) sidebar_edge: u32,
    pub(crate) panel: u32,
    pub(crate) panel_sheen: f32,
    pub(crate) panel_shadow: u32,
    pub(crate) panel_rim: u32,
    pub(crate) panel_rim_low: u32,
    pub(crate) glass_tint: u32,
    pub(crate) track_fill: u32,
    pub(crate) segment: u32,
    pub(crate) segment_hover: u32,
    pub(crate) segment_divider: u32,
    pub(crate) button_rim: u32,
    pub(crate) button_shadow: u32,
    pub(crate) card: u32,
    pub(crate) card_rim: u32,
    pub(crate) card_rim_low: u32,
    pub(crate) control: u32,
    pub(crate) control_hover: u32,
    pub(crate) separator: u32,
    pub(crate) track: u32,
    pub(crate) knob: u32,
    /// Off switch track, and under the pointer: a step darker (lighter in dark mode) than
    /// the card, so hover reads on both.
    pub(crate) switch_off: u32,
    pub(crate) switch_off_hover: u32,
    pub(crate) blue: u32,
    /// The on track under the pointer.
    pub(crate) blue_hover: u32,
    pub(crate) blue_row: u32,
    pub(crate) search: u32,
    pub(crate) search_top: u32,
    pub(crate) search_rim: u32,
    pub(crate) search_rim_low: u32,
    pub(crate) primary: u32,
    pub(crate) secondary: u32,
}

impl Palette {
    pub(crate) fn new(finder: &FinderTheme, dark: bool) -> Self {
        // Neutral macOS greys and system blues (no blue cast in the surfaces).
        if dark {
            Self {
                background: 0xFF_1C1C1E,
                sidebar: 0xFF_2A2A2C,
                sidebar_edge: 0x48_000000,
                // Tahoe's dark sidebar is a dark smoked glass: the wallpaper's hue shows
                // through, its brightness does not.
                panel: 0x40_1C1C20,
                panel_sheen: 0.03,
                panel_shadow: 0x40_000000,
                panel_rim: 0x30_FFFFFF,
                panel_rim_low: 0x14_FFFFFF,
                glass_tint: 0x1A_FFFFFF,
                track_fill: 0xFF_323236,
                segment: 0xFF_636366,
                segment_hover: 0x14_FFFFFF,
                segment_divider: 0x26_FFFFFF,
                button_rim: 0x26_FFFFFF,
                button_shadow: 0x40_000000,
                // Apple's dark grouped box: a lifted grey with a lit top rim.
                card: 0xFF_2A2A2C,
                card_rim: 0x24_FFFFFF,
                card_rim_low: 0x0A_FFFFFF,
                control: 0xFF_414145,
                control_hover: 0xFF_4C4C50,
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
                primary: finder.text_primary,
                secondary: finder.text_secondary,
            }
        } else {
            Self {
                background: 0xFF_FBFBFB,
                sidebar: 0xFF_EEEEF0,
                sidebar_edge: 0x14_000000,
                panel: 0x8C_F4F4F6,
                panel_sheen: 0.10,
                panel_shadow: 0x1E_000000,
                panel_rim: 0xB0_FFFFFF,
                panel_rim_low: 0x12_000000,
                glass_tint: 0x66_FFFFFF,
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
                control_hover: 0xFF_F2F2F2,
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
                primary: finder.text_primary,
                secondary: finder.text_secondary,
            }
        }
    }

    /// The same palette with the user's accent colour in place of the system blue: `accent`
    /// is its `0xRRGGBB`.
    pub(crate) fn with_accent(mut self, accent: u32, dark: bool) -> Self {
        let mix = |toward: u32, t: f32| {
            let channel = |shift: u32| {
                let from = ((accent >> shift) & 0xFF) as f32;
                let to = ((toward >> shift) & 0xFF) as f32;
                ((from + (to - from) * t).round() as u32) << shift
            };
            0xFF00_0000 | channel(16) | channel(8) | channel(0)
        };
        self.blue = 0xFF00_0000 | (accent & 0x00FF_FFFF);
        self.blue_hover = if dark {
            mix(0xFF_FFFF, 0.2)
        } else {
            mix(0x00_0000, 0.14)
        };
        self.blue_row = mix(0x00_0000, 0.18);
        self
    }
}

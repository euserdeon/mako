//! Visual tokens, geometry metrics, rectangles, and window capability flags for Mako chrome.

/// Lightweight axis-aligned floating-point rectangle in window-local physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChromeRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl ChromeRect {
    #[inline]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[inline]
    pub const fn right(self) -> f32 {
        self.x + self.width
    }

    #[inline]
    pub const fn bottom(self) -> f32 {
        self.y + self.height
    }

    #[inline]
    pub const fn center_x(self) -> f32 {
        self.x + self.width * 0.5
    }

    #[inline]
    pub const fn center_y(self) -> f32 {
        self.y + self.height * 0.5
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.width <= 0.0 || self.height <= 0.0
    }

    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }
}

/// Integer pixel clipping rectangle `[x0, x1) x [y0, y1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ChromeClipRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl ChromeClipRect {
    #[inline]
    pub const fn from_size(width: usize, height: usize) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: width as i32,
            y1: height as i32,
        }
    }

    #[inline]
    pub fn from_rect(r: ChromeRect) -> Self {
        Self {
            x0: r.x.floor() as i32,
            y0: r.y.floor() as i32,
            x1: r.right().ceil() as i32,
            y1: r.bottom().ceil() as i32,
        }
    }

    #[inline]
    pub const fn intersect(self, other: Self) -> Self {
        Self {
            x0: if self.x0 > other.x0 { self.x0 } else { other.x0 },
            y0: if self.y0 > other.y0 { self.y0 } else { other.y0 },
            x1: if self.x1 < other.x1 { self.x1 } else { other.x1 },
            y1: if self.y1 < other.y1 { self.y1 } else { other.y1 },
        }
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

/// Theme polarity used by window chrome tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
pub enum ChromeThemeMode {
    #[default]
    Dark,
    Light,
}

/// The three macOS-inspired window control traffic lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
pub enum TrafficLightKind {
    Close,
    Minimize,
    Maximize,
}

impl TrafficLightKind {
    pub const ALL: [Self; 3] = [Self::Close, Self::Minimize, Self::Maximize];
}

/// Horizontal alignment of the traffic light group inside a titlebar band.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
pub enum TrafficLightSide {
    #[default]
    Left,
    Right,
}

/// Straight-alpha `0xAARRGGBB` optical color set for a single Liquid Glass traffic light orb.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficLightButtonColors {
    /// Rich gel-glass core fill (`0xFF_RRGGBB`).
    pub fill: u32,
    /// Luminous lower-belly caustic bounce glow (`0xFF_RRGGBB`).
    pub caustic: u32,
    /// Tinted meniscus specular highlight (`0xFF_RRGGBB`).
    pub meniscus: u32,
    /// Subtle colored halo/border tint (`0xAA_RRGGBB`).
    pub border: u32,
    /// Compressed core fill while pressed (`0xFF_RRGGBB`).
    pub pressed_fill: u32,
    pub pressed_border: u32,
    pub glyph: u32,
}

/// Complete Liquid Glass color palette for Mako traffic lights in Light or Dark mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficLightPalette {
    pub is_dark_surface: bool,
    pub close: TrafficLightButtonColors,
    pub minimize: TrafficLightButtonColors,
    pub maximize: TrafficLightButtonColors,
    pub unfocused_fill: u32,
    pub unfocused_border: u32,
    /// Frosted milky/white-gray disabled top tone (for non-closable / modal-blocked windows).
    pub disabled_top: u32,
    /// Frosted milky/white-gray disabled bottom tone.
    pub disabled_bottom: u32,
    pub disabled_border: u32,
    pub disabled_rim: u32,
}

impl TrafficLightPalette {
    #[inline]
    pub const fn for_mode(mode: ChromeThemeMode) -> Self {
        match mode {
            ChromeThemeMode::Dark => Self::dark(),
            ChromeThemeMode::Light => Self::light(),
        }
    }

    /// Reference-matched macOS Tahoe Liquid Glass Dark palette.
    pub const fn dark() -> Self {
        Self {
            is_dark_surface: true,
            close: TrafficLightButtonColors {
                fill: 0xFF_FA4E46,
                caustic: 0xFF_FF8A7E,
                meniscus: 0xFF_FFE2DE,
                border: 0x58_FF6B63,
                pressed_fill: 0xFF_C43B35,
                pressed_border: 0x60_A1322C,
                glyph: 0xDC_4A0000,
            },
            minimize: TrafficLightButtonColors {
                fill: 0xFF_FBB418,
                caustic: 0xFF_FFE468,
                meniscus: 0xFF_FFF4C8,
                border: 0x58_FFC845,
                pressed_fill: 0xFF_C48B16,
                pressed_border: 0x60_9F7216,
                glyph: 0xDC_6B3800,
            },
            maximize: TrafficLightButtonColors {
                fill: 0xFF_20C43A,
                caustic: 0xFF_7AFF7E,
                meniscus: 0xFF_DCFFE0,
                border: 0x58_42E05A,
                pressed_fill: 0xFF_18942B,
                pressed_border: 0x60_157824,
                glyph: 0xDC_004A00,
            },
            unfocused_fill: 0xFF_4F5058,
            unfocused_border: 0x38_FFFFFF,
            disabled_top: 0xD0_686B74,
            disabled_bottom: 0xC8_4D5058,
            disabled_border: 0x32_FFFFFF,
            disabled_rim: 0x42_FFFFFF,
        }
    }

    /// Reference-matched macOS Tahoe Liquid Glass Light palette (with milky frosted disabled orb).
    pub const fn light() -> Self {
        Self {
            is_dark_surface: false,
            close: TrafficLightButtonColors {
                fill: 0xFF_FA524A,
                caustic: 0xFF_FF8F84,
                meniscus: 0xFF_FFE6E2,
                border: 0x50_FF6259,
                pressed_fill: 0xFF_CE4039,
                pressed_border: 0x58_AE342E,
                glyph: 0xDC_4D0000,
            },
            minimize: TrafficLightButtonColors {
                fill: 0xFF_FBB81E,
                caustic: 0xFF_FFE674,
                meniscus: 0xFF_FFF6D2,
                border: 0x50_F5B82E,
                pressed_fill: 0xFF_CE931A,
                pressed_border: 0x58_A87914,
                glyph: 0xDC_6E3B00,
            },
            maximize: TrafficLightButtonColors {
                fill: 0xFF_24C83E,
                caustic: 0xFF_86FF8A,
                meniscus: 0xFF_E0FFE4,
                border: 0x50_3CD854,
                pressed_fill: 0xFF_1C9C30,
                pressed_border: 0x58_168226,
                glyph: 0xDC_004D00,
            },
            unfocused_fill: 0xFF_CACCD4,
            unfocused_border: 0x26_000000,
            // Milky frosted light-gray orb matching the disabled reference image on light surfaces.
            disabled_top: 0xEC_EAECEF,
            disabled_bottom: 0xE6_D7D9DF,
            disabled_border: 0x22_000000,
            disabled_rim: 0x88_FFFFFF,
        }
    }

    #[inline]
    pub const fn colors_for(&self, kind: TrafficLightKind) -> TrafficLightButtonColors {
        match kind {
            TrafficLightKind::Close => self.close,
            TrafficLightKind::Minimize => self.minimize,
            TrafficLightKind::Maximize => self.maximize,
        }
    }
}

/// Canonical DIP metrics for macOS traffic lights and resize borders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrafficLightMetrics {
    /// Outer diameter of each traffic light circle in DIPs (standard macOS: `12.0`).
    pub diameter: f32,
    /// Center-to-center horizontal step between adjacent traffic lights in DIPs (standard: `20.0`).
    pub spacing: f32,
    /// Hover envelope padding around the 3-button cluster in DIPs (standard: `4.0`).
    pub group_pad: f32,
    /// Invisible resize border thickness along the 8 outer window edges in DIPs (standard: `6.0`).
    pub resize_border: f32,
}

impl TrafficLightMetrics {
    pub const MACOS_STANDARD: Self = Self {
        diameter: 12.0,
        spacing: 20.0,
        group_pad: 4.0,
        resize_border: 6.0,
    };
}

impl Default for TrafficLightMetrics {
    fn default() -> Self {
        Self::MACOS_STANDARD
    }
}

/// Capabilities of the host window (determines which traffic lights and resize borders are active).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowCapabilities {
    pub closable: bool,
    pub minimizable: bool,
    pub maximizable: bool,
    pub resizable: bool,
}

impl WindowCapabilities {
    pub const STANDARD: Self = Self {
        closable: true,
        minimizable: true,
        maximizable: true,
        resizable: true,
    };

    pub const DIALOG: Self = Self {
        closable: true,
        minimizable: false,
        maximizable: false,
        resizable: false,
    };

    pub const NON_MAXIMIZABLE: Self = Self {
        closable: true,
        minimizable: true,
        maximizable: false,
        resizable: false,
    };

    #[inline]
    pub const fn is_enabled(self, kind: TrafficLightKind) -> bool {
        match kind {
            TrafficLightKind::Close => self.closable,
            TrafficLightKind::Minimize => self.minimizable,
            TrafficLightKind::Maximize => self.maximizable,
        }
    }
}

impl Default for WindowCapabilities {
    fn default() -> Self {
        Self::STANDARD
    }
}

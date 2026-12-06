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

/// Straight-alpha `0xAARRGGBB` color set for a single traffic light button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficLightButtonColors {
    pub fill: u32,
    pub border: u32,
    pub pressed_fill: u32,
    pub pressed_border: u32,
    pub glyph: u32,
}

/// Complete color palette for Mako traffic lights in Light or Dark mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficLightPalette {
    pub close: TrafficLightButtonColors,
    pub minimize: TrafficLightButtonColors,
    pub maximize: TrafficLightButtonColors,
    pub unfocused_fill: u32,
    pub unfocused_border: u32,
    pub disabled_fill: u32,
    pub disabled_border: u32,
}

impl TrafficLightPalette {
    #[inline]
    pub const fn for_mode(mode: ChromeThemeMode) -> Self {
        match mode {
            ChromeThemeMode::Dark => Self::dark(),
            ChromeThemeMode::Light => Self::light(),
        }
    }

    /// Reference-matched macOS Tahoe Dark palette.
    pub const fn dark() -> Self {
        Self {
            close: TrafficLightButtonColors {
                fill: 0xFF_FF5F57,
                border: 0x50_E0443E,
                pressed_fill: 0xFF_C9443D,
                pressed_border: 0x60_A1322C,
                glyph: 0xD4_4D0000,
            },
            minimize: TrafficLightButtonColors {
                fill: 0xFF_FEBC2E,
                border: 0x50_DEA123,
                pressed_fill: 0xFF_C7911F,
                pressed_border: 0x60_9F7216,
                glyph: 0xD4_6E3B00,
            },
            maximize: TrafficLightButtonColors {
                fill: 0xFF_28C840,
                border: 0x50_1AAB29,
                pressed_fill: 0xFF_1E9A31,
                pressed_border: 0x60_157824,
                glyph: 0xD4_004D00,
            },
            unfocused_fill: 0xFF_4B4B52,
            unfocused_border: 0x30_FFFFFF,
            disabled_fill: 0x66_4B4B52,
            disabled_border: 0x24_FFFFFF,
        }
    }

    /// Reference-matched macOS Tahoe Light palette.
    pub const fn light() -> Self {
        Self {
            close: TrafficLightButtonColors {
                fill: 0xFF_FF5F57,
                border: 0x48_E0443E,
                pressed_fill: 0xFF_D64740,
                pressed_border: 0x58_AE342E,
                glyph: 0xD8_4D0000,
            },
            minimize: TrafficLightButtonColors {
                fill: 0xFF_FEBC2E,
                border: 0x48_DEA123,
                pressed_fill: 0xFF_D49B1E,
                pressed_border: 0x58_A87914,
                glyph: 0xD8_6E3B00,
            },
            maximize: TrafficLightButtonColors {
                fill: 0xFF_28C840,
                border: 0x48_1AAB29,
                pressed_fill: 0xFF_1EA632,
                pressed_border: 0x58_168226,
                glyph: 0xD8_004D00,
            },
            unfocused_fill: 0xFF_D0D2D8,
            unfocused_border: 0x26_000000,
            disabled_fill: 0x70_D0D2D8,
            disabled_border: 0x1C_000000,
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

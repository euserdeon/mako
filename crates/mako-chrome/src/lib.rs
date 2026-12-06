#![forbid(unsafe_code)]
//! Shared platform-agnostic Window Chrome & macOS Traffic Lights for Mako.
//!
//! Single source of truth for:
//! - Canonical Light/Dark visual palettes, metrics, and window capabilities (`spec`)
//! - Unified Titlebar & Sidebar-Integrated chrome geometry and 8-edge resize borders (`layout`)
//! - Pointer/focus/maximize/press interaction state machine with release-to-confirm clicks (`state`)
//! - Zero-allocation analytic SDF rasterizer for circles, hairline rims, and glyphs (`raster`)
//!
//! Zero OS dependencies so every Mako native app (`mako-finder`, future `mako-settings`, etc.)
//! and the optional third-party Win32 titlebar decorator DLL share pixel-identical traffic lights.

pub mod anim;
pub mod layout;
pub mod raster;
pub mod spec;
pub mod state;

pub use anim::{ChromeAnimSnapshot, ChromeAnimation, ChromeSpring};
pub use layout::{ChromeLayout, ChromeStyle, ResizeEdge, TrafficLightsLayout};
pub use raster::{
    TrafficGlyphKind, TrafficLightRasterCache, blend_premul_over, fill_rounded_top_bar_bgra,
    fill_top_bar_bgra_corners, render_traffic_lights, render_traffic_lights_animated,
    straight_to_premul,
};
pub use spec::{
    ChromeClipRect, ChromeRect, ChromeThemeMode, TrafficLightButtonColors, TrafficLightKind,
    TrafficLightMetrics, TrafficLightPalette, TrafficLightSide, WindowCapabilities,
};
pub use state::{
    ChromeAction, ChromeHitTarget, ChromeUpdate, TrafficLightVisualState, WindowChromeState,
};

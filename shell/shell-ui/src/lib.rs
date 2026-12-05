#![forbid(unsafe_code)]
//! Dock layout, parabolic macOS magnification curve, spring animations, and hit testing.

pub mod dock_layout;
pub mod glass_menu;

pub use dock_layout::{
    DOCK_SHADOW_PAD_BOTTOM, DOCK_SHADOW_PAD_X, DockRenderScene, DockUiState, HitResult,
    HoverBlobLayout, IconSlotLayout, RectF, TooltipLayout,
};
pub use glass_menu::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, compute_menu_origin};

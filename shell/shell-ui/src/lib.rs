#![forbid(unsafe_code)]
//! Dock layout, parabolic macOS magnification curve, spring animations, and hit testing.

pub mod dock_layout;
pub mod glass_menu;
pub mod menu_bar_layout;

pub use dock_layout::{
    DOCK_SHADOW_PAD_BOTTOM, DOCK_SHADOW_PAD_X, DRAG_THRESHOLD_PX, DockDragOutcome, DockRenderScene,
    DockUiState, HitResult, HoverBlobLayout, IconSlotLayout, RectF, TooltipLayout,
};
pub use glass_menu::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, compute_menu_origin};
pub use menu_bar_layout::{
    BackdropLuma, BarVeil, MENU_BAR_EDGE_PAD_DIP, MENU_BAR_HEIGHT_DIP,
    MENU_BAR_MIN_CENTER_GAP_DIP, MenuBarLayout, MenuBarSlot, MenuBarUiState, menu_bar_plate,
    menu_bar_strip_dip,
};

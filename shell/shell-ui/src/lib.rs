#![forbid(unsafe_code)]
//! Dock layout, parabolic macOS magnification curve, spring animations, and hit testing.

pub mod dock_layout;
pub mod dock_name;
pub mod glass_menu;
pub mod menu_bar_layout;

pub use dock_name::{
    NAME_HEIGHT_DIP, NAME_MAX_TEXT_DIP, NAME_SHADOW_DIP, NAME_TEXT_DIP, NameBubble, NamePose, name_stage,
};
pub use dock_layout::{
    DOCK_SHADOW_PAD_BOTTOM, DOCK_SHADOW_PAD_X, DRAG_THRESHOLD_PX, DockDragOutcome, DockRenderScene,
    DockUiState, HitResult, HoverBlobLayout, IconSlotLayout, RectF,
};
pub use glass_menu::{
    AnchorPlacement, CLOSE_FADE_DURATION, GlassMenuEntry, GlassMenuIcon, MENU_DISABLED_ALPHA,
    MENU_ITEM_HEIGHT_DIPS, MENU_LABEL_ALPHA, MENU_SECTION_HEIGHT_DIPS, MENU_SEPARATOR_HEIGHT_DIPS, MENU_SHORTCUT_ALPHA,
    MENU_TEXT_DIPS, OPEN_FADE_DURATION, close_fade_alpha, compute_menu_origin,
    concentric_menu_radii, concentric_radii_of_rows, open_fade_alpha,
};
pub use menu_bar_layout::{
    BackdropLuma, BarVeil, MENU_BAR_EDGE_PAD_DIP, MENU_BAR_HEIGHT_DIP,
    MENU_BAR_MIN_CENTER_GAP_DIP, MenuBarLayout, MenuBarSlot, MenuBarUiState, menu_bar_plate,
    menu_bar_strip_dip,
};

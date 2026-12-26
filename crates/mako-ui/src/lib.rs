#![forbid(unsafe_code)]
//! Unified platform-agnostic macOS 27 Golden Gate UI design system for Mako.
//!
//! Single source of truth for:
//! - Geometry & pixel-snapping helpers (`geom`)
//! - Premultiplied/straight color math & adaptive veils (`color`)
//! - Unified damped springs with deterministic 0%-idle settling (`motion`)
//! - Canonical SDF primitives & bounded glyph mask cache (`sdf`)
//! - Clipped premultiplied-BGRA CPU `Canvas` with gradients, shadows & focus rings (`canvas`)
//! - Cached TrueType `TextEngine` (`text`) and 5x7 fallback (`bitmap_font`)
//! - Shared system/toolbar SDF icons (`icons`)
//! - Window-internal Liquid Glass capsules & lenses (`glass_surface`) — consumes `tidal-glass`
//!   read-only without altering its optics
//! - Golden Gate `ThemeTokens` driven by `shell_core::Appearance` (`tokens`)

pub mod bitmap_font;
pub mod canvas;
pub mod color;
pub mod cupertino;
pub mod geom;
pub mod glass_surface;
pub mod icons;
pub mod line_icons;
pub mod menu_icons;
pub mod motion;
pub mod sdf;
pub mod text;
pub mod tokens;
pub mod typeface;
pub mod widgets;

pub use canvas::{Canvas, ClipRect};
pub use color::{
    adaptive_veil, blend_premul_over, blend_straight, color_argb, lerp_premul, mix_argb,
    straight_to_premul, with_alpha,
};
pub use geom::{RectF, inflate, inset_rect, pill_overlap, snap_rect};
pub use glass_surface::{
    Frost, GlassKeep, LensSource, box_blur, glass_capsule, glass_panel, glass_rim, liquid_lens,
};
pub use icons::{SymbolAtlas, ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
pub use motion::{
    DampedSpring, MotionPreference, SmoothScroller, SpringSpec, spring_step, spring_substep,
};
pub use sdf::GlyphCache;
pub use text::{FontFace, TextCacheBudget, TextEngine, letter_curve};
pub use tokens::{CornerRadius, ThemeTokens, ToolbarTokens, Typography};
pub use typeface::ipanema;

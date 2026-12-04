#![forbid(unsafe_code)]
//! High-performance CPU renderer for Mako Finder:
//! - TrueType grayscale AA typography (`fontdue` glyph atlas)
//! - Procedural SDF macOS blue folders & SF-style monochrome vector icons
//! - macOS Tahoe Liquid Glass floating sidebar & toolbar capsules
//! - Region-clipped dirty-rect compositing for `< 0.5 ms` hover/selection repaints

pub mod finder_renderer;
pub mod icons;
pub mod primitives;
pub mod text;

pub use finder_renderer::{FinderRenderContext, FinderRenderer};
pub use icons::{MacIconAtlas, ToolbarIconKind, generate_finder_dock_icon};
pub use primitives::{Canvas, ClipRect};
pub use text::{FontFace, TextEngine};

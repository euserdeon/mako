#![forbid(unsafe_code)]
//! High-performance CPU renderer for Mako Finder:
//! - TrueType grayscale AA typography (`fontdue` glyph atlas)
//! - Procedural SDF macOS blue folders & SF-style monochrome vector icons
//! - macOS Tahoe Liquid Glass floating sidebar & toolbar capsules
//! - Region-clipped dirty-rect compositing for `< 0.5 ms` hover/selection repaints

pub mod chrome;
mod disk_art;
mod file_art;
pub mod finder_renderer;
pub mod icon_cache;
pub mod icons;
pub mod primitives;
pub mod quick_look;
mod sidebar_glyphs;
pub mod syntax;
pub mod text;

pub use finder_renderer::{FinderRenderContext, FinderRenderer, Painted, PlayingFilm};
pub use icon_cache::IconLruCache;
pub use icons::{
    FileIconVariant, MacIconAtlas, ToolbarIconKind, frame_film_thumbnail, frame_image_thumbnail, frame_pdf_thumbnail,
    generate_finder_dock_icon,
};
pub use primitives::{Canvas, ClipRect};
pub use text::{FontFace, TextEngine};

#![forbid(unsafe_code)]
//! Scene renderer abstraction and CPU Tidal Glass Dock renderer.

pub mod dock_renderer;
pub mod font;

pub use dock_renderer::{SceneRenderer, TidalGlassDockRenderer, generate_fallback_icon};

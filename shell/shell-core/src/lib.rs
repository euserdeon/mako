#![forbid(unsafe_code)]
//! Pure platform-agnostic domain logic for the Mako shell.
//!
//! Zero OS, zero windowing, and zero GPU dependencies (enforced by CI tree gate).

pub mod display;
pub mod dock;
pub mod dock_visibility;
pub mod error;
pub mod policy;
pub mod theme;
pub mod window;

pub mod appearance;

pub use appearance::{
    AccentColor, Appearance, DockPreferences, GlassMode, GlassParameter, GlassPreset, GlassProfile,
    InterfaceTheme, WindowAnimationSettings,
};
pub use display::{DockAppsScope, DockDisplays, dock_anchor};
pub use dock::{DockCommand, DockConfig, DockItem, DockModel, PinnedApp};
pub use dock_visibility::{DockHideMode, DockSlide, DockVisibility, VisibilityInput};
pub use error::CoreError;
pub use policy::should_show_in_dock;
pub use theme::{DockTheme, DockThemeMode};
pub use window::{
    IconBitmap, MonitorMetrics, ScreenRect, WindowId, WindowInfo, display_name_from_exe,
    normalize_app_id,
};

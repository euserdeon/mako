#![forbid(unsafe_code)]
//! Hexagonal port traits bridging `shell-core` and `finder-core` to OS adapters (`platform-windows`, `platform-linux`).

pub mod finder;

pub use finder::{
    ClipboardFiles, DiskKind, DiskState, DriveVolume, FallbackGlyph, FallbackPixels, FileIconPort,
    FilesystemPort, FontFaceSlot, FontSourcePort, FsEntryRaw, GlyphFallback, KnownFolderKind,
    LoadFontFace, MakesFallback, SystemFonts,
};

use shell_core::{IconBitmap, MonitorMetrics, ScreenRect, WindowId, WindowInfo};
use thiserror::Error;

/// Errors returned by OS platform adapters implementing `shell-ports`.
#[derive(Debug, Error)]
pub enum PortError {
    #[error("operation is not supported on this platform: {0}")]
    Unsupported(&'static str),

    #[error("OS call `{op}` failed: {message}")]
    OsError { op: &'static str, message: String },

    #[error("failed to launch application `{exec}`: {message}")]
    LaunchFailed { exec: String, message: String },

    #[error("another shell instance is already running")]
    AlreadyRunning,
}

/// Enumerates and controls top-level native OS windows.
pub trait WindowTracker {
    fn list_windows(&self) -> Result<Vec<WindowInfo>, PortError>;
    fn focus_or_toggle(&self, id: WindowId) -> Result<(), PortError>;
    fn close_window(&self, id: WindowId) -> Result<(), PortError>;
}

/// Launches desktop applications.
pub trait AppLauncher {
    fn launch(&self, exec: &str, args: &[String]) -> Result<(), PortError>;
}

/// Resolves and caches premultiplied BGRA application icons.
pub trait IconProvider {
    fn get_icon(
        &mut self,
        app_id: &str,
        exec_path: &str,
        window: Option<WindowId>,
        desired_size: u32,
    ) -> IconBitmap;
}

/// Supplies pixel-aligned desktop backdrop (wallpaper) pixels for optical refraction.
pub trait BackdropProvider {
    /// Reloads the current desktop wallpaper for `monitor`.
    fn refresh(&mut self, monitor: MonitorMetrics) -> Result<(), PortError>;

    /// Copies a `rect` (in physical screen coordinates) from the cached desktop wallpaper into
    /// `dst_xrgb` (`0x00RRGGBB`, length = `rect.width * rect.height`).
    fn sample_rect(&self, rect: ScreenRect, dst_xrgb: &mut [u32]);
}

/// Optional desktop work-area reservation (e.g. Win32 `SHAppBarMessage`).
pub trait AppBarHost {
    fn reserve_bottom(&mut self, height_px: i32, monitor: MonitorMetrics) -> Result<(), PortError>;
    fn release(&mut self);
}

/// Global emergency hotkey registration (e.g. `Ctrl+Alt+Shift+F11`).
pub trait HotkeyHost {
    fn is_registered(&self) -> bool;
}

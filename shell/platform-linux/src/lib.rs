#![forbid(unsafe_code)]
//! Linux/Wayland platform adapter stub (F4 roadmap milestone).
//!
//! Exists in F0/F1 to enforce platform-agnostic boundaries across `shell-core` and `shell-ports`.

use shell_core::{IconBitmap, MonitorMetrics, ScreenRect, WindowId, WindowInfo};
use shell_ports::{
    AppBarHost, AppLauncher, BackdropProvider, HotkeyHost, IconProvider, PortError, WindowTracker,
};

#[derive(Debug, Default)]
pub struct LinuxPlatformStub;

impl WindowTracker for LinuxPlatformStub {
    fn list_windows(&self) -> Result<Vec<WindowInfo>, PortError> {
        Err(PortError::Unsupported("Linux WindowTracker (planned F4)"))
    }

    fn focus_or_toggle(&self, _id: WindowId) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux focus_or_toggle (planned F4)"))
    }

    fn close_window(&self, _id: WindowId) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux close_window (planned F4)"))
    }
}

impl AppLauncher for LinuxPlatformStub {
    fn launch(&self, _exec: &str, _args: &[String]) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux AppLauncher (planned F4)"))
    }
}

impl IconProvider for LinuxPlatformStub {
    fn get_icon(
        &mut self,
        _app_id: &str,
        _exec_path: &str,
        _window: Option<WindowId>,
        desired_size: u32,
    ) -> IconBitmap {
        let size = desired_size.clamp(16, 128);
        IconBitmap::new(size, size, vec![0; (size * size) as usize])
    }
}

impl BackdropProvider for LinuxPlatformStub {
    fn refresh(&mut self, _monitor: MonitorMetrics) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux BackdropProvider (planned F4)"))
    }

    fn sample_rect(&self, rect: ScreenRect, dst_xrgb: &mut [u32]) {
        let len = (rect.width.max(0) as usize) * (rect.height.max(0) as usize);
        let fill_len = len.min(dst_xrgb.len());
        dst_xrgb[..fill_len].fill(0x00_202632);
    }
}

impl AppBarHost for LinuxPlatformStub {
    fn reserve_bottom(&mut self, _height_px: i32, _monitor: MonitorMetrics) -> Result<(), PortError> {
        Err(PortError::Unsupported("Linux layer-shell surface (planned F4)"))
    }

    fn release(&mut self) {}
}

impl HotkeyHost for LinuxPlatformStub {
    fn is_registered(&self) -> bool {
        false
    }
}

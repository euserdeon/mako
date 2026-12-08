//! How bright the desktop wallpaper is behind a window, for the sidebar's material.

use std::sync::{Arc, Mutex};
use std::thread;

use shell_core::ScreenRect;
use shell_ports::BackdropProvider;

use crate::primary_monitor_metrics;
use crate::settings_window::SettingsWakeHandle;
use crate::wallpaper::Win32WallpaperBackdrop;

/// The decoded desktop wallpaper, loaded off the UI thread, so the sidebar material can
/// follow how bright the wallpaper is behind it (the host backdrop itself is opaque to us).
#[derive(Clone, Default)]
pub struct WallpaperProbe(Arc<Mutex<Option<Win32WallpaperBackdrop>>>);

impl WallpaperProbe {
    pub(crate) fn load(&self, wake: SettingsWakeHandle) {
        self.load_with_wake(move || wake.wake());
    }

    /// Loads the desktop wallpaper off the UI thread and invokes `on_ready` once sampled.
    pub fn load_with_wake(&self, on_ready: impl FnOnce() + Send + 'static) {
        let slot = self.0.clone();
        let _ = thread::Builder::new()
            .name("mako-app-wallpaper".into())
            .spawn(move || {
                let mut backdrop = Win32WallpaperBackdrop::new();
                if backdrop.refresh(primary_monitor_metrics()).is_ok() {
                    *slot.lock().unwrap() = Some(backdrop);
                    on_ready();
                }
            });
    }

    /// Mean relative luminance (0..=1) of the wallpaper under `rect` (physical screen pixels).
    pub fn luminance(&self, rect: ScreenRect) -> Option<f32> {
        let guard = self.0.lock().ok()?;
        let backdrop = guard.as_ref()?;
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }
        let mut pixels = vec![0u32; (rect.width * rect.height) as usize];
        backdrop.sample_rect(rect, &mut pixels);
        let step = (pixels.len() / 4096).max(1);
        let (mut sum, mut count) = (0.0f32, 0u32);
        for px in pixels.iter().step_by(step) {
            let channel = |shift: u32| ((px >> shift) & 0xFF) as f32 / 255.0;
            sum += 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
            count += 1;
        }
        (count > 0).then(|| sum / count as f32)
    }
}

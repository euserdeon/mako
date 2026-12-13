//! How bright the desktop wallpaper is behind a window, for the sidebar's material.

use std::sync::{Arc, Mutex};
use std::thread;

use shell_core::{IconBitmap, ScreenRect};
use shell_ports::BackdropProvider;

use crate::dpi::{monitor_metrics_at, primary_monitor_metrics};
use crate::settings_window::SettingsWakeHandle;
use crate::wallpaper::Win32WallpaperBackdrop;

/// The decoded wallpaper of the monitor a window is on, loaded off the UI thread, so the
/// sidebar material can follow how bright the wallpaper is behind it (the host backdrop itself
/// is opaque to us).
#[derive(Clone, Default)]
pub struct WallpaperProbe(Arc<Mutex<Probe>>);

#[derive(Default)]
struct Probe {
    /// The monitor last asked for.
    monitor: Option<ScreenRect>,
    /// How many times one was: only the last answer counts.
    asked: u64,
    backdrop: Option<Win32WallpaperBackdrop>,
}

impl WallpaperProbe {
    /// Loads the wallpaper behind `window`; `wake` tells when it is there.
    pub(crate) fn load(&self, window: ScreenRect, wake: SettingsWakeHandle) {
        self.load_for_monitor(monitor_metrics_at(window), move || wake.wake());
    }

    /// Loads the desktop wallpaper off the UI thread and invokes `on_ready` once sampled.
    pub fn load_with_wake(&self, on_ready: impl FnOnce() + Send + 'static) {
        self.load_for_monitor(primary_monitor_metrics(), on_ready);
    }

    fn load_for_monitor(
        &self,
        monitor: shell_core::MonitorMetrics,
        on_ready: impl FnOnce() + Send + 'static,
    ) {
        let asked = {
            let Ok(mut probe) = self.0.lock() else {
                return;
            };
            if probe.monitor != Some(monitor.screen_rect) {
                // Another monitor's says nothing about this one.
                probe.backdrop = None;
            }
            probe.monitor = Some(monitor.screen_rect);
            probe.asked += 1;
            probe.asked
        };
        let slot = self.0.clone();
        let _ = thread::Builder::new()
            .name("mako-app-wallpaper".into())
            .spawn(move || {
                let mut backdrop = Win32WallpaperBackdrop::new();
                if backdrop.refresh(monitor).is_ok()
                    && let Ok(mut probe) = slot.lock()
                    && probe.asked == asked
                {
                    probe.backdrop = Some(backdrop);
                    drop(probe);
                    on_ready();
                }
            });
    }

    /// Loads it again if `window` went to another monitor, or its monitor changed.
    pub(crate) fn follow(&self, window: ScreenRect, wake: SettingsWakeHandle) {
        let monitor = Some(monitor_metrics_at(window).screen_rect);
        let moved = self.0.lock().is_ok_and(|probe| {
            // Not asked for at all yet: the window does that itself, once.
            probe.monitor.is_some() && probe.monitor != monitor
        });
        if moved {
            self.load(window, wake);
        }
    }

    /// Mean relative luminance (0..=1) of the wallpaper under `rect` (physical screen pixels).
    pub fn luminance(&self, rect: ScreenRect) -> Option<f32> {
        let probe = self.0.lock().ok()?;
        let backdrop = probe.backdrop.as_ref()?;
        luminance_of(rect, |x, y| backdrop.pixel(x, y))
    }

    /// Downsamples the already-loaded monitor wallpaper into a compact preview bitmap for
    /// Settings → Wallpaper without touching disk again.
    pub fn thumbnail(&self, width: u32, height: u32) -> Option<IconBitmap> {
        if width == 0 || height == 0 {
            return None;
        }
        let probe = self.0.lock().ok()?;
        let monitor = probe.monitor?;
        let backdrop = probe.backdrop.as_ref()?;
        if monitor.width <= 0 || monitor.height <= 0 {
            return None;
        }
        let mut pixels = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            let sy = monitor.y
                + ((y as f32 + 0.5) / height as f32 * monitor.height as f32) as i32;
            for x in 0..width {
                let sx = monitor.x
                    + ((x as f32 + 0.5) / width as f32 * monitor.width as f32) as i32;
                let px = backdrop.pixel(sx, sy).unwrap_or(0xFF_202832);
                pixels.push(0xFF00_0000 | (px & 0x00FF_FFFF));
            }
        }
        Some(IconBitmap::new(width, height, pixels))
    }
}

/// Mean relative luminance of `rect`, from some 4096 of its pixels spread evenly over it.
fn luminance_of(rect: ScreenRect, pixel: impl Fn(i32, i32) -> Option<u32>) -> Option<f32> {
    if rect.width <= 0 || rect.height <= 0 {
        return None;
    }
    let total = rect.width as usize * rect.height as usize;
    let (mut sum, mut count) = (0.0f32, 0u32);
    for index in (0..total).step_by((total / 4096).max(1)) {
        let x = rect.x + (index % rect.width as usize) as i32;
        let y = rect.y + (index / rect.width as usize) as i32;
        let px = pixel(x, y)?;
        let channel = |shift: u32| ((px >> shift) & 0xFF) as f32 / 255.0;
        sum += 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
        count += 1;
    }
    (count > 0).then(|| sum / count as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn luminance_is_that_of_what_is_under_the_rectangle() {
        // Black left of x = 0, white from there on: two monitors side by side.
        let screen = |x: i32, _| Some(if x < 0 { 0 } else { 0x00FF_FFFF });
        let at = |x| luminance_of(ScreenRect::new(x, 40, 240, 700), screen).unwrap();
        assert_eq!(at(-1920), 0.0);
        assert!((at(300) - 1.0).abs() < 1e-3);
        assert!((at(-120) - 0.5).abs() < 0.02, "{}", at(-120));
        assert_eq!(luminance_of(ScreenRect::new(0, 0, 0, 9), screen), None);
        assert_eq!(luminance_of(ScreenRect::new(0, 0, 9, 9), |_, _| None), None);
    }
}

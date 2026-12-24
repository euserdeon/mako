//! How bright the desktop wallpaper is behind a window, for the sidebar's material.

use std::sync::{Arc, Mutex};
use std::thread;

use shell_core::{IconBitmap, ScreenRect};

use crate::app_window::AppWakeHandle;
use crate::dpi::{monitor_metrics_at, primary_monitor_metrics};
use crate::wallpaper::{
    DecodedWallpaper, colorref_to_opaque_bgra, decode_monitor_wallpaper_bgra_uncached,
    query_monitor_wallpaper,
};

/// Maximum dimensions retained in RAM by [`WallpaperProbe`] (≤ 330 KiB instead of 8–33 MiB
/// for a full 1080p–4K monitor buffer). High enough for crisp Settings previews (320×186) and
/// accurate sidebar luminance sampling across any monitor geometry.
const PROBE_MAX_WIDTH: u32 = 384;
const PROBE_MAX_HEIGHT: u32 = 216;

/// Compact box-downsampled monitor wallpaper retained by [`WallpaperProbe`].
struct CompactWallpaper {
    monitor: ScreenRect,
    width: u32,
    height: u32,
    /// Opaque `0xFF_RR_GG_BB` pixels (`1×1` for solid color, or `width * height`).
    pixels: Vec<u32>,
}

impl CompactWallpaper {
    fn from_decoded(monitor: ScreenRect, decoded: &DecodedWallpaper) -> Self {
        let src_w = decoded.width.max(1);
        let src_h = decoded.height.max(1);
        if (src_w == 1 && src_h == 1) || decoded.pixels_bgra.is_empty() {
            let px = decoded
                .pixels_bgra
                .first()
                .copied()
                .map_or(0xFF_202832, |c| 0xFF00_0000 | (c & 0x00FF_FFFF));
            return Self {
                monitor,
                width: 1,
                height: 1,
                pixels: vec![px],
            };
        }
        let (out_w, out_h) = fit_within(src_w, src_h, PROBE_MAX_WIDTH, PROBE_MAX_HEIGHT);
        let pixels = box_downsample(&decoded.pixels_bgra, src_w, src_h, out_w, out_h);
        Self {
            monitor,
            width: out_w,
            height: out_h,
            pixels,
        }
    }

    fn pixel_at(&self, screen_x: i32, screen_y: i32) -> Option<u32> {
        if self.pixels.is_empty() || self.width == 0 || self.height == 0 {
            return None;
        }
        if self.width == 1 && self.height == 1 {
            return Some(self.pixels[0]);
        }
        let mw = self.monitor.width.max(1) as i64;
        let mh = self.monitor.height.max(1) as i64;
        let rx = (i64::from(screen_x) - i64::from(self.monitor.x)).clamp(0, mw - 1);
        let ry = (i64::from(screen_y) - i64::from(self.monitor.y)).clamp(0, mh - 1);
        let gx = ((rx * i64::from(self.width)) / mw).clamp(0, i64::from(self.width - 1)) as usize;
        let gy = ((ry * i64::from(self.height)) / mh).clamp(0, i64::from(self.height - 1)) as usize;
        self.pixels.get(gy * self.width as usize + gx).copied()
    }
}

fn fit_within(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w <= max_w && src_h <= max_h {
        return (src_w.max(1), src_h.max(1));
    }
    let sx = f64::from(max_w) / f64::from(src_w.max(1));
    let sy = f64::from(max_h) / f64::from(src_h.max(1));
    let scale = sx.min(sy);
    let out_w = (f64::from(src_w) * scale).round().clamp(1.0, f64::from(max_w)) as u32;
    let out_h = (f64::from(src_h) * scale).round().clamp(1.0, f64::from(max_h)) as u32;
    (out_w, out_h)
}

fn box_downsample(src: &[u32], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u32> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let mut out = Vec::with_capacity(dw * dh);
    for dy in 0..dh {
        let y0 = (dy * sh) / dh;
        let y1 = (((dy + 1) * sh) / dh).max(y0 + 1).min(sh);
        for dx in 0..dw {
            let x0 = (dx * sw) / dw;
            let x1 = (((dx + 1) * sw) / dw).max(x0 + 1).min(sw);
            let (mut r_sum, mut g_sum, mut b_sum, mut count) = (0u64, 0u64, 0u64, 0u64);
            for y in y0..y1 {
                let row = y * sw;
                for x in x0..x1 {
                    if let Some(&px) = src.get(row + x) {
                        r_sum += u64::from((px >> 16) & 0xFF);
                        g_sum += u64::from((px >> 8) & 0xFF);
                        b_sum += u64::from(px & 0xFF);
                        count += 1;
                    }
                }
            }
            if let Some(c) = std::num::NonZeroU64::new(count) {
                let half = c.get() / 2;
                let r = ((r_sum + half) / c) as u32;
                let g = ((g_sum + half) / c) as u32;
                let b = ((b_sum + half) / c) as u32;
                out.push(0xFF00_0000 | (r << 16) | (g << 8) | b);
            } else {
                out.push(0xFF_202832);
            }
        }
    }
    out
}

/// Compact downsampled desktop wallpaper of the monitor a window is on, loaded off the UI thread,
/// so the sidebar material can follow how bright the wallpaper is behind it without pinning a
/// full-resolution monitor buffer in every app process.
#[derive(Clone, Default)]
pub struct WallpaperProbe(Arc<Mutex<Probe>>);

#[derive(Default)]
struct Probe {
    /// The monitor last asked for.
    monitor: Option<ScreenRect>,
    /// How many times one was: only the last answer counts.
    asked: u64,
    sample: Option<CompactWallpaper>,
}

impl WallpaperProbe {
    /// Loads the wallpaper behind `window`; `wake` tells when it is there.
    pub(crate) fn load(&self, window: ScreenRect, wake: AppWakeHandle) {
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
                probe.sample = None;
            }
            probe.monitor = Some(monitor.screen_rect);
            probe.asked += 1;
            probe.asked
        };
        let slot = self.0.clone();
        let _ = thread::Builder::new()
            .name("mako-app-wallpaper".into())
            .spawn(move || {
                let spec = query_monitor_wallpaper(monitor.screen_rect);
                let decoded = decode_monitor_wallpaper_bgra_uncached(&spec, true).unwrap_or_else(
                    |_| DecodedWallpaper {
                        width: 1,
                        height: 1,
                        pixels_bgra: vec![colorref_to_opaque_bgra(spec.fingerprint.bg_colorref)],
                    },
                );
                let compact = CompactWallpaper::from_decoded(monitor.screen_rect, &decoded);
                drop(decoded);
                if let Ok(mut probe) = slot.lock()
                    && probe.asked == asked
                {
                    probe.sample = Some(compact);
                    drop(probe);
                    on_ready();
                }
            });
    }

    /// Loads it again if `window` went to another monitor, or its monitor changed.
    pub(crate) fn follow(&self, window: ScreenRect, wake: AppWakeHandle) {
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
        let sample = probe.sample.as_ref()?;
        luminance_of(rect, |x, y| sample.pixel_at(x, y))
    }

    /// Downsamples the monitor wallpaper into a preview bitmap of `width` × `height`.
    ///
    /// Small previews (Settings `320×186`, soft Start Page `160×90`) are sampled directly from the
    /// compact in-memory grid without touching disk; larger crisp requests decode on demand and
    /// immediately release the full-resolution buffer.
    pub fn thumbnail(&self, width: u32, height: u32) -> Option<IconBitmap> {
        if width == 0 || height == 0 {
            return None;
        }
        let (monitor, sample_ready, small_result) = {
            let probe = self.0.lock().ok()?;
            let monitor = probe.monitor?;
            let sample = probe.sample.as_ref()?;
            if monitor.width <= 0 || monitor.height <= 0 {
                return None;
            }
            let can_use_compact = (sample.width == 1 && sample.height == 1)
                || (width <= sample.width && height <= sample.height)
                || (width <= PROBE_MAX_WIDTH && height <= PROBE_MAX_HEIGHT);
            let bitmap = can_use_compact.then(|| {
                let pixels = if sample.width == 1 && sample.height == 1 {
                    vec![sample.pixels[0]; (width * height) as usize]
                } else {
                    box_downsample(&sample.pixels, sample.width, sample.height, width, height)
                };
                IconBitmap::new(width, height, pixels)
            });
            (monitor, true, bitmap)
        };
        if let Some(bitmap) = small_result {
            return Some(bitmap);
        }
        if !sample_ready {
            return None;
        }
        // On-demand crisp decode for large Start Page backgrounds without retaining the full
        // monitor buffer in `WallpaperProbe`.
        let spec = query_monitor_wallpaper(monitor);
        let decoded = decode_monitor_wallpaper_bgra_uncached(&spec, true).ok()?;
        let pixels = if decoded.width <= 1 && decoded.height <= 1 {
            let px = decoded
                .pixels_bgra
                .first()
                .copied()
                .map_or(0xFF_202832, |c| 0xFF00_0000 | (c & 0x00FF_FFFF));
            vec![px; (width * height) as usize]
        } else {
            box_downsample(&decoded.pixels_bgra, decoded.width, decoded.height, width, height)
        };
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
    (count > 0).then_some(sum / count as f32)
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

    #[test]
    fn compact_wallpaper_caps_memory_and_preserves_luminance() {
        // Simulate a 4K monitor (3840x2160) on negative X coordinates: left half black, right white.
        let (w, h) = (1920u32, 1080u32);
        let mut pixels_bgra = vec![0xFF_000000u32; (w * h) as usize];
        for y in 0..h as usize {
            let row = y * w as usize;
            pixels_bgra[row + (w as usize / 2)..row + w as usize].fill(0xFF_FFFFFF);
        }
        let decoded = DecodedWallpaper {
            width: w,
            height: h,
            pixels_bgra,
        };
        let monitor = ScreenRect::new(-1920, 0, 1920, 1080);
        let compact = CompactWallpaper::from_decoded(monitor, &decoded);
        assert!(compact.width <= PROBE_MAX_WIDTH);
        assert!(compact.height <= PROBE_MAX_HEIGHT);
        assert!(compact.pixels.len() <= (PROBE_MAX_WIDTH * PROBE_MAX_HEIGHT) as usize);

        let probe = WallpaperProbe(Arc::new(Mutex::new(Probe {
            monitor: Some(monitor),
            asked: 1,
            sample: Some(compact),
        })));
        let left = probe.luminance(ScreenRect::new(-1800, 100, 400, 600)).unwrap();
        let right = probe.luminance(ScreenRect::new(-500, 100, 400, 600)).unwrap();
        let across = probe.luminance(monitor).unwrap();
        assert!(left < 0.01, "left half should stay black: {left}");
        assert!(right > 0.99, "right half should stay white: {right}");
        assert!((across - 0.5).abs() < 0.02, "full split monitor ~0.5: {across}");

        let thumb = probe.thumbnail(320, 186).expect("compact preview");
        assert_eq!((thumb.width, thumb.height), (320, 186));
        assert_eq!(thumb.bgra_premul.len(), 320 * 186);
    }

    #[test]
    fn compact_wallpaper_solid_stays_one_pixel() {
        let decoded = DecodedWallpaper {
            width: 1,
            height: 1,
            pixels_bgra: vec![0xFF_336699],
        };
        let compact = CompactWallpaper::from_decoded(ScreenRect::new(0, 0, 2560, 1440), &decoded);
        assert_eq!((compact.width, compact.height), (1, 1));
        assert_eq!(compact.pixels, vec![0xFF_336699]);
    }
}

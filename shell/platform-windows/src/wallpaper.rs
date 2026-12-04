use std::ffi::c_void;

use shell_core::{MonitorMetrics, ScreenRect};
use shell_ports::{BackdropProvider, PortError};
use windows::Win32::Foundation::{GENERIC_READ, RPC_E_CHANGED_MODE};
use windows::Win32::Graphics::Gdi::{COLOR_DESKTOP, GetSysColor};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGR, IWICBitmapClipper, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICDecodeMetadataCacheOnLoad, WICRect,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::PCWSTR;

use crate::tracker::to_wide_null;

struct ComApartmentGuard {
    should_uninit: bool,
}

impl ComApartmentGuard {
    fn init() -> Result<Self, PortError> {
        // SAFETY: Initializes COM apartment for WIC decoding on this thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // Already initialized with another threading model; WIC still works without uninit.
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(PortError::OsError {
                op: "CoInitializeEx",
                message: hr.message(),
            })
        }
    }
}

impl Drop for ComApartmentGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            // SAFETY: Matches the successful `CoInitializeEx` call on the same thread.
            unsafe {
                CoUninitialize();
            }
        }
    }
}

/// Level 1 desktop backdrop provider: decodes and scales the user's real Windows wallpaper
/// via WIC into a monitor-sized `0x00RRGGBB` cache for pixel-accurate `TidalGlass` refraction.
pub struct Win32WallpaperBackdrop {
    origin_x: i32,
    origin_y: i32,
    width: usize,
    height: usize,
    pixels_xrgb: Vec<u32>,
}

impl Default for Win32WallpaperBackdrop {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32WallpaperBackdrop {
    pub fn new() -> Self {
        Self {
            origin_x: 0,
            origin_y: 0,
            width: 0,
            height: 0,
            pixels_xrgb: Vec::new(),
        }
    }

    fn fill_fallback(&mut self, monitor: MonitorMetrics) {
        let w = monitor.screen_rect.width.max(1) as usize;
        let h = monitor.screen_rect.height.max(1) as usize;
        self.origin_x = monitor.screen_rect.x;
        self.origin_y = monitor.screen_rect.y;
        self.width = w;
        self.height = h;
        self.pixels_xrgb.resize(w * h, 0);

        // SAFETY: `GetSysColor` is a pure read-only Win32 query.
        let sys_bgr = unsafe { GetSysColor(COLOR_DESKTOP) };
        let base_r = (sys_bgr & 0xFF) as f32 / 255.0;
        let base_g = ((sys_bgr >> 8) & 0xFF) as f32 / 255.0;
        let base_b = ((sys_bgr >> 16) & 0xFF) as f32 / 255.0;
        let is_pitch_black = base_r + base_g + base_b < 0.04;
        let (r0, g0, b0) = if is_pitch_black {
            (0.11, 0.16, 0.28)
        } else {
            (base_r, base_g, base_b)
        };

        for y in 0..h {
            let vy = y as f32 / h as f32;
            let row = &mut self.pixels_xrgb[y * w..(y + 1) * w];
            for (x, px) in row.iter_mut().enumerate() {
                let vx = x as f32 / w as f32;
                let lift = 0.78 + 0.34 * (1.0 - vy) + 0.14 * (vx - 0.5).abs();
                let r = ((r0 * lift).clamp(0.0, 1.0) * 255.0) as u32;
                let g = ((g0 * lift).clamp(0.0, 1.0) * 255.0) as u32;
                let b = ((b0 * lift).clamp(0.0, 1.0) * 255.0) as u32;
                *px = (r << 16) | (g << 8) | b;
            }
        }
    }
}

impl BackdropProvider for Win32WallpaperBackdrop {
    fn refresh(&mut self, monitor: MonitorMetrics) -> Result<(), PortError> {
        let w = monitor.screen_rect.width.max(1) as u32;
        let h = monitor.screen_rect.height.max(1) as u32;

        let path = read_wallpaper_path();
        if let Some(ref p) = path
            && let Ok(decoded) = decode_wallpaper_wic(p, w, h)
        {
            self.origin_x = monitor.screen_rect.x;
            self.origin_y = monitor.screen_rect.y;
            self.width = w as usize;
            self.height = h as usize;
            self.pixels_xrgb = decoded;
            return Ok(());
        }

        // Solid color desktop or unreadable image: still succeed with a clean desktop fallback.
        self.fill_fallback(monitor);
        Ok(())
    }

    fn sample_rect(&self, rect: ScreenRect, dst_xrgb: &mut [u32]) {
        let rw = rect.width.max(0) as usize;
        let rh = rect.height.max(0) as usize;
        let needed = rw.saturating_mul(rh);
        if needed == 0 || dst_xrgb.len() < needed {
            return;
        }
        if self.width == 0 || self.height == 0 || self.pixels_xrgb.len() < self.width * self.height {
            dst_xrgb[..needed].fill(0x00_1E2A44);
            return;
        }

        let max_sx = (self.width - 1) as i32;
        let max_sy = (self.height - 1) as i32;

        for dy in 0..rh {
            let sy = (rect.y + dy as i32 - self.origin_y).clamp(0, max_sy) as usize;
            let src_row = &self.pixels_xrgb[sy * self.width..(sy + 1) * self.width];
            let dst_row = &mut dst_xrgb[dy * rw..(dy + 1) * rw];

            let start_sx = rect.x - self.origin_x;
            if start_sx >= 0 && (start_sx as usize) + rw <= self.width {
                let s0 = start_sx as usize;
                dst_row.copy_from_slice(&src_row[s0..s0 + rw]);
            } else {
                for (dx, dst_px) in dst_row.iter_mut().enumerate() {
                    let sx = (start_sx + dx as i32).clamp(0, max_sx) as usize;
                    *dst_px = src_row[sx];
                }
            }
        }
    }
}

fn read_wallpaper_path() -> Option<String> {
    let mut buf = [0u16; 520];
    // SAFETY: `buf` is valid for `buf.len()` UTF-16 code units.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if end == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn decode_wallpaper_wic(path: &str, target_w: u32, target_h: u32) -> Result<Vec<u32>, PortError> {
    let _com = ComApartmentGuard::init()?;

    // SAFETY: Standard in-process COM instantiation of the built-in Windows Imaging Component.
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.map_err(
            |e| PortError::OsError {
                op: "CoCreateInstance(WICImagingFactory)",
                message: e.to_string(),
            },
        )?;

    let wide_path = to_wide_null(path);
    // SAFETY: `wide_path` is NUL-terminated UTF-16.
    let decoder = unsafe {
        factory.CreateDecoderFromFilename(
            PCWSTR(wide_path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )
    }
    .map_err(|e| PortError::OsError {
        op: "WIC::CreateDecoderFromFilename",
        message: e.to_string(),
    })?;

    // SAFETY: Valid COM interface calls on `decoder` / `factory`.
    let frame = unsafe { decoder.GetFrame(0) }.map_err(|e| PortError::OsError {
        op: "WIC::GetFrame(0)",
        message: e.to_string(),
    })?;

    let mut src_w: u32 = 0;
    let mut src_h: u32 = 0;
    // SAFETY: Valid output pointers.
    unsafe { frame.GetSize(&mut src_w, &mut src_h) }.map_err(|e| PortError::OsError {
        op: "WIC::GetSize",
        message: e.to_string(),
    })?;
    if src_w == 0 || src_h == 0 {
        return Err(PortError::OsError {
            op: "WIC::GetSize",
            message: "empty wallpaper image".to_string(),
        });
    }

    // Center-crop to match Windows "Fill" wallpaper aspect ratio before scaling.
    let src_aspect = src_w as f64 / src_h as f64;
    let dst_aspect = target_w as f64 / target_h as f64;
    let (crop_x, crop_y, crop_w, crop_h) = if src_aspect > dst_aspect {
        let cw = ((src_h as f64 * dst_aspect).round() as u32).clamp(1, src_w);
        ((src_w - cw) / 2, 0, cw, src_h)
    } else {
        let ch = ((src_w as f64 / dst_aspect).round() as u32).clamp(1, src_h);
        (0, (src_h - ch) / 2, src_w, ch)
    };

    // SAFETY: WIC clipper -> scaler -> 32bppBGR format converter pipeline.
    let clipper: IWICBitmapClipper = unsafe { factory.CreateBitmapClipper() }.map_err(|e| {
        PortError::OsError {
            op: "WIC::CreateBitmapClipper",
            message: e.to_string(),
        }
    })?;
    let crop_rect = WICRect {
        X: crop_x as i32,
        Y: crop_y as i32,
        Width: crop_w as i32,
        Height: crop_h as i32,
    };
    // SAFETY: `crop_rect` is guaranteed within `src_w x src_h`.
    unsafe { clipper.Initialize(&frame, &crop_rect) }.map_err(|e| PortError::OsError {
        op: "WIC::Clipper::Initialize",
        message: e.to_string(),
    })?;

    // SAFETY: Creates WIC bitmap scaler.
    let scaler = unsafe { factory.CreateBitmapScaler() }.map_err(|e| PortError::OsError {
        op: "WIC::CreateBitmapScaler",
        message: e.to_string(),
    })?;
    // SAFETY: Scales cropped wallpaper cleanly to exact monitor pixels.
    unsafe {
        scaler.Initialize(
            &clipper,
            target_w,
            target_h,
            WICBitmapInterpolationModeFant,
        )
    }
    .map_err(|e| PortError::OsError {
        op: "WIC::Scaler::Initialize",
        message: e.to_string(),
    })?;

    // SAFETY: Converts scaled bitmap to 32-bit BGR (matches little-endian `0x00RRGGBB` u32).
    let converter = unsafe { factory.CreateFormatConverter() }.map_err(|e| PortError::OsError {
        op: "WIC::CreateFormatConverter",
        message: e.to_string(),
    })?;
    // SAFETY: Initializes converter with valid source and standard 32bppBGR pixel format.
    unsafe {
        converter.Initialize(
            &scaler,
            &GUID_WICPixelFormat32bppBGR,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|e| PortError::OsError {
        op: "WIC::Converter::Initialize",
        message: e.to_string(),
    })?;

    let stride = target_w * 4;
    let byte_len = (stride as usize) * (target_h as usize);
    let mut raw_bytes = vec![0u8; byte_len];
    // SAFETY: `raw_bytes` has exact length `stride * target_h`.
    unsafe { converter.CopyPixels(std::ptr::null(), stride, &mut raw_bytes) }.map_err(|e| {
        PortError::OsError {
            op: "WIC::CopyPixels",
            message: e.to_string(),
        }
    })?;

    let mut out = Vec::with_capacity((target_w as usize) * (target_h as usize));
    for chunk in raw_bytes.chunks_exact(4) {
        // 32bppBGR in memory: [B, G, R, X] -> `0x00RRGGBB`.
        let px = ((chunk[2] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[0] as u32);
        out.push(px);
    }
    Ok(out)
}

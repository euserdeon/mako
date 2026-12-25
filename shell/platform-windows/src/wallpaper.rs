use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

use shell_core::{MonitorMetrics, ScreenRect, WallpaperFit};
use shell_ports::{BackdropProvider, PortError};
use windows::Win32::Foundation::{
    ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, GENERIC_READ, RECT, RPC_E_CHANGED_MODE,
};
use windows::Win32::Graphics::Gdi::{COLOR_DESKTOP, GetSysColor};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapClipper,
    IWICBitmapFlipRotator, IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom,
    WICBitmapTransformFlipHorizontal, WICBitmapTransformFlipVertical, WICBitmapTransformOptions,
    WICBitmapTransformRotate0, WICBitmapTransformRotate90, WICBitmapTransformRotate180,
    WICBitmapTransformRotate270, WICDecodeMetadataCacheOnLoad, WICRect,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Shell::{
    DESKTOP_WALLPAPER_POSITION, DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DWPOS_SPAN, DWPOS_STRETCH,
    DWPOS_TILE, DesktopWallpaper, IDesktopWallpaper,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SPI_GETDESKWALLPAPER, SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};
use windows::core::{Interface, PCWSTR, PWSTR, w};

use crate::tracker::to_wide_null;

pub(crate) struct ComApartmentGuard {
    should_uninit: bool,
}

impl ComApartmentGuard {
    pub(crate) fn init() -> Result<Self, PortError> {
        // SAFETY: Initializes COM apartment for WIC / IDesktopWallpaper on this thread.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // Already initialized with another threading model; COM/WIC still works without uninit.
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

struct CoTaskMemPwstr(PWSTR);

impl CoTaskMemPwstr {
    fn as_pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.0.cast_const())
    }

    fn to_string_lossy(&self) -> String {
        if self.0.is_null() {
            return String::new();
        }
        // SAFETY: `PWSTR` returned by `IDesktopWallpaper` is NUL-terminated UTF-16.
        unsafe { self.0.to_string() }.unwrap_or_default()
    }
}

impl Drop for CoTaskMemPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Frees COM task-allocated string returned by `IDesktopWallpaper`.
            unsafe { CoTaskMemFree(Some(self.0.0.cast())) };
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WallpaperPosition {
    Center,
    Tile,
    Stretch,
    Fit,
    Fill,
    Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WallpaperFingerprint {
    pub(crate) bounds: ScreenRect,
    /// Empty string explicitly represents Solid Color mode (never fall back to `TranscodedWallpaper`).
    pub(crate) path: String,
    pub(crate) file_meta: Option<(u64, u64)>,
    pub(crate) position: WallpaperPosition,
    pub(crate) bg_colorref: u32,
    pub(crate) virtual_screen: ScreenRect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WallpaperSpec {
    pub(crate) fingerprint: WallpaperFingerprint,
}

#[derive(Clone)]
pub(crate) struct DecodedWallpaper {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Opaque `DXGI_FORMAT_B8G8R8A8_UNORM` pixels (`0xFF_RR_GG_BB`), either `1x1` or `width * height`.
    pub(crate) pixels_bgra: Vec<u32>,
}

#[derive(Debug)]
pub(crate) enum WallpaperDecodeError {
    TransientIo(String),
    Permanent(String),
}

/// Converts a Win32 `COLORREF` (`0x00BBGGRR`) to opaque `BGRA` (`0xFFRRGGBB`, little-endian `[B,G,R,255]`).
pub(crate) fn colorref_to_opaque_bgra(cref: u32) -> u32 {
    let r = cref & 0xFF;
    let g = (cref >> 8) & 0xFF;
    let b = (cref >> 16) & 0xFF;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// Composites a premultiplied `[B, G, R, A]` pixel over an opaque `0xFFRRGGBB` background.
pub(crate) fn blend_pbgra_over_opaque(pbgra: [u8; 4], bg_bgra: u32) -> u32 {
    let a = pbgra[3] as u32;
    if a == 255 {
        return 0xFF00_0000
            | ((pbgra[2] as u32) << 16)
            | ((pbgra[1] as u32) << 8)
            | (pbgra[0] as u32);
    }
    if a == 0 {
        return bg_bgra;
    }
    let inv = 255 - a;
    let bg_b = bg_bgra & 0xFF;
    let bg_g = (bg_bgra >> 8) & 0xFF;
    let bg_r = (bg_bgra >> 16) & 0xFF;
    let b = (pbgra[0] as u32 + ((bg_b * inv + 127) / 255)).min(255);
    let g = (pbgra[1] as u32 + ((bg_g * inv + 127) / 255)).min(255);
    let r = (pbgra[2] as u32 + ((bg_r * inv + 127) / 255)).min(255);
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// Returns the current Win32 desktop background color as an opaque `BGRA` texel (`0xFFRRGGBB`).
pub(crate) fn current_desktop_bg_bgra() -> u32 {
    // SAFETY: `GetSysColor` is a pure read-only Win32 query.
    colorref_to_opaque_bgra(unsafe { GetSysColor(COLOR_DESKTOP) })
}

fn virtual_screen_rect(fallback: ScreenRect) -> ScreenRect {
    // SAFETY: Standard read-only system metrics query.
    let (x, y, w, h) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if w > 0 && h > 0 {
        ScreenRect::new(x, y, w, h)
    } else {
        fallback
    }
}

fn map_dwpos(pos: DESKTOP_WALLPAPER_POSITION) -> WallpaperPosition {
    if pos == DWPOS_CENTER {
        WallpaperPosition::Center
    } else if pos == DWPOS_TILE {
        WallpaperPosition::Tile
    } else if pos == DWPOS_STRETCH {
        WallpaperPosition::Stretch
    } else if pos == DWPOS_FIT {
        WallpaperPosition::Fit
    } else if pos == DWPOS_SPAN {
        WallpaperPosition::Span
    } else {
        WallpaperPosition::Fill
    }
}

fn read_registry_position() -> WallpaperPosition {
    let subkey = w!(r"Control Panel\Desktop");
    let read_str = |name| -> Option<String> {
        let mut buf = [0u16; 32];
        let mut bytes = std::mem::size_of_val(&buf) as u32;
        // SAFETY: Read-only registry lookup in HKCU\Control Panel\Desktop.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey,
                name,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        }
        .ok()
        .ok()?;
        let words = (bytes as usize / 2).min(buf.len());
        let end = buf[..words].iter().position(|&c| c == 0).unwrap_or(words);
        Some(String::from_utf16_lossy(&buf[..end]))
    };

    if read_str(w!("TileWallpaper")).as_deref() == Some("1") {
        return WallpaperPosition::Tile;
    }
    match read_str(w!("WallpaperStyle")).as_deref() {
        Some("0") => WallpaperPosition::Center,
        Some("2") => WallpaperPosition::Stretch,
        Some("6") => WallpaperPosition::Fit,
        Some("22") => WallpaperPosition::Span,
        _ => WallpaperPosition::Fill,
    }
}

fn transcoded_wallpaper_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(base)
            .join("Microsoft")
            .join("Windows")
            .join("Themes")
            .join("TranscodedWallpaper"),
    )
}

fn file_meta_for(path: &str) -> Option<(u64, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as u64);
    Some((mtime_ns, meta.len()))
}

fn rect_is_valid(r: RECT) -> bool {
    r.right > r.left && r.bottom > r.top
}

fn query_via_idesktop_wallpaper(bounds: ScreenRect) -> Option<(String, WallpaperPosition, u32)> {
    let _com = ComApartmentGuard::init().ok()?;
    // SAFETY: `DesktopWallpaper` is a built-in out-of-proc COM server hosted by Explorer.
    let dw: IDesktopWallpaper =
        unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }.ok()?;

    // SAFETY: Standard read-only queries on valid `IDesktopWallpaper` interface.
    let bg_colorref = unsafe { dw.GetBackgroundColor() }
        .ok()
        .map(|c| c.0)
        .unwrap_or_else(|| unsafe { GetSysColor(COLOR_DESKTOP) });
    let position = unsafe { dw.GetPosition() }
        .ok()
        .map_or(WallpaperPosition::Fill, map_dwpos);

    let count = unsafe { dw.GetMonitorDevicePathCount() }.unwrap_or(0);
    let cx = bounds.x + bounds.width / 2;
    let cy = bounds.y + bounds.height / 2;
    let mut exact_id: Option<CoTaskMemPwstr> = None;
    let mut center_id: Option<CoTaskMemPwstr> = None;

    for idx in 0..count {
        let Ok(raw_id) = (unsafe { dw.GetMonitorDevicePathAt(idx) }) else {
            continue;
        };
        let id = CoTaskMemPwstr(raw_id);
        let Ok(rc) = (unsafe { dw.GetMonitorRECT(id.as_pcwstr()) }) else {
            continue;
        };
        if !rect_is_valid(rc) {
            // `GetMonitorRECT` returns S_FALSE (Ok) with an empty RECT for disconnected monitors.
            continue;
        }
        let mon_rect = ScreenRect::new(rc.left, rc.top, rc.right - rc.left, rc.bottom - rc.top);
        if mon_rect == bounds {
            exact_id = Some(id);
            break;
        }
        if center_id.is_none() && mon_rect.contains(cx, cy) {
            center_id = Some(id);
        }
    }

    let chosen = exact_id.or(center_id);
    let path = if let Some(id) = chosen {
        unsafe { dw.GetWallpaper(id.as_pcwstr()) }
            .ok()
            .map(|raw| CoTaskMemPwstr(raw).to_string_lossy())
            .unwrap_or_default()
    } else {
        unsafe { dw.GetWallpaper(PCWSTR::null()) }
            .ok()
            .map(|raw| CoTaskMemPwstr(raw).to_string_lossy())
            .unwrap_or_default()
    };

    Some((path, position, bg_colorref))
}

/// Queries the active wallpaper specification for the given monitor `bounds`.
///
/// Explicitly distinguishes Solid Color (`path == ""`) from missing/deleted image files
/// (`path != ""` -> may fall back to `TranscodedWallpaper`).
pub(crate) fn query_monitor_wallpaper(bounds: ScreenRect) -> WallpaperSpec {
    let virtual_screen = virtual_screen_rect(bounds);
    let (path, position, bg_colorref) =
        query_via_idesktop_wallpaper(bounds).unwrap_or_else(|| {
            let p = read_wallpaper_path().unwrap_or_default();
            let pos = read_registry_position();
            // SAFETY: Read-only Win32 color query.
            let bg = unsafe { GetSysColor(COLOR_DESKTOP) };
            (p, pos, bg)
        });

    let file_meta = if path.is_empty() {
        None
    } else {
        file_meta_for(&path).or_else(|| {
            transcoded_wallpaper_path()
                .and_then(|p| p.to_str().and_then(file_meta_for))
        })
    };

    WallpaperSpec {
        fingerprint: WallpaperFingerprint {
            bounds,
            path,
            file_meta,
            position,
            bg_colorref,
            virtual_screen,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SrcCrop {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

/// Upper bound on intermediate scaled dimensions for [`LayoutPlan::ScaleThenClip`]. Extreme
/// panoramas that would exceed this fall back to source-space pre-clipping so WIC never builds
/// an oversized scaler table.
const MAX_SCALED_WALLPAPER_DIM: u32 = 16_384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutPlan {
    /// Uniformly scale the full source to `(scaled_w, scaled_h)` in display pixels, then clip
    /// `clip` (exact display-pixel alignment for Fill and Span without source-pixel rounding).
    ScaleThenClip {
        scaled_w: u32,
        scaled_h: u32,
        clip: SrcCrop,
    },
    /// Clip `crop` from source (optional if full image), scale to `(dst_w, dst_h)`, blit at `(dst_x, dst_y)`.
    ScaleBlit {
        crop: SrcCrop,
        dst_x: u32,
        dst_y: u32,
        dst_w: u32,
        dst_h: u32,
    },
    /// Clip visible subset `crop` at 1:1 scale and blit at `(dst_x, dst_y)`.
    CenterBlit {
        crop: SrcCrop,
        dst_x: u32,
        dst_y: u32,
    },
    /// Tile-repeat across monitor aligned to the virtual-screen origin `(offset_x, offset_y)`
    /// modulo `(src_w, src_h)` (preserving the full tile period even when larger than one monitor).
    Tile {
        src_w: u32,
        src_h: u32,
        offset_x: u32,
        offset_y: u32,
    },
}

/// Maps an EXIF Orientation tag (`1..=8`) to the corresponding WIC flip/rotator transform.
///
/// WIC's `IWICBitmapFlipRotator` performs any flip **before** rotation; orientations `5` and `7`
/// pair `FlipHorizontal` with `Rotate270` and `Rotate90` respectively to match transpose and
/// transverse.
fn exif_orientation_to_wic_transform(orientation: u16) -> WICBitmapTransformOptions {
    match orientation {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(
            WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(
            WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        8 => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    }
}

/// Reads the EXIF Orientation tag (`1..=8`) from a decoded WIC frame, returning `1` (normal) if
/// absent or unsupported by the codec.
pub(crate) fn read_exif_orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    // SAFETY: Read-only metadata query on a valid WIC frame; codecs without metadata simply return Err.
    let Ok(reader) = (unsafe { frame.GetMetadataQueryReader() }) else {
        return 1;
    };
    for query in [
        w!("/app1/ifd/{ushort=274}"),
        w!("/ifd/{ushort=274}"),
        w!("/xmp/tiff:Orientation"),
    ] {
        let mut val = PROPVARIANT::default();
        // SAFETY: `query` is a valid NUL-terminated UTF-16 WIC metadata path; `PROPVARIANT` frees on Drop.
        if unsafe { reader.GetMetadataByName(query, &mut val) }.is_ok() {
            if let Ok(n) = u16::try_from(&val)
                && (1..=8).contains(&n)
            {
                return n;
            }
            if let Ok(n) = u32::try_from(&val)
                && (1..=8).contains(&n)
            {
                return n as u16;
            }
            let text = val.to_string();
            if let Ok(n) = text.trim().parse::<u16>()
                && (1..=8).contains(&n)
            {
                return n;
            }
        }
    }
    1
}

/// Wraps `source` in an `IWICBitmapFlipRotator` when `orientation` requires rotation or mirroring.
pub(crate) fn apply_exif_orientation(
    factory: &IWICImagingFactory,
    source: IWICBitmapSource,
    orientation: u16,
) -> Result<IWICBitmapSource, WallpaperDecodeError> {
    let transform = exif_orientation_to_wic_transform(orientation);
    if transform == WICBitmapTransformRotate0 {
        return Ok(source);
    }
    // SAFETY: Standard in-process WIC flip/rotator wrapping a valid bitmap source.
    let rotator: IWICBitmapFlipRotator = unsafe { factory.CreateBitmapFlipRotator() }
        .map_err(|e| WallpaperDecodeError::Permanent(format!("CreateBitmapFlipRotator: {e}")))?;
    unsafe { rotator.Initialize(&source, transform) }
        .map_err(|e| WallpaperDecodeError::Permanent(format!("FlipRotator::Initialize: {e}")))?;
    rotator
        .cast::<IWICBitmapSource>()
        .map_err(|e| WallpaperDecodeError::Permanent(format!("cast flip rotator: {e}")))
}

/// Computes the 1 or 2 source segments `(src_start, dst_start, len)` needed along one axis to
/// assemble a minimal `(buf_len <= target_len)` tile strip, plus the wrap offset to apply when
/// repeating that strip across `target_len`.
fn tile_axis_segments(src_len: u32, target_len: u32, offset: u32) -> (u32, [(u32, u32, u32); 2], usize, u32) {
    let src_len = src_len.max(1);
    let target_len = target_len.max(1);
    let offset = offset % src_len;
    if src_len <= target_len {
        (src_len, [(0, 0, src_len), (0, 0, 0)], 1, offset)
    } else {
        let first = (src_len - offset).min(target_len);
        if first == target_len {
            (target_len, [(offset, 0, target_len), (0, 0, 0)], 1, 0)
        } else {
            let rem = target_len - first;
            (target_len, [(offset, 0, first), (0, first, rem)], 2, 0)
        }
    }
}

/// Computes the uniformly scaled dimensions `(scaled_w, scaled_h)` and display-space crop origin
/// `(crop_x, crop_y)` Explorer uses for "Fill" over `(dst_w, dst_h)`:
/// - Wider than display: centered horizontally (`(scaled_w - dst_w) / 2`).
/// - Taller than display: one third cut from the top and two thirds from the bottom
///   (`(scaled_h - dst_h) / 3`), matching Windows Explorer's Fill framing in display pixels.
fn fill_scaled_layout(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> (u32, u32, u32, u32) {
    let sw = src_w.max(1) as u64;
    let sh = src_h.max(1) as u64;
    let dw = dst_w.max(1) as u64;
    let dh = dst_h.max(1) as u64;
    if sw * dh > dw * sh {
        let scaled_w = ((sw as f64 * dh as f64 / sh as f64).round() as u32).max(dst_w);
        let crop_x = (scaled_w - dst_w) / 2;
        (scaled_w, dst_h, crop_x, 0)
    } else {
        let scaled_h = ((sh as f64 * dw as f64 / sw as f64).round() as u32).max(dst_h);
        let crop_y = (scaled_h - dst_h) / 3;
        (dst_w, scaled_h, 0, crop_y)
    }
}

/// Source-space fallback crop for "Fill" when the uniformly scaled intermediate dimensions would
/// exceed [`MAX_SCALED_WALLPAPER_DIM`].
fn fill_crop_for_aspect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> SrcCrop {
    let src_aspect = src_w as f64 / src_h.max(1) as f64;
    let dst_aspect = dst_w as f64 / dst_h.max(1) as f64;
    if src_aspect > dst_aspect {
        let cw = ((src_h as f64 * dst_aspect).round() as u32).clamp(1, src_w);
        SrcCrop {
            x: (src_w - cw) / 2,
            y: 0,
            w: cw,
            h: src_h,
        }
    } else {
        let ch = ((src_w as f64 / dst_aspect).round() as u32).clamp(1, src_h);
        let scale = src_w as f64 / dst_w.max(1) as f64;
        let too_tall = ((src_h as f64 / scale).round() as u32).saturating_sub(dst_h);
        let top = (f64::from(too_tall / 3) * scale).round() as u32;
        SrcCrop {
            x: 0,
            y: top.min(src_h - ch),
            w: src_w,
            h: ch,
        }
    }
}

fn compute_layout_plan(
    src_w: u32,
    src_h: u32,
    bounds: ScreenRect,
    virtual_screen: ScreenRect,
    position: WallpaperPosition,
) -> LayoutPlan {
    let target_w = bounds.width.max(1) as u32;
    let target_h = bounds.height.max(1) as u32;
    let full = SrcCrop {
        x: 0,
        y: 0,
        w: src_w,
        h: src_h,
    };

    match position {
        WallpaperPosition::Fill => {
            let (scaled_w, scaled_h, crop_x, crop_y) =
                fill_scaled_layout(src_w, src_h, target_w, target_h);
            if scaled_w <= MAX_SCALED_WALLPAPER_DIM && scaled_h <= MAX_SCALED_WALLPAPER_DIM {
                LayoutPlan::ScaleThenClip {
                    scaled_w,
                    scaled_h,
                    clip: SrcCrop {
                        x: crop_x,
                        y: crop_y,
                        w: target_w,
                        h: target_h,
                    },
                }
            } else {
                LayoutPlan::ScaleBlit {
                    crop: fill_crop_for_aspect(src_w, src_h, target_w, target_h),
                    dst_x: 0,
                    dst_y: 0,
                    dst_w: target_w,
                    dst_h: target_h,
                }
            }
        }
        WallpaperPosition::Stretch => LayoutPlan::ScaleBlit {
            crop: full,
            dst_x: 0,
            dst_y: 0,
            dst_w: target_w,
            dst_h: target_h,
        },
        WallpaperPosition::Fit => {
            let scale = (target_w as f64 / src_w as f64).min(target_h as f64 / src_h as f64);
            let dst_w = ((src_w as f64 * scale).round() as u32).clamp(1, target_w);
            let dst_h = ((src_h as f64 * scale).round() as u32).clamp(1, target_h);
            LayoutPlan::ScaleBlit {
                crop: full,
                dst_x: (target_w - dst_w) / 2,
                dst_y: (target_h - dst_h) / 2,
                dst_w,
                dst_h,
            }
        }
        WallpaperPosition::Center => {
            let (src_x, dst_x, vis_w) = if src_w >= target_w {
                ((src_w - target_w) / 2, 0, target_w)
            } else {
                (0, (target_w - src_w) / 2, src_w)
            };
            let (src_y, dst_y, vis_h) = if src_h >= target_h {
                ((src_h - target_h) / 2, 0, target_h)
            } else {
                (0, (target_h - src_h) / 2, src_h)
            };
            LayoutPlan::CenterBlit {
                crop: SrcCrop {
                    x: src_x,
                    y: src_y,
                    w: vis_w,
                    h: vis_h,
                },
                dst_x,
                dst_y,
            }
        }
        WallpaperPosition::Tile => {
            let sw = src_w.max(1) as i64;
            let sh = src_h.max(1) as i64;
            let offset_x = (bounds.x as i64 - virtual_screen.x as i64).rem_euclid(sw) as u32;
            let offset_y = (bounds.y as i64 - virtual_screen.y as i64).rem_euclid(sh) as u32;
            LayoutPlan::Tile {
                src_w,
                src_h,
                offset_x,
                offset_y,
            }
        }
        WallpaperPosition::Span => {
            let vw = virtual_screen.width.max(1) as u32;
            let vh = virtual_screen.height.max(1) as u32;
            let (scaled_w, scaled_h, vcrop_x, vcrop_y) = fill_scaled_layout(src_w, src_h, vw, vh);
            if scaled_w <= MAX_SCALED_WALLPAPER_DIM && scaled_h <= MAX_SCALED_WALLPAPER_DIM {
                let off_x = (bounds.x - virtual_screen.x).max(0) as u32;
                let off_y = (bounds.y - virtual_screen.y).max(0) as u32;
                let clip_x = vcrop_x.saturating_add(off_x).min(scaled_w.saturating_sub(1));
                let clip_y = vcrop_y.saturating_add(off_y).min(scaled_h.saturating_sub(1));
                let clip_w = target_w.min(scaled_w - clip_x).max(1);
                let clip_h = target_h.min(scaled_h - clip_y).max(1);
                LayoutPlan::ScaleThenClip {
                    scaled_w,
                    scaled_h,
                    clip: SrcCrop {
                        x: clip_x,
                        y: clip_y,
                        w: clip_w,
                        h: clip_h,
                    },
                }
            } else {
                let vcrop = fill_crop_for_aspect(src_w, src_h, vw, vh);
                let rel_x0 = ((bounds.x - virtual_screen.x) as f64 / vw as f64).clamp(0.0, 1.0);
                let rel_y0 = ((bounds.y - virtual_screen.y) as f64 / vh as f64).clamp(0.0, 1.0);
                let rel_x1 =
                    (((bounds.right() - virtual_screen.x) as f64) / vw as f64).clamp(rel_x0, 1.0);
                let rel_y1 =
                    (((bounds.bottom() - virtual_screen.y) as f64) / vh as f64).clamp(rel_y0, 1.0);
                let x0 = (vcrop.x + (rel_x0 * vcrop.w as f64).floor() as u32).min(src_w - 1);
                let y0 = (vcrop.y + (rel_y0 * vcrop.h as f64).floor() as u32).min(src_h - 1);
                let x1 = (vcrop.x + (rel_x1 * vcrop.w as f64).ceil() as u32).clamp(x0 + 1, src_w);
                let y1 = (vcrop.y + (rel_y1 * vcrop.h as f64).ceil() as u32).clamp(y0 + 1, src_h);
                LayoutPlan::ScaleBlit {
                    crop: SrcCrop {
                        x: x0,
                        y: y0,
                        w: x1 - x0,
                        h: y1 - y0,
                    },
                    dst_x: 0,
                    dst_y: 0,
                    dst_w: target_w,
                    dst_h: target_h,
                }
            }
        }
    }
}

fn is_transient_win32_io(err: &windows::core::Error) -> bool {
    let code = err.code().0 as u32;
    let sharing = ERROR_SHARING_VIOLATION.to_hresult().0 as u32;
    let lock = ERROR_LOCK_VIOLATION.to_hresult().0 as u32;
    // WINCODEC_ERR_STREAMREAD (0x88982F72) / E_PENDING (0x8000000A) can fire while Windows writes a file.
    code == sharing || code == lock || code == 0x8898_2F72 || code == 0x8000_000A
}

fn decode_image_file_bgra(
    path: &str,
    spec: &WallpaperSpec,
    bg_bgra: u32,
) -> Result<DecodedWallpaper, WallpaperDecodeError> {
    if !std::path::Path::new(path).exists() {
        return Err(WallpaperDecodeError::Permanent(format!(
            "wallpaper path does not exist: {path}"
        )));
    }
    let _com = ComApartmentGuard::init()
        .map_err(|e| WallpaperDecodeError::Permanent(format!("COM init: {e}")))?;

    // SAFETY: Standard in-process COM instantiation of the built-in Windows Imaging Component.
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| WallpaperDecodeError::Permanent(format!("WICImagingFactory: {e}")))?;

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
    .map_err(|e| {
        if is_transient_win32_io(&e) {
            WallpaperDecodeError::TransientIo(format!("CreateDecoderFromFilename: {e}"))
        } else {
            WallpaperDecodeError::Permanent(format!("CreateDecoderFromFilename: {e}"))
        }
    })?;

    // SAFETY: Valid COM interface calls on `decoder` / `factory`.
    let frame = unsafe { decoder.GetFrame(0) }.map_err(|e| {
        if is_transient_win32_io(&e) {
            WallpaperDecodeError::TransientIo(format!("GetFrame: {e}"))
        } else {
            WallpaperDecodeError::Permanent(format!("GetFrame: {e}"))
        }
    })?;

    let orientation = read_exif_orientation(&frame);
    let raw_source: IWICBitmapSource = frame
        .cast::<IWICBitmapSource>()
        .map_err(|e| WallpaperDecodeError::Permanent(format!("cast frame: {e}")))?;
    let source = apply_exif_orientation(&factory, raw_source, orientation)?;
    render_source_with_plan(&factory, &source, spec, bg_bgra)
}

fn render_source_with_plan(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    spec: &WallpaperSpec,
    bg_bgra: u32,
) -> Result<DecodedWallpaper, WallpaperDecodeError> {
    let mut src_w: u32 = 0;
    let mut src_h: u32 = 0;
    // SAFETY: Valid output pointers.
    unsafe { source.GetSize(&mut src_w, &mut src_h) }
        .map_err(|e| WallpaperDecodeError::Permanent(format!("GetSize: {e}")))?;
    if src_w == 0 || src_h == 0 {
        return Err(WallpaperDecodeError::Permanent(
            "empty wallpaper image".to_string(),
        ));
    }

    let fp = &spec.fingerprint;
    let target_w = fp.bounds.width.max(1) as u32;
    let target_h = fp.bounds.height.max(1) as u32;
    let plan = compute_layout_plan(src_w, src_h, fp.bounds, fp.virtual_screen, fp.position);

    let clip_any = |src: &IWICBitmapSource,
                    full_w: u32,
                    full_h: u32,
                    crop: SrcCrop|
     -> Result<IWICBitmapSource, WallpaperDecodeError> {
        if crop.x == 0 && crop.y == 0 && crop.w == full_w && crop.h == full_h {
            return Ok(src.clone());
        }
        // SAFETY: `crop` is clamped inside `full_w x full_h`.
        let clipper: IWICBitmapClipper = unsafe { factory.CreateBitmapClipper() }
            .map_err(|e| WallpaperDecodeError::Permanent(format!("CreateBitmapClipper: {e}")))?;
        let rect = WICRect {
            X: crop.x as i32,
            Y: crop.y as i32,
            Width: crop.w as i32,
            Height: crop.h as i32,
        };
        unsafe { clipper.Initialize(src, &rect) }
            .map_err(|e| WallpaperDecodeError::Permanent(format!("Clipper::Initialize: {e}")))?;
        clipper
            .cast::<IWICBitmapSource>()
            .map_err(|e| WallpaperDecodeError::Permanent(format!("cast clipper: {e}")))
    };

    let to_pbgra = |src: &IWICBitmapSource| -> Result<IWICBitmapSource, WallpaperDecodeError> {
        // Convert to premultiplied 32bpp PBGRA BEFORE scaling so transparent PNGs never get dark fringes.
        // SAFETY: Standard WIC format conversion.
        let converter = unsafe { factory.CreateFormatConverter() }
            .map_err(|e| WallpaperDecodeError::Permanent(format!("CreateFormatConverter: {e}")))?;
        unsafe {
            converter.Initialize(
                src,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
        }
        .map_err(|e| WallpaperDecodeError::Permanent(format!("Converter::Initialize: {e}")))?;
        converter
            .cast::<IWICBitmapSource>()
            .map_err(|e| WallpaperDecodeError::Permanent(format!("cast converter: {e}")))
    };

    let scale_pbgra =
        |src: IWICBitmapSource, cur_w: u32, cur_h: u32, dst_w: u32, dst_h: u32| -> Result<IWICBitmapSource, WallpaperDecodeError> {
            if cur_w == dst_w && cur_h == dst_h {
                return Ok(src);
            }
            // SAFETY: Scales premultiplied PBGRA image cleanly with Fant filter.
            let scaler = unsafe { factory.CreateBitmapScaler() }.map_err(|e| {
                WallpaperDecodeError::Permanent(format!("CreateBitmapScaler: {e}"))
            })?;
            unsafe { scaler.Initialize(&src, dst_w, dst_h, WICBitmapInterpolationModeFant) }
                .map_err(|e| WallpaperDecodeError::Permanent(format!("Scaler::Initialize: {e}")))?;
            scaler
                .cast::<IWICBitmapSource>()
                .map_err(|e| WallpaperDecodeError::Permanent(format!("cast scaler: {e}")))
        };

    let copy_pbgra =
        |src: &IWICBitmapSource, w: u32, h: u32| -> Result<Vec<u8>, WallpaperDecodeError> {
            let stride = w.checked_mul(4).ok_or_else(|| {
                WallpaperDecodeError::Permanent("wallpaper stride overflow".to_string())
            })?;
            let byte_len = (stride as usize).checked_mul(h as usize).ok_or_else(|| {
                WallpaperDecodeError::Permanent("wallpaper buffer overflow".to_string())
            })?;
            let mut raw = vec![0u8; byte_len];
            // SAFETY: `raw` has exact length `stride * h`.
            unsafe { src.CopyPixels(std::ptr::null(), stride, &mut raw) }.map_err(|e| {
                if is_transient_win32_io(&e) {
                    WallpaperDecodeError::TransientIo(format!("CopyPixels: {e}"))
                } else {
                    WallpaperDecodeError::Permanent(format!("CopyPixels: {e}"))
                }
            })?;
            Ok(raw)
        };

    match plan {
        LayoutPlan::ScaleThenClip {
            scaled_w,
            scaled_h,
            clip,
        } => {
            let pbgra_src = to_pbgra(source)?;
            let scaled = scale_pbgra(pbgra_src, src_w, src_h, scaled_w, scaled_h)?;
            let clipped = clip_any(&scaled, scaled_w, scaled_h, clip)?;
            let raw = copy_pbgra(&clipped, clip.w, clip.h)?;
            if clip.w == target_w && clip.h == target_h {
                let mut pixels_bgra = Vec::with_capacity((target_w as usize) * (target_h as usize));
                for c in raw.as_chunks::<4>().0 {
                    pixels_bgra.push(blend_pbgra_over_opaque([c[0], c[1], c[2], c[3]], bg_bgra));
                }
                Ok(DecodedWallpaper {
                    width: target_w,
                    height: target_h,
                    pixels_bgra,
                })
            } else {
                let mut pixels_bgra = vec![bg_bgra; (target_w as usize) * (target_h as usize)];
                let copy_w = clip.w.min(target_w) as usize;
                let copy_h = clip.h.min(target_h) as usize;
                for y in 0..copy_h {
                    let src_row = &raw[y * clip.w as usize * 4..y * clip.w as usize * 4 + copy_w * 4];
                    let dst_row = &mut pixels_bgra[y * target_w as usize..y * target_w as usize + copy_w];
                    for (dst_px, c) in dst_row.iter_mut().zip(src_row.as_chunks::<4>().0) {
                        *dst_px = blend_pbgra_over_opaque([c[0], c[1], c[2], c[3]], bg_bgra);
                    }
                }
                Ok(DecodedWallpaper {
                    width: target_w,
                    height: target_h,
                    pixels_bgra,
                })
            }
        }
        LayoutPlan::ScaleBlit {
            crop,
            dst_x,
            dst_y,
            dst_w,
            dst_h,
        } => {
            let clipped = clip_any(source, src_w, src_h, crop)?;
            let pbgra_src = to_pbgra(&clipped)?;
            let final_src = scale_pbgra(pbgra_src, crop.w, crop.h, dst_w, dst_h)?;
            let raw = copy_pbgra(&final_src, dst_w, dst_h)?;
            if dst_x == 0 && dst_y == 0 && dst_w == target_w && dst_h == target_h {
                let mut pixels_bgra = Vec::with_capacity((target_w as usize) * (target_h as usize));
                for c in raw.as_chunks::<4>().0 {
                    pixels_bgra.push(blend_pbgra_over_opaque([c[0], c[1], c[2], c[3]], bg_bgra));
                }
                Ok(DecodedWallpaper {
                    width: target_w,
                    height: target_h,
                    pixels_bgra,
                })
            } else {
                let mut pixels_bgra = vec![bg_bgra; (target_w as usize) * (target_h as usize)];
                for y in 0..dst_h as usize {
                    let src_row = &raw[y * dst_w as usize * 4..(y + 1) * dst_w as usize * 4];
                    let dst_row = &mut pixels_bgra[(dst_y as usize + y) * target_w as usize
                        + dst_x as usize
                        ..(dst_y as usize + y) * target_w as usize
                            + dst_x as usize
                            + dst_w as usize];
                    for (dst_px, c) in dst_row.iter_mut().zip(src_row.as_chunks::<4>().0) {
                        *dst_px = blend_pbgra_over_opaque([c[0], c[1], c[2], c[3]], bg_bgra);
                    }
                }
                Ok(DecodedWallpaper {
                    width: target_w,
                    height: target_h,
                    pixels_bgra,
                })
            }
        }
        LayoutPlan::CenterBlit { crop, dst_x, dst_y } => {
            let clipped = clip_any(source, src_w, src_h, crop)?;
            let pbgra_src = to_pbgra(&clipped)?;
            let raw = copy_pbgra(&pbgra_src, crop.w, crop.h)?;
            let mut pixels_bgra = vec![bg_bgra; (target_w as usize) * (target_h as usize)];
            for y in 0..crop.h as usize {
                let src_row = &raw[y * crop.w as usize * 4..(y + 1) * crop.w as usize * 4];
                let dst_row = &mut pixels_bgra[(dst_y as usize + y) * target_w as usize
                    + dst_x as usize
                    ..(dst_y as usize + y) * target_w as usize
                        + dst_x as usize
                        + crop.w as usize];
                for (dst_px, c) in dst_row.iter_mut().zip(src_row.as_chunks::<4>().0) {
                    *dst_px = blend_pbgra_over_opaque([c[0], c[1], c[2], c[3]], bg_bgra);
                }
            }
            Ok(DecodedWallpaper {
                width: target_w,
                height: target_h,
                pixels_bgra,
            })
        }
        LayoutPlan::Tile {
            src_w: tile_src_w,
            src_h: tile_src_h,
            offset_x,
            offset_y,
        } => {
            let (buf_w, x_segs, x_cnt, blit_off_x) =
                tile_axis_segments(tile_src_w, target_w, offset_x);
            let (buf_h, y_segs, y_cnt, blit_off_y) =
                tile_axis_segments(tile_src_h, target_h, offset_y);
            let tw = buf_w as usize;
            let th = buf_h as usize;
            let mut tile = vec![bg_bgra; tw * th];
            for &(sy, dy, sh) in &y_segs[..y_cnt] {
                for &(sx, dx, sw) in &x_segs[..x_cnt] {
                    let clipped = clip_any(
                        source,
                        src_w,
                        src_h,
                        SrcCrop {
                            x: sx,
                            y: sy,
                            w: sw,
                            h: sh,
                        },
                    )?;
                    let pbgra_src = to_pbgra(&clipped)?;
                    let raw = copy_pbgra(&pbgra_src, sw, sh)?;
                    for row in 0..sh as usize {
                        let src_row = &raw[row * sw as usize * 4..(row + 1) * sw as usize * 4];
                        let dst_row = &mut tile[(dy as usize + row) * tw + dx as usize
                            ..(dy as usize + row) * tw + dx as usize + sw as usize];
                        for (dst_px, c) in dst_row.iter_mut().zip(src_row.as_chunks::<4>().0) {
                            *dst_px = blend_pbgra_over_opaque([c[0], c[1], c[2], c[3]], bg_bgra);
                        }
                    }
                }
            }
            let mw = target_w as usize;
            let mh = target_h as usize;
            if tw == mw && th == mh && blit_off_x == 0 && blit_off_y == 0 {
                return Ok(DecodedWallpaper {
                    width: target_w,
                    height: target_h,
                    pixels_bgra: tile,
                });
            }
            let off_x = blit_off_x as usize;
            let off_y = blit_off_y as usize;
            let mut pixels_bgra = vec![bg_bgra; mw * mh];
            for y in 0..mh {
                let ty = (y + off_y) % th;
                let tile_row = &tile[ty * tw..(ty + 1) * tw];
                let dst_row = &mut pixels_bgra[y * mw..(y + 1) * mw];
                let mut x = 0;
                let mut tx = off_x % tw;
                while x < mw {
                    let span = (tw - tx).min(mw - x);
                    dst_row[x..x + span].copy_from_slice(&tile_row[tx..tx + span]);
                    x += span;
                    tx = 0;
                }
            }
            Ok(DecodedWallpaper {
                width: target_w,
                height: target_h,
                pixels_bgra,
            })
        }
    }
}

impl WallpaperFingerprint {
    /// What its pixels depend on: displays of one size show the same part of the picture, unless
    /// it goes on from one display to the next.
    fn picture(&self) -> Self {
        let mut picture = self.clone();
        if !matches!(self.position, WallpaperPosition::Span | WallpaperPosition::Tile) {
            (picture.bounds.x, picture.bounds.y) = (0, 0);
            picture.virtual_screen = ScreenRect { x: 0, y: 0, width: 0, height: 0 };
        }
        picture
    }
}

/// What `TranscodedImageCache` says Explorer's copy was made of: 24 bytes of the size, the width and
/// height and the date (in 100 ns since 1601), then the path.
#[derive(Debug, PartialEq, Eq)]
struct CopyOf {
    len: u32,
    written: u64,
    path: String,
}

fn parse_copy_of(value: &[u8]) -> Option<CopyOf> {
    let (head, path) = value.split_at_checked(24)?;
    let units: Vec<u16> = path
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .take_while(|&unit| unit != 0)
        .collect();
    Some(CopyOf {
        len: u32::from_le_bytes(head[4..8].try_into().ok()?),
        written: u64::from_le_bytes(head[16..24].try_into().ok()?),
        path: String::from_utf16(&units).ok()?,
    })
}

impl CopyOf {
    /// Whether it was made of this very file, as it is now.
    fn is(&self, path: &str, (written_ns, len): (u64, u64)) -> bool {
        const FROM_1601_TO_1970: u64 = 116_444_736_000_000_000;
        u64::from(self.len) == len
            && self.written == written_ns / 100 + FROM_1601_TO_1970
            && self.path.to_lowercase() == path.to_lowercase()
    }
}

/// The copy Explorer made of the picture and shows itself. It is a plain JPEG and never huge, so
/// it is read in a moment, where a progressive one of 100 megapixels takes seconds. `None` when it
/// is of another picture, or where the size of the picture itself counts.
fn explorers_copy(of: &WallpaperFingerprint) -> Option<PathBuf> {
    if matches!(of.position, WallpaperPosition::Center | WallpaperPosition::Tile) {
        return None;
    }
    let mut value = [0u8; 2048];
    let mut len = value.len() as u32;
    // SAFETY: Read-only registry lookup into a buffer of the length given.
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Control Panel\Desktop"),
            w!("TranscodedImageCache"),
            RRF_RT_REG_BINARY,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&raw mut len),
        )
    }
    .ok()
    .ok()?;
    let copy = parse_copy_of(value.get(..len as usize)?)?;
    copy.is(&of.path, of.file_meta?).then(transcoded_wallpaper_path)?
}

/// How long a decoded picture is kept after it was last asked for: as long as a display's worth of
/// them is wanted at once, and not the 8 MB of each for good.
const PICTURE_KEPT_FOR: Duration = Duration::from_secs(30);
const MOST_PICTURES: usize = 4;

/// The pictures decoded lately, what each is of and when it was last asked for. Displays of two
/// sizes have one each.
struct Pictures {
    kept: Vec<(WallpaperFingerprint, DecodedWallpaper, Instant)>,
    /// A thread is there to forget them.
    forgetting: bool,
}

static PICTURES: Mutex<Pictures> = Mutex::new(Pictures { kept: Vec::new(), forgetting: false });

impl Pictures {
    fn find(&mut self, wanted: &WallpaperFingerprint, now: Instant) -> Option<DecodedWallpaper> {
        let (_, picture, asked) = self.kept.iter_mut().find(|(of, ..)| of == wanted)?;
        *asked = now;
        Some(picture.clone())
    }

    fn keep(&mut self, of: WallpaperFingerprint, picture: DecodedWallpaper, now: Instant) {
        self.kept.retain(|(other, ..)| *other != of);
        self.kept.push((of, picture, now));
        if self.kept.len() > MOST_PICTURES {
            self.kept.remove(0);
        }
    }

    /// Whether there are any left.
    fn forget_old(&mut self, now: Instant) -> bool {
        self.kept.retain(|(.., asked)| now.saturating_duration_since(*asked) < PICTURE_KEPT_FOR);
        !self.kept.is_empty()
    }
}

fn pictures() -> std::sync::MutexGuard<'static, Pictures> {
    PICTURES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn forget_pictures_later() {
    let made = std::thread::Builder::new()
        .name("mako-wallpaper-forget".into())
        .stack_size(64 * 1024)
        .spawn(|| {
            loop {
                std::thread::sleep(PICTURE_KEPT_FOR);
                let mut pictures = pictures();
                if !pictures.forget_old(Instant::now()) {
                    pictures.forgetting = false;
                    return;
                }
            }
        });
    if made.is_err() {
        pictures().forgetting = false;
    }
}

/// The glass, the animations and the bar of every display want the same picture as Mako starts. A
/// large one takes seconds and hundreds of megabytes: one decodes it, the others wait for it.
fn decode_once(
    spec: &WallpaperSpec,
    bg_bgra: u32,
    keep_in_cache: bool,
) -> Result<DecodedWallpaper, WallpaperDecodeError> {
    let wanted = spec.fingerprint.picture();
    let mut pictures = pictures();
    // Without its date and size a file may have changed under the same name.
    let known = wanted.file_meta.is_some();
    if known && let Some(picture) = pictures.find(&wanted, Instant::now()) {
        return Ok(picture);
    }
    if !keep_in_cache {
        drop(pictures);
        return explorers_copy(&spec.fingerprint)
            .and_then(|copy| decode_image_file_bgra(copy.to_str()?, spec, bg_bgra).ok())
            .map_or_else(|| decode_image_file_bgra(&spec.fingerprint.path, spec, bg_bgra), Ok);
    }
    let picture = explorers_copy(&spec.fingerprint)
        .and_then(|copy| decode_image_file_bgra(copy.to_str()?, spec, bg_bgra).ok())
        .map_or_else(|| decode_image_file_bgra(&spec.fingerprint.path, spec, bg_bgra), Ok)?;
    if known {
        pictures.keep(wanted, picture.clone(), Instant::now());
        if !std::mem::replace(&mut pictures.forgetting, true) {
            drop(pictures);
            forget_pictures_later();
        }
    }
    Ok(picture)
}

/// Decodes the wallpaper for `spec` into opaque `BGRA` pixels (`1x1` for Solid Color or full monitor).
///
/// - Case 1 (`path == ""`): returns a `1x1` Solid Color texture immediately (never reads `TranscodedWallpaper`).
/// - Case 2 (`path != ""`): decodes `path`; returns `Err(TransientIo)` when Windows is mid-write so the
///   async loader can retry cleanly. If `allow_transcoded_fallback` is true on permanent failure, tries
///   `%APPDATA%\Microsoft\Windows\Themes\TranscodedWallpaper` before falling back to `1x1` Solid Color.
pub(crate) fn decode_monitor_wallpaper_bgra(
    spec: &WallpaperSpec,
    allow_transcoded_fallback: bool,
) -> Result<DecodedWallpaper, WallpaperDecodeError> {
    decode_monitor_wallpaper_bgra_with_cache(spec, allow_transcoded_fallback, true)
}

/// Like [`decode_monitor_wallpaper_bgra`], but does not retain a full-monitor clone in the
/// 30-second shared `PICTURES` cache — used by compact per-app [`crate::WallpaperProbe`] workers.
pub(crate) fn decode_monitor_wallpaper_bgra_uncached(
    spec: &WallpaperSpec,
    allow_transcoded_fallback: bool,
) -> Result<DecodedWallpaper, WallpaperDecodeError> {
    decode_monitor_wallpaper_bgra_with_cache(spec, allow_transcoded_fallback, false)
}

fn decode_monitor_wallpaper_bgra_with_cache(
    spec: &WallpaperSpec,
    allow_transcoded_fallback: bool,
    keep_in_cache: bool,
) -> Result<DecodedWallpaper, WallpaperDecodeError> {
    let bg_bgra = colorref_to_opaque_bgra(spec.fingerprint.bg_colorref);
    if spec.fingerprint.path.is_empty() {
        return Ok(DecodedWallpaper {
            width: 1,
            height: 1,
            pixels_bgra: vec![bg_bgra],
        });
    }

    match decode_once(spec, bg_bgra, keep_in_cache) {
        Ok(img) => Ok(img),
        Err(WallpaperDecodeError::TransientIo(msg)) => Err(WallpaperDecodeError::TransientIo(msg)),
        Err(WallpaperDecodeError::Permanent(err)) => {
            if allow_transcoded_fallback
                && let Some(transcoded) = transcoded_wallpaper_path()
                && let Some(tpath) = transcoded.to_str()
                && !tpath.eq_ignore_ascii_case(&spec.fingerprint.path)
            {
                match decode_image_file_bgra(tpath, spec, bg_bgra) {
                    Ok(img) => return Ok(img),
                    Err(WallpaperDecodeError::TransientIo(msg)) => {
                        return Err(WallpaperDecodeError::TransientIo(msg));
                    }
                    Err(WallpaperDecodeError::Permanent(_)) => {}
                }
            }
            if allow_transcoded_fallback {
                Ok(DecodedWallpaper {
                    width: 1,
                    height: 1,
                    pixels_bgra: vec![bg_bgra],
                })
            } else {
                Err(WallpaperDecodeError::Permanent(err))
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

    /// The wallpaper at (`x`, `y`) of the screen, or the nearest there is of it.
    #[cfg(test)]
    pub(crate) fn pixel(&self, x: i32, y: i32) -> Option<u32> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let x = (x - self.origin_x).clamp(0, self.width as i32 - 1) as usize;
        let y = (y - self.origin_y).clamp(0, self.height as i32 - 1) as usize;
        self.pixels_xrgb.get(y * self.width + x).copied()
    }
}

impl BackdropProvider for Win32WallpaperBackdrop {
    fn refresh(&mut self, monitor: MonitorMetrics) -> Result<(), PortError> {
        let w = monitor.screen_rect.width.max(1) as usize;
        let h = monitor.screen_rect.height.max(1) as usize;
        let spec = query_monitor_wallpaper(monitor.screen_rect);
        let decoded = decode_monitor_wallpaper_bgra(&spec, true).unwrap_or_else(|_| {
            DecodedWallpaper {
                width: 1,
                height: 1,
                pixels_bgra: vec![colorref_to_opaque_bgra(spec.fingerprint.bg_colorref)],
            }
        });

        self.origin_x = monitor.screen_rect.x;
        self.origin_y = monitor.screen_rect.y;
        if decoded.width == 1 && decoded.height == 1 {
            // Keep solid-color backdrops at 1x1 (4 bytes) instead of expanding to w * h (~8-32 MiB).
            let xrgb = decoded.pixels_bgra[0] & 0x00FF_FFFF;
            self.width = 1;
            self.height = 1;
            self.pixels_xrgb.clear();
            self.pixels_xrgb.shrink_to_fit();
            self.pixels_xrgb.push(xrgb);
        } else {
            self.width = w;
            self.height = h;
            self.pixels_xrgb.clear();
            self.pixels_xrgb
                .extend(decoded.pixels_bgra.into_iter().map(|px| px & 0x00FF_FFFF));
            self.pixels_xrgb.resize(w * h, 0);
        }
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
        if self.width == 1 && self.height == 1 {
            dst_xrgb[..needed].fill(self.pixels_xrgb[0]);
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

fn fit_from_position(pos: WallpaperPosition) -> WallpaperFit {
    match pos {
        WallpaperPosition::Center => WallpaperFit::Center,
        WallpaperPosition::Stretch => WallpaperFit::Stretch,
        WallpaperPosition::Fit => WallpaperFit::Fit,
        WallpaperPosition::Span => WallpaperFit::Span,
        WallpaperPosition::Fill | WallpaperPosition::Tile => WallpaperFit::Fill,
    }
}

fn dwpos_from_fit(fit: WallpaperFit) -> DESKTOP_WALLPAPER_POSITION {
    match fit {
        WallpaperFit::Fill => DWPOS_FILL,
        WallpaperFit::Fit => DWPOS_FIT,
        WallpaperFit::Stretch => DWPOS_STRETCH,
        WallpaperFit::Center => DWPOS_CENTER,
        WallpaperFit::Span => DWPOS_SPAN,
    }
}

/// Reads the current Windows desktop wallpaper path and fit mode without mutating system state.
pub fn current_wallpaper_info() -> (Option<PathBuf>, WallpaperFit) {
    let path = read_wallpaper_path()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let fit = fit_from_position(read_registry_position());
    (path, fit)
}

/// Applies `path` as the Windows desktop wallpaper and broadcasts `WM_SETTINGCHANGE`.
pub fn apply_desktop_wallpaper(path: &std::path::Path) -> Result<(), PortError> {
    let wide = to_wide_null(&path.to_string_lossy());
    // SAFETY: Standard Win32 `SPI_SETDESKWALLPAPER` with NUL-terminated UTF-16 path buffer.
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(wide.as_ptr().cast_mut().cast::<c_void>()),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
    }
    .map_err(|e| PortError::OsError {
        op: "SystemParametersInfoW(SPI_SETDESKWALLPAPER)",
        message: e.to_string(),
    })
}

/// Applies the Windows desktop wallpaper fit position (`Fill`, `Fit`, `Stretch`, `Center`, `Span`).
pub fn apply_wallpaper_fit(fit: WallpaperFit) -> Result<(), PortError> {
    let _com = ComApartmentGuard::init()?;
    // SAFETY: Standard COM `IDesktopWallpaper::SetPosition` call on an initialized STA thread.
    let desktop: IDesktopWallpaper =
        unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }.map_err(|e| {
            PortError::OsError {
                op: "CoCreateInstance(DesktopWallpaper)",
                message: e.to_string(),
            }
        })?;
    unsafe { desktop.SetPosition(dwpos_from_fit(fit)) }.map_err(|e| PortError::OsError {
        op: "IDesktopWallpaper::SetPosition",
        message: e.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decoded_picture_serves_every_display_of_its_size_and_is_then_forgotten() {
        let of = |width: i32| WallpaperFingerprint {
            bounds: ScreenRect { x: 0, y: 0, width, height: 768 },
            path: "picture.jpg".into(),
            file_meta: Some((1, 1)),
            position: WallpaperPosition::Fill,
            bg_colorref: 0,
            virtual_screen: ScreenRect { x: 0, y: 0, width: 0, height: 0 },
        };
        let picture = |width| DecodedWallpaper { width, height: 1, pixels_bgra: vec![0; width as usize] };
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut pictures = Pictures { kept: Vec::new(), forgetting: false };
        pictures.keep(of(1920), picture(1920), at(0));
        pictures.keep(of(1366), picture(1366), at(0));
        // One of each size, whoever asks in whatever order.
        for width in [1920, 1366, 1920] {
            assert_eq!(pictures.find(&of(width), at(20)).map(|p| p.width), Some(width as u32));
        }
        assert!(pictures.forget_old(at(40)), "asked for a moment ago");
        assert!(!pictures.forget_old(at(51)));
        assert!(pictures.find(&of(1920), at(51)).is_none());
        for width in 0..10 {
            pictures.keep(of(width), picture(1), at(60));
        }
        assert_eq!(pictures.kept.len(), MOST_PICTURES);
    }

    #[test]
    fn displays_of_one_size_share_a_picture_unless_it_goes_across_them() {
        let of = |x: i32, position| WallpaperFingerprint {
            bounds: ScreenRect { x, y: 0, width: 1920, height: 1080 },
            path: "a.jpg".into(),
            file_meta: Some((1, 2)),
            position,
            bg_colorref: 0,
            virtual_screen: ScreenRect { x: -1920, y: 0, width: 3840, height: 1080 },
        };
        assert_eq!(of(0, WallpaperPosition::Fill).picture(), of(-1920, WallpaperPosition::Fill).picture());
        assert_ne!(of(0, WallpaperPosition::Fill).picture(), of(0, WallpaperPosition::Fit).picture());
        assert_ne!(of(0, WallpaperPosition::Span).picture(), of(-1920, WallpaperPosition::Span).picture());
        assert_ne!(of(0, WallpaperPosition::Tile).picture(), of(-1920, WallpaperPosition::Tile).picture());
    }

    #[test]
    fn colorref_converts_bgr_to_opaque_bgra() {
        // COLORREF = 0x00BBGGRR -> BGRA u32 = 0xFFRRGGBB
        assert_eq!(colorref_to_opaque_bgra(0x0000_00FF), 0xFFFF_0000); // pure red
        assert_eq!(colorref_to_opaque_bgra(0x0000_FF00), 0xFF00_FF00); // pure green
        assert_eq!(colorref_to_opaque_bgra(0x00FF_0000), 0xFF00_00FF); // pure blue
        assert_eq!(colorref_to_opaque_bgra(0x0000_0000), 0xFF00_0000); // pure black (no artificial gradient)
        assert_eq!(colorref_to_opaque_bgra(0x0033_6699), 0xFF99_6633);
    }

    #[test]
    fn pbgra_src_over_opaque_blends_premultiplied_correctly() {
        let bg = colorref_to_opaque_bgra(0x00C8_6432); // R=50, G=100, B=200
        assert_eq!(blend_pbgra_over_opaque([0, 0, 0, 0], bg), bg);
        assert_eq!(blend_pbgra_over_opaque([10, 20, 30, 255], bg), 0xFF1E_140A);
        // 50% premultiplied red (R=128, G=0, B=0, A=128) over (50, 100, 200)
        let mixed = blend_pbgra_over_opaque([0, 0, 128, 128], bg);
        let r = (mixed >> 16) & 0xFF;
        let g = (mixed >> 8) & 0xFF;
        let b = mixed & 0xFF;
        assert_eq!(mixed >> 24, 0xFF);
        assert!((r as i32 - 153).abs() <= 1, "r={r}");
        assert!((g as i32 - 50).abs() <= 1, "g={g}");
        assert!((b as i32 - 100).abs() <= 1, "b={b}");
    }

    #[test]
    fn solid_color_spec_returns_1x1_and_never_uses_transcoded_wallpaper() {
        let spec = WallpaperSpec {
            fingerprint: WallpaperFingerprint {
                bounds: ScreenRect::new(0, 0, 1920, 1080),
                path: String::new(),
                file_meta: None,
                position: WallpaperPosition::Fill,
                bg_colorref: 0x0000_0000, // Solid black chosen by user
                virtual_screen: ScreenRect::new(0, 0, 1920, 1080),
            },
        };
        let decoded = decode_monitor_wallpaper_bgra(&spec, true).expect("solid color decode");
        assert_eq!((decoded.width, decoded.height), (1, 1));
        assert_eq!(decoded.pixels_bgra, vec![0xFF00_0000]);
    }

    #[test]
    fn degenerate_monitor_rects_are_rejected() {
        assert!(!rect_is_valid(RECT::default()));
        assert!(!rect_is_valid(RECT {
            left: 100,
            top: 0,
            right: 100,
            bottom: 1080,
        }));
        assert!(rect_is_valid(RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        }));
    }

    #[test]
    fn layout_plans_cover_all_six_modes_including_negative_secondary_span() {
        let mon = ScreenRect::new(0, 0, 1920, 1080);

        // Fill: 4000x1000 wide image -> scales to 4320x1080 then clips center 1920x1080
        assert_eq!(
            compute_layout_plan(4000, 1000, mon, mon, WallpaperPosition::Fill),
            LayoutPlan::ScaleThenClip {
                scaled_w: 4320,
                scaled_h: 1080,
                clip: SrcCrop {
                    x: 1200,
                    y: 0,
                    w: 1920,
                    h: 1080,
                },
            }
        );

        // Fill, too tall: scales uniformly to display width, then cuts a third of the excess from
        // the top in exact display pixels (no source-pixel rounding drift).
        // 13260x7679 -> 1920x1112, excess 32 -> line 10 (measured on Windows Explorer).
        assert_eq!(
            compute_layout_plan(13260, 7679, mon, mon, WallpaperPosition::Fill),
            LayoutPlan::ScaleThenClip {
                scaled_w: 1920,
                scaled_h: 1112,
                clip: SrcCrop {
                    x: 0,
                    y: 10,
                    w: 1920,
                    h: 1080,
                },
            }
        );
        // 2560x1600 on 1920x1080 -> 1920x1200, excess 120 -> line 40 exactly.
        assert_eq!(
            compute_layout_plan(2560, 1600, mon, mon, WallpaperPosition::Fill),
            LayoutPlan::ScaleThenClip {
                scaled_w: 1920,
                scaled_h: 1200,
                clip: SrcCrop {
                    x: 0,
                    y: 40,
                    w: 1920,
                    h: 1080,
                },
            }
        );
        // Small upscaled 500x400 -> 1920x1536, excess 456 -> line 152 exactly (no 1.6 px drift).
        assert_eq!(
            compute_layout_plan(500, 400, mon, mon, WallpaperPosition::Fill),
            LayoutPlan::ScaleThenClip {
                scaled_w: 1920,
                scaled_h: 1536,
                clip: SrcCrop {
                    x: 0,
                    y: 152,
                    w: 1920,
                    h: 1080,
                },
            }
        );
        // Exact 16:9 (2560x1440 on 1920x1080) -> zero crop.
        assert_eq!(
            compute_layout_plan(2560, 1440, mon, mon, WallpaperPosition::Fill),
            LayoutPlan::ScaleThenClip {
                scaled_w: 1920,
                scaled_h: 1080,
                clip: SrcCrop {
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                },
            }
        );
        // Source-space fallback keeps working for extreme aspect ratios exceeding the cap.
        assert_eq!(
            compute_layout_plan(100_000, 100, mon, mon, WallpaperPosition::Fill),
            LayoutPlan::ScaleBlit {
                crop: fill_crop_for_aspect(100_000, 100, 1920, 1080),
                dst_x: 0,
                dst_y: 0,
                dst_w: 1920,
                dst_h: 1080,
            }
        );
        assert_eq!(
            fill_crop_for_aspect(13260, 7679, 1920, 1080),
            SrcCrop {
                x: 0,
                y: 69,
                w: 13260,
                h: 7459,
            }
        );
        assert_eq!(
            fill_crop_for_aspect(1920, 1112, 1920, 1080),
            SrcCrop {
                x: 0,
                y: 10,
                w: 1920,
                h: 1080,
            }
        );
        assert_eq!(
            fill_crop_for_aspect(1920, 1080, 1920, 1080),
            SrcCrop {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            }
        );

        // Fit: square 1000x1000 on 1920x1080 -> 1080x1080 pillarboxed at x=420
        assert_eq!(
            compute_layout_plan(1000, 1000, mon, mon, WallpaperPosition::Fit),
            LayoutPlan::ScaleBlit {
                crop: SrcCrop {
                    x: 0,
                    y: 0,
                    w: 1000,
                    h: 1000,
                },
                dst_x: 420,
                dst_y: 0,
                dst_w: 1080,
                dst_h: 1080,
            }
        );

        // Stretch: full source -> full monitor
        assert_eq!(
            compute_layout_plan(800, 600, mon, mon, WallpaperPosition::Stretch),
            LayoutPlan::ScaleBlit {
                crop: SrcCrop {
                    x: 0,
                    y: 0,
                    w: 800,
                    h: 600,
                },
                dst_x: 0,
                dst_y: 0,
                dst_w: 1920,
                dst_h: 1080,
            }
        );

        // Center (larger than monitor -> clipped before decode; smaller -> centered)
        assert_eq!(
            compute_layout_plan(3840, 2160, mon, mon, WallpaperPosition::Center),
            LayoutPlan::CenterBlit {
                crop: SrcCrop {
                    x: 960,
                    y: 540,
                    w: 1920,
                    h: 1080,
                },
                dst_x: 0,
                dst_y: 0,
            }
        );
        assert_eq!(
            compute_layout_plan(400, 200, mon, mon, WallpaperPosition::Center),
            LayoutPlan::CenterBlit {
                crop: SrcCrop {
                    x: 0,
                    y: 0,
                    w: 400,
                    h: 200,
                },
                dst_x: 760,
                dst_y: 440,
            }
        );

        // Tile: preserves full tile period and computes virtual-screen wrap offsets across monitors
        assert_eq!(
            compute_layout_plan(4000, 300, mon, mon, WallpaperPosition::Tile),
            LayoutPlan::Tile {
                src_w: 4000,
                src_h: 300,
                offset_x: 0,
                offset_y: 0,
            }
        );
        let tile_virt = ScreenRect::new(-1920, 0, 3840, 1080);
        let tile_left = ScreenRect::new(-1920, 0, 1920, 1080);
        assert_eq!(
            compute_layout_plan(500, 300, tile_left, tile_virt, WallpaperPosition::Tile),
            LayoutPlan::Tile {
                src_w: 500,
                src_h: 300,
                offset_x: 0,
                offset_y: 0,
            }
        );
        assert_eq!(
            compute_layout_plan(500, 300, mon, tile_virt, WallpaperPosition::Tile),
            LayoutPlan::Tile {
                src_w: 500,
                src_h: 300,
                offset_x: 420,
                offset_y: 0,
            }
        );

        // Span across two 1920x1080 monitors where left monitor is at x=-1920
        let left_mon = ScreenRect::new(-1920, 0, 1920, 1080);
        let virt = ScreenRect::new(-1920, 0, 3840, 1080);
        assert_eq!(
            compute_layout_plan(3840, 1080, left_mon, virt, WallpaperPosition::Span),
            LayoutPlan::ScaleThenClip {
                scaled_w: 3840,
                scaled_h: 1080,
                clip: SrcCrop {
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                },
            }
        );
        assert_eq!(
            compute_layout_plan(3840, 1080, mon, virt, WallpaperPosition::Span),
            LayoutPlan::ScaleThenClip {
                scaled_w: 3840,
                scaled_h: 1080,
                clip: SrcCrop {
                    x: 1920,
                    y: 0,
                    w: 1920,
                    h: 1080,
                },
            }
        );

        // Heterogeneous Span (1920x1080 + 1440x900) with tall image: contiguous clips with zero seam overlap
        let right_mon = ScreenRect::new(1920, 0, 1440, 900);
        let hetero_virt = ScreenRect::new(0, 0, 3360, 1080);
        assert_eq!(
            compute_layout_plan(2560, 1600, mon, hetero_virt, WallpaperPosition::Span),
            LayoutPlan::ScaleThenClip {
                scaled_w: 3360,
                scaled_h: 2100,
                clip: SrcCrop {
                    x: 0,
                    y: 340,
                    w: 1920,
                    h: 1080,
                },
            }
        );
        assert_eq!(
            compute_layout_plan(2560, 1600, right_mon, hetero_virt, WallpaperPosition::Span),
            LayoutPlan::ScaleThenClip {
                scaled_w: 3360,
                scaled_h: 2100,
                clip: SrcCrop {
                    x: 1920,
                    y: 340,
                    w: 1440,
                    h: 900,
                },
            }
        );
    }

    #[test]
    fn wic_scale_then_clip_preserves_exact_fill_alignment_without_rounding_drift() {
        let _com = ComApartmentGuard::init().expect("COM init");
        // SAFETY: Standard in-process WIC imaging factory for unit test.
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .expect("WIC factory");

        // 16x12 source painted with 3 solid horizontal bands (4 rows each):
        // top third (0..4) = red, middle (4..8) = green, bottom (8..12) = blue.
        // On a 32x18 target (16:9), uniform scale -> 32x24 (excess 6 -> top crop = 2 px).
        // Scaled bands: red [0..8), green [8..16), blue [16..24).
        // After clipping y=2..20: rows [0..6) red, [6..14) green, [14..18) blue.
        let (src_w, src_h) = (16u32, 12u32);
        let mut src_bytes = Vec::with_capacity((src_w * src_h * 4) as usize);
        for y in 0..src_h {
            let pbgra: [u8; 4] = if y < 4 {
                [0, 0, 255, 255] // red
            } else if y < 8 {
                [0, 255, 0, 255] // green
            } else {
                [255, 0, 0, 255] // blue
            };
            for _ in 0..src_w {
                src_bytes.extend_from_slice(&pbgra);
            }
        }
        // SAFETY: `src_bytes` has exact length `src_w * src_h * 4` in PBGRA layout.
        let bmp = unsafe {
            factory
                .CreateBitmapFromMemory(
                    src_w,
                    src_h,
                    &GUID_WICPixelFormat32bppPBGRA,
                    src_w * 4,
                    &src_bytes,
                )
                .expect("CreateBitmapFromMemory")
        };
        let source: IWICBitmapSource = bmp.cast().expect("cast bitmap");
        let bounds = ScreenRect::new(0, 0, 32, 18);
        let spec = WallpaperSpec {
            fingerprint: WallpaperFingerprint {
                bounds,
                path: String::new(),
                file_meta: None,
                position: WallpaperPosition::Fill,
                bg_colorref: 0,
                virtual_screen: bounds,
            },
        };
        let out = render_source_with_plan(&factory, &source, &spec, 0xFF00_0000)
            .expect("ScaleThenClip WIC render");
        assert_eq!((out.width, out.height), (32, 18));
        // Sample safely inside each band (away from 1-px Fant filter transition).
        assert_eq!(out.pixels_bgra[2 * 32 + 16], 0xFFFF_0000, "top band should be red");
        assert_eq!(out.pixels_bgra[10 * 32 + 16], 0xFF00_FF00, "middle band should be green");
        assert_eq!(out.pixels_bgra[16 * 32 + 16], 0xFF00_00FF, "bottom band should be blue");
    }

    #[test]
    fn exif_orientations_all_eight_transform_pixels_correctly_via_wic() {
        let _com = ComApartmentGuard::init().expect("COM init");
        // SAFETY: Standard in-process WIC imaging factory for unit test.
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .expect("WIC factory");

        // 3x2 source grid:
        // [A, B, C]
        // [D, E, F]
        const A: u32 = 0xFFFF_0000;
        const B: u32 = 0xFF00_FF00;
        const C: u32 = 0xFF00_00FF;
        const D: u32 = 0xFFFF_FF00;
        const E: u32 = 0xFFFF_00FF;
        const F: u32 = 0xFF00_FFFF;
        let src_px = [A, B, C, D, E, F];
        let mut src_bytes = Vec::with_capacity(src_px.len() * 4);
        for px in src_px {
            src_bytes.extend_from_slice(&px.to_le_bytes());
        }
        // SAFETY: `src_bytes` has exact 3x2 PBGRA layout.
        let bmp = unsafe {
            factory
                .CreateBitmapFromMemory(3, 2, &GUID_WICPixelFormat32bppPBGRA, 12, &src_bytes)
                .expect("CreateBitmapFromMemory")
        };
        let base: IWICBitmapSource = bmp.cast().expect("cast bitmap");

        let cases: [(u16, (u32, u32), [u32; 6]); 8] = [
            (1, (3, 2), [A, B, C, D, E, F]),
            (2, (3, 2), [C, B, A, F, E, D]),
            (3, (3, 2), [F, E, D, C, B, A]),
            (4, (3, 2), [D, E, F, A, B, C]),
            (5, (2, 3), [A, D, B, E, C, F]),
            (6, (2, 3), [D, A, E, B, F, C]),
            (7, (2, 3), [F, C, E, B, D, A]),
            (8, (2, 3), [C, F, B, E, A, D]),
        ];

        for (orientation, expected_size, expected_px) in cases {
            let oriented = apply_exif_orientation(&factory, base.clone(), orientation)
                .expect("apply_exif_orientation");
            let mut w = 0u32;
            let mut h = 0u32;
            // SAFETY: Valid output pointers on WIC source.
            unsafe { oriented.GetSize(&mut w, &mut h) }.expect("GetSize");
            assert_eq!((w, h), expected_size, "EXIF orientation {orientation} dimensions");
            let mut raw = vec![0u8; (w * h * 4) as usize];
            // SAFETY: `raw` matches exact `w * 4 * h` bytes.
            unsafe { oriented.CopyPixels(std::ptr::null(), w * 4, &mut raw) }.expect("CopyPixels");
            let got: Vec<u32> = raw
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect();
            assert_eq!(got, expected_px, "EXIF orientation {orientation} pixels");
        }
    }

    #[test]
    fn wic_tile_honors_virtual_screen_offset_for_small_and_oversized_tiles() {
        let _com = ComApartmentGuard::init().expect("COM init");
        // SAFETY: Standard in-process WIC imaging factory for unit test.
        let factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .expect("WIC factory");

        // 6x2 tile with distinct columns [0..6] and rows [0..2]: pixel(x, y) = 0xFF_00_YY_XX.
        let (sw, sh) = (6u32, 2u32);
        let mut src_bytes = Vec::with_capacity((sw * sh * 4) as usize);
        for y in 0..sh {
            for x in 0..sw {
                let px = 0xFF00_0000 | ((y + 1) << 8) | (x + 1);
                src_bytes.extend_from_slice(&px.to_le_bytes());
            }
        }
        // SAFETY: Exact 6x2 PBGRA buffer.
        let bmp = unsafe {
            factory
                .CreateBitmapFromMemory(sw, sh, &GUID_WICPixelFormat32bppPBGRA, sw * 4, &src_bytes)
                .expect("CreateBitmapFromMemory")
        };
        let source: IWICBitmapSource = bmp.cast().expect("cast bitmap");

        // Secondary monitor at x=4 inside virtual screen (0,0,8,4):
        // Oversized horizontally (src_w=6 > target_w=4, offset_x=4 -> wraps [4,5,0,1]),
        // Repeated vertically (src_h=2 <= target_h=4, offset_y=0 -> [0,1,0,1]).
        let spec = WallpaperSpec {
            fingerprint: WallpaperFingerprint {
                bounds: ScreenRect::new(4, 0, 4, 4),
                path: String::new(),
                file_meta: None,
                position: WallpaperPosition::Tile,
                bg_colorref: 0,
                virtual_screen: ScreenRect::new(0, 0, 8, 4),
            },
        };
        let out = render_source_with_plan(&factory, &source, &spec, 0xFF00_0000)
            .expect("Tile WIC render");
        assert_eq!((out.width, out.height), (4, 4));
        for y in 0..4u32 {
            for x in 0..4u32 {
                let want_sx = (4 + x) % sw;
                let want_sy = y % sh;
                let want = 0xFF00_0000 | ((want_sy + 1) << 8) | (want_sx + 1);
                assert_eq!(
                    out.pixels_bgra[(y * 4 + x) as usize],
                    want,
                    "Tile mismatch at ({x}, {y})"
                );
            }
        }
    }

    #[test]
    fn explorers_copy_is_used_only_for_the_file_it_was_made_of() {
        let mut value = vec![0x7A, 0xC3, 1, 0];
        value.extend(47_425_590u32.to_le_bytes());
        value.extend(14_575u32.to_le_bytes());
        value.extend(8_441u32.to_le_bytes());
        // 1970-01-01, and 5 units of 100 ns.
        value.extend(116_444_736_000_000_005u64.to_le_bytes());
        value.extend("C:\\É.jpg\0left over".encode_utf16().flat_map(u16::to_le_bytes));
        let copy = parse_copy_of(&value).unwrap();
        assert_eq!(copy.path, "C:\\É.jpg");
        assert!(copy.is("c:\\é.JPG", (599, 47_425_590)));
        assert!(!copy.is("C:\\É.jpg", (600, 47_425_590)), "written again since");
        assert!(!copy.is("C:\\É.jpg", (500, 1)));
        assert!(!copy.is("C:\\other.jpg", (500, 47_425_590)));
        assert_eq!(parse_copy_of(&value[..20]), None);
    }

    #[test]
    fn solid_wallpaper_backdrop_stays_one_pixel() {
        let backdrop = Win32WallpaperBackdrop {
            origin_x: 100,
            origin_y: 50,
            width: 1,
            height: 1,
            pixels_xrgb: vec![0x00_336699],
        };
        assert_eq!(backdrop.pixel(0, 0), Some(0x00_336699));
        assert_eq!(backdrop.pixel(1920, 1080), Some(0x00_336699));
        let mut dst = vec![0u32; 12];
        backdrop.sample_rect(ScreenRect::new(100, 50, 4, 3), &mut dst);
        assert!(dst.iter().all(|&px| px == 0x00_336699));
    }
}

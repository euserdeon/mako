//! Runtime-loaded `libass` C-FFI bindings and RAII renderer for styled ASS/SSA subtitles.
//!
//! # Architectural Acceptance Note (PR 5)
//! `libass` is loaded dynamically at runtime (`ass-9.dll` / `libass-9.dll` next to
//! `mako-media.exe`, via `MAKO_LIBASS_DIR`, or `PATH`). Zero C toolchain or import library is
//! required at build time, and if the DLL is absent the subtitle engine transparently falls back
//! to `media_core::parse_ass_fallback` rendered via DirectWrite.

use std::ffi::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::{Arc, OnceLock};

use media_core::{BitmapSubtitleFrame, BitmapSubtitleRect};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, PCWSTR};

use crate::tracker::to_wide_null;

/// Candidate Windows DLL filenames shipped by MSYS2/vcpkg/FFmpeg bundles for `libass` ABI 9.
const LIBASS_DLL_NAMES: [&str; 3] = ["libass-9.dll", "ass-9.dll", "libass.dll"];
/// `ASS_FONTPROVIDER_AUTODETECT` (selects native DirectWrite on Windows).
const ASS_FONTPROVIDER_AUTODETECT: c_int = 1;

#[repr(C)]
pub(crate) struct ASS_Library {
    _private: [u8; 0],
}
#[repr(C)]
pub(crate) struct ASS_Renderer {
    _private: [u8; 0],
}
#[repr(C)]
pub(crate) struct ASS_Track {
    _private: [u8; 0],
}

/// Exact `ASS_Image` layout from `ass/ass.h` (libass ABI 9).
#[repr(C)]
pub(crate) struct ASS_Image {
    pub w: c_int,
    pub h: c_int,
    pub stride: c_int,
    pub bitmap: *mut u8,
    /// `0xRRGGBBAA` where `AA` is inverted transparency (`0` = opaque, `255` = fully transparent).
    pub color: u32,
    pub dst_x: c_int,
    pub dst_y: c_int,
    pub next: *mut ASS_Image,
    pub image_type: c_int,
}

struct OwnedModule(HMODULE);

// SAFETY: Process-global DLL module handle safe to share across threads.
unsafe impl Send for OwnedModule {}
// SAFETY: Process-global DLL module handle safe to share across threads.
unsafe impl Sync for OwnedModule {}

impl Drop for OwnedModule {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Loaded by `LoadLibraryW` and owned exclusively by `OwnedModule`.
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }
}

/// Dynamically resolved `libass` function table.
pub(crate) struct LibassApi {
    _module: OwnedModule,
    pub ass_library_init: unsafe extern "C" fn() -> *mut ASS_Library,
    pub ass_library_done: unsafe extern "C" fn(*mut ASS_Library),
    pub ass_renderer_init: unsafe extern "C" fn(*mut ASS_Library) -> *mut ASS_Renderer,
    pub ass_renderer_done: unsafe extern "C" fn(*mut ASS_Renderer),
    pub ass_set_frame_size: unsafe extern "C" fn(*mut ASS_Renderer, c_int, c_int),
    pub ass_set_fonts: unsafe extern "C" fn(
        *mut ASS_Renderer,
        *const c_char,
        *const c_char,
        c_int,
        *const c_char,
        c_int,
    ),
    pub ass_new_track: unsafe extern "C" fn(*mut ASS_Library) -> *mut ASS_Track,
    pub ass_read_memory:
        unsafe extern "C" fn(*mut ASS_Library, *mut c_char, usize, *mut c_char) -> *mut ASS_Track,
    pub ass_process_codec_private: unsafe extern "C" fn(*mut ASS_Track, *mut c_char, c_int),
    pub ass_process_chunk: unsafe extern "C" fn(*mut ASS_Track, *mut c_char, c_int, i64, i64),
    pub ass_flush_events: unsafe extern "C" fn(*mut ASS_Track),
    pub ass_free_track: unsafe extern "C" fn(*mut ASS_Track),
    pub ass_render_frame:
        unsafe extern "C" fn(*mut ASS_Renderer, *mut ASS_Track, i64, *mut c_int) -> *mut ASS_Image,
}

static LIBASS_API: OnceLock<Option<Arc<LibassApi>>> = OnceLock::new();

impl LibassApi {
    /// Attempts to load `libass` once per process. Returns `None` cleanly if the DLL is absent.
    pub(crate) fn try_load() -> Option<Arc<Self>> {
        LIBASS_API
            .get_or_init(|| Self::load_uncached().map(Arc::new))
            .clone()
    }

    fn load_uncached() -> Option<Self> {
        let dirs = candidate_dll_dirs();
        let module = load_any_libass_dll(&dirs)?;

        macro_rules! sym {
            ($name:literal) => {
                // SAFETY: Caller supplies exact C ABI signature from `ass/ass.h`.
                unsafe { load_symbol(module.0, concat!($name, "\0"))? }
            };
        }

        Some(Self {
            ass_library_init: sym!("ass_library_init"),
            ass_library_done: sym!("ass_library_done"),
            ass_renderer_init: sym!("ass_renderer_init"),
            ass_renderer_done: sym!("ass_renderer_done"),
            ass_set_frame_size: sym!("ass_set_frame_size"),
            ass_set_fonts: sym!("ass_set_fonts"),
            ass_new_track: sym!("ass_new_track"),
            ass_read_memory: sym!("ass_read_memory"),
            ass_process_codec_private: sym!("ass_process_codec_private"),
            ass_process_chunk: sym!("ass_process_chunk"),
            ass_flush_events: sym!("ass_flush_events"),
            ass_free_track: sym!("ass_free_track"),
            ass_render_frame: sym!("ass_render_frame"),
            _module: module,
        })
    }
}

/// Owned `libass` library + renderer + track session with cached last rendered bitmap frame.
pub(crate) struct LibassTrackSession {
    api: Arc<LibassApi>,
    library: NonNull<ASS_Library>,
    renderer: NonNull<ASS_Renderer>,
    track: NonNull<ASS_Track>,
    frame_width: u32,
    frame_height: u32,
    cached_frame: Option<BitmapSubtitleFrame>,
}

impl LibassTrackSession {
    /// Creates a `libass` session from a complete `.ass`/`.ssa` document in memory.
    pub(crate) fn from_document(bytes: &[u8]) -> Option<Self> {
        let api = LibassApi::try_load()?;
        let (library, renderer) = init_library_and_renderer(&api)?;
        let mut copy = bytes.to_vec();
        // SAFETY: `library` is live; `copy` provides writable contiguous bytes for `ass_read_memory`.
        let raw_track = unsafe {
            (api.ass_read_memory)(
                library.as_ptr(),
                copy.as_mut_ptr().cast::<c_char>(),
                copy.len(),
                std::ptr::null_mut(),
            )
        };
        let Some(track) = NonNull::new(raw_track) else {
            // SAFETY: Clean up partially initialized renderer and library.
            unsafe {
                (api.ass_renderer_done)(renderer.as_ptr());
                (api.ass_library_done)(library.as_ptr());
            }
            return None;
        };
        Some(Self {
            api,
            library,
            renderer,
            track,
            frame_width: 0,
            frame_height: 0,
            cached_frame: None,
        })
    }

    /// Creates a `libass` session initialized from embedded MKV/FFmpeg ASS `extradata` header.
    pub(crate) fn from_codec_private(extradata: &[u8]) -> Option<Self> {
        let api = LibassApi::try_load()?;
        let (library, renderer) = init_library_and_renderer(&api)?;
        // SAFETY: Allocates an empty `ASS_Track` owned by `self`.
        let raw_track = unsafe { (api.ass_new_track)(library.as_ptr()) };
        let Some(track) = NonNull::new(raw_track) else {
            // SAFETY: Clean up partially initialized renderer and library.
            unsafe {
                (api.ass_renderer_done)(renderer.as_ptr());
                (api.ass_library_done)(library.as_ptr());
            }
            return None;
        };
        if !extradata.is_empty() {
            let mut copy = extradata.to_vec();
            // SAFETY: Feeds codec private ASS header into `track`.
            unsafe {
                (api.ass_process_codec_private)(
                    track.as_ptr(),
                    copy.as_mut_ptr().cast::<c_char>(),
                    copy.len().min(c_int::MAX as usize) as c_int,
                );
            }
        }
        Some(Self {
            api,
            library,
            renderer,
            track,
            frame_width: 0,
            frame_height: 0,
            cached_frame: None,
        })
    }

    /// Feeds one demuxed embedded ASS subtitle packet (`start_ms`, `duration_ms`).
    pub(crate) fn push_chunk(&mut self, chunk: &[u8], start_us: i64, duration_us: i64) {
        if chunk.is_empty() {
            return;
        }
        let mut copy = chunk.to_vec();
        let start_ms = start_us / 1_000;
        let dur_ms = (duration_us / 1_000).max(0);
        // SAFETY: `self.track` is live; `copy` is valid contiguous memory for `ass_process_chunk`.
        unsafe {
            (self.api.ass_process_chunk)(
                self.track.as_ptr(),
                copy.as_mut_ptr().cast::<c_char>(),
                copy.len().min(c_int::MAX as usize) as c_int,
                start_ms,
                dur_ms,
            );
        }
        self.cached_frame = None;
    }

    /// Flushes dynamically pushed embedded ASS events (e.g. after a seek).
    pub(crate) fn flush_events(&mut self) {
        // SAFETY: `self.track` is live.
        unsafe { (self.api.ass_flush_events)(self.track.as_ptr()) };
        self.cached_frame = None;
    }

    /// Renders ASS overlays at `pts_us` onto a `(width, height)` canvas, reusing the cached
    /// premultiplied BGRA8 bitmap whenever `libass` reports `detect_change == 0`.
    pub(crate) fn render(
        &mut self,
        pts_us: i64,
        width: u32,
        height: u32,
    ) -> Option<&BitmapSubtitleFrame> {
        if width == 0 || height == 0 {
            return None;
        }
        let size_changed = self.frame_width != width || self.frame_height != height;
        if size_changed {
            self.frame_width = width;
            self.frame_height = height;
            // SAFETY: Updates renderer viewport dimensions.
            unsafe {
                (self.api.ass_set_frame_size)(
                    self.renderer.as_ptr(),
                    width.min(c_int::MAX as u32) as c_int,
                    height.min(c_int::MAX as u32) as c_int,
                );
            }
            self.cached_frame = None;
        }

        let mut detect_change: c_int = 0;
        let pts_ms = pts_us / 1_000;
        // SAFETY: `renderer` and `track` are live; returns borrowed linked list valid until next
        // `ass_render_frame` or drop.
        let head = unsafe {
            (self.api.ass_render_frame)(
                self.renderer.as_ptr(),
                self.track.as_ptr(),
                pts_ms,
                &mut detect_change,
            )
        };

        if head.is_null() {
            self.cached_frame = None;
            return None;
        }

        if detect_change == 0 && !size_changed && self.cached_frame.is_some() {
            return self.cached_frame.as_ref();
        }

        let mut layers = Vec::new();
        let mut cursor = head;
        while !cursor.is_null() {
            // SAFETY: Each node in the linked list is owned by `libass` for this render call.
            let img = unsafe { &*cursor };
            if img.w > 0 && img.h > 0 && img.stride >= img.w && !img.bitmap.is_null() {
                let len = (img.stride as usize).saturating_mul(img.h as usize);
                // SAFETY: `bitmap` has at least `stride * h` valid bytes.
                let mask = unsafe { std::slice::from_raw_parts(img.bitmap, len) };
                layers.push(AssAlphaLayer {
                    dst_x: img.dst_x,
                    dst_y: img.dst_y,
                    width: img.w as u32,
                    height: img.h as u32,
                    stride: img.stride as usize,
                    color_rrggbbaa_inv: img.color,
                    alpha_mask: mask,
                });
            }
            cursor = img.next;
        }

        let rect = composite_ass_layers(&layers, width, height);
        self.cached_frame = rect.map(|r| BitmapSubtitleFrame {
            canvas_width: width,
            canvas_height: height,
            start_us: pts_us,
            end_us: pts_us.saturating_add(1),
            rects: vec![r],
        });
        self.cached_frame.as_ref()
    }
}

impl Drop for LibassTrackSession {
    fn drop(&mut self) {
        // SAFETY: Free in reverse initialization order: track -> renderer -> library.
        unsafe {
            (self.api.ass_free_track)(self.track.as_ptr());
            (self.api.ass_renderer_done)(self.renderer.as_ptr());
            (self.api.ass_library_done)(self.library.as_ptr());
        }
    }
}

/// Borrowed single-channel alpha glyph/outline/shadow layer produced by `libass`.
pub(crate) struct AssAlphaLayer<'a> {
    pub dst_x: i32,
    pub dst_y: i32,
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    /// `libass` packed color `0xRRGGBBAA` with inverted alpha (`0 = opaque`, `255 = transparent`).
    pub color_rrggbbaa_inv: u32,
    pub alpha_mask: &'a [u8],
}

/// Composites a slice of `ASS_Image` alpha layers into a single tight premultiplied BGRA8
/// [`BitmapSubtitleRect`] clipped to `(canvas_width, canvas_height)`.
pub(crate) fn composite_ass_layers(
    layers: &[AssAlphaLayer<'_>],
    canvas_width: u32,
    canvas_height: u32,
) -> Option<BitmapSubtitleRect> {
    if layers.is_empty() || canvas_width == 0 || canvas_height == 0 {
        return None;
    }
    let cw = canvas_width as i32;
    let ch = canvas_height as i32;

    let mut min_x = cw;
    let mut min_y = ch;
    let mut max_x = 0i32;
    let mut max_y = 0i32;

    for layer in layers {
        let x0 = layer.dst_x.clamp(0, cw);
        let y0 = layer.dst_y.clamp(0, ch);
        let x1 = layer.dst_x.saturating_add(layer.width as i32).clamp(0, cw);
        let y1 = layer.dst_y.saturating_add(layer.height as i32).clamp(0, ch);
        if x1 > x0 && y1 > y0 {
            min_x = min_x.min(x0);
            min_y = min_y.min(y0);
            max_x = max_x.max(x1);
            max_y = max_y.max(y1);
        }
    }

    if max_x <= min_x || max_y <= min_y {
        return None;
    }

    let out_w = (max_x - min_x) as u32;
    let out_h = (max_y - min_y) as u32;
    let mut pixels = vec![0u8; (out_w as usize) * (out_h as usize) * 4];

    for layer in layers {
        let r = (layer.color_rrggbbaa_inv >> 24) & 0xFF;
        let g = (layer.color_rrggbbaa_inv >> 16) & 0xFF;
        let b = (layer.color_rrggbbaa_inv >> 8) & 0xFF;
        let color_alpha = 255u32.saturating_sub(layer.color_rrggbbaa_inv & 0xFF);
        if color_alpha == 0 {
            continue;
        }

        let x0 = layer.dst_x.max(min_x);
        let y0 = layer.dst_y.max(min_y);
        let x1 = layer.dst_x.saturating_add(layer.width as i32).min(max_x);
        let y1 = layer.dst_y.saturating_add(layer.height as i32).min(max_y);

        for y in y0..y1 {
            let sy = (y - layer.dst_y) as usize;
            let dy = (y - min_y) as usize;
            let src_row = sy * layer.stride;
            let dst_row = dy * (out_w as usize) * 4;
            for x in x0..x1 {
                let sx = (x - layer.dst_x) as usize;
                let mask = u32::from(*layer.alpha_mask.get(src_row + sx).unwrap_or(&0));
                if mask == 0 {
                    continue;
                }
                let src_a = (mask * color_alpha + 127) / 255;
                if src_a == 0 {
                    continue;
                }
                let src_b = (b * src_a + 127) / 255;
                let src_g = (g * src_a + 127) / 255;
                let src_r = (r * src_a + 127) / 255;
                let inv_a = 255 - src_a;

                let di = dst_row + ((x - min_x) as usize) * 4;
                let db = u32::from(pixels[di]);
                let dg = u32::from(pixels[di + 1]);
                let dr = u32::from(pixels[di + 2]);
                let da = u32::from(pixels[di + 3]);

                pixels[di] = (src_b + (db * inv_a + 127) / 255).min(255) as u8;
                pixels[di + 1] = (src_g + (dg * inv_a + 127) / 255).min(255) as u8;
                pixels[di + 2] = (src_r + (dr * inv_a + 127) / 255).min(255) as u8;
                pixels[di + 3] = (src_a + (da * inv_a + 127) / 255).min(255) as u8;
            }
        }
    }

    Some(BitmapSubtitleRect {
        x: min_x,
        y: min_y,
        width: out_w,
        height: out_h,
        pixels_bgra: pixels,
    })
}

fn init_library_and_renderer(
    api: &LibassApi,
) -> Option<(NonNull<ASS_Library>, NonNull<ASS_Renderer>)> {
    // SAFETY: Allocates an isolated `ASS_Library` instance.
    let lib = NonNull::new(unsafe { (api.ass_library_init)() })?;
    // SAFETY: Initializes `ASS_Renderer` bound to `lib`.
    let raw_renderer = unsafe { (api.ass_renderer_init)(lib.as_ptr()) };
    let Some(renderer) = NonNull::new(raw_renderer) else {
        // SAFETY: Clean up `lib` on renderer failure.
        unsafe { (api.ass_library_done)(lib.as_ptr()) };
        return None;
    };
    // SAFETY: Selects native Windows DirectWrite font provider with Segoe UI fallback.
    unsafe {
        (api.ass_set_fonts)(
            renderer.as_ptr(),
            std::ptr::null(),
            c"Segoe UI".as_ptr(),
            ASS_FONTPROVIDER_AUTODETECT,
            std::ptr::null(),
            1,
        );
    }
    Some((lib, renderer))
}

fn candidate_dll_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.to_path_buf());
    }
    if let Ok(custom) = std::env::var("MAKO_LIBASS_DIR") {
        let p = PathBuf::from(custom.trim());
        if !p.as_os_str().is_empty() {
            dirs.push(p);
        }
    }
    if let Ok(ffmpeg_dir) = std::env::var("MAKO_FFMPEG_DIR") {
        let p = PathBuf::from(ffmpeg_dir.trim());
        if !p.as_os_str().is_empty() {
            dirs.push(p);
        }
    }
    dirs
}

fn load_any_libass_dll(search_dirs: &[PathBuf]) -> Option<OwnedModule> {
    for dir in search_dirs {
        for name in LIBASS_DLL_NAMES {
            let candidate = dir.join(name);
            if candidate.is_file()
                && let Some(m) = load_dll_path(&candidate)
            {
                return Some(m);
            }
        }
    }
    for name in LIBASS_DLL_NAMES {
        if let Some(m) = load_dll_path(Path::new(name)) {
            return Some(m);
        }
    }
    None
}

fn load_dll_path(path: &Path) -> Option<OwnedModule> {
    let wide = to_wide_null(&path.to_string_lossy());
    // SAFETY: Valid NUL-terminated UTF-16 DLL path; handle is released in `OwnedModule::drop`.
    let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.ok()?;
    Some(OwnedModule(module))
}

/// # Safety
/// Caller must ensure `T` matches the exact C ABI signature of `name_nul` in `libass`.
unsafe fn load_symbol<T: Copy>(module: HMODULE, name_nul: &'static str) -> Option<T> {
    let _ = std::mem::size_of::<*const c_void>();
    debug_assert_eq!(std::mem::size_of::<T>(), std::mem::size_of::<usize>());
    // SAFETY: `name_nul` is NUL-terminated ASCII; `module` is a live `HMODULE`.
    let proc = unsafe { GetProcAddress(module, PCSTR(name_nul.as_ptr())) }?;
    // SAFETY: Caller guarantees `T` matches the exported C function signature.
    Some(unsafe { std::mem::transmute_copy(&proc) })
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;

    #[test]
    fn ass_image_struct_layout_matches_libass_abi_9_x64() {
        assert_eq!(offset_of!(ASS_Image, w), 0);
        assert_eq!(offset_of!(ASS_Image, h), 4);
        assert_eq!(offset_of!(ASS_Image, stride), 8);
        assert_eq!(offset_of!(ASS_Image, bitmap), 16);
        assert_eq!(offset_of!(ASS_Image, color), 24);
        assert_eq!(offset_of!(ASS_Image, dst_x), 28);
        assert_eq!(offset_of!(ASS_Image, dst_y), 32);
        assert_eq!(offset_of!(ASS_Image, next), 40);
    }

    #[test]
    fn composite_ass_layers_blends_premultiplied_bgra_and_clips_to_canvas() {
        // Layer 1: opaque red (0xFF0000_00 -> inverted alpha 0 = fully opaque) at (10, 10) 4x4.
        let red_mask = [255u8; 16];
        // Layer 2: 50% translucent blue (0x0000FF_80 -> color_alpha = 127) overlapping (12, 10) 4x4.
        let blue_mask = [255u8; 16];
        let layers = [
            AssAlphaLayer {
                dst_x: 10,
                dst_y: 10,
                width: 4,
                height: 4,
                stride: 4,
                color_rrggbbaa_inv: 0xFF00_0000,
                alpha_mask: &red_mask,
            },
            AssAlphaLayer {
                dst_x: 12,
                dst_y: 10,
                width: 4,
                height: 4,
                stride: 4,
                color_rrggbbaa_inv: 0x0000_FF80,
                alpha_mask: &blue_mask,
            },
        ];

        let rect = composite_ass_layers(&layers, 100, 100).expect("composited rect");
        assert!(rect.is_valid());
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (10, 10, 6, 4));

        // Pixel (0, 0) in rect -> pure opaque red in BGRA: [0, 0, 255, 255].
        assert_eq!(&rect.pixels_bgra[0..4], &[0, 0, 255, 255]);
        // Pixel (2, 0) in rect -> 50% blue over opaque red -> B~127, G=0, R~128, A=255.
        let px_mid = &rect.pixels_bgra[2 * 4..3 * 4];
        assert!((px_mid[0] as i32 - 127).abs() <= 1);
        assert_eq!(px_mid[1], 0);
        assert!((px_mid[2] as i32 - 128).abs() <= 1);
        assert_eq!(px_mid[3], 255);
        // Pixel (4, 0) in rect -> 50% premultiplied blue alone -> B~127, G=0, R=0, A~127.
        let px_right = &rect.pixels_bgra[4 * 4..5 * 4];
        assert!((px_right[0] as i32 - 127).abs() <= 1);
        assert_eq!(px_right[2], 0);
        assert!((px_right[3] as i32 - 127).abs() <= 1);
    }
}

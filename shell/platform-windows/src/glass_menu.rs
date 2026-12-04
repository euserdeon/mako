use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shell_core::{DockTheme, ScreenRect};
use tidal_glass::math::{ColorRgb, Spring1D, SpringParams, Vec2, sdf_rounded_squircle_with_grad};
use tidal_glass::tidal_glass::{
    GlassShape, TidalGlass, TidalGlassParams, blend_premul_over, pack_premul_argb,
};
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WAIT_FAILED, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, BitBlt, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DEVMODEW, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, ENUM_CURRENT_SETTINGS,
    EnumDisplaySettingsW, FF_SWISS, FW_NORMAL, GetDC, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_TT_PRECIS,
    ReleaseDC, SRCCOPY, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread,
    GetThreadPriority, INFINITE, SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY,
    THREAD_PRIORITY_ABOVE_NORMAL, TIMER_ALL_ACCESS, WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetMessageW, GetWindowDisplayAffinity, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, LoadCursorW, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostQuitMessage,
    QS_ALLINPUT, RegisterClassExW, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
    SetForegroundWindow, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA,
    UpdateLayeredWindow, WA_INACTIVE, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WDA_EXCLUDEFROMCAPTURE, WINDOW_DISPLAY_AFFINITY, WM_QUIT, WM_RBUTTONDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::dcomp::{DCompContext, DCompWindowSurface};

/// Minimal monochrome SF-Symbol-style vector icon for menu rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlassMenuIcon {
    #[default]
    None,
    Pin,
    Unpin,
    Close,
    Taskbar,
    Autostart,
    Appearance,
    Quit,
}

/// Single entry inside the Tidal Glass popup context menu.
#[derive(Debug, Clone)]
pub enum GlassMenuEntry {
    Item {
        id: u32,
        label: String,
        icon: GlassMenuIcon,
        checked: bool,
        destructive: bool,
    },
    Separator,
}

struct RenderedLabel {
    width: usize,
    height: usize,
    /// Grayscale antialiased alpha mask (`0..=255`) rasterized once via GDI `Segoe UI Variable Text`.
    alpha: Vec<u8>,
}

struct MenuRowLayout {
    entry: GlassMenuEntry,
    y: i32,
    height: i32,
    label_mask: Option<RenderedLabel>,
    icon_mask: Option<RenderedLabel>,
}

struct ThreadPriorityGuard(i32);

impl ThreadPriorityGuard {
    fn boost_above_normal() -> Self {
        // SAFETY: Queries and raises current UI thread priority for jitter-free 120 Hz open morph.
        let prev = unsafe { GetThreadPriority(GetCurrentThread()) };
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
        Self(prev)
    }
}

impl Drop for ThreadPriorityGuard {
    fn drop(&mut self) {
        // SAFETY: Restores original UI thread priority on menu exit.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY(self.0));
        }
    }
}

struct HighResTimer(HANDLE);

impl HighResTimer {
    fn new() -> Option<Self> {
        // SAFETY: Creates a sub-millisecond Windows high-resolution waitable timer freed in `Drop`.
        let h = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok()?;
        if h.is_invalid() {
            None
        } else {
            Some(Self(h))
        }
    }

    fn arm(&self, dur: Duration) -> Option<HANDLE> {
        // Relative due time in negative 100-nanosecond intervals (minimum 100 us).
        let ticks = -((dur.as_nanos() / 100).max(1_000) as i64);
        // SAFETY: Valid timer handle and stack pointer to `i64` due time.
        unsafe { SetWaitableTimer(self.0, &ticks, 0, None, None, false) }
            .ok()
            .map(|()| self.0)
    }
}

impl Drop for HighResTimer {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes handle created by `CreateWaitableTimerExW`.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn primary_refresh_period() -> Duration {
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: Queries primary display current refresh rate (e.g. 60, 120, 144, 240 Hz).
    let hz = if unsafe { EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm) }.as_bool()
        && dm.dmDisplayFrequency >= 30
        && dm.dmDisplayFrequency <= 480
    {
        dm.dmDisplayFrequency as u64
    } else {
        120
    };
    Duration::from_nanos(1_000_000_000 / hz)
}

struct DibSurface {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    width: u32,
    height: u32,
}

impl DibSurface {
    fn new(width: u32, height: u32) -> Option<Self> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: Creates a screen-compatible memory DC owned until `Drop`.
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: Allocates a top-down 32-bit BGRA DIB section owned until `Drop`.
        let Ok(bitmap) =
            (unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0) })
        else {
            let _ = unsafe { DeleteDC(mem_dc) };
            return None;
        };
        if raw_bits.is_null() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                let _ = DeleteDC(mem_dc);
            }
            return None;
        }
        // SAFETY: Selects DIB into `mem_dc`; restored in `Drop`.
        let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };
        Some(Self {
            mem_dc,
            bitmap,
            old_obj,
            bits: raw_bits.cast::<u32>(),
            width: w,
            height: h,
        })
    }

    fn pixels_mut(&mut self) -> &mut [u32] {
        let len = (self.width as usize) * (self.height as usize);
        // SAFETY: `self.bits` covers `width * height` valid `u32` pixels.
        unsafe { std::slice::from_raw_parts_mut(self.bits, len) }
    }

    fn pixels(&self) -> &[u32] {
        let len = (self.width as usize) * (self.height as usize);
        // SAFETY: `self.bits` covers `width * height` valid `u32` pixels.
        unsafe { std::slice::from_raw_parts(self.bits, len) }
    }
}

impl Drop for DibSurface {
    fn drop(&mut self) {
        // SAFETY: Restores previous GDI object and frees DIB + memory DC.
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                }
                let _ = DeleteDC(self.mem_dc);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            }
        }
    }
}

struct OwnedFont(HFONT);

impl OwnedFont {
    fn create_ui_font(pixel_height: i32) -> Option<Self> {
        let h = -pixel_height.max(12);
        // SAFETY: `CreateFontW` returns a GDI font handle freed in `Drop`.
        let font = unsafe {
            CreateFontW(
                h,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                w!("Segoe UI Variable Text"),
            )
        };
        if !font.is_invalid() {
            return Some(Self(font));
        }
        // SAFETY: Fallback to standard `Segoe UI`.
        let fallback = unsafe {
            CreateFontW(
                h,
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_TT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
                w!("Segoe UI"),
            )
        };
        if fallback.is_invalid() {
            None
        } else {
            Some(Self(fallback))
        }
    }
}

impl Drop for OwnedFont {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Frees GDI font created by `CreateFontW`.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0.0));
            }
        }
    }
}

/// Rasterizes a UTF-8 label once into a crisp grayscale antialiased alpha mask (`0..=255`).
fn rasterize_label(font: &OwnedFont, text: &str, row_height: i32) -> Option<RenderedLabel> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return None;
    }

    let tmp_dc = unsafe { CreateCompatibleDC(None) };
    if tmp_dc.is_invalid() {
        return None;
    }
    let old_font = unsafe { SelectObject(tmp_dc, HGDIOBJ(font.0.0)) };
    let mut calc_rc = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: row_height,
    };
    // SAFETY: Measures single-line label extent.
    unsafe {
        let _ = DrawTextW(
            tmp_dc,
            &mut wide,
            &mut calc_rc,
            DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = SelectObject(tmp_dc, old_font);
        let _ = DeleteDC(tmp_dc);
    }

    let w = (calc_rc.right - calc_rc.left + 4).clamp(8, 380) as u32;
    let h = row_height.max(16) as u32;
    let mut dib = DibSurface::new(w, h)?;
    dib.pixels_mut().fill(0);

    // SAFETY: Draws pure white antialiased glyphs onto a black DIB so red channel == exact alpha.
    unsafe {
        let old_f = SelectObject(dib.mem_dc, HGDIOBJ(font.0.0));
        SetBkMode(dib.mem_dc, TRANSPARENT);
        SetTextColor(dib.mem_dc, COLORREF(0x00FF_FFFF));
        let mut draw_rc = RECT {
            left: 1,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        };
        let _ = DrawTextW(
            dib.mem_dc,
            &mut wide,
            &mut draw_rc,
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
        let _ = SelectObject(dib.mem_dc, old_f);
    }

    let alpha: Vec<u8> = dib
        .pixels()
        .iter()
        .map(|&px| ((px >> 16) & 0xFF) as u8)
        .collect();
    Some(RenderedLabel {
        width: w as usize,
        height: h as usize,
        alpha,
    })
}

struct ScopedCaptureExcludeGuard {
    hwnd: HWND,
    previous: WINDOW_DISPLAY_AFFINITY,
}

impl ScopedCaptureExcludeGuard {
    fn new(hwnd: HWND) -> Option<Self> {
        let mut previous = 0;
        // SAFETY: The layered Dock owns this top-level HWND for the duration of the snapshot.
        unsafe {
            GetWindowDisplayAffinity(hwnd, &mut previous).ok()?;
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).ok()?;
        }
        Some(Self { hwnd, previous: WINDOW_DISPLAY_AFFINITY(previous) })
    }
}

impl Drop for ScopedCaptureExcludeGuard {
    fn drop(&mut self) {
        // SAFETY: Restores the affinity read from the same live HWND before the snapshot.
        let _ = unsafe { SetWindowDisplayAffinity(self.hwnd, self.previous) };
    }
}

fn capture_screen_rect_xrgb(rect: ScreenRect) -> Vec<u32> {
    let w = rect.width.max(1) as u32;
    let h = rect.height.max(1) as u32;
    let len = (w as usize) * (h as usize);
    let mut out = vec![0x00_20242C; len];
    let Some(dib) = DibSurface::new(w, h) else {
        return out;
    };
    // SAFETY: Copies the requested screen rectangle into our top-down GDI surface.
    let screen_dc = unsafe { GetDC(None) };
    if screen_dc.is_invalid() {
        return out;
    }
    // SAFETY: `SRCCOPY` without `CAPTUREBLT` captures the DWM-composed desktop cleanly without
    // forcing a slow DWM layered-window GPU readback stall or cursor flicker on menu open!
    let ok = unsafe {
        BitBlt(
            dib.mem_dc,
            0,
            0,
            w as i32,
            h as i32,
            Some(screen_dc),
            rect.x,
            rect.y,
            SRCCOPY,
        )
    }
    .is_ok();
    unsafe {
        let _ = ReleaseDC(None, screen_dc);
    }
    if ok {
        for (dst, &src) in out.iter_mut().zip(dib.pixels().iter()) {
            *dst = src & 0x00FF_FFFF;
        }
    }
    out
}

/// Computes exact concentric macOS Tahoe menu radii (`pill_radius == corner_radius - inset`).
#[inline]
fn concentric_menu_radii(scale: f32) -> (f32, f32, f32) {
    let inset = (6.0 * scale).round();
    let corner_radius = (16.0 * scale).round().clamp(12.0, 32.0);
    let pill_radius = (corner_radius - inset).max(7.0);
    (corner_radius, inset, pill_radius)
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-5)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn menu_glass_params(theme: &DockTheme) -> TidalGlassParams {
    TidalGlassParams {
        blur_radius: theme.pill_blur_radius,
        blur_mask_strength: 1.0,
        ior: 1.56,
        thickness: 30.0,
        bevel_width: theme.pill_bevel_width * 0.5,
        dispersion: 0.0,
        fresnel_strength: theme.pill_specular_intensity * 0.36,
        glare_angle_deg: 0.0,
        glare_intensity: theme.pill_specular_intensity,
        glare_sharpness: 2.8,
        tint_color: ColorRgb::new(theme.tint_rgba[0], theme.tint_rgba[1], theme.tint_rgba[2]),
        tint_opacity: theme.tint_rgba[3],
        saturation: 1.15,
        blob_smoothness: 0.0,
        shadow_opacity: theme.pill_shadow_opacity,
    }
}

enum MenuPresenter {
    DComp {
        surface: DCompWindowSurface,
        pixels: Vec<u32>,
    },
    Layered(DibSurface),
}

#[derive(Default)]
struct MorphTiming {
    start: Option<Instant>,
    eighth: Option<Instant>,
    last: Option<Instant>,
}

impl MorphTiming {
    fn record(&mut self, frame: u32, now: Instant, first: u32) {
        if frame == first {
            self.start = Some(now);
        }
        if frame == first + 7 {
            self.eighth = Some(now);
        }
        self.last = Some(now);
    }

    fn rate(&self, end: Option<Instant>, intervals: u32) -> f64 {
        match (self.start, end) {
            (Some(start), Some(end)) if end > start => intervals as f64 / (end - start).as_secs_f64(),
            _ => 0.0,
        }
    }

    fn first8_fps(&self) -> f64 {
        self.rate(self.eighth, 7)
    }

    fn fps(&self, frames: u32, first: u32) -> f64 {
        self.rate(self.last, frames.saturating_sub(first))
    }
}

struct GlassMenuRuntime {
    hwnd: HWND,
    window_rect: ScreenRect,
    capsule_x: f32,
    capsule_y: f32,
    capsule_w: f32,
    capsule_h: f32,
    corner_radius: f32,
    inset: f32,
    pill_radius: f32,
    scale: f32,
    rows: Vec<MenuRowLayout>,
    check_mask: RenderedLabel,
    hovered_row: Option<usize>,
    pressed_row: Option<usize>,
    /// Pre-blurred live desktop pixels behind the menu (blur computed ONCE, morphed at 120 Hz!).
    backdrop_xrgb: Vec<u32>,
    glass: TidalGlass,
    /// Real liquid open morph springs: organic teardrop pull + surface-tension jelly wobble!
    morph_w: Spring1D,
    morph_h: Spring1D,
    morph_elapsed: f32,
    morph_settled: bool,
    last_tick: Instant,
    /// Real FPS / frame-time telemetry recorded cleanly once on menu dismiss.
    open_prep_us: u64,
    morph_timing: MorphTiming,
    first_timed_frame: u32,
    morph_frames: u32,
    morph_us_sum: u64,
    morph_us_max: u64,
    hover_frames: u32,
    hover_us_sum: u64,
    animating: bool,
    base_glass: Vec<u32>,
    presenter: MenuPresenter,
    selected_id: Option<u32>,
    done: Arc<AtomicBool>,
}

impl GlassMenuRuntime {
    fn hit_row(&self, lx: i32, ly: i32) -> Option<usize> {
        let pad_x = self.inset.round() as i32;
        let left = self.capsule_x.round() as i32 + pad_x;
        let right = (self.capsule_x + self.capsule_w).round() as i32 - pad_x;
        if lx < left || lx >= right {
            return None;
        }
        for (idx, row) in self.rows.iter().enumerate() {
            if matches!(row.entry, GlassMenuEntry::Item { .. })
                && ly >= row.y
                && ly < row.y + row.height
            {
                return Some(idx);
            }
        }
        None
    }

    fn is_inside_capsule(&self, lx: i32, ly: i32) -> bool {
        let fx = lx as f32;
        let fy = ly as f32;
        fx >= self.capsule_x
            && fx <= self.capsule_x + self.capsule_w
            && fy >= self.capsule_y
            && fy <= self.capsule_y + self.capsule_h
    }

    fn set_hovered_row(&mut self, next: Option<usize>) {
        if self.hovered_row != next {
            self.hovered_row = next;
            self.animating = true;
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let selectable: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, r)| matches!(r.entry, GlassMenuEntry::Item { .. }).then_some(i))
            .collect();
        if selectable.is_empty() {
            return;
        }
        let next = match self
            .hovered_row
            .and_then(|cur| selectable.iter().position(|&i| i == cur))
        {
            Some(pos) => {
                let len = selectable.len() as isize;
                let n = (pos as isize + delta).rem_euclid(len) as usize;
                selectable[n]
            }
            None => {
                if delta >= 0 {
                    selectable[0]
                } else {
                    *selectable.last().unwrap()
                }
            }
        };
        self.set_hovered_row(Some(next));
    }

    fn step_and_present(&mut self, frame_period: Option<Duration>) -> bool {
        let now = Instant::now();
        // A triple-buffered swap chain initially has a spare slot. Its first two wakes can
        // be close together, but each submitted frame still represents one display interval.
        let dt = frame_period.unwrap_or(now - self.last_tick).as_secs_f32().clamp(0.002, 0.025);
        self.last_tick = now;

        // Silky, viscous Liquid Glass springs (`zeta ~= 0.86` -> fluid teardrop morph & settle
        // with almost ZERO rubbery jelly bounce; both height AND width move continuously from
        // Frame #1 so the opening never feels frozen or stepped!):
        const MORPH_H_PARAMS: SpringParams = SpringParams {
            stiffness: 540.0,
            damping: 40.0,
        };
        const MORPH_W_PARAMS: SpringParams = SpringParams {
            stiffness: 350.0,
            damping: 33.0,
        };

        let was_morphing = !self.morph_settled;
        let mut moving = false;
        if !self.morph_settled {
            self.morph_elapsed += dt;
            self.morph_h.step(dt, MORPH_H_PARAMS);
            self.morph_w.step(dt, MORPH_W_PARAMS);
            let w_done = (self.morph_w.target - self.morph_w.value).abs() < 0.30
                && self.morph_w.velocity.abs() < 2.5;
            let h_done = (self.morph_h.target - self.morph_h.value).abs() < 0.30
                && self.morph_h.velocity.abs() < 2.5;
            if self.morph_elapsed >= 0.04 && w_done && h_done {
                self.morph_w = Spring1D::new(self.morph_w.target);
                self.morph_h = Spring1D::new(self.morph_h.target);
                self.morph_settled = true;
            } else {
                moving = true;
            }
        }

        let t_render = Instant::now();
        self.render_and_present();
        let frame_us = t_render.elapsed().as_micros() as u64;
        if was_morphing {
            self.morph_frames += 1;
            self.morph_timing.record(self.morph_frames, now, self.first_timed_frame);
            self.morph_us_sum += frame_us;
            self.morph_us_max = self.morph_us_max.max(frame_us);
        } else {
            self.hover_frames += 1;
            self.hover_us_sum += frame_us;
        }

        self.animating = moving;
        moving
    }

    fn log_telemetry(&self) {
        if self.morph_frames < 4 && self.hover_frames < 4 {
            return;
        }
        let morph_fps = self.morph_timing.fps(self.morph_frames, self.first_timed_frame);
        let first8_fps = self.morph_timing.first8_fps();
        let prep_ms = self.open_prep_us as f64 / 1000.0;
        let morph_avg = if self.morph_frames > 0 {
            self.morph_us_sum as f64 / self.morph_frames as f64 / 1000.0
        } else {
            0.0
        };
        let morph_max = self.morph_us_max as f64 / 1000.0;
        let hover_avg = if self.hover_frames > 0 {
            self.hover_us_sum as f64 / self.hover_frames as f64 / 1000.0
        } else {
            0.0
        };
        let Some(local_app) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let mut path = std::path::PathBuf::from(local_app);
        path.push("MakoShell");
        let _ = std::fs::create_dir_all(&path);
        path.push("mako-shell.log");
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let is_dcomp = matches!(self.presenter, MenuPresenter::DComp { .. });
        let line = format!(
            "[{ts}] menu_telemetry: dcomp={is_dcomp} prep={prep_ms:.2}ms first8_fps={first8_fps:.1} morph_fps={morph_fps:.1} morph_avg={morph_avg:.2}ms morph_max={morph_max:.2}ms morph_frames={} hover_frames={} hover_avg={hover_avg:.2}ms\n",
            self.morph_frames, self.hover_frames
        );
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
    }

    /// Renders the opening morph or the settled glass with a flat selection highlight.
    fn render_and_present(&mut self) {
        let w = self.window_rect.width as usize;
        let h = self.window_rect.height as usize;

        let base_bottom = self.capsule_y + self.capsule_h;
        let cx = self.capsule_x + self.capsule_w * 0.5;
        // Render directly into the presenter pixel buffer (DirectComposition GPU or fallback DIB).
        let dst = match &mut self.presenter {
            MenuPresenter::DComp { pixels, .. } => pixels.as_mut_slice(),
            MenuPresenter::Layered(dib) => dib.pixels_mut(),
        };

        let (progress, cur_w, cur_h) = if !self.morph_settled {
            dst.fill(0);

            let start_h = 30.0 * self.scale;
            let progress = ((self.morph_h.value - start_h) / (self.capsule_h - start_h).max(1.0))
                .clamp(0.0, 1.0);
            // Subtle liquid surface-tension coupling (viscous glass, not rubbery Jell-O).
            let w_overshoot = self.morph_w.value - self.capsule_w;
            let cur_w = self
                .morph_w
                .value
                .clamp(30.0 * self.scale, self.capsule_w * 1.04);
            let cur_h = (self.morph_h.value - w_overshoot * 0.14)
                .clamp(24.0 * self.scale, self.capsule_h * 1.04);

            let cy = base_bottom - cur_h * 0.5;
            let max_r = cur_w.min(cur_h) * 0.495;
            let cur_r = (self.corner_radius + (1.0 - progress) * 32.0 * self.scale).min(max_r);

            let morph_energy = (1.0 - progress).clamp(0.0, 1.0);
            {
                let params = self.glass.params_mut();
                params.thickness = 30.0 + 18.0 * morph_energy;
                params.glare_angle_deg = (-36.0 * morph_energy).rem_euclid(360.0);
            }

            let main_drop = GlassShape::rounded(
                Vec2::new(cx, cy),
                Vec2::new(cur_w * 0.5, cur_h * 0.5),
                cur_r,
                4.0,
            );

            // Sculptural `smin_poly` liquid bridge pulling from a base droplet bead and detaching!
            if progress < 0.70 {
                let neck_t = (1.0 - progress / 0.70).clamp(0.0, 1.0);
                let neck_eased = neck_t * neck_t.sqrt();
                self.glass.params_mut().blob_smoothness = 40.0 * self.scale * neck_eased;
                let stem_w = (24.0 * neck_t + 6.0) * self.scale;
                let stem_h = (12.0 * neck_t + 3.0) * self.scale;
                let stem_cy = base_bottom + 11.0 * self.scale * neck_t;
                let stem_drop = GlassShape::rounded(
                    Vec2::new(cx, stem_cy),
                    Vec2::new(stem_w, stem_h),
                    stem_h,
                    2.0,
                );
                self.glass.render_alpha_layer_with_prepared_blur(
                    &self.backdrop_xrgb,
                    dst,
                    w,
                    h,
                    &[main_drop, stem_drop],
                );
            } else {
                self.glass.params_mut().blob_smoothness = 0.0;
                self.glass.render_alpha_layer_with_prepared_blur(
                    &self.backdrop_xrgb,
                    dst,
                    w,
                    h,
                    &[main_drop],
                );
            }

            (progress, cur_w, cur_h)
        } else {
            if self.base_glass.is_empty() {
                // Lazily render & cache the settled glass capsule ONCE when morph finishes
                // (eliminates ~1.5 ms of redundant work before Frame #0 on menu open!).
                dst.fill(0);
                {
                    let gp = self.glass.params_mut();
                    gp.thickness = 30.0;
                    gp.glare_angle_deg = 0.0;
                    gp.blob_smoothness = 0.0;
                }
                let final_shape = GlassShape::rounded(
                    Vec2::new(
                        self.capsule_x + self.capsule_w * 0.5,
                        self.capsule_y + self.capsule_h * 0.5,
                    ),
                    Vec2::new(self.capsule_w * 0.5, self.capsule_h * 0.5),
                    self.corner_radius,
                    4.0,
                );
                self.glass.render_alpha_layer_with_prepared_blur(
                    &self.backdrop_xrgb,
                    dst,
                    w,
                    h,
                    &[final_shape],
                );
                self.base_glass.extend_from_slice(dst);
            } else {
                dst.copy_from_slice(&self.base_glass);
            }
            (1.0, self.capsule_w, self.capsule_h)
        };

        let pill_w = (cur_w - self.inset * 2.0).max(8.0);
        let pill_x = cx - pill_w * 0.5;
        let icon_x_final = self.capsule_x + self.inset + 15.0 * self.scale;
        let text_x_final = self.capsule_x + self.inset + 29.0 * self.scale;
        let check_x_final = self.capsule_x + self.capsule_w - self.inset - 13.0 * self.scale;

        let clip_to_glass = !self.morph_settled;
        let scale_h = (cur_h / self.capsule_h.max(1.0)).clamp(0.15, 1.15);
        let scale_w = (cur_w / self.capsule_w.max(1.0)).clamp(0.25, 1.15);
        let x_spread = if self.morph_settled {
            1.0
        } else {
            0.74 + 0.26 * scale_w
        };

        for (index, row) in self.rows.iter().enumerate() {
            // Normalized distance from bottom of capsule (0.0 = bottom row near Dock, 1.0 = top row).
            let row_mid = row.y as f32 + row.height as f32 * 0.5;
            let dist_from_bottom = (base_bottom - row_mid).max(0.0);
            let from_bottom_t = (dist_from_bottom / self.capsule_h.max(1.0)).clamp(0.0, 1.0);

            let (row_alpha, live_y_f) = if self.morph_settled {
                (1.0_f32, row.y as f32)
            } else {
                let delay = from_bottom_t * 0.18;
                let ra = smoothstep(0.14 + delay, 0.64 + delay, progress);
                // Map row Y proportionally inside the stretching liquid droplet + subtle upward ripple lag!
                let flow_scale = 0.24 + 0.76 * scale_h;
                let mapped_mid = base_bottom - dist_from_bottom * flow_scale;
                let ripple_lag = (1.0 - ra) * (10.0 + 8.0 * from_bottom_t) * self.scale;
                (ra, mapped_mid - row.height as f32 * 0.5 + ripple_lag)
            };
            if row_alpha <= 0.02 {
                continue;
            }
            let live_y = live_y_f.round() as i32;
            let live_text_x = (cx + (text_x_final - cx) * x_spread).round().max(0.0) as usize;
            let text_width = row.label_mask.as_ref().map_or(1, |mask| mask.width);
            let dark_surface = menu_region_is_dark(
                dst,
                (w, h),
                [
                    live_text_x,
                    (live_y + row.height / 3).max(0) as usize,
                    live_text_x + text_width,
                    (live_y + row.height * 2 / 3).max(0) as usize,
                ],
            );

            match &row.entry {
                GlassMenuEntry::Separator => {
                    let sy = live_y + row.height / 2;
                    if sy >= 0 && (sy as usize) < h {
                        let half_sep = (self.capsule_w * 0.5 - 12.0 * self.scale).max(4.0) * x_spread;
                        let sx0 = (cx - half_sep).round().max(0.0) as usize;
                        let sx1 = ((cx + half_sep).round() as usize).min(w);
                        let color = if dark_surface { ColorRgb::WHITE } else { ColorRgb::BLACK };
                        let px = pack_premul_argb(color, 0.16 * row_alpha);
                        let dst_row = &mut dst[sy as usize * w..(sy as usize + 1) * w];
                        for slot in dst_row.iter_mut().take(sx1).skip(sx0) {
                            if !clip_to_glass || (*slot >> 24) >= 190 {
                                *slot = blend_premul_over(*slot, px);
                            }
                        }
                    }
                }
                GlassMenuEntry::Item {
                    checked,
                    destructive,
                    ..
                } => {
                    let highlighted = self.hovered_row == Some(index);
                    let fg_col = if highlighted {
                        let fill = if *destructive { 0xB82B27 } else { 0x0A62CE };
                        draw_flat_highlight(
                            dst,
                            (w, h),
                            [pill_x, live_y_f, pill_w, row.height as f32],
                            self.pill_radius,
                            ColorRgb::from_xrgb(fill),
                            clip_to_glass,
                        );
                        ColorRgb::WHITE
                    } else if *destructive {
                        if dark_surface {
                            ColorRgb::new(1.0, 0.72, 0.68)
                        } else {
                            ColorRgb::new(0.58, 0.09, 0.08)
                        }
                    } else if dark_surface {
                        ColorRgb::new(0.96, 0.97, 1.0)
                    } else {
                        ColorRgb::new(0.07, 0.09, 0.13)
                    };

                    let live_icon_cx = cx + (icon_x_final - cx) * x_spread;
                    let live_check_cx = cx + (check_x_final - cx) * x_spread;

                    if let Some(ref imask) = row.icon_mask {
                        let ix = (live_icon_cx - imask.width as f32 * 0.5).round().max(0.0) as usize;
                        let iy = (live_y_f + (row.height as f32 - imask.height as f32) * 0.5)
                            .round()
                            .max(0.0) as usize;
                        blit_text_mask(
                            dst,
                            w,
                            h,
                            imask,
                            ix,
                            iy,
                            fg_col,
                            0.98 * row_alpha,
                            clip_to_glass,
                        );
                    }

                    if let Some(ref mask) = row.label_mask {
                        let ty = live_y.max(0) as usize;
                        blit_text_mask(
                            dst,
                            w,
                            h,
                            mask,
                            live_text_x,
                            ty,
                            fg_col,
                            0.98 * row_alpha,
                            clip_to_glass,
                        );
                    }

                    if *checked {
                        let ch_x = (live_check_cx - self.check_mask.width as f32 * 0.5)
                            .round()
                            .max(0.0) as usize;
                        let ch_y = (live_y_f
                            + (row.height as f32 - self.check_mask.height as f32) * 0.5)
                            .round()
                            .max(0.0) as usize;
                        blit_text_mask(
                            dst,
                            w,
                            h,
                            &self.check_mask,
                            ch_x,
                            ch_y,
                            fg_col,
                            0.95 * row_alpha,
                            clip_to_glass,
                        );
                    }
                }
            }
        }

        match &mut self.presenter {
            MenuPresenter::DComp { surface, pixels } => {
                // Native GPU Flip-Model DirectComposition present (`sync_interval = 1`, true 120/240 Hz!).
                surface.present_premul_bgra(pixels, w as u32, h as u32, 1);
            }
            MenuPresenter::Layered(dib) => {
                let pt_dst = POINT {
                    x: self.window_rect.x,
                    y: self.window_rect.y,
                };
                let size = SIZE {
                    cx: self.window_rect.width,
                    cy: self.window_rect.height,
                };
                let pt_src = POINT { x: 0, y: 0 };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                // SAFETY: Fallback premultiplied BGRA layered window update when DComp is unavailable.
                let screen_dc = unsafe { GetDC(None) };
                let _ = unsafe {
                    UpdateLayeredWindow(
                        self.hwnd,
                        if screen_dc.is_invalid() {
                            None
                        } else {
                            Some(screen_dc)
                        },
                        Some(&pt_dst),
                        Some(&size),
                        Some(dib.mem_dc),
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    )
                };
                if !screen_dc.is_invalid() {
                    unsafe {
                        let _ = ReleaseDC(None, screen_dc);
                    }
                }
            }
        }
    }
}

/// Shows a true 120 Hz DirectComposition GPU Flip-Model liquid-morphing Tidal Glass context menu
/// matching the Dock's glass material, anchored cleanly above `(anchor_x, anchor_top_y)` with real
/// `smin_poly` droplet unfurling, refractive hover lens, median-luminance contrast, and full OBS/screenshot visibility.
#[allow(clippy::too_many_arguments)]
pub fn show_glass_context_menu(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    entries: &[GlassMenuEntry],
    dcomp_ctx: Option<&DCompContext>,
    dock_to_exclude: Option<HWND>,
) -> Option<u32> {
    if entries.is_empty() {
        return None;
    }
    let (anchor_x, anchor_top_y) = anchor;

    let t_open_start = Instant::now();
    let _prio_guard = ThreadPriorityGuard::boost_above_normal();
    let scale = dpi_scale.clamp(1.0, 2.5);
    let font_px = (14.0 * scale).round() as i32;
    let font = OwnedFont::create_ui_font(font_px)?;

    let (corner_radius, inset_f, pill_radius) = concentric_menu_radii(scale);
    let inset = inset_f as i32;
    let item_h = (28.0 * scale).round() as i32;
    let sep_h = (10.0 * scale).round() as i32;
    let shadow_pad = (26.0 * scale).round() as i32;

    let mut max_label_w = 0i32;
    let mut any_checked = false;
    let mut layouts = Vec::with_capacity(entries.len());
    let mut cur_y = shadow_pad + inset;
    let icon_r = 6.1 * scale;
    for entry in entries {
        match entry {
            GlassMenuEntry::Item {
                label,
                icon,
                checked,
                ..
            } => {
                any_checked |= *checked;
                let mask = rasterize_label(&font, label, item_h);
                if let Some(ref m) = mask {
                    max_label_w = max_label_w.max(m.width as i32);
                }
                let icon_mask = if *icon != GlassMenuIcon::None {
                    Some(rasterize_icon_mask(*icon, icon_r))
                } else {
                    None
                };
                layouts.push(MenuRowLayout {
                    entry: entry.clone(),
                    y: cur_y,
                    height: item_h,
                    label_mask: mask,
                    icon_mask,
                });
                cur_y += item_h;
            }
            GlassMenuEntry::Separator => {
                layouts.push(MenuRowLayout {
                    entry: GlassMenuEntry::Separator,
                    y: cur_y,
                    height: sep_h,
                    label_mask: None,
                    icon_mask: None,
                });
                cur_y += sep_h;
            }
        }
    }
    let check_mask = rasterize_checkmark_mask(4.5 * scale);

    let left_col = inset + (29.0 * scale).round() as i32;
    let right_col = inset
        + if any_checked {
            (26.0 * scale).round() as i32
        } else {
            (16.0 * scale).round() as i32
        };
    let min_capsule_w = (188.0 * scale).round() as i32;
    let capsule_w = (left_col + max_label_w + right_col).max(min_capsule_w);
    let capsule_h = (cur_y - shadow_pad) + inset;
    let win_w = capsule_w + shadow_pad * 2;
    let win_h = capsule_h + shadow_pad * 2;

    // Anchor at a FIXED consistent height above the Dock pill (zero jump on magnified icons!).
    let margin = (8.0 * scale).round() as i32;
    let gap_above_pill = (14.0 * scale).round() as i32;
    let desired_cap_x = anchor_x - capsule_w / 2;
    let desired_cap_y = anchor_top_y - capsule_h - gap_above_pill;
    let cap_x = desired_cap_x.clamp(
        monitor_rect.x + margin,
        (monitor_rect.right() - capsule_w - margin).max(monitor_rect.x + margin),
    );
    let cap_y = desired_cap_y.clamp(
        monitor_rect.y + margin,
        (monitor_rect.bottom() - capsule_h - margin).max(monitor_rect.y + margin),
    );
    let window_rect = ScreenRect::new(cap_x - shadow_pad, cap_y - shadow_pad, win_w, win_h);
    let capsule_x = shadow_pad as f32;
    let capsule_y = shadow_pad as f32;

    // 1. Capture live screen pixels strictly at the exact final destination rect.
    let backdrop_xrgb = {
        let _exclude = dock_to_exclude.and_then(ScopedCaptureExcludeGuard::new);
        capture_screen_rect_xrgb(window_rect)
    };

    // Cache the blurred backdrop for the opening morph and the settled glass.
    let mut glass = TidalGlass::new(menu_glass_params(theme));
    glass.prepare_full_backdrop_blur(&backdrop_xrgb, win_w as usize, win_h as usize);

    // 4. Register and create lightweight DirectComposition GPU Flip-Model popup window
    //    (or fall back to `WS_EX_LAYERED` only on headless/VM systems without D3D11/DComp).
    let hmodule = unsafe { GetModuleHandleW(None) }.ok()?;
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let class_name = w!("MakoShellGlassMenu");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(glass_menu_wnd_proc),
        hInstance: hmodule.into(),
        hCursor: cursor,
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let create_popup = |ex_style| -> Option<HWND> {
        unsafe {
            CreateWindowExW(
                ex_style,
                class_name,
                w!("Mako Context Menu"),
                WS_POPUP,
                window_rect.x,
                window_rect.y,
                window_rect.width,
                window_rect.height,
                None,
                None,
                Some(hmodule.into()),
                None,
            )
        }
        .ok()
    };

    let (hwnd, presenter, dcomp_waitable) = if let Some(ctx) = dcomp_ctx {
        let hwnd = create_popup(WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW)?;
        if let Some(surface) = ctx.create_surface(hwnd, win_w as u32, win_h as u32, true) {
            let wh = surface.waitable_handle();
            let pixels = vec![0u32; (win_w as usize) * (win_h as usize)];
            (hwnd, MenuPresenter::DComp { surface, pixels }, wh)
        } else {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            let hwnd = create_popup(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW)?;
            let Some(dib) = DibSurface::new(win_w as u32, win_h as u32) else {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return None;
            };
            (hwnd, MenuPresenter::Layered(dib), None)
        }
    } else {
        let hwnd = create_popup(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW)?;
        let Some(dib) = DibSurface::new(win_w as u32, win_h as u32) else {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return None;
        };
        (hwnd, MenuPresenter::Layered(dib), None)
    };

    let mut morph_w = Spring1D::new(40.0 * scale);
    morph_w.set_target(capsule_w as f32);
    let mut morph_h = Spring1D::new(30.0 * scale);
    morph_h.velocity = 440.0 * scale;
    morph_h.set_target(capsule_h as f32);

    let done_flag = Arc::new(AtomicBool::new(false));
    let mut runtime = Box::new(GlassMenuRuntime {
        hwnd,
        window_rect,
        capsule_x,
        capsule_y,
        capsule_w: capsule_w as f32,
        capsule_h: capsule_h as f32,
        corner_radius,
        inset: inset_f,
        pill_radius,
        scale,
        rows: layouts,
        check_mask,
        hovered_row: None,
        pressed_row: None,
        backdrop_xrgb,
        glass,
        morph_w,
        morph_h,
        morph_elapsed: 0.0,
        morph_settled: false,
        last_tick: Instant::now(),
        open_prep_us: 0,
        morph_timing: MorphTiming::default(),
        first_timed_frame: if dcomp_waitable.is_some() { 2 } else { 1 },
        morph_frames: 0,
        morph_us_sum: 0,
        morph_us_max: 0,
        hover_frames: 0,
        hover_us_sum: 0,
        animating: true,
        base_glass: Vec::new(),
        presenter,
        selected_id: None,
        done: Arc::clone(&done_flag),
    });

    // DXGI requires one successful wait per present, including the initial hidden frame.
    if let Some(wh) = dcomp_waitable
        && unsafe { WaitForSingleObject(wh, 100) } != WAIT_OBJECT_0
    {
        drop(runtime);
        unsafe { let _ = DestroyWindow(hwnd); }
        return None;
    }
    // Present Frame #0 (initial liquid droplet emerging above the Dock) before ShowWindow.
    runtime.render_and_present();

    let rt_ptr = Box::into_raw(runtime);
    // SAFETY: `rt_ptr` stays exclusively owned by this UI thread until reclaimed via `Box::from_raw`
    // below (`glass_menu_wnd_proc` only borrows it synchronously inside `DispatchMessageW`).
    // NOTE: We intentionally do NOT set `WDA_EXCLUDEFROMCAPTURE` here — backdrop was already
    // captured before `ShowWindow`, so the context menu appears cleanly in OBS and screenshots!
    unsafe {
        let disable_transitions: i32 = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&disable_transitions as *const i32).cast::<c_void>(),
            std::mem::size_of::<i32>() as u32,
        );
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, rt_ptr as isize);
    }

    // SAFETY: Shows topmost popup, grabs foreground + focus + mouse capture for instant outside-click dismiss.
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        let _ = SetCapture(hwnd);
    }

    // DXGI signals queue space. The refresh deadline prevents spare slots from advancing
    // the springs faster than the display. Both waits let the UI dispatch input immediately.
    let frame_period = primary_refresh_period();
    let hr_timer = HighResTimer::new();
    let fixed_step = dcomp_waitable.map(|_| frame_period);

    let mut next_frame_at = if dcomp_waitable.is_some() {
        let now = Instant::now();
        // SAFETY: Single UI thread; no `DispatchMessageW` active right here.
        unsafe {
            let rt_ref = &mut *rt_ptr;
            rt_ref.open_prep_us = t_open_start.elapsed().as_micros() as u64;
            rt_ref.last_tick = now;
        }
        now
    } else {
        let _ = unsafe { DwmFlush() };
        let now = Instant::now();
        unsafe {
            let rt_ref = &mut *rt_ptr;
            rt_ref.open_prep_us = t_open_start.elapsed().as_micros() as u64;
            rt_ref.last_tick = now.checked_sub(frame_period).unwrap_or(now);
            rt_ref.step_and_present(None);
        }
        now + frame_period
    };

    let mut msg = MSG::default();
    let mut frame_slot = false;
    while !done_flag.load(Ordering::Acquire) {
        // SAFETY: Single UI thread; no re-entrant `DispatchMessageW` active on this line.
        let is_animating = unsafe { (*rt_ptr).animating };
        if is_animating {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    unsafe {
                        PostQuitMessage(msg.wParam.0 as i32);
                    }
                    done_flag.store(true, Ordering::Release);
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                if done_flag.load(Ordering::Acquire) {
                    break;
                }
            }
            if done_flag.load(Ordering::Acquire) {
                break;
            }

            let now = Instant::now();
            let wait_for_slot = dcomp_waitable.filter(|_| !frame_slot);
            let wait_handle = wait_for_slot.or_else(|| {
                if now < next_frame_at {
                    hr_timer.as_ref().and_then(|timer| timer.arm(next_frame_at - now))
                } else {
                    None
                }
            });
            if let Some(handle) = wait_handle {
                let handles = [handle];
                // SAFETY: Both queue and timer handles remain valid for this wait.
                let wait = unsafe {
                    MsgWaitForMultipleObjectsEx(
                        Some(&handles),
                        INFINITE,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    )
                };
                if wait == WAIT_FAILED {
                    break;
                }
                if wait == WAIT_OBJECT_0 && wait_for_slot.is_some() {
                    frame_slot = true;
                }
                continue;
            }
            if now < next_frame_at {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }

            frame_slot = false;
            // SAFETY: Single UI thread; exclusive access outside `DispatchMessageW`.
            if unsafe { (*rt_ptr).step_and_present(fixed_step) } {
                next_frame_at += frame_period;
                let after = Instant::now();
                if next_frame_at <= after {
                    next_frame_at = after + frame_period;
                }
            }
        } else {
            let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if ret.0 <= 0 {
                if msg.message == WM_QUIT {
                    unsafe {
                        PostQuitMessage(msg.wParam.0 as i32);
                    }
                }
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            // If input just woke springs from idle, fire Frame #1 immediately on next iteration!
            if unsafe { (*rt_ptr).animating } {
                next_frame_at = Instant::now();
            }
        }
    }

    // SAFETY: Releases capture, detaches `GWLP_USERDATA`, drops DirectComposition/DIB resources
    // cleanly BEFORE destroying the popup HWND so DWM never sees a dangling target.
    unsafe {
        let _ = ReleaseCapture();
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let reclaimed = Box::from_raw(rt_ptr);
        reclaimed.log_telemetry();
        let selected = reclaimed.selected_id;
        drop(reclaimed);
        let _ = DestroyWindow(hwnd);
        selected
    }
}

unsafe extern "system" fn glass_menu_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `raw` points to exclusively-owned `GlassMenuRuntime` on this UI thread.
    let rt = unsafe { &mut *(raw as *mut GlassMenuRuntime) };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = rt.hit_row(lx, ly);
            rt.set_hovered_row(hit);
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !rt.is_inside_capsule(lx, ly) {
                rt.done.store(true, Ordering::Release);
            } else {
                rt.pressed_row = rt.hit_row(lx, ly);
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if let Some(hit) = rt.hit_row(lx, ly) {
                if rt.pressed_row.is_none() || rt.pressed_row == Some(hit) {
                    if let GlassMenuEntry::Item { id, .. } = rt.rows[hit].entry {
                        rt.selected_id = Some(id);
                    }
                    rt.done.store(true, Ordering::Release);
                }
            } else if !rt.is_inside_capsule(lx, ly) {
                rt.done.store(true, Ordering::Release);
            }
            rt.pressed_row = None;
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            let lx = (lparam.0 & 0xFFFF) as i16 as i32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            if !rt.is_inside_capsule(lx, ly) {
                rt.done.store(true, Ordering::Release);
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                rt.done.store(true, Ordering::Release);
            } else if vk == VK_DOWN.0 {
                rt.move_selection(1);
            } else if vk == VK_UP.0 {
                rt.move_selection(-1);
            } else if vk == VK_RETURN.0
                && let Some(idx) = rt.hovered_row
                && let GlassMenuEntry::Item { id, .. } = rt.rows[idx].entry
            {
                rt.selected_id = Some(id);
                rt.done.store(true, Ordering::Release);
            }
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                rt.done.store(true, Ordering::Release);
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS | WM_CANCELMODE | WM_CAPTURECHANGED => {
            rt.done.store(true, Ordering::Release);
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn draw_flat_highlight(
    dst: &mut [u32],
    (w, h): (usize, usize),
    [x, y, rect_w, rect_h]: [f32; 4],
    radius: f32,
    color: ColorRgb,
    clip_to_glass: bool,
) {
    let half = Vec2::new(rect_w * 0.5, rect_h * 0.5);
    let cx = x + half.x;
    let cy = y + half.y;
    let r = radius.min(half.x.min(half.y));
    let x0 = (x - 1.0).floor().max(0.0) as usize;
    let x1 = (x + rect_w + 1.0).ceil().min(w as f32) as usize;
    let y0 = (y - 1.0).floor().max(0.0) as usize;
    let y1 = (y + rect_h + 1.0).ceil().min(h as f32) as usize;
    let solid = 0xFF00_0000 | color.to_xrgb();

    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        let row = &mut dst[py * w..(py + 1) * w];

        for (px, dst_px) in row.iter_mut().enumerate().take(x1).skip(x0) {
            if clip_to_glass && (*dst_px >> 24) < 190 {
                continue;
            }
            let fx = px as f32 + 0.5;
            let (d, _) =
                sdf_rounded_squircle_with_grad(Vec2::new(fx - cx, fy - cy), half, r, 4.0);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov >= 1.0 {
                *dst_px = solid;
            } else if cov > 0.0 {
                *dst_px = blend_premul_over(*dst_px, pack_premul_argb(color, cov));
            }
        }
    }
}

#[inline]
fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = (abx * abx + aby * aby).max(1e-6);
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    ((px - cx) * (px - cx) + (py - cy) * (py - cy)).sqrt()
}

/// Pre-rasterizes an SF-Symbol-style vector icon ONCE into a tiny `u8` alpha mask (~324 bytes)
/// so 120 Hz liquid morph & hover frames blit icons in ~0.004 ms with zero per-frame SDF work!
fn rasterize_icon_mask(icon: GlassMenuIcon, r: f32) -> RenderedLabel {
    let stroke = (r * 0.125).clamp(0.6, 1.15);
    let side = ((r + stroke + 2.0) * 2.0).ceil().max(12.0) as usize;
    let cx = side as f32 * 0.5;
    let cy = side as f32 * 0.5;
    let mut alpha = vec![0u8; side * side];

    for py in 0..side {
        let ly = py as f32 + 0.5 - cy;
        for px in 0..side {
            let lx = px as f32 + 0.5 - cx;
            let d = match icon {
                GlassMenuIcon::None => continue,
                GlassMenuIcon::Pin => {
                    let head = dist_to_segment(lx, ly, -r * 0.10, -r * 0.80, r * 0.80, r * 0.10);
                    let shoulder = dist_to_segment(lx, ly, -r * 0.55, -r * 0.05, r * 0.05, r * 0.55);
                    let side1 = dist_to_segment(lx, ly, 0.0, -r * 0.65, -r * 0.40, -r * 0.12);
                    let side2 = dist_to_segment(lx, ly, r * 0.65, 0.0, r * 0.12, r * 0.40);
                    let needle = dist_to_segment(lx, ly, -r * 0.25, r * 0.25, -r * 0.82, r * 0.82);
                    head.min(shoulder).min(side1).min(side2).min(needle) - stroke
                }
                GlassMenuIcon::Unpin => {
                    let head = dist_to_segment(lx, ly, -r * 0.05, -r * 0.75, r * 0.75, r * 0.05);
                    let needle = dist_to_segment(lx, ly, -r * 0.22, r * 0.22, -r * 0.78, r * 0.78);
                    let slash = dist_to_segment(lx, ly, -r * 0.80, -r * 0.80, r * 0.80, r * 0.80);
                    head.min(needle).min(slash) - stroke
                }
                GlassMenuIcon::Close => {
                    let ring = ((lx * lx + ly * ly).sqrt() - r * 0.86).abs() - stroke;
                    let arm = r * 0.36;
                    let x1_d = dist_to_segment(lx, ly, -arm, -arm, arm, arm) - stroke;
                    let x2_d = dist_to_segment(lx, ly, arm, -arm, -arm, arm) - stroke;
                    ring.min(x1_d).min(x2_d)
                }
                GlassMenuIcon::Taskbar => {
                    let (box_d, _) = sdf_rounded_squircle_with_grad(
                        Vec2::new(lx, ly),
                        Vec2::new(r * 0.94, r * 0.74),
                        r * 0.24,
                        3.0,
                    );
                    let outline = box_d.abs() - stroke;
                    let dock_line =
                        dist_to_segment(lx, ly, -r * 0.56, r * 0.36, r * 0.56, r * 0.36)
                            - stroke * 1.15;
                    outline.min(dock_line)
                }
                GlassMenuIcon::Autostart => {
                    let ring = ((lx * lx + ly * ly).sqrt() - r * 0.86).abs() - stroke;
                    let shaft = dist_to_segment(lx, ly, -r * 0.34, r * 0.34, r * 0.34, -r * 0.34)
                        - stroke;
                    let tip_h = dist_to_segment(lx, ly, -r * 0.08, -r * 0.36, r * 0.36, -r * 0.36)
                        - stroke;
                    let tip_v = dist_to_segment(lx, ly, r * 0.36, -r * 0.36, r * 0.36, r * 0.08)
                        - stroke;
                    ring.min(shaft).min(tip_h).min(tip_v)
                }
                GlassMenuIcon::Appearance => {
                    let dist_c = (lx * lx + ly * ly).sqrt();
                    let ring = (dist_c - r * 0.86).abs() - stroke;
                    let half_fill = (dist_c - (r * 0.86 - stroke * 0.4)).max(lx);
                    ring.min(half_fill)
                }
                GlassMenuIcon::Quit => {
                    let dist_c = (lx * lx + ly * ly).sqrt();
                    let in_gap = ly < -r * 0.25 && lx.abs() < r * 0.42;
                    let ring = if in_gap {
                        f32::INFINITY
                    } else {
                        (dist_c - r * 0.80).abs() - stroke
                    };
                    let stem = dist_to_segment(lx, ly, 0.0, -r * 0.92, 0.0, -r * 0.14) - stroke;
                    ring.min(stem)
                }
            };
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                alpha[py * side + px] = (cov * 255.0 + 0.5) as u8;
            }
        }
    }
    RenderedLabel {
        width: side,
        height: side,
        alpha,
    }
}

fn rasterize_checkmark_mask(size: f32) -> RenderedLabel {
    let stroke = (size * 0.19).clamp(0.8, 1.55);
    let side = ((size + stroke + 2.0) * 2.0).ceil().max(12.0) as usize;
    let cx = side as f32 * 0.5;
    let cy = side as f32 * 0.5 + 0.5;
    let ax = cx - size * 0.72;
    let ay = cy + size * 0.02;
    let bx = cx - size * 0.14;
    let by = cy + size * 0.58;
    let ex = cx + size * 0.78;
    let ey = cy - size * 0.56;
    let mut alpha = vec![0u8; side * side];

    for py in 0..side {
        let fy = py as f32 + 0.5;
        for px in 0..side {
            let fx = px as f32 + 0.5;
            let d1 = dist_to_segment(fx, fy, ax, ay, bx, by);
            let d2 = dist_to_segment(fx, fy, bx, by, ex, ey);
            let d = d1.min(d2) - stroke;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                alpha[py * side + px] = (cov * 255.0 + 0.5) as u8;
            }
        }
    }
    RenderedLabel {
        width: side,
        height: side,
        alpha,
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_text_mask(
    dst: &mut [u32],
    w: usize,
    h: usize,
    mask: &RenderedLabel,
    dst_x: usize,
    dst_y: usize,
    col: ColorRgb,
    opacity: f32,
    clip_to_glass: bool,
) {
    let max_y = (dst_y + mask.height).min(h);
    let max_x = (dst_x + mask.width).min(w);
    if dst_x >= max_x || dst_y >= max_y {
        return;
    }
    let cr = (col.r.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let cg = (col.g.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let cb = (col.b.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    let op = (opacity.clamp(0.0, 1.0) * 256.0 + 0.5) as u32;

    for y in dst_y..max_y {
        let my = y - dst_y;
        let m_row = &mask.alpha[my * mask.width..(my + 1) * mask.width];
        let d_row = &mut dst[y * w..(y + 1) * w];
        for x in dst_x..max_x {
            if clip_to_glass && (d_row[x] >> 24) < 200 {
                continue;
            }
            let a_raw = m_row[x - dst_x] as u32;
            if a_raw == 0 {
                continue;
            }
            let a = ((a_raw * op) >> 8).min(255);
            if a == 0 {
                continue;
            }
            let pr = (cr * a + 127) / 255;
            let pg = (cg * a + 127) / 255;
            let pb = (cb * a + 127) / 255;
            let src = (a << 24) | (pr << 16) | (pg << 8) | pb;
            d_row[x] = blend_premul_over(d_row[x], src);
        }
    }
}

/// Chooses text polarity from the rendered glass directly behind the label.
fn menu_region_is_dark(
    pixels: &[u32],
    (width, height): (usize, usize),
    [left, top, right, bottom]: [usize; 4],
) -> bool {
    let right = right.min(width);
    let bottom = bottom.min(height);
    if left >= right || top >= bottom {
        return true;
    }

    let mut histogram = [0u32; 256];
    let mut samples = 0u32;
    for y in (top..bottom).step_by(2) {
        for &pixel in pixels[y * width + left..y * width + right].iter().step_by(2) {
            let alpha = pixel >> 24;
            if alpha < 190 {
                continue;
            }
            let r = (pixel >> 16) & 255;
            let g = (pixel >> 8) & 255;
            let b = pixel & 255;
            let luma = ((54 * r + 183 * g + 19 * b) / alpha).min(255) as usize;
            histogram[luma] += 1;
            samples += 1;
        }
    }

    let mut cumulative = 0u32;
    for (luma, count) in histogram.into_iter().enumerate() {
        cumulative += count;
        if cumulative > samples / 2 {
            return luma < 128;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hovered_row_has_one_solid_color_over_mixed_backdrops() {
        let (w, h) = (72, 38);
        for color in [0x0A62CE, 0xB82B27] {
            let mut frame = vec![0xFF_102030; w * h];
            frame[19 * w..].fill(0xFF_FFFFFF);
            draw_flat_highlight(
                &mut frame, (w, h), [4.0, 5.0, 64.0, 28.0], 9.0, ColorRgb::from_xrgb(color), false,
            );
            assert_eq!(frame[9 * w + 36], 0xFF00_0000 | color);
            assert_eq!(frame[29 * w + 36], 0xFF00_0000 | color);
            assert_eq!(frame[5 * w + 4], 0xFF_102030);
            assert_eq!(frame[34 * w + 36], 0xFF_FFFFFF);

            frame[9 * w + 36] = 0x60_102030;
            draw_flat_highlight(
                &mut frame, (w, h), [4.0, 5.0, 64.0, 28.0], 9.0, ColorRgb::from_xrgb(color), true,
            );
            assert_eq!(frame[9 * w + 36], 0x60_102030);
        }
    }

    #[test]
    fn text_polarity_follows_a_bright_band_locally_without_recoloring_the_glass() {
        let (width, height) = (80, 64);
        let mut frame = vec![0xFF_202838; width * height];
        frame[28 * width..40 * width].fill(0xFF_F8F8F8);
        let original = frame.clone();
        assert!(menu_region_is_dark(&frame, (width, height), [10, 8, 70, 22]));
        assert!(!menu_region_is_dark(&frame, (width, height), [10, 30, 70, 38]));
        assert_eq!(frame, original);
    }

    #[test]
    fn first_eight_frames_exclude_the_queue_priming_wake() {
        let begin = Instant::now();
        let period = Duration::from_millis(10);
        let mut timing = MorphTiming::default();
        timing.record(1, begin, 2);
        let first_latched = begin + Duration::from_millis(1);
        for frame in 2..=8 {
            timing.record(frame, first_latched + period * (frame - 2), 2);
        }
        assert_eq!(timing.first8_fps(), 0.0);
        timing.record(9, first_latched + period * 7, 2);
        assert!((timing.first8_fps() - 100.0).abs() < 1e-9);
        assert!((timing.fps(9, 2) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn menu_uses_the_dock_tint_saturation_and_blur() {
        for theme in [DockTheme::light(), DockTheme::dark()] {
            let params = menu_glass_params(&theme);
            assert_eq!(params.blur_radius, theme.pill_blur_radius);
            assert!(params.saturation >= 1.0);
            assert_eq!(params.tint_opacity, theme.tint_rgba[3]);
        }
    }

    #[test]
    fn concentric_menu_radii_preserve_exact_concentricity() {
        for scale in [1.0_f32, 1.25, 1.5, 2.0] {
            let (outer_r, inset, inner_r) = concentric_menu_radii(scale);
            assert!((outer_r - inset - inner_r).abs() < 1e-4);
        }
    }
}

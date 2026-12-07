//! Interactive Tidal Glass floating panels & dialogs for the Mako top menu bar.
//!
//! Every panel renders through the exact same `MenuShader` (`menu_glass.hlsl`) + `DCompContext` +
//! `CaptureSource` material as the Dock and context menus, with automatic CPU layered fallback,
//! smooth hover highlights, draggable sliders, keyboard navigation, and seamless top-bar
//! horizontal menu scrubbing.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use shell_core::{
    BatteryStatus, CalendarMonth, ControlCenterState, DockTheme, DockThemeMode, Language,
    LanguagePreference, MenuBarConfig, NetworkKind, NetworkStatus, PowerMode, ScreenRect,
    SpotlightItem, SpotlightItemKind, TopBarItemId, evaluate_calculator_expr,
    format_calendar_heading, format_remaining_time, fuzzy_score, ui_strings,
};
use shell_ui::{AnchorPlacement, compute_menu_origin};
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CALCRECT, DT_CENTER, DT_END_ELLIPSIS,
    DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW,
    FF_SWISS, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, GetDC, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_TT_PRECIS,
    ReleaseDC, SelectObject, SetBkMode, SetTextColor, TRANSPARENT, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetCursorPos, GetMessageW, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW,
    KillTimer, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SW_HIDE, SW_SHOW, SWP_NOMOVE,
    SWP_NOSIZE, SetForegroundWindow, SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TranslateMessage, ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE,
    WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ACTIVATE, WM_CANCELMODE, WM_CHAR, WM_CLOSE,
    WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_QUIT, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::dock_capture::CaptureSource;
use crate::glass_menu::GlassBackdropContext;
use crate::glass_menu::gpu::{MenuMaterial, MenuShader};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_icons::{
    draw_battery_icon, draw_mako_shark_icon, draw_search_icon, draw_wifi_arcs, plot_ink_pixel,
    premul_argb, sd_rounded_box, sd_segment,
};
use crate::menu_bar_window::BarScrubTarget;
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::{
    LocalClockNow, MediaCommand, SystemInfoSnapshot, connect_wifi_network, copy_text_to_clipboard,
    force_terminate_pid, open_shell_target, send_media_command, set_bluetooth_enabled,
    set_dnd_enabled, set_master_mute, set_master_volume, set_monitor_brightness, set_power_mode,
    set_wifi_enabled, trigger_windows_notification_center,
};

/// Result returned by top-bar popover panels (supporting live menu scrubbing & theme/pref updates).
#[derive(Debug, Clone, PartialEq)]
pub enum PanelOutcome {
    Closed,
    ScrubTo(TopBarItemId),
    NavigateHorizontal(i32),
    ThemeChanged(DockThemeMode),
    OpenFinderFolder(String),
    LaunchApp(String),
}

/// Interactive Preferences state edited inside the Liquid Glass Preferences dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct PreferencesDraft {
    pub theme_mode: DockThemeMode,
    pub menu_bar: MenuBarConfig,
    pub replace_taskbar: bool,
    pub autostart: bool,
}

/// Live app entry displayed in the Force Quit modal.
#[derive(Debug, Clone)]
pub struct ForceQuitAppEntry {
    pub app_id: String,
    pub name: String,
    pub pid: u32,
    pub window_count: usize,
}

// ---------------------------------------------------------------------------
// Reusable Panel Drawing Primitives (GDI text + SDF rounded cards/switches/sliders)
// ---------------------------------------------------------------------------

struct PanelFonts {
    mem_dc: HDC,
    regular: HFONT,
    semibold: HFONT,
    bold_title: HFONT,
    small: HFONT,
    large_num: HFONT,
    scratch_bmp: HBITMAP,
    scratch_old: HGDIOBJ,
    scratch_bits: *mut u32,
    scratch_w: usize,
    scratch_h: usize,
}

impl PanelFonts {
    fn new(scale: f32) -> Self {
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        let mk = |dip: f32, weight: i32| {
            let h = -((dip * scale).round() as i32).max(10);
            let f = unsafe {
                CreateFontW(
                    h,
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    DEFAULT_PITCH.0 as u32 | FF_SWISS.0 as u32,
                    w!("Segoe UI Variable Text"),
                )
            };
            if !f.is_invalid() {
                f
            } else {
                unsafe {
                    CreateFontW(
                        h,
                        0,
                        0,
                        0,
                        weight,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET,
                        OUT_TT_PRECIS,
                        CLIP_DEFAULT_PRECIS,
                        ANTIALIASED_QUALITY,
                        DEFAULT_PITCH.0 as u32 | FF_SWISS.0 as u32,
                        w!("Segoe UI"),
                    )
                }
            }
        };
        Self {
            mem_dc,
            regular: mk(13.0, FW_NORMAL.0 as i32),
            semibold: mk(13.5, FW_SEMIBOLD.0 as i32),
            bold_title: mk(16.0, FW_BOLD.0 as i32),
            small: mk(11.5, FW_NORMAL.0 as i32),
            large_num: mk(22.0, FW_SEMIBOLD.0 as i32),
            scratch_bmp: HBITMAP::default(),
            scratch_old: HGDIOBJ::default(),
            scratch_bits: std::ptr::null_mut(),
            scratch_w: 0,
            scratch_h: 0,
        }
    }

    fn ensure_scratch(&mut self, min_w: usize, min_h: usize) -> bool {
        if self.mem_dc.is_invalid() {
            return false;
        }
        if !self.scratch_bits.is_null() && self.scratch_w >= min_w && self.scratch_h >= min_h {
            return true;
        }
        let next_w = min_w.max(self.scratch_w).max(512);
        let next_h = min_h.max(self.scratch_h).max(64);
        if !self.scratch_bmp.is_invalid() {
            unsafe {
                if !self.scratch_old.is_invalid() {
                    let _ = SelectObject(self.mem_dc, self.scratch_old);
                }
                let _ = DeleteObject(HGDIOBJ(self.scratch_bmp.0));
            }
            self.scratch_bmp = HBITMAP::default();
            self.scratch_old = HGDIOBJ::default();
            self.scratch_bits = std::ptr::null_mut();
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: next_w as i32,
                biHeight: -(next_h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        let Ok(bmp) = (unsafe {
            CreateDIBSection(Some(self.mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0)
        }) else {
            return false;
        };
        if raw_bits.is_null() {
            let _ = unsafe { DeleteObject(HGDIOBJ(bmp.0)) };
            return false;
        }
        let old = unsafe { SelectObject(self.mem_dc, HGDIOBJ(bmp.0)) };
        self.scratch_bmp = bmp;
        self.scratch_old = old;
        self.scratch_bits = raw_bits.cast::<u32>();
        self.scratch_w = next_w;
        self.scratch_h = next_h;
        true
    }
}

impl Drop for PanelFonts {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() && !self.scratch_old.is_invalid() {
                let _ = SelectObject(self.mem_dc, self.scratch_old);
            }
            if !self.scratch_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.scratch_bmp.0));
            }
            for f in [
                self.regular,
                self.semibold,
                self.bold_title,
                self.small,
                self.large_num,
            ] {
                if !f.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(f.0));
                }
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum FontRole {
    Regular,
    Semibold,
    Title,
    Small,
    LargeNum,
}

#[derive(Clone, Copy)]
enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
struct UiRect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl UiRect {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
    fn cx(&self) -> f32 {
        self.x + self.w * 0.5
    }
    fn cy(&self) -> f32 {
        self.y + self.h * 0.5
    }
    fn right(&self) -> f32 {
        self.x + self.w
    }
    fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

struct PanelCanvas<'a> {
    buf: &'a mut [u32],
    w: usize,
    h: usize,
    ox: f32,
    oy: f32,
    scale: f32,
    dark: bool,
    fonts: &'a mut PanelFonts,
}

impl<'a> PanelCanvas<'a> {
    fn text_rgb(&self) -> (u8, u8, u8) {
        if self.dark { (245, 248, 255) } else { (20, 24, 32) }
    }

    fn muted_rgb(&self) -> (u8, u8, u8) {
        if self.dark { (182, 192, 208) } else { (88, 96, 112) }
    }

    fn card_rgb(&self) -> (u8, u8, u8) {
        (255, 255, 255)
    }

    fn card_alpha(&self) -> f32 {
        if self.dark { 0.085 } else { 0.42 }
    }

    fn hover_alpha(&self) -> f32 {
        if self.dark { 0.14 } else { 0.10 }
    }

    fn hover_rgb(&self) -> (u8, u8, u8) {
        if self.dark { (255, 255, 255) } else { (16, 22, 34) }
    }

    fn accent_rgb(&self) -> (u8, u8, u8) {
        (10, 132, 255) // Apple/Mako vivid blue
    }

    fn destructive_rgb(&self) -> (u8, u8, u8) {
        (255, 69, 58)
    }

    fn fill_rounded_rect(&mut self, r: UiRect, radius: f32, rgb: (u8, u8, u8), alpha: f32) {
        let cx = self.ox + r.cx();
        let cy = self.oy + r.cy();
        let hw = r.w * 0.5;
        let hh = r.h * 0.5;
        let rad = radius.min(hw).min(hh);
        let min_x = ((cx - hw).floor() as i32 - 1).max(0);
        let max_x = ((cx + hw).ceil() as i32 + 1).min(self.w as i32 - 1);
        let min_y = ((cy - hh).floor() as i32 - 1).max(0);
        let max_y = ((cy + hh).ceil() as i32 + 1).min(self.h as i32 - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = sd_rounded_box(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy, hw, hh, rad);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, alpha);
                }
            }
        }
    }

    fn stroke_rounded_rect(
        &mut self,
        r: UiRect,
        radius: f32,
        thickness: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let cx = self.ox + r.cx();
        let cy = self.oy + r.cy();
        let hw = r.w * 0.5;
        let hh = r.h * 0.5;
        let rad = radius.min(hw).min(hh);
        let min_x = ((cx - hw - thickness).floor() as i32 - 1).max(0);
        let max_x = ((cx + hw + thickness).ceil() as i32 + 1).min(self.w as i32 - 1);
        let min_y = ((cy - hh - thickness).floor() as i32 - 1).max(0);
        let max_y = ((cy + hh + thickness).ceil() as i32 + 1).min(self.h as i32 - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = sd_rounded_box(px as f32 + 0.5 - cx, py as f32 + 0.5 - cy, hw, hh, rad)
                    .abs()
                    - thickness * 0.5;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, alpha);
                }
            }
        }
    }

    fn draw_card(&mut self, r: UiRect, radius: f32, hovered: bool) {
        let mut a = self.card_alpha();
        if hovered {
            a = (a + 0.08).min(0.62);
        }
        self.fill_rounded_rect(r, radius, self.card_rgb(), a);
        let border_a = if self.dark { 0.14 } else { 0.22 };
        let border_rgb = if self.dark { (255, 255, 255) } else { (140, 152, 174) };
        self.stroke_rounded_rect(r, radius, 1.0 * self.scale, border_rgb, border_a);
    }

    fn draw_divider(&mut self, x0: f32, x1: f32, y: f32) {
        let py = (self.oy + y).round() as i32;
        if py < 0 || py >= self.h as i32 {
            return;
        }
        let ix0 = (self.ox + x0).round().max(0.0) as i32;
        let ix1 = (self.ox + x1).round().min(self.w as f32 - 1.0) as i32;
        let rgb = if self.dark { (255, 255, 255) } else { (20, 26, 38) };
        let alpha = if self.dark { 0.13 } else { 0.11 };
        for px in ix0..=ix1 {
            plot_ink_pixel(self.buf, self.w, self.h, px, py, 1.0, rgb, alpha);
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, rgb: (u8, u8, u8), alpha: f32) {
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let min_x = ((gx - radius).floor() as i32 - 1).max(0);
        let max_x = ((gx + radius).ceil() as i32 + 1).min(self.w as i32 - 1);
        let min_y = ((gy - radius).floor() as i32 - 1).max(0);
        let max_y = ((gy + radius).ceil() as i32 + 1).min(self.h as i32 - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = (px as f32 + 0.5 - gx).hypot(py as f32 + 0.5 - gy) - radius;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, alpha);
                }
            }
        }
    }

    fn draw_toggle_switch(&mut self, r: UiRect, on: bool) {
        let radius = r.h * 0.5;
        let track_rgb = if on {
            self.accent_rgb()
        } else if self.dark {
            (120, 128, 144)
        } else {
            (168, 176, 190)
        };
        self.fill_rounded_rect(r, radius, track_rgb, if on { 0.96 } else { 0.52 });
        let pad = 2.0 * self.scale;
        let knob_r = (r.h * 0.5 - pad).max(3.0);
        let knob_cx = if on {
            r.right() - pad - knob_r
        } else {
            r.x + pad + knob_r
        };
        self.fill_circle(knob_cx, r.cy(), knob_r, (255, 255, 255), 0.98);
    }

    fn draw_slider(&mut self, track: UiRect, value_0_100: u8, active: bool) {
        let r = track.h * 0.5;
        let bg_rgb = if self.dark { (255, 255, 255) } else { (16, 22, 34) };
        self.fill_rounded_rect(track, r, bg_rgb, if self.dark { 0.16 } else { 0.12 });
        let frac = (f32::from(value_0_100.min(100)) / 100.0).clamp(0.0, 1.0);
        let fill_w = (track.w * frac).max(track.h);
        if active {
            let fill_rgb = if self.dark { (245, 248, 255) } else { (255, 255, 255) };
            let fill_r = UiRect::new(track.x, track.y, fill_w.min(track.w), track.h);
            self.fill_rounded_rect(fill_r, r, fill_rgb, 0.92);
            self.stroke_rounded_rect(track, r, 1.0 * self.scale, bg_rgb, 0.18);
            let knob_r = (track.h * 0.5 - 1.2 * self.scale).max(4.0);
            let knob_x = (track.x + fill_w - knob_r - 1.2 * self.scale)
                .clamp(track.x + knob_r + 1.0, track.right() - knob_r - 1.0);
            self.fill_circle(knob_x, track.cy(), knob_r, (255, 255, 255), 1.0);
        }
    }

    fn draw_text(
        &mut self,
        text: &str,
        rect: UiRect,
        role: FontRole,
        align: TextAlign,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        if text.is_empty() || self.fonts.mem_dc.is_invalid() {
            return;
        }
        let font = match role {
            FontRole::Regular => self.fonts.regular,
            FontRole::Semibold => self.fonts.semibold,
            FontRole::Title => self.fonts.bold_title,
            FontRole::Small => self.fonts.small,
            FontRole::LargeNum => self.fonts.large_num,
        };
        let rw = rect.w.ceil().max(4.0) as usize;
        let rh = rect.h.ceil().max(12.0) as usize;
        if !self.fonts.ensure_scratch(rw, rh) {
            return;
        }
        let sw = self.fonts.scratch_w;
        let old_f = unsafe { SelectObject(self.fonts.mem_dc, HGDIOBJ(font.0)) };
        let slice = unsafe {
            std::slice::from_raw_parts_mut(self.fonts.scratch_bits, sw * self.fonts.scratch_h)
        };
        for row in 0..rh {
            slice[row * sw..row * sw + rw].fill(0);
        }

        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT {
            left: 0,
            top: 0,
            right: rw as i32,
            bottom: rh as i32,
        };
        let align_flag = match align {
            TextAlign::Left => DT_LEFT,
            TextAlign::Center => DT_CENTER,
            TextAlign::Right => DT_RIGHT,
        };
        unsafe {
            SetBkMode(self.fonts.mem_dc, TRANSPARENT);
            SetTextColor(self.fonts.mem_dc, COLORREF(0x00FF_FFFF));
            let _ = DrawTextW(
                self.fonts.mem_dc,
                &mut wide,
                &mut rc,
                align_flag | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
            let _ = SelectObject(self.fonts.mem_dc, old_f);
        }

        let dst_x0 = (self.ox + rect.x).round() as i32;
        let dst_y0 = (self.oy + rect.y).round() as i32;
        for row in 0..rh {
            let dy = dst_y0 + row as i32;
            if dy < 0 || dy >= self.h as i32 {
                continue;
            }
            let row_slice = &slice[row * sw..row * sw + rw];
            for (col, &px_val) in row_slice.iter().enumerate() {
                let cov_u8 = ((px_val >> 16) & 0xFF)
                    .max((px_val >> 8) & 0xFF)
                    .max(px_val & 0xFF) as u8;
                if cov_u8 == 0 {
                    continue;
                }
                let cov = f32::from(cov_u8) / 255.0;
                plot_ink_pixel(
                    self.buf,
                    self.w,
                    self.h,
                    dst_x0 + col as i32,
                    dy,
                    cov,
                    rgb,
                    alpha,
                );
            }
        }
    }

    fn measure_text_w(&self, text: &str, role: FontRole) -> f32 {
        if text.is_empty() || self.fonts.mem_dc.is_invalid() {
            return 0.0;
        }
        let font = match role {
            FontRole::Regular => self.fonts.regular,
            FontRole::Semibold => self.fonts.semibold,
            FontRole::Title => self.fonts.bold_title,
            FontRole::Small => self.fonts.small,
            FontRole::LargeNum => self.fonts.large_num,
        };
        let old = unsafe { SelectObject(self.fonts.mem_dc, HGDIOBJ(font.0)) };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT::default();
        unsafe {
            DrawTextW(
                self.fonts.mem_dc,
                &mut wide,
                &mut rc,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = SelectObject(self.fonts.mem_dc, old);
        }
        (rc.right - rc.left) as f32
    }

    fn draw_media_glyph(&mut self, cx: f32, cy: f32, kind: MediaCommand, playing: bool, rgb: (u8, u8, u8)) {
        let s = self.scale;
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let r = 6.0 * s;
        let min_x = (gx - r - 2.0).floor() as i32;
        let max_x = (gx + r + 2.0).ceil() as i32;
        let min_y = (gy - r - 2.0).floor() as i32;
        let max_y = (gy + r + 2.0).ceil() as i32;
        for py in min_y.max(0)..=max_y.min(self.h as i32 - 1) {
            for px in min_x.max(0)..=max_x.min(self.w as i32 - 1) {
                let lx = (px as f32 + 0.5 - gx) / s;
                let ly = (py as f32 + 0.5 - gy) / s;
                let cov = match kind {
                    MediaCommand::PlayPause if playing => {
                        let b1 = sd_rounded_box(lx + 2.2, ly, 1.3, 4.5, 0.5);
                        let b2 = sd_rounded_box(lx - 2.2, ly, 1.3, 4.5, 0.5);
                        (0.5 - b1.min(b2) * s).clamp(0.0, 1.0)
                    }
                    MediaCommand::PlayPause => {
                        // Right-pointing play triangle
                        if (-3.0..=4.5).contains(&lx) && ly.abs() <= (4.5 - lx) * 0.62 {
                            1.0
                        } else {
                            0.0
                        }
                    }
                    MediaCommand::Next => {
                        let bar = sd_rounded_box(lx - 4.0, ly, 0.9, 4.0, 0.4);
                        let tri: f32 = if (-4.2..=2.4).contains(&lx) && ly.abs() <= (2.4 - lx) * 0.58 {
                            1.0
                        } else {
                            0.0
                        };
                        tri.max((0.5 - bar * s).clamp(0.0, 1.0))
                    }
                    MediaCommand::Previous => {
                        let bar = sd_rounded_box(lx + 4.0, ly, 0.9, 4.0, 0.4);
                        let tri: f32 = if (-2.4..=4.2).contains(&lx) && ly.abs() <= (lx + 2.4) * 0.58 {
                            1.0
                        } else {
                            0.0
                        };
                        tri.max((0.5 - bar * s).clamp(0.0, 1.0))
                    }
                };
                if cov > 0.01 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, 0.95);
                }
            }
        }
    }

    fn draw_sun_glyph(&mut self, cx: f32, cy: f32, rgb: (u8, u8, u8)) {
        let s = self.scale;
        self.fill_circle(cx, cy, 3.0 * s, rgb, 0.92);
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        for i in 0..8 {
            let ang = i as f32 * std::f32::consts::FRAC_PI_4;
            let (si, co) = ang.sin_cos();
            let ax = gx + co * 4.5 * s;
            let ay = gy + si * 4.5 * s;
            let bx = gx + co * 6.4 * s;
            let by = gy + si * 6.4 * s;
            let min_x = ax.min(bx).floor() as i32 - 2;
            let max_x = ax.max(bx).ceil() as i32 + 2;
            let min_y = ay.min(by).floor() as i32 - 2;
            let max_y = ay.max(by).ceil() as i32 + 2;
            for py in min_y.max(0)..=max_y.min(self.h as i32 - 1) {
                for px in min_x.max(0)..=max_x.min(self.w as i32 - 1) {
                    let d = sd_segment(px as f32 + 0.5, py as f32 + 0.5, ax, ay, bx, by) - 0.75 * s;
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.01 {
                        plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, 0.90);
                    }
                }
            }
        }
    }

    fn draw_speaker_glyph(&mut self, cx: f32, cy: f32, muted: bool, rgb: (u8, u8, u8)) {
        let s = self.scale;
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let min_x = (gx - 7.5 * s).floor() as i32;
        let max_x = (gx + 7.5 * s).ceil() as i32;
        let min_y = (gy - 6.5 * s).floor() as i32;
        let max_y = (gy + 6.5 * s).ceil() as i32;
        for py in min_y.max(0)..=max_y.min(self.h as i32 - 1) {
            for px in min_x.max(0)..=max_x.min(self.w as i32 - 1) {
                let lx = (px as f32 + 0.5 - gx) / s;
                let ly = (py as f32 + 0.5 - gy) / s;
                let body = sd_rounded_box(lx + 3.2, ly, 1.6, 2.2, 0.4);
                let cone: f32 = if (-2.2..=1.2).contains(&lx) && ly.abs() <= 2.0 + (lx + 2.2) * 0.85 {
                    1.0
                } else {
                    0.0
                };
                let mut cov = cone.max((0.5 - body * s).clamp(0.0, 1.0));
                if muted {
                    let sl = sd_segment(lx, ly, -4.5, -4.5, 5.0, 5.0) - 0.8;
                    cov = cov.max((0.5 - sl * s).clamp(0.0, 1.0));
                } else if lx > 1.5 {
                    let dist = (lx - 0.5).hypot(ly);
                    let w1 = (dist - 3.2).abs() - 0.65;
                    let w2 = (dist - 5.4).abs() - 0.65;
                    if ly.abs() < lx * 0.95 {
                        cov = cov.max((0.5 - w1.min(w2) * s).clamp(0.0, 1.0));
                    }
                }
                if cov > 0.01 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, 0.92);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Generic Modal Tidal Glass Panel Runner
// ---------------------------------------------------------------------------

trait GlassPanelController {
    fn size_dip(&self) -> (f32, f32);
    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>);
    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction;
    fn on_drag(&mut self, _lx: f32, _ly: f32) -> bool {
        false
    }
    fn on_drag_end(&mut self) {}
    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
    fn on_char(&mut self, _ch: char) -> bool {
        false
    }
    fn on_timer(&mut self) -> bool {
        false
    }
    fn wants_timer_ms(&self) -> Option<u32> {
        None
    }
    fn supports_scrub(&self) -> bool {
        true
    }
}

enum PanelAction {
    None,
    Redraw,
    Close(PanelOutcome),
}

enum PanelPresenter {
    Shader {
        shader: Box<MenuShader>,
        pixels: Vec<u32>,
    },
    Layered {
        mem_dc: HDC,
        bitmap: HBITMAP,
        old_obj: HGDIOBJ,
        bits: *mut u32,
        pixels: Vec<u32>,
    },
}

impl Drop for PanelPresenter {
    fn drop(&mut self) {
        if let Self::Layered {
            mem_dc,
            bitmap,
            old_obj,
            ..
        } = self
        {
            unsafe {
                if !mem_dc.is_invalid() {
                    if !old_obj.is_invalid() {
                        let _ = SelectObject(*mem_dc, *old_obj);
                    }
                    let _ = DeleteDC(*mem_dc);
                }
                if !bitmap.is_invalid() {
                    let _ = DeleteObject(HGDIOBJ(bitmap.0));
                }
            }
        }
    }
}

struct PanelRuntime<'a> {
    hwnd: HWND,
    win_rect: ScreenRect,
    cap_x: f32,
    cap_y: f32,
    cap_w: f32,
    cap_h: f32,
    corner_r: f32,
    scale: f32,
    theme: DockTheme,
    palette: MenuPalette,
    fonts: PanelFonts,
    presenter: PanelPresenter,
    controller: &'a mut dyn GlassPanelController,
    scrub_targets: &'a [BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    hover_pt: Option<(f32, f32)>,
    last_hover_render: Instant,
    dragging: bool,
    outcome: PanelOutcome,
    done: Arc<AtomicBool>,
    opened_at: Instant,
}

impl PanelRuntime<'_> {
    fn render_and_present(&mut self) {
        let w = self.win_rect.width as usize;
        let h = self.win_rect.height as usize;
        let is_shader = matches!(self.presenter, PanelPresenter::Shader { .. });
        let dst = match &mut self.presenter {
            PanelPresenter::Shader { pixels, .. } | PanelPresenter::Layered { pixels, .. } => {
                pixels.as_mut_slice()
            }
        };
        dst.fill(0);

        if !is_shader {
            // Draw translucent glass card directly for CPU fallback.
            let dark = self.theme.mode.is_dark();
            let card_rgb = if dark { (28, 32, 42) } else { (246, 249, 254) };
            let card_a = if dark { 0.90 } else { 0.92 };
            let cx = self.cap_x + self.cap_w * 0.5;
            let cy = self.cap_y + self.cap_h * 0.5;
            for py in 0..h {
                for px in 0..w {
                    let d = sd_rounded_box(
                        px as f32 + 0.5 - cx,
                        py as f32 + 0.5 - cy,
                        self.cap_w * 0.5,
                        self.cap_h * 0.5,
                        self.corner_r,
                    );
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 0.005 {
                        dst[py * w + px] = premul_argb(
                            card_rgb.0,
                            card_rgb.1,
                            card_rgb.2,
                            (cov * card_a * 255.0) as u8,
                        );
                    }
                }
            }
        }

        {
            let mut canvas = PanelCanvas {
                buf: dst,
                w,
                h,
                ox: self.cap_x,
                oy: self.cap_y,
                scale: self.scale,
                dark: self.theme.mode.is_dark(),
                fonts: &mut self.fonts,
            };
            self.controller.draw(&mut canvas, self.hover_pt);
        }

        let body = GlassShape::rounded(
            Vec2::new(self.cap_x + self.cap_w * 0.5, self.cap_y + self.cap_h * 0.5),
            Vec2::new(self.cap_w * 0.5, self.cap_h * 0.5),
            self.corner_r,
            4.0,
        );

        match &mut self.presenter {
            PanelPresenter::Shader { shader, pixels } => {
                let material = MenuMaterial::new(
                    body,
                    [0.0; 4],
                    [1.0, 1.0, 0.0, 1.0],
                    [0.0; 4],
                    [0.0; 4],
                    [0.0, 0.0],
                    self.scale,
                    &self.theme,
                    &self.palette,
                );
                let _ = shader.present(Some(pixels.as_slice()), material, false);
            }
            PanelPresenter::Layered {
                mem_dc,
                bits,
                pixels,
                ..
            } => {
                let len = w * h;
                let dst_dib = unsafe { std::slice::from_raw_parts_mut(*bits, len) };
                dst_dib.copy_from_slice(&pixels[..len]);
                let pt_src = POINT { x: 0, y: 0 };
                let pt_dst = POINT {
                    x: self.win_rect.x,
                    y: self.win_rect.y,
                };
                let size = SIZE {
                    cx: self.win_rect.width,
                    cy: self.win_rect.height,
                };
                let blend = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let screen_dc = unsafe { GetDC(None) };
                let _ = unsafe {
                    UpdateLayeredWindow(
                        self.hwnd,
                        Some(screen_dc),
                        Some(&pt_dst),
                        Some(&size),
                        Some(*mem_dc),
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    )
                };
                let _ = unsafe { ReleaseDC(None, screen_dc) };
            }
        }
    }

    fn inside_card(&self, lx: f32, ly: f32) -> bool {
        lx >= 0.0 && lx <= self.cap_w && ly >= 0.0 && ly <= self.cap_h
    }
}

static PANEL_CLASS_REG: OnceLock<()> = OnceLock::new();
const PANEL_TIMER_ID: usize = 99;

fn ensure_panel_class() {
    PANEL_CLASS_REG.get_or_init(|| {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(panel_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: w!("MakoShellGlassPanel"),
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };
    });
}

unsafe extern "system" fn panel_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let rt = unsafe { &mut *(raw as *mut PanelRuntime<'_>) };

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME => {
            if let PanelPresenter::Shader { shader, .. } = &mut rt.presenter {
                let _ = shader.present_backdrop();
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == PANEL_TIMER_ID {
                // Also poll cursor for scrub when hovering back onto the top menu bar!
                if rt.controller.supports_scrub() && !rt.scrub_targets.is_empty() && !rt.dragging {
                    let mut pt = POINT::default();
                    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                        for target in rt.scrub_targets {
                            if target.screen_rect.contains(pt.x, pt.y)
                                && rt.scrub_current != Some(target.item_id)
                            {
                                rt.outcome = PanelOutcome::ScrubTo(target.item_id);
                                rt.done.store(true, Ordering::Release);
                                return LRESULT(0);
                            }
                        }
                    }
                }
                if rt.controller.on_timer() {
                    rt.render_and_present();
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let lx = x - rt.cap_x;
            let ly = y - rt.cap_y;
            if rt.dragging {
                if rt.last_hover_render.elapsed() >= Duration::from_millis(8)
                    && rt.controller.on_drag(lx, ly)
                {
                    rt.last_hover_render = Instant::now();
                    rt.render_and_present();
                }
                return LRESULT(0);
            }
            let next_hover = rt.inside_card(lx, ly).then_some((lx, ly));
            if next_hover != rt.hover_pt
                && (next_hover.is_none()
                    || rt.last_hover_render.elapsed() >= Duration::from_millis(16))
            {
                rt.hover_pt = next_hover;
                rt.last_hover_render = Instant::now();
                rt.render_and_present();
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let lx = x - rt.cap_x;
            let ly = y - rt.cap_y;
            if !rt.inside_card(lx, ly) {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
                return LRESULT(0);
            }
            rt.dragging = true;
            match rt.controller.on_click(lx, ly) {
                PanelAction::None => {}
                PanelAction::Redraw => rt.render_and_present(),
                PanelAction::Close(outcome) => {
                    rt.outcome = outcome;
                    rt.done.store(true, Ordering::Release);
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if rt.dragging {
                rt.dragging = false;
                rt.controller.on_drag_end();
                rt.render_and_present();
            }
            return LRESULT(0);
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if rt.controller.supports_scrub()
                && !rt.scrub_targets.is_empty()
                && (vk == VK_LEFT.0 || vk == VK_RIGHT.0)
            {
                let delta = if vk == VK_LEFT.0 { -1 } else { 1 };
                match rt.controller.on_key(vk) {
                    PanelAction::None => {
                        rt.outcome = PanelOutcome::NavigateHorizontal(delta);
                        rt.done.store(true, Ordering::Release);
                    }
                    PanelAction::Redraw => rt.render_and_present(),
                    PanelAction::Close(o) => {
                        rt.outcome = o;
                        rt.done.store(true, Ordering::Release);
                    }
                }
                return LRESULT(0);
            }
            match rt.controller.on_key(vk) {
                PanelAction::None => {}
                PanelAction::Redraw => rt.render_and_present(),
                PanelAction::Close(o) => {
                    rt.outcome = o;
                    rt.done.store(true, Ordering::Release);
                }
            }
            return LRESULT(0);
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32)
                && rt.controller.on_char(ch)
            {
                rt.render_and_present();
            }
            return LRESULT(0);
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE
                && rt.opened_at.elapsed() >= Duration::from_millis(80)
            {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS | WM_CANCELMODE | WM_CLOSE => {
            if rt.opened_at.elapsed() >= Duration::from_millis(80) || msg == WM_CLOSE {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
            }
            return LRESULT(0);
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

#[allow(clippy::too_many_arguments)]
fn run_glass_panel(
    anchor: (i32, i32),
    placement: AnchorPlacement,
    centered_in_monitor: bool,
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    controller: &mut dyn GlassPanelController,
) -> PanelOutcome {
    ensure_panel_class();
    let scale = dpi_scale.clamp(1.0, 2.5);
    let (dip_w, dip_h) = controller.size_dip();
    let cap_w = (dip_w * scale).round() as i32;
    let cap_h = (dip_h * scale).round() as i32;
    let shadow_pad = (28.0 * scale).round() as i32;
    let margin = (8.0 * scale).round() as i32;
    let gap = (4.0 * scale).round() as i32;

    let (cap_screen_x, cap_screen_y) = if centered_in_monitor {
        (
            monitor_rect.x + (monitor_rect.width - cap_w) / 2,
            monitor_rect.y + ((monitor_rect.height as f32) * 0.22).round() as i32,
        )
    } else {
        let (ox, oy, _) =
            compute_menu_origin(anchor, (cap_w, cap_h), monitor_rect, placement, margin, gap);
        (ox, oy)
    };

    let win_w = cap_w + shadow_pad * 2;
    let win_h = cap_h + shadow_pad * 2;
    let win_rect = ScreenRect::new(cap_screen_x - shadow_pad, cap_screen_y - shadow_pad, win_w, win_h);
    let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let pixels_len = (win_w as usize) * (win_h as usize);

    // Prefer GPU `MenuShader` (exact same glass as Dock & menus) with automatic CPU fallback.
    let mut presenter_opt: Option<(HWND, PanelPresenter)> = None;
    if let Some(ctx) = backdrop.dcomp_ctx
        && let Ok(hwnd) = unsafe {
            CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("MakoShellGlassPanel"),
                w!("Mako Glass Panel"),
                WS_POPUP,
                win_rect.x,
                win_rect.y,
                win_rect.width,
                win_rect.height,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
    {
        let uses_dwm = backdrop
            .capture_source
            .is_some_and(CaptureSource::uses_dwm_visual);
        let excluded = if uses_dwm {
            let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
            set_excluded_from_live_preview(hwnd, true)
        } else {
            unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
        };
        if excluded
            && let Ok(shader) = MenuShader::new(ctx, hwnd, win_rect, backdrop.capture_source)
        {
            if let Some(wh) = shader.waitable_handle() {
                let _ = unsafe { WaitForSingleObject(wh, 100) };
            }
            presenter_opt = Some((
                hwnd,
                PanelPresenter::Shader {
                    shader: Box::new(shader),
                    pixels: vec![0u32; pixels_len],
                },
            ));
        } else {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
    }

    let (hwnd, presenter) = if let Some(p) = presenter_opt {
        p
    } else {
        let Ok(hwnd) = (unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("MakoShellGlassPanel"),
                w!("Mako Glass Panel"),
                WS_POPUP,
                win_rect.x,
                win_rect.y,
                win_rect.width,
                win_rect.height,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }) else {
            return PanelOutcome::Closed;
        };
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: win_w,
                biHeight: -win_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut raw_bits: *mut c_void = std::ptr::null_mut();
        let Ok(bitmap) = (unsafe {
            CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0)
        }) else {
            unsafe {
                let _ = DeleteDC(mem_dc);
                let _ = DestroyWindow(hwnd);
            }
            return PanelOutcome::Closed;
        };
        let old_obj = unsafe { SelectObject(mem_dc, HGDIOBJ(bitmap.0)) };
        (
            hwnd,
            PanelPresenter::Layered {
                mem_dc,
                bitmap,
                old_obj,
                bits: raw_bits.cast::<u32>(),
                pixels: vec![0u32; pixels_len],
            },
        )
    };

    let disable: i32 = 1;
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disable).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    };

    let done = Arc::new(AtomicBool::new(false));
    let palette = MenuPalette::for_theme(theme.mode);
    let corner_r = (16.0 * scale).round();
    let timer_ms = controller
        .wants_timer_ms()
        .or_else(|| (controller.supports_scrub() && !scrub_targets.is_empty()).then_some(45));

    let mut runtime = PanelRuntime {
        hwnd,
        win_rect,
        cap_x: shadow_pad as f32,
        cap_y: shadow_pad as f32,
        cap_w: cap_w as f32,
        cap_h: cap_h as f32,
        corner_r,
        scale,
        theme: theme.clone(),
        palette,
        fonts: PanelFonts::new(scale),
        presenter,
        controller,
        scrub_targets,
        scrub_current,
        hover_pt: None,
        last_hover_render: Instant::now(),
        dragging: false,
        outcome: PanelOutcome::Closed,
        done: Arc::clone(&done),
        opened_at: Instant::now(),
    };

    runtime.render_and_present();

    let rt_ptr: *mut PanelRuntime<'_> = &mut runtime;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, rt_ptr as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        if let Some(ms) = timer_ms {
            let _ = SetTimer(Some(hwnd), PANEL_TIMER_ID, ms, None);
        }
    }

    let mut msg = MSG::default();
    while !done.load(Ordering::Acquire) {
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            if msg.message == WM_QUIT {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
            }
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let outcome = runtime.outcome.clone();
    unsafe {
        let _ = KillTimer(Some(hwnd), PANEL_TIMER_ID);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    drop(runtime);
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
    outcome
}

// ===========================================================================
// 1. Battery Panel
// ===========================================================================

struct BatteryPanel {
    status: BatteryStatus,
    lang: Language,
    mode_rects: [(UiRect, PowerMode); 3],
}

impl BatteryPanel {
    fn new(status: BatteryStatus, lang: Language) -> Self {
        Self {
            status,
            lang,
            mode_rects: [
                (UiRect::new(0.0, 0.0, 0.0, 0.0), PowerMode::PowerSaver),
                (UiRect::new(0.0, 0.0, 0.0, 0.0), PowerMode::Balanced),
                (UiRect::new(0.0, 0.0, 0.0, 0.0), PowerMode::HighPerformance),
            ],
        }
    }
}

impl GlassPanelController for BatteryPanel {
    fn size_dip(&self) -> (f32, f32) {
        (286.0, 178.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 16.0 * s;
        let inner_w = 286.0 * s - pad * 2.0;

        // Title + Big Percentage
        c.draw_text(
            str_tbl.battery_title,
            UiRect::new(pad, pad, inner_w * 0.6, 22.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );
        let pct_str = format!("{}%", self.status.percent);
        c.draw_text(
            &pct_str,
            UiRect::new(pad + inner_w * 0.5, pad - 4.0 * s, inner_w * 0.5, 28.0 * s),
            FontRole::LargeNum,
            TextAlign::Right,
            c.text_rgb(),
            0.98,
        );

        // Battery visual + source / remaining time
        let source_text = if self.status.ac_online {
            str_tbl.power_source_ac
        } else {
            str_tbl.power_source_battery
        };
        c.draw_text(
            source_text,
            UiRect::new(pad, pad + 32.0 * s, inner_w - 36.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.92,
        );

        let detail = if self.status.charging {
            str_tbl.charging.to_string()
        } else if self.status.ac_online && self.status.percent >= 99 {
            str_tbl.fully_charged.to_string()
        } else if let Some(secs) = self.status.remaining_secs {
            format!("{} {}", format_remaining_time(secs), str_tbl.remaining_suffix)
        } else {
            str_tbl.calculating_time.to_string()
        };
        c.draw_text(
            &detail,
            UiRect::new(pad, pad + 51.0 * s, inner_w - 36.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );

        draw_battery_icon(
            c.buf,
            c.w,
            c.h,
            c.ox + pad + inner_w - 26.0 * s,
            c.oy + pad + 40.0 * s,
            s,
            self.status,
            c.text_rgb(),
            0.95,
            0.0,
        );

        c.draw_divider(pad, pad + inner_w, pad + 78.0 * s);

        // Power Mode Section
        c.draw_text(
            str_tbl.power_mode_label,
            UiRect::new(pad, pad + 88.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.92,
        );

        let modes = [
            (PowerMode::PowerSaver, str_tbl.power_saver),
            (PowerMode::Balanced, str_tbl.power_balanced),
            (PowerMode::HighPerformance, str_tbl.power_performance),
        ];
        let gap = 6.0 * s;
        let btn_w = (inner_w - gap * 2.0) / 3.0;
        let btn_y = pad + 112.0 * s;
        let btn_h = 34.0 * s;
        for (idx, (mode, label)) in modes.iter().enumerate() {
            let r = UiRect::new(pad + idx as f32 * (btn_w + gap), btn_y, btn_w, btn_h);
            self.mode_rects[idx] = (r, *mode);
            let active = self.status.power_mode == *mode;
            let hovered = hover_pt.is_some_and(|(hx, hy)| r.contains(hx, hy));
            if active {
                c.fill_rounded_rect(r, 9.0 * s, c.accent_rgb(), 0.92);
                c.draw_text(label, r, FontRole::Small, TextAlign::Center, (255, 255, 255), 0.98);
            } else {
                c.draw_card(r, 9.0 * s, hovered);
                c.draw_text(label, r, FontRole::Small, TextAlign::Center, c.text_rgb(), 0.94);
            }
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        for (rect, mode) in self.mode_rects {
            if rect.contains(lx, ly) {
                self.status.power_mode = mode;
                set_power_mode(mode);
                return PanelAction::Redraw;
            }
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_battery_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    status: BatteryStatus,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = BatteryPanel::new(status, lang);
    run_glass_panel(
        anchor,
        AnchorPlacement::BelowRight,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        scrub_targets,
        scrub_current,
        &mut panel,
    )
}

// ===========================================================================
// 2. Wi-Fi / Network Panel
// ===========================================================================

struct NetworkPanel {
    status: NetworkStatus,
    lang: Language,
    toggle_rect: UiRect,
    net_rects: Vec<(UiRect, String)>,
    settings_rect: UiRect,
}

impl NetworkPanel {
    fn new(status: NetworkStatus, lang: Language) -> Self {
        Self {
            status,
            lang,
            toggle_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            net_rects: Vec::new(),
            settings_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
        }
    }
}

impl GlassPanelController for NetworkPanel {
    fn size_dip(&self) -> (f32, f32) {
        let rows = self.status.available_networks.len().clamp(1, 6) as f32;
        (300.0, 128.0 + rows * 32.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 14.0 * s;
        let inner_w = 300.0 * s - pad * 2.0;

        // Header + Wi-Fi Toggle Switch
        c.draw_text(
            str_tbl.wifi_title,
            UiRect::new(pad, pad, inner_w - 50.0 * s, 22.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );
        let sw = UiRect::new(pad + inner_w - 38.0 * s, pad + 1.0 * s, 38.0 * s, 21.0 * s);
        self.toggle_rect = sw;
        c.draw_toggle_switch(sw, self.status.wifi_enabled);

        // Current connection summary line
        let summary = match &self.status.kind {
            NetworkKind::Wifi { ssid, signal_pct } => {
                format!("{ssid}  •  {signal_pct}%")
            }
            NetworkKind::Ethernet => str_tbl.ethernet_connected.to_string(),
            NetworkKind::Disconnected => {
                if self.status.wifi_enabled {
                    str_tbl.disconnected.to_string()
                } else {
                    str_tbl.wifi_off.to_string()
                }
            }
        };
        c.draw_text(
            &summary,
            UiRect::new(pad, pad + 26.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );

        c.draw_divider(pad, pad + inner_w, pad + 50.0 * s);

        c.draw_text(
            str_tbl.available_networks,
            UiRect::new(pad, pad + 57.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );

        self.net_rects.clear();
        let mut y = pad + 78.0 * s;
        if self.status.available_networks.is_empty() {
            c.draw_text(
                str_tbl.no_networks_found,
                UiRect::new(pad, y, inner_w, 28.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.78,
            );
            y += 32.0 * s;
        } else {
            for net in self.status.available_networks.iter().take(6) {
                let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 30.0 * s);
                self.net_rects.push((row, net.ssid.clone()));
                let hovered = hover_pt.is_some_and(|(hx, hy)| row.contains(hx, hy));
                if hovered {
                    c.fill_rounded_rect(row, 8.0 * s, c.hover_rgb(), c.hover_alpha());
                }
                let badge_cx = row.x + 15.0 * s;
                let badge_cy = row.cy();
                c.fill_circle(
                    badge_cx,
                    badge_cy,
                    11.0 * s,
                    if net.connected { c.accent_rgb() } else { c.hover_rgb() },
                    if net.connected { 0.92 } else { 0.14 },
                );
                draw_wifi_arcs(
                    c.buf,
                    c.w,
                    c.h,
                    c.ox + badge_cx,
                    c.oy + badge_cy,
                    s * 0.68,
                    net.signal_pct,
                    false,
                    if net.connected { (255, 255, 255) } else { c.text_rgb() },
                    0.96,
                    0.0,
                );
                c.draw_text(
                    &net.ssid,
                    UiRect::new(row.x + 34.0 * s, row.y, row.w - 72.0 * s, row.h),
                    if net.connected { FontRole::Semibold } else { FontRole::Regular },
                    TextAlign::Left,
                    c.text_rgb(),
                    0.96,
                );
                let right_tag = if net.connected {
                    "✓".to_string()
                } else if net.secured {
                    format!("• {}%", net.signal_pct)
                } else {
                    format!("{}%", net.signal_pct)
                };
                c.draw_text(
                    &right_tag,
                    UiRect::new(row.right() - 42.0 * s, row.y, 34.0 * s, row.h),
                    FontRole::Small,
                    TextAlign::Right,
                    if net.connected { c.accent_rgb() } else { c.muted_rgb() },
                    0.94,
                );
                y += 32.0 * s;
            }
        }

        c.draw_divider(pad, pad + inner_w, y + 4.0 * s);
        let srect = UiRect::new(pad - 4.0 * s, y + 10.0 * s, inner_w + 8.0 * s, 28.0 * s);
        self.settings_rect = srect;
        if hover_pt.is_some_and(|(hx, hy)| srect.contains(hx, hy)) {
            c.fill_rounded_rect(srect, 8.0 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_text(
            str_tbl.network_settings,
            UiRect::new(srect.x + 8.0 * s, srect.y, srect.w - 16.0 * s, srect.h),
            FontRole::Regular,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.toggle_rect.contains(lx, ly) {
            self.status.wifi_enabled = !self.status.wifi_enabled;
            set_wifi_enabled(self.status.wifi_enabled);
            return PanelAction::Redraw;
        }
        for (r, ssid) in &self.net_rects {
            if r.contains(lx, ly) {
                connect_wifi_network(ssid);
                return PanelAction::Close(PanelOutcome::Closed);
            }
        }
        if self.settings_rect.contains(lx, ly) {
            open_shell_target("ms-settings:network-wifi");
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_network_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    status: NetworkStatus,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = NetworkPanel::new(status, lang);
    run_glass_panel(
        anchor,
        AnchorPlacement::BelowRight,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        scrub_targets,
        scrub_current,
        &mut panel,
    )
}

// ===========================================================================
// 3. Control Center Modular Liquid Glass Panel
// ===========================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragSlider {
    None,
    Brightness,
    Volume,
}

struct ControlCenterPanel {
    state: ControlCenterState,
    theme_mode: DockThemeMode,
    hmon_raw: isize,
    lang: Language,
    dragging_slider: DragSlider,
    tile_wifi: UiRect,
    tile_bt: UiRect,
    tile_dnd: UiRect,
    tile_theme: UiRect,
    bright_track: UiRect,
    vol_track: UiRect,
    mute_btn: UiRect,
    sound_settings_rect: UiRect,
    media_prev: UiRect,
    media_play: UiRect,
    media_next: UiRect,
}

impl ControlCenterPanel {
    fn new(state: ControlCenterState, theme_mode: DockThemeMode, hmon_raw: isize, lang: Language) -> Self {
        let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
        Self {
            state,
            theme_mode,
            hmon_raw,
            lang,
            dragging_slider: DragSlider::None,
            tile_wifi: zero,
            tile_bt: zero,
            tile_dnd: zero,
            tile_theme: zero,
            bright_track: zero,
            vol_track: zero,
            mute_btn: zero,
            sound_settings_rect: zero,
            media_prev: zero,
            media_play: zero,
            media_next: zero,
        }
    }

    fn apply_slider_at(&mut self, lx: f32) -> bool {
        match self.dragging_slider {
            DragSlider::Brightness => {
                if self.state.brightness.is_some() && self.bright_track.w > 1.0 {
                    let pct = (((lx - self.bright_track.x) / self.bright_track.w).clamp(0.0, 1.0)
                        * 100.0)
                        .round() as u8;
                    if self.state.brightness != Some(pct) {
                        self.state.brightness = Some(pct);
                        set_monitor_brightness(self.hmon_raw, pct);
                        return true;
                    }
                }
            }
            DragSlider::Volume => {
                if self.vol_track.w > 1.0 {
                    let pct = (((lx - self.vol_track.x) / self.vol_track.w).clamp(0.0, 1.0) * 100.0)
                        .round() as u8;
                    if self.state.volume != pct || self.state.muted {
                        self.state.volume = pct;
                        self.state.muted = pct == 0;
                        set_master_volume(pct);
                        return true;
                    }
                }
            }
            DragSlider::None => {}
        }
        false
    }
}

impl GlassPanelController for ControlCenterPanel {
    fn size_dip(&self) -> (f32, f32) {
        (332.0, 398.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 12.0 * s;
        let gap = 9.0 * s;
        let inner_w = 332.0 * s - pad * 2.0;
        let tile_w = (inner_w - gap) * 0.5;
        let tile_h = 54.0 * s;

        // 1. 2x2 Quick Toggle Tiles (Wi-Fi, Bluetooth, Focus/DND, Appearance)
        self.tile_wifi = UiRect::new(pad, pad, tile_w, tile_h);
        self.tile_bt = UiRect::new(pad + tile_w + gap, pad, tile_w, tile_h);
        self.tile_dnd = UiRect::new(pad, pad + tile_h + gap, tile_w, tile_h);
        self.tile_theme = UiRect::new(pad + tile_w + gap, pad + tile_h + gap, tile_w, tile_h);

        let theme_sub = match self.theme_mode {
            DockThemeMode::Light => str_tbl.theme_light,
            DockThemeMode::Dark => str_tbl.theme_dark,
            DockThemeMode::DynamicLight => str_tbl.theme_dynamic_light,
            DockThemeMode::DynamicDark => str_tbl.theme_dynamic_dark,
        };
        let bt_sub = if self.state.bluetooth_enabled {
            str_tbl.on_label
        } else {
            str_tbl.off_label
        };
        let dnd_sub = if self.state.dnd_enabled {
            str_tbl.dnd_on
        } else {
            str_tbl.dnd_off
        };

        let draw_tile = |c: &mut PanelCanvas<'_>,
                         rect: UiRect,
                         title: &str,
                         sub: &str,
                         active: bool,
                         badge_rgb: (u8, u8, u8),
                         glyph: &str| {
            let hov = hover_pt.is_some_and(|(hx, hy)| rect.contains(hx, hy));
            c.draw_card(rect, 13.0 * s, hov);
            let bcx = rect.x + 22.0 * s;
            let bcy = rect.cy();
            c.fill_circle(
                bcx,
                bcy,
                14.0 * s,
                if active { badge_rgb } else { c.hover_rgb() },
                if active { 0.94 } else { 0.16 },
            );
            c.draw_text(
                glyph,
                UiRect::new(bcx - 12.0 * s, bcy - 10.0 * s, 24.0 * s, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Center,
                if active { (255, 255, 255) } else { c.text_rgb() },
                0.96,
            );
            c.draw_text(
                title,
                UiRect::new(rect.x + 42.0 * s, rect.y + 9.0 * s, rect.w - 48.0 * s, 18.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                c.text_rgb(),
                0.96,
            );
            c.draw_text(
                sub,
                UiRect::new(rect.x + 42.0 * s, rect.y + 27.0 * s, rect.w - 48.0 * s, 16.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.88,
            );
        };

        draw_tile(c, self.tile_wifi, str_tbl.wifi_title, &self.state.wifi_label, self.state.wifi_enabled, c.accent_rgb(), "⌁");
        draw_tile(c, self.tile_bt, str_tbl.bluetooth, bt_sub, self.state.bluetooth_enabled, c.accent_rgb(), "B");
        draw_tile(c, self.tile_dnd, str_tbl.focus_dnd, dnd_sub, self.state.dnd_enabled, (124, 92, 255), "☾");
        draw_tile(c, self.tile_theme, str_tbl.appearance, theme_sub, self.theme_mode.is_dark(), (94, 92, 230), "◐");

        // 2. Display Brightness Slider Card
        let bright_card = UiRect::new(pad, self.tile_dnd.bottom() + gap, inner_w, 60.0 * s);
        c.draw_card(bright_card, 13.0 * s, false);
        c.draw_text(
            str_tbl.display_brightness,
            UiRect::new(bright_card.x + 12.0 * s, bright_card.y + 7.0 * s, inner_w - 64.0 * s, 18.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );
        self.bright_track = UiRect::new(
            bright_card.x + 36.0 * s,
            bright_card.y + 30.0 * s,
            bright_card.w - 48.0 * s,
            20.0 * s,
        );
        if let Some(b_pct) = self.state.brightness {
            c.draw_text(
                &format!("{b_pct}%"),
                UiRect::new(bright_card.right() - 52.0 * s, bright_card.y + 7.0 * s, 40.0 * s, 18.0 * s),
                FontRole::Small,
                TextAlign::Right,
                c.muted_rgb(),
                0.90,
            );
            c.draw_sun_glyph(bright_card.x + 20.0 * s, self.bright_track.cy(), c.text_rgb());
            c.draw_slider(self.bright_track, b_pct, true);
        } else {
            c.draw_sun_glyph(bright_card.x + 20.0 * s, self.bright_track.cy(), c.muted_rgb());
            c.draw_text(
                str_tbl.brightness_unavailable,
                UiRect::new(bright_card.x + 36.0 * s, bright_card.y + 30.0 * s, bright_card.w - 48.0 * s, 20.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.80,
            );
        }

        // 3. Sound Volume Slider + Output Device Card
        let vol_card = UiRect::new(pad, bright_card.bottom() + gap, inner_w, 84.0 * s);
        c.draw_card(vol_card, 13.0 * s, false);
        c.draw_text(
            str_tbl.sound_volume,
            UiRect::new(vol_card.x + 12.0 * s, vol_card.y + 7.0 * s, inner_w - 80.0 * s, 18.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );
        let vol_label = if self.state.muted {
            str_tbl.muted_label.to_string()
        } else {
            format!("{}%", self.state.volume)
        };
        c.draw_text(
            &vol_label,
            UiRect::new(vol_card.right() - 80.0 * s, vol_card.y + 7.0 * s, 68.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Right,
            c.muted_rgb(),
            0.90,
        );

        self.mute_btn = UiRect::new(vol_card.x + 8.0 * s, vol_card.y + 27.0 * s, 24.0 * s, 24.0 * s);
        c.draw_speaker_glyph(self.mute_btn.cx(), self.mute_btn.cy(), self.state.muted, c.text_rgb());

        self.vol_track = UiRect::new(
            vol_card.x + 36.0 * s,
            vol_card.y + 29.0 * s,
            vol_card.w - 48.0 * s,
            20.0 * s,
        );
        c.draw_slider(
            self.vol_track,
            if self.state.muted { 0 } else { self.state.volume },
            true,
        );

        let dev_name = self
            .state
            .audio_devices
            .iter()
            .find(|d| d.is_default)
            .or_else(|| self.state.audio_devices.first())
            .map(|d| d.name.as_str())
            .unwrap_or(str_tbl.sound_settings);
        self.sound_settings_rect = UiRect::new(vol_card.x + 8.0 * s, vol_card.y + 56.0 * s, vol_card.w - 16.0 * s, 22.0 * s);
        if hover_pt.is_some_and(|(hx, hy)| self.sound_settings_rect.contains(hx, hy)) {
            c.fill_rounded_rect(self.sound_settings_rect, 6.0 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_text(
            &format!("{}: {dev_name}", str_tbl.output_device),
            UiRect::new(
                self.sound_settings_rect.x + 4.0 * s,
                self.sound_settings_rect.y,
                self.sound_settings_rect.w - 8.0 * s,
                self.sound_settings_rect.h,
            ),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );

        // 4. Compact Now Playing Media Card
        let media_card = UiRect::new(pad, vol_card.bottom() + gap, inner_w, 82.0 * s);
        c.draw_card(media_card, 13.0 * s, false);
        let title = if self.state.media.active && !self.state.media.title.is_empty() {
            self.state.media.title.as_str()
        } else {
            str_tbl.nothing_playing
        };
        let artist = if self.state.media.active && !self.state.media.artist.is_empty() {
            self.state.media.artist.as_str()
        } else {
            str_tbl.now_playing
        };
        // Album art rounded emblem badge
        let art_r = UiRect::new(media_card.x + 12.0 * s, media_card.y + 14.0 * s, 44.0 * s, 44.0 * s);
        c.fill_rounded_rect(art_r, 10.0 * s, c.accent_rgb(), if self.state.media.active { 0.80 } else { 0.28 });
        c.draw_text("♪", art_r, FontRole::Title, TextAlign::Center, (255, 255, 255), 0.96);

        c.draw_text(
            title,
            UiRect::new(art_r.right() + 10.0 * s, media_card.y + 12.0 * s, media_card.w - 76.0 * s, 19.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );
        c.draw_text(
            artist,
            UiRect::new(art_r.right() + 10.0 * s, media_card.y + 30.0 * s, media_card.w - 76.0 * s, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );

        let btn_y = media_card.y + 50.0 * s;
        let btn_s = 26.0 * s;
        self.media_prev = UiRect::new(art_r.right() + 14.0 * s, btn_y, btn_s, btn_s);
        self.media_play = UiRect::new(self.media_prev.right() + 14.0 * s, btn_y, btn_s, btn_s);
        self.media_next = UiRect::new(self.media_play.right() + 14.0 * s, btn_y, btn_s, btn_s);

        for (r, cmd) in [
            (self.media_prev, MediaCommand::Previous),
            (self.media_play, MediaCommand::PlayPause),
            (self.media_next, MediaCommand::Next),
        ] {
            if hover_pt.is_some_and(|(hx, hy)| r.contains(hx, hy)) {
                c.fill_circle(r.cx(), r.cy(), 13.0 * s, c.hover_rgb(), c.hover_alpha());
            }
            c.draw_media_glyph(r.cx(), r.cy(), cmd, self.state.media.playing, c.text_rgb());
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.tile_wifi.contains(lx, ly) {
            self.state.wifi_enabled = !self.state.wifi_enabled;
            set_wifi_enabled(self.state.wifi_enabled);
            return PanelAction::Redraw;
        }
        if self.tile_bt.contains(lx, ly) {
            if self.state.bluetooth_available {
                self.state.bluetooth_enabled = !self.state.bluetooth_enabled;
                set_bluetooth_enabled(self.state.bluetooth_enabled);
                return PanelAction::Redraw;
            }
            open_shell_target("ms-settings:bluetooth");
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if self.tile_dnd.contains(lx, ly) {
            self.state.dnd_enabled = !self.state.dnd_enabled;
            set_dnd_enabled(self.state.dnd_enabled);
            return PanelAction::Redraw;
        }
        if self.tile_theme.contains(lx, ly) {
            let next = match self.theme_mode {
                DockThemeMode::Light => DockThemeMode::Dark,
                DockThemeMode::Dark => DockThemeMode::DynamicDark,
                DockThemeMode::DynamicDark => DockThemeMode::DynamicLight,
                DockThemeMode::DynamicLight => DockThemeMode::Light,
            };
            self.theme_mode = next;
            return PanelAction::Close(PanelOutcome::ThemeChanged(next));
        }
        if self.bright_track.contains(lx, ly) && self.state.brightness.is_some() {
            self.dragging_slider = DragSlider::Brightness;
            if self.apply_slider_at(lx) {
                return PanelAction::Redraw;
            }
            return PanelAction::None;
        }
        if self.vol_track.contains(lx, ly) {
            self.dragging_slider = DragSlider::Volume;
            if self.apply_slider_at(lx) {
                return PanelAction::Redraw;
            }
            return PanelAction::None;
        }
        if self.mute_btn.contains(lx, ly) {
            self.state.muted = !self.state.muted;
            set_master_mute(self.state.muted);
            return PanelAction::Redraw;
        }
        if self.sound_settings_rect.contains(lx, ly) {
            open_shell_target("ms-settings:sound");
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if self.media_prev.contains(lx, ly) {
            send_media_command(MediaCommand::Previous);
            return PanelAction::Redraw;
        }
        if self.media_play.contains(lx, ly) {
            self.state.media.playing = !self.state.media.playing;
            send_media_command(MediaCommand::PlayPause);
            return PanelAction::Redraw;
        }
        if self.media_next.contains(lx, ly) {
            send_media_command(MediaCommand::Next);
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_drag(&mut self, lx: f32, _ly: f32) -> bool {
        self.apply_slider_at(lx)
    }

    fn on_drag_end(&mut self) {
        self.dragging_slider = DragSlider::None;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_control_center_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    hmon_raw: isize,
    theme: &DockTheme,
    dpi_scale: f32,
    state: ControlCenterState,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = ControlCenterPanel::new(state, theme.mode, hmon_raw, lang);
    run_glass_panel(
        anchor,
        AnchorPlacement::BelowRight,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        scrub_targets,
        scrub_current,
        &mut panel,
    )
}

// ===========================================================================
// 4. Date & Time + Navigable Monthly Mini-Calendar & Notifications Panel
// ===========================================================================

struct ClockCalendarPanel {
    lang: Language,
    use_24h: bool,
    now: LocalClockNow,
    view_year: i32,
    view_month: u8,
    prev_btn: UiRect,
    next_btn: UiRect,
    today_btn: UiRect,
    notif_btn: UiRect,
    date_settings_btn: UiRect,
}

impl ClockCalendarPanel {
    fn new(lang: Language, use_24h: bool) -> Self {
        let now = LocalClockNow::now();
        let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
        Self {
            lang,
            use_24h,
            now,
            view_year: now.year,
            view_month: now.month,
            prev_btn: zero,
            next_btn: zero,
            today_btn: zero,
            notif_btn: zero,
            date_settings_btn: zero,
        }
    }
}

impl GlassPanelController for ClockCalendarPanel {
    fn size_dip(&self) -> (f32, f32) {
        (316.0, 358.0)
    }

    fn wants_timer_ms(&self) -> Option<u32> {
        Some(500)
    }

    fn on_timer(&mut self) -> bool {
        let next = LocalClockNow::now();
        if next.second != self.now.second {
            self.now = next;
            true
        } else {
            false
        }
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 16.0 * s;
        let inner_w = 316.0 * s - pad * 2.0;

        // Top Live Clock & Localized Date Heading
        let time_str = if self.use_24h {
            format!("{:02}:{:02}:{:02}", self.now.hour, self.now.minute, self.now.second)
        } else {
            let suf = if self.now.hour < 12 { "AM" } else { "PM" };
            let h12 = match self.now.hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{h12}:{:02}:{:02} {suf}", self.now.minute, self.now.second)
        };
        c.draw_text(
            &time_str,
            UiRect::new(pad, pad - 2.0 * s, inner_w, 28.0 * s),
            FontRole::LargeNum,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        let heading = format_calendar_heading(
            self.now.month,
            self.now.day,
            self.now.weekday_sun0,
            self.lang,
        );
        c.draw_text(
            &heading,
            UiRect::new(pad, pad + 26.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.92,
        );

        c.draw_divider(pad, pad + inner_w, pad + 50.0 * s);

        // Month Header + < Today > Navigation
        let nav_y = pad + 58.0 * s;
        let month_name = format!(
            "{} {}",
            str_tbl.months_full[(self.view_month.saturating_sub(1) as usize) % 12],
            self.view_year
        );
        c.draw_text(
            &month_name,
            UiRect::new(pad, nav_y, inner_w - 110.0 * s, 24.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );

        let btn_h = 24.0 * s;
        self.next_btn = UiRect::new(pad + inner_w - 24.0 * s, nav_y, 24.0 * s, btn_h);
        self.today_btn = UiRect::new(self.next_btn.x - 52.0 * s, nav_y, 48.0 * s, btn_h);
        self.prev_btn = UiRect::new(self.today_btn.x - 28.0 * s, nav_y, 24.0 * s, btn_h);

        for (r, label) in [
            (self.prev_btn, "‹"),
            (self.today_btn, str_tbl.today),
            (self.next_btn, "›"),
        ] {
            if hover_pt.is_some_and(|(hx, hy)| r.contains(hx, hy)) {
                c.fill_rounded_rect(r, 6.0 * s, c.hover_rgb(), c.hover_alpha());
            }
            c.draw_text(label, r, FontRole::Small, TextAlign::Center, c.text_rgb(), 0.94);
        }

        // Weekday letters
        let col_w = inner_w / 7.0;
        let wd_y = nav_y + 28.0 * s;
        for (col, letter) in str_tbl.weekdays_letter.iter().enumerate() {
            c.draw_text(
                letter,
                UiRect::new(pad + col as f32 * col_w, wd_y, col_w, 18.0 * s),
                FontRole::Small,
                TextAlign::Center,
                c.muted_rgb(),
                0.84,
            );
        }

        // 6x7 Monthly Calendar Grid
        let cal = CalendarMonth::build(
            self.view_year,
            self.view_month,
            (self.now.year, self.now.month, self.now.day),
        );
        let grid_y0 = wd_y + 20.0 * s;
        let row_h = 25.0 * s;
        for (idx, cell) in cal.cells.iter().enumerate() {
            let row = idx / 7;
            let col = idx % 7;
            let r = UiRect::new(
                pad + col as f32 * col_w,
                grid_y0 + row as f32 * row_h,
                col_w,
                row_h,
            );
            if cell.is_today {
                c.fill_circle(r.cx(), r.cy(), 11.0 * s, c.accent_rgb(), 0.94);
            }
            let fg = if cell.is_today {
                (255, 255, 255)
            } else if cell.in_current_month {
                c.text_rgb()
            } else {
                c.muted_rgb()
            };
            let alpha = if cell.is_today || cell.in_current_month { 0.96 } else { 0.45 };
            c.draw_text(
                &cell.day.to_string(),
                r,
                if cell.is_today { FontRole::Semibold } else { FontRole::Small },
                TextAlign::Center,
                fg,
                alpha,
            );
        }

        // Bottom Notifications & Agenda Actions
        let foot_y = grid_y0 + 6.0 * row_h + 6.0 * s;
        c.draw_divider(pad, pad + inner_w, foot_y);
        self.notif_btn = UiRect::new(pad - 4.0 * s, foot_y + 8.0 * s, inner_w + 8.0 * s, 28.0 * s);
        if hover_pt.is_some_and(|(hx, hy)| self.notif_btn.contains(hx, hy)) {
            c.fill_rounded_rect(self.notif_btn, 8.0 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_text(
            str_tbl.open_notifications,
            UiRect::new(self.notif_btn.x + 8.0 * s, self.notif_btn.y, self.notif_btn.w - 16.0 * s, self.notif_btn.h),
            FontRole::Regular,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );

        self.date_settings_btn = UiRect::new(pad - 4.0 * s, self.notif_btn.bottom() + 2.0 * s, inner_w + 8.0 * s, 26.0 * s);
        if hover_pt.is_some_and(|(hx, hy)| self.date_settings_btn.contains(hx, hy)) {
            c.fill_rounded_rect(self.date_settings_btn, 8.0 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_text(
            str_tbl.open_calendar_settings,
            UiRect::new(
                self.date_settings_btn.x + 8.0 * s,
                self.date_settings_btn.y,
                self.date_settings_btn.w - 16.0 * s,
                self.date_settings_btn.h,
            ),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.prev_btn.contains(lx, ly) {
            let (y, m) = CalendarMonth::prev_month(self.view_year, self.view_month);
            self.view_year = y;
            self.view_month = m;
            return PanelAction::Redraw;
        }
        if self.next_btn.contains(lx, ly) {
            let (y, m) = CalendarMonth::next_month(self.view_year, self.view_month);
            self.view_year = y;
            self.view_month = m;
            return PanelAction::Redraw;
        }
        if self.today_btn.contains(lx, ly) {
            self.view_year = self.now.year;
            self.view_month = self.now.month;
            return PanelAction::Redraw;
        }
        if self.notif_btn.contains(lx, ly) {
            trigger_windows_notification_center();
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if self.date_settings_btn.contains(lx, ly) {
            open_shell_target("ms-settings:dateandtime");
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_clock_calendar_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    lang: Language,
    use_24h: bool,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = ClockCalendarPanel::new(lang, use_24h);
    run_glass_panel(
        anchor,
        AnchorPlacement::BelowRight,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        scrub_targets,
        scrub_current,
        &mut panel,
    )
}

// ===========================================================================
// 5. Spotlight Universal Search (Floating Central Liquid Glass Bar)
// ===========================================================================

struct SpotlightPanel {
    lang: Language,
    query: String,
    catalog: Vec<SpotlightItem>,
    results: Vec<SpotlightItem>,
    selected: usize,
    row_rects: Vec<UiRect>,
}

impl SpotlightPanel {
    fn new(catalog: Vec<SpotlightItem>, lang: Language) -> Self {
        let mut s = Self {
            lang,
            query: String::new(),
            catalog,
            results: Vec::new(),
            selected: 0,
            row_rects: Vec::new(),
        };
        s.recompute_results();
        s
    }

    fn recompute_results(&mut self) {
        self.results.clear();
        let str_tbl = ui_strings(self.lang);
        if let Some(calc) = evaluate_calculator_expr(&self.query) {
            self.results.push(SpotlightItem {
                kind: SpotlightItemKind::Calculator,
                title: format!("= {calc}"),
                subtitle: format!("{}  •  {}", str_tbl.search_calculator, str_tbl.search_copy_hint),
                target: calc,
            });
        }

        let mut scored: Vec<(i32, &SpotlightItem)> = self
            .catalog
            .iter()
            .filter_map(|item| {
                let s1 = fuzzy_score(&self.query, &item.title);
                let s2 = fuzzy_score(&self.query, &item.subtitle).map(|v| v - 400);
                let best = match (s1, s2) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                }?;
                // Slight preference for apps & folders when query is short.
                let bonus = match item.kind {
                    SpotlightItemKind::App => 120,
                    SpotlightItemKind::Folder => 80,
                    _ => 0,
                };
                Some((best + bonus, item))
            })
            .collect();
        scored.sort_by_key(|b| std::cmp::Reverse(b.0));
        for (_, item) in scored.into_iter().take(7) {
            self.results.push(item.clone());
        }
        self.results.truncate(7);
        if self.selected >= self.results.len() {
            self.selected = 0;
        }
    }

    fn activate_index(&self, idx: usize) -> PanelAction {
        let Some(item) = self.results.get(idx) else {
            return PanelAction::None;
        };
        match item.kind {
            SpotlightItemKind::Calculator => {
                copy_text_to_clipboard(&item.target);
                PanelAction::Close(PanelOutcome::Closed)
            }
            SpotlightItemKind::Folder => {
                PanelAction::Close(PanelOutcome::OpenFinderFolder(item.target.clone()))
            }
            SpotlightItemKind::App | SpotlightItemKind::RecentFile => {
                PanelAction::Close(PanelOutcome::LaunchApp(item.target.clone()))
            }
        }
    }
}

impl GlassPanelController for SpotlightPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (580.0, 386.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 16.0 * s;
        let inner_w = 580.0 * s - pad * 2.0;

        // Top Search Input Bar
        let input_h = 46.0 * s;
        draw_search_icon(
            c.buf,
            c.w,
            c.h,
            c.ox + pad + 12.0 * s,
            c.oy + pad + input_h * 0.5,
            s * 1.15,
            c.text_rgb(),
            0.85,
            0.0,
        );
        let text_rect = UiRect::new(pad + 34.0 * s, pad, inner_w - 40.0 * s, input_h);
        if self.query.is_empty() {
            c.draw_text(
                str_tbl.search_placeholder,
                text_rect,
                FontRole::Title,
                TextAlign::Left,
                c.muted_rgb(),
                0.72,
            );
        } else {
            c.draw_text(
                &self.query,
                text_rect,
                FontRole::Title,
                TextAlign::Left,
                c.text_rgb(),
                0.98,
            );
            // Crisp caret line right after text
            let tw = c.measure_text_w(&self.query, FontRole::Title).min(text_rect.w - 4.0);
            let caret = UiRect::new(
                text_rect.x + tw + 2.0 * s,
                text_rect.y + 11.0 * s,
                1.8 * s,
                24.0 * s,
            );
            c.fill_rounded_rect(caret, 1.0 * s, c.accent_rgb(), 0.92);
        }

        c.draw_divider(pad, pad + inner_w, pad + input_h + 6.0 * s);

        // Results List
        self.row_rects.clear();
        let mut y = pad + input_h + 14.0 * s;
        if self.results.is_empty() {
            c.draw_text(
                str_tbl.search_no_results,
                UiRect::new(pad, y + 20.0 * s, inner_w, 24.0 * s),
                FontRole::Regular,
                TextAlign::Center,
                c.muted_rgb(),
                0.78,
            );
            return;
        }

        for (idx, item) in self.results.iter().enumerate() {
            let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 42.0 * s);
            self.row_rects.push(row);
            let is_sel = idx == self.selected;
            let is_hov = hover_pt.is_some_and(|(hx, hy)| row.contains(hx, hy));
            if is_sel {
                c.fill_rounded_rect(row, 10.0 * s, c.accent_rgb(), 0.90);
            } else if is_hov {
                c.fill_rounded_rect(row, 10.0 * s, c.hover_rgb(), c.hover_alpha());
            }

            let badge = match item.kind {
                SpotlightItemKind::Calculator => "=",
                SpotlightItemKind::App => "◈",
                SpotlightItemKind::Folder => "▣",
                SpotlightItemKind::RecentFile => "▤",
            };
            let bcx = row.x + 22.0 * s;
            let bcy = row.cy();
            c.fill_circle(
                bcx,
                bcy,
                13.0 * s,
                if is_sel { (255, 255, 255) } else { c.hover_rgb() },
                if is_sel { 0.24 } else { 0.14 },
            );
            c.draw_text(
                badge,
                UiRect::new(bcx - 10.0 * s, bcy - 10.0 * s, 20.0 * s, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Center,
                if is_sel { (255, 255, 255) } else { c.text_rgb() },
                0.96,
            );

            let fg = if is_sel { (255, 255, 255) } else { c.text_rgb() };
            let sub_fg = if is_sel { (235, 244, 255) } else { c.muted_rgb() };
            c.draw_text(
                &item.title,
                UiRect::new(row.x + 44.0 * s, row.y + 4.0 * s, row.w - 56.0 * s, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                fg,
                0.98,
            );
            c.draw_text(
                &item.subtitle,
                UiRect::new(row.x + 44.0 * s, row.y + 22.0 * s, row.w - 56.0 * s, 16.0 * s),
                FontRole::Small,
                TextAlign::Left,
                sub_fg,
                0.88,
            );
            y += 44.0 * s;
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        for (idx, r) in self.row_rects.iter().enumerate() {
            if r.contains(lx, ly) {
                self.selected = idx;
                return self.activate_index(idx);
            }
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_DOWN.0 && !self.results.is_empty() {
            self.selected = (self.selected + 1) % self.results.len();
            return PanelAction::Redraw;
        }
        if vk == VK_UP.0 && !self.results.is_empty() {
            self.selected = (self.selected + self.results.len() - 1) % self.results.len();
            return PanelAction::Redraw;
        }
        if vk == VK_RETURN.0 {
            return self.activate_index(self.selected);
        }
        if vk == VK_BACK.0 {
            if self.query.pop().is_some() {
                self.recompute_results();
                return PanelAction::Redraw;
            }
            return PanelAction::None;
        }
        PanelAction::None
    }

    fn on_char(&mut self, ch: char) -> bool {
        if ch.is_control() || self.query.chars().count() >= 64 {
            return false;
        }
        self.query.push(ch);
        self.recompute_results();
        true
    }
}

pub fn show_spotlight_search(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    catalog: Vec<SpotlightItem>,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) -> PanelOutcome {
    let mut panel = SpotlightPanel::new(catalog, lang);
    run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
    )
}

// ===========================================================================
// 6. About Mako / Info Card Liquid Glass Dialog
// ===========================================================================

struct AboutMakoPanel {
    info: SystemInfoSnapshot,
    lang: Language,
    close_btn: UiRect,
}

impl GlassPanelController for AboutMakoPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (340.0, 278.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 20.0 * s;
        let inner_w = 340.0 * s - pad * 2.0;

        // Mako Shark emblem in frosted circular badge
        let badge_cx = 170.0 * s;
        let badge_cy = pad + 26.0 * s;
        c.fill_circle(badge_cx, badge_cy, 26.0 * s, c.accent_rgb(), 0.22);
        draw_mako_shark_icon(
            c.buf,
            c.w,
            c.h,
            c.ox + badge_cx - 18.0 * s,
            c.oy + badge_cy - 14.0 * s,
            36.0 * s,
            28.0 * s,
            c.text_rgb(),
            0.96,
            0.0,
        );

        c.draw_text(
            "Mako Shell",
            UiRect::new(pad, pad + 58.0 * s, inner_w, 24.0 * s),
            FontRole::Title,
            TextAlign::Center,
            c.text_rgb(),
            0.98,
        );
        c.draw_text(
            &format!("{} {}", str_tbl.version_label, self.info.version),
            UiRect::new(pad, pad + 82.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Center,
            c.muted_rgb(),
            0.90,
        );

        c.draw_divider(pad, pad + inner_w, pad + 108.0 * s);

        let rows = [
            (str_tbl.system_label, self.info.os_name.as_str()),
            (str_tbl.processor_label, self.info.cpu_summary.as_str()),
            (str_tbl.memory_label, self.info.ram_summary.as_str()),
            (str_tbl.display_label, self.info.display_summary.as_str()),
        ];
        let mut y = pad + 116.0 * s;
        for (k, v) in rows {
            c.draw_text(
                k,
                UiRect::new(pad, y, inner_w * 0.36, 20.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.88,
            );
            c.draw_text(
                v,
                UiRect::new(pad + inner_w * 0.36, y, inner_w * 0.64, 20.0 * s),
                FontRole::Small,
                TextAlign::Right,
                c.text_rgb(),
                0.95,
            );
            y += 22.0 * s;
        }

        self.close_btn = UiRect::new(170.0 * s - 56.0 * s, 278.0 * s - 46.0 * s, 112.0 * s, 30.0 * s);
        let hov = hover_pt.is_some_and(|(hx, hy)| self.close_btn.contains(hx, hy));
        c.draw_card(self.close_btn, 9.0 * s, hov);
        c.draw_text(
            str_tbl.close_btn,
            self.close_btn,
            FontRole::Semibold,
            TextAlign::Center,
            c.text_rgb(),
            0.96,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.close_btn.contains(lx, ly) {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 {
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

pub fn show_about_mako_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    info: SystemInfoSnapshot,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) {
    let mut panel = AboutMakoPanel {
        info,
        lang,
        close_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
    );
}

// ===========================================================================
// 7. Generic Info Card Dialog (About Active App / Mako Shortcuts)
// ===========================================================================

struct InfoCardPanel {
    title: String,
    lines: Vec<(String, String)>,
    close_label: String,
    close_btn: UiRect,
}

impl GlassPanelController for InfoCardPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (360.0, (118.0 + self.lines.len() as f32 * 24.0).clamp(180.0, 380.0))
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let (dw, dh) = self.size_dip();
        let pad = 18.0 * s;
        let inner_w = dw * s - pad * 2.0;

        c.draw_text(
            &self.title,
            UiRect::new(pad, pad, inner_w, 24.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        c.draw_divider(pad, pad + inner_w, pad + 32.0 * s);

        let mut y = pad + 42.0 * s;
        for (left, right) in &self.lines {
            c.draw_text(
                left,
                UiRect::new(pad, y, inner_w * 0.62, 20.0 * s),
                FontRole::Regular,
                TextAlign::Left,
                c.text_rgb(),
                0.94,
            );
            c.draw_text(
                right,
                UiRect::new(pad + inner_w * 0.62, y, inner_w * 0.38, 20.0 * s),
                FontRole::Small,
                TextAlign::Right,
                c.muted_rgb(),
                0.90,
            );
            y += 24.0 * s;
        }

        self.close_btn = UiRect::new(dw * s * 0.5 - 56.0 * s, dh * s - 46.0 * s, 112.0 * s, 30.0 * s);
        let hov = hover_pt.is_some_and(|(hx, hy)| self.close_btn.contains(hx, hy));
        c.draw_card(self.close_btn, 9.0 * s, hov);
        c.draw_text(
            &self.close_label,
            self.close_btn,
            FontRole::Semibold,
            TextAlign::Center,
            c.text_rgb(),
            0.96,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.close_btn.contains(lx, ly) {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 {
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

pub fn show_info_card_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    title: String,
    lines: Vec<(String, String)>,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) {
    let mut panel = InfoCardPanel {
        title,
        lines,
        close_label: ui_strings(lang).close_btn.to_string(),
        close_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
    );
}

// ===========================================================================
// 8. Force Quit Applications Liquid Glass Dialog
// ===========================================================================

struct ForceQuitPanel {
    apps: Vec<ForceQuitAppEntry>,
    selected: usize,
    lang: Language,
    row_rects: Vec<UiRect>,
    quit_btn: UiRect,
    cancel_btn: UiRect,
}

impl GlassPanelController for ForceQuitPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (380.0, 340.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 18.0 * s;
        let inner_w = 380.0 * s - pad * 2.0;

        c.draw_text(
            str_tbl.force_quit_title,
            UiRect::new(pad, pad, inner_w, 22.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        c.draw_text(
            str_tbl.force_quit_subtitle,
            UiRect::new(pad, pad + 24.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );

        let list_box = UiRect::new(pad, pad + 50.0 * s, inner_w, 206.0 * s);
        c.draw_card(list_box, 12.0 * s, false);

        self.row_rects.clear();
        if self.apps.is_empty() {
            c.draw_text(
                str_tbl.no_open_apps,
                list_box,
                FontRole::Regular,
                TextAlign::Center,
                c.muted_rgb(),
                0.80,
            );
        } else {
            let mut y = list_box.y + 6.0 * s;
            for (idx, app) in self.apps.iter().take(6).enumerate() {
                let r = UiRect::new(list_box.x + 6.0 * s, y, list_box.w - 12.0 * s, 31.0 * s);
                self.row_rects.push(r);
                let is_sel = idx == self.selected;
                let hov = hover_pt.is_some_and(|(hx, hy)| r.contains(hx, hy));
                if is_sel {
                    c.fill_rounded_rect(r, 8.0 * s, c.accent_rgb(), 0.90);
                } else if hov {
                    c.fill_rounded_rect(r, 8.0 * s, c.hover_rgb(), c.hover_alpha());
                }
                let fg = if is_sel { (255, 255, 255) } else { c.text_rgb() };
                let sub = if is_sel { (232, 242, 255) } else { c.muted_rgb() };
                c.draw_text(
                    &app.name,
                    UiRect::new(r.x + 10.0 * s, r.y, r.w - 86.0 * s, r.h),
                    FontRole::Semibold,
                    TextAlign::Left,
                    fg,
                    0.96,
                );
                c.draw_text(
                    &format!("PID {}", app.pid),
                    UiRect::new(r.right() - 78.0 * s, r.y, 68.0 * s, r.h),
                    FontRole::Small,
                    TextAlign::Right,
                    sub,
                    0.88,
                );
                y += 33.0 * s;
            }
        }

        let btn_y = 340.0 * s - 50.0 * s;
        self.quit_btn = UiRect::new(pad + inner_w - 156.0 * s, btn_y, 156.0 * s, 32.0 * s);
        self.cancel_btn = UiRect::new(self.quit_btn.x - 104.0 * s, btn_y, 94.0 * s, 32.0 * s);

        let cancel_hov = hover_pt.is_some_and(|(hx, hy)| self.cancel_btn.contains(hx, hy));
        c.draw_card(self.cancel_btn, 9.0 * s, cancel_hov);
        c.draw_text(
            str_tbl.cancel_btn,
            self.cancel_btn,
            FontRole::Regular,
            TextAlign::Center,
            c.text_rgb(),
            0.94,
        );

        let can_quit = !self.apps.is_empty();
        c.fill_rounded_rect(
            self.quit_btn,
            9.0 * s,
            c.destructive_rgb(),
            if can_quit { 0.90 } else { 0.32 },
        );
        c.draw_text(
            str_tbl.force_quit_btn,
            self.quit_btn,
            FontRole::Semibold,
            TextAlign::Center,
            (255, 255, 255),
            if can_quit { 0.98 } else { 0.55 },
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.cancel_btn.contains(lx, ly) {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        for (idx, r) in self.row_rects.iter().enumerate() {
            if r.contains(lx, ly) {
                self.selected = idx;
                return PanelAction::Redraw;
            }
        }
        if self.quit_btn.contains(lx, ly)
            && let Some(app) = self.apps.get(self.selected)
            && force_terminate_pid(app.pid)
        {
            self.apps.remove(self.selected);
            if self.selected >= self.apps.len() && !self.apps.is_empty() {
                self.selected = self.apps.len() - 1;
            }
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_DOWN.0 && !self.apps.is_empty() {
            self.selected = (self.selected + 1) % self.apps.len();
            return PanelAction::Redraw;
        }
        if vk == VK_UP.0 && !self.apps.is_empty() {
            self.selected = (self.selected + self.apps.len() - 1) % self.apps.len();
            return PanelAction::Redraw;
        }
        PanelAction::None
    }
}

pub fn show_force_quit_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    apps: Vec<ForceQuitAppEntry>,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) {
    let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
    let mut panel = ForceQuitPanel {
        apps,
        selected: 0,
        lang,
        row_rects: Vec::new(),
        quit_btn: zero,
        cancel_btn: zero,
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
    );
}

// ===========================================================================
// 9. Power Action Confirmation Liquid Glass Modal
// ===========================================================================

struct ConfirmPanel {
    title: String,
    body: String,
    confirm_label: String,
    cancel_label: String,
    destructive: bool,
    confirmed: bool,
    ok_btn: UiRect,
    cancel_btn: UiRect,
}

impl GlassPanelController for ConfirmPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (360.0, 168.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let pad = 20.0 * s;
        let inner_w = 360.0 * s - pad * 2.0;

        c.draw_text(
            &self.title,
            UiRect::new(pad, pad, inner_w, 24.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        c.draw_text(
            &self.body,
            UiRect::new(pad, pad + 32.0 * s, inner_w, 42.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.92,
        );

        let btn_y = 168.0 * s - 50.0 * s;
        self.ok_btn = UiRect::new(pad + inner_w - 116.0 * s, btn_y, 116.0 * s, 32.0 * s);
        self.cancel_btn = UiRect::new(self.ok_btn.x - 108.0 * s, btn_y, 98.0 * s, 32.0 * s);

        let cancel_hov = hover_pt.is_some_and(|(hx, hy)| self.cancel_btn.contains(hx, hy));
        c.draw_card(self.cancel_btn, 9.0 * s, cancel_hov);
        c.draw_text(
            &self.cancel_label,
            self.cancel_btn,
            FontRole::Regular,
            TextAlign::Center,
            c.text_rgb(),
            0.94,
        );

        let ok_rgb = if self.destructive {
            c.destructive_rgb()
        } else {
            c.accent_rgb()
        };
        c.fill_rounded_rect(self.ok_btn, 9.0 * s, ok_rgb, 0.92);
        c.draw_text(
            &self.confirm_label,
            self.ok_btn,
            FontRole::Semibold,
            TextAlign::Center,
            (255, 255, 255),
            0.98,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.ok_btn.contains(lx, ly) {
            self.confirmed = true;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if self.cancel_btn.contains(lx, ly) {
            self.confirmed = false;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            self.confirmed = false;
            PanelAction::Close(PanelOutcome::Closed)
        } else if vk == VK_RETURN.0 {
            self.confirmed = true;
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_confirm_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    title: &str,
    body: &str,
    confirm_label: &str,
    cancel_label: &str,
    destructive: bool,
    backdrop: GlassBackdropContext<'_>,
) -> bool {
    let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
    let mut panel = ConfirmPanel {
        title: title.to_string(),
        body: body.to_string(),
        confirm_label: confirm_label.to_string(),
        cancel_label: cancel_label.to_string(),
        destructive,
        confirmed: false,
        ok_btn: zero,
        cancel_btn: zero,
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
    );
    panel.confirmed
}

// ===========================================================================
// 10. Mako Preferences Interactive Liquid Glass Dialog
// ===========================================================================

struct PreferencesPanel {
    draft: PreferencesDraft,
    lang: Language,
    theme_rects: [(UiRect, DockThemeMode); 4],
    r_enable_bar: UiRect,
    r_multi_mon: UiRect,
    r_fs_hide: UiRect,
    r_bat_pct: UiRect,
    r_clock_fmt: UiRect,
    r_language: UiRect,
    r_taskbar: UiRect,
    r_autostart: UiRect,
    r_close: UiRect,
}

impl PreferencesPanel {
    fn new(draft: PreferencesDraft, lang: Language) -> Self {
        let z = UiRect::new(0.0, 0.0, 0.0, 0.0);
        Self {
            draft,
            lang,
            theme_rects: [
                (z, DockThemeMode::Light),
                (z, DockThemeMode::Dark),
                (z, DockThemeMode::DynamicLight),
                (z, DockThemeMode::DynamicDark),
            ],
            r_enable_bar: z,
            r_multi_mon: z,
            r_fs_hide: z,
            r_bat_pct: z,
            r_clock_fmt: z,
            r_language: z,
            r_taskbar: z,
            r_autostart: z,
            r_close: z,
        }
    }
}

impl GlassPanelController for PreferencesPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (430.0, 446.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 18.0 * s;
        let inner_w = 430.0 * s - pad * 2.0;

        c.draw_text(
            str_tbl.prefs_title,
            UiRect::new(pad, pad, inner_w, 24.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );

        // Section 1: Theme / Appearance
        c.draw_text(
            str_tbl.prefs_section_theme,
            UiRect::new(pad, pad + 32.0 * s, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );
        let themes = [
            (DockThemeMode::Light, str_tbl.theme_light),
            (DockThemeMode::Dark, str_tbl.theme_dark),
            (DockThemeMode::DynamicLight, str_tbl.theme_dynamic_light),
            (DockThemeMode::DynamicDark, str_tbl.theme_dynamic_dark),
        ];
        let t_gap = 6.0 * s;
        let tw = (inner_w - t_gap * 3.0) / 4.0;
        let ty = pad + 52.0 * s;
        for (idx, (mode, label)) in themes.iter().enumerate() {
            let r = UiRect::new(pad + idx as f32 * (tw + t_gap), ty, tw, 30.0 * s);
            self.theme_rects[idx] = (r, *mode);
            let active = self.draft.theme_mode == *mode;
            let hov = hover_pt.is_some_and(|(hx, hy)| r.contains(hx, hy));
            if active {
                c.fill_rounded_rect(r, 8.0 * s, c.accent_rgb(), 0.92);
                c.draw_text(label, r, FontRole::Small, TextAlign::Center, (255, 255, 255), 0.98);
            } else {
                c.draw_card(r, 8.0 * s, hov);
                c.draw_text(label, r, FontRole::Small, TextAlign::Center, c.text_rgb(), 0.94);
            }
        }

        // Section 2: Top Menu Bar
        let mut y = ty + 42.0 * s;
        c.draw_divider(pad, pad + inner_w, y);
        y += 8.0 * s;
        c.draw_text(
            str_tbl.prefs_section_bar,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );
        y += 22.0 * s;

        let draw_toggle_row = |c: &mut PanelCanvas<'_>, y: f32, label: &str, on: bool| -> UiRect {
            let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 30.0 * s);
            if hover_pt.is_some_and(|(hx, hy)| row.contains(hx, hy)) {
                c.fill_rounded_rect(row, 8.0 * s, c.hover_rgb(), c.hover_alpha());
            }
            c.draw_text(
                label,
                UiRect::new(row.x + 6.0 * s, row.y, row.w - 58.0 * s, row.h),
                FontRole::Regular,
                TextAlign::Left,
                c.text_rgb(),
                0.95,
            );
            let sw = UiRect::new(row.right() - 44.0 * s, row.cy() - 10.0 * s, 38.0 * s, 20.0 * s);
            c.draw_toggle_switch(sw, on);
            row
        };

        self.r_enable_bar = draw_toggle_row(c, y, str_tbl.prefs_enable_bar, self.draft.menu_bar.enabled);
        y += 32.0 * s;
        self.r_multi_mon = draw_toggle_row(c, y, str_tbl.prefs_multi_monitor, self.draft.menu_bar.multi_monitor);
        y += 32.0 * s;
        self.r_fs_hide = draw_toggle_row(
            c,
            y,
            str_tbl.prefs_fullscreen_hide,
            self.draft.menu_bar.auto_hide_fullscreen,
        );
        y += 32.0 * s;
        self.r_bat_pct = draw_toggle_row(
            c,
            y,
            str_tbl.prefs_battery_pct,
            self.draft.menu_bar.show_battery_percentage,
        );
        y += 34.0 * s;

        let draw_cycle_row = |c: &mut PanelCanvas<'_>, y: f32, label: &str, value: &str| -> UiRect {
            let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 30.0 * s);
            let hov = hover_pt.is_some_and(|(hx, hy)| row.contains(hx, hy));
            if hov {
                c.fill_rounded_rect(row, 8.0 * s, c.hover_rgb(), c.hover_alpha());
            }
            c.draw_text(
                label,
                UiRect::new(row.x + 6.0 * s, row.y, row.w - 130.0 * s, row.h),
                FontRole::Regular,
                TextAlign::Left,
                c.text_rgb(),
                0.95,
            );
            let pill = UiRect::new(row.right() - 112.0 * s, row.y + 3.0 * s, 106.0 * s, 24.0 * s);
            c.draw_card(pill, 7.0 * s, hov);
            c.draw_text(value, pill, FontRole::Small, TextAlign::Center, c.text_rgb(), 0.94);
            row
        };

        let clk_val = match self.draft.menu_bar.clock_24h {
            None => str_tbl.prefs_auto,
            Some(true) => "24h",
            Some(false) => "12h",
        };
        self.r_clock_fmt = draw_cycle_row(c, y, str_tbl.prefs_clock_format, clk_val);
        y += 32.0 * s;

        let lang_val = match self.draft.menu_bar.language {
            LanguagePreference::Auto => str_tbl.prefs_auto,
            LanguagePreference::PtBr => "Português",
            LanguagePreference::EnUs => "English",
        };
        self.r_language = draw_cycle_row(c, y, str_tbl.prefs_language, lang_val);
        y += 38.0 * s;

        // Section 3: Dock & System
        c.draw_divider(pad, pad + inner_w, y);
        y += 8.0 * s;
        c.draw_text(
            str_tbl.prefs_section_dock,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );
        y += 22.0 * s;
        self.r_taskbar = draw_toggle_row(c, y, str_tbl.prefs_replace_taskbar, self.draft.replace_taskbar);
        y += 32.0 * s;
        self.r_autostart = draw_toggle_row(c, y, str_tbl.prefs_autostart, self.draft.autostart);

        // Close / Done button
        self.r_close = UiRect::new(430.0 * s - pad - 108.0 * s, 446.0 * s - 46.0 * s, 108.0 * s, 30.0 * s);
        c.fill_rounded_rect(self.r_close, 9.0 * s, c.accent_rgb(), 0.92);
        c.draw_text(
            str_tbl.close_btn,
            self.r_close,
            FontRole::Semibold,
            TextAlign::Center,
            (255, 255, 255),
            0.98,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        for (r, mode) in self.theme_rects {
            if r.contains(lx, ly) {
                self.draft.theme_mode = mode;
                return PanelAction::Redraw;
            }
        }
        if self.r_enable_bar.contains(lx, ly) {
            self.draft.menu_bar.enabled = !self.draft.menu_bar.enabled;
            return PanelAction::Redraw;
        }
        if self.r_multi_mon.contains(lx, ly) {
            self.draft.menu_bar.multi_monitor = !self.draft.menu_bar.multi_monitor;
            return PanelAction::Redraw;
        }
        if self.r_fs_hide.contains(lx, ly) {
            self.draft.menu_bar.auto_hide_fullscreen = !self.draft.menu_bar.auto_hide_fullscreen;
            return PanelAction::Redraw;
        }
        if self.r_bat_pct.contains(lx, ly) {
            self.draft.menu_bar.show_battery_percentage = !self.draft.menu_bar.show_battery_percentage;
            return PanelAction::Redraw;
        }
        if self.r_clock_fmt.contains(lx, ly) {
            self.draft.menu_bar.clock_24h = match self.draft.menu_bar.clock_24h {
                None => Some(true),
                Some(true) => Some(false),
                Some(false) => None,
            };
            return PanelAction::Redraw;
        }
        if self.r_language.contains(lx, ly) {
            self.draft.menu_bar.language = match self.draft.menu_bar.language {
                LanguagePreference::Auto => LanguagePreference::PtBr,
                LanguagePreference::PtBr => LanguagePreference::EnUs,
                LanguagePreference::EnUs => LanguagePreference::Auto,
            };
            return PanelAction::Redraw;
        }
        if self.r_taskbar.contains(lx, ly) {
            self.draft.replace_taskbar = !self.draft.replace_taskbar;
            return PanelAction::Redraw;
        }
        if self.r_autostart.contains(lx, ly) {
            self.draft.autostart = !self.draft.autostart;
            return PanelAction::Redraw;
        }
        if self.r_close.contains(lx, ly) {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 {
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

pub fn show_preferences_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    initial: PreferencesDraft,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) -> PreferencesDraft {
    let mut panel = PreferencesPanel::new(initial, lang);
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
    );
    panel.draft
}

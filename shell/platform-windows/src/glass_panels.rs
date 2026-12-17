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
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_core::calendar::{
    CalendarData, Date, DateTime, ItemId, LiveTimer, Runtime, Section, TimeOfDay, UpcomingEvent,
    active_timers, calendar_strings, next_timer_tick_ms, upcoming_events,
};
use shell_core::i18n::fill;
use shell_core::{
    BatteryStatus, CalendarMonth, ControlCenterState, DockTheme, DockThemeMode, IconBitmap,
    Language, MediaPlaybackState, NetworkKind, NetworkStatus, PowerMode, ScreenRect,
    SpotlightAction, SpotlightEntry, SpotlightItem, SpotlightItemKind, TopBarItemId, TrayIconEntry,
    build_spotlight_results, format_calendar_heading, format_event_when, format_remaining_time,
    ui_strings,
};
use shell_ui::{AnchorPlacement, RectF, compute_menu_origin};
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, SIZE, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, GetDC, ReleaseDC, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_APPS, VK_BROWSER_BACK,
    VK_BROWSER_FORWARD, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F5, VK_F10, VK_HOME, VK_LEFT,
    VK_MENU, VK_NEXT, VK_OEM_4, VK_OEM_6, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetForegroundWindow, GetMessageW, GetWindowLongPtrW, HTTRANSPARENT,
    HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PostMessageW, PostQuitMessage, QS_ALLINPUT, RegisterClassExW,
    SW_HIDE, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ACTIVATE,
    WM_CANCELMODE, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_QUIT, WM_RBUTTONDOWN,
    WM_SYSKEYDOWN, WM_TIMER, WM_XBUTTONDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use mako_ui::ThemeTokens;
use mako_ui::motion::spring_substep;
use mako_ui::widgets::state::Modifiers as UiModifiers;
use mako_ui::widgets::text_field::{FieldEvent, TextField};

use self::page_turn::{PageLeft, PagePicture, picture_of};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::to_ui_key;
use crate::display_clock::DisplayClock;
use crate::dock_capture::CaptureSource;
use crate::gdi_dib::DibSurface;
use crate::glass_ink::{Behind, GlassInk, MENU, Reach, SHEET, TILES};
use crate::glass_menu::gpu::{
    Easing, GlassDrop, GlassFace, GlassFuse, GlassText, GlassTile, MAX_GLASS_TILES, MenuMaterial,
    MenuShader, TileFlow, as_picture,
};
use crate::glass_menu::{
    CLOSE_FADE_DURATION, GlassBackdropContext, HighResTimer, LiquidMorphFrame, OPEN_FADE_DURATION,
    WM_APP_DISMISS_POPUP, close_fade_alpha, compute_fade_morph_frame, open_fade_alpha,
    park_foreground_for_next_popup, primary_refresh_period,
};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_icons::{
    blend_over, draw_battery_icon, mako_logo, draw_search_icon, draw_wifi,
    plot_ink_pixel, premul_argb, sd_rounded_box,
};
use crate::menu_bar_window::BarScrubTarget;
use crate::menu_styler::MenuPalette;
use crate::msg_wait::{Pump, pump_for_frame};
use crate::panel_glyphs::{self, PanelGlyph};
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::{
    LocalClockNow, MediaCommand, MediaWatcher, SystemInfoSnapshot, connect_wifi_network,
    copy_text_to_clipboard, force_terminate_pid, open_shell_target, send_media_command,
    set_bluetooth_enabled, set_dnd_enabled, set_master_mute, set_master_volume,
    set_monitor_brightness, set_power_mode, set_wifi_enabled, trigger_windows_notification_center,
};
use crate::system_tray::{
    TrayAction, invoke_tray_icon, open_native_tray_overflow, query_tray_icons,
};
use crate::ui_text::{self, Align, TextStyle};

#[path = "page_turn.rs"]
mod page_turn;
#[path = "stack_panel.rs"]
mod stack_panel;
pub use stack_panel::show_stack_panel;

#[path = "launcher_panel.rs"]
mod launcher_panel;
use launcher_panel::cover::Dye;
pub use launcher_panel::{LauncherOpening, show_launcher_panel};

/// Result returned by top-bar and Dock popover panels (supporting live menu scrubbing & actions).
#[derive(Debug, Clone, PartialEq)]
pub enum PanelOutcome {
    Closed,
    ScrubTo(TopBarItemId),
    NavigateHorizontal(i32),
    OpenFinderFolder(String),
    LaunchApp(String),
    RemoveStack(String),
    SpotlightAction(SpotlightAction),
    Power(PowerAction),
}

/// What the launcher's power page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Sleep,
    Restart,
    ShutDown,
    SignOut,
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
// Reusable Panel Drawing Primitives (engine text + SDF rounded cards/switches/sliders)
// ---------------------------------------------------------------------------

/// The panels' type sizes; glyphs come from the thread's shared text engine (`ui_text`).
struct PanelFonts {
    scale: f32,
}

impl PanelFonts {
    fn new(scale: f32) -> Self {
        Self { scale }
    }

    fn style(&self, role: FontRole) -> TextStyle {
        let (semibold, dip) = match role {
            FontRole::Regular => (false, 13.0),
            FontRole::Semibold => (true, 13.0),
            FontRole::Title => (true, 15.0),
            FontRole::Small => (false, 11.0),
            FontRole::LargeNum => (true, 22.0),
        };
        TextStyle::new(semibold, dip, self.scale)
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

#[derive(Clone, Copy, Debug, PartialEq)]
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
    fn inflate(&self, pad: f32) -> Self {
        Self::new(
            self.x - pad,
            self.y - pad,
            self.w + pad * 2.0,
            self.h + pad * 2.0,
        )
    }
    fn union(&self, other: Self) -> Self {
        let x0 = self.x.min(other.x);
        let y0 = self.y.min(other.y);
        let x1 = self.right().max(other.right());
        let y1 = self.bottom().max(other.bottom());
        Self::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }
    fn intersects_clip(&self, ox: f32, oy: f32, clip: [f32; 4]) -> bool {
        ox + self.x < clip[2]
            && ox + self.right() > clip[0]
            && oy + self.y < clip[3]
            && oy + self.bottom() > clip[1]
    }
}

/// Which part of a panel's CPU-drawn foreground pixels changed during a frame step.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ContentDirty {
    /// Pure GPU animation (e.g. `GlassTile` lift/scale or droplet morph while `ink == 0`):
    /// skip `draw_content()` and `UpdateSubresource` completely.
    None,
    /// Only content inside this card-local rectangle changed: clear, clip, redraw and upload
    /// only this sub-rectangle (`D3D11_BOX`).
    Rect(UiRect),
    /// Full panel content changed.
    All,
}

impl ContentDirty {
    fn is_dirty(self) -> bool {
        !matches!(self, Self::None)
    }

    fn merge(self, other: Self) -> Self {
        match (self, other) {
            (Self::All, _) | (_, Self::All) => Self::All,
            (Self::None, x) | (x, Self::None) => x,
            (Self::Rect(a), Self::Rect(b)) => Self::Rect(a.union(b)),
        }
    }
}

/// Pre-scaled, corner-rounded album cover cached per `(bitmap, size, radius)` so 120 Hz redraws
/// never re-run area averaging + `sd_rounded_box` on a 160x160 cover every frame.
struct CachedCoverArt {
    key: (u32, u32, usize, u32, u32, u32),
    w: usize,
    h: usize,
    pixels: Vec<u32>,
}

/// Downscales `bitmap` (area-averaged) into `dw x dh` premultiplied BGRA with rounded corners.
fn prebake_rounded_bitmap(bitmap: &IconBitmap, dw: usize, dh: usize, radius: f32) -> Vec<u32> {
    let (bw, bh) = (bitmap.width as usize, bitmap.height as usize);
    let mut out_buf = vec![0u32; dw * dh];
    if bw == 0 || bh == 0 || dw == 0 || dh == 0 || bitmap.bgra_premul.len() < bw * bh {
        return out_buf;
    }
    let hw = dw as f32 * 0.5;
    let hh = dh as f32 * 0.5;
    for dy in 0..dh {
        let sy0 = dy * bh / dh;
        let sy1 = ((dy + 1) * bh / dh).max(sy0 + 1).min(bh);
        let ry = dy as f32 + 0.5 - hh;
        let row_off = dy * dw;
        for dx in 0..dw {
            let d = sd_rounded_box(dx as f32 + 0.5 - hw, ry, hw, hh, radius);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.0 {
                continue;
            }
            let sx0 = dx * bw / dw;
            let sx1 = ((dx + 1) * bw / dw).max(sx0 + 1).min(bw);
            let mut sum = [0u32; 4];
            for sy in sy0..sy1 {
                for &p in &bitmap.bgra_premul[sy * bw + sx0..sy * bw + sx1] {
                    sum[0] += p & 0xFF;
                    sum[1] += (p >> 8) & 0xFF;
                    sum[2] += (p >> 16) & 0xFF;
                    sum[3] += (p >> 24) & 0xFF;
                }
            }
            let inv_n = cov / ((sy1 - sy0) * (sx1 - sx0)) as f32;
            let b = (sum[0] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            let g = (sum[1] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            let r = (sum[2] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            let a = (sum[3] as f32 * inv_n).round().clamp(0.0, 255.0) as u32;
            out_buf[row_off + dx] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    out_buf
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
    /// The accent colour from the user's settings (the menus' selection colour).
    accent: (u8, u8, u8),
    /// How opaque everything drawn now is (`0..=1`): a module's content appearing with its glass.
    ink: f32,
    /// Nothing is drawn outside these buffer pixels (left, top, right, bottom) when set: content
    /// inside glass still growing, or sliding out of its box.
    clip: Option<[f32; 4]>,
    /// Every box this drawing asked about the pointer being over (`over`): what it shows of the
    /// pointer is how the pointer stands to these, and nothing else.
    hot: Vec<UiRect>,
}

impl<'a> PanelCanvas<'a> {
    /// Whether the pointer `pt` is over `r`. A drawing asks here, not of the point itself, so
    /// that the panel knows which moves of the pointer change nothing it drew.
    fn over(&mut self, pt: Option<(f32, f32)>, r: UiRect) -> bool {
        self.hot.push(r);
        pt.is_some_and(|(x, y)| r.contains(x, y))
    }

    /// One pixel of ink at `cov` coverage, `alpha` opaque times the canvas's `ink`.
    fn plot(&mut self, px: i32, py: i32, cov: f32, rgb: (u8, u8, u8), alpha: f32) {
        if let Some([x0, y0, x1, y1]) = self.clip {
            let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
            if x < x0 || x >= x1 || y < y0 || y >= y1 {
                return;
            }
        }
        plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, alpha * self.ink);
    }

    /// Runs `draw` with nothing drawn outside `r` (in the canvas's coordinates, at its origin
    /// now), within any clip already set.
    fn clipped(&mut self, r: UiRect, draw: impl FnOnce(&mut Self)) {
        let outer = self.clip;
        let mut clip = [
            self.ox + r.x,
            self.oy + r.y,
            self.ox + r.right(),
            self.oy + r.bottom(),
        ];
        if let Some([x0, y0, x1, y1]) = outer {
            clip = [
                clip[0].max(x0),
                clip[1].max(y0),
                clip[2].min(x1),
                clip[3].min(y1),
            ];
        }
        self.clip = Some(clip);
        draw(self);
        self.clip = outer;
    }

    fn tokens(&self) -> ThemeTokens {
        let (r, g, b) = self.accent;
        let accent = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
        ThemeTokens::new(self.dark).with_accent(accent)
    }

    fn text_rgb(&self) -> (u8, u8, u8) {
        xrgb_to_rgb(self.tokens().primary)
    }

    /// The quieter text: the theme's grey, brought half way to its text, or it is lost on glass
    /// that shows what is behind it.
    fn muted_rgb(&self) -> (u8, u8, u8) {
        mix_rgb(xrgb_to_rgb(self.tokens().muted), self.text_rgb(), 0.5)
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
        if self.dark {
            (255, 255, 255)
        } else {
            (16, 22, 34)
        }
    }

    fn accent_rgb(&self) -> (u8, u8, u8) {
        xrgb_to_rgb(self.tokens().blue)
    }

    fn destructive_rgb(&self) -> (u8, u8, u8) {
        xrgb_to_rgb(self.tokens().destructive)
    }

    /// Clamps an inclusive pixel bounding box `(min_x..=max_x, min_y..=max_y)` to the buffer
    /// and to `self.clip` (matching `plot`'s exact pixel-center `px + 0.5` semantics).
    #[inline]
    fn clip_bounds(&self, min_x: i32, max_x: i32, min_y: i32, max_y: i32) -> (i32, i32, i32, i32) {
        let mut x0 = min_x.max(0);
        let mut x1 = max_x.min(self.w as i32 - 1);
        let mut y0 = min_y.max(0);
        let mut y1 = max_y.min(self.h as i32 - 1);
        if let Some([cx0, cy0, cx1, cy1]) = self.clip {
            x0 = x0.max((cx0 - 0.5).ceil() as i32);
            x1 = x1.min((cx1 - 0.5).ceil() as i32 - 1);
            y0 = y0.max((cy0 - 0.5).ceil() as i32);
            y1 = y1.min((cy1 - 0.5).ceil() as i32 - 1);
        }
        (x0, x1, y0, y1)
    }

    fn fill_rounded_rect(&mut self, r: UiRect, radius: f32, rgb: (u8, u8, u8), alpha: f32) {
        let cx = self.ox + r.cx();
        let cy = self.oy + r.cy();
        let hw = r.w * 0.5;
        let hh = r.h * 0.5;
        let rad = radius.min(hw).min(hh);
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (cx - hw).floor() as i32 - 1,
            (cx + hw).ceil() as i32 + 1,
            (cy - hh).floor() as i32 - 1,
            (cy + hh).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let eff_alpha = alpha * self.ink;
        let solid_a = (eff_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        if solid_a == 0 {
            return;
        }
        let solid_px = premul_argb(rgb.0, rgb.1, rgb.2, solid_a);
        let span =
            tidal_glass::math::continuous_corner_span(tidal_glass::math::Vec2::new(hw, hh), rad);
        let inner_x = (hw - span).max(0.0);
        let inner_y = (hh - span).max(0.0);
        let full_x = (hw - 0.5).max(0.0);
        let full_y = (hh - 0.5).max(0.0);
        for py in min_y..=max_y {
            let dy = (py as f32 + 0.5 - cy).abs();
            let row_off = py as usize * self.w;
            let in_flat_y = dy <= inner_y;
            let in_full_y = dy <= full_y;
            for px in min_x..=max_x {
                let dx = (px as f32 + 0.5 - cx).abs();
                if (in_flat_y && dx <= full_x) || (in_full_y && dx <= inner_x) {
                    blend_over(&mut self.buf[row_off + px as usize], solid_px);
                    continue;
                }
                let d = sd_rounded_box(dx, dy, hw, hh, rad);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, eff_alpha);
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
                    self.plot(px, py, cov, rgb, alpha);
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
        let border_rgb = if self.dark {
            (255, 255, 255)
        } else {
            (140, 152, 174)
        };
        self.stroke_rounded_rect(r, radius, 1.0 * self.scale, border_rgb, border_a);
    }

    fn draw_divider(&mut self, x0: f32, x1: f32, y: f32) {
        let py = (self.oy + y).round() as i32;
        if py < 0 || py >= self.h as i32 {
            return;
        }
        let ix0 = (self.ox + x0).round().max(0.0) as i32;
        let ix1 = (self.ox + x1).round().min(self.w as f32 - 1.0) as i32;
        let rgb = if self.dark {
            (255, 255, 255)
        } else {
            (20, 26, 38)
        };
        let alpha = if self.dark { 0.13 } else { 0.11 };
        for px in ix0..=ix1 {
            self.plot(px, py, 1.0, rgb, alpha);
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, rgb: (u8, u8, u8), alpha: f32) {
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (gx - radius).floor() as i32 - 1,
            (gx + radius).ceil() as i32 + 1,
            (gy - radius).floor() as i32 - 1,
            (gy + radius).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let eff_alpha = alpha * self.ink;
        let solid_a = (eff_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        if solid_a == 0 {
            return;
        }
        let solid_px = premul_argb(rgb.0, rgb.1, rgb.2, solid_a);
        let outer = radius + 0.5;
        let outer2 = outer * outer;
        let inner = (radius - 0.5).max(0.0);
        let inner2 = inner * inner;
        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - gy;
            let dy2 = dy * dy;
            let row_off = py as usize * self.w;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - gx;
                let r2 = dx * dx + dy2;
                if r2 >= outer2 {
                    continue;
                }
                if r2 <= inner2 {
                    blend_over(&mut self.buf[row_off + px as usize], solid_px);
                    continue;
                }
                let cov = (outer - r2.sqrt()).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, eff_alpha);
                }
            }
        }
    }

    fn draw_toggle_switch(&mut self, r: UiRect, on: bool) {
        let radius = r.h * 0.5;
        let tokens = self.tokens();
        let track_rgb = if on {
            self.accent_rgb()
        } else {
            xrgb_to_rgb(tokens.switch_off)
        };
        self.fill_rounded_rect(r, radius, track_rgb, if on { 0.96 } else { 0.72 });
        let pad = 2.0 * self.scale;
        let knob_r = (r.h * 0.5 - pad).max(3.0);
        let knob_cx = if on {
            r.right() - pad - knob_r
        } else {
            r.x + pad + knob_r
        };
        // Golden Gate pill knob drop shadow + crisp white knob.
        self.fill_circle(
            knob_cx,
            r.cy() + 0.75 * self.scale,
            knob_r + 0.5 * self.scale,
            (0, 0, 0),
            if self.dark { 0.28 } else { 0.16 },
        );
        self.fill_circle(knob_cx, r.cy(), knob_r, (255, 255, 255), 0.98);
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
        let align = match align {
            TextAlign::Left => Align::Left,
            TextAlign::Center => Align::Center,
            TextAlign::Right => Align::Right,
        };
        let rect = RectF::new(self.ox + rect.x, self.oy + rect.y, rect.w, rect.h);
        let clip = self
            .clip
            .map(|[x0, y0, x1, y1]| RectF::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)));
        ui_text::draw_line_clipped(
            self.buf,
            (self.w, self.h),
            text,
            rect,
            clip,
            self.fonts.style(role),
            align,
            ui_text::argb(rgb, alpha * self.ink),
        );
    }

    fn measure_text_w(&self, text: &str, role: FontRole) -> f32 {
        ui_text::measure(text, self.fonts.style(role))
    }

    /// A title over a secondary line, centered as a pair in `r`.
    fn draw_two_lines(&mut self, r: UiRect, title: &str, sub: &str) {
        let s = self.scale;
        let top = r.cy() - 17.0 * s;
        self.draw_text(
            title,
            UiRect::new(r.x, top, r.w, 18.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            self.text_rgb(),
            1.0,
        );
        self.draw_text(
            sub,
            UiRect::new(r.x, top + 18.0 * s, r.w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            self.muted_rgb(),
            1.0,
        );
    }

    /// A glyph (`panel_glyphs`) `size` pixels square, centered on `(cx, cy)`.
    fn draw_glyph(
        &mut self,
        kind: PanelGlyph,
        cx: f32,
        cy: f32,
        size: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let side = size.round().max(6.0) as u32;
        self.draw_mask(&panel_glyphs::mask(kind, side), side, cx, cy, rgb, alpha);
    }

    /// One of the Cupertino icons, `size` pixels square, centered on `(cx, cy)`.
    fn draw_symbol(&mut self, icon: char, cx: f32, cy: f32, size: f32, rgb: (u8, u8, u8), alpha: f32) {
        let side = size.round().max(6.0) as u32;
        self.draw_mask(&panel_glyphs::symbol_mask(icon, side), side, cx, cy, rgb, alpha);
    }

    /// The same as Control Center draws it: Mako's own.
    fn draw_own_glyph(
        &mut self,
        kind: PanelGlyph,
        cx: f32,
        cy: f32,
        size: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let side = size.round().max(6.0) as u32;
        self.draw_mask(&panel_glyphs::own_mask(kind, side), side, cx, cy, rgb, alpha);
    }

    /// A glyph's alpha mask, `side` pixels square, centered on `cx`, `cy`.
    fn draw_mask(
        &mut self,
        mask: &[u8],
        side: u32,
        cx: f32,
        cy: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let x0 = (self.ox + cx - side as f32 * 0.5).round() as i32;
        let y0 = (self.oy + cy - side as f32 * 0.5).round() as i32;
        for (i, &a) in mask.iter().enumerate() {
            if a == 0 {
                continue;
            }
            let (x, y) = ((i as u32 % side) as i32, (i as u32 / side) as i32);
            self.plot(x0 + x, y0 + y, f32::from(a) / 255.0, rgb, alpha);
        }
    }

    /// A circle with a soft edge `blur` pixels wide on each side (a shadow, a glow).
    fn fill_soft_circle(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        blur: f32,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let blur = blur.max(0.5);
        let reach = radius + blur;
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (gx - reach).floor() as i32 - 1,
            (gx + reach).ceil() as i32 + 1,
            (gy - reach).floor() as i32 - 1,
            (gy + reach).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let eff_alpha = alpha * self.ink;
        let solid_a = (eff_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        if solid_a == 0 {
            return;
        }
        let solid_px = premul_argb(rgb.0, rgb.1, rgb.2, solid_a);
        let reach2 = reach * reach;
        let inner = (radius - blur).max(0.0);
        let inner2 = inner * inner;
        let inv_2blur = 1.0 / (2.0 * blur);
        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - gy;
            let dy2 = dy * dy;
            let row_off = py as usize * self.w;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - gx;
                let r2 = dx * dx + dy2;
                if r2 >= reach2 {
                    continue;
                }
                if inner > 0.0 && r2 <= inner2 {
                    blend_over(&mut self.buf[row_off + px as usize], solid_px);
                    continue;
                }
                let t = ((reach - r2.sqrt()) * inv_2blur).clamp(0.0, 1.0);
                let cov = t * t * (3.0 - 2.0 * t);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, eff_alpha);
                }
            }
        }
    }

    /// A Control Center toggle's disc: a frosted glass bubble with a lit rim when off (`on` 0),
    /// a solid white disc lifted by its shadow when on (1). `lift` (hover) brightens the bubble.
    fn draw_glass_disc(&mut self, cx: f32, cy: f32, radius: f32, on: f32, lift: f32) {
        let s = self.scale;
        let on = on.clamp(0.0, 1.0);
        let lift = lift.clamp(0.0, 1.0);
        let shadow = if self.dark { 0.34 } else { 0.16 } * (0.30 + 0.70 * on);
        self.fill_soft_circle(
            cx,
            cy + 1.6 * s,
            radius + 0.4 * s,
            3.0 * s,
            (0, 0, 0),
            shadow,
        );

        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let off_a = if self.dark { 0.13 } else { 0.42 };
        let body_a = (off_a + (1.0 - off_a) * on + 0.10 * lift * (1.0 - on)).min(1.0);
        let rim_w = 1.4 * s;
        let inv_rim_w = 1.0 / rim_w;
        let inv_r = 1.0 / radius.max(1.0);
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (gx - radius).floor() as i32 - 1,
            (gx + radius).ceil() as i32 + 1,
            (gy - radius).floor() as i32 - 1,
            (gy + radius).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let outer = radius + 0.5;
        let outer2 = outer * outer;
        // Inside `inner_rim`, `cov == 1.0` and `rim == 0.0`, so shading depends ONLY on `py`!
        let inner_rim = (radius - rim_w).min(radius - 0.5).max(0.0);
        let inner_rim2 = inner_rim * inner_rim;
        let ink = self.ink;
        let rim_fade = 1.0 - 0.75 * on;
        let low_factor = 0.14 * (1.0 - on);

        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - gy;
            let dy2 = dy * dy;
            if dy2 >= outer2 {
                continue;
            }
            let ny = dy * inv_r;
            let sheen = (0.5 - 0.5 * ny).clamp(0.0, 1.0);
            let shade = mix_rgb((236, 239, 246), (255, 255, 255), 1.0 - (1.0 - sheen) * on);
            let row_a = body_a * (0.84 + 0.16 * sheen);
            let row_px = premul_argb(
                shade.0,
                shade.1,
                shade.2,
                (row_a * ink * 255.0).round().clamp(0.0, 255.0) as u8,
            );
            let row_off = py as usize * self.w;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - gx;
                let r2 = dx * dx + dy2;
                if r2 >= outer2 {
                    continue;
                }
                if r2 <= inner_rim2 {
                    blend_over(&mut self.buf[row_off + px as usize], row_px);
                    continue;
                }
                let dist = r2.sqrt();
                let d = dist - radius;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 0.004 {
                    continue;
                }
                plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, shade, row_a * ink);
                let rim = (1.0 - (-d).max(0.0) * inv_rim_w).clamp(0.0, 1.0);
                if rim > 0.0 {
                    let nx = dx * inv_r;
                    let lit = (-(nx * 0.5 + ny * 0.86)).clamp(0.0, 1.0);
                    let rim_a = rim * (0.28 + 0.62 * lit) * rim_fade;
                    plot_ink_pixel(
                        self.buf,
                        self.w,
                        self.h,
                        px,
                        py,
                        cov,
                        (255, 255, 255),
                        rim_a * ink,
                    );
                    if !self.dark && ny > 0.0 {
                        let low = rim * ny * low_factor;
                        plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, (0, 0, 0), low * ink);
                    }
                }
            }
        }
    }

    /// A Control Center slider: a thin capsule track (thicker by `grow`, `0..=1`), white up to
    /// a round white knob at `value` (`0..=1`). `track` is the hit area: the track runs along its
    /// middle, the knob's center inset by `KNOB` from either end.
    fn draw_thin_slider(&mut self, track: UiRect, value: f32, grow: f32, enabled: bool) {
        let s = self.scale;
        let grow = grow.clamp(0.0, 1.0);
        let h = (6.0 + 4.0 * grow) * s;
        let r = h * 0.5;
        let bar = UiRect::new(track.x, track.cy() - r, track.w, h);
        let dim = if enabled { 1.0 } else { 0.45 };
        let (bg, bg_a) = if self.dark {
            ((255, 255, 255), 0.20)
        } else {
            ((0, 0, 0), 0.11)
        };
        self.fill_rounded_rect(bar, r, bg, bg_a * dim);
        let inset = ControlCenterPanel::KNOB * s;
        let knob_x = track.x + inset + value.clamp(0.0, 1.0) * (track.w - 2.0 * inset);
        let fill = UiRect::new(track.x, bar.y, (knob_x - track.x).max(h), h);
        let fill_a = if self.dark { 0.96 } else { 1.0 };
        self.fill_rounded_rect(fill, r, (255, 255, 255), fill_a * dim);
        if enabled {
            let knob_r = (ControlCenterPanel::KNOB + 1.5 * grow) * s;
            let shadow = if self.dark { 0.38 } else { 0.20 };
            self.fill_soft_circle(
                knob_x,
                track.cy() + 1.2 * s,
                knob_r,
                2.6 * s,
                (0, 0, 0),
                shadow,
            );
            self.fill_circle(knob_x, track.cy(), knob_r, (255, 255, 255), 1.0);
            if !self.dark {
                self.stroke_circle(knob_x, track.cy(), knob_r, (0, 0, 0), 0.06);
            }
        }
    }

    /// The outline of a circle, one pixel wide.
    fn stroke_circle(&mut self, cx: f32, cy: f32, radius: f32, rgb: (u8, u8, u8), alpha: f32) {
        let gx = self.ox + cx;
        let gy = self.oy + cy;
        let half = 0.5 * self.scale.max(1.0);
        let reach = half + 0.5;
        let (min_x, max_x, min_y, max_y) = self.clip_bounds(
            (gx - radius - reach).floor() as i32 - 1,
            (gx + radius + reach).ceil() as i32 + 1,
            (gy - radius - reach).floor() as i32 - 1,
            (gy + radius + reach).ceil() as i32 + 1,
        );
        if min_x > max_x || min_y > max_y {
            return;
        }
        let outer = radius + reach;
        let outer2 = outer * outer;
        let inner = (radius - reach).max(0.0);
        let inner2 = inner * inner;
        let eff_alpha = alpha * self.ink;
        for py in min_y..=max_y {
            let dy = py as f32 + 0.5 - gy;
            let dy2 = dy * dy;
            for px in min_x..=max_x {
                let dx = px as f32 + 0.5 - gx;
                let r2 = dx * dx + dy2;
                if r2 >= outer2 || (inner > 0.0 && r2 <= inner2) {
                    continue;
                }
                let d = (r2.sqrt() - radius).abs() - half;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.004 {
                    plot_ink_pixel(self.buf, self.w, self.h, px, py, cov, rgb, eff_alpha);
                }
            }
        }
    }

    /// Blits a pre-scaled, pre-rounded premultiplied BGRA bitmap (`bw x bh`) at card rect `r`.
    fn blit_premul_rect(&mut self, pixels: &[u32], bw: usize, bh: usize, r: UiRect) {
        if bw == 0 || bh == 0 || pixels.len() < bw * bh {
            return;
        }
        let x0 = (self.ox + r.x).round() as i32;
        let y0 = (self.oy + r.y).round() as i32;
        let (min_x, max_x, min_y, max_y) =
            self.clip_bounds(x0, x0 + bw as i32 - 1, y0, y0 + bh as i32 - 1);
        if min_x > max_x || min_y > max_y {
            return;
        }
        let ink = self.ink.clamp(0.0, 1.0);
        if ink <= 0.002 {
            return;
        }
        let scale_ink = ink < 0.998;
        let ink_q = (ink * 256.0).round() as u32;
        for py in min_y..=max_y {
            let sy = (py - y0) as usize;
            let src_row = sy * bw;
            let dst_row = py as usize * self.w;
            for px in min_x..=max_x {
                let mut src = pixels[src_row + (px - x0) as usize];
                if src == 0 {
                    continue;
                }
                if scale_ink {
                    let b = ((src & 0xFF) * ink_q + 128) >> 8;
                    let g = (((src >> 8) & 0xFF) * ink_q + 128) >> 8;
                    let r = (((src >> 16) & 0xFF) * ink_q + 128) >> 8;
                    let a = (((src >> 24) & 0xFF) * ink_q + 128) >> 8;
                    src = (a << 24) | (r << 16) | (g << 8) | b;
                }
                let under = &mut self.buf[dst_row + px as usize];
                blend_over(under, src);
                *under = as_picture(*under);
            }
        }
    }

    /// `bitmap` scaled (area-averaged) into `r`, with rounded corners.
    #[allow(dead_code)]
    fn draw_bitmap_rounded(&mut self, bitmap: &IconBitmap, r: UiRect, radius: f32) {
        let (dw, dh) = (r.w.round().max(0.0) as usize, r.h.round().max(0.0) as usize);
        if dw == 0 || dh == 0 {
            return;
        }
        let baked = prebake_rounded_bitmap(bitmap, dw, dh, radius);
        self.blit_premul_rect(&baked, dw, dh, r);
    }
}

// ---------------------------------------------------------------------------
// Generic Modal Tidal Glass Panel Runner
// ---------------------------------------------------------------------------

trait GlassPanelController {
    fn size_dip(&self) -> (f32, f32);
    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>);
    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction;
    fn on_release(&mut self, _lx: f32, _ly: f32) -> PanelAction {
        PanelAction::None
    }
    fn on_navigate_history(&mut self, _delta: i32) -> PanelAction {
        PanelAction::None
    }
    fn on_right_click(&mut self, _lx: f32, _ly: f32) -> PanelAction {
        PanelAction::None
    }
    fn on_wheel(&mut self, _delta_lines: f32) -> bool {
        false
    }
    fn on_drag(&mut self, _lx: f32, _ly: f32) -> bool {
        false
    }
    /// Drag variant returning the dirty card-local region so slider drags only redraw and upload
    /// their own module.
    fn drag_dirty(&mut self, lx: f32, ly: f32) -> ContentDirty {
        if self.on_drag(lx, ly) {
            ContentDirty::All
        } else {
            ContentDirty::None
        }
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
    /// How long until the panel's next `on_timer`, asked again after each one so a panel can
    /// time its ticks (the clock, to the turn of the second); `None` sets no timer.
    fn wants_timer_ms(&self) -> Option<u32> {
        None
    }
    /// Hands the panel a way to wake itself from another thread: `on_wake` then runs on the
    /// panel's own. Panels that watch nothing ignore it.
    fn wake_with(&mut self, _wake: PanelWake) {}
    /// Something the panel watches changed (`wake_with`); whether to redraw.
    fn on_wake(&mut self) -> bool {
        false
    }
    fn supports_scrub(&self) -> bool {
        true
    }
    /// The panel's corner radius: concentric with its inner modules, as macOS draws them.
    fn corner_radius_dip(&self) -> f32 {
        16.0
    }
    /// The panel's glass as separate pieces, in pixels from the card's top-left, written into
    /// `out`; returns how many. None, the default, keeps one card of glass.
    fn glass_tiles(&self, _out: &mut [GlassTile; MAX_GLASS_TILES]) -> usize {
        0
    }
    /// Which of the glass pieces (`0` when it is one) is of a colour of its own, and which: its
    /// red, green and blue, and how much of it there is.
    fn glass_dye(&self) -> Option<(usize, [f32; 4])> {
        None
    }
    /// How the glass pieces flow together while they pour out or gather back
    /// (`MenuMaterial::with_tile_flow`); the default keeps them apart.
    fn glass_flow(&self) -> TileFlow {
        TileFlow::default()
    }
    /// The card's glass while it pours out or gathers back, in pixels from the card's
    /// top-left; its content is drawn only inside it. `None`, the default, is the card itself.
    fn glass_body(&self) -> Option<GlassTile> {
        None
    }
    /// The Dock this panel has grown out of and stays joined to, in pixels from the card's
    /// top-left (`MenuMaterial::with_fuse`); `None`, the default, is a panel on its own.
    fn glass_fuse(&self) -> Option<GlassFuse> {
        None
    }
    /// What lies on the glass of a panel with a `glass_fuse` (raised cards, the light under the
    /// pointer, a page turning), in pixels from the card's top-left.
    fn glass_face(&self) -> Option<GlassFace> {
        None
    }
    /// There is no GPU glass to draw it on: what the glass was to show, the panel draws.
    fn without_gpu(&mut self) {}
    /// Whether the content is drawn only inside `glass_body`. A panel whose glass moves it along
    /// (`GlassFuse::content`) draws it whole, once.
    fn clips_to_body(&self) -> bool {
        true
    }
    /// Opened by a key no window of Mako's heard, over whatever is in front: Windows would not
    /// give it the keyboard for the asking.
    fn insists_on_foreground(&self) -> bool {
        false
    }
    /// Where the card goes on screen, in place of beside the anchor.
    fn card_origin(&self) -> Option<(i32, i32)> {
        None
    }
    /// How far the window reaches past the card (left, top, right, bottom, in pixels), in place
    /// of just its shadow.
    fn window_pads(&self) -> Option<[i32; 4]> {
        None
    }
    /// Whether the panel's own closing motion ends in a fade; one that ends out of sight needs
    /// none.
    fn fades_closing(&self) -> bool {
        true
    }
    /// Whether a click at a point off the card is for a window of ours under it (the Dock).
    fn passes_click(&self, _lx: f32, _ly: f32) -> bool {
        false
    }
    /// Whether the panel's glass grows in by itself as it opens (in `animate`), in place of the
    /// fade in.
    fn morphs_open(&self) -> bool {
        false
    }
    /// Called once before the panel first shows; `animated` is false when it opens at once
    /// (scrubbing from another panel). `card` is the card's top-left on screen.
    fn on_open(&mut self, _animated: bool, _card: (i32, i32)) {}
    /// Its window has come up, in front of everything.
    fn on_shown(&mut self) {}
    /// What is behind the Dock's clear glass (`glass_fuse`) was read: now, and as it changes.
    fn on_behind(&mut self, _behind: &Behind, _theme: &DockTheme) {}
    /// The page just turned away from, once: its picture is taken before the next is drawn, and
    /// goes on being shown as `GlassFace::going` says.
    fn page_left(&mut self) -> Option<PageLeft> {
        None
    }
    /// Starts the panel's own closing motion, which `animate` plays; how long it lasts in
    /// seconds, the panel fading out over its end. `None`, the default, just fades out.
    fn on_close(&mut self) -> Option<f32> {
        None
    }
    /// The pointer moved to `pt` (card pixels), or left the card (`None`).
    fn on_hover(&mut self, _pt: Option<(f32, f32)>) {}
    /// Advances the panel's own animations by `dt` seconds.
    fn animate(&mut self, _dt: f32) {}
    /// Advances animations by `dt` seconds and reports which CPU-drawn content region changed
    /// (`ContentDirty::None` for pure-GPU tile/morph frames; `ContentDirty::Rect` for partial
    /// module redraws & `D3D11_BOX` uploads).
    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        self.animate(dt);
        ContentDirty::All
    }
    /// Whether the panel's own animations still need frames; `false` once they have settled.
    fn is_animating(&self) -> bool {
        false
    }
}

enum PanelAction {
    None,
    Redraw,
    Close(PanelOutcome),
    /// Switch the theme to this mode at once (the panel's own glass and the shell's), the
    /// panel staying open.
    SetTheme(DockThemeMode),
}

enum PanelPresenter {
    Shader {
        shader: Box<MenuShader>,
        pixels: Vec<u32>,
    },
    Layered {
        dib: DibSurface,
        pixels: Vec<u32>,
    },
}

/// The text of a panel turning from dark to light or back as what is behind it changes: what the
/// panel looked like until then melts into what it looks like now.
struct InkTurn {
    from: Vec<u32>,
    since: Instant,
}

impl InkTurn {
    const SECONDS: f32 = 0.38;

    /// How far it is at `now`, `0..=1`.
    fn at(&self, now: Instant) -> f32 {
        smoothstep(
            0.0,
            Self::SECONDS,
            now.duration_since(self.since).as_secs_f32(),
        )
    }

    /// The pixels `t` of the way to `to` (both premultiplied), into `out`. What is the same in both
    /// stays as it is to the bit: icons are marked in theirs (`as_picture`).
    fn melt(&self, to: &[u32], t: f32, out: &mut Vec<u32>) {
        let t = (t * 256.0).round() as u32;
        out.clear();
        out.extend(self.from.iter().zip(to).map(|(&a, &b)| {
            if a == b {
                return a;
            }
            // Two channels at a time, eight bits apart.
            const TWO: u32 = 0x00FF_00FF;
            let mix = |a: u32, b: u32| (a & TWO) * (256 - t) + (b & TWO) * t;
            (mix(a >> 8, b >> 8) & !TWO) | ((mix(a, b) >> 8) & TWO)
        }));
    }
}

/// How the glass of a panel takes on light for its text.
fn reach_of(panel: &dyn GlassPanelController) -> Reach {
    if panel.glass_fuse().is_some() {
        SHEET
    } else if panel.glass_tiles(&mut [GlassTile::default(); MAX_GLASS_TILES]) > 0 {
        TILES
    } else {
        MENU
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
    /// Applies a theme the panel picks to the shell (`PanelAction::SetTheme`).
    on_theme: Option<&'a dyn Fn(DockThemeMode)>,
    scrub_targets: &'a [BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    /// The text on the Dock's clear glass (`glass_fuse`), which follows what is behind.
    ink: GlassInk,
    /// How much there is to see behind it (`Behind::busy`), and how that is on its way there.
    busy: f32,
    busy_easing: Easing,
    /// How bright it is behind (`GlassInk::ambient`), on its way there too.
    ambient: f32,
    ambient_easing: Easing,
    /// Its text on its way from dark to light or back, and the pixels shown in between.
    turn: Option<InkTurn>,
    turning: Vec<u32>,
    hover_pt: Option<(f32, f32)>,
    /// The boxes the last drawing asked about the pointer being over (`PanelCanvas::over`).
    hover_zones: Vec<UiRect>,
    last_hover_render: Instant,
    dragging: bool,
    outcome: PanelOutcome,
    done: Arc<AtomicBool>,
    opened_at: Instant,
    /// The Dock's clear glass (see `GlassBackdropContext::dock_material`).
    dock_material: bool,
    /// What the page turned away from last looked like.
    page_gone: PagePicture,
    /// Where the panel's fade in or out stands.
    fade: PanelFade,
    /// A frame loop (`run_frames`) is drawing: redraws wait for its next frame.
    in_frames: bool,
    /// The content changed and the frame loop has not drawn it yet.
    dirty: ContentDirty,
    /// `WM_MOUSELEAVE` is requested for the pointer's current visit.
    tracking_leave: bool,
    /// Asked to close at once (`WM_APP_DISMISS_POPUP`): something opens in its place, with no
    /// wait.
    dismissed: bool,
}

/// A panel fades in as it opens and out as it closes, as the menus do.
#[derive(Clone, Copy)]
enum PanelFade {
    /// Fading in, this many seconds since it began.
    Opening(f32),
    Shown,
    /// Fading out, this many seconds since it began.
    Closing(f32),
    /// The panel's own closing motion (`GlassPanelController::on_close`), `elapsed` seconds of
    /// `duration` in: fully opaque at first, fading out over its end.
    Gathering {
        elapsed: f32,
        duration: f32,
        fades: bool,
    },
}

impl PanelFade {
    /// The part of a `Gathering` the panel stays fully opaque for.
    const GATHER_OPAQUE: f32 = 0.55;

    fn alpha(self) -> f32 {
        match self {
            Self::Opening(elapsed) => open_fade_alpha(elapsed),
            Self::Shown => 1.0,
            Self::Closing(elapsed) => close_fade_alpha(elapsed),
            Self::Gathering { fades: false, .. } => 1.0,
            Self::Gathering {
                elapsed, duration, ..
            } => 1.0 - smoothstep(Self::GATHER_OPAQUE, 1.0, elapsed / duration.max(1e-3)),
        }
    }

    /// The fade `dt` seconds later: a fade in ends shown, a fade out stays at its end.
    fn advanced(self, dt: f32) -> Self {
        match self {
            Self::Opening(elapsed) if elapsed + dt < OPEN_FADE_DURATION => {
                Self::Opening(elapsed + dt)
            }
            Self::Opening(_) | Self::Shown => Self::Shown,
            Self::Closing(elapsed) => Self::Closing((elapsed + dt).min(CLOSE_FADE_DURATION)),
            Self::Gathering {
                elapsed,
                duration,
                fades,
            } => Self::Gathering {
                elapsed: (elapsed + dt).min(duration),
                duration,
                fades,
            },
        }
    }

    /// Whether the fade still needs frames.
    fn is_running(self) -> bool {
        match self {
            Self::Opening(_) => true,
            Self::Shown => false,
            Self::Closing(elapsed) => elapsed < CLOSE_FADE_DURATION,
            Self::Gathering {
                elapsed, duration, ..
            } => elapsed < duration,
        }
    }

    /// The fade out, started from wherever the fade in got to, so the panel never jumps.
    fn closing_from(self) -> Self {
        let alpha = self.alpha().clamp(0.0, 1.0);
        // `close_fade_alpha` is `(1 - t / CLOSE_FADE_DURATION)^3`.
        Self::Closing((1.0 - alpha.cbrt()) * CLOSE_FADE_DURATION)
    }
}

/// 0 below `edge0`, 1 above `edge1`, and a smooth S-curve between.
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl PanelRuntime<'_> {
    /// Draws the content and presents it on the glass's current shape.
    fn render_and_present(&mut self) {
        self.draw_content();
        self.present_dirty(true, None, false);
    }

    /// Shows changed content: at once, or on the frame loop's next frame while one runs.
    fn redraw(&mut self) {
        self.redraw_dirty(ContentDirty::All);
    }

    /// Shows a specific changed region (`ContentDirty::Rect` or `ContentDirty::All`).
    fn redraw_dirty(&mut self, dirty: ContentDirty) {
        if !dirty.is_dirty() {
            return;
        }
        if self.in_frames {
            self.dirty = self.dirty.merge(dirty);
        } else {
            match dirty {
                ContentDirty::None => {}
                ContentDirty::Rect(r) => {
                    let upload_rect = self.draw_content_region(Some(r));
                    self.present_dirty(true, upload_rect, false);
                }
                ContentDirty::All => self.render_and_present(),
            }
        }
    }

    /// Switches the panel to `mode` at once, its glass and content with it, and has the shell
    /// follow (the Dock, the bars and Settings), the panel staying open.
    fn set_theme(&mut self, mode: DockThemeMode) {
        self.theme = self.theme.with_mode(mode);
        self.palette = MenuPalette::for_dock_theme(&self.theme);
        self.ink = GlassInk::of_theme(&self.theme);
        self.turn = None;
        if let Some(on_theme) = self.on_theme {
            on_theme(mode);
        }
        self.redraw();
    }

    /// The panel's glass pieces, in the window's pixels; empty when it is one card.
    fn window_tiles(&self, out: &mut [GlassTile; MAX_GLASS_TILES]) -> usize {
        let count = self.controller.glass_tiles(out).min(MAX_GLASS_TILES);
        for tile in &mut out[..count] {
            tile.center[0] += self.cap_x;
            tile.center[1] += self.cap_y;
        }
        count
    }

    /// The card's glass now, in the window's pixels: the rounded card, or the shape it pours
    /// out or gathers back as (`GlassPanelController::glass_body`).
    fn body(&self) -> GlassTile {
        match self.controller.glass_body() {
            Some(body) => GlassTile {
                center: [body.center[0] + self.cap_x, body.center[1] + self.cap_y],
                ..body
            },
            None => GlassTile {
                center: [self.cap_x + self.cap_w * 0.5, self.cap_y + self.cap_h * 0.5],
                half_size: [self.cap_w * 0.5, self.cap_h * 0.5],
                radius: self.corner_r,
                lift: 0.0,
            },
        }
    }

    /// The glass now: the panel's card, as it is shaped now, at the fade's opacity.
    fn morph_frame(&self) -> LiquidMorphFrame {
        let body = self.body();
        compute_fade_morph_frame(
            body.center[0],
            body.center[1],
            body.half_size[0] * 2.0,
            body.half_size[1] * 2.0,
            body.radius.min(body.half_size[0]).min(body.half_size[1]),
            self.fade.alpha(),
        )
    }

    /// Advances the fade by `dt`; `false` once it is over (shown, or faded out).
    fn step_fade(&mut self, dt: f32) -> bool {
        self.fade = self.fade.advanced(dt);
        self.fade.is_running()
    }

    /// Presents the content on the glass at the fade's opacity. `upload` sends newly drawn
    /// content (full surface when `dirty_rect` is `None`, or just `dirty_rect` via `D3D11_BOX`);
    /// `vsync` queues the frame on the display's next refresh, which paces the fade.
    fn present_dirty(&mut self, upload: bool, dirty_rect: Option<ScreenRect>, vsync: bool) {
        let frame = self.morph_frame();
        let alpha = self.fade.alpha();
        let w = self.win_rect.width as usize;
        let h = self.win_rect.height as usize;

        let mut tiles = [GlassTile::default(); MAX_GLASS_TILES];
        let tile_count = self.window_tiles(&mut tiles);
        let turned = self.turn.as_ref().map(|turn| turn.at(Instant::now()));
        let shade = match (self.ink.light_text, turned.unwrap_or(1.0)) {
            (true, t) => t,
            (false, t) => 1.0 - t,
        };
        match &mut self.presenter {
            PanelPresenter::Shader { shader, pixels } => {
                // All of it changes with each frame of a turn, and with the one that ends it.
                let (pixels, upload, dirty_rect) = match (&self.turn, turned) {
                    (Some(turn), Some(t)) if t < 1.0 => {
                        turn.melt(pixels, t, &mut self.turning);
                        (&self.turning, true, None)
                    }
                    (Some(_), _) => (&*pixels, true, None),
                    (None, _) => (&*pixels, upload, dirty_rect),
                };
                let mut morph_fx = frame.morph_fx;
                morph_fx[3] = if self.dock_material { 0.0 } else { 1.0 };
                let material = MenuMaterial::new(
                    frame.body,
                    frame.meniscus,
                    morph_fx,
                    frame.bead,
                    [0.0; 4],
                    [0.0, 0.0],
                    self.scale,
                    &self.theme,
                    &self.palette,
                )
                .with_tiles(&tiles[..tile_count])
                .with_tile_flow(self.controller.glass_flow());
                let material = match self.controller.glass_dye() {
                    Some((index, dye)) => material.with_dye(index, dye),
                    None => material,
                };
                let material = match self.controller.glass_fuse() {
                    Some(fuse) => {
                        let mut fuse = fuse.moved([self.cap_x, self.cap_y]);
                        fuse.light_text = self.ink.light_text;
                        let fused = material
                            .with_dock_pill(&self.theme, self.scale)
                            .with_ambient(self.ambient)
                            .with_fuse(fuse);
                        match self.controller.glass_face() {
                            Some(face) => {
                                let face = face.moved([self.cap_x, self.cap_y]);
                                fused.with_face(&face, self.scale, &self.theme)
                            }
                            None => fused,
                        }
                    }
                    None => {
                        let text = GlassText {
                            light: self.ink.light_text,
                            shade,
                            busy: self.busy,
                            moving: false,
                        };
                        material.with_text(text, &self.theme)
                    }
                };
                let _ = shader.present_region(
                    upload.then_some((pixels.as_slice(), dirty_rect)),
                    material.with_shade(shade),
                    vsync,
                );
                if turned.is_some_and(|t| t >= 1.0) {
                    self.turn = None;
                }
            }
            PanelPresenter::Layered { dib, pixels } => {
                let len = w * h;
                dib.pixels_mut()[..len].copy_from_slice(&pixels[..len]);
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
                    SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let screen_dc = unsafe { GetDC(None) };
                let _ = unsafe {
                    UpdateLayeredWindow(
                        self.hwnd,
                        Some(screen_dc),
                        Some(&pt_dst),
                        Some(&size),
                        Some(dib.mem_dc()),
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

    /// Whether the content is drawn as on dark glass, its text light: as the theme is, or on the
    /// Dock's glass set clearer than that as what is behind it asks.
    fn dark_content(&self) -> bool {
        if matches!(self.presenter, PanelPresenter::Shader { .. }) {
            self.ink.light_text
        } else {
            self.theme.mode.is_dark()
        }
    }

    /// Has the text on clear glass follow what is behind it. What is read comes a
    /// little after it is asked for: from the next frame, or from a timer with none to come.
    fn follow_ink(&mut self) {
        let fused = self.controller.glass_fuse().is_some();
        let PanelPresenter::Shader { shader, pixels } = &mut self.presenter else {
            return;
        };
        let card = [
            self.cap_x + self.cap_w * 0.5,
            self.cap_y + self.cap_h * 0.5,
            self.cap_w * 0.5,
            self.cap_h * 0.5,
        ];
        let (behind, more) = shader.read_behind(card);
        let (busy, moving) = behind.map_or((0.0, false), |behind| {
            self.busy_easing.toward(behind.busy(), Instant::now())
        });
        let dynamic = self.theme.mode.is_dynamic();
        let dimming = dynamic && (self.ambient - self.ink.ambient).abs() > 0.01;
        if (more || (moving && !fused) || dimming) && !self.in_frames {
            // SAFETY: This thread's own window; the timer ends with it.
            let _ = unsafe { SetTimer(Some(self.hwnd), INK_TIMER_ID, INK_TIMER_MS, None) };
        }
        if let Some(behind) = behind {
            self.controller.on_behind(&behind, &self.theme);
            let was = self.ink;
            let reach = reach_of(&*self.controller);
            self.ink = was.following(&behind, &self.theme, reach);
            if self.turn.is_some() {
                // One turn at a time: a backdrop that flashes does not have it flicker.
                self.ink.light_text = was.light_text;
            }
            let busy = std::mem::replace(&mut self.busy, busy);
            let ambient = self
                .ambient_easing
                .toward(self.ink.ambient, Instant::now())
                .0;
            let dynamic = dynamic && std::mem::replace(&mut self.ambient, ambient) != ambient;
            if was.light_text != self.ink.light_text {
                // With the first colours read as it opens there is nothing to turn from yet.
                if was.ambient > 0.0 {
                    self.turn = Some(InkTurn {
                        from: pixels.clone(),
                        since: Instant::now(),
                    });
                }
                self.redraw();
            } else if (dynamic || (!fused && busy != self.busy)) && !self.in_frames {
                self.present_dirty(false, None, false);
            }
        }
    }

    /// Keeps the picture of a page the panel has turned away from, which is still in its pixels.
    fn take_page_left(&mut self) {
        let Some(left) = self.controller.page_left() else {
            return;
        };
        let PanelPresenter::Shader { shader, pixels } = &mut self.presenter else {
            return;
        };
        let size = (self.win_rect.width as usize, self.win_rect.height as usize);
        let gone = picture_of(
            pixels,
            size,
            (self.cap_x, self.cap_y),
            &left,
            &self.page_gone,
        );
        let _ = shader.set_going(gone.at, &gone.pixels);
        self.page_gone = gone;
    }

    /// Draws the panel's full content into the presenter's pixels.
    fn draw_content(&mut self) {
        let _ = self.draw_content_region(None);
    }

    /// Draws either the full panel (`dirty == None`) or only the card-local rectangle
    /// `dirty == Some(r)` (on the GPU shader path), returning the window-local `ScreenRect`
    /// to upload via `D3D11_BOX` (`None` = upload full texture).
    fn draw_content_region(&mut self, dirty: Option<UiRect>) -> Option<ScreenRect> {
        let w = self.win_rect.width as usize;
        let h = self.win_rect.height as usize;
        let is_shader = matches!(self.presenter, PanelPresenter::Shader { .. });
        let dark = self.dark_content();
        self.take_page_left();

        if is_shader && let Some(card_rect) = dirty {
            let x0 = ((self.cap_x + card_rect.x).floor() as i32).clamp(0, w as i32);
            let y0 = ((self.cap_y + card_rect.y).floor() as i32).clamp(0, h as i32);
            let x1 = ((self.cap_x + card_rect.right()).ceil() as i32).clamp(0, w as i32);
            let y1 = ((self.cap_y + card_rect.bottom()).ceil() as i32).clamp(0, h as i32);
            if x1 <= x0 || y1 <= y0 {
                return Some(ScreenRect::new(0, 0, 0, 0));
            }
            let dst = match &mut self.presenter {
                PanelPresenter::Shader { pixels, .. } | PanelPresenter::Layered { pixels, .. } => {
                    pixels.as_mut_slice()
                }
            };
            let (ux0, ux1) = (x0 as usize, x1 as usize);
            for py in y0 as usize..y1 as usize {
                dst[py * w + ux0..py * w + ux1].fill(0);
            }
            let mut clip = [x0 as f32, y0 as f32, x1 as f32, y1 as f32];
            if self.controller.clips_to_body()
                && let Some(b) = self.controller.glass_body()
            {
                let (cx, cy) = (b.center[0] + self.cap_x, b.center[1] + self.cap_y);
                let [hw, hh] = b.half_size;
                clip = [
                    clip[0].max(cx - hw),
                    clip[1].max(cy - hh),
                    clip[2].min(cx + hw),
                    clip[3].min(cy + hh),
                ];
            }
            let mut canvas = PanelCanvas {
                buf: dst,
                w,
                h,
                ox: self.cap_x,
                oy: self.cap_y,
                scale: self.scale,
                dark,
                fonts: &mut self.fonts,
                accent: xrgb_to_rgb(self.palette.accent),
                ink: 1.0,
                clip: Some(clip),
                // Preserve full-panel `self.hover_zones` on partial redraws.
                hot: Vec::new(),
            };
            self.controller.draw(&mut canvas, self.hover_pt);
            return Some(ScreenRect::new(x0, y0, x1 - x0, y1 - y0));
        }

        let mut tiles = [GlassTile::default(); MAX_GLASS_TILES];
        let tile_count = if is_shader {
            0
        } else {
            self.window_tiles(&mut tiles)
        };
        let card = self.body();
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
            let pieces = if tile_count > 0 {
                &tiles[..tile_count]
            } else {
                std::slice::from_ref(&card)
            };
            for py in 0..h {
                for px in 0..w {
                    let d = pieces.iter().fold(f32::MAX, |d, t| {
                        d.min(sd_rounded_box(
                            px as f32 + 0.5 - t.center[0],
                            py as f32 + 0.5 - t.center[1],
                            t.half_size[0],
                            t.half_size[1],
                            t.radius,
                        ))
                    });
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
            // Content shows only inside the glass while it pours out or gathers back.
            let clips = !is_shader || self.controller.clips_to_body();
            let clip = self.controller.glass_body().filter(|_| clips).map(|b| {
                let (cx, cy) = (b.center[0] + self.cap_x, b.center[1] + self.cap_y);
                let [hw, hh] = b.half_size;
                [cx - hw, cy - hh, cx + hw, cy + hh]
            });
            let mut canvas = PanelCanvas {
                buf: dst,
                w,
                h,
                ox: self.cap_x,
                oy: self.cap_y,
                scale: self.scale,
                dark,
                fonts: &mut self.fonts,
                accent: xrgb_to_rgb(self.palette.accent),
                ink: 1.0,
                clip,
                hot: {
                    let mut hot = std::mem::take(&mut self.hover_zones);
                    hot.clear();
                    hot
                },
            };
            self.controller.draw(&mut canvas, self.hover_pt);
            self.hover_zones = canvas.hot;
        }
        None
    }

    fn inside_card(&self, lx: f32, ly: f32) -> bool {
        lx >= 0.0 && lx <= self.cap_w && ly >= 0.0 && ly <= self.cap_h
    }
}

/// Whether a drawing that asked about the pointer over `zones` comes out the same with the
/// pointer at `a` as at `b`: both over the same ones of them.
fn hover_draws_alike(zones: &[UiRect], a: Option<(f32, f32)>, b: Option<(f32, f32)>) -> bool {
    let over = |pt: Option<(f32, f32)>, r: &UiRect| pt.is_some_and(|(x, y)| r.contains(x, y));
    zones.iter().all(|r| over(a, r) == over(b, r))
}

static PANEL_CLASS_REG: OnceLock<()> = OnceLock::new();
/// The longest a running animation goes without a frame, whatever its swap chain says.
const FRAME_STALL: Duration = Duration::from_millis(50);
/// `WM_MOUSELEAVE` (winuser.h), which the `windows` crate keeps in a feature this crate omits.
const WM_MOUSELEAVE: u32 = 0x02A3;
const PANEL_TIMER_ID: usize = 99;
/// Fetches what was read behind the panel (`PanelRuntime::follow_ink`) while it draws no frames.
const INK_TIMER_ID: usize = 100;
const INK_TIMER_MS: u32 = 40;
/// Posted to a panel by what it watches on another thread (`PanelWake`).
const WM_APP_PANEL_WAKE: u32 = 0x8000 + 48;

/// Wakes an open panel from another thread: its `on_wake` runs on the panel's own thread.
#[derive(Clone, Copy)]
struct PanelWake(isize);

impl PanelWake {
    fn wake(self) {
        // SAFETY: Posting needs no ownership; a panel already gone just fails to take it.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.0 as *mut c_void)),
                WM_APP_PANEL_WAKE,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
}

/// The bar item under `(x, y)` on screen that scrubbing would switch to: not the one open.
fn scrub_target_at(
    targets: &[BarScrubTarget],
    current: Option<TopBarItemId>,
    (x, y): (i32, i32),
) -> Option<TopBarItemId> {
    targets
        .iter()
        .find(|target| target.screen_rect.contains(x, y))
        .map(|target| target.item_id)
        .filter(|&item| Some(item) != current)
}

/// How far past the turn of a second the clock's timer aims, so it never wakes just before.
const SECOND_SLACK_MS: u32 = 15;

/// How long from a reading `millisecond` into its second until just past the next one.
fn ms_to_next_second(millisecond: u16) -> u32 {
    1000 - u32::from(millisecond.min(999)) + SECOND_SLACK_MS
}

/// Scrubbing along the top bar without polling the pointer: the bar's windows share this
/// thread, so the pointer's moves over them (and over the panel) come through the panel's own
/// message loop and are read here before they are dispatched. A move onto another bar item
/// closes the panel for that item's.
fn scrub_on_move(rt: &mut PanelRuntime<'_>, msg: &MSG) {
    if msg.message != WM_MOUSEMOVE
        || rt.dragging
        || !rt.controller.supports_scrub()
        || rt.done.load(Ordering::Acquire)
    {
        return;
    }
    if let Some(item) = scrub_target_at(rt.scrub_targets, rt.scrub_current, (msg.pt.x, msg.pt.y)) {
        rt.outcome = PanelOutcome::ScrubTo(item);
        rt.done.store(true, Ordering::Release);
    }
}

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
        WM_NCHITTEST => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32 - rt.win_rect.x;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 - rt.win_rect.y;
            let (lx, ly) = (x as f32 - rt.cap_x, y as f32 - rt.cap_y);
            if !rt.inside_card(lx, ly) && rt.controller.passes_click(lx, ly) {
                return LRESULT(HTTRANSPARENT as isize);
            }
        }
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME => {
            if let PanelPresenter::Shader { shader, .. } = &mut rt.presenter {
                let _ = shader.present_backdrop();
            }
            rt.follow_ink();
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == INK_TIMER_ID {
                // SAFETY: This thread's own timer.
                let _ = unsafe { KillTimer(Some(hwnd), INK_TIMER_ID) };
                rt.follow_ink();
            }
            if wparam.0 == PANEL_TIMER_ID {
                if rt.controller.on_timer() {
                    rt.redraw();
                }
                // The panel may time its next tick afresh.
                unsafe {
                    match rt.controller.wants_timer_ms() {
                        Some(ms) => {
                            let _ = SetTimer(Some(hwnd), PANEL_TIMER_ID, ms, None);
                        }
                        None => {
                            let _ = KillTimer(Some(hwnd), PANEL_TIMER_ID);
                        }
                    }
                }
            }
            return LRESULT(0);
        }
        WM_APP_PANEL_WAKE => {
            if rt.controller.on_wake() {
                rt.redraw();
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let lx = x - rt.cap_x;
            let ly = y - rt.cap_y;
            if !rt.tracking_leave {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                rt.tracking_leave = unsafe { TrackMouseEvent(&mut track) }.is_ok();
            }
            if rt.dragging {
                if rt.last_hover_render.elapsed() >= Duration::from_millis(8) {
                    let dirty = rt.controller.drag_dirty(lx, ly);
                    if dirty.is_dirty() {
                        rt.last_hover_render = Instant::now();
                        rt.redraw_dirty(dirty);
                    }
                }
                return LRESULT(0);
            }
            let next_hover = rt.inside_card(lx, ly).then_some((lx, ly));
            if next_hover == rt.hover_pt {
                return LRESULT(0);
            }
            if hover_draws_alike(&rt.hover_zones, rt.hover_pt, next_hover) {
                // Still over what it was over: the panel hears of the move (its springs may
                // follow the pointer), but nothing it drew has changed, so nothing is redrawn.
                rt.hover_pt = next_hover;
                rt.controller.on_hover(next_hover);
            } else if next_hover.is_none()
                || rt.in_frames
                || rt.last_hover_render.elapsed() >= Duration::from_millis(16)
            {
                rt.hover_pt = next_hover;
                rt.last_hover_render = Instant::now();
                rt.controller.on_hover(next_hover);
                rt.redraw();
            }
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            rt.tracking_leave = false;
            if rt.hover_pt.is_some() && !rt.dragging {
                let alike = hover_draws_alike(&rt.hover_zones, rt.hover_pt, None);
                rt.hover_pt = None;
                rt.controller.on_hover(None);
                if !alike {
                    rt.redraw();
                }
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
                PanelAction::Redraw => rt.redraw(),
                PanelAction::SetTheme(mode) => rt.set_theme(mode),
                PanelAction::Close(outcome) => {
                    rt.outcome = outcome;
                    rt.done.store(true, Ordering::Release);
                }
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if rt.dragging {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let lx = x - rt.cap_x;
                let ly = y - rt.cap_y;
                rt.dragging = false;
                rt.controller.on_drag_end();
                match rt.controller.on_release(lx, ly) {
                    PanelAction::None => rt.redraw(),
                    PanelAction::Redraw => rt.redraw(),
                    PanelAction::SetTheme(mode) => rt.set_theme(mode),
                    PanelAction::Close(outcome) => {
                        rt.outcome = outcome;
                        rt.done.store(true, Ordering::Release);
                    }
                }
            }
            return LRESULT(0);
        }
        WM_XBUTTONDOWN => {
            let btn = ((wparam.0 >> 16) & 0xFFFF) as u16;
            let delta = match btn {
                1 => -1,
                2 => 1,
                _ => 0,
            };
            if delta != 0 {
                match rt.controller.on_navigate_history(delta) {
                    PanelAction::None => {}
                    PanelAction::Redraw => rt.redraw(),
                    PanelAction::SetTheme(mode) => rt.set_theme(mode),
                    PanelAction::Close(outcome) => {
                        rt.outcome = outcome;
                        rt.done.store(true, Ordering::Release);
                    }
                }
                return LRESULT(1);
            }
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let lx = x - rt.cap_x;
            let ly = y - rt.cap_y;
            if !rt.inside_card(lx, ly) {
                rt.outcome = PanelOutcome::Closed;
                rt.done.store(true, Ordering::Release);
                return LRESULT(0);
            }
            match rt.controller.on_right_click(lx, ly) {
                PanelAction::None => {}
                PanelAction::Redraw => rt.redraw(),
                PanelAction::SetTheme(mode) => rt.set_theme(mode),
                PanelAction::Close(outcome) => {
                    rt.outcome = outcome;
                    rt.done.store(true, Ordering::Release);
                }
            }
            return LRESULT(0);
        }
        WM_MOUSEWHEEL => {
            if rt.dragging {
                return LRESULT(0);
            }
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            if rt.controller.on_wheel(delta * 3.0) {
                rt.redraw();
            }
            return LRESULT(0);
        }
        WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_LEFT.0 || vk == VK_RIGHT.0 {
                let delta = if vk == VK_LEFT.0 { -1 } else { 1 };
                match rt.controller.on_navigate_history(delta) {
                    PanelAction::None => {}
                    PanelAction::Redraw => rt.redraw(),
                    PanelAction::SetTheme(mode) => rt.set_theme(mode),
                    PanelAction::Close(outcome) => {
                        rt.outcome = outcome;
                        rt.done.store(true, Ordering::Release);
                    }
                }
                return LRESULT(0);
            }
            // Let system keys (Alt+F4, Alt+Space) keep their OS defaults.
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_BROWSER_BACK.0 || vk == VK_BROWSER_FORWARD.0 {
                let delta = if vk == VK_BROWSER_BACK.0 { -1 } else { 1 };
                match rt.controller.on_navigate_history(delta) {
                    PanelAction::None => {}
                    PanelAction::Redraw => rt.redraw(),
                    PanelAction::SetTheme(mode) => rt.set_theme(mode),
                    PanelAction::Close(outcome) => {
                        rt.outcome = outcome;
                        rt.done.store(true, Ordering::Release);
                    }
                }
                return LRESULT(0);
            }
            let ctrl_down = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
            if ctrl_down && (vk == VK_OEM_4.0 || vk == VK_OEM_6.0) {
                let delta = if vk == VK_OEM_4.0 { -1 } else { 1 };
                match rt.controller.on_navigate_history(delta) {
                    PanelAction::None => {}
                    PanelAction::Redraw => rt.redraw(),
                    PanelAction::SetTheme(mode) => rt.set_theme(mode),
                    PanelAction::Close(outcome) => {
                        rt.outcome = outcome;
                        rt.done.store(true, Ordering::Release);
                    }
                }
                return LRESULT(0);
            }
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
                    PanelAction::Redraw => rt.redraw(),
                    PanelAction::SetTheme(mode) => rt.set_theme(mode),
                    PanelAction::Close(o) => {
                        rt.outcome = o;
                        rt.done.store(true, Ordering::Release);
                    }
                }
                return LRESULT(0);
            }
            match rt.controller.on_key(vk) {
                PanelAction::None => {}
                PanelAction::Redraw => rt.redraw(),
                PanelAction::SetTheme(mode) => rt.set_theme(mode),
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
                rt.redraw();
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
        WM_APP_DISMISS_POPUP => {
            // A click on the Dock or the top bar closes the panel: at once when something opens
            // in its place, with its own closing motion when its item was clicked again.
            rt.outcome = PanelOutcome::Closed;
            rt.dismissed = wparam.0 == 0;
            rt.done.store(true, Ordering::Release);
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

/// Plays a panel's frames at the display's pace (its fade, and its own animations), then
/// returns once they have settled, so an idle panel draws nothing.
///
/// Input stays live meanwhile: messages are dispatched to the window procedure as usual, and a
/// redraw they ask for lands on the next frame. While open (`open_done` given), closing the panel
/// ends the frames at once. While closing (`None`), the panel no longer takes input and the
/// frames end with the fade out.
fn run_frames(
    rt_ptr: *mut PanelRuntime<'_>,
    waitable: Option<HANDLE>,
    clock: Option<&DisplayClock>,
    open_done: Option<&AtomicBool>,
) {
    let started = Instant::now();
    let mut last = started;
    let mut frames = 0u32;
    let mut worst_gap = Duration::ZERO;
    // SAFETY: No `DispatchMessageW` is active here, so this is the runtime's only borrow.
    let fading_at_start = unsafe {
        (*rt_ptr).in_frames = true;
        (*rt_ptr).fade.is_running()
    };
    // Each frame waits for the swap chain to take one (it wakes on the display's refresh after
    // a VSync present), as the menus do; input wakes the wait too and is dispatched first. On a
    // display that refreshes at a pace of its own, `clock` is waited for instead.
    let waitable = waitable.map(|chain| clock.map_or(chain, DisplayClock::handle));
    let mut frame_slot = waitable.is_none();
    let hr_timer = waitable.is_none().then(HighResTimer::new).flatten();
    let frame_period = primary_refresh_period();
    let mut next_frame_at = started;
    'frames: loop {
        // The window procedure only borrows the runtime within `DispatchMessageW`. A queue that
        // never empties (the pointer moving over the Dock) gives way to the frame in time.
        let pumped = pump_for_frame(|msg| {
            if open_done.is_some() {
                // SAFETY: Read before dispatching, outside the window procedure's borrow.
                scrub_on_move(unsafe { &mut *rt_ptr }, msg);
            }
            // SAFETY: Dispatches this thread's own message.
            unsafe {
                let _ = TranslateMessage(msg);
                DispatchMessageW(msg);
            }
            true
        });
        if pumped == Pump::Quit {
            if let Some(done) = open_done {
                done.store(true, Ordering::Release);
            }
            break 'frames;
        }
        if open_done.is_some_and(|done| done.load(Ordering::Acquire)) {
            break;
        }
        if let Some(handle) = waitable
            && !frame_slot
        {
            // The swap chain is asked first, so queued messages never keep a ready frame
            // waiting, and a frame comes at least every `FRAME_STALL` whatever it says.
            if let Some(clock) = clock {
                clock.arm();
            }
            // SAFETY: The swap chain or the clock owns `handle` for the panel's lifetime.
            frame_slot = unsafe { WaitForSingleObject(handle, 0) } == WAIT_OBJECT_0
                || last.elapsed() >= FRAME_STALL;
            if !frame_slot {
                // SAFETY: As above.
                let wait = unsafe {
                    MsgWaitForMultipleObjectsEx(
                        Some(&[handle]),
                        100,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    )
                };
                // A frame slot, or no wake-up within 100 ms (never stall the frames).
                frame_slot = wait == WAIT_OBJECT_0 || wait == WAIT_TIMEOUT;
                continue;
            }
        } else if waitable.is_none() {
            // CPU fallback pacing via `HighResTimer` + `MsgWaitForMultipleObjectsEx` so input
            // messages wake immediately instead of blocking behind `std::thread::sleep`.
            let now = Instant::now();
            if now < next_frame_at {
                let remaining = next_frame_at - now;
                if let Some(handle) = hr_timer.as_ref().and_then(|timer| timer.arm(remaining)) {
                    // SAFETY: `handle` is owned by `hr_timer` for the duration of `run_frames`.
                    let _ = unsafe {
                        MsgWaitForMultipleObjectsEx(
                            Some(&[handle]),
                            100,
                            QS_ALLINPUT,
                            MWMO_INPUTAVAILABLE,
                        )
                    };
                } else {
                    let wait_ms = (remaining.as_millis() as u32).clamp(1, 50);
                    // SAFETY: Message-aware wait with no kernel handles; wakes immediately on input.
                    let _ = unsafe {
                        MsgWaitForMultipleObjectsEx(None, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                    };
                }
                continue;
            }
            next_frame_at = now + frame_period;
        }
        frame_slot = waitable.is_none();
        let now = Instant::now();
        let dt = (now - last).as_secs_f32().min(0.025);
        worst_gap = worst_gap.max(now - last);
        last = now;
        // SAFETY: No `DispatchMessageW` is active here, so this is the runtime's only borrow.
        let runtime = unsafe { &mut *rt_ptr };
        let fading = runtime.step_fade(dt);
        let animating = runtime.controller.is_animating();
        let anim_dirty = if animating {
            runtime.controller.animate_dirty(dt)
        } else {
            ContentDirty::None
        };
        let dirty = std::mem::replace(&mut runtime.dirty, ContentDirty::None).merge(anim_dirty);
        match dirty {
            ContentDirty::None => {
                runtime.present_dirty(false, None, true);
            }
            ContentDirty::Rect(r) => {
                let upload_rect = runtime.draw_content_region(Some(r));
                runtime.present_dirty(true, upload_rect, true);
            }
            ContentDirty::All => {
                runtime.draw_content();
                runtime.present_dirty(true, None, true);
            }
        }
        frames += 1;
        runtime.follow_ink();
        let settled = if open_done.is_some() {
            !fading
                && !runtime.controller.is_animating()
                && !runtime.dirty.is_dirty()
                && runtime.turn.is_none()
        } else {
            !fading
        };
        if settled {
            crate::probe_dwm_visual::capture_log(&format!(
                "panel_frames: {} in {frames} frames, {:.0} ms, worst gap {:.1} ms",
                match (open_done.is_some(), fading_at_start) {
                    (false, _) => "fade out",
                    (true, true) => "fade in",
                    (true, false) => "animation",
                },
                started.elapsed().as_secs_f32() * 1000.0,
                worst_gap.as_secs_f32() * 1000.0
            ));
            break;
        }
    }
    // SAFETY: As above; the loop's borrow has ended.
    let runtime = unsafe { &mut *rt_ptr };
    runtime.in_frames = false;
    if open_done.is_some() {
        runtime.follow_ink();
    }
    let trailing = std::mem::replace(&mut runtime.dirty, ContentDirty::None);
    if trailing.is_dirty() && open_done.is_some_and(|done| !done.load(Ordering::Acquire)) {
        runtime.redraw_dirty(trailing);
    }
}

/// `on_theme` applies a theme the panel picks to the shell while it stays open (Control
/// Center's Appearance switch); `None` for panels that pick none.
#[allow(clippy::too_many_arguments)]
fn run_glass_panel<'a>(
    anchor: (i32, i32),
    placement: AnchorPlacement,
    centered_in_monitor: bool,
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &'a [BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    controller: &'a mut dyn GlassPanelController,
    on_theme: Option<&'a dyn Fn(DockThemeMode)>,
) -> PanelOutcome {
    ensure_panel_class();
    let hands_back_foreground = backdrop.hands_back_foreground;
    let scale = dpi_scale.clamp(1.0, 2.5);
    let (dip_w, dip_h) = controller.size_dip();
    let cap_w = (dip_w * scale).round() as i32;
    let cap_h = (dip_h * scale).round() as i32;
    let shadow_pad = (28.0 * scale).round() as i32;
    let margin = (8.0 * scale).round() as i32;
    let gap = (4.0 * scale).round() as i32;

    let (cap_screen_x, cap_screen_y) = if let Some(origin) = controller.card_origin() {
        origin
    } else if centered_in_monitor {
        (
            monitor_rect.x + (monitor_rect.width - cap_w) / 2,
            monitor_rect.y + ((monitor_rect.height as f32) * 0.22).round() as i32,
        )
    } else {
        let (ox, oy, _) =
            compute_menu_origin(anchor, (cap_w, cap_h), monitor_rect, placement, margin, gap);
        (ox, oy)
    };

    let [pad_l, pad_t, pad_r, pad_b] = controller.window_pads().unwrap_or([shadow_pad; 4]);
    let win_w = cap_w + pad_l + pad_r;
    let win_h = cap_h + pad_t + pad_b;
    let win_rect = ScreenRect::new(cap_screen_x - pad_l, cap_screen_y - pad_t, win_w, win_h);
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
        let Ok(dib) = DibSurface::new(win_w as u32, win_h as u32) else {
            let _ = unsafe { DestroyWindow(hwnd) };
            return PanelOutcome::Closed;
        };
        (
            hwnd,
            PanelPresenter::Layered {
                dib,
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
    // The same palette as the menus, so the user's glass settings reach the panels too.
    let palette = MenuPalette::for_dock_theme(theme);
    let corner_r = (controller.corner_radius_dip() * scale).round();
    let waitable = match &presenter {
        PanelPresenter::Shader { shader, .. } => shader.waitable_handle(),
        PanelPresenter::Layered { .. } => None,
    };
    let clock = DisplayClock::of(monitor_rect);
    // Scrubbing the top bar needs no timer: `scrub_on_move` reads the pointer's moves.
    let timer_ms = controller.wants_timer_ms();
    // A panel whose glass grows in by itself needs no fade in on top.
    let fades_in = !backdrop.instant_open && !controller.morphs_open();

    let mut runtime = PanelRuntime {
        hwnd,
        win_rect,
        cap_x: pad_l as f32,
        cap_y: pad_t as f32,
        cap_w: cap_w as f32,
        cap_h: cap_h as f32,
        corner_r,
        scale,
        theme: theme.clone(),
        palette,
        fonts: PanelFonts::new(scale),
        presenter,
        controller,
        on_theme,
        scrub_targets,
        scrub_current,
        ink: GlassInk::of_theme(theme),
        busy: 0.0,
        busy_easing: Easing::default(),
        ambient: 0.0,
        ambient_easing: Easing::default(),
        turn: None,
        turning: Vec::new(),
        page_gone: PagePicture::default(),
        hover_pt: None,
        hover_zones: Vec::new(),
        last_hover_render: Instant::now(),
        dragging: false,
        outcome: PanelOutcome::Closed,
        done: Arc::clone(&done),
        opened_at: Instant::now(),
        dock_material: backdrop.dock_material,
        fade: if fades_in {
            PanelFade::Opening(0.0)
        } else {
            PanelFade::Shown
        },
        in_frames: false,
        dirty: ContentDirty::None,
        tracking_leave: false,
        dismissed: false,
    };

    if matches!(runtime.presenter, PanelPresenter::Layered { .. }) {
        runtime.controller.without_gpu();
    }
    runtime.controller.wake_with(PanelWake(hwnd.0 as isize));
    runtime
        .controller
        .on_open(!backdrop.instant_open, (cap_screen_x, cap_screen_y));
    runtime.render_and_present();

    let controller_insists = runtime.controller.insists_on_foreground();
    let rt_ptr: *mut PanelRuntime<'_> = &mut runtime;
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, rt_ptr as isize);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
        let _ = SetForegroundWindow(hwnd);
        if controller_insists && GetForegroundWindow() != hwnd {
            crate::tracker::take_foreground(hwnd);
        }
        (*rt_ptr).controller.on_shown();
        let _ = SetFocus(Some(hwnd));
        if let Some(ms) = timer_ms {
            let _ = SetTimer(Some(hwnd), PANEL_TIMER_ID, ms, None);
        }
    }
    // Start the activation grace window only after first render + ShowWindow so GPU shader
    // initialization cannot eat into the grace period and cause premature focus-loss dismissal.
    runtime.opened_at = Instant::now();

    let mut msg = MSG::default();
    if fades_in {
        run_frames(rt_ptr, waitable, clock.as_ref(), Some(&done));
    }
    while !done.load(Ordering::Acquire) {
        // SAFETY: No `DispatchMessageW` is active here, so this is the runtime's only borrow.
        if unsafe {
            (*rt_ptr).controller.is_animating()
                || (*rt_ptr).dirty.is_dirty()
                || (*rt_ptr).turn.is_some()
        } {
            // A hover, a press, a toggle or what is behind set the panel moving: play it, then idle again.
            run_frames(rt_ptr, waitable, clock.as_ref(), Some(&done));
            continue;
        }
        let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if ret.0 <= 0 {
            if msg.message == WM_QUIT {
                unsafe { PostQuitMessage(msg.wParam.0 as i32) };
            }
            break;
        }
        // SAFETY: Read before dispatching, outside the window procedure's borrow.
        scrub_on_move(unsafe { &mut *rt_ptr }, &msg);
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let outcome = runtime.outcome.clone();
    unsafe {
        let _ = KillTimer(Some(hwnd), PANEL_TIMER_ID);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
    }
    // Scrubbing swaps panels at once, as it swaps menus, and the Dock's menu takes the panel's
    // place at once; any other close plays the panel's own closing motion, or fades it out.
    if !runtime.dismissed
        && !matches!(
            outcome,
            PanelOutcome::ScrubTo(_) | PanelOutcome::NavigateHorizontal(_)
        )
    {
        runtime.fade = match runtime.controller.on_close() {
            Some(duration) => PanelFade::Gathering {
                elapsed: 0.0,
                duration,
                fades: runtime.controller.fades_closing(),
            },
            None => runtime.fade.closing_from(),
        };
        run_frames(&raw mut runtime, waitable, clock.as_ref(), None);
    }
    if hands_back_foreground {
        // A top-bar panel keeps the foreground in Mako as it closes: the next popup takes it
        // over, or the caller hands it back to the app.
        park_foreground_for_next_popup();
    }
    unsafe {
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
            format!(
                "{} {}",
                format_remaining_time(secs),
                str_tbl.remaining_suffix
            )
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
            let hovered = c.over(hover_pt, r);
            if active {
                c.fill_rounded_rect(r, 9.0 * s, c.accent_rgb(), 0.92);
                c.draw_text(
                    label,
                    r,
                    FontRole::Small,
                    TextAlign::Center,
                    (255, 255, 255),
                    0.98,
                );
            } else {
                c.draw_card(r, 9.0 * s, hovered);
                c.draw_text(
                    label,
                    r,
                    FontRole::Small,
                    TextAlign::Center,
                    c.text_rgb(),
                    0.94,
                );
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
        None,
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

    /// A PC without Wi-Fi: its wired connection, then a link to the network settings.
    fn draw_wired(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 14.0 * s;
        let inner_w = 300.0 * s - pad * 2.0;
        self.toggle_rect = UiRect::new(0.0, 0.0, 0.0, 0.0);
        self.net_rects.clear();
        let connected = matches!(self.status.kind, NetworkKind::Ethernet);
        let badge = (pad + 13.0 * s, pad + 20.0 * s);
        c.fill_circle(
            badge.0,
            badge.1,
            13.0 * s,
            if connected {
                c.accent_rgb()
            } else {
                c.hover_rgb()
            },
            if connected { 0.95 } else { 0.14 },
        );
        let ink = if connected {
            (255, 255, 255)
        } else {
            c.text_rgb()
        };
        c.draw_glyph(PanelGlyph::Ethernet, badge.0, badge.1, 16.0 * s, ink, 1.0);
        let text_x = pad + 34.0 * s;
        c.draw_text(
            str_tbl.ethernet_title,
            UiRect::new(text_x, pad + 1.0 * s, inner_w - 34.0 * s, 20.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );
        c.draw_text(
            if connected {
                str_tbl.connected_label
            } else {
                str_tbl.disconnected
            },
            UiRect::new(text_x, pad + 21.0 * s, inner_w - 34.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );
        let y = pad + 50.0 * s;
        c.draw_divider(pad, pad + inner_w, y);
        let srect = UiRect::new(pad - 4.0 * s, y + 10.0 * s, inner_w + 8.0 * s, 28.0 * s);
        self.settings_rect = srect;
        if c.over(hover_pt, srect) {
            c.fill_rounded_rect(srect, 8.0 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_text(
            str_tbl.network_settings,
            UiRect::new(srect.x + 4.0 * s, srect.y, srect.w - 8.0 * s, srect.h),
            FontRole::Regular,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );
    }
}

impl GlassPanelController for NetworkPanel {
    fn size_dip(&self) -> (f32, f32) {
        if !self.status.wifi_supported {
            return (300.0, 116.0);
        }
        let rows = self.status.available_networks.len().clamp(1, 6) as f32;
        (300.0, 128.0 + rows * 32.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 14.0 * s;
        let inner_w = 300.0 * s - pad * 2.0;
        if !self.status.wifi_supported {
            self.draw_wired(c, hover_pt);
            return;
        }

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
                let hovered = c.over(hover_pt, row);
                if hovered {
                    c.fill_rounded_rect(row, 8.0 * s, c.hover_rgb(), c.hover_alpha());
                }
                let badge_cx = row.x + 15.0 * s;
                let badge_cy = row.cy();
                c.fill_circle(
                    badge_cx,
                    badge_cy,
                    11.0 * s,
                    if net.connected {
                        c.accent_rgb()
                    } else {
                        c.hover_rgb()
                    },
                    if net.connected { 0.92 } else { 0.14 },
                );
                draw_wifi(
                    c.buf,
                    (c.w, c.h),
                    (c.ox + badge_cx, c.oy + badge_cy),
                    s * 0.86,
                    net.signal_pct,
                    if net.connected { (255, 255, 255) } else { c.text_rgb() },
                    0.96,
                    0.0,
                );
                c.draw_text(
                    &net.ssid,
                    UiRect::new(row.x + 34.0 * s, row.y, row.w - 72.0 * s, row.h),
                    if net.connected {
                        FontRole::Semibold
                    } else {
                        FontRole::Regular
                    },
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
                    if net.connected {
                        c.accent_rgb()
                    } else {
                        c.muted_rgb()
                    },
                    0.94,
                );
                y += 32.0 * s;
            }
        }

        c.draw_divider(pad, pad + inner_w, y + 4.0 * s);
        let srect = UiRect::new(pad - 4.0 * s, y + 10.0 * s, inner_w + 8.0 * s, 28.0 * s);
        self.settings_rect = srect;
        if c.over(hover_pt, srect) {
            c.fill_rounded_rect(srect, 8.0 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_text(
            str_tbl.network_settings,
            // In line with the rows above (the hover pill reaches 4 dip past them).
            UiRect::new(srect.x + 4.0 * s, srect.y, srect.w - 8.0 * s, srect.h),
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
            open_shell_target(if self.status.wifi_supported {
                "ms-settings:network-wifi"
            } else {
                "ms-settings:network-ethernet"
            });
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
        None,
    )
}

// ===========================================================================
// 3. Control Center: separate Liquid Glass modules, as macOS Tahoe draws it
// ===========================================================================

/// A spring toward `target`, stepped at a fixed rate so it moves the same at any frame rate.
#[derive(Clone, Copy, Debug, Default)]
struct Spring {
    value: f32,
    velocity: f32,
    target: f32,
}

impl Spring {
    const fn at(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
        }
    }

    fn is_moving(&self) -> bool {
        (self.value - self.target).abs() > 1.0e-3 || self.velocity.abs() > 1.0e-2
    }

    /// Advances `dt` seconds with `stiffness` (per s²) and `damping` (1 is critical, with no
    /// overshoot; less bounces), then rests exactly on the target once it is close.
    fn step(&mut self, dt: f32, stiffness: f32, damping: f32) {
        if self.is_moving() {
            spring_substep(
                &mut self.value,
                &mut self.velocity,
                self.target,
                stiffness,
                damping,
                dt.clamp(0.0, 0.05),
            );
        }
        if !self.is_moving() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// How one piece of Control Center moves: hover and press, and for a toggle its state.
#[derive(Clone, Copy, Debug, Default)]
struct Motion {
    hover: Spring,
    press: Spring,
    on: Spring,
    /// A jelly kick when a toggle flips, resting at 0.
    pop: Spring,
}

impl Motion {
    fn new(on: bool) -> Self {
        Self {
            on: Spring::at(if on { 1.0 } else { 0.0 }),
            ..Self::default()
        }
    }

    fn set_on(&mut self, on: bool) {
        self.on.target = if on { 1.0 } else { 0.0 };
        self.pop.velocity += 7.0;
    }

    fn step(&mut self, dt: f32) {
        self.hover.step(dt, 380.0, 1.0);
        self.press.step(dt, 900.0, 1.0);
        self.on.step(dt, 320.0, 0.86);
        self.pop.step(dt, 420.0, 0.36);
    }

    fn is_moving(&self) -> bool {
        self.hover.is_moving()
            || self.press.is_moving()
            || self.on.is_moving()
            || self.pop.is_moving()
    }
}

/// What a toggle module's disc shows.
#[derive(Clone, Copy, Debug)]
enum ToggleGlyph {
    Symbol(PanelGlyph),
    /// The sun or the moon, morphing between them.
    Appearance,
}

/// Control Center's modules, each its own piece of glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CcTile {
    Wifi,
    Bluetooth,
    Media,
    Focus,
    Appearance,
    Display,
    Sound,
}

impl CcTile {
    const ALL: [Self; 7] = [
        Self::Wifi,
        Self::Bluetooth,
        Self::Media,
        Self::Focus,
        Self::Appearance,
        Self::Display,
        Self::Sound,
    ];

    /// The module's place in DIPs from the panel's top-left, and its corner radius.
    fn frame(self) -> (UiRect, f32) {
        const COL: f32 = ControlCenterPanel::COL;
        const GAP: f32 = ControlCenterPanel::GAP;
        const CAPSULE: f32 = ControlCenterPanel::CAPSULE_H;
        const SLIDER: f32 = ControlCenterPanel::SLIDER_H;
        const RIGHT: f32 = COL + GAP;
        const ROW2: f32 = CAPSULE * 2.0 + GAP * 2.0;
        const ROW3: f32 = ROW2 + CAPSULE + GAP;
        match self {
            Self::Wifi => (UiRect::new(0.0, 0.0, COL, CAPSULE), CAPSULE * 0.5),
            Self::Bluetooth => (UiRect::new(0.0, CAPSULE + GAP, COL, CAPSULE), CAPSULE * 0.5),
            Self::Media => (UiRect::new(RIGHT, 0.0, COL, CAPSULE * 2.0 + GAP), 28.0),
            Self::Focus => (UiRect::new(0.0, ROW2, COL, CAPSULE), CAPSULE * 0.5),
            Self::Appearance => (UiRect::new(RIGHT, ROW2, COL, CAPSULE), CAPSULE * 0.5),
            Self::Display => (
                UiRect::new(0.0, ROW3, ControlCenterPanel::WIDTH, SLIDER),
                26.0,
            ),
            Self::Sound => (
                UiRect::new(0.0, ROW3 + SLIDER + GAP, ControlCenterPanel::WIDTH, SLIDER),
                26.0,
            ),
        }
    }

    /// Whether the module is a toggle, which squishes when pressed.
    fn is_toggle(self) -> bool {
        matches!(
            self,
            Self::Wifi | Self::Bluetooth | Self::Focus | Self::Appearance
        )
    }
}

/// Control Center's round buttons inside its modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CcButton {
    Previous,
    PlayPause,
    Next,
    Output,
    Mute,
}

impl CcButton {
    const ALL: [Self; 5] = [
        Self::Previous,
        Self::PlayPause,
        Self::Next,
        Self::Output,
        Self::Mute,
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragSlider {
    None,
    Brightness,
    Volume,
}

/// Where one module's glass is drawn now, in card pixels, and how opaque its content is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct ModuleShape {
    center: [f32; 2],
    half_size: [f32; 2],
    radius: f32,
    /// The content's opacity (`0..=1`): it fades in as the glass parts around it.
    ink: f32,
    /// How far (pixels) below its place the content still sits as it fades in.
    rise: f32,
}

impl ModuleShape {
    /// Its left, top, right and bottom edges.
    fn bounds(&self) -> [f32; 4] {
        [
            self.center[0] - self.half_size[0],
            self.center[1] - self.half_size[1],
            self.center[0] + self.half_size[0],
            self.center[1] + self.half_size[1],
        ]
    }

    /// The bounds of all of `shapes` together.
    fn span(shapes: [Self; 7]) -> [f32; 4] {
        shapes
            .iter()
            .map(Self::bounds)
            .fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
    }
}

/// Control Center's modules pouring out of its top-bar icon, or gathering back into it.
#[derive(Clone, Copy, Debug)]
enum Flow {
    /// Each module in its place.
    Rest,
    /// Pouring out, this many seconds since the panel opened.
    Opening(f32),
    /// Gathering back, `elapsed` seconds since the panel began to close, from where each module
    /// was then (mid-opening included, so it never jumps).
    Closing {
        elapsed: f32,
        from: [ModuleShape; 7],
    },
}

/// An underdamped spring's step response `t` seconds after it sets off toward 1 (`zeta` its
/// damping ratio, `omega` its natural frequency in rad/s), eased onto 1 exactly by
/// `ControlCenterPanel::FLOW_SETTLE` so it lands without a snap.
fn flow_curve(t: f32, (zeta, omega): (f32, f32)) -> f32 {
    let settle = ControlCenterPanel::FLOW_SETTLE;
    if t <= 0.0 {
        return 0.0;
    }
    if t >= settle {
        return 1.0;
    }
    let root = (1.0 - zeta * zeta).sqrt();
    let wd = omega * root;
    let residual = (-zeta * omega * t).exp() * ((wd * t).cos() + zeta / root * (wd * t).sin());
    1.0 - residual * (1.0 - smoothstep(settle - ControlCenterPanel::FLOW_LAND, settle, t))
}

/// Control Center, as macOS Tahoe draws it: no panel behind, each module its own piece of
/// Liquid Glass (Wi-Fi and Bluetooth capsules, Now Playing, Focus and Appearance, then the
/// Display and Sound sliders). A toggle that is on turns its disc solid white with a tinted
/// glyph, with a jelly pop; modules lift toward the light under the pointer and squish when
/// pressed; the sliders thicken under the pointer.
///
/// It opens as one droplet of glass leaving the top bar under its icon, which blooms into a
/// sheet the panel's shape, stretching tall before it widens, its far end pouring a little
/// behind; the sheet then splits into the seven modules, the liquid bridges between them
/// stretching and pinching off, each module's content fading in and rising into place as it
/// parts, nearest the icon first. It closes by
/// melting them back into one sheet that shrinks into a droplet the icon takes in.
struct ControlCenterPanel {
    state: ControlCenterState,
    theme_mode: DockThemeMode,
    hmon_raw: isize,
    lang: Language,
    dragging_slider: DragSlider,
    /// Pixels per DIP, from the last draw: the layout follows it.
    scale: f32,
    tiles: [Motion; 7],
    buttons: [Motion; 5],
    /// The sliders' shown values (`0..=1`), springing toward the real ones.
    brightness_shown: Spring,
    volume_shown: Spring,
    /// The sliders thicken under the pointer or a drag (`0..=1`).
    brightness_grow: Spring,
    volume_grow: Spring,
    /// The Appearance glyph between its looks (`panel_glyphs::appearance_mask`): 0 the sun,
    /// 1 the moon.
    night: Spring,
    /// Control Center's top-bar icon on screen (its bottom center), which the glass pours out
    /// of; `None` pours out of the card's top center.
    icon: Option<(i32, i32)>,
    /// The icon's bottom center in card pixels, once the panel is placed (`on_open`).
    source: Option<(f32, f32)>,
    flow: Flow,
    /// Keeps Now Playing (play/pause, track, cover) current while the panel is open; `None`
    /// in tests, which read no player.
    media_watch: Option<MediaWatcher>,
    /// Pre-scaled and corner-rounded album cover cached across frames until track or scale changes.
    cover_cache: Option<CachedCoverArt>,
    /// The colour of the cover, which the player's glass is of.
    dye: Dye,
    /// Drawn with no glass shader: the player paints that colour itself.
    plain: bool,
}

impl ControlCenterPanel {
    const WIDTH: f32 = 300.0;
    const GAP: f32 = 10.0;
    const COL: f32 = (Self::WIDTH - Self::GAP) * 0.5;
    const CAPSULE_H: f32 = 62.0;
    const SLIDER_H: f32 = 70.0;
    /// The slider knob's radius at rest, which also insets its travel.
    const KNOB: f32 = 8.0;
    /// The droplet each module pours out as, and gathers back into (DIPs across).
    const DROP: f32 = 14.0;
    const DROP_END: f32 = 9.0;
    /// The farthest part of the glass sets off this long after the droplet leaves the bar;
    /// nearer ones sooner, in proportion, so the sheet pours down rather than scaling.
    const FLOW_STAGGER: f32 = 0.0625;
    /// How long a module takes to come to rest once it sets off.
    const FLOW_SETTLE: f32 = 0.55;
    /// The last stretch of `FLOW_SETTLE` over which a spring is eased onto 1.
    const FLOW_LAND: f32 = 0.15;
    /// How the glass grows tall, then wide: viscous springs (damping ratio, rad/s) with a ~2-3%
    /// overshoot, the height leading the width.
    const FLOW_HEIGHT: (f32, f32) = (0.74, 18.4);
    const FLOW_WIDTH: (f32, f32) = (0.76, 13.6);
    const FLOW_WIDTH_LAG: f32 = 0.056;
    /// A module's content fades in over `INK_FADE` seconds as its glass parts from the sheet,
    /// rising `INK_RISE` DIPs into place: the module nearest the icon from `INK_START` into the
    /// opening, the farthest `INK_STAGGER` later.
    const INK_START: f32 = 0.27;
    const INK_STAGGER: f32 = 0.07;
    const INK_FADE: f32 = 0.2;
    const INK_RISE: f32 = 8.0;
    /// While the glass is one sheet, each module reaches across the gaps toward its neighbors
    /// and this far (DIPs) past them, deeper than the glass's bevel (28 DIPs by default), so the
    /// sheet shows no seam where they overlap; its outer edges stay put, with corners this
    /// round. Splitting, the seams surface first, then the gaps open and each module rounds
    /// off into its own shape.
    const SHEET_JOIN: f32 = 30.0;
    const SHEET_RADIUS: f32 = 26.0;
    /// How long the modules take to gather back into the icon as the panel closes.
    const GATHER: f32 = 0.21;
    /// How near (DIPs) the modules melt together as the gaps between them open (or close):
    /// over twice the 10-DIP gaps, so liquid bridges span them, then pinch off as it shrinks.
    const BRIDGE: f32 = 22.0;

    fn new(
        state: ControlCenterState,
        theme_mode: DockThemeMode,
        hmon_raw: isize,
        lang: Language,
    ) -> Self {
        let mut tiles = [Motion::default(); 7];
        let network_on = if state.wifi_supported {
            state.wifi_enabled
        } else {
            state.ethernet_connected
        };
        tiles[CcTile::Wifi as usize] = Motion::new(network_on);
        tiles[CcTile::Bluetooth as usize] = Motion::new(state.bluetooth_enabled);
        tiles[CcTile::Focus as usize] = Motion::new(state.dnd_enabled);
        tiles[CcTile::Appearance as usize] = Motion::new(theme_mode.is_dark());
        let brightness = f32::from(state.brightness.unwrap_or(100).min(100)) / 100.0;
        let volume = Self::shown_volume(&state);
        let mut dye = Dye::none();
        dye.take(state.media.cover(), true);
        Self {
            state,
            theme_mode,
            hmon_raw,
            lang,
            dragging_slider: DragSlider::None,
            scale: 1.0,
            tiles,
            buttons: [Motion::default(); 5],
            brightness_shown: Spring::at(brightness),
            volume_shown: Spring::at(volume),
            brightness_grow: Spring::default(),
            volume_grow: Spring::default(),
            night: Spring::at(if theme_mode.is_dark() { 1.0 } else { 0.0 }),
            icon: None,
            source: None,
            flow: Flow::Rest,
            media_watch: None,
            cover_cache: None,
            dye,
            plain: false,
        }
    }

    /// Shows `mode` as the Appearance module's: its subtitle, its disc (on when dark) and its
    /// glyph, which morphs there.
    fn set_theme_mode(&mut self, mode: DockThemeMode) {
        self.theme_mode = mode;
        self.tiles[CcTile::Appearance as usize].set_on(mode.is_dark());
        self.night.target = if mode.is_dark() { 1.0 } else { 0.0 };
    }

    /// Sends a media command, then has the watcher read the player again once it has acted.
    fn media_command(&self, cmd: MediaCommand) {
        send_media_command(cmd);
        if let Some(watch) = &self.media_watch {
            watch.kick();
        }
    }

    /// Takes what is playing now from the watcher; whether it changed.
    fn refresh_media(&mut self) -> bool {
        match self.media_watch.as_ref().and_then(MediaWatcher::take) {
            Some(media) if media != self.state.media => {
                self.state.media = media;
                self.cover_cache = None;
                self.dye.take(self.state.media.cover(), false);
                true
            }
            _ => false,
        }
    }

    fn height() -> f32 {
        let (sound, _) = CcTile::Sound.frame();
        sound.bottom()
    }

    fn shown_volume(state: &ControlCenterState) -> f32 {
        if state.muted {
            0.0
        } else {
            f32::from(state.volume.min(100)) / 100.0
        }
    }

    /// The module's rectangle in card pixels, and its corner radius in pixels.
    fn tile_px(&self, tile: CcTile) -> (UiRect, f32) {
        let (r, radius) = tile.frame();
        let s = self.scale;
        (UiRect::new(r.x * s, r.y * s, r.w * s, r.h * s), radius * s)
    }

    /// The brightness slider's hit area: its track's full length, a finger tall.
    fn bright_track(&self) -> UiRect {
        let s = self.scale;
        let (r, _) = self.tile_px(CcTile::Display);
        UiRect::new(r.x + 44.0 * s, r.y + 35.0 * s, r.w - 88.0 * s, 24.0 * s)
    }

    /// The volume slider's hit area, which stops short of the output button.
    fn vol_track(&self) -> UiRect {
        let s = self.scale;
        let (r, _) = self.tile_px(CcTile::Sound);
        let left = r.x + 44.0 * s;
        let right = self.button_rect(CcButton::Output).x - 12.0 * s;
        UiRect::new(left, r.y + 35.0 * s, right - left, 24.0 * s)
    }

    /// A round button's square, in card pixels.
    fn button_rect(&self, button: CcButton) -> UiRect {
        let s = self.scale;
        let square =
            |cx: f32, cy: f32, side: f32| UiRect::new(cx - side * 0.5, cy - side * 0.5, side, side);
        match button {
            CcButton::Previous | CcButton::PlayPause | CcButton::Next => {
                let (r, _) = self.tile_px(CcTile::Media);
                let step = match button {
                    CcButton::Previous => -1.0,
                    CcButton::PlayPause => 0.0,
                    _ => 1.0,
                };
                square(r.cx() + step * 40.0 * s, r.bottom() - 25.0 * s, 34.0 * s)
            }
            CcButton::Output => {
                let (r, _) = self.tile_px(CcTile::Sound);
                square(r.right() - 33.0 * s, r.cy(), 34.0 * s)
            }
            CcButton::Mute => {
                let (r, _) = self.tile_px(CcTile::Sound);
                square(r.x + 26.0 * s, r.y + 47.0 * s, 30.0 * s)
            }
        }
    }

    /// The value (`0..=100`) under `lx` on `track`, where the knob's center can travel.
    fn slider_value(track: UiRect, lx: f32, scale: f32) -> u8 {
        let inset = Self::KNOB * scale;
        let span = (track.w - 2.0 * inset).max(1.0);
        (((lx - track.x - inset) / span).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    fn apply_slider_at(&mut self, lx: f32) -> bool {
        match self.dragging_slider {
            DragSlider::Brightness => {
                let track = self.bright_track();
                if self.state.brightness.is_some() && track.w > 1.0 {
                    let pct = Self::slider_value(track, lx, self.scale);
                    if self.state.brightness != Some(pct) {
                        self.state.brightness = Some(pct);
                        self.brightness_shown.target = f32::from(pct) / 100.0;
                        set_monitor_brightness(self.hmon_raw, pct);
                        return true;
                    }
                }
            }
            DragSlider::Volume => {
                let track = self.vol_track();
                if track.w > 1.0 {
                    let pct = Self::slider_value(track, lx, self.scale);
                    if self.state.volume != pct || self.state.muted {
                        self.state.volume = pct;
                        self.state.muted = pct == 0;
                        self.volume_shown.target = Self::shown_volume(&self.state);
                        set_master_volume(pct);
                        return true;
                    }
                }
            }
            DragSlider::None => {}
        }
        false
    }

    /// The droplet's center as it leaves the top bar, in card pixels: just under the icon,
    /// kept over the card.
    fn drop_center(&self) -> [f32; 2] {
        let s = self.scale;
        let r = Self::DROP * 0.5 * s;
        // The bar's lower edge sits the panel's gap (4 DIPs) above the card.
        let (x, y) = self.source.unwrap_or((Self::WIDTH * 0.5 * s, -4.0 * s));
        [x.clamp(r, Self::WIDTH * s - r), y + r]
    }

    /// The module in its place.
    fn rest_shape(&self, tile: CcTile) -> ModuleShape {
        let (r, radius) = self.tile_px(tile);
        let half_size = [r.w * 0.5, r.h * 0.5];
        ModuleShape {
            center: [r.cx(), r.cy()],
            half_size,
            radius: radius.min(half_size[0]).min(half_size[1]),
            ink: 1.0,
            rise: 0.0,
        }
    }

    /// When the module sets off after the droplet leaves the bar: the farther its place from
    /// the icon, the later, so the glass pours down and outward.
    fn flow_delay(&self, tile: CcTile) -> f32 {
        let [sx, sy] = self.drop_center();
        let dist = |t: CcTile| {
            let c = self.rest_shape(t).center;
            (c[0] - sx).hypot(c[1] - sy)
        };
        let farthest = CcTile::ALL.into_iter().map(dist).fold(1.0f32, f32::max);
        Self::FLOW_STAGGER * dist(tile) / farthest
    }

    /// How long the modules take to pour out, from the droplet leaving the bar to the last one
    /// at rest.
    const fn flow_length() -> f32 {
        Self::FLOW_STAGGER + Self::FLOW_SETTLE
    }

    /// How far the sheet has split into the modules `elapsed` seconds into the opening
    /// (`0..=1`).
    fn opening_split(elapsed: f32) -> f32 {
        smoothstep(0.21, 0.41, elapsed)
    }

    /// How far the module's content has faded in `elapsed` seconds into the opening (`0..=1`,
    /// linear): the module nearest the icon first.
    fn reveal(&self, tile: CcTile, elapsed: f32) -> f32 {
        let order = self.flow_delay(tile) / Self::FLOW_STAGGER;
        ((elapsed - Self::INK_START - Self::INK_STAGGER * order) / Self::INK_FADE).clamp(0.0, 1.0)
    }

    /// How far (pixels) each module reaches past its inner edges toward its neighbors while
    /// the sheet has `split` (`0..=1`) into modules: deep past the gaps at 0, their seams
    /// surfacing by 0.4, then the gaps opening.
    fn reach(&self, split: f32) -> f32 {
        (Self::GAP * 0.5 * (1.0 - smoothstep(0.35, 1.0, split))
            + Self::SHEET_JOIN * (1.0 - smoothstep(0.0, 0.4, split)))
            * self.scale
    }

    /// `shape` reaching `reach` pixels toward its neighbors, never past `sheet` (the bounds of
    /// all the glass): the sheet's outer edges stay the modules' own.
    fn joined(tile: CcTile, shape: ModuleShape, reach: f32, sheet: [f32; 4]) -> ModuleShape {
        if reach <= 0.0 {
            return shape;
        }
        let (r, _) = tile.frame();
        let (w, h) = (Self::WIDTH, Self::height());
        let [x0, y0, x1, y1] = shape.bounds();
        let left = if r.x > 0.5 {
            (x0 - reach).max(sheet[0]).min(x0)
        } else {
            x0
        };
        let top = if r.y > 0.5 {
            (y0 - reach).max(sheet[1]).min(y0)
        } else {
            y0
        };
        let right = if r.right() < w - 0.5 {
            (x1 + reach).min(sheet[2]).max(x1)
        } else {
            x1
        };
        let bottom = if r.bottom() < h - 0.5 {
            (y1 + reach).min(sheet[3]).max(y1)
        } else {
            y1
        };
        ModuleShape {
            center: [(left + right) * 0.5, (top + bottom) * 0.5],
            half_size: [(right - left) * 0.5, (bottom - top) * 0.5],
            ..shape
        }
    }

    /// The module `elapsed` seconds into the opening, before it reaches toward the others: its
    /// place scaled about the droplet, tall before wide, its lower part pouring a little
    /// behind, its corners round until it blooms.
    fn bloomed(&self, tile: CcTile, elapsed: f32) -> ModuleShape {
        let rest = self.rest_shape(tile);
        let s = self.scale;
        let wide = flow_curve(elapsed - Self::FLOW_WIDTH_LAG, Self::FLOW_WIDTH);
        // Liquid keeps its volume: widening past its place, it thins.
        let tall = flow_curve(elapsed - self.flow_delay(tile), Self::FLOW_HEIGHT)
            - 0.28 * (wide - 1.0).max(0.0);
        let split = Self::opening_split(elapsed);
        let reveal = self.reveal(tile, elapsed);
        let sheet_radius = rest.radius.min(Self::SHEET_RADIUS * s);
        let drop = Self::DROP * 0.5 * s;
        let from = self.drop_center();
        let half_size = [
            (rest.half_size[0] * wide).max(drop),
            (rest.half_size[1] * tall).max(drop),
        ];
        let round = half_size[0].min(half_size[1]);
        ModuleShape {
            center: [
                from[0] + (rest.center[0] - from[0]) * wide,
                from[1] + (rest.center[1] - from[1]) * tall,
            ],
            half_size,
            // The sheet's corners, then its own as it parts (the sheet over all the modules is
            // the droplet while they grow: `glass_flow`).
            radius: (sheet_radius + (rest.radius - sheet_radius) * split).min(round),
            // Fading in softly, it rises into place, most of the way while still faint.
            ink: smoothstep(0.0, 1.0, reveal),
            rise: Self::INK_RISE * s * (1.0 - reveal) * (1.0 - reveal),
        }
    }

    /// The module `elapsed` seconds into the opening. The glass blooms out of the droplet as
    /// one sheet the panel's shape (every module scaled about the droplet, so none crosses
    /// another, each reaching across to the others so the sheet is whole); the sheet then
    /// splits into the modules, which show their content as they part.
    fn opening_shape(&self, tile: CcTile, elapsed: f32) -> ModuleShape {
        let shape = self.bloomed(tile, elapsed);
        let reach = self.reach(Self::opening_split(elapsed));
        if reach <= 0.0 {
            return shape;
        }
        let sheet = ModuleShape::span(CcTile::ALL.map(|t| self.bloomed(t, elapsed)));
        Self::joined(tile, shape, reach, sheet)
    }

    /// The module `elapsed` seconds into the closing, gathering from `from` (where every module
    /// was as it began) back into a droplet under the icon, its content gone first.
    fn closing_shape(&self, tile: CcTile, from: &[ModuleShape; 7], elapsed: f32) -> ModuleShape {
        let s = self.scale;
        let u = (elapsed / Self::GATHER).clamp(0.0, 1.0);
        let e = smoothstep(0.0, 1.0, u);
        // The modules melt back into one sheet first (the gaps closing over), as the sheet
        // shrinks into the droplet.
        let melt = smoothstep(0.0, 0.45, u);
        let start = from[tile as usize];
        let sheet_radius = start.radius.min(Self::SHEET_RADIUS * s);
        let sheet = Self::joined(
            tile,
            ModuleShape {
                radius: start.radius + (sheet_radius - start.radius) * melt,
                ..start
            },
            self.reach(1.0 - melt),
            ModuleShape::span(*from),
        );
        let to = self.drop_center();
        let end = Self::DROP_END * 0.5 * s;
        let mix = |a: f32, b: f32| a + (b - a) * e;
        let half_size = [mix(sheet.half_size[0], end), mix(sheet.half_size[1], end)];
        ModuleShape {
            center: [mix(sheet.center[0], to[0]), mix(sheet.center[1], to[1])],
            half_size,
            radius: mix(sheet.radius, end).min(half_size[0]).min(half_size[1]),
            ink: start.ink * (1.0 - smoothstep(0.0, 0.5, u)),
            rise: start.rise,
        }
    }

    /// Where the module's glass is drawn now, and how opaque its content is.
    fn module_shape(&self, tile: CcTile) -> ModuleShape {
        match &self.flow {
            Flow::Rest => self.rest_shape(tile),
            Flow::Opening(elapsed) => self.opening_shape(tile, *elapsed),
            Flow::Closing { elapsed, from } => self.closing_shape(tile, from, *elapsed),
        }
    }

    /// A toggle module: a disc (solid white with a tinted glyph when on), then two lines.
    fn draw_toggle(
        &self,
        c: &mut PanelCanvas<'_>,
        tile: CcTile,
        glyph: ToggleGlyph,
        lines: (&str, &str),
        tint: (u8, u8, u8),
    ) {
        let s = c.scale;
        let (r, _) = self.tile_px(tile);
        let m = self.tiles[tile as usize];
        let disc_r = r.h * 0.5 - 8.0 * s;
        let (cx, cy) = (r.x + 8.0 * s + disc_r, r.cy());
        let pop = 1.0 + 0.16 * m.pop.value - 0.07 * m.press.value;
        c.draw_glass_disc(cx, cy, disc_r * pop, m.on.value, m.hover.value);
        let ink = mix_rgb(c.text_rgb(), tint, m.on.value);
        let size = 21.0 * s * pop;
        match glyph {
            ToggleGlyph::Symbol(glyph) => c.draw_own_glyph(glyph, cx, cy, size, ink, 1.0),
            ToggleGlyph::Appearance => {
                let side = size.round().max(6.0) as u32;
                let mask = panel_glyphs::appearance_mask(side, self.night.value);
                c.draw_mask(&mask, side, cx, cy, ink, 1.0);
            }
        }
        let text_x = cx + disc_r + 10.0 * s;
        c.draw_two_lines(
            UiRect::new(text_x, r.y, r.right() - text_x - 12.0 * s, r.h),
            lines.0,
            lines.1,
        );
    }

    fn draw_media(&mut self, c: &mut PanelCanvas<'_>, nothing_playing: &str) {
        let s = c.scale;
        let (r, radius) = self.tile_px(CcTile::Media);
        let (on_dye, dyed) = self.dye.ink();
        if self.plain && dyed > 0.0 {
            let [red, green, blue, _] = self.dye.now().map(|part| (part * 255.0) as u8);
            c.fill_rounded_rect(r, radius, (red, green, blue), dyed * 0.9);
        }
        let ink = mix_rgb(c.text_rgb(), on_dye, dyed);
        // Its quieter text is the same ink, thinner: a grey would be lost on a colour.
        let quiet = mix_rgb(c.muted_rgb(), on_dye, dyed);
        let quiet_alpha = 1.0 - 0.24 * dyed;
        let art = UiRect::new(r.x + 14.0 * s, r.y + 14.0 * s, 46.0 * s, 46.0 * s);
        let active = self.state.media.active;
        match self.state.media.thumbnail.as_ref().filter(|_| active) {
            Some(bitmap) => {
                let radius = 11.0 * s;
                let (dw, dh) = (
                    art.w.round().max(1.0) as usize,
                    art.h.round().max(1.0) as usize,
                );
                let key = (
                    bitmap.width,
                    bitmap.height,
                    bitmap.bgra_premul.as_ptr() as usize,
                    dw as u32,
                    dh as u32,
                    radius.to_bits(),
                );
                if self
                    .cover_cache
                    .as_ref()
                    .is_none_or(|cached| cached.key != key)
                {
                    let pixels = prebake_rounded_bitmap(bitmap, dw, dh, radius);
                    self.cover_cache = Some(CachedCoverArt {
                        key,
                        w: dw,
                        h: dh,
                        pixels,
                    });
                }
                if let Some(cached) = &self.cover_cache {
                    c.blit_premul_rect(&cached.pixels, cached.w, cached.h, art);
                }
            }
            None => {
                let a = if c.dark { 0.12 } else { 0.55 };
                c.fill_rounded_rect(art, 11.0 * s, (255, 255, 255), a);
                c.draw_own_glyph(
                    PanelGlyph::Note,
                    art.cx(),
                    art.cy(),
                    20.0 * s,
                    c.muted_rgb(),
                    1.0,
                );
            }
        }
        let text = UiRect::new(r.x + 14.0 * s, r.y + 66.0 * s, r.w - 28.0 * s, 17.0 * s);
        if active && !self.state.media.title.is_empty() {
            c.draw_text(
                &self.state.media.title,
                text,
                FontRole::Semibold,
                TextAlign::Left,
                ink,
                1.0,
            );
            c.draw_text(
                &self.state.media.artist,
                UiRect::new(text.x, text.bottom(), text.w, 15.0 * s),
                FontRole::Small,
                TextAlign::Left,
                quiet,
                quiet_alpha,
            );
        } else {
            c.draw_text(
                nothing_playing,
                text,
                FontRole::Semibold,
                TextAlign::Left,
                c.muted_rgb(),
                1.0,
            );
        }
        let play = if self.state.media.playing {
            PanelGlyph::Pause
        } else {
            PanelGlyph::Play
        };
        for (button, glyph, size) in [
            (CcButton::Previous, PanelGlyph::Backward, 17.0),
            (CcButton::PlayPause, play, 18.0),
            (CcButton::Next, PanelGlyph::Forward, 17.0),
        ] {
            let b = self.button_rect(button);
            let m = self.buttons[button as usize];
            let squish = 1.0 - 0.12 * m.press.value;
            if active && m.hover.value > 0.0 {
                c.fill_circle(
                    b.cx(),
                    b.cy(),
                    b.w * 0.5 * squish,
                    mix_rgb(c.hover_rgb(), on_dye, dyed),
                    c.hover_alpha() * (1.2 + 0.8 * dyed) * m.hover.value,
                );
            }
            let (rgb, alpha) = if active {
                (ink, 1.0)
            } else {
                (c.muted_rgb(), 0.6)
            };
            c.draw_own_glyph(glyph, b.cx(), b.cy(), size * s * squish, rgb, alpha);
        }
    }

    fn draw_display(&self, c: &mut PanelCanvas<'_>, title_text: &str, unavailable: &str) {
        let s = c.scale;
        let (r, _) = self.tile_px(CcTile::Display);
        let title = UiRect::new(r.x + 16.0 * s, r.y + 11.0 * s, r.w - 32.0 * s, 18.0 * s);
        c.draw_text(
            title_text,
            title,
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            1.0,
        );
        let enabled = self.state.brightness.is_some();
        if !enabled {
            let offset = c.measure_text_w(title_text, FontRole::Semibold) + 12.0 * s;
            c.draw_text(
                unavailable,
                UiRect::new(title.x + offset, title.y, title.w - offset, title.h),
                FontRole::Small,
                TextAlign::Right,
                c.muted_rgb(),
                1.0,
            );
        }
        let track = self.bright_track();
        let icon_a = if enabled { 0.85 } else { 0.4 };
        let ink = c.text_rgb();
        c.draw_own_glyph(
            PanelGlyph::Sun,
            r.x + 26.0 * s,
            track.cy(),
            13.0 * s,
            ink,
            icon_a,
        );
        c.draw_own_glyph(
            PanelGlyph::Sun,
            r.right() - 26.0 * s,
            track.cy(),
            19.0 * s,
            ink,
            icon_a,
        );
        c.draw_thin_slider(
            track,
            self.brightness_shown.value,
            self.brightness_grow.value,
            enabled,
        );
    }

    fn draw_sound(&self, c: &mut PanelCanvas<'_>, title_text: &str, settings: &str) {
        let s = c.scale;
        let (r, _) = self.tile_px(CcTile::Sound);
        let output = self.button_rect(CcButton::Output);
        let title = UiRect::new(r.x + 16.0 * s, r.y + 11.0 * s, 120.0 * s, 18.0 * s);
        c.draw_text(
            title_text,
            title,
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            1.0,
        );
        let device = self
            .state
            .audio_devices
            .iter()
            .find(|d| d.is_default)
            .or_else(|| self.state.audio_devices.first())
            .map_or(settings, |d| d.name.as_str());
        let device_x = title.x + c.measure_text_w(title_text, FontRole::Semibold) + 8.0 * s;
        c.draw_text(
            device,
            UiRect::new(
                device_x,
                title.y + 1.0 * s,
                output.x - 10.0 * s - device_x,
                title.h,
            ),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            1.0,
        );

        // Mute: the speaker at the track's left end.
        let mute = self.button_rect(CcButton::Mute);
        let m = self.buttons[CcButton::Mute as usize];
        if m.hover.value > 0.0 {
            c.fill_circle(
                mute.cx(),
                mute.cy(),
                mute.w * 0.5,
                c.hover_rgb(),
                c.hover_alpha() * m.hover.value,
            );
        }
        let speaker = if self.state.muted {
            PanelGlyph::SpeakerMuted
        } else {
            PanelGlyph::Speaker
        };
        let ink = c.text_rgb();
        let size = 16.0 * s * (1.0 - 0.12 * m.press.value);
        c.draw_own_glyph(speaker, mute.cx(), mute.cy(), size, ink, 0.85);
        c.draw_thin_slider(
            self.vol_track(),
            self.volume_shown.value,
            self.volume_grow.value,
            true,
        );

        // Output: a round glass button that opens the sound settings.
        let m = self.buttons[CcButton::Output as usize];
        let squish = 1.0 - 0.08 * m.press.value;
        let radius = output.w * 0.5 * squish;
        c.draw_glass_disc(output.cx(), output.cy(), radius, 0.0, m.hover.value);
        let size = 19.0 * s * squish;
        c.draw_own_glyph(PanelGlyph::Output, output.cx(), output.cy(), size, ink, 0.9);
    }
}

/// An `0x00RRGGBB` colour as its channels.
fn xrgb_to_rgb(xrgb: u32) -> (u8, u8, u8) {
    ((xrgb >> 16) as u8, (xrgb >> 8) as u8, xrgb as u8)
}

/// `a` blended toward `b` by `t` (`0..=1`).
fn mix_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

impl GlassPanelController for ControlCenterPanel {
    fn size_dip(&self) -> (f32, f32) {
        (Self::WIDTH, Self::height())
    }

    fn corner_radius_dip(&self) -> f32 {
        28.0
    }

    /// Opened only by a click, it keeps the bar's other items from opening under the pointer
    /// (`menu_bar_controller::scrubs_to`).
    fn supports_scrub(&self) -> bool {
        false
    }

    /// Now Playing changes reach the panel as they happen: the watcher wakes it, and nothing
    /// polls meanwhile.
    fn wake_with(&mut self, wake: PanelWake) {
        if let Some(watch) = &self.media_watch {
            watch.on_change(move || wake.wake());
        }
    }

    fn on_wake(&mut self) -> bool {
        self.refresh_media()
    }

    fn glass_tiles(&self, out: &mut [GlassTile; MAX_GLASS_TILES]) -> usize {
        for (slot, tile) in out.iter_mut().zip(CcTile::ALL) {
            let shape = self.module_shape(tile);
            let m = self.tiles[tile as usize];
            let grow = match tile {
                CcTile::Display => self.brightness_grow.value,
                CcTile::Sound => self.volume_grow.value,
                _ => 0.0,
            };
            let hover_lift = if tile.is_toggle() { 0.55 } else { 0.30 };
            let k = 1.0 + 0.014 * m.hover.value - 0.04 * m.press.value;
            *slot = GlassTile {
                center: shape.center,
                half_size: [shape.half_size[0] * k, shape.half_size[1] * k],
                radius: shape.radius * k,
                lift: (hover_lift * m.hover.value + 0.45 * m.press.value + 0.30 * grow)
                    .clamp(0.0, 1.0),
            };
        }
        CcTile::ALL.len()
    }

    fn glass_dye(&self) -> Option<(usize, [f32; 4])> {
        let index = CcTile::ALL.iter().position(|&tile| tile == CcTile::Media)?;
        let dye = self.dye.now();
        (dye[3] > 0.0).then_some((index, dye))
    }

    fn without_gpu(&mut self) {
        self.plain = true;
    }

    fn glass_flow(&self) -> TileFlow {
        // Bridges span the gaps as they open (from split 0.4, `reach`) and pinch off as they
        // widen; none while the sheet is whole.
        let bridges =
            |split: f32| smoothstep(0.38, 0.55, split) * (1.0 - smoothstep(0.7, 1.0, split));
        let (split, sheet) = match self.flow {
            Flow::Rest => return TileFlow::default(),
            // One sheet while it grows, morphing into the modules as it splits.
            Flow::Opening(t) => {
                let split = Self::opening_split(t);
                (split, 1.0 - smoothstep(0.0, 0.5, split))
            }
            // The modules melt back into one sheet, which shrinks into the droplet.
            Flow::Closing { elapsed, .. } => {
                let melt = smoothstep(0.0, 0.45, elapsed / Self::GATHER);
                (1.0 - melt, melt)
            }
        };
        let s = self.scale;
        let [x0, y0, x1, y1] = ModuleShape::span(CcTile::ALL.map(|t| self.module_shape(t)));
        let (w, h) = (x1 - x0, y1 - y0);
        // As round as a droplet while it is small, its corners settling to the sheet's as it
        // reaches the panel's size.
        let grown = (w / (Self::WIDTH * s))
            .min(h / (Self::height() * s))
            .min(1.0);
        let round = w.min(h) * 0.5;
        TileFlow {
            blend: Self::BRIDGE * s * bridges(split),
            sheet,
            sheet_radius: round + (Self::SHEET_RADIUS * s - round) * smoothstep(0.55, 1.0, grown),
        }
    }

    fn morphs_open(&self) -> bool {
        true
    }

    fn on_open(&mut self, animated: bool, card: (i32, i32)) {
        self.source = self
            .icon
            .map(|(x, y)| ((x - card.0) as f32, (y - card.1) as f32));
        self.flow = if animated {
            Flow::Opening(0.0)
        } else {
            Flow::Rest
        };
    }

    fn on_close(&mut self) -> Option<f32> {
        let from = CcTile::ALL.map(|tile| self.module_shape(tile));
        self.flow = Flow::Closing { elapsed: 0.0, from };
        Some(Self::GATHER)
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        let inside = |r: UiRect| pt.is_some_and(|(x, y)| r.contains(x, y));
        for tile in CcTile::ALL {
            let over = inside(self.tile_px(tile).0);
            self.tiles[tile as usize].hover.target = if over { 1.0 } else { 0.0 };
        }
        for button in CcButton::ALL {
            let over = inside(self.button_rect(button));
            self.buttons[button as usize].hover.target = if over { 1.0 } else { 0.0 };
        }
        let bright = self.state.brightness.is_some()
            && (self.dragging_slider == DragSlider::Brightness || inside(self.bright_track()));
        self.brightness_grow.target = if bright { 1.0 } else { 0.0 };
        let volume = self.dragging_slider == DragSlider::Volume || inside(self.vol_track());
        self.volume_grow.target = if volume { 1.0 } else { 0.0 };
    }

    fn animate(&mut self, dt: f32) {
        match &mut self.flow {
            Flow::Opening(elapsed) => {
                *elapsed += dt;
                if *elapsed >= Self::flow_length() {
                    self.flow = Flow::Rest;
                }
            }
            Flow::Closing { elapsed, .. } => *elapsed = (*elapsed + dt).min(Self::GATHER),
            Flow::Rest => {}
        }
        for m in self.tiles.iter_mut().chain(self.buttons.iter_mut()) {
            m.step(dt);
        }
        self.brightness_shown.step(dt, 520.0, 1.0);
        self.volume_shown.step(dt, 520.0, 1.0);
        self.brightness_grow.step(dt, 420.0, 1.0);
        self.volume_grow.step(dt, 420.0, 1.0);
        // The moon swells in with a little bounce.
        self.night.step(dt, 150.0, 0.72);
        self.dye.step(dt);
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        let was_flowing = !matches!(self.flow, Flow::Rest);
        let before_any_ink = was_flowing
            && CcTile::ALL
                .iter()
                .any(|&t| self.module_shape(t).ink > 0.003);
        let before_tiles = self
            .tiles
            .map(|m| (m.on.value, m.pop.value, m.press.value, m.hover.value));
        let before_buttons = self.buttons.map(|m| (m.hover.value, m.press.value));
        let before_bright = (self.brightness_shown.value, self.brightness_grow.value);
        let before_vol = (self.volume_shown.value, self.volume_grow.value);
        let before_night = self.night.value;
        let before_dye = self.dye.ink();

        self.animate(dt);

        let now_flowing = !matches!(self.flow, Flow::Rest);
        if was_flowing || now_flowing {
            let after_any_ink = CcTile::ALL
                .iter()
                .any(|&t| self.module_shape(t).ink > 0.003);
            return if !before_any_ink && !after_any_ink {
                ContentDirty::None
            } else {
                ContentDirty::All
            };
        }

        let moved = |a: f32, b: f32| (a - b).abs() > 1e-6;
        let pad = 10.0 * self.scale;
        let mut dirty = ContentDirty::None;
        let mut mark = |tile: CcTile| {
            dirty = dirty.merge(ContentDirty::Rect(self.tile_px(tile).0.inflate(pad)));
        };

        for tile in [
            CcTile::Wifi,
            CcTile::Bluetooth,
            CcTile::Focus,
            CcTile::Appearance,
        ] {
            let i = tile as usize;
            let (bo, bp, bpr, bh) = before_tiles[i];
            let m = self.tiles[i];
            let hover_visible = bo < 0.999 || m.on.value < 0.999;
            let appearance_changed =
                tile == CcTile::Appearance && moved(before_night, self.night.value);
            if moved(bo, m.on.value)
                || moved(bp, m.pop.value)
                || moved(bpr, m.press.value)
                || (hover_visible && moved(bh, m.hover.value))
                || appearance_changed
            {
                mark(tile);
            }
        }
        if [CcButton::Previous, CcButton::PlayPause, CcButton::Next]
            .into_iter()
            .any(|b| {
                let i = b as usize;
                moved(before_buttons[i].0, self.buttons[i].hover.value)
                    || moved(before_buttons[i].1, self.buttons[i].press.value)
            })
            || moved(before_dye.1, self.dye.ink().1)
            || (self.plain && self.dye.is_moving())
        {
            mark(CcTile::Media);
        }
        if moved(before_bright.0, self.brightness_shown.value)
            || moved(before_bright.1, self.brightness_grow.value)
        {
            mark(CcTile::Display);
        }
        if moved(before_vol.0, self.volume_shown.value)
            || moved(before_vol.1, self.volume_grow.value)
            || [CcButton::Mute, CcButton::Output].into_iter().any(|b| {
                let i = b as usize;
                moved(before_buttons[i].0, self.buttons[i].hover.value)
                    || moved(before_buttons[i].1, self.buttons[i].press.value)
            })
        {
            mark(CcTile::Sound);
        }
        dirty
    }

    fn is_animating(&self) -> bool {
        let flowing = match self.flow {
            Flow::Rest => false,
            Flow::Opening(_) => true,
            Flow::Closing { elapsed, .. } => elapsed < Self::GATHER,
        };
        flowing
            || self.dye.is_moving()
            || self
                .tiles
                .iter()
                .chain(self.buttons.iter())
                .any(Motion::is_moving)
            || [
                self.brightness_shown,
                self.volume_shown,
                self.brightness_grow,
                self.volume_grow,
                self.night,
            ]
            .iter()
            .any(Spring::is_moving)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, _hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        let strings = ui_strings(self.lang);
        let accent = c.accent_rgb();
        let on_off = |on: bool| {
            if on {
                strings.on_label
            } else {
                strings.off_label
            }
        };
        // Only light or dark here: whether the glass is dynamic is Settings' to say.
        let theme_sub = if self.theme_mode.is_dark() {
            strings.theme_dark
        } else {
            strings.theme_light
        };
        let (base_ox, base_oy) = (c.ox, c.oy);
        let cull_pad = 10.0 * self.scale;
        for tile in CcTile::ALL {
            // A module's content rides with its glass as it pours out or gathers back, and
            // fades in, rising into place, as the glass parts around it.
            let shape = self.module_shape(tile);
            if shape.ink <= 0.003 {
                continue;
            }
            let rest = self.rest_shape(tile);
            c.ox = base_ox + shape.center[0] - rest.center[0];
            c.oy = base_oy + shape.center[1] - rest.center[1] + shape.rise;
            if let Some(clip) = c.clip
                && !self
                    .tile_px(tile)
                    .0
                    .inflate(cull_pad)
                    .intersects_clip(c.ox, c.oy, clip)
            {
                continue;
            }
            c.ink = shape.ink;
            match tile {
                // A PC without Wi-Fi shows its wired connection instead.
                CcTile::Wifi if !self.state.wifi_supported => self.draw_toggle(
                    c,
                    tile,
                    ToggleGlyph::Symbol(PanelGlyph::Ethernet),
                    (
                        strings.ethernet_title,
                        if self.state.ethernet_connected {
                            strings.connected_label
                        } else {
                            strings.disconnected
                        },
                    ),
                    accent,
                ),
                CcTile::Wifi => {
                    let wifi_sub = if !self.state.wifi_enabled && self.state.ethernet_connected {
                        // Wi-Fi off, but the PC is online over its cable.
                        strings.ethernet_connected
                    } else if !self.state.wifi_enabled {
                        strings.off_label
                    } else if self.state.wifi_label.is_empty() {
                        strings.on_label
                    } else {
                        self.state.wifi_label.as_str()
                    };
                    self.draw_toggle(
                        c,
                        tile,
                        ToggleGlyph::Symbol(PanelGlyph::Wifi),
                        (strings.wifi_title, wifi_sub),
                        accent,
                    );
                }
                CcTile::Bluetooth => self.draw_toggle(
                    c,
                    tile,
                    ToggleGlyph::Symbol(PanelGlyph::Bluetooth),
                    (strings.bluetooth, on_off(self.state.bluetooth_enabled)),
                    accent,
                ),
                CcTile::Media => self.draw_media(c, strings.nothing_playing),
                CcTile::Focus => self.draw_toggle(
                    c,
                    tile,
                    ToggleGlyph::Symbol(PanelGlyph::BellSlash),
                    (strings.focus_dnd, on_off(self.state.dnd_enabled)),
                    (94, 92, 230),
                ),
                CcTile::Appearance => self.draw_toggle(
                    c,
                    tile,
                    ToggleGlyph::Appearance,
                    (strings.appearance, theme_sub),
                    accent,
                ),
                CcTile::Display => self.draw_display(
                    c,
                    strings.display_brightness,
                    strings.brightness_unavailable,
                ),
                CcTile::Sound => self.draw_sound(c, strings.sound_volume, strings.sound_settings),
            }
        }
        (c.ox, c.oy, c.ink) = (base_ox, base_oy, 1.0);
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let hit_button = CcButton::ALL
            .into_iter()
            .find(|&b| self.button_rect(b).contains(lx, ly));
        let hit_tile = CcTile::ALL
            .into_iter()
            .find(|&t| self.tile_px(t).0.contains(lx, ly));
        if let Some(button) = hit_button {
            self.buttons[button as usize].press.target = 1.0;
        } else if let Some(tile) = hit_tile.filter(|t| t.is_toggle()) {
            self.tiles[tile as usize].press.target = 1.0;
        }
        match hit_button {
            Some(CcButton::Mute) => {
                self.state.muted = !self.state.muted;
                self.volume_shown.target = Self::shown_volume(&self.state);
                set_master_mute(self.state.muted);
                return PanelAction::Redraw;
            }
            Some(CcButton::Output) => {
                open_shell_target("ms-settings:sound");
                return PanelAction::Close(PanelOutcome::Closed);
            }
            Some(CcButton::Previous) => {
                self.media_command(MediaCommand::Previous);
                return PanelAction::Redraw;
            }
            Some(CcButton::PlayPause) => {
                // Shown at once; the watcher confirms it once the player has acted.
                self.state.media.playing = !self.state.media.playing;
                self.media_command(MediaCommand::PlayPause);
                return PanelAction::Redraw;
            }
            Some(CcButton::Next) => {
                self.media_command(MediaCommand::Next);
                return PanelAction::Redraw;
            }
            None => {}
        }
        if self.bright_track().contains(lx, ly) && self.state.brightness.is_some() {
            self.dragging_slider = DragSlider::Brightness;
            self.brightness_grow.target = 1.0;
            self.apply_slider_at(lx);
            return PanelAction::Redraw;
        }
        if self.vol_track().contains(lx, ly) {
            self.dragging_slider = DragSlider::Volume;
            self.volume_grow.target = 1.0;
            self.apply_slider_at(lx);
            return PanelAction::Redraw;
        }
        match hit_tile {
            Some(CcTile::Wifi) if !self.state.wifi_supported => {
                // Nothing to toggle on a wired-only PC: its network settings instead.
                open_shell_target("ms-settings:network-ethernet");
                PanelAction::Close(PanelOutcome::Closed)
            }
            Some(CcTile::Wifi) => {
                self.state.wifi_enabled = !self.state.wifi_enabled;
                self.tiles[CcTile::Wifi as usize].set_on(self.state.wifi_enabled);
                set_wifi_enabled(self.state.wifi_enabled);
                PanelAction::Redraw
            }
            Some(CcTile::Bluetooth) => {
                if !self.state.bluetooth_available {
                    open_shell_target("ms-settings:bluetooth");
                    return PanelAction::Close(PanelOutcome::Closed);
                }
                self.state.bluetooth_enabled = !self.state.bluetooth_enabled;
                self.tiles[CcTile::Bluetooth as usize].set_on(self.state.bluetooth_enabled);
                set_bluetooth_enabled(self.state.bluetooth_enabled);
                PanelAction::Redraw
            }
            Some(CcTile::Focus) => {
                self.state.dnd_enabled = !self.state.dnd_enabled;
                self.tiles[CcTile::Focus as usize].set_on(self.state.dnd_enabled);
                set_dnd_enabled(self.state.dnd_enabled);
                PanelAction::Redraw
            }
            Some(CcTile::Appearance) => {
                // Light or dark; dynamic or not stays as Settings has it.
                let next = match self.theme_mode {
                    DockThemeMode::Light => DockThemeMode::Dark,
                    DockThemeMode::Dark => DockThemeMode::Light,
                    DockThemeMode::DynamicLight => DockThemeMode::DynamicDark,
                    DockThemeMode::DynamicDark => DockThemeMode::DynamicLight,
                };
                self.set_theme_mode(next);
                // Applied at once, the panel staying open to try the next look.
                PanelAction::SetTheme(next)
            }
            Some(CcTile::Media | CcTile::Display | CcTile::Sound) | None => PanelAction::None,
        }
    }

    fn on_drag(&mut self, lx: f32, _ly: f32) -> bool {
        self.apply_slider_at(lx)
    }

    fn drag_dirty(&mut self, lx: f32, _ly: f32) -> ContentDirty {
        if !self.apply_slider_at(lx) {
            return ContentDirty::None;
        }
        let pad = 10.0 * self.scale;
        match self.dragging_slider {
            DragSlider::Brightness => {
                ContentDirty::Rect(self.tile_px(CcTile::Display).0.inflate(pad))
            }
            DragSlider::Volume => ContentDirty::Rect(self.tile_px(CcTile::Sound).0.inflate(pad)),
            DragSlider::None => ContentDirty::All,
        }
    }

    fn on_drag_end(&mut self) {
        self.dragging_slider = DragSlider::None;
        self.brightness_grow.target = 0.0;
        self.volume_grow.target = 0.0;
        for m in self.tiles.iter_mut().chain(self.buttons.iter_mut()) {
            m.press.target = 0.0;
        }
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
    on_theme: &dyn Fn(DockThemeMode),
) -> PanelOutcome {
    let mut panel = ControlCenterPanel::new(state, theme.mode, hmon_raw, lang);
    // Its glass pours out of the icon it opened from (`anchor`, the icon's bottom center).
    panel.icon = Some(anchor);
    // The snapshot can be a moment old (play/pause, the track): read the player afresh now
    // and keep it current while the panel is open.
    panel.media_watch = Some(MediaWatcher::start(panel.state.media.clone()));
    // Control Center sits in the screen's top-right corner, as on macOS, whichever top-bar
    // item it opened from; the placement keeps the usual margin from the edge.
    let corner = (monitor_rect.right(), anchor.1);
    run_glass_panel(
        corner,
        AnchorPlacement::BelowRight,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        scrub_targets,
        scrub_current,
        &mut panel,
        Some(on_theme),
    )
}

// ===========================================================================
// 4. Date & Time + Navigable Monthly Mini-Calendar & Notifications Panel
// ===========================================================================

/// A one-piece panel's glass pouring out of its top-bar item, or gathering back into it.
#[derive(Clone, Copy, Debug)]
enum CardFlow {
    /// The card in its place.
    Rest,
    /// Pouring out, this many seconds since the panel opened.
    Opening(f32),
    /// Gathering back, `elapsed` seconds since the panel began to close, from the shape its
    /// glass had then, and how far into the opening it was (`None`: it had opened).
    Closing {
        elapsed: f32,
        from: ModuleShape,
        opened_for: Option<f32>,
    },
}

/// A one-piece panel's glass leaving the top bar as Control Center's does: one droplet under
/// its item that blooms into the card, tall before wide, on the same viscous springs, its
/// content fading in and rising into place row by row from the top; and gathering back into a
/// droplet the item takes in, its content gone first. Only the glass's shape moves: its
/// material stays the panel's own.
#[derive(Clone, Copy, Debug)]
struct CardPour {
    /// The item's bottom center on screen; `None` pours out of the card's top center.
    icon: Option<(i32, i32)>,
    /// The same in card pixels, once the panel is placed (`open`).
    source: Option<(f32, f32)>,
    flow: CardFlow,
}

impl CardPour {
    /// The content's top row fades in from `INK_START` seconds into the opening and its bottom
    /// row `INK_CASCADE` later, each over `INK_FADE` seconds as it rises `INK_RISE` DIPs into
    /// place.
    const INK_START: f32 = 0.2;
    const INK_CASCADE: f32 = 0.16;
    const INK_FADE: f32 = 0.2;
    const INK_RISE: f32 = 8.0;

    const fn new(icon: Option<(i32, i32)>) -> Self {
        Self {
            icon,
            source: None,
            flow: CardFlow::Rest,
        }
    }

    /// How long the card takes to pour out: its width settles last.
    const fn length() -> f32 {
        ControlCenterPanel::FLOW_WIDTH_LAG + ControlCenterPanel::FLOW_SETTLE
    }

    /// Places the item over the card (its top-left `card` on screen) and pours out, or rests
    /// at once when the panel opens without animating (scrubbing from another one).
    fn open(&mut self, animated: bool, card: (i32, i32)) {
        self.source = self
            .icon
            .map(|(x, y)| ((x - card.0) as f32, (y - card.1) as f32));
        self.flow = if animated {
            CardFlow::Opening(0.0)
        } else {
            CardFlow::Rest
        };
    }

    /// Starts gathering back from wherever the glass is (`rest` the card in its place); how
    /// long it takes.
    fn close(&mut self, rest: ModuleShape, scale: f32) -> f32 {
        let opened_for = match self.flow {
            CardFlow::Rest => None,
            CardFlow::Opening(elapsed) => Some(elapsed),
            CardFlow::Closing { opened_for, .. } => opened_for,
        };
        let from = self.shape(rest, scale);
        self.flow = CardFlow::Closing {
            elapsed: 0.0,
            from,
            opened_for,
        };
        ControlCenterPanel::GATHER
    }

    fn step(&mut self, dt: f32) {
        match &mut self.flow {
            CardFlow::Rest => {}
            CardFlow::Opening(elapsed) => {
                *elapsed += dt;
                if *elapsed >= Self::length() {
                    self.flow = CardFlow::Rest;
                }
            }
            CardFlow::Closing { elapsed, .. } => {
                *elapsed = (*elapsed + dt).min(ControlCenterPanel::GATHER);
            }
        }
    }

    fn is_moving(&self) -> bool {
        match self.flow {
            CardFlow::Rest => false,
            CardFlow::Opening(_) => true,
            CardFlow::Closing { elapsed, .. } => elapsed < ControlCenterPanel::GATHER,
        }
    }

    /// Seconds into the opening, while the glass pours out.
    fn opening(&self) -> Option<f32> {
        match self.flow {
            CardFlow::Opening(elapsed) => Some(elapsed),
            _ => None,
        }
    }

    /// The droplet's center as it leaves the bar, in card pixels: just under the item, kept
    /// over the card (`rest`).
    fn drop_center(&self, rest: &ModuleShape, scale: f32) -> [f32; 2] {
        let r = ControlCenterPanel::DROP * 0.5 * scale;
        let [x0, y0, x1, _] = rest.bounds();
        // The bar's lower edge sits the panel's gap (4 DIPs) above the card.
        let (x, y) = self.source.unwrap_or((rest.center[0], y0 - 4.0 * scale));
        [x.clamp(x0 + r, x1 - r), y + r]
    }

    /// The glass now; `rest`, the card in its place, once it has poured out.
    fn shape(&self, rest: ModuleShape, scale: f32) -> ModuleShape {
        match self.flow {
            CardFlow::Rest => rest,
            CardFlow::Opening(elapsed) => self.bloomed(rest, scale, elapsed),
            CardFlow::Closing { elapsed, from, .. } => {
                let e = smoothstep(0.0, 1.0, elapsed / ControlCenterPanel::GATHER);
                let to = self.drop_center(&rest, scale);
                let end = ControlCenterPanel::DROP_END * 0.5 * scale;
                let mix = |a: f32, b: f32| a + (b - a) * e;
                let half_size = [mix(from.half_size[0], end), mix(from.half_size[1], end)];
                ModuleShape {
                    center: [mix(from.center[0], to[0]), mix(from.center[1], to[1])],
                    half_size,
                    radius: mix(from.radius, end).min(half_size[0]).min(half_size[1]),
                    ..rest
                }
            }
        }
    }

    /// The card `elapsed` seconds into the opening: grown about the droplet, tall before wide
    /// (and, liquid keeping its volume, thinning as it widens past its place), as round as a
    /// droplet until it nears its size.
    fn bloomed(&self, rest: ModuleShape, scale: f32, elapsed: f32) -> ModuleShape {
        let wide = flow_curve(
            elapsed - ControlCenterPanel::FLOW_WIDTH_LAG,
            ControlCenterPanel::FLOW_WIDTH,
        );
        let tall =
            flow_curve(elapsed, ControlCenterPanel::FLOW_HEIGHT) - 0.28 * (wide - 1.0).max(0.0);
        let drop = ControlCenterPanel::DROP * 0.5 * scale;
        let from = self.drop_center(&rest, scale);
        let half_size = [
            (rest.half_size[0] * wide).max(drop),
            (rest.half_size[1] * tall).max(drop),
        ];
        let round = half_size[0].min(half_size[1]);
        let grown = (half_size[0] / rest.half_size[0])
            .min(half_size[1] / rest.half_size[1])
            .min(1.0);
        ModuleShape {
            center: [
                from[0] + (rest.center[0] - from[0]) * wide,
                from[1] + (rest.center[1] - from[1]) * tall,
            ],
            half_size,
            radius: (round + (rest.radius - round) * smoothstep(0.55, 1.0, grown)).min(round),
            ..rest
        }
    }

    /// When the content's row `order` (0 its top row, 1 its bottom one) starts to fade in,
    /// in seconds into the opening.
    fn content_start(order: f32) -> f32 {
        Self::INK_START + Self::INK_CASCADE * order
    }

    /// How opaque the content's row `order` is now (`0..=1`), and how far (pixels) below its
    /// place it still sits.
    fn content(&self, order: f32, scale: f32) -> (f32, f32) {
        let at = |elapsed: f32| {
            let reveal = ((elapsed - Self::content_start(order)) / Self::INK_FADE).clamp(0.0, 1.0);
            // Fading in softly, it rises into place, most of the way while still faint.
            (
                smoothstep(0.0, 1.0, reveal),
                Self::INK_RISE * scale * (1.0 - reveal) * (1.0 - reveal),
            )
        };
        match self.flow {
            CardFlow::Rest => (1.0, 0.0),
            CardFlow::Opening(elapsed) => at(elapsed),
            CardFlow::Closing {
                elapsed,
                opened_for,
                ..
            } => {
                let (ink, rise) = opened_for.map_or((1.0, 0.0), at);
                let gone = smoothstep(0.0, 0.5, elapsed / ControlCenterPanel::GATHER);
                (ink * (1.0 - gone), rise)
            }
        }
    }
}

/// One month on the calendar: the one in view, or one sliding away as another comes in.
#[derive(Clone, Copy, Debug)]
struct MonthPage {
    year: i32,
    month: u8,
    /// Where it sits, in turns: 0 in place, -1 gone to the left, 1 waiting on the right.
    slide: Spring,
}

impl MonthPage {
    /// How opaque its grid is where it sits: clear in place, dimming as it slides away.
    fn grid_alpha(&self) -> f32 {
        smoothstep(0.0, 1.0, 1.0 - 0.7 * self.slide.value.abs())
    }

    /// How opaque its title is: gone before it is halfway, so two titles barely cross.
    fn title_alpha(&self) -> f32 {
        smoothstep(0.4, 1.0, 1.0 - self.slide.value.abs())
    }
}

/// The calendar's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CalButton {
    Previous,
    Today,
    Next,
    Notifications,
    DateSettings,
}

impl CalButton {
    const ALL: [Self; 5] = [
        Self::Previous,
        Self::Today,
        Self::Next,
        Self::Notifications,
        Self::DateSettings,
    ];
}

/// The clock and calendar under the top bar's clock. Its glass pours out of the clock as
/// Control Center's does out of its icon (`CardPour`), its rows fading in from the top. The
/// clock's digits roll up as they change; months turn as a strip sliding under the grid's
/// edges, and turning back mid-slide brings the leaving month back from where it is; today's
/// mark pops as it appears and when Today is pressed.
/// Its buttons light up and press with springs, ‹ and › kicking the way they turn.
struct ClockCalendarPanel {
    lang: Language,
    use_24h: bool,
    now: LocalClockNow,
    /// The month in view: the last of `pages`.
    view_year: i32,
    view_month: u8,
    /// The month in view and any still sliding away from it, the oldest first.
    pages: Vec<MonthPage>,
    /// The clock's text, and the one before it, whose changed digits roll away as the new
    /// ones roll in over `ROLL_TIME`, `roll` seconds in.
    time_text: String,
    time_from: String,
    roll: f32,
    /// Today's mark, a jelly pop resting at 0.
    today_pop: Spring,
    /// Whether today's mark has popped in as the panel opened.
    today_shown: bool,
    buttons: [Motion; 5],
    pour: CardPour,
    /// Pixels per DIP, from the last draw: the layout follows it.
    scale: f32,
}

impl ClockCalendarPanel {
    const WIDTH: f32 = 316.0;
    const HEIGHT: f32 = 358.0;
    const CORNER: f32 = 16.0;
    const PAD: f32 = 16.0;
    const NAV_Y: f32 = Self::PAD + 58.0;
    const WEEKDAYS_Y: f32 = Self::NAV_Y + 28.0;
    const GRID_Y: f32 = Self::WEEKDAYS_Y + 20.0;
    const ROW_H: f32 = 25.0;
    const FOOT_Y: f32 = Self::GRID_Y + 6.0 * Self::ROW_H + 6.0;
    /// How far (DIPs) a month's grid slides over a whole turn: its width, the months side by
    /// side as a strip; and its title, which fades as it goes.
    const GRID_SHIFT: f32 = Self::WIDTH - Self::PAD * 2.0;
    const TITLE_SHIFT: f32 = 24.0;
    /// How far (DIPs) a clock digit rolls in from below, and away above: out of its band.
    const ROLL: f32 = 18.0;
    /// How long (seconds) a digit takes to roll: a fixed ease-out, so the clock, ticking every
    /// second, draws only that long each second.
    const ROLL_TIME: f32 = 0.24;
    /// The content's rows, top to bottom, which appear one after another as the glass pours
    /// out: the time, the date, the month with its buttons, the weekdays, six weeks, then the
    /// two actions.
    const BANDS: usize = 12;

    fn new(lang: Language, use_24h: bool) -> Self {
        Self::at(lang, use_24h, LocalClockNow::now())
    }

    /// The panel as it opens at `now`.
    fn at(lang: Language, use_24h: bool, now: LocalClockNow) -> Self {
        let time_text = Self::time_text(&now, use_24h);
        Self {
            lang,
            use_24h,
            now,
            view_year: now.year,
            view_month: now.month,
            pages: vec![MonthPage {
                year: now.year,
                month: now.month,
                slide: Spring::at(0.0),
            }],
            time_from: time_text.clone(),
            time_text,
            roll: Self::ROLL_TIME,
            today_pop: Spring::default(),
            today_shown: true,
            buttons: [Motion::default(); 5],
            pour: CardPour::new(None),
            scale: 1.0,
        }
    }

    fn time_text(now: &LocalClockNow, use_24h: bool) -> String {
        if use_24h {
            format!("{:02}:{:02}:{:02}", now.hour, now.minute, now.second)
        } else {
            let suffix = if now.hour < 12 { "AM" } else { "PM" };
            let h12 = match now.hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{h12}:{:02}:{:02} {suffix}", now.minute, now.second)
        }
    }

    fn inner_w() -> f32 {
        Self::WIDTH - Self::PAD * 2.0
    }

    /// A rectangle given in DIPs, in card pixels.
    fn px(&self, x: f32, y: f32, w: f32, h: f32) -> UiRect {
        let s = self.scale;
        UiRect::new(x * s, y * s, w * s, h * s)
    }

    /// A button's rectangle, in card pixels.
    fn button_rect(&self, button: CalButton) -> UiRect {
        let right = Self::PAD + Self::inner_w();
        let row = |x: f32, y: f32, h: f32| self.px(x, y, Self::inner_w() + 8.0, h);
        match button {
            CalButton::Next => self.px(right - 24.0, Self::NAV_Y, 24.0, 24.0),
            CalButton::Today => self.px(right - 76.0, Self::NAV_Y, 48.0, 24.0),
            CalButton::Previous => self.px(right - 104.0, Self::NAV_Y, 24.0, 24.0),
            CalButton::Notifications => row(Self::PAD - 4.0, Self::FOOT_Y + 8.0, 28.0),
            CalButton::DateSettings => row(Self::PAD - 4.0, Self::FOOT_Y + 38.0, 26.0),
        }
    }

    fn button_at(&self, lx: f32, ly: f32) -> Option<CalButton> {
        CalButton::ALL
            .into_iter()
            .find(|&b| self.button_rect(b).contains(lx, ly))
    }

    /// The card in its place, in card pixels, as the window draws it.
    fn rest(&self) -> ModuleShape {
        let s = self.scale;
        let (w, h) = ((Self::WIDTH * s).round(), (Self::HEIGHT * s).round());
        ModuleShape {
            center: [w * 0.5, h * 0.5],
            half_size: [w * 0.5, h * 0.5],
            radius: (Self::CORNER * s).round(),
            ink: 1.0,
            rise: 0.0,
        }
    }

    /// Turns to `year`/`month`, sliding the month in view out the way the calendar turns and
    /// the new one in from the other side.
    fn show_month(&mut self, year: i32, month: u8) {
        let target = (year, month);
        if target == (self.view_year, self.view_month) {
            return;
        }
        let dir = if target > (self.view_year, self.view_month) {
            1.0
        } else {
            -1.0
        };
        (self.view_year, self.view_month) = target;
        // The month in view leaves the way the calendar turns; one already leaving keeps going.
        for page in &mut self.pages {
            if page.slide.target.abs() < 0.5 {
                page.slide.target = -dir;
            }
        }
        if let Some(i) = self.pages.iter().position(|p| (p.year, p.month) == target) {
            // Turning back to a month still sliding away: it comes back from where it is.
            let mut page = self.pages.remove(i);
            page.slide.target = 0.0;
            self.pages.push(page);
        } else {
            self.pages.push(MonthPage {
                year,
                month,
                slide: Spring {
                    value: dir,
                    velocity: 0.0,
                    target: 0.0,
                },
            });
        }
        // Turning fast, the months furthest gone go at once: no more than three slide.
        while self.pages.len() > 3 {
            self.pages.remove(0);
        }
    }

    /// Turns `delta` months (-1 back, 1 on), kicking the arrow that turns that way.
    fn step_month(&mut self, delta: i32) {
        let (year, month) = if delta < 0 {
            CalendarMonth::prev_month(self.view_year, self.view_month)
        } else {
            CalendarMonth::next_month(self.view_year, self.view_month)
        };
        let arrow = if delta < 0 {
            CalButton::Previous
        } else {
            CalButton::Next
        };
        self.buttons[arrow as usize].pop.velocity += 7.0;
        self.show_month(year, month);
    }

    /// Back to this month; today's mark pops either way.
    fn go_today(&mut self) {
        self.show_month(self.now.year, self.now.month);
        self.today_pop.velocity += 7.0;
    }

    /// Takes the clock's reading `next`; whether anything shown changed. Changed digits roll.
    fn tick(&mut self, next: LocalClockNow) -> bool {
        let day = |n: &LocalClockNow| (n.year, n.month, n.day);
        let new_day = day(&next) != day(&self.now);
        self.now = next;
        if new_day {
            // Today's mark moves on to the new day with a pop.
            self.today_pop.velocity += 7.0;
        }
        let text = Self::time_text(&next, self.use_24h);
        if text == self.time_text {
            return new_day;
        }
        self.time_from = std::mem::replace(&mut self.time_text, text);
        self.roll = 0.0;
        true
    }

    /// Sets the canvas for the content's row `band` (`BANDS` of them, top to bottom), as the
    /// glass pours out or gathers back; whether it shows at all.
    fn enter_band(&self, c: &mut PanelCanvas<'_>, base_oy: f32, band: usize) -> bool {
        let order = band as f32 / (Self::BANDS - 1) as f32;
        let (ink, rise) = self.pour.content(order, c.scale);
        c.ink = ink;
        c.oy = base_oy + rise;
        ink > 0.003
    }

    /// The content's row that today's mark sits in, when today is in view.
    fn today_band(&self) -> Option<usize> {
        if (self.view_year, self.view_month) != (self.now.year, self.now.month) {
            return None;
        }
        let today = (self.now.year, self.now.month, self.now.day);
        let cal = CalendarMonth::build(self.view_year, self.view_month, today);
        cal.cells.iter().position(|c| c.is_today).map(|i| 4 + i / 7)
    }

    /// The clock, its changed digits rolling: the old ones up and away, the new ones in from
    /// below, inside its `line`.
    fn draw_clock(&self, c: &mut PanelCanvas<'_>, line: UiRect) {
        let role = FontRole::LargeNum;
        let rgb = c.text_rgb();
        // Eased out: quick off the mark, settling into place.
        let roll = 1.0 - (1.0 - (self.roll / Self::ROLL_TIME).clamp(0.0, 1.0)).powi(3);
        let lift = Self::ROLL * c.scale;
        let to: Vec<char> = self.time_text.chars().collect();
        let from: Vec<char> = self.time_from.chars().collect();
        // Digits share one width, so a ticking time keeps its layout; one that changes length
        // (9:59:59 to 10:00:00) rolls as a whole.
        let whole = from.len() != to.len();
        // Each character where the whole line lays it out: after the text before it.
        let xs = |c: &PanelCanvas<'_>, text: &str| {
            text.char_indices()
                .map(|(i, _)| line.x + c.measure_text_w(&text[..i], role))
                .collect::<Vec<f32>>()
        };
        let (to_x, from_x) = (xs(c, &self.time_text), xs(c, &self.time_from));
        let glyph = |c: &mut PanelCanvas<'_>, ch: char, x: f32, dy: f32, alpha: f32| {
            if alpha > 0.003 {
                let mut buf = [0u8; 4];
                let r = UiRect::new(x, line.y + dy, line.right() - x, line.h);
                c.draw_text(
                    ch.encode_utf8(&mut buf),
                    r,
                    role,
                    TextAlign::Left,
                    rgb,
                    0.98 * alpha,
                );
            }
        };
        // The digits' own band (they stand 6 to 21 DIPs down their line): one rolling away
        // leaves it as the next comes in, the two never in it together.
        let s = c.scale;
        let band = UiRect::new(line.x, line.y + 4.5 * s, line.w, 18.0 * s);
        c.clipped(band, |c| {
            for (i, &ch) in to.iter().enumerate() {
                if !whole && from.get(i) == Some(&ch) {
                    glyph(c, ch, to_x[i], 0.0, 1.0);
                } else {
                    glyph(c, ch, to_x[i], (1.0 - roll) * lift, roll.clamp(0.0, 1.0));
                }
            }
            for (i, &ch) in from.iter().enumerate() {
                if whole || to.get(i) != Some(&ch) {
                    glyph(c, ch, from_x[i], -roll * lift, (1.0 - roll).clamp(0.0, 1.0));
                }
            }
        });
    }

    /// A button's highlight: it lights up under the pointer and darkens, shrinking a touch, as
    /// it is pressed.
    fn draw_button_glow(&self, c: &mut PanelCanvas<'_>, button: CalButton, radius: f32) {
        let m = self.buttons[button as usize];
        let glow = (m.hover.value + 0.6 * m.press.value).clamp(0.0, 1.6);
        if glow <= 0.003 {
            return;
        }
        let r = self.button_rect(button);
        let k = 0.05 * m.press.value;
        let r = UiRect::new(
            r.x + r.w * k * 0.5,
            r.y + r.h * k * 0.5,
            r.w * (1.0 - k),
            r.h * (1.0 - k),
        );
        c.fill_rounded_rect(r, radius, c.hover_rgb(), c.hover_alpha() * glow);
    }
}

impl GlassPanelController for ClockCalendarPanel {
    fn size_dip(&self) -> (f32, f32) {
        (Self::WIDTH, Self::HEIGHT)
    }

    fn corner_radius_dip(&self) -> f32 {
        Self::CORNER
    }

    /// Opened only by a click, as Control Center: it keeps the bar's other items from opening
    /// under the pointer (`menu_bar_controller::scrubs_to`).
    fn supports_scrub(&self) -> bool {
        false
    }

    /// Timed to the turn of each second, so the seconds roll on time with one wake a second.
    fn wants_timer_ms(&self) -> Option<u32> {
        Some(ms_to_next_second(self.now.millisecond))
    }

    fn on_timer(&mut self) -> bool {
        self.tick(LocalClockNow::now())
    }

    fn glass_body(&self) -> Option<GlassTile> {
        if matches!(self.pour.flow, CardFlow::Rest) {
            return None;
        }
        let shape = self.pour.shape(self.rest(), self.scale);
        Some(GlassTile {
            center: shape.center,
            half_size: shape.half_size,
            radius: shape.radius,
            lift: 0.0,
        })
    }

    fn morphs_open(&self) -> bool {
        true
    }

    fn on_open(&mut self, animated: bool, card: (i32, i32)) {
        self.pour.open(animated, card);
        self.today_shown = !animated;
    }

    fn on_close(&mut self) -> Option<f32> {
        Some(self.pour.close(self.rest(), self.scale))
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        let over = pt.and_then(|(x, y)| self.button_at(x, y));
        for button in CalButton::ALL {
            self.buttons[button as usize].hover.target =
                if over == Some(button) { 1.0 } else { 0.0 };
        }
    }

    fn animate(&mut self, dt: f32) {
        self.pour.step(dt);
        if !self.today_shown {
            // Today's mark pops as its row fades in.
            match (self.pour.opening(), self.today_band()) {
                (Some(elapsed), Some(band)) => {
                    let order = band as f32 / (Self::BANDS - 1) as f32;
                    if elapsed >= CardPour::content_start(order) + 0.08 {
                        self.today_pop.velocity += 7.0;
                        self.today_shown = true;
                    }
                }
                _ => self.today_shown = true,
            }
        }
        for page in &mut self.pages {
            page.slide.step(dt, 240.0, 0.84);
        }
        // Months that slid all the way out are gone.
        let last = self.pages.len().saturating_sub(1);
        let mut index = 0;
        self.pages.retain(|page| {
            let keep = index == last || page.slide.is_moving() || page.slide.value.abs() < 0.999;
            index += 1;
            keep
        });
        self.roll = (self.roll + dt).min(Self::ROLL_TIME);
        self.today_pop.step(dt, 420.0, 0.36);
        for m in &mut self.buttons {
            m.step(dt);
        }
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        let was_pouring = !matches!(self.pour.flow, CardFlow::Rest);
        let before_any_ink = was_pouring
            && (0..Self::BANDS).any(|band| {
                let order = band as f32 / (Self::BANDS - 1) as f32;
                self.pour.content(order, self.scale).0 > 0.003
            });
        let before_pages = self.pages.len() > 1 || self.pages.iter().any(|p| p.slide.is_moving());
        let before_roll = self.roll;
        let before_today_pop = self.today_pop.value;
        let before_buttons = self
            .buttons
            .map(|m| (m.hover.value, m.press.value, m.pop.value));

        self.animate(dt);

        let now_pouring = !matches!(self.pour.flow, CardFlow::Rest);
        if was_pouring || now_pouring {
            let after_any_ink = (0..Self::BANDS).any(|band| {
                let order = band as f32 / (Self::BANDS - 1) as f32;
                self.pour.content(order, self.scale).0 > 0.003
            });
            return if !before_any_ink && !after_any_ink {
                ContentDirty::None
            } else {
                ContentDirty::All
            };
        }

        let moved = |a: f32, b: f32| (a - b).abs() > 1e-6;
        let now_pages = self.pages.len() > 1 || self.pages.iter().any(|p| p.slide.is_moving());
        if before_pages || now_pages || moved(before_today_pop, self.today_pop.value) {
            return ContentDirty::All;
        }

        let s = self.scale;
        let pad = Self::PAD * s;
        let inner_w = Self::inner_w() * s;
        let mut dirty = ContentDirty::None;
        if moved(before_roll, self.roll) {
            // Strictly covers `draw_clock`'s clip band (`[pad + 2.5*s, pad + 20.5*s]`) without
            // overlapping Band 1 (`pad + 26.0*s`).
            dirty = dirty.merge(ContentDirty::Rect(UiRect::new(
                pad - 2.0 * s,
                pad + 1.0 * s,
                inner_w + 4.0 * s,
                21.0 * s,
            )));
        }
        for button in CalButton::ALL {
            let i = button as usize;
            let (bh, bpr, bp) = before_buttons[i];
            let m = self.buttons[i];
            if moved(bh, m.hover.value) || moved(bpr, m.press.value) || moved(bp, m.pop.value) {
                // `14.0 * s` covers the `12.0 * s` arrow kick nudge and rounded highlight glow.
                dirty = dirty.merge(ContentDirty::Rect(
                    self.button_rect(button).inflate(14.0 * s),
                ));
            }
        }
        dirty
    }

    fn is_animating(&self) -> bool {
        self.pour.is_moving()
            || self.pages.len() > 1
            || self.pages.iter().any(|p| p.slide.is_moving())
            || self.roll < Self::ROLL_TIME
            || self.today_pop.is_moving()
            || self.buttons.iter().any(Motion::is_moving)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, _hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        let s = c.scale;
        let strings = ui_strings(self.lang);
        let pad = Self::PAD * s;
        let inner_w = Self::inner_w() * s;
        let base_oy = c.oy;

        let band_visible = |c: &PanelCanvas<'_>, y0: f32, y1: f32| {
            c.clip
                .is_none_or(|clip| c.oy + y0 < clip[3] && c.oy + y1 > clip[1])
        };

        // The live clock and today's date.
        if self.enter_band(c, base_oy, 0) && band_visible(c, pad - 2.0 * s, pad + 26.0 * s) {
            self.draw_clock(c, UiRect::new(pad, pad - 2.0 * s, inner_w, 28.0 * s));
        }
        if self.enter_band(c, base_oy, 1) && band_visible(c, pad + 26.0 * s, pad + 44.0 * s) {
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
        }

        // The month, turning, and its ‹ Today › buttons.
        let nav_y = Self::NAV_Y * s;
        if self.enter_band(c, base_oy, 2) && band_visible(c, pad + 48.0 * s, nav_y + 30.0 * s) {
            c.draw_divider(pad, pad + inner_w, pad + 50.0 * s);
            let prev = self.button_rect(CalButton::Previous);
            let title = UiRect::new(pad, nav_y, prev.x - pad - 4.0 * s, 24.0 * s);
            let text_rgb = c.text_rgb();
            c.clipped(
                UiRect::new(title.x, title.y - 4.0 * s, title.w, title.h + 8.0 * s),
                |c| {
                    for page in &self.pages {
                        let a = page.title_alpha();
                        if a <= 0.003 {
                            continue;
                        }
                        let name = format!(
                            "{} {}",
                            strings.months_full[(page.month.saturating_sub(1) as usize) % 12],
                            page.year
                        );
                        let dx = page.slide.value * Self::TITLE_SHIFT * s;
                        c.draw_text(
                            &name,
                            UiRect::new(title.x + dx, title.y, title.w, title.h),
                            FontRole::Semibold,
                            TextAlign::Left,
                            text_rgb,
                            0.96 * a,
                        );
                    }
                },
            );
            for (button, label, dir) in [
                (CalButton::Previous, "‹", -1.0),
                (CalButton::Today, strings.today, 0.0),
                (CalButton::Next, "›", 1.0),
            ] {
                self.draw_button_glow(c, button, 6.0 * s);
                let r = self.button_rect(button);
                // The arrows kick the way they turn the calendar.
                let nudge = dir * 12.0 * s * self.buttons[button as usize].pop.value;
                c.draw_text(
                    label,
                    UiRect::new(r.x + nudge, r.y, r.w, r.h),
                    FontRole::Small,
                    TextAlign::Center,
                    c.text_rgb(),
                    0.94,
                );
            }
        }

        // The weekdays' letters.
        let col_w = inner_w / 7.0;
        let wd_y = Self::WEEKDAYS_Y * s;
        if self.enter_band(c, base_oy, 3) && band_visible(c, wd_y - 2.0 * s, wd_y + 20.0 * s) {
            for (col, letter) in strings.weekdays_letter.iter().enumerate() {
                c.draw_text(
                    letter,
                    UiRect::new(pad + col as f32 * col_w, wd_y, col_w, 18.0 * s),
                    FontRole::Small,
                    TextAlign::Center,
                    c.muted_rgb(),
                    0.84,
                );
            }
        }

        // Six weeks of each month on the page, sliding under the grid's edges as it turns.
        let (grid_y, row_h) = (Self::GRID_Y * s, Self::ROW_H * s);
        let grid_visible = c.clip.is_none_or(|clip| {
            let top = base_oy + grid_y - row_h;
            let bot = base_oy + grid_y + 7.0 * row_h + CardPour::INK_RISE * s;
            top < clip[3] && bot > clip[1]
        });
        if grid_visible {
            let today = (self.now.year, self.now.month, self.now.day);
            let months: Vec<(MonthPage, CalendarMonth)> = self
                .pages
                .iter()
                .map(|p| (*p, CalendarMonth::build(p.year, p.month, today)))
                .collect();
            let pop = 1.0 + 0.4 * self.today_pop.value;
            for row in 0..6 {
                if !self.enter_band(c, base_oy, 4 + row) {
                    continue;
                }
                let y = grid_y + row as f32 * row_h;
                if !band_visible(c, y - row_h, y + row_h * 2.0) {
                    continue;
                }
                let (text_rgb, muted_rgb, accent) = (c.text_rgb(), c.muted_rgb(), c.accent_rgb());
                c.clipped(UiRect::new(pad, y - row_h, inner_w, row_h * 3.0), |c| {
                    for (page, cal) in &months {
                        let a = page.grid_alpha();
                        if a <= 0.003 {
                            continue;
                        }
                        let dx = page.slide.value * Self::GRID_SHIFT * s;
                        for col in 0..7 {
                            let cell = cal.cells[row * 7 + col];
                            let r = UiRect::new(pad + col as f32 * col_w + dx, y, col_w, row_h);
                            if cell.is_today {
                                c.fill_circle(r.cx(), r.cy(), 11.0 * s * pop, accent, 0.94 * a);
                            }
                            let (fg, alpha) = if cell.is_today {
                                ((255, 255, 255), 0.96)
                            } else if cell.in_current_month {
                                (text_rgb, 0.96)
                            } else {
                                (muted_rgb, 0.45)
                            };
                            c.draw_text(
                                &cell.day.to_string(),
                                r,
                                if cell.is_today {
                                    FontRole::Semibold
                                } else {
                                    FontRole::Small
                                },
                                TextAlign::Center,
                                fg,
                                alpha * a,
                            );
                        }
                    }
                });
            }
        }

        // Notifications, and Date & Time Settings.
        for (band, button, label) in [
            (10, CalButton::Notifications, strings.open_notifications),
            // A menu item like the one above it, as macOS's "Date & Time Settings…".
            (11, CalButton::DateSettings, strings.open_calendar_settings),
        ] {
            if !self.enter_band(c, base_oy, band)
                || !band_visible(c, Self::FOOT_Y * s - 2.0 * s, Self::HEIGHT * s)
            {
                continue;
            }
            if button == CalButton::Notifications {
                c.draw_divider(pad, pad + inner_w, Self::FOOT_Y * s);
            }
            self.draw_button_glow(c, button, 8.0 * s);
            let r = self.button_rect(button);
            c.draw_text(
                label,
                UiRect::new(r.x + 4.0 * s, r.y, r.w - 8.0 * s, r.h),
                FontRole::Regular,
                TextAlign::Left,
                c.text_rgb(),
                0.94,
            );
        }
        c.ink = 1.0;
        c.oy = base_oy;
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(button) = self.button_at(lx, ly) else {
            return PanelAction::None;
        };
        self.buttons[button as usize].press.target = 1.0;
        match button {
            CalButton::Previous => self.step_month(-1),
            CalButton::Next => self.step_month(1),
            CalButton::Today => self.go_today(),
            CalButton::Notifications => {
                trigger_windows_notification_center();
                return PanelAction::Close(PanelOutcome::Closed);
            }
            CalButton::DateSettings => {
                open_shell_target("ms-settings:dateandtime");
                return PanelAction::Close(PanelOutcome::Closed);
            }
        }
        PanelAction::Redraw
    }

    fn on_drag_end(&mut self) {
        for m in &mut self.buttons {
            m.press.target = 0.0;
        }
    }

    /// Page Up and Page Down turn the months, and Home comes back to this one.
    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_PRIOR.0 {
            self.step_month(-1);
        } else if vk == VK_NEXT.0 {
            self.step_month(1);
        } else if vk == VK_HOME.0 {
            self.go_today();
        } else {
            return PanelAction::None;
        }
        PanelAction::Redraw
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_clock_calendar_panel(
    anchor: (i32, i32),
    icon: (i32, i32),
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
    // Its glass pours out of the clock (`icon`, its bottom center).
    panel.pour = CardPour::new(Some(icon));
    // Laid out at the window's scale from the first frame, before it draws.
    panel.scale = dpi_scale.clamp(1.0, 2.5);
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
        None,
    )
}

// ===========================================================================
// 4b. Live Timers & Agenda Popover (Menu Bar Live Pill)
// ===========================================================================

const LIVE_PRESET_MINUTES: [u32; 4] = [5, 10, 15, 25];
const LIVE_MAX_TIMERS: usize = 3;
const LIVE_MAX_EVENTS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveHit {
    TimerToggle(ItemId),
    TimerAddMin(ItemId),
    TimerRemove(ItemId),
    Preset(u32),
    Event(ItemId, Date),
    OpenTimers,
    OpenCalendar,
}

struct LiveAgendaTimerPanel {
    lang: Language,
    use_24h: bool,
    calendar: CalendarData,
    runtime: Runtime,
    now: DateTime,
    now_ms: u64,
    timers: Vec<LiveTimer>,
    events: Vec<UpcomingEvent>,
    hits: Vec<(UiRect, LiveHit)>,
    focused: Option<LiveHit>,
    pressed: Option<LiveHit>,
    /// When `true` (production), timer mutations also persist via `spawn_calendar_command`.
    dispatch_ipc: bool,
}

impl LiveAgendaTimerPanel {
    fn new(
        calendar: CalendarData,
        runtime: Runtime,
        now: DateTime,
        now_ms: u64,
        lang: Language,
        use_24h: bool,
        dispatch_ipc: bool,
    ) -> Self {
        let mut s = Self {
            lang,
            use_24h,
            calendar,
            runtime,
            now,
            now_ms,
            timers: Vec::new(),
            events: Vec::new(),
            hits: Vec::new(),
            focused: None,
            pressed: None,
            dispatch_ipc,
        };
        s.refresh_lists();
        s
    }

    fn refresh_lists(&mut self) {
        self.timers = active_timers(&self.calendar, &self.runtime, self.now_ms);
        self.timers.truncate(LIVE_MAX_TIMERS);
        self.events = upcoming_events(&self.calendar, self.now, 2, LIVE_MAX_EVENTS);
        if let Some(foc) = self.focused
            && !self.order().contains(&foc)
        {
            self.focused = None;
        }
    }

    fn order(&self) -> Vec<LiveHit> {
        let mut items = Vec::with_capacity(16);
        for timer in &self.timers {
            items.push(LiveHit::TimerToggle(timer.id));
            items.push(LiveHit::TimerAddMin(timer.id));
            items.push(LiveHit::TimerRemove(timer.id));
        }
        for m in LIVE_PRESET_MINUTES {
            items.push(LiveHit::Preset(m));
        }
        for ev in &self.events {
            items.push(LiveHit::Event(ev.event_id, ev.start.date));
        }
        items.push(LiveHit::OpenTimers);
        items.push(LiveHit::OpenCalendar);
        items
    }

    fn hit_at(&self, lx: f32, ly: f32) -> Option<LiveHit> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(lx, ly))
            .map(|(_, hit)| *hit)
    }

    fn step_focus(&mut self, delta: isize) -> bool {
        let order = self.order();
        if order.is_empty() {
            return false;
        }
        let next = match self
            .focused
            .and_then(|f| order.iter().position(|&x| x == f))
        {
            Some(idx) => order[(idx as isize + delta).rem_euclid(order.len() as isize) as usize],
            None => {
                if delta >= 0 {
                    order[0]
                } else {
                    order[order.len() - 1]
                }
            }
        };
        self.focused = Some(next);
        true
    }

    fn activate(&mut self, hit: LiveHit) -> PanelAction {
        match hit {
            LiveHit::TimerToggle(id) => {
                let is_running = self
                    .timers
                    .iter()
                    .find(|t| t.id == id)
                    .is_some_and(LiveTimer::is_running);
                if is_running {
                    self.calendar.pause_timer(id, self.now_ms);
                    if self.dispatch_ipc {
                        crate::ecosystem::spawn_calendar_command(
                            crate::ecosystem::CalendarCommand::PauseTimer { timer: id },
                            self.lang,
                        );
                    }
                } else {
                    self.calendar.resume_timer(id, self.now_ms);
                    if self.dispatch_ipc {
                        crate::ecosystem::spawn_calendar_command(
                            crate::ecosystem::CalendarCommand::ResumeTimer { timer: id },
                            self.lang,
                        );
                    }
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::TimerAddMin(id) => {
                self.calendar.add_timer_time(id, 60_000, self.now_ms);
                if self.dispatch_ipc {
                    crate::ecosystem::spawn_calendar_command(
                        crate::ecosystem::CalendarCommand::AddTimerTime {
                            timer: id,
                            extra_ms: 60_000,
                        },
                        self.lang,
                    );
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::TimerRemove(id) => {
                self.calendar.remove_timer(id);
                if self.dispatch_ipc {
                    crate::ecosystem::spawn_calendar_command(
                        crate::ecosystem::CalendarCommand::RemoveTimer { timer: id },
                        self.lang,
                    );
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::Preset(mins) => {
                let duration_ms = u64::from(mins) * 60_000;
                self.calendar
                    .start_quick_timer(duration_ms, String::new(), self.now_ms);
                if self.dispatch_ipc {
                    crate::ecosystem::spawn_calendar_command(
                        crate::ecosystem::CalendarCommand::StartTimer {
                            duration_ms,
                            label: String::new(),
                        },
                        self.lang,
                    );
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::Event(event_id, date) => PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarEvent { event_id, date },
            )),
            LiveHit::OpenTimers => PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarSection(Section::Timer),
            )),
            LiveHit::OpenCalendar => PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarSection(Section::Calendar),
            )),
        }
    }

    fn computed_height_dip(&self) -> f32 {
        let timer_rows = self.timers.len().max(1) as f32;
        let timers_h = if self.timers.is_empty() {
            34.0
        } else {
            timer_rows * 56.0
        };
        let events_h = if self.events.is_empty() {
            32.0
        } else {
            self.events.len() as f32 * 38.0
        };
        (16.0
            + 26.0
            + 20.0
            + timers_h
            + 4.0
            + 20.0
            + 30.0
            + 22.0
            + 20.0
            + events_h
            + 12.0
            + 28.0
            + 16.0)
            .clamp(280.0, 520.0)
    }
}

impl GlassPanelController for LiveAgendaTimerPanel {
    fn supports_scrub(&self) -> bool {
        true
    }

    fn size_dip(&self) -> (f32, f32) {
        (332.0, self.computed_height_dip())
    }

    fn wants_timer_ms(&self) -> Option<u32> {
        let ms = next_timer_tick_ms(&self.calendar, &self.runtime, self.now_ms)?;
        Some((ms.saturating_add(20)).clamp(40, 1_050) as u32)
    }

    fn on_wake(&mut self) -> bool {
        if !self.dispatch_ipc {
            return false;
        }
        let (now, now_ms) = spotlight_now_snapshot();
        self.now = now;
        self.now_ms = now_ms;
        self.refresh_lists();
        true
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let ui = ui_strings(self.lang);
        let cal = calendar_strings(self.lang);
        let pad = 16.0 * s;
        let total_w = 332.0 * s;
        let inner_w = total_w - pad * 2.0;

        self.hits.clear();
        let mut y = pad;

        // Title
        c.draw_text(
            ui.menubar_live_title,
            UiRect::new(pad, y, inner_w, 22.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        y += 26.0 * s;

        // Section 1: Active Timers
        c.draw_text(
            ui.menubar_live_active_timers,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.86,
        );
        y += 20.0 * s;

        if self.timers.is_empty() {
            c.draw_text(
                ui.menubar_live_no_timers,
                UiRect::new(pad, y + 4.0 * s, inner_w, 22.0 * s),
                FontRole::Regular,
                TextAlign::Left,
                c.muted_rgb(),
                0.76,
            );
            y += 34.0 * s;
        } else {
            let amber = (255u8, 159u8, 10u8);
            for timer in &self.timers {
                let card = UiRect::new(pad, y, inner_w, 50.0 * s);
                c.fill_rounded_rect(
                    card,
                    11.0 * s,
                    c.hover_rgb(),
                    if c.dark { 0.14 } else { 0.08 },
                );

                // Countdown & label
                let rem_text = timer.formatted_remaining();
                let name = if timer.label.is_empty() {
                    cal.timer
                } else {
                    timer.label.as_str()
                };
                c.draw_text(
                    &rem_text,
                    UiRect::new(card.x + 12.0 * s, card.y + 5.0 * s, 116.0 * s, 22.0 * s),
                    FontRole::Title,
                    TextAlign::Left,
                    c.text_rgb(),
                    if timer.is_paused() { 0.72 } else { 0.98 },
                );
                c.draw_text(
                    name,
                    UiRect::new(card.x + 12.0 * s, card.y + 26.0 * s, 116.0 * s, 16.0 * s),
                    FontRole::Small,
                    TextAlign::Left,
                    c.muted_rgb(),
                    0.86,
                );

                // Action buttons on right: Pause/Resume, +1m, Remove
                let btn_h = 26.0 * s;
                let btn_y = card.y + (card.h - 4.0 * s - btn_h) * 0.5;
                let gap = 5.0 * s;
                let rm_w = 26.0 * s;
                let add_w = 38.0 * s;
                let tog_w = 32.0 * s;
                let rm_rect = UiRect::new(card.right() - 10.0 * s - rm_w, btn_y, rm_w, btn_h);
                let add_rect = UiRect::new(rm_rect.x - gap - add_w, btn_y, add_w, btn_h);
                let tog_rect = UiRect::new(add_rect.x - gap - tog_w, btn_y, tog_w, btn_h);

                let tog_hit = LiveHit::TimerToggle(timer.id);
                let add_hit = LiveHit::TimerAddMin(timer.id);
                let rm_hit = LiveHit::TimerRemove(timer.id);

                for (rect, hit, text, primary) in [
                    (
                        tog_rect,
                        tog_hit,
                        if timer.is_running() { "❚❚" } else { "▶" },
                        true,
                    ),
                    (add_rect, add_hit, ui.menubar_live_plus_one_min, false),
                    (rm_rect, rm_hit, "×", false),
                ] {
                    self.hits.push((rect, hit));
                    let hov = c.over(hover_pt, rect);
                    let prs = self.pressed == Some(hit);
                    let foc = self.focused == Some(hit);
                    let (bg, alpha, fg) = if primary {
                        let a = if prs {
                            0.72
                        } else if hov {
                            0.98
                        } else {
                            0.86
                        };
                        (amber, a, (255, 255, 255))
                    } else {
                        let a = if prs {
                            0.36
                        } else if hov {
                            (c.hover_alpha() * 1.45).min(0.42)
                        } else if c.dark {
                            0.18
                        } else {
                            0.12
                        };
                        (c.hover_rgb(), a, c.text_rgb())
                    };
                    c.fill_rounded_rect(rect, 8.0 * s, bg, alpha);
                    if foc {
                        c.stroke_rounded_rect(rect, 8.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
                    }
                    c.draw_text(text, rect, FontRole::Small, TextAlign::Center, fg, 0.96);
                }

                // Subtle bottom progress bar
                let frac = if timer.duration_ms > 0 {
                    (timer.remaining_ms as f32 / timer.duration_ms as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let bar_track = UiRect::new(
                    card.x + 10.0 * s,
                    card.bottom() - 5.0 * s,
                    card.w - 20.0 * s,
                    2.5 * s,
                );
                c.fill_rounded_rect(bar_track, 1.25 * s, c.hover_rgb(), 0.16);
                if frac > 0.01 {
                    let bar_fill = UiRect::new(
                        bar_track.x,
                        bar_track.y,
                        (bar_track.w * frac).max(3.0 * s),
                        bar_track.h,
                    );
                    c.fill_rounded_rect(
                        bar_fill,
                        1.25 * s,
                        amber,
                        if timer.is_paused() { 0.55 } else { 0.92 },
                    );
                }

                y += 56.0 * s;
            }
        }

        // Section 2: Quick Timer Presets (5m, 10m, 15m, 25m)
        y += 4.0 * s;
        c.draw_text(
            ui.menubar_live_quick_timers,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.86,
        );
        y += 20.0 * s;

        let preset_gap = 8.0 * s;
        let preset_w = (inner_w - preset_gap * 3.0) / 4.0;
        let preset_h = 30.0 * s;
        for (idx, &mins) in LIVE_PRESET_MINUTES.iter().enumerate() {
            let rect = UiRect::new(
                pad + idx as f32 * (preset_w + preset_gap),
                y,
                preset_w,
                preset_h,
            );
            let hit = LiveHit::Preset(mins);
            self.hits.push((rect, hit));
            let hov = c.over(hover_pt, rect);
            let prs = self.pressed == Some(hit);
            let foc = self.focused == Some(hit);
            let alpha = if prs {
                0.38
            } else if hov {
                (c.hover_alpha() * 1.45).min(0.42)
            } else if c.dark {
                0.15
            } else {
                0.10
            };
            c.fill_rounded_rect(rect, 9.0 * s, c.hover_rgb(), alpha);
            if foc {
                c.stroke_rounded_rect(rect, 9.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
            }
            let m_str = mins.to_string();
            let label = fill(ui.menubar_live_in_minutes, &[&m_str]);
            c.draw_text(
                &label,
                rect,
                FontRole::Semibold,
                TextAlign::Center,
                c.text_rgb(),
                0.95,
            );
        }
        y += preset_h + 12.0 * s;

        c.draw_divider(pad, pad + inner_w, y);
        y += 10.0 * s;

        // Section 3: Upcoming Agenda
        c.draw_text(
            ui.menubar_live_up_next,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.86,
        );
        y += 20.0 * s;

        if self.events.is_empty() {
            c.draw_text(
                ui.menubar_live_no_events,
                UiRect::new(pad, y + 4.0 * s, inner_w, 22.0 * s),
                FontRole::Regular,
                TextAlign::Left,
                c.muted_rgb(),
                0.76,
            );
            y += 32.0 * s;
        } else {
            for ev in &self.events {
                let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 36.0 * s);
                let hit = LiveHit::Event(ev.event_id, ev.start.date);
                self.hits.push((row, hit));
                let hov = c.over(hover_pt, row);
                let prs = self.pressed == Some(hit);
                let foc = self.focused == Some(hit);
                if prs {
                    c.fill_rounded_rect(row, 9.0 * s, c.accent_rgb(), 0.24);
                } else if hov {
                    c.fill_rounded_rect(row, 9.0 * s, c.hover_rgb(), c.hover_alpha());
                }
                if foc {
                    c.stroke_rounded_rect(row, 9.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
                }

                let dot_rgb = rgb_from_u32(ev.color & 0x00FF_FFFF);
                c.fill_circle(row.x + 12.0 * s, row.cy(), 4.0 * s, dot_rgb, 0.95);

                let when = format_event_when(ev, self.now, self.lang, self.use_24h);
                let when_w = c.measure_text_w(&when, FontRole::Small).min(110.0 * s);
                let title_w = (row.w - 30.0 * s - when_w - 10.0 * s).max(40.0 * s);
                c.draw_text(
                    &ev.title,
                    UiRect::new(row.x + 24.0 * s, row.y, title_w, row.h),
                    FontRole::Semibold,
                    TextAlign::Left,
                    c.text_rgb(),
                    0.96,
                );
                c.draw_text(
                    &when,
                    UiRect::new(row.right() - when_w - 8.0 * s, row.y, when_w, row.h),
                    FontRole::Small,
                    TextAlign::Right,
                    c.muted_rgb(),
                    0.88,
                );
                y += 38.0 * s;
            }
        }

        // Footer: Open Timers / Open Calendar
        y += 4.0 * s;
        c.draw_divider(pad, pad + inner_w, y);
        y += 8.0 * s;
        let half_w = (inner_w - 8.0 * s) * 0.5;
        let foot_h = 28.0 * s;
        for (idx, (hit, label)) in [
            (LiveHit::OpenTimers, ui.menubar_live_open_timers),
            (LiveHit::OpenCalendar, ui.menubar_live_open_calendar),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = UiRect::new(pad + idx as f32 * (half_w + 8.0 * s), y, half_w, foot_h);
            self.hits.push((rect, hit));
            let hov = c.over(hover_pt, rect);
            let prs = self.pressed == Some(hit);
            let foc = self.focused == Some(hit);
            if prs {
                c.fill_rounded_rect(rect, 8.0 * s, c.accent_rgb(), 0.24);
            } else if hov {
                c.fill_rounded_rect(rect, 8.0 * s, c.hover_rgb(), c.hover_alpha());
            }
            if foc {
                c.stroke_rounded_rect(rect, 8.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
            }
            c.draw_text(
                label,
                rect,
                FontRole::Small,
                TextAlign::Center,
                c.text_rgb(),
                0.92,
            );
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let hit = self.hit_at(lx, ly);
        self.pressed = hit;
        if let Some(h) = hit {
            self.focused = Some(h);
            PanelAction::Redraw
        } else {
            PanelAction::None
        }
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if self.hit_at(lx, ly) == Some(pressed) {
            return self.activate(pressed);
        }
        PanelAction::Redraw
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_DOWN.0 {
            return if self.step_focus(1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_UP.0 {
            return if self.step_focus(-1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_TAB.0 {
            let delta = if current_ui_modifiers().shift { -1 } else { 1 };
            return if self.step_focus(delta) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            if let Some(foc) = self.focused {
                return self.activate(foc);
            }
            return PanelAction::None;
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_live_agenda_timer_panel(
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
    let (calendar, runtime) = crate::ecosystem::load_calendar_snapshot();
    let (now, now_ms) = spotlight_now_snapshot();
    let mut panel = LiveAgendaTimerPanel::new(calendar, runtime, now, now_ms, lang, use_24h, true);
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
        None,
    )
}

// ===========================================================================
// 4c. Now Playing Media Popover (Interactive Liquid Glass Transport Controls)
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NpButton {
    Previous,
    PlayPause,
    Next,
}

impl NpButton {
    const ALL: [Self; 3] = [Self::Previous, Self::PlayPause, Self::Next];
}

struct NowPlayingPanel {
    media: MediaPlaybackState,
    lang: Language,
    media_watch: Option<MediaWatcher>,
    cover_cache: Option<CachedCoverArt>,
    /// The colour of the cover, which the glass is of.
    dye: Dye,
    scale: f32,
    pressed: Option<NpButton>,
    focused: Option<NpButton>,
}

impl NowPlayingPanel {
    const WIDTH: f32 = 304.0;
    const HEIGHT: f32 = 148.0;

    fn new(media: MediaPlaybackState, lang: Language) -> Self {
        let mut dye = Dye::none();
        dye.take(media.cover(), true);
        Self {
            media,
            lang,
            media_watch: None,
            cover_cache: None,
            dye,
            scale: 1.0,
            pressed: None,
            focused: None,
        }
    }

    fn button_rect(&self, button: NpButton) -> UiRect {
        let s = self.scale;
        let w = Self::WIDTH * s;
        let cx = w * 0.5;
        let cy = 114.0 * s;
        let play_sz = 38.0 * s;
        let side_sz = 34.0 * s;
        let step = 54.0 * s;
        match button {
            NpButton::Previous => UiRect::new(
                cx - step - side_sz * 0.5,
                cy - side_sz * 0.5,
                side_sz,
                side_sz,
            ),
            NpButton::PlayPause => {
                UiRect::new(cx - play_sz * 0.5, cy - play_sz * 0.5, play_sz, play_sz)
            }
            NpButton::Next => UiRect::new(
                cx + step - side_sz * 0.5,
                cy - side_sz * 0.5,
                side_sz,
                side_sz,
            ),
        }
    }

    fn trigger(&mut self, button: NpButton) -> PanelAction {
        if !self.media.active {
            return PanelAction::None;
        }
        let cmd = match button {
            NpButton::Previous => MediaCommand::Previous,
            NpButton::PlayPause => {
                self.media.playing = !self.media.playing;
                MediaCommand::PlayPause
            }
            NpButton::Next => MediaCommand::Next,
        };
        send_media_command(cmd);
        if let Some(watch) = &self.media_watch {
            watch.kick();
        }
        PanelAction::Redraw
    }

    fn refresh_media(&mut self) -> bool {
        match self.media_watch.as_ref().and_then(MediaWatcher::take) {
            Some(next) if next != self.media => {
                self.media = next;
                self.cover_cache = None;
                self.dye.take(self.media.cover(), false);
                true
            }
            _ => false,
        }
    }
}

impl GlassPanelController for NowPlayingPanel {
    fn size_dip(&self) -> (f32, f32) {
        (Self::WIDTH, Self::HEIGHT)
    }

    fn corner_radius_dip(&self) -> f32 {
        22.0
    }

    fn glass_dye(&self) -> Option<(usize, [f32; 4])> {
        let dye = self.dye.now();
        (dye[3] > 0.0).then_some((0, dye))
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        let before = self.dye.ink();
        self.dye.step(dt);
        if before == self.dye.ink() {
            ContentDirty::None
        } else {
            ContentDirty::All
        }
    }

    fn is_animating(&self) -> bool {
        self.dye.is_moving()
    }

    fn wake_with(&mut self, wake: PanelWake) {
        if let Some(watch) = &self.media_watch {
            watch.on_change(move || wake.wake());
        }
    }

    fn on_wake(&mut self) -> bool {
        self.refresh_media()
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        let s = c.scale;
        let ui = ui_strings(self.lang);
        let pad = 16.0 * s;
        let art = UiRect::new(pad, pad, 62.0 * s, 62.0 * s);
        let active = self.media.active;
        let (on_dye, dyed) = self.dye.ink();
        let ink = mix_rgb(c.text_rgb(), on_dye, dyed);
        let quiet = mix_rgb(c.muted_rgb(), on_dye, dyed);
        let hover = mix_rgb(c.hover_rgb(), on_dye, dyed);

        match self.media.thumbnail.as_ref().filter(|_| active) {
            Some(bitmap) => {
                let radius = 12.0 * s;
                let (dw, dh) = (
                    art.w.round().max(1.0) as usize,
                    art.h.round().max(1.0) as usize,
                );
                let key = (
                    bitmap.width,
                    bitmap.height,
                    bitmap.bgra_premul.as_ptr() as usize,
                    dw as u32,
                    dh as u32,
                    radius.to_bits(),
                );
                if self
                    .cover_cache
                    .as_ref()
                    .is_none_or(|cached| cached.key != key)
                {
                    let pixels = prebake_rounded_bitmap(bitmap, dw, dh, radius);
                    self.cover_cache = Some(CachedCoverArt {
                        key,
                        w: dw,
                        h: dh,
                        pixels,
                    });
                }
                if let Some(cached) = &self.cover_cache {
                    c.blit_premul_rect(&cached.pixels, cached.w, cached.h, art);
                }
            }
            None => {
                let bg_alpha = if c.dark { 0.14 } else { 0.55 };
                c.fill_rounded_rect(art, 12.0 * s, (255, 255, 255), bg_alpha);
                c.draw_glyph(PanelGlyph::Note, art.cx(), art.cy(), 24.0 * s, quiet, 0.92);
            }
        }

        let tx = art.right() + 12.0 * s;
        let tw = (Self::WIDTH * s - tx - pad).max(40.0 * s);
        c.draw_text(
            ui.now_playing,
            UiRect::new(tx, pad + 2.0 * s, tw, 15.0 * s),
            FontRole::Small,
            TextAlign::Left,
            quiet,
            0.84,
        );
        if active && !self.media.title.trim().is_empty() {
            c.draw_text(
                &self.media.title,
                UiRect::new(tx, pad + 20.0 * s, tw, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                ink,
                0.98,
            );
            if !self.media.artist.trim().is_empty() {
                c.draw_text(
                    &self.media.artist,
                    UiRect::new(tx, pad + 42.0 * s, tw, 16.0 * s),
                    FontRole::Small,
                    TextAlign::Left,
                    quiet,
                    0.90,
                );
            }
        } else {
            c.draw_text(
                ui.nothing_playing,
                UiRect::new(tx, pad + 22.0 * s, tw, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                quiet,
                0.88,
            );
        }

        c.draw_divider(pad, Self::WIDTH * s - pad, 88.0 * s);

        let play_glyph = if self.media.playing {
            PanelGlyph::Pause
        } else {
            PanelGlyph::Play
        };
        for (button, glyph, glyph_sz) in [
            (NpButton::Previous, PanelGlyph::Backward, 17.0),
            (NpButton::PlayPause, play_glyph, 19.0),
            (NpButton::Next, PanelGlyph::Forward, 17.0),
        ] {
            let rect = self.button_rect(button);
            let hov = active && c.over(hover_pt, rect);
            let prs = active && self.pressed == Some(button);
            let foc = self.focused == Some(button);
            let squish = if prs { 0.90 } else { 1.0 };

            if button == NpButton::PlayPause && active {
                let bg_alpha = if prs {
                    0.34
                } else if hov {
                    0.26
                } else if c.dark {
                    0.16
                } else {
                    0.12
                };
                c.fill_circle(rect.cx(), rect.cy(), rect.w * 0.5 * squish, hover, bg_alpha);
            } else if hov || prs {
                c.fill_circle(
                    rect.cx(),
                    rect.cy(),
                    rect.w * 0.5 * squish,
                    hover,
                    if prs { 0.30 } else { c.hover_alpha() * 1.2 },
                );
            }

            if foc {
                c.stroke_rounded_rect(rect, rect.w * 0.5, 1.5 * s, c.accent_rgb(), 0.95);
            }

            let (rgb, alpha) = if active { (ink, 0.98) } else { (quiet, 0.55) };
            c.draw_glyph(
                glyph,
                rect.cx(),
                rect.cy(),
                glyph_sz * s * squish,
                rgb,
                alpha,
            );
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let hit = NpButton::ALL
            .into_iter()
            .find(|&b| self.button_rect(b).contains(lx, ly));
        if self.pressed != hit {
            self.pressed = hit;
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if self.button_rect(pressed).contains(lx, ly) {
            self.trigger(pressed)
        } else {
            PanelAction::Redraw
        }
    }

    fn on_drag_end(&mut self) {
        self.pressed = None;
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_TAB.0 {
            let delta = if current_ui_modifiers().shift { -1 } else { 1 };
            let next_idx = match self.focused {
                None => {
                    if delta > 0 {
                        0
                    } else {
                        NpButton::ALL.len() - 1
                    }
                }
                Some(b) => {
                    let cur = NpButton::ALL.iter().position(|&x| x == b).unwrap_or(1) as isize;
                    (cur + delta).rem_euclid(NpButton::ALL.len() as isize) as usize
                }
            };
            self.focused = Some(NpButton::ALL[next_idx]);
            return PanelAction::Redraw;
        }
        if vk == VK_SPACE.0 || vk == VK_RETURN.0 {
            let target = self.focused.unwrap_or(NpButton::PlayPause);
            return self.trigger(target);
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_now_playing_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    initial_media: MediaPlaybackState,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = NowPlayingPanel::new(initial_media.clone(), lang);
    panel.media_watch = Some(MediaWatcher::start(initial_media));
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
        None,
    )
}

// ===========================================================================
// 5. Spotlight Universal Search (Floating Central Liquid Glass Bar)
// ===========================================================================

const SPOTLIGHT_MAX_ROWS: usize = 7;

struct SpotlightPanel {
    lang: Language,
    use_24h: bool,
    quick_actions: bool,
    query: TextField,
    catalog: Arc<[SpotlightItem]>,
    calendar: CalendarData,
    runtime: Runtime,
    now: DateTime,
    now_ms: u64,
    results: Vec<SpotlightEntry>,
    selected: usize,
    pressed: Option<usize>,
    row_rects: Vec<UiRect>,
}

fn current_ui_modifiers() -> UiModifiers {
    // Tests press keys of their own: whoever types on the PC meanwhile is not part of them.
    if cfg!(test) {
        return UiModifiers { ctrl: false, shift: false, alt: false };
    }
    // SAFETY: `GetKeyState` queries the thread's synchronous key state table without side effects.
    unsafe {
        UiModifiers {
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
            shift: GetKeyState(VK_SHIFT.0 as i32) < 0,
            alt: GetKeyState(VK_MENU.0 as i32) < 0,
        }
    }
}

fn spotlight_now_snapshot() -> (DateTime, u64) {
    let clock = LocalClockNow::now();
    let local = DateTime {
        date: Date::new(clock.year, clock.month, clock.day),
        time: TimeOfDay::new(clock.hour, clock.minute),
    };
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    (local, unix_ms)
}

fn rgb_from_u32(hex: u32) -> (u8, u8, u8) {
    (
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

/// The round mark of a search result with no icon of its own, centred on `bcx`, `bcy`.
fn draw_result_badge(
    c: &mut PanelCanvas<'_>,
    item: &SpotlightEntry,
    bcx: f32,
    bcy: f32,
    is_sel: bool,
) {
    let s = c.scale;
    let (badge_bg, badge_bg_alpha, badge_fg) = if is_sel {
        ((255, 255, 255), 0.24, (255, 255, 255))
    } else if let Some(rgb) = item.accent_rgb {
        let tint = rgb_from_u32(rgb);
        (tint, 0.20, tint)
    } else {
        match item.kind {
            SpotlightItemKind::Timer => ((255, 159, 10), 0.20, (255, 159, 10)),
            SpotlightItemKind::Alarm => ((255, 105, 97), 0.20, (255, 105, 97)),
            SpotlightItemKind::Action => {
                let glyph = if c.dark {
                    mix_rgb(c.accent_rgb(), (255, 255, 255), 0.45)
                } else {
                    c.accent_rgb()
                };
                (c.accent_rgb(), 0.18, glyph)
            }
            SpotlightItemKind::Calculator | SpotlightItemKind::Converter => {
                ((48, 209, 88), 0.18, (48, 209, 88))
            }
            SpotlightItemKind::OpenWindow => ((64, 156, 255), 0.20, (64, 156, 255)),
            SpotlightItemKind::Clipboard => ((175, 130, 255), 0.20, (175, 130, 255)),
            _ => (c.hover_rgb(), 0.14, c.text_rgb()),
        }
    };
    c.fill_circle(bcx, bcy, 13.0 * s, badge_bg, badge_bg_alpha);
    use mako_ui::cupertino as set;
    let icon = match item.kind {
        SpotlightItemKind::Action => set::BOLT_FILL,
        SpotlightItemKind::Setting => set::SLIDER_HORIZONTAL_3,
        SpotlightItemKind::Clipboard => set::DOC_ON_CLIPBOARD_FILL,
        SpotlightItemKind::Timer => set::TIMER,
        SpotlightItemKind::Alarm => set::ALARM,
        SpotlightItemKind::CalendarEvent => set::CALENDAR,
        SpotlightItemKind::Calculator => set::EQUAL,
        SpotlightItemKind::Converter => set::ARROW_RIGHT_ARROW_LEFT,
        SpotlightItemKind::OpenWindow => set::MACWINDOW,
        SpotlightItemKind::App => set::SQUARE_GRID_2X2_FILL,
        SpotlightItemKind::Folder => set::FOLDER,
        SpotlightItemKind::RecentFile => set::DOC_FILL,
    };
    c.draw_symbol(icon, bcx, bcy, 14.0 * s, badge_fg, 0.96);
}

impl SpotlightPanel {
    #[allow(clippy::too_many_arguments)]
    fn new(
        catalog: Arc<[SpotlightItem]>,
        calendar: CalendarData,
        runtime: Runtime,
        now: DateTime,
        now_ms: u64,
        lang: Language,
        use_24h: bool,
        quick_actions: bool,
    ) -> Self {
        let mut s = Self {
            lang,
            use_24h,
            quick_actions,
            query: TextField::new("", 96),
            catalog,
            calendar,
            runtime,
            now,
            now_ms,
            results: Vec::new(),
            selected: 0,
            pressed: None,
            row_rects: Vec::new(),
        };
        s.recompute_results();
        s
    }

    fn recompute_results(&mut self) {
        self.results = build_spotlight_results(
            self.query.text(),
            &self.catalog,
            &self.calendar,
            &self.runtime,
            self.now,
            self.now_ms,
            self.lang,
            self.use_24h,
            self.quick_actions,
            SPOTLIGHT_MAX_ROWS,
        );
        self.pressed = None;
        if self.selected >= self.results.len() {
            self.selected = 0;
        }
    }

    fn hit_row(&self, lx: f32, ly: f32) -> Option<usize> {
        self.row_rects.iter().position(|r| r.contains(lx, ly))
    }

    fn step_selection(&mut self, delta: isize) -> bool {
        if self.results.is_empty() {
            return false;
        }
        let len = self.results.len() as isize;
        let next = (self.selected as isize + delta).rem_euclid(len) as usize;
        if next != self.selected {
            self.selected = next;
            return true;
        }
        false
    }

    fn activate_index(&self, idx: usize) -> PanelAction {
        let Some(entry) = self.results.get(idx) else {
            return PanelAction::None;
        };
        match &entry.action {
            SpotlightAction::CopyText(text) => {
                copy_text_to_clipboard(text);
                PanelAction::Close(PanelOutcome::Closed)
            }
            SpotlightAction::OpenFinderPath(path) => {
                PanelAction::Close(PanelOutcome::OpenFinderFolder(path.clone()))
            }
            SpotlightAction::LaunchTarget(target) => {
                PanelAction::Close(PanelOutcome::LaunchApp(target.clone()))
            }
            action => PanelAction::Close(PanelOutcome::SpotlightAction(action.clone())),
        }
    }
}

impl GlassPanelController for SpotlightPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (600.0, 444.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 16.0 * s;
        let inner_w = 600.0 * s - pad * 2.0;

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
        let query = self.query.text();
        if query.is_empty() {
            c.draw_text(
                str_tbl.search_placeholder,
                text_rect,
                FontRole::Title,
                TextAlign::Left,
                c.muted_rgb(),
                0.72,
            );
        } else {
            if let Some((from, to)) = self.query.selection() {
                let prefix: String = query.chars().take(from).collect();
                let upto: String = query.chars().take(to).collect();
                let x0 = c.measure_text_w(&prefix, FontRole::Title).min(text_rect.w);
                let x1 = c.measure_text_w(&upto, FontRole::Title).min(text_rect.w);
                if x1 > x0 {
                    c.fill_rounded_rect(
                        UiRect::new(
                            text_rect.x + x0,
                            text_rect.y + 9.0 * s,
                            (x1 - x0).max(2.0 * s),
                            28.0 * s,
                        ),
                        5.0 * s,
                        c.accent_rgb(),
                        0.32,
                    );
                }
            }
            c.draw_text(
                query,
                text_rect,
                FontRole::Title,
                TextAlign::Left,
                c.text_rgb(),
                0.98,
            );
            // Crisp caret line at the exact TextField cursor position
            let before_caret: String = query.chars().take(self.query.cursor()).collect();
            let tw = c
                .measure_text_w(&before_caret, FontRole::Title)
                .min(text_rect.w - 4.0);
            let caret = UiRect::new(
                text_rect.x + tw + 1.0 * s,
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
        } else {
            for (idx, item) in self.results.iter().enumerate() {
                let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 44.0 * s);
                self.row_rects.push(row);
                let is_sel = idx == self.selected;
                let is_pressed = self.pressed == Some(idx);
                let is_hov = c.over(hover_pt, row);
                if is_sel {
                    let alpha = if is_pressed { 0.76 } else { 0.90 };
                    c.fill_rounded_rect(row, 10.0 * s, c.accent_rgb(), alpha);
                } else if is_pressed {
                    c.fill_rounded_rect(
                        row,
                        10.0 * s,
                        c.hover_rgb(),
                        (c.hover_alpha() * 1.45).min(0.45),
                    );
                } else if is_hov {
                    c.fill_rounded_rect(row, 10.0 * s, c.hover_rgb(), c.hover_alpha());
                }

                draw_result_badge(c, item, row.x + 22.0 * s, row.cy(), is_sel);

                let fg = if is_sel {
                    (255, 255, 255)
                } else {
                    c.text_rgb()
                };
                // Nearer to the text than elsewhere: clear glass may be of any tone under it.
                let sub_fg = if is_sel {
                    (235, 244, 255)
                } else {
                    mix_rgb(c.muted_rgb(), c.text_rgb(), 0.5)
                };
                c.draw_text(
                    &item.title,
                    UiRect::new(
                        row.x + 44.0 * s,
                        row.y + 4.0 * s,
                        row.w - 56.0 * s,
                        20.0 * s,
                    ),
                    FontRole::Semibold,
                    TextAlign::Left,
                    fg,
                    0.98,
                );
                c.draw_text(
                    &item.subtitle,
                    UiRect::new(
                        row.x + 44.0 * s,
                        row.y + 23.0 * s,
                        row.w - 56.0 * s,
                        16.0 * s,
                    ),
                    FontRole::Small,
                    TextAlign::Left,
                    sub_fg,
                    0.88,
                );
                y += 46.0 * s;
            }
        }

        // Bottom keyboard hint bar
        let footer_y = 444.0 * s - 32.0 * s;
        c.draw_divider(pad, pad + inner_w, footer_y);
        c.draw_text(
            str_tbl.search_footer_hint,
            UiRect::new(pad, footer_y + 6.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Center,
            c.muted_rgb(),
            0.78,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if let Some(idx) = self.hit_row(lx, ly) {
            self.selected = idx;
            self.pressed = Some(idx);
            return PanelAction::Redraw;
        }
        self.pressed = None;
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if self.hit_row(lx, ly) == Some(pressed) {
            self.selected = pressed;
            return self.activate_index(pressed);
        }
        PanelAction::Redraw
    }

    fn on_wheel(&mut self, delta_lines: f32) -> bool {
        if delta_lines > 0.0 {
            self.step_selection(-1)
        } else if delta_lines < 0.0 {
            self.step_selection(1)
        } else {
            false
        }
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_DOWN.0 {
            return if self.step_selection(1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_UP.0 {
            return if self.step_selection(-1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_TAB.0 {
            let delta = if current_ui_modifiers().shift { -1 } else { 1 };
            return if self.step_selection(delta) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_PRIOR.0 && !self.results.is_empty() && self.selected != 0 {
            self.selected = 0;
            return PanelAction::Redraw;
        }
        if vk == VK_NEXT.0 && !self.results.is_empty() && self.selected + 1 != self.results.len() {
            self.selected = self.results.len() - 1;
            return PanelAction::Redraw;
        }
        if vk == VK_RETURN.0 {
            return self.activate_index(self.selected);
        }
        let mut clipboard = SystemClipboard;
        match self
            .query
            .key(to_ui_key(vk), current_ui_modifiers(), &mut clipboard)
        {
            FieldEvent::Edited => {
                self.recompute_results();
                PanelAction::Redraw
            }
            FieldEvent::Moved => PanelAction::Redraw,
            FieldEvent::Kept | FieldEvent::Ignored => PanelAction::None,
        }
    }

    fn on_char(&mut self, ch: char) -> bool {
        match self.query.char(ch) {
            FieldEvent::Edited => {
                self.recompute_results();
                true
            }
            FieldEvent::Moved => true,
            FieldEvent::Kept | FieldEvent::Ignored => false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_spotlight_search(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    catalog: Arc<[SpotlightItem]>,
    lang: Language,
    use_24h: bool,
    quick_actions: bool,
    backdrop: GlassBackdropContext<'_>,
) -> PanelOutcome {
    let (calendar, runtime) = crate::ecosystem::load_calendar_snapshot();
    let (now, now_ms) = spotlight_now_snapshot();
    let mut panel = SpotlightPanel::new(
        catalog,
        calendar,
        runtime,
        now,
        now_ms,
        lang,
        use_24h,
        quick_actions,
    );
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
        None,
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

        let side = 60.0 * s;
        let logo = UiRect::new(170.0 * s - side * 0.5, pad - 5.0 * s, side, side);
        c.draw_bitmap_rounded(&mako_logo(c.dark), logo, 0.0);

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

        self.close_btn = UiRect::new(
            170.0 * s - 56.0 * s,
            278.0 * s - 46.0 * s,
            112.0 * s,
            30.0 * s,
        );
        let hov = c.over(hover_pt, self.close_btn);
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
        None,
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
        let w = if self.lines.len() >= 6 { 456.0 } else { 360.0 };
        (
            w,
            (118.0 + self.lines.len() as f32 * 26.0).clamp(180.0, 440.0),
        )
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
                UiRect::new(pad, y, inner_w * 0.56, 20.0 * s),
                FontRole::Regular,
                TextAlign::Left,
                c.text_rgb(),
                0.94,
            );
            c.draw_text(
                right,
                UiRect::new(pad + inner_w * 0.56, y, inner_w * 0.44, 20.0 * s),
                FontRole::Small,
                TextAlign::Right,
                c.muted_rgb(),
                0.90,
            );
            y += 26.0 * s;
        }

        self.close_btn = UiRect::new(
            dw * s * 0.5 - 56.0 * s,
            dh * s - 46.0 * s,
            112.0 * s,
            30.0 * s,
        );
        let hov = c.over(hover_pt, self.close_btn);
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
        None,
    );
}

// ===========================================================================
// 7b. First-Run Welcome / Onboarding Liquid Glass Dialog
// ===========================================================================

/// Action chosen by the user when closing the Liquid Glass Welcome dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeOutcome {
    Dismissed,
    OpenSettings,
}

struct WelcomePanel {
    lang: Language,
    spotlight_hotkey: String,
    open_settings_btn: UiRect,
    start_btn: UiRect,
    focus_idx: usize, // 0 = Get Started (primary), 1 = Open Settings
    outcome: WelcomeOutcome,
}

impl GlassPanelController for WelcomePanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (468.0, 386.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let (dw, dh) = self.size_dip();
        let w = dw * s;
        let h = dh * s;
        let pad = 20.0 * s;
        let inner_w = w - pad * 2.0;
        let str_tbl = ui_strings(self.lang);

        c.draw_text(
            str_tbl.welcome_title,
            UiRect::new(pad, pad, inner_w, 26.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        c.draw_text(
            str_tbl.welcome_subtitle,
            UiRect::new(pad, pad + 26.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );
        c.draw_divider(pad, pad + inner_w, pad + 52.0 * s);

        let cards = [
            (
                str_tbl.welcome_spotlight_title,
                str_tbl.welcome_spotlight_desc,
                self.spotlight_hotkey.as_str(),
            ),
            (
                str_tbl.welcome_windows_title,
                str_tbl.welcome_windows_desc,
                "Alt+Tab",
            ),
            (
                str_tbl.welcome_apps_title,
                str_tbl.welcome_apps_desc,
                "Ctrl+Shift+P",
            ),
            (
                str_tbl.welcome_recovery_title,
                str_tbl.welcome_recovery_desc,
                "Ctrl+Alt+Shift+F11",
            ),
        ];

        let card_h = 54.0 * s;
        let card_gap = 8.0 * s;
        let mut y = pad + 64.0 * s;
        for (title, desc, badge) in cards {
            let r = UiRect::new(pad, y, inner_w, card_h);
            c.draw_card(r, 11.0 * s, false);

            let badge_w = ((badge.chars().count() as f32) * 6.4 + 18.0).clamp(58.0, 128.0) * s;
            let badge_r = UiRect::new(
                r.right() - badge_w - 10.0 * s,
                r.y + 10.0 * s,
                badge_w,
                20.0 * s,
            );
            c.fill_rounded_rect(badge_r, 6.0 * s, c.hover_rgb(), c.hover_alpha().max(0.14));
            c.draw_text(
                badge,
                badge_r,
                FontRole::Small,
                TextAlign::Center,
                c.text_rgb(),
                0.88,
            );

            c.draw_text(
                title,
                UiRect::new(
                    r.x + 12.0 * s,
                    r.y + 8.0 * s,
                    r.w - badge_w - 28.0 * s,
                    19.0 * s,
                ),
                FontRole::Semibold,
                TextAlign::Left,
                c.text_rgb(),
                0.96,
            );
            c.draw_text(
                desc,
                UiRect::new(r.x + 12.0 * s, r.y + 28.0 * s, r.w - 24.0 * s, 18.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.88,
            );
            y += card_h + card_gap;
        }

        let btn_h = 32.0 * s;
        let btn_y = h - pad - btn_h;
        let start_w = 128.0 * s;
        let settings_w = 138.0 * s;
        self.start_btn = UiRect::new(pad + inner_w - start_w, btn_y, start_w, btn_h);
        self.open_settings_btn = UiRect::new(
            self.start_btn.x - 10.0 * s - settings_w,
            btn_y,
            settings_w,
            btn_h,
        );

        let settings_hov = c.over(hover_pt, self.open_settings_btn) || self.focus_idx == 1;
        c.draw_card(self.open_settings_btn, 9.0 * s, settings_hov);
        c.draw_text(
            str_tbl.welcome_open_settings,
            self.open_settings_btn,
            FontRole::Semibold,
            TextAlign::Center,
            c.text_rgb(),
            0.95,
        );

        let start_hov = c.over(hover_pt, self.start_btn) || self.focus_idx == 0;
        let start_alpha = if start_hov { 0.96 } else { 0.86 };
        c.fill_rounded_rect(self.start_btn, 9.0 * s, c.accent_rgb(), start_alpha);
        c.draw_text(
            str_tbl.welcome_get_started,
            self.start_btn,
            FontRole::Semibold,
            TextAlign::Center,
            (255, 255, 255),
            0.98,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.open_settings_btn.contains(lx, ly) {
            self.outcome = WelcomeOutcome::OpenSettings;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if self.start_btn.contains(lx, ly) {
            self.outcome = WelcomeOutcome::Dismissed;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        const VK_TAB_CODE: u16 = 0x09;
        const VK_SPACE_CODE: u16 = 0x20;
        if vk == VK_ESCAPE.0 {
            self.outcome = WelcomeOutcome::Dismissed;
            PanelAction::Close(PanelOutcome::Closed)
        } else if vk == VK_TAB_CODE {
            self.focus_idx = 1 - self.focus_idx;
            PanelAction::Redraw
        } else if vk == VK_RETURN.0 || vk == VK_SPACE_CODE {
            self.outcome = if self.focus_idx == 1 {
                WelcomeOutcome::OpenSettings
            } else {
                WelcomeOutcome::Dismissed
            };
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

/// Shows Mako's centered Liquid Glass first-run Welcome dialog.
pub fn show_welcome_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    lang: Language,
    spotlight_hotkey: String,
    backdrop: GlassBackdropContext<'_>,
) -> WelcomeOutcome {
    let mut panel = WelcomePanel {
        lang,
        spotlight_hotkey,
        open_settings_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
        start_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
        focus_idx: 0,
        outcome: WelcomeOutcome::Dismissed,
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
        None,
    );
    panel.outcome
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
                let hov = c.over(hover_pt, r);
                if is_sel {
                    c.fill_rounded_rect(r, 8.0 * s, c.accent_rgb(), 0.90);
                } else if hov {
                    c.fill_rounded_rect(r, 8.0 * s, c.hover_rgb(), c.hover_alpha());
                }
                let fg = if is_sel {
                    (255, 255, 255)
                } else {
                    c.text_rgb()
                };
                let sub = if is_sel {
                    (232, 242, 255)
                } else {
                    c.muted_rgb()
                };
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

        let cancel_hov = c.over(hover_pt, self.cancel_btn);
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
        None,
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

        let cancel_hov = c.over(hover_pt, self.cancel_btn);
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
        None,
    );
    panel.confirmed
}

// ---------------------------------------------------------------------------
// 7. System Tray Panel (Liquid Glass popover with individual Menu Bar pinning)
// ---------------------------------------------------------------------------

type TrayPinChangeCb<'a> = &'a dyn Fn(&[String], &[TrayIconEntry]);

struct TrayPanel<'a> {
    items: Vec<TrayIconEntry>,
    pinned_keys: Vec<String>,
    lang: Language,
    scale: f32,
    focused: Option<usize>,
    scroll_y: f32,
    scroll_target: f32,
    /// Animated highlight pill position & visibility (spring-driven, settles to 0% idle).
    pill_y: f32,
    pill_vel: f32,
    pill_alpha: f32,
    pill_alpha_vel: f32,
    pill_target_y: f32,
    pill_visible: bool,
    /// Cached interactive rects in card coordinates (updated during `draw`).
    refresh_rect: UiRect,
    footer_rect: UiRect,
    list_viewport: UiRect,
    row_rects: Vec<(usize, UiRect, UiRect, UiRect)>, // (item_idx, row, pin_btn, menu_btn)
    on_pins_changed: Option<TrayPinChangeCb<'a>>,
}

impl<'a> TrayPanel<'a> {
    const WIDTH_DIP: f32 = 308.0;
    const HEADER_H_DIP: f32 = 42.0;
    const ROW_H_DIP: f32 = 42.0;
    const FOOTER_H_DIP: f32 = 42.0;
    const MAX_VISIBLE_ROWS: usize = 7;

    fn new(
        items: Vec<TrayIconEntry>,
        pinned_keys: Vec<String>,
        lang: Language,
        scale: f32,
        on_pins_changed: Option<TrayPinChangeCb<'a>>,
    ) -> Self {
        Self {
            items,
            pinned_keys,
            lang,
            scale: scale.clamp(1.0, 2.5),
            focused: None,
            scroll_y: 0.0,
            scroll_target: 0.0,
            pill_y: 0.0,
            pill_vel: 0.0,
            pill_alpha: 0.0,
            pill_alpha_vel: 0.0,
            pill_target_y: 0.0,
            pill_visible: false,
            refresh_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            footer_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            list_viewport: UiRect::new(0.0, 0.0, 0.0, 0.0),
            row_rects: Vec::new(),
            on_pins_changed,
        }
    }

    fn list_height_dip(&self) -> f32 {
        if self.items.is_empty() {
            92.0
        } else {
            let visible = self.items.len().clamp(1, Self::MAX_VISIBLE_ROWS) as f32;
            visible * Self::ROW_H_DIP + 8.0
        }
    }

    fn content_height_px(&self, s: f32) -> f32 {
        self.items.len() as f32 * Self::ROW_H_DIP * s + 8.0 * s
    }

    fn max_scroll_px(&self, s: f32) -> f32 {
        (self.content_height_px(s) - self.list_height_dip() * s).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        let max_s = self.max_scroll_px(self.scale);
        self.scroll_target = self.scroll_target.clamp(0.0, max_s);
        self.scroll_y = self.scroll_y.clamp(0.0, max_s);
    }

    fn ensure_focused_visible(&mut self) {
        let Some(idx) = self.focused else {
            return;
        };
        let s = self.scale;
        let row_h = Self::ROW_H_DIP * s;
        let top = idx as f32 * row_h;
        let bot = top + row_h;
        let view_h = (self.list_height_dip() - 8.0) * s;
        if top < self.scroll_target {
            self.scroll_target = top;
        } else if bot > self.scroll_target + view_h {
            self.scroll_target = (bot - view_h).max(0.0);
        }
        self.clamp_scroll();
    }

    fn toggle_pin_at(&mut self, idx: usize) {
        let Some(item) = self.items.get_mut(idx) else {
            return;
        };
        let key = item.id.clone();
        if let Some(pos) = self
            .pinned_keys
            .iter()
            .position(|k| k.trim().eq_ignore_ascii_case(&key))
        {
            self.pinned_keys.remove(pos);
            item.is_pinned = false;
        } else {
            self.pinned_keys.push(key);
            item.is_pinned = true;
        }
        // Re-sync `is_pinned` flags for all entries sharing the same key & keep order stable.
        for it in &mut self.items {
            it.is_pinned = self
                .pinned_keys
                .iter()
                .any(|k| k.trim().eq_ignore_ascii_case(&it.id));
        }
        if let Some(cb) = self.on_pins_changed {
            cb(&self.pinned_keys, &self.items);
        }
    }

    fn refresh_live(&mut self) {
        let fresh = query_tray_icons(&self.pinned_keys);
        self.items = fresh;
        if let Some(idx) = self.focused
            && idx >= self.items.len()
        {
            self.focused = self.items.len().checked_sub(1);
        }
        self.clamp_scroll();
        if let Some(cb) = self.on_pins_changed {
            cb(&self.pinned_keys, &self.items);
        }
    }

    fn invoke_row(&self, idx: usize, action: TrayAction) -> PanelAction {
        let Some(item) = self.items.get(idx) else {
            return PanelAction::None;
        };
        let _ = invoke_tray_icon(&item.uia_name, item.exe_path.as_deref(), action);
        PanelAction::Close(PanelOutcome::Closed)
    }

    fn draw_pin_glyph(
        c: &mut PanelCanvas<'_>,
        r: UiRect,
        pinned: bool,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let s = c.scale;
        let cx = r.cx();
        let cy = r.cy();
        if pinned {
            // Solid accent-tinted diamond/pin badge when pinned to the top menu bar.
            c.fill_circle(cx, cy, 4.2 * s, rgb, alpha);
            c.fill_circle(cx, cy, 1.8 * s, (255, 255, 255), 0.95);
        } else {
            // Crisp hollow ring when unpinned.
            c.stroke_circle(cx, cy, 4.0 * s, rgb, alpha);
        }
    }

    fn draw_dots_glyph(c: &mut PanelCanvas<'_>, r: UiRect, rgb: (u8, u8, u8), alpha: f32) {
        let s = c.scale;
        let cy = r.cy();
        let dot_r = 1.25 * s;
        for dx in [-4.0, 0.0, 4.0] {
            c.fill_circle(r.cx() + dx * s, cy, dot_r, rgb, alpha);
        }
    }

    fn draw_refresh_glyph(c: &mut PanelCanvas<'_>, r: UiRect, rgb: (u8, u8, u8), alpha: f32) {
        let s = c.scale;
        let cx = r.cx();
        let cy = r.cy();
        c.stroke_circle(cx, cy, 4.8 * s, rgb, alpha);
        c.fill_circle(cx + 3.4 * s, cy - 3.4 * s, 1.5 * s, rgb, alpha);
    }
}

impl GlassPanelController for TrayPanel<'_> {
    fn size_dip(&self) -> (f32, f32) {
        (
            Self::WIDTH_DIP,
            Self::HEADER_H_DIP + self.list_height_dip() + Self::FOOTER_H_DIP + 4.0,
        )
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        if let Some((lx, ly)) = pt
            && let Some(&(idx, row, _, _)) = self
                .row_rects
                .iter()
                .find(|(_, row, _, _)| row.contains(lx, ly))
        {
            self.focused = Some(idx);
            if !self.pill_visible {
                self.pill_y = row.y;
                self.pill_vel = 0.0;
            }
            self.pill_target_y = row.y;
            self.pill_visible = true;
            return;
        }
        self.pill_visible = false;
    }

    fn animate(&mut self, dt: f32) {
        let dt = dt.clamp(0.001, 0.05);
        // Smooth scroll spring
        let diff = self.scroll_target - self.scroll_y;
        if diff.abs() > 0.25 {
            self.scroll_y += diff * (1.0 - (-18.0 * dt).exp());
        } else {
            self.scroll_y = self.scroll_target;
        }
        // Hover pill Y + opacity springs (viscous Liquid Glass settling)
        let target_a = if self.pill_visible { 1.0 } else { 0.0 };
        spring_substep(
            &mut self.pill_y,
            &mut self.pill_vel,
            self.pill_target_y,
            280.0,
            29.0,
            dt,
        );
        spring_substep(
            &mut self.pill_alpha,
            &mut self.pill_alpha_vel,
            target_a,
            240.0,
            26.0,
            dt,
        );
        if (self.pill_y - self.pill_target_y).abs() < 0.2 && self.pill_vel.abs() < 1.5 {
            self.pill_y = self.pill_target_y;
            self.pill_vel = 0.0;
        }
        if (self.pill_alpha - target_a).abs() < 0.01 && self.pill_alpha_vel.abs() < 0.05 {
            self.pill_alpha = target_a;
            self.pill_alpha_vel = 0.0;
        }
    }

    fn is_animating(&self) -> bool {
        let target_a = if self.pill_visible { 1.0 } else { 0.0 };
        (self.scroll_target - self.scroll_y).abs() > 0.25
            || (self.pill_y - self.pill_target_y).abs() > 0.2
            || self.pill_vel.abs() > 1.5
            || (self.pill_alpha - target_a).abs() > 0.01
            || self.pill_alpha_vel.abs() > 0.05
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        let s = c.scale;
        let w = Self::WIDTH_DIP * s;
        let pad = 12.0 * s;
        let strings = ui_strings(self.lang);
        let text = c.text_rgb();
        let muted = c.muted_rgb();
        let accent = c.accent_rgb();
        let hover_rgb = c.hover_rgb();
        let hover_a = c.hover_alpha();

        // 1. Header: title + live item count pill + refresh icon button.
        let header_h = Self::HEADER_H_DIP * s;
        let title_rect = UiRect::new(pad + 2.0 * s, 10.0 * s, w - pad * 2.0 - 44.0 * s, 22.0 * s);
        let title_str = if self.items.is_empty() {
            strings.tray_title.to_string()
        } else {
            format!("{}  ({})", strings.tray_title, self.items.len())
        };
        c.draw_text(
            &title_str,
            title_rect,
            FontRole::Title,
            TextAlign::Left,
            text,
            0.98,
        );

        let refresh_sz = 26.0 * s;
        let refresh_rect = UiRect::new(w - pad - refresh_sz, 8.0 * s, refresh_sz, refresh_sz);
        self.refresh_rect = refresh_rect;
        let refresh_hov = hover_pt.is_some_and(|(hx, hy)| refresh_rect.contains(hx, hy));
        if refresh_hov {
            c.fill_rounded_rect(refresh_rect, 7.0 * s, hover_rgb, hover_a * 1.15);
        }
        Self::draw_refresh_glyph(
            c,
            refresh_rect,
            if refresh_hov { text } else { muted },
            0.90,
        );

        c.draw_divider(pad, w - pad, header_h);

        // 2. Scrollable tray items list (or calm empty state).
        let list_top = header_h + 4.0 * s;
        let list_h = self.list_height_dip() * s;
        let viewport = UiRect::new(pad - 4.0 * s, list_top, w - (pad - 4.0 * s) * 2.0, list_h);
        self.list_viewport = viewport;
        self.row_rects.clear();

        if self.items.is_empty() {
            c.draw_text(
                strings.tray_empty,
                UiRect::new(pad, list_top + 22.0 * s, w - pad * 2.0, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Center,
                text,
                0.90,
            );
            c.draw_text(
                strings.tray_empty_hint,
                UiRect::new(
                    pad + 4.0 * s,
                    list_top + 44.0 * s,
                    w - (pad + 4.0 * s) * 2.0,
                    18.0 * s,
                ),
                FontRole::Small,
                TextAlign::Center,
                muted,
                0.85,
            );
        } else {
            let row_h = Self::ROW_H_DIP * s;
            let row_x = pad - 2.0 * s;
            let row_w = w - row_x * 2.0;
            let scroll = self.scroll_y;
            let pill_a = self.pill_alpha.clamp(0.0, 1.0);
            let pill_y = self.pill_y;
            let focused = self.focused;
            let items = &self.items;
            let mut rects_out = Vec::with_capacity(items.len());

            c.clipped(viewport, |c| {
                // Smooth gliding Liquid Glass hover pill behind the active row.
                if pill_a > 0.01 {
                    let pill_r = UiRect::new(row_x, pill_y, row_w, row_h - 2.0 * s);
                    c.fill_rounded_rect(pill_r, 10.0 * s, hover_rgb, hover_a * pill_a);
                }

                for (idx, item) in items.iter().enumerate() {
                    let ry = list_top + 4.0 * s + idx as f32 * row_h - scroll;
                    if ry + row_h < viewport.y || ry > viewport.bottom() {
                        continue;
                    }
                    let row = UiRect::new(row_x, ry, row_w, row_h - 2.0 * s);
                    let btn_sz = 24.0 * s;
                    let menu_btn = UiRect::new(
                        row.right() - btn_sz - 6.0 * s,
                        row.cy() - btn_sz * 0.5,
                        btn_sz,
                        btn_sz,
                    );
                    let pin_btn = UiRect::new(
                        menu_btn.x - btn_sz - 4.0 * s,
                        row.cy() - btn_sz * 0.5,
                        btn_sz,
                        btn_sz,
                    );
                    rects_out.push((idx, row, pin_btn, menu_btn));

                    let is_focused = focused == Some(idx);
                    if is_focused && pill_a <= 0.05 {
                        c.fill_rounded_rect(row, 10.0 * s, hover_rgb, hover_a * 0.85);
                    }
                    if is_focused {
                        c.stroke_rounded_rect(row, 10.0 * s, 1.25 * s, accent, 0.55);
                    }

                    // App icon (24 DIP rounded) or crisp accent-tinted monogram fallback.
                    let icon_sz = 24.0 * s;
                    let icon_r =
                        UiRect::new(row.x + 8.0 * s, row.cy() - icon_sz * 0.5, icon_sz, icon_sz);
                    if let Some(bmp) = &item.icon {
                        c.draw_bitmap_rounded(bmp, icon_r, 6.0 * s);
                    } else {
                        c.fill_rounded_rect(
                            icon_r,
                            6.0 * s,
                            accent,
                            if c.dark { 0.30 } else { 0.18 },
                        );
                        let initial = item
                            .title
                            .chars()
                            .find(|ch| ch.is_alphanumeric())
                            .unwrap_or('•')
                            .to_uppercase()
                            .to_string();
                        c.draw_text(
                            &initial,
                            icon_r,
                            FontRole::Semibold,
                            TextAlign::Center,
                            text,
                            0.94,
                        );
                    }

                    // Title + live tooltip subtitle (skip duplicate subtitle if identical to title).
                    let tx = icon_r.right() + 9.0 * s;
                    let tw = (pin_btn.x - tx - 6.0 * s).max(24.0 * s);
                    let has_sub =
                        !item.tooltip.is_empty() && !item.tooltip.eq_ignore_ascii_case(&item.title);
                    if has_sub {
                        c.draw_text(
                            &item.title,
                            UiRect::new(tx, row.y + 4.0 * s, tw, 17.0 * s),
                            FontRole::Semibold,
                            TextAlign::Left,
                            text,
                            0.98,
                        );
                        c.draw_text(
                            &item.tooltip,
                            UiRect::new(tx, row.y + 21.0 * s, tw, 15.0 * s),
                            FontRole::Small,
                            TextAlign::Left,
                            muted,
                            0.86,
                        );
                    } else {
                        c.draw_text(
                            &item.title,
                            UiRect::new(tx, row.y + 10.0 * s, tw, 19.0 * s),
                            FontRole::Semibold,
                            TextAlign::Left,
                            text,
                            0.98,
                        );
                    }

                    // Pin to Menu Bar button (live toggle!)
                    let pin_hov = hover_pt.is_some_and(|(hx, hy)| pin_btn.contains(hx, hy));
                    if pin_hov {
                        c.fill_rounded_rect(pin_btn, 6.0 * s, hover_rgb, hover_a * 1.25);
                    }
                    let pin_rgb = if item.is_pinned {
                        accent
                    } else if pin_hov {
                        text
                    } else {
                        muted
                    };
                    Self::draw_pin_glyph(
                        c,
                        pin_btn,
                        item.is_pinned,
                        pin_rgb,
                        if item.is_pinned { 0.98 } else { 0.78 },
                    );

                    // Native context-menu (`...`) button
                    let menu_hov = hover_pt.is_some_and(|(hx, hy)| menu_btn.contains(hx, hy));
                    if menu_hov {
                        c.fill_rounded_rect(menu_btn, 6.0 * s, hover_rgb, hover_a * 1.25);
                    }
                    Self::draw_dots_glyph(c, menu_btn, if menu_hov { text } else { muted }, 0.84);
                }
            });
            self.row_rects = rects_out;
        }

        // 3. Footer divider + "Open Windows Tray…" escape-hatch button.
        let footer_y = list_top + list_h + 2.0 * s;
        c.draw_divider(pad, w - pad, footer_y);
        let footer_rect = UiRect::new(
            pad - 2.0 * s,
            footer_y + 6.0 * s,
            w - (pad - 2.0 * s) * 2.0,
            28.0 * s,
        );
        self.footer_rect = footer_rect;
        let footer_hov = hover_pt.is_some_and(|(hx, hy)| footer_rect.contains(hx, hy));
        if footer_hov {
            c.fill_rounded_rect(footer_rect, 8.0 * s, hover_rgb, hover_a);
        }
        c.draw_text(
            strings.tray_open_windows,
            UiRect::new(
                footer_rect.x + 8.0 * s,
                footer_rect.y + 4.0 * s,
                footer_rect.w - 16.0 * s,
                20.0 * s,
            ),
            FontRole::Regular,
            TextAlign::Left,
            if footer_hov { text } else { muted },
            0.94,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.refresh_rect.contains(lx, ly) {
            self.refresh_live();
            return PanelAction::Redraw;
        }
        if self.footer_rect.contains(lx, ly) {
            open_native_tray_overflow();
            return PanelAction::Close(PanelOutcome::Closed);
        }
        for &(idx, row, pin_btn, menu_btn) in &self.row_rects {
            if pin_btn.contains(lx, ly) {
                self.focused = Some(idx);
                self.toggle_pin_at(idx);
                return PanelAction::Redraw;
            }
            if menu_btn.contains(lx, ly) {
                self.focused = Some(idx);
                return self.invoke_row(idx, TrayAction::ContextMenu);
            }
            if row.contains(lx, ly) {
                self.focused = Some(idx);
                return self.invoke_row(idx, TrayAction::Primary);
            }
        }
        PanelAction::None
    }

    fn on_right_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        for &(idx, row, _, _) in &self.row_rects {
            if row.contains(lx, ly) {
                self.focused = Some(idx);
                return self.invoke_row(idx, TrayAction::ContextMenu);
            }
        }
        PanelAction::None
    }

    fn on_wheel(&mut self, delta_lines: f32) -> bool {
        let max_s = self.max_scroll_px(self.scale);
        if max_s <= 0.5 {
            return false;
        }
        let prev = self.scroll_target;
        self.scroll_target = (self.scroll_target
            - delta_lines * Self::ROW_H_DIP * self.scale * 0.55)
            .clamp(0.0, max_s);
        (self.scroll_target - prev).abs() > 0.25
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_F5.0 {
            self.refresh_live();
            return PanelAction::Redraw;
        }
        if self.items.is_empty() {
            return PanelAction::None;
        }
        let len = self.items.len();
        if vk == VK_DOWN.0 {
            self.focused = Some(self.focused.map_or(0, |i| (i + 1) % len));
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_UP.0 {
            self.focused = Some(self.focused.map_or(len - 1, |i| (i + len - 1) % len));
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_HOME.0 {
            self.focused = Some(0);
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_END.0 {
            self.focused = Some(len - 1);
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_PRIOR.0 {
            self.focused = Some(
                self.focused
                    .unwrap_or(0)
                    .saturating_sub(Self::MAX_VISIBLE_ROWS),
            );
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_NEXT.0 {
            self.focused = Some((self.focused.unwrap_or(0) + Self::MAX_VISIBLE_ROWS).min(len - 1));
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if (vk == VK_RETURN.0 || vk == VK_SPACE.0)
            && let Some(idx) = self.focused
        {
            return self.invoke_row(idx, TrayAction::Primary);
        }
        let shift_down = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
        if (vk == VK_APPS.0 || (vk == VK_F10.0 && shift_down))
            && let Some(idx) = self.focused
        {
            return self.invoke_row(idx, TrayAction::ContextMenu);
        }
        // 'P' toggles pinning the keyboard-focused tray icon onto the top menu bar.
        if vk == b'P' as u16
            && let Some(idx) = self.focused
        {
            self.toggle_pin_at(idx);
            return PanelAction::Redraw;
        }
        PanelAction::None
    }
}

/// Shows the interactive Liquid Glass System Tray popover below the top menu bar.
#[allow(clippy::too_many_arguments)]
pub fn show_tray_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    items: Vec<TrayIconEntry>,
    pinned_keys: Vec<String>,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    on_pins_changed: &dyn Fn(&[String], &[TrayIconEntry]),
) -> PanelOutcome {
    let mut panel = TrayPanel::new(items, pinned_keys, lang, dpi_scale, Some(on_pins_changed));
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
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::{AudioDevice, MediaPlaybackState};
    use std::path::PathBuf;

    /// One frame at 120 Hz.
    const FRAME: f32 = 1.0 / 120.0;

    /// Steps `fade` a frame at a time until it stops, returning the opacity of every frame.
    fn play(mut fade: PanelFade) -> (PanelFade, Vec<f32>) {
        let mut alphas = vec![fade.alpha()];
        for _ in 0..240 {
            fade = fade.advanced(FRAME);
            alphas.push(fade.alpha());
            if !fade.is_running() {
                return (fade, alphas);
            }
        }
        panic!("the fade never ended");
    }

    #[test]
    fn panel_fades_in_from_clear_to_opaque_and_then_stops_drawing() {
        let (end, alphas) = play(PanelFade::Opening(0.0));
        assert!(matches!(end, PanelFade::Shown));
        assert!(alphas[0] < 0.01, "starts clear: {}", alphas[0]);
        assert!((alphas.last().unwrap() - 1.0).abs() < 1e-6);
        assert!(
            alphas.windows(2).all(|pair| pair[1] >= pair[0]),
            "{alphas:?}"
        );
        // The menus' fade: about 220 ms at 120 Hz.
        let frames = alphas.len() - 1;
        assert!((26..=28).contains(&frames), "{frames} frames");
    }

    #[test]
    fn panel_fades_out_from_wherever_its_fade_in_got_to() {
        for opened_for in [0.0, 0.05, 0.11, 0.2, OPEN_FADE_DURATION] {
            let fade = PanelFade::Opening(0.0).advanced(opened_for);
            let closing = fade.closing_from();
            assert!(
                (closing.alpha() - fade.alpha()).abs() < 1e-4,
                "after {opened_for} s the fade out jumps from {} to {}",
                fade.alpha(),
                closing.alpha()
            );
            let (end, alphas) = play(closing);
            assert!(matches!(end, PanelFade::Closing(_)) && !end.is_running());
            assert!(alphas.last().unwrap().abs() < 1e-6, "ends clear");
            assert!(
                alphas.windows(2).all(|pair| pair[1] <= pair[0]),
                "{alphas:?}"
            );
        }
        // A panel fully shown fades out over the menus' 120 ms.
        let (_, alphas) = play(PanelFade::Shown.closing_from());
        assert!((alphas[0] - 1.0).abs() < 1e-6);
        assert!(
            (14..=16).contains(&(alphas.len() - 1)),
            "{} frames",
            alphas.len() - 1
        );
    }

    fn sample_control_center() -> ControlCenterState {
        ControlCenterState {
            wifi_enabled: true,
            wifi_label: "Ethernet Conectado".into(),
            wifi_supported: true,
            ethernet_connected: false,
            bluetooth_available: true,
            bluetooth_enabled: false,
            dnd_enabled: false,
            brightness: Some(72),
            volume: 64,
            muted: false,
            audio_devices: vec![AudioDevice {
                id: "spk".into(),
                name: "Alto-falantes (G06-BT)".into(),
                is_default: true,
            }],
            media: MediaPlaybackState {
                active: true,
                playing: true,
                title: "10 Hours Soothing Rain on a Tin Roof".into(),
                artist: "Soothing Rain".into(),
                thumbnail: None,
            },
        }
    }

    fn control_center() -> ControlCenterPanel {
        ControlCenterPanel::new(
            sample_control_center(),
            DockThemeMode::Light,
            0,
            Language::default(),
        )
    }

    /// Steps the panel's animations a frame at a time until they settle; the frames it took.
    fn settle(panel: &mut dyn GlassPanelController) -> usize {
        for frame in 1..=600 {
            panel.animate(FRAME);
            if !panel.is_animating() {
                return frame;
            }
        }
        panic!("the panel never settled");
    }

    fn tiles_of(panel: &ControlCenterPanel) -> Vec<GlassTile> {
        let mut tiles = [GlassTile::default(); MAX_GLASS_TILES];
        let count = panel.glass_tiles(&mut tiles);
        tiles[..count].to_vec()
    }

    #[test]
    fn control_center_modules_are_separate_pieces_of_glass_inside_the_panel() {
        let mut panel = control_center();
        panel.scale = 1.5;
        let tiles = tiles_of(&panel);
        assert_eq!(tiles.len(), CcTile::ALL.len());
        let (w, h) = panel.size_dip();
        let bounds = |t: &GlassTile| {
            (
                t.center[0] - t.half_size[0],
                t.center[1] - t.half_size[1],
                t.center[0] + t.half_size[0],
                t.center[1] + t.half_size[1],
            )
        };
        for (i, a) in tiles.iter().enumerate() {
            let (l, t, r, b) = bounds(a);
            assert!(
                l >= -0.01 && t >= -0.01 && r <= w * 1.5 + 0.01 && b <= h * 1.5 + 0.01,
                "module {i} leaves the panel"
            );
            assert!(a.radius <= a.half_size[0].min(a.half_size[1]) + 0.01);
            assert_eq!(a.lift, 0.0, "module {i} is lifted at rest");
            for (j, other) in tiles.iter().enumerate().skip(i + 1) {
                let (l2, t2, r2, b2) = bounds(other);
                let gap = (l2 - r).max(l - r2).max(t2 - b).max(t - b2);
                assert!(gap >= 15.0 - 0.01, "modules {i} and {j} are {gap} px apart");
            }
        }
    }

    #[test]
    fn control_center_controls_sit_inside_their_modules() {
        let mut panel = control_center();
        panel.scale = 1.25;
        let within = |inner: UiRect, outer: UiRect| {
            inner.x >= outer.x
                && inner.y >= outer.y
                && inner.right() <= outer.right()
                && inner.bottom() <= outer.bottom()
        };
        let (media, _) = panel.tile_px(CcTile::Media);
        let (display, _) = panel.tile_px(CcTile::Display);
        let (sound, _) = panel.tile_px(CcTile::Sound);
        for button in [CcButton::Previous, CcButton::PlayPause, CcButton::Next] {
            assert!(within(panel.button_rect(button), media), "{button:?}");
        }
        for button in [CcButton::Output, CcButton::Mute] {
            assert!(within(panel.button_rect(button), sound), "{button:?}");
        }
        assert!(within(panel.bright_track(), display));
        let volume = panel.vol_track();
        assert!(within(volume, sound));
        // The volume track lies between the mute and output buttons, touching neither.
        assert!(panel.button_rect(CcButton::Mute).right() < volume.x);
        assert!(volume.right() < panel.button_rect(CcButton::Output).x);
    }

    /// Control Center opened from an icon at `icon_x` DIPs across the card, at `scale`: the card
    /// sits at (1000, 40) on screen, 4 DIPs under the bar.
    fn opened_from_icon(icon_x: f32, scale: f32) -> ControlCenterPanel {
        let mut panel = control_center();
        panel.scale = scale;
        let card = (1000, 40);
        panel.icon = Some((
            card.0 + (icon_x * scale).round() as i32,
            card.1 - (4.0 * scale).round() as i32,
        ));
        panel.on_open(true, card);
        panel
    }

    fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
        (a[0] - b[0]).hypot(a[1] - b[1])
    }

    #[test]
    fn control_center_pours_out_of_its_icon_as_one_droplet() {
        let scale = 1.5;
        let mut panel = opened_from_icon(150.0, scale);
        assert!(panel.is_animating());
        let drop = panel.drop_center();
        assert!(
            (drop[0] - 150.0 * scale).abs() < 1.0,
            "under the icon: {drop:?}"
        );
        assert!(drop[1] < 8.0 * scale, "at the bar's edge: {drop:?}");
        for (tile, glass) in CcTile::ALL.into_iter().zip(tiles_of(&panel)) {
            assert!(
                distance(glass.center, drop) < 0.01,
                "{tile:?} starts at the droplet"
            );
            let across = ControlCenterPanel::DROP * 0.5 * scale;
            assert!(
                (glass.half_size[0] - across).abs() < 0.01
                    && (glass.half_size[1] - across).abs() < 0.01
                    && (glass.radius - across).abs() < 0.01,
                "{tile:?} starts as a round droplet: {glass:?}"
            );
            assert_eq!(
                panel.module_shape(tile).ink,
                0.0,
                "{tile:?} shows its content"
            );
        }
        // It is one droplet: a sheet over all the modules, as round as it can be.
        let flow = panel.glass_flow();
        assert_eq!(flow.sheet, 1.0);
        assert!(flow.sheet_radius >= ControlCenterPanel::DROP * 0.5 * scale - 1e-3);
        for _ in 0..8 {
            panel.animate(FRAME);
        }
        assert_eq!(panel.glass_flow().sheet, 1.0, "still one sheet as it grows");
        // The sheet pours down: the nearest module sets off first and the sliders, farthest,
        // last, so they are a smaller part of their way along.
        let along = |panel: &ControlCenterPanel, tile: CcTile| {
            distance(panel.module_shape(tile).center, drop)
                / distance(panel.rest_shape(tile).center, drop)
        };
        assert!(panel.flow_delay(CcTile::Wifi) < panel.flow_delay(CcTile::Focus));
        assert!(panel.flow_delay(CcTile::Display) < panel.flow_delay(CcTile::Sound));
        assert_eq!(
            panel.flow_delay(CcTile::Sound),
            ControlCenterPanel::FLOW_STAGGER
        );
        assert!(along(&panel, CcTile::Wifi) > along(&panel, CcTile::Sound) + 0.05);
    }

    #[test]
    fn control_center_sheet_stretches_tall_before_it_widens() {
        let scale = 1.5;
        let mut panel = opened_from_icon(150.0, scale);
        let (dw, dh) = panel.size_dip();
        let rest_aspect = dh / dw;
        let drop = ControlCenterPanel::DROP * scale;
        let mut tallest = 0.0f32;
        for _ in 0..75 {
            panel.animate(FRAME);
            let tiles = tiles_of(&panel);
            let span = |axis: usize| {
                let lo = tiles.iter().map(|t| t.center[axis] - t.half_size[axis]);
                let hi = tiles.iter().map(|t| t.center[axis] + t.half_size[axis]);
                hi.fold(f32::MIN, f32::max) - lo.fold(f32::MAX, f32::min)
            };
            let (w, h) = (span(0), span(1));
            if w > drop * 2.0 {
                tallest = tallest.max(h / w / rest_aspect);
            }
            // Corners stay round until the glass has bloomed.
            for t in &tiles {
                assert!(t.radius <= t.half_size[0].min(t.half_size[1]) + 1e-3);
            }
        }
        assert!(
            tallest > 1.4,
            "the sheet never stood tall before widening: {tallest}"
        );
    }

    #[test]
    fn control_center_lands_exactly_in_place_and_then_stops_drawing() {
        let mut panel = opened_from_icon(150.0, 1.5);
        let frames = settle(&mut panel);
        // The last module rests about 0.61 s in: 74 frames at 120 Hz, nothing after.
        assert!((72..=76).contains(&frames), "{frames} frames");
        assert!(matches!(panel.flow, Flow::Rest));
        assert_eq!(
            panel.glass_flow(),
            TileFlow::default(),
            "the modules stay one sheet"
        );
        for (tile, glass) in CcTile::ALL.into_iter().zip(tiles_of(&panel)) {
            let rest = panel.rest_shape(tile);
            assert!(distance(glass.center, rest.center) < 1e-3, "{tile:?}");
            assert!(
                (glass.half_size[0] - rest.half_size[0]).abs() < 1e-3,
                "{tile:?}"
            );
            assert!(
                (glass.half_size[1] - rest.half_size[1]).abs() < 1e-3,
                "{tile:?}"
            );
            assert!((glass.radius - rest.radius).abs() < 1e-3, "{tile:?}");
            assert_eq!(panel.module_shape(tile).ink, 1.0, "{tile:?}");
        }
    }

    #[test]
    fn control_center_pours_out_without_a_jump_between_frames() {
        let scale = 2.0;
        let mut panel = opened_from_icon(260.0, scale);
        let mut last = tiles_of(&panel);
        let mut last_step = [0.0f32; 7];
        // No module accelerates harder than the stiffest spring does as it sets off across the
        // longest way (`omega^2 * distance`): anything more is a leap, not motion.
        let drop = panel.drop_center();
        let longest = CcTile::ALL
            .into_iter()
            .map(|t| {
                let rest = panel.rest_shape(t);
                distance(rest.center, drop).max(rest.half_size[0])
            })
            .fold(0.0f32, f32::max);
        let omega = ControlCenterPanel::FLOW_HEIGHT.1;
        let max_change = omega * omega * longest * FRAME * FRAME * 1.2;
        for frame in 0..96 {
            panel.animate(FRAME);
            let now = tiles_of(&panel);
            for (i, (a, b)) in last.iter().zip(&now).enumerate() {
                let step = distance(a.center, b.center)
                    .max((a.half_size[0] - b.half_size[0]).abs())
                    .max((a.half_size[1] - b.half_size[1]).abs());
                assert!(
                    (step - last_step[i]).abs() <= max_change,
                    "module {i} leaps {step} px after {} px at frame {frame}",
                    last_step[i]
                );
                // The settle eases out: no snap as each module comes to rest.
                if frame > 62 {
                    assert!(step < 2.0, "module {i} snaps {step} px at frame {frame}");
                }
                last_step[i] = step;
            }
            last = now;
        }
    }

    #[test]
    fn control_center_splits_with_bridges_only_as_its_gaps_open() {
        let scale = 1.5;
        let mut panel = opened_from_icon(150.0, scale);
        let mut widest = 0.0f32;
        while panel.is_animating() {
            panel.animate(FRAME);
            let Flow::Opening(t) = panel.flow else {
                break;
            };
            let split = ControlCenterPanel::opening_split(t);
            let flow = panel.glass_flow();
            // Melting the modules while the sheet is whole would swell it where they overlap.
            if split < 0.38 {
                assert_eq!(flow.blend, 0.0, "melted at split {split}");
            }
            // The sheet gives way to the modules as they part.
            if split >= 0.5 {
                assert_eq!(flow.sheet, 0.0, "still one sheet at split {split}");
            }
            widest = widest.max(flow.blend);
        }
        // The bridges span the 10-DIP gaps (a smooth union bridges under half its radius).
        assert!(widest > 2.0 * ControlCenterPanel::GAP * scale, "{widest}");
    }

    #[test]
    fn control_center_content_fades_in_softly_as_its_module_parts() {
        let scale = 1.5;
        let mut panel = opened_from_icon(260.0, scale);
        let mut last = [0.0f32; 7];
        // When each module's content is first faintly there, and when it is all there.
        let mut faint = [None; 7];
        let mut full = [None; 7];
        let mut frame = 0;
        while matches!(panel.flow, Flow::Opening(_)) {
            panel.animate(FRAME);
            frame += 1;
            let sheet = panel.glass_flow().sheet;
            for tile in CcTile::ALL {
                let i = tile as usize;
                let shape = panel.module_shape(tile);
                // No hard cut: a smooth fade over several frames.
                assert!(
                    shape.ink - last[i] <= 0.08,
                    "{tile:?} pops in from {} to {} at frame {frame}",
                    last[i],
                    shape.ink
                );
                assert!(shape.ink >= last[i], "{tile:?} flickers at frame {frame}");
                // Hidden while the glass is still one sheet, rising into place as it shows.
                if sheet > 0.75 {
                    assert_eq!(shape.ink, 0.0, "{tile:?} shows on the sheet");
                }
                if shape.ink < 0.99 {
                    assert!(shape.rise > 0.0, "{tile:?} still at frame {frame}");
                }
                assert!(shape.rise <= ControlCenterPanel::INK_RISE * scale);
                if shape.ink > 0.05 {
                    faint[i].get_or_insert(frame);
                }
                if shape.ink >= 1.0 {
                    full[i].get_or_insert(frame);
                }
                last[i] = shape.ink;
            }
        }
        let nearest = CcTile::ALL
            .into_iter()
            .min_by(|a, b| panel.flow_delay(*a).total_cmp(&panel.flow_delay(*b)))
            .unwrap();
        let farthest = CcTile::ALL
            .into_iter()
            .max_by(|a, b| panel.flow_delay(*a).total_cmp(&panel.flow_delay(*b)))
            .unwrap();
        for tile in CcTile::ALL {
            let i = tile as usize;
            let (Some(from), Some(to)) = (faint[i], full[i]) else {
                panic!("{tile:?} never fully showed before the glass came to rest");
            };
            // About 0.2 s from faint to whole: 24 frames at 120 Hz.
            assert!(
                to - from >= 18,
                "{tile:?} fades in over {} frames",
                to - from
            );
        }
        assert!(
            faint[nearest as usize] < faint[farthest as usize],
            "{nearest:?} shows before {farthest:?}"
        );
    }

    #[test]
    fn a_flow_curve_overshoots_a_little_and_lands_exactly() {
        for params in [
            ControlCenterPanel::FLOW_HEIGHT,
            ControlCenterPanel::FLOW_WIDTH,
        ] {
            let samples: Vec<f32> = (0..=650)
                .map(|ms| flow_curve(ms as f32 / 1000.0, params))
                .collect();
            assert_eq!(samples[0], 0.0);
            let peak = samples.iter().copied().fold(0.0f32, f32::max);
            assert!((1.01..1.04).contains(&peak), "{params:?} peaks at {peak}");
            assert_eq!(flow_curve(ControlCenterPanel::FLOW_SETTLE, params), 1.0);
            let worst = samples
                .windows(2)
                .map(|pair| (pair[1] - pair[0]).abs())
                .fold(0.0f32, f32::max);
            assert!(worst < 0.02, "{params:?} jumps {worst} in 1 ms");
        }
    }

    #[test]
    fn control_center_gathers_back_into_its_icon_as_it_closes() {
        let scale = 1.5;
        let mut panel = opened_from_icon(150.0, scale);
        settle(&mut panel);
        let before = tiles_of(&panel);
        let duration = panel.on_close().expect("Control Center closes by itself");
        assert!((0.15..=0.22).contains(&duration), "{duration} s");
        assert_eq!(tiles_of(&panel), before, "it starts where it was");
        assert!(panel.is_animating());
        let mut frames = 0;
        while panel.is_animating() {
            panel.animate(FRAME);
            frames += 1;
            assert!(frames < 120, "the gathering never ended");
        }
        let drop = panel.drop_center();
        let end = ControlCenterPanel::DROP_END * 0.5 * scale;
        for (tile, glass) in CcTile::ALL.into_iter().zip(tiles_of(&panel)) {
            assert!(
                distance(glass.center, drop) < 0.01,
                "{tile:?} ends in the droplet"
            );
            assert!(glass.half_size[0] <= end + 0.01 && glass.half_size[1] <= end + 0.01);
            assert_eq!(
                panel.module_shape(tile).ink,
                0.0,
                "{tile:?} still shows content"
            );
        }
        assert_eq!(
            panel.glass_flow().sheet,
            1.0,
            "they melt back into one droplet"
        );
    }

    #[test]
    fn control_center_closing_mid_opening_gathers_from_where_it_got_to() {
        let mut panel = opened_from_icon(150.0, 1.5);
        for _ in 0..12 {
            panel.animate(FRAME);
        }
        let midway = tiles_of(&panel);
        panel.on_close();
        assert_eq!(tiles_of(&panel), midway);
        let ink: Vec<f32> = CcTile::ALL
            .into_iter()
            .map(|t| panel.module_shape(t).ink)
            .collect();
        panel.animate(FRAME);
        for (tile, before) in CcTile::ALL.into_iter().zip(ink) {
            assert!(panel.module_shape(tile).ink <= before, "{tile:?}");
        }
    }

    #[test]
    fn a_panel_gathering_stays_opaque_then_fades_out_with_its_motion() {
        let (end, alphas) = play(PanelFade::Gathering {
            elapsed: 0.0,
            duration: ControlCenterPanel::GATHER,
            fades: true,
        });
        assert!(!end.is_running());
        assert_eq!(alphas[0], 1.0);
        assert_eq!(*alphas.last().unwrap(), 0.0);
        let half = alphas.len() / 2;
        assert!(alphas[..half].iter().all(|&a| a == 1.0), "{alphas:?}");
        assert!(
            alphas.windows(2).all(|pair| pair[1] <= pair[0]),
            "{alphas:?}"
        );
    }

    #[test]
    fn control_center_opens_in_place_when_scrubbed_to() {
        let mut panel = control_center();
        panel.on_open(false, (1000, 40));
        assert!(!panel.is_animating());
        assert_eq!(panel.glass_flow(), TileFlow::default());
    }

    #[test]
    fn control_center_hover_lifts_one_module_and_settles_back() {
        let mut panel = control_center();
        let (bt, _) = panel.tile_px(CcTile::Bluetooth);
        panel.on_hover(Some((bt.cx(), bt.cy())));
        assert!(panel.is_animating());
        settle(&mut panel);
        let lifted = tiles_of(&panel);
        assert!(lifted[CcTile::Bluetooth as usize].lift > 0.5);
        assert!(
            lifted
                .iter()
                .enumerate()
                .all(|(i, t)| i == CcTile::Bluetooth as usize || t.lift == 0.0)
        );
        panel.on_hover(None);
        settle(&mut panel);
        assert!(tiles_of(&panel).iter().all(|t| t.lift == 0.0));
    }

    #[test]
    fn control_center_toggle_pops_and_lands_exactly_on() {
        let mut panel = control_center();
        panel.tiles[CcTile::Bluetooth as usize].set_on(true);
        let mut peak = 0.0f32;
        for _ in 0..600 {
            panel.animate(FRAME);
            peak = peak.max(panel.tiles[CcTile::Bluetooth as usize].pop.value);
            if !panel.is_animating() {
                break;
            }
        }
        assert!(!panel.is_animating());
        let m = panel.tiles[CcTile::Bluetooth as usize];
        assert!(peak > 0.1, "no pop: {peak}");
        assert_eq!((m.on.value, m.pop.value), (1.0, 0.0));
    }

    #[test]
    fn control_center_appearance_switches_in_place_and_morphs_its_glyph() {
        // It only flips light and dark: a dynamic look stays dynamic (Settings decides that).
        for (start, other) in [
            (DockThemeMode::Light, DockThemeMode::Dark),
            (DockThemeMode::DynamicLight, DockThemeMode::DynamicDark),
        ] {
            let mut panel = control_center();
            panel.scale = 1.5;
            panel.set_theme_mode(start);
            panel.night = Spring::at(panel.night.target);
            let (r, _) = panel.tile_px(CcTile::Appearance);
            let mut seen = Vec::new();
            for _ in 0..3 {
                let action = panel.on_click(r.cx(), r.cy());
                panel.on_drag_end();
                let PanelAction::SetTheme(mode) = action else {
                    panic!("the Appearance switch closed the panel");
                };
                assert_eq!(panel.theme_mode, mode);
                assert!(panel.is_animating(), "{mode:?} does not morph");
                let mut frames = 0;
                while panel.is_animating() {
                    panel.animate(FRAME);
                    frames += 1;
                    assert!(frames < 120, "{mode:?} never settled");
                }
                // It lands exactly on the new look, then asks for no more frames.
                let dark = if mode.is_dark() { 1.0 } else { 0.0 };
                assert_eq!(panel.night.value, dark, "{mode:?}");
                let disc = panel.tiles[CcTile::Appearance as usize].on.value;
                assert_eq!(disc, dark, "{mode:?}");
                seen.push(mode);
            }
            assert_eq!(seen, [other, start, other]);
        }
    }

    #[test]
    fn control_center_without_a_watcher_reads_no_player() {
        // Tests build the panel bare: no media thread, no timer, the snapshot kept as is.
        let mut panel = control_center();
        let before = panel.state.media.clone();
        assert_eq!(panel.wants_timer_ms(), None);
        assert!(!panel.on_wake());
        assert_eq!(panel.state.media, before);
    }

    #[test]
    fn the_clock_ticks_once_a_second_just_past_its_turn() {
        assert_eq!(ms_to_next_second(0), 1000 + SECOND_SLACK_MS);
        assert_eq!(ms_to_next_second(990), 10 + SECOND_SLACK_MS);
        // A reading a touch early (the timer fired just before the turn) waits only a moment.
        assert_eq!(ms_to_next_second(999), 1 + SECOND_SLACK_MS);
        assert_eq!(ms_to_next_second(1500), 1 + SECOND_SLACK_MS);
    }

    /// `panel` drawn at 1x with the pointer at `pointer`: its pixels, and the boxes it asked
    /// about the pointer being over.
    fn drawn_with_pointer(
        panel: &mut dyn GlassPanelController,
        pointer: Option<(f32, f32)>,
    ) -> (Vec<u32>, Vec<UiRect>) {
        let (dw, dh) = panel.size_dip();
        let (w, h) = (dw.round() as usize, dh.round() as usize);
        let mut buf = vec![0u32; w * h];
        let mut fonts = PanelFonts::new(1.0);
        let mut canvas = PanelCanvas {
            buf: &mut buf,
            w,
            h,
            ox: 0.0,
            oy: 0.0,
            scale: 1.0,
            dark: true,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 1.0,
            clip: None,
            hot: Vec::new(),
        };
        panel.draw(&mut canvas, pointer);
        let hot = canvas.hot;
        (buf, hot)
    }

    #[test]
    fn a_pointer_moving_over_the_same_things_changes_nothing_a_panel_drew() {
        let centre = |r: &UiRect| (r.cx(), r.cy());
        let mut panels: Vec<Box<dyn GlassPanelController>> = vec![
            Box::new(BatteryPanel::new(
                BatteryStatus::default(),
                Language::default(),
            )),
            Box::new(NetworkPanel::new(
                NetworkStatus::default(),
                Language::default(),
            )),
        ];
        for panel in &mut panels {
            let panel = panel.as_mut();
            let (away, zones) = drawn_with_pointer(panel, None);
            assert!(!zones.is_empty(), "the panel shows the pointer somewhere");
            // Clear of every box, wherever: the same drawing, and known to be without drawing.
            let (dw, dh) = panel.size_dip();
            let clear: Vec<(f32, f32)> = [(0.5, 0.5), (dw - 0.5, 0.5), (0.5, dh - 0.5)]
                .into_iter()
                .filter(|&(x, y)| zones.iter().all(|r| !r.contains(x, y)))
                .collect();
            assert!(!clear.is_empty());
            for &at in &clear {
                assert!(hover_draws_alike(&zones, None, Some(at)));
                assert!(drawn_with_pointer(panel, Some(at)).0 == away);
            }
            // Onto a box and about inside it: one new drawing, then the same one again.
            let zone = zones[zones.len() - 1];
            let (cx, cy) = centre(&zone);
            assert!(!hover_draws_alike(&zones, None, Some((cx, cy))));
            let (over, over_zones) = drawn_with_pointer(panel, Some((cx, cy)));
            assert!(over != away, "the pointer shows over the box");
            let nearby = (cx + 1.0, cy + 1.0);
            assert!(hover_draws_alike(&over_zones, Some((cx, cy)), Some(nearby)));
            assert!(drawn_with_pointer(panel, Some(nearby)).0 == over);
        }
    }

    #[test]
    fn scrubbing_finds_the_bar_item_under_the_pointer_but_not_the_open_one() {
        use shell_core::menu_bar::TopBarSystemItem;
        let battery = TopBarItemId::Right(TopBarSystemItem::Battery);
        let network = TopBarItemId::Right(TopBarSystemItem::Network);
        let targets = [
            BarScrubTarget {
                item_id: battery,
                screen_rect: ScreenRect::new(100, 0, 40, 24),
            },
            BarScrubTarget {
                item_id: network,
                screen_rect: ScreenRect::new(140, 0, 40, 24),
            },
        ];
        assert_eq!(
            scrub_target_at(&targets, Some(battery), (150, 10)),
            Some(network)
        );
        assert_eq!(scrub_target_at(&targets, Some(battery), (110, 10)), None);
        assert_eq!(scrub_target_at(&targets, Some(battery), (150, 40)), None);
    }

    #[test]
    fn scrub_capable_panels_request_no_idle_timer() {
        let battery = BatteryPanel::new(BatteryStatus::default(), Language::default());
        assert!(battery.supports_scrub());
        assert_eq!(battery.wants_timer_ms(), None);

        let network = NetworkPanel::new(NetworkStatus::default(), Language::default());
        assert!(network.supports_scrub());
        assert_eq!(network.wants_timer_ms(), None);
    }

    #[test]
    fn a_critically_damped_spring_never_overshoots() {
        let mut spring = Spring::at(0.0);
        spring.target = 1.0;
        for _ in 0..240 {
            spring.step(FRAME, 420.0, 1.0);
            assert!(spring.value <= 1.0 + 1e-4, "{}", spring.value);
        }
        assert!(!spring.is_moving());
        assert_eq!(spring.value, 1.0);
    }

    #[test]
    fn control_center_shows_the_wired_network_on_a_pc_without_wifi() {
        let mut state = sample_control_center();
        state.wifi_supported = false;
        state.wifi_enabled = false;
        state.ethernet_connected = true;
        let panel = ControlCenterPanel::new(state, DockThemeMode::Light, 0, Language::default());
        assert_eq!(panel.tiles[CcTile::Wifi as usize].on.value, 1.0);
    }

    #[test]
    fn network_panel_on_a_wired_pc_has_no_wifi_switch() {
        let status = NetworkStatus {
            kind: NetworkKind::Ethernet,
            ..NetworkStatus::default()
        };
        assert!(!status.wifi_supported);
        let panel = NetworkPanel::new(status, Language::default());
        assert_eq!(panel.size_dip(), (300.0, 116.0));
    }

    #[test]
    fn control_center_slider_spans_its_track() {
        let track = UiRect::new(10.0, 0.0, 200.0, 24.0);
        let value = |x: f32| ControlCenterPanel::slider_value(track, x, 1.0);
        assert_eq!(value(0.0), 0);
        assert_eq!(value(18.0), 0);
        assert_eq!(value(110.0), 50);
        assert_eq!(value(202.0), 100);
        assert_eq!(value(400.0), 100);
    }

    /// A desktop-like backdrop `w` x `h`: a sunset wallpaper above, a dark and a white window
    /// with lines of text below.
    fn desktop_backdrop(w: u32, h: u32) -> Vec<u32> {
        (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                    let line = y % 18 >= 6 && y % 18 < 12 && (x * 7 + y * 3) % 97 < 70;
                    let (r, g, b) = if v < 0.45 {
                        // A wallpaper: a sunset sweep with a bright blob.
                        let blob = (-((u - 0.7).powi(2) + (v - 0.2).powi(2)) * 18.0).exp();
                        (
                            (70.0 + 170.0 * u + 40.0 * blob) as u32,
                            (60.0 + 60.0 * v + 120.0 * blob) as u32,
                            (190.0 - 120.0 * u + 30.0 * blob) as u32,
                        )
                    } else if u < 0.5 {
                        if line { (206, 210, 218) } else { (30, 31, 34) }
                    } else if line {
                        (32, 32, 32)
                    } else {
                        (255, 255, 255)
                    };
                    0xFF00_0000 | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
                })
            })
            .collect()
    }

    /// The clock reading `year`-`month`-`day` `hour`:`minute`:`second`, a Tuesday.
    fn clock_at(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> LocalClockNow {
        LocalClockNow {
            year,
            month,
            day,
            weekday_sun0: 2,
            hour,
            minute,
            second,
            millisecond: 0,
        }
    }

    /// The calendar at 09:41:07 on Tuesday 8 December 2026, at `scale`, opened from a clock
    /// `clock_x` DIPs across its card: the card sits at (1000, 40) on screen, 4 DIPs under the
    /// bar.
    fn calendar_from_clock(clock_x: f32, scale: f32, animated: bool) -> ClockCalendarPanel {
        let now = clock_at(2026, 12, 8, 9, 41, 7);
        let mut panel = ClockCalendarPanel::at(Language::default(), true, now);
        panel.scale = scale;
        let card = (1000, 40);
        panel.pour = CardPour::new(Some((
            card.0 + (clock_x * scale).round() as i32,
            card.1 - (4.0 * scale).round() as i32,
        )));
        panel.on_open(animated, card);
        panel
    }

    fn tile_bounds(t: &GlassTile) -> [f32; 4] {
        [
            t.center[0] - t.half_size[0],
            t.center[1] - t.half_size[1],
            t.center[0] + t.half_size[0],
            t.center[1] + t.half_size[1],
        ]
    }

    /// How opaque each of the calendar's rows is now, top to bottom.
    fn calendar_ink(panel: &ClockCalendarPanel) -> Vec<f32> {
        (0..ClockCalendarPanel::BANDS)
            .map(|band| {
                let order = band as f32 / (ClockCalendarPanel::BANDS - 1) as f32;
                panel.pour.content(order, panel.scale).0
            })
            .collect()
    }

    #[test]
    fn calendar_pours_out_of_the_clock_and_lands_on_its_card() {
        let scale = 1.5;
        let mut panel = calendar_from_clock(250.0, scale, true);
        let rest = panel.rest();
        let (w, h) = (rest.half_size[0] * 2.0, rest.half_size[1] * 2.0);
        assert!(panel.is_animating());
        let first = panel.glass_body().expect("the glass pours out");
        let drop = ControlCenterPanel::DROP * 0.5 * scale;
        assert!(
            (first.center[0] - 250.0 * scale).abs() < 1.0,
            "under the clock: {first:?}"
        );
        assert!(
            first.center[1] < 8.0 * scale,
            "at the bar's edge: {first:?}"
        );
        assert!(
            (first.half_size[0] - drop).abs() < 0.01 && (first.half_size[1] - drop).abs() < 0.01,
            "a droplet: {first:?}"
        );
        // Nothing shows before the glass has room for it.
        assert!(calendar_ink(&panel).iter().all(|&ink| ink == 0.0));
        // The window leaves room around the card for its shadow, which the overshoot stays in.
        let room = 28.0 * scale;
        let mut last = first;
        let mut frames = 0;
        let mut tall_first = false;
        let mut top_first = false;
        while let Some(body) = panel.glass_body() {
            let [l, t, r, b] = tile_bounds(&body);
            assert!(
                l >= -room && t >= -room && r <= w + room && b <= h + room,
                "leaves the window: {body:?}"
            );
            assert!(body.radius <= body.half_size[0].min(body.half_size[1]) + 0.01);
            let moved = tile_bounds(&body)
                .iter()
                .zip(tile_bounds(&last))
                .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(moved < 40.0 * scale, "jumps {moved} px in one frame");
            tall_first |=
                body.half_size[1] / rest.half_size[1] > body.half_size[0] / rest.half_size[0] + 0.2;
            let ink = calendar_ink(&panel);
            top_first |= ink[0] > 0.5 && ink[ClockCalendarPanel::BANDS - 1] == 0.0;
            last = body;
            panel.animate(FRAME);
            frames += 1;
            assert!(frames < 600, "never lands");
        }
        assert!(tall_first, "grows tall before it grows wide");
        assert!(top_first, "its rows appear from the top");
        // It lands where the window draws the card: nothing jumps as it takes over.
        let landed = tile_bounds(&last);
        for (a, b) in landed.iter().zip([0.0, 0.0, w, h]) {
            assert!((a - b).abs() < 1.0, "lands at {landed:?}, rests at {w}x{h}");
        }
        assert!((last.radius - rest.radius).abs() < 1.0, "{last:?}");
        assert!(calendar_ink(&panel).iter().all(|&ink| ink == 1.0));
        assert_eq!(panel.pour.content(1.0, scale), (1.0, 0.0));
        // Today's mark popped as its row came in; then everything rests.
        assert!(panel.today_shown);
        settle(&mut panel);
        assert!(panel.glass_body().is_none());
        assert!(!panel.is_animating());
    }

    #[test]
    fn calendar_opened_by_scrubbing_shows_at_once() {
        let panel = calendar_from_clock(250.0, 1.5, false);
        assert!(!panel.is_animating());
        assert!(panel.glass_body().is_none());
        assert!(calendar_ink(&panel).iter().all(|&ink| ink == 1.0));
    }

    #[test]
    fn calendar_gathers_back_into_the_clock_without_a_jump() {
        let scale = 1.5;
        // Closed at rest, and halfway out.
        for opened_frames in [None, Some(30)] {
            let mut panel = calendar_from_clock(250.0, scale, true);
            match opened_frames {
                None => {
                    settle(&mut panel);
                }
                Some(frames) => (0..frames).for_each(|_| panel.animate(FRAME)),
            }
            let before = panel.pour.shape(panel.rest(), scale);
            let duration = panel.on_close().expect("the calendar gathers back");
            assert_eq!(duration, ControlCenterPanel::GATHER);
            let body = panel.glass_body().expect("its glass gathers");
            assert!(
                distance(body.center, before.center) < 0.01
                    && distance(body.half_size, before.half_size) < 0.01,
                "jumps as it closes ({opened_frames:?}): {body:?} from {before:?}"
            );
            let mut ink = calendar_ink(&panel);
            let mut elapsed = 0.0;
            while elapsed < duration {
                panel.animate(FRAME);
                elapsed += FRAME;
                let now = calendar_ink(&panel);
                for (band, (a, b)) in now.iter().zip(&ink).enumerate() {
                    assert!(a <= b, "row {band} comes back as it closes");
                }
                ink = now;
            }
            // A droplet under the clock, which the top bar takes in, its content gone.
            let end = panel.glass_body().expect("still glass as it ends");
            let drop_end = ControlCenterPanel::DROP_END * 0.5 * scale;
            assert!(
                (end.half_size[0] - drop_end).abs() < 0.01
                    && (end.half_size[1] - drop_end).abs() < 0.01,
                "{end:?}"
            );
            assert!((end.center[0] - 250.0 * scale).abs() < 1.0, "{end:?}");
            assert!(end.center[1] < 10.0 * scale, "{end:?}");
            assert!(ink.iter().all(|&ink| ink == 0.0), "{ink:?}");
            assert!(!panel.is_animating());
        }
    }

    #[test]
    fn calendar_months_slide_and_settle_on_one_page() {
        let mut panel = calendar_from_clock(250.0, 1.5, false);
        let pages = |p: &ClockCalendarPanel| {
            p.pages
                .iter()
                .map(|page| (page.year, page.month))
                .collect::<Vec<_>>()
        };
        assert_eq!(pages(&panel), [(2026, 12)]);
        // On, over the year's end: December leaves to the left as January comes from the right.
        assert!(matches!(panel.on_key(VK_NEXT.0), PanelAction::Redraw));
        assert_eq!((panel.view_year, panel.view_month), (2027, 1));
        assert_eq!(pages(&panel), [(2026, 12), (2027, 1)]);
        assert_eq!(
            (panel.pages[0].slide.target, panel.pages[1].slide.value),
            (-1.0, 1.0)
        );
        let frames = settle(&mut panel);
        assert!(frames < 120, "turns in {frames} frames");
        assert_eq!(pages(&panel), [(2027, 1)]);
        assert_eq!(panel.pages[0].slide.value, 0.0);
        // Back, then on again before it lands: January comes back from where it is.
        assert!(matches!(panel.on_key(VK_PRIOR.0), PanelAction::Redraw));
        assert_eq!(pages(&panel), [(2027, 1), (2026, 12)]);
        assert_eq!(panel.pages[1].slide.value, -1.0);
        (0..8).for_each(|_| panel.animate(FRAME));
        let january = panel.pages[0].slide;
        assert!(
            january.value > 0.05 && january.value < 0.95,
            "January leaving to the right: {january:?}"
        );
        panel.on_key(VK_NEXT.0);
        let back = *panel.pages.last().unwrap();
        assert_eq!((back.year, back.month), (2027, 1));
        assert_eq!((back.slide.value, back.slide.target), (january.value, 0.0));
        settle(&mut panel);
        assert_eq!(pages(&panel), [(2027, 1)]);
        // Turning fast, no more than three months slide at once; it lands on the last.
        for _ in 0..6 {
            panel.on_key(VK_NEXT.0);
            panel.animate(FRAME);
            assert!(panel.pages.len() <= 3);
        }
        assert_eq!((panel.view_year, panel.view_month), (2027, 7));
        settle(&mut panel);
        assert_eq!(pages(&panel), [(2027, 7)]);
        // Home comes back to this month, from the left, and pops today's mark.
        assert!(matches!(panel.on_key(VK_HOME.0), PanelAction::Redraw));
        assert_eq!(panel.pages.last().unwrap().slide.value, -1.0);
        assert!(panel.today_pop.is_moving());
        settle(&mut panel);
        assert_eq!(pages(&panel), [(2026, 12)]);
        // Already there, it only pops.
        panel.on_key(VK_HOME.0);
        assert_eq!(pages(&panel), [(2026, 12)]);
        assert!(panel.today_pop.is_moving());
        settle(&mut panel);
        // Escape closes; the arrows do nothing, the calendar opening only on a click.
        assert!(!panel.supports_scrub());
        assert!(matches!(
            panel.on_key(VK_ESCAPE.0),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert!(matches!(panel.on_key(VK_LEFT.0), PanelAction::None));
        assert!(matches!(panel.on_key(VK_RIGHT.0), PanelAction::None));
    }

    #[test]
    fn calendar_clock_rolls_its_changed_digits_and_settles() {
        let mut panel = calendar_from_clock(250.0, 1.5, false);
        // The same second read again changes nothing, and draws nothing.
        let mut same = clock_at(2026, 12, 8, 9, 41, 7);
        same.millisecond = 400;
        assert!(!panel.tick(same));
        assert!(!panel.is_animating());
        assert!(panel.tick(clock_at(2026, 12, 8, 9, 41, 8)));
        assert_eq!(
            (panel.time_from.as_str(), panel.time_text.as_str()),
            ("09:41:07", "09:41:08")
        );
        assert_eq!(panel.roll, 0.0);
        // It draws only while the digit rolls: under a third of each second at 120 Hz.
        let frames = settle(&mut panel);
        assert!(frames <= 30, "rolls in {frames} frames");
        assert_eq!(panel.roll, ClockCalendarPanel::ROLL_TIME);
        // Midnight: today's mark moves on with a pop.
        assert!(panel.tick(clock_at(2026, 12, 9, 0, 0, 0)));
        assert!(panel.today_pop.is_moving());
        settle(&mut panel);
        // A 12-hour clock changing length rolls as a whole.
        let ten = clock_at(2026, 12, 8, 9, 59, 59);
        let mut twelve = ClockCalendarPanel::at(Language::default(), false, ten);
        assert!(twelve.tick(clock_at(2026, 12, 8, 10, 0, 0)));
        assert_eq!(
            (twelve.time_from.as_str(), twelve.time_text.as_str()),
            ("9:59:59 AM", "10:00:00 AM")
        );
    }

    #[test]
    fn calendar_buttons_sit_apart_light_up_and_settle() {
        for scale in [1.0, 1.5, 2.0] {
            let panel = calendar_from_clock(250.0, scale, false);
            let (w, h) = (
                ClockCalendarPanel::WIDTH * scale,
                ClockCalendarPanel::HEIGHT * scale,
            );
            for (i, a) in CalButton::ALL.into_iter().enumerate() {
                let r = panel.button_rect(a);
                assert!(
                    r.x >= 0.0 && r.y >= 0.0 && r.right() <= w && r.bottom() <= h,
                    "{a:?} leaves the card at {scale}x"
                );
                assert_eq!(panel.button_at(r.cx(), r.cy()), Some(a));
                for b in CalButton::ALL.into_iter().skip(i + 1) {
                    let o = panel.button_rect(b);
                    assert!(
                        r.right() <= o.x
                            || o.right() <= r.x
                            || r.bottom() <= o.y
                            || o.bottom() <= r.y,
                        "{a:?} overlaps {b:?} at {scale}x"
                    );
                }
            }
            // The six weeks end above the footer.
            let grid_bottom =
                (ClockCalendarPanel::GRID_Y + 6.0 * ClockCalendarPanel::ROW_H) * scale;
            assert!(grid_bottom <= panel.button_rect(CalButton::Notifications).y);
        }
        let mut panel = calendar_from_clock(250.0, 1.5, false);
        let today = panel.button_rect(CalButton::Today);
        panel.on_hover(Some((today.cx(), today.cy())));
        assert_eq!(panel.buttons[CalButton::Today as usize].hover.target, 1.0);
        assert!(panel.is_animating());
        assert!(matches!(
            panel.on_click(today.cx(), today.cy()),
            PanelAction::Redraw
        ));
        assert_eq!(panel.buttons[CalButton::Today as usize].press.target, 1.0);
        assert!(panel.today_pop.is_moving());
        // The arrows kick the way they turn.
        let next = panel.button_rect(CalButton::Next);
        panel.on_click(next.cx(), next.cy());
        assert!(panel.buttons[CalButton::Next as usize].pop.velocity > 0.0);
        panel.on_drag_end();
        panel.on_hover(None);
        settle(&mut panel);
        assert!(
            panel
                .buttons
                .iter()
                .all(|m| m.hover.value == 0.0 && m.press.value == 0.0 && m.pop.value == 0.0)
        );
        // Between the buttons, a click does nothing.
        assert!(matches!(panel.on_click(1.0, 1.0), PanelAction::None));
    }

    #[test]
    fn calendar_draws_in_every_state() {
        // Opening, a month sliding, the seconds rolling and closing, at 1x and 1.5x, in light
        // and dark: drawn offscreen, never a window.
        for scale in [1.0, 1.5] {
            for dark in [false, true] {
                let mut panel = calendar_from_clock(250.0, scale, true);
                for _ in 0..30 {
                    panel.animate(FRAME);
                }
                render(&mut panel, dark, scale);
                settle(&mut panel);
                panel.on_key(VK_NEXT.0);
                panel.tick(clock_at(2026, 12, 8, 9, 41, 8));
                for _ in 0..6 {
                    panel.animate(FRAME);
                }
                render(&mut panel, dark, scale);
                settle(&mut panel);
                panel.on_close();
                for _ in 0..12 {
                    panel.animate(FRAME);
                }
                render(&mut panel, dark, scale);
            }
        }
    }

    /// `panel` as it is now at `scale`, drawn through the real glass shader over `backdrop`
    /// as its window draws it: its card `margin` pixels in from the top-left, or the shape its
    /// glass pours out or gathers back as, at `alpha` opacity; as RGB.
    #[allow(clippy::too_many_arguments)]
    fn render_panel_glass(
        gpu: &crate::glass_menu::gpu::tests::HeadlessMenuGpu,
        panel: &mut dyn GlassPanelController,
        scale: f32,
        theme: &DockTheme,
        (w, h): (u32, u32),
        margin: f32,
        backdrop: &[u32],
        standard: f32,
        alpha: f32,
    ) -> Vec<u8> {
        let (dw, dh) = panel.size_dip();
        let (cw, ch) = ((dw * scale).round(), (dh * scale).round());
        let shaped = panel.glass_body();
        let body = match shaped {
            Some(body) => GlassTile {
                center: [body.center[0] + margin, body.center[1] + margin],
                ..body
            },
            None => GlassTile {
                center: [margin + cw * 0.5, margin + ch * 0.5],
                half_size: [cw * 0.5, ch * 0.5],
                radius: (panel.corner_radius_dip() * scale).round(),
                lift: 0.0,
            },
        };
        let area = [margin, margin, cw, ch];
        let reach = reach_of(panel);
        let (ink, behind) =
            crate::launcher::snapshots::behind_in(backdrop, (w, h), area, theme, reach);
        let mut foreground = vec![0u32; (w * h) as usize];
        let mut fonts = PanelFonts::new(scale);
        {
            let mut canvas = PanelCanvas {
                buf: &mut foreground,
                w: w as usize,
                h: h as usize,
                ox: margin,
                oy: margin,
                scale,
                dark: ink.light_text,
                fonts: &mut fonts,
                accent: xrgb_to_rgb(MenuPalette::for_dock_theme(theme).accent),
                ink: 1.0,
                // Content shows only inside the glass while it pours out or gathers back.
                clip: shaped.map(|_| tile_bounds(&body)),
                hot: Vec::new(),
            };
            panel.draw(&mut canvas, None);
        }
        let mut tiles = [GlassTile::default(); MAX_GLASS_TILES];
        let count = panel.glass_tiles(&mut tiles).min(MAX_GLASS_TILES);
        for tile in &mut tiles[..count] {
            tile.center[0] += margin;
            tile.center[1] += margin;
        }
        let frame = compute_fade_morph_frame(
            body.center[0],
            body.center[1],
            body.half_size[0] * 2.0,
            body.half_size[1] * 2.0,
            body.radius.min(body.half_size[0]).min(body.half_size[1]),
            alpha,
        );
        let palette = MenuPalette::for_dock_theme(theme);
        let mut morph_fx = frame.morph_fx;
        morph_fx[3] = standard;
        let material = MenuMaterial::new(
            frame.body,
            frame.meniscus,
            morph_fx,
            frame.bead,
            [0.0; 4],
            [0.0, 0.0],
            scale,
            theme,
            &palette,
        )
        .with_tiles(&tiles[..count])
        .with_tile_flow(panel.glass_flow());
        let shade = f32::from(u8::from(ink.light_text));
        let text = GlassText {
            light: ink.light_text,
            shade,
            busy: behind.busy(),
            moving: false,
        };
        let material = material.with_text(text, theme);
        let material = match panel.glass_dye() {
            Some((index, dye)) => material.with_dye(index, dye),
            None => material,
        };
        let out = gpu.render((w, h), backdrop, &foreground, material).unwrap();
        out.iter()
            .zip(backdrop)
            .flat_map(|(&px, &bg)| {
                let a = (px >> 24) as f32 / 255.0;
                [16u32, 8, 0].map(|shift| {
                    let fg = ((px >> shift) & 0xFF) as f32;
                    let under = ((bg >> shift) & 0xFF) as f32;
                    (fg + under * (1.0 - a)).round().clamp(0.0, 255.0) as u8
                })
            })
            .collect()
    }

    /// Control Center as it is now, drawn through the real glass shader over `backdrop`, its
    /// card `margin` pixels in from the top-left, at `alpha` opacity; as RGB.
    #[allow(clippy::too_many_arguments)]
    fn render_glass(
        gpu: &crate::glass_menu::gpu::tests::HeadlessMenuGpu,
        panel: &mut ControlCenterPanel,
        theme: &DockTheme,
        size: (u32, u32),
        margin: f32,
        backdrop: &[u32],
        standard: f32,
        alpha: f32,
    ) -> Vec<u8> {
        let scale = panel.scale;
        render_panel_glass(
            gpu, panel, scale, theme, size, margin, backdrop, standard, alpha,
        )
    }

    /// Renders Control Center through the real glass shader (a headless D3D11 device, no
    /// window) over a desktop-like backdrop, at rest and with a module hovered and toggled on:
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows control_center_glass_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn control_center_glass_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let scale = 1.5f32;
        let margin = (28.0 * scale).round();
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            for state_name in ["rest", "active"] {
                let mut panel = ControlCenterPanel::new(
                    sample_control_center(),
                    theme.mode,
                    0,
                    Language::default(),
                );
                panel.scale = scale;
                if state_name == "active" {
                    let (bt, _) = panel.tile_px(CcTile::Bluetooth);
                    panel.state.bluetooth_enabled = true;
                    panel.tiles[CcTile::Bluetooth as usize].set_on(true);
                    panel.on_hover(Some((bt.cx(), bt.cy())));
                    settle(&mut panel);
                }
                let (dw, dh) = panel.size_dip();
                let (cw, ch) = ((dw * scale).round(), (dh * scale).round());
                let (w, h) = ((cw + margin * 2.0) as u32, (ch + margin * 2.0) as u32);
                let backdrop = desktop_backdrop(w, h);
                for (material_name, standard) in [("dock", 0.0), ("standard", 1.0)] {
                    let rgb = render_glass(
                        &gpu,
                        &mut panel,
                        &theme,
                        (w, h),
                        margin,
                        &backdrop,
                        standard,
                        1.0,
                    );
                    std::fs::write(
                        dir.join(format!("cc-{theme_name}-{state_name}-{material_name}.png")),
                        crate::test_png::encode_png(w, h, &rgb),
                    )
                    .unwrap();
                }
            }
        }
    }

    /// Control Center at tones from clear to thick, with the player in its cover's colour, over a
    /// dark app and a light page:
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows control_center_tone_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn control_center_tone_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let margin = 28.0f32;
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            for tone in [1u32, 5, 12, 50] {
                let theme = theme.clone().with_tint_level(Some(tone as f32 / 100.0));
                for (page, paper, ink) in [
                    ("app", 0xFF17_181Cu32, 0xFFC8_CCD4u32),
                    ("page", 0xFFFF_FFFF, 0xFF20_2226),
                ] {
                    let mut state = sample_control_center();
                    state.media.thumbnail =
                        Some(IconBitmap::new(64, 64, vec![0xFF2A_5BE0; 64 * 64]));
                    let mut panel =
                        ControlCenterPanel::new(state, theme.mode, 0, Language::default());
                    let (dw, dh) = panel.size_dip();
                    let (w, h) = ((dw + margin * 2.0) as u32, (dh + margin * 2.0) as u32);
                    let backdrop: Vec<u32> = (0..w * h)
                        .map(|i| {
                            let (x, y) = (i % w, i / w);
                            let letter = y % 22 < 9 && (x * 7 + y / 22 * 31) % 23 < 15;
                            if letter { ink } else { paper }
                        })
                        .collect();
                    let rgb = render_glass(
                        &gpu,
                        &mut panel,
                        &theme,
                        (w, h),
                        margin,
                        &backdrop,
                        0.0,
                        1.0,
                    );
                    std::fs::write(
                        dir.join(format!("tone-{theme_name}-{page}-{tone:02}.png")),
                        crate::test_png::encode_png(w, h, &rgb),
                    )
                    .unwrap();
                }
            }
        }
    }

    /// Renders Control Center's Appearance switch flipping to dark and back: the glyph's
    /// morph large (`cc-appearance-glyph.png`, every second frame at 120 Hz, a row per click,
    /// then where it rests),
    /// and the panel through the real glass shader at 2x as its theme flips
    /// (`cc-appearance-NNN.png`):
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows control_center_appearance_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn control_center_appearance_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let scale = 2.0f32;
        let margin = (28.0 * scale).round();
        let mut theme = DockTheme::light();
        let mut panel = control_center();
        panel.scale = scale;
        let (dw, dh) = panel.size_dip();
        let (w, h) = (
            ((dw * scale).round() + margin * 2.0) as u32,
            ((dh * scale).round() + margin * 2.0) as u32,
        );
        let backdrop = desktop_backdrop(w, h);
        let (r, _) = panel.tile_px(CcTile::Appearance);
        // The glyph's looks along each click, every second frame.
        let mut rows: Vec<Vec<f32>> = Vec::new();
        let mut frame = 0;
        let mut write = |panel: &mut ControlCenterPanel, theme: &DockTheme| {
            let rgb = render_glass(&gpu, panel, theme, (w, h), margin, &backdrop, 0.0, 1.0);
            std::fs::write(
                dir.join(format!("cc-appearance-{frame:03}.png")),
                crate::test_png::encode_png(w, h, &rgb),
            )
            .unwrap();
            frame += 1;
        };
        write(&mut panel, &theme);
        for _ in 0..2 {
            let PanelAction::SetTheme(mode) = panel.on_click(r.cx(), r.cy()) else {
                panic!("the Appearance switch closed the panel");
            };
            panel.on_drag_end();
            theme = theme.with_mode(mode);
            let mut row = vec![panel.night.value];
            let mut step = 0;
            while panel.is_animating() {
                panel.animate(FRAME);
                step += 1;
                // Its first 0.3 s, where it moves; the spring then only settles.
                if step % 2 == 0 && row.len() < 18 {
                    row.push(panel.night.value);
                }
                if step % 4 == 0 {
                    write(&mut panel, &theme);
                }
            }
            row.push(panel.night.value);
            write(&mut panel, &theme);
            rows.push(row);
        }
        let cell = 96usize;
        let cols = rows.iter().map(Vec::len).max().unwrap();
        let (sw, sh) = (cols * cell, rows.len() * cell);
        let mut sheet = vec![30u8; sw * sh * 3];
        for (ri, row) in rows.iter().enumerate() {
            for (ci, &night) in row.iter().enumerate() {
                let mask = panel_glyphs::appearance_mask(80, night);
                for y in 0..80 {
                    for x in 0..80 {
                        let a = mask[y * 80 + x];
                        let (px, py) = (ci * cell + 8 + x, ri * cell + 8 + y);
                        let i = (py * sw + px) * 3;
                        let v = 30 + ((225 * u32::from(a)) / 255) as u8;
                        sheet[i..i + 3].copy_from_slice(&[v, v, v]);
                    }
                }
            }
        }
        std::fs::write(
            dir.join("cc-appearance-glyph.png"),
            crate::test_png::encode_png(sw as u32, sh as u32, &sheet),
        )
        .unwrap();
    }

    /// Renders Control Center pouring out of its icon and gathering back, frame by frame at
    /// 120 Hz, through the real glass shader (headless, no window), as `cc-flow-*.png`:
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows control_center_flow_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn control_center_flow_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let scale = 1.5f32;
        let margin = (28.0 * scale).round();
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            let mut panel = ControlCenterPanel::new(
                sample_control_center(),
                theme.mode,
                0,
                Language::default(),
            );
            panel.scale = scale;
            // The icon a little right of the card's middle, as in the top bar.
            panel.icon = Some(((160.0 * scale) as i32, (-4.0 * scale) as i32));
            panel.on_open(true, (0, 0));
            let (dw, dh) = panel.size_dip();
            let (cw, ch) = ((dw * scale).round(), (dh * scale).round());
            let (w, h) = ((cw + margin * 2.0) as u32, (ch + margin * 2.0) as u32);
            let backdrop = desktop_backdrop(w, h);
            let mut frame = 0;
            let mut write = |panel: &mut ControlCenterPanel, alpha: f32| {
                let rgb = render_glass(&gpu, panel, &theme, (w, h), margin, &backdrop, 0.0, alpha);
                std::fs::write(
                    dir.join(format!("cc-flow-{theme_name}-{frame:03}.png")),
                    crate::test_png::encode_png(w, h, &rgb),
                )
                .unwrap();
                frame += 1;
            };
            write(&mut panel, 1.0);
            while panel.is_animating() {
                panel.animate(FRAME);
                write(&mut panel, 1.0);
            }
            // A beat at rest, then it closes.
            write(&mut panel, 1.0);
            let mut fade = PanelFade::Gathering {
                elapsed: 0.0,
                duration: panel.on_close().unwrap(),
                fades: true,
            };
            while fade.is_running() {
                fade = fade.advanced(FRAME);
                panel.animate(FRAME);
                write(&mut panel, fade.alpha());
            }
        }
    }

    /// Renders the calendar pouring out of the clock, a month turning on and back before it
    /// lands, the seconds rolling and the glass gathering back, at 2x through the real glass
    /// shader (headless, no window), every second frame at 120 Hz while it moves, as
    /// `cal-{light,dark}-NNN.png`:
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows calendar_flow_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn calendar_flow_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let scale = 2.0f32;
        let margin = (28.0 * scale).round();
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            let mut panel = calendar_from_clock(250.0, scale, true);
            let (dw, dh) = panel.size_dip();
            let (w, h) = (
                ((dw * scale).round() + margin * 2.0) as u32,
                ((dh * scale).round() + margin * 2.0) as u32,
            );
            let backdrop = desktop_backdrop(w, h);
            let mut frame = 0;
            let mut write = |panel: &mut ClockCalendarPanel, alpha: f32| {
                let rgb = render_panel_glass(
                    &gpu,
                    panel,
                    scale,
                    &theme,
                    (w, h),
                    margin,
                    &backdrop,
                    0.0,
                    alpha,
                );
                std::fs::write(
                    dir.join(format!("cal-{theme_name}-{frame:03}.png")),
                    crate::test_png::encode_png(w, h, &rgb),
                )
                .unwrap();
                frame += 1;
            };
            let play =
                |panel: &mut ClockCalendarPanel,
                 frames: usize,
                 write: &mut dyn FnMut(&mut ClockCalendarPanel, f32)| {
                    let mut n = 0;
                    while panel.is_animating() && n < frames {
                        panel.animate(FRAME);
                        n += 1;
                        if n % 2 == 0 {
                            write(panel, 1.0);
                        }
                    }
                };
            write(&mut panel, 1.0);
            play(&mut panel, usize::MAX, &mut write);
            write(&mut panel, 1.0);
            // A month on, hovered, then back before it lands.
            let next = panel.button_rect(CalButton::Next);
            panel.on_hover(Some((next.cx(), next.cy())));
            panel.on_click(next.cx(), next.cy());
            panel.on_drag_end();
            play(&mut panel, 14, &mut write);
            let prev = panel.button_rect(CalButton::Previous);
            panel.on_hover(Some((prev.cx(), prev.cy())));
            panel.on_click(prev.cx(), prev.cy());
            panel.on_drag_end();
            panel.on_hover(None);
            play(&mut panel, usize::MAX, &mut write);
            // The seconds rolling.
            panel.tick(clock_at(2026, 12, 8, 9, 41, 8));
            play(&mut panel, usize::MAX, &mut write);
            write(&mut panel, 1.0);
            // Gathering back into the clock.
            let mut fade = PanelFade::Gathering {
                elapsed: 0.0,
                duration: panel.on_close().unwrap(),
                fades: true,
            };
            while fade.is_running() {
                fade = fade.advanced(FRAME);
                panel.animate(FRAME);
                write(&mut panel, fade.alpha());
            }
        }
    }

    /// Draws `panel` offscreen over a stand-in for the blurred desktop and its glass, as RGB.
    fn render(panel: &mut dyn GlassPanelController, dark: bool, scale: f32) -> (u32, u32, Vec<u8>) {
        let (dw, dh) = panel.size_dip();
        let margin = 24.0 * scale;
        let (cw, ch) = (dw * scale, dh * scale);
        let w = (cw + margin * 2.0).round() as usize;
        let h = (ch + margin * 2.0).round() as usize;
        let mut buf = vec![0u32; w * h];
        let mut fonts = PanelFonts::new(scale);
        {
            let mut canvas = PanelCanvas {
                buf: &mut buf,
                w,
                h,
                ox: margin,
                oy: margin,
                scale,
                dark,
                fonts: &mut fonts,
                accent: xrgb_to_rgb(ThemeTokens::new(dark).blue),
                ink: 1.0,
                clip: None,
                hot: Vec::new(),
            };
            panel.draw(&mut canvas, None);
        }
        let radius = 18.0 * scale;
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                // A colorful wallpaper, then the panel's frosted glass, then its content.
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let mut c = if dark {
                    [40.0 + 60.0 * u, 30.0 + 40.0 * v, 70.0 + 50.0 * (1.0 - u)]
                } else {
                    [150.0 + 80.0 * u, 120.0 + 90.0 * v, 200.0 + 40.0 * (1.0 - u)]
                };
                let d = sd_rounded_box(
                    x as f32 + 0.5 - w as f32 * 0.5,
                    y as f32 + 0.5 - h as f32 * 0.5,
                    cw * 0.5,
                    ch * 0.5,
                    radius,
                );
                let cov = (0.5 - d).clamp(0.0, 1.0);
                let (glass, glass_a) = if dark { (28.0, 0.74) } else { (242.0, 0.70) };
                for ch in &mut c {
                    *ch += (glass - *ch) * glass_a * cov;
                }
                let px = buf[y * w + x];
                let a = (px >> 24) as f32 / 255.0;
                for (i, shift) in [16u32, 8, 0].into_iter().enumerate() {
                    let fg = ((px >> shift) & 0xFF) as f32;
                    rgb.push((fg + c[i] * (1.0 - a)).round().clamp(0.0, 255.0) as u8);
                }
            }
        }
        (w as u32, h as u32, rgb)
    }

    #[test]
    fn panel_canvas_tokens_follow_live_accent_in_both_themes() {
        let mut buf = vec![0u32; 16];
        let mut fonts = PanelFonts::new(1.0);
        for dark in [false, true] {
            let mode = if dark {
                DockThemeMode::Dark
            } else {
                DockThemeMode::Light
            };
            let mut theme = DockTheme::from_mode(mode);
            theme.accent = shell_core::AccentColor::Purple;
            let accent = xrgb_to_rgb(MenuPalette::for_dock_theme(&theme).accent);
            let canvas = PanelCanvas {
                buf: &mut buf,
                w: 4,
                h: 4,
                ox: 0.0,
                oy: 0.0,
                scale: 1.0,
                dark,
                fonts: &mut fonts,
                accent,
                ink: 1.0,
                clip: None,
                hot: Vec::new(),
            };
            let tokens = canvas.tokens();
            assert_eq!(canvas.accent_rgb(), accent);
            assert_eq!(xrgb_to_rgb(tokens.blue), accent);
            assert_ne!(tokens.blue_hover, tokens.blue);
            assert_ne!(tokens.blue, ThemeTokens::new(dark).blue);
        }
    }

    #[test]
    fn tray_panel_keyboard_pin_scroll_and_idle_settling() {
        let make = |id: &str, title: &str| TrayIconEntry {
            id: id.into(),
            title: title.into(),
            tooltip: title.into(),
            uia_name: title.into(),
            exe_path: None,
            icon: None,
            is_overflow: true,
            is_pinned: false,
        };
        let items: Vec<TrayIconEntry> = (0..10)
            .map(|i| make(&format!("app{i}"), &format!("App {i}")))
            .collect();
        let mut panel = TrayPanel::new(items, Vec::new(), Language::EnUs, 1.0, None);
        assert!(!panel.is_animating(), "starts settled at 0% GPU idle");

        // Down arrow focuses row 0, 'P' pins it live.
        assert!(matches!(panel.on_key(VK_DOWN.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(0));
        assert!(matches!(panel.on_key(b'P' as u16), PanelAction::Redraw));
        assert!(panel.items[0].is_pinned);
        assert_eq!(panel.pinned_keys, vec!["app0".to_string()]);

        // 'P' again unpins it.
        assert!(matches!(panel.on_key(b'P' as u16), PanelAction::Redraw));
        assert!(!panel.items[0].is_pinned);
        assert!(panel.pinned_keys.is_empty());

        // End jumps to last item and scrolls; stepping animation settles to 0% idle.
        assert!(matches!(panel.on_key(VK_END.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(9));
        assert!(panel.scroll_target > 0.0);
        for _ in 0..120 {
            panel.animate(1.0 / 60.0);
        }
        assert!(
            !panel.is_animating(),
            "scroll and pill springs must settle to idle"
        );
    }

    /// Renders the top bar's panels offscreen to PNGs for visual review (no window is created):
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows panel_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn panel_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let lang = Language::default();
        for (theme, dark) in [("light", false), ("dark", true)] {
            for scale in [1.0f32, 2.0] {
                let mode = if dark {
                    DockThemeMode::Dark
                } else {
                    DockThemeMode::Light
                };
                let mut panels: Vec<(&str, Box<dyn GlassPanelController>)> = vec![
                    (
                        "control-center",
                        Box::new(ControlCenterPanel::new(
                            sample_control_center(),
                            mode,
                            0,
                            lang,
                        )),
                    ),
                    (
                        "battery",
                        Box::new(BatteryPanel::new(BatteryStatus::default(), lang)),
                    ),
                    (
                        "about",
                        Box::new(AboutMakoPanel {
                            info: SystemInfoSnapshot {
                                version: env!("CARGO_PKG_VERSION"),
                                os_name: "Windows 11 Pro".into(),
                                cpu_summary: "AMD Ryzen 5 · 12 threads".into(),
                                ram_summary: "16 GB".into(),
                                display_summary: "16 GB".into(),
                                render_backend: "16 GB".into(),
                            },
                            lang,
                            close_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
                        }),
                    ),
                    (
                        "network",
                        Box::new(NetworkPanel::new(NetworkStatus::default(), lang)),
                    ),
                    (
                        "network-wired",
                        Box::new(NetworkPanel::new(
                            NetworkStatus {
                                kind: NetworkKind::Ethernet,
                                ..NetworkStatus::default()
                            },
                            lang,
                        )),
                    ),
                    ("clock", Box::new(ClockCalendarPanel::new(lang, true))),
                    (
                        "tray",
                        Box::new(TrayPanel::new(
                            vec![
                                TrayIconEntry {
                                    id: "discord".into(),
                                    title: "Discord".into(),
                                    tooltip: "Discord".into(),
                                    uia_name: "Discord".into(),
                                    exe_path: None,
                                    icon: None,
                                    is_overflow: false,
                                    is_pinned: true,
                                },
                                TrayIconEntry {
                                    id: "obs64".into(),
                                    title: "OBS Studio".into(),
                                    tooltip: "OBS Studio · Recording".into(),
                                    uia_name: "OBS Studio".into(),
                                    exe_path: None,
                                    icon: None,
                                    is_overflow: true,
                                    is_pinned: false,
                                },
                                TrayIconEntry {
                                    id: "steam".into(),
                                    title: "Steam".into(),
                                    tooltip: "Steam".into(),
                                    uia_name: "Steam".into(),
                                    exe_path: None,
                                    icon: None,
                                    is_overflow: true,
                                    is_pinned: false,
                                },
                            ],
                            vec!["discord".into()],
                            lang,
                            scale,
                            None,
                        )),
                    ),
                    (
                        "tray-empty",
                        Box::new(TrayPanel::new(Vec::new(), Vec::new(), lang, scale, None)),
                    ),
                ];
                for (name, panel) in &mut panels {
                    let (w, h, rgb) = render(panel.as_mut(), dark, scale);
                    std::fs::write(
                        dir.join(format!("panel-{name}-{theme}-{scale}x.png")),
                        crate::test_png::encode_png(w, h, &rgb),
                    )
                    .unwrap();
                }
            }
        }
    }

    /// A wallpaper of stars over a dark blue, with a bright orange cloud low on the left.
    fn night_sky(u: f32, v: f32, (x, y): (u32, u32)) -> u32 {
        let cloud = ((v - 0.62 - 0.22 * u + 0.05 * (u * 17.0).sin()) * 9.0).clamp(0.0, 1.0)
            * (1.0 - u * 0.75);
        let (cx, cy) = (x / 34, y / 34);
        let seed = (cx * 73 + cy * 151 + cx * cy * 7) % 97;
        let star = [(seed * 13 % 30 + 2) as f32, (seed * 29 % 30 + 2) as f32];
        let far = ((x % 34) as f32 - star[0]).hypot((y % 34) as f32 - star[1]);
        let glow = (1.0 - far / (1.2 + (seed % 5) as f32 * 0.7)).max(0.0);
        let parts = [(14.0, 224.0), (22.0, 132.0), (44.0, 84.0)];
        let [r, g, b] = parts.map(|(sky, dust)| {
            let base: f32 = sky + (dust - sky) * cloud;
            (base + (255.0 - base) * glow) as u32
        });
        0xFF00_0000 | r << 16 | g << 8 | b
    }

    /// Every panel through the real glass, at next to no tone and at the theme's own, over a dark
    /// app and a light page: `panels-<theme>-<page>-<tone>-<panel>.png`.
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows every_panel_tone_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn every_panel_tone_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let lang = Language::PtBr;
        let margin = 28.0f32;
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            for tone in [0.01f32, theme.mode.default_tint_level()] {
                let theme = theme.clone().with_tint_level(Some(tone));
                let pages = [
                    ("app", 0xFF17_181Cu32, 0xFFC8_CCD4u32),
                    ("page", 0xFFFF_FFFF, 0xFF20_2226),
                    ("sky", 0, 0),
                ];
                for (page, paper, ink) in pages {
                    let mut media = sample_control_center().media;
                    media.thumbnail = Some(IconBitmap::new(64, 64, vec![0xFFE0_5A30; 64 * 64]));
                    let mut spotlight = SpotlightPanel::new(
                        Arc::from(["Spotify", "Steam", "Settings"].map(|title| SpotlightItem {
                            kind: SpotlightItemKind::App,
                            title: title.into(),
                            subtitle: "Apps".into(),
                            target: title.into(),
                        })),
                        CalendarData::default(),
                        Runtime::default(),
                        Date::new(2026, 12, 15).at(15, 0),
                        2_000_000,
                        lang,
                        true,
                        true,
                    );
                    let _ = spotlight.on_char('s');
                    let panels: Vec<(&str, Box<dyn GlassPanelController>)> = vec![
                        ("spotlight", Box::new(spotlight)),
                        (
                            "battery",
                            Box::new(BatteryPanel::new(BatteryStatus::default(), lang)),
                        ),
                        (
                            "network",
                            Box::new(NetworkPanel::new(NetworkStatus::default(), lang)),
                        ),
                        ("clock", Box::new(ClockCalendarPanel::new(lang, true))),
                        ("playing", Box::new(NowPlayingPanel::new(media, lang))),
                        (
                            "tray",
                            Box::new(TrayPanel::new(Vec::new(), Vec::new(), lang, 1.0, None)),
                        ),
                    ];
                    for (name, mut panel) in panels {
                        let (dw, dh) = panel.size_dip();
                        let (w, h) = ((dw + margin * 2.0) as u32, (dh + margin * 2.0) as u32);
                        let backdrop: Vec<u32> = (0..w * h)
                            .map(|i| {
                                let (x, y) = (i % w, i / w);
                                if page == "sky" {
                                    return night_sky(
                                        x as f32 / w as f32,
                                        y as f32 / h as f32,
                                        (x, y),
                                    );
                                }
                                let letter = y % 22 < 9 && (x * 7 + y / 22 * 31) % 23 < 15;
                                if letter { ink } else { paper }
                            })
                            .collect();
                        let rgb = render_panel_glass(
                            &gpu,
                            panel.as_mut(),
                            1.0,
                            &theme,
                            (w, h),
                            margin,
                            &backdrop,
                            0.0,
                            1.0,
                        );
                        let of = if tone < 0.02 { "clear" } else { "own" };
                        std::fs::write(
                            dir.join(format!("panels-{theme_name}-{page}-{of}-{name}.png")),
                            crate::test_png::encode_png(w, h, &rgb),
                        )
                        .unwrap();
                    }
                }
            }
        }
    }

    /// Text turning from dark to light goes evenly through every shade between, opaque all along,
    /// and what does not change (an icon, marked in its lowest bits) is left as it is to the bit.
    #[test]
    fn text_melts_from_one_colour_into_the_other() {
        let since = Instant::now();
        let turn = InkTurn {
            from: vec![0xFF10_1214, 0x0000_0000, 0xFF33_2211, 0x8010_1010],
            since,
        };
        let to = [
            0xFFF0_F2F4u32,
            0x80FF_0000 & 0x8080_0000,
            0xFF33_2211,
            0x8080_8080,
        ];
        assert_eq!(turn.at(since), 0.0);
        assert_eq!(
            turn.at(since + Duration::from_secs_f32(InkTurn::SECONDS)),
            1.0
        );
        let (mut out, mut last) = (Vec::new(), 0);
        for step in 0..=16 {
            turn.melt(&to, step as f32 / 16.0, &mut out);
            let red = (out[0] >> 16) & 0xFF;
            assert!(
                out[0] >> 24 == 0xFF && (step == 0 || (10..=18).contains(&(red - last))),
                "{step}: {:08X}",
                out[0]
            );
            assert_eq!(out[2], 0xFF33_2211);
            assert_eq!(out[3] >> 24, 0x80);
            last = red;
        }
        assert_eq!(out, to);
        turn.melt(&to, 0.0, &mut out);
        assert_eq!(out, turn.from);
    }

    /// Helper that draws a panel offscreen into a `w x h` buffer with optional card-local partial
    /// dirty-rect clear + clip (mirroring `PanelRuntime::draw_content_region` on the shader path).
    fn draw_panel_offscreen(
        panel: &mut dyn GlassPanelController,
        buf: &mut [u32],
        (w, h): (usize, usize),
        (ox, oy): (f32, f32),
        scale: f32,
        dark: bool,
        dirty: Option<UiRect>,
    ) {
        let mut fonts = PanelFonts::new(scale);
        let clip = if let Some(r) = dirty {
            let x0 = ((ox + r.x).floor() as i32).clamp(0, w as i32);
            let y0 = ((oy + r.y).floor() as i32).clamp(0, h as i32);
            let x1 = ((ox + r.right()).ceil() as i32).clamp(0, w as i32);
            let y1 = ((oy + r.bottom()).ceil() as i32).clamp(0, h as i32);
            for py in y0 as usize..y1 as usize {
                buf[py * w + x0 as usize..py * w + x1 as usize].fill(0);
            }
            Some([x0 as f32, y0 as f32, x1 as f32, y1 as f32])
        } else {
            buf.fill(0);
            None
        };
        let mut canvas = PanelCanvas {
            buf,
            w,
            h,
            ox,
            oy,
            scale,
            dark,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 1.0,
            clip,
            hot: Vec::new(),
        };
        panel.draw(&mut canvas, None);
    }

    #[test]
    fn control_center_pure_gpu_hover_and_opening_droplet_skip_cpu_redraw() {
        let mut state = sample_control_center();
        state.wifi_enabled = true;
        let mut panel = ControlCenterPanel::new(state, DockThemeMode::Dark, 0, Language::default());
        panel.scale = 1.5;
        panel.on_open(true, (1000, 40));

        // While the droplet expands before content starts fading in (`ink == 0`), CPU draw is skipped.
        assert_eq!(panel.animate_dirty(FRAME), ContentDirty::None);
        assert_eq!(panel.animate_dirty(FRAME), ContentDirty::None);

        // Settle at rest.
        settle(&mut panel);
        assert!(!panel.is_animating());

        // Hovering Media tile background (away from Prev/Play/Next buttons) only lifts GPU GlassTile.
        let (media_r, _) = panel.tile_px(CcTile::Media);
        panel.on_hover(Some((media_r.x + 8.0, media_r.y + 8.0)));
        assert!(panel.is_animating());
        assert_eq!(panel.animate_dirty(FRAME), ContentDirty::None);

        // Hovering an already-ON toggle tile (Wi-Fi) also only lifts GPU GlassTile.
        let (wifi_r, _) = panel.tile_px(CcTile::Wifi);
        panel.on_hover(Some((wifi_r.cx(), wifi_r.cy())));
        assert!(panel.is_animating());
        assert_eq!(panel.animate_dirty(FRAME), ContentDirty::None);

        // Hovering Display tile outside the slider track only lifts GPU GlassTile.
        let (disp_r, _) = panel.tile_px(CcTile::Display);
        panel.on_hover(Some((disp_r.x + 8.0, disp_r.y + 8.0)));
        assert!(panel.is_animating());
        assert_eq!(panel.animate_dirty(FRAME), ContentDirty::None);
    }

    #[test]
    fn control_center_partial_redraw_matches_full_redraw_pixel_for_pixel() {
        let scale = 1.5f32;
        let mut state = sample_control_center();
        state.media.active = true;
        state.media.title = "Night Drive".to_string();
        state.media.artist = "Synth".to_string();
        state.media.thumbnail = Some(IconBitmap::new(
            160,
            160,
            (0..160 * 160)
                .map(|i| {
                    let x = (i % 160) as u8;
                    let y = (i / 160) as u8;
                    premul_argb(x.wrapping_add(60), y.wrapping_add(40), 200, 255)
                })
                .collect(),
        ));
        let mut panel = ControlCenterPanel::new(state, DockThemeMode::Dark, 0, Language::default());
        panel.scale = scale;

        let (dw, dh) = panel.size_dip();
        let pad = (28.0 * scale).round();
        let w = (dw * scale).round() as usize + pad as usize * 2;
        let h = (dh * scale).round() as usize + pad as usize * 2;
        let mut partial_buf = vec![0u32; w * h];
        let mut full_buf = vec![0u32; w * h];

        // Initial full draw populates `cover_cache`.
        draw_panel_offscreen(
            &mut panel,
            &mut partial_buf,
            (w, h),
            (pad, pad),
            scale,
            true,
            None,
        );
        assert!(panel.cover_cache.is_some());
        let cover_ptr = panel.cover_cache.as_ref().unwrap().pixels.as_ptr();

        // Animate only the Sound slider & Mute hover (leaves Media, Display & 4 toggles untouched).
        panel.volume_shown.target = 0.25;
        panel.volume_grow.target = 1.0;
        let mute = panel.button_rect(CcButton::Mute);
        panel.on_hover(Some((mute.cx(), mute.cy())));
        let dirty = panel.animate_dirty(FRAME);
        let ContentDirty::Rect(rect) = dirty else {
            panic!("expected partial dirty rect for Sound animation, got {dirty:?}");
        };
        assert!(
            rect.w * rect.h < (dw * scale) * (dh * scale) * 0.45,
            "dirty rect should cover only Sound module: {rect:?}"
        );

        draw_panel_offscreen(
            &mut panel,
            &mut partial_buf,
            (w, h),
            (pad, pad),
            scale,
            true,
            Some(rect),
        );
        draw_panel_offscreen(
            &mut panel,
            &mut full_buf,
            (w, h),
            (pad, pad),
            scale,
            true,
            None,
        );
        assert_eq!(
            partial_buf, full_buf,
            "partial Sound redraw must match full Control Center redraw pixel-for-pixel"
        );
        // Cover art stayed cached without reallocating across draws.
        assert_eq!(
            panel.cover_cache.as_ref().unwrap().pixels.as_ptr(),
            cover_ptr
        );
    }

    #[test]
    fn clock_calendar_rolling_second_partial_redraw_matches_full_redraw_pixel_for_pixel() {
        let scale = 1.5f32;
        // Opening droplet with `ink == 0` skips CPU draw.
        let mut opening = calendar_from_clock(250.0, scale, true);
        assert_eq!(opening.animate_dirty(FRAME), ContentDirty::None);

        // At rest, rolling 1 second dirties only Band 0 (clock line) and matches full redraw exactly.
        let mut panel = calendar_from_clock(250.0, scale, false);
        let (dw, dh) = panel.size_dip();
        let pad = (28.0 * scale).round();
        let w = (dw * scale).round() as usize + pad as usize * 2;
        let h = (dh * scale).round() as usize + pad as usize * 2;
        let mut partial_buf = vec![0u32; w * h];
        let mut full_buf = vec![0u32; w * h];

        draw_panel_offscreen(
            &mut panel,
            &mut partial_buf,
            (w, h),
            (pad, pad),
            scale,
            false,
            None,
        );
        assert!(panel.tick(clock_at(2026, 12, 8, 9, 41, 8)));

        for _ in 0..4 {
            let dirty = panel.animate_dirty(FRAME);
            let ContentDirty::Rect(rect) = dirty else {
                panic!("expected clock-band partial dirty rect, got {dirty:?}");
            };
            assert!(
                rect.w * rect.h < (dw * scale) * (dh * scale) * 0.15,
                "rolling second dirty rect should stay tiny: {rect:?}"
            );
            draw_panel_offscreen(
                &mut panel,
                &mut partial_buf,
                (w, h),
                (pad, pad),
                scale,
                false,
                Some(rect),
            );
            draw_panel_offscreen(
                &mut panel,
                &mut full_buf,
                (w, h),
                (pad, pad),
                scale,
                false,
                None,
            );
            assert_eq!(
                partial_buf, full_buf,
                "partial clock-roll redraw must match full calendar redraw pixel-for-pixel"
            );
        }
    }

    #[test]
    fn prebaked_cover_art_rounds_corners_and_respects_ink_alpha() {
        let src = IconBitmap::new(160, 160, vec![premul_argb(200, 120, 80, 255); 160 * 160]);
        let baked = prebake_rounded_bitmap(&src, 69, 69, 16.5);
        assert_eq!(baked.len(), 69 * 69);
        // Corner pixel is clipped transparent; center pixel is opaque.
        assert_eq!(baked[0] >> 24, 0);
        assert_eq!(baked[34 * 69 + 34] >> 24, 255);

        let mut buf = vec![0u32; 80 * 80];
        let mut fonts = PanelFonts::new(1.0);
        let mut canvas = PanelCanvas {
            buf: &mut buf,
            w: 80,
            h: 80,
            ox: 5.0,
            oy: 5.0,
            scale: 1.0,
            dark: true,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 0.5,
            clip: None,
            hot: Vec::new(),
        };
        canvas.blit_premul_rect(&baked, 69, 69, UiRect::new(0.0, 0.0, 69.0, 69.0));
        let center_a = buf[(5 + 34) * 80 + (5 + 34)] >> 24;
        assert!(
            (126..=129).contains(&center_a),
            "expected ~50% alpha at ink=0.5, got {center_a}"
        );
    }

    #[test]
    fn spotlight_panel_handles_press_release_keyboard_wheel_and_quick_commands() {
        let mut cal = CalendarData::default();
        let now = Date::new(2026, 12, 13).at(10, 0);
        let now_ms = 2_000_000;
        let timer_id = cal.start_quick_timer(300_000, "Coffee".into(), now_ms);
        let catalog: Arc<[SpotlightItem]> = Arc::from([
            SpotlightItem {
                kind: SpotlightItemKind::App,
                title: "Firefox".into(),
                subtitle: "Applications".into(),
                target: "firefox.exe".into(),
            },
            SpotlightItem {
                kind: SpotlightItemKind::Folder,
                title: "Downloads".into(),
                subtitle: "Folders".into(),
                target: r"C:\Users\Test\Downloads".into(),
            },
        ]);
        let mut panel = SpotlightPanel::new(
            catalog,
            cal,
            Runtime::default(),
            now,
            now_ms + 1_000,
            Language::EnUs,
            true,
            true,
        );
        // Zero idle animations or background timers.
        assert!(!panel.is_animating());
        assert_eq!(panel.wants_timer_ms(), None);

        // Draw offscreen once to populate `row_rects` (and verify hover changes pixels cleanly).
        let (away, _) = drawn_with_pointer(&mut panel, None);
        assert!(panel.row_rects.len() >= 3);
        let row1 = panel.row_rects[1];
        let (hovered, _) = drawn_with_pointer(&mut panel, Some((row1.cx(), row1.cy())));
        assert!(hovered != away, "hover on unselected row must be visible");

        // Press on row 0 and release outside cancels without activating.
        assert!(matches!(
            panel.on_click(panel.row_rects[0].cx(), panel.row_rects[0].cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(panel.on_release(1.0, 1.0), PanelAction::Redraw));

        // Press and release on row 0 activates the live timer pause action.
        assert!(matches!(
            panel.on_click(panel.row_rects[0].cx(), panel.row_rects[0].cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(panel.row_rects[0].cx(), panel.row_rects[0].cy()),
            PanelAction::Close(PanelOutcome::SpotlightAction(SpotlightAction::PauseTimer {
                timer_id: id
            })) if id == timer_id
        ));

        // Wheel and keyboard navigation move selection smoothly.
        assert!(panel.on_wheel(-3.0));
        assert_eq!(panel.selected, 1);
        assert!(matches!(panel.on_key(VK_PRIOR.0), PanelAction::Redraw));
        assert_eq!(panel.selected, 0);
        assert!(matches!(panel.on_key(VK_NEXT.0), PanelAction::Redraw));
        assert_eq!(panel.selected, panel.results.len() - 1);

        // Typing a quick timer command ("5m tea") immediately elevates StartTimer to row 0.
        for ch in "5m tea".chars() {
            assert!(panel.on_char(ch));
        }
        assert_eq!(panel.selected, 0);
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::SpotlightAction(SpotlightAction::StartTimer {
                duration_ms: 300_000,
                ref label
            })) if label == "tea"
        ));
    }

    #[test]
    fn live_agenda_timer_panel_supports_presets_pause_add_remove_events_and_zero_idle() {
        let mut cal = CalendarData::default();
        let now = Date::new(2026, 12, 13).at(10, 0);
        let now_ms = 5_000_000;
        let event_id = cal.create_quick_event(
            "Design Sync".into(),
            now.date.at(10, 30),
            45,
            Language::EnUs,
        );
        let mut panel = LiveAgendaTimerPanel::new(
            cal,
            Runtime::default(),
            now,
            now_ms,
            Language::EnUs,
            true,
            false,
        );
        // Idle when no timer runs -> 0% GPU/CPU.
        assert_eq!(panel.wants_timer_ms(), None);
        let (away, _) = drawn_with_pointer(&mut panel, None);

        // Press-and-release 5m preset starts a live timer.
        let preset5 = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::Preset(5))
            .unwrap()
            .0;
        let (hovered, _) = drawn_with_pointer(&mut panel, Some((preset5.cx(), preset5.cy())));
        assert!(hovered != away, "hover over quick preset must be visible");

        // Release outside cancels without starting a timer.
        assert!(matches!(
            panel.on_click(preset5.cx(), preset5.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(panel.on_release(1.0, 1.0), PanelAction::Redraw));
        assert!(panel.timers.is_empty());

        // Press & release inside starts a 5m timer -> wants_timer_ms becomes Some.
        assert!(matches!(
            panel.on_click(preset5.cx(), preset5.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(preset5.cx(), preset5.cy()),
            PanelAction::Redraw
        ));
        assert_eq!(panel.timers.len(), 1);
        let timer_id = panel.timers[0].id;
        assert!(panel.wants_timer_ms().is_some());

        // Redraw to pick up timer control hit boxes, then +1m, Pause (returns to 0% idle), Remove.
        let _ = drawn_with_pointer(&mut panel, None);
        let add_btn = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::TimerAddMin(timer_id))
            .unwrap()
            .0;
        assert!(matches!(
            panel.on_click(add_btn.cx(), add_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(add_btn.cx(), add_btn.cy()),
            PanelAction::Redraw
        ));
        assert_eq!(panel.timers[0].remaining_ms, 360_000);

        let tog_btn = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::TimerToggle(timer_id))
            .unwrap()
            .0;
        assert!(matches!(
            panel.on_click(tog_btn.cx(), tog_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(tog_btn.cx(), tog_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(panel.timers[0].is_paused());
        assert_eq!(
            panel.wants_timer_ms(),
            None,
            "paused timer must stay 0% idle"
        );

        let rm_btn = panel
            .hits
            .iter()
            .find(|(_, h)| *h == LiveHit::TimerRemove(timer_id))
            .unwrap()
            .0;
        assert!(matches!(
            panel.on_click(rm_btn.cx(), rm_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(matches!(
            panel.on_release(rm_btn.cx(), rm_btn.cy()),
            PanelAction::Redraw
        ));
        assert!(panel.timers.is_empty());

        // Keyboard focus reaches the upcoming event row and Enter opens it in Calendar.
        panel.focused = Some(LiveHit::Event(event_id, now.date));
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarEvent { event_id: id, .. }
            )) if id == event_id
        ));
    }

    #[test]
    fn welcome_panel_renders_supports_keyboard_and_clicks_at_zero_idle() {
        let mut panel = WelcomePanel {
            lang: Language::PtBr,
            spotlight_hotkey: "Alt + Espaço".to_string(),
            open_settings_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
            start_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
            focus_idx: 0,
            outcome: WelcomeOutcome::Dismissed,
        };
        assert!(!panel.is_animating());
        assert_eq!(panel.wants_timer_ms(), None);

        let (pixels, _) = drawn_with_pointer(&mut panel, None);
        assert!(pixels.iter().any(|&p| p != 0));
        assert!(panel.open_settings_btn.w > 80.0 && panel.start_btn.w > 80.0);

        // Tab switches focus to Open Settings, Enter activates it.
        assert!(matches!(panel.on_key(VK_TAB.0), PanelAction::Redraw));
        assert_eq!(panel.focus_idx, 1);
        assert!(matches!(
            panel.on_key(VK_RETURN.0),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert_eq!(panel.outcome, WelcomeOutcome::OpenSettings);

        // Clicking Get Started dismisses cleanly.
        assert!(matches!(
            panel.on_click(panel.start_btn.cx(), panel.start_btn.cy()),
            PanelAction::Close(PanelOutcome::Closed)
        ));
        assert_eq!(panel.outcome, WelcomeOutcome::Dismissed);
    }
}

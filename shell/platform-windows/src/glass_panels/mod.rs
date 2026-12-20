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
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, RectF, compute_menu_origin};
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
    park_foreground_for_next_popup, primary_refresh_period, show_glass_menu,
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

#[path = "../page_turn.rs"]
mod page_turn;
#[path = "../stack_panel.rs"]
mod stack_panel;
pub use stack_panel::show_stack_panel;

#[path = "../launcher_panel.rs"]
mod launcher_panel;
#[path = "../control_center/mod.rs"]
mod control_center;
use control_center::ControlCenterPanel;
pub use control_center::show_control_center_panel;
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

    /// Standard macOS outer accent focus ring around an interactive button or row.
    fn draw_focus_ring(&mut self, r: UiRect, radius: f32) {
        let s = self.scale;
        let pad = 1.5 * s;
        let outer = UiRect::new(r.x - pad, r.y - pad, r.w + pad * 2.0, r.h + pad * 2.0);
        self.stroke_rounded_rect(outer, radius + pad, 2.0 * s, self.accent_rgb(), 0.90);
    }

    /// Thin macOS overlay scrollbar pill matching `mako_ui::widgets::scrollbar` thumb geometry.
    fn draw_overlay_scrollbar(
        &mut self,
        viewport: UiRect,
        scroll: f32,
        max_scroll: f32,
        alpha: f32,
    ) {
        if alpha <= 0.01 {
            return;
        }
        let vp = mako_ui::RectF::new(viewport.x, viewport.y, viewport.w, viewport.h);
        if let Some(thumb) = mako_ui::widgets::scrollbar::overlay_scrollbar_thumb(
            vp,
            scroll,
            max_scroll,
            false,
            self.scale,
        ) {
            let r = UiRect::new(thumb.x, thumb.y, thumb.width, thumb.height);
            self.fill_rounded_rect(r, r.w * 0.5, self.muted_rgb(), 0.50 * alpha.clamp(0.0, 1.0));
        }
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

    /// A title over a secondary line, centered as a pair in `r`. Light text's second line is the
    /// title's white a little fainter, as macOS 27's Control Center has it (near white over the
    /// glass, not grey).
    fn draw_two_lines(&mut self, r: UiRect, title: &str, sub: &str) {
        let s = self.scale;
        let (sub_rgb, sub_alpha) = if self.dark {
            (self.text_rgb(), 0.92)
        } else {
            (self.muted_rgb(), 1.0)
        };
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
            sub_rgb,
            sub_alpha,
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
    /// Called after the user selects an item from a `PanelAction::ContextMenu` popup.
    fn on_context_menu(&mut self, _id: u32) -> PanelAction {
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
    /// Open a shared Liquid Glass context menu at card-local `(x, y)` outside `DispatchMessageW`,
    /// keeping the panel open while the menu runs and delivering any picked ID to `on_context_menu`.
    ContextMenu {
        x: f32,
        y: f32,
        entries: Vec<GlassMenuEntry>,
    },
}

/// Builds a standard enabled `GlassMenuEntry::Item` for panel context menus.
pub(super) fn menu_item(
    id: u32,
    label: &str,
    icon: GlassMenuIcon,
    destructive: bool,
) -> GlassMenuEntry {
    GlassMenuEntry::Item {
        id,
        label: label.to_string(),
        icon,
        shortcut_text: None,
        checked: false,
        destructive,
        enabled: true,
    }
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
    /// Deferred context menu requested by a panel controller, shown outside `DispatchMessageW`.
    pending_context_menu: Option<(f32, f32, Vec<GlassMenuEntry>)>,
    /// True while a child `glass_menu` popup is open so focus loss does not dismiss the panel.
    context_menu_open: bool,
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
        self.ink = GlassInk::of_reach(&self.theme, reach_of(&*self.controller));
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

    fn apply_action(&mut self, action: PanelAction) {
        match action {
            PanelAction::None => {}
            PanelAction::Redraw => self.redraw(),
            PanelAction::SetTheme(mode) => self.set_theme(mode),
            PanelAction::Close(outcome) => {
                self.outcome = outcome;
                self.done.store(true, Ordering::Release);
            }
            PanelAction::ContextMenu { x, y, entries } => {
                if !entries.is_empty() {
                    self.pending_context_menu = Some((x, y, entries));
                }
            }
        }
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
            let action = rt.controller.on_click(lx, ly);
            rt.apply_action(action);
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if rt.dragging {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let lx = x - rt.cap_x;
                let ly = y - rt.cap_y;
                rt.dragging = false;
                let action = rt.controller.on_release(lx, ly);
                rt.controller.on_drag_end();
                match action {
                    PanelAction::None => rt.redraw(),
                    other => rt.apply_action(other),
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
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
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
            let action = rt.controller.on_right_click(lx, ly);
            rt.apply_action(action);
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
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
                return LRESULT(0);
            }
            // Let system keys (Alt+F4, Alt+Space) keep their OS defaults.
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_BROWSER_BACK.0 || vk == VK_BROWSER_FORWARD.0 {
                let delta = if vk == VK_BROWSER_BACK.0 { -1 } else { 1 };
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
                return LRESULT(0);
            }
            let ctrl_down = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
            if ctrl_down && (vk == VK_OEM_4.0 || vk == VK_OEM_6.0) {
                let delta = if vk == VK_OEM_4.0 { -1 } else { 1 };
                let action = rt.controller.on_navigate_history(delta);
                rt.apply_action(action);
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
                    other => rt.apply_action(other),
                }
                return LRESULT(0);
            }
            let action = rt.controller.on_key(vk);
            rt.apply_action(action);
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
                && !rt.context_menu_open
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
            if msg == WM_CLOSE
                || (!rt.context_menu_open && rt.opened_at.elapsed() >= Duration::from_millis(80))
            {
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
        if open_done.is_some() && unsafe { (*rt_ptr).pending_context_menu.is_some() } {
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

    // Control Center's text is light from its first frame, not after a look behind.
    let first_ink = GlassInk::of_reach(theme, reach_of(&*controller));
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
        ink: first_ink,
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
        pending_context_menu: None,
        context_menu_open: false,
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
        // Run any deferred context menu outside `DispatchMessageW` so the panel window stays
        // alive and re-entrancy into `panel_wnd_proc` cannot occur.
        if let Some((lx, ly, entries)) = unsafe { (*rt_ptr).pending_context_menu.take() } {
            let menu_theme = unsafe {
                let rt = &mut *rt_ptr;
                rt.context_menu_open = true;
                rt.theme.clone()
            };
            let menu_anchor = (
                cap_screen_x + lx.round() as i32,
                cap_screen_y + ly.round() as i32,
            );
            let menu_backdrop = GlassBackdropContext {
                dcomp_ctx: backdrop.dcomp_ctx,
                capture_source: backdrop.capture_source,
                host_backdrop: backdrop.host_backdrop,
                liquid_droplet: false,
                dock_material: false,
                hands_back_foreground: false,
                instant_open: false,
            };
            let picked = show_glass_menu(
                menu_anchor,
                monitor_rect,
                AnchorPlacement::BelowLeft,
                &menu_theme,
                dpi_scale,
                &entries,
                menu_backdrop,
            );
            unsafe {
                let rt = &mut *rt_ptr;
                rt.context_menu_open = false;
                if let Some(id) = picked {
                    let action = rt.controller.on_context_menu(id);
                    rt.apply_action(action);
                }
                if !done.load(Ordering::Acquire) {
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(Some(hwnd));
                    rt.redraw();
                }
            }
            continue;
        }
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


mod agenda;
mod battery;
mod clock;
mod dialogs;
mod network;
mod now_playing;
mod spotlight;
mod tray;

#[cfg(test)]
mod tests;

pub use agenda::show_live_agenda_timer_panel;
pub use battery::show_battery_panel;
pub use clock::show_clock_calendar_panel;
pub use dialogs::{
    WelcomeOutcome, show_about_mako_dialog, show_confirm_dialog, show_force_quit_dialog,
    show_info_card_dialog, show_welcome_dialog,
};
pub use network::show_network_panel;
pub use now_playing::show_now_playing_panel;
pub use spotlight::show_spotlight_search;
use spotlight::{current_ui_modifiers, draw_result_badge, rgb_from_u32, spotlight_now_snapshot};
pub use tray::show_tray_panel;

// ===========================================================================
// 3. Control Center (`control_center/`), and the springs and shapes it shares with the
//    other panels that pour out of the top bar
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



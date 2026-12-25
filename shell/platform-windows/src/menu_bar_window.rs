//! Multi-monitor Win32 + DirectComposition / D3D11 top menu bar window host.
//!
//! Optimizations & reliability:
//! - Registers an official Win32 `ABE_TOP` AppBar (`TopBarAppBarGuard`) per monitor so maximized
//!   windows natively dock directly beneath the top menu bar without ever sliding underneath.
//! - GPU-driven adaptive ink tinting (`white <-> dark`) and white-ink micro-drop-shadow in
//!   `menu_bar_glass.hlsl`: ZERO CPU rasterization or texture uploads during hover, frost, or
//!   adaptive ink transitions!
//! - Reusable persistent scratch GDI DIB in `BarFontSet` (zero `CreateDIBSection` churn).
//! - Double-buffered async luminance staging (`D3D11_MAP_FLAG_DO_NOT_WAIT`) throttled to 250 ms
//!   so live desktop frames NEVER stall the D3D11 pipeline.
//! - Skips swapchain presents on `WM_APP_LIVE_FRAME` when `frost_mix == 0` (transparent desktop).
//! - `step_and_present` skips completely idle bars (0 GPU/CPU work while Dock animates).

use std::ffi::c_void;
use std::mem::size_of;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_core::app_menus::bar_menus;
use shell_core::calendar::{
    CalendarData, Date, DateTime, MenuBarLiveKind, MenuBarLivePill, Runtime, TimeOfDay,
    compute_menu_bar_live_pill, next_timer_tick_ms,
};
use shell_core::{
    ActiveAppInfo, BatteryStatus, DockTheme, DockThemeMode, Language, MenuBarConfig, MenuBarLook,
    MenuBarShape, MenuBarStyle, MenuBarTone, NetworkStatus, NowPlayingPill, ScreenRect, TopBarItemId, TopBarMenuKind, TopBarSystemItem, TrayIconEntry,
    WindowId, WindowInfo, format_menu_bar_clock,
};
use shell_ui::{
    BackdropLuma, BarVeil, MenuBarLayout, MenuBarUiState, RectF, menu_bar_plate, menu_bar_strip_dip,
};
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{COLORREF, E_FAIL, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BOX,
    D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT,
    D3D11_MAP_READ, D3D11_RENDER_TARGET_BLEND_DESC, ID3D11BlendState, ID3D11ShaderResourceView,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIEWPORT, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, HGDIOBJ, ReleaseDC, SelectObject, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::ABN_POSCHANGED;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, HWND_TOP, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, PostMessageW,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOWPOS, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WM_WINDOWPOSCHANGING, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, s, w};

use mako_ui::letter_curve;
use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{
    CROP_SLOTS, CaptureFrame, CapturePace, CaptureSource, CropLock, DockCapture,
};
use crate::dock_edge::full_screen_window;
use crate::dock_glass::{Program, RenderCrop, Texture, compile_source, dock_tint};
use crate::dpi::MonitorEntry;
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_icons::{
    blend_over, blit_tray_pin_icon, draw_battery_icon, draw_control_center_icon,
    draw_live_event_icon, draw_live_timer_icon, draw_mako_eyes, EYES_TALL, draw_network_icon,
    draw_now_playing_icon, draw_search_icon, draw_tray_icon, plot_ink_pixel, premul_argb,
    sd_rounded_box,
};
use crate::glass_blur::{Backdrop, GlassBlur};
use crate::glass_menu::gpu::{GlassPane, PaneDesktop, PaneLook};
use crate::gpu::Gpu;
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::{LocalClockNow, MonitorWindowContext, resolve_active_apps};
use crate::taskbar::{TopBarAppBarGuard, WM_APP_TOPBAR_APPBAR};
use crate::tracker::to_wide_null;
use crate::ui_text::{self, Align, TextStyle};
use crate::window::DwmVsyncPacer;

const WM_MOUSELEAVE: u32 = 0x02A3;
const LUMA_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// How soon a crop the capture had is asked for again, and a frame let go is shown: the soonest a
/// timer comes.
const RETRY_INTERVAL: Duration = Duration::from_millis(10);
/// The bar window's timer for a crop still to be copied, or a luminance to be asked for or read.
const LOOK_AGAIN_TIMER: usize = 1;

/// Has the bar `hwnd` look at what is behind it again, and show what it has yet to.
fn look_again(hwnd: HWND, soon: Duration) {
    // SAFETY: A timer on this thread's own window, the same one each time.
    unsafe { SetTimer(Some(hwnd), LOOK_AGAIN_TIMER, soon.as_millis() as u32, None) };
}

/// Custom message posted from a top menu bar HWND to the primary Dock HWND on bar interaction.
pub const WM_APP_MENUBAR_EVENT: u32 = 0x8000 + 40;

/// Packed event kind sent via `WPARAM` on `WM_APP_MENUBAR_EVENT`.
pub const MENUBAR_EV_MOVE: usize = 1;
pub const MENUBAR_EV_LEAVE: usize = 2;
pub const MENUBAR_EV_CLICK: usize = 3;
pub const MENUBAR_EV_LIVE_FRAME: usize = 4;
pub const MENUBAR_EV_APPBAR_POSCHANGED: usize = 5;
pub const MENUBAR_EV_TICK: usize = 6;
pub const MENUBAR_EV_RIGHT_CLICK: usize = 7;

/// A single screen-space interactive target on the top menu bar used for seamless menu scrubbing.
#[derive(Debug, Clone, Copy)]
pub struct BarScrubTarget {
    pub item_id: TopBarItemId,
    pub screen_rect: ScreenRect,
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default, PartialEq)]
struct MenuBarShaderConstants {
    canvas: [f32; 4],
    pill: [f32; 4],
    pill_fx: [f32; 4],
    crop: [f32; 4],
    sampling: [f32; 4],
    /// Blur, opacity and saturation (`menu_bar_glass.hlsl`).
    material: [f32; 4],
    /// The bar's colour.
    tint: [f32; 4],
    plate: [f32; 4],
    plate_fx: [f32; 4],
}

/// The theme the bar is drawn in: the Dock's, but for what its own look has otherwise.
fn bar_theme(theme: &DockTheme, look: &MenuBarLook) -> DockTheme {
    let mode = match look.tone {
        MenuBarTone::Mako => theme.mode,
        MenuBarTone::Light => DockThemeMode::Light,
        MenuBarTone::Dark => DockThemeMode::Dark,
    };
    let tint_color = look.tint.unwrap_or(theme.glass.tint_color);
    if mode == theme.mode && tint_color == theme.glass.tint_color {
        return theme.clone();
    }
    let mut own = theme.clone();
    own.glass.tint_color = tint_color;
    own.with_mode(mode)
}

impl MenuBarShaderConstants {
    /// What a frosted bar is made of, in its `theme`: its blur goes with the Dock's, and its colour
    /// and saturation are the glass settings'.
    fn frost(theme: &DockTheme, look: &MenuBarLook) -> ([f32; 4], [f32; 4]) {
        let [r, g, b, _] = MenuPalette::for_dock_theme(theme).tint;
        (
            [
                (theme.soft_dips() * 2.4 * look.blur_scale()).min(24.0),
                look.opacity(),
                theme.glass.saturation_boost,
                0.0,
            ],
            [r, g, b, 0.0],
        )
    }

    /// What the bar draws under its text, for the ink to be told by: over the desktop when it is
    /// `captured`, plain otherwise.
    fn veil(theme: &DockTheme, look: &MenuBarLook, captured: bool) -> BarVeil {
        let luma = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if look.style == MenuBarStyle::LiquidGlass {
            let [r, g, b, much] = dock_tint(theme);
            let colour = luma([r, g, b]);
            if !captured {
                return BarVeil { opacity: theme.flat_glass_opacity(), tint: 1.0, luma: colour };
            }
            // `menu_glass.hlsl`'s `glass_face`, as it turns black and white.
            let tone = look.glass_tone(theme.tint_level);
            let dark = theme.mode.is_dark();
            let own = if dark { 0.055 } else { 0.12 };
            let part = (tone / own).min(1.0);
            let over = ((tone - own) / (1.0 - own)).clamp(0.0, 1.0);
            let face = |c: f32| {
                let (face, over) = if dark {
                    let face = (c * (1.0 - 0.25 * c) * 0.87 + 0.05 * colour / 0.055) * 0.98;
                    (face, over.max(much))
                } else {
                    ((c * 0.75 + 0.15) * (0.45 + 0.55 * colour / 0.97), over)
                };
                let seen = c + (face - c) * part;
                seen + (colour - seen) * over
            };
            let (black, white) = (face(0.0), face(1.0));
            let tint = (1.0 - (white - black)).clamp(0.0, 1.0);
            let luma = if tint > 0.001 { black / tint } else { 0.0 };
            return BarVeil { opacity: 1.0, tint, luma };
        }
        let (_, [r, g, b, _]) = Self::frost(theme, look);
        let luma = luma([r, g, b]);
        let opacity = look.opacity();
        if captured {
            BarVeil { opacity: 1.0, tint: opacity, luma }
        } else {
            BarVeil { opacity: 0.35 + 0.65 * opacity, tint: 1.0, luma }
        }
    }
}

static BAR_SHADERS: OnceLock<Result<(ID3DBlob, ID3DBlob, ID3DBlob)>> = OnceLock::new();

fn bar_shaders() -> Result<&'static (ID3DBlob, ID3DBlob, ID3DBlob)> {
    BAR_SHADERS
        .get_or_init(|| {
            let src = include_str!("menu_bar_glass.hlsl");
            let vs = compile_source(
                src,
                s!("menu_bar_glass.hlsl"),
                s!("menubar_vertex"),
                s!("vs_4_0"),
            )?;
            let ps = compile_source(
                src,
                s!("menu_bar_glass.hlsl"),
                s!("menubar_pixel"),
                s!("ps_4_0"),
            )?;
            let ps_luma = compile_source(
                src,
                s!("menu_bar_glass.hlsl"),
                s!("menubar_luma_sample"),
                s!("ps_4_0"),
            )?;
            Ok((vs, ps, ps_luma))
        })
        .as_ref()
        .map_err(|e| Error::new(e.code(), e.message()))
}

struct BarCrop {
    texture: Texture,
    size: (u32, u32),
    region: ScreenRect,
    rotation: u32,
}

struct GpuMenuBarPresenter {
    capture: Option<DockCapture>,
    device: ID3D11Device,
    gpu: Gpu,
    /// `None` only while the surface is given another size.
    target: Option<ID3D11RenderTargetView>,
    surface: DCompWindowSurface,
    program: Program,
    /// The Dock's glass under the bar, once it has had any.
    glass: Option<GlassPane>,
    /// Puts the bar over it.
    over: ID3D11BlendState,
    /// What is behind, blurred far, once it has had to be.
    blur: Option<GlassBlur>,
    /// Goes up with every new backdrop.
    backdrops: u32,
    luma_program: Program,
    luma_rt: ID3D11Texture2D,
    luma_rtv: ID3D11RenderTargetView,
    /// Double-buffered staging textures for zero-stall async `D3D11_MAP_FLAG_DO_NOT_WAIT` readback.
    luma_staging: [ID3D11Texture2D; 2],
    luma_pending: [bool; 2],
    luma_write_idx: usize,
    last_luma_dispatch: Option<Instant>,
    /// What is behind the bar changed since its luminance was last asked for.
    luma_stale: bool,
    overlay: Texture,
    /// One per capture buffer (`CROP_SLOTS`): a frame names the buffer it arrived in.
    crops: [Option<RenderCrop>; CROP_SLOTS],
    /// The capture had the crop of the last frame: it is still to be copied.
    retry_crop: bool,
    /// The last frame was let go, the graphics card being busy: it is to be shown yet.
    unshown: bool,
    backdrop: Option<BarCrop>,
    rect: ScreenRect,
    uploaded: Option<MenuBarShaderConstants>,
    last_luma: Option<BackdropLuma>,
}

fn render_target(
    device: &ID3D11Device,
    surface: &DCompWindowSurface,
) -> Result<ID3D11RenderTargetView> {
    let mut target = None;
    // SAFETY: A view of the surface's own buffer.
    unsafe { device.CreateRenderTargetView(&surface.backbuffer()?, None, Some(&mut target))? };
    target.ok_or(E_FAIL.into())
}

impl GpuMenuBarPresenter {
    fn new(
        ctx: &DCompContext,
        hwnd: HWND,
        rect: ScreenRect,
    ) -> Result<Self> {
        let size = (rect.width.max(1) as u32, rect.height.max(1) as u32);
        let device = ctx.device();
        let (vs, ps, ps_luma) = bar_shaders()?;
        let program =
            Program::from_shaders(device, vs, ps, size_of::<MenuBarShaderConstants>() as u32)?;
        let luma_program =
            Program::from_shaders(device, vs, ps_luma, size_of::<MenuBarShaderConstants>() as u32)?;
        let overlay = Texture::new(device, size)?;
        let mut over = None;
        let mut blend = D3D11_BLEND_DESC::default();
        blend.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        // SAFETY: A valid description; the state is kept with the device's other resources.
        unsafe { device.CreateBlendState(&blend, Some(&mut over))? };
        let over = over.ok_or(E_FAIL)?;
        let surface = ctx
            .create_surface(hwnd, size.0, size.1, false)
            .ok_or(E_FAIL)?;
        let target = Some(render_target(device, &surface)?);

        let mut luma_rt = None;
        let mut luma_rtv = None;
        let mut staging0 = None;
        let mut staging1 = None;
        unsafe {
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: 16,
                    Height: 1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: windows::Win32::Graphics::Direct3D11::D3D11_BIND_RENDER_TARGET.0
                        as u32,
                    ..Default::default()
                },
                None,
                Some(&mut luma_rt),
            )?;
            let luma_rt_tex = luma_rt.clone().ok_or(E_FAIL)?;
            device.CreateRenderTargetView(&luma_rt_tex, None, Some(&mut luma_rtv))?;
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: 16,
                Height: 1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..Default::default()
            };
            device.CreateTexture2D(&staging_desc, None, Some(&mut staging0))?;
            device.CreateTexture2D(&staging_desc, None, Some(&mut staging1))?;
        }

        Ok(Self {
            capture: None,
            device: device.clone(),
            gpu: ctx.gpu().clone(),
            target,
            surface,
            program,
            glass: None,
            over,
            blur: None,
            backdrops: 0,
            luma_program,
            luma_rt: luma_rt.ok_or(E_FAIL)?,
            luma_rtv: luma_rtv.ok_or(E_FAIL)?,
            luma_staging: [staging0.ok_or(E_FAIL)?, staging1.ok_or(E_FAIL)?],
            luma_pending: [false, false],
            luma_write_idx: 0,
            last_luma_dispatch: None,
            luma_stale: false,
            overlay,
            crops: std::array::from_fn(|_| None),
            retry_crop: false,
            unshown: false,
            backdrop: None,
            rect,
            uploaded: None,
            last_luma: None,
        })
    }

    /// Draws on a window that is now at `rect`. What is known of the desktop stays, so nothing
    /// blinks: more of it is asked for, where there is more to see.
    fn resize(&mut self, rect: ScreenRect) -> Result<()> {
        let size = (rect.width.max(1) as u32, rect.height.max(1) as u32);
        // The surface's buffers are only let go of once nothing points to them.
        self.target = None;
        // A turn begins with nothing bound.
        // SAFETY: This thread's turn.
        unsafe { self.gpu.turn().Flush() };
        if !self.surface.resize_if_needed(size.0, size.1) {
            return Err(E_FAIL.into());
        }
        self.target = Some(render_target(&self.device, &self.surface)?);
        self.overlay = Texture::new(&self.device, size)?;
        self.rect = rect;
        if let Some(capture) = &self.capture {
            capture.request(rect, size);
        }
        Ok(())
    }

    /// Follows the desktop through `source` from now on. What is drawn stays until its first
    /// frame comes.
    fn set_capture(&mut self, hwnd: HWND, source: &CaptureSource) {
        let Some(capture) = source.subscribe(hwnd) else {
            return;
        };
        // SAFETY: `hwnd` is this presenter's own window.
        unsafe {
            if source.uses_dwm_visual() {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
                set_excluded_from_live_preview(hwnd, true);
            } else {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
        }
        capture.request(
            self.rect,
            (
                self.rect.width.max(1) as u32,
                self.rect.height.max(1) as u32,
            ),
        );
        self.crops = std::array::from_fn(|_| None);
        self.capture = Some(capture);
    }

    fn pull_live_backdrop(&mut self) -> bool {
        let cap = self.capture.take();
        let copied = cap
            .as_ref()
            .and_then(|c| c.with_frame(!self.retry_crop, |frame| frame.map(|f| self.copy_crop(f))))
            .flatten()
            .and_then(Result::ok);
        self.capture = cap;
        self.retry_crop = copied == Some(false);
        copied.unwrap_or(false)
    }

    fn copy_crop(&mut self, frame: &CaptureFrame) -> Result<bool> {
        let slot = &mut self.crops[frame.slot];
        if slot
            .as_ref()
            .is_none_or(|c| !Arc::ptr_eq(&c.shared, &frame.crop))
        {
            *slot = Some(RenderCrop::open(&self.device, &frame.crop)?);
        }
        let source = slot.as_ref().ok_or(E_FAIL)?;
        let size = frame.crop.size;
        if self.backdrop.as_ref().is_none_or(|b| b.size != size) {
            self.backdrop = Some(BarCrop {
                texture: Texture::new(&self.device, size)?,
                size,
                region: ScreenRect::default(),
                rotation: 0,
            });
        }
        let backdrop = self.backdrop.as_mut().ok_or(E_FAIL)?;
        let Some(_lock) = CropLock::acquire(&source.mutex)? else {
            return Ok(false);
        };
        let (w, h) = (frame.region.width as u32, frame.region.height as u32);
        let (w, h) = if frame.rotation % 2 == 1 { (h, w) } else { (w, h) };
        let region = D3D11_BOX {
            right: w,
            bottom: h,
            back: 1,
            ..Default::default()
        };
        unsafe {
            let src = source.view.GetResource()?;
            self.gpu.turn().CopySubresourceRegion(
                &backdrop.texture.texture,
                0,
                0,
                0,
                0,
                &src,
                0,
                Some(&region),
            );
        }
        backdrop.region = frame.region;
        backdrop.rotation = frame.rotation;
        self.backdrops = self.backdrops.wrapping_add(1);
        Ok(true)
    }

    /// Non-blocking double-buffered async luminance sampler (throttled to 4 Hz, ZERO GPU stall).
    fn poll_luminance(&mut self) -> Option<BackdropLuma> {
        if !self.luma_unfinished() {
            return self.last_luma;
        }
        let turn = self.gpu.turn();
        let read_idx = 1 - self.luma_write_idx;
        if self.luma_pending[read_idx] {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // `DO_NOT_WAIT` guarantees we NEVER block the UI thread waiting on the GPU!
            let rc = unsafe {
                turn.Map(
                    &self.luma_staging[read_idx],
                    0,
                    D3D11_MAP_READ,
                    D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                    Some(&mut mapped),
                )
            };
            if rc.is_ok() {
                let mut samples = [0.0f32; 32];
                unsafe {
                    let ptr = mapped.pData.cast::<[f32; 4]>();
                    for i in 0..16 {
                        let px = *ptr.add(i);
                        samples[i * 2] = px[0];
                        samples[i * 2 + 1] = px[1];
                    }
                    turn.Unmap(&self.luma_staging[read_idx], 0);
                }
                self.luma_pending[read_idx] = false;
                samples.sort_by(|a, b| a.total_cmp(b));
                // A fifth of the bar may be darker or lighter than what its ink is chosen for.
                self.last_luma = Some(BackdropLuma {
                    darker: samples[6],
                    lighter: samples[25],
                });
            }
        }

        // Dispatch a new async GPU sample at most once every 250 ms.
        let due = self.luma_stale
            && self
                .last_luma_dispatch
                .is_none_or(|t| t.elapsed() >= LUMA_POLL_INTERVAL);
        if due
            && !self.luma_pending.contains(&true)
            && let Some(crop) = self.backdrop.as_ref().filter(|c| !c.region.is_empty())
        {
            let constants = MenuBarShaderConstants {
                crop: [
                    (crop.region.x - self.rect.x) as f32,
                    (crop.region.y - self.rect.y) as f32,
                    crop.region.width as f32,
                    crop.region.height as f32,
                ],
                sampling: [
                    1.0 / crop.size.0 as f32,
                    1.0 / crop.size.1 as f32,
                    crop.rotation as f32,
                    1.0,
                ],
                ..Default::default()
            };
            unsafe {
                turn.UpdateSubresource(
                    &self.luma_program.constants,
                    0,
                    None,
                    (&raw const constants).cast(),
                    0,
                    0,
                );
                turn.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    Width: 16.0,
                    Height: 1.0,
                    MaxDepth: 1.0,
                    ..Default::default()
                }]));
                turn.OMSetRenderTargets(Some(&[Some(self.luma_rtv.clone())]), None);
                turn.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                turn.VSSetShader(&self.luma_program.vertex, None);
                turn.PSSetShader(&self.luma_program.pixel, None);
                turn.PSSetConstantBuffers(0, Some(&[Some(self.luma_program.constants.clone())]));
                turn.PSSetSamplers(0, Some(&[Some(self.luma_program.sampler.clone())]));
                turn.PSSetShaderResources(0, Some(&[Some(crop.texture.view.clone())]));
                turn.Draw(3, 0);
                turn.PSSetShaderResources(0, Some(&[None]));
                turn.OMSetRenderTargets(None, None);
                turn.CopyResource(&self.luma_staging[self.luma_write_idx], &self.luma_rt);
                // A clear bar presents nothing that would send it on.
                turn.Flush();
            }
            self.luma_pending[self.luma_write_idx] = true;
            self.luma_write_idx = 1 - self.luma_write_idx;
            self.last_luma_dispatch = Some(Instant::now());
            self.luma_stale = false;
        }

        self.last_luma
    }

    /// Whether a luminance is still to be asked for, or to be read.
    fn luma_unfinished(&self) -> bool {
        self.luma_stale || self.luma_pending.contains(&true)
    }

    /// What is behind, blurred `dips` far, and its scale (`GlassBlur`): `None` when the few taps
    /// the shaders take themselves are enough for that, or nothing of it is seen.
    fn wide_blur(
        &mut self,
        dips: f32,
        scale: f32,
        shown: f32,
        context: &ID3D11DeviceContext,
    ) -> Option<(ID3D11ShaderResourceView, [f32; 2])> {
        let crop = self.backdrop.as_ref().filter(|crop| !crop.region.is_empty())?;
        if shown <= 0.002 || DockTheme::frost_of(dips) <= 0.0 {
            return None;
        }
        if self.blur.as_ref().is_none_or(|blur| !blur.fits(crop.size)) {
            self.blur = GlassBlur::new(&self.device, crop.size).ok();
        }
        let blur = self.blur.as_mut()?;
        let (w, h) = (crop.region.width as u32, crop.region.height as u32);
        let backdrop = Backdrop {
            view: &crop.texture.view,
            size: crop.size,
            used: if crop.rotation % 2 == 1 { (h, w) } else { (w, h) },
            turn: self.backdrops,
        };
        Some((blur.of(context, &backdrop, dips * scale), blur.scale()))
    }

    fn present(
        &mut self,
        fg_pixels: Option<&[u32]>,
        mut constants: MenuBarShaderConstants,
        glass: Option<PaneLook<'_>>,
    ) -> Result<bool> {
        let target = self.target.clone().ok_or(E_FAIL)?;
        // All of the frame is one turn, its present too.
        let gpu = self.gpu.clone();
        let turn = gpu.turn();
        if let Some(pixels) = fg_pixels {
            unsafe {
                turn.UpdateSubresource(
                    &self.overlay.texture,
                    0,
                    None,
                    pixels.as_ptr().cast(),
                    self.rect.width as u32 * 4,
                    0,
                );
            }
        }
        if let Some(crop) = self.backdrop.as_ref().filter(|c| !c.region.is_empty()) {
            constants.crop = [
                (crop.region.x - self.rect.x) as f32,
                (crop.region.y - self.rect.y) as f32,
                crop.region.width as f32,
                crop.region.height as f32,
            ];
            constants.sampling = [
                1.0 / crop.size.0 as f32,
                1.0 / crop.size.1 as f32,
                crop.rotation as f32,
                1.0,
            ];
        } else {
            constants.sampling[3] = 0.0;
        }
        if glass.is_some() && self.glass.is_none() {
            self.glass = GlassPane::new(&self.device).ok();
        }
        let scale = constants.canvas[2];
        let dips = glass.as_ref().map_or(constants.material[0], PaneLook::blur_dips);
        let wide = self.wide_blur(dips, scale, constants.canvas[3], &turn);
        if let Some((_, [x, y])) = &wide {
            constants.material[3] = DockTheme::frost_of(dips);
            constants.plate_fx[2] = *x;
            constants.plate_fx[3] = *y;
        }
        let pane = self.glass.as_mut().zip(glass);
        constants.plate_fx[1] = f32::from(u8::from(pane.is_some()));
        let under = pane.is_some();

        unsafe {
            if self.uploaded != Some(constants) {
                turn.UpdateSubresource(
                    &self.program.constants,
                    0,
                    None,
                    (&raw const constants).cast(),
                    0,
                    0,
                );
                self.uploaded = Some(constants);
            }
            turn.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.rect.width as f32,
                Height: self.rect.height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            if let Some((pane, look)) = pane {
                let seen = self.backdrop.as_ref().filter(|_| constants.sampling[3] > 0.5);
                let seen = seen.map(|behind| PaneDesktop {
                    view: &behind.texture.view,
                    crop: constants.crop,
                    sampling: constants.sampling,
                    wide: wide.as_ref().map(|(view, scale)| (view, *scale)),
                });
                pane.draw(&turn, &target, look, seen);
                turn.OMSetBlendState(&self.over, None, u32::MAX);
            }
            turn.OMSetRenderTargets(Some(&[Some(target)]), None);
            turn.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            turn.VSSetShader(&self.program.vertex, None);
            turn.PSSetShader(&self.program.pixel, None);
            turn.PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            turn.PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
            turn.PSSetShaderResources(
                0,
                Some(&[
                    self.backdrop.as_ref().map(|c| c.texture.view.clone()),
                    Some(self.overlay.view.clone()),
                    wide.map(|(view, _)| view),
                ]),
            );
            turn.Draw(3, 0);
            turn.PSSetShaderResources(0, Some(&[None, None, None]));
            if under {
                turn.OMSetBlendState(None, None, u32::MAX);
            }
            turn.OMSetRenderTargets(None, None);
        }
        // Not waited for, as the Dock's is not: they are drawn by the same thread.
        self.surface.present_gpu_unless_busy()
    }
}

/// The bar's two text styles; glyphs come from the thread's shared text engine (`ui_text`).
struct BarFontSet {
    regular: TextStyle,
    semibold: TextStyle,
    /// The letters are for `menu_bar_glass.hlsl`, which gives them their ink.
    for_shader: bool,
    line: Vec<u32>,
}

impl BarFontSet {
    fn new(dpi_scale: f32) -> Self {
        Self {
            regular: TextStyle::new(false, 13.0, dpi_scale),
            semibold: TextStyle::new(true, 13.0, dpi_scale),
            for_shader: false,
            line: Vec::new(),
        }
    }

    fn style(&self, bold: bool) -> TextStyle {
        if bold { self.semibold } else { self.regular }
    }

    fn measure_width(&self, text: &str, bold: bool) -> f32 {
        ui_text::measure(text, self.style(bold))
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &mut self,
        buf: &mut [u32],
        bw: usize,
        bh: usize,
        text: &str,
        bold: bool,
        x: i32,
        y_center: i32,
        rgb: (u8, u8, u8),
        alpha_scale: f32,
        shadow_alpha: f32,
    ) {
        if text.is_empty() {
            return;
        }
        let style = self.style(bold);
        let width = ui_text::measure(text, style).ceil() + 4.0;
        if self.for_shader {
            let (w, h) = (width as usize, (style.size_px * 2.0).ceil() as usize);
            self.line.clear();
            self.line.resize(w * h, 0);
            let whole = RectF::new(0.0, 0.0, width, style.size_px * 2.0);
            let black = ui_text::argb((0, 0, 0), 1.0);
            ui_text::draw_line(&mut self.line, (w, h), text, whole, style, Align::Left, black);
            let top = (y_center as f32 - style.size_px).round() as i32;
            in_both_inks(&self.line, w, alpha_scale, |column, row, pixel| {
                let (x, y) = (x + column as i32, top + row as i32);
                if (0..bw as i32).contains(&x) && (0..bh as i32).contains(&y) {
                    buf[y as usize * bw + x as usize] = pixel;
                }
            });
            return;
        }
        let rect = |dy: f32| {
            RectF::new(
                x as f32,
                y_center as f32 - style.size_px + dy,
                width,
                style.size_px * 2.0,
            )
        };
        if shadow_alpha > 0.01 {
            ui_text::draw_line(
                buf,
                (bw, bh),
                text,
                rect(1.0),
                style,
                Align::Left,
                ui_text::argb((0, 0, 0), shadow_alpha * alpha_scale),
            );
        }
        ui_text::draw_line(
            buf,
            (bw, bh),
            text,
            rect(0.0),
            style,
            Align::Left,
            ui_text::argb(rgb, alpha_scale),
        );
    }
}

/// `line`, letters in black, as `menu_bar_glass.hlsl` wants them: the alpha is what dark ink covers
/// of a pixel, and the colour, which is more, what white ink does. Says each pixel that has any.
fn in_both_inks(line: &[u32], width: usize, strength: f32, mut put: impl FnMut(usize, usize, u32)) {
    let white = letter_curve(0xFFFF_FFFF);
    let part = |covered: u8| (f32::from(covered) * strength + 0.5) as u32;
    for (at, &pixel) in line.iter().enumerate().filter(|&(_, &pixel)| pixel >> 24 > 0) {
        let covered = (pixel >> 24) as u8;
        let light = part(white.map_or(covered, |curve| curve[usize::from(covered)]));
        put(at % width, at / width, part(covered) << 24 | light << 16 | light << 8 | light);
    }
}

struct CpuLayeredBar {
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u32,
    width: u32,
    height: u32,
}

impl CpuLayeredBar {
    fn new(w: u32, h: u32) -> Option<Self> {
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.is_invalid() {
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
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
        let Ok(bitmap) = (unsafe {
            CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut raw_bits, None, 0)
        }) else {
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

    fn present(&mut self, hwnd: HWND, rect: ScreenRect, pixels: &[u32]) {
        let len = (self.width as usize) * (self.height as usize);
        if pixels.len() < len {
            return;
        }
        let dst = unsafe { std::slice::from_raw_parts_mut(self.bits, len) };
        dst.copy_from_slice(&pixels[..len]);
        let pt_src = POINT { x: 0, y: 0 };
        let pt_dst = POINT { x: rect.x, y: rect.y };
        let size = SIZE {
            cx: rect.width,
            cy: rect.height,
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
                hwnd,
                Some(screen_dc),
                Some(&pt_dst),
                Some(&size),
                Some(self.mem_dc),
                Some(&pt_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
        };
        let _ = unsafe { ReleaseDC(None, screen_dc) };
    }
}

impl Drop for CpuLayeredBar {
    fn drop(&mut self) {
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

/// Stored in `GWLP_USERDATA` for each top menu bar HWND so `menubar_wnd_proc` can forward events.
struct BarWndTag {
    notify_hwnd: isize,
    monitor_idx: usize,
    tracking_leave: bool,
}

static BAR_CLASS_REG: OnceLock<()> = OnceLock::new();
pub(crate) const BAR_CLASS: windows::core::PCWSTR = w!("MakoShellMenuBarWindow");

fn ensure_bar_window_class() {
    BAR_CLASS_REG.get_or_init(|| {
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(menubar_wnd_proc),
            hInstance: hinst.into(),
            hCursor: cursor,
            lpszClassName: BAR_CLASS,
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&wc) };
    });
}

unsafe extern "system" fn menubar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if raw == 0 {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let tag = unsafe { &mut *(raw as *mut BarWndTag) };
    let target = HWND(tag.notify_hwnd as *mut c_void);
    let idx_bits = (tag.monitor_idx & 0xFFFF) << 16;

    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGING => {
            // Whoever brings it to the top, Windows itself included, the island stays before it.
            // SAFETY: The message comes with the place it is to have, which may be changed.
            let place = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
            let to_top = [HWND_TOP, HWND_TOPMOST].contains(&place.hwndInsertAfter);
            if to_top
                && !place.flags.contains(SWP_NOZORDER)
                && let Some(island) = crate::island::lowest_window()
            {
                place.hwndInsertAfter = island;
            }
        }
        WM_MOUSEMOVE => {
            if !tag.tracking_leave {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                    tag.tracking_leave = true;
                }
            }
            let _ = unsafe {
                PostMessageW(
                    Some(target),
                    WM_APP_MENUBAR_EVENT,
                    WPARAM(idx_bits | MENUBAR_EV_MOVE),
                    lparam,
                )
            };
            return LRESULT(0);
        }
        WM_MOUSELEAVE => {
            tag.tracking_leave = false;
            let _ = unsafe {
                PostMessageW(
                    Some(target),
                    WM_APP_MENUBAR_EVENT,
                    WPARAM(idx_bits | MENUBAR_EV_LEAVE),
                    LPARAM(0),
                )
            };
            return LRESULT(0);
        }
        WM_LBUTTONDOWN => {
            let _ = unsafe {
                PostMessageW(
                    Some(target),
                    WM_APP_MENUBAR_EVENT,
                    WPARAM(idx_bits | MENUBAR_EV_CLICK),
                    lparam,
                )
            };
            return LRESULT(0);
        }
        WM_RBUTTONDOWN => {
            let _ = unsafe {
                PostMessageW(
                    Some(target),
                    WM_APP_MENUBAR_EVENT,
                    WPARAM(idx_bits | MENUBAR_EV_RIGHT_CLICK),
                    lparam,
                )
            };
            return LRESULT(0);
        }
        WM_APP_LIVE_FRAME | WM_TIMER => {
            if msg == WM_TIMER {
                // SAFETY: Each timer is for one look; `on_live_frame` sets the next.
                let _ = unsafe { KillTimer(Some(hwnd), wparam.0) };
            }
            let _ = unsafe {
                PostMessageW(
                    Some(target),
                    WM_APP_MENUBAR_EVENT,
                    WPARAM(idx_bits | MENUBAR_EV_LIVE_FRAME),
                    LPARAM(0),
                )
            };
            return LRESULT(0);
        }
        WM_APP_TOPBAR_APPBAR => {
            if wparam.0 == ABN_POSCHANGED as usize {
                let _ = unsafe {
                    PostMessageW(
                        Some(target),
                        WM_APP_MENUBAR_EVENT,
                        WPARAM(idx_bits | MENUBAR_EV_APPBAR_POSCHANGED),
                        LPARAM(0),
                    )
                };
            }
            return LRESULT(0);
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// One monitor's top menu bar instance.
pub struct MonitorMenuBar {
    pub monitor: MonitorEntry,
    /// The strip it has to itself at the top of its display.
    pub rect: ScreenRect,
    look: MenuBarLook,
    pub layout: MenuBarLayout,
    pub ui: MenuBarUiState,
    /// The app in front on this bar's display, whose name and menus it shows.
    pub active_app: ActiveAppInfo,
    /// Its window (`None`: the desktop).
    front_window: Option<WindowId>,
    hwnd: HWND,
    appbar: Option<TopBarAppBarGuard>,
    tag_ptr: *mut BarWndTag,
    gpu: Option<GpuMenuBarPresenter>,
    /// The capture was started for this bar: there is no Dock on its display to share one with.
    own_capture: bool,
    /// The pace of this bar's own display. The main one's bar moves with the Dock there.
    clock: Option<DwmVsyncPacer>,
    last_step: Option<Instant>,
    cpu: Option<CpuLayeredBar>,
    fonts: BarFontSet,
    fg_buf: Vec<u32>,
    comp_buf: Vec<u32>,
    fg_dirty: bool,
    last_cpu_ink_quant: u8,
    last_offset_y: i32,
    /// The app filling this bar's display full screen, as the Dock there sees it
    /// (`full_screen_window`): one on another display hides nothing here.
    full_screen: Option<isize>,
    fullscreen_active: bool,
    /// A window is at the top of its display.
    window_under: bool,
    peek_dwell_start: Option<Instant>,
    /// Hidden, but for the pointer that called it.
    peeking: bool,
    live_kind: Option<MenuBarLiveKind>,
    now_playing_active: bool,
}

impl MonitorMenuBar {
    fn create(
        monitor: MonitorEntry,
        monitor_idx: usize,
        notify_hwnd: HWND,
        dcomp_ctx: Option<&Rc<DCompContext>>,
        register_appbar: bool,
        look: MenuBarLook,
    ) -> Option<Self> {
        ensure_bar_window_class();
        let sr = monitor.metrics.screen_rect;
        let bar_h = (menu_bar_strip_dip(look.shape) * monitor.metrics.dpi_scale).round() as i32;
        let rect = ScreenRect::new(sr.x, sr.y, sr.width.max(320), bar_h.max(22));
        let use_gpu = dcomp_ctx.is_some();

        let ex_style = WS_EX_TOPMOST
            | WS_EX_TOOLWINDOW
            | WS_EX_NOACTIVATE
            | if use_gpu {
                WS_EX_NOREDIRECTIONBITMAP
            } else {
                WS_EX_LAYERED
            };
        let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
        let title = to_wide_null("Mako Top Bar");
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                BAR_CLASS,
                windows::core::PCWSTR(title.as_ptr()),
                WS_POPUP,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .ok()?;
        if hwnd.is_invalid() {
            return None;
        }

        let disable: i32 = 1;
        let _ = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TRANSITIONS_FORCEDISABLED,
                (&raw const disable).cast::<c_void>(),
                size_of::<i32>() as u32,
            )
        };

        let tag = Box::new(BarWndTag {
            notify_hwnd: notify_hwnd.0 as isize,
            monitor_idx,
            tracking_leave: false,
        });
        let tag_ptr = Box::into_raw(tag);
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, tag_ptr as isize) };

        // Register official Win32 `ABE_TOP` AppBar ONLY when the Windows taskbar is kept visible
        // (`replace_taskbar == false`). When `replace_taskbar == true`, `TaskbarReplacementGuard`
        // manages `rcWork` exclusively so Explorer never fights over the hidden bottom taskbar strip!
        let appbar = register_appbar.then(|| TopBarAppBarGuard::register(hwnd, sr, rect.height));

        let gpu = dcomp_ctx.and_then(|ctx| GpuMenuBarPresenter::new(ctx, hwnd, rect).ok());
        let cpu = if gpu.is_none() {
            CpuLayeredBar::new(rect.width as u32, rect.height as u32)
        } else {
            None
        };

        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        crate::island::raise();

        let pixels = (rect.width as usize) * (rect.height as usize);
        let comp_pixels = if cpu.is_some() { pixels } else { 0 };
        Some(Self {
            monitor,
            rect,
            look,
            layout: MenuBarLayout::default(),
            ui: {
                let mut ui = MenuBarUiState::new(monitor.is_primary);
                ui.set_look(look);
                ui
            },
            active_app: ActiveAppInfo::default(),
            front_window: None,
            hwnd,
            appbar,
            tag_ptr,
            gpu,
            own_capture: false,
            clock: (!monitor.is_primary).then(|| {
                DwmVsyncPacer::new(
                    notify_hwnd,
                    WM_APP_MENUBAR_EVENT,
                    (monitor_idx << 16) | MENUBAR_EV_TICK,
                    (monitor.hmon_raw != 0).then_some(monitor.hmon_raw),
                )
            }),
            last_step: None,
            cpu,
            fonts: BarFontSet::new(monitor.metrics.dpi_scale),
            fg_buf: vec![0u32; pixels],
            comp_buf: vec![0u32; comp_pixels],
            fg_dirty: true,
            last_cpu_ink_quant: 255,
            last_offset_y: 0,
            full_screen: None,
            fullscreen_active: false,
            window_under: false,
            peek_dwell_start: None,
            peeking: false,
            live_kind: None,
            now_playing_active: false,
        })
    }

    /// Takes another shape where it is. Laid out and drawn next, it is never gone meanwhile, and
    /// neither is the strip it keeps windows out of. `false` when it could not.
    fn reshape(&mut self, shape: MenuBarShape) -> bool {
        let scale = self.monitor.metrics.dpi_scale;
        self.look.shape = shape;
        self.rect.height = ((menu_bar_strip_dip(shape) * scale).round() as i32).max(22);
        // Its window follows as it is drawn.
        self.last_offset_y = i32::MIN;
        self.fg_dirty = true;
        if let Some(gpu) = &mut self.gpu {
            if gpu.resize(self.rect).is_err() {
                return false;
            }
        } else if self.cpu.is_some() {
            self.cpu = CpuLayeredBar::new(self.rect.width as u32, self.rect.height as u32);
        }
        self.reassert_appbar();
        self.sync_kept_clear();
        true
    }

    /// A refresh of the bar's own display (`clock`): moves it on, until it is at rest.
    pub fn tick(
        &mut self,
        theme: &DockTheme,
        battery: BatteryStatus,
        network: &NetworkStatus,
        pinned_tray: &[TrayIconEntry],
    ) {
        let Some(clock) = &self.clock else {
            return;
        };
        clock.clear_pending();
        let now = Instant::now();
        let dt = self
            .last_step
            .map_or(1.0 / 60.0, |last| (now - last).as_secs_f32());
        self.last_step = Some(now);
        let moving = self.ui.is_animating() && {
            self.ui.step(dt.clamp(0.001, 0.05));
            self.present(theme, battery, network, pinned_tray);
            self.ui.is_animating()
        };
        if !moving {
            self.last_step = None;
            if let Some(clock) = &self.clock {
                clock.set_active(false);
            }
        }
    }

    pub fn reassert_appbar(&mut self) {
        if let Some(ab) = &mut self.appbar {
            ab.reassert_if_drifted(self.monitor.metrics.screen_rect, self.rect.height);
        }
    }

    /// Explorer started again and has forgotten every appbar: this one is registered afresh.
    pub fn renew_appbar(&mut self) {
        if let Some(ab) = &mut self.appbar {
            ab.renew();
        }
    }

    /// The capture this bar's glass is drawn from, of its own display.
    pub fn capture_source(&self) -> Option<CaptureSource> {
        let capture = self.gpu.as_ref()?.capture.as_ref()?;
        Some(capture.source())
    }

    /// The capture started for this bar alone, if it has one (`start_capture`).
    pub fn own_capture(&self) -> Option<CaptureSource> {
        self.capture_source().filter(|_| self.own_capture)
    }

    /// Draws the bar's glass from `source`, the capture of the Dock on this display.
    pub fn share_capture(&mut self, source: &CaptureSource) {
        if self
            .capture_source()
            .is_some_and(|current| current.same_as(source))
        {
            return;
        }
        if let Some(gpu) = &mut self.gpu {
            gpu.set_capture(self.hwnd, source);
            self.own_capture = false;
        }
        self.sync_capture_pace();
        self.sync_kept_clear();
    }

    /// Draws the bar's glass from a capture of its own, started now unless it has one already.
    pub fn start_capture(&mut self, ctx: &DCompContext) {
        if self.own_capture().is_some() {
            return;
        }
        if let Some(gpu) = &mut self.gpu
            && let Some(source) = CaptureSource::start(ctx)
        {
            gpu.set_capture(self.hwnd, &source);
            self.own_capture = true;
        }
        self.sync_capture_pace();
        self.sync_kept_clear();
    }

    /// The wallpaper changed. A Dock tells its own capture.
    pub fn refresh_own_wallpaper(&self) {
        if let Some(source) = self.own_capture() {
            source.request_wallpaper_refresh();
        }
    }

    pub fn scrub_targets(&self) -> Vec<BarScrubTarget> {
        self.layout
            .slots
            .iter()
            .map(|slot| BarScrubTarget {
                item_id: slot.id,
                screen_rect: ScreenRect::new(
                    self.rect.x + slot.rect.x.floor() as i32,
                    self.rect.y,
                    slot.rect.width.ceil() as i32,
                    self.rect.height,
                ),
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rebuild_layout(
        &mut self,
        lang: Language,
        battery: BatteryStatus,
        cfg: &MenuBarConfig,
        replace_taskbar: bool,
        pinned_tray_count: usize,
        live_pill: Option<&MenuBarLivePill>,
        now_playing: Option<&NowPlayingPill>,
        clock_text: &str,
    ) {
        let show_bat = battery.should_show(cfg.show_battery);
        let pct_str = if show_bat && cfg.show_battery_percentage {
            Some(format!("{}%", battery.percent))
        } else {
            None
        };
        let show_tray = cfg.show_tray.is_visible(replace_taskbar);
        self.live_kind = live_pill.map(|p| p.kind);
        let live_text = live_pill.map(|p| p.label.as_str());
        let np_pill = cfg.show_now_playing.then_some(now_playing).flatten();
        self.now_playing_active = np_pill.is_some_and(|p| p.playing);
        let np_text = np_pill.map(|p| p.label.as_str());
        self.look = cfg.look;
        self.ui.set_look(cfg.look);
        let (width, height) = (self.rect.width as f32, self.rect.height as f32);
        let plate = menu_bar_plate(self.look.shape, width, self.monitor.metrics.dpi_scale);
        let fonts = &self.fonts;
        self.layout = MenuBarLayout::compute(
            plate.width,
            self.monitor.metrics.dpi_scale,
            &self.active_app.display_name,
            &bar_menus(&self.active_app, lang),
            show_bat,
            pct_str.as_deref(),
            show_tray,
            pinned_tray_count,
            live_text,
            np_text,
            clock_text,
            |text, bold| fonts.measure_width(text, bold),
        )
        .placed(plate, width, height);
        self.fg_dirty = true;
    }

    fn rasterize_foreground(
        &mut self,
        battery: BatteryStatus,
        network: &NetworkStatus,
        pinned_tray: &[TrayIconEntry],
    ) {
        let bw = self.rect.width as usize;
        let bh = self.rect.height as usize;
        if self.fg_buf.len() != bw * bh {
            self.fg_buf.resize(bw * bh, 0);
        }
        self.fg_buf.fill(0);

        let gpu_mode = self.gpu.is_some();
        self.fonts.for_shader = gpu_mode;
        let dark_t = self.ui.ink_darkness.value.clamp(0.0, 1.0);
        // On GPU path: always rasterize monochrome icons in pure white with NO CPU shadow —
        // `menu_bar_glass.hlsl` applies adaptive ink tint + crisp white-ink micro-shadow on GPU!
        let (ink_rgb, shadow_alpha) = if gpu_mode {
            ((255u8, 255u8, 255u8), 0.0f32)
        } else {
            let r = (255.0 * (1.0 - dark_t) + 18.0 * dark_t).round() as u8;
            let g = (255.0 * (1.0 - dark_t) + 22.0 * dark_t).round() as u8;
            let b = (255.0 * (1.0 - dark_t) + 28.0 * dark_t).round() as u8;
            ((r, g, b), 0.28 * (1.0 - dark_t))
        };

        let s = self.monitor.metrics.dpi_scale;
        let cy = self.layout.plate.center_y();
        let cy_i = cy.round() as i32;

        for slot in &self.layout.slots {
            match slot.id {
                TopBarItemId::Left(TopBarMenuKind::Mako) => {
                    let wide = slot.icon_width;
                    draw_mako_eyes(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        (
                            (slot.rect.center_x() - wide * 0.5).round(),
                            (cy - wide * EYES_TALL * 0.5).round(),
                        ),
                        wide,
                        ink_rgb,
                        0.98,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Left(_) => {
                    let tw = self.fonts.measure_width(&slot.label, slot.bold);
                    let tx = (slot.rect.center_x() - tw * 0.5).round() as i32;
                    let alpha = if slot.bold { 1.0 } else { 0.96 };
                    self.fonts.draw_text(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        &slot.label,
                        slot.bold,
                        tx,
                        cy_i,
                        ink_rgb,
                        alpha,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Right(TopBarSystemItem::Tray) => {
                    draw_tray_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        slot.rect.center_x(),
                        cy,
                        s,
                        ink_rgb,
                        0.96,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Right(TopBarSystemItem::NowPlaying) => {
                    let pad_x = (8.5 * s).round();
                    let icon_cx = slot.rect.x + pad_x + slot.icon_width * 0.5;
                    let playing = self.now_playing_active;
                    let alpha = if playing { 0.98 } else { 0.74 };
                    draw_now_playing_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        icon_cx,
                        cy,
                        s,
                        playing,
                        ink_rgb,
                        alpha,
                        shadow_alpha,
                    );
                    if !slot.label.is_empty() {
                        let tx = (slot.rect.x + pad_x + slot.icon_width + (5.0 * s).round())
                            .round() as i32;
                        self.fonts.draw_text(
                            &mut self.fg_buf,
                            bw,
                            bh,
                            &slot.label,
                            false,
                            tx,
                            cy_i,
                            ink_rgb,
                            if playing { 0.96 } else { 0.78 },
                            shadow_alpha,
                        );
                    }
                }
                TopBarItemId::Right(TopBarSystemItem::Live) => {
                    let pad_x = (8.5 * s).round();
                    let icon_cx = slot.rect.x + pad_x + slot.icon_width * 0.5;
                    let kind = self.live_kind.unwrap_or(MenuBarLiveKind::TimerRunning);
                    match kind {
                        MenuBarLiveKind::TimerRunning | MenuBarLiveKind::TimerPaused => {
                            draw_live_timer_icon(
                                &mut self.fg_buf,
                                bw,
                                bh,
                                icon_cx,
                                cy,
                                s,
                                kind == MenuBarLiveKind::TimerPaused,
                                ink_rgb,
                                if kind == MenuBarLiveKind::TimerPaused { 0.78 } else { 0.98 },
                                shadow_alpha,
                            );
                        }
                        MenuBarLiveKind::EventInProgress | MenuBarLiveKind::EventUpcoming => {
                            draw_live_event_icon(
                                &mut self.fg_buf,
                                bw,
                                bh,
                                icon_cx,
                                cy,
                                s,
                                ink_rgb,
                                0.98,
                                shadow_alpha,
                            );
                        }
                    }
                    if !slot.label.is_empty() {
                        let tx = (slot.rect.x + pad_x + slot.icon_width + (5.0 * s).round())
                            .round() as i32;
                        let alpha = if kind == MenuBarLiveKind::TimerPaused {
                            0.82
                        } else {
                            0.98
                        };
                        self.fonts.draw_text(
                            &mut self.fg_buf,
                            bw,
                            bh,
                            &slot.label,
                            false,
                            tx,
                            cy_i,
                            ink_rgb,
                            alpha,
                            shadow_alpha,
                        );
                    }
                }
                TopBarItemId::TrayPin(idx) => {
                    let icon = pinned_tray
                        .get(usize::from(idx))
                        .and_then(|entry| entry.icon.as_ref());
                    blit_tray_pin_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        slot.rect.center_x(),
                        cy,
                        slot.icon_width,
                        icon,
                        ink_rgb,
                        0.98,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Right(TopBarSystemItem::Battery) => {
                    let icon_h = 11.2 * s;
                    let pad_x = (8.0 * s).round();
                    let mut ix = slot.rect.x + pad_x;
                    if !slot.label.is_empty() {
                        let tw = self.fonts.measure_width(&slot.label, false);
                        self.fonts.draw_text(
                            &mut self.fg_buf,
                            bw,
                            bh,
                            &slot.label,
                            false,
                            ix.round() as i32,
                            cy_i,
                            ink_rgb,
                            0.94,
                            shadow_alpha,
                        );
                        ix += tw + (5.0 * s).round();
                    }
                    draw_battery_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        ix,
                        cy - icon_h * 0.5,
                        s,
                        battery,
                        ink_rgb,
                        0.98,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Right(TopBarSystemItem::Network) => {
                    draw_network_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        slot.rect.center_x(),
                        cy,
                        s,
                        &network.kind,
                        ink_rgb,
                        0.98,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Right(TopBarSystemItem::Search) => {
                    draw_search_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        slot.rect.center_x(),
                        cy,
                        s,
                        ink_rgb,
                        0.98,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Right(TopBarSystemItem::ControlCenter) => {
                    draw_control_center_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        slot.rect.center_x(),
                        cy,
                        s,
                        ink_rgb,
                        0.98,
                        shadow_alpha,
                    );
                }
                TopBarItemId::Right(TopBarSystemItem::Clock) => {
                    let tw = self.fonts.measure_width(&slot.label, false);
                    let tx = (slot.rect.center_x() - tw * 0.5).round() as i32;
                    self.fonts.draw_text(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        &slot.label,
                        false,
                        tx,
                        cy_i,
                        ink_rgb,
                        0.98,
                        shadow_alpha,
                    );
                }
            }
        }

        if !gpu_mode {
            self.last_cpu_ink_quant = (dark_t * 64.0).round() as u8;
        }
        self.fg_dirty = false;
    }

    pub fn present(
        &mut self,
        theme: &DockTheme,
        battery: BatteryStatus,
        network: &NetworkStatus,
        pinned_tray: &[TrayIconEntry],
    ) {
        self.sync_capture_pace();
        let captured = self
            .gpu
            .as_ref()
            .and_then(|gpu| gpu.backdrop.as_ref())
            .is_some_and(|backdrop| !backdrop.region.is_empty());
        let dark_ink = self.ui.dark_ink_target;
        let theme = &bar_theme(theme, &self.look);
        self.ui.set_veil(MenuBarShaderConstants::veil(theme, &self.look, captured));
        if self.ui.dark_ink_target != dark_ink {
            // Another theme, and another ink with it.
            match &self.clock {
                Some(clock) => clock.set_active(true),
                None => {
                    self.ui.ink_darkness =
                        tidal_glass::math::Spring1D::new(self.ui.ink_darkness.target);
                }
            }
        }
        let hide = self.ui.hide_fraction.value.clamp(0.0, 1.0);
        let offset_y = -(hide * (self.rect.height as f32 + 2.0)).round() as i32;
        if offset_y != self.last_offset_y {
            self.last_offset_y = offset_y;
            let _ = unsafe {
                SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    self.rect.x,
                    self.rect.y + offset_y,
                    self.rect.width,
                    self.rect.height,
                    SWP_NOACTIVATE,
                )
            };
            crate::island::raise();
        }

        let gpu_mode = self.gpu.is_some();
        let cpu_ink_changed = !gpu_mode
            && (self.ui.ink_darkness.value.clamp(0.0, 1.0) * 64.0).round() as u8
                != self.last_cpu_ink_quant;
        let need_upload = self.fg_dirty || cpu_ink_changed;
        if need_upload {
            self.rasterize_foreground(battery, network, pinned_tray);
        }

        let (pill_arr, pill_alpha) = if let Some((pr, pa)) = self.ui.pill_visual(&self.layout) {
            (
                [pr.center_x(), pr.center_y(), pr.width * 0.5, pr.height * 0.5],
                pa,
            )
        } else {
            ([0.0; 4], 0.0)
        };

        if let Some(gpu) = &mut self.gpu {
            let (material, tint) = MenuBarShaderConstants::frost(theme, &self.look);
            let scale = self.monitor.metrics.dpi_scale;
            let shape = pane_shape(self.look.shape, self.layout.plate, scale);
            let frost = self.ui.frost_mix.value.clamp(0.0, 1.0);
            let behind = gpu.last_luma.map_or(0.5, |luma| (luma.darker + luma.lighter) * 0.5);
            let glassy = self.look.style == MenuBarStyle::LiquidGlass && frost > 0.002;
            let glass = glassy.then(|| PaneLook {
                shape,
                theme,
                scale,
                tone: self.look.glass_tone(theme.tint_level),
                blur: self.look.blur_scale(),
                shown: frost,
                ambient: behind,
            });
            let constants = MenuBarShaderConstants {
                canvas: [
                    self.rect.width as f32,
                    self.rect.height as f32,
                    self.monitor.metrics.dpi_scale,
                    self.ui.frost_mix.value.clamp(0.0, 1.0),
                ],
                pill: pill_arr,
                pill_fx: [
                    pill_alpha,
                    self.ui.ink_darkness.value.clamp(0.0, 1.0),
                    self.ui.content_opacity.value.clamp(0.0, 1.0),
                    if theme.mode.is_dark() { 1.0 } else { 0.0 },
                ],
                crop: [0.0; 4],
                sampling: [0.0; 4],
                material,
                tint,
                plate: [shape.center.x, shape.center.y, shape.half_size.x, shape.half_size.y],
                plate_fx: [shape.corner_radius, 0.0, 0.0, 0.0],
            };
            let shown = gpu.present(need_upload.then_some(&self.fg_buf[..]), constants, glass);
            gpu.unshown = matches!(shown, Ok(false));
            if gpu.unshown {
                look_again(self.hwnd, RETRY_INTERVAL);
            }
            return;
        }

        // CPU layered fallback (zero per-frame allocs).
        if let Some(cpu) = &mut self.cpu {
            let bw = self.rect.width as usize;
            let bh = self.rect.height as usize;
            if self.comp_buf.len() != bw * bh {
                self.comp_buf.resize(bw * bh, 0);
            }
            let frost = self.ui.frost_mix.value.clamp(0.0, 1.0);
            if frost > 0.01 {
                // No blur and no glass here: its colour, as opaque as reads over anything.
                let [r, g, b, _] = MenuPalette::for_dock_theme(theme).tint;
                let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round();
                let alpha = byte((0.35 + 0.65 * self.look.opacity()) * frost);
                let plate = self.layout.plate;
                let radius = pane_shape(self.look.shape, plate, 1.0).corner_radius;
                for (i, px) in self.comp_buf.iter_mut().enumerate() {
                    let (x, y) = ((i % bw) as f32 + 0.5, (i / bw) as f32 + 0.5);
                    let from = (x - plate.center_x(), y - plate.center_y());
                    let d = sd_rounded_box(from.0, from.1, plate.width * 0.5, plate.height * 0.5, radius);
                    let cover = (0.5 - d).clamp(0.0, 1.0);
                    *px = premul_argb(byte(r) as u8, byte(g) as u8, byte(b) as u8, (alpha * cover) as u8);
                }
            } else {
                self.comp_buf.fill(0);
            }
            if pill_alpha > 0.01 && pill_arr[2] > 2.0 {
                let dark_ink = self.ui.ink_darkness.value.clamp(0.0, 1.0);
                let prgb = if dark_ink > 0.5 { (16, 20, 28) } else { (255, 255, 255) };
                let pa = if dark_ink > 0.5 { 0.14 } else { 0.24 } * pill_alpha;
                let r = pill_arr[3];
                let min_x = ((pill_arr[0] - pill_arr[2]).floor() as i32 - 1).max(0);
                let max_x = ((pill_arr[0] + pill_arr[2]).ceil() as i32 + 1).min(bw as i32 - 1);
                let min_y = ((pill_arr[1] - pill_arr[3]).floor() as i32 - 1).max(0);
                let max_y = ((pill_arr[1] + pill_arr[3]).ceil() as i32 + 1).min(bh as i32 - 1);
                for py in min_y..=max_y {
                    for px in min_x..=max_x {
                        let d = sd_rounded_box(
                            px as f32 + 0.5 - pill_arr[0],
                            py as f32 + 0.5 - pill_arr[1],
                            pill_arr[2],
                            pill_arr[3],
                            r,
                        );
                        let cov = (0.5 - d).clamp(0.0, 1.0);
                        if cov > 0.01 {
                            plot_ink_pixel(&mut self.comp_buf, bw, bh, px, py, cov, prgb, pa);
                        }
                    }
                }
            }
            for (dst, &fg_px) in self.comp_buf.iter_mut().zip(self.fg_buf.iter()) {
                blend_over(dst, fg_px);
            }
            cpu.present(
                self.hwnd,
                ScreenRect::new(
                    self.rect.x,
                    self.rect.y + self.last_offset_y,
                    self.rect.width,
                    self.rect.height,
                ),
                &self.comp_buf,
            );
        }
    }

    /// Consumes a live desktop frame and returns `true` ONLY if the bar visually needs a present
    /// (skips unnecessary swapchain presents on transparent clean desktop!).
    pub fn on_live_frame(&mut self) -> bool {
        let Some(gpu) = &mut self.gpu else {
            return false;
        };
        let changed = gpu.pull_live_backdrop();
        gpu.luma_stale |= changed;
        let unshown = gpu.unshown;
        if !gpu.luma_unfinished() && !gpu.retry_crop {
            return unshown;
        }
        let prev_dark = self.ui.dark_ink_target;
        if let Some(luma) = gpu.poll_luminance() {
            self.ui.update_backdrop_luminance(luma);
        }
        if gpu.luma_unfinished() || gpu.retry_crop {
            // The last change there is has no other after it to be copied or measured by.
            look_again(self.hwnd, if gpu.retry_crop { RETRY_INTERVAL } else { LUMA_POLL_INTERVAL });
        }
        let polarity_flipped = self.ui.dark_ink_target != prev_dark;
        let frost_visible = changed && self.ui.frost_mix.value > 0.002;
        frost_visible || polarity_flipped || unshown
    }

    /// The desktop behind the bar is followed live only while its frost shows: clear, all that
    /// is told from it is the ink's colour, and nothing at all once the bar has slid away.
    fn sync_capture_pace(&self) {
        let Some(capture) = self.gpu.as_ref().and_then(|gpu| gpu.capture.as_ref()) else {
            return;
        };
        capture.set_pace(capture_pace(&self.ui));
    }

    pub fn update_window_context(
        &mut self,
        ctx: MonitorWindowContext,
        cfg: &MenuBarConfig,
        has_open_menu: bool,
    ) {
        self.full_screen = full_screen_window(self.monitor.metrics.screen_rect, self.full_screen);
        self.fullscreen_active = self.full_screen.is_some();
        self.sync_kept_clear();
        self.window_under = ctx.top_window_touching;
        self.ui.set_window_touching_top(ctx.top_window_touching);
        let cursor = if self.is_to_hide(cfg) && !has_open_menu {
            let mut pt = POINT::default();
            unsafe { GetCursorPos(&mut pt) }.ok().map(|()| (pt.x, pt.y))
        } else {
            None
        };
        self.apply_hiding(cursor, Instant::now(), cfg, has_open_menu);
    }

    /// Whether it is to be away now, but for a menu or the pointer that keeps it.
    fn is_to_hide(&self, cfg: &MenuBarConfig) -> bool {
        cfg.hide_mode().hides(self.fullscreen_active, self.window_under)
    }

    /// Takes, or gives back, the strip at the top of the display that windows are kept out of.
    fn keep_place(&mut self, keep: bool) {
        if keep && self.appbar.is_none() {
            let screen = self.monitor.metrics.screen_rect;
            self.appbar = Some(TopBarAppBarGuard::register(self.hwnd, screen, self.rect.height));
        } else if !keep {
            self.appbar = None;
        }
        self.sync_kept_clear();
    }

    /// While it keeps its strip, windows have no place under it: its glass shows none, only the
    /// wallpaper. Some reach in all the same, and it would blink with their colour: the edge of a
    /// maximized window, and an app being maximized, which draws its bar there for a frame or two.
    /// An app in full screen is over the strip too, and is seen.
    fn sync_kept_clear(&self) {
        if let Some(capture) = self.gpu.as_ref().and_then(|gpu| gpu.capture.as_ref()) {
            let kept = kept_clear(self.rect, self.appbar.is_some(), self.fullscreen_active);
            capture.keep_clear(kept);
        }
    }

    /// Lightweight cursor-only check for a hidden bar (zero `EnumWindows` / DWM ALPC).
    /// Returns `true` when this bar is animating and needs VSync ticks.
    fn poll_peek(
        &mut self,
        cursor: Option<(i32, i32)>,
        now: Instant,
        cfg: &MenuBarConfig,
        has_open_menu: bool,
    ) -> bool {
        self.apply_hiding(cursor, now, cfg, has_open_menu);
        self.ui.is_animating()
    }

    fn apply_hiding(
        &mut self,
        cursor: Option<(i32, i32)>,
        now: Instant,
        cfg: &MenuBarConfig,
        has_open_menu: bool,
    ) {
        let to_hide = self.is_to_hide(cfg);
        if to_hide && !has_open_menu {
            let hidden = step_peek(
                self.rect,
                cursor,
                now,
                Duration::from_millis(u64::from(cfg.reveal_delay_ms)),
                &mut self.peek_dwell_start,
                &mut self.peeking,
            );
            self.ui.set_hidden(hidden);
        } else {
            self.peek_dwell_start = None;
            // Its menu closed, it stays as long as the pointer is still on it.
            self.peeking = to_hide;
            self.ui.set_hidden(false);
        }
        self.sync_capture_pace();
    }
}

/// Pure top-edge peek state transition for a single monitor's hidden bar, which comes once the
/// pointer has been at the edge for `delay`.
/// Returns `true` while the bar should remain hidden (`!peeking`).
fn step_peek(
    rect: ScreenRect,
    cursor: Option<(i32, i32)>,
    now: Instant,
    delay: Duration,
    dwell_start: &mut Option<Instant>,
    peeking: &mut bool,
) -> bool {
    if let Some((px, py)) = cursor {
        let in_monitor_x = px >= rect.x && px < rect.right();
        if in_monitor_x && py <= rect.y + 2 {
            let start = *dwell_start.get_or_insert(now);
            if now.saturating_duration_since(start) >= delay {
                *peeking = true;
            }
        } else if in_monitor_x && py <= rect.bottom() + 14 && *peeking {
            // Keep peeking while cursor remains inside the bar!
        } else {
            *dwell_start = None;
            *peeking = false;
        }
    } else {
        *dwell_start = None;
        *peeking = false;
    }
    !*peeking
}

impl Drop for MonitorMenuBar {
    fn drop(&mut self) {
        // Release official `ABE_TOP` AppBar BEFORE destroying the HWND!
        self.appbar = None;
        self.gpu = None;
        if !self.hwnd.is_invalid() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                let _ = DestroyWindow(self.hwnd);
            }
        }
        if !self.tag_ptr.is_null() {
            // SAFETY: Allocated via `Box::into_raw` in `MonitorMenuBar::create` and detached above.
            let _ = unsafe { Box::from_raw(self.tag_ptr) };
            self.tag_ptr = std::ptr::null_mut();
        }
    }
}

/// The shape of what the bar at `plate` is made of. One attached reaches past the display on every
/// side but its foot, so that its edge is seen only there.
fn pane_shape(shape: MenuBarShape, plate: RectF, scale: f32) -> GlassShape {
    let past = match shape {
        MenuBarShape::Attached => 96.0 * scale,
        MenuBarShape::Floating => 0.0,
    };
    let half_size = Vec2::new(plate.width * 0.5 + past, (plate.height + past) * 0.5);
    GlassShape {
        center: Vec2::new(plate.center_x(), plate.bottom() - half_size.y),
        half_size,
        corner_radius: match shape {
            MenuBarShape::Attached => 0.0,
            MenuBarShape::Floating => half_size.y,
        },
        exponent: 2.0,
    }
}

/// How soon the bar needs the desktop's changes, as it looks now.
/// What of the desktop behind a bar at `rect` its glass shows no window in: all of it while it
/// keeps its strip, which windows are kept out of; none while it gives the strip back, or an app
/// in `full_screen` is over it, and they may be under it.
fn kept_clear(rect: ScreenRect, keeps_its_strip: bool, full_screen: bool) -> Option<ScreenRect> {
    (keeps_its_strip && !full_screen).then_some(rect)
}

fn capture_pace(ui: &MenuBarUiState) -> CapturePace {
    if ui.hide_fraction.target >= 1.0 && ui.hide_fraction.is_settled() {
        CapturePace::Asleep
    } else if ui.frost_mix.target > 0.0 || ui.frost_mix.value > 0.002 {
        CapturePace::Live
    } else {
        CapturePace::Slow
    }
}

/// Manages top menu bar windows across one or all monitors.
pub struct TopMenuBarHost {
    pub bars: Vec<MonitorMenuBar>,
    pub clock_text: String,
    pub live_pill: Option<MenuBarLivePill>,
    pub now_playing: Option<NowPlayingPill>,
    pub pinned_tray: Vec<TrayIconEntry>,
    calendar: CalendarData,
    runtime: Runtime,
    last_minute: (u8, u8),
    /// The display the desktop got the focus on, while it has it.
    desktop_on: Option<isize>,
}

impl TopMenuBarHost {
    pub fn new() -> Self {
        let (calendar, runtime) = crate::ecosystem::load_calendar_snapshot();
        Self {
            bars: Vec::new(),
            clock_text: String::new(),
            live_pill: None,
            now_playing: None,
            pinned_tray: Vec::new(),
            calendar,
            runtime,
            last_minute: (255, 255),
            desktop_on: None,
        }
    }

    /// Empty placeholder for secondary Docks that do not host the top menu bar (skips disk I/O).
    pub fn empty() -> Self {
        Self {
            bars: Vec::new(),
            clock_text: String::new(),
            live_pill: None,
            now_playing: None,
            pinned_tray: Vec::new(),
            calendar: CalendarData::default(),
            runtime: Runtime::default(),
            last_minute: (255, 255),
            desktop_on: None,
        }
    }

    /// Reloads the cached Calendar + Runtime snapshot from disk (called on startup and when
    /// `FinderMessage::CalendarChanged` arrives, never on clock ticks).
    pub fn reload_calendar(&mut self) {
        let (calendar, runtime) = crate::ecosystem::load_calendar_snapshot();
        self.calendar = calendar;
        self.runtime = runtime;
    }

    pub fn is_empty(&self) -> bool {
        self.bars.is_empty()
    }

    /// Puts each bar back above the apps when Windows let one above it (`z_order`), and tells
    /// whether it had to.
    pub fn keep_on_top(&self) -> bool {
        let mut raised = false;
        for bar in &self.bars {
            // Every bar, not only up to the first that had fallen.
            raised |= crate::z_order::keep_on_top(bar.hwnd);
        }
        if raised {
            crate::island::raise();
        }
        raised
    }

    pub fn destroy_all(&mut self) {
        self.bars.clear();
    }

    /// Gives every bar another shape, to be laid out and drawn next. `false` when one could not
    /// take it: they are to be made anew.
    pub fn reshape(&mut self, shape: MenuBarShape) -> bool {
        self.bars.iter_mut().all(|bar| bar.reshape(shape))
    }

    /// A bar on each of `monitors` that has one, with no capture behind its glass yet
    /// (`MonitorMenuBar::share_capture`, `start_capture`).
    pub fn rebuild_monitors(
        &mut self,
        monitors: &[MonitorEntry],
        cfg: &MenuBarConfig,
        notify_hwnd: HWND,
        dcomp_ctx: Option<&Rc<DCompContext>>,
        register_appbar: bool,
    ) {
        self.bars.clear();
        if !cfg.enabled {
            return;
        }
        for (idx, &mon) in monitors.iter().enumerate() {
            if !mon.is_primary && !cfg.multi_monitor {
                continue;
            }
            if let Some(bar) = MonitorMenuBar::create(
                mon,
                idx,
                notify_hwnd,
                dcomp_ctx,
                register_appbar && cfg.hide_mode().keeps_its_place(),
                cfg.look,
            ) {
                self.bars.push(bar);
            }
        }
    }

    pub fn update_clock(
        &mut self,
        lang: Language,
        use_24h: bool,
        cfg: &MenuBarConfig,
    ) -> (bool, u32) {
        let now = LocalClockNow::now();
        let now_dt = DateTime {
            date: Date::new(now.year, now.month, now.day),
            time: TimeOfDay::new(now.hour, now.minute),
        };
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64);

        let mut next_ms = now.ms_until_next_minute();
        if cfg.show_live_timer
            && let Some(timer_ms) = next_timer_tick_ms(&self.calendar, &self.runtime, now_ms)
        {
            let wake_ms = (timer_ms.saturating_add(20)).min(u64::from(u32::MAX)) as u32;
            next_ms = next_ms.min(wake_ms.max(40));
        }

        let key = (now.hour, now.minute);
        let formatted = format_menu_bar_clock(
            now.month,
            now.day,
            now.weekday_sun0,
            now.hour,
            now.minute,
            lang,
            use_24h,
        );
        let next_live = compute_menu_bar_live_pill(
            &self.calendar,
            &self.runtime,
            now_dt,
            now_ms,
            lang,
            cfg.show_live_timer,
            cfg.show_next_event.lookahead_minutes(),
        );
        let clock_changed = key != self.last_minute || self.clock_text != formatted;
        let live_changed = self.live_pill != next_live;
        if clock_changed {
            self.last_minute = key;
            self.clock_text = formatted;
        }
        if live_changed {
            self.live_pill = next_live;
        }
        (clock_changed || live_changed, next_ms)
    }

    /// Updates the Menu Bar Now Playing pill state and returns `true` if it changed.
    pub fn set_now_playing(&mut self, pill: Option<NowPlayingPill>) -> bool {
        if self.now_playing == pill {
            return false;
        }
        self.now_playing = pill;
        true
    }

    /// Each bar follows the app in front on its own display. Returns whether any shows another.
    pub fn track_active_apps(&mut self, windows: &[WindowInfo], shell_pid: u32) -> bool {
        let monitors: Vec<MonitorEntry> = self.bars.iter().map(|bar| bar.monitor).collect();
        let last: Vec<Option<WindowId>> = self.bars.iter().map(|bar| bar.front_window).collect();
        let apps =
            resolve_active_apps(windows, &monitors, &last, &mut self.desktop_on, shell_pid);
        let mut changed = false;
        for (bar, (front, app)) in self.bars.iter_mut().zip(apps) {
            bar.front_window = front;
            if bar.active_app != app {
                bar.active_app = app;
                changed = true;
            }
        }
        changed
    }

    pub fn relayout_all(
        &mut self,
        lang: Language,
        battery: BatteryStatus,
        cfg: &MenuBarConfig,
        replace_taskbar: bool,
    ) {
        let pin_count = self.pinned_tray.len();
        let live_pill = self.live_pill.as_ref();
        let now_playing = self.now_playing.as_ref();
        for bar in &mut self.bars {
            bar.rebuild_layout(
                lang,
                battery,
                cfg,
                replace_taskbar,
                pin_count,
                live_pill,
                now_playing,
                &self.clock_text,
            );
        }
    }

    pub fn any_animating(&self) -> bool {
        self.bars.iter().any(|b| b.ui.is_animating())
    }

    /// Steps ONLY bars that are actively animating (zero GPU/CPU draws on idle bars during Dock hover!).
    /// One that keeps the pace of its own display is only set going (`MonitorMenuBar::tick`), and
    /// does not count as moving here.
    pub fn step_and_present(
        &mut self,
        dt: f32,
        theme: &DockTheme,
        battery: BatteryStatus,
        network: &NetworkStatus,
    ) -> bool {
        let mut moving = false;
        for bar in &mut self.bars {
            if bar.ui.is_animating() {
                if let Some(clock) = &bar.clock {
                    clock.set_active(true);
                    continue;
                }
                let still = bar.ui.step(dt);
                bar.present(theme, battery, network, &self.pinned_tray);
                moving |= still;
            }
        }
        moving
    }

    pub fn present_all(
        &mut self,
        theme: &DockTheme,
        battery: BatteryStatus,
        network: &NetworkStatus,
    ) {
        for bar in &mut self.bars {
            bar.present(theme, battery, network, &self.pinned_tray);
        }
    }

    /// Whether any bar is hidden, or to be: where the pointer is matters to it.
    pub fn any_hiding(&self, cfg: &MenuBarConfig) -> bool {
        self.bars
            .iter()
            .any(|b| b.is_to_hide(cfg) || b.ui.hide_fraction.target > 0.5 || b.peeking)
    }

    /// Whether the bars keep windows out of their strips (`MenuBarHideMode::keeps_its_place`).
    pub fn keep_place(&mut self, keep: bool) {
        for bar in &mut self.bars {
            bar.keep_place(keep);
        }
    }

    /// Lightweight cursor-only check for the top-edge peek across all bars.
    /// Avoids calling `EnumWindows` / `DwmGetWindowAttribute` on the 10 Hz heartbeat timer.
    pub fn poll_peek(&mut self, cfg: &MenuBarConfig, has_open_menu: bool) -> bool {
        let mut pt = POINT::default();
        let cursor = unsafe { GetCursorPos(&mut pt) }.ok().map(|()| (pt.x, pt.y));
        let now = Instant::now();
        let mut needs_anim = false;
        for bar in &mut self.bars {
            if bar.poll_peek(cursor, now, cfg, has_open_menu) {
                needs_anim = true;
            }
        }
        needs_anim
    }
}

impl Default for TopMenuBarHost {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_letters_of_the_bar_are_stronger_in_white_ink_than_in_dark() {
        let mut bar = vec![0u32; 200 * 28];
        let mut fonts = BarFontSet::new(1.0);
        fonts.for_shader = true;
        fonts.draw_text(&mut bar, 200, 28, "Arquivo", false, 8, 14, (255, 255, 255), 1.0, 0.0);
        let sum = |shift: u32| bar.iter().map(|&pixel| f64::from(pixel >> shift & 0xFF)).sum::<f64>();
        let (dark, white) = (sum(24), sum(8));
        assert!(dark > 0.0 && (1.15..1.4).contains(&(white / dark)), "{}", white / dark);
        assert!(bar.iter().all(|&pixel| (pixel >> 8 & 0xFF) >= pixel >> 24));
        // As the bar without a shader writes it in dark ink, pixel for pixel.
        let mut plain = vec![0u32; 200 * 28];
        fonts.for_shader = false;
        fonts.draw_text(&mut plain, 200, 28, "Arquivo", false, 8, 14, (18, 22, 28), 1.0, 0.0);
        assert!(bar.iter().zip(&plain).all(|(a, b)| (a >> 24).abs_diff(b >> 24) <= 1));
    }

    #[test]
    fn only_a_frosted_bar_follows_the_desktop_live() {
        let mut ui = MenuBarUiState::new(true);
        let settle = |ui: &mut MenuBarUiState| while ui.step(0.016) {};
        assert_eq!(capture_pace(&ui), CapturePace::Slow, "clear");
        ui.set_window_touching_top(true);
        assert_eq!(capture_pace(&ui), CapturePace::Live, "before the frost shows");
        settle(&mut ui);
        assert_eq!(capture_pace(&ui), CapturePace::Live);
        ui.set_window_touching_top(false);
        assert_eq!(capture_pace(&ui), CapturePace::Live, "still fading");
        settle(&mut ui);
        assert_eq!(capture_pace(&ui), CapturePace::Slow);
        ui.set_window_touching_top(true);
        ui.set_hidden(true);
        assert_eq!(capture_pace(&ui), CapturePace::Live, "still sliding away");
        settle(&mut ui);
        assert_eq!(capture_pace(&ui), CapturePace::Asleep);
        ui.set_hidden(false);
        assert_eq!(capture_pace(&ui), CapturePace::Live, "as it starts to come back");
    }

    /// No window is seen in the glass of a bar that keeps its strip, which windows are kept out
    /// of, however they reach in; one that gives it back, or has an app in full screen over it,
    /// may have them under it, and shows them.
    #[test]
    fn the_glass_shows_no_window_under_a_bar_that_keeps_its_strip() {
        let rect = ScreenRect::new(-1366, 0, 1366, 28);
        assert_eq!(kept_clear(rect, true, false), Some(rect));
        assert_eq!(kept_clear(rect, false, false), None, "it gave the strip back");
        assert_eq!(kept_clear(rect, true, true), None, "an app in full screen is over it");
    }

    /// The text reads over the bar's frost in either theme, at any tint, whatever is behind.
    #[test]
    fn the_bars_ink_follows_its_own_frost_in_each_theme() {
        for (theme, level, dark_ink) in [
            (DockTheme::light(), 0.18, true),
            (DockTheme::light(), 0.6, true),
            (DockTheme::dark(), 0.18, false),
            (DockTheme::dark(), 0.6, false),
        ] {
            let glass = shell_core::GlassProfile {
                style: shell_core::GlassMode::fixed(theme.mode),
                tint_level: Some(level),
                ..shell_core::GlassProfile::default()
            };
            let appearance = shell_core::Appearance { glass, ..Default::default() };
            let dark = theme.mode.is_dark();
            let theme = theme.with_appearance(appearance, dark);
            for captured in [true, false] {
                let mut ui = MenuBarUiState::new(true);
                let mut look = MenuBarLook::default();
                look.set_opacity(0.8);
                ui.set_look(look);
                ui.set_veil(MenuBarShaderConstants::veil(&theme, &look, captured));
                ui.update_backdrop_luminance(BackdropLuma { darker: 0.45, lighter: 0.59 });
                ui.set_window_touching_top(true);
                assert_eq!(ui.dark_ink_target, dark_ink, "{:?} {level} {captured}", theme.mode);
            }
        }
    }

    /// Glass is told by what is seen through it: the ink turns with the desktop behind it, and
    /// with enough colour on it, with that alone.
    #[test]
    fn ink_over_glass_goes_by_what_is_behind_until_its_colour_covers_it() {
        let ink = |theme: &DockTheme, opacity: f32, behind: f32| {
            let mut look = MenuBarLook { style: MenuBarStyle::LiquidGlass, ..Default::default() };
            look.set_opacity(opacity);
            let mut ui = MenuBarUiState::new(true);
            ui.set_look(look);
            ui.set_veil(MenuBarShaderConstants::veil(theme, &look, true));
            ui.update_backdrop_luminance(BackdropLuma { darker: behind, lighter: behind });
            ui.set_window_touching_top(true);
            ui.dark_ink_target
        };
        for theme in [DockTheme::light(), DockTheme::dark()] {
            assert!(!ink(&theme, 0.35, 0.05), "light words over a dark desktop");
            let dark = theme.mode.is_dark();
            for behind in [0.0, 0.5, 1.0] {
                assert_eq!(ink(&theme, 1.0, behind), !dark, "its own colour alone, {behind}");
            }
        }
        assert!(ink(&DockTheme::light(), 0.35, 0.95), "dark words over a light one");
    }

    #[test]
    fn the_bar_takes_its_own_tone_and_colour_or_the_docks() {
        let dock = DockTheme::light();
        assert_eq!(bar_theme(&dock, &MenuBarLook::default()), dock);
        let look = MenuBarLook {
            tone: MenuBarTone::Dark,
            tint: Some(shell_core::AccentColor::Green),
            ..Default::default()
        };
        let own = bar_theme(&dock, &look);
        assert!(own.mode.is_dark());
        assert_eq!(own.glass.tint_color, shell_core::AccentColor::Green);
        assert_eq!(own.glass.refraction_strength, dock.glass.refraction_strength);
    }

    /// Attached, its glass ends past the display but at its foot; floating, all around it.
    #[test]
    fn only_the_foot_of_an_attached_bar_has_an_edge() {
        for scale in [1.0, 2.0] {
            let edges = |shape| {
                let plate = menu_bar_plate(shape, 1920.0 * scale, scale);
                let pane = pane_shape(shape, plate, scale);
                let (c, h) = (pane.center, pane.half_size);
                (plate, [c.x - h.x, c.y - h.y, c.x + h.x, c.y + h.y])
            };
            let (plate, [left, top, right, bottom]) = edges(MenuBarShape::Attached);
            assert!(left < -40.0 && top < -40.0 && right > plate.right() + 40.0);
            assert_eq!(bottom, plate.bottom());
            let (plate, sides) = edges(MenuBarShape::Floating);
            assert_eq!(sides, [plate.x, plate.y, plate.right(), plate.bottom()]);
        }
    }

    #[test]
    fn menu_bar_hlsl_shaders_compile_cleanly() {
        let compiled = bar_shaders();
        assert!(
            compiled.is_ok(),
            "menu_bar_glass.hlsl failed to compile: {compiled:?}"
        );
    }

    #[test]
    fn a_hidden_bar_waits_for_the_pointer_stays_under_it_and_hides_again() {
        const DELAY: Duration = Duration::from_millis(220);
        let bar = ScreenRect::new(0, 0, 1920, 28);
        let t0 = Instant::now();
        let mut dwell = None;
        let mut peeking = false;

        // Cursor away from top edge: stays hidden, no dwell armed.
        assert!(step_peek(bar, Some((500, 300)), t0, DELAY, &mut dwell, &mut peeking));
        assert!(dwell.is_none());
        assert!(!peeking);

        // Cursor hits top edge: starts dwell, still hidden until 220 ms pass.
        assert!(step_peek(bar, Some((500, 1)), t0, DELAY, &mut dwell, &mut peeking));
        assert_eq!(dwell, Some(t0));
        assert!(!peeking);

        let t_early = t0 + Duration::from_millis(150);
        assert!(step_peek(bar, Some((500, 2)), t_early, DELAY, &mut dwell, &mut peeking));
        assert!(!peeking);

        // Past 220 ms dwell: bar peeks open (`hidden == false`).
        let t_open = t0 + Duration::from_millis(230);
        assert!(!step_peek(bar, Some((500, 0)), t_open, DELAY, &mut dwell, &mut peeking));
        assert!(peeking);

        // Moving down inside the bar keeps it peeking open.
        assert!(!step_peek(
            bar,
            Some((500, 40)),
            t_open + Duration::from_millis(50),
            DELAY,
            &mut dwell,
            &mut peeking
        ));
        assert!(peeking);

        // Moving below bar + 14 px hysteresis (or to another monitor) hides again.
        assert!(step_peek(
            bar,
            Some((500, 60)),
            t_open + Duration::from_millis(100),
            DELAY,
            &mut dwell,
            &mut peeking
        ));
        assert!(!peeking);
        assert!(dwell.is_none());

        // Missing cursor hides cleanly.
        assert!(step_peek(bar, None, t_open, DELAY, &mut dwell, &mut peeking));
        assert!(!peeking);
    }
}

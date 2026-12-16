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

use shell_core::calendar::{
    CalendarData, Date, DateTime, MenuBarLiveKind, MenuBarLivePill, Runtime, TimeOfDay,
    compute_menu_bar_live_pill, next_timer_tick_ms,
};
use shell_core::{
    ActiveAppInfo, BatteryStatus, DockTheme, Language, MenuBarConfig, NetworkStatus,
    NowPlayingPill, ScreenRect, TopBarItemId, TopBarMenuKind, TopBarSystemItem, TrayIconEntry,
    WindowId, WindowInfo, format_menu_bar_clock,
};
use shell_ui::{BackdropLuma, BarVeil, MENU_BAR_HEIGHT_DIP, MenuBarLayout, MenuBarUiState, RectF};
use windows::Win32::Foundation::{COLORREF, E_FAIL, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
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
    GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, PostMessageW,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetTimer, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, s, w};

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{
    CROP_SLOTS, CaptureFrame, CapturePace, CaptureSource, CropLock, DockCapture,
};
use crate::dock_glass::{Program, RenderCrop, Texture, compile_source};
use crate::dpi::MonitorEntry;
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_icons::{
    blend_over, blit_tray_pin_icon, draw_battery_icon, draw_control_center_icon,
    draw_live_event_icon, draw_live_timer_icon, draw_mako_eyes, EYES_TALL, draw_network_icon,
    draw_now_playing_icon, draw_search_icon, draw_tray_icon, plot_ink_pixel, premul_argb,
    sd_rounded_box,
};
use crate::menu_styler::MenuPalette;
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::{LocalClockNow, MonitorWindowContext, resolve_active_apps};
use crate::taskbar::{TopBarAppBarGuard, WM_APP_TOPBAR_APPBAR};
use crate::tracker::to_wide_null;
use crate::ui_text::{self, Align, TextStyle};
use crate::window::DwmVsyncPacer;

const WM_MOUSELEAVE: u32 = 0x02A3;
const LUMA_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// The bar window's timer for a luminance still to be asked for or read.
const LUMA_TIMER: usize = 1;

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
    /// The glass settings: blur scale, tint amount, saturation (`menu_bar_glass.hlsl`).
    material: [f32; 4],
    /// The glass settings' tint colour.
    tint: [f32; 4],
}

impl MenuBarShaderConstants {
    /// The user's glass settings for the bar's frost, as the Dock and the menus follow them:
    /// its blur, its tint's strength and colour, and its saturation.
    fn glass_settings(theme: &DockTheme) -> ([f32; 4], [f32; 4]) {
        let palette = MenuPalette::for_dock_theme(theme);
        let default_blur = if theme.mode.is_dark() { 0.78 } else { 1.20 };
        let blur_scale = (theme.gpu_blur_dips() / default_blur).clamp(0.25, 3.0);
        let base_tint = if theme.mode.is_dark() { 0.36 } else { 0.46 };
        let level = theme.tint_level - theme.mode.default_tint_level();
        let tint_amount = (base_tint + level * 0.55).clamp(0.05, 0.95);
        let [r, g, b, _] = palette.tint;
        (
            [blur_scale, tint_amount, theme.glass.saturation_boost, 0.0],
            [r, g, b, 0.0],
        )
    }

    /// The frost `menubar_pixel` draws with `theme`, for the ink to be told by: over the desktop
    /// when it is `captured`, plain otherwise.
    fn veil(theme: &DockTheme, captured: bool) -> BarVeil {
        let luma = |[r, g, b]: [f32; 3]| 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if captured {
            let (material, [r, g, b, _]) = Self::glass_settings(theme);
            BarVeil { opacity: 0.86, tint: material[1], luma: luma([r, g, b]) }
        } else if theme.mode.is_dark() {
            BarVeil { opacity: 0.62, tint: 1.0, luma: luma([0.11, 0.125, 0.155]) }
        } else {
            BarVeil { opacity: 0.56, tint: 1.0, luma: luma([0.95, 0.965, 0.99]) }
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
    context: ID3D11DeviceContext,
    target: ID3D11RenderTargetView,
    surface: DCompWindowSurface,
    program: Program,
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
    backdrop: Option<BarCrop>,
    rect: ScreenRect,
    uploaded: Option<MenuBarShaderConstants>,
    last_luma: Option<BackdropLuma>,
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
        let surface = ctx
            .create_surface(hwnd, size.0, size.1, false)
            .ok_or(E_FAIL)?;
        let mut target = None;
        unsafe { device.CreateRenderTargetView(&surface.backbuffer()?, None, Some(&mut target))? };
        let target = target.ok_or(E_FAIL)?;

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
            context: ctx.immediate_context().clone(),
            target,
            surface,
            program,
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
            backdrop: None,
            rect,
            uploaded: None,
            last_luma: None,
        })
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
            .and_then(|c| c.with_frame(true, |frame| frame.map(|f| self.copy_crop(f))))
            .flatten()
            .and_then(Result::ok)
            .unwrap_or(false);
        self.capture = cap;
        copied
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
            self.context.CopySubresourceRegion(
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
        Ok(true)
    }

    /// Non-blocking double-buffered async luminance sampler (throttled to 4 Hz, ZERO GPU stall).
    fn poll_luminance(&mut self) -> Option<BackdropLuma> {
        let read_idx = 1 - self.luma_write_idx;
        if self.luma_pending[read_idx] {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            // `DO_NOT_WAIT` guarantees we NEVER block the UI thread waiting on the GPU!
            let rc = unsafe {
                self.context.Map(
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
                    self.context.Unmap(&self.luma_staging[read_idx], 0);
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
                self.context.UpdateSubresource(
                    &self.luma_program.constants,
                    0,
                    None,
                    (&raw const constants).cast(),
                    0,
                    0,
                );
                self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    Width: 16.0,
                    Height: 1.0,
                    MaxDepth: 1.0,
                    ..Default::default()
                }]));
                self.context
                    .OMSetRenderTargets(Some(&[Some(self.luma_rtv.clone())]), None);
                self.context
                    .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                self.context.VSSetShader(&self.luma_program.vertex, None);
                self.context.PSSetShader(&self.luma_program.pixel, None);
                self.context
                    .PSSetConstantBuffers(0, Some(&[Some(self.luma_program.constants.clone())]));
                self.context
                    .PSSetSamplers(0, Some(&[Some(self.luma_program.sampler.clone())]));
                self.context
                    .PSSetShaderResources(0, Some(&[Some(crop.texture.view.clone())]));
                self.context.Draw(3, 0);
                self.context.PSSetShaderResources(0, Some(&[None]));
                self.context.OMSetRenderTargets(None, None);
                self.context
                    .CopyResource(&self.luma_staging[self.luma_write_idx], &self.luma_rt);
                // A clear bar presents nothing that would send it on.
                self.context.Flush();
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

    fn present(
        &mut self,
        fg_pixels: Option<&[u32]>,
        mut constants: MenuBarShaderConstants,
    ) -> Result<()> {
        if let Some(pixels) = fg_pixels {
            unsafe {
                self.context.UpdateSubresource(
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

        unsafe {
            if self.uploaded != Some(constants) {
                self.context.UpdateSubresource(
                    &self.program.constants,
                    0,
                    None,
                    (&raw const constants).cast(),
                    0,
                    0,
                );
                self.uploaded = Some(constants);
            }
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: self.rect.width as f32,
                Height: self.rect.height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            self.context
                .OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.program.vertex, None);
            self.context.PSSetShader(&self.program.pixel, None);
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            self.context
                .PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
            self.context.PSSetShaderResources(
                0,
                Some(&[
                    self.backdrop.as_ref().map(|c| c.texture.view.clone()),
                    Some(self.overlay.view.clone()),
                ]),
            );
            self.context.Draw(3, 0);
            self.context.PSSetShaderResources(0, Some(&[None, None]));
            self.context.OMSetRenderTargets(None, None);
        }
        self.surface.present_gpu()
    }
}

/// The bar's two text styles; glyphs come from the thread's shared text engine (`ui_text`).
struct BarFontSet {
    regular: TextStyle,
    semibold: TextStyle,
}

impl BarFontSet {
    fn new(dpi_scale: f32) -> Self {
        Self {
            regular: TextStyle::new(false, 13.0, dpi_scale),
            semibold: TextStyle::new(true, 13.0, dpi_scale),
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
    pub rect: ScreenRect,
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
    fullscreen_active: bool,
    peek_dwell_start: Option<Instant>,
    peeking_fullscreen: bool,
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
    ) -> Option<Self> {
        ensure_bar_window_class();
        let sr = monitor.metrics.screen_rect;
        let bar_h = (MENU_BAR_HEIGHT_DIP * monitor.metrics.dpi_scale).round() as i32;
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

        let pixels = (rect.width as usize) * (rect.height as usize);
        let comp_pixels = if cpu.is_some() { pixels } else { 0 };
        Some(Self {
            monitor,
            rect,
            layout: MenuBarLayout::default(),
            ui: MenuBarUiState::new(monitor.is_primary),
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
            fullscreen_active: false,
            peek_dwell_start: None,
            peeking_fullscreen: false,
            live_kind: None,
            now_playing_active: false,
        })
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
        let fonts = &self.fonts;
        self.layout = MenuBarLayout::compute(
            self.rect.width as f32,
            self.monitor.metrics.dpi_scale,
            lang,
            &self.active_app.display_name,
            show_bat,
            pct_str.as_deref(),
            show_tray,
            pinned_tray_count,
            live_text,
            np_text,
            clock_text,
            |text, bold| fonts.measure_width(text, bold),
        );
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
        let dark_t = self.ui.ink_darkness.value.clamp(0.0, 1.0);
        // On GPU path: always rasterize monochrome glyphs in pure white with NO CPU shadow —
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
        let cy = (self.rect.height as f32) * 0.5;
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
                                kind == MenuBarLiveKind::EventInProgress,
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
        self.ui.set_veil(MenuBarShaderConstants::veil(theme, captured));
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
            let (material, tint) = MenuBarShaderConstants::glass_settings(theme);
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
            };
            let _ = gpu.present(if need_upload { Some(&self.fg_buf) } else { None }, constants);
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
                let (br, bg_c, bb, ba) = if theme.mode.is_dark() {
                    (26u8, 30u8, 38u8, (175.0 * frost) as u8)
                } else {
                    (244u8, 247u8, 252u8, (170.0 * frost) as u8)
                };
                self.comp_buf.fill(premul_argb(br, bg_c, bb, ba));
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
        if !gpu.luma_unfinished() {
            return false;
        }
        let prev_dark = self.ui.dark_ink_target;
        if let Some(luma) = gpu.poll_luminance() {
            self.ui.update_backdrop_luminance(luma);
        }
        if gpu.luma_unfinished() {
            // The last change there is has no other after it to have its luminance read by.
            // SAFETY: A timer on this thread's own window, the same one each time.
            unsafe {
                SetTimer(
                    Some(self.hwnd),
                    LUMA_TIMER,
                    LUMA_POLL_INTERVAL.as_millis() as u32,
                    None,
                )
            };
        }
        let polarity_flipped = self.ui.dark_ink_target != prev_dark;
        let frost_visible = changed && self.ui.frost_mix.value > 0.002;
        frost_visible || polarity_flipped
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
        auto_hide_fullscreen: bool,
        has_open_menu: bool,
    ) {
        self.fullscreen_active = ctx.fullscreen_active;
        self.ui.set_window_touching_top(ctx.top_window_touching);
        let cursor = if auto_hide_fullscreen && ctx.fullscreen_active && !has_open_menu {
            let mut pt = POINT::default();
            unsafe { GetCursorPos(&mut pt) }.ok().map(|()| (pt.x, pt.y))
        } else {
            None
        };
        self.apply_fullscreen_peek(cursor, Instant::now(), auto_hide_fullscreen, has_open_menu);
    }

    /// Lightweight cursor-only fullscreen top-peek check (zero `EnumWindows` / DWM ALPC).
    /// Returns `true` when this bar is animating and needs VSync ticks.
    pub fn poll_fullscreen_peek(
        &mut self,
        cursor: Option<(i32, i32)>,
        now: Instant,
        auto_hide_fullscreen: bool,
        has_open_menu: bool,
    ) -> bool {
        self.apply_fullscreen_peek(cursor, now, auto_hide_fullscreen, has_open_menu);
        self.ui.is_animating()
    }

    fn apply_fullscreen_peek(
        &mut self,
        cursor: Option<(i32, i32)>,
        now: Instant,
        auto_hide_fullscreen: bool,
        has_open_menu: bool,
    ) {
        let want_hide = auto_hide_fullscreen && self.fullscreen_active && !has_open_menu;
        if want_hide {
            let hidden = step_fullscreen_peek(
                self.rect,
                cursor,
                now,
                &mut self.peek_dwell_start,
                &mut self.peeking_fullscreen,
            );
            self.ui.set_hidden_for_fullscreen(hidden);
        } else {
            self.peek_dwell_start = None;
            self.peeking_fullscreen = false;
            self.ui.set_hidden_for_fullscreen(false);
        }
        self.sync_capture_pace();
    }
}

/// Pure fullscreen top-edge peek state transition for a single monitor's bar.
/// Returns `true` while the bar should remain hidden (`!peeking`).
fn step_fullscreen_peek(
    rect: ScreenRect,
    cursor: Option<(i32, i32)>,
    now: Instant,
    dwell_start: &mut Option<Instant>,
    peeking: &mut bool,
) -> bool {
    if let Some((px, py)) = cursor {
        let in_monitor_x = px >= rect.x && px < rect.right();
        if in_monitor_x && py <= rect.y + 2 {
            let start = *dwell_start.get_or_insert(now);
            if now.saturating_duration_since(start) >= Duration::from_millis(220) {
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

/// How soon the bar needs the desktop's changes, as it looks now.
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
        raised
    }

    pub fn destroy_all(&mut self) {
        self.bars.clear();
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
                register_appbar,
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

    pub fn any_fullscreen_active(&self) -> bool {
        self.bars
            .iter()
            .any(|b| b.fullscreen_active || b.ui.hide_fraction.target > 0.5 || b.peeking_fullscreen)
    }

    /// Lightweight cursor-only check for fullscreen top-edge peek across all bars.
    /// Avoids calling `EnumWindows` / `DwmGetWindowAttribute` on the 10 Hz heartbeat timer.
    pub fn poll_fullscreen_peek(
        &mut self,
        auto_hide_fullscreen: bool,
        has_open_menu: bool,
    ) -> bool {
        let mut pt = POINT::default();
        let cursor = unsafe { GetCursorPos(&mut pt) }.ok().map(|()| (pt.x, pt.y));
        let now = Instant::now();
        let mut needs_anim = false;
        for bar in &mut self.bars {
            if bar.poll_fullscreen_peek(cursor, now, auto_hide_fullscreen, has_open_menu) {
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
        ui.set_hidden_for_fullscreen(true);
        assert_eq!(capture_pace(&ui), CapturePace::Live, "still sliding away");
        settle(&mut ui);
        assert_eq!(capture_pace(&ui), CapturePace::Asleep);
        ui.set_hidden_for_fullscreen(false);
        assert_eq!(capture_pace(&ui), CapturePace::Live, "as it starts to come back");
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
                ui.set_veil(MenuBarShaderConstants::veil(&theme, captured));
                ui.update_backdrop_luminance(BackdropLuma { darker: 0.45, lighter: 0.59 });
                ui.set_window_touching_top(true);
                assert_eq!(ui.dark_ink_target, dark_ink, "{:?} {level} {captured}", theme.mode);
            }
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
    fn fullscreen_peek_dwells_keeps_open_and_hides_again() {
        let bar = ScreenRect::new(0, 0, 1920, 28);
        let t0 = Instant::now();
        let mut dwell = None;
        let mut peeking = false;

        // Cursor away from top edge: stays hidden, no dwell armed.
        assert!(step_fullscreen_peek(bar, Some((500, 300)), t0, &mut dwell, &mut peeking));
        assert!(dwell.is_none());
        assert!(!peeking);

        // Cursor hits top edge: starts dwell, still hidden until 220 ms pass.
        assert!(step_fullscreen_peek(bar, Some((500, 1)), t0, &mut dwell, &mut peeking));
        assert_eq!(dwell, Some(t0));
        assert!(!peeking);

        let t_early = t0 + Duration::from_millis(150);
        assert!(step_fullscreen_peek(bar, Some((500, 2)), t_early, &mut dwell, &mut peeking));
        assert!(!peeking);

        // Past 220 ms dwell: bar peeks open (`hidden == false`).
        let t_open = t0 + Duration::from_millis(230);
        assert!(!step_fullscreen_peek(bar, Some((500, 0)), t_open, &mut dwell, &mut peeking));
        assert!(peeking);

        // Moving down inside the bar keeps it peeking open.
        assert!(!step_fullscreen_peek(
            bar,
            Some((500, 40)),
            t_open + Duration::from_millis(50),
            &mut dwell,
            &mut peeking
        ));
        assert!(peeking);

        // Moving below bar + 14 px hysteresis (or to another monitor) hides again.
        assert!(step_fullscreen_peek(
            bar,
            Some((500, 60)),
            t_open + Duration::from_millis(100),
            &mut dwell,
            &mut peeking
        ));
        assert!(!peeking);
        assert!(dwell.is_none());

        // Missing cursor hides cleanly.
        assert!(step_fullscreen_peek(bar, None, t_open, &mut dwell, &mut peeking));
        assert!(!peeking);
    }
}

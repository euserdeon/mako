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
use std::time::{Duration, Instant};

use shell_core::{
    ActiveAppInfo, BatteryStatus, DockTheme, Language, MenuBarConfig, NetworkStatus, ScreenRect,
    TopBarItemId, TopBarMenuKind, TopBarSystemItem, format_menu_bar_clock,
};
use shell_ui::{MENU_BAR_HEIGHT_DIP, MenuBarLayout, MenuBarUiState};
use windows::Win32::Foundation::{COLORREF, E_FAIL, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIEWPORT, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER,
    BLENDFUNCTION, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW,
    DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CALCRECT, DT_LEFT, DT_NOPREFIX,
    DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FF_SWISS, FW_NORMAL, FW_SEMIBOLD,
    GetDC, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_TT_PRECIS, ReleaseDC, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::ABN_POSCHANGED;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
    GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, LoadCursorW, PostMessageW,
    RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{Error, Result, s, w};

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{CROP_SLOTS, CaptureFrame, CaptureSource, CropLock, DockCapture};
use crate::dock_glass::{Program, RenderCrop, Texture, compile_source};
use crate::dpi::MonitorEntry;
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_icons::{
    blend_over, draw_battery_icon, draw_control_center_icon, draw_mako_shark_icon,
    draw_network_icon, draw_search_icon, plot_ink_pixel, premul_argb, sd_rounded_box,
};
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::{LocalClockNow, MonitorWindowContext};
use crate::taskbar::{TopBarAppBarGuard, WM_APP_TOPBAR_APPBAR};
use crate::tracker::to_wide_null;

const WM_MOUSELEAVE: u32 = 0x02A3;
const LUMA_POLL_INTERVAL: Duration = Duration::from_millis(250);

/// Custom message posted from a top menu bar HWND to the primary Dock HWND on bar interaction.
pub const WM_APP_MENUBAR_EVENT: u32 = 0x8000 + 40;

/// Packed event kind sent via `WPARAM` on `WM_APP_MENUBAR_EVENT`.
pub const MENUBAR_EV_MOVE: usize = 1;
pub const MENUBAR_EV_LEAVE: usize = 2;
pub const MENUBAR_EV_CLICK: usize = 3;
pub const MENUBAR_EV_LIVE_FRAME: usize = 4;
pub const MENUBAR_EV_APPBAR_POSCHANGED: usize = 5;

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
    overlay: Texture,
    crops: [Option<RenderCrop>; CROP_SLOTS],
    backdrop: Option<BarCrop>,
    rect: ScreenRect,
    uploaded: Option<MenuBarShaderConstants>,
    last_median_luma: Option<f32>,
}

impl GpuMenuBarPresenter {
    fn new(
        ctx: &DCompContext,
        hwnd: HWND,
        rect: ScreenRect,
        capture_source: Option<&CaptureSource>,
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

        let uses_dwm = capture_source.is_some_and(CaptureSource::uses_dwm_visual);
        let capture = capture_source.and_then(|src| src.subscribe(hwnd));
        if let Some(cap) = &capture {
            if uses_dwm {
                let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE) };
                set_excluded_from_live_preview(hwnd, true);
            } else {
                let _ = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) };
            }
            cap.request(rect, size);
        }

        Ok(Self {
            capture,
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
            overlay,
            crops: std::array::from_fn(|_| None),
            backdrop: None,
            rect,
            uploaded: None,
            last_median_luma: None,
        })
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
        let Some(slot) = self.crops.get_mut(frame.slot) else {
            return Ok(false);
        };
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

    /// Non-blocking double-buffered async median luminance sampler (throttled to 4 Hz, ZERO GPU stall).
    fn poll_median_luminance(&mut self) -> Option<f32> {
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
                self.last_median_luma = Some((samples[15] + samples[16]) * 0.5);
            }
        }

        // Dispatch a new async GPU sample at most once every 250 ms.
        let due = self
            .last_luma_dispatch
            .is_none_or(|t| t.elapsed() >= LUMA_POLL_INTERVAL);
        if due
            && !self.luma_pending[self.luma_write_idx]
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
            }
            self.luma_pending[self.luma_write_idx] = true;
            self.luma_write_idx = 1 - self.luma_write_idx;
            self.last_luma_dispatch = Some(Instant::now());
        }

        self.last_median_luma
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

/// Reusable GDI font + persistent scratch DIB text rasterizer (ZERO per-label GDI allocations!).
struct BarFontSet {
    mem_dc: HDC,
    regular: HFONT,
    semibold: HFONT,
    scratch_bmp: HBITMAP,
    scratch_old: HGDIOBJ,
    scratch_bits: *mut u32,
    scratch_w: usize,
    scratch_h: usize,
}

impl BarFontSet {
    fn new(dpi_scale: f32) -> Self {
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        let height_px = -((13.0 * dpi_scale).round() as i32).max(11);
        let mk_font = |weight: i32| {
            let f = unsafe {
                CreateFontW(
                    height_px,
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
                        height_px,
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
            regular: mk_font(FW_NORMAL.0 as i32),
            semibold: mk_font(FW_SEMIBOLD.0 as i32),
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
        let next_w = min_w.max(self.scratch_w).max(256);
        let next_h = min_h.max(self.scratch_h).max(40);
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

    fn measure_width(&self, text: &str, bold: bool) -> f32 {
        if text.is_empty() || self.mem_dc.is_invalid() {
            return 0.0;
        }
        let font = if bold { self.semibold } else { self.regular };
        let old = unsafe { SelectObject(self.mem_dc, HGDIOBJ(font.0)) };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT::default();
        unsafe {
            DrawTextW(
                self.mem_dc,
                &mut wide,
                &mut rc,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = SelectObject(self.mem_dc, old);
        }
        (rc.right - rc.left) as f32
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
        if text.is_empty() || self.mem_dc.is_invalid() {
            return;
        }
        let font = if bold { self.semibold } else { self.regular };
        let old_f = unsafe { SelectObject(self.mem_dc, HGDIOBJ(font.0)) };
        let mut wide: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT::default();
        unsafe {
            DrawTextW(
                self.mem_dc,
                &mut wide,
                &mut rc,
                DT_CALCRECT | DT_SINGLELINE | DT_NOPREFIX,
            );
        }
        let tw = (rc.right - rc.left).max(1) as usize + 2;
        let th = (rc.bottom - rc.top).max(1) as usize + 2;
        if !self.ensure_scratch(tw, th) {
            let _ = unsafe { SelectObject(self.mem_dc, old_f) };
            return;
        }
        // Re-select font in case `ensure_scratch` recreated the bitmap selection.
        let _ = unsafe { SelectObject(self.mem_dc, HGDIOBJ(font.0)) };
        let sw = self.scratch_w;
        let slice = unsafe { std::slice::from_raw_parts_mut(self.scratch_bits, sw * self.scratch_h) };
        for row in 0..th {
            slice[row * sw..row * sw + tw].fill(0);
        }
        let mut draw_rc = RECT {
            left: 1,
            top: 1,
            right: tw as i32,
            bottom: th as i32,
        };
        unsafe {
            SetBkMode(self.mem_dc, TRANSPARENT);
            SetTextColor(self.mem_dc, COLORREF(0x00FF_FFFF));
            DrawTextW(
                self.mem_dc,
                &mut wide,
                &mut draw_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
            );
            let _ = SelectObject(self.mem_dc, old_f);
        }

        let dst_y0 = y_center - (th as i32) / 2;
        for row in 0..th {
            let dy = dst_y0 + row as i32;
            if dy < 0 || dy >= bh as i32 {
                continue;
            }
            let row_slice = &slice[row * sw..row * sw + tw];
            for (col, &px_val) in row_slice.iter().enumerate() {
                let cov_u8 = ((px_val >> 16) & 0xFF)
                    .max((px_val >> 8) & 0xFF)
                    .max(px_val & 0xFF) as u8;
                if cov_u8 == 0 {
                    continue;
                }
                let cov = f32::from(cov_u8) / 255.0;
                let dx = x + col as i32 - 1;
                if shadow_alpha > 0.01 {
                    plot_ink_pixel(buf, bw, bh, dx, dy + 1, cov, (0, 0, 0), shadow_alpha * alpha_scale);
                }
                plot_ink_pixel(buf, bw, bh, dx, dy, cov, rgb, alpha_scale);
            }
        }
    }
}

impl Drop for BarFontSet {
    fn drop(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() && !self.scratch_old.is_invalid() {
                let _ = SelectObject(self.mem_dc, self.scratch_old);
            }
            if !self.scratch_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.scratch_bmp.0));
            }
            if !self.regular.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.regular.0));
            }
            if !self.semibold.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.semibold.0));
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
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
            lpszClassName: w!("MakoShellMenuBarWindow"),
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
        WM_APP_LIVE_FRAME => {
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
    hwnd: HWND,
    appbar: Option<TopBarAppBarGuard>,
    tag_ptr: *mut BarWndTag,
    gpu: Option<GpuMenuBarPresenter>,
    cpu: Option<CpuLayeredBar>,
    fonts: BarFontSet,
    fg_buf: Vec<u32>,
    comp_buf: Vec<u32>,
    fg_dirty: bool,
    last_cpu_ink_quant: u8,
    last_offset_y: i32,
    peek_dwell_start: Option<Instant>,
    peeking_fullscreen: bool,
}

impl MonitorMenuBar {
    fn create(
        monitor: MonitorEntry,
        monitor_idx: usize,
        notify_hwnd: HWND,
        dcomp_ctx: Option<&Rc<DCompContext>>,
        capture_source: Option<&CaptureSource>,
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
                w!("MakoShellMenuBarWindow"),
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

        let gpu = dcomp_ctx
            .and_then(|ctx| GpuMenuBarPresenter::new(ctx, hwnd, rect, capture_source).ok());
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
            hwnd,
            appbar,
            tag_ptr,
            gpu,
            cpu,
            fonts: BarFontSet::new(monitor.metrics.dpi_scale),
            fg_buf: vec![0u32; pixels],
            comp_buf: vec![0u32; comp_pixels],
            fg_dirty: true,
            last_cpu_ink_quant: 255,
            last_offset_y: 0,
            peek_dwell_start: None,
            peeking_fullscreen: false,
        })
    }

    pub fn reassert_appbar(&mut self) {
        if let Some(ab) = &mut self.appbar {
            ab.reassert_if_drifted(self.monitor.metrics.screen_rect, self.rect.height);
        }
    }

    pub fn scrub_targets(&self) -> Vec<BarScrubTarget> {
        self.layout
            .slots
            .iter()
            .filter(|slot| is_scrubbable_top_bar_item(slot.id))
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

    pub fn rebuild_layout(
        &mut self,
        lang: Language,
        active_app: &ActiveAppInfo,
        battery: BatteryStatus,
        cfg: &MenuBarConfig,
        clock_text: &str,
    ) {
        let show_bat = battery.should_show(cfg.show_battery);
        let pct_str = if show_bat && cfg.show_battery_percentage {
            Some(format!("{}%", battery.percent))
        } else {
            None
        };
        let fonts = &self.fonts;
        self.layout = MenuBarLayout::compute(
            self.rect.width as f32,
            self.monitor.metrics.dpi_scale,
            lang,
            &active_app.display_name,
            show_bat,
            pct_str.as_deref(),
            clock_text,
            |text, bold| fonts.measure_width(text, bold),
        );
        self.fg_dirty = true;
    }

    fn rasterize_foreground(&mut self, battery: BatteryStatus, network: &NetworkStatus) {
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
                    let iw = slot.icon_width;
                    let ih = (14.5 * s).round();
                    let ix = slot.rect.center_x() - iw * 0.5;
                    let iy = cy - ih * 0.5;
                    draw_mako_shark_icon(
                        &mut self.fg_buf,
                        bw,
                        bh,
                        ix,
                        iy,
                        iw,
                        ih,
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
    ) {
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
            self.rasterize_foreground(battery, network);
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
        if let Some(gpu) = &mut self.gpu
            && gpu.pull_live_backdrop()
        {
            let prev_dark = self.ui.dark_ink_target;
            if let Some(luma) = gpu.poll_median_luminance() {
                self.ui.update_backdrop_luminance(luma);
            }
            let polarity_flipped = self.ui.dark_ink_target != prev_dark;
            let frost_visible = self.ui.frost_mix.value > 0.002;
            return frost_visible || polarity_flipped;
        }
        false
    }

    pub fn update_window_context(
        &mut self,
        ctx: MonitorWindowContext,
        auto_hide_fullscreen: bool,
        has_open_menu: bool,
    ) {
        self.ui.set_window_touching_top(ctx.top_window_touching);
        let want_hide = auto_hide_fullscreen && ctx.fullscreen_active && !has_open_menu;
        if want_hide {
            let mut pt = POINT::default();
            let cursor_ok = unsafe { GetCursorPos(&mut pt) }.is_ok();
            let in_monitor_x = pt.x >= self.rect.x && pt.x < self.rect.right();
            if cursor_ok && in_monitor_x && pt.y <= self.rect.y + 2 {
                let start = *self.peek_dwell_start.get_or_insert_with(Instant::now);
                if start.elapsed() >= Duration::from_millis(220) {
                    self.peeking_fullscreen = true;
                }
            } else if cursor_ok
                && in_monitor_x
                && pt.y <= self.rect.bottom() + 14
                && self.peeking_fullscreen
            {
                // Keep peeking while cursor remains inside the bar!
            } else {
                self.peek_dwell_start = None;
                self.peeking_fullscreen = false;
            }
            self.ui.set_hidden_for_fullscreen(!self.peeking_fullscreen);
        } else {
            self.peek_dwell_start = None;
            self.peeking_fullscreen = false;
            self.ui.set_hidden_for_fullscreen(false);
        }
    }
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

/// Manages top menu bar windows across one or all monitors.
pub struct TopMenuBarHost {
    pub bars: Vec<MonitorMenuBar>,
    pub clock_text: String,
    last_minute: (u8, u8),
}

impl TopMenuBarHost {
    pub fn new() -> Self {
        Self {
            bars: Vec::new(),
            clock_text: String::new(),
            last_minute: (255, 255),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.bars.is_empty()
    }

    pub fn destroy_all(&mut self) {
        self.bars.clear();
    }

    pub fn rebuild_monitors(
        &mut self,
        monitors: &[MonitorEntry],
        cfg: &MenuBarConfig,
        notify_hwnd: HWND,
        dcomp_ctx: Option<&Rc<DCompContext>>,
        capture_source: Option<&CaptureSource>,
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
                capture_source,
                register_appbar,
            ) {
                self.bars.push(bar);
            }
        }
    }

    pub fn update_clock(&mut self, lang: Language, use_24h: bool) -> (bool, u32) {
        let now = LocalClockNow::now();
        let next_ms = now.ms_until_next_minute();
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
        if key != self.last_minute || self.clock_text != formatted {
            self.last_minute = key;
            self.clock_text = formatted;
            (true, next_ms)
        } else {
            (false, next_ms)
        }
    }

    pub fn relayout_all(
        &mut self,
        lang: Language,
        active_app: &ActiveAppInfo,
        battery: BatteryStatus,
        cfg: &MenuBarConfig,
    ) {
        for bar in &mut self.bars {
            bar.rebuild_layout(lang, active_app, battery, cfg, &self.clock_text);
        }
    }

    pub fn any_animating(&self) -> bool {
        self.bars.iter().any(|b| b.ui.is_animating())
    }

    /// Steps ONLY bars that are actively animating (zero GPU/CPU draws on idle bars during Dock hover!).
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
                let still = bar.ui.step(dt);
                bar.present(theme, battery, network);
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
            bar.present(theme, battery, network);
        }
    }

    pub fn any_fullscreen_active(&self) -> bool {
        self.bars
            .iter()
            .any(|b| b.ui.hide_fraction.target > 0.5 || b.peeking_fullscreen)
    }
}

impl Default for TopMenuBarHost {
    fn default() -> Self {
        Self::new()
    }
}

/// Spotlight (`Search`) opens ONLY on explicit click or global hotkey — never via hover
/// menu-scrubbing when sliding the pointer across neighboring menus/panels.
pub(crate) fn is_scrubbable_top_bar_item(item: TopBarItemId) -> bool {
    !matches!(item, TopBarItemId::Right(TopBarSystemItem::Search))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_bar_hlsl_shaders_compile_cleanly() {
        let compiled = bar_shaders();
        assert!(
            compiled.is_ok(),
            "menu_bar_glass.hlsl failed to compile: {compiled:?}"
        );
    }

    #[test]
    fn search_is_excluded_from_hover_scrub_targets() {
        assert!(!is_scrubbable_top_bar_item(TopBarItemId::Right(
            TopBarSystemItem::Search
        )));
        assert!(is_scrubbable_top_bar_item(TopBarItemId::Right(
            TopBarSystemItem::Network
        )));
        assert!(is_scrubbable_top_bar_item(TopBarItemId::Right(
            TopBarSystemItem::ControlCenter
        )));
        assert!(is_scrubbable_top_bar_item(TopBarItemId::Left(
            TopBarMenuKind::File
        )));
    }
}

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::time::Instant;

use shell_core::{DockTheme, DockThemeMode, ScreenRect};
use tidal_glass::math::{Spring1D, Spring2D, SpringParams, Vec2};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC,
    D3D11_COMPARISON_NEVER, D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, D3D11_SAMPLER_DESC,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
    ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
use windows::core::{Error, Interface, PCSTR, Result, s};

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{CaptureFrame, CropLock, DockCapture, SharedCrop, intersection};

const MAX_CAPTURE_MARGIN: u32 = 24;
const CAPTURE_PADDING_DIPS: f32 = 7.189;
const HLSL: &str = include_str!("dock_glass.hlsl");

fn dock_capture_rect(
    canvas: ScreenRect,
    [x, y, w, h]: [f32; 4],
    scale: f32,
    blur: f32,
    mode: DockThemeMode,
) -> ScreenRect {
    let margin = (CAPTURE_PADDING_DIPS * scale + blur + 2.0).ceil() as i32;
    // Include the liquid bulge above the pill. The light Dock also reserves its full
    // width so the GPU can refract the expanding pill using an already captured frame.
    let pull = (16.0 * scale).ceil() as i32;
    let (left, right) = match mode {
        DockThemeMode::Light => (-margin, canvas.width + margin),
        DockThemeMode::Dark => (
            x.floor() as i32 - margin - pull,
            (x + w).ceil() as i32 + margin + pull,
        ),
    };
    let top = y.floor() as i32 - margin - pull;
    ScreenRect::new(
        canvas.x + left,
        canvas.y + top,
        right - left,
        (y + h).ceil() as i32 + margin - top,
    )
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default, PartialEq)]
struct Constants {
    pill: [f32; 4],
    geometry: [f32; 4],
    optics: [f32; 4],
    lighting: [f32; 4],
    tint: [f32; 4],
    crop: [f32; 4],
    sampling: [f32; 4],
    hover: [f32; 4],
}

struct HoverMotion {
    point: Spring2D,
    amount: Spring1D,
    last_tick: Option<Instant>,
}

impl HoverMotion {
    const SPRING: SpringParams = SpringParams {
        stiffness: 370.0,
        damping: 32.0,
    };

    fn new() -> Self {
        Self {
            point: Spring2D::new(Vec2::ZERO),
            amount: Spring1D::new(0.0),
            last_tick: None,
        }
    }

    fn point_at(&mut self, point: Vec2, pressed: bool) {
        if self.amount.target == 0.0 && self.amount.is_settled() {
            self.point = Spring2D::new(point);
        } else {
            self.point.set_target(point);
        }
        self.amount.set_target(1.0);
        if pressed {
            self.amount.velocity += 2.0;
        }
    }

    fn is_moving(&self) -> bool {
        !self.amount.is_settled()
            || (self.amount.target > 0.0
                && (!self.point.x.is_settled() || !self.point.y.is_settled()))
    }

    fn step(&mut self, now: Instant) {
        let dt = self.last_tick.replace(now).map_or(1.0 / 120.0, |last| {
            (now - last).as_secs_f32().clamp(0.001, 0.032)
        });
        self.point.step(dt, Self::SPRING);
        self.amount.step(dt, Self::SPRING);
        if !self.is_moving() {
            self.last_tick = None;
        }
    }

    fn uniform(&self, pill: [f32; 4]) -> [f32; 4] {
        let amount = self.amount.value.clamp(0.0, 1.0);
        if amount <= 0.001 {
            return [0.0; 4];
        }
        let [center_x, center_y, half_w, half_h] = pill;
        let point = self.point.value();
        let velocity = self.point.x.velocity.hypot(self.point.y.velocity);
        [
            (0.5 + (point.x - center_x) / (2.0 * half_w.max(1.0))).clamp(0.0, 1.0),
            (0.5 + (point.y - center_y) / (2.0 * half_h.max(1.0))).clamp(0.0, 1.0),
            amount,
            (velocity / 950.0 + self.amount.velocity.abs() * 0.06).min(1.0),
        ]
    }
}

pub(crate) struct Texture {
    pub(crate) texture: ID3D11Texture2D,
    pub(crate) view: ID3D11ShaderResourceView,
    size: (u32, u32),
}

impl Texture {
    pub(crate) fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let mut texture = None;
        let mut view = None;
        // SAFETY: Both resources are created on the Dock's GPU. No CPU mapping is permitted.
        unsafe {
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: size.0,
                    Height: size.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            let texture = texture.ok_or(E_FAIL)?;
            device.CreateShaderResourceView(&texture, None, Some(&mut view))?;
            Ok(Self {
                texture,
                view: view.ok_or(E_FAIL)?,
                size,
            })
        }
    }
}

pub(crate) struct Program {
    pub(crate) vertex: ID3D11VertexShader,
    pub(crate) pixel: ID3D11PixelShader,
    pub(crate) sampler: ID3D11SamplerState,
    pub(crate) constants: ID3D11Buffer,
}

impl Program {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let vs = compile(s!("dock_vertex"), s!("vs_4_0"))?;
        let ps = compile(s!("dock_pixel"), s!("ps_4_0"))?;
        Self::from_shaders(device, &vs, &ps, size_of::<Constants>() as u32)
    }

    pub(crate) fn from_shaders(
        device: &ID3D11Device,
        vs: &ID3DBlob,
        ps: &ID3DBlob,
        constant_bytes: u32,
    ) -> Result<Self> {
        let (mut vertex, mut pixel, mut sampler, mut constants) = (None, None, None, None);
        // SAFETY: The compiled blobs remain alive through shader creation.
        unsafe {
            device.CreateVertexShader(blob_bytes(vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(blob_bytes(ps), None, Some(&mut pixel))?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                    AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                    AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxAnisotropy: 1,
                    MaxLOD: 0.0,
                    ..Default::default()
                },
                Some(&mut sampler),
            )?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: constant_bytes,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut constants),
            )?;
        }
        Ok(Self {
            vertex: vertex.ok_or(E_FAIL)?,
            pixel: pixel.ok_or(E_FAIL)?,
            sampler: sampler.ok_or(E_FAIL)?,
            constants: constants.ok_or(E_FAIL)?,
        })
    }
}

pub(crate) fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    // SAFETY: The returned slice is borrowed from this live compiler-owned blob.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

pub(crate) fn compile(entry: PCSTR, profile: PCSTR) -> Result<ID3DBlob> {
    compile_source(HLSL, s!("dock_glass.hlsl"), entry, profile)
}

pub(crate) fn compile_source(
    source: &str,
    name: PCSTR,
    entry: PCSTR,
    profile: PCSTR,
) -> Result<ID3DBlob> {
    let (mut program, mut diagnostics) = (None, None);
    // SAFETY: The compiler receives a static HLSL source, valid C strings and owned out-pointers.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            name,
            None,
            None,
            entry,
            profile,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut program,
            Some(&mut diagnostics),
        )
    };
    if let Err(error) = result {
        if let Some(blob) = diagnostics {
            return Err(Error::new(
                error.code(),
                String::from_utf8_lossy(blob_bytes(&blob)),
            ));
        }
        return Err(error);
    }
    program.ok_or_else(|| E_FAIL.into())
}

pub(crate) struct RenderCrop {
    pub(crate) shared: Arc<SharedCrop>,
    pub(crate) view: ID3D11ShaderResourceView,
    pub(crate) mutex: IDXGIKeyedMutex,
}

impl RenderCrop {
    pub(crate) fn open(device: &ID3D11Device, shared: &Arc<SharedCrop>) -> Result<Self> {
        let texture = shared.open(device)?;
        let mut view = None;
        // SAFETY: The crop was opened on the presenting device with shader access.
        unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view))? };
        Ok(Self {
            shared: Arc::clone(shared),
            view: view.ok_or(E_FAIL)?,
            mutex: texture.cast()?,
        })
    }
}

pub(crate) struct GpuDockGlass {
    // The worker must stop before the window and its device are released.
    capture: Option<DockCapture>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    target: Option<ID3D11RenderTargetView>,
    surface: DCompWindowSurface,
    program: Program,
    overlay: Texture,
    crops: [Option<RenderCrop>; 2],
    canvas: ScreenRect,
    constants: Constants,
    uploaded: Option<Constants>,
    hover: HoverMotion,
    retry_present: bool,
}

impl GpuDockGlass {
    pub(crate) fn new(
        ctx: &DCompContext,
        hwnd: HWND,
        canvas: ScreenRect,
        excluded: bool,
    ) -> Result<Self> {
        let device = ctx.device();
        let size = (canvas.width.max(1) as u32, canvas.height.max(1) as u32);
        let program = Program::new(device)?;
        let overlay = Texture::new(device, size)?;
        let surface = ctx
            .create_surface(hwnd, size.0, size.1, false)
            .ok_or(E_FAIL)?;
        let capture = if excluded {
            // SAFETY: The capture device uses the same adapter as the presentation device.
            let adapter = unsafe { ctx.dxgi_device()?.GetAdapter()? };
            Some(
                DockCapture::start(hwnd, adapter)
                    .map_err(|error| Error::new(E_FAIL, error.to_string()))?,
            )
        } else {
            None
        };
        let mut glass = Self {
            capture,
            device: device.clone(),
            context: ctx.immediate_context().clone(),
            target: None,
            surface,
            program,
            overlay,
            crops: [None, None],
            canvas,
            constants: Constants::default(),
            uploaded: None,
            hover: HoverMotion::new(),
            retry_present: false,
        };
        glass.create_target()?;
        Ok(glass)
    }

    fn create_target(&mut self) -> Result<()> {
        let backbuffer = self.surface.backbuffer()?;
        // SAFETY: The RTV uses the format of the premultiplied composition swap chain.
        unsafe {
            self.device
                .CreateRenderTargetView(&backbuffer, None, Some(&mut self.target))
        }
    }

    pub(crate) fn present_scene(
        &mut self,
        canvas: ScreenRect,
        [x, y, w, h]: [f32; 4],
        radius: f32,
        theme: &DockTheme,
        overlay: &[u32],
    ) -> Result<()> {
        let size = (canvas.width.max(1) as u32, canvas.height.max(1) as u32);
        if overlay.len() < (size.0 as usize * size.1 as usize) {
            return Err(E_INVALIDARG.into());
        }
        if self.overlay.size != size {
            // SAFETY: Unbind and release the old RTV before ResizeBuffers.
            unsafe { self.context.OMSetRenderTargets(None, None) };
            self.target = None;
            if !self.surface.resize_if_needed(size.0, size.1) {
                return Err(E_FAIL.into());
            }
            self.overlay = Texture::new(&self.device, size)?;
        }
        if self.target.is_none() {
            self.create_target()?;
        }
        self.canvas = canvas;
        let scale = (h / 60.0).clamp(0.75, 2.5);
        let (tint, frost, blur_dips) = match theme.mode {
            DockThemeMode::Light => ([0.97, 0.97, 0.97, 0.045], 0.12, 1.20),
            DockThemeMode::Dark => ([0.055, 0.055, 0.055, 0.055], 0.0, 0.78),
        };
        let blur = blur_dips * scale;
        if let Some(capture) = &self.capture {
            capture.request(
                dock_capture_rect(canvas, [x, y, w, h], scale, blur, theme.mode),
                (
                    size.0 + MAX_CAPTURE_MARGIN * 2,
                    size.1 + MAX_CAPTURE_MARGIN * 2,
                ),
            );
        }

        self.constants.pill = [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5];
        self.constants.hover = self.hover.uniform(self.constants.pill);
        self.constants.geometry = [radius, 1.0, scale, 30.0 * scale];
        self.constants.optics = [1.52, 0.18, blur, frost];
        self.constants.lighting = [
            -0.60,
            -0.80,
            theme.pill_specular_intensity * 2.75,
            theme.pill_shadow_opacity,
        ];
        self.constants.tint = tint;
        // SAFETY: Uploads the existing premultiplied icons and labels. Desktop pixels
        // never participate in this CPU upload.
        unsafe {
            self.context.UpdateSubresource(
                &self.overlay.texture,
                0,
                None,
                overlay.as_ptr().cast(),
                size.0 * 4,
                0,
            );
        }
        self.present_latest(false)
    }

    pub(crate) fn present_backdrop(&mut self) -> Result<()> {
        self.present_latest(true)
    }

    pub(crate) fn point_at(&mut self, x: f32, y: f32, pressed: bool) {
        self.hover.point_at(Vec2::new(x, y), pressed);
    }

    pub(crate) fn release_pointer(&mut self) {
        self.hover.amount.set_target(0.0);
    }

    pub(crate) fn needs_animation(&self) -> bool {
        self.retry_present || self.hover.is_moving()
    }

    pub(crate) fn advance_interaction(&mut self) -> bool {
        if self.hover.is_moving() {
            self.hover.step(Instant::now());
            let next = self.hover.uniform(self.constants.pill);
            if next != self.constants.hover {
                self.constants.hover = next;
                return true;
            }
        }
        self.retry_present
    }

    pub(crate) fn present_interaction(&mut self) -> Result<()> {
        self.present_latest(false)
    }

    fn present_latest(&mut self, only_new_capture: bool) -> Result<()> {
        let capture = self.capture.take();
        let drawn = match &capture {
            Some(capture) => capture.with_frame(only_new_capture, |frame| self.draw(frame)),
            None if !only_new_capture => Some(self.draw(None)),
            None => None,
        };
        self.capture = capture;
        if let Some(drawn) = drawn {
            self.retry_present = false;
            if drawn? {
                self.surface.present_gpu()?;
            } else {
                // The capture notification was consumed, but its pixels have yet to be shown.
                self.retry_present = true;
            }
        }
        Ok(())
    }

    fn draw(&mut self, frame: Option<&CaptureFrame>) -> Result<bool> {
        let frame = frame.filter(|frame| !intersection(self.canvas, frame.region).is_empty());
        let desktop = if let Some(frame) = frame {
            let slot = &mut self.crops[frame.slot];
            if slot
                .as_ref()
                .is_none_or(|crop| !Arc::ptr_eq(&crop.shared, &frame.crop))
            {
                *slot = Some(RenderCrop::open(&self.device, &frame.crop)?);
            }
            slot.as_ref().map(|crop| (frame, crop))
        } else {
            None
        };
        let Some(target) = &self.target else {
            return Err(E_FAIL.into());
        };
        let (width, height) = self.overlay.size;
        let mut constants = self.constants;
        let _lock = if let Some((frame, crop)) = desktop {
            let Some(lock) = CropLock::acquire(&crop.mutex)? else {
                return Ok(false);
            };
            let region = frame.region;
            constants.crop = [
                (region.x - self.canvas.x) as f32,
                (region.y - self.canvas.y) as f32,
                region.width as f32,
                region.height as f32,
            ];
            constants.sampling = [
                1.0 / crop.shared.size.0 as f32,
                1.0 / crop.shared.size.1 as f32,
                frame.rotation as f32,
                1.0,
            ];
            Some(lock)
        } else {
            None
        };
        // SAFETY: The Dock's UI thread is the sole owner of the immediate context. The
        // RTV, SRVs and constant buffer all come from its device and outlive this draw.
        unsafe {
            if self.uploaded != Some(constants) {
                self.context.UpdateSubresource(
                    &self.program.constants,
                    0,
                    None,
                    (&raw const constants).cast::<c_void>(),
                    0,
                    0,
                );
                self.uploaded = Some(constants);
            }
            self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: width as f32,
                Height: height as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            self.context
                .OMSetRenderTargets(Some(&[Some(target.clone())]), None);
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
                    desktop.map(|(_, crop)| crop.view.clone()),
                    Some(self.overlay.view.clone()),
                ]),
            );
            self.context.Draw(3, 0);
            self.context.PSSetShaderResources(0, Some(&[None, None]));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn light_crop_covers_the_full_hover_width_before_the_pill_expands() {
        let canvas = ScreenRect::new(-800, 300, 580, 180);
        let resting = [125.0, 88.0, 330.0, 66.0];
        let expanded = [10.0, 88.0, 560.0, 66.0];
        let scale = 1.1;
        let blur = 1.20 * scale;
        let region = dock_capture_rect(canvas, resting, scale, blur, DockThemeMode::Light);

        assert_eq!(
            region,
            dock_capture_rect(canvas, expanded, scale, blur, DockThemeMode::Light)
        );
        assert!(region.x < canvas.x && region.right() > canvas.right());
        assert!(region.y < canvas.y + 88 && region.bottom() > canvas.y + 154);
    }

    #[test]
    fn hover_tracks_pointer_motion_and_releases_to_idle() {
        let mut hover = HoverMotion::new();
        let mut now = Instant::now();
        let pill = [200.0, 88.0, 150.0, 30.0];
        hover.point_at(Vec2::new(110.0, 74.0), false);
        for _ in 0..100 {
            now += Duration::from_millis(8);
            hover.step(now);
        }
        let [x, y, amount, speed] = hover.uniform(pill);
        assert!((x - 0.2).abs() < 1e-6 && (y - (0.5 - 14.0 / 60.0)).abs() < 1e-6);
        assert_eq!((amount, speed), (1.0, 0.0));
        assert!(!hover.is_moving());

        hover.point_at(Vec2::new(290.0, 74.0), false);
        now += Duration::from_millis(8);
        hover.step(now);
        let [x, _, _, speed] = hover.uniform(pill);
        assert!((0.2..0.8).contains(&x));
        assert!(speed > 0.0);

        hover.amount.set_target(0.0);
        for _ in 0..100 {
            now += Duration::from_millis(8);
            hover.step(now);
        }
        assert_eq!(hover.uniform(pill), [0.0; 4]);
        assert!(!hover.is_moving());
    }
}

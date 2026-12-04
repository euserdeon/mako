use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::time::Instant;

use shell_core::{DockTheme, ScreenRect};
use tidal_glass::math::{Spring1D, Spring2D, SpringParams, Vec2};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BUFFER_DESC, D3D11_COMPARISON_NEVER, D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
    D3D11_SAMPLER_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_VIEWPORT, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader,
    ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D,
    ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
use windows::core::{Error, Interface, PCSTR, Result, s};

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{
    CaptureBackend, CaptureFrame, CaptureSource, CropLock, DockCapture, SharedCrop, intersection,
};
use crate::probe_dwm_visual::{capture_log, set_excluded_from_live_preview};

const MAX_CAPTURE_MARGIN: u32 = 24;
const CAPTURE_PADDING_DIPS: f32 = 7.189;
const MAX_ADAPTIVE_BLUR_FACTOR: f32 = 1.35;
const ADAPTATION_SECONDS: f32 = 0.14;
const HLSL: &str = include_str!("dock_glass.hlsl");

fn dock_capture_rect(
    canvas: ScreenRect,
    [_, y, _, h]: [f32; 4],
    scale: f32,
    blur: f32,
) -> ScreenRect {
    let margin = (CAPTURE_PADDING_DIPS * scale + blur + 2.0).ceil() as i32;
    // Include the liquid bulge and reserve the full hover width before the pill expands.
    let pull = (16.0 * scale).ceil() as i32;
    let top = y.floor() as i32 - margin - pull;
    ScreenRect::new(
        canvas.x - margin,
        canvas.y + top,
        canvas.width + margin * 2,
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
    cursor: [f32; 4],
    appearance: [f32; 4],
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
        Self::with_format(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, 0)
    }

    fn with_format(
        device: &ID3D11Device,
        size: (u32, u32),
        format: DXGI_FORMAT,
        extra_bind: i32,
    ) -> Result<Self> {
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
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | extra_bind) as u32,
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

struct LuminanceTarget {
    texture: ID3D11ShaderResourceView,
    target: ID3D11RenderTargetView,
}

impl LuminanceTarget {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let texture = Texture::with_format(
            device,
            (1, 1),
            DXGI_FORMAT_R16G16_FLOAT,
            D3D11_BIND_RENDER_TARGET.0,
        )?;
        let mut target = None;
        // SAFETY: The texture was created with render-target and shader-resource access.
        unsafe { device.CreateRenderTargetView(&texture.texture, None, Some(&mut target))? };
        Ok(Self {
            texture: texture.view,
            target: target.ok_or(E_FAIL)?,
        })
    }
}

/// Each texel stores a transition's starting and target luminance on the GPU.
struct LuminanceMeter {
    shader: ID3D11PixelShader,
    targets: [LuminanceTarget; 2],
    current: usize,
    serial: Option<u64>,
    started: Option<Instant>,
}

impl LuminanceMeter {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let bytecode = compile(s!("dock_luminance"), s!("ps_4_0"))?;
        let mut shader = None;
        // SAFETY: The compiled shader bytecode remains alive through creation.
        unsafe { device.CreatePixelShader(blob_bytes(&bytecode), None, Some(&mut shader))? };
        Ok(Self {
            shader: shader.ok_or(E_FAIL)?,
            targets: [LuminanceTarget::new(device)?, LuminanceTarget::new(device)?],
            current: 0,
            serial: None,
            started: None,
        })
    }

    fn progress(&self, now: Instant) -> f32 {
        let Some(started) = self.started else {
            return 1.0;
        };
        let t = ((now - started).as_secs_f32() / ADAPTATION_SECONDS).min(1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn update(
        &mut self,
        context: &ID3D11DeviceContext,
        program: &Program,
        (frame, crop): (&CaptureFrame, &RenderCrop),
        mut constants: Constants,
        now: Instant,
    ) -> bool {
        if self.serial == Some(frame.serial) {
            return false;
        }
        let next = 1 - self.current;
        let previous = self
            .serial
            .map(|_| self.targets[self.current].texture.clone());
        constants.appearance[1] = u8::from(previous.is_some()).into();
        constants.appearance[2] = self.progress(now);
        // SAFETY: The Dock holds the desktop crop's keyed lock. The previous luminance
        // texture is distinct from this pass's one-pixel render target.
        unsafe {
            context.UpdateSubresource(
                &program.constants,
                0,
                None,
                (&raw const constants).cast(),
                0,
                0,
            );
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: 1.0,
                Height: 1.0,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            context.OMSetRenderTargets(Some(&[Some(self.targets[next].target.clone())]), None);
            context.PSSetShader(&self.shader, None);
            context.PSSetShaderResources(0, Some(&[Some(crop.view.clone()), None, previous]));
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None, None]));
        }
        self.started = self.serial.map(|_| now);
        self.serial = Some(frame.serial);
        self.current = next;
        true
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
    luminance: Option<Result<LuminanceMeter>>,
    adapting: bool,
}

impl GpuDockGlass {
    pub(crate) fn new(
        ctx: &DCompContext,
        hwnd: HWND,
        input_hwnd: HWND,
        canvas: ScreenRect,
    ) -> Result<Self> {
        let device = ctx.device();
        let size = (canvas.width.max(1) as u32, canvas.height.max(1) as u32);
        let program = Program::new(device)?;
        let overlay = Texture::new(device, size)?;
        let surface = ctx
            .create_surface(hwnd, size.0, size.1, false)
            .ok_or(E_FAIL)?;
        // SAFETY: The capture device uses the same adapter as the presentation device.
        let adapter = unsafe { ctx.dxgi_device()?.GetAdapter()? };
        let capture = match DockCapture::start_preferred(hwnd, &[input_hwnd], adapter) {
            Ok(cap) if cap.backend() == CaptureBackend::DwmVisual => {
                // Keep the Dock in WDA_NONE so external capture tools (OBS, Lightshot,
                // PrintScreen, Snipping Tool) see it natively, while DWM excludes it from
                // its own shared backdrop visual via phwndsExclude + WCA_EXCLUDED_FROM_LIVEPREVIEW.
                // SAFETY: Both HWNDs belong to this process.
                let (mut aff, mut input_aff) = (u32::MAX, u32::MAX);
                unsafe {
                    let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
                    let _ = SetWindowDisplayAffinity(input_hwnd, WDA_NONE);
                    let _ = GetWindowDisplayAffinity(hwnd, &mut aff);
                    let _ = GetWindowDisplayAffinity(input_hwnd, &mut input_aff);
                }
                let wca_ok = set_excluded_from_live_preview(hwnd, true);
                let _ = set_excluded_from_live_preview(input_hwnd, true);
                capture_log(&format!(
                    "dock_init: backend=DWM_SHARED_VISUAL dock_hwnd={:?} affinity={aff} input_affinity={input_aff} wca_live_exclude={wca_ok}",
                    hwnd.0
                ));
                Some(cap)
            }
            Ok(cap) => {
                // Automatic DXGI Desktop Duplication fallback requires WDA_EXCLUDEFROMCAPTURE
                // to prevent a feedback loop.
                // SAFETY: `hwnd` belongs to this process.
                let set_ok = unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok();
                let mut aff = u32::MAX;
                unsafe {
                    let _ = GetWindowDisplayAffinity(hwnd, &mut aff);
                }
                capture_log(&format!(
                    "dock_init: backend=DXGI_FALLBACK dock_hwnd={:?} affinity={aff} exclude_ok={set_ok}",
                    hwnd.0
                ));
                set_ok.then_some(cap)
            }
            Err(err) => {
                capture_log(&format!(
                    "dock_init: backend=NONE reason=capture_start_failed({err}) dock_hwnd={:?}",
                    hwnd.0
                ));
                None
            }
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
            luminance: None,
            adapting: false,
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
        let level = theme.tint_level;
        let dark = theme.mode.is_dark();
        let tint = if dark {
            [0.055, 0.055, 0.055, 0.0]
        } else {
            [
                0.97,
                0.97,
                0.97,
                0.045 * (level / theme.mode.default_tint_level()).min(1.0),
            ]
        };
        let adaptive = theme.mode.is_dynamic() && level > 0.0 && self.capture.is_some();
        if adaptive && self.luminance.is_none() {
            self.luminance = Some(LuminanceMeter::new(&self.device));
        }
        let blur = theme.gpu_blur_dips() * scale;
        if let Some(capture) = &self.capture {
            let max_blur = if adaptive {
                blur * MAX_ADAPTIVE_BLUR_FACTOR
            } else {
                blur
            };
            capture.request(
                dock_capture_rect(canvas, [x, y, w, h], scale, max_blur),
                (
                    size.0 + MAX_CAPTURE_MARGIN * 2,
                    size.1 + MAX_CAPTURE_MARGIN * 2,
                ),
            );
        }

        self.constants.pill = [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5];
        self.constants.hover = self.hover.uniform(self.constants.pill);
        self.constants.geometry = [radius, 1.0, scale, 30.0 * scale];
        self.constants.optics = [1.52, 0.18, blur, level];
        self.constants.lighting = [
            -0.60,
            -0.80,
            theme.pill_specular_intensity * 2.75,
            theme.pill_shadow_opacity,
        ];
        self.constants.tint = tint;
        self.constants.appearance = [
            u8::from(dark).into(),
            u8::from(adaptive).into(),
            1.0,
            theme.flat_glass_opacity(),
        ];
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

    pub(crate) fn capture_source(&self) -> Option<CaptureSource> {
        self.capture.as_ref().map(DockCapture::source)
    }

    pub(crate) fn point_at(&mut self, x: f32, y: f32, pressed: bool) {
        self.hover.point_at(Vec2::new(x, y), pressed);
    }

    pub(crate) fn release_pointer(&mut self) {
        self.hover.amount.set_target(0.0);
    }

    pub(crate) fn needs_animation(&self) -> bool {
        self.retry_present || self.adapting || self.hover.is_moving()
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
        self.retry_present || self.adapting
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
        let frame = frame.filter(|frame| {
            !intersection(self.canvas, frame.region).is_empty() && frame.cursor != frame.region
        });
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
            if !frame.cursor.is_empty() {
                constants.cursor = [
                    (frame.cursor.x - self.canvas.x) as f32,
                    (frame.cursor.y - self.canvas.y) as f32,
                    (frame.cursor.right() - self.canvas.x) as f32,
                    (frame.cursor.bottom() - self.canvas.y) as f32,
                ];
            }
            Some(lock)
        } else {
            None
        };
        // SAFETY: The Dock owns this immediate context and all bound resources.
        unsafe {
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.program.vertex, None);
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            self.context
                .PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
        }
        let mut measured = None;
        self.adapting = false;
        if constants.appearance[1] > 0.0
            && let (Some(desktop), Some(Ok(meter))) = (desktop, self.luminance.as_mut())
        {
            let now = Instant::now();
            if meter.update(&self.context, &self.program, desktop, constants, now) {
                self.uploaded = None;
            }
            constants.appearance[2] = meter.progress(now);
            self.adapting = constants.appearance[2] < 1.0;
            measured = Some(meter.targets[meter.current].texture.clone());
        } else {
            constants.appearance[1] = 0.0;
        }
        // SAFETY: The capture lock still covers all reads from the borrowed crop.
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
            self.context.PSSetShader(&self.program.pixel, None);
            self.context.PSSetShaderResources(
                0,
                Some(&[
                    desktop.map(|(_, crop)| crop.view.clone()),
                    Some(self.overlay.view.clone()),
                    measured,
                ]),
            );
            self.context.Draw(3, 0);
            self.context
                .PSSetShaderResources(0, Some(&[None, None, None]));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn crop_covers_the_full_hover_width_before_the_pill_expands() {
        let canvas = ScreenRect::new(-800, 300, 580, 180);
        let resting = [125.0, 88.0, 330.0, 66.0];
        let expanded = [10.0, 88.0, 560.0, 66.0];
        let scale = 1.1;
        let blur = 1.20 * scale;
        let region = dock_capture_rect(canvas, resting, scale, blur);

        assert_eq!(region, dock_capture_rect(canvas, expanded, scale, blur));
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

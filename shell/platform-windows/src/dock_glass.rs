use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::time::Instant;

use shell_core::{AccentColor, DockPosition, DockTheme, IconBitmap, ScreenRect};
use tidal_glass::math::{Spring1D, Spring2D, SpringParams, Vec2};
use windows::Win32::Foundation::{E_FAIL, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::{
    D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile, D3DCreateBlob,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_SRV_DIMENSION_TEXTURE2D, ID3DBlob,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_BLEND_OP_REV_SUBTRACT, D3D11_BLEND_ZERO,
    D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER,
    D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_SAMPLER_DESC,
    D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SHADER_RESOURCE_VIEW_DESC_0, D3D11_TEX2D_SRV,
    D3D11_TEXTURE_ADDRESS_BORDER, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Buffer, ID3D11Device,
    ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView, ID3D11SamplerState,
    ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIKeyedMutex;
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowDisplayAffinity, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};
use windows::core::{Error, Interface, PCSTR, Result, s};

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{
    CROP_SLOTS, CaptureBackend, CaptureFrame, CapturePace, CaptureSource, CropLock, DockCapture,
    SharedCrop, intersection, watched_around,
};
use crate::glass_blur::{Backdrop, GlassBlur};
use crate::gpu::Gpu;
use crate::glass_menu::gpu::GlassTile;
use crate::launcher::docks::{Pouring, pouring_on};
use crate::probe_dwm_visual::{capture_log, set_excluded_from_live_preview};

const MAX_CAPTURE_MARGIN: u32 = 24;
const CAPTURE_PADDING_DIPS: f32 = 7.189;
const MAX_ADAPTIVE_BLUR_FACTOR: f32 = 1.35;
const ADAPTATION_SECONDS: f32 = 0.14;
const HLSL: &str = include_str!("dock_glass.hlsl");

/// The part of the desktop behind a Dock whose pill is `slid` px below where it rests. It is the
/// one at rest all the way: the glass of a Dock sliding off the display sees nothing else, and a
/// part that went with it would leave the display. Nothing would be captured for it, and the Dock
/// would come back with the desktop of when it left.
fn dock_capture_rect(
    canvas: ScreenRect,
    [x, y, w, h]: [f32; 4],
    slid: (f32, f32),
    scale: f32,
    blur: f32,
    position: DockPosition,
) -> ScreenRect {
    let x = x - slid.0;
    let y = y - slid.1;
    let margin = (CAPTURE_PADDING_DIPS * scale + blur + 2.0).ceil() as i32;
    let pull = (16.0 * scale).ceil() as i32;
    match position {
        DockPosition::Bottom => {
            let top = y.floor() as i32 - margin - pull;
            ScreenRect::new(
                canvas.x - margin,
                canvas.y + top,
                canvas.width + margin * 2,
                (y + h).ceil() as i32 + margin - top,
            )
        }
        DockPosition::Left => {
            let left = x.floor() as i32 - margin;
            let right = (x + w).ceil() as i32 + margin + pull;
            ScreenRect::new(
                canvas.x + left,
                canvas.y - margin,
                (right - left).max(1),
                canvas.height + margin * 2,
            )
        }
        DockPosition::Right => {
            let left = x.floor() as i32 - margin - pull;
            let right = (x + w).ceil() as i32 + margin;
            ScreenRect::new(
                canvas.x + left,
                canvas.y - margin,
                (right - left).max(1),
                canvas.height + margin * 2,
            )
        }
    }
}

/// The part of `crop` (`dock_capture_rect`) that a glass at `pill` reads: what changes beside it
/// is no reason to draw. The crop is there for all the Dock may come to cover with the pointer over
/// it; the glass at rest covers much less. A glass that grows finds more of it watched a little
/// before it is there.
fn watched_rect(
    crop: ScreenRect,
    canvas: ScreenRect,
    [x, y, w, h]: [f32; 4],
    scale: f32,
    blur: f32,
    position: DockPosition,
) -> ScreenRect {
    // The Dock's lens looks inward and smears nothing: only its blur reads beside it.
    let reach = (CAPTURE_PADDING_DIPS + 16.0) * scale + blur * 4.0 + 2.0;
    let along = |start: f32, length: f32, origin: i32| {
        let from = origin + (start - reach).floor() as i32;
        let to = origin + (start + length + reach).ceil() as i32;
        (from, to - from)
    };
    let part = match position {
        DockPosition::Bottom => {
            let (left, width) = along(x, w, canvas.x);
            ScreenRect::new(left, crop.y, width, crop.height)
        }
        DockPosition::Left | DockPosition::Right => {
            let (top, height) = along(y, h, canvas.y);
            ScreenRect::new(crop.x, top, crop.width, height)
        }
    };
    intersection(watched_around(part), crop)
}

/// How far from a glass what is behind is still bent or blurred (a deviation of `blur`) into it.
/// At the lip of its bevel the shaders blur up to seven times as far (`bevel_smear`), and read a tap
/// and a half of that away.
pub(crate) fn glass_reach(scale: f32, blur: f32) -> f32 {
    (CAPTURE_PADDING_DIPS + 16.0) * scale + blur * 10.0 + 2.0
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
    material: [f32; 4],
    /// How much of what is behind is blurred (`GlassBlur`) and how far (a deviation, in pixels),
    /// then from its pixels to a place there.
    frost: [f32; 4],
    /// The launcher pouring out of it, in the canvas: its body and its neck (centre and half
    /// size), their corners and how far they all run into one.
    pour_body: [f32; 4],
    pour_neck: [f32; 4],
    pour_fx: [f32; 4],
    /// The light on its edge (`DockTheme::edge_light`).
    dock_edge: [f32; 4],
}

impl Constants {
    /// Everything about the glass that `theme` chooses, on a pill of `radius` at `scale`.
    fn wear(
        &mut self,
        theme: &DockTheme,
        radius: f32,
        scale: f32,
        adaptive: bool,
        position: DockPosition,
    ) {
        let glass = theme.glass;
        let blur = theme.dock_blur_dips() * scale;
        let [lens_width, bend] = theme.dock_lens();
        self.geometry = [radius, 1.0, scale, bend * scale];
        self.optics = [
            glass.ior,
            glass.chromatic_dispersion,
            blur,
            theme.tint_level,
        ];
        self.lighting = [
            -0.60,
            -0.80,
            theme.pill_specular_intensity * 2.75,
            theme.dock_shadow(),
        ];
        self.tint = dock_tint(theme);
        self.appearance = [
            u8::from(theme.mode.is_dark()).into(),
            u8::from(adaptive).into(),
            1.0,
            theme.flat_glass_opacity(),
        ];
        let edge_code = match position {
            DockPosition::Bottom => 0.0,
            DockPosition::Left => 1.0,
            DockPosition::Right => 2.0,
        };
        self.material = [lens_width, glass.saturation_boost, edge_code, 0.0];
        self.dock_edge = theme.edge_light();
    }

    /// One piece of glass with the launcher pouring out of it, on a canvas at `origin`.
    fn join(&mut self, pouring: &Pouring, origin: [f32; 2]) {
        let shape = |tile: GlassTile| {
            let [x, y] = tile.center;
            [
                x - origin[0],
                y - origin[1],
                tile.half_size[0],
                tile.half_size[1],
            ]
        };
        self.pour_body = shape(pouring.body);
        self.pour_neck = shape(pouring.neck);
        self.pour_fx = [pouring.body.radius, pouring.neck.radius, pouring.blend, 0.0];
    }
}

/// How far from the Dock's pill anything of its glass is drawn, in DIPs: its shadow, and the swell
/// under the pointer, whose own shadow goes with it.
const GLASS_AROUND: f32 = 52.0;

/// The part of a canvas of `size` pixels there is any of the glass on: x, y, width and height. The
/// window is large, for magnified icons and what lies around them, and the glass a small part of it.
fn glass_area(constants: &Constants, size: (u32, u32)) -> [f32; 4] {
    let (width, height) = (size.0 as f32, size.1 as f32);
    if constants.pour_fx[2] > 0.5 {
        // The launcher's glass may be anywhere over it.
        return [0.0, 0.0, width, height];
    }
    let [x, y, half_w, half_h] = constants.pill;
    let around = GLASS_AROUND * constants.geometry[2] + 2.0;
    let (left, top) = ((x - half_w - around).floor(), (y - half_h - around).floor());
    let (right, bottom) = ((x + half_w + around).ceil(), (y + half_h + around).ceil());
    let (left, top) = (left.clamp(0.0, width), top.clamp(0.0, height));
    [left, top, right.clamp(left, width) - left, bottom.clamp(top, height) - top]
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
}

impl Texture {
    pub(crate) fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        Self::with_format(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, 0)
    }

    pub(crate) fn with_format(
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

/// The shaders compiled with the crate (`build.rs`): source, program, profile and its code.
static COMPILED: &[(&str, &str, &str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/shaders.rs"));

/// The code of a shader, as it was compiled with the crate.
fn compiled(name: PCSTR, entry: PCSTR, profile: PCSTR) -> Option<&'static [u8]> {
    // SAFETY: Every caller gives valid, static C strings.
    let asked = unsafe {
        [
            name.to_string().ok()?,
            entry.to_string().ok()?,
            profile.to_string().ok()?,
        ]
    };
    COMPILED
        .iter()
        .find(|(name, entry, profile, _)| asked == [*name, *entry, *profile])
        .map(|&(.., code)| code)
}

/// The shader `entry` of `source`: as compiled with the crate, or else compiled now, which may take
/// seconds.
pub(crate) fn compile_source(
    source: &str,
    name: PCSTR,
    entry: PCSTR,
    profile: PCSTR,
) -> Result<ID3DBlob> {
    if let Some(code) = compiled(name, entry, profile) {
        // SAFETY: The new blob is as long as the code copied into it.
        unsafe {
            let blob = D3DCreateBlob(code.len())?;
            std::ptr::copy_nonoverlapping(
                code.as_ptr(),
                blob.GetBufferPointer().cast(),
                code.len(),
            );
            return Ok(blob);
        }
    }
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

/// A single icon slot submitted for zero-CPU GPU quad rendering on the Dock.
pub struct GpuDockIcon<'a> {
    pub key: u64,
    pub generation: u64,
    pub bitmap: Option<&'a IconBitmap>,
    pub rect: [f32; 4],
    /// Its centre, its radius and its light (`DockTheme::dot_light`).
    pub dot: Option<([f32; 2], f32, f32)>,
    pub badge: Option<([f32; 2], f32, u32)>,
    pub opacity: f32,
    pub is_dragged: bool,
}

/// Complete foreground description (icons, running dots, separators) rendered on the GPU.
pub struct GpuDockOverlay<'a> {
    pub icons: &'a [GpuDockIcon<'a>],
    /// The lines between its parts, each with its light (`DockTheme::separator_light`).
    pub separators: &'a [([f32; 4], f32)],
}

#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
struct QuadConstants {
    canvas_and_mode: [f32; 4],
    rect: [f32; 4],
    color: [f32; 4],
    extra: [f32; 4],
}

struct CachedIconTexture {
    view: ID3D11ShaderResourceView,
    size: (u32, u32),
    ptr: usize,
    generation: u64,
    last_frame: u64,
}

struct DrawnIcon {
    view: Option<ID3D11ShaderResourceView>,
    rect: [f32; 4],
    dot: Option<([f32; 2], f32, f32)>,
    badge: Option<([f32; 2], f32, u32)>,
    opacity: f32,
    is_dragged: bool,
}

struct GpuForeground {
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    icon_sampler: ID3D11SamplerState,
    premul_blend: ID3D11BlendState,
    /// Takes the light it is given from what is there, where `premul_blend` adds it.
    darken_blend: ID3D11BlendState,
    cache: HashMap<u64, CachedIconTexture>,
    frame_counter: u64,
    drawn_icons: Vec<DrawnIcon>,
    separators: Vec<([f32; 4], f32)>,
}

fn argb_to_rgba_f32(argb: u32) -> [f32; 4] {
    [
        ((argb >> 16) & 0xFF) as f32 / 255.0,
        ((argb >> 8) & 0xFF) as f32 / 255.0,
        (argb & 0xFF) as f32 / 255.0,
        ((argb >> 24) & 0xFF) as f32 / 255.0,
    ]
}

impl GpuForeground {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let vs_blob = compile(s!("dock_quad_vertex"), s!("vs_4_0"))?;
        let ps_blob = compile(s!("dock_quad_pixel"), s!("ps_4_0"))?;
        let (mut vs, mut ps, mut cb, mut icon_sampler) = (None, None, None, None);
        let (mut premul_blend, mut darken_blend) = (None, None);
        let mut blend_desc = D3D11_BLEND_DESC::default();
        blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: true.into(),
            SrcBlend: D3D11_BLEND_ONE,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        // SAFETY: Compiled shader blobs and descriptors remain valid during D3D11 creation.
        unsafe {
            device.CreateVertexShader(blob_bytes(&vs_blob), None, Some(&mut vs))?;
            device.CreatePixelShader(blob_bytes(&ps_blob), None, Some(&mut ps))?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<QuadConstants>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;
            device.CreateSamplerState(
                &D3D11_SAMPLER_DESC {
                    Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                    AddressU: D3D11_TEXTURE_ADDRESS_BORDER,
                    AddressV: D3D11_TEXTURE_ADDRESS_BORDER,
                    AddressW: D3D11_TEXTURE_ADDRESS_BORDER,
                    BorderColor: [0.0, 0.0, 0.0, 0.0],
                    ComparisonFunc: D3D11_COMPARISON_NEVER,
                    MaxAnisotropy: 1,
                    MinLOD: 0.0,
                    MaxLOD: f32::MAX,
                    ..Default::default()
                },
                Some(&mut icon_sampler),
            )?;
            device.CreateBlendState(&blend_desc, Some(&mut premul_blend))?;
            let darken = &mut blend_desc.RenderTarget[0];
            darken.DestBlend = D3D11_BLEND_ONE;
            darken.BlendOp = D3D11_BLEND_OP_REV_SUBTRACT;
            darken.SrcBlendAlpha = D3D11_BLEND_ZERO;
            darken.DestBlendAlpha = D3D11_BLEND_ONE;
            device.CreateBlendState(&blend_desc, Some(&mut darken_blend))?;
        }
        Ok(Self {
            vs: vs.ok_or(E_FAIL)?,
            ps: ps.ok_or(E_FAIL)?,
            cb: cb.ok_or(E_FAIL)?,
            icon_sampler: icon_sampler.ok_or(E_FAIL)?,
            premul_blend: premul_blend.ok_or(E_FAIL)?,
            darken_blend: darken_blend.ok_or(E_FAIL)?,
            cache: HashMap::with_capacity(32),
            frame_counter: 0,
            drawn_icons: Vec::with_capacity(24),
            separators: Vec::with_capacity(2),
        })
    }

    fn upload_icon(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        icon: &IconBitmap,
    ) -> Result<ID3D11ShaderResourceView> {
        let mut tex = None;
        let mut srv = None;
        // SAFETY: Creates a mipmapped BGRA texture on the Dock GPU and generates hardware mipmaps
        // once so downscaled/magnified icons have continuous trilinear filtering with zero pop.
        unsafe {
            device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: icon.width,
                    Height: icon.height,
                    MipLevels: 0,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                    MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut tex),
            )?;
            let tex = tex.ok_or(E_FAIL)?;
            context.UpdateSubresource(
                &tex,
                0,
                None,
                icon.bgra_premul.as_ptr().cast::<c_void>(),
                icon.width * 4,
                0,
            );
            let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_SRV {
                        MostDetailedMip: 0,
                        MipLevels: u32::MAX,
                    },
                },
            };
            device.CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv))?;
            let srv = srv.ok_or(E_FAIL)?;
            context.GenerateMips(&srv);
            Ok(srv)
        }
    }

    fn update_scene(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        overlay: &GpuDockOverlay<'_>,
    ) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        let frame = self.frame_counter;
        self.separators.clear();
        self.separators.extend_from_slice(overlay.separators);
        self.drawn_icons.clear();
        self.drawn_icons.reserve(overlay.icons.len());

        for item in overlay.icons {
            let view = item.bitmap.filter(|b| b.is_valid()).and_then(|bmp| {
                let size = (bmp.width, bmp.height);
                let ptr = bmp.bgra_premul.as_ptr() as usize;
                let needs_upload = self.cache.get(&item.key).is_none_or(|entry| {
                    entry.generation != item.generation || entry.size != size || entry.ptr != ptr
                });
                if needs_upload {
                    let srv = Self::upload_icon(device, context, bmp).ok()?;
                    self.cache.insert(
                        item.key,
                        CachedIconTexture {
                            view: srv.clone(),
                            size,
                            ptr,
                            generation: item.generation,
                            last_frame: frame,
                        },
                    );
                    Some(srv)
                } else if let Some(entry) = self.cache.get_mut(&item.key) {
                    entry.last_frame = frame;
                    Some(entry.view.clone())
                } else {
                    None
                }
            });
            self.drawn_icons.push(DrawnIcon {
                view,
                rect: item.rect,
                dot: item.dot,
                badge: item.badge,
                opacity: item.opacity.clamp(0.0, 1.0),
                is_dragged: item.is_dragged,
            });
        }

        if self.cache.len() > overlay.icons.len() + 12 {
            self.cache.retain(|_, v| v.last_frame == frame);
        }
    }

    fn draw(&self, context: &ID3D11DeviceContext, canvas_size: (u32, u32)) {
        let inv_w = 1.0 / canvas_size.0.max(1) as f32;
        let inv_h = 1.0 / canvas_size.1.max(1) as f32;
        let draw_quad = |constants: &QuadConstants, srv: Option<&ID3D11ShaderResourceView>| {
            // SAFETY: Constant buffer and SRV are bound exclusively on the Dock UI thread.
            unsafe {
                context.UpdateSubresource(
                    &self.cb,
                    0,
                    None,
                    (constants as *const QuadConstants).cast::<c_void>(),
                    0,
                    0,
                );
                if let Some(srv) = srv {
                    context.PSSetShaderResources(1, Some(&[Some(srv.clone())]));
                }
                context.Draw(6, 0);
            }
        };

        // SAFETY: Switches to premultiplied alpha-blended quad shaders on the current render target.
        unsafe {
            context.VSSetShader(&self.vs, None);
            context.PSSetShader(&self.ps, None);
            context.VSSetConstantBuffers(1, Some(&[Some(self.cb.clone())]));
            context.PSSetConstantBuffers(1, Some(&[Some(self.cb.clone())]));
            context.PSSetSamplers(1, Some(&[Some(self.icon_sampler.clone())]));
            context.OMSetBlendState(&self.premul_blend, None, 0xFFFF_FFFF);
        }

        // The line between two parts, or a dot of `radius`, that adds its light or takes it.
        let draw_light = |rect: [f32; 4], radius: f32, light: f32| {
            let blend = if light < 0.0 { &self.darken_blend } else { &self.premul_blend };
            // SAFETY: the states are this foreground's own, set on the Dock's UI thread.
            unsafe { context.OMSetBlendState(blend, None, 0xFFFF_FFFF) };
            let q = QuadConstants {
                canvas_and_mode: [inv_w, inv_h, 3.0, 1.0],
                rect,
                color: [light.abs(); 4],
                extra: [0.0, 0.0, 0.0, radius],
            };
            draw_quad(&q, None);
            // SAFETY: as above.
            unsafe { context.OMSetBlendState(&self.premul_blend, None, 0xFFFF_FFFF) };
        };

        // 1. Optional separator lines (vertical on Bottom Dock, horizontal on Left/Right Docks).
        for &(rect, light) in &self.separators {
            draw_light(rect, 0.0, light);
        }

        // 2. Non-dragged icon silhouette elevation shadows under all icons.
        for icon in self.drawn_icons.iter().filter(|i| !i.is_dragged) {
            let Some(srv) = icon.view.as_ref() else {
                continue;
            };
            let [x, y, w, h] = icon.rect;
            let sw = (w + 2.0).max(1.0);
            let sh = (h + 2.0).max(1.0);
            let q = QuadConstants {
                canvas_and_mode: [inv_w, inv_h, 1.0, 3.0],
                rect: [x - 1.0, y + 2.1, sw, sh],
                color: [1.1 / sw, 1.1 / sh, 0.24 * icon.opacity, 0.0],
                extra: [0.0; 4],
            };
            draw_quad(&q, Some(srv));
        }

        // 3. Non-dragged icons with hardware trilinear mipmapping + 1px transparent border AA.
        for icon in self.drawn_icons.iter().filter(|i| !i.is_dragged) {
            let Some(srv) = icon.view.as_ref() else {
                continue;
            };
            let q = QuadConstants {
                canvas_and_mode: [inv_w, inv_h, 0.0, 1.0],
                rect: icon.rect,
                color: [0.0, 0.0, 0.0, icon.opacity],
                extra: [0.0; 4],
            };
            draw_quad(&q, Some(srv));
        }

        // 4. Running indicator dots & attention badges (suppressed on actively dragged icons).
        for icon in self.drawn_icons.iter().filter(|i| !i.is_dragged) {
            if let Some(([dx, dy], radius, light)) = icon.dot {
                draw_light([dx - radius, dy - radius, radius * 2.0, radius * 2.0], radius, light);
            }
            if let Some(([bx, by], radius, argb)) = icon.badge {
                let pad = 3.0;
                let rim_r = radius + 0.9;
                let box_r = rim_r + 1.0 + pad;
                // Crisp subtle white rim with soft drop shadow, then vibrant coral-red core.
                let rim = QuadConstants {
                    canvas_and_mode: [inv_w, inv_h, 2.0, 0.0],
                    rect: [bx - box_r, by - box_r, box_r * 2.0, box_r * 2.0],
                    color: argb_to_rgba_f32(0xEC_FFFFFF),
                    extra: [1.0, 1.1, 0x60 as f32 / 255.0, rim_r],
                };
                draw_quad(&rim, None);
                let core = QuadConstants {
                    canvas_and_mode: [inv_w, inv_h, 2.0, 0.0],
                    rect: [bx - box_r, by - box_r, box_r * 2.0, box_r * 2.0],
                    color: argb_to_rgba_f32(argb),
                    extra: [0.0, 0.0, 0.0, radius],
                };
                draw_quad(&core, None);
            }
        }

        // 5. Dragged icon floats above every neighbor and dot with a deeper elevation shadow.
        for icon in self.drawn_icons.iter().filter(|i| i.is_dragged) {
            let Some(srv) = icon.view.as_ref() else {
                continue;
            };
            let [x, y, w, h] = icon.rect;
            let sw = (w + 3.0).max(1.0);
            let sh = (h + 3.0).max(1.0);
            let shadow = QuadConstants {
                canvas_and_mode: [inv_w, inv_h, 1.0, 4.0],
                rect: [x - 1.5, y + 5.5, sw, sh],
                color: [1.4 / sw, 1.4 / sh, 0.30 * icon.opacity, 0.0],
                extra: [0.0; 4],
            };
            draw_quad(&shadow, Some(srv));
            let fg = QuadConstants {
                canvas_and_mode: [inv_w, inv_h, 0.0, 1.0],
                rect: icon.rect,
                color: [0.0, 0.0, 0.0, icon.opacity],
                extra: [0.0; 4],
            };
            draw_quad(&fg, Some(srv));
        }

        // SAFETY: Restore unblended default state and unbind SRV slot 1.
        unsafe {
            context.OMSetBlendState(None, None, 0xFFFF_FFFF);
            context.PSSetShaderResources(1, Some(&[None]));
        }
    }
}

/// The Dock glass's tint for `theme`: its colour (with the theme's accent) and how much of it.
pub(crate) fn dock_tint(theme: &DockTheme) -> [f32; 4] {
    let level = (theme.tint_level / theme.mode.default_tint_level()).min(1.0);
    let (neutral, mix) = if theme.mode.is_dark() {
        // Dark glass hardly has any tint of its own: a colour chosen for it takes more to show.
        let chosen = theme.glass.tint_color != AccentColor::Multicolor;
        (0.055, if chosen { 0.24 * level } else { 0.0 })
    } else {
        (0.97, 0.045 * level)
    };
    let [r, g, b] = theme.glass.colorize([neutral; 3], 0.42);
    [r, g, b, mix]
}

pub(crate) struct GpuDockGlass {
    // The worker must stop before the window and its device are released.
    capture: Option<DockCapture>,
    device: ID3D11Device,
    gpu: Gpu,
    target: Option<ID3D11RenderTargetView>,
    surface: DCompWindowSurface,
    program: Program,
    foreground: GpuForeground,
    canvas_size: (u32, u32),
    crops: [Option<RenderCrop>; CROP_SLOTS],
    canvas: ScreenRect,
    constants: Constants,
    uploaded: Option<Constants>,
    hover: HoverMotion,
    retry_present: bool,
    /// Frames drawn for a tick that were let go, the capture having the picture just then.
    unshown: u32,
    luminance: Option<Result<LuminanceMeter>>,
    adapting: bool,
    blur: Option<GlassBlur>,
    /// The blur the theme's own glass has: how much of it, and its deviation in pixels.
    frost: (f32, f32),
    /// The launcher on this display, as it was drawn last: one glass, over one blur.
    pouring: Pouring,
    /// The part of the crop its own glass reads (`watched_rect`); `None`: all of it.
    watched: Option<ScreenRect>,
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
        let foreground = GpuForeground::new(device)?;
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
                let set_ok =
                    unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok();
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
            gpu: ctx.gpu().clone(),
            target: None,
            surface,
            program,
            foreground,
            canvas_size: size,
            crops: std::array::from_fn(|_| None),
            canvas,
            constants: Constants::default(),
            uploaded: None,
            hover: HoverMotion::new(),
            retry_present: false,
            unshown: 0,
            luminance: None,
            adapting: false,
            blur: None,
            frost: (0.0, 0.0),
            pouring: Pouring::default(),
            watched: None,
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

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn present_scene(
        &mut self,
        canvas: ScreenRect,
        [x, y, w, h]: [f32; 4],
        slid: (f32, f32),
        position: DockPosition,
        radius: f32,
        theme: &DockTheme,
        overlay: &GpuDockOverlay<'_>,
    ) -> Result<()> {
        let size = (canvas.width.max(1) as u32, canvas.height.max(1) as u32);
        if self.canvas_size != size {
            // A turn begins with the old RTV unbound, which is released before ResizeBuffers.
            drop(self.gpu.turn());
            self.target = None;
            if !self.surface.resize_if_needed(size.0, size.1) {
                return Err(E_FAIL.into());
            }
            self.canvas_size = size;
        }
        if self.target.is_none() {
            self.create_target()?;
        }
        self.canvas = canvas;
        let scale = (w.min(h) / 60.0).clamp(0.75, 2.5);
        let adaptive = theme.mode.is_dynamic() && theme.tint_level > 0.0 && self.capture.is_some();
        if adaptive && self.luminance.is_none() {
            self.luminance = Some(LuminanceMeter::new(&self.device));
        }
        let blur = theme.dock_blur_dips() * scale;
        self.frost = (theme.dock_frost(), blur);
        if let Some(capture) = &self.capture {
            let max_blur = if adaptive {
                blur * MAX_ADAPTIVE_BLUR_FACTOR
            } else {
                blur
            };
            // A wide blur reads further past the glass than its few taps do.
            let reach = max_blur.max(self.frost.1);
            let crop = dock_capture_rect(canvas, [x, y, w, h], slid, scale, reach, position);
            // Glass that goes by the light behind it measures all of the crop.
            self.watched = (!adaptive)
                .then(|| watched_rect(crop, canvas, [x, y, w, h], scale, reach, position));
            capture.request(
                crop,
                (
                    size.0 + MAX_CAPTURE_MARGIN * 2,
                    size.1 + MAX_CAPTURE_MARGIN * 2,
                ),
            );
        }

        self.constants.pill = [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5];
        self.constants.hover = self.hover.uniform(self.constants.pill);
        self.constants
            .wear(theme, radius, scale, adaptive, position);
        let gpu = self.gpu.clone();
        let turn = gpu.turn();
        self.foreground.update_scene(&self.device, &turn, overlay);
        self.present_latest(false)
    }

    pub(crate) fn last_shown(&self) -> Option<(u32, u32)> {
        self.surface.last_shown()
    }

    /// The frames let go since the last call, for the frame log.
    pub(crate) fn take_unshown(&mut self) -> u32 {
        std::mem::take(&mut self.unshown)
    }

    pub(crate) fn present_backdrop(&mut self) -> Result<()> {
        self.present_latest(true)
    }

    pub(crate) fn refresh_capture(&self) {
        if let Some(capture) = &self.capture {
            capture.request_visual_refresh();
        }
    }

    pub(crate) fn refresh_wallpaper(&self) {
        if let Some(capture) = &self.capture {
            capture.request_wallpaper_refresh();
        }
    }

    pub(crate) fn set_suppress_live_notify(&self, suppress: bool) {
        if let Some(capture) = &self.capture {
            capture.set_suppress_notify(suppress);
        }
    }

    /// The Dock went off the screen, or is about to come back: its glass needs no desktop in
    /// between.
    pub(crate) fn set_asleep(&self, asleep: bool) {
        if let Some(capture) = &self.capture {
            capture.set_pace(if asleep {
                CapturePace::Asleep
            } else {
                CapturePace::Live
            });
        }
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

    /// Takes the launcher's glass on this display as it is now (`docks::Pouring`). Whether
    /// anything about it changed.
    pub(crate) fn follow_launcher(&mut self) -> bool {
        let middle = (
            self.canvas.x + self.canvas.width / 2,
            self.canvas.y + self.canvas.height / 2,
        );
        let now = pouring_on(middle);
        std::mem::replace(&mut self.pouring, now) != now
    }

    /// How much of what is behind is drawn blurred, and how far that blur reaches.
    fn blurred(&self) -> (f32, f32) {
        let (own, deviation) = self.frost;
        (
            own.max(self.pouring.blurred),
            deviation.max(self.pouring.blur),
        )
    }

    pub(crate) fn needs_animation(&self) -> bool {
        self.retry_present || self.adapting || self.hover.is_moving() || self.pouring.moving
    }

    pub(crate) fn advance_interaction(&mut self) -> bool {
        if self.follow_launcher() {
            if self.hover.is_moving() {
                self.hover.step(Instant::now());
                self.constants.hover = self.hover.uniform(self.constants.pill);
            }
            return true;
        }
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
        if let Some(capture) = &capture {
            // The launcher's glass may be anywhere over it.
            capture.watch(self.watched.filter(|_| self.pouring == Pouring::default()));
        }
        // All of the frame is one turn, its present too.
        let gpu = self.gpu.clone();
        let mut turn = None;
        let mut draw = |frame: Option<&CaptureFrame>| {
            let turn = turn.insert(gpu.turn());
            self.draw(turn, frame)
        };
        let drawn = match &capture {
            Some(capture) => capture.with_frame(only_new_capture, draw),
            None if !only_new_capture => Some(draw(None)),
            None => None,
        };
        self.capture = capture;
        if let Some(drawn) = drawn {
            self.retry_present = false;
            // With the graphics card busy with another program the frame is let go, not waited for:
            // all of the Dock's thread, and the panel open on it, would stand still meanwhile.
            if !drawn? || !self.surface.present_gpu_unless_busy()? {
                // The capture notification was consumed, but its pixels have yet to be shown.
                self.retry_present = true;
                self.unshown += u32::from(!only_new_capture);
            }
        }
        Ok(())
    }

    fn draw(&mut self, context: &ID3D11DeviceContext, frame: Option<&CaptureFrame>) -> Result<bool> {
        let (much, deviation) = self.blurred();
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
        let (width, height) = self.canvas_size;
        let mut constants = self.constants;
        constants.join(&self.pouring, [self.canvas.x as f32, self.canvas.y as f32]);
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
        let blurred = desktop.filter(|_| much > 0.0).and_then(|(frame, crop)| {
            let size = crop.shared.size;
            if self.blur.as_ref().is_none_or(|blur| !blur.fits(size)) {
                self.blur = GlassBlur::new(&self.device, size).ok();
            }
            let blur = self.blur.as_mut()?;
            let used = (frame.region.width as u32, frame.region.height as u32);
            let backdrop = Backdrop {
                view: &crop.view,
                size,
                used: if frame.rotation % 2 == 1 {
                    (used.1, used.0)
                } else {
                    used
                },
                turn: frame.serial as u32,
            };
            let [across, down] = blur.scale();
            constants.frost = [much, deviation, across, down];
            Some(blur.of(context, &backdrop, deviation))
        });
        // SAFETY: The context is this thread's for the frame, and the Dock owns all bound resources.
        unsafe {
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.program.vertex, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            context.PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
        }
        let mut measured = None;
        self.adapting = false;
        if constants.appearance[1] > 0.0
            && let (Some(desktop), Some(Ok(meter))) = (desktop, self.luminance.as_mut())
        {
            let now = Instant::now();
            if meter.update(context, &self.program, desktop, constants, now) {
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
                context.UpdateSubresource(
                    &self.program.constants,
                    0,
                    None,
                    (&raw const constants).cast::<c_void>(),
                    0,
                    0,
                );
                self.uploaded = Some(constants);
            }
            // The shader is run only where there is glass; its pixels keep their places.
            let [x, y, across, down] = glass_area(&constants, (width, height));
            let within = |x, y, across, down| D3D11_VIEWPORT {
                TopLeftX: x,
                TopLeftY: y,
                Width: across,
                Height: down,
                MaxDepth: 1.0,
                ..Default::default()
            };
            context.ClearRenderTargetView(target, &[0.0; 4]);
            context.RSSetViewports(Some(&[within(x, y, across, down)]));
            context.OMSetRenderTargets(Some(&[Some(target.clone())]), None);
            context.OMSetBlendState(None, None, 0xFFFF_FFFF);
            context.PSSetShader(&self.program.pixel, None);
            context.PSSetShaderResources(
                0,
                Some(&[
                    desktop.map(|(_, crop)| crop.view.clone()),
                    None,
                    measured,
                    blurred,
                ]),
            );
            context.Draw(3, 0);
            context.PSSetShaderResources(0, Some(&[None, None, None, None]));
            context.RSSetViewports(Some(&[within(0.0, 0.0, width as f32, height as f32)]));
        }
        self.foreground.draw(context, (width, height));
        Ok(true)
    }
}

/// The Dock as it is drawn over `desktop`, with the launcher pouring out of it: for the pictures.
#[cfg(test)]
pub(crate) fn dock_in_picture(
    gpu: &crate::glass_menu::gpu::tests::HeadlessMenuGpu,
    size: (u32, u32),
    desktop: &[u32],
    theme: &DockTheme,
    dock: crate::launcher::docks::DockGlass,
    pouring: &Pouring,
    scale: f32,
) -> Vec<u32> {
    let program = Program::new(gpu.device()).expect("the Dock's shaders");
    let [x, y, w, h] = dock.now;
    let (across, down) = (size.0 as f32, size.1 as f32);
    let mut constants = Constants {
        pill: [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5],
        crop: [0.0, 0.0, across, down],
        sampling: [1.0 / across, 1.0 / down, 0.0, 1.0],
        ..Constants::default()
    };
    constants.wear(
        theme,
        dock.corner_radius,
        scale,
        false,
        DockPosition::Bottom,
    );
    constants.join(pouring, [0.0, 0.0]);
    let much = theme.dock_frost().max(pouring.blurred);
    let deviation = (theme.dock_blur_dips() * scale).max(pouring.blur);
    let wanted = (much > 0.0).then_some(deviation);
    let none = vec![0; desktop.len()];
    gpu.render_with(&program, size, desktop, &none, wanted, |scale| {
        if let Some([across, down]) = scale {
            constants.frost = [much, deviation, across, down];
        }
        constants
    })
    .expect("the Dock's glass")
}

#[cfg(test)]
mod tests {
    use shell_core::{Appearance, DockThemeMode, GlassMode, GlassParameter, GlassPreset};

    use super::*;
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;

    /// None of the glass is left to be compiled as Mako starts: the first menu or launcher would
    /// stand still for it, many seconds long.
    #[test]
    fn every_shader_is_compiled_with_the_crate() {
        let started = std::time::Instant::now();
        for (name, entry, profile) in [
            (s!("menu_glass.hlsl"), s!("menu_pixel"), s!("ps_4_0")),
            (s!("dock_glass.hlsl"), s!("dock_vertex"), s!("vs_4_0")),
            (s!("dock_glass.hlsl"), s!("dock_pixel"), s!("ps_4_0")),
            (s!("dock_glass.hlsl"), s!("dock_luminance"), s!("ps_4_0")),
            (s!("dock_glass.hlsl"), s!("dock_quad_vertex"), s!("vs_4_0")),
            (s!("dock_glass.hlsl"), s!("dock_quad_pixel"), s!("ps_4_0")),
            (s!("dock_glass.hlsl"), s!("capture_changed"), s!("ps_4_0")),
            (
                s!("menu_bar_glass.hlsl"),
                s!("menubar_vertex"),
                s!("vs_4_0"),
            ),
            (s!("menu_bar_glass.hlsl"), s!("menubar_pixel"), s!("ps_4_0")),
            (
                s!("menu_bar_glass.hlsl"),
                s!("menubar_luma_sample"),
                s!("ps_4_0"),
            ),
            (s!("win_anim.hlsl"), s!("backdrop_vs"), s!("vs_4_0")),
            (s!("win_anim.hlsl"), s!("backdrop_ps"), s!("ps_4_0")),
            (s!("win_anim.hlsl"), s!("mesh_vs"), s!("vs_4_0")),
            (s!("win_anim.hlsl"), s!("mesh_ps"), s!("ps_4_0")),
            (s!("glass_blur.hlsl"), s!("blur"), s!("ps_4_0")),
            (s!("glass_ink.hlsl"), s!("behind"), s!("ps_4_0")),
            (
                s!("wallpaper_composite.hlsl"),
                s!("composite_vs"),
                s!("vs_4_0"),
            ),
            (
                s!("wallpaper_composite.hlsl"),
                s!("composite_ps"),
                s!("ps_4_0"),
            ),
        ] {
            // With no source to fall back on, only what is compiled already is there.
            let blob = compile_source("", name, entry, profile).expect("compiled with the crate");
            assert_eq!(&blob_bytes(&blob)[..4], b"DXBC");
        }
        assert!(
            started.elapsed().as_millis() < 500,
            "{:?}",
            started.elapsed()
        );
    }

    /// What the Mac's Dock makes of what is behind it, measured on captures of its whole screen (how
    /// light, `0..=1`, behind the glass and through it).
    /// With the light kept to top and foot its edge is macOS 27's too: a line of light above and
    /// below, a dark one at the sides, no shadow. (As it comes: `the_docks_edge_is_as_tahoes`.)
    #[test]
    fn the_dock_is_as_light_as_the_macs() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let size = (400u32, 160u32);
        let now = [60.0, 50.0, 280.0, 60.0];
        let dock = crate::launcher::docks::DockGlass {
            now,
            rest: now,
            corner_radius: 18.0,
            side: crate::launcher::docks::DockSide::Bottom,
        };
        let shade = |luma: f32| ((luma * 255.0).round() as u32 * 0x01_0101) | 0xFF00_0000;
        for (theme, measured) in [
            (
                DockTheme::light(),
                [(0.18, 0.346), (0.5, 0.555), (0.72, 0.698), (1.0, 0.881)],
            ),
            (
                DockTheme::dark(),
                [(0.18, 0.195), (0.5, 0.425), (0.72, 0.583), (1.0, 0.785)],
            ),
        ] {
            let mut theme = theme;
            theme.edge.light = shell_core::DockEdgeLight::TopAndFoot;
            for (behind, through) in measured {
                let desktop = vec![shade(behind); (size.0 * size.1) as usize];
                let none = Pouring::default();
                let glass = dock_in_picture(&gpu, size, &desktop, &theme, dock, &none, 1.0);
                let at = |x: u32, y: u32| {
                    let px = glass[(y * size.0 + x) as usize];
                    let a = (px >> 24) as f32 / 255.0;
                    ((px >> 8) & 0xFF) as f32 / 255.0 + behind * (1.0 - a)
                };
                let pane = at(200, 80);
                let told = format!("{:?} over {behind}", theme.mode);
                assert!(
                    (pane - through).abs() < 0.012,
                    "{told}: {pane}, the Mac's {through}"
                );
                let (above, below) = (at(200, 50), at(200, 109));
                assert!(
                    (above - below).abs() < 0.02 && above > pane + 0.06,
                    "{told}: {above} {below} {pane}"
                );
                let (beside, inside) = (at(59, 80), at(61, 80));
                assert!(
                    beside < behind * 0.85,
                    "{told}: no dark line beside it ({beside})"
                );
                assert!(
                    (inside - pane).abs() < 0.03,
                    "{told}: light at its side ({inside})"
                );
                for (x, y) in [(200, 46), (200, 113), (54, 80)] {
                    assert!(
                        (at(x, y) - behind).abs() < 0.01,
                        "{told}: a shadow at {x},{y}"
                    );
                }
            }
        }
    }

    /// The lens of macOS Tahoe's Dock, measured row by row on its screen: how far in from the edge a
    /// row is, and how much further in what it shows is (points). And what it blurs by, all over.
    #[test]
    fn the_dock_bends_and_blurs_as_tahoes() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let size = (400u32, 200u32);
        let now = [40.0, 60.0, 320.0, 70.0];
        let dock = crate::launcher::docks::DockGlass {
            now,
            rest: now,
            corner_radius: 26.0,
            side: crate::launcher::docks::DockSide::Bottom,
        };
        let theme = DockTheme::light();
        // Darker to lighter downwards: how light a row is tells where it looks.
        let place = |y: f32| 40.0 + y;
        let ramp: Vec<u32> = (0..size.0 * size.1)
            .map(|i| (place((i / size.0) as f32) as u32 * 0x01_0101) | 0xFF00_0000)
            .collect();
        let glass = dock_in_picture(&gpu, size, &ramp, &theme, dock, &Pouring::default(), 1.0);
        let looks_at = |y: u32| {
            let seen = ((glass[(y * size.0 + 200) as usize] >> 8) & 0xFF) as f32;
            (seen - 58.3) / 0.652 - 40.0
        };
        for (depth, further) in [(3, 26.0), (5, 18.0), (7, 13.0), (9, 9.0), (12, 4.0), (15, 1.5), (30, 0.0)] {
            let top = looks_at(60 + depth) - (60 + depth) as f32;
            let foot = (129 - depth) as f32 - looks_at(129 - depth);
            assert!((top - further).abs() < 2.2, "{depth} in from the top: {top}, not {further}");
            assert!((foot - further).abs() < 2.2, "{depth} in from the foot: {foot}, not {further}");
        }
        // Black beside white: how wide the step is, from a sixth of the way to five sixths.
        let step: Vec<u32> = (0..size.0 * size.1)
            .map(|i| if i % size.0 < 200 { 0xFF00_0000 } else { 0xFFFF_FFFF })
            .collect();
        let glass = dock_in_picture(&gpu, size, &step, &theme, dock, &Pouring::default(), 1.0);
        let row: Vec<f32> = (150..250)
            .map(|x| ((glass[(95 * size.0 + x) as usize] >> 8) & 0xFF) as f32)
            .collect();
        let (least, most) = (row[0], row[99]);
        let past = |part: f32| {
            row.iter().position(|&v| v >= least + (most - least) * part).unwrap() as f32
        };
        let deviation = (past(0.841) - past(0.159)) / 2.0;
        assert!((deviation - 4.0).abs() < 0.8, "it blurs by {deviation}");
    }

    /// The Dock over one shade, 280 by 60 at (60, 50), and what is seen at a place of it.
    fn edge_over(
        gpu: &HeadlessMenuGpu,
        theme: &DockTheme,
        behind: f32,
    ) -> impl Fn(u32, u32) -> f32 + use<> {
        let size = (400u32, 160u32);
        let now = [60.0, 50.0, 280.0, 60.0];
        let dock = crate::launcher::docks::DockGlass {
            now,
            rest: now,
            corner_radius: theme.edge.corner_radius(60.0),
            side: crate::launcher::docks::DockSide::Bottom,
        };
        let shade = ((behind * 255.0).round() as u32 * 0x01_0101) | 0xFF00_0000;
        let desktop = vec![shade; (size.0 * size.1) as usize];
        let glass = dock_in_picture(gpu, size, &desktop, theme, dock, &Pouring::default(), 1.0);
        move |x, y| {
            let px = glass[(y * size.0 + x) as usize];
            ((px >> 8) & 0xFF) as f32 / 255.0 + behind * (1.0 - (px >> 24) as f32 / 255.0)
        }
    }

    /// The edge of macOS Tahoe's Dock, measured on its screen (one pixel a point): a line one pixel
    /// wide, in light about a third of the way to white on all four sides and in dark some 33 levels
    /// up, more at the corner the light comes from than on the sides, next to none at the corners
    /// beside it, and nothing dark outside.
    #[test]
    fn the_docks_edge_is_as_tahoes() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        for theme in [DockTheme::light(), DockTheme::dark()] {
            for behind in [0.2f32, 0.6] {
                let at = edge_over(&gpu, &theme, behind);
                let pane = at(200, 80);
                let told = format!("{:?} over {behind}", theme.mode);
                let dark = theme.mode.is_dark();
                let room = if dark { 0.43 - 0.21 * pane } else { 1.0 - pane };
                let lit = |x, y| (at(x, y) - pane) / room;
                for (side, x, y, measured) in [
                    ("top", 200, 50, 0.32),
                    ("foot", 200, 109, 0.29),
                    ("left", 60, 80, 0.36),
                    ("right", 339, 80, 0.32),
                ] {
                    let light = lit(x, y);
                    assert!((light - measured).abs() < 0.05, "{told}: {light} at its {side}");
                }
                if dark {
                    // As read on it, over what is as dark and as light: 0.13 and 0.11.
                    let added = (at(200, 50) + at(200, 109)) * 0.5 - pane;
                    let measured = 0.143 - 0.07 * pane;
                    assert!((added - measured).abs() < 0.015, "{told}: {added} more, not {measured}");
                }
                for (x, y) in [(200, 51), (200, 108), (61, 80), (338, 80)] {
                    assert!(lit(x, y).abs() < 0.04, "{told}: more than a pixel wide at {x},{y}");
                }
                for (x, y) in [(200, 49), (200, 110), (59, 80), (340, 80)] {
                    let beside = at(x, y);
                    assert!((beside - behind).abs() < 0.01, "{told}: {beside} beside it at {x},{y}");
                }
                if pane < behind - 0.05 {
                    // Beside something lighter than the glass, a corner's light is lost in it.
                    continue;
                }
                // The brightest pixel on the way out through each corner, over what is on either side.
                let either = pane.max(behind);
                let corner = |x: u32, y: u32, right: bool, down: bool| {
                    (0..14)
                        .map(|i| {
                            let along = |from: u32, back: bool| if back { from - i } else { from + i };
                            (at(along(x, right), along(y, down)) - either) / (1.0 - either)
                        })
                        .fold(0.0f32, f32::max)
                };
                let (from, across) = (corner(60, 50, false, false), corner(339, 109, true, true));
                let (beside, below) = (corner(339, 50, true, false), corner(60, 109, false, true));
                let least = if dark { 0.04 } else { 0.1 };
                assert!(from > least && across > least * 0.5, "{told}: {from} {across} at the lit corners");
                assert!(beside < 0.05 && below < 0.05, "{told}: {beside} {below} at the others");
            }
        }
    }

    /// Each setting of the Dock's edge shows on it, and does what its name says.
    #[test]
    fn every_edge_setting_shows_on_the_dock() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        // Dark glass is as light as what is behind it at 0.23: well off that, its corners show.
        let behind = 0.6f32;
        let with = |set: fn(&mut shell_core::DockEdge)| {
            let mut theme = DockTheme::dark();
            set(&mut theme.edge);
            edge_over(&gpu, &theme, behind)
        };
        let own = with(|_| {});
        let line = own(200, 50);
        assert!(with(|edge| edge.brightness = 2.0)(200, 50) > line + 0.08);
        assert!(with(|edge| edge.brightness = 0.5)(200, 50) < line - 0.04);
        assert!(with(|edge| edge.width = 3.0)(200, 52) > own(200, 52) + 0.08);
        let off = with(|edge| edge.light = shell_core::DockEdgeLight::Off);
        assert!((off(200, 50) - off(200, 60)).abs() < 0.03, "no line at all");
        assert!((off(59, 80) - behind).abs() < 0.01, "nor a dark one");
        // Square corners reach where round ones leave the desktop as it is.
        let square = with(|edge| edge.corner = 0.0);
        let capsule = with(|edge| edge.corner = 1.0);
        assert!((own(62, 52) - behind).abs() < 0.01 && (square(62, 52) - behind).abs() > 0.01);
        assert!((capsule(67, 58) - behind).abs() < 0.01 && (own(67, 58) - behind).abs() > 0.01);
    }

    /// The Dock over a picture, for a side by side with a Mac's screenshot:
    /// `MAKO_DOCK_BEHIND=<raw BGRA file>,<width>,<height>,<x>,<y>,<across>,<down>,<scale>`. Writes the
    /// glass (premultiplied) beside it, one file for each edge and each mode.
    #[test]
    #[ignore = "writes pictures for manual review"]
    fn dock_edge_over_a_picture() {
        let Ok(asked) = std::env::var("MAKO_DOCK_BEHIND") else {
            return;
        };
        let mut parts = asked.split(',');
        let path = parts.next().unwrap().to_owned();
        let n: Vec<f32> = parts.map(|part| part.parse().unwrap()).collect();
        let size = (n[0] as u32, n[1] as u32);
        let desktop: Vec<u32> = std::fs::read(&path)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[b, g, r, _]| u32::from_le_bytes([b, g, r, 0xFF]))
            .collect();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let own = shell_core::DockEdge::default();
        let before = shell_core::DockEdge {
            light: shell_core::DockEdgeLight::TopAndFoot,
            corner: 0.60,
            ..own
        };
        let off = shell_core::DockEdge { light: shell_core::DockEdgeLight::Off, ..own };
        let bold = shell_core::DockEdge { brightness: 1.6, width: 2.0, corner: 1.0, ..own };
        for (mode, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            for (name, edge) in [("tahoe", own), ("before", before), ("off", off), ("bold", bold)] {
                let theme = DockTheme { edge, ..theme.clone() };
                let now = [n[2], n[3], n[4], n[5]];
                let dock = crate::launcher::docks::DockGlass {
                    now,
                    rest: now,
                    corner_radius: edge.corner_radius(n[5]),
                    side: crate::launcher::docks::DockSide::Bottom,
                };
                let none = Pouring::default();
                let glass = dock_in_picture(&gpu, size, &desktop, &theme, dock, &none, n[6]);
                let raw: Vec<u8> = glass.iter().flat_map(|px| px.to_le_bytes()).collect();
                std::fs::write(format!("{path}.{mode}-{name}"), raw).unwrap();
            }
        }
    }

    /// The picture `under`, of `size` pixels, with what `draw` puts on it.
    fn drawn(
        gpu: &HeadlessMenuGpu,
        size: (u32, u32),
        under: &[u32],
        draw: impl FnOnce(),
    ) -> Vec<u32> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
        };
        let (device, context) = (gpu.device(), gpu.context());
        let target = D3D11_BIND_RENDER_TARGET.0;
        let target = Texture::with_format(device, size, DXGI_FORMAT_B8G8R8A8_UNORM, target)
            .expect("a picture to draw on");
        let (mut view, mut copy) = (None, None);
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let mut pixels = Vec::new();
        // SAFETY: the textures are this test's own; each mapped row holds `size.0` pixels.
        unsafe {
            device.CreateRenderTargetView(&target.texture, None, Some(&mut view)).unwrap();
            let row = size.0 * 4;
            context.UpdateSubresource(&target.texture, 0, None, under.as_ptr().cast(), row, 0);
            context.OMSetRenderTargets(Some(&[view]), None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: size.0 as f32,
                Height: size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            draw();
            context.OMSetRenderTargets(None, None);
            target.texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            device.CreateTexture2D(&desc, None, Some(&mut copy)).unwrap();
            let copy = copy.unwrap();
            context.CopyResource(&copy, &target.texture);
            context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).unwrap();
            for y in 0..size.1 as usize {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(row.cast(), size.0 as usize));
            }
            context.Unmap(&copy, 0);
        }
        pixels
    }

    /// The whole Dock of a settings file, icons and all, at the foot of a picture and with no
    /// window: at rest, with the pointer on it, and with the Trash full.
    /// `MAKO_DOCK_WHOLE=<raw BGRA file>,<width>,<height>,<dock.json>`; the pictures go beside the
    /// first.
    #[test]
    #[ignore = "writes pictures for manual review"]
    fn a_whole_dock_over_a_picture() {
        let Ok(asked) = std::env::var("MAKO_DOCK_WHOLE") else {
            return;
        };
        let [path, w, h, config] = asked.split(',').collect::<Vec<_>>()[..] else {
            panic!("four parts, not {asked}");
        };
        let size: (u32, u32) = (w.parse().unwrap(), h.parse().unwrap());
        let desktop: Vec<u32> = std::fs::read(path)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&[b, g, r, _]| u32::from_le_bytes([b, g, r, 0xFF]))
            .collect();
        let config =
            shell_core::DockConfig::from_json_str(&std::fs::read_to_string(config).unwrap())
                .unwrap();
        let _com = crate::tracker::ComStaGuard::init();
        crate::app_icons::show(config.appearance().dock.app_icons);
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let mut foreground = GpuForeground::new(gpu.device()).expect("the icons' shaders");
        let mut provider = crate::icons::Win32IconProvider::new();
        for (mode, name) in [(DockThemeMode::Light, "light"), (DockThemeMode::Dark, "dark")] {
            for (state, full, hover) in
                [("rest", false, None), ("full", true, None), ("hover", false, Some(0.62))]
            {
                let mut appearance = config.appearance();
                appearance.glass.style = GlassMode::fixed(mode);
                let theme = DockTheme::from_appearance(appearance, mode.is_dark());
                let mut model = shell_core::DockModel::from_config(&config);
                model.set_trash_state(full, u64::from(full) * 3);
                let mut keys: Vec<String> = model
                    .items()
                    .iter()
                    .map(|item| provider.ensure_icon(&item.app_id, &item.exec, None, 128))
                    .collect();
                let apps = keys.len();
                keys.push(provider.ensure_trash_icon(full, 128));

                let mut ui = shell_ui::DockUiState::new();
                ui.set_utilities(model.utilities());
                let canvas = shell_ui::DockUiState::required_canvas_size_for_position(
                    apps + 4,
                    1,
                    2,
                    &theme,
                    size.0,
                    DockPosition::Bottom,
                );
                let left = ((size.0 - canvas.0) / 2) as f32;
                let gap = shell_core::DockPreferences::EDGE_GAP;
                let top = size.1 as f32 - canvas.1 as f32
                    + shell_ui::DOCK_SHADOW_PAD_BOTTOM as f32
                    - gap;
                let (items, pins) = (model.items(), model.pinned_count());
                let split = model.has_separator();
                let still = ui.build_scene(items, pins, split, &theme, canvas).pill_rect;
                ui.set_hover(hover.map(|at| {
                    (still.x + still.width * at, still.y + still.height * 0.5)
                }));
                for _ in 0..240 {
                    ui.step(1.0 / 120.0, items, pins, split, &theme, canvas);
                }
                let scene = ui.build_scene(items, pins, split, &theme, canvas);

                let pill = scene.pill_rect;
                let now = [pill.x + left, pill.y + top, pill.width, pill.height];
                let dock = crate::launcher::docks::DockGlass {
                    now,
                    rest: now,
                    corner_radius: scene.pill_corner_radius,
                    side: crate::launcher::docks::DockSide::Bottom,
                };
                let none = Pouring::default();
                let glass = dock_in_picture(&gpu, size, &desktop, &theme, dock, &none, 1.0);

                let icons: Vec<GpuDockIcon<'_>> = scene
                    .icons
                    .iter()
                    .map(|slot| {
                        let at = slot.utility_index.map_or(slot.item_index, |of| apps + of);
                        let (bitmap, generation) = provider.get_cached_with_gen(&keys[at]).unwrap();
                        let running = slot.utility_index.is_none() && at < 5;
                        let dot = [slot.dot_center.0 + left, slot.dot_center.1 + top];
                        GpuDockIcon {
                            key: at as u64 + 1,
                            generation,
                            bitmap: Some(bitmap),
                            rect: [
                                slot.rect.x + left,
                                slot.rect.y + top,
                                slot.rect.width,
                                slot.rect.height,
                            ],
                            dot: running.then_some((dot, theme.dot_radius, theme.dot_light)),
                            badge: None,
                            opacity: slot.opacity,
                            is_dragged: false,
                        }
                    })
                    .collect();
                let separators: Vec<([f32; 4], f32)> = scene
                    .separators
                    .iter()
                    .map(|sep| {
                        ([sep.x + left, sep.y + top, sep.width, sep.height], theme.separator_light)
                    })
                    .collect();
                let overlay = GpuDockOverlay { icons: &icons, separators: &separators };
                foreground.update_scene(gpu.device(), gpu.context(), &overlay);

                let over = |under: u32, over: u32, shift: u32| {
                    ((over >> shift & 255) + (under >> shift & 255) * (255 - (over >> 24)) / 255)
                        .min(255)
                };
                let lit: Vec<u32> = desktop
                    .iter()
                    .zip(&glass)
                    .map(|(&under, &glass)| {
                        [16, 8, 0].iter().fold(0xFF_000000, |all, &shift| {
                            all | over(under, glass, shift) << shift
                        })
                    })
                    .collect();
                let whole = drawn(&gpu, size, &lit, || foreground.draw(gpu.context(), size));
                let rgb: Vec<u8> = whole
                    .iter()
                    .flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8])
                    .collect();
                let png = crate::test_png::encode_png(size.0, size.1, &rgb);
                std::fs::write(format!("{path}.{name}-{state}.png"), png).unwrap();
            }
        }
    }

    /// The line between two parts of the Dock and the dot under a running app, as read on macOS
    /// Tahoe's: in light they take from the glass, in dark they add to it, as much whatever its
    /// light, and nothing beside them changes.
    #[test]
    fn the_docks_line_and_dots_are_as_tahoes() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let mut foreground = GpuForeground::new(gpu.device()).expect("the icons' shaders");
        let size = (64u32, 64u32);
        for (theme, dot, line) in
            [(DockTheme::light(), -126, -58), (DockTheme::dark(), 121, 67)]
        {
            for behind in [40i32, 100, 180] {
                let icon = GpuDockIcon {
                    key: 1,
                    generation: 1,
                    bitmap: None,
                    rect: [30.0, 4.0, 20.0, 20.0],
                    dot: Some(([40.0, 40.0], theme.dot_radius, theme.dot_light)),
                    badge: None,
                    opacity: 1.0,
                    is_dragged: false,
                };
                let separators = [([10.0, 9.0, 1.0, 45.0], theme.separator_light)];
                let overlay = GpuDockOverlay { icons: &[icon], separators: &separators };
                foreground.update_scene(gpu.device(), gpu.context(), &overlay);
                let under = vec![0xFF_000000 | (behind as u32 * 0x01_0101); 64 * 64];
                let out = drawn(&gpu, size, &under, || foreground.draw(gpu.context(), size));
                let is = |x: usize, y: usize, more: i32, what: &str| {
                    let px = out[y * 64 + x];
                    let wanted = (behind + more).clamp(0, 255);
                    for shift in [16, 8, 0] {
                        let seen = (px >> shift & 255) as i32;
                        assert!(
                            (seen - wanted).abs() <= 2,
                            "{:?} over {behind}: {what} is {seen}, not {wanted}",
                            theme.mode
                        );
                    }
                    assert_eq!(px >> 24, 255, "{what} lets the desktop through");
                };
                for y in [9, 10, 30, 53] {
                    is(10, y, line, "the line");
                    is(9, y, 0, "beside the line");
                    is(11, y, 0, "beside the line");
                }
                is(10, 8, 0, "over the line");
                is(10, 54, 0, "under the line");
                for (x, y) in [(39, 39), (40, 40), (39, 40), (40, 39)] {
                    is(x, y, dot, "the dot");
                }
                is(40, 43, 0, "under the dot");
                is(43, 40, 0, "beside the dot");
            }
        }
    }

    #[test]
    fn settings_aware_dock_shader_compiles_without_a_window() {
        compile(s!("dock_pixel"), s!("ps_4_0")).expect("Dock pixel shader");
    }
    use std::time::Duration;

    #[test]
    fn crop_covers_the_full_hover_width_before_the_pill_expands() {
        let canvas = ScreenRect::new(-800, 300, 580, 180);
        let resting = [125.0, 88.0, 330.0, 66.0];
        let expanded = [10.0, 88.0, 560.0, 66.0];
        let scale = 1.1;
        let blur = 1.20 * scale;
        let region = dock_capture_rect(
            canvas,
            resting,
            (0.0, 0.0),
            scale,
            blur,
            DockPosition::Bottom,
        );

        assert_eq!(
            region,
            dock_capture_rect(
                canvas,
                expanded,
                (0.0, 0.0),
                scale,
                blur,
                DockPosition::Bottom
            )
        );
        assert!(region.x < canvas.x && region.right() > canvas.right());
        assert!(region.y < canvas.y + 88 && region.bottom() > canvas.y + 154);
    }

    #[test]
    fn a_dock_at_rest_watches_only_what_its_glass_reads() {
        // A Dock on a second display, with something animated on the desktop beside it.
        let canvas = ScreenRect::new(-1366, 390, 1366, 396);
        let (scale, blur) = (1.1, 2.4);
        let crop_for = |pill, slid, at| dock_capture_rect(canvas, pill, slid, scale, blur, at);
        let watched = |pill, slid, at| {
            watched_rect(crop_for(pill, slid, at), canvas, pill, scale, blur, at)
        };
        let rest = [283.0, 304.0, 800.0, 66.0];
        let part = watched(rest, (0.0, 0.0), DockPosition::Bottom);
        let beside = ScreenRect::new(-161, 557, 160, 160);
        assert!(!intersection(crop_for(rest, (0.0, 0.0), DockPosition::Bottom), beside).is_empty());
        assert!(intersection(part, beside).is_empty());
        // All that the glass bends or blurs into itself is in it.
        assert!(part.x <= canvas.x + 283 - 26 && part.right() >= canvas.x + 1083 + 26);
        // Sliding off the display changes nothing, as the crop stays too.
        let away = [283.0, 304.0 + 90.0, 800.0, 66.0];
        assert_eq!(watched(away, (0.0, 90.0), DockPosition::Bottom), part);
        // With the pointer over it, it watches more and more before it is there, in a few steps.
        let mut steps = 0;
        let mut before = part;
        for grown in 0..120 {
            let grown = grown as f32;
            let pill = [283.0 - grown, 304.0, 800.0 + grown * 2.0, 66.0];
            let now = watched(pill, (0.0, 0.0), DockPosition::Bottom);
            assert!(now.x <= canvas.x + (pill[0] - 20.0) as i32);
            assert_eq!(intersection(now, before), before, "never less as it grows");
            steps += u32::from(now != before);
            before = now;
        }
        assert!(steps <= 10, "{steps} looks");
        // Along a side it is the height that counts.
        for at in [DockPosition::Left, DockPosition::Right] {
            let pill = [20.0, 120.0, 66.0, 150.0];
            let (part, crop) = (watched(pill, (0.0, 0.0), at), crop_for(pill, (0.0, 0.0), at));
            assert_eq!((part.x, part.width), (crop.x, crop.width));
            assert!(part.y <= canvas.y + 94 && part.bottom() >= canvas.y + 296);
            assert!(part.height < crop.height);
        }
    }

    /// What the Dock's glass takes the GPU: in a window as large as it has, and in as much of it as
    /// there is anything on.
    #[test]
    #[ignore = "prints what the glass costs the GPU"]
    fn what_the_dock_costs() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        gpu.timing.set(true);
        let mut blurry = DockTheme::dark();
        blurry.glass.blur_radius = Some(30.0);
        for (name, theme) in [("slight blur", DockTheme::dark()), ("wide blur", blurry)] {
            for (size, now) in [
                ((1366u32, 396u32), [341.0, 304.0, 684.0, 66.0]),
                ((740, 122), [28.0, 28.0, 684.0, 66.0]),
            ] {
                let dock = crate::launcher::docks::DockGlass {
                    now,
                    rest: now,
                    corner_radius: 20.0,
                    side: crate::launcher::docks::DockSide::Bottom,
                };
                let desktop: Vec<u32> = (0..size.0 * size.1)
                    .map(|i| 0xFF00_0000 | (i.wrapping_mul(2_654_435_761) >> 8))
                    .collect();
                let none = Pouring::default();
                dock_in_picture(&gpu, size, &desktop, &theme, dock, &none, 1.1);
                let (blur, draw) = gpu.took.get();
                println!("COST Dock, {name:<22} {:>4}x{:<4} blur {blur:6.1} us, draw {draw:6.1} us", size.0, size.1);
            }
        }
    }

    #[test]
    fn nothing_of_the_docks_glass_is_drawn_off_the_part_it_is_drawn_on() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let program = Program::new(gpu.device()).expect("the Dock's shaders");
        let size = (1200u32, 420u32);
        let desktop = vec![0xFF_C0_80_40u32; (size.0 * size.1) as usize];
        let none = vec![0; desktop.len()];
        let sides = [
            (DockPosition::Bottom, [600.0, 300.0, 300.0, 33.0]),
            (DockPosition::Left, [300.0, 210.0, 33.0, 90.0]),
            (DockPosition::Right, [900.0, 210.0, 33.0, 90.0]),
        ];
        for (position, pill) in sides {
            for mut theme in [DockTheme::dark(), DockTheme::light()] {
                theme.glass.shadow_strength = 2.0;
                for scale in [0.75, 1.1, 1.6] {
                    // With the pointer on it, where it swells the most.
                    for hover in [[0.0; 4], [0.5, 0.0, 1.0, 1.0], [0.02, 0.98, 1.0, 1.0]] {
                        let mut constants = Constants {
                            pill,
                            hover,
                            crop: [0.0, 0.0, size.0 as f32, size.1 as f32],
                            sampling: [1.0 / size.0 as f32, 1.0 / size.1 as f32, 0.0, 1.0],
                            ..Constants::default()
                        };
                        constants.wear(&theme, 20.0, scale, false, position);
                        let [x, y, across, down] = glass_area(&constants, size);
                        assert!(across * down < 0.75 * (size.0 * size.1) as f32);
                        let drawn = gpu
                            .render_with(&program, size, &desktop, &none, None, |_| constants)
                            .expect("the Dock's glass");
                        assert!(drawn.iter().any(|px| *px != 0));
                        let off = drawn.iter().enumerate().filter(|(i, px)| {
                            let at = ((*i as u32 % size.0) as f32, (*i as u32 / size.0) as f32);
                            let inside = at.0 >= x && at.0 < x + across && at.1 >= y && at.1 < y + down;
                            **px != 0 && !inside
                        });
                        assert_eq!(off.count(), 0, "{position:?} {scale} {hover:?}");
                    }
                }
            }
        }
        // With the launcher pouring out of it, all of it is.
        let mut constants = Constants { pill: [600.0, 300.0, 300.0, 33.0], ..Constants::default() };
        constants.pour_fx = [10.0, 10.0, 30.0, 0.0];
        assert_eq!(glass_area(&constants, size), [0.0, 0.0, 1200.0, 420.0]);
    }

    #[test]
    fn what_changes_beside_what_the_dock_reads_shows_nowhere_on_it() {
        use crate::glass_menu::gpu::tests::{furthest_apart, striped_but_for};
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let size = (900u32, 160u32);
        let canvas = ScreenRect::new(0, 0, 900, 160);
        let now = [300.0, 60.0, 300.0, 60.0];
        let dock = crate::launcher::docks::DockGlass {
            now,
            rest: now,
            corner_radius: 18.0,
            side: crate::launcher::docks::DockSide::Bottom,
        };
        let desktop = vec![0xFF_80_40_C0u32; (size.0 * size.1) as usize];
        let mut blurry = DockTheme::dark();
        blurry.glass.blur_radius = Some(30.0);
        for (theme, most) in [
            (DockTheme::dark(), 600),
            (DockTheme::light(), 600),
            // A wide blur reads nearly all of it, but is given no less than that.
            (blurry, 1200),
        ] {
            let reach = theme.dock_blur_dips();
            let at = DockPosition::Bottom;
            let crop = dock_capture_rect(canvas, now, (0.0, 0.0), 1.0, reach, at);
            let part = watched_rect(crop, canvas, now, 1.0, reach, at);
            assert!(part.width <= most, "{part:?} is most of it");
            // What is above and below was always told, and is not looked into here.
            let part = ScreenRect::new(part.x, 0, part.width, size.1 as i32);
            let other = striped_but_for(&desktop, size.0, part);
            let none = Pouring::default();
            let [one, other] = [&desktop, &other]
                .map(|behind| dock_in_picture(&gpu, size, behind, &theme, dock, &none, 1.0));
            let apart = furthest_apart(&one, &other);
            assert!(apart <= 2, "{apart} with {part:?}");
        }
    }

    #[test]
    fn a_dock_off_the_display_still_has_the_desktop_behind_its_place() {
        let display = ScreenRect::new(0, 0, 1920, 1080);
        let canvas = ScreenRect::new(600, 900, 720, 180);
        let rest = [80.0, 104.0, 560.0, 66.0];
        let behind = dock_capture_rect(canvas, rest, (0.0, 0.0), 1.0, 1.2, DockPosition::Bottom);
        for slid in [12.0, 60.0, 140.0] {
            let pill = [rest[0], rest[1] + slid, rest[2], rest[3]];
            assert_eq!(
                dock_capture_rect(canvas, pill, (0.0, slid), 1.0, 1.2, DockPosition::Bottom),
                behind
            );
        }
        // The capture follows the display the middle of it is on.
        assert!(display.contains(behind.x + behind.width / 2, behind.y + behind.height / 2));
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

    /// A Dock of `theme` on a desktop, as pixels: 800 x 110, the glass from 20 to 80 down.
    fn dock_over(
        gpu: &HeadlessMenuGpu,
        program: &Program,
        theme: &DockTheme,
        desktop: &[u32],
    ) -> Vec<u32> {
        let (w, h) = (800u32, 110u32);
        let mut constants = Constants {
            pill: [400.0, 50.0, 380.0, 30.0],
            crop: [0.0, 0.0, w as f32, h as f32],
            sampling: [1.0 / w as f32, 1.0 / h as f32, 0.0, 1.0],
            ..Constants::default()
        };
        constants.wear(theme, 22.0, 1.0, false, DockPosition::Bottom);
        let frost = theme.dock_frost();
        let wanted = (frost > 0.0).then(|| theme.dock_blur_dips());
        let none = vec![0; desktop.len()];
        let glass = gpu
            .render_with(program, (w, h), desktop, &none, wanted, |scale| {
                if let Some([across, down]) = scale {
                    constants.frost = [frost, theme.dock_blur_dips(), across, down];
                }
                constants
            })
            .expect("the Dock's glass");
        glass
            .iter()
            .zip(desktop)
            .map(|(&over, &under)| {
                let left = 255 - (over >> 24);
                let channel = |shift: u32| {
                    let sum = ((over >> shift) & 255) + ((under >> shift) & 255) * left / 255;
                    sum.min(255) << shift
                };
                0xFF00_0000 | channel(16) | channel(8) | channel(0)
            })
            .collect()
    }

    /// Where the glass bends what is behind it most, it is as blurred as in the middle.
    #[test]
    fn the_blur_reaches_the_edge_of_the_glass() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let program = Program::new(gpu.device()).expect("the Dock's shaders");
        let stripes: Vec<u32> = (0..110u32)
            .flat_map(|y| {
                (0..800).map(move |_| {
                    if y / 3 % 2 == 0 {
                        0xFF00_0000
                    } else {
                        0xFFFF_FFFF
                    }
                })
            })
            .collect();
        for mode in [
            shell_core::DockThemeMode::Light,
            shell_core::DockThemeMode::Dark,
        ] {
            for bevel in [10.0, 24.0] {
                let glass = shell_core::GlassProfile {
                    blur_radius: Some(2.33),
                    bevel_width: bevel,
                    rim_light_intensity: 0.0,
                    ..shell_core::GlassProfile::default()
                };
                let theme = DockTheme::from_mode(mode).with_glass(glass);
                let seen = dock_over(&gpu, &program, &theme, &stripes);
                let green = |y: usize| ((seen[y * 800 + 400] >> 8) & 255) as i32;
                let steps = (22..78).map(|y| (green(y + 1) - green(y)).abs());
                let most = steps.max().unwrap();
                assert!(most <= 9, "{mode:?}, bevel {bevel}: a step of {most}");
            }
        }
    }

    /// Stripes, text-like marks and colours: something to see the glass work on.
    fn busy_desktop() -> Vec<u32> {
        (0..110u32)
            .flat_map(|y| (0..800u32).map(move |x| (x, y)))
            .map(|(x, y)| {
                let stripe = (x / 16 + y / 22) % 2 == 0;
                let base: [u32; 3] = match x * 4 / 800 {
                    0 => [30, 60, 130],
                    1 => [240, 240, 245],
                    2 => [225, 120, 50],
                    _ => [24, 26, 32],
                };
                let c = base.map(|v| if stripe { v } else { (v * 3 + 2 * 128) / 5 });
                0xFF00_0000 | (c[0] << 16) | (c[1] << 8) | c[2]
            })
            .collect()
    }

    /// The Settings > Appearance choices and the glass they give.
    fn every_choice() -> Vec<(String, Appearance)> {
        let mut all = Vec::new();
        for (look, style) in [
            ("Light", GlassMode::LightGlass),
            ("Dark", GlassMode::DarkGlass),
        ] {
            let mut add = |name: String, change: &dyn Fn(&mut Appearance)| {
                let mut appearance = Appearance::default();
                appearance.glass.style = style;
                change(&mut appearance);
                all.push((format!("{look} {name}"), appearance));
            };
            add("default".into(), &|_| {});
            for mode in GlassMode::ALL {
                add(format!("style {mode:?}"), &|a| a.glass.style = mode);
            }
            add("colour Blue".into(), &|a| {
                a.glass.tint_color = AccentColor::Blue
            });
            add("colour Pink".into(), &|a| {
                a.glass.tint_color = AccentColor::Pink
            });
            for preset in GlassPreset::ALL {
                add(format!("preset {preset:?}"), &|a| {
                    a.glass = preset.apply(a.glass)
                });
            }
            for parameter in GlassParameter::ALL {
                // Each is kept within its own limits.
                for (end, value) in [("low", -1.0e3), ("high", 1.0e3)] {
                    add(format!("{parameter:?} {end}"), &|a| {
                        parameter.set_value(&mut a.glass, value)
                    });
                }
            }
        }
        all
    }

    /// How far apart two pictures are, in levels of 255, on the glass and the shadow under it.
    fn apart(a: &[u32], b: &[u32]) -> f32 {
        let sum: u64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| {
                [16, 8, 0]
                    .map(|shift| u64::from(((a >> shift) & 255).abs_diff((b >> shift) & 255)))
                    .iter()
                    .sum::<u64>()
            })
            .sum();
        sum as f32 / 3.0 / a.len() as f32
    }

    /// No slider of Settings > Appearance is there for nothing: from one end to the other each
    /// changes the Dock's glass to see, in light and in dark.
    #[test]
    fn every_glass_slider_shows_on_the_dock() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let program = Program::new(gpu.device()).expect("the Dock's shaders");
        let desktop = busy_desktop();
        let all = every_choice();
        let look = |name: &str| {
            let (_, appearance) = all.iter().find(|(own, _)| own == name).expect(name);
            dock_over(
                &gpu,
                &program,
                &DockTheme::from_appearance(*appearance, false),
                &desktop,
            )
        };
        let mut weak = Vec::new();
        for look_of in ["Light", "Dark"] {
            for parameter in GlassParameter::ALL {
                let by = apart(
                    &look(&format!("{look_of} {parameter:?} low")),
                    &look(&format!("{look_of} {parameter:?} high")),
                );
                eprintln!("{look_of} {parameter:?}: {by:.2}");
                if by < 0.45 {
                    weak.push(format!("{look_of} {parameter:?}: {by:.2}"));
                }
            }
            let own = look(&format!("{look_of} default"));
            for name in [
                "colour Blue",
                "colour Pink",
                "preset Crystal",
                "preset Frosted",
                "preset WetIce",
            ] {
                let by = apart(&own, &look(&format!("{look_of} {name}")));
                eprintln!("{look_of} {name}: {by:.2}");
                if by < 0.45 {
                    weak.push(format!("{look_of} {name}: {by:.2}"));
                }
            }
        }
        assert!(weak.is_empty(), "hardly to see: {weak:?}");
    }

    /// `MAKO_DOCK_SNAPSHOT_DIR=<dir> cargo test -p platform-windows dock_choices_snapshot -- --ignored`
    #[test]
    #[ignore = "writes a PNG snapshot for manual review"]
    fn dock_choices_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_DOCK_SNAPSHOT_DIR") else {
            return;
        };
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let program = Program::new(gpu.device()).expect("the Dock's shaders");
        let desktop = busy_desktop();
        let mut names = String::new();
        let all = every_choice();
        let mut sheet = Vec::new();
        for (name, appearance) in &all {
            let theme = DockTheme::from_appearance(*appearance, false);
            sheet.extend(dock_over(&gpu, &program, &theme, &desktop));
            names.push_str(name);
            names.push('\n');
        }
        let rgb: Vec<u8> = sheet
            .iter()
            .flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8])
            .collect();
        let dir = std::path::Path::new(&dir);
        std::fs::write(dir.join("dock-choices.txt"), names).unwrap();
        let png = crate::test_png::encode_png(800, 110 * all.len() as u32, &rgb);
        std::fs::write(dir.join("dock-choices.png"), png).unwrap();
    }

    #[test]
    fn gpu_foreground_renders_mipmapped_icons_shadows_dots_and_separator_offscreen() {
        let Some(ctx) = crate::dcomp::DCompAlone::new() else {
            return;
        };
        let device = ctx.device();
        let context = ctx.immediate_context();
        let (w, h) = (807u32, 221u32);

        let rt = Texture::with_format(
            device,
            (w, h),
            DXGI_FORMAT_B8G8R8A8_UNORM,
            D3D11_BIND_RENDER_TARGET.0,
        )
        .expect("offscreen RT texture");
        let mut rtv = None;
        unsafe { device.CreateRenderTargetView(&rt.texture, None, Some(&mut rtv)) }
            .expect("offscreen RTV");
        let rtv = rtv.expect("RTV");

        let mut fg = GpuForeground::new(device).expect("GpuForeground shaders");
        // Create 10 synthetic 96x96 premultiplied icons.
        let icons: Vec<IconBitmap> = (0..10u32)
            .map(|i| {
                let color = 0xFF00_0000 | ((40 + i * 20) << 16) | ((180 - i * 10) << 8) | 220;
                IconBitmap::new(96, 96, vec![color; 96 * 96])
            })
            .collect();

        let start = Instant::now();
        for frame in 0..120u32 {
            let t = frame as f32 / 119.0;
            let gpu_icons: Vec<GpuDockIcon<'_>> = icons
                .iter()
                .enumerate()
                .map(|(i, bmp)| {
                    let s = 48.0 + 26.0 * (1.0 - ((i as f32 - t * 9.0).abs() / 3.0).min(1.0));
                    let x = 80.0 + i as f32 * 56.0;
                    let y = 180.0 - s;
                    GpuDockIcon {
                        key: i as u64 + 1,
                        generation: 1,
                        bitmap: Some(bmp),
                        rect: [x, y, s, s],
                        dot: (i % 2 == 0).then_some(([x + s * 0.5, 190.0], 2.2, 0.475)),
                        badge: None,
                        opacity: 1.0,
                        is_dragged: false,
                    }
                })
                .collect();
            let separators = [([420.0, 130.0, 1.0, 48.0], -0.228)];
            let overlay = GpuDockOverlay {
                icons: &gpu_icons,
                separators: &separators,
            };
            fg.update_scene(device, context, &overlay);
            unsafe {
                context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    Width: w as f32,
                    Height: h as f32,
                    MaxDepth: 1.0,
                    ..Default::default()
                }]));
                context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            }
            fg.draw(context, (w, h));
        }
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let per_frame_ms = elapsed_ms / 120.0;
        assert_eq!(fg.cache.len(), 10, "all 10 icons cached without re-upload");
        assert!(
            per_frame_ms < 4.0,
            "120-frame GPU foreground magnification averaged {per_frame_ms:.3} ms/frame (must easily clear 8.33 ms @ 120 Hz)"
        );
    }

    #[test]
    fn dock_pill_corners_use_continuous_squircle_curve() {
        let Ok(gpu) = HeadlessMenuGpu::new() else {
            return;
        };
        let program = Program::new(gpu.device()).expect("the Dock's shaders");
        let (w, h) = (320u32, 110u32);
        let desktop = vec![0xFF_304050; (w * h) as usize];
        let none = vec![0u32; (w * h) as usize];
        let theme = DockTheme::from_mode(shell_core::DockThemeMode::Dark);
        let radius = 18.0_f32;
        let mut constants = Constants {
            pill: [160.0, 55.0, 120.0, 30.0],
            crop: [0.0, 0.0, w as f32, h as f32],
            sampling: [1.0 / w as f32, 1.0 / h as f32, 0.0, 1.0],
            ..Constants::default()
        };
        constants.wear(&theme, radius, 1.0, false, DockPosition::Bottom);
        assert_eq!(constants.geometry[1], 1.0, "squircle strength enabled");

        let glass = gpu
            .render_with(&program, (w, h), &desktop, &none, None, |_| constants)
            .expect("the Dock's glass");
        // Point just outside a circular r=18 corner at 45° lies inside the continuous squircle.
        let circ_inset = radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        let x = (160.0 - 120.0 + circ_inset - 0.6).floor() as usize;
        let y = (55.0 - 30.0 + circ_inset - 0.6).floor() as usize;
        let alpha = glass[y * w as usize + x] >> 24;
        assert!(
            alpha > 200,
            "expected continuous squircle corner coverage at ({x}, {y}), got alpha={alpha}"
        );
    }
}

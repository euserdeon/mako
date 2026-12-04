use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;

use shell_core::{DockTheme, DockThemeMode, ScreenRect};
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
const HLSL: &str = include_str!("dock_glass.hlsl");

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
}

struct Texture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: (u32, u32),
}

impl Texture {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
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

struct Program {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    constants: ID3D11Buffer,
}

impl Program {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let vs = compile(s!("dock_vertex"), s!("vs_4_0"))?;
        let ps = compile(s!("dock_pixel"), s!("ps_4_0"))?;
        let (mut vertex, mut pixel, mut sampler, mut constants) = (None, None, None, None);
        // SAFETY: The compiled blobs remain alive through shader creation.
        unsafe {
            device.CreateVertexShader(blob_bytes(&vs), None, Some(&mut vertex))?;
            device.CreatePixelShader(blob_bytes(&ps), None, Some(&mut pixel))?;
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
                    ByteWidth: size_of::<Constants>() as u32,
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
    let (mut program, mut diagnostics) = (None, None);
    // SAFETY: The compiler receives a static HLSL source, valid C strings and owned out-pointers.
    let result = unsafe {
        D3DCompile(
            HLSL.as_ptr().cast(),
            HLSL.len(),
            s!("dock_glass.hlsl"),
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

struct RenderCrop {
    shared: Arc<SharedCrop>,
    view: ID3D11ShaderResourceView,
    mutex: IDXGIKeyedMutex,
}

impl RenderCrop {
    fn open(device: &ID3D11Device, shared: &Arc<SharedCrop>) -> Result<Self> {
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
        let (thickness, gap, blur) = (6.0 * scale, 5.2 * scale, 0.78 * scale);
        let margin = ((gap + thickness * 0.45) * 0.91 + blur + 2.0).ceil() as i32;
        let glass_left = x.floor() as i32 - margin;
        let glass_top = y.floor() as i32 - margin;
        let region = ScreenRect::new(
            canvas.x + glass_left,
            canvas.y + glass_top,
            (x + w).ceil() as i32 + margin - glass_left,
            (y + h).ceil() as i32 + margin - glass_top,
        );
        if let Some(capture) = &self.capture {
            capture.request(
                region,
                (
                    size.0 + MAX_CAPTURE_MARGIN * 2,
                    size.1 + MAX_CAPTURE_MARGIN * 2,
                ),
            );
        }

        let tint = match theme.mode {
            DockThemeMode::Light => [0.97, 0.97, 0.97, 0.14],
            DockThemeMode::Dark => [0.10, 0.10, 0.10, 0.17],
        };
        self.constants.pill = [x + w * 0.5, y + h * 0.5, w * 0.5, h * 0.5];
        self.constants.geometry = [radius, 1.0, thickness, gap];
        self.constants.optics = [1.50, 0.06, blur, 0.13];
        self.constants.lighting = [
            -0.60,
            -0.80,
            theme.pill_specular_intensity * 1.4,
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

    fn present_latest(&mut self, only_new_capture: bool) -> Result<()> {
        let capture = self.capture.take();
        let drawn = match &capture {
            Some(capture) => capture
                .with_frame(only_new_capture, |frame| self.draw(frame))
                .unwrap_or(Ok(false)),
            None if !only_new_capture => self.draw(None),
            None => Ok(false),
        };
        self.capture = capture;
        if drawn? {
            self.surface.present_gpu()?;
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
            let Some(lock) = CropLock::acquire(&crop.mutex) else {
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

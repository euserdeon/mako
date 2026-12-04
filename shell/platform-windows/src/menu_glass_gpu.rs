use std::mem::size_of;
use std::sync::{Arc, Once, OnceLock};

use shell_core::{DockThemeMode, ScreenRect};
use tidal_glass::math::ColorRgb;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{E_FAIL, HANDLE, HWND, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_VIEWPORT, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::{Error, Result, s};

use crate::dcomp::{DCompContext, DCompWindowSurface};
use crate::dock_capture::{CaptureFrame, CropLock, DockCapture};
use crate::dock_glass::{Program, RenderCrop, Texture, compile, compile_source};
use crate::menu_styler::{SELECTION_BLUE, SELECTION_OPACITY};

#[repr(C, align(16))]
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct MenuMaterial {
    body: [f32; 4],
    stem: [f32; 4],
    geometry: [f32; 4],
    hover: [f32; 4],
    lighting: [f32; 4],
    tint: [f32; 4],
    selection: [f32; 4],
    crop: [f32; 4],
    sampling: [f32; 4],
}

impl MenuMaterial {
    pub(super) fn new(
        body: GlassShape,
        neck: Option<(GlassShape, f32)>,
        hover: [f32; 4],
        highlight: [f32; 2],
        scale: f32,
        mode: DockThemeMode,
        tint: [f32; 4],
    ) -> Self {
        let shape = |s: GlassShape| [s.center.x, s.center.y, s.half_size.x, s.half_size.y];
        let (stem, smoothing) = neck.map_or(([0.0; 4], 0.0), |(s, k)| (shape(s), k));
        let blue = ColorRgb::from_xrgb(SELECTION_BLUE);
        Self {
            body: shape(body),
            stem,
            geometry: [
                scale,
                body.corner_radius,
                smoothing,
                u8::from(mode == DockThemeMode::Dark).into(),
            ],
            hover,
            lighting: [-0.707_106_77, -0.707_106_77, highlight[0], highlight[1]],
            tint,
            selection: [blue.r, blue.g, blue.b, SELECTION_OPACITY],
            ..Self::default()
        }
    }
}

static SHADERS: OnceLock<Result<(ID3DBlob, ID3DBlob)>> = OnceLock::new();

fn menu_shaders() -> Result<&'static (ID3DBlob, ID3DBlob)> {
    SHADERS
        .get_or_init(|| {
            let vertex = compile(s!("dock_vertex"), s!("vs_4_0"))?;
            let pixel = compile_source(
                include_str!("menu_glass.hlsl"),
                s!("menu_glass.hlsl"),
                s!("menu_pixel"),
                s!("ps_4_0"),
            )?;
            Ok((vertex, pixel))
        })
        .as_ref()
        .map_err(|error| Error::new(error.code(), error.message()))
}

pub(super) fn prewarm() {
    static START: Once = Once::new();
    START.call_once(|| {
        let _ = std::thread::Builder::new()
            .name("mako-menu-shader".into())
            .spawn(|| {
                let _ = menu_shaders();
            });
    });
}

struct MenuCrop {
    texture: Texture,
    size: (u32, u32),
    region: ScreenRect,
    rotation: u32,
}

/// Popup-sized presentation surface using the same GPU-only DXGI crops as the Dock.
pub(super) struct MenuShader {
    capture: Option<DockCapture>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    target: ID3D11RenderTargetView,
    surface: DCompWindowSurface,
    program: Program,
    overlay: Texture,
    crops: [Option<RenderCrop>; 2],
    backdrop: Option<MenuCrop>,
    retry_crop: bool,
    rect: ScreenRect,
    material: MenuMaterial,
    uploaded: Option<MenuMaterial>,
    pub(super) backdrop_presents: u32,
    pub(super) live: bool,
}

impl MenuShader {
    pub(super) fn new(ctx: &DCompContext, hwnd: HWND, rect: ScreenRect) -> Result<Self> {
        let size = (rect.width as u32, rect.height as u32);
        let device = ctx.device();
        let (vs, ps) = menu_shaders()?;
        let program = Program::from_shaders(device, vs, ps, size_of::<MenuMaterial>() as u32)?;
        let overlay = Texture::new(device, size)?;
        let surface = ctx
            .create_surface(hwnd, size.0, size.1, true)
            .ok_or(E_FAIL)?;
        let mut target = None;
        // SAFETY: All resources use the same presentation device and premultiplied format.
        unsafe { device.CreateRenderTargetView(&surface.backbuffer()?, None, Some(&mut target))? };
        let target = target.ok_or(E_FAIL)?;
        // SAFETY: Start duplication on the adapter that owns the presentation surfaces.
        let adapter = unsafe { ctx.dxgi_device()?.GetAdapter()? };
        let capture = DockCapture::start(hwnd, adapter)
            .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
        Ok(Self {
            capture: Some(capture),
            device: device.clone(),
            context: ctx.immediate_context().clone(),
            target,
            surface,
            program,
            overlay,
            crops: [None, None],
            backdrop: None,
            retry_crop: false,
            rect,
            material: MenuMaterial::default(),
            uploaded: None,
            backdrop_presents: 0,
            live: false,
        })
    }

    pub(super) fn start_backdrop(&self) {
        if let Some(capture) = &self.capture {
            // The transparent canvas padding also supplies the lens taps at the rounded corners.
            capture.request(self.rect, (self.rect.width as u32, self.rect.height as u32));
        }
    }

    pub(super) fn waitable_handle(&self) -> Option<HANDLE> {
        self.surface.waitable_handle()
    }

    pub(super) fn present(&mut self, pixels: &[u32], material: MenuMaterial) -> Result<bool> {
        self.update_backdrop()?;
        self.material = material;
        // SAFETY: The renderer owns a full popup-sized premultiplied BGRA buffer.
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
        self.draw();
        self.surface.present_gpu()?;
        Ok(!self.retry_crop)
    }

    pub(super) fn present_backdrop(&mut self) -> Result<bool> {
        if self.update_backdrop()? {
            // SAFETY: The live swap chain owns the frame-latency event.
            if let Some(handle) = self.waitable_handle()
                && unsafe { WaitForSingleObject(handle, 0) } != WAIT_OBJECT_0
            {
                return Ok(false);
            }
            self.draw();
            self.surface.present_gpu()?;
            self.backdrop_presents += 1;
        }
        Ok(!self.retry_crop)
    }

    fn update_backdrop(&mut self) -> Result<bool> {
        let capture = self.capture.take();
        let copied = capture
            .as_ref()
            .and_then(|capture| {
                capture.with_frame(!self.retry_crop, |frame| {
                    frame.map(|frame| self.copy_crop(frame))
                })
            })
            .flatten();
        self.capture = capture;
        let Some(copied) = copied else {
            return Ok(false);
        };
        let copied = copied?;
        self.retry_crop = !copied;
        Ok(copied)
    }

    fn copy_crop(&mut self, frame: &CaptureFrame) -> Result<bool> {
        let slot = &mut self.crops[frame.slot];
        if slot
            .as_ref()
            .is_none_or(|crop| !Arc::ptr_eq(&crop.shared, &frame.crop))
        {
            *slot = Some(RenderCrop::open(&self.device, &frame.crop)?);
        }
        let source = slot.as_ref().ok_or(E_FAIL)?;
        let size = frame.crop.size;
        if self.backdrop.as_ref().is_none_or(|crop| crop.size != size) {
            self.backdrop = Some(MenuCrop {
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
        let (width, height) = (frame.region.width as u32, frame.region.height as u32);
        let (width, height) = if frame.rotation % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        };
        let region = D3D11_BOX {
            right: width,
            bottom: height,
            back: 1,
            ..Default::default()
        };
        // SAFETY: Both textures use the same device and format. Submit the cropped copy
        // under its keyed lock; the animation samples the local copy without waiting.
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
            self.context.Flush();
        }
        backdrop.region = frame.region;
        backdrop.rotation = frame.rotation;
        self.live = true;
        Ok(true)
    }

    fn draw(&mut self) {
        let mut material = self.material;
        let cached = self
            .backdrop
            .as_ref()
            .filter(|crop| !crop.region.is_empty());
        if let Some(crop) = cached {
            let region = crop.region;
            material.crop = [
                (region.x - self.rect.x) as f32,
                (region.y - self.rect.y) as f32,
                region.width as f32,
                region.height as f32,
            ];
            material.sampling = [
                1.0 / crop.size.0 as f32,
                1.0 / crop.size.1 as f32,
                crop.rotation as f32,
                1.0,
            ];
        }

        // SAFETY: The popup uses the immediate context and its private textures on the UI thread.
        unsafe {
            if self.uploaded != Some(material) {
                self.context.UpdateSubresource(
                    &self.program.constants,
                    0,
                    None,
                    (&raw const material).cast(),
                    0,
                    0,
                );
                self.uploaded = Some(material);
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
                    cached.map(|crop| crop.texture.view.clone()),
                    Some(self.overlay.view.clone()),
                ]),
            );
            self.context.Draw(3, 0);
            self.context.PSSetShaderResources(0, Some(&[None, None]));
        }
    }
}

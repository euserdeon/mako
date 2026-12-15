use std::mem::size_of;
use std::sync::{Arc, Once, OnceLock};

use shell_core::{DockTheme, ScreenRect};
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
use crate::dock_capture::{CROP_SLOTS, CaptureFrame, CaptureSource, CropLock, DockCapture};
use crate::dock_glass::{Program, RenderCrop, Texture, compile, compile_source, dock_tint};
use crate::menu_styler::{MenuPalette, SELECTION_OPACITY};

#[repr(C, align(16))]
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct MenuMaterial {
    body: [f32; 4],
    stem: [f32; 4],
    geometry: [f32; 4],
    hover: [f32; 4],
    lighting: [f32; 4],
    tint: [f32; 4],
    selection: [f32; 4],
    crop: [f32; 4],
    sampling: [f32; 4],
    morph_fx: [f32; 4],
    bead: [f32; 4],
    material: [f32; 4],
    tiles_info: [f32; 4],
    tiles: [[f32; 4]; MAX_GLASS_TILES],
    tile_fx: [[f32; 4]; MAX_GLASS_TILES],
    dock_pill: [f32; 4],
    dock_optics: [f32; 4],
    dock_tint: [f32; 4],
    dock_light: [f32; 4],
    drop_lead: [f32; 4],
    drop_tail: [f32; 4],
    drop_neck: [f32; 4],
    drop_optics: [f32; 4],
}

/// A drop of glass lying on the surface (the switcher's selection), in the surface's pixels: one
/// piece of liquid from its back to its front (each end's centre and half size), pinched to a
/// waist half way between them. At rest both ends are the same rounded square.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GlassDrop {
    pub(crate) lead: [f32; 4],
    pub(crate) tail: [f32; 4],
    pub(crate) lead_radius: f32,
    pub(crate) tail_radius: f32,
    /// Half the height of its waist, half way between the ends (as tall as they are: none).
    pub(crate) waist: f32,
    /// `0..=1`: how much of it is there.
    pub(crate) alpha: f32,
}

/// The most separate glass pieces one surface draws (`menu_glass.hlsl`'s `tiles`).
pub(crate) const MAX_GLASS_TILES: usize = 12;

/// One separate piece of glass, in the surface's pixels: a rounded rectangle that refracts,
/// shades and casts its shadow on its own. `lift` (`0..=1`) brightens it, as when hovered.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GlassTile {
    pub(crate) center: [f32; 2],
    pub(crate) half_size: [f32; 2],
    pub(crate) radius: f32,
    pub(crate) lift: f32,
}

/// How separate glass pieces flow together (`MenuMaterial::with_tile_flow`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TileFlow {
    /// Pieces within this many pixels of each other melt into one liquid (a smooth union),
    /// bridging the gaps between them.
    pub(crate) blend: f32,
    /// How far (`0..=1`) the pieces have become one sheet: a rounded rectangle over all of
    /// them, shaped and lit as one piece of glass.
    pub(crate) sheet: f32,
    /// The sheet's corner radius in pixels (as round as it can be: a droplet, a capsule).
    pub(crate) sheet_radius: f32,
}

impl MenuMaterial {
    /// The glass as `tiles`, separate pieces, in place of the single body; at most
    /// `MAX_GLASS_TILES`, and an empty list keeps the body.
    pub(crate) fn with_tiles(mut self, tiles: &[GlassTile]) -> Self {
        let count = tiles.len().min(MAX_GLASS_TILES);
        self.tiles_info = [count as f32, 0.0, 0.0, 0.0];
        for (i, tile) in tiles.iter().take(count).enumerate() {
            self.tiles[i] = [
                tile.center[0],
                tile.center[1],
                tile.half_size[0],
                tile.half_size[1],
            ];
            let radius = tile.radius.min(tile.half_size[0]).min(tile.half_size[1]);
            self.tile_fx[i] = [radius, tile.lift.clamp(0.0, 1.0), 0.0, 0.0];
        }
        self
    }

    /// How the pieces flow together as they pour out of a droplet or gather back into it; the
    /// default, at rest, keeps them apart.
    pub(crate) fn with_tile_flow(mut self, flow: TileFlow) -> Self {
        self.tiles_info[1] = flow.blend.max(0.0);
        self.tiles_info[2] = flow.sheet.clamp(0.0, 1.0);
        self.tiles_info[3] = flow.sheet_radius.max(0.0);
        self
    }

    /// Drawn just as the Dock is (outline, blur and shadow too), with no more frost behind text:
    /// for a surface of icons.
    pub(crate) fn with_dock_pill(self, theme: &DockTheme, scale: f32) -> Self {
        let mut pill = self.with_dock_glass(theme, scale);
        pill.dock_pill[0] = 1.0;
        pill
    }

    /// The lens, tint and rim light the Dock draws with `theme` (`dock_glass.hlsl`), at `scale`:
    /// every surface's glass, so the glass settings look the same on all of them.
    fn with_dock_glass(mut self, theme: &DockTheme, scale: f32) -> Self {
        let glass = theme.glass;
        self.dock_pill = [
            0.0,
            30.0 * scale * glass.refraction_strength,
            theme.gpu_blur_dips() * scale,
            theme.tint_level,
        ];
        self.dock_optics = [
            glass.ior,
            glass.chromatic_dispersion,
            glass.bevel_width,
            glass.saturation_boost,
        ];
        self.dock_tint = dock_tint(theme);
        self.dock_light = [
            theme.pill_specular_intensity * 2.75,
            theme.pill_shadow_opacity,
            theme.flat_glass_opacity(),
            0.0,
        ];
        self
    }

    /// The foreground from `y` down is drawn without any glass under it (the name below the
    /// switcher's panel); above it, only on the glass.
    pub(crate) fn with_bare_foreground_below(mut self, y: f32) -> Self {
        self.drop_neck[1] = y;
        self
    }

    /// `drop` lying on the Dock glass (`with_dock_pill`): raised glass that bends what is
    /// behind it at its edge, lit along its top and casting a soft shadow, at `scale`.
    pub(crate) fn with_drop(mut self, drop: GlassDrop, scale: f32, theme: &DockTheme) -> Self {
        self.drop_lead = drop.lead;
        self.drop_tail = drop.tail;
        self.drop_neck = [
            drop.waist.max(0.0),
            self.drop_neck[1],
            drop.lead_radius,
            drop.alpha.clamp(0.0, 1.0),
        ];
        self.drop_optics = [
            16.0 * scale * theme.glass.refraction_strength,
            8.0,
            drop.tail_radius,
            0.0,
        ];
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        body: GlassShape,
        meniscus: [f32; 4],
        morph_fx: [f32; 4],
        bead: [f32; 4],
        hover: [f32; 4],
        highlight: [f32; 2],
        scale: f32,
        theme: &DockTheme,
        palette: &MenuPalette,
    ) -> Self {
        let shape = |s: GlassShape| [s.center.x, s.center.y, s.half_size.x, s.half_size.y];
        let accent = ColorRgb::from_xrgb(palette.accent);
        let profile = theme.glass;
        let default_blur = if theme.mode.is_dark() { 0.78 } else { 1.20 };
        let blur_scale = theme.gpu_blur_dips() / default_blur;
        Self {
            body: shape(body),
            stem: meniscus,
            geometry: [
                scale,
                body.corner_radius,
                blur_scale,
                u8::from(theme.mode.is_dark()).into(),
            ],
            hover,
            lighting: [-0.707_106_77, -0.707_106_77, highlight[0], highlight[1]],
            tint: palette.tint,
            selection: [accent.r, accent.g, accent.b, SELECTION_OPACITY],
            morph_fx,
            bead,
            material: [
                profile.shadow_strength,
                u8::from(theme.mode.is_dynamic()).into(),
                0.0,
                0.0,
            ],
            ..Self::default()
        }
        .with_dock_glass(theme, scale)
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
pub(crate) struct MenuShader {
    capture: Option<DockCapture>,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    target: ID3D11RenderTargetView,
    surface: DCompWindowSurface,
    program: Program,
    overlay: Texture,
    crops: [Option<RenderCrop>; CROP_SLOTS],
    backdrop: Option<MenuCrop>,
    retry_crop: bool,
    rect: ScreenRect,
    material: MenuMaterial,
    uploaded: Option<MenuMaterial>,
    pub(super) backdrop_presents: u32,
    pub(super) live: bool,
}

/// Clamps a local-pixel dirty rectangle into a non-empty `D3D11_BOX` within `surface`.
fn dirty_rect_to_d3d_box(dirty: ScreenRect, surface: (u32, u32)) -> Option<D3D11_BOX> {
    let (sw, sh) = (surface.0 as i32, surface.1 as i32);
    if sw <= 0 || sh <= 0 || dirty.width <= 0 || dirty.height <= 0 {
        return None;
    }
    let left = dirty.x.clamp(0, sw);
    let top = dirty.y.clamp(0, sh);
    let right = dirty.right().clamp(0, sw);
    let bottom = dirty.bottom().clamp(0, sh);
    if right <= left || bottom <= top {
        return None;
    }
    Some(D3D11_BOX {
        left: left as u32,
        top: top as u32,
        front: 0,
        right: right as u32,
        bottom: bottom as u32,
        back: 1,
    })
}

impl MenuShader {
    pub(crate) fn new(
        ctx: &DCompContext,
        hwnd: HWND,
        rect: ScreenRect,
        capture_source: Option<&CaptureSource>,
    ) -> Result<Self> {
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
        let capture = if let Some(source) = capture_source {
            source.subscribe(hwnd).ok_or(E_FAIL)?
        } else {
            // SAFETY: A standalone menu uses the adapter that owns its presentation surface.
            let adapter = unsafe { ctx.dxgi_device()?.GetAdapter()? };
            DockCapture::start(hwnd, adapter)
                .map_err(|error| Error::new(E_FAIL, error.to_string()))?
        };
        // Start while the capture-excluded popup is still hidden so the first morph can use it.
        capture.request(rect, size);
        Ok(Self {
            capture: Some(capture),
            device: device.clone(),
            context: ctx.immediate_context().clone(),
            target,
            surface,
            program,
            overlay,
            crops: std::array::from_fn(|_| None),
            backdrop: None,
            retry_crop: false,
            rect,
            material: MenuMaterial::default(),
            uploaded: None,
            backdrop_presents: 0,
            live: false,
        })
    }

    pub(crate) fn waitable_handle(&self) -> Option<HANDLE> {
        self.surface.waitable_handle()
    }

    pub(super) fn capture_source(&self) -> Option<CaptureSource> {
        self.capture.as_ref().map(DockCapture::source)
    }

    /// The window moved its top-left to (`x`, `y`) on screen, at the same size: the glass
    /// refracts what is under it there, from the next crop on (the last one is drawn where it
    /// was meanwhile).
    pub(crate) fn move_to(&mut self, x: i32, y: i32) {
        if (self.rect.x, self.rect.y) == (x, y) {
            return;
        }
        self.rect.x = x;
        self.rect.y = y;
        if let Some(capture) = &self.capture {
            capture.request(self.rect, (self.rect.width as u32, self.rect.height as u32));
        }
    }

    pub(crate) fn present(
        &mut self,
        pixels: Option<&[u32]>,
        material: MenuMaterial,
        vsync: bool,
    ) -> Result<bool> {
        self.present_region(pixels.map(|p| (p, None)), material, vsync)
    }

    /// Presents the glass surface, optionally uploading either the entire foreground buffer
    /// (`dirty == None`) or only a clamped sub-rectangle (`dirty == Some(rect)`) via `D3D11_BOX`.
    pub(crate) fn present_region(
        &mut self,
        pixels: Option<(&[u32], Option<ScreenRect>)>,
        material: MenuMaterial,
        vsync: bool,
    ) -> Result<bool> {
        self.update_backdrop()?;
        self.material = material;
        if let Some((pixels, dirty)) = pixels {
            let surface_w = self.rect.width.max(0) as u32;
            let surface_h = self.rect.height.max(0) as u32;
            let row_pitch = surface_w * 4;
            match dirty {
                Some(rect) => {
                    if let Some(box_) = dirty_rect_to_d3d_box(rect, (surface_w, surface_h)) {
                        let offset =
                            (box_.top as usize) * (surface_w as usize) + box_.left as usize;
                        // SAFETY: `dirty_rect_to_d3d_box` clamps `box_` within `surface_w x surface_h`,
                        // and `pixels` holds the full popup surface (`surface_w * surface_h`).
                        unsafe {
                            self.context.UpdateSubresource(
                                &self.overlay.texture,
                                0,
                                Some(&box_),
                                pixels.as_ptr().add(offset).cast(),
                                row_pitch,
                                0,
                            );
                        }
                    }
                }
                None => {
                    // SAFETY: The renderer owns a full popup-sized premultiplied BGRA buffer.
                    unsafe {
                        self.context.UpdateSubresource(
                            &self.overlay.texture,
                            0,
                            None,
                            pixels.as_ptr().cast(),
                            row_pitch,
                            0,
                        );
                    }
                }
            }
        }
        self.draw();
        if vsync {
            self.surface.present_gpu_vsync()?;
        } else {
            self.surface.present_gpu()?;
        }
        Ok(!self.retry_crop)
    }

    pub(crate) fn present_backdrop(&mut self) -> Result<bool> {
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::menu_styler::MenuPalette;
    use shell_core::{AccentColor, Appearance, DockThemeMode, GlassParameter};
    use tidal_glass::math::Vec2;
    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA,
        D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice,
        ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

    pub(crate) struct HeadlessMenuGpu {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        program: Program,
    }

    impl HeadlessMenuGpu {
        pub(crate) fn new() -> Result<Self> {
            let mut device = None;
            let mut context = None;
            // SAFETY: Headless D3D11 device creation without any HWND or swap chain.
            let created = unsafe {
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if created.is_err() {
                unsafe {
                    D3D11CreateDevice(
                        None,
                        D3D_DRIVER_TYPE_WARP,
                        Default::default(),
                        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                        None,
                        D3D11_SDK_VERSION,
                        Some(&mut device),
                        None,
                        Some(&mut context),
                    )?;
                }
            }
            let device = device.ok_or(E_FAIL)?;
            let context = context.ok_or(E_FAIL)?;
            let (vs, ps) = menu_shaders()?;
            let program = Program::from_shaders(&device, vs, ps, size_of::<MenuMaterial>() as u32)?;
            Ok(Self {
                device,
                context,
                program,
            })
        }

        pub(crate) fn render(
            &self,
            size: (u32, u32),
            backdrop_bgra: &[u32],
            foreground_bgra: &[u32],
            mut material: MenuMaterial,
        ) -> Result<Vec<u32>> {
            let (w, h) = size;
            material.crop = [0.0, 0.0, w as f32, h as f32];
            material.sampling = [1.0 / w as f32, 1.0 / h as f32, 0.0, 1.0];

            let make_srv_tex = |pixels: &[u32]| -> Result<
                windows::Win32::Graphics::Direct3D11::ID3D11ShaderResourceView,
            > {
                let mut tex = None;
                let mut srv = None;
                let init = D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.as_ptr().cast(),
                    SysMemPitch: w * 4,
                    SysMemSlicePitch: 0,
                };
                // SAFETY: `pixels` holds `w * h` BGRA u32 pixels for this synchronous call.
                unsafe {
                    self.device.CreateTexture2D(
                        &D3D11_TEXTURE2D_DESC {
                            Width: w,
                            Height: h,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_DEFAULT,
                            BindFlags:
                                windows::Win32::Graphics::Direct3D11::D3D11_BIND_SHADER_RESOURCE.0
                                    as u32,
                            ..Default::default()
                        },
                        Some(&init),
                        Some(&mut tex),
                    )?;
                    let tex = tex.ok_or(E_FAIL)?;
                    self.device
                        .CreateShaderResourceView(&tex, None, Some(&mut srv))?;
                    srv.ok_or_else(|| E_FAIL.into())
                }
            };

            let desktop_srv = make_srv_tex(backdrop_bgra)?;
            let fg_srv = make_srv_tex(foreground_bgra)?;

            let mut rt_tex: Option<ID3D11Texture2D> = None;
            let mut rtv: Option<ID3D11RenderTargetView> = None;
            let mut staging: Option<ID3D11Texture2D> = None;
            let mut out = vec![0u32; (w * h) as usize];
            // SAFETY: Offscreen render target + test-only staging readback (never used at runtime).
            unsafe {
                self.device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_DEFAULT,
                        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut rt_tex),
                )?;
                let rt_tex = rt_tex.ok_or(E_FAIL)?;
                self.device
                    .CreateRenderTargetView(&rt_tex, None, Some(&mut rtv))?;
                let rtv = rtv.ok_or(E_FAIL)?;

                self.device.CreateTexture2D(
                    &D3D11_TEXTURE2D_DESC {
                        Width: w,
                        Height: h,
                        MipLevels: 1,
                        ArraySize: 1,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Usage: D3D11_USAGE_STAGING,
                        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                        ..Default::default()
                    },
                    None,
                    Some(&mut staging),
                )?;
                let staging = staging.ok_or(E_FAIL)?;

                self.context.UpdateSubresource(
                    &self.program.constants,
                    0,
                    None,
                    (&raw const material).cast(),
                    0,
                    0,
                );
                self.context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    Width: w as f32,
                    Height: h as f32,
                    MaxDepth: 1.0,
                    ..Default::default()
                }]));
                self.context.OMSetRenderTargets(Some(&[Some(rtv)]), None);
                self.context
                    .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                self.context.VSSetShader(&self.program.vertex, None);
                self.context.PSSetShader(&self.program.pixel, None);
                self.context
                    .PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
                self.context
                    .PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
                self.context
                    .PSSetShaderResources(0, Some(&[Some(desktop_srv), Some(fg_srv)]));
                self.context.Draw(3, 0);
                self.context.PSSetShaderResources(0, Some(&[None, None]));
                self.context.OMSetRenderTargets(None, None);

                self.context.CopyResource(&staging, &rt_tex);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
                for y in 0..h as usize {
                    let src_row = std::slice::from_raw_parts(
                        mapped
                            .pData
                            .cast::<u8>()
                            .add(y * mapped.RowPitch as usize)
                            .cast::<u32>(),
                        w as usize,
                    );
                    out[y * w as usize..(y + 1) * w as usize].copy_from_slice(src_row);
                }
                self.context.Unmap(&staging, 0);
            }
            Ok(out)
        }
    }

    fn unpack(px: u32) -> (u8, u8, u8, u8) {
        (
            ((px >> 16) & 0xFF) as u8,
            ((px >> 8) & 0xFF) as u8,
            (px & 0xFF) as u8,
            ((px >> 24) & 0xFF) as u8,
        )
    }

    fn relative_luma(r: u8, g: u8, b: u8) -> f32 {
        let lin = |c: u8| {
            let v = c as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
    }

    fn contrast_ratio(bg: (u8, u8, u8), fg: (u8, u8, u8)) -> f32 {
        let a = relative_luma(bg.0, bg.1, bg.2);
        let b = relative_luma(fg.0, fg.1, fg.2);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    fn write_bmp(path: &std::path::Path, w: u32, h: u32, bgra: &[u32]) {
        let row_bytes = w * 3;
        let pad = (4 - (row_bytes % 4)) % 4;
        let stride = row_bytes + pad;
        let img_size = stride * h;
        let file_size = 54 + img_size;
        let mut buf = Vec::with_capacity(file_size as usize);
        buf.extend_from_slice(b"BM");
        buf.extend_from_slice(&file_size.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&54u32.to_le_bytes());
        buf.extend_from_slice(&40u32.to_le_bytes());
        buf.extend_from_slice(&(w as i32).to_le_bytes());
        buf.extend_from_slice(&(-(h as i32)).to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&24u16.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&img_size.to_le_bytes());
        buf.extend_from_slice(&2835u32.to_le_bytes());
        buf.extend_from_slice(&2835u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        for y in 0..h as usize {
            for x in 0..w as usize {
                let (r, g, b, _) = unpack(bgra[y * w as usize + x]);
                buf.push(b);
                buf.push(g);
                buf.push(r);
            }
            buf.resize(buf.len() + pad as usize, 0);
        }
        let _ = std::fs::write(path, buf);
    }

    #[test]
    fn live_controls_change_the_same_offscreen_menu_scene() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let size = (128, 120);
        let body = GlassShape::rounded(Vec2::new(64.0, 60.0), Vec2::new(40.0, 36.0), 16.0, 4.0);
        let backdrop: Vec<_> = (0..size.1)
            .flat_map(|y| {
                (0..size.0).map(move |x| {
                    0xFF00_0000
                        | (((x * 23 + y * 5) % 165) << 16)
                        | (((x * 7 + y * 31) % 190) << 8)
                        | ((x * 13 + y * 7) % 225)
                })
            })
            .collect();
        let foreground = vec![0; backdrop.len()];
        let render = |appearance| {
            let theme = DockTheme::light().with_appearance(appearance, false);
            let palette = MenuPalette::for_dock_theme(&theme);
            let material = MenuMaterial::new(
                body,
                [0.0; 4],
                [1.0, 1.0, 0.0, 0.0],
                [0.0; 4],
                [64.0, 60.0, 30.0, 12.0],
                [8.0, 1.0],
                1.0,
                &theme,
                &palette,
            );
            gpu.render(size, &backdrop, &foreground, material).unwrap()
        };
        let base = render(Appearance::default());
        for parameter in GlassParameter::ALL {
            let mut appearance = Appearance::default();
            parameter.set_fraction(&mut appearance.glass, 0.0);
            assert_ne!(
                base,
                render(appearance),
                "{parameter:?} did not change the menu"
            );
        }
        let mut appearance = Appearance::default();
        appearance.glass.tint_color = AccentColor::Purple;
        assert_ne!(base, render(appearance));
        assert_ne!(
            base,
            render(Appearance {
                accent: AccentColor::Green,
                ..Appearance::default()
            })
        );
    }

    /// Wherever its labels can be read without help, a menu is the Dock's glass to the pixel: the
    /// same tint, colour and rim, at any glass setting.
    #[test]
    fn a_menu_is_the_docks_own_glass_with_every_setting() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let size = (240u32, 200u32);
        let body = GlassShape::rounded(Vec2::new(120.0, 100.0), Vec2::new(88.0, 68.0), 20.0, 4.0);
        let empty = vec![0u32; (size.0 * size.1) as usize];
        let strong = shell_core::GlassProfile {
            tint_level: Some(0.35),
            tint_color: AccentColor::Blue,
            refraction_strength: 1.6,
            saturation_boost: 1.4,
            rim_light_intensity: 1.59,
            bevel_width: 8.0,
            ..shell_core::GlassProfile::default()
        };
        for glass in [shell_core::GlassProfile::default(), strong] {
            for (dark, backdrop) in [(false, 0xFF_F4F0EC), (true, 0xFF_161A20)] {
                let mode = if dark { DockThemeMode::Dark } else { DockThemeMode::Light };
                let theme = DockTheme::from_mode(mode).with_appearance(
                    Appearance {
                        glass: shell_core::GlassProfile {
                            style: shell_core::GlassMode::fixed(mode),
                            ..glass
                        },
                        ..Appearance::default()
                    },
                    dark,
                );
                let menu = MenuMaterial::new(
                    body,
                    [0.0; 4],
                    [1.0, 1.0, 0.0, 1.0],
                    [0.0; 4],
                    [0.0; 4],
                    [8.0, 0.0],
                    1.0,
                    &theme,
                    &MenuPalette::for_dock_theme(&theme),
                );
                let desktop = vec![backdrop; empty.len()];
                let menu_px = gpu.render(size, &desktop, &empty, menu).unwrap();
                let dock = menu.with_dock_pill(&theme, 1.0);
                let dock_px = gpu.render(size, &desktop, &empty, dock).unwrap();
                // The middle, inside the bevel, and the lit edge itself.
                for (x, y) in [(120, 100), (120, 36), (120, 32), (32, 100), (207, 100)] {
                    let at = (y * size.0 + x) as usize;
                    let (a, b) = (unpack(menu_px[at]), unpack(dock_px[at]));
                    let apart = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1)).max(a.2.abs_diff(b.2));
                    assert!(apart <= 6, "{mode:?} at {x},{y}: menu {a:?}, Dock {b:?}");
                }
            }
        }
    }

    #[test]
    fn offscreen_light_menu_shader_avoids_flat_gray_and_renders_glass_optics() {
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let (w, h) = (264u32, 224u32);
        let pad = 32.0f32;
        let cap_w = w as f32 - pad * 2.0;
        let cap_h = h as f32 - pad * 2.0;
        let body = GlassShape::rounded(
            Vec2::new(w as f32 * 0.5, h as f32 * 0.5),
            Vec2::new(cap_w * 0.5, cap_h * 0.5),
            20.0,
            4.0,
        );
        let light = MenuPalette::for_theme(DockThemeMode::Light);
        let dark = MenuPalette::for_theme(DockThemeMode::Dark);
        let light_theme = DockTheme::light();
        let dark_theme = DockTheme::dark();
        let empty_fg = vec![0u32; (w * h) as usize];

        let light_mat = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [0.0; 4],
            [w as f32 * 0.5, pad + 6.0 + 14.0, cap_w * 0.5 - 6.0, 14.0],
            [14.0, 0.0],
            1.0,
            &light_theme,
            &light,
        );

        // 1. Uniform dark-gray sweep (#00, #20, #40, #60, #FF): no flat #7C-#82 card,
        //    strong monotonic translucency slope, and >= 4.5 WCAG contrast for #0A0C10 text.
        let mut centers = Vec::new();
        for shade in [0x00u8, 0x20, 0x40, 0x60, 0xFF] {
            let bg = 0xFF00_0000 | ((shade as u32) << 16) | ((shade as u32) << 8) | (shade as u32);
            let pixels = gpu
                .render((w, h), &vec![bg; (w * h) as usize], &empty_fg, light_mat)
                .expect("offscreen render");
            let (r, g, b, a) = unpack(pixels[(h as usize / 2) * w as usize + (w as usize / 2)]);
            assert_eq!(a, 255);
            let cr = contrast_ratio((r, g, b), (0x0A, 0x0C, 0x10));
            assert!(
                cr >= 4.5,
                "light menu over #{shade:02X}{shade:02X}{shade:02X} landed at #{r:02X}{g:02X}{b:02X} (CR={cr:.2} < 4.5)"
            );
            centers.push((shade, (r, g, b)));

            // Verify specular rim light peaks cleanly on the outer edge and opposite corners,
            // and never creates a dark inner pillow on uniform backdrops.
            if shade == 0x40 {
                let unpremul_r = |px: u32| -> u8 {
                    let (pr, _, _, pa) = unpack(px);
                    if pa == 0 {
                        0
                    } else {
                        ((pr as u32 * 255) / pa as u32).min(255) as u8
                    }
                };
                let top_rim = (0..4usize)
                    .map(|k| unpremul_r(pixels[(pad as usize + k) * w as usize + (w as usize / 2)]))
                    .max()
                    .unwrap();
                let top_left_corner = (0..8usize)
                    .map(|k| {
                        unpremul_r(pixels[(pad as usize + k) * w as usize + (pad as usize + k)])
                    })
                    .max()
                    .unwrap();
                let bottom_right_corner = (0..8usize)
                    .map(|k| {
                        let y = h as usize - 1 - pad as usize - k;
                        let x = w as usize - 1 - pad as usize - k;
                        unpremul_r(pixels[y * w as usize + x])
                    })
                    .max()
                    .unwrap();
                let inner_bevel =
                    unpack(pixels[(pad as usize + 12) * w as usize + (w as usize / 2)]);
                // The Dock's rim light: along the edge, strongest at the two lit corners.
                assert!(
                    top_rim > r + 15,
                    "outer rim ({top_rim}) should gleam brighter than interior ({r})"
                );
                assert!(
                    top_left_corner > top_rim + 10,
                    "top-left corner ({top_left_corner}) should peak crisply above straight rim ({top_rim})"
                );
                assert!(
                    bottom_right_corner > top_rim + 8,
                    "bottom-right opposite corner ({bottom_right_corner}) should also peak crisply above straight rim ({top_rim})"
                );
                assert!(
                    inner_bevel.0 >= r,
                    "bevel ({}) must never darken below interior ({r}) (no dark inner pillow)",
                    inner_bevel.0
                );

                // Verify wide diffuse shadow below the capsule and exact 0 alpha at window border.
                let under_shadow =
                    unpack(pixels[(h as usize - pad as usize + 4) * w as usize + (w as usize / 2)]);
                let far_shadow = unpack(
                    pixels[(h as usize - pad as usize + 14) * w as usize + (w as usize / 2)],
                );
                let border_px = unpack(pixels[(h as usize - 1) * w as usize + (w as usize / 2)]);
                assert!(
                    under_shadow.3 >= 50,
                    "shadow under menu should be clearly visible (alpha={})",
                    under_shadow.3
                );
                assert!(
                    far_shadow.3 > 8 && far_shadow.3 < under_shadow.3,
                    "shadow should feather softly outward (near={}, far={})",
                    under_shadow.3,
                    far_shadow.3
                );
                assert_eq!(
                    border_px.3, 0,
                    "shadow must reach exact 0 before window edge"
                );
            }
        }
        let c20 = centers[1].1;
        let c40 = centers[2].1;
        let c60 = centers[3].1;
        assert!(
            c20.0 >= 0x90,
            "#202020 must lift cleanly above muddy #7C-#82 cement gray (got #{:02X}{:02X}{:02X})",
            c20.0,
            c20.1,
            c20.2
        );
        // Light enough for black labels over dark content, and still glass: it follows what is
        // behind it.
        assert!(
            c20.0 >= 0xA8 && c60.0 >= c20.0 + 4 && c40.0 > c20.0 + 1,
            "light glass must stay light and still follow #20->#40->#60 (got #20->{:02X}, #40->{:02X}, #60->{:02X})",
            c20.0,
            c40.0,
            c60.0
        );

        // 2. Vibrancy preservation over rich dark blue #1A4A8A.
        let blue_bg = vec![0xFF_1A4A8A; (w * h) as usize];
        let blue_px = gpu
            .render((w, h), &blue_bg, &empty_fg, light_mat)
            .expect("blue render");
        let (br, _, bb, _) = unpack(blue_px[(h as usize / 2) * w as usize + (w as usize / 2)]);
        assert!(
            bb > br + 45,
            "rich blue backdrop should keep vivid tint through light glass (got #{br:02X}..{bb:02X})"
        );

        // 3. Refraction lens + RGB chromatic dispersion along high-contrast edge crossing the lip.
        let mut split_bg = vec![0xFF_181818; (w * h) as usize];
        for y in 0..h as usize {
            for x in 0..w as usize {
                // Sharp dark-to-bright boundary where the inward-refracted lip taps straddle the edge
                // (the Dock's lens reaches this far in with the default settings).
                if x >= pad as usize + 20 {
                    split_bg[y * w as usize + x] = 0xFF_F5F5F5;
                }
            }
        }
        let split_px = gpu
            .render((w, h), &split_bg, &empty_fg, light_mat)
            .expect("dispersion render");
        let mut max_rb_split = 0u8;
        let mid_y = h as usize / 2;
        for dx in 1..8usize {
            let (pr, _, pb, _) = unpack(split_px[mid_y * w as usize + pad as usize + dx]);
            max_rb_split = max_rb_split.max(pr.abs_diff(pb));
        }
        assert!(
            max_rb_split >= 6,
            "outer squircle lip should exhibit visible subtle RGB dispersion (max |R-B|={max_rb_split})"
        );

        // 4. Concentric vibrant macOS blue hover highlight + white glyph inversion.
        let hover_mat = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [0.0; 4],
            [w as f32 * 0.5, pad + 6.0 + 14.0, cap_w * 0.5 - 6.0, 14.0],
            [14.0, 1.0],
            1.0,
            &light_theme,
            &light,
        );
        let mut fg = vec![0u32; (w * h) as usize];
        let glyph_y = pad as usize + 20;
        let glyph_x = w as usize / 2;
        // Foreground text color is smoothly crossfaded per-row by `glass_menu::row_hover_blend`.
        fg[glyph_y * w as usize + glyph_x] = 0xFF_FFFFFF;
        let hover_px = gpu
            .render((w, h), &vec![0xFF_303030; (w * h) as usize], &fg, hover_mat)
            .expect("hover render");
        let (hr, hg, hb, _) = unpack(hover_px[glyph_y * w as usize + glyph_x + 12]);
        assert!(
            hb > 190 && hb > hr + 140 && hg > 90,
            "hovered row should show vibrant macOS blue (got #{hr:02X}{hg:02X}{hb:02X})"
        );
        let (tr, tg, tb, _) = unpack(hover_px[glyph_y * w as usize + glyph_x]);
        assert!(
            tr > 245 && tg > 245 && tb > 245,
            "hovered glyph should composite cleanly in crisp white (got #{tr:02X}{tg:02X}{tb:02X})"
        );

        // 5. Dark mode keeps white text readable over pure white backdrop.
        let dark_mat = MenuMaterial::new(
            body,
            [0.0; 4],
            [1.0, 1.0, 0.0, 0.0],
            [0.0; 4],
            [0.0; 4],
            [14.0, 0.0],
            1.0,
            &dark_theme,
            &dark,
        );
        let dark_px = gpu
            .render(
                (w, h),
                &vec![0xFF_FFFFFF; (w * h) as usize],
                &empty_fg,
                dark_mat,
            )
            .expect("dark render");
        let (dr, dg, db, _) = unpack(dark_px[(h as usize / 2) * w as usize + (w as usize / 2)]);
        assert!(
            contrast_ratio((dr, dg, db), (255, 255, 255)) >= 4.5,
            "dark menu over white should keep white text readable (got #{dr:02X}{dg:02X}{db:02X})"
        );

        if let Ok(dir) = std::env::var("MAKO_DUMP_MENU_PREVIEW") {
            let out_dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(out_dir);
            let color_bg: Vec<u32> = (0..h as usize)
                .flat_map(|y| {
                    (0..w as usize).map(move |x| {
                        let fx = x as f32 / w as f32;
                        let fy = y as f32 / h as f32;
                        let r = (24.0 + 165.0 * fx * (1.0 - 0.4 * fy)) as u32;
                        let g = (48.0 + 120.0 * fy) as u32;
                        let b = (110.0 + 125.0 * (1.0 - fx)) as u32;
                        let stripe = ((x as i32 - y as i32).abs() < 8) || (y % 44 < 4);
                        if stripe {
                            0xFF_EAEFF6
                        } else {
                            0xFF00_0000 | (r << 16) | (g << 8) | b
                        }
                    })
                })
                .collect();
            let scenes = [
                vec![0xFF_202020; (w * h) as usize],
                vec![0xFF_404040; (w * h) as usize],
                vec![0xFF_606060; (w * h) as usize],
                split_bg,
                color_bg,
            ];
            let strip_w = w * scenes.len() as u32;
            let mut strip = vec![0xFF_000000u32; (strip_w * h) as usize];
            for (idx, bg) in scenes.iter().enumerate() {
                let rendered = gpu
                    .render((w, h), bg, &empty_fg, hover_mat)
                    .expect("preview");
                for y in 0..h as usize {
                    for x in 0..w as usize {
                        let (br, bgc, bb, _) = unpack(bg[y * w as usize + x]);
                        let (fr, fg_c, fb, fa) = unpack(rendered[y * w as usize + x]);
                        let inv = 255 - fa as u32;
                        let cr = (fr as u32 + (br as u32 * inv + 127) / 255).min(255);
                        let cg = (fg_c as u32 + (bgc as u32 * inv + 127) / 255).min(255);
                        let cb = (fb as u32 + (bb as u32 * inv + 127) / 255).min(255);
                        strip[y * strip_w as usize + idx * w as usize + x] =
                            0xFF00_0000 | (cr << 16) | (cg << 8) | cb;
                    }
                }
            }
            write_bmp(&out_dir.join("menu_preview.bmp"), strip_w, h, &strip);
        }
    }

    #[test]
    fn offscreen_unified_liquid_morph_open_and_close_across_backdrops() {
        use super::super::{
            CloseMorphInput, LiquidMorphInput, compute_close_morph_frame,
            compute_liquid_morph_frame,
        };
        use tidal_glass::math::{Spring1D, SpringParams};

        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let scale = 1.0f32;
        let cap_w = 200.0f32;
        let cap_h = 180.0f32;
        let shadow_pad = 32.0f32;
        let gap_above_pill = 14.0f32;
        let w = (cap_w + shadow_pad * 2.0) as u32;
        let h = (cap_h + shadow_pad * 2.0) as u32;
        let base_bottom = shadow_pad + cap_h;
        let dock_lip_y = base_bottom + gap_above_pill;
        let final_cx = shadow_pad + cap_w * 0.5;
        let corner_radius = 20.0f32;

        const MORPH_LIFT_PARAMS: SpringParams = SpringParams {
            stiffness: 420.0,
            damping: 36.0,
        };
        const MORPH_H_PARAMS: SpringParams = SpringParams {
            stiffness: 460.0,
            damping: 38.0,
        };
        const MORPH_W_PARAMS: SpringParams = SpringParams {
            stiffness: 355.0,
            damping: 33.5,
        };

        let mut morph_lift = Spring1D::new(0.0);
        morph_lift.velocity = 3.0;
        morph_lift.set_target(1.0);
        let mut morph_w = Spring1D::new(38.0 * scale);
        morph_w.velocity = 220.0 * scale;
        morph_w.set_target(cap_w);
        let mut morph_h = Spring1D::new(34.0 * scale);
        morph_h.velocity = 380.0 * scale;
        morph_h.set_target(cap_h);

        let dt = 1.0 / 120.0;
        let open_steps: [usize; 7] = [2, 5, 8, 12, 16, 22, 36];
        let mut open_frames = Vec::new();
        let mut all_open_frames = Vec::with_capacity(36);
        let mut elapsed = 0.0f32;

        for step in 1..=36usize {
            elapsed += dt;
            let settled = step == 36;
            if !settled {
                morph_lift.step(dt, MORPH_LIFT_PARAMS);
                morph_h.step(dt, MORPH_H_PARAMS);
                morph_w.step(dt, MORPH_W_PARAMS);
            }
            let f = compute_liquid_morph_frame(LiquidMorphInput {
                settled,
                elapsed,
                lift: if settled { 1.0 } else { morph_lift.value },
                morph_w: if settled { cap_w } else { morph_w.value },
                morph_h: if settled { cap_h } else { morph_h.value },
                final_cx,
                base_bottom,
                capsule_w: cap_w,
                capsule_h: cap_h,
                corner_radius,
                dock_origin_x: final_cx,
                dock_lip_y,
                scale,
            });
            if open_steps.contains(&step) {
                open_frames.push(compute_liquid_morph_frame(LiquidMorphInput {
                    settled,
                    elapsed,
                    lift: if settled { 1.0 } else { morph_lift.value },
                    morph_w: if settled { cap_w } else { morph_w.value },
                    morph_h: if settled { cap_h } else { morph_h.value },
                    final_cx,
                    base_bottom,
                    capsule_w: cap_w,
                    capsule_h: cap_h,
                    corner_radius,
                    dock_origin_x: final_cx,
                    dock_lip_y,
                    scale,
                }));
            }
            all_open_frames.push(f);
        }

        let close_ts: [f32; 6] = [0.0, 0.20, 0.40, 0.60, 0.80, 0.94];
        let close_frames: Vec<_> = close_ts
            .iter()
            .map(|&ct| {
                compute_close_morph_frame(CloseMorphInput {
                    close_t: ct,
                    start_w: cap_w,
                    start_h: cap_h,
                    start_cx: final_cx,
                    start_bottom: base_bottom,
                    start_radius: corner_radius,
                    scale,
                })
            })
            .collect();

        // Objective checks: smooth monotonic opening (zero mid-flight stall), restrained meniscus,
        // clean pinch-off, and discreet close with ZERO meniscus or bead returning to Dock.
        assert!(open_frames[0].meniscus[2] > 12.0 && open_frames[0].meniscus[2] <= 17.0);
        assert!(open_frames[3].meniscus[3] < 1.0 && open_frames[3].bead[2] > 1.5);
        assert_eq!(open_frames[6].meniscus, [0.0; 4]);
        assert_eq!(open_frames[6].bead, [0.0; 4]);
        for cf in &close_frames {
            assert_eq!(
                cf.meniscus, [0.0; 4],
                "close must never recreate Dock meniscus"
            );
            assert_eq!(
                cf.bead, [0.0; 4],
                "close must never spawn Dock droplet/pearl"
            );
        }
        // Verify smooth C-infinity acceleration (width increases monotonically until gentle settle).
        for win in all_open_frames[..16].windows(2) {
            assert!(
                win[1].body.half_size.x >= win[0].body.half_size.x,
                "width should grow monotonically during opening (no mid-flight deceleration stall)"
            );
        }

        let light = MenuPalette::for_theme(DockThemeMode::Light);
        let empty_fg = vec![0u32; (w * h) as usize];

        let make_bg = |kind: usize| -> Vec<u32> {
            (0..h as usize)
                .flat_map(|y| {
                    (0..w as usize).map(move |x| {
                        let fx = x as f32 / w as f32;
                        let fy = y as f32 / h as f32;
                        let (mut r, mut g, mut b) = match kind {
                            // 0: Uniform dark #282828 (hardest color-cohesion stress test!)
                            0 => (40u32, 40u32, 42u32),
                            // 1: Rich blue-magenta gradient wallpaper
                            1 => (
                                (24.0 + 125.0 * fx) as u32,
                                (38.0 + 88.0 * fy) as u32,
                                (84.0 + 135.0 * (1.0 - fx * 0.6)) as u32,
                            ),
                            // 2: Bright light desktop #E4E9F0 with diagonal accent line
                            _ => {
                                if (x as i32 - y as i32).abs() < 6 {
                                    (72, 130, 210)
                                } else {
                                    (228, 233, 240)
                                }
                            }
                        };
                        if (y as f32) >= dock_lip_y {
                            let dy = y as f32 - dock_lip_y;
                            let lift = if dy < 1.5 { 110 } else { 22 };
                            r = (r + lift).min(255);
                            g = (g + lift).min(255);
                            b = (b + lift + 8).min(255);
                        }
                        0xFF00_0000 | (r << 16) | (g << 8) | b
                    })
                })
                .collect()
        };

        let bgs = [make_bg(0), make_bg(1), make_bg(2)];

        let render_grid = |frames: &[super::super::LiquidMorphFrame]| -> (u32, u32, Vec<u32>) {
            let gw = w * frames.len() as u32;
            let gh = h * bgs.len() as u32;
            let mut grid = vec![0xFF_000000u32; (gw * gh) as usize];
            for (row, bg) in bgs.iter().enumerate() {
                for (col, frame) in frames.iter().enumerate() {
                    let mat = MenuMaterial::new(
                        frame.body,
                        frame.meniscus,
                        frame.morph_fx,
                        frame.bead,
                        [0.0; 4],
                        [14.0, 0.0],
                        scale,
                        &DockTheme::light(),
                        &light,
                    );
                    let rendered = gpu.render((w, h), bg, &empty_fg, mat).expect("morph frame");
                    // Regression guard: when the Dock capillary shelf participates in the SDF,
                    // pixels below `dock_lip_y + 3` must NEVER leak a rectangular glass band over the Dock.
                    if frame.meniscus[2] > 0.15 {
                        let check_y = (dock_lip_y as usize + 5).min(h as usize - 1);
                        let (_, _, _, below_a) =
                            unpack(rendered[check_y * w as usize + (w as usize / 2)]);
                        assert_eq!(
                            below_a, 0,
                            "no glass band may ever leak below dock_lip_y (col={col}, alpha={below_a})"
                        );
                    }
                    for y in 0..h as usize {
                        for x in 0..w as usize {
                            let (br, bgc, bb, _) = unpack(bg[y * w as usize + x]);
                            let (fr, fg_c, fb, fa) = unpack(rendered[y * w as usize + x]);
                            let inv = 255 - fa as u32;
                            let cr = (fr as u32 + (br as u32 * inv + 127) / 255).min(255);
                            let cg = (fg_c as u32 + (bgc as u32 * inv + 127) / 255).min(255);
                            let cb = (fb as u32 + (bb as u32 * inv + 127) / 255).min(255);
                            grid[(row * h as usize + y) * gw as usize + col * w as usize + x] =
                                0xFF00_0000 | (cr << 16) | (cg << 8) | cb;
                        }
                    }
                }
            }
            (gw, gh, grid)
        };

        let (ow, oh, open_grid) = render_grid(&open_frames);
        let (cw, ch, close_grid) = render_grid(&close_frames);

        if let Ok(dir) = std::env::var("MAKO_DUMP_DROPLET_STRIP") {
            let out_dir = std::path::Path::new(&dir);
            let _ = std::fs::create_dir_all(out_dir);
            write_bmp(&out_dir.join("unified_open_grid.bmp"), ow, oh, &open_grid);
            write_bmp(&out_dir.join("unified_close_grid.bmp"), cw, ch, &close_grid);
        }
    }

    /// Renders a settled menu over a desktop-like backdrop (wallpaper, a dark editor and a white
    /// document) in every material, to compare them by eye:
    /// `MAKO_MENU_SNAPSHOT_DIR=<dir> cargo test -p platform-windows menu_material_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn menu_material_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_MENU_SNAPSHOT_DIR").map(std::path::PathBuf::from)
        else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let (w, h) = (560u32, 320u32);
        let backdrop: Vec<u32> = (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let line = y % 18 >= 6 && y % 18 < 12 && (x * 7 + y * 3) % 97 < 70;
                    let (r, g, b) = if y < 44 {
                        let t = x as f32 / w as f32;
                        (
                            (120.0 + 120.0 * t) as u32,
                            (80.0 + 40.0 * t) as u32,
                            (210.0 - 150.0 * t) as u32,
                        )
                    } else if x < w / 2 {
                        if line && (x / 40) % 3 == 0 {
                            (86, 156, 214)
                        } else if line {
                            (206, 210, 218)
                        } else {
                            (30, 31, 34)
                        }
                    } else if line {
                        (32, 32, 32)
                    } else {
                        (255, 255, 255)
                    };
                    0xFF00_0000 | (r << 16) | (g << 8) | b
                })
            })
            .collect();
        let foreground = vec![0; backdrop.len()];
        let body = GlassShape::rounded(Vec2::new(280.0, 172.0), Vec2::new(150.0, 118.0), 12.0, 4.0);
        // A glass set far from the defaults in Settings, which every surface has to follow.
        let strong = shell_core::GlassProfile {
            tint_level: Some(0.18),
            refraction_strength: 1.6,
            saturation_boost: 1.0,
            rim_light_intensity: 1.59,
            bevel_width: 8.0,
            ..shell_core::GlassProfile::default()
        };
        let strong = DockTheme::light().with_appearance(
            Appearance {
                glass: strong,
                ..Appearance::default()
            },
            false,
        );
        for (theme_name, theme) in [
            ("light", DockTheme::light()),
            ("dark", DockTheme::dark()),
            ("strong", strong),
        ] {
            let palette = MenuPalette::for_dock_theme(&theme);
            for (material_name, standard) in [("standard", 1.0), ("dock", 0.0), ("pill", 0.0)] {
                let material = MenuMaterial::new(
                    body,
                    [0.0; 4],
                    [1.0, 1.0, 0.0, standard],
                    [0.0; 4],
                    [280.0, 120.0, 140.0, 12.0],
                    [8.0, 0.0],
                    1.0,
                    &theme,
                    &palette,
                );
                // `pill`: the Dock itself, to compare the menus with.
                let material = if material_name == "pill" {
                    material.with_dock_pill(&theme, 1.0)
                } else {
                    material
                };
                let out = gpu
                    .render((w, h), &backdrop, &foreground, material)
                    .unwrap();
                let rgb: Vec<u8> = out
                    .iter()
                    .zip(&backdrop)
                    .flat_map(|(&px, &bg)| {
                        let a = (px >> 24) as f32 / 255.0;
                        [16u32, 8, 0].map(|shift| {
                            let fg = ((px >> shift) & 0xFF) as f32;
                            let under = ((bg >> shift) & 0xFF) as f32;
                            (fg + under * (1.0 - a)).round().clamp(0.0, 255.0) as u8
                        })
                    })
                    .collect();
                std::fs::write(
                    dir.join(format!("menu-{material_name}-{theme_name}.png")),
                    crate::test_png::encode_png(w, h, &rgb),
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn dirty_rect_to_d3d_box_clamps_and_rejects_empty_regions() {
        assert!(dirty_rect_to_d3d_box(ScreenRect::new(10, 10, 0, 20), (300, 400)).is_none());
        assert!(dirty_rect_to_d3d_box(ScreenRect::new(350, 10, 20, 20), (300, 400)).is_none());
        assert!(dirty_rect_to_d3d_box(ScreenRect::new(-50, -50, 20, 20), (300, 400)).is_none());

        let b = dirty_rect_to_d3d_box(ScreenRect::new(-10, 25, 100, 500), (300, 400)).unwrap();
        assert_eq!(
            (b.left, b.top, b.right, b.bottom, b.front, b.back),
            (0, 25, 90, 400, 0, 1)
        );
    }
}

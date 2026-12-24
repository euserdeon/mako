//! Pieces of Control Center's glass over a picture already in memory (Sonari's Start Page),
//! drawn into that picture. It has no window, takes no picture of the screen and does nothing in
//! between: what it drew is kept by whoever asked, until the glass or what is behind it changes.

use shell_core::{DockTheme, ScreenRect};
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, RECT};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD,
    D3D11_BOX, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CPU_ACCESS_READ, D3D11_CULL_NONE, D3D11_FILL_SOLID, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_RASTERIZER_DESC, D3D11_RENDER_TARGET_BLEND_DESC, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11_USAGE_STAGING, D3D11_VIEWPORT, ID3D11BlendState, ID3D11Device, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::Result;

use crate::dock_glass::Program;
use crate::glass_blur::{Backdrop, GlassBlur};
use crate::glass_ink::Behind;
use crate::glass_menu::gpu::{GlassText, GlassTile, MAX_GLASS_TILES, MenuMaterial, menu_program};
use crate::gpu::Gpu;
use crate::menu_styler::MenuPalette;

/// What pieces drawn together look like.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PlateLook {
    pub theme: DockTheme,
    pub scale: f32,
    /// How deep the glass is: how far its edge bends what is behind, `1` as Control Center's.
    pub depth: f32,
    /// How far it blurs what is behind, in DIPs (a deviation); as Control Center's does when `None`.
    pub blur: Option<f32>,
    /// How much of the colour of `dye` it has, that being its fourth value.
    pub dye: [f32; 4],
    /// How far that is a plain coat (`1`), the same all over, and not lit as a cover's colour is.
    pub even: f32,
}

/// The pictures drawn with, each as large as the page.
struct Pictures {
    size: (u32, u32),
    behind: ID3D11Texture2D,
    behind_view: ID3D11ShaderResourceView,
    target: ID3D11Texture2D,
    target_view: ID3D11RenderTargetView,
    back: ID3D11Texture2D,
    /// What is behind, blurred as Control Center's glass has it and as a look of its own does. One
    /// holds one blur: pieces of both on a page would have it made anew for each, frame by frame.
    blurs: [GlassBlur; 2],
}

// SAFETY: The device is free-threaded and nobody else draws with it (`Gpu::alone`); its context is
// reached only through `&mut self`, so by one thread at a time, whichever it is given to.
unsafe impl Send for GlassPlate {}

pub(crate) struct GlassPlate {
    gpu: Gpu,
    program: Program,
    over: ID3D11BlendState,
    cut: ID3D11RasterizerState,
    pictures: Option<Pictures>,
    /// How much there is to see in what is behind.
    busy: f32,
    turn: u32,
}

impl GlassPlate {
    /// How far round a piece it draws (its shadow) or sees (what its edge bends), in DIPs.
    pub(crate) const REACH: f32 = 40.0;

    /// Takes a while the first time (the shader is compiled, and the display's driver makes its own
    /// of it): not for the thread that draws the window.
    pub(crate) fn new() -> Option<Self> {
        let gpu = Gpu::alone(None)?;
        let program = menu_program(gpu.device()).ok()?;
        let mut over = None;
        let mut cut = None;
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
        let raster = D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), ..Default::default() };
        // SAFETY: States of this device, described in full.
        unsafe {
            gpu.device().CreateBlendState(&blend, Some(&mut over)).ok()?;
            gpu.device().CreateRasterizerState(&raster, Some(&mut cut)).ok()?;
        }
        Some(Self { program, over: over?, cut: cut?, gpu, pictures: None, busy: 0.0, turn: 0 })
    }

    /// Lets go of the pictures it draws with, which are as large as the page.
    pub(crate) fn rest(&mut self) {
        self.pictures = None;
    }

    /// `pixels` (a page `width` across) is what is behind the glass from now on.
    pub(crate) fn put_behind(&mut self, pixels: &[u32], width: usize) -> Result<()> {
        let size = (width as u32, pixels.len().checked_div(width).unwrap_or(0) as u32);
        if size.0 == 0 || size.1 == 0 {
            return Err(E_INVALIDARG.into());
        }
        if self.pictures.as_ref().is_none_or(|p| p.size != size) {
            self.pictures = None;
            self.pictures = Some(Pictures::new(self.gpu.device(), size)?);
        }
        let pictures = self.pictures.as_ref().ok_or(E_FAIL)?;
        self.turn = self.turn.wrapping_add(1);
        self.busy = busy_of(pixels, width);
        // SAFETY: The texture is exactly as large as `pixels`.
        unsafe { self.gpu.context_alone().UpdateSubresource(&pictures.behind, 0, None, pixels.as_ptr().cast(), size.0 * 4, 0) };
        Ok(())
    }

    /// Puts in `page` (as large as what is behind) its `parts` anew: what is behind there, with
    /// `pieces` over it. Those of a look are drawn together.
    pub(crate) fn draw(&mut self, page: &mut [u32], pieces: &[(PlateLook, Vec<GlassTile>)], parts: &[ScreenRect]) -> Result<()> {
        let pictures = self.pictures.as_mut().ok_or(E_FAIL)?;
        let (w, h) = (pictures.size.0 as i32, pictures.size.1 as i32);
        if page.len() != w as usize * h as usize {
            return Err(E_INVALIDARG.into());
        }
        let parts: Vec<RECT> = parts
            .iter()
            .map(|p| RECT { left: p.x.clamp(0, w), top: p.y.clamp(0, h), right: p.right().clamp(0, w), bottom: p.bottom().clamp(0, h) })
            .filter(|p| p.left < p.right && p.top < p.bottom)
            .collect();
        let context = self.gpu.context_alone();
        let boxed = |p: &RECT| D3D11_BOX { left: p.left as u32, top: p.top as u32, front: 0, right: p.right as u32, bottom: p.bottom as u32, back: 1 };
        for part in &parts {
            // SAFETY: `part` is inside both textures, which are of one size.
            unsafe { context.CopySubresourceRegion(&pictures.target, 0, part.left as u32, part.top as u32, 0, &pictures.behind, 0, Some(&boxed(part))) };
        }
        for (look, tiles) in pieces {
            for tiles in tiles.chunks(MAX_GLASS_TILES) {
                let reach = Self::REACH * look.scale;
                let round = tiles.iter().fold(RECT { left: w, top: h, right: 0, bottom: 0 }, |r, t| RECT {
                    left: r.left.min((t.center[0] - t.half_size[0] - reach).floor() as i32),
                    top: r.top.min((t.center[1] - t.half_size[1] - reach).floor() as i32),
                    right: r.right.max((t.center[0] + t.half_size[0] + reach).ceil() as i32),
                    bottom: r.bottom.max((t.center[1] + t.half_size[1] + reach).ceil() as i32),
                });
                let cuts: Vec<RECT> = parts
                    .iter()
                    .map(|p| RECT { left: p.left.max(round.left), top: p.top.max(round.top), right: p.right.min(round.right), bottom: p.bottom.min(round.bottom) })
                    .filter(|p| p.left < p.right && p.top < p.bottom)
                    .collect();
                if cuts.is_empty() {
                    continue;
                }
                let mut material = material_of(look, self.busy, tiles);
                material.over(pictures.size, pictures.size);
                let backdrop = Backdrop { view: &pictures.behind_view, size: pictures.size, used: pictures.size, turn: self.turn };
                // Nothing of what is behind is seen in a coat that covers it whole.
                let covered = look.even >= 1.0 && look.dye[3] >= 1.0;
                let wide = material.blur_wanted().filter(|_| !covered).map(|deviation| {
                    let blur = &mut pictures.blurs[usize::from(look.blur.is_some())];
                    let view = blur.of(context, &backdrop, deviation);
                    material.blurred(blur.scale());
                    view
                });
                // SAFETY: Resources of this device, on the one thread that has it now.
                unsafe {
                    context.UpdateSubresource(&self.program.constants, 0, None, (&raw const material).cast(), 0, 0);
                    context.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
                    context.RSSetState(&self.cut);
                    context.OMSetRenderTargets(Some(&[Some(pictures.target_view.clone())]), None);
                    context.OMSetBlendState(&self.over, None, u32::MAX);
                    context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                    context.VSSetShader(&self.program.vertex, None);
                    context.PSSetShader(&self.program.pixel, None);
                    context.PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
                    context.PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
                    context.PSSetShaderResources(0, Some(&[Some(pictures.behind_view.clone()), None, wide, None]));
                    for cut in &cuts {
                        context.RSSetScissorRects(Some(&[*cut]));
                        context.Draw(3, 0);
                    }
                    context.PSSetShaderResources(0, Some(&[None, None, None, None]));
                    context.OMSetRenderTargets(None, None);
                    context.OMSetBlendState(None, None, u32::MAX);
                    context.RSSetState(None);
                }
            }
        }
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Reads back the parts just drawn, row by row, into the same places of `page`.
        unsafe {
            for part in &parts {
                context.CopySubresourceRegion(&pictures.back, 0, part.left as u32, part.top as u32, 0, &pictures.target, 0, Some(&boxed(part)));
            }
            context.Map(&pictures.back, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            for part in &parts {
                for y in part.top as usize..part.bottom as usize {
                    let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize).cast::<u32>().add(part.left as usize);
                    let row = std::slice::from_raw_parts(row, (part.right - part.left) as usize);
                    let at = y * w as usize + part.left as usize;
                    page[at..at + row.len()].copy_from_slice(row);
                }
            }
            context.Unmap(&pictures.back, 0);
        }
        Ok(())
    }
}

/// How much there is to see in `pixels` (a page `width` across), `0..=1`: how far what is bright
/// is from what is dark, close by, in the busiest of its nine parts.
fn busy_of(pixels: &[u32], width: usize) -> f32 {
    let height = pixels.len().checked_div(width).unwrap_or(0);
    (0..9)
        .map(|part| {
            let (w, h) = (width as f32 / 3.0, height as f32 / 3.0);
            let (left, top) = ((part % 3) as f32 * w, (part / 3) as f32 * h);
            let mut behind = Behind::default();
            for cell in 0..32 {
                let (mut sum, mut squares) = (0.0f32, 0.0f32);
                for tap in 0..64 {
                    let u = ((cell % 8) as f32 + ((tap % 8) as f32 + 0.5) / 8.0) / 8.0;
                    let v = ((cell / 8) as f32 + ((tap / 8) as f32 + 0.5) / 8.0) / 4.0;
                    let (x, y) = (((left + u * w) as usize).min(width - 1), ((top + v * h) as usize).min(height - 1));
                    let at = pixels[y * width + x];
                    let bright = (((at >> 16) & 0xFF) as f32 * 0.2126 + ((at >> 8) & 0xFF) as f32 * 0.7152 + (at & 0xFF) as f32 * 0.0722) / 255.0;
                    sum += bright / 64.0;
                    squares += bright * bright / 64.0;
                }
                behind.detail += (squares - sum * sum).max(0.0).sqrt() / 32.0;
            }
            behind.busy()
        })
        .fold(0.0, f32::max)
}

/// The glass of `tiles` as Control Center has it, as far as `look` says.
fn material_of(look: &PlateLook, busy: f32, tiles: &[GlassTile]) -> MenuMaterial {
    let none = [0.0; 4];
    let whole = GlassShape { center: Vec2::new(0.0, 0.0), half_size: Vec2::new(1.0, 1.0), corner_radius: 0.0, exponent: 2.0 };
    let palette = MenuPalette::for_dock_theme(&look.theme);
    let dark = look.theme.mode.is_dark();
    let text = GlassText { light: dark, shade: f32::from(u8::from(dark)), busy, moving: false };
    let mut material = MenuMaterial::new(whole, none, [1.0, 1.0, 0.0, 0.0], none, none, [0.0; 2], look.scale, &look.theme, &palette)
        .with_tiles(tiles)
        .with_text(text, &look.theme);
    material.deepen(look.depth, look.blur);
    if look.dye[3] > 0.0 {
        for n in 0..tiles.len() {
            material = material.with_dye(n, look.dye).with_even_dye(n, look.even);
        }
    }
    material
}

impl Pictures {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let texture = |bind: u32, read: bool| -> Result<ID3D11Texture2D> {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: if read { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
                BindFlags: bind,
                CPUAccessFlags: if read { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
                ..Default::default()
            };
            let mut made = None;
            // SAFETY: A texture of this device, described in full.
            unsafe { device.CreateTexture2D(&desc, None, Some(&mut made))? };
            made.ok_or_else(|| E_FAIL.into())
        };
        let behind = texture(D3D11_BIND_SHADER_RESOURCE.0 as u32, false)?;
        let target = texture(D3D11_BIND_RENDER_TARGET.0 as u32, false)?;
        let (mut behind_view, mut target_view) = (None, None);
        // SAFETY: Whole views of the textures just made.
        unsafe {
            device.CreateShaderResourceView(&behind, None, Some(&mut behind_view))?;
            device.CreateRenderTargetView(&target, None, Some(&mut target_view))?;
        }
        Ok(Self {
            size,
            behind,
            behind_view: behind_view.ok_or(E_FAIL)?,
            target,
            target_view: target_view.ok_or(E_FAIL)?,
            back: texture(0, true)?,
            blurs: [GlassBlur::new(device, size)?, GlassBlur::new(device, size)?],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Draws a page of glass over the picture `MAKO_PLATE_PICTURE`, tells what it takes and leaves
    /// it in `MAKO_PLATE_DIR`:
    /// `cargo test --release -p platform-windows glass_plate_snapshot -- --ignored --nocapture`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn glass_plate_snapshot() {
        let (Some(dir), Some(from)) = (std::env::var_os("MAKO_PLATE_DIR"), std::env::var_os("MAKO_PLATE_PICTURE")) else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let (w, h) = (1920usize, 1032usize);
        let picture = crate::sonari::decode_picture(&std::fs::read(from).unwrap(), 1920).expect("a picture");
        let mut behind = vec![0u32; w * h];
        let k = (w as f32 / picture.width as f32).max(h as f32 / picture.height as f32);
        let (cw, ch) = (picture.width as f32 * k, picture.height as f32 * k);
        mako_ui::canvas::Canvas::new(&mut behind, w, h).blit_bitmap(&picture, mako_ui::geom::RectF::new((w as f32 - cw) * 0.5, (h as f32 - ch) * 0.5, cw, ch), 1.0);
        let began = Instant::now();
        let mut plate = GlassPlate::new().expect("a plate");
        println!("made in {:.1} ms", began.elapsed().as_secs_f64() * 1e3);
        let tile = |x: f32, y: f32, w: f32, h: f32| GlassTile { center: [x + w * 0.5, y + h * 0.5], half_size: [w * 0.5, h * 0.5], radius: 22.0, lift: 0.0 };
        let tiles: Vec<GlassTile> = (0..12).map(|n| tile(180.0 + (n % 4) as f32 * 400.0, 120.0 + (n / 4) as f32 * 290.0, 376.0, 266.0)).collect();
        let timed = |plate: &mut GlassPlate, name: &str, act: &mut dyn FnMut(&mut GlassPlate)| {
            let mut took: Vec<f64> = (0..40)
                .map(|_| {
                    let began = Instant::now();
                    act(plate);
                    began.elapsed().as_secs_f64() * 1e3
                })
                .collect();
            took.sort_by(f64::total_cmp);
            println!("{name}: middle {:.2} ms, worst {:.2} ms", took[20], took[39]);
        };
        for dark in [false, true] {
            let theme = if dark { DockTheme::dark() } else { DockTheme::light() };
            let look = |theme: &DockTheme, depth, dye| PlateLook { theme: theme.clone(), scale: 1.0, depth, blur: None, dye, even: 0.0 };
            let whole = ScreenRect::new(0, 0, w as i32, h as i32);
            let mut out = behind.clone();
            if dark {
                let deep = look(&theme, 1.0, [0.0; 4]);
                timed(&mut plate, "put behind", &mut |p| p.put_behind(&behind, w).unwrap());
                timed(&mut plate, "whole page", &mut |p| p.draw(&mut out, &[(deep.clone(), tiles.clone())], &[whole]).unwrap());
                let around: Vec<ScreenRect> = (0..3).map(|n| ScreenRect::new(140, 80 + n * 290, 1640, 346)).collect();
                timed(&mut plate, "all that has glass", &mut |p| p.draw(&mut out, &[(deep.clone(), tiles.clone())], &around).unwrap());
                timed(&mut plate, "one piece", &mut |p| p.draw(&mut out, &[(deep.clone(), tiles.clone())], &[ScreenRect::new(140, 80, 456, 346)]).unwrap());
                let three = [ScreenRect::new(140, 80, 456, 346), ScreenRect::new(940, 80, 456, 346), ScreenRect::new(540, 660, 456, 346)];
                timed(&mut plate, "three pieces", &mut |p| p.draw(&mut out, &[(deep.clone(), tiles.clone())], &three).unwrap());
            }
            // Each piece another look.
            let blue = [0.04, 0.35, 0.95];
            let dyed = |a: f32| [blue[0], blue[1], blue[2], a];
            let solid = if dark { [0.12, 0.12, 0.13, 1.0] } else { [0.97, 0.97, 0.98, 1.0] };
            let clear = theme.clone().with_tint_level(Some(0.0));
            let looks = [
                look(&theme, 1.0, [0.0; 4]),
                look(&theme, 0.3, [0.0; 4]),
                look(&theme, 2.0, [0.0; 4]),
                look(&theme, 3.0, [0.0; 4]),
                look(&clear, 1.0, [0.0; 4]),
                look(&theme.clone().with_tint_level(Some(1.0)), 1.0, [0.0; 4]),
                look(&theme, 1.0, dyed(0.25)),
                look(&theme, 1.0, dyed(0.5)),
                look(&theme, 1.0, dyed(0.8)),
                look(&theme, 1.0, dyed(1.0)),
                look(&theme, 1.0, solid),
                look(&clear, 2.0, dyed(0.2)),
            ];
            plate.put_behind(&behind, w).unwrap();
            let pieces: Vec<(PlateLook, Vec<GlassTile>)> = looks.into_iter().zip(&tiles).map(|(look, &tile)| (look, vec![tile])).collect();
            plate.draw(&mut out, &pieces, &[whole]).unwrap();
            let rgb: Vec<u8> = out.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            std::fs::write(dir.join(format!("looks-{}.png", if dark { "dark" } else { "light" })), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}

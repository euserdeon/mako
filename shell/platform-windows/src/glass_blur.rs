//! A wide, smooth blur of what is behind a surface, for glass more frosted than a few taps per
//! pixel can make it: the backdrop at a quarter of its size, blurred across and then down. Done
//! once per backdrop, so a still picture costs nothing.

use std::sync::OnceLock;

use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_VIEWPORT, ID3D11Device, ID3D11DeviceContext,
    ID3D11RenderTargetView, ID3D11ShaderResourceView,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16G16B16A16_FLOAT;
use windows::core::{Error, Result, s};

use crate::dock_glass::{Program, Texture, compile, compile_source};

/// How much smaller than the backdrop it is blurred.
const SHRUNK: u32 = 4;

const HLSL: &str = r"
cbuffer BlurPass : register(b0) {
    float4 texel;  // 1 / the source's size, the step from one tap to the next
    float4 limits; // the last place with anything to read, the deviation in texels, 1: shrinking
};
Texture2D source : register(t0);
SamplerState bilinear : register(s0);

float3 at(float2 uv) {
    return source.SampleLevel(bilinear, clamp(uv, 0.5 * texel.xy, limits.xy), 0.0).rgb;
}

float4 blur(float4 position : SV_Position) : SV_Target {
    if (limits.w > 0.5) {
        // Four texels across and down in each: every one of them counts, so nothing flickers.
        float2 uv = position.xy * 4.0 * texel.xy;
        float2 d = texel.xy;
        return float4((at(uv - d) + at(uv + d) + at(uv + float2(d.x, -d.y))
            + at(uv + float2(-d.x, d.y))) * 0.25, 1.0);
    }
    float2 uv = position.xy * texel.xy;
    float spread = limits.z;
    float3 sum = at(uv);
    float weights = 1.0;
    int taps = (int)ceil(spread * 1.3);
    [loop] for (int i = 0; i < 24; ++i) {
        if (i >= taps) {
            break;
        }
        // Two texels with each tap, read between them as their weights ask.
        float near = i * 2.0 + 1.0;
        float a = exp(-0.5 * near * near / (spread * spread));
        float b = exp(-0.5 * (near + 1.0) * (near + 1.0) / (spread * spread));
        float2 off = texel.zw * (near + b / (a + b));
        sum += (at(uv + off) + at(uv - off)) * (a + b);
        weights += 2.0 * (a + b);
    }
    return float4(sum / weights, 1.0);
}
";

#[repr(C, align(16))]
struct Pass {
    texel: [f32; 4],
    limits: [f32; 4],
}

static SHADERS: OnceLock<Result<(ID3DBlob, ID3DBlob)>> = OnceLock::new();

fn shaders() -> Result<&'static (ID3DBlob, ID3DBlob)> {
    SHADERS
        .get_or_init(|| {
            Ok((
                compile(s!("dock_vertex"), s!("vs_4_0"))?,
                compile_source(HLSL, s!("glass_blur"), s!("blur"), s!("ps_4_0"))?,
            ))
        })
        .as_ref()
        .map_err(|error| Error::new(error.code(), error.message()))
}

/// Compiles its shaders, which takes longer than a frame: called ahead, on a thread.
pub(crate) fn prewarm() {
    let _ = shaders();
}

struct Layer {
    texture: Texture,
    target: ID3D11RenderTargetView,
}

impl Layer {
    fn new(device: &ID3D11Device, size: (u32, u32)) -> Result<Self> {
        let texture = Texture::with_format(
            device,
            size,
            // Finer steps than the screen's, or soft gradients come out in bands.
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            D3D11_BIND_RENDER_TARGET.0,
        )?;
        let mut target = None;
        // SAFETY: The texture was made just above to be drawn on.
        unsafe { device.CreateRenderTargetView(&texture.texture, None, Some(&mut target))? };
        Ok(Self {
            texture,
            target: target.ok_or(E_FAIL)?,
        })
    }
}

/// The backdrop to blur: a texture `size` pixels large of which `used` hold anything. `turn` goes
/// up with each new one.
pub(crate) struct Backdrop<'a> {
    pub(crate) view: &'a ID3D11ShaderResourceView,
    pub(crate) size: (u32, u32),
    pub(crate) used: (u32, u32),
    pub(crate) turn: u32,
}

/// Blurs one surface's backdrop.
pub(crate) struct GlassBlur {
    program: Program,
    size: (u32, u32),
    layers: [Layer; 2],
    /// What it holds: which backdrop and how blurred.
    done: Option<(u32, f32)>,
}

fn shrunk((w, h): (u32, u32)) -> (u32, u32) {
    (w.div_ceil(SHRUNK), h.div_ceil(SHRUNK))
}

impl GlassBlur {
    /// For backdrops held in textures of `source` pixels.
    pub(crate) fn new(device: &ID3D11Device, source: (u32, u32)) -> Result<Self> {
        let (vertex, pixel) = shaders()?;
        let size = shrunk(source);
        Ok(Self {
            program: Program::from_shaders(device, vertex, pixel, size_of::<Pass>() as u32)?,
            size,
            layers: [Layer::new(device, size)?, Layer::new(device, size)?],
            done: None,
        })
    }

    pub(crate) fn fits(&self, source: (u32, u32)) -> bool {
        self.size == shrunk(source)
    }

    /// From a place in the backdrop's pixels to one in the blurred picture.
    pub(crate) fn scale(&self) -> [f32; 2] {
        [self.size.0, self.size.1].map(|side| 1.0 / (SHRUNK * side) as f32)
    }

    /// `backdrop` with a blur of `deviation` pixels.
    pub(crate) fn of(
        &mut self,
        context: &ID3D11DeviceContext,
        backdrop: &Backdrop<'_>,
        deviation: f32,
    ) -> ID3D11ShaderResourceView {
        if self.done != Some((backdrop.turn, deviation)) {
            self.done = Some((backdrop.turn, deviation));
            let texel = |(w, h): (u32, u32)| [1.0 / w as f32, 1.0 / h as f32];
            let last = |[x, y]: [f32; 2], (w, h): (u32, u32)| {
                [(w as f32 - 0.5) * x, (h as f32 - 0.5) * y]
            };
            let (full, small) = (texel(backdrop.size), texel(self.size));
            let area = shrunk(backdrop.used);
            let (from, to) = (last(full, backdrop.used), last(small, area));
            let spread = (deviation / SHRUNK as f32).clamp(0.3, 18.0);
            let shrink = Pass {
                texel: [full[0], full[1], 0.0, 0.0],
                limits: [from[0], from[1], 0.0, 1.0],
            };
            let soften = |step: [f32; 2]| Pass {
                texel: [small[0], small[1], step[0], step[1]],
                limits: [to[0], to[1], spread, 0.0],
            };
            let [a, b] = &self.layers;
            self.draw(context, backdrop.view, a, area, &shrink);
            self.draw(context, &a.texture.view, b, area, &soften([small[0], 0.0]));
            self.draw(context, &b.texture.view, a, area, &soften([0.0, small[1]]));
        }
        self.layers[0].texture.view.clone()
    }

    fn draw(
        &self,
        c: &ID3D11DeviceContext,
        from: &ID3D11ShaderResourceView,
        to: &Layer,
        size: (u32, u32),
        pass: &Pass,
    ) {
        // SAFETY: The surface's immediate context on its own thread, with resources of its device;
        // whoever draws next binds its own.
        unsafe {
            c.UpdateSubresource(
                &self.program.constants,
                0,
                None,
                std::ptr::from_ref(pass).cast(),
                0,
                0,
            );
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: size.0 as f32,
                Height: size.1 as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            c.OMSetRenderTargets(Some(&[Some(to.target.clone())]), None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.program.vertex, None);
            c.PSSetShader(&self.program.pixel, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[Some(from.clone())]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);
        }
    }
}

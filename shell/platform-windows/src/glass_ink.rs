//! The text on the Dock's clear glass: light over what is dark behind it and dark over what is
//! light, as the menu bar's is. The colours behind are averaged by the GPU into a few cells and
//! read some milliseconds later, so nothing ever waits for it.

use std::sync::OnceLock;
use std::time::{Duration, Instant};

use shell_core::DockTheme;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
    D3D11_VIEWPORT, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView,
    ID3D11ShaderResourceView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_SAMPLE_DESC};
use windows::core::{Error, Result, s};

use crate::dock_glass::{Program, compile, compile_source, dock_tint};

const COLS: usize = 8;
const ROWS: usize = 4;
/// Read again this often at most, however fast what is behind changes.
const EVERY: Duration = Duration::from_millis(200);

/// What is behind a surface: the colours, each the average of one cell of it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Behind {
    pub(crate) colors: [[f32; 3]; COLS * ROWS],
    /// How far it strays from them within the cells, in brightness: `0` over something even,
    /// some `0.3` over a page of text.
    pub(crate) detail: f32,
}

impl Behind {
    /// How much there is to see behind, `0..=1`, in steps no one sees, so a still picture settles.
    pub(crate) fn busy(&self) -> f32 {
        let t = ((self.detail - 0.025) / 0.155).clamp(0.0, 1.0);
        (t * t * (3.0 - 2.0 * t) * 24.0).round() / 24.0
    }
}

/// How bright a colour looks, `0..=1`.
fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// What the Dock's glass makes of `color` behind it (`menu_glass.hlsl`'s `glass_face`).
fn through_glass(color: [f32; 3], theme: &DockTheme) -> [f32; 3] {
    let dark = theme.mode.is_dark();
    let own = theme.mode.default_tint_level();
    let much = (theme.tint_level / own).clamp(0.0, 1.0);
    let over = ((theme.tint_level - own) / (1.0 - own)).clamp(0.0, 1.0);
    let tint = dock_tint(theme);
    let compressed = 1.0 - 0.25 * luma(color);
    std::array::from_fn(|i| {
        let c = color[i];
        let (face, fill) = if dark {
            let face = (c * compressed * 0.87 + 0.05 * tint[i] / 0.055) * 0.98;
            (face, over.max(tint[3]))
        } else {
            let veil = 1.0 + (tint[i] / 0.97 - 1.0) * 0.55;
            ((c * 0.75 + 0.15) * veil, over)
        };
        let clear = c + (face - c) * much;
        clear + (tint[i] - clear) * fill
    })
}

/// How glass that carries text takes on light for it (`menu_glass.hlsl`'s floors).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Reach {
    /// How light it is under dark text at the least, and how much of what is behind that takes
    /// with it.
    floor: [f32; 2],
    /// Thick glass: a tone a little under the theme's own leaves it nearly as it is, and only the
    /// start of the slider clears it.
    thick: bool,
    /// Dark glass under light text in the light theme too, as macOS's launcher is.
    night: bool,
}

/// A menu's or a panel's, Control Center's pieces', and the launcher's.
pub(crate) const MENU: Reach = Reach { floor: [0.77, 0.21], thick: true, night: false };
pub(crate) const TILES: Reach = Reach { floor: [0.58, 0.28], thick: false, night: false };
pub(crate) const SHEET: Reach = Reach { floor: [0.75, 0.23], thick: true, night: true };

impl Reach {
    /// How much of that light is left at the tone of `theme`, `0..=1`.
    pub(crate) fn kept(self, theme: &DockTheme) -> f32 {
        let kept = theme.tone_kept();
        if self.thick { 1.0 - (1.0 - kept) * (1.0 - kept) } else { kept }
    }
}

/// How bright glass over something as bright as `luma` is once brought within reach of its text
/// (`menu_glass.hlsl`'s `within_reach`).
fn within_reach(luma: f32, light_text: bool, floor: [f32; 2]) -> f32 {
    if light_text {
        let off = luma - 0.39;
        (0.5 * (luma + 0.39 - (off * off + 0.012).sqrt())).max(0.0)
    } else {
        let least = floor[0] + floor[1] * luma;
        let off = luma - least;
        0.5 * (luma + least + (off * off + 0.004).sqrt())
    }
}

fn middle_of(seen: &mut [f32]) -> f32 {
    seen.sort_by(f32::total_cmp);
    (seen[seen.len() / 2 - 1] + seen[seen.len() / 2]) * 0.5
}

/// How the text on the Dock's clear glass is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct GlassInk {
    pub(crate) light_text: bool,
    /// How bright it is behind (`0`: not read yet), for the glass's dynamic styles.
    pub(crate) ambient: f32,
}

impl GlassInk {
    /// Before anything behind is known: as the theme has it.
    pub(crate) fn of_theme(theme: &DockTheme) -> Self {
        Self::first(theme, MENU)
    }

    /// The same, on glass of that `reach`.
    pub(crate) fn first(theme: &DockTheme, reach: Reach) -> Self {
        Self {
            light_text: theme.mode.is_dark() || reach.night,
            ambient: 0.0,
        }
    }

    /// The text for what is `behind` the glass of `theme`, which brings that within reach of the
    /// theme's own text as far as its tone has it (`for_text`, as `reach` has it): at the default
    /// light glass is light over the darkest wallpaper, and dark glass dark. With less, the glass
    /// is clear, and its text is light over the dark and dark over the light.
    pub(crate) fn following(self, behind: &Behind, theme: &DockTheme, reach: Reach) -> Self {
        let kept = reach.kept(theme);
        let night = reach.night && !theme.mode.is_dark();
        let mut seen = behind.colors.map(|color| {
            if night {
                // `menu_glass.hlsl`'s `sheet_face`, half way down.
                let luma = luma(color);
                return luma + (0.076 + 0.625 * luma - luma) * kept;
            }
            let own = luma(through_glass(color, theme));
            own + (within_reach(own, theme.mode.is_dark(), reach.floor) - own) * kept
        });
        // It takes more to change it than to keep it, so it never flickers between the two. (Glass
        // as light, or as dark, as the theme has it is never past these.)
        let most = match (self.ambient > 0.0, self.light_text) {
            (false, _) => 0.47,
            (true, true) => 0.54,
            (true, false) => 0.45,
        };
        // The launcher's own glass keeps its light text over anything: only cleared does it follow.
        let most = if night { most + (1.0 - most) * kept } else { most };
        let light_text = middle_of(&mut seen) < most;
        let colors = &behind.colors;
        let squares = colors.iter().map(|&[r, g, b]| luma([r * r, g * g, b * b]));
        let ambient = (squares.sum::<f32>() / colors.len() as f32).sqrt();
        Self {
            light_text,
            // In steps no one sees, so a still picture settles.
            ambient: ((ambient * 64.0).round() / 64.0).max(1.0 / 64.0),
        }
    }
}

const HLSL: &str = r"
cbuffer Place : register(b0) {
    float4 area;      // what is read: centre and half size, in the surface's pixels
    float4 crop;      // the desktop's crop there: top-left and size
    float4 sampling;  // 1 / the texture's size, quarter turns of the display
    float4 cells;     // columns, rows
};
Texture2D desktop : register(t0);
SamplerState bilinear : register(s0);

float3 sample_desktop(float2 p) {
    float2 q = clamp(p - crop.xy, 0.5, crop.zw - 0.5);
    if (sampling.z == 1.0) {
        q = float2(q.y, crop.z - q.x);
    } else if (sampling.z == 2.0) {
        q = crop.zw - q;
    } else if (sampling.z == 3.0) {
        q = float2(crop.w - q.y, q.x);
    }
    return desktop.SampleLevel(bilinear, q * sampling.xy, 0.0).rgb;
}

float4 behind(float4 position : SV_Position) : SV_Target {
    float2 cell = floor(position.xy);
    float3 sum = 0.0;
    float squares = 0.0;
    [unroll] for (int y = 0; y < 6; ++y) {
        [unroll] for (int x = 0; x < 6; ++x) {
            // No two in a row or a column: evenly spaced ones may fall between every line of a text.
            float2 tap = float2(x, y) + (float2(y, x) + 0.5) / 6.0;
            float2 at = (cell + tap / 6.0) / cells.xy;
            float3 color = sample_desktop(area.xy + (at * 2.0 - 1.0) * area.zw);
            float bright = dot(color, float3(0.2126, 0.7152, 0.0722));
            sum += color;
            squares += bright * bright;
        }
    }
    float3 mean = sum / 36.0;
    float middle = dot(mean, float3(0.2126, 0.7152, 0.0722));
    return float4(mean, sqrt(max(squares / 36.0 - middle * middle, 0.0)));
}
";

#[repr(C, align(16))]
struct Place {
    area: [f32; 4],
    crop: [f32; 4],
    sampling: [f32; 4],
    cells: [f32; 4],
}

static SHADERS: OnceLock<Result<(ID3DBlob, ID3DBlob)>> = OnceLock::new();

fn shaders() -> Result<&'static (ID3DBlob, ID3DBlob)> {
    SHADERS
        .get_or_init(|| {
            Ok((
                compile(s!("dock_vertex"), s!("vs_4_0"))?,
                compile_source(HLSL, s!("glass_ink"), s!("behind"), s!("ps_4_0"))?,
            ))
        })
        .as_ref()
        .map_err(|error| Error::new(error.code(), error.message()))
}

/// Compiles the meter's shaders, which takes longer than a frame: called ahead, on a thread.
pub(crate) fn prewarm() {
    let _ = shaders();
}

/// Reads the colours behind a surface on the GPU that draws it.
pub(crate) struct InkMeter {
    context: ID3D11DeviceContext,
    program: Program,
    cells: ID3D11Texture2D,
    target: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
    /// Asked for and not read yet.
    waiting: bool,
    /// The backdrop last asked about, and when.
    seen: Option<(u32, Instant)>,
    last: Option<Behind>,
}

impl InkMeter {
    pub(crate) fn new(device: &ID3D11Device, context: &ID3D11DeviceContext) -> Result<Self> {
        let (vertex, pixel) = shaders()?;
        let program =
            Program::from_shaders(device, vertex, pixel, std::mem::size_of::<Place>() as u32)?;
        let desc = D3D11_TEXTURE2D_DESC {
            Width: COLS as u32,
            Height: ROWS as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let read = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..desc
        };
        let (mut cells, mut target, mut staging) = (None, None, None);
        // SAFETY: Valid descriptions and owned out-pointers on the surface's own device.
        let cells = unsafe {
            device.CreateTexture2D(&desc, None, Some(&mut cells))?;
            device.CreateTexture2D(&read, None, Some(&mut staging))?;
            let cells: ID3D11Texture2D = cells.ok_or(E_FAIL)?;
            device.CreateRenderTargetView(&cells, None, Some(&mut target))?;
            cells
        };
        Ok(Self {
            context: context.clone(),
            program,
            cells,
            target: target.ok_or(E_FAIL)?,
            staging: staging.ok_or(E_FAIL)?,
            waiting: false,
            seen: None,
            last: None,
        })
    }

    /// The last colours read, and whether more are to come: asked for and not here yet, or of a
    /// backdrop newer than them (`backdrop` goes up with each).
    pub(crate) fn read(
        &mut self,
        desktop: &ID3D11ShaderResourceView,
        area: [f32; 4],
        crop: [f32; 4],
        sampling: [f32; 4],
        backdrop: u32,
    ) -> (Option<Behind>, bool) {
        if self.waiting {
            self.fetch();
        }
        let newer = self.seen.is_none_or(|(seen, _)| seen != backdrop);
        let due = self.seen.is_none_or(|(_, at)| at.elapsed() >= EVERY);
        if newer && due && !self.waiting {
            self.ask(desktop, &Place {
                area,
                crop,
                sampling,
                cells: [COLS as f32, ROWS as f32, 0.0, 0.0],
            });
            self.seen = Some((backdrop, Instant::now()));
            return (self.last, true);
        }
        (self.last, self.waiting || newer)
    }

    fn ask(&mut self, desktop: &ID3D11ShaderResourceView, place: &Place) {
        // SAFETY: The surface's immediate context on its own thread, with resources of its device;
        // whoever draws next binds its own.
        unsafe {
            let c = &self.context;
            c.UpdateSubresource(
                &self.program.constants,
                0,
                None,
                std::ptr::from_ref(place).cast(),
                0,
                0,
            );
            c.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: COLS as f32,
                Height: ROWS as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            c.OMSetRenderTargets(Some(&[Some(self.target.clone())]), None);
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&self.program.vertex, None);
            c.PSSetShader(&self.program.pixel, None);
            c.PSSetConstantBuffers(0, Some(&[Some(self.program.constants.clone())]));
            c.PSSetSamplers(0, Some(&[Some(self.program.sampler.clone())]));
            c.PSSetShaderResources(0, Some(&[Some(desktop.clone())]));
            c.Draw(3, 0);
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);
            c.CopyResource(&self.staging, &self.cells);
            c.Flush();
        }
        self.waiting = true;
    }

    /// Takes what was asked for if the GPU is done with it.
    fn fetch(&mut self) {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: Never waits; a mapping taken is given back below.
        let ready = unsafe {
            self.context.Map(
                &self.staging,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            )
        };
        if ready.is_err() {
            return;
        }
        let mut read = Behind::default();
        for (i, color) in read.colors.iter_mut().enumerate() {
            // SAFETY: `ROWS` rows of `COLS` `[f32; 4]` texels, each row `RowPitch` bytes long.
            let [r, g, b, strays] = unsafe {
                mapped
                    .pData
                    .cast::<u8>()
                    .add(i / COLS * mapped.RowPitch as usize)
                    .cast::<[f32; 4]>()
                    .add(i % COLS)
                    .read()
            };
            *color = [r, g, b];
            read.detail += strays / (COLS * ROWS) as f32;
        }
        // SAFETY: Mapped above.
        unsafe { self.context.Unmap(&self.staging, 0) };
        self.waiting = false;
        self.last = Some(read);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(shade: f32) -> Behind {
        Behind {
            colors: [[shade; 3]; COLS * ROWS],
            detail: 0.0,
        }
    }

    fn toned(theme: &DockTheme, kept: f32) -> DockTheme {
        let level = theme.mode.default_tint_level() * kept;
        theme.clone().with_tint_level(Some(level))
    }

    fn ink(theme: &DockTheme, behind: &Behind) -> GlassInk {
        GlassInk::of_theme(theme).following(behind, theme, MENU)
    }

    /// The tone the theme comes with, or more, keeps light glass light and dark glass dark.
    #[test]
    fn text_is_the_themes_at_its_own_tone() {
        for theme in [DockTheme::light(), DockTheme::dark()] {
            for reach in [MENU, TILES, SHEET] {
                for shade in [0.0, 0.2, 0.5, 0.8, 1.0] {
                    for kept in [1.0, 3.0] {
                        let theme = toned(&theme, kept);
                        let ink = GlassInk::first(&theme, reach);
                        let ink = ink.following(&all(shade), &theme, reach);
                        let light = theme.mode.is_dark() || reach.night;
                        assert_eq!(ink.light_text, light, "{shade} {kept}");
                    }
                }
            }
        }
    }

    #[test]
    fn text_on_clear_glass_is_light_over_the_dark_and_dark_over_the_light() {
        for theme in [DockTheme::light(), DockTheme::dark()] {
            let theme = toned(&theme, 0.1);
            assert!(ink(&theme, &all(0.06)).light_text);
            assert!(!ink(&theme, &all(1.0)).light_text);
        }
    }

    /// The launcher is dark glass in both themes, and only cleared does its text follow.
    #[test]
    fn the_launchers_text_is_light_until_its_glass_is_cleared() {
        for kept in [1.0, 0.83, 0.5] {
            let theme = toned(&DockTheme::light(), kept);
            let first = GlassInk::first(&theme, SHEET);
            assert!(first.light_text && first.following(&all(1.0), &theme, SHEET).light_text, "{kept}");
        }
        let clear = toned(&DockTheme::light(), 0.0);
        assert!(!GlassInk::first(&clear, SHEET).following(&all(1.0), &clear, SHEET).light_text);
    }

    #[test]
    fn text_keeps_its_colour_until_what_is_behind_is_clearly_other() {
        let theme = toned(&DockTheme::light(), 0.0);
        let dark_text = ink(&theme, &all(1.0));
        let light_text = dark_text.following(&all(0.0), &theme, MENU);
        assert!(!dark_text.light_text && light_text.light_text);
        assert!(!dark_text.following(&all(0.5), &theme, MENU).light_text);
        assert!(light_text.following(&all(0.5), &theme, MENU).light_text);
    }

    #[test]
    fn a_bright_spot_does_not_decide_for_the_whole_surface() {
        let theme = toned(&DockTheme::light(), 0.0);
        let mut behind = all(0.05);
        behind.colors[..10].fill([1.0; 3]);
        let ink = ink(&theme, &behind);
        assert!(ink.light_text);
        assert!(ink.ambient > 0.3, "{ink:?}");
    }
}

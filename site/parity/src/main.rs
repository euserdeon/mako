//! Renders `cases.json` with Mako's HLSL shaders and its real theme values, offscreen, and
//! writes each result as raw premultiplied RGBA to `out/<case>.bin`.

use std::{fs, path::Path};

use serde::Deserialize;
use shell_core::{
    DockTheme, DockThemeMode,
    appearance::{GlassPreset, GlassProfile},
    theme::DockTheme as Theme,
};
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct3D::{Fxc::*, *},
            Direct3D11::*,
            Dxgi::Common::*,
        },
    },
    core::{PCSTR, Result, s},
};

#[derive(Deserialize)]
struct Cases {
    width: u32,
    height: u32,
    shapes: Shapes,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Shapes {
    dock: Shape,
    card: Shape,
    tiles: Vec<Shape>,
}

#[derive(Deserialize, Clone, Copy)]
struct Shape {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    lift: f32,
}

impl Shape {
    fn center_half(self) -> [f32; 4] {
        [self.x + self.w / 2.0, self.y + self.h / 2.0, self.w / 2.0, self.h / 2.0]
    }
}

#[derive(Deserialize)]
struct Case {
    name: String,
    kind: String,
    mode: String,
    preset: String,
    hover: [f32; 4],
}

/// The same integer pattern as `backdrop` in `parity/main.ts`.
fn backdrop(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let line = if (x * 3 + y * 5) % 47 < 5 || y % 29 < 2 { 255 } else { 0 };
            let block = ((x / 40 + y / 40) % 2) * 90;
            out.extend([
                (x * 255 / width).max(line) as u8,
                ((y * 200 / height + block) % 256).max(line) as u8,
                (255 - (x + y) * 255 / (width + height)) as u8,
                255,
            ]);
        }
    }
    out
}

fn theme(case: &Case) -> Theme {
    let mode = if case.mode == "dark" { DockThemeMode::Dark } else { DockThemeMode::Light };
    let preset = match case.preset.as_str() {
        "tahoe" => GlassPreset::Tahoe,
        "crystal" => GlassPreset::Crystal,
        "frosted" => GlassPreset::Frosted,
        _ => GlassPreset::WetIce,
    };
    let appearance = shell_core::Appearance {
        glass: GlassProfile {
            style: if mode.is_dark() {
                shell_core::appearance::GlassMode::DarkGlass
            } else {
                shell_core::appearance::GlassMode::LightGlass
            },
            ..preset.apply(GlassProfile::default())
        },
        ..Default::default()
    };
    DockTheme::from_appearance(appearance, mode.is_dark())
}

/// `GpuDockGlass::present_scene`'s constants for a bottom Dock.
fn dock_constants(case: &Case, s: Shape, size: [f32; 2]) -> Vec<f32> {
    let theme = theme(case);
    let glass = theme.glass;
    let dark = theme.mode.is_dark();
    let scale = (s.w.min(s.h) / 60.0).clamp(0.75, 2.5);
    let level = theme.tint_level;
    let tint = if dark {
        [0.055, 0.055, 0.055, 0.0]
    } else {
        [0.97, 0.97, 0.97, 0.045 * (level / theme.mode.default_tint_level()).min(1.0)]
    };
    let [r, g, b] = glass.colorize([tint[0], tint[1], tint[2]], 0.42);
    [
        s.center_half(),
        [s.radius, 1.0, scale, 30.0 * scale * glass.refraction_strength],
        [glass.ior, glass.chromatic_dispersion, theme.gpu_blur_dips() * scale, level],
        [-0.60, -0.80, theme.pill_specular_intensity * 2.75, theme.pill_shadow_opacity],
        [r, g, b, tint[3]],
        [0.0, 0.0, size[0], size[1]],
        [1.0 / size[0], 1.0 / size[1], 0.0, 1.0],
        case.hover,
        [0.0; 4],
        [u8::from(dark).into(), 0.0, 1.0, theme.flat_glass_opacity()],
        [glass.bevel_width, glass.saturation_boost, 0.0, 0.0],
    ]
    .concat()
}

/// `MenuMaterial::new`'s constants for glass at rest, with `MenuPalette::for_dock_theme`'s tint.
fn menu_constants(case: &Case, shapes: &Shapes, size: [f32; 2]) -> Vec<f32> {
    let theme = theme(case);
    let glass = theme.glass;
    let dark = theme.mode.is_dark();
    let base = if dark { [0.045, 0.048, 0.052, 0.07] } else { [0.96, 0.985, 1.0, 0.08] };
    let level = theme.tint_level - theme.mode.default_tint_level();
    let [r, g, b] = glass.colorize([base[0], base[1], base[2]], 0.33);
    let tiled = case.kind == "tiles";
    let standard = f32::from(u8::from(case.kind == "standard"));
    let body = if tiled { shapes.tiles[0] } else { shapes.card };
    let mut out = [
        body.center_half(),
        [0.0; 4],
        [
            1.0,
            body.radius,
            theme.gpu_blur_dips() / if dark { 0.78 } else { 1.20 },
            u8::from(dark).into(),
        ],
        [0.0; 4],
        [-0.707_106_77, -0.707_106_77, 0.0, 0.0],
        [r, g, b, (base[3] + level * 0.55).clamp(0.0, 1.0)],
        [0.0; 4],
        [0.0, 0.0, size[0], size[1]],
        [1.0 / size[0], 1.0 / size[1], 0.0, 1.0],
        [1.0, 1.0, 0.0, standard],
        [0.0; 4],
        [
            glass.ior + 0.02,
            glass.refraction_strength,
            glass.bevel_width * (28.0 / 24.0),
            glass.chromatic_dispersion * (0.28 / 0.18),
        ],
        [glass.saturation_boost, glass.rim_light_intensity, glass.shadow_strength, 0.0],
        [if tiled { shapes.tiles.len() as f32 } else { 0.0 }, 0.0, 0.0, 0.0],
    ]
    .concat();
    let mut tiles = [[0.0; 4]; 24];
    if tiled {
        for (i, tile) in shapes.tiles.iter().enumerate() {
            tiles[i] = tile.center_half();
            tiles[12 + i] = [tile.radius, tile.lift, 0.0, 0.0];
        }
    }
    out.extend(tiles.concat());
    out
}

fn compile(source: &str, entry: PCSTR, profile: PCSTR) -> Result<ID3DBlob> {
    let mut blob = None;
    unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            None,
            None,
            None,
            entry,
            profile,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut blob,
            None,
        )?;
    }
    Ok(blob.unwrap())
}

fn bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let cases: Cases =
        serde_json::from_str(&fs::read_to_string(root.join("cases.json")).unwrap()).unwrap();
    let out = root.join("out");
    fs::create_dir_all(&out).unwrap();
    let (width, height) = (cases.width, cases.height);
    let size = [width as f32, height as f32];
    let dock_hlsl = include_str!("../../../shell/platform-windows/src/dock_glass.hlsl");
    let menu_hlsl = include_str!("../../../shell/platform-windows/src/menu_glass.hlsl");

    unsafe {
        let (mut device, mut context) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_FLAG(0),
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let (device, context) = (device.unwrap(), context.unwrap());
        let mut desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            ..Default::default()
        };
        let texture = |desc: &D3D11_TEXTURE2D_DESC, data: Option<&[u8]>| -> Result<ID3D11Texture2D> {
            let data = data.map(|data| D3D11_SUBRESOURCE_DATA {
                pSysMem: data.as_ptr().cast(),
                SysMemPitch: width * 4,
                SysMemSlicePitch: 0,
            });
            let mut texture = None;
            device.CreateTexture2D(desc, data.as_ref().map(|d| &raw const *d), Some(&mut texture))?;
            Ok(texture.unwrap())
        };
        let resource = |data: &[u8]| -> Result<Option<ID3D11ShaderResourceView>> {
            let mut view = None;
            device.CreateShaderResourceView(&texture(&desc, Some(data))?, None, Some(&mut view))?;
            Ok(view)
        };
        let desktop = resource(&backdrop(width, height))?;
        let overlay = resource(&vec![0; (width * height * 4) as usize])?;
        desc.BindFlags = D3D11_BIND_RENDER_TARGET.0 as u32;
        let target = texture(&desc, None)?;
        let mut target_view = None;
        device.CreateRenderTargetView(&target, None, Some(&mut target_view))?;
        desc.BindFlags = 0;
        desc.Usage = D3D11_USAGE_STAGING;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        let staging = texture(&desc, None)?;

        let vertex = compile(dock_hlsl, s!("dock_vertex"), s!("vs_4_0"))?;
        let (mut vs, mut dock_ps, mut menu_ps, mut sampler) = (None, None, None, None);
        device.CreateVertexShader(bytes(&vertex), None, Some(&mut vs))?;
        let code = compile(dock_hlsl, s!("dock_pixel"), s!("ps_4_0"))?;
        device.CreatePixelShader(bytes(&code), None, Some(&mut dock_ps))?;
        let code = compile(menu_hlsl, s!("menu_pixel"), s!("ps_4_0"))?;
        device.CreatePixelShader(bytes(&code), None, Some(&mut menu_ps))?;
        device.CreateSamplerState(
            &D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            },
            Some(&mut sampler),
        )?;
        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        context.VSSetShader(&vs.unwrap(), None);
        context.RSSetViewports(Some(&[D3D11_VIEWPORT {
            Width: size[0],
            Height: size[1],
            MaxDepth: 1.0,
            ..Default::default()
        }]));
        context.OMSetRenderTargets(Some(&[target_view.clone()]), None);
        context.PSSetShaderResources(0, Some(&[desktop, overlay]));
        context.PSSetSamplers(0, Some(&[sampler]));

        for case in &cases.cases {
            let dock = case.kind == "dock";
            let constants = if dock {
                dock_constants(case, cases.shapes.dock, size)
            } else {
                menu_constants(case, &cases.shapes, size)
            };
            let mut buffer = None;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: (constants.len() * 4) as u32,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: constants.as_ptr().cast(),
                    ..Default::default()
                }),
                Some(&mut buffer),
            )?;
            context.PSSetConstantBuffers(0, Some(&[buffer]));
            context.PSSetShader(if dock { dock_ps.as_ref() } else { menu_ps.as_ref() }, None);
            context.ClearRenderTargetView(target_view.as_ref().unwrap(), &[0.0; 4]);
            context.Draw(3, 0);
            context.CopyResource(&staging, &target);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            let mut pixels = Vec::with_capacity((width * height * 4) as usize);
            for y in 0..height as usize {
                let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(row, width as usize * 4));
            }
            context.Unmap(&staging, 0);
            fs::write(out.join(format!("{}.bin", case.name)), pixels).unwrap();
        }
    }
    println!("{} cases written to {}", cases.cases.len(), out.display());
    Ok(())
}

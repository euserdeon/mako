//! Draws a menu offscreen over given pictures with more than one version of `menu_glass.hlsl`, and
//! times each on the GPU, to compare their looks and their cost:
//!
//! `MAKO_GLASS_BENCH_DIR=<dir> cargo test --release -p platform-windows menu_glass_versions -- --ignored`
//!
//! `<dir>` holds `*.hlsl` (the versions, by name) and `*.scene`: the scale (`f32`), the width and the
//! height (`u32`), 1 for dark (`u32`), the body's centre and half size (four `f32`), then the desktop
//! and the foreground, premultiplied BGRA.

use std::time::Instant;

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_QUERY_DATA_TIMESTAMP_DISJOINT, D3D11_QUERY_TIMESTAMP,
    D3D11_QUERY_TIMESTAMP_DISJOINT, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, ID3D11Query,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::tests::HeadlessMenuGpu;
use super::*;

struct Scene {
    name: String,
    size: (u32, u32),
    material: MenuMaterial,
    desktop: Vec<u32>,
    foreground: Vec<u32>,
}

impl Scene {
    fn read(path: &std::path::Path) -> Self {
        let bytes = std::fs::read(path).unwrap();
        let words: Vec<u32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|four| u32::from_le_bytes(*four))
            .collect();
        let part = |i: usize| f32::from_bits(words[i]);
        let (scale, size) = (part(0), (words[1], words[2]));
        let theme = if words[3] == 1 {
            DockTheme::dark()
        } else {
            DockTheme::light()
        };
        let center = tidal_glass::math::Vec2::new(part(4), part(5));
        let half = tidal_glass::math::Vec2::new(part(6), part(7));
        let pixels = (size.0 * size.1) as usize;
        let desktop = words[8..][..pixels].to_vec();
        let foreground = words[8 + pixels..][..pixels].to_vec();
        let (radius, ..) = crate::glass_menu::concentric_menu_radii(scale);
        let text = GlassText {
            busy: 0.6,
            ..GlassText::of_theme(&theme)
        };
        let mut material = MenuMaterial::new(
            GlassShape::rounded(center, half, radius, 4.0),
            [0.0; 4],
            [1.0, 1.0, 0.0, 1.0],
            [0.0; 4],
            [0.0; 4],
            [8.0, 0.0],
            scale,
            &theme,
            &MenuPalette::for_dock_theme(&theme),
        )
        .with_text(text, &theme);
        material.crop = [0.0, 0.0, size.0 as f32, size.1 as f32];
        material.sampling = [1.0 / size.0 as f32, 1.0 / size.1 as f32, 0.0, 1.0];
        Self {
            name: path.file_stem().unwrap().to_string_lossy().into_owned(),
            size,
            material,
            desktop,
            foreground,
        }
    }

    /// `(pixel - under)`, laid over the desktop.
    fn shown(&self, drawn: &[u32]) -> Vec<u8> {
        drawn
            .iter()
            .zip(&self.desktop)
            .flat_map(|(&px, &bg)| {
                let a = (px >> 24) as f32 / 255.0;
                [16u32, 8, 0].map(|shift| {
                    let over = ((px >> shift) & 0xFF) as f32;
                    let under = ((bg >> shift) & 0xFF) as f32;
                    (over + under * (1.0 - a)).round().clamp(0.0, 255.0) as u8
                })
            })
            .collect()
    }
}

struct Clock<'a> {
    context: &'a ID3D11DeviceContext,
    whole: ID3D11Query,
    ends: [ID3D11Query; 2],
}

impl<'a> Clock<'a> {
    fn new(device: &ID3D11Device, context: &'a ID3D11DeviceContext) -> Self {
        let query = |kind| {
            let mut query = None;
            let desc = D3D11_QUERY_DESC {
                Query: kind,
                MiscFlags: 0,
            };
            // SAFETY: A query of a live device.
            unsafe { device.CreateQuery(&desc, Some(&mut query)).unwrap() };
            query.unwrap()
        };
        Self {
            context,
            whole: query(D3D11_QUERY_TIMESTAMP_DISJOINT),
            ends: [query(D3D11_QUERY_TIMESTAMP), query(D3D11_QUERY_TIMESTAMP)],
        }
    }

    /// What `query` has, once it is there: until then nothing is written.
    fn read<T: Copy>(&self, query: &ID3D11Query, mut value: T, there: impl Fn(&T) -> bool) -> T {
        while !there(&value) {
            // SAFETY: `T` is what this query gives, and there is room for it.
            let asked = unsafe {
                self.context
                    .GetData(query, Some((&raw mut value).cast()), size_of::<T>() as u32, 0)
            };
            asked.unwrap();
            std::thread::yield_now();
        }
        value
    }

    /// The microseconds the GPU took for `work`, and those the CPU took to ask for it; none when
    /// the clock changed meanwhile.
    fn time(&self, work: impl FnOnce()) -> Option<(f64, f64)> {
        // SAFETY: Queries of this context, used in their order.
        let cpu = unsafe {
            self.context.Begin(&self.whole);
            self.context.End(&self.ends[0]);
            let start = Instant::now();
            work();
            let cpu = start.elapsed().as_secs_f64() * 1e6;
            self.context.End(&self.ends[1]);
            self.context.End(&self.whole);
            self.context.Flush();
            cpu
        };
        let nothing = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
        let whole = self.read(&self.whole, nothing, |whole| whole.Frequency != 0);
        let [from, to] = [0, 1].map(|end| self.read(&self.ends[end], 0u64, |&at| at != 0));
        (!whole.Disjoint.as_bool() && to > from)
            .then(|| ((to - from) as f64 * 1e6 / whole.Frequency as f64, cpu))
    }
}

fn median(mut of: Vec<f64>) -> f64 {
    of.sort_by(f64::total_cmp);
    of.get(of.len() / 2).copied().unwrap_or(f64::NAN)
}

#[test]
#[ignore = "times shaders on the GPU and writes pictures"]
fn menu_glass_versions() {
    let Some(dir) = std::env::var_os("MAKO_GLASS_BENCH_DIR").map(std::path::PathBuf::from) else {
        return;
    };
    let files = |kind: &str| {
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.extension().is_some_and(|e| e == kind))
            .collect();
        files.sort();
        files
    };
    let gpu = HeadlessMenuGpu::new().unwrap();
    let device = gpu.device();
    // SAFETY: The immediate context of a live device, on this thread alone.
    let context = unsafe { device.GetImmediateContext().unwrap() };
    let vertex = compile(s!("dock_vertex"), s!("vs_4_0")).unwrap();
    let versions: Vec<(String, Program)> = files("hlsl")
        .iter()
        .map(|path| {
            let source = std::fs::read_to_string(path).unwrap();
            let start = Instant::now();
            // Compiling takes most of a minute: once for each version is enough.
            let kept = path.with_extension("cso");
            let newer = |a: &std::path::Path| a.metadata().and_then(|of| of.modified()).ok();
            let pixel = if newer(&kept) > newer(path) {
                let code = std::fs::read(&kept).unwrap();
                // SAFETY: The blob is as long as the code copied into it.
                unsafe {
                    let blob = windows::Win32::Graphics::Direct3D::Fxc::D3DCreateBlob(code.len()).unwrap();
                    std::ptr::copy_nonoverlapping(code.as_ptr(), blob.GetBufferPointer().cast(), code.len());
                    blob
                }
            } else {
                compile_source(&source, s!("version.hlsl"), s!("menu_pixel"), s!("ps_4_0")).unwrap()
            };
            std::fs::write(&kept, crate::dock_glass::blob_bytes(&pixel)).unwrap();
            let name = path.file_stem().unwrap().to_string_lossy().into_owned();
            println!(
                "compiled {name}: {} ms, {} bytes",
                start.elapsed().as_millis(),
                crate::dock_glass::blob_bytes(&pixel).len()
            );
            let bytes = size_of::<MenuMaterial>() as u32;
            (name, Program::from_shaders(device, &vertex, &pixel, bytes).unwrap())
        })
        .collect();
    let clock = Clock::new(device, &context);
    for path in files("scene") {
        let scene = Scene::read(&path);
        let (w, h) = scene.size;
        let wanted = scene.material.wants_blur();
        for (name, program) in &versions {
            let drawn = gpu
                .render_with(program, scene.size, &scene.desktop, &scene.foreground, wanted, |scale| {
                    let mut material = scene.material;
                    if let Some([x, y]) = scale {
                        [material.frost[2], material.frost[3]] = [x, y];
                    }
                    material
                })
                .unwrap();
            let picture = crate::test_png::encode_png(w, h, &scene.shown(&drawn));
            std::fs::write(dir.join(format!("{}-{name}.png", scene.name)), picture).unwrap();
        }

        let texture = |pixels: Option<&[u32]>, bind: i32| {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BindFlags: bind as u32,
                ..Default::default()
            };
            let data = pixels.map(|pixels| D3D11_SUBRESOURCE_DATA {
                pSysMem: pixels.as_ptr().cast(),
                SysMemPitch: w * 4,
                SysMemSlicePitch: 0,
            });
            let mut texture = None;
            // SAFETY: `pixels` holds all of the picture for this call.
            unsafe {
                device
                    .CreateTexture2D(&desc, data.as_ref().map(|data| &raw const *data), Some(&mut texture))
                    .unwrap();
            }
            texture.unwrap()
        };
        let view = |pixels: &[u32]| {
            let texture = texture(Some(pixels), D3D11_BIND_SHADER_RESOURCE.0);
            let mut view = None;
            // SAFETY: A texture made to be read.
            unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view)).unwrap() };
            view.unwrap()
        };
        let (desktop, foreground) = (view(&scene.desktop), view(&scene.foreground));
        let target = texture(None, D3D11_BIND_RENDER_TARGET.0);
        let mut rtv = None;
        // SAFETY: A texture made to be drawn on.
        unsafe { device.CreateRenderTargetView(&target, None, Some(&mut rtv)).unwrap() };
        let mut blur = GlassBlur::new(device, scene.size).unwrap();
        let mut turn = 0;
        let mut blurred = |context: &ID3D11DeviceContext| {
            turn += 1;
            let backdrop = Backdrop { view: &desktop, size: scene.size, used: scene.size, turn };
            blur.of(context, &backdrop, wanted.unwrap())
        };
        let wide = blurred(&context);
        let mut material = scene.material;
        [material.frost[2], material.frost[3]] = [w, h].map(|side| 1.0 / (4 * side.div_ceil(4)) as f32);

        const DRAWS: usize = 60;
        let mut times = vec![(Vec::new(), Vec::new()); versions.len()];
        let mut blur_times = Vec::new();
        for _round in 0..60 {
            blur_times.extend(
                clock
                    .time(|| {
                        for _ in 0..DRAWS {
                            blurred(&context);
                        }
                    })
                    .map(|(gpu, _)| gpu / DRAWS as f64),
            );
            for ((_, program), (on_gpu, on_cpu)) in versions.iter().zip(&mut times) {
                let took = clock.time(|| {
                    // SAFETY: Resources of this device on its immediate context.
                    unsafe {
                        context.UpdateSubresource(
                            &program.constants, 0, None, (&raw const material).cast(), 0, 0,
                        );
                        context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                            Width: w as f32,
                            Height: h as f32,
                            MaxDepth: 1.0,
                            ..Default::default()
                        }]));
                        context.OMSetRenderTargets(Some(&[rtv.clone()]), None);
                        context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                        context.VSSetShader(&program.vertex, None);
                        context.PSSetShader(&program.pixel, None);
                        context.PSSetConstantBuffers(0, Some(&[Some(program.constants.clone())]));
                        context.PSSetSamplers(0, Some(&[Some(program.sampler.clone())]));
                        context.PSSetShaderResources(
                            0,
                            Some(&[Some(desktop.clone()), Some(foreground.clone()), Some(wide.clone()), None]),
                        );
                        for _ in 0..DRAWS {
                            context.Draw(3, 0);
                        }
                        context.PSSetShaderResources(0, Some(&[None, None, None, None]));
                        context.OMSetRenderTargets(None, None);
                    }
                });
                if let Some((gpu, cpu)) = took {
                    on_gpu.push(gpu / DRAWS as f64);
                    on_cpu.push(cpu / DRAWS as f64);
                }
            }
        }
        println!("{} {w}x{h}: blur once per backdrop {:.2} us", scene.name, median(blur_times));
        for ((name, _), (on_gpu, on_cpu)) in versions.iter().zip(times) {
            let least = on_gpu.iter().copied().fold(f64::INFINITY, f64::min);
            println!(
                "  {name}: GPU {:.2} us a frame (least {least:.2}), CPU {:.2} us",
                median(on_gpu),
                median(on_cpu)
            );
        }
    }
}

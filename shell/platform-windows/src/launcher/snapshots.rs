//! The launcher over a desktop and its Dock, drawn offscreen to look at.

use crate::dock_glass::dock_in_picture;
use crate::launcher::docks::Pouring;
use shell_core::DockTheme;
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::GlassShape;

use super::docks::DockGlass;
use super::pour::Pour;
use crate::glass_ink::{Behind, GlassInk};
use crate::glass_menu::gpu::{GlassFace, MenuMaterial};
use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
use crate::menu_styler::MenuPalette;

pub(crate) const SIZE: (u32, u32) = (1000, 760);

pub(crate) fn over(under: &[u32], top: &[u32]) -> Vec<u32> {
    under
        .iter()
        .zip(top)
        .map(|(&bg, &px)| {
            let a = (px >> 24) as f32 / 255.0;
            [16u32, 8, 0].iter().fold(0xFF00_0000, |out, shift| {
                let fg = ((px >> shift) & 0xFF) as f32;
                let under = ((bg >> shift) & 0xFF) as f32;
                let c = (fg + under * (1.0 - a)).round().clamp(0.0, 255.0) as u32;
                out | (c << shift)
            })
        })
        .collect()
}

/// A beach at night as a photo has it: dark, with warm light below and small lamps. The picture in
/// `MAKO_LAUNCHER_PHOTO` (raw: its width and height, then BGRX) in its place, if there is one.
fn night((w, h): (u32, u32)) -> Vec<u32> {
    let raw = std::env::var_os("MAKO_LAUNCHER_PHOTO").and_then(|path| std::fs::read(path).ok());
    if let Some(raw) = raw {
        let words: Vec<u32> = raw.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        let (pw, ph, photo) = (words[0], words[1], &words[2..]);
        let x0 = pw.saturating_sub(w) / 2;
        let y0 = ph.saturating_sub(h);
        return (0..h)
            .flat_map(|y| (0..w).map(move |x| (x0 + x).min(pw - 1) + (y0 + y).min(ph - 1) * pw))
            .map(|at| photo[at as usize] | 0xFF00_0000)
            .collect();
    }
    let lamp = |x: f32, y: f32| {
        let (cx, cy) = ((x / 60.0).round() * 60.0, h as f32 * 0.46 + (x / 60.0).round().sin() * 14.0);
        (-((x - cx).powi(2) + (y - cy).powi(2)) / 18.0).exp()
    };
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x as f32, y as f32)))
        .map(|(x, y)| {
            let (u, v) = (x / w as f32, y / h as f32);
            let cloud = ((u * 9.0 + v * 4.0).sin() * (v * 17.0 + u * 3.0).cos() * 0.5 + 0.5) * 0.16;
            let grain = ((x * 0.9).sin() * (y * 1.3 + x * 0.2).cos()) * 0.03;
            let (r, g, b) = if v < 0.48 {
                (0.10 + cloud, 0.16 + cloud, 0.27 + cloud)
            } else if v < 0.62 {
                (0.05 + grain, 0.14 + grain, 0.22 + grain)
            } else {
                (0.55 * v + grain, 0.38 * v + grain, 0.20 * v + grain)
            };
            let light = lamp(x, y);
            let c = |v: f32| ((v + light).clamp(0.0, 1.0) * 255.0) as u32;
            0xFF00_0000 | (c(r) << 16) | (c(g) << 8) | c(b)
        })
        .collect()
}

/// A wallpaper of soft hills, a dark editor, a white document or a beach at night.
pub(crate) fn desktop(kind: usize, (w, h): (u32, u32)) -> Vec<u32> {
    if kind == 3 {
        return night((w, h));
    }
    (0..h)
        .flat_map(|y| (0..w).map(move |x| (x as f32 / w as f32, y as f32 / h as f32, x, y)))
        .map(|(u, v, x, y)| {
            let line = y % 18 >= 6 && y % 18 < 12 && (x * 7 + (y / 18) * 31) % 97 < 70;
            let (r, g, b) = match kind {
                0 => {
                    let hill = (u * 7.0).sin() * 0.06 + (u * 3.1 + 1.0).cos() * 0.09 + 0.62;
                    let shade = (u * 22.0 + v * 9.0).sin() * 0.04;
                    if v > hill + 0.14 {
                        (0.16 + shade, 0.34 + 0.2 * u + shade, 0.30)
                    } else if v > hill {
                        (0.36 + 0.2 * u, 0.55 + shade, 0.34)
                    } else {
                        (0.45 + 0.5 * v, 0.66 + 0.2 * v, 0.95 - 0.1 * u)
                    }
                }
                1 if line => (0.62, 0.70, 0.85),
                1 => (0.11, 0.12, 0.14),
                _ if line => (0.14, 0.14, 0.14),
                _ => (1.0, 1.0, 1.0),
            };
            let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u32;
            0xFF00_0000 | (c(r) << 16) | (c(g) << 8) | c(b)
        })
        .collect()
}

fn material(shape: GlassShape, theme: &DockTheme, scale: f32) -> MenuMaterial {
    MenuMaterial::new(
        shape,
        [0.0; 4],
        [1.0, 1.0, 0.0, 0.0],
        [0.0; 4],
        [0.0; 4],
        [0.0, 0.0],
        scale,
        theme,
        &MenuPalette::for_dock_theme(theme),
    )
}

/// The text for the `desktop` behind an area (its top-left and size), and what that is like.
pub(crate) fn behind_in(
    desktop: &[u32],
    (w, h): (u32, u32),
    [x, y, aw, ah]: [f32; 4],
    theme: &DockTheme,
    reach: crate::glass_ink::Reach,
) -> (GlassInk, Behind) {
    let mut behind = Behind::default();
    for (i, cell) in behind.colors.iter_mut().enumerate() {
        let (mut sum, mut squares) = (0.0, 0.0);
        for tap in 0..64 {
            let (across, down) = ((tap % 8) as f32, (tap / 8) as f32);
            let u = ((i % 8) as f32 + (across + (down + 0.5) / 8.0) / 8.0) / 8.0;
            let v = ((i / 8) as f32 + (down + (across + 0.5) / 8.0) / 8.0) / 4.0;
            let px = ((x + u * aw) as u32).min(w - 1);
            let py = ((y + v * ah) as u32).min(h - 1);
            let at = desktop[(py * w + px) as usize];
            let mut bright = 0.0;
            for ((c, shift), weight) in cell.iter_mut().zip([16, 8, 0]).zip([0.2126, 0.7152, 0.0722]) {
                let part = ((at >> shift) & 0xFF) as f32 / 255.0;
                *c += part / 64.0;
                bright += part * weight;
            }
            sum += bright / 64.0;
            squares += bright * bright / 64.0;
        }
        behind.detail += (squares - sum * sum).max(0.0f32).sqrt() / 32.0;
    }
    (GlassInk::of_theme(theme).following(&behind, theme, reach), behind)
}

#[allow(clippy::too_many_arguments)]
/// The launcher as `glass` with `content` on it, over its Dock and `desktop`.
pub(crate) fn scene(
    gpu: &HeadlessMenuGpu,
    size: (u32, u32),
    desktop: &[u32],
    theme: &DockTheme,
    dock: DockGlass,
    glass: Pour,
    face: Option<&GlassFace>,
    pouring: &Pouring,
    (content, going): (&[u32], Option<&[u32]>),
    scale: f32,
) -> Vec<u32> {
    let [x, y, w, h] = dock.now;
    let body = GlassShape::rounded(
        Vec2::new(glass.body.center[0], glass.body.center[1]),
        Vec2::new(glass.body.half_size[0], glass.body.half_size[1]),
        glass.body.radius,
        4.0,
    );
    let fused = material(body, theme, scale)
        .with_dock_pill(theme, scale)
        .with_fuse(glass.fuse);
    let fused = match face {
        Some(face) => fused.with_face(face, scale, theme),
        None => fused,
    };
    let launcher = gpu.render_turning(size, desktop, content, going, fused).unwrap();
    // Its window is behind the Dock's, which does not see it.
    let docked = dock_in_picture(gpu, size, desktop, theme, dock, pouring, scale);
    let mut screen = over(&over(desktop, &launcher), &docked);
    // Its icons, to see that nothing covers them.
    let (icon, pad) = (48.0 * scale, 6.5 * scale);
    let upright = w < h;
    let (long, cross) = if upright { (h, x) } else { (w, y) };
    let count = ((long - 24.0 * scale) / (icon + 10.0 * scale)) as i32;
    for i in 0..count {
        let along = 15.0 * scale + i as f32 * (icon + 10.0 * scale);
        let (ix, iy) = if upright {
            (cross + pad, y + along)
        } else {
            (x + along, cross + pad)
        };
        let color = [0xFF3B_82F6, 0xFFF9_7316, 0xFF22_C55E, 0xFFA8_55F7][i as usize % 4];
        for py in iy as u32..(iy + icon) as u32 {
            for px in ix as u32..(ix + icon) as u32 {
                if px < size.0 && py < size.1 {
                    screen[(py * size.0 + px) as usize] = color;
                }
            }
        }
    }
    screen
}

pub(crate) fn write_png(path: &std::path::Path, (w, h): (u32, u32), pixels: &[u32]) {
    let rgb: Vec<u8> = pixels
        .iter()
        .flat_map(|px| [(px >> 16) as u8, (px >> 8) as u8, *px as u8])
        .collect();
    std::fs::write(path, crate::test_png::encode_png(w, h, &rgb)).unwrap();
}

pub(crate) fn snapshot_dir() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("MAKO_LAUNCHER_SNAPSHOT_DIR").map(std::path::PathBuf::from)?;
    std::fs::create_dir_all(&dir).unwrap();
    Some(dir)
}

mod tests {
    use super::*;
    use crate::launcher::docks::DockSide;
    use crate::launcher::pour::pour;

    /// The motion, frame by frame, to look at:
    /// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows launcher_pour_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn launcher_pour_snapshot() {
        let Some(dir) = snapshot_dir() else { return };
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let now = [180.0, 686.0, 640.0, 62.0];
        let dock = DockGlass {
            now,
            rest: now,
            corner_radius: 18.6,
            side: DockSide::Bottom,
        };
        let panel = [160.0, 92.0, 680.0, 580.0];
        let blank = vec![0u32; (SIZE.0 * SIZE.1) as usize];
        for (name, theme, kind) in [
            ("light", DockTheme::light(), 0),
            ("dark", DockTheme::dark(), 0),
            ("light-doc", DockTheme::light(), 2),
            ("dark-editor", DockTheme::dark(), 1),
        ] {
            let desktop = desktop(kind, SIZE);
            for open in [0.0, 0.12, 0.22, 0.35, 0.5, 0.65, 0.75, 0.82, 0.87, 0.91, 1.0] {
                let glass = pour(panel, crate::launcher::pour::CORNER, dock, open, 1.0);
                let pouring = Pouring {
                    body: glass.body,
                    neck: glass.fuse.neck,
                    blend: glass.fuse.blend,
                    ..Pouring::default()
                };
                let out = scene(&gpu, SIZE, &desktop, &theme, dock, glass, None, &pouring, (&blank, None), 1.0);
                let file = format!("pour-{name}-{:03}.png", (open * 100.0) as u32);
                write_png(&dir.join(file), SIZE, &out);
            }
        }
    }
}

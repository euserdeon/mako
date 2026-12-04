//! Procedural SDF macOS blue folder icons (with embossed system glyphs),
//! monochrome SF-style sidebar/toolbar vector glyphs, fallback document icons,
//! and the high-DPI Finder Dock app icon.

use std::collections::HashMap;

use finder_core::{FileKind, FinderTheme, SidebarIconKind, SpecialFolderGlyph};
use shell_core::IconBitmap;
use tidal_glass::math::{ColorRgb, Vec2, sdf_rounded_squircle_with_grad};
use tidal_glass::tidal_glass::{blend_premul_over, pack_premul_argb};

/// Toolbar and UI control monochrome glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolbarIconKind {
    Back,
    Forward,
    ViewIcons,
    ViewList,
    ViewColumns,
    Share,
    Tag,
    More,
    Search,
    CloseSmall,
    PlusSmall,
    ChevronUp,
    ChevronDown,
    ChevronRight,
    TrafficClose,
    TrafficMinimize,
    TrafficMaximize,
}

/// Pre-rasterized icon & alpha-mask atlas rebuilt only when DPI scale changes.
pub struct MacIconAtlas {
    cached_scale_q: u16,
    folders: HashMap<(SpecialFolderGlyph, u32), IconBitmap>,
    file_fallbacks: HashMap<(FileKind, u32), IconBitmap>,
    sidebar_masks: HashMap<(SidebarIconKind, u32), Vec<u8>>,
    toolbar_masks: HashMap<(ToolbarIconKind, u32), Vec<u8>>,
}

impl Default for MacIconAtlas {
    fn default() -> Self {
        Self::new()
    }
}

impl MacIconAtlas {
    pub fn new() -> Self {
        Self {
            cached_scale_q: 0,
            folders: HashMap::new(),
            file_fallbacks: HashMap::new(),
            sidebar_masks: HashMap::new(),
            toolbar_masks: HashMap::new(),
        }
    }

    pub fn ensure_scale(&mut self, dpi_scale: f32) {
        let q = (dpi_scale.clamp(1.0, 2.5) * 100.0).round() as u16;
        if self.cached_scale_q != q {
            self.cached_scale_q = q;
            self.folders.clear();
            self.file_fallbacks.clear();
            self.sidebar_masks.clear();
            self.toolbar_masks.clear();
        }
    }

    pub fn folder_icon(
        &mut self,
        glyph: SpecialFolderGlyph,
        size: u32,
        theme: &FinderTheme,
    ) -> &IconBitmap {
        let sz = size.clamp(14, 128);
        self.folders
            .entry((glyph, sz))
            .or_insert_with(|| render_macos_folder(glyph, sz, theme))
    }

    pub fn file_fallback_icon(&mut self, kind: FileKind, size: u32) -> &IconBitmap {
        let sz = size.clamp(14, 128);
        self.file_fallbacks
            .entry((kind, sz))
            .or_insert_with(|| render_document_icon(kind, sz))
    }

    pub fn sidebar_mask(&mut self, kind: SidebarIconKind, size: u32) -> &[u8] {
        let sz = size.clamp(12, 36);
        self.sidebar_masks
            .entry((kind, sz))
            .or_insert_with(|| render_sidebar_glyph(kind, sz))
    }

    pub fn toolbar_mask(&mut self, kind: ToolbarIconKind, size: u32) -> &[u8] {
        let sz = size.clamp(10, 32);
        self.toolbar_masks
            .entry((kind, sz))
            .or_insert_with(|| render_toolbar_glyph(kind, sz))
    }
}

/// Renders an authentic macOS blue folder icon with top-left tab, dual-stop cyan-blue gradient,
/// crisp top crease specular highlight, and optional embossed inner system symbol.
fn render_macos_folder(glyph: SpecialFolderGlyph, size: u32, theme: &FinderTheme) -> IconBitmap {
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];

    let top_col = ColorRgb::from_xrgb(theme.folder_top & 0x00FF_FFFF);
    let bot_col = ColorRgb::from_xrgb(theme.folder_bottom & 0x00FF_FFFF);
    let tab_col = ColorRgb::from_xrgb(theme.folder_tab & 0x00FF_FFFF);
    let glyph_col = ColorRgb::from_xrgb(theme.folder_glyph_tint & 0x00FF_FFFF);
    let glyph_alpha = ((theme.folder_glyph_tint >> 24) & 0xFF) as f32 / 255.0;

    // Back tab plate geometry (top-left tab + upper back sheet)
    let left = sf * 0.06;
    let right = sf * 0.94;
    let top_tab = sf * 0.14;
    let body_top = sf * 0.27;
    let bottom = sf * 0.88;
    let corner_r = (sf * 0.10).max(1.8);
    let tab_right = sf * 0.44;
    let tab_r = (sf * 0.08).max(1.4);

    for y in 0..s {
        let fy = y as f32 + 0.5;
        let vt_body = ((fy - body_top) / (bottom - body_top).max(1.0)).clamp(0.0, 1.0);
        let grad = top_col.lerp(bot_col, vt_body);

        for x in 0..s {
            let fx = x as f32 + 0.5;
            let idx = y * s + x;

            // 1. Back tab + back wall SDF
            let d_tab = sdf_box(
                fx - (left + tab_right) * 0.5,
                fy - (top_tab + body_top + sf * 0.08) * 0.5,
                (tab_right - left) * 0.5,
                (body_top + sf * 0.08 - top_tab) * 0.5,
                tab_r,
            );
            let d_back = sdf_box(
                fx - (left + right) * 0.5,
                fy - (top_tab + sf * 0.07 + bottom) * 0.5,
                (right - left) * 0.5,
                (bottom - (top_tab + sf * 0.07)) * 0.5,
                corner_r,
            );
            let d_rear = d_tab.min(d_back);
            let cov_rear = (0.5 - d_rear).clamp(0.0, 1.0);
            if cov_rear > 1e-3 {
                let rear_shade = tab_col.lerp(bot_col, ((fy - top_tab) / (bottom - top_tab)).clamp(0.0, 1.0) * 0.45);
                px[idx] = pack_premul_argb(rear_shade, cov_rear);
            }

            // 2. Front folder flap SDF (vibrant macOS blue gradient + top edge highlight)
            let d_front = sdf_box(
                fx - (left + right) * 0.5,
                fy - (body_top + bottom) * 0.5,
                (right - left) * 0.5,
                (bottom - body_top) * 0.5,
                corner_r,
            );
            let cov_front = (0.5 - d_front).clamp(0.0, 1.0);
            if cov_front > 1e-3 {
                let mut col = grad;
                // Subtle top lip specular rim on front flap
                let lip_dist = (fy - (body_top + 1.1)).abs();
                if lip_dist < 1.1 && fx > left + corner_r * 0.4 && fx < right - corner_r * 0.4 {
                    let sheen = (1.0 - lip_dist / 1.1) * 0.34;
                    col = col.lerp(ColorRgb::WHITE, sheen);
                }
                // Subtle bottom inner depth
                if vt_body > 0.86 {
                    let dark = ((vt_body - 0.86) / 0.14) * 0.14;
                    col = col.lerp(ColorRgb::BLACK, dark);
                }
                px[idx] = blend_premul_over(px[idx], pack_premul_argb(col, cov_front));

                // 3. Embossed macOS symbol on front face for known folders (Desktop, Docs, Downloads, etc.)
                if glyph != SpecialFolderGlyph::Generic && size >= 16 {
                    let nx = (fx - sf * 0.5) / (sf * 0.24);
                    let ny = (fy - (body_top + bottom) * 0.52) / (sf * 0.22);
                    if nx.abs() <= 1.25 && ny.abs() <= 1.25 {
                        let d_sym = sdf_folder_emboss(glyph, nx, ny);
                        let sym_cov = (0.10 - d_sym).clamp(0.0, 0.20) * 5.0;
                        if sym_cov > 1e-3 {
                            px[idx] = blend_premul_over(
                                px[idx],
                                pack_premul_argb(glyph_col, sym_cov * glyph_alpha * cov_front),
                            );
                        }
                    }
                }
            }
        }
    }

    IconBitmap::new(size, size, px)
}

fn sdf_folder_emboss(glyph: SpecialFolderGlyph, x: f32, y: f32) -> f32 {
    match glyph {
        SpecialFolderGlyph::Desktop => {
            let screen = (sdf_box(x, y + 0.08, 0.72, 0.46, 0.12)).abs() - 0.11;
            let stand = sdf_segment(x, y, 0.0, 0.54, 0.0, 0.82) - 0.09;
            let base = sdf_segment(x, y, -0.34, 0.82, 0.34, 0.82) - 0.08;
            screen.min(stand).min(base)
        }
        SpecialFolderGlyph::Documents => {
            let frame = (sdf_box(x, y, 0.56, 0.72, 0.12)).abs() - 0.10;
            let l1 = sdf_segment(x, y, -0.28, -0.22, 0.28, -0.22) - 0.07;
            let l2 = sdf_segment(x, y, -0.28, 0.08, 0.28, 0.08) - 0.07;
            let l3 = sdf_segment(x, y, -0.28, 0.36, 0.10, 0.36) - 0.07;
            frame.min(l1).min(l2).min(l3)
        }
        SpecialFolderGlyph::Downloads => {
            let ring = ((x * x + y * y).sqrt() - 0.72).abs() - 0.09;
            let shaft = sdf_segment(x, y, 0.0, -0.38, 0.0, 0.34) - 0.09;
            let left = sdf_segment(x, y, -0.30, 0.08, 0.0, 0.38) - 0.09;
            let right = sdf_segment(x, y, 0.30, 0.08, 0.0, 0.38) - 0.09;
            ring.min(shaft).min(left).min(right)
        }
        SpecialFolderGlyph::Pictures => {
            let frame = (sdf_box(x, y, 0.72, 0.54, 0.12)).abs() - 0.10;
            let m1 = sdf_segment(x, y, -0.46, 0.36, -0.08, -0.06) - 0.09;
            let m2 = sdf_segment(x, y, -0.08, -0.06, 0.44, 0.36) - 0.09;
            let sun = ((x - 0.32).powi(2) + (y + 0.20).powi(2)).sqrt() - 0.14;
            frame.min(m1).min(m2).min(sun)
        }
        SpecialFolderGlyph::Music => {
            let n1 = ((x + 0.32).powi(2) + (y - 0.42).powi(2)).sqrt() - 0.20;
            let n2 = ((x - 0.34).powi(2) + (y - 0.30).powi(2)).sqrt() - 0.20;
            let s1 = sdf_segment(x, y, -0.16, 0.40, -0.16, -0.46) - 0.09;
            let s2 = sdf_segment(x, y, 0.50, 0.28, 0.50, -0.58) - 0.09;
            let bar = sdf_segment(x, y, -0.16, -0.46, 0.50, -0.58) - 0.11;
            n1.min(n2).min(s1).min(s2).min(bar)
        }
        SpecialFolderGlyph::Videos => {
            let frame = (sdf_box(x, y, 0.72, 0.52, 0.12)).abs() - 0.10;
            let play1 = sdf_segment(x, y, -0.16, -0.26, -0.16, 0.26) - 0.09;
            let play2 = sdf_segment(x, y, -0.16, -0.26, 0.28, 0.0) - 0.09;
            let play3 = sdf_segment(x, y, -0.16, 0.26, 0.28, 0.0) - 0.09;
            frame.min(play1).min(play2).min(play3)
        }
        SpecialFolderGlyph::OneDrive => {
            let c1 = ((x + 0.30).powi(2) + (y - 0.12).powi(2)).sqrt() - 0.36;
            let c2 = ((x - 0.05).powi(2) + (y + 0.14).powi(2)).sqrt() - 0.42;
            let c3 = ((x - 0.40).powi(2) + (y - 0.14).powi(2)).sqrt() - 0.32;
            let base = sdf_box(x + 0.04, y - 0.26, 0.58, 0.22, 0.16);
            c1.min(c2).min(c3).min(base)
        }
        SpecialFolderGlyph::Applications => {
            let a = sdf_box(x + 0.34, y + 0.34, 0.22, 0.22, 0.08);
            let b = sdf_box(x - 0.34, y + 0.34, 0.22, 0.22, 0.08);
            let c = sdf_box(x + 0.34, y - 0.34, 0.22, 0.22, 0.08);
            let d = sdf_box(x - 0.34, y - 0.34, 0.22, 0.22, 0.08);
            a.min(b).min(c).min(d)
        }
        SpecialFolderGlyph::Home => {
            let roof1 = sdf_segment(x, y, -0.64, 0.02, 0.0, -0.58) - 0.10;
            let roof2 = sdf_segment(x, y, 0.64, 0.02, 0.0, -0.58) - 0.10;
            let body = (sdf_box(x, y - 0.26, 0.44, 0.34, 0.06)).abs() - 0.10;
            roof1.min(roof2).min(body)
        }
        SpecialFolderGlyph::Generic => 10.0,
    }
}

/// Renders a crisp macOS-style folded-corner document icon tinted by `FileKind`.
fn render_document_icon(kind: FileKind, size: u32) -> IconBitmap {
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];

    if kind == FileKind::Drive {
        // Sleek silver/metallic macOS volume icon
        let top = ColorRgb::new(0.84, 0.86, 0.90);
        let bot = ColorRgb::new(0.56, 0.59, 0.65);
        for y in 0..s {
            let fy = y as f32 + 0.5;
            let vt = (fy / sf).clamp(0.0, 1.0);
            let col = top.lerp(bot, vt);
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let d = sdf_box(fx - sf * 0.5, fy - sf * 0.54, sf * 0.40, sf * 0.30, sf * 0.10);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let led = ((fx - sf * 0.74).powi(2) + (fy - sf * 0.68).powi(2)).sqrt() - sf * 0.05;
                    let c = if led < 0.0 {
                        ColorRgb::new(0.20, 0.82, 0.42)
                    } else {
                        col
                    };
                    px[y * s + x] = pack_premul_argb(c, cov);
                }
            }
        }
        return IconBitmap::new(size, size, px);
    }

    let accent = match kind {
        FileKind::Image => ColorRgb::new(0.24, 0.76, 0.96),
        FileKind::Pdf => ColorRgb::new(0.94, 0.28, 0.26),
        FileKind::Code => ColorRgb::new(0.54, 0.44, 0.96),
        FileKind::Audio => ColorRgb::new(0.96, 0.34, 0.58),
        FileKind::Video => ColorRgb::new(0.96, 0.58, 0.18),
        FileKind::Archive => ColorRgb::new(0.88, 0.68, 0.24),
        FileKind::Application => ColorRgb::new(0.22, 0.56, 0.96),
        FileKind::Document => ColorRgb::new(0.24, 0.58, 0.94),
        _ => ColorRgb::new(0.62, 0.65, 0.72),
    };

    let paper_top = ColorRgb::new(0.96, 0.97, 0.99);
    let paper_bot = ColorRgb::new(0.84, 0.86, 0.90);
    let fold_col = ColorRgb::new(0.72, 0.75, 0.81);
    let half_w = sf * 0.33;
    let half_h = sf * 0.42;
    let r = (sf * 0.07).max(1.2);
    let fold = sf * 0.20;

    for y in 0..s {
        let fy = y as f32 + 0.5;
        let vt = ((fy - sf * 0.08) / (sf * 0.84)).clamp(0.0, 1.0);
        let paper = paper_top.lerp(paper_bot, vt);
        for x in 0..s {
            let fx = x as f32 + 0.5;
            let lx = fx - sf * 0.5;
            let ly = fy - sf * 0.5;
            // Cut top-right dog-ear corner
            let diag = (lx + (-ly) - (half_w + half_h - fold)) * std::f32::consts::FRAC_1_SQRT_2;
            let d = sdf_box(lx, ly, half_w, half_h, r).max(diag);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let mut col = paper;
                if lx > half_w - fold && ly < -half_h + fold {
                    col = fold_col;
                } else if ly > half_h * 0.30 && ly < half_h * 0.72 && lx.abs() < half_w * 0.76 {
                    col = accent;
                }
                px[y * s + x] = pack_premul_argb(col, cov);
            }
        }
    }

    IconBitmap::new(size, size, px)
}

/// Renders a crisp single-channel alpha mask for SF-style monochrome sidebar icons.
fn render_sidebar_glyph(kind: SidebarIconKind, size: u32) -> Vec<u8> {
    let s = size as usize;
    let sf = size as f32;
    let mut mask = vec![0u8; s * s];
    let stroke = (sf * 0.085).clamp(1.0, 2.2) / (sf * 0.5);

    for y in 0..s {
        let ny = ((y as f32 + 0.5) / sf) * 2.0 - 1.0;
        for x in 0..s {
            let nx = ((x as f32 + 0.5) / sf) * 2.0 - 1.0;
            let d = match kind {
                SidebarIconKind::Recents => {
                    let ring = ((nx * nx + ny * ny).sqrt() - 0.72).abs() - stroke;
                    let h1 = sdf_segment(nx, ny, 0.0, 0.0, 0.0, -0.40) - stroke;
                    let h2 = sdf_segment(nx, ny, 0.0, 0.0, 0.30, 0.20) - stroke;
                    ring.min(h1).min(h2)
                }
                SidebarIconKind::Applications => {
                    let g = 0.34;
                    let r = 0.20;
                    sdf_box(nx + g, ny + g, r, r, 0.06)
                        .min(sdf_box(nx - g, ny + g, r, r, 0.06))
                        .min(sdf_box(nx + g, ny - g, r, r, 0.06))
                        .min(sdf_box(nx - g, ny - g, r, r, 0.06))
                }
                SidebarIconKind::Desktop => {
                    let scr = (sdf_box(nx, ny + 0.10, 0.74, 0.48, 0.14)).abs() - stroke;
                    let leg = sdf_segment(nx, ny, 0.0, 0.40, 0.0, 0.72) - stroke;
                    let foot = sdf_segment(nx, ny, -0.34, 0.72, 0.34, 0.72) - stroke;
                    scr.min(leg).min(foot)
                }
                SidebarIconKind::Documents => {
                    let doc = (sdf_box(nx, ny, 0.54, 0.72, 0.12)).abs() - stroke;
                    let l1 = sdf_segment(nx, ny, -0.24, -0.22, 0.24, -0.22) - stroke * 0.85;
                    let l2 = sdf_segment(nx, ny, -0.24, 0.08, 0.24, 0.08) - stroke * 0.85;
                    let l3 = sdf_segment(nx, ny, -0.24, 0.36, 0.10, 0.36) - stroke * 0.85;
                    doc.min(l1).min(l2).min(l3)
                }
                SidebarIconKind::Downloads => {
                    let ring = ((nx * nx + ny * ny).sqrt() - 0.74).abs() - stroke;
                    let stem = sdf_segment(nx, ny, 0.0, -0.36, 0.0, 0.32) - stroke;
                    let a1 = sdf_segment(nx, ny, -0.28, 0.06, 0.0, 0.36) - stroke;
                    let a2 = sdf_segment(nx, ny, 0.28, 0.06, 0.0, 0.36) - stroke;
                    ring.min(stem).min(a1).min(a2)
                }
                SidebarIconKind::Pictures => {
                    let frame = (sdf_box(nx, ny, 0.74, 0.58, 0.14)).abs() - stroke;
                    let m1 = sdf_segment(nx, ny, -0.50, 0.36, -0.10, -0.06) - stroke;
                    let m2 = sdf_segment(nx, ny, -0.10, -0.06, 0.48, 0.36) - stroke;
                    let sun = ((nx - 0.32).powi(2) + (ny + 0.20).powi(2)).sqrt() - 0.13;
                    frame.min(m1).min(m2).min(sun)
                }
                SidebarIconKind::Music => {
                    let n1 = ((nx + 0.34).powi(2) + (ny - 0.42).powi(2)).sqrt() - 0.20;
                    let n2 = ((nx - 0.32).powi(2) + (ny - 0.30).powi(2)).sqrt() - 0.20;
                    let s1 = sdf_segment(nx, ny, -0.16, 0.40, -0.16, -0.46) - stroke;
                    let s2 = sdf_segment(nx, ny, 0.50, 0.28, 0.50, -0.58) - stroke;
                    let bar = sdf_segment(nx, ny, -0.16, -0.46, 0.50, -0.58) - stroke * 1.15;
                    n1.min(n2).min(s1).min(s2).min(bar)
                }
                SidebarIconKind::Videos => {
                    let frame = (sdf_box(nx, ny, 0.74, 0.54, 0.14)).abs() - stroke;
                    let p1 = sdf_segment(nx, ny, -0.16, -0.24, -0.16, 0.24) - stroke;
                    let p2 = sdf_segment(nx, ny, -0.16, -0.24, 0.26, 0.0) - stroke;
                    let p3 = sdf_segment(nx, ny, -0.16, 0.24, 0.26, 0.0) - stroke;
                    frame.min(p1).min(p2).min(p3)
                }
                SidebarIconKind::Home => {
                    let r1 = sdf_segment(nx, ny, -0.72, -0.02, 0.0, -0.66) - stroke;
                    let r2 = sdf_segment(nx, ny, 0.72, -0.02, 0.0, -0.66) - stroke;
                    let w1 = sdf_segment(nx, ny, -0.50, -0.12, -0.50, 0.66) - stroke;
                    let w2 = sdf_segment(nx, ny, 0.50, -0.12, 0.50, 0.66) - stroke;
                    let fl = sdf_segment(nx, ny, -0.50, 0.66, 0.50, 0.66) - stroke;
                    r1.min(r2).min(w1).min(w2).min(fl)
                }
                SidebarIconKind::OneDrive => {
                    let c1 = ((nx + 0.34).powi(2) + (ny - 0.16).powi(2)).sqrt() - 0.34;
                    let c2 = ((nx - 0.02).powi(2) + (ny + 0.12).powi(2)).sqrt() - 0.42;
                    let c3 = ((nx - 0.40).powi(2) + (ny - 0.18).powi(2)).sqrt() - 0.30;
                    let base = sdf_box(nx + 0.04, ny - 0.28, 0.54, 0.20, 0.12);
                    (c1.min(c2).min(c3).min(base)).abs() - stroke
                }
                SidebarIconKind::ThisPc => {
                    let scr = (sdf_box(nx, ny + 0.12, 0.74, 0.48, 0.12)).abs() - stroke;
                    let base = sdf_segment(nx, ny, -0.44, 0.68, 0.44, 0.68) - stroke;
                    let stem = sdf_segment(nx, ny, 0.0, 0.40, 0.0, 0.68) - stroke;
                    scr.min(base).min(stem)
                }
                SidebarIconKind::Drive => {
                    let body = (sdf_box(nx, ny, 0.74, 0.44, 0.14)).abs() - stroke;
                    let line = sdf_segment(nx, ny, -0.58, 0.14, 0.58, 0.14) - stroke * 0.8;
                    let dot = ((nx - 0.40).powi(2) + (ny - 0.28).powi(2)).sqrt() - 0.09;
                    body.min(line).min(dot)
                }
                SidebarIconKind::TagDot(_) => (nx * nx + ny * ny).sqrt() - 0.50,
            };
            let px_dist = d * (sf * 0.5);
            let cov = (0.5 - px_dist).clamp(0.0, 1.0);
            mask[y * s + x] = (cov * 255.0 + 0.5) as u8;
        }
    }
    mask
}

/// Renders crisp SF-style monochrome alpha masks for toolbar & chrome controls.
fn render_toolbar_glyph(kind: ToolbarIconKind, size: u32) -> Vec<u8> {
    let s = size as usize;
    let sf = size as f32;
    let mut mask = vec![0u8; s * s];
    let stroke = (sf * 0.095).clamp(1.0, 2.2) / (sf * 0.5);

    for y in 0..s {
        let ny = ((y as f32 + 0.5) / sf) * 2.0 - 1.0;
        for x in 0..s {
            let nx = ((x as f32 + 0.5) / sf) * 2.0 - 1.0;
            let d = match kind {
                ToolbarIconKind::Back => {
                    sdf_segment(nx, ny, 0.24, -0.52, -0.28, 0.0)
                        .min(sdf_segment(nx, ny, -0.28, 0.0, 0.24, 0.52))
                        - stroke
                }
                ToolbarIconKind::Forward | ToolbarIconKind::ChevronRight => {
                    sdf_segment(nx, ny, -0.24, -0.52, 0.28, 0.0)
                        .min(sdf_segment(nx, ny, 0.28, 0.0, -0.24, 0.52))
                        - stroke
                }
                ToolbarIconKind::ChevronUp => {
                    sdf_segment(nx, ny, -0.48, 0.22, 0.0, -0.26)
                        .min(sdf_segment(nx, ny, 0.0, -0.26, 0.48, 0.22))
                        - stroke
                }
                ToolbarIconKind::ChevronDown => {
                    sdf_segment(nx, ny, -0.48, -0.22, 0.0, 0.26)
                        .min(sdf_segment(nx, ny, 0.0, 0.26, 0.48, -0.22))
                        - stroke
                }
                ToolbarIconKind::ViewIcons => {
                    let g = 0.38;
                    let r = 0.24;
                    let a = (sdf_box(nx + g, ny + g, r, r, 0.08)).abs() - stroke * 0.85;
                    let b = (sdf_box(nx - g, ny + g, r, r, 0.08)).abs() - stroke * 0.85;
                    let c = (sdf_box(nx + g, ny - g, r, r, 0.08)).abs() - stroke * 0.85;
                    let d = (sdf_box(nx - g, ny - g, r, r, 0.08)).abs() - stroke * 0.85;
                    a.min(b).min(c).min(d)
                }
                ToolbarIconKind::ViewList => {
                    let l1 = sdf_segment(nx, ny, -0.24, -0.46, 0.66, -0.46) - stroke;
                    let l2 = sdf_segment(nx, ny, -0.24, 0.0, 0.66, 0.0) - stroke;
                    let l3 = sdf_segment(nx, ny, -0.24, 0.46, 0.66, 0.46) - stroke;
                    let d1 = ((nx + 0.56).powi(2) + (ny + 0.46).powi(2)).sqrt() - 0.13;
                    let d2 = ((nx + 0.56).powi(2) + ny.powi(2)).sqrt() - 0.13;
                    let d3 = ((nx + 0.56).powi(2) + (ny - 0.46).powi(2)).sqrt() - 0.13;
                    l1.min(l2).min(l3).min(d1).min(d2).min(d3)
                }
                ToolbarIconKind::ViewColumns => {
                    let outer = (sdf_box(nx, ny, 0.72, 0.58, 0.14)).abs() - stroke;
                    let v1 = sdf_segment(nx, ny, -0.24, -0.56, -0.24, 0.56) - stroke * 0.85;
                    let v2 = sdf_segment(nx, ny, 0.24, -0.56, 0.24, 0.56) - stroke * 0.85;
                    outer.min(v1).min(v2)
                }
                ToolbarIconKind::Share => {
                    let box_l = sdf_segment(nx, ny, -0.54, -0.04, -0.54, 0.66) - stroke;
                    let box_r = sdf_segment(nx, ny, 0.54, -0.04, 0.54, 0.66) - stroke;
                    let box_b = sdf_segment(nx, ny, -0.54, 0.66, 0.54, 0.66) - stroke;
                    let stem = sdf_segment(nx, ny, 0.0, 0.24, 0.0, -0.66) - stroke;
                    let a1 = sdf_segment(nx, ny, -0.30, -0.36, 0.0, -0.68) - stroke;
                    let a2 = sdf_segment(nx, ny, 0.30, -0.36, 0.0, -0.68) - stroke;
                    box_l.min(box_r).min(box_b).min(stem).min(a1).min(a2)
                }
                ToolbarIconKind::Tag => {
                    let body = (sdf_box(nx, ny, 0.62, 0.44, 0.18)).abs() - stroke;
                    let hole = ((nx + 0.28).powi(2) + ny.powi(2)).sqrt() - 0.13;
                    body.min(hole)
                }
                ToolbarIconKind::More => {
                    let d1 = ((nx + 0.52).powi(2) + ny.powi(2)).sqrt() - 0.14;
                    let d2 = (nx.powi(2) + ny.powi(2)).sqrt() - 0.14;
                    let d3 = ((nx - 0.52).powi(2) + ny.powi(2)).sqrt() - 0.14;
                    d1.min(d2).min(d3)
                }
                ToolbarIconKind::Search => {
                    let lens = (((nx + 0.14).powi(2) + (ny + 0.14).powi(2)).sqrt() - 0.48).abs() - stroke;
                    let handle = sdf_segment(nx, ny, 0.22, 0.22, 0.68, 0.68) - stroke * 1.1;
                    lens.min(handle)
                }
                ToolbarIconKind::CloseSmall | ToolbarIconKind::TrafficClose => {
                    sdf_segment(nx, ny, -0.44, -0.44, 0.44, 0.44)
                        .min(sdf_segment(nx, ny, 0.44, -0.44, -0.44, 0.44))
                        - stroke * 1.1
                }
                ToolbarIconKind::TrafficMinimize => {
                    sdf_segment(nx, ny, -0.48, 0.0, 0.48, 0.0) - stroke * 1.15
                }
                ToolbarIconKind::PlusSmall | ToolbarIconKind::TrafficMaximize => {
                    sdf_segment(nx, ny, -0.46, 0.0, 0.46, 0.0)
                        .min(sdf_segment(nx, ny, 0.0, -0.46, 0.0, 0.46))
                        - stroke * 1.1
                }
            };
            let px_dist = d * (sf * 0.5);
            let cov = (0.5 - px_dist).clamp(0.0, 1.0);
            mask[y * s + x] = (cov * 255.0 + 0.5) as u8;
        }
    }
    mask
}

/// Generates a crisp high-DPI macOS-inspired Finder squircle icon for the Mako Dock.
pub fn generate_finder_dock_icon(size: u32) -> IconBitmap {
    let size = size.clamp(24, 256);
    let s = size as usize;
    let sf = size as f32;
    let mut pixels = vec![0u32; s * s];

    let half = Vec2::new(sf * 0.45, sf * 0.45);
    let corner_r = sf * 0.21;
    let cx = sf * 0.5;
    let cy = sf * 0.5;

    let left_top = ColorRgb::new(0.28, 0.68, 1.0);
    let left_bot = ColorRgb::new(0.10, 0.44, 0.94);
    let right_top = ColorRgb::new(0.96, 0.98, 1.0);
    let right_bot = ColorRgb::new(0.82, 0.89, 0.98);
    let feature_col = ColorRgb::new(0.08, 0.22, 0.48);

    for y in 0..s {
        let fy = y as f32 + 0.5;
        let vt = (fy / sf).clamp(0.0, 1.0);
        let lcol = left_top.lerp(left_bot, vt);
        let rcol = right_top.lerp(right_bot, vt);

        for x in 0..s {
            let fx = x as f32 + 0.5;
            let (d, _) = sdf_rounded_squircle_with_grad(
                Vec2::new(fx - cx, fy - cy),
                half,
                corner_r,
                4.0,
            );
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 1e-3 {
                continue;
            }

            // Curved vertical split slightly left of center
            let nx = (fx - cx) / (sf * 0.45);
            let ny = (fy - cy) / (sf * 0.45);
            let split_x = -0.02 - 0.14 * (1.0 - ny * ny).max(0.0) + if ny > 0.18 { 0.10 } else { 0.0 };
            let t_side = ((nx - split_x) * (sf * 0.25) + 0.5).clamp(0.0, 1.0);
            let mut col = lcol.lerp(rcol, t_side);

            // Subtle inner specular glass rim
            if d > -2.4 {
                let rim = (1.0 - (-d) / 2.4).clamp(0.0, 1.0) * 0.28;
                col = col.lerp(ColorRgb::WHITE, rim);
            }

            // Minimalist eyes + warm smile arc
            let eye_l = sdf_segment(nx, ny, -0.36, -0.26, -0.36, -0.08) - 0.055;
            let eye_r = sdf_segment(nx, ny, 0.36, -0.26, 0.36, -0.08) - 0.055;
            let smile_r = ((nx * nx) + (ny - 0.02).powi(2)).sqrt();
            let smile = if ny > 0.20 && nx.abs() < 0.46 {
                (smile_r - 0.46).abs() - 0.048
            } else {
                1.0
            };
            let d_feat = eye_l.min(eye_r).min(smile) * (sf * 0.45);
            let feat_cov = (0.5 - d_feat).clamp(0.0, 1.0);
            if feat_cov > 1e-3 {
                col = col.lerp(feature_col, feat_cov * 0.85);
            }

            pixels[y * s + x] = pack_premul_argb(col, cov);
        }
    }

    IconBitmap::new(size, size, pixels)
}

#[inline]
fn sdf_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - (bx - r).max(0.0);
    let qy = py.abs() - (by - r).max(0.0);
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

#[inline]
fn sdf_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

//! Procedural SDF macOS blue folder icons (with embossed system glyphs),
//! monochrome SF-style sidebar/toolbar vector glyphs, fallback document icons,
//! and the high-DPI Finder Dock app icon.

use std::collections::HashMap;

use finder_core::{FileKind, FinderTheme, FinderThemeMode, SidebarIconKind, SpecialFolderGlyph};
use shell_core::IconBitmap;
use shell_ports::DiskKind;
use tidal_glass::math::{ColorRgb, Vec2, sdf_rounded_squircle_with_grad};
use tidal_glass::tidal_glass::{blend_premul_over, pack_premul_argb};

use crate::file_art::FileArt;

/// Toolbar and UI control monochrome glyphs (canonical definition in `mako-ui`).
pub use mako_ui::icons::ToolbarIconKind;

/// What Mako has to show for a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileIconVariant {
    Drive(DiskKind),
    /// The drawing of its extension.
    Drawn(FileArt),
    /// A plain sheet: nothing is known of it.
    Generic,
}

impl FileIconVariant {
    /// Classifies a file entry by its `FileKind` and extension.
    pub fn from_kind_and_ext(kind: FileKind, ext: &str) -> Self {
        match kind {
            FileKind::Drive(kind) => Self::Drive(kind),
            _ => FileArt::of(ext).map_or(Self::Generic, Self::Drawn),
        }
    }

    /// Whether Mako's icon is shown and that of Windows is not even asked for. A program has one of
    /// its own, and what Mako does not know may have one too.
    #[inline]
    pub fn is_macos_styled(self) -> bool {
        match self {
            Self::Drive(_) => true,
            Self::Drawn(art) => !art.may_have_its_own(),
            Self::Generic => false,
        }
    }
}

/// Pre-rasterized icon & alpha-mask atlas rebuilt only when DPI scale changes.
pub struct MacIconAtlas {
    cached_scale_q: u16,
    folders: HashMap<(SpecialFolderGlyph, u32, FinderThemeMode), IconBitmap>,
    file_fallbacks: HashMap<(FileIconVariant, u32), IconBitmap>,
    sidebar_masks: HashMap<(SidebarIconKind, u32), Vec<u8>>,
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
        }
    }

    pub fn ensure_scale(&mut self, dpi_scale: f32) {
        let q = (dpi_scale.clamp(0.75, 4.0) * 100.0).round() as u16;
        if self.cached_scale_q != q {
            self.cached_scale_q = q;
            self.folders.clear();
            self.file_fallbacks.clear();
            self.sidebar_masks.clear();
        }
    }

    pub fn folder_icon(
        &mut self,
        glyph: SpecialFolderGlyph,
        size: u32,
        theme: &FinderTheme,
    ) -> &IconBitmap {
        let sz = size.clamp(14, 256);
        let key = (glyph, sz, theme.mode);
        if !self.folders.contains_key(&key) && self.folders.len() >= 128 {
            self.folders.clear();
        }
        self.folders
            .entry(key)
            .or_insert_with(|| render_macos_folder(glyph, sz, theme))
    }

    pub fn file_icon(&mut self, kind: FileKind, ext: &str, size: u32) -> &IconBitmap {
        let variant = FileIconVariant::from_kind_and_ext(kind, ext);
        let sz = size.clamp(14, 256);
        let key = (variant, sz);
        if !self.file_fallbacks.contains_key(&key) && self.file_fallbacks.len() >= 128 {
            self.file_fallbacks.clear();
        }
        self.file_fallbacks
            .entry(key)
            .or_insert_with(|| match variant {
                FileIconVariant::Drive(kind) => crate::disk_art::icon(kind, sz),
                FileIconVariant::Drawn(art) => art.icon(sz),
                FileIconVariant::Generic => render_plain_sheet(sz),
            })
    }

    pub fn sidebar_mask(&mut self, kind: SidebarIconKind, size: u32) -> &[u8] {
        let sz = size.clamp(8, 64);
        let key = (kind, sz);
        if !self.sidebar_masks.contains_key(&key) && self.sidebar_masks.len() >= 128 {
            self.sidebar_masks.clear();
        }
        self.sidebar_masks
            .entry(key)
            .or_insert_with(|| crate::sidebar_glyphs::mask(kind, sz))
    }

    /// The folder's mask for the path bar and *Go to Folder*.
    pub fn folder_mask(&mut self, size: u32) -> &[u8] {
        self.sidebar_mask(SidebarIconKind::Folder, size)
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

/// Soft ambient drop shadow evaluated from signed distance `d` (positive outside shape).
#[inline]
fn soft_card_shadow_alpha(d: f32, spread: f32, max_alpha: f32) -> f32 {
    if d <= 0.0 || d >= spread {
        return 0.0;
    }
    let t = 1.0 - (d / spread);
    t * t * t * max_alpha
}

/// Evaluates a subtle rounded hairline border inside a card edge (`d <= 0`).
#[inline]
fn card_border_tint(col: ColorRgb, d: f32, border_col: ColorRgb, strength: f32) -> ColorRgb {
    let edge = (1.0 - (-d).clamp(0.0, 1.3) / 1.3).clamp(0.0, 1.0);
    col.lerp(border_col, edge * strength)
}

/// Bilinear-samples premultiplied BGRA pixels from `src` at normalized `(u, v)` in `0.0..=1.0`,
/// composited over opaque white paper (`(1 - a) * WHITE + premul_rgb`) without redundant
/// un-premultiply/re-premultiply divisions.
#[inline]
fn sample_premul_over_white_bilinear(src: &IconBitmap, u: f32, v: f32) -> ColorRgb {
    const INV_255: f32 = 1.0 / 255.0;
    let sw_u = src.width.max(1) as usize;
    let sh_u = src.height.max(1) as usize;
    let max_x = sw_u - 1;
    let max_y = sh_u - 1;
    let fx = (u.clamp(0.0, 1.0) * sw_u as f32 - 0.5).clamp(0.0, max_x as f32);
    let fy = (v.clamp(0.0, 1.0) * sh_u as f32 - 0.5).clamp(0.0, max_y as f32);
    let x0 = fx as usize;
    let y0 = fy as usize;
    let x1 = (x0 + 1).min(max_x);
    let y1 = (y0 + 1).min(max_y);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let itx = 1.0 - tx;
    let ity = 1.0 - ty;
    let w00 = itx * ity;
    let w10 = tx * ity;
    let w01 = itx * ty;
    let w11 = tx * ty;

    let buf = &src.bgra_premul;
    let row0 = y0 * sw_u;
    let row1 = y1 * sw_u;
    let p00 = buf[row0 + x0];
    let p10 = buf[row0 + x1];
    let p01 = buf[row1 + x0];
    let p11 = buf[row1 + x1];

    let r = (((p00 >> 16) & 0xFF) as f32 * w00
        + ((p10 >> 16) & 0xFF) as f32 * w10
        + ((p01 >> 16) & 0xFF) as f32 * w01
        + ((p11 >> 16) & 0xFF) as f32 * w11)
        * INV_255;
    let g = (((p00 >> 8) & 0xFF) as f32 * w00
        + ((p10 >> 8) & 0xFF) as f32 * w10
        + ((p01 >> 8) & 0xFF) as f32 * w01
        + ((p11 >> 8) & 0xFF) as f32 * w11)
        * INV_255;
    let b = ((p00 & 0xFF) as f32 * w00
        + (p10 & 0xFF) as f32 * w10
        + (p01 & 0xFF) as f32 * w01
        + (p11 & 0xFF) as f32 * w11)
        * INV_255;
    let a = ((p00 >> 24) as f32 * w00
        + (p10 >> 24) as f32 * w10
        + (p01 >> 24) as f32 * w01
        + (p11 >> 24) as f32 * w11)
        * INV_255;
    let inv_a = (1.0 - a).clamp(0.0, 1.0);
    ColorRgb::new(
        (inv_a + r).clamp(0.0, 1.0),
        (inv_a + g).clamp(0.0, 1.0),
        (inv_a + b).clamp(0.0, 1.0),
    )
}

/// Frames a real decoded image thumbnail inside a macOS Tahoe white rounded photo mat with
/// soft elevation shadow, preserving the source image's natural aspect ratio.
pub fn frame_image_thumbnail(raw: &IconBitmap, target_size: u32) -> IconBitmap {
    let size = target_size.clamp(16, 128);
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];

    let pad = (sf * 0.085).clamp(1.5, 8.0);
    let max_w = (sf - pad * 2.0).max(8.0);
    let max_h = (sf - pad * 2.0).max(8.0);
    let border = (sf * 0.048).clamp(1.25, 3.5);
    let inner_max_w = (max_w - border * 2.0).max(4.0);
    let inner_max_h = (max_h - border * 2.0).max(4.0);

    let aspect = (raw.width.max(1) as f32 / raw.height.max(1) as f32).clamp(0.35, 2.85);
    let (img_w, img_h) = if aspect >= 1.0 {
        let w = inner_max_w;
        let h = (w / aspect).min(inner_max_h);
        (h * aspect, h)
    } else {
        let h = inner_max_h;
        let w = (h * aspect).min(inner_max_w);
        (w, w / aspect)
    };

    let outer_hw = (img_w * 0.5 + border).min(sf * 0.45);
    let outer_hh = (img_h * 0.5 + border).min(sf * 0.45);
    let inner_hw = (outer_hw - border).max(2.0);
    let inner_hh = (outer_hh - border).max(2.0);
    let r_outer = (sf * 0.08).clamp(1.8, 6.5).min(outer_hw.min(outer_hh) * 0.45);
    let r_inner = (r_outer - border * 0.55).max(0.8);

    let cx = sf * 0.5;
    let cy = sf * 0.485;
    let sh_dy = sf * 0.032;
    let sh_spread = (sf * 0.095).max(2.5);
    let mat_top = ColorRgb::new(0.995, 0.996, 1.0);
    let mat_bot = ColorRgb::new(0.955, 0.958, 0.970);
    let border_col = ColorRgb::new(0.82, 0.83, 0.86);

    let inv_outer_h2 = 1.0 / (2.0 * outer_hh).max(1.0);
    let inv_inner_w2 = 1.0 / (2.0 * inner_hw);
    let inv_inner_h2 = 1.0 / (2.0 * inner_hh);

    // Bounding box outside which both card and drop shadow have zero alpha.
    let y_min = ((cy - outer_hh - sh_spread - 1.0).floor().max(0.0) as usize).min(s);
    let y_max = ((cy + outer_hh + sh_dy + sh_spread + 1.0).ceil().max(0.0) as usize).min(s);
    let x_min = ((cx - outer_hw - sh_spread - 1.0).floor().max(0.0) as usize).min(s);
    let x_max = ((cx + outer_hw + sh_spread + 1.0).ceil().max(0.0) as usize).min(s);

    // Strictly interior photo box where `cov == 1.0`, `inner_cov == 1.0`, and `d_outer < -1.3`.
    let fast_half_x = (inner_hw - r_inner - 1.0).max(0.0);
    let fast_half_y = (inner_hh - r_inner - 1.0).max(0.0);
    let fast_x0 = ((cx - fast_half_x).ceil().max(x_min as f32) as usize).min(x_max);
    let fast_x1 = ((cx + fast_half_x).floor().max(fast_x0 as f32) as usize).min(x_max);

    for y in y_min..y_max {
        let fy = y as f32 + 0.5;
        let ly = fy - cy;
        let vt = ((ly + outer_hh) * inv_outer_h2).clamp(0.0, 1.0);
        let mat = mat_top.lerp(mat_bot, vt);
        let row_off = y * s;
        let in_fast_y = ly.abs() <= fast_half_y && fast_x0 < fast_x1;

        if in_fast_y {
            let v = (ly + inner_hh) * inv_inner_h2;
            for x in fast_x0..fast_x1 {
                let lx = (x as f32 + 0.5) - cx;
                let u = (lx + inner_hw) * inv_inner_w2;
                let img_col = sample_premul_over_white_bilinear(raw, u, v);
                px[row_off + x] = pack_premul_argb(img_col, 1.0);
            }
            for x in (x_min..fast_x0).chain(fast_x1..x_max) {
                let lx = (x as f32 + 0.5) - cx;
                let d_outer = sdf_box(lx, ly, outer_hw, outer_hh, r_outer);
                let mut out = 0u32;
                if d_outer > -0.5 {
                    let d_sh = sdf_box(lx, ly - sh_dy, outer_hw, outer_hh, r_outer);
                    let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.20);
                    if sh_a > 1e-3 {
                        out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                    }
                }
                let cov = (0.5 - d_outer).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let mut col = card_border_tint(mat, d_outer, border_col, 0.52);
                    let d_inner = sdf_box(lx, ly, inner_hw, inner_hh, r_inner);
                    let inner_cov = (0.5 - d_inner).clamp(0.0, 1.0);
                    if inner_cov > 1e-3 {
                        let u = (lx + inner_hw) * inv_inner_w2;
                        let img_col = sample_premul_over_white_bilinear(raw, u, v);
                        col = col.lerp(img_col, inner_cov);
                    }
                    out = blend_premul_over(out, pack_premul_argb(col, cov));
                }
                px[row_off + x] = out;
            }
        } else {
            let v = (ly + inner_hh) * inv_inner_h2;
            for x in x_min..x_max {
                let lx = (x as f32 + 0.5) - cx;
                let d_outer = sdf_box(lx, ly, outer_hw, outer_hh, r_outer);
                let mut out = 0u32;
                if d_outer > -0.5 {
                    let d_sh = sdf_box(lx, ly - sh_dy, outer_hw, outer_hh, r_outer);
                    let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.20);
                    if sh_a > 1e-3 {
                        out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                    }
                }
                let cov = (0.5 - d_outer).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let mut col = card_border_tint(mat, d_outer, border_col, 0.52);
                    let d_inner = sdf_box(lx, ly, inner_hw, inner_hh, r_inner);
                    let inner_cov = (0.5 - d_inner).clamp(0.0, 1.0);
                    if inner_cov > 1e-3 {
                        let u = (lx + inner_hw) * inv_inner_w2;
                        let img_col = sample_premul_over_white_bilinear(raw, u, v);
                        col = col.lerp(img_col, inner_cov);
                    }
                    out = blend_premul_over(out, pack_premul_argb(col, cov));
                }
                px[row_off + x] = out;
            }
        }
    }
    IconBitmap::new(size, size, px)
}

/// Mounts a frame of a film on a strip of film, its holes to the left and right, so that it is not
/// taken for a photo.
pub fn frame_film_thumbnail(raw: &IconBitmap, target_size: u32) -> IconBitmap {
    let size = target_size.clamp(16, 128);
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];
    if !raw.is_valid() {
        return IconBitmap::new(size, size, px);
    }

    let room = sf - (sf * 0.085).clamp(1.5, 8.0) * 2.0;
    let edge = (sf * 0.075).round().max(1.0);
    let shape = (raw.width as f32 / raw.height as f32).clamp(0.35, 2.85);
    let high = ((room - edge * 2.0) / shape).min(room);
    let (wide, high) = ((high * shape).round().max(2.0), high.round().max(2.0));
    let left = ((sf - wide) * 0.5).round();
    let top = ((sf - high) * 0.485).round();
    let picture = mako_ui::canvas::downscale_bitmap_exact(raw, wide as u32, high as u32);

    let (hw, hh) = (wide * 0.5 + edge, high * 0.5);
    let (cx, cy) = (left + wide * 0.5, top + high * 0.5);
    let corner = (sf * 0.055).clamp(1.2, 5.0);
    let (sh_dy, sh_spread) = (sf * 0.032, (sf * 0.095).max(2.5));
    let film = ColorRgb::new(0.17, 0.17, 0.18);
    let hole = ColorRgb::new(0.80, 0.81, 0.83);
    // As many holes as fit, evenly from end to end.
    let pitch = high / (high / (edge * 1.35)).round().max(1.0);
    let half_hole = edge * 0.27;

    for y in 0..s {
        let ly = y as f32 + 0.5 - cy;
        for x in 0..s {
            let lx = x as f32 + 0.5 - cx;
            // As dark under the strip as at its edge: a sliver of that shows below it.
            let d_shadow = sdf_box(lx, ly - sh_dy, hw, hh, corner).max(f32::MIN_POSITIVE);
            let shadow = soft_card_shadow_alpha(d_shadow, sh_spread, 0.24);
            let under = if shadow > 1e-3 { pack_premul_argb(ColorRgb::BLACK, shadow) } else { 0 };
            let d = sdf_box(lx, ly, hw, hh, corner);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 1e-3 {
                px[y * s + x] = under;
                continue;
            }
            let from_left = x as f32 - left;
            let is_picture = from_left >= 0.0 && from_left < wide;
            if is_picture && cov > 0.999 {
                let row = (y as f32 - top).clamp(0.0, high - 1.0) as usize;
                px[y * s + x] = 0xFF00_0000 | picture.bgra_premul[row * wide as usize + from_left as usize];
                continue;
            }
            let across = lx.abs() - (wide + edge) * 0.5;
            let along = (ly + hh).rem_euclid(pitch) - pitch * 0.5;
            let d_hole = sdf_box(across, along, half_hole, half_hole, half_hole * 0.45);
            // The edge is lit, or the strip would not be seen on a dark window.
            let col = card_border_tint(film, d, ColorRgb::WHITE, 0.30).lerp(hole, (0.5 - d_hole).clamp(0.0, 1.0));
            px[y * s + x] = blend_premul_over(under, pack_premul_argb(col, cov));
        }
    }
    IconBitmap::new(size, size, px)
}

/// Frames a rendered PDF page-1 thumbnail inside a macOS Tahoe rounded vertical document card
/// with a realistic curled top-right dog-ear corner, fold shadow, and soft drop shadow.
pub fn frame_pdf_thumbnail(raw: &IconBitmap, target_size: u32) -> IconBitmap {
    let size = target_size.clamp(16, 128);
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];

    let max_w = sf * 0.72;
    let max_h = sf * 0.84;
    let aspect = (raw.width.max(1) as f32 / raw.height.max(1) as f32).clamp(0.58, 1.35);
    let (page_w, page_h) = if aspect > max_w / max_h {
        (max_w, max_w / aspect)
    } else {
        (max_h * aspect, max_h)
    };
    let half_w = page_w * 0.5;
    let half_h = page_h * 0.5;
    let r = (sf * 0.06).clamp(1.5, 5.2);
    let fold = page_w.min(page_h) * 0.29;
    let cx = sf * 0.5;
    let cy = sf * 0.485;
    let sh_dy = sf * 0.032;
    let sh_spread = (sf * 0.095).max(2.5);
    let border_col = ColorRgb::new(0.80, 0.81, 0.85);
    let inv_page_w = 1.0 / page_w;
    let inv_page_h = 1.0 / page_h;
    let diag_offset = half_w + half_h - fold;
    let fold_x = half_w - fold;
    let fold_y = -half_h + fold;
    let flap_sh_spread = (fold * 0.42).max(2.0);
    let flap_r = (fold * 0.16).max(0.8);
    let flap_min_x = fold_x - fold * 0.08 - flap_sh_spread - 1.0;
    let flap_max_y = fold_y + fold * 0.14 + flap_sh_spread + 1.0;
    let inv_fold_diag = 1.0 / (fold * std::f32::consts::FRAC_1_SQRT_2).max(1.0);

    let y_min = ((cy - half_h - sh_spread - 1.0).floor().max(0.0) as usize).min(s);
    let y_max = ((cy + half_h + sh_dy + sh_spread + 1.0).ceil().max(0.0) as usize).min(s);
    let x_min = ((cx - half_w - sh_spread - 1.0).floor().max(0.0) as usize).min(s);
    let x_max = ((cx + half_w + sh_spread + 1.0).ceil().max(0.0) as usize).min(s);

    // Strictly interior region far from page border and dog-ear flap.
    let fast_x0 = ((cx - (half_w - r - 1.5).max(0.0)).ceil().max(x_min as f32) as usize).min(x_max);
    let fast_x1 = ((cx + (half_w - r - 1.5).max(0.0)).floor().max(fast_x0 as f32) as usize).min(x_max);
    let fast_y_top = cy + flap_max_y;
    let fast_y_bot = cy + (half_h - r - 1.5).max(0.0);

    for y in y_min..y_max {
        let fy = y as f32 + 0.5;
        let ly = fy - cy;
        let v = ((ly + half_h) * inv_page_h).clamp(0.0, 1.0);
        let row_off = y * s;
        let in_fast_y = fy > fast_y_top && fy < fast_y_bot && fast_x0 < fast_x1;

        if in_fast_y {
            for x in fast_x0..fast_x1 {
                let lx = (x as f32 + 0.5) - cx;
                let u = ((lx + half_w) * inv_page_w).clamp(0.0, 1.0);
                let col = sample_premul_over_white_bilinear(raw, u, v);
                px[row_off + x] = pack_premul_argb(col, 1.0);
            }
            for x in (x_min..fast_x0).chain(fast_x1..x_max) {
                let lx = (x as f32 + 0.5) - cx;
                let diag = (lx - ly - diag_offset) * std::f32::consts::FRAC_1_SQRT_2;
                let d_page = sdf_box(lx, ly, half_w, half_h, r).max(diag);
                let mut out = 0u32;
                if d_page > -0.5 {
                    let d_sh = sdf_box(lx, ly - sh_dy, half_w, half_h, r).max(
                        (lx - (ly - sh_dy) - diag_offset) * std::f32::consts::FRAC_1_SQRT_2,
                    );
                    let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.20);
                    if sh_a > 1e-3 {
                        out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                    }
                }
                let cov = (0.5 - d_page).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let u = ((lx + half_w) * inv_page_w).clamp(0.0, 1.0);
                    let mut col = sample_premul_over_white_bilinear(raw, u, v);
                    col = card_border_tint(col, d_page, border_col, 0.45);
                    out = blend_premul_over(out, pack_premul_argb(col, cov));
                }
                px[row_off + x] = out;
            }
            continue;
        }

        for x in x_min..x_max {
            let lx = (x as f32 + 0.5) - cx;
            let diag = (lx - ly - diag_offset) * std::f32::consts::FRAC_1_SQRT_2;
            let d_page = sdf_box(lx, ly, half_w, half_h, r).max(diag);

            let mut out = 0u32;
            if d_page > -0.5 {
                let d_sh = sdf_box(lx, ly - sh_dy, half_w, half_h, r).max(
                    (lx - (ly - sh_dy) - diag_offset) * std::f32::consts::FRAC_1_SQRT_2,
                );
                let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.20);
                if sh_a > 1e-3 {
                    out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                }
            }

            let cov = (0.5 - d_page).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let u = ((lx + half_w) * inv_page_w).clamp(0.0, 1.0);
                let mut col = sample_premul_over_white_bilinear(raw, u, v);

                // Only evaluate dog-ear flap SDFs inside the top-right flap bounding zone.
                if lx >= flap_min_x && ly <= flap_max_y {
                    let d_flap_box = sdf_box(
                        lx - (fold_x + fold * 0.5),
                        ly - (fold_y - fold * 0.5),
                        fold * 0.5,
                        fold * 0.5,
                        flap_r,
                    );
                    let d_flap = d_flap_box.max(diag);
                    let flap_sh = soft_card_shadow_alpha(
                        sdf_box(
                            lx - (fold_x + fold * 0.5 - fold * 0.08),
                            ly - (fold_y - fold * 0.5 + fold * 0.14),
                            fold * 0.5,
                            fold * 0.5,
                            flap_r,
                        ),
                        flap_sh_spread,
                        0.24,
                    );
                    if flap_sh > 1e-3 && d_flap > 0.0 {
                        col = col.lerp(ColorRgb::BLACK, flap_sh);
                    }

                    let flap_cov = (0.5 - d_flap).clamp(0.0, 1.0);
                    if flap_cov > 1e-3 {
                        let crease_t = ((-diag) * inv_fold_diag).clamp(0.0, 1.0);
                        let flap_col = ColorRgb::new(0.99, 0.99, 1.0)
                            .lerp(ColorRgb::new(0.87, 0.88, 0.91), crease_t * 0.72);
                        col = col.lerp(flap_col, flap_cov);
                    }
                }

                col = card_border_tint(col, d_page, border_col, 0.45);
                out = blend_premul_over(out, pack_premul_argb(col, cov));
            }
            px[row_off + x] = out;
        }
    }
    IconBitmap::new(size, size, px)
}

/// The sheet, its corner folded, of a file of which nothing is known.
fn render_plain_sheet(size: u32) -> IconBitmap {
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];
    let cx = sf * 0.5;
    let cy = sf * 0.485;
    let sh_dy = sf * 0.032;
    let sh_spread = (sf * 0.095).max(2.2);
    let hairline = ColorRgb::new(0.81, 0.82, 0.86);
    let half_w = sf * 0.34;
    let half_h = sf * 0.42;
    let r = (sf * 0.058).max(1.3);
    let fold = sf * 0.21;
    let paper_top = ColorRgb::new(0.992, 0.993, 0.996);
    let paper_bot = ColorRgb::new(0.948, 0.950, 0.958);

    for y in 0..s {
        let fy = y as f32 + 0.5;
        let ly = fy - cy;
        let vt = ((ly + half_h) / (2.0 * half_h)).clamp(0.0, 1.0);
        let paper = paper_top.lerp(paper_bot, vt);
        for x in 0..s {
            let fx = x as f32 + 0.5;
            let lx = fx - cx;
            let diag = (lx - ly - (half_w + half_h - fold)) * std::f32::consts::FRAC_1_SQRT_2;
            let d_page = sdf_box(lx, ly, half_w, half_h, r).max(diag);
            let d_sh = sdf_box(lx, ly - sh_dy, half_w, half_h, r).max(
                (lx - (ly - sh_dy) - (half_w + half_h - fold)) * std::f32::consts::FRAC_1_SQRT_2,
            );

            let mut out = 0u32;
            let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.18);
            if sh_a > 1e-3 {
                out = pack_premul_argb(ColorRgb::BLACK, sh_a);
            }

            let cov = (0.5 - d_page).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let mut col = paper;
                // Soft cast shadow underneath the curled top-right dog-ear flap
                let fold_x = half_w - fold;
                let fold_y = -half_h + fold;
                let d_flap_box = sdf_box(
                    lx - (fold_x + fold * 0.5),
                    ly - (fold_y - fold * 0.5),
                    fold * 0.5,
                    fold * 0.5,
                    (fold * 0.16).max(0.8),
                );
                let d_flap = d_flap_box.max(diag);
                let flap_sh = soft_card_shadow_alpha(
                    sdf_box(
                        lx - (fold_x + fold * 0.5 - fold * 0.08),
                        ly - (fold_y - fold * 0.5 + fold * 0.14),
                        fold * 0.5,
                        fold * 0.5,
                        (fold * 0.16).max(0.8),
                    ),
                    (fold * 0.44).max(2.0),
                    0.20,
                );
                if flap_sh > 1e-3 && d_flap > 0.0 {
                    col = col.lerp(ColorRgb::BLACK, flap_sh);
                }

                // Realistic curled white dog-ear flap
                let flap_cov = (0.5 - d_flap).clamp(0.0, 1.0);
                if flap_cov > 1e-3 {
                    let crease_t = ((-diag) / (fold * std::f32::consts::FRAC_1_SQRT_2).max(1.0))
                        .clamp(0.0, 1.0);
                    let flap_col = ColorRgb::new(0.995, 0.996, 1.0)
                        .lerp(ColorRgb::new(0.86, 0.87, 0.90), crease_t * 0.68);
                    col = col.lerp(flap_col, flap_cov);
                }

                col = card_border_tint(col, d_page, hairline, 0.52);
                out = blend_premul_over(out, pack_premul_argb(col, cov));
            }
            px[y * s + x] = out;
        }
    }

    IconBitmap::new(size, size, px)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_file_has_the_icon_of_its_extension_and_the_system_gives_only_what_mako_lacks() {
        let of = FileIconVariant::from_kind_and_ext;
        // Whatever `FileKind` knows by its extension is drawn, or it would look unlike the rest.
        let known = "png jpg jpeg gif bmp webp ico tif tiff svg avif heic pdf doc docx odt rtf xls xlsx csv ppt \
                     pptx mp3 wav flac ogg aac m4a wma opus mp4 mkv avi mov wmv webm m4v rs toml json yaml yml ts \
                     tsx js jsx py c h cpp hpp cs go java kt swift html css scss xml sql sh ps1 bat cmd lua zig zip \
                     7z rar tar gz xz bz2 zst iso img dmg vhd vhdx msi appx msix com url txt md markdown log ini \
                     cfg conf env gitignore lock";
        for ext in known.split_whitespace() {
            let kind = FileKind::from_extension(false, ext);
            assert_ne!(kind, FileKind::Unknown, "{ext}");
            assert!(matches!(of(kind, ext), FileIconVariant::Drawn(_)), "{ext}");
            assert!(of(kind, ext).is_macos_styled(), "{ext}");
        }
        // Programs bring their own icon, and Mako's stands in until it is there.
        for ext in ["exe", "lnk"] {
            let variant = of(FileKind::from_extension(false, ext), ext);
            assert!(matches!(variant, FileIconVariant::Drawn(_)) && !variant.is_macos_styled(), "{ext}");
        }
        assert_eq!(of(FileKind::Unknown, "bin"), FileIconVariant::Generic);
        assert!(!FileIconVariant::Generic.is_macos_styled());
        // A disk is one whatever its name ends in.
        let disk = FileKind::Drive(DiskKind::Hard);
        assert_eq!(of(disk, "zip"), FileIconVariant::Drive(DiskKind::Hard));

        let mut atlas = MacIconAtlas::new();
        for (kind, ext) in [(FileKind::Video, "mp4"), (FileKind::Unknown, "bin"), (disk, "")] {
            for size in [16, 48] {
                let icon = atlas.file_icon(kind, ext, size);
                assert_eq!((icon.width, icon.height), (size, size));
                assert!(icon.bgra_premul.iter().any(|&px| px >> 24 > 0));
            }
        }
        assert_eq!(atlas.file_fallbacks.len(), 6);
    }

    #[test]
    fn thumbnail_framers_produce_framed_premul_bitmaps_for_images_and_pdfs() {
        let raw_photo = IconBitmap::new(64, 40, vec![0xFF_3060C0; 64 * 40]);
        let framed_img = frame_image_thumbnail(&raw_photo, 64);
        assert_eq!((framed_img.width, framed_img.height), (64, 64));
        // Transparent outer margin + opaque center showing photo content
        assert_eq!(framed_img.bgra_premul[0] >> 24, 0);
        assert_eq!(framed_img.bgra_premul[32 * 64 + 32] >> 24, 255);

        let raw_pdf = IconBitmap::new(48, 64, vec![0xFF_F5D030; 48 * 64]);
        let framed_pdf = frame_pdf_thumbnail(&raw_pdf, 64);
        assert_eq!((framed_pdf.width, framed_pdf.height), (64, 64));
        assert_eq!(framed_pdf.bgra_premul[0] >> 24, 0);
        assert_eq!(framed_pdf.bgra_premul[32 * 64 + 32] >> 24, 255);
        // Top-right corner is clipped by the dog-ear diagonal
        assert_eq!(framed_pdf.bgra_premul[8 * 64 + 54] >> 24, 0);
    }

    #[test]
    fn a_film_shows_its_frame_whole_between_two_rows_of_holes() {
        let raw = IconBitmap::new(256, 144, vec![0xFF_30C060; 256 * 144]);
        let mounted = frame_film_thumbnail(&raw, 128);
        assert_eq!((mounted.width, mounted.height), (128, 128));
        let at = |x: usize, y: usize| mounted.bgra_premul[y * 128 + x];
        assert_eq!(at(0, 0) >> 24, 0);
        let row: Vec<u32> = (0..128).map(|x| at(x, 62)).collect();
        let shown = row.iter().filter(|&&px| px == 0xFF_30C060).count();
        assert!((88..=96).contains(&shown), "{shown} pixels of the frame across");
        let dark = |px: &&u32| **px >> 24 == 255 && **px & 0xFF < 0x40;
        let column: Vec<u32> = (0..128).map(|y| at(13, y)).collect();
        let holes = column.windows(2).filter(|two| two[0] & 0xFF < 0x80 && two[1] & 0xFF >= 0x80).count();
        assert!(column.iter().filter(dark).count() > 8 && holes >= 3, "{holes} holes");

        // Upright, tiny, and next to nothing: always as large as asked, and always something.
        for (width, height, size) in [(144, 256, 128), (256, 144, 16), (2, 2, 48), (256, 2, 64)] {
            let raw = IconBitmap::new(width, height, vec![0xFF_30C060; (width * height) as usize]);
            let mounted = frame_film_thumbnail(&raw, size);
            assert_eq!((mounted.width, mounted.height), (size, size));
            assert!(mounted.bgra_premul.contains(&0xFF_30C060), "{width}x{height} at {size}");
        }
    }

    #[test]
    fn folder_icon_cache_distinguishes_dark_and_light_themes() {
        let mut atlas = MacIconAtlas::new();
        atlas.ensure_scale(1.0);
        let dark_theme = FinderTheme::from_mode(FinderThemeMode::Dark);
        let light_theme = FinderTheme::from_mode(FinderThemeMode::Light);
        let dark_pixels = atlas
            .folder_icon(SpecialFolderGlyph::Desktop, 48, &dark_theme)
            .bgra_premul
            .clone();
        let light_pixels = atlas
            .folder_icon(SpecialFolderGlyph::Desktop, 48, &light_theme)
            .bgra_premul
            .clone();
        assert_eq!(atlas.folders.len(), 2);
        assert_ne!(
            dark_pixels, light_pixels,
            "dark and light themes must cache distinct folder palettes"
        );
    }
}

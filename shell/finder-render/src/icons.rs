//! Procedural SDF macOS blue folder icons (with embossed system glyphs),
//! monochrome SF-style sidebar/toolbar vector glyphs, fallback document icons,
//! and the high-DPI Finder Dock app icon.

use std::collections::HashMap;

use finder_core::{FileKind, FinderTheme, FinderThemeMode, SidebarIconKind, SpecialFolderGlyph};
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
    Appearance,
}

/// Visual category for procedural macOS-style file icons inside `MacIconAtlas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileIconVariant {
    Drive,
    Pdf,
    Image,
    Audio,
    Video,
    DiskImage,
    Archive,
    Code,
    TextDoc,
    Spreadsheet,
    Application,
    Generic,
}

impl FileIconVariant {
    /// Classifies a file entry by its `FileKind` and lowercase extension.
    pub fn from_kind_and_ext(kind: FileKind, ext: &str) -> Self {
        match ext.to_ascii_lowercase().as_str() {
            "pdf" => return Self::Pdf,
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "ico" | "avif" | "heic" => {
                return Self::Image;
            }
            "mp3" | "wav" | "flac" | "ogg" | "aac" | "m4a" | "opus" => return Self::Audio,
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" => return Self::Video,
            "iso" | "img" | "dmg" | "vhd" | "vhdx" => return Self::DiskImage,
            "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "zst" => {
                return Self::Archive;
            }
            "rs" | "py" | "js" | "jsx" | "ts" | "tsx" | "html" | "css" | "scss" | "json"
            | "toml" | "yaml" | "yml" | "c" | "h" | "cpp" | "hpp" | "go" | "java" | "sh"
            | "ps1" => return Self::Code,
            "xls" | "xlsx" | "csv" | "ods" => return Self::Spreadsheet,
            "txt" | "md" | "markdown" | "doc" | "docx" | "rtf" | "odt" | "log" => {
                return Self::TextDoc;
            }
            _ => {}
        }
        match kind {
            FileKind::Drive => Self::Drive,
            FileKind::Pdf => Self::Pdf,
            FileKind::Image => Self::Image,
            FileKind::Audio => Self::Audio,
            FileKind::Video => Self::Video,
            FileKind::Archive => Self::Archive,
            FileKind::Code => Self::Code,
            FileKind::Document | FileKind::Text => Self::TextDoc,
            FileKind::Application => Self::Application,
            _ => Self::Generic,
        }
    }

    /// Returns `true` for common file types that should always render with Mako's
    /// macOS-style procedural SDF icons rather than being overwritten by Windows Shell icons.
    #[inline]
    pub const fn is_macos_styled(self) -> bool {
        matches!(
            self,
            Self::Drive
                | Self::Pdf
                | Self::Image
                | Self::Audio
                | Self::Video
                | Self::DiskImage
                | Self::Archive
                | Self::Code
                | Self::TextDoc
                | Self::Spreadsheet
        )
    }
}

/// Pre-rasterized icon & alpha-mask atlas rebuilt only when DPI scale changes.
pub struct MacIconAtlas {
    cached_scale_q: u16,
    folders: HashMap<(SpecialFolderGlyph, u32, FinderThemeMode), IconBitmap>,
    file_fallbacks: HashMap<(FileIconVariant, u32), IconBitmap>,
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
        let q = (dpi_scale.clamp(0.75, 4.0) * 100.0).round() as u16;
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
        let sz = size.clamp(14, 256);
        let key = (glyph, sz, theme.mode);
        if !self.folders.contains_key(&key) && self.folders.len() >= 128 {
            self.folders.clear();
        }
        self.folders
            .entry(key)
            .or_insert_with(|| render_macos_folder(glyph, sz, theme))
    }

    pub fn file_fallback_icon(&mut self, kind: FileKind, size: u32) -> &IconBitmap {
        self.file_icon(kind, "", size)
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
            .or_insert_with(|| render_file_type_icon(variant, sz))
    }

    pub fn sidebar_mask(&mut self, kind: SidebarIconKind, size: u32) -> &[u8] {
        let sz = size.clamp(8, 64);
        self.sidebar_masks
            .entry((kind, sz))
            .or_insert_with(|| render_sidebar_glyph(kind, sz))
    }

    pub fn toolbar_mask(&mut self, kind: ToolbarIconKind, size: u32) -> &[u8] {
        let sz = size.clamp(8, 64);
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

/// Bilinear-samples premultiplied BGRA pixels from `src` at normalized `(u, v)` in `0.0..=1.0`.
fn sample_premul_bilinear(src: &IconBitmap, u: f32, v: f32) -> (ColorRgb, f32) {
    let sw = src.width.max(1) as f32;
    let sh = src.height.max(1) as f32;
    let fx = (u.clamp(0.0, 1.0) * sw - 0.5).clamp(0.0, (sw - 1.0).max(0.0));
    let fy = (v.clamp(0.0, 1.0) * sh - 0.5).clamp(0.0, (sh - 1.0).max(0.0));
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(src.width.saturating_sub(1) as usize);
    let y1 = (y0 + 1).min(src.height.saturating_sub(1) as usize);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let w = src.width as usize;

    let unpack = |idx: usize| -> [f32; 4] {
        let p = src.bgra_premul.get(idx).copied().unwrap_or(0);
        [
            ((p >> 16) & 0xFF) as f32 / 255.0,
            ((p >> 8) & 0xFF) as f32 / 255.0,
            (p & 0xFF) as f32 / 255.0,
            ((p >> 24) & 0xFF) as f32 / 255.0,
        ]
    };

    let c00 = unpack(y0 * w + x0);
    let c10 = unpack(y0 * w + x1);
    let c01 = unpack(y1 * w + x0);
    let c11 = unpack(y1 * w + x1);

    let mut out = [0.0_f32; 4];
    for i in 0..4 {
        let top = c00[i] + (c10[i] - c00[i]) * tx;
        let bot = c01[i] + (c11[i] - c01[i]) * tx;
        out[i] = top + (bot - top) * ty;
    }
    let a = out[3].clamp(0.0, 1.0);
    if a <= 1e-4 {
        (ColorRgb::WHITE, 0.0)
    } else {
        (
            ColorRgb::new(
                (out[0] / a).clamp(0.0, 1.0),
                (out[1] / a).clamp(0.0, 1.0),
                (out[2] / a).clamp(0.0, 1.0),
            ),
            a,
        )
    }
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

    for y in 0..s {
        let fy = y as f32 + 0.5;
        let ly = fy - cy;
        let vt = ((ly + outer_hh) / (2.0 * outer_hh).max(1.0)).clamp(0.0, 1.0);
        let mat = mat_top.lerp(mat_bot, vt);
        for x in 0..s {
            let fx = x as f32 + 0.5;
            let lx = fx - cx;
            let d_outer = sdf_box(lx, ly, outer_hw, outer_hh, r_outer);
            let d_sh = sdf_box(lx, ly - sh_dy, outer_hw, outer_hh, r_outer);
            let mut out = 0u32;
            let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.20);
            if sh_a > 1e-3 {
                out = pack_premul_argb(ColorRgb::BLACK, sh_a);
            }

            let cov = (0.5 - d_outer).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let mut col = card_border_tint(mat, d_outer, border_col, 0.52);
                let d_inner = sdf_box(lx, ly, inner_hw, inner_hh, r_inner);
                let inner_cov = (0.5 - d_inner).clamp(0.0, 1.0);
                if inner_cov > 1e-3 {
                    let u = (lx + inner_hw) / (2.0 * inner_hw);
                    let v = (ly + inner_hh) / (2.0 * inner_hh);
                    let (sample_col, sample_a) = sample_premul_bilinear(raw, u, v);
                    // Composite transparent PNGs/WebPs over crisp white photo paper backing.
                    let img_col = ColorRgb::WHITE.lerp(sample_col, sample_a);
                    col = col.lerp(img_col, inner_cov);
                }
                out = blend_premul_over(out, pack_premul_argb(col, cov));
            }
            px[y * s + x] = out;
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

    for y in 0..s {
        let fy = y as f32 + 0.5;
        let ly = fy - cy;
        for x in 0..s {
            let fx = x as f32 + 0.5;
            let lx = fx - cx;

            let diag = (lx - ly - (half_w + half_h - fold)) * std::f32::consts::FRAC_1_SQRT_2;
            let d_page = sdf_box(lx, ly, half_w, half_h, r).max(diag);
            let d_sh = sdf_box(lx, ly - sh_dy, half_w, half_h, r).max(
                (lx - (ly - sh_dy) - (half_w + half_h - fold)) * std::f32::consts::FRAC_1_SQRT_2,
            );

            let mut out = 0u32;
            let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.20);
            if sh_a > 1e-3 {
                out = pack_premul_argb(ColorRgb::BLACK, sh_a);
            }

            let cov = (0.5 - d_page).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let u = ((lx + half_w) / page_w).clamp(0.0, 1.0);
                let v = ((ly + half_h) / page_h).clamp(0.0, 1.0);
                let (sample_col, sample_a) = sample_premul_bilinear(raw, u, v);
                let mut col = ColorRgb::WHITE.lerp(sample_col, sample_a);

                // Soft cast shadow underneath the curled top-right dog-ear flap.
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
                    (fold * 0.42).max(2.0),
                    0.24,
                );
                if flap_sh > 1e-3 && d_flap > 0.0 {
                    col = col.lerp(ColorRgb::BLACK, flap_sh);
                }

                // Curled white top-right dog-ear triangle with subtle crease gradient.
                let flap_cov = (0.5 - d_flap).clamp(0.0, 1.0);
                if flap_cov > 1e-3 {
                    let crease_t = ((-diag) / (fold * std::f32::consts::FRAC_1_SQRT_2).max(1.0))
                        .clamp(0.0, 1.0);
                    let flap_col = ColorRgb::new(0.99, 0.99, 1.0)
                        .lerp(ColorRgb::new(0.87, 0.88, 0.91), crease_t * 0.72);
                    col = col.lerp(flap_col, flap_cov);
                }

                col = card_border_tint(col, d_page, border_col, 0.45);
                out = blend_premul_over(out, pack_premul_argb(col, cov));
            }
            px[y * s + x] = out;
        }
    }
    IconBitmap::new(size, size, px)
}

/// Renders a crisp minimalist macOS Tahoe procedural SDF icon tailored to each `FileIconVariant`.
fn render_file_type_icon(variant: FileIconVariant, size: u32) -> IconBitmap {
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];
    let cx = sf * 0.5;
    let cy = sf * 0.485;
    let sh_dy = sf * 0.032;
    let sh_spread = (sf * 0.095).max(2.2);
    let hairline = ColorRgb::new(0.81, 0.82, 0.86);

    if variant == FileIconVariant::Drive {
        // Sleek silver/metallic macOS volume icon
        let top = ColorRgb::new(0.86, 0.88, 0.91);
        let bot = ColorRgb::new(0.58, 0.61, 0.67);
        for y in 0..s {
            let fy = y as f32 + 0.5;
            let vt = (fy / sf).clamp(0.0, 1.0);
            let col = top.lerp(bot, vt);
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let d = sdf_box(fx - cx, fy - sf * 0.52, sf * 0.40, sf * 0.29, sf * 0.10);
                let d_sh = sdf_box(
                    fx - cx,
                    fy - sf * 0.52 - sh_dy,
                    sf * 0.40,
                    sf * 0.29,
                    sf * 0.10,
                );
                let mut out = pack_premul_argb(
                    ColorRgb::BLACK,
                    soft_card_shadow_alpha(d_sh, sh_spread, 0.18),
                );
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let led =
                        ((fx - sf * 0.74).powi(2) + (fy - sf * 0.66).powi(2)).sqrt() - sf * 0.048;
                    let c = if led < 0.0 {
                        ColorRgb::new(0.20, 0.82, 0.42)
                    } else {
                        col
                    };
                    out = blend_premul_over(out, pack_premul_argb(c, cov));
                }
                px[y * s + x] = out;
            }
        }
        return IconBitmap::new(size, size, px);
    }

    if variant == FileIconVariant::Audio {
        // Minimalist macOS Tahoe Audio tile: crisp white squircle card + centered soft-gray beamed eighth note
        let hw = sf * 0.40;
        let hh = sf * 0.40;
        let r = (sf * 0.11).max(2.0);
        let tile_top = ColorRgb::new(0.985, 0.986, 0.990);
        let tile_bot = ColorRgb::new(0.945, 0.947, 0.955);
        let note_col = ColorRgb::new(0.76, 0.77, 0.80);

        for y in 0..s {
            let fy = y as f32 + 0.5;
            let ly = fy - cy;
            let vt = ((ly + hh) / (2.0 * hh)).clamp(0.0, 1.0);
            let bg = tile_top.lerp(tile_bot, vt);
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let lx = fx - cx;
                let d_card = sdf_box(lx, ly, hw, hh, r);
                let d_sh = sdf_box(lx, ly - sh_dy, hw, hh, r);
                let mut out = 0u32;
                let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.18);
                if sh_a > 1e-3 {
                    out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                }
                let cov = (0.5 - d_card).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let mut col = card_border_tint(bg, d_card, hairline, 0.55);
                    let nx = lx / hw;
                    let ny = ly / hh;
                    // Left & right slightly tilted oval noteheads
                    let h1x = (nx + 0.24) * 0.92 + (ny - 0.36) * 0.22;
                    let h1y = -(nx + 0.24) * 0.22 + (ny - 0.36) * 1.18;
                    let n1 = (h1x * h1x + h1y * h1y).sqrt() - 0.175;
                    let h2x = (nx - 0.24) * 0.92 + (ny - 0.24) * 0.22;
                    let h2y = -(nx - 0.24) * 0.22 + (ny - 0.24) * 1.18;
                    let n2 = (h2x * h2x + h2y * h2y).sqrt() - 0.175;
                    // Vertical stems + bold angled top beam
                    let s1 = sdf_segment(nx, ny, -0.10, 0.33, -0.10, -0.34) - 0.056;
                    let s2 = sdf_segment(nx, ny, 0.38, 0.21, 0.38, -0.46) - 0.056;
                    let b1 = sdf_segment(nx, ny, -0.10, -0.36, 0.38, -0.48) - 0.072;
                    let b2 = sdf_segment(nx, ny, -0.10, -0.27, 0.38, -0.39) - 0.062;
                    let d_note = n1.min(n2).min(s1).min(s2).min(b1).min(b2);
                    let note_cov = (0.5 - d_note * hw).clamp(0.0, 1.0);
                    if note_cov > 1e-3 {
                        col = col.lerp(note_col, note_cov);
                    }
                    out = blend_premul_over(out, pack_premul_argb(col, cov));
                }
                px[y * s + x] = out;
            }
        }
        return IconBitmap::new(size, size, px);
    }

    if variant == FileIconVariant::Image {
        // Minimalist macOS Tahoe white-matted photo fallback (replaced live when thumbnail loads)
        let frame_w = sf * 0.42;
        let frame_h = sf * 0.35;
        let frame_r = (sf * 0.085).max(1.8);
        let border = (sf * 0.055).clamp(1.3, 3.6);
        let mat_top = ColorRgb::new(0.995, 0.996, 1.0);
        let mat_bot = ColorRgb::new(0.952, 0.955, 0.966);
        let sky_top = ColorRgb::new(0.92, 0.93, 0.95);
        let sky_bot = ColorRgb::new(0.87, 0.88, 0.91);
        let mtn_far = ColorRgb::new(0.79, 0.80, 0.84);
        let mtn_near = ColorRgb::new(0.71, 0.73, 0.77);
        let sun_col = ColorRgb::new(0.99, 0.99, 1.0);
        for y in 0..s {
            let fy = y as f32 + 0.5;
            let ly = fy - cy;
            let vt = ((ly + frame_h) / (2.0 * frame_h)).clamp(0.0, 1.0);
            let mat = mat_top.lerp(mat_bot, vt);
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let lx = fx - cx;
                let d_outer = sdf_box(lx, ly, frame_w, frame_h, frame_r);
                let d_sh = sdf_box(lx, ly - sh_dy, frame_w, frame_h, frame_r);
                let mut out = 0u32;
                let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.18);
                if sh_a > 1e-3 {
                    out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                }
                let cov = (0.5 - d_outer).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let mut col = card_border_tint(mat, d_outer, hairline, 0.52);
                    let ihw = (frame_w - border).max(2.0);
                    let ihh = (frame_h - border).max(2.0);
                    let d_inner = sdf_box(lx, ly, ihw, ihh, (frame_r - border * 0.5).max(0.8));
                    let inner_cov = (0.5 - d_inner).clamp(0.0, 1.0);
                    if inner_cov > 1e-3 {
                        let nx = lx / ihw;
                        let ny = ly / ihh;
                        let t = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                        let mut inner = sky_top.lerp(sky_bot, t);
                        let d_sun = ((nx - 0.42).powi(2) + (ny + 0.36).powi(2)).sqrt() - 0.20;
                        if d_sun < 0.0 {
                            inner = sun_col;
                        }
                        if ny > 0.06 + (nx - 0.24).abs() * 0.92 {
                            inner = mtn_far;
                        }
                        if ny > -0.10 + (nx + 0.22).abs() * 1.12 {
                            inner = mtn_near;
                        }
                        col = col.lerp(inner, inner_cov);
                    }
                    out = blend_premul_over(out, pack_premul_argb(col, cov));
                }
                px[y * s + x] = out;
            }
        }
        return IconBitmap::new(size, size, px);
    }

    if variant == FileIconVariant::Video {
        // Minimalist macOS Tahoe Video tile: white rounded card with subtle sprockets & soft-gray play glyph
        let hw = sf * 0.41;
        let hh = sf * 0.35;
        let r = (sf * 0.10).max(1.8);
        let tile_top = ColorRgb::new(0.985, 0.986, 0.990);
        let tile_bot = ColorRgb::new(0.945, 0.947, 0.955);
        let sprocket = ColorRgb::new(0.84, 0.85, 0.88);
        let play_col = ColorRgb::new(0.73, 0.74, 0.78);
        for y in 0..s {
            let fy = y as f32 + 0.5;
            let ly = fy - cy;
            let vt = ((ly + hh) / (2.0 * hh)).clamp(0.0, 1.0);
            let bg = tile_top.lerp(tile_bot, vt);
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let lx = fx - cx;
                let d_card = sdf_box(lx, ly, hw, hh, r);
                let d_sh = sdf_box(lx, ly - sh_dy, hw, hh, r);
                let mut out = 0u32;
                let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.18);
                if sh_a > 1e-3 {
                    out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                }
                let cov = (0.5 - d_card).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let mut col = card_border_tint(bg, d_card, hairline, 0.55);
                    let nx = lx / hw;
                    let ny = ly / hh;
                    if nx.abs() > 0.74 && nx.abs() < 0.87 && ny.abs() < 0.78 {
                        let slot = ((ny * 2.4 + 2.4).fract() - 0.5).abs();
                        if slot < 0.24 {
                            col = sprocket;
                        }
                    } else {
                        let px_n = nx * 1.15;
                        let py_n = ny * 0.95;
                        if (-0.24..=0.34).contains(&px_n) && py_n.abs() <= (0.34 - px_n) * 0.72 {
                            col = play_col;
                        }
                    }
                    out = blend_premul_over(out, pack_premul_argb(col, cov));
                }
                px[y * s + x] = out;
            }
        }
        return IconBitmap::new(size, size, px);
    }

    if matches!(
        variant,
        FileIconVariant::TextDoc | FileIconVariant::Code | FileIconVariant::Spreadsheet
    ) {
        // Minimalist macOS Tahoe rounded white paper sheet (NO dog-ear, matching Image 3)
        let hw = sf * 0.35;
        let hh = sf * 0.42;
        let r = (sf * 0.08).max(1.8);
        let paper_top = ColorRgb::new(1.0, 1.0, 1.0);
        let paper_bot = ColorRgb::new(0.968, 0.970, 0.978);
        let text_dark = ColorRgb::new(0.46, 0.48, 0.52);
        let text_mid = ColorRgb::new(0.62, 0.64, 0.68);
        let code_kw = ColorRgb::new(0.45, 0.51, 0.82);
        let code_str = ColorRgb::new(0.32, 0.64, 0.62);
        let sheet_hdr = ColorRgb::new(0.84, 0.93, 0.87);
        let sheet_grid = ColorRgb::new(0.76, 0.80, 0.83);

        for y in 0..s {
            let fy = y as f32 + 0.5;
            let ly = fy - cy;
            let vt = ((ly + hh) / (2.0 * hh)).clamp(0.0, 1.0);
            let paper = paper_top.lerp(paper_bot, vt);
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let lx = fx - cx;
                let d_card = sdf_box(lx, ly, hw, hh, r);
                let d_sh = sdf_box(lx, ly - sh_dy, hw, hh, r);
                let mut out = 0u32;
                let sh_a = soft_card_shadow_alpha(d_sh, sh_spread, 0.18);
                if sh_a > 1e-3 {
                    out = pack_premul_argb(ColorRgb::BLACK, sh_a);
                }
                let cov = (0.5 - d_card).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let mut col = card_border_tint(paper, d_card, hairline, 0.55);
                    let nx = lx / hw;
                    let ny = ly / hh;
                    match variant {
                        FileIconVariant::TextDoc => {
                            // Crisp miniature paragraph blocks (matching Image 3)
                            let lines: &[(f32, f32, f32, bool)] = &[
                                (-0.74, -0.74, 0.42, true),
                                (-0.62, -0.74, 0.12, false),
                                (-0.46, -0.74, 0.68, false),
                                (-0.36, -0.74, 0.72, false),
                                (-0.26, -0.74, 0.54, false),
                                (-0.10, -0.74, 0.70, false),
                                (0.00, -0.74, 0.74, false),
                                (0.10, -0.74, 0.62, false),
                                (0.20, -0.74, 0.34, false),
                                (0.36, -0.74, 0.72, false),
                                (0.46, -0.74, 0.68, false),
                                (0.56, -0.74, 0.70, false),
                                (0.66, -0.74, 0.44, false),
                            ];
                            let line_h = (0.028_f32).max(1.0 / hh);
                            for &(ly_n, x0, x1, bold) in lines {
                                if (ny - ly_n).abs() <= line_h && nx >= x0 && nx <= x1 {
                                    // Subtle word-gap modulation for organic typeset realism
                                    let wave = (nx * 14.0 + ly_n * 23.0).sin() * 0.5 + 0.5;
                                    let ink = if bold { text_dark } else { text_mid };
                                    col = col.lerp(ink, 0.55 + 0.35 * wave);
                                    break;
                                }
                            }
                        }
                        FileIconVariant::Code => {
                            // Clean indented syntax-tinted micro-lines on pure white paper
                            let lines: &[(f32, f32, f32, u8)] = &[
                                (-0.68, -0.72, 0.16, 1),
                                (-0.54, -0.52, 0.48, 0),
                                (-0.42, -0.52, 0.62, 2),
                                (-0.30, -0.34, 0.50, 0),
                                (-0.18, -0.52, 0.22, 1),
                                (-0.02, -0.72, 0.32, 1),
                                (0.10, -0.52, 0.68, 0),
                                (0.22, -0.34, 0.56, 2),
                                (0.34, -0.34, 0.42, 0),
                                (0.46, -0.52, 0.26, 0),
                                (0.60, -0.72, -0.10, 1),
                            ];
                            let line_h = (0.032_f32).max(1.1 / hh);
                            for &(ly_n, x0, x1, tone) in lines {
                                if (ny - ly_n).abs() <= line_h && nx >= x0 && nx <= x1 {
                                    let ink = match tone {
                                        1 => code_kw,
                                        2 => code_str,
                                        _ => text_mid,
                                    };
                                    col = col.lerp(ink, 0.82);
                                    break;
                                }
                            }
                        }
                        FileIconVariant::Spreadsheet => {
                            // Minimalist white sheet with subtle tinted table header + cell grid
                            let gl = -0.74;
                            let gr = 0.74;
                            let gt = -0.66;
                            let gb = 0.66;
                            if nx >= gl && nx <= gr && ny >= gt && ny <= gb {
                                if ny < gt + 0.24 {
                                    col = sheet_hdr;
                                }
                                let bw = (0.025_f32).max(0.85 / hw);
                                let on_h = (ny - gt).abs() < bw
                                    || (ny - (gt + 0.24)).abs() < bw
                                    || (ny - (gt + 0.52)).abs() < bw
                                    || (ny - (gt + 0.80)).abs() < bw
                                    || (ny - (gt + 1.08)).abs() < bw
                                    || (ny - gb).abs() < bw;
                                let on_v = (nx - gl).abs() < bw
                                    || (nx + 0.24).abs() < bw
                                    || (nx - 0.24).abs() < bw
                                    || (nx - gr).abs() < bw;
                                if on_h || on_v {
                                    col = sheet_grid;
                                }
                            }
                        }
                        _ => {}
                    }
                    out = blend_premul_over(out, pack_premul_argb(col, cov));
                }
                px[y * s + x] = out;
            }
        }
        return IconBitmap::new(size, size, px);
    }

    // Authentic macOS curled dog-ear document base for DiskImage, Archive, Pdf fallback, Application, Generic
    let half_w = sf * 0.34;
    let half_h = sf * 0.42;
    let r = (sf * 0.058).max(1.3);
    let fold = sf * 0.21;
    let paper_top = ColorRgb::new(0.992, 0.993, 0.996);
    let paper_bot = ColorRgb::new(0.948, 0.950, 0.958);
    let stroke = (sf * 0.055).clamp(0.85, 2.0) / half_w.max(1.0);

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
                let nx = lx / half_w.max(1.0);
                let ny = ly / half_h.max(1.0);

                match variant {
                    FileIconVariant::DiskImage => {
                        // Exact macOS Tahoe Disk Image icon (Image 5: light-gray cartridge + downward arrow)
                        let drv_d = sdf_box(nx, ny - 0.08, 0.54, 0.44, 0.09);
                        let drv_cov = (0.5 - drv_d * half_w).clamp(0.0, 1.0);
                        if drv_cov > 1e-3 {
                            let body_t = ((ny + 0.36) / 0.88).clamp(0.0, 1.0);
                            let mut drv = ColorRgb::new(0.92, 0.925, 0.94)
                                .lerp(ColorRgb::new(0.85, 0.855, 0.875), body_t);
                            // Subtle vertical side bevels
                            if nx.abs() > 0.45 {
                                drv = drv.lerp(ColorRgb::new(0.76, 0.77, 0.80), 0.55);
                            }
                            // Metallic lower bezel strip + tiny white LED dot on bottom-right
                            if ny > 0.38 {
                                drv = ColorRgb::new(0.71, 0.72, 0.75);
                                let d_led =
                                    ((nx - 0.36).powi(2) + (ny - 0.45).powi(2)).sqrt() - 0.045;
                                if d_led < 0.0 {
                                    drv = ColorRgb::new(0.97, 0.98, 1.0);
                                }
                            }
                            // Centered downward arrow (`↓`) inside the cartridge
                            let shaft = sdf_box(nx, ny - 0.02, 0.10, 0.16, 0.03);
                            let head_y = ny - 0.12;
                            let head = if (0.0..=0.22).contains(&head_y) {
                                nx.abs() - (0.22 - head_y) * 1.15
                            } else {
                                1.0
                            };
                            let arrow_cov = (0.5 - shaft.min(head) * half_w).clamp(0.0, 1.0);
                            if arrow_cov > 1e-3 {
                                drv = drv.lerp(ColorRgb::new(0.66, 0.67, 0.70), arrow_cov);
                            }
                            col = col.lerp(drv, drv_cov);
                        }
                    }
                    FileIconVariant::Archive => {
                        // Minimalist silver-gray zipper track + metallic pull tab on white macOS sheet
                        if nx.abs() < 0.16 && ny > -0.78 && ny < 0.62 {
                            let tooth_row = ((ny * 7.5 + 7.5).floor() as i32) & 1;
                            let on_tooth = if tooth_row == 0 { nx < 0.02 } else { nx > -0.02 };
                            if on_tooth && ((ny * 7.5 + 7.5).fract()) < 0.58 {
                                col = ColorRgb::new(0.69, 0.70, 0.74);
                            }
                        }
                        let d_pull = sdf_box(nx, ny - 0.48, 0.21, 0.19, 0.08);
                        let pull_cov = (0.5 - d_pull * half_w).clamp(0.0, 1.0);
                        if pull_cov > 1e-3 {
                            let hole = sdf_box(nx, ny - 0.51, 0.08, 0.07, 0.03);
                            let pull_col = if hole < 0.0 {
                                paper
                            } else {
                                ColorRgb::new(0.62, 0.64, 0.68)
                            };
                            col = col.lerp(pull_col, pull_cov);
                        }
                    }
                    FileIconVariant::Pdf => {
                        // Clean macOS PDF fallback (replaced live when page-1 PDF thumbnail loads)
                        let line_c = ColorRgb::new(0.76, 0.78, 0.82);
                        for &(ly_n, x1) in &[(-0.42_f32, 0.18_f32), (-0.24, 0.56), (-0.08, 0.48)] {
                            if (ny - ly_n).abs() < 0.036 && nx > -0.60 && nx < x1 {
                                col = line_c;
                            }
                        }
                        // Compact understated crimson PDF pill accent near bottom
                        let d_pill = sdf_box(nx, ny - 0.44, 0.56, 0.19, 0.08);
                        let pill_cov = (0.5 - d_pill * half_w).clamp(0.0, 1.0);
                        if pill_cov > 1e-3 {
                            let mut pcol = ColorRgb::new(0.88, 0.27, 0.25);
                            // Crisp minimalist white bar motif inside badge
                            let d_bar = sdf_segment(nx, ny, -0.32, 0.44, 0.32, 0.44) - stroke * 0.9;
                            let b_cov = (0.5 - d_bar * half_w).clamp(0.0, 1.0);
                            pcol = pcol.lerp(ColorRgb::WHITE, b_cov * 0.92);
                            col = col.lerp(pcol, pill_cov);
                        }
                    }
                    _ => {}
                }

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
                ToolbarIconKind::Appearance => {
                    let circle = (nx * nx + ny * ny).sqrt() - 0.66;
                    (circle.abs() - stroke * 0.8).min(circle.max(nx))
                }
                ToolbarIconKind::CloseSmall => {
                    sdf_segment(nx, ny, -0.44, -0.44, 0.44, 0.44)
                        .min(sdf_segment(nx, ny, 0.44, -0.44, -0.44, 0.44))
                        - stroke * 1.1
                }
                ToolbarIconKind::PlusSmall => {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn procedural_file_icons_render_distinct_bitmaps_for_common_extensions() {
        let mut atlas = MacIconAtlas::new();
        let exts = [
            (FileKind::Pdf, "pdf", FileIconVariant::Pdf),
            (FileKind::Image, "png", FileIconVariant::Image),
            (FileKind::Audio, "mp3", FileIconVariant::Audio),
            (FileKind::Video, "mp4", FileIconVariant::Video),
            (FileKind::Archive, "img", FileIconVariant::DiskImage),
            (FileKind::Archive, "zip", FileIconVariant::Archive),
            (FileKind::Code, "rs", FileIconVariant::Code),
            (FileKind::Text, "md", FileIconVariant::TextDoc),
            (FileKind::Document, "xlsx", FileIconVariant::Spreadsheet),
            (FileKind::Unknown, "bin", FileIconVariant::Generic),
        ];

        let mut samples = Vec::new();
        for (kind, ext, expected) in exts {
            assert_eq!(FileIconVariant::from_kind_and_ext(kind, ext), expected);
            let bmp16 = atlas.file_icon(kind, ext, 16);
            assert_eq!((bmp16.width, bmp16.height), (16, 16));
            assert!(bmp16.bgra_premul.iter().any(|&p| (p >> 24) > 0));

            let bmp48 = atlas.file_icon(kind, ext, 48);
            assert_eq!((bmp48.width, bmp48.height), (48, 48));
            assert!(bmp48.bgra_premul.iter().any(|&p| (p >> 24) > 0));
            samples.push((ext, bmp48.bgra_premul.clone()));
        }

        assert!(FileIconVariant::Pdf.is_macos_styled());
        assert!(FileIconVariant::Image.is_macos_styled());
        assert!(FileIconVariant::Archive.is_macos_styled());
        assert!(!FileIconVariant::Application.is_macos_styled());
        assert!(!FileIconVariant::Generic.is_macos_styled());

        // Verify each category renders a visually distinct icon
        for i in 0..samples.len() {
            for j in (i + 1)..samples.len() {
                assert_ne!(
                    samples[i].1, samples[j].1,
                    "icons for {} and {} should be distinct",
                    samples[i].0, samples[j].0
                );
            }
        }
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

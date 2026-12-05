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

/// Visual category for procedural macOS-style file icons inside `MacIconAtlas`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileIconVariant {
    Drive,
    Pdf,
    Image,
    Audio,
    Video,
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
            "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "zst" | "iso" => {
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
    folders: HashMap<(SpecialFolderGlyph, u32), IconBitmap>,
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
        let sz = size.clamp(14, 128);
        self.folders
            .entry((glyph, sz))
            .or_insert_with(|| render_macos_folder(glyph, sz, theme))
    }

    pub fn file_fallback_icon(&mut self, kind: FileKind, size: u32) -> &IconBitmap {
        self.file_icon(kind, "", size)
    }

    pub fn file_icon(&mut self, kind: FileKind, ext: &str, size: u32) -> &IconBitmap {
        let variant = FileIconVariant::from_kind_and_ext(kind, ext);
        let sz = size.clamp(14, 128);
        self.file_fallbacks
            .entry((variant, sz))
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

/// Renders a crisp macOS-style procedural SDF icon tailored to each common `FileIconVariant`.
fn render_file_type_icon(variant: FileIconVariant, size: u32) -> IconBitmap {
    let s = size as usize;
    let sf = size as f32;
    let mut px = vec![0u32; s * s];

    if variant == FileIconVariant::Drive {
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
                    let led =
                        ((fx - sf * 0.74).powi(2) + (fy - sf * 0.68).powi(2)).sqrt() - sf * 0.05;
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

    if variant == FileIconVariant::Image {
        // macOS photo frame with sky gradient, mountain peaks, and sun
        let frame_w = sf * 0.42;
        let frame_h = sf * 0.36;
        let frame_r = (sf * 0.08).max(1.5);
        let border = (sf * 0.06).max(1.2);
        let sky_top = ColorRgb::new(0.26, 0.68, 0.98);
        let sky_bot = ColorRgb::new(0.62, 0.88, 1.0);
        let mtn_far = ColorRgb::new(0.18, 0.44, 0.68);
        let mtn_near = ColorRgb::new(0.12, 0.32, 0.52);
        let sun_col = ColorRgb::new(1.0, 0.88, 0.34);
        let mat_col = ColorRgb::new(0.95, 0.96, 0.98);
        for y in 0..s {
            let fy = y as f32 + 0.5;
            let ly = fy - sf * 0.5;
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let lx = fx - sf * 0.5;
                let d_outer = sdf_box(lx, ly, frame_w, frame_h, frame_r);
                let cov = (0.5 - d_outer).clamp(0.0, 1.0);
                if cov <= 1e-3 {
                    continue;
                }
                let d_inner = sdf_box(
                    lx,
                    ly + border * 0.15,
                    (frame_w - border).max(1.0),
                    (frame_h - border).max(1.0),
                    (frame_r * 0.45).max(0.8),
                );
                let mut col = mat_col;
                if d_inner < 0.0 {
                    let nx = lx / (frame_w - border).max(1.0);
                    let ny = (ly + border * 0.15) / (frame_h - border).max(1.0);
                    let t = ((ny + 1.0) * 0.5).clamp(0.0, 1.0);
                    col = sky_top.lerp(sky_bot, t);
                    // Sun circle top-right
                    let d_sun = ((nx - 0.42).powi(2) + (ny + 0.36).powi(2)).sqrt() - 0.22;
                    if d_sun < 0.0 {
                        col = sun_col;
                    }
                    // Far mountain peak right-of-center
                    let far_y = 0.05 + (nx - 0.24).abs() * 0.95;
                    if ny > far_y {
                        col = mtn_far;
                    }
                    // Near mountain peak left-of-center
                    let near_y = -0.10 + (nx + 0.22).abs() * 1.15;
                    if ny > near_y {
                        col = mtn_near;
                    }
                }
                px[y * s + x] = pack_premul_argb(col, cov);
            }
        }
        return IconBitmap::new(size, size, px);
    }

    if variant == FileIconVariant::Video {
        // Dark cinema filmstrip frame with sprocket holes & warm play button
        let w = sf * 0.42;
        let h = sf * 0.35;
        let r = (sf * 0.08).max(1.5);
        let bg_top = ColorRgb::new(0.20, 0.22, 0.28);
        let bg_bot = ColorRgb::new(0.11, 0.12, 0.17);
        let sprocket = ColorRgb::new(0.76, 0.80, 0.86);
        let play_col = ColorRgb::new(0.98, 0.60, 0.18);
        for y in 0..s {
            let fy = y as f32 + 0.5;
            let ly = fy - sf * 0.5;
            let vt = ((ly + h) / (2.0 * h)).clamp(0.0, 1.0);
            let bg = bg_top.lerp(bg_bot, vt);
            for x in 0..s {
                let fx = x as f32 + 0.5;
                let lx = fx - sf * 0.5;
                let d = sdf_box(lx, ly, w, h, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov <= 1e-3 {
                    continue;
                }
                let nx = lx / w.max(1.0);
                let ny = ly / h.max(1.0);
                let mut col = bg;
                // Left & right filmstrip sprocket holes
                if nx.abs() > 0.72 && nx.abs() < 0.88 {
                    let slot = ((ny * 2.5 + 2.5).fract() - 0.5).abs();
                    if slot < 0.24 && ny.abs() < 0.82 {
                        col = sprocket;
                    }
                } else {
                    // Centered play triangle
                    let px_n = nx * 1.15;
                    let py_n = ny * 0.95;
                    if (-0.26..=0.36).contains(&px_n) && py_n.abs() <= (0.36 - px_n) * 0.72 {
                        col = play_col;
                    }
                }
                px[y * s + x] = pack_premul_argb(col, cov);
            }
        }
        return IconBitmap::new(size, size, px);
    }

    // Folded-corner macOS document sheet base for PDF, Audio, Archive, Code, TextDoc, Spreadsheet, Application, Generic
    let (paper_top, paper_bot, fold_col, accent) = match variant {
        FileIconVariant::Pdf => (
            ColorRgb::new(0.98, 0.97, 0.97),
            ColorRgb::new(0.89, 0.86, 0.87),
            ColorRgb::new(0.76, 0.73, 0.75),
            ColorRgb::new(0.91, 0.24, 0.22),
        ),
        FileIconVariant::Audio => (
            ColorRgb::new(0.98, 0.96, 0.98),
            ColorRgb::new(0.88, 0.84, 0.89),
            ColorRgb::new(0.76, 0.72, 0.78),
            ColorRgb::new(0.94, 0.28, 0.56),
        ),
        FileIconVariant::Archive => (
            ColorRgb::new(0.96, 0.92, 0.83),
            ColorRgb::new(0.84, 0.75, 0.59),
            ColorRgb::new(0.72, 0.62, 0.45),
            ColorRgb::new(0.46, 0.38, 0.26),
        ),
        FileIconVariant::Code => (
            ColorRgb::new(0.16, 0.18, 0.24),
            ColorRgb::new(0.11, 0.13, 0.18),
            ColorRgb::new(0.28, 0.31, 0.40),
            ColorRgb::new(0.56, 0.48, 0.98),
        ),
        FileIconVariant::TextDoc => (
            ColorRgb::new(0.97, 0.98, 1.0),
            ColorRgb::new(0.86, 0.88, 0.92),
            ColorRgb::new(0.73, 0.76, 0.82),
            ColorRgb::new(0.22, 0.54, 0.94),
        ),
        FileIconVariant::Spreadsheet => (
            ColorRgb::new(0.96, 0.99, 0.97),
            ColorRgb::new(0.85, 0.91, 0.87),
            ColorRgb::new(0.71, 0.80, 0.74),
            ColorRgb::new(0.15, 0.68, 0.38),
        ),
        FileIconVariant::Application => (
            ColorRgb::new(0.96, 0.97, 0.99),
            ColorRgb::new(0.84, 0.86, 0.90),
            ColorRgb::new(0.72, 0.75, 0.81),
            ColorRgb::new(0.22, 0.56, 0.96),
        ),
        _ => (
            ColorRgb::new(0.96, 0.97, 0.99),
            ColorRgb::new(0.84, 0.86, 0.90),
            ColorRgb::new(0.72, 0.75, 0.81),
            ColorRgb::new(0.62, 0.65, 0.72),
        ),
    };

    let half_w = sf * 0.34;
    let half_h = sf * 0.43;
    let r = (sf * 0.07).max(1.2);
    let fold = sf * 0.20;
    let stroke = (sf * 0.055).clamp(0.9, 2.2) / half_w.max(1.0);

    for y in 0..s {
        let fy = y as f32 + 0.5;
        let vt = ((fy - sf * 0.07) / (sf * 0.86)).clamp(0.0, 1.0);
        let paper = paper_top.lerp(paper_bot, vt);
        for x in 0..s {
            let fx = x as f32 + 0.5;
            let lx = fx - sf * 0.5;
            let ly = fy - sf * 0.5;
            // Cut top-right dog-ear corner
            let diag = (lx + (-ly) - (half_w + half_h - fold)) * std::f32::consts::FRAC_1_SQRT_2;
            let d = sdf_box(lx, ly, half_w, half_h, r).max(diag);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 1e-3 {
                continue;
            }
            let mut col = paper;
            if lx > half_w - fold && ly < -half_h + fold {
                col = fold_col;
            } else {
                let nx = lx / half_w.max(1.0);
                let ny = ly / half_h.max(1.0);
                match variant {
                    FileIconVariant::Pdf => {
                        // Bold crimson PDF ribbon near bottom + stylized paper crease/emblem above
                        if ny > 0.34 && ny < 0.78 && nx.abs() < 0.84 {
                            col = accent;
                            // Subtle white horizontal bar motif inside ribbon
                            if ny > 0.50 && ny < 0.62 && nx.abs() < 0.54 {
                                col = ColorRgb::WHITE;
                            }
                        } else if ny > -0.45 && ny < 0.22 {
                            let d_loop = sdf_segment(nx, ny, -0.34, 0.14, 0.0, -0.38)
                                .min(sdf_segment(nx, ny, 0.0, -0.38, 0.34, 0.14))
                                .min(sdf_segment(nx, ny, -0.34, 0.14, 0.34, 0.14))
                                - stroke * 1.15;
                            let em_cov = (0.5 - d_loop * half_w).clamp(0.0, 1.0);
                            if em_cov > 1e-3 {
                                col = col.lerp(accent, em_cov);
                            }
                        }
                    }
                    FileIconVariant::Audio => {
                        // Magenta circular badge + white beamed eighth-note glyph
                        let d_badge = (nx * nx + (ny - 0.08).powi(2)).sqrt() - 0.58;
                        let badge_cov = (0.5 - d_badge * half_w).clamp(0.0, 1.0);
                        if badge_cov > 1e-3 {
                            col = col.lerp(accent, badge_cov);
                            let n1 = ((nx + 0.18).powi(2) + (ny - 0.30).powi(2)).sqrt() - 0.13;
                            let n2 = ((nx - 0.18).powi(2) + (ny - 0.22).powi(2)).sqrt() - 0.13;
                            let s1 = sdf_segment(nx, ny, -0.07, 0.28, -0.07, -0.18) - stroke * 0.9;
                            let s2 = sdf_segment(nx, ny, 0.29, 0.20, 0.29, -0.26) - stroke * 0.9;
                            let bar = sdf_segment(nx, ny, -0.07, -0.18, 0.29, -0.26) - stroke * 1.15;
                            let d_note = n1.min(n2).min(s1).min(s2).min(bar);
                            let note_cov = (0.5 - d_note * half_w).clamp(0.0, 1.0);
                            if note_cov > 1e-3 {
                                col = col.lerp(ColorRgb::WHITE, note_cov * badge_cov);
                            }
                        }
                    }
                    FileIconVariant::Archive => {
                        // Central metallic zipper track + pull tab
                        if nx.abs() < 0.18 && ny > -0.78 && ny < 0.68 {
                            let tooth_row = ((ny * 7.0 + 7.0).floor() as i32) & 1;
                            let on_tooth = if tooth_row == 0 { nx < 0.02 } else { nx > -0.02 };
                            if on_tooth && ((ny * 7.0 + 7.0).fract()) < 0.62 {
                                col = accent;
                            }
                        }
                        let d_pull = sdf_box(nx, ny - 0.48, 0.22, 0.20, 0.08);
                        let pull_cov = (0.5 - d_pull * half_w).clamp(0.0, 1.0);
                        if pull_cov > 1e-3 {
                            col = col.lerp(ColorRgb::new(0.66, 0.68, 0.72), pull_cov);
                        }
                    }
                    FileIconVariant::Code => {
                        // Crisp `< / >` code glyph + subtle accent bar
                        let lt = sdf_segment(nx, ny, -0.22, -0.20, -0.52, 0.04)
                            .min(sdf_segment(nx, ny, -0.52, 0.04, -0.22, 0.28))
                            - stroke * 1.05;
                        let gt = sdf_segment(nx, ny, 0.22, -0.20, 0.52, 0.04)
                            .min(sdf_segment(nx, ny, 0.52, 0.04, 0.22, 0.28))
                            - stroke * 1.05;
                        let slash = sdf_segment(nx, ny, 0.08, -0.26, -0.08, 0.34) - stroke * 0.95;
                        let g_cov = (0.5 - lt.min(gt).min(slash) * half_w).clamp(0.0, 1.0);
                        if g_cov > 1e-3 {
                            let tint = if slash < lt.min(gt) {
                                ColorRgb::new(0.36, 0.86, 0.98)
                            } else {
                                accent
                            };
                            col = col.lerp(tint, g_cov);
                        } else if ny > 0.54 && ny < 0.68 && nx.abs() < 0.56 {
                            col = accent.lerp(ColorRgb::WHITE, 0.25);
                        }
                    }
                    FileIconVariant::TextDoc => {
                        // Clean blue header rule + ruled document lines
                        let line_col = ColorRgb::new(0.56, 0.60, 0.68);
                        if ny > -0.52 && ny < -0.36 && nx > -0.62 && nx < 0.24 {
                            col = accent;
                        } else {
                            for &(ly_line, x_end) in &[
                                (-0.14_f32, 0.62_f32),
                                (0.08, 0.62),
                                (0.30, 0.52),
                                (0.52, 0.30),
                            ] {
                                if (ny - ly_line).abs() < 0.055 && nx > -0.62 && nx < x_end {
                                    col = line_col;
                                    break;
                                }
                            }
                        }
                    }
                    FileIconVariant::Spreadsheet => {
                        // Emerald green header row + crisp 3x3 spreadsheet cell grid
                        let grid_l = -0.66;
                        let grid_r = 0.66;
                        let grid_t = -0.32;
                        let grid_b = 0.64;
                        if nx >= grid_l && nx <= grid_r && ny >= grid_t && ny <= grid_b {
                            if ny < grid_t + 0.22 {
                                col = accent;
                            } else {
                                let border_w = 0.045;
                                let on_h = (ny - grid_t).abs() < border_w
                                    || (ny - (grid_t + 0.22)).abs() < border_w
                                    || (ny - (grid_t + 0.56)).abs() < border_w
                                    || (ny - grid_b).abs() < border_w;
                                let on_v = (nx - grid_l).abs() < border_w
                                    || (nx + 0.22).abs() < border_w
                                    || (nx - 0.22).abs() < border_w
                                    || (nx - grid_r).abs() < border_w;
                                if on_h || on_v {
                                    col = accent.lerp(ColorRgb::new(0.42, 0.56, 0.46), 0.35);
                                }
                            }
                        }
                    }
                    _ => {
                        // Preserve existing fallback bar for unknown/application files
                        if ly > half_h * 0.30 && ly < half_h * 0.72 && lx.abs() < half_w * 0.76 {
                            col = accent;
                        }
                    }
                }
            }
            px[y * s + x] = pack_premul_argb(col, cov);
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
}

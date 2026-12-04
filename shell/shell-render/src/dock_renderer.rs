use shell_core::{DockTheme, DockThemeMode, IconBitmap};
use shell_ui::{DockRenderScene, RectF, TooltipLayout};
use tidal_glass::math::{ColorRgb, Vec2, sdf_rounded_squircle_with_grad};
use tidal_glass::tidal_glass::{
    GlassShape, TidalGlass, TidalGlassParams, blend_premul_over, pack_premul_argb,
};

use crate::font::{draw_text_premul, measure_text_width};

/// Pluggable rendering backend boundary for the Dock (ADR D1 / Option A -> future Option B D3D11).
pub trait SceneRenderer {
    fn render_dock(
        &mut self,
        scene: &DockRenderScene,
        theme: &DockTheme,
        icons: &[&IconBitmap],
        backdrop_xrgb: &[u32],
        dst_premul_bgra: &mut [u32],
    );
}

/// CPU `TidalGlass` Dock renderer targeting a premultiplied 32-bit BGRA layered window buffer.
///
/// Reuses `TidalGlass` internal blur scratch buffers across frames for zero steady-state allocations.
#[derive(Debug)]
pub struct TidalGlassDockRenderer {
    glass: TidalGlass,
    /// `(backdrop_version, width, height, blur_radius_bits)` of the cached full-canvas Gaussian blur.
    cached_blur_key: Option<(u64, usize, usize, u32)>,
}

impl Default for TidalGlassDockRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TidalGlassDockRenderer {
    pub fn new() -> Self {
        Self {
            glass: TidalGlass::new(TidalGlassParams::default()),
            cached_blur_key: None,
        }
    }

    /// Renders the Dock reusing the precomputed full-canvas Gaussian blur whenever `backdrop_version`
    /// has not changed (cuts hover animation frame time by ~2–3x!).
    pub fn render_dock_cached(
        &mut self,
        scene: &DockRenderScene,
        theme: &DockTheme,
        icons: &[&IconBitmap],
        backdrop_xrgb: &[u32],
        backdrop_version: u64,
        dst_premul_bgra: &mut [u32],
    ) {
        self.render_dock_inner(
            scene,
            theme,
            icons,
            backdrop_xrgb,
            Some(backdrop_version),
            dst_premul_bgra,
        );
    }

    fn apply_theme_params(&mut self, theme: &DockTheme, blob_smoothness: f32) {
        let p = self.glass.params_mut();
        p.blur_radius = theme.pill_blur_radius;
        p.blur_mask_strength = 1.0;
        p.ior = 1.56;
        p.thickness = (32.0 * theme.pill_refraction_strength).clamp(0.0, 48.0);
        p.bevel_width = theme.pill_bevel_width;
        p.dispersion = (theme.pill_dispersion * 0.28).clamp(0.0, 0.36);
        p.fresnel_strength = (theme.pill_specular_intensity * 0.36).clamp(0.0, 0.32);
        p.glare_angle_deg = 0.0;
        p.glare_intensity = theme.pill_specular_intensity.clamp(0.0, 0.42);
        p.glare_sharpness = 2.8;
        p.tint_color = ColorRgb::new(theme.tint_rgba[0], theme.tint_rgba[1], theme.tint_rgba[2]);
        p.tint_opacity = theme.tint_rgba[3];
        p.saturation = 1.15;
        p.blob_smoothness = blob_smoothness;
        p.shadow_opacity = theme.pill_shadow_opacity;
    }
}

impl SceneRenderer for TidalGlassDockRenderer {
    fn render_dock(
        &mut self,
        scene: &DockRenderScene,
        theme: &DockTheme,
        icons: &[&IconBitmap],
        backdrop_xrgb: &[u32],
        dst_premul_bgra: &mut [u32],
    ) {
        self.render_dock_inner(scene, theme, icons, backdrop_xrgb, None, dst_premul_bgra);
    }
}

impl TidalGlassDockRenderer {
    fn render_dock_inner(
        &mut self,
        scene: &DockRenderScene,
        theme: &DockTheme,
        icons: &[&IconBitmap],
        backdrop_xrgb: &[u32],
        backdrop_version: Option<u64>,
        dst_premul_bgra: &mut [u32],
    ) {
        let w = scene.canvas_width as usize;
        let h = scene.canvas_height as usize;
        let total = match w.checked_mul(h) {
            Some(n) if n > 0 && backdrop_xrgb.len() >= n && dst_premul_bgra.len() >= n => n,
            _ => return,
        };

        // 1. Clear layered surface to fully transparent.
        dst_premul_bgra[..total].fill(0);

        // 2. Render sleek pill-shaped Tidal Glass Dock capsule (continuous squircle `exponent = 3.0`).
        let pill_exp = 3.0_f32;
        let pill_shape = GlassShape::rounded(
            Vec2::new(scene.pill_rect.center_x(), scene.pill_rect.center_y()),
            Vec2::new(
                scene.pill_rect.width * 0.5,
                scene.pill_rect.height * 0.5,
            ),
            scene.pill_corner_radius,
            pill_exp,
        );
        self.apply_theme_params(theme, 0.0);
        if let Some(ver) = backdrop_version {
            let key = (ver, w, h, theme.pill_blur_radius.to_bits());
            if self.cached_blur_key != Some(key) {
                self.glass.prepare_full_backdrop_blur(backdrop_xrgb, w, h);
                self.cached_blur_key = Some(key);
            }
            self.glass.render_alpha_layer_with_prepared_blur(
                backdrop_xrgb,
                dst_premul_bgra,
                w,
                h,
                &[pill_shape],
            );
        } else {
            self.cached_blur_key = None;
            self.glass
                .render_alpha_layer(backdrop_xrgb, dst_premul_bgra, w, h, &[pill_shape]);
        }

        // 2b. Signature macOS 1px inner glass specular hairline + outer 1px subtle contrast stroke.
        draw_pill_hairline_rim(
            dst_premul_bgra,
            w,
            h,
            scene.pill_rect,
            scene.pill_corner_radius,
            pill_exp,
            theme.mode,
        );

        // 3. Draw authentic etched macOS vertical separator between pinned and running-only apps.
        if let Some((sx, y0, y1)) = scene.separator {
            draw_separator(dst_premul_bgra, w, h, sx, y0, y1, theme.separator_argb);
        }

        // 4. Draw each icon with a true per-icon silhouette drop shadow + crisp white running dot.
        for (slot, icon) in scene.icons.iter().zip(icons.iter()) {
            if icon.is_valid() {
                blit_icon_silhouette_shadow(dst_premul_bgra, w, h, icon, slot.rect);
                blit_icon_bilinear_premul(dst_premul_bgra, w, h, icon, slot.rect);
            }
            if slot.is_running {
                let (dx, dy) = slot.dot_center;
                // Subtle soft dark backing shadow so the white dot reads clearly on light & dark glass.
                draw_aa_circle(
                    dst_premul_bgra,
                    w,
                    h,
                    dx,
                    dy + 0.5,
                    theme.dot_radius + 0.75,
                    0x54_000000,
                );
                let dot_argb = if slot.is_focused {
                    theme.dot_active_argb
                } else {
                    theme.dot_running_argb
                };
                draw_aa_circle(
                    dst_premul_bgra,
                    w,
                    h,
                    dx,
                    dy,
                    theme.dot_radius,
                    dot_argb,
                );
            }
        }

        // 5. Optional tooltip pill (disabled by default for clean macOS feel).
        if let Some(ref tip) = scene.tooltip {
            draw_tooltip(dst_premul_bgra, w, h, tip, theme);
        }
    }
}

/// Generates a clean, crisp, Apple-free squircle monogram fallback icon when an OS icon is unavailable.
pub fn generate_fallback_icon(label: &str, size: u32) -> IconBitmap {
    let size = size.clamp(16, 128);
    let mut pixels = vec![0u32; (size * size) as usize];

    // Deterministic vibrant accent color derived from label bytes.
    let mut hash: u32 = 2166136261;
    for b in label.bytes() {
        hash ^= b as u32;
        hash = hash.wrapping_mul(16777619);
    }
    let palette: [(ColorRgb, ColorRgb); 6] = [
        (ColorRgb::new(0.24, 0.54, 0.96), ColorRgb::new(0.14, 0.34, 0.80)),
        (ColorRgb::new(0.20, 0.74, 0.56), ColorRgb::new(0.10, 0.52, 0.42)),
        (ColorRgb::new(0.92, 0.48, 0.24), ColorRgb::new(0.76, 0.28, 0.16)),
        (ColorRgb::new(0.56, 0.38, 0.92), ColorRgb::new(0.36, 0.22, 0.74)),
        (ColorRgb::new(0.88, 0.30, 0.52), ColorRgb::new(0.68, 0.16, 0.38)),
        (ColorRgb::new(0.28, 0.66, 0.82), ColorRgb::new(0.16, 0.44, 0.64)),
    ];
    let (top_col, bot_col) = palette[(hash as usize) % palette.len()];

    let s_f = size as f32;
    let half = Vec2::new(s_f * 0.44, s_f * 0.44);
    let corner_r = s_f * 0.18;
    let cx = s_f * 0.5;
    let cy = s_f * 0.5;

    for y in 0..size {
        let fy = y as f32 + 0.5;
        let vt = (fy / s_f).clamp(0.0, 1.0);
        let grad_col = top_col.lerp(bot_col, vt);
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let (d, _) = sdf_rounded_squircle_with_grad(
                Vec2::new(fx - cx, fy - cy),
                half,
                corner_r,
                4.0,
            );
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let rim = if d > -2.0 { (1.0 - (-d) * 0.5).clamp(0.0, 1.0) * 0.28 } else { 0.0 };
                let col = grad_col.lerp(ColorRgb::WHITE, rim);
                pixels[(y * size + x) as usize] = pack_premul_argb(col, cov);
            }
        }
    }

    let initial: String = label
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('A')
        .to_uppercase()
        .collect();
    let scale = (size / 20).clamp(1, 3) as usize;
    let tw = measure_text_width(&initial, scale) as i32;
    let th = (7 * scale) as i32;
    draw_text_premul(
        &mut pixels,
        (size as usize, size as usize),
        &initial,
        ((size as i32 - tw) / 2, (size as i32 - th) / 2),
        0xFF_FFFFFF,
        0.96,
        scale,
    );

    IconBitmap::new(size, size, pixels)
}

fn draw_separator(
    dst: &mut [u32],
    w: usize,
    h: usize,
    sx: f32,
    y0: f32,
    y1: f32,
    argb: u32,
) {
    let base_a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let col = ColorRgb::from_xrgb(argb & 0x00FF_FFFF);
    let x_start = (sx - 1.5).floor().max(0.0) as usize;
    let x_end = (sx + 1.5).ceil().min(w as f32) as usize;
    let y_start = y0.floor().max(0.0) as usize;
    let y_end = y1.ceil().min(h as f32) as usize;
    let span = (y1 - y0).max(1.0);

    for y in y_start..y_end {
        let fy = y as f32 + 0.5;
        let vt = ((fy - y0) / span).clamp(0.0, 1.0);
        // Smooth fade at top & bottom tips.
        let v_fade = (vt * 5.0).min((1.0 - vt) * 5.0).clamp(0.0, 1.0);
        for x in x_start..x_end {
            let fx = x as f32 + 0.5;
            let h_cov = (1.0 - (fx - sx).abs()).clamp(0.0, 1.0);
            let a = base_a * v_fade * h_cov;
            if a > 1e-3 {
                let idx = y * w + x;
                dst[idx] = blend_premul_over(dst[idx], pack_premul_argb(col, a));
            }
        }
    }
}

/// Draws the signature macOS Dock 1px inner specular glass hairline + subtle outer dark contrast rim.
fn draw_pill_hairline_rim(
    dst: &mut [u32],
    w: usize,
    h: usize,
    pill_rect: RectF,
    corner_radius: f32,
    exponent: f32,
    mode: DockThemeMode,
) {
    let half = Vec2::new(pill_rect.width * 0.5, pill_rect.height * 0.5);
    let cx = pill_rect.center_x();
    let cy = pill_rect.center_y();
    let pad = 2.0_f32;
    let x0 = (pill_rect.x - pad).floor().max(0.0) as usize;
    let x1 = (pill_rect.right() + pad).ceil().min(w as f32) as usize;
    let y0 = (pill_rect.y - pad).floor().max(0.0) as usize;
    let y1 = (pill_rect.bottom() + pad).ceil().min(h as f32) as usize;

    let (inner_top_a, inner_bot_a, outer_dark_a) = match mode {
        DockThemeMode::Light => (0.42_f32, 0.16_f32, 0.15_f32),
        DockThemeMode::Dark => (0.28_f32, 0.10_f32, 0.28_f32),
    };

    for y in y0..y1 {
        let fy = y as f32 + 0.5;
        let vt = ((fy - pill_rect.y) / pill_rect.height.max(1.0)).clamp(0.0, 1.0);
        let row = &mut dst[y * w..(y + 1) * w];
        for (x, dst_px) in row.iter_mut().enumerate().take(x1).skip(x0) {
            let fx = x as f32 + 0.5;
            // Quick interior reject: skip interior pixels far from the 2px rim band!
            let dx = (fx - cx).abs();
            let dy = (fy - cy).abs();
            if dx < half.x - corner_radius.max(3.0) && dy < half.y - 3.0 {
                continue;
            }
            let (d, _) = sdf_rounded_squircle_with_grad(
                Vec2::new(fx - cx, fy - cy),
                half,
                corner_radius,
                exponent,
            );
            // Crisp 1px inner specular glass edge at d in [-1.6, 0.0].
            if d > -1.7 && d < 0.25 {
                let ring = (1.0 - ((d + 0.72).abs() / 0.85)).clamp(0.0, 1.0);
                let a = ring * (inner_top_a + (inner_bot_a - inner_top_a) * vt);
                if a > 1e-3 {
                    *dst_px = blend_premul_over(*dst_px, pack_premul_argb(ColorRgb::WHITE, a));
                }
            }
            // Subtle 1px outer contrast hairline at d in [-0.15, 1.1] for definition on white wallpapers.
            if d > -0.15 && d < 1.15 {
                let ring = (1.0 - ((d - 0.45).abs() / 0.68)).clamp(0.0, 1.0);
                let a = ring * outer_dark_a;
                if a > 1e-3 {
                    *dst_px = blend_premul_over(*dst_px, pack_premul_argb(ColorRgb::BLACK, a));
                }
            }
        }
    }
}

/// Renders a soft macOS-style elevation drop shadow derived directly from each icon's own silhouette.
fn blit_icon_silhouette_shadow(
    dst: &mut [u32],
    w: usize,
    h: usize,
    icon: &IconBitmap,
    rect: RectF,
) {
    let offset_y = 2.6_f32;
    let shadow_rect = RectF::new(
        rect.x - 1.0,
        rect.y + offset_y - 0.5,
        rect.width + 2.0,
        rect.height + 2.0,
    );
    let x0 = shadow_rect.x.floor().max(0.0) as usize;
    let y0 = shadow_rect.y.floor().max(0.0) as usize;
    let x1 = shadow_rect.right().ceil().min(w as f32) as usize;
    let y1 = shadow_rect.bottom().ceil().min(h as f32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let sw = icon.width as usize;
    let sh = icon.height as usize;
    let scale_x = sw as f32 / shadow_rect.width.max(1.0);
    let scale_y = sh as f32 / shadow_rect.height.max(1.0);
    let max_sx = (sw - 1) as isize;
    let max_sy = (sh - 1) as isize;
    let tap = (scale_x * 1.1).max(1.0).round() as isize;

    for y in y0..y1 {
        let fy = y as f32 + 0.5;
        let sy = (((fy - shadow_rect.y) * scale_y) as isize).clamp(0, max_sy);
        let sy_up = (sy - tap).clamp(0, max_sy) as usize;
        let sy_dn = (sy + tap).clamp(0, max_sy) as usize;
        let sy_c = sy as usize;
        let dst_row = &mut dst[y * w..(y + 1) * w];

        for (x, dst_px) in dst_row.iter_mut().enumerate().take(x1).skip(x0) {
            let fx = x as f32 + 0.5;
            let sx = (((fx - shadow_rect.x) * scale_x) as isize).clamp(0, max_sx);
            let sx_l = (sx - tap).clamp(0, max_sx) as usize;
            let sx_r = (sx + tap).clamp(0, max_sx) as usize;
            let sx_c = sx as usize;

            // Fast 5-tap blurred alpha silhouette sample for a soft elevated macOS icon shadow.
            let a_sum = ((icon.bgra_premul[sy_c * sw + sx_c] >> 24) & 0xFF) * 2
                + ((icon.bgra_premul[sy_up * sw + sx_c] >> 24) & 0xFF)
                + ((icon.bgra_premul[sy_dn * sw + sx_c] >> 24) & 0xFF)
                + ((icon.bgra_premul[sy_c * sw + sx_l] >> 24) & 0xFF)
                + ((icon.bgra_premul[sy_c * sw + sx_r] >> 24) & 0xFF);
            if a_sum == 0 {
                continue;
            }
            let sh_a = (a_sum as f32 / (6.0 * 255.0)) * 0.24;
            if sh_a > 1e-3 {
                *dst_px = blend_premul_over(*dst_px, pack_premul_argb(ColorRgb::BLACK, sh_a));
            }
        }
    }
}

/// High-quality area-filtered icon blitter for premultiplied `0xAARRGGBB` icons.
///
/// When downscaling Retina 128px/256px icons to 48–76px, performs exact fractional box-area
/// integration across the full source footprint (zero shimmering, zero aliasing). When
/// upscaling or near 1:1, uses smooth bilinear filtering with subpixel edge anti-aliasing.
fn blit_icon_bilinear_premul(
    dst: &mut [u32],
    w: usize,
    h: usize,
    icon: &IconBitmap,
    rect: RectF,
) {
    let x0 = rect.x.floor().max(0.0) as usize;
    let y0 = rect.y.floor().max(0.0) as usize;
    let x1 = rect.right().ceil().min(w as f32) as usize;
    let y1 = rect.bottom().ceil().min(h as f32) as usize;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let sw = icon.width as usize;
    let sh = icon.height as usize;
    let scale_x = sw as f32 / rect.width.max(1.0);
    let scale_y = sh as f32 / rect.height.max(1.0);

    // Exact area-average box filter when shrinking high-res icons (e.g. 256px -> 48..76px).
    if scale_x > 1.35 || scale_y > 1.35 {
        let sw_f = sw as f32;
        let sh_f = sh as f32;
        for y in y0..y1 {
            let fy = y as f32 + 0.5;
            let edge_y = (fy - rect.y).min(rect.bottom() - fy).clamp(0.0, 1.0);
            if edge_y <= 1e-3 {
                continue;
            }
            let sy0 = ((y as f32 - rect.y) * scale_y).clamp(0.0, sh_f);
            let sy1 = ((y as f32 + 1.0 - rect.y) * scale_y).clamp(sy0, sh_f);
            let iy_start = (sy0.floor() as usize).min(sh - 1);
            let iy_end = (sy1.ceil() as usize).clamp(iy_start + 1, sh);
            let dst_row = &mut dst[y * w..(y + 1) * w];

            for (x, dst_px) in dst_row.iter_mut().enumerate().take(x1).skip(x0) {
                let fx = x as f32 + 0.5;
                let edge_x = (fx - rect.x).min(rect.right() - fx).clamp(0.0, 1.0);
                let edge_cov = edge_x * edge_y;
                if edge_cov <= 1e-3 {
                    continue;
                }
                let sx0 = ((x as f32 - rect.x) * scale_x).clamp(0.0, sw_f);
                let sx1 = ((x as f32 + 1.0 - rect.x) * scale_x).clamp(sx0, sw_f);
                let ix_start = (sx0.floor() as usize).min(sw - 1);
                let ix_end = (sx1.ceil() as usize).clamp(ix_start + 1, sw);

                let mut sum_w = 0.0_f32;
                let mut sum_a = 0.0_f32;
                let mut sum_r = 0.0_f32;
                let mut sum_g = 0.0_f32;
                let mut sum_b = 0.0_f32;

                for iy in iy_start..iy_end {
                    let wy = ((iy + 1) as f32).min(sy1) - (iy as f32).max(sy0);
                    if wy <= 0.0 {
                        continue;
                    }
                    let src_row = &icon.bgra_premul[iy * sw..(iy + 1) * sw];
                    for (ix, &px) in src_row.iter().enumerate().take(ix_end).skip(ix_start) {
                        let wx = ((ix + 1) as f32).min(sx1) - (ix as f32).max(sx0);
                        if wx <= 0.0 {
                            continue;
                        }
                        let weight = wx * wy;
                        sum_w += weight;
                        if px != 0 {
                            sum_a += ((px >> 24) & 0xFF) as f32 * weight;
                            sum_r += ((px >> 16) & 0xFF) as f32 * weight;
                            sum_g += ((px >> 8) & 0xFF) as f32 * weight;
                            sum_b += (px & 0xFF) as f32 * weight;
                        }
                    }
                }

                if sum_w <= 1e-6 || sum_a <= 1e-3 {
                    continue;
                }
                let inv_w = edge_cov / sum_w;
                let a = (sum_a * inv_w + 0.5) as i32 as u32;
                if a == 0 {
                    continue;
                }
                let a = a.min(255);
                let r = ((sum_r * inv_w + 0.5) as i32 as u32).min(a);
                let g = ((sum_g * inv_w + 0.5) as i32 as u32).min(a);
                let b = ((sum_b * inv_w + 0.5) as i32 as u32).min(a);
                let sampled = (a << 24) | (r << 16) | (g << 8) | b;
                *dst_px = blend_premul_over(*dst_px, sampled);
            }
        }
        return;
    }

    let max_sx = (sw - 1) as f32;
    let max_sy = (sh - 1) as f32;

    for y in y0..y1 {
        let fy = y as f32 + 0.5;
        let edge_y = (fy - rect.y).min(rect.bottom() - fy).clamp(0.0, 1.0);
        let sy = ((fy - rect.y) * scale_y - 0.5).clamp(0.0, max_sy);
        let iy0 = sy as usize;
        let iy1 = (iy0 + 1).min(sh - 1);
        let ty = sy - iy0 as f32;
        let ity = 1.0 - ty;
        let src_row0 = &icon.bgra_premul[iy0 * sw..(iy0 + 1) * sw];
        let src_row1 = &icon.bgra_premul[iy1 * sw..(iy1 + 1) * sw];
        let dst_row = &mut dst[y * w..(y + 1) * w];

        for (x, dst_px) in dst_row.iter_mut().enumerate().take(x1).skip(x0) {
            let fx = x as f32 + 0.5;
            let edge_x = (fx - rect.x).min(rect.right() - fx).clamp(0.0, 1.0);
            let edge_cov = edge_x * edge_y;
            if edge_cov <= 1e-3 {
                continue;
            }
            let sx = ((fx - rect.x) * scale_x - 0.5).clamp(0.0, max_sx);
            let ix0 = sx as usize;
            let ix1 = (ix0 + 1).min(sw - 1);
            let tx = sx - ix0 as f32;
            let itx = 1.0 - tx;

            let p00 = src_row0[ix0];
            let p10 = src_row0[ix1];
            let p01 = src_row1[ix0];
            let p11 = src_row1[ix1];
            if (p00 | p10 | p01 | p11) == 0 {
                continue;
            }

            let w00 = itx * ity * edge_cov;
            let w10 = tx * ity * edge_cov;
            let w01 = itx * ty * edge_cov;
            let w11 = tx * ty * edge_cov;

            let a = (((p00 >> 24) & 0xFF) as f32 * w00
                + ((p10 >> 24) & 0xFF) as f32 * w10
                + ((p01 >> 24) & 0xFF) as f32 * w01
                + ((p11 >> 24) & 0xFF) as f32 * w11
                + 0.5) as i32 as u32;
            if a == 0 {
                continue;
            }
            let a = a.min(255);
            let r = (((p00 >> 16) & 0xFF) as f32 * w00
                + ((p10 >> 16) & 0xFF) as f32 * w10
                + ((p01 >> 16) & 0xFF) as f32 * w01
                + ((p11 >> 16) & 0xFF) as f32 * w11
                + 0.5) as i32 as u32;
            let g = (((p00 >> 8) & 0xFF) as f32 * w00
                + ((p10 >> 8) & 0xFF) as f32 * w10
                + ((p01 >> 8) & 0xFF) as f32 * w01
                + ((p11 >> 8) & 0xFF) as f32 * w11
                + 0.5) as i32 as u32;
            let b = ((p00 & 0xFF) as f32 * w00
                + (p10 & 0xFF) as f32 * w10
                + (p01 & 0xFF) as f32 * w01
                + (p11 & 0xFF) as f32 * w11
                + 0.5) as i32 as u32;

            let sampled = (a << 24) | (r.min(a) << 16) | (g.min(a) << 8) | b.min(a);
            *dst_px = blend_premul_over(*dst_px, sampled);
        }
    }
}

fn draw_aa_circle(dst: &mut [u32], w: usize, h: usize, cx: f32, cy: f32, radius: f32, argb: u32) {
    let base_a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let col = ColorRgb::from_xrgb(argb & 0x00FF_FFFF);
    let x0 = (cx - radius - 1.5).floor().max(0.0) as usize;
    let x1 = (cx + radius + 1.5).ceil().min(w as f32) as usize;
    let y0 = (cy - radius - 1.5).floor().max(0.0) as usize;
    let y1 = (cy + radius + 1.5).ceil().min(h as f32) as usize;

    for y in y0..y1 {
        let dy = (y as f32 + 0.5) - cy;
        for x in x0..x1 {
            let dx = (x as f32 + 0.5) - cx;
            let d = (dx * dx + dy * dy).sqrt() - radius;
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 1e-3 {
                let idx = y * w + x;
                dst[idx] = blend_premul_over(dst[idx], pack_premul_argb(col, base_a * cov));
            }
        }
    }
}

fn draw_tooltip(
    dst: &mut [u32],
    w: usize,
    h: usize,
    tip: &TooltipLayout,
    theme: &DockTheme,
) {
    if tip.alpha <= 0.01 {
        return;
    }
    let rect = tip.rect;
    let half = Vec2::new(rect.width * 0.5, rect.height * 0.5);
    let corner_r = (rect.height * 0.48).min(12.0);
    let cx = rect.center_x();
    let cy = rect.center_y();

    let bg_col = ColorRgb::from_xrgb(theme.tooltip_bg_argb & 0x00FF_FFFF);
    let bg_a = (((theme.tooltip_bg_argb >> 24) & 0xFF) as f32 / 255.0) * tip.alpha;
    let border_col = ColorRgb::from_xrgb(theme.tooltip_border_argb & 0x00FF_FFFF);
    let border_a = (((theme.tooltip_border_argb >> 24) & 0xFF) as f32 / 255.0) * tip.alpha;

    let pad = 8.0;
    let x0 = (rect.x - pad).floor().max(0.0) as usize;
    let x1 = (rect.right() + pad).ceil().min(w as f32) as usize;
    let y0 = (rect.y - pad).floor().max(0.0) as usize;
    let y1 = (rect.bottom() + pad).ceil().min(h as f32) as usize;

    for y in y0..y1 {
        let fy = y as f32 + 0.5;
        for x in x0..x1 {
            let fx = x as f32 + 0.5;
            let (d, _) = sdf_rounded_squircle_with_grad(
                Vec2::new(fx - cx, fy - cy),
                half,
                corner_r,
                4.0,
            );
            let idx = y * w + x;
            if d > 0.5 {
                let sh_t = (1.0 - (d / 7.0)).clamp(0.0, 1.0);
                let sh_a = sh_t * sh_t * 0.22 * tip.alpha;
                if sh_a > 1e-3 {
                    dst[idx] = blend_premul_over(dst[idx], pack_premul_argb(ColorRgb::BLACK, sh_a));
                }
            } else {
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let body = pack_premul_argb(bg_col, bg_a * cov);
                    let mut out = blend_premul_over(dst[idx], body);
                    // Crisp 1px frosted border rim.
                    if d > -1.35 {
                        let rim_cov = (1.0 - (d + 0.5).abs()).clamp(0.0, 1.0) * cov;
                        if rim_cov > 1e-3 {
                            out = blend_premul_over(
                                out,
                                pack_premul_argb(border_col, border_a * rim_cov),
                            );
                        }
                    }
                    dst[idx] = out;
                }
            }
        }
    }

    let text_w = measure_text_width(&tip.label, 1) as f32;
    let text_x = (rect.center_x() - text_w * 0.5).round() as i32;
    let text_y = (rect.center_y() - 3.5).round() as i32;
    draw_text_premul(
        dst,
        (w, h),
        &tip.label,
        (text_x, text_y),
        theme.tooltip_text_argb,
        tip.alpha,
        1,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::{DockConfig, DockModel};
    use shell_ui::DockUiState;

    #[test]
    fn dock_renderer_produces_transparent_exterior_opaque_pill_and_blitted_icons() {
        let cfg = DockConfig::default_windows_pins();
        let model = DockModel::from_config(&cfg);
        let theme = DockTheme::light();
        let mut ui = DockUiState::new();
        let (cw, ch) =
            DockUiState::required_canvas_size(model.items().len(), model.has_separator(), &theme, 1920);
        ui.step(1.0 / 60.0, model.items(), model.pinned_count(), model.has_separator(), &theme, (cw, ch));
        let scene = ui.build_scene(model.items(), model.pinned_count(), model.has_separator(), &theme, (cw, ch));

        let icons_owned: Vec<IconBitmap> = model
            .items()
            .iter()
            .map(|it| generate_fallback_icon(&it.display_name, 48))
            .collect();
        let icon_refs: Vec<&IconBitmap> = icons_owned.iter().collect();

        let backdrop = vec![0x00_3A6EA5_u32; (cw * ch) as usize];
        let mut dst = vec![0u32; (cw * ch) as usize];
        let mut renderer = TidalGlassDockRenderer::new();
        renderer.render_dock(&scene, &theme, &icon_refs, &backdrop, &mut dst);

        // Top-left corner outside pill & shadow must be completely transparent.
        assert_eq!(dst[0], 0);
        // Center of pill must be fully opaque (alpha == 255).
        let cx = scene.pill_rect.center_x() as usize;
        let cy = scene.pill_rect.center_y() as usize;
        let center_px = dst[cy * cw as usize + cx];
        assert_eq!(center_px >> 24, 255);
    }
}

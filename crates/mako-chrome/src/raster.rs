//! Zero-dependency Tidal Glass optical SDF rasterizer for Mako traffic lights and chrome surfaces.
//!
//! Operates directly on premultiplied `0xAARRGGBB` (little-endian BGRA) framebuffers so both
//! native Mako apps (`finder-render`, future `settings-render`) and the standalone third-party
//! Win32 decorator DLL render pixel-identical Liquid Glass traffic lights with zero per-frame
//! heap allocations:
//! - 3D convex lens shading + luminous lower-belly caustic bounce
//! - Dual-opposite anisotropic Fresnel meniscus specular arcs (top & bottom curved glass glare)
//! - Adaptive translucent colored outer halo on light surfaces & tight contact shadow on dark
//! - Frosted milky white-gray glass bead for disabled buttons (e.g. non-closable / modal-blocked)
//! - Bilinear zero-allocation animated glyph reveal (`fade + micro zoom 0.70 -> 1.0`)

use crate::anim::ChromeAnimSnapshot;
use crate::layout::TrafficLightsLayout;
use crate::spec::{
    ChromeClipRect, ChromeRect, TrafficLightButtonColors, TrafficLightKind, TrafficLightPalette,
};
use crate::state::WindowChromeState;

/// Procedural glyph variants rasterized inside hovered/pressed traffic lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrafficGlyphKind {
    Close,
    Minimize,
    /// macOS diagonal expand arrows (`⤢`) when unmaximized.
    MaximizeExpand,
    /// macOS plus (`+`) when Alt is held.
    MaximizePlus,
    /// macOS inward restore arrows (`⤡`) when already maximized.
    Restore,
}

impl TrafficGlyphKind {
    const COUNT: usize = 5;

    #[inline]
    const fn index(self) -> usize {
        match self {
            Self::Close => 0,
            Self::Minimize => 1,
            Self::MaximizeExpand => 2,
            Self::MaximizePlus => 3,
            Self::Restore => 4,
        }
    }
}

/// Reusable glyph alpha-mask cache rebuilt only when the traffic light pixel size changes.
///
/// Zero heap allocations occur while rendering or animating at a steady DPI scale.
#[derive(Debug, Clone, Default)]
pub struct TrafficLightRasterCache {
    cached_glyph_size: u32,
    masks: [Vec<u8>; TrafficGlyphKind::COUNT],
}

impl TrafficLightRasterCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a square `size x size` alpha mask (`0..=255`) for `kind`.
    pub fn glyph_mask(&mut self, kind: TrafficGlyphKind, size: u32) -> (&[u8], usize) {
        let sz = size.clamp(8, 48);
        if self.cached_glyph_size != sz {
            self.cached_glyph_size = sz;
            for slot in &mut self.masks {
                slot.clear();
            }
        }
        let idx = kind.index();
        let expected = (sz as usize) * (sz as usize);
        if self.masks[idx].len() != expected {
            self.masks[idx] = rasterize_glyph_mask(kind, sz);
        }
        (&self.masks[idx], sz as usize)
    }
}

/// Converts straight-alpha `0xAARRGGBB` into premultiplied `0xAARRGGBB`.
#[inline]
pub const fn straight_to_premul(argb: u32) -> u32 {
    let a = (argb >> 24) & 0xFF;
    if a == 255 {
        return argb;
    }
    if a == 0 {
        return 0;
    }
    let r = (((argb >> 16) & 0xFF) * a + 127) / 255;
    let g = (((argb >> 8) & 0xFF) * a + 127) / 255;
    let b = ((argb & 0xFF) * a + 127) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

/// Porter-Duff `src OVER dst` on premultiplied `0xAARRGGBB` pixels.
#[inline]
pub const fn blend_premul_over(dst: u32, src: u32) -> u32 {
    let sa = (src >> 24) & 0xFF;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;

    let oa = sa + (da * inv + 127) / 255;
    let or = sr + (dr * inv + 127) / 255;
    let og = sg + (dg * inv + 127) / 255;
    let ob = sb + (db * inv + 127) / 255;

    let oa = if oa > 255 { 255 } else { oa };
    let or = if or > 255 { 255 } else { or };
    let og = if og > 255 { 255 } else { og };
    let ob = if ob > 255 { 255 } else { ob };
    (oa << 24) | (or << 16) | (og << 8) | ob
}

#[inline]
fn scale_straight_alpha(argb: u32, cov: f32) -> u32 {
    let base_a = ((argb >> 24) & 0xFF) as f32;
    let a = (base_a * cov).clamp(0.0, 255.0).round() as u32;
    if a == 0 {
        return 0;
    }
    let r = ((((argb >> 16) & 0xFF) * a) + 127) / 255;
    let g = ((((argb >> 8) & 0xFF) * a) + 127) / 255;
    let b = (((argb & 0xFF) * a) + 127) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

#[derive(Clone, Copy)]
struct Rgb {
    r: f32,
    g: f32,
    b: f32,
}

impl Rgb {
    const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    };

    #[inline]
    fn from_argb(argb: u32) -> Self {
        const INV: f32 = 1.0 / 255.0;
        Self {
            r: ((argb >> 16) & 0xFF) as f32 * INV,
            g: ((argb >> 8) & 0xFF) as f32 * INV,
            b: (argb & 0xFF) as f32 * INV,
        }
    }

    #[inline]
    fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    #[inline]
    fn scale(self, f: f32) -> Self {
        Self {
            r: (self.r * f).clamp(0.0, 1.0),
            g: (self.g * f).clamp(0.0, 1.0),
            b: (self.b * f).clamp(0.0, 1.0),
        }
    }

    #[inline]
    fn pack_premul(self, alpha: f32) -> u32 {
        let a = (alpha.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
        if a == 0 {
            return 0;
        }
        let af = a as f32;
        let r = (self.r.clamp(0.0, 1.0) * af + 0.5) as u32;
        let g = (self.g.clamp(0.0, 1.0) * af + 0.5) as u32;
        let b = (self.b.clamp(0.0, 1.0) * af + 0.5) as u32;
        (a << 24) | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
    }
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Renders all three standardized Liquid Glass traffic lights using an instant snapshot of `state`.
#[allow(clippy::too_many_arguments)]
pub fn render_traffic_lights(
    dst_bgra: &mut [u32],
    width: usize,
    height: usize,
    clip: ChromeClipRect,
    layout: &TrafficLightsLayout,
    state: &WindowChromeState,
    palette: &TrafficLightPalette,
    cache: &mut TrafficLightRasterCache,
) {
    let snap = ChromeAnimSnapshot::from_state(state);
    render_traffic_lights_animated(
        dst_bgra, width, height, clip, layout, state, &snap, palette, cache,
    );
}

/// Renders all three standardized Liquid Glass traffic lights driven by live spring animations.
#[allow(clippy::too_many_arguments)]
pub fn render_traffic_lights_animated(
    dst_bgra: &mut [u32],
    width: usize,
    height: usize,
    clip: ChromeClipRect,
    layout: &TrafficLightsLayout,
    state: &WindowChromeState,
    anim: &ChromeAnimSnapshot,
    palette: &TrafficLightPalette,
    cache: &mut TrafficLightRasterCache,
) {
    let total = match width.checked_mul(height) {
        Some(n) if n > 0 && dst_bgra.len() >= n => n,
        _ => return,
    };
    let pixels = &mut dst_bgra[..total];
    let eff_clip = clip.intersect(ChromeClipRect::from_size(width, height));
    if eff_clip.is_empty() {
        return;
    }

    let glyph_sz = (layout.close.width * 0.85).round().clamp(8.0, 48.0) as u32;
    let cos_g = anim.glare_angle.cos();
    let sin_g = anim.glare_angle.sin();

    for (idx, kind) in TrafficLightKind::ALL.iter().copied().enumerate() {
        let rect = layout.rect_for(kind);
        if rect.is_empty() {
            continue;
        }

        let btn_colors = palette.colors_for(kind);
        let cx = rect.center_x();
        let cy = rect.center_y();
        let orb_scale = anim.button_scale[idx];
        let radius = rect.width * 0.5 * orb_scale;
        let press_t = anim.press_t[idx];
        let disabled_t = anim.disabled_t[idx];
        let active_t = anim.active_color_t;
        let glyph_t = anim.glyph_t[idx] * (1.0 - disabled_t);

        draw_liquid_glass_orb(
            pixels,
            width,
            eff_clip,
            cx,
            cy,
            radius,
            layout.scale,
            btn_colors,
            palette,
            active_t,
            press_t,
            disabled_t,
            cos_g,
            sin_g,
        );

        if glyph_t > 0.015 {
            let glyph_kind = match kind {
                TrafficLightKind::Close => TrafficGlyphKind::Close,
                TrafficLightKind::Minimize => TrafficGlyphKind::Minimize,
                TrafficLightKind::Maximize => {
                    if state.alt_held {
                        TrafficGlyphKind::MaximizePlus
                    } else if state.maximized {
                        TrafficGlyphKind::Restore
                    } else {
                        TrafficGlyphKind::MaximizeExpand
                    }
                }
            };
            let (mask, side) = cache.glyph_mask(glyph_kind, glyph_sz);
            let glyph_scale = (0.70 + 0.30 * glyph_t) * orb_scale;
            blit_alpha_mask_scaled(
                pixels,
                width,
                eff_clip,
                mask,
                side,
                cx,
                cy,
                glyph_scale,
                glyph_t,
                btn_colors.glyph,
            );
        }
    }
}

/// Renders a single sculpted Tidal Glass traffic light orb (convex 3D lens + lower caustic bounce +
/// dual-opposite Fresnel meniscus specular rims + adaptive outer halo + frosted disabled state).
#[allow(clippy::too_many_arguments)]
fn draw_liquid_glass_orb(
    pixels: &mut [u32],
    stride: usize,
    clip: ChromeClipRect,
    cx: f32,
    cy: f32,
    radius: f32,
    dpi_scale: f32,
    colors: TrafficLightButtonColors,
    palette: &TrafficLightPalette,
    active_t: f32,
    press_t: f32,
    disabled_t: f32,
    cos_g: f32,
    sin_g: f32,
) {
    let halo_w = (1.5 * dpi_scale).clamp(1.1, 3.2);
    let pad = halo_w + 1.5;
    let bounds = ChromeClipRect::from_rect(ChromeRect::new(
        cx - radius - pad,
        cy - radius - pad,
        (radius + pad) * 2.0,
        (radius + pad) * 2.0,
    ))
    .intersect(clip);
    if bounds.is_empty() || radius <= 1.0 {
        return;
    }

    let inv_r = 1.0 / radius;
    let is_dark = palette.is_dark_surface;

    // Active gel colors interpolated by focus (`active_t`) and tactile press (`press_t`).
    let unfocused_rgb = Rgb::from_argb(palette.unfocused_fill);
    let core_rgb = Rgb::from_argb(colors.fill).lerp(Rgb::from_argb(colors.pressed_fill), press_t);
    let base_active = unfocused_rgb.lerp(core_rgb, active_t);

    let caustic_rgb = Rgb::from_argb(colors.caustic)
        .lerp(core_rgb, press_t * 0.65)
        .lerp(unfocused_rgb.lerp(Rgb::WHITE, 0.22), 1.0 - active_t);
    let meniscus_rgb = Rgb::from_argb(colors.meniscus).lerp(Rgb::WHITE, 0.35);
    let halo_rgb = Rgb::from_argb(colors.border).lerp(unfocused_rgb, 1.0 - active_t);

    // Frosted milky white-gray disabled glass tokens (independent of window focus).
    let dis_top = Rgb::from_argb(palette.disabled_top);
    let dis_bot = Rgb::from_argb(palette.disabled_bottom);
    let dis_alpha = (((palette.disabled_top >> 24) & 0xFF) as f32 / 255.0).clamp(0.4, 1.0);
    let dis_rim_rgb = Rgb::from_argb(palette.disabled_rim);
    let dis_rim_alpha = ((palette.disabled_rim >> 24) & 0xFF) as f32 / 255.0;
    let dis_border_rgb = Rgb::from_argb(palette.disabled_border);
    let dis_border_alpha = ((palette.disabled_border >> 24) & 0xFF) as f32 / 255.0;

    let enabled_weight = 1.0 - disabled_t;

    for y in bounds.y0..bounds.y1 {
        let dy = (y as f32 + 0.5) - cy;
        let row = (y as usize) * stride;
        for x in bounds.x0..bounds.x1 {
            let dx = (x as f32 + 0.5) - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = row + (x as usize);

            // 1. Adaptive outer translucent halo (light surfaces) or micro contact AO (dark surfaces)
            let outer_d = dist - radius;
            if outer_d > -0.6 && outer_d < halo_w {
                let falloff = (1.0 - (outer_d.max(0.0) / halo_w)).clamp(0.0, 1.0);
                let falloff_sq = falloff * falloff;
                let (h_rgb, h_alpha) = if enabled_weight > 0.01 {
                    if is_dark {
                        // Subtle dark contact AO ring on dark surfaces for crisp glass lift.
                        (
                            Rgb {
                                r: 0.0,
                                g: 0.0,
                                b: 0.0,
                            },
                            0.28 * falloff_sq * enabled_weight,
                        )
                    } else {
                        // Delicate colored translucent glass ring on light surfaces (Image 2!).
                        (halo_rgb, 0.30 * falloff_sq * enabled_weight * (0.45 + 0.55 * active_t))
                    }
                } else {
                    (dis_border_rgb, dis_border_alpha * 0.45 * falloff_sq)
                };
                if h_alpha > 1e-3 {
                    pixels[idx] = blend_premul_over(pixels[idx], h_rgb.pack_premul(h_alpha));
                }
            }

            // 2. Interior Liquid Glass orb SDF coverage
            let cov = (0.5 - outer_d).clamp(0.0, 1.0);
            if cov <= 1e-3 {
                continue;
            }

            let nx = (dx * inv_r).clamp(-1.0, 1.0);
            let ny = (dy * inv_r).clamp(-1.0, 1.0);
            let r_norm = (dist * inv_r).min(1.0);

            // Active Liquid Glass optical shading (Image 1 & Image 2 active beads)
            let mut active_col = base_active;
            if enabled_weight > 1e-3 {
                // Gentle convex dome depth (slightly deeper near upper-mid bevel, brighter center).
                let tir_band = smoothstep(0.58, 0.88, r_norm) * (1.0 - smoothstep(0.88, 1.0, r_norm));
                active_col = active_col.scale(1.0 - tir_band * (0.14 + 0.06 * press_t));

                // Luminous lower-belly caustic bounce (signature glow inside the bottom half of the orb).
                let cdx = nx * 0.92;
                let cdy = ny - 0.34;
                let c_dist = (cdx * cdx + cdy * cdy).sqrt();
                let caustic_strength = (1.0 - smoothstep(0.0, 0.72, c_dist))
                    * (1.0 - smoothstep(0.84, 1.0, r_norm))
                    * (0.56 - 0.24 * press_t)
                    * (0.42 + 0.58 * active_t);
                active_col = active_col.lerp(caustic_rgb, caustic_strength);

                // Rotated normal for subtle specular glare sweep on hover (`glare_angle`).
                let rnx = nx * cos_g - ny * sin_g;
                let rny = nx * sin_g + ny * cos_g;

                // Dual-opposite anisotropic Fresnel meniscus rims (crisp bright top & bottom arcs).
                let rim_band = smoothstep(0.68, 0.97, r_norm);
                let top_arc = (-rny).max(0.0);
                let top_glare = (top_arc * top_arc) * rim_band * (0.86 - 0.42 * press_t);

                let bot_arc = rny.max(0.0);
                let bot_glare = (bot_arc * bot_arc) * smoothstep(0.72, 0.98, r_norm)
                    * (0.64 - 0.28 * press_t);

                // Subtle lateral Fresnel catchlight so the glass silhouette never vanishes.
                let side_fresnel = (rnx * rnx) * smoothstep(0.78, 1.0, r_norm) * 0.18;

                let specular = (top_glare + bot_glare + side_fresnel)
                    * if is_dark { 0.88 } else { 0.74 }
                    * (0.55 + 0.45 * active_t);
                active_col = active_col.lerp(meniscus_rgb, specular.clamp(0.0, 0.86));
            }

            // Frosted milky white-gray disabled glass bead (Image 2 left orb)
            let (final_rgb, final_alpha) = if disabled_t > 1e-3 {
                let vt = (ny * 0.5 + 0.5).clamp(0.0, 1.0);
                let mut dis_col = dis_top.lerp(dis_bot, vt);
                // Delicate frosted top rim & very soft recessed perimeter edge
                let top_soft = (-ny).max(0.0) * smoothstep(0.72, 0.98, r_norm);
                dis_col = dis_col.lerp(dis_rim_rgb, top_soft * dis_rim_alpha * 0.55);
                let edge_soft = smoothstep(0.80, 1.0, r_norm) * (0.45 + 0.55 * vt);
                dis_col = dis_col.lerp(dis_border_rgb, edge_soft * dis_border_alpha * 0.65);

                let rgb = active_col.lerp(dis_col, disabled_t);
                let a = (1.0 - disabled_t) + dis_alpha * disabled_t;
                (rgb, a * cov)
            } else {
                (active_col, cov)
            };

            pixels[idx] = blend_premul_over(pixels[idx], final_rgb.pack_premul(final_alpha));
        }
    }
}

/// Fills a top-rounded titlebar rectangle (rounded top-left & top-right corners, square bottom)
/// into a premultiplied BGRA buffer. Useful for Win11 `DWMWCP_ROUND`-matched chrome bands.
pub fn fill_rounded_top_bar_bgra(
    dst_bgra: &mut [u32],
    width: usize,
    height: usize,
    top_corner_radius: f32,
    fill_argb: u32,
    bottom_hairline_argb: u32,
) {
    fill_top_bar_bgra_corners(
        dst_bgra,
        width,
        height,
        top_corner_radius,
        true,
        true,
        fill_argb,
        bottom_hairline_argb,
    );
}

/// Fills a titlebar rectangle with independent top-left / top-right corner rounding.
#[allow(clippy::too_many_arguments)]
pub fn fill_top_bar_bgra_corners(
    dst_bgra: &mut [u32],
    width: usize,
    height: usize,
    top_corner_radius: f32,
    round_top_left: bool,
    round_top_right: bool,
    fill_argb: u32,
    bottom_hairline_argb: u32,
) {
    let total = match width.checked_mul(height) {
        Some(n) if n > 0 && dst_bgra.len() >= n => n,
        _ => return,
    };
    let pixels = &mut dst_bgra[..total];
    let w_f = width as f32;
    let r = top_corner_radius.clamp(0.0, (w_f * 0.5).min(height as f32));
    let solid = straight_to_premul(fill_argb);
    let hairline = straight_to_premul(bottom_hairline_argb);

    for y in 0..height {
        let fy = y as f32 + 0.5;
        let row = y * width;
        let in_corner_band = (round_top_left || round_top_right) && r > 0.5 && fy < r;
        let is_bottom_hairline = y + 1 == height && (bottom_hairline_argb >> 24) != 0;

        if !in_corner_band {
            if is_bottom_hairline {
                let blended = blend_premul_over(solid, hairline);
                pixels[row..row + width].fill(blended);
            } else {
                pixels[row..row + width].fill(solid);
            }
            continue;
        }

        for x in 0..width {
            let fx = x as f32 + 0.5;
            let cov = if round_top_left && fx < r {
                let dx = r - fx;
                let dy = r - fy;
                let dist = (dx * dx + dy * dy).sqrt() - r;
                (0.5 - dist).clamp(0.0, 1.0)
            } else if round_top_right && fx > w_f - r {
                let dx = fx - (w_f - r);
                let dy = r - fy;
                let dist = (dx * dx + dy * dy).sqrt() - r;
                (0.5 - dist).clamp(0.0, 1.0)
            } else {
                1.0
            };

            if cov <= 1e-3 {
                pixels[row + x] = 0;
            } else if cov >= 0.999 {
                pixels[row + x] = if is_bottom_hairline {
                    blend_premul_over(solid, hairline)
                } else {
                    solid
                };
            } else {
                let p = scale_straight_alpha(fill_argb, cov);
                pixels[row + x] = p;
            }
        }
    }
}

/// Bilinearly blits a cached square alpha mask scaled around `(cx, cy)` with opacity `opacity`.
///
/// Zero heap allocations at every fractional animation frame (`0.70 -> 1.00`).
#[allow(clippy::too_many_arguments)]
fn blit_alpha_mask_scaled(
    pixels: &mut [u32],
    stride: usize,
    clip: ChromeClipRect,
    mask: &[u8],
    side: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    opacity: f32,
    argb: u32,
) {
    let base_a = ((argb >> 24) & 0xFF) as f32 * opacity.clamp(0.0, 1.0);
    if base_a < 1.0 || side == 0 || mask.len() < side * side || scale <= 0.05 {
        return;
    }
    let cr = (argb >> 16) & 0xFF;
    let cg = (argb >> 8) & 0xFF;
    let cb = argb & 0xFF;

    let half_dst = (side as f32 * scale) * 0.5;
    let x0 = (cx - half_dst - 0.5).floor() as i32;
    let y0 = (cy - half_dst - 0.5).floor() as i32;
    let x1 = (cx + half_dst + 0.5).ceil() as i32;
    let y1 = (cy + half_dst + 0.5).ceil() as i32;

    let x0 = x0.max(clip.x0);
    let y0 = y0.max(clip.y0);
    let x1 = x1.min(clip.x1);
    let y1 = y1.min(clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let inv_scale = 1.0 / scale;
    let half_src = side as f32 * 0.5;
    let max_idx = (side - 1) as f32;

    for y in y0..y1 {
        let sy = ((y as f32 + 0.5) - cy) * inv_scale + half_src - 0.5;
        if sy < -0.5 || sy > max_idx + 0.5 {
            continue;
        }
        let sy_c = sy.clamp(0.0, max_idx);
        let iy0 = sy_c.floor() as usize;
        let iy1 = (iy0 + 1).min(side - 1);
        let fy = sy_c - iy0 as f32;
        let row0 = iy0 * side;
        let row1 = iy1 * side;
        let d_row = (y as usize) * stride;

        for x in x0..x1 {
            let sx = ((x as f32 + 0.5) - cx) * inv_scale + half_src - 0.5;
            if sx < -0.5 || sx > max_idx + 0.5 {
                continue;
            }
            let sx_c = sx.clamp(0.0, max_idx);
            let ix0 = sx_c.floor() as usize;
            let ix1 = (ix0 + 1).min(side - 1);
            let fx = sx_c - ix0 as f32;

            let a00 = f32::from(mask[row0 + ix0]);
            let a10 = f32::from(mask[row0 + ix1]);
            let a01 = f32::from(mask[row1 + ix0]);
            let a11 = f32::from(mask[row1 + ix1]);

            let top = a00 + (a10 - a00) * fx;
            let bot = a01 + (a11 - a01) * fx;
            let sample = top + (bot - top) * fy;
            if sample < 1.0 {
                continue;
            }

            let a = ((sample * base_a) / 255.0 + 0.5) as u32;
            if a == 0 {
                continue;
            }
            let a = a.min(255);
            let pr = (cr * a + 127) / 255;
            let pg = (cg * a + 127) / 255;
            let pb = (cb * a + 127) / 255;
            let src = (a << 24) | (pr << 16) | (pg << 8) | pb;
            let idx = d_row + (x as usize);
            pixels[idx] = blend_premul_over(pixels[idx], src);
        }
    }
}

fn rasterize_glyph_mask(kind: TrafficGlyphKind, size: u32) -> Vec<u8> {
    let s = size as usize;
    let sf = size as f32;
    let mut mask = vec![0u8; s * s];
    let half = sf * 0.5;
    let stroke = (sf * 0.105).clamp(0.95, 2.2) / half;

    for y in 0..s {
        let ny = ((y as f32 + 0.5) / sf) * 2.0 - 1.0;
        for x in 0..s {
            let nx = ((x as f32 + 0.5) / sf) * 2.0 - 1.0;
            let d = match kind {
                TrafficGlyphKind::Close => {
                    sdf_segment(nx, ny, -0.44, -0.44, 0.44, 0.44)
                        .min(sdf_segment(nx, ny, 0.44, -0.44, -0.44, 0.44))
                        - stroke * 1.05
                }
                TrafficGlyphKind::Minimize => {
                    sdf_segment(nx, ny, -0.48, 0.0, 0.48, 0.0) - stroke * 1.15
                }
                TrafficGlyphKind::MaximizePlus => {
                    sdf_segment(nx, ny, -0.46, 0.0, 0.46, 0.0)
                        .min(sdf_segment(nx, ny, 0.0, -0.46, 0.0, 0.46))
                        - stroke * 1.05
                }
                TrafficGlyphKind::MaximizeExpand => {
                    let tl = sdf_triangle(nx, ny, -0.48, -0.48, 0.18, -0.48, -0.48, 0.18);
                    let br = sdf_triangle(nx, ny, 0.48, 0.48, -0.18, 0.48, 0.48, -0.18);
                    tl.min(br)
                }
                TrafficGlyphKind::Restore => {
                    let tl = sdf_triangle(nx, ny, -0.06, -0.06, -0.52, -0.06, -0.06, -0.52);
                    let br = sdf_triangle(nx, ny, 0.06, 0.06, 0.52, 0.06, 0.06, 0.52);
                    tl.min(br)
                }
            };
            let px_dist = d * half;
            let cov = (0.5 - px_dist).clamp(0.0, 1.0);
            mask[y * s + x] = (cov * 255.0 + 0.5) as u8;
        }
    }
    mask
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

#[inline]
#[allow(clippy::too_many_arguments)]
fn sdf_triangle(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    cx: f32,
    cy: f32,
) -> f32 {
    let e0x = bx - ax;
    let e0y = by - ay;
    let e1x = cx - bx;
    let e1y = cy - by;
    let e2x = ax - cx;
    let e2y = ay - cy;

    let v0x = px - ax;
    let v0y = py - ay;
    let v1x = px - bx;
    let v1y = py - by;
    let v2x = px - cx;
    let v2y = py - cy;

    let d0 = sdf_segment(px, py, ax, ay, bx, by);
    let d1 = sdf_segment(px, py, bx, by, cx, cy);
    let d2 = sdf_segment(px, py, cx, cy, ax, ay);
    let dist = d0.min(d1).min(d2);

    let c0 = e0x * v0y - e0y * v0x;
    let c1 = e1x * v1y - e1y * v1x;
    let c2 = e2x * v2y - e2y * v2x;
    let inside = (c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0) || (c0 <= 0.0 && c1 <= 0.0 && c2 <= 0.0);
    if inside { -dist } else { dist }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::anim::ChromeAnimation;
    use crate::layout::{ChromeLayout, ChromeStyle, ResizeEdge};
    use crate::spec::{ChromeThemeMode, TrafficLightMetrics, TrafficLightSide, WindowCapabilities};
    use crate::state::{ChromeAction, ChromeHitTarget};

    #[test]
    fn layout_scales_cleanly_across_dpis_and_sides() {
        for &scale in &[1.0_f32, 1.25, 1.5, 2.0] {
            let left = TrafficLightsLayout::compute_at(
                15.0 * scale,
                16.0 * scale,
                scale,
                TrafficLightMetrics::MACOS_STANDARD,
                TrafficLightSide::Left,
            );
            assert!(left.close.x < left.minimize.x);
            assert!(left.minimize.x < left.maximize.x);
            assert!(left.group_rect.contains(left.close.center_x(), left.close.center_y()));
            assert!(left.group_rect.contains(left.maximize.center_x(), left.maximize.center_y()));

            let right = TrafficLightsLayout::compute_centered_in_band(
                ChromeRect::new(0.0, 0.0, 800.0, 38.0 * scale),
                TrafficLightSide::Right,
                14.0,
                scale,
                TrafficLightMetrics::MACOS_STANDARD,
            );
            assert!(right.minimize.x < right.maximize.x);
            assert!(right.maximize.x < right.close.x);
            assert!(right.close.right() <= 800.0);
        }
    }

    #[test]
    fn chrome_hit_test_prioritizes_resize_then_lights_then_exclusions_then_drag() {
        let chrome = ChromeLayout::compute(
            900.0,
            600.0,
            1.0,
            ChromeStyle::UnifiedTitlebar {
                height_dip: 38.0,
                side: TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::STANDARD,
            false,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        let search_btn = ChromeRect::new(700.0, 4.0, 120.0, 30.0);

        assert_eq!(chrome.hit_test(1.0, 1.0, &[search_btn], &[]), ChromeHitTarget::Resize(ResizeEdge::TopLeft));
        assert_eq!(chrome.hit_test(898.0, 598.0, &[search_btn], &[]), ChromeHitTarget::Resize(ResizeEdge::BottomRight));
        assert_eq!(
            chrome.hit_test(chrome.traffic_lights.close.center_x(), chrome.traffic_lights.close.center_y(), &[search_btn], &[]),
            ChromeHitTarget::TrafficLight(TrafficLightKind::Close)
        );
        assert_eq!(chrome.hit_test(750.0, 18.0, &[search_btn], &[]), ChromeHitTarget::Client);
        assert_eq!(chrome.hit_test(400.0, 18.0, &[search_btn], &[]), ChromeHitTarget::DragArea);
        assert_eq!(chrome.hit_test(400.0, 200.0, &[search_btn], &[]), ChromeHitTarget::Client);

        let max_chrome = ChromeLayout::compute(
            900.0,
            600.0,
            1.0,
            ChromeStyle::UnifiedTitlebar {
                height_dip: 38.0,
                side: TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::STANDARD,
            true,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        assert_eq!(max_chrome.hit_test_resize_edge(1.0, 1.0), None);
        assert_eq!(max_chrome.hit_test(1.0, 1.0, &[], &[]), ChromeHitTarget::DragArea);
    }

    #[test]
    fn state_machine_requires_release_inside_same_button_and_respects_capabilities() {
        let chrome = ChromeLayout::compute(
            800.0,
            500.0,
            1.0,
            ChromeStyle::UnifiedTitlebar {
                height_dip: 38.0,
                side: TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::NON_MAXIMIZABLE,
            false,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        let tl = &chrome.traffic_lights;
        let mut st = WindowChromeState::new(WindowCapabilities::NON_MAXIMIZABLE);

        st.on_pointer_down(tl, tl.maximize.center_x(), tl.maximize.center_y());
        assert!(!st.is_capturing());
        assert_eq!(st.on_pointer_up(tl, tl.maximize.center_x(), tl.maximize.center_y()).action, None);

        assert!(st.on_pointer_down(tl, tl.close.center_x(), tl.close.center_y()));
        assert!(st.on_pointer_move(tl, 300.0, 300.0));
        let canceled = st.on_pointer_up(tl, 300.0, 300.0);
        assert!(canceled.dirty);
        assert_eq!(canceled.action, None);

        st.on_pointer_down(tl, tl.close.center_x(), tl.close.center_y());
        let confirmed = st.on_pointer_up(tl, tl.close.center_x(), tl.close.center_y());
        assert_eq!(confirmed.action, Some(ChromeAction::Close));
    }

    #[test]
    fn liquid_glass_rasterizer_renders_distinct_active_unfocused_hovered_and_disabled_orbs() {
        let tl = TrafficLightsLayout::compute_at(
            12.0,
            12.0,
            1.5,
            TrafficLightMetrics::MACOS_STANDARD,
            TrafficLightSide::Left,
        );
        let w = 160usize;
        let h = 48usize;
        let clip = ChromeClipRect::from_size(w, h);
        let pal_dark = TrafficLightPalette::for_mode(ChromeThemeMode::Dark);
        let pal_light = TrafficLightPalette::for_mode(ChromeThemeMode::Light);
        let mut cache = TrafficLightRasterCache::new();

        let mut buf_focused = vec![0xFF_1C1B22u32; w * h];
        let mut st = WindowChromeState::new(WindowCapabilities::STANDARD);
        render_traffic_lights(&mut buf_focused, w, h, clip, &tl, &st, &pal_dark, &mut cache);

        let mut buf_unfocused = vec![0xFF_1C1B22u32; w * h];
        st.on_focus_changed(false);
        render_traffic_lights(&mut buf_unfocused, w, h, clip, &tl, &st, &pal_dark, &mut cache);

        let mut buf_hovered = vec![0xFF_1C1B22u32; w * h];
        st.on_focus_changed(true);
        st.on_pointer_move(&tl, tl.close.center_x(), tl.close.center_y());
        render_traffic_lights(&mut buf_hovered, w, h, clip, &tl, &st, &pal_dark, &mut cache);

        assert_ne!(buf_focused, buf_unfocused);
        assert_ne!(buf_focused, buf_hovered);

        // Disabled Close on Light background renders frosted milky-gray (not red) even when hovered
        let mut buf_disabled = vec![0xFF_DCDCDC_u32; w * h];
        let mut st_dis = WindowChromeState::new(WindowCapabilities {
            closable: false,
            minimizable: true,
            maximizable: true,
            resizable: true,
        });
        st_dis.on_pointer_move(&tl, tl.minimize.center_x(), tl.minimize.center_y());
        render_traffic_lights(&mut buf_disabled, w, h, clip, &tl, &st_dis, &pal_light, &mut cache);

        let cx = tl.close.center_x() as usize;
        let cy = tl.close.center_y() as usize;
        let px_dis = buf_disabled[cy * w + cx];
        let dr = ((px_dis >> 16) & 0xFF) as i32;
        let dg = ((px_dis >> 8) & 0xFF) as i32;
        let db = (px_dis & 0xFF) as i32;
        // Frosted light-gray is nearly achromatic (R ~= G ~= B) and bright (> 195).
        assert!((dr - dg).abs() < 16 && (dg - db).abs() < 16 && dr > 195, "expected milky disabled orb, got {px_dis:#010x}");
    }

    #[test]
    fn spring_animation_cascades_and_settles_to_zero_idle_cpu() {
        let tl = TrafficLightsLayout::compute_at(
            12.0,
            12.0,
            1.0,
            TrafficLightMetrics::MACOS_STANDARD,
            TrafficLightSide::Left,
        );
        let mut st = WindowChromeState::new(WindowCapabilities {
            closable: false,
            minimizable: true,
            maximizable: true,
            resizable: true,
        });
        let mut anim = ChromeAnimation::from_state(&st);
        assert!(!anim.is_animating());
        assert!((anim.snapshot().disabled_t[0] - 1.0).abs() < 1e-3);

        // Hover Minimize -> animates Minimize & Maximize glyphs with cascade, Close stays disabled (0.0)
        st.on_pointer_move(&tl, tl.minimize.center_x(), tl.minimize.center_y());
        anim.sync_targets(&st);
        assert!(anim.is_animating());

        // After 1 frame (8.3ms), Minimize has started revealing while Maximize still waits in cascade delay
        anim.step(1.0 / 120.0);
        let mid = anim.snapshot();
        assert!(mid.glyph_t[1] > mid.glyph_t[2]);
        assert!(mid.glyph_t[0] < 1e-4);

        // Settles cleanly within 0.5s (60 frames at 120 Hz)
        for _ in 0..80 {
            if !anim.step(1.0 / 120.0) {
                break;
            }
        }
        assert!(!anim.is_animating());
        let settled = anim.snapshot();
        assert!(settled.glyph_t[0] < 1e-4);
        assert!(settled.glyph_t[1] > 0.99);
        assert!(settled.glyph_t[2] > 0.99);
        assert!(settled.button_scale[1] > 1.04);
    }
}

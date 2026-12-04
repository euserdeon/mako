//! Isolated `TidalGlass` component implementing Apple-inspired Liquid Glass optics in safe,
//! allocation-free-per-frame Rust:
//! - Apple continuous rounded squircle SDF + smooth-min liquid blob merging
//! - Two-zone 3D optical lens: steep Snell meniscus rim (`asin(x^2)` LUT) + subtle interior dome
//! - Prismatic RGB chromatic dispersion concentrated in the curved glass lip
//! - Multi-layer 3D depth rim: outer chrome-like specular arc, inner bevel sheen, and subtle TIR dark trough
//! - Adaptive luminance-aware Fresnel & dual-opposite double-angle glare (zero per-pixel trig)
//! - Two-stage elevation shadow (tight contact AO + wide offset drop shadow + subtle caustic bounce)
//! - Adaptive downsampled separable Gaussian blur with SDF mask & analytic anti-aliasing

use crate::math::{
    ColorRgb, Vec2, sanitize_f32, sdf_rounded_squircle_with_grad, sdf_superellipse_with_grad,
    smin_poly, smin_poly_with_grad,
};

const MAX_KERNEL_RADIUS: usize = 16;
const MAX_KERNEL_LEN: usize = MAX_KERNEL_RADIUS * 2 + 1;
const EDGE_LUT_SIZE: usize = 64;

/// Single continuous rounded-squircle (or circle) glass element that can be rendered
/// standalone or smoothly merged into a liquid blob.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassShape {
    pub center: Vec2,
    pub half_size: Vec2,
    /// Corner radius in pixels (`min(half_size)` yields a circle/pill).
    pub corner_radius: f32,
    /// Superellipse corner exponent (`2.0` = circular arc, `4.0` = continuous Apple squircle).
    pub exponent: f32,
}

impl GlassShape {
    /// Creates a glass shape with Apple-like continuous squircle corners.
    #[inline]
    pub fn new(center: Vec2, half_size: Vec2, exponent: f32) -> Self {
        let min_r = half_size.x.min(half_size.y).max(1.0);
        let corner_radius = if exponent <= 2.1 && (half_size.x - half_size.y).abs() < 1.0 {
            min_r
        } else {
            (min_r * 0.54).min(64.0)
        };
        Self {
            center,
            half_size,
            corner_radius,
            exponent,
        }
    }

    /// Creates a glass shape with an explicit corner radius in pixels.
    #[inline]
    pub const fn rounded(
        center: Vec2,
        half_size: Vec2,
        corner_radius: f32,
        exponent: f32,
    ) -> Self {
        Self {
            center,
            half_size,
            corner_radius,
            exponent,
        }
    }

    #[inline]
    pub fn sanitized(self) -> Self {
        let hx = sanitize_f32(self.half_size.x, 64.0, 2.0, 4096.0);
        let hy = sanitize_f32(self.half_size.y, 64.0, 2.0, 4096.0);
        let max_r = hx.min(hy);
        Self {
            center: Vec2::new(
                sanitize_f32(self.center.x, 0.0, -16384.0, 16384.0),
                sanitize_f32(self.center.y, 0.0, -16384.0, 16384.0),
            ),
            half_size: Vec2::new(hx, hy),
            corner_radius: sanitize_f32(self.corner_radius, max_r * 0.5, 0.0, max_r),
            exponent: sanitize_f32(self.exponent, 4.0, 2.0, 16.0),
        }
    }
}

/// Precomputed per-frame shape constants eliminating divisions inside the pixel loop.
#[derive(Debug, Clone, Copy)]
struct PreparedShape {
    cx: f32,
    cy: f32,
    a: f32,
    inner_x: f32,
    inner_y: f32,
    r: f32,
    inv_r: f32,
    exponent: f32,
    is_circle: bool,
    is_squircle4: bool,
}

impl PreparedShape {
    #[inline]
    fn from_sanitized(s: GlassShape) -> Self {
        let a = s.half_size.x.max(2.0);
        let b = s.half_size.y.max(2.0);
        let r = s.corner_radius.clamp(0.0, a.min(b));
        let is_circle = (s.exponent - 2.0).abs() < 1e-3 && (a - b).abs() < 0.5 && (a - r) < 0.5;
        let is_squircle4 = (s.exponent - 4.0).abs() < 1e-3;
        Self {
            cx: s.center.x,
            cy: s.center.y,
            a,
            inner_x: (a - r).max(0.0),
            inner_y: (b - r).max(0.0),
            r,
            inv_r: r.max(1.0).recip(),
            exponent: s.exponent,
            is_circle,
            is_squircle4,
        }
    }

    #[inline]
    fn sdf_with_grad(&self, px: f32, py: f32) -> (f32, Vec2) {
        let dx = px - self.cx;
        let dy = py - self.cy;

        if self.is_circle {
            let len_sq = dx * dx + dy * dy;
            if len_sq < 1e-10 {
                return (-self.a, Vec2::new(1.0, 0.0));
            }
            let len = len_sq.sqrt();
            let inv_len = len.recip();
            return (len - self.a, Vec2::new(dx * inv_len, dy * inv_len));
        }

        let ax = dx.abs();
        let ay = dy.abs();
        let qx = ax - self.inner_x;
        let qy = ay - self.inner_y;
        let sx = if dx < 0.0 { -1.0 } else { 1.0 };
        let sy = if dy < 0.0 { -1.0 } else { 1.0 };

        if qx <= 0.0 || qy <= 0.0 {
            return if qx > qy {
                (qx - self.r, Vec2::new(sx, 0.0))
            } else {
                (qy - self.r, Vec2::new(0.0, sy))
            };
        }

        if self.is_squircle4 && self.r >= 1.0 {
            let u = qx * self.inv_r;
            let v = qy * self.inv_r;
            let u2 = u * u;
            let v2 = v * v;
            let sum = u2 * u2 + v2 * v2;
            let s2 = sum.sqrt();
            let s = s2.sqrt();
            let s3 = s2 * s;
            let px_g = u2 * u;
            let py_g = v2 * v;
            let inv_g = (px_g * px_g + py_g * py_g).sqrt().max(1e-6).recip();
            let d = (s - 1.0) * s3 * self.r * inv_g;
            return (d, Vec2::new(sx * px_g * inv_g, sy * py_g * inv_g));
        }

        if self.r < 1.0 {
            let len = (qx * qx + qy * qy).sqrt().max(1e-6);
            let inv = len.recip();
            return (len, Vec2::new(sx * qx * inv, sy * qy * inv));
        }

        let (d, g) =
            sdf_superellipse_with_grad(Vec2::new(qx, qy), Vec2::new(self.r, self.r), self.exponent);
        (d, Vec2::new(sx * g.x, sy * g.y))
    }
}

/// Configurable optical and material parameters for `TidalGlass`
/// (tuned for deep, sculpted Apple Liquid Glass optics).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TidalGlassParams {
    /// Gaussian blur radius in screen pixels (`0.0..=32.0`).
    pub blur_radius: f32,
    /// Strength of the Gaussian blur mask inside the glass (`0.0..=1.0`).
    pub blur_mask_strength: f32,
    /// Index of refraction (`1.0..=2.5`, default `1.46` crown optical glass).
    pub ior: f32,
    /// Refraction displacement scale in pixels (`0.0..=64.0`, default `32.0`).
    pub thickness: f32,
    /// Width of the refractive glass meniscus in pixels (`4.0..=96.0`, default `28.0`).
    pub bevel_width: f32,
    /// Chromatic RGB dispersion spread (`0.0..=0.40`, default `0.18`).
    pub dispersion: f32,
    /// Fresnel rim reflection strength (`0.0..=1.5`, default `0.42`).
    pub fresnel_strength: f32,
    /// Glare light direction angle in degrees (`0.0..360.0`, default `0.0` top-left/bottom-right).
    pub glare_angle_deg: f32,
    /// Rim glare specular intensity (`0.0..=1.5`, default `1.05`).
    pub glare_intensity: f32,
    /// Rim glare convergence exponent (`0.5..=8.0`, default `1.35`).
    pub glare_sharpness: f32,
    /// Tint color blended uniformly across the glass.
    pub tint_color: ColorRgb,
    /// Tint opacity (`0.0..=0.85`, default `0.07` crystal clear).
    pub tint_opacity: f32,
    /// Color vibrancy/saturation multiplier (`0.5..=2.0`, default `1.16`).
    pub saturation: f32,
    /// Smooth-min blob merge radius between multiple shapes (`0.0..=96.0`).
    pub blob_smoothness: f32,
    /// Multi-layer elevation shadow opacity (`0.0..=0.6`, default `0.32`).
    pub shadow_opacity: f32,
}

impl Default for TidalGlassParams {
    fn default() -> Self {
        Self {
            blur_radius: 2.0,
            blur_mask_strength: 1.0,
            ior: 1.52,
            thickness: 40.0,
            bevel_width: 30.0,
            dispersion: 0.24,
            fresnel_strength: 0.46,
            glare_angle_deg: 0.0,
            glare_intensity: 1.12,
            glare_sharpness: 1.65,
            tint_color: ColorRgb::new(0.96, 0.98, 1.0),
            tint_opacity: 0.05,
            saturation: 1.18,
            blob_smoothness: 36.0,
            shadow_opacity: 0.38,
        }
    }
}

impl TidalGlassParams {
    /// Returns a clamped, finite copy safe for arbitrary untrusted or fuzzed inputs.
    #[inline]
    pub fn sanitized(self) -> Self {
        let angle = if self.glare_angle_deg.is_finite() {
            self.glare_angle_deg.rem_euclid(360.0)
        } else {
            0.0
        };
        Self {
            blur_radius: sanitize_f32(self.blur_radius, 4.0, 0.0, 32.0),
            blur_mask_strength: sanitize_f32(self.blur_mask_strength, 1.0, 0.0, 1.0),
            ior: sanitize_f32(self.ior, 1.46, 1.0, 2.5),
            thickness: sanitize_f32(self.thickness, 32.0, 0.0, 64.0),
            bevel_width: sanitize_f32(self.bevel_width, 28.0, 4.0, 96.0),
            dispersion: sanitize_f32(self.dispersion, 0.18, 0.0, 0.40),
            fresnel_strength: sanitize_f32(self.fresnel_strength, 0.42, 0.0, 1.5),
            glare_angle_deg: angle,
            glare_intensity: sanitize_f32(self.glare_intensity, 1.05, 0.0, 1.5),
            glare_sharpness: sanitize_f32(self.glare_sharpness, 1.35, 0.5, 8.0),
            tint_color: ColorRgb::new(
                sanitize_f32(self.tint_color.r, 0.96, 0.0, 1.0),
                sanitize_f32(self.tint_color.g, 0.98, 0.0, 1.0),
                sanitize_f32(self.tint_color.b, 1.0, 0.0, 1.0),
            ),
            tint_opacity: sanitize_f32(self.tint_opacity, 0.07, 0.0, 0.85),
            saturation: sanitize_f32(self.saturation, 1.16, 0.5, 2.0),
            blob_smoothness: sanitize_f32(self.blob_smoothness, 34.0, 0.0, 96.0),
            shadow_opacity: sanitize_f32(self.shadow_opacity, 0.32, 0.0, 0.6),
        }
    }
}

/// Precomputed 65-entry lookup table for cylindrical Snell meniscus refraction:
/// `thetaI = asin(x_R^2)`, `thetaT = asin(sin(thetaI) / ior)`, `edgeFactor = -tan(thetaT - thetaI)`.
#[derive(Debug, Clone)]
struct EdgeFactorLut {
    cached_ior: f32,
    table: [f32; EDGE_LUT_SIZE + 1],
}

impl Default for EdgeFactorLut {
    fn default() -> Self {
        let mut lut = Self {
            cached_ior: -1.0,
            table: [0.0; EDGE_LUT_SIZE + 1],
        };
        lut.ensure_ior(1.46);
        lut
    }
}

impl EdgeFactorLut {
    fn ensure_ior(&mut self, ior: f32) {
        if (self.cached_ior - ior).abs() < 1e-4 {
            return;
        }
        self.cached_ior = ior;
        let inv_ior = ior.clamp(1.0, 2.5).recip();
        for (i, slot) in self.table.iter_mut().enumerate() {
            let x_r = i as f32 / EDGE_LUT_SIZE as f32;
            let s_i = (x_r * x_r).clamp(0.0, 0.9985);
            let theta_i = s_i.asin();
            let theta_t = (s_i * inv_ior).clamp(-0.999, 0.999).asin();
            *slot = (-(theta_t - theta_i).tan()).clamp(0.0, 4.0);
        }
    }

    #[inline]
    fn sample(&self, x_r: f32) -> f32 {
        let scaled = x_r.clamp(0.0, 1.0) * EDGE_LUT_SIZE as f32;
        let idx = (scaled as usize).min(EDGE_LUT_SIZE - 1);
        let frac = scaled - idx as f32;
        self.table[idx] + (self.table[idx + 1] - self.table[idx]) * frac
    }
}

#[derive(Debug, Clone, Copy)]
struct RoiRect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

/// Reusable SIMD-aligned (`[f32; 4]`) scratch buffers for adaptive downsampled separable
/// Gaussian blur. Zero heap allocations in steady-state rendering.
#[derive(Debug, Default)]
struct BlurScratch {
    buf_a: Vec<[f32; 4]>,
    buf_b: Vec<[f32; 4]>,
    roi_x: f32,
    roi_y: f32,
    ds_w: usize,
    ds_h: usize,
    max_lx: f32,
    max_ly: f32,
    inv_scale: f32,
    sample_bias: f32,
}

impl BlurScratch {
    #[inline]
    fn memory_bytes(&self) -> usize {
        (self.buf_a.capacity() + self.buf_b.capacity()) * std::mem::size_of::<[f32; 4]>()
    }

    fn prepare_blur(
        &mut self,
        bg: &[u32],
        fb_w: usize,
        fb_h: usize,
        roi: RoiRect,
        blur_radius: f32,
    ) {
        // Preserve full 1x1 native resolution for crisp low/medium blur (<= 3.5 px);
        // step smoothly to 2x (<= 14 px) and 4x (> 14 px) for heavy frosted blur.
        let scale = if blur_radius > 14.0 {
            4
        } else if blur_radius > 3.5 {
            2
        } else {
            1
        };
        let ds_w = roi.w.div_ceil(scale).max(1);
        let ds_h = roi.h.div_ceil(scale).max(1);
        let needed = ds_w * ds_h;

        if self.buf_a.len() < needed {
            self.buf_a.resize(needed, [0.0; 4]);
        }
        if self.buf_b.len() < needed {
            self.buf_b.resize(needed, [0.0; 4]);
        }

        self.roi_x = roi.x as f32;
        self.roi_y = roi.y as f32;
        self.ds_w = ds_w;
        self.ds_h = ds_h;
        self.max_lx = (ds_w - 1) as f32;
        self.max_ly = (ds_h - 1) as f32;
        self.inv_scale = (scale as f32).recip();
        self.sample_bias = (scale as f32 - 1.0) * 0.25 * self.inv_scale;

        let max_x = fb_w - 1;
        let max_y = fb_h - 1;

        match scale {
            1 => {
                const INV_255: f32 = 1.0 / 255.0;
                for y in 0..ds_h {
                    let row_src = &bg[(roi.y + y) * fb_w + roi.x..];
                    let row_dst = &mut self.buf_a[y * ds_w..(y + 1) * ds_w];
                    for (dst, &px) in row_dst.iter_mut().zip(row_src) {
                        *dst = [
                            ((px >> 16) & 0xFF) as f32 * INV_255,
                            ((px >> 8) & 0xFF) as f32 * INV_255,
                            (px & 0xFF) as f32 * INV_255,
                            0.0,
                        ];
                    }
                }
            }
            2 => {
                const INV_1020: f32 = 1.0 / (255.0 * 4.0);
                for y in 0..ds_h {
                    let sy0 = (roi.y + y * 2).min(max_y);
                    let sy1 = (sy0 + 1).min(max_y);
                    let row0 = &bg[sy0 * fb_w..];
                    let row1 = &bg[sy1 * fb_w..];
                    let row_dst = &mut self.buf_a[y * ds_w..(y + 1) * ds_w];
                    for (x, dst) in row_dst.iter_mut().enumerate() {
                        let sx0 = (roi.x + x * 2).min(max_x);
                        let sx1 = (sx0 + 1).min(max_x);
                        let p00 = row0[sx0];
                        let p10 = row0[sx1];
                        let p01 = row1[sx0];
                        let p11 = row1[sx1];

                        let r = ((p00 >> 16) & 0xFF)
                            + ((p10 >> 16) & 0xFF)
                            + ((p01 >> 16) & 0xFF)
                            + ((p11 >> 16) & 0xFF);
                        let g = ((p00 >> 8) & 0xFF)
                            + ((p10 >> 8) & 0xFF)
                            + ((p01 >> 8) & 0xFF)
                            + ((p11 >> 8) & 0xFF);
                        let b = (p00 & 0xFF) + (p10 & 0xFF) + (p01 & 0xFF) + (p11 & 0xFF);
                        *dst = [
                            r as f32 * INV_1020,
                            g as f32 * INV_1020,
                            b as f32 * INV_1020,
                            0.0,
                        ];
                    }
                }
            }
            _ => {
                const INV_1020: f32 = 1.0 / (255.0 * 4.0);
                for y in 0..ds_h {
                    let sy0 = (roi.y + y * 4 + 1).min(max_y);
                    let sy1 = (roi.y + y * 4 + 3).min(max_y);
                    let row0 = &bg[sy0 * fb_w..];
                    let row1 = &bg[sy1 * fb_w..];
                    let row_dst = &mut self.buf_a[y * ds_w..(y + 1) * ds_w];
                    for (x, dst) in row_dst.iter_mut().enumerate() {
                        let sx0 = (roi.x + x * 4 + 1).min(max_x);
                        let sx1 = (roi.x + x * 4 + 3).min(max_x);
                        let p00 = row0[sx0];
                        let p10 = row0[sx1];
                        let p01 = row1[sx0];
                        let p11 = row1[sx1];

                        let r = ((p00 >> 16) & 0xFF)
                            + ((p10 >> 16) & 0xFF)
                            + ((p01 >> 16) & 0xFF)
                            + ((p11 >> 16) & 0xFF);
                        let g = ((p00 >> 8) & 0xFF)
                            + ((p10 >> 8) & 0xFF)
                            + ((p01 >> 8) & 0xFF)
                            + ((p11 >> 8) & 0xFF);
                        let b = (p00 & 0xFF) + (p10 & 0xFF) + (p01 & 0xFF) + (p11 & 0xFF);
                        *dst = [
                            r as f32 * INV_1020,
                            g as f32 * INV_1020,
                            b as f32 * INV_1020,
                            0.0,
                        ];
                    }
                }
            }
        }

        let eff_radius = blur_radius * self.inv_scale;
        let radius = (eff_radius.ceil() as usize).clamp(1, MAX_KERNEL_RADIUS);
        let (weights, k_len) = build_gaussian_kernel(eff_radius, radius);
        let kernel = &weights[..k_len];

        // 2. Horizontal separable pass: `buf_a` -> `buf_b`.
        // Specialized unrolled 3-tap / 5-tap inner loops auto-vectorize cleanly without thread-spawn overhead.
        let r_i = radius as isize;
        let max_dx = (ds_w - 1) as isize;
        let inner_end = ds_w.saturating_sub(radius);
        // Only spawn blur worker threads when total tap-pixel work justifies OS thread startup.
        let blur_threads = if ds_w * ds_h * k_len >= 1_200_000 && ds_h >= 96 {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, 4)
        } else {
            1
        };

        let run_h_band = |src_band: &[[f32; 4]], dst_band: &mut [[f32; 4]]| {
            let rows = dst_band.len() / ds_w;
            if radius == 2 && ds_w >= 5 {
                let (w0, w1, w2) = (kernel[0], kernel[1], kernel[2]);
                for y in 0..rows {
                    let src_row = &src_band[y * ds_w..(y + 1) * ds_w];
                    let dst_row = &mut dst_band[y * ds_w..(y + 1) * ds_w];
                    for x in 0..2 {
                        let xi = x as isize;
                        let p0 = src_row[(xi - 2).clamp(0, max_dx) as usize];
                        let p1 = src_row[(xi - 1).clamp(0, max_dx) as usize];
                        let p2 = src_row[x];
                        let p3 = src_row[(xi + 1).clamp(0, max_dx) as usize];
                        let p4 = src_row[(xi + 2).clamp(0, max_dx) as usize];
                        dst_row[x] = [
                            (p0[0] + p4[0]) * w0 + (p1[0] + p3[0]) * w1 + p2[0] * w2,
                            (p0[1] + p4[1]) * w0 + (p1[1] + p3[1]) * w1 + p2[1] * w2,
                            (p0[2] + p4[2]) * w0 + (p1[2] + p3[2]) * w1 + p2[2] * w2,
                            0.0,
                        ];
                    }
                    for x in 2..ds_w - 2 {
                        let p0 = src_row[x - 2];
                        let p1 = src_row[x - 1];
                        let p2 = src_row[x];
                        let p3 = src_row[x + 1];
                        let p4 = src_row[x + 2];
                        dst_row[x] = [
                            (p0[0] + p4[0]) * w0 + (p1[0] + p3[0]) * w1 + p2[0] * w2,
                            (p0[1] + p4[1]) * w0 + (p1[1] + p3[1]) * w1 + p2[1] * w2,
                            (p0[2] + p4[2]) * w0 + (p1[2] + p3[2]) * w1 + p2[2] * w2,
                            0.0,
                        ];
                    }
                    for x in (ds_w - 2)..ds_w {
                        let xi = x as isize;
                        let p0 = src_row[(xi - 2).clamp(0, max_dx) as usize];
                        let p1 = src_row[(xi - 1).clamp(0, max_dx) as usize];
                        let p2 = src_row[x];
                        let p3 = src_row[(xi + 1).clamp(0, max_dx) as usize];
                        let p4 = src_row[(xi + 2).clamp(0, max_dx) as usize];
                        dst_row[x] = [
                            (p0[0] + p4[0]) * w0 + (p1[0] + p3[0]) * w1 + p2[0] * w2,
                            (p0[1] + p4[1]) * w0 + (p1[1] + p3[1]) * w1 + p2[1] * w2,
                            (p0[2] + p4[2]) * w0 + (p1[2] + p3[2]) * w1 + p2[2] * w2,
                            0.0,
                        ];
                    }
                }
                return;
            }
            if radius == 1 && ds_w >= 3 {
                let (w0, w1) = (kernel[0], kernel[1]);
                for y in 0..rows {
                    let src_row = &src_band[y * ds_w..(y + 1) * ds_w];
                    let dst_row = &mut dst_band[y * ds_w..(y + 1) * ds_w];
                    let p0 = src_row[0];
                    let p1 = src_row[1];
                    dst_row[0] = [
                        (p0[0] + p1[0]) * w0 + p0[0] * w1,
                        (p0[1] + p1[1]) * w0 + p0[1] * w1,
                        (p0[2] + p1[2]) * w0 + p0[2] * w1,
                        0.0,
                    ];
                    for x in 1..ds_w - 1 {
                        let pa = src_row[x - 1];
                        let pb = src_row[x];
                        let pc = src_row[x + 1];
                        dst_row[x] = [
                            (pa[0] + pc[0]) * w0 + pb[0] * w1,
                            (pa[1] + pc[1]) * w0 + pb[1] * w1,
                            (pa[2] + pc[2]) * w0 + pb[2] * w1,
                            0.0,
                        ];
                    }
                    let pm = src_row[ds_w - 2];
                    let pl = src_row[ds_w - 1];
                    dst_row[ds_w - 1] = [
                        (pm[0] + pl[0]) * w0 + pl[0] * w1,
                        (pm[1] + pl[1]) * w0 + pl[1] * w1,
                        (pm[2] + pl[2]) * w0 + pl[2] * w1,
                        0.0,
                    ];
                }
                return;
            }
            for y in 0..rows {
                let src_row = &src_band[y * ds_w..(y + 1) * ds_w];
                let dst_row = &mut dst_band[y * ds_w..(y + 1) * ds_w];
                for (x, dst) in dst_row.iter_mut().enumerate() {
                    let mut acc = [0.0_f32; 4];
                    if x >= radius && x < inner_end {
                        for (&p, &w) in src_row[x - radius..x - radius + k_len].iter().zip(kernel) {
                            acc[0] += p[0] * w;
                            acc[1] += p[1] * w;
                            acc[2] += p[2] * w;
                        }
                    } else {
                        let xi = x as isize;
                        for (ki, &w) in kernel.iter().enumerate() {
                            let sx = (xi + ki as isize - r_i).clamp(0, max_dx) as usize;
                            let p = src_row[sx];
                            acc[0] += p[0] * w;
                            acc[1] += p[1] * w;
                            acc[2] += p[2] * w;
                        }
                    }
                    *dst = acc;
                }
            }
        };

        if blur_threads <= 1 {
            run_h_band(&self.buf_a[..needed], &mut self.buf_b[..needed]);
        } else {
            let band_rows = ds_h.div_ceil(blur_threads);
            let src_all = &self.buf_a[..needed];
            std::thread::scope(|s| {
                let mut cur_y = 0;
                for dst_band in self.buf_b[..needed].chunks_mut(band_rows * ds_w) {
                    let rows = dst_band.len() / ds_w;
                    let src_band = &src_all[cur_y * ds_w..(cur_y + rows) * ds_w];
                    cur_y += rows;
                    s.spawn(move || run_h_band(src_band, dst_band));
                }
            });
        }

        // 3. Row-major linear vertical pass: `buf_b` -> `buf_a` (unrolled 3/5-tap fast paths).
        let max_dy = (ds_h - 1) as isize;
        let run_v_band = |src_all: &[[f32; 4]], dst_band: &mut [[f32; 4]], y_start: usize| {
            let rows = dst_band.len() / ds_w;
            if radius == 2 {
                let (w0, w1, w2) = (kernel[0], kernel[1], kernel[2]);
                for ly in 0..rows {
                    let yi = (y_start + ly) as isize;
                    let r0 = &src_all[(yi - 2).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let r1 = &src_all[(yi - 1).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let r2 = &src_all[yi as usize * ds_w..][..ds_w];
                    let r3 = &src_all[(yi + 1).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let r4 = &src_all[(yi + 2).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let dst_row = &mut dst_band[ly * ds_w..(ly + 1) * ds_w];
                    for x in 0..ds_w {
                        let (p0, p1, p2, p3, p4) = (r0[x], r1[x], r2[x], r3[x], r4[x]);
                        dst_row[x] = [
                            (p0[0] + p4[0]) * w0 + (p1[0] + p3[0]) * w1 + p2[0] * w2,
                            (p0[1] + p4[1]) * w0 + (p1[1] + p3[1]) * w1 + p2[1] * w2,
                            (p0[2] + p4[2]) * w0 + (p1[2] + p3[2]) * w1 + p2[2] * w2,
                            0.0,
                        ];
                    }
                }
                return;
            }
            if radius == 1 {
                let (w0, w1) = (kernel[0], kernel[1]);
                for ly in 0..rows {
                    let yi = (y_start + ly) as isize;
                    let r0 = &src_all[(yi - 1).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let r1 = &src_all[yi as usize * ds_w..][..ds_w];
                    let r2 = &src_all[(yi + 1).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let dst_row = &mut dst_band[ly * ds_w..(ly + 1) * ds_w];
                    for x in 0..ds_w {
                        let (p0, p1, p2) = (r0[x], r1[x], r2[x]);
                        dst_row[x] = [
                            (p0[0] + p2[0]) * w0 + p1[0] * w1,
                            (p0[1] + p2[1]) * w0 + p1[1] * w1,
                            (p0[2] + p2[2]) * w0 + p1[2] * w1,
                            0.0,
                        ];
                    }
                }
                return;
            }
            for ly in 0..rows {
                let yi = (y_start + ly) as isize;
                let dst_row = &mut dst_band[ly * ds_w..(ly + 1) * ds_w];
                dst_row.fill([0.0; 4]);
                for (ki, &w) in kernel.iter().enumerate() {
                    let sy = (yi + ki as isize - r_i).clamp(0, max_dy) as usize;
                    let src_row = &src_all[sy * ds_w..(sy + 1) * ds_w];
                    for (d, &s) in dst_row.iter_mut().zip(src_row) {
                        d[0] += s[0] * w;
                        d[1] += s[1] * w;
                        d[2] += s[2] * w;
                    }
                }
            }
        };

        if blur_threads <= 1 {
            run_v_band(&self.buf_b[..needed], &mut self.buf_a[..needed], 0);
        } else {
            let band_rows = ds_h.div_ceil(blur_threads);
            let src_all = &self.buf_b[..needed];
            std::thread::scope(|s| {
                let mut cur_y = 0;
                for dst_band in self.buf_a[..needed].chunks_mut(band_rows * ds_w) {
                    let y0 = cur_y;
                    cur_y += dst_band.len() / ds_w;
                    s.spawn(move || run_v_band(src_all, dst_band, y0));
                }
            });
        }
    }

    #[inline]
    fn sample_bilinear(&self, fx: f32, fy: f32) -> ColorRgb {
        let lx = ((fx - self.roi_x) * self.inv_scale - self.sample_bias).clamp(0.0, self.max_lx);
        let ly = ((fy - self.roi_y) * self.inv_scale - self.sample_bias).clamp(0.0, self.max_ly);

        let x0 = lx as i32 as usize;
        let y0 = ly as i32 as usize;
        let x1 = (x0 + 1).min(self.ds_w - 1);
        let y1 = (y0 + 1).min(self.ds_h - 1);
        let tx = lx - x0 as f32;
        let ty = ly - y0 as f32;
        let itx = 1.0 - tx;
        let ity = 1.0 - ty;

        let row0 = y0 * self.ds_w;
        let row1 = y1 * self.ds_w;
        let buf = &self.buf_a;
        let p00 = buf[row0 + x0];
        let p10 = buf[row0 + x1];
        let p01 = buf[row1 + x0];
        let p11 = buf[row1 + x1];

        let w00 = itx * ity;
        let w10 = tx * ity;
        let w01 = itx * ty;
        let w11 = tx * ty;

        ColorRgb::new(
            p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
            p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
            p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
        )
    }

    #[inline]
    fn sample_channel_bilinear(&self, fx: f32, fy: f32, ch: usize) -> f32 {
        let lx = ((fx - self.roi_x) * self.inv_scale - self.sample_bias).clamp(0.0, self.max_lx);
        let ly = ((fy - self.roi_y) * self.inv_scale - self.sample_bias).clamp(0.0, self.max_ly);

        let x0 = lx as i32 as usize;
        let y0 = ly as i32 as usize;
        let x1 = (x0 + 1).min(self.ds_w - 1);
        let y1 = (y0 + 1).min(self.ds_h - 1);
        let tx = lx - x0 as f32;
        let ty = ly - y0 as f32;
        let itx = 1.0 - tx;
        let ity = 1.0 - ty;

        let row0 = y0 * self.ds_w;
        let row1 = y1 * self.ds_w;
        let buf = &self.buf_a;

        buf[row0 + x0][ch] * (itx * ity)
            + buf[row0 + x1][ch] * (tx * ity)
            + buf[row1 + x0][ch] * (itx * ty)
            + buf[row1 + x1][ch] * (tx * ty)
    }
}

/// Builds a normalized 1D Gaussian kernel into a stack array.
#[inline]
pub fn build_gaussian_kernel(radius_f: f32, radius: usize) -> ([f32; MAX_KERNEL_LEN], usize) {
    let radius = radius.min(MAX_KERNEL_RADIUS);
    let len = radius * 2 + 1;
    let mut weights = [0.0_f32; MAX_KERNEL_LEN];
    let sigma = (radius_f * 0.45).max(0.35);
    let inv_two_sigma_sq = 0.5 / (sigma * sigma);

    let mut sum = 0.0_f32;
    for (i, slot) in weights.iter_mut().enumerate().take(len) {
        let d = i as f32 - radius as f32;
        let w = (-d * d * inv_two_sigma_sq).exp();
        *slot = w;
        sum += w;
    }

    let inv_sum = sum.recip();
    for w in &mut weights[..len] {
        *w *= inv_sum;
    }
    (weights, len)
}

#[inline]
fn sample_bg_bilinear(bg: &[u32], width: usize, height: usize, fx: f32, fy: f32) -> ColorRgb {
    let cx = fx.clamp(0.0, (width - 1) as f32);
    let cy = fy.clamp(0.0, (height - 1) as f32);

    let x0 = cx as i32 as usize;
    let y0 = cy as i32 as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let tx = cx - x0 as f32;
    let ty = cy - y0 as f32;
    let itx = 1.0 - tx;
    let ity = 1.0 - ty;

    let c00 = ColorRgb::from_xrgb(bg[y0 * width + x0]);
    let c10 = ColorRgb::from_xrgb(bg[y0 * width + x1]);
    let c01 = ColorRgb::from_xrgb(bg[y1 * width + x0]);
    let c11 = ColorRgb::from_xrgb(bg[y1 * width + x1]);

    let w00 = itx * ity;
    let w10 = tx * ity;
    let w01 = itx * ty;
    let w11 = tx * ty;

    ColorRgb::new(
        c00.r * w00 + c10.r * w10 + c01.r * w01 + c11.r * w11,
        c00.g * w00 + c10.g * w10 + c01.g * w01 + c11.g * w11,
        c00.b * w00 + c10.b * w10 + c01.b * w01 + c11.b * w11,
    )
}

#[inline]
fn sample_bg_channel_bilinear(
    bg: &[u32],
    width: usize,
    height: usize,
    fx: f32,
    fy: f32,
    shift: u32,
) -> f32 {
    const INV_255: f32 = 1.0 / 255.0;
    let cx = fx.clamp(0.0, (width - 1) as f32);
    let cy = fy.clamp(0.0, (height - 1) as f32);

    let x0 = cx as i32 as usize;
    let y0 = cy as i32 as usize;
    let x1 = (x0 + 1).min(width - 1);
    let y1 = (y0 + 1).min(height - 1);
    let tx = cx - x0 as f32;
    let ty = cy - y0 as f32;
    let itx = 1.0 - tx;
    let ity = 1.0 - ty;

    let v00 = ((bg[y0 * width + x0] >> shift) & 0xFF) as f32;
    let v10 = ((bg[y0 * width + x1] >> shift) & 0xFF) as f32;
    let v01 = ((bg[y1 * width + x0] >> shift) & 0xFF) as f32;
    let v11 = ((bg[y1 * width + x1] >> shift) & 0xFF) as f32;

    (v00 * (itx * ity) + v10 * (tx * ity) + v01 * (itx * ty) + v11 * (tx * ty)) * INV_255
}

/// Evaluates the smooth-merged SDF across a slice of sanitized glass shapes.
#[inline]
pub fn evaluate_blob_sdf(p: Vec2, shapes: &[GlassShape], smoothness: f32) -> f32 {
    let first = shapes[0].sanitized();
    let mut d = sdf_rounded_squircle_with_grad(
        Vec2::new(p.x - first.center.x, p.y - first.center.y),
        first.half_size,
        first.corner_radius,
        first.exponent,
    )
    .0;
    for shape in &shapes[1..] {
        let s = shape.sanitized();
        let di = sdf_rounded_squircle_with_grad(
            Vec2::new(p.x - s.center.x, p.y - s.center.y),
            s.half_size,
            s.corner_radius,
            s.exponent,
        )
        .0;
        d = smin_poly(d, di, smoothness);
    }
    d
}

#[inline]
fn evaluate_prepared_blob(
    fx: f32,
    fy: f32,
    shapes: &[PreparedShape],
    smoothness: f32,
) -> (f32, Vec2) {
    let (mut d, mut g) = shapes[0].sdf_with_grad(fx, fy);
    if shapes.len() == 1 {
        return (d, g);
    }
    for shape in &shapes[1..] {
        let (di, gi) = shape.sdf_with_grad(fx, fy);
        (d, g) = smin_poly_with_grad(d, g, di, gi, smoothness);
    }
    (d, g)
}

/// Reusable, self-contained Tidal Glass rendering component.
#[derive(Debug)]
pub struct TidalGlass {
    params: TidalGlassParams,
    scratch: BlurScratch,
    edge_lut: EdgeFactorLut,
}

impl Default for TidalGlass {
    fn default() -> Self {
        Self::new(TidalGlassParams::default())
    }
}

impl TidalGlass {
    pub fn new(params: TidalGlassParams) -> Self {
        let p = params.sanitized();
        let mut edge_lut = EdgeFactorLut::default();
        edge_lut.ensure_ior(p.ior);
        Self {
            params: p,
            scratch: BlurScratch::default(),
            edge_lut,
        }
    }

    #[inline]
    pub fn params(&self) -> TidalGlassParams {
        self.params
    }

    #[inline]
    pub fn set_params(&mut self, params: TidalGlassParams) {
        self.params = params.sanitized();
    }

    #[inline]
    pub fn params_mut(&mut self) -> &mut TidalGlassParams {
        &mut self.params
    }

    /// Bytes currently reserved in internal scratch buffers.
    #[inline]
    pub fn scratch_memory_bytes(&self) -> usize {
        self.scratch.memory_bytes()
    }

    /// Copies `bg` to `dst` and composites all `shapes` using the current `TidalGlassParams`.
    pub fn render_composited(
        &mut self,
        bg: &[u32],
        dst: &mut [u32],
        width: usize,
        height: usize,
        shapes: &[GlassShape],
    ) {
        let pixel_count = match width.checked_mul(height) {
            Some(n) if n > 0 && bg.len() >= n && dst.len() >= n => n,
            _ => return,
        };
        dst[..pixel_count].copy_from_slice(&bg[..pixel_count]);
        self.render_overlay(bg, dst, width, height, shapes);
    }

    /// Precomputes the Gaussian blur across the entire canvas once so subsequent animation frames
    /// with an unchanged backdrop can call `render_alpha_layer_with_prepared_blur` at ~3x speed.
    pub fn prepare_full_backdrop_blur(&mut self, bg: &[u32], width: usize, height: usize) {
        let valid = width
            .checked_mul(height)
            .is_some_and(|n| n > 0 && bg.len() >= n);
        if !valid {
            return;
        }
        let p = self.params.sanitized();
        if p.blur_radius > 0.25 && p.blur_mask_strength > 0.005 {
            self.scratch.prepare_blur(
                bg,
                width,
                height,
                RoiRect {
                    x: 0,
                    y: 0,
                    w: width,
                    h: height,
                },
                p.blur_radius,
            );
        }
    }

    /// Renders Tidal Glass as a premultiplied `0xAARRGGBB` layer into `dst_premul`, reusing a
    /// previously prepared full-canvas blur (`prepare_full_backdrop_blur`).
    pub fn render_alpha_layer_with_prepared_blur(
        &mut self,
        bg: &[u32],
        dst_premul: &mut [u32],
        width: usize,
        height: usize,
        shapes: &[GlassShape],
    ) {
        self.render_alpha_layer_inner(bg, dst_premul, width, height, shapes, false);
    }

    /// Renders Tidal Glass as a premultiplied `0xAARRGGBB` layer into `dst_premul`
    /// (for transparent floating Win32 layered/DirectComposition chrome windows).
    ///
    /// - Pixels outside the glass & shadow remain untouched (`0x00000000` if cleared by caller).
    /// - Exterior floating drop shadow is written with true translucent alpha (`source-over`).
    /// - Glass interior refracts & blurs `bg` with `alpha = 255` and 4x RGSS antialiased edges.
    pub fn render_alpha_layer(
        &mut self,
        bg: &[u32],
        dst_premul: &mut [u32],
        width: usize,
        height: usize,
        shapes: &[GlassShape],
    ) {
        self.render_alpha_layer_inner(bg, dst_premul, width, height, shapes, true);
    }

    fn render_alpha_layer_inner(
        &mut self,
        bg: &[u32],
        dst_premul: &mut [u32],
        width: usize,
        height: usize,
        shapes: &[GlassShape],
        recompute_blur: bool,
    ) {
        let valid = width
            .checked_mul(height)
            .is_some_and(|n| n > 0 && bg.len() >= n && dst_premul.len() >= n);
        if !valid || shapes.is_empty() {
            return;
        }

        let p = self.params.sanitized();
        self.edge_lut.ensure_ior(p.ior);

        const MAX_SHAPES: usize = 8;
        let shape_count = shapes.len().min(MAX_SHAPES);
        let default_prep =
            PreparedShape::from_sanitized(GlassShape::new(Vec2::ZERO, Vec2::new(64.0, 64.0), 4.0));
        let mut prepared = [default_prep; MAX_SHAPES];

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (slot, &raw) in prepared[..shape_count].iter_mut().zip(shapes) {
            let s = raw.sanitized();
            min_x = min_x.min(s.center.x - s.half_size.x);
            min_y = min_y.min(s.center.y - s.half_size.y);
            max_x = max_x.max(s.center.x + s.half_size.x);
            max_y = max_y.max(s.center.y + s.half_size.y);
            *slot = PreparedShape::from_sanitized(s);
        }
        let active_shapes = &prepared[..shape_count];
        let dome_cx = (min_x + max_x) * 0.5;
        let dome_cy = (min_y + max_y) * 0.5;
        let inv_half_h = ((max_y - min_y) * 0.5).max(16.0).recip();
        let dome_pull = if p.thickness > 1e-3 {
            (p.thickness * 0.0011).min(0.044)
        } else {
            0.0
        };
        let has_volume_depth =
            p.thickness > 1e-3 && (p.fresnel_strength > 1e-4 || p.glare_intensity > 1e-4);

        let shadow_expand = 28.0_f32;
        let shadow_radius = if p.shadow_opacity > 0.005 { 30.0 } else { 2.0 };
        let merge_pad = p.blob_smoothness * 0.35 + shadow_radius + 4.0;

        let shade_x0 = (min_x - merge_pad).floor().max(0.0) as usize;
        let shade_y0 = (min_y - merge_pad).floor().max(0.0) as usize;
        let shade_x1 = (max_x + merge_pad).ceil().min(width as f32).max(0.0) as usize;
        let shade_y1 = (max_y + merge_pad).ceil().min(height as f32).max(0.0) as usize;
        if shade_x0 >= shade_x1 || shade_y0 >= shade_y1 {
            return;
        }

        let use_blur = p.blur_radius > 0.25 && p.blur_mask_strength > 0.005;
        if use_blur && recompute_blur {
            let glass_pad = p.blob_smoothness * 0.45 + p.blur_radius * 2.5 + 14.0;
            let roi_x0 = (min_x - glass_pad).floor().max(0.0) as usize;
            let roi_y0 = (min_y - glass_pad).floor().max(0.0) as usize;
            let roi_x1 = (max_x + glass_pad).ceil().min(width as f32).max(0.0) as usize;
            let roi_y1 = (max_y + glass_pad).ceil().min(height as f32).max(0.0) as usize;
            self.scratch.prepare_blur(
                bg,
                width,
                height,
                RoiRect {
                    x: roi_x0,
                    y: roi_y0,
                    w: (roi_x1.saturating_sub(roi_x0)).max(1),
                    h: (roi_y1.saturating_sub(roi_y0)).max(1),
                },
                p.blur_radius,
            );
        }

        let rim_scale = (26.0 / p.bevel_width).clamp(0.45, 2.2);
        let fresnel_slope = 0.092 * rim_scale;
        let fresnel_hardness = 0.16_f32;
        let glare_slope = 0.145 * rim_scale;
        let glare_hardness = 0.22_f32;
        let lip_inv_width = 1.0 / 2.6_f32;

        let glare_rad = p.glare_angle_deg.to_radians();
        let phi = 2.0 * glare_rad;
        let cos_phi = phi.cos();
        let sin_phi = phi.sin();
        let primary_angle = -3.0 * std::f32::consts::FRAC_PI_4 - glare_rad;
        let primary_dir = Vec2::new(primary_angle.cos(), primary_angle.sin());
        let glare_opposite = 0.76_f32;

        let inv_bevel = p.bevel_width.recip();
        let has_dispersion = p.dispersion > 1e-4 && p.thickness > 1e-3;
        let r_scale = 1.0 + p.dispersion;
        let b_scale = (1.0 - p.dispersion).max(0.2);

        let tint = p.tint_color;
        let tint_alpha = p.tint_opacity * 0.85;
        let blur_mix = if use_blur { p.blur_mask_strength } else { 0.0 };
        let do_sat = (p.saturation - 1.0).abs() > 1e-3;
        let do_fresnel = p.fresnel_strength > 1e-4;
        let do_glare = p.glare_intensity > 1e-4;
        let inv_shadow_expand = shadow_expand.recip();
        let fresnel_col = ColorRgb::WHITE.lerp(tint, p.tint_opacity * 0.35);

        let one_minus_pull = 1.0 - dome_pull;
        let cx_bias = dome_cx * dome_pull;
        let cy_bias = dome_cy * dome_pull;
        let edge_lut = &self.edge_lut;
        let scratch = &self.scratch;

        let render_band = |band_y0: usize, dst_band: &mut [u32]| {
            let band_rows = dst_band.len() / width;
            for local_y in 0..band_rows {
                let y = band_y0 + local_y;
                let fy = y as f32 + 0.5;
                let sy_dome = fy * one_minus_pull + cy_bias;
                let v_norm = ((fy - dome_cy) * inv_half_h).clamp(-1.0, 1.0);
                let bg_row = &bg[y * width..y * width + width];
                let dst_row = &mut dst_band[local_y * width..(local_y + 1) * width];

                for x in shade_x0..shade_x1 {
                    let fx = x as f32 + 0.5;
                    let (d, grad) =
                        evaluate_prepared_blob(fx, fy, active_shapes, p.blob_smoothness);

                    if d > shadow_radius {
                        continue;
                    }

                    // Pure translucent floating shadow outside the glass silhouette.
                    if d > 1.15 {
                        if p.shadow_opacity > 0.005 {
                            let d_wide = (d - 8.0 * grad.y).max(0.0);
                            let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
                            let tc = (1.0 - d * 0.16).clamp(0.0, 1.0);
                            let sh_alpha = (tw * tw * tw * 0.55 * p.shadow_opacity
                                + tc * tc * 0.28 * p.shadow_opacity)
                                .clamp(0.0, 0.72);
                            if sh_alpha > 1e-3 {
                                dst_row[x] = blend_premul_over(
                                    dst_row[x],
                                    pack_premul_argb(ColorRgb::BLACK, sh_alpha),
                                );
                            }
                        }
                        continue;
                    }

                    let depth = (-d).max(0.0);
                    let sx_dome = fx * one_minus_pull + cx_bias;
                    let x_r = (1.0 - depth * inv_bevel).clamp(0.0, 1.0);
                    let edge_factor = if x_r > 1e-4 && p.thickness > 1e-3 {
                        edge_lut.sample(x_r)
                    } else {
                        0.0
                    };

                    let lip_clarity = (1.0 - (p.blur_radius - 2.0) * (1.0 / 6.0)).clamp(0.0, 1.0);
                    let lip_blur_mix = if use_blur && x_r > 0.40 && lip_clarity > 1e-3 {
                        let t = ((x_r - 0.40) * (1.0 / 0.55)).clamp(0.0, 1.0);
                        blur_mix * (1.0 - 0.45 * lip_clarity * t * t * (3.0 - 2.0 * t))
                    } else {
                        blur_mix
                    };

                    let refracted = if edge_factor <= 1e-4 {
                        if dome_pull <= 1e-5 {
                            sample_interior_direct(bg_row[x], scratch, blur_mix, fx, fy)
                        } else {
                            sample_masked_bg(bg, width, height, scratch, blur_mix, sx_dome, sy_dome)
                        }
                    } else {
                        let disp_mag = edge_factor * p.thickness;
                        let off_x = -grad.x * disp_mag;
                        let off_y = -grad.y * disp_mag;
                        if has_dispersion {
                            let r = sample_masked_channel(
                                bg,
                                width,
                                height,
                                scratch,
                                lip_blur_mix,
                                sx_dome + off_x * r_scale,
                                sy_dome + off_y * r_scale,
                                0,
                                16,
                            );
                            let g = sample_masked_channel(
                                bg,
                                width,
                                height,
                                scratch,
                                lip_blur_mix,
                                sx_dome + off_x,
                                sy_dome + off_y,
                                1,
                                8,
                            );
                            let b = sample_masked_channel(
                                bg,
                                width,
                                height,
                                scratch,
                                lip_blur_mix,
                                sx_dome + off_x * b_scale,
                                sy_dome + off_y * b_scale,
                                2,
                                0,
                            );
                            ColorRgb::new(r, g, b)
                        } else {
                            sample_masked_bg(
                                bg,
                                width,
                                height,
                                scratch,
                                lip_blur_mix,
                                sx_dome + off_x,
                                sy_dome + off_y,
                            )
                        }
                    };

                    let vibrant = if do_sat {
                        refracted.boost_saturation(p.saturation + x_r * x_r * 0.20)
                    } else {
                        refracted
                    };
                    let mut color = vibrant.lerp(tint, tint_alpha);
                    if has_volume_depth {
                        color = apply_dome_volume(color, v_norm);
                    }

                    let luma = 0.2126 * refracted.r + 0.7152 * refracted.g + 0.0722 * refracted.b;
                    let need_wave = (p.thickness > 1e-3 && depth < 14.0) || do_glare;
                    let double_sin = if need_wave {
                        let sin_2t = 2.0 * grad.x * grad.y;
                        let cos_2t = grad.x * grad.x - grad.y * grad.y;
                        sin_2t * cos_phi + cos_2t * sin_phi
                    } else {
                        0.0
                    };

                    if p.thickness > 1e-3 && depth < 13.5 && depth > 0.5 {
                        let dark_arc = (0.5 - 0.5 * double_sin).clamp(0.0, 1.0);
                        let t_in = ((depth - 0.5) * (1.0 / 3.3)).clamp(0.0, 1.0);
                        let t_out = ((depth - 3.8) * (1.0 / 9.7)).clamp(0.0, 1.0);
                        let env_in = t_in * t_in * (3.0 - 2.0 * t_in);
                        let env_out = 1.0 - t_out * t_out * (3.0 - 2.0 * t_out);
                        let tir_dark = env_in
                            * env_out
                            * dark_arc
                            * (0.06 + 0.10 * luma)
                            * (p.thickness * (1.0 / 32.0)).min(1.2);
                        let keep = 1.0 - tir_dark;
                        color = ColorRgb::new(color.r * keep, color.g * keep, color.b * keep);
                    }

                    if do_fresnel {
                        let f_raw = (1.0 - depth * fresnel_slope + fresnel_hardness).clamp(0.0, 1.0);
                        if f_raw > 1e-3 {
                            let f2 = f_raw * f_raw;
                            let fresnel_factor = f2 * f2 * f_raw;
                            let sky_t = (0.5 - grad.y * 0.5).clamp(0.0, 1.0);
                            let sky_col = ColorRgb::new(
                                (fresnel_col.r * (0.90 + 0.10 * sky_t)).min(1.0),
                                (fresnel_col.g * (0.93 + 0.07 * sky_t)).min(1.0),
                                (fresnel_col.b * (0.97 + 0.03 * sky_t)).min(1.0),
                            );
                            let w = (fresnel_factor * p.fresnel_strength * (0.78 - 0.18 * luma))
                                .clamp(0.0, 0.88);
                            color = color.lerp(sky_col, w);
                        }
                    }

                    if do_glare {
                        let g_raw = (1.0 - depth * glare_slope + glare_hardness).clamp(0.0, 1.0);
                        if g_raw > 1e-3 {
                            let g2 = g_raw * g_raw;
                            let glare_geo = g2 * g2 * g_raw;
                            let wave = 0.5 + 0.5 * double_sin;
                            let farside = grad.dot(primary_dir) < 0.0;
                            let side_gain = if farside { 1.2 * glare_opposite } else { 1.25 };
                            let angle_raw = (wave * side_gain * p.glare_intensity).clamp(0.0, 1.0);
                            let glare_angle_factor = fast_pow_glare(angle_raw, p.glare_sharpness);

                            let lip_t = (1.0 - depth * lip_inv_width).clamp(0.0, 1.0);
                            let lip_spec = lip_t
                                * lip_t
                                * (0.14 + 0.86 * glare_angle_factor)
                                * p.glare_intensity.min(1.1);
                            let glare_weight =
                                (glare_angle_factor * glare_geo * 0.82 + lip_spec * 0.62)
                                    .clamp(0.0, 0.96);

                            let glare_col = ColorRgb::new(
                                (refracted.r * 0.25 + 0.86).min(1.0),
                                (refracted.g * 0.25 + 0.88).min(1.0),
                                (refracted.b * 0.25 + 0.92).min(1.0),
                            )
                            .lerp(tint, p.tint_opacity * 0.25);
                            color = color.lerp(glare_col, glare_weight);
                        }
                    }

                    if depth > 0.2 && depth < 2.6 {
                        let t_in = ((depth - 0.2) * (1.0 / 0.8)).clamp(0.0, 1.0);
                        let t_out = ((2.6 - depth) * (1.0 / 1.6)).clamp(0.0, 1.0);
                        let dark_rim = t_in * t_out * (0.04 + 0.08 * luma);
                        let keep = 1.0 - dark_rim;
                        color = ColorRgb::new(color.r * keep, color.g * keep, color.b * keep);
                    }

                    if d <= -1.15 {
                        dst_row[x] = 0xFF00_0000 | color.to_xrgb();
                    } else {
                        let cov = subpixel_coverage_rgss4(fx, fy, active_shapes, p.blob_smoothness);
                        let sh_alpha = if p.shadow_opacity > 0.005 {
                            let d_pos = d.max(0.0);
                            let d_wide = (d_pos - 8.0 * grad.y).max(0.0);
                            let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
                            let tc = (1.0 - d_pos * 0.16).clamp(0.0, 1.0);
                            (tw * tw * tw * 0.55 * p.shadow_opacity
                                + tc * tc * 0.28 * p.shadow_opacity)
                                .clamp(0.0, 0.72)
                        } else {
                            0.0
                        };
                        let mut out = dst_row[x];
                        if sh_alpha > 1e-3 {
                            out =
                                blend_premul_over(out, pack_premul_argb(ColorRgb::BLACK, sh_alpha));
                        }
                        if cov > 1e-4 {
                            out = blend_premul_over(out, pack_premul_argb(color, cov));
                        }
                        dst_row[x] = out;
                    }
                }
            }
        };

        let shade_rows = shade_y1 - shade_y0;
        let shade_pixels = shade_rows * (shade_x1 - shade_x0);
        let num_threads = if shade_pixels >= 24_000 && shade_rows >= 32 {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, 4)
        } else {
            1
        };

        let dst_slice = &mut dst_premul[shade_y0 * width..shade_y1 * width];
        if num_threads <= 1 {
            render_band(shade_y0, dst_slice);
        } else {
            let rows_per_band = shade_rows.div_ceil(num_threads);
            std::thread::scope(|s| {
                let mut cur_y = shade_y0;
                for band in dst_slice.chunks_mut(rows_per_band * width) {
                    let y0 = cur_y;
                    cur_y += band.len() / width;
                    s.spawn(move || render_band(y0, band));
                }
            });
        }
    }

    /// Renders Tidal Glass directly into `dst` (which is assumed to already contain `bg`
    /// outside the glass region), sampling background pixels from `bg`.
    pub fn render_overlay(
        &mut self,
        bg: &[u32],
        dst: &mut [u32],
        width: usize,
        height: usize,
        shapes: &[GlassShape],
    ) {
        let valid = width
            .checked_mul(height)
            .is_some_and(|n| n > 0 && bg.len() >= n && dst.len() >= n);
        if !valid || shapes.is_empty() {
            return;
        }

        let p = self.params.sanitized();
        self.edge_lut.ensure_ior(p.ior);

        const MAX_SHAPES: usize = 8;
        let shape_count = shapes.len().min(MAX_SHAPES);
        let default_prep =
            PreparedShape::from_sanitized(GlassShape::new(Vec2::ZERO, Vec2::new(64.0, 64.0), 4.0));
        let mut prepared = [default_prep; MAX_SHAPES];

        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for (slot, &raw) in prepared[..shape_count].iter_mut().zip(shapes) {
            let s = raw.sanitized();
            min_x = min_x.min(s.center.x - s.half_size.x);
            min_y = min_y.min(s.center.y - s.half_size.y);
            max_x = max_x.max(s.center.x + s.half_size.x);
            max_y = max_y.max(s.center.y + s.half_size.y);
            *slot = PreparedShape::from_sanitized(s);
        }
        let active_shapes = &prepared[..shape_count];
        // Centroid & vertical span of the glass assembly for 3D convex dome lens & volume shading.
        let dome_cx = (min_x + max_x) * 0.5;
        let dome_cy = (min_y + max_y) * 0.5;
        let inv_half_h = ((max_y - min_y) * 0.5).max(16.0).recip();
        let dome_pull = if p.thickness > 1e-3 {
            (p.thickness * 0.0011).min(0.044)
        } else {
            0.0
        };
        let has_volume_depth = p.thickness > 1e-3 && (p.fresnel_strength > 1e-4 || p.glare_intensity > 1e-4);

        let shadow_expand = 38.0_f32;
        let shadow_radius = if p.shadow_opacity > 0.005 { 42.0 } else { 2.0 };
        let merge_pad = p.blob_smoothness * 0.35 + shadow_radius + 4.0;

        let shade_x0 = (min_x - merge_pad).floor().max(0.0) as usize;
        let shade_y0 = (min_y - merge_pad).floor().max(0.0) as usize;
        let shade_x1 = (max_x + merge_pad).ceil().min(width as f32).max(0.0) as usize;
        let shade_y1 = (max_y + merge_pad).ceil().min(height as f32).max(0.0) as usize;

        if shade_x0 >= shade_x1 || shade_y0 >= shade_y1 {
            return;
        }

        let use_blur = p.blur_radius > 0.25 && p.blur_mask_strength > 0.005;
        if use_blur {
            // Inward Snell refraction stays inside the glass AABB; pad for blob neck + Gaussian kernel.
            let glass_pad = p.blob_smoothness * 0.45 + p.blur_radius * 2.5 + 14.0;
            let roi_x0 = (min_x - glass_pad).floor().max(0.0) as usize;
            let roi_y0 = (min_y - glass_pad).floor().max(0.0) as usize;
            let roi_x1 = (max_x + glass_pad).ceil().min(width as f32).max(0.0) as usize;
            let roi_y1 = (max_y + glass_pad).ceil().min(height as f32).max(0.0) as usize;
            self.scratch.prepare_blur(
                bg,
                width,
                height,
                RoiRect {
                    x: roi_x0,
                    y: roi_y0,
                    w: (roi_x1.saturating_sub(roi_x0)).max(1),
                    h: (roi_y1.saturating_sub(roi_y0)).max(1),
                },
                p.blur_radius,
            );
        }

        // Sculpted 3D Apple Liquid Glass rim curves (strictly smooth to 0.0 inside -> ZERO seam!).
        let rim_scale = (26.0 / p.bevel_width).clamp(0.45, 2.2);
        // Wide soft Fresnel dome sheen (fades smoothly over ~14 px) + tight crisp glare rim (~7 px).
        let fresnel_slope = 0.092 * rim_scale;
        let fresnel_hardness = 0.16_f32;
        let glare_slope = 0.145 * rim_scale;
        let glare_hardness = 0.22_f32;
        // Razor-crisp 2.4 px outer chrome-glass highlight lip.
        let lip_inv_width = 1.0 / 2.6_f32;

        // Algebraic double-angle glare constants (zero per-pixel atan2/sin).
        // At glare_angle_deg == 0, `sin(2*theta)` peaks dead-center on the top-left (-135°)
        // and bottom-right (+45°) diagonal corners — Apple's signature Liquid Glass studio lighting.
        let glare_rad = p.glare_angle_deg.to_radians();
        let phi = 2.0 * glare_rad;
        let cos_phi = phi.cos();
        let sin_phi = phi.sin();
        // Primary key-light direction points toward top-left corner (-135°) at glare_angle_deg == 0.
        let primary_angle = -3.0 * std::f32::consts::FRAC_PI_4 - glare_rad;
        let primary_dir = Vec2::new(primary_angle.cos(), primary_angle.sin());
        let glare_opposite = 0.76_f32;

        let inv_bevel = p.bevel_width.recip();
        let has_dispersion = p.dispersion > 1e-4 && p.thickness > 1e-3;
        let r_scale = 1.0 + p.dispersion;
        let b_scale = (1.0 - p.dispersion).max(0.2);

        let tint = p.tint_color;
        let tint_alpha = p.tint_opacity * 0.85;
        let blur_mix = if use_blur { p.blur_mask_strength } else { 0.0 };
        let do_sat = (p.saturation - 1.0).abs() > 1e-3;
        let do_fresnel = p.fresnel_strength > 1e-4;
        let do_glare = p.glare_intensity > 1e-4;
        let inv_shadow_expand = shadow_expand.recip();
        let fresnel_col = ColorRgb::WHITE.lerp(tint, p.tint_opacity * 0.35);

        let max_rim_depth = p
            .bevel_width
            .max((1.0 + fresnel_hardness) / fresnel_slope)
            .max((1.0 + glare_hardness) / glare_slope);

        let rim_ctx = RimTileCtx {
            width,
            height,
            dome_cx,
            dome_cy,
            inv_half_h,
            dome_pull,
            shadow_radius,
            inv_shadow_expand,
            max_rim_depth,
            inv_bevel,
            fresnel_slope,
            fresnel_hardness,
            glare_slope,
            glare_hardness,
            lip_inv_width,
            cos_phi,
            sin_phi,
            primary_dir,
            glare_opposite,
            r_scale,
            b_scale,
            tint,
            tint_alpha,
            fresnel_col,
            blur_mix,
            use_blur,
            has_dispersion,
            do_sat,
            do_fresnel,
            do_glare,
            has_volume_depth,
            p,
        };

        let shade_rows = shade_y1 - shade_y0;
        let shade_area = (shade_x1 - shade_x0) * shade_rows;
        let threads = if shade_area >= 32_768 && shade_rows >= 48 {
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1)
                .clamp(1, 4)
        } else {
            1
        };

        if threads <= 1 {
            render_tile_band(
                bg,
                &mut dst[shade_y0 * width..shade_y1 * width],
                shade_y0,
                shade_x0,
                shade_x1,
                active_shapes,
                &self.scratch,
                &self.edge_lut,
                &rim_ctx,
            );
        } else {
            // Split rows into 8-pixel-aligned disjoint bands with zero locks and zero unsafe.
            let band_rows = shade_rows.div_ceil(threads).div_ceil(8) * 8;
            let scratch = &self.scratch;
            let edge_lut = &self.edge_lut;
            let ctx = &rim_ctx;
            std::thread::scope(|s| {
                let mut cur_y = shade_y0;
                for band_dst in dst[shade_y0 * width..shade_y1 * width].chunks_mut(band_rows * width)
                {
                    let y0 = cur_y;
                    let rows_here = band_dst.len() / width;
                    cur_y += rows_here;
                    s.spawn(move || {
                        render_tile_band(
                            bg,
                            band_dst,
                            y0,
                            shade_x0,
                            shade_x1,
                            active_shapes,
                            scratch,
                            edge_lut,
                            ctx,
                        );
                    });
                }
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_tile_band(
    bg: &[u32],
    band_dst: &mut [u32],
    band_y0: usize,
    shade_x0: usize,
    shade_x1: usize,
    active_shapes: &[PreparedShape],
    scratch: &BlurScratch,
    edge_lut: &EdgeFactorLut,
    ctx: &RimTileCtx,
) {
    const TILE: usize = 8;
    const TILE_MARGIN: f32 = 12.0;
    const MAX_SHAPES: usize = 8;

    let width = ctx.width;
    let p = ctx.p;
    let band_rows = band_dst.len() / width;
    let band_y1 = band_y0 + band_rows;
    let skip_thresh = ctx.shadow_radius + TILE_MARGIN;
    let shadow_only_thresh = 1.25 + TILE_MARGIN;
    let interior_thresh = -(ctx.max_rim_depth + TILE_MARGIN);
    let shape_cull_slack = p.blob_smoothness + TILE_MARGIN * 2.0;
    let full_blur = ctx.blur_mix >= 0.999;

    let shape_count = active_shapes.len();
    let mut tile_shapes = [active_shapes[0]; MAX_SHAPES];
    let mut tile_dists = [0.0_f32; MAX_SHAPES];

    let mut ty = band_y0;
    while ty < band_y1 {
        let ty_end = (ty + TILE).min(band_y1);
        let mut tx = shade_x0;
        while tx < shade_x1 {
            let tx_end = (tx + TILE).min(shade_x1);

            let cx = (tx + tx_end) as f32 * 0.5;
            let cy = (ty + ty_end) as f32 * 0.5;

            let (mut d_tile, mut g_tile) = active_shapes[0].sdf_with_grad(cx, cy);
            tile_dists[0] = d_tile;
            let mut min_single_d = d_tile;
            for i in 1..shape_count {
                let (di, gi) = active_shapes[i].sdf_with_grad(cx, cy);
                tile_dists[i] = di;
                min_single_d = min_single_d.min(di);
                (d_tile, g_tile) = smin_poly_with_grad(d_tile, g_tile, di, gi, p.blob_smoothness);
            }
            let _ = g_tile;

            if d_tile > skip_thresh {
                tx = tx_end;
                continue;
            }

            let mut tile_count = 0;
            let cull_limit = min_single_d + shape_cull_slack;
            for i in 0..shape_count {
                if tile_dists[i] <= cull_limit {
                    tile_shapes[tile_count] = active_shapes[i];
                    tile_count += 1;
                }
            }
            let local_shapes = &tile_shapes[..tile_count.max(1)];

            if d_tile > shadow_only_thresh {
                if p.shadow_opacity > 0.005 {
                    shade_shadow_tile(
                        bg,
                        band_dst,
                        band_y0,
                        width,
                        tx,
                        ty,
                        tx_end,
                        ty_end,
                        local_shapes,
                        p.blob_smoothness,
                        ctx.shadow_radius,
                        ctx.inv_shadow_expand,
                        p.shadow_opacity,
                        ctx.tint,
                    );
                }
                tx = tx_end;
                continue;
            }

            if d_tile < interior_thresh {
                shade_interior_tile(
                    bg,
                    band_dst,
                    band_y0,
                    tx,
                    ty,
                    tx_end,
                    ty_end,
                    scratch,
                    full_blur,
                    ctx,
                );
                tx = tx_end;
                continue;
            }

            shade_rim_tile(
                bg,
                band_dst,
                band_y0,
                tx,
                ty,
                tx_end,
                ty_end,
                local_shapes,
                scratch,
                edge_lut,
                ctx,
            );
            tx = tx_end;
        }
        ty = ty_end;
    }
}

#[derive(Clone, Copy)]
struct RimTileCtx {
    width: usize,
    height: usize,
    dome_cx: f32,
    dome_cy: f32,
    inv_half_h: f32,
    dome_pull: f32,
    shadow_radius: f32,
    inv_shadow_expand: f32,
    max_rim_depth: f32,
    inv_bevel: f32,
    fresnel_slope: f32,
    fresnel_hardness: f32,
    glare_slope: f32,
    glare_hardness: f32,
    lip_inv_width: f32,
    cos_phi: f32,
    sin_phi: f32,
    primary_dir: Vec2,
    glare_opposite: f32,
    r_scale: f32,
    b_scale: f32,
    tint: ColorRgb,
    tint_alpha: f32,
    fresnel_col: ColorRgb,
    blur_mix: f32,
    use_blur: bool,
    has_dispersion: bool,
    do_sat: bool,
    do_fresnel: bool,
    do_glare: bool,
    has_volume_depth: bool,
    p: TidalGlassParams,
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn shade_shadow_tile(
    bg: &[u32],
    band_dst: &mut [u32],
    band_y0: usize,
    width: usize,
    tx: usize,
    ty: usize,
    tx_end: usize,
    ty_end: usize,
    local_shapes: &[PreparedShape],
    blob_smoothness: f32,
    shadow_radius: f32,
    inv_shadow_expand: f32,
    shadow_opacity: f32,
    tint: ColorRgb,
) {
    // Full 1x1 silky shadow penumbra (zero 2x2 blocking, fast via parallel bands & integer blend).
    for y in ty..ty_end {
        let fy = y as f32 + 0.5;
        let bg_row = &bg[y * width + tx..y * width + tx_end];
        let dst_row = &mut band_dst[(y - band_y0) * width + tx..(y - band_y0) * width + tx_end];

        for (dx, (&bg_px, dst_px)) in bg_row.iter().zip(dst_row.iter_mut()).enumerate() {
            let fx = (tx + dx) as f32 + 0.5;
            let (d, grad) = evaluate_prepared_blob(fx, fy, local_shapes, blob_smoothness);
            if d > shadow_radius {
                continue;
            }
            let d_wide = (d - 11.0 * grad.y).max(0.0);
            let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
            let tc = (1.0 - d * 0.13).clamp(0.0, 1.0);
            let total_sh = (tw * tw * tw * 0.64 * shadow_opacity
                + tc * tc * 0.30 * shadow_opacity)
                .clamp(0.0, 0.78);
            if total_sh > 1e-3 {
                let keep = ((1.0 - total_sh) * 256.0 + 0.5) as i32 as u32;
                let caustic = grad.y.max(0.0) * tc * (1.0 - tc) * 0.44 * shadow_opacity;
                let add_r = (caustic * tint.r * 255.0) as i32 as u32;
                let add_g = (caustic * tint.g * 255.0) as i32 as u32;
                let add_b = (caustic * tint.b * 255.0) as i32 as u32;
                let r = ((((bg_px >> 16) & 0xFF) * keep) >> 8)
                    .saturating_add(add_r)
                    .min(255);
                let g = ((((bg_px >> 8) & 0xFF) * keep) >> 8)
                    .saturating_add(add_g)
                    .min(255);
                let b = (((bg_px & 0xFF) * keep) >> 8)
                    .saturating_add(add_b)
                    .min(255);
                *dst_px = (r << 16) | (g << 8) | b;
            }
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn shade_interior_tile(
    bg: &[u32],
    band_dst: &mut [u32],
    band_y0: usize,
    tx: usize,
    ty: usize,
    tx_end: usize,
    ty_end: usize,
    scratch: &BlurScratch,
    full_blur: bool,
    ctx: &RimTileCtx,
) {
    let width = ctx.width;
    let height = ctx.height;
    let one_minus_pull = 1.0 - ctx.dome_pull;
    let cx_bias = ctx.dome_cx * ctx.dome_pull;
    let cy_bias = ctx.dome_cy * ctx.dome_pull;
    let inv_tint = 1.0 - ctx.tint_alpha;
    let tint_r = ctx.tint.r * ctx.tint_alpha;
    let tint_g = ctx.tint.g * ctx.tint_alpha;
    let tint_b = ctx.tint.b * ctx.tint_alpha;

    for y in ty..ty_end {
        let fy = y as f32 + 0.5;
        let sy = fy * one_minus_pull + cy_bias;
        let v_norm = ((fy - ctx.dome_cy) * ctx.inv_half_h).clamp(-1.0, 1.0);

        // Compose tint + 3D dome volume gradient into a single affine FMA per scanline.
        let (vol_sr, vol_sg, vol_sb, vol_br, vol_bg, vol_bb) = if !ctx.has_volume_depth {
            (1.0, 1.0, 1.0, 0.0, 0.0, 0.0)
        } else if v_norm < 0.0 {
            let lift = (-v_norm) * 0.045;
            let lift_b = lift * 1.08;
            (1.0 - lift, 1.0 - lift, 1.0 - lift_b, lift, lift, lift_b)
        } else {
            let shade = 1.0 - v_norm * 0.035;
            (shade, shade, shade + v_norm * 0.012, 0.0, 0.0, 0.0)
        };
        let scale_r = inv_tint * vol_sr;
        let scale_g = inv_tint * vol_sg;
        let scale_b = inv_tint * vol_sb;
        let bias_r = tint_r * vol_sr + vol_br;
        let bias_g = tint_g * vol_sg + vol_bg;
        let bias_b = tint_b * vol_sb + vol_bb;

        let dst_slice = &mut band_dst[(y - band_y0) * width + tx..(y - band_y0) * width + tx_end];

        if full_blur {
            // Hoist vertical bilinear coordinates once for the entire 8-pixel tile row.
            let ly = ((sy - scratch.roi_y) * scratch.inv_scale - scratch.sample_bias)
                .clamp(0.0, scratch.max_ly);
            let y0 = ly as i32 as usize;
            let y1 = (y0 + 1).min(scratch.ds_h - 1);
            let ty_f = ly - y0 as f32;
            let ity = 1.0 - ty_f;
            let row0 = &scratch.buf_a[y0 * scratch.ds_w..];
            let row1 = &scratch.buf_a[y1 * scratch.ds_w..];
            let max_ds_x = scratch.ds_w - 1;

            for (dx, slot) in dst_slice.iter_mut().enumerate() {
                let fx = (tx + dx) as f32 + 0.5;
                let sx = fx * one_minus_pull + cx_bias;
                let lx = ((sx - scratch.roi_x) * scratch.inv_scale - scratch.sample_bias)
                    .clamp(0.0, scratch.max_lx);
                let x0 = lx as i32 as usize;
                let x1 = (x0 + 1).min(max_ds_x);
                let tx_f = lx - x0 as f32;
                let itx = 1.0 - tx_f;
                let w00 = itx * ity;
                let w10 = tx_f * ity;
                let w01 = itx * ty_f;
                let w11 = tx_f * ty_f;

                let p00 = row0[x0];
                let p10 = row0[x1];
                let p01 = row1[x0];
                let p11 = row1[x1];
                let base = ColorRgb::new(
                    p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
                    p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
                    p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
                );
                let v = if ctx.do_sat {
                    base.boost_saturation(ctx.p.saturation)
                } else {
                    base
                };
                *slot = ColorRgb::new(
                    v.r * scale_r + bias_r,
                    v.g * scale_g + bias_g,
                    v.b * scale_b + bias_b,
                )
                .to_xrgb();
            }
        } else {
            let bg_row = &bg[y * width..y * width + width];
            for (dx, slot) in dst_slice.iter_mut().enumerate() {
                let x = tx + dx;
                let fx = x as f32 + 0.5;
                let sx = fx * one_minus_pull + cx_bias;
                let base = if ctx.dome_pull <= 1e-5 {
                    sample_interior_direct(bg_row[x], scratch, ctx.blur_mix, fx, fy)
                } else {
                    sample_masked_bg(bg, width, height, scratch, ctx.blur_mix, sx, sy)
                };
                let v = if ctx.do_sat {
                    base.boost_saturation(ctx.p.saturation)
                } else {
                    base
                };
                *slot = ColorRgb::new(
                    v.r * scale_r + bias_r,
                    v.g * scale_g + bias_g,
                    v.b * scale_b + bias_b,
                )
                .to_xrgb();
            }
        }
    }
}

/// Computes the exact two-stage floating elevation shadow + bottom caustic over a background pixel.
#[inline]
fn shade_exterior_shadow(
    bg_px: u32,
    d: f32,
    grad_y: f32,
    inv_shadow_expand: f32,
    shadow_opacity: f32,
    tint: ColorRgb,
) -> ColorRgb {
    let bg_col = ColorRgb::from_xrgb(bg_px);
    if shadow_opacity <= 0.005 {
        return bg_col;
    }
    let d_pos = d.max(0.0);
    let d_wide = (d_pos - 11.0 * grad_y).max(0.0);
    let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
    let tc = (1.0 - d_pos * 0.13).clamp(0.0, 1.0);
    let total_sh = (tw * tw * tw * 0.64 * shadow_opacity + tc * tc * 0.30 * shadow_opacity)
        .clamp(0.0, 0.78);
    if total_sh <= 1e-4 {
        return bg_col;
    }
    let keep = 1.0 - total_sh;
    let caustic = grad_y.max(0.0) * tc * (1.0 - tc) * 0.44 * shadow_opacity;
    ColorRgb::new(
        (bg_col.r * keep + caustic * tint.r).clamp(0.0, 1.0),
        (bg_col.g * keep + caustic * tint.g).clamp(0.0, 1.0),
        (bg_col.b * keep + caustic * tint.b).clamp(0.0, 1.0),
    )
}

/// 4x Rotated-Grid Supersampling (RGSS) subpixel coverage for retina-smooth curved silhouettes.
/// Only invoked on the ~0.6% of pixels straddling `|d| < 1.25`.
#[inline]
fn subpixel_coverage_rgss4(
    fx: f32,
    fy: f32,
    shapes: &[PreparedShape],
    blob_smoothness: f32,
) -> f32 {
    const OFFSETS: [(f32, f32); 4] = [
        (-0.375, -0.125),
        (0.125, -0.375),
        (0.375, 0.125),
        (-0.125, 0.375),
    ];
    let mut acc = 0.0_f32;
    for &(ox, oy) in &OFFSETS {
        let (ds, _) = evaluate_prepared_blob(fx + ox, fy + oy, shapes, blob_smoothness);
        // Soft 0.75 px subpixel filter per RGSS sample eliminates all curved corner stair-stepping.
        let t = ((0.375 - ds) * (1.0 / 0.75)).clamp(0.0, 1.0);
        acc += t * t * (3.0 - 2.0 * t);
    }
    acc * 0.25
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn shade_rim_tile(
    bg: &[u32],
    band_dst: &mut [u32],
    band_y0: usize,
    tx: usize,
    ty: usize,
    tx_end: usize,
    ty_end: usize,
    local_shapes: &[PreparedShape],
    scratch: &BlurScratch,
    edge_lut: &EdgeFactorLut,
    ctx: &RimTileCtx,
) {
    let p = ctx.p;
    let width = ctx.width;
    let height = ctx.height;
    let one_minus_pull = 1.0 - ctx.dome_pull;
    let cx_bias = ctx.dome_cx * ctx.dome_pull;
    let cy_bias = ctx.dome_cy * ctx.dome_pull;

    for y in ty..ty_end {
        let fy = y as f32 + 0.5;
        let sy_dome = fy * one_minus_pull + cy_bias;
        let v_norm = ((fy - ctx.dome_cy) * ctx.inv_half_h).clamp(-1.0, 1.0);
        let bg_row = &bg[y * width..y * width + width];
        let dst_row = &mut band_dst[(y - band_y0) * width..(y - band_y0 + 1) * width];

        for x in tx..tx_end {
            let fx = x as f32 + 0.5;
            let (d, grad) = evaluate_prepared_blob(fx, fy, local_shapes, p.blob_smoothness);

            if d > ctx.shadow_radius {
                continue;
            }

            if d > 1.15 {
                if p.shadow_opacity > 0.005 {
                    dst_row[x] = shade_exterior_shadow(
                        bg_row[x],
                        d,
                        grad.y,
                        ctx.inv_shadow_expand,
                        p.shadow_opacity,
                        ctx.tint,
                    )
                    .to_xrgb();
                }
                continue;
            }

            let depth = (-d).max(0.0);
            let sx_dome = fx * one_minus_pull + cx_bias;

            if depth >= ctx.max_rim_depth && d <= -1.15 {
                let base = if ctx.dome_pull <= 1e-5 {
                    sample_interior_direct(bg_row[x], scratch, ctx.blur_mix, fx, fy)
                } else {
                    sample_masked_bg(bg, width, height, scratch, ctx.blur_mix, sx_dome, sy_dome)
                };
                let vibrant = if ctx.do_sat {
                    base.boost_saturation(p.saturation)
                } else {
                    base
                };
                let mut col = vibrant.lerp(ctx.tint, ctx.tint_alpha);
                if ctx.has_volume_depth {
                    col = apply_dome_volume(col, v_norm);
                }
                dst_row[x] = col.to_xrgb();
                continue;
            }

            // 1. Two-zone optical refraction: steep Snell meniscus + smooth dome lens.
            let x_r = (1.0 - depth * ctx.inv_bevel).clamp(0.0, 1.0);
            let edge_factor = if x_r > 1e-4 && p.thickness > 1e-3 {
                edge_lut.sample(x_r)
            } else {
                0.0
            };

            // At low/clear blur (<= 5 px), keep the curved meniscus extra crisp for prismatic sparkle;
            // at higher frosted blur, keep the rim uniformly blurred so edges never look harsh.
            let lip_clarity = (1.0 - (p.blur_radius - 2.0) * (1.0 / 6.0)).clamp(0.0, 1.0);
            let lip_blur_mix = if ctx.use_blur && x_r > 0.40 && lip_clarity > 1e-3 {
                let t = ((x_r - 0.40) * (1.0 / 0.55)).clamp(0.0, 1.0);
                ctx.blur_mix * (1.0 - 0.45 * lip_clarity * t * t * (3.0 - 2.0 * t))
            } else {
                ctx.blur_mix
            };

            let refracted = if edge_factor <= 1e-4 {
                if ctx.dome_pull <= 1e-5 {
                    sample_interior_direct(bg_row[x], scratch, ctx.blur_mix, fx, fy)
                } else {
                    sample_masked_bg(bg, width, height, scratch, ctx.blur_mix, sx_dome, sy_dome)
                }
            } else {
                let disp_mag = edge_factor * p.thickness;
                let off_x = -grad.x * disp_mag;
                let off_y = -grad.y * disp_mag;

                if ctx.has_dispersion {
                    let r = sample_masked_channel(
                        bg,
                        width,
                        height,
                        scratch,
                        lip_blur_mix,
                        sx_dome + off_x * ctx.r_scale,
                        sy_dome + off_y * ctx.r_scale,
                        0,
                        16,
                    );
                    let g = sample_masked_channel(
                        bg,
                        width,
                        height,
                        scratch,
                        lip_blur_mix,
                        sx_dome + off_x,
                        sy_dome + off_y,
                        1,
                        8,
                    );
                    let b = sample_masked_channel(
                        bg,
                        width,
                        height,
                        scratch,
                        lip_blur_mix,
                        sx_dome + off_x * ctx.b_scale,
                        sy_dome + off_y * ctx.b_scale,
                        2,
                        0,
                    );
                    ColorRgb::new(r, g, b)
                } else {
                    sample_masked_bg(
                        bg,
                        width,
                        height,
                        scratch,
                        lip_blur_mix,
                        sx_dome + off_x,
                        sy_dome + off_y,
                    )
                }
            };

            // 2. Uniform saturation, tint & continuous 3D dome volume gradient.
            let vibrant = if ctx.do_sat {
                refracted.boost_saturation(p.saturation + x_r * x_r * 0.20)
            } else {
                refracted
            };
            let mut color = vibrant.lerp(ctx.tint, ctx.tint_alpha);
            if ctx.has_volume_depth {
                color = apply_dome_volume(color, v_norm);
            }

            let luma = 0.2126 * refracted.r + 0.7152 * refracted.g + 0.0722 * refracted.b;

            // Compute double-angle wave ONCE when needed by either TIR trough or glare.
            let need_wave = (p.thickness > 1e-3 && depth < 14.0) || ctx.do_glare;
            let double_sin = if need_wave {
                let sin_2t = 2.0 * grad.x * grad.y;
                let cos_2t = grad.x * grad.x - grad.y * grad.y;
                sin_2t * ctx.cos_phi + cos_2t * ctx.sin_phi
            } else {
                0.0
            };

            // 3. Sculpted inner TIR dark trough (division-free Hermite envelope).
            if p.thickness > 1e-3 && depth < 13.5 && depth > 0.5 {
                let dark_arc = (0.5 - 0.5 * double_sin).clamp(0.0, 1.0);
                let t_in = ((depth - 0.5) * (1.0 / 3.3)).clamp(0.0, 1.0);
                let t_out = ((depth - 3.8) * (1.0 / 9.7)).clamp(0.0, 1.0);
                let env_in = t_in * t_in * (3.0 - 2.0 * t_in);
                let env_out = 1.0 - t_out * t_out * (3.0 - 2.0 * t_out);
                let tir_dark = env_in
                    * env_out
                    * dark_arc
                    * (0.06 + 0.10 * luma)
                    * (p.thickness * (1.0 / 32.0)).min(1.2);
                let keep = 1.0 - tir_dark;
                color = ColorRgb::new(color.r * keep, color.g * keep, color.b * keep);
            }

            // 4. Seamless 5th-power rim Fresnel.
            if ctx.do_fresnel {
                let f_raw = (1.0 - depth * ctx.fresnel_slope + ctx.fresnel_hardness).clamp(0.0, 1.0);
                if f_raw > 1e-3 {
                    let f2 = f_raw * f_raw;
                    let fresnel_factor = f2 * f2 * f_raw;
                    let sky_t = (0.5 - grad.y * 0.5).clamp(0.0, 1.0);
                    let sky_col = ColorRgb::new(
                        (ctx.fresnel_col.r * (0.90 + 0.10 * sky_t)).min(1.0),
                        (ctx.fresnel_col.g * (0.93 + 0.07 * sky_t)).min(1.0),
                        (ctx.fresnel_col.b * (0.97 + 0.03 * sky_t)).min(1.0),
                    );
                    let w = (fresnel_factor * p.fresnel_strength * (0.78 - 0.18 * luma))
                        .clamp(0.0, 0.88);
                    color = color.lerp(sky_col, w);
                }
            }

            // 5. Dual-layer Apple directional rim glare.
            if ctx.do_glare {
                let g_raw = (1.0 - depth * ctx.glare_slope + ctx.glare_hardness).clamp(0.0, 1.0);
                if g_raw > 1e-3 {
                    let g2 = g_raw * g_raw;
                    let glare_geo = g2 * g2 * g_raw;

                    let wave = 0.5 + 0.5 * double_sin;
                    let farside = grad.dot(ctx.primary_dir) < 0.0;
                    let side_gain = if farside {
                        1.2 * ctx.glare_opposite
                    } else {
                        1.25
                    };
                    let angle_raw = (wave * side_gain * p.glare_intensity).clamp(0.0, 1.0);
                    let glare_angle_factor = fast_pow_glare(angle_raw, p.glare_sharpness);

                    let lip_t = (1.0 - depth * ctx.lip_inv_width).clamp(0.0, 1.0);
                    let lip_spec = lip_t
                        * lip_t
                        * (0.14 + 0.86 * glare_angle_factor)
                        * p.glare_intensity.min(1.1);

                    let glare_weight =
                        (glare_angle_factor * glare_geo * 0.82 + lip_spec * 0.62).clamp(0.0, 0.96);

                    let glare_col = ColorRgb::new(
                        (refracted.r * 0.25 + 0.86).min(1.0),
                        (refracted.g * 0.25 + 0.88).min(1.0),
                        (refracted.b * 0.25 + 0.92).min(1.0),
                    )
                    .lerp(ctx.tint, p.tint_opacity * 0.25);
                    color = color.lerp(glare_col, glare_weight);
                }
            }

            // 6. Smooth sub-edge glass definition tucked gently inside the AA fringe (no harsh 1 px aliasing).
            if depth > 0.2 && depth < 2.6 {
                let t_in = ((depth - 0.2) * (1.0 / 0.8)).clamp(0.0, 1.0);
                let t_out = ((2.6 - depth) * (1.0 / 1.6)).clamp(0.0, 1.0);
                let dark_rim = t_in * t_out * (0.04 + 0.08 * luma);
                let keep = 1.0 - dark_rim;
                color = ColorRgb::new(color.r * keep, color.g * keep, color.b * keep);
            }

            // 7. 4x RGSS subpixel anti-aliasing composited seamlessly over the SHADOWED background
            //    (eliminates any white/jagged halo between the glass silhouette and its drop shadow).
            if d <= -1.15 {
                dst_row[x] = color.to_xrgb();
            } else {
                let coverage = subpixel_coverage_rgss4(fx, fy, local_shapes, p.blob_smoothness);
                if coverage <= 1e-4 {
                    dst_row[x] = shade_exterior_shadow(
                        bg_row[x],
                        d,
                        grad.y,
                        ctx.inv_shadow_expand,
                        p.shadow_opacity,
                        ctx.tint,
                    )
                    .to_xrgb();
                } else if coverage >= 0.9999 {
                    dst_row[x] = color.to_xrgb();
                } else {
                    let under = shade_exterior_shadow(
                        bg_row[x],
                        d,
                        grad.y,
                        ctx.inv_shadow_expand,
                        p.shadow_opacity,
                        ctx.tint,
                    );
                    dst_row[x] = under.lerp(color, coverage).to_xrgb();
                }
            }
        }
    }
}

/// Packs an un-premultiplied RGB color and alpha `[0, 1]` into premultiplied `0xAARRGGBB`.
#[inline]
pub fn pack_premul_argb(c: ColorRgb, alpha: f32) -> u32 {
    let a_f = alpha.clamp(0.0, 1.0);
    let a = (a_f * 255.0 + 0.5) as i32 as u32;
    let r = (c.r.clamp(0.0, 1.0) * a_f * 255.0 + 0.5) as i32 as u32;
    let g = (c.g.clamp(0.0, 1.0) * a_f * 255.0 + 0.5) as i32 as u32;
    let b = (c.b.clamp(0.0, 1.0) * a_f * 255.0 + 0.5) as i32 as u32;
    (a << 24) | (r << 16) | (g << 8) | b
}

/// Premultiplied Porter-Duff `source-over` compositing for `0xAARRGGBB` pixels.
#[inline]
pub fn blend_premul_over(dst: u32, src: u32) -> u32 {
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

    let oa = (sa + ((da * inv + 127) / 255)).min(255);
    let or = (sr + ((dr * inv + 127) / 255)).min(255);
    let og = (sg + ((dg * inv + 127) / 255)).min(255);
    let ob = (sb + ((db * inv + 127) / 255)).min(255);
    (oa << 24) | (or << 16) | (og << 8) | ob
}

/// Subtle continuous top-to-bottom 3D dome volume gradient (applied uniformly inside & rim).
#[inline]
fn apply_dome_volume(c: ColorRgb, v_norm: f32) -> ColorRgb {
    if v_norm < 0.0 {
        // Soft overhead sky lift on upper half of the convex glass dome.
        let lift = (-v_norm) * 0.045;
        ColorRgb::new(
            (c.r + (1.0 - c.r) * lift).min(1.0),
            (c.g + (1.0 - c.g) * lift).min(1.0),
            (c.b + (1.0 - c.b) * lift * 1.08).min(1.0),
        )
    } else {
        // Gentle cool depth shading toward lower belly of the glass slab.
        let shade = 1.0 - v_norm * 0.035;
        ColorRgb::new(c.r * shade, c.g * shade, c.b * (shade + v_norm * 0.012))
    }
}

#[inline]
fn sample_interior_direct(
    bg_px: u32,
    scratch: &BlurScratch,
    blur_mix: f32,
    fx: f32,
    fy: f32,
) -> ColorRgb {
    if blur_mix >= 0.999 {
        scratch.sample_bilinear(fx, fy)
    } else if blur_mix <= 0.001 {
        ColorRgb::from_xrgb(bg_px)
    } else {
        ColorRgb::from_xrgb(bg_px).lerp(scratch.sample_bilinear(fx, fy), blur_mix)
    }
}

#[inline]
fn fast_pow_glare(x: f32, exp: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    if (exp - 1.65).abs() < 0.08 {
        // Fast accurate x^1.65 ≈ x * (0.45 + 0.55 * x) in [0, 1] without powf.
        x * (0.45 + 0.55 * x)
    } else if (exp - 1.35).abs() < 0.06 {
        // Fast accurate x^1.35 ≈ x * (0.68 + 0.32 * x) in [0, 1] without powf.
        x * (0.68 + 0.32 * x)
    } else if (exp - 1.1).abs() < 0.06 {
        x * (0.9 + 0.1 * x)
    } else if (exp - 2.0).abs() < 1e-3 {
        x * x
    } else if (exp - 4.0).abs() < 1e-3 {
        let x2 = x * x;
        x2 * x2
    } else {
        x.powf(exp)
    }
}

#[inline]
fn sample_masked_bg(
    bg: &[u32],
    width: usize,
    height: usize,
    scratch: &BlurScratch,
    blur_mix: f32,
    fx: f32,
    fy: f32,
) -> ColorRgb {
    if blur_mix >= 0.999 {
        scratch.sample_bilinear(fx, fy)
    } else if blur_mix <= 0.001 {
        sample_bg_bilinear(bg, width, height, fx, fy)
    } else {
        let sharp = sample_bg_bilinear(bg, width, height, fx, fy);
        let blurred = scratch.sample_bilinear(fx, fy);
        sharp.lerp(blurred, blur_mix)
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn sample_masked_channel(
    bg: &[u32],
    width: usize,
    height: usize,
    scratch: &BlurScratch,
    blur_mix: f32,
    fx: f32,
    fy: f32,
    ch: usize,
    shift: u32,
) -> f32 {
    if blur_mix >= 0.999 {
        scratch.sample_channel_bilinear(fx, fy, ch)
    } else if blur_mix <= 0.001 {
        sample_bg_channel_bilinear(bg, width, height, fx, fy, shift)
    } else {
        let sharp = sample_bg_channel_bilinear(bg, width, height, fx, fy, shift);
        let blurred = scratch.sample_channel_bilinear(fx, fy, ch);
        sharp + (blurred - sharp) * blur_mix
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_step_bg(w: usize, h: usize) -> Vec<u32> {
        let mut bg = vec![0u32; w * h];
        for y in 0..h {
            for x in 0..w {
                bg[y * w + x] = if x < w / 2 { 0x00_00_00_00 } else { 0x00_FF_FF_FF };
            }
        }
        bg
    }

    #[test]
    fn gaussian_kernel_is_normalized_and_symmetric() {
        let (k, len) = build_gaussian_kernel(6.0, 6);
        assert_eq!(len, 13);
        let sum: f32 = k[..len].iter().sum();
        assert!((sum - 1.0).abs() < 1e-5, "sum={sum}");
        for i in 0..len / 2 {
            assert!((k[i] - k[len - 1 - i]).abs() < 1e-6);
        }
        assert!(k[len / 2] > k[0]);
    }

    #[test]
    fn blur_smooths_sharp_step_edge_inside_glass_only() {
        let (w, h) = (160, 120);
        let bg = make_step_bg(w, h);
        let mut dst = vec![0u32; w * h];

        let mut glass = TidalGlass::new(TidalGlassParams {
            blur_radius: 12.0,
            blur_mask_strength: 1.0,
            thickness: 0.0,
            dispersion: 0.0,
            fresnel_strength: 0.0,
            glare_intensity: 0.0,
            tint_opacity: 0.0,
            saturation: 1.0,
            shadow_opacity: 0.0,
            ..Default::default()
        });

        let shape = GlassShape::new(Vec2::new(80.0, 60.0), Vec2::new(40.0, 30.0), 4.0);
        glass.render_composited(&bg, &mut dst, w, h, &[shape]);

        let center_left = ColorRgb::from_xrgb(dst[60 * w + 78]);
        assert!(
            center_left.r > 0.15 && center_left.r < 0.85,
            "expected blurred mid-grey, got {}",
            center_left.r
        );

        assert_eq!(dst[5 * w + 79], 0x00_00_00_00);
        assert_eq!(dst[5 * w + 81], 0x00_FF_FF_FF);
    }

    #[test]
    fn tint_blends_inside_glass_and_preserves_exterior() {
        let (w, h) = (128, 128);
        let bg = vec![0x00_00_00_00; w * h];
        let mut dst = vec![0u32; w * h];

        let mut glass = TidalGlass::new(TidalGlassParams {
            blur_radius: 0.0,
            blur_mask_strength: 0.0,
            thickness: 0.0,
            fresnel_strength: 0.0,
            glare_intensity: 0.0,
            shadow_opacity: 0.0,
            tint_color: ColorRgb::new(1.0, 0.2, 0.4),
            tint_opacity: 0.5,
            ..Default::default()
        });
        let shape = GlassShape::new(Vec2::new(64.0, 64.0), Vec2::new(32.0, 32.0), 4.0);
        glass.render_composited(&bg, &mut dst, w, h, &[shape]);

        let center = ColorRgb::from_xrgb(dst[64 * w + 64]);
        assert!((center.r - 0.425).abs() < 0.02, "r={}", center.r);
        assert!((center.g - 0.085).abs() < 0.02, "g={}", center.g);
        assert!((center.b - 0.170).abs() < 0.02, "b={}", center.b);

        assert_eq!(dst[0], 0x00_00_00_00);
    }

    #[test]
    fn no_seam_discontinuity_at_bevel_interior_boundary() {
        let (w, h) = (200, 160);
        let bg = vec![0x00_30_50_80; w * h];
        let mut dst = vec![0u32; w * h];

        let mut glass = TidalGlass::new(TidalGlassParams::default());
        let shape = GlassShape::new(Vec2::new(100.0, 80.0), Vec2::new(60.0, 45.0), 4.0);
        glass.render_composited(&bg, &mut dst, w, h, &[shape]);

        let mut max_step = 0.0_f32;
        for x in 55..90 {
            let a = ColorRgb::from_xrgb(dst[80 * w + x]);
            let b = ColorRgb::from_xrgb(dst[80 * w + x + 1]);
            let diff = (a.r - b.r).abs().max((a.g - b.g).abs()).max((a.b - b.b).abs());
            max_step = max_step.max(diff);
        }
        assert!(
            max_step < 0.015,
            "detected visible inner seam across bevel boundary: max_step={max_step}"
        );
    }

    #[test]
    fn dispersion_splits_rgb_channels_across_high_contrast_edge() {
        let (w, h) = (160, 120);
        let bg = make_step_bg(w, h);
        let mut dst = vec![0u32; w * h];

        let mut glass = TidalGlass::new(TidalGlassParams {
            blur_radius: 0.0,
            blur_mask_strength: 0.0,
            ior: 1.55,
            thickness: 28.0,
            bevel_width: 24.0,
            dispersion: 0.25,
            fresnel_strength: 0.0,
            glare_intensity: 0.0,
            tint_opacity: 0.0,
            saturation: 1.0,
            shadow_opacity: 0.0,
            ..Default::default()
        });

        let shape = GlassShape::new(Vec2::new(106.0, 60.0), Vec2::new(40.0, 35.0), 4.0);
        glass.render_composited(&bg, &mut dst, w, h, &[shape]);

        let mut max_chroma_diff = 0.0_f32;
        for x in 66..95 {
            let c = ColorRgb::from_xrgb(dst[60 * w + x]);
            max_chroma_diff = max_chroma_diff.max((c.r - c.b).abs());
        }
        assert!(
            max_chroma_diff > 0.2,
            "expected visible R/B chromatic dispersion, got {max_chroma_diff}"
        );
    }

    #[test]
    fn glare_angle_controls_highlight_orientation() {
        let (w, h) = (160, 120);
        let bg = vec![0x00_20_20_20; w * h];
        let mut dst_a = vec![0u32; w * h];
        let mut dst_b = vec![0u32; w * h];

        let base = TidalGlassParams {
            blur_radius: 0.0,
            blur_mask_strength: 0.0,
            thickness: 0.0,
            fresnel_strength: 0.0,
            tint_opacity: 0.0,
            shadow_opacity: 0.0,
            glare_intensity: 1.0,
            glare_sharpness: 1.35,
            ..Default::default()
        };
        let shape = GlassShape::new(Vec2::new(80.0, 60.0), Vec2::new(40.0, 30.0), 4.0);

        let mut ga = TidalGlass::new(TidalGlassParams {
            glare_angle_deg: 0.0,
            ..base
        });
        ga.render_composited(&bg, &mut dst_a, w, h, &[shape]);

        let mut gb = TidalGlass::new(TidalGlassParams {
            glare_angle_deg: 90.0,
            ..base
        });
        gb.render_composited(&bg, &mut dst_b, w, h, &[shape]);

        let mut max_diff = 0.0_f32;
        for y in 30..45 {
            for x in 40..56 {
                let va = ColorRgb::from_xrgb(dst_a[y * w + x]).r;
                let vb = ColorRgb::from_xrgb(dst_b[y * w + x]).r;
                max_diff = max_diff.max((va - vb).abs());
            }
        }
        assert!(
            max_diff > 0.25,
            "expected glare rotation to strongly modulate corner brightness: max_diff={max_diff}"
        );
    }

    #[test]
    fn blob_smoothness_merges_two_nearby_shapes() {
        let shapes = [
            GlassShape::new(Vec2::new(60.0, 60.0), Vec2::new(20.0, 20.0), 4.0),
            GlassShape::new(Vec2::new(108.0, 60.0), Vec2::new(20.0, 20.0), 4.0),
        ];
        let d_unmerged = evaluate_blob_sdf(Vec2::new(84.0, 60.0), &shapes, 0.0);
        let d_merged = evaluate_blob_sdf(Vec2::new(84.0, 60.0), &shapes, 36.0);
        assert!(d_unmerged > 2.0, "d_unmerged={d_unmerged}");
        assert!(d_merged < 0.0, "expected merged bridge, got d_merged={d_merged}");
    }

    #[test]
    fn untrusted_nan_and_empty_inputs_never_panic() {
        let mut glass = TidalGlass::new(TidalGlassParams {
            blur_radius: f32::NAN,
            blur_mask_strength: f32::INFINITY,
            ior: f32::NEG_INFINITY,
            thickness: f32::NAN,
            bevel_width: -10.0,
            dispersion: f32::NAN,
            fresnel_strength: f32::INFINITY,
            glare_angle_deg: f32::NAN,
            glare_intensity: -5.0,
            glare_sharpness: 0.0,
            tint_color: ColorRgb::new(f32::NAN, -1.0, 99.0),
            tint_opacity: f32::NAN,
            saturation: f32::NAN,
            blob_smoothness: f32::INFINITY,
            shadow_opacity: f32::NAN,
        });
        let bg = vec![0x00_44_55_66; 64 * 64];
        let mut dst = vec![0u32; 64 * 64];
        let bad_shape = GlassShape::new(
            Vec2::new(f32::NAN, f32::INFINITY),
            Vec2::new(-5.0, f32::NAN),
            f32::NAN,
        );
        glass.render_composited(&bg, &mut dst, 64, 64, &[bad_shape]);
        glass.render_composited(&bg, &mut dst, 0, 0, &[]);
    }

    #[test]
    fn alpha_layer_produces_transparent_exterior_opaque_interior_and_translucent_shadow() {
        let (w, h) = (180, 120);
        let bg = vec![0x00_40_80_C0; w * h];
        let mut dst = vec![0u32; w * h];
        let mut glass = TidalGlass::default();
        let shape = GlassShape::new(Vec2::new(90.0, 60.0), Vec2::new(45.0, 24.0), 4.0);
        glass.render_alpha_layer(&bg, &mut dst, w, h, &[shape]);

        // Far corner must stay 100% transparent (alpha == 0).
        assert_eq!(dst[0] >> 24, 0);
        // Center of glass must be fully opaque (alpha == 255).
        assert_eq!(dst[60 * w + 90] >> 24, 255);
        // Just below glass bottom edge (y = 84 + 4 = 88): translucent floating shadow (0 < alpha < 255).
        let sh_alpha = dst[89 * w + 90] >> 24;
        assert!(sh_alpha > 0 && sh_alpha < 220, "sh_alpha={sh_alpha}");
    }

    #[test]
    fn deterministic_fuzz_sweep_over_parameters_and_shapes() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next_u32 = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as u32
        };
        let mut next_f32 = |lo: f32, hi: f32| {
            let t = (next_u32() & 0xFFFF) as f32 / 65535.0;
            lo + (hi - lo) * t
        };

        let (w, h) = (96, 72);
        let bg: Vec<u32> = (0..w * h)
            .map(|i| ((i as u32).wrapping_mul(2654435761)) & 0x00FF_FFFF)
            .collect();
        let mut dst = vec![0u32; w * h];
        let mut glass = TidalGlass::default();

        for _ in 0..128 {
            let params = TidalGlassParams {
                blur_radius: next_f32(-4.0, 40.0),
                blur_mask_strength: next_f32(-0.5, 1.5),
                ior: next_f32(0.5, 3.0),
                thickness: next_f32(-10.0, 80.0),
                bevel_width: next_f32(0.0, 120.0),
                dispersion: next_f32(-0.1, 0.5),
                fresnel_strength: next_f32(-0.2, 2.0),
                glare_angle_deg: next_f32(-720.0, 720.0),
                glare_intensity: next_f32(-0.2, 2.0),
                glare_sharpness: next_f32(0.1, 20.0),
                tint_color: ColorRgb::new(
                    next_f32(-0.2, 1.2),
                    next_f32(-0.2, 1.2),
                    next_f32(-0.2, 1.2),
                ),
                tint_opacity: next_f32(-0.2, 1.2),
                saturation: next_f32(0.0, 2.5),
                blob_smoothness: next_f32(-10.0, 120.0),
                shadow_opacity: next_f32(-0.1, 1.0),
            };
            glass.set_params(params);
            let shapes = [
                GlassShape::new(
                    Vec2::new(next_f32(-30.0, 120.0), next_f32(-30.0, 100.0)),
                    Vec2::new(next_f32(-5.0, 80.0), next_f32(-5.0, 80.0)),
                    next_f32(1.0, 18.0),
                ),
                GlassShape::new(
                    Vec2::new(next_f32(-30.0, 120.0), next_f32(-30.0, 100.0)),
                    Vec2::new(next_f32(-5.0, 60.0), next_f32(-5.0, 60.0)),
                    next_f32(1.0, 18.0),
                ),
            ];
            glass.render_composited(&bg, &mut dst, w, h, &shapes);
            assert!(dst.iter().all(|&px| (px >> 24) == 0));
        }
    }
}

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
    is_squircle2: bool,
    is_squircle3: bool,
    is_squircle4: bool,
}

#[inline]
fn fast_cbrt_pos(x: f32) -> f32 {
    if x <= 1e-30 {
        return 0.0;
    }
    // Kahan/IEEE-754 initial guess (~2% err) + 2 Newton-Raphson iterations -> full f32 precision,
    // eliminating the `libm::cbrtf` call that forces XMM register spills across the hot pixel loop!
    let mut y = f32::from_bits(x.to_bits() / 3 + 0x2a51_7d40);
    y = (2.0 * y + x / (y * y)) * (1.0 / 3.0);
    y = (2.0 * y + x / (y * y)) * (1.0 / 3.0);
    y
}

#[cold]
#[inline(never)]
fn sdf_superellipse_fallback(qx: f32, qy: f32, r: f32, exponent: f32, sx: f32, sy: f32) -> (f32, Vec2) {
    let (d, g) = sdf_superellipse_with_grad(Vec2::new(qx, qy), Vec2::new(r, r), exponent);
    (d, Vec2::new(sx * g.x, sy * g.y))
}

impl PreparedShape {
    #[inline]
    fn from_sanitized(s: GlassShape) -> Self {
        let a = s.half_size.x.max(2.0);
        let b = s.half_size.y.max(2.0);
        let r = s.corner_radius.clamp(0.0, a.min(b));
        let is_squircle2 = (s.exponent - 2.0).abs() < 1e-3;
        let is_circle = is_squircle2 && (a - b).abs() < 0.5 && (a - r) < 0.5;
        let is_squircle3 = (s.exponent - 3.0).abs() < 1e-3;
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
            is_squircle2,
            is_squircle3,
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

        if self.is_squircle2 && self.r >= 1.0 {
            let len = (qx * qx + qy * qy).sqrt().max(1e-6);
            let inv = len.recip();
            return (len - self.r, Vec2::new(sx * qx * inv, sy * qy * inv));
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

        if self.is_squircle3 && self.r >= 1.0 {
            let u = qx * self.inv_r;
            let v = qy * self.inv_r;
            let u2 = u * u;
            let v2 = v * v;
            let sum = u2 * u + v2 * v;
            let s = fast_cbrt_pos(sum);
            let s2 = s * s;
            let inv_g = (u2 * u2 + v2 * v2).sqrt().max(1e-6).recip();
            let d = (s - 1.0) * s2 * self.r * inv_g;
            return (d, Vec2::new(sx * u2 * inv_g, sy * v2 * inv_g));
        }

        if self.r < 1.0 {
            let len = (qx * qx + qy * qy).sqrt().max(1e-6);
            let inv = len.recip();
            return (len, Vec2::new(sx * qx * inv, sy * qy * inv));
        }

        sdf_superellipse_fallback(qx, qy, self.r, self.exponent, sx, sy)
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

    /// Shrinks the intermediate `buf_b` scratch buffer if it grew large (keeps `buf_a` intact).
    fn release_temp_buffer(&mut self) {
        if self.buf_b.capacity() > 32_768 {
            self.buf_b.clear();
            self.buf_b.shrink_to_fit();
        }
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
        // step smoothly to 2x (<= 7.5 px) and 4x (> 7.5 px, where Gaussian sigma >= 3.4 px
        // is well below 1/4 Nyquist, avoiding expensive 11-tap blur loops!).
        let scale = if blur_radius > 7.5 {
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

    /// Precomputes the Gaussian blur across a vertical band `[y0..y1]` of the canvas so
    /// subsequent animation frames reuse it with minimal `BlurScratch` RAM and zero recompute.
    pub fn prepare_backdrop_blur_band(
        &mut self,
        bg: &[u32],
        width: usize,
        height: usize,
        y0: usize,
        y1: usize,
    ) {
        let valid = width
            .checked_mul(height)
            .is_some_and(|n| n > 0 && bg.len() >= n);
        if !valid {
            return;
        }
        let y0 = y0.min(height.saturating_sub(1));
        let y1 = y1.clamp(y0 + 1, height);
        let p = self.params.sanitized();
        if p.blur_radius > 0.25 && p.blur_mask_strength > 0.005 {
            self.scratch.prepare_blur(
                bg,
                width,
                height,
                RoiRect {
                    x: 0,
                    y: y0,
                    w: width,
                    h: y1 - y0,
                },
                p.blur_radius,
            );
            // Release temporary vertical-pass scratch buffer when idle/cached (`buf_a` holds result).
            self.scratch.release_temp_buffer();
        }
    }

    /// Precomputes the Gaussian blur across the entire canvas once so subsequent animation frames
    /// with an unchanged backdrop can call `render_alpha_layer_with_prepared_blur` at ~3x speed.
    pub fn prepare_full_backdrop_blur(&mut self, bg: &[u32], width: usize, height: usize) {
        self.prepare_backdrop_blur_band(bg, width, height, 0, height);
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
        let max_rim_depth = p
            .bevel_width
            .max((1.0 + fresnel_hardness) / fresnel_slope)
            .max((1.0 + glare_hardness) / glare_slope)
            .max(14.0);
        let lip_clarity = (1.0 - (p.blur_radius - 2.0) * (1.0 / 6.0)).clamp(0.0, 1.0);
        let full_blur = blur_mix >= 0.999;

        let render_band = |band_y0: usize, dst_band: &mut [u32]| {
            const TILE: usize = 8;
            // Diagonal half-span of an 8x8 tile is `4 * sqrt(2) ~= 5.66 px`; 9.0 px gives ample
            // safety slack even under `smin_poly` smooth-min blending.
            const TILE_MARGIN: f32 = 9.0;
            let skip_thresh = shadow_radius + TILE_MARGIN;
            let shadow_only_thresh = 1.25 + TILE_MARGIN;
            let interior_thresh = -(max_rim_depth + TILE_MARGIN);
            let shape_cull_slack = p.blob_smoothness + TILE_MARGIN * 2.0;
            let band_rows = dst_band.len() / width;
            let band_y1 = band_y0 + band_rows;
            let one_minus_tint = 1.0 - tint_alpha;
            let tint_r_a = tint.r * tint_alpha;
            let tint_g_a = tint.g * tint_alpha;
            let tint_b_a = tint.b * tint_alpha;

            let mut tile_shapes = [active_shapes[0]; MAX_SHAPES];
            let mut tile_dists = [0.0_f32; MAX_SHAPES];

            let mut ty = band_y0;
            while ty < band_y1 {
                let ty_end = (ty + TILE).min(band_y1);
                let tcy = (ty + ty_end) as f32 * 0.5;
                let mut tx = shade_x0;
                while tx < shade_x1 {
                    let tx_end = (tx + TILE).min(shade_x1);
                    let tcx = (tx + tx_end) as f32 * 0.5;

                    // Evaluate shapes once at tile center for coarse rejection AND per-tile shape culling!
                    let mut d_min = f32::INFINITY;
                    let mut d_center = active_shapes[0].sdf_with_grad(tcx, tcy).0;
                    tile_dists[0] = d_center;
                    d_min = d_min.min(d_center);
                    for (i, shape) in active_shapes.iter().enumerate().skip(1) {
                        let di = shape.sdf_with_grad(tcx, tcy).0;
                        tile_dists[i] = di;
                        d_min = d_min.min(di);
                        d_center = smin_poly(d_center, di, p.blob_smoothness);
                    }

                    // 1. Coarse tile reject: completely outside shadow & glass -> skip all 64 px!
                    if d_center > skip_thresh {
                        tx = tx_end;
                        continue;
                    }

                    // Build compact local shape slice culling distant shapes (skips 2nd shape on ~75% of morph tiles!).
                    let local_shapes: &[PreparedShape] = if shape_count <= 1 {
                        active_shapes
                    } else {
                        let cutoff = d_min + shape_cull_slack;
                        let mut n_local = 0usize;
                        for i in 0..shape_count {
                            if tile_dists[i] <= cutoff {
                                tile_shapes[n_local] = active_shapes[i];
                                n_local += 1;
                            }
                        }
                        if n_local == 0 {
                            &active_shapes[..1]
                        } else {
                            &tile_shapes[..n_local]
                        }
                    };

                    // 2. Shadow-only exterior tile: coarse 3x3 SDF + bilinear interpolation (9 evals vs 64)!
                    if d_center > shadow_only_thresh {
                        if p.shadow_opacity > 0.005 {
                            let eval_shadow_alpha = |fx: f32, fy: f32| -> f32 {
                                let (d, grad) = evaluate_prepared_blob(
                                    fx,
                                    fy,
                                    local_shapes,
                                    p.blob_smoothness,
                                );
                                if d <= shadow_radius && d > 1.15 {
                                    let d_wide = (d - 8.0 * grad.y).max(0.0);
                                    let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
                                    let tc = (1.0 - d * 0.16).clamp(0.0, 1.0);
                                    (tw * tw * tw * 0.55 * p.shadow_opacity
                                        + tc * tc * 0.28 * p.shadow_opacity)
                                        .clamp(0.0, 0.72)
                                } else {
                                    0.0
                                }
                            };

                            if tx_end - tx == 8 && ty_end - ty == 8 {
                                let gx = [tx as f32 + 0.5, tx as f32 + 4.5, tx as f32 + 8.5];
                                let gy = [ty as f32 + 0.5, ty as f32 + 4.5, ty as f32 + 8.5];
                                let mut g = [[0.0_f32; 3]; 3];
                                let mut max_a = 0.0_f32;
                                for ry in 0..3 {
                                    for rx in 0..3 {
                                        let a = eval_shadow_alpha(gx[rx], gy[ry]);
                                        g[ry][rx] = a;
                                        max_a = max_a.max(a);
                                    }
                                }
                                if max_a > 1e-3 {
                                    for qy in 0..2 {
                                        let a00 = g[qy][0];
                                        let a10 = g[qy][1];
                                        let a20 = g[qy][2];
                                        let a01 = g[qy + 1][0];
                                        let a11 = g[qy + 1][1];
                                        let a21 = g[qy + 1][2];
                                        for ly in 0..4 {
                                            let y = ty + qy * 4 + ly;
                                            let v = ly as f32 * 0.25;
                                            let l0 = a00 + (a01 - a00) * v;
                                            let l1 = a10 + (a11 - a10) * v;
                                            let l2 = a20 + (a21 - a20) * v;
                                            let step0 = (l1 - l0) * 0.25;
                                            let step1 = (l2 - l1) * 0.25;
                                            let dst_row = &mut dst_band[(y - band_y0) * width
                                                ..(y - band_y0 + 1) * width];
                                            let mut cur = l0;
                                            for dst_px in &mut dst_row[tx..tx + 4] {
                                                if cur > 1e-3 {
                                                    let sh_px = ((cur * 255.0 + 0.5) as u32) << 24;
                                                    *dst_px = if *dst_px == 0 {
                                                        sh_px
                                                    } else {
                                                        blend_premul_over(*dst_px, sh_px)
                                                    };
                                                }
                                                cur += step0;
                                            }
                                            cur = l1;
                                            for dst_px in &mut dst_row[tx + 4..tx + 8] {
                                                if cur > 1e-3 {
                                                    let sh_px = ((cur * 255.0 + 0.5) as u32) << 24;
                                                    *dst_px = if *dst_px == 0 {
                                                        sh_px
                                                    } else {
                                                        blend_premul_over(*dst_px, sh_px)
                                                    };
                                                }
                                                cur += step1;
                                            }
                                        }
                                    }
                                }
                            } else {
                                for y in ty..ty_end {
                                    let fy = y as f32 + 0.5;
                                    let dst_row = &mut dst_band
                                        [(y - band_y0) * width..(y - band_y0 + 1) * width];
                                    for (x, dst_px) in
                                        dst_row.iter_mut().enumerate().take(tx_end).skip(tx)
                                    {
                                        let sh_alpha = eval_shadow_alpha(x as f32 + 0.5, fy);
                                        if sh_alpha > 1e-3 {
                                            let sh_px = ((sh_alpha * 255.0 + 0.5) as u32) << 24;
                                            *dst_px = if *dst_px == 0 {
                                                sh_px
                                            } else {
                                                blend_premul_over(*dst_px, sh_px)
                                            };
                                        }
                                    }
                                }
                            }
                        }
                        tx = tx_end;
                        continue;
                    }

                    // 3. Pure interior tile: zero SDF, hoisted scanline Y blur + linear lx + folded tint/dome!
                    if d_center < interior_thresh {
                        let lx_step = if dome_pull <= 1e-5 {
                            scratch.inv_scale
                        } else {
                            one_minus_pull * scratch.inv_scale
                        };
                        let sx_first = if dome_pull <= 1e-5 {
                            tx as f32 + 0.5
                        } else {
                            (tx as f32 + 0.5) * one_minus_pull + cx_bias
                        };
                        let lx_first = (sx_first - scratch.roi_x) * scratch.inv_scale
                            - scratch.sample_bias;
                        let lx_last = lx_first + lx_step * (tx_end - tx).saturating_sub(1) as f32;
                        let lx_in_bounds = lx_first >= 0.0 && lx_last < scratch.max_lx;

                        for y in ty..ty_end {
                            let fy = y as f32 + 0.5;
                            let sy_dome = fy * one_minus_pull + cy_bias;
                            let v_norm = ((fy - dome_cy) * inv_half_h).clamp(-1.0, 1.0);
                            let (scale_r, scale_g, scale_b, bias_r, bias_g, bias_b) =
                                if has_volume_depth {
                                    if v_norm < 0.0 {
                                        let lift = (-v_norm) * 0.045;
                                        let lift_b = lift * 1.08;
                                        let inv_l = 1.0 - lift;
                                        let inv_lb = 1.0 - lift_b;
                                        (
                                            one_minus_tint * inv_l,
                                            one_minus_tint * inv_l,
                                            one_minus_tint * inv_lb,
                                            tint_r_a * inv_l + lift,
                                            tint_g_a * inv_l + lift,
                                            tint_b_a * inv_lb + lift_b,
                                        )
                                    } else {
                                        let shade = 1.0 - v_norm * 0.035;
                                        let shade_b = shade + v_norm * 0.012;
                                        (
                                            one_minus_tint * shade,
                                            one_minus_tint * shade,
                                            one_minus_tint * shade_b,
                                            tint_r_a * shade,
                                            tint_g_a * shade,
                                            tint_b_a * shade_b,
                                        )
                                    }
                                } else {
                                    (
                                        one_minus_tint,
                                        one_minus_tint,
                                        one_minus_tint,
                                        tint_r_a,
                                        tint_g_a,
                                        tint_b_a,
                                    )
                                };

                            let dst_row =
                                &mut dst_band[(y - band_y0) * width..(y - band_y0 + 1) * width];

                            if full_blur {
                                let sample_y = if dome_pull <= 1e-5 { fy } else { sy_dome };
                                let ly = ((sample_y - scratch.roi_y) * scratch.inv_scale
                                    - scratch.sample_bias)
                                    .clamp(0.0, scratch.max_ly);
                                let y0 = ly as i32 as usize;
                                let y1 = (y0 + 1).min(scratch.ds_h - 1);
                                let wy = ly - y0 as f32;
                                let iwy = 1.0 - wy;
                                let r0 = &scratch.buf_a[y0 * scratch.ds_w..(y0 + 1) * scratch.ds_w];
                                let r1 = &scratch.buf_a[y1 * scratch.ds_w..(y1 + 1) * scratch.ds_w];
                                let max_x_idx = scratch.ds_w - 1;
                                let sr255 = scale_r * 255.0;
                                let sg255 = scale_g * 255.0;
                                let sb255 = scale_b * 255.0;
                                let br255 = bias_r * 255.0 + 0.5;
                                let bg255 = bias_g * 255.0 + 0.5;
                                let bb255 = bias_b * 255.0 + 0.5;

                                let mut lx = lx_first;
                                if lx_in_bounds {
                                    for dst_px in &mut dst_row[tx..tx_end] {
                                        let x0 = lx as i32 as usize;
                                        let x1 = x0 + 1;
                                        let wx = lx - x0 as f32;
                                        let iwx = 1.0 - wx;
                                        let w00 = iwx * iwy;
                                        let w10 = wx * iwy;
                                        let w01 = iwx * wy;
                                        let w11 = wx * wy;
                                        let p00 = r0[x0];
                                        let p10 = r0[x1];
                                        let p01 = r1[x0];
                                        let p11 = r1[x1];
                                        let mut r = p00[0] * w00
                                            + p10[0] * w10
                                            + p01[0] * w01
                                            + p11[0] * w11;
                                        let mut g = p00[1] * w00
                                            + p10[1] * w10
                                            + p01[1] * w01
                                            + p11[1] * w11;
                                        let mut b = p00[2] * w00
                                            + p10[2] * w10
                                            + p01[2] * w01
                                            + p11[2] * w11;
                                        if do_sat {
                                            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                                            r = (luma + (r - luma) * p.saturation).clamp(0.0, 1.0);
                                            g = (luma + (g - luma) * p.saturation).clamp(0.0, 1.0);
                                            b = (luma + (b - luma) * p.saturation).clamp(0.0, 1.0);
                                        }
                                        let ri = (r * sr255 + br255).clamp(0.0, 255.0) as i32 as u32;
                                        let gi = (g * sg255 + bg255).clamp(0.0, 255.0) as i32 as u32;
                                        let bi = (b * sb255 + bb255).clamp(0.0, 255.0) as i32 as u32;
                                        *dst_px = 0xFF00_0000 | (ri << 16) | (gi << 8) | bi;
                                        lx += lx_step;
                                    }
                                } else {
                                    for dst_px in &mut dst_row[tx..tx_end] {
                                        let lxc = lx.clamp(0.0, scratch.max_lx);
                                        let x0 = lxc as i32 as usize;
                                        let x1 = (x0 + 1).min(max_x_idx);
                                        let wx = lxc - x0 as f32;
                                        let iwx = 1.0 - wx;
                                        let w00 = iwx * iwy;
                                        let w10 = wx * iwy;
                                        let w01 = iwx * wy;
                                        let w11 = wx * wy;
                                        let p00 = r0[x0];
                                        let p10 = r0[x1];
                                        let p01 = r1[x0];
                                        let p11 = r1[x1];
                                        let mut r = p00[0] * w00
                                            + p10[0] * w10
                                            + p01[0] * w01
                                            + p11[0] * w11;
                                        let mut g = p00[1] * w00
                                            + p10[1] * w10
                                            + p01[1] * w01
                                            + p11[1] * w11;
                                        let mut b = p00[2] * w00
                                            + p10[2] * w10
                                            + p01[2] * w01
                                            + p11[2] * w11;
                                        if do_sat {
                                            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                                            r = (luma + (r - luma) * p.saturation).clamp(0.0, 1.0);
                                            g = (luma + (g - luma) * p.saturation).clamp(0.0, 1.0);
                                            b = (luma + (b - luma) * p.saturation).clamp(0.0, 1.0);
                                        }
                                        let ri = (r * sr255 + br255).clamp(0.0, 255.0) as i32 as u32;
                                        let gi = (g * sg255 + bg255).clamp(0.0, 255.0) as i32 as u32;
                                        let bi = (b * sb255 + bb255).clamp(0.0, 255.0) as i32 as u32;
                                        *dst_px = 0xFF00_0000 | (ri << 16) | (gi << 8) | bi;
                                        lx += lx_step;
                                    }
                                }
                            } else {
                                let bg_row = &bg[y * width..y * width + width];
                                for (x, dst_px) in
                                    dst_row.iter_mut().enumerate().take(tx_end).skip(tx)
                                {
                                    let fx = x as f32 + 0.5;
                                    let refracted = if dome_pull <= 1e-5 {
                                        sample_interior_direct(bg_row[x], scratch, blur_mix, fx, fy)
                                    } else {
                                        let sx_dome = fx * one_minus_pull + cx_bias;
                                        sample_masked_bg(
                                            bg, width, height, scratch, blur_mix, sx_dome, sy_dome,
                                        )
                                    };
                                    let v = if do_sat {
                                        refracted.boost_saturation(p.saturation)
                                    } else {
                                        refracted
                                    };
                                    *dst_px = 0xFF00_0000
                                        | ColorRgb::new(
                                            v.r * scale_r + bias_r,
                                            v.g * scale_g + bias_g,
                                            v.b * scale_b + bias_b,
                                        )
                                        .to_xrgb();
                                }
                            }
                        }
                        tx = tx_end;
                        continue;
                    }

                    // 4A. Exact 1D-hoisted Straight-Edge fast paths for single rounded squircle tiles!
                    //     Eliminates per-pixel SDF, LUT, Fresnel/Glare powers, and RGSS4 on ~78-88% of rim tiles.
                    if local_shapes.len() == 1
                        && full_blur
                        && !has_dispersion
                        && lip_clarity <= 1e-3
                        && !local_shapes[0].is_circle
                    {
                        let s = &local_shapes[0];
                        let tx_f0 = tx as f32 + 0.5;
                        let tx_f1 = (tx_end - 1) as f32 + 0.5;
                        let ty_f0 = ty as f32 + 0.5;
                        let ty_f1 = (ty_end - 1) as f32 + 0.5;

                        let max_qx = (tx_f0 - s.cx).abs().max((tx_f1 - s.cx).abs()) - s.inner_x;
                        let min_qy = if ty_f0 <= s.cy && ty_f1 >= s.cy {
                            -s.inner_y
                        } else {
                            (ty_f0 - s.cy).abs().min((ty_f1 - s.cy).abs()) - s.inner_y
                        };

                        // Top / Bottom straight edge: d & grad depend ONLY on y -> compute ALL optics ONCE per row!
                        if max_qx <= 0.0 && min_qy > max_qx && (ty_f0 > s.cy || ty_f1 < s.cy) {
                            let sy = if ty_f0 < s.cy { -1.0_f32 } else { 1.0_f32 };
                            let double_sin = -sin_phi;
                            let dark_arc = (0.5 - 0.5 * double_sin).clamp(0.0, 1.0);
                            let farside = (sy * primary_dir.y) < 0.0;
                            let side_gain = if farside { 1.2 * glare_opposite } else { 1.25 };
                            let angle_raw =
                                ((0.5 + 0.5 * double_sin) * side_gain * p.glare_intensity)
                                    .clamp(0.0, 1.0);
                            let glare_angle_factor =
                                fast_pow_glare(angle_raw, p.glare_sharpness);
                            let sky_t = (0.5 - sy * 0.5).clamp(0.0, 1.0);
                            let sky_col = ColorRgb::new(
                                (fresnel_col.r * (0.90 + 0.10 * sky_t)).min(1.0),
                                (fresnel_col.g * (0.93 + 0.07 * sky_t)).min(1.0),
                                (fresnel_col.b * (0.97 + 0.03 * sky_t)).min(1.0),
                            );
                            let lx_step = one_minus_pull * scratch.inv_scale;
                            let lx_first = ((tx_f0 * one_minus_pull + cx_bias) - scratch.roi_x)
                                * scratch.inv_scale
                                - scratch.sample_bias;
                            let max_x_idx = scratch.ds_w - 1;
                            let tir_thick = (p.thickness * (1.0 / 32.0)).min(1.2);

                            for y in ty..ty_end {
                                let fy = y as f32 + 0.5;
                                let d = (fy - s.cy).abs() - s.inner_y - s.r;
                                if d > shadow_radius {
                                    continue;
                                }
                                let dst_row = &mut dst_band
                                    [(y - band_y0) * width..(y - band_y0 + 1) * width];

                                // Row is pure drop shadow.
                                if d > 1.15 {
                                    if p.shadow_opacity > 0.005 {
                                        let d_wide = (d - 8.0 * sy).max(0.0);
                                        let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
                                        let tc = (1.0 - d * 0.16).clamp(0.0, 1.0);
                                        let sh_alpha = (tw * tw * tw * 0.55 * p.shadow_opacity
                                            + tc * tc * 0.28 * p.shadow_opacity)
                                            .clamp(0.0, 0.72);
                                        if sh_alpha > 1e-3 {
                                            let sh_px = ((sh_alpha * 255.0 + 0.5) as u32) << 24;
                                            for dst_px in &mut dst_row[tx..tx_end] {
                                                *dst_px = if *dst_px == 0 {
                                                    sh_px
                                                } else {
                                                    blend_premul_over(*dst_px, sh_px)
                                                };
                                            }
                                        }
                                    }
                                    continue;
                                }

                                let depth = (-d).max(0.0);
                                let sy_dome = fy * one_minus_pull + cy_bias;
                                let v_norm = ((fy - dome_cy) * inv_half_h).clamp(-1.0, 1.0);
                                let x_r = (1.0 - depth * inv_bevel).clamp(0.0, 1.0);
                                let edge_factor = if x_r > 1e-4 && p.thickness > 1e-3 {
                                    edge_lut.sample(x_r)
                                } else {
                                    0.0
                                };
                                let sample_y = sy_dome - sy * edge_factor * p.thickness;
                                let ly = ((sample_y - scratch.roi_y) * scratch.inv_scale
                                    - scratch.sample_bias)
                                    .clamp(0.0, scratch.max_ly);
                                let y0 = ly as i32 as usize;
                                let y1 = (y0 + 1).min(scratch.ds_h - 1);
                                let wy = ly - y0 as f32;
                                let iwy = 1.0 - wy;
                                let r0 = &scratch.buf_a[y0 * scratch.ds_w..(y0 + 1) * scratch.ds_w];
                                let r1 = &scratch.buf_a[y1 * scratch.ds_w..(y1 + 1) * scratch.ds_w];

                                let sat_eff = p.saturation + x_r * x_r * 0.20;
                                let tir_env = if p.thickness > 1e-3 && depth < 13.5 && depth > 0.5 {
                                    let t_in = ((depth - 0.5) * (1.0 / 3.3)).clamp(0.0, 1.0);
                                    let t_out = ((depth - 3.8) * (1.0 / 9.7)).clamp(0.0, 1.0);
                                    let env_in = t_in * t_in * (3.0 - 2.0 * t_in);
                                    let env_out = 1.0 - t_out * t_out * (3.0 - 2.0 * t_out);
                                    env_in * env_out * dark_arc * tir_thick
                                } else {
                                    0.0
                                };
                                let fresnel_base = if do_fresnel {
                                    let f_raw = (1.0 - depth * fresnel_slope + fresnel_hardness)
                                        .clamp(0.0, 1.0);
                                    if f_raw > 1e-3 {
                                        let f2 = f_raw * f_raw;
                                        f2 * f2 * f_raw * p.fresnel_strength
                                    } else {
                                        0.0
                                    }
                                } else {
                                    0.0
                                };
                                let glare_weight = if do_glare {
                                    let g_raw = (1.0 - depth * glare_slope + glare_hardness)
                                        .clamp(0.0, 1.0);
                                    if g_raw > 1e-3 {
                                        let g2 = g_raw * g_raw;
                                        let glare_geo = g2 * g2 * g_raw;
                                        let lip_t = (1.0 - depth * lip_inv_width).clamp(0.0, 1.0);
                                        let lip_spec = lip_t
                                            * lip_t
                                            * (0.14 + 0.86 * glare_angle_factor)
                                            * p.glare_intensity.min(1.1);
                                        (glare_angle_factor * glare_geo * 0.82 + lip_spec * 0.62)
                                            .clamp(0.0, 0.96)
                                    } else {
                                        0.0
                                    }
                                } else {
                                    0.0
                                };
                                let dark_rim_env = if depth > 0.2 && depth < 2.6 {
                                    let t_in = ((depth - 0.2) * (1.0 / 0.8)).clamp(0.0, 1.0);
                                    let t_out = ((2.6 - depth) * (1.0 / 1.6)).clamp(0.0, 1.0);
                                    t_in * t_out
                                } else {
                                    0.0
                                };
                                let cov = if d <= -1.15 {
                                    1.0
                                } else {
                                    (0.5 - d).clamp(0.0, 1.0)
                                };
                                let sh_px = if d > -1.15 && p.shadow_opacity > 0.005 {
                                    let d_pos = d.max(0.0);
                                    let d_wide = (d_pos - 8.0 * sy).max(0.0);
                                    let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
                                    let tc = (1.0 - d_pos * 0.16).clamp(0.0, 1.0);
                                    let a = (tw * tw * tw * 0.55 * p.shadow_opacity
                                        + tc * tc * 0.28 * p.shadow_opacity)
                                        .clamp(0.0, 0.72);
                                    if a > 1e-3 {
                                        ((a * 255.0 + 0.5) as u32) << 24
                                    } else {
                                        0
                                    }
                                } else {
                                    0
                                };

                                let mut lx = lx_first;
                                for dst_px in &mut dst_row[tx..tx_end] {
                                    let lxc = lx.clamp(0.0, scratch.max_lx);
                                    let x0 = lxc as i32 as usize;
                                    let x1 = (x0 + 1).min(max_x_idx);
                                    let wx = lxc - x0 as f32;
                                    let iwx = 1.0 - wx;
                                    let w00 = iwx * iwy;
                                    let w10 = wx * iwy;
                                    let w01 = iwx * wy;
                                    let w11 = wx * wy;
                                    let p00 = r0[x0];
                                    let p10 = r0[x1];
                                    let p01 = r1[x0];
                                    let p11 = r1[x1];
                                    let refracted = ColorRgb::new(
                                        p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
                                        p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
                                        p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
                                    );
                                    let luma = 0.2126 * refracted.r
                                        + 0.7152 * refracted.g
                                        + 0.0722 * refracted.b;
                                    let vibrant = if do_sat {
                                        ColorRgb::new(
                                            (luma + (refracted.r - luma) * sat_eff).clamp(0.0, 1.0),
                                            (luma + (refracted.g - luma) * sat_eff).clamp(0.0, 1.0),
                                            (luma + (refracted.b - luma) * sat_eff).clamp(0.0, 1.0),
                                        )
                                    } else {
                                        refracted
                                    };
                                    let mut color = vibrant.lerp(tint, tint_alpha);
                                    if has_volume_depth {
                                        color = apply_dome_volume(color, v_norm);
                                    }
                                    if tir_env > 0.0 {
                                        let keep = 1.0 - tir_env * (0.06 + 0.10 * luma);
                                        color = ColorRgb::new(
                                            color.r * keep,
                                            color.g * keep,
                                            color.b * keep,
                                        );
                                    }
                                    if fresnel_base > 0.0 {
                                        let w = (fresnel_base * (0.78 - 0.18 * luma)).clamp(0.0, 0.88);
                                        color = color.lerp(sky_col, w);
                                    }
                                    if glare_weight > 0.0 {
                                        let glare_col = ColorRgb::new(
                                            (refracted.r * 0.25 + 0.86).min(1.0),
                                            (refracted.g * 0.25 + 0.88).min(1.0),
                                            (refracted.b * 0.25 + 0.92).min(1.0),
                                        )
                                        .lerp(tint, p.tint_opacity * 0.25);
                                        color = color.lerp(glare_col, glare_weight);
                                    }
                                    if dark_rim_env > 0.0 {
                                        let keep = 1.0 - dark_rim_env * (0.04 + 0.08 * luma);
                                        color = ColorRgb::new(
                                            color.r * keep,
                                            color.g * keep,
                                            color.b * keep,
                                        );
                                    }
                                    if cov >= 0.999 {
                                        *dst_px = 0xFF00_0000 | color.to_xrgb();
                                    } else {
                                        let mut out = *dst_px;
                                        if sh_px != 0 {
                                            out = if out == 0 {
                                                sh_px
                                            } else {
                                                blend_premul_over(out, sh_px)
                                            };
                                        }
                                        if cov > 1e-4 {
                                            out = blend_premul_over(
                                                out,
                                                pack_premul_argb(color, cov),
                                            );
                                        }
                                        *dst_px = out;
                                    }
                                    lx += lx_step;
                                }
                            }
                            tx = tx_end;
                            continue;
                        }

                        // Left / Right straight edge: d & grad depend ONLY on x -> precompute 8 columns ONCE per tile!
                        let max_qy = (ty_f0 - s.cy).abs().max((ty_f1 - s.cy).abs()) - s.inner_y;
                        let min_qx = if tx_f0 <= s.cx && tx_f1 >= s.cx {
                            -s.inner_x
                        } else {
                            (tx_f0 - s.cx).abs().min((tx_f1 - s.cx).abs()) - s.inner_x
                        };
                        if max_qy <= 0.0 && min_qx > max_qy && (tx_f0 > s.cx || tx_f1 < s.cx) {
                            let sx = if tx_f0 < s.cx { -1.0_f32 } else { 1.0_f32 };
                            let double_sin = sin_phi;
                            let dark_arc = (0.5 - 0.5 * double_sin).clamp(0.0, 1.0);
                            let farside = (sx * primary_dir.x) < 0.0;
                            let side_gain = if farside { 1.2 * glare_opposite } else { 1.25 };
                            let angle_raw =
                                ((0.5 + 0.5 * double_sin) * side_gain * p.glare_intensity)
                                    .clamp(0.0, 1.0);
                            let glare_angle_factor =
                                fast_pow_glare(angle_raw, p.glare_sharpness);
                            let sky_col = ColorRgb::new(
                                (fresnel_col.r * 0.95).min(1.0),
                                (fresnel_col.g * 0.965).min(1.0),
                                (fresnel_col.b * 0.985).min(1.0),
                            );
                            let tir_thick = (p.thickness * (1.0 / 32.0)).min(1.2);
                            let max_x_idx = scratch.ds_w - 1;

                            #[derive(Clone, Copy)]
                            struct ColOptics {
                                mode: u8, // 0 = skip, 1 = shadow_only, 2 = glass
                                x0: usize,
                                x1: usize,
                                wx: f32,
                                sat_eff: f32,
                                tir_env: f32,
                                fresnel_base: f32,
                                glare_weight: f32,
                                dark_rim_env: f32,
                                cov: f32,
                                sh_px: u32,
                            }
                            let mut cols = [ColOptics {
                                mode: 0,
                                x0: 0,
                                x1: 0,
                                wx: 0.0,
                                sat_eff: 1.0,
                                tir_env: 0.0,
                                fresnel_base: 0.0,
                                glare_weight: 0.0,
                                dark_rim_env: 0.0,
                                cov: 0.0,
                                sh_px: 0,
                            }; 8];

                            let n_cols = tx_end - tx;
                            for (ci, col) in cols.iter_mut().enumerate().take(n_cols) {
                                let fx = (tx + ci) as f32 + 0.5;
                                let d = (fx - s.cx).abs() - s.inner_x - s.r;
                                if d > shadow_radius {
                                    continue;
                                }
                                if d > 1.15 {
                                    if p.shadow_opacity > 0.005 {
                                        let tw = (1.0 - d * inv_shadow_expand).clamp(0.0, 1.0);
                                        let tc = (1.0 - d * 0.16).clamp(0.0, 1.0);
                                        let a = (tw * tw * tw * 0.55 * p.shadow_opacity
                                            + tc * tc * 0.28 * p.shadow_opacity)
                                            .clamp(0.0, 0.72);
                                        if a > 1e-3 {
                                            col.mode = 1;
                                            col.sh_px = ((a * 255.0 + 0.5) as u32) << 24;
                                        }
                                    }
                                    continue;
                                }
                                let depth = (-d).max(0.0);
                                let x_r = (1.0 - depth * inv_bevel).clamp(0.0, 1.0);
                                let edge_factor = if x_r > 1e-4 && p.thickness > 1e-3 {
                                    edge_lut.sample(x_r)
                                } else {
                                    0.0
                                };
                                let sample_x = fx * one_minus_pull + cx_bias
                                    - sx * edge_factor * p.thickness;
                                let lxc = ((sample_x - scratch.roi_x) * scratch.inv_scale
                                    - scratch.sample_bias)
                                    .clamp(0.0, scratch.max_lx);
                                let x0 = lxc as i32 as usize;
                                col.mode = 2;
                                col.x0 = x0;
                                col.x1 = (x0 + 1).min(max_x_idx);
                                col.wx = lxc - x0 as f32;
                                col.sat_eff = p.saturation + x_r * x_r * 0.20;
                                col.tir_env = if p.thickness > 1e-3 && depth < 13.5 && depth > 0.5 {
                                    let t_in = ((depth - 0.5) * (1.0 / 3.3)).clamp(0.0, 1.0);
                                    let t_out = ((depth - 3.8) * (1.0 / 9.7)).clamp(0.0, 1.0);
                                    let env_in = t_in * t_in * (3.0 - 2.0 * t_in);
                                    let env_out = 1.0 - t_out * t_out * (3.0 - 2.0 * t_out);
                                    env_in * env_out * dark_arc * tir_thick
                                } else {
                                    0.0
                                };
                                col.fresnel_base = if do_fresnel {
                                    let f_raw = (1.0 - depth * fresnel_slope + fresnel_hardness)
                                        .clamp(0.0, 1.0);
                                    if f_raw > 1e-3 {
                                        let f2 = f_raw * f_raw;
                                        f2 * f2 * f_raw * p.fresnel_strength
                                    } else {
                                        0.0
                                    }
                                } else {
                                    0.0
                                };
                                col.glare_weight = if do_glare {
                                    let g_raw = (1.0 - depth * glare_slope + glare_hardness)
                                        .clamp(0.0, 1.0);
                                    if g_raw > 1e-3 {
                                        let g2 = g_raw * g_raw;
                                        let glare_geo = g2 * g2 * g_raw;
                                        let lip_t = (1.0 - depth * lip_inv_width).clamp(0.0, 1.0);
                                        let lip_spec = lip_t
                                            * lip_t
                                            * (0.14 + 0.86 * glare_angle_factor)
                                            * p.glare_intensity.min(1.1);
                                        (glare_angle_factor * glare_geo * 0.82 + lip_spec * 0.62)
                                            .clamp(0.0, 0.96)
                                    } else {
                                        0.0
                                    }
                                } else {
                                    0.0
                                };
                                col.dark_rim_env = if depth > 0.2 && depth < 2.6 {
                                    let t_in = ((depth - 0.2) * (1.0 / 0.8)).clamp(0.0, 1.0);
                                    let t_out = ((2.6 - depth) * (1.0 / 1.6)).clamp(0.0, 1.0);
                                    t_in * t_out
                                } else {
                                    0.0
                                };
                                col.cov = if d <= -1.15 {
                                    1.0
                                } else {
                                    (0.5 - d).clamp(0.0, 1.0)
                                };
                                col.sh_px = if d > -1.15 && p.shadow_opacity > 0.005 {
                                    let d_pos = d.max(0.0);
                                    let tw = (1.0 - d_pos * inv_shadow_expand).clamp(0.0, 1.0);
                                    let tc = (1.0 - d_pos * 0.16).clamp(0.0, 1.0);
                                    let a = (tw * tw * tw * 0.55 * p.shadow_opacity
                                        + tc * tc * 0.28 * p.shadow_opacity)
                                        .clamp(0.0, 0.72);
                                    if a > 1e-3 {
                                        ((a * 255.0 + 0.5) as u32) << 24
                                    } else {
                                        0
                                    }
                                } else {
                                    0
                                };
                            }

                            for y in ty..ty_end {
                                let fy = y as f32 + 0.5;
                                let sy_dome = fy * one_minus_pull + cy_bias;
                                let v_norm = ((fy - dome_cy) * inv_half_h).clamp(-1.0, 1.0);
                                let ly = ((sy_dome - scratch.roi_y) * scratch.inv_scale
                                    - scratch.sample_bias)
                                    .clamp(0.0, scratch.max_ly);
                                let y0 = ly as i32 as usize;
                                let y1 = (y0 + 1).min(scratch.ds_h - 1);
                                let wy = ly - y0 as f32;
                                let iwy = 1.0 - wy;
                                let r0 = &scratch.buf_a[y0 * scratch.ds_w..(y0 + 1) * scratch.ds_w];
                                let r1 = &scratch.buf_a[y1 * scratch.ds_w..(y1 + 1) * scratch.ds_w];
                                let dst_row = &mut dst_band
                                    [(y - band_y0) * width..(y - band_y0 + 1) * width];

                                for (ci, dst_px) in dst_row[tx..tx_end].iter_mut().enumerate() {
                                    let c = &cols[ci];
                                    if c.mode == 0 {
                                        continue;
                                    }
                                    if c.mode == 1 {
                                        *dst_px = if *dst_px == 0 {
                                            c.sh_px
                                        } else {
                                            blend_premul_over(*dst_px, c.sh_px)
                                        };
                                        continue;
                                    }
                                    let iwx = 1.0 - c.wx;
                                    let w00 = iwx * iwy;
                                    let w10 = c.wx * iwy;
                                    let w01 = iwx * wy;
                                    let w11 = c.wx * wy;
                                    let p00 = r0[c.x0];
                                    let p10 = r0[c.x1];
                                    let p01 = r1[c.x0];
                                    let p11 = r1[c.x1];
                                    let refracted = ColorRgb::new(
                                        p00[0] * w00 + p10[0] * w10 + p01[0] * w01 + p11[0] * w11,
                                        p00[1] * w00 + p10[1] * w10 + p01[1] * w01 + p11[1] * w11,
                                        p00[2] * w00 + p10[2] * w10 + p01[2] * w01 + p11[2] * w11,
                                    );
                                    let luma = 0.2126 * refracted.r
                                        + 0.7152 * refracted.g
                                        + 0.0722 * refracted.b;
                                    let vibrant = if do_sat {
                                        ColorRgb::new(
                                            (luma + (refracted.r - luma) * c.sat_eff)
                                                .clamp(0.0, 1.0),
                                            (luma + (refracted.g - luma) * c.sat_eff)
                                                .clamp(0.0, 1.0),
                                            (luma + (refracted.b - luma) * c.sat_eff)
                                                .clamp(0.0, 1.0),
                                        )
                                    } else {
                                        refracted
                                    };
                                    let mut color = vibrant.lerp(tint, tint_alpha);
                                    if has_volume_depth {
                                        color = apply_dome_volume(color, v_norm);
                                    }
                                    if c.tir_env > 0.0 {
                                        let keep = 1.0 - c.tir_env * (0.06 + 0.10 * luma);
                                        color = ColorRgb::new(
                                            color.r * keep,
                                            color.g * keep,
                                            color.b * keep,
                                        );
                                    }
                                    if c.fresnel_base > 0.0 {
                                        let w =
                                            (c.fresnel_base * (0.78 - 0.18 * luma)).clamp(0.0, 0.88);
                                        color = color.lerp(sky_col, w);
                                    }
                                    if c.glare_weight > 0.0 {
                                        let glare_col = ColorRgb::new(
                                            (refracted.r * 0.25 + 0.86).min(1.0),
                                            (refracted.g * 0.25 + 0.88).min(1.0),
                                            (refracted.b * 0.25 + 0.92).min(1.0),
                                        )
                                        .lerp(tint, p.tint_opacity * 0.25);
                                        color = color.lerp(glare_col, c.glare_weight);
                                    }
                                    if c.dark_rim_env > 0.0 {
                                        let keep = 1.0 - c.dark_rim_env * (0.04 + 0.08 * luma);
                                        color = ColorRgb::new(
                                            color.r * keep,
                                            color.g * keep,
                                            color.b * keep,
                                        );
                                    }
                                    if c.cov >= 0.999 {
                                        *dst_px = 0xFF00_0000 | color.to_xrgb();
                                    } else {
                                        let mut out = *dst_px;
                                        if c.sh_px != 0 {
                                            out = if out == 0 {
                                                c.sh_px
                                            } else {
                                                blend_premul_over(out, c.sh_px)
                                            };
                                        }
                                        if c.cov > 1e-4 {
                                            out = blend_premul_over(
                                                out,
                                                pack_premul_argb(color, c.cov),
                                            );
                                        }
                                        *dst_px = out;
                                    }
                                }
                            }
                            tx = tx_end;
                            continue;
                        }
                    }

                    // 4B. General curved corner & multi-shape `smin_poly` boundary tile: exact Snell + AA.
                    for y in ty..ty_end {
                        let fy = y as f32 + 0.5;
                        let sy_dome = fy * one_minus_pull + cy_bias;
                        let v_norm = ((fy - dome_cy) * inv_half_h).clamp(-1.0, 1.0);
                        let bg_row = &bg[y * width..y * width + width];
                        let dst_row =
                            &mut dst_band[(y - band_y0) * width..(y - band_y0 + 1) * width];

                        for x in tx..tx_end {
                            let fx = x as f32 + 0.5;
                            let (d, grad) =
                                evaluate_prepared_blob(fx, fy, local_shapes, p.blob_smoothness);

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
                                        let sh_px = ((sh_alpha * 255.0 + 0.5) as u32) << 24;
                                        if dst_row[x] == 0 {
                                            dst_row[x] = sh_px;
                                        } else {
                                            dst_row[x] = blend_premul_over(dst_row[x], sh_px);
                                        }
                                    }
                                }
                                continue;
                            }

                            let depth = (-d).max(0.0);
                            let sx_dome = fx * one_minus_pull + cx_bias;

                            // Per-pixel interior fast-exit inside boundary tiles (skips rim math!).
                            if depth >= max_rim_depth && d <= -1.15 {
                                let refracted = if dome_pull <= 1e-5 {
                                    if full_blur {
                                        scratch.sample_bilinear(fx, fy)
                                    } else {
                                        sample_interior_direct(bg_row[x], scratch, blur_mix, fx, fy)
                                    }
                                } else if full_blur {
                                    scratch.sample_bilinear(sx_dome, sy_dome)
                                } else {
                                    sample_masked_bg(
                                        bg, width, height, scratch, blur_mix, sx_dome, sy_dome,
                                    )
                                };
                                let vibrant = if do_sat {
                                    refracted.boost_saturation(p.saturation)
                                } else {
                                    refracted
                                };
                                let mut color = vibrant.lerp(tint, tint_alpha);
                                if has_volume_depth {
                                    color = apply_dome_volume(color, v_norm);
                                }
                                dst_row[x] = 0xFF00_0000 | color.to_xrgb();
                                continue;
                            }

                            let x_r = (1.0 - depth * inv_bevel).clamp(0.0, 1.0);
                            let edge_factor = if x_r > 1e-4 && p.thickness > 1e-3 {
                                edge_lut.sample(x_r)
                            } else {
                                0.0
                            };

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
                                    sample_masked_bg(
                                        bg, width, height, scratch, blur_mix, sx_dome, sy_dome,
                                    )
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

                            let luma =
                                0.2126 * refracted.r + 0.7152 * refracted.g + 0.0722 * refracted.b;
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
                                let f_raw =
                                    (1.0 - depth * fresnel_slope + fresnel_hardness).clamp(0.0, 1.0);
                                if f_raw > 1e-3 {
                                    let f2 = f_raw * f_raw;
                                    let fresnel_factor = f2 * f2 * f_raw;
                                    let sky_t = (0.5 - grad.y * 0.5).clamp(0.0, 1.0);
                                    let sky_col = ColorRgb::new(
                                        (fresnel_col.r * (0.90 + 0.10 * sky_t)).min(1.0),
                                        (fresnel_col.g * (0.93 + 0.07 * sky_t)).min(1.0),
                                        (fresnel_col.b * (0.97 + 0.03 * sky_t)).min(1.0),
                                    );
                                    let w = (fresnel_factor
                                        * p.fresnel_strength
                                        * (0.78 - 0.18 * luma))
                                        .clamp(0.0, 0.88);
                                    color = color.lerp(sky_col, w);
                                }
                            }

                            if do_glare {
                                let g_raw =
                                    (1.0 - depth * glare_slope + glare_hardness).clamp(0.0, 1.0);
                                if g_raw > 1e-3 {
                                    let g2 = g_raw * g_raw;
                                    let glare_geo = g2 * g2 * g_raw;
                                    let wave = 0.5 + 0.5 * double_sin;
                                    let farside = grad.dot(primary_dir) < 0.0;
                                    let side_gain =
                                        if farside { 1.2 * glare_opposite } else { 1.25 };
                                    let angle_raw =
                                        (wave * side_gain * p.glare_intensity).clamp(0.0, 1.0);
                                    let glare_angle_factor =
                                        fast_pow_glare(angle_raw, p.glare_sharpness);

                                    let lip_t = (1.0 - depth * lip_inv_width).clamp(0.0, 1.0);
                                    let lip_spec = lip_t
                                        * lip_t
                                        * (0.14 + 0.86 * glare_angle_factor)
                                        * p.glare_intensity.min(1.1);
                                    let glare_weight = (glare_angle_factor * glare_geo * 0.82
                                        + lip_spec * 0.62)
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
                                let cov = if local_shapes.len() == 1 {
                                    (0.5 - d).clamp(0.0, 1.0)
                                } else {
                                    subpixel_coverage_rgss4(
                                        fx,
                                        fy,
                                        local_shapes,
                                        p.blob_smoothness,
                                    )
                                };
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
                                    let sh_px = ((sh_alpha * 255.0 + 0.5) as u32) << 24;
                                    out = if out == 0 {
                                        sh_px
                                    } else {
                                        blend_premul_over(out, sh_px)
                                    };
                                }
                                if cov > 1e-4 {
                                    out = blend_premul_over(out, pack_premul_argb(color, cov));
                                }
                                dst_row[x] = out;
                            }
                        }
                    }

                    tx = tx_end;
                }
                ty = ty_end;
            }
        };

        let shade_rows = shade_y1 - shade_y0;
        let shade_pixels = shade_rows * (shade_x1 - shade_x0);
        // On Windows, spawning OS threads via `std::thread::scope` costs ~1–2 ms per frame.
        // Only spawn worker threads for large canvases (>= 180k shaded pixels); compact chrome
        // surfaces like the Dock pill (~45k px) run faster & jitter-free on 1 hot core (< 0.6 ms).
        let num_threads = if shade_pixels >= 180_000 && shade_rows >= 64 {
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

    /// Bakes a stationary achromatic glass surface + premultiplied foreground overlay into an
    /// ultra-fast integer `BakedGlassLayer` (`~0.15-0.25 ms` per 120 Hz live backdrop frame!).
    ///
    /// Returns `false` if parameters require chromatic dispersion (`dispersion > 1e-4`) or
    /// inputs are invalid, allowing the caller to fall back seamlessly to `render_alpha_layer`.
    pub fn bake_alpha_layer(
        &mut self,
        width: usize,
        height: usize,
        shapes: &[GlassShape],
        overlay_premul: &[u32],
        out: &mut BakedGlassLayer,
    ) -> bool {
        let total = match width.checked_mul(height) {
            Some(n) if n > 0 && overlay_premul.len() >= n => n,
            _ => return false,
        };
        if shapes.is_empty() {
            return false;
        }
        let p = self.params.sanitized();
        if p.dispersion > 1e-4 {
            return false;
        }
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
            return false;
        }

        // Compute tight blur ROI covering the glass pill + refraction/kernel margin.
        let use_blur = p.blur_radius > 0.25 && p.blur_mask_strength > 0.005;
        let scale = if !use_blur {
            1
        } else if p.blur_radius > 7.5 {
            4
        } else if p.blur_radius > 3.5 {
            2
        } else {
            1
        };
        let glass_pad = (p.blob_smoothness * 0.45 + p.blur_radius * 2.5 + 14.0).ceil();
        let roi_x0 = (min_x - glass_pad).floor().max(0.0) as usize;
        let roi_y0 = (min_y - glass_pad).floor().max(0.0) as usize;
        let roi_x1 = (max_x + glass_pad).ceil().min(width as f32).max(0.0) as usize;
        let roi_y1 = (max_y + glass_pad).ceil().min(height as f32).max(0.0) as usize;
        let roi_w = roi_x1.saturating_sub(roi_x0).max(scale * 2);
        let roi_h = roi_y1.saturating_sub(roi_y0).max(scale * 2);
        let ds_w = roi_w.div_ceil(scale).max(2);
        let ds_h = roi_h.div_ceil(scale).max(2);
        let inv_scale = (scale as f32).recip();
        let sample_bias = (scale as f32 - 1.0) * 0.25 * inv_scale;

        let (blur_radius_taps, blur_weights_q10) = if use_blur {
            let eff_radius = p.blur_radius * inv_scale;
            let r = (eff_radius.ceil() as usize).clamp(1, MAX_KERNEL_RADIUS);
            let (wf, k_len) = build_gaussian_kernel(eff_radius, r);
            let mut wq = [0u32; MAX_KERNEL_LEN];
            let mut sum = 0u32;
            for i in 0..k_len {
                let v = (wf[i] * 1024.0).round() as u32;
                wq[i] = v;
                sum += v;
            }
            // Guarantee exact sum == 1024 by folding rounding delta into center tap.
            if sum > 1024 {
                wq[r] = wq[r].saturating_sub(sum - 1024);
            } else {
                wq[r] += 1024 - sum;
            }
            (r, wq)
        } else {
            (0, [0u32; MAX_KERNEL_LEN])
        };

        out.width = width;
        out.height = height;
        out.roi_x = roi_x0;
        out.roi_y = roi_y0;
        out.roi_w = roi_w;
        out.roi_h = roi_h;
        out.scale = scale;
        out.ds_w = ds_w;
        out.ds_h = ds_h;
        out.blur_radius_taps = blur_radius_taps;
        out.blur_weights_q10 = blur_weights_q10;
        out.static_buf.resize(total, 0);
        out.static_buf[..total].copy_from_slice(&overlay_premul[..total]);
        out.pixels.clear();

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
        let tint = p.tint_color;
        let tint_alpha = p.tint_opacity * 0.85;
        let do_sat = (p.saturation - 1.0).abs() > 1e-3;
        let do_fresnel = p.fresnel_strength > 1e-4;
        let do_glare = p.glare_intensity > 1e-4;
        let inv_shadow_expand = shadow_expand.recip();
        let fresnel_col = ColorRgb::WHITE.lerp(tint, p.tint_opacity * 0.35);
        let glare_base = ColorRgb::new(0.95, 0.96, 0.98).lerp(tint, p.tint_opacity * 0.25);

        let one_minus_pull = 1.0 - dome_pull;
        let cx_bias = dome_cx * dome_pull;
        let cy_bias = dome_cy * dome_pull;
        let max_lx = (ds_w - 1) as f32;
        let max_ly = (ds_h - 1) as f32;
        let rep_luma = 0.45_f32;

        for y in shade_y0..shade_y1 {
            let fy = y as f32 + 0.5;
            let sy_dome = fy * one_minus_pull + cy_bias;
            let v_norm = ((fy - dome_cy) * inv_half_h).clamp(-1.0, 1.0);
            let row_off = y * width;

            for x in shade_x0..shade_x1 {
                let idx = row_off + x;
                let ov_px = overlay_premul[idx];
                let ov_a_u8 = (ov_px >> 24) & 0xFF;

                // 100% opaque foreground pixel (e.g. icon body): already in `static_buf`, skip glass!
                if ov_a_u8 == 255 {
                    continue;
                }

                let fx = x as f32 + 0.5;
                let (d, grad) =
                    evaluate_prepared_blob(fx, fy, active_shapes, p.blob_smoothness);

                if d > shadow_radius {
                    continue;
                }

                // Pure floating drop shadow outside the glass silhouette -> bake into `static_buf`!
                if d > 1.15 {
                    if p.shadow_opacity > 0.005 {
                        let d_wide = (d - 8.0 * grad.y).max(0.0);
                        let tw = (1.0 - d_wide * inv_shadow_expand).clamp(0.0, 1.0);
                        let tc = (1.0 - d * 0.16).clamp(0.0, 1.0);
                        let sh_alpha = (tw * tw * tw * 0.55 * p.shadow_opacity
                            + tc * tc * 0.28 * p.shadow_opacity)
                            .clamp(0.0, 0.72);
                        if sh_alpha > 1e-3 {
                            let sh_px = pack_premul_argb(ColorRgb::BLACK, sh_alpha);
                            out.static_buf[idx] = blend_premul_over(sh_px, ov_px);
                        }
                    }
                    continue;
                }

                let depth = (-d).max(0.0);
                let sx_dome = fx * one_minus_pull + cx_bias;
                let x_r = (1.0 - depth * inv_bevel).clamp(0.0, 1.0);
                let edge_factor = if x_r > 1e-4 && p.thickness > 1e-3 {
                    self.edge_lut.sample(x_r)
                } else {
                    0.0
                };

                let (sx, sy) = if edge_factor <= 1e-4 {
                    if dome_pull <= 1e-5 {
                        (fx, fy)
                    } else {
                        (sx_dome, sy_dome)
                    }
                } else {
                    let disp_mag = edge_factor * p.thickness;
                    (sx_dome - grad.x * disp_mag, sy_dome - grad.y * disp_mag)
                };

                // Convert `(sx, sy)` into fixed-point Q12.4 sample index + weights in `blur_buf`.
                let lx = ((sx - roi_x0 as f32) * inv_scale - sample_bias).clamp(0.0, max_lx);
                let ly = ((sy - roi_y0 as f32) * inv_scale - sample_bias).clamp(0.0, max_ly);
                let fx_q4 = (lx * 16.0).round() as usize;
                let fy_q4 = (ly * 16.0).round() as usize;
                let ix0 = (fx_q4 >> 4).min(ds_w - 2);
                let iy0 = (fy_q4 >> 4).min(ds_h - 2);
                let wx = fx_q4.saturating_sub(ix0 << 4).min(16) as u8;
                let wy = fy_q4.saturating_sub(iy0 << 4).min(16) as u8;

                // Fold Tint + Dome + TIR + Fresnel + Glare + Dark Rim into exact per-channel affine `(mul, add)`.
                let sat = if do_sat {
                    (p.saturation + x_r * x_r * 0.20).clamp(0.0, 3.9)
                } else {
                    1.0
                };

                let (mut mr, mut mg, mut mb) = (1.0 - tint_alpha, 1.0 - tint_alpha, 1.0 - tint_alpha);
                let (mut ar, mut ag, mut ab) =
                    (tint.r * tint_alpha, tint.g * tint_alpha, tint.b * tint_alpha);

                if has_volume_depth {
                    if v_norm < 0.0 {
                        let lift = (-v_norm) * 0.045;
                        let lift_b = lift * 1.08;
                        mr *= 1.0 - lift;
                        mg *= 1.0 - lift;
                        mb *= 1.0 - lift_b;
                        ar = ar * (1.0 - lift) + lift;
                        ag = ag * (1.0 - lift) + lift;
                        ab = ab * (1.0 - lift_b) + lift_b;
                    } else {
                        let shade = 1.0 - v_norm * 0.035;
                        let shade_b = shade + v_norm * 0.012;
                        mr *= shade;
                        mg *= shade;
                        mb *= shade_b;
                        ar *= shade;
                        ag *= shade;
                        ab *= shade_b;
                    }
                }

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
                        * (0.06 + 0.10 * rep_luma)
                        * (p.thickness * (1.0 / 32.0)).min(1.2);
                    let keep = 1.0 - tir_dark;
                    mr *= keep;
                    mg *= keep;
                    mb *= keep;
                    ar *= keep;
                    ag *= keep;
                    ab *= keep;
                }

                if do_fresnel {
                    let f_raw = (1.0 - depth * fresnel_slope + fresnel_hardness).clamp(0.0, 1.0);
                    if f_raw > 1e-3 {
                        let f2 = f_raw * f_raw;
                        let fresnel_factor = f2 * f2 * f_raw;
                        let sky_t = (0.5 - grad.y * 0.5).clamp(0.0, 1.0);
                        let sky_r = (fresnel_col.r * (0.90 + 0.10 * sky_t)).min(1.0);
                        let sky_g = (fresnel_col.g * (0.93 + 0.07 * sky_t)).min(1.0);
                        let sky_b = (fresnel_col.b * (0.97 + 0.03 * sky_t)).min(1.0);
                        let w = (fresnel_factor * p.fresnel_strength * (0.78 - 0.18 * rep_luma))
                            .clamp(0.0, 0.88);
                        let iw = 1.0 - w;
                        mr *= iw;
                        mg *= iw;
                        mb *= iw;
                        ar = ar * iw + sky_r * w;
                        ag = ag * iw + sky_g * w;
                        ab = ab * iw + sky_b * w;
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
                        let gw = (glare_angle_factor * glare_geo * 0.82 + lip_spec * 0.62)
                            .clamp(0.0, 0.96);
                        let igw = 1.0 - gw;
                        mr *= igw;
                        mg *= igw;
                        mb *= igw;
                        ar = ar * igw + glare_base.r * gw;
                        ag = ag * igw + glare_base.g * gw;
                        ab = ab * igw + glare_base.b * gw;
                    }
                }

                if depth > 0.2 && depth < 2.6 {
                    let t_in = ((depth - 0.2) * (1.0 / 0.8)).clamp(0.0, 1.0);
                    let t_out = ((2.6 - depth) * (1.0 / 1.6)).clamp(0.0, 1.0);
                    let keep = 1.0 - t_in * t_out * (0.04 + 0.08 * rep_luma);
                    mr *= keep;
                    mg *= keep;
                    mb *= keep;
                    ar *= keep;
                    ag *= keep;
                    ab *= keep;
                }

                // Combine 4x RGSS coverage + exterior shadow under AA edge.
                let (cov, sh_alpha) = if d <= -1.15 {
                    (1.0_f32, 0.0_f32)
                } else {
                    let c = subpixel_coverage_rgss4(fx, fy, active_shapes, p.blob_smoothness);
                    let sh = if p.shadow_opacity > 0.005 {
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
                    (c, sh)
                };

                if cov <= 1e-4 {
                    if sh_alpha > 1e-3 {
                        let sh_px = pack_premul_argb(ColorRgb::BLACK, sh_alpha);
                        out.static_buf[idx] = blend_premul_over(sh_px, ov_px);
                    }
                    continue;
                }

                // Premultiply glass by `cov`; shadow underneath adds alpha `sh_alpha * (1 - cov)`.
                mr *= cov;
                mg *= cov;
                mb *= cov;
                ar *= cov;
                ag *= cov;
                ab *= cov;
                let mut final_a = (cov + sh_alpha * (1.0 - cov)).clamp(0.0, 1.0);

                // Fold translucent foreground overlay (hairline rim, icon soft shadow, AA icon edge)
                // directly into the linear transform: `out = ov_premul + glass * (1 - ov_a)`.
                if ov_a_u8 > 0 {
                    let ov_a = ov_a_u8 as f32 / 255.0;
                    let inv_ov = 1.0 - ov_a;
                    let ov_r = ((ov_px >> 16) & 0xFF) as f32 / 255.0;
                    let ov_g = ((ov_px >> 8) & 0xFF) as f32 / 255.0;
                    let ov_b = (ov_px & 0xFF) as f32 / 255.0;
                    mr *= inv_ov;
                    mg *= inv_ov;
                    mb *= inv_ov;
                    ar = ar * inv_ov + ov_r;
                    ag = ag * inv_ov + ov_g;
                    ab = ab * inv_ov + ov_b;
                    final_a = (ov_a + final_a * inv_ov).clamp(0.0, 1.0);
                }

                out.pixels.push(BakedGlassPixel {
                    dst_idx: idx as u32,
                    sample_idx: (iy0 * ds_w + ix0) as u32,
                    wx,
                    wy,
                    alpha_u8: (final_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8,
                    sat_q6: (sat * 64.0 + 0.5).clamp(0.0, 255.0) as u8,
                    mul_r: (mr * 4096.0 + 0.5).clamp(0.0, 16384.0) as u16,
                    mul_g: (mg * 4096.0 + 0.5).clamp(0.0, 16384.0) as u16,
                    mul_b: (mb * 4096.0 + 0.5).clamp(0.0, 16384.0) as u16,
                    add_r_q4: (ar * 255.0 * 16.0 + 0.5).clamp(0.0, 65535.0) as u16,
                    add_g_q4: (ag * 255.0 * 16.0 + 0.5).clamp(0.0, 65535.0) as u16,
                    add_b_q4: (ab * 255.0 * 16.0 + 0.5).clamp(0.0, 65535.0) as u16,
                });
            }
        }

        if out.static_buf.capacity() > total.saturating_mul(2) {
            out.static_buf.shrink_to_fit();
        }
        if out.pixels.capacity() > out.pixels.len().saturating_mul(2).max(16_384) {
            out.pixels.shrink_to_fit();
        }
        let blur_len = ds_w * ds_h;
        out.blur_a.resize(blur_len, [0; 4]);
        out.blur_b.resize(blur_len, [0; 4]);
        if out.blur_a.capacity() > blur_len.saturating_mul(2).max(16_384) {
            out.blur_a.shrink_to_fit();
            out.blur_b.shrink_to_fit();
        }
        true
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct BakedGlassPixel {
    dst_idx: u32,
    sample_idx: u32,
    wx: u8,
    wy: u8,
    alpha_u8: u8,
    sat_q6: u8,
    mul_r: u16,
    mul_g: u16,
    mul_b: u16,
    add_r_q4: u16,
    add_g_q4: u16,
    add_b_q4: u16,
}

/// Pre-baked optical refraction + shading map for a stationary `TidalGlass` surface.
///
/// Reduces 120 Hz live backdrop rendering from ~3.7 ms to ~0.2 ms with zero floating-point math,
/// zero SDF/powf calls, and zero heap allocations per frame.
#[derive(Debug)]
pub struct BakedGlassLayer {
    width: usize,
    height: usize,
    roi_x: usize,
    roi_y: usize,
    roi_w: usize,
    roi_h: usize,
    scale: usize,
    ds_w: usize,
    ds_h: usize,
    blur_radius_taps: usize,
    blur_weights_q10: [u32; MAX_KERNEL_LEN],
    static_buf: Vec<u32>,
    pixels: Vec<BakedGlassPixel>,
    blur_a: Vec<[u8; 4]>,
    blur_b: Vec<[u8; 4]>,
}

impl Default for BakedGlassLayer {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            roi_x: 0,
            roi_y: 0,
            roi_w: 0,
            roi_h: 0,
            scale: 1,
            ds_w: 0,
            ds_h: 0,
            blur_radius_taps: 0,
            blur_weights_q10: [0; MAX_KERNEL_LEN],
            static_buf: Vec::new(),
            pixels: Vec::new(),
            blur_a: Vec::new(),
            blur_b: Vec::new(),
        }
    }
}

impl BakedGlassLayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Renders a live backdrop frame through the pre-baked glass optics in pure integer math.
    pub fn render_live(&mut self, bg: &[u32], dst_premul: &mut [u32]) {
        let total = self.width * self.height;
        if total == 0 || bg.len() < total || dst_premul.len() < total || self.static_buf.len() < total
        {
            return;
        }

        // 1. Copy static pixels (transparent headroom, shadows, opaque icon interiors) in ~0.02 ms.
        dst_premul[..total].copy_from_slice(&self.static_buf[..total]);
        if self.pixels.is_empty() {
            return;
        }

        // 2. Compact integer downsample + separable Gaussian blur strictly over the pill ROI (~0.06 ms).
        let fb_w = self.width;
        let max_x = fb_w - 1;
        let max_y = self.height - 1;
        let ds_w = self.ds_w;
        let ds_h = self.ds_h;
        let roi_x = self.roi_x;
        let roi_y = self.roi_y;
        let needed = ds_w * ds_h;

        match self.scale {
            1 => {
                for y in 0..ds_h {
                    let sy = (roi_y + y).min(max_y);
                    let row_src = &bg[sy * fb_w..];
                    let row_dst = &mut self.blur_a[y * ds_w..(y + 1) * ds_w];
                    for (x, dst) in row_dst.iter_mut().enumerate() {
                        let px = row_src[(roi_x + x).min(max_x)];
                        *dst = [((px >> 16) & 0xFF) as u8, ((px >> 8) & 0xFF) as u8, (px & 0xFF) as u8, 0];
                    }
                }
            }
            2 => {
                for y in 0..ds_h {
                    let sy0 = (roi_y + y * 2).min(max_y);
                    let sy1 = (sy0 + 1).min(max_y);
                    let row0 = &bg[sy0 * fb_w..];
                    let row1 = &bg[sy1 * fb_w..];
                    let row_dst = &mut self.blur_a[y * ds_w..(y + 1) * ds_w];
                    for (x, dst) in row_dst.iter_mut().enumerate() {
                        let sx0 = (roi_x + x * 2).min(max_x);
                        let sx1 = (sx0 + 1).min(max_x);
                        let p00 = row0[sx0];
                        let p10 = row0[sx1];
                        let p01 = row1[sx0];
                        let p11 = row1[sx1];
                        let r = (((p00 >> 16) & 0xFF)
                            + ((p10 >> 16) & 0xFF)
                            + ((p01 >> 16) & 0xFF)
                            + ((p11 >> 16) & 0xFF)
                            + 2)
                            >> 2;
                        let g = (((p00 >> 8) & 0xFF)
                            + ((p10 >> 8) & 0xFF)
                            + ((p01 >> 8) & 0xFF)
                            + ((p11 >> 8) & 0xFF)
                            + 2)
                            >> 2;
                        let b = ((p00 & 0xFF) + (p10 & 0xFF) + (p01 & 0xFF) + (p11 & 0xFF) + 2) >> 2;
                        *dst = [r as u8, g as u8, b as u8, 0];
                    }
                }
            }
            _ => {
                for y in 0..ds_h {
                    let sy0 = (roi_y + y * 4 + 1).min(max_y);
                    let sy1 = (roi_y + y * 4 + 3).min(max_y);
                    let row0 = &bg[sy0 * fb_w..];
                    let row1 = &bg[sy1 * fb_w..];
                    let row_dst = &mut self.blur_a[y * ds_w..(y + 1) * ds_w];
                    for (x, dst) in row_dst.iter_mut().enumerate() {
                        let sx0 = (roi_x + x * 4 + 1).min(max_x);
                        let sx1 = (roi_x + x * 4 + 3).min(max_x);
                        let p00 = row0[sx0];
                        let p10 = row0[sx1];
                        let p01 = row1[sx0];
                        let p11 = row1[sx1];
                        let r = (((p00 >> 16) & 0xFF)
                            + ((p10 >> 16) & 0xFF)
                            + ((p01 >> 16) & 0xFF)
                            + ((p11 >> 16) & 0xFF)
                            + 2)
                            >> 2;
                        let g = (((p00 >> 8) & 0xFF)
                            + ((p10 >> 8) & 0xFF)
                            + ((p01 >> 8) & 0xFF)
                            + ((p11 >> 8) & 0xFF)
                            + 2)
                            >> 2;
                        let b = ((p00 & 0xFF) + (p10 & 0xFF) + (p01 & 0xFF) + (p11 & 0xFF) + 2) >> 2;
                        *dst = [r as u8, g as u8, b as u8, 0];
                    }
                }
            }
        }

        let rad = self.blur_radius_taps;
        if rad > 0 {
            let max_dx = (ds_w - 1) as isize;
            let max_dy = (ds_h - 1) as isize;
            let wq = &self.blur_weights_q10;
            let src_a = &self.blur_a[..needed];
            let dst_b = &mut self.blur_b[..needed];

            // Horizontal pass (`blur_a` -> `blur_b`).
            if rad == 2 && ds_w >= 5 {
                let (w0, w1, w2) = (wq[0], wq[1], wq[2]);
                for y in 0..ds_h {
                    let sr = &src_a[y * ds_w..(y + 1) * ds_w];
                    let dr = &mut dst_b[y * ds_w..(y + 1) * ds_w];
                    for x in 0..2 {
                        let xi = x as isize;
                        let p0 = sr[(xi - 2).clamp(0, max_dx) as usize];
                        let p1 = sr[(xi - 1).clamp(0, max_dx) as usize];
                        let p2 = sr[x];
                        let p3 = sr[(xi + 1).clamp(0, max_dx) as usize];
                        let p4 = sr[(xi + 2).clamp(0, max_dx) as usize];
                        dr[x] = [
                            (((p0[0] as u32 + p4[0] as u32) * w0
                                + (p1[0] as u32 + p3[0] as u32) * w1
                                + p2[0] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[1] as u32 + p4[1] as u32) * w0
                                + (p1[1] as u32 + p3[1] as u32) * w1
                                + p2[1] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[2] as u32 + p4[2] as u32) * w0
                                + (p1[2] as u32 + p3[2] as u32) * w1
                                + p2[2] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            0,
                        ];
                    }
                    for x in 2..ds_w - 2 {
                        let p0 = sr[x - 2];
                        let p1 = sr[x - 1];
                        let p2 = sr[x];
                        let p3 = sr[x + 1];
                        let p4 = sr[x + 2];
                        dr[x] = [
                            (((p0[0] as u32 + p4[0] as u32) * w0
                                + (p1[0] as u32 + p3[0] as u32) * w1
                                + p2[0] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[1] as u32 + p4[1] as u32) * w0
                                + (p1[1] as u32 + p3[1] as u32) * w1
                                + p2[1] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[2] as u32 + p4[2] as u32) * w0
                                + (p1[2] as u32 + p3[2] as u32) * w1
                                + p2[2] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            0,
                        ];
                    }
                    for x in (ds_w - 2)..ds_w {
                        let xi = x as isize;
                        let p0 = sr[(xi - 2).clamp(0, max_dx) as usize];
                        let p1 = sr[(xi - 1).clamp(0, max_dx) as usize];
                        let p2 = sr[x];
                        let p3 = sr[(xi + 1).clamp(0, max_dx) as usize];
                        let p4 = sr[(xi + 2).clamp(0, max_dx) as usize];
                        dr[x] = [
                            (((p0[0] as u32 + p4[0] as u32) * w0
                                + (p1[0] as u32 + p3[0] as u32) * w1
                                + p2[0] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[1] as u32 + p4[1] as u32) * w0
                                + (p1[1] as u32 + p3[1] as u32) * w1
                                + p2[1] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[2] as u32 + p4[2] as u32) * w0
                                + (p1[2] as u32 + p3[2] as u32) * w1
                                + p2[2] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            0,
                        ];
                    }
                }
            } else {
                let k_len = rad * 2 + 1;
                let r_i = rad as isize;
                for y in 0..ds_h {
                    let sr = &src_a[y * ds_w..(y + 1) * ds_w];
                    let dr = &mut dst_b[y * ds_w..(y + 1) * ds_w];
                    for (x, dst) in dr.iter_mut().enumerate() {
                        let xi = x as isize;
                        let (mut ar, mut ag, mut ab) = (512u32, 512u32, 512u32);
                        for (ki, &w) in wq[..k_len].iter().enumerate() {
                            let p = sr[(xi + ki as isize - r_i).clamp(0, max_dx) as usize];
                            ar += p[0] as u32 * w;
                            ag += p[1] as u32 * w;
                            ab += p[2] as u32 * w;
                        }
                        *dst = [(ar >> 10) as u8, (ag >> 10) as u8, (ab >> 10) as u8, 0];
                    }
                }
            }

            // Vertical pass (`blur_b` -> `blur_a`).
            let src_b = &self.blur_b[..needed];
            let dst_a = &mut self.blur_a[..needed];
            if rad == 2 {
                let (w0, w1, w2) = (wq[0], wq[1], wq[2]);
                for y in 0..ds_h {
                    let yi = y as isize;
                    let r0 = &src_b[(yi - 2).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let r1 = &src_b[(yi - 1).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let r2 = &src_b[y * ds_w..][..ds_w];
                    let r3 = &src_b[(yi + 1).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let r4 = &src_b[(yi + 2).clamp(0, max_dy) as usize * ds_w..][..ds_w];
                    let dr = &mut dst_a[y * ds_w..(y + 1) * ds_w];
                    for x in 0..ds_w {
                        let (p0, p1, p2, p3, p4) = (r0[x], r1[x], r2[x], r3[x], r4[x]);
                        dr[x] = [
                            (((p0[0] as u32 + p4[0] as u32) * w0
                                + (p1[0] as u32 + p3[0] as u32) * w1
                                + p2[0] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[1] as u32 + p4[1] as u32) * w0
                                + (p1[1] as u32 + p3[1] as u32) * w1
                                + p2[1] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            (((p0[2] as u32 + p4[2] as u32) * w0
                                + (p1[2] as u32 + p3[2] as u32) * w1
                                + p2[2] as u32 * w2
                                + 512)
                                >> 10) as u8,
                            0,
                        ];
                    }
                }
            } else {
                let k_len = rad * 2 + 1;
                let r_i = rad as isize;
                for y in 0..ds_h {
                    let yi = y as isize;
                    let dr = &mut dst_a[y * ds_w..(y + 1) * ds_w];
                    for (x, dst) in dr.iter_mut().enumerate() {
                        let (mut ar, mut ag, mut ab) = (512u32, 512u32, 512u32);
                        for (ki, &w) in wq[..k_len].iter().enumerate() {
                            let sy = (yi + ki as isize - r_i).clamp(0, max_dy) as usize;
                            let p = src_b[sy * ds_w + x];
                            ar += p[0] as u32 * w;
                            ag += p[1] as u32 * w;
                            ab += p[2] as u32 * w;
                        }
                        *dst = [(ar >> 10) as u8, (ag >> 10) as u8, (ab >> 10) as u8, 0];
                    }
                }
            }
        }

        // 3. Branchless integer refraction + shading + pre-merged overlay pass (~0.10 ms!).
        let blur = &self.blur_a[..needed];
        for gp in &self.pixels {
            let s0 = gp.sample_idx as usize;
            let s1 = s0 + ds_w;
            let p00 = blur[s0];
            let p10 = blur[s0 + 1];
            let p01 = blur[s1];
            let p11 = blur[s1 + 1];

            let wx = gp.wx as u32;
            let wy = gp.wy as u32;
            let iwx = 16 - wx;
            let iwy = 16 - wy;
            let w00 = iwx * iwy;
            let w10 = wx * iwy;
            let w01 = iwx * wy;
            let w11 = wx * wy;

            let r = (p00[0] as u32 * w00
                + p10[0] as u32 * w10
                + p01[0] as u32 * w01
                + p11[0] as u32 * w11
                + 128)
                >> 8;
            let g = (p00[1] as u32 * w00
                + p10[1] as u32 * w10
                + p01[1] as u32 * w01
                + p11[1] as u32 * w11
                + 128)
                >> 8;
            let b = (p00[2] as u32 * w00
                + p10[2] as u32 * w10
                + p01[2] as u32 * w01
                + p11[2] as u32 * w11
                + 128)
                >> 8;

            let luma = (54 * r + 183 * g + 19 * b + 128) >> 8;
            let sat = gp.sat_q6 as i32;
            let sr = (luma as i32 + (((r as i32 - luma as i32) * sat) >> 6)).clamp(0, 255) as u32;
            let sg = (luma as i32 + (((g as i32 - luma as i32) * sat) >> 6)).clamp(0, 255) as u32;
            let sb = (luma as i32 + (((b as i32 - luma as i32) * sat) >> 6)).clamp(0, 255) as u32;

            let max_c = gp.alpha_u8 as u32;
            let or = ((sr * gp.mul_r as u32 + ((gp.add_r_q4 as u32) << 8) + 2048) >> 12).min(max_c);
            let og = ((sg * gp.mul_g as u32 + ((gp.add_g_q4 as u32) << 8) + 2048) >> 12).min(max_c);
            let ob = ((sb * gp.mul_b as u32 + ((gp.add_b_q4 as u32) << 8) + 2048) >> 12).min(max_c);
            dst_premul[gp.dst_idx as usize] = (max_c << 24) | (or << 16) | (og << 8) | ob;
        }
    }
}

impl TidalGlass {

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

/// Rasterizes the coverage of a rounded squircle into a premultiplied white alpha mask.
pub fn render_squircle_mask_band(dst: &mut [u32], width: usize, height: usize, shape: GlassShape) {
    let Some(total) = width.checked_mul(height).filter(|&n| n != 0 && n <= dst.len()) else {
        return;
    };
    dst[..total].fill(0);
    let shape = shape.sanitized();
    let prepared = PreparedShape::from_sanitized(shape);
    let (x0, y0, x1, y1) = squircle_band_bounds(shape, width, height, 1.0);
    for y in y0..y1 {
        let fy = y as f32 + 0.5;
        let row = &mut dst[y * width..(y + 1) * width];
        for (x, pixel) in row.iter_mut().enumerate().take(x1).skip(x0) {
            let (distance, _) = prepared.sdf_with_grad(x as f32 + 0.5, fy);
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            *pixel = pack_premul_argb(ColorRgb::WHITE, coverage);
        }
    }
}

impl TidalGlass {
    /// Paints the floating shadow and specular bevel over a compositor-owned backdrop.
    /// The center stays transparent so live desktop pixels remain visible through the material.
    pub fn render_chrome_overlay_layer(
        &self,
        dst: &mut [u32],
        width: usize,
        height: usize,
        shape: GlassShape,
    ) {
        let Some(total) = width.checked_mul(height).filter(|&n| n != 0 && n <= dst.len()) else {
            return;
        };
        dst[..total].fill(0);
        let p = self.params.sanitized();
        let shape = shape.sanitized();
        let prepared = PreparedShape::from_sanitized(shape);
        let (x0, y0, x1, y1) = squircle_band_bounds(shape, width, height, 30.0);
        let half_bevel = (p.bevel_width * 0.5).max(1.0);
        let (sin, cos) = p.glare_angle_deg.to_radians().sin_cos();
        for y in y0..y1 {
            let fy = y as f32 + 0.5;
            let row = &mut dst[y * width..(y + 1) * width];
            for (x, pixel) in row.iter_mut().enumerate().take(x1).skip(x0) {
                let (distance, normal) = prepared.sdf_with_grad(x as f32 + 0.5, fy);
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                if distance > -0.5 && distance < 30.0 {
                    let wide = (1.0 - (distance - 8.0 * normal.y).max(0.0) / 28.0).max(0.0);
                    let contact = (1.0 - distance.max(0.0) * 0.16).max(0.0);
                    let shadow = p.shadow_opacity * (0.55 * wide.powi(3) + 0.28 * contact * contact);
                    *pixel = pack_premul_argb(ColorRgb::BLACK, shadow * (1.0 - coverage));
                }
                if coverage <= 0.0 || distance < -half_bevel {
                    continue;
                }
                let depth = (-distance).max(0.0);
                let edge = 1.0 - depth / half_bevel;
                let lit = (-normal.y * cos + normal.x * sin).max(0.0);
                let facing = (1.0 - edge * edge).sqrt();
                let fresnel = crate::math::fresnel_schlick(facing, p.ior) * p.fresnel_strength;
                let lip = (1.0 - depth / 2.4).max(0.0);
                let sheen = edge * edge * (1.0 - lip) * (0.12 + 0.88 * lit);
                let glare = lit.powi(3) * edge.powi(4) * 0.42;
                let specular = fresnel * (0.35 + 0.65 * lit)
                    + p.glare_intensity * (0.48 * lip * lip * lit + sheen * 0.32 + glare);
                let trough = (1.0 - ((depth - 3.0) / 2.7).abs()).max(0.0)
                    * (0.055 + 0.045 * normal.y.max(0.0));
                *pixel = blend_premul_over(*pixel, pack_premul_argb(ColorRgb::BLACK, trough * coverage));
                *pixel = blend_premul_over(*pixel, pack_premul_argb(ColorRgb::WHITE, specular * coverage));
            }
        }
    }
}

fn squircle_band_bounds(
    shape: GlassShape,
    width: usize,
    height: usize,
    padding: f32,
) -> (usize, usize, usize, usize) {
    let x = shape.center.x;
    let y = shape.center.y;
    let half = shape.half_size;
    (
        ((x - half.x - padding).floor() as usize).min(width),
        ((y - half.y - padding).floor() as usize).min(height),
        ((x + half.x + padding).ceil() as usize).min(width),
        ((y + half.y + padding).ceil() as usize).min(height),
    )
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

/// Exact bit-identical replacement for `(x + 127) / 255` across all `x in 0..=65025`.
#[inline(always)]
fn div255_round(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

/// Premultiplied Porter-Duff `source-over` compositing for `0xAARRGGBB` pixels.
#[inline]
pub fn blend_premul_over(dst: u32, src: u32) -> u32 {
    let sa = src >> 24;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let da = dst >> 24;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;

    let oa = (sa + div255_round(da * inv)).min(255);
    let or = (sr + div255_round(dr * inv)).min(255);
    let og = (sg + div255_round(dg * inv)).min(255);
    let ob = (sb + div255_round(db * inv)).min(255);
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
    } else if (exp - 2.8).abs() < 0.08 {
        // Fast accurate x^2.8 ≈ x^2 * (0.20 + 0.80 * x) in [0, 1] without powf.
        let x2 = x * x;
        x2 * (0.20 + 0.80 * x)
    } else if (exp - 4.0).abs() < 1e-3 {
        let x2 = x * x;
        x2 * x2
    } else {
        powf_cold(x, exp)
    }
}

#[cold]
#[inline(never)]
fn powf_cold(x: f32, exp: f32) -> f32 {
    x.powf(exp)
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
    fn squircle_mask_has_transparent_exterior_antialiased_edge_and_opaque_interior() {
        let (w, h) = (80, 60);
        let mut mask = vec![u32::MAX; w * h];
        let pill = GlassShape::rounded(Vec2::new(37.2, 28.3), Vec2::new(20.0, 13.0), 11.0, 3.0);
        render_squircle_mask_band(&mut mask, w, h, pill);
        assert_eq!(mask[0], 0);
        assert_eq!(mask[28 * w + 37], u32::MAX);
        assert!(mask.iter().any(|&p| p != 0 && p != u32::MAX));
        assert!(mask.iter().all(|&p| p == (p >> 24) * 0x0101_0101));
    }

    #[test]
    fn compositor_chrome_preserves_live_material_in_the_center_and_shades_the_edge() {
        let (w, h) = (100, 86);
        let mut overlay = vec![u32::MAX; w * h];
        let pill = GlassShape::rounded(Vec2::new(50.0, 40.0), Vec2::new(24.0, 16.0), 12.0, 3.0);
        let glass = TidalGlass::new(TidalGlassParams::default());
        glass.render_chrome_overlay_layer(&mut overlay, w, h, pill);
        assert_eq!(overlay[0], 0);
        assert_eq!(overlay[40 * w + 50], 0);
        assert!(overlay[58 * w + 50] >> 24 > 0);
        assert!(overlay[24 * w + 50] >> 24 > 0);
        assert!(overlay.iter().all(|&pixel| pixel >> 24 < 255));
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
    fn baked_alpha_layer_matches_full_render_and_skips_opaque_overlay() {
        let (w, h) = (240, 120);
        let bg: Vec<u32> = (0..w * h)
            .map(|i| {
                let x = (i % w) as u32;
                let y = (i / w) as u32;
                ((x.wrapping_mul(3) & 0xFF) << 16)
                    | ((y.wrapping_mul(5) & 0xFF) << 8)
                    | (((x + y).wrapping_mul(2)) & 0xFF)
            })
            .collect();
        let mut overlay = vec![0u32; w * h];
        // Stamp an opaque icon patch in the center of the glass pill.
        for y in 46..74 {
            for x in 106..134 {
                overlay[y * w + x] = 0xFF_22_88_EE;
            }
        }

        let mut glass = TidalGlass::new(TidalGlassParams {
            blur_radius: 3.6,
            dispersion: 0.0,
            glare_sharpness: 2.8,
            ..TidalGlassParams::default()
        });
        let shape = GlassShape::rounded(Vec2::new(120.0, 60.0), Vec2::new(88.0, 28.0), 24.0, 3.0);

        let mut ref_dst = vec![0u32; w * h];
        glass.render_alpha_layer(&bg, &mut ref_dst, w, h, &[shape]);
        for (dst_px, &ov_px) in ref_dst.iter_mut().zip(overlay.iter()) {
            if ov_px != 0 {
                *dst_px = blend_premul_over(*dst_px, ov_px);
            }
        }

        let mut baked = BakedGlassLayer::new();
        assert!(glass.bake_alpha_layer(w, h, &[shape], &overlay, &mut baked));
        let mut fast_dst = vec![0u32; w * h];
        baked.render_live(&bg, &mut fast_dst);

        // Opaque icon center must be bit-identical.
        assert_eq!(fast_dst[60 * w + 120], 0xFF_22_88_EE);
        // Far corner must stay transparent.
        assert_eq!(fast_dst[0], 0);

        // Average per-channel error across the entire canvas must stay tiny (< 3 / 255).
        let mut diff_sum: u64 = 0;
        for (&a, &b) in ref_dst.iter().zip(fast_dst.iter()) {
            for shift in [24, 16, 8, 0] {
                let ca = ((a >> shift) & 0xFF) as i32;
                let cb = ((b >> shift) & 0xFF) as i32;
                diff_sum += (ca - cb).unsigned_abs() as u64;
            }
        }
        let mean_diff = diff_sum as f64 / (w * h * 4) as f64;
        assert!(mean_diff < 2.5, "mean channel diff too high: {mean_diff:.2}");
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

    #[test]
    #[ignore = "Manual release-mode single-core performance benchmark"]
    fn bench_single_core_real_workloads() {
        use std::hint::black_box;
        use std::time::Instant;

        fn measure<F: FnMut()>(name: &str, warmup: usize, iters: usize, mut f: F) {
            for _ in 0..warmup {
                f();
            }
            let mut times_us = Vec::with_capacity(iters);
            let t_all = Instant::now();
            for _ in 0..iters {
                let t0 = Instant::now();
                f();
                times_us.push(t0.elapsed().as_nanos() as f64 / 1_000.0);
            }
            let total_ms = t_all.elapsed().as_secs_f64() * 1000.0;
            times_us.sort_by(|a, b| a.total_cmp(b));
            let avg_ms = total_ms / iters as f64;
            let p50_ms = times_us[iters / 2] / 1000.0;
            let p95_ms = times_us[(iters * 95) / 100] / 1000.0;
            let p99_ms = times_us[(iters * 99) / 100] / 1000.0;
            let max_fps = 1000.0 / avg_ms.max(1e-6);
            let weak_3x_ms = avg_ms * 3.0;
            let weak_3x_fps = (1000.0 / weak_3x_ms).min(120.0);
            println!(
                "{name:<36} avg={avg_ms:.3}ms p50={p50_ms:.3}ms p95={p95_ms:.3}ms p99={p99_ms:.3}ms max_fps={max_fps:.0} | weak_3x_cpu={weak_3x_ms:.2}ms (~{weak_3x_fps:.0} FPS)"
            );
        }

        // 1. Menu 2-shape smin_poly liquid morph (exact production glass_menu.rs params @ 100% DPI).
        let (mw, mh) = (252usize, 268usize);
        let menu_bg: Vec<u32> = (0..mw * mh)
            .map(|i| {
                let x = (i % mw) as u32;
                let y = (i / mw) as u32;
                (((x * 3) & 0xFF) << 16) | (((y * 2) & 0xFF) << 8) | ((x + y) & 0xFF)
            })
            .collect();
        let mut menu_dst = vec![0u32; mw * mh];
        let mut menu_glass = TidalGlass::new(TidalGlassParams {
            blur_radius: 8.2,
            blur_mask_strength: 1.0,
            ior: 1.56,
            thickness: 41.7,
            bevel_width: 22.0,
            dispersion: 0.0,
            fresnel_strength: 0.18,
            glare_angle_deg: 336.0,
            glare_intensity: 0.36,
            glare_sharpness: 2.8,
            tint_color: ColorRgb::new(0.95, 0.96, 0.98),
            tint_opacity: 0.38,
            saturation: 1.16,
            blob_smoothness: 18.0,
            shadow_opacity: 0.34,
        });
        menu_glass.prepare_full_backdrop_blur(&menu_bg, mw, mh);

        let morph_shapes_2 = [
            GlassShape::rounded(Vec2::new(126.0, 178.0), Vec2::new(72.0, 64.0), 34.0, 4.0),
            GlassShape::rounded(Vec2::new(126.0, 247.0), Vec2::new(18.0, 9.0), 9.0, 2.0),
        ];
        measure("menu_morph_2shape_smin (252x268)", 40, 400, || {
            menu_dst.fill(0);
            menu_glass.render_alpha_layer_with_prepared_blur(
                black_box(&menu_bg),
                &mut menu_dst,
                mw,
                mh,
                black_box(&morph_shapes_2),
            );
            black_box(menu_dst[178 * mw + 126]);
        });

        // 2. Menu 1-shape late morph (progress >= 0.70, full capsule size).
        menu_glass.params_mut().blob_smoothness = 0.0;
        menu_glass.params_mut().thickness = 32.5;
        let morph_shapes_1 = [GlassShape::rounded(
            Vec2::new(126.0, 134.0),
            Vec2::new(100.0, 108.0),
            16.0,
            4.0,
        )];
        measure("menu_morph_1shape_full (252x268)", 40, 400, || {
            menu_dst.fill(0);
            menu_glass.render_alpha_layer_with_prepared_blur(
                black_box(&menu_bg),
                &mut menu_dst,
                mw,
                mh,
                black_box(&morph_shapes_1),
            );
            black_box(menu_dst[134 * mw + 126]);
        });

        // 3. Dock BakedGlassLayer live 120 Hz frame (589x221).
        let (dw, dh) = (589usize, 221usize);
        let dock_bg: Vec<u32> = (0..dw * dh)
            .map(|i| {
                let x = (i % dw) as u32;
                let y = (i / dw) as u32;
                (((x * 2) & 0xFF) << 16) | (((y * 3) & 0xFF) << 8) | ((x ^ y) & 0xFF)
            })
            .collect();
        let mut dock_overlay = vec![0u32; dw * dh];
        // Stamp 9 opaque 48x48 icons inside the Dock pill.
        for i in 0..9 {
            let ix0 = 60 + i * 54;
            let iy0 = 132;
            for y in iy0..iy0 + 48 {
                for x in ix0..ix0 + 48 {
                    dock_overlay[y * dw + x] = 0xFF_3A78E8;
                }
            }
        }
        let mut dock_dst = vec![0u32; dw * dh];
        let mut dock_glass = TidalGlass::new(TidalGlassParams {
            blur_radius: 8.2,
            blur_mask_strength: 1.0,
            ior: 1.52,
            thickness: 26.0,
            bevel_width: 20.0,
            dispersion: 0.0,
            fresnel_strength: 0.16,
            glare_angle_deg: 0.0,
            glare_intensity: 0.34,
            glare_sharpness: 2.8,
            tint_color: ColorRgb::new(0.95, 0.96, 0.98),
            tint_opacity: 0.36,
            saturation: 1.15,
            blob_smoothness: 0.0,
            shadow_opacity: 0.34,
        });
        let dock_shape = [GlassShape::rounded(
            Vec2::new(dw as f32 * 0.5, 162.0),
            Vec2::new(260.0, 34.0),
            20.0,
            3.0,
        )];
        let mut baked = BakedGlassLayer::default();
        assert!(dock_glass.bake_alpha_layer(dw, dh, &dock_shape, &dock_overlay, &mut baked));

        measure("dock_baked_live_120hz (589x221)", 40, 400, || {
            baked.render_live(black_box(&dock_bg), &mut dock_dst);
            black_box(dock_dst[162 * dw + dw / 2]);
        });

        // 4. Dock animated hover frame (full render_alpha_layer with live blur recompute).
        measure("dock_hover_full_render (589x221)", 20, 200, || {
            dock_dst.fill(0);
            dock_glass.render_alpha_layer(
                black_box(&dock_bg),
                &mut dock_dst,
                dw,
                dh,
                black_box(&dock_shape),
            );
            black_box(dock_dst[162 * dw + dw / 2]);
        });
    }
}

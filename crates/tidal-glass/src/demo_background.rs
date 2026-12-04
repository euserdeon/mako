//! Lightweight animated demo backgrounds designed to showcase blur, tint,
//! refraction, chromatic dispersion, and spring motion at high FPS on weak CPUs.

use crate::math::sanitize_f32;

/// Selectable animated background presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundPreset {
    /// macOS-inspired animated multi-lobe aurora mesh gradient.
    AuroraGradient,
    /// Two-octave animated value noise plasma.
    ProceduralNoise,
    /// Crisp animated geometric discs & ribbons (highlights refraction and dispersion).
    MovingShapes,
    /// High-contrast scrolling optical test grid & color bars.
    OpticalGrid,
    /// Clean studio light chessboard (1:1 reference test for glass meniscus & shadow).
    StudioChecker,
}

impl BackgroundPreset {
    pub const ALL: [Self; 5] = [
        Self::AuroraGradient,
        Self::ProceduralNoise,
        Self::MovingShapes,
        Self::OpticalGrid,
        Self::StudioChecker,
    ];

    #[inline]
    pub fn next(self) -> Self {
        match self {
            Self::AuroraGradient => Self::ProceduralNoise,
            Self::ProceduralNoise => Self::MovingShapes,
            Self::MovingShapes => Self::OpticalGrid,
            Self::OpticalGrid => Self::StudioChecker,
            Self::StudioChecker => Self::AuroraGradient,
        }
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::AuroraGradient => "AURORA GRADIENT",
            Self::ProceduralNoise => "PROCEDURAL NOISE",
            Self::MovingShapes => "MOVING SHAPES",
            Self::OpticalGrid => "OPTICAL GRID",
            Self::StudioChecker => "STUDIO CHECKER",
        }
    }
}

/// Zero-allocation-per-frame animated background renderer.
#[derive(Debug, Clone)]
pub struct DemoBackground {
    pub preset: BackgroundPreset,
    pub speed: f32,
    pub paused: bool,
    sin_lut: [f32; 256],
}

impl Default for DemoBackground {
    fn default() -> Self {
        Self::new(BackgroundPreset::AuroraGradient)
    }
}

impl DemoBackground {
    pub fn new(preset: BackgroundPreset) -> Self {
        let mut sin_lut = [0.0_f32; 256];
        let step = std::f32::consts::TAU / 256.0;
        for (i, slot) in sin_lut.iter_mut().enumerate() {
            *slot = (i as f32 * step).sin();
        }
        Self {
            preset,
            speed: 1.0,
            paused: false,
            sin_lut,
        }
    }

    /// Fast power-of-two masked sine LUT (`angle` in radians).
    #[inline]
    fn fast_sin(&self, angle: f32) -> f32 {
        const SCALE: f32 = 256.0 / std::f32::consts::TAU;
        let idx_f = angle * SCALE;
        let base = idx_f.floor();
        let idx = (base as i32 & 255) as usize;
        let next = (idx + 1) & 255;
        let frac = idx_f - base;
        self.sin_lut[idx] + (self.sin_lut[next] - self.sin_lut[idx]) * frac
    }

    /// Renders the active preset into `dst` (`width * height` pixels in `0x00RRGGBB`).
    pub fn render(&self, dst: &mut [u32], width: usize, height: usize, time_sec: f32) {
        let valid = width
            .checked_mul(height)
            .is_some_and(|n| n > 0 && dst.len() >= n);
        if !valid {
            return;
        }
        let t = sanitize_f32(time_sec, 0.0, -1e6, 1e6) * sanitize_f32(self.speed, 1.0, 0.0, 5.0);

        match self.preset {
            BackgroundPreset::AuroraGradient => self.render_aurora(dst, width, height, t),
            BackgroundPreset::ProceduralNoise => self.render_noise(dst, width, height, t),
            BackgroundPreset::MovingShapes => self.render_moving_shapes(dst, width, height, t),
            BackgroundPreset::OpticalGrid => self.render_optical_grid(dst, width, height, t),
            BackgroundPreset::StudioChecker => self.render_studio_checker(dst, width, height, t),
        }
    }

    /// Apple Tahoe/Sequoia-inspired layered silk waves & luminous caustic bands.
    /// Rendered at full 1x1 native resolution with column-hoisted waves and lock-free bands.
    fn render_aurora(&self, dst: &mut [u32], width: usize, height: usize, t: f32) {
        let inv_w = (width as f32).recip();
        let inv_h = (height as f32).recip();
        let p1 = t * 0.55;
        let p2 = t * 0.42 + 1.8;
        let p3 = t * 0.68 + 3.4;

        const MAX_COLS: usize = 4096;
        let mut w1_cols = [0.0_f32; MAX_COLS];
        let mut w2_cols = [0.0_f32; MAX_COLS];
        let mut w3_cols = [0.0_f32; MAX_COLS];
        let mut u_cols = [0.0_f32; MAX_COLS];
        let cached = width.min(MAX_COLS);
        for x in 0..cached {
            let u = (x as f32 + 0.5) * inv_w;
            u_cols[x] = u;
            w1_cols[x] = 0.34
                + 0.16 * self.fast_sin(u * 4.4 + p1)
                + 0.06 * self.fast_sin(u * 9.0 - p2);
            w2_cols[x] = 0.56
                + 0.14 * self.fast_sin(u * 3.6 - p2 + 1.1)
                + 0.05 * self.fast_sin(u * 7.5 + p1);
            w3_cols[x] = 0.74
                + 0.12 * self.fast_sin(u * 5.2 + p3)
                + 0.04 * self.fast_sin(u * 10.5 - p1);
        }

        let u_slice = &u_cols[..cached];
        let w1_slice = &w1_cols[..cached];
        let w2_slice = &w2_cols[..cached];
        let w3_slice = &w3_cols[..cached];

        let render_band = |band: &mut [u32], y_start: usize| {
            let band_h = band.len() / width;
            for ly in 0..band_h {
                let v = ((y_start + ly) as f32 + 0.5) * inv_h;
                let sky_r = 0.04 + 0.08 * (1.0 - v) + 0.10 * v * v;
                let sky_g = 0.09 + 0.18 * (1.0 - v);
                let sky_b = 0.24 + 0.34 * (1.0 - v);

                let dst_row = &mut band[ly * width..ly * width + cached];
                for x in 0..cached {
                    let u = u_slice[x];
                    let d1 = v - w1_slice[x];
                    let d2 = v - w2_slice[x];
                    let d3 = v - w3_slice[x];

                    let s1 = ((d1 + 0.04) * 5.5).clamp(0.0, 1.0);
                    let c1 = 1.0 - (d1.abs() * 14.0).min(1.0);
                    let crest1 = c1 * c1;

                    let s2 = ((d2 + 0.03) * 6.0).clamp(0.0, 1.0);
                    let c2 = 1.0 - (d2.abs() * 16.0).min(1.0);
                    let crest2 = c2 * c2;

                    let s3 = ((d3 + 0.03) * 6.5).clamp(0.0, 1.0);
                    let c3 = 1.0 - (d3.abs() * 18.0).min(1.0);
                    let crest3 = c3 * c3;

                    let mut r = sky_r + ((0.06 + 0.14 * u) - sky_r) * s1 + crest1 * 0.42;
                    let mut g = sky_g + ((0.52 + 0.32 * (1.0 - u)) - sky_g) * s1 + crest1 * 0.68;
                    let mut b = sky_b + ((0.78 + 0.20 * u) - sky_b) * s1 + crest1 * 0.58;

                    let m2 = s2 * 0.82;
                    r += ((0.94 - 0.18 * u) - r) * m2 + crest2 * 0.48;
                    g += ((0.30 + 0.42 * u) - g) * m2 + crest2 * 0.34;
                    b += ((0.44 + 0.28 * (1.0 - u)) - b) * m2 + crest2 * 0.26;

                    let m3 = s3 * 0.88;
                    r += ((0.24 + 0.28 * u) - r) * m3 + crest3 * 0.36;
                    g += ((0.12 + 0.10 * (1.0 - u)) - g) * m3 + crest3 * 0.24;
                    b += ((0.46 + 0.32 * (1.0 - u)) - b) * m3 + crest3 * 0.52;

                    dst_row[x] = pack_rgb(r.clamp(0.0, 1.0), g.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
                }
            }
        };

        let threads = bg_threads(width * height, height);
        if threads <= 1 {
            render_band(&mut dst[..width * height], 0);
        } else {
            let band_rows = height.div_ceil(threads);
            std::thread::scope(|s| {
                let mut cur_y = 0;
                for band in dst[..width * height].chunks_mut(band_rows * width) {
                    let y0 = cur_y;
                    cur_y += band.len() / width;
                    s.spawn(move || render_band(band, y0));
                }
            });
        }
    }

    /// Two-octave animated value noise at full 1x1 native resolution using integer fixed-point math.
    fn render_noise(&self, dst: &mut [u32], width: usize, height: usize, t: f32) {
        let step_x = ((8.0 * 256.0) / width as f32) as i32;
        let step_y = ((5.0 * 256.0) / height as f32) as i32;
        let drift_x = (t * 0.45 * 256.0) as i32;
        let drift_y = (t * 0.28 * 256.0) as i32;

        let step_x2 = (step_x * 215) / 100;
        let step_y2 = (step_y * 215) / 100;
        let drift_x2 = -((drift_y * 140) / 100);
        let drift_y2 = (drift_x * 80) / 100;

        let render_band = |band: &mut [u32], y_start: usize| {
            let band_h = band.len() / width;
            let mut fy1 = drift_y + y_start as i32 * step_y;
            let mut fy2 = drift_y2 + y_start as i32 * step_y2;
            for ly in 0..band_h {
                let dst_row = &mut band[ly * width..(ly + 1) * width];
                let mut fx1 = drift_x;
                let mut fx2 = drift_x2;
                for slot in dst_row.iter_mut() {
                    let n1 = value_noise_fixed(fx1, fy1);
                    let n2 = value_noise_fixed(fx2, fy2);
                    let fbm = (n1 * 166 + n2 * 90) >> 8;

                    let band_hi = (fbm * 3) & 255;
                    let hi = if band_hi > 220 { (band_hi - 220) * 5 } else { 0 };

                    let r = (20 + ((fbm * 184) >> 8) + ((hi * 90) >> 8)).min(255) as u32;
                    let g_wave = 255 - ((fbm - 128).abs() << 1).min(255);
                    let g = (36 + ((g_wave * 174) >> 8) + ((hi * 76) >> 8)).min(255) as u32;
                    let b = (66 + (((255 - fbm) * 174) >> 8) + ((hi * 64) >> 8)).min(255) as u32;
                    *slot = (r << 16) | (g << 8) | b;

                    fx1 += step_x;
                    fx2 += step_x2;
                }
                fy1 += step_y;
                fy2 += step_y2;
            }
        };

        let threads = bg_threads(width * height, height);
        if threads <= 1 {
            render_band(&mut dst[..width * height], 0);
        } else {
            let band_rows = height.div_ceil(threads);
            std::thread::scope(|s| {
                let mut cur_y = 0;
                for band in dst[..width * height].chunks_mut(band_rows * width) {
                    let y0 = cur_y;
                    cur_y += band.len() / width;
                    s.spawn(move || render_band(band, y0));
                }
            });
        }
    }

    fn render_moving_shapes(&self, dst: &mut [u32], width: usize, height: usize, t: f32) {
        let wf = width as f32;
        let hf = height as f32;
        let inv_h = hf.recip();
        let min_dim = wf.min(hf);

        let orbs = [
            (
                wf * (0.30 + 0.22 * self.fast_sin(t * 0.85)),
                hf * (0.42 + 0.24 * self.fast_sin(t * 0.65 + 1.2)),
                min_dim * 0.16,
                (1.00_f32, 0.34_f32, 0.48_f32),
            ),
            (
                wf * (0.68 + 0.20 * self.fast_sin(t * 0.72 + 2.4)),
                hf * (0.55 + 0.22 * self.fast_sin(t * 0.90 + 0.4)),
                min_dim * 0.19,
                (0.16_f32, 0.82_f32, 0.96_f32),
            ),
            (
                wf * (0.50 + 0.28 * self.fast_sin(t * 0.55 + 4.0)),
                hf * (0.28 + 0.18 * self.fast_sin(t * 1.05 + 2.1)),
                min_dim * 0.13,
                (1.00_f32, 0.80_f32, 0.22_f32),
            ),
            (
                wf * (0.52 + 0.25 * self.fast_sin(t * 0.95 + 5.1)),
                hf * (0.72 + 0.16 * self.fast_sin(t * 0.60 + 3.6)),
                min_dim * 0.14,
                (0.62_f32, 0.40_f32, 1.00_f32),
            ),
        ];

        let stripe_shift = (t * 48.0) as i32;

        // Pass 1: Fast division-free wallpaper + power-of-2 diagonal stripes.
        for y in 0..height {
            let v = y as f32 * inv_h;
            let base_px = pack_rgb(
                0.09 + 0.10 * v,
                0.11 + 0.12 * (1.0 - v),
                0.22 + 0.18 * (1.0 - v),
            );
            let stripe_px = pack_rgb(
                (0.23 + 0.10 * v).min(1.0),
                (0.25 + 0.12 * (1.0 - v)).min(1.0),
                (0.37 + 0.18 * (1.0 - v)).min(1.0),
            );
            let row = y * width;
            let y_shift = y as i32 + stripe_shift;
            let dst_row = &mut dst[row..row + width];
            for (x, slot) in dst_row.iter_mut().enumerate() {
                *slot = if ((x as i32 + y_shift) & 63) < 8 {
                    stripe_px
                } else {
                    base_px
                };
            }
        }

        // Pass 2: Draw each orbiting disc strictly inside its tight AABB.
        const INV_255: f32 = 1.0 / 255.0;
        for &(cx, cy, rad, (cr, cg, cb)) in &orbs {
            let outer = rad + 1.5;
            let outer_sq = outer * outer;
            let inv_rad = rad.recip();
            let x0 = (cx - outer).floor().max(0.0) as usize;
            let y0 = (cy - outer).floor().max(0.0) as usize;
            let x1 = (cx + outer).ceil().min(wf) as usize;
            let y1 = (cy + outer).ceil().min(hf) as usize;

            for y in y0..y1 {
                let dy = y as f32 - cy;
                let dy_sq = dy * dy;
                let row = y * width;
                for x in x0..x1 {
                    let dx = x as f32 - cx;
                    let dist_sq = dx * dx + dy_sq;
                    if dist_sq < outer_sq {
                        let dist = dist_sq.sqrt();
                        let alpha = ((rad - dist) * 0.5 + 0.5).clamp(0.0, 1.0);
                        let shade = (1.0 - dist * inv_rad * 0.25).clamp(0.7, 1.0);
                        if alpha >= 0.999 {
                            dst[row + x] = pack_rgb(cr * shade, cg * shade, cb * shade);
                        } else {
                            let bg_px = dst[row + x];
                            let inv_a = 1.0 - alpha;
                            let r = ((bg_px >> 16) & 0xFF) as f32 * INV_255 * inv_a
                                + cr * shade * alpha;
                            let g = ((bg_px >> 8) & 0xFF) as f32 * INV_255 * inv_a
                                + cg * shade * alpha;
                            let b = (bg_px & 0xFF) as f32 * INV_255 * inv_a + cb * shade * alpha;
                            dst[row + x] = pack_rgb(r, g, b);
                        }
                    }
                }
            }
        }
    }

    fn render_optical_grid(&self, dst: &mut [u32], width: usize, height: usize, t: f32) {
        let shift_x = (t * 36.0) as i32;
        let shift_y = (t * 18.0) as i32;
        let band_h = (height / 6).max(1);

        for y in 0..height {
            let sy_total = y as i32 + shift_y;
            let y_line = (sy_total & 31) < 2;
            let y_cell = sy_total >> 5;
            let row = y * width;
            let band = (y / band_h) % 6;
            let (dark_px, bright_px) = match band {
                0 => (0x00_4D_17_1D, 0x00_C8_4D_5C),
                1 => (0x00_50_37_10, 0x00_CE_97_40),
                2 => (0x00_13_44_2E, 0x00_45_B6_82),
                3 => (0x00_0F_3B_4E, 0x00_3A_A2_CD),
                4 => (0x00_2E_22_4E, 0x00_81_68_CD),
                _ => (0x00_4B_1D_40, 0x00_C3_5C_AC),
            };

            let dst_row = &mut dst[row..row + width];
            if y_line {
                dst_row.fill(0x00_F0_F4_FA);
                continue;
            }
            for (x, slot) in dst_row.iter_mut().enumerate() {
                let sx_total = x as i32 + shift_x;
                if (sx_total & 31) < 2 {
                    *slot = 0x00_F0_F4_FA;
                } else if ((sx_total >> 5) ^ y_cell) & 1 == 0 {
                    *slot = dark_px;
                } else {
                    *slot = bright_px;
                }
            }
        }
    }

    /// Crisp light chessboard matching `liquid-glass-studio`'s default reference backdrop.
    fn render_studio_checker(&self, dst: &mut [u32], width: usize, height: usize, t: f32) {
        let shift = (t * 14.0) as i32;
        for y in 0..height {
            let y_cell = (y as i32 + shift) >> 5;
            let row = y * width;
            let dst_row = &mut dst[row..row + width];
            for (x, slot) in dst_row.iter_mut().enumerate() {
                let x_cell = (x as i32 + shift) >> 5;
                *slot = if (x_cell ^ y_cell) & 1 == 0 {
                    0x00_F4_F6_FA
                } else {
                    0x00_B8_C0_CE
                };
            }
        }
    }
}

#[inline]
fn bg_threads(pixels: usize, height: usize) -> usize {
    if pixels >= 65_536 && height >= 64 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .clamp(1, 4)
    } else {
        1
    }
}

#[inline]
fn hash_2d_u8(ix: i32, iy: i32) -> i32 {
    let mut n = (ix as u32).wrapping_mul(0x27d4_eb2d) ^ (iy as u32).wrapping_mul(0x1656_67b1);
    n ^= n >> 15;
    n = n.wrapping_mul(0x85eb_ca6b);
    n ^= n >> 13;
    (n & 0xFF) as i32
}

/// Pure integer 24.8 fixed-point 2D value noise returning `0..=255` with smoothstep easing.
#[inline]
fn value_noise_fixed(x_fp: i32, y_fp: i32) -> i32 {
    let ix = x_fp >> 8;
    let iy = y_fp >> 8;
    let tx = x_fp & 255;
    let ty = y_fp & 255;
    // Fixed-point Hermite smoothstep: t^2 * (3 - 2t) scaled to 0..256.
    let sx = (tx * tx * (768 - 2 * tx)) >> 16;
    let sy = (ty * ty * (768 - 2 * ty)) >> 16;

    let n00 = hash_2d_u8(ix, iy);
    let n10 = hash_2d_u8(ix + 1, iy);
    let n01 = hash_2d_u8(ix, iy + 1);
    let n11 = hash_2d_u8(ix + 1, iy + 1);

    let nx0 = n00 + (((n10 - n00) * sx) >> 8);
    let nx1 = n01 + (((n11 - n01) * sx) >> 8);
    nx0 + (((nx1 - nx0) * sy) >> 8)
}

#[inline]
fn pack_rgb(r: f32, g: f32, b: f32) -> u32 {
    let ri = (r * 255.0 + 0.5) as i32 as u32;
    let gi = (g * 255.0 + 0.5) as i32 as u32;
    let bi = (b * 255.0 + 0.5) as i32 as u32;
    (ri << 16) | (gi << 8) | bi
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_presets_render_and_animate_over_time() {
        let (w, h) = (96, 64);
        let mut frame_a = vec![0u32; w * h];
        let mut frame_b = vec![0u32; w * h];

        for preset in BackgroundPreset::ALL {
            let bg = DemoBackground::new(preset);
            bg.render(&mut frame_a, w, h, 0.0);
            bg.render(&mut frame_b, w, h, 1.5);
            assert_ne!(frame_a, frame_b, "preset {:?} did not animate", preset);
            let first = frame_a[0];
            assert!(
                frame_a.iter().any(|&px| px != first),
                "preset {:?} was flat",
                preset
            );
        }
    }

    #[test]
    fn invalid_time_and_zero_dimensions_are_safe() {
        let bg = DemoBackground::default();
        let mut buf = vec![0u32; 16];
        bg.render(&mut buf, 4, 4, f32::NAN);
        bg.render(&mut buf, 0, 4, 1.0);
        bg.render(&mut buf, 100, 100, 1.0);
    }
}

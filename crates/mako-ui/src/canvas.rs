//! Fast clipped 2D premultiplied-BGRA CPU `Canvas` shared across all Mako surfaces.

use shell_core::IconBitmap;
use tidal_glass::math::{
    ColorRgb, Vec2, continuous_corner_span, sdf_continuous_rect, sdf_continuous_rect_with_grad,
};
use tidal_glass::tidal_glass::{blend_premul_over, pack_premul_argb};

use crate::color::{blend_straight, lerp_premul, straight_to_premul, with_alpha};
use crate::geom::{RectF, inflate};
use crate::sdf::rounded_rect_sdf;

/// Exact bit-identical replacement for `(x + 127) / 255` across all `x in 0..=65025`.
#[inline(always)]
fn div255_round(x: u32) -> u32 {
    let t = x + 128;
    (t + (t >> 8)) >> 8
}

/// Blends a constant premultiplied pixel `src` over every pixel in `slice`, memoizing consecutive
/// identical destination pixels (so flat backgrounds like zebra stripes blend once per scanline).
#[inline]
fn blend_slice_constant(slice: &mut [u32], src: u32) {
    if slice.is_empty() || (src >> 24) == 0 {
        return;
    }
    if (src >> 24) == 255 {
        slice.fill(src);
        return;
    }
    let mut prev_dst = slice[0];
    let mut prev_out = blend_premul_over(prev_dst, src);
    for run in slice.chunks_mut(16) {
        // Sixteen of the same at once, as nearly all of a stripe is.
        if run.iter().fold(0, |other, &d| other | (d ^ prev_dst)) == 0 {
            run.fill(prev_out);
            continue;
        }
        for px in run {
            let d = *px;
            if d != prev_dst {
                prev_dst = d;
                prev_out = blend_premul_over(d, src);
            }
            *px = prev_out;
        }
    }
}

/// Prescales an `IconBitmap` to `(dst_w, dst_h)` using the exact same area-averaging box filter
/// (when downscaling > 1.5x) or bilinear filter as `Canvas::blit_bitmap`, so cached icons and
/// thumbnails can be blitted 1:1 on every subsequent frame with bit-identical output.
pub fn downscale_bitmap_exact(bmp: &IconBitmap, dst_w: u32, dst_h: u32) -> IconBitmap {
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    if !bmp.is_valid() || (bmp.width as usize == dw && bmp.height as usize == dh) {
        return bmp.clone();
    }
    let sw = bmp.width as usize;
    let sh = bmp.height as usize;
    let mut out = vec![0u32; dw * dh];
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;

    if scale_x > 1.5 || scale_y > 1.5 {
        for y in 0..dh {
            let sy0 = (y as f32 * scale_y).clamp(0.0, sh as f32);
            let sy1 = ((y as f32 + 1.0) * scale_y).clamp(0.0, sh as f32);
            let iy0 = (sy0.floor() as usize).min(sh - 1);
            let iy1 = (sy1.ceil() as usize).clamp(iy0 + 1, sh);
            let drow = y * dw;
            for x in 0..dw {
                let sx0 = (x as f32 * scale_x).clamp(0.0, sw as f32);
                let sx1 = ((x as f32 + 1.0) * scale_x).clamp(0.0, sw as f32);
                let ix0 = (sx0.floor() as usize).min(sw - 1);
                let ix1 = (sx1.ceil() as usize).clamp(ix0 + 1, sw);
                let mut sum = [0.0f32; 4];
                let mut weight = 0.0f32;
                for sy in iy0..iy1 {
                    let wy = ((sy as f32 + 1.0).min(sy1) - (sy as f32).max(sy0)).max(0.0);
                    let srow = &bmp.bgra_premul[sy * sw..(sy + 1) * sw];
                    for (sx, &p) in srow.iter().enumerate().take(ix1).skip(ix0) {
                        let wx = ((sx as f32 + 1.0).min(sx1) - (sx as f32).max(sx0)).max(0.0);
                        let w = wx * wy;
                        if w <= 0.0 {
                            continue;
                        }
                        sum[0] += ((p >> 24) & 0xFF) as f32 * w;
                        sum[1] += ((p >> 16) & 0xFF) as f32 * w;
                        sum[2] += ((p >> 8) & 0xFF) as f32 * w;
                        sum[3] += (p & 0xFF) as f32 * w;
                        weight += w;
                    }
                }
                if weight <= 1e-6 {
                    continue;
                }
                let inv = 1.0 / weight;
                let a = (sum[0] * inv + 0.5) as u32;
                if a == 0 {
                    continue;
                }
                let a = a.min(255);
                let r = ((sum[1] * inv + 0.5) as u32).min(a);
                let g = ((sum[2] * inv + 0.5) as u32).min(a);
                let b = ((sum[3] * inv + 0.5) as u32).min(a);
                out[drow + x] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
        return IconBitmap::new(dw as u32, dh as u32, out);
    }

    let max_sx = (sw - 1) as f32;
    let max_sy = (sh - 1) as f32;
    for y in 0..dh {
        let fy = y as f32 + 0.5;
        let sy = (fy * scale_y - 0.5).clamp(0.0, max_sy);
        let iy0 = sy as usize;
        let iy1 = (iy0 + 1).min(sh - 1);
        let ty = sy - iy0 as f32;
        let ity = 1.0 - ty;
        let srow0 = &bmp.bgra_premul[iy0 * sw..(iy0 + 1) * sw];
        let srow1 = &bmp.bgra_premul[iy1 * sw..(iy1 + 1) * sw];
        let drow = y * dw;
        for x in 0..dw {
            let fx = x as f32 + 0.5;
            let sx = (fx * scale_x - 0.5).clamp(0.0, max_sx);
            let ix0 = sx as usize;
            let ix1 = (ix0 + 1).min(sw - 1);
            let tx = sx - ix0 as f32;
            let itx = 1.0 - tx;

            let p00 = srow0[ix0];
            let p10 = srow0[ix1];
            let p01 = srow1[ix0];
            let p11 = srow1[ix1];
            if (p00 | p10 | p01 | p11) == 0 {
                continue;
            }

            let w00 = itx * ity;
            let w10 = tx * ity;
            let w01 = itx * ty;
            let w11 = tx * ty;

            let a = (((p00 >> 24) & 0xFF) as f32 * w00
                + ((p10 >> 24) & 0xFF) as f32 * w10
                + ((p01 >> 24) & 0xFF) as f32 * w01
                + ((p11 >> 24) & 0xFF) as f32 * w11
                + 0.5) as u32;
            if a == 0 {
                continue;
            }
            let a = a.min(255);
            let r = (((p00 >> 16) & 0xFF) as f32 * w00
                + ((p10 >> 16) & 0xFF) as f32 * w10
                + ((p01 >> 16) & 0xFF) as f32 * w01
                + ((p11 >> 16) & 0xFF) as f32 * w11
                + 0.5) as u32;
            let g = (((p00 >> 8) & 0xFF) as f32 * w00
                + ((p10 >> 8) & 0xFF) as f32 * w10
                + ((p01 >> 8) & 0xFF) as f32 * w01
                + ((p11 >> 8) & 0xFF) as f32 * w11
                + 0.5) as u32;
            let b = ((p00 & 0xFF) as f32 * w00
                + (p10 & 0xFF) as f32 * w10
                + (p01 & 0xFF) as f32 * w01
                + (p11 & 0xFF) as f32 * w11
                + 0.5) as u32;
            out[drow + x] = (a << 24) | (r.min(a) << 16) | (g.min(a) << 8) | b.min(a);
        }
    }
    IconBitmap::new(dw as u32, dh as u32, out)
}

/// Integer pixel clipping rectangle `[x0, x1) x [y0, y1)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl ClipRect {
    pub fn from_size(w: usize, h: usize) -> Self {
        Self {
            x0: 0,
            y0: 0,
            x1: w as i32,
            y1: h as i32,
        }
    }

    pub fn from_rect_f(r: RectF) -> Self {
        Self {
            x0: r.x.floor() as i32,
            y0: r.y.floor() as i32,
            x1: r.right().ceil() as i32,
            y1: r.bottom().ceil() as i32,
        }
    }

    #[inline]
    pub fn intersect(self, other: Self) -> Self {
        Self {
            x0: self.x0.max(other.x0),
            y0: self.y0.max(other.y0),
            x1: self.x1.min(other.x1),
            y1: self.y1.min(other.y1),
        }
    }

    #[inline]
    pub fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }
}

/// Mutable view over a top-down 32-bit `0xAARRGGBB` (BGRA little-endian) framebuffer with clipping.
pub struct Canvas<'a> {
    pub pixels: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    pub clip: ClipRect,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: usize, height: usize) -> Self {
        Self {
            pixels,
            width,
            height,
            clip: ClipRect::from_size(width, height),
        }
    }

    pub fn with_clip(&mut self, rect: ClipRect) -> Canvas<'_> {
        let clip = self.clip.intersect(rect);
        Canvas {
            pixels: self.pixels,
            width: self.width,
            height: self.height,
            clip,
        }
    }

    /// Has what `area` shows go `dx` and `dy` pixels further in it. What goes out of it is gone,
    /// and what nothing came to keeps its old pixels, to be drawn over.
    pub fn slide(&mut self, area: ClipRect, dx: i32, dy: i32) {
        let area = area.intersect(self.clip);
        let (x0, x1) = (area.x0.max(area.x0 + dx), area.x1.min(area.x1 + dx));
        let (y0, y1) = (area.y0.max(area.y0 + dy), area.y1.min(area.y1 + dy));
        if x0 >= x1 || y0 >= y1 || (dx, dy) == (0, 0) {
            return;
        }
        let (width, len) = (self.width, (x1 - x0) as usize);
        let line = |y: i32| {
            let from = (y - dy) as usize * width + (x0 - dx) as usize;
            self.pixels.copy_within(from..from + len, y as usize * width + x0 as usize);
        };
        // From the side they go to: no line is written over before it went.
        if dy > 0 {
            (y0..y1).rev().for_each(line);
        } else {
            (y0..y1).for_each(line);
        }
    }

    /// Returns whether `rect` intersects the current clip rectangle.
    #[inline]
    pub fn is_visible(&self, rect: RectF) -> bool {
        !ClipRect::from_rect_f(rect).intersect(self.clip).is_empty()
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, premul_argb: u32) {
        if x < self.clip.x0 || x >= self.clip.x1 || y < self.clip.y0 || y >= self.clip.y1 {
            return;
        }
        let idx = (y as usize) * self.width + (x as usize);
        self.pixels[idx] = blend_premul_over(self.pixels[idx], premul_argb);
    }

    /// Clears an axis-aligned rectangle to fully transparent (`0x00_000000`) for DComp glass regions.
    pub fn clear_rect(&mut self, rect: RectF) {
        let bounds = ClipRect::from_rect_f(rect).intersect(self.clip);
        if bounds.is_empty() {
            return;
        }
        for y in bounds.y0..bounds.y1 {
            let row = (y as usize) * self.width;
            self.pixels[row + bounds.x0 as usize..row + bounds.x1 as usize].fill(0);
        }
    }

    /// Clears a rounded rectangle to fully transparent, its edge anti-aliased: what lies under a
    /// panel of glass (its own shadow, a veil) does not show through it.
    pub fn clear_rounded_rect(&mut self, rect: RectF, radius: f32) {
        let area = ClipRect::from_rect_f(rect).intersect(self.clip);
        if area.is_empty() {
            return;
        }
        for y in area.y0..area.y1 {
            for x in area.x0..area.x1 {
                let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
                let kept = ((d + 0.5).clamp(0.0, 1.0) * 256.0) as u32;
                let px = &mut self.pixels[y as usize * self.width + x as usize];
                let pair = |two: u32| (((two & 0x00FF_00FF) * kept) >> 8) & 0x00FF_00FF;
                *px = pair(*px) | (pair(*px >> 8) << 8);
            }
        }
    }

    /// Fills an axis-aligned rectangle with straight-alpha `argb` (`0xAARRGGBB`).
    pub fn fill_rect(&mut self, rect: RectF, argb: u32) {
        let a = (argb >> 24) & 0xFF;
        if a == 0 {
            return;
        }
        let bounds = ClipRect::from_rect_f(rect).intersect(self.clip);
        if bounds.is_empty() {
            return;
        }
        if a == 255 {
            let solid = argb;
            for y in bounds.y0..bounds.y1 {
                let row = (y as usize) * self.width;
                self.pixels[row + bounds.x0 as usize..row + bounds.x1 as usize].fill(solid);
            }
        } else {
            let premul = straight_to_premul(argb);
            for y in bounds.y0..bounds.y1 {
                let row = (y as usize) * self.width;
                let line = &mut self.pixels[row + bounds.x0 as usize..row + bounds.x1 as usize];
                blend_slice_constant(line, premul);
            }
        }
    }

    /// Fast analytic anti-aliased rounded rectangle fill (interior rows use `slice::fill`).
    pub fn fill_rounded_rect(&mut self, rect: RectF, radius: f32, argb: u32) {
        let alpha_u8 = (argb >> 24) & 0xFF;
        if alpha_u8 == 0 || rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let r = radius.clamp(0.0, (rect.width * 0.5).min(rect.height * 0.5));
        if r <= 0.5 {
            self.fill_rect(rect, argb);
            return;
        }
        let bounds = ClipRect::from_rect_f(RectF::new(
            rect.x - 1.0,
            rect.y - 1.0,
            rect.width + 2.0,
            rect.height + 2.0,
        ))
        .intersect(self.clip);
        if bounds.is_empty() {
            return;
        }

        let base_a = alpha_u8 as f32 / 255.0;
        let col = ColorRgb::from_xrgb(argb & 0x00FF_FFFF);
        let full_premul = pack_premul_argb(col, base_a);
        let is_opaque = alpha_u8 == 255;

        let cx = rect.center_x();
        let cy = rect.center_y();
        let half_x = rect.width * 0.5;
        let half_y = rect.height * 0.5;
        let half = Vec2::new(half_x, half_y);
        let span = continuous_corner_span(half, r);

        let fast_x0 = (rect.x + span + 1.0).ceil() as i32;
        let fast_x1 = (rect.right() - span - 1.0).floor() as i32;
        let fast_y0 = (rect.y + span + 1.0).ceil() as i32;
        let fast_y1 = (rect.bottom() - span - 1.0).floor() as i32;

        for y in bounds.y0..bounds.y1 {
            let fy = y as f32 + 0.5;
            let row_off = (y as usize) * self.width;
            let dy = (fy - cy).abs();
            let in_mid_y = y >= fast_y0 && y < fast_y1;

            if in_mid_y {
                let lx0 = bounds.x0;
                let lx1 = ((rect.x + 1.5).ceil() as i32).clamp(bounds.x0, bounds.x1);
                let rx0 = ((rect.right() - 1.5).floor() as i32).clamp(lx1, bounds.x1);
                let rx1 = bounds.x1;

                for x in lx0..lx1 {
                    let fx = x as f32 + 0.5;
                    let d = (fx - cx).abs() - half_x;
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 1e-3 {
                        let idx = row_off + x as usize;
                        self.pixels[idx] = blend_premul_over(
                            self.pixels[idx],
                            pack_premul_argb(col, base_a * cov),
                        );
                    }
                }
                if lx1 < rx0 {
                    let slice = &mut self.pixels[row_off + lx1 as usize..row_off + rx0 as usize];
                    if is_opaque {
                        slice.fill(full_premul);
                    } else {
                        blend_slice_constant(slice, full_premul);
                    }
                }
                for x in rx0..rx1 {
                    let fx = x as f32 + 0.5;
                    let d = (fx - cx).abs() - half_x;
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 1e-3 {
                        let idx = row_off + x as usize;
                        self.pixels[idx] = blend_premul_over(
                            self.pixels[idx],
                            pack_premul_argb(col, base_a * cov),
                        );
                    }
                }
                continue;
            }

            // Between its corners a line of the rectangle is as far from the edge at every pixel.
            let straight_x0 = fast_x0.clamp(bounds.x0, bounds.x1);
            let straight_x1 = fast_x1.clamp(straight_x0, bounds.x1);
            if straight_x0 < straight_x1 {
                let src = if dy <= half_y - 1.0 {
                    full_premul
                } else {
                    let fx = straight_x0 as f32 + 0.5;
                    let d = sdf_continuous_rect(Vec2::new(fx - cx, fy - cy), half, r);
                    let cov = (0.5 - d).clamp(0.0, 1.0);
                    if cov > 1e-3 { pack_premul_argb(col, base_a * cov) } else { 0 }
                };
                let line = row_off + straight_x0 as usize..row_off + straight_x1 as usize;
                blend_slice_constant(&mut self.pixels[line], src);
            }
            for x in (bounds.x0..straight_x0).chain(straight_x1..bounds.x1) {
                let fx = x as f32 + 0.5;
                let d = sdf_continuous_rect(Vec2::new(fx - cx, fy - cy), half, r);
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let idx = row_off + x as usize;
                    self.pixels[idx] =
                        blend_premul_over(self.pixels[idx], pack_premul_argb(col, base_a * cov));
                }
            }
        }
    }

    /// A rounded rectangle lit from above: `top` fades linearly to `bottom`.
    pub fn fill_rounded_gradient(&mut self, rect: RectF, radius: f32, top: u32, bottom: u32) {
        let y0 = self.clip.y0.max(rect.y.floor() as i32);
        let y1 = self.clip.y1.min(rect.bottom().ceil() as i32);
        for y in y0..y1 {
            let t = ((y as f32 + 0.5 - rect.y) / rect.height.max(1.0)).clamp(0.0, 1.0);
            let mut line = self.with_clip(ClipRect::from_rect_f(RectF::new(
                rect.x.floor(),
                y as f32,
                rect.width.ceil() + 1.0,
                1.0,
            )));
            line.fill_rounded_rect(rect, radius, blend_straight(top, bottom, t));
        }
    }

    /// Paints `premul` over whatever lies outside the rounded corners of `rect`, giving a blitted
    /// bitmap anti-aliased rounded corners over a known solid background color.
    pub fn round_corners(&mut self, rect: RectF, radius: f32, premul: u32) {
        let clip = self.clip.intersect(ClipRect::from_rect_f(rect));
        let span = continuous_corner_span(Vec2::new(rect.width * 0.5, rect.height * 0.5), radius);
        let r = span.ceil() as i32 + 1;
        let (left, right) = (rect.x.floor() as i32 + r, rect.right().ceil() as i32 - r);
        let (top, bottom) = (rect.y.floor() as i32 + r, rect.bottom().ceil() as i32 - r);
        for y in clip.y0.max(0)..clip.y1 {
            if y >= top && y < bottom {
                continue;
            }
            for x in clip.x0.max(0)..clip.x1 {
                if x >= left && x < right {
                    continue;
                }
                let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
                let outside = (d + 0.5).clamp(0.0, 1.0);
                if outside > 0.0 {
                    let index = y as usize * self.width + x as usize;
                    self.pixels[index] = lerp_premul(self.pixels[index], premul, outside);
                }
            }
        }
    }

    /// Renders a soft macOS drop shadow behind a rounded rectangle (skips interior pixels).
    pub fn draw_rounded_shadow(
        &mut self,
        rect: RectF,
        radius: f32,
        spread: f32,
        offset_y: f32,
        argb: u32,
    ) {
        let base_a = ((argb >> 24) & 0xFF) as f32 / 255.0;
        if base_a <= 1e-3 || spread <= 0.5 {
            return;
        }
        let col = ColorRgb::from_xrgb(argb & 0x00FF_FFFF);
        let shifted = RectF::new(rect.x, rect.y + offset_y, rect.width, rect.height);
        let bounds = ClipRect::from_rect_f(RectF::new(
            shifted.x - spread,
            shifted.y - spread,
            shifted.width + spread * 2.0,
            shifted.height + spread * 2.0,
        ))
        .intersect(self.clip);
        if bounds.is_empty() {
            return;
        }

        let cx = shifted.center_x();
        let cy = shifted.center_y();
        let half_x = shifted.width * 0.5;
        let half_y = shifted.height * 0.5;
        let half = Vec2::new(half_x, half_y);
        let r = radius.clamp(0.0, half_x.min(half_y));
        let span = continuous_corner_span(half, r);
        let inner_x = (half_x - span).max(0.0);
        let straight_inner_x = (half_x - 1.5).max(0.0);
        let inv_spread = 1.0 / spread;

        for y in bounds.y0..bounds.y1 {
            let fy = y as f32 + 0.5;
            let dy = (fy - cy).abs();
            let row_off = (y as usize) * self.width;
            let skip_half = if dy <= half_y - span {
                straight_inner_x
            } else if dy < half_y - 2.0 {
                inner_x
            } else {
                0.0
            };
            let (skip_x0, skip_x1) = if skip_half > 0.0 {
                let x0 = (cx - skip_half - 0.5).ceil() as i32;
                let x1 = (cx + skip_half - 0.5).floor() as i32 + 1;
                let x0 = x0.clamp(bounds.x0, bounds.x1);
                let x1 = x1.clamp(x0, bounds.x1);
                (x0, x1)
            } else {
                (bounds.x1, bounds.x1)
            };
            for x in (bounds.x0..skip_x0).chain(skip_x1..bounds.x1) {
                let fx = x as f32 + 0.5;
                let d = sdf_continuous_rect(Vec2::new(fx - cx, fy - cy), half, r);
                if d > -1.0 && d < spread {
                    let t = (1.0 - (d.max(0.0) * inv_spread)).clamp(0.0, 1.0);
                    let a = t * t * base_a;
                    if a > 1e-3 {
                        let idx = row_off + x as usize;
                        self.pixels[idx] =
                            blend_premul_over(self.pixels[idx], pack_premul_argb(col, a));
                    }
                }
            }
        }
    }

    /// A drop shadow cast beneath a floating glass pane without leaving an unshaded gap below
    /// the lower edge when `drop > 1.0`.
    pub fn drop_shadow(&mut self, pane: RectF, radius: f32, spread: f32, drop: f32, argb: u32) {
        let drop = drop.clamp(0.0, pane.height * 0.5);
        let low = RectF::new(pane.x, pane.y + drop, pane.width, pane.height - drop);
        self.draw_rounded_shadow(low, radius, spread, drop.min(1.0), argb);
    }

    /// Draws the signature macOS 1px inner specular glass rim (top brighter -> bottom subtle)
    /// using continuous superellipse/rounded SDF for Liquid Glass fidelity.
    pub fn stroke_rounded_rect_specular(
        &mut self,
        rect: RectF,
        radius: f32,
        top_argb: u32,
        bottom_argb: u32,
    ) {
        if rect.width <= 2.0 || rect.height <= 2.0 {
            return;
        }
        let bounds = ClipRect::from_rect_f(RectF::new(
            rect.x - 1.5,
            rect.y - 1.5,
            rect.width + 3.0,
            rect.height + 3.0,
        ))
        .intersect(self.clip);
        if bounds.is_empty() {
            return;
        }

        let top_a = ((top_argb >> 24) & 0xFF) as f32 / 255.0;
        let bot_a = ((bottom_argb >> 24) & 0xFF) as f32 / 255.0;
        let top_col = ColorRgb::from_xrgb(top_argb & 0x00FF_FFFF);
        let bot_col = ColorRgb::from_xrgb(bottom_argb & 0x00FF_FFFF);

        let cx = rect.center_x();
        let cy = rect.center_y();
        let half = Vec2::new(rect.width * 0.5, rect.height * 0.5);
        let r = radius.clamp(0.0, half.x.min(half.y));
        let span = continuous_corner_span(half, r);
        let inv_h = 1.0 / rect.height.max(1.0);

        for y in bounds.y0..bounds.y1 {
            let fy = y as f32 + 0.5;
            let vt = ((fy - rect.y) * inv_h).clamp(0.0, 1.0);
            let a_line = top_a + (bot_a - top_a) * vt;
            if a_line <= 1e-3 {
                continue;
            }
            let col = top_col.lerp(bot_col, vt);
            let dy = (fy - cy).abs();
            let row_off = (y as usize) * self.width;

            for x in bounds.x0..bounds.x1 {
                let fx = x as f32 + 0.5;
                let dx = (fx - cx).abs();
                if dx < half.x - span.max(3.0) && dy < half.y - 3.0 {
                    continue;
                }
                let (d, _) = sdf_continuous_rect_with_grad(Vec2::new(fx - cx, fy - cy), half, r);
                if d > -1.6 && d < 0.4 {
                    let ring = (1.0 - ((d + 0.55).abs() / 0.85)).clamp(0.0, 1.0);
                    let a = ring * a_line;
                    if a > 1e-3 {
                        let idx = row_off + x as usize;
                        self.pixels[idx] =
                            blend_premul_over(self.pixels[idx], pack_premul_argb(col, a));
                    }
                }
            }
        }
    }

    /// Draws an analytic outer keyboard focus ring concentric with `rect` and `radius`.
    pub fn focus_ring(&mut self, rect: RectF, radius: f32, color: u32, scale: f32) {
        const FOCUS_RING_GAP: f32 = 1.0;
        const FOCUS_RING_WIDTH: f32 = 2.0;
        let (gap, outer) = (
            FOCUS_RING_GAP * scale,
            (FOCUS_RING_GAP + FOCUS_RING_WIDTH) * scale,
        );
        let radius = radius.clamp(0.0, rect.width.min(rect.height) * 0.5);
        let area = self
            .clip
            .intersect(ClipRect::from_rect_f(inflate(rect, outer + 1.0)));
        for y in area.y0.max(0)..area.y1 {
            for x in area.x0.max(0)..area.x1 {
                let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
                let coverage = (d - gap + 0.5).min(outer - d + 0.5).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend_pixel(x, y, straight_to_premul(with_alpha(color, coverage)));
                }
            }
        }
    }

    /// Fills where `distance` (in pixels, negative inside) places a shape with anti-aliased edges
    /// inside `bounds`.
    pub fn fill_sdf(&mut self, bounds: RectF, argb: u32, distance: impl Fn(f32, f32) -> f32) {
        let clip = ClipRect::from_rect_f(bounds).intersect(self.clip);
        if clip.is_empty() {
            return;
        }
        for y in clip.y0..clip.y1 {
            let py = y as f32 + 0.5;
            for x in clip.x0..clip.x1 {
                let coverage = (0.5 - distance(x as f32 + 0.5, py)).clamp(0.0, 1.0);
                if coverage > 0.0 {
                    self.blend_pixel(x, y, straight_to_premul(with_alpha(argb, coverage)));
                }
            }
        }
    }

    /// Draws an anti-aliased solid circle.
    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, argb: u32) {
        let base_a = ((argb >> 24) & 0xFF) as f32 / 255.0;
        if base_a <= 1e-3 || radius <= 0.1 {
            return;
        }
        let col = ColorRgb::from_xrgb(argb & 0x00FF_FFFF);
        let bounds = ClipRect::from_rect_f(RectF::new(
            cx - radius - 1.5,
            cy - radius - 1.5,
            (radius + 1.5) * 2.0,
            (radius + 1.5) * 2.0,
        ))
        .intersect(self.clip);
        if bounds.is_empty() {
            return;
        }
        for y in bounds.y0..bounds.y1 {
            let dy = (y as f32 + 0.5) - cy;
            let row_off = (y as usize) * self.width;
            for x in bounds.x0..bounds.x1 {
                let dx = (x as f32 + 0.5) - cx;
                let d = (dx * dx + dy * dy).sqrt() - radius;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 1e-3 {
                    let idx = row_off + x as usize;
                    self.pixels[idx] =
                        blend_premul_over(self.pixels[idx], pack_premul_argb(col, base_a * cov));
                }
            }
        }
    }

    /// Blits a premultiplied `IconBitmap` into `dst_rect` with 1:1 fast path, exact area
    /// box-downscaling (when downscaling > 1.5x), or bilinear filtering.
    pub fn blit_bitmap(&mut self, bmp: &IconBitmap, dst_rect: RectF, opacity: f32) {
        if !bmp.is_valid() || opacity <= 1e-3 || dst_rect.width <= 0.0 || dst_rect.height <= 0.0 {
            return;
        }
        let bounds = ClipRect::from_rect_f(dst_rect).intersect(self.clip);
        if bounds.is_empty() {
            return;
        }

        let sw = bmp.width as usize;
        let sh = bmp.height as usize;

        if (dst_rect.width - sw as f32).abs() < 0.1
            && (dst_rect.height - sh as f32).abs() < 0.1
            && (opacity - 1.0).abs() < 1e-3
        {
            let ox = dst_rect.x.round() as i32;
            let oy = dst_rect.y.round() as i32;
            let y0 = bounds.y0.max(oy);
            let y1 = bounds.y1.min(oy + sh as i32);
            let x0 = bounds.x0.max(ox);
            let x1 = bounds.x1.min(ox + sw as i32);
            if x0 >= x1 || y0 >= y1 {
                return;
            }
            let src_x0 = (x0 - ox) as usize;
            let span = (x1 - x0) as usize;
            for y in y0..y1 {
                let sy = (y - oy) as usize;
                let src_row = &bmp.bgra_premul[sy * sw + src_x0..sy * sw + src_x0 + span];
                let dst_start = (y as usize) * self.width + x0 as usize;
                let dst_row = &mut self.pixels[dst_start..dst_start + span];
                for (dst, &px) in dst_row.iter_mut().zip(src_row) {
                    if px == 0 {
                        continue;
                    }
                    if px >= 0xFF00_0000 {
                        *dst = px;
                    } else {
                        *dst = blend_premul_over(*dst, px);
                    }
                }
            }
            return;
        }
        self.blit_scaled(bmp, dst_rect, opacity, false, 0.0);
    }

    /// Blits a premultiplied `IconBitmap` into `dst_rect` clipped to a continuous rounded rect.
    pub fn blit_bitmap_rounded(
        &mut self,
        bmp: &IconBitmap,
        dst_rect: RectF,
        radius: f32,
        opacity: f32,
    ) {
        self.blit_scaled(bmp, dst_rect, opacity, false, radius.max(0.0));
    }

    /// The same for a bitmap that is on its way: also at its own size it is put between two pixels
    /// where `dst_rect` is, and not on the nearest one, and its edges cover pixels in part.
    pub fn blit_bitmap_between(&mut self, bmp: &IconBitmap, dst_rect: RectF, opacity: f32) {
        self.blit_scaled(bmp, dst_rect, opacity, true, 0.0);
    }

    fn blit_scaled(
        &mut self,
        bmp: &IconBitmap,
        dst_rect: RectF,
        opacity: f32,
        soft_edges: bool,
        radius: f32,
    ) {
        if !bmp.is_valid() || opacity <= 1e-3 || dst_rect.width <= 0.0 || dst_rect.height <= 0.0 {
            return;
        }
        let bounds = ClipRect::from_rect_f(dst_rect).intersect(self.clip);
        if bounds.is_empty() {
            return;
        }
        let (sw, sh) = (bmp.width as usize, bmp.height as usize);
        let half = Vec2::new(dst_rect.width * 0.5, dst_rect.height * 0.5);
        let cx = dst_rect.center_x();
        let cy = dst_rect.center_y();
        let rad = radius.clamp(0.0, half.x.min(half.y));
        let corner_span = if rad > 0.0 {
            continuous_corner_span(half, rad)
        } else {
            0.0
        };
        let corner_cov = |x: i32, y: i32| -> f32 {
            if rad <= 0.0 {
                return 1.0;
            }
            let fx = x as f32 + 0.5 - cx;
            let fy = y as f32 + 0.5 - cy;
            if fx.abs() < half.x - corner_span && fy.abs() < half.y - corner_span {
                return 1.0;
            }
            let (d, _) = sdf_continuous_rect_with_grad(Vec2::new(fx, fy), half, rad);
            (0.5 - d).clamp(0.0, 1.0)
        };
        // How much of the pixel that starts at `from` is between `from` and `to`.
        let covered = |at: i32, from: f32, to: f32| {
            if soft_edges {
                ((at as f32 + 1.0).min(to) - (at as f32).max(from)).clamp(0.0, 1.0)
            } else {
                1.0
            }
        };

        let scale_x = sw as f32 / dst_rect.width.max(1.0);
        let scale_y = sh as f32 / dst_rect.height.max(1.0);

        // Exact area-averaging box filter when downscaling steeply to avoid icon aliasing.
        if scale_x > 1.5 || scale_y > 1.5 {
            for y in bounds.y0..bounds.y1 {
                let sy0 = ((y as f32 - dst_rect.y) * scale_y).clamp(0.0, sh as f32);
                let sy1 = ((y as f32 + 1.0 - dst_rect.y) * scale_y).clamp(0.0, sh as f32);
                let iy0 = (sy0.floor() as usize).min(sh - 1);
                let iy1 = (sy1.ceil() as usize).clamp(iy0 + 1, sh);
                let drow = (y as usize) * self.width;
                let cover_y = covered(y, dst_rect.y, dst_rect.bottom());
                for x in bounds.x0..bounds.x1 {
                    let cc = corner_cov(x, y);
                    if cc <= 1e-3 {
                        continue;
                    }
                    let opacity = opacity * cover_y * covered(x, dst_rect.x, dst_rect.right()) * cc;
                    let sx0 = ((x as f32 - dst_rect.x) * scale_x).clamp(0.0, sw as f32);
                    let sx1 = ((x as f32 + 1.0 - dst_rect.x) * scale_x).clamp(0.0, sw as f32);
                    let ix0 = (sx0.floor() as usize).min(sw - 1);
                    let ix1 = (sx1.ceil() as usize).clamp(ix0 + 1, sw);
                    let mut sum = [0.0f32; 4];
                    let mut weight = 0.0f32;
                    for sy in iy0..iy1 {
                        let wy = ((sy as f32 + 1.0).min(sy1) - (sy as f32).max(sy0)).max(0.0);
                        let srow = &bmp.bgra_premul[sy * sw..(sy + 1) * sw];
                        for (sx, &p) in srow.iter().enumerate().take(ix1).skip(ix0) {
                            let wx = ((sx as f32 + 1.0).min(sx1) - (sx as f32).max(sx0)).max(0.0);
                            let w = wx * wy;
                            if w <= 0.0 {
                                continue;
                            }
                            sum[0] += ((p >> 24) & 0xFF) as f32 * w;
                            sum[1] += ((p >> 16) & 0xFF) as f32 * w;
                            sum[2] += ((p >> 8) & 0xFF) as f32 * w;
                            sum[3] += (p & 0xFF) as f32 * w;
                            weight += w;
                        }
                    }
                    if weight <= 1e-6 {
                        continue;
                    }
                    let inv = opacity / weight;
                    let a = (sum[0] * inv + 0.5) as u32;
                    if a == 0 {
                        continue;
                    }
                    let a = a.min(255);
                    let r = ((sum[1] * inv + 0.5) as u32).min(a);
                    let g = ((sum[2] * inv + 0.5) as u32).min(a);
                    let b = ((sum[3] * inv + 0.5) as u32).min(a);
                    let sampled = (a << 24) | (r << 16) | (g << 8) | b;
                    let idx = drow + x as usize;
                    self.pixels[idx] = blend_premul_over(self.pixels[idx], sampled);
                }
            }
            return;
        }

        let max_sx = (sw - 1) as f32;
        let max_sy = (sh - 1) as f32;

        for y in bounds.y0..bounds.y1 {
            let fy = y as f32 + 0.5;
            let sy = ((fy - dst_rect.y) * scale_y - 0.5).clamp(0.0, max_sy);
            let iy0 = sy as usize;
            let iy1 = (iy0 + 1).min(sh - 1);
            let ty = sy - iy0 as f32;
            let ity = 1.0 - ty;
            let srow0 = &bmp.bgra_premul[iy0 * sw..(iy0 + 1) * sw];
            let srow1 = &bmp.bgra_premul[iy1 * sw..(iy1 + 1) * sw];
            let drow = (y as usize) * self.width;
            let cover_y = covered(y, dst_rect.y, dst_rect.bottom());

            for x in bounds.x0..bounds.x1 {
                let cc = corner_cov(x, y);
                if cc <= 1e-3 {
                    continue;
                }
                let opacity = opacity * cover_y * covered(x, dst_rect.x, dst_rect.right()) * cc;
                let fx = x as f32 + 0.5;
                let sx = ((fx - dst_rect.x) * scale_x - 0.5).clamp(0.0, max_sx);
                let ix0 = sx as usize;
                let ix1 = (ix0 + 1).min(sw - 1);
                let tx = sx - ix0 as f32;
                let itx = 1.0 - tx;

                let p00 = srow0[ix0];
                let p10 = srow0[ix1];
                let p01 = srow1[ix0];
                let p11 = srow1[ix1];
                if (p00 | p10 | p01 | p11) == 0 {
                    continue;
                }

                let w00 = itx * ity * opacity;
                let w10 = tx * ity * opacity;
                let w01 = itx * ty * opacity;
                let w11 = tx * ty * opacity;

                let a = (((p00 >> 24) & 0xFF) as f32 * w00
                    + ((p10 >> 24) & 0xFF) as f32 * w10
                    + ((p01 >> 24) & 0xFF) as f32 * w01
                    + ((p11 >> 24) & 0xFF) as f32 * w11
                    + 0.5) as u32;
                if a == 0 {
                    continue;
                }
                let a = a.min(255);
                let r = (((p00 >> 16) & 0xFF) as f32 * w00
                    + ((p10 >> 16) & 0xFF) as f32 * w10
                    + ((p01 >> 16) & 0xFF) as f32 * w01
                    + ((p11 >> 16) & 0xFF) as f32 * w11
                    + 0.5) as u32;
                let g = (((p00 >> 8) & 0xFF) as f32 * w00
                    + ((p10 >> 8) & 0xFF) as f32 * w10
                    + ((p01 >> 8) & 0xFF) as f32 * w01
                    + ((p11 >> 8) & 0xFF) as f32 * w11
                    + 0.5) as u32;
                let b = ((p00 & 0xFF) as f32 * w00
                    + (p10 & 0xFF) as f32 * w10
                    + (p01 & 0xFF) as f32 * w01
                    + (p11 & 0xFF) as f32 * w11
                    + 0.5) as u32;

                let sampled = (a << 24) | (r.min(a) << 16) | (g.min(a) << 8) | b.min(a);
                let idx = drow + x as usize;
                self.pixels[idx] = blend_premul_over(self.pixels[idx], sampled);
            }
        }
    }

    /// Blits a single-channel alpha mask bitmap tinted with `argb`.
    pub fn blit_alpha_mask(
        &mut self,
        mask: &[u8],
        mask_w: usize,
        mask_h: usize,
        origin_x: i32,
        origin_y: i32,
        argb: u32,
    ) {
        let base_a = (argb >> 24) & 0xFF;
        if base_a == 0 || mask_w == 0 || mask_h == 0 {
            return;
        }
        let r = (argb >> 16) & 0xFF;
        let g = (argb >> 8) & 0xFF;
        let b = argb & 0xFF;

        let bx0 = origin_x.max(self.clip.x0);
        let by0 = origin_y.max(self.clip.y0);
        let bx1 = (origin_x + mask_w as i32).min(self.clip.x1);
        let by1 = (origin_y + mask_h as i32).min(self.clip.y1);
        if bx0 >= bx1 || by0 >= by1 {
            return;
        }

        let src_x0 = (bx0 - origin_x) as usize;
        let span = (bx1 - bx0) as usize;
        if base_a == 255 {
            let opaque_px = argb;
            for y in by0..by1 {
                let my = (y - origin_y) as usize;
                let mrow = &mask[my * mask_w + src_x0..my * mask_w + src_x0 + span];
                let dstart = (y as usize) * self.width + bx0 as usize;
                let drow = &mut self.pixels[dstart..dstart + span];
                for (dst, &cov_u8) in drow.iter_mut().zip(mrow) {
                    if cov_u8 == 0 {
                        continue;
                    }
                    if cov_u8 == 255 {
                        *dst = opaque_px;
                        continue;
                    }
                    let cov = cov_u8 as u32;
                    let pr = div255_round(r * cov);
                    let pg = div255_round(g * cov);
                    let pb = div255_round(b * cov);
                    let src = (cov << 24) | (pr << 16) | (pg << 8) | pb;
                    *dst = blend_premul_over(*dst, src);
                }
            }
        } else {
            for y in by0..by1 {
                let my = (y - origin_y) as usize;
                let mrow = &mask[my * mask_w + src_x0..my * mask_w + src_x0 + span];
                let dstart = (y as usize) * self.width + bx0 as usize;
                let drow = &mut self.pixels[dstart..dstart + span];
                for (dst, &cov_u8) in drow.iter_mut().zip(mrow) {
                    if cov_u8 == 0 {
                        continue;
                    }
                    let eff_a = div255_round(cov_u8 as u32 * base_a);
                    if eff_a == 0 {
                        continue;
                    }
                    let pr = div255_round(r * eff_a);
                    let pg = div255_round(g * eff_a);
                    let pb = div255_round(b * eff_a);
                    let src = (eff_a << 24) | (pr << 16) | (pg << 8) | pb;
                    *dst = blend_premul_over(*dst, src);
                }
            }
        }
    }

    /// Blits a square alpha mask centered on `(cx, cy)`.
    pub fn blit_centered_mask(&mut self, mask: &[u8], cx: f32, cy: f32, argb: u32) {
        let side = mask.len().isqrt();
        if side == 0 {
            return;
        }
        let x = (cx - side as f32 * 0.5).round() as i32;
        let y = (cy - side as f32 * 0.5).round() as i32;
        self.blit_alpha_mask(mask, side, side, x, y, argb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slide_moves_what_its_area_shows_and_nothing_else() {
        let (w, h) = (9, 8);
        let area = ClipRect { x0: 2, y0: 1, x1: 8, y1: 7 };
        let is_in = |x: i32, y: i32| x >= area.x0 && x < area.x1 && y >= area.y0 && y < area.y1;
        let before: Vec<u32> = (0..w * h).map(|i| i as u32).collect();
        for (dx, dy) in [(0, 2), (0, -2), (3, 0), (-3, 0), (1, -1), (-2, 3), (0, 6), (-40, 0), (0, 0)] {
            let mut pixels = before.clone();
            Canvas::new(&mut pixels, w as usize, h as usize).slide(area, dx, dy);
            for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
                let came = is_in(x, y) && is_in(x - dx, y - dy);
                let (from_x, from_y) = if came { (x - dx, y - dy) } else { (x, y) };
                let is = pixels[(y * w + x) as usize];
                assert_eq!(is, before[(from_y * w + from_x) as usize], "{x}, {y} after {dx}, {dy}");
            }
        }
    }

    #[test]
    fn canvas_draws_rounded_rect_and_focus_ring_inside_clip() {
        let mut pixels = vec![0xFF_1C1C1E; 64 * 64];
        let mut canvas = Canvas::new(&mut pixels, 64, 64);
        let r = RectF::new(16.0, 16.0, 32.0, 20.0);
        canvas.fill_rounded_rect(r, 10.0, 0xFF_0A84FF);
        canvas.focus_ring(r, 10.0, 0xCC_0A84FF, 1.0);
        // Center pixel should be accent blue.
        assert_eq!(pixels[26 * 64 + 32], 0xFF_0A84FF);
        // Corner far away remains background.
        assert_eq!(pixels[0], 0xFF_1C1C1E);
    }

    #[test]
    fn fill_rounded_rect_matches_continuous_squircle_geometry_and_preserves_capsules() {
        let mut pixels = vec![0xFF_000000; 128 * 128];
        let mut canvas = Canvas::new(&mut pixels, 128, 128);
        let card = RectF::new(14.0, 14.0, 100.0, 100.0);
        let r = 20.0;
        canvas.fill_rounded_rect(card, r, 0xFF_FFFFFF);

        // Point just outside a circular r=20 corner on the 45° diagonal is inside the continuous
        // squircle (fuller corner transition), so it must be painted.
        let circ_inset = r * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        let x = (card.x + circ_inset - 0.5).floor() as usize;
        let y = (card.y + circ_inset - 0.5).floor() as usize;
        assert_ne!(pixels[y * 128 + x], 0xFF_000000);
    }

    #[test]
    fn the_quick_division_by_255_rounds_as_the_plain_one() {
        assert!((0..=255 * 255).all(|x| div255_round(x) == (x + 127) / 255));
    }

    #[test]
    fn one_colour_over_a_line_is_the_same_as_over_each_pixel() {
        let line: Vec<u32> = (0..64u32).map(|i| 0xFF00_0000 | ((i / 5) * 0x0011_0713)).collect();
        for src in [0x0000_0000, 0x4020_1008, 0xFF12_3456] {
            let mut at_once = line.clone();
            blend_slice_constant(&mut at_once, src);
            let each: Vec<u32> = line.iter().map(|&dst| blend_premul_over(dst, src)).collect();
            assert_eq!(at_once, each);
        }
    }

    #[test]
    fn a_ready_made_icon_looks_as_the_one_scaled_on_the_way() {
        let side = 32u32;
        let pixels = (0..side * side)
            .map(|i| straight_to_premul(((i * 7 % 256) << 24) | ((i * 9_973) & 0x00FF_FFFF)))
            .collect();
        let icon = IconBitmap::new(side, side, pixels);
        for to in [9u32, 16, 27, 40, 64] {
            let rect = RectF::new(3.0, 2.0, to as f32, to as f32);
            let draw = |bitmap: &IconBitmap| {
                let mut pixels = vec![0xFFF0_F0F0u32; 72 * 72];
                Canvas::new(&mut pixels, 72, 72).blit_bitmap(bitmap, rect, 1.0);
                pixels
            };
            let (now, ready) = (draw(&icon), draw(&downscale_bitmap_exact(&icon, to, to)));
            let apart = now.iter().zip(&ready).flat_map(|(a, b)| {
                [0, 8, 16, 24].map(|at| ((a >> at) & 0xFF).abs_diff((b >> at) & 0xFF))
            });
            assert!(apart.max().unwrap_or(0) <= 1, "to {to}");
        }
    }
}

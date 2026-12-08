//! Canonical signed-distance primitives and bounded glyph mask cache.

use std::collections::HashMap;
use std::hash::Hash;

use crate::geom::RectF;

/// Signed distance from `(px, py)` to a rounded rectangle (negative inside) with the outward
/// unit normal of the nearest edge.
#[inline]
pub fn rounded_rect_sdf(px: f32, py: f32, rect: RectF, radius: f32) -> (f32, f32, f32) {
    let (dx, dy) = (px - rect.center_x(), py - rect.center_y());
    let qx = dx.abs() - (rect.width * 0.5 - radius);
    let qy = dy.abs() - (rect.height * 0.5 - radius);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    let outside = (ox * ox + oy * oy).sqrt();
    let distance = outside + qx.max(qy).min(0.0) - radius;
    let (nx, ny) = if outside > 1e-4 {
        (ox / outside, oy / outside)
    } else if qx > qy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    (distance, nx.copysign(dx), ny.copysign(dy))
}

/// Rasterizes a white alpha mask, `size` pixels a side (`8..=64`), from `distance(x, y, stroke)`:
/// the signed distance to the glyph at a point of the square `-1..=1`, with stroke half-width in
/// the same units.
pub fn glyph_mask(size: u32, distance: impl Fn(f32, f32, f32) -> f32) -> Vec<u8> {
    let side = size.clamp(8, 64) as f32;
    let mut mask = vec![0u8; side as usize * side as usize];
    let stroke = (side * 0.085).clamp(1.0, 2.1) / (side * 0.5);

    for y in 0..side as usize {
        let ny = ((y as f32 + 0.5) / side) * 2.0 - 1.0;
        for x in 0..side as usize {
            let nx = ((x as f32 + 0.5) / side) * 2.0 - 1.0;
            let distance = distance(nx, ny, stroke);
            let coverage = (0.5 - distance * (side * 0.5)).clamp(0.0, 1.0);
            mask[y * side as usize + x] = (coverage * 255.0 + 0.5) as u8;
        }
    }
    mask
}

/// Signed distance to a line segment `[(ax, ay), (bx, by)]`.
#[inline]
pub fn segment(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = x - ax;
    let pay = y - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let len = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / len).clamp(0.0, 1.0);
    ((pax - bax * h).powi(2) + (pay - bay * h).powi(2)).sqrt()
}

/// Signed distance to a circle centered at the origin.
#[inline]
pub fn circle(x: f32, y: f32, radius: f32) -> f32 {
    (x * x + y * y).sqrt() - radius
}

/// Signed distance to an outline ring centered at the origin.
#[inline]
pub fn ring(x: f32, y: f32, radius: f32, stroke: f32) -> f32 {
    ((x * x + y * y).sqrt() - radius).abs() - stroke
}

/// Signed distance to a centered rounded box.
#[inline]
pub fn rounded_box(x: f32, y: f32, half_x: f32, half_y: f32, radius: f32) -> f32 {
    let qx = x.abs() - half_x + radius;
    let qy = y.abs() - half_y + radius;
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius
}

/// Signed distance to a centered rounded box outline.
#[inline]
pub fn rounded_box_outline(
    x: f32,
    y: f32,
    half_x: f32,
    half_y: f32,
    radius: f32,
    stroke: f32,
) -> f32 {
    rounded_box(x, y, half_x, half_y, radius).abs() - stroke
}

/// Signed distance to a simple closed polygon (negative inside, positive outside).
pub fn polygon(x: f32, y: f32, vertices: &[(f32, f32)]) -> f32 {
    if vertices.len() < 3 {
        return 1.0;
    }
    let mut dist = f32::MAX;
    let mut inside = false;
    let mut prev = *vertices.last().unwrap();
    for &curr in vertices {
        dist = dist.min(segment(x, y, prev.0, prev.1, curr.0, curr.1));
        if (curr.1 > y) != (prev.1 > y) {
            let hit_x = prev.0 + (y - prev.1) * (curr.0 - prev.0) / (curr.1 - prev.1);
            if x < hit_x {
                inside = !inside;
            }
        }
        prev = curr;
    }
    if inside { -dist } else { dist }
}

/// Bounded cache of procedural alpha masks keyed by `(K, size_px)`.
pub struct GlyphCache<K> {
    entries: HashMap<(K, u32), Vec<u8>>,
    max_entries: usize,
}

impl<K> Default for GlyphCache<K> {
    fn default() -> Self {
        Self::new(256)
    }
}

impl<K> GlyphCache<K> {
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(16),
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl<K: Eq + Hash + Copy> GlyphCache<K> {
    pub fn get_or_insert_with(
        &mut self,
        key: K,
        size: u32,
        rasterize: impl FnOnce(K, u32) -> Vec<u8>,
    ) -> &[u8] {
        let clamped = size.clamp(6, 128);
        let cache_key = (key, clamped);
        if !self.entries.contains_key(&cache_key) {
            if self.entries.len() >= self.max_entries {
                self.entries.clear();
            }
            let mask = rasterize(key, clamped);
            self.entries.insert(cache_key, mask);
        }
        &self.entries[&cache_key]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyph_cache_reuses_and_bounds_entries() {
        let mut cache = GlyphCache::new(16);
        let mut calls = 0u32;
        let m1 = cache
            .get_or_insert_with(1u8, 16, |_, sz| {
                calls += 1;
                glyph_mask(sz, |x, y, _| circle(x, y, 0.5))
            })
            .to_vec();
        let m2 = cache
            .get_or_insert_with(1u8, 16, |_, sz| {
                calls += 1;
                glyph_mask(sz, |x, y, _| circle(x, y, 0.5))
            })
            .to_vec();
        assert_eq!(calls, 1);
        assert_eq!(m1, m2);
        assert!(m1.iter().any(|&a| a > 200));
    }

    #[test]
    fn polygon_sign_is_negative_inside_triangle() {
        let tri = [(0.0, -0.5), (0.5, 0.5), (-0.5, 0.5)];
        assert!(polygon(0.0, 0.1, &tri) < 0.0);
        assert!(polygon(0.9, 0.9, &tri) > 0.0);
    }
}

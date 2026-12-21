//! 100% native Rust interactive Web Mercator slippy map engine for Mako Space.
//!
//! Supports smooth drag-to-pan, multi-level zoom (`z = 2..=17`) with instant parent-tile
//! pyramid fallback, Map (CartoDB Dark Matter / Voyager), Satellite (Esri World Imagery),
//! and Hybrid (Satellite + CartoDB Labels) layers, with zero WebView2 or C++ dependencies.

use std::collections::HashMap;
use std::f64::consts::PI;

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::sdf::rounded_rect_sdf;
use shell_core::IconBitmap;

pub(super) const MIN_ZOOM: f32 = 2.0;
pub(super) const MAX_ZOOM: f32 = 17.0;
pub(super) const DEFAULT_ZOOM: f32 = 12.0;
pub(super) const TILE_DISPLAY_DIP: f32 = 256.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(super) enum MapStyle {
    Standard,
    Satellite,
    #[default]
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
// Every layer is one of Esri's: the name says whose tiles they are.
#[allow(clippy::enum_variant_names)]
pub(super) enum TileLayer {
    EsriDarkBase,
    EsriDarkLabels,
    EsriStreet,
    EsriSatellite,
    EsriHybridLabels,
}

impl TileLayer {
    pub(super) const fn cache_tag(self) -> &'static str {
        match self {
            Self::EsriDarkBase => "edark",
            Self::EsriDarkLabels => "edarklbl",
            Self::EsriStreet => "estreet",
            Self::EsriSatellite => "esrisat",
            Self::EsriHybridLabels => "ehyb",
        }
    }

    pub(super) fn tile_url(self, z: u32, x: i32, y: i32) -> String {
        // Esri ArcGIS REST tile endpoints all use `{z}/{y}/{x}` order and require no API key.
        let service = match self {
            Self::EsriDarkBase => "Canvas/World_Dark_Gray_Base",
            Self::EsriDarkLabels => "Canvas/World_Dark_Gray_Reference",
            Self::EsriStreet => "World_Street_Map",
            Self::EsriSatellite => "World_Imagery",
            Self::EsriHybridLabels => "Reference/World_Boundaries_and_Places",
        };
        format!(
            "https://server.arcgisonline.com/ArcGIS/rest/services/{service}/MapServer/tile/{z}/{y}/{x}"
        )
    }

    pub(super) const fn decode_px(self) -> u32 {
        256
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct TileKey {
    pub layer: TileLayer,
    pub z: u32,
    pub x: i32,
    pub y: i32,
}

/// Live interactive camera state for the detail page's launchpad map.
#[derive(Debug, Clone)]
pub(super) struct MapViewport {
    pub launch_id: String,
    pub pad_lat: f64,
    pub pad_lon: f64,
    /// Normalized Web Mercator camera center (`0.0..=1.0`).
    pub center_x: f64,
    pub center_y: f64,
    pub zoom: f32,
    pub style: MapStyle,
    pub expanded: bool,
}

impl Default for MapViewport {
    fn default() -> Self {
        Self {
            launch_id: String::new(),
            pad_lat: 0.0,
            pad_lon: 0.0,
            center_x: 0.5,
            center_y: 0.5,
            zoom: DEFAULT_ZOOM,
            style: MapStyle::Standard,
            expanded: false,
        }
    }
}

impl MapViewport {
    /// Centers the map on a newly opened launch (preserving user's preferred style).
    pub(super) fn focus_launch(&mut self, launch_id: &str, lat: f64, lon: f64) {
        if self.launch_id == launch_id {
            return;
        }
        self.launch_id = launch_id.to_string();
        self.pad_lat = lat;
        self.pad_lon = lon;
        let (wx, wy) = lat_lon_to_world(lat, lon);
        self.center_x = wx;
        self.center_y = wy;
        self.zoom = DEFAULT_ZOOM;
    }

    pub(super) fn recenter(&mut self) {
        let (wx, wy) = lat_lon_to_world(self.pad_lat, self.pad_lon);
        self.center_x = wx;
        self.center_y = wy;
        self.zoom = DEFAULT_ZOOM;
    }

    /// Pans the map by `(dx_px, dy_px)` screen pixels (dragging right moves center left).
    pub(super) fn pan_by_pixels(&mut self, dx_px: f32, dy_px: f32, scale: f32) {
        let world_px = world_pixel_size(self.zoom, scale);
        self.center_x = (self.center_x - f64::from(dx_px) / world_px).rem_euclid(1.0);
        self.center_y = (self.center_y - f64::from(dy_px) / world_px).clamp(0.02, 0.98);
    }

    /// Zooms by `delta` levels around the anchor point `(anchor_x, anchor_y)` inside `rect`.
    pub(super) fn zoom_at(
        &mut self,
        delta: f32,
        anchor_x: f32,
        anchor_y: f32,
        rect: RectF,
        scale: f32,
    ) {
        let old_zoom = self.zoom;
        let new_zoom = (old_zoom + delta).clamp(MIN_ZOOM, MAX_ZOOM);
        if (new_zoom - old_zoom).abs() < 0.001 {
            return;
        }
        let off_x = f64::from(anchor_x - rect.center_x());
        let off_y = f64::from(anchor_y - rect.center_y());
        let old_world = world_pixel_size(old_zoom, scale);
        let new_world = world_pixel_size(new_zoom, scale);
        let anchor_wx = self.center_x + off_x / old_world;
        let anchor_wy = self.center_y + off_y / old_world;
        self.zoom = new_zoom;
        self.center_x = (anchor_wx - off_x / new_world).rem_euclid(1.0);
        self.center_y = (anchor_wy - off_y / new_world).clamp(0.02, 0.98);
    }

    /// Projects `(lat, lon)` into screen coordinates inside `rect`.
    pub(super) fn project(&self, lat: f64, lon: f64, rect: RectF, scale: f32) -> (f32, f32) {
        let (wx, wy) = lat_lon_to_world(lat, lon);
        let world_px = world_pixel_size(self.zoom, scale);
        let mut dx = wx - self.center_x;
        if dx > 0.5 {
            dx -= 1.0;
        } else if dx < -0.5 {
            dx += 1.0;
        }
        let dy = wy - self.center_y;
        (
            rect.center_x() + (dx * world_px) as f32,
            rect.center_y() + (dy * world_px) as f32,
        )
    }

    /// Computes all tile keys needed to cover `rect` at the current zoom + active style.
    pub(super) fn visible_tiles(&self, rect: RectF, scale: f32, dark: bool) -> Vec<TileKey> {
        let z = (self.zoom.round() as u32).clamp(MIN_ZOOM as u32, MAX_ZOOM as u32);
        let n = 1i32 << z;
        let tile_px = tile_screen_size(self.zoom, z, scale);
        if tile_px <= 1.0 || rect.width <= 0.0 || rect.height <= 0.0 {
            return Vec::new();
        }
        let world_px = f64::from(n) * f64::from(tile_px);
        let center_px_x = self.center_x * world_px;
        let center_px_y = self.center_y * world_px;
        let left = center_px_x - f64::from(rect.width) * 0.5;
        let right = center_px_x + f64::from(rect.width) * 0.5;
        let top = center_px_y - f64::from(rect.height) * 0.5;
        let bottom = center_px_y + f64::from(rect.height) * 0.5;

        let tx0 = (left / f64::from(tile_px)).floor() as i32;
        let tx1 = (right / f64::from(tile_px)).floor() as i32;
        let ty0 = ((top / f64::from(tile_px)).floor() as i32).clamp(0, n - 1);
        let ty1 = ((bottom / f64::from(tile_px)).floor() as i32).clamp(0, n - 1);

        let (base, overlay) = self.layers(dark);
        let mut out = Vec::new();
        // Put base layer tiles first (and center tiles first) so the map image appears immediately.
        let cx_tile = (tx0 + tx1) / 2;
        let cy_tile = (ty0 + ty1) / 2;
        let mut coords = Vec::new();
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                coords.push((tx, ty));
            }
        }
        coords.sort_by_key(|&(tx, ty)| (tx - cx_tile).abs() + (ty - cy_tile).abs());
        for &(tx, ty) in &coords {
            let wx = tx.rem_euclid(n);
            out.push(TileKey {
                layer: base,
                z,
                x: wx,
                y: ty,
            });
        }
        if let Some(ov) = overlay {
            for &(tx, ty) in &coords {
                let wx = tx.rem_euclid(n);
                out.push(TileKey {
                    layer: ov,
                    z,
                    x: wx,
                    y: ty,
                });
            }
        }
        out
    }

    pub(super) fn layers(&self, dark: bool) -> (TileLayer, Option<TileLayer>) {
        match self.style {
            MapStyle::Standard => {
                if dark {
                    (TileLayer::EsriDarkBase, Some(TileLayer::EsriDarkLabels))
                } else {
                    (TileLayer::EsriStreet, None)
                }
            }
            MapStyle::Satellite => (TileLayer::EsriSatellite, None),
            MapStyle::Hybrid => (TileLayer::EsriSatellite, Some(TileLayer::EsriHybridLabels)),
        }
    }
}

pub(super) fn lat_lon_to_world(lat: f64, lon: f64) -> (f64, f64) {
    let clamped = lat.clamp(-85.0511, 85.0511);
    let rad = clamped.to_radians();
    let x = ((lon + 180.0) / 360.0).rem_euclid(1.0);
    let y = (1.0 - (rad.tan() + 1.0 / rad.cos()).ln() / PI) * 0.5;
    (x, y.clamp(0.0, 1.0))
}

fn world_pixel_size(zoom: f32, scale: f32) -> f64 {
    f64::from(TILE_DISPLAY_DIP * scale) * 2.0f64.powf(f64::from(zoom))
}

fn tile_screen_size(zoom: f32, z: u32, scale: f32) -> f32 {
    TILE_DISPLAY_DIP * scale * 2.0f32.powf(zoom - z as f32)
}

/// Renders the live interactive tile pyramid clipped cleanly to a rounded `rect`.
/// Returns `true` if at least one base tile (or parent fallback tile) was drawn.
pub(super) fn draw_slippy_map(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    vp: &MapViewport,
    dark: bool,
    scale: f32,
    tiles: &HashMap<TileKey, IconBitmap>,
) -> bool {
    let z = (vp.zoom.round() as u32).clamp(MIN_ZOOM as u32, MAX_ZOOM as u32);
    let n = 1i32 << z;
    let tile_px = tile_screen_size(vp.zoom, z, scale);
    if tile_px <= 1.0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return false;
    }

    let world_px = f64::from(n) * f64::from(tile_px);
    let center_px_x = vp.center_x * world_px;
    let center_px_y = vp.center_y * world_px;
    let left = center_px_x - f64::from(rect.width) * 0.5;
    let top = center_px_y - f64::from(rect.height) * 0.5;
    let right = center_px_x + f64::from(rect.width) * 0.5;
    let bottom = center_px_y + f64::from(rect.height) * 0.5;

    let tx0 = (left / f64::from(tile_px)).floor() as i32;
    let tx1 = (right / f64::from(tile_px)).floor() as i32;
    let ty0 = ((top / f64::from(tile_px)).floor() as i32).clamp(0, n - 1);
    let ty1 = ((bottom / f64::from(tile_px)).floor() as i32).clamp(0, n - 1);

    let (base_layer, overlay_layer) = vp.layers(dark);
    let mut drew_any = false;

    // 1. Base layer (with instant parent-tile pyramid fallback so zooming never flashes blank!)
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            let wx = tx.rem_euclid(n);
            let dst = RectF::new(
                rect.x + (f64::from(tx) * f64::from(tile_px) - left) as f32,
                rect.y + (f64::from(ty) * f64::from(tile_px) - top) as f32,
                tile_px,
                tile_px,
            );
            if let Some((bmp, u0, v0, u1, v1)) = find_tile_or_parent(tiles, base_layer, z, wx, ty) {
                blit_tile_clipped_rounded(canvas, bmp, u0, v0, u1, v1, dst, rect, radius, false);
                drew_any = true;
            }
        }
    }

    // 2. Optional Hybrid labels overlay
    if let Some(ov_layer) = overlay_layer {
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let wx = tx.rem_euclid(n);
                let dst = RectF::new(
                    rect.x + (f64::from(tx) * f64::from(tile_px) - left) as f32,
                    rect.y + (f64::from(ty) * f64::from(tile_px) - top) as f32,
                    tile_px,
                    tile_px,
                );
                if let Some((bmp, u0, v0, u1, v1)) =
                    find_tile_or_parent(tiles, ov_layer, z, wx, ty)
                {
                    blit_tile_clipped_rounded(canvas, bmp, u0, v0, u1, v1, dst, rect, radius, true);
                }
            }
        }
    }

    drew_any
}

fn find_tile_or_parent(
    tiles: &HashMap<TileKey, IconBitmap>,
    layer: TileLayer,
    z: u32,
    x: i32,
    y: i32,
) -> Option<(&IconBitmap, f32, f32, f32, f32)> {
    if let Some(bmp) = tiles.get(&TileKey { layer, z, x, y }) {
        return Some((bmp, 0.0, 0.0, 1.0, 1.0));
    }
    // Walk up up to 4 parent zoom levels for instant zoomed fallback while crisp tiles stream in.
    for delta in 1..=4u32 {
        if z < delta {
            break;
        }
        let pz = z - delta;
        let px = x >> delta;
        let py = y >> delta;
        if let Some(bmp) = tiles.get(&TileKey {
            layer,
            z: pz,
            x: px,
            y: py,
        }) {
            let scale = 1.0 / (1u32 << delta) as f32;
            let mask = (1i32 << delta) - 1;
            let u0 = (x & mask) as f32 * scale;
            let v0 = (y & mask) as f32 * scale;
            return Some((bmp, u0, v0, u0 + scale, v0 + scale));
        }
    }
    None
}

/// Blits a tile sub-UV `(u0..u1, v0..v1)` into `dst`, clipped cleanly to rounded `clip_card`.
#[allow(clippy::too_many_arguments)]
fn blit_tile_clipped_rounded(
    canvas: &mut Canvas<'_>,
    bmp: &IconBitmap,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    dst: RectF,
    clip_card: RectF,
    radius: f32,
    alpha_blend: bool,
) {
    if bmp.width == 0 || bmp.height == 0 || dst.width <= 0.0 || dst.height <= 0.0 {
        return;
    }
    let x0 = (dst.x.floor() as i32)
        .max(clip_card.x.floor() as i32)
        .max(canvas.clip.x0);
    let y0 = (dst.y.floor() as i32)
        .max(clip_card.y.floor() as i32)
        .max(canvas.clip.y0);
    let x1 = (dst.right().ceil() as i32)
        .min(clip_card.right().ceil() as i32)
        .min(canvas.clip.x1);
    let y1 = (dst.bottom().ceil() as i32)
        .min(clip_card.bottom().ceil() as i32)
        .min(canvas.clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let r = radius
        .min(clip_card.width * 0.5)
        .min(clip_card.height * 0.5)
        .max(0.0);
    let inner_x0 = clip_card.x + r;
    let inner_x1 = clip_card.right() - r;
    let inner_y0 = clip_card.y + r;
    let inner_y1 = clip_card.bottom() - r;

    let bw = bmp.width as usize;
    let bh = bmp.height as usize;
    let bw_f = bw as f32;
    let bh_f = bh as f32;
    let du = (u1 - u0) / dst.width;
    let dv = (v1 - v0) / dst.height;

    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        let v = (v0 + (fy - dst.y) * dv).clamp(0.0, 0.9999);
        let sy = ((v * bh_f) as usize).min(bh - 1);
        let src_row = sy * bw;
        let dst_row = (py as usize) * canvas.width;
        let in_y_corner = fy < inner_y0 || fy > inner_y1;

        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let u = (u0 + (fx - dst.x) * du).clamp(0.0, 0.9999);
            let sx = ((u * bw_f) as usize).min(bw - 1);
            let src_px = bmp.bgra_premul[src_row + sx];

            if alpha_blend && (src_px >> 24) == 0 {
                continue;
            }

            if !in_y_corner || (fx >= inner_x0 && fx <= inner_x1) {
                if !alpha_blend && (src_px >> 24) == 255 {
                    canvas.pixels[dst_row + px as usize] = src_px;
                } else {
                    canvas.blend_pixel(px, py, src_px);
                }
                continue;
            }

            let (d, _, _) = rounded_rect_sdf(fx, fy, clip_card, r);
            if d >= 0.5 {
                continue;
            }
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if !alpha_blend && cov >= 0.999 && (src_px >> 24) == 255 {
                canvas.pixels[dst_row + px as usize] = src_px;
                continue;
            }
            let a = (src_px >> 24) & 0xFF;
            let r_ch = (src_px >> 16) & 0xFF;
            let g = (src_px >> 8) & 0xFF;
            let b = src_px & 0xFF;
            let alpha = ((a as f32 * cov).round() as u32).min(255);
            if alpha == 0 {
                continue;
            }
            let pr = ((r_ch as f32 * cov).round() as u32).min(255);
            let pg = ((g as f32 * cov).round() as u32).min(255);
            let pb = ((b as f32 * cov).round() as u32).min(255);
            canvas.blend_pixel(px, py, (alpha << 24) | (pr << 16) | (pg << 8) | pb);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_and_zoom_keep_launchpad_projection_consistent() {
        let mut vp = MapViewport::default();
        vp.focus_launch("l1", 28.5619, -80.5772);
        let rect = RectF::new(0.0, 0.0, 780.0, 260.0);
        let (px, py) = vp.project(28.5619, -80.5772, rect, 1.0);
        assert!((px - 390.0).abs() < 0.5);
        assert!((py - 130.0).abs() < 0.5);

        // Drag map 60px right -> launchpad pin moves 60px right too.
        vp.pan_by_pixels(60.0, -30.0, 1.0);
        let (px2, py2) = vp.project(28.5619, -80.5772, rect, 1.0);
        assert!((px2 - 450.0).abs() < 1.0);
        assert!((py2 - 100.0).abs() < 1.0);

        // Zoom anchored on the pin keeps the pin at the exact same screen pixel!
        vp.zoom_at(2.0, px2, py2, rect, 1.0);
        let (px3, py3) = vp.project(28.5619, -80.5772, rect, 1.0);
        assert!((px3 - px2).abs() < 1.0);
        assert!((py3 - py2).abs() < 1.0);

        vp.recenter();
        let (px4, py4) = vp.project(28.5619, -80.5772, rect, 1.0);
        assert!((px4 - 390.0).abs() < 0.5);
        assert!((py4 - 130.0).abs() < 0.5);
    }
}

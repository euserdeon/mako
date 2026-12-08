//! Shared monochrome SDF toolbar & chrome icon masks cached by `(ToolbarIconKind, size)`.

use crate::canvas::Canvas;
use crate::sdf::{GlyphCache, rounded_box, segment};

/// Monochrome toolbar & chrome icon kinds shared across Mako apps.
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

/// Cached rasterizer for `ToolbarIconKind` monochrome alpha masks.
pub struct ToolbarIconAtlas {
    cache: GlyphCache<ToolbarIconKind>,
}

impl Default for ToolbarIconAtlas {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolbarIconAtlas {
    pub fn new() -> Self {
        Self {
            cache: GlyphCache::new(256),
        }
    }

    pub fn mask(&mut self, kind: ToolbarIconKind, size: u32) -> &[u8] {
        let size = size.clamp(10, 48);
        self.cache.get_or_insert_with(kind, size, render_toolbar_glyph)
    }

    pub fn clear(&mut self) {
        self.cache.clear();
    }
}

/// Blits a cached `ToolbarIconKind` centered on `(cx, cy)`.
pub fn blit_toolbar_icon(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    icon: ToolbarIconKind,
    size: u32,
    cx: f32,
    cy: f32,
    color: u32,
) {
    let mask = icons.mask(icon, size);
    canvas.blit_centered_mask(mask, cx, cy, color);
}

/// Rasterizes a crisp SF-style monochrome alpha mask for toolbar & chrome controls.
pub fn render_toolbar_glyph(kind: ToolbarIconKind, size: u32) -> Vec<u8> {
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
                    segment(nx, ny, 0.24, -0.52, -0.28, 0.0)
                        .min(segment(nx, ny, -0.28, 0.0, 0.24, 0.52))
                        - stroke
                }
                ToolbarIconKind::Forward | ToolbarIconKind::ChevronRight => {
                    segment(nx, ny, -0.24, -0.52, 0.28, 0.0)
                        .min(segment(nx, ny, 0.28, 0.0, -0.24, 0.52))
                        - stroke
                }
                ToolbarIconKind::ChevronUp => {
                    segment(nx, ny, -0.48, 0.22, 0.0, -0.26)
                        .min(segment(nx, ny, 0.0, -0.26, 0.48, 0.22))
                        - stroke
                }
                ToolbarIconKind::ChevronDown => {
                    segment(nx, ny, -0.48, -0.22, 0.0, 0.26)
                        .min(segment(nx, ny, 0.0, 0.26, 0.48, -0.22))
                        - stroke
                }
                ToolbarIconKind::ViewIcons => {
                    let g = 0.38;
                    let r = 0.24;
                    let a = rounded_box(nx + g, ny + g, r, r, 0.08).abs() - stroke * 0.85;
                    let b = rounded_box(nx - g, ny + g, r, r, 0.08).abs() - stroke * 0.85;
                    let c = rounded_box(nx + g, ny - g, r, r, 0.08).abs() - stroke * 0.85;
                    let d = rounded_box(nx - g, ny - g, r, r, 0.08).abs() - stroke * 0.85;
                    a.min(b).min(c).min(d)
                }
                ToolbarIconKind::ViewList => {
                    let l1 = segment(nx, ny, -0.24, -0.46, 0.66, -0.46) - stroke;
                    let l2 = segment(nx, ny, -0.24, 0.0, 0.66, 0.0) - stroke;
                    let l3 = segment(nx, ny, -0.24, 0.46, 0.66, 0.46) - stroke;
                    let d1 = ((nx + 0.56).powi(2) + (ny + 0.46).powi(2)).sqrt() - 0.13;
                    let d2 = ((nx + 0.56).powi(2) + ny.powi(2)).sqrt() - 0.13;
                    let d3 = ((nx + 0.56).powi(2) + (ny - 0.46).powi(2)).sqrt() - 0.13;
                    l1.min(l2).min(l3).min(d1).min(d2).min(d3)
                }
                ToolbarIconKind::ViewColumns => {
                    let outer = rounded_box(nx, ny, 0.72, 0.58, 0.14).abs() - stroke;
                    let v1 = segment(nx, ny, -0.24, -0.56, -0.24, 0.56) - stroke * 0.85;
                    let v2 = segment(nx, ny, 0.24, -0.56, 0.24, 0.56) - stroke * 0.85;
                    outer.min(v1).min(v2)
                }
                ToolbarIconKind::Share => {
                    let box_l = segment(nx, ny, -0.54, -0.04, -0.54, 0.66) - stroke;
                    let box_r = segment(nx, ny, 0.54, -0.04, 0.54, 0.66) - stroke;
                    let box_b = segment(nx, ny, -0.54, 0.66, 0.54, 0.66) - stroke;
                    let stem = segment(nx, ny, 0.0, 0.24, 0.0, -0.66) - stroke;
                    let a1 = segment(nx, ny, -0.30, -0.36, 0.0, -0.68) - stroke;
                    let a2 = segment(nx, ny, 0.30, -0.36, 0.0, -0.68) - stroke;
                    box_l.min(box_r).min(box_b).min(stem).min(a1).min(a2)
                }
                ToolbarIconKind::Tag => {
                    let body = rounded_box(nx, ny, 0.62, 0.44, 0.18).abs() - stroke;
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
                    let lens = (((nx + 0.14).powi(2) + (ny + 0.14).powi(2)).sqrt() - 0.48).abs()
                        - stroke;
                    let handle = segment(nx, ny, 0.22, 0.22, 0.68, 0.68) - stroke * 1.1;
                    lens.min(handle)
                }
                ToolbarIconKind::Appearance => {
                    let circle = (nx * nx + ny * ny).sqrt() - 0.66;
                    (circle.abs() - stroke * 0.8).min(circle.max(nx))
                }
                ToolbarIconKind::CloseSmall => {
                    segment(nx, ny, -0.44, -0.44, 0.44, 0.44)
                        .min(segment(nx, ny, 0.44, -0.44, -0.44, 0.44))
                        - stroke * 1.1
                }
                ToolbarIconKind::PlusSmall => {
                    segment(nx, ny, -0.46, 0.0, 0.46, 0.0)
                        .min(segment(nx, ny, 0.0, -0.46, 0.0, 0.46))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_toolbar_icon_rasterizes_non_empty_mask() {
        let mut atlas = ToolbarIconAtlas::new();
        for kind in [
            ToolbarIconKind::Back,
            ToolbarIconKind::Forward,
            ToolbarIconKind::ViewIcons,
            ToolbarIconKind::ViewList,
            ToolbarIconKind::ViewColumns,
            ToolbarIconKind::Share,
            ToolbarIconKind::Tag,
            ToolbarIconKind::More,
            ToolbarIconKind::Search,
            ToolbarIconKind::CloseSmall,
            ToolbarIconKind::PlusSmall,
            ToolbarIconKind::ChevronUp,
            ToolbarIconKind::ChevronDown,
            ToolbarIconKind::ChevronRight,
            ToolbarIconKind::Appearance,
        ] {
            let m = atlas.mask(kind, 16);
            assert_eq!(m.len(), 16 * 16);
            assert!(m.iter().any(|&v| v > 180), "{kind:?} produced empty mask");
        }
    }
}

//! Shared monochrome toolbar & chrome icon masks cached by `(ToolbarIconKind, size)`.

use crate::canvas::Canvas;
use crate::sdf::GlyphCache;

/// Monochrome toolbar & chrome icon kinds shared across Mako apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolbarIconKind {
    Back,
    Forward,
    ViewIcons,
    ViewList,
    ViewColumns,
    ViewGallery,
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
    /// Masks whose ink, not their square, has the size asked for (toolbar items).
    fitted: GlyphCache<ToolbarIconKind>,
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
            fitted: GlyphCache::new(64),
        }
    }

    pub fn mask(&mut self, kind: ToolbarIconKind, size: u32) -> &[u8] {
        let size = size.clamp(10, 48);
        self.cache.get_or_insert_with(kind, size, render_toolbar_glyph)
    }

    /// A square mask whose ink is `ink` pixels across its longer side.
    pub fn fitted_mask(&mut self, kind: ToolbarIconKind, ink: u32) -> &[u8] {
        let side = ink.clamp(6, 96) + 1;
        self.fitted.get_or_insert_with(kind, side, render_fitted_glyph)
    }

    pub fn clear(&mut self) {
        self.cache.clear();
        self.fitted.clear();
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

/// Bounded cache of rasterized Cupertino symbol alpha masks keyed by `(char, size)`.
/// Replaces ad-hoc per-app unbounded `HashMap<(char, u32), Vec<u8>>` caches.
pub struct SymbolAtlas {
    cache: GlyphCache<char>,
}

impl Default for SymbolAtlas {
    fn default() -> Self {
        Self::new()
    }
}

impl SymbolAtlas {
    pub fn new() -> Self {
        Self {
            cache: GlyphCache::new(256),
        }
    }

    /// Returns a cached square alpha mask of Cupertino `symbol` at `size` pixels (standard `EM` ratio).
    pub fn mask(&mut self, symbol: char, size: u32) -> &[u8] {
        let size = size.clamp(8, 128);
        self.cache.get_or_insert_with(symbol, size, crate::cupertino::mask)
    }

    pub fn clear(&mut self) {
        self.cache.clear();
    }
}

/// The alpha mask of a toolbar or chrome icon, `size` pixels square.
pub fn render_toolbar_glyph(kind: ToolbarIconKind, size: u32) -> Vec<u8> {
    if kind == ToolbarIconKind::ViewGallery {
        return gallery_mask(size, size as f32 * 0.88);
    }
    crate::cupertino::mask_at(toolbar_symbol(kind), size, size as f32)
}

/// The alpha mask of a toolbar icon, `side` pixels square, whose ink spans `side - 1` pixels
/// along its longer side. More is the plain ellipsis macOS toolbars show: three dots.
pub fn render_fitted_glyph(kind: ToolbarIconKind, side: u32) -> Vec<u8> {
    if kind == ToolbarIconKind::More {
        return ellipsis_mask(side);
    }
    if kind == ToolbarIconKind::ViewGallery {
        return gallery_mask(side, side as f32 - 1.0);
    }
    // An em well past the square: `mask_at` shrinks it until the ink fills the room.
    crate::cupertino::mask_at(toolbar_symbol(kind), side, side as f32 * 4.0)
}

/// Three dots in a row across `side - 1` pixels, each about a quarter of that wide (macOS 27's
/// toolbar "…": 14.8 pt across, dots 3.5 pt).
fn ellipsis_mask(side: u32) -> Vec<u8> {
    let n = side as usize;
    let span = side as f32 - 1.0;
    let radius = span * 0.118;
    let y = side as f32 * 0.5;
    let left = 0.5 + radius;
    let centers = [left, left + (span - radius * 2.0) * 0.5, side as f32 - 0.5 - radius];
    let mut mask = vec![0u8; n * n];
    for (row, line) in mask.chunks_exact_mut(n).enumerate() {
        let py = row as f32 + 0.5;
        for (col, px) in line.iter_mut().enumerate() {
            let x = col as f32 + 0.5;
            let d = centers
                .iter()
                .map(|&cx| crate::sdf::circle(x - cx, py - y, radius))
                .fold(f32::MAX, f32::min);
            *px = ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    mask
}

/// A picture with a row of small ones under it, `ink` pixels across in the middle of a square of
/// `side`: the set has none.
pub fn gallery_mask(side: u32, ink: f32) -> Vec<u8> {
    use crate::sdf::{rounded_box, rounded_box_outline};
    let n = side as usize;
    let ink = ink.round();
    let stroke = (ink * 0.078).max(1.1);
    let (width, picture, small) = (ink * 0.5, (ink * 0.6).round() * 0.5, ink * 0.115);
    let left = ((side as f32 - ink) * 0.5).floor();
    let top = ((side as f32 - ink * 0.9) * 0.5).floor();
    let (middle, step) = (left + width, ink * 0.5 - small);
    let below = top + picture * 2.0 + (ink * 0.1).round() + small;
    let mut mask = vec![0u8; n * n];
    for (row, line) in mask.chunks_exact_mut(n).enumerate() {
        let y = row as f32 + 0.5;
        for (col, px) in line.iter_mut().enumerate() {
            let x = col as f32 + 0.5 - middle;
            let half = stroke * 0.5;
            let frame =
                rounded_box_outline(x, y - top - picture, width - half, picture - half, ink * 0.1, half);
            let d = [-step, 0.0, step]
                .iter()
                .map(|at| rounded_box(x - at, y - below, small, small, small * 0.45))
                .fold(frame, f32::min);
            *px = ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    mask
}

fn toolbar_symbol(kind: ToolbarIconKind) -> char {
    use crate::cupertino as icon;
    match kind {
        ToolbarIconKind::Back => icon::CHEVRON_LEFT,
        ToolbarIconKind::Forward | ToolbarIconKind::ChevronRight => icon::CHEVRON_RIGHT,
        ToolbarIconKind::ChevronUp => icon::CHEVRON_UP,
        ToolbarIconKind::ChevronDown => icon::CHEVRON_DOWN,
        ToolbarIconKind::ViewIcons => icon::SQUARE_GRID_2X2,
        ToolbarIconKind::ViewList => icon::LIST_BULLET,
        ToolbarIconKind::ViewColumns | ToolbarIconKind::ViewGallery => icon::RECTANGLE_SPLIT_3X1,
        ToolbarIconKind::Share => icon::SHARE,
        ToolbarIconKind::Tag => icon::TAG,
        ToolbarIconKind::More => icon::ELLIPSIS_CIRCLE,
        ToolbarIconKind::Search => icon::SEARCH,
        ToolbarIconKind::CloseSmall => icon::XMARK,
        ToolbarIconKind::PlusSmall => icon::PLUS,
        ToolbarIconKind::Appearance => icon::CIRCLE_LEFTHALF_FILL,
    }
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
            ToolbarIconKind::ViewGallery,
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

    #[test]
    fn symbol_atlas_caches_cupertino_masks() {
        let mut atlas = SymbolAtlas::new();
        let a = atlas.mask(crate::cupertino::SEARCH, 16).to_vec();
        let b = atlas.mask(crate::cupertino::SEARCH, 16).to_vec();
        assert_eq!(a.len(), 16 * 16);
        assert_eq!(a, b);
        assert!(a.iter().any(|&v| v > 180));
    }
}

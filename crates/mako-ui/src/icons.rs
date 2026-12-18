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

/// Blits a cached Cupertino `symbol` centered on `(cx, cy)`.
pub fn blit_symbol(
    canvas: &mut Canvas<'_>,
    symbols: &mut SymbolAtlas,
    symbol: char,
    size: u32,
    cx: f32,
    cy: f32,
    color: u32,
) {
    let mask = symbols.mask(symbol, size);
    canvas.blit_centered_mask(mask, cx, cy, color);
}

/// The alpha mask of a toolbar or chrome icon, `size` pixels square.
pub fn render_toolbar_glyph(kind: ToolbarIconKind, size: u32) -> Vec<u8> {
    use crate::cupertino as icon;
    let symbol = match kind {
        ToolbarIconKind::Back => icon::CHEVRON_LEFT,
        ToolbarIconKind::Forward | ToolbarIconKind::ChevronRight => icon::CHEVRON_RIGHT,
        ToolbarIconKind::ChevronUp => icon::CHEVRON_UP,
        ToolbarIconKind::ChevronDown => icon::CHEVRON_DOWN,
        ToolbarIconKind::ViewIcons => icon::SQUARE_GRID_2X2,
        ToolbarIconKind::ViewList => icon::LIST_BULLET,
        ToolbarIconKind::ViewColumns => icon::RECTANGLE_SPLIT_3X1,
        ToolbarIconKind::Share => icon::SHARE,
        ToolbarIconKind::Tag => icon::TAG,
        ToolbarIconKind::More => icon::ELLIPSIS_CIRCLE,
        ToolbarIconKind::Search => icon::SEARCH,
        ToolbarIconKind::CloseSmall => icon::XMARK,
        ToolbarIconKind::PlusSmall => icon::PLUS,
        ToolbarIconKind::Appearance => icon::CIRCLE_LEFTHALF_FILL,
    };
    icon::mask_at(symbol, size, size as f32)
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

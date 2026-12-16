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
}

//! Shared Quick Look layout, geometry, and preview painting helpers used by both
//! Finder's in-window Quick Look sheet and the Desktop's standalone Quick Look window.

use mako_ui::geom::RectF;
use shell_core::IconBitmap;

/// Maximum file size eligible for plain-text / source preview.
pub const MAX_PREVIEW_TEXT_BYTES: u64 = 2 * 1024 * 1024;
/// Maximum number of bytes loaded into memory for a text preview.
pub const PREVIEW_READ_LIMIT: usize = 256 * 1024;
/// Maximum number of lines kept for a text preview.
pub const PREVIEW_MAX_LINES: usize = 4_000;

/// Fits a bitmap inside `room` preserving aspect ratio, centered, and never upscaling past 1:1.
pub fn fit_bitmap_in_rect(picture: &IconBitmap, room: RectF) -> RectF {
    let (w, h) = (picture.width.max(1) as f32, picture.height.max(1) as f32);
    let share = (room.width / w).min(room.height / h).min(1.0);
    let (w, h) = ((w * share).round(), (h * share).round());
    RectF::new(
        (room.center_x() - w * 0.5).round(),
        (room.center_y() - h * 0.5).round(),
        w,
        h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fits_without_upscaling_and_preserves_aspect_ratio() {
        let room = RectF::new(0.0, 0.0, 400.0, 300.0);
        let small = fit_bitmap_in_rect(&IconBitmap::new(40, 20, vec![0; 800]), room);
        assert_eq!((small.width, small.height), (40.0, 20.0));
        assert_eq!((small.center_x(), small.center_y()), (200.0, 150.0));

        let wide = fit_bitmap_in_rect(&IconBitmap::new(800, 400, vec![0; 800 * 400]), room);
        assert_eq!((wide.width, wide.height), (400.0, 200.0));
    }
}

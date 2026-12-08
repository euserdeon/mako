//! Shared UI geometry, pixel snapping, and overlap helpers.

pub use shell_ui::RectF;

/// Grows `rect` outward by `by` on every side.
#[inline]
pub fn inflate(rect: RectF, by: f32) -> RectF {
    RectF::new(
        rect.x - by,
        rect.y - by,
        rect.width + by * 2.0,
        rect.height + by * 2.0,
    )
}

/// Shrinks `rect` inward by `amount` on every side, clamping width and height to at least `1.0`.
#[inline]
pub fn inset_rect(rect: RectF, amount: f32) -> RectF {
    RectF::new(
        rect.x + amount,
        rect.y + amount,
        (rect.width - amount * 2.0).max(1.0),
        (rect.height - amount * 2.0).max(1.0),
    )
}

/// Snaps a rectangle's edges to integer physical pixels, keeping at least 1×1 px size.
#[inline]
pub fn snap_rect(rect: RectF) -> RectF {
    let x0 = rect.x.round();
    let y0 = rect.y.round();
    let x1 = rect.right().round();
    let y1 = rect.bottom().round();
    RectF::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
}

/// Converts a DIP rectangle into pixel-snapped physical coordinates at `scale`.
#[inline]
pub fn dip_to_pixels(rect: RectF, scale: f32) -> RectF {
    snap_rect(RectF::new(
        rect.x * scale,
        rect.y * scale,
        rect.width * scale,
        rect.height * scale,
    ))
}

/// How much of a row (`0..=1`, smoothstep-eased) a pill centred on `pill_y` covers.
#[inline]
pub fn pill_overlap(row_top: f32, row_height: f32, pill_y: f32, pill_half_h: f32) -> f32 {
    if row_height <= 0.0 {
        return 0.0;
    }
    let overlap = ((row_top + row_height).min(pill_y + pill_half_h)
        - row_top.max(pill_y - pill_half_h))
    .max(0.0)
        / row_height;
    let t = ((overlap - 0.12) / 0.76).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snap_and_inflate_preserve_invariants() {
        let r = RectF::new(10.4, 20.6, 50.2, 30.1);
        let snapped = snap_rect(r);
        assert_eq!(snapped, RectF::new(10.0, 21.0, 51.0, 30.0));
        assert_eq!(inflate(snapped, 2.0), RectF::new(8.0, 19.0, 55.0, 34.0));
        assert_eq!(inset_rect(snapped, 2.0), RectF::new(12.0, 23.0, 47.0, 26.0));
    }

    #[test]
    fn pill_overlap_is_bounded_and_monotonic() {
        assert_eq!(pill_overlap(100.0, 28.0, 20.0, 14.0), 0.0);
        assert_eq!(pill_overlap(100.0, 28.0, 114.0, 14.0), 1.0);
        let mid = pill_overlap(100.0, 28.0, 100.0, 14.0);
        assert!(mid > 0.0 && mid < 1.0);
    }
}

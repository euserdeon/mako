//! What scrolls fades out at the top and at the foot of where it is seen, instead of being cut there.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::geom::RectF;

/// How tall the fade is, in DIPs, once there is that much to scroll to.
const TALL: f32 = 22.0;

/// What was under the two edges of `view` before anything was drawn there.
pub(super) struct SoftEdges {
    /// Each with its first row, how many there are, and whether it is the one at the top.
    edges: [(i32, i32, bool); 2],
    across: (i32, i32),
    under: Vec<u32>,
}

impl SoftEdges {
    /// `before` is how much there is to scroll to above what is seen, and `after` below it, in
    /// pixels: the fade is as tall as that at most, so it comes with the first turn of the wheel.
    pub(super) fn keep(canvas: &Canvas<'_>, view: RectF, (before, after): (f32, f32), s: f32) -> Self {
        let area = ClipRect::from_rect_f(view).intersect(canvas.clip);
        let tall = |there: f32| there.min(TALL * s).min(view.height * 0.5).max(0.0).round() as i32;
        let (top, foot) = if area.is_empty() { (0, 0) } else { (tall(before), tall(after)) };
        let edges = [(area.y0, top, true), (area.y1 - foot, foot, false)];
        let row = |y: i32| y as usize * canvas.width;
        let rows = edges.iter().flat_map(|&(from, count, _)| from..from + count);
        let under = rows.flat_map(|y| canvas.pixels[row(y) + area.x0 as usize..row(y) + area.x1 as usize].iter().copied()).collect();
        Self { edges, across: (area.x0, area.x1), under }
    }

    /// Lets through again what was there, more and more towards each edge.
    pub(super) fn soften(&self, canvas: &mut Canvas<'_>) {
        let (from, to) = self.across;
        let mut under = self.under.iter();
        for &(first, count, top) in &self.edges {
            for n in 0..count {
                let inward = if top { n } else { count - 1 - n };
                let t = (inward as f32 + 0.5) / count as f32;
                let kept = ((t * t * (3.0 - 2.0 * t)) * 256.0).round() as u32;
                let row = (first + n) as usize * canvas.width;
                for px in &mut canvas.pixels[row + from as usize..row + to as usize] {
                    let was = under.next().copied().unwrap_or_default();
                    // Both halves of a pixel at once: its red and blue, then its alpha and green.
                    let mix = |now: u32, was: u32| (((now & 0x00FF_00FF) * kept + (was & 0x00FF_00FF) * (256 - kept)) >> 8) & 0x00FF_00FF;
                    *px = mix(*px, was) | (mix(*px >> 8, was >> 8) << 8);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(before: f32, after: f32) -> Vec<u32> {
        let (w, h) = (4usize, 100usize);
        let mut px = vec![0xFF10_2030u32; w * h];
        let mut canvas = Canvas::new(&mut px, w, h);
        let view = RectF::new(0.0, 10.0, 4.0, 80.0);
        let edges = SoftEdges::keep(&canvas, view, (before, after), 1.0);
        canvas.fill_rect(view, 0xFFFF_FFFF);
        edges.soften(&mut canvas);
        px.chunks(w).map(|row| row[1]).collect()
    }

    #[test]
    fn what_scrolls_comes_little_by_little_at_both_edges() {
        let rows = drawn(400.0, 400.0);
        assert_eq!((rows[9], rows[90], rows[50]), (0xFF10_2030, 0xFF10_2030, 0xFFFF_FFFF), "nothing out of the view changes");
        let red = |y: usize| rows[y] >> 16 & 0xFF;
        assert!((10..31).all(|y| red(y) <= red(y + 1)) && red(10) < 0x20 && red(31) > 0xF0, "{rows:x?}");
        assert!((10..32).all(|n| rows[n] == rows[99 - n]), "the foot mirrors the top");
        assert!(rows.iter().all(|px| px >> 24 >= 0xFE), "it stays as solid as it was");
    }

    #[test]
    fn an_edge_there_is_nothing_beyond_is_whole() {
        let rows = drawn(0.0, 6.0);
        assert_eq!((rows[10], rows[83]), (0xFFFF_FFFF, 0xFFFF_FFFF));
        assert!(rows[89] != 0xFFFF_FFFF && rows[84] != 0xFFFF_FFFF);
        assert!(drawn(0.0, 0.0)[10..90].iter().all(|&px| px == 0xFFFF_FFFF));
    }
}

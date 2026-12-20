//! Coalesced dirty-rectangle tracker shared by native Mako windows (`Settings`, `Activity`).

use mako_ui::geom::RectF;
use shell_core::ScreenRect;

/// What part of a window needs repainting & uploading on the next frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Damage {
    pub full: bool,
    pub parts: Vec<RectF>,
}

impl Damage {
    #[cfg(test)]
    pub const CLEAN: Self = Self {
        full: false,
        parts: Vec::new(),
    };
    pub const FULL: Self = Self {
        full: true,
        parts: Vec::new(),
    };

    #[inline]
    pub fn is_dirty(&self) -> bool {
        self.full || !self.parts.is_empty()
    }

    #[inline]
    pub fn mark_full(&mut self) {
        self.full = true;
        self.parts.clear();
    }

    pub fn mark(&mut self, part: RectF) {
        if !self.full && part.width > 0.0 && part.height > 0.0 && !self.parts.contains(&part) {
            self.parts.push(part);
        }
    }

    /// Converts accumulated damage into non-overlapping physical-pixel rectangles.
    /// `whole` lists glass regions that must be drawn completely if touched.
    pub fn rects(&self, size: (i32, i32), whole: &[RectF]) -> Vec<ScreenRect> {
        let (w, h) = size;
        if w <= 0 || h <= 0 {
            return Vec::new();
        }
        let window = ScreenRect::new(0, 0, w, h);
        if self.full {
            return vec![window];
        }
        let snap = |rect: &RectF| {
            let x = (rect.x.floor() as i32).max(0);
            let y = (rect.y.floor() as i32).max(0);
            let right = (rect.right().ceil() as i32).min(w);
            let bottom = (rect.bottom().ceil() as i32).min(h);
            Some(ScreenRect::new(x, y, right - x, bottom - y)).filter(|r| !r.is_empty())
        };
        let meet = |a: ScreenRect, b: ScreenRect| {
            a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
        };
        let join = |a: ScreenRect, b: ScreenRect| {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            let (right, bottom) = (a.right().max(b.right()), a.bottom().max(b.bottom()));
            ScreenRect::new(x, y, right - x, bottom - y)
        };
        let whole: Vec<ScreenRect> = whole.iter().filter_map(snap).collect();
        let mut rects: Vec<ScreenRect> = Vec::new();
        for mut rect in self.parts.iter().filter_map(snap) {
            // Taking in what it meets, it may come to meet more.
            loop {
                let before = rect;
                for &glass in whole.iter().filter(|&&glass| meet(glass, before)) {
                    rect = join(rect, glass);
                }
                rects.retain(|&other| {
                    let apart = !meet(other, rect);
                    if !apart {
                        rect = join(rect, other);
                    }
                    apart
                });
                if rect == before {
                    break;
                }
            }
            rects.push(rect);
        }
        rects
    }

    pub fn take_rects(&mut self, size: (i32, i32), whole: &[RectF]) -> Vec<ScreenRect> {
        let taken = std::mem::take(self);
        taken.rects(size, whole)
    }
}

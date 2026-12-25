//! What a frame draws again of the files. A scroll has the picture they already have go somewhere
//! else, and only what it leaves bare is drawn.

use shell_ui::RectF;

/// Files that only went somewhere else: what `area` shows goes `dx` and `dy` pixels further in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slide {
    pub area: RectF,
    pub dx: i32,
    pub dy: i32,
}

/// More parts than this are drawn as fewer, larger ones.
const MOST_PARTS: usize = 12;

/// The slides come first, and then the parts are drawn, where the files are by then.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FilesRepaint {
    is_all: bool,
    slides: Vec<Slide>,
    parts: Vec<RectF>,
}

impl FilesRepaint {
    /// All of the files.
    pub fn all() -> Self {
        Self {
            is_all: true,
            ..Self::default()
        }
    }

    pub fn is_all(&self) -> bool {
        self.is_all
    }

    pub fn slides(&self) -> &[Slide] {
        &self.slides
    }

    pub fn parts(&self) -> &[RectF] {
        &self.parts
    }

    /// Has `part` drawn again.
    pub(crate) fn mark(&mut self, part: RectF) {
        if self.is_all || part.width <= 0.0 || part.height <= 0.0 {
            return;
        }
        let mut part = part;
        // One that is in another, or goes on from it, is drawn with it.
        let goes_on =
            |other: &RectF, part| area(union(*other, part)) <= area(*other) + area(part) + 1.0;
        while let Some(at) = self.parts.iter().position(|other| goes_on(other, part)) {
            part = union(self.parts.swap_remove(at), part);
        }
        if self.parts.len() >= MOST_PARTS {
            let more = |other: &RectF| area(union(*other, part)) - area(*other);
            let nearest = (0..self.parts.len())
                .min_by(|&a, &b| more(&self.parts[a]).total_cmp(&more(&self.parts[b])));
            if let Some(at) = nearest {
                let other = self.parts.swap_remove(at);
                return self.mark(union(other, part));
            }
        }
        self.parts.push(part);
    }

    /// Has what `slide` leaves bare drawn, and all that was to be drawn before it where it is now.
    pub(crate) fn slide(&mut self, slide: Slide) {
        let Slide { dx, dy, .. } = slide;
        if self.is_all || (dx, dy) == (0, 0) {
            return;
        }
        // A pixel that the area has only a part of shows what is beside it too, and stays.
        let view = whole_pixels(slide.area);
        for part in std::mem::take(&mut self.parts) {
            let inside = overlap(part, view);
            if inside != Some(part) {
                self.mark(part);
            }
            if let Some(went) = inside.and_then(|inside| overlap(moved(inside, dx, dy), view)) {
                self.mark(went);
            }
        }
        let around = slide.area;
        let edges = (
            view.x - around.x,
            view.y - around.y,
            around.right() - view.right(),
            around.bottom() - view.bottom(),
        );
        self.mark(RectF::new(around.x, around.y, edges.0, around.height));
        self.mark(RectF::new(around.x, around.y, around.width, edges.1));
        self.mark(RectF::new(view.right(), around.y, edges.2, around.height));
        self.mark(RectF::new(around.x, view.bottom(), around.width, edges.3));
        let (mut across, mut down) = (dx, dy);
        let other = self
            .slides
            .iter()
            .position(|before| overlap(before.area, view).is_some());
        if let Some(at) = other {
            let before = self.slides.swap_remove(at);
            if before.area != view {
                // One goes over the other: what each did is not told apart.
                self.mark(before.area);
                self.mark(view);
                return;
            }
            across += before.dx;
            down += before.dy;
        }
        if across.unsigned_abs() as f32 >= view.width || down.unsigned_abs() as f32 >= view.height {
            self.mark(view);
            return;
        }
        if (across, down) != (0, 0) {
            self.slides.push(Slide {
                area: view,
                dx: across,
                dy: down,
            });
        }
        let (wide, high) = (dx.abs() as f32, dy.abs() as f32);
        let x = if dx > 0 { view.x } else { view.right() - wide };
        let y = if dy > 0 { view.y } else { view.bottom() - high };
        self.mark(RectF::new(x, view.y, wide, view.height));
        self.mark(RectF::new(view.x, y, view.width, high));
    }

    /// Where the slides so far took what was at `place`.
    pub(crate) fn place_now(&self, place: RectF) -> RectF {
        let slide = self
            .slides
            .iter()
            .find(|slide| overlap(place, slide.area).is_some());
        slide.map_or(place, |slide| moved(place, slide.dx, slide.dy))
    }
}

fn area(rect: RectF) -> f32 {
    rect.width * rect.height
}

fn moved(rect: RectF, dx: i32, dy: i32) -> RectF {
    RectF::new(
        rect.x + dx as f32,
        rect.y + dy as f32,
        rect.width,
        rect.height,
    )
}

fn union(a: RectF, b: RectF) -> RectF {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    RectF::new(
        x,
        y,
        a.right().max(b.right()) - x,
        a.bottom().max(b.bottom()) - y,
    )
}

/// What is in both, if anything is.
pub(crate) fn overlap(a: RectF, b: RectF) -> Option<RectF> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (width, height) = (a.right().min(b.right()) - x, a.bottom().min(b.bottom()) - y);
    (width > 0.0 && height > 0.0).then(|| RectF::new(x, y, width, height))
}

/// The pixels that are all of them in `rect`.
fn whole_pixels(rect: RectF) -> RectF {
    let (x, y) = (rect.x.ceil(), rect.y.ceil());
    RectF::new(
        x,
        y,
        (rect.right().floor() - x).max(0.0),
        (rect.bottom().floor() - y).max(0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: RectF = RectF::new(100.0, 50.0, 400.0, 300.0);

    fn down(dy: i32) -> Slide {
        Slide {
            area: VIEW,
            dx: 0,
            dy,
        }
    }

    /// Whether every pixel that the slides do not bring from the last frame is in a part.
    fn covers_what_is_bare(repaint: &FilesRepaint) -> bool {
        let is_drawn = |x: f32, y: f32| repaint.parts().iter().any(|part| part.contains(x, y));
        repaint.slides().iter().all(|slide| {
            let (left, right) = (slide.area.x as i32, slide.area.right() as i32);
            let (top, bottom) = (slide.area.y as i32, slide.area.bottom() as i32);
            (top..bottom).step_by(3).all(|y| {
                (left..right).step_by(7).all(|x| {
                    let came = (left..right).contains(&(x - slide.dx))
                        && (top..bottom).contains(&(y - slide.dy));
                    came || is_drawn(x as f32 + 0.5, y as f32 + 0.5)
                })
            })
        })
    }

    #[test]
    fn a_scroll_draws_only_what_it_leaves_bare() {
        for dy in [-26, 26, -1, 299] {
            let mut repaint = FilesRepaint::default();
            repaint.slide(down(dy));
            assert_eq!(repaint.slides(), [down(dy)]);
            assert!(covers_what_is_bare(&repaint));
            let drawn: f32 = repaint.parts().iter().copied().map(area).sum();
            assert_eq!(drawn, 400.0 * dy.unsigned_abs() as f32);
        }
        // Further than the view is high, nothing of the last frame is left.
        let mut far = FilesRepaint::default();
        far.slide(down(-300));
        assert_eq!((far.slides(), far.parts()), (&[][..], &[VIEW][..]));
    }

    #[test]
    fn scrolls_before_a_frame_add_up() {
        for steps in [&[-20, -31][..], &[30, -10], &[-10, 30, -45], &[12, -12]] {
            let mut repaint = FilesRepaint::default();
            for &dy in steps {
                repaint.slide(down(dy));
            }
            let sum: i32 = steps.iter().sum();
            let slides: Vec<Slide> = (sum != 0).then_some(down(sum)).into_iter().collect();
            assert_eq!(repaint.slides(), slides);
            assert!(covers_what_is_bare(&repaint), "{steps:?}");
        }
    }

    #[test]
    fn what_was_marked_before_a_scroll_is_drawn_where_it_went() {
        let row = RectF::new(110.0, 120.0, 380.0, 26.0);
        let mut repaint = FilesRepaint::default();
        repaint.mark(row);
        repaint.slide(down(-40));
        assert!(
            repaint
                .parts()
                .contains(&RectF::new(110.0, 80.0, 380.0, 26.0))
        );
        assert_eq!(repaint.place_now(row).y, 80.0);
        // Out of the view, nothing of it is left to draw.
        repaint.slide(down(-120));
        assert!(repaint.parts().iter().all(|part| part.y >= 150.0));
    }

    #[test]
    fn two_scrolls_over_each_other_draw_both_places() {
        let column = Slide {
            area: RectF::new(100.0, 50.0, 200.0, 300.0),
            dx: 0,
            dy: -9,
        };
        let mut repaint = FilesRepaint::default();
        repaint.slide(column);
        repaint.slide(Slide {
            area: VIEW,
            dx: -30,
            dy: 0,
        });
        assert!(repaint.slides().is_empty());
        assert_eq!(repaint.parts(), [VIEW]);
        // Two columns beside each other each go their own way.
        let mut repaint = FilesRepaint::default();
        repaint.slide(column);
        repaint.slide(Slide {
            area: RectF::new(300.0, 50.0, 200.0, 300.0),
            dx: 0,
            dy: 5,
        });
        assert_eq!(repaint.slides().len(), 2);
        assert!(covers_what_is_bare(&repaint));
    }

    #[test]
    fn many_parts_are_drawn_as_a_few() {
        let mut repaint = FilesRepaint::default();
        let cells: Vec<RectF> = (0..40)
            .map(|i| RectF::new((i % 8) as f32 * 50.0, (i / 8) as f32 * 90.0, 30.0, 60.0))
            .collect();
        for &cell in &cells {
            repaint.mark(cell);
        }
        assert!(repaint.parts().len() <= MOST_PARTS);
        for cell in cells {
            assert!(
                repaint
                    .parts()
                    .iter()
                    .any(|part| overlap(*part, cell) == Some(cell))
            );
        }
        let mut whole = FilesRepaint::all();
        whole.mark(VIEW);
        whole.slide(down(4));
        assert_eq!(whole, FilesRepaint::all());
    }
}

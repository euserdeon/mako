//! Where the picker goes: right under the pointer, its arrow on it.

use super::super::GlassArrow;
use shell_core::ScreenRect;

/// From the pointer to the card, in points: the arrow's height, and a hair.
const GAP: f32 = 12.0;
/// From the card to the display's edges.
const MARGIN: f32 = 13.0;
/// How near a corner of the card the arrow goes.
const CORNER: f32 = 36.0;
/// How far the arrow comes out of the card.
pub(super) const ARROW: f32 = 11.0;
/// The arrow is a corner of a square: half its side, how round it is, and where its middle is.
const HALF: f32 = 14.0;
const ROUND: f32 = 3.5;
const INSIDE: f32 = 7.35;
const BLEND: f32 = 2.5;

/// The side of the card the arrow comes out of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

/// The arrow, `at` pixels along its side of the card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Arrow {
    pub(super) side: Side,
    pub(super) at: f32,
}

impl Arrow {
    /// The point `out` pixels off the card, which is `w` by `h`, where the arrow is.
    fn point(self, (w, h): (f32, f32), out: f32) -> [f32; 2] {
        match self.side {
            Side::Top => [self.at, -out],
            Side::Bottom => [self.at, h + out],
            Side::Left => [-out, self.at],
            Side::Right => [w + out, self.at],
        }
    }

    pub(super) fn tip(self, card: (f32, f32), scale: f32) -> [f32; 2] {
        self.point(card, ARROW * scale)
    }

    pub(super) fn glass(self, card: (f32, f32), scale: f32) -> GlassArrow {
        GlassArrow {
            center: self.point(card, -INSIDE * scale),
            half: HALF * scale,
            radius: ROUND * scale,
            blend: BLEND * scale,
        }
    }
}

/// What the pointer covers when it points at `at`: about as much as an arrow of Windows' does.
pub(super) fn pointer_box((x, y): (i32, i32), scale: f32) -> ScreenRect {
    let px = |points: f32| (points * scale).round() as i32;
    ScreenRect::new(x, y, px(10.0), px(18.0))
}

/// Where a card `w` by `h` goes on `screen` for the pointer in `pointer`: under it, over it when
/// there is no room, beside it when there is none there either. The middle of the card is on the
/// pointer as far as the display's edges allow, and the arrow always is.
pub(super) fn place(
    pointer: ScreenRect,
    screen: ScreenRect,
    (w, h): (i32, i32),
    scale: f32,
) -> ((i32, i32), Arrow) {
    let px = |points: f32| (points * scale).round() as i32;
    let (gap, margin) = (px(GAP), px(MARGIN));
    let (left, top) = (screen.x + margin, screen.y + margin);
    let (right, bottom) = (
        screen.x + screen.width - margin,
        screen.y + screen.height - margin,
    );
    let (cx, cy) = (pointer.x + pointer.width / 2, pointer.y + pointer.height / 2);
    let along = |on: i32, from: i32, long: i32| {
        let corner = px(CORNER);
        (on - from).clamp(corner, (long - corner).max(corner)) as f32
    };
    let x = (cx - w / 2).min(right - w).max(left);
    let under = pointer.y + pointer.height + gap;
    if under + h <= bottom {
        return (
            (x, under),
            Arrow {
                side: Side::Top,
                at: along(cx, x, w),
            },
        );
    }
    let over = pointer.y - gap - h;
    if over >= top {
        return (
            (x, over),
            Arrow {
                side: Side::Bottom,
                at: along(cx, x, w),
            },
        );
    }
    let y = (cy - h / 2).min(bottom - h).max(top);
    let after = pointer.x + pointer.width + gap;
    let (x, side) = if after + w <= right {
        (after, Side::Left)
    } else {
        ((pointer.x - gap - w).max(left), Side::Right)
    };
    (
        (x, y),
        Arrow {
            side,
            at: along(cy, y, h),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: (i32, i32) = (320, 444);

    #[test]
    fn the_card_points_at_the_pointer_and_never_covers_it() {
        // The second display is often left of the first.
        for screen in [
            ScreenRect::new(0, 0, 1920, 1080),
            ScreenRect::new(-1366, 0, 1366, 768),
        ] {
            let (w, h) = CARD;
            for x in (screen.x..screen.x + screen.width).step_by(50) {
                for y in (screen.y..screen.y + screen.height - 20).step_by(30) {
                    let pointer = ScreenRect::new(x, y, 2, 20);
                    let ((cx, cy), arrow) = place(pointer, screen, CARD, 1.0);
                    let inside = cx >= screen.x
                        && cy >= screen.y
                        && cx + w <= screen.x + screen.width
                        && cy + h <= screen.y + screen.height;
                    assert!(inside, "{pointer:?} put it at {cx}, {cy}");
                    let on_it = x + 2 > cx && x < cx + w && y + 20 > cy && y < cy + h;
                    assert!(!on_it, "{pointer:?} is under the card at {cx}, {cy}");
                    // Its tip is a hair off it, but at the very edges of the display.
                    let [tx, ty] = arrow.tip((w as f32, h as f32), 1.0);
                    let (tx, ty) = (cx as f32 + tx, cy as f32 + ty);
                    let far = |at: f32, from: i32, to: i32| {
                        (from as f32 - at).max(at - to as f32).max(0.0)
                    };
                    let off = far(tx, x, x + 2).max(far(ty, y, y + 20));
                    let edge = (x - screen.x)
                        .min(screen.x + screen.width - x)
                        .min(y - screen.y)
                        .min(screen.y + screen.height - y - 20);
                    assert!(off <= 1.0 || edge < 50, "{pointer:?}: the arrow is {off} off");
                }
            }
        }
    }

    #[test]
    fn under_the_pointer_then_over_it_then_beside_it() {
        let screen = ScreenRect::new(0, 0, 1920, 1080);
        let at = |y: i32| place(ScreenRect::new(600, y, 2, 20), screen, CARD, 1.0);
        assert_eq!(
            at(300),
            (
                (441, 332),
                Arrow {
                    side: Side::Top,
                    at: 160.0
                }
            )
        );
        assert_eq!(
            at(900),
            (
                (441, 444),
                Arrow {
                    side: Side::Bottom,
                    at: 160.0
                }
            )
        );
        let low = ScreenRect::new(0, 0, 1366, 768);
        let (_, beside) = place(ScreenRect::new(600, 370, 2, 20), low, CARD, 1.0);
        assert_eq!(beside.side, Side::Left);
        let (_, beside) = place(ScreenRect::new(1300, 370, 2, 20), low, CARD, 1.0);
        assert_eq!(beside.side, Side::Right);
        // In a corner the card moves away from the edge, and its arrow stays.
        let ((x, _), arrow) = place(ScreenRect::new(100, 300, 2, 20), screen, CARD, 1.0);
        assert_eq!((x, arrow.at), (13, 88.0));
    }
}

//! The face of a private window's page, drawn here and not taken from a font or a picture: an icon
//! of one colour on a disc, a hat, round glasses and a crooked smile, its strokes even and their
//! ends round. It is painted once for each size; from there only its eyes and its hat move.
//!
//! Its own units: the disc is 100 in radius, its middle at 0, 0.

use std::cell::OnceCell;

use mako_ui::canvas::Canvas;
use mako_ui::color::straight_to_premul;
use mako_ui::geom::RectF;
use mako_ui::sdf::polygon;
use shell_core::IconBitmap;

use super::marks::segment_distance;

type Point = (f32, f32);
/// Where a line starts, and the cubic curves it goes on with.
type Line<const N: usize> = (Point, [[Point; 3]; N]);

/// The disc's radius, and all the face may cover: as far from the middle on each side.
pub(super) const DISC: f32 = 100.0;
pub(super) const BOX: f32 = 102.0;
/// The middle between the eyes, which it looks from.
pub(super) const EYES: Point = (0.0, 22.0);

/// How far each lens is from that, its radius, and the pupil's; how far that one goes.
const LENS: (f32, f32) = (27.5, 19.0);
const PUPIL: f32 = 6.0;
const TRAVEL: f32 = 7.0;
/// Half of what each stroke is wide.
const RIM: f32 = 3.7;
const BRIDGE: f32 = 3.4;
const SMILE: f32 = 3.7;
const LID: f32 = 3.0;
const BRIM: f32 = 5.4;
const RIBBON: f32 = 1.7;

const CROWN: Line<8> = ((-41.0, -33.0), [
    [(-40.0, -42.0), (-37.0, -55.0), (-33.0, -66.0)],
    [(-30.0, -75.0), (-22.0, -79.0), (-13.0, -76.0)],
    [(-5.0, -73.0), (4.0, -73.0), (12.0, -77.0)],
    [(22.0, -82.0), (31.0, -77.0), (34.0, -67.0)],
    [(38.0, -55.0), (40.0, -42.0), (41.0, -33.0)],
    [(41.6, -28.0), (39.0, -25.6), (34.0, -25.0)],
    [(12.0, -22.0), (-12.0, -22.0), (-34.0, -25.0)],
    [(-39.0, -25.6), (-41.6, -28.0), (-41.0, -33.0)],
]);
/// Cut out of the crown.
const RIBBON_LINE: Line<1> = ((-41.0, -41.0), [[(-14.0, -36.5), (14.0, -36.5), (41.0, -41.0)]]);
const BRIM_LINE: Line<1> = ((-70.0, -19.0), [[(-46.0, -7.0), (46.0, -7.0), (70.0, -19.0)]]);
const BRIDGE_LINE: Line<1> = ((-9.0, 17.0), [[(-5.0, 12.5), (5.0, 12.5), (9.0, 17.0)]]);
/// A closed eye, around the middle of its lens.
const LID_LINE: Line<1> = ((-10.0, -1.5), [[(-6.0, 6.5), (6.0, 6.5), (10.0, -1.5)]]);
/// Its right corner goes up.
const SMILE_LINE: Line<1> = ((-21.0, 60.0), [[(-6.0, 70.0), (17.0, 69.0), (29.0, 53.0)]]);

/// From the disc's top to its foot, the light along its upper edge, and the glyph's own.
const DISC_TONES: [u32; 2] = [0x7C_7C84, 0x48_484D];
const EDGE: u32 = 0x9E_9EA4;
const GLYPH_TONES: [u32; 2] = [0xFF_FFFF, 0xE4_E4EA];

fn mix([top, foot]: [u32; 2], t: f32) -> u32 {
    let part = |shift: u32| {
        let (a, b) = ((top >> shift & 0xFF) as f32, (foot >> shift & 0xFF) as f32);
        ((a + (b - a) * t.clamp(0.0, 1.0) + 0.5) as u32) << shift
    };
    part(16) | part(8) | part(0)
}

fn glyph(y: f32) -> u32 {
    mix(GLYPH_TONES, (y + 70.0) / 140.0)
}

fn points(from: Point, curves: &[[Point; 3]]) -> Vec<Point> {
    const STEPS: usize = 20;
    let mut out = vec![from];
    for [a, b, to] in curves {
        let from = out[out.len() - 1];
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let u = 1.0 - t;
            let along = |p: f32, a: f32, b: f32, to: f32| u * u * u * p + 3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t * to;
            out.push((along(from.0, a.0, b.0, to.0), along(from.1, a.1, b.1, to.1)));
        }
    }
    out
}

/// A line, and where the points it goes through are.
struct Drawn {
    points: Vec<Point>,
    from: Point,
    to: Point,
}

impl Drawn {
    fn new<const N: usize>(line: &Line<N>) -> Self {
        let points = points(line.0, &line.1);
        let far = |pick: fn(f32, f32) -> f32, of: fn(&Point) -> f32| points.iter().map(of).reduce(pick).unwrap_or(0.0);
        Self {
            from: (far(f32::min, |p| p.0), far(f32::min, |p| p.1)),
            to: (far(f32::max, |p| p.0), far(f32::max, |p| p.1)),
            points,
        }
    }

    /// How far `p` is from where the line is: 0 around it, and never more than from the line.
    fn off(&self, p: Point) -> f32 {
        let past = |v: f32, from: f32, to: f32| (from - v).max(v - to).max(0.0);
        past(p.0, self.from.0, self.to.0).hypot(past(p.1, self.from.1, self.to.1))
    }

    /// How far `p` is from the line; from far away, only that it is far.
    fn away(&self, p: Point) -> f32 {
        const FAR: f32 = 12.0;
        let off = self.off(p);
        if off > FAR {
            return off;
        }
        self.points.windows(2).map(|ends| segment_distance(p, ends[0], ends[1])).fold(f32::MAX, f32::min)
    }
}

/// What stays the same of it at one size, or its hat: a picture of its whole box.
fn painted(unit: f32, paint: impl Fn(Point) -> Vec<(f32, u32)>) -> IconBitmap {
    let side = side(unit);
    let mut px = vec![0u32; side * side];
    let mut canvas = Canvas::new(&mut px, side, side);
    for y in 0..side as i32 {
        for x in 0..side as i32 {
            for (cover, color) in paint(((x as f32 + 0.5) / unit - BOX, (y as f32 + 0.5) / unit - BOX)) {
                if cover > 0.0 {
                    canvas.blend_pixel(x, y, straight_to_premul(((cover * 255.0 + 0.5) as u32) << 24 | color));
                }
            }
        }
    }
    IconBitmap::new(side as u32, side as u32, px)
}

/// How many pixels its box is on each side.
pub(super) fn side(unit: f32) -> usize {
    (BOX * 2.0 * unit).ceil() as usize
}

/// How it stands: where it looks (1 is as far as its eyes go), how much lower its hat is than at
/// rest, and whether its eyes are closed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Pose {
    pub gaze: Point,
    pub hat: f32,
    pub asleep: bool,
}

/// The face, painted for one size.
pub(super) struct Face {
    pub unit: f32,
    /// The disc, the glasses and the smile; the hat.
    still: IconBitmap,
    hat: IconBitmap,
    /// The eyes when they are closed, painted once they are.
    lids: OnceCell<IconBitmap>,
}

impl Face {
    /// Painted with `unit` pixels to each of its units.
    pub(super) fn new(unit: f32) -> Self {
        // How much of a pixel is inside what is `d` units away.
        let cover = |d: f32| (0.5 - d * unit).clamp(0.0, 1.0);
        let [bridge, smile, brim, ribbon] = [&BRIDGE_LINE, &SMILE_LINE, &BRIM_LINE, &RIBBON_LINE].map(Drawn::new);
        let crown = Drawn::new(&CROWN);
        let still = painted(unit, |p| {
            let away = p.0.hypot(p.1);
            let disc = cover(away - DISC);
            if disc <= 0.0 {
                return Vec::new();
            }
            let edge = (1.0 - (away - DISC + 0.8).abs() / 1.1).max(0.0) * (-p.1 / DISC).max(0.0);
            let rims = [-LENS.0, LENS.0].map(|x| ((p.0 - x).hypot(p.1 - EYES.1) - LENS.1).abs() - RIM);
            let drawn = rims[0].min(rims[1]).min(bridge.away(p) - BRIDGE).min(smile.away(p) - SMILE);
            vec![
                (disc, mix(DISC_TONES, (p.1 + DISC) / (DISC * 2.0))),
                (disc * edge, EDGE),
                (cover(drawn), glyph(p.1)),
            ]
        });
        let hat = painted(unit, |p| {
            let top = match crown.off(p) {
                off if off > 2.0 => off,
                _ => polygon(p.0, p.1, &crown.points).max(RIBBON - ribbon.away(p)),
            };
            vec![(cover(top.min(brim.away(p) - BRIM)), glyph(p.1))]
        });
        Self { unit, still, hat, lids: OnceCell::new() }
    }

    fn lids(&self) -> &IconBitmap {
        self.lids.get_or_init(|| {
            let lid = Drawn::new(&LID_LINE);
            painted(self.unit, |p| {
                let away = lid.away((p.0.abs() - LENS.0, p.1 - EYES.1)) - LID;
                vec![((0.5 - away * self.unit).clamp(0.0, 1.0), glyph(p.1))]
            })
        })
    }

    /// Draws it with the corner of its box at `at`, a whole pixel.
    pub(super) fn draw(&self, canvas: &mut Canvas<'_>, at: Point, pose: &Pose) {
        let place = |dy: f32| RectF::new(at.0, at.1 + dy, self.still.width as f32, self.still.height as f32);
        canvas.blit_bitmap(&self.still, place(0.0), 1.0);
        if pose.asleep {
            canvas.blit_bitmap(self.lids(), place(0.0), 1.0);
        }
        for side in [-1.0, 1.0].into_iter().filter(|_| !pose.asleep) {
            let (x, y) = (EYES.0 + LENS.0 * side + pose.gaze.0 * TRAVEL, EYES.1 + pose.gaze.1 * TRAVEL);
            let middle = (at.0 + (x + BOX) * self.unit, at.1 + (y + BOX) * self.unit);
            canvas.fill_circle(middle.0, middle.1, PUPIL * self.unit, 0xFF00_0000 | glyph(y));
        }
        let lifted = pose.hat * self.unit;
        if lifted.abs() < 0.01 {
            canvas.blit_bitmap(&self.hat, place(0.0), 1.0);
        } else {
            canvas.blit_bitmap_between(&self.hat, place(lifted), 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BEHIND: u32 = 0xFF1C_1C1E;

    fn drawn(unit: f32, pose: &Pose) -> (Vec<u32>, usize) {
        let side = side(unit);
        let mut px = vec![BEHIND; side * side];
        Face::new(unit).draw(&mut Canvas::new(&mut px, side, side), (0.0, 0.0), pose);
        (px, side)
    }

    /// How light it is at `p`, of 255.
    fn light(px: &(Vec<u32>, usize), unit: f32, p: Point) -> u32 {
        let (x, y) = (((p.0 + BOX) * unit) as usize, ((p.1 + BOX) * unit) as usize);
        px.0[y * px.1 + x] >> 8 & 0xFF
    }

    #[test]
    fn its_glyph_stands_out_of_its_disc_at_every_size() {
        for unit in [0.5, 1.0, 1.5, 2.0] {
            let px = drawn(unit, &Pose::default());
            let at = |p| light(&px, unit, p);
            for (name, p) in [
                ("crown", (0.0, -55.0)),
                ("hat's foot", (0.0, -30.0)),
                ("brim", (0.0, -10.5)),
                ("left rim", (-LENS.0 - LENS.1, EYES.1)),
                ("right rim", (LENS.0 + LENS.1, EYES.1)),
                ("smile", (4.0, 66.6)),
            ] {
                assert!(at(p) > 200, "{name} at {unit}: {}", at(p));
            }
            for (name, p) in [("lens", (-LENS.0, EYES.1 + 11.0)), ("cheek", (-60.0, 50.0)), ("chin", (0.0, 88.0)), ("under the brim", (0.0, 3.0))] {
                assert!((0x40..0x90).contains(&at(p)), "{name} at {unit}: {}", at(p));
            }
            assert_eq!(at((-99.0, -99.0)), 0x1C, "nothing in the corner at {unit}");
        }
    }

    #[test]
    fn asleep_its_eyes_are_lines_and_look_at_nothing() {
        for unit in [0.5, 1.0, 2.0] {
            let px = drawn(unit, &Pose { asleep: true, ..Pose::default() });
            assert!(px == drawn(unit, &Pose { asleep: true, gaze: (-1.0, 0.0), hat: 0.0 }), "they do not follow");
            for side in [-LENS.0, LENS.0] {
                assert!(light(&px, unit, (side, EYES.1 + 4.5)) > 180, "the lid at {unit}");
                assert!(light(&px, unit, (side, EYES.1 - 6.0)) < 0x90, "nothing over it at {unit}");
            }
        }
    }

    #[test]
    fn its_smile_is_higher_on_one_side() {
        let smile = points(SMILE_LINE.0, &SMILE_LINE.1);
        assert!(smile[0].1 - smile[smile.len() - 1].1 >= 6.0);
    }

    #[test]
    fn its_eyes_go_where_it_looks_and_stay_behind_their_glasses() {
        let unit = 2.0;
        let still = drawn(unit, &Pose::default());
        for gaze in [(-1.0f32, 0.0f32), (1.0, 0.0), (0.0, 1.0), (0.0, -1.0), (0.7, 0.7)] {
            let px = drawn(unit, &Pose { gaze, ..Pose::default() });
            for x in [-LENS.0, LENS.0] {
                assert!(light(&px, unit, (x + gaze.0 * TRAVEL, EYES.1 + gaze.1 * TRAVEL)) > 200);
                assert!(light(&px, unit, (x - gaze.0 * TRAVEL, EYES.1 - gaze.1 * TRAVEL)) < 0x90);
            }
            for (n, _) in px.0.iter().zip(&still.0).enumerate().filter(|(_, (a, b))| a != b) {
                let p = ((n % px.1) as f32 / unit - BOX, (n / px.1) as f32 / unit - BOX);
                let from = (p.0.abs() - LENS.0).hypot(p.1 - EYES.1);
                assert!(from < LENS.1 - RIM, "{gaze:?} {p:?}");
            }
        }
    }

    #[test]
    fn its_lifted_hat_stays_on_its_disc() {
        let unit = 1.0;
        let up = drawn(unit, &Pose { hat: super::super::private_page::HAT_UP, ..Pose::default() });
        let down = drawn(unit, &Pose::default());
        assert_ne!(up.0, down.0);
        for (n, _) in up.0.iter().zip(&down.0).enumerate().filter(|(_, (a, b))| a != b) {
            let p = ((n % up.1) as f32 + 0.5 - BOX, (n / up.1) as f32 + 0.5 - BOX);
            assert!(p.0.hypot(p.1) < DISC - 2.0, "{p:?}");
        }
    }
}

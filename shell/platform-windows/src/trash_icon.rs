//! The Trash as the Dock and the launcher show it: a bin of frosted glass, drawn here from
//! distances, empty or with crumpled paper showing over its rim.

use shell_core::IconBitmap;

// The bin, in parts of the icon's side, from its top left corner. It is as tall as the tiles beside
// it in the Dock, and a hair lower.
/// The middle of the mouth.
const TOP: f32 = 0.139;
const FOOT: f32 = 0.957;
/// Half as wide as the bin is at its mouth, and at its foot.
const HALF_MOUTH: f32 = 0.401;
const HALF_FOOT: f32 = 0.309;
/// Half as tall as the mouth is, seen from a little above.
const MOUTH: f32 = 0.066;
/// The round of the foot's corners.
const CORNER: f32 = 0.085;
/// Half as thick as the rim is.
const RIM: f32 = 0.012;

/// A sheet of paper crumpled into a ball: where it is, how big, and what sets its dents apart.
struct Paper {
    x: f32,
    y: f32,
    radius: f32,
    dents: f32,
}

/// Back to front.
const PAPERS: [Paper; 3] = [
    Paper { x: 0.347, y: 0.140, radius: 0.115, dents: 3.0 },
    Paper { x: 0.653, y: 0.137, radius: 0.118, dents: 11.0 },
    Paper { x: 0.497, y: 0.128, radius: 0.115, dents: 23.0 },
];

/// The facets of a ball: the middle of each in parts of its radius, and how light it is.
const FACETS: [[f32; 3]; 8] = [
    [0.00, -0.10, 0.965],
    [0.55, -0.45, 0.925],
    [-0.50, -0.40, 1.000],
    [0.25, 0.40, 0.900],
    [-0.20, 0.55, 0.945],
    [0.75, 0.20, 0.880],
    [-0.80, 0.15, 0.950],
    [0.05, -0.80, 0.985],
];

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A soft line of light `width` wide around `x` = 0.
fn glow(x: f32, width: f32) -> f32 {
    (-(x / width).powi(2)).exp()
}

/// How far (`x`, `y`) is outside the mouth, a pill lying down.
fn mouth(x: f32, y: f32) -> f32 {
    let along = ((x - 0.5).abs() - HALF_MOUTH + MOUTH).max(0.0);
    along.hypot(y - TOP) - MOUTH
}

/// How far (`x`, `y`) is outside the bin's near wall, whose sides leave the ends of the mouth and
/// close in towards a foot with round corners.
fn wall(x: f32, y: f32) -> f32 {
    let lean = (HALF_MOUTH - HALF_FOOT) / (FOOT - TOP);
    let inset = CORNER * (1.0 + lean * lean).sqrt();
    // The straight-edged shape the round one grows from; it starts above the mouth, which cuts it.
    let (above, below) = (TOP - 0.10, FOOT - CORNER);
    let half_at = |y: f32| HALF_MOUTH - lean * (y - TOP) - inset;
    let (wide, narrow) = (half_at(above), half_at(below));
    let half_tall = (below - above) * 0.5;
    let (px, py) = ((x - 0.5).abs(), (above + below) * 0.5 - y);
    let end = [px - px.min(if py < 0.0 { narrow } else { wide }), py.abs() - half_tall];
    let side = [wide - narrow, 2.0 * half_tall];
    let along = (((wide - px) * side[0] + (half_tall - py) * side[1])
        / (side[0] * side[0] + side[1] * side[1]))
        .clamp(0.0, 1.0);
    let flank = [px - wide + side[0] * along, py - half_tall + side[1] * along];
    let away = end[0].hypot(end[1]).min(flank[0].hypot(flank[1]));
    let inside = flank[0] < 0.0 && end[1] < 0.0;
    (if inside { -away } else { away }) - CORNER
}

/// How far (`x`, `y`) is outside a ball of paper, and how light the ball is there. `None` well
/// away from it.
fn paper(ball: &Paper, x: f32, y: f32) -> Option<(f32, f32)> {
    let (dx, dy) = (x - ball.x, y - ball.y);
    if dx.hypot(dy) > ball.radius * 1.13 + 0.02 {
        return None;
    }
    let turn = dy.atan2(dx);
    let dents = 0.055 * (3.0 * turn + ball.dents).sin()
        + 0.045 * (5.0 * turn + 2.0 * ball.dents).sin()
        + 0.030 * (8.0 * turn + 0.7 * ball.dents).sin();
    let outside = dx.hypot(dy) - ball.radius * (1.0 + dents);
    // Each point is of the facet whose middle is nearest; a fold runs where two are as near.
    let (mut nearest, mut next, mut light) = (f32::MAX, f32::MAX, 1.0);
    for [fx, fy, tone] in FACETS {
        let far = (dx - fx * ball.radius).hypot(dy - fy * ball.radius);
        if far < nearest {
            (next, nearest, light) = (nearest, far, tone);
        } else {
            next = next.min(far);
        }
    }
    let light = light
        - 0.055 * glow(next - nearest, 0.005)
        - 0.12 * smooth(-0.3 * ball.radius, ball.radius, dy)
        - 0.10 * smooth(-0.022, 0.0, outside);
    Some((outside, light))
}

/// The colour (premultiplied) and cover of the bin at a point of it.
struct Point([f32; 4]);

impl Point {
    /// Lays a grey over what is there, as strong as `cover`: `cast` is its lean in each colour.
    fn lay(&mut self, light: f32, cover: f32, cast: [f32; 3]) {
        let cover = cover.clamp(0.0, 1.0);
        let light = light.clamp(0.0, 1.0);
        for (sum, cast) in self.0.iter_mut().zip(cast) {
            *sum = (light * cast).min(1.0) * cover + *sum * (1.0 - cover);
        }
        self.0[3] = cover + self.0[3] * (1.0 - cover);
    }

    /// As a premultiplied ARGB pixel.
    fn pixel(&self) -> u32 {
        let [r, g, b, a] = self.0.map(|part| (part.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
        a << 24 | r.min(a) << 16 | g.min(a) << 8 | b.min(a)
    }
}

/// Glass is a touch cooler than grey, paper a touch warmer.
const GLASS: [f32; 3] = [0.985, 1.0, 1.02];
const PAPER: [f32; 3] = [1.0, 0.995, 0.98];

/// The bin at (`x`, `y`), on pixels as big as `pixel`.
fn bin_at(x: f32, y: f32, pixel: f32, full: bool) -> u32 {
    let cover = |outside: f32| (0.5 - outside / pixel).clamp(0.0, 1.0);
    let mut point = Point([0.0; 4]);
    let mouth = mouth(x, y);
    let in_mouth = cover(mouth);

    // The far wall, seen through the mouth.
    let far = 0.40 + 0.16 * smooth(TOP - MOUTH, TOP + MOUTH, y);
    point.lay(far, in_mouth * 0.80, GLASS);
    let shows = if y < TOP { 1.0 } else { in_mouth };
    if full && shows > 0.0 {
        for (outside, light) in PAPERS.iter().filter_map(|ball| paper(ball, x, y)) {
            point.lay(light, cover(outside) * shows, PAPER);
        }
        // What is down in the bin is in its shade.
        point.lay(0.0, in_mouth * 0.22 * smooth(TOP - 0.01, TOP + MOUTH, y), GLASS);
    }

    // The near wall: frosted, clearer up where one looks into the bin, thick at its foot.
    let body = wall(x, y).max(TOP - y);
    let front = if y < TOP + MOUTH + 0.2 { body.max(-mouth) } else { body };
    let near = cover(front);
    if near > 0.0 {
        let down = ((y - TOP) / (FOOT - TOP)).clamp(0.0, 1.0);
        let half = HALF_MOUTH + (HALF_FOOT - HALF_MOUTH) * down;
        let across = (x - 0.5) / half;
        let side = (half - (x - 0.5).abs()).max(0.0);
        let edge = glow(side, 0.016);
        let mut light = 0.50 + 0.36 * smooth(0.10, 1.0, down).powf(1.25);
        if full {
            // The paper shows through as a paler patch.
            light += 0.20 * glow(down - 0.10, 0.30) * (1.0 - across.abs().min(1.0).powi(3));
        }
        light += 0.045 * glow(across + 0.42, 0.20) * (1.0 - down);
        light -= 0.055 * (-side / 0.030).exp() * (1.0 - smooth(0.0, 0.012, 0.012 - side));
        light += (0.30 - 0.16 * down) * edge;
        light += 0.10 * glow(FOOT - 0.018 - y, 0.016) - 0.05 * glow(down - 0.90, 0.035) * (1.0 - edge);
        // A thin darker line keeps the foot apart from a white window behind it.
        light -= 0.13 * glow(body.min(0.0), 0.0055) * smooth(0.35, 1.0, down);
        // The rim's shade on the wall below it.
        light -= 0.16 * (-mouth.max(0.0) / 0.030).exp();
        let solid = 0.74 + 0.18 * smooth(0.2, 1.0, down) + 0.12 * edge;
        point.lay(light, near * solid, GLASS);
    }

    // The rim, brightest on the near side; what is in the bin hides its far one.
    let near_side = smooth(TOP - 0.02, TOP + 0.02, y);
    let ends = smooth(0.75, 1.0, (x - 0.5).abs() / HALF_MOUTH);
    let solid = if full { 0.98 * near_side } else { 0.90 + 0.08 * near_side };
    let ring = cover((mouth + RIM).abs() - RIM);
    point.lay(0.80 + 0.13 * near_side + 0.07 * ends, ring * solid, GLASS);
    point.pixel()
}

/// The Trash, empty or `full`, `size` pixels a side (48 to 256).
pub(crate) fn generate_mako_trash_icon(size: u32, full: bool) -> IconBitmap {
    let size = size.clamp(48, 256);
    let pixel = 1.0 / size as f32;
    let at = |step: u32| (step as f32 + 0.5) * pixel;
    let pixels = (0..size)
        .flat_map(|y| (0..size).map(move |x| (x, y)))
        .map(|(x, y)| bin_at(at(x), at(y), pixel, full))
        .collect();
    IconBitmap::new(size, size, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 128;

    fn bin(full: bool) -> Vec<u32> {
        let icon = generate_mako_trash_icon(SIDE as u32, full);
        assert!(icon.is_valid());
        icon.bgra_premul.to_vec()
    }

    /// The first and last of `count` lines that `shows` picks.
    fn span(count: usize, shows: impl Fn(usize) -> bool) -> [usize; 2] {
        let mut lines = (0..count).filter(|&line| shows(line));
        let first = lines.next().expect("nothing drawn");
        [first, lines.last().unwrap_or(first)]
    }

    #[test]
    fn the_bin_is_as_big_beside_the_tiles_as_the_macs() {
        let bin = bin(false);
        let solid = |x: usize, y: usize| bin[y * SIDE + x] >> 24 > 128;
        let [left, right] = span(SIDE, |x| (0..SIDE).any(|y| solid(x, y)));
        let [top, foot] = span(SIDE, |y| (0..SIDE).any(|x| solid(x, y)));
        let part = |from: usize, to: usize| (to - from + 1) as f32 / SIDE as f32;
        // On the Mac it is 36 x 39.3 points beside tiles of 39, which are 0.88 of an icon here.
        assert!((part(left, right) - 0.88 * 36.0 / 39.0).abs() < 0.015, "{}", part(left, right));
        assert!((part(top, foot) - 0.88 * 39.3 / 39.0).abs() < 0.015, "{}", part(top, foot));
        assert_eq!(left, SIDE - 1 - right, "off the middle");
    }

    #[test]
    fn the_bin_is_glass_lit_from_its_foot() {
        for full in [false, true] {
            let bin = bin(full);
            let middle = |y: f32| bin[(y * SIDE as f32) as usize * SIDE + SIDE / 2];
            let [high, low] = [middle(0.32), middle(0.80)];
            for px in [high, low] {
                assert!((170..250).contains(&(px >> 24)), "{px:08x} is not glass");
            }
            let light = |px: u32| (px >> 8 & 255) as f32 / (px >> 24) as f32;
            assert!(light(low) > light(high) + 0.12, "{high:08x} {low:08x}");
            // Its near rim is brighter than the wall under it.
            let near_rim = [0.5, 1.0, 1.5].map(|of| light(middle(TOP + MOUTH - of * RIM)));
            let lit = near_rim.into_iter().fold(0.0, f32::max);
            assert!(lit > light(high) + 0.2, "{lit} {high:08x}");
        }
    }

    #[test]
    fn paper_shows_over_the_rim_of_a_full_one_alone() {
        let [empty, full] = [false, true].map(bin);
        let above = ((TOP - MOUTH) * SIDE as f32) as usize * SIDE;
        assert!(empty[..above].iter().all(|px| px >> 24 == 0));
        assert!(full[..above].iter().filter(|px| *px >> 24 == 255).count() > 150);
        // It stays in the icon.
        assert!(full[..SIDE].iter().all(|px| px >> 24 == 0));
    }

    #[test]
    fn every_pixel_is_premultiplied_at_every_size() {
        for size in [16, 48, 84, 128, 256, 512] {
            for full in [false, true] {
                let icon = generate_mako_trash_icon(size, full);
                assert_eq!(icon.width, size.clamp(48, 256));
                assert!(icon.bgra_premul.iter().all(|px| {
                    let [b, g, r, a] = px.to_le_bytes();
                    b.max(g).max(r) <= a
                }));
            }
        }
    }
}

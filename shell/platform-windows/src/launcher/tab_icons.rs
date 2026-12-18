//! The icons of the launcher's own controls, all in one voice, the drop's: outlines as thick as one
//! another and round, with a single sharp corner each, as a drop has. In lines, and filled while the tab
//! is the one shown. Mako's own drawings, from signed distances, so they are sharp at any scale.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mako_ui::sdf::{circle, polygon, rounded_box, segment};
use shell_core::LauncherTab;

type Mask = Rc<[u8]>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Icon {
    Tab(LauncherTab, bool),
    /// The power button's, as far (in hundredths) as it has turned into the cross that closes it.
    Power(u8),
}

/// Two looks of five tabs at a few scales, and the power button's on its way.
const MASKS_KEPT: usize = 160;

thread_local! {
    static MASKS: RefCell<HashMap<(Icon, u32), Mask>> = RefCell::new(HashMap::new());
}

/// The mask of `tab`'s icon, `side` pixels square: filled while it is the chosen one.
pub(super) fn tab(tab: LauncherTab, chosen: bool, side: u32) -> Mask {
    mask(Icon::Tab(tab, chosen), side)
}

/// The power sign, `turned` (`0..=1`) into a cross: its line turns and is crossed by another as its
/// ring draws in.
pub(super) fn power(turned: f32, side: u32) -> Mask {
    mask(Icon::Power((turned.clamp(0.0, 1.0) * 100.0).round() as u8), side)
}

fn mask(icon: Icon, side: u32) -> Mask {
    MASKS.with(|masks| {
        let mut masks = masks.borrow_mut();
        if masks.len() >= MASKS_KEPT && !masks.contains_key(&(icon, side)) {
            masks.clear();
        }
        masks.entry((icon, side)).or_insert_with(|| rasterize(icon, side).into()).clone()
    })
}

fn rasterize(icon: Icon, side: u32) -> Vec<u8> {
    let half = side as f32 * 0.5;
    // Half a line's width, in the icon's -1..1: about 1.6 pixels of line at 22, never under one.
    let line = (side as f32 * 0.074).max(1.15) / side as f32;
    let mut out = Vec::with_capacity((side * side) as usize);
    for y in 0..side {
        for x in 0..side {
            let at = |v: u32| (v as f32 + 0.5) / half - 1.0;
            let d = match icon {
                Icon::Tab(tab, chosen) => tab_distance(tab, chosen, at(x), at(y), line),
                Icon::Power(turned) => {
                    power_distance(f32::from(turned) * 0.01, at(x), at(y), line * 1.12)
                }
            };
            out.push(((0.5 - d * half).clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        }
    }
    out
}

/// A rounded box whose corners are each as round as `radii` has them: top left, top right, bottom
/// right, bottom left.
fn corners(x: f32, y: f32, (half_x, half_y): (f32, f32), radii: [f32; 4]) -> f32 {
    let radius = match (x < 0.0, y < 0.0) {
        (true, true) => radii[0],
        (false, true) => radii[1],
        (false, false) => radii[2],
        (true, false) => radii[3],
    };
    rounded_box(x, y, half_x, half_y, radius)
}

/// A drop: round at `foot` (its middle and its radius), and pointed at `tip` above it.
fn drop(x: f32, y: f32, foot: (f32, f32), tip: (f32, f32)) -> f32 {
    let (x, up) = (x.abs(), foot.0 - y);
    let tall = foot.0 - tip.0;
    let lean = (foot.1 - tip.1) / tall;
    let along = (1.0 - lean * lean).sqrt();
    let k = along * up - lean * x;
    if k < 0.0 {
        x.hypot(up) - foot.1
    } else if k > along * tall {
        x.hypot(up - tall) - tip.1
    } else {
        x * along + up * lean - foot.1
    }
}

/// `shape` as a line `2 * line` wide, all of it inside its outline.
fn lined(shape: f32, line: f32) -> f32 {
    shape.max(-(shape + 2.0 * line))
}

fn tab_distance(tab: LauncherTab, chosen: bool, x: f32, y: f32, line: f32) -> f32 {
    let stroke = |ax, ay, bx, by| segment(x, y, ax, ay, bx, by) - line;
    // What is cut out of the filled one is drawn on the one in lines.
    let with = |shape: f32, inside: f32| {
        if chosen { shape.max(-inside) } else { lined(shape, line).min(inside) }
    };
    match tab {
        LauncherTab::Home => {
            let walls = [(0.0, -0.60), (0.56, -0.10), (0.56, 0.58), (-0.56, 0.58), (-0.56, -0.10)];
            with(polygon(x, y, &walls) - 0.20, drop(x, y, (0.34, 0.20), (-0.06, 0.035)))
        }
        LauncherTab::Apps => {
            // Four drops, their points together.
            let (half, round) = (0.36, 0.33);
            let (x, y) = (x.abs() - half - 0.07, y.abs() - half - 0.07);
            let petal = corners(x, y, (half, half), [0.06, round, round, round]);
            if chosen { petal } else { lined(petal, line) }
        }
        LauncherTab::Files => {
            let sheet = corners(x, y, (0.60, 0.80), [0.34, 0.08, 0.34, 0.34]);
            with(sheet, stroke(-0.24, 0.10, 0.24, 0.10).min(stroke(-0.24, 0.42, 0.06, 0.42)))
        }
        LauncherTab::Actions => {
            let falling = drop(x, y, (-0.10, 0.39), (-0.86, 0.05));
            let falling = if chosen { falling } else { lined(falling, line) };
            // The water it falls into: the lower half of an ellipse.
            let (rx, ry, down) = (0.84, 0.40, y - 0.38);
            let out = (x / rx).hypot(down / ry);
            let slope = (x / (rx * rx)).hypot(down / (ry * ry)).max(1.0e-6);
            let ring = (out * (out - 1.0) / slope).abs() - line * 1.15;
            falling.min(ring.max(0.44 - y))
        }
        LauncherTab::Clipboard => {
            let sheet = corners(x, y - 0.08, (0.62, 0.74), [0.34, 0.34, 0.08, 0.34]);
            let clip = rounded_box(x, y + 0.66, 0.30, 0.17, 0.17);
            let lines = stroke(-0.26, 0.16, 0.26, 0.16).min(stroke(-0.26, 0.46, 0.04, 0.46));
            let gap = if chosen { 0.12 } else { 0.10 };
            let sheet = if chosen { sheet.max(-lines) } else { lined(sheet, line).min(lines) };
            sheet.max(gap - clip).min(clip)
        }
    }
}

fn power_distance(turned: f32, x: f32, y: f32, line: f32) -> f32 {
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
    // Its ring draws in as its line turns an eighth and reaches across; then the other line grows from
    // the middle.
    let (whole, second) = ((1.0 - turned * 2.0).max(0.0), (turned * 1.8 - 0.8).max(0.0));
    let turn = turned * std::f32::consts::FRAC_PI_4;
    let (sin, cos) = turn.sin_cos();
    let (from, to) = (mix(-0.84, -0.66, turned), mix(-0.08, 0.66, turned));
    let hand = |x: f32, y: f32, from: f32, to: f32| segment(x, y, 0.0, from, 0.0, to) - line;
    let mut d = hand(x * cos + y * sin, y * cos - x * sin, from, to);
    if second > 0.0 {
        let long = 0.66 * second;
        d = d.min(hand(x * cos - y * sin, y * cos + x * sin, -long, long));
    }
    if whole > 0.0 {
        // Open at the top, and from there on all the way round.
        let (radius, low) = (0.70, y - 0.06);
        let open = mix(std::f32::consts::PI, 0.62, whole);
        let (end_x, end_y) = (radius * open.sin(), -radius * open.cos());
        let around = x.abs().atan2(-low);
        let ring = if around >= open {
            circle(x, low, radius).abs()
        } else {
            (x.abs() - end_x).hypot(low - end_y)
        };
        d = d.min(ring - line * (whole * 4.0).min(1.0));
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink(mask: &[u8]) -> f32 {
        mask.iter().map(|&a| f32::from(a) / 255.0).sum::<f32>() / mask.len() as f32
    }

    #[test]
    fn every_icon_is_whole_and_tells_whether_it_is_chosen() {
        // At 100% to 200%, as large as the bar draws them.
        for side in [21, 26, 32, 42] {
            for own in LauncherTab::ALL {
                let (lines, filled) = (tab(own, false, side), tab(own, true, side));
                let at = format!("{own:?} at {side}");
                assert!(ink(&lines) > 0.10 && ink(&lines) < 0.42, "{at}: {}", ink(&lines));
                assert!(ink(&filled) > ink(&lines) * 1.15, "{at}: no fuller when chosen");
                for mask in [&lines, &filled] {
                    let edge = (0..side as usize).flat_map(|i| {
                        let (n, last) = (side as usize, side as usize - 1);
                        [i, last * n + i, i * n, i * n + last]
                    });
                    assert!(edge.map(|i| mask[i]).max().unwrap() < 140, "{at} is cut off");
                }
            }
            let of = |chosen| LauncherTab::ALL.map(|own| tab(own, chosen, side));
            for set in [of(false), of(true)] {
                for (i, one) in set.iter().enumerate() {
                    assert!(set[i + 1..].iter().all(|other| other != one), "two alike at {side}");
                }
            }
        }
    }

    #[test]
    fn the_power_sign_turns_into_a_cross_without_a_jump() {
        let side = 40;
        let mut last = power(0.0, side);
        for step in 1..=50 {
            let next = power(step as f32 / 50.0, side);
            let change: i32 = last.iter().zip(next.iter()).map(|(&a, &b)| (i32::from(a) - i32::from(b)).abs()).sum();
            assert!((change as f32) < 0.06 * 255.0 * (side * side) as f32, "a jump at {step}");
            last = next;
        }
        // A cross is the same from all four sides.
        let n = side as usize;
        for y in 0..n {
            for x in 0..n {
                let (a, b) = (last[y * n + x], last[x * n + n - 1 - y]);
                assert!(a.abs_diff(b) <= 2, "{x} {y}");
            }
        }
    }
}

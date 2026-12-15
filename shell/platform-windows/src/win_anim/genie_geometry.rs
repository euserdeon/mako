//! A CPU copy of the genie's vertex math (`shader.hlsl`, `mesh_vs` mode 0), so its motion can
//! be checked in tests: it must stay in step with the shader.

use std::f32::consts::PI;

/// Where grid vertex `(u, v)` of a window `src` (x, y, w, h) is drawn at minimize parameter `p`
/// (0 = the window at rest, 1 = in the Dock icon `dst`).
pub(super) fn genie_vertex(src: [f32; 4], dst: [f32; 4], p: f32, u: f32, v: f32) -> (f32, f32) {
    let [wx, wy, ww, wh] = [src[0], src[1], src[2].max(1.0), src[3].max(1.0)];
    let [tx, ty, tw, th] = [dst[0], dst[1], dst[2].max(1.0), dst[3].max(1.0)];

    let down = wy <= ty;
    let l0 = tx - wx;
    let r0 = (tx + tw) - (wx + ww);
    let (k, e, s0, f, d, mut a);
    if down {
        k = wh;
        e = ty;
        s0 = wy;
        f = ty + th;
        d = (ty - (wy + wh)).min(0.0);
        a = if d >= 0.0 { ty - wy } else { wh };
    } else {
        k = -wh;
        e = ty + th;
        s0 = wy + wh;
        f = ty;
        d = (e - wy).max(0.0);
        a = if d <= 0.0 { e - s0 } else { -wh };
    }
    if a.abs() < 5.0 {
        a = if down { 5.0 } else { -5.0 };
    }

    let gap = (a - k).abs();
    let m = ((r0.abs() + l0.abs()) * 0.125).max((d + d).abs());
    let n1 = ((m.abs() * 0.5 + 1.0).ln()).floor() * 50.0;
    let n2 = (((a.abs() * 0.5 + 1.0).ln()).floor() * 50.0).max(1.0);
    let xg = (gap / a.abs()).clamp(0.0, 1.0);
    let a_t = ((1.0 - (xg + xg)).clamp(-1.0, 1.0).acos() / PI) * n2;
    let shift = if a_t < n1 { n1 - a_t } else { 0.0 };
    let t1 = a_t.max(n1).max(1e-3);
    let n = n2 + shift;
    let k1 = (t1 / n).clamp(0.0, 1.0);
    let s2 = (shift / n) * 0.4;
    let e1 = 0.5 - 0.5 * (PI * (p / k1.max(1e-3)).clamp(0.0, 1.0)).cos();
    let e2 = 0.5 - 0.5 * (PI * ((p - s2) / (1.0 - s2)).clamp(0.0, 1.0)).cos();

    let lx = l0 * e1;
    let rx = r0 * e1;
    let base = e1 * d + s0;
    let mut len = (a + 0.5).trunc();
    if len.abs() < 1.0 {
        len = if down { 1.0 } else { -1.0 };
    }
    let lead = base + a * e2;
    let trail = k + lead;
    let mut trail_c = trail;
    if e2 > 0.0 {
        let keep = if down { trail < e } else { e < trail };
        if !keep {
            trail_c = e;
        }
    }
    let has_head = gap < (a * e2).abs();
    let head = if down { trail.min(f) } else { trail.max(f) };
    let last = if has_head { head } else { trail_c };

    let lead_mono = s0 + (d + a) * e2;
    let (y_top, y_bot) = if down { (lead_mono, last) } else { (last, lead_mono) };
    let y = y_top + (y_bot - y_top) * v;

    let in_head = has_head && if down { y > trail_c } else { y < trail_c };
    let el_trail = 0.5 - 0.5 * (PI * (trail_c - base) / len).cos();
    let edge_k = if in_head {
        let span = head - trail_c;
        let fr = if span.abs() > 1e-3 { ((y - trail_c) / span).clamp(0.0, 1.0) } else { 1.0 };
        el_trail + (1.0 - el_trail) * fr
    } else {
        0.5 - 0.5 * (PI * (y - base) / len).cos()
    };
    let x_left = wx + lx * edge_k;
    let x_right = wx + ww + rx * edge_k;
    (x_left + (x_right - x_left) * u, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win_anim::renderer::{AnimKind, dock_glass_opacity, mac_genie_target};
    use shell_core::ScreenRect;

    const STEPS: usize = 120;

    fn target(window: ScreenRect, icon: ScreenRect) -> [f32; 4] {
        mac_genie_target(icon, window)
    }

    fn src(r: ScreenRect) -> [f32; 4] {
        [r.x as f32, r.y as f32, r.width as f32, r.height as f32]
    }

    fn cases() -> Vec<(&'static str, ScreenRect, ScreenRect)> {
        vec![
            // Firefox maximized: its bottom sits behind the Dock.
            ("maximized", ScreenRect::new(0, 0, 1920, 1032), ScreenRect::new(1070, 979, 72, 72)),
            // Claude: well above the Dock.
            ("floating", ScreenRect::new(359, 116, 1202, 801), ScreenRect::new(903, 979, 72, 72)),
            // A window on the left monitor, icon on the right one.
            ("other monitor", ScreenRect::new(-1920, 94, 1920, 1032), ScreenRect::new(952, 979, 72, 72)),
        ]
    }

    #[test]
    fn the_top_edge_only_ever_moves_toward_the_dock() {
        for (name, window, icon) in cases() {
            let (s, d) = (src(window), target(window, icon));
            let mut prev = f32::MIN;
            for i in 0..=STEPS {
                let p = i as f32 / STEPS as f32;
                let (_, y) = genie_vertex(s, d, p, 0.5, 0.0);
                assert!(y >= prev - 1e-3, "{name}: the top edge went up at p={p} ({prev} -> {y})");
                prev = y;
            }
        }
    }

    #[test]
    fn no_part_of_the_window_jumps_between_frames() {
        // A jump is a step far bigger than the steps around it (fast but smooth motion, like
        // crossing a monitor, is fine).
        for (name, window, icon) in cases() {
            let (s, d) = (src(window), target(window, icon));
            for gu in 0..=8 {
                for gv in 0..=8 {
                    let (u, v) = (gu as f32 / 8.0, gv as f32 / 8.0);
                    let pts: Vec<(f32, f32)> = (0..=STEPS)
                        .map(|i| genie_vertex(s, d, i as f32 / STEPS as f32, u, v))
                        .collect();
                    let steps: Vec<f32> = pts
                        .windows(2)
                        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
                        .collect();
                    for i in 1..steps.len() - 1 {
                        let around = steps[i - 1].max(steps[i + 1]);
                        assert!(
                            steps[i] <= around * 2.0 + 2.0,
                            "{name}: vertex ({u},{v}) jumped {:.1} px at step {i} (around: {around:.1})",
                            steps[i]
                        );
                    }
                }
            }
        }
    }

    /// The glass changes along with what is around the Dock: it keeps the window while its sides
    /// are still wide there, and is clear of it once only the funnel to the icon is left.
    #[test]
    fn the_docks_glass_loses_the_window_as_its_sides_close_over_the_dock() {
        for (name, window, icon) in cases() {
            let (s, d) = (src(window), target(window, icon));
            for i in 0..=STEPS {
                let p = i as f32 / STEPS as f32;
                // The row of the window right over the Dock, if it has got there.
                let Some(width) = (0..=64)
                    .map(|row| row as f32 / 64.0)
                    .find(|&v| genie_vertex(s, d, p, 0.0, v).1 >= d[1] - 1.0)
                    .map(|v| genie_vertex(s, d, p, 1.0, v).0 - genie_vertex(s, d, p, 0.0, v).0)
                else {
                    continue;
                };
                let opacity = dock_glass_opacity(AnimKind::GenieMinimize, p);
                if width >= s[2] * 0.5 {
                    assert!(opacity >= 0.95, "{name}: {width} px wide at {p}, {opacity} in the glass");
                }
                if width <= d[2] * 1.1 {
                    assert!(opacity <= 0.15, "{name}: a funnel at {p}, still {opacity} in the glass");
                }
            }
        }
    }

    #[test]
    fn it_starts_as_the_window_and_ends_in_the_icon() {
        for (name, window, icon) in cases() {
            let (s, d) = (src(window), target(window, icon));
            for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let (x, y) = genie_vertex(s, d, 0.0, u, v);
                assert!((x - (s[0] + s[2] * u)).abs() < 0.5 && (y - (s[1] + s[3] * v)).abs() < 0.5,
                    "{name}: frame 0 corner ({u},{v}) is off the window");
                let (x, y) = genie_vertex(s, d, 1.0, u, v);
                assert!(x >= d[0] - 0.5 && x <= d[0] + d[2] + 0.5 && y >= d[1] - 0.5 && y <= d[1] + d[3] + 0.5,
                    "{name}: last frame corner ({u},{v}) = ({x},{y}) is outside the icon {d:?}");
            }
        }
    }
}

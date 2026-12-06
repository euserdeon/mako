//! CPU port of the Dock genie (mode 0 / 1 of `mesh_vs` in `shader.hlsl`), kept in step with the
//! HLSL line for line so the motion can be checked without a GPU: the leading edge must only
//! travel toward the Dock, no vertex may jump between frames, the first frame is the window and
//! the last lies on the target, fading out as it gets there.

use super::renderer::mac_genie_target;
use shell_core::ScreenRect;
use std::f32::consts::PI;

fn saturate(x: f32) -> f32 {
    x.clamp(0.0, 1.0)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = saturate((x - a) / (b - a));
    t * t * (3.0 - 2.0 * t)
}

/// One grid vertex: screen position and the vertex alpha.
#[derive(Clone, Copy, Debug)]
struct Vertex {
    x: f32,
    y: f32,
    alpha: f32,
}

/// The two clocks: `e1` narrows the window to the target width, `e2` carries it to the target.
fn clocks(p: f32, src: [f32; 4], dst: [f32; 4]) -> (f32, f32) {
    let [wx, wy, ww, wh] = [src[0], src[1], src[2].max(1.0), src[3].max(1.0)];
    let [tx, ty, tw, th] = [dst[0], dst[1], dst[2].max(1.0), dst[3].max(1.0)];
    let down = wy <= ty;
    let l0 = tx - wx;
    let r0 = (tx + tw) - (wx + ww);
    let (k, d, mut a_len);
    if down {
        k = wh;
        d = (ty - (wy + wh)).min(0.0);
        a_len = if d >= 0.0 { ty - wy } else { wh };
    } else {
        let e = ty + th;
        k = -wh;
        d = (e - wy).max(0.0);
        a_len = if d <= 0.0 { e - (wy + wh) } else { -wh };
    }
    if a_len.abs() < 5.0 {
        a_len = if down { 5.0 } else { -5.0 };
    }
    let gap = (a_len - k).abs();
    let m = ((r0.abs() + l0.abs()) * 0.125).max((d + d).abs());
    let n1 = (m.abs() * 0.5 + 1.0).ln().floor() * 50.0;
    let n2 = ((a_len.abs() * 0.5 + 1.0).ln().floor() * 50.0).max(1.0);
    let xg = saturate(gap / a_len.abs());
    let a = ((1.0 - (xg + xg)).clamp(-1.0, 1.0).acos() / PI) * n2;
    let shift = if a < n1 { n1 - a } else { 0.0 };
    let t1 = a.max(n1).max(1e-3);
    let n = n2 + shift;
    let k1 = saturate(t1 / n);
    let s2 = (shift / n) * 0.4;
    let e1 = 0.5 - 0.5 * (PI * saturate(p / k1.max(1e-3))).cos();
    let e2 = 0.5 - 0.5 * (PI * saturate((p - s2) / (1.0 - s2))).cos();
    (e1, e2)
}

/// Mode 0 (`restore == false`) or mode 1 (`restore == true`) of `mesh_vs` for grid point `(u, v)`.
fn genie_vertex(src: [f32; 4], dst: [f32; 4], progress: f32, restore: bool, u: f32, v: f32) -> Vertex {
    let progress = saturate(progress);
    let p = if restore { 1.0 - progress } else { progress };
    let [wx, wy, ww, wh] = [src[0], src[1], src[2].max(1.0), src[3].max(1.0)];
    let [tx, ty, tw, th] = [dst[0], dst[1], dst[2].max(1.0), dst[3].max(1.0)];
    let down = wy <= ty;
    let l0 = tx - wx;
    let r0 = (tx + tw) - (wx + ww);
    let (k, e, s0, f) = if down {
        (wh, ty, wy, ty + th)
    } else {
        (-wh, ty + th, wy + wh, ty)
    };
    let (e1, e2) = clocks(p, src, dst);

    let lx = l0 * e1;
    let rx = r0 * e1;
    let base = s0;
    let mut at = e - s0;
    if at.abs() < 5.0 {
        at = if down { 5.0 } else { -5.0 };
    }
    let mut len = (at + 0.5).trunc();
    if len.abs() < 1.0 {
        len = if down { 1.0 } else { -1.0 };
    }
    let lead = base + at * e2;
    let trail = k + lead;
    let trail_c = if down { trail.min(e) } else { trail.max(e) };
    let has_head = if down { trail > e } else { trail < e };
    let b0 = s0 + k;
    let cap = lerp(if down { b0.max(f) } else { b0.min(f) }, f, e1);
    let head = if down { trail.min(cap) } else { trail.max(cap) };
    let last = if has_head { head } else { trail_c };

    let (y_top, y_bot) = if down { (lead, last) } else { (last, lead) };
    let y = lerp(y_top, y_bot, v);

    let in_head = has_head && (if down { y > trail_c } else { y < trail_c });
    let el_trail = 0.5 - 0.5 * (PI * (trail_c - base) / len).cos();
    let edge_k = if in_head {
        let span = head - trail_c;
        let t = if span.abs() > 1e-3 { saturate((y - trail_c) / span) } else { 1.0 };
        lerp(el_trail, 1.0, t)
    } else {
        0.5 - 0.5 * (PI * (y - base) / len).cos()
    };
    let x_left = wx + lx * edge_k;
    let x_right = wx + ww + rx * edge_k;
    let alpha = 1.0 - smoothstep(0.85, 1.0, p);
    Vertex { x: lerp(x_left, x_right, u), y, alpha }
}

/// The mode-0 geometry before the leading edge was made monotonic, to show that windows clear
/// of the Dock still move exactly as they did.
fn genie_vertex_before(src: [f32; 4], dst: [f32; 4], p: f32, u: f32, v: f32) -> (f32, f32) {
    let [wx, wy, ww, wh] = [src[0], src[1], src[2].max(1.0), src[3].max(1.0)];
    let [tx, ty, tw, th] = [dst[0], dst[1], dst[2].max(1.0), dst[3].max(1.0)];
    let down = wy <= ty;
    let l0 = tx - wx;
    let r0 = (tx + tw) - (wx + ww);
    let (k, e, s0, f, d, mut a_len);
    if down {
        (k, e, s0, f) = (wh, ty, wy, ty + th);
        d = (ty - (wy + wh)).min(0.0);
        a_len = if d >= 0.0 { ty - wy } else { wh };
    } else {
        (k, e, s0, f) = (-wh, ty + th, wy + wh, ty);
        d = (e - wy).max(0.0);
        a_len = if d <= 0.0 { e - s0 } else { -wh };
    }
    if a_len.abs() < 5.0 {
        a_len = if down { 5.0 } else { -5.0 };
    }
    let gap = (a_len - k).abs();
    let (e1, e2) = clocks(p, src, dst);
    let base = e1 * d + s0;
    let mut len = (a_len + 0.5).trunc();
    if len.abs() < 1.0 {
        len = if down { 1.0 } else { -1.0 };
    }
    let lead = base + a_len * e2;
    let trail = k + lead;
    let mut trail_c = trail;
    if e2 > 0.0 && !(if down { trail < e } else { e < trail }) {
        trail_c = e;
    }
    let has_head = gap < (a_len * e2).abs();
    let head = if down { trail.min(f) } else { trail.max(f) };
    let last = if has_head { head } else { trail_c };
    let (y_top, y_bot) = if down { (lead, last) } else { (last, lead) };
    let y = lerp(y_top, y_bot, v);
    let in_head = has_head && (if down { y > trail_c } else { y < trail_c });
    let el_trail = 0.5 - 0.5 * (PI * (trail_c - base) / len).cos();
    let edge_k = if in_head {
        let span = head - trail_c;
        let t = if span.abs() > 1e-3 { saturate((y - trail_c) / span) } else { 1.0 };
        lerp(el_trail, 1.0, t)
    } else {
        0.5 - 0.5 * (PI * (y - base) / len).cos()
    };
    let x_left = wx + l0 * e1 * edge_k;
    let x_right = wx + ww + r0 * e1 * edge_k;
    (lerp(x_left, x_right, u), y)
}

const STEPS: usize = 120;
const GRID: usize = 64;

fn rect(r: ScreenRect) -> [f32; 4] {
    [r.x as f32, r.y as f32, r.width as f32, r.height as f32]
}

/// A Dock icon slot of `size` px at `(x, y)` and the genie target it gives `window`.
fn target(window: ScreenRect, x: i32, y: i32, size: i32) -> [f32; 4] {
    mac_genie_target(ScreenRect::new(x, y, size, size), window)
}

/// Firefox maximized on a 1080p screen: the bottom of the window sits behind the Dock.
fn maximized_case() -> ([f32; 4], [f32; 4]) {
    let win = ScreenRect::new(0, 0, 1920, 1032);
    (rect(win), target(win, 924, 979, 72))
}

/// An ordinary window well clear of the Dock.
fn clear_case() -> ([f32; 4], [f32; 4]) {
    let win = ScreenRect::new(300, 120, 1100, 700);
    (rect(win), target(win, 1300, 979, 72))
}

/// A tall window reaching past the bottom of the target, all the way to the screen edge.
fn past_target_case() -> ([f32; 4], [f32; 4]) {
    let win = ScreenRect::new(600, 200, 900, 880);
    (rect(win), target(win, 1100, 979, 72))
}

fn frame(src: [f32; 4], dst: [f32; 4], progress: f32, restore: bool) -> Vec<Vertex> {
    let mut out = Vec::with_capacity((GRID + 1) * (GRID + 1));
    for j in 0..=GRID {
        for i in 0..=GRID {
            let (u, v) = (i as f32 / GRID as f32, j as f32 / GRID as f32);
            out.push(genie_vertex(src, dst, progress, restore, u, v));
        }
    }
    out
}

fn progress_at(step: usize) -> f32 {
    step as f32 / STEPS as f32
}

fn all_cases() -> [([f32; 4], [f32; 4]); 3] {
    [maximized_case(), clear_case(), past_target_case()]
}

#[test]
fn leading_edge_only_travels_toward_the_dock() {
    for (src, dst) in all_cases() {
        let mut prev_top = f32::NEG_INFINITY;
        for step in 0..=STEPS {
            let top = genie_vertex(src, dst, progress_at(step), false, 0.5, 0.0).y;
            assert!(
                top >= prev_top - 1e-3,
                "top edge moved up at step {step}: {prev_top} -> {top} (src {src:?})"
            );
            prev_top = top;
        }
    }
}

#[test]
fn far_edge_closes_in_on_the_target_monotonically() {
    // The bottom edge heads straight for the target's bottom: down from above it, up from below.
    for (src, dst) in all_cases() {
        let goal = dst[1] + dst[3];
        let mut prev = genie_vertex(src, dst, 0.0, false, 0.5, 1.0).y;
        for step in 1..=STEPS {
            let y = genie_vertex(src, dst, progress_at(step), false, 0.5, 1.0).y;
            let toward = if prev <= goal { y >= prev - 1e-3 } else { y <= prev + 1e-3 };
            assert!(toward, "bottom edge backed away at step {step}: {prev} -> {y} (src {src:?})");
            prev = y;
        }
    }
}

#[test]
fn no_vertex_jumps_between_frames() {
    for (src, dst) in all_cases() {
        for restore in [false, true] {
            let mut prev = frame(src, dst, 0.0, restore);
            for step in 1..=STEPS {
                let cur = frame(src, dst, progress_at(step), restore);
                for (a, b) in prev.iter().zip(&cur) {
                    let d = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt();
                    assert!(d <= 60.0, "vertex moved {d} px at step {step} (src {src:?}, restore {restore})");
                }
                prev = cur;
            }
        }
    }
}

#[test]
fn starts_on_the_window_and_ends_on_the_target() {
    for (src, dst) in all_cases() {
        let first = frame(src, dst, 0.0, false);
        let (x0, y0, x1, y1) = (src[0], src[1], src[0] + src[2], src[1] + src[3]);
        for (n, vtx) in first.iter().enumerate() {
            let (u, v) = ((n % (GRID + 1)) as f32 / GRID as f32, (n / (GRID + 1)) as f32 / GRID as f32);
            assert!((vtx.x - lerp(x0, x1, u)).abs() < 1e-2, "frame 0 x off: {vtx:?} (src {src:?})");
            assert!((vtx.y - lerp(y0, y1, v)).abs() < 1e-2, "frame 0 y off: {vtx:?} (src {src:?})");
            assert_eq!(vtx.alpha, 1.0);
        }
        let last = frame(src, dst, 1.0, false);
        let (tx0, ty0, tx1, ty1) = (dst[0], dst[1], dst[0] + dst[2], dst[1] + dst[3]);
        for vtx in &last {
            let inside = vtx.x >= tx0 - 0.5 && vtx.x <= tx1 + 0.5 && vtx.y >= ty0 - 0.5 && vtx.y <= ty1 + 0.5;
            assert!(inside, "last frame leaves the target: {vtx:?} (dst {dst:?})");
            assert_eq!(vtx.alpha, 0.0);
        }
    }
}

#[test]
fn restore_is_the_time_reverse() {
    for (src, dst) in all_cases() {
        for step in 0..=STEPS {
            let p = progress_at(step);
            for (u, v) in [(0.0, 0.0), (1.0, 0.0), (0.3, 0.6), (0.0, 1.0), (1.0, 1.0)] {
                let a = genie_vertex(src, dst, p, false, u, v);
                let b = genie_vertex(src, dst, 1.0 - p, true, u, v);
                assert!((a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3 && (a.alpha - b.alpha).abs() < 1e-6);
            }
        }
    }
}

#[test]
fn fades_only_over_the_last_stretch() {
    let (src, dst) = maximized_case();
    let mut prev = 1.0;
    for step in 0..=STEPS {
        let p = progress_at(step);
        let alpha = genie_vertex(src, dst, p, false, 0.5, 0.5).alpha;
        if p <= 0.85 {
            assert_eq!(alpha, 1.0, "faded early at progress {p}");
        }
        assert!(alpha <= prev, "alpha rose at progress {p}");
        prev = alpha;
    }
    assert_eq!(prev, 0.0);
}

#[test]
fn windows_clear_of_the_dock_move_as_before() {
    let (src, dst) = clear_case();
    for step in 0..=STEPS {
        let p = progress_at(step);
        for j in 0..=8 {
            for i in 0..=8 {
                let (u, v) = (i as f32 / 8.0, j as f32 / 8.0);
                let now = genie_vertex(src, dst, p, false, u, v);
                let (bx, by) = genie_vertex_before(src, dst, p, u, v);
                assert!(
                    (now.x - bx).abs() < 1e-3 && (now.y - by).abs() < 1e-3,
                    "moved differently at progress {p}, ({u}, {v}): ({}, {}) vs ({bx}, {by})",
                    now.x,
                    now.y
                );
            }
        }
    }
}

#[test]
fn the_old_geometry_hopped_on_the_maximized_window() {
    // Guards the test itself: the case above really is the one that used to back away.
    let (src, dst) = maximized_case();
    let lowest = (0..=STEPS)
        .map(|s| genie_vertex_before(src, dst, progress_at(s), 0.5, 0.0).1)
        .fold(f32::INFINITY, f32::min);
    assert!(lowest < src[1] - 5.0, "old geometry no longer hops ({lowest})");
}

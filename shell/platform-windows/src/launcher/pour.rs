//! The shape of the launcher's glass as it pours out of the Dock: a drop wells up from the Dock's
//! middle and opens into the panel in one motion, its height leading its width, joined to the
//! Dock by a neck that thins and lets go as it settles: open, the two lie apart. It goes back the
//! same way, the neck first.

use tidal_glass::math::SpringParams;

use super::docks::{DockGlass, DockSide};
use crate::glass_menu::gpu::{GlassFuse, GlassTile};

/// Quick, with just enough give to read as a liquid settling.
pub(crate) const OPEN_SPRING: SpringParams = SpringParams {
    stiffness: 250.0,
    damping: 27.0,
};

/// Back into the Dock: quicker, and never past it.
pub(crate) const CLOSE_SPRING: SpringParams = SpringParams {
    stiffness: 460.0,
    damping: 43.0,
};

/// How long going back takes, in seconds.
pub(crate) const CLOSE_S: f32 = 0.27;

/// The panel's distance from the Dock, its corners and the glass around its neck, in DIPs.
pub(crate) const GAP: f32 = 16.0;
pub(crate) const CORNER: f32 = 44.0;
const BLEND: f32 = 34.0;
const NECK_HALF: f32 = 112.0;
/// Where on the way the neck begins to thin, and where it is gone.
const PARTS_FROM: f32 = 0.62;
const PARTED: f32 = 0.96;

/// The glass at one moment, in the pixels its panel is given in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Pour {
    pub(crate) body: GlassTile,
    pub(crate) fuse: GlassFuse,
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn ease(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How small a panel by itself is as it begins to show.
const FROM_SIZE: f32 = 0.95;

/// The glass of a panel that stands by itself, `open` of the way: `body` (`x`, `y`, width, height)
/// grows the last bit to its size about its middle, all of it as it shows, with no Dock near it.
pub(crate) fn alone(body: [f32; 4], open: f32, corner: f32, scale: f32) -> Pour {
    let [x, y, w, h] = body;
    let center = [x + w * 0.5, y + h * 0.5];
    let zoom = mix(FROM_SIZE, 1.0, open.clamp(0.0, 1.08));
    let settled = (open - 1.0).abs() < 1.0e-4;
    // The Dock it is not joined to: out of sight, so far down that nothing of it reaches here.
    let dock = GlassTile {
        center: [center[0], center[1] + 20_000.0 * scale],
        half_size: [32.0 * scale, 16.0 * scale],
        radius: 8.0 * scale,
        lift: 0.0,
    };
    Pour {
        body: GlassTile {
            center,
            half_size: [w * 0.5 * zoom, h * 0.5 * zoom],
            radius: (corner * scale).min(w * 0.5).min(h * 0.5) * zoom,
            lift: 0.0,
        },
        fuse: GlassFuse {
            dock,
            neck: GlassTile { center: dock.center, ..GlassTile::default() },
            blend: 0.1,
            light_text: false,
            content: (!settled).then_some([center[0], center[1], zoom, 1.0]),
            lens: GlassTile::default(),
        },
    }
}

/// The glass `open` of the way (0: all in the Dock, 1: the panel, a little past it as it
/// settles). `panel` is the open panel (`x`, `y`, width, height), `corner` its corners' radius in
/// DIPs, and `dock` its Dock, in the same pixels, at `scale`.
pub(crate) fn pour(panel: [f32; 4], corner: f32, dock: DockGlass, open: f32, scale: f32) -> Pour {
    let [px, py, pw, ph] = panel;
    let [dx, dy, dw, dh] = dock.now;
    let v = open.clamp(0.0, 1.08);
    let t = v.min(1.0);
    let spring = 1.0 + (v - t) * 0.5;
    // `out`: away from the Dock, from its edge. `across`: along that edge.
    let (gap, length, width, thick, across_panel, across_dock) = match dock.side {
        DockSide::Bottom => (dy - (py + ph), ph, pw, dh, px + pw * 0.5, dx + dw * 0.5),
        DockSide::Left => (px - (dx + dw), pw, ph, dw, py + ph * 0.5, dy + dh * 0.5),
        DockSide::Right => (dx - (px + pw), pw, ph, dw, py + ph * 0.5, dy + dh * 0.5),
    };
    let drop = (thick * 0.34).min(22.0 * scale).max(6.0 * scale);
    let grown = ((t - 0.06) / 0.94).max(0.0);
    let near = mix(-2.0 * drop - 8.0 * scale, gap, ease(0.0, 0.52, t));
    let long = mix(2.0 * drop, length, grown.powf(1.12)) * spring;
    let wide = mix(2.0 * drop, width, grown.powf(1.75)) * spring;
    let corner = (corner * scale).min(length * 0.5).min(width * 0.5);
    // Round while a drop, then down to the panel's corners.
    let radius = mix(
        long.min(wide) * 0.5,
        corner.min(long.min(wide) * 0.5),
        ease(0.12, 0.72, t),
    );
    let middle = near + long * 0.5;
    let across = mix(across_dock, across_panel, ease(0.05, 0.8, t));

    let neck_half = mix(
        drop * 0.5,
        (NECK_HALF * scale).min(width * 0.3).min(thick.max(dw.max(dh)) * 0.4),
        ease(0.2, 1.0, t),
    )
    .min((wide * 0.5 - radius * 0.5).max(drop * 0.4));
    // Nearly there, it thins to a thread, and the thread draws back into the Dock.
    let thin = ease(PARTS_FROM, PARTED, t);
    let gone = ease(mix(PARTS_FROM, PARTED, 0.62), PARTED, t);
    let neck_half = mix(neck_half, 1.5 * scale, thin);
    // From deep inside the Dock to deep inside the body: an end of it near the glass's surface
    // would bend what is behind as an edge does.
    let deep = mix(16.0, 72.0, ease(0.12, 0.7, t)) * scale;
    let neck_from = -deep.min(thick * 0.7);
    let joined = (near + radius.max(long * 0.25).max(deep).min(long * 0.5)).max(neck_from + 2.0);
    // It lets go at the body's edge, not somewhere out of sight in it.
    let neck_to = if gone > 0.0 {
        mix(joined.min(near + 6.0 * scale), -6.0 * scale, gone)
    } else {
        joined
    };
    // The neck stays with the Dock, the body may be moved aside at the display's edge.
    let neck_across = across_dock.clamp(
        across - (wide * 0.5 - radius - neck_half).max(0.0),
        across + (wide * 0.5 - radius - neck_half).max(0.0),
    );

    let tile = |across: f32, out: f32, half_across: f32, half_out: f32, radius: f32| {
        let (center, half_size) = match dock.side {
            DockSide::Bottom => ([across, dy - out], [half_across, half_out]),
            DockSide::Left => ([dx + dw + out, across], [half_out, half_across]),
            DockSide::Right => ([dx - out, across], [half_out, half_across]),
        };
        GlassTile {
            center,
            half_size,
            radius,
            lift: 0.0,
        }
    };
    let body = tile(across, middle, wide * 0.5, long * 0.5, radius);
    let settled = (open - 1.0).abs() < 1.0e-4;
    Pour {
        body,
        fuse: GlassFuse {
            dock: GlassTile {
                center: [dx + dw * 0.5, dy + dh * 0.5],
                half_size: [dw * 0.5, dh * 0.5],
                radius: dock.corner_radius,
                lift: 0.0,
            },
            neck: tile(
                neck_across,
                (neck_from + neck_to) * 0.5,
                if gone < 1.0 { neck_half } else { 0.0 },
                (neck_to - neck_from) * 0.5,
                if gone < 1.0 { neck_half * thin } else { 0.0 },
            ),
            // None left once it is all in the Dock or clear of it, so their edges are whole.
            blend: (BLEND * scale * ease(0.0, 0.16, t) * (1.0 - thin)).max(0.1),
            light_text: false,
            content: (!settled).then(|| {
                [
                    px + pw * 0.5,
                    py + ph * 0.5,
                    mix(0.72, 1.0, grown) * spring,
                    ease(0.30, 0.82, t),
                ]
            }),
            lens: GlassTile::default(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dock(side: DockSide) -> DockGlass {
        let now = match side {
            DockSide::Bottom => [600.0, 1000.0, 720.0, 62.0],
            DockSide::Left => [8.0, 200.0, 62.0, 700.0],
            DockSide::Right => [1850.0, 200.0, 62.0, 700.0],
        };
        DockGlass {
            now,
            rest: now,
            corner_radius: 29.0,
            side,
        }
    }

    fn panel(side: DockSide) -> [f32; 4] {
        match side {
            DockSide::Bottom => [620.0, 386.0, 680.0, 600.0],
            DockSide::Left => [84.0, 250.0, 680.0, 600.0],
            DockSide::Right => [1156.0, 250.0, 680.0, 600.0],
        }
    }

    const SIDES: [DockSide; 3] = [DockSide::Bottom, DockSide::Left, DockSide::Right];

    fn edges(t: GlassTile) -> [f32; 4] {
        [
            t.center[0] - t.half_size[0],
            t.center[1] - t.half_size[1],
            t.center[0] + t.half_size[0],
            t.center[1] + t.half_size[1],
        ]
    }

    #[test]
    fn open_it_is_the_panel_and_shut_it_is_all_inside_the_dock() {
        for side in SIDES {
            let (dock, panel) = (dock(side), panel(side));
            let open = pour(panel, CORNER, dock, 1.0, 1.0);
            let [x, y, w, h] = panel;
            for (got, want) in edges(open.body).into_iter().zip([x, y, x + w, y + h]) {
                assert!((got - want).abs() < 0.01, "{side:?}: {got} {want}");
            }
            assert_eq!(open.fuse.content, None, "at rest the text is drawn as it is");

            let shut = pour(panel, CORNER, dock, 0.0, 1.0);
            let [l, t, r, b] = edges(shut.body);
            let [dx, dy, dw, dh] = dock.now;
            assert!(l > dx && t > dy && r < dx + dw && b < dy + dh, "{side:?}");
            assert!(shut.fuse.blend < 0.5 && shut.fuse.content.unwrap()[3] == 0.0);
        }
    }

    #[test]
    fn it_never_stops_or_jumps_on_the_way() {
        for side in SIDES {
            let (dock, panel) = (dock(side), panel(side));
            let mut last = pour(panel, CORNER, dock, 0.0, 1.0).body;
            for step in 1..=200 {
                let body = pour(panel, CORNER, dock, step as f32 / 200.0, 1.0).body;
                let grew = body.half_size[0] * body.half_size[1]
                    - last.half_size[0] * last.half_size[1];
                assert!(grew >= 0.0, "{side:?} shrank at {step}");
                for (now, before) in edges(body).into_iter().zip(edges(last)) {
                    assert!((now - before).abs() < 14.0, "{side:?} jumped at {step}");
                }
                assert!(body.radius <= body.half_size[0].min(body.half_size[1]) + 0.01);
                last = body;
            }
        }
    }

    #[test]
    fn the_neck_reaches_into_the_body_until_it_lets_go() {
        for side in SIDES {
            let (dock, panel) = (dock(side), panel(side));
            for step in 0..=16 {
                let glass = pour(panel, CORNER, dock, step as f32 / 20.0, 1.0);
                let (neck, body) = (edges(glass.fuse.neck), edges(glass.body));
                let pill = edges(glass.fuse.dock);
                let meets = |a: [f32; 4], b: [f32; 4]| {
                    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
                };
                assert!(meets(neck, body) && meets(neck, pill), "{side:?} at {step}");
            }
            // Open, nothing joins them: the neck is back inside the Dock.
            for open in [0.97, 1.0, 1.04] {
                let fuse = pour(panel, CORNER, dock, open, 1.0).fuse;
                let (neck, pill) = (edges(fuse.neck), edges(fuse.dock));
                assert!(neck[0] > pill[0] && neck[1] > pill[1], "{side:?} at {open}");
                assert!(neck[2] < pill[2] && neck[3] < pill[3], "{side:?} at {open}");
                assert!(fuse.blend < 0.5, "{side:?} at {open}");
            }
        }
    }

    #[test]
    fn it_follows_a_dock_still_sliding_in() {
        let mut sliding = dock(DockSide::Bottom);
        sliding.now[1] += 60.0;
        let glass = pour(panel(DockSide::Bottom), CORNER, sliding, 1.0, 1.0);
        assert!(glass.fuse.neck.center[1] + glass.fuse.neck.half_size[1] > 1060.0);
        assert!((glass.fuse.dock.center[1] - 1091.0).abs() < 0.01);
        assert!((edges(glass.body)[3] - 986.0).abs() < 0.01, "the panel stays put");
    }
}

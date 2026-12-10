//! Colour and shape helpers on the CPU canvas.

use finder_render::primitives::{Canvas, ClipRect as RenderClip};
use shell_ui::RectF;

/// How much of a row (0..=1, eased) a pill centred on `pill_y` covers.
pub(crate) fn pill_overlap(row_top: f32, row_height: f32, pill_y: f32, pill_half_h: f32) -> f32 {
    if row_height <= 0.0 {
        return 0.0;
    }
    let overlap = ((row_top + row_height).min(pill_y + pill_half_h)
        - row_top.max(pill_y - pill_half_h))
    .max(0.0)
        / row_height;
    let t = ((overlap - 0.12) / 0.76).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) fn inset_rect(rect: RectF, amount: f32) -> RectF {
    RectF::new(
        rect.x + amount,
        rect.y + amount,
        (rect.width - amount * 2.0).max(1.0),
        (rect.height - amount * 2.0).max(1.0),
    )
}

pub(crate) fn with_alpha(argb: u32, factor: f32) -> u32 {
    let alpha = ((argb >> 24) & 0xFF) as f32 * factor.clamp(0.0, 1.0);
    ((alpha.round() as u32) << 24) | (argb & 0x00FF_FFFF)
}

pub(crate) fn color_argb(red: f32, green: f32, blue: f32, alpha: f32) -> u32 {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(alpha) << 24) | (channel(red) << 16) | (channel(green) << 8) | channel(blue)
}

pub(crate) fn straight_to_premul(argb: u32) -> u32 {
    let a = argb >> 24;
    let channel = |shift: u32| ((((argb >> shift) & 0xFF) * a + 127) / 255) << shift;
    (a << 24) | channel(16) | channel(8) | channel(0)
}

/// Mixes two straight-alpha colours, their alpha too.
pub(crate) fn mix_argb(from: u32, to: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    [24u32, 16, 8, 0].iter().fold(0, |out, &shift| {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        out | (((a + (b - a) * t).round() as u32) << shift)
    })
}

/// A shadow under `pane`, cast `drop` pixels down. The renderer leaves the inside of a shadow
/// empty for the pane to cover, so moving the whole shadow down would show a sliver of page
/// between the pane's bottom edge and its shadow; this lowers the shape's top instead, and
/// moves it down no further than the pane's edge still covers.
pub(crate) fn drop_shadow(
    canvas: &mut Canvas<'_>,
    pane: RectF,
    radius: f32,
    spread: f32,
    drop: f32,
    argb: u32,
) {
    let drop = drop.clamp(0.0, pane.height * 0.5);
    let low = RectF::new(pane.x, pane.y + drop, pane.width, pane.height - drop);
    canvas.draw_rounded_shadow(low, radius, spread, drop.min(1.0), argb);
}

/// Signed distance from (`px`, `py`) to a rounded rectangle, negative inside, with the
/// outward unit normal of the nearest edge.
pub(crate) fn rounded_rect_sdf(px: f32, py: f32, rect: RectF, radius: f32) -> (f32, f32, f32) {
    let (dx, dy) = (px - rect.center_x(), py - rect.center_y());
    let qx = dx.abs() - (rect.width * 0.5 - radius);
    let qy = dy.abs() - (rect.height * 0.5 - radius);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    let outside = (ox * ox + oy * oy).sqrt();
    let distance = outside + qx.max(qy).min(0.0) - radius;
    let (nx, ny) = if outside > 1e-4 {
        (ox / outside, oy / outside)
    } else if qx > qy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    (distance, nx.copysign(dx), ny.copysign(dy))
}

/// Fills where `distance` (in pixels, negative inside) puts a shape, with soft edges, inside
/// `bounds`.
pub(crate) fn fill_sdf(
    canvas: &mut Canvas<'_>,
    bounds: RectF,
    argb: u32,
    distance: impl Fn(f32, f32) -> f32,
) {
    let clip = RenderClip::from_rect_f(bounds).intersect(canvas.clip);
    if clip.is_empty() {
        return;
    }
    for y in clip.y0..clip.y1 {
        let py = y as f32 + 0.5;
        for x in clip.x0..clip.x1 {
            let coverage = (0.5 - distance(x as f32 + 0.5, py)).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(argb, coverage)));
            }
        }
    }
}

/// Raises the veil's opacity as the wallpaper's luminance works against the theme.
pub(crate) fn adaptive_veil(panel: u32, dark: bool, luma: Option<f32>) -> u32 {
    let Some(luma) = luma else {
        return panel;
    };
    let base = (panel >> 24) as f32 / 255.0;
    let (strength, ceiling) = if dark {
        (((luma - 0.3) / 0.6).clamp(0.0, 1.0), 0.72)
    } else {
        (((0.55 - luma) / 0.45).clamp(0.0, 1.0), 0.88)
    };
    let eased = strength * strength * (3.0 - 2.0 * strength);
    let alpha = base + (ceiling - base).max(0.0) * eased;
    ((alpha * 255.0).round() as u32) << 24 | (panel & 0x00FF_FFFF)
}

/// Mixes two straight-alpha colours channel by channel.
pub(crate) fn blend_straight(from: u32, to: u32, t: f32) -> u32 {
    let mut out = 0;
    for shift in [24u32, 16, 8, 0] {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        let v = if shift == 24 { a } else { a + (b - a) * t };
        out |= (v.round().clamp(0.0, 255.0) as u32) << shift;
    }
    out
}

/// A rounded rectangle lit from above: `top` fades to `bottom`.
pub(crate) fn fill_rounded_gradient(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    top: u32,
    bottom: u32,
) {
    let y0 = canvas.clip.y0.max(rect.y.floor() as i32);
    let y1 = canvas.clip.y1.min(rect.bottom().ceil() as i32);
    for y in y0..y1 {
        let t = ((y as f32 + 0.5 - rect.y) / rect.height.max(1.0)).clamp(0.0, 1.0);
        let mut line = canvas.with_clip(RenderClip::from_rect_f(RectF::new(
            rect.x.floor(),
            y as f32,
            rect.width.ceil() + 1.0,
            1.0,
        )));
        line.fill_rounded_rect(rect, radius, blend_straight(top, bottom, t));
    }
}

/// Paints `premul` over whatever lies outside the rounded corners of `rect`, so a bitmap
/// blitted into `rect` gets anti-aliased round corners on the given surface.
pub(crate) fn round_corners(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, premul: u32) {
    let clip = canvas.clip.intersect(RenderClip::from_rect_f(rect));
    let r = radius.ceil() as i32 + 1;
    let (left, right) = (rect.x.floor() as i32 + r, rect.right().ceil() as i32 - r);
    let (top, bottom) = (rect.y.floor() as i32 + r, rect.bottom().ceil() as i32 - r);
    for y in clip.y0.max(0)..clip.y1 {
        if y >= top && y < bottom {
            continue;
        }
        for x in clip.x0.max(0)..clip.x1 {
            if x >= left && x < right {
                continue;
            }
            let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
            let outside = (d + 0.5).clamp(0.0, 1.0);
            if outside > 0.0 {
                let index = y as usize * canvas.width + x as usize;
                canvas.pixels[index] = lerp_premul(canvas.pixels[index], premul, outside);
            }
        }
    }
}

pub(crate) fn lerp_premul(from: u32, to: u32, t: f32) -> u32 {
    let mut out = 0;
    for shift in [24u32, 16, 8, 0] {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        out |= ((a + (b - a) * t).round().clamp(0.0, 255.0) as u32) << shift;
    }
    out
}

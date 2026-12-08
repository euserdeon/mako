//! Liquid Glass drawn from the window's own pixels: the capsule and the liquid lens.

use finder_render::primitives::{Canvas, ClipRect as RenderClip};
use shell_core::GlassProfile;
use shell_ui::RectF;

use super::paint::{lerp_premul, mix_argb, rounded_rect_sdf, straight_to_premul, with_alpha};

/// Liquid Glass capsule drawn from the window's own pixels under it: a blur, a lens that pulls
/// the surroundings in along the bevel, a tint and a light rim. Runs only when the header
/// repaints, so an idle window costs nothing and no screen capture is involved.
pub(crate) fn glass_capsule(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    s: f32,
    glass: GlassProfile,
    tint: u32,
) {
    glass_panel(canvas, rect, rect.height * 0.5, s, glass, tint);
}

/// The same glass on a rounded rectangle of any corner radius: a card or a popover.
pub(crate) fn glass_panel(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    s: f32,
    glass: GlassProfile,
    tint: u32,
) {
    let blur = (glass.blur_radius.unwrap_or(1.2).clamp(0.0, 3.0) * 2.5 * s)
        .round()
        .max(1.0) as i32;
    let bevel = (glass.bevel_width.clamp(4.0, 40.0) * 0.32 * s).min(radius);
    let pull = bevel * 0.85 * glass.refraction_strength.clamp(0.0, 2.0);
    let margin = blur * 2 + pull.ceil() as i32 + 1;
    let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
    if bounds.is_empty() {
        return;
    }
    // Source window: the pill plus a margin, limited to pixels repainted in this frame.
    let sx0 = (bounds.x0 - margin).max(canvas.clip.x0).max(0);
    let sy0 = (bounds.y0 - margin).max(canvas.clip.y0).max(0);
    let sx1 = (bounds.x1 + margin)
        .min(canvas.clip.x1)
        .min(canvas.width as i32);
    let sy1 = (bounds.y1 + margin)
        .min(canvas.clip.y1)
        .min(canvas.height as i32);
    let (sw, sh) = ((sx1 - sx0) as usize, (sy1 - sy0) as usize);
    let mut planes = vec![[0f32; 4]; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            let px = canvas.pixels[(sy0 as usize + y) * canvas.width + sx0 as usize + x];
            planes[y * sw + x] = [24u32, 16, 8, 0].map(|shift| ((px >> shift) & 0xFF) as f32);
        }
    }
    for _ in 0..2 {
        box_blur(&mut planes, sw, sh, blur as usize, true);
        box_blur(&mut planes, sw, sh, blur as usize, false);
    }
    let sample = |x: f32, y: f32| -> [f32; 4] {
        let ix = (x - sx0 as f32).clamp(0.0, sw as f32 - 1.0) as usize;
        let iy = (y - sy0 as f32).clamp(0.0, sh as f32 - 1.0) as usize;
        planes[iy * sw + ix]
    };
    let tint_premul = straight_to_premul(tint);
    let tint_a = (tint >> 24) as f32 / 255.0;
    let tint_c = [24u32, 16, 8, 0].map(|shift| ((tint_premul >> shift) & 0xFF) as f32);
    let rim = glass.rim_light_intensity.clamp(0.0, 2.0);
    for y in bounds.y0..bounds.y1 {
        for x in bounds.x0..bounds.x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
            let coverage = (0.5 - d).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let edge = (1.0 + d / bevel).clamp(0.0, 1.0);
            let shift = edge * edge * pull;
            let mut c = sample(px + nx * shift, py + ny * shift);
            for (channel, tint) in c.iter_mut().zip(tint_c) {
                *channel = *channel * (1.0 - tint_a) + tint;
            }
            // Light from the upper left catches the bevel; the far side gets a faint glint.
            let light = (-0.55 * nx - 0.83 * ny).max(0.0);
            let glint = (0.55 * nx + 0.83 * ny).max(0.0) * 0.35;
            let highlight = (light + glint) * edge.powi(3) * 70.0 * rim;
            let alpha = c[0];
            for channel in &mut c[1..] {
                *channel = (*channel + highlight * (alpha / 255.0)).min(alpha);
            }
            let out = c
                .iter()
                .zip([24u32, 16, 8, 0])
                .fold(0u32, |acc, (v, shift)| {
                    acc | ((v.round().clamp(0.0, 255.0) as u32) << shift)
                });
            let index = y as usize * canvas.width + x as usize;
            canvas.pixels[index] = lerp_premul(canvas.pixels[index], out, coverage);
        }
    }
}

/// The thin rim of light along the edge of glass drawn by [`glass_panel`], `top` along the top
/// fading to `bottom` along the bottom. It follows exactly the glass's own outline (the
/// renderer's rim follows a squircle, which leaves a capsule's ends and a circle's rim off the
/// glass's edge).
pub(crate) fn glass_rim(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, top: u32, bottom: u32) {
    let bounds = RenderClip::from_rect_f(RectF::new(
        rect.x - 1.5,
        rect.y - 1.5,
        rect.width + 3.0,
        rect.height + 3.0,
    ))
    .intersect(canvas.clip);
    if bounds.is_empty() || rect.width <= 2.0 || rect.height <= 2.0 {
        return;
    }
    let radius = radius.clamp(0.0, rect.width.min(rect.height) * 0.5);
    // Inside this, a pixel is further than the rim's width from the edge.
    let (keep_x, keep_y) = (rect.width * 0.5 - radius.max(3.0), rect.height * 0.5 - 3.0);
    for y in bounds.y0..bounds.y1 {
        let py = y as f32 + 0.5;
        let color = mix_argb(top, bottom, (py - rect.y) / rect.height);
        if color >> 24 == 0 {
            continue;
        }
        let dy = (py - rect.center_y()).abs();
        for x in bounds.x0..bounds.x1 {
            let px = x as f32 + 0.5;
            if (px - rect.center_x()).abs() < keep_x && dy < keep_y {
                continue;
            }
            let (d, _, _) = rounded_rect_sdf(px, py, rect, radius);
            let ring = (1.0 - ((d + 0.55).abs() / 0.85)).clamp(0.0, 1.0);
            if ring > 0.0 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(color, ring)));
            }
        }
    }
}

/// A card's pane of glass, kept as it was drawn while the card stays where it is. Drawing the
/// whole card keeps the pane; repainting part of the card copies the kept pane back instead of
/// blurring what lies under it again, which keeps a button on the card cheap to animate. Any
/// other repaint draws the glass afresh and lets the kept pane go.
///
/// What lies under the card must not have changed when part of it is repainted: [`forget`]
/// the pane while anything moves under it.
///
/// [`forget`]: GlassKeep::forget
#[derive(Default)]
pub(crate) struct GlassKeep {
    kept: Option<KeptPane>,
}

/// A pane of glass as drawn: what it was drawn for, and its pixels over `region`.
struct KeptPane {
    key: PaneKey,
    region: RenderClip,
    pixels: Vec<u32>,
}

/// What a pane of glass was drawn for: its rectangle, corner, scale, tint, glass and frame.
#[derive(Clone, Copy, PartialEq)]
struct PaneKey {
    rect: RectF,
    radius: f32,
    s: f32,
    tint: u32,
    glass: GlassProfile,
    frame: (usize, usize),
}

impl GlassKeep {
    /// [`glass_panel`], or the pane kept from when the card was last drawn whole.
    pub(crate) fn panel(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        radius: f32,
        s: f32,
        glass: GlassProfile,
        tint: u32,
    ) {
        let key = PaneKey {
            rect,
            radius,
            s,
            tint,
            glass,
            frame: (canvas.width, canvas.height),
        };
        let frame = RenderClip::from_rect_f(RectF::new(
            0.0,
            0.0,
            canvas.width as f32,
            canvas.height as f32,
        ));
        let region = RenderClip::from_rect_f(rect).intersect(frame);
        let part = canvas.clip.intersect(region);
        if part.is_empty() {
            return;
        }
        let whole = part == region;
        if !whole
            && let Some(kept) = self
                .kept
                .as_ref()
                .filter(|kept| kept.key == key && kept.region == region)
        {
            let kept_width = (region.x1 - region.x0) as usize;
            let width = (part.x1 - part.x0) as usize;
            for y in part.y0..part.y1 {
                let from = (y - region.y0) as usize * kept_width + (part.x0 - region.x0) as usize;
                let to = y as usize * canvas.width + part.x0 as usize;
                canvas.pixels[to..to + width].copy_from_slice(&kept.pixels[from..from + width]);
            }
            return;
        }
        glass_panel(canvas, rect, radius, s, glass, tint);
        self.kept = whole.then(|| {
            let mut pixels = Vec::with_capacity(
                (region.x1 - region.x0) as usize * (region.y1 - region.y0) as usize,
            );
            for y in region.y0..region.y1 {
                let row = y as usize * canvas.width;
                pixels.extend_from_slice(
                    &canvas.pixels[row + region.x0 as usize..row + region.x1 as usize],
                );
            }
            KeptPane {
                key,
                region,
                pixels,
            }
        });
    }

    /// Lets the kept pane go: what lies under the card is changing.
    pub(crate) fn forget(&mut self) {
        self.kept = None;
    }
}

/// The slider's liquid knob: a clear lens over the window's own pixels. The centre magnifies
/// what lies beneath, the rim bends the surroundings in with a slight RGB split, light rakes
/// the upper left edge, and a soft inner shadow along the bottom gives it thickness.
/// The pixels a liquid lens refracts, copied (with a margin for the rim's pull) before
/// anything belonging to the knob itself is painted.
pub(crate) struct LensSource {
    pub(crate) sx0: i32,
    pub(crate) sy0: i32,
    pub(crate) sw: usize,
    pub(crate) sh: usize,
    pub(crate) planes: Vec<[f32; 4]>,
}

impl LensSource {
    pub(crate) fn capture(canvas: &Canvas<'_>, rect: RectF) -> Self {
        let margin = (rect.height * 0.6).ceil() as i32 + 2;
        let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
        let sx0 = (bounds.x0 - margin).max(canvas.clip.x0).max(0);
        let sy0 = (bounds.y0 - margin).max(canvas.clip.y0).max(0);
        let sx1 = (bounds.x1 + margin)
            .min(canvas.clip.x1)
            .min(canvas.width as i32);
        let sy1 = (bounds.y1 + margin)
            .min(canvas.clip.y1)
            .min(canvas.height as i32);
        let (sw, sh) = ((sx1 - sx0).max(0) as usize, (sy1 - sy0).max(0) as usize);
        let mut planes = vec![[0f32; 4]; sw * sh];
        for y in 0..sh {
            for x in 0..sw {
                let px = canvas.pixels[(sy0 as usize + y) * canvas.width + sx0 as usize + x];
                planes[y * sw + x] = [24u32, 16, 8, 0].map(|shift| ((px >> shift) & 0xFF) as f32);
            }
        }
        Self {
            sx0,
            sy0,
            sw,
            sh,
            planes,
        }
    }
}

pub(crate) fn liquid_lens(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    source: LensSource,
    s: f32,
    glass: GlassProfile,
    dark: bool,
) {
    let radius = rect.height.min(rect.width) * 0.5;
    let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
    let LensSource {
        sx0,
        sy0,
        sw,
        sh,
        mut planes,
    } = source;
    if bounds.is_empty() || radius < 1.0 || sw == 0 || sh == 0 {
        return;
    }
    // Clear glass: no frost at the default blur, a touch only when the user raises it.
    let frost = ((glass.blur_radius.unwrap_or(1.2).clamp(0.0, 3.0) - 1.5).max(0.0) * 0.5 * s)
        .round() as usize;
    if frost > 0 {
        box_blur(&mut planes, sw, sh, frost, true);
        box_blur(&mut planes, sw, sh, frost, false);
    }
    let sample = |x: f32, y: f32| -> [f32; 4] {
        // Bilinear, so the magnified track stays smooth.
        let fx = (x - sx0 as f32 - 0.5).clamp(0.0, sw as f32 - 1.001);
        let fy = (y - sy0 as f32 - 0.5).clamp(0.0, sh as f32 - 1.001);
        let (ix, iy) = (fx as usize, fy as usize);
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let (x1, y1) = ((ix + 1).min(sw - 1), (iy + 1).min(sh - 1));
        let mut out = [0f32; 4];
        for (c, value) in out.iter_mut().enumerate() {
            let top = planes[iy * sw + ix][c] * (1.0 - tx) + planes[iy * sw + x1][c] * tx;
            let bottom = planes[y1 * sw + ix][c] * (1.0 - tx) + planes[y1 * sw + x1][c] * tx;
            *value = top * (1.0 - ty) + bottom * ty;
        }
        out
    };
    let refraction = glass.refraction_strength.clamp(0.0, 2.0);
    let dispersion = glass.chromatic_dispersion.clamp(0.0, 1.0);
    let rim = glass.rim_light_intensity.clamp(0.0, 2.0);
    let (cx, cy) = (rect.center_x(), rect.center_y());
    let magnify = 1.0 / (1.0 + 0.22 * refraction);
    let bend = radius * 0.55 * refraction;
    let (lx, ly) = (-0.48f32, -0.88f32);
    let tint = if dark { 0.06 } else { 0.10 };
    for y in bounds.y0..bounds.y1 {
        for x in bounds.x0..bounds.x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
            let coverage = (0.5 - d).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            // 0 at the rim, 1 a radius inside: a curved glass profile.
            let depth = (-d / radius).clamp(0.0, 1.0);
            let edge = 1.0 - depth;
            let curve = edge * edge * edge;
            // Magnify towards the centre, then let the rim pull the outside in.
            let mx = cx + (px - cx) * magnify;
            let my = cy + (py - cy) * magnify;
            let push = curve * bend;
            let split = curve * dispersion * radius * 0.18;
            let r = sample(mx + nx * (push + split), my + ny * (push + split));
            let g = sample(mx + nx * push, my + ny * push);
            let b = sample(mx + nx * (push - split), my + ny * (push - split));
            let mut c = [g[0], r[1], g[2], b[3]];
            // Glass body: a faint white lift, brighter towards the rim (Fresnel).
            let lift = tint + edge.powi(4) * 0.12;
            for channel in &mut c[1..] {
                *channel += (255.0 - *channel) * lift;
            }
            c[0] = c[0] + (255.0 - c[0]) * (tint + edge.powi(4) * 0.18);
            // A gentle specular arc on the lit edge and a faint glint opposite (thin and
            // translucent, like light caught in the rim rather than painted on), inner shadow
            // below.
            let facing = (nx * lx + ny * ly).max(0.0);
            let behind = (-(nx * lx + ny * ly)).max(0.0);
            let spec = (facing.powi(4) * edge.powi(9) * 0.42
                + behind.powi(3) * edge.powi(10) * 0.14)
                * rim;
            // No inner shadow: clear glass doesn't darken its lower edge, it only bends light.
            for channel in &mut c[1..] {
                *channel = (*channel + 255.0 * spec).min(255.0);
            }
            c[0] = c[0].max(255.0 * spec.min(1.0));
            let alpha = c[0];
            for channel in &mut c[1..] {
                *channel = channel.min(alpha);
            }
            let out = c
                .iter()
                .zip([24u32, 16, 8, 0])
                .fold(0u32, |acc, (v, shift)| {
                    acc | ((v.round().clamp(0.0, 255.0) as u32) << shift)
                });
            let index = y as usize * canvas.width + x as usize;
            canvas.pixels[index] = lerp_premul(canvas.pixels[index], out, coverage);
        }
    }
}

/// One box-blur pass with clamped edges over interleaved premultiplied channels.
pub(crate) fn box_blur(planes: &mut [[f32; 4]], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: usize, i: usize| {
        if horizontal {
            line * w + i
        } else {
            i * w + line
        }
    };
    let mut row = vec![[0f32; 4]; len];
    let norm = 1.0 / (2 * r + 1) as f32;
    for line in 0..lines {
        for (i, value) in row.iter_mut().enumerate() {
            *value = planes[at(line, i)];
        }
        let mut sum = [0f32; 4];
        for k in 0..=2 * r {
            let v = row[k.saturating_sub(r).min(len - 1)];
            for c in 0..4 {
                sum[c] += v[c];
            }
        }
        for i in 0..len {
            planes[at(line, i)] = sum.map(|v| v * norm);
            let add = row[(i + r + 1).min(len - 1)];
            let sub = row[i.saturating_sub(r)];
            for c in 0..4 {
                sum[c] += add[c] - sub[c];
            }
        }
    }
}

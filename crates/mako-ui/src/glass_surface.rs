//! Window-internal Liquid Glass capsules, popovers, and liquid lenses drawn over the window's
//! own pixels (preserved verbatim from Mako Settings' Golden Gate glass optics).

use std::cell::RefCell;

use shell_core::{DockThemeMode, GlassProfile};

use crate::canvas::{Canvas, ClipRect as RenderClip};
use crate::color::{lerp_premul, straight_to_premul};
use crate::geom::RectF;
use crate::sdf::rounded_rect_sdf;

#[derive(Default)]
struct GlassScratch {
    planes: Vec<[f32; 4]>,
    row: Vec<[f32; 4]>,
    source: Vec<[f32; 4]>,
    sums: Vec<[f32; 4]>,
}

thread_local! {
    static GLASS_SCRATCH: RefCell<GlassScratch> = RefCell::new(GlassScratch::default());
}

fn fill_planes(dst: &mut Vec<[f32; 4]>, pixels: &[u32], width: usize, window: RenderClip) -> (usize, usize) {
    let sw = (window.x1 - window.x0).max(0) as usize;
    let sh = (window.y1 - window.y0).max(0) as usize;
    dst.clear();
    dst.resize(sw * sh, [0f32; 4]);
    for y in 0..sh {
        let row = (window.y0 as usize + y) * width + window.x0 as usize;
        for (plane, &px) in dst[y * sw..][..sw].iter_mut().zip(&pixels[row..row + sw]) {
            *plane = [24u32, 16, 8, 0].map(|shift| ((px >> shift) & 0xFF) as f32);
        }
    }
    (sw, sh)
}

fn blur_planes_in_place(planes: &mut [[f32; 4]], sw: usize, sh: usize, blur: usize, scratch: &mut GlassScratch) {
    for _ in 0..2 {
        box_blur_with_scratch(planes, sw, sh, blur, true, &mut scratch.row, &mut scratch.source, &mut scratch.sums);
        box_blur_with_scratch(planes, sw, sh, blur, false, &mut scratch.row, &mut scratch.source, &mut scratch.sums);
    }
}

/// Liquid Glass capsule drawn from the window's own pixels under it: a blur, a lens that pulls
/// the surroundings in along the bevel, a tint and a light rim.
pub fn glass_capsule(canvas: &mut Canvas<'_>, rect: RectF, s: f32, glass: GlassProfile, tint: u32) {
    glass_panel(canvas, rect, rect.height * 0.5, s, glass, tint);
}

/// How far from a pane of glass the pixels it shows bent and blurred may be.
pub(crate) fn glass_margin(radius: f32, s: f32, glass: GlassProfile) -> i32 {
    let pull = bevel_of(radius, s, glass) * 0.85 * glass.refraction_strength.clamp(0.0, 2.0);
    frost_radius(s, glass) * 2 + pull.ceil() as i32 + 1
}

/// The same glass on a rounded rectangle of any corner radius: a card or a popover.
pub fn glass_panel(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    s: f32,
    glass: GlassProfile,
    tint: u32,
) {
    let blur = frost_radius(s, glass);
    let margin = glass_margin(radius, s, glass);
    let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
    if bounds.is_empty() {
        return;
    }
    // Source window: the pill plus a margin, limited to pixels repainted in this frame.
    let window = RenderClip {
        x0: bounds.x0 - margin,
        y0: bounds.y0 - margin,
        x1: bounds.x1 + margin,
        y1: bounds.y1 + margin,
    }
    .intersect(canvas.clip)
    .intersect(RenderClip::from_size(canvas.width, canvas.height));
    GLASS_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        let mut planes = std::mem::take(&mut scratch.planes);
        let (sw, sh) = fill_planes(&mut planes, canvas.pixels, canvas.width, window);
        // Over one flat colour the blur gives that colour back.
        let flat = planes.split_first().is_none_or(|(first, rest)| rest.iter().all(|plane| plane == first));
        if !flat {
            blur_planes_in_place(&mut planes, sw, sh, blur as usize, &mut scratch);
        }
        let frost = Frost {
            window,
            blur,
            planes,
        };
        frost.shade(canvas, rect, radius, s, glass, tint);
        scratch.planes = frost.planes;
    });
}

/// `v.round().clamp(0.0, 255.0) as u32` for every `v`, without the library call `round`
/// costs: from a half up, adding a half and dropping the fraction rounds the same.
#[inline]
fn byte(v: f32) -> u32 {
    let v = v.clamp(0.0, 255.0);
    if v < 0.5 { 0 } else { (v + 0.5) as u32 }
}

/// How far the glass blurs what is under it, in pixels.
fn frost_radius(s: f32, glass: GlassProfile) -> i32 {
    (glass.blur_radius.unwrap_or(1.2).clamp(0.0, 3.0) * 2.5 * s)
        .round()
        .max(1.0) as i32
}

/// `tint` at the tone the glass is set to: all of it at the theme's own, less below it, down to a
/// little under a half (the text on it keeps its colour, and has to read), and more above it.
fn toned(tint: u32, glass: GlassProfile) -> u32 {
    let Some(tone) = glass.tint_level else {
        return tint;
    };
    let parts = [16, 8, 0].map(|shift| ((tint >> shift) & 0xFF) as f32);
    let dark = 0.2126 * parts[0] + 0.7152 * parts[1] + 0.0722 * parts[2] < 128.0;
    let mode = if dark {
        DockThemeMode::Dark
    } else {
        DockThemeMode::Light
    };
    let default = mode.default_tint_level();
    let alpha = (tint >> 24) as f32;
    let alpha = if tone <= default {
        alpha * (0.45 + 0.55 * (tone / default).max(0.0))
    } else {
        alpha + (255.0 - alpha) * ((tone - default) / (1.0 - default)).min(1.0)
    };
    byte(alpha) << 24 | (tint & 0x00FF_FFFF)
}

/// How wide the glass's bevel is, along which it bends what is under it.
fn bevel_of(radius: f32, s: f32, glass: GlassProfile) -> f32 {
    (glass.bevel_width.clamp(4.0, 40.0) * 0.32 * s).min(radius)
}

/// What lies under a pane of glass, blurred, over `window` of the frame. Kept while the page
/// under a card stays put, it lets the card be drawn anywhere over it without blurring again.
pub struct Frost {
    window: RenderClip,
    blur: i32,
    planes: Vec<[f32; 4]>,
}

impl Frost {
    /// Blurs `window` of `pixels`, `width` by `height`, by `blur`.
    fn of(pixels: &[u32], width: usize, height: usize, window: RenderClip, blur: i32) -> Self {
        let window = window.intersect(RenderClip::from_size(width, height));
        let mut planes = Vec::new();
        let (sw, sh) = fill_planes(&mut planes, pixels, width, window);
        GLASS_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            blur_planes_in_place(&mut planes, sw, sh, blur as usize, &mut scratch);
        });
        Self {
            window,
            blur,
            planes,
        }
    }

    /// What lies under `rect` of `pixels`, as the glass at scale `s` blurs it, kept for a card
    /// moving over a page that stays put.
    pub fn under(
        pixels: &[u32],
        width: usize,
        height: usize,
        rect: RectF,
        s: f32,
        glass: GlassProfile,
    ) -> Self {
        let window = RenderClip::from_rect_f(rect);
        Self::of(pixels, width, height, window, frost_radius(s, glass))
    }

    /// Lays the pane of glass over `rect` of `canvas`, tinted `tint`, from this blur.
    fn shade(
        &self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        radius: f32,
        s: f32,
        glass: GlassProfile,
        tint: u32,
    ) {
        let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
        let (sx0, sy0) = (self.window.x0, self.window.y0);
        let (sw, sh) = (
            (self.window.x1 - sx0) as usize,
            (self.window.y1 - sy0) as usize,
        );
        if bounds.is_empty() || sw == 0 || sh == 0 {
            return;
        }
        let bevel = bevel_of(radius, s, glass);
        let pull = bevel * 0.85 * glass.refraction_strength.clamp(0.0, 2.0);
        let planes = &self.planes;
        let sample = |x: f32, y: f32| -> [f32; 4] {
            let ix = (x - sx0 as f32).clamp(0.0, sw as f32 - 1.0) as usize;
            let iy = (y - sy0 as f32).clamp(0.0, sh as f32 - 1.0) as usize;
            planes[iy * sw + ix]
        };
        let tint = toned(tint, glass);
        let tint_premul = straight_to_premul(tint);
        let tint_a = (tint >> 24) as f32 / 255.0;
        let tint_c = [24u32, 16, 8, 0].map(|shift| ((tint_premul >> shift) & 0xFF) as f32);
        let rim = glass.rim_light_intensity.clamp(0.0, 2.0);
        // Deep inside, a pixel past the bevel by a whole pixel or more is the tinted blur
        // alone: the same sums as below with no pull and no light, so the same pixel, sooner.
        let (cx, cy) = (rect.center_x(), rect.center_y());
        let (half_w, half_h) = (rect.width * 0.5, rect.height * 0.5);
        let span = tidal_glass::math::continuous_corner_span(
            tidal_glass::math::Vec2::new(half_w, half_h),
            radius,
        );
        let deep = bevel.max(0.5) + 1.0;
        let keep = 1.0 - tint_a;
        let shade = |c: &mut [f32; 4]| {
            for (channel, tint) in c.iter_mut().zip(tint_c) {
                *channel = *channel * keep + tint;
            }
        };
        let pack = |c: [f32; 4]| byte(c[0]) << 24 | byte(c[1]) << 16 | byte(c[2]) << 8 | byte(c[3]);
        for y in bounds.y0..bounds.y1 {
            let py = y as f32 + 0.5;
            let dy = (py - cy).abs();
            // Clear of the corners' rounding on this row, how far from the middle stays deep.
            let reach = if dy <= half_h - span - 1.0 {
                half_w - deep
            } else {
                half_w - (span + 1.0).max(deep)
            };
            // The deep run of this row, `[deep_x0, deep_x1)`, inside the bounds.
            let (deep_x0, deep_x1) = if dy <= half_h - deep && reach >= 0.0 {
                let x0 = (cx - reach - 0.5).ceil() as i32;
                let x1 = (cx + reach - 0.5).floor() as i32 + 1;
                (
                    x0.clamp(bounds.x0, bounds.x1),
                    x1.clamp(bounds.x0, bounds.x1),
                )
            } else {
                (bounds.x1, bounds.x1)
            };
            let (deep_x0, deep_x1) = (deep_x0, deep_x1.max(deep_x0));
            if deep_x0 < deep_x1 {
                // As `sample` takes the middle of the pixel, this pixel of the blur.
                let iy = (y - sy0).clamp(0, sh as i32 - 1) as usize;
                let source = &planes[iy * sw..][..sw];
                let row = y as usize * canvas.width;
                for x in deep_x0..deep_x1 {
                    let c = source[(x - sx0).clamp(0, sw as i32 - 1) as usize];
                    let alpha = c[0] * keep + tint_c[0];
                    canvas.pixels[row + x as usize] = byte(alpha) << 24
                        | byte((c[1] * keep + tint_c[1]).min(alpha)) << 16
                        | byte((c[2] * keep + tint_c[2]).min(alpha)) << 8
                        | byte((c[3] * keep + tint_c[3]).min(alpha));
                }
            }
            for x in (bounds.x0..deep_x0).chain(deep_x1..bounds.x1) {
                let px = x as f32 + 0.5;
                let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
                let coverage = (0.5 - d).clamp(0.0, 1.0);
                if coverage <= 0.0 {
                    continue;
                }
                let edge = (1.0 + d / bevel).clamp(0.0, 1.0);
                let shift = edge * edge * pull;
                let mut c = sample(px + nx * shift, py + ny * shift);
                shade(&mut c);
                // Light from the upper left catches the bevel; the far side gets a faint glint.
                let light = (-0.55 * nx - 0.83 * ny).max(0.0);
                let glint = (0.55 * nx + 0.83 * ny).max(0.0) * 0.35;
                let highlight = (light + glint) * edge.powi(3) * 70.0 * rim;
                let alpha = c[0];
                for channel in &mut c[1..] {
                    *channel = (*channel + highlight * (alpha / 255.0)).min(alpha);
                }
                let index = y as usize * canvas.width + x as usize;
                canvas.pixels[index] = lerp_premul(canvas.pixels[index], pack(c), coverage);
            }
        }
    }
}

/// The thin rim of light along the edge of glass drawn by [`glass_panel`], `top` along the top
/// fading to `bottom` along the bottom. Delegates to [`Canvas::stroke_rounded_rect_specular`] so
/// every glass surface shares the exact same continuous squircle rim rasterizer.
#[inline]
pub fn glass_rim(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, top: u32, bottom: u32) {
    canvas.stroke_rounded_rect_specular(rect, radius, top, bottom);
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
pub struct GlassKeep {
    kept: Option<KeptPane>,
    /// The page under a card being carried, blurred once while it stays put.
    page: Option<Frost>,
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
    pub fn panel(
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
        match &self.page {
            Some(page) if page.blur == frost_radius(s, glass) => {
                page.shade(canvas, rect, radius, s, glass, tint);
            }
            _ => glass_panel(canvas, rect, radius, s, glass, tint),
        }
        let mut reused = self.kept.take().map_or_else(Vec::new, |k| k.pixels);
        self.kept = whole.then(|| {
            let need = (region.x1 - region.x0) as usize * (region.y1 - region.y0) as usize;
            reused.clear();
            reused.reserve(need.saturating_sub(reused.capacity()));
            for y in region.y0..region.y1 {
                let row = y as usize * canvas.width;
                reused.extend_from_slice(
                    &canvas.pixels[row + region.x0 as usize..row + region.x1 as usize],
                );
            }
            KeptPane {
                key,
                region,
                pixels: reused,
            }
        });
    }

    /// Lets the kept pane go: what lies under the card is changing.
    pub fn forget(&mut self) {
        self.kept = None;
        self.page = None;
    }

    /// Draws the pane from `page` until [`let_page_go`] or [`forget`]: the page under a card
    /// being carried, blurred once, so each step of the card only lays the glass.
    ///
    /// [`let_page_go`]: GlassKeep::let_page_go
    /// [`forget`]: GlassKeep::forget
    pub fn hold_page(&mut self, page: Frost) {
        self.page = Some(page);
    }

    /// Whether a page is held to draw the pane from.
    pub fn holds_page(&self) -> bool {
        self.page.is_some()
    }

    /// Draws the pane from what lies under it again, as when it is not carried.
    pub fn let_page_go(&mut self) {
        self.page = None;
    }
}

/// The pixels a liquid lens refracts, copied before anything belonging to the knob is painted.
pub struct LensSource {
    pub sx0: i32,
    pub sy0: i32,
    pub sw: usize,
    pub sh: usize,
    pub planes: Vec<[f32; 4]>,
}

impl LensSource {
    pub fn capture(canvas: &Canvas<'_>, rect: RectF) -> Self {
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

/// A clear refracting Liquid Glass lens over the window's own pixels.
pub fn liquid_lens(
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
    let frost = ((glass.blur_radius.unwrap_or(1.2).clamp(0.0, 3.0) - 1.5).max(0.0) * 0.5 * s)
        .round() as usize;
    if frost > 0 {
        GLASS_SCRATCH.with(|cell| {
            let mut scratch = cell.borrow_mut();
            let GlassScratch {
                row, source, sums, ..
            } = &mut *scratch;
            box_blur_with_scratch(&mut planes, sw, sh, frost, true, row, source, sums);
            box_blur_with_scratch(&mut planes, sw, sh, frost, false, row, source, sums);
        });
    }
    let sample = |x: f32, y: f32| -> [f32; 4] {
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
            let depth = (-d / radius).clamp(0.0, 1.0);
            let edge = 1.0 - depth;
            let curve = edge * edge * edge;
            let mx = cx + (px - cx) * magnify;
            let my = cy + (py - cy) * magnify;
            let push = curve * bend;
            let split = curve * dispersion * radius * 0.18;
            let r = sample(mx + nx * (push + split), my + ny * (push + split));
            let g = sample(mx + nx * push, my + ny * push);
            let b = sample(mx + nx * (push - split), my + ny * (push - split));
            let mut c = [g[0], r[1], g[2], b[3]];
            let lift = tint + edge.powi(4) * 0.12;
            for channel in &mut c[1..] {
                *channel += (255.0 - *channel) * lift;
            }
            c[0] = c[0] + (255.0 - c[0]) * (tint + edge.powi(4) * 0.18);
            let facing = (nx * lx + ny * ly).max(0.0);
            let behind = (-(nx * lx + ny * ly)).max(0.0);
            let spec = (facing.powi(4) * edge.powi(9) * 0.42
                + behind.powi(3) * edge.powi(10) * 0.14)
                * rim;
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
pub fn box_blur(planes: &mut [[f32; 4]], w: usize, h: usize, r: usize, horizontal: bool) {
    GLASS_SCRATCH.with(|cell| {
        let mut scratch = cell.borrow_mut();
        let GlassScratch {
            row, source, sums, ..
        } = &mut *scratch;
        box_blur_with_scratch(planes, w, h, r, horizontal, row, source, sums);
    });
}

#[allow(clippy::too_many_arguments)]
fn box_blur_with_scratch(
    planes: &mut [[f32; 4]],
    w: usize,
    h: usize,
    r: usize,
    horizontal: bool,
    row: &mut Vec<[f32; 4]>,
    source: &mut Vec<[f32; 4]>,
    sums: &mut Vec<[f32; 4]>,
) {
    if w == 0 || h == 0 {
        return;
    }
    let norm = 1.0 / (2 * r + 1) as f32;
    if horizontal {
        row.resize(w, [0f32; 4]);
        let row = &mut row[..w];
        for line in planes.chunks_exact_mut(w).take(h) {
            row.copy_from_slice(line);
            let mut sum = [0f32; 4];
            for k in 0..=2 * r {
                let v = row[k.saturating_sub(r).min(w - 1)];
                for c in 0..4 {
                    sum[c] += v[c];
                }
            }
            for (i, out) in line.iter_mut().enumerate() {
                *out = sum.map(|v| v * norm);
                let add = row[(i + r + 1).min(w - 1)];
                let sub = row[i.saturating_sub(r)];
                for c in 0..4 {
                    sum[c] += add[c] - sub[c];
                }
            }
        }
        return;
    }
    // Down every column at once, a row at a time, from a copy: each column's sums are the
    // same, in the same order, as going down it alone, and the rows are read in a line.
    source.clear();
    source.extend_from_slice(&planes[..w * h]);
    sums.clear();
    sums.resize(w, [0f32; 4]);
    let sums = &mut sums[..w];
    for k in 0..=2 * r {
        let from = k.saturating_sub(r).min(h - 1) * w;
        for (sum, v) in sums.iter_mut().zip(&source[from..from + w]) {
            for c in 0..4 {
                sum[c] += v[c];
            }
        }
    }
    for (i, line) in planes.chunks_exact_mut(w).take(h).enumerate() {
        let add = &source[(i + r + 1).min(h - 1) * w..][..w];
        let sub = &source[i.saturating_sub(r) * w..][..w];
        for (((out, sum), add), sub) in line.iter_mut().zip(&mut *sums).zip(add).zip(sub) {
            *out = sum.map(|v| v * norm);
            for c in 0..4 {
                sum[c] += add[c] - sub[c];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use shell_core::GlassProfile;

    use super::{box_blur, byte, glass_panel};
    use crate::canvas::{Canvas, ClipRect as RenderClip};
    use crate::color::{lerp_premul, straight_to_premul};
    use crate::geom::RectF;
    use crate::sdf::rounded_rect_sdf;

    /// The pane of glass as it was first written, every pixel by the whole sum, to hold the
    /// faster one to.
    fn glass_panel_every_pixel(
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
            box_blur_by_lines(&mut planes, sw, sh, blur as usize, true);
            box_blur_by_lines(&mut planes, sw, sh, blur as usize, false);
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

    /// Less tone, clearer glass inside the windows too, and as ever at the theme's own.
    #[test]
    fn a_pane_of_glass_follows_the_tone() {
        let alpha = |tint: u32, tone: Option<f32>| {
            let glass = GlassProfile {
                tint_level: tone,
                ..GlassProfile::default()
            };
            super::toned(tint, glass) >> 24
        };
        for (tint, default) in [(0xB4_FAFAFC, 0.12), (0xB8_2C2C30, 0.055)] {
            assert_eq!(alpha(tint, None), tint >> 24);
            assert_eq!(alpha(tint, Some(default)), tint >> 24);
            let steps = [0.01, default, 0.3, 0.6, 1.0].map(|tone| alpha(tint, Some(tone)));
            assert!(
                steps.windows(2).all(|two| two[1] > two[0] + 10),
                "{steps:?}"
            );
            assert!(steps[0] > 70 && steps[4] == 255, "{steps:?}");
        }
    }

    #[test]
    fn a_pane_of_glass_is_the_same_to_the_bit_as_drawing_every_pixel_whole() {
        let (w, h) = (180usize, 140usize);
        let page: Vec<u32> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as u32, (i / w) as u32);
                0xFF00_0000 | ((x * 7 + y * 3) % 256) << 16 | ((x * y) % 256) << 8 | (y * 5 % 256)
            })
            .collect();
        let glass = GlassProfile::default();
        let tint = 0xDE_F6F6F8;
        let cases = [
            (RectF::new(20.3, 14.7, 120.0, 96.5), 16.0, 1.0),
            (RectF::new(10.0, 10.0, 150.0, 110.0), 24.0, 1.5),
            (RectF::new(30.0, 40.0, 90.0, 30.0), 15.0, 2.0),
            (RectF::new(5.5, 6.5, 60.0, 60.0), 0.2, 1.0),
            (RectF::new(40.0, 20.0, 100.0, 100.0), 50.0, 1.25),
        ];
        for (rect, radius, s) in cases {
            for clip in [
                None,
                Some(RenderClip::from_rect_f(RectF::new(50.0, 30.0, 70.0, 60.0))),
            ] {
                let (mut fast, mut whole) = (page.clone(), page.clone());
                for (pixels, every) in [(&mut fast, false), (&mut whole, true)] {
                    let mut canvas = Canvas::new(pixels, w, h);
                    let mut canvas = match clip {
                        Some(clip) => canvas.with_clip(clip),
                        None => canvas.with_clip(RenderClip::from_rect_f(RectF::new(
                            0.0, 0.0, w as f32, h as f32,
                        ))),
                    };
                    if every {
                        glass_panel_every_pixel(&mut canvas, rect, radius, s, glass, tint);
                    } else {
                        glass_panel(&mut canvas, rect, radius, s, glass, tint);
                    }
                }
                let differ = fast.iter().zip(&whole).filter(|(a, b)| a != b).count();
                assert_eq!(differ, 0, "{rect:?} radius {radius} at {s}x, clip {clip:?}");
            }
        }
    }

    /// The blur as it was first written, a line at a time, to hold the faster one to.
    fn box_blur_by_lines(planes: &mut [[f32; 4]], w: usize, h: usize, r: usize, horizontal: bool) {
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

    #[test]
    fn a_byte_rounds_as_round_does_on_every_float_near_a_half() {
        let mut values = vec![f32::NAN, f32::INFINITY, -f32::INFINITY, -0.0, 0.0, 1e-30];
        for k in -2..300 {
            let half = (k as f32 + 0.5).to_bits();
            values.extend((half - 64..half + 64).map(f32::from_bits));
            values.push(k as f32);
        }
        for v in values {
            let round = v.round().clamp(0.0, 255.0) as u32;
            assert_eq!(byte(v), round, "{v:e}");
        }
    }

    #[test]
    fn the_blur_is_the_same_to_the_bit_as_going_a_line_at_a_time() {
        let mut seed = 0x2545_F491u32;
        for (w, h, r) in [(1, 1, 3), (7, 3, 1), (3, 9, 4), (64, 41, 6), (130, 97, 15)] {
            let planes: Vec<[f32; 4]> = (0..w * h)
                .map(|_| {
                    [0; 4].map(|_: u8| {
                        seed ^= seed << 13;
                        seed ^= seed >> 17;
                        seed ^= seed << 5;
                        (seed & 0xFF) as f32
                    })
                })
                .collect();
            for horizontal in [true, false] {
                let (mut fast, mut slow) = (planes.clone(), planes.clone());
                for _ in 0..2 {
                    box_blur(&mut fast, w, h, r, horizontal);
                    box_blur_by_lines(&mut slow, w, h, r, horizontal);
                }
                let same = fast
                    .iter()
                    .zip(&slow)
                    .all(|(a, b)| a.map(f32::to_bits) == b.map(f32::to_bits));
                assert!(same, "{w}x{h}, radius {r}, horizontal {horizontal}");
            }
        }
    }

    #[test]
    fn one_flat_colour_blurs_to_itself() {
        let colour = [255.0_f32, 31.0, 127.0, 243.0];
        let mut planes = vec![colour; 40 * 30];
        super::blur_planes_in_place(&mut planes, 40, 30, 6, &mut super::GlassScratch::default());
        assert!(planes.iter().flatten().zip(colour.iter().cycle()).all(|(a, b)| (a - b).abs() < 0.01));
    }
}

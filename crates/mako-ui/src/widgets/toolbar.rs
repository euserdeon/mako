//! macOS 27 (Golden Gate) toolbar items, shared by every Mako app with a toolbar: the glass of a
//! capsule, its cells, the pill under a selected or hovered cell, the line between neighbours,
//! glyphs sized by their ink, segmented controls, buttons and the search field.
//!
//! Measured on Finder captures of macOS 27 in both themes (MacStories and Six Colors reviews, at
//! 1.28 px a point, the scale fixed by a MacBook screen 1512 pt wide in the same set):
//! items 36 pt tall, cells 36 pt wide, 9 pt between groups, segments 39 pt with a selected pill
//! of 35 x 28 pt, a divider 19.5 pt tall, the title 14 pt bold and glyph ink as in [`ink_dip`].

use std::cell::RefCell;

use shell_core::GlassProfile;

use crate::canvas::{Canvas, ClipRect};
use crate::color::{blend_premul_over, straight_to_premul, with_alpha};
use crate::geom::{RectF, inflate};
use crate::glass_surface::{LensSource, glass_margin, glass_panel, liquid_lens};
use crate::icons::{ToolbarIconAtlas, ToolbarIconKind};
use crate::sdf::rounded_rect_sdf;
use crate::text::{FontFace, TextEngine};
use crate::tokens::{ThemeTokens, ToolbarTokens, Typography};
use crate::widgets::button::{ButtonMotion, ButtonTone, GlassButtonLook, draw_glass_button};
use crate::widgets::segmented::PillMotion;
use crate::widgets::text_field::{SearchFieldLook, TextField, search_field_contents};

/// Toolbar geometry in DIPs.
pub struct ToolbarMetrics;

impl ToolbarMetrics {
    /// The toolbar band; items sit on its middle line, with the window's marbles.
    pub const HEIGHT: f32 = 52.0;
    /// An item's height: capsules, circles, search fields.
    pub const ITEM: f32 = 36.0;
    /// A button's cell in a capsule (a lone button is a circle this wide).
    pub const CELL: f32 = 36.0;
    /// Between two groups.
    pub const GAP: f32 = 9.0;
    /// A segment of an icon segmented control, and the track's inset at each end.
    pub const SEGMENT: f32 = 39.0;
    pub const SEGMENT_INSET: f32 = 1.5;
    /// The selected (or hovered) pill's inset from its cell: 35 x 28 in a 39 x 36 segment.
    pub const WELL_INSET_X: f32 = 2.0;
    pub const WELL_INSET_Y: f32 = 4.0;
    /// The line between neighbouring cells.
    pub const DIVIDER: f32 = 19.5;
    /// The window title beside the `< >` capsule, and the room before it.
    pub const TITLE: f32 = 14.0;
    pub const TITLE_GAP: f32 = 14.0;
    /// From the last item to the window's right edge.
    pub const EDGE: f32 = 10.0;

    /// `dip` at scale `s`, in whole pixels.
    pub fn px(dip: f32, s: f32) -> f32 {
        (dip * s).round()
    }
}

const SHADOW_SPREAD: f32 = 12.0;
const SHADOW_DROP: f32 = 2.0;

/// How far past an item, in DIPs, its glass draws (its shadow in light): a partial repaint
/// around an item must reach this far.
pub const SHADOW_REACH: f32 = SHADOW_SPREAD + SHADOW_DROP;

/// How wide or tall a toolbar glyph's ink is along its longer side, in DIPs.
pub fn ink_dip(kind: ToolbarIconKind) -> f32 {
    match kind {
        ToolbarIconKind::Back | ToolbarIconKind::Forward => 14.5,
        ToolbarIconKind::ViewIcons => 15.6,
        ToolbarIconKind::ViewList => 16.8,
        ToolbarIconKind::ViewColumns => 19.5,
        ToolbarIconKind::ViewGallery => 18.0,
        ToolbarIconKind::Share | ToolbarIconKind::Tag => 18.8,
        ToolbarIconKind::More => 14.8,
        ToolbarIconKind::Search => 17.0,
        ToolbarIconKind::PlusSmall => 15.0,
        ToolbarIconKind::Appearance => 16.0,
        ToolbarIconKind::CloseSmall => 12.0,
        ToolbarIconKind::ChevronDown
        | ToolbarIconKind::ChevronUp
        | ToolbarIconKind::ChevronRight => 9.0,
    }
}

/// The ink of a toolbar glyph, full or as a disabled item shows it.
pub fn toolbar_ink(tokens: &ThemeTokens, enabled: bool) -> u32 {
    let t = tokens.toolbar;
    if enabled {
        t.ink
    } else {
        with_alpha(t.ink, t.disabled)
    }
}

/// Draws `kind` centred on `(cx, cy)` with its ink at macOS 27's size for scale `s`.
pub fn draw_toolbar_glyph(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    kind: ToolbarIconKind,
    cx: f32,
    cy: f32,
    ink: u32,
    s: f32,
) {
    let size = (ink_dip(kind) * s).round().max(6.0) as u32;
    let mask = icons.fitted_mask(kind, size);
    canvas.blit_centered_mask(mask, cx, cy, ink);
}

/// The most pixels kept of the toolbars' glass, before and after it was drawn: 2 MB of them.
const KEPT_PIXELS_MAX: usize = 512 * 1024;

thread_local! {
    static KEPT_GLASS: RefCell<Vec<KeptGlass>> = const { RefCell::new(Vec::new()) };
}

/// The glass of a toolbar item as it was drawn, with what was under it then.
struct KeptGlass {
    key: (RectF, f32, GlassProfile, ToolbarTokens, f32),
    region: ClipRect,
    under: Vec<u32>,
    drawn: Vec<u32>,
}

/// The glass of a toolbar item over `rect` (a capsule when `radius` is half its height): a soft
/// shadow in light, the blurred toolbar behind it tinted, and its lines of light and shade.
///
/// A toolbar is drawn again whenever anything on it changes, and the glass seldom does: over the
/// same pixels it is copied from the last time.
pub fn draw_toolbar_glass(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let key = (rect, radius, glass, tokens.toolbar, s);
    let reach = (SHADOW_REACH * s + 2.0).max(glass_margin(radius, s, glass) as f32);
    let region = ClipRect::from_rect_f(inflate(rect, reach))
        .intersect(canvas.clip)
        .intersect(ClipRect::from_size(canvas.width, canvas.height));
    if region.is_empty() {
        return;
    }
    let (wide, frame) = ((region.x1 - region.x0) as usize, canvas.width);
    let lines = (region.y0..region.y1).map(|y| {
        let start = y as usize * frame + region.x0 as usize;
        start..start + wide
    });
    KEPT_GLASS.with_borrow_mut(|kept| {
        let same = kept.iter().position(|pane| {
            pane.key == key
                && pane.region == region
                && pane.under.chunks_exact(wide).zip(lines.clone()).all(|(line, at)| *line == canvas.pixels[at])
        });
        if let Some(at) = same {
            let pane = kept.remove(at);
            for (line, at) in pane.drawn.chunks_exact(wide).zip(lines) {
                canvas.pixels[at].copy_from_slice(line);
            }
            kept.push(pane);
            return;
        }
        let copied = |canvas: &Canvas<'_>| -> Vec<u32> {
            lines.clone().flat_map(|at| &canvas.pixels[at]).copied().collect()
        };
        let under = copied(canvas);
        draw_toolbar_glass_anew(canvas, rect, radius, glass, tokens.toolbar, s);
        let drawn = copied(canvas);
        kept.push(KeptGlass { key, region, under, drawn });
        let mut pixels: usize = kept.iter().map(|pane| pane.under.len() * 2).sum();
        while pixels > KEPT_PIXELS_MAX {
            pixels -= kept.remove(0).under.len() * 2;
        }
    });
}

fn draw_toolbar_glass_anew(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    glass: GlassProfile,
    t: ToolbarTokens,
    s: f32,
) {
    // The body: what is behind, blurred and tinted, bent along the bevel but with none of the
    // broad bevel light other glass has: macOS 27 lights a toolbar item with fine lines only.
    let mut body = glass;
    body.rim_light_intensity = 0.0;
    glass_panel(canvas, rect, radius, s, body, t.tint);
    // The shadow after the body, which would otherwise blur it in along its edge. Faint and
    // broad for the 9 pt between groups: on the Mac it is about as deep halfway between two
    // groups as beside one. It stays within `SHADOW_REACH`, which a repaint around an item
    // has to cover.
    if t.shadow >> 24 != 0 {
        canvas.draw_rounded_shadow(rect, radius, SHADOW_SPREAD * s, SHADOW_DROP * s, t.shadow);
    }
    draw_toolbar_edges(canvas, rect, radius, &t, s);
}

/// The lines along a toolbar item's edge: light one point wide inside along the top and the
/// bottom, with a soft glow under each, and a dark hairline outside, strongest at the sides.
fn draw_toolbar_edges(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    radius: f32,
    t: &ToolbarTokens,
    s: f32,
) {
    let line = s.max(1.0);
    let glow = 4.0 * s;
    let edge = s.max(1.0);
    let reach = edge + 1.0;
    let bounds = ClipRect::from_rect_f(RectF::new(
        rect.x - reach,
        rect.y - reach,
        rect.width + reach * 2.0,
        rect.height + reach * 2.0,
    ))
    .intersect(canvas.clip);
    if bounds.is_empty() {
        return;
    }
    let deep = glow.max(line) + 1.0;
    let (cx, cy) = (rect.center_x(), rect.center_y());
    let (half_w, half_h) = (rect.width * 0.5, rect.height * 0.5);
    let r = radius.min(half_w).min(half_h);
    // Coverage of the band `[a, b]` of distance by the pixel whose middle is at `d`.
    let band = |d: f32, a: f32, b: f32| ((d + 0.5).min(b) - (d - 0.5).max(a)).clamp(0.0, 1.0);
    let alpha = |c: u32| (c >> 24) as f32 / 255.0;
    for y in bounds.y0..bounds.y1 {
        let py = y as f32 + 0.5;
        let dy = (py - cy).abs();
        // Rows clear of the rounded ends have an interior run the lines never reach.
        let skip = if dy < half_h - deep {
            (half_w - r.max(deep)).max(0.0) - 1.0
        } else {
            0.0
        };
        let row = y as usize * canvas.width;
        for x in bounds.x0..bounds.x1 {
            let px = x as f32 + 0.5;
            if skip > 0.0 && (px - cx).abs() < skip {
                continue;
            }
            let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
            let top = (-ny).max(0.0).powi(2);
            let bottom = ny.max(0.0).powi(2);
            // Lays `color`'s own hue at opacity `a` over the pixel.
            let mut paint = |color: u32, a: f32| {
                if a > 0.002 {
                    let index = row + x as usize;
                    canvas.pixels[index] = blend_premul_over(
                        canvas.pixels[index],
                        straight_to_premul(with_alpha(color | 0xFF00_0000, a)),
                    );
                }
            };
            if d > -0.5 {
                let outside = band(d, 0.0, edge);
                if outside > 0.0 {
                    let side = nx.abs();
                    let a = alpha(t.edge) * (1.0 - side) + alpha(t.edge_side) * side;
                    paint(t.edge_side, outside * a);
                }
            }
            if d < 0.5 {
                let depth = -d;
                let lit = band(depth, 0.0, line);
                let soft = (1.0 - depth / glow).clamp(0.0, 1.0).powi(2);
                paint(t.top_line, alpha(t.top_line) * lit * top);
                paint(t.bottom_line, alpha(t.bottom_line) * lit * bottom);
                paint(t.top_glow, alpha(t.top_glow) * soft * top);
                paint(t.bottom_glow, alpha(t.bottom_glow) * soft * bottom);
            }
        }
    }
}

/// The pill under a selected cell (`amount` 1), a hovered one (about half) or a pressed one
/// (more than 1): `well` is the cell inset by [`ToolbarMetrics::WELL_INSET_X`] and `_Y`.
pub fn draw_toolbar_well(canvas: &mut Canvas<'_>, well: RectF, amount: f32, tokens: &ThemeTokens) {
    if amount <= 0.001 {
        return;
    }
    let t = tokens.toolbar;
    let radius = well.width.min(well.height) * 0.5;
    canvas.fill_rounded_rect(well, radius, with_alpha(t.selected, amount.min(2.0)));
    if tokens.dark {
        // A touch of light along its top, as on the Mac's selected segment.
        canvas.stroke_rounded_rect_specular(
            well,
            radius,
            with_alpha(t.selected, (amount * 0.5).min(1.0)),
            0,
        );
    }
}

/// `cell` inset to the pill drawn under it.
pub fn well_of(cell: RectF, s: f32) -> RectF {
    let ix = ToolbarMetrics::px(ToolbarMetrics::WELL_INSET_X, s);
    let iy = ToolbarMetrics::px(ToolbarMetrics::WELL_INSET_Y, s);
    RectF::new(
        cell.x + ix,
        cell.y + iy,
        (cell.width - ix * 2.0).max(1.0),
        (cell.height - iy * 2.0).max(1.0),
    )
}

/// The line between two cells, at `x`, centred on `cy`.
pub fn draw_toolbar_divider(canvas: &mut Canvas<'_>, x: f32, cy: f32, tokens: &ThemeTokens, s: f32) {
    let h = ToolbarMetrics::px(ToolbarMetrics::DIVIDER, s);
    let w = s.round().max(1.0);
    canvas.fill_rect(
        RectF::new((x - w * 0.5).round(), (cy - h * 0.5).round(), w, h),
        tokens.toolbar.divider,
    );
}

/// One button of a toolbar capsule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolbarCell {
    pub rect: RectF,
    pub icon: ToolbarIconKind,
    pub enabled: bool,
    /// 0..1 under the pointer, and held down.
    pub hover: f32,
    pub press: f32,
    pub selected: bool,
    pub focused: bool,
}

impl ToolbarCell {
    pub const fn new(rect: RectF, icon: ToolbarIconKind) -> Self {
        Self {
            rect,
            icon,
            enabled: true,
            hover: 0.0,
            press: 0.0,
            selected: false,
            focused: false,
        }
    }

    /// How strongly the pill under it shows.
    fn well(&self) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        let lit = 0.5 * self.hover.clamp(0.0, 1.0) + 0.9 * self.press.clamp(0.0, 1.2);
        if self.selected { 1.0 + 0.5 * lit } else { lit }
    }
}

/// A toolbar capsule holding `cells` side by side (the `< >` pair, Share-Tag-More, a lone
/// circle). With `dividers`, a line parts each pair of neighbours with no pill under either.
#[allow(clippy::too_many_arguments)]
pub fn draw_toolbar_group(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    capsule: RectF,
    cells: &[ToolbarCell],
    dividers: bool,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_toolbar_cells(canvas, capsule, cells, dividers, glass, tokens, s);
    for cell in cells {
        draw_toolbar_glyph(
            canvas,
            icons,
            cell.icon,
            cell.rect.center_x(),
            capsule.center_y(),
            toolbar_ink(tokens, cell.enabled),
            s,
        );
    }
}

/// [`draw_toolbar_group`] without the glyphs, for cells that show something of their own:
/// the glass, the pills, the dividers and the focus rings.
pub fn draw_toolbar_cells(
    canvas: &mut Canvas<'_>,
    capsule: RectF,
    cells: &[ToolbarCell],
    dividers: bool,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = capsule.height * 0.5;
    draw_toolbar_glass(canvas, capsule, radius, glass, tokens, s);
    for cell in cells {
        draw_toolbar_well(canvas, well_of(cell.rect, s), cell.well(), tokens);
    }
    if dividers {
        for pair in cells.windows(2) {
            if pair[0].well() <= 0.001 && pair[1].well() <= 0.001 {
                draw_toolbar_divider(canvas, pair[0].rect.right(), capsule.center_y(), tokens, s);
            }
        }
    }
    for cell in cells {
        if cell.enabled && cell.focused {
            let well = well_of(cell.rect, s);
            canvas.focus_ring(well, well.height * 0.5, with_alpha(tokens.blue, 0.75), s);
        }
    }
}

/// What a toolbar segment shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SegmentFace<'a> {
    Icon(ToolbarIconKind),
    Label(&'a str),
}

/// One segment of a toolbar segmented control: `rect` is its cell, the whole height of the
/// track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToolbarSegment<'a> {
    pub rect: RectF,
    pub face: SegmentFace<'a>,
    pub hover: f32,
    pub focused: bool,
    pub dimmed: bool,
}

/// A toolbar segmented control (Finder's views, Calendar's Day-Week-Month-Year, Activity's
/// tabs): the glass track, the pill under the chosen segment, which glides liquid between
/// segments while `pill` moves, the lines between segments with no pill, and their faces.
#[allow(clippy::too_many_arguments)]
pub fn draw_toolbar_segmented(
    canvas: &mut Canvas<'_>,
    icons: &mut ToolbarIconAtlas,
    mut text: Option<&mut TextEngine>,
    track: RectF,
    segments: &[ToolbarSegment<'_>],
    selected: Option<usize>,
    pill: Option<PillMotion>,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    draw_toolbar_glass(canvas, track, track.height * 0.5, glass, tokens, s);
    for (index, segment) in segments.iter().enumerate() {
        if Some(index) != selected && !segment.dimmed && segment.hover > 0.0 {
            draw_toolbar_well(canvas, well_of(segment.rect, s), 0.5 * segment.hover.min(1.0), tokens);
        }
    }
    let at_rest = pill.is_none_or(|p| p.morph <= 0.0 && p.stretch <= 0.0);
    match (pill, selected) {
        (Some(pill), _) if !at_rest => {
            let first = segments.first().map_or(track, |seg| seg.rect);
            draw_gliding_well(canvas, well_of(first, s), pill, glass, tokens, s);
        }
        (Some(pill), _) => {
            let first = well_of(segments.first().map_or(track, |seg| seg.rect), s);
            let width = (pill.width - ToolbarMetrics::px(ToolbarMetrics::WELL_INSET_X, s) * 2.0).max(1.0);
            let rect = RectF::new(pill.center - width * 0.5, first.y, width, first.height);
            draw_toolbar_well(canvas, rect, 1.0, tokens);
        }
        (None, Some(index)) => {
            if let Some(segment) = segments.get(index) {
                draw_toolbar_well(canvas, well_of(segment.rect, s), 1.0, tokens);
            }
        }
        (None, None) => {}
    }
    for (index, pair) in segments.windows(2).enumerate() {
        let lit = |i: usize| Some(i) == selected || segments[i].hover > 0.0;
        if !lit(index) && !lit(index + 1) {
            draw_toolbar_divider(canvas, pair[0].rect.right(), track.center_y(), tokens, s);
        }
    }
    for segment in segments {
        let ink = toolbar_ink(tokens, !segment.dimmed);
        match segment.face {
            SegmentFace::Icon(kind) => draw_toolbar_glyph(
                canvas,
                icons,
                kind,
                segment.rect.center_x(),
                track.center_y(),
                ink,
                s,
            ),
            SegmentFace::Label(label) => {
                if let Some(text) = text.as_deref_mut() {
                    text.draw_text_centered(
                        canvas,
                        label,
                        segment.rect,
                        FontFace::Regular,
                        (Typography::BODY * s).round(),
                        ink,
                    );
                }
            }
        }
    }
    for segment in segments {
        if !segment.dimmed && segment.focused {
            let well = well_of(segment.rect, s);
            canvas.focus_ring(well, well.height * 0.5, with_alpha(tokens.blue, 0.75), s);
        }
    }
}

/// The selected pill while it glides: a liquid lens that swells and stretches with its speed,
/// settling back into the flat pill.
fn draw_gliding_well(
    canvas: &mut Canvas<'_>,
    first: RectF,
    pill: PillMotion,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) {
    let liquid = pill.morph.clamp(0.0, 1.0);
    let stretch = pill.stretch.clamp(0.0, 0.3);
    let inset = ToolbarMetrics::px(ToolbarMetrics::WELL_INSET_X, s) * 2.0;
    let width = ((pill.width - inset).max(1.0) + 8.0 * s * liquid) * (1.0 + stretch);
    let height = (first.height + 7.0 * s * liquid) / (1.0 + stretch * 0.6);
    let rect = RectF::new(
        pill.center - width * 0.5,
        first.center_y() - height * 0.5,
        width,
        height,
    );
    if liquid > 0.0 {
        let source = LensSource::capture(canvas, rect);
        let mut lens = glass;
        lens.refraction_strength *= 0.5;
        liquid_lens(canvas, rect, source, s, lens, tokens.dark);
    }
    draw_toolbar_well(canvas, rect, (1.0 - liquid).powf(1.6), tokens);
}

/// A lone toolbar button over `rect` (a capsule, or a circle when square), with the pill
/// showing under it while hovered or held. Tinted tones keep their coloured glass. Returns
/// the rectangle drawn, to centre a label or a glyph on.
pub fn draw_toolbar_button(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    look: GlassButtonLook,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) -> RectF {
    if look.tone != ButtonTone::Plain {
        return draw_glass_button(canvas, rect, rect.height * 0.5, look, glass, tokens, s);
    }
    let ButtonMotion { hover, press, .. } = if look.dimmed {
        ButtonMotion::default()
    } else {
        look.motion
    };
    draw_toolbar_glass(canvas, rect, rect.height * 0.5, glass, tokens, s);
    let cell = ToolbarCell {
        hover,
        press,
        ..ToolbarCell::new(rect, ToolbarIconKind::More)
    };
    let well = well_of(rect, s);
    draw_toolbar_well(canvas, well, cell.well(), tokens);
    if !look.dimmed && look.focused {
        canvas.focus_ring(well, well.height * 0.5, with_alpha(tokens.blue, 0.75), s);
    }
    rect
}

/// A search field in a toolbar: the toolbar's glass, a focus ring, and the field's contents.
/// Returns the clear button's rectangle while the field holds text.
#[allow(clippy::too_many_arguments)]
pub fn draw_toolbar_search_field(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    icons: &mut ToolbarIconAtlas,
    rect: RectF,
    field: &TextField,
    placeholder: &str,
    look: SearchFieldLook,
    glass: GlassProfile,
    tokens: &ThemeTokens,
    s: f32,
) -> Option<RectF> {
    let radius = rect.height * 0.5;
    draw_toolbar_glass(canvas, rect, radius, glass, tokens, s);
    if !look.dimmed && look.focused {
        canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
    }
    search_field_contents(canvas, text, icons, rect, field, placeholder, look, tokens, s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luma(px: u32) -> f32 {
        let c = |shift: u32| ((px >> shift) & 0xFF) as f32;
        (c(16) + c(8) + c(0)) / 3.0
    }

    /// Copied from the last time or drawn anew, over a page that changes under it or not, whole or
    /// in part, the glass is the same to the bit.
    #[test]
    fn kept_glass_is_the_glass_drawn_anew() {
        let tokens = ThemeTokens::new(false);
        let (w, h) = (220usize, 80usize);
        let rect = RectF::new(30.5, 18.0, 120.0, 36.0);
        let glass = GlassProfile::default();
        let page = |seed: u32| -> Vec<u32> {
            (0..w * h).map(|i| 0xFF00_0000 | (i as u32 / 40 * seed) & 0x00FF_FFFF).collect()
        };
        for (seed, clip_x1) in [(0, w), (0, w), (7919, w), (7919, 90), (7919, 90), (0, w)] {
            let (mut kept, mut anew) = (page(seed), page(seed));
            let clip = ClipRect::from_size(clip_x1, h);
            let mut canvas = Canvas::new(&mut kept, w, h);
            draw_toolbar_glass(&mut canvas.with_clip(clip), rect, 18.0, glass, &tokens, 1.0);
            let mut canvas = Canvas::new(&mut anew, w, h);
            draw_toolbar_glass_anew(&mut canvas.with_clip(clip), rect, 18.0, glass, tokens.toolbar, 1.0);
            assert!(kept == anew, "page {seed}, up to {clip_x1}");
        }
    }

    fn capsule_on(tokens: &ThemeTokens, s: f32) -> (Vec<u32>, usize, RectF) {
        let w = (160.0 * s) as usize;
        let h = (60.0 * s) as usize;
        let mut pixels = vec![straight_to_premul(tokens.background); w * h];
        let rect = RectF::new(20.0 * s, 12.0 * s, 72.0 * s, 36.0 * s);
        let mut canvas = Canvas::new(&mut pixels, w, h);
        draw_toolbar_glass(&mut canvas, rect, rect.height * 0.5, GlassProfile::default(), tokens, s);
        (pixels, w, rect)
    }

    #[test]
    fn dark_glass_is_lit_along_the_top_and_bottom_and_shaded_at_the_sides() {
        let tokens = ThemeTokens::dark();
        for s in [1.0f32, 2.0] {
            let (px, w, rect) = capsule_on(&tokens, s);
            let at = |x: f32, y: f32| luma(px[y as usize * w + x as usize]);
            let mid = at(rect.center_x(), rect.center_y());
            let bg = luma(tokens.background);
            assert!(mid > bg + 8.0 && mid < bg + 24.0, "body {mid} over {bg} at {s}x");
            let top = at(rect.center_x(), rect.y + 0.5 * s);
            let bottom = at(rect.center_x(), rect.bottom() - 0.5 * s);
            assert!(top > mid + 25.0, "top line {top} vs body {mid} at {s}x");
            assert!(bottom > mid + 12.0 && bottom < top, "bottom line {bottom} at {s}x");
            let side = at(rect.x - 0.5 * s, rect.center_y());
            assert!(side < bg - 2.0, "side hairline {side} vs {bg} at {s}x");
            let above = at(rect.center_x(), rect.y - 4.0 * s);
            assert!((above - bg).abs() < 1.0, "no shade above in dark: {above} at {s}x");
        }
    }

    #[test]
    fn light_glass_is_white_with_a_soft_shadow_below() {
        let tokens = ThemeTokens::light();
        let (px, w, rect) = capsule_on(&tokens, 1.0);
        let at = |x: f32, y: f32| luma(px[y as usize * w + x as usize]);
        assert!(at(rect.center_x(), rect.center_y()) > 252.0);
        let below = at(rect.center_x(), rect.bottom() + 2.0);
        let above = at(rect.center_x(), rect.y - 2.0);
        let bg = luma(tokens.background);
        assert!(below < above && below < bg - 3.0, "shadow below {below}, above {above}");
    }

    #[test]
    fn a_group_parts_idle_neighbours_and_lights_the_hovered_cell() {
        let tokens = ThemeTokens::dark();
        let s = 1.0;
        let (w, h) = (120usize, 50usize);
        let mut pixels = vec![straight_to_premul(tokens.background); w * h];
        let capsule = RectF::new(10.0, 7.0, 72.0, 36.0);
        let back = RectF::new(10.0, 7.0, 36.0, 36.0);
        let forward = RectF::new(46.0, 7.0, 36.0, 36.0);
        let mut icons = ToolbarIconAtlas::new();
        let cells = [
            ToolbarCell::new(back, ToolbarIconKind::Back),
            ToolbarCell {
                enabled: false,
                ..ToolbarCell::new(forward, ToolbarIconKind::Forward)
            },
        ];
        let mut canvas = Canvas::new(&mut pixels, w, h);
        draw_toolbar_group(&mut canvas, &mut icons, capsule, &cells, true, GlassProfile::default(), &tokens, s);
        let divider = luma(pixels[25 * w + 46]).max(luma(pixels[25 * w + 45]));
        let body = luma(pixels[12 * w + 30]);
        assert!(divider > body + 15.0, "divider {divider} over body {body}");
        // The disabled glyph is faint, the enabled one full.
        let ink = |x0: usize, x1: usize| (x0..x1).flat_map(|x| (8..42).map(move |y| (x, y))).map(|(x, y)| luma(pixels[y * w + x])).fold(0.0f32, f32::max);
        assert!(ink(20, 36) > 200.0);
        assert!(ink(56, 72) < 140.0);

        // Hovering the back cell puts a pill under it and takes the divider away.
        let mut pixels2 = vec![straight_to_premul(tokens.background); w * h];
        let hovered = [ToolbarCell { hover: 1.0, ..cells[0] }, cells[1]];
        let mut canvas = Canvas::new(&mut pixels2, w, h);
        draw_toolbar_group(&mut canvas, &mut icons, capsule, &hovered, true, GlassProfile::default(), &tokens, s);
        assert!(luma(pixels2[14 * w + 28]) > luma(pixels[14 * w + 28]) + 4.0);
        let after = luma(pixels2[25 * w + 46]).max(luma(pixels2[25 * w + 45]));
        assert!(after < divider - 10.0, "divider gone: {after} vs {divider}");
    }

    #[test]
    fn glyph_ink_has_the_measured_size() {
        let mut icons = ToolbarIconAtlas::new();
        for kind in [
            ToolbarIconKind::Back,
            ToolbarIconKind::ViewIcons,
            ToolbarIconKind::ViewList,
            ToolbarIconKind::ViewColumns,
            ToolbarIconKind::ViewGallery,
            ToolbarIconKind::Share,
            ToolbarIconKind::Tag,
            ToolbarIconKind::More,
            ToolbarIconKind::Search,
        ] {
            for s in [1.0f32, 1.5, 2.0] {
                let ink = (ink_dip(kind) * s).round() as u32;
                let mask = icons.fitted_mask(kind, ink);
                let side = mask.len().isqrt();
                let (mut x0, mut x1, mut y0, mut y1) = (side, 0, side, 0);
                for (i, &a) in mask.iter().enumerate() {
                    if a > 96 {
                        let (x, y) = (i % side, i / side);
                        (x0, x1, y0, y1) = (x0.min(x), x1.max(x), y0.min(y), y1.max(y));
                    }
                }
                let major = (x1 + 1 - x0).max(y1 + 1 - y0) as f32;
                assert!((major - ink as f32).abs() <= 2.0, "{kind:?} at {s}x: {major} vs {ink}");
            }
        }
    }

    #[test]
    fn more_is_three_dots_in_a_row() {
        let mask = crate::icons::render_fitted_glyph(ToolbarIconKind::More, 30);
        let row = &mask[15 * 30..16 * 30];
        let runs = row.windows(2).filter(|p| p[0] < 128 && p[1] >= 128).count()
            + usize::from(row[0] >= 128);
        assert_eq!(runs, 3);
        assert!(mask[3 * 30..4 * 30].iter().all(|&a| a == 0));
    }

    #[test]
    fn segmented_draws_the_pill_under_the_selected_segment_only() {
        let tokens = ThemeTokens::light();
        let s = 1.0;
        let (w, h) = (160usize, 50usize);
        let mut pixels = vec![straight_to_premul(tokens.background); w * h];
        let track = RectF::new(10.0, 7.0, 120.0, 36.0);
        let seg = |i: f32, kind| ToolbarSegment {
            rect: RectF::new(11.5 + i * 39.0, 7.0, 39.0, 36.0),
            face: SegmentFace::Icon(kind),
            hover: 0.0,
            focused: false,
            dimmed: false,
        };
        let segments = [
            seg(0.0, ToolbarIconKind::ViewIcons),
            seg(1.0, ToolbarIconKind::ViewList),
            seg(2.0, ToolbarIconKind::ViewColumns),
        ];
        let mut icons = ToolbarIconAtlas::new();
        let mut canvas = Canvas::new(&mut pixels, w, h);
        draw_toolbar_segmented(&mut canvas, &mut icons, None, track, &segments, Some(2), None, GlassProfile::default(), &tokens, s);
        // Pill: about 10% black over white, above the selected glyph.
        let pill = luma(pixels[13 * w + 109]);
        let plain = luma(pixels[13 * w + 20]);
        assert!(plain - pill > 15.0 && plain - pill < 40.0, "pill {pill} vs {plain}");
        // A divider parts the two idle segments; there is none beside the pill.
        let line = |x: usize| luma(pixels[25 * w + x]);
        assert!(line(49).min(line(50)).min(line(51)) < plain - 3.0, "divider between idle segments");
        assert!((86..91).all(|x| line(x) > plain - 3.0), "no divider beside the pill");
    }
}

//! Draws Drops: the glass island under the toolbar, the pill of the tab in front, the round drops
//! (a site's stack with its count), the pinned drops' line, "+N", a drop being dragged and where
//! it would land. While the pointer is over the island the drops swell as the Dock's icons do.

use std::f32::consts::FRAC_PI_2;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::sonari::Tab;

use super::layout::{DropRect, DropTarget, Hit, Layout, PILL_NEXT};
use super::scene::{IslandGlass, Scene, View, band_colours, mix};

/// How much a drop under the pointer grows, and how far (in drops) the swell reaches.
pub(super) const LENS_MOST: f32 = 1.28;
const LENS_REACH: f32 = 3.0;

/// The Dock's cos² swell of a drop whose middle is `dist` from the pointer.
pub(super) fn swell(dist: f32, reach: f32, amount: f32) -> f32 {
    if reach <= 0.0 || dist >= reach {
        return 1.0;
    }
    let c = ((dist / reach) * FRAC_PI_2).cos();
    1.0 + (LENS_MOST - 1.0) * amount.clamp(0.0, 1.0) * c * c
}

/// The drops where the swell puts them: each grows round its middle and pushes the others
/// apart, the island widening by as much on both sides. The pill does not grow.
pub(super) fn swollen(drops: &[DropRect], lens: Option<(f32, f32)>, s: f32) -> (Vec<RectF>, f32) {
    let Some((x, amount)) = lens.filter(|(_, a)| *a > 0.001) else {
        return (drops.iter().map(|d| d.rect).collect(), 0.0);
    };
    let slot = drops.iter().find(|d| !d.pill).map_or(30.0 * s, |d| d.rect.width + 6.0 * s);
    let reach = slot * LENS_REACH;
    let grow: Vec<f32> = drops
        .iter()
        .map(|d| if d.pill { 1.0 } else { swell((x - d.rect.center_x()).abs(), reach, amount) })
        .collect();
    let extra: Vec<f32> = drops.iter().zip(&grow).map(|(d, g)| d.rect.width * (g - 1.0)).collect();
    let total: f32 = extra.iter().sum();
    let mut before = 0.0;
    let mut out = Vec::with_capacity(drops.len());
    for ((d, g), e) in drops.iter().zip(&grow).zip(&extra) {
        let cx = d.rect.center_x() + before + e * 0.5 - total * 0.5;
        let (w, h) = (d.rect.width * g, d.rect.height * g);
        out.push(RectF::new(cx - w * 0.5, d.rect.center_y() - h * 0.5, w, h));
        before += e;
    }
    (out, total)
}

impl Scene {
    /// The island and its drops, in the tab row.
    pub(super) fn draw_drops(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, dark: bool) {
        let (Some(island), Some(strip)) = (layout.island, layout.tab_strip) else {
            return;
        };
        let s = layout.scale;
        // Nothing of the island (its glass's shadow, a held drop) reaches past its row, nor over
        // the line under it.
        let line = s.round().max(1.0);
        let row = RectF::new(strip.x, strip.y, strip.width, strip.height - line);
        let canvas = &mut canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(row));
        let (rects, wider) = swollen(&layout.drops, view.lens, s);
        self.island_glass(canvas, island, wider.round(), view, palette, s);
        if let Some(line) = layout.divider {
            // It moves with the first drop after it.
            let shift = layout
                .drops
                .iter()
                .zip(&rects)
                .find(|(d, _)| !d.pinned)
                .map_or(0.0, |(d, r)| r.center_x() - d.rect.center_x());
            canvas.fill_rect(RectF::new((line.x + shift).round(), line.y, line.width, line.height), with_alpha(palette.separator, 1.0));
        }
        let dragged = view.drop_drag.map(|(index, _, _)| index);
        // Where the held drop would land: a glow behind the drop it would stack with, or a line
        // where it would go.
        match view.drop_drag.filter(|_| !view.drag_torn).and_then(|(_, _, target)| target) {
            Some(DropTarget::Onto(k)) => {
                if let Some((d, r)) = layout.drops.iter().zip(&rects).find(|(d, _)| d.index == k) {
                    let glow = RectF::new(r.x - 3.0 * s, r.y - 3.0 * s, r.width + 6.0 * s, r.height + 6.0 * s);
                    let _ = d;
                    canvas.fill_rounded_rect(glow, glow.height * 0.5, with_alpha(palette.blue, 0.35));
                }
            }
            Some(DropTarget::Before(k)) => {
                let x = layout
                    .drops
                    .iter()
                    .zip(&rects)
                    .find(|(d, _)| d.index == k)
                    .map_or(rects.last().map_or(island.right(), |r| r.right() + 3.0 * s), |(_, r)| r.x - 3.0 * s);
                let line = RectF::new((x - 1.0 * s).round(), island.y + 6.0 * s, (2.0 * s).round(), island.height - 12.0 * s);
                canvas.fill_rounded_rect(line, line.width * 0.5, palette.blue);
            }
            None => {}
        }
        for (d, &r) in layout.drops.iter().zip(&rects) {
            if Some(d.index) == dragged {
                if view.drag_torn {
                    // Pulled off the row: only where it was shows, it floats over the page.
                    canvas.fill_rounded_rect(r, r.height * 0.5, with_alpha(palette.primary, 0.05));
                }
                continue;
            }
            self.draw_drop(canvas, layout, view, palette, dark, d, r, false);
        }
        if let Some((rect, hidden)) = layout.more {
            let r = rects.last().map_or(rect, |last| RectF::new(rect.x.max(last.right() + 6.0 * s), rect.y, rect.width, rect.height));
            let over = view.hovered == Some(Hit::MoreTabs);
            canvas.fill_rounded_rect(r, r.height * 0.5, with_alpha(palette.primary, if over { 0.14 } else { 0.07 }));
            let label = format!("+{}", hidden.min(999));
            self.text.draw_text_centered(canvas, &label, r, FontFace::Semibold, (Typography::FOOTNOTE * s * 0.9).round(), palette.secondary);
        }
        // The held drop over everything, where the pointer has it.
        if let Some((index, dx, _)) = view.drop_drag.filter(|_| !view.drag_torn)
            && let Some((d, &r)) = layout.drops.iter().zip(&rects).find(|(d, _)| d.index == index)
        {
            let moved = RectF::new(r.x + dx, r.y, r.width, r.height);
            canvas.draw_rounded_shadow(moved, moved.height * 0.5, 6.0 * s, 2.0 * s, 0x40_000000);
            self.draw_drop(canvas, layout, view, palette, dark, d, moved, true);
        }
    }

    /// The island's glass from a kept copy (see [`kept_glass`]).
    #[allow(clippy::too_many_arguments)]
    fn island_glass(&mut self, canvas: &mut Canvas<'_>, glass: RectF, wider: f32, view: &View<'_>, palette: &Palette, scale: f32) {
        let colour = band_colours(view, palette).1;
        kept_glass(&mut self.island, canvas, glass, wider, colour, view.glass, palette.dark, scale);
    }

    /// One drop (or the pill) at `r`, which the swell may have grown.
    #[allow(clippy::too_many_arguments)]
    fn draw_drop(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, dark: bool, d: &DropRect, r: RectF, held: bool) {
        let s = layout.scale;
        let Some(tab) = view.tabs.all().get(d.tab) else {
            return;
        };
        let members: Vec<&Tab> = view
            .drop_list
            .get(d.index)
            .map(|drop| drop.tabs.iter().filter_map(|&n| view.tabs.all().get(n)).collect())
            .unwrap_or_default();
        let asleep = !members.is_empty() && members.iter().all(|t| view.asleep.contains(&t.id));
        let playing = members.iter().any(|t| t.playing_audio && !t.muted);
        let motion = view.buttons.motion(Hit::Tab(d.tab));
        let hover = motion.hover.clamp(0.0, 1.0);
        let press = motion.press.clamp(0.0, 1.0);
        let radius = r.height * 0.5;
        if d.pill {
            // The tab in front: a raised face, as Safari's tab in front.
            let face = match view.tint {
                Some(tint) if !view.private => mix(tint, 0xFF_FFFFFF, if dark { 0.16 } else { 0.55 }),
                _ if view.private || dark => super::night::dusk(0xFF_3A3A3E),
                _ => 0xFF_FFFFFF,
            };
            canvas.draw_rounded_shadow(r, radius, 3.0 * s, 0.5 * s, 0x26_000000);
            canvas.fill_rounded_rect(r, radius, face);
            // Its icon where its × shows on hover, as in Safari: one gives way to the other. With the ×
            // at the end the icon stays.
            let over = matches!(view.hovered, Some(Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n)) if n == d.tab);
            let shown = if over && !held { hover.max(0.35) } else if held { 0.0 } else { hover };
            // The icon (and the ×) in the round start, the speaker in the round end.
            // At its own size: a favicon stretched goes soft.
            let icon_side = 16.0 * s;
            let icon_x = r.x + r.height * 0.5;
            let gone = if layout.close_right { 0.0 } else { shown };
            if gone < 0.99 {
                self.tab_icon_in(canvas, tab, view, palette, icon_x, r.center_y(), icon_side, 1.0 - gone);
            }
            let has_audio = super::tab_bar::has_speaker(tab, view.tabs.active_id(), layout.mode);
            let badge = d.count > 1;
            let size = (Typography::BODY * s).round();
            let small = (Typography::FOOTNOTE * s).round();
            let badge_w = if badge { self.text.measure_width(&d.count.to_string(), FontFace::Semibold, small) + 14.0 * s } else { 0.0 };
            let at_end = match (layout.close_right, has_audio) {
                (true, true) => r.height + PILL_NEXT * s,
                (true, false) | (false, true) => r.height,
                (false, false) => r.height * 0.4,
            };
            let right = r.right() - at_end;
            let end = right - if badge { badge_w + 8.0 * s } else { 0.0 };
            let text_x = icon_x + icon_side * 0.5 + 9.0 * s;
            let label = tab.label(view.strings.new_tab);
            self.text.draw_text_in_rect(canvas, &label, RectF::new(text_x, r.y, (end - text_x).max(4.0), r.height), FontFace::Semibold, size, palette.primary);
            if badge {
                let chip_h = (20.0 * s).round();
                let chip = RectF::new(right - badge_w, (r.center_y() - chip_h * 0.5).round(), badge_w, chip_h);
                canvas.fill_rounded_rect(chip, chip.height * 0.5, with_alpha(palette.primary, 0.10));
                self.text.draw_text_centered(canvas, &d.count.to_string(), chip, FontFace::Semibold, small, palette.secondary);
            }
            if !held {
                self.tab_extras(canvas, layout, view, palette, d.tab, tab, over);
            }
            return;
        }
        // A drop: a quiet round well that lights on hover, its site's icon in it.
        let well = if dark { 0.09 } else { 0.06 } + hover * 0.07 + press * 0.05;
        canvas.fill_rounded_rect(r, radius, with_alpha(palette.primary, if held { well + 0.08 } else { well }));
        let grow = r.height / (super::layout::DROP * s).max(1.0);
        // At its own size at rest (stretched it goes soft); the swell only grows it a little.
        let icon_side = 16.0 * s * grow.max(0.7);
        let alpha = if asleep { 0.4 } else { 1.0 };
        self.tab_icon_in(canvas, tab, view, palette, r.center_x(), r.center_y(), icon_side, alpha);
        if d.count > 1 {
            // How many tabs the stack holds, on its shoulder.
            let size = (11.0 * s).round();
            let text = d.count.min(99).to_string();
            let w = (self.text.measure_width(&text, FontFace::Semibold, size) + 8.0 * s).max(17.0 * s);
            let chip = RectF::new(r.right() - w * 0.65, r.y - 3.0 * s, w, (17.0 * s).round());
            canvas.fill_rounded_rect(chip, chip.height * 0.5, palette.blue);
            self.text.draw_text_centered(canvas, &text, chip, FontFace::Semibold, size, 0xFF_FFFFFF);
        }
        if playing {
            let side = (15.0 * s).round();
            let spot = RectF::new(r.right() - side * 0.7, r.bottom() - side * 0.8, side, side);
            canvas.fill_circle(spot.center_x(), spot.center_y(), side * 0.5, palette.blue);
            let mask = self.glyphs.mask(cup::SPEAKER_2_FILL, (9.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, spot.center_x(), spot.center_y(), 0xFF_FFFFFF);
        }
    }

    /// A tab's icon at `alpha` (a tab asleep is drawn faint); a tab loading turns its arc.
    #[allow(clippy::too_many_arguments)]
    fn tab_icon_in(&mut self, canvas: &mut Canvas<'_>, tab: &Tab, view: &View<'_>, palette: &Palette, cx: f32, cy: f32, side: f32, alpha: f32) {
        if alpha >= 0.999 || tab.loading {
            self.tab_icon(canvas, tab, view, palette, cx, cy, side);
            return;
        }
        match view.icons.get(&tab.id).filter(|_| view.show_icons) {
            Some(icon) => {
                let r = RectF::new((cx - side * 0.5).round(), (cy - side * 0.5).round(), side.round(), side.round());
                canvas.blit_bitmap(icon, r, alpha);
            }
            None => {
                let glyph = match shell_core::sonari::own_page(&tab.url) {
                    Some(shell_core::sonari::OwnPage::NewTab) => cup::HOUSE,
                    Some(shell_core::sonari::OwnPage::Settings(_)) => cup::GEAR_ALT,
                    Some(shell_core::sonari::OwnPage::Downloads) => cup::ARROW_DOWN_CIRCLE,
                    Some(shell_core::sonari::OwnPage::History) => cup::CLOCK,
                    Some(shell_core::sonari::OwnPage::Favorites(_)) => super::marks::STAR,
                    None => cup::GLOBE,
                };
                self.sign(canvas, glyph, side * 0.85, cx, cy, with_alpha(palette.primary, 0.55 * alpha));
            }
        }
    }
}

/// A glass capsule over `glass` from the copy kept in `slot`, drawn anew (over the row's
/// `colour`) only when what it is drawn for changed: glass is most of a frame's cost. While it
/// swells `wider` pixels, its two halves move apart and its middle (alike from column to column
/// in a capsule) fills between them, so a frame of the swell costs no glass either.
#[allow(clippy::too_many_arguments)]
pub(super) fn kept_glass(
    slot: &mut Option<IslandGlass>,
    canvas: &mut Canvas<'_>,
    glass: RectF,
    wider: f32,
    colour: u32,
    profile: shell_core::GlassProfile,
    dark: bool,
    scale: f32,
) {
    let key = (glass, colour, profile, dark);
    if slot.as_ref().is_none_or(|kept| kept.key != key) {
        // The glass and its shadow, over the row's own colour.
        let margin = (12.0 * scale).ceil();
        let area = RectF::new((glass.x - margin).floor(), (glass.y - margin).floor(), (glass.width + margin * 2.0).ceil(), (glass.height + margin * 2.0).ceil());
        let (w, h) = (area.width as usize, area.height as usize);
        let mut pixels = vec![colour; w * h];
        {
            let mut c = Canvas::new(&mut pixels, w, h);
            let at = RectF::new(glass.x - area.x, glass.y - area.y, glass.width, glass.height);
            super::glass::draw(&mut c, at, at.height * 0.5, profile, dark, scale);
        }
        *slot = Some(IslandGlass { key, area, pixels });
    }
    let Some(kept) = slot.as_ref() else {
        return;
    };
    let (w, h) = (kept.area.width as usize, kept.area.height as usize);
    let grow = wider.max(0.0) as i32;
    let half = grow / 2;
    let middle = (w / 2) as i32;
    let clip = canvas.clip;
    // The copy's left half moves left by half the swell, its right half right by the rest.
    let ax = kept.area.x as i32 - half;
    let ay = kept.area.y as i32;
    let x0 = ax.max(clip.x0).max(0);
    let x1 = (ax + w as i32 + grow).min(clip.x1).min(canvas.width as i32);
    let y0 = ay.max(clip.y0).max(0);
    let y1 = (ay + h as i32).min(clip.y1).min(canvas.height as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for y in y0..y1 {
        let row = &kept.pixels[(y - ay) as usize * w..(y - ay + 1) as usize * w];
        let out = &mut canvas.pixels[y as usize * canvas.width..(y as usize + 1) * canvas.width];
        for x in x0..x1 {
            let k = x - ax;
            let from = if k < middle {
                k
            } else if k < middle + grow {
                middle
            } else {
                k - grow
            };
            out[x as usize] = row[from as usize];
        }
    }
}

/// How long the pointer rests on a drop before its card opens.
pub(super) const CARD_DWELL: std::time::Duration = std::time::Duration::from_millis(450);
const CARD_W: f32 = 264.0;
const STACK_W: f32 = 300.0;
const STACK_ROW: f32 = 52.0;
const STACK_MOST: usize = 8;

/// The card of the drop under the pointer: the tab the drop stands for, since when the pointer
/// rests there, whether it is open, and its row under the pointer and pressed (a stack's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Card {
    pub tab: u64,
    pub since: std::time::Instant,
    pub open: bool,
    pub hover: Option<usize>,
    pub pressed: Option<usize>,
}

impl Card {
    pub(super) fn new(tab: u64) -> Self {
        Self {
            tab,
            since: std::time::Instant::now(),
            open: false,
            hover: None,
            pressed: None,
        }
    }

    /// Whether the card's tab is still there (one closed under it takes the card with it).
    pub(super) fn still_there(&self, tabs: &shell_core::sonari::Tabs) -> bool {
        tabs.index_of(self.tab).is_some()
    }
}

/// Where the card goes, in the window: its panel, the layer round it (with its shadow), the
/// page's picture (one tab's card) and a stack's rows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CardGeom {
    pub panel: RectF,
    pub canvas: RectF,
    pub picture: Option<RectF>,
    pub text: RectF,
    pub rows: Vec<RectF>,
}

/// The card under drop `drop`, from `below` down, inside `window_w`: a tab's (`count` 1, with its
/// page's picture when there is one) or a stack's, a row for each of its tabs.
pub(super) fn card_geometry(drop: RectF, below: f32, window_w: f32, s: f32, count: usize, picture: bool) -> CardGeom {
    let inset = (8.0 * s).round();
    let stack = count > 1;
    let width = ((if stack { STACK_W } else { CARD_W }) * s).round().min(window_w - 16.0 * s);
    let x = (drop.center_x() - width * 0.5).clamp(8.0 * s, (window_w - width - 8.0 * s).max(8.0 * s)).round();
    let y = (below + 6.0 * s).round();
    let mut rows = Vec::new();
    let mut picture_rect = None;
    let height;
    let text;
    if stack {
        let row = (STACK_ROW * s).round();
        for n in 0..count.min(STACK_MOST) {
            rows.push(RectF::new(x + inset * 0.5, y + inset * 0.5 + row * n as f32, width - inset, row));
        }
        height = row * rows.len() as f32 + inset;
        text = RectF::default();
    } else {
        let mut top = y + inset;
        if picture {
            let w = width - inset * 2.0;
            let pic = RectF::new(x + inset, top, w, (w * 9.0 / 16.0).round());
            top = pic.bottom() + 8.0 * s;
            picture_rect = Some(pic);
        }
        text = RectF::new(x + inset + 4.0 * s, top, width - inset * 2.0 - 8.0 * s, (54.0 * s).round());
        height = text.bottom() - y + inset * 0.5;
    }
    let panel = RectF::new(x, y, width, height.round());
    let pad = (super::glass::SHADOW_PAD * s).round();
    CardGeom {
        panel,
        canvas: RectF::new(panel.x - pad, panel.y - pad * 0.5, panel.width + pad * 2.0, panel.height + pad * 1.5),
        picture: picture_rect,
        text,
        rows,
    }
}

impl Scene {
    /// The card into `pixels` (its layer, `geom.canvas` big): one tab's page picture, title,
    /// address and whether it sleeps; or a stack's tabs, a row each, the one under the pointer lit.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_card(
        &mut self,
        pixels: &mut [u32],
        geom: &CardGeom,
        tabs: &[&Tab],
        previews: &std::collections::HashMap<u64, shell_core::IconBitmap>,
        view_icons: &std::collections::HashMap<u64, shell_core::IconBitmap>,
        asleep: &std::collections::HashSet<u64>,
        weights: &[Option<String>],
        hover: Option<usize>,
        strings: &shell_core::SonariStrings,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let (w, h) = (geom.canvas.width as usize, geom.canvas.height as usize);
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, w, h);
        let shift = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
        let (_, _, pill_radius) = super::menu_look::radii(s);
        let body = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        let line = (18.0 * s).round();
        let host = |tab: &Tab| shell_core::sonari::display_address(&tab.url).to_string();
        if geom.rows.is_empty() {
            let Some(tab) = tabs.first() else {
                return;
            };
            if let (Some(pic), Some(image)) = (geom.picture.map(shift), previews.get(&tab.id)) {
                canvas.fill_rounded_rect(pic, (6.0 * s).round(), with_alpha(palette.primary, 0.06));
                let fit = fit_in(image.width as f32, image.height as f32, pic);
                canvas.blit_bitmap(image, fit, 1.0);
            }
            let text = shift(geom.text);
            let title = tab.label(strings.new_tab);
            self.text.draw_text_in_rect(&mut canvas, &title, RectF::new(text.x, text.y, text.width, line), FontFace::Semibold, body, palette.primary);
            let address = RectF::new(text.x, text.y + line, text.width, line);
            self.address_and_weight(&mut canvas, &host(tab), weights.first(), address, small, palette.secondary, s);
            if asleep.contains(&tab.id) {
                self.text.draw_text_in_rect(&mut canvas, strings.tab_asleep, RectF::new(text.x, text.y + line * 2.0, text.width, line), FontFace::Regular, small, palette.primary);
            }
            return;
        }
        for (n, (&row, tab)) in geom.rows.iter().zip(tabs).enumerate() {
            let row = shift(row);
            if hover == Some(n) {
                canvas.fill_rounded_rect(row, pill_radius, with_alpha(palette.primary, if dark { 0.12 } else { 0.08 }));
            }
            // A small picture of its page, else its icon on a well.
            let thumb = RectF::new(row.x + 6.0 * s, row.y + 6.0 * s, (64.0 * s).round(), row.height - 12.0 * s);
            canvas.fill_rounded_rect(thumb, (5.0 * s).round(), with_alpha(palette.primary, 0.07));
            match previews.get(&tab.id) {
                Some(image) => canvas.blit_bitmap(image, fit_in(image.width as f32, image.height as f32, thumb), 1.0),
                None => {
                    if let Some(icon) = view_icons.get(&tab.id) {
                        let side = (18.0 * s).round();
                        let r = RectF::new((thumb.center_x() - side * 0.5).round(), (thumb.center_y() - side * 0.5).round(), side, side);
                        canvas.blit_bitmap(icon, r, if asleep.contains(&tab.id) { 0.4 } else { 1.0 });
                    }
                }
            }
            let x = thumb.right() + 10.0 * s;
            let room = (row.right() - x - 8.0 * s).max(4.0);
            let title = tab.label(strings.new_tab);
            self.text.draw_text_in_rect(&mut canvas, &title, RectF::new(x, row.center_y() - line, room, line), FontFace::Semibold, body, palette.primary);
            let second = if asleep.contains(&tab.id) { strings.tab_asleep.to_string() } else { host(tab) };
            // Not blue: on glass that is lost over a colour.
            let ink = if asleep.contains(&tab.id) { palette.primary } else { palette.secondary };
            self.address_and_weight(&mut canvas, &second, weights.get(n), RectF::new(x, row.center_y(), room, line), small, ink, s);
        }
    }

    /// `address` along `line`, and at its end what the tab takes of the memory.
    #[allow(clippy::too_many_arguments)]
    fn address_and_weight(&mut self, canvas: &mut Canvas<'_>, address: &str, weight: Option<&Option<String>>, line: RectF, size: f32, ink: u32, s: f32) {
        let mut room = line.width;
        if let Some(weight) = weight.and_then(Option::as_deref) {
            let wide = self.text.measure_width(weight, FontFace::Regular, size).ceil();
            self.text.draw_text_in_rect(canvas, weight, RectF { x: line.right() - wide, width: wide + 2.0, ..line }, FontFace::Regular, size, ink);
            room = (room - wide - 10.0 * s).max(0.0);
        }
        self.text.draw_text_in_rect(canvas, address, RectF { width: room, ..line }, FontFace::Regular, size, ink);
    }
}

/// `w` by `h` made as large as fits in `room` and centred there.
fn fit_in(w: f32, h: f32, room: RectF) -> RectF {
    if w <= 0.0 || h <= 0.0 {
        return room;
    }
    let k = (room.width / w).min(room.height / h);
    let (fw, fh) = ((w * k).round(), (h * k).round());
    RectF::new((room.center_x() - fw * 0.5).round(), (room.center_y() - fh * 0.5).round(), fw, fh)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_card_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_card_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::PtBr);
        let mut tabs = shell_core::sonari::Tabs::new();
        let a = tabs.open("https://github.com/euserdeon/mako", true);
        let b = tabs.open("https://github.com/features", true);
        let c = tabs.open("https://github.com/pulls", true);
        for (id, title) in [(a, "euserdeon/mako: um shell para o Windows 11"), (b, "GitHub Features"), (c, "Pull requests")] {
            tabs.get_mut(id).unwrap().title = title.into();
        }
        // A made-up page: a band of colour with a lighter top, 480 by 270.
        let page = |argb: u32| {
            let (w, h) = (480u32, 270u32);
            let px = (0..w * h).map(|i| if i / w < 40 { 0xFF_F6F8FA } else { argb }).collect();
            shell_core::IconBitmap::new(w, h, px)
        };
        let mut previews = std::collections::HashMap::new();
        previews.insert(a, page(0xFF_0D1117));
        previews.insert(b, page(0xFF_1F6FEB));
        let mut icons = std::collections::HashMap::new();
        icons.insert(c, shell_core::IconBitmap::new(16, 16, vec![0xFF_24292F; 256]));
        let mut asleep = std::collections::HashSet::new();
        asleep.insert(c);
        let weights = [Some("312 MB".to_string()), Some("1,2 GB".to_string()), None];
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for (look, dark) in [("dark", true), ("light", false)] {
            let palette = super::super::glass_layer::inks(Palette::from_appearance(&shell_core::Appearance::default(), dark));
            for (kind, ids, hover) in [("one", vec![a], None), ("stack", vec![a, b, c], Some(1))] {
                let s = 2.0;
                let geom = card_geometry(RectF::new(300.0 * s, 10.0, 24.0 * s, 24.0 * s), 40.0, 1000.0 * s, s, ids.len(), ids.len() == 1);
                let (w, h) = (geom.canvas.width as usize, geom.canvas.height as usize);
                let mut px = vec![0u32; w * h];
                let list: Vec<&Tab> = ids.iter().map(|id| tabs.get(*id).unwrap()).collect();
                scene.draw_card(&mut px, &geom, &list, &previews, &icons, &asleep, &weights, hover, t, &palette, dark, s);
                let glass = super::super::glass::panel_glass(geom.panel, geom.canvas, super::super::menu_look::radii(s).0);
                let rgb = super::super::glass_layer::picture(&px, (w, h), glass, dark, s);
                std::fs::write(dir.join(format!("sonari-card-{kind}-{look}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
            }
        }
    }

    #[test]
    fn card_tab_gone_closes_card() {
        let mut tabs = shell_core::sonari::Tabs::new();
        let a = tabs.open("https://a.com/", true);
        tabs.open("https://b.org/", true);
        let card = Card::new(a);
        assert!(card.still_there(&tabs));
        tabs.close(a);
        assert!(!card.still_there(&tabs), "a card whose tab closed goes");
    }

    #[test]
    fn a_card_stays_in_the_window_and_a_stack_lists_its_tabs() {
        let drop = RectF::new(980.0, 10.0, 24.0, 24.0);
        let one = card_geometry(drop, 40.0, 1000.0, 1.0, 1, true);
        assert!(one.panel.right() <= 1000.0 - 8.0 + 0.5 && one.panel.x >= 8.0);
        assert!(one.panel.y > 40.0);
        let pic = one.picture.unwrap();
        assert!((pic.width / pic.height - 16.0 / 9.0).abs() < 0.05);
        assert!(one.text.y >= pic.bottom() && one.text.bottom() <= one.panel.bottom());
        let none = card_geometry(drop, 40.0, 1000.0, 1.0, 1, false);
        assert!(none.picture.is_none() && none.panel.height < one.panel.height);
        let stack = card_geometry(RectF::new(500.0, 10.0, 24.0, 24.0), 40.0, 1000.0, 1.0, 12, false);
        assert_eq!(stack.rows.len(), STACK_MOST);
        assert!((stack.panel.center_x() - 512.0).abs() < 1.0, "under its drop");
        for pair in stack.rows.windows(2) {
            assert!(pair[0].bottom() <= pair[1].y + 0.5);
        }
        assert!(stack.rows.last().unwrap().bottom() <= stack.panel.bottom());
    }

    #[test]
    fn the_swell_peaks_under_the_pointer_and_is_gone_past_its_reach() {
        assert!((swell(0.0, 90.0, 1.0) - LENS_MOST).abs() < 1e-5);
        assert!((swell(90.0, 90.0, 1.0) - 1.0).abs() < 1e-5);
        assert!(swell(30.0, 90.0, 1.0) > swell(60.0, 90.0, 1.0));
        assert!((swell(0.0, 90.0, 0.0) - 1.0).abs() < 1e-5, "no lens, no swell");
    }

    #[test]
    fn swollen_drops_stay_in_order_and_apart() {
        let rect = |x: f32| RectF::new(x, 0.0, 24.0, 24.0);
        let drops: Vec<DropRect> = (0..6)
            .map(|n| DropRect { rect: rect(n as f32 * 30.0), tab: n, index: n, count: 1, pill: false, pinned: false })
            .collect();
        let (rects, wider) = swollen(&drops, Some((75.0, 1.0)), 1.0);
        assert!(wider > 0.0);
        for pair in rects.windows(2) {
            assert!(pair[0].right() <= pair[1].x + 0.01, "{rects:?}");
        }
        // The middle of the set stays where it was.
        let before = (drops[0].rect.x + drops[5].rect.right()) * 0.5;
        let after = (rects[0].x + rects[5].right()) * 0.5;
        assert!((before - after).abs() < 0.5);
        let (still, none) = swollen(&drops, None, 1.0);
        assert_eq!(none, 0.0);
        assert_eq!(still[2], drops[2].rect);
    }
}

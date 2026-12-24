//! Layout, hit-testing, and Liquid Glass foreground overlay renderer for the `Alt+Tab` Switcher.
//!
//! Renders a centered panel of the Dock's clear Liquid Glass: a row of app icons and a drop of
//! glass under the chosen one that flows from app to app (`GlassDrop`), across Light & Dark
//! themes and 100%–200% DPI.

use shell_core::{
    DockTheme, IconBitmap, MonitorMetrics, ScreenRect, SwitcherAppEntry, WindowSwitcherState,
};
use shell_ui::RectF;

use crate::glass_menu::gpu::{GlassDrop, MenuMaterial};
use crate::glass_menu::{LiquidMorphFrame, compute_fade_morph_frame};
use crate::menu_styler::MenuPalette;
use crate::menu_bar_icons::{blend_over, plot_ink_pixel, sd_rounded_box};
use crate::ui_text::{self, Align, TextStyle};
use mako_ui::glass_surface::box_blur;

const TILE_SIZE_DIP: f32 = 80.0;
const ICON_SIZE_DIP: f32 = 72.0;
const TILE_GAP_DIP: f32 = 0.0;
/// Around the row of icons, the same on every side.
const PAD_DIP: f32 = 14.0;
/// The drop under the chosen icon at rest: a rounded square, concentric with the panel's corners
/// (their radius is this plus `PAD_DIP`: 30, the Dock's own at its usual size).
const LENS_RADIUS_DIP: f32 = 16.0;
/// How the drop keeps its volume as it is drawn out `n` icons long: its ends are
/// `1 / (1 + DROP_END_GIVE * n)` of their size, its back `DROP_TAIL_GIVE` smaller still, and
/// once it is longer than an icon its middle pinches in, down to a waist `DROP_WAIST / (1 + n)`
/// of an icon's height.
const DROP_END_GIVE: f32 = 0.18;
const DROP_TAIL_GIVE: f32 = 0.10;
const DROP_WAIST: f32 = 0.62;
/// The Dock's tint level the glass has at least in Light mode, a little above the Dock's own
/// default (`0.12`): the same clear glass, a touch more opaque, as the Dock with its tint raised.
const LIGHT_TINT_LEVEL: f32 = 0.20;
/// The droplet the glass pours out of (DIPs across), this far below the pill's place: it
/// comes up from well under it, spreading on its way.
const DROPLET_DIP: f32 = 14.0;
const POUR_RISE_DIP: f32 = 96.0;
/// How much thinner the glass is for each part it is stretched past its width.
const POUR_THIN: f32 = 0.45;
/// The most the pour is drawn past its size (its springs pass it by about 6%), and the
/// half-width the stretch past it is measured on at most.
const POUR_LIMIT: f32 = 1.12;
const POUR_REACH_DIP: f32 = 220.0;
const SHADOW_PAD_DIP: f32 = 30.0;
const MAX_VISIBLE_SLOTS: usize = 9;
/// The chosen app's name under the panel: this far below it, in a box this high, with room around
/// the text for its shadow. The window is wide enough for `CAPTION_ROOM_DIP` of it even when the
/// panel is short.
const CAPTION_GAP_DIP: f32 = 8.0;
const CAPTION_LINE_DIP: f32 = 22.0;
const CAPTION_SIZE_DIP: f32 = 15.0;
const CAPTION_SHADOW_DIP: f32 = 10.0;
const CAPTION_ROOM_DIP: f32 = 320.0;
/// The shadow that keeps the white name readable on any screen: how far it spreads, and how dark
/// it is right at the letters.
const CAPTION_BLUR_DIP: f32 = 2.4;
const CAPTION_SHADE: f32 = 0.62;

/// Pixel-snapped geometry of the centered Liquid Glass Window Switcher capsule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SwitcherLayout {
    pub(crate) win_rect: ScreenRect,
    pub(crate) card: RectF,
    pub(crate) strip: RectF,
    pub(crate) tile_size: f32,
    pub(crate) tile_gap: f32,
    pub(crate) icon_size: f32,
    pub(crate) visible_slots: usize,
    pub(crate) corner_radius: f32,
    pub(crate) scale: f32,
}

impl SwitcherLayout {
    /// Computes the centered switcher window rect for `entry_count` apps on `monitor`.
    pub(crate) fn for_monitor(monitor: MonitorMetrics, entry_count: usize) -> Self {
        let s = monitor.dpi_scale.clamp(1.0, 2.5);
        let tile = (TILE_SIZE_DIP * s).round();
        let gap = (TILE_GAP_DIP * s).round();
        let icon = (ICON_SIZE_DIP * s).round();
        let pad = (PAD_DIP * s).round();
        let shadow_pad = (SHADOW_PAD_DIP * s).round();

        let work = monitor.work_area;
        let max_card_w = ((work.width as f32) - 64.0 * s).max(tile + pad * 2.0);
        let max_fit = (((max_card_w - pad * 2.0 + gap) / (tile + gap)).floor() as usize)
            .clamp(1, MAX_VISIBLE_SLOTS);
        let visible_slots = entry_count.clamp(1, max_fit);

        let strip_w = visible_slots as f32 * tile + visible_slots.saturating_sub(1) as f32 * gap;
        let card_w = (strip_w + pad * 2.0).min(max_card_w);
        let card_h = pad * 2.0 + tile;
        // As wide for one app as for as many as fit: the window, its glass and its place in the
        // capture are made once, and not again each time an app opens or closes.
        let widest = max_fit as f32 * tile + (max_fit - 1) as f32 * gap + pad * 2.0;
        let rest_w = widest.min(max_card_w) + shadow_pad * 2.0;
        let room = (CAPTION_ROOM_DIP * s).round().min(work.width as f32);
        // Widened by whole pixels on each side, so the panel stays on the pixel grid.
        let side = ((room - rest_w) * 0.5).max(0.0).floor();
        let card_x = (shadow_pad + side + (rest_w - shadow_pad * 2.0 - card_w) * 0.5).round();
        let strip_x = card_x + (card_w - strip_w) * 0.5;
        let strip = RectF::new(strip_x, shadow_pad + pad, strip_w, tile);

        // Room under the pill for the droplet it rises out of; the pill itself stays centered.
        let rise_room = (POUR_RISE_DIP * s).round();
        let win_w = (rest_w + side * 2.0).round() as i32;
        let rest_h = (card_h + shadow_pad * 2.0).round() as i32;
        let win_h = rest_h + rise_room as i32;
        let win_x = work.x + (work.width - win_w) / 2;
        let win_y = work.y + (work.height - rest_h) / 2;

        Self {
            win_rect: ScreenRect::new(win_x, win_y, win_w, win_h),
            card: RectF::new(card_x, shadow_pad, card_w, card_h),
            strip,
            tile_size: tile,
            tile_gap: gap,
            icon_size: icon,
            visible_slots,
            // Concentric with the drop's corners, `pad` inside them.
            corner_radius: ((LENS_RADIUS_DIP * s).round() + pad).min((card_h * 0.5).floor()),
            scale: s,
        }
    }

    /// Whether a window made for `self` will do for `other` as well.
    pub(crate) fn fits_window_of(&self, other: &Self) -> bool {
        self.win_rect == other.win_rect && self.scale == other.scale
    }

    /// The top of the name's line under the panel.
    fn caption_top(&self) -> f32 {
        (self.card.bottom() + CAPTION_GAP_DIP * self.scale).round()
    }

    #[inline]
    pub(crate) fn step_px(&self) -> f32 {
        self.tile_size + self.tile_gap
    }

    #[inline]
    pub(crate) fn slot_rect(&self, index: usize, scroll_slot: f32) -> RectF {
        let x = self.strip.x + (index as f32 - scroll_slot) * self.step_px();
        RectF::new(x, self.strip.y, self.tile_size, self.tile_size)
    }

    /// Hit-tests window-local `(lx, ly)` against visible icon slots.
    pub(crate) fn hit_test_slot(
        &self,
        lx: f32,
        ly: f32,
        entry_count: usize,
        scroll_slot: f32,
    ) -> Option<usize> {
        if !self.strip.contains(lx, ly) || entry_count == 0 {
            return None;
        }
        (0..entry_count).find(|&i| self.slot_rect(i, scroll_slot).contains(lx, ly))
    }
}

/// The glass and what is on it while it pours out or gathers back, as Control Center's glass
/// does: a droplet a little below its place that blooms into the pill, tall before wide, each a
/// little past its size and back, thinning as it stretches past (liquid keeps its volume).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SwitcherPose {
    /// The pill's centre at rest.
    cx: f32,
    cy: f32,
    /// The glass now: half its size, and how far below its place its centre still is.
    half_w: f32,
    half_h: f32,
    drop: f32,
    /// What is on the glass, scaled about its centre: it grows with the glass's width.
    content: f32,
    /// How opaque what is on the glass is (`0..=1`): it comes in once there is room for it.
    pub(crate) ink: f32,
}

impl SwitcherPose {
    /// The pose `tall` and `wide` into the pour (`WindowSwitcherState::pour`).
    pub(crate) fn at(layout: &SwitcherLayout, (tall, wide): (f32, f32)) -> Self {
        let wide = wide.clamp(0.0, POUR_LIMIT);
        let rise = tall.clamp(0.0, POUR_LIMIT);
        // Stretched past its width, it is that much thinner.
        let tall = rise - POUR_THIN * (wide - 1.0).max(0.0);
        let droplet = DROPLET_DIP * 0.5 * layout.scale;
        let half_h = (layout.card.height * 0.5 * tall).max(droplet);
        // Past its width it stretches as a pill of `POUR_REACH_DIP` would at most, so a long
        // pill wobbles no further than a short one (and stays inside its window).
        let rest_w = layout.card.width * 0.5;
        let past = (wide - 1.0).max(0.0) * rest_w.min(POUR_REACH_DIP * layout.scale);
        // Never narrower than it is tall: a droplet, then a pill.
        let half_w = (rest_w * wide.min(1.0) + past).max(half_h);
        Self {
            cx: layout.card.center_x(),
            cy: layout.card.center_y(),
            half_w,
            half_h,
            // It rises as it widens, the slower of the two, so the way up is seen; and lands as
            // the width does, a little past its place and back.
            drop: POUR_RISE_DIP * layout.scale * (1.0 - wide),
            content: (wide.min(1.0) + past / rest_w).max(0.05),
            ink: {
                let t = ((wide - 0.35) / 0.45).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            },
        }
    }

    /// The glass now.
    fn body(&self) -> RectF {
        RectF::new(
            self.cx - self.half_w,
            self.cy + self.drop - self.half_h,
            self.half_w * 2.0,
            self.half_h * 2.0,
        )
    }

    /// `r`, something on the glass, as it is drawn now.
    fn rect(&self, r: RectF) -> RectF {
        RectF::new(
            self.cx + (r.x - self.cx) * self.content,
            self.cy + (r.y - self.cy) * self.content + self.drop,
            r.width * self.content,
            r.height * self.content,
        )
    }
}

/// The switcher's glass `pour` (height, width) of the way out, at `opacity`.
pub(crate) fn switcher_morph_frame(
    layout: &SwitcherLayout,
    pour: (f32, f32),
    opacity: f32,
) -> LiquidMorphFrame {
    let body = SwitcherPose::at(layout, pour).body();
    // Round while it is a droplet, its corners once it is big enough for them.
    let radius = layout.corner_radius.min(body.height * 0.5).min(body.width * 0.5);
    compute_fade_morph_frame(
        body.center_x(),
        body.center_y(),
        body.width,
        body.height,
        radius,
        opacity.clamp(0.0, 1.0),
    )
}

/// The glass of the switcher shaped as `morph`: the Dock's own clear glass, drawn with the Dock's
/// lens, blur, tint and rim light (`MenuMaterial::with_dock_pill`), not a menu's frost. In Light
/// mode its tint is raised a little (`LIGHT_TINT_LEVEL`), as the Dock's is with its tint slider.
pub(crate) fn switcher_material(
    morph: &LiquidMorphFrame,
    drop: GlassDrop,
    layout: &SwitcherLayout,
    theme: &DockTheme,
) -> MenuMaterial {
    let scale = layout.scale;
    let mut morph_fx = morph.morph_fx;
    morph_fx[3] = 0.0;
    let mut pill = theme.clone();
    if !pill.mode.is_dark() {
        pill.tint_level = pill.tint_level.max(LIGHT_TINT_LEVEL);
    }
    MenuMaterial::new(
        morph.body,
        morph.meniscus,
        morph_fx,
        morph.bead,
        [0.0; 4],
        [0.0, 0.0],
        scale,
        theme,
        &MenuPalette::for_dock_theme(theme),
    )
    .with_dock_pill(&pill, scale)
    .with_dock_blur(&pill, scale)
    .with_bare_foreground_below(layout.card.bottom() + 1.0)
    .with_drop(drop, scale, theme)
}

/// The selection's drop (`WindowSwitcherState::drop_slots`) as it lies on the glass now. At rest
/// it is the rounded square under the chosen icon; flowing to another app it is drawn out from its
/// back to its front, its ends smaller and the neck between them thinner the longer it is, as
/// liquid keeps its volume.
pub(crate) fn switcher_drop(layout: &SwitcherLayout, state: &WindowSwitcherState) -> GlassDrop {
    let pose = SwitcherPose::at(layout, state.pour());
    let scroll = state.scroll_slot();
    let half = layout.tile_size * 0.5;
    let x_of = |slot: f32| layout.strip.x + (slot - scroll) * layout.step_px() + half;
    let (lead, tail) = state.drop_slots();
    let (lead_x, tail_x) = (x_of(lead), x_of(tail));
    let span = (lead_x - tail_x).abs();
    let long = span / layout.tile_size;
    let bulb = (1.0 + DROP_END_GIVE * long).recip();
    let back = bulb * (1.0 - DROP_TAIL_GIVE * long.min(1.0));
    let cy = layout.strip.center_y();
    let end = |x: f32, size: f32| {
        let h = half * size;
        let r = pose.rect(RectF::new(x - h, cy - h, h * 2.0, h * 2.0));
        [r.center_x(), r.center_y(), r.width * 0.5, r.height * 0.5]
    };
    let radius = LENS_RADIUS_DIP * layout.scale * pose.content;
    let (lead, tail) = (end(lead_x, bulb), end(tail_x, back));
    // Its middle pinches in only once it is drawn out longer than an icon.
    let pinch = (long - 0.6).clamp(0.0, 1.0);
    let pinch = pinch * pinch * (3.0 - 2.0 * pinch);
    let thin = half * DROP_WAIST / (1.0 + long) * pose.content;
    GlassDrop {
        lead,
        tail,
        lead_radius: radius * bulb,
        tail_radius: radius * back,
        waist: tail[3] + (thin - tail[3]) * pinch,
        alpha: state.opacity() * pose.ink,
    }
}

#[allow(clippy::too_many_arguments)]
fn fill_rounded_rect_clipped(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    r: RectF,
    radius: f32,
    clip: Option<RectF>,
    rgb: (u8, u8, u8),
    alpha: f32,
) {
    if alpha <= 0.002 || r.width <= 0.0 || r.height <= 0.0 {
        return;
    }
    let cx = r.center_x();
    let cy = r.center_y();
    let hw = r.width * 0.5;
    let hh = r.height * 0.5;
    let rad = radius.min(hw).min(hh);
    let mut min_x = (cx - hw - 1.5).floor().max(0.0) as i32;
    let mut max_x = (cx + hw + 1.5).ceil().min(bw as f32 - 1.0) as i32;
    let mut min_y = (cy - hh - 1.5).floor().max(0.0) as i32;
    let mut max_y = (cy + hh + 1.5).ceil().min(bh as f32 - 1.0) as i32;
    if let Some(c) = clip {
        min_x = min_x.max(c.x.floor() as i32);
        max_x = max_x.min(c.right().ceil() as i32 - 1);
        min_y = min_y.max(c.y.floor() as i32);
        max_y = max_y.min(c.bottom().ceil() as i32 - 1);
    }
    for py in min_y..=max_y {
        let dy = py as f32 + 0.5 - cy;
        for px in min_x..=max_x {
            let dx = px as f32 + 0.5 - cx;
            let d = sd_rounded_box(dx, dy, hw, hh, rad);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov > 0.004 {
                plot_ink_pixel(buf, bw, bh, px, py, cov, rgb, alpha);
            }
        }
    }
}

/// Blits `bmp` (premultiplied BGRA) scaled with bilinear/box sampling into `dst_rect`, clipped to
/// `clip` and attenuated by `opacity`.
#[allow(clippy::too_many_arguments)]
fn blit_icon_scaled(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    bmp: &IconBitmap,
    dst_rect: RectF,
    clip: RectF,
    opacity: f32,
) {
    if !bmp.is_valid() || opacity <= 0.004 || dst_rect.width < 1.0 || dst_rect.height < 1.0 {
        return;
    }
    let sw = bmp.width as usize;
    let sh = bmp.height as usize;
    let x0 = dst_rect.x.round() as i32;
    let y0 = dst_rect.y.round() as i32;
    let dw = dst_rect.width.round().max(1.0) as i32;
    let dh = dst_rect.height.round().max(1.0) as i32;

    let min_x = x0.max(clip.x.floor() as i32).max(0);
    let max_x = (x0 + dw - 1)
        .min(clip.right().ceil() as i32 - 1)
        .min(bw as i32 - 1);
    let min_y = y0.max(clip.y.floor() as i32).max(0);
    let max_y = (y0 + dh - 1)
        .min(clip.bottom().ceil() as i32 - 1)
        .min(bh as i32 - 1);
    if min_x > max_x || min_y > max_y {
        return;
    }

    let op_q = (opacity.clamp(0.0, 1.0) * 256.0).round() as u32;
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;

    for py in min_y..=max_y {
        let sy_f = ((py - y0) as f32 + 0.5) * scale_y - 0.5;
        let sy0 = (sy_f.floor() as i32).clamp(0, sh as i32 - 1) as usize;
        let sy1 = (sy0 + 1).min(sh - 1);
        let fy = (sy_f - sy0 as f32).clamp(0.0, 1.0);
        let row0 = &bmp.bgra_premul[sy0 * sw..(sy0 + 1) * sw];
        let row1 = &bmp.bgra_premul[sy1 * sw..(sy1 + 1) * sw];
        let dst_row = py as usize * bw;

        for px in min_x..=max_x {
            let sx_f = ((px - x0) as f32 + 0.5) * scale_x - 0.5;
            let sx0 = (sx_f.floor() as i32).clamp(0, sw as i32 - 1) as usize;
            let sx1 = (sx0 + 1).min(sw - 1);
            let fx = (sx_f - sx0 as f32).clamp(0.0, 1.0);

            let p00 = row0[sx0];
            let p10 = row0[sx1];
            let p01 = row1[sx0];
            let p11 = row1[sx1];
            if (p00 | p10 | p01 | p11) == 0 {
                continue;
            }
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            let chan = |shift: u32| -> u32 {
                let v = ((p00 >> shift) & 0xFF) as f32 * w00
                    + ((p10 >> shift) & 0xFF) as f32 * w10
                    + ((p01 >> shift) & 0xFF) as f32 * w01
                    + ((p11 >> shift) & 0xFF) as f32 * w11;
                (((v + 0.5) as u32) * op_q + 128) >> 8
            };
            let a = chan(24).min(255);
            if a == 0 {
                continue;
            }
            let r = chan(16).min(a);
            let g = chan(8).min(a);
            let b = chan(0).min(a);
            let src = (a << 24) | (r << 16) | (g << 8) | b;
            blend_over(&mut buf[dst_row + px as usize], src);
        }
    }
}

/// How white the square behind the chosen icon is, at its middle.
fn lens_fill(dark: bool) -> f32 {
    if dark { 0.16 } else { 0.44 }
}

/// The square behind the chosen icon where the glass cannot draw its drop (the plain backdrop):
/// whiter than the glass, lit along its top edge.
fn paint_plain_square(buf: &mut [u32], (bw, bh): (usize, usize), drop: GlassDrop, dark: bool) {
    let [cx, cy, hw, hh] = drop.lead;
    let r = RectF::new(cx - hw, cy - hh, hw * 2.0, hh * 2.0);
    fill_rounded_rect_clipped(
        buf,
        bw,
        bh,
        r,
        drop.lead_radius,
        None,
        (255, 255, 255),
        lens_fill(dark) * drop.alpha,
    );
}

/// `name` in white on its own soft shadow, as it stands under the panel: drawn once per name, then
/// only faded. Cut short with an ellipsis where it is wider than the window.
pub(crate) fn caption_bitmap(layout: &SwitcherLayout, name: &str) -> IconBitmap {
    let s = layout.scale;
    let pad = (CAPTION_SHADOW_DIP * s).round();
    let style = TextStyle::new(true, CAPTION_SIZE_DIP, s);
    let room = (layout.win_rect.width as f32 - pad * 2.0).max(1.0);
    let text_w = (ui_text::measure(name, style).ceil() + 1.0).min(room);
    let w = (text_w + pad * 2.0) as usize;
    let h = ((CAPTION_LINE_DIP * s).round() + pad * 2.0) as usize;
    let line = RectF::new(pad, pad, text_w, h as f32 - pad * 2.0);
    let mut text = vec![0u32; w * h];
    let white = ui_text::argb((255, 255, 255), 1.0);
    ui_text::draw_line(&mut text, (w, h), name, line, style, Align::Center, white);

    let mut shade: Vec<[f32; 4]> = text
        .iter()
        .map(|&px| [(px >> 24) as f32 / 255.0, 0.0, 0.0, 0.0])
        .collect();
    let r = (CAPTION_BLUR_DIP * s).round().max(1.0) as usize;
    for _ in 0..2 {
        box_blur(&mut shade, w, h, r, true);
        box_blur(&mut shade, w, h, r, false);
    }
    let pixels = text
        .iter()
        .zip(&shade)
        .map(|(&px, shade)| {
            // Blurred, thin strokes lose most of their darkness: brought back before it is capped.
            let a = (shade[0] * 2.4).min(1.0) * CAPTION_SHADE;
            let mut out = ((a * 255.0).round() as u32) << 24;
            blend_over(&mut out, px);
            out
        })
        .collect();
    IconBitmap::new(w as u32, h as u32, pixels)
}

/// Paints the Window Switcher foreground (the icons, and `caption`, the chosen app's name, under
/// the panel) into `overlay`, in the glass's pose while it opens or closes. The chosen app's
/// drop is the glass's own (`switcher_drop`); with `plain_square` (a backdrop that cannot draw
/// it) a plain square stands in for it.
pub(crate) fn paint_switcher_overlay<'a>(
    overlay: &mut [u32],
    layout: &SwitcherLayout,
    state: &WindowSwitcherState,
    mut icon_for: impl FnMut(&SwitcherAppEntry) -> Option<&'a IconBitmap>,
    caption: Option<&IconBitmap>,
    dark: bool,
    plain_square: bool,
) {
    overlay.fill(0);
    let pose = SwitcherPose::at(layout, state.pour());
    let alpha = state.opacity() * pose.ink;
    if alpha <= 0.004 || state.entries().is_empty() {
        return;
    }

    let bw = layout.win_rect.width as usize;
    let bh = layout.win_rect.height as usize;
    // Sizes follow the pose, so the content stays in step with the glass.
    let s = layout.scale * pose.content;
    let scroll = state.scroll_slot();
    let strip_clip = pose.rect(RectF::new(
        layout.strip.x - 4.0 * layout.scale,
        layout.strip.y - 4.0 * layout.scale,
        layout.strip.width + 8.0 * layout.scale,
        layout.strip.height + 8.0 * layout.scale,
    ));
    // 1. Where the glass cannot draw the chosen app's drop, a plain square under it.
    if plain_square {
        paint_plain_square(overlay, (bw, bh), switcher_drop(layout, state), dark);
    }

    // 2. The app icons, all alike (hidden and minimized apps too, as macOS shows them).
    for (idx, entry) in state.entries().iter().enumerate() {
        let slot = layout.slot_rect(idx, scroll);
        let icon_pad = (slot.width - layout.icon_size) * 0.5;
        let icon_r = pose.rect(RectF::new(
            slot.x + icon_pad,
            slot.y + icon_pad,
            layout.icon_size,
            layout.icon_size,
        ));
        if icon_r.right() < strip_clip.x || icon_r.x > strip_clip.right() {
            continue;
        }
        if let Some(bmp) = icon_for(entry) {
            blit_icon_scaled(overlay, bw, bh, bmp, icon_r, strip_clip, alpha);
        } else {
            // A plain squircle with the app's initial while its icon loads.
            fill_rounded_rect_clipped(
                overlay,
                bw,
                bh,
                icon_r,
                icon_r.width * 0.225,
                Some(strip_clip),
                if dark { (92, 98, 112) } else { (172, 178, 190) },
                0.9 * alpha,
            );
            let mut initial = [0u8; 4];
            let initial = entry
                .display_name
                .chars()
                .next()
                .unwrap_or('?')
                .to_ascii_uppercase()
                .encode_utf8(&mut initial);
            ui_text::draw_line_clipped(
                overlay,
                (bw, bh),
                initial,
                icon_r,
                Some(strip_clip),
                TextStyle::new(true, 26.0, s),
                Align::Center,
                ui_text::argb((255, 255, 255), alpha),
            );
        }
    }

    // 3. The chosen app's name under the panel, in the middle.
    if let Some(bmp) = caption {
        let pad = (CAPTION_SHADOW_DIP * layout.scale).round();
        let (w, h) = (bmp.width as f32, bmp.height as f32);
        let x = (layout.card.center_x() - w * 0.5).round();
        blit_icon_scaled(
            overlay,
            bw,
            bh,
            bmp,
            RectF::new(x, layout.caption_top() - pad, w, h),
            RectF::new(0.0, 0.0, bw as f32, bh as f32),
            state.opacity() * state.caption().1,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::WindowId;

    fn test_monitor(w: i32, h: i32, dpi: f32) -> MonitorMetrics {
        MonitorMetrics {
            screen_rect: ScreenRect::new(0, 0, w, h),
            work_area: ScreenRect::new(0, 30, w, h - 30),
            dpi_scale: dpi,
        }
    }

    fn sample_entries(n: usize) -> Vec<SwitcherAppEntry> {
        (0..n)
            .map(|i| SwitcherAppEntry {
                app_id: format!("app{i}"),
                display_name: format!("App {i}"),
                exec_path: format!(r"C:\Apps\app{i}.exe"),
                primary_window: WindowId(i as u64 + 1),
                windows: if i == 1 {
                    vec![WindowId(2), WindowId(20), WindowId(21)]
                } else {
                    vec![WindowId(i as u64 + 1)]
                },
                is_minimized: i == 2,
                is_focused: i == 0,
            })
            .collect()
    }

    #[test]
    fn the_icons_sit_in_the_middle_of_a_rounded_panel_concentric_with_the_drop() {
        for dpi in [1.0_f32, 1.5, 2.0] {
            let layout = SwitcherLayout::for_monitor(test_monitor(1920, 1080, dpi), 6);
            let (card, strip) = (layout.card, layout.strip);
            assert!((card.center_x() - strip.center_x()).abs() < 0.01);
            assert!((card.center_y() - strip.center_y()).abs() < 0.01);
            let pad = strip.y - card.y;
            assert!((pad - (PAD_DIP * dpi).round()).abs() < 0.01);
            // Less round than a pill, with the drop's corners `pad` inside its own.
            assert!(layout.corner_radius < card.height * 0.5 - 4.0 * dpi);
            assert_eq!(layout.corner_radius, (LENS_RADIUS_DIP * dpi).round() + pad);
        }
    }

    #[test]
    fn the_name_fits_under_the_panel_in_the_middle_whatever_the_panels_width() {
        for dpi in [1.0_f32, 1.5, 2.0] {
            for apps in [1, 2, 3, 6, 9] {
                let layout = SwitcherLayout::for_monitor(test_monitor(1920, 1080, dpi), apps);
                let (win_w, win_h) = (layout.win_rect.width as usize, layout.win_rect.height as usize);
                assert!((layout.card.center_x() - win_w as f32 * 0.5).abs() <= 0.5);
                assert_eq!(layout.card.x.fract(), 0.0);
                let mut state = rest_state(&layout, apps);
                let icon = crate::icons::generate_mako_folder_icon(84);
                for name in ["Edge", "Windows Subsystem for Linux, um nome bem comprido que nao cabe"] {
                    let caption = caption_bitmap(&layout, name);
                    assert!(caption.width as usize <= win_w, "{apps} apps: {}", caption.width);
                    let mut overlay = vec![0u32; win_w * win_h];
                    let icon_for = |_: &SwitcherAppEntry| Some(&icon);
                    paint_switcher_overlay(
                        &mut overlay, &layout, &state, icon_for, Some(&caption), false, false,
                    );
                    // All of it below the panel, its shadow clear of the window's last row.
                    let below = layout.card.bottom().ceil() as usize * win_w;
                    assert!(overlay[below..].contains(&0xFFFF_FFFF));
                    assert!(overlay[win_w * (win_h - 1)..].iter().all(|&px| px == 0));
                }
                // Cancelled, it goes before the glass has gathered.
                state.cancel();
                for _ in 0..12 {
                    state.step(1.0 / 120.0);
                }
                assert_eq!(state.caption().1, 0.0);
            }
        }
    }

    fn rest_state(layout: &SwitcherLayout, n: usize) -> WindowSwitcherState {
        let mut state = WindowSwitcherState::new();
        state.set_visible_slots(layout.visible_slots);
        assert!(state.open(sample_entries(n), false));
        while state.is_animating() {
            state.step(1.0 / 120.0);
        }
        state
    }

    #[test]
    fn the_drop_is_the_chosen_square_at_rest_and_draws_out_keeping_its_volume() {
        for dpi in [1.0_f32, 2.0] {
            let layout = SwitcherLayout::for_monitor(test_monitor(1920, 1080, dpi), 6);
            let mut state = rest_state(&layout, 6);
            // At rest: exactly the square under the chosen icon, one piece, nothing melting.
            let rest = switcher_drop(&layout, &state);
            let slot = layout.slot_rect(1, 0.0);
            let half = layout.tile_size * 0.5;
            assert_eq!(rest.lead, [slot.center_x(), slot.center_y(), half, half]);
            assert_eq!(rest.lead, rest.tail);
            assert_eq!((rest.waist, rest.alpha), (half, 1.0));
            assert_eq!(rest.lead_radius, LENS_RADIUS_DIP * dpi);

            // Its outline: each end's outer half, and between the ends a height pinched by
            // `sin^2` (half of it on average) toward the waist.
            let area = |d: &GlassDrop| {
                let ends = 2.0 * (d.lead[2] * d.lead[3] + d.tail[2] * d.tail[3]);
                let mean = (d.lead[3] + d.tail[3]) * 0.5;
                let between = mean - (mean - d.waist).max(0.0) * 0.5;
                ends + (d.lead[0] - d.tail[0]).abs() * between * 2.0
            };
            let rest_area = area(&rest);
            // By a key: under the mouse it does not travel.
            state.step_selection(3);
            let mut drawn_out = false;
            while state.is_animating() {
                state.step(1.0 / 120.0);
                let drop = switcher_drop(&layout, &state);
                let span = (drop.lead[0] - drop.tail[0]).abs();
                if span > half {
                    drawn_out = true;
                    // Front ahead, the back no bigger than the front, the waist thinner than both.
                    assert!(drop.lead[0] > drop.tail[0]);
                    assert!(drop.tail[3] <= drop.lead[3]);
                    assert!(drop.waist <= drop.tail[3]);
                    // Roughly as much liquid as at rest, however long it is drawn out.
                    let ratio = area(&drop) / rest_area;
                    assert!((0.7..1.45).contains(&ratio), "{ratio} at {span} px");
                }
                // Never off the row of icons.
                for end in [drop.lead, drop.tail] {
                    assert!(end[0] - end[2] >= layout.strip.x - 1.0);
                    assert!(end[0] + end[2] <= layout.strip.right() + 1.0 + 0.1 * half);
                }
            }
            assert!(drawn_out, "a move of three apps draws the drop out");
            let landed = switcher_drop(&layout, &state);
            let slot = layout.slot_rect(4, 0.0);
            assert_eq!(landed.lead, [slot.center_x(), slot.center_y(), half, half]);
            assert_eq!(landed.lead, landed.tail);
        }
    }

    #[test]
    fn the_pour_blooms_from_a_droplet_below_into_the_pill_and_stays_in_the_window() {
        for dpi in [1.0_f32, 1.5, 2.0] {
            let layout = SwitcherLayout::for_monitor(test_monitor(1920, 1080, dpi), 6);
            // Poured out: the glass is the card, and content is drawn where it is hit.
            let open = SwitcherPose::at(&layout, (1.0, 1.0));
            assert_eq!(open.body(), layout.card);
            assert_eq!(open.rect(layout.slot_rect(2, 0.0)), layout.slot_rect(2, 0.0));
            assert_eq!(open.ink, 1.0);
            // It starts as a round droplet below its place, with nothing on it yet.
            let start = SwitcherPose::at(&layout, (0.0, 0.0));
            let drop = start.body();
            assert_eq!(drop.width, drop.height);
            assert!(drop.width <= 16.0 * dpi && drop.center_y() > layout.card.center_y());
            assert_eq!(start.ink, 0.0);
            // Stretched past its width, it is thinner; never out of the window, never taller
            // than wide.
            assert!(SwitcherPose::at(&layout, (1.0, 1.06)).body().height < layout.card.height);
            let (win_w, win_h) = (layout.win_rect.width as f32, layout.win_rect.height as f32);
            for tall in 0..=13 {
                for wide in 0..=13 {
                    let pour = (tall as f32 / 10.0, wide as f32 / 10.0);
                    let body = SwitcherPose::at(&layout, pour).body();
                    assert!(body.width >= body.height, "{pour:?}: {body:?}");
                    assert!(
                        body.x >= 0.0
                            && body.y >= 0.0
                            && body.right() <= win_w
                            && body.bottom() <= win_h,
                        "{pour:?}: {body:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn layout_centers_caps_visible_slots_and_hit_tests_accurately() {
        for (w, h, dpi) in [(1920, 1080, 1.0), (2560, 1440, 1.5), (3840, 2160, 2.0)] {
            let mon = test_monitor(w, h, dpi);
            let layout = SwitcherLayout::for_monitor(mon, 16);
            assert!(layout.visible_slots <= MAX_VISIBLE_SLOTS);
            assert!(layout.win_rect.x + layout.card.x as i32 >= 0);
            assert!(layout.win_rect.x + layout.card.right() as i32 <= w);

            let r0 = layout.slot_rect(0, 0.0);
            assert_eq!(layout.hit_test_slot(r0.center_x(), r0.center_y(), 16, 0.0), Some(0));
            let r2 = layout.slot_rect(2, 0.0);
            assert_eq!(layout.hit_test_slot(r2.center_x(), r2.center_y(), 16, 0.0), Some(2));
            assert_eq!(layout.hit_test_slot(0.0, 0.0, 16, 0.0), None);
        }
    }

    #[test]
    fn switcher_overlay_renders_light_dark_and_dpis() {
        for &dpi in &[1.0_f32, 1.5, 2.0] {
            let entries = sample_entries(5);
            let layout = SwitcherLayout::for_monitor(test_monitor(1920, 1080, dpi), entries.len());
            let mut state = WindowSwitcherState::new();
            state.set_visible_slots(layout.visible_slots);
            assert!(state.open(entries, false));
            for _ in 0..120 {
                state.step(1.0 / 120.0);
            }

            let len = (layout.win_rect.width * layout.win_rect.height) as usize;
            let mut light = vec![0u32; len];
            let mut dark = vec![0u32; len];
            let icon = crate::icons::generate_mako_folder_icon(84);

            paint_switcher_overlay(&mut light, &layout, &state, |_| Some(&icon), None, false, true);
            paint_switcher_overlay(&mut dark, &layout, &state, |_| Some(&icon), None, true, true);

            assert!(light.iter().any(|&p| (p >> 24) > 180));
            assert!(dark.iter().any(|&p| (p >> 24) > 180));
            assert_ne!(light, dark);
        }
    }

    /// A desktop-like backdrop: a wallpaper sweep on top, dark and light windows with text-like
    /// lines below.
    fn desktop_backdrop(w: u32, h: u32) -> Vec<u32> {
        (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                    let line = y % 18 >= 6 && y % 18 < 12 && (x * 7 + y * 3) % 97 < 70;
                    let (r, g, b) = if v < 0.4 {
                        let blob = (-((u - 0.7).powi(2) + (v - 0.2).powi(2)) * 18.0).exp();
                        (
                            (70.0 + 170.0 * u + 40.0 * blob) as u32,
                            (60.0 + 60.0 * v + 120.0 * blob) as u32,
                            (190.0 - 120.0 * u + 30.0 * blob) as u32,
                        )
                    } else if u < 0.5 {
                        if line { (206, 210, 218) } else { (30, 31, 34) }
                    } else if line {
                        (32, 32, 32)
                    } else {
                        (255, 255, 255)
                    };
                    0xFF00_0000 | (r.min(255) << 16) | (g.min(255) << 8) | b.min(255)
                })
            })
            .collect()
    }

    /// An app window behind the switcher: a dark or light editor, lines of text with a few
    /// coloured words, as most of a real screen is (not a wallpaper's colours).
    fn app_backdrop(w: u32, h: u32, dark: bool) -> Vec<u32> {
        let (paper, ink) = if dark { (30u32, 204u32) } else { (250, 44) };
        let words = [(86u32, 156u32, 214u32), (206, 145, 120), (78, 201, 176), (ink, ink, ink)];
        (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let row = y / 22;
                    let in_line = y % 22 >= 7 && y % 22 < 15;
                    let indent = (row * 37 % 5) * 24;
                    let end = indent + 140 + (row * 131 % 420);
                    let word = (x + row * 13) / 46;
                    let gap = (x + row * 13) % 46 >= 40;
                    let (r, g, b) = if in_line && x >= indent && x < end && !gap {
                        words[((word + row) % 7).min(3) as usize]
                    } else {
                        (paper, paper, paper + u32::from(dark) * 2)
                    };
                    0xFF00_0000 | (r << 16) | (g << 8) | b
                })
            })
            .collect()
    }

    /// The middle `w` x `h` of a raw BGRA screen capture `cols` wide.
    fn screen_crop(raw: &[u8], cols: u32, w: u32, h: u32) -> Vec<u32> {
        let rows = raw.len() as u32 / 4 / cols;
        let (x0, y0) = (cols.saturating_sub(w) / 2, rows.saturating_sub(h) / 2);
        (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let i = (((y0 + y).min(rows - 1) * cols + (x0 + x).min(cols - 1)) * 4) as usize;
                    let [b, g, r, _] = [raw[i], raw[i + 1], raw[i + 2], raw[i + 3]];
                    0xFF00_0000 | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b)
                })
            })
            .collect()
    }

    /// The switcher through the real glass shader (headless, no window) over a desktop-like
    /// backdrop, in both themes at 1x and 2x: at rest, gliding to another app, going
    /// round the end (`wrap-NN`), and opening (`open-NN`, after NN frames at 120 Hz); as
    /// `switcher-*.png`. At rest and gliding it is also drawn over a dark and a light app
    /// (`-dark-app`, `-light-app`) and, with `MAKO_SWITCHER_BACKDROP` naming a raw BGRA capture
    /// 1920 px wide, over the middle of that screen (`-screen`):
    /// `MAKO_SWITCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows switcher_glass_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn switcher_glass_snapshot() {
        use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
        let Some(dir) = std::env::var_os("MAKO_SWITCHER_SNAPSHOT_DIR").map(std::path::PathBuf::from)
        else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let icon = crate::icons::generate_mako_folder_icon(160);
        let screen = std::env::var_os("MAKO_SWITCHER_BACKDROP").and_then(|p| std::fs::read(p).ok());
        for (theme_name, theme) in [("light", DockTheme::light()), ("dark", DockTheme::dark())] {
            for dpi in [1.0f32, 2.0] {
                for state_name in [
                    "rest", "glide", "open-03", "open-06", "open-09", "open-12",
                    "open-16", "open-22", "open-30", "open-44", "flow-02", "flow-04", "flow-06",
                    "flow-09", "flow-12", "flow-16", "flow-22", "flow-30", "wrap-03", "wrap-05",
                    "wrap-07", "wrap-09", "wrap-12", "wrap-16", "wrap-24",
                ] {
                    let mut entries = sample_entries(6);
                    entries[1].display_name = "Google Chrome".into();
                    entries[3].display_name = "Visual Studio Code".into();
                    entries[4].display_name = "Explorador de Arquivos".into();
                    let layout =
                        SwitcherLayout::for_monitor(test_monitor(1920, 1080, dpi), entries.len());
                    let mut state = WindowSwitcherState::new();
                    state.set_visible_slots(layout.visible_slots);
                    assert!(state.open(entries, false));
                    let settle = state_name
                        .strip_prefix("open-")
                        .map_or(240, |n| n.parse::<usize>().unwrap());
                    for _ in 0..settle {
                        state.step(1.0 / 120.0);
                    }
                    match state_name {
                        "glide" => {
                            state.select_index(3);
                            for _ in 0..4 {
                                state.step(1.0 / 120.0);
                            }
                        }
                        flow if flow.starts_with("flow-") => {
                            state.select_index(4);
                            for _ in 0..flow[5..].parse::<usize>().unwrap() {
                                state.step(1.0 / 120.0);
                            }
                        }
                        wrap if wrap.starts_with("wrap-") => {
                            state.step_selection(-2);
                            while state.is_animating() {
                                state.step(1.0 / 120.0);
                            }
                            state.step_selection(1);
                            for _ in 0..wrap[5..].parse::<usize>().unwrap() {
                                state.step(1.0 / 120.0);
                            }
                        }
                        _ => {}
                    }
                    let (w, h) = (layout.win_rect.width as u32, layout.win_rect.height as u32);
                    let mut overlay = vec![0u32; (w * h) as usize];
                    let caption = caption_bitmap(&layout, state.caption().0);
                    paint_switcher_overlay(
                        &mut overlay,
                        &layout,
                        &state,
                        |e| (e.app_id != "app4").then_some(&icon),
                        Some(&caption),
                        theme.mode.is_dark(),
                        false,
                    );
                    let morph = switcher_morph_frame(&layout, state.pour(), state.opacity());
                    let drop = switcher_drop(&layout, &state);
                    let material = switcher_material(&morph, drop, &layout, &theme);
                    let mut backdrops = vec![("", desktop_backdrop(w, h))];
                    if matches!(state_name, "rest" | "glide") {
                        backdrops.push(("-dark-app", app_backdrop(w, h, true)));
                        backdrops.push(("-light-app", app_backdrop(w, h, false)));
                        if let Some(raw) = &screen {
                            backdrops.push(("-screen", screen_crop(raw, 1920, w, h)));
                        }
                    }
                    for (behind, backdrop) in &backdrops {
                        let out = gpu.render((w, h), backdrop, &overlay, material).unwrap();
                        let rgb: Vec<u8> = out
                            .iter()
                            .zip(backdrop)
                            .flat_map(|(&px, &bg)| {
                                let a = (px >> 24) as f32 / 255.0;
                                [16u32, 8, 0].map(|shift| {
                                    let fg = ((px >> shift) & 0xFF) as f32;
                                    let under = ((bg >> shift) & 0xFF) as f32;
                                    (fg + under * (1.0 - a)).round().clamp(0.0, 255.0) as u8
                                })
                            })
                            .collect();
                        let dpi = dpi as u32;
                        std::fs::write(
                            dir.join(format!("switcher-{theme_name}-{dpi}x-{state_name}{behind}.png")),
                            crate::test_png::encode_png(w, h, &rgb),
                        )
                        .unwrap();
                    }
                }
            }
        }
    }
}

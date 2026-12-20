//! Pure geometry and antialiased CPU foreground overlay renderer for the Liquid Glass System HUD.
//!
//! Renders over `MenuShader` (sharing the Dock's live DWM/DXGI desktop capture) or `HostBackdrop`
//! fallback with zero per-frame allocations, crisp SDF icons, spring-driven fill bar, and high
//! legibility in both Light and Dark themes across 100%–200% DPI.

use shell_core::{IconBitmap, Language, MonitorMetrics, ScreenRect, SystemHudKind, ui_strings};
use shell_ui::RectF;

use crate::glass_menu::{LiquidMorphFrame, compute_fade_morph_frame};
use crate::menu_bar_icons::{plot_ink_pixel, sd_rounded_box};
use crate::panel_glyphs;
use crate::ui_text::{self, Align, TextStyle};

const PILL_W_DIP: f32 = 272.0;
const PILL_H_DIP: f32 = 54.0;
const MEDIA_PILL_W_DIP: f32 = 316.0;
const MEDIA_PILL_H_DIP: f32 = 62.0;
const SHADOW_PAD_DIP: f32 = 28.0;
/// Resting clearance above the bottom work-area edge so the HUD clears the Dock cleanly.
const BOTTOM_CLEARANCE_DIP: f32 = 116.0;

/// Pixel-snapped geometry of the floating HUD window and its glass capsule.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct HudLayout {
    pub(crate) win_rect: ScreenRect,
    pub(crate) card: RectF,
    pub(crate) corner_radius: f32,
    pub(crate) scale: f32,
}

impl HudLayout {
    /// Computes the centered HUD window rect above the Dock on `monitor` for the given HUD kind.
    /// `lift` is how much higher than usual that has the Dock (`above_dock`), in points.
    pub(crate) fn for_monitor_kind(monitor: MonitorMetrics, kind: SystemHudKind, lift: f32) -> Self {
        let s = monitor.dpi_scale.clamp(1.0, 2.5);
        let (base_w, base_h) = match kind {
            SystemHudKind::MediaTrack => (MEDIA_PILL_W_DIP, MEDIA_PILL_H_DIP),
            SystemHudKind::Volume | SystemHudKind::Brightness => (PILL_W_DIP, PILL_H_DIP),
        };
        let pill_w = (base_w * s).round();
        let pill_h = (base_h * s).round();
        let pad = (SHADOW_PAD_DIP * s).round();
        let win_w = (pill_w + pad * 2.0) as i32;
        let win_h = (pill_h + pad * 2.0) as i32;

        let work = monitor.work_area;
        let screen = monitor.screen_rect;
        let cx = work.x + work.width / 2;
        let pill_x = (cx - (pill_w as i32) / 2).clamp(
            screen.x + (12.0 * s).round() as i32,
            screen.right() - pill_w as i32 - (12.0 * s).round() as i32,
        );
        let desired_bottom = work.bottom() - ((BOTTOM_CLEARANCE_DIP + lift) * s).round() as i32;
        let min_y = work.y + (16.0 * s).round() as i32;
        let max_y = (screen.bottom() - pill_h as i32 - (16.0 * s).round() as i32).max(min_y);
        let pill_y = (desired_bottom - pill_h as i32).clamp(min_y, max_y);

        Self {
            win_rect: ScreenRect::new(pill_x - pad as i32, pill_y - pad as i32, win_w, win_h),
            card: RectF::new(pad, pad, pill_w, pill_h),
            corner_radius: pill_h * 0.5,
            scale: s,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_monitor(monitor: MonitorMetrics) -> Self {
        Self::for_monitor_kind(monitor, SystemHudKind::Volume, 0.0)
    }
}

/// How much higher a HUD goes for a Dock at the bottom set further from its edge than usual. One
/// that keeps its strip of the screen has moved the work area up itself.
pub(crate) fn above_dock(dock: shell_core::DockPreferences) -> f32 {
    if dock.position == shell_core::DockPosition::Bottom && !dock.hide_mode.reserves() {
        (dock.edge_gap - shell_core::DockPreferences::EDGE_GAP).max(0.0)
    } else {
        0.0
    }
}

/// Computes the live Liquid Glass capsule shape for the current morph progress (`0.0..=1.0`).
pub(crate) fn hud_morph_frame(
    layout: &HudLayout,
    morph_t: f32,
    opacity: f32,
) -> LiquidMorphFrame {
    let t = morph_t.clamp(0.0, 1.05);
    let ht = (0.50 + 0.50 * t).clamp(0.42, 1.04);
    let wt = (0.58 + 0.42 * ((t - 0.08) / 0.92).clamp(0.0, 1.05)).clamp(0.46, 1.03);
    let w = (layout.card.width * wt).max(layout.card.height);
    let h = (layout.card.height * ht).max(20.0 * layout.scale);
    let rise_y = (1.0 - t.clamp(0.0, 1.0)) * 10.0 * layout.scale;
    let cx = layout.card.center_x();
    let cy = layout.card.center_y() + rise_y;
    let r = (h * 0.5).min(w * 0.5);
    compute_fade_morph_frame(cx, cy, w, h, r, opacity.clamp(0.0, 1.0))
}

fn fill_rounded_rect(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    r: RectF,
    radius: f32,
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
    let min_x = (cx - hw - 1.5).floor().max(0.0) as i32;
    let max_x = (cx + hw + 1.5).ceil().min(bw as f32 - 1.0) as i32;
    let min_y = (cy - hh - 1.5).floor().max(0.0) as i32;
    let max_y = (cy + hh + 1.5).ceil().min(bh as f32 - 1.0) as i32;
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

/// Blits a cached Cupertino icon mask centered on `(cx, cy)`.
#[allow(clippy::too_many_arguments)]
fn draw_hud_symbol(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    icon: char,
    cx: f32,
    cy: f32,
    size_px: f32,
    rgb: (u8, u8, u8),
    alpha: f32,
) {
    if alpha <= 0.002 {
        return;
    }
    let side = size_px.round().clamp(8.0, 96.0) as u32;
    let mask = panel_glyphs::symbol_mask(icon, side);
    let x0 = (cx - side as f32 * 0.5).round() as i32;
    let y0 = (cy - side as f32 * 0.5).round() as i32;
    for (i, &a) in mask.iter().enumerate() {
        if a == 0 {
            continue;
        }
        let px = x0 + (i as u32 % side) as i32;
        let py = y0 + (i as u32 / side) as i32;
        plot_ink_pixel(buf, bw, bh, px, py, f32::from(a) / 255.0, rgb, alpha);
    }
}

/// Blits a rounded-corner `IconBitmap` with bilinear sampling and subtle specular rim.
#[allow(clippy::too_many_arguments)]
fn draw_rounded_artwork(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    r: RectF,
    radius: f32,
    bmp: &IconBitmap,
    alpha: f32,
    dark: bool,
) {
    if alpha <= 0.004 || !bmp.is_valid() || r.width <= 0.0 || r.height <= 0.0 {
        return;
    }
    let sw = bmp.width as f32;
    let sh = bmp.height as f32;
    let cx = r.center_x();
    let cy = r.center_y();
    let hw = r.width * 0.5;
    let hh = r.height * 0.5;
    let rad = radius.min(hw).min(hh);
    let min_x = (cx - hw - 1.5).floor().max(0.0) as i32;
    let max_x = (cx + hw + 1.5).ceil().min(bw as f32 - 1.0) as i32;
    let min_y = (cy - hh - 1.5).floor().max(0.0) as i32;
    let max_y = (cy + hh + 1.5).ceil().min(bh as f32 - 1.0) as i32;

    for py in min_y..=max_y {
        let fy = py as f32 + 0.5;
        let dy = fy - cy;
        let v = ((fy - r.y) / r.height).clamp(0.0, 1.0) * (sh - 1.0);
        let y0 = v.floor() as u32;
        let y1 = (y0 + 1).min(bmp.height - 1);
        let ty = v - y0 as f32;
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let dx = fx - cx;
            let d = sd_rounded_box(dx, dy, hw, hh, rad);
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov <= 0.004 {
                continue;
            }
            let u = ((fx - r.x) / r.width).clamp(0.0, 1.0) * (sw - 1.0);
            let x0 = u.floor() as u32;
            let x1 = (x0 + 1).min(bmp.width - 1);
            let tx = u - x0 as f32;

            let sample = |sx: u32, sy: u32| -> [f32; 4] {
                let p = bmp.bgra_premul[(sy * bmp.width + sx) as usize];
                [
                    ((p >> 24) & 0xFF) as f32,
                    ((p >> 16) & 0xFF) as f32,
                    ((p >> 8) & 0xFF) as f32,
                    (p & 0xFF) as f32,
                ]
            };
            let c00 = sample(x0, y0);
            let c10 = sample(x1, y0);
            let c01 = sample(x0, y1);
            let c11 = sample(x1, y1);
            let bilerp = |i: usize| {
                let top = c00[i] + (c10[i] - c00[i]) * tx;
                let bot = c01[i] + (c11[i] - c01[i]) * tx;
                top + (bot - top) * ty
            };
            let sa = (bilerp(0) / 255.0).clamp(0.0, 1.0);
            let (sr, sg, sb) = if sa > 0.004 {
                (
                    (bilerp(1) / sa).clamp(0.0, 255.0) as u8,
                    (bilerp(2) / sa).clamp(0.0, 255.0) as u8,
                    (bilerp(3) / sa).clamp(0.0, 255.0) as u8,
                )
            } else {
                (0, 0, 0)
            };
            plot_ink_pixel(buf, bw, bh, px, py, cov, (sr, sg, sb), sa * alpha);

            // Hairline specular glass border around the artwork edge.
            if d > -1.35 && d < 0.45 {
                let rim_cov = (1.0 - ((d + 0.45).abs() / 0.9)).clamp(0.0, 1.0) * cov;
                let rim_rgb = if dark { (255, 255, 255) } else { (18, 24, 34) };
                let rim_a = if dark { 0.24 } else { 0.14 };
                plot_ink_pixel(buf, bw, bh, px, py, rim_cov, rim_rgb, rim_a * alpha);
            }
        }
    }
}

#[inline]
const fn hud_ink_rgb(dark: bool) -> (u8, u8, u8) {
    if dark { (248, 250, 255) } else { (18, 24, 34) }
}

#[inline]
const fn hud_muted_rgb(dark: bool) -> (u8, u8, u8) {
    if dark { (194, 202, 218) } else { (72, 82, 98) }
}

/// Paints the Media Track HUD foreground: rounded album art (or musical-note fallback), stacked
/// track title + artist, and play/pause status glyph.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_media_hud_overlay(
    overlay: &mut [u32],
    layout: &HudLayout,
    title: &str,
    artist: &str,
    playing: bool,
    artwork: Option<&IconBitmap>,
    dark: bool,
    accent: (u8, u8, u8),
    ink_alpha: f32,
) {
    overlay.fill(0);
    let alpha = ink_alpha.clamp(0.0, 1.0);
    if alpha <= 0.004 {
        return;
    }

    let bw = layout.win_rect.width as usize;
    let bh = layout.win_rect.height as usize;
    let s = layout.scale;
    let card = layout.card;
    let cy = card.center_y();

    let ink_rgb = hud_ink_rgb(dark);
    let muted_rgb = hud_muted_rgb(dark);

    // 1. Left rounded album-art tile (`40x40 DIP`).
    let art_size = 40.0 * s;
    let art_rect = RectF::new(card.x + 12.0 * s, cy - art_size * 0.5, art_size, art_size);
    let art_radius = 11.0 * s;
    if let Some(bmp) = artwork.filter(|b| b.is_valid()) {
        draw_rounded_artwork(overlay, bw, bh, art_rect, art_radius, bmp, alpha, dark);
    } else {
        let tile_a = if dark { 0.24 } else { 0.16 };
        fill_rounded_rect(overlay, bw, bh, art_rect, art_radius, accent, tile_a * alpha);
        draw_hud_symbol(
            overlay,
            bw,
            bh,
            mako_ui::cupertino::MUSIC_NOTE,
            art_rect.center_x(),
            art_rect.center_y(),
            19.0 * s,
            if dark { (248, 250, 255) } else { accent },
            alpha * 0.95,
        );
    }

    // 2. Right Play / Pause glyph.
    let badge_cx = card.right() - 23.0 * s;
    let badge_rgb = if dark { (248, 250, 255) } else { accent };
    let badge_icon = if playing {
        mako_ui::cupertino::PLAY_FILL
    } else {
        mako_ui::cupertino::PAUSE_FILL
    };
    draw_hud_symbol(overlay, bw, bh, badge_icon, badge_cx, cy, 15.0 * s, badge_rgb, alpha * 0.94);

    // 3. Center clipped track title and artist.
    let text_x = art_rect.right() + 12.0 * s;
    let text_right = badge_cx - 14.0 * s;
    let text_w = (text_right - text_x).max(40.0 * s);
    let title_style = TextStyle::new(true, 13.0, s);
    let artist_style = TextStyle::new(false, 11.5, s);

    if artist.trim().is_empty() {
        ui_text::draw_line_clipped(
            overlay,
            (bw, bh),
            title,
            RectF::new(text_x, card.y, text_w, card.height),
            None,
            title_style,
            Align::Left,
            ui_text::argb(ink_rgb, 0.96 * alpha),
        );
    } else {
        ui_text::draw_line_clipped(
            overlay,
            (bw, bh),
            title,
            RectF::new(text_x, card.y + 11.0 * s, text_w, 20.0 * s),
            None,
            title_style,
            Align::Left,
            ui_text::argb(ink_rgb, 0.96 * alpha),
        );
        ui_text::draw_line_clipped(
            overlay,
            (bw, bh),
            artist,
            RectF::new(text_x, card.y + 32.0 * s, text_w, 18.0 * s),
            None,
            artist_style,
            Align::Left,
            ui_text::argb(muted_rgb, 0.92 * alpha),
        );
    }
}

/// Paints the HUD's foreground icon, liquid progress track, and tabular readout into `overlay`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_hud_overlay(
    overlay: &mut [u32],
    layout: &HudLayout,
    kind: SystemHudKind,
    percent: u8,
    display_level: f32,
    muted: bool,
    dark: bool,
    accent: (u8, u8, u8),
    lang: Language,
    ink_alpha: f32,
) {
    overlay.fill(0);
    let alpha = ink_alpha.clamp(0.0, 1.0);
    if alpha <= 0.004 {
        return;
    }

    let bw = layout.win_rect.width as usize;
    let bh = layout.win_rect.height as usize;
    let s = layout.scale;
    let card = layout.card;
    let cy = card.center_y();

    let ink_rgb = hud_ink_rgb(dark);
    let muted_rgb = hud_muted_rgb(dark);
    let slash_rgb: (u8, u8, u8) = if dark { (255, 105, 97) } else { (215, 58, 52) };

    // 1. Left cached Cupertino icon.
    let icon_cx = card.x + 26.0 * s;
    match kind {
        SystemHudKind::Volume => {
            let (icon, rgb) = if muted {
                (mako_ui::cupertino::SPEAKER_SLASH_FILL, slash_rgb)
            } else {
                (mako_ui::cupertino::SPEAKER_2_FILL, ink_rgb)
            };
            draw_hud_symbol(overlay, bw, bh, icon, icon_cx, cy, 19.0 * s, rgb, alpha * 0.96);
        }
        SystemHudKind::Brightness => {
            draw_hud_symbol(
                overlay,
                bw,
                bh,
                mako_ui::cupertino::SUN_MAX_FILL,
                icon_cx,
                cy,
                19.0 * s,
                ink_rgb,
                alpha * 0.96,
            );
        }
        SystemHudKind::MediaTrack => return,
    }

    // 2. Center liquid-filled progress capsule track.
    let label_w = 50.0 * s;
    let track_x = card.x + 48.0 * s;
    let track_right = card.right() - label_w - 14.0 * s;
    let track_w = (track_right - track_x).max(24.0 * s);
    let track_h = 6.5 * s;
    let track_r = RectF::new(track_x, cy - track_h * 0.5, track_w, track_h);

    let (track_bg, track_a) = if dark {
        ((255, 255, 255), 0.18)
    } else {
        ((18, 24, 36), 0.13)
    };
    fill_rounded_rect(overlay, bw, bh, track_r, track_h * 0.5, track_bg, track_a * alpha);

    // Subtle 16-step precision ticks along the track.
    let tick_a = if dark { 0.08 } else { 0.06 } * alpha;
    for step in 1..16 {
        let tx = track_x + track_w * (step as f32 / 16.0);
        fill_rounded_rect(
            overlay,
            bw,
            bh,
            RectF::new(tx - 0.4 * s, track_r.y + 1.0 * s, 0.8 * s, (track_h - 2.0 * s).max(1.0)),
            0.0,
            if dark { (0, 0, 0) } else { (255, 255, 255) },
            tick_a,
        );
    }

    let level = display_level.clamp(0.0, 1.0);
    if level > 0.005 {
        let fill_w = (track_w * level).max(track_h);
        let fill_r = RectF::new(track_x, track_r.y, fill_w.min(track_w), track_h);
        let (fill_rgb, fill_a) = if muted {
            (muted_rgb, 0.50)
        } else if dark {
            ((255, 255, 255), 0.96)
        } else {
            (accent, 0.95)
        };
        fill_rounded_rect(overlay, bw, bh, fill_r, track_h * 0.5, fill_rgb, fill_a * alpha);
        // Subtle specular sheen along top of liquid bar.
        fill_rounded_rect(
            overlay,
            bw,
            bh,
            RectF::new(
                fill_r.x + track_h * 0.3,
                fill_r.y + 0.6 * s,
                (fill_r.width - track_h * 0.6).max(1.0),
                1.2 * s,
            ),
            0.6 * s,
            (255, 255, 255),
            (if dark { 0.40 } else { 0.35 }) * alpha,
        );
    }

    // 3. Right tabular percentage or localized muted readout.
    let strings = ui_strings(lang);
    let text = if kind == SystemHudKind::Volume && muted {
        strings.hud_muted.to_string()
    } else {
        format!("{}%", percent.min(100))
    };
    let text_rgb = if kind == SystemHudKind::Volume && muted {
        slash_rgb
    } else {
        ink_rgb
    };
    let label_rect = RectF::new(
        card.right() - label_w - 12.0 * s,
        card.y,
        label_w,
        card.height,
    );
    let style = TextStyle::new(true, 12.0, s);
    ui_text::draw_line_clipped(
        overlay,
        (bw, bh),
        &text,
        label_rect,
        None,
        style,
        Align::Right,
        ui_text::argb(text_rgb, 0.95 * alpha),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_monitor(w: i32, h: i32, dpi: f32) -> MonitorMetrics {
        MonitorMetrics {
            screen_rect: ScreenRect::new(0, 0, w, h),
            work_area: ScreenRect::new(0, 30, w, h - 30),
            dpi_scale: dpi,
        }
    }

    #[test]
    fn hud_layout_stays_centered_and_in_bounds_across_resolutions_and_dpis() {
        for (w, h, dpi) in [(1920, 1080, 1.0), (2560, 1440, 1.5), (3840, 2160, 2.0)] {
            let mon = test_monitor(w, h, dpi);
            let layout = HudLayout::for_monitor(mon);
            let card_left = layout.win_rect.x as f32 + layout.card.x;
            let card_right = card_left + layout.card.width;
            let card_top = layout.win_rect.y as f32 + layout.card.y;
            let card_bottom = card_top + layout.card.height;
            assert!(card_left >= 0.0 && card_right <= w as f32);
            assert!(card_top >= 30.0 && card_bottom <= h as f32);
            let center_err = ((card_left + card_right) * 0.5 - w as f32 * 0.5).abs();
            assert!(center_err <= 2.0, "center_err={center_err}");
        }
    }

    #[test]
    fn hud_overlay_renders_distinct_volume_muted_and_brightness_in_light_and_dark() {
        for &dpi in &[1.0_f32, 1.5, 2.0] {
            let layout = HudLayout::for_monitor(test_monitor(1920, 1080, dpi));
            let len = (layout.win_rect.width * layout.win_rect.height) as usize;
            let mut vol = vec![0u32; len];
            let mut muted = vec![0u32; len];
            let mut bright = vec![0u32; len];
            let mut dark_vol = vec![0u32; len];

            paint_hud_overlay(
                &mut vol,
                &layout,
                SystemHudKind::Volume,
                68,
                0.68,
                false,
                false,
                (10, 132, 255),
                Language::EnUs,
                1.0,
            );
            paint_hud_overlay(
                &mut muted,
                &layout,
                SystemHudKind::Volume,
                68,
                0.0,
                true,
                false,
                (10, 132, 255),
                Language::PtBr,
                1.0,
            );
            paint_hud_overlay(
                &mut bright,
                &layout,
                SystemHudKind::Brightness,
                80,
                0.80,
                false,
                false,
                (10, 132, 255),
                Language::EnUs,
                1.0,
            );
            paint_hud_overlay(
                &mut dark_vol,
                &layout,
                SystemHudKind::Volume,
                68,
                0.68,
                false,
                true,
                (10, 132, 255),
                Language::EnUs,
                1.0,
            );

            assert!(vol.iter().any(|&p| (p >> 24) > 160));
            assert!(muted.iter().any(|&p| (p >> 24) > 160));
            assert!(bright.iter().any(|&p| (p >> 24) > 160));
            assert_ne!(vol, muted);
            assert_ne!(vol, bright);
            assert_ne!(vol, dark_vol);
        }
    }

    #[test]
    fn media_track_hud_renders_artwork_fallback_and_both_themes_across_dpis() {
        let art = IconBitmap::new(4, 4, vec![0xFF3388FF; 16]);
        for &dpi in &[1.0_f32, 1.5, 2.0] {
            let layout =
                HudLayout::for_monitor_kind(test_monitor(1920, 1080, dpi), SystemHudKind::MediaTrack, 0.0);
            let len = (layout.win_rect.width * layout.win_rect.height) as usize;
            let mut light_art = vec![0u32; len];
            let mut dark_fallback = vec![0u32; len];
            let mut paused = vec![0u32; len];

            paint_media_hud_overlay(
                &mut light_art,
                &layout,
                "Midnight City",
                "M83",
                true,
                Some(&art),
                false,
                (10, 132, 255),
                1.0,
            );
            paint_media_hud_overlay(
                &mut dark_fallback,
                &layout,
                "Midnight City",
                "M83",
                true,
                None,
                true,
                (10, 132, 255),
                1.0,
            );
            paint_media_hud_overlay(
                &mut paused,
                &layout,
                "Midnight City",
                "M83",
                false,
                Some(&art),
                false,
                (10, 132, 255),
                1.0,
            );

            assert!(light_art.iter().any(|&p| (p >> 24) > 180));
            assert!(dark_fallback.iter().any(|&p| (p >> 24) > 180));
            assert_ne!(light_art, dark_fallback);
            assert_ne!(light_art, paused);
        }
    }
}

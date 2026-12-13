//! Layout, hit-testing, and Liquid Glass foreground overlay renderer for the `Alt+Tab` Switcher.
//!
//! Renders a centered macOS-style Liquid Glass capsule with large 60×60 DIP Retina app icons, a
//! gliding volume-conserving selection lens (`Spring1D`), subtle minimized/multi-window badges,
//! smooth horizontal scrolling, and crisp localized title + shortcut hints across Light & Dark
//! themes and 100%–200% DPI.

use shell_core::i18n::fill;
use shell_core::{
    IconBitmap, Language, MonitorMetrics, ScreenRect, SwitcherAppEntry, WindowSwitcherState,
    ui_strings,
};
use shell_ui::RectF;

use crate::glass_menu::{LiquidMorphFrame, compute_fade_morph_frame};
use crate::menu_bar_icons::{blend_over, plot_ink_pixel, sd_rounded_box};
use crate::ui_text::{self, Align, TextStyle};

const TILE_SIZE_DIP: f32 = 82.0;
const ICON_SIZE_DIP: f32 = 58.0;
const TILE_GAP_DIP: f32 = 10.0;
const PAD_X_DIP: f32 = 24.0;
const PAD_TOP_DIP: f32 = 20.0;
const CAPTION_H_DIP: f32 = 48.0;
const CORNER_R_DIP: f32 = 28.0;
const SHADOW_PAD_DIP: f32 = 30.0;
const MAX_VISIBLE_SLOTS: usize = 9;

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
        let pad_x = (PAD_X_DIP * s).round();
        let pad_top = (PAD_TOP_DIP * s).round();
        let caption_h = (CAPTION_H_DIP * s).round();
        let shadow_pad = (SHADOW_PAD_DIP * s).round();

        let work = monitor.work_area;
        let max_card_w = ((work.width as f32) - 64.0 * s).max(tile + pad_x * 2.0);
        let max_fit = (((max_card_w - pad_x * 2.0 + gap) / (tile + gap)).floor() as usize)
            .clamp(1, MAX_VISIBLE_SLOTS);
        let visible_slots = entry_count.clamp(1, max_fit);

        let strip_w = visible_slots as f32 * tile + visible_slots.saturating_sub(1) as f32 * gap;
        // Minimum capsule width keeps the caption and hint comfortable even with 1–2 open apps.
        let card_w = (strip_w + pad_x * 2.0).max((268.0 * s).round()).min(max_card_w);
        let card_h = pad_top + tile + caption_h;
        let strip_x = shadow_pad + (card_w - strip_w) * 0.5;
        let strip = RectF::new(strip_x, shadow_pad + pad_top, strip_w, tile);

        let win_w = (card_w + shadow_pad * 2.0).round() as i32;
        let win_h = (card_h + shadow_pad * 2.0).round() as i32;
        let win_x = work.x + (work.width - win_w) / 2;
        let win_y = work.y + (work.height - win_h) / 2;

        Self {
            win_rect: ScreenRect::new(win_x, win_y, win_w, win_h),
            card: RectF::new(shadow_pad, shadow_pad, card_w, card_h),
            strip,
            tile_size: tile,
            tile_gap: gap,
            icon_size: icon,
            visible_slots,
            corner_radius: (CORNER_R_DIP * s).round().min(card_h * 0.45),
            scale: s,
        }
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

/// Computes the live Liquid Glass capsule shape during open/close morphing.
pub(crate) fn switcher_morph_frame(
    layout: &SwitcherLayout,
    morph_t: f32,
    opacity: f32,
) -> LiquidMorphFrame {
    let t = morph_t.clamp(0.0, 1.05);
    let ht = (0.72 + 0.28 * t).clamp(0.60, 1.03);
    let wt = (0.78 + 0.22 * ((t - 0.06) / 0.94).clamp(0.0, 1.05)).clamp(0.65, 1.03);
    let w = (layout.card.width * wt).max(layout.tile_size);
    let h = (layout.card.height * ht).max(layout.tile_size);
    let r = layout.corner_radius.min(w * 0.45).min(h * 0.45);
    compute_fade_morph_frame(
        layout.card.center_x(),
        layout.card.center_y(),
        w,
        h,
        r,
        opacity.clamp(0.0, 1.0),
    )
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

/// Paints the Window Switcher foreground (gliding selection lens, app icons, badges, caption,
/// and shortcut hint) into `overlay` with zero heap allocations per frame.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_switcher_overlay<'a>(
    overlay: &mut [u32],
    layout: &SwitcherLayout,
    state: &WindowSwitcherState,
    mut icon_for: impl FnMut(&SwitcherAppEntry) -> Option<&'a IconBitmap>,
    dark: bool,
    accent: (u8, u8, u8),
    lang: Language,
) {
    overlay.fill(0);
    let alpha = state.opacity();
    if alpha <= 0.004 || state.entries().is_empty() {
        return;
    }

    let bw = layout.win_rect.width as usize;
    let bh = layout.win_rect.height as usize;
    let s = layout.scale;
    let scroll = state.scroll_slot();
    let strip_clip = RectF::new(
        layout.strip.x - 4.0 * s,
        layout.strip.y - 4.0 * s,
        layout.strip.width + 8.0 * s,
        layout.strip.height + 8.0 * s,
    );

    let ink_rgb: (u8, u8, u8) = if dark { (248, 250, 255) } else { (16, 22, 34) };
    let muted_rgb: (u8, u8, u8) = if dark { (176, 184, 198) } else { (78, 88, 106) };

    // 1. Secondary pointer hover highlight (when hovering an icon other than the selected one).
    if let Some(h_idx) = state.hovered_index()
        && h_idx != state.selected_index()
    {
        let hr = layout.slot_rect(h_idx, scroll);
        let (hrgb, ha) = if dark {
            ((255, 255, 255), 0.10)
        } else {
            ((16, 22, 34), 0.07)
        };
        fill_rounded_rect_clipped(
            overlay,
            bw,
            bh,
            hr,
            18.0 * s,
            Some(strip_clip),
            hrgb,
            ha * alpha,
        );
    }

    // 2. Volume-conserving gliding Liquid Glass selection lens.
    let lens_slot = state.lens_slot();
    let vel = state.lens_velocity().clamp(-22.0, 22.0);
    let stretch = (vel.abs() * 0.011).min(0.14);
    let lens_w = layout.tile_size * (1.0 + stretch);
    let lens_h = layout.tile_size * (1.0 - stretch * 0.35);
    let lens_cx = layout.strip.x + (lens_slot - scroll) * layout.step_px() + layout.tile_size * 0.5;
    let lens_cy = layout.strip.center_y();
    let lens_r = RectF::new(lens_cx - lens_w * 0.5, lens_cy - lens_h * 0.5, lens_w, lens_h);
    let lens_radius = 18.0 * s;

    let (lens_rgb, lens_a) = if dark {
        ((255, 255, 255), 0.22)
    } else {
        ((255, 255, 255), 0.72)
    };
    fill_rounded_rect_clipped(
        overlay,
        bw,
        bh,
        lens_r,
        lens_radius,
        Some(strip_clip),
        lens_rgb,
        lens_a * alpha,
    );
    // Crisp accent outline glow + top specular meniscus rim on the liquid lens.
    fill_rounded_rect_clipped(
        overlay,
        bw,
        bh,
        RectF::new(
            lens_r.x + 12.0 * s,
            lens_r.y + 0.8 * s,
            (lens_r.width - 24.0 * s).max(1.0),
            1.4 * s,
        ),
        0.7 * s,
        Some(strip_clip),
        (255, 255, 255),
        (if dark { 0.42 } else { 0.88 }) * alpha,
    );
    fill_rounded_rect_clipped(
        overlay,
        bw,
        bh,
        RectF::new(
            lens_r.x + 14.0 * s,
            lens_r.bottom() - 2.4 * s,
            (lens_r.width - 28.0 * s).max(1.0),
            2.0 * s,
        ),
        1.0 * s,
        Some(strip_clip),
        accent,
        0.82 * alpha,
    );

    // 3. App icons + multi-window count badges.
    for (idx, entry) in state.entries().iter().enumerate() {
        let slot = layout.slot_rect(idx, scroll);
        if slot.right() < strip_clip.x || slot.x > strip_clip.right() {
            continue;
        }
        let icon_pad = (slot.width - layout.icon_size) * 0.5;
        let icon_r = RectF::new(
            slot.x + icon_pad,
            slot.y + icon_pad,
            layout.icon_size,
            layout.icon_size,
        );
        let item_alpha = alpha * if entry.is_minimized { 0.62 } else { 1.0 };

        if let Some(bmp) = icon_for(entry) {
            blit_icon_scaled(overlay, bw, bh, bmp, icon_r, strip_clip, item_alpha);
        } else {
            // Clean squircle fallback badge while icon hydrates.
            fill_rounded_rect_clipped(
                overlay,
                bw,
                bh,
                icon_r,
                14.0 * s,
                Some(strip_clip),
                accent,
                0.78 * item_alpha,
            );
            let initial = entry
                .display_name
                .chars()
                .next()
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            ui_text::draw_line_clipped(
                overlay,
                (bw, bh),
                &initial,
                icon_r,
                Some(strip_clip),
                TextStyle::new(true, 20.0, s),
                Align::Center,
                ui_text::argb((255, 255, 255), item_alpha),
            );
        }

        // Subtle multi-window badge in bottom-right corner when app has > 1 window.
        if entry.windows.len() > 1 {
            let badge_h = 16.0 * s;
            let badge_w = 18.0 * s;
            let badge_r = RectF::new(
                icon_r.right() - badge_w + 3.0 * s,
                icon_r.bottom() - badge_h + 3.0 * s,
                badge_w,
                badge_h,
            );
            fill_rounded_rect_clipped(
                overlay,
                bw,
                bh,
                badge_r,
                badge_h * 0.5,
                Some(strip_clip),
                if dark { (24, 28, 38) } else { (244, 247, 252) },
                0.92 * alpha,
            );
            let count_txt = entry.windows.len().min(99).to_string();
            ui_text::draw_line_clipped(
                overlay,
                (bw, bh),
                &count_txt,
                badge_r,
                Some(strip_clip),
                TextStyle::new(true, 10.0, s),
                Align::Center,
                ui_text::argb(ink_rgb, 0.94 * alpha),
            );
        }
    }

    // 4. Selected application bold name + localized metadata & shortcut hint below strip.
    if let Some(sel) = state.selected_entry() {
        let strings = ui_strings(lang);
        let title_r = RectF::new(
            layout.card.x + 16.0 * s,
            layout.strip.bottom() + 6.0 * s,
            (layout.card.width - 32.0 * s).max(20.0),
            20.0 * s,
        );
        ui_text::draw_line_clipped(
            overlay,
            (bw, bh),
            &sel.display_name,
            title_r,
            Some(layout.card),
            TextStyle::new(true, 13.5, s),
            Align::Center,
            ui_text::argb(ink_rgb, 0.96 * alpha),
        );

        let sub = if sel.is_minimized {
            format!("{} · {}", strings.switcher_minimized, strings.switcher_hint)
        } else if sel.windows.len() > 1 {
            let win_lbl = fill(strings.switcher_windows_count, &[&sel.windows.len()]);
            format!("{win_lbl} · {}", strings.switcher_hint)
        } else {
            strings.switcher_hint.to_string()
        };
        let sub_r = RectF::new(
            layout.card.x + 14.0 * s,
            title_r.bottom() + 1.0 * s,
            (layout.card.width - 28.0 * s).max(20.0),
            16.0 * s,
        );
        ui_text::draw_line_clipped(
            overlay,
            (bw, bh),
            &sub,
            sub_r,
            Some(layout.card),
            TextStyle::new(false, 11.0, s),
            Align::Center,
            ui_text::argb(muted_rgb, 0.84 * alpha),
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
    fn switcher_overlay_renders_light_dark_badges_and_dpis() {
        for &dpi in &[1.0_f32, 1.5, 2.0] {
            let entries = sample_entries(5);
            let layout = SwitcherLayout::for_monitor(test_monitor(1920, 1080, dpi), entries.len());
            let mut state = WindowSwitcherState::new();
            state.set_visible_slots(layout.visible_slots);
            assert!(state.open(entries, false));
            for _ in 0..120 {
                state.step(1.0 / 120.0);
            }
            state.set_hover(Some(3));

            let len = (layout.win_rect.width * layout.win_rect.height) as usize;
            let mut light = vec![0u32; len];
            let mut dark = vec![0u32; len];
            let icon = crate::icons::generate_mako_folder_icon(84);

            paint_switcher_overlay(
                &mut light,
                &layout,
                &state,
                |_| Some(&icon),
                false,
                (10, 132, 255),
                Language::EnUs,
            );
            paint_switcher_overlay(
                &mut dark,
                &layout,
                &state,
                |_| Some(&icon),
                true,
                (10, 132, 255),
                Language::PtBr,
            );

            assert!(light.iter().any(|&p| (p >> 24) > 180));
            assert!(dark.iter().any(|&p| (p >> 24) > 180));
            assert_ne!(light, dark);
        }
    }
}

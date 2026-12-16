//! High-DPI analytical SDF & supersampled vector icons for the Mako top menu bar,
//! with Mako's own mark and logo, Battery, Wi-Fi/Ethernet,
//! Search Loupe, Control Center stacked toggles, and Control Center panel glyphs.

use shell_core::{BatteryStatus, IconBitmap, NetworkKind};

/// Premultiplied BGRA pixel helper (`0xAARRGGBB`).
#[inline]
pub fn premul_argb(r: u8, g: u8, b: u8, a: u8) -> u32 {
    if a == 0 {
        return 0;
    }
    let af = f32::from(a) / 255.0;
    let pr = (f32::from(r) * af + 0.5) as u32;
    let pg = (f32::from(g) * af + 0.5) as u32;
    let pb = (f32::from(b) * af + 0.5) as u32;
    (u32::from(a) << 24) | (pr << 16) | (pg << 8) | pb
}

/// Blends premultiplied `src` over premultiplied `dst` in-place.
#[inline]
pub fn blend_over(dst: &mut u32, src: u32) {
    let sa = (src >> 24) & 0xFF;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        *dst = src;
        return;
    }
    let inv = 255 - sa;
    let da = (*dst >> 24) & 0xFF;
    let dr = (*dst >> 16) & 0xFF;
    let dg = (*dst >> 8) & 0xFF;
    let db = *dst & 0xFF;
    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;

    let oa = (sa + (da * inv + 127) / 255).min(255);
    let or = (sr + (dr * inv + 127) / 255).min(255);
    let og = (sg + (dg * inv + 127) / 255).min(255);
    let ob = (sb + (db * inv + 127) / 255).min(255);
    *dst = (oa << 24) | (or << 16) | (og << 8) | ob;
}

/// Draws a single antialiased alpha pixel at `(px, py)` with optional subtle dark micro-shadow.
#[inline]
#[allow(clippy::too_many_arguments)]
pub fn plot_ink_pixel(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    px: i32,
    py: i32,
    cov: f32,
    rgb: (u8, u8, u8),
    alpha_scale: f32,
) {
    if cov <= 0.002 || px < 0 || py < 0 || px >= bw as i32 || py >= bh as i32 {
        return;
    }
    let a = (cov * alpha_scale * 255.0).round().clamp(0.0, 255.0) as u8;
    if a == 0 {
        return;
    }
    let idx = py as usize * bw + px as usize;
    blend_over(&mut buf[idx], premul_argb(rgb.0, rgb.1, rgb.2, a));
}

#[inline]
pub fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    tidal_glass::math::sdf_continuous_rect(
        tidal_glass::math::Vec2::new(px, py),
        tidal_glass::math::Vec2::new(bx, by),
        r,
    )
}

#[inline]
pub fn sd_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let h = ((pax * bax + pay * bay) / (bax * bax + bay * bay).max(1e-6)).clamp(0.0, 1.0);
    (pax - bax * h).hypot(pay - bay * h)
}

#[inline]
fn cov_from_sd(d: f32) -> f32 {
    (0.5 - d).clamp(0.0, 1.0)
}

// ---------------------------------------------------------------------------
// 1. Mako's own eyes and logo
// ---------------------------------------------------------------------------

/// How many pixels the logos are across.
const BRAND_PX: usize = 128;
/// `assets/brand/mako-glass-padrao.svg` and `mako-glass-escuro.svg`, premultiplied BGRA.
const LOGO: &[u8; BRAND_PX * BRAND_PX * 4] = include_bytes!("brand/logo.bgra");
const LOGO_DARK: &[u8; BRAND_PX * BRAND_PX * 4] = include_bytes!("brand/logo-dark.bgra");

/// Mako's logo, for a light theme or a dark one.
pub fn mako_logo(dark: bool) -> IconBitmap {
    let bytes = if dark { LOGO_DARK } else { LOGO };
    let pixels = bytes.as_chunks::<4>().0.iter();
    IconBitmap::new(
        BRAND_PX as u32,
        BRAND_PX as u32,
        pixels.map(|px| u32::from_le_bytes(*px)).collect(),
    )
}

/// Mako's eyes are this much lower than they are wide.
pub const EYES_TALL: f32 = 14.0 / 40.6;

/// Draws Mako's two eyes in one colour, `wide` pixels across from `(x, y)`: one open and one that
/// winks, where the logo has them (`assets/brand/mako-barra-branco.svg`, in its units).
#[allow(clippy::too_many_arguments)]
pub fn draw_mako_eyes(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    (x, y): (f32, f32),
    wide: f32,
    rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    // The logo's own place and size for them there.
    const LEFT: f32 = 31.0;
    const TOP: f32 = 31.7;
    let unit = wide / 40.6;
    let away = |u: f32, v: f32| {
        let open = (u - 38.0).hypot(v - 38.7) - 7.0;
        // An arch with round ends: part of a circle, or the end it is nearest to.
        let (du, dv) = ((u - 62.0).abs(), v - 42.2);
        let arch = if dv < 0.0 && du <= -dv * 1.89 {
            (du.hypot(dv) - 7.9).abs()
        } else {
            (du - 7.0).hypot(v - 38.5)
        };
        open.min(arch - 2.5)
    };
    let (x0, y0) = (x.floor() as i32 - 1, y.floor() as i32 - 1);
    let (x1, y1) = (
        (x + wide).ceil() as i32 + 1,
        (y + wide * EYES_TALL).ceil() as i32 + 1,
    );
    for py in y0..=y1 {
        for px in x0..=x1 {
            let u = (px as f32 + 0.5 - x) / unit + LEFT;
            let v = (py as f32 + 0.5 - y) / unit + TOP;
            let cov = cov_from_sd(away(u, v) * unit);
            if cov <= 0.002 {
                continue;
            }
            if shadow_alpha > 0.01 {
                plot_ink_pixel(
                    buf,
                    bw,
                    bh,
                    px,
                    py + 1,
                    cov,
                    (0, 0, 0),
                    shadow_alpha * alpha_scale,
                );
            }
            plot_ink_pixel(buf, bw, bh, px, py, cov, rgb, alpha_scale);
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Minimalist Horizontal Battery Icon (live fill + charging bolt + critical tint)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn draw_battery_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    x: f32,
    y: f32,
    scale: f32,
    status: BatteryStatus,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let body_w = 21.0 * scale;
    let body_h = 11.2 * scale;
    let body_r = 3.1 * scale;
    let stroke = (1.25 * scale).max(1.0);
    let nub_w = 1.9 * scale;
    let nub_h = 4.2 * scale;
    let cx = x + body_w * 0.5;
    let cy = y + body_h * 0.5;

    let min_x = (x.floor() as i32 - 2).max(0);
    let max_x = ((x + body_w + nub_w + 2.0 * scale).ceil() as i32 + 1).min(bw as i32 - 1);
    let min_y = (y.floor() as i32 - 2).max(0);
    let max_y = ((y + body_h).ceil() as i32 + 2).min(bh as i32 - 1);

    let fill_pad = stroke + 1.15 * scale;
    let inner_w = (body_w - fill_pad * 2.0).max(2.0);
    let inner_h = (body_h - fill_pad * 2.0).max(2.0);
    let fill_frac = (f32::from(status.percent) / 100.0).clamp(0.06, 1.0);
    let fill_w = inner_w * fill_frac;
    let fill_left = x + fill_pad;
    let fill_cx = fill_left + fill_w * 0.5;
    let fill_r = (body_r - fill_pad * 0.65).max(1.0 * scale);

    let fill_rgb = if status.charging {
        (52, 212, 98) // crisp Apple-style green charge fill
    } else if status.is_critical() {
        (255, 69, 58) // clear critical red
    } else if status.present && !status.ac_online && status.percent <= 20 {
        (255, 179, 25) // warm low-battery amber
    } else {
        ink_rgb
    };

    let nub_cx = x + body_w + 0.9 * scale + nub_w * 0.5;
    let nub_r = 0.85 * scale;

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;

            // Outer rounded shell outline
            let d_outer = sd_rounded_box(fx - cx, fy - cy, body_w * 0.5, body_h * 0.5, body_r);
            let d_ring = d_outer.abs() - stroke * 0.5;
            let outline_cov = cov_from_sd(d_ring);

            // Right positive terminal nub
            let d_nub = sd_rounded_box(fx - nub_cx, fy - cy, nub_w * 0.5, nub_h * 0.5, nub_r);
            let nub_cov = cov_from_sd(d_nub) * 0.72;

            // Inner charge fill bar
            let d_fill = sd_rounded_box(fx - fill_cx, fy - cy, fill_w * 0.5, inner_h * 0.5, fill_r);
            let fill_cov = cov_from_sd(d_fill);

            let shell_cov = (outline_cov * 0.78).max(nub_cov);
            if shadow_alpha > 0.01 && (shell_cov > 0.01 || fill_cov > 0.01) {
                let sc = shell_cov.max(fill_cov);
                plot_ink_pixel(
                    buf,
                    bw,
                    bh,
                    px,
                    py + 1,
                    sc,
                    (0, 0, 0),
                    shadow_alpha * alpha_scale,
                );
            }
            if shell_cov > 0.01 {
                plot_ink_pixel(buf, bw, bh, px, py, shell_cov, ink_rgb, alpha_scale);
            }
            if fill_cov > 0.01 {
                plot_ink_pixel(buf, bw, bh, px, py, fill_cov, fill_rgb, alpha_scale);
            }

            // Crisp charging lightning bolt overlaid in the center when plugged in
            if status.charging {
                let bx = (fx - cx) / scale;
                let by = (fy - cy) / scale;
                let d1 = sd_segment(bx, by, 1.3, -3.6, -1.6, 0.2);
                let d2 = sd_segment(bx, by, -1.6, 0.2, 0.8, 0.2);
                let d3 = sd_segment(bx, by, 0.8, 0.2, -1.3, 3.6);
                let bolt_d = d1.min(d2).min(d3) * scale - 0.75 * scale;
                let bolt_cov = cov_from_sd(bolt_d);
                if bolt_cov > 0.01 {
                    let bolt_rgb = (255, 255, 255);
                    plot_ink_pixel(buf, bw, bh, px, py, bolt_cov, bolt_rgb, alpha_scale);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. Wi-Fi Signal Arcs / Ethernet / Disconnected Icon
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn draw_network_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    kind: &NetworkKind,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    match kind {
        NetworkKind::Ethernet => {
            draw_ethernet_icon(
                buf,
                bw,
                bh,
                cx,
                cy,
                scale,
                ink_rgb,
                alpha_scale,
                shadow_alpha,
            );
        }
        NetworkKind::Wifi { signal_pct, .. } => {
            draw_wifi_arcs(
                buf,
                bw,
                bh,
                cx,
                cy,
                scale,
                *signal_pct,
                false,
                ink_rgb,
                alpha_scale,
                shadow_alpha,
            );
        }
        NetworkKind::Disconnected => {
            draw_wifi_arcs(
                buf,
                bw,
                bh,
                cx,
                cy,
                scale,
                0,
                true,
                ink_rgb,
                alpha_scale,
                shadow_alpha,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn draw_wifi_arcs(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    signal_pct: u8,
    offline_slash: bool,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let origin_y = cy + 4.8 * scale;
    let r_outer = 10.6 * scale;
    let min_x = (cx - r_outer - 2.0).floor() as i32;
    let max_x = (cx + r_outer + 2.0).ceil() as i32;
    let min_y = (origin_y - r_outer - 3.0).floor() as i32;
    let max_y = (origin_y + 3.0 * scale).ceil() as i32;

    let thick = 1.45 * scale;
    let radii = [3.6 * scale, 6.8 * scale, 10.0 * scale];
    let bars_lit = if offline_slash {
        0u8
    } else if signal_pct >= 67 {
        3
    } else if signal_pct >= 34 {
        2
    } else {
        1
    };

    for py in min_y.max(0)..=max_y.min(bh as i32 - 1) {
        for px in min_x.max(0)..=max_x.min(bw as i32 - 1) {
            let dx = (px as f32 + 0.5) - cx;
            let dy = (py as f32 + 0.5) - origin_y;
            let dist = dx.hypot(dy);
            let mut best_a = 0.0f32;

            // Center dot
            let dot_d = dist - 1.35 * scale;
            let dot_cov = cov_from_sd(dot_d);
            if dot_cov > 0.01 {
                let op = if offline_slash { 0.38 } else { 1.0 };
                best_a = best_a.max(dot_cov * op);
            }

            // Three concentric upward arcs within +/- 44 deg from straight up (-Y)
            if dy < 0.0 {
                let angle = dx.abs().atan2(-dy);
                let max_ang = 0.78f32; // ~44.7 degrees
                for (idx, &r) in radii.iter().enumerate() {
                    // Rounded arc cap distance
                    let d = if angle <= max_ang {
                        (dist - r).abs() - thick * 0.5
                    } else {
                        let ex = r * max_ang.sin();
                        let ey = -r * max_ang.cos();
                        (dx.abs() - ex).hypot(dy - ey) - thick * 0.5
                    };
                    let cov = cov_from_sd(d);
                    if cov > 0.01 {
                        let lit = (idx as u8) < bars_lit;
                        let op = if offline_slash {
                            0.34
                        } else if lit {
                            1.0
                        } else {
                            0.32
                        };
                        best_a = best_a.max(cov * op);
                    }
                }
            }

            if offline_slash {
                let d_slash = sd_segment(
                    px as f32 + 0.5,
                    py as f32 + 0.5,
                    cx - 6.0 * scale,
                    cy - 5.2 * scale,
                    cx + 6.0 * scale,
                    cy + 5.2 * scale,
                ) - 0.75 * scale;
                best_a = best_a.max(cov_from_sd(d_slash) * 0.88);
            }

            if best_a > 0.01 {
                if shadow_alpha > 0.01 {
                    plot_ink_pixel(
                        buf,
                        bw,
                        bh,
                        px,
                        py + 1,
                        best_a,
                        (0, 0, 0),
                        shadow_alpha * alpha_scale,
                    );
                }
                plot_ink_pixel(buf, bw, bh, px, py, best_a, ink_rgb, alpha_scale);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_ethernet_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let half_w = 7.2 * scale;
    let half_h = 5.4 * scale;
    let stroke = (1.3 * scale).max(1.0);
    let min_x = (cx - half_w - 2.0).floor() as i32;
    let max_x = (cx + half_w + 2.0).ceil() as i32;
    let min_y = (cy - half_h - 2.0).floor() as i32;
    let max_y = (cy + half_h + 2.0).ceil() as i32;

    for py in min_y.max(0)..=max_y.min(bh as i32 - 1) {
        for px in min_x.max(0)..=max_x.min(bw as i32 - 1) {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let d_box =
                sd_rounded_box(fx - cx, fy - cy, half_w, half_h, 2.2 * scale).abs() - stroke * 0.5;
            let mut cov = cov_from_sd(d_box);
            // Three little pin ticks inside the top of the RJ45 jack
            for pin in [-2.6f32, 0.0, 2.6] {
                let d_pin = sd_segment(
                    fx,
                    fy,
                    cx + pin * scale,
                    cy - half_h + 1.0 * scale,
                    cx + pin * scale,
                    cy - 0.8 * scale,
                ) - 0.65 * scale;
                cov = cov.max(cov_from_sd(d_pin));
            }
            // Bottom notch connector
            let d_notch = sd_rounded_box(
                fx - cx,
                fy - (cy + 2.8 * scale),
                2.5 * scale,
                1.4 * scale,
                0.6 * scale,
            );
            cov = cov.max(cov_from_sd(d_notch));
            if cov > 0.01 {
                if shadow_alpha > 0.01 {
                    plot_ink_pixel(
                        buf,
                        bw,
                        bh,
                        px,
                        py + 1,
                        cov,
                        (0, 0, 0),
                        shadow_alpha * alpha_scale,
                    );
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, ink_rgb, alpha_scale);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Search Loupe Icon
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn draw_search_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let lx = cx - 1.3 * scale;
    let ly = cy - 1.3 * scale;
    let r = 4.6 * scale;
    let stroke = (1.45 * scale).max(1.1);
    let min_x = (cx - 8.0 * scale).floor() as i32;
    let max_x = (cx + 8.0 * scale).ceil() as i32;
    let min_y = (cy - 8.0 * scale).floor() as i32;
    let max_y = (cy + 8.0 * scale).ceil() as i32;

    let h0x = lx + r * 0.72;
    let h0y = ly + r * 0.72;
    let h1x = lx + (r + 4.3 * scale) * 0.72;
    let h1y = ly + (r + 4.3 * scale) * 0.72;

    for py in min_y.max(0)..=max_y.min(bh as i32 - 1) {
        for px in min_x.max(0)..=max_x.min(bw as i32 - 1) {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let d_ring = ((fx - lx).hypot(fy - ly) - r).abs() - stroke * 0.5;
            let d_handle = sd_segment(fx, fy, h0x, h0y, h1x, h1y) - stroke * 0.52;
            let cov = cov_from_sd(d_ring.min(d_handle));
            if cov > 0.01 {
                if shadow_alpha > 0.01 {
                    plot_ink_pixel(
                        buf,
                        bw,
                        bh,
                        px,
                        py + 1,
                        cov,
                        (0, 0, 0),
                        shadow_alpha * alpha_scale,
                    );
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, ink_rgb, alpha_scale);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 5. Control Center Icon (Two Stacked Minimalist Toggle Pills)
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
pub fn draw_control_center_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let pill_hw = 6.8 * scale;
    let pill_hh = 2.85 * scale;
    let stroke = (1.15 * scale).max(1.0);
    let top_y = cy - 3.55 * scale;
    let bot_y = cy + 3.55 * scale;
    let knob_r = 2.05 * scale;
    let knob_off = pill_hw - pill_hh;

    let min_x = (cx - pill_hw - 2.0).floor() as i32;
    let max_x = (cx + pill_hw + 2.0).ceil() as i32;
    let min_y = (top_y - pill_hh - 2.0).floor() as i32;
    let max_y = (bot_y + pill_hh + 2.0).ceil() as i32;

    for py in min_y.max(0)..=max_y.min(bh as i32 - 1) {
        for px in min_x.max(0)..=max_x.min(bw as i32 - 1) {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;

            // Top pill: outlined track + solid left knob
            let d_top_track =
                sd_rounded_box(fx - cx, fy - top_y, pill_hw, pill_hh, pill_hh).abs() - stroke * 0.5;
            let d_top_knob = (fx - (cx - knob_off)).hypot(fy - top_y) - knob_r;
            let top_cov = cov_from_sd(d_top_track).max(cov_from_sd(d_top_knob));

            // Bottom pill: filled subtle track with crisp solid right knob
            let d_bot_outer = sd_rounded_box(fx - cx, fy - bot_y, pill_hw, pill_hh, pill_hh);
            let d_bot_track = d_bot_outer.abs() - stroke * 0.5;
            let d_bot_knob = (fx - (cx + knob_off)).hypot(fy - bot_y) - knob_r;
            let bot_fill = cov_from_sd(d_bot_outer) * 0.34;
            let bot_cov = cov_from_sd(d_bot_track)
                .max(cov_from_sd(d_bot_knob))
                .max(bot_fill);

            let cov = top_cov.max(bot_cov);
            if cov > 0.01 {
                if shadow_alpha > 0.01 {
                    plot_ink_pixel(
                        buf,
                        bw,
                        bh,
                        px,
                        py + 1,
                        cov,
                        (0, 0, 0),
                        shadow_alpha * alpha_scale,
                    );
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, ink_rgb, alpha_scale);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 6. System Tray Chevron Icon (minimalist monochrome upward chevron in subtle capsule)
// ---------------------------------------------------------------------------

/// Draws the minimalist System Tray chevron (`^`) centered at `(cx, cy)` on the top menu bar.
#[allow(clippy::too_many_arguments)]
pub fn draw_tray_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let half_w = 4.4 * scale;
    let half_h = 2.4 * scale;
    let stroke = (1.55 * scale).max(1.1);
    let half_stroke = stroke * 0.5;

    let min_x = ((cx - half_w - stroke).floor() as i32 - 2).max(0);
    let max_x = ((cx + half_w + stroke).ceil() as i32 + 2).min(bw as i32 - 1);
    let min_y = ((cy - half_h - stroke).floor() as i32 - 2).max(0);
    let max_y = ((cy + half_h + stroke).ceil() as i32 + 2).min(bh as i32 - 1);

    let ax = cx - half_w;
    let ay = cy + half_h;
    let tip_x = cx;
    let tip_y = cy - half_h;
    let bx = cx + half_w;
    let by = cy + half_h;

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let d_l = sd_segment(x, y, ax, ay, tip_x, tip_y) - half_stroke;
            let d_r = sd_segment(x, y, tip_x, tip_y, bx, by) - half_stroke;
            let cov = cov_from_sd(d_l.min(d_r));
            if cov > 0.01 {
                if shadow_alpha > 0.01 {
                    plot_ink_pixel(
                        buf,
                        bw,
                        bh,
                        px,
                        py + 1,
                        cov,
                        (0, 0, 0),
                        shadow_alpha * alpha_scale,
                    );
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, ink_rgb, alpha_scale);
            }
        }
    }
}

/// Blits an individually pinned System Tray app icon centered at `(cx, cy)` inside `size_px`.
///
/// Colorful icons keep their true colors in `menu_bar_glass.hlsl`; monochrome icons and fallback
/// badges automatically inherit the bar's adaptive ink polarity.
#[allow(clippy::too_many_arguments)]
pub fn blit_tray_pin_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    size_px: f32,
    icon: Option<&IconBitmap>,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let dst_sz = size_px.round().max(10.0) as i32;
    let x0 = (cx - dst_sz as f32 * 0.5).round() as i32;
    let y0 = (cy - dst_sz as f32 * 0.5).round() as i32;
    let radius = (dst_sz as f32 * 0.22).max(2.0);

    if let Some(bmp) = icon
        && bmp.width > 0
        && bmp.height > 0
        && bmp.bgra_premul.len() >= (bmp.width as usize) * (bmp.height as usize)
    {
        let sw = bmp.width as usize;
        let sh = bmp.height as usize;
        let half = dst_sz as f32 * 0.5;
        for dy in 0..dst_sz {
            let py = y0 + dy;
            if py < 0 || py >= bh as i32 {
                continue;
            }
            let sy0 = dy as usize * sh / dst_sz as usize;
            let sy1 = ((dy as usize + 1) * sh / dst_sz as usize)
                .max(sy0 + 1)
                .min(sh);
            for dx in 0..dst_sz {
                let px = x0 + dx;
                if px < 0 || px >= bw as i32 {
                    continue;
                }
                let d = sd_rounded_box(
                    dx as f32 + 0.5 - half,
                    dy as f32 + 0.5 - half,
                    half,
                    half,
                    radius,
                );
                let cov = cov_from_sd(d);
                if cov <= 0.01 {
                    continue;
                }
                let sx0 = dx as usize * sw / dst_sz as usize;
                let sx1 = ((dx as usize + 1) * sw / dst_sz as usize)
                    .max(sx0 + 1)
                    .min(sw);
                let mut sum = [0u32; 4];
                for sy in sy0..sy1 {
                    for &p in &bmp.bgra_premul[sy * sw + sx0..sy * sw + sx1] {
                        sum[0] += p & 0xFF;
                        sum[1] += (p >> 8) & 0xFF;
                        sum[2] += (p >> 16) & 0xFF;
                        sum[3] += (p >> 24) & 0xFF;
                    }
                }
                let n = ((sy1 - sy0) * (sx1 - sx0)) as f32;
                let factor = cov * alpha_scale;
                let b = ((sum[0] as f32 / n) * factor).round().clamp(0.0, 255.0) as u32;
                let g = ((sum[1] as f32 / n) * factor).round().clamp(0.0, 255.0) as u32;
                let r = ((sum[2] as f32 / n) * factor).round().clamp(0.0, 255.0) as u32;
                let a = ((sum[3] as f32 / n) * factor).round().clamp(0.0, 255.0) as u32;
                if a > 0 {
                    let out = (a << 24) | (r << 16) | (g << 8) | b;
                    blend_over(&mut buf[py as usize * bw + px as usize], out);
                }
            }
        }
        return;
    }

    // Fallback when no executable icon bitmap was resolved: crisp monochrome rounded-square dot.
    let half = dst_sz as f32 * 0.38;
    let stroke = (1.35 * (size_px / 16.0)).max(1.0);
    let min_x = (cx - half - 2.0).floor().max(0.0) as i32;
    let max_x = (cx + half + 2.0).ceil().min(bw as f32 - 1.0) as i32;
    let min_y = (cy - half - 2.0).floor().max(0.0) as i32;
    let max_y = (cy + half + 2.0).ceil().min(bh as f32 - 1.0) as i32;
    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let d = sd_rounded_box(
                px as f32 + 0.5 - cx,
                py as f32 + 0.5 - cy,
                half,
                half,
                half * 0.42,
            );
            let ring_cov = cov_from_sd(d.abs() - stroke * 0.5);
            let dot_cov =
                cov_from_sd((px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy) - half * 0.34);
            let cov = ring_cov.max(dot_cov);
            if cov > 0.01 {
                if shadow_alpha > 0.01 {
                    plot_ink_pixel(
                        buf,
                        bw,
                        bh,
                        px,
                        py + 1,
                        cov,
                        (0, 0, 0),
                        shadow_alpha * alpha_scale,
                    );
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, ink_rgb, alpha_scale);
            }
        }
    }
}

/// Minimalist monochrome stopwatch/timer dial for the Menu Bar live timer pill.
#[allow(clippy::too_many_arguments)]
pub fn draw_live_timer_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    paused: bool,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let s = scale.clamp(0.75, 4.0);
    let r = 5.0 * s;
    let stroke = (1.35 * s).max(1.1);
    let dial_cy = cy + 0.7 * s;
    let crown_y = dial_cy - r - 1.7 * s;
    let crown_hw = 2.0 * s;

    let min_x = (cx - r - 3.0 * s).floor() as i32;
    let max_x = (cx + r + 3.0 * s).ceil() as i32;
    let min_y = (crown_y - 2.0 * s).floor() as i32;
    let max_y = (dial_cy + r + 3.0 * s).ceil() as i32;

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let dx = x - cx;
            let dy = y - dial_cy;

            let ring_d = (dx.hypot(dy) - r).abs() - stroke * 0.5;
            let crown_d =
                sd_segment(x, y, cx - crown_hw, crown_y, cx + crown_hw, crown_y) - stroke * 0.48;
            let inner_d = if paused {
                let bar_off = 1.45 * s;
                let bar_hh = 2.0 * s;
                let b1 = sd_segment(
                    x,
                    y,
                    cx - bar_off,
                    dial_cy - bar_hh,
                    cx - bar_off,
                    dial_cy + bar_hh,
                ) - stroke * 0.45;
                let b2 = sd_segment(
                    x,
                    y,
                    cx + bar_off,
                    dial_cy - bar_hh,
                    cx + bar_off,
                    dial_cy + bar_hh,
                ) - stroke * 0.45;
                b1.min(b2)
            } else {
                // Crisp 12-to-2 countdown hand inside the dial.
                let hand =
                    sd_segment(x, y, cx, dial_cy, cx + 2.2 * s, dial_cy - 2.2 * s) - stroke * 0.45;
                let center_dot = dx.hypot(dy) - stroke * 0.55;
                hand.min(center_dot)
            };

            let d = ring_d.min(crown_d).min(inner_d);
            let cov = cov_from_sd(d);
            if cov > 0.002 {
                if shadow_alpha > 0.005 {
                    plot_ink_pixel(buf, bw, bh, px, py + 1, cov, (0, 0, 0), shadow_alpha);
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, ink_rgb, alpha_scale);
            }
        }
    }
}

/// Minimalist monochrome calendar card glyph for the Menu Bar upcoming event pill.
#[allow(clippy::too_many_arguments)]
pub fn draw_live_event_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    in_progress: bool,
    ink_rgb: (u8, u8, u8),
    alpha_scale: f32,
    shadow_alpha: f32,
) {
    let s = scale.clamp(0.75, 4.0);
    let hw = 5.4 * s;
    let hh = 5.0 * s;
    let rad = 2.0 * s;
    let stroke = (1.3 * s).max(1.1);

    let min_x = (cx - hw - 2.0 * s).floor() as i32;
    let max_x = (cx + hw + 2.0 * s).ceil() as i32;
    let min_y = (cy - hh - 2.0 * s).floor() as i32;
    let max_y = (cy + hh + 2.0 * s).ceil() as i32;

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let x = px as f32 + 0.5;
            let y = py as f32 + 0.5;
            let dx = x - cx;
            let dy = y - cy;

            let box_sd = sd_rounded_box(dx, dy, hw, hh, rad);
            let border = box_sd.abs() - stroke * 0.5;
            // Top header bar across the miniature calendar card.
            let header_bar = if box_sd <= 0.0 && dy <= -hh + 3.0 * s {
                box_sd.max(dy - (-hh + 3.0 * s))
            } else {
                10.0
            };
            // Inner dot (larger when the event is happening right now).
            let dot_r = if in_progress { 2.0 * s } else { 1.35 * s };
            let dot = dx.hypot(dy - 1.4 * s) - dot_r;

            let d = border.min(header_bar).min(dot);
            let cov = cov_from_sd(d);
            if cov > 0.002 {
                if shadow_alpha > 0.005 {
                    plot_ink_pixel(buf, bw, bh, px, py + 1, cov, (0, 0, 0), shadow_alpha);
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, ink_rgb, alpha_scale);
            }
        }
    }
}

/// Analytical SDF 3-bar audio waveform glyph for the Menu Bar Now Playing pill.
///
/// Renders taller dynamic bars when actively playing, and calm even low bars when paused.
#[allow(clippy::too_many_arguments)]
pub fn draw_now_playing_icon(
    buf: &mut [u32],
    bw: usize,
    bh: usize,
    cx: f32,
    cy: f32,
    scale: f32,
    playing: bool,
    rgb: (u8, u8, u8),
    alpha: f32,
    shadow_alpha: f32,
) {
    let s = scale.clamp(0.75, 4.0);
    let max_h = 10.0 * s;
    let bar_w = (2.1 * s).max(1.5);
    let gap = 1.8 * s;
    let r = (bar_w * 0.48).max(0.7);
    let heights = if playing {
        [max_h * 0.54, max_h, max_h * 0.72]
    } else {
        [max_h * 0.40, max_h * 0.40, max_h * 0.40]
    };
    let bottom_y = cy + max_h * 0.48;

    let min_x = (cx - 8.5 * s).floor() as i32;
    let max_x = (cx + 8.5 * s).ceil() as i32;
    let min_y = (cy - 7.5 * s).floor() as i32;
    let max_y = (cy + 7.5 * s).ceil() as i32;

    for py in min_y..=max_y {
        for px in min_x..=max_x {
            let fx = px as f32 + 0.5;
            let fy = py as f32 + 0.5;
            let mut d = f32::INFINITY;
            for (i, &h) in heights.iter().enumerate() {
                let offset_idx = i as f32 - 1.0;
                let bx = cx + offset_idx * (bar_w + gap);
                let by = bottom_y - h * 0.5;
                d = d.min(sd_rounded_box(fx - bx, fy - by, bar_w * 0.5, h * 0.5, r));
            }
            let cov = cov_from_sd(d);
            if cov > 0.002 {
                if shadow_alpha > 0.005 {
                    plot_ink_pixel(
                        buf,
                        bw,
                        bh,
                        px,
                        py + 1,
                        cov,
                        (0, 0, 0),
                        shadow_alpha * alpha,
                    );
                }
                plot_ink_pixel(buf, bw, bh, px, py, cov, rgb, alpha);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The menu bar's eyes at 100 %, 150 % and 200 %, light on dark and dark on light:
    /// `MAKO_PANEL_SNAPSHOT_DIR=<dir> cargo test -p platform-windows eyes_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn eyes_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_PANEL_SNAPSHOT_DIR") else {
            return;
        };
        let (w, h) = (220usize, 112usize);
        let mut rgb = vec![0u8; w * h * 3];
        for (row, (paper, ink)) in [(0x20_3A6E_u32, (255, 255, 255)), (0xE4_EAF2, (18, 22, 28))]
            .into_iter()
            .enumerate()
        {
            let mut buf = vec![0u32; w * h];
            let mut x = 12.0;
            for s in [1.0f32, 1.5, 2.0] {
                let y = row as f32 * 56.0 + 28.0 - 21.0 * s * EYES_TALL * 0.5;
                draw_mako_eyes(&mut buf, w, h, (x, y.round()), 21.0 * s, ink, 0.98, 0.0);
                x += 21.0 * s + 24.0;
            }
            for i in row * 56 * w..(row + 1) * 56 * w {
                let a = (buf[i] >> 24) as f32 / 255.0;
                for (c, shift) in [16, 8, 0].into_iter().enumerate() {
                    let under = ((paper >> shift) & 0xFF) as f32 * (1.0 - a);
                    rgb[i * 3 + c] = (under + ((buf[i] >> shift) & 0xFF) as f32) as u8;
                }
            }
        }
        let path = std::path::Path::new(&dir).join("eyes.png");
        std::fs::write(path, crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
    }

    #[test]
    fn top_bar_vector_icons_rasterize_cleanly_across_dpis() {
        for scale in [1.0f32, 1.5, 2.0] {
            let bw = (64.0 * scale) as usize;
            let bh = (40.0 * scale) as usize;
            let mut buf = vec![0u32; bw * bh];

            let (at, wide) = (8.0 * scale, 20.0 * scale);
            draw_mako_eyes(&mut buf, bw, bh, (at, at), wide, (255, 255, 255), 1.0, 0.0);
            let there = |u: f32, v: f32| {
                let (px, py) = (at + (u - 31.0) / 40.6 * wide, at + (v - 31.7) / 40.6 * wide);
                buf[py as usize * bw + px as usize] >> 24
            };
            assert!(there(38.0, 38.7) > 250, "one eye open at {scale}x");
            assert!(there(62.0, 34.3) > 150, "the other an arch");
            assert!(there(62.0, 43.0) < 60, "with nothing under it");
            assert!(there(48.8, 38.7) < 8, "and clear between the two");
            assert!(buf[(at as usize - 2) * bw..][..bw].iter().all(|&p| p == 0));

            buf.fill(0);
            draw_battery_icon(
                &mut buf,
                bw,
                bh,
                8.0 * scale,
                8.0 * scale,
                scale,
                BatteryStatus {
                    present: true,
                    percent: 72,
                    ac_online: true,
                    charging: true,
                    remaining_secs: None,
                    power_mode: shell_core::PowerMode::Balanced,
                },
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "battery icon empty at {scale}x"
            );

            buf.fill(0);
            draw_network_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                scale,
                &NetworkKind::Wifi {
                    ssid: "Mako".to_string(),
                    signal_pct: 85,
                },
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "wifi icon empty at {scale}x"
            );

            buf.fill(0);
            draw_search_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                scale,
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "search icon empty at {scale}x"
            );

            buf.fill(0);
            draw_control_center_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                scale,
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "control center icon empty at {scale}x"
            );

            buf.fill(0);
            draw_tray_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                scale,
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "tray icon empty at {scale}x"
            );

            buf.fill(0);
            blit_tray_pin_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                16.0 * scale,
                None,
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "tray pin fallback empty at {scale}x"
            );

            buf.fill(0);
            draw_live_timer_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                scale,
                false,
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "live timer icon empty at {scale}x"
            );

            buf.fill(0);
            draw_live_event_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                scale,
                true,
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "live event icon empty at {scale}x"
            );

            buf.fill(0);
            draw_now_playing_icon(
                &mut buf,
                bw,
                bh,
                20.0 * scale,
                16.0 * scale,
                scale,
                true,
                (255, 255, 255),
                1.0,
                0.2,
            );
            assert!(
                buf.iter().any(|&p| (p >> 24) > 128),
                "now playing icon empty at {scale}x"
            );
        }
    }
}

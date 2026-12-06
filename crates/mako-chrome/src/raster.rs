//! Zero-dependency analytic SDF rasterizer for Mako traffic lights and chrome surfaces.
//!
//! Operates directly on premultiplied `0xAARRGGBB` (little-endian BGRA) framebuffers so both
//! native Mako apps (`finder-render`, future `settings-render`) and the standalone third-party
//! Win32 decorator DLL render pixel-identical macOS traffic lights with zero per-frame allocations.

use crate::layout::TrafficLightsLayout;
use crate::spec::{
    ChromeClipRect, ChromeRect, TrafficLightKind, TrafficLightPalette,
};
use crate::state::{TrafficLightVisualState, WindowChromeState};

/// Procedural glyph variants rasterized inside hovered/pressed traffic lights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrafficGlyphKind {
    Close,
    Minimize,
    /// macOS diagonal expand arrows (`⤢`) when unmaximized.
    MaximizeExpand,
    /// macOS plus (`+`) when Alt is held.
    MaximizePlus,
    /// macOS inward restore arrows (`⤡`) when already maximized.
    Restore,
}

impl TrafficGlyphKind {
    const COUNT: usize = 5;

    #[inline]
    const fn index(self) -> usize {
        match self {
            Self::Close => 0,
            Self::Minimize => 1,
            Self::MaximizeExpand => 2,
            Self::MaximizePlus => 3,
            Self::Restore => 4,
        }
    }
}

/// Reusable glyph alpha-mask cache rebuilt only when the traffic light pixel size changes.
///
/// Zero heap allocations occur while rendering at a steady DPI scale.
#[derive(Debug, Clone, Default)]
pub struct TrafficLightRasterCache {
    cached_glyph_size: u32,
    masks: [Vec<u8>; TrafficGlyphKind::COUNT],
}

impl TrafficLightRasterCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a square `size x size` alpha mask (`0..=255`) for `kind`.
    pub fn glyph_mask(&mut self, kind: TrafficGlyphKind, size: u32) -> (&[u8], usize) {
        let sz = size.clamp(8, 48);
        if self.cached_glyph_size != sz {
            self.cached_glyph_size = sz;
            for slot in &mut self.masks {
                slot.clear();
            }
        }
        let idx = kind.index();
        let expected = (sz as usize) * (sz as usize);
        if self.masks[idx].len() != expected {
            self.masks[idx] = rasterize_glyph_mask(kind, sz);
        }
        (&self.masks[idx], sz as usize)
    }
}

/// Converts straight-alpha `0xAARRGGBB` into premultiplied `0xAARRGGBB`.
#[inline]
pub const fn straight_to_premul(argb: u32) -> u32 {
    let a = (argb >> 24) & 0xFF;
    if a == 255 {
        return argb;
    }
    if a == 0 {
        return 0;
    }
    let r = (((argb >> 16) & 0xFF) * a + 127) / 255;
    let g = (((argb >> 8) & 0xFF) * a + 127) / 255;
    let b = ((argb & 0xFF) * a + 127) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

/// Porter-Duff `src OVER dst` on premultiplied `0xAARRGGBB` pixels.
#[inline]
pub const fn blend_premul_over(dst: u32, src: u32) -> u32 {
    let sa = (src >> 24) & 0xFF;
    if sa == 0 {
        return dst;
    }
    if sa == 255 {
        return src;
    }
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;

    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;

    let oa = sa + (da * inv + 127) / 255;
    let or = sr + (dr * inv + 127) / 255;
    let og = sg + (dg * inv + 127) / 255;
    let ob = sb + (db * inv + 127) / 255;

    let oa = if oa > 255 { 255 } else { oa };
    let or = if or > 255 { 255 } else { or };
    let og = if og > 255 { 255 } else { og };
    let ob = if ob > 255 { 255 } else { ob };
    (oa << 24) | (or << 16) | (og << 8) | ob
}

#[inline]
fn scale_straight_alpha(argb: u32, cov: f32) -> u32 {
    let base_a = ((argb >> 24) & 0xFF) as f32;
    let a = (base_a * cov).clamp(0.0, 255.0).round() as u32;
    if a == 0 {
        return 0;
    }
    let r = ((((argb >> 16) & 0xFF) * a) + 127) / 255;
    let g = ((((argb >> 8) & 0xFF) * a) + 127) / 255;
    let b = (((argb & 0xFF) * a) + 127) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

/// Renders all three standardized macOS traffic lights directly into a premultiplied BGRA buffer.
#[allow(clippy::too_many_arguments)]
pub fn render_traffic_lights(
    dst_bgra: &mut [u32],
    width: usize,
    height: usize,
    clip: ChromeClipRect,
    layout: &TrafficLightsLayout,
    state: &WindowChromeState,
    palette: &TrafficLightPalette,
    cache: &mut TrafficLightRasterCache,
) {
    let total = match width.checked_mul(height) {
        Some(n) if n > 0 && dst_bgra.len() >= n => n,
        _ => return,
    };
    let pixels = &mut dst_bgra[..total];
    let eff_clip = clip.intersect(ChromeClipRect::from_size(width, height));
    if eff_clip.is_empty() {
        return;
    }

    let glyph_sz = (layout.close.width * 0.85).round().clamp(8.0, 48.0) as u32;
    let border_w = (0.75 * layout.scale).clamp(0.65, 1.5);

    for kind in TrafficLightKind::ALL {
        let rect = layout.rect_for(kind);
        if rect.is_empty() {
            continue;
        }

        let vis = state.visual_state(kind);
        let btn_colors = palette.colors_for(kind);
        let (fill, border, show_glyph) = match vis {
            TrafficLightVisualState::Disabled => {
                (palette.disabled_fill, palette.disabled_border, false)
            }
            TrafficLightVisualState::Unfocused => {
                (palette.unfocused_fill, palette.unfocused_border, false)
            }
            TrafficLightVisualState::Idle => (btn_colors.fill, btn_colors.border, false),
            TrafficLightVisualState::GroupHover | TrafficLightVisualState::ButtonHover => {
                (btn_colors.fill, btn_colors.border, true)
            }
            TrafficLightVisualState::Pressed => {
                (btn_colors.pressed_fill, btn_colors.pressed_border, true)
            }
        };

        let cx = rect.center_x();
        let cy = rect.center_y();
        let radius = rect.width * 0.5;
        draw_circle_with_rim(pixels, width, eff_clip, cx, cy, radius, fill, border, border_w);

        if show_glyph {
            let glyph_kind = match kind {
                TrafficLightKind::Close => TrafficGlyphKind::Close,
                TrafficLightKind::Minimize => TrafficGlyphKind::Minimize,
                TrafficLightKind::Maximize => {
                    if state.alt_held {
                        TrafficGlyphKind::MaximizePlus
                    } else if state.maximized {
                        TrafficGlyphKind::Restore
                    } else {
                        TrafficGlyphKind::MaximizeExpand
                    }
                }
            };
            let (mask, side) = cache.glyph_mask(glyph_kind, glyph_sz);
            let gx = (cx - side as f32 * 0.5).round() as i32;
            let gy = (cy - side as f32 * 0.5).round() as i32;
            blit_alpha_mask(pixels, width, eff_clip, mask, side, side, gx, gy, btn_colors.glyph);
        }
    }
}

/// Fills a top-rounded titlebar rectangle (rounded top-left & top-right corners, square bottom)
/// into a premultiplied BGRA buffer. Useful for Win11 `DWMWCP_ROUND`-matched chrome bands.
pub fn fill_rounded_top_bar_bgra(
    dst_bgra: &mut [u32],
    width: usize,
    height: usize,
    top_corner_radius: f32,
    fill_argb: u32,
    bottom_hairline_argb: u32,
) {
    fill_top_bar_bgra_corners(
        dst_bgra,
        width,
        height,
        top_corner_radius,
        true,
        true,
        fill_argb,
        bottom_hairline_argb,
    );
}

/// Fills a titlebar rectangle with independent top-left / top-right corner rounding.
#[allow(clippy::too_many_arguments)]
pub fn fill_top_bar_bgra_corners(
    dst_bgra: &mut [u32],
    width: usize,
    height: usize,
    top_corner_radius: f32,
    round_top_left: bool,
    round_top_right: bool,
    fill_argb: u32,
    bottom_hairline_argb: u32,
) {
    let total = match width.checked_mul(height) {
        Some(n) if n > 0 && dst_bgra.len() >= n => n,
        _ => return,
    };
    let pixels = &mut dst_bgra[..total];
    let w_f = width as f32;
    let r = top_corner_radius.clamp(0.0, (w_f * 0.5).min(height as f32));
    let solid = straight_to_premul(fill_argb);
    let hairline = straight_to_premul(bottom_hairline_argb);

    for y in 0..height {
        let fy = y as f32 + 0.5;
        let row = y * width;
        let in_corner_band = (round_top_left || round_top_right) && r > 0.5 && fy < r;
        let is_bottom_hairline = y + 1 == height && (bottom_hairline_argb >> 24) != 0;

        if !in_corner_band {
            if is_bottom_hairline {
                let blended = blend_premul_over(solid, hairline);
                pixels[row..row + width].fill(blended);
            } else {
                pixels[row..row + width].fill(solid);
            }
            continue;
        }

        for x in 0..width {
            let fx = x as f32 + 0.5;
            let cov = if round_top_left && fx < r {
                let dx = r - fx;
                let dy = r - fy;
                let dist = (dx * dx + dy * dy).sqrt() - r;
                (0.5 - dist).clamp(0.0, 1.0)
            } else if round_top_right && fx > w_f - r {
                let dx = fx - (w_f - r);
                let dy = r - fy;
                let dist = (dx * dx + dy * dy).sqrt() - r;
                (0.5 - dist).clamp(0.0, 1.0)
            } else {
                1.0
            };

            if cov <= 1e-3 {
                pixels[row + x] = 0;
            } else if cov >= 0.999 {
                pixels[row + x] = if is_bottom_hairline {
                    blend_premul_over(solid, hairline)
                } else {
                    solid
                };
            } else {
                let p = scale_straight_alpha(fill_argb, cov);
                pixels[row + x] = p;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_circle_with_rim(
    pixels: &mut [u32],
    stride: usize,
    clip: ChromeClipRect,
    cx: f32,
    cy: f32,
    radius: f32,
    fill_argb: u32,
    border_argb: u32,
    border_w: f32,
) {
    let bounds = ChromeClipRect::from_rect(ChromeRect::new(
        cx - radius - 1.5,
        cy - radius - 1.5,
        radius * 2.0 + 3.0,
        radius * 2.0 + 3.0,
    ))
    .intersect(clip);
    if bounds.is_empty() {
        return;
    }

    let has_border = ((border_argb >> 24) & 0xFF) != 0 && border_w > 0.0;
    let inner_r = (radius - border_w).max(0.0);

    for y in bounds.y0..bounds.y1 {
        let dy = (y as f32 + 0.5) - cy;
        let row = (y as usize) * stride;
        for x in bounds.x0..bounds.x1 {
            let dx = (x as f32 + 0.5) - cx;
            let dist = (dx * dx + dy * dy).sqrt();
            let outer_cov = (0.5 - (dist - radius)).clamp(0.0, 1.0);
            if outer_cov <= 1e-3 {
                continue;
            }
            let idx = row + (x as usize);
            let fill_px = scale_straight_alpha(fill_argb, outer_cov);
            let mut dst = blend_premul_over(pixels[idx], fill_px);

            if has_border {
                // Inner hairline rim ring between `inner_r` and `radius`.
                let inner_cov = (0.5 - (inner_r - dist)).clamp(0.0, 1.0);
                let rim_cov = outer_cov * inner_cov;
                if rim_cov > 1e-3 {
                    let rim_px = scale_straight_alpha(border_argb, rim_cov);
                    dst = blend_premul_over(dst, rim_px);
                }
            }
            pixels[idx] = dst;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_alpha_mask(
    pixels: &mut [u32],
    stride: usize,
    clip: ChromeClipRect,
    mask: &[u8],
    mw: usize,
    mh: usize,
    dst_x: i32,
    dst_y: i32,
    argb: u32,
) {
    let base_a = (argb >> 24) & 0xFF;
    if base_a == 0 || mw == 0 || mh == 0 || mask.len() < mw * mh {
        return;
    }
    let cr = (argb >> 16) & 0xFF;
    let cg = (argb >> 8) & 0xFF;
    let cb = argb & 0xFF;

    let x0 = dst_x.max(clip.x0);
    let y0 = dst_y.max(clip.y0);
    let x1 = (dst_x + mw as i32).min(clip.x1);
    let y1 = (dst_y + mh as i32).min(clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    for y in y0..y1 {
        let my = (y - dst_y) as usize;
        let m_row = my * mw;
        let d_row = (y as usize) * stride;
        for x in x0..x1 {
            let mx = (x - dst_x) as usize;
            let ma = u32::from(mask[m_row + mx]);
            if ma == 0 {
                continue;
            }
            let a = (ma * base_a + 127) / 255;
            if a == 0 {
                continue;
            }
            let pr = (cr * a + 127) / 255;
            let pg = (cg * a + 127) / 255;
            let pb = (cb * a + 127) / 255;
            let src = (a << 24) | (pr << 16) | (pg << 8) | pb;
            let idx = d_row + (x as usize);
            pixels[idx] = blend_premul_over(pixels[idx], src);
        }
    }
}

fn rasterize_glyph_mask(kind: TrafficGlyphKind, size: u32) -> Vec<u8> {
    let s = size as usize;
    let sf = size as f32;
    let mut mask = vec![0u8; s * s];
    let half = sf * 0.5;
    let stroke = (sf * 0.105).clamp(0.95, 2.2) / half;

    for y in 0..s {
        let ny = ((y as f32 + 0.5) / sf) * 2.0 - 1.0;
        for x in 0..s {
            let nx = ((x as f32 + 0.5) / sf) * 2.0 - 1.0;
            let d = match kind {
                TrafficGlyphKind::Close => {
                    sdf_segment(nx, ny, -0.44, -0.44, 0.44, 0.44)
                        .min(sdf_segment(nx, ny, 0.44, -0.44, -0.44, 0.44))
                        - stroke * 1.05
                }
                TrafficGlyphKind::Minimize => {
                    sdf_segment(nx, ny, -0.48, 0.0, 0.48, 0.0) - stroke * 1.15
                }
                TrafficGlyphKind::MaximizePlus => {
                    sdf_segment(nx, ny, -0.46, 0.0, 0.46, 0.0)
                        .min(sdf_segment(nx, ny, 0.0, -0.46, 0.0, 0.46))
                        - stroke * 1.05
                }
                TrafficGlyphKind::MaximizeExpand => {
                    // Authentic macOS opposed diagonal corner triangles (top-left & bottom-right)
                    let tl = sdf_triangle(nx, ny, -0.48, -0.48, 0.18, -0.48, -0.48, 0.18);
                    let br = sdf_triangle(nx, ny, 0.48, 0.48, -0.18, 0.48, 0.48, -0.18);
                    tl.min(br)
                }
                TrafficGlyphKind::Restore => {
                    // Inward-pointing opposed corner triangles
                    let tl = sdf_triangle(nx, ny, -0.06, -0.06, -0.52, -0.06, -0.06, -0.52);
                    let br = sdf_triangle(nx, ny, 0.06, 0.06, 0.52, 0.06, 0.06, 0.52);
                    tl.min(br)
                }
            };
            let px_dist = d * half;
            let cov = (0.5 - px_dist).clamp(0.0, 1.0);
            mask[y * s + x] = (cov * 255.0 + 0.5) as u8;
        }
    }
    mask
}

#[inline]
fn sdf_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = px - ax;
    let pay = py - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let denom = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / denom).clamp(0.0, 1.0);
    let dx = pax - bax * h;
    let dy = pay - bay * h;
    (dx * dx + dy * dy).sqrt()
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn sdf_triangle(
    px: f32,
    py: f32,
    ax: f32,
    ay: f32,
    bx: f32,
    by: f32,
    cx: f32,
    cy: f32,
) -> f32 {
    let e0x = bx - ax;
    let e0y = by - ay;
    let e1x = cx - bx;
    let e1y = cy - by;
    let e2x = ax - cx;
    let e2y = ay - cy;

    let v0x = px - ax;
    let v0y = py - ay;
    let v1x = px - bx;
    let v1y = py - by;
    let v2x = px - cx;
    let v2y = py - cy;

    let d0 = sdf_segment(px, py, ax, ay, bx, by);
    let d1 = sdf_segment(px, py, bx, by, cx, cy);
    let d2 = sdf_segment(px, py, cx, cy, ax, ay);
    let dist = d0.min(d1).min(d2);

    let c0 = e0x * v0y - e0y * v0x;
    let c1 = e1x * v1y - e1y * v1x;
    let c2 = e2x * v2y - e2y * v2x;
    let inside = (c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0) || (c0 <= 0.0 && c1 <= 0.0 && c2 <= 0.0);
    if inside { -dist } else { dist }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{ChromeLayout, ChromeStyle, ResizeEdge};
    use crate::spec::{ChromeThemeMode, TrafficLightMetrics, TrafficLightSide, WindowCapabilities};
    use crate::state::{ChromeAction, ChromeHitTarget};

    #[test]
    fn layout_scales_cleanly_across_dpis_and_sides() {
        for &scale in &[1.0_f32, 1.25, 1.5, 2.0] {
            let left = TrafficLightsLayout::compute_at(
                15.0 * scale,
                16.0 * scale,
                scale,
                TrafficLightMetrics::MACOS_STANDARD,
                TrafficLightSide::Left,
            );
            assert!(left.close.x < left.minimize.x);
            assert!(left.minimize.x < left.maximize.x);
            assert!(left.group_rect.contains(left.close.center_x(), left.close.center_y()));
            assert!(left.group_rect.contains(left.maximize.center_x(), left.maximize.center_y()));

            let right = TrafficLightsLayout::compute_centered_in_band(
                ChromeRect::new(0.0, 0.0, 800.0, 38.0 * scale),
                TrafficLightSide::Right,
                14.0,
                scale,
                TrafficLightMetrics::MACOS_STANDARD,
            );
            // Close sits on the outer-right corner when right-aligned.
            assert!(right.minimize.x < right.maximize.x);
            assert!(right.maximize.x < right.close.x);
            assert!(right.close.right() <= 800.0);
        }
    }

    #[test]
    fn chrome_hit_test_prioritizes_resize_then_lights_then_exclusions_then_drag() {
        let chrome = ChromeLayout::compute(
            900.0,
            600.0,
            1.0,
            ChromeStyle::UnifiedTitlebar {
                height_dip: 38.0,
                side: TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::STANDARD,
            false,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        let search_btn = ChromeRect::new(700.0, 4.0, 120.0, 30.0);

        assert_eq!(chrome.hit_test(1.0, 1.0, &[search_btn], &[]), ChromeHitTarget::Resize(ResizeEdge::TopLeft));
        assert_eq!(chrome.hit_test(898.0, 598.0, &[search_btn], &[]), ChromeHitTarget::Resize(ResizeEdge::BottomRight));
        assert_eq!(
            chrome.hit_test(chrome.traffic_lights.close.center_x(), chrome.traffic_lights.close.center_y(), &[search_btn], &[]),
            ChromeHitTarget::TrafficLight(TrafficLightKind::Close)
        );
        assert_eq!(chrome.hit_test(750.0, 18.0, &[search_btn], &[]), ChromeHitTarget::Client);
        assert_eq!(chrome.hit_test(400.0, 18.0, &[search_btn], &[]), ChromeHitTarget::DragArea);
        assert_eq!(chrome.hit_test(400.0, 200.0, &[search_btn], &[]), ChromeHitTarget::Client);

        // Maximized disables resize borders
        let max_chrome = ChromeLayout::compute(
            900.0,
            600.0,
            1.0,
            ChromeStyle::UnifiedTitlebar {
                height_dip: 38.0,
                side: TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::STANDARD,
            true,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        assert_eq!(max_chrome.hit_test_resize_edge(1.0, 1.0), None);
        assert_eq!(max_chrome.hit_test(1.0, 1.0, &[], &[]), ChromeHitTarget::DragArea);
    }

    #[test]
    fn state_machine_requires_release_inside_same_button_and_respects_capabilities() {
        let chrome = ChromeLayout::compute(
            800.0,
            500.0,
            1.0,
            ChromeStyle::UnifiedTitlebar {
                height_dip: 38.0,
                side: TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::NON_MAXIMIZABLE,
            false,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        let tl = &chrome.traffic_lights;
        let mut st = WindowChromeState::new(WindowCapabilities::NON_MAXIMIZABLE);

        // Disabled Maximize ignores click
        assert_eq!(st.visual_state(TrafficLightKind::Maximize), TrafficLightVisualState::Disabled);
        st.on_pointer_down(tl, tl.maximize.center_x(), tl.maximize.center_y());
        assert!(!st.is_capturing());
        assert_eq!(st.on_pointer_up(tl, tl.maximize.center_x(), tl.maximize.center_y()).action, None);

        // Press Close, drag off, release -> canceled!
        assert!(st.on_pointer_down(tl, tl.close.center_x(), tl.close.center_y()));
        assert_eq!(st.visual_state(TrafficLightKind::Close), TrafficLightVisualState::Pressed);
        assert!(st.on_pointer_move(tl, 300.0, 300.0));
        assert_eq!(st.visual_state(TrafficLightKind::Close), TrafficLightVisualState::GroupHover);
        let canceled = st.on_pointer_up(tl, 300.0, 300.0);
        assert!(canceled.dirty);
        assert_eq!(canceled.action, None);

        // Press & release inside Close -> fires Close!
        st.on_pointer_down(tl, tl.close.center_x(), tl.close.center_y());
        let confirmed = st.on_pointer_up(tl, tl.close.center_x(), tl.close.center_y());
        assert_eq!(confirmed.action, Some(ChromeAction::Close));

        // Unfocused state switches idle lights to neutral gray
        assert!(st.on_pointer_leave());
        assert!(st.on_focus_changed(false));
        assert_eq!(st.visual_state(TrafficLightKind::Close), TrafficLightVisualState::Unfocused);
    }

    #[test]
    fn rasterizer_draws_distinct_focused_unfocused_and_hovered_frames() {
        let tl = TrafficLightsLayout::compute_at(
            12.0,
            12.0,
            1.5,
            TrafficLightMetrics::MACOS_STANDARD,
            TrafficLightSide::Left,
        );
        let w = 160usize;
        let h = 48usize;
        let clip = ChromeClipRect::from_size(w, h);
        let pal = TrafficLightPalette::for_mode(ChromeThemeMode::Dark);
        let mut cache = TrafficLightRasterCache::new();

        let mut buf_focused = vec![0xFF_1C1B22u32; w * h];
        let mut st = WindowChromeState::new(WindowCapabilities::STANDARD);
        render_traffic_lights(&mut buf_focused, w, h, clip, &tl, &st, &pal, &mut cache);

        let mut buf_unfocused = vec![0xFF_1C1B22u32; w * h];
        st.on_focus_changed(false);
        render_traffic_lights(&mut buf_unfocused, w, h, clip, &tl, &st, &pal, &mut cache);

        let mut buf_hovered = vec![0xFF_1C1B22u32; w * h];
        st.on_focus_changed(true);
        st.on_pointer_move(&tl, tl.close.center_x(), tl.close.center_y());
        render_traffic_lights(&mut buf_hovered, w, h, clip, &tl, &st, &pal, &mut cache);

        assert_ne!(buf_focused, buf_unfocused);
        assert_ne!(buf_focused, buf_hovered);

        // Center pixel of Close button should be red in focused idle state
        let cx = tl.close.center_x() as usize;
        let cy = tl.close.center_y() as usize;
        let px = buf_focused[cy * w + cx];
        let r = (px >> 16) & 0xFF;
        let g = (px >> 8) & 0xFF;
        assert!(r > 200 && g < 120, "expected red close circle, got {px:#010x}");
    }
}

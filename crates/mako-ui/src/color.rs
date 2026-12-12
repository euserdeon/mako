//! Canonical premultiplied/straight ARGB (`0xAARRGGBB`) color math and adaptive glass veils.

pub use tidal_glass::tidal_glass::blend_premul_over;

/// Converts a straight-alpha `0xAARRGGBB` color to premultiplied `0xAARRGGBB`.
#[inline]
pub const fn straight_to_premul(argb: u32) -> u32 {
    let a = argb >> 24;
    if a == 0 {
        return 0;
    }
    if a == 255 {
        return argb;
    }
    let r = (((argb >> 16) & 0xFF) * a + 127) / 255;
    let g = (((argb >> 8) & 0xFF) * a + 127) / 255;
    let b = ((argb & 0xFF) * a + 127) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

/// Multiplies a straight-alpha color's alpha channel by `factor` (`0.0..=1.0`).
#[inline]
pub fn with_alpha(argb: u32, factor: f32) -> u32 {
    let alpha = ((argb >> 24) & 0xFF) as f32 * factor.clamp(0.0, 1.0);
    ((alpha.round() as u32) << 24) | (argb & 0x00FF_FFFF)
}

/// Packs normalized `0.0..=1.0` RGBA channels into straight-alpha `0xAARRGGBB`.
#[inline]
pub fn color_argb(red: f32, green: f32, blue: f32, alpha: f32) -> u32 {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(alpha) << 24) | (channel(red) << 16) | (channel(green) << 8) | channel(blue)
}

/// Mixes two straight-alpha colors' RGB channels by `t`, preserving `from`'s alpha channel.
#[inline]
pub fn blend_straight(from: u32, to: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mut out = from & 0xFF00_0000;
    for shift in [16u32, 8, 0] {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        let v = a + (b - a) * t;
        out |= (v.round().clamp(0.0, 255.0) as u32) << shift;
    }
    out
}

/// Mixes two straight-alpha colors across all four channels (including alpha).
#[inline]
pub fn mix_argb(from: u32, to: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    [24u32, 16, 8, 0].iter().fold(0, |out, &shift| {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        out | (((a + (b - a) * t).round() as u32) << shift)
    })
}

/// Linearly interpolates all four channels of two premultiplied `0xAARRGGBB` colors.
#[inline]
pub fn lerp_premul(from: u32, to: u32, t: f32) -> u32 {
    let mut out = 0u32;
    for shift in [24u32, 16, 8, 0] {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        out |= ((a + (b - a) * t).round().clamp(0.0, 255.0) as u32) << shift;
    }
    out
}

/// Mixes a 24-bit `0xRRGGBB` color toward `toward` (`0xRRGGBB`) by `t`, returning opaque `0xFF_RRGGBB`.
#[inline]
pub fn mix_rgb(rgb: u32, toward: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let channel = |shift: u32| {
        let from = ((rgb >> shift) & 0xFF) as f32;
        let to = ((toward >> shift) & 0xFF) as f32;
        ((from + (to - from) * t).round().clamp(0.0, 255.0) as u32) << shift
    };
    0xFF00_0000 | channel(16) | channel(8) | channel(0)
}

/// Raises a glass veil's opacity as the wallpaper's luminance works against the theme.
#[inline]
pub fn adaptive_veil(panel: u32, dark: bool, luma: Option<f32>) -> u32 {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_to_premul_handles_extremes_and_half_alpha() {
        assert_eq!(straight_to_premul(0x00_FF8040), 0x00_000000);
        assert_eq!(straight_to_premul(0xFF_FF8040), 0xFF_FF8040);
        assert_eq!(straight_to_premul(0x80_FFFFFF), 0x80_808080);
    }

    #[test]
    fn adaptive_veil_thickens_against_opposing_wallpaper() {
        let dark_panel = 0x40_1C1C20;
        let over_dark = adaptive_veil(dark_panel, true, Some(0.1)) >> 24;
        let over_bright = adaptive_veil(dark_panel, true, Some(0.95)) >> 24;
        assert!(over_bright > over_dark);

        let light_panel = 0x8C_F4F4F6;
        let over_light = adaptive_veil(light_panel, false, Some(0.9)) >> 24;
        let over_black = adaptive_veil(light_panel, false, Some(0.05)) >> 24;
        assert!(over_black > over_light);
    }
}

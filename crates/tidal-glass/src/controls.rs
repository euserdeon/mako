//! Interactive control state, spring-driven transitions, and a zero-allocation
//! direct-rendered 5x7 bitmap HUD overlay (no external UI framework).

use core::fmt::{self, Write};

use crate::demo_background::BackgroundPreset;
use crate::math::{ColorRgb, Spring1D, Spring2D, SpringParams, Vec2};
use crate::tidal_glass::{GlassShape, TidalGlassParams};

/// Named tint color presets for rapid visual evaluation.
pub const TINT_PRESETS: [(&str, ColorRgb); 6] = [
    ("CLEAR", ColorRgb::new(1.00, 1.00, 1.00)),
    ("ICE", ColorRgb::new(0.86, 0.94, 1.00)),
    ("ROSE", ColorRgb::new(1.00, 0.72, 0.84)),
    ("MINT", ColorRgb::new(0.68, 0.98, 0.86)),
    ("AMBER", ColorRgb::new(1.00, 0.86, 0.62)),
    ("VIOLET", ColorRgb::new(0.82, 0.74, 1.00)),
];

/// Semantic actions mapped from keyboard or shell controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlAction {
    BlurDown,
    BlurUp,
    BlurMaskDown,
    BlurMaskUp,
    TintDown,
    TintUp,
    CycleTintColor,
    GlareAngleCcw,
    GlareAngleCw,
    ThicknessDown,
    ThicknessUp,
    DispersionDown,
    DispersionUp,
    BlobDown,
    BlobUp,
    SpringStiffnessDown,
    SpringStiffnessUp,
    SpringDampingDown,
    SpringDampingUp,
    PulseSpring,
    CycleBackground,
    TogglePause,
    ToggleOrbit,
    ToggleHud,
    ResetDefaults,
}

/// Telemetry snapshot displayed in the minimal HUD (separating background vs glass cost).
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameMetrics<'a> {
    pub bg_ms: f32,
    pub glass_ms: f32,
    pub frame_ms: f32,
    pub fps: f32,
    pub scratch_kb: usize,
    pub media_label: Option<&'a str>,
    pub status_hint: Option<&'a str>,
}

/// Complete interactive demo state combining optical parameters, background state,
/// and spring-animated glass geometry.
#[derive(Debug, Clone)]
pub struct ControlState {
    pub target_params: TidalGlassParams,
    pub bg_preset: BackgroundPreset,
    pub bg_paused: bool,
    pub auto_orbit: bool,
    pub show_hud: bool,
    pub tint_index: usize,
    pub spring_params: SpringParams,
    pub main_pos: Spring2D,
    pub droplet_pos: Spring2D,
    pub scale_spring: Spring1D,
    pub blur_spring: Spring1D,
    pub tint_spring: Spring1D,
}

impl ControlState {
    pub fn new(width: f32, height: f32) -> Self {
        let params = TidalGlassParams::default();
        let center = Vec2::new(width * 0.5, height * 0.52);
        let droplet = Vec2::new(width * 0.5 + 150.0, height * 0.52 - 40.0);
        Self {
            target_params: params,
            bg_preset: BackgroundPreset::AuroraGradient,
            bg_paused: false,
            auto_orbit: true,
            show_hud: true,
            tint_index: 0,
            spring_params: SpringParams::default(),
            main_pos: Spring2D::new(center),
            droplet_pos: Spring2D::new(droplet),
            scale_spring: Spring1D::new(1.0),
            blur_spring: Spring1D::new(params.blur_radius),
            tint_spring: Spring1D::new(params.tint_opacity),
        }
    }

    pub fn apply(&mut self, action: ControlAction, width: f32, height: f32) {
        let p = &mut self.target_params;
        match action {
            ControlAction::BlurDown => p.blur_radius = (p.blur_radius - 1.0).max(0.0),
            ControlAction::BlurUp => p.blur_radius = (p.blur_radius + 1.0).min(32.0),
            ControlAction::BlurMaskDown => {
                p.blur_mask_strength = (p.blur_mask_strength - 0.1).max(0.0);
            }
            ControlAction::BlurMaskUp => {
                p.blur_mask_strength = (p.blur_mask_strength + 0.1).min(1.0);
            }
            ControlAction::TintDown => p.tint_opacity = (p.tint_opacity - 0.04).max(0.0),
            ControlAction::TintUp => p.tint_opacity = (p.tint_opacity + 0.04).min(0.85),
            ControlAction::CycleTintColor => {
                self.tint_index = (self.tint_index + 1) % TINT_PRESETS.len();
                p.tint_color = TINT_PRESETS[self.tint_index].1;
            }
            ControlAction::GlareAngleCcw => {
                p.glare_angle_deg = (p.glare_angle_deg - 15.0).rem_euclid(360.0);
            }
            ControlAction::GlareAngleCw => {
                p.glare_angle_deg = (p.glare_angle_deg + 15.0).rem_euclid(360.0);
            }
            ControlAction::ThicknessDown => p.thickness = (p.thickness - 4.0).max(0.0),
            ControlAction::ThicknessUp => p.thickness = (p.thickness + 4.0).min(64.0),
            ControlAction::DispersionDown => p.dispersion = (p.dispersion - 0.02).max(0.0),
            ControlAction::DispersionUp => p.dispersion = (p.dispersion + 0.02).min(0.35),
            ControlAction::BlobDown => p.blob_smoothness = (p.blob_smoothness - 6.0).max(0.0),
            ControlAction::BlobUp => p.blob_smoothness = (p.blob_smoothness + 6.0).min(96.0),
            ControlAction::SpringStiffnessDown => {
                self.spring_params.stiffness = (self.spring_params.stiffness - 30.0).max(20.0);
            }
            ControlAction::SpringStiffnessUp => {
                self.spring_params.stiffness = (self.spring_params.stiffness + 30.0).min(800.0);
            }
            ControlAction::SpringDampingDown => {
                self.spring_params.damping = (self.spring_params.damping - 3.0).max(2.0);
            }
            ControlAction::SpringDampingUp => {
                self.spring_params.damping = (self.spring_params.damping + 3.0).min(80.0);
            }
            ControlAction::PulseSpring => {
                // Inject outward velocity so the glass organically squishes and rebounds.
                self.scale_spring.velocity += 2.6;
            }
            ControlAction::CycleBackground => {
                self.bg_preset = self.bg_preset.next();
            }
            ControlAction::TogglePause => {
                self.bg_paused = !self.bg_paused;
            }
            ControlAction::ToggleOrbit => {
                self.auto_orbit = !self.auto_orbit;
            }
            ControlAction::ToggleHud => {
                self.show_hud = !self.show_hud;
            }
            ControlAction::ResetDefaults => {
                let show_hud = self.show_hud;
                *self = Self::new(width, height);
                self.show_hud = show_hud;
            }
        }
        self.blur_spring.set_target(self.target_params.blur_radius);
        self.tint_spring.set_target(self.target_params.tint_opacity);
    }

    /// Advances spring physics and returns the interpolated `TidalGlassParams` and active shapes.
    pub fn step_and_build_shapes(
        &mut self,
        dt: f32,
        elapsed: f32,
        width: f32,
        height: f32,
    ) -> (TidalGlassParams, [GlassShape; 2]) {
        if self.auto_orbit {
            let main_c = self.main_pos.value();
            let rx = (width * 0.20).clamp(110.0, 210.0);
            let ry = (height * 0.14).clamp(55.0, 120.0);
            self.droplet_pos.set_target(Vec2::new(
                main_c.x + (elapsed * 1.15).cos() * rx,
                main_c.y + (elapsed * 1.75).sin() * ry,
            ));
        }

        let main_p = self.main_pos.step(dt, self.spring_params);
        let drop_p = self.droplet_pos.step(dt, self.spring_params);
        let scale = self.scale_spring.step(dt, self.spring_params).clamp(0.7, 1.35);
        let blur = self.blur_spring.step(dt, self.spring_params);
        let tint = self.tint_spring.step(dt, self.spring_params);

        let mut active_params = self.target_params;
        active_params.blur_radius = blur;
        active_params.tint_opacity = tint;

        // Subtle velocity-coupled squash & stretch (mirrors liquid-glass-studio's springSizeFactor).
        let vx = self.main_pos.x.velocity.abs();
        let vy = self.main_pos.y.velocity.abs();
        let stretch_x = (1.0 + (vx - vy) * 0.00018).clamp(0.90, 1.12);
        let stretch_y = (1.0 + (vy - vx) * 0.00018).clamp(0.90, 1.12);

        let base_w = (width * 0.165).clamp(90.0, 190.0) * scale * stretch_x;
        let base_h = (height * 0.175).clamp(64.0, 130.0) * scale * stretch_y;
        let drop_r = (width.min(height) * 0.088).clamp(36.0, 66.0) * scale;

        let shapes = [
            GlassShape::new(main_p, Vec2::new(base_w, base_h), 4.0),
            GlassShape::new(drop_p, Vec2::new(drop_r, drop_r), 2.0),
        ];
        (active_params, shapes)
    }

    /// Draws the minimal zero-allocation status HUD directly into the framebuffer.
    pub fn draw_hud(&self, dst: &mut [u32], width: usize, height: usize, metrics: FrameMetrics<'_>) {
        if !self.show_hud || width < 320 || height < 120 {
            return;
        }
        let panel_w = width.saturating_sub(16).min(860);
        let panel_h = 66;
        let x0 = 8;
        let y0 = 8;

        // Translucent dark backdrop strip with crisp 1 px hairline border.
        darken_rect(dst, width, height, HudRect { x: x0, y: y0, w: panel_w, h: panel_h }, 0.48);
        draw_rect_border(dst, width, height, HudRect { x: x0, y: y0, w: panel_w, h: panel_h });

        let mut line = StackStr::<160>::new();
        let p = self.target_params;
        let tint_name = TINT_PRESETS[self.tint_index].0;
        let bg_name = metrics.media_label.unwrap_or_else(|| self.bg_preset.name());

        let _ = write!(
            line,
            "BG:{:.2}MS GLASS:{:.2}MS TOT:{:.2}MS ({:.0} FPS) | SCRATCH {}KB | SRC:{}{}",
            metrics.bg_ms,
            metrics.glass_ms,
            metrics.frame_ms,
            metrics.fps,
            metrics.scratch_kb,
            bg_name,
            if self.bg_paused { " [PAUSED]" } else { "" },
        );
        draw_text(dst, width, height, x0 + 8, y0 + 8, line.as_str(), 0x00_F4_F8_FF);

        line.clear();
        let _ = write!(
            line,
            "BLUR:{:.0} MASK:{:.0}% TINT:{} {:.0}% GLARE:{:.0} THICK:{:.0} DISP:{:.2} BLOB:{:.0}",
            p.blur_radius,
            p.blur_mask_strength * 100.0,
            tint_name,
            p.tint_opacity * 100.0,
            p.glare_angle_deg,
            p.thickness,
            p.dispersion,
            p.blob_smoothness,
        );
        draw_text(dst, width, height, x0 + 8, y0 + 22, line.as_str(), 0x00_B8_E6_FF);

        line.clear();
        if let Some(status) = metrics.status_hint {
            let _ = write!(line, "STATUS: {}", status);
            draw_text(dst, width, height, x0 + 8, y0 + 36, line.as_str(), 0x00_FF_D2_7A);
        } else {
            let _ = write!(
                line,
                "SPRING K:{:.0} D:{:.0} | MODE:{} | DRAG:MAIN | DROP VIDEO/IMG OR [U]UPLOAD",
                self.spring_params.stiffness,
                self.spring_params.damping,
                if self.auto_orbit { "ORBIT" } else { "CURSOR" },
            );
            draw_text(dst, width, height, x0 + 8, y0 + 36, line.as_str(), 0x00_D8_E0_F0);
        }

        draw_text(
            dst,
            width,
            height,
            x0 + 8,
            y0 + 50,
            "[U]VIDEO [B]BG [Q/W]BLUR [A/S]TINT [T]CLR [G/H]GLARE [Z/X]THK [C/V]DSP [N/M]BLOB [1-4]SPR [P]PULSE [O]ORB [TAB]HUD",
            0x00_94_A4_BC,
        );
    }
}

/// Fixed-capacity stack string implementing `core::fmt::Write` for zero-alloc HUD formatting.
struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    #[inline]
    const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    #[inline]
    fn clear(&mut self) {
        self.len = 0;
    }

    #[inline]
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let avail = N.saturating_sub(self.len);
        let take = bytes.len().min(avail);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct HudRect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

fn darken_rect(dst: &mut [u32], fb_w: usize, fb_h: usize, rect: HudRect, alpha: f32) {
    let x1 = (rect.x + rect.w).min(fb_w);
    let y1 = (rect.y + rect.h).min(fb_h);
    let keep = ((1.0 - alpha.clamp(0.0, 1.0)) * 256.0) as u32;
    for y in rect.y..y1 {
        let row = y * fb_w;
        for x in rect.x..x1 {
            let px = dst[row + x];
            let r = (((px >> 16) & 0xFF) * keep) >> 8;
            let g = (((px >> 8) & 0xFF) * keep) >> 8;
            let b = ((px & 0xFF) * keep) >> 8;
            dst[row + x] = (r << 16) | (g << 8) | b;
        }
    }
}

fn draw_rect_border(dst: &mut [u32], fb_w: usize, fb_h: usize, rect: HudRect) {
    let x1 = (rect.x + rect.w).min(fb_w);
    let y1 = (rect.y + rect.h).min(fb_h);
    if rect.x >= x1 || rect.y >= y1 {
        return;
    }
    let blend_edge = |px: u32| -> u32 {
        let r = ((((px >> 16) & 0xFF) * 192 + 255 * 64) >> 8).min(255);
        let g = ((((px >> 8) & 0xFF) * 192 + 255 * 64) >> 8).min(255);
        let b = (((px & 0xFF) * 192 + 255 * 64) >> 8).min(255);
        (r << 16) | (g << 8) | b
    };
    let top_row = rect.y * fb_w;
    let bot_row = (y1 - 1) * fb_w;
    for x in rect.x..x1 {
        dst[top_row + x] = blend_edge(dst[top_row + x]);
        dst[bot_row + x] = blend_edge(dst[bot_row + x]);
    }
    for y in (rect.y + 1)..(y1 - 1) {
        let row = y * fb_w;
        dst[row + rect.x] = blend_edge(dst[row + rect.x]);
        dst[row + x1 - 1] = blend_edge(dst[row + x1 - 1]);
    }
}

fn draw_text(
    dst: &mut [u32],
    fb_w: usize,
    fb_h: usize,
    x: usize,
    y: usize,
    text: &str,
    color: u32,
) {
    let mut cx = x;
    for b in text.bytes() {
        let ch = b.to_ascii_uppercase();
        let glyph = glyph_5x7(ch);
        for (row_idx, &bits) in glyph.iter().enumerate() {
            let py = y + row_idx;
            if py >= fb_h {
                break;
            }
            let row_off = py * fb_w;
            for col in 0..5 {
                if (bits & (1 << (4 - col))) != 0 {
                    let px = cx + col;
                    if px < fb_w {
                        dst[row_off + px] = color;
                    }
                }
            }
        }
        cx += 6;
        if cx + 5 >= fb_w {
            break;
        }
    }
}

/// Compact 5x7 monochrome bitmap font (uppercase ASCII + digits + HUD punctuation).
fn glyph_5x7(c: u8) -> [u8; 7] {
    match c {
        b'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        b'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        b'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        b'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        b'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        b'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        b'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        b'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        b'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        b'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        b'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        b'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        b'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        b'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        b'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        b'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        b'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        b'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        b'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        b'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        b'0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        b'1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        b'3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        b'4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        b'5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        b'6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        b'7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        b'8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        b'9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        b':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        b'/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        b'-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        b'%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        b'|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        b']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        b'(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        b')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        _ => [0x00; 7],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_clamp_parameters_and_cycle_presets() {
        let mut ctrl = ControlState::new(960.0, 540.0);
        for _ in 0..40 {
            ctrl.apply(ControlAction::BlurUp, 960.0, 540.0);
        }
        assert_eq!(ctrl.target_params.blur_radius, 32.0);
        for _ in 0..40 {
            ctrl.apply(ControlAction::BlurDown, 960.0, 540.0);
        }
        assert_eq!(ctrl.target_params.blur_radius, 0.0);

        let initial_bg = ctrl.bg_preset;
        for _ in 0..BackgroundPreset::ALL.len() {
            ctrl.apply(ControlAction::CycleBackground, 960.0, 540.0);
        }
        assert_eq!(ctrl.bg_preset, initial_bg);
    }

    #[test]
    fn hud_renders_without_panicking_on_small_or_normal_buffers() {
        let ctrl = ControlState::new(960.0, 540.0);
        let mut small = vec![0u32; 64 * 64];
        ctrl.draw_hud(&mut small, 64, 64, FrameMetrics::default());

        let mut normal = vec![0x00_20_30_40; 800 * 200];
        ctrl.draw_hud(
            &mut normal,
            800,
            200,
            FrameMetrics {
                frame_ms: 1.8,
                fps: 60.0,
                scratch_kb: 240,
                ..Default::default()
            },
        );
        assert!(normal.contains(&0x00_F4_F8_FF));
    }
}

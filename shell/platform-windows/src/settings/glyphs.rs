//! Procedural monochrome glyphs for the Settings sidebar squircles.

use mako_ui::sdf::{circle, glyph_mask, ring, rounded_box, rounded_box_outline, segment};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SidebarGlyph {
    Wifi,
    Bluetooth,
    Network,
    Vpn,
    Battery,
    General,
    Accessibility,
    Appearance,
    DesktopDock,
    Desktop,
    Displays,
    MenuBar,
    Launcher,
    Spotlight,
    Wallpaper,
    Notifications,
    Sound,
}

/// Rasterizes a white alpha mask for a sidebar glyph at the requested physical size.
pub(super) fn mask(kind: SidebarGlyph, size: u32) -> Vec<u8> {
    glyph_mask(size, |x, y, stroke| glyph_distance(kind, x, y, stroke))
}

fn glyph_distance(kind: SidebarGlyph, x: f32, y: f32, stroke: f32) -> f32 {
    match kind {
        SidebarGlyph::Wifi => {
            let dy = y - 0.53;
            let arc =
                |radius: f32| ring(x, dy, radius, stroke * 0.61).max((dy + x.abs() * 0.95) * 0.7);
            arc(0.35)
                .min(arc(0.63))
                .min(arc(0.91))
                .min(circle(x, y - 0.47, 0.103))
        }
        SidebarGlyph::Bluetooth => {
            segment(x, y, 0.0, -0.62, 0.0, 0.62)
                .min(segment(x, y, 0.0, -0.62, 0.40, -0.30))
                .min(segment(x, y, 0.40, -0.30, -0.36, 0.26))
                .min(segment(x, y, 0.0, 0.62, 0.40, 0.30))
                .min(segment(x, y, 0.40, 0.30, -0.36, -0.26))
                - stroke
        }
        SidebarGlyph::Network => {
            let line = stroke * 0.56;
            let globe = ring(x, y, 0.64, stroke * 0.78);
            let meridian =
                (((x / 0.28).powi(2) + (y / 0.61).powi(2)).sqrt() - 1.0).abs() * 0.28 - line;
            globe
                .min(meridian)
                .min(segment(x, y, -0.60, 0.0, 0.60, 0.0) - line)
        }
        SidebarGlyph::Vpn => {
            let shield = segment(x, y, -0.55, -0.55, 0.55, -0.55)
                .min(segment(x, y, -0.55, -0.55, -0.55, 0.10))
                .min(segment(x, y, 0.55, -0.55, 0.55, 0.10))
                .min(segment(x, y, -0.55, 0.10, 0.0, 0.63))
                .min(segment(x, y, 0.55, 0.10, 0.0, 0.63))
                - stroke;
            let keyhole =
                circle(x, y + 0.04, 0.13).min(segment(x, y, 0.0, 0.10, 0.0, 0.27) - stroke);
            shield.min(keyhole)
        }
        SidebarGlyph::Battery => {
            let body = rounded_box_outline(x, y, 0.58, 0.31, 0.08, stroke);
            let nub = rounded_box(x - 0.69, y, 0.055, 0.11, 0.02);
            let level = rounded_box(x + 0.16, y, 0.27, 0.13, 0.025);
            body.min(nub).min(level)
        }
        SidebarGlyph::General => {
            let mut gear = circle(x, y, 0.50);
            for tooth in 0..8 {
                let angle = tooth as f32 * std::f32::consts::PI / 4.0;
                gear = gear.min(circle(x - angle.cos() * 0.61, y - angle.sin() * 0.61, 0.12));
            }
            gear.max(-circle(x, y, 0.21))
        }
        SidebarGlyph::Accessibility => {
            let line = stroke * 0.62;
            let head = circle(x, y + 0.33, 0.10);
            let body = segment(x, y, 0.0, -0.16, 0.0, 0.12) - line;
            let arms = segment(x, y, -0.35, -0.12, 0.35, -0.12) - line;
            let legs = segment(x, y, 0.0, 0.06, -0.19, 0.40)
                .min(segment(x, y, 0.0, 0.06, 0.19, 0.40))
                - line;
            ring(x, y, 0.66, stroke * 0.68)
                .min(head)
                .min(body)
                .min(arms)
                .min(legs)
        }
        SidebarGlyph::Appearance => {
            let outline = ring(x, y, 0.54, stroke);
            let half = if x > 0.0 { circle(x, y, 0.46) } else { 1.0 };
            outline.min(half)
        }
        SidebarGlyph::DesktopDock => {
            let screen = rounded_box_outline(x, y + 0.08, 0.62, 0.42, 0.09, stroke);
            let dock = segment(x, y, -0.38, 0.30, 0.38, 0.30) - stroke * 1.25;
            let stem = segment(x, y, 0.0, 0.50, 0.0, 0.60) - stroke;
            let base = segment(x, y, -0.25, 0.60, 0.25, 0.60) - stroke;
            screen.min(dock).min(stem).min(base)
        }
        SidebarGlyph::Desktop => {
            // A screen with icons down its right side.
            let screen = rounded_box_outline(x, y, 0.64, 0.48, 0.10, stroke);
            let icons = circle(x - 0.36, y + 0.20, 0.09).min(circle(x - 0.36, y - 0.14, 0.09));
            let more = circle(x - 0.08, y + 0.20, 0.09);
            screen.min(icons).min(more)
        }
        SidebarGlyph::Displays => {
            let screen = rounded_box_outline(x, y + 0.08, 0.59, 0.39, 0.09, stroke);
            let stem = segment(x, y, 0.0, 0.47, 0.0, 0.61) - stroke;
            let base = segment(x, y, -0.26, 0.61, 0.26, 0.61) - stroke;
            screen.min(stem).min(base)
        }
        SidebarGlyph::MenuBar => {
            let bar = rounded_box_outline(x, y + 0.35, 0.62, 0.20, 0.06, stroke);
            let dot = circle(x + 0.37, y + 0.35, 0.06);
            let item = segment(x, y, -0.40, 0.35, -0.10, 0.35) - stroke * 1.1;
            let body = segment(x, y, -0.28, -0.32, 0.28, -0.32) - stroke;
            bar.min(dot).min(item).min(body)
        }
        SidebarGlyph::Launcher => {
            // A drop rising out of a bar.
            let drop = circle(x, y + 0.24, 0.36);
            let bar = segment(x, y, -0.46, 0.52, 0.46, 0.52) - stroke * 1.1;
            let neck = segment(x, y, 0.0, 0.0, 0.0, 0.5) - stroke * 0.8;
            drop.min(bar).min(neck)
        }
        SidebarGlyph::Spotlight => {
            let lens = ring(x + 0.10, y + 0.10, 0.38, stroke);
            let handle = segment(x, y, 0.18, 0.18, 0.56, 0.56) - stroke * 1.05;
            lens.min(handle)
        }
        SidebarGlyph::Wallpaper => {
            let frame = rounded_box_outline(x, y, 0.62, 0.50, 0.10, stroke);
            let mountain = segment(x, y, -0.50, 0.27, -0.13, -0.13)
                .min(segment(x, y, -0.13, -0.13, 0.10, 0.10))
                .min(segment(x, y, 0.10, 0.10, 0.28, -0.05))
                .min(segment(x, y, 0.28, -0.05, 0.54, 0.30))
                - stroke;
            let sun = circle(x + 0.28, y + 0.24, 0.09);
            frame.min(mountain).min(sun)
        }
        SidebarGlyph::Notifications => {
            let dome = {
                let d = ((x * x + (y + 0.08) * (y + 0.08)).sqrt() - 0.38).abs() - stroke;
                if y <= -0.08 { d } else { 1.0 }
            };
            let sides = segment(x, y, -0.38, -0.08, -0.38, 0.24)
                .min(segment(x, y, 0.38, -0.08, 0.38, 0.24))
                - stroke;
            let base = segment(x, y, -0.46, 0.24, 0.46, 0.24) - stroke * 1.2;
            let clapper = circle(x, y - 0.43, 0.085);
            dome.min(sides).min(base).min(clapper)
        }
        SidebarGlyph::Sound => {
            let body = segment(x, y, -0.50, -0.16, -0.22, -0.16)
                .min(segment(x, y, -0.22, -0.16, 0.10, -0.44))
                .min(segment(x, y, 0.10, -0.44, 0.10, 0.44))
                .min(segment(x, y, 0.10, 0.44, -0.22, 0.16))
                .min(segment(x, y, -0.22, 0.16, -0.50, 0.16))
                .min(segment(x, y, -0.50, 0.16, -0.50, -0.16))
                - stroke;
            let wave = |radius: f32| {
                let d = ((x - 0.10).powi(2) + y * y).sqrt() - radius;
                let ring = d.abs() - stroke;
                if x > 0.16 && y.abs() < radius * 0.92 {
                    ring
                } else {
                    1.0
                }
            };
            body.min(wave(0.28)).min(wave(0.50))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sidebar_glyph_rasterizes_a_visible_mark() {
        for glyph in [
            SidebarGlyph::Wifi,
            SidebarGlyph::Bluetooth,
            SidebarGlyph::Network,
            SidebarGlyph::Vpn,
            SidebarGlyph::Battery,
            SidebarGlyph::General,
            SidebarGlyph::Accessibility,
            SidebarGlyph::Appearance,
            SidebarGlyph::DesktopDock,
            SidebarGlyph::Desktop,
            SidebarGlyph::Displays,
            SidebarGlyph::MenuBar,
            SidebarGlyph::Launcher,
            SidebarGlyph::Spotlight,
            SidebarGlyph::Wallpaper,
            SidebarGlyph::Notifications,
            SidebarGlyph::Sound,
        ] {
            let mask = mask(glyph, 20);
            assert!(
                mask.iter().filter(|coverage| **coverage > 160).count() >= 8,
                "{glyph:?} is visually empty"
            );
        }
    }
}

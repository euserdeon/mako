//! Procedural monochrome glyphs for the Settings sidebar squircles.

use mako_ui::sdf::{circle, glyph_mask, ring, segment};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum SidebarGlyph {
    Wifi,
    Bluetooth,
    Network,
    Vpn,
    Battery,
    General,
    Defaults,
    Accessibility,
    Appearance,
    DesktopDock,
    Desktop,
    Displays,
    MenuBar,
    Island,
    Launcher,
    Spotlight,
    Wallpaper,
    Notifications,
    Sound,
}

/// Rasterizes a white alpha mask for a sidebar glyph at the requested physical size.
pub(super) fn mask(kind: SidebarGlyph, size: u32) -> Vec<u8> {
    use mako_ui::cupertino as set;
    let icon = match kind {
        SidebarGlyph::Wifi => set::WIFI,
        SidebarGlyph::Bluetooth => set::BLUETOOTH,
        SidebarGlyph::Network => set::GLOBE,
        SidebarGlyph::Vpn => set::LOCK_SHIELD,
        SidebarGlyph::Battery => set::BATTERY_FULL,
        SidebarGlyph::General => set::GEAR_ALT_FILL,
        SidebarGlyph::Defaults => set::SQUARE_GRID_2X2_FILL,
        SidebarGlyph::Appearance => set::CIRCLE_LEFTHALF_FILL,
        SidebarGlyph::DesktopDock => set::RECTANGLE_DOCK,
        SidebarGlyph::Desktop => set::DESKTOPCOMPUTER,
        SidebarGlyph::Displays => set::TV,
        SidebarGlyph::MenuBar => set::UIWINDOW_SPLIT_2X1,
        SidebarGlyph::Launcher => set::ROCKET_FILL,
        SidebarGlyph::Spotlight => set::SEARCH,
        SidebarGlyph::Wallpaper => set::PHOTO,
        SidebarGlyph::Notifications => set::BELL_FILL,
        SidebarGlyph::Sound => set::SPEAKER_2_FILL,
        // The set has none for these.
        SidebarGlyph::Island => return island(size),
        SidebarGlyph::Accessibility => return accessibility(size),
    };
    set::mask(icon, size)
}

/// A display with the island at its top.
fn island(size: u32) -> Vec<u8> {
    glyph_mask(size, |x, y, stroke| {
        let rounded = |cx: f32, cy: f32, w: f32, h: f32, r: f32| {
            let (qx, qy) = ((x - cx).abs() - w + r, (y - cy).abs() - h + r);
            qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
        };
        let display = rounded(0.0, 0.0, 0.76, 0.56, 0.2).abs() - stroke * 0.62;
        display.min(rounded(0.0, -0.36, 0.36, 0.17, 0.15))
    })
}

/// A figure with its arms out, in a ring.
fn accessibility(size: u32) -> Vec<u8> {
    glyph_mask(size, |x, y, stroke| {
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
    })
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
            SidebarGlyph::Island,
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

//! What Mako draws on another app's title bar.

use mako_chrome::{
    ChromeAnimSnapshot, ChromeClipRect, TrafficLightMetrics, TrafficLightPalette,
    TrafficLightRasterCache, TrafficLightSide, TrafficLightsLayout, WindowChromeState,
    render_traffic_lights_animated,
};
use shell_core::ScreenRect;
use shell_core::tiling::TileAction;
use shell_ui::RectF;

use crate::ui_text::{self, Align, TextStyle};

/// The room the traffic lights take, in points: the Finder's circles with the same space
/// before them as after.
pub(super) const ROOM: f32 = 70.0;
/// From the edge of the window to the first circle, in points.
const MARGIN: f32 = 12.0;
/// The corners of a window, in points.
const CORNER: f32 = 8.0;

/// Barely there: nothing one can see, but the pointer stops on it.
const HANDLE: u32 = 0x0100_0000;

/// What stays uncovered of a window's outline, in pixels: the line around it, and the square each
/// of its round corners is in. Windows draws both better than anything laid over them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Outline {
    pub rim: i32,
    pub corner: i32,
}

impl Outline {
    pub fn new(rim: i32, round: bool, scale: f32) -> Self {
        let corner = if round { (CORNER * scale).ceil() as i32 } else { 0 };
        Self { rim, corner }
    }

    fn uncover(self, pixels: &mut [u32], width: i32, height: i32, side: Side) {
        for y in 0..height {
            let reach = if y < self.rim {
                width
            } else if y < self.corner {
                self.corner.max(self.rim)
            } else {
                self.rim
            };
            let reach = reach.clamp(0, width);
            let row = y * width;
            let from = if side == Side::Left { row } else { row + width - reach };
            pixels[from as usize..(from + reach) as usize].fill(0);
        }
    }
}

/// An ink column, from the top down, over `width`, up to the right end of the window.
pub(super) fn band(ink: &[u32], width: i32, outline: Outline) -> Vec<u32> {
    let mut pixels: Vec<u32> = ink
        .iter()
        .flat_map(|ink| std::iter::repeat_n(*ink, width.max(0) as usize))
        .collect();
    outline.uncover(&mut pixels, width, ink.len() as i32, Side::Right);
    pixels
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Side {
    Left,
    Right,
}

fn round_top(pixels: &mut [u32], width: i32, height: i32, side: Side, radius: f32) {
    let reach = (radius.ceil() as i32).min(width).min(height);
    for y in 0..reach {
        for n in 0..reach {
            let (dx, dy) = (radius - n as f32 - 0.5, radius - y as f32 - 0.5);
            let cover = (radius - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            let x = if side == Side::Left { n } else { width - 1 - n };
            let pixel = &mut pixels[(y * width + x) as usize];
            *pixel = faded(*pixel, cover);
        }
    }
}

/// A premultiplied pixel over an opaque one.
pub(super) fn over(pixel: u32, under: u32) -> u32 {
    let left = 255 - (pixel >> 24);
    let channel = |shift: u32| {
        (((pixel >> shift) & 255) + (((under >> shift) & 255) * left + 127) / 255).min(255) << shift
    };
    0xFF00_0000 | channel(0) | channel(8) | channel(16)
}

/// A premultiplied pixel at `cover` of its strength.
fn faded(pixel: u32, cover: f32) -> u32 {
    [0, 8, 16, 24]
        .map(|shift| {
            let channel = ((pixel >> shift) & 255) as f32;
            ((channel * cover).round() as u32) << shift
        })
        .iter()
        .sum()
}

/// What goes under the lights and the moved piece, `solid` wide, and then the free stretches
/// of the bar, which are only there to be dragged.
///
/// `ink` is the bar at its left end, from the top down; `tint` is what it has in each column, for
/// what comes after `lights`: a bar that lets the desktop through has another colour there.
pub(super) fn ground(
    ink: &[u32],
    (tint, lights): (&[u32], i32),
    width: i32,
    solid: i32,
    grips: &[(i32, i32)],
    outline: Outline,
) -> Vec<u32> {
    let mut pixels = vec![0u32; (width * ink.len() as i32).max(0) as usize];
    for (y, ink) in ink.iter().enumerate() {
        let row = &mut pixels[y * width as usize..(y + 1) * width as usize];
        let solid_end = solid.clamp(0, width) as usize;
        row[..solid_end].fill(*ink);
        let start = tint.first().copied().unwrap_or(*ink);
        let after = row.iter_mut().zip(tint).take(solid_end);
        for (pixel, tint) in after.skip(lights.max(0) as usize) {
            *pixel = moved_on(*ink, start, *tint);
        }
        for &(from, to) in grips {
            let (from, to) = (from.clamp(solid, width), to.clamp(solid, width));
            row[from as usize..to as usize].fill(HANDLE);
        }
    }
    outline.uncover(&mut pixels, width, ink.len() as i32, Side::Left);
    pixels
}

/// `ink`, as far from itself as `to` is from `from`.
fn moved_on(ink: u32, from: u32, to: u32) -> u32 {
    let channel = |shift: u32| {
        let of = |ink: u32| ((ink >> shift) & 255) as i32;
        ((of(ink) + of(to) - of(from)).clamp(0, 255) as u32) << shift
    };
    0xFF00_0000 | channel(0) | channel(8) | channel(16)
}

pub(super) fn lights_layout(middle: i32, scale: f32) -> TrafficLightsLayout {
    let metrics = TrafficLightMetrics::MACOS_STANDARD;
    let top = middle as f32 - (metrics.diameter * 0.5 * scale).round();
    TrafficLightsLayout::compute_at(
        (MARGIN * scale).round(),
        top,
        scale,
        metrics,
        TrafficLightSide::Left,
    )
}

/// Whether the bar is dark, from its ink.
pub(super) fn is_dark(ink: &[u32]) -> bool {
    let Some(ink) = ink.get(ink.len() / 2) else {
        return true;
    };
    let channel = |shift: u32| ((ink >> shift) & 255) as f32;
    0.299 * channel(16) + 0.587 * channel(8) + 0.114 * channel(0) < 128.0
}

/// The same lights as the Finder's, by the same code.
pub(super) fn lights(
    (width, height): (i32, i32),
    layout: &TrafficLightsLayout,
    state: &WindowChromeState,
    anim: &ChromeAnimSnapshot,
    dark: bool,
    cache: &mut TrafficLightRasterCache,
) -> Vec<u32> {
    // Painted all over, if invisibly, so a press between two circles is not the app's.
    let mut pixels = vec![HANDLE; (width * height).max(0) as usize];
    let (w, h) = (width as usize, height as usize);
    let palette = if dark {
        TrafficLightPalette::dark()
    } else {
        TrafficLightPalette::light()
    };
    render_traffic_lights_animated(
        &mut pixels,
        w,
        h,
        ChromeClipRect::from_size(w, h),
        layout,
        state,
        anim,
        &palette,
        cache,
    );
    pixels
}

/// The light that follows the pointer over the moved piece: the app cannot draw its own there,
/// as the pointer is not on it.
pub(super) fn glow(width: i32, height: i32, dark: bool, scale: f32) -> Vec<u32> {
    let alpha = if dark { 30u32 } else { 22 };
    let ink = if dark {
        alpha * 0x0101_0101
    } else {
        alpha << 24
    };
    let mut pixels = vec![ink; (width * height).max(0) as usize];
    let radius = (6.0 * scale)
        .min(width as f32 * 0.5)
        .min(height as f32 * 0.5);
    round_top(&mut pixels, width, height, Side::Left, radius);
    round_top(&mut pixels, width, height, Side::Right, radius);
    pixels.reverse();
    round_top(&mut pixels, width, height, Side::Left, radius);
    round_top(&mut pixels, width, height, Side::Right, radius);
    pixels
}

/// A name under what the pointer rests on.
pub(super) fn tip(text: &str, dark: bool, scale: f32) -> (Vec<u32>, i32, i32) {
    let px = |dip: f32| (dip * scale).round();
    let style = TextStyle::new(false, 12.0, scale);
    let width = (ui_text::measure(text, style) + px(16.0))
        .min(px(360.0))
        .ceil() as i32;
    let height = px(24.0) as i32;
    let (back, rim, ink) = if dark {
        (0xFF2C_2C2E, 0xFF4A_4A4D, (235, 235, 240))
    } else {
        (0xFFF7_F7F8, 0xFFCF_CFD3, (28, 28, 30))
    };
    let mut pixels = vec![back; (width * height) as usize];
    for y in 0..height {
        for x in 0..width {
            if x == 0 || y == 0 || x == width - 1 || y == height - 1 {
                pixels[(y * width + x) as usize] = rim;
            }
        }
    }
    let pad = px(8.0);
    ui_text::draw_line(
        &mut pixels,
        (width as usize, height as usize),
        text,
        RectF::new(pad, 0.0, width as f32 - pad * 2.0, height as f32),
        style,
        Align::Left,
        ui_text::argb(ink, 1.0),
    );
    (pixels, width, height)
}

/// Where a window dropped at `(x, y)` of `screen` goes: the sides halve it, their ends quarter
/// it and the top, up to the work area, fills the screen.
pub(super) fn snap_at(screen: ScreenRect, work: ScreenRect, x: i32, y: i32) -> Option<TileAction> {
    const EDGE: i32 = 8;
    let (left, right) = (x <= screen.x + EDGE, x >= screen.right() - 1 - EDGE);
    if left || right {
        let fifth = work.height / 5;
        return Some(
            match (left, y < work.y + fifth, y > work.bottom() - fifth) {
                (true, true, _) => TileAction::TopLeft,
                (true, _, true) => TileAction::BottomLeft,
                (true, ..) => TileAction::LeftHalf,
                (false, true, _) => TileAction::TopRight,
                (false, _, true) => TileAction::BottomRight,
                (false, ..) => TileAction::RightHalf,
            },
        );
    }
    (y <= screen.y + EDGE).then_some(TileAction::Maximize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_edges_snap_and_the_middle_does_not() {
        let screen = ScreenRect::new(-1920, 0, 1920, 1080);
        let work = ScreenRect::new(-1920, 28, 1920, 1052);
        let at = |x, y| snap_at(screen, work, x, y);
        assert_eq!(at(-1920, 500), Some(TileAction::LeftHalf));
        assert_eq!(at(-1918, 60), Some(TileAction::TopLeft));
        assert_eq!(at(-1918, 1060), Some(TileAction::BottomLeft));
        assert_eq!(at(-1, 500), Some(TileAction::RightHalf));
        assert_eq!(at(-1, 40), Some(TileAction::TopRight));
        assert_eq!(at(-1, 1070), Some(TileAction::BottomRight));
        assert_eq!(at(-900, 0), Some(TileAction::Maximize));
        assert_eq!(at(-900, 40), None);
        assert_eq!(at(-1800, 500), None);
    }

    #[test]
    fn the_ground_covers_its_end_and_is_held_by_the_free_bar_only() {
        let outline = Outline::new(1, true, 1.0);
        let tint = [0xFF20_2020; 400];
        let pixels = ground(&[0xFF20_2020; 30], (&tint, 70), 400, 120, &[(150, 300)], outline);
        let at = |x: usize, y: usize| pixels[y * 400 + x];
        assert_eq!(at(60, 15), 0xFF20_2020);
        assert_eq!(at(130, 15), 0, "the app's own, untouched");
        assert_eq!(at(200, 15) >> 24, 1, "held, and cannot be seen");
        assert_eq!(at(350, 15), 0);
        assert_eq!((at(0, 0), at(7, 7)), (0, 0), "the round corner is the window's own");
        assert_eq!((at(60, 0), at(0, 20)), (0, 0), "and so is the line around it");
        assert_eq!((at(60, 1), at(1, 20), at(8, 7)), (0xFF20_2020, 0xFF20_2020, 0xFF20_2020));
    }

    #[test]
    fn the_patch_leaves_the_outline_on_the_right() {
        let pixels = band(&[0xFFFF_FFFF; 30], 100, Outline::new(1, true, 1.0));
        let at = |x: usize, y: usize| pixels[y * 100 + x];
        assert_eq!((at(0, 1), at(99, 1), at(92, 7), at(99, 20)), (0xFFFF_FFFF, 0, 0, 0));
        assert_eq!((at(91, 7), at(98, 20)), (0xFFFF_FFFF, 0xFFFF_FFFF));
        let full = band(&[0xFFFF_FFFF; 30], 100, Outline::new(0, false, 1.0));
        assert!(full.iter().all(|pixel| *pixel == 0xFFFF_FFFF), "maximized it has none");
    }

    #[test]
    fn the_ground_has_the_colour_of_the_bar_at_each_place_after_the_lights() {
        let tint: Vec<u32> = (0..400).map(|x| 0xFF20_2020 + x / 10).collect();
        let outline = Outline::new(0, false, 1.0);
        let pixels = ground(&[0xFF20_2020; 30], (&tint, 70), 400, 300, &[], outline);
        assert_eq!((pixels[10], pixels[60]), (0xFF20_2020, 0xFF20_2020));
        assert_eq!(pixels[250], 0xFF20_2020 + 25);
    }

    #[test]
    fn a_light_lies_over_the_bar() {
        assert_eq!(over(0, 0xFF12_3456), 0xFF12_3456);
        assert_eq!(over(0xFFAB_CDEF, 0xFF12_3456), 0xFFAB_CDEF);
        assert_eq!(over(0x8040_4040, 0xFF80_8080), 0xFF80_8080);
    }

    #[test]
    fn the_lights_fit_their_room_at_every_size() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let layout = lights_layout((20.0 * scale) as i32, scale);
            assert!(layout.close.x > 0.0);
            assert!(layout.maximize.right() < ROOM * scale - 4.0 * scale);
            let (w, h) = ((ROOM * scale) as i32, (40.0 * scale) as i32);
            let state = WindowChromeState::default();
            let anim = ChromeAnimSnapshot::from_state(&state);
            let pixels = lights(
                (w, h),
                &layout,
                &state,
                &anim,
                true,
                &mut TrafficLightRasterCache::new(),
            );
            let middle = |r: mako_chrome::ChromeRect| {
                pixels[(r.center_y() as i32 * w + r.center_x() as i32) as usize]
            };
            for light in [layout.close, layout.minimize, layout.maximize] {
                assert!(middle(light) >> 24 > 200, "{scale}: a circle is drawn");
            }
            assert!(
                pixels.iter().all(|pixel| pixel >> 24 > 0),
                "no hole to the app"
            );
        }
    }

    #[test]
    fn the_bar_is_dark_or_light_by_its_ink() {
        assert!(is_dark(&[0xFF20_2124; 30]) && !is_dark(&[0xFFF3_F3F3; 30]));
    }
}

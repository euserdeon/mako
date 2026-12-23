//! What Mako draws on another app's title bar.

use std::cell::RefCell;

use mako_chrome::{
    ChromeAnimSnapshot, ChromeClipRect, TrafficLightMetrics, TrafficLightPalette,
    TrafficLightRasterCache, TrafficLightSide, TrafficLightsLayout, WindowChromeState,
    render_traffic_lights_animated,
};
use mako_ui::widgets::tooltip::{draw_tooltip, measure_tooltip};
use mako_ui::{Canvas, TextEngine, ThemeTokens};
use shell_core::ScreenRect;
use shell_core::tiling::TileAction;
use shell_ports::FontSourcePort;
use shell_ui::RectF;

use crate::finder_fonts::Win32FontSource;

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
    /// Where the line around the window is part of its own buttons.
    pub pressed: Pressed,
}

/// Whether the window's own buttons go on to the very top of it, and to its right end. Where they
/// do not, the line there resizes the window, and stays the app's.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Pressed {
    pub top: bool,
    pub right: bool,
}

impl Outline {
    pub fn new(rim: i32, round: bool, scale: f32) -> Self {
        let corner = if round { (CORNER * scale).ceil() as i32 } else { 0 };
        Self { rim, corner, pressed: Pressed::default() }
    }

    /// How much of the pixel `n` from the right end and `y` from the top is inside of the line
    /// around the window, round corner and all.
    fn within(self, n: i32, y: i32) -> f32 {
        if n < self.rim || y < self.rim {
            return 0.0;
        }
        if n >= self.corner || y >= self.corner {
            return 1.0;
        }
        let round = self.corner as f32;
        let (dx, dy) = (round - n as f32 - 0.5, round - y as f32 - 0.5);
        ((self.corner - self.rim) as f32 - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0)
    }

    /// The rows of a bar down to `height`, from the line around the window on, as from one to the
    /// next and how far each is from the right end: those beside the round corner, then the rest.
    pub fn rows(self, height: i32) -> Vec<(i32, i32, i32)> {
        let mut rows: Vec<(i32, i32, i32)> = Vec::new();
        for y in self.rim..height {
            let inset = if y < self.corner { self.inset(y) } else { self.rim };
            match rows.last_mut() {
                Some((_, to, last)) if *last == inset => *to = y + 1,
                _ => rows.push((y, y + 1, inset)),
            }
        }
        rows
    }

    /// Where row `y` of the bar is whole, from the right end.
    pub fn inset(self, y: i32) -> i32 {
        (0..self.corner).find(|&n| self.within(n, y) >= 1.0).unwrap_or(self.corner.max(self.rim))
    }

    /// The window's own buttons go on under its round corner: the patch follows that, and what is
    /// seen of the outline cannot be pressed but where it resizes the window.
    fn close(self, pixels: &mut [u32], width: i32, height: i32) {
        let reach = self.corner.max(self.rim).min(width);
        for y in 0..height {
            let across = if y < self.rim { width } else { reach };
            for n in 0..across {
                let pixel = &mut pixels[(y * width + width - 1 - n) as usize];
                let free = (y < self.rim && !self.pressed.top)
                    || (n < self.rim && !self.pressed.right);
                *pixel = if free { 0 } else { faded(*pixel, self.within(n, y)).max(HANDLE) };
            }
        }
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

/// What goes over the window's own buttons, `width` up to its right end. `ink` is the bar behind
/// them, from the top down, and `tint` what it has in each column, as seen at `middle`.
pub(super) fn band(
    ink: &[u32],
    (tint, middle): (&[u32], i32),
    width: i32,
    outline: Outline,
) -> Vec<u32> {
    let width = width.max(0);
    let from = ink.get(middle.max(0) as usize).copied().unwrap_or_default();
    let tint = &tint[tint.len().saturating_sub(width as usize)..];
    let mut pixels = Vec::with_capacity(ink.len() * width as usize);
    for ink in ink {
        if tint.len() == width as usize {
            pixels.extend(tint.iter().map(|to| moved_on(*ink, from, *to)));
        } else {
            pixels.extend(std::iter::repeat_n(*ink, width as usize));
        }
    }
    outline.close(&mut pixels, width, ink.len() as i32);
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

/// The one colour all of these come to.
pub(super) fn mean(ink: &[u32]) -> u32 {
    let channel = |shift: u32| {
        let all: u64 = ink.iter().map(|ink| u64::from((ink >> shift) & 255)).sum();
        ((all / ink.len().max(1) as u64) as u32) << shift
    };
    0xFF00_0000 | channel(0) | channel(8) | channel(16)
}

/// An opaque colour with `part` of another in it.
pub(super) fn mix(ink: u32, other: u32, part: f32) -> u32 {
    let channel = |shift: u32| {
        let [ink, other] = [ink, other].map(|ink| ((ink >> shift) & 255) as f32);
        ((ink + (other - ink) * part).round() as u32) << shift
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

/// A name under what the pointer rests on, rendered via the canonical Golden Gate tooltip widget.
pub(super) fn tip(text: &str, dark: bool, scale: f32) -> (Vec<u32>, i32, i32) {
    thread_local! {
        static TEXT: RefCell<TextEngine> = RefCell::new(TextEngine::from_system_fonts(
            &Win32FontSource.load_ui_fonts(),
        ));
    }
    let pad = (8.0 * scale).round();
    TEXT.with(|engine| {
        let mut engine = engine.borrow_mut();
        let (pill_w, pill_h) = measure_tooltip(&mut engine, text, scale);
        let pill_w = pill_w.min((360.0 * scale).round());
        let width = (pill_w + pad * 2.0).ceil() as i32;
        let height = (pill_h + pad * 2.0).ceil() as i32;
        let mut pixels = vec![0u32; (width * height) as usize];
        let mut canvas = Canvas::new(&mut pixels, width as usize, height as usize);
        let tokens = ThemeTokens::new(dark);
        let rect = RectF::new(pad, pad, pill_w, pill_h);
        draw_tooltip(&mut canvas, &mut engine, rect, text, &tokens, scale);
        (pixels, width, height)
    })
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
        let pixels = band(&[0xFFFF_FFFF; 30], (&[], 15), 100, Outline::new(1, true, 1.0));
        let at = |x: usize, y: usize| pixels[y * 100 + x];
        assert_eq!((at(0, 0), at(99, 1), at(99, 20)), (0, 0, 0), "they resize the window");
        assert_eq!((at(0, 1), at(91, 7), at(98, 20)), (0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF));
        assert_eq!(at(94, 5), 0xFFFF_FFFF, "the bar goes on into the round corner");
        assert_eq!(at(98, 1), HANDLE, "outside of it nothing is seen, nor pressed");
        let full = band(&[0xFFFF_FFFF; 30], (&[], 15), 100, Outline::new(0, false, 1.0));
        assert!(full.iter().all(|pixel| *pixel == 0xFFFF_FFFF), "maximized it has none");
    }

    #[test]
    fn what_is_shown_live_goes_around_the_round_corner() {
        let outline = Outline::new(1, true, 1.0);
        let rows = outline.rows(42);
        assert_eq!((rows[0].0, rows[rows.len() - 1].1), (1, 42), "{rows:?}");
        assert!(rows.windows(2).all(|two| two[0].1 == two[1].0), "with no gap: {rows:?}");
        assert!(rows.windows(2).all(|two| two[0].2 > two[1].2), "ever wider: {rows:?}");
        assert!(rows[0].2 >= 7 && rows.len() <= 7, "{rows:?}");
        for &(from, to, inset) in &rows {
            assert!((from..to).all(|y| outline.within(inset, y) >= 1.0), "{rows:?}");
        }
        assert_eq!(Outline::new(0, false, 1.0).rows(42), [(0, 42, 0)], "maximized");
    }

    /// In the Task Manager the button that closes goes on to the last pixel of the corner.
    #[test]
    fn nothing_of_the_buttons_can_be_pressed_where_they_go_on_to_the_edge() {
        let mut outline = Outline::new(1, true, 1.0);
        outline.pressed = Pressed { top: true, right: true };
        let pixels = band(&[0xFFFF_FFFF; 30], (&[], 15), 100, outline);
        assert!(pixels.iter().all(|pixel| pixel >> 24 > 0));
        assert_eq!((pixels[50], pixels[20 * 100 + 99]), (HANDLE, HANDLE), "the line is still seen");
        outline.pressed.right = false;
        let pixels = band(&[0xFFFF_FFFF; 30], (&[], 15), 100, outline);
        assert_eq!((pixels[50], pixels[99], pixels[20 * 100 + 99]), (HANDLE, 0, 0));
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
    fn the_patch_changes_along_the_bar_as_the_bar_does() {
        // Lighter to the right, and to the bottom.
        let ink: Vec<u32> = (0..30).map(|y| 0xFF20_2020 + y * 0x01_0101).collect();
        let tint: Vec<u32> = (0..1000).map(|x| 0xFF10_1010 + (x / 20) * 0x01_0101).collect();
        let seen_at = 15;
        let pixels = band(&ink, (&tint, seen_at), 100, Outline::new(0, false, 1.0));
        let row = |y: usize| &pixels[y * 100..(y + 1) * 100];
        assert_eq!(row(15)[0], tint[900], "as the bar is right there");
        assert_eq!(row(15)[99], tint[999]);
        assert_eq!(row(20)[99] - row(15)[99], 5 * 0x01_0101, "and further down");
    }

    #[test]
    fn the_bar_is_dark_or_light_by_its_ink() {
        assert!(is_dark(&[0xFF20_2124; 30]) && !is_dark(&[0xFFF3_F3F3; 30]));
    }

    #[test]
    fn tooltip_renders_golden_gate_pill_in_light_and_dark() {
        for dark in [false, true] {
            let (pixels, w, h) = tip("Close", dark, 1.5);
            assert!(w > 30 && h > 30);
            // Outer shadow margin corner stays transparent (rounded pill, not a harsh square).
            assert_eq!(pixels[0] >> 24, 0);
            // Center of the pill is opaque.
            let center = pixels[(h / 2) as usize * w as usize + (w / 2) as usize];
            assert!(center >> 24 > 200);
        }
    }
}

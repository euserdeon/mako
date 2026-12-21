//! Procedural monochrome glyphs for the top bar's panels (Control Center and friends).
//!
//! Drawn from signed distances like the Settings sidebar glyphs, so they stay sharp at any
//! scale and need no symbol font (Segoe UI has none of these, and they came out as boxes).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use mako_ui::sdf::{circle, polygon, ring, rounded_box, segment};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum PanelGlyph {
    Wifi,
    Bluetooth,
    Moon,
    /// Focus: no notification rings.
    BellSlash,
    Sun,
    Speaker,
    SpeakerMuted,
    Play,
    Pause,
    Forward,
    Backward,
    Note,
    /// The audio output picker: rings over a triangle, as AirPlay draws it.
    Output,
    /// A wired network: one box linked to two below it.
    Ethernet,
    Power,
    Lock,
    /// One turn of an arrow: restart.
    Restart,
    /// Head and shoulders.
    Person,
    /// An arrow out of a door.
    Leave,
    ChevronLeft,
    ChevronRight,
    Stopwatch,
    Calendar,
    Sliders,
    /// Sharing with what is near: rings open below, round a dot, as AirDrop draws it.
    Nearby,
    /// Windows side by side: a large one, three small ones beside it (Stage Manager's place).
    Stage,
    /// One screen in front of another: sending the picture to another display.
    Mirror,
    /// A circle half filled: the light or dark look.
    Contrast,
    /// A picture's corners: taking a screenshot.
    Capture,
    /// A tick: the one picked in a list.
    Check,
    /// Headphones over the ears.
    Headphones,
}

/// The most glyph masks kept: a panel draws a dozen glyphs at a size or two each, and a few
/// more sizes while one pops under the pointer.
const MASKS_KEPT: usize = 96;
/// The most Appearance glyph masks kept (preserves light/dark endpoints across theme toggles).
const APPEARANCE_MASKS_KEPT: usize = 64;

/// A glyph's mask, shared with whoever is drawing it.
type Mask = Rc<[u8]>;
/// The masks drawn so far, by glyph and size.
type Masks = HashMap<(PanelGlyph, u32), Mask>;
/// Appearance masks drawn so far, keyed by `(side, night.to_bits())`.
type AppearanceMasks = HashMap<(u32, u32), Mask>;

thread_local! {
    /// The masks already drawn on this thread. A panel in motion redraws itself whole every
    /// frame, and working a glyph out again is a distance per pixel (the sun, eight rays of it).
    static MASKS: RefCell<Masks> = RefCell::new(HashMap::new());
    /// Appearance masks already drawn on this thread so both light (`0.0`) and dark (`1.0`)
    /// endpoints stay cached across theme toggles instead of re-running 8x `sin_cos()` per pixel.
    static APPEARANCE: RefCell<AppearanceMasks> = RefCell::new(HashMap::new());
}

/// `kind` among the Cupertino icons, which every panel draws; `None` where the set has none like it
/// and Mako's own is drawn.
fn symbol(kind: PanelGlyph) -> Option<char> {
    use mako_ui::cupertino as set;
    Some(match kind {
        PanelGlyph::Wifi => set::WIFI,
        PanelGlyph::Bluetooth => set::BLUETOOTH,
        PanelGlyph::Moon => set::MOON_FILL,
        PanelGlyph::BellSlash => set::BELL_SLASH_FILL,
        PanelGlyph::Sun => set::SUN_MAX_FILL,
        PanelGlyph::Speaker => set::SPEAKER_2_FILL,
        PanelGlyph::SpeakerMuted => set::SPEAKER_SLASH_FILL,
        PanelGlyph::Play => set::PLAY_FILL,
        PanelGlyph::Pause => set::PAUSE_FILL,
        PanelGlyph::Forward => set::FORWARD_FILL,
        PanelGlyph::Backward => set::BACKWARD_FILL,
        PanelGlyph::Note => set::MUSIC_NOTE,
        PanelGlyph::Power => set::POWER,
        PanelGlyph::Lock => set::LOCK_FILL,
        PanelGlyph::Restart => set::ARROW_CLOCKWISE,
        PanelGlyph::Person => set::PERSON_FILL,
        PanelGlyph::ChevronLeft => set::CHEVRON_LEFT,
        PanelGlyph::ChevronRight => set::CHEVRON_RIGHT,
        PanelGlyph::Stopwatch => set::STOPWATCH,
        PanelGlyph::Calendar => set::CALENDAR,
        PanelGlyph::Sliders => set::SLIDER_HORIZONTAL_3,
        PanelGlyph::Stage => set::RECTANGLE_STACK,
        PanelGlyph::Mirror => set::RECTANGLE_ON_RECTANGLE,
        PanelGlyph::Capture => set::CAMERA_VIEWFINDER,
        PanelGlyph::Headphones => set::HEADPHONES,
        PanelGlyph::Output
        | PanelGlyph::Ethernet
        | PanelGlyph::Leave
        | PanelGlyph::Nearby
        | PanelGlyph::Contrast
        | PanelGlyph::Check => return None,
    })
}

thread_local! {
    /// The Cupertino masks already drawn on this thread, by icon and size.
    static SYMBOLS: RefCell<HashMap<(char, u32), Mask>> = RefCell::new(HashMap::new());
}

/// The mask of one of the Cupertino icons, `side` pixels square.
pub(crate) fn symbol_mask(icon: char, side: u32) -> Mask {
    SYMBOLS.with(|masks| {
        let mut masks = masks.borrow_mut();
        if masks.len() >= MASKS_KEPT && !masks.contains_key(&(icon, side)) {
            masks.clear();
        }
        let drawn = || mako_ui::cupertino::mask_at(icon, side, side as f32).into();
        masks.entry((icon, side)).or_insert_with(drawn).clone()
    })
}

/// `kind` as every panel has it: from the Cupertino icons, where they have it.
pub(crate) fn mask(kind: PanelGlyph, side: u32) -> Mask {
    symbol(kind).map_or_else(|| own_mask(kind, side), |icon| symbol_mask(icon, side.clamp(6, 128)))
}

/// Mako's own drawing of `kind`, as Control Center has it: a white alpha mask (`side * side`,
/// `0..=255`), `side` physical pixels square.
pub(crate) fn own_mask(kind: PanelGlyph, side: u32) -> Mask {
    MASKS.with(|masks| {
        if let Some(mask) = masks.borrow().get(&(kind, side)) {
            return mask.clone();
        }
        let mask: Mask = rasterize(side, |x, y, stroke| distance(kind, x, y, stroke)).into();
        let mut masks = masks.borrow_mut();
        if masks.len() >= MASKS_KEPT {
            masks.clear();
        }
        masks.insert((kind, side), mask.clone());
        mask
    })
}

/// Control Center's Appearance glyph as `mask` draws it, between its looks: `night` 0 is the
/// sun (light) and 1 the crescent moon (dark). It is a spring in motion, so it may overshoot a
/// little.
pub(crate) fn appearance_mask(side: u32, night: f32) -> Mask {
    let side = side.clamp(6, 128);
    // Normalize `-0.0` to `+0.0` so the sun endpoint always hits the same cache entry.
    let key = (side, if night == 0.0 { 0.0f32.to_bits() } else { night.to_bits() });
    APPEARANCE.with(|cache| {
        if let Some(mask) = cache.borrow().get(&key) {
            return mask.clone();
        }
        let mask: Mask = rasterize(side, |x, y, stroke| appearance(x, y, stroke, night)).into();
        let mut cache = cache.borrow_mut();
        if cache.len() >= APPEARANCE_MASKS_KEPT {
            cache.clear();
        }
        cache.insert(key, mask.clone());
        mask
    })
}

/// A mask `side` pixels square of the shape `distance` (signed, from `x`, `y` in `-1..1` and
/// the stroke width) gives.
fn rasterize(side: u32, distance: impl Fn(f32, f32, f32) -> f32) -> Vec<u8> {
    let side = side.clamp(6, 128);
    let half = side as f32 * 0.5;
    // About 1.4 px of stroke at 16 px, in the glyph's -1..1 units.
    let stroke = (side as f32 * 0.085).clamp(1.0, 2.6) / half;
    let mut out = vec![0u8; (side * side) as usize];
    for y in 0..side as usize {
        let ny = (y as f32 + 0.5) / half - 1.0;
        for x in 0..side as usize {
            let nx = (x as f32 + 0.5) / half - 1.0;
            let coverage = (0.5 - distance(nx, ny, stroke) * half).clamp(0.0, 1.0);
            out[y * side as usize + x] = (coverage * 255.0 + 0.5) as u8;
        }
    }
    out
}

/// Signed distance to `kind` at `(x, y)`, both in `-1..1` with `y` pointing down.
fn distance(kind: PanelGlyph, x: f32, y: f32, stroke: f32) -> f32 {
    match kind {
        PanelGlyph::Wifi => {
            let dy = y - 0.53;
            let arc =
                |radius: f32| ring(x, dy, radius, stroke * 0.62).max((dy + x.abs() * 0.95) * 0.7);
            arc(0.36)
                .min(arc(0.64))
                .min(arc(0.92))
                .min(circle(x, y - 0.46, 0.11))
        }
        PanelGlyph::Bluetooth => {
            segment(x, y, 0.0, -0.66, 0.0, 0.66)
                .min(segment(x, y, 0.0, -0.66, 0.40, -0.32))
                .min(segment(x, y, 0.40, -0.32, -0.38, 0.28))
                .min(segment(x, y, 0.0, 0.66, 0.40, 0.32))
                .min(segment(x, y, 0.40, 0.32, -0.38, -0.28))
                - stroke * 0.62
        }
        PanelGlyph::BellSlash => bell(x, y, stroke, 1.0),
        PanelGlyph::Moon => circle(x + 0.04, y, 0.66).max(-circle(x - 0.36, y + 0.32, 0.56)),
        PanelGlyph::Sun => {
            // A solid body with short rays clear of it, so it reads as a sun even at 15 px.
            let mut sun = circle(x, y, 0.36);
            for ray in 0..8 {
                let angle = ray as f32 * std::f32::consts::FRAC_PI_4;
                let (s, c) = angle.sin_cos();
                sun =
                    sun.min(segment(x, y, c * 0.60, s * 0.60, c * 0.82, s * 0.82) - stroke * 0.62);
            }
            sun
        }
        PanelGlyph::Speaker => speaker(x, y).min(waves(x, y, stroke)),
        PanelGlyph::SpeakerMuted => {
            let cross = segment(x, y, 0.22, -0.26, 0.66, 0.26)
                .min(segment(x, y, 0.22, 0.26, 0.66, -0.26))
                - stroke * 0.6;
            speaker(x, y).min(cross)
        }
        PanelGlyph::Play => polygon(x, y, &[(-0.42, -0.66), (0.66, 0.0), (-0.42, 0.66)]) - 0.06,
        PanelGlyph::Pause => rounded_box(x + 0.32, y, 0.17, 0.62, 0.06).min(rounded_box(
            x - 0.32,
            y,
            0.17,
            0.62,
            0.06,
        )),
        PanelGlyph::Forward => {
            let a = polygon(x, y, &[(-0.84, -0.52), (-0.02, 0.0), (-0.84, 0.52)]);
            let b = polygon(x, y, &[(0.0, -0.52), (0.82, 0.0), (0.0, 0.52)]);
            a.min(b) - 0.04
        }
        PanelGlyph::Backward => distance(PanelGlyph::Forward, -x, y, stroke),
        PanelGlyph::Note => {
            let head = (((x + 0.30) / 0.30).powi(2) + ((y - 0.46) / 0.22).powi(2)).sqrt() - 1.0;
            let head = head * 0.22;
            let stem = segment(x, y, -0.03, 0.44, -0.03, -0.66) - stroke * 0.62;
            let flag = segment(x, y, -0.03, -0.66, 0.48, -0.40) - stroke * 0.72;
            head.min(stem).min(flag)
        }
        PanelGlyph::Ethernet => {
            let lines = segment(x, y, 0.0, -0.30, 0.0, 0.02)
                .min(segment(x, y, -0.56, 0.02, 0.56, 0.02))
                .min(segment(x, y, -0.56, 0.02, -0.56, 0.32))
                .min(segment(x, y, 0.56, 0.02, 0.56, 0.32))
                - stroke * 0.62;
            let boxes = rounded_box(x, y + 0.52, 0.28, 0.22, 0.07)
                .min(rounded_box(x + 0.56, y - 0.54, 0.26, 0.22, 0.07))
                .min(rounded_box(x - 0.56, y - 0.54, 0.26, 0.22, 0.07));
            lines.min(boxes)
        }
        PanelGlyph::Power => ring(x, y - 0.06, 0.62, stroke * 0.66)
            // Open at the top, around its stroke.
            .max(-segment(x, y, 0.0, -0.30, 0.0, -1.0) + 0.24)
            .min(segment(x, y, 0.0, -0.76, 0.0, -0.10) - stroke * 0.66),
        PanelGlyph::Lock => rounded_box(x, y - 0.30, 0.52, 0.42, 0.14).min(
            ring(x, y + 0.20, 0.32, stroke * 0.62)
                .max(y + 0.10)
                .min(segment(x, y, -0.32, -0.20, -0.32, 0.0) - stroke * 0.62)
                .min(segment(x, y, 0.32, -0.20, 0.32, 0.0) - stroke * 0.62),
        ),
        // A turn clockwise, open at the upper right where its arrowhead comes round.
        PanelGlyph::Restart => ring(x, y - 0.06, 0.58, stroke * 0.66)
            .max((x - 0.04).min(-y - 0.14))
            .min(polygon(x, y, &[(0.02, -0.90), (0.50, -0.54), (0.02, -0.18)]) - 0.03),
        PanelGlyph::Person => (x.hypot(y + 0.36) - 0.34).min(rounded_box(x, y - 0.48, 0.62, 0.28, 0.28)),
        PanelGlyph::Leave => {
            let frame = rounded_box(x + 0.22, y, 0.50, 0.68, 0.16).abs() - stroke * 0.62;
            // Open on the right, where the arrow goes through.
            let door = frame.max(-rounded_box(x - 0.40, y, 0.36, 0.36, 0.0));
            let arrow = segment(x, y, -0.16, 0.0, 0.82, 0.0)
                .min(segment(x, y, 0.54, -0.28, 0.82, 0.0))
                .min(segment(x, y, 0.54, 0.28, 0.82, 0.0));
            door.min(arrow - stroke * 0.62)
        }
        PanelGlyph::ChevronLeft => segment(x, y, 0.22, -0.52, -0.28, 0.0)
            .min(segment(x, y, -0.28, 0.0, 0.22, 0.52))
            - stroke * 0.70,
        PanelGlyph::ChevronRight => segment(x, y, -0.22, -0.52, 0.28, 0.0)
            .min(segment(x, y, 0.28, 0.0, -0.22, 0.52))
            - stroke * 0.70,
        PanelGlyph::Stopwatch => ring(x, y - 0.14, 0.60, stroke * 0.66)
            .min(segment(x, y, 0.0, 0.14, 0.22, -0.12) - stroke * 0.62)
            .min(rounded_box(x, y + 0.74, 0.20, 0.09, 0.05))
            .min(segment(x, y, 0.50, -0.46, 0.60, -0.56) - stroke * 0.62),
        PanelGlyph::Calendar => {
            let page = rounded_box(x, y - 0.06, 0.68, 0.64, 0.18);
            let inside = rounded_box(x, y - 0.22, 0.68 - stroke * 1.5, 0.44 - stroke, 0.08);
            let dots = circle((x.abs() - 0.28).abs(), (y - 0.22).abs() - 0.15, 0.085);
            let rings = segment(x.abs(), y, 0.34, -0.82, 0.34, -0.62) - stroke * 0.62;
            page.max(-inside).min(dots).min(rings)
        }
        PanelGlyph::Sliders => {
            let row = |cy: f32, knob: f32| {
                let line = segment(x, y, -0.72, cy, 0.72, cy) - stroke * 0.55;
                line.max(-circle(x - knob, y - cy, 0.26)).min(circle(x - knob, y - cy, 0.19))
            };
            row(-0.48, 0.30).min(row(0.0, -0.30)).min(row(0.48, 0.14))
        }
        PanelGlyph::Output => {
            // Two rings open at the bottom, a dot at their center, and a triangle under them.
            let cy = -0.10;
            let open = |radius: f32| ring(x, y - cy, radius, stroke * 0.62).max(y - cy - 0.22);
            let triangle = polygon(x, y, &[(-0.44, 0.82), (0.44, 0.82), (0.0, 0.24)]) - 0.02;
            open(0.34)
                .min(open(0.66))
                .min(circle(x, y - cy, 0.11))
                .min(triangle)
        }
        PanelGlyph::Nearby => {
            // A dot, and three bold arcs round it, open below with round ends.
            let y = y + 0.05;
            open_arc(x, y, 0.34, 0.068, 0.70)
                .min(open_arc(x, y, 0.56, 0.068, 0.70))
                .min(open_arc(x, y, 0.78, 0.068, 0.70))
                .min(circle(x, y, 0.135))
        }
        PanelGlyph::Stage => {
            let large = rounded_box(x - 0.22, y, 0.56, 0.50, 0.12).abs() - stroke * 0.62;
            let small = |cy: f32| rounded_box(x + 0.72, y - cy, 0.13, 0.12, 0.04);
            large.min(small(-0.36)).min(small(0.0)).min(small(0.36))
        }
        PanelGlyph::Mirror => {
            let back = rounded_box(x + 0.14, y + 0.14, 0.62, 0.46, 0.12).abs() - stroke * 0.62;
            let front_box = rounded_box(x - 0.16, y - 0.18, 0.62, 0.46, 0.12);
            // The one behind is hidden where the front one lies over it.
            back.max(-front_box).min(front_box.abs() - stroke * 0.62)
        }
        PanelGlyph::Contrast => {
            // A bold ring, and in it a disc's right half filled and a small disc's left half:
            // where the one is filled the other is not.
            let len = x.hypot(y);
            let rim = (len - 0.75).abs() - 0.11;
            let half = -x;
            let middle = len - 0.30;
            let either = half.min(middle).max(-half.max(middle));
            rim.min(either.max(len - 0.66))
        }
        PanelGlyph::Capture => {
            // Four corners of a frame, and a dot in the middle.
            let (ax, ay) = (x.abs(), y.abs());
            let corner = segment(ax, ay, 0.40, 0.66, 0.74, 0.66)
                .min(segment(ax, ay, 0.74, 0.30, 0.74, 0.66))
                - stroke * 0.62;
            corner.min(circle(x, y, 0.16))
        }
        PanelGlyph::Check => segment(x, y, -0.58, 0.02, -0.18, 0.44)
            .min(segment(x, y, -0.18, 0.44, 0.62, -0.50))
            - stroke * 0.78,
        PanelGlyph::Headphones => {
            let band = ring(x, y + 0.04, 0.66, stroke * 0.66).max(y + 0.04);
            let cup = |side: f32| rounded_box(x - side * 0.56, y - 0.30, 0.15, 0.30, 0.10);
            band.min(segment(x.abs(), y, 0.66, -0.04, 0.66, 0.20) - stroke * 0.66)
                .min(cup(1.0))
                .min(cup(-1.0))
        }
    }
}

/// An arc of `radius` (half `thick`), open below over `gap` radians either side of straight down,
/// with round ends.
fn open_arc(x: f32, y: f32, radius: f32, thick: f32, gap: f32) -> f32 {
    // From straight down, either way.
    let from_down = x.abs().atan2(y);
    if from_down > gap {
        return (x.hypot(y) - radius).abs() - thick;
    }
    let (s, c) = gap.sin_cos();
    (x.abs() - radius * s).hypot(y - radius * c) - thick
}

/// The Appearance glyph between its looks (see `appearance_mask`). Turning to night, the sun's
/// rays draw in and turn as its body swells, and a shadow slides over it from the upper right,
/// leaving the crescent moon.
fn appearance(x: f32, y: f32, stroke: f32, night: f32) -> f32 {
    let n = night.clamp(-0.15, 1.15);
    // The body: the sun's disc swelling into the moon's, eclipsed from the upper right.
    let away = 1.0 - n;
    let body = circle(x + 0.04 * n, y, (0.36 + 0.30 * n).max(0.2));
    // It starts just clear of the sun, so it bites as soon as the rays draw in.
    let shadow = circle(x - (0.36 + 0.55 * away), y + 0.32 + 0.50 * away, 0.56);
    let mut d = body.max(-shadow);
    // The rays, drawn in (shorter and thinner) over most of the turn, and turning an eighth;
    // only the last of them is cut away.
    let t = (n / 0.7).clamp(0.0, 1.0);
    let gone = t * t * (3.0 - 2.0 * t);
    if gone < 1.0 {
        let inner = 0.36 + 0.30 * n + 0.24;
        let outer = inner + 0.22 * (1.0 - gone);
        let width = stroke * 0.62 * (1.0 - gone) - 0.2 * gone.powi(6);
        for ray in 0..8 {
            let angle = (ray as f32 + n) * std::f32::consts::FRAC_PI_4;
            let (s, c) = angle.sin_cos();
            d = d.min(segment(x, y, c * inner, s * inner, c * outer, s * outer) - width);
        }
    }
    d
}

/// A bell, struck through as far as `slash` (`0..=1`) has got, with a gap along it.
pub(crate) fn bell(x: f32, y: f32, stroke: f32, slash: f32) -> f32 {
    let body = polygon(
        x,
        y,
        &[
            (-0.40, -0.20),
            (0.40, -0.20),
            (0.45, 0.16),
            (0.62, 0.38),
            (-0.62, 0.38),
            (-0.45, 0.16),
        ],
    ) - 0.05;
    let bell = body
        .min(circle(x, y + 0.20, 0.45))
        .min(circle(x, y + 0.68, 0.12))
        .min(circle(x, y - 0.52, 0.20).max(0.54 - y));
    if slash <= 0.01 {
        return bell;
    }
    let (from, far) = ((-0.70, -0.68), 1.40 * slash.min(1.0));
    let line = segment(x, y, from.0, from.1, from.0 + far, from.1 + far) - stroke * 0.62;
    bell.max(0.13 - line).min(line)
}

/// The speaker's box and cone, on the left half.
fn speaker(x: f32, y: f32) -> f32 {
    polygon(
        x,
        y,
        &[
            (-0.80, -0.22),
            (-0.46, -0.22),
            (-0.08, -0.60),
            (-0.08, 0.60),
            (-0.46, 0.22),
            (-0.80, 0.22),
        ],
    ) - 0.04
}

/// Two sound waves to the right of the speaker.
fn waves(x: f32, y: f32, stroke: f32) -> f32 {
    let arc = |radius: f32| {
        ring(x + 0.10, y, radius, stroke * 0.6).max((y.abs() * 0.9 - (x + 0.10)) * 0.7)
    };
    arc(0.36).min(arc(0.66))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [PanelGlyph; 31] = [
        PanelGlyph::Nearby,
        PanelGlyph::Stage,
        PanelGlyph::Mirror,
        PanelGlyph::Contrast,
        PanelGlyph::Capture,
        PanelGlyph::Check,
        PanelGlyph::Headphones,
        PanelGlyph::Wifi,
        PanelGlyph::Bluetooth,
        PanelGlyph::Moon,
        PanelGlyph::BellSlash,
        PanelGlyph::Sun,
        PanelGlyph::Speaker,
        PanelGlyph::SpeakerMuted,
        PanelGlyph::Play,
        PanelGlyph::Pause,
        PanelGlyph::Forward,
        PanelGlyph::Backward,
        PanelGlyph::Note,
        PanelGlyph::Output,
        PanelGlyph::Ethernet,
        PanelGlyph::Power,
        PanelGlyph::Lock,
        PanelGlyph::Restart,
        PanelGlyph::Person,
        PanelGlyph::Leave,
        PanelGlyph::ChevronLeft,
        PanelGlyph::ChevronRight,
        PanelGlyph::Stopwatch,
        PanelGlyph::Calendar,
        PanelGlyph::Sliders,
    ];

    #[test]
    fn a_kept_mask_is_the_one_drawn_afresh() {
        for glyph in ALL {
            for side in [15, 21, 24, 32] {
                let fresh = rasterize(side, |x, y, stroke| distance(glyph, x, y, stroke));
                let first = own_mask(glyph, side);
                let again = own_mask(glyph, side);
                assert!(first[..] == fresh[..], "{glyph:?} at {side}");
                assert!(
                    Rc::ptr_eq(&first, &again),
                    "{glyph:?} at {side} is drawn twice"
                );
            }
        }
        // More sizes than are kept: still each its own mask.
        for side in 6..=128 {
            let fresh = rasterize(side, |x, y, stroke| distance(PanelGlyph::Sun, x, y, stroke));
            assert!(
                own_mask(PanelGlyph::Sun, side)[..] == fresh[..],
                "sun at {side}"
            );
        }
        for night in [0.0, 1.0, 0.37, 1.04, 0.0] {
            let fresh = rasterize(24, |x, y, stroke| appearance(x, y, stroke, night));
            assert!(appearance_mask(24, night)[..] == fresh[..], "night {night}");
            assert!(Rc::ptr_eq(
                &appearance_mask(24, night),
                &appearance_mask(24, night)
            ));
        }
        assert!(appearance_mask(24, 0.0)[..] != appearance_mask(30, 0.0)[..]);
    }

    #[test]
    fn every_glyph_draws_a_visible_mark_inside_its_box() {
        for glyph in ALL {
            let m = own_mask(glyph, 24);
            let inked = m.iter().filter(|&&a| a > 128).count();
            assert!(inked > 12, "{glyph:?} is visually empty ({inked} px)");
            assert!(inked < 24 * 24 * 3 / 4, "{glyph:?} fills its whole box");
            // Nothing bleeds onto the outermost ring of pixels.
            for i in 0..24 {
                for (x, y) in [(i, 0), (i, 23), (0, i), (23, i)] {
                    assert!(m[y * 24 + x] < 200, "{glyph:?} touches its edge at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn the_appearance_glyph_lands_on_the_sun_and_the_moon() {
        for side in [16, 24, 48] {
            for (night, glyph) in [(0.0, PanelGlyph::Sun), (1.0, PanelGlyph::Moon)] {
                let morph = appearance_mask(side, night);
                let fixed = own_mask(glyph, side);
                let worst = morph
                    .iter()
                    .zip(fixed.iter())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(worst <= 2, "{glyph:?} at {side} px differs by {worst}");
            }
        }
    }

    #[test]
    fn the_appearance_glyph_turns_into_another_mark_inside_its_box() {
        // Every frame of the turn, overshoot included, stays a mark clear of the box's edge.
        for step in -3..=23 {
            let night = step as f32 / 20.0;
            let m = appearance_mask(24, night);
            let inked = m.iter().filter(|&&a| a > 128).count();
            assert!(inked > 12, "{night} is visually empty ({inked} px)");
            for i in 0..24 {
                for (x, y) in [(i, 0), (i, 23), (0, i), (23, i)] {
                    assert!(m[y * 24 + x] < 200, "{night} touches its edge at {x},{y}");
                }
            }
        }
        let (sun, moon) = (appearance_mask(24, 0.0), appearance_mask(24, 1.0));
        let differ = sun
            .iter()
            .zip(moon.iter())
            .filter(|(p, q)| p.abs_diff(**q) > 128)
            .count();
        assert!(differ > 20, "the sun and the moon look alike ({differ} px)");
    }

    #[test]
    fn the_appearance_glyph_morphs_without_a_jump() {
        // Halfway frames stay a mark, and a small step of the spring moves few pixels.
        for (from, to) in [(0.0f32, 1.0f32), (1.0, 0.0)] {
            let mut last = appearance_mask(32, from);
            for step in 1..=40 {
                let t = step as f32 / 40.0;
                let now = appearance_mask(32, from + (to - from) * t);
                assert!(
                    now.iter().filter(|&&a| a > 128).count() > 20,
                    "empty at {t}"
                );
                let moved = now
                    .iter()
                    .zip(last.iter())
                    .filter(|(p, q)| p.abs_diff(**q) > 128)
                    .count();
                assert!(moved < 60, "{from:?} to {to:?} jumps {moved} px at {t}");
                last = now;
            }
        }
    }

    /// The panels have the Cupertino icons where the set has them, each drawn once, and Mako's own
    /// where it does not.
    #[test]
    fn the_panels_have_the_cupertino_icons_where_the_set_has_them() {
        for glyph in ALL {
            let shown = mask(glyph, 20);
            assert!(shown.iter().filter(|&&a| a > 128).count() > 8, "{glyph:?}");
            assert_eq!(shown[..] == own_mask(glyph, 20)[..], symbol(glyph).is_none(), "{glyph:?}");
            assert!(Rc::ptr_eq(&shown, &mask(glyph, 20)), "{glyph:?} is drawn twice");
        }
    }

    #[test]
    fn a_polygon_is_negative_inside_and_positive_outside() {
        let square = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)];
        assert!(polygon(0.0, 0.0, &square) < 0.0);
        assert!((polygon(1.0, 0.0, &square) - 0.5).abs() < 1e-5);
    }

    #[test]
    fn backward_mirrors_forward() {
        let f = own_mask(PanelGlyph::Forward, 20);
        let b = own_mask(PanelGlyph::Backward, 20);
        for y in 0..20 {
            for x in 0..20 {
                assert_eq!(f[y * 20 + x], b[y * 20 + (19 - x)]);
            }
        }
    }

    #[test]
    fn appearance_mask_caches_both_endpoints_across_toggles() {
        let sun_a = appearance_mask(24, 0.0);
        let moon_a = appearance_mask(24, 1.0);
        let sun_b = appearance_mask(24, -0.0);
        assert!(Rc::ptr_eq(&sun_a, &sun_b), "light endpoint stays cached across toggles");
        assert!(!Rc::ptr_eq(&sun_a, &moon_a));
        let moon_b = appearance_mask(24, 1.0);
        assert!(Rc::ptr_eq(&moon_a, &moon_b), "dark endpoint stays cached across toggles");
    }
}

//! A tooltip's look: a small panel of Sonari's glass under the pointer, its words in 11 pt, wrapped.
//!
//! Sizes marked (e) are estimates by eye of macOS 26's: Apple publishes none, and they were not
//! measured on a Mac yet. The rest have a source beside them.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine, letter_curve};
use mako_ui::tokens::ThemeTokens;

use super::shaped::{self, Block};
use crate::comp_backdrop::PanelGlass;

/// `NSFont.toolTipsFont`'s size.
const FONT: f32 = 11.0;
/// From one line to the next (e).
const LINE: f32 = 14.0;
/// Between the words and the panel's sides, and its top and bottom (e).
const PAD_X: f32 = 7.0;
const PAD_Y: f32 = 4.0;
/// The panel's corners (e).
const CORNER: f32 = 7.0;
/// Words wider than this wrap: what GNUstep's rebuilding of AppKit does.
const MOST_WIDE: f32 = 300.0;
/// Lines past these are cut (e).
const MOST_LINES: usize = 20;
/// The panel's top below the pointer's tip: 19 to 20 pt in a report to Apple's developer forum.
const BELOW: f32 = 20.0;
/// Its bottom above the pointer's tip, where there is no room below (e).
const ABOVE: f32 = 6.0;
/// What it keeps from the sides of the room it has (e).
const MARGIN: f32 = 6.0;
/// Room around the panel in its layer, for its shadow.
const SHADOW: f32 = 14.0;

/// Where a tooltip is in the window: the layer with its shadow, and the panel in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    pub layer: RectF,
    pub panel: RectF,
    radius: f32,
}

impl Placed {
    /// The glass under it.
    pub(super) fn glass(&self) -> PanelGlass {
        super::super::glass::panel_glass(self.panel, self.layer, self.radius)
    }
}

/// The words set in lines.
enum Set {
    Lines(Vec<String>),
    Shaped(Block),
}

fn font_px(s: f32) -> f32 {
    (FONT * s).round()
}

/// Sets `words` in lines for a panel in `room`: with how wide and tall they are, in pixels.
fn set(text: &mut TextEngine, words: &str, room: RectF, s: f32) -> (Set, f32, f32) {
    let px = font_px(s);
    let most = (MOST_WIDE * s).min(room.width - (MARGIN + PAD_X) * 2.0 * s).max(px * 2.0);
    let line = (LINE * s).round();
    // No taller than half the room, so that it always fits above the pointer or below it.
    let fit = ((room.height * 0.5 - (BELOW + MARGIN + PAD_Y * 2.0) * s) / line).max(1.0) as usize;
    let count = fit.min(MOST_LINES);
    if shaped::is_needed(words)
        && let Some(block) = shaped::block(words, px, most, line * count as f32)
    {
        let (w, h) = (block.width as f32, block.height as f32);
        return (Set::Shaped(block), w, h);
    }
    let plain: String = words.chars().filter(|c| !shaped::is_direction_mark(*c)).collect();
    let drawn: Vec<String> = plain
        .lines()
        .map(|l| if l.trim().is_empty() { String::new() } else { text.without_missing(l, FontFace::Regular) })
        .collect();
    let lines = super::super::dialog::wrap(&drawn.join("\n"), most, count, &mut |t| text.measure_width(t, FontFace::Regular, px));
    let wide = lines.iter().map(|l| text.measure_width(l, FontFace::Regular, px)).fold(0.0f32, f32::max).ceil();
    let tall = line * lines.len().max(1) as f32;
    (Set::Lines(lines), wide, tall)
}

/// Where a panel of `size` goes for a pointer at `pointer`: under it, its left side at the
/// pointer's, moved left as far as it has to, and over the pointer where there is no room below.
/// Always inside `room`.
fn place(size: (f32, f32), pointer: (f32, f32), room: RectF, s: f32) -> RectF {
    let margin = (MARGIN * s).round();
    let (w, h) = size;
    let x = pointer.0.min(room.right() - margin - w).max(room.x + margin);
    let below = pointer.1 + BELOW * s;
    let y = if below + h <= room.bottom() - margin { below } else { pointer.1 - ABOVE * s - h };
    let y = y.min(room.bottom() - margin - h).max(room.y + margin);
    RectF::new(x.round(), y.round(), w, h)
}

/// Draws the tooltip that says `words` for a pointer at `pointer`, inside `room` (both in the
/// window's pixels), into `pixels`.
pub(super) fn draw(
    text: &mut TextEngine,
    words: &str,
    pointer: (f32, f32),
    room: RectF,
    palette: &ThemeTokens,
    s: f32,
    pixels: &mut Vec<u32>,
) -> Placed {
    let (set, wide, tall) = set(text, words, room, s);
    let (pad_x, pad_y, shadow) = ((PAD_X * s).round(), (PAD_Y * s).round(), (SHADOW * s).round());
    let panel = place((wide + pad_x * 2.0, tall + pad_y * 2.0), pointer, room, s);
    let layer = RectF::new(panel.x - shadow, panel.y - shadow, panel.width + shadow * 2.0, panel.height + shadow * 2.0);
    let radius = (CORNER * s).round();
    let (w, h) = (layer.width as usize, layer.height as usize);
    pixels.clear();
    pixels.resize(w * h, 0);
    let mut canvas = Canvas::new(pixels, w, h);
    let own = RectF::new(shadow, shadow, panel.width, panel.height);
    let ink = palette.primary;
    match set {
        Set::Lines(lines) => {
            let line = (LINE * s).round();
            for (n, words) in lines.iter().enumerate() {
                // A little wider than the words, or the last letter of a full line is cut.
                let at = RectF::new(own.x + pad_x, own.y + pad_y + line * n as f32, wide + 4.0 * s, line);
                text.draw_text_in_rect(&mut canvas, words, at, FontFace::Regular, font_px(s), ink);
            }
        }
        Set::Shaped(block) => {
            let (left, top) = ((own.x + pad_x) as i32, (own.y + pad_y) as i32);
            let curve = letter_curve(ink);
            for (at, cover) in block.cover.iter().enumerate().filter(|(_, c)| **c > 0) {
                let (x, y) = ((at % block.width) as i32, (at / block.width) as i32);
                let cover = curve.map_or(*cover, |curve| curve[usize::from(*cover)]);
                let much = f32::from(cover) / 255.0 * (ink >> 24) as f32 / 255.0;
                canvas.blend_pixel(left + x, top + y, mako_ui::color::straight_to_premul(with_alpha(ink, much)));
            }
        }
    }
    Placed { layer, panel, radius }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: RectF = RectF { x: 0.0, y: 0.0, width: 1200.0, height: 800.0 };

    fn inside(r: RectF, room: RectF) -> bool {
        r.x >= room.x && r.y >= room.y && r.right() <= room.right() && r.bottom() <= room.bottom()
    }

    #[test]
    fn it_hangs_under_the_pointer_and_turns_at_the_edges() {
        for s in [1.0f32, 1.5, 2.0] {
            let size = (100.0 * s, 22.0 * s);
            let at = place(size, (300.0, 200.0), ROOM, s);
            assert_eq!((at.x, at.y), (300.0, 200.0 + 20.0 * s));
            let right = place(size, (1190.0, 200.0), ROOM, s);
            assert_eq!(right.right(), 1200.0 - 6.0 * s);
            let low = place(size, (300.0, 795.0), ROOM, s);
            assert_eq!(low.bottom(), 795.0 - 6.0 * s, "over the pointer, not under the mouse");
            for corner in [(0.0, 0.0), (1200.0, 0.0), (0.0, 800.0), (1200.0, 800.0)] {
                assert!(inside(place(size, corner, ROOM, s), ROOM), "{corner:?}");
            }
        }
    }

    #[test]
    fn a_window_partly_off_the_monitor_keeps_it_where_it_is_seen() {
        // The window's left 400 pixels are past the monitor's side.
        let room = RectF::new(400.0, 0.0, 800.0, 500.0);
        assert!(inside(place((200.0, 22.0), (401.0, 490.0), room, 1.0), room));
    }

    #[test]
    fn long_words_wrap_and_their_own_lines_are_kept() {
        let mut text = TextEngine::default();
        let mut lines = |words: &str| match set(&mut text, words, ROOM, 1.0) {
            (Set::Lines(lines), wide, tall) => (lines, wide, tall),
            _ => panic!("the interface's own text sets these"),
        };
        let (one, wide, tall) = lines("Save");
        assert_eq!((one.len(), tall), (1, LINE));
        assert!(wide > 0.0 && wide < 60.0);
        let (kept, ..) = lines("First line\nSecond line\n\nFourth line");
        assert_eq!(kept, ["First line", "Second line", "", "Fourth line"]);
        let long = "a tooltip that goes on and on ".repeat(12);
        let (many, wide, tall) = lines(&long);
        assert!(many.len() > 2 && wide <= MOST_WIDE && tall == LINE * many.len() as f32);
        let (cut, wide, _) = lines(&"NoSpacesAtAll".repeat(20));
        assert!(cut.len() > 1 && wide <= MOST_WIDE, "a word longer than a line is cut across lines");
        let (most, ..) = lines(&"word\n".repeat(200));
        assert_eq!(most.len(), MOST_LINES);
        assert!(most.last().unwrap().ends_with('…'));
    }

    #[test]
    fn a_small_window_gets_a_small_tooltip() {
        let mut text = TextEngine::default();
        let palette = ThemeTokens::new(false);
        let long = "a tooltip that goes on and on ".repeat(30);
        for room in [RectF::new(0.0, 0.0, 320.0, 200.0), RectF::new(0.0, 0.0, 160.0, 120.0)] {
            for y in [0.0, room.height * 0.5, room.height] {
                let mut pixels = Vec::new();
                let placed = draw(&mut text, &long, (room.width * 0.5, y), room, &palette, 1.0, &mut pixels);
                assert!(inside(placed.panel, room), "{room:?} {:?}", placed.panel);
                assert_eq!(pixels.len(), (placed.layer.width * placed.layer.height) as usize);
            }
        }
    }

    #[test]
    fn it_reads_in_light_and_dark() {
        let mut text = TextEngine::default();
        for (dark, words) in [(false, "Save"), (true, "Save"), (false, "שלום"), (true, "שלום")] {
            let palette = ThemeTokens::new(dark);
            let mut pixels = Vec::new();
            let placed = draw(&mut text, words, (300.0, 200.0), ROOM, &palette, 2.0, &mut pixels);
            // Only the words: the glass they are on is the layer's.
            assert_eq!(pixels[0], 0, "nothing round the panel");
            let full = pixels.iter().copied().max_by_key(|p| p >> 24).unwrap();
            assert!(full >> 24 > 200, "dark {dark}: {words} is as faint as {}", full >> 24);
            assert_eq!(full & 0xFF > 128, dark, "light words on dark glass, and dark ones on light");
            let inked = pixels.iter().enumerate().filter(|(_, p)| **p >> 24 > 0);
            let (own, row) = (28.0, placed.layer.width as usize);
            let on = RectF::new(own, own, placed.panel.width, placed.panel.height);
            for (at, _) in inked {
                assert!(on.contains((at % row) as f32 + 0.5, (at / row) as f32 + 0.5), "on the panel");
            }
        }
    }

    /// Pictures of it for the eye, over a page. Run by hand with `MAKO_SETTINGS_SNAPSHOT_DIR` set.
    #[test]
    #[ignore = "writes pictures"]
    fn sonari_tooltip_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let mut text = TextEngine::from_system_fonts(&shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource));
        let words = [
            ("Show the previous page", (24.0, 14.0)),
            ("Configurações e privacidade", (220.0, 14.0)),
            ("First line\nSecond line\n\nFourth line, after an empty one", (24.0, 66.0)),
            ("שלום עולם, זהו טקסט ארוך מימין לשמאל (עם 3 מספרים)", (220.0, 66.0)),
            ("日本語のツールチップ", (220.0, 112.0)),
            ("This is a very long tooltip that goes on and on, so that the box has to wrap it over several lines or else run off the side of the screen; it even has aVeryLongWordWithoutAnySpacesInItThatCannotBeBrokenAtASpaceBecauseThereIsNoneInIt.", (24.0, 158.0)),
        ];
        for (dark, s) in [(false, 1.0f32), (true, 1.0), (false, 1.5), (true, 1.5), (false, 2.0), (true, 2.0)] {
            let (w, h) = ((560.0 * s) as usize, (290.0 * s) as usize);
            let palette = ThemeTokens::new(dark);
            let ground = if dark { 0xFF_1E1E20u32 } else { 0xFF_FFFFFF };
            let mut px = vec![ground; w * h];
            let mut canvas = Canvas::new(&mut px, w, h);
            let grey = if dark { 0xFF_8A8A90 } else { 0xFF_77777C };
            for n in 0..17 {
                let line = RectF::new(10.0 * s, (6.0 + 17.0 * n as f32) * s, 540.0 * s, 17.0 * s);
                text.draw_text_in_rect(&mut canvas, &"The page behind goes on as it was. ".repeat(4), line, FontFace::Regular, (12.0 * s).round(), grey);
            }
            let room = RectF::new(0.0, 0.0, w as f32, h as f32 * 2.0);
            let mut over = Vec::new();
            for (words, at) in words {
                let mut pixels = Vec::new();
                let placed = draw(&mut text, words, (at.0 * s, at.1 * s), room, &palette, s, &mut pixels);
                over.push((pixels, placed));
            }
            let whole = RectF::new(0.0, 0.0, w as f32, h as f32);
            for (pixels, placed) in over {
                let on = super::super::super::glass_layer::set_in(&pixels, placed.layer, (w, h));
                let glass = super::super::super::glass::panel_glass(placed.panel, whole, placed.radius);
                let rgb = super::super::super::glass_layer::picture_over(&px, &on, (w, h), glass, dark, s);
                px = rgb.chunks(3).map(|c| 0xFF00_0000 | u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])).collect();
            }
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let file = format!("tooltip-{}-{}.png", if dark { "dark" } else { "light" }, (s * 100.0) as i32);
            std::fs::write(dir.join(file), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}

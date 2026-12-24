//! Words whose letters join, stack or run from right to left (Arabic, Hebrew, Hindi, Thai…), drawn
//! by Windows: the interface's own text sets one letter after another from the left, which is no
//! writing at all in these.

use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET,
    DEFAULT_PITCH, DIB_RGB_COLORS, DRAW_TEXT_FORMAT, DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_RIGHT, DT_RTLREADING, DT_WORDBREAK, DeleteDC,
    DeleteObject, DrawTextW, GdiFlush, OUT_TT_PRECIS, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
};
use windows::core::w;

/// Drawn this many times larger and brought down, so that the letters keep their own shapes and
/// places instead of the pixels'.
const FINE: usize = 4;

/// How much of each pixel of a block the words cover.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Block {
    pub cover: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

/// Whether `ch` runs from right to left.
fn from_right(ch: char) -> bool {
    matches!(u32::from(ch), 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x1_0800..=0x1_0FFF | 0x1_E800..=0x1_EFFF)
}

/// Marks that only say which way the words run: never drawn.
pub(super) fn is_direction_mark(ch: char) -> bool {
    matches!(u32::from(ch), 0x061C | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2069 | 0xFEFF)
}

/// Whether `text` has letters the interface's own text cannot set.
pub(super) fn is_needed(text: &str) -> bool {
    text.chars().any(|ch| from_right(ch) || matches!(u32::from(ch), 0x0300..=0x036F | 0x0900..=0x109F | 0x1780..=0x18AF | 0x1A00..=0x1AAF | 0xA840..=0xABFF))
}

/// Whether `text` reads from right to left: as its first letter does.
pub(super) fn reads_from_right(text: &str) -> bool {
    text.chars().find(|ch| ch.is_alphabetic()).is_some_and(from_right)
}

/// `text` in letters `px` tall, broken into lines no wider than `most` and cut below `tall`.
pub(super) fn block(text: &str, px: f32, most: f32, tall: f32) -> Option<Block> {
    let mut units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() || !(4.0..=200.0).contains(&px) || most < px || tall < px {
        return None;
    }
    let mut way = DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;
    if reads_from_right(text) {
        way |= DT_RTLREADING | DT_RIGHT;
    }
    // SAFETY: Everything is made here, used by this thread alone, and let go of before it returns:
    // the context first, as what is in use in one is not let go of.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() {
            return None;
        }
        let font = CreateFontW(
            -(px * FINE as f32).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_TT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            u32::from(DEFAULT_PITCH.0),
            w!("Segoe UI"),
        );
        SelectObject(dc, font.into());
        let mut room = RECT { right: (most * FINE as f32) as i32, ..Default::default() };
        DrawTextW(dc, &mut units, &mut room, DRAW_TEXT_FORMAT(way.0 | DT_CALCRECT.0));
        let width = (room.right.max(0) as usize).div_ceil(FINE);
        let height = (room.bottom.max(0) as usize).div_ceil(FINE).min(tall as usize);
        let made = (width > 0 && height > 0)
            .then(|| {
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: (width * FINE) as i32,
                        biHeight: -((height * FINE) as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut bits = std::ptr::null_mut();
                let picture = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
                let mut cover = Vec::new();
                if !bits.is_null() {
                    SelectObject(dc, picture.into());
                    SetBkMode(dc, TRANSPARENT);
                    SetTextColor(dc, COLORREF(0x00FF_FFFF));
                    room = RECT { left: 0, top: 0, right: (width * FINE) as i32, bottom: (height * FINE) as i32 };
                    DrawTextW(dc, &mut units, &mut room, way);
                    let _ = GdiFlush();
                    let fine = std::slice::from_raw_parts(bits.cast::<u32>(), width * height * FINE * FINE);
                    cover = brought_down(fine, width, height);
                }
                Some((picture, cover))
            })
            .flatten();
        let _ = DeleteDC(dc);
        let _ = DeleteObject(font.into());
        let (picture, cover) = made?;
        let _ = DeleteObject(picture.into());
        (!cover.is_empty()).then_some(Block { cover, width, height })
    }
}

/// How much of each pixel the finer ones cover, a little firmer, as the interface's own text is.
fn brought_down(fine: &[u32], width: usize, height: usize) -> Vec<u8> {
    let row = width * FINE;
    (0..width * height)
        .map(|at| {
            let (x, y) = (at % width * FINE, at / width * FINE);
            let sum: u32 = (y..y + FINE).flat_map(|y| &fine[y * row + x..y * row + x + FINE]).map(|p| p >> 8 & 0xFF).sum();
            let cover = sum as f32 / (255 * FINE * FINE) as f32;
            (cover.powf(0.86) * 255.0).round() as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEBREW: &str = "שלום עולם, זהו טקסט ארוך מימין לשמאל (עם 3 מספרים)";

    #[test]
    fn letters_that_join_or_run_backwards_are_windows_to_draw() {
        assert!(is_needed(HEBREW) && is_needed("مرحبا") && is_needed("नमस्ते") && is_needed("สวัสดี") && is_needed("e\u{301}"));
        assert!(!is_needed("Configurações, 日本語, Привет, 한국어 ✓"));
        assert!(reads_from_right(HEBREW) && reads_from_right("(3) שלום Sonari"));
        assert!(!reads_from_right("Sonari שלום") && !reads_from_right("123"));
    }

    #[test]
    fn a_block_keeps_to_its_width_and_height() {
        let one = block(HEBREW, 11.0, 600.0, 400.0).expect("Windows draws it");
        let narrow = block(HEBREW, 11.0, 90.0, 400.0).expect("Windows draws it");
        assert!(narrow.width <= 90 && narrow.height >= one.height * 2, "{}x{}", narrow.width, narrow.height);
        assert!(one.cover.iter().any(|c| *c > 128));
        assert_eq!(block(HEBREW, 11.0, 90.0, 20.0).map(|b| b.height), Some(20));
        assert_eq!(block("", 11.0, 90.0, 20.0), None);
        assert_eq!(block(HEBREW, 11.0, 2.0, 20.0), None);
    }

    #[test]
    fn from_the_right_the_lines_end_on_the_right() {
        // Two lines, the second one short: its letters are on the right half.
        let b = block("שלום עולם טוב מאוד\nכן", 11.0, 400.0, 400.0).expect("Windows draws it");
        let below = b.height / 2..b.height;
        let half = |left: bool| -> u32 {
            below.clone().flat_map(|y| (0..b.width).map(move |x| (x, y))).filter(|(x, _)| (*x < b.width / 2) == left).map(|(x, y)| u32::from(b.cover[y * b.width + x])).sum()
        };
        assert!(half(false) > 0 && half(true) == 0);
    }
}

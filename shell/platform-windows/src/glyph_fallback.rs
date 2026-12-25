//! Characters the interface's own font has no drawing of: Japanese, Korean, Chinese, symbols. Each
//! is drawn by Windows with the font it has for them, when it is first met. Loading those fonts
//! whole, as the interface's is, would take a hundred times the room.

use std::cell::RefCell;
use std::collections::HashMap;

use shell_core::text_clusters;
use shell_ports::{FallbackGlyph, FallbackPixels, GlyphFallback};
use windows::Win32::Graphics::Gdi::{
    ANTIALIASED_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateFontW, DEFAULT_CHARSET,
    DEFAULT_PITCH, DeleteDC, DeleteObject, FIXED, GDI_ERROR, GET_GLYPH_OUTLINE_FORMAT, GGI_MARK_NONEXISTING_GLYPHS,
    GGO_GLYPH_INDEX, GGO_GRAY8_BITMAP, GLYPHMETRICS, GetGlyphIndicesW, GetGlyphOutlineW,
    GetTextFaceW, HDC, HFONT, MAT2, OUT_TT_PRECIS, SelectObject,
};
use windows::core::{PCWSTR, w};

use crate::emoji::inline::{self, is_country_flag_cluster};

/// Windows' fonts for what is not Latin, Greek or Cyrillic, the first that has it. Japanese comes
/// before Chinese: where they share a character, what has kana beside it is Japanese.
const FACES: [PCWSTR; 9] = [
    w!("Segoe UI"),
    w!("Yu Gothic UI"),
    w!("Malgun Gothic"),
    w!("Microsoft YaHei UI"),
    w!("Microsoft JhengHei UI"),
    w!("Leelawadee UI"),
    w!("Segoe UI Symbol"),
    w!("Segoe UI Historic"),
    w!("Gadugi"),
];
/// How large a font is when only asked what it has.
const ASKED_AT: i32 = 20;

pub(crate) struct SystemGlyphs {
    dc: HDC,
    /// By face, weight and size. None for a face this Windows does not have.
    fonts: RefCell<HashMap<(usize, bool, i32), Option<HFONT>>>,
    /// Which face has it.
    faces: RefCell<HashMap<char, Option<usize>>>,
    /// Cached emoji-cluster availability queries so repeated `has_cluster` checks stay O(1).
    emoji_has: RefCell<HashMap<String, bool>>,
}

// SAFETY: The device context and its fonts belong to this alone, and it is used by one thread at a
// time: none of it is tied to the thread that made it.
unsafe impl Send for SystemGlyphs {}

impl SystemGlyphs {
    pub fn new() -> Option<Self> {
        // SAFETY: A context of its own, let go of with it.
        let dc = unsafe { CreateCompatibleDC(None) };
        (!dc.is_invalid()).then(|| Self {
            dc,
            fonts: RefCell::default(),
            faces: RefCell::default(),
            emoji_has: RefCell::default(),
        })
    }

    pub fn boxed() -> Option<Box<dyn GlyphFallback>> {
        Some(Box::new(Self::new()?))
    }

    /// Has the context draw with it. False when there is no such font.
    fn select(&self, face: usize, bold: bool, px: i32) -> bool {
        let mut fonts = self.fonts.borrow_mut();
        let font = *fonts.entry((face, bold, px)).or_insert_with(|| {
            // SAFETY: The name is a text of the program's own; the font is let go of with `self`.
            unsafe {
                let font = CreateFontW(
                    -px,
                    0,
                    0,
                    0,
                    if bold { 600 } else { 400 },
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_TT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    u32::from(DEFAULT_PITCH.0),
                    FACES[face],
                );
                if font.is_invalid() {
                    return None;
                }
                // Windows gives another one for a name it does not have.
                SelectObject(self.dc, font.into());
                let mut name = [0u16; 64];
                let length = GetTextFaceW(self.dc, Some(&mut name)).max(1) as usize - 1;
                if name[..length] == *FACES[face].as_wide() {
                    return Some(font);
                }
                let _ = DeleteObject(font.into());
                None
            }
        });
        if let Some(font) = font {
            // SAFETY: Both are there for as long as `self` is.
            unsafe { SelectObject(self.dc, font.into()) };
        }
        font.is_some()
    }

    /// Its place in the font that is selected.
    fn index(&self, ch: char) -> Option<u16> {
        let (mut unit, mut index) = ([0u16; 2], 0u16);
        let text = ch.encode_utf16(&mut unit);
        if text.len() != 1 {
            return None;
        }
        // SAFETY: One character in, one index out.
        let got = unsafe {
            let text = PCWSTR(text.as_ptr());
            GetGlyphIndicesW(self.dc, text, 1, &mut index, GGI_MARK_NONEXISTING_GLYPHS)
        };
        (got == 1 && index != 0xFFFF && index != 0).then_some(index)
    }

    fn face_of(&self, ch: char) -> Option<usize> {
        if let Some(face) = self.faces.borrow().get(&ch) {
            return *face;
        }
        let asked = match ch {
            // What only joins the letters beside it is not one.
            '\u{200B}'..='\u{200F}' | '\u{FE00}'..='\u{FE0F}' => 0,
            // Of the scripts that need shaping, only the letters of Windows' own interface font.
            _ if needs_shaping(ch) => 1,
            _ => FACES.len(),
        };
        let face = (!ch.is_control())
            .then(|| {
                (0..asked)
                    .find(|&face| self.select(face, false, ASKED_AT) && self.index(ch).is_some())
            })
            .flatten();
        self.faces.borrow_mut().insert(ch, face);
        face
    }
}

/// Scripts whose letters change with those beside them, or go from right to left: one by one they
/// would not be what is written.
const fn needs_shaping(ch: char) -> bool {
    matches!(ch, '\u{0590}'..='\u{0DFF}' | '\u{0F00}'..='\u{109F}' | '\u{1780}'..='\u{18AF}'
        | '\u{200B}'..='\u{200F}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE00}'..='\u{FE0F}' | '\u{FE70}'..='\u{FEFF}')
}

/// Whether `cluster` is a single atomic emoji cluster according to [`shell_core::text_clusters`].
fn is_emoji_cluster(cluster: &str) -> bool {
    let mut it = text_clusters(cluster);
    matches!((it.next(), it.next()), (Some(c), None) if c.is_emoji)
}

impl SystemGlyphs {
    fn has_emoji_cluster(&self, cluster: &str) -> bool {
        if let Some(&known) = self.emoji_has.borrow().get(cluster) {
            return known;
        }
        let supported =
            is_country_flag_cluster(cluster) || inline::can_render_inline(cluster);
        self.emoji_has
            .borrow_mut()
            .insert(cluster.to_string(), supported);
        supported
    }

    fn rasterize_emoji_cluster(
        &self,
        cluster: &str,
        px: f32,
        ink: (u8, u8, u8),
    ) -> Option<FallbackGlyph> {
        let bmp = inline::rasterize_inline(cluster, px, ink)?;
        Some(FallbackGlyph {
            left: bmp.left,
            bottom: bmp.bottom,
            width: bmp.width,
            height: bmp.height,
            advance: bmp.advance,
            pixels: FallbackPixels::ColorBgraPremul(bmp.bgra_premul),
        })
    }

    fn glyph_gdi(&self, ch: char, bold: bool, px: f32) -> Option<FallbackGlyph> {
        let face = self.face_of(ch)?;
        if !self.select(face, bold, (px.round() as i32).max(1)) {
            return None;
        }
        let index = u32::from(self.index(ch)?);
        let as_it_is = MAT2 {
            eM11: FIXED { fract: 0, value: 1 },
            eM22: FIXED { fract: 0, value: 1 },
            ..Default::default()
        };
        let what = GET_GLYPH_OUTLINE_FORMAT(GGO_GLYPH_INDEX.0 | GGO_GRAY8_BITMAP.0);
        let mut size = GLYPHMETRICS::default();
        // SAFETY: Asked for the room first, and then given as much.
        let (room, got) = unsafe {
            let needs = GetGlyphOutlineW(self.dc, index, what, &mut size, 0, None, &as_it_is);
            if needs == GDI_ERROR as u32 {
                return None;
            }
            let mut room = vec![0u8; needs as usize];
            let into = Some(room.as_mut_ptr().cast());
            let got = match needs {
                0 => 0,
                _ => GetGlyphOutlineW(self.dc, index, what, &mut size, needs, into, &as_it_is),
            };
            (room, got)
        };
        if got == GDI_ERROR as u32 {
            return None;
        }
        let (wide, tall) = match room.is_empty() {
            true => (0, 0),
            false => (size.gmBlackBoxX as usize, size.gmBlackBoxY as usize),
        };
        // Its rows begin at whole four bytes, and it goes to 64.
        let row = wide.next_multiple_of(4);
        if room.len() < row * tall {
            return None;
        }
        let coverage = (0..tall)
            .flat_map(|y| &room[y * row..y * row + wide])
            .map(|part| (u32::from(*part).min(64) * 255 / 64) as u8)
            .collect();
        Some(FallbackGlyph {
            left: size.gmptGlyphOrigin.x,
            bottom: size.gmptGlyphOrigin.y - tall as i32,
            width: wide,
            height: tall,
            advance: f32::from(size.gmCellIncX),
            pixels: FallbackPixels::Alpha(coverage),
        })
    }
}

impl GlyphFallback for SystemGlyphs {
    fn has(&self, ch: char) -> bool {
        if self.face_of(ch).is_some() {
            return true;
        }
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        is_emoji_cluster(s) && self.has_emoji_cluster(s)
    }

    fn glyph(&self, ch: char, bold: bool, px: f32) -> Option<FallbackGlyph> {
        if let Some(gdi) = self.glyph_gdi(ch, bold, px) {
            return Some(gdi);
        }
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        is_emoji_cluster(s)
            .then(|| self.rasterize_emoji_cluster(s, px, (30, 30, 30)))
            .flatten()
    }

    fn has_cluster(&self, cluster: &str) -> bool {
        if is_emoji_cluster(cluster) {
            return self.has_emoji_cluster(cluster);
        }
        cluster.chars().next().is_some_and(|ch| self.face_of(ch).is_some())
    }

    fn cluster(
        &self,
        cluster: &str,
        bold: bool,
        px: f32,
        ink: (u8, u8, u8),
    ) -> Option<FallbackGlyph> {
        if is_emoji_cluster(cluster) {
            return self.rasterize_emoji_cluster(cluster, px, ink);
        }
        let first = cluster.chars().next()?;
        self.glyph_gdi(first, bold, px)
    }
}

impl Drop for SystemGlyphs {
    fn drop(&mut self) {
        // SAFETY: Both were made for `self`; the context goes first, as a font in use is not let
        // go of.
        unsafe {
            let _ = DeleteDC(self.dc);
            for font in self.fonts.get_mut().values().flatten() {
                let _ = DeleteObject((*font).into());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use mako_ui::canvas::Canvas;
    use mako_ui::geom::RectF;
    use mako_ui::text::{FontFace, TextEngine};
    use shell_ports::FontSourcePort;

    #[test]
    fn what_changes_with_its_neighbours_is_left_to_the_font_of_windows() {
        let glyphs = SystemGlyphs::new().expect("a device context");
        for ch in ['क', '\u{200D}', '\u{FE0F}', '\u{1FBFF}', '\n'] {
            assert!(!glyphs.has(ch) && glyphs.glyph(ch, false, 16.0).is_none(), "{ch:?}");
        }
        for ch in ['ا', 'ש'] {
            assert!(glyphs.face_of(ch).is_none_or(|face| face == 0), "{ch:?}");
        }
    }

    #[test]
    fn emoji_clusters_render_as_color_bgra_bitmaps() {
        let glyphs = SystemGlyphs::new().expect("a device context");
        for cluster in ["😀", "👍🏿", "❤️", "🧑‍💻", "1️⃣", "🇧🇷"] {
            assert!(glyphs.has_cluster(cluster), "expected support for {cluster:?}");
            let drawn = glyphs
                .cluster(cluster, false, 20.0, (24, 24, 28))
                .unwrap_or_else(|| panic!("expected glyph for {cluster:?}"));
            let FallbackPixels::ColorBgraPremul(pixels) = &drawn.pixels else {
                panic!("expected ColorBgraPremul for {cluster:?}");
            };
            assert_eq!(pixels.len(), drawn.width * drawn.height);
            assert!(pixels.iter().any(|&p| (p >> 24) > 40));
            assert!(drawn.advance >= drawn.width as f32);
        }
    }

    #[test]
    fn a_japanese_title_is_drawn_and_takes_the_room_it_needs() {
        let glyphs = SystemGlyphs::new().expect("a device context");
        // Not every Windows has the fonts for it.
        if !glyphs.has('ア') {
            return;
        }
        let glyph = glyphs.glyph('ア', true, 32.0).expect("a drawing of it");
        let FallbackPixels::Alpha(coverage) = &glyph.pixels else {
            panic!("expected grayscale alpha mask for CJK fallback");
        };
        assert_eq!(coverage.len(), glyph.width * glyph.height);
        assert!((24.0..=34.0).contains(&glyph.advance), "as wide as it is tall: {}", glyph.advance);
        assert!(glyph.height > 16 && glyph.bottom.abs() < 8, "on the line: {}", glyph.bottom);
        assert!(coverage.contains(&255) && coverage.contains(&0));

        let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
        assert_eq!(text.without_missing("アイドル \u{1FBFF}", FontFace::Semibold), "アイドル");
        let wide = text.measure_width("アイドル", FontFace::Semibold, 18.0);
        assert!((54.0..80.0).contains(&wide), "{wide}");
        let draw = |text: &mut TextEngine, what: &str| {
            let mut pixels = vec![0u32; 100 * 30];
            let mut canvas = Canvas::new(&mut pixels, 100, 30);
            let room = RectF::new(0.0, 0.0, 100.0, 30.0);
            text.draw_text_in_rect(&mut canvas, what, room, FontFace::Semibold, 18.0, !0);
            pixels
        };
        assert!(draw(&mut text, "アイ") != draw(&mut text, "ドル"), "not the same box for all");
    }
}

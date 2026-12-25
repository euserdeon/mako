//! Mako iPanema, the typeface of everything Mako draws, in the program itself: it is there on every
//! PC, whatever fonts are installed. `assets/ipanema/interface.py` makes these files from the
//! font's own; its licence is beside them.

use shell_ports::FontFaceSlot;

/// The bytes of the face for `slot`. None for the monospaced one, which Mako iPanema does not have.
pub fn ipanema(slot: FontFaceSlot) -> Option<&'static [u8]> {
    macro_rules! face {
        ($name:literal) => {
            include_bytes!(concat!("../assets/ipanema/MakoiPanema-", $name, ".ttf")).as_slice()
        };
    }
    Some(match slot {
        FontFaceSlot::Regular => face!("Regular"),
        FontFaceSlot::Semibold => face!("SemiBold"),
        FontFaceSlot::Bold => face!("Bold"),
        FontFaceSlot::Italic => face!("Italic"),
        FontFaceSlot::BoldItalic => face!("BoldItalic"),
        FontFaceSlot::Mono => return None,
    })
}

/// How wide each letter from the space to the tilde is, in thousandths of the size: the wider of the
/// regular and the semibold face.
#[rustfmt::skip]
const WIDTHS: [u16; 95] = [
    268, 307, 504, 623, 630, 977, 642, 312, 358, 358, 521, 652, 305, 448, 305, 363,
    598, 598, 598, 598, 598, 598, 598, 598, 598, 598, 305, 305, 652, 652, 652, 524,
    971, 706, 638, 714, 700, 585, 571, 726, 723, 263, 561, 681, 546, 896, 736, 746,
    625, 750, 632, 630, 640, 722, 706, 992, 697, 691, 631, 358, 363, 358, 464, 452,
    336, 555, 604, 563, 604, 572, 331, 605, 592, 249, 249, 551, 249, 875, 592, 588,
    604, 604, 381, 531, 319, 592, 567, 814, 550, 569, 546, 438, 344, 438, 652,
];

/// About how wide `text` is, and never less, for whoever lays out without the font at hand.
pub fn about_wide(text: &str, px: f32) -> f32 {
    let letter = |letter: char| match letter {
        ' '..='~' => WIDTHS[letter as usize - 32],
        '\u{A0}'..='\u{2E7F}' => 760,
        _ => 1000,
    };
    text.chars().map(|one| f32::from(letter(one))).sum::<f32>() * px / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{FontFace, TextEngine};
    use shell_ports::SystemFonts;
    use std::borrow::Cow;

    fn engine() -> TextEngine {
        TextEngine::from_system_fonts(&SystemFonts {
            load_face: Some(|slot| Cow::Borrowed(ipanema(slot).unwrap_or_default())),
            ..SystemFonts::default()
        })
    }

    #[test]
    fn a_text_is_never_wider_than_it_was_said_to_be() {
        let mut text = engine();
        for words in ["This PC", "Windows (C:)", "Este Computador", "Users", "Wim & Mama", "iiillll.js"] {
            for px in [12.0, 14.0, 23.0] {
                let about = about_wide(words, px);
                for face in [FontFace::Regular, FontFace::Semibold] {
                    let wide = text.measure_width(words, face, px);
                    assert!(wide <= about + 0.5 && about <= wide * 1.12, "{words}: {wide}, not {about}");
                }
            }
        }
    }

    #[test]
    fn a_clock_is_as_wide_at_every_hour() {
        let mut text = engine();
        for face in [
            FontFace::Regular,
            FontFace::Semibold,
            FontFace::Bold,
            FontFace::Italic,
            FontFace::BoldItalic,
        ] {
            let wide = text.measure_width("20:48:50", face, 13.0);
            for time in ["11:11:11", "09:37:26"] {
                let other = text.measure_width(time, face, 13.0);
                assert!((other - wide).abs() < 0.01, "{face:?} {time}: {other} and {wide}");
            }
        }
    }

    /// The usual letters are read first and the others when one is asked for: a text comes out as
    /// it does from the whole font, whichever it has.
    #[test]
    fn an_unusual_letter_is_drawn_as_the_whole_font_has_it() {
        let whole = fontdue::Font::from_bytes(ipanema(FontFaceSlot::Regular).unwrap(), Default::default()).unwrap();
        let mut text = engine();
        for ch in ['a', 'ã', '€', '…', 'Ж', 'λ', 'ệ', 'ɐ'] {
            assert!(text.can_draw(ch, FontFace::Regular), "{ch}");
            let wide = whole.metrics(ch, 13.0).advance_width;
            assert_eq!(text.measure_width(&ch.to_string(), FontFace::Regular, 13.0), wide, "{ch}");
        }
        for ch in ['日', '😀', '\u{E000}'] {
            assert_eq!(text.can_draw(ch, FontFace::Regular), whole.lookup_glyph_index(ch) != 0, "{ch}");
        }
    }

    /// The Mac's ink for "Arquivo" at 13 pixels, by the colour of the letters. The greys are the
    /// themes' own, for its black at 50% and its white at 55%.
    #[test]
    fn letters_have_the_ink_they_have_on_a_mac() {
        let mut text = engine();
        let mut ink = |argb: u32| {
            let mut pixels = vec![0u32; 80 * 24];
            let mut canvas = crate::Canvas::new(&mut pixels, 80, 24);
            text.draw_text_in_rect(&mut canvas, "Arquivo", crate::RectF::new(4.0, 0.0, 74.0, 24.0), FontFace::Regular, 13.0, argb);
            pixels.iter().map(|px| (px >> 24) as f32 / (argb >> 24) as f32).sum::<f32>()
        };
        for (argb, mac) in [
            (0xFF_000000, 136.5),
            (0x80_000000, 135.7),
            (0xFF_60636D, 135.7),
            (0xFF_9B9BA6, 166.7),
            (0x8C_FFFFFF, 166.7),
            (0xFF_FFFFFF, 167.5),
            (0xFF_0A84FF, 143.9),
            (0xFF_FF4599, 143.5),
            (0xFF_FFE64D, 158.6),
        ] {
            let ours = ink(argb);
            assert!((ours - mac).abs() < 4.0, "{argb:08X}: {ours} and {mac} on the Mac");
        }
    }

    /// The six languages Mako speaks, and the signs its own texts use.
    #[test]
    fn it_has_every_letter_mako_writes() {
        let text = engine();
        let written = "AÁÀÂÃÄBCÇDEÉÈÊËFGHIÍÌÎÏJKLMNÑOÓÒÔÕÖŒPQRSTUÚÙÛÜVWXYŸZ\
                       aáàâãäbcçdeéèêëfghiíìîïjklmnñoóòôõöœpqrsßtuúùûüvwxyÿz\
                       0123456789.,;:!¡?¿…-–—'‘’\"“”„«»()[]{}/\\|@#$%&*+=<>~^`´°ºª•·×€£©®™→←↑↓";
        for face in [FontFace::Regular, FontFace::Semibold, FontFace::Bold, FontFace::Italic] {
            let missing: String = written.chars().filter(|&ch| !text.can_draw(ch, face)).collect();
            assert_eq!(missing, "", "{face:?}");
        }
    }
}

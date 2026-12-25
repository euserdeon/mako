//! The fonts of `mako_ui::TextEngine`, a face at a time, when it is first drawn: Mako iPanema, which
//! is in the program, and Windows' monospaced one for code. Parsed, a face is shared by the whole
//! process (`Arc<fontdue::Font>`), and a file that was read is let go of.

use std::borrow::Cow;
use std::path::PathBuf;

use shell_ports::{FontFaceSlot, FontSourcePort, SystemFonts};

#[derive(Debug, Default, Clone, Copy)]
pub struct Win32FontSource;

impl Win32FontSource {
    fn fonts_dir() -> PathBuf {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        windir.join("Fonts")
    }

    fn read_first_available(dir: &std::path::Path, candidates: &[&str]) -> Vec<u8> {
        for name in candidates {
            let path = dir.join(name);
            if let Ok(bytes) = std::fs::read(&path)
                && !bytes.is_empty()
            {
                return bytes;
            }
        }
        Vec::new()
    }

    /// The TrueType bytes of a single [`FontFaceSlot`].
    pub fn load_face_bytes(slot: FontFaceSlot) -> Cow<'static, [u8]> {
        const MONO: [&str; 4] = ["CascadiaMono.ttf", "consola.ttf", "lucon.ttf", "cour.ttf"];
        mako_ui::ipanema(slot).map_or_else(
            || Cow::Owned(Self::read_first_available(&Self::fonts_dir(), &MONO)),
            Cow::Borrowed,
        )
    }
}

impl FontSourcePort for Win32FontSource {
    fn load_ui_fonts(&self) -> SystemFonts {
        SystemFonts {
            load_face: Some(Self::load_face_bytes),
            fallback: Some(crate::glyph_fallback::SystemGlyphs::boxed),
            ..SystemFonts::default()
        }
    }

    fn load_bold_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::Bold).into_owned()
    }

    fn load_italic_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::Italic).into_owned()
    }

    fn load_bold_italic_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::BoldItalic).into_owned()
    }

    fn load_mono_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::Mono).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_ui::text::{FontFace, TextEngine};

    #[test]
    fn load_ui_fonts_uses_lazy_loader_with_zero_upfront_bytes() {
        let fonts = Win32FontSource.load_ui_fonts();
        assert!(fonts.regular.is_empty());
        assert!(fonts.semibold.is_empty());
        assert!(fonts.bold.is_empty());
        assert!(fonts.italic.is_empty());
        assert!(fonts.bold_italic.is_empty());
        assert!(fonts.mono.is_empty());
        assert!(fonts.load_face.is_some());

        // Two TextEngines resolve TrueType lazily and share the parsed Arc<Font> without errors.
        let mut a = TextEngine::from_system_fonts(&fonts);
        let mut b = TextEngine::from_system_fonts(&fonts);
        assert!(a.has_truetype());
        assert!(b.has_truetype());
        let wa = a.measure_width("Mako Notes", FontFace::Bold, 16.0);
        let wb = b.measure_width("Mako Notes", FontFace::Bold, 16.0);
        assert!(wa > 0.0);
        assert!((wa - wb).abs() < 0.01);
    }
}

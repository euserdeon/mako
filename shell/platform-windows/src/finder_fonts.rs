//! Loads native Windows UI TrueType fonts (`Segoe UI Variable` / `Segoe UI` + `Consolas`)
//! on demand for `mako_ui::TextEngine`.
//!
//! Raw `.ttf` bytes are never pinned in static `Vec<u8>` caches: each face is read once when
//! first requested, parsed into a process-shared `Arc<fontdue::Font>` inside `mako_ui`, and the
//! temporary file buffer is immediately dropped.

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

    /// Reads the raw TrueType bytes for a single [`FontFaceSlot`] on demand without retaining
    /// the raw file bytes in process memory after `fontdue` parses them.
    pub fn load_face_bytes(slot: FontFaceSlot) -> Vec<u8> {
        let dir = Self::fonts_dir();
        let candidates: &[&str] = match slot {
            FontFaceSlot::Regular => &["segoeui.ttf", "SegUIVar.ttf", "arial.ttf"],
            FontFaceSlot::Semibold => &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"],
            FontFaceSlot::Bold => &["segoeuib.ttf", "arialbd.ttf"],
            FontFaceSlot::Italic => &["segoeuii.ttf", "ariali.ttf"],
            FontFaceSlot::BoldItalic => &["segoeuiz.ttf", "arialbi.ttf"],
            FontFaceSlot::Mono => &["CascadiaMono.ttf", "consola.ttf", "lucon.ttf", "cour.ttf"],
        };
        Self::read_first_available(&dir, candidates)
    }
}

impl FontSourcePort for Win32FontSource {
    fn load_ui_fonts(&self) -> SystemFonts {
        // Every face (Regular, Semibold, Bold, Italic, BoldItalic, Mono) resolves lazily on
        // first draw and shares one parsed `Arc<fontdue::Font>` across all `TextEngine`s in the
        // process, dropping raw `.ttf` bytes immediately after parsing.
        SystemFonts {
            load_face: Some(Self::load_face_bytes),
            fallback: Some(crate::glyph_fallback::SystemGlyphs::boxed),
            ..SystemFonts::default()
        }
    }

    fn load_bold_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::Bold)
    }

    fn load_italic_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::Italic)
    }

    fn load_bold_italic_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::BoldItalic)
    }

    fn load_mono_font(&self) -> Vec<u8> {
        Self::load_face_bytes(FontFaceSlot::Mono)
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

//! Loads native Windows UI TrueType fonts (`Segoe UI Variable` / `Segoe UI` + `Consolas`)
//! for macOS-style grayscale antialiasing in `finder-render`.

use std::path::PathBuf;

use shell_ports::{FontSourcePort, SystemFonts};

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
}

impl FontSourcePort for Win32FontSource {
    fn load_ui_fonts(&self) -> SystemFonts {
        let dir = Self::fonts_dir();
        let regular = Self::read_first_available(
            &dir,
            &["segoeui.ttf", "SegUIVar.ttf", "arial.ttf"],
        );
        let semibold = Self::read_first_available(
            &dir,
            &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"],
        );
        // Defer monospace font loading until the user opens a Quick Look text preview.
        SystemFonts {
            regular,
            semibold,
            mono: Vec::new(),
            fallback: Some(crate::glyph_fallback::SystemGlyphs::boxed),
        }
    }

    fn load_mono_font(&self) -> Vec<u8> {
        let dir = Self::fonts_dir();
        Self::read_first_available(
            &dir,
            &["CascadiaMono.ttf", "consola.ttf", "lucon.ttf", "cour.ttf"],
        )
    }
}

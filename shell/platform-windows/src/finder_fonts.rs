//! Loads native Windows UI TrueType fonts (`Segoe UI Variable` / `Segoe UI` + `Consolas`)
//! for macOS-style grayscale antialiasing in `finder-render`.

use std::path::PathBuf;
use std::sync::OnceLock;

use shell_ports::{FontSourcePort, SystemFonts};

static REGULAR_BYTES: OnceLock<Vec<u8>> = OnceLock::new();
static SEMIBOLD_BYTES: OnceLock<Vec<u8>> = OnceLock::new();
static BOLD_BYTES: OnceLock<Vec<u8>> = OnceLock::new();
static ITALIC_BYTES: OnceLock<Vec<u8>> = OnceLock::new();
static BOLD_ITALIC_BYTES: OnceLock<Vec<u8>> = OnceLock::new();
static MONO_BYTES: OnceLock<Vec<u8>> = OnceLock::new();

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
        let regular = REGULAR_BYTES
            .get_or_init(|| {
                Self::read_first_available(
                    &Self::fonts_dir(),
                    &["segoeui.ttf", "SegUIVar.ttf", "arial.ttf"],
                )
            })
            .clone();
        let semibold = SEMIBOLD_BYTES
            .get_or_init(|| {
                Self::read_first_available(
                    &Self::fonts_dir(),
                    &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"],
                )
            })
            .clone();
        // Defer monospace and rich-text faces until an app actually requests them.
        SystemFonts {
            regular,
            semibold,
            bold: Vec::new(),
            italic: Vec::new(),
            bold_italic: Vec::new(),
            mono: Vec::new(),
            load_face: None,
            fallback: Some(crate::glyph_fallback::SystemGlyphs::boxed),
        }
    }

    fn load_bold_font(&self) -> Vec<u8> {
        BOLD_BYTES
            .get_or_init(|| {
                Self::read_first_available(&Self::fonts_dir(), &["segoeuib.ttf", "arialbd.ttf"])
            })
            .clone()
    }

    fn load_italic_font(&self) -> Vec<u8> {
        ITALIC_BYTES
            .get_or_init(|| {
                Self::read_first_available(&Self::fonts_dir(), &["segoeuii.ttf", "ariali.ttf"])
            })
            .clone()
    }

    fn load_bold_italic_font(&self) -> Vec<u8> {
        BOLD_ITALIC_BYTES
            .get_or_init(|| {
                Self::read_first_available(&Self::fonts_dir(), &["segoeuiz.ttf", "arialbi.ttf"])
            })
            .clone()
    }

    fn load_mono_font(&self) -> Vec<u8> {
        MONO_BYTES
            .get_or_init(|| {
                Self::read_first_available(
                    &Self::fonts_dir(),
                    &["CascadiaMono.ttf", "consola.ttf", "lucon.ttf", "cour.ttf"],
                )
            })
            .clone()
    }
}

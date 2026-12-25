//! The icons of files, by extension: a drawing for each kind, with the extension written on it.
//! `assets/file-icons` has the drawings and what packs them; here is what unpacks one and makes it
//! as small as it is shown.

mod table;

use std::io::Read;

use mako_ui::canvas::downscale_bitmap_exact;
use shell_core::IconBitmap;
use table::{DRAWINGS, FILES};

/// Pixels a side, as packed.
const SIDE: usize = 256;
/// Below this many pixels a side the letters could not be read: the drawing without them is shown.
const LETTERS_FROM: u32 = 64;

/// What `DRAWINGS` and `FILES` point into, each part deflated by itself.
static ART: &[u8] = include_bytes!("file_art/art.bin");

/// From where in `ART`, and how many bytes.
type Part = [usize; 2];

/// What the files of a kind share.
#[derive(Clone, Copy)]
struct Drawing {
    /// With room for the letters.
    full: Part,
    small: Part,
    /// In colours, and not only in greys.
    coloured: bool,
}

/// An extension, in lowercase.
struct File {
    extension: &'static str,
    drawing: usize,
    /// Where the drawing has this file's letters (x, y, width, height), and the pixels there. Of no
    /// size when the drawing is of this extension alone, or shows none.
    at: [usize; 4],
    letters: Part,
}

const fn drawing(full: Part, small: Part, coloured: bool) -> Drawing {
    Drawing { full, small, coloured }
}

const fn file(extension: &'static str, drawing: usize, at: [usize; 4], letters: Part) -> File {
    File { extension, drawing, at, letters }
}

/// The icon of one extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileArt(u8);

impl FileArt {
    pub fn of(extension: &str) -> Option<Self> {
        let wanted = || extension.bytes().map(|byte| byte.to_ascii_lowercase());
        let at = FILES.binary_search_by(|file| file.extension.bytes().cmp(wanted())).ok()?;
        Some(Self(at as u8))
    }

    /// Whether a file of this kind brings an icon of its own, which is shown before this one: a
    /// program, and what points to it.
    pub fn may_have_its_own(self) -> bool {
        matches!(self.file().extension, "exe" | "lnk")
    }

    fn file(self) -> &'static File {
        &FILES[usize::from(self.0)]
    }

    /// The icon, `size` pixels a side.
    pub fn icon(self, size: u32) -> IconBitmap {
        downscale_bitmap_exact(&self.unpacked(size >= LETTERS_FROM), size, size)
    }

    /// The icon as it is packed.
    fn unpacked(self, lettered: bool) -> IconBitmap {
        let file = self.file();
        let Drawing { full, small, coloured } = DRAWINGS[file.drawing];
        let mut pixels = vec![0; SIDE * SIDE];
        unpack(if lettered { full } else { small }, [0, 0, SIDE, SIDE], coloured, &mut pixels);
        if lettered {
            unpack(file.letters, file.at, coloured, &mut pixels);
        }
        IconBitmap::new(SIDE as u32, SIDE as u32, pixels)
    }
}

/// Puts a part of `ART` where it goes in a drawing. It has a plane for each of blue, green, red and
/// alpha, or for light and alpha when there are only greys, premultiplied, and each row of a plane
/// says by how much it differs from the one above.
fn unpack([start, len]: Part, [left, top, width, height]: [usize; 4], coloured: bool, pixels: &mut [u32]) {
    if width == 0 {
        return;
    }
    let shifts: &[&[u32]] = if coloured { &[&[0], &[8], &[16], &[24]] } else { &[&[0, 8, 16], &[24]] };
    let mut planes = Vec::with_capacity(shifts.len() * width * height);
    let read = flate2::read::DeflateDecoder::new(&ART[start..start + len]).read_to_end(&mut planes);
    debug_assert!(read.is_ok_and(|bytes| bytes == shifts.len() * width * height));
    for row in pixels.as_chunks_mut::<SIDE>().0.iter_mut().skip(top).take(height) {
        row[left..left + width].fill(0);
    }
    for (plane, shifts) in planes.chunks_exact(width * height).zip(shifts) {
        let mut above = vec![0u8; width];
        let rows = pixels.as_chunks_mut::<SIDE>().0.iter_mut().skip(top);
        for (row, changes) in rows.zip(plane.chunks_exact(width)) {
            for ((pixel, value), change) in row[left..].iter_mut().zip(&mut above).zip(changes) {
                *value = value.wrapping_add(*change);
                for shift in *shifts {
                    *pixel |= u32::from(*value) << shift;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_extension_is_found_however_it_is_written() {
        assert!(FILES.windows(2).all(|pair| pair[0].extension < pair[1].extension));
        for (n, file) in FILES.iter().enumerate() {
            assert_eq!(FileArt::of(file.extension), Some(FileArt(n as u8)));
            assert_eq!(FileArt::of(&file.extension.to_ascii_uppercase()), Some(FileArt(n as u8)));
        }
        for unknown in ["", "bin", "mp", "mp33", "zi", "zzz"] {
            assert_eq!(FileArt::of(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn every_icon_is_whole() {
        let mut drawn = [false; DRAWINGS.len()];
        for file in &FILES {
            let art = FileArt::of(file.extension).expect("found");
            // The one without letters is the same for all of a kind.
            let small = !std::mem::replace(&mut drawn[file.drawing], true);
            for icon in [Some(art.unpacked(true)), small.then(|| art.unpacked(false))].into_iter().flatten() {
                let inked = icon.bgra_premul.iter().filter(|&&px| px >> 24 > 128).count();
                assert!(inked * 4 > icon.bgra_premul.len(), "{} is seen", file.extension);
                // Premultiplied: no colour is over its alpha.
                let is_right = |px: &u32| px.to_le_bytes()[..3].iter().all(|&c| u32::from(c) <= px >> 24);
                assert!(icon.bgra_premul.iter().all(is_right), "{}", file.extension);
            }
        }
        assert!(drawn.iter().all(|&drawn| drawn), "no drawing is carried for nothing");
        let art = FileArt::of("mp4").expect("found");
        for size in [14, LETTERS_FROM - 1, LETTERS_FROM, 255, 256] {
            let icon = art.icon(size);
            assert!(icon.is_valid() && (icon.width, icon.height) == (size, size));
        }
    }

    #[test]
    fn large_icons_tell_extensions_apart_and_small_ones_tell_kinds_apart() {
        let icon = |extension, size| FileArt::of(extension).expect("found").icon(size).bgra_premul;
        for [one, other] in [["py", "js"], ["docx", "rtf"], ["blend", "obj"], ["dmg", "vhd"]] {
            assert_ne!(icon(one, 128), icon(other, 128), "{one} and {other}");
            assert_eq!(icon(one, 16), icon(other, 16), "{one} and {other}");
        }
        // Songs have no letters, as on the Mac.
        assert_eq!(icon("mp3", 128), icon("flac", 128));
        let small: Vec<_> = ["mp3", "mp4", "png", "pdf", "docx", "txt", "xlsx", "py", "zip", "rar", "iso", "ttf"]
            .iter()
            .map(|extension| icon(extension, 16))
            .collect();
        for (n, one) in small.iter().enumerate() {
            assert!(small[..n].iter().all(|other| other != one));
        }
    }
}

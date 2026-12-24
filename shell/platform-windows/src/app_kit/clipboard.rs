//! The Windows clipboard: plain text, for the text field's copy, cut and paste, and a picture to be
//! pasted elsewhere.

use std::time::Duration;

use shell_core::IconBitmap;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows::core::w;

use mako_ui::widgets::text_field::Clipboard;
use crate::tracker::to_wide_null;

/// Longest text taken from the clipboard for single-line fields, in UTF-16 units.
const MAX_PASTE_UNITS: usize = 16 * 1024;
/// Longest multi-line text taken from the clipboard for rich editors (e.g. Mako Notes).
const MAX_EDITOR_PASTE_UNITS: usize = 256 * 1024;

pub(crate) struct SystemClipboard;

impl SystemClipboard {
    /// Reads multi-line clipboard text up to 512 KiB UTF-16 (normalizing nothing).
    pub(crate) fn editor_text(&mut self) -> Option<String> {
        read_clipboard_text(MAX_EDITOR_PASTE_UNITS)
    }
}

fn read_clipboard_text(max_units: usize) -> Option<String> {
    // SAFETY: Standard Win32 clipboard read: the handle stays the clipboard's, and the
    // locked block is read no further than its own size.
    unsafe {
        OpenClipboard(None).ok()?;
        let text = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok().and_then(|data| {
            let block = HGLOBAL(data.0);
            let units = (GlobalSize(block) / 2).min(max_units);
            let ptr = GlobalLock(block).cast::<u16>();
            if ptr.is_null() {
                return None;
            }
            let wide = std::slice::from_raw_parts(ptr, units);
            let end = wide.iter().position(|&unit| unit == 0).unwrap_or(units);
            let text = String::from_utf16_lossy(&wide[..end]);
            let _ = GlobalUnlock(block);
            Some(text)
        });
        let _ = CloseClipboard();
        text
    }
}

/// Gives the clipboard `bytes` as `format`.
///
/// # Safety
/// The clipboard is open on this thread, and was emptied by it.
unsafe fn put(format: u32, bytes: &[u8]) -> bool {
    // SAFETY: The block is ours until the clipboard takes it, and as long as what is written in it.
    unsafe {
        let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else {
            return false;
        };
        let ptr = GlobalLock(block);
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            let _ = GlobalUnlock(block);
            if SetClipboardData(format, Some(HANDLE(block.0))).is_ok() {
                return true;
            }
        }
        let _ = GlobalFree(Some(block));
        false
    }
}

/// A picture as the clipboard's plain bitmap, which every program takes: its rows from the last to
/// the first, three bytes a pixel, on white where it can be seen through.
fn plain_bitmap(picture: &IconBitmap) -> Vec<u8> {
    const HEAD: u32 = 40;
    let (width, height) = (picture.width as usize, picture.height as usize);
    let row = (width * 3).next_multiple_of(4);
    let mut out = Vec::with_capacity(HEAD as usize + row * height);
    for part in [HEAD, picture.width, picture.height, 1 | 24 << 16, 0, (row * height) as u32, 0, 0, 0, 0] {
        out.extend_from_slice(&part.to_le_bytes());
    }
    for line in picture.bgra_premul.chunks_exact(width.max(1)).rev() {
        let start = out.len();
        for pixel in line {
            let [b, g, r, a] = pixel.to_le_bytes();
            out.extend([b, g, r].map(|c| c.saturating_add(255 - a)));
        }
        out.resize(start + row, 0);
    }
    out
}

/// Puts the picture of a PNG on the clipboard, as that and as a plain bitmap.
pub(crate) fn set_picture(png: &[u8]) -> bool {
    /// How many times it is tried while another program has the clipboard.
    const TRIES: u32 = 10;
    let bitmap = super::image::decode_bytes(png, u32::MAX).map(|picture| plain_bitmap(&picture));
    let open = (0..TRIES).any(|n| {
        std::thread::sleep(Duration::from_millis(20) * n.min(1));
        // SAFETY: Closed below.
        unsafe { OpenClipboard(None) }.is_ok()
    });
    if !open {
        return false;
    }
    // SAFETY: The clipboard is open on this thread until `CloseClipboard`.
    unsafe {
        let _ = EmptyClipboard();
        let mut kept = put(RegisterClipboardFormatW(w!("PNG")), png);
        kept |= bitmap.is_some_and(|bitmap| put(u32::from(CF_DIB.0), &bitmap));
        let _ = CloseClipboard();
        kept
    }
}

impl Clipboard for SystemClipboard {
    fn text(&mut self) -> Option<String> {
        read_clipboard_text(MAX_PASTE_UNITS)
    }

    fn set_text(&mut self, text: &str) {
        let wide = to_wide_null(text);
        let bytes: Vec<u8> = wide.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        // SAFETY: Standard Win32 clipboard write: opened and closed here.
        unsafe {
            if OpenClipboard(None).is_err() {
                return;
            }
            let _ = EmptyClipboard();
            put(u32::from(CF_UNICODETEXT.0), &bytes);
            let _ = CloseClipboard();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_a_bitmap_from_its_last_row_to_its_first() {
        // Red and half a blue over green and nothing: three bytes each, and a row of six is padded to eight.
        let picture = IconBitmap::new(2, 2, vec![0xFF_FF0000, 0x80_000080, 0xFF_00FF00, 0]);
        let out = plain_bitmap(&picture);
        assert_eq!(out.len(), 40 + 16);
        assert_eq!(out[..16], [40, 0, 0, 0, 2, 0, 0, 0, 2, 0, 0, 0, 1, 0, 24, 0]);
        assert_eq!(out[40..48], [0, 255, 0, 255, 255, 255, 0, 0], "green, then white where there is nothing");
        assert_eq!(out[48..56], [0, 0, 255, 255, 127, 127, 0, 0], "red, then the blue on white");
    }

    /// Run by hand, by a program that starts it on a window station of its own and says so: there the
    /// clipboard is not the user's.
    #[test]
    #[ignore = "writes on the clipboard"]
    fn a_picture_goes_to_the_clipboard_as_itself_and_as_a_bitmap() {
        let Some(png) = std::env::var_os("MAKO_OWN_CLIPBOARD_PNG") else {
            return;
        };
        let png = std::fs::read(png).unwrap();
        // SAFETY: COM for the pictures, on this test's thread.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) };
        assert!(set_picture(&png));
        let kept = |format: u32| {
            // SAFETY: Reads a block of the clipboard this thread opened, no further than its size.
            unsafe {
                OpenClipboard(None).unwrap();
                let block = HGLOBAL(GetClipboardData(format).unwrap().0);
                let bytes = std::slice::from_raw_parts(GlobalLock(block).cast::<u8>(), GlobalSize(block)).to_vec();
                let _ = GlobalUnlock(block);
                let _ = CloseClipboard();
                bytes
            }
        };
        // SAFETY: A name for a format.
        assert!(kept(unsafe { RegisterClipboardFormatW(w!("PNG")) }).starts_with(&png));
        let picture = super::super::image::decode_bytes(&png, u32::MAX).unwrap();
        assert!(kept(u32::from(CF_DIB.0)).starts_with(&plain_bitmap(&picture)));
    }
}

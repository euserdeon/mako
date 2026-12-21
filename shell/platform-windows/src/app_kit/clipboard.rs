//! The Windows clipboard as plain text, for the text field's copy, cut and paste.

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use mako_ui::widgets::text_field::Clipboard;
use crate::tracker::to_wide_null;

/// Longest text taken from the clipboard, in UTF-16 units: a field holds one line.
const MAX_PASTE_UNITS: usize = 16 * 1024;

pub(crate) struct SystemClipboard;

impl Clipboard for SystemClipboard {
    fn text(&mut self) -> Option<String> {
        // SAFETY: Standard Win32 clipboard read: the handle stays the clipboard's, and the
        // locked block is read no further than its own size.
        unsafe {
            OpenClipboard(None).ok()?;
            let text = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok().and_then(|data| {
                let block = HGLOBAL(data.0);
                let units = (GlobalSize(block) / 2).min(MAX_PASTE_UNITS);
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

    fn set_text(&mut self, text: &str) {
        let wide = to_wide_null(text);
        let byte_len = wide.len() * 2;
        // SAFETY: Standard Win32 clipboard write: the block is ours until the clipboard
        // takes it.
        unsafe {
            if OpenClipboard(None).is_err() {
                return;
            }
            let _ = EmptyClipboard();
            if let Ok(block) = GlobalAlloc(GMEM_MOVEABLE, byte_len) {
                let ptr = GlobalLock(block);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(
                        wide.as_ptr().cast::<u8>(),
                        ptr.cast::<u8>(),
                        byte_len,
                    );
                    let _ = GlobalUnlock(block);
                    if SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(block.0))).is_err()
                    {
                        let _ = GlobalFree(Some(block));
                    }
                } else {
                    let _ = GlobalFree(Some(block));
                }
            }
            let _ = CloseClipboard();
        }
    }
}

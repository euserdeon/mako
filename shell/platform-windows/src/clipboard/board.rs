//! The clipboard itself: the calls to Windows behind [`super::formats`].

use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::core::w;

use super::formats::{Board, Format};

impl Format {
    /// Its number in Windows, or 0 if there is none.
    fn number(self) -> u32 {
        let name = match self {
            Self::Text => return u32::from(CF_UNICODETEXT.0),
            Self::Dib => return u32::from(CF_DIB.0),
            Self::Files => return u32::from(CF_HDROP.0),
            Self::Html => w!("HTML Format"),
            Self::Rtf => w!("Rich Text Format"),
            Self::Png => w!("PNG"),
            Self::DropEffect => w!("Preferred DropEffect"),
            Self::WindowsHistory => w!("CanIncludeInClipboardHistory"),
            Self::WindowsCloud => w!("CanUploadToCloudClipboard"),
            Self::Excluded => w!("ExcludeClipboardContentFromMonitorProcessing"),
            Self::Ignored => w!("Clipboard Viewer Ignore"),
            Self::FromMako => w!("Mako Clipboard"),
        };
        // SAFETY: Looks up, or makes, the number of a name.
        unsafe { RegisterClipboardFormatW(name) }
    }
}

/// The clipboard, open on this thread until it is dropped.
pub(crate) struct OpenBoard;

impl OpenBoard {
    /// Another app may have it open at the same moment, for a moment: this waits up to a fifth
    /// of a second.
    pub fn open(window: Option<HWND>) -> Option<Self> {
        for turn in 0..14 {
            if turn > 0 {
                std::thread::sleep(Duration::from_millis(15));
            }
            // SAFETY: Closed when the guard is dropped, on this thread.
            if unsafe { OpenClipboard(window) }.is_ok() {
                return Some(Self);
            }
        }
        None
    }

    /// Puts these in place of what there is. The first is the one that matters: `false` if it
    /// could not be put there.
    pub fn put(&self, forms: &[(Format, Vec<u8>)]) -> bool {
        // SAFETY: The clipboard is open on this thread.
        if forms.is_empty() || unsafe { EmptyClipboard() }.is_err() {
            return false;
        }
        let mut done = forms.iter().map(|(format, bytes)| put_one(*format, bytes));
        let first = done.next().unwrap_or(false);
        done.for_each(drop);
        first
    }
}

impl Drop for OpenBoard {
    fn drop(&mut self) {
        // SAFETY: Opened on this thread by `open`.
        let _ = unsafe { CloseClipboard() };
    }
}

impl Board for OpenBoard {
    fn has(&self, format: Format) -> bool {
        let number = format.number();
        // SAFETY: Asks about a format.
        number != 0 && unsafe { IsClipboardFormatAvailable(number) }.is_ok()
    }

    fn bytes(&self, format: Format, most: usize) -> Option<Vec<u8>> {
        if !self.has(format) {
            return None;
        }
        // SAFETY: The clipboard is open, so its memory stays while it is read, and no more than
        // its size is.
        unsafe {
            let memory = HGLOBAL(GetClipboardData(format.number()).ok()?.0);
            let size = GlobalSize(memory);
            if size > most {
                return None;
            }
            let start = GlobalLock(memory).cast::<u8>();
            if start.is_null() {
                return None;
            }
            let bytes = std::slice::from_raw_parts(start, size).to_vec();
            let _ = GlobalUnlock(memory);
            Some(bytes)
        }
    }
}

fn put_one(format: Format, bytes: &[u8]) -> bool {
    let number = format.number();
    if number == 0 {
        return false;
    }
    // SAFETY: A block of this size, given to Windows if it takes it and freed if it does not.
    unsafe {
        let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) else {
            return false;
        };
        let start = GlobalLock(memory).cast::<u8>();
        if !start.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), start, bytes.len());
            let _ = GlobalUnlock(memory);
            if SetClipboardData(number, Some(HANDLE(memory.0))).is_ok() {
                return true;
            }
        }
        let _ = GlobalFree(Some(memory));
        false
    }
}

//! Pictures the pages hand over (favicons, tab previews), reusing `app_kit::image` WIC helpers
//! with thin adapters for WebView2's older `windows` crate `IStream`.

use windows::Win32::System::Com::IStream;
use windows::core::Interface;

pub(super) use crate::app_kit::image::{decode_bytes, decode_stream as decode, memory_stream};

/// The same stream, seen through the WebView2 bindings' older `windows`.
pub(super) fn to_wv(stream: &IStream) -> Option<windows_wv::Win32::System::Com::IStream> {
    let raw = stream.as_raw();
    // SAFETY: The same COM object through the other version's interface; `cloned` adds a ref.
    unsafe {
        <windows_wv::Win32::System::Com::IStream as windows_core_wv::Interface>::from_raw_borrowed(
            &raw,
        )
    }
    .cloned()
}

/// And back.
pub(super) fn from_wv(stream: &windows_wv::Win32::System::Com::IStream) -> Option<IStream> {
    let raw = windows_core_wv::Interface::as_raw(stream);
    // SAFETY: As in `to_wv`.
    unsafe { IStream::from_raw_borrowed(&raw) }.cloned()
}

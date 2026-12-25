//! Pictures the pages hand over (favicons, tab previews), reusing `app_kit::image` WIC helpers
//! with thin adapters for WebView2's older `windows` crate `IStream`.

use shell_core::IconBitmap;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA, IWICImagingFactory,
    WICBitmapEncoderNoCache,
    WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IStream, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::core::Interface;

pub(super) use crate::app_kit::image::{decode_bytes, decode_stream as decode, memory_stream};

/// A stream over a copy of `bytes`, to be read from its start.
pub(super) fn stream_of(bytes: &[u8]) -> Option<IStream> {
    let stream = memory_stream()?;
    // SAFETY: Writes `bytes` into the stream made here, and goes back to its start.
    unsafe {
        stream.Write(bytes.as_ptr().cast(), bytes.len() as u32, None).ok().ok()?;
        stream.Seek(0, windows::Win32::System::Com::STREAM_SEEK_SET, None).ok()?;
    }
    Some(stream)
}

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

/// A picture file's bytes, whatever its kind, made into a PNG's.
pub(super) fn to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    let from = memory_stream()?;
    let to = memory_stream()?;
    // SAFETY: Plain WIC calls on objects made here, on this thread's apartment; the last read
    // fills a buffer of the size the stream says it has.
    unsafe {
        from.Write(bytes.as_ptr().cast(), bytes.len() as u32, None).ok().ok()?;
        from.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory.CreateDecoderFromStream(&from, std::ptr::null(), WICDecodeMetadataCacheOnLoad).ok()?;
        let source = decoder.GetFrame(0).ok()?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        encoder.Initialize(&to, WICBitmapEncoderNoCache).ok()?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).ok()?;
        let frame = frame?;
        frame.Initialize(None).ok()?;
        frame.WriteSource(&source, std::ptr::null()).ok()?;
        frame.Commit().ok()?;
        encoder.Commit().ok()?;
    }
    bytes_of(&to)
}

/// `picture` as a PNG file.
pub(super) fn png_of(picture: &IconBitmap) -> Option<Vec<u8>> {
    // PNG has colours that are not multiplied by their alpha.
    let pixels: Vec<u8> = picture
        .bgra_premul
        .iter()
        .flat_map(|&pixel| {
            let alpha = pixel >> 24;
            let part = |shift: u32| match alpha {
                0 => 0,
                _ => ((((pixel >> shift) & 255) * 255 + alpha / 2) / alpha).min(255) as u8,
            };
            [part(0), part(8), part(16), alpha as u8]
        })
        .collect();
    let to = memory_stream()?;
    // SAFETY: Plain WIC calls on objects made here, on this thread's apartment; `pixels` has a line
    // of four bytes a pixel for each of the picture's.
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        encoder.Initialize(&to, WICBitmapEncoderNoCache).ok()?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).ok()?;
        let frame = frame?;
        frame.Initialize(None).ok()?;
        frame.SetSize(picture.width, picture.height).ok()?;
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format).ok()?;
        if format != GUID_WICPixelFormat32bppBGRA {
            return None;
        }
        frame.WritePixels(picture.height, picture.width * 4, &pixels).ok()?;
        frame.Commit().ok()?;
        encoder.Commit().ok()?;
    }
    bytes_of(&to)
}

/// All that is in `stream`, from its start.
pub(super) fn bytes_of(stream: &IStream) -> Option<Vec<u8>> {
    let mut size = 0u64;
    let mut read = 0u32;
    // SAFETY: Reads into a buffer of the size the stream says it has.
    let mut out = unsafe {
        stream.Seek(0, STREAM_SEEK_END, Some(&mut size)).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut out = vec![0u8; usize::try_from(size).ok()?];
        stream.Read(out.as_mut_ptr().cast(), out.len() as u32, Some(&mut read)).ok().ok()?;
        out
    };
    out.truncate(read as usize);
    (!out.is_empty()).then_some(out)
}

/// Puts the picture of a PNG on the clipboard, without holding the window while it is made ready.
pub(super) fn copy_away(png: Vec<u8>) {
    let _ = std::thread::Builder::new().name("sonari-copy".into()).spawn(move || {
        // SAFETY: Paired with the `CoUninitialize` below, on this thread.
        let ready = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        crate::app_kit::clipboard::set_picture(&png);
        if ready {
            // SAFETY: As above.
            unsafe { CoUninitialize() };
        }
    });
}

/// [`decode_bytes`] on a thread of its own, which has no COM yet.
pub(crate) fn decode_away(bytes: &[u8], most: u32) -> Option<IconBitmap> {
    // SAFETY: Paired with the `CoUninitialize` below, after all made in between is gone.
    let ready = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let picture = decode_bytes(bytes, most);
    if ready {
        // SAFETY: As above.
        unsafe { CoUninitialize() };
    }
    picture
}

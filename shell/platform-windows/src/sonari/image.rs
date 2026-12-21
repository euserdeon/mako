//! Pictures the pages hand over (favicons, tab previews), decoded with the Windows Imaging
//! Component into premultiplied BGRA.

use shell_core::IconBitmap;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapInterpolationModeFant, WICConvertBitmapSource, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IStream, STREAM_SEEK_SET,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::core::Interface;

/// A stream in memory, for a page to write a picture into.
pub(super) fn memory_stream() -> Option<IStream> {
    // SAFETY: A new stream over memory it owns and frees.
    unsafe { CreateStreamOnHGlobal(Default::default(), true) }.ok()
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

/// Decodes a picture file's bytes (PNG, JPEG, ICO…), no larger than `most` pixels a side.
pub(super) fn decode_bytes(bytes: &[u8], most: u32) -> Option<IconBitmap> {
    let stream = memory_stream()?;
    // SAFETY: Writes into the stream made here.
    unsafe { stream.Write(bytes.as_ptr().cast(), bytes.len() as u32, None).ok().ok()? };
    decode(&stream, most)
}

/// Decodes the picture in `stream` from its start, made no larger than `most` pixels a side.
pub(super) fn decode(stream: &IStream, most: u32) -> Option<IconBitmap> {
    // SAFETY: Plain WIC calls on objects made here, on this thread's apartment.
    unsafe {
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let mut source: IWICBitmapSource = frame.cast().ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        source.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let longest = w.max(h);
        if longest > most.max(1) {
            let k = most.max(1) as f32 / longest as f32;
            let (nw, nh) = (
                ((w as f32 * k).round() as u32).max(1),
                ((h as f32 * k).round() as u32).max(1),
            );
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&source, nw, nh, WICBitmapInterpolationModeFant)
                .ok()?;
            source = scaler.cast().ok()?;
            (w, h) = (nw, nh);
        }
        let converted = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &source).ok()?;
        let mut pixels = vec![0u32; (w * h) as usize];
        let bytes = std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), pixels.len() * 4);
        converted
            .CopyPixels(std::ptr::null(), w * 4, bytes)
            .ok()?;
        Some(IconBitmap::new(w, h, pixels))
    }
}

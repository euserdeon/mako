//! Shared Windows Imaging Component (WIC) image decoder returning premultiplied BGRA bitmaps.

use shell_core::IconBitmap;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource, IWICImagingFactory,
    WICBitmapInterpolationModeFant, WICConvertBitmapSource, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IStream, STREAM_SEEK_SET,
};
use windows::core::Interface;

/// Allocates an in-memory COM stream backed by `HGLOBAL` (freed automatically on release).
pub(crate) fn memory_stream() -> Option<IStream> {
    // SAFETY: Creates a new COM stream over memory it owns and frees.
    unsafe { CreateStreamOnHGlobal(Default::default(), true) }.ok()
}

/// Decodes an encoded image (`PNG`, `JPEG`, `WebP`, `BMP`, `ICO`...) downscaled to fit `most` px.
pub(crate) fn decode_bytes(bytes: &[u8], most: u32) -> Option<IconBitmap> {
    let stream = memory_stream()?;
    // SAFETY: Writes into the stream allocated above.
    unsafe {
        stream
            .Write(bytes.as_ptr().cast(), bytes.len() as u32, None)
            .ok()
            .ok()?
    };
    decode_stream(&stream, most)
}

/// Decodes an image from the start of `stream`, downscaled to fit `most` pixels on its longer side.
pub(crate) fn decode_stream(stream: &IStream, most: u32) -> Option<IconBitmap> {
    // SAFETY: Standard WIC calls on objects created here on this thread's COM apartment.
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
        let bytes =
            std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), pixels.len() * 4);
        converted.CopyPixels(std::ptr::null(), w * 4, bytes).ok()?;
        Some(IconBitmap::new(w, h, pixels))
    }
}

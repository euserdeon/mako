//! Pictures between the forms apps copy them in (PNG, and Windows' `CF_DIB`: a bitmap without
//! its file header) and the PNG Mako keeps, with a small one for the list.
//!
//! All of it is Windows' own codecs, on a thread that has COM.

use shell_core::IconBitmap;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppPBGRA, GUID_WICPixelFormat32bppBGRA, IWICBitmapSource,
    IWICImagingFactory, WICBitmapEncoderNoCache, WICConvertBitmapSource,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::core::Interface;

use crate::app_kit::image::{decode_bytes, memory_stream};

/// The longer side of the picture in the list, in pixels: enough for the tallest row on a
/// display at twice the size.
const THUMB_SIDE: u32 = 320;
/// More dots than this is no picture to keep.
const MOST_DOTS: u64 = 100_000_000;

pub(crate) struct Picture {
    pub png: Vec<u8>,
    pub thumb: Vec<u8>,
    pub size: (u32, u32),
}

pub(crate) fn from_png(png: Vec<u8>) -> Option<Picture> {
    let size = size_of_picture(&png)?;
    let thumb = thumb_of(&png)?;
    Some(Picture { png, thumb, size })
}

pub(crate) fn from_dib(dib: &[u8]) -> Option<Picture> {
    let bmp = file_of_dib(dib)?;
    size_of_picture(&bmp)?;
    // What this format has in place of an alpha is anything: the picture is opaque.
    from_png(png_of(&bmp)?)
}

fn thumb_of(picture: &[u8]) -> Option<Vec<u8>> {
    let small = decode_bytes(picture, THUMB_SIDE)?;
    let factory = factory()?;
    // SAFETY: The bitmap copies the pixels before the call returns.
    let source: IWICBitmapSource = unsafe {
        let bytes = std::slice::from_raw_parts(
            small.bgra_premul.as_ptr().cast::<u8>(),
            small.bgra_premul.len() * 4,
        );
        let bitmap = factory
            .CreateBitmapFromMemory(
                small.width,
                small.height,
                &GUID_WICPixelFormat32bppPBGRA,
                small.width * 4,
                bytes,
            )
            .ok()?;
        WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &bitmap).ok()?
    };
    encode(&factory, &source, true)
}

fn factory() -> Option<IWICImagingFactory> {
    // SAFETY: A plain COM object of this thread.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok()
}

fn frame_of(factory: &IWICImagingFactory, picture: &[u8]) -> Option<IWICBitmapSource> {
    let stream = memory_stream()?;
    // SAFETY: The stream has a copy of the bytes, and the frame holds on to the stream.
    unsafe {
        stream.Write(picture.as_ptr().cast(), u32::try_from(picture.len()).ok()?, None).ok().ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        decoder.GetFrame(0).ok()?.cast().ok()
    }
}

/// A picture's size, if it is one Mako keeps.
fn size_of_picture(picture: &[u8]) -> Option<(u32, u32)> {
    let frame = frame_of(&factory()?, picture)?;
    let (mut width, mut height) = (0, 0);
    // SAFETY: Two numbers of this function.
    unsafe { frame.GetSize(&mut width, &mut height) }.ok()?;
    let dots = u64::from(width) * u64::from(height);
    (1..=MOST_DOTS).contains(&dots).then_some((width, height))
}

fn png_of(picture: &[u8]) -> Option<Vec<u8>> {
    let factory = factory()?;
    let frame = frame_of(&factory, picture)?;
    // SAFETY: A conversion of a frame made above.
    let opaque = unsafe { WICConvertBitmapSource(&GUID_WICPixelFormat24bppBGR, &frame) }.ok()?;
    encode(&factory, &opaque, false)
}

/// `source`, already in the format said, as a PNG file.
fn encode(factory: &IWICImagingFactory, source: &IWICBitmapSource, alpha: bool) -> Option<Vec<u8>> {
    let stream = memory_stream()?;
    // SAFETY: Objects made here, and buffers of this function with their own sizes.
    unsafe {
        let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
        let mut frame = None;
        encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).ok()?;
        let frame = frame?;
        frame.Initialize(None).ok()?;
        let (mut width, mut height) = (0, 0);
        source.GetSize(&mut width, &mut height).ok()?;
        frame.SetSize(width, height).ok()?;
        let mut format =
            if alpha { GUID_WICPixelFormat32bppBGRA } else { GUID_WICPixelFormat24bppBGR };
        frame.SetPixelFormat(&mut format).ok()?;
        frame.WriteSource(source, std::ptr::null()).ok()?;
        frame.Commit().ok()?;
        encoder.Commit().ok()?;

        let mut length = 0u64;
        stream.Seek(0, STREAM_SEEK_END, Some(&mut length)).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut png = vec![0u8; usize::try_from(length).ok()?];
        let mut read = 0;
        stream
            .Read(png.as_mut_ptr().cast(), u32::try_from(length).ok()?, Some(&mut read))
            .ok()
            .ok()?;
        (u64::from(read) == length).then_some(png)
    }
}

/// A `CF_DIB` block with a file's header before it, which says where its dots start: after the
/// bitmap's own header, its masks and its colours.
fn file_of_dib(dib: &[u8]) -> Option<Vec<u8>> {
    const FILE_HEADER: usize = 14;
    let long = |at: usize| Some(u32::from_le_bytes(*dib.get(at..)?.first_chunk::<4>()?));
    let header = long(0)? as usize;
    // The oldest header has another shape, and no app copies it.
    if header < 40 || header > dib.len() {
        return None;
    }
    let bits = u16::from_le_bytes(*dib.get(14..)?.first_chunk::<2>()?);
    let compression = long(16)?;
    let used = long(32)? as usize;
    const BITFIELDS: u32 = 3;
    const ALPHA_BITFIELDS: u32 = 6;
    let masks = match compression {
        BITFIELDS if header == 40 => 12,
        ALPHA_BITFIELDS if header == 40 => 16,
        _ => 0,
    };
    let colours = match (used, bits) {
        (0, 1..=8) => 1usize << bits,
        (used, _) => used,
    };
    let start = header.checked_add(masks)?.checked_add(colours.checked_mul(4)?)?;
    if start >= dib.len() {
        return None;
    }
    let mut file = Vec::with_capacity(FILE_HEADER + dib.len());
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&u32::try_from(FILE_HEADER + dib.len()).ok()?.to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&u32::try_from(FILE_HEADER + start).ok()?.to_le_bytes());
    file.extend_from_slice(dib);
    Some(file)
}

/// The picture as a `CF_DIB` block, for the apps that do not read PNG: opaque, on white where it
/// was clear.
pub(crate) fn to_dib(png: &[u8]) -> Option<Vec<u8>> {
    let picture = decode_bytes(png, u32::MAX)?;
    Some(dib_of(&picture))
}

fn dib_of(picture: &IconBitmap) -> Vec<u8> {
    let (width, height) = (picture.width as usize, picture.height as usize);
    let mut dib = Vec::with_capacity(40 + width * height * 4);
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&picture.width.to_le_bytes());
    dib.extend_from_slice(&picture.height.to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&((width * height * 4) as u32).to_le_bytes());
    dib.extend_from_slice(&[0; 16]);
    // The last line comes first.
    for line in picture.bgra_premul.chunks_exact(width.max(1)).rev() {
        for dot in line {
            let [blue, green, red, alpha] = dot.to_le_bytes();
            let on_white = |part: u8| part.saturating_add(255 - alpha);
            dib.extend_from_slice(&[on_white(blue), on_white(green), on_white(red), 255]);
        }
    }
    dib
}

/// What the list shows of a picture.
pub(crate) fn thumb(bytes: &[u8]) -> Option<IconBitmap> {
    decode_bytes(bytes, THUMB_SIDE)
}

#[cfg(test)]
pub(super) mod tests {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    use super::*;

    pub(in crate::clipboard) fn with_com() {
        // SAFETY: Stays for the life of the test's thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    }

    /// Red, green / blue, half-clear white.
    pub(in crate::clipboard) fn four_dots() -> IconBitmap {
        IconBitmap::new(2, 2, vec![0xFFFF_0000, 0xFF00_FF00, 0xFF00_00FF, 0x8080_8080])
    }

    pub(in crate::clipboard) fn dib(picture: &IconBitmap) -> Vec<u8> {
        dib_of(picture)
    }

    #[test]
    fn a_copied_bitmap_becomes_a_png_and_a_bitmap_again() {
        with_com();
        let dib = dib_of(&four_dots());
        assert_eq!(dib.len(), 40 + 16);
        assert_eq!(dib[40..44], [255, 0, 0, 255], "the last line is first: blue");
        let picture = from_dib(&dib).unwrap();
        assert_eq!(picture.size, (2, 2));
        assert_eq!(picture.png[1..4], *b"PNG");
        assert_eq!(to_dib(&picture.png).unwrap(), dib);
        let small = thumb(&picture.thumb).unwrap();
        assert_eq!(small.bgra_premul[..2], [0xFFFF_0000, 0xFF00_FF00]);
    }

    #[test]
    fn the_dots_start_after_the_masks_and_the_colours() {
        let start_of = |header: u32, bits: u16, compression: u32, used: u32| {
            let mut dib = vec![0u8; 4096];
            dib[..4].copy_from_slice(&header.to_le_bytes());
            dib[14..16].copy_from_slice(&bits.to_le_bytes());
            dib[16..20].copy_from_slice(&compression.to_le_bytes());
            dib[32..36].copy_from_slice(&used.to_le_bytes());
            let file = file_of_dib(&dib)?;
            Some(u32::from_le_bytes(*file[10..].first_chunk::<4>()?) - 14)
        };
        assert_eq!(start_of(40, 32, 0, 0), Some(40));
        assert_eq!(start_of(40, 32, 3, 0), Some(52));
        assert_eq!(start_of(124, 32, 3, 0), Some(124));
        assert_eq!(start_of(40, 8, 0, 0), Some(40 + 256 * 4));
        assert_eq!(start_of(40, 4, 0, 5), Some(40 + 5 * 4));
        assert_eq!(start_of(12, 24, 0, 0), None);
        assert_eq!(start_of(40, 32, 0, u32::MAX), None);
        assert_eq!(start_of(u32::MAX, 32, 0, 0), None);
    }

    #[test]
    fn what_is_no_picture_is_left_out() {
        with_com();
        assert!(from_png(b"not a picture".to_vec()).is_none());
        assert!(from_dib(&[]).is_none());
        assert!(from_dib(&[40, 0, 0, 0]).is_none());
        assert!(to_dib(&[]).is_none());
    }
}

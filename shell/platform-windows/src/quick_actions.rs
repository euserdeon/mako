//! What the Finder's Quick Actions do to pictures: turn them, make another kind of file of them and
//! put them in a PDF. A picture is never made worse on the way: turning a JPEG only says which way
//! up it is, and a PDF takes one as it is.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use finder_core::PictureFormat;
use shell_core::i18n::{fill, finder_strings};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatBmp, GUID_ContainerFormatJpeg, GUID_ContainerFormatPng,
    GUID_ContainerFormatTiff, GUID_WICPixelFormat8bppGray, GUID_WICPixelFormat24bppBGR,
    GUID_WICPixelFormat32bppBGRA, IWICBitmapFrameDecode, IWICBitmapFrameEncode, IWICBitmapSource,
    IWICImagingFactory, IWICMetadataBlockReader, IWICMetadataBlockWriter, WICBitmapEncoderNoCache,
    WICBitmapTransformRotate90, WICBitmapTransformRotate270, WICConvertBitmapSource,
    WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Storage::FileSystem::{REPLACE_FILE_FLAGS, ReplaceFileW};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, IStream, STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::core::{GUID, HSTRING, Interface, Result as WinResult, w};

use crate::app_kit::image::memory_stream;
use crate::desktop::files::free_name;
use crate::tracker::ComStaGuard;
use crate::wallpaper::{apply_exif_orientation, read_exif_orientation};

/// The longest side a page of a PDF may have, in points.
const LONGEST_PAGE: f64 = 14_400.0;

/// Why a picture could not be worked on.
#[derive(Debug)]
enum Trouble {
    /// It is not of a kind that can be.
    Unknown,
    Windows(windows::core::Error),
    Disk(std::io::Error),
}

impl From<windows::core::Error> for Trouble {
    fn from(why: windows::core::Error) -> Self {
        Self::Windows(why)
    }
}

impl From<std::io::Error> for Trouble {
    fn from(why: std::io::Error) -> Self {
        Self::Disk(why)
    }
}

impl Trouble {
    fn about(&self, path: &Path) -> String {
        let t = finder_strings();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match self {
            Self::Unknown => fill(t.picture_unknown, &[&name]),
            Self::Windows(why) => fill(t.picture_failed, &[&name, &why.message()]),
            Self::Disk(why) => fill(t.picture_failed, &[&name, why]),
        }
    }
}

/// Turns each picture a quarter, where it is.
pub fn turn(paths: &[PathBuf], to_the_right: bool) -> Result<(), String> {
    let _com = ComStaGuard::init();
    paths.iter().try_for_each(|path| turn_one(path, to_the_right).map_err(|why| why.about(path)))
}

/// Makes a file of another kind of each picture, next to it. Returns the last one.
pub fn convert(paths: &[PathBuf], to: PictureFormat) -> Result<PathBuf, String> {
    let _com = ComStaGuard::init();
    let mut last = PathBuf::new();
    for path in paths {
        last = convert_one(path, to).map_err(|why| why.about(path))?;
    }
    Ok(last)
}

/// Puts the pictures in a PDF, a page each, next to the first one.
pub fn make_pdf(paths: &[PathBuf]) -> Result<PathBuf, String> {
    let _com = ComStaGuard::init();
    let first = paths.first().map(PathBuf::as_path).unwrap_or(Path::new(""));
    let to = free_name(folder_of(first), &stem_of(first), ".pdf");
    let mut at = first;
    let mut write = || -> Result<(), Trouble> {
        let mut pdf = Pdf::new(BufWriter::new(File::create_new(&to)?), paths.len())?;
        for path in paths {
            at = path;
            pdf.add(&Page::of(path)?)?;
        }
        Ok(pdf.finish()?)
    };
    if let Err(why) = write() {
        // Half a document is none.
        let _ = std::fs::remove_file(&to);
        return Err(why.about(at));
    }
    Ok(to)
}

fn folder_of(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new(""))
}

fn stem_of(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

fn factory() -> WinResult<IWICImagingFactory> {
    // SAFETY: A plain COM object of this thread.
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// A picture read whole, so that its file is free again.
struct Picture {
    factory: IWICImagingFactory,
    frame: IWICBitmapFrameDecode,
    container: GUID,
    frames: u32,
    bytes: Vec<u8>,
}

impl Picture {
    fn read(path: &Path) -> Result<Self, Trouble> {
        let bytes = std::fs::read(path)?;
        let size = u32::try_from(bytes.len()).map_err(|_| Trouble::Unknown)?;
        let factory = factory()?;
        let stream = memory_stream().ok_or(Trouble::Unknown)?;
        // SAFETY: The stream has a copy of the bytes, and the frame holds on to the stream.
        unsafe {
            stream.Write(bytes.as_ptr().cast(), size, None).ok()?;
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let decoder = factory
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .map_err(|_| Trouble::Unknown)?;
            let (container, frames) = (decoder.GetContainerFormat()?, decoder.GetFrameCount()?);
            Ok(Self { frame: decoder.GetFrame(0)?, factory, container, frames, bytes })
        }
    }

    /// The picture the way up it is meant to be seen.
    fn upright(&self) -> Result<IWICBitmapSource, Trouble> {
        let way = read_exif_orientation(&self.frame);
        apply_exif_orientation(&self.factory, self.frame.cast()?, way).map_err(|_| Trouble::Unknown)
    }

    /// How many dots an inch has.
    fn density(&self) -> (f64, f64) {
        let (mut x, mut y) = (0.0, 0.0);
        // SAFETY: Two numbers of this function.
        let known = unsafe { self.frame.GetResolution(&mut x, &mut y) }.is_ok();
        let sound = |dpi: f64| (20.0..=4800.0).contains(&dpi);
        if known && sound(x) && sound(y) { (x, y) } else { (96.0, 96.0) }
    }

    /// The kind of dots the file has.
    fn format(&self) -> WinResult<GUID> {
        // SAFETY: Reads one value of the frame.
        unsafe { self.frame.GetPixelFormat() }
    }

    /// `source` as a file of the kind `container`, with this picture's colours and density.
    fn encode(
        &self,
        source: &IWICBitmapSource,
        container: &GUID,
        prepare: impl FnOnce(&IWICBitmapFrameEncode) -> WinResult<()>,
    ) -> Result<Vec<u8>, Trouble> {
        let stream = memory_stream().ok_or(Trouble::Unknown)?;
        // SAFETY: Objects made here on this thread, and numbers of this function.
        unsafe {
            let encoder = self.factory.CreateEncoder(container, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let mut frame = None;
            encoder.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
            let frame = frame.ok_or(Trouble::Unknown)?;
            frame.Initialize(None)?;
            let (mut width, mut height) = (0, 0);
            source.GetSize(&mut width, &mut height)?;
            frame.SetSize(width, height)?;
            let (x, y) = self.density();
            frame.SetResolution(x, y)?;
            let mut format = source.GetPixelFormat()?;
            frame.SetPixelFormat(&mut format)?;
            prepare(&frame)?;
            // The kind of file may not have such dots.
            let source = if format == source.GetPixelFormat()? {
                source.clone()
            } else {
                WICConvertBitmapSource(&format, source)?
            };
            frame.WriteSource(&source, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
        }
        Ok(bytes_of(&stream)?)
    }

    /// Its colour profile goes along.
    fn with_colours(&self, frame: &IWICBitmapFrameEncode) -> WinResult<()> {
        let mut count = 0;
        // SAFETY: The first call only counts; the second fills as many as were made for it.
        unsafe {
            if self.frame.GetColorContexts(&mut [], &mut count).is_err() || count == 0 {
                return Ok(());
            }
            let made: WinResult<Vec<_>> =
                (0..count).map(|_| self.factory.CreateColorContext().map(Some)).collect();
            let mut made = made?;
            if self.frame.GetColorContexts(&mut made, &mut count).is_ok() {
                // Some kinds of file have no place for one, and are shown as they are.
                let _ = frame.SetColorContexts(&made);
            }
        }
        Ok(())
    }
}

fn bytes_of(stream: &IStream) -> WinResult<Vec<u8>> {
    let mut length = 0u64;
    // SAFETY: The buffer is as long as it is said to be.
    unsafe {
        stream.Seek(0, STREAM_SEEK_END, Some(&mut length))?;
        stream.Seek(0, STREAM_SEEK_SET, None)?;
        let mut bytes = vec![0u8; length as usize];
        let mut read = 0;
        stream.Read(bytes.as_mut_ptr().cast(), length as u32, Some(&mut read)).ok()?;
        bytes.truncate(read as usize);
        Ok(bytes)
    }
}

/// The way up a picture is said to be once it is turned a quarter.
fn turned(orientation: u16, to_the_right: bool) -> u16 {
    // Each is followed by itself a quarter to the right.
    const ROUNDS: [[u16; 4]; 2] = [[1, 6, 3, 8], [2, 7, 4, 5]];
    let round = &ROUNDS[usize::from(ROUNDS[1].contains(&orientation))];
    let at = round.iter().position(|&one| one == orientation).unwrap_or(0);
    round[(at + if to_the_right { 1 } else { 3 }) % 4]
}

fn turn_one(path: &Path, to_the_right: bool) -> Result<(), Trouble> {
    let picture = Picture::read(path)?;
    let bytes = if picture.container == GUID_ContainerFormatJpeg {
        let way = turned(read_exif_orientation(&picture.frame), to_the_right);
        picture.encode(&picture.frame.cast()?, &GUID_ContainerFormatJpeg, |frame| {
            // SAFETY: Copies what the file says of itself, and then says the one thing anew.
            unsafe {
                let (all, copy): (IWICMetadataBlockReader, IWICMetadataBlockWriter) =
                    (picture.frame.cast()?, frame.cast()?);
                copy.InitializeFromBlockReader(&all)?;
                let words = frame.GetMetadataQueryWriter()?;
                words.SetMetadataByName(w!("/app1/ifd/{ushort=274}"), &PROPVARIANT::from(way))
            }
        })?
    } else if [GUID_ContainerFormatPng, GUID_ContainerFormatBmp, GUID_ContainerFormatTiff]
        .contains(&picture.container)
        && picture.frames == 1
    {
        let quarter = if to_the_right { WICBitmapTransformRotate90 } else { WICBitmapTransformRotate270 };
        // SAFETY: Objects made here on this thread.
        let source: IWICBitmapSource = unsafe {
            let rotator = picture.factory.CreateBitmapFlipRotator()?;
            rotator.Initialize(&picture.upright()?, quarter)?;
            rotator.cast()?
        };
        // Dots that name a colour in a list are written as colours.
        // SAFETY: Reads one value, and converts what was made above.
        let source = unsafe {
            let bits = bits_of(&picture.factory, &source.GetPixelFormat()?)?;
            if bits <= 8 && source.GetPixelFormat()? != GUID_WICPixelFormat8bppGray {
                WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, &source)?
            } else {
                source
            }
        };
        picture.encode(&source, &picture.container, |frame| picture.with_colours(frame))?
    } else {
        return Err(Trouble::Unknown);
    };
    replace(path, &bytes)
}

fn bits_of(factory: &IWICImagingFactory, format: &GUID) -> WinResult<u32> {
    use windows::Win32::Graphics::Imaging::IWICPixelFormatInfo;
    // SAFETY: Reads what Windows knows of a kind of dots.
    unsafe { factory.CreateComponentInfo(format)?.cast::<IWICPixelFormatInfo>()?.GetBitsPerPixel() }
}

/// Has `path` hold `bytes`: all of them or, when something goes wrong, what it had.
fn replace(path: &Path, bytes: &[u8]) -> Result<(), Trouble> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let beside = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let wrote = File::create_new(&beside).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let (old, new) = (HSTRING::from(path.as_os_str()), HSTRING::from(beside.as_os_str()));
    let done = wrote.map_err(Trouble::from).and_then(|()| {
        // SAFETY: Both names outlive the call. The file keeps its dates, rights and streams.
        Ok(unsafe { ReplaceFileW(&old, &new, None, REPLACE_FILE_FLAGS(0), None, None) }?)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done
}

/// The dots of `source`, four bytes each, and whether none lets anything through.
fn dots_of(source: &IWICBitmapSource) -> Result<(u32, u32, Vec<u8>, bool), Trouble> {
    let (mut width, mut height) = (0u32, 0u32);
    // SAFETY: The buffer has a row of four bytes a dot for each row of the picture.
    unsafe {
        source.GetSize(&mut width, &mut height)?;
        let size = u64::from(width) * u64::from(height) * 4;
        let size = usize::try_from(size).ok().filter(|&size| size > 0 && size <= u32::MAX as usize);
        let mut dots = vec![0u8; size.ok_or(Trouble::Unknown)?];
        let source = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, source)?;
        source.CopyPixels(std::ptr::null(), width * 4, &mut dots)?;
        let solid = dots.as_chunks::<4>().0.iter().all(|dot| dot[3] == 255);
        Ok((width, height, dots, solid))
    }
}

/// `source` on white paper, with nothing to see through.
fn on_paper(factory: &IWICImagingFactory, source: &IWICBitmapSource) -> Result<IWICBitmapSource, Trouble> {
    let (width, height, mut dots, solid) = dots_of(source)?;
    if !solid {
        for dot in dots.as_chunks_mut::<4>().0 {
            let alpha = u32::from(dot[3]);
            for ink in &mut dot[..3] {
                *ink = ((u32::from(*ink) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
            }
            dot[3] = 255;
        }
    }
    // SAFETY: The bitmap copies the dots, which are as many as it is told.
    unsafe {
        let bitmap =
            factory.CreateBitmapFromMemory(width, height, &GUID_WICPixelFormat32bppBGRA, width * 4, &dots)?;
        Ok(WICConvertBitmapSource(&GUID_WICPixelFormat24bppBGR, &bitmap)?)
    }
}

fn convert_one(path: &Path, to: PictureFormat) -> Result<PathBuf, Trouble> {
    let picture = Picture::read(path)?;
    let source = picture.upright()?;
    let (source, container) = match to {
        PictureFormat::Jpeg => (on_paper(&picture.factory, &source)?, GUID_ContainerFormatJpeg),
        PictureFormat::Png => {
            let format = if dots_of(&source)?.3 { GUID_WICPixelFormat24bppBGR } else { GUID_WICPixelFormat32bppBGRA };
            // SAFETY: Converts what was made above.
            (unsafe { WICConvertBitmapSource(&format, &source) }?, GUID_ContainerFormatPng)
        }
    };
    let bytes = picture.encode(&source, &container, |frame| picture.with_colours(frame))?;
    let made = free_name(folder_of(path), &stem_of(path), to.extension());
    File::create_new(&made)?.write_all(&bytes)?;
    Ok(made)
}

/// A picture as a page has it.
struct Page {
    width: u32,
    height: u32,
    density: (f64, f64),
    /// How its bytes are read, as a PDF says it.
    read_as: String,
    bytes: Vec<u8>,
    /// How far it is turned to the right when it is shown.
    turned: u16,
}

impl Page {
    fn of(path: &Path) -> Result<Self, Trouble> {
        let picture = Picture::read(path)?;
        let (mut width, mut height) = (0, 0);
        let turned = match read_exif_orientation(&picture.frame) {
            1 => Some(0),
            6 => Some(90),
            3 => Some(180),
            8 => Some(270),
            _ => None,
        };
        let format = picture.format()?;
        let colours = [(GUID_WICPixelFormat24bppBGR, "DeviceRGB"), (GUID_WICPixelFormat8bppGray, "DeviceGray")]
            .into_iter()
            .find_map(|(one, colours)| (one == format).then_some(colours));
        if picture.container == GUID_ContainerFormatJpeg
            && let (Some(turned), Some(colours)) = (turned, colours)
        {
            // SAFETY: Two numbers of this function.
            unsafe { picture.frame.GetSize(&mut width, &mut height) }?;
            let (density, bytes) = (picture.density(), picture.bytes);
            let read_as = format!("/ColorSpace /{colours} /Filter /DCTDecode");
            return Ok(Self { width, height, density, read_as, bytes, turned });
        }
        let paper = on_paper(&picture.factory, &picture.upright()?)?;
        // SAFETY: Two numbers of this function.
        unsafe { paper.GetSize(&mut width, &mut height) }?;
        // The dots of a PNG are written as a PDF has them.
        let png = picture.encode(&paper, &GUID_ContainerFormatPng, |_| Ok(()))?;
        Ok(Self {
            width,
            height,
            density: picture.density(),
            read_as: format!(
                "/ColorSpace /DeviceRGB /Filter /FlateDecode \
                 /DecodeParms << /Predictor 15 /Colors 3 /BitsPerComponent 8 /Columns {width} >>"
            ),
            bytes: dots_of_png(&png).ok_or(Trouble::Unknown)?,
            turned: 0,
        })
    }

    /// In points: as large as the picture says it is.
    fn size(&self) -> (f64, f64) {
        let of = |dots: u32, dpi: f64| f64::from(dots) * 72.0 / dpi;
        let (width, height) = (of(self.width, self.density.0), of(self.height, self.density.1));
        let k = (LONGEST_PAGE / width.max(height)).min(1.0);
        ((width * k).max(1.0), (height * k).max(1.0))
    }
}

/// What a PNG file of three plain colours has in its `IDAT` parts, one after another.
fn dots_of_png(png: &[u8]) -> Option<Vec<u8>> {
    let mut rest = png.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut dots = Vec::with_capacity(png.len());
    loop {
        let length = u32::from_be_bytes(*rest.first_chunk::<4>()?) as usize;
        let (kind, body) = (rest.get(4..8)?, rest.get(8..8 + length)?);
        match kind {
            // Eight bits, three colours, and rows in their order.
            b"IHDR" if body.get(8..)? != [8, 2, 0, 0, 0] => return None,
            b"IDAT" => dots.extend_from_slice(body),
            b"IEND" => return (!dots.is_empty()).then_some(dots),
            _ => {}
        }
        rest = rest.get(12 + length..)?;
    }
}

/// A PDF being written, whose pages have a picture each.
struct Pdf<W: Write> {
    to: W,
    at: u64,
    /// Where each object starts.
    starts: Vec<u64>,
}

impl<W: Write> Pdf<W> {
    fn new(to: W, pages: usize) -> std::io::Result<Self> {
        let mut pdf = Self { to, at: 0, starts: Vec::new() };
        pdf.put(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
        pdf.object(b"<< /Type /Catalog /Pages 2 0 R >>", None)?;
        // A page, what it draws and its picture are three objects.
        let kids: Vec<_> = (0..pages).map(|page| format!("{} 0 R", 3 + page * 3)).collect();
        let kids = format!("<< /Type /Pages /Count {pages} /Kids [{}] >>", kids.join(" "));
        pdf.object(kids.as_bytes(), None)?;
        Ok(pdf)
    }

    fn put(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.at += bytes.len() as u64;
        self.to.write_all(bytes)
    }

    fn object(&mut self, says: &[u8], holds: Option<&[u8]>) -> std::io::Result<()> {
        self.starts.push(self.at);
        self.put(format!("{} 0 obj\n", self.starts.len()).as_bytes())?;
        self.put(says)?;
        if let Some(bytes) = holds {
            self.put(b"\nstream\n")?;
            self.put(bytes)?;
            self.put(b"\nendstream")?;
        }
        self.put(b"\nendobj\n")
    }

    fn add(&mut self, page: &Page) -> std::io::Result<()> {
        let this = self.starts.len() + 1;
        let (width, height) = page.size();
        let says = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width:.2} {height:.2}] /Rotate {} \
             /Resources << /XObject << /P {} 0 R >> >> /Contents {} 0 R >>",
            page.turned,
            this + 2,
            this + 1
        );
        self.object(says.as_bytes(), None)?;
        let draws = format!("q {width:.2} 0 0 {height:.2} 0 0 cm /P Do Q");
        self.object(format!("<< /Length {} >>", draws.len()).as_bytes(), Some(draws.as_bytes()))?;
        let picture = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /BitsPerComponent 8 {} /Length {} >>",
            page.width,
            page.height,
            page.read_as,
            page.bytes.len()
        );
        self.object(picture.as_bytes(), Some(&page.bytes))
    }

    fn finish(mut self) -> std::io::Result<()> {
        let (table, count) = (self.at, self.starts.len() + 1);
        let mut end = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for start in &self.starts {
            end += &format!("{start:010} 00000 n \n");
        }
        end += &format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n");
        self.put(end.as_bytes())?;
        self.to.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own, that goes when it is done with.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            let place = std::env::temp_dir().join(format!("mako-pictures-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&place).unwrap();
            Self(place)
        }

        /// A picture 48 dots wide and 32 tall: red, green, blue and see-through quarters.
        fn picture(&self, name: &str, container: &GUID, clear: bool) -> PathBuf {
            let (width, height) = (48u32, 32u32);
            let dot = |at: u32| match (at % width < width / 2, at / width < height / 2) {
                (true, true) => [0, 0, 255, 255],
                (false, true) => [0, 255, 0, 255],
                (true, false) => [255, 0, 0, 255],
                (false, false) => [0, 0, 0, if clear { 0 } else { 255 }],
            };
            let dots: Vec<u8> = (0..width * height).flat_map(dot).collect();
            let factory = factory().unwrap();
            // SAFETY: The bitmap copies the dots, which are as many as it is told.
            let source: IWICBitmapSource = unsafe {
                let format = GUID_WICPixelFormat32bppBGRA;
                factory.CreateBitmapFromMemory(width, height, &format, width * 4, &dots).unwrap().cast().unwrap()
            };
            let format = if clear { GUID_WICPixelFormat32bppBGRA } else { GUID_WICPixelFormat24bppBGR };
            // SAFETY: As above.
            let source = unsafe { WICConvertBitmapSource(&format, &source) }.unwrap();
            // Any picture will do to encode another.
            let stream = memory_stream().unwrap();
            // SAFETY: Objects made here.
            unsafe {
                let encoder = factory.CreateEncoder(container, std::ptr::null()).unwrap();
                encoder.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
                let mut frame = None;
                encoder.CreateNewFrame(&mut frame, std::ptr::null_mut()).unwrap();
                let frame = frame.unwrap();
                frame.Initialize(None).unwrap();
                frame.SetSize(width, height).unwrap();
                frame.SetResolution(144.0, 144.0).unwrap();
                let mut format = format;
                frame.SetPixelFormat(&mut format).unwrap();
                frame.WriteSource(&source, std::ptr::null()).unwrap();
                frame.Commit().unwrap();
                encoder.Commit().unwrap();
            }
            let path = self.0.join(name);
            std::fs::write(&path, bytes_of(&stream).unwrap()).unwrap();
            path
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The size a picture is seen at and the dots in the middle of its quarters, in reading order.
    fn seen(path: &Path) -> (u32, u32, [[u8; 4]; 4]) {
        let (width, height, dots, _) = dots_of(&Picture::read(path).unwrap().upright().unwrap()).unwrap();
        let at = |x: u32, y: u32| *dots[((y * width + x) * 4) as usize..].first_chunk::<4>().unwrap();
        let (l, r, t, b) = (width / 4, width * 3 / 4, height / 4, height * 3 / 4);
        (width, height, [at(l, t), at(r, t), at(l, b), at(r, b)])
    }

    /// Which quarter is of which colour, whatever a JPEG did to them: r, g, b or k.
    fn colours(path: &Path) -> String {
        let name = |dot: &[u8; 4]| match dot.map(|part| part > 128) {
            [false, false, true, _] => 'r',
            [false, true, false, _] => 'g',
            [true, false, false, _] => 'b',
            [false, false, false, _] => 'k',
            _ => 'w',
        };
        seen(path).2.iter().map(name).collect()
    }

    #[test]
    fn a_picture_is_turned_and_comes_back_as_it_was() {
        let _com = ComStaGuard::init();
        let place = Place::new("turn");
        for (name, container) in [
            ("a.jpg", GUID_ContainerFormatJpeg),
            ("a.png", GUID_ContainerFormatPng),
            ("a.bmp", GUID_ContainerFormatBmp),
            ("a.tif", GUID_ContainerFormatTiff),
        ] {
            let path = place.picture(name, &container, false);
            let before = seen(&path);
            assert_eq!(colours(&path), "rgbk", "{name}");
            turn(std::slice::from_ref(&path), true).unwrap();
            assert_eq!((seen(&path).0, seen(&path).1, colours(&path)), (32, 48, "brkg".into()), "{name}");
            for _ in 0..3 {
                turn(std::slice::from_ref(&path), true).unwrap();
            }
            assert_eq!(seen(&path), before, "{name} loses nothing, dot by dot");
            turn(std::slice::from_ref(&path), false).unwrap();
            assert_eq!(colours(&path), "gkrb", "{name}");
        }
        let left: Vec<_> = std::fs::read_dir(&place.0).unwrap().flatten().map(|file| file.file_name()).collect();
        assert_eq!(left.len(), 4, "nothing else is left there: {left:?}");
    }

    #[test]
    fn every_way_up_turns_to_the_next_and_back() {
        for way in 1..=8 {
            assert_eq!(turned(turned(way, true), false), way);
            assert_eq!((0..4).fold(way, |way, _| turned(way, true)), way);
        }
        assert_eq!((turned(1, true), turned(1, false), turned(9, true)), (6, 8, 6));
    }

    #[test]
    fn what_is_seen_through_is_white_on_paper_and_stays_so_in_a_png() {
        let _com = ComStaGuard::init();
        let place = Place::new("convert");
        let path = place.picture("a.png", &GUID_ContainerFormatPng, true);
        let paths = std::slice::from_ref(&path);
        let jpeg = convert(paths, PictureFormat::Jpeg).unwrap();
        assert_eq!((jpeg.file_name().unwrap().to_str(), colours(&jpeg)), (Some("a.jpg"), "rgbw".into()));
        let png = convert(paths, PictureFormat::Png).unwrap();
        assert_eq!(png.file_name().unwrap().to_str(), Some("a 2.png"));
        assert_eq!(seen(&png), seen(&path));
    }

    #[test]
    fn a_pdf_has_a_page_for_each_and_finds_its_parts() {
        let _com = ComStaGuard::init();
        let place = Place::new("pdf");
        let photo = place.picture("a.jpg", &GUID_ContainerFormatJpeg, false);
        turn(std::slice::from_ref(&photo), true).unwrap();
        let clear = place.picture("b.png", &GUID_ContainerFormatPng, true);
        let pdf = std::fs::read(make_pdf(&[photo.clone(), clear]).unwrap()).unwrap();
        let text = String::from_utf8_lossy(&pdf);
        for part in ["/Count 2", "/MediaBox [0 0 24.00 16.00] /Rotate 90", "/DCTDecode", "/Predictor 15"] {
            assert!(text.contains(part), "{part}");
        }
        let photo = std::fs::read(photo).unwrap();
        assert!(pdf.windows(photo.len()).any(|part| part == photo), "the photo is there as it is");
        // Each object is where the table says.
        let tail = String::from_utf8_lossy(&pdf[pdf.len() - 260..]).into_owned();
        let starts: Vec<usize> =
            tail.lines().filter_map(|line| line.strip_suffix(" 00000 n ")?.parse().ok()).collect();
        assert_eq!(starts.len(), 8);
        for (at, start) in starts.iter().enumerate() {
            assert!(pdf[*start..].starts_with(format!("{} 0 obj", at + 1).as_bytes()));
        }
    }

    #[test]
    fn what_is_no_picture_is_left_alone_and_said_so() {
        let place = Place::new("not");
        let path = place.0.join("a.jpg");
        std::fs::write(&path, "words").unwrap();
        let paths = std::slice::from_ref(&path);
        assert!(turn(paths, true).unwrap_err().contains("a.jpg"));
        assert!(convert(paths, PictureFormat::Png).is_err());
        assert!(make_pdf(paths).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "words");
        assert_eq!(std::fs::read_dir(&place.0).unwrap().count(), 1);
    }
}

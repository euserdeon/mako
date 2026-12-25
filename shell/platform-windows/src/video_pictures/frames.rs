//! The frames of a video file, small, as Media Foundation reads them: it comes with Windows, and
//! so do most of its decoders. A file it cannot read has no frames, and keeps the icon of its kind.

use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use shell_core::IconBitmap;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice,
    ID3D11Multithread,
};
use windows::Win32::Media::MediaFoundation::{
    IMF2DBuffer, IMFAttributes, IMFDXGIDeviceManager, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader,
    MF_BYTESTREAM_ORIGIN_NAME, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_MT_VIDEO_ROTATION, MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
    MF_PD_DURATION, MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_D3D_MANAGER,
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, MF_SOURCE_READER_FIRST_VIDEO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED, MF_SOURCE_READERF_ENDOFSTREAM,
    MF_SOURCE_READERF_ERROR, MFMediaType_Video, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_RGB32, MFVideoFormat_VP90, MFVideoInterlace_Progressive, MF_XVP_DISABLE_FRC,
};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{STGM_READ, STGM_SHARE_DENY_NONE};
use windows::Win32::UI::Shell::SHCreateStreamOnFileEx;
use windows::core::{Error, GUID, HSTRING, Interface, Result};

use super::media::Media;

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
/// Media Foundation counts time in tenths of a microsecond.
const TICKS_PER_MICRO: u64 = 10;
/// How many times in a row a file may answer with no picture before it is given up.
const MOST_EMPTY_READS: u32 = 400;
/// The pixels of a frame, from which the processor takes close to a gigabyte to decode it.
const LARGE: u64 = 1920 * 1200;

/// One picture of a film, and when it is shown.
pub(super) struct Frame {
    pub(super) picture: IconBitmap,
    pub(super) at: Duration,
}

/// What a read gave.
pub(super) enum Read {
    Frame(Frame),
    End,
    Failed,
}

/// What a film is read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    /// One picture of it.
    Still,
    Playing,
}

/// Who decodes the frames.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Decoder {
    Processor,
    Card,
}

/// A film being read. Its file stays open, and can be renamed and deleted all the same.
pub(super) struct Video {
    reader: IMFSourceReader,
    /// Of the frames as they are read.
    size: (u32, u32),
    /// Of the film itself, as it is shown.
    pub(super) natural: (u32, u32),
    duration: Option<Duration>,
    /// Whether it is of a kind that graphics cards decode, and how many pixels a frame has.
    is_for_cards: bool,
    pixels: u64,
}

impl Video {
    /// Opens the film at `path` for frames of `most` pixels, wide and high, or less, and finds
    /// the one that tells best what it is. `next` goes on from there.
    pub(super) fn open(path: &Path, most: (u32, u32), purpose: Purpose, media: &Media) -> Option<(Self, Frame)> {
        if !is_here(path) {
            return None;
        }
        let mut by_processor = Self::open_with(path, most, media, None).ok()?;
        for decoder in decoders(purpose, by_processor.is_for_cards, by_processor.pixels) {
            let opened = match decoder {
                Decoder::Processor => return by_processor.telling().map(|frame| (by_processor, frame)),
                Decoder::Card => graphics_card(media).and_then(|card| Self::open_with(path, most, media, Some(&card))),
            };
            // A card refuses some films only once it is given one of their frames.
            if let Ok(mut video) = opened
                && let Some(frame) = video.telling()
            {
                return Some((video, frame));
            }
        }
        None
    }

    fn open_with(path: &Path, most: (u32, u32), media: &Media, card: Option<&IMFDXGIDeviceManager>) -> Result<Self> {
        let name = HSTRING::from(path);
        let mode = (STGM_READ | STGM_SHARE_DENY_NONE).0;
        // SAFETY: Plain calls with values that live through them. The stream keeps the file.
        unsafe {
            let file = SHCreateStreamOnFileEx(&name, mode, FILE_ATTRIBUTE_NORMAL.0, false, None)?;
            let bytes = media.bytes_of(&file)?;
            // Some formats are told by the name alone.
            bytes.cast::<IMFAttributes>()?.SetString(&MF_BYTESTREAM_ORIGIN_NAME, &name)?;
            let asked = media.attributes(4)?;
            // It makes the frames small, upright, square in their pixels and of a bitmap's colours.
            asked.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            // Each frame as it is in the file: Windows takes every WebM for one of 15 a second.
            asked.SetUINT32(&MF_XVP_DISABLE_FRC, 1)?;
            if let Some(card) = card {
                asked.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, card)?;
                asked.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            }
            let reader = media.reader(&bytes, &asked)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;

            let native = reader.GetNativeMediaType(VIDEO, 0)?;
            let kept = pair(&native, &MF_MT_FRAME_SIZE).ok_or_else(Error::empty)?;
            let shape = pair(&native, &MF_MT_PIXEL_ASPECT_RATIO).unwrap_or((1, 1));
            // A phone held upright films lying down, and says so.
            let is_on_its_side = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0) / 90 % 2 == 1;
            let natural = shown_size(kept, shape, is_on_its_side);
            let size = size_within(natural, most);
            let wanted = media.media_type()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            wanted.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            wanted.SetUINT64(&MF_MT_FRAME_SIZE, u64::from(size.0) << 32 | u64::from(size.1))?;
            wanted.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1 << 32 | 1)?;
            wanted.SetUINT32(&MF_MT_VIDEO_ROTATION, 0)?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted)?;

            let long = reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION);
            let duration = long.ok().and_then(|long| u64::try_from(&long).ok()).filter(|&ticks| ticks > 0);
            let kind = native.GetGUID(&MF_MT_SUBTYPE).unwrap_or_default();
            Ok(Self {
                reader,
                size,
                natural,
                duration: duration.map(of_ticks),
                is_for_cards: [MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_VP90, MFVideoFormat_AV1].contains(&kind),
                pixels: u64::from(kept.0) * u64::from(kept.1),
            })
        }
    }

    /// Goes to the last whole picture before `at`, from which `next` goes on.
    pub(super) fn go_to(&self, at: Duration) -> bool {
        let ticks = i64::try_from(at.as_micros() * u128::from(TICKS_PER_MICRO)).unwrap_or(0);
        // SAFETY: Both live through the call; no format means plain time.
        unsafe { self.reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(ticks)) }.is_ok()
    }

    /// The next frame, as it comes.
    pub(super) fn next(&mut self) -> Read {
        for _ in 0..MOST_EMPTY_READS {
            let (mut flags, mut ticks, mut sample) = (0u32, 0i64, None);
            // SAFETY: Writes to these three, which live through the call.
            let read = unsafe {
                let (flags, ticks) = (Some(&raw mut flags), Some(&raw mut ticks));
                self.reader.ReadSample(VIDEO, 0, None, flags, ticks, Some(&raw mut sample))
            };
            let has = |flag: i32| flags & flag as u32 != 0;
            if read.is_err() || has(MF_SOURCE_READERF_ERROR.0) {
                return Read::Failed;
            }
            if has(MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) && !self.measure_again() {
                return Read::Failed;
            }
            if let Some(sample) = sample {
                let at = of_ticks(u64::try_from(ticks).unwrap_or(0));
                return self.picture_of(&sample).map_or(Read::Failed, |picture| Read::Frame(Frame { picture, at }));
            }
            if has(MF_SOURCE_READERF_ENDOFSTREAM.0) {
                return Read::End;
            }
        }
        Read::Failed
    }

    /// A frame a little into the film, or further when that one is as good as black.
    fn telling(&mut self) -> Option<Frame> {
        const PLACES: [f64; 4] = [0.1, 0.3, 0.5, 0.75];
        let long = self.duration.unwrap_or_default();
        for at in PLACES.map(|place| long.mul_f64(place)) {
            if at.is_zero() || !self.go_to(at) {
                break;
            }
            match self.next() {
                Read::Frame(frame) if !is_dark(&frame.picture) => return Some(frame),
                Read::Frame(_) | Read::End => {}
                Read::Failed => break,
            }
        }
        // The start, then: of one that is black all through, or so short that every place comes
        // after its last frame. One of unknown length is there already.
        if !long.is_zero() {
            self.go_to(Duration::ZERO);
        }
        match self.next() {
            Read::Frame(frame) => Some(frame),
            Read::End | Read::Failed => None,
        }
    }

    /// The size the frames come in, after they changed it.
    fn measure_again(&mut self) -> bool {
        // SAFETY: A plain call.
        let now = unsafe { self.reader.GetCurrentMediaType(VIDEO) };
        let Some(size) = now.ok().and_then(|now| pair(&now, &MF_MT_FRAME_SIZE)) else {
            return false;
        };
        self.size = size;
        true
    }

    fn picture_of(&self, sample: &IMFSample) -> Option<IconBitmap> {
        // SAFETY: A plain call.
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.ok()?;
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let mut pixels = Vec::with_capacity(width * height);
        let mut take = |first: *const u8, pitch: isize| {
            for y in 0..height as isize {
                // SAFETY: The buffer is locked and has `height` lines of `width` pixels, `pitch`
                // bytes from one to the next, as whoever calls this checked.
                let line = unsafe { std::slice::from_raw_parts(first.offset(y * pitch).cast::<u32>(), width) };
                pixels.extend(line.iter().map(|px| px | 0xFF00_0000));
            }
        };
        let is_taken = self.lines_of(&buffer, &mut take);
        (is_taken && pixels.len() == width * height).then(|| IconBitmap::new(self.size.0, self.size.1, pixels))
    }

    /// Hands `take` the first line of `buffer`, and how far the next is, while it is locked.
    fn lines_of(&self, buffer: &IMFMediaBuffer, take: &mut dyn FnMut(*const u8, isize)) -> bool {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        // SAFETY: Locked before it is read, for no longer than that, and read no further than it
        // says it is long.
        unsafe {
            let long = buffer.GetCurrentLength().unwrap_or(0) as usize;
            if let Ok(plane) = buffer.cast::<IMF2DBuffer>() {
                let (mut first, mut pitch) = (std::ptr::null_mut(), 0i32);
                if plane.Lock2D(&raw mut first, &raw mut pitch).is_ok() {
                    let fits = !first.is_null() && pitch.unsigned_abs() as usize >= width * 4 && long >= width * 4 * height;
                    if fits {
                        take(first, pitch as isize);
                    }
                    let _ = plane.Unlock2D();
                    return fits;
                }
            }
            let (mut first, mut long) = (std::ptr::null_mut(), 0u32);
            if buffer.Lock(&raw mut first, None, Some(&raw mut long)).is_err() {
                return false;
            }
            let now = self.reader.GetCurrentMediaType(VIDEO);
            let stride = now.and_then(|now| now.GetUINT32(&MF_MT_DEFAULT_STRIDE)).map_or(width as i32 * 4, |s| s as i32);
            let line = stride.unsigned_abs() as usize;
            let fits = !first.is_null() && line >= width * 4 && line * height <= long as usize;
            if fits {
                // Kept from the bottom up when it is less than none.
                let top = if stride < 0 { first.add(line * (height - 1)) } else { first };
                take(top, stride as isize);
            }
            let _ = buffer.Unlock();
            fits
        }
    }
}

/// Who to ask for the frames, in order. The card is slower to start with, and does the rest with
/// a tenth of the work; some old kinds of film take it seconds.
fn decoders(purpose: Purpose, is_for_cards: bool, pixels: u64) -> &'static [Decoder] {
    let is_large = pixels > LARGE;
    match purpose {
        Purpose::Still if is_large && is_for_cards => &[Decoder::Card, Decoder::Processor],
        Purpose::Still => &[Decoder::Processor],
        // The processor cannot keep up with one as large as that, nor should it have to.
        Purpose::Playing if is_large => &[Decoder::Card],
        Purpose::Playing if is_for_cards => &[Decoder::Card, Decoder::Processor],
        Purpose::Playing => &[Decoder::Processor],
    }
}

fn graphics_card(media: &Media) -> Result<IMFDXGIDeviceManager> {
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    let mut device = None;
    // SAFETY: Plain calls that write to values that live through them.
    unsafe {
        let (kind, module) = (D3D_DRIVER_TYPE_HARDWARE, Default::default());
        D3D11CreateDevice(None, kind, module, flags, None, D3D11_SDK_VERSION, Some(&raw mut device), None, None)?;
        let device = device.ok_or_else(Error::empty)?;
        // Media Foundation uses it from threads of its own.
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        let (manager, token) = media.device_manager()?;
        manager.ResetDevice(&device, token)?;
        Ok(manager)
    }
}

/// Whether the file is on this computer: one kept by a cloud would be fetched whole to be read.
fn is_here(path: &Path) -> bool {
    let away = FILE_ATTRIBUTE_OFFLINE.0 | FILE_ATTRIBUTE_RECALL_ON_OPEN.0 | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0;
    std::fs::metadata(path).is_ok_and(|file| file.is_file() && file.len() > 0 && file.file_attributes() & away == 0)
}

fn of_ticks(ticks: u64) -> Duration {
    Duration::from_micros(ticks / TICKS_PER_MICRO)
}

/// Two numbers kept as one.
fn pair(of: &IMFMediaType, key: &GUID) -> Option<(u32, u32)> {
    // SAFETY: A plain call.
    let both = unsafe { of.GetUINT64(key) }.ok()?;
    let pair = ((both >> 32) as u32, both as u32);
    (pair.0 > 0 && pair.1 > 0).then_some(pair)
}

/// How large a frame of `size` is shown, its pixels `shape` wide by high.
fn shown_size(size: (u32, u32), shape: (u32, u32), is_on_its_side: bool) -> (u32, u32) {
    let wide = f64::from(size.0) * f64::from(shape.0) / f64::from(shape.1);
    let wide = wide.round().clamp(1.0, 65_536.0) as u32;
    if is_on_its_side { (size.1, wide) } else { (wide, size.1) }
}

/// `size` in a box of `most`, no larger than it is.
fn size_within(size: (u32, u32), most: (u32, u32)) -> (u32, u32) {
    let scale = |of: u32, most: u32| f64::from(most) / f64::from(of);
    let scale = scale(size.0, most.0).min(scale(size.1, most.1)).min(1.0);
    // Decoders count colour in twos.
    let even = |side: u32| ((f64::from(side) * scale / 2.0).round() as u32 * 2).max(2);
    let within = (even(size.0), even(size.1));
    // A box of the film's own shape, but for what was rounded, is filled: the frames are shown there
    // as they are, and not made to fit it one by one.
    let is_filled = |side: u32, most: u32, of: u32| side.abs_diff(most) <= 4 && most.is_multiple_of(2) && most <= of;
    if is_filled(within.0, most.0, size.0) && is_filled(within.1, most.1, size.1) { most } else { within }
}

/// Whether next to nothing is seen on `picture`.
fn is_dark(picture: &IconBitmap) -> bool {
    /// Of 255: darker than this is black, as films have it.
    const BLACK: u32 = 40;
    let is_lit = |px: &&u32| (**px >> 16 & 0xFF).max(**px >> 8 & 0xFF).max(**px & 0xFF) > BLACK;
    let lit = picture.bgra_premul.iter().filter(is_lit).count();
    lit * 20 < picture.bgra_premul.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_film_is_shown_in_its_own_shape_and_no_larger_than_it_is() {
        assert_eq!(size_within((1920, 1080), (256, 256)), (256, 144));
        assert_eq!(size_within((1080, 1920), (256, 256)), (144, 256));
        assert_eq!(size_within((1920, 1080), (1280, 400)), (712, 400), "the box is not a square");
        assert_eq!(size_within((160, 120), (256, 256)), (160, 120));
        assert_eq!(size_within((4000, 2), (256, 256)), (256, 2), "one line high still has a height");

        assert_eq!(shown_size((720, 576), (64, 45), false), (1024, 576), "pixels wider than high");
        assert_eq!(shown_size((1920, 1080), (1, 1), true), (1080, 1920), "filmed with the phone upright");
    }

    #[test]
    fn the_frames_of_quick_look_come_in_the_size_they_are_shown_in() {
        use finder_render::quick_look::film_rect;
        use mako_ui::geom::RectF;

        for natural in [(1280, 720), (1920, 1080), (3840, 2160), (1080, 1920), (640, 480), (1920, 804), (853, 480), (90, 90)] {
            let still = size_within(natural, (882, 483));
            let still = IconBitmap::new(still.0, still.1, vec![0; (still.0 * still.1) as usize]);
            for step in 0..200u32 {
                let room = RectF::new(10.0, 20.0, 300.0 + step as f32 * 3.7, 200.0 + step as f32 * 1.3);
                let at = film_rect(&still, room, 0.0);
                assert!(at.x >= room.x - 1.0 && at.right() <= room.right() + 1.0 && at.height <= room.height + 1.0);
                let shown = (at.width as u32, at.height as u32);
                assert_eq!(size_within(natural, shown), shown, "{natural:?} in {room:?}");
            }
        }
        assert_eq!(size_within((100, 100), (102, 102)), (100, 100), "none is made larger than it is");
    }

    #[test]
    fn a_black_frame_is_told_from_a_dark_scene() {
        let picture = |lit: usize| {
            let mut pixels = vec![0xFF_101010u32; 1000];
            pixels[..lit].fill(0xFF_205080);
            IconBitmap::new(100, 10, pixels)
        };
        assert!(is_dark(&picture(0)));
        assert!(is_dark(&picture(20)), "a logo in a corner");
        assert!(!is_dark(&picture(200)));
    }

    #[test]
    fn a_large_film_never_plays_on_the_processor() {
        const FULL_HD: u64 = 1920 * 1080;
        const ULTRA_HD: u64 = 3840 * 2160;
        assert!(decoders(Purpose::Playing, true, ULTRA_HD) == [Decoder::Card]);
        assert!(decoders(Purpose::Playing, false, ULTRA_HD) == [Decoder::Card]);
        assert!(decoders(Purpose::Playing, true, FULL_HD) == [Decoder::Card, Decoder::Processor]);
        // Small ones of an old kind, for which a card takes seconds to get ready.
        assert!(decoders(Purpose::Playing, false, FULL_HD) == [Decoder::Processor]);
        assert!(decoders(Purpose::Still, true, FULL_HD) == [Decoder::Processor]);
        assert!(decoders(Purpose::Still, true, ULTRA_HD) == [Decoder::Card, Decoder::Processor]);
    }
}

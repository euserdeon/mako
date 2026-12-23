//! Reads macOS icon files (`.icns`): the pictures in one, largest first.
//!
//! A file is the four bytes `icns`, its length, then parts: four bytes of type, a big-endian
//! length that counts its own eight bytes, then the data. The parts this reads are:
//!
//! - PNG or JPEG 2000 pictures (`icp4`–`icp6`, `ic07`–`ic14`), handed on whole for the
//!   system's decoders;
//! - the old run-length RGB pictures (`is32`, `il32`, `ih32`, `it32`) with their 8-bit masks
//!   (`s8mk`, `l8mk`, `h8mk`, `t8mk`), and the ARGB ones (`ic04`, `ic05`), read here.
//!
//! Anything else (the table of contents, the 1-bit icons, the name) is passed over. Nothing here
//! panics or reads past the data, whatever the file holds.

/// Why a file gave no picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IcnsError {
    /// It does not begin as an icon file does.
    NotIcns,
    /// It ends inside a part, before any picture could be read.
    Truncated,
    /// It holds no picture this can read.
    NoImage,
}

/// How an encoded picture is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedFormat {
    Png,
    Jpeg2000,
}

/// One picture of an icon file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IcnsImage {
    /// Encoded, for the system's image decoders.
    Encoded {
        side: u32,
        format: EncodedFormat,
        data: Vec<u8>,
    },
    /// Read here: straight (not premultiplied) RGBA, row by row, `side` × `side`.
    Rgba { side: u32, rgba: Vec<u8> },
}

impl IcnsImage {
    /// Its width and height in pixels.
    pub fn side(&self) -> u32 {
        match self {
            Self::Encoded { side, .. } | Self::Rgba { side, .. } => *side,
        }
    }

    /// Which of two pictures of one size to try first: PNG, then pixels, then JPEG 2000 (which
    /// the system may have no decoder for).
    fn preference(&self) -> u8 {
        match self {
            Self::Encoded {
                format: EncodedFormat::Png,
                ..
            } => 0,
            Self::Rgba { .. } => 1,
            Self::Encoded {
                format: EncodedFormat::Jpeg2000,
                ..
            } => 2,
        }
    }
}

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
const JP2_SIGNATURE: [u8; 12] = [
    0, 0, 0, 12, b'j', b'P', b' ', b' ', b'\r', b'\n', 0x87, b'\n',
];
const J2K_CODESTREAM: [u8; 4] = [0xFF, 0x4F, 0xFF, 0x51];
/// The largest side a picture may claim: anything past it is a damaged header.
const MAX_SIDE: u32 = 8192;

/// Whether `bytes` begin as an icon file does.
pub fn is_icns(bytes: &[u8]) -> bool {
    bytes.starts_with(b"icns")
}

/// The pictures in the icon file `bytes`, the largest first.
///
/// A part cut short or with a bad length ends the reading; the pictures before it are kept.
pub fn read_icns(bytes: &[u8]) -> Result<Vec<IcnsImage>, IcnsError> {
    if !is_icns(bytes) || bytes.len() < 8 {
        return Err(IcnsError::NotIcns);
    }
    let declared = be_u32(&bytes[4..8]) as usize;
    let end = declared.clamp(8, bytes.len());
    let mut images = Vec::new();
    let mut rgb: Vec<(u32, &[u8])> = Vec::new();
    let mut masks: Vec<(u32, &[u8])> = Vec::new();
    let mut cut_short = declared > bytes.len();
    let mut at = 8;
    while at + 8 <= end {
        let kind: [u8; 4] = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        let len = be_u32(&bytes[at + 4..at + 8]) as usize;
        if len < 8 || len > end - at {
            cut_short = true;
            break;
        }
        let data = &bytes[at + 8..at + len];
        at += len;
        match &kind {
            b"is32" => rgb.push((16, data)),
            b"il32" => rgb.push((32, data)),
            b"ih32" => rgb.push((48, data)),
            // The 128-pixel one begins with four zero bytes.
            b"it32" => rgb.push((128, data.get(4..).unwrap_or_default())),
            b"s8mk" => masks.push((16, data)),
            b"l8mk" => masks.push((32, data)),
            b"h8mk" => masks.push((48, data)),
            b"t8mk" => masks.push((128, data)),
            _ => {
                if let Some(nominal) = encoded_side(&kind)
                    && let Some(image) = encoded_or_argb(nominal, data)
                {
                    images.push(image);
                }
            }
        }
    }
    for (side, data) in rgb {
        let mask = masks
            .iter()
            .find(|(m, mask)| *m == side && mask.len() == (side * side) as usize)
            .map(|(_, mask)| *mask);
        if let Some(rgba) = unpack_rgb(side, data, mask) {
            images.push(IcnsImage::Rgba { side, rgba });
        }
    }
    if images.is_empty() {
        return Err(if cut_short {
            IcnsError::Truncated
        } else {
            IcnsError::NoImage
        });
    }
    images.sort_by(|a, b| {
        b.side()
            .cmp(&a.side())
            .then(a.preference().cmp(&b.preference()))
    });
    Ok(images)
}

/// The side a part of type `kind` holds when it is a PNG, JPEG 2000 or ARGB picture.
fn encoded_side(kind: &[u8; 4]) -> Option<u32> {
    Some(match kind {
        b"icp4" | b"ic04" => 16,
        b"icp5" | b"ic05" | b"ic11" => 32,
        b"icp6" | b"ic12" => 64,
        b"ic07" => 128,
        b"ic08" | b"ic13" => 256,
        b"ic09" | b"ic14" => 512,
        b"ic10" => 1024,
        _ => return None,
    })
}

fn encoded_or_argb(nominal: u32, data: &[u8]) -> Option<IcnsImage> {
    if data.starts_with(&PNG_SIGNATURE) {
        // The picture's own header says its size; the part's type only names it.
        let side = png_side(data).unwrap_or(nominal);
        return Some(IcnsImage::Encoded {
            side,
            format: EncodedFormat::Png,
            data: data.to_vec(),
        });
    }
    if data.starts_with(&JP2_SIGNATURE) || data.starts_with(&J2K_CODESTREAM) {
        return Some(IcnsImage::Encoded {
            side: nominal,
            format: EncodedFormat::Jpeg2000,
            data: data.to_vec(),
        });
    }
    if let Some(packed) = data.strip_prefix(b"ARGB") {
        let count = (nominal * nominal) as usize;
        let planes = unpack_planes(packed, count, 4)?;
        let mut rgba = vec![0u8; count * 4];
        for i in 0..count {
            rgba[i * 4] = planes[count + i];
            rgba[i * 4 + 1] = planes[count * 2 + i];
            rgba[i * 4 + 2] = planes[count * 3 + i];
            rgba[i * 4 + 3] = planes[i];
        }
        return Some(IcnsImage::Rgba {
            side: nominal,
            rgba,
        });
    }
    None
}

/// The larger of a PNG's width and height, from its `IHDR`.
fn png_side(data: &[u8]) -> Option<u32> {
    if data.get(12..16)? != b"IHDR" {
        return None;
    }
    let w = be_u32(data.get(16..20)?);
    let h = be_u32(data.get(20..24)?);
    let side = w.max(h);
    (1..=MAX_SIDE).contains(&side).then_some(side)
}

/// An old RGB picture: run-length packed planes (or, at the size of raw pixels, four bytes a
/// pixel with the first unused), with the 8-bit `mask` as alpha when there is one.
fn unpack_rgb(side: u32, data: &[u8], mask: Option<&[u8]>) -> Option<Vec<u8>> {
    let count = (side * side) as usize;
    let mut rgba = vec![0u8; count * 4];
    if data.len() == count * 4 {
        for i in 0..count {
            rgba[i * 4..i * 4 + 3].copy_from_slice(&data[i * 4 + 1..i * 4 + 4]);
        }
    } else {
        let planes = unpack_planes(data, count, 3)?;
        for i in 0..count {
            rgba[i * 4] = planes[i];
            rgba[i * 4 + 1] = planes[count + i];
            rgba[i * 4 + 2] = planes[count * 2 + i];
        }
    }
    for i in 0..count {
        rgba[i * 4 + 3] = mask.map_or(255, |mask| mask[i]);
    }
    Some(rgba)
}

/// Unpacks `planes` planes of `count` bytes each from Apple's run-length packing: a byte under
/// `0x80` says that many plus one bytes follow as they are; one at or over it repeats the next
/// byte that many minus 125 times. `None` when the data ends before the planes are full.
fn unpack_planes(data: &[u8], count: usize, planes: usize) -> Option<Vec<u8>> {
    let total = count * planes;
    let mut out = Vec::with_capacity(total);
    let mut at = 0;
    while out.len() < total {
        let head = *data.get(at)?;
        at += 1;
        if head < 0x80 {
            let run = usize::from(head) + 1;
            let bytes = data.get(at..at + run)?;
            at += run;
            let room = total - out.len();
            out.extend_from_slice(&bytes[..run.min(room)]);
        } else {
            let run = usize::from(head) - 125;
            let value = *data.get(at)?;
            at += 1;
            let room = total - out.len();
            out.resize(out.len() + run.min(room), value);
        }
    }
    Some(out)
}

fn be_u32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One part: its type, its length (its eight bytes counted) and its data.
    fn part(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = kind.to_vec();
        out.extend_from_slice(&((data.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    /// A whole file of `parts`.
    fn icns(parts: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = parts.concat();
        let mut out = b"icns".to_vec();
        out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    /// The start of a PNG `w` × `h`: its signature and header, all a reader looks at here.
    fn png_head(w: u32, h: u32) -> Vec<u8> {
        let mut out = PNG_SIGNATURE.to_vec();
        out.extend_from_slice(&13u32.to_be_bytes());
        out.extend_from_slice(b"IHDR");
        out.extend_from_slice(&w.to_be_bytes());
        out.extend_from_slice(&h.to_be_bytes());
        out.extend_from_slice(&[8, 6, 0, 0, 0]);
        out
    }

    /// Packs `bytes` as Apple does: runs of three or more repeat, the rest go as they are.
    fn pack(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut literal: Vec<u8> = Vec::new();
        let flush = |literal: &mut Vec<u8>, out: &mut Vec<u8>| {
            for chunk in literal.chunks(128) {
                out.push((chunk.len() - 1) as u8);
                out.extend_from_slice(chunk);
            }
            literal.clear();
        };
        let mut i = 0;
        while i < bytes.len() {
            let mut run = 1;
            while i + run < bytes.len() && bytes[i + run] == bytes[i] && run < 130 {
                run += 1;
            }
            if run >= 3 {
                flush(&mut literal, &mut out);
                out.push((run + 125) as u8);
                out.push(bytes[i]);
                i += run;
            } else {
                literal.push(bytes[i]);
                i += 1;
            }
        }
        flush(&mut literal, &mut out);
        out
    }

    /// A `side` × `side` picture whose pixel `i` is `(r, g, b)` of `color(i)`.
    fn planes(side: u32, color: impl Fn(usize) -> [u8; 3]) -> Vec<u8> {
        let count = (side * side) as usize;
        let mut out = vec![0u8; count * 3];
        for i in 0..count {
            let [r, g, b] = color(i);
            out[i] = r;
            out[count + i] = g;
            out[count * 2 + i] = b;
        }
        out
    }

    #[test]
    fn png_parts_come_largest_first_with_the_size_their_header_says() {
        let file = icns(&[
            part(b"TOC ", &[0; 16]),
            part(b"ic07", &png_head(128, 128)),
            part(b"ic10", &png_head(1024, 1024)),
            part(b"icp4", &png_head(16, 16)),
            part(b"ic09", &png_head(512, 512)),
            part(b"name", b"x"),
        ]);
        let images = read_icns(&file).unwrap();
        let sides: Vec<u32> = images.iter().map(IcnsImage::side).collect();
        assert_eq!(sides, [1024, 512, 128, 16]);
        assert!(matches!(
            &images[0],
            IcnsImage::Encoded { format: EncodedFormat::Png, data, .. } if data.starts_with(&PNG_SIGNATURE)
        ));
    }

    #[test]
    fn a_png_header_beats_the_size_its_part_names() {
        let file = icns(&[part(b"ic08", &png_head(300, 200))]);
        assert_eq!(read_icns(&file).unwrap()[0].side(), 300);
    }

    #[test]
    fn jpeg_2000_parts_are_kept_but_tried_after_others_of_their_size() {
        let mut jp2 = JP2_SIGNATURE.to_vec();
        jp2.extend_from_slice(&[0; 20]);
        let file = icns(&[
            part(b"ic09", &jp2),
            part(b"ic14", &png_head(512, 512)),
            part(b"ic08", &J2K_CODESTREAM),
        ]);
        let images = read_icns(&file).unwrap();
        let kinds: Vec<(u32, u8)> = images.iter().map(|i| (i.side(), i.preference())).collect();
        assert_eq!(kinds, [(512, 0), (512, 2), (256, 2)]);
    }

    #[test]
    fn packed_rgb_with_its_mask_reads_back_to_the_pixels() {
        let side = 128u32;
        let color = |i: usize| {
            let (x, y) = (i % 128, i / 128);
            if x < 64 {
                [200, 30, 10]
            } else {
                [(x * 2) as u8, (y * 2) as u8, 77]
            }
        };
        let mask: Vec<u8> = (0..side * side).map(|i| (i % 251) as u8).collect();
        let mut it32 = vec![0u8; 4];
        it32.extend_from_slice(&pack(&planes(side, color)));
        let file = icns(&[part(b"it32", &it32), part(b"t8mk", &mask)]);
        let images = read_icns(&file).unwrap();
        let IcnsImage::Rgba { side: got, rgba } = &images[0] else {
            panic!("expected pixels");
        };
        assert_eq!(*got, 128);
        for i in [0usize, 63, 64, 1000, 128 * 128 - 1] {
            let [r, g, b] = color(i);
            assert_eq!(&rgba[i * 4..i * 4 + 4], &[r, g, b, mask[i]], "pixel {i}");
        }
    }

    #[test]
    fn small_rgb_without_a_mask_is_opaque_and_each_size_finds_its_own_mask() {
        let file = icns(&[
            part(b"is32", &pack(&planes(16, |_| [1, 2, 3]))),
            part(b"il32", &pack(&planes(32, |_| [4, 5, 6]))),
            part(b"s8mk", &[9u8; 256]),
        ]);
        let images = read_icns(&file).unwrap();
        let IcnsImage::Rgba { side: 32, rgba } = &images[0] else {
            panic!("expected the 32-pixel picture first");
        };
        assert_eq!(&rgba[..4], &[4, 5, 6, 255]);
        let IcnsImage::Rgba { side: 16, rgba } = &images[1] else {
            panic!("expected the 16-pixel picture next");
        };
        assert_eq!(&rgba[..4], &[1, 2, 3, 9]);
    }

    #[test]
    fn rgb_at_the_size_of_raw_pixels_is_read_unpacked() {
        let raw: Vec<u8> = (0..256).flat_map(|_| [0u8, 10, 20, 30]).collect();
        let file = icns(&[part(b"is32", &raw)]);
        let IcnsImage::Rgba { rgba, .. } = &read_icns(&file).unwrap()[0] else {
            panic!("expected pixels");
        };
        assert_eq!(&rgba[..8], &[10, 20, 30, 255, 10, 20, 30, 255]);
    }

    #[test]
    fn argb_parts_read_alpha_first() {
        let count = 32 * 32;
        let mut argb = vec![0u8; count * 4];
        argb[..count].fill(128);
        argb[count..count * 2].fill(250);
        argb[count * 2..count * 3].fill(100);
        argb[count * 3..].fill(5);
        let mut data = b"ARGB".to_vec();
        data.extend_from_slice(&pack(&argb));
        let file = icns(&[part(b"ic05", &data)]);
        let IcnsImage::Rgba { side, rgba } = &read_icns(&file).unwrap()[0] else {
            panic!("expected pixels");
        };
        assert_eq!(*side, 32);
        assert_eq!(&rgba[..4], &[250, 100, 5, 128]);
    }

    #[test]
    fn other_files_and_damaged_ones_say_why_and_never_panic() {
        assert_eq!(read_icns(b"\x89PNG\r\n\x1a\n"), Err(IcnsError::NotIcns));
        assert_eq!(read_icns(b"icn"), Err(IcnsError::NotIcns));
        assert_eq!(
            read_icns(&icns(&[part(b"TOC ", &[])])),
            Err(IcnsError::NoImage)
        );

        // Cut in the middle of its only picture.
        let whole = icns(&[part(b"ic08", &png_head(256, 256))]);
        assert_eq!(read_icns(&whole[..20]), Err(IcnsError::Truncated));

        // A part claiming to be longer than the file, after a good one: the good one stays.
        let mut file = icns(&[part(b"ic07", &png_head(128, 128))]);
        file.extend_from_slice(b"ic10\xff\xff\xff\xff");
        let end = file.len() as u32;
        file[4..8].copy_from_slice(&end.to_be_bytes());
        assert_eq!(read_icns(&file).unwrap().len(), 1);

        // Packed data that ends before its planes are full gives no picture.
        let short = icns(&[part(b"is32", &[0x80 + 3, 1])]);
        assert_eq!(read_icns(&short), Err(IcnsError::NoImage));

        // A mask of the wrong size is not used: the picture is opaque.
        let file = icns(&[
            part(b"is32", &pack(&planes(16, |_| [1, 1, 1]))),
            part(b"s8mk", &[0u8; 10]),
        ]);
        let IcnsImage::Rgba { rgba, .. } = &read_icns(&file).unwrap()[0] else {
            panic!("expected pixels");
        };
        assert_eq!(rgba[3], 255);

        // Every prefix of a valid file reads without panicking.
        let file = icns(&[
            part(b"is32", &pack(&planes(16, |i| [i as u8, 0, 0]))),
            part(b"ic07", &png_head(128, 128)),
        ]);
        for cut in 0..file.len() {
            let _ = read_icns(&file[..cut]);
        }
    }

    #[test]
    fn runs_never_write_past_the_planes() {
        // 130 repeats into a 16-byte plane: the rest is dropped, not an overflow.
        let out = unpack_planes(&[0xFF, 7], 16, 1).unwrap();
        assert_eq!(out, vec![7u8; 16]);
        assert_eq!(unpack_planes(&[0x7F, 1, 2], 4, 1), None);
    }
}

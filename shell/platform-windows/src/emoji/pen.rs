//! Draws emojis in colour with Windows' own text engine: from its emoji font, or from one of
//! pictures in a file (`pack`); and the characters that are no emoji, in one colour.

use std::path::PathBuf;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_ISOLATED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory5,
    IDWriteFont, IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory,
    WICBitmapCacheOnLoad, WICBitmapLockRead, WICRect,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Interface, Result, w};

/// What the pictures are measured by: a round face that fills its place.
const MEASURE: &str = "\u{1F600}";
/// The size everything is measured at before the right one is known.
const TRIAL_EM: f32 = 64.0;

/// The same for the characters in one colour, which stand on their line: one as tall as a letter.
const MEASURE_SYMBOL: &str = "\u{2318}";

/// What the pictures are drawn from.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Face {
    /// Windows' own emojis.
    Windows,
    /// A font of emojis in a file.
    File(PathBuf),
    /// Windows' symbols, in one colour and as heavy as macOS'. What one font lacks comes from another.
    Symbols,
}

/// Draws into squares of `side` pixels. Belongs to the thread that made it, with COM started.
pub(super) struct EmojiPen {
    dwrite: IDWriteFactory5,
    font: IDWriteFont,
    collection: IDWriteFontCollection,
    family: HSTRING,
    format: IDWriteTextFormat,
    canvas: IWICBitmap,
    target: ID2D1RenderTarget,
    side: u32,
    /// How large a round face is, or the type size of a symbol, in pixels.
    size: f32,
    symbols: bool,
    /// The canvas is larger than the picture taken from its middle.
    canvas_side: u32,
    /// How far the picture is moved so that the face of `MEASURE` is in the very middle.
    shift: (f32, f32),
    /// How wide one emoji is at the size of `format`.
    advance: f32,
    ink: D2D1_COLOR_F,
}

impl EmojiPen {
    /// Pictures `side` pixels square in which a round face, or a symbol's type, is `size` large.
    /// `ink` is the colour of what comes as letters.
    pub(super) fn new(face: &Face, side: u32, size: f32, ink: (u8, u8, u8)) -> Result<Self> {
        let canvas_side = side * 2;
        // SAFETY: Standard Direct2D, DirectWrite and WIC creation on this thread's apartment;
        // every pointer is to a value alive through its call.
        unsafe {
            let dwrite: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)?;
            let (collection, family) = match face {
                Face::File(file) => {
                    let builder = dwrite.CreateFontSetBuilder()?;
                    builder.AddFontFile(
                        &dwrite.CreateFontFileReference(&HSTRING::from(file.as_path()), None)?,
                    )?;
                    let collection: IDWriteFontCollection = dwrite
                        .CreateFontCollectionFromFontSet(&builder.CreateFontSet()?)?
                        .cast()?;
                    let names = collection.GetFontFamily(0)?.GetFamilyNames()?;
                    let mut name = vec![0u16; names.GetStringLength(0)? as usize + 1];
                    names.GetString(0, &mut name)?;
                    name.pop();
                    (collection, HSTRING::from_wide(&name))
                }
                Face::Windows | Face::Symbols => {
                    let mut system = None;
                    // The base method: Windows' fonts and nothing else.
                    let base: windows::Win32::Graphics::DirectWrite::IDWriteFactory =
                        dwrite.cast()?;
                    base.GetSystemFontCollection(&mut system, false)?;
                    (
                        system.ok_or_else(windows::core::Error::empty)?,
                        HSTRING::from(if *face == Face::Symbols {
                            "Segoe UI Symbol"
                        } else {
                            "Segoe UI Emoji"
                        }),
                    )
                }
            };
            let (mut index, mut exists) = (0, false.into());
            collection.FindFamilyName(&family, &mut index, &mut exists)?;
            if !exists.as_bool() {
                return Err(windows::core::Error::empty());
            }
            let font = collection.GetFontFamily(index)?.GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )?;
            let wic: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let canvas = wic.CreateBitmap(
                canvas_side,
                canvas_side,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapCacheOnLoad,
            )?;
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let look = D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let target = d2d.CreateWicBitmapRenderTarget(&canvas, &look)?;
            // Over nothing, the letters' edges have no colour to lean on.
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let unit = |c: u8| f32::from(c) / 255.0;
            let mut pen = Self {
                format: format_of(
                    &dwrite,
                    &collection,
                    &family,
                    *face == Face::Symbols,
                    TRIAL_EM,
                )?,
                dwrite,
                font,
                collection,
                family,
                canvas,
                target,
                side,
                size,
                symbols: *face == Face::Symbols,
                canvas_side,
                shift: (0.0, 0.0),
                advance: 1.0,
                ink: D2D1_COLOR_F {
                    r: unit(ink.0),
                    g: unit(ink.1),
                    b: unit(ink.2),
                    a: 1.0,
                },
            };
            pen.fit()?;
            Ok(pen)
        }
    }

    /// Finds the size and the place at which `MEASURE` is as large as wanted, in the middle.
    fn fit(&mut self) -> Result<()> {
        if self.symbols {
            self.set_em(self.size)?;
            if let Some((_, top, _, bottom)) = self.ink_of(MEASURE_SYMBOL)? {
                self.shift.1 =
                    self.lowered() + (self.canvas_side as f32 - (top + bottom) as f32) * 0.5;
            }
            return Ok(());
        }
        // The trial canvas may be smaller than the trial size: measured by the layout alone first.
        let em = TRIAL_EM * self.size / self.width_of(MEASURE)?.max(1.0);
        self.set_em(em)?;
        let Some((left, top, right, bottom)) = self.ink_of(MEASURE)? else {
            return Ok(());
        };
        // What is round is that large but for a hair, however much room its font leaves around.
        let widest = (right - left).max(bottom - top).max(1) as f32;
        self.set_em(em * (self.size - 1.0) / widest)?;
        if let Some((left, top, right, bottom)) = self.ink_of(MEASURE)? {
            let middle = self.canvas_side as f32 * 0.5;
            self.shift = (
                middle - (left + right) as f32 * 0.5,
                self.lowered() + middle - (top + bottom) as f32 * 0.5,
            );
        }
        Ok(())
    }

    /// How low what is measured is drawn: pictures may stand out above their line.
    const fn lowered(&self) -> f32 {
        self.side as f32 * 0.5
    }

    fn set_em(&mut self, em: f32) -> Result<()> {
        self.format = format_of(
            &self.dwrite,
            &self.collection,
            &self.family,
            self.symbols,
            em,
        )?;
        self.advance = self.width_of(MEASURE)?;
        Ok(())
    }

    fn width_of(&self, text: &str) -> Result<f32> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        // SAFETY: The layout copies the text; the metrics are written into a local.
        unsafe {
            self.dwrite
                .CreateTextLayout(&units, &self.format, 4096.0, 4096.0)?
                .GetMetrics(&mut metrics)?;
        }
        Ok(metrics.widthIncludingTrailingWhitespace)
    }

    /// Whether the font has a picture for all of `text`, as one: not the pieces side by side, nor
    /// a box in their place.
    pub(super) fn has(&self, text: &str) -> bool {
        let joins = |c: char| {
            matches!(
                c,
                '\u{200D}' | '\u{FE0F}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}'
            )
        };
        let known = text.chars().filter(|&c| !joins(c)).all(|c| {
            // SAFETY: Read-only query.
            unsafe { self.font.HasCharacter(c as u32) }.is_ok_and(|has| has.as_bool())
        });
        known
            && self
                .width_of(text)
                .is_ok_and(|width| width <= self.advance * 1.3)
    }

    /// `text` as premultiplied BGRA, `side` pixels square.
    pub(super) fn draw(&self, text: &str) -> Result<Vec<u32>> {
        self.paint(text, self.shift, self.options())?;
        let from = (self.canvas_side - self.side) / 2;
        self.read(from, self.side)
    }

    const fn options(&self) -> D2D1_DRAW_TEXT_OPTIONS {
        if self.symbols {
            D2D1_DRAW_TEXT_OPTIONS_NONE
        } else {
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT
        }
    }

    /// `text` as its line drawing: how much of each pixel is covered.
    pub(super) fn outline(&self, text: &str) -> Result<Vec<u8>> {
        self.paint(text, self.shift, D2D1_DRAW_TEXT_OPTIONS_NONE)?;
        let from = (self.canvas_side - self.side) / 2;
        Ok(self
            .read(from, self.side)?
            .into_iter()
            .map(|pixel| (pixel >> 24) as u8)
            .collect())
    }

    fn paint(
        &self,
        text: &str,
        (dx, dy): (f32, f32),
        options: D2D1_DRAW_TEXT_OPTIONS,
    ) -> Result<()> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let all = self.canvas_side as f32;
        // Centred by its width; `shift` has the rest.
        let left = (all - self.width_of(text)?) * 0.5 + dx;
        let place = D2D_RECT_F {
            left,
            top: dy,
            right: left + all * 2.0,
            bottom: dy + all,
        };
        let clear = D2D1_COLOR_F::default();
        // SAFETY: A drawing begun and ended here, on the thread that made the target.
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&raw const clear));
            let brush = self.target.CreateSolidColorBrush(&self.ink, None)?;
            self.target.DrawText(
                &units,
                &self.format,
                &place,
                &brush,
                options,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            self.target.EndDraw(None, None)
        }
    }

    /// The square of `side` pixels at `from`, `from` of the canvas.
    fn read(&self, from: u32, side: u32) -> Result<Vec<u32>> {
        let area = WICRect {
            X: from as i32,
            Y: from as i32,
            Width: side as i32,
            Height: side as i32,
        };
        let mut pixels = vec![0u32; (side * side) as usize];
        // SAFETY: `pixels` is written as the bytes it is, `side * 4` to a row.
        unsafe {
            let bytes =
                std::slice::from_raw_parts_mut(pixels.as_mut_ptr().cast::<u8>(), pixels.len() * 4);
            let lock = self.canvas.Lock(&area, WICBitmapLockRead.0 as u32)?;
            let stride = lock.GetStride()? as usize;
            let (mut size, mut data) = (0u32, std::ptr::null_mut());
            lock.GetDataPointer(&mut size, &mut data)?;
            let row = side as usize * 4;
            for (y, out) in bytes.chunks_exact_mut(row).enumerate() {
                if y * stride + row <= size as usize {
                    out.copy_from_slice(std::slice::from_raw_parts(data.add(y * stride), row));
                }
            }
        }
        Ok(pixels)
    }

    /// Where there is anything of `text` on the canvas (left, top, right, bottom).
    fn ink_of(&self, text: &str) -> Result<Option<(u32, u32, u32, u32)>> {
        self.paint(text, (0.0, self.lowered()), self.options())?;
        let pixels = self.read(0, self.canvas_side)?;
        let side = self.canvas_side;
        let mut found: Option<(u32, u32, u32, u32)> = None;
        for (i, _) in pixels
            .iter()
            .enumerate()
            .filter(|(_, pixel)| *pixel >> 24 > 40)
        {
            let (x, y) = (i as u32 % side, i as u32 / side);
            let (l, t, r, b) = found.unwrap_or((x, y, x + 1, y + 1));
            found = Some((l.min(x), t.min(y), r.max(x + 1), b.max(y + 1)));
        }
        Ok(found)
    }
}

fn format_of(
    dwrite: &IDWriteFactory5,
    collection: &IDWriteFontCollection,
    family: &HSTRING,
    heavy: bool,
    em: f32,
) -> Result<IDWriteTextFormat> {
    let weight = if heavy {
        DWRITE_FONT_WEIGHT_SEMI_BOLD
    } else {
        DWRITE_FONT_WEIGHT_NORMAL
    };
    // SAFETY: Creates a format from values alive through the call.
    unsafe {
        let format = dwrite.CreateTextFormat(
            family,
            collection,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            em,
            w!(""),
        )?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(format)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use shell_core::{SkinTone, emojis};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    use super::*;

    fn pen(face: &Face, side: u32) -> EmojiPen {
        // SAFETY: Left started: the test's thread ends with it.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        EmojiPen::new(face, side, side as f32, (30, 30, 30)).unwrap()
    }

    #[test]
    fn windows_emojis_come_in_colour_and_in_the_middle() {
        for side in [28, 42, 56] {
            let pen = pen(&Face::Windows, side);
            let face = pen.draw("😀").unwrap();
            let at = |x: u32, y: u32| face[(y * side + x) as usize];
            // Yellow in the middle of the forehead, clear in the corners, the same margin all around.
            let [b, _, r, a] = at(side / 2, side / 5).to_le_bytes();
            assert!(a == 255 && r > 200 && b < 140, "{side}: {b} {r} {a}");
            for (x, y) in [(0, 0), (side - 1, 0), (0, side - 1), (side - 1, side - 1)] {
                assert_eq!(at(x, y) >> 24, 0, "{side}: {x},{y}");
            }
            let solid = |line: &dyn Fn(u32) -> u32| {
                (0..side).position(|i| line(i) >> 24 > 128).unwrap() as i32
            };
            let edges = [
                solid(&|i| at(i, side / 2)),
                solid(&|i| at(side - 1 - i, side / 2)),
                solid(&|i| at(side / 2, i)),
                solid(&|i| at(side / 2, side - 1 - i)),
            ];
            assert!(
                edges.iter().all(|edge| (0..=2).contains(edge)),
                "{side}: {edges:?}"
            );
        }
    }

    #[test]
    fn what_the_font_lacks_is_known_before_it_is_drawn() {
        let pen = pen(&Face::Windows, 32);
        for text in ["😀", "👍🏿", "❤️", "🧑‍💻", "1️⃣"] {
            assert!(pen.has(text), "{text}");
        }
        // Not an emoji, an unassigned one, and two that are not one.
        for text in ["\u{E123}", "\u{1FBFF}", "😀😀"] {
            assert!(!pen.has(text), "{text}");
        }
    }

    #[test]
    fn symbols_come_in_one_colour_and_whole() {
        // As the picker draws them.
        let (side, size) = (36u32, 20.0);
        // SAFETY: Left started: the test's thread ends with it.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let pen = EmojiPen::new(&Face::Symbols, side, size, (30, 30, 30)).unwrap();
        let mut blank = Vec::new();
        for text in shell_core::emoji_symbols().iter().flatten() {
            let drawn = pen.draw(text).unwrap();
            if drawn.iter().all(|pixel| pixel >> 24 < 40) {
                blank.push(*text);
            }
            for pixel in drawn {
                let [b, g, r, _] = pixel.to_le_bytes();
                assert!(b == g && g == r, "{text} has a colour");
            }
        }
        assert!(blank.is_empty(), "nothing is drawn for {blank:?}");
    }

    /// Writes the line drawings the groups' buttons may have.
    #[test]
    #[ignore = "writes images to look at"]
    fn emoji_outlines() {
        let folder = std::path::PathBuf::from(
            std::env::var_os("MAKO_SNAPSHOT_DIR").expect("MAKO_SNAPSHOT_DIR"),
        );
        let all = [
            "😀", "🙂", "☺", "🐻", "🐾", "🌿", "🍃", "🍔", "🍎", "🍴", "☕", "⚽", "🏀", "🏆",
            "🎮", "🚗", "✈", "🚀", "🏠", "💡", "📦", "⌚", "❤", "♥", "♾", "🔣", "☯", "🏁", "🏳",
            "🚩", "⛳", "✋",
        ];
        for side in [18u32, 36] {
            let pen = pen(&Face::Windows, side);
            let (w, h) = (all.len() as u32 * (side + 8), side + 8);
            let mut rgb = vec![246u8; (w * h * 3) as usize];
            for (i, text) in all.iter().enumerate() {
                for (j, ink) in pen.outline(text).unwrap().iter().enumerate() {
                    let (x, y) = (
                        i as u32 * (side + 8) + 4 + j as u32 % side,
                        4 + j as u32 / side,
                    );
                    let at = ((y * w + x) * 3) as usize;
                    rgb[at..at + 3].fill((246 - u32::from(*ink) * 220 / 255) as u8);
                }
            }
            std::fs::write(
                folder.join(format!("outlines-{side}.png")),
                crate::test_png::encode_png(w, h, &rgb),
            )
            .unwrap();
        }
    }

    /// Writes every emoji of a group as Windows draws them, and as the font at `MAKO_EMOJI_FONT`
    /// does, to `MAKO_SNAPSHOT_DIR`, and tells how long they took.
    #[test]
    #[ignore = "writes images to look at"]
    fn emoji_sheet() {
        let folder = std::path::PathBuf::from(
            std::env::var_os("MAKO_SNAPSHOT_DIR").expect("MAKO_SNAPSHOT_DIR"),
        );
        let noto = std::env::var_os("MAKO_EMOJI_FONT").map(std::path::PathBuf::from);
        for (name, face) in [
            ("windows", Some(Face::Windows)),
            ("noto", noto.map(Face::File)),
        ] {
            let Some(face) = face else { continue };
            for side in [28u32, 56] {
                let began = Instant::now();
                let pen = pen(&face, side);
                let made = began.elapsed();
                let began = Instant::now();
                let has: Vec<bool> = emojis()
                    .iter()
                    .map(|e| pen.has(&e.text(SkinTone::Yellow)))
                    .collect();
                let asked = began.elapsed();
                let shown: Vec<_> = emojis()
                    .iter()
                    .zip(&has)
                    .filter(|(_, has)| **has)
                    .map(|(e, _)| e)
                    .collect();
                let lacks: Vec<_> = emojis()
                    .iter()
                    .zip(&has)
                    .filter(|(_, has)| !**has)
                    .map(|(e, _)| e)
                    .collect();
                let picked: Vec<_> = shown
                    .iter()
                    .step_by(if side == 28 { 1 } else { 9 })
                    .collect();
                let cell = side + 6;
                let columns = 48.min(1900 / cell);
                let rows = (picked.len() as u32).div_ceil(columns);
                let (w, h) = (columns * cell, rows * cell);
                let mut rgb = vec![246u8; (w * h * 3) as usize];
                let began = Instant::now();
                for (i, emoji) in picked.iter().enumerate() {
                    let tone = SkinTone::ALL[i % 6];
                    let picture = pen.draw(&emoji.text(tone)).unwrap();
                    let (x0, y0) = (i as u32 % columns * cell + 3, i as u32 / columns * cell + 3);
                    for (j, pixel) in picture.iter().enumerate() {
                        let (x, y) = (x0 + j as u32 % side, y0 + j as u32 / side);
                        let [b, g, r, a] = pixel.to_le_bytes();
                        let at = ((y * w + x) * 3) as usize;
                        for (k, c) in [r, g, b].into_iter().enumerate() {
                            rgb[at + k] = (u32::from(c)
                                + u32::from(rgb[at + k]) * (255 - u32::from(a)) / 255)
                                .min(255) as u8;
                        }
                    }
                }
                let lacks_some: String = lacks
                    .iter()
                    .take(24)
                    .map(|e| {
                        format!(
                            "{:x?} ",
                            e.text(SkinTone::Yellow)
                                .chars()
                                .map(u32::from)
                                .collect::<Vec<_>>()
                        )
                    })
                    .collect();
                println!(
                    "{name} {side}px: pen {made:?}, {} asked in {asked:?}, {} drawn in {:?}; lacks {} (flags {}): {lacks_some}",
                    has.len(),
                    picked.len(),
                    began.elapsed(),
                    lacks.len(),
                    lacks.iter().filter(|e| e.is_country()).count()
                );
                std::fs::write(
                    folder.join(format!("{name}-{side}.png")),
                    crate::test_png::encode_png(w, h, &rgb),
                )
                .unwrap();
            }
        }
    }
}

//! Cached TrueType grayscale text engine backed by `fontdue` with 5x7 bitmap fallback.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, Weak};

use fontdue::{Font, FontSettings, Metrics};
use shell_core::{IconBitmap, TextCluster, contains_emoji_cluster, text_clusters};
use shell_ports::{
    FallbackPixels, FontFaceSlot, GlyphFallback, LoadFontFace, MakesFallback, SystemFonts,
};

use crate::bitmap_font::{
    draw_text_premul as fallback_draw_text, measure_text_width as fallback_measure,
};
use crate::canvas::{Canvas, ClipRect};
use crate::geom::RectF;

/// Typography weight / family slot used across Mako UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    Regular,
    Semibold,
    Bold,
    Italic,
    BoldItalic,
    Mono,
}

/// Optional inline decoration applied when rendering a rich-text span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpanDecoration {
    pub underline: bool,
    pub strikethrough: bool,
    /// Optional straight-ARGB background highlight color behind the span.
    pub highlight_argb: Option<u32>,
}

/// The largest text drawn, in pixels: the launcher's clock on a display at 300%.
const MAX_TEXT_PX: f32 = 240.0;
/// From the middle of a line down to where its letters stand, in sizes: nearly half the height of
/// one of Mako iPanema's capital letters.
const BASELINE: f32 = 0.354;
const GLYPH_CACHE_INITIAL_CAP: usize = 128;
const GLYPH_CACHE_MAX_ENTRIES: usize = 2048;
const GLYPH_CACHE_SHRINK_CAP: usize = 256;
const CLUSTER_CACHE_MAX_ENTRIES: usize = 512;
const CLUSTER_CACHE_SHRINK_CAP: usize = 64;
const DEFAULT_MEASURE_ARGB: u32 = 0xFF_1E1E1E;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontBytesKey {
    len: usize,
    hash: u64,
    head: [u8; 8],
    tail: [u8; 8],
}

impl FontBytesKey {
    fn of(bytes: &[u8]) -> Self {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let mut head = [0u8; 8];
        let head_n = bytes.len().min(8);
        head[..head_n].copy_from_slice(&bytes[..head_n]);
        let mut tail = [0u8; 8];
        let tail_n = bytes.len().min(8);
        tail[..tail_n].copy_from_slice(&bytes[bytes.len() - tail_n..]);
        Self {
            len: bytes.len(),
            hash,
            head,
            tail,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FontSlotKey(usize, FontFaceSlot, bool);

static BYTES_FONT_CACHE: Mutex<Vec<(FontBytesKey, Weak<Font>)>> = Mutex::new(Vec::new());
static SLOT_FONT_CACHE: Mutex<Vec<(FontSlotKey, Weak<Font>)>> = Mutex::new(Vec::new());

fn font_settings() -> FontSettings {
    FontSettings {
        collection_index: 0,
        scale: 40.0,
        // Letters are asked for one by one: what only a substitution leads to is never drawn.
        load_substitutions: false,
    }
}

/// Parses `bytes` into a process-shared [`Arc<Font>`], reusing any live parsed face with identical
/// bytes across all [`TextEngine`] instances in this process and freeing automatically once unused.
fn parse_shared_font(bytes: &[u8]) -> Option<Arc<Font>> {
    if bytes.is_empty() {
        return None;
    }
    let key = FontBytesKey::of(bytes);
    {
        let mut cache = BYTES_FONT_CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|(_, w)| w.strong_count() > 0);
        if let Some(existing) = cache.iter().find(|(k, _)| *k == key).and_then(|(_, w)| w.upgrade())
        {
            return Some(existing);
        }
    }
    let parsed = Arc::new(Font::from_bytes(bytes, font_settings()).ok()?);
    let mut cache = BYTES_FONT_CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache.retain(|(_, w)| w.strong_count() > 0);
    if let Some(existing) = cache.iter().find(|(k, _)| *k == key).and_then(|(_, w)| w.upgrade()) {
        return Some(existing);
    }
    cache.push((key, Arc::downgrade(&parsed)));
    Some(parsed)
}

/// `font` with its usual letters alone, if it says which they are: `mkcm`, a table
/// `assets/ipanema/interface.py` adds, takes the place of `cmap`. Reading every letter of a font
/// takes most of the time a program needs to start, and Greek or Cyrillic may never be asked for.
fn usual_letters(font: &[u8]) -> Option<Vec<u8>> {
    let mut few = font.to_vec();
    let tables = usize::from(u16::from_be_bytes([*font.get(4)?, *font.get(5)?]));
    let (records, _) = few.get_mut(12..12 + 16 * tables)?.as_chunks_mut::<16>();
    let (mut all, mut usual) = (None, None);
    for record in records {
        match &record[..4] {
            b"cmap" => all = Some(record),
            b"mkcm" => usual = Some(record),
            _ => {}
        }
    }
    let (all, usual) = (all?, usual?);
    all[..4].copy_from_slice(b"mkcm");
    usual[..4].copy_from_slice(b"cmap");
    Some(few)
}

/// Whether `font` has a drawing of `ch`, from its list of letters (`cmap`, format 12).
fn lists(font: &[u8], ch: char) -> bool {
    fn number(font: &[u8], at: usize) -> Option<usize> {
        let bytes = font.get(at..at + 4)?;
        Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
    }
    let look = || {
        let tables = usize::from(u16::from_be_bytes([*font.get(4)?, *font.get(5)?]));
        let record = (0..tables).map(|i| 12 + 16 * i).find(|&at| font.get(at..at + 4) == Some(b"cmap"))?;
        let cmap = number(font, record + 8)?;
        let parts = number(font, cmap)? & 0xFFFF;
        let full = (0..parts)
            .filter_map(|i| Some(cmap + number(font, cmap + 8 + 8 * i)?))
            .find(|&at| font.get(at..at + 2) == Some(&[0, 12]))?;
        let ch = ch as usize;
        (0..number(font, full + 12)?)
            .map(|i| full + 16 + 12 * i)
            .find(|&at| number(font, at + 4).is_none_or(|last| last >= ch))
            .and_then(|at| number(font, at))
            .map(|first| first <= ch)
    };
    look().unwrap_or(false)
}

/// Resolves a lazy [`FontFaceSlot`] from the process-shared slot cache first so secondary
/// [`TextEngine`] instances (e.g. `ui_text`, popups, alerts) reuse the already-parsed [`Arc<Font>`]
/// with zero disk I/O and zero duplicate font RAM. `whole`: with the unusual letters too.
fn load_shared_slot(loader: LoadFontFace, slot: FontFaceSlot, whole: bool) -> Option<Arc<Font>> {
    let key = FontSlotKey(loader as usize, slot, whole);
    {
        let mut cache = SLOT_FONT_CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|(_, w)| w.strong_count() > 0);
        if let Some(existing) = cache.iter().find(|(k, _)| *k == key).and_then(|(_, w)| w.upgrade())
        {
            return Some(existing);
        }
    }
    let bytes = loader(slot);
    let usual = if whole { None } else { usual_letters(&bytes) };
    let parsed = parse_shared_font(usual.as_deref().unwrap_or(&bytes))?;
    drop(bytes);
    let mut cache = SLOT_FONT_CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache.retain(|(_, w)| w.strong_count() > 0);
    if let Some(existing) = cache.iter().find(|(k, _)| *k == key).and_then(|(_, w)| w.upgrade()) {
        return Some(existing);
    }
    cache.push((key, Arc::downgrade(&parsed)));
    Some(parsed)
}

fn eager_cell(bytes: &[u8]) -> OnceCell<Option<Arc<Font>>> {
    let cell = OnceCell::new();
    if !bytes.is_empty() {
        let _ = cell.set(parse_shared_font(bytes));
    }
    cell
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: FontFace,
    ch: char,
    /// Size quantized in half-pixels (`(px * 2.0).round() as u16`).
    size_half_px: u16,
}

#[derive(Debug, Clone)]
struct CachedGlyph {
    metrics: Metrics,
    bitmap: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct AsciiTableKey {
    face: FontFace,
    size_half_px: u16,
}

/// Whether every letter of `text` is in an `AsciiGlyphTable`. A tab is not: it has a width too.
fn has_a_table(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' '..=b'~'))
}

/// How many faces and sizes keep their ASCII letters at once.
const ASCII_TABLES_MAX: usize = 64;

/// Direct-indexed cache for printable ASCII (`0x20..=0x7E`, 95 slots) avoiding HashMap SipHash
/// lookups on 99% of characters in Finder file names, sizes, dates, and code.
struct AsciiGlyphTable {
    slots: Box<[Option<CachedGlyph>; 95]>,
}

impl AsciiGlyphTable {
    fn new() -> Self {
        Self {
            slots: Box::new(std::array::from_fn(|_| None)),
        }
    }
}

/// How much darker than its share of a pixel a letter is kept.
const LETTER_GAMMA: f32 = 0.86;
/// How much of a pixel macOS paints for what a light letter covers of it, by tenths, measured on a
/// Mac: 43% more ink than the letter has, where a dark one gets 16%, about what `gamma_lut` gives.
const LIGHT_LETTERS: [f32; 11] = [0.0, 0.35, 0.45, 0.55, 0.65, 0.76, 0.83, 0.92, 0.98, 0.99, 1.0];
/// How strong that is by how light the letters are, as measured too. What is behind them and how
/// clear they are do not count.
const COLOURS: &[(f32, f32)] =
    &[(0.32, 0.0), (0.4, 0.26), (0.6, 0.27), (0.7, 0.5), (0.8, 0.51), (0.88, 0.75), (1.0, 1.0)];
/// The same for greys. Ours stand for what a Mac writes in clear black on a light window and in
/// clear white on a dark one, which are as strong as black and white: the two sides of this.
const GREYS: &[(f32, f32)] = &[(0.52, 0.0), (0.6, 1.0)];
/// Ours are a little heavier than the Mac's letters to begin with.
const OF_THE_MACS: f32 = 0.85;
/// The curves there are between that of dark letters and that of white ones.
const CURVES: usize = 16;

/// What a cached letter's coverage becomes in the colour of `argb`; `None` when it stays as it is.
/// For who keeps letters as a mask to paint later: `TextEngine` does it by itself.
pub fn letter_curve(argb: u32) -> Option<&'static [u8; 256]> {
    static ALL: LazyLock<[[u8; 256]; CURVES]> = LazyLock::new(|| {
        std::array::from_fn(|n| {
            let part = (n + 1) as f32 / CURVES as f32 * OF_THE_MACS;
            std::array::from_fn(|kept| {
                let kept = kept as f32 / 255.0;
                let tenth = kept.powf(1.0 / LETTER_GAMMA) * 10.0;
                let at = (tenth as usize).min(9);
                let mac = LIGHT_LETTERS[at] + (LIGHT_LETTERS[at + 1] - LIGHT_LETTERS[at]) * (tenth - at as f32);
                ((kept + (mac - kept) * part) * 255.0 + 0.5) as u8
            })
        })
    });
    let part = |shift: u32| ((argb >> shift) & 0xFF) as f32 / 255.0;
    let light = part(16) * 0.2126 + part(8) * 0.7152 + part(0) * 0.0722;
    let by = |steps: &[(f32, f32)]| {
        steps.windows(2).find(|pair| light <= pair[1].0).map_or(1.0, |pair| {
            let ((from, low), (to, high)) = (pair[0], pair[1]);
            low + (high - low) * ((light - from) / (to - from)).max(0.0)
        })
    };
    let (most, least) = [part(8), part(0)]
        .iter()
        .fold((part(16), part(16)), |(most, least), v| (v.max(most), v.min(least)));
    let coloured = ((most - least - 0.08) / 0.12).clamp(0.0, 1.0);
    let strength = by(GREYS) * (1.0 - coloured) + by(COLOURS) * coloured;
    let n = (strength * CURVES as f32).round() as usize;
    n.checked_sub(1).map(|n| &ALL[n])
}

/// `letter` as `curve` has it, left in `out`.
fn through<'a>(curve: Option<&[u8; 256]>, letter: &'a [u8], out: &'a mut Vec<u8>) -> &'a [u8] {
    let Some(curve) = curve else {
        return letter;
    };
    out.clear();
    out.extend(letter.iter().map(|&covered| curve[usize::from(covered)]));
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ClusterKey {
    cluster: Box<str>,
    size_half_px: u16,
    /// Foreground RGB (`0x00RRGGBB`) only for regional-indicator country flags (which Windows draws
    /// as monochrome letters); `None` for all color emojis so they cache once across themes.
    ink_rgb: Option<u32>,
}

#[derive(Debug, Clone)]
struct CachedColorGlyph {
    metrics: Metrics,
    bitmap: IconBitmap,
}

#[inline]
fn is_country_flag(cluster: &str) -> bool {
    let mut chars = cluster.chars();
    matches!(
        (chars.next(), chars.next(), chars.next()),
        (Some('\u{1F1E6}'..='\u{1F1FF}'), Some('\u{1F1E6}'..='\u{1F1FF}'), None)
    )
}

#[inline]
fn quantize_half_px(size_px: f32) -> u16 {
    (size_px.clamp(8.0, MAX_TEXT_PX) * 2.0).round() as u16
}

/// Cache capacity policy for [`TextEngine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextCacheBudget {
    pub glyph_cache_max: usize,
    pub glyph_cache_shrink: usize,
    pub ascii_tables_max: usize,
    pub cluster_cache_max: usize,
    pub cluster_cache_shrink: usize,
    pub allow_color_emoji_fallback: bool,
}

impl Default for TextCacheBudget {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl TextCacheBudget {
    /// Default budget shared by Finder, Settings, Calendar, Notes, and Activity Monitor.
    pub const DEFAULT: Self = Self {
        glyph_cache_max: GLYPH_CACHE_MAX_ENTRIES,
        glyph_cache_shrink: GLYPH_CACHE_SHRINK_CAP,
        ascii_tables_max: ASCII_TABLES_MAX,
        cluster_cache_max: CLUSTER_CACHE_MAX_ENTRIES,
        cluster_cache_shrink: CLUSTER_CACHE_SHRINK_CAP,
        allow_color_emoji_fallback: true,
    };

    /// Compact budget for lightweight utility apps such as Mako Calculator:
    /// 12 ASCII tables, 256 non-ASCII glyphs, and zero color-emoji cluster cache / emoji fallback.
    pub const COMPACT: Self = Self {
        glyph_cache_max: 256,
        glyph_cache_shrink: 64,
        ascii_tables_max: 12,
        cluster_cache_max: 0,
        cluster_cache_shrink: 0,
        allow_color_emoji_fallback: false,
    };
}

/// Cached TrueType glyph rasterizer & layout helper.
pub struct TextEngine {
    regular: OnceCell<Option<Arc<Font>>>,
    semibold: OnceCell<Option<Arc<Font>>>,
    bold: OnceCell<Option<Arc<Font>>>,
    italic: OnceCell<Option<Arc<Font>>>,
    bold_italic: OnceCell<Option<Arc<Font>>>,
    mono: OnceCell<Option<Arc<Font>>>,
    load_face: Option<LoadFontFace>,
    budget: TextCacheBudget,
    ascii_tables: HashMap<AsciiTableKey, AsciiGlyphTable>,
    cache: HashMap<GlyphKey, CachedGlyph>,
    /// The faces with their unusual letters, by `FontFaceSlot`, once one of these is asked for.
    whole: [OnceCell<Option<Arc<Font>>>; 6],
    cluster_cache: HashMap<ClusterKey, Option<CachedColorGlyph>>,
    /// Makes the next, and what draws the characters that none of the fonts has.
    makes_fallback: Option<MakesFallback>,
    fallback: OnceCell<Option<Box<dyn GlyphFallback>>>,
    /// Gentle stem-darkening gamma LUT for crisp macOS-like legibility on dark & light surfaces.
    gamma_lut: [u8; 256],
    /// A light letter while it is drawn, kept for its room.
    strong: Vec<u8>,
    /// The texts cut to fit, while a test watches them.
    cut: Option<Vec<String>>,
}

impl Default for TextEngine {
    fn default() -> Self {
        Self::from_system_fonts(&SystemFonts::default())
    }
}

impl TextEngine {
    pub fn from_system_fonts(fonts: &SystemFonts) -> Self {
        Self::from_system_fonts_with_budget(fonts, TextCacheBudget::DEFAULT)
    }

    pub fn from_system_fonts_with_budget(fonts: &SystemFonts, budget: TextCacheBudget) -> Self {
        let mut gamma_lut = [0u8; 256];
        for (i, slot) in gamma_lut.iter_mut().enumerate() {
            let v = i as f32 / 255.0;
            *slot = (v.powf(LETTER_GAMMA) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }

        Self {
            regular: eager_cell(&fonts.regular),
            semibold: eager_cell(&fonts.semibold),
            bold: eager_cell(&fonts.bold),
            italic: eager_cell(&fonts.italic),
            bold_italic: eager_cell(&fonts.bold_italic),
            mono: eager_cell(&fonts.mono),
            load_face: fonts.load_face,
            budget,
            whole: Default::default(),
            cache: HashMap::with_capacity(budget.glyph_cache_shrink.min(GLYPH_CACHE_INITIAL_CAP)),
            cluster_cache: HashMap::new(),
            makes_fallback: fonts.fallback,
            fallback: OnceCell::new(),
            ascii_tables: HashMap::with_capacity(budget.ascii_tables_max.min(16)),
            gamma_lut,
            strong: Vec::new(),
            cut: None,
        }
    }

    /// Drops cached rasterized glyph bitmaps while retaining parsed shared font handles.
    pub fn clear_caches(&mut self) {
        self.ascii_tables.clear();
        self.ascii_tables.shrink_to_fit();
        self.cache.clear();
        self.cache.shrink_to_fit();
        self.cluster_cache.clear();
        self.cluster_cache.shrink_to_fit();
        self.strong.clear();
        self.strong.shrink_to_fit();
    }

    /// Current entry counts `(ascii_tables, non_ascii_glyphs, emoji_clusters)`.
    pub fn cache_counts(&self) -> (usize, usize, usize) {
        (
            self.ascii_tables.len(),
            self.cache.len(),
            self.cluster_cache.len(),
        )
    }

    fn resolve_slot(&self, slot: FontFaceSlot) -> Option<&Arc<Font>> {
        let cell = match slot {
            FontFaceSlot::Regular => &self.regular,
            FontFaceSlot::Semibold => &self.semibold,
            FontFaceSlot::Bold => &self.bold,
            FontFaceSlot::Italic => &self.italic,
            FontFaceSlot::BoldItalic => &self.bold_italic,
            FontFaceSlot::Mono => &self.mono,
        };
        cell.get_or_init(|| self.load_face.and_then(|loader| load_shared_slot(loader, slot, false)))
            .as_ref()
    }

    pub fn has_truetype(&self) -> bool {
        self.resolve_slot(FontFaceSlot::Regular).is_some()
    }

    pub fn has_mono(&self) -> bool {
        self.resolve_slot(FontFaceSlot::Mono).is_some()
    }

    /// True if the monospace face has already been initialized, without triggering lazy load.
    pub fn mono_loaded(&self) -> bool {
        self.mono.get().is_some()
    }

    /// Installs the monospace TrueType face lazily on first monospace text preview.
    pub fn set_mono_font(&mut self, bytes: &[u8]) {
        Self::install_optional_font(&mut self.mono, bytes);
    }

    /// Installs the bold TrueType face lazily when first requested by a rich-text view.
    pub fn set_bold_font(&mut self, bytes: &[u8]) {
        Self::install_optional_font(&mut self.bold, bytes);
    }

    /// Installs the italic TrueType face lazily when first requested by a rich-text view.
    pub fn set_italic_font(&mut self, bytes: &[u8]) {
        Self::install_optional_font(&mut self.italic, bytes);
    }

    /// Installs the bold-italic TrueType face lazily when first requested by a rich-text view.
    pub fn set_bold_italic_font(&mut self, bytes: &[u8]) {
        Self::install_optional_font(&mut self.bold_italic, bytes);
    }

    fn install_optional_font(slot: &mut OnceCell<Option<Arc<Font>>>, bytes: &[u8]) {
        if bytes.is_empty() || slot.get().and_then(Option::as_ref).is_some() {
            return;
        }
        if let Some(font) = parse_shared_font(bytes) {
            *slot = OnceCell::from(Some(font));
        }
    }

    fn font_for(&self, face: FontFace) -> Option<&Font> {
        self.slot_for(face).and_then(|slot| self.resolve_slot(slot)).map(Arc::as_ref)
    }

    /// The first of the faces that may stand for `face` that there is.
    fn slot_for(&self, face: FontFace) -> Option<FontFaceSlot> {
        use FontFaceSlot as Slot;
        let slots: &[Slot] = match face {
            FontFace::Regular => &[Slot::Regular],
            FontFace::Semibold => &[Slot::Semibold, Slot::Regular],
            FontFace::Bold => &[Slot::Bold, Slot::Semibold, Slot::Regular],
            FontFace::Italic => &[Slot::Italic, Slot::Regular],
            FontFace::BoldItalic => {
                &[Slot::BoldItalic, Slot::Bold, Slot::Semibold, Slot::Italic, Slot::Regular]
            }
            FontFace::Mono => &[Slot::Mono, Slot::Regular],
        };
        slots.iter().copied().find(|&slot| self.resolve_slot(slot).is_some())
    }

    /// The font that draws `ch` in `face`: with an unusual letter, the one that has them all.
    fn font_with(&self, face: FontFace, ch: char) -> Option<&Font> {
        let slot = self.slot_for(face)?;
        let usual = self.resolve_slot(slot)?;
        if usual.lookup_glyph_index(ch) != 0 {
            return Some(usual);
        }
        let whole = self.load_face.filter(|loader| lists(&loader(slot), ch)).and_then(|loader| {
            self.whole[slot as usize].get_or_init(|| load_shared_slot(loader, slot, true)).as_deref()
        });
        Some(whole.unwrap_or(usual))
    }

    /// Whether there is a drawing of `ch`.
    pub fn can_draw(&self, ch: char, face: FontFace) -> bool {
        self.font_with(face, ch).is_none_or(|font| font.lookup_glyph_index(ch) != 0)
            || self.fallback().is_some_and(|fallback| fallback.has(ch))
    }

    /// Whether there is a drawing of `cluster` (a single character or an emoji sequence).
    pub fn can_draw_cluster(&self, cluster: TextCluster<'_>, face: FontFace) -> bool {
        if cluster.is_emoji {
            if !self.budget.allow_color_emoji_fallback {
                return false;
            }
            return self
                .fallback()
                .is_some_and(|fallback| fallback.has_cluster(cluster.text));
        }
        cluster
            .text
            .chars()
            .next()
            .is_some_and(|ch| self.can_draw(ch, face))
    }

    fn fallback(&self) -> Option<&dyn GlyphFallback> {
        self.fallback.get_or_init(|| self.makes_fallback.and_then(|make| make())).as_deref()
    }

    /// `text` without what its font and fallback have no drawing of, which would come out as empty
    /// boxes. All of it when there would be nothing left.
    pub fn without_missing(&self, text: &str, face: FontFace) -> String {
        let mut there = String::with_capacity(text.len());
        for cluster in text_clusters(text) {
            if cluster.text.chars().all(char::is_whitespace) || self.can_draw_cluster(cluster, face)
            {
                there.push_str(cluster.text);
            }
        }
        let collapsed = there.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            text.to_string()
        } else {
            collapsed
        }
    }

    fn get_or_rasterize_cluster(
        &mut self,
        cluster: &str,
        face: FontFace,
        size_px: f32,
        ink_argb: u32,
    ) -> Option<&CachedColorGlyph> {
        if !self.budget.allow_color_emoji_fallback || self.budget.cluster_cache_max == 0 {
            return None;
        }
        let size_half_px = quantize_half_px(size_px);
        let ink_rgb = is_country_flag(cluster).then_some(ink_argb & 0x00FF_FFFF);
        let key = ClusterKey {
            cluster: cluster.into(),
            size_half_px,
            ink_rgb,
        };
        if !self.cluster_cache.contains_key(&key) {
            if self.cluster_cache.len() >= self.budget.cluster_cache_max {
                self.cluster_cache.clear();
                self.cluster_cache.shrink_to(self.budget.cluster_cache_shrink);
            }
            let actual_px = (size_half_px as f32) * 0.5;
            let is_bold = matches!(
                face,
                FontFace::Semibold | FontFace::Bold | FontFace::BoldItalic
            );
            let rgb = (
                ((ink_argb >> 16) & 0xFF) as u8,
                ((ink_argb >> 8) & 0xFF) as u8,
                (ink_argb & 0xFF) as u8,
            );
            let entry = self
                .fallback()
                .and_then(|fb| fb.cluster(cluster, is_bold, actual_px, rgb))
                .and_then(|glyph| match glyph.pixels {
                    FallbackPixels::ColorBgraPremul(pixels)
                        if glyph.width > 0
                            && glyph.height > 0
                            && pixels.len() == glyph.width * glyph.height =>
                    {
                        let metrics = Metrics {
                            xmin: glyph.left,
                            ymin: glyph.bottom,
                            width: glyph.width,
                            height: glyph.height,
                            advance_width: glyph.advance,
                            ..Metrics::default()
                        };
                        Some(CachedColorGlyph {
                            metrics,
                            bitmap: IconBitmap::new(
                                glyph.width as u32,
                                glyph.height as u32,
                                pixels,
                            ),
                        })
                    }
                    _ => None,
                });
            self.cluster_cache.insert(key.clone(), entry);
        }
        self.cluster_cache.get(&key).and_then(Option::as_ref)
    }

    /// Draws `ch`, with the fallback's drawing when the face has none.
    fn rasterize(&self, face: FontFace, ch: char, size_half_px: u16) -> Option<CachedGlyph> {
        let font = self.font_with(face, ch)?;
        let actual_px = (size_half_px as f32) * 0.5;
        let drawn = (font.lookup_glyph_index(ch) == 0 && !ch.is_whitespace())
            .then(|| {
                let is_bold =
                    matches!(face, FontFace::Semibold | FontFace::Bold | FontFace::BoldItalic);
                self.fallback()?.glyph(ch, is_bold, actual_px)
            })
            .flatten();
        let (metrics, mut bitmap) = match drawn {
            Some(glyph) => {
                let metrics = Metrics {
                    xmin: glyph.left,
                    ymin: glyph.bottom,
                    width: glyph.width,
                    height: glyph.height,
                    advance_width: glyph.advance,
                    ..Metrics::default()
                };
                match glyph.pixels {
                    FallbackPixels::Alpha(coverage) => (metrics, coverage),
                    FallbackPixels::ColorBgraPremul(_) => font.rasterize(ch, actual_px),
                }
            }
            None => font.rasterize(ch, actual_px),
        };
        for cov in &mut bitmap {
            *cov = self.gamma_lut[*cov as usize];
        }
        Some(CachedGlyph { metrics, bitmap })
    }

    /// The table of `(face, size_half_px)`, which is there once a letter of it has been drawn.
    fn ascii_table(&mut self, face: FontFace, size_half_px: u16) -> &mut AsciiGlyphTable {
        let key = AsciiTableKey { face, size_half_px };
        if self.ascii_tables.len() >= self.budget.ascii_tables_max.max(1)
            && !self.ascii_tables.contains_key(&key)
        {
            self.ascii_tables.clear();
        }
        self.ascii_tables.entry(key).or_insert_with(AsciiGlyphTable::new)
    }

    #[inline]
    fn get_or_rasterize(&mut self, face: FontFace, ch: char, size_px: f32) -> Option<&CachedGlyph> {
        let size_half_px = quantize_half_px(size_px);
        if matches!(ch, ' '..='~') {
            let slot = ch as usize - 0x20;
            if self.ascii_table(face, size_half_px).slots[slot].is_none() {
                let drawn = self.rasterize(face, ch, size_half_px)?;
                self.ascii_table(face, size_half_px).slots[slot] = Some(drawn);
            }
            return self.ascii_table(face, size_half_px).slots[slot].as_ref();
        }
        let key = GlyphKey { face, ch, size_half_px };
        if !self.cache.contains_key(&key) {
            if self.cache.len() >= self.budget.glyph_cache_max.max(1) {
                self.cache.clear();
                self.cache.shrink_to(self.budget.glyph_cache_shrink);
            }
            let drawn = self.rasterize(face, ch, size_half_px)?;
            self.cache.insert(key, drawn);
        }
        self.cache.get(&key)
    }

    /// Draws the ASCII letters of `text` that its table lacks, so that a loop over `text` can read
    /// them all from there.
    fn warm_ascii_table(&mut self, face: FontFace, size_half_px: u16, text: &str) {
        for ch in text.chars().filter(|ch| matches!(ch, ' '..='~')) {
            let slot = ch as usize - 0x20;
            if self.ascii_table(face, size_half_px).slots[slot].is_none() {
                let drawn = self.rasterize(face, ch, size_half_px);
                self.ascii_table(face, size_half_px).slots[slot] = drawn;
            }
        }
    }

    fn cluster_advance(&mut self, cluster: TextCluster<'_>, face: FontFace, size_px: f32) -> f32 {
        if cluster.is_emoji
            && let Some(g) =
                self.get_or_rasterize_cluster(cluster.text, face, size_px, DEFAULT_MEASURE_ARGB)
        {
            return g.metrics.advance_width;
        }
        if self.has_truetype() {
            let Some(first) = cluster.text.chars().next() else {
                return 0.0;
            };
            self.get_or_rasterize(face, first, size_px)
                .map_or(size_px * 0.5, |g| g.metrics.advance_width)
        } else {
            let scale = (size_px / 9.0).round().max(1.0) as usize;
            (6 * scale * cluster.char_len()) as f32
        }
    }

    /// Measures horizontal advance width of `text` in pixels.
    pub fn measure_width(&mut self, text: &str, face: FontFace, size_px: f32) -> f32 {
        if !self.has_truetype() && !contains_emoji_cluster(text) {
            let scale = (size_px / 9.0).round().max(1.0) as usize;
            return fallback_measure(text, scale) as f32;
        }
        let size_half_px = (size_px.clamp(8.0, MAX_TEXT_PX) * 2.0).round() as u16;
        if has_a_table(text) {
            self.warm_ascii_table(face, size_half_px, text);
            if let Some(tbl) = self.ascii_tables.get(&AsciiTableKey { face, size_half_px }) {
                let mut width = 0.0_f32;
                for b in text.bytes() {
                    if let Some(g) = &tbl.slots[(b - 0x20) as usize]
                    {
                        width += g.metrics.advance_width;
                    }
                }
                return width;
            }
        }
        let mut width = 0.0_f32;
        for cluster in text_clusters(text) {
            width += self.cluster_advance(cluster, face, size_px);
        }
        width
    }

    /// Whether `text` is wider than `most` pixels, without drawing any of it: for what may never be
    /// seen. What another font has to draw (Japanese, a symbol) counts as wide as it is high.
    pub fn is_wider(&mut self, text: &str, face: FontFace, size_px: f32, most: f32) -> bool {
        if self.font_for(face).is_none() {
            return self.measure_width(text, face, size_px) > most;
        }
        let px = (size_px.clamp(8.0, MAX_TEXT_PX) * 2.0).round() * 0.5;
        let mut width = 0.0_f32;
        text.chars().any(|ch| {
            let Some(font) = self.font_with(face, ch) else { return false };
            let is_missing = font.lookup_glyph_index(ch) == 0 && !ch.is_whitespace();
            width += if is_missing { px } else { font.metrics(ch, px).advance_width };
            width > most
        })
    }

    /// Measures cumulative x-offsets (`0..=chars.len()`) for rich-text caret & hit-testing.
    ///
    /// Multi-codepoint emoji clusters assign their full visual advance to the cluster span so
    /// `offsets[cluster.char_start]` is the left edge and `offsets[cluster.char_end]` is the right
    /// edge (with trailing codepoints inside the cluster sharing the right-edge offset so line
    /// wrapping never splits a cluster).
    pub fn measure_char_offsets(&mut self, text: &str, face: FontFace, size_px: f32) -> Vec<f32> {
        let mut xs = Vec::with_capacity(text.chars().count() + 1);
        let mut acc = 0.0_f32;
        xs.push(0.0);
        for cluster in text_clusters(text) {
            acc += self.cluster_advance(cluster, face, size_px);
            for _ in 0..cluster.char_len() {
                xs.push(acc);
            }
        }
        xs
    }

    /// Draws a rich-text span at `(x0, baseline_y)` with optional highlight background, underline,
    /// and strikethrough, returning its horizontal advance width in pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_decorated_span(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        x0: f32,
        baseline_y: f32,
        face: FontFace,
        size_px: f32,
        text_argb: u32,
        decor: SpanDecoration,
    ) -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let width = self.measure_width(text, face, size_px);
        if let Some(bg) = decor.highlight_argb {
            let top = (baseline_y - size_px * 0.88).round();
            let h = (size_px * 1.18).round().max(1.0);
            canvas.fill_rounded_rect(RectF::new(x0 - 1.0, top, width + 2.0, h), 3.0, bg);
        }
        self.draw_baseline(canvas, text, x0, baseline_y, face, size_px, text_argb);
        let stroke_h = (size_px / 13.0).max(1.0).round();
        if decor.underline {
            let uy = (baseline_y + (size_px * 0.14).max(1.5)).round();
            canvas.fill_rect(RectF::new(x0, uy, width, stroke_h), text_argb);
        }
        if decor.strikethrough {
            let sy = (baseline_y - size_px * 0.28).round();
            canvas.fill_rect(RectF::new(x0, sy, width, stroke_h), text_argb);
        }
        width
    }

    /// Draws single-line text clipped to `rect` (with automatic `"..."` truncation), vertically
    /// centered inside `rect`.
    pub fn draw_text_in_rect(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        if text.is_empty() || rect.width <= 4.0 || rect.height <= 4.0 || !canvas.is_visible(rect) {
            return;
        }
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        if sub.clip.is_empty() {
            return;
        }
        let (display, _) = self.ellipsize_measured(text, face, size_px, rect.width);
        let baseline_y = rect.center_y() + size_px * BASELINE;
        self.draw_baseline(&mut sub, &display, rect.x, baseline_y, face, size_px, argb);
    }

    /// Draws right-aligned single-line text vertically centered inside `rect`.
    pub fn draw_text_right(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        if text.is_empty() || rect.width <= 4.0 || !canvas.is_visible(rect) {
            return;
        }
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        if sub.clip.is_empty() {
            return;
        }
        let (display, tw) = self.ellipsize_measured(text, face, size_px, rect.width);
        let x = (rect.right() - tw).max(rect.x);
        let baseline_y = rect.center_y() + size_px * BASELINE;
        self.draw_baseline(&mut sub, &display, x, baseline_y, face, size_px, argb);
    }

    /// Draws horizontally & vertically centered single-line text inside `rect`.
    pub fn draw_text_centered(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        if text.is_empty() || rect.width <= 4.0 || !canvas.is_visible(rect) {
            return;
        }
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        if sub.clip.is_empty() {
            return;
        }
        let (display, tw) = self.ellipsize_measured(text, face, size_px, rect.width);
        let x = rect.x + ((rect.width - tw) * 0.5).max(0.0);
        let baseline_y = rect.center_y() + size_px * BASELINE;
        self.draw_baseline(&mut sub, &display, x, baseline_y, face, size_px, argb);
    }

    /// Draws `text` in `rect` with each digit in a cell as wide as the widest digit, so a
    /// running readout does not shift sideways as its digits change. `align` places it: 0 at
    /// the left, 0.5 in the middle, 1 at the right.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_tabular(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size: f32,
        argb: u32,
        align: f32,
    ) {
        let cell = ('0'..='9')
            .map(|digit| self.measure_width(digit.encode_utf8(&mut [0; 4]), face, size))
            .fold(0.0_f32, f32::max);
        // Measured twice rather than kept: a running stopwatch draws this every frame, and
        // a frame allocates nothing.
        let mut total = 0.0;
        for ch in text.chars() {
            total += if ch.is_ascii_digit() {
                cell
            } else {
                self.measure_width(ch.encode_utf8(&mut [0; 4]), face, size)
            };
        }
        let mut x = (rect.x + (rect.width - total) * align).max(rect.x).round();
        let mut clipped = canvas.with_clip(ClipRect::from_rect_f(rect));
        for ch in text.chars() {
            let own = self.measure_width(ch.encode_utf8(&mut [0; 4]), face, size);
            let width = if ch.is_ascii_digit() { cell } else { own };
            let at = (x + (width - own) * 0.5).round();
            // Room past the glyph's advance for its edge.
            let slot = RectF::new(at, rect.y, own + size * 0.25, rect.height);
            self.draw_text_in_rect(
                &mut clipped,
                ch.encode_utf8(&mut [0; 4]),
                slot,
                face,
                size,
                argb,
            );
            x += width;
        }
    }

    /// Draws up to 2 centered lines of text (used for Icon/Grid View labels).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_two_lines_centered(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        argb: u32,
        selected_pill_bg: Option<u32>,
    ) {
        if text.is_empty() || rect.width <= 8.0 {
            return;
        }
        let max_w = rect.width;
        let line_h = (size_px * 1.28).round();

        // Fast zero-allocation path for single-line labels (most icon names).
        let full_w = self.measure_width(text, face, size_px);
        if full_w <= max_w {
            let lx = rect.x + ((max_w - full_w) * 0.5).max(0.0);
            let ly = rect.y;
            if let Some(pill_bg) = selected_pill_bg {
                let pad_x = 5.0;
                canvas.fill_rounded_rect(
                    RectF::new(
                        (lx - pad_x).max(rect.x),
                        ly,
                        (full_w + pad_x * 2.0).min(rect.width),
                        line_h,
                    ),
                    4.0,
                    pill_bg,
                );
            }
            let mut sub = canvas.with_clip(ClipRect::from_rect_f(RectF::new(
                rect.x,
                ly,
                rect.width,
                line_h + 2.0,
            )));
            self.draw_baseline(&mut sub, text, lx, ly + size_px * 0.92, face, size_px, argb);
            return;
        }

        let (line1, w1, line2, w2) = self.split_two_lines_measured(text, face, size_px, max_w);
        let lines: [(&str, f32); 2] = [(line1, w1), (&line2, w2)];
        for (i, (line, raw_w)) in lines.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let tw = raw_w.min(max_w);
            let lx = rect.x + ((max_w - tw) * 0.5).max(0.0);
            let ly = rect.y + (i as f32) * line_h;
            if let Some(pill_bg) = selected_pill_bg {
                let pad_x = 5.0;
                canvas.fill_rounded_rect(
                    RectF::new(
                        (lx - pad_x).max(rect.x),
                        ly,
                        (tw + pad_x * 2.0).min(rect.width),
                        line_h,
                    ),
                    4.0,
                    pill_bg,
                );
            }
            let mut sub = canvas.with_clip(ClipRect::from_rect_f(RectF::new(
                rect.x,
                ly,
                rect.width,
                line_h + 2.0,
            )));
            self.draw_baseline(&mut sub, line, lx, ly + size_px * 0.92, face, size_px, argb);
        }
    }

    /// Draws an editable text field with optional selection highlight and caret.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_editable_text(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        rect: RectF,
        face: FontFace,
        size_px: f32,
        text_argb: u32,
        selection: Option<(usize, usize)>,
        selection_bg: u32,
        cursor_char: usize,
        caret_argb: u32,
    ) {
        let mut sub = canvas.with_clip(ClipRect::from_rect_f(rect));
        let char_xs = self.measure_char_offsets(text, face, size_px);

        let cur_idx = cursor_char.min(char_xs.len().saturating_sub(1));
        let caret_rel_x = char_xs[cur_idx];
        let scroll_x = (caret_rel_x - (rect.width - 8.0)).max(0.0);
        let draw_x = rect.x + 4.0 - scroll_x;

        if let Some((a, b)) = selection {
            let lo = a.min(b).min(char_xs.len().saturating_sub(1));
            let hi = a.max(b).min(char_xs.len().saturating_sub(1));
            if hi > lo {
                let sx0 = draw_x + char_xs[lo];
                let sx1 = draw_x + char_xs[hi];
                sub.fill_rounded_rect(
                    RectF::new(
                        sx0,
                        rect.y + 2.0,
                        (sx1 - sx0).max(2.0),
                        (rect.height - 4.0).max(6.0),
                    ),
                    3.0,
                    selection_bg,
                );
            }
        }

        let baseline_y = rect.center_y() + size_px * BASELINE;
        self.draw_baseline(&mut sub, text, draw_x, baseline_y, face, size_px, text_argb);

        let cx = (draw_x + caret_rel_x).round();
        sub.fill_rect(
            RectF::new(cx, rect.y + 3.0, 1.5, (rect.height - 6.0).max(8.0)),
            caret_argb,
        );
    }

    /// From here on, keeps the texts that had to be cut to fit: a test reads them to find the
    /// labels a translation made too long.
    pub fn watch_cut(&mut self) {
        self.cut = Some(Vec::new());
    }

    /// The texts cut since the last call, when they are being watched.
    pub fn take_cut(&mut self) -> Vec<String> {
        self.cut.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Zero-allocation ellipsize when `text` fits, returning `(display_text, measured_width)`.
    fn ellipsize_measured<'a>(
        &mut self,
        text: &'a str,
        face: FontFace,
        size_px: f32,
        max_width: f32,
    ) -> (Cow<'a, str>, f32) {
        let full_w = self.measure_width(text, face, size_px);
        if full_w <= max_width {
            return (Cow::Borrowed(text), full_w);
        }
        if let Some(cut) = &mut self.cut {
            cut.push(text.to_string());
        }
        let ellipsis = "...";
        let ell_w = self.measure_width(ellipsis, face, size_px);
        let budget = (max_width - ell_w).max(0.0);
        let mut out = String::with_capacity(text.len().min(64) + 3);
        let mut acc = 0.0_f32;
        let has_tt = self.has_truetype();
        if has_tt && has_a_table(text) {
            let size_half_px = (size_px.clamp(8.0, MAX_TEXT_PX) * 2.0).round() as u16;
            self.warm_ascii_table(face, size_half_px, text);
            if let Some(tbl) = self.ascii_tables.get(&AsciiTableKey { face, size_half_px }) {
                let mut end = 0usize;
                for (i, b) in text.bytes().enumerate() {
                    let w = tbl.slots[(b - 0x20) as usize]
                        .as_ref()
                        .map_or(size_px * 0.5, |g| g.metrics.advance_width);
                    if acc + w > budget {
                        break;
                    }
                    acc += w;
                    end = i + 1;
                }
                out.push_str(&text[..end]);
                out.push_str(ellipsis);
                return (Cow::Owned(out), acc + ell_w);
            }
        }
        for cluster in text_clusters(text) {
            let w = self.cluster_advance(cluster, face, size_px);
            if acc + w > budget {
                break;
            }
            acc += w;
            out.push_str(cluster.text);
        }
        out.push_str(ellipsis);
        (Cow::Owned(out), acc + ell_w)
    }

    /// Truncates `text` to fit within `max_width`, appending `"..."` if truncated.
    pub fn ellipsize(&mut self, text: &str, face: FontFace, size_px: f32, max_width: f32) -> String {
        self.ellipsize_measured(text, face, size_px, max_width)
            .0
            .into_owned()
    }

    fn split_two_lines_measured<'a>(
        &mut self,
        text: &'a str,
        face: FontFace,
        size_px: f32,
        max_w: f32,
    ) -> (&'a str, f32, Cow<'a, str>, f32) {
        let mut split_byte = 0usize;
        let mut last_space = None;
        let mut acc = 0.0_f32;
        let has_tt = self.has_truetype();
        if has_tt && has_a_table(text) {
            let size_half_px = (size_px.clamp(8.0, MAX_TEXT_PX) * 2.0).round() as u16;
            self.warm_ascii_table(face, size_half_px, text);
            if let Some(tbl) = self.ascii_tables.get(&AsciiTableKey { face, size_half_px }) {
                for (byte_idx, b) in text.bytes().enumerate() {
                    let w = tbl.slots[(b - 0x20) as usize]
                        .as_ref()
                        .map_or(size_px * 0.5, |g| g.metrics.advance_width);
                    if acc + w > max_w && byte_idx > 0 {
                        split_byte = last_space.unwrap_or(byte_idx);
                        break;
                    }
                    if matches!(b, b' ' | b'-' | b'_') {
                        last_space = Some(byte_idx + 1);
                    }
                    acc += w;
                    split_byte = byte_idx + 1;
                }
                let line1 = text[..split_byte].trim_end();
                let w1 = self.measure_width(line1, face, size_px);
                let rest = text[split_byte..].trim_start();
                if rest.is_empty() {
                    return (line1, w1, Cow::Borrowed(""), 0.0);
                }
                let (line2, w2) = self.ellipsize_measured(rest, face, size_px, max_w);
                return (line1, w1, line2, w2);
            }
        }
        for cluster in text_clusters(text) {
            let w = self.cluster_advance(cluster, face, size_px);
            if acc + w > max_w && cluster.byte_start > 0 {
                split_byte = last_space.unwrap_or(cluster.byte_start);
                break;
            }
            if matches!(cluster.text, " " | "-" | "_") {
                last_space = Some(cluster.byte_end);
            }
            acc += w;
            split_byte = cluster.byte_end;
        }
        let line1 = text[..split_byte].trim_end();
        let w1 = self.measure_width(line1, face, size_px);
        let rest = text[split_byte..].trim_start();
        if rest.is_empty() {
            (line1, w1, Cow::Borrowed(""), 0.0)
        } else {
            let (line2, w2) = self.ellipsize_measured(rest, face, size_px, max_w);
            (line1, w1, line2, w2)
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_baseline(
        &mut self,
        canvas: &mut Canvas<'_>,
        text: &str,
        x0: f32,
        baseline_y: f32,
        face: FontFace,
        size_px: f32,
        argb: u32,
    ) {
        let has_tt = self.has_truetype();
        if !has_tt && !contains_emoji_cluster(text) {
            let scale = (size_px / 9.0).round().max(1.0) as usize;
            let ty = (baseline_y - (7 * scale) as f32).round() as i32;
            fallback_draw_text(
                canvas.pixels,
                (canvas.width, canvas.height),
                text,
                (x0.round() as i32, ty),
                argb,
                1.0,
                scale,
            );
            return;
        }

        let opacity = ((argb >> 24) & 0xFF) as f32 / 255.0;
        let curve = letter_curve(argb);
        let mut strong = std::mem::take(&mut self.strong);
        if has_a_table(text) {
            let size_half_px = (size_px.clamp(8.0, MAX_TEXT_PX) * 2.0).round() as u16;
            self.warm_ascii_table(face, size_half_px, text);
            if let Some(tbl) = self.ascii_tables.get(&AsciiTableKey { face, size_half_px }) {
                let mut pen_x = x0;
                let clip_x0 = canvas.clip.x0;
                let clip_x1 = canvas.clip.x1 as f32;
                for b in text.bytes() {
                    if pen_x > clip_x1 {
                        break;
                    }
                    let Some(glyph) = &tbl.slots[(b - 0x20) as usize] else {
                        continue;
                    };
                    let gx = (pen_x + glyph.metrics.xmin as f32).round() as i32;
                    let gy = (baseline_y - glyph.metrics.height as f32 - glyph.metrics.ymin as f32)
                        .round() as i32;
                    let gw = glyph.metrics.width;
                    let gh = glyph.metrics.height;
                    if gw > 0 && gh > 0 && gx + gw as i32 > clip_x0 {
                        let letter = through(curve, &glyph.bitmap, &mut strong);
                        canvas.blit_alpha_mask(letter, gw, gh, gx, gy, argb);
                    }
                    pen_x += glyph.metrics.advance_width;
                }
                self.strong = strong;
                return;
            }
        }

        let mut pen_x = x0;
        for cluster in text_clusters(text) {
            if pen_x > canvas.clip.x1 as f32 {
                break;
            }
            if cluster.is_emoji
                && let Some(glyph) = self.get_or_rasterize_cluster(cluster.text, face, size_px, argb)
            {
                let gx = (pen_x + glyph.metrics.xmin as f32).round();
                let gy = (baseline_y - glyph.metrics.height as f32 - glyph.metrics.ymin as f32)
                    .round();
                let gw = glyph.metrics.width as f32;
                let gh = glyph.metrics.height as f32;
                let adv = glyph.metrics.advance_width;
                if gw > 0.0 && gh > 0.0 && gx + gw > canvas.clip.x0 as f32 {
                    canvas.blit_bitmap(&glyph.bitmap, RectF::new(gx, gy, gw, gh), opacity);
                }
                pen_x += adv;
                continue;
            }

            if !has_tt {
                let scale = (size_px / 9.0).round().max(1.0) as usize;
                let ty = (baseline_y - (7 * scale) as f32).round() as i32;
                fallback_draw_text(
                    canvas.pixels,
                    (canvas.width, canvas.height),
                    cluster.text,
                    (pen_x.round() as i32, ty),
                    argb,
                    1.0,
                    scale,
                );
                pen_x += (6 * scale * cluster.char_len()) as f32;
                continue;
            }

            let Some(ch) = cluster.text.chars().next() else {
                continue;
            };
            let glyph = match self.get_or_rasterize(face, ch, size_px) {
                Some(g) => g,
                None => continue,
            };
            let gx = (pen_x + glyph.metrics.xmin as f32).round() as i32;
            let gy = (baseline_y - glyph.metrics.height as f32 - glyph.metrics.ymin as f32).round()
                as i32;
            let gw = glyph.metrics.width;
            let gh = glyph.metrics.height;
            let adv = glyph.metrics.advance_width;

            if gw > 0 && gh > 0 && gx + gw as i32 > canvas.clip.x0 {
                let letter = through(curve, &glyph.bitmap, &mut strong);
                canvas.blit_alpha_mask(letter, gw, gh, gx, gy, argb);
            }
            pen_x += adv;
        }
        self.strong = strong;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_text_measures_and_ellipsizes_safely() {
        let mut engine = TextEngine::default();
        let w = engine.measure_width("Documents", FontFace::Regular, 13.0);
        assert!(w > 10.0);
        let truncated =
            engine.ellipsize("A_Very_Long_Filename_Example.txt", FontFace::Regular, 13.0, 50.0);
        assert!(truncated.ends_with("..."));
    }

    #[test]
    fn rich_font_faces_fall_back_cleanly_and_draw_decorations() {
        let mut engine = TextEngine::default();
        for face in [
            FontFace::Regular,
            FontFace::Semibold,
            FontFace::Bold,
            FontFace::Italic,
            FontFace::BoldItalic,
            FontFace::Mono,
        ] {
            let offsets = engine.measure_char_offsets("Notes", face, 14.0);
            assert_eq!(offsets.len(), 6);
            assert!(offsets[5] > offsets[0]);
        }

        let mut pixels = vec![0xFF_FFFFFFu32; 120 * 40];
        let mut canvas = Canvas::new(&mut pixels, 120, 40);
        let adv = engine.draw_decorated_span(
            &mut canvas,
            "Hi",
            10.0,
            24.0,
            FontFace::BoldItalic,
            14.0,
            0xFF_1D1D22,
            SpanDecoration {
                underline: true,
                strikethrough: true,
                highlight_argb: Some(0x88_FFD60A),
            },
        );
        assert!(adv > 0.0);
        assert!(pixels.iter().any(|&p| p != 0xFF_FFFFFF));
    }

    #[test]
    fn lazy_face_loader_is_invoked_only_for_requested_faces() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        static REGULAR_CALLS: AtomicUsize = AtomicUsize::new(0);
        static ITALIC_CALLS: AtomicUsize = AtomicUsize::new(0);
        static MONO_CALLS: AtomicUsize = AtomicUsize::new(0);

        fn count_loader(slot: FontFaceSlot) -> Cow<'static, [u8]> {
            match slot {
                FontFaceSlot::Regular => {
                    REGULAR_CALLS.fetch_add(1, Ordering::Relaxed);
                }
                FontFaceSlot::Italic => {
                    ITALIC_CALLS.fetch_add(1, Ordering::Relaxed);
                }
                FontFaceSlot::Mono => {
                    MONO_CALLS.fetch_add(1, Ordering::Relaxed);
                }
                _ => {}
            }
            Cow::Borrowed(&[])
        }

        let fonts = SystemFonts {
            load_face: Some(count_loader),
            ..SystemFonts::default()
        };
        let mut engine = TextEngine::from_system_fonts(&fonts);
        // Constructing TextEngine must not eagerly load any face.
        assert_eq!(REGULAR_CALLS.load(Ordering::Relaxed), 0);
        assert_eq!(ITALIC_CALLS.load(Ordering::Relaxed), 0);
        assert_eq!(MONO_CALLS.load(Ordering::Relaxed), 0);

        // Measuring Regular only probes Regular, never Italic or Mono.
        let _ = engine.measure_width("Hello", FontFace::Regular, 13.0);
        assert_eq!(REGULAR_CALLS.load(Ordering::Relaxed), 1);
        assert_eq!(ITALIC_CALLS.load(Ordering::Relaxed), 0);
        assert_eq!(MONO_CALLS.load(Ordering::Relaxed), 0);

        // Second measure caches the OnceCell result (no repeat loader call).
        let _ = engine.measure_width("World", FontFace::Regular, 13.0);
        assert_eq!(REGULAR_CALLS.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn color_emoji_clusters_measure_ellipsize_and_blit_in_color() {
        struct FakeColorEmoji;
        impl GlyphFallback for FakeColorEmoji {
            fn has(&self, _ch: char) -> bool {
                false
            }
            fn glyph(&self, _ch: char, _bold: bool, _px: f32) -> Option<shell_ports::FallbackGlyph> {
                None
            }
            fn has_cluster(&self, cluster: &str) -> bool {
                matches!(cluster, "😀" | "👍🏿" | "🧑‍💻")
            }
            fn cluster(
                &self,
                cluster: &str,
                _bold: bool,
                px: f32,
                _ink: (u8, u8, u8),
            ) -> Option<shell_ports::FallbackGlyph> {
                if !self.has_cluster(cluster) {
                    return None;
                }
                let side = px.round().max(10.0) as usize;
                // Distinct premultiplied warm yellow pixel `0xFF_FFCC22`.
                let pixels = vec![0xFF_FFCC22u32; side * side];
                Some(shell_ports::FallbackGlyph {
                    left: 0,
                    bottom: -2,
                    width: side,
                    height: side,
                    advance: side as f32 + 2.0,
                    pixels: FallbackPixels::ColorBgraPremul(pixels),
                })
            }
        }

        let fonts = SystemFonts {
            fallback: Some(|| Some(Box::new(FakeColorEmoji))),
            ..SystemFonts::default()
        };
        let mut engine = TextEngine::from_system_fonts(&fonts);

        // Compound ZWJ & toned clusters stay atomic in offsets and ellipsizing.
        let s = "A👍🏿🧑‍💻";
        let offsets = engine.measure_char_offsets(s, FontFace::Regular, 16.0);
        assert_eq!(offsets.len(), s.chars().count() + 1);
        let emoji_w = offsets[3] - offsets[1];
        assert!((emoji_w - 18.0).abs() < 0.01, "expected 18px cluster advance, got {emoji_w}");
        assert_eq!(offsets[2], offsets[3], "trailing char shares right edge of cluster");
        assert_eq!(offsets[4], offsets[6], "ZWJ cluster spans atomically");

        // 4 clusters = 72px; with 5x7 fallback ellipsis ("..." = 36px at scale 2), budget 58 - 36 = 22px
        // fits the first whole cluster ("👍🏿", 18px) and stops before the second ("🧑‍💻", 18px).
        let cut = engine.ellipsize("👍🏿🧑‍💻😀😀", FontFace::Regular, 16.0, 58.0);
        assert_eq!(cut, "👍🏿...");

        // Blitting preserves the emoji's full color rather than tinting it to the text ink.
        let mut pixels = vec![0xFF_FFFFFFu32; 80 * 32];
        let mut canvas = Canvas::new(&mut pixels, 80, 32);
        engine.draw_text_in_rect(
            &mut canvas,
            "😀",
            RectF::new(4.0, 4.0, 60.0, 24.0),
            FontFace::Regular,
            16.0,
            0xFF_1D1D22,
        );
        assert!(
            pixels.contains(&0xFF_FFCC22),
            "expected color emoji pixel 0xFF_FFCC22 on canvas"
        );
    }

    #[test]
    fn compact_budget_bounds_caches_skips_emoji_fallback_and_clears_cleanly() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static FALLBACK_CALLS: AtomicUsize = AtomicUsize::new(0);
        fn make_fb() -> Option<Box<dyn GlyphFallback>> {
            FALLBACK_CALLS.fetch_add(1, Ordering::Relaxed);
            None
        }
        let fonts = SystemFonts {
            load_face: Some(|slot| Cow::Borrowed(crate::ipanema(slot).unwrap_or_default())),
            fallback: Some(make_fb),
            ..SystemFonts::default()
        };
        let mut engine = TextEngine::from_system_fonts_with_budget(&fonts, TextCacheBudget::COMPACT);
        assert!(!engine.has_mono());
        assert!(!engine.can_draw_cluster(
            text_clusters("😀").next().unwrap(),
            FontFace::Regular
        ));
        assert_eq!(FALLBACK_CALLS.load(Ordering::Relaxed), 0);

        for i in 0..20 {
            let _ = engine.measure_width("0123456789", FontFace::Regular, 14.0 + i as f32 * 2.0);
        }
        let (ascii, non_ascii, clusters) = engine.cache_counts();
        assert!(ascii <= TextCacheBudget::COMPACT.ascii_tables_max);
        assert!(non_ascii <= TextCacheBudget::COMPACT.glyph_cache_max);
        assert_eq!(clusters, 0);

        engine.clear_caches();
        assert_eq!(engine.cache_counts(), (0, 0, 0));
    }
}

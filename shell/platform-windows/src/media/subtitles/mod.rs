//! Subtitle engine and compositor for Mako Media (`mako-media.exe`).
//!
//! Unifies:
//! - External & embedded text subtitles (`SRT`, `WebVTT`, and `ASS/SSA` fallback) rendered via
//!   DirectWrite/Direct2D.
//! - Optional runtime-loaded `libass` rendering for fully styled `ASS/SSA` tracks.
//! - Bitmap subtitle overlays (`PGS`, `VobSub`, `DVB`) composited through the same premultiplied
//!   BGRA8 Direct2D overlay pipeline.

pub(crate) mod libass_ffi;
pub mod renderer;

pub use renderer::{SubtitleCompositor, SubtitlePaintKey};

use std::collections::VecDeque;
use std::io::Read;
use std::path::Path;

use media_core::{
    BitmapSubtitleFrame, MAX_SUBTITLE_DELAY_MS, MIN_SUBTITLE_DELAY_MS, MediaError,
    SubtitleAlignment, SubtitleCue, SubtitleFormat, SubtitleTimeline, parse_ass_dialogue_text,
    parse_ass_fallback, parse_subtitles,
};

use self::libass_ffi::LibassTrackSession;

/// Maximum retained bitmap subtitle frames (PGS/VobSub) in memory at once.
const MAX_BITMAP_FRAMES: usize = 64;

/// Largest subtitle file that is read. A whole film's are far below one megabyte.
const MAX_SUBTITLE_FILE_BYTES: u64 = 16 * 1024 * 1024;

fn read_up_to(path: &Path, limit: u64) -> Result<Vec<u8>, MediaError> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| MediaError::NotFound {
            path: path.display().to_string(),
        })?;
    if bytes.len() as u64 > limit {
        return Err(MediaError::StreamLimitExceeded {
            detail: format!("subtitle file above {limit} bytes"),
        });
    }
    Ok(bytes)
}

/// Active rendering backend chosen for the currently loaded subtitle track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveSubtitleMode {
    None,
    TextDirectWrite,
    StyledLibass,
    BitmapOverlay,
}

/// Resolved subtitle content to paint on the current video frame.
pub enum SubtitleRenderContent<'a> {
    Empty,
    Text(Vec<&'a SubtitleCue>),
    Bitmap(&'a BitmapSubtitleFrame),
}

/// Stateful subtitle track manager coordinating `SubtitleTimeline`, optional `libass`, and
/// bitmap overlay frames.
pub struct SubtitleEngine {
    timeline: SubtitleTimeline,
    libass: Option<LibassTrackSession>,
    bitmap_frames: VecDeque<BitmapSubtitleFrame>,
    mode: ActiveSubtitleMode,
}

impl Default for SubtitleEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl SubtitleEngine {
    /// Creates an empty subtitle engine (zero allocations, zero DLLs loaded).
    pub fn new() -> Self {
        Self {
            timeline: SubtitleTimeline::default(),
            libass: None,
            bitmap_frames: VecDeque::new(),
            mode: ActiveSubtitleMode::None,
        }
    }

    pub const fn mode(&self) -> ActiveSubtitleMode {
        self.mode
    }

    pub const fn timeline(&self) -> &SubtitleTimeline {
        &self.timeline
    }

    /// Clears all loaded subtitle state and releases `libass` resources immediately.
    pub fn clear(&mut self) {
        self.timeline.clear();
        self.libass = None;
        self.bitmap_frames.clear();
        self.mode = ActiveSubtitleMode::None;
    }

    /// Loads an external sidecar subtitle file (`.srt`, `.vtt`, `.ass`, `.ssa`), decoding UTF-8
    /// with a graceful Windows-1252/Latin-1 fallback for legacy files.
    pub fn load_external_file(
        &mut self,
        path: &Path,
        format: SubtitleFormat,
    ) -> Result<(), MediaError> {
        let bytes = read_up_to(path, MAX_SUBTITLE_FILE_BYTES)?;
        self.load_from_bytes(&bytes, format);
        Ok(())
    }

    /// Loads an in-memory subtitle document according to `format`.
    pub fn load_from_bytes(&mut self, bytes: &[u8], format: SubtitleFormat) {
        self.clear();
        let text = decode_subtitle_bytes(bytes);

        if format == SubtitleFormat::Ass {
            if let Some(session) = LibassTrackSession::from_document(text.as_bytes()) {
                self.libass = Some(session);
                self.mode = ActiveSubtitleMode::StyledLibass;
            } else {
                self.timeline = parse_ass_fallback(&text);
                self.mode = ActiveSubtitleMode::TextDirectWrite;
            }
            return;
        }

        if format.is_bitmap() {
            self.mode = ActiveSubtitleMode::BitmapOverlay;
            return;
        }

        self.timeline = parse_subtitles(&text, format);
        self.mode = ActiveSubtitleMode::TextDirectWrite;
    }

    /// Prepares the engine for an embedded container subtitle stream (using `extradata` as the
    /// ASS header when `format == SubtitleFormat::Ass`).
    pub fn prepare_embedded_stream(&mut self, format: SubtitleFormat, extradata: &[u8]) {
        self.clear();
        match format {
            SubtitleFormat::Ass => {
                if let Some(session) = LibassTrackSession::from_codec_private(extradata) {
                    self.libass = Some(session);
                    self.mode = ActiveSubtitleMode::StyledLibass;
                } else {
                    self.mode = ActiveSubtitleMode::TextDirectWrite;
                }
            }
            f if f.is_bitmap() => {
                self.mode = ActiveSubtitleMode::BitmapOverlay;
            }
            _ => {
                self.mode = ActiveSubtitleMode::TextDirectWrite;
            }
        }
    }

    /// Feeds a demuxed embedded text/ASS packet into the active embedded subtitle stream.
    pub fn push_embedded_packet(
        &mut self,
        format: SubtitleFormat,
        payload: &[u8],
        start_us: i64,
        duration_us: i64,
    ) {
        if payload.is_empty() || duration_us <= 0 {
            return;
        }
        if format == SubtitleFormat::Ass {
            if let Some(session) = self.libass.as_mut() {
                session.push_chunk(payload, start_us, duration_us);
                return;
            }
            // Fallback: embedded Matroska ASS chunk format is `ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text`.
            let text = decode_subtitle_bytes(payload);
            let dialogue_body = extract_mkv_ass_text(&text);
            let (lines, alignment) = parse_ass_dialogue_text(dialogue_body);
            self.timeline.push_cue(SubtitleCue {
                start_us: start_us.max(0),
                end_us: start_us.max(0).saturating_add(duration_us),
                lines,
                alignment,
            });
            return;
        }

        if !format.is_bitmap() {
            let text = decode_subtitle_bytes(payload);
            let (lines, alignment) = parse_ass_dialogue_text(text.trim());
            if !lines.is_empty() {
                self.timeline.push_cue(SubtitleCue {
                    start_us: start_us.max(0),
                    end_us: start_us.max(0).saturating_add(duration_us),
                    lines,
                    alignment: if alignment == SubtitleAlignment::BottomCenter {
                        SubtitleAlignment::BottomCenter
                    } else {
                        alignment
                    },
                });
            }
        }
    }

    /// Pushes a decoded bitmap subtitle frame (`PGS` / `VobSub` / `DVB`) into the bounded queue.
    pub fn push_bitmap_frame(&mut self, frame: BitmapSubtitleFrame) {
        if self.bitmap_frames.len() >= MAX_BITMAP_FRAMES {
            self.bitmap_frames.pop_front();
        }
        self.bitmap_frames.push_back(frame);
        self.mode = ActiveSubtitleMode::BitmapOverlay;
    }

    /// Flushes dynamically pushed embedded subtitle events after a seek.
    pub fn flush_embedded(&mut self) {
        if let Some(session) = self.libass.as_mut() {
            session.flush_events();
        }
        self.bitmap_frames.clear();
    }

    /// Applies an [`crate::media::EmbeddedSubtitleMessage`] drained from [`crate::media::FfmpegMediaBackend`].
    pub fn apply_embedded_message(
        &mut self,
        msg: crate::media::EmbeddedSubtitleMessage,
        current_generation: media_core::SeekGeneration,
    ) {
        match msg {
            crate::media::EmbeddedSubtitleMessage::StreamConfigured {
                format, extradata, ..
            } => {
                self.prepare_embedded_stream(format, &extradata);
            }
            crate::media::EmbeddedSubtitleMessage::Packet {
                format,
                start_us,
                duration_us,
                payload,
                generation,
                ..
            } => {
                if generation.is_current(current_generation) {
                    self.push_embedded_packet(format, &payload, start_us, duration_us);
                }
            }
            crate::media::EmbeddedSubtitleMessage::Flush { generation } => {
                if generation.is_current(current_generation) {
                    self.flush_embedded();
                }
            }
        }
    }

    /// Resolves the active subtitle overlay (text cues or premultiplied BGRA8 bitmap) for
    /// `pts_us`, applying `delay_ms` (`±30 s` clamped) and targeting `(viewport_w, viewport_h)`.
    pub fn resolve_at(
        &mut self,
        pts_us: i64,
        delay_ms: i32,
        viewport_w: u32,
        viewport_h: u32,
    ) -> SubtitleRenderContent<'_> {
        let clamped_delay_us =
            i64::from(delay_ms.clamp(MIN_SUBTITLE_DELAY_MS, MAX_SUBTITLE_DELAY_MS)) * 1_000;
        let query_us = pts_us.saturating_sub(clamped_delay_us);

        match self.mode {
            ActiveSubtitleMode::None => SubtitleRenderContent::Empty,
            ActiveSubtitleMode::StyledLibass => {
                if let Some(session) = self.libass.as_mut()
                    && let Some(frame) = session.render(query_us.max(0), viewport_w, viewport_h)
                {
                    return SubtitleRenderContent::Bitmap(frame);
                }
                SubtitleRenderContent::Empty
            }
            ActiveSubtitleMode::TextDirectWrite => {
                let cues = self.timeline.active_cues_at(pts_us, delay_ms);
                if cues.is_empty() {
                    SubtitleRenderContent::Empty
                } else {
                    SubtitleRenderContent::Text(cues)
                }
            }
            ActiveSubtitleMode::BitmapOverlay => {
                if let Some(frame) = self
                    .bitmap_frames
                    .iter()
                    .rev()
                    .find(|f| f.is_active_at(query_us))
                {
                    SubtitleRenderContent::Bitmap(frame)
                } else {
                    SubtitleRenderContent::Empty
                }
            }
        }
    }
}

/// Decodes subtitle bytes as UTF-8, falling back cleanly to Latin-1 / Windows-1252 mapping so
/// legacy accented `.srt` files never fail to open.
pub(crate) fn decode_subtitle_bytes(bytes: &[u8]) -> String {
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    bytes.iter().map(|&b| windows_1252_to_char(b)).collect()
}

fn windows_1252_to_char(b: u8) -> char {
    match b {
        0x80 => '\u{20AC}',
        0x82 => '\u{201A}',
        0x83 => '\u{0192}',
        0x84 => '\u{201E}',
        0x85 => '\u{2026}',
        0x86 => '\u{2020}',
        0x87 => '\u{2021}',
        0x88 => '\u{02C6}',
        0x89 => '\u{2030}',
        0x8A => '\u{0160}',
        0x8B => '\u{2039}',
        0x8C => '\u{0152}',
        0x8E => '\u{017D}',
        0x91 => '\u{2018}',
        0x92 => '\u{2019}',
        0x93 => '\u{201C}',
        0x94 => '\u{201D}',
        0x95 => '\u{2022}',
        0x96 => '\u{2013}',
        0x97 => '\u{2014}',
        0x98 => '\u{02DC}',
        0x99 => '\u{2122}',
        0x9A => '\u{0161}',
        0x9B => '\u{203A}',
        0x9C => '\u{0153}',
        0x9E => '\u{017E}',
        0x9F => '\u{0178}',
        other => char::from(other),
    }
}

/// Extracts the `Text` field from an MKV/FFmpeg ASS packet payload
/// (`ReadOrder,Layer,Style,Name,MarginL,MarginR,MarginV,Effect,Text`).
pub(crate) fn extract_mkv_ass_text(payload: &str) -> &str {
    let mut commas = 0usize;
    for (idx, ch) in payload.char_indices() {
        if ch == ',' {
            commas += 1;
            if commas == 8 {
                return &payload[idx + 1..];
            }
        }
    }
    payload
}

#[cfg(test)]
mod tests {
    use media_core::BitmapSubtitleRect;

    use super::*;

    #[test]
    fn a_subtitle_file_above_the_limit_is_refused() {
        let path = std::env::temp_dir().join(format!("mako-legenda-{}.srt", std::process::id()));
        std::fs::write(&path, "12345").expect("a temporary file");
        assert_eq!(read_up_to(&path, 5).ok().as_deref(), Some(&b"12345"[..]));
        assert!(matches!(
            read_up_to(&path, 4),
            Err(MediaError::StreamLimitExceeded { .. })
        ));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn subtitle_engine_loads_srt_and_ass_with_fallback_and_handles_legacy_cp1252() {
        let mut engine = SubtitleEngine::new();
        assert_eq!(engine.mode(), ActiveSubtitleMode::None);

        // Windows-1252 bytes for "Olá — café!" (0xE1 = á, 0x97 = —, 0xE9 = é).
        let mut raw = b"1\r\n00:00:01,000 --> 00:00:03,000\r\nOl".to_vec();
        raw.extend_from_slice(&[0xE1, b' ', 0x97, b' ', b'c', b'a', b'f', 0xE9, b'!']);
        engine.load_from_bytes(&raw, SubtitleFormat::Srt);
        assert_eq!(engine.mode(), ActiveSubtitleMode::TextDirectWrite);

        match engine.resolve_at(2_000_000, 0, 1920, 1080) {
            SubtitleRenderContent::Text(cues) => {
                assert_eq!(cues.len(), 1);
                assert_eq!(cues[0].plain_text(), "Olá \u{2014} café!");
            }
            _ => panic!("expected active SRT cue"),
        }

        // Embedded ASS packet extraction strips the 8 Matroska header columns cleanly.
        assert_eq!(
            extract_mkv_ass_text("12,0,Default,Speaker,0,0,0,,Hello, world!"),
            "Hello, world!"
        );
    }

    #[test]
    fn subtitle_engine_resolves_bitmap_frames_with_delay_offset() {
        let mut engine = SubtitleEngine::new();
        engine.push_bitmap_frame(BitmapSubtitleFrame {
            canvas_width: 1920,
            canvas_height: 1080,
            start_us: 5_000_000,
            end_us: 8_000_000,
            rects: vec![BitmapSubtitleRect {
                x: 100,
                y: 900,
                width: 4,
                height: 4,
                pixels_bgra: vec![255; 64],
            }],
        });
        assert_eq!(engine.mode(), ActiveSubtitleMode::BitmapOverlay);
        assert!(matches!(
            engine.resolve_at(6_000_000, 0, 1920, 1080),
            SubtitleRenderContent::Bitmap(_)
        ));
        // +2000ms delay moves the cue to [7s, 10s), so 6s is empty and 9s is active.
        assert!(matches!(
            engine.resolve_at(6_000_000, 2_000, 1920, 1080),
            SubtitleRenderContent::Empty
        ));
        assert!(matches!(
            engine.resolve_at(9_000_000, 2_000, 1920, 1080),
            SubtitleRenderContent::Bitmap(_)
        ));
    }

    #[test]
    fn embedded_subtitle_messages_configure_deliver_and_filter_stale_generations() {
        let mut engine = SubtitleEngine::new();
        let gen1 = media_core::SeekGeneration::new(1);
        let gen2 = media_core::SeekGeneration::new(2);

        engine.apply_embedded_message(
            crate::media::EmbeddedSubtitleMessage::StreamConfigured {
                track_id: media_core::TrackId(3),
                format: SubtitleFormat::Srt,
                extradata: Vec::new(),
            },
            gen1,
        );
        // Stale generation packet ignored cleanly.
        engine.apply_embedded_message(
            crate::media::EmbeddedSubtitleMessage::Packet {
                track_id: media_core::TrackId(3),
                format: SubtitleFormat::Srt,
                start_us: 1_000_000,
                duration_us: 2_000_000,
                payload: b"Stale cue".to_vec(),
                generation: gen1,
            },
            gen2,
        );
        assert!(matches!(
            engine.resolve_at(1_500_000, 0, 1280, 720),
            SubtitleRenderContent::Empty
        ));

        // Current generation packet delivers and renders cleanly.
        engine.apply_embedded_message(
            crate::media::EmbeddedSubtitleMessage::Packet {
                track_id: media_core::TrackId(3),
                format: SubtitleFormat::Srt,
                start_us: 1_000_000,
                duration_us: 2_000_000,
                payload: b"Live embedded cue".to_vec(),
                generation: gen2,
            },
            gen2,
        );
        match engine.resolve_at(1_500_000, 0, 1280, 720) {
            SubtitleRenderContent::Text(cues) => {
                assert_eq!(cues.len(), 1);
                assert_eq!(cues[0].plain_text(), "Live embedded cue");
            }
            _ => panic!("expected live embedded text cue"),
        }
    }
}

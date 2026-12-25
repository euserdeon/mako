//! Subtitle domain model, SRT/WebVTT/ASS parsers, cue timeline, bitmap overlays, and sidecar
//! file discovery.
//!
//! Pure platform-agnostic logic (`#![forbid(unsafe_code)]`) shared by both the DirectWrite text
//! renderer and the optional runtime-loaded `libass` / bitmap subtitle compositor.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::prefs::{MAX_SUBTITLE_DELAY_MS, MIN_SUBTITLE_DELAY_MS};
use crate::tracks::SubtitleFormat;

/// Maximum number of cues retained in a single [`SubtitleTimeline`] (guards against hostile files).
pub const MAX_TIMELINE_CUES: usize = 16_384;

/// Most cues shown at one time. More would not fit on the picture, and a file can ask for them all.
pub const MAX_ACTIVE_CUES: usize = 16;

/// Longest text of a cue, in bytes: what comes after is left out.
const MAX_CUE_BYTES: usize = 4_096;

fn within_cue_limit(text: &str) -> &str {
    &text[..text.floor_char_boundary(MAX_CUE_BYTES)]
}

/// 9-point alignment grid matching ASS `\an1..9` semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleAlignment {
    BottomLeft,
    #[default]
    BottomCenter,
    BottomRight,
    MiddleLeft,
    MiddleCenter,
    MiddleRight,
    TopLeft,
    TopCenter,
    TopRight,
}

impl SubtitleAlignment {
    /// Converts an ASS numpad alignment code (`1..=9`) into [`SubtitleAlignment`].
    pub const fn from_ass_an(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::BottomLeft),
            2 => Some(Self::BottomCenter),
            3 => Some(Self::BottomRight),
            4 => Some(Self::MiddleLeft),
            5 => Some(Self::MiddleCenter),
            6 => Some(Self::MiddleRight),
            7 => Some(Self::TopLeft),
            8 => Some(Self::TopCenter),
            9 => Some(Self::TopRight),
            _ => None,
        }
    }

    /// Whether this alignment anchors near the top edge of the video viewport.
    pub const fn is_top(self) -> bool {
        matches!(self, Self::TopLeft | Self::TopCenter | Self::TopRight)
    }

    /// Whether this alignment anchors near the vertical center of the video viewport.
    pub const fn is_middle(self) -> bool {
        matches!(
            self,
            Self::MiddleLeft | Self::MiddleCenter | Self::MiddleRight
        )
    }
}

/// Inline styled text run inside a [`SubtitleLine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleSpan {
    pub text: String,
    pub italic: bool,
    pub bold: bool,
    pub underline: bool,
    /// Optional explicit RGBA color override (e.g. `<font color="#FFD000">`).
    pub color_rgba: Option<[u8; 4]>,
}

impl SubtitleSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            italic: false,
            bold: false,
            underline: false,
            color_rgba: None,
        }
    }
}

/// A single visual line of subtitle text composed of styled spans.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubtitleLine {
    pub spans: Vec<SubtitleSpan>,
}

impl SubtitleLine {
    /// Concatenates the plain text of all spans in this line.
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for span in &self.spans {
            out.push_str(&span.text);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.spans.iter().all(|s| s.text.is_empty())
    }
}

/// A timed text subtitle cue ready for DirectWrite rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_us: i64,
    pub end_us: i64,
    pub lines: Vec<SubtitleLine>,
    pub alignment: SubtitleAlignment,
}

impl SubtitleCue {
    /// Returns whether this cue is active at `pts_us` (`[start_us, end_us)`).
    pub const fn is_active_at(&self, pts_us: i64) -> bool {
        pts_us >= self.start_us && pts_us < self.end_us
    }

    /// Joins all lines with `\n` for plain-text inspection or layout.
    pub fn plain_text(&self) -> String {
        self.lines
            .iter()
            .map(SubtitleLine::plain_text)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Visual appearance preferences for text subtitle rendering.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleStyle {
    /// Relative font scale multiplier (`0.5..=2.5`, default `1.0`).
    pub font_scale: f32,
    /// Bottom/top safe margin as a fraction of video height (`0.02..=0.20`, default `0.06`).
    pub vertical_margin_ratio: f32,
    /// Crisp dark outline stroke thickness in DIPs (`0.0..=4.0`, default `1.6`).
    pub outline_width_dip: f32,
    /// Drop-shadow opacity (`0.0..=1.0`, default `0.70`).
    pub shadow_alpha: f32,
    /// Translucent dark background pill opacity (`0.0..=0.90`, default `0.0` = outline + shadow).
    pub backdrop_alpha: f32,
    /// Primary text RGBA color (default crisp white).
    pub text_color_rgba: [u8; 4],
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            font_scale: 1.0,
            vertical_margin_ratio: 0.06,
            outline_width_dip: 1.6,
            shadow_alpha: 0.70,
            backdrop_alpha: 0.0,
            text_color_rgba: [255, 255, 255, 255],
        }
    }
}

impl SubtitleStyle {
    /// Clamps every style parameter to safe rendering bounds.
    pub fn sanitize(&mut self) {
        self.font_scale = if self.font_scale.is_finite() {
            self.font_scale.clamp(0.5, 2.5)
        } else {
            1.0
        };
        self.vertical_margin_ratio = if self.vertical_margin_ratio.is_finite() {
            self.vertical_margin_ratio.clamp(0.02, 0.20)
        } else {
            0.06
        };
        self.outline_width_dip = if self.outline_width_dip.is_finite() {
            self.outline_width_dip.clamp(0.0, 4.0)
        } else {
            1.6
        };
        self.shadow_alpha = if self.shadow_alpha.is_finite() {
            self.shadow_alpha.clamp(0.0, 1.0)
        } else {
            0.70
        };
        self.backdrop_alpha = if self.backdrop_alpha.is_finite() {
            self.backdrop_alpha.clamp(0.0, 0.90)
        } else {
            0.0
        };
    }
}

/// Premultiplied BGRA8 bitmap rectangle for PGS/VobSub or `libass` styled subtitle rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitmapSubtitleRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA8 pixels (`width * height * 4` bytes).
    pub pixels_bgra: Vec<u8>,
}

impl BitmapSubtitleRect {
    /// Returns whether the backing pixel buffer matches `width * height * 4`.
    pub fn is_valid(&self) -> bool {
        let Some(expected) = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return false;
        };
        self.width > 0 && self.height > 0 && self.pixels_bgra.len() == expected
    }
}

/// Complete timed bitmap subtitle overlay frame mapped onto `(canvas_width, canvas_height)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BitmapSubtitleFrame {
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub start_us: i64,
    pub end_us: i64,
    pub rects: Vec<BitmapSubtitleRect>,
}

impl BitmapSubtitleFrame {
    pub const fn is_active_at(&self, pts_us: i64) -> bool {
        pts_us >= self.start_us && pts_us < self.end_us
    }
}

/// Sorted, bounded timeline of timed [`SubtitleCue`] entries supporting live delay adjustment.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubtitleTimeline {
    cues: Vec<SubtitleCue>,
}

impl SubtitleTimeline {
    /// Builds a sorted, sanitized timeline from `cues`.
    pub fn new(mut cues: Vec<SubtitleCue>) -> Self {
        cues.retain(|cue| {
            cue.end_us > cue.start_us
                && !cue.lines.is_empty()
                && cue.lines.iter().any(|l| !l.is_empty())
        });
        cues.sort_by_key(|cue| (cue.start_us, cue.end_us));
        if cues.len() > MAX_TIMELINE_CUES {
            cues.truncate(MAX_TIMELINE_CUES);
        }
        Self { cues }
    }

    pub fn is_empty(&self) -> bool {
        self.cues.is_empty()
    }

    pub fn len(&self) -> usize {
        self.cues.len()
    }

    pub fn cues(&self) -> &[SubtitleCue] {
        &self.cues
    }

    pub fn clear(&mut self) {
        self.cues.clear();
    }

    /// Inserts a dynamically demuxed cue (from an embedded container subtitle stream), keeping
    /// the timeline sorted and bounded by [`MAX_TIMELINE_CUES`].
    pub fn push_cue(&mut self, cue: SubtitleCue) {
        if cue.end_us <= cue.start_us || cue.lines.iter().all(SubtitleLine::is_empty) {
            return;
        }
        // Avoid duplicating identical embedded cues after a backward seek.
        if self.cues.iter().any(|existing| {
            existing.start_us == cue.start_us
                && existing.end_us == cue.end_us
                && existing.lines == cue.lines
        }) {
            return;
        }
        let pos = self.cues.partition_point(|existing| {
            (existing.start_us, existing.end_us) <= (cue.start_us, cue.end_us)
        });
        self.cues.insert(pos, cue);
        if self.cues.len() > MAX_TIMELINE_CUES {
            self.cues.remove(0);
        }
    }

    /// Returns all cues active at media timestamp `pts_us` after applying `delay_ms`.
    ///
    /// Positive `delay_ms` delays subtitles (they appear later in media time); negative `delay_ms`
    /// advances them earlier.
    pub fn active_cues_at(&self, pts_us: i64, delay_ms: i32) -> Vec<&SubtitleCue> {
        let query_us = apply_subtitle_delay(pts_us, delay_ms);
        self.cues
            .iter()
            .take_while(|cue| cue.start_us <= query_us)
            .filter(|cue| cue.is_active_at(query_us))
            .take(MAX_ACTIVE_CUES)
            .collect()
    }

    /// Computes the earliest playback PTS strictly after `pts_us` at which the active cue set will
    /// change (a cue starts or ends). Enables 0% GPU redraw cost when subtitles are static.
    pub fn next_transition_us(&self, pts_us: i64, delay_ms: i32) -> Option<i64> {
        let delay_us = clamped_delay_us(delay_ms);
        let query_us = pts_us.saturating_sub(delay_us);
        let mut next_cue_time: Option<i64> = None;

        for cue in &self.cues {
            if cue.start_us > query_us {
                next_cue_time = Some(match next_cue_time {
                    Some(cur) => cur.min(cue.start_us),
                    None => cue.start_us,
                });
                // Sorted by `start_us`, so no later cue can start earlier than `cue.start_us`.
                break;
            }
            if cue.end_us > query_us {
                next_cue_time = Some(match next_cue_time {
                    Some(cur) => cur.min(cue.end_us),
                    None => cue.end_us,
                });
            }
        }

        next_cue_time.map(|t| t.saturating_add(delay_us))
    }
}

fn clamped_delay_us(delay_ms: i32) -> i64 {
    i64::from(delay_ms.clamp(MIN_SUBTITLE_DELAY_MS, MAX_SUBTITLE_DELAY_MS)) * 1_000
}

fn apply_subtitle_delay(pts_us: i64, delay_ms: i32) -> i64 {
    pts_us.saturating_sub(clamped_delay_us(delay_ms))
}

/// Discovered external sidecar subtitle file matching a media source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidecarSubtitle {
    pub path: PathBuf,
    pub format: SubtitleFormat,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_forced: bool,
}

/// Pure sidecar subtitle matcher operating on a list of sibling paths in the same directory.
///
/// Matches files whose stem equals `media_stem` or starts with `"{media_stem}."` (case-insensitive)
/// and have a supported text/styled subtitle extension (`.srt`, `.vtt`, `.ass`, `.ssa`).
pub fn discover_sidecar_candidates(
    media_path: &Path,
    sibling_paths: &[PathBuf],
) -> Vec<SidecarSubtitle> {
    let Some(media_stem) = media_path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let stem_lower = media_stem.to_ascii_lowercase();
    let prefix = format!("{stem_lower}.");

    let mut found = Vec::new();
    for candidate in sibling_paths {
        let Some(ext) = candidate.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let format = SubtitleFormat::from_extension(ext);
        if matches!(format, SubtitleFormat::Unknown) || format.is_bitmap() {
            continue;
        }
        let Some(cand_stem) = candidate.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let cand_lower = cand_stem.to_ascii_lowercase();
        let suffix = if cand_lower == stem_lower {
            ""
        } else if cand_lower.starts_with(&prefix) {
            &cand_stem[media_stem.len() + 1..]
        } else {
            continue;
        };

        let (language, title, is_forced) = parse_sidecar_suffix(suffix);
        found.push(SidecarSubtitle {
            path: candidate.clone(),
            format,
            language,
            title,
            is_forced,
        });
    }

    found.sort_by(|a, b| {
        a.path
            .to_string_lossy()
            .to_ascii_lowercase()
            .cmp(&b.path.to_string_lossy().to_ascii_lowercase())
    });
    found
}

/// Scans the parent directory of `media_path` for matching sidecar subtitle files.
pub fn discover_sidecar_subtitles(media_path: &Path) -> Vec<SidecarSubtitle> {
    let Some(parent) = media_path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(parent) else {
        return Vec::new();
    };
    let siblings: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();
    discover_sidecar_candidates(media_path, &siblings)
}

fn parse_sidecar_suffix(suffix: &str) -> (Option<String>, Option<String>, bool) {
    if suffix.trim().is_empty() {
        return (None, None, false);
    }
    let mut language: Option<String> = None;
    let mut is_forced = false;
    let mut extra_tokens = Vec::new();

    for raw_token in suffix.split('.') {
        let token = raw_token.trim();
        if token.is_empty() {
            continue;
        }
        let lower = token.to_ascii_lowercase();
        if lower == "forced" {
            is_forced = true;
            continue;
        }
        if matches!(lower.as_str(), "sdh" | "cc" | "hi" | "default") {
            extra_tokens.push(token.to_string());
            continue;
        }
        if language.is_none() && looks_like_lang_tag(token) {
            language = Some(token.replace('_', "-"));
        } else {
            extra_tokens.push(token.to_string());
        }
    }

    let title = if extra_tokens.is_empty() {
        None
    } else {
        Some(extra_tokens.join(" "))
    };
    (language, title, is_forced)
}

fn looks_like_lang_tag(token: &str) -> bool {
    let mut parts = token.split(['-', '_']);
    let Some(primary) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(region) => {
            parts.next().is_none()
                && (2..=4).contains(&region.len())
                && region.bytes().all(|b| b.is_ascii_alphanumeric())
        }
    }
}

/// Parses subtitle text according to `format` (with automatic fallback detection for `Unknown`).
pub fn parse_subtitles(input: &str, format: SubtitleFormat) -> SubtitleTimeline {
    match format {
        SubtitleFormat::Srt => parse_srt(input),
        SubtitleFormat::WebVtt => parse_webvtt(input),
        SubtitleFormat::Ass => parse_ass_fallback(input),
        SubtitleFormat::Unknown => {
            let trimmed = strip_bom(input).trim_start();
            if trimmed.starts_with("WEBVTT") {
                parse_webvtt(input)
            } else if trimmed.contains("[Script Info]") || trimmed.contains("[Events]") {
                parse_ass_fallback(input)
            } else {
                parse_srt(input)
            }
        }
        SubtitleFormat::Pgs | SubtitleFormat::VobSub | SubtitleFormat::Dvb => {
            SubtitleTimeline::default()
        }
    }
}

/// Parses SubRip (`.srt`) text into a sorted [`SubtitleTimeline`].
pub fn parse_srt(input: &str) -> SubtitleTimeline {
    let normalized = strip_bom(input).replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut idx = 0usize;

    while idx < lines.len() {
        while idx < lines.len() && lines[idx].trim().is_empty() {
            idx += 1;
        }
        if idx >= lines.len() {
            break;
        }

        // Optional numeric sequence index line.
        let mut time_line = lines[idx].trim();
        if !time_line.contains("-->") {
            if idx + 1 < lines.len() && lines[idx + 1].contains("-->") {
                idx += 1;
                time_line = lines[idx].trim();
            } else {
                idx += 1;
                continue;
            }
        }

        let Some((start_us, end_us, _settings)) = parse_timestamp_range(time_line) else {
            idx += 1;
            continue;
        };
        idx += 1;

        let mut text_lines = Vec::new();
        while idx < lines.len() && !lines[idx].trim().is_empty() {
            text_lines.push(lines[idx]);
            idx += 1;
        }

        if !text_lines.is_empty() && end_us > start_us {
            let joined = text_lines.join("\n");
            let (styled_lines, alignment) =
                parse_markup_text(&joined, SubtitleAlignment::BottomCenter);
            cues.push(SubtitleCue {
                start_us,
                end_us,
                lines: styled_lines,
                alignment,
            });
        }
    }

    SubtitleTimeline::new(cues)
}

/// Parses WebVTT (`.vtt`) text into a sorted [`SubtitleTimeline`].
pub fn parse_webvtt(input: &str) -> SubtitleTimeline {
    let normalized = strip_bom(input).replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut idx = 0usize;

    // Skip `WEBVTT` header block if present.
    if let Some(first) = lines.first()
        && first.trim_start().starts_with("WEBVTT")
    {
        idx += 1;
        while idx < lines.len() && !lines[idx].trim().is_empty() {
            idx += 1;
        }
    }

    while idx < lines.len() {
        while idx < lines.len() && lines[idx].trim().is_empty() {
            idx += 1;
        }
        if idx >= lines.len() {
            break;
        }

        let trimmed = lines[idx].trim();
        if trimmed.starts_with("NOTE")
            || trimmed.starts_with("STYLE")
            || trimmed.starts_with("REGION")
        {
            idx += 1;
            while idx < lines.len() && !lines[idx].trim().is_empty() {
                idx += 1;
            }
            continue;
        }

        let mut time_line = trimmed;
        if !time_line.contains("-->") {
            if idx + 1 < lines.len() && lines[idx + 1].contains("-->") {
                idx += 1;
                time_line = lines[idx].trim();
            } else {
                idx += 1;
                continue;
            }
        }

        let Some((start_us, end_us, settings)) = parse_timestamp_range(time_line) else {
            idx += 1;
            continue;
        };
        let default_align = parse_vtt_alignment(settings);
        idx += 1;

        let mut text_lines = Vec::new();
        while idx < lines.len() && !lines[idx].trim().is_empty() {
            text_lines.push(lines[idx]);
            idx += 1;
        }

        if !text_lines.is_empty() && end_us > start_us {
            let joined = text_lines.join("\n");
            let (styled_lines, alignment) = parse_markup_text(&joined, default_align);
            cues.push(SubtitleCue {
                start_us,
                end_us,
                lines: styled_lines,
                alignment,
            });
        }
    }

    SubtitleTimeline::new(cues)
}

/// Pure-Rust ASS/SSA `[Events]` `Dialogue:` fallback parser used when `libass` is unavailable.
pub fn parse_ass_fallback(input: &str) -> SubtitleTimeline {
    let normalized = strip_bom(input).replace("\r\n", "\n").replace('\r', "\n");
    let mut in_events = false;
    let mut start_col = 1usize;
    let mut end_col = 2usize;
    let mut text_col = 9usize;
    let mut cues = Vec::new();

    for raw_line in normalized.split('\n') {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_events = line.eq_ignore_ascii_case("[Events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(fmt) = strip_prefix_ignore_ascii_case(line, "Format:") {
            for (i, col) in fmt.split(',').enumerate() {
                let name = col.trim().to_ascii_lowercase();
                match name.as_str() {
                    "start" => start_col = i,
                    "end" => end_col = i,
                    "text" => text_col = i,
                    _ => {}
                }
            }
            continue;
        }
        if let Some(payload) = strip_prefix_ignore_ascii_case(line, "Dialogue:") {
            let fields: Vec<&str> = payload.splitn(text_col + 1, ',').collect();
            if fields.len() <= text_col || fields.len() <= start_col || fields.len() <= end_col {
                continue;
            }
            let Some(start_us) = parse_ass_timestamp(fields[start_col].trim()) else {
                continue;
            };
            let Some(end_us) = parse_ass_timestamp(fields[end_col].trim()) else {
                continue;
            };
            if end_us <= start_us {
                continue;
            }
            let (styled_lines, alignment) = parse_ass_dialogue_text(fields[text_col]);
            cues.push(SubtitleCue {
                start_us,
                end_us,
                lines: styled_lines,
                alignment,
            });
        }
    }

    SubtitleTimeline::new(cues)
}

/// Parses an ASS/SSA dialogue text body (including embedded FFmpeg ASS packets) into styled lines
/// and alignment, handling `\N`, `\n`, `\h`, `{\i1}`, `{\b1}`, `{\u1}`, and `{\an1..9}`.
pub fn parse_ass_dialogue_text(text: &str) -> (Vec<SubtitleLine>, SubtitleAlignment) {
    let text = within_cue_limit(text);
    let mut lines: Vec<SubtitleLine> = vec![SubtitleLine::default()];
    let mut alignment = SubtitleAlignment::BottomCenter;
    let mut italic = false;
    let mut bold = false;
    let mut underline = false;
    let mut buf = String::new();

    let flush_buf = |buf: &mut String,
                     lines: &mut [SubtitleLine],
                     italic: bool,
                     bold: bool,
                     underline: bool| {
        if !buf.is_empty()
            && let Some(line) = lines.last_mut()
        {
            line.spans.push(SubtitleSpan {
                text: std::mem::take(buf),
                italic,
                bold,
                underline,
                color_rgba: None,
            });
        }
    };

    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && let Some(rel_end) = text[i + 1..].find('}')
        {
            flush_buf(&mut buf, &mut lines, italic, bold, underline);
            let tag_block = &text[i + 1..i + 1 + rel_end];
            apply_ass_override_block(
                tag_block,
                &mut italic,
                &mut bold,
                &mut underline,
                &mut alignment,
            );
            i += rel_end + 2;
            continue;
        }
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'N' | b'n' => {
                    flush_buf(&mut buf, &mut lines, italic, bold, underline);
                    lines.push(SubtitleLine::default());
                    i += 2;
                    continue;
                }
                b'h' => {
                    buf.push('\u{00A0}');
                    i += 2;
                    continue;
                }
                _ => {}
            }
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush_buf(&mut buf, &mut lines, italic, bold, underline);
    lines.retain(|l| !l.is_empty());
    (lines, alignment)
}

fn apply_ass_override_block(
    block: &str,
    italic: &mut bool,
    bold: &mut bool,
    underline: &mut bool,
    alignment: &mut SubtitleAlignment,
) {
    for raw_tag in block.split('\\') {
        let tag = raw_tag.trim();
        if tag.is_empty() {
            continue;
        }
        if let Some(rest) = tag.strip_prefix("an")
            && let Ok(code) = rest.chars().take(1).collect::<String>().parse::<u8>()
            && let Some(al) = SubtitleAlignment::from_ass_an(code)
        {
            *alignment = al;
        } else if tag == "i1" {
            *italic = true;
        } else if tag == "i0" {
            *italic = false;
        } else if tag == "b0" {
            *bold = false;
        } else if let Some(rest) = tag.strip_prefix('b')
            && rest.chars().next().is_some_and(|c| c.is_ascii_digit())
        {
            *bold = rest != "0";
        } else if tag == "u1" {
            *underline = true;
        } else if tag == "u0" {
            *underline = false;
        } else if tag == "r" {
            *italic = false;
            *bold = false;
            *underline = false;
        }
    }
}

/// Parses inline SRT/WebVTT HTML-like markup (`<i>`, `<b>`, `<u>`, `<font color="...">`) and
/// optional ASS-in-SRT `{\an8}` tags into styled lines.
fn parse_markup_text(
    input: &str,
    default_alignment: SubtitleAlignment,
) -> (Vec<SubtitleLine>, SubtitleAlignment) {
    let mut alignment = default_alignment;
    let mut out_lines = Vec::new();
    let mut italic = false;
    let mut bold = false;
    let mut underline = false;
    let mut color_stack: Vec<Option<[u8; 4]>> = Vec::new();

    for raw_line in within_cue_limit(input).split('\n') {
        let mut line = SubtitleLine::default();
        let mut buf = String::new();
        let mut i = 0usize;
        let bytes = raw_line.as_bytes();

        let flush = |buf: &mut String,
                     line: &mut SubtitleLine,
                     italic: bool,
                     bold: bool,
                     underline: bool,
                     color: Option<[u8; 4]>| {
            if !buf.is_empty() {
                let decoded = decode_html_entities(buf);
                buf.clear();
                if !decoded.is_empty() {
                    line.spans.push(SubtitleSpan {
                        text: decoded,
                        italic,
                        bold,
                        underline,
                        color_rgba: color,
                    });
                }
            }
        };

        while i < bytes.len() {
            if bytes[i] == b'{'
                && raw_line[i..].starts_with("{\\")
                && let Some(rel_end) = raw_line[i + 1..].find('}')
            {
                let cur_color = color_stack.last().copied().flatten();
                flush(&mut buf, &mut line, italic, bold, underline, cur_color);
                apply_ass_override_block(
                    &raw_line[i + 1..i + 1 + rel_end],
                    &mut italic,
                    &mut bold,
                    &mut underline,
                    &mut alignment,
                );
                i += rel_end + 2;
                continue;
            }
            if bytes[i] == b'<'
                && let Some(rel_end) = raw_line[i + 1..].find('>')
            {
                let cur_color = color_stack.last().copied().flatten();
                flush(&mut buf, &mut line, italic, bold, underline, cur_color);
                let tag = raw_line[i + 1..i + 1 + rel_end].trim();
                let lower = tag.to_ascii_lowercase();
                if lower == "i" {
                    italic = true;
                } else if lower == "/i" {
                    italic = false;
                } else if lower == "b" {
                    bold = true;
                } else if lower == "/b" {
                    bold = false;
                } else if lower == "u" {
                    underline = true;
                } else if lower == "/u" {
                    underline = false;
                } else if lower.starts_with("font") {
                    color_stack.push(parse_font_color_attr(tag));
                } else if lower == "/font" {
                    let _ = color_stack.pop();
                }
                i += rel_end + 2;
                continue;
            }
            let ch = raw_line[i..].chars().next().unwrap_or(' ');
            buf.push(ch);
            i += ch.len_utf8();
        }
        let cur_color = color_stack.last().copied().flatten();
        flush(&mut buf, &mut line, italic, bold, underline, cur_color);
        if !line.is_empty() {
            out_lines.push(line);
        }
    }

    (out_lines, alignment)
}

fn parse_font_color_attr(tag: &str) -> Option<[u8; 4]> {
    let lower = tag.to_ascii_lowercase();
    let idx = lower.find("color=")?;
    let rest = tag[idx + 6..].trim_start();
    let val = if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split('"').next()?
    } else if let Some(quoted) = rest.strip_prefix('\'') {
        quoted.split('\'').next()?
    } else {
        rest.split_whitespace().next()?
    };
    parse_hex_color(val)
}

fn parse_hex_color(raw: &str) -> Option<[u8; 4]> {
    let hex = raw.trim().trim_start_matches('#');
    // Six bytes are not always six letters, and a cut inside one would end the program.
    if hex.len() == 6 && hex.is_ascii() {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        return Some([r, g, b, 255]);
    }
    match raw.trim().to_ascii_lowercase().as_str() {
        "white" => Some([255, 255, 255, 255]),
        "yellow" => Some([255, 232, 80, 255]),
        "cyan" => Some([96, 236, 255, 255]),
        "green" => Some([120, 235, 130, 255]),
        "red" => Some([255, 110, 110, 255]),
        _ => None,
    }
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&nbsp;", "\u{00A0}")
}

fn parse_timestamp_range(line: &str) -> Option<(i64, i64, &str)> {
    let (left, right_all) = line.split_once("-->")?;
    let start_us = parse_srt_vtt_timestamp(left.trim())?;
    let right_trimmed = right_all.trim_start();
    let (end_token, settings) = match right_trimmed.find(char::is_whitespace) {
        Some(pos) => (&right_trimmed[..pos], right_trimmed[pos..].trim()),
        None => (right_trimmed, ""),
    };
    let end_us = parse_srt_vtt_timestamp(end_token)?;
    Some((start_us, end_us, settings))
}

fn parse_srt_vtt_timestamp(token: &str) -> Option<i64> {
    let clean = token.trim().replace(',', ".");
    let (hms, frac_str) = match clean.split_once('.') {
        Some((l, r)) => (l, r),
        None => (clean.as_str(), "0"),
    };
    let parts: Vec<&str> = hms.split(':').collect();
    let (hours, minutes, seconds): (i64, i64, i64) = match parts.as_slice() {
        [m, s] => (0, m.parse().ok()?, s.parse().ok()?),
        [h, m, s] => (h.parse().ok()?, m.parse().ok()?, s.parse().ok()?),
        _ => return None,
    };
    if hours < 0 || !(0..=59).contains(&minutes) || !(0..=59).contains(&seconds) {
        return None;
    }
    let digits: String = frac_str
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .take(6)
        .collect();
    let micros = if digits.is_empty() {
        0i64
    } else {
        let mut padded = digits;
        while padded.len() < 6 {
            padded.push('0');
        }
        padded.parse::<i64>().ok()?
    };
    let total_secs = hours
        .checked_mul(3_600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)?;
    total_secs.checked_mul(1_000_000)?.checked_add(micros)
}

fn parse_ass_timestamp(token: &str) -> Option<i64> {
    // Format: H:MM:SS.cc (centiseconds)
    let (hms, cs_str) = token.split_once('.')?;
    let parts: Vec<&str> = hms.split(':').collect();
    if parts.len() != 3 {
        return None;
    }
    let hours: i64 = parts[0].trim().parse().ok()?;
    let minutes: i64 = parts[1].trim().parse().ok()?;
    let seconds: i64 = parts[2].trim().parse().ok()?;
    let cs_digits: String = cs_str
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .take(2)
        .collect();
    let centis: i64 = if cs_digits.is_empty() {
        0
    } else if cs_digits.len() == 1 {
        cs_digits.parse::<i64>().ok()? * 10
    } else {
        cs_digits.parse().ok()?
    };
    let total_secs = hours * 3_600 + minutes * 60 + seconds;
    Some(total_secs * 1_000_000 + centis * 10_000)
}

fn parse_vtt_alignment(settings: &str) -> SubtitleAlignment {
    let mut is_top = false;
    let mut horiz = 1u8; // 0 = left, 1 = center, 2 = right
    for token in settings.split_whitespace() {
        if let Some(val) = token.strip_prefix("line:") {
            let trimmed = val.trim_end_matches('%');
            if let Ok(num) = trimmed.parse::<f32>()
                && (0.0..=25.0).contains(&num)
            {
                is_top = true;
            }
        } else if let Some(val) = token.strip_prefix("align:") {
            match val {
                "start" | "left" => horiz = 0,
                "end" | "right" => horiz = 2,
                _ => horiz = 1,
            }
        }
    }
    match (is_top, horiz) {
        (true, 0) => SubtitleAlignment::TopLeft,
        (true, 2) => SubtitleAlignment::TopRight,
        (true, _) => SubtitleAlignment::TopCenter,
        (false, 0) => SubtitleAlignment::BottomLeft,
        (false, 2) => SubtitleAlignment::BottomRight,
        (false, _) => SubtitleAlignment::BottomCenter,
    }
}

fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{FEFF}').unwrap_or(s)
}

fn strip_prefix_ignore_ascii_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() {
        return None;
    }
    let head = s.get(..prefix.len())?;
    if head.eq_ignore_ascii_case(prefix) {
        s.get(prefix.len()..)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_that_is_not_ascii_is_left_out_and_the_words_stay() {
        // Six bytes, with a cut after the second one inside the euro sign.
        let (lines, _) = parse_markup_text(
            "<font color=\"#a€aa\">oi</font>",
            SubtitleAlignment::BottomCenter,
        );
        assert_eq!(lines[0].spans[0].text, "oi");
        assert_eq!(lines[0].spans[0].color_rgba, None);
    }

    #[test]
    fn a_cue_as_long_as_a_file_is_cut_and_many_at_once_are_not_all_shown() {
        for opener in ["<", "{\\", "é"] {
            let long = opener.repeat(400_000);
            for (lines, _) in [
                parse_markup_text(&long, SubtitleAlignment::BottomCenter),
                parse_ass_dialogue_text(&long),
            ] {
                let shown: usize = lines
                    .iter()
                    .flat_map(|l| &l.spans)
                    .map(|s| s.text.len())
                    .sum();
                assert!(shown <= MAX_CUE_BYTES);
            }
        }
        let all_at_once = "00:00:01,000 --> 00:00:09,000\nx\n\n".repeat(200);
        let timeline = parse_srt(&all_at_once);
        assert_eq!(timeline.active_cues_at(2_000_000, 0).len(), MAX_ACTIVE_CUES);
    }

    #[test]
    fn srt_parser_handles_bom_crlf_inline_styles_and_colors() {
        let srt = "\u{FEFF}1\r\n00:00:01,500 --> 00:00:04,250\r\n<i>Hello</i> <b>Mako</b> &amp; <font color=\"#FFD000\">World</font>\r\n{\\an8}Second line\r\n\r\n2\r\n00:00:05,000 --> 00:00:07,000\r\nPlain cue\r\n";
        let tl = parse_srt(srt);
        assert_eq!(tl.len(), 2);

        let first = &tl.cues()[0];
        assert_eq!(first.start_us, 1_500_000);
        assert_eq!(first.end_us, 4_250_000);
        assert_eq!(first.alignment, SubtitleAlignment::TopCenter);
        assert_eq!(first.lines.len(), 2);
        assert!(first.lines[0].spans[0].italic);
        assert_eq!(first.lines[0].spans[0].text, "Hello");
        assert!(
            first.lines[0]
                .spans
                .iter()
                .any(|s| s.bold && s.text == "Mako")
        );
        assert!(
            first.lines[0]
                .spans
                .iter()
                .any(|s| s.color_rgba == Some([0xFF, 0xD0, 0x00, 0xFF]) && s.text == "World")
        );
        assert_eq!(first.lines[1].plain_text(), "Second line");
    }

    #[test]
    fn webvtt_parser_skips_notes_styles_and_parses_mm_ss_and_alignment() {
        let vtt = "WEBVTT - Demo\n\nNOTE ignore this comment\nwith multiple lines\n\nSTYLE\n::cue { color: white; }\n\ncue-1\n01:02.500 --> 01:05.000 line:5% align:left\n<v Alice><i>Top left</i> &lt;ok&gt;\n";
        let tl = parse_webvtt(vtt);
        assert_eq!(tl.len(), 1);
        let cue = &tl.cues()[0];
        assert_eq!(cue.start_us, 62_500_000);
        assert_eq!(cue.end_us, 65_000_000);
        assert_eq!(cue.alignment, SubtitleAlignment::TopLeft);
        assert_eq!(cue.plain_text(), "Top left <ok>");
    }

    #[test]
    fn ass_fallback_parser_reads_events_and_strips_override_tags() {
        let ass = "[Script Info]\nTitle: Demo\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:10.50,0:00:13.00,Default,,0,0,0,,{\\an8\\i1}Line one\\N{\\i0\\b1}Line two, with comma!\n";
        let tl = parse_ass_fallback(ass);
        assert_eq!(tl.len(), 1);
        let cue = &tl.cues()[0];
        assert_eq!(cue.start_us, 10_500_000);
        assert_eq!(cue.end_us, 13_000_000);
        assert_eq!(cue.alignment, SubtitleAlignment::TopCenter);
        assert_eq!(cue.lines.len(), 2);
        assert!(cue.lines[0].spans[0].italic);
        assert_eq!(cue.lines[0].plain_text(), "Line one");
        assert!(cue.lines[1].spans[0].bold);
        assert_eq!(cue.lines[1].plain_text(), "Line two, with comma!");
    }

    #[test]
    fn timeline_delay_offset_and_next_transition_are_exact() {
        let tl = parse_srt(
            "1\n00:00:10,000 --> 00:00:12,000\nFirst\n\n2\n00:00:15,000 --> 00:00:17,000\nSecond\n",
        );

        // Zero delay: active at 10.5s, next transition at 12.0s.
        assert_eq!(tl.active_cues_at(10_500_000, 0).len(), 1);
        assert_eq!(tl.next_transition_us(10_500_000, 0), Some(12_000_000));
        assert_eq!(tl.next_transition_us(12_000_000, 0), Some(15_000_000));
        assert_eq!(tl.next_transition_us(18_000_000, 0), None);

        // +1500 ms delay shifts cue 1 to [11.5s, 13.5s).
        assert!(tl.active_cues_at(10_500_000, 1_500).is_empty());
        assert_eq!(tl.active_cues_at(12_000_000, 1_500).len(), 1);
        assert_eq!(tl.next_transition_us(10_500_000, 1_500), Some(11_500_000));
    }

    #[test]
    fn sidecar_discovery_extracts_language_forced_and_ignores_unrelated_files() {
        let media = Path::new(r"C:\Movies\Blade Runner.mkv");
        let siblings = vec![
            PathBuf::from(r"C:\Movies\Blade Runner.srt"),
            PathBuf::from(r"C:\Movies\Blade Runner.pt-BR.forced.ass"),
            PathBuf::from(r"C:\Movies\Blade Runner.en.sdh.vtt"),
            PathBuf::from(r"C:\Movies\Other Movie.srt"),
            PathBuf::from(r"C:\Movies\Blade Runner.sup"), // bitmap excluded from text sidecars
            PathBuf::from(r"C:\Movies\Blade Runner.nfo"),
        ];
        let found = discover_sidecar_candidates(media, &siblings);
        assert_eq!(found.len(), 3);

        let pt = found
            .iter()
            .find(|s| s.format == SubtitleFormat::Ass)
            .expect("pt-BR forced ass");
        assert_eq!(pt.language.as_deref(), Some("pt-BR"));
        assert!(pt.is_forced);

        let en = found
            .iter()
            .find(|s| s.format == SubtitleFormat::WebVtt)
            .expect("en sdh vtt");
        assert_eq!(en.language.as_deref(), Some("en"));
        assert_eq!(en.title.as_deref(), Some("sdh"));
        assert!(!en.is_forced);
    }
}

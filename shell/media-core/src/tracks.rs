//! Stream inventory and track selection model for video, audio, and subtitles.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::color::ColorDescriptor;

/// Identifier for a media stream inside a container or an attached external subtitle track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TrackId(pub u32);

/// Stream kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
}

/// Subtitle encoding kind, separating text/styled formats from bitmap overlays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleFormat {
    Srt,
    WebVtt,
    /// Advanced SubStation Alpha (rendered via `libass` in PR 5; subject to acceptance review).
    Ass,
    /// Blu-ray Presentation Graphic Stream (bitmap).
    Pgs,
    /// DVD VobSub (bitmap).
    VobSub,
    /// DVB bitmap subtitles.
    Dvb,
    Unknown,
}

impl SubtitleFormat {
    /// Whether this subtitle format is rendered as bitmap graphics rather than text cues.
    pub const fn is_bitmap(self) -> bool {
        matches!(self, Self::Pgs | Self::VobSub | Self::Dvb)
    }

    /// Detects subtitle format from a file extension (case-insensitive).
    pub fn from_extension(ext: &str) -> Self {
        match ext.trim().to_ascii_lowercase().as_str() {
            "srt" => Self::Srt,
            "vtt" | "webvtt" => Self::WebVtt,
            "ass" | "ssa" => Self::Ass,
            "sup" | "pgs" => Self::Pgs,
            "idx" | "sub" => Self::VobSub,
            _ => Self::Unknown,
        }
    }
}

/// Metadata for a single video stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoTrackInfo {
    pub id: TrackId,
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub sar_num: u32,
    pub sar_den: u32,
    pub frame_rate_fps: Option<f32>,
    pub color: ColorDescriptor,
    pub title: Option<String>,
    pub is_default: bool,
}

/// Metadata for a single audio stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrackInfo {
    pub id: TrackId,
    pub codec: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
}

/// Metadata for an embedded or sidecar external subtitle stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTrackInfo {
    pub id: TrackId,
    pub format: SubtitleFormat,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
    pub external_path: Option<PathBuf>,
}

/// Complete set of streams discovered in the currently loaded media.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TrackInventory {
    pub video: Vec<VideoTrackInfo>,
    pub audio: Vec<AudioTrackInfo>,
    pub subtitles: Vec<SubtitleTrackInfo>,
    next_external_id: u32,
}

impl TrackInventory {
    /// Creates an inventory from embedded container tracks.
    pub fn new(
        video: Vec<VideoTrackInfo>,
        audio: Vec<AudioTrackInfo>,
        subtitles: Vec<SubtitleTrackInfo>,
    ) -> Self {
        let max_id = video
            .iter()
            .map(|t| t.id.0)
            .chain(audio.iter().map(|t| t.id.0))
            .chain(subtitles.iter().map(|t| t.id.0))
            .max()
            .unwrap_or(0);
        Self {
            video,
            audio,
            subtitles,
            next_external_id: max_id.saturating_add(1_000),
        }
    }

    /// Registers an external sidecar subtitle file and returns its newly assigned [`TrackId`].
    pub fn add_external_subtitle(
        &mut self,
        path: PathBuf,
        format: SubtitleFormat,
        language: Option<String>,
        title: Option<String>,
    ) -> TrackId {
        let id = TrackId(self.next_external_id);
        self.next_external_id = self.next_external_id.saturating_add(1);
        self.subtitles.push(SubtitleTrackInfo {
            id,
            format,
            language,
            title,
            is_default: false,
            is_forced: false,
            external_path: Some(path),
        });
        id
    }

    /// Resolves initial track selection respecting user language preferences and container defaults.
    pub fn choose_initial_selection(
        &self,
        preferred_audio_lang: Option<&str>,
        preferred_subtitle_lang: Option<&str>,
        subtitles_enabled: bool,
    ) -> TrackSelection {
        let video = self
            .video
            .iter()
            .find(|t| t.is_default)
            .or_else(|| self.video.first())
            .map(|t| t.id);

        let audio = preferred_audio_lang
            .and_then(|pref| {
                self.audio
                    .iter()
                    .find(|t| lang_matches(t.language.as_deref(), pref))
            })
            .or_else(|| self.audio.iter().find(|t| t.is_default))
            .or_else(|| self.audio.first())
            .map(|t| t.id);

        let subtitle = if !subtitles_enabled {
            None
        } else {
            preferred_subtitle_lang
                .and_then(|pref| {
                    self.subtitles
                        .iter()
                        .find(|t| lang_matches(t.language.as_deref(), pref))
                })
                .or_else(|| self.subtitles.iter().find(|t| t.is_forced))
                .or_else(|| self.subtitles.iter().find(|t| t.is_default))
                .map(|t| t.id)
        };

        TrackSelection {
            video,
            audio,
            subtitle,
        }
    }
}

/// Active stream selection for the current playback session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrackSelection {
    pub video: Option<TrackId>,
    pub audio: Option<TrackId>,
    pub subtitle: Option<TrackId>,
}

impl TrackSelection {
    /// Switches the active audio track if it exists in `inventory`.
    pub fn select_audio(&mut self, inventory: &TrackInventory, id: Option<TrackId>) -> bool {
        match id {
            None => {
                self.audio = None;
                true
            }
            Some(target) if inventory.audio.iter().any(|t| t.id == target) => {
                self.audio = Some(target);
                true
            }
            Some(_) => false,
        }
    }

    /// Switches the active subtitle track (or disables subtitles with `None`).
    pub fn select_subtitle(&mut self, inventory: &TrackInventory, id: Option<TrackId>) -> bool {
        match id {
            None => {
                self.subtitle = None;
                true
            }
            Some(target) if inventory.subtitles.iter().any(|t| t.id == target) => {
                self.subtitle = Some(target);
                true
            }
            Some(_) => false,
        }
    }
}

/// Matches ISO-639 / BCP-47 language tags leniently (e.g. `"pt-BR"` matches `"pt"` or `"por"`).
fn lang_matches(track_lang: Option<&str>, preferred: &str) -> bool {
    let Some(track) = track_lang else {
        return false;
    };
    let norm = |s: &str| {
        let primary = s
            .trim()
            .to_ascii_lowercase()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_string();
        match primary.as_str() {
            "por" => "pt".to_string(),
            "eng" => "en".to_string(),
            "spa" => "es".to_string(),
            "fra" | "fre" => "fr".to_string(),
            "deu" | "ger" => "de".to_string(),
            "ita" => "it".to_string(),
            "jpn" => "ja".to_string(),
            _ => primary,
        }
    };
    let a = norm(track);
    let b = norm(preferred);
    !a.is_empty() && a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_inventory() -> TrackInventory {
        TrackInventory::new(
            vec![VideoTrackInfo {
                id: TrackId(0),
                codec: "hevc".into(),
                width: 3840,
                height: 2160,
                sar_num: 1,
                sar_den: 1,
                frame_rate_fps: Some(23.976),
                color: ColorDescriptor::hdr10_pq(),
                title: None,
                is_default: true,
            }],
            vec![
                AudioTrackInfo {
                    id: TrackId(1),
                    codec: "aac".into(),
                    channels: 2,
                    sample_rate: 48_000,
                    language: Some("jpn".into()),
                    title: Some("Japanese".into()),
                    is_default: true,
                },
                AudioTrackInfo {
                    id: TrackId(2),
                    codec: "opus".into(),
                    channels: 6,
                    sample_rate: 48_000,
                    language: Some("por".into()),
                    title: Some("Português".into()),
                    is_default: false,
                },
            ],
            vec![
                SubtitleTrackInfo {
                    id: TrackId(3),
                    format: SubtitleFormat::Ass,
                    language: Some("eng".into()),
                    title: Some("English".into()),
                    is_default: true,
                    is_forced: false,
                    external_path: None,
                },
                SubtitleTrackInfo {
                    id: TrackId(4),
                    format: SubtitleFormat::Srt,
                    language: Some("pt-BR".into()),
                    title: Some("Português (BR)".into()),
                    is_default: false,
                    is_forced: false,
                    external_path: None,
                },
            ],
        )
    }

    #[test]
    fn prefers_matching_language_across_iso639_and_bcp47_codes() {
        let inv = sample_inventory();
        let sel = inv.choose_initial_selection(Some("pt-BR"), Some("por"), true);
        assert_eq!(sel.video, Some(TrackId(0)));
        assert_eq!(sel.audio, Some(TrackId(2)));
        assert_eq!(sel.subtitle, Some(TrackId(4)));
    }

    #[test]
    fn falls_back_to_defaults_and_honors_subtitles_disabled() {
        let inv = sample_inventory();
        let sel = inv.choose_initial_selection(Some("de"), Some("de"), true);
        assert_eq!(sel.audio, Some(TrackId(1)));
        assert_eq!(sel.subtitle, Some(TrackId(3)));

        let no_subs = inv.choose_initial_selection(None, Some("pt-BR"), false);
        assert_eq!(no_subs.subtitle, None);
    }

    #[test]
    fn external_subtitle_gets_unique_id_and_can_be_selected() {
        let mut inv = sample_inventory();
        let ext_id = inv.add_external_subtitle(
            PathBuf::from("movie.pt.ass"),
            SubtitleFormat::from_extension("ASS"),
            Some("pt-BR".into()),
            Some("External".into()),
        );
        let mut sel = inv.choose_initial_selection(None, None, true);
        assert!(sel.select_subtitle(&inv, Some(ext_id)));
        assert_eq!(sel.subtitle, Some(ext_id));
        assert!(!sel.select_subtitle(&inv, Some(TrackId(99_999))));
    }
}

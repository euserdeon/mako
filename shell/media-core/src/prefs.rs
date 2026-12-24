//! Persisted user preferences and bounded resume-position history for Mako Media.
//!
//! Uses `#[serde(default)]` everywhere so older or partial `media.json` files load cleanly, and
//! sanitizes/clamps every value at the persistence boundary.

use serde::{Deserialize, Serialize};

use crate::color::AspectRatioMode;
use crate::error::MediaError;
use crate::playback::{MAX_AV_OFFSET_MS, MIN_AV_OFFSET_MS, PlaybackSpeed, Volume};
use crate::playlist::RepeatMode;

/// Minimum subtitle delay offset in milliseconds (-30 s).
pub const MIN_SUBTITLE_DELAY_MS: i32 = -30_000;
/// Maximum subtitle delay offset in milliseconds (+30 s).
pub const MAX_SUBTITLE_DELAY_MS: i32 = 30_000;
/// Maximum number of remembered resume positions kept in `media.json`.
pub const MAX_RESUME_ENTRIES: usize = 64;
/// Minimum duration (30 s) eligible for saving a resume timestamp.
pub const MIN_RESUME_DURATION_US: i64 = 30_000_000;
/// Positions within the first 5 s do not store a resume marker.
pub const RESUME_START_MARGIN_US: i64 = 5_000_000;
/// Positions within the final 10 s are treated as completed and clear the resume marker.
pub const RESUME_END_MARGIN_US: i64 = 10_000_000;

/// Remembered playback position for a previously opened media file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ResumeEntry {
    pub path: String,
    pub position_us: i64,
    pub duration_us: i64,
    pub updated_epoch_secs: u64,
}

/// User preferences for Mako Media, persisted as JSON by the platform host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaPreferences {
    pub volume: f32,
    pub muted: bool,
    pub speed: f32,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub av_offset_ms: i32,
    pub subtitle_delay_ms: i32,
    pub subtitles_enabled: bool,
    pub preferred_audio_lang: Option<String>,
    pub preferred_subtitle_lang: Option<String>,
    pub aspect_ratio: AspectRatioMode,
    pub hardware_decode: bool,
    pub resume_playback: bool,
    pub resume_history: Vec<ResumeEntry>,
}

impl Default for MediaPreferences {
    fn default() -> Self {
        Self {
            volume: Volume::FULL.as_f32(),
            muted: false,
            speed: PlaybackSpeed::NORMAL.as_f32(),
            repeat: RepeatMode::Off,
            shuffle: false,
            av_offset_ms: 0,
            subtitle_delay_ms: 0,
            subtitles_enabled: true,
            preferred_audio_lang: None,
            preferred_subtitle_lang: None,
            aspect_ratio: AspectRatioMode::Auto,
            hardware_decode: true,
            resume_playback: true,
            resume_history: Vec::new(),
        }
    }
}

impl MediaPreferences {
    /// Parses JSON preferences and sanitizes all numeric and list boundaries.
    pub fn from_json_str(json: &str) -> Result<Self, MediaError> {
        let mut prefs: Self =
            serde_json::from_str(json).map_err(|err| MediaError::InvalidPreferences {
                detail: err.to_string(),
            })?;
        prefs.sanitize();
        Ok(prefs)
    }

    /// Serializes a sanitized copy of these preferences to pretty JSON.
    pub fn to_json_pretty(&self) -> Result<String, MediaError> {
        let mut clean = self.clone();
        clean.sanitize();
        serde_json::to_string_pretty(&clean).map_err(|err| MediaError::InvalidPreferences {
            detail: err.to_string(),
        })
    }

    /// Clamps every field to valid domain bounds and normalizes optional strings/history.
    pub fn sanitize(&mut self) {
        self.volume = Volume::new(self.volume).as_f32();
        self.speed = PlaybackSpeed::new(self.speed).as_f32();
        self.av_offset_ms = self.av_offset_ms.clamp(MIN_AV_OFFSET_MS, MAX_AV_OFFSET_MS);
        self.subtitle_delay_ms = self
            .subtitle_delay_ms
            .clamp(MIN_SUBTITLE_DELAY_MS, MAX_SUBTITLE_DELAY_MS);
        self.preferred_audio_lang = normalize_optional_lang(self.preferred_audio_lang.take());
        self.preferred_subtitle_lang = normalize_optional_lang(self.preferred_subtitle_lang.take());

        // Deduplicate by case-folded path (most recent wins) and clamp timestamps.
        self.resume_history.retain(|e| {
            !e.path.trim().is_empty()
                && e.duration_us >= MIN_RESUME_DURATION_US
                && e.position_us > 0
        });
        for entry in &mut self.resume_history {
            entry.position_us = entry.position_us.clamp(0, entry.duration_us);
        }
        self.resume_history
            .sort_by_key(|entry| std::cmp::Reverse(entry.updated_epoch_secs));
        let mut seen = Vec::with_capacity(self.resume_history.len());
        self.resume_history.retain(|entry| {
            let key = entry.path.to_ascii_lowercase();
            if seen.contains(&key) {
                false
            } else {
                seen.push(key);
                true
            }
        });
        self.resume_history.truncate(MAX_RESUME_ENTRIES);
    }

    /// Returns the saved resume position (in microseconds) for `path` when resume is enabled.
    pub fn resume_position_for(&self, path: &str) -> Option<i64> {
        if !self.resume_playback {
            return None;
        }
        self.resume_history
            .iter()
            .find(|entry| entry.path.eq_ignore_ascii_case(path))
            .map(|entry| entry.position_us)
    }

    /// Updates or removes the resume entry for `path`.
    ///
    /// Entries near the start (`<= RESUME_START_MARGIN_US`) or near the end
    /// (`>= duration - RESUME_END_MARGIN_US` or `>= 95%`) remove any prior marker so completed
    /// files restart cleanly from the beginning next time.
    pub fn record_resume(
        &mut self,
        path: &str,
        position_us: i64,
        duration_us: i64,
        updated_epoch_secs: u64,
    ) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        self.resume_history
            .retain(|entry| !entry.path.eq_ignore_ascii_case(trimmed));

        if duration_us < MIN_RESUME_DURATION_US {
            return;
        }
        let end_threshold = duration_us
            .saturating_sub(RESUME_END_MARGIN_US)
            .min((duration_us as f64 * 0.95) as i64);
        if position_us <= RESUME_START_MARGIN_US || position_us >= end_threshold {
            return;
        }

        self.resume_history.insert(
            0,
            ResumeEntry {
                path: trimmed.to_string(),
                position_us: position_us.clamp(0, duration_us),
                duration_us,
                updated_epoch_secs,
            },
        );
        self.resume_history.truncate(MAX_RESUME_ENTRIES);
    }
}

fn normalize_optional_lang(lang: Option<String>) -> Option<String> {
    let trimmed = lang?.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_json_loads_defaults_for_forward_and_backward_compatibility() {
        let prefs = MediaPreferences::from_json_str("{}").expect("empty object loads defaults");
        assert_eq!(prefs, MediaPreferences::default());
    }

    #[test]
    fn sanitize_clamps_out_of_bounds_values_and_round_trips() {
        let mut prefs = MediaPreferences {
            volume: 4.5,
            muted: false,
            speed: 0.01,
            repeat: RepeatMode::All,
            shuffle: true,
            av_offset_ms: 99_999,
            subtitle_delay_ms: -99_999,
            subtitles_enabled: true,
            preferred_audio_lang: Some("  pt-BR  ".into()),
            preferred_subtitle_lang: Some("   ".into()),
            aspect_ratio: AspectRatioMode::Ratio21x9,
            hardware_decode: false,
            resume_playback: true,
            resume_history: Vec::new(),
        };
        prefs.record_resume(
            r"C:\Videos\film.mkv",
            120_000_000,
            3_600_000_000,
            1_700_000_000,
        );
        prefs.sanitize();

        assert_eq!(prefs.volume, 1.0);
        assert_eq!(prefs.speed, crate::playback::MIN_PLAYBACK_SPEED);
        assert_eq!(prefs.av_offset_ms, MAX_AV_OFFSET_MS);
        assert_eq!(prefs.subtitle_delay_ms, MIN_SUBTITLE_DELAY_MS);
        assert_eq!(prefs.preferred_audio_lang.as_deref(), Some("pt-BR"));
        assert_eq!(prefs.preferred_subtitle_lang, None);

        let json = prefs.to_json_pretty().expect("serialize");
        let loaded = MediaPreferences::from_json_str(&json).expect("deserialize");
        assert_eq!(loaded, prefs);
        assert_eq!(
            loaded.resume_position_for(r"c:\videos\film.mkv"),
            Some(120_000_000)
        );
    }

    #[test]
    fn resume_history_ignores_near_start_or_near_end_and_caps_at_max() {
        let mut prefs = MediaPreferences::default();
        let path = r"C:\Videos\episode.mkv";
        let dur = 1_000_000_000; // 1000s

        // Mid-episode saves.
        prefs.record_resume(path, 300_000_000, dur, 10);
        assert_eq!(prefs.resume_position_for(path), Some(300_000_000));

        // Finishing the episode (>= 95%) clears the saved resume position.
        prefs.record_resume(path, 960_000_000, dur, 20);
        assert_eq!(prefs.resume_position_for(path), None);

        // Near start (<= 5s) does not store a resume position.
        prefs.record_resume(path, 2_000_000, dur, 30);
        assert_eq!(prefs.resume_position_for(path), None);

        // Bounded LRU cap at MAX_RESUME_ENTRIES.
        for i in 0..(MAX_RESUME_ENTRIES + 12) {
            prefs.record_resume(
                &format!(r"C:\Videos\clip_{i}.mp4"),
                60_000_000,
                dur,
                100 + i as u64,
            );
        }
        assert_eq!(prefs.resume_history.len(), MAX_RESUME_ENTRIES);
        assert_eq!(
            prefs.resume_position_for(&format!(r"C:\Videos\clip_{}.mp4", MAX_RESUME_ENTRIES + 11)),
            Some(60_000_000)
        );
    }
}

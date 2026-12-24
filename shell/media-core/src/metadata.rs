//! Media metadata and chapter timeline models.
//!
//! Pure data structures populated by any [`crate::ports::MediaBackend`] without leaking
//! container-specific types into the UI or session state.

use serde::{Deserialize, Serialize};

/// Threshold after which "previous chapter" rewinds to the start of the current chapter
/// instead of jumping to the prior chapter (3 seconds).
pub const CHAPTER_REWIND_THRESHOLD_US: i64 = 3_000_000;

/// Unique identifier for a playlist entry within a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MediaId(pub u64);

/// A single chapter marker inside a media container (e.g. MKV/MP4/M4B).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chapter {
    pub index: usize,
    pub title: String,
    pub start_us: i64,
    pub end_us: i64,
}

impl Chapter {
    /// Duration of the chapter in microseconds (clamped to non-negative).
    pub const fn duration_us(&self) -> i64 {
        let delta = self.end_us.saturating_sub(self.start_us);
        if delta < 0 { 0 } else { delta }
    }

    /// Whether `position_us` falls inside `[start_us, end_us)`.
    pub const fn contains(&self, position_us: i64) -> bool {
        position_us >= self.start_us && position_us < self.end_us
    }
}

/// Descriptive metadata extracted from a media container and its tags.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MediaMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub track_number: Option<u32>,
    pub year: Option<u32>,
    pub container_format: Option<String>,
    pub duration_us: Option<i64>,
    pub bit_rate_bps: Option<u64>,
    pub has_video: bool,
    pub has_audio: bool,
    pub artwork_available: bool,
    pub chapters: Vec<Chapter>,
}

impl MediaMetadata {
    /// Returns the non-empty metadata title if available, otherwise falls back to `fallback`.
    pub fn display_title<'a>(&'a self, fallback: &'a str) -> &'a str {
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(fallback)
    }

    /// Returns the chapter covering `position_us`, if any.
    pub fn chapter_at(&self, position_us: i64) -> Option<&Chapter> {
        self.chapters
            .iter()
            .find(|chapter| chapter.contains(position_us))
    }

    /// Returns the next chapter starting strictly after `position_us`.
    pub fn next_chapter(&self, position_us: i64) -> Option<&Chapter> {
        self.chapters
            .iter()
            .find(|chapter| chapter.start_us > position_us)
    }

    /// Returns the target chapter for a "previous chapter" action:
    /// - If more than `CHAPTER_REWIND_THRESHOLD_US` past the current chapter's start, returns the
    ///   current chapter (to rewind to its start).
    /// - Otherwise returns the preceding chapter, if one exists.
    pub fn previous_chapter(&self, position_us: i64) -> Option<&Chapter> {
        let current_idx = self
            .chapters
            .iter()
            .rposition(|chapter| chapter.start_us <= position_us)?;
        let current = &self.chapters[current_idx];
        if position_us.saturating_sub(current.start_us) > CHAPTER_REWIND_THRESHOLD_US {
            Some(current)
        } else if current_idx > 0 {
            Some(&self.chapters[current_idx - 1])
        } else {
            Some(current)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_chapters() -> MediaMetadata {
        MediaMetadata {
            title: Some("  Sample Film  ".into()),
            chapters: vec![
                Chapter {
                    index: 0,
                    title: "Intro".into(),
                    start_us: 0,
                    end_us: 60_000_000,
                },
                Chapter {
                    index: 1,
                    title: "Act I".into(),
                    start_us: 60_000_000,
                    end_us: 180_000_000,
                },
                Chapter {
                    index: 2,
                    title: "Credits".into(),
                    start_us: 180_000_000,
                    end_us: 240_000_000,
                },
            ],
            ..MediaMetadata::default()
        }
    }

    #[test]
    fn display_title_trims_and_falls_back_on_blank() {
        let meta = sample_chapters();
        assert_eq!(meta.display_title("fallback.mkv"), "Sample Film");

        let blank = MediaMetadata {
            title: Some("   ".into()),
            ..MediaMetadata::default()
        };
        assert_eq!(blank.display_title("fallback.mkv"), "fallback.mkv");
    }

    #[test]
    fn chapter_lookup_and_previous_rewind_threshold() {
        let meta = sample_chapters();
        assert_eq!(meta.chapter_at(0).map(|c| c.index), Some(0));
        assert_eq!(meta.chapter_at(60_000_000).map(|c| c.index), Some(1));
        assert_eq!(meta.chapter_at(240_000_000), None);

        assert_eq!(meta.next_chapter(10_000_000).map(|c| c.index), Some(1));
        assert_eq!(meta.next_chapter(180_000_000), None);

        // Within 3s of Act I start -> jump back to Intro.
        assert_eq!(meta.previous_chapter(62_000_000).map(|c| c.index), Some(0));
        // Past 3s into Act I -> rewind to Act I start.
        assert_eq!(meta.previous_chapter(70_000_000).map(|c| c.index), Some(1));
    }
}

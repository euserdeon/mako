//! Bounded LRU thumbnail cache and debounced timeline hover/drag scrub state machine.
//!
//! Pure domain logic (`#![forbid(unsafe_code)]`) guaranteeing bounded memory usage, instant
//! nearest-frame fallback during rapid pointer sweeps, and zero background decode work at rest.

use std::collections::VecDeque;

use crate::playback::SeekGeneration;

/// Maximum scrub preview thumbnail width in pixels (16:9 @2x crisp popover).
pub const THUMBNAIL_MAX_WIDTH: u32 = 240;
/// Maximum scrub preview thumbnail height in pixels.
pub const THUMBNAIL_MAX_HEIGHT: u32 = 135;
/// Default bounded memory ceiling for cached BGRA8 thumbnails (16 MiB).
pub const DEFAULT_THUMBNAIL_CACHE_BYTES: usize = 16 * 1024 * 1024;
/// Default maximum number of cached thumbnail entries.
pub const DEFAULT_THUMBNAIL_CACHE_ENTRIES: usize = 128;
/// Pointer-hover debounce interval in microseconds before dispatching a new decode job (35 ms).
pub const SCRUB_HOVER_DEBOUNCE_US: i64 = 35_000;
/// Minimum interval between live drag-scrub seeks to avoid thrashing the main decoder (80 ms).
pub const SCRUB_DRAG_COMMIT_INTERVAL_US: i64 = 80_000;

/// Quantized timeline bucket identifying a cached hover preview thumbnail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScrubBucket {
    pub index: u64,
    pub step_us: i64,
}

impl ScrubBucket {
    /// Chooses a duration-adaptive bucket step in microseconds:
    /// - `<= 5 min`: 1 s
    /// - `<= 30 min`: 2 s
    /// - `<= 2 h`: 5 s
    /// - `> 2 h`: 10 s
    pub const fn step_for_duration(duration_us: i64) -> i64 {
        if duration_us <= 300_000_000 {
            1_000_000
        } else if duration_us <= 1_800_000_000 {
            2_000_000
        } else if duration_us <= 7_200_000_000 {
            5_000_000
        } else {
            10_000_000
        }
    }

    /// Maps `pts_us` within a media item of `duration_us` to its quantized [`ScrubBucket`].
    pub fn from_pts(pts_us: i64, duration_us: i64) -> Self {
        let step_us = Self::step_for_duration(duration_us.max(1));
        let clamped = pts_us.max(0);
        let index = (clamped / step_us) as u64;
        Self { index, step_us }
    }

    /// Representative target timestamp (in microseconds) at the center/start of this bucket.
    pub const fn target_pts_us(self) -> i64 {
        (self.index as i64).saturating_mul(self.step_us)
    }
}

/// Computes target thumbnail pixel dimensions fitting `(src_w, src_h)` inside
/// `(max_w, max_h)` while preserving aspect ratio and returning even dimensions `>= 2`.
pub fn fit_thumbnail_dimensions(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return (0, 0);
    }
    let scale_x = f64::from(max_w) / f64::from(src_w);
    let scale_y = f64::from(max_h) / f64::from(src_h);
    let scale = scale_x.min(scale_y).min(1.0);
    let w = ((f64::from(src_w) * scale).round() as u32).clamp(2, max_w);
    let h = ((f64::from(src_h) * scale).round() as u32).clamp(2, max_h);
    (w, h)
}

/// Owned premultiplied BGRA8 scrub preview thumbnail image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailImage {
    pub width: u32,
    pub height: u32,
    pub pts_us: i64,
    /// Premultiplied BGRA8 pixel data (`width * height * 4` bytes).
    pub pixels_bgra: Vec<u8>,
}

impl ThumbnailImage {
    pub fn new(width: u32, height: u32, pts_us: i64, pixels_bgra: Vec<u8>) -> Option<Self> {
        let expected = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        if width == 0 || height == 0 || pixels_bgra.len() != expected {
            return None;
        }
        Some(Self {
            width,
            height,
            pts_us: pts_us.max(0),
            pixels_bgra,
        })
    }

    pub fn byte_len(&self) -> usize {
        self.pixels_bgra.len()
    }
}

#[derive(Debug)]
struct CacheEntry {
    bucket: ScrubBucket,
    image: ThumbnailImage,
}

/// Bounded LRU thumbnail cache enforcing both byte and entry-count ceilings.
#[derive(Debug)]
pub struct ThumbnailCache {
    max_bytes: usize,
    max_entries: usize,
    current_bytes: usize,
    entries: VecDeque<CacheEntry>,
}

impl Default for ThumbnailCache {
    fn default() -> Self {
        Self::new(
            DEFAULT_THUMBNAIL_CACHE_BYTES,
            DEFAULT_THUMBNAIL_CACHE_ENTRIES,
        )
    }
}

impl ThumbnailCache {
    pub fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            max_bytes: max_bytes.max(4),
            max_entries: max_entries.max(1),
            current_bytes: 0,
            entries: VecDeque::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub const fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Clears all cached thumbnails (0 bytes retained when media closes).
    pub fn clear(&mut self) {
        self.entries.clear();
        self.current_bytes = 0;
    }

    /// Looks up an exact cached bucket and promotes it to most-recently-used.
    pub fn get_exact(&mut self, bucket: ScrubBucket) -> Option<&ThumbnailImage> {
        let idx = self.entries.iter().position(|e| e.bucket == bucket)?;
        if idx + 1 < self.entries.len()
            && let Some(entry) = self.entries.remove(idx)
        {
            self.entries.push_back(entry);
        }
        self.entries.back().map(|e| &e.image)
    }

    /// Checks whether `bucket` is already cached without mutating LRU order.
    pub fn contains(&self, bucket: ScrubBucket) -> bool {
        self.entries.iter().any(|e| e.bucket == bucket)
    }

    /// Returns the nearest cached thumbnail within `max_distance_us` of `pts_us` (used as an
    /// immediate fallback frame while the exact bucket decodes in the background).
    pub fn get_nearest(&self, pts_us: i64, max_distance_us: i64) -> Option<&ThumbnailImage> {
        let limit = max_distance_us.max(0);
        self.entries
            .iter()
            .filter_map(|e| {
                let dist = e.image.pts_us.abs_diff(pts_us);
                (dist <= limit as u64).then_some((dist, &e.image))
            })
            .min_by_key(|(dist, _)| *dist)
            .map(|(_, img)| img)
    }

    /// Inserts or replaces `bucket`, evicting least-recently-used thumbnails to stay within
    /// `max_bytes` and `max_entries`. Returns `false` if a single image exceeds `max_bytes`.
    pub fn insert(&mut self, bucket: ScrubBucket, image: ThumbnailImage) -> bool {
        let bytes = image.byte_len();
        if bytes > self.max_bytes {
            return false;
        }
        if let Some(pos) = self.entries.iter().position(|e| e.bucket == bucket)
            && let Some(old) = self.entries.remove(pos)
        {
            self.current_bytes = self.current_bytes.saturating_sub(old.image.byte_len());
        }
        while self.entries.len() >= self.max_entries
            || self.current_bytes.saturating_add(bytes) > self.max_bytes
        {
            let Some(evicted) = self.entries.pop_front() else {
                break;
            };
            self.current_bytes = self.current_bytes.saturating_sub(evicted.image.byte_len());
        }
        self.current_bytes = self.current_bytes.saturating_add(bytes);
        self.entries.push_back(CacheEntry { bucket, image });
        true
    }
}

/// Thumbnail decode job emitted by [`ScrubPreviewState`] for the background thumbnail worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrubThumbnailRequest {
    pub bucket: ScrubBucket,
    pub target_pts_us: i64,
    pub generation: SeekGeneration,
}

/// Outcome of polling or updating [`ScrubPreviewState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrubAction {
    /// No background work needed (either hidden, cached, or waiting for debounce).
    Idle,
    /// Dispatch this latest-wins thumbnail decode request to the background worker.
    DecodeThumbnail(ScrubThumbnailRequest),
    /// Commit a throttled seek during active pointer drag scrubbing.
    CommitDragSeek { target_pts_us: i64 },
}

/// Pure hover-preview and drag-scrubbing state machine for the timeline bar.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrubPreviewState {
    hover_fraction: Option<f64>,
    hover_pts_us: i64,
    hover_bucket: Option<ScrubBucket>,
    dragging: bool,
    pending_bucket: Option<ScrubBucket>,
    debounce_deadline_us: i64,
    last_dispatched_bucket: Option<ScrubBucket>,
    last_drag_commit_us: i64,
    generation: SeekGeneration,
}

impl Default for ScrubPreviewState {
    fn default() -> Self {
        Self::new()
    }
}

impl ScrubPreviewState {
    pub fn new() -> Self {
        Self {
            hover_fraction: None,
            hover_pts_us: 0,
            hover_bucket: None,
            dragging: false,
            pending_bucket: None,
            debounce_deadline_us: 0,
            last_dispatched_bucket: None,
            last_drag_commit_us: 0,
            generation: SeekGeneration::INITIAL,
        }
    }

    pub const fn is_visible(&self) -> bool {
        self.hover_fraction.is_some()
    }

    pub const fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub const fn hover_fraction(&self) -> Option<f64> {
        self.hover_fraction
    }

    pub const fn hover_pts_us(&self) -> i64 {
        self.hover_pts_us
    }

    pub const fn hover_bucket(&self) -> Option<ScrubBucket> {
        self.hover_bucket
    }

    /// Resets hover and drag state (e.g. on media change or close) and advances generation so
    /// in-flight background thumbnail results are discarded.
    pub fn reset(&mut self) {
        self.generation = self.generation.next();
        self.hover_fraction = None;
        self.hover_pts_us = 0;
        self.hover_bucket = None;
        self.dragging = false;
        self.pending_bucket = None;
        self.debounce_deadline_us = 0;
        self.last_dispatched_bucket = None;
        self.last_drag_commit_us = 0;
    }

    /// Handles pointer hover over the timeline bar at normalized `fraction` (`0.0..=1.0`).
    ///
    /// If the quantized bucket is already in `cache`, no decode is scheduled. Otherwise sets a
    /// short debounce window so fast pointer sweeps coalesce into one decode request.
    pub fn on_hover_move(
        &mut self,
        fraction: f64,
        duration_us: i64,
        now_us: i64,
        cache: &ThumbnailCache,
    ) -> ScrubAction {
        if !fraction.is_finite() || duration_us <= 0 {
            return ScrubAction::Idle;
        }
        let frac = fraction.clamp(0.0, 1.0);
        let pts_us = (frac * duration_us as f64).round() as i64;
        let bucket = ScrubBucket::from_pts(pts_us, duration_us);

        self.hover_fraction = Some(frac);
        self.hover_pts_us = pts_us;
        self.hover_bucket = Some(bucket);

        if cache.contains(bucket) {
            self.pending_bucket = None;
            return ScrubAction::Idle;
        }

        if self.last_dispatched_bucket == Some(bucket) {
            return ScrubAction::Idle;
        }

        // First hover entry decodes immediately; subsequent rapid sweeps debounce by 35 ms.
        if self.last_dispatched_bucket.is_none() && self.pending_bucket.is_none() {
            self.last_dispatched_bucket = Some(bucket);
            self.pending_bucket = None;
            return ScrubAction::DecodeThumbnail(ScrubThumbnailRequest {
                bucket,
                target_pts_us: bucket.target_pts_us().min(duration_us),
                generation: self.generation,
            });
        }

        self.pending_bucket = Some(bucket);
        self.debounce_deadline_us = now_us.saturating_add(SCRUB_HOVER_DEBOUNCE_US);
        ScrubAction::Idle
    }

    /// Polls whether a debounced hover thumbnail request is now ready to dispatch at `now_us`.
    pub fn poll_debounce(
        &mut self,
        duration_us: i64,
        now_us: i64,
        cache: &ThumbnailCache,
    ) -> ScrubAction {
        let Some(bucket) = self.pending_bucket else {
            return ScrubAction::Idle;
        };
        if now_us < self.debounce_deadline_us {
            return ScrubAction::Idle;
        }
        self.pending_bucket = None;
        if cache.contains(bucket) || self.last_dispatched_bucket == Some(bucket) {
            return ScrubAction::Idle;
        }
        self.last_dispatched_bucket = Some(bucket);
        ScrubAction::DecodeThumbnail(ScrubThumbnailRequest {
            bucket,
            target_pts_us: bucket.target_pts_us().min(duration_us.max(0)),
            generation: self.generation,
        })
    }

    /// Clears hover popover when the pointer leaves the timeline (cancels pending debounce).
    pub fn on_hover_leave(&mut self) {
        if self.dragging {
            return;
        }
        self.hover_fraction = None;
        self.hover_bucket = None;
        self.pending_bucket = None;
        self.last_dispatched_bucket = None;
    }

    /// Starts or updates active pointer drag scrubbing, throttling live seeks to
    /// [`SCRUB_DRAG_COMMIT_INTERVAL_US`].
    pub fn on_drag_move(&mut self, fraction: f64, duration_us: i64, now_us: i64) -> ScrubAction {
        if !fraction.is_finite() || duration_us <= 0 {
            return ScrubAction::Idle;
        }
        let frac = fraction.clamp(0.0, 1.0);
        let pts_us = (frac * duration_us as f64).round() as i64;
        let first_drag = !self.dragging;
        self.dragging = true;
        self.hover_fraction = Some(frac);
        self.hover_pts_us = pts_us;
        self.hover_bucket = Some(ScrubBucket::from_pts(pts_us, duration_us));

        if first_drag
            || now_us.saturating_sub(self.last_drag_commit_us) >= SCRUB_DRAG_COMMIT_INTERVAL_US
        {
            self.last_drag_commit_us = now_us;
            ScrubAction::CommitDragSeek {
                target_pts_us: pts_us,
            }
        } else {
            ScrubAction::Idle
        }
    }

    /// Ends active drag scrubbing and returns the exact final target PTS to seek to.
    pub fn on_drag_end(&mut self, keep_hover: bool) -> Option<i64> {
        if !self.dragging {
            return None;
        }
        self.dragging = false;
        let final_pts = self.hover_pts_us;
        if !keep_hover {
            self.hover_fraction = None;
            self.hover_bucket = None;
            self.pending_bucket = None;
            self.last_dispatched_bucket = None;
        }
        Some(final_pts)
    }

    pub const fn generation(&self) -> SeekGeneration {
        self.generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_thumb(w: u32, h: u32, pts_us: i64) -> ThumbnailImage {
        ThumbnailImage::new(w, h, pts_us, vec![0xAA; (w * h * 4) as usize]).unwrap()
    }

    #[test]
    fn bucket_step_scales_with_duration_and_fit_dimensions_preserve_aspect() {
        assert_eq!(ScrubBucket::step_for_duration(120_000_000), 1_000_000);
        assert_eq!(ScrubBucket::step_for_duration(900_000_000), 2_000_000);
        assert_eq!(ScrubBucket::step_for_duration(5_400_000_000), 5_000_000);
        assert_eq!(ScrubBucket::step_for_duration(10_800_000_000), 10_000_000);

        assert_eq!(fit_thumbnail_dimensions(3840, 2160, 240, 135), (240, 135));
        assert_eq!(fit_thumbnail_dimensions(1080, 1920, 240, 135), (76, 135));
        assert_eq!(fit_thumbnail_dimensions(160, 90, 240, 135), (160, 90));
        assert_eq!(fit_thumbnail_dimensions(0, 1080, 240, 135), (0, 0));
    }

    #[test]
    fn lru_cache_evicts_oldest_under_byte_limit_and_finds_nearest_frame() {
        // Each 10x10 BGRA8 thumbnail is 400 bytes -> budget of 1_000 bytes fits at most 2.
        let mut cache = ThumbnailCache::new(1_000, 10);
        let b1 = ScrubBucket {
            index: 1,
            step_us: 1_000_000,
        };
        let b2 = ScrubBucket {
            index: 2,
            step_us: 1_000_000,
        };
        let b3 = ScrubBucket {
            index: 5,
            step_us: 1_000_000,
        };

        assert!(cache.insert(b1, dummy_thumb(10, 10, 1_000_000)));
        assert!(cache.insert(b2, dummy_thumb(10, 10, 2_000_000)));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.current_bytes(), 800);

        // Touch b1 -> b2 becomes LRU and gets evicted when b3 arrives.
        assert!(cache.get_exact(b1).is_some());
        assert!(cache.insert(b3, dummy_thumb(10, 10, 5_000_000)));
        assert!(cache.contains(b1));
        assert!(!cache.contains(b2));
        assert!(cache.contains(b3));
        assert_eq!(cache.current_bytes(), 800);

        // Nearest lookup finds b3 (5s) for a 4.2s query within 2s distance.
        assert_eq!(
            cache
                .get_nearest(4_200_000, 2_000_000)
                .map(|img| img.pts_us),
            Some(5_000_000)
        );
        assert!(cache.get_nearest(20_000_000, 2_000_000).is_none());

        cache.clear();
        assert_eq!(cache.current_bytes(), 0);
        assert!(cache.is_empty());
    }

    #[test]
    fn scrub_preview_debounces_hover_sweeps_and_throttles_drag_seeks() {
        let cache = ThumbnailCache::default();
        let mut state = ScrubPreviewState::new();
        let duration = 100_000_000; // 100s (1s buckets)

        // First hover entry dispatches immediately.
        let a1 = state.on_hover_move(0.10, duration, 1_000_000, &cache);
        assert!(matches!(a1, ScrubAction::DecodeThumbnail(req) if req.target_pts_us == 10_000_000));

        // Rapid sweep updates pending bucket without immediately spamming decode requests.
        assert_eq!(
            state.on_hover_move(0.20, duration, 1_005_000, &cache),
            ScrubAction::Idle
        );
        assert_eq!(
            state.on_hover_move(0.30, duration, 1_010_000, &cache),
            ScrubAction::Idle
        );
        assert_eq!(
            state.poll_debounce(duration, 1_020_000, &cache),
            ScrubAction::Idle
        );
        // Once 35 ms debounce elapses, only the latest swept bucket (30s) dispatches!
        let a2 = state.poll_debounce(duration, 1_046_000, &cache);
        assert!(matches!(a2, ScrubAction::DecodeThumbnail(req) if req.target_pts_us == 30_000_000));

        // Drag scrub commits first move immediately, throttles rapid intermediate moves, and
        // commits exact position on release.
        assert_eq!(
            state.on_drag_move(0.50, duration, 2_000_000),
            ScrubAction::CommitDragSeek {
                target_pts_us: 50_000_000
            }
        );
        assert_eq!(
            state.on_drag_move(0.55, duration, 2_030_000),
            ScrubAction::Idle
        );
        assert_eq!(
            state.on_drag_move(0.60, duration, 2_085_000),
            ScrubAction::CommitDragSeek {
                target_pts_us: 60_000_000
            }
        );
        assert_eq!(state.on_drag_end(false), Some(60_000_000));
        assert!(!state.is_visible());
    }
}

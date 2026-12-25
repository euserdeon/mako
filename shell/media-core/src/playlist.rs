//! Ordered media playback queue with repeat modes and deterministic shuffle.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::metadata::MediaId;

/// Default threshold past which "Previous" restarts the current item instead of jumping back (3s).
pub const PREVIOUS_RESTART_THRESHOLD_US: i64 = 3_000_000;

/// Playlist repeat policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepeatMode {
    #[default]
    Off,
    All,
    One,
}

impl RepeatMode {
    /// Cycles through `Off -> All -> One -> Off`.
    pub const fn cycle(self) -> Self {
        match self {
            Self::Off => Self::All,
            Self::All => Self::One,
            Self::One => Self::Off,
        }
    }
}

/// One queued media item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistItem {
    pub id: MediaId,
    pub source: PathBuf,
    pub display_name: String,
    pub duration_us: Option<i64>,
}

/// Action returned by [`Playlist::previous`] so the caller knows whether to seek to 0 or open a
/// different item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviousAction {
    None,
    RestartCurrent,
    SelectIndex(usize),
}

/// Ordered playlist supporting linear and deterministic shuffled navigation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Playlist {
    items: Vec<PlaylistItem>,
    current: Option<usize>,
    repeat: RepeatMode,
    shuffle: bool,
    shuffle_order: Vec<usize>,
    next_id: u64,
}

impl Playlist {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn items(&self) -> &[PlaylistItem] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub const fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current(&self) -> Option<&PlaylistItem> {
        self.current.and_then(|idx| self.items.get(idx))
    }

    pub const fn repeat_mode(&self) -> RepeatMode {
        self.repeat
    }

    pub const fn is_shuffle(&self) -> bool {
        self.shuffle
    }

    pub fn set_repeat_mode(&mut self, mode: RepeatMode) {
        self.repeat = mode;
    }

    /// Enables or disables shuffle using a deterministic `seed`.
    ///
    /// When enabled, the currently playing item (if any) is placed at position 0 of the shuffle
    /// order so playback continues smoothly without repeating the active track immediately.
    pub fn set_shuffle(&mut self, enabled: bool, seed: u64) {
        self.shuffle = enabled;
        if enabled {
            self.rebuild_shuffle_order(seed);
        } else {
            self.shuffle_order.clear();
        }
    }

    /// Appends a media source to the end of the queue and returns its assigned [`MediaId`].
    pub fn push(&mut self, source: PathBuf, display_name: impl Into<String>) -> MediaId {
        let id = self.alloc_id();
        let idx = self.items.len();
        self.items.push(PlaylistItem {
            id,
            source,
            display_name: display_name.into(),
            duration_us: None,
        });
        if self.shuffle {
            self.shuffle_order.push(idx);
        }
        if self.current.is_none() {
            self.current = Some(0);
        }
        id
    }

    /// Replaces the entire queue with `sources`, selecting index 0 if non-empty.
    pub fn replace_all<I>(&mut self, entries: I, shuffle_seed: u64)
    where
        I: IntoIterator<Item = (PathBuf, String)>,
    {
        self.items.clear();
        self.shuffle_order.clear();
        for (source, display_name) in entries {
            let id = self.alloc_id();
            self.items.push(PlaylistItem {
                id,
                source,
                display_name,
                duration_us: None,
            });
        }
        self.current = if self.items.is_empty() { None } else { Some(0) };
        if self.shuffle {
            self.rebuild_shuffle_order(shuffle_seed);
        }
    }

    /// Inserts an item immediately after the current track (or at index 0 if empty).
    pub fn insert_next(&mut self, source: PathBuf, display_name: impl Into<String>) -> MediaId {
        let id = self.alloc_id();
        let insert_at = self
            .current
            .map_or(0, |cur| (cur + 1).min(self.items.len()));
        self.items.insert(
            insert_at,
            PlaylistItem {
                id,
                source,
                display_name: display_name.into(),
                duration_us: None,
            },
        );
        if self.current.is_none() {
            self.current = Some(0);
        }
        if self.shuffle {
            for slot in &mut self.shuffle_order {
                if *slot >= insert_at {
                    *slot += 1;
                }
            }
            if let Some(cur) = self.current
                && let Some(pos) = self.shuffle_order.iter().position(|&idx| idx == cur)
            {
                self.shuffle_order.insert(pos + 1, insert_at);
            } else {
                self.shuffle_order.push(insert_at);
            }
        }
        id
    }

    /// Removes the item at `index`, keeping the current cursor and shuffle order consistent.
    pub fn remove(&mut self, index: usize) -> Option<PlaylistItem> {
        if index >= self.items.len() {
            return None;
        }
        let removed = self.items.remove(index);
        if self.items.is_empty() {
            self.current = None;
            self.shuffle_order.clear();
            return Some(removed);
        }
        if let Some(cur) = self.current {
            if cur == index {
                self.current = Some(index.min(self.items.len() - 1));
            } else if cur > index {
                self.current = Some(cur - 1);
            }
        }
        if self.shuffle {
            self.shuffle_order.retain(|&i| i != index);
            for slot in &mut self.shuffle_order {
                if *slot > index {
                    *slot -= 1;
                }
            }
        }
        Some(removed)
    }

    /// Clears the entire queue.
    pub fn clear(&mut self) {
        self.items.clear();
        self.current = None;
        self.shuffle_order.clear();
    }

    /// Updates cached duration metadata for an item by index.
    pub fn set_duration(&mut self, index: usize, duration_us: Option<i64>) {
        if let Some(item) = self.items.get_mut(index) {
            item.duration_us = duration_us;
        }
    }

    /// Selects a specific item by queue index.
    pub fn select(&mut self, index: usize) -> Option<&PlaylistItem> {
        if index < self.items.len() {
            self.current = Some(index);
            self.items.get(index)
        } else {
            None
        }
    }

    /// Advances to the next item after natural end-of-stream (honors `RepeatMode::One`).
    pub fn next_on_eos(&mut self) -> Option<usize> {
        let cur = self.current?;
        if self.repeat == RepeatMode::One {
            return Some(cur);
        }
        self.step_forward(self.repeat == RepeatMode::All)
    }

    /// Advances to the next item on explicit user action (steps past `RepeatMode::One`).
    pub fn next_manual(&mut self) -> Option<usize> {
        self.step_forward(self.repeat != RepeatMode::Off)
    }

    /// Moves to the previous item, or restarts the current item if past `restart_threshold_us`.
    pub fn previous(&mut self, position_us: i64, restart_threshold_us: i64) -> PreviousAction {
        let Some(cur) = self.current else {
            return PreviousAction::None;
        };
        if position_us > restart_threshold_us {
            return PreviousAction::RestartCurrent;
        }
        let wrap = self.repeat != RepeatMode::Off;
        match self.step_backward(wrap) {
            Some(idx) if idx != cur => PreviousAction::SelectIndex(idx),
            Some(_) => PreviousAction::RestartCurrent,
            None => PreviousAction::RestartCurrent,
        }
    }

    fn alloc_id(&mut self) -> MediaId {
        self.next_id = self.next_id.wrapping_add(1);
        MediaId(self.next_id)
    }

    fn step_forward(&mut self, wrap: bool) -> Option<usize> {
        let cur = self.current?;
        if self.items.is_empty() {
            return None;
        }
        let next = if self.shuffle && self.shuffle_order.len() == self.items.len() {
            let pos = self.shuffle_order.iter().position(|&i| i == cur)?;
            if pos + 1 < self.shuffle_order.len() {
                Some(self.shuffle_order[pos + 1])
            } else if wrap {
                Some(self.shuffle_order[0])
            } else {
                None
            }
        } else if cur + 1 < self.items.len() {
            Some(cur + 1)
        } else if wrap {
            Some(0)
        } else {
            None
        };
        if let Some(idx) = next {
            self.current = Some(idx);
        }
        next
    }

    fn step_backward(&mut self, wrap: bool) -> Option<usize> {
        let cur = self.current?;
        if self.items.is_empty() {
            return None;
        }
        let prev = if self.shuffle && self.shuffle_order.len() == self.items.len() {
            let pos = self.shuffle_order.iter().position(|&i| i == cur)?;
            if pos > 0 {
                Some(self.shuffle_order[pos - 1])
            } else if wrap {
                self.shuffle_order.last().copied()
            } else {
                None
            }
        } else if cur > 0 {
            Some(cur - 1)
        } else if wrap {
            Some(self.items.len() - 1)
        } else {
            None
        };
        if let Some(idx) = prev {
            self.current = Some(idx);
        }
        prev
    }

    fn rebuild_shuffle_order(&mut self, seed: u64) {
        let n = self.items.len();
        self.shuffle_order = (0..n).collect();
        if n <= 1 {
            return;
        }
        let mut rng = SplitMix64::new(seed);
        // Fisher-Yates shuffle.
        for i in (1..n).rev() {
            let j = (rng.next_u64() as usize) % (i + 1);
            self.shuffle_order.swap(i, j);
        }
        // Keep current track pinned at shuffle index 0 so we don't jump backward/repeat it.
        if let Some(cur) = self.current
            && let Some(pos) = self.shuffle_order.iter().position(|&idx| idx == cur)
        {
            self.shuffle_order.swap(0, pos);
        }
    }
}

/// Minimal deterministic PRNG (SplitMix64) avoiding external `rand` dependencies in `media-core`.
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three_track_playlist() -> Playlist {
        let mut list = Playlist::new();
        list.push(PathBuf::from("a.mp4"), "A");
        list.push(PathBuf::from("b.mp4"), "B");
        list.push(PathBuf::from("c.mp4"), "C");
        list
    }

    #[test]
    fn linear_navigation_respects_repeat_modes() {
        let mut list = three_track_playlist();
        assert_eq!(list.current_index(), Some(0));

        // Repeat::Off stops at end on EOS.
        assert_eq!(list.next_on_eos(), Some(1));
        assert_eq!(list.next_on_eos(), Some(2));
        assert_eq!(list.next_on_eos(), None);

        // Repeat::All wraps around.
        list.set_repeat_mode(RepeatMode::All);
        assert_eq!(list.next_on_eos(), Some(0));

        // Repeat::One repeats current on EOS, but advances on manual Next.
        list.set_repeat_mode(RepeatMode::One);
        assert_eq!(list.next_on_eos(), Some(0));
        assert_eq!(list.next_manual(), Some(1));
    }

    #[test]
    fn previous_restarts_past_threshold_and_steps_back_before_threshold() {
        let mut list = three_track_playlist();
        list.select(1);
        assert_eq!(
            list.previous(5_000_000, PREVIOUS_RESTART_THRESHOLD_US),
            PreviousAction::RestartCurrent
        );
        assert_eq!(list.current_index(), Some(1));

        assert_eq!(
            list.previous(1_000_000, PREVIOUS_RESTART_THRESHOLD_US),
            PreviousAction::SelectIndex(0)
        );
        assert_eq!(list.current_index(), Some(0));
    }

    #[test]
    fn deterministic_shuffle_visits_every_item_starting_from_current() {
        let mut list = Playlist::new();
        for i in 0..6 {
            list.push(PathBuf::from(format!("{i}.flac")), format!("Track {i}"));
        }
        list.select(2);
        list.set_shuffle(true, 0xCAFE_BABE);

        let mut visited = vec![list.current_index().unwrap()];
        while let Some(next) = list.next_on_eos() {
            visited.push(next);
        }
        assert_eq!(visited[0], 2);
        visited.sort_unstable();
        assert_eq!(visited, vec![0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn remove_keeps_current_and_shuffle_indices_valid() {
        let mut list = three_track_playlist();
        list.select(2);
        list.set_shuffle(true, 42);
        // Removing item before current shifts current down by 1.
        let removed = list.remove(0).unwrap();
        assert_eq!(removed.display_name, "A");
        assert_eq!(list.current_index(), Some(1));
        assert_eq!(list.current().unwrap().display_name, "C");

        // Removing current clamps cleanly to remaining valid index.
        list.remove(1);
        assert_eq!(list.current_index(), Some(0));
        assert_eq!(list.current().unwrap().display_name, "B");
    }

    #[test]
    fn insert_next_places_track_immediately_after_current() {
        let mut list = three_track_playlist();
        list.select(0);
        list.insert_next(PathBuf::from("urgent.mp4"), "Urgent");
        assert_eq!(list.next_manual(), Some(1));
        assert_eq!(list.current().unwrap().display_name, "Urgent");
    }
}

//! Bounded O(1)-amortized LRU cache for OS-extracted file icons & thumbnails keyed by cache key / path.

use std::collections::{HashMap, VecDeque};

use shell_core::IconBitmap;

/// Bounded least-recently-used cache backing `FinderRenderContext::os_icons`.
///
/// Keeps a direct `HashMap<String, IconBitmap>` view so the render pipeline stays untouched
/// while preventing unbounded growth and redundant re-requests during large-folder scrolling.
pub struct IconLruCache {
    least: usize,
    capacity: usize,
    tick: u64,
    bitmaps: HashMap<String, IconBitmap>,
    stamps: HashMap<String, u64>,
    order: VecDeque<(String, u64)>,
}

impl IconLruCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        Self {
            least: cap,
            capacity: cap,
            tick: 0,
            bitmaps: HashMap::with_capacity(cap.min(256)),
            stamps: HashMap::with_capacity(cap.min(256)),
            order: VecDeque::with_capacity(cap.min(256) * 2),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.bitmaps.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.bitmaps.is_empty()
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Makes room for `wanted` pictures at once and those that come late for others: with less, the
    /// ones on the screen would take the place of each other for ever. Returns the keys of those
    /// that lost theirs.
    pub fn fit(&mut self, wanted: usize) -> Vec<String> {
        self.capacity = self.least.max(wanted + wanted / 2);
        let over = self.bitmaps.len().saturating_sub(self.capacity);
        (0..over).filter_map(|_| self.evict_oldest()).collect()
    }

    /// Read-only map view passed directly into `FinderRenderContext::os_icons`.
    #[inline]
    pub fn as_map(&self) -> &HashMap<String, IconBitmap> {
        &self.bitmaps
    }

    /// Returns `true` if `key` is cached and marks it as most-recently-used.
    pub fn contains_and_touch(&mut self, key: &str) -> bool {
        if let Some(stamp) = self.stamps.get_mut(key) {
            self.tick = self.tick.wrapping_add(1);
            let ts = self.tick;
            *stamp = ts;
            self.order.push_back((key.to_string(), ts));
            if self.order.len() > self.capacity * 4 {
                self.compact_order();
            }
            true
        } else {
            false
        }
    }

    fn compact_order(&mut self) {
        let stamps = &self.stamps;
        self.order
            .retain(|(k, ts)| stamps.get(k).copied() == Some(*ts));
    }

    fn evict_oldest(&mut self) -> Option<String> {
        while let Some((k, ts)) = self.order.pop_front() {
            if self.stamps.get(&k).copied() == Some(ts) {
                self.bitmaps.remove(&k);
                self.stamps.remove(&k);
                return Some(k);
            }
        }
        // Fallback if queue ever desynced (should never happen).
        if let Some(oldest_key) = self
            .stamps
            .iter()
            .min_by_key(|&(_, &ts)| ts)
            .map(|(k, _)| k.clone())
        {
            self.bitmaps.remove(&oldest_key);
            self.stamps.remove(&oldest_key);
            return Some(oldest_key);
        }
        None
    }

    /// Inserts `bitmap` under `key`, returning the evicted least-recently-used key if full.
    pub fn insert(&mut self, key: String, bitmap: IconBitmap) -> Option<String> {
        self.tick = self.tick.wrapping_add(1);
        let stamp = self.tick;
        if self.bitmaps.contains_key(&key) {
            self.bitmaps.insert(key.clone(), bitmap);
            self.stamps.insert(key.clone(), stamp);
            self.order.push_back((key, stamp));
            if self.order.len() > self.capacity * 4 {
                self.compact_order();
            }
            return None;
        }

        let evicted = if self.bitmaps.len() >= self.capacity {
            self.evict_oldest()
        } else {
            None
        };

        self.stamps.insert(key.clone(), stamp);
        self.order.push_back((key.clone(), stamp));
        self.bitmaps.insert(key, bitmap);
        evicted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_bmp() -> IconBitmap {
        IconBitmap::new(4, 4, vec![0xFFFF_FFFF; 16])
    }

    #[test]
    fn lru_evicts_least_recently_used_entry_and_respects_touch() {
        let mut cache = IconLruCache::new(16);
        for i in 0..16 {
            assert!(cache.insert(format!("k{i}"), dummy_bmp()).is_none());
        }
        assert_eq!(cache.len(), 16);

        // Touch k0 so k1 becomes the oldest entry
        assert!(cache.contains_and_touch("k0"));
        let evicted = cache.insert("k16".to_string(), dummy_bmp());
        assert_eq!(evicted.as_deref(), Some("k1"));
        assert!(cache.as_map().contains_key("k0"));
        assert!(!cache.as_map().contains_key("k1"));
        assert!(cache.as_map().contains_key("k16"));
    }

    #[test]
    fn a_window_full_of_pictures_has_room_for_all_of_them() {
        let mut cache = IconLruCache::new(16);
        assert!(cache.fit(40).is_empty());
        for i in 0..60 {
            assert!(cache.insert(format!("k{i}"), dummy_bmp()).is_none());
        }
        assert_eq!(cache.insert("k60".to_string(), dummy_bmp()).as_deref(), Some("k0"));
        // With fewer of them on the screen, the rest is let go of.
        let gone = cache.fit(4);
        assert_eq!((gone.len(), cache.len()), (44, 16));
        assert!(cache.as_map().contains_key("k60") && !cache.as_map().contains_key(&gone[43]));
    }
}

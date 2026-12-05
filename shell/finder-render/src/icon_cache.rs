//! Bounded LRU cache for OS-extracted file icons & thumbnails keyed by cache key / path.

use std::collections::HashMap;

use shell_core::IconBitmap;

/// Bounded least-recently-used cache backing `FinderRenderContext::os_icons`.
///
/// Keeps a direct `HashMap<String, IconBitmap>` view so the render pipeline stays untouched
/// while preventing unbounded growth and redundant re-requests during large-folder scrolling.
pub struct IconLruCache {
    capacity: usize,
    tick: u64,
    bitmaps: HashMap<String, IconBitmap>,
    stamps: HashMap<String, u64>,
}

impl IconLruCache {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        Self {
            capacity: cap,
            tick: 0,
            bitmaps: HashMap::with_capacity(cap.min(128)),
            stamps: HashMap::with_capacity(cap.min(128)),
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

    /// Read-only map view passed directly into `FinderRenderContext::os_icons`.
    #[inline]
    pub fn as_map(&self) -> &HashMap<String, IconBitmap> {
        &self.bitmaps
    }

    /// Returns `true` if `key` is cached and marks it as most-recently-used.
    pub fn contains_and_touch(&mut self, key: &str) -> bool {
        if self.bitmaps.contains_key(key) {
            self.tick = self.tick.wrapping_add(1);
            if let Some(stamp) = self.stamps.get_mut(key) {
                *stamp = self.tick;
            }
            true
        } else {
            false
        }
    }

    /// Inserts `bitmap` under `key`, returning the evicted least-recently-used key if full.
    pub fn insert(&mut self, key: String, bitmap: IconBitmap) -> Option<String> {
        self.tick = self.tick.wrapping_add(1);
        let stamp = self.tick;
        if self.bitmaps.contains_key(&key) {
            self.bitmaps.insert(key.clone(), bitmap);
            self.stamps.insert(key, stamp);
            return None;
        }

        let mut evicted = None;
        if self.bitmaps.len() >= self.capacity
            && let Some(oldest_key) = self
                .stamps
                .iter()
                .min_by_key(|&(_, &ts)| ts)
                .map(|(k, _)| k.clone())
        {
            self.bitmaps.remove(&oldest_key);
            self.stamps.remove(&oldest_key);
            evicted = Some(oldest_key);
        }

        self.stamps.insert(key.clone(), stamp);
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
}

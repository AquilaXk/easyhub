//! The map-backed LRU of the per-stream markdown caches (`touchLru` of `src/tui/markdown/lru.mjs`): the most recently
//! inserted or read entry is last, the oldest entries are evicted when more than `max` remain.

use std::borrow::Borrow;
use std::hash::Hash;

use easyhub_js::lru::LruMap;

pub struct Lru<K, V> {
    max: usize,
    map: LruMap<K, V>,
}

impl<K: Hash + Eq + Clone, V> Lru<K, V> {
    pub fn new(max: usize) -> Self {
        Self { max, map: LruMap::with_capacity(max.min(64)) }
    }

    /// `touchLru(cache, key, value, max)`: inserts or refreshes `key` as the most recent entry, then evicts the oldest
    /// until at most `max` remain.
    pub fn touch(&mut self, key: K, value: V) {
        if self.max == 0 {
            return;
        }
        self.map.insert(key, value);
        while self.map.len() > self.max {
            if self.map.pop_lru().is_none() {
                break;
            }
        }
    }

    /// `cache.get(key)` followed by a refresh of a hit.
    pub fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        self.map.get(key)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_entry_goes_first_and_a_read_refreshes() {
        let mut cache: Lru<String, u32> = Lru::new(2);
        cache.touch("a".to_owned(), 1);
        cache.touch("b".to_owned(), 2);
        assert_eq!(cache.get("a"), Some(&1));
        cache.touch("c".to_owned(), 3);
        assert_eq!(cache.get("b"), None);
        assert_eq!(cache.get("a"), Some(&1));
        assert_eq!(cache.get("c"), Some(&3));
        assert_eq!(cache.len(), 2);
        cache.touch("a".to_owned(), 9);
        assert_eq!(cache.get("a"), Some(&9));
        assert_eq!(cache.len(), 2);
        assert!(!cache.is_empty());
    }
}

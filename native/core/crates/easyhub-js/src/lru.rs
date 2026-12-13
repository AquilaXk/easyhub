//! O(1) indexed doubly-linked LRU map backed by a `HashMap` and slot arena.
//!
//! Avoids O(N) `VecDeque::remove` / `Vec::retain` scans on refresh and eviction with zero `unsafe`
//! code and O(1) slot reuse via an intrusive freelist.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

// WHY: sentinel index for absent prev/next/head/tail/freelist links inside the slot arena.
const NONE: usize = usize::MAX;

struct Node<K, V> {
    key: K,
    value: V,
    prev: usize,
    next: usize,
}

enum Slot<K, V> {
    Occupied(Node<K, V>),
    Vacant { next_free: usize },
}

/// Ordered key-value map tracking least-recently-used (`head`) to most-recently-used (`tail`)
/// order in O(1) time per lookup, refresh, insert, remove, and LRU eviction.
pub struct LruMap<K, V> {
    index: HashMap<K, usize>,
    nodes: Vec<Slot<K, V>>,
    head: usize,
    tail: usize,
    free_head: usize,
}

impl<K, V> Default for LruMap<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> LruMap<K, V> {
    pub fn new() -> Self {
        Self { index: HashMap::new(), nodes: Vec::new(), head: NONE, tail: NONE, free_head: NONE }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self { index: HashMap::with_capacity(capacity), nodes: Vec::with_capacity(capacity), head: NONE, tail: NONE, free_head: NONE }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Borrows the least-recently-used `(key, value)` pair without modifying recency order.
    pub fn peek_lru(&self) -> Option<(&K, &V)> {
        if self.head == NONE {
            return None;
        }
        match &self.nodes[self.head] {
            Slot::Occupied(node) => Some((&node.key, &node.value)),
            Slot::Vacant { .. } => None,
        }
    }

    /// Collects references to all keys in least-recently-used to most-recently-used order.
    pub fn keys_lru(&self) -> Vec<&K> {
        let mut keys = Vec::with_capacity(self.index.len());
        let mut cur = self.head;
        while cur != NONE {
            match &self.nodes[cur] {
                Slot::Occupied(node) => {
                    keys.push(&node.key);
                    cur = node.next;
                }
                Slot::Vacant { .. } => break,
            }
        }
        keys
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = match &mut self.nodes[idx] {
            Slot::Occupied(node) => {
                let links = (node.prev, node.next);
                node.prev = NONE;
                node.next = NONE;
                links
            }
            Slot::Vacant { .. } => return,
        };
        if prev != NONE {
            if let Slot::Occupied(prev_node) = &mut self.nodes[prev] {
                prev_node.next = next;
            }
        } else {
            self.head = next;
        }
        if next != NONE {
            if let Slot::Occupied(next_node) = &mut self.nodes[next] {
                next_node.prev = prev;
            }
        } else {
            self.tail = prev;
        }
    }

    fn push_tail(&mut self, idx: usize) {
        let old_tail = self.tail;
        if let Slot::Occupied(node) = &mut self.nodes[idx] {
            node.prev = old_tail;
            node.next = NONE;
        }
        if old_tail != NONE {
            if let Slot::Occupied(tail_node) = &mut self.nodes[old_tail] {
                tail_node.next = idx;
            }
        } else {
            self.head = idx;
        }
        self.tail = idx;
    }

    #[inline]
    fn move_to_tail(&mut self, idx: usize) {
        if self.tail == idx {
            return;
        }
        self.unlink(idx);
        self.push_tail(idx);
    }

    fn alloc_slot(&mut self, key: K, value: V) -> usize {
        let slot = Slot::Occupied(Node { key, value, prev: NONE, next: NONE });
        if self.free_head != NONE {
            let idx = self.free_head;
            if let Slot::Vacant { next_free } = std::mem::replace(&mut self.nodes[idx], slot) {
                self.free_head = next_free;
            } else {
                self.free_head = NONE;
            }
            idx
        } else {
            let idx = self.nodes.len();
            self.nodes.push(slot);
            idx
        }
    }

    fn remove_slot(&mut self, idx: usize) -> Option<Node<K, V>> {
        self.unlink(idx);
        let vacant = Slot::Vacant { next_free: self.free_head };
        match std::mem::replace(&mut self.nodes[idx], vacant) {
            Slot::Occupied(node) => {
                self.free_head = idx;
                Some(node)
            }
            Slot::Vacant { next_free } => {
                self.nodes[idx] = Slot::Vacant { next_free };
                None
            }
        }
    }

    fn compact_if_empty(&mut self) {
        if self.index.is_empty() {
            self.nodes.clear();
            self.head = NONE;
            self.tail = NONE;
            self.free_head = NONE;
        }
    }
}

impl<K: Hash + Eq, V> LruMap<K, V> {
    /// Borrows the value for `key` without modifying recency order.
    pub fn peek<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let &idx = self.index.get(key)?;
        match &self.nodes[idx] {
            Slot::Occupied(node) => Some(&node.value),
            Slot::Vacant { .. } => None,
        }
    }

    /// Looks up `key`, promotes it to most-recently-used, and returns a shared reference to its value.
    pub fn get<Q>(&mut self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let &idx = self.index.get(key)?;
        self.move_to_tail(idx);
        match &self.nodes[idx] {
            Slot::Occupied(node) => Some(&node.value),
            Slot::Vacant { .. } => None,
        }
    }

    /// Looks up `key`, promotes it to most-recently-used, and returns a mutable reference to its value.
    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let &idx = self.index.get(key)?;
        self.move_to_tail(idx);
        match &mut self.nodes[idx] {
            Slot::Occupied(node) => Some(&mut node.value),
            Slot::Vacant { .. } => None,
        }
    }

    /// Removes `key` from the map in O(1), returning its value if present.
    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        let idx = self.index.remove(key)?;
        let value = self.remove_slot(idx).map(|node| node.value);
        self.compact_if_empty();
        value
    }

    /// Removes and returns the least-recently-used `(key, value)` pair in O(1).
    pub fn pop_lru(&mut self) -> Option<(K, V)> {
        if self.head == NONE {
            return None;
        }
        let idx = self.head;
        let node = self.remove_slot(idx)?;
        self.index.remove(&node.key);
        self.compact_if_empty();
        Some((node.key, node.value))
    }
}

impl<K: Hash + Eq + Clone, V> LruMap<K, V> {
    /// Inserts or replaces `key`, placing it at the most-recently-used position in O(1).
    /// Returns the previous value if `key` was already present.
    pub fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(&idx) = self.index.get(&key) {
            self.move_to_tail(idx);
            if let Slot::Occupied(node) = &mut self.nodes[idx] {
                return Some(std::mem::replace(&mut node.value, value));
            }
        }
        let idx = self.alloc_slot(key.clone(), value);
        self.push_tail(idx);
        self.index.insert(key, idx);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_invariants<K: Hash + Eq + std::fmt::Debug, V>(map: &LruMap<K, V>) {
        if map.is_empty() {
            assert_eq!(map.head, NONE);
            assert_eq!(map.tail, NONE);
            assert_eq!(map.free_head, NONE);
            assert!(map.nodes.is_empty());
            return;
        }
        let mut forward = Vec::new();
        let mut cur = map.head;
        let mut prev = NONE;
        while cur != NONE {
            match &map.nodes[cur] {
                Slot::Occupied(node) => {
                    assert_eq!(node.prev, prev);
                    assert_eq!(map.index.get(&node.key), Some(&cur));
                    forward.push(cur);
                    prev = cur;
                    cur = node.next;
                }
                Slot::Vacant { .. } => panic!("vacant slot {cur} reachable from head"),
            }
            assert!(forward.len() <= map.nodes.len());
        }
        assert_eq!(prev, map.tail);
        assert_eq!(forward.len(), map.len());

        let mut free_count = 0usize;
        let mut f = map.free_head;
        while f != NONE {
            match &map.nodes[f] {
                Slot::Vacant { next_free } => {
                    free_count += 1;
                    f = *next_free;
                }
                Slot::Occupied(_) => panic!("occupied slot {f} on freelist"),
            }
            assert!(free_count <= map.nodes.len());
        }
        assert_eq!(forward.len() + free_count, map.nodes.len());
    }

    #[test]
    fn maintains_order_and_reuses_slots_across_insert_get_remove_and_pop() {
        let mut map: LruMap<String, u32> = LruMap::with_capacity(4);
        assert_invariants(&map);
        assert_eq!(map.pop_lru(), None);
        assert_eq!(map.peek_lru(), None);

        assert_eq!(map.insert("a".to_owned(), 1), None);
        assert_eq!(map.insert("b".to_owned(), 2), None);
        assert_eq!(map.insert("c".to_owned(), 3), None);
        assert_invariants(&map);
        assert_eq!(map.peek_lru(), Some((&"a".to_owned(), &1)));

        // Peek does not reorder; get promotes to MRU.
        assert_eq!(map.peek("a"), Some(&1));
        assert_eq!(map.peek_lru(), Some((&"a".to_owned(), &1)));
        assert_eq!(map.get("a"), Some(&1));
        assert_eq!(map.peek_lru(), Some((&"b".to_owned(), &2)));
        assert_invariants(&map);

        // Update existing key promotes it and returns previous value without allocating a new slot.
        let slots_before = map.nodes.len();
        assert_eq!(map.insert("b".to_owned(), 20), Some(2));
        assert_eq!(map.nodes.len(), slots_before);
        assert_eq!(map.peek_lru(), Some((&"c".to_owned(), &3)));
        assert_invariants(&map);

        // Remove middle, pop LRU, re-insert reuses freelist slots.
        assert_eq!(map.remove("a"), Some(1));
        assert_eq!(map.remove("missing"), None);
        assert_invariants(&map);
        assert_eq!(map.insert("d".to_owned(), 4), None);
        assert_eq!(map.nodes.len(), slots_before);
        assert_eq!(map.pop_lru(), Some(("c".to_owned(), 3)));
        assert_eq!(map.pop_lru(), Some(("b".to_owned(), 20)));
        assert_eq!(map.pop_lru(), Some(("d".to_owned(), 4)));
        assert!(map.is_empty());
        assert_invariants(&map);
    }
}

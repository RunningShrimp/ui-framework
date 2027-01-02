//! Byte-budgeted O(1) LRU cache (`SPEC-V4-03-R5`).
//!
//! Replaces unbounded font/image caches and full-pool blur texture wipes with
//! deterministic per-entry LRU eviction and zero-loop oversized-entry rejection.

use core::hash::{Hash, Hasher};
use std::collections::hash_map::DefaultHasher;
use std::sync::Arc;

/// Default byte budget for per-backend font caches (`32 MiB`).
pub const DEFAULT_FONT_CACHE_BUDGET_BYTES: usize = 32 * 1024 * 1024;

/// Default byte budget for CPU/GPU image blob caches (`32 MiB`).
pub const DEFAULT_IMAGE_CACHE_BUDGET_BYTES: usize = 32 * 1024 * 1024;

/// Default byte budget for Dual-Kawase intermediate mip texture pool (`64 MiB`).
pub const DEFAULT_BLUR_POOL_BUDGET_BYTES: usize = 64 * 1024 * 1024;

/// Nominal byte budget for `active_atlas_map` tracking (`128 B` × `2,048` = `256 KiB`).
pub const DEFAULT_ACTIVE_ATLAS_MAP_BUDGET_BYTES: usize = 256 * 1024;

/// Maximum standard entries retained in `active_atlas_map` under the byte budget.
pub const DEFAULT_ACTIVE_ATLAS_MAX_ENTRIES: usize = 2_048;

/// Conservative resident byte cost for one `GlyphAtlasKey` tracking entry.
#[inline]
#[cfg(any(feature = "vello-cpu", feature = "gpu"))]
pub(crate) fn glyph_atlas_entry_bytes(variations_len: usize) -> usize {
    128usize.saturating_add(variations_len.saturating_mul(2))
}

/// Compute conservative byte footprint for an RGBA8 2D texture without overflow panic.
#[inline]
#[must_use]
pub fn rgba8_texture_bytes(width: u32, height: u32) -> usize {
    let bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(4);
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// Content-keyed image cache key (`hash == 0` whenever `content_id != 0` to skip hashing).
#[cfg(any(feature = "vello-cpu", feature = "gpu"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ImageCacheKey {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) content_id: u64,
    pub(crate) hash: u64,
}

#[derive(Debug)]
struct LruNode<K, V> {
    key: Arc<K>,
    value: V,
    bytes: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

#[inline(never)]
fn lower_bound_hash(buckets: &[(u64, usize)], h: u64) -> usize {
    buckets.partition_point(|&(bh, _)| bh < h)
}

fn key_hash<K: Hash + ?Sized>(key: &K) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// Byte-budgeted O(1) LRU cache with safe oversized-entry rejection (`SPEC-V4-03-R5`).
#[derive(Debug)]
pub struct ByteBudgetLru<K, V> {
    buckets: Vec<(u64, usize)>,
    nodes: Vec<Option<LruNode<K, V>>>,
    free: Vec<usize>,
    head: Option<usize>, // LRU (oldest)
    tail: Option<usize>, // MRU (newest)
    bytes_used: usize,
    budget_bytes: usize,
}

impl<K: Eq + Hash, V> ByteBudgetLru<K, V> {
    /// Create an empty cache capped at `budget_bytes`.
    #[must_use]
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            buckets: Vec::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
            bytes_used: 0,
            budget_bytes,
        }
    }

    fn find_bucket_pos(&self, key: &K, h: u64) -> Option<(usize, usize)> {
        let mut pos = lower_bound_hash(&self.buckets, h);
        while let Some(&(bh, slot)) = self.buckets.get(pos) {
            if bh != h {
                break;
            }
            if self
                .nodes
                .get(slot)
                .and_then(Option::as_ref)
                .is_some_and(|n| &*n.key == key)
            {
                return Some((pos, slot));
            }
            pos += 1;
        }
        None
    }

    fn remove_bucket_slot(&mut self, h: u64, target_slot: usize) {
        let mut pos = lower_bound_hash(&self.buckets, h);
        while let Some(&(bh, slot)) = self.buckets.get(pos) {
            if bh != h {
                break;
            }
            if slot == target_slot {
                self.buckets.remove(pos);
                return;
            }
            pos += 1;
        }
    }

    /// Insert or replace `key` with resident cost `bytes`.
    /// Returns `false` (skipping caching cleanly with zero loop) if `budget_bytes == 0`
    /// or `bytes > budget_bytes`; any stale entry for `key` is removed first.
    pub fn insert_with_bytes(&mut self, key: K, value: V, bytes: usize) -> bool {
        if self.budget_bytes == 0 || bytes > self.budget_bytes {
            let _ = self.remove(&key);
            return false;
        }
        let h = key_hash(&key);
        if let Some((_, idx)) = self.find_bucket_pos(&key, h) {
            self.move_to_tail(idx);
            let old_bytes = match self.nodes.get_mut(idx).and_then(Option::as_mut) {
                Some(node) => {
                    let old = node.bytes;
                    node.bytes = 0;
                    old
                }
                None => 0,
            };
            self.bytes_used = self.bytes_used.saturating_sub(old_bytes);
            // Subtraction cannot underflow because `bytes <= self.budget_bytes` was proven above.
            let max_existing = self.budget_bytes.saturating_sub(bytes);
            while self.bytes_used > max_existing {
                if self.head == Some(idx) || !self.evict_head() {
                    break;
                }
            }
            if let Some(node) = self.nodes.get_mut(idx).and_then(Option::as_mut) {
                node.value = value;
                node.bytes = bytes;
                self.bytes_used = self.bytes_used.saturating_add(bytes);
                return true;
            }
            return false;
        }

        let max_existing = self.budget_bytes.saturating_sub(bytes);
        while self.bytes_used > max_existing {
            if !self.evict_head() {
                break;
            }
        }
        let key_arc = Arc::new(key);
        let node = LruNode {
            key: Arc::clone(&key_arc),
            value,
            bytes,
            prev: self.tail,
            next: None,
        };
        let idx = if let Some(slot) = self.free.pop() {
            if let Some(cell) = self.nodes.get_mut(slot) {
                *cell = Some(node);
            }
            slot
        } else {
            let slot = self.nodes.len();
            self.nodes.push(Some(node));
            slot
        };
        if let Some(old_tail) = self.tail {
            if let Some(tail_node) = self.nodes.get_mut(old_tail).and_then(Option::as_mut) {
                tail_node.next = Some(idx);
            }
        } else {
            self.head = Some(idx);
        }
        self.tail = Some(idx);
        let ins = lower_bound_hash(&self.buckets, h);
        self.buckets.insert(ins, (h, idx));
        self.bytes_used = self.bytes_used.saturating_add(bytes);
        true
    }

    /// Lookup `key` and promote it to MRU (`tail`) on hit.
    /// Elided borrow tied to `&mut self` (no explicit `<'a>` lifetime parameter).
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let h = key_hash(key);
        let (_, idx) = self.find_bucket_pos(key, h)?;
        self.move_to_tail(idx);
        self.nodes.get(idx)?.as_ref().map(|node| &node.value)
    }

    /// Non-mutating lookup without promoting recency.
    #[must_use]
    pub fn peek(&self, key: &K) -> Option<&V> {
        let h = key_hash(key);
        let (_, idx) = self.find_bucket_pos(key, h)?;
        self.nodes.get(idx)?.as_ref().map(|node| &node.value)
    }

    /// Remove `key` if present, releasing its slot to `free` and subtracting its bytes.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let h = key_hash(key);
        let (pos, idx) = self.find_bucket_pos(key, h)?;
        self.buckets.remove(pos);
        let node = self.nodes.get_mut(idx)?.take()?;
        self.unlink_neighbors(node.prev, node.next, idx);
        self.bytes_used = self.bytes_used.saturating_sub(node.bytes);
        self.free.push(idx);
        Some(node.value)
    }

    /// Drop all entries and reset `bytes_used` to `0`.
    pub fn clear(&mut self) {
        self.buckets.clear();
        self.nodes.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
        self.bytes_used = 0;
    }

    /// Total resident byte cost currently accounted in the cache.
    #[must_use]
    pub const fn bytes_used(&self) -> usize {
        self.bytes_used
    }

    /// Configured byte budget ceiling.
    #[must_use]
    pub const fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    /// Number of resident entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.buckets.len()
    }

    /// Whether the cache holds zero entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty()
    }

    /// Visit every cached key/value pair without returning a borrowed iterator.
    #[cfg(any(feature = "vello-cpu", feature = "gpu"))]
    pub(crate) fn for_each_entry(&self, mut f: impl FnMut(&K, &V)) {
        for node in self.nodes.iter().flatten() {
            f(&node.key, &node.value);
        }
    }

    fn evict_head(&mut self) -> bool {
        let Some(head_idx) = self.head else {
            return false;
        };
        let Some(node) = self.nodes.get_mut(head_idx).and_then(Option::take) else {
            self.head = None;
            self.tail = None;
            return false;
        };
        let h = key_hash(&*node.key);
        self.remove_bucket_slot(h, head_idx);
        self.bytes_used = self.bytes_used.saturating_sub(node.bytes);
        self.unlink_neighbors(node.prev, node.next, head_idx);
        self.free.push(head_idx);
        true
    }

    fn move_to_tail(&mut self, idx: usize) {
        if self.tail == Some(idx) {
            return;
        }
        let Some((prev, next)) = self
            .nodes
            .get(idx)
            .and_then(Option::as_ref)
            .map(|node| (node.prev, node.next))
        else {
            return;
        };
        self.unlink_neighbors(prev, next, idx);
        let old_tail = self.tail;
        if let Some(node) = self.nodes.get_mut(idx).and_then(Option::as_mut) {
            node.prev = old_tail;
            node.next = None;
        }
        if let Some(tail_idx) = old_tail {
            if let Some(tail_node) = self.nodes.get_mut(tail_idx).and_then(Option::as_mut) {
                tail_node.next = Some(idx);
            }
        } else {
            self.head = Some(idx);
        }
        self.tail = Some(idx);
    }

    fn unlink_neighbors(&mut self, prev: Option<usize>, next: Option<usize>, idx: usize) {
        match prev {
            Some(prev_idx) => {
                if let Some(prev_node) = self.nodes.get_mut(prev_idx).and_then(Option::as_mut) {
                    prev_node.next = next;
                }
            }
            None => {
                if self.head == Some(idx) {
                    self.head = next;
                }
            }
        }
        match next {
            Some(next_idx) => {
                if let Some(next_node) = self.nodes.get_mut(next_idx).and_then(Option::as_mut) {
                    next_node.prev = prev;
                }
            }
            None => {
                if self.tail == Some(idx) {
                    self.tail = prev;
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn byte_budget_lru_evicts_lru_and_handles_oversized_entry() {
        let mut cache = ByteBudgetLru::new(100);
        assert!(cache.insert_with_bytes(1u32, "one", 40));
        assert!(cache.insert_with_bytes(2u32, "two", 40));
        assert_eq!(cache.bytes_used(), 80);
        assert_eq!(cache.budget_bytes(), 100);

        // Promote key 1 to MRU; inserting key 3 (40 B) must evict key 2 (LRU).
        assert_eq!(cache.get(&1), Some(&"one"));
        assert!(cache.insert_with_bytes(3u32, "three", 40));
        assert_eq!(cache.peek(&2), None);
        assert_eq!(cache.peek(&1), Some(&"one"));
        assert_eq!(cache.peek(&3), Some(&"three"));
        assert_eq!(cache.bytes_used(), 80);

        // Oversized entry (> budget_bytes) returns cleanly with zero eviction.
        assert!(!cache.insert_with_bytes(99u32, "huge", 101));
        assert_eq!(cache.peek(&99), None);
        assert_eq!(cache.bytes_used(), 80);

        // Replacing an existing key with an oversized entry removes the stale entry.
        assert!(!cache.insert_with_bytes(1u32, "one-huge", 101));
        assert_eq!(cache.peek(&1), None);
        assert_eq!(cache.bytes_used(), 40);

        // Zero-budget cache rejects even zero-byte entries cleanly.
        let mut disabled = ByteBudgetLru::<u32, u32>::new(0);
        assert!(!disabled.insert_with_bytes(1, 1, 0));
        assert_eq!(disabled.bytes_used(), 0);
        assert!(disabled.is_empty());

        // In-place update increasing byte cost evicts older entries to stay within budget.
        assert!(cache.insert_with_bytes(4u32, "four", 40));
        assert_eq!(cache.bytes_used(), 80);
        assert!(cache.insert_with_bytes(4u32, "four-big", 70));
        assert_eq!(cache.peek(&3), None);
        assert_eq!(cache.peek(&4), Some(&"four-big"));
        assert_eq!(cache.bytes_used(), 70);

        // Overflow guard: extreme dimensions saturate to usize::MAX and skip caching.
        assert_eq!(rgba8_texture_bytes(u32::MAX, u32::MAX), usize::MAX);
        let mut pool = ByteBudgetLru::<(u32, u32, u32), ()>::new(DEFAULT_BLUR_POOL_BUDGET_BYTES);
        assert!(!pool.insert_with_bytes(
            (u32::MAX, u32::MAX, 0),
            (),
            rgba8_texture_bytes(u32::MAX, u32::MAX),
        ));
        assert_eq!(pool.bytes_used(), 0);
    }
}

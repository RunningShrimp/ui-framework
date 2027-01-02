//! L1 `ShapeCache` + L2 `LineBreakCache` 两级 O(1) 有界 LRU 文本缓存
//! ([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md),
//! [SPEC-03-R2.1](docs/sdd/SPEC-03-RENDER-TEXT-AND-DESIGN-SYSTEM.md))。

use core::hash::{Hash, Hasher};
use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::sync::Arc;

use crate::spec::TextCacheKey;

/// Maximum full `parley::Layout` objects retained in `ShapeCache` (`SPEC-V6-05-R1`).
/// All `MAX_SHAPE_CACHE_ENTRIES` lightweight `TextMeasurement` summaries remain cached.
const MAX_CACHED_LAYOUTS: usize = 128;

/// 一次文本度量的全部产物(owned `Copy`,守红线 4)。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextMeasurement {
    /// 折行后文本实际宽(不含挂尾空白)。
    pub width: f32,
    /// 折行后文本高(行高累加)。
    pub height: f32,
    /// 行数。
    pub line_count: u32,
    /// 最小内容宽:取尽所有软断行机会后的宽。
    pub min_content_width: f32,
    /// 最大内容宽:不做任何软断行的宽。
    pub max_content_width: f32,
    /// 首行基线 Y 偏移(逻辑像素;空文本为 `None`)。
    pub first_baseline: Option<f32>,
}

/// 共享的 Parley 布局句柄(避免 `ShapeCache` 命中深克隆,消除复杂嵌套类型)。
type SharedLayout = Arc<parley::Layout<[u8; 4]>>;

/// 单键缓存槽:L1 摘要 + L2 最近 2 组定宽折行。
#[derive(Clone, Debug)]
struct CacheEntry {
    /// 不限宽测量(`None` 请求);缺省 `None` 表示尚未计算。
    unconstrained: Option<TextMeasurement>,
    /// L2 环形 2 槽:`(约束宽, 测量)`。
    rows: [(f32, TextMeasurement); 2],
    /// `rows` 有效槽位数(0..=2)。
    filled: u8,
    /// L2 环形下一写入位。
    cursor: usize,
    /// 缓存的 Parley 布局及其对应宽度位模式(`None` = 不限宽),以 `Arc` 共享实现命中零克隆。
    layout: Option<(Option<u32>, SharedLayout)>,
}

/// 双向链表槽位节点(索引链表,零 `unsafe`)。
struct LruNode {
    key: Arc<TextCacheKey>,
    entry: CacheEntry,
    prev: Option<usize>,
    next: Option<usize>,
}

/// 缓存命中统计(可观测层)。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct CacheStats {
    /// L1(键级)命中次数。
    pub shape_hits: u64,
    /// L1 键未命中次数(不限宽测量)。
    pub shape_misses: u64,
    /// L2(定宽行级)命中次数。
    pub break_hits: u64,
    /// L2 行未中次数(该键下此宽度尚未折行过)。
    pub break_misses: u64,
}

/// 两级确定性 O(1) 有界 LRU 文本缓存。
///
/// L1 键 = [`TextCacheKey`](crate::spec::TextCacheKey)(持有完整文本与样式,
/// 全值相等,零 64-bit 裸哈希碰撞风险),L1 值 = 塑形摘要与不限宽测量;
/// L2 = 同键下最近 2 组定宽折行结果,直接化解 Taffy 多轮 Intrinsic 探测的
/// 重复回调(§4.4)。
///
#[inline(never)]
fn lower_bound_hash(buckets: &[(u64, usize)], h: u64) -> usize {
    buckets.partition_point(|&(bh, _)| bh < h)
}

fn text_key_hash(key: &TextCacheKey) -> u64 {
    let mut hasher = DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// 淘汰策略:排序哈希桶 + 槽位池双向链表(零 `HashMap` 单态化),
/// 容量上限恒 `>= 1`,精确全值相等校验杜绝哈希碰撞。
pub(crate) struct ShapeCache {
    buckets: Vec<(u64, usize)>,
    nodes: Vec<Option<LruNode>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
    capacity: usize,
    max_layouts: usize,
    layout_lru: VecDeque<usize>,
    stats: CacheStats,
}

impl ShapeCache {
    /// 以给定容量建缓存(生产面用 [`MAX_SHAPE_CACHE_ENTRIES`])。
    pub(crate) fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            buckets: Vec::new(),
            nodes: Vec::new(),
            free: Vec::new(),
            head: None,
            tail: None,
            capacity,
            max_layouts: capacity.min(MAX_CACHED_LAYOUTS),
            layout_lru: VecDeque::new(),
            stats: CacheStats::default(),
        }
    }

    fn find_slot(&self, key: &TextCacheKey, h: u64) -> Option<usize> {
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
                return Some(slot);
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

    /// 只读统计快照。
    pub(crate) const fn stats(&self) -> CacheStats {
        self.stats
    }

    /// 当前条目数(测试与可观测用)。
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.buckets.len()
    }

    /// 查询不限宽测量;命中则 O(1) 提位并计 L1 命中,未命中计塑形未中。
    pub(crate) fn unconstrained(&mut self, key: &TextCacheKey) -> Option<TextMeasurement> {
        let index = self.find_slot(key, text_key_hash(key));
        let found = index.and_then(|idx| {
            self.move_to_tail(idx);
            self.nodes.get(idx).and_then(Option::as_ref)
        });
        match found.and_then(|node| node.entry.unconstrained) {
            Some(m) => {
                self.stats.shape_hits += 1;
                Some(m)
            }
            None => {
                self.stats.shape_misses += 1;
                None
            }
        }
    }

    /// 查询定宽折行;命中则 O(1) 提位并计 L2 命中,行未中计 L2 未中(不计入 L1)。
    pub(crate) fn constrained(
        &mut self,
        key: &TextCacheKey,
        width: f32,
    ) -> Option<TextMeasurement> {
        let index = self.find_slot(key, text_key_hash(key));
        let hit = index.and_then(|idx| {
            self.move_to_tail(idx);
            let node = self.nodes.get(idx)?.as_ref()?;
            (0..usize::from(node.entry.filled))
                .map(|i| node.entry.rows[i])
                .find(|(w, _)| *w == width)
        });
        match hit {
            Some((_, m)) => {
                self.stats.break_hits += 1;
                Some(m)
            }
            None => {
                self.stats.break_misses += 1;
                None
            }
        }
    }

    /// 查询缓存的 Parley 布局(命中则 O(1) 提位并同步推进 `layout_lru`,返回 `Arc` 共享句柄,零深克隆)。
    pub(crate) fn layout(
        &mut self,
        key: &TextCacheKey,
        width: Option<f32>,
    ) -> Option<Arc<parley::Layout<[u8; 4]>>> {
        let width_bits = width.map(f32::to_bits);
        let idx = self.find_slot(key, text_key_hash(key))?;
        self.move_to_tail(idx);
        let layout = {
            let node = self.nodes.get(idx)?.as_ref()?;
            let (cached_width, layout) = node.entry.layout.as_ref()?;
            (*cached_width == width_bits).then(|| Arc::clone(layout))?
        };
        if self.layout_lru.back() != Some(&idx) {
            self.layout_lru.retain(|&slot| slot != idx);
            self.layout_lru.push_back(idx);
        }
        Some(layout)
    }

    fn set_node_layout(
        &mut self,
        idx: usize,
        width_bits: Option<u32>,
        layout: Arc<parley::Layout<[u8; 4]>>,
    ) {
        let Some(node) = self.nodes.get_mut(idx).and_then(Option::as_mut) else {
            return;
        };
        let was_present = node.entry.layout.is_some();
        node.entry.layout = Some((width_bits, layout));
        if was_present {
            self.layout_lru.retain(|&slot| slot != idx);
            self.layout_lru.push_back(idx);
            return;
        }
        self.layout_lru.push_back(idx);
        while self.layout_lru.len() > self.max_layouts {
            let Some(old_idx) = self.layout_lru.pop_front() else {
                break;
            };
            if let Some(old_node) = self.nodes.get_mut(old_idx).and_then(Option::as_mut) {
                old_node.entry.layout = None;
            }
        }
    }

    /// 缓存未截断的 Parley 布局(供测量/轮廓跨阶段复用,不扰动度量统计)。
    pub(crate) fn store_layout(
        &mut self,
        key: TextCacheKey,
        width: Option<f32>,
        layout: Arc<parley::Layout<[u8; 4]>>,
    ) {
        let idx = self.slot_for(key);
        self.set_node_layout(idx, width.map(f32::to_bits), layout);
    }

    /// 写入不限宽测量;键不存在则插入(容量满先 O(1) 淘汰最旧)。
    pub(crate) fn store_unconstrained(
        &mut self,
        key: TextCacheKey,
        m: TextMeasurement,
        layout: Option<Arc<parley::Layout<[u8; 4]>>>,
    ) {
        let idx = self.slot_for(key);
        if let Some(node) = self.nodes.get_mut(idx).and_then(Option::as_mut) {
            node.entry.unconstrained = Some(m);
        }
        if let Some(layout) = layout {
            self.set_node_layout(idx, None, layout);
        }
    }

    /// 写入定宽折行(环形 2 槽,最旧行被覆盖,§4.4 L2 语义)。
    pub(crate) fn store_constrained(
        &mut self,
        key: TextCacheKey,
        width: f32,
        m: TextMeasurement,
        layout: Option<Arc<parley::Layout<[u8; 4]>>>,
    ) {
        let idx = self.slot_for(key);
        let Some(node) = self.nodes.get_mut(idx).and_then(Option::as_mut) else {
            return;
        };
        let cursor = node.entry.cursor;
        node.entry.rows[cursor] = (width, m);
        node.entry.filled = node.entry.filled.min(2).max((cursor + 1) as u8);
        node.entry.cursor = (cursor + 1) % 2;
        if let Some(layout) = layout {
            self.set_node_layout(idx, Some(width.to_bits()), layout);
        }
    }

    /// 获取键对应槽位索引;不存在则创建(容量满先淘汰 `head` 即 LRU 键)。
    fn slot_for(&mut self, key: TextCacheKey) -> usize {
        let h = text_key_hash(&key);
        if let Some(idx) = self.find_slot(&key, h) {
            self.move_to_tail(idx);
            return idx;
        }
        while self.buckets.len() >= self.capacity {
            if !self.evict_head() {
                break;
            }
        }
        let key_arc = Arc::new(key);
        let node = LruNode {
            key: Arc::clone(&key_arc),
            entry: CacheEntry {
                unconstrained: None,
                rows: [(f32::NAN, TextMeasurement::EMPTY); 2],
                filled: 0,
                cursor: 0,
                layout: None,
            },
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
        idx
    }

    /// 将已有节点 O(1) 移至链表尾(`tail`,最近使用端)。
    fn move_to_tail(&mut self, idx: usize) {
        if self.tail == Some(idx) {
            return;
        }
        let (prev, next) = match self.nodes.get(idx).and_then(Option::as_ref) {
            Some(node) => (node.prev, node.next),
            None => return,
        };
        if let Some(p) = prev {
            if let Some(pn) = self.nodes.get_mut(p).and_then(Option::as_mut) {
                pn.next = next;
            }
        } else {
            self.head = next;
        }
        if let Some(n) = next
            && let Some(nn) = self.nodes.get_mut(n).and_then(Option::as_mut)
        {
            nn.prev = prev;
        }
        let old_tail = self.tail;
        if let Some(node) = self.nodes.get_mut(idx).and_then(Option::as_mut) {
            node.prev = old_tail;
            node.next = None;
        }
        if let Some(t) = old_tail {
            if let Some(tn) = self.nodes.get_mut(t).and_then(Option::as_mut) {
                tn.next = Some(idx);
            }
        } else {
            self.head = Some(idx);
        }
        self.tail = Some(idx);
    }

    /// 淘汰链表头(`head`,最久未用端)节点。
    fn evict_head(&mut self) -> bool {
        let Some(head_idx) = self.head else {
            return false;
        };
        let Some(removed) = self.nodes.get_mut(head_idx).and_then(Option::take) else {
            self.head = None;
            self.tail = None;
            return false;
        };
        self.head = removed.next;
        if let Some(new_head) = self.head {
            if let Some(hn) = self.nodes.get_mut(new_head).and_then(Option::as_mut) {
                hn.prev = None;
            }
        } else {
            self.tail = None;
        }
        if removed.entry.layout.is_some() {
            self.layout_lru.retain(|&slot| slot != head_idx);
        }
        self.remove_bucket_slot(text_key_hash(&removed.key), head_idx);
        self.free.push(head_idx);
        true
    }
}

impl TextMeasurement {
    /// 空文本测量:零宽零高零行,无基线。
    pub(crate) const EMPTY: Self = Self {
        width: 0.0,
        height: 0.0,
        line_count: 0,
        min_content_width: 0.0,
        max_content_width: 0.0,
        first_baseline: None,
    };
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::spec::{MAX_SHAPE_CACHE_ENTRIES, TextCacheKey, TextStyleSpec};

    use super::*;

    fn key(n: u64) -> TextCacheKey {
        let text = std::format!("t{n}");
        TextCacheKey::of(&text, &TextStyleSpec::body())
    }

    fn measurement(w: f32) -> TextMeasurement {
        TextMeasurement {
            width: w,
            height: 20.0,
            line_count: 1,
            min_content_width: 4.0,
            max_content_width: w,
            first_baseline: Some(15.0),
        }
    }

    #[test]
    fn cache_holds_at_most_capacity_entries() {
        let mut cache = ShapeCache::new(2);
        for n in 0..3 {
            cache.store_unconstrained(key(n), measurement(10.0 + n as f32), None);
        }
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn eviction_drops_least_recently_used_key() {
        let mut cache = ShapeCache::new(2);
        cache.store_unconstrained(key(0), measurement(1.0), None);
        cache.store_unconstrained(key(1), measurement(2.0), None);
        // 提位 key(0),使 key(1) 成为最旧。
        let _ = cache.unconstrained(&key(0));
        cache.store_unconstrained(key(2), measurement(3.0), None);
        assert!(cache.unconstrained(&key(0)).is_some(), "热键应存活");
        assert!(cache.unconstrained(&key(1)).is_none(), "最旧键应被淘汰");
        assert!(cache.unconstrained(&key(2)).is_some());
    }

    #[test]
    fn second_break_cache_row_overwrites_oldest_width() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let k = key(7);
        cache.store_constrained(k.clone(), 100.0, measurement(100.0), None);
        cache.store_constrained(k.clone(), 200.0, measurement(200.0), None);
        assert!(cache.constrained(&k, 100.0).is_some());
        assert!(cache.constrained(&k, 200.0).is_some());
        // 第三宽度覆盖最旧(100.0)。
        cache.store_constrained(k.clone(), 300.0, measurement(300.0), None);
        assert!(cache.constrained(&k, 100.0).is_none());
        assert!(cache.constrained(&k, 300.0).is_some());
    }

    #[test]
    fn stats_distinguish_hit_and_miss_layers() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let k = key(9);
        let _ = cache.unconstrained(&k); // miss
        cache.store_unconstrained(k.clone(), measurement(5.0), None);
        let _ = cache.unconstrained(&k); // L1 hit
        cache.store_constrained(k.clone(), 42.0, measurement(42.0), None);
        let _ = cache.constrained(&k, 42.0); // L2 hit
        let s = cache.stats();
        assert_eq!(
            s,
            CacheStats {
                shape_hits: 1,
                shape_misses: 1,
                break_hits: 1,
                break_misses: 0,
            }
        );
    }

    #[test]
    fn constrained_miss_counts_in_break_layer() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let k = key(11);
        let _ = cache.unconstrained(&k); // L1 miss
        cache.store_unconstrained(k.clone(), measurement(5.0), None);
        assert!(cache.constrained(&k, 7.0).is_none()); // L2 miss
        let after_miss = cache.stats();
        assert_eq!(after_miss.shape_misses, 1, "L2 未中不计入 L1");
        assert_eq!(after_miss.break_misses, 1);
        cache.store_constrained(k.clone(), 7.0, measurement(7.0), None);
        assert!(cache.constrained(&k, 7.0).is_some()); // L2 hit
        let s = cache.stats();
        assert_eq!(
            s,
            CacheStats {
                shape_hits: 0,
                shape_misses: 1,
                break_hits: 1,
                break_misses: 1,
            }
        );
    }

    // SPEC-03-R2.1:完整值相等键对不同文本/样式零碰撞。
    #[test]
    fn distinct_keys_never_collide_on_exact_equality() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let a = TextCacheKey::of("alpha", &TextStyleSpec::body());
        let b = TextCacheKey::of("alphb", &TextStyleSpec::body());
        let c = TextCacheKey::of(
            "alpha",
            &TextStyleSpec {
                weight: 700,
                ..TextStyleSpec::body()
            },
        );
        cache.store_unconstrained(a.clone(), measurement(10.0), None);
        cache.store_unconstrained(b.clone(), measurement(20.0), None);
        cache.store_unconstrained(c.clone(), measurement(30.0), None);
        assert_eq!(cache.unconstrained(&a).unwrap().width, 10.0);
        assert_eq!(cache.unconstrained(&b).unwrap().width, 20.0);
        assert_eq!(cache.unconstrained(&c).unwrap().width, 30.0);
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn shape_cache_bounds_retained_layouts_while_keeping_measurements() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let shared = Arc::new(parley::Layout::<[u8; 4]>::new());
        for n in 0..(MAX_CACHED_LAYOUTS as u64 + 32) {
            cache.store_unconstrained(
                key(n),
                measurement(10.0 + n as f32),
                Some(Arc::clone(&shared)),
            );
        }
        assert_eq!(cache.len(), MAX_CACHED_LAYOUTS + 32);
        assert_eq!(cache.layout_lru.len(), MAX_CACHED_LAYOUTS);
        assert!(cache.unconstrained(&key(0)).is_some());
        assert!(cache.layout(&key(0), None).is_none());
        assert!(
            cache
                .layout(&key(MAX_CACHED_LAYOUTS as u64 + 31), None)
                .is_some()
        );
    }

    #[test]
    fn shape_cache_layout_hit_promotes_lru_entry() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let shared = Arc::new(parley::Layout::<[u8; 4]>::new());
        for n in 0..(MAX_CACHED_LAYOUTS as u64) {
            cache.store_unconstrained(
                key(n),
                measurement(10.0 + n as f32),
                Some(Arc::clone(&shared)),
            );
        }
        // Read-hit entry 0 so entry 1 becomes the least-recently-used layout.
        assert!(cache.layout(&key(0), None).is_some());
        cache.store_unconstrained(
            key(MAX_CACHED_LAYOUTS as u64),
            measurement(99.0),
            Some(Arc::clone(&shared)),
        );
        assert_eq!(cache.layout_lru.len(), MAX_CACHED_LAYOUTS);
        assert!(
            cache.layout(&key(0), None).is_some(),
            "read-hit layout must survive eviction"
        );
        assert!(
            cache.layout(&key(1), None).is_none(),
            "cold layout must be evicted before hot layout"
        );
    }
}

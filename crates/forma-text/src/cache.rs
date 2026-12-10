//! L1 `ShapeCache` + L2 `LineBreakCache` 两级确定性文本缓存
//! ([core-engine §4.4](docs/architecture/core-engine-and-ergonomic-api.md))。

use std::collections::VecDeque;

use crate::spec::ShapeKey;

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
}

/// 单键缓存槽:L1 摘要 + L2 最近 2 组定宽折行。
#[derive(Clone, Copy, Debug)]
struct CacheEntry {
    /// 不限宽测量(`None` 请求);缺省 `None` 表示尚未计算。
    unconstrained: Option<TextMeasurement>,
    /// L2 环形 2 槽:`(约束宽, 测量)`。
    rows: [(f32, TextMeasurement); 2],
    /// `rows` 有效槽位数(0..=2)。
    filled: u8,
    /// L2 环形下一写入位。
    cursor: usize,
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

/// 两级确定性文本缓存。
///
/// L1 键 = [`ShapeKey`](crate::spec::ShapeKey)(文本+样式),L1 值 = 塑形
/// 摘要与不限宽测量;L2 = 同键下最近 2 组定宽折行结果,直接化解 Taffy
/// 多轮 Intrinsic 探测的重复回调(§4.4)。
///
/// 淘汰策略:容量上限 [`MAX_SHAPE_CACHE_ENTRIES`],满时淘汰最久未用键
/// (LRU,`VecDeque` 提位实现),不静默超限。
pub(crate) struct ShapeCache {
    entries: VecDeque<(ShapeKey, CacheEntry)>,
    capacity: usize,
    stats: CacheStats,
}

impl ShapeCache {
    /// 以给定容量建缓存(生产面用 [`MAX_SHAPE_CACHE_ENTRIES`])。
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: capacity.max(1),
            stats: CacheStats::default(),
        }
    }

    /// 只读统计快照。
    pub(crate) const fn stats(&self) -> CacheStats {
        self.stats
    }

    /// 当前条目数(测试与可观测用)。
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// 查询不限宽测量;命中则提位并计 L1 命中,未命中计塑形未中。
    pub(crate) fn unconstrained(&mut self, key: ShapeKey) -> Option<TextMeasurement> {
        let found = self.promote(key);
        match found.and_then(|e| e.1.unconstrained) {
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

    /// 查询定宽折行;命中则提位并计 L2 命中,行未中计 L2 未中(不计入 L1)。
    pub(crate) fn constrained(&mut self, key: ShapeKey, width: f32) -> Option<TextMeasurement> {
        let hit = self.promote(key).and_then(|slot| {
            (0..usize::from(slot.1.filled))
                .map(|i| slot.1.rows[i])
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

    /// 写入不限宽测量;键不存在则插入(容量满先淘汰最旧)。
    pub(crate) fn store_unconstrained(&mut self, key: ShapeKey, m: TextMeasurement) {
        if let Some(slot) = self.slot_for(key) {
            slot.1.unconstrained = Some(m);
        }
    }

    /// 写入定宽折行(环形 2 槽,最旧行被覆盖,§4.4 L2 语义)。
    pub(crate) fn store_constrained(&mut self, key: ShapeKey, width: f32, m: TextMeasurement) {
        let Some(slot) = self.slot_for(key) else {
            return;
        };
        let cursor = slot.1.cursor;
        slot.1.rows[cursor] = (width, m);
        slot.1.filled = slot.1.filled.min(2).max((slot.1.cursor + 1) as u8);
        slot.1.cursor = (slot.1.cursor + 1) % 2;
    }

    /// 命中即提位(LRU,不计统计);键不存在返回 `None`。
    fn promote(&mut self, key: ShapeKey) -> Option<&mut (ShapeKey, CacheEntry)> {
        let index = self.entries.iter().position(|(k, _)| *k == key)?;
        let entry = self.entries.remove(index);
        self.entries.push_back(entry?);
        self.entries.back_mut()
    }

    /// 取槽位,不存在则建(容量满先 pop_front);容量恒 ≥1 故返回恒 Some。
    fn slot_for(&mut self, key: ShapeKey) -> Option<&mut (ShapeKey, CacheEntry)> {
        let index = self.entries.iter().position(|(k, _)| *k == key);
        match index {
            Some(i) => {
                let entry = self.entries.remove(i);
                self.entries.push_back(entry?);
            }
            None => {
                while self.entries.len() >= self.capacity {
                    self.entries.pop_front();
                }
                self.entries.push_back((
                    key,
                    CacheEntry {
                        unconstrained: None,
                        rows: [(f32::NAN, TextMeasurement::EMPTY); 2],
                        filled: 0,
                        cursor: 0,
                    },
                ));
            }
        }
        self.entries.back_mut()
    }
}

impl TextMeasurement {
    /// 空文本测量:零宽零高零行。
    pub(crate) const EMPTY: Self = Self {
        width: 0.0,
        height: 0.0,
        line_count: 0,
        min_content_width: 0.0,
        max_content_width: 0.0,
    };
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::spec::{MAX_SHAPE_CACHE_ENTRIES, ShapeKey, TextStyleSpec};

    use super::*;

    fn key(n: u64) -> ShapeKey {
        // 用整数文本产生可区分键:直接以 bits 构造规格文本不可行,改以
        // 数字文本生成真键。
        let text = std::format!("t{n}");
        ShapeKey::of(&text, &TextStyleSpec::body())
    }

    fn measurement(w: f32) -> TextMeasurement {
        TextMeasurement {
            width: w,
            height: 20.0,
            line_count: 1,
            min_content_width: 4.0,
            max_content_width: w,
        }
    }

    #[test]
    fn cache_holds_at_most_capacity_entries() {
        let mut cache = ShapeCache::new(2);
        for n in 0..3 {
            cache.store_unconstrained(key(n), measurement(10.0 + n as f32));
        }
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn eviction_drops_least_recently_used_key() {
        let mut cache = ShapeCache::new(2);
        cache.store_unconstrained(key(0), measurement(1.0));
        cache.store_unconstrained(key(1), measurement(2.0));
        // 提位 key(0),使 key(1) 成为最旧。
        let _ = cache.unconstrained(key(0));
        cache.store_unconstrained(key(2), measurement(3.0));
        assert!(cache.unconstrained(key(0)).is_some(), "热键应存活");
        assert!(cache.unconstrained(key(1)).is_none(), "最旧键应被淘汰");
        assert!(cache.unconstrained(key(2)).is_some());
    }

    #[test]
    fn second_break_cache_row_overwrites_oldest_width() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let k = key(7);
        cache.store_constrained(k, 100.0, measurement(100.0));
        cache.store_constrained(k, 200.0, measurement(200.0));
        assert!(cache.constrained(k, 100.0).is_some());
        assert!(cache.constrained(k, 200.0).is_some());
        // 第三宽度覆盖最旧(100.0)。
        cache.store_constrained(k, 300.0, measurement(300.0));
        assert!(cache.constrained(k, 100.0).is_none());
        assert!(cache.constrained(k, 300.0).is_some());
    }

    #[test]
    fn stats_distinguish_hit_and_miss_layers() {
        let mut cache = ShapeCache::new(MAX_SHAPE_CACHE_ENTRIES);
        let k = key(9);
        let _ = cache.unconstrained(k); // miss
        cache.store_unconstrained(k, measurement(5.0));
        let _ = cache.unconstrained(k); // L1 hit
        cache.store_constrained(k, 42.0, measurement(42.0));
        let _ = cache.constrained(k, 42.0); // L2 hit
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
        let _ = cache.unconstrained(k); // L1 miss
        cache.store_unconstrained(k, measurement(5.0));
        assert!(cache.constrained(k, 7.0).is_none()); // L2 miss
        let after_miss = cache.stats();
        assert_eq!(after_miss.shape_misses, 1, "L2 未中不计入 L1");
        assert_eq!(after_miss.break_misses, 1);
        cache.store_constrained(k, 7.0, measurement(7.0));
        assert!(cache.constrained(k, 7.0).is_some()); // L2 hit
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
}

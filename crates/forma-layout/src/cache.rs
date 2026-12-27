//! 布局缓存表(core-engine §4.4):Taffy 结果原地写回,含未取整/取整双份与测量缓存。
//!
//! 真相源:§4.4「结果原地写回 LayoutCacheTable」;P7 之后渲染与命中投影均从
//! 取整结果(`final_layout`)读取。键为内核 `NodeId`(带代际),代际过期条目自然失配。

use core::cell::Cell;
use forma_kernel::{NodeId, NodeTable};
use taffy::{AvailableSpace, Cache, Layout, LayoutOutput, RunMode, Size};

/// 每节点 Taffy 测量缓存(`CacheTree` 语义的存储体)。
#[derive(Default)]
struct NodeMeasure {
    cache: Cache,
}

/// 布局结果缓存表:未取整布局、取整布局(对外消费)与测量缓存。
#[derive(Default)]
pub struct LayoutCacheTable {
    pub(crate) unrounded: NodeTable<Layout>,
    pub(crate) final_layout: NodeTable<Layout>,
    measure: NodeTable<NodeMeasure>,
    cache_hits: Cell<u64>,
    cache_misses: Cell<u64>,
}

impl LayoutCacheTable {
    /// 空表。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 取整后布局(渲染/几何索引的消费面,P7)。
    #[must_use]
    pub fn final_layout(&self, id: NodeId) -> Option<Layout> {
        self.final_layout.get(id).copied()
    }

    /// 未取整布局(动画插值、SSIM 对比等需要浮点真值的场合)。
    #[must_use]
    pub fn unrounded_layout(&self, id: NodeId) -> Option<Layout> {
        self.unrounded.get(id).copied()
    }

    /// 遍历全部节点的取整布局(零分配、无借用生命周期)。
    pub fn for_each_final_layout(&self, mut f: impl FnMut(NodeId, Layout)) {
        self.final_layout.for_each(|id, &layout| f(id, layout));
    }

    /// 当前缓存的布局节点数(诊断与卸载基线测试用)。
    #[must_use]
    pub fn len(&self) -> usize {
        self.final_layout.len()
    }

    /// 缓存是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.final_layout.is_empty()
    }

    /// 测量缓存条目数(卸载基线校验用)。
    #[must_use]
    pub fn measure_len(&self) -> usize {
        self.measure.len()
    }

    /// 未取整布局条目数(卸载基线校验用)。
    #[must_use]
    pub fn unrounded_len(&self) -> usize {
        self.unrounded.len()
    }

    /// 累计 Taffy 测量缓存命中次数。
    #[must_use]
    pub fn cache_hits(&self) -> u64 {
        self.cache_hits.get()
    }

    /// 累计 Taffy 测量缓存未命中次数。
    #[must_use]
    pub fn cache_misses(&self) -> u64 {
        self.cache_misses.get()
    }

    /// 重置缓存命中/未命中统计计数器。
    pub fn reset_stats(&mut self) {
        self.cache_hits.set(0);
        self.cache_misses.set(0);
    }

    /// 移除单个节点的全部布局与测量缓存条目(原子卸载用)。
    pub fn remove_node(&mut self, id: NodeId) {
        self.unrounded.remove(id);
        self.final_layout.remove(id);
        self.measure.remove(id);
    }

    /// 清空全部缓存(树结构性变更后调用;代际键本身已隔离旧条目)。
    pub fn clear(&mut self) {
        self.unrounded.clear();
        self.final_layout.clear();
        self.measure.clear();
    }

    pub(crate) fn measure_get(
        &self,
        id: NodeId,
        known_dimensions: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        run_mode: RunMode,
    ) -> Option<LayoutOutput> {
        let hit = self
            .measure
            .get(id)
            .and_then(|entry| entry.cache.get(known_dimensions, available_space, run_mode));
        if hit.is_some() {
            self.cache_hits.set(self.cache_hits.get().saturating_add(1));
        } else {
            self.cache_misses
                .set(self.cache_misses.get().saturating_add(1));
        }
        hit
    }

    pub(crate) fn measure_store(
        &mut self,
        id: NodeId,
        known_dimensions: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        run_mode: RunMode,
        output: LayoutOutput,
    ) {
        if let Some(entry) = self.measure.get_mut(id) {
            entry
                .cache
                .store(known_dimensions, available_space, run_mode, output);
        } else {
            let mut entry = NodeMeasure::default();
            entry
                .cache
                .store(known_dimensions, available_space, run_mode, output);
            self.measure.insert(id, entry);
        }
    }

    pub(crate) fn measure_clear(&mut self, id: NodeId) {
        self.measure.remove(id);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use taffy::LayoutOutput;

    #[test]
    fn layout_cache_table_rejects_stale_generation_handles() {
        let mut cache = LayoutCacheTable::new();
        let gen_0 = NodeId {
            index: 3,
            generation: 0,
        };
        let gen_1 = NodeId {
            index: 3,
            generation: 1,
        };
        let mut layout = Layout::new();
        layout.size = Size {
            width: 64.0,
            height: 32.0,
        };
        cache.final_layout.insert(gen_0, layout);
        cache.unrounded.insert(gen_0, layout);
        cache.measure_store(
            gen_0,
            Size::NONE,
            Size {
                width: AvailableSpace::Definite(100.0),
                height: AvailableSpace::Definite(100.0),
            },
            RunMode::PerformLayout,
            LayoutOutput::from_outer_size(layout.size),
        );

        assert!(cache.final_layout(gen_1).is_none());
        assert!(cache.unrounded_layout(gen_1).is_none());
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.unrounded_len(), 1);
        assert_eq!(cache.measure_len(), 1);

        cache.remove_node(gen_1);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.unrounded_len(), 1);
        assert_eq!(cache.measure_len(), 1);
        assert_eq!(cache.final_layout(gen_0).unwrap().size.width, 64.0);

        cache.remove_node(gen_0);
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.unrounded_len(), 0);
        assert_eq!(cache.measure_len(), 0);
        assert!(cache.final_layout(gen_0).is_none());
    }
}

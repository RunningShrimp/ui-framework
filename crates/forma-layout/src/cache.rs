//! 布局缓存表(core-engine §4.4):Taffy 结果原地写回,含未取整/取整双份与测量缓存。
//!
//! 真相源:§4.4「结果原地写回 LayoutCacheTable」;P7 之后渲染与 hit_test 均从
//! 取整结果(`final_layout`)读取。键为内核 `NodeId`(带代际),代际过期条目自然失配。

use forma_kernel::{FormaError, NodeArena, NodeId};
use std::collections::BTreeMap;
use taffy::{AvailableSpace, Cache, Layout, LayoutOutput, Point, RunMode, Size};

/// 每节点 Taffy 测量缓存(`CacheTree` 语义的存储体)。
#[derive(Default)]
struct NodeMeasure {
    cache: Cache,
}

/// 布局结果缓存表:未取整布局、取整布局(对外消费)与测量缓存。
#[derive(Default)]
pub struct LayoutCacheTable {
    pub(crate) unrounded: BTreeMap<NodeId, Layout>,
    pub(crate) final_layout: BTreeMap<NodeId, Layout>,
    measure: BTreeMap<NodeId, NodeMeasure>,
}

impl LayoutCacheTable {
    /// 空表。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 取整后布局(渲染/hit_test 的消费面,P7)。
    #[must_use]
    pub fn final_layout(&self, id: NodeId) -> Option<Layout> {
        self.final_layout.get(&id).copied()
    }

    /// 未取整布局(动画插值、SSIM 对比等需要浮点真值的场合)。
    #[must_use]
    pub fn unrounded_layout(&self, id: NodeId) -> Option<Layout> {
        self.unrounded.get(&id).copied()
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
        self.measure
            .get(&id)?
            .cache
            .get(known_dimensions, available_space, run_mode)
    }

    pub(crate) fn measure_store(
        &mut self,
        id: NodeId,
        known_dimensions: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        run_mode: RunMode,
        output: LayoutOutput,
    ) {
        self.measure.entry(id).or_default().cache.store(
            known_dimensions,
            available_space,
            run_mode,
            output,
        );
    }

    pub(crate) fn measure_clear(&mut self, id: NodeId) {
        self.measure.remove(&id);
    }
}

/// 布局矩形 hit 测试(§4.4 投影基元,forma-ax/HITL 消费)。
///
/// 沿取整布局递归;命中时取画序最后(文档序末尾=顶层)且最深者。
/// 点不在根矩形内返回 `None`;根无效透传内核错误。
pub fn hit_test(
    cache: &LayoutCacheTable,
    tree: &NodeArena,
    root: NodeId,
    point: Point<f32>,
) -> Result<Option<NodeId>, FormaError> {
    tree.flags(root)?;
    Ok(walk(cache, tree, root, point))
}

fn walk(
    cache: &LayoutCacheTable,
    tree: &NodeArena,
    node: NodeId,
    point: Point<f32>,
) -> Option<NodeId> {
    let layout = cache.final_layout(node)?;
    let (loc, size) = (layout.location, layout.size);
    let inside = point.x >= loc.x
        && point.y >= loc.y
        && point.x < loc.x + size.width
        && point.y < loc.y + size.height;
    if !inside {
        return None;
    }
    // 画序 = 文档序:后面的兄弟盖在上面,逆序先查。
    let mut children = tree.children(node).ok()?;
    children.reverse();
    children
        .into_iter()
        .find_map(|child| walk(cache, tree, child, point))
        .or(Some(node))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)] // 行为化测试允许断言式解包
    use super::*;
    use forma_kernel::InsertPos;
    use taffy::{Dimension, Display, LengthPercentageAuto, Position, Rect, Style};

    fn add_child(
        tree: &mut NodeArena,
        parent: NodeId,
        styles: &mut BTreeMap<NodeId, Style>,
        style: Style,
    ) -> NodeId {
        let id = tree.create_node();
        tree.insert_child(parent, id, InsertPos::Append).unwrap();
        styles.insert(id, style);
        id
    }

    fn sized(w: f32, h: f32) -> Style {
        Style {
            size: Size {
                width: Dimension::length(w),
                height: Dimension::length(h),
            },
            ..Style::default()
        }
    }

    fn pinned_at_origin(w: f32, h: f32) -> Style {
        Style {
            position: Position::Absolute,
            inset: Rect {
                left: LengthPercentageAuto::length(0.0),
                top: LengthPercentageAuto::length(0.0),
                ..Rect::auto()
            },
            ..sized(w, h)
        }
    }

    // 兄弟重叠时 hit_test 取文档序末尾(顶层);越界点返回 None。
    #[test]
    fn hit_test_returns_topmost_child() {
        let mut tree = NodeArena::new();
        let mut styles = BTreeMap::new();
        let root = tree.create_node();
        styles.insert(
            root,
            Style {
                display: Display::Flex,
                ..sized(100.0, 100.0)
            },
        );
        add_child(&mut tree, root, &mut styles, pinned_at_origin(100.0, 100.0));
        let second = add_child(&mut tree, root, &mut styles, pinned_at_origin(100.0, 100.0));

        let mut cache = LayoutCacheTable::new();
        crate::world::run_layout(
            &tree,
            root,
            Size {
                width: 100.0,
                height: 100.0,
            },
            &styles,
            &mut cache,
        )
        .unwrap();

        assert_eq!(
            hit_test(&cache, &tree, root, Point { x: 10.0, y: 10.0 }).unwrap(),
            Some(second)
        );
        assert_eq!(
            hit_test(&cache, &tree, root, Point { x: 150.0, y: 150.0 }).unwrap(),
            None
        );
    }
}

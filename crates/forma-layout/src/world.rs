//! 零拷贝布局适配器(core-engine §4.4 + 总纲 L77):为内核保留树直接实现 Taffy 树 Trait。
//!
//! 全程零中间树拷贝:遍历/风格/计算都直接打到 `NodeArena` + [`StyleTable`],
//! 结果经 `set_unrounded_layout`/`set_final_layout` 原地写回 [`LayoutCacheTable`]。
//! L-M1 叶子无文本测量(空测量闭包,样式驱动尺寸);L-M2 接 Parley。

use crate::cache::LayoutCacheTable;
use crate::leaf::LeafTextBridge;
use core::cell::Cell;
use forma_kernel::{FormaError, NodeArena, NodeId};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::vec::Vec;
use taffy::{
    AvailableSpace, CacheTree, CoreStyle, Display, Layout, LayoutBlockContainer,
    LayoutFlexboxContainer, LayoutGridContainer, LayoutInput, LayoutOutput, LayoutPartialTree,
    NodeId as TaffyNodeId, RoundTree, RunMode, Size, Style, TraversePartialTree, TraverseTree,
    compute_block_layout, compute_flexbox_layout, compute_grid_layout, compute_leaf_layout,
    compute_root_layout, round_layout,
};

/// 每节点布局风格表:内核 `NodeId` → Taffy `Style`。
/// `taffy::Style` 自身实现全部 Style Trait,getter 克隆返回即零包装开销。
pub type StyleTable = BTreeMap<NodeId, Style>;

/// 内核 `NodeId{index,generation}` → Taffy `NodeId(u64)`。
fn pack(id: NodeId) -> TaffyNodeId {
    TaffyNodeId::new(((u64::from(id.generation)) << 32) | u64::from(id.index))
}

/// Taffy `NodeId` → 内核 `NodeId`(双射反解)。
fn unpack(id: TaffyNodeId) -> NodeId {
    let raw = u64::from(id);
    NodeId {
        index: raw as u32,
        generation: (raw >> 32) as u32,
    }
}

/// 树 + 风格表 + 缓存表的三方借用合体,实现全部 Taffy 树 Trait。
pub(crate) struct LayoutWorld<'a, 'b> {
    tree: &'a NodeArena,
    styles: &'a StyleTable,
    cache: &'a mut LayoutCacheTable,
    /// 叶子文本桥(调度层注入,None = 全部叶子样式驱动,L-M1 路径)。
    leaf_bridge: Option<&'b mut dyn LeafTextBridge>,
    /// dirty 子树节点集(详设 §6):Prune 查询命中集合内节点时返回 None,
    /// 强制 Taffy 重算;None = 全树驱动(冷启动/测试)。
    dirty: Option<BTreeSet<NodeId>>,
    /// 遍历途中 `children()/child_count()` 报错即置位(Taffy Trait 方法无错误通道),
    /// `run_layout` 收口成 `Err(FormaError::StaleNode)`。
    broken: Cell<bool>,
}

impl LayoutWorld<'_, '_> {
    fn kernel_id(&self, id: TaffyNodeId) -> NodeId {
        unpack(id)
    }

    fn style_for(&self, id: NodeId) -> Style {
        // 树中节点缺风格 = 调用方契约缺口;落默认风格保持确定性(测试与冷启动路径)。
        self.styles.get(&id).cloned().unwrap_or_default()
    }
}

impl TraversePartialTree for LayoutWorld<'_, '_> {
    type ChildIter<'a>
        = std::vec::IntoIter<TaffyNodeId>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: TaffyNodeId) -> Self::ChildIter<'_> {
        match self.tree.children(self.kernel_id(parent_node_id)) {
            Ok(children) => children
                .into_iter()
                .map(pack)
                .collect::<Vec<_>>()
                .into_iter(),
            Err(_) => {
                self.broken.set(true);
                Vec::new().into_iter()
            }
        }
    }

    fn child_count(&self, parent_node_id: TaffyNodeId) -> usize {
        match self.tree.child_count(self.kernel_id(parent_node_id)) {
            Ok(count) => count as usize,
            Err(_) => {
                self.broken.set(true);
                0
            }
        }
    }

    fn get_child_id(&self, parent_node_id: TaffyNodeId, child_index: usize) -> TaffyNodeId {
        match self.tree.children(self.kernel_id(parent_node_id)) {
            Ok(children) => children
                .into_iter()
                .nth(child_index)
                .map(pack)
                .unwrap_or_else(|| {
                    self.broken.set(true);
                    TaffyNodeId::new(u64::MAX)
                }),
            Err(_) => {
                self.broken.set(true);
                TaffyNodeId::new(u64::MAX)
            }
        }
    }
}

impl LayoutPartialTree for LayoutWorld<'_, '_> {
    type CoreContainerStyle<'a>
        = Style
    where
        Self: 'a;

    type CustomIdent = <Style as CoreStyle>::CustomIdent;

    fn get_core_container_style(&self, node_id: TaffyNodeId) -> Self::CoreContainerStyle<'_> {
        self.style_for(self.kernel_id(node_id))
    }

    fn set_unrounded_layout(&mut self, node_id: TaffyNodeId, layout: &Layout) {
        self.cache
            .unrounded
            .insert(self.kernel_id(node_id), *layout);
    }

    fn compute_child_layout(&mut self, node_id: TaffyNodeId, inputs: LayoutInput) -> LayoutOutput {
        let kernel_id = self.kernel_id(node_id);
        let style = self.style_for(kernel_id);

        // Display::None:零布局,不递归(隐藏子树)。
        if style.display == Display::None {
            self.cache.unrounded.insert(kernel_id, Layout::new());
            return LayoutOutput::from_outer_size(Size::ZERO);
        }
        // 叶子:桥有文本载荷则文本驱动测量(L-M3);否则样式驱动(空测量,L-M1 路径)。
        // 闭包是 FnOnce:桥可 move 进去调 &mut measure,测完即弃。
        if self.tree.child_count(kernel_id).unwrap_or(0) == 0 {
            let query = self
                .leaf_bridge
                .as_deref_mut()
                .and_then(|bridge| bridge.leaf_text(kernel_id));
            if let (Some(query), Some(bridge)) = (query, self.leaf_bridge.as_deref_mut()) {
                return compute_leaf_layout(
                    inputs,
                    &style,
                    |_, _| 0.0,
                    |known, available| {
                        // MinContent 求最窄断行宽(row/flex 收缩的 flex base);
                        // 其余情形:确定宽优先,available 兜底父约束,否则自然测量(§4.4)。
                        let (w, h) = if known.width.is_none()
                            && matches!(available.width, AvailableSpace::MinContent)
                        {
                            bridge.measure_min_content(
                                &query.content,
                                query.font_size,
                                query.weight,
                            )
                        } else {
                            let width = known
                                .width
                                .or(match available.width {
                                    AvailableSpace::Definite(w) => Some(w),
                                    _ => None,
                                })
                                .filter(|w| *w > 0.0);
                            bridge.measure(&query.content, query.font_size, query.weight, width)
                        };
                        Size {
                            width: w,
                            height: h,
                        }
                    },
                );
            }
            return compute_leaf_layout(inputs, &style, |_, _| 0.0, |_, _| Size::ZERO);
        }
        // 容器:按 display 分派三种算法(§4.4)。
        match style.display {
            Display::Grid => compute_grid_layout(self, node_id, inputs),
            Display::Block => compute_block_layout(self, node_id, inputs),
            _ => compute_flexbox_layout(self, node_id, inputs),
        }
    }
}

impl TraverseTree for LayoutWorld<'_, '_> {}

impl LayoutFlexboxContainer for LayoutWorld<'_, '_> {
    type FlexboxContainerStyle<'a>
        = Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node_id: TaffyNodeId) -> Self::FlexboxContainerStyle<'_> {
        self.style_for(self.kernel_id(node_id))
    }

    fn get_flexbox_child_style(&self, child_node_id: TaffyNodeId) -> Self::FlexboxItemStyle<'_> {
        self.style_for(self.kernel_id(child_node_id))
    }
}

impl LayoutGridContainer for LayoutWorld<'_, '_> {
    type GridContainerStyle<'a>
        = Style
    where
        Self: 'a;
    type GridItemStyle<'a>
        = Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: TaffyNodeId) -> Self::GridContainerStyle<'_> {
        self.style_for(self.kernel_id(node_id))
    }

    fn get_grid_child_style(&self, child_node_id: TaffyNodeId) -> Self::GridItemStyle<'_> {
        self.style_for(self.kernel_id(child_node_id))
    }
}

impl LayoutBlockContainer for LayoutWorld<'_, '_> {
    type BlockContainerStyle<'a>
        = Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = Style
    where
        Self: 'a;

    fn get_block_container_style(&self, node_id: TaffyNodeId) -> Self::BlockContainerStyle<'_> {
        self.style_for(self.kernel_id(node_id))
    }

    fn get_block_child_style(&self, child_node_id: TaffyNodeId) -> Self::BlockItemStyle<'_> {
        self.style_for(self.kernel_id(child_node_id))
    }
}

impl CacheTree for LayoutWorld<'_, '_> {
    fn cache_get(
        &self,
        node_id: TaffyNodeId,
        known_dimensions: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        run_mode: RunMode,
    ) -> Option<LayoutOutput> {
        let kernel_id = self.kernel_id(node_id);
        // 详设 §6 dirty 子树裁剪:taffy compute_cached 对任意 RunMode 先查缓存,
        // 命中即整子树剪枝;dirty 集内节点一律拒绝,强制重算。集合外照常剪枝。
        if self.dirty.as_ref().is_some_and(|d| d.contains(&kernel_id)) {
            return None;
        }
        self.cache
            .measure_get(kernel_id, known_dimensions, available_space, run_mode)
    }

    fn cache_store(
        &mut self,
        node_id: TaffyNodeId,
        known_dimensions: Size<Option<f32>>,
        available_space: Size<AvailableSpace>,
        run_mode: RunMode,
        layout_output: LayoutOutput,
    ) {
        self.cache.measure_store(
            self.kernel_id(node_id),
            known_dimensions,
            available_space,
            run_mode,
            layout_output,
        );
    }

    fn cache_clear(&mut self, node_id: TaffyNodeId) {
        self.cache.measure_clear(self.kernel_id(node_id));
    }
}

impl RoundTree for LayoutWorld<'_, '_> {
    fn get_unrounded_layout(&self, node_id: TaffyNodeId) -> Layout {
        self.cache
            .unrounded_layout(self.kernel_id(node_id))
            .unwrap_or_default()
    }

    fn set_final_layout(&mut self, node_id: TaffyNodeId, layout: &Layout) {
        self.cache
            .final_layout
            .insert(self.kernel_id(node_id), *layout);
    }
}

/// 收集 roots 及其全部后代为 dirty 集(详设 §6)。
///
/// 迭代栈实现,沿用 `children()` 的 owned `Vec` 返回,不引入借用迭代器。
fn collect_subtrees(tree: &NodeArena, roots: &[NodeId]) -> BTreeSet<NodeId> {
    let mut set = BTreeSet::new();
    let mut stack = Vec::from(roots);
    while let Some(id) = stack.pop() {
        if !set.insert(id) {
            continue;
        }
        if let Ok(children) = tree.children(id) {
            stack.extend(children);
        }
    }
    set
}

/// 对根执行一次完整布局(§4.4):测量 + 子树递归 + 像素取整,结果写回 `cache`。
///
/// P3 卫生:本函数只读树与风格表,不触碰业务 Signal;驱动范围裁剪(dirty 子树)
/// 由调用方(内核 `FrameScheduler`)在 P3 相位承担,L-M1 全树运行。
pub fn run_layout(
    tree: &NodeArena,
    root: NodeId,
    viewport: Size<f32>,
    styles: &StyleTable,
    cache: &mut LayoutCacheTable,
) -> Result<(), FormaError> {
    run_layout_with_text(tree, root, viewport, styles, cache, None, None)
}

/// 同 [`run_layout`],另注入叶子文本桥(L-M3)与 dirty 子树裁剪(详设 §6):
/// `dirty_roots = Some(roots)` 时只重算 roots 后代子树,其余沿缓存剪枝;
/// `None` = 全树驱动(冷启动/测试)。
///
/// 桥由调度层组装注入(§4.4 L318 Trait 注入,layout/text 彼此零依赖)。
pub fn run_layout_with_text(
    tree: &NodeArena,
    root: NodeId,
    viewport: Size<f32>,
    styles: &StyleTable,
    cache: &mut LayoutCacheTable,
    leaf_bridge: Option<&mut dyn LeafTextBridge>,
    dirty_roots: Option<&[NodeId]>,
) -> Result<(), FormaError> {
    // 根有效性:未知/过期句柄直接透传内核错误。
    tree.flags(root)?;

    let dirty = dirty_roots.map(|roots| collect_subtrees(tree, roots));
    let mut world = LayoutWorld {
        tree,
        styles,
        cache,
        leaf_bridge,
        dirty,
        broken: Cell::new(false),
    };
    // 根入口必须是 compute_root_layout:它负责根的 padding/border 解析与
    // set_unrounded_layout 写回(compute_cached_layout 不做这两件事)。
    compute_root_layout(
        &mut world,
        pack(root),
        Size {
            width: AvailableSpace::Definite(viewport.width),
            height: AvailableSpace::Definite(viewport.height),
        },
    );
    round_layout(&mut world, pack(root));

    if world.broken.get() {
        return Err(FormaError::StaleNode);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)] // 行为化测试允许断言式解包
    use super::*;
    use forma_kernel::InsertPos;
    use taffy::{Dimension, FlexDirection};

    fn leaf(
        tree: &mut NodeArena,
        parent: NodeId,
        styles: &mut StyleTable,
        w: f32,
        h: f32,
    ) -> NodeId {
        let id = tree.create_node();
        tree.insert_child(parent, id, InsertPos::Append).unwrap();
        styles.insert(
            id,
            Style {
                size: Size {
                    width: Dimension::length(w),
                    height: Dimension::length(h),
                },
                ..Style::default()
            },
        );
        id
    }

    // §4.4 零拷贝通路冒烟:行向 flex 两个 50px 子节点,x 落在 0/50。
    #[test]
    fn flex_row_positions_children() {
        let mut tree = NodeArena::new();
        let mut styles = StyleTable::new();
        let root = tree.create_node();
        styles.insert(
            root,
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Row,
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(100.0),
                },
                ..Style::default()
            },
        );
        let a = leaf(&mut tree, root, &mut styles, 50.0, 50.0);
        let b = leaf(&mut tree, root, &mut styles, 50.0, 50.0);

        let mut cache = LayoutCacheTable::new();
        run_layout(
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

        assert_eq!(cache.final_layout(a).unwrap().location.x, 0.0);
        assert_eq!(cache.final_layout(b).unwrap().location.x, 50.0);
        assert_eq!(cache.final_layout(root).unwrap().size.width, 100.0);
    }

    // 未知根句柄透传内核错误(代际校验是内核 flags 的职责)。
    #[test]
    fn run_layout_rejects_unknown_root() {
        let tree = NodeArena::new();
        let ghost = NodeId {
            index: 9999,
            generation: 7,
        };
        let mut cache = LayoutCacheTable::new();
        assert!(
            run_layout(
                &tree,
                ghost,
                Size {
                    width: 100.0,
                    height: 100.0
                },
                &StyleTable::new(),
                &mut cache
            )
            .is_err()
        );
    }

    // L-M3:文本叶子经桥测量驱动尺寸,样式表不再需要显式 width/height。
    #[test]
    fn text_leaf_sizes_from_bridge_measurement() {
        let mut tree = NodeArena::new();
        let mut styles = StyleTable::new();
        let root = tree.create_node();
        styles.insert(
            root,
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..Style::default()
            },
        );
        let text_node = tree.create_node();
        tree.insert_child(root, text_node, InsertPos::Append)
            .unwrap();
        styles.insert(
            text_node,
            Style {
                // 关交叉轴 stretch,宽度才反映测量结果而非父宽拉伸。
                align_self: Some(taffy::AlignSelf::FlexStart),
                ..Style::default()
            },
        ); // 无显式尺寸,全靠文本

        let mut texts = std::collections::BTreeMap::new();
        texts.insert(text_node, "hello".to_string());
        let mut bridge = crate::leaf::MockBridge::new(texts);

        let mut cache = LayoutCacheTable::new();
        run_layout_with_text(
            &tree,
            root,
            Size {
                width: 200.0,
                height: 200.0,
            },
            &styles,
            &mut cache,
            Some(&mut bridge),
            None,
        )
        .unwrap();

        // MockBridge:5 字符 × 16 × 0.5 = 40 宽,16 × 1.4 = 22.4 高。
        let text_layout = cache.final_layout(text_node).unwrap();
        assert!((text_layout.size.width - 40.0).abs() < 0.01);
        assert!((text_layout.size.height - 22.0).abs() < 0.01); // 22.4 取整
        assert!(bridge.calls() >= 1, "桥测量至少被问询一次");
    }

    // 详设 §6:dirty_roots 限定的子树真重算(拦截生效,叶子回退空测量),
    // 集合外子树走缓存剪枝(布局保持上轮结果)。
    #[test]
    fn dirty_rerun_recomputes_dirty_subtree_and_prunes_rest() {
        let mut tree = NodeArena::new();
        let mut styles = StyleTable::new();
        let root = tree.create_node();
        styles.insert(
            root,
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..Style::default()
            },
        );
        let a = leaf(&mut tree, root, &mut styles, 50.0, 50.0);
        let b = tree.create_node();
        tree.insert_child(root, b, InsertPos::Append).unwrap();
        styles.insert(
            b,
            Style {
                align_self: Some(taffy::AlignSelf::FlexStart),
                ..Style::default()
            },
        );

        let mut texts = std::collections::BTreeMap::new();
        texts.insert(b, "hello".to_string());
        let mut bridge = crate::leaf::MockBridge::new(texts);

        let mut cache = LayoutCacheTable::new();
        let viewport = Size {
            width: 200.0,
            height: 200.0,
        };
        run_layout_with_text(
            &tree,
            root,
            viewport,
            &styles,
            &mut cache,
            Some(&mut bridge),
            None,
        )
        .unwrap();
        assert!((cache.final_layout(b).unwrap().size.width - 40.0).abs() < 0.01);

        // 第二轮:桥缺位 + dirty_roots=[b]。b 在集合内 → cache_get 拒绝 →
        // 空测量重算(回退样式驱动,Style::default 无尺寸 → 0);a 在集合外 →
        // 缓存剪枝,保持 50×50。
        run_layout_with_text(&tree, root, viewport, &styles, &mut cache, None, Some(&[b])).unwrap();
        assert!(
            cache.final_layout(b).unwrap().size.width < 1.0,
            "b 被强制重算,回退空测量"
        );
        assert!(
            (cache.final_layout(a).unwrap().size.width - 50.0).abs() < 0.01,
            "a 被剪枝,保持上轮布局"
        );
    }

    // 详设 §6:collect_subtrees 去重收 roots 与全部后代,不含集合外节点。
    #[test]
    fn collect_subtrees_gathers_roots_and_descendants_deduped() {
        let mut tree = NodeArena::new();
        let root = tree.create_node();
        let mid = tree.create_node();
        let tip = tree.create_node();
        let stray = tree.create_node();
        tree.insert_child(root, mid, InsertPos::Append).unwrap();
        tree.insert_child(mid, tip, InsertPos::Append).unwrap();

        let set = collect_subtrees(&tree, &[mid, mid, tip]);
        assert!(set.contains(&mid) && set.contains(&tip));
        assert_eq!(set.len(), 2, "重复 root 去重");
        assert!(!set.contains(&root) && !set.contains(&stray));
    }

    // L-M3:桥缺位(普通 run_layout)或非文本叶子时,维持 L-M1 样式驱动路径。
    #[test]
    fn leaf_without_bridge_keeps_style_driven_size() {
        let mut tree = NodeArena::new();
        let mut styles = StyleTable::new();
        let root = tree.create_node();
        styles.insert(
            root,
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::auto(),
                },
                ..Style::default()
            },
        );
        let boxed = tree.create_node();
        tree.insert_child(root, boxed, InsertPos::Append).unwrap();
        let mut texts = std::collections::BTreeMap::new();
        texts.insert(boxed, "hello".to_string());
        styles.insert(
            boxed,
            Style {
                size: Size {
                    width: Dimension::length(80.0),
                    height: Dimension::length(30.0),
                },
                ..Style::default()
            },
        );

        let mut cache = LayoutCacheTable::new();
        run_layout(
            &tree,
            root,
            Size {
                width: 200.0,
                height: 200.0,
            },
            &styles,
            &mut cache,
        )
        .unwrap();

        let layout = cache.final_layout(boxed).unwrap();
        assert!((layout.size.width - 80.0).abs() < 0.01);
        assert!((layout.size.height - 30.0).abs() < 0.01);
    }
}

//! 零拷贝布局适配器(core-engine §4.4 + 总纲 L77):为内核保留树直接实现 Taffy 树 Trait。
//!
//! 全程零中间树拷贝:遍历/风格/计算都直接打到 `NodeArena` + [`StyleTable`],
//! 结果经 `set_unrounded_layout`/`set_final_layout` 原地写回 [`LayoutCacheTable`]。
//! L-M1 叶子无文本测量(空测量闭包,样式驱动尺寸);L-M2 接 Parley。

use crate::cache::LayoutCacheTable;
use crate::leaf::LeafTextBridge;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use forma_kernel::{FormaError, NodeArena, NodeId, NodeTable};
use taffy::{
    AvailableSpace, CacheTree, CoreStyle, Display, Layout, LayoutBlockContainer,
    LayoutFlexboxContainer, LayoutGridContainer, LayoutInput, LayoutOutput, LayoutPartialTree,
    NodeId as TaffyNodeId, RoundTree, RunMode, Size, Style, TraversePartialTree, TraverseTree,
    compute_block_layout, compute_cached_layout, compute_flexbox_layout, compute_grid_layout,
    compute_leaf_layout, compute_root_layout, round_layout,
};

/// 水平布局书写方向（`SPEC-V4-04-R4`）。
///
/// 注意：与 `forma_runtime::LayoutDirection::{Row, Column}`（Flex 主轴方向线协议枚举）正交；
/// 同域导入两个 crate 时须显式限定 `forma_layout::LayoutDirection`。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum LayoutDirection {
    /// 从左到右（默认；`padding.left`/`margin.left`/`border.left`/`inset.left` 为起始侧）。
    #[default]
    Ltr,
    /// 从右到左（`left` 字段视作逻辑 `start`，`right` 字段视作逻辑 `end`，结果沿父容器宽镜像）。
    Rtl,
}

/// 每节点布局风格表:内核 `NodeId` → Taffy `Style`。
pub type StyleTable = NodeTable<Style>;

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

/// Fixed-size LRU cache capacity for sibling cursor traversal on nested containers.
const CHILD_CURSOR_CAP: usize = 16;

/// 树 + 风格表 + 缓存表的三方借用合体,实现全部 Taffy 树 Trait。
pub(crate) struct LayoutWorld<'a, 'b> {
    tree: &'a NodeArena,
    styles: &'a StyleTable,
    style_overrides: Option<&'a StyleTable>,
    default_style: Style,
    cache: &'a mut LayoutCacheTable,
    /// 叶子文本桥(调度层注入,None = 全部叶子样式驱动,L-M1 路径)。
    leaf_bridge: Option<&'b mut dyn LeafTextBridge>,
    /// 仅在 RTL 模式下记录本轮写入 `unrounded` 的节点集,避免脏重排二次镜像干净后代。
    track_written: bool,
    written_unrounded: RefCell<Vec<NodeId>>,
    /// 多槽 LRU 兄弟链游标缓存:嵌套容器交替调用 `get_child_id` 时避免 O(N^2) 回扫且零堆分配。
    child_cursor: RefCell<[Option<(NodeId, usize, NodeId)>; CHILD_CURSOR_CAP]>,
    /// 遍历途中 `first_child()/next_sibling()/child_count()` 报错即置位(Taffy Trait 方法无错误通道),
    /// `run_layout` 收口成 `Err(FormaError::StaleNode)`。
    broken: Cell<bool>,
}

/// 零分配兄弟链迭代器:直接沿 `NodeArena` 的 `first_child`/`next_sibling` 遍历。
pub(crate) struct ChildIter<'a> {
    tree: &'a NodeArena,
    next: Option<NodeId>,
    broken: &'a Cell<bool>,
}

impl Iterator for ChildIter<'_> {
    type Item = TaffyNodeId;

    fn next(&mut self) -> Option<Self::Item> {
        let cur = self.next?;
        self.next = match self.tree.next_sibling(cur) {
            Ok(next) => next,
            Err(_) => {
                self.broken.set(true);
                None
            }
        };
        Some(pack(cur))
    }
}

impl LayoutWorld<'_, '_> {
    fn kernel_id(&self, id: TaffyNodeId) -> NodeId {
        unpack(id)
    }

    fn style_ref(&self, id: NodeId) -> &Style {
        // 树中节点缺风格 = 调用方契约缺口;优先查阅稀疏覆盖表,零克隆回退默认风格引用。
        self.style_overrides
            .and_then(|ov| ov.get(id))
            .or_else(|| self.styles.get(id))
            .unwrap_or(&self.default_style)
    }

    fn child_id_at(&self, parent: NodeId, index: usize) -> Option<NodeId> {
        let mut slots = self.child_cursor.borrow_mut();
        let hit_pos = slots
            .iter()
            .position(|entry| matches!(entry, Some((p, _, _)) if *p == parent));
        let (mut cur_idx, mut cur) = match hit_pos.and_then(|i| slots[i]) {
            Some((_, cached_idx, cached_node)) if cached_idx <= index => (cached_idx, cached_node),
            _ => (0, self.tree.first_child(parent).ok()??),
        };
        while cur_idx < index {
            cur = self.tree.next_sibling(cur).ok()??;
            cur_idx += 1;
        }
        let move_from = hit_pos.unwrap_or(CHILD_CURSOR_CAP - 1);
        slots[..=move_from].rotate_right(1);
        slots[0] = Some((parent, cur_idx, cur));
        Some(cur)
    }

    /// 计算以 `root` 为根的布局并按 `scale_factor` 对齐至物理像素网格(`SPEC-V3-01-R6`, LTR)。
    #[cfg(test)]
    pub fn compute_with_scale(
        &mut self,
        root: NodeId,
        available_w: f32,
        available_h: f32,
        scale_factor: f32,
    ) -> Result<(), FormaError> {
        self.compute_with_scale_and_direction(
            root,
            available_w,
            available_h,
            scale_factor,
            LayoutDirection::Ltr,
        )
    }

    /// 计算以 `root` 为根的布局并按 `scale_factor` 对齐至物理像素网格(`SPEC-V3-01-R6`)。
    ///
    /// 非法/非正/非有限的 `scale_factor` 安全归一化为 `1.0`,避免产生 `NaN` 或除零。
    pub fn compute_with_scale_and_direction(
        &mut self,
        root: NodeId,
        available_w: f32,
        available_h: f32,
        scale_factor: f32,
        direction: LayoutDirection,
    ) -> Result<(), FormaError> {
        self.tree.flags(root)?;
        self.broken.set(false);
        self.written_unrounded.borrow_mut().clear();
        // 根入口必须是 compute_root_layout:它负责根的 padding/border 解析与
        // set_unrounded_layout 写回(compute_cached_layout 不做这两件事)。
        compute_root_layout(
            self,
            pack(root),
            Size {
                width: sanitize_available(available_w),
                height: sanitize_available(available_h),
            },
        );
        if direction == LayoutDirection::Rtl {
            self.mirror_written_rtl(root);
        }
        let scale = if scale_factor > 0.0 && scale_factor.is_finite() {
            scale_factor
        } else {
            1.0
        };
        if scale != 1.0 {
            round_layout_scaled(self, root, scale);
        } else {
            round_layout(self, pack(root));
        }

        if self.broken.get() {
            return Err(FormaError::StaleNode);
        }
        Ok(())
    }

    /// 仅对本轮新写入 `unrounded` 的节点执行单遍水平镜像与逻辑边距互换。
    fn mirror_written_rtl(&mut self, root: NodeId) {
        let written: Vec<NodeId> = self.written_unrounded.borrow().clone();
        for node in written {
            if self.style_ref(node).display == Display::None {
                continue;
            }
            let Some(mut layout) = self.cache.unrounded.get(node).copied() else {
                continue;
            };
            core::mem::swap(&mut layout.padding.left, &mut layout.padding.right);
            core::mem::swap(&mut layout.border.left, &mut layout.border.right);
            core::mem::swap(&mut layout.margin.left, &mut layout.margin.right);
            if node != root {
                let parent = match self.tree.parent(node) {
                    Ok(p) => p,
                    Err(_) => {
                        self.broken.set(true);
                        None
                    }
                };
                if let Some(parent) = parent
                    && let Some(parent_w) = self.cache.unrounded.get(parent).map(|p| p.size.width)
                    && parent_w.is_finite()
                    && layout.location.x.is_finite()
                    && layout.size.width.is_finite()
                {
                    layout.location.x = parent_w - layout.location.x - layout.size.width;
                }
            }
            self.cache.unrounded.insert(node, layout);
        }
    }
}

impl TraversePartialTree for LayoutWorld<'_, '_> {
    type ChildIter<'a>
        = ChildIter<'a>
    where
        Self: 'a;

    fn child_ids(&self, parent_node_id: TaffyNodeId) -> Self::ChildIter<'_> {
        let next = match self.tree.first_child(self.kernel_id(parent_node_id)) {
            Ok(first) => first,
            Err(_) => {
                self.broken.set(true);
                None
            }
        };
        ChildIter {
            tree: self.tree,
            next,
            broken: &self.broken,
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
        let parent = self.kernel_id(parent_node_id);
        match self.child_id_at(parent, child_index) {
            Some(child) => pack(child),
            None => {
                self.broken.set(true);
                TaffyNodeId::new(u64::MAX)
            }
        }
    }
}

impl LayoutPartialTree for LayoutWorld<'_, '_> {
    type CoreContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;

    type CustomIdent = <Style as CoreStyle>::CustomIdent;

    fn get_core_container_style(&self, node_id: TaffyNodeId) -> Self::CoreContainerStyle<'_> {
        self.style_ref(self.kernel_id(node_id))
    }

    fn set_unrounded_layout(&mut self, node_id: TaffyNodeId, layout: &Layout) {
        let kernel_id = self.kernel_id(node_id);
        if self.track_written {
            let mut w = self.written_unrounded.borrow_mut();
            if !w.contains(&kernel_id) {
                w.push(kernel_id);
            }
        }
        self.cache.unrounded.insert(kernel_id, *layout);
    }

    fn compute_child_layout(&mut self, node_id: TaffyNodeId, inputs: LayoutInput) -> LayoutOutput {
        // 真正走 Taffy CacheTree 缓存(SPEC-02-R2.4):未命中时才执行子树计算。
        compute_cached_layout(self, node_id, inputs, |world, node_id, inputs| {
            let kernel_id = world.kernel_id(node_id);
            let display = world.style_ref(kernel_id).display;

            // Display::None:零布局,不递归(隐藏子树),并递归清零后代旧缓存。
            if display == Display::None {
                zero_subtree_layouts(world.tree, world.cache, kernel_id);
                return LayoutOutput::from_outer_size(Size::ZERO);
            }
            // 叶子:桥有文本载荷则文本驱动测量(L-M3);否则样式驱动(空测量,L-M1 路径)。
            if world.tree.child_count(kernel_id).unwrap_or(0) == 0 {
                let style = world
                    .style_overrides
                    .and_then(|ov| ov.get(kernel_id))
                    .or_else(|| world.styles.get(kernel_id))
                    .unwrap_or(&world.default_style);
                let query = world
                    .leaf_bridge
                    .as_deref_mut()
                    .and_then(|bridge| bridge.leaf_text(kernel_id));
                if let (Some(query), Some(bridge)) = (query, world.leaf_bridge.as_deref_mut()) {
                    let mut used_width = None;
                    let mut out = compute_leaf_layout(
                        inputs,
                        style,
                        |_, _| 0.0,
                        |known, available| {
                            // MinContent 求最窄断行宽(row/flex 收缩的 flex base);
                            // 其余情形:确定宽优先,available 兜底父约束,否则自然测量(§4.4)。
                            let (w, h) = if known.width.is_none()
                                && matches!(available.width, AvailableSpace::MinContent)
                            {
                                used_width = None;
                                bridge.measure_min_content(&query)
                            } else {
                                let width = known
                                    .width
                                    .or(match available.width {
                                        AvailableSpace::Definite(w) => Some(w),
                                        _ => None,
                                    })
                                    .filter(|w| w.is_finite() && *w > 0.0);
                                used_width = width;
                                bridge.measure(&query, width)
                            };
                            Size {
                                width: sanitize_dim(w),
                                height: sanitize_dim(h),
                            }
                        },
                    );
                    if let Some(baseline_y) = bridge
                        .measure_baseline(&query, used_width)
                        .filter(|b| b.is_finite() && *b >= 0.0)
                    {
                        out.first_baselines.y = Some(baseline_y);
                    }
                    return out;
                }
                return compute_leaf_layout(inputs, style, |_, _| 0.0, |_, _| Size::ZERO);
            }
            // 容器:按 display 分派三种算法(§4.4)。
            match display {
                Display::Grid => compute_grid_layout(world, node_id, inputs),
                Display::Block => compute_block_layout(world, node_id, inputs),
                _ => compute_flexbox_layout(world, node_id, inputs),
            }
        })
    }
}

impl TraverseTree for LayoutWorld<'_, '_> {}

impl LayoutFlexboxContainer for LayoutWorld<'_, '_> {
    type FlexboxContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type FlexboxItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_flexbox_container_style(&self, node_id: TaffyNodeId) -> Self::FlexboxContainerStyle<'_> {
        self.style_ref(self.kernel_id(node_id))
    }

    fn get_flexbox_child_style(&self, child_node_id: TaffyNodeId) -> Self::FlexboxItemStyle<'_> {
        self.style_ref(self.kernel_id(child_node_id))
    }
}

impl LayoutGridContainer for LayoutWorld<'_, '_> {
    type GridContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type GridItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_grid_container_style(&self, node_id: TaffyNodeId) -> Self::GridContainerStyle<'_> {
        self.style_ref(self.kernel_id(node_id))
    }

    fn get_grid_child_style(&self, child_node_id: TaffyNodeId) -> Self::GridItemStyle<'_> {
        self.style_ref(self.kernel_id(child_node_id))
    }
}

impl LayoutBlockContainer for LayoutWorld<'_, '_> {
    type BlockContainerStyle<'a>
        = &'a Style
    where
        Self: 'a;
    type BlockItemStyle<'a>
        = &'a Style
    where
        Self: 'a;

    fn get_block_container_style(&self, node_id: TaffyNodeId) -> Self::BlockContainerStyle<'_> {
        self.style_ref(self.kernel_id(node_id))
    }

    fn get_block_child_style(&self, child_node_id: TaffyNodeId) -> Self::BlockItemStyle<'_> {
        self.style_ref(self.kernel_id(child_node_id))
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
        // 跨帧 dirty 子树已在 `run_layout_with_text` 入口调用 `measure_clear` 清空;
        // 此处直接查询缓存,使本轮新 `cache_store` 的结果可被同轮父容器复用,避免 O(2^depth)。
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
            .unrounded
            .get(self.kernel_id(node_id))
            .copied()
            .unwrap_or_default()
    }

    fn set_final_layout(&mut self, node_id: TaffyNodeId, layout: &Layout) {
        self.cache
            .final_layout
            .insert(self.kernel_id(node_id), *layout);
    }
}

/// 收集 `roots` 及其全部后代与祖先链作为 dirty 集(SPEC-02-R2.4)。
///
/// 向上传播确保修改单个叶子时其祖先容器重新测量,同时不污染未受影响的兄弟子树。
/// 迭代栈实现,避免深树栈溢出。
fn collect_dirty_nodes(tree: &NodeArena, roots: &[NodeId]) -> Vec<NodeId> {
    let mut set: Vec<NodeId> = Vec::new();
    let mut insert = |id: NodeId| -> bool {
        let key = ((u64::from(id.index)) << 32) | u64::from(id.generation);
        match set.binary_search_by_key(&key, |n| {
            ((u64::from(n.index)) << 32) | u64::from(n.generation)
        }) {
            Ok(_) => false,
            Err(idx) => {
                set.insert(idx, id);
                true
            }
        }
    };
    let mut stack = Vec::from(roots);
    while let Some(id) = stack.pop() {
        if !insert(id) {
            continue;
        }
        let mut child = tree.first_child(id).ok().flatten();
        while let Some(c) = child {
            stack.push(c);
            child = tree.next_sibling(c).ok().flatten();
        }
    }
    // 向上传播至祖先链(含根):叶子尺寸变更可能影响祖先。
    for &root in roots {
        let mut cursor = tree.parent(root).ok().flatten();
        while let Some(ancestor) = cursor {
            if !insert(ancestor) {
                break;
            }
            cursor = tree.parent(ancestor).ok().flatten();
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

#[inline]
fn round_f32(value: f32) -> f32 {
    #[cfg(feature = "std")]
    {
        value.round()
    }
    #[cfg(not(feature = "std"))]
    {
        // 与 Taffy no_std round() 口径保持一致,确保 --no-default-features 可编译。
        let f = if value == 0.0 { 0.0 } else { value % 1.0 };
        if f.is_nan() || f == 0.0 {
            value
        } else if value > 0.0 {
            if f < 0.5 { value - f } else { value - f + 1.0 }
        } else if -f < 0.5 {
            value - f
        } else {
            value - f - 1.0
        }
    }
}

#[inline]
fn sanitize_available(v: f32) -> AvailableSpace {
    if v.is_finite() {
        AvailableSpace::Definite(v.max(0.0))
    } else if v.is_infinite() && v > 0.0 {
        AvailableSpace::MaxContent
    } else {
        AvailableSpace::Definite(0.0)
    }
}

#[inline]
fn sanitize_dim(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

fn zero_subtree_layouts(tree: &NodeArena, cache: &mut LayoutCacheTable, root: NodeId) {
    let zero = Layout::new();
    let mut stack = alloc::vec![root];
    while let Some(id) = stack.pop() {
        cache.unrounded.insert(id, zero);
        cache.final_layout.insert(id, zero);
        cache.measure_clear(id);
        let mut child = tree.first_child(id).ok().flatten();
        while let Some(c) = child {
            stack.push(c);
            child = tree.next_sibling(c).ok().flatten();
        }
    }
}

/// 按物理像素网格(`1.0 / scale_factor` dp)执行累计坐标取整。
///
/// 直接读取 `unrounded` 而非覆盖已取整结果,避免非整数 DPR 下的二次取整误差;
/// 使用显式栈避免深树栈溢出。
fn round_layout_scaled(world: &mut LayoutWorld<'_, '_>, root: NodeId, scale_factor: f32) {
    let snap = |v: f32| round_f32(v * scale_factor) / scale_factor;
    let diff = |hi: f32, lo: f32| {
        (round_f32(hi * scale_factor) - round_f32(lo * scale_factor)) / scale_factor
    };
    let mut stack = alloc::vec![(root, 0.0_f32, 0.0_f32)];
    while let Some((node_id, parent_x, parent_y)) = stack.pop() {
        let unrounded = world
            .cache
            .unrounded
            .get(node_id)
            .copied()
            .unwrap_or_default();
        let mut layout = unrounded;
        let cumulative_x = parent_x + unrounded.location.x;
        let cumulative_y = parent_y + unrounded.location.y;

        layout.location.x = diff(cumulative_x, parent_x);
        layout.location.y = diff(cumulative_y, parent_y);
        layout.size.width = diff(cumulative_x + unrounded.size.width, cumulative_x);
        layout.size.height = diff(cumulative_y + unrounded.size.height, cumulative_y);
        layout.scrollbar_size.width = snap(unrounded.scrollbar_size.width);
        layout.scrollbar_size.height = snap(unrounded.scrollbar_size.height);
        layout.border.left = diff(cumulative_x + unrounded.border.left, cumulative_x);
        layout.border.right = diff(
            cumulative_x + unrounded.size.width,
            cumulative_x + unrounded.size.width - unrounded.border.right,
        );
        layout.border.top = diff(cumulative_y + unrounded.border.top, cumulative_y);
        layout.border.bottom = diff(
            cumulative_y + unrounded.size.height,
            cumulative_y + unrounded.size.height - unrounded.border.bottom,
        );
        layout.padding.left = diff(cumulative_x + unrounded.padding.left, cumulative_x);
        layout.padding.right = diff(
            cumulative_x + unrounded.size.width,
            cumulative_x + unrounded.size.width - unrounded.padding.right,
        );
        layout.padding.top = diff(cumulative_y + unrounded.padding.top, cumulative_y);
        layout.padding.bottom = diff(
            cumulative_y + unrounded.size.height,
            cumulative_y + unrounded.size.height - unrounded.padding.bottom,
        );
        world.cache.final_layout.insert(node_id, layout);

        let mut child = match world.tree.first_child(node_id) {
            Ok(first) => first,
            Err(_) => {
                world.broken.set(true);
                None
            }
        };
        while let Some(c) = child {
            stack.push((c, cumulative_x, cumulative_y));
            child = match world.tree.next_sibling(c) {
                Ok(next) => next,
                Err(_) => {
                    world.broken.set(true);
                    None
                }
            };
        }
    }
}

/// 同 [`run_layout`],另注入叶子文本桥(L-M3)与 dirty 子树裁剪(详设 §6):
/// `dirty_roots = Some(roots)` 时失效 roots 及其后代与祖先链,其余兄弟子树走 Taffy 缓存;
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
    run_layout_with_text_dpr(
        tree,
        root,
        viewport,
        styles,
        cache,
        leaf_bridge,
        dirty_roots,
        1.0,
    )
}

/// 对根执行一次指定书写方向的完整布局（`SPEC-V4-04-R4`）。
pub fn run_layout_with_direction(
    tree: &NodeArena,
    root: NodeId,
    viewport: Size<f32>,
    styles: &StyleTable,
    cache: &mut LayoutCacheTable,
    direction: LayoutDirection,
) -> Result<(), FormaError> {
    run_layout_with_text_dpr_dir(
        tree, root, viewport, styles, cache, None, None, 1.0, direction,
    )
}

/// 同 [`run_layout_with_text`],另按 `scale_factor` 对最终布局执行 DPR 对齐取整。
///
/// `scale_factor > 0.0 && scale_factor.is_finite()` 时将位置与尺寸对齐至
/// `1.0 / scale_factor` dp 物理像素网格;非法或等于 `1.0` 时走 Taffy `round_layout`。
// 保持与 run_layout_with_text 对齐的扁平参数入口,避免引入额外包装结构体。
#[allow(clippy::too_many_arguments)]
pub fn run_layout_with_text_dpr(
    tree: &NodeArena,
    root: NodeId,
    viewport: Size<f32>,
    styles: &StyleTable,
    cache: &mut LayoutCacheTable,
    leaf_bridge: Option<&mut dyn LeafTextBridge>,
    dirty_roots: Option<&[NodeId]>,
    scale_factor: f32,
) -> Result<(), FormaError> {
    run_layout_with_text_dpr_dir(
        tree,
        root,
        viewport,
        styles,
        cache,
        leaf_bridge,
        dirty_roots,
        scale_factor,
        LayoutDirection::Ltr,
    )
}

/// Add finite non-negative pixel insets `(top, right, bottom, left)` onto `style.padding`,
/// resolving authored percentage padding against `viewport.width` per CSS box-model rules.
///
/// If `style.box_sizing == taffy::BoxSizing::ContentBox` and an explicit fixed width/height
/// is set, leaves `box_sizing` intact and subtracts the added insets from the fixed dimension
/// (clamped at `0.0`) so the root outer box stays pinned to the viewport.
///
/// # Physical edge contract under RTL
/// Hardware `left`/`right` insets are physical screen edges. Because [`LayoutDirection::Rtl`]
/// swaps `layout.padding.left`/`right` in `mirror_written_rtl`, callers invoking
/// [`run_layout_with_text_dpr_dir`] with [`LayoutDirection::Rtl`] MUST swap `(left, right)`
/// into `(top, left, bottom, right)` so physical hardware cutouts/hinges never mirror.
pub fn add_root_inset_padding(
    style: &mut Style,
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
    viewport: Size<f32>,
) {
    use taffy::{BoxSizing, Dimension, LengthPercentage, ResolveOrZero};

    let sanitize = |v: f32| if v.is_finite() && v > 0.0 { v } else { 0.0 };
    let add_t = sanitize(top);
    let add_r = sanitize(right);
    let add_b = sanitize(bottom);
    let add_l = sanitize(left);
    let ctx = viewport.width.is_finite().then_some(viewport.width);

    let base_t = style.padding.top.resolve_or_zero(ctx, |_, _| 0.0);
    let base_r = style.padding.right.resolve_or_zero(ctx, |_, _| 0.0);
    let base_b = style.padding.bottom.resolve_or_zero(ctx, |_, _| 0.0);
    let base_l = style.padding.left.resolve_or_zero(ctx, |_, _| 0.0);

    style.padding.top = LengthPercentage::length(base_t + add_t);
    style.padding.right = LengthPercentage::length(base_r + add_r);
    style.padding.bottom = LengthPercentage::length(base_b + add_b);
    style.padding.left = LengthPercentage::length(base_l + add_l);

    if style.box_sizing == BoxSizing::ContentBox {
        if let Some(fixed_w) = style.size.width.into_option() {
            style.size.width = Dimension::length((fixed_w - add_l - add_r).max(0.0));
        }
        if let Some(fixed_h) = style.size.height.into_option() {
            style.size.height = Dimension::length((fixed_h - add_t - add_b).max(0.0));
        }
    }
}

/// 同 [`run_layout_with_text_dpr`],另支持 `LayoutDirection::{Ltr, Rtl}` 水平镜像（`SPEC-V4-04-R4`）。
///
/// 切换 `direction` 时自动全量失效缓存；同方向脏重排仅镜像本轮写入节点，不重复翻转干净后代。
#[allow(clippy::too_many_arguments)]
pub fn run_layout_with_text_dpr_dir(
    tree: &NodeArena,
    root: NodeId,
    viewport: Size<f32>,
    styles: &StyleTable,
    cache: &mut LayoutCacheTable,
    leaf_bridge: Option<&mut dyn LeafTextBridge>,
    dirty_roots: Option<&[NodeId]>,
    scale_factor: f32,
    direction: LayoutDirection,
) -> Result<(), FormaError> {
    run_layout_with_text_dpr_dir_overrides(
        tree,
        root,
        viewport,
        styles,
        None,
        cache,
        leaf_bridge,
        dirty_roots,
        scale_factor,
        direction,
    )
}

/// 同 [`run_layout_with_text_dpr_dir`],另支持稀疏 `style_overrides` 叠加层（`ADR-027`）。
///
/// 仅需临时覆盖的节点（如 `root` inset 或 `content_clamp_ch` 节点）写入 `style_overrides`,
/// 其余节点直接回落至 `styles`,全程零全表克隆与零返回借用生命周期。
#[allow(clippy::too_many_arguments)]
pub fn run_layout_with_text_dpr_dir_overrides(
    tree: &NodeArena,
    root: NodeId,
    viewport: Size<f32>,
    styles: &StyleTable,
    style_overrides: Option<&StyleTable>,
    cache: &mut LayoutCacheTable,
    leaf_bridge: Option<&mut dyn LeafTextBridge>,
    dirty_roots: Option<&[NodeId]>,
    scale_factor: f32,
    direction: LayoutDirection,
) -> Result<(), FormaError> {
    // 根有效性:未知/过期句柄直接透传内核错误。
    tree.flags(root)?;

    let direction_changed = cache.last_direction != Some(direction);
    match dirty_roots {
        Some(roots) if !direction_changed => {
            let dirty_set = collect_dirty_nodes(tree, roots);
            for &id in &dirty_set {
                cache.measure_clear(id);
            }
        }
        _ => {
            cache.clear();
        }
    }
    // Re-set after `cache.clear()` in both branches so subsequent dirty reruns see the active direction.
    cache.last_direction = Some(direction);
    let mut world = LayoutWorld {
        tree,
        styles,
        style_overrides,
        default_style: Style::default(),
        cache,
        leaf_bridge,
        track_written: direction == LayoutDirection::Rtl,
        written_unrounded: RefCell::new(Vec::new()),
        child_cursor: RefCell::new([None; CHILD_CURSOR_CAP]),
        broken: Cell::new(false),
    };
    world.compute_with_scale_and_direction(
        root,
        viewport.width,
        viewport.height,
        scale_factor,
        direction,
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)] // 行为化测试允许断言式解包
    use super::*;
    use alloc::string::ToString;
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

        let mut texts = alloc::collections::BTreeMap::new();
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

    // 详设 §6 + SPEC-02-AC6:dirty_roots 失效叶子及其祖先链,
    // 未受影响兄弟子树真正命中 Taffy 测量缓存(hits > 0)。
    #[test]
    fn dirty_rerun_recomputes_dirty_subtree_and_hits_sibling_cache() {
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
        // 兄弟子树 sibling(含子节点),确保缓存命中。
        let sibling = tree.create_node();
        tree.insert_child(root, sibling, InsertPos::Append).unwrap();
        styles.insert(
            sibling,
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                ..Style::default()
            },
        );
        let a = leaf(&mut tree, sibling, &mut styles, 50.0, 50.0);

        let b = tree.create_node();
        tree.insert_child(root, b, InsertPos::Append).unwrap();
        styles.insert(
            b,
            Style {
                align_self: Some(taffy::AlignSelf::FlexStart),
                ..Style::default()
            },
        );

        let mut texts = alloc::collections::BTreeMap::new();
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

        // 重置计数,仅失效叶子 b。
        cache.reset_stats();
        run_layout_with_text(&tree, root, viewport, &styles, &mut cache, None, Some(&[b])).unwrap();
        assert!(
            cache.final_layout(b).unwrap().size.width < 1.0,
            "b 被强制重算,回退空测量"
        );
        assert!(
            (cache.final_layout(a).unwrap().size.width - 50.0).abs() < 0.01,
            "a 保持正确布局"
        );
        assert!(
            cache.cache_hits() > 0,
            "未受影响的兄弟子树必须命中 Taffy 缓存(hits={})",
            cache.cache_hits()
        );
    }

    // SPEC-02-R2.4:collect_dirty_nodes 收集 roots、后代及祖先链并去重,排除兄弟。
    #[test]
    fn collect_dirty_nodes_propagates_up_and_down_excluding_siblings() {
        let mut tree = NodeArena::new();
        let root = tree.create_node();
        let mid = tree.create_node();
        let tip = tree.create_node();
        let sibling = tree.create_node();
        tree.insert_child(root, mid, InsertPos::Append).unwrap();
        tree.insert_child(root, sibling, InsertPos::Append).unwrap();
        tree.insert_child(mid, tip, InsertPos::Append).unwrap();

        let set = collect_dirty_nodes(&tree, &[mid, mid]);
        assert!(set.contains(&root), "祖先链必须失效");
        assert!(set.contains(&mid));
        assert!(set.contains(&tip), "后代必须失效");
        assert!(!set.contains(&sibling), "兄弟子树不得失效");
        assert_eq!(set.len(), 3, "重复 root 去重");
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
        let mut texts = alloc::collections::BTreeMap::new();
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

    #[test]
    fn flex_row_align_items_baseline_uses_bridge_first_baseline() {
        struct BaselineBridge {
            entries: alloc::collections::BTreeMap<NodeId, (f32, f32, f32)>,
        }
        impl crate::LeafTextBridge for BaselineBridge {
            fn leaf_text(&mut self, node: NodeId) -> Option<crate::LeafText> {
                self.entries.get(&node).map(|(fs, _, _)| crate::LeafText {
                    content: "A".to_string(),
                    font_size: *fs,
                    weight: 400,
                    line_height_px: None,
                    spans: alloc::vec::Vec::new(),
                    multiline: false,
                    align: crate::LeafTextAlign::Start,
                    overflow: crate::LeafTextOverflow::Clip,
                    max_lines: None,
                    italic: false,
                    font_family: crate::LeafFontFamily::EmbeddedNotoSans,
                    scale_factor: 1.0,
                    direction: crate::LeafTextDirection::Auto,
                    locale: None,
                })
            }
            fn measure(&mut self, leaf: &crate::LeafText, _available: Option<f32>) -> (f32, f32) {
                (20.0, leaf.font_size * 1.2)
            }
            fn measure_baseline(
                &mut self,
                leaf: &crate::LeafText,
                _available: Option<f32>,
            ) -> Option<f32> {
                Some(leaf.font_size * 0.9)
            }
        }

        let mut tree = NodeArena::new();
        let root = tree.create_node();
        let tall = tree.create_node();
        let short = tree.create_node();
        tree.insert_child(root, tall, InsertPos::Append).unwrap();
        tree.insert_child(root, short, InsertPos::Append).unwrap();

        let mut styles = StyleTable::new();
        styles.insert(
            root,
            Style {
                display: Display::Flex,
                flex_direction: taffy::FlexDirection::Row,
                align_items: Some(taffy::AlignItems::Baseline),
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(100.0),
                },
                ..Style::default()
            },
        );
        let mut entries = alloc::collections::BTreeMap::new();
        entries.insert(tall, (30.0, 20.0, 27.0));
        entries.insert(short, (10.0, 20.0, 9.0));
        let mut bridge = BaselineBridge { entries };
        let mut cache = LayoutCacheTable::new();
        crate::run_layout_with_text(
            &tree,
            root,
            Size {
                width: 200.0,
                height: 100.0,
            },
            &styles,
            &mut cache,
            Some(&mut bridge),
            None,
        )
        .unwrap();

        let lt = cache.final_layout(tall).unwrap();
        let ls = cache.final_layout(short).unwrap();
        assert!((ls.location.y - (lt.location.y + 18.0)).abs() < 0.5);
    }

    #[test]
    fn nested_dirty_flex_reuses_intrapass_cache_linearly() {
        struct CountingBridge {
            leaf: NodeId,
            calls: usize,
        }
        impl crate::LeafTextBridge for CountingBridge {
            fn leaf_text(&mut self, node: NodeId) -> Option<crate::LeafText> {
                (node == self.leaf).then(|| crate::LeafText {
                    content: "nested text".to_string(),
                    font_size: 14.0,
                    weight: 400,
                    line_height_px: None,
                    spans: alloc::vec::Vec::new(),
                    multiline: false,
                    align: crate::LeafTextAlign::Start,
                    overflow: crate::LeafTextOverflow::Clip,
                    max_lines: None,
                    italic: false,
                    font_family: crate::LeafFontFamily::EmbeddedNotoSans,
                    scale_factor: 1.0,
                    direction: crate::LeafTextDirection::Auto,
                    locale: None,
                })
            }
            fn measure(&mut self, _leaf: &crate::LeafText, available: Option<f32>) -> (f32, f32) {
                self.calls += 1;
                let w = available.unwrap_or(120.0).min(120.0);
                (w, 20.0)
            }
        }

        let mut tree = NodeArena::new();
        let mut styles = StyleTable::new();
        let root = tree.create_node();
        styles.insert(
            root,
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                size: Size {
                    width: Dimension::length(240.0),
                    height: Dimension::auto(),
                },
                ..Style::default()
            },
        );
        let mut cur = root;
        for depth in 0..10 {
            let child = tree.create_node();
            styles.insert(
                child,
                Style {
                    display: Display::Flex,
                    flex_direction: if depth % 2 == 0 {
                        FlexDirection::Row
                    } else {
                        FlexDirection::Column
                    },
                    ..Style::default()
                },
            );
            tree.insert_child(cur, child, InsertPos::Append).unwrap();
            cur = child;
        }
        let leaf = tree.create_node();
        tree.insert_child(cur, leaf, InsertPos::Append).unwrap();

        let mut cache = LayoutCacheTable::new();
        let mut bridge = CountingBridge { leaf, calls: 0 };
        let viewport = Size {
            width: 240.0,
            height: 400.0,
        };
        crate::run_layout_with_text(
            &tree,
            root,
            viewport,
            &styles,
            &mut cache,
            Some(&mut bridge),
            None,
        )
        .unwrap();

        bridge.calls = 0;
        let hits_before = cache.cache_hits();
        crate::run_layout_with_text(
            &tree,
            root,
            viewport,
            &styles,
            &mut cache,
            Some(&mut bridge),
            Some(&[leaf]),
        )
        .unwrap();

        let hits_after = cache.cache_hits();
        assert!(
            bridge.calls <= 16,
            "expected linear leaf measures via intra-pass cache, got {}",
            bridge.calls
        );
        assert!(
            hits_after > hits_before,
            "expected intra-pass cache hits to increase ({hits_before} -> {hits_after})"
        );
    }

    #[test]
    fn run_layout_with_text_dpr_snaps_to_half_dp_at_2x() {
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
                    height: Dimension::length(60.0),
                },
                ..Style::default()
            },
        );
        let mut children = Vec::new();
        for _ in 0..3 {
            let c = tree.create_node();
            tree.insert_child(root, c, InsertPos::Append).unwrap();
            styles.insert(
                c,
                Style {
                    flex_grow: 1.0,
                    margin: taffy::Rect {
                        left: taffy::LengthPercentageAuto::length(0.0),
                        right: taffy::LengthPercentageAuto::length(0.0),
                        top: taffy::LengthPercentageAuto::length(10.3),
                        bottom: taffy::LengthPercentageAuto::length(0.0),
                    },
                    size: Size {
                        width: Dimension::auto(),
                        height: Dimension::length(20.6),
                    },
                    ..Style::default()
                },
            );
            children.push(c);
        }

        let viewport = Size {
            width: 100.0,
            height: 60.0,
        };
        let mut cache_2x = LayoutCacheTable::new();
        run_layout_with_text_dpr(
            &tree,
            root,
            viewport,
            &styles,
            &mut cache_2x,
            None,
            None,
            2.0,
        )
        .unwrap();

        let l0 = cache_2x.final_layout(children[0]).unwrap();
        let l1 = cache_2x.final_layout(children[1]).unwrap();
        let l2 = cache_2x.final_layout(children[2]).unwrap();
        // 100 / 3 = 33.333... -> 0.5dp 网格: [0, 33.5], [33.5, 66.5], [66.5, 100.0]。
        assert_eq!(l0.location.x, 0.0);
        assert_eq!(l0.size.width, 33.5);
        assert_eq!(l1.location.x, 33.5);
        assert_eq!(l1.size.width, 33.0);
        assert_eq!(l2.location.x, 66.5);
        assert_eq!(l2.size.width, 33.5);
        assert_eq!(l0.location.y, 10.5);
        assert_eq!(l0.size.height, 20.5);
        // 未取整布局保留小数真值,未遭 1.0dp 预先取整污染。
        let u0 = cache_2x.unrounded.get(children[0]).unwrap();
        assert!((u0.size.width - 100.0 / 3.0).abs() < 0.01);
        assert!((u0.location.y - 10.3).abs() < 0.01);

        // 非法 scale_factor 回退 1.0dp 整数像素网格。
        for bad_scale in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            let mut cache = LayoutCacheTable::new();
            run_layout_with_text_dpr(
                &tree, root, viewport, &styles, &mut cache, None, None, bad_scale,
            )
            .unwrap();
            let b0 = cache.final_layout(children[0]).unwrap();
            assert_eq!(b0.size.width, 33.0);
            assert_eq!(b0.location.y, 10.0);
        }
    }

    #[test]
    fn child_iter_and_cursor_traverse_siblings_in_order() {
        let mut tree = NodeArena::new();
        let root = tree.create_node();
        let a = tree.create_node();
        let b = tree.create_node();
        let c = tree.create_node();
        for node in [a, b, c] {
            tree.insert_child(root, node, InsertPos::Append).unwrap();
        }
        let styles = StyleTable::new();
        let mut cache = LayoutCacheTable::new();
        let world = LayoutWorld {
            tree: &tree,
            styles: &styles,
            style_overrides: None,
            default_style: Style::default(),
            cache: &mut cache,
            leaf_bridge: None,
            track_written: false,
            written_unrounded: RefCell::new(Vec::new()),
            child_cursor: RefCell::new([None; CHILD_CURSOR_CAP]),
            broken: Cell::new(false),
        };
        let ids: Vec<_> = world.child_ids(pack(root)).map(unpack).collect();
        assert_eq!(ids, alloc::vec![a, b, c]);
        assert_eq!(unpack(world.get_child_id(pack(root), 0)), a);
        assert_eq!(unpack(world.get_child_id(pack(root), 1)), b);
        assert_eq!(unpack(world.get_child_id(pack(root), 1)), b);
        assert_eq!(unpack(world.get_child_id(pack(root), 2)), c);
        // 回跳重走 first_child,仍正确返回且未置 broken。
        assert_eq!(unpack(world.get_child_id(pack(root), 0)), a);
        assert!(!world.broken.get());
        // 越界访问置 broken。
        assert_eq!(
            world.get_child_id(pack(root), 3),
            TaffyNodeId::new(u64::MAX)
        );
        assert!(world.broken.get());
    }

    #[test]
    fn compute_with_scale_snaps_to_physical_pixels_and_guards_invalid_dpr() {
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
                    height: Dimension::length(60.0),
                },
                ..Style::default()
            },
        );
        let mut children = Vec::new();
        for _ in 0..3 {
            let c = tree.create_node();
            tree.insert_child(root, c, InsertPos::Append).unwrap();
            styles.insert(
                c,
                Style {
                    flex_grow: 1.0,
                    margin: taffy::Rect {
                        left: taffy::LengthPercentageAuto::length(0.0),
                        right: taffy::LengthPercentageAuto::length(0.0),
                        top: taffy::LengthPercentageAuto::length(10.3),
                        bottom: taffy::LengthPercentageAuto::length(0.0),
                    },
                    size: Size {
                        width: Dimension::auto(),
                        height: Dimension::length(20.6),
                    },
                    ..Style::default()
                },
            );
            children.push(c);
        }

        for scale in [1.0_f32, 1.25, 1.5, 2.0, 3.0] {
            let mut cache = LayoutCacheTable::new();
            let mut world = LayoutWorld {
                tree: &tree,
                styles: &styles,
                style_overrides: None,
                default_style: Style::default(),
                cache: &mut cache,
                leaf_bridge: None,
                track_written: false,
                written_unrounded: RefCell::new(Vec::new()),
                child_cursor: RefCell::new([None; CHILD_CURSOR_CAP]),
                broken: Cell::new(false),
            };
            world.compute_with_scale(root, 100.0, 60.0, scale).unwrap();
            for &child in &children {
                let layout = cache.final_layout(child).unwrap();
                for v in [
                    layout.location.x,
                    layout.location.y,
                    layout.size.width,
                    layout.size.height,
                ] {
                    assert!(v.is_finite(), "scale={scale} produced non-finite value {v}");
                    let phys = v * scale;
                    assert!(
                        (phys - round_f32(phys)).abs() < 1e-3,
                        "scale={scale}: logical={v} -> physical={phys} not aligned"
                    );
                }
            }
        }

        for bad_scale in [0.0_f32, -2.0, f32::NAN, f32::INFINITY] {
            let mut cache = LayoutCacheTable::new();
            let mut world = LayoutWorld {
                tree: &tree,
                styles: &styles,
                style_overrides: None,
                default_style: Style::default(),
                cache: &mut cache,
                leaf_bridge: None,
                track_written: false,
                written_unrounded: RefCell::new(Vec::new()),
                child_cursor: RefCell::new([None; CHILD_CURSOR_CAP]),
                broken: Cell::new(false),
            };
            world
                .compute_with_scale(root, 100.0, 60.0, bad_scale)
                .unwrap();
            let layout = cache.final_layout(children[0]).unwrap();
            for v in [
                layout.location.x,
                layout.location.y,
                layout.size.width,
                layout.size.height,
            ] {
                assert!(v.is_finite(), "bad_scale={bad_scale} produced {v}");
                assert!(
                    (v - round_f32(v)).abs() < 1e-3,
                    "bad_scale={bad_scale}: expected 1.0dp fallback, got {v}"
                );
            }
            assert_eq!(layout.size.width, 33.0);
            assert_eq!(layout.location.y, 10.0);
        }
    }

    #[test]
    fn round_layout_scaled_eliminates_seam_between_adjacent_siblings() {
        let mut tree = NodeArena::new();
        let root = tree.create_node();
        let parent = tree.create_node();
        let c0 = tree.create_node();
        let c1 = tree.create_node();
        tree.insert_child(root, parent, InsertPos::Append).unwrap();
        tree.insert_child(parent, c0, InsertPos::Append).unwrap();
        tree.insert_child(parent, c1, InsertPos::Append).unwrap();
        let styles = StyleTable::new();
        let mut cache = LayoutCacheTable::new();
        cache.unrounded.insert(
            root,
            Layout {
                size: Size {
                    width: 100.0,
                    height: 50.0,
                },
                ..Layout::new()
            },
        );
        cache.unrounded.insert(
            parent,
            Layout {
                location: taffy::Point { x: 0.3, y: 0.3 },
                size: Size {
                    width: 20.6,
                    height: 10.0,
                },
                ..Layout::new()
            },
        );
        cache.unrounded.insert(
            c0,
            Layout {
                location: taffy::Point { x: 0.0, y: 0.0 },
                size: Size {
                    width: 10.3,
                    height: 10.0,
                },
                ..Layout::new()
            },
        );
        cache.unrounded.insert(
            c1,
            Layout {
                location: taffy::Point { x: 10.3, y: 0.0 },
                size: Size {
                    width: 10.3,
                    height: 10.0,
                },
                ..Layout::new()
            },
        );
        let mut world = LayoutWorld {
            tree: &tree,
            styles: &styles,
            style_overrides: None,
            default_style: Style::default(),
            cache: &mut cache,
            leaf_bridge: None,
            track_written: false,
            written_unrounded: RefCell::new(Vec::new()),
            child_cursor: RefCell::new([None; CHILD_CURSOR_CAP]),
            broken: Cell::new(false),
        };
        round_layout_scaled(&mut world, root, 2.0);
        let l0 = cache.final_layout(c0).unwrap();
        let l1 = cache.final_layout(c1).unwrap();
        assert_eq!(
            l0.location.x + l0.size.width,
            l1.location.x,
            "adjacent siblings must meet with zero seam/overlap"
        );
    }

    #[test]
    fn display_none_clears_stale_descendant_layouts() {
        let mut tree = NodeArena::new();
        let mut styles = StyleTable::new();
        let root = tree.create_node();
        let container = tree.create_node();
        let child = tree.create_node();
        tree.insert_child(root, container, InsertPos::Append)
            .unwrap();
        tree.insert_child(container, child, InsertPos::Append)
            .unwrap();
        styles.insert(
            root,
            Style {
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(100.0),
                },
                ..Style::default()
            },
        );
        styles.insert(
            container,
            Style {
                display: Display::Flex,
                size: Size {
                    width: Dimension::length(60.0),
                    height: Dimension::length(40.0),
                },
                ..Style::default()
            },
        );
        styles.insert(
            child,
            Style {
                size: Size {
                    width: Dimension::length(30.0),
                    height: Dimension::length(20.0),
                },
                ..Style::default()
            },
        );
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
        assert_eq!(cache.final_layout(child).unwrap().size.width, 30.0);

        styles.insert(
            container,
            Style {
                display: Display::None,
                ..Style::default()
            },
        );
        run_layout_with_text(
            &tree,
            root,
            Size {
                width: 100.0,
                height: 100.0,
            },
            &styles,
            &mut cache,
            None,
            Some(&[container]),
        )
        .unwrap();
        assert_eq!(cache.final_layout(child).unwrap().size, Size::ZERO);
        assert_eq!(
            cache.unrounded.get(child).copied().unwrap().size,
            Size::ZERO
        );
    }

    #[test]
    fn compute_with_scale_sanitizes_non_finite_and_negative_inputs() {
        struct BadLeafBridge;
        impl LeafTextBridge for BadLeafBridge {
            fn leaf_text(&mut self, _node: NodeId) -> Option<crate::leaf::LeafText> {
                Some(crate::leaf::LeafText {
                    content: alloc::string::String::from("bad"),
                    font_size: 14.0,
                    weight: 400,
                    line_height_px: None,
                    spans: Vec::new(),
                    multiline: false,
                    align: crate::LeafTextAlign::Start,
                    overflow: crate::LeafTextOverflow::Clip,
                    max_lines: None,
                    italic: false,
                    font_family: crate::LeafFontFamily::EmbeddedNotoSans,
                    scale_factor: 1.0,
                    direction: crate::LeafTextDirection::Auto,
                    locale: None,
                })
            }

            fn measure(
                &mut self,
                _query: &crate::leaf::LeafText,
                _available_width: Option<f32>,
            ) -> (f32, f32) {
                (f32::NAN, -10.0)
            }

            fn measure_min_content(&mut self, _query: &crate::leaf::LeafText) -> (f32, f32) {
                (f32::INFINITY, f32::NEG_INFINITY)
            }
        }

        let mut tree = NodeArena::new();
        let mut styles = StyleTable::new();
        let root = tree.create_node();
        let leaf_id = tree.create_node();
        tree.insert_child(root, leaf_id, InsertPos::Append).unwrap();
        styles.insert(root, Style::default());
        styles.insert(leaf_id, Style::default());

        for (w, h) in [
            (f32::NAN, f32::NAN),
            (-50.0, -20.0),
            (f32::INFINITY, f32::NEG_INFINITY),
        ] {
            let mut cache = LayoutCacheTable::new();
            let mut bridge = BadLeafBridge;
            run_layout_with_text(
                &tree,
                root,
                Size {
                    width: w,
                    height: h,
                },
                &styles,
                &mut cache,
                Some(&mut bridge),
                None,
            )
            .unwrap();
            let l = cache.final_layout(leaf_id).unwrap();
            assert!(l.size.width.is_finite() && l.size.width >= 0.0);
            assert!(l.size.height.is_finite() && l.size.height >= 0.0);
        }
    }

    #[test]
    fn rtl_layout_mirrors_flex_grid_block_and_logical_insets() {
        use taffy::prelude::FromLength;
        let viewport = Size {
            width: 200.0,
            height: 200.0,
        };

        // Flex Column with narrow FlexStart child (40px in 200px) lands at x=160.
        let mut col_tree = NodeArena::new();
        let mut col_styles = StyleTable::new();
        let col_root = col_tree.create_node();
        col_styles.insert(
            col_root,
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                align_items: Some(taffy::AlignItems::FlexStart),
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(100.0),
                },
                ..Style::default()
            },
        );
        let col_child = leaf(&mut col_tree, col_root, &mut col_styles, 40.0, 20.0);
        let mut col_cache = LayoutCacheTable::new();
        run_layout_with_direction(
            &col_tree,
            col_root,
            viewport,
            &col_styles,
            &mut col_cache,
            LayoutDirection::Rtl,
        )
        .unwrap();
        assert_eq!(col_cache.final_layout(col_child).unwrap().location.x, 160.0);

        // Display::Grid 2-column (50px, 100px in 200px) mirrors to x=150 and x=50.
        let mut g_tree = NodeArena::new();
        let mut g_styles = StyleTable::new();
        let g_root = g_tree.create_node();
        g_styles.insert(
            g_root,
            Style {
                display: Display::Grid,
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(60.0),
                },
                grid_template_columns: alloc::vec![
                    taffy::GridTemplateComponent::Single(taffy::TrackSizingFunction::from_length(
                        50.0_f32
                    )),
                    taffy::GridTemplateComponent::Single(taffy::TrackSizingFunction::from_length(
                        100.0_f32
                    )),
                ],
                ..Style::default()
            },
        );
        let g0 = g_tree.create_node();
        let g1 = g_tree.create_node();
        g_tree.insert_child(g_root, g0, InsertPos::Append).unwrap();
        g_tree.insert_child(g_root, g1, InsertPos::Append).unwrap();
        g_styles.insert(g0, Style::default());
        g_styles.insert(g1, Style::default());
        let mut g_cache = LayoutCacheTable::new();
        run_layout_with_direction(
            &g_tree,
            g_root,
            viewport,
            &g_styles,
            &mut g_cache,
            LayoutDirection::Rtl,
        )
        .unwrap();
        assert_eq!(g_cache.final_layout(g0).unwrap().location.x, 150.0);
        assert_eq!(g_cache.final_layout(g1).unwrap().location.x, 50.0);

        // Display::Block mirrors child box with asymmetric horizontal margin/padding.
        let mut b_tree = NodeArena::new();
        let mut b_styles = StyleTable::new();
        let b_root = b_tree.create_node();
        b_styles.insert(
            b_root,
            Style {
                display: Display::Block,
                size: Size {
                    width: Dimension::length(200.0),
                    height: Dimension::length(80.0),
                },
                padding: taffy::Rect {
                    left: taffy::LengthPercentage::length(10.0),
                    right: taffy::LengthPercentage::length(30.0),
                    top: taffy::LengthPercentage::length(0.0),
                    bottom: taffy::LengthPercentage::length(0.0),
                },
                ..Style::default()
            },
        );
        let b_child = leaf(&mut b_tree, b_root, &mut b_styles, 50.0, 20.0);
        let mut b_cache = LayoutCacheTable::new();
        run_layout_with_direction(
            &b_tree,
            b_root,
            viewport,
            &b_styles,
            &mut b_cache,
            LayoutDirection::Rtl,
        )
        .unwrap();
        let b_root_l = b_cache.final_layout(b_root).unwrap();
        assert_eq!(b_root_l.padding.left, 30.0);
        assert_eq!(b_root_l.padding.right, 10.0);
        assert_eq!(b_cache.final_layout(b_child).unwrap().location.x, 140.0);
    }

    #[test]
    fn add_root_inset_padding_resolves_percent_and_preserves_border_box() {
        let viewport = Size {
            width: 400.0,
            height: 800.0,
        };
        let mut border_box = Style {
            size: Size {
                width: Dimension::length(400.0),
                height: Dimension::length(800.0),
            },
            padding: taffy::Rect {
                left: taffy::LengthPercentage::percent(0.05),
                right: taffy::LengthPercentage::length(10.0),
                top: taffy::LengthPercentage::percent(0.025),
                bottom: taffy::LengthPercentage::length(4.0),
            },
            ..Style::default()
        };
        add_root_inset_padding(&mut border_box, 44.0, 8.0, 300.0, 12.0, viewport);
        assert_eq!(border_box.size.width.into_option(), Some(400.0));
        assert_eq!(border_box.size.height.into_option(), Some(800.0));
        assert_eq!(
            border_box.padding.left,
            taffy::LengthPercentage::length(32.0)
        );
        assert_eq!(
            border_box.padding.right,
            taffy::LengthPercentage::length(18.0)
        );
        assert_eq!(
            border_box.padding.top,
            taffy::LengthPercentage::length(54.0)
        );
        assert_eq!(
            border_box.padding.bottom,
            taffy::LengthPercentage::length(304.0)
        );

        let mut content_box = Style {
            box_sizing: taffy::BoxSizing::ContentBox,
            size: Size {
                width: Dimension::length(400.0),
                height: Dimension::length(800.0),
            },
            ..Style::default()
        };
        add_root_inset_padding(&mut content_box, 44.0, 8.0, 300.0, 12.0, viewport);
        assert_eq!(content_box.size.width.into_option(), Some(380.0));
        assert_eq!(content_box.size.height.into_option(), Some(456.0));
    }
}

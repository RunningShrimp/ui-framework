//! 数据展示控件(`SPEC-V2-03-AC8`): `VirtualList` 持久化虚拟化内核、
//! `TreeNode`、`TreeView`(`Role::Tree`)、`DataTable`(`Role::Grid`)。

use std::collections::BTreeSet;
use std::sync::Arc;

use forma_design::{IconId, RecycledSlot, VirtualAnchor, VirtualWindow, VirtualWindowState};
use forma_kernel::{AxStates, ColorRole, NodeId, Role};
use forma_runtime::{FrameEngine, LengthPercentageAuto, Position};

use crate::view::{Align, Direction, Element, Justify, LocalStateSpec, Text, View};
use crate::widgets::display::Divider;
use crate::widgets::{
    Icon, VIRTUAL_STICKY_HEADER_TARGET_KEY, VIRTUAL_STICKY_HEADER_Y_KEY, VIRTUAL_WINDOW_STATE_KEY,
};

/// 持久化虚拟列表内核(`DataTable` 与 `LogViewer` 共用):
/// 状态存储于 `FrameEngine::state_store_mut()`,卸载时自动逐出。
pub(crate) struct VirtualList;

impl VirtualList {
    /// 构造挂载时自动初始化/同步 `VirtualWindowState` 的 [`LocalStateSpec`]。
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn local_state_spec(
        item_count: usize,
        row_height: f32,
        viewport_height: f32,
        anchor: VirtualAnchor,
        overscan: usize,
        initial_scroll_offset: f32,
        row_heights: Arc<[f32]>,
        sticky_header_height: Option<f32>,
    ) -> LocalStateSpec {
        LocalStateSpec::VirtualList {
            item_count,
            row_height,
            viewport_height,
            anchor,
            overscan,
            initial_scroll_offset,
            row_heights,
            sticky_header_height,
        }
    }

    /// 规范化初始滚动偏移:`NaN`/`-Inf`/`<=0` 归零,`+Inf` 保留用于 `sync_heights` 后贴底。
    pub(crate) fn sanitize_initial_scroll(offset: f32) -> f32 {
        if offset.is_infinite() && offset.is_sign_positive() {
            f32::INFINITY
        } else if !offset.is_finite() || offset <= 0.0 {
            0.0
        } else {
            offset
        }
    }

    /// 将实测行高同步进 `VirtualWindowState` 惰性 `FenwickHeights`(仅在有限正值时记录)。
    pub(crate) fn sync_heights(st: &mut VirtualWindowState, row_heights: &[f32]) {
        for (idx, &h) in row_heights.iter().enumerate() {
            if h.is_finite() && h > 0.0 {
                st.record_height(idx, h);
            }
        }
    }

    /// 在 `sync_heights` 之后应用初始滚动偏移(`+Inf` 滚到底部,避免被 `set_scroll_offset` 忽略)。
    pub(crate) fn apply_initial_scroll(st: &mut VirtualWindowState, offset: f32) {
        if offset.is_infinite() && offset.is_sign_positive() {
            st.scroll_to_bottom();
        } else if offset.is_finite() && offset > 0.0 {
            st.set_scroll_offset(offset);
        } else {
            st.set_scroll_offset(0.0);
        }
    }

    /// 记录指定行实测高度并返回更新后的总高度。
    pub(crate) fn record_height(
        engine: &mut FrameEngine,
        node: NodeId,
        index: usize,
        height: f32,
    ) -> Option<f32> {
        let total = {
            let st = engine
                .state_store_mut()
                .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)?;
            st.record_height(index, height);
            st.total_height()
        };
        Self::sync_sticky_header(engine, node);
        Some(total)
    }

    /// 读取持久化的钳制粘滞表头内容空间 Y 偏移。
    pub(crate) fn sticky_header_y(engine: &FrameEngine, node: NodeId) -> Option<f32> {
        engine
            .state_store()
            .get(node, &VIRTUAL_STICKY_HEADER_Y_KEY)
            .copied()
    }

    fn apply_sticky_node_offset(engine: &mut FrameEngine, node: NodeId, offset: Option<f32>) {
        if engine.tree().parent(node).is_err() {
            return;
        }
        let desired_top = match offset {
            Some(y) if y.is_finite() && y > 0.0 => LengthPercentageAuto::length(y),
            _ => LengthPercentageAuto::auto(),
        };
        let desired_z = offset.map(|_| 1_i16);
        let needs_style = engine
            .style(node)
            .is_none_or(|s| s.position != Position::Relative || s.inset.top != desired_top);
        if needs_style {
            let _ = engine.set_style_mut(node, |s| {
                s.position = Position::Relative;
                s.inset.top = desired_top;
            });
        }
        engine.set_z_index(node, desired_z);
    }

    fn sync_container_scroll(engine: &mut FrameEngine, node: NodeId) {
        let scroll_y = engine
            .state_store()
            .get(node, &VIRTUAL_WINDOW_STATE_KEY)
            .map_or(0.0, VirtualWindowState::scroll_offset);
        let safe_scroll = if scroll_y.is_finite() {
            scroll_y.max(0.0)
        } else {
            0.0
        };
        let _ = engine.set_scroll_offset(node, safe_scroll);
    }

    /// 写入或清除粘滞表头 Y 偏移,并将位移与层级同步到直属 `header`/`header-divider` 子节点。
    pub(crate) fn set_sticky_header(
        engine: &mut FrameEngine,
        node: NodeId,
        header_height: Option<f32>,
        header_node: Option<NodeId>,
        divider_node: Option<NodeId>,
        clamped: Option<f32>,
    ) {
        if header_node.is_some() {
            // Keep container scroll_offset aligned with top_spacer/VirtualWindowState so
            // header inset.top cancels -scroll_offset and pins the header at the viewport top.
            Self::sync_container_scroll(engine, node);
        }
        let prev = engine
            .state_store()
            .get(node, &VIRTUAL_STICKY_HEADER_TARGET_KEY)
            .copied();
        if let (Some(h), Some(y)) = (header_height, clamped) {
            let safe_y = if y.is_finite() { y.max(0.0) } else { 0.0 };
            if let Some((_, prev_h, prev_d)) = prev {
                if let Some(old) = prev_h
                    && Some(old) != header_node
                {
                    Self::apply_sticky_node_offset(engine, old, None);
                }
                if let Some(old) = prev_d
                    && Some(old) != divider_node
                {
                    Self::apply_sticky_node_offset(engine, old, None);
                }
            }
            if let Ok(slot) = engine.state_store_mut().get_or_insert_with(
                node,
                &VIRTUAL_STICKY_HEADER_Y_KEY,
                || safe_y,
            ) {
                *slot = safe_y;
            }
            if let Ok(target) = engine.state_store_mut().get_or_insert_with(
                node,
                &VIRTUAL_STICKY_HEADER_TARGET_KEY,
                || (h, header_node, divider_node),
            ) {
                *target = (h, header_node, divider_node);
            }
            if let Some(hn) = header_node {
                Self::apply_sticky_node_offset(engine, hn, Some(safe_y));
            }
            if let Some(dn) = divider_node {
                Self::apply_sticky_node_offset(engine, dn, Some(safe_y));
            }
        } else {
            if let Some((_, prev_h, prev_d)) = prev {
                if let Some(old) = prev_h {
                    Self::apply_sticky_node_offset(engine, old, None);
                }
                if let Some(old) = prev_d {
                    Self::apply_sticky_node_offset(engine, old, None);
                }
            }
            if let Some(hn) = header_node {
                Self::apply_sticky_node_offset(engine, hn, None);
            }
            if let Some(dn) = divider_node {
                Self::apply_sticky_node_offset(engine, dn, None);
            }
            engine
                .state_store_mut()
                .remove(node, &VIRTUAL_STICKY_HEADER_Y_KEY);
            engine
                .state_store_mut()
                .remove(node, &VIRTUAL_STICKY_HEADER_TARGET_KEY);
        }
    }

    /// 在运行时直接滚动、改高或变长后,按缓存的表头元数据重算钳制 Y 并同步布局偏移。
    pub(crate) fn sync_sticky_header(engine: &mut FrameEngine, node: NodeId) {
        let Some((header_h, header_node, divider_node)) = engine
            .state_store()
            .get(node, &VIRTUAL_STICKY_HEADER_TARGET_KEY)
            .copied()
        else {
            return;
        };
        let clamped = engine
            .state_store()
            .get(node, &VIRTUAL_WINDOW_STATE_KEY)
            .and_then(|st| st.sticky_header_y(0, None, header_h))
            .filter(|y| y.is_finite())
            .map_or(0.0, |y| y.max(0.0));
        if let Ok(slot) =
            engine
                .state_store_mut()
                .get_or_insert_with(node, &VIRTUAL_STICKY_HEADER_Y_KEY, || clamped)
        {
            *slot = clamped;
        }
        if let Some(hn) = header_node {
            Self::sync_container_scroll(engine, node);
            Self::apply_sticky_node_offset(engine, hn, Some(clamped));
        }
        if let Some(dn) = divider_node {
            Self::apply_sticky_node_offset(engine, dn, Some(clamped));
        }
    }

    /// 先清理 `active_slots` 与 `free_slots` 中已被释放的 `NodeId`,再执行槽位协调。
    pub(crate) fn reconcile_slots_with(
        engine: &mut FrameEngine,
        node: NodeId,
        alloc_node: impl FnMut(usize) -> NodeId,
    ) -> Option<Vec<RecycledSlot>> {
        let dead: Vec<NodeId> = engine
            .state_store()
            .get(node, &VIRTUAL_WINDOW_STATE_KEY)?
            .slot_handles()
            .into_iter()
            .filter(|&h| engine.tree().parent(h).is_err())
            .collect();
        let st = engine
            .state_store_mut()
            .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)?;
        if !dead.is_empty() {
            st.prune_slots(|h| !dead.contains(&h));
        }
        Some(st.reconcile_slots_with(alloc_node))
    }

    /// 按 [`VirtualWindow`] 裁剪行区间并返回 `(start, end, top_spacer, bottom_spacer)`。
    pub(crate) fn clamp_window(len: usize, win: Option<VirtualWindow>) -> (usize, usize, f32, f32) {
        match win {
            Some(w) => (
                w.start.min(len),
                w.end.min(len),
                w.top_spacer.max(0.0),
                w.bottom_spacer.max(0.0),
            ),
            None => (0, len, 0.0, 0.0),
        }
    }

    /// 向容器插入顶部或底部占位节点(仅高度 `> 0` 时插入,或 `always = true` 显式保留)。
    pub(crate) fn push_spacer(
        el: Element,
        key: &str,
        name: &str,
        height: f32,
        always: bool,
    ) -> Element {
        if always || height > 0.0 {
            el.push(
                Element::new(Role::Generic, name)
                    .key(key)
                    .height(height.max(0.0)),
            )
        } else {
            el
        }
    }

    /// 将持久化虚拟列表滚动到底部并恢复贴底粘滞(`BottomSticky`)。
    pub(crate) fn scroll_to_bottom(engine: &mut FrameEngine, node: NodeId) -> bool {
        let updated = if let Some(st) = engine
            .state_store_mut()
            .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)
        {
            st.scroll_to_bottom();
            true
        } else {
            false
        };
        if updated {
            Self::sync_sticky_header(engine, node);
        }
        updated
    }

    /// 按增量调整持久化虚拟列表滚动偏移(dp)。
    pub(crate) fn scroll_by(engine: &mut FrameEngine, node: NodeId, dy: f32) -> Option<f32> {
        let next = {
            let st = engine
                .state_store_mut()
                .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)?;
            st.set_scroll_offset(st.scroll_offset() + dy);
            st.scroll_offset()
        };
        Self::sync_sticky_header(engine, node);
        Some(next)
    }

    /// 更新持久化虚拟列表总行数(`BottomSticky` 且贴底时自动滚动至新底部)。
    pub(crate) fn set_item_count(
        engine: &mut FrameEngine,
        node: NodeId,
        count: usize,
    ) -> Option<bool> {
        let stuck = {
            let st = engine
                .state_store_mut()
                .get_mut(node, &VIRTUAL_WINDOW_STATE_KEY)?;
            st.set_item_count(count);
            st.is_stuck_to_bottom()
        };
        Self::sync_sticky_header(engine, node);
        Some(stuck)
    }
}

/// 树视图节点。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TreeNode {
    /// 节点稳定 ID。
    pub id: String,
    /// 显示标签。
    pub label: String,
    /// 子节点。
    pub children: Vec<TreeNode>,
}

impl TreeNode {
    /// 构造树节点。
    #[must_use]
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            children: Vec::new(),
        }
    }
    /// 追加子节点。
    #[must_use]
    pub fn push(mut self, child: TreeNode) -> Self {
        self.children.push(child);
        self
    }
}

/// 层级树视图(`Role::Tree`:支持展开/折叠与选中高亮,使用 `IconId::ChevronDown`/`ChevronRight`)。
#[derive(Clone, Debug)]
pub struct TreeView {
    /// 无障碍名。
    pub name: String,
    /// 根节点列表。
    pub roots: Vec<TreeNode>,
    /// 已展开节点 ID 集合。
    pub expanded: BTreeSet<String>,
    /// 当前选中节点 ID。
    pub selected: Option<String>,
    /// 节点选中行动前缀(`"{prefix}:{node_id}"`)。
    pub select_action_prefix: Option<String>,
    /// 节点展开/折叠指示器行动前缀(`"{prefix}:{node_id}"`)。
    pub toggle_action_prefix: Option<String>,
}

impl TreeView {
    /// 新树视图。
    #[must_use]
    pub fn new(name: impl Into<String>, roots: Vec<TreeNode>) -> Self {
        Self {
            name: name.into(),
            roots,
            expanded: BTreeSet::new(),
            selected: None,
            select_action_prefix: None,
            toggle_action_prefix: None,
        }
    }
    /// 设置节点选中行动前缀。
    #[must_use]
    pub fn select_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.select_action_prefix = Some(prefix.into());
        self
    }
    /// 设置展开/折叠指示器行动前缀。
    #[must_use]
    pub fn toggle_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.toggle_action_prefix = Some(prefix.into());
        self
    }
    /// 展开/折叠节点。
    pub fn toggle_expanded(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
        }
    }
    /// 展开为扁平缩进的 `Role::Tree` 元素。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let mut list = Element::new(Role::Tree, self.name.clone())
            .direction(Direction::Column)
            .with_gap(2.0);
        for node in &self.roots {
            self.emit_node(&mut list, node, 0);
        }
        list
    }
    fn emit_node(&self, list: &mut Element, node: &TreeNode, depth: usize) {
        let is_expanded = self.expanded.contains(&node.id);
        let is_selected = self.selected.as_deref() == Some(node.id.as_str());
        let has_children = !node.children.is_empty();
        let mut states = AxStates::default();
        if is_selected {
            states = states.union(AxStates::SELECTED);
        }
        if is_expanded {
            states = states.union(AxStates::EXPANDED);
        }
        let label_color = if is_selected {
            ColorRole::Accent
        } else {
            ColorRole::Text
        };
        let mut row = Element::new(Role::ListItem, node.label.clone())
            .key(format!("tree-{}", node.id))
            .direction(Direction::Row)
            .align(Align::Center)
            .with_gap(4.0)
            .padding(4.0)
            .states(states);
        if depth > 0 {
            row = row.push(
                Element::new(Role::Generic, "")
                    .width(depth as f32 * 14.0)
                    .height(1.0),
            );
        }
        let indicator: View = if has_children {
            Icon::new(if is_expanded {
                IconId::ChevronDown
            } else {
                IconId::ChevronRight
            })
            .size(12.0)
            .color_role(ColorRole::TextMuted)
            .into()
        } else {
            Element::new(Role::Generic, "")
                .width(12.0)
                .height(12.0)
                .into()
        };
        if let Some(ref toggle_prefix) = self.toggle_action_prefix
            && has_children
        {
            let toggle_btn = Element::new(Role::Button, format!("Toggle {}", node.label))
                .align(Align::Center)
                .justify(Justify::Center)
                .action(format!("{toggle_prefix}:{}", node.id))
                .push(indicator);
            let mut label_el = Element::row(0.0)
                .align(Align::Center)
                .flex_grow(1.0)
                .push(Text::new(node.label.clone()).color_role(label_color));
            if let Some(ref select_prefix) = self.select_action_prefix {
                label_el = label_el.action(format!("{select_prefix}:{}", node.id));
            }
            row = row.push(toggle_btn).push(label_el);
        } else {
            row = row
                .push(indicator)
                .push(Text::new(node.label.clone()).color_role(label_color));
            if let Some(ref select_prefix) = self.select_action_prefix {
                row = row.action(format!("{select_prefix}:{}", node.id));
            }
        }
        if is_selected {
            row = row.fill_role(ColorRole::Background);
        }
        list.children.push(row.into());
        if is_expanded {
            for child in &node.children {
                self.emit_node(list, child, depth + 1);
            }
        }
    }
}

/// 数据表格(`Role::Grid`: 可排序表头、斑马纹、虚拟化窗口、多选列与固定表头样式)。
#[derive(Clone, Debug)]
pub struct DataTable {
    /// 无障碍名。
    pub name: String,
    /// 列标题。
    pub columns: Vec<String>,
    /// 行数据。
    pub rows: Vec<Vec<String>>,
    /// 排序列及方向 `(col_index, ascending)`。
    pub sort_col: Option<(usize, bool)>,
    /// 是否紧凑模式。
    pub compact: bool,
    /// 表头排序行动前缀(`"{prefix}:{col}"`)。
    pub sort_action_prefix: Option<String>,
    /// 行点击行动前缀(`"{prefix}:{row}"`)。
    pub row_action_prefix: Option<String>,
    /// 可选虚拟化窗口(仅渲染 `start..end` 行并插入上下占位块;
    /// 与 [`Self::row_heights`] 同时设置时,`virtual_window` 优先决定当前渲染区间与 spacer,
    /// `row_heights` 仍同步至 `NodeStateStore` 的 `FenwickHeights`)。
    pub virtual_window: Option<VirtualWindow>,
    /// 可选每行实测高度(空切片走等高快路径,不分配 `FenwickHeights`)。
    pub row_heights: Arc<[f32]>,
    /// 可选视口高度(dp;与 `row_heights` 或 `scroll_offset` 配合启用内部窗口化)。
    pub viewport_height: Option<f32>,
    /// 可选初始滚动偏移(dp;`NaN`/`-Inf`/`<0` 归零,`+Inf` 在 `sync_heights` 后贴底)。
    pub initial_scroll_offset: Option<f32>,
    /// 可选已选中行下标集合(启用复选框列及 `AxStates::MULTISELECTABLE`)。
    pub selected_rows: Option<BTreeSet<usize>>,
    /// 行复选框点击行动前缀(`"{prefix}:{row}"`)。
    pub row_select_action_prefix: Option<String>,
    /// 是否启用固定表头视觉分隔。
    pub sticky_header: bool,
}

impl DataTable {
    /// 新建数据表格。
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        columns: impl IntoIterator<Item = impl Into<String>>,
        rows: Vec<Vec<String>>,
    ) -> Self {
        Self {
            name: name.into(),
            columns: columns.into_iter().map(Into::into).collect(),
            rows,
            sort_col: None,
            compact: false,
            sort_action_prefix: None,
            row_action_prefix: None,
            virtual_window: None,
            row_heights: Arc::from([]),
            viewport_height: None,
            initial_scroll_offset: None,
            selected_rows: None,
            row_select_action_prefix: None,
            sticky_header: false,
        }
    }
    /// 设置当前排序列及是否升序。
    #[must_use]
    pub fn sort_col(mut self, sort: Option<(usize, bool)>) -> Self {
        self.sort_col = sort;
        self
    }
    /// 切换紧凑行高模式。
    #[must_use]
    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }
    /// 设置表头排序行动前缀。
    #[must_use]
    pub fn sort_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.sort_action_prefix = Some(prefix.into());
        self
    }
    /// 设置行点击行动前缀。
    #[must_use]
    pub fn row_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.row_action_prefix = Some(prefix.into());
        self
    }
    /// 启用行虚拟化窗口。
    ///
    /// 同时提供 [`Self::row_heights`] 时,`virtual_window` 优先决定当前渲染行区间与 spacer,
    /// `row_heights` 仍写入 `NodeStateStore` 的 `FenwickHeights` 供后续滚动与粘滞表头查询。
    #[must_use]
    pub fn virtual_window(mut self, window: &VirtualWindow) -> Self {
        self.virtual_window = Some(*window);
        self
    }
    /// 设置变高行实测高度序列(空序列保持等高快路径)。
    #[must_use]
    pub fn row_heights(mut self, heights: impl IntoIterator<Item = f32>) -> Self {
        let collected: Vec<f32> = heights.into_iter().collect();
        self.row_heights = Arc::from(collected);
        self
    }
    /// 设置表格视口高度(dp)。
    #[must_use]
    pub fn viewport_height(mut self, height: f32) -> Self {
        self.viewport_height = Some(if height.is_finite() {
            height.max(1.0)
        } else {
            1.0
        });
        self
    }
    /// 设置初始滚动偏移(dp;`NaN`/`-Inf`/`<0` 归零,`+Inf` 在高度同步后滚到底部)。
    #[must_use]
    pub fn scroll_offset(mut self, offset: f32) -> Self {
        self.initial_scroll_offset = Some(VirtualList::sanitize_initial_scroll(offset));
        self
    }
    /// 按增量调整持久化表格窗口滚动偏移(dp)。
    pub fn scroll_by(engine: &mut FrameEngine, grid_node: NodeId, dy: f32) -> Option<f32> {
        VirtualList::scroll_by(engine, grid_node, dy)
    }
    /// 更新指定行实测高度并返回新的总高度(dp)。
    pub fn record_row_height(
        engine: &mut FrameEngine,
        grid_node: NodeId,
        index: usize,
        height: f32,
    ) -> Option<f32> {
        VirtualList::record_height(engine, grid_node, index, height)
    }
    /// 读取持久化钳制后的粘滞表头 Y 偏移(dp)。
    pub fn sticky_header_offset(engine: &FrameEngine, grid_node: NodeId) -> Option<f32> {
        VirtualList::sticky_header_y(engine, grid_node)
    }
    /// 清理已释放槽位并协调表格虚拟窗口回收槽位。
    pub fn reconcile_slots(
        engine: &mut FrameEngine,
        grid_node: NodeId,
        alloc_node: impl FnMut(usize) -> NodeId,
    ) -> Option<Vec<RecycledSlot>> {
        VirtualList::reconcile_slots_with(engine, grid_node, alloc_node)
    }
    /// 启用行多选复选框列并设置已选行集合。
    #[must_use]
    pub fn selectable(mut self, selected_rows: &BTreeSet<usize>) -> Self {
        self.selected_rows = Some(selected_rows.clone());
        self
    }
    /// 设置行复选框点击行动前缀。
    #[must_use]
    pub fn row_select_action_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.row_select_action_prefix = Some(prefix.into());
        self
    }
    /// 切换固定表头视觉分隔样式。
    #[must_use]
    pub fn sticky_header(mut self, sticky: bool) -> Self {
        self.sticky_header = sticky;
        self
    }
    /// 展开为 `Role::Grid` 表格容器(`IconId::Check` 复选标记,实时主题响应)。
    #[must_use]
    pub fn to_element(&self) -> Element {
        let (row_h, cell_py) = if self.compact {
            (28.0, 4.0)
        } else {
            (36.0, 8.0)
        };
        let selectable = self.selected_rows.is_some();
        let mut table = Element::new(Role::Grid, self.name.clone())
            .direction(Direction::Column)
            .radii([8.0; 4])
            .border_role(1.0, ColorRole::Border)
            .fill_role(ColorRole::Background)
            .states(if selectable {
                AxStates::MULTISELECTABLE
            } else {
                AxStates::default()
            })
            .clip();
        let viewport_h = if let Some(h) = self.viewport_height {
            h.max(row_h)
        } else if let Some(w) = self.virtual_window {
            (w.total_height - w.top_spacer - w.bottom_spacer).max(row_h)
        } else {
            (self.rows.len() as f32) * row_h
        };
        let initial_scroll = self
            .initial_scroll_offset
            .or_else(|| self.virtual_window.map(|w| w.top_spacer))
            .map_or(0.0, VirtualList::sanitize_initial_scroll);
        let computed_window = if self.virtual_window.is_some() {
            self.virtual_window
        } else if !self.row_heights.is_empty()
            || self.viewport_height.is_some()
            || self.initial_scroll_offset.is_some()
        {
            let mut win_state = VirtualWindowState::new(self.rows.len(), row_h, viewport_h)
                .with_anchor(VirtualAnchor::Top)
                .with_overscan(1);
            VirtualList::sync_heights(&mut win_state, &self.row_heights);
            VirtualList::apply_initial_scroll(&mut win_state, initial_scroll);
            Some(win_state.window())
        } else {
            None
        };
        let header_div_h = if self.sticky_header { 2.0 } else { 1.0 };
        table.pin_children = true;
        if self.viewport_height.is_some() || self.virtual_window.is_some() {
            // Border-box outer height: rows viewport + header + divider + 1px top/bottom borders.
            table = table.height(viewport_h + row_h + header_div_h + 2.0);
        }
        table.local_state = Some(VirtualList::local_state_spec(
            self.rows.len(),
            row_h,
            viewport_h,
            VirtualAnchor::Top,
            1,
            initial_scroll,
            Arc::clone(&self.row_heights),
            self.sticky_header.then_some(row_h),
        ));
        let mut header = Element::row(0.0)
            .key("header")
            .height(row_h)
            .align(Align::Center)
            .fill_role(if self.sticky_header {
                ColorRole::Elevated
            } else {
                ColorRole::Surface
            });
        if selectable {
            header = header.push(
                Element::new(Role::Generic, "Selection column")
                    .width(32.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .push(
                        Element::new(Role::Generic, "")
                            .width(12.0)
                            .height(12.0)
                            .radii([3.0; 4])
                            .border_role(1.0, ColorRole::Border),
                    ),
            );
        }
        for (col_idx, col_name) in self.columns.iter().enumerate() {
            let ind = match self.sort_col {
                Some((i, true)) if i == col_idx => " ↑",
                Some((i, false)) if i == col_idx => " ↓",
                _ => "",
            };
            let mut h_cell = Element::new(Role::Button, format!("Sort {col_name}"))
                .key(format!("col-{col_idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .width(0.0)
                .min_width(0.0)
                .flex_grow(1.0)
                .padding_xy(10.0, cell_py)
                .push(Text::caption(format!("{col_name}{ind}")).color_role(ColorRole::Text));
            if let Some(ref prefix) = self.sort_action_prefix {
                h_cell = h_cell.action(format!("{prefix}:{col_idx}"));
            }
            header = header.push(h_cell);
        }
        table = table.push(header).push(if self.sticky_header {
            Element::new(Role::Generic, "StickyHeaderDivider")
                .key("header-divider")
                .height(2.0)
                .fill_role(ColorRole::Border)
        } else {
            Divider::horizontal().to_element().key("header-divider")
        });
        let (start, end, top_spacer, bottom_spacer) =
            VirtualList::clamp_window(self.rows.len(), computed_window);
        table = VirtualList::push_spacer(table, "top-spacer", "TopSpacer", top_spacer, true);
        for row_idx in start..end {
            let Some(cells) = self.rows.get(row_idx) else {
                continue;
            };
            let is_sel = self
                .selected_rows
                .as_ref()
                .is_some_and(|set| set.contains(&row_idx));
            let joined = cells.join(" ");
            let row_name = if joined.is_empty() {
                format!("{} row {}", self.name, row_idx + 1)
            } else {
                joined
            };
            let effective_row_h = self
                .row_heights
                .get(row_idx)
                .copied()
                .filter(|h| h.is_finite() && *h > 0.0)
                .unwrap_or(row_h);
            let mut row = Element::new(Role::ListItem, row_name)
                .key(format!("row-{row_idx}"))
                .direction(Direction::Row)
                .align(Align::Center)
                .height(effective_row_h)
                .fill_role(if is_sel {
                    ColorRole::Info
                } else if row_idx % 2 == 1 {
                    ColorRole::Surface
                } else {
                    ColorRole::Background
                })
                .states(if is_sel {
                    AxStates::SELECTED
                } else {
                    AxStates::default()
                });
            if selectable {
                let mut cb_box = Element::new(Role::Generic, "")
                    .width(14.0)
                    .height(14.0)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .radii([3.0; 4])
                    .border_role(
                        1.0,
                        if is_sel {
                            ColorRole::Accent
                        } else {
                            ColorRole::Border
                        },
                    )
                    .fill_role(if is_sel {
                        ColorRole::Accent
                    } else {
                        ColorRole::Background
                    });
                if is_sel {
                    cb_box = cb_box.push(
                        Icon::new(IconId::Check)
                            .size(11.0)
                            .color_role(ColorRole::OnAccent),
                    );
                }
                let mut cb = Element::new(Role::Checkbox, format!("Select row {}", row_idx + 1))
                    .width(32.0)
                    .height(row_h)
                    .align(Align::Center)
                    .justify(Justify::Center)
                    .states(if is_sel {
                        AxStates::CHECKED
                    } else {
                        AxStates::default()
                    })
                    .push(cb_box);
                if let Some(ref prefix) = self.row_select_action_prefix {
                    cb = cb.action(format!("{prefix}:{row_idx}"));
                }
                row = row.push(cb);
            }
            if let Some(ref prefix) = self.row_action_prefix {
                row = row.action(format!("{prefix}:{row_idx}"));
            }
            let fg = if is_sel {
                ColorRole::OnAccent
            } else {
                ColorRole::Text
            };
            for cell_text in cells {
                row = row.push(
                    Element::row(0.0)
                        .align(Align::Center)
                        .width(0.0)
                        .min_width(0.0)
                        .flex_grow(1.0)
                        .padding_xy(10.0, cell_py)
                        .push(Text::caption(cell_text.clone()).color_role(fg)),
                );
            }
            table = table.push(row);
        }
        VirtualList::push_spacer(table, "bottom-spacer", "BottomSpacer", bottom_spacer, true)
    }
}

impl_view_from!(TreeView, DataTable);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::mount::{mount, sync_semantics};
    use forma_layout::Size;

    #[test]
    fn datatable_virtual_window_and_multiselect_emit_bounded_rows_and_ax() {
        let rows: Vec<Vec<String>> = (0..1000)
            .map(|i| vec![format!("Row {i}"), format!("{}ms", i % 99)])
            .collect();
        let mut state =
            forma_design::VirtualWindowState::new(rows.len(), 28.0, 140.0).with_overscan(1);
        state.set_scroll_offset(560.0);
        let win = state.window();
        let mut selected = BTreeSet::new();
        selected.insert(win.start + 1);
        let view: View = DataTable::new("Metrics", ["Name", "Latency"], rows)
            .compact(true)
            .sticky_header(true)
            .virtual_window(&win)
            .selectable(&selected)
            .row_select_action_prefix("sel")
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 640.0,
            height: 400.0,
        });
        let mounted = mount(&mut engine, None, &view).unwrap();
        sync_semantics(&mut engine, &mounted.semantics).unwrap();
        assert!(
            mounted
                .semantics
                .iter()
                .find(|s| s.role == Role::Grid)
                .unwrap()
                .states
                .intersects(AxStates::MULTISELECTABLE)
        );
        let rendered = mounted
            .semantics
            .iter()
            .filter(|s| s.role == Role::ListItem)
            .count();
        assert_eq!(rendered, win.end - win.start);
        assert!(rendered < 20);
        assert_eq!(
            mounted
                .semantics
                .iter()
                .filter(|s| s.role == Role::Checkbox && s.states.intersects(AxStates::CHECKED))
                .count(),
            1
        );
        assert!(
            mounted
                .actions
                .iter()
                .any(|a| a.name == format!("sel:{}", win.start + 1))
        );
        let grid_node = mounted
            .semantics
            .iter()
            .find(|s| s.role == Role::Grid)
            .unwrap()
            .node;
        assert!(
            engine
                .state_store()
                .get(grid_node, &VIRTUAL_WINDOW_STATE_KEY)
                .is_some()
        );
    }

    #[test]
    fn datatable_variable_heights_sticky_clamp_and_boundary_scroll() {
        use crate::mount::unmount;
        use crate::widgets::VIRTUAL_STICKY_HEADER_Y_KEY;

        let heights = vec![28.0, 96.0, 40.0, 64.0, 32.0, 80.0];
        let total: f32 = heights.iter().sum();
        let rows: Vec<Vec<String>> = (0..heights.len())
            .map(|i| vec![format!("Item {i}")])
            .collect();

        // Both sticky_header=true and false must key header and header-divider, and keep spacers.
        for sticky in [true, false] {
            let el = DataTable::new("Vars", ["Name"], rows.clone())
                .sticky_header(sticky)
                .row_heights(heights.clone())
                .viewport_height(100.0)
                .to_element();
            assert_eq!(el.children[0].key_ref(), Some("header"));
            assert_eq!(el.children[1].key_ref(), Some("header-divider"));
            assert!(el.children.iter().all(|c| c.key_ref().is_some()));
            assert!(
                el.children
                    .iter()
                    .any(|c| c.key_ref() == Some("top-spacer"))
            );
            assert!(
                el.children
                    .iter()
                    .any(|c| c.key_ref() == Some("bottom-spacer"))
            );
        }

        // Boundary scroll offsets: <0, past end, NaN, -Inf, +Inf, and empty rows.
        for offset in [
            -100.0,
            999_999.0,
            f32::NAN,
            f32::NEG_INFINITY,
            f32::INFINITY,
        ] {
            let mut engine = FrameEngine::new(Size {
                width: 480.0,
                height: 320.0,
            });
            let view: View = DataTable::new("Vars", ["Name"], rows.clone())
                .sticky_header(true)
                .row_heights(heights.clone())
                .viewport_height(100.0)
                .scroll_offset(offset)
                .into();
            let mounted = mount(&mut engine, None, &view).unwrap();
            let grid = mounted.root;
            let st = engine
                .state_store()
                .get(grid, &VIRTUAL_WINDOW_STATE_KEY)
                .unwrap();
            assert!((st.total_height() - total).abs() < 0.01);
            if offset == f32::INFINITY || offset > total {
                assert!((st.scroll_offset() - (total - 100.0)).abs() < 0.01);
            } else {
                assert_eq!(st.scroll_offset(), 0.0);
            }
            let sticky_y = DataTable::sticky_header_offset(&engine, grid).unwrap();
            assert!(sticky_y.is_finite());
            unmount(&mut engine, mounted).unwrap();
            assert_eq!(engine.table_counts().state_store_entries, 0);
        }

        // Empty list stays safe with finite sticky header offset 0.0.
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let empty_view: View = DataTable::new("Empty", ["Name"], Vec::new())
            .sticky_header(true)
            .viewport_height(120.0)
            .into();
        let mounted = mount(&mut engine, None, &empty_view).unwrap();
        assert_eq!(
            engine
                .state_store()
                .get(mounted.root, &VIRTUAL_STICKY_HEADER_Y_KEY)
                .copied(),
            Some(0.0)
        );
        assert!(
            DataTable::reconcile_slots(&mut engine, mounted.root, |_| mounted.root)
                .unwrap()
                .is_empty()
        );
        unmount(&mut engine, mounted).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);

        // Precedence: when both virtual_window and row_heights are set, virtual_window drives
        // rendered slice/spacers while row_heights still populates FenwickHeights.
        let mut vw_state = forma_design::VirtualWindowState::new(rows.len(), 36.0, 72.0);
        vw_state.set_scroll_offset(36.0);
        let explicit_win = vw_state.window();
        let prec_view: View = DataTable::new("Precedence", ["Name"], rows.clone())
            .row_heights(heights.clone())
            .virtual_window(&explicit_win)
            .into();
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let mut mounted = mount(&mut engine, None, &prec_view).unwrap();
        let rendered_rows = mounted
            .semantics
            .iter()
            .filter(|s| s.role == Role::ListItem)
            .count();
        assert_eq!(rendered_rows, explicit_win.end - explicit_win.start);
        assert!(
            (engine
                .state_store()
                .get(mounted.root, &VIRTUAL_WINDOW_STATE_KEY)
                .unwrap()
                .total_height()
                - total)
                .abs()
                < 0.01
        );

        // Unchanged row_heights must NOT replay on update() (engine-side record_row_height survives).
        let updated_total =
            DataTable::record_row_height(&mut engine, mounted.root, 0, 128.0).unwrap();
        assert!((updated_total - (total + 100.0)).abs() < 0.01);
        crate::mount::update(&mut engine, &mut mounted, &prec_view).unwrap();
        assert!(
            (engine
                .state_store()
                .get(mounted.root, &VIRTUAL_WINDOW_STATE_KEY)
                .unwrap()
                .total_height()
                - updated_total)
                .abs()
                < 0.01
        );
        unmount(&mut engine, mounted).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);
    }

    #[test]
    fn sticky_header_offset_applied() {
        use crate::mount::{unmount, update};
        use crate::widgets::VIRTUAL_STICKY_HEADER_Y_KEY;
        use forma_design::clamp_sticky_header_y;
        use forma_kernel::ReactiveGraph;
        let row_h = 28.0_f32;
        let heights = vec![24.0, 48.0, 36.0, 60.0, 44.0, 52.0, 40.0, 56.0];
        let total: f32 = heights.iter().sum();
        let viewport_h = 96.0_f32;
        let rows: Vec<Vec<String>> = (0..heights.len())
            .map(|i| vec![format!("Row {i}")])
            .collect();
        let build = |sticky: bool, offset: f32| -> View {
            DataTable::new("StickyTable", ["Name"], rows.clone())
                .compact(true)
                .sticky_header(sticky)
                .row_heights(heights.clone())
                .viewport_height(viewport_h)
                .scroll_offset(offset)
                .into()
        };
        let graph = ReactiveGraph::new();

        // 1. Direct mount across valid & boundary scroll offsets.
        for offset in [
            0.0_f32,
            120.0,
            total - viewport_h,
            999_999.0,
            -50.0,
            f32::NAN,
            f32::INFINITY,
        ] {
            let mut engine = FrameEngine::new(Size {
                width: 480.0,
                height: 320.0,
            });
            let mounted = mount(&mut engine, None, &build(true, offset)).unwrap();
            engine.tick(&graph, mounted.root).unwrap();
            let grid = mounted.root;
            let children = engine.tree().children(grid).unwrap();
            let header = children
                .iter()
                .copied()
                .find(|&n| mounted.key_of_node(n) == Some("header"))
                .expect("header child");
            let divider = children
                .iter()
                .copied()
                .find(|&n| mounted.key_of_node(n) == Some("header-divider"))
                .expect("header-divider child");
            let st = engine
                .state_store()
                .get(grid, &VIRTUAL_WINDOW_STATE_KEY)
                .unwrap();
            let expected = clamp_sticky_header_y(0.0, st.scroll_offset(), total, row_h);
            let stored = DataTable::sticky_header_offset(&engine, grid).unwrap();
            assert!((stored - expected).abs() < 0.01, "offset={offset}");
            assert!(stored.is_finite());

            let border_top = engine.cache().final_layout(grid).unwrap().border.top;
            let table_world_y = engine.world_rect(grid).unwrap().y;
            let header_layout = engine.cache().final_layout(header).unwrap();
            let header_y = header_layout.location.y;
            let divider_y = engine.cache().final_layout(divider).unwrap().location.y;
            let header_world_y = engine.world_rect(header).unwrap().y;
            let divider_world_y = engine.world_rect(divider).unwrap().y;
            assert!(
                (engine.scroll_offset(grid) - st.scroll_offset()).abs() < 0.01,
                "offset={offset}: expected container scroll_offset={}, got {}",
                st.scroll_offset(),
                engine.scroll_offset(grid)
            );
            assert!(
                (header_layout.size.height - row_h).abs() < 0.01,
                "offset={offset}: header squished to {}",
                header_layout.size.height
            );
            assert!(
                (header_y - (border_top + stored)).abs() < 0.01,
                "offset={offset}: expected header_y={}, got {header_y}",
                border_top + stored
            );
            assert!(
                (divider_y - (border_top + row_h + stored)).abs() < 0.01,
                "offset={offset}: expected divider_y={}, got {divider_y}",
                border_top + row_h + stored
            );
            assert!(
                (header_world_y - (table_world_y + border_top)).abs() < 0.01,
                "offset={offset}: expected header world_y={}, got {header_world_y}",
                table_world_y + border_top
            );
            assert!(
                (divider_world_y - (table_world_y + border_top + row_h)).abs() < 0.01,
                "offset={offset}: expected divider world_y={}, got {divider_world_y}",
                table_world_y + border_top + row_h
            );
            assert_eq!(engine.z_index(header), Some(1));
            assert_eq!(engine.z_index(divider), Some(1));
            unmount(&mut engine, mounted).unwrap();
            assert_eq!(engine.table_counts().state_store_entries, 0);
        }

        // 2. Live scroll_by (without update), update(), and disabling sticky_header.
        let mut engine = FrameEngine::new(Size {
            width: 480.0,
            height: 320.0,
        });
        let mut mounted = mount(&mut engine, None, &build(true, 0.0)).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        let grid = mounted.root;
        let children = engine.tree().children(grid).unwrap();
        let header = children
            .iter()
            .copied()
            .find(|&n| mounted.key_of_node(n) == Some("header"))
            .unwrap();
        let border_top = engine.cache().final_layout(grid).unwrap().border.top;
        let table_world_y = engine.world_rect(grid).unwrap().y;
        assert!(
            (engine.cache().final_layout(header).unwrap().location.y - border_top).abs() < 0.01
        );

        DataTable::scroll_by(&mut engine, grid, 120.0);
        engine.tick(&graph, mounted.root).unwrap();
        assert_eq!(DataTable::sticky_header_offset(&engine, grid), Some(120.0));
        assert!((engine.scroll_offset(grid) - 120.0).abs() < 0.01);
        assert!(
            (engine.cache().final_layout(header).unwrap().location.y - (border_top + 120.0)).abs()
                < 0.01
        );
        assert!((engine.world_rect(header).unwrap().y - (table_world_y + border_top)).abs() < 0.01);

        let max_scroll = total - viewport_h;
        DataTable::scroll_by(&mut engine, grid, 5000.0);
        update(&mut engine, &mut mounted, &build(true, max_scroll)).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        assert!(
            (DataTable::sticky_header_offset(&engine, grid).unwrap() - max_scroll).abs() < 0.01
        );
        assert!((engine.scroll_offset(grid) - max_scroll).abs() < 0.01);
        assert!(
            (engine.cache().final_layout(header).unwrap().location.y - (border_top + max_scroll))
                .abs()
                < 0.01
        );
        assert!((engine.world_rect(header).unwrap().y - (table_world_y + border_top)).abs() < 0.01);
        // Verify data rows are shifted by scroll_offset without double-offsetting against top-spacer.
        let last_row = engine
            .tree()
            .children(grid)
            .unwrap()
            .into_iter()
            .find(|&n| mounted.key_of_node(n) == Some("row-7"))
            .expect("row-7 visible at bottom");
        let row7_content_y: f32 = heights[..7].iter().sum();
        let expected_row7_world_y =
            table_world_y + border_top + row_h + 2.0 + row7_content_y - max_scroll;
        assert!(
            (engine.world_rect(last_row).unwrap().y - expected_row7_world_y).abs() < 0.01,
            "expected row-7 world_y={expected_row7_world_y}, got {}",
            engine.world_rect(last_row).unwrap().y
        );

        // Turning sticky_header off clears VIRTUAL_STICKY_HEADER_Y_KEY, offset, and z_index.
        update(&mut engine, &mut mounted, &build(false, 0.0)).unwrap();
        engine.tick(&graph, mounted.root).unwrap();
        assert_eq!(
            engine
                .state_store()
                .get(grid, &VIRTUAL_STICKY_HEADER_Y_KEY)
                .copied(),
            None
        );
        assert!(
            (engine.cache().final_layout(header).unwrap().location.y - border_top).abs() < 0.01
        );
        assert_eq!(engine.z_index(header), None);

        unmount(&mut engine, mounted).unwrap();
        assert_eq!(engine.table_counts().state_store_entries, 0);
    }
}

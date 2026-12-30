//! 场景图聚合(`SceneGraph`, SPEC-02-R2.1):唯一节点树 + 样式 + 文本载荷 + 动作意图。
//!
//! 所有结构/样式/文本变更均经过本模块并精确置位 `DirtyFlags` 与布局/绘制脏标,
//! 避免全表 FNV 指纹哈希。

use forma_kernel::{ActionIntent, DirtyFlags, FormaError, InsertPos, NodeArena, NodeId, NodeTable};
use forma_layout::{LeafSpan, LeafText, LeafTextDirection, Style, StyleTable};

/// 场景图聚合根内部组件:独占节点树与挂载于节点的结构数据。
#[derive(Default)]
pub(crate) struct SceneGraph {
    /// 保留树 SSOT(§4.3)。
    pub(crate) tree: NodeArena,
    /// 布局样式表(`NodeId → taffy::Style`)。
    pub(crate) styles: StyleTable,
    /// 叶子文本载荷表。
    pub(crate) leaf_texts: NodeTable<LeafText>,
    /// 节点动作意图表(EI-07)。
    pub(crate) action_intents: NodeTable<ActionIntent>,
    /// 节点绘制层级表(同父兄弟按升序绘制,未设置视为 `0`)。
    pub(crate) z_indices: NodeTable<i16>,
    /// 节点行宽字符上限表(`EI-03`,布局阶段钳制 `max_size.width`)。
    pub(crate) content_clamps: NodeTable<u16>,
    /// 需要全树重排(结构变更、视口/字体倍率变更、显式失效)。
    pub(crate) full_layout_dirty: bool,
    /// 需局部失效并向上传播至祖先链的布局脏节点。
    pub(crate) dirty_layout_nodes: NodeTable<()>,
    /// 需重绘场景(颜色/材质/焦点/文本/滚动/过渡等变化)。
    pub(crate) paint_dirty: bool,
    /// 需重建 `GeometryIndex` 与字形(布局/滚动/过渡变化)。
    pub(crate) geometry_dirty: bool,
    /// 上一次观察到的树结构修订号(检测仅读调用或历史直写兼容性)。
    last_tree_revision: u64,
}

impl SceneGraph {
    pub(crate) fn new() -> Self {
        Self {
            full_layout_dirty: true,
            paint_dirty: true,
            geometry_dirty: true,
            ..Self::default()
        }
    }

    /// 创建节点并标记全树布局与绘制脏。
    pub(crate) fn create_node(&mut self) -> NodeId {
        let id = self.tree.create_node();
        self.mark_structure_dirty();
        id
    }

    /// 插入子节点;失败时保持树结构不变。
    pub(crate) fn insert_child(
        &mut self,
        parent: NodeId,
        child: NodeId,
        pos: InsertPos,
    ) -> Result<(), FormaError> {
        self.tree.insert_child(parent, child, pos)?;
        let _ = self.tree.propagate_dirty(parent, DirtyFlags::LAYOUT);
        self.mark_structure_dirty();
        Ok(())
    }

    /// 从父链摘除节点(不销毁节点本身)。
    pub(crate) fn detach(&mut self, id: NodeId) -> Result<(), FormaError> {
        self.tree.detach(id)?;
        self.mark_structure_dirty();
        Ok(())
    }

    /// 迭代收集包含 `root` 在内的完整子树(在树仍可遍历时调用)。
    pub(crate) fn collect_subtree(&self, root: NodeId) -> Result<Vec<NodeId>, FormaError> {
        self.tree.flags(root)?;
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            out.push(node);
            if let Ok(children) = self.tree.children(node) {
                stack.extend(children);
            }
        }
        Ok(out)
    }

    /// 移除场景图自身持有的节点数据并销毁内核子树。
    pub(crate) fn remove_subtree_nodes(
        &mut self,
        root: NodeId,
        collected: &[NodeId],
    ) -> Result<(), FormaError> {
        for node in collected {
            self.styles.remove(*node);
            self.leaf_texts.remove(*node);
            self.action_intents.remove(*node);
            self.z_indices.remove(*node);
            self.content_clamps.remove(*node);
            self.dirty_layout_nodes.remove(*node);
        }
        let _ = self.tree.remove_subtree(root)?;
        self.mark_structure_dirty();
        Ok(())
    }

    /// 写入节点布局样式并精确置位 `LAYOUT` / `PAINT` 脏标。
    pub(crate) fn set_style(&mut self, node: NodeId, style: Style) -> Result<(), FormaError> {
        self.tree.flags(node)?;
        self.styles.insert(node, style);
        self.mark_layout_node_dirty(node);
        Ok(())
    }

    /// 原地修改节点布局样式并精确置位 `LAYOUT` / `PAINT` 脏标。
    pub(crate) fn set_style_mut(
        &mut self,
        node: NodeId,
        mutate: impl FnOnce(&mut Style),
    ) -> Result<(), FormaError> {
        self.tree.flags(node)?;
        if let Some(entry) = self.styles.get_mut(node) {
            mutate(entry);
        } else {
            let mut style = Style::default();
            mutate(&mut style);
            self.styles.insert(node, style);
        }
        self.mark_layout_node_dirty(node);
        Ok(())
    }

    /// 设置或清除节点动作意图。
    pub(crate) fn set_action_intent(
        &mut self,
        node: NodeId,
        intent: Option<ActionIntent>,
    ) -> Result<(), FormaError> {
        self.tree.flags(node)?;
        match intent {
            Some(intent) => {
                self.action_intents.insert(node, intent);
            }
            None => {
                self.action_intents.remove(node);
            }
        }
        let _ = self.tree.set_flags(node, DirtyFlags::SEMANTICS);
        Ok(())
    }

    /// 设置叶子是否多行编辑(文本 M8.4:P0 Enter 插入硬换行而非激活)。
    pub(crate) fn set_leaf_multiline(&mut self, node: NodeId, multiline: bool) {
        if let Some(leaf) = self.leaf_texts.get_mut(node)
            && leaf.multiline != multiline
        {
            leaf.multiline = multiline;
            self.paint_dirty = true;
        }
    }

    /// 设置富文本叶子载荷,保留既有 `multiline` 与排版样式属性(SPEC-02-R2.5)。
    ///
    /// 当文本内容**或**富文本 `spans` 发生外部替换时返回 `true`,供上层清理过期编辑历史。
    pub(crate) fn set_leaf_rich_text(
        &mut self,
        node: NodeId,
        content: String,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
        spans: Vec<LeafSpan>,
    ) -> bool {
        let (
            changed,
            multiline,
            align,
            overflow,
            max_lines,
            italic,
            font_family,
            scale_factor,
            direction,
            locale,
        ) = match self.leaf_texts.get(node) {
            Some(existing) => (
                existing.content != content || existing.spans != spans,
                existing.multiline,
                existing.align,
                existing.overflow,
                existing.max_lines,
                existing.italic,
                existing.font_family.clone(),
                existing.scale_factor,
                existing.direction,
                existing.locale.clone(),
            ),
            None => (
                true,
                false,
                forma_layout::LeafTextAlign::Start,
                forma_layout::LeafTextOverflow::Clip,
                None,
                false,
                forma_layout::LeafFontFamily::EmbeddedNotoSans,
                1.0,
                LeafTextDirection::Auto,
                None,
            ),
        };
        self.leaf_texts.insert(
            node,
            LeafText {
                content,
                font_size,
                weight,
                line_height_px,
                spans,
                multiline,
                align,
                overflow,
                max_lines,
                italic,
                font_family,
                scale_factor,
                direction,
                locale,
            },
        );
        self.mark_layout_node_dirty(node);
        let _ = self.tree.propagate_dirty(node, DirtyFlags::TEXT);
        changed
    }

    /// 标记单个节点的布局、几何与绘制失效(用于局部脏传播与 Taffy 缓存剪枝)。
    pub(crate) fn mark_layout_node_dirty(&mut self, node: NodeId) {
        self.dirty_layout_nodes.insert(node, ());
        self.geometry_dirty = true;
        self.paint_dirty = true;
        let _ = self.tree.propagate_dirty(node, DirtyFlags::LAYOUT);
    }

    /// 标记整棵树布局、几何与绘制失效。
    pub(crate) fn mark_structure_dirty(&mut self) {
        self.full_layout_dirty = true;
        self.geometry_dirty = true;
        self.paint_dirty = true;
        self.last_tree_revision = self.tree.revision();
    }

    /// 检测树修订号是否在未经过 `SceneGraph` 包装方法时被改变。
    pub(crate) fn sync_tree_revision(&mut self) {
        let rev = self.tree.revision();
        if rev != self.last_tree_revision {
            self.last_tree_revision = rev;
            self.full_layout_dirty = true;
            self.geometry_dirty = true;
            self.paint_dirty = true;
        }
    }

    /// 原子消费本帧的布局脏状态,返回 `(是否需要全树重排, 局部脏根节点列表)`。
    pub(crate) fn take_layout_dirty(&mut self) -> (bool, Vec<NodeId>) {
        self.sync_tree_revision();
        let full = self.full_layout_dirty;
        self.full_layout_dirty = false;
        let dirty = self.dirty_layout_nodes.keys();
        self.dirty_layout_nodes.clear();
        (full, dirty)
    }

    /// 标记仅几何/字形/绘制失效(不触发布局)。
    pub(crate) fn mark_geometry_dirty(&mut self) {
        self.geometry_dirty = true;
        self.paint_dirty = true;
    }

    /// 标记仅绘制失效(不触发布局与几何)。
    pub(crate) fn mark_paint_dirty(&mut self) {
        self.paint_dirty = true;
    }
}

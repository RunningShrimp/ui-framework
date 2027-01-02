//! 文本/字形缓存、场景图与无障碍/事件总线/后端命令以及视觉主题门面。

use forma_design::{BoxShadowSpec, FocusRingSpec, SafeAreaInsets};
use forma_kernel::{
    ActionIntent, AdaptiveEnvironment, AxRelation, AxStates, ColorRole, DirtyFlags, DispatchReport,
    EnvironmentSignal, EventPhase, EventType, FoldPosture, FormaError, InputSource, InsertPos, Key,
    LAYOUT_HYSTERESIS_DP, ListenerId, NodeId, NodeTable, PixelBuffer, Rect, RenderBackend,
    ResolvedMaterial, ResolvedTokenSet, Role, Stroke, SurfaceRole, TreeUpdate, UiEvent,
};
use forma_layout::{LeafSpan, Size, Style};

use super::FrameEngine;
use crate::bridge::{text_spans_at_scale, text_spec_at_scale};
use crate::modifier::{
    CursorKind, LiveRegion, ModifierOp, ModifierTransition, RadiusSpec, VisualStateSelector,
};
use crate::paint::CustomPaint;
use crate::text_edit::{CachedGlyphRun, CachedSpanKey, GlyphCacheKey};
use crate::visual::NodeTokenInfo;

/// Resolve physical `(top, right, bottom, left)` root insets merging `safe_area` with any active
/// foldable hinge crease (`SPEC-V4-04-R5`).
///
/// Hardware `left`/`right` edges and interior vertical-hinge tie-breaking always use physical
/// screen coordinates (never mirrored under `LayoutDirection::Rtl`).
#[must_use]
pub fn resolve_effective_root_insets(
    safe_area: SafeAreaInsets,
    posture: FoldPosture,
    viewport: Size<f32>,
) -> SafeAreaInsets {
    let sanitize = |v: f32| if v.is_finite() && v > 0.0 { v } else { 0.0 };
    let mut out = SafeAreaInsets {
        top: sanitize(safe_area.top),
        right: sanitize(safe_area.right),
        bottom: sanitize(safe_area.bottom),
        left: sanitize(safe_area.left),
    };
    let Some(hinge) = posture.effective_hinge_rect(viewport.width, viewport.height) else {
        return out;
    };
    const EDGE_EPS: f32 = 0.5;
    if hinge.height >= hinge.width {
        if hinge.x <= EDGE_EPS && hinge.x + hinge.width < viewport.width - EDGE_EPS {
            out.left = out.left.max(hinge.x + hinge.width);
        } else if hinge.x + hinge.width >= viewport.width - EDGE_EPS && hinge.x > EDGE_EPS {
            out.right = out.right.max(viewport.width - hinge.x);
        } else {
            let leading_usable = (hinge.x - out.left).max(0.0);
            let trailing_usable = ((viewport.width - out.right) - (hinge.x + hinge.width)).max(0.0);
            if leading_usable >= trailing_usable {
                out.right = out.right.max(viewport.width - hinge.x);
            } else {
                out.left = out.left.max(hinge.x + hinge.width);
            }
        }
    } else if hinge.y <= EDGE_EPS && hinge.y + hinge.height < viewport.height - EDGE_EPS {
        out.top = out.top.max(hinge.y + hinge.height);
    } else if hinge.y + hinge.height >= viewport.height - EDGE_EPS && hinge.y > EDGE_EPS {
        out.bottom = out.bottom.max(viewport.height - hinge.y);
    } else {
        let top_usable = (hinge.y - out.top).max(0.0);
        let bottom_usable = ((viewport.height - out.bottom) - (hinge.y + hinge.height)).max(0.0);
        if top_usable >= bottom_usable {
            out.bottom = out.bottom.max(viewport.height - hinge.y);
        } else {
            out.top = out.top.max(hinge.y + hinge.height);
        }
    }
    out
}

impl FrameEngine {
    // -----------------------------------------------------------------------
    // 场景图 / 树结构变更命令(自动维护 DirtyFlags 与原子卸载)
    // -----------------------------------------------------------------------

    /// 创建节点。
    pub fn create_node(&mut self) -> NodeId {
        self.scene.create_node()
    }

    /// 在允许树结构变更的相位内创建节点(P3–P7 返回 `GuardViolation`)。
    pub fn try_create_node(&mut self) -> Result<NodeId, FormaError> {
        self.scheduler.check_tree_mutation()?;
        Ok(self.scene.create_node())
    }

    /// 插入子节点。
    pub fn insert_child(
        &mut self,
        parent: NodeId,
        child: NodeId,
        pos: InsertPos,
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.insert_child(parent, child, pos)
    }

    /// 摘除节点(保留节点本身与子树)。
    pub fn detach_node(&mut self, id: NodeId) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.detach(id)
    }

    /// 原子卸载整棵子树(含 `root`, `SPEC-02-AC1`)。
    pub fn unmount_subtree(&mut self, root: NodeId) -> Result<usize, FormaError> {
        self.scheduler.check_tree_mutation()?;
        let collected = self.scene.collect_subtree(root)?;
        let count = collected.len();
        let mut removed = NodeTable::new();
        for &node in &collected {
            removed.insert(node, ());
        }
        let mut protected_removed = false;
        let current_focus = self.ax.focus();
        for &node in &collected {
            self.visual.remove_node(node);
            self.motion.remove_node(node);
            self.editor.remove_node(node);
            self.state_store.remove_all_for_node(node);
            self.cache.remove_node(node);
            self.command_handlers.remove(node);
            self.cursors.remove(node);
            self.focusables.remove(node);
            self.focus_orders.remove(node);
            self.node_transitions.remove(node);
            self.when_states.remove(node);
            let _ = self.ax.unregister(node);
            // Also drop pre-registration metadata if this node was never passed to register_ax.
            self.ax.clear_node_metadata(node);
            self.bus.remove_node_listeners(node);
            self.input.clear_if_captured(node);
            if current_focus == Some(node) {
                let _ = self.ax.set_focus(None);
            }
            if self.protected_nodes.remove(node).is_some() {
                protected_removed = true;
            }
        }
        self.geometry.remove_nodes(&collected, &removed);
        if protected_removed {
            self.bus.disarm_approval_shield();
            if !self.protected_nodes.is_empty() {
                self.bus.arm_approval_shield(self.protected_nodes.keys());
            }
        }
        if self
            .last_pointer_hit
            .is_some_and(|hit| removed.get(hit).is_some())
        {
            self.last_pointer_hit = None;
            self.active_cursor = CursorKind::Default;
        }
        if self
            .last_layout_root
            .is_some_and(|r| removed.get(r).is_some())
        {
            self.last_layout_root = None;
        }
        if self
            .last_geometry_root
            .is_some_and(|r| removed.get(r).is_some())
        {
            self.last_geometry_root = None;
        }
        if self
            .last_scene_root
            .is_some_and(|r| removed.get(r).is_some())
        {
            self.last_scene_root = None;
            self.has_valid_scene = false;
            self.last_scene = None;
        }
        let top_trap_removed = self
            .focus_trap_stack
            .last()
            .is_some_and(|(trap, _)| removed.get(*trap).is_some());
        let focus_cleared_by_unmount = current_focus.is_some_and(|f| removed.get(f).is_some());
        let mut restored_focus: Option<NodeId> = None;
        if top_trap_removed {
            // 连续卸载栈顶焦点陷阱时,取最外层被弹出陷阱保存的打开前焦点。
            while let Some((trap, saved)) = self.focus_trap_stack.last().copied() {
                if removed.get(trap).is_some() {
                    self.focus_trap_stack.pop();
                    restored_focus = saved;
                } else {
                    break;
                }
            }
        }
        self.focus_trap_stack
            .retain(|(trap, _)| removed.get(*trap).is_none());
        if top_trap_removed
            && (focus_cleared_by_unmount || self.ax.focus().is_none())
            && let Some(saved) = restored_focus
            && removed.get(saved).is_none()
            && self.ax.is_registered(saved)
        {
            let _ = self.ax.set_focus(Some(saved));
        }
        self.overlay_stack.retain_mut(|entry| {
            if removed.get(entry.node).is_some() {
                return false;
            }
            if entry.anchor.is_some_and(|a| removed.get(a).is_some()) {
                entry.anchor = None;
            }
            true
        });
        self.trapped_overlay_nodes
            .retain(|node, _| removed.get(node).is_none());
        // 清理已卸载节点的积压手势结果与指针按键事件,防止调用方拿到悬垂 NodeId。
        self.pending_gesture_outcomes
            .retain(|outcome| removed.get(outcome.node()).is_none());
        self.pending_pointer_buttons
            .retain(|(hit, _, _, _)| hit.is_none_or(|n| removed.get(n).is_none()));
        self.scene.remove_subtree_nodes(root, &collected)?;
        Ok(count)
    }

    /// 显式标记节点脏位并同步引擎脏状态。
    pub fn mark_node_dirty(&mut self, node: NodeId, flags: DirtyFlags) -> Result<(), FormaError> {
        self.scene.tree.propagate_dirty(node, flags)?;
        if flags.intersects(DirtyFlags::LAYOUT | DirtyFlags::TEXT) {
            self.scene.mark_layout_node_dirty(node);
        } else if flags.intersects(DirtyFlags::TRANSFORM_ONLY) {
            self.scene.mark_geometry_dirty();
        } else if flags.intersects(DirtyFlags::PAINT) {
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    /// 设置节点布局样式并精确置位脏标。
    pub fn set_style(&mut self, node: NodeId, style: Style) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.set_style(node, style)
    }

    /// 原地修改节点布局样式并精确置位脏标。
    pub fn set_style_mut(
        &mut self,
        node: NodeId,
        mutate: impl FnOnce(&mut Style),
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.scene.set_style_mut(node, mutate)
    }

    /// 移除节点布局样式。
    pub fn remove_style(&mut self, node: NodeId) {
        if self.scene.styles.remove(node).is_some() {
            self.scene.mark_layout_node_dirty(node);
        }
    }

    /// 清空布局缓存表并标记全树重排。
    pub fn clear_layout_cache(&mut self) {
        self.cache.clear();
        self.scene.mark_structure_dirty();
    }

    /// 显式标记布局输入失效(全树重排)。
    pub fn invalidate_layout(&mut self) {
        self.scene.mark_structure_dirty();
    }

    /// 设置或清除节点动作意图。
    pub fn set_action_intent(
        &mut self,
        node: NodeId,
        intent: Option<ActionIntent>,
    ) -> Result<(), FormaError> {
        self.scene.set_action_intent(node, intent)
    }

    /// 设置节点自身不透明度(`[0.0, 1.0]`;非有限值忽略,`1.0` 移除稀疏项)。
    pub fn set_opacity(&mut self, node: NodeId, opacity: f32) {
        if self.visual.set_opacity(node, opacity) {
            self.scene.mark_geometry_dirty();
            self.scene.mark_paint_dirty();
        }
    }

    /// 查询节点自身不透明度(默认 `1.0`)。
    #[must_use]
    pub fn opacity(&self, node: NodeId) -> f32 {
        self.visual.node_opacity(node)
    }

    /// 设置或清除节点同父绘制层级(`z_index`,未设置视为 `0`)。
    pub fn set_z_index(&mut self, node: NodeId, z_index: Option<i16>) {
        let changed = match z_index {
            Some(z) => self.scene.z_indices.insert(node, z) != Some(z),
            None => self.scene.z_indices.remove(node).is_some(),
        };
        if changed {
            self.scene.mark_geometry_dirty();
            self.scene.mark_paint_dirty();
        }
    }

    /// 查询节点显式绘制层级(`z_index`)。
    #[must_use]
    pub fn z_index(&self, node: NodeId) -> Option<i16> {
        self.scene.z_indices.get(node).copied()
    }

    /// 设置或清除节点行宽字符上限(`EI-03`,布局阶段钳制 `max_size.width`)。
    pub fn set_content_clamp_ch(&mut self, node: NodeId, max_ch: Option<u16>) {
        let changed = match max_ch {
            Some(ch) => self.scene.content_clamps.insert(node, ch) != Some(ch),
            None => self.scene.content_clamps.remove(node).is_some(),
        };
        if changed {
            self.scene.mark_layout_node_dirty(node);
        }
    }

    /// 查询节点行宽字符上限(`content_clamp_ch`)。
    #[must_use]
    pub fn content_clamp_ch(&self, node: NodeId) -> Option<u16> {
        self.scene.content_clamps.get(node).copied()
    }

    /// 设置或清除节点指针光标形状。
    pub fn set_cursor(&mut self, node: NodeId, cursor: Option<CursorKind>) {
        match cursor {
            Some(c) => {
                self.cursors.insert(node, c);
            }
            None => {
                self.cursors.remove(node);
            }
        }
        if let Some(hit) = self.last_pointer_hit
            && self.is_node_within_subtree(hit, node)
        {
            self.active_cursor = self.effective_cursor(hit);
        }
    }

    /// 查询节点自身显式光标形状。
    #[must_use]
    pub fn cursor(&self, node: NodeId) -> Option<CursorKind> {
        self.cursors.get(node).copied()
    }

    /// 沿节点向祖先链解析生效光标形状(未声明时回退 [`CursorKind::Default`])。
    #[must_use]
    pub fn effective_cursor(&self, node: NodeId) -> CursorKind {
        let mut cursor = Some(node);
        while let Some(cur) = cursor {
            if let Some(kind) = self.cursors.get(cur).copied() {
                return kind;
            }
            cursor = self.scene.tree.parent(cur).ok().flatten();
        }
        CursorKind::Default
    }

    /// 设置或清除节点显式可聚焦覆盖(`None` 回退至 `Role::is_interactive()`)。
    pub fn set_focusable(&mut self, node: NodeId, focusable: Option<bool>) {
        match focusable {
            Some(flag) => {
                self.focusables.insert(node, flag);
            }
            None => {
                self.focusables.remove(node);
            }
        }
    }

    /// 查询节点显式可聚焦覆盖。
    #[must_use]
    pub fn focusable(&self, node: NodeId) -> Option<bool> {
        self.focusables.get(node).copied()
    }

    /// 设置或清除节点 Tab 焦点顺序权重(升序排列,未设置视为 `0`)。
    pub fn set_focus_order(&mut self, node: NodeId, order: Option<i16>) {
        match order {
            Some(weight) => {
                self.focus_orders.insert(node, weight);
            }
            None => {
                self.focus_orders.remove(node);
            }
        }
    }

    /// 查询节点 Tab 焦点顺序权重。
    #[must_use]
    pub fn focus_order(&self, node: NodeId) -> Option<i16> {
        self.focus_orders.get(node).copied()
    }

    /// 设置或清除节点无障碍实时播报策略(`ax_live`)。
    pub fn set_ax_live(&mut self, node: NodeId, live: Option<LiveRegion>) {
        if self.ax.set_live_region(node, live) {
            let _ = self.scene.tree.set_flags(node, DirtyFlags::SEMANTICS);
        }
    }

    /// 查询节点无障碍实时播报策略。
    #[must_use]
    pub fn ax_live(&self, node: NodeId) -> Option<LiveRegion> {
        self.ax.live_region_opt(node)
    }

    /// 查询全部已配置 `ax_live` 的 `(NodeId, LiveRegion)` 列表(无借用生命周期)。
    #[must_use]
    pub fn ax_live_entries(&self) -> Vec<(NodeId, LiveRegion)> {
        self.ax.live_region_entries()
    }

    /// 设置节点声明式过渡列表(空列表自动移除稀疏项)。
    pub fn set_transitions(&mut self, node: NodeId, transitions: Vec<ModifierTransition>) {
        if transitions.is_empty() {
            self.node_transitions.remove(node);
        } else {
            self.node_transitions.insert(node, transitions);
        }
    }

    /// 查询节点声明式过渡列表(owned 副本)。
    #[must_use]
    pub fn transitions(&self, node: NodeId) -> Vec<ModifierTransition> {
        self.node_transitions.get(node).cloned().unwrap_or_default()
    }

    /// 设置节点条件视觉状态覆盖列表(空列表自动移除稀疏项)。
    pub fn set_when_state(
        &mut self,
        node: NodeId,
        rules: Vec<(VisualStateSelector, Vec<ModifierOp>)>,
    ) {
        if rules.is_empty() {
            if self.when_states.remove(node).is_some() {
                self.scene.mark_paint_dirty();
            }
        } else {
            self.when_states.insert(node, rules);
            self.scene.mark_paint_dirty();
        }
    }

    /// 查询节点条件视觉状态覆盖列表(owned 副本)。
    #[must_use]
    pub fn when_state(&self, node: NodeId) -> Vec<(VisualStateSelector, Vec<ModifierOp>)> {
        self.when_states.get(node).cloned().unwrap_or_default()
    }

    /// 返回节点当前由无障碍/焦点状态推导出的活跃视觉状态选择器。
    ///
    /// 当前仅实时跟踪 `Focused`、`Disabled`、`Selected`、`Checked`；
    /// `Hovered`、`Pressed`、`Error` 暂不由 `FrameEngine` 维护，通过
    /// `UiCommandExecutor::unapplied_modifiers` 报告 `"when_state"`。
    #[must_use]
    pub fn active_visual_states(&self, node: NodeId) -> Vec<VisualStateSelector> {
        let mut active = Vec::new();
        if self.ax.focus() == Some(node) {
            active.push(VisualStateSelector::Focused);
        }
        if let Ok(states) = self.ax.states(node) {
            if states.intersects(AxStates::DISABLED) {
                active.push(VisualStateSelector::Disabled);
            }
            if states.intersects(AxStates::SELECTED) {
                active.push(VisualStateSelector::Selected);
            }
            if states.intersects(AxStates::CHECKED) {
                active.push(VisualStateSelector::Checked);
            }
        }
        active
    }

    /// 按声明序解析节点在指定活跃视觉状态集合下命中的修饰操作。
    #[must_use]
    pub fn resolve_when_state_ops(
        &self,
        node: NodeId,
        active: &[VisualStateSelector],
    ) -> Vec<ModifierOp> {
        let Some(rules) = self.when_states.get(node) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (selector, ops) in rules {
            if active.contains(selector) {
                out.extend(ops.iter().cloned());
            }
        }
        out
    }

    /// 判断节点 `when_state` 规则中是否包含当前 `FrameEngine` 尚未实时支持的选择器或操作。
    ///
    /// 必须与 `engine/paint.rs::record_node_items` 实时消费集合保持一致。
    #[must_use]
    pub(crate) fn when_state_has_unbacked(
        rules: &[(VisualStateSelector, Vec<ModifierOp>)],
    ) -> bool {
        rules.iter().any(|(selector, ops)| {
            let backed_selector = matches!(
                selector,
                VisualStateSelector::Focused
                    | VisualStateSelector::Disabled
                    | VisualStateSelector::Selected
                    | VisualStateSelector::Checked
            );
            !backed_selector
                || ops.iter().any(|op| {
                    !matches!(op, ModifierOp::Opacity(v) if v.is_finite())
                        && !matches!(
                            op,
                            ModifierOp::Background(_)
                                | ModifierOp::Foreground(_)
                                | ModifierOp::Border(_)
                                | ModifierOp::CornerRadius(RadiusSpec::Explicit(_))
                                | ModifierOp::Shadow(_)
                        )
                })
        })
    }

    /// 设置节点 Agent 工具动作列表(空列表自动移除稀疏项)。
    pub fn set_agent_actions(
        &mut self,
        node: NodeId,
        actions: Vec<(String, String, forma_kernel::RiskTier)>,
    ) {
        let converted = actions
            .into_iter()
            .map(|(name, description, risk)| forma_kernel::AxAgentAction {
                name,
                description,
                risk,
            })
            .collect();
        if self.ax.set_agent_actions(node, converted) {
            let _ = self.scene.tree.set_flags(node, DirtyFlags::SEMANTICS);
        }
    }

    /// 查询节点 Agent 工具动作列表(owned 副本)。
    #[must_use]
    pub fn agent_actions(&self, node: NodeId) -> Vec<(String, String, forma_kernel::RiskTier)> {
        self.ax
            .agent_actions(node)
            .into_iter()
            .map(|act| (act.name, act.description, act.risk))
            .collect()
    }

    /// 查询全部已配置 Agent 工具动作的扁平列表(无借用生命周期)。
    #[must_use]
    pub fn agent_action_entries(&self) -> Vec<(NodeId, String, String, forma_kernel::RiskTier)> {
        self.ax
            .agent_action_entries()
            .into_iter()
            .map(|(node, act)| (node, act.name, act.description, act.risk))
            .collect()
    }

    // -----------------------------------------------------------------------
    // 无障碍 / 事件总线 / 后端命令
    // -----------------------------------------------------------------------

    /// 注册无障碍节点并标记绘制脏(交互角色影响焦点环/命中)。
    pub fn register_ax(
        &mut self,
        node: NodeId,
        role: Role,
        name: impl Into<String>,
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.register(node, role, name)?;
        self.scene.mark_paint_dirty();
        Ok(())
    }

    /// 取消无障碍注册。
    pub fn unregister_ax(&mut self, node: NodeId) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.unregister(node)?;
        self.scene.mark_paint_dirty();
        Ok(())
    }

    /// 更新节点无障碍名称。
    pub fn set_ax_name(&mut self, node: NodeId, name: impl Into<String>) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.update_name(node, name)
    }

    /// 更新节点无障碍状态位。
    pub fn set_ax_states(&mut self, node: NodeId, states: AxStates) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.update_states(node, states)
    }

    /// 设置或清除节点间的语义关系(`target == None` 表示解除关系)。
    pub fn set_ax_relation(
        &mut self,
        node: NodeId,
        rel: AxRelation,
        target: Option<NodeId>,
    ) -> Result<(), FormaError> {
        self.scheduler.check_tree_mutation()?;
        self.ax.set_relation(node, rel, target)
    }

    /// 读取指定节点的语义关系目标。
    #[must_use]
    pub fn ax_relation(&self, node: NodeId, rel: AxRelation) -> Option<NodeId> {
        self.ax.relation(node, rel)
    }

    /// 更新节点无障碍布局矩形。
    pub fn update_ax_rect(&mut self, node: NodeId, rect: Rect) -> Result<(), FormaError> {
        self.ax.update_rect(node, rect)
    }

    /// 设置焦点并标记绘制脏(焦点环变化)。
    pub fn set_focus(&mut self, node: Option<NodeId>) -> Result<(), FormaError> {
        let changed = self.ax.focus() != node;
        self.ax.set_focus(node)?;
        if changed {
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    /// 取出增量无障碍树更新(AccessKit v4)。
    pub fn take_ax_tree_update(&mut self) -> Option<TreeUpdate> {
        self.ax.take_tree_update()
    }

    /// 取出增量无障碍树更新并按 AccessKit v4 线格式编码。
    pub fn take_encoded_ax_update(&mut self) -> Option<Vec<u8>> {
        let update = self.ax.take_tree_update()?;
        Some(crate::accesskit_wire::encode_tree_update(&update, &self.ax))
    }

    /// 注册事件监听器。
    pub fn add_listener(
        &mut self,
        node: NodeId,
        event_type: EventType,
        phase: EventPhase,
        handler: impl Fn(&mut UiEvent) + 'static,
    ) -> Result<ListenerId, FormaError> {
        self.bus.add_listener(node, event_type, phase, handler)
    }

    /// 移除事件监听器。
    pub fn remove_listener(&mut self, id: ListenerId) -> bool {
        self.bus.remove_listener(id)
    }

    /// 武装审批盾并记录保护节点集合。
    pub fn arm_approval_shield(&mut self, protected: impl IntoIterator<Item = NodeId>) {
        let nodes: Vec<NodeId> = protected.into_iter().collect();
        for &node in &nodes {
            self.protected_nodes.insert(node, ());
        }
        self.bus.arm_approval_shield(nodes);
    }

    /// 解除审批盾。
    pub fn disarm_approval_shield(&mut self) {
        self.protected_nodes.clear();
        self.bus.disarm_approval_shield();
    }

    /// 派发单个事件。
    pub fn dispatch_event(
        &mut self,
        event_type: EventType,
        source: InputSource,
        target: NodeId,
    ) -> Result<DispatchReport, FormaError> {
        self.bus
            .dispatch(&self.scene.tree, event_type, source, target)
    }

    /// 替换渲染后端并标记场景需完整提交。
    pub fn set_backend(&mut self, backend: Box<dyn RenderBackend>) {
        self.backend = backend;
        self.editor.registered_font_ids.clear();
        self.has_valid_scene = false;
        self.last_scene = None;
        self.last_scene_root = None;
        self.scene.mark_paint_dirty();
    }

    /// 通知后端画布尺寸变更(与 `set_viewport` 配套)。
    pub fn on_backend_resize(&mut self, width: u16, height: u16) {
        self.backend.on_resize(width, height);
        self.has_valid_scene = false;
        self.last_scene = None;
        self.last_scene_root = None;
        self.scene.mark_paint_dirty();
    }

    /// 回读指定区域像素(`None` 表示全帧)。
    pub fn readback_rgba(&mut self, region: Option<Rect>) -> Result<PixelBuffer, FormaError> {
        self.backend.readback_rgba(region)
    }

    // -----------------------------------------------------------------------
    // 视觉与主题服务命令
    // -----------------------------------------------------------------------

    /// 当前自适应环境的 owned 副本。
    #[must_use]
    pub fn adaptive_environment(&self) -> AdaptiveEnvironment {
        self.visual.adaptive_env.clone()
    }
    /// 注入解析后的令牌集并标记绘制脏。
    pub fn set_resolved_tokens(&mut self, tokens: ResolvedTokenSet) {
        self.visual.set_resolved_tokens(tokens);
        self.scene.mark_paint_dirty();
    }
    /// 当前解析令牌集。
    #[must_use]
    pub fn resolved_tokens(&self) -> Option<ResolvedTokenSet> {
        self.visual.resolved
    }
    /// 设置节点字面背景色并标记绘制脏。
    pub fn set_color(&mut self, node: NodeId, rgba: [u8; 4]) {
        if self.visual.set_color(node, Some(rgba)) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 清除节点字面背景色。
    pub fn clear_color(&mut self, node: NodeId) {
        if self.visual.set_color(node, None) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 设置节点字面前景/文本色并标记绘制脏。
    pub fn set_ink_color(&mut self, node: NodeId, rgba: [u8; 4]) {
        if self.visual.set_ink_color(node, Some(rgba)) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 清除节点字面前景/文本色并标记绘制脏。
    pub fn clear_ink_color(&mut self, node: NodeId) {
        if self.visual.clear_ink_color(node) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 设置聚焦环默认颜色。
    pub fn set_focus_ring_color(&mut self, rgba: [u8; 4]) {
        if self.visual.focus_ring_color != rgba {
            self.visual.focus_ring_color = rgba;
            self.visual.focus_ring_spec.color = rgba;
            self.scene.mark_paint_dirty();
        }
    }
    /// 设置焦点环绘制规格(`Ring`/`DoubleRing`/`Glow`/`Dashed`)。
    pub fn set_focus_ring_spec(&mut self, spec: FocusRingSpec) {
        if self.visual.focus_ring_spec != spec {
            self.visual.focus_ring_color = spec.color;
            self.visual.focus_ring_spec = spec;
            self.scene.mark_paint_dirty();
        }
    }
    /// 当前焦点环绘制规格。
    #[must_use]
    pub fn focus_ring_spec(&self) -> FocusRingSpec {
        self.visual.focus_ring_spec
    }
    /// 返回最近一次成功录制场景帧对应的逻辑视口尺寸。
    #[must_use]
    pub const fn last_scene_viewport(&self) -> Size<f32> {
        self.last_scene_viewport
    }
    /// 设置节点圆角(顺时针:左上/右上/右下/左下)。
    pub fn set_corner_radii(&mut self, node: NodeId, radii: Option<[f32; 4]>) {
        if self.visual.set_corner_radii(node, radii) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 查询节点圆角。
    #[must_use]
    pub fn corner_radii(&self, node: NodeId) -> Option<[f32; 4]> {
        self.visual.corner_radii.get(node).copied()
    }
    /// 设置节点描边。
    pub fn set_border(&mut self, node: NodeId, border: Option<Stroke>) {
        if self.visual.set_border(node, border) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 绑定节点描边语义颜色角色(DLP/暗色/高对比度切换时自动重解析)。
    pub fn bind_border_role(&mut self, node: NodeId, role: Option<ColorRole>) {
        if self.visual.bind_border_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 查询节点当前生效描边(若绑定语义角色且已注入令牌集,返回重解析色)。
    #[must_use]
    pub fn border(&self, node: NodeId) -> Option<Stroke> {
        self.visual.node_border(node)
    }
    /// 设置节点盒阴影。
    pub fn set_shadow(&mut self, node: NodeId, shadow: Option<BoxShadowSpec>) {
        if self.visual.set_shadow(node, shadow) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 查询节点盒阴影。
    #[must_use]
    pub fn shadow(&self, node: NodeId) -> Option<BoxShadowSpec> {
        self.visual.shadows.get(node).copied()
    }
    /// 设置节点自定义绘制载荷(静态指令或动态回调,节点局部坐标)。
    pub fn set_custom_paint(&mut self, node: NodeId, paint: Option<CustomPaint>) {
        if self.visual.set_custom_paint(node, paint) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 设置选区高亮色。
    pub fn set_selection_color(&mut self, rgba: [u8; 4]) {
        if self.visual.selection_color != rgba {
            self.visual.selection_color = rgba;
            self.scene.mark_paint_dirty();
        }
    }
    /// 设置光标颜色。
    pub fn set_caret_color(&mut self, rgba: [u8; 4]) {
        if self.visual.caret_color != rgba {
            self.visual.caret_color = rgba;
            self.scene.mark_paint_dirty();
        }
    }
    /// 绑定节点的颜色角色;`None` 解绑。
    pub fn bind_color_role(&mut self, node: NodeId, role: Option<ColorRole>) {
        if self.visual.bind_color_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 绑定节点的前景/文本颜色角色;`None` 解绑。
    pub fn bind_ink_color_role(&mut self, node: NodeId, role: Option<ColorRole>) {
        if self.visual.bind_ink_color_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 节点绑定的颜色角色。
    #[must_use]
    pub fn color_role(&self, node: NodeId) -> Option<ColorRole> {
        self.visual.color_roles.get(node).copied()
    }
    /// 绑定节点的表面角色;`None` 解绑。
    pub fn bind_surface_role(&mut self, node: NodeId, role: Option<SurfaceRole>) {
        if self.visual.bind_surface_role(node, role) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 节点绑定的表面角色。
    #[must_use]
    pub fn surface_role(&self, node: NodeId) -> Option<SurfaceRole> {
        self.visual.surface_roles.get(node).copied()
    }
    /// 绑定节点解析表面材质;`None` 解绑。
    pub fn bind_surface_material(&mut self, node: NodeId, material: Option<ResolvedMaterial>) {
        if self.visual.bind_surface_material(node, material) {
            self.scene.mark_paint_dirty();
        }
    }
    /// 表面材质填充透明度(受 `glass_opacity` 与 `Scrim` 影响)。
    #[must_use]
    pub fn surface_fill_alpha(&self, node: NodeId) -> f32 {
        self.visual.surface_fill_alpha(node)
    }
    /// 节点当前生效颜色。
    #[must_use]
    pub fn node_color(&self, node: NodeId) -> Option<[u8; 4]> {
        self.visual.node_color(node)
    }
    /// 节点当前生效前景/文本色。
    #[must_use]
    pub fn node_ink_color(&self, node: NodeId) -> Option<[u8; 4]> {
        self.visual.node_ink_color(node)
    }
    /// 节点当前解析出的墨色(前景/文本色 → 节点色 → 令牌集正文色 → 黑)。
    #[cfg(test)]
    #[must_use]
    pub(crate) fn ink_color(&self, node: NodeId) -> [u8; 4] {
        self.visual.ink_color(node)
    }
    /// 节点级令牌解析事实。
    #[must_use]
    pub fn node_token_info(&self, node: NodeId) -> Option<NodeTokenInfo> {
        self.visual.node_token_info(node)
    }
    /// 焦点环背景取色(EI-04)。
    #[must_use]
    pub fn focus_backdrop(&self, node: NodeId) -> Option<[u8; 4]> {
        self.visual.focus_backdrop(&self.scene.tree, node)
    }
    /// 节点实际焦点环颜色(EI-04)。
    #[must_use]
    pub fn focus_ring_color_for(&self, node: NodeId) -> [u8; 4] {
        self.visual.focus_ring_color_for(&self.scene.tree, node)
    }

    fn apply_env_update(&mut self, (layout_changed, paint_changed, reduced): (bool, bool, bool)) {
        self.motion
            .set_reduced_motion(self.visual.adaptive_env.reduced_motion);
        if reduced {
            self.motion.clear_active();
            self.scene.mark_geometry_dirty();
        }
        if layout_changed {
            self.scene.mark_structure_dirty();
        } else if paint_changed {
            self.scene.mark_paint_dirty();
        }
    }

    /// 切换自适应环境(精确标记布局/绘制脏位,包含 `glass_opacity`)。
    pub fn set_adaptive_environment(&mut self, env: AdaptiveEnvironment) -> Result<(), FormaError> {
        let flags = self.visual.set_adaptive_environment(env)?;
        self.apply_env_update(flags);
        Ok(())
    }

    /// 应用单条环境信号。
    pub fn apply_environment_signal(
        &mut self,
        signal: EnvironmentSignal,
    ) -> Result<(), FormaError> {
        let flags = self.visual.apply_environment_signal(signal)?;
        self.apply_env_update(flags);
        Ok(())
    }

    /// 改写视口尺寸(标记全树布局与绘制脏)。
    pub fn set_viewport(&mut self, viewport: Size<f32>) -> Result<(), FormaError> {
        let valid = viewport.width.is_finite()
            && viewport.height.is_finite()
            && viewport.width > 0.0
            && viewport.height > 0.0;
        if !valid {
            return Err(FormaError::InvalidOperation {
                reason: String::from("viewport must be finite and positive"),
            });
        }
        if self.viewport != viewport {
            self.viewport = viewport;
            self.scene.mark_structure_dirty();
        }
        Ok(())
    }

    /// Update live safe-area insets (including IME keyboard inset) and mark layout dirty if changed.
    /// Normalizes `-0.0` to `+0.0`; rejects negative or non-finite values without mutating prior state.
    pub fn set_safe_area(&mut self, insets: SafeAreaInsets) -> Result<(), FormaError> {
        let normalized = insets.validated_normalized()?;
        if self.safe_area != normalized {
            self.safe_area = normalized;
            self.scene.mark_structure_dirty();
        }
        Ok(())
    }

    /// Read the current raw live safe-area insets (`Copy`, flat).
    #[must_use]
    pub const fn safe_area(&self) -> SafeAreaInsets {
        self.safe_area
    }

    /// Update foldable posture and optional hinge rectangle; normalizes `-0.0` and zero-area rects,
    /// and marks layout dirty only when the effective posture changes. Rejects non-finite or
    /// negative-size `hinge_rect` without mutating prior state.
    pub fn set_fold_posture(&mut self, posture: FoldPosture) -> Result<(), FormaError> {
        posture.validate()?;
        let canonical = posture.canonicalized();
        let prev_eff = (
            self.fold_posture.is_foldable,
            self.fold_posture.state,
            self.fold_posture
                .effective_hinge_rect(self.viewport.width, self.viewport.height),
        );
        let next_eff = (
            canonical.is_foldable,
            canonical.state,
            canonical.effective_hinge_rect(self.viewport.width, self.viewport.height),
        );
        self.fold_posture = canonical;
        if prev_eff != next_eff {
            self.scene.mark_structure_dirty();
        }
        Ok(())
    }

    /// Read the current canonicalized foldable posture (`Copy`, flat).
    #[must_use]
    pub const fn fold_posture(&self) -> FoldPosture {
        self.fold_posture
    }

    /// Return the active viewport-intersecting hinge rect, or `None` when absent/zero-area/closed/full.
    #[must_use]
    pub fn effective_hinge_rect(&self) -> Option<Rect> {
        self.fold_posture
            .effective_hinge_rect(self.viewport.width, self.viewport.height)
    }

    /// Return the merged `(top, right, bottom, left)` insets injected into root layout this frame.
    #[must_use]
    pub fn effective_root_insets(&self) -> SafeAreaInsets {
        resolve_effective_root_insets(self.safe_area, self.fold_posture, self.viewport)
    }

    /// Read a node's `(left, top)` content inset from the current `GeometryIndex`.
    #[must_use]
    pub fn content_inset(&self, node: NodeId) -> Option<(f32, f32)> {
        self.geometry.get(node).map(|entry| entry.content_inset)
    }

    // -----------------------------------------------------------------------
    // 文本与编辑服务命令
    // -----------------------------------------------------------------------

    /// 注册/更新叶子文本载荷(保留既有 `multiline` 属性)。
    pub fn set_leaf_text(
        &mut self,
        node: NodeId,
        text: impl Into<String>,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
    ) {
        self.set_leaf_rich_text(node, text, font_size, weight, line_height_px, Vec::new());
    }

    /// 清除叶子文本载荷。
    pub fn clear_leaf_text(&mut self, node: NodeId) {
        if self.scene.leaf_texts.remove(node).is_some() {
            self.editor.remove_node(node);
            self.scene.mark_layout_node_dirty(node);
        }
    }

    /// 设置叶子是否多行编辑。
    pub fn set_leaf_multiline(&mut self, node: NodeId, multiline: bool) {
        self.scene.set_leaf_multiline(node, multiline);
        self.editor.bump_revision();
    }

    /// 设置富文本叶子载荷(保留既有 `multiline` 属性, SPEC-02-R2.5)。
    pub fn set_leaf_rich_text(
        &mut self,
        node: NodeId,
        text: impl Into<String>,
        font_size: f32,
        weight: u16,
        line_height_px: Option<f32>,
        spans: Vec<LeafSpan>,
    ) {
        let content = text.into();
        let changed = self.scene.set_leaf_rich_text(
            node,
            content.clone(),
            font_size,
            weight,
            line_height_px,
            spans,
        );
        if changed {
            self.editor.on_content_replaced(node, &content);
        }
    }

    pub(super) fn changed_text_resettles(&mut self) -> Vec<NodeId> {
        let mut changed = Vec::new();
        let ids: Vec<NodeId> = self.scene.leaf_texts.keys();
        for node in ids {
            let (Some(leaf), Some(layout)) = (
                self.scene.leaf_texts.get(node),
                self.cache.final_layout(node),
            ) else {
                continue;
            };
            if self
                .scene
                .styles
                .get(node)
                .is_some_and(|style| !style.size.height.is_auto())
            {
                continue;
            }
            let available = (layout.size.width
                - layout.border.left
                - layout.border.right
                - layout.padding.left
                - layout.padding.right)
                .max(0.0);
            if available <= 0.0 {
                continue;
            }
            let spec = text_spec_at_scale(leaf, self.visual.adaptive_env.text_scale);
            let dpr = if spec.scale_factor.is_finite() && spec.scale_factor > 0.0 {
                spec.scale_factor
            } else {
                1.0
            };
            let span_specs = text_spans_at_scale(leaf, self.visual.adaptive_env.text_scale);
            let measured =
                self.text
                    .measure_spec_rich(&leaf.content, &spec, &span_specs, Some(available));
            if (measured.height / dpr - layout.size.height).abs() > LAYOUT_HYSTERESIS_DP {
                changed.push(node);
            }
        }
        changed
    }

    /// 返回节点级字形轮廓缓存统计 `(hits, misses)`。
    #[must_use]
    pub const fn glyph_outline_stats(&self) -> (u64, u64) {
        (self.editor.glyph_cache_hits, self.editor.glyph_cache_misses)
    }

    /// 动态注册字体字节(如 Web/按需加载字体),并失效字形/布局/绘制缓存以在下一帧生效。
    pub fn register_font_data(&mut self, data: Vec<u8>) {
        self.text.register_font_data(data);
        self.editor.glyph_keys.clear();
        self.editor.glyph_runs.clear();
        self.editor.text_backgrounds.clear();
        self.editor.text_underlines.clear();
        self.editor.registered_font_ids.clear();
        self.editor.bump_revision();
        self.cache.clear();
        self.scene.mark_structure_dirty();
    }

    /// Update BiDi base direction and optional BCP 47 locale on a leaf text node (`SPEC-V4-05-R1`).
    ///
    /// Returns `true` iff the node exists and either `direction` or `locale` changed.
    pub fn set_leaf_text_bidi(
        &mut self,
        node: NodeId,
        direction: forma_layout::LeafTextDirection,
        locale: Option<String>,
    ) -> bool {
        let changed = match self.scene.leaf_texts.get_mut(node) {
            Some(leaf) if leaf.direction != direction || leaf.locale != locale => {
                leaf.direction = direction;
                leaf.locale = locale;
                true
            }
            _ => false,
        };
        if changed {
            self.scene.mark_layout_node_dirty(node);
            let _ = self.scene.tree.propagate_dirty(node, DirtyFlags::TEXT);
        }
        changed
    }

    /// Prewarm the shape cache using [`forma_text::GlyphRenderConfig`] (`SPEC-V4-05-R1`).
    ///
    /// `antialias` and `subpixel_positioning` are reserved no-ops in the current CPU/shape-cache
    /// backend. Returns the number of printable ASCII entries prewarmed.
    pub fn apply_glyph_config(&mut self, config: &forma_text::GlyphRenderConfig) -> usize {
        self.text.prewarm_ascii(config)
    }

    /// Snapshot CPU/scene memory watermarks and last-frame timing for HUDs (`SPEC-V4-05-R1`).
    #[must_use]
    pub fn host_diagnostics(&self, render_level: u8) -> super::HostDiagnostics {
        let watermark = self.memory_watermark();
        super::HostDiagnostics {
            backend: watermark.backend,
            pixel_buffer_bytes: watermark.pixel_buffer_bytes,
            retained_scene_bytes: watermark.retained_scene_bytes,
            last_frame_us: self.telemetry().frame_last_ns() / 1_000,
            render_level,
        }
    }

    /// 返回渲染后端字体字节注册失败累计次数（诊断面，不静默吞错）。
    #[must_use]
    pub const fn font_register_failures(&self) -> u64 {
        self.editor.font_register_failures
    }

    /// 将当前引擎已知且已录制场景引用的字体字节同步至 [`PresentTarget`]
    /// （供 `PresentFrame::SceneDirect` 后端在渲染 `SceneItem::GlyphRun` 前完成注册）。
    ///
    /// # Errors
    /// 目标后端拒绝注册任一字体字节时返回 [`FormaError`]。
    pub fn sync_fonts_to_target(
        &self,
        target: &mut dyn crate::present::PresentTarget,
    ) -> Result<(), FormaError> {
        let mut ids: Vec<u64> = Vec::new();
        for &font_id in &self.editor.registered_font_ids {
            if font_id != 0 && !ids.contains(&font_id) {
                ids.push(font_id);
            }
        }
        if let Some(scene) = self.last_scene.as_deref() {
            for item in &scene.items {
                if let forma_kernel::SceneItem::GlyphRun { run, .. } = item
                    && run.font_id != 0
                    && !ids.contains(&run.font_id)
                {
                    ids.push(run.font_id);
                }
            }
        }
        for font_id in ids {
            if let Some(bytes) = self.text.font_bytes(font_id) {
                target.register_font_bytes(font_id, bytes)?;
            }
        }
        Ok(())
    }

    /// 增量刷新文本节点字形、选区与光标矩形(未变更节点直接复用缓存,跳过 `text.outline*`)。
    pub(super) fn refresh_glyphs(&mut self) {
        self.editor.selection_rects.clear();
        self.editor.caret_rects.clear();
        let text_scale = self.visual.adaptive_env.text_scale;
        let order: Vec<NodeId> = self.geometry.paint_order().to_vec();
        let mut active = NodeTable::new();
        for &n in &order {
            if self.scene.leaf_texts.get(n).is_some() && self.geometry.get(n).is_some() {
                active.insert(n, ());
            }
        }
        self.editor
            .glyph_keys
            .retain(|n, _| active.get(n).is_some());
        self.editor
            .glyph_runs
            .retain(|n, _| active.get(n).is_some());
        self.editor
            .text_backgrounds
            .retain(|n, _| active.get(n).is_some());
        self.editor
            .text_underlines
            .retain(|n, _| active.get(n).is_some());

        for node in order {
            let (Some(leaf), Some(geom)) =
                (self.scene.leaf_texts.get(node), self.geometry.get(node))
            else {
                continue;
            };
            let x = geom.world_rect.x + geom.content_inset.0;
            let y = geom.world_rect.y + geom.content_inset.1;
            let available = geom.content_width;
            let spec = text_spec_at_scale(leaf, text_scale);
            let dpr = if spec.scale_factor.is_finite() && spec.scale_factor > 0.0 {
                spec.scale_factor
            } else {
                1.0
            };
            let span_specs = text_spans_at_scale(leaf, text_scale);
            let locale = leaf
                .locale
                .as_deref()
                .and_then(super::normalize_posix_locale)
                .unwrap_or_else(|| super::normalize_posix_locale(&self.locale).unwrap_or_default());
            let key = GlyphCacheKey {
                content: leaf.content.clone(),
                font_size_bits: leaf.font_size.to_bits(),
                font_weight: leaf.weight,
                italic: leaf.italic,
                line_height_bits: leaf.line_height_px.map(f32::to_bits),
                align: leaf.align,
                max_lines: leaf.max_lines,
                overflow: leaf.overflow,
                font_family: leaf.font_family.clone(),
                scale_factor_bits: dpr.to_bits(),
                spans: leaf.spans.iter().map(CachedSpanKey::from_span).collect(),
                text_scale_bits: text_scale.to_bits(),
                x_bits: x.to_bits(),
                y_bits: y.to_bits(),
                available_bits: available.to_bits(),
                direction: leaf.direction,
                locale,
            };
            if self.editor.glyph_keys.get(node) == Some(&key) {
                self.editor.glyph_cache_hits = self.editor.glyph_cache_hits.saturating_add(1);
                if let Some(runs) = self.editor.glyph_runs.get(node) {
                    let missing: Vec<u64> = runs
                        .iter()
                        .map(|r| r.run.font_id)
                        .filter(|id| !self.editor.registered_font_ids.contains(id))
                        .collect();
                    for font_id in missing {
                        if let Some(bytes) = self.text.font_bytes(font_id) {
                            match self.backend.register_font_bytes(font_id, bytes) {
                                Ok(()) => self.editor.registered_font_ids.push(font_id),
                                Err(_) => {
                                    self.editor.font_register_failures =
                                        self.editor.font_register_failures.saturating_add(1);
                                }
                            }
                        }
                    }
                }
            } else {
                self.editor.glyph_cache_misses = self.editor.glyph_cache_misses.saturating_add(1);
                self.editor.bump_revision();
                self.editor.glyph_runs.remove(node);
                self.editor.text_backgrounds.remove(node);
                self.editor.text_underlines.remove(node);
                let shape_origin = if (dpr - 1.0).abs() > f32::EPSILON {
                    (0.0, 0.0)
                } else {
                    (x, y)
                };
                let mut shaped = self.text.shape_glyph_runs_spec(
                    &leaf.content,
                    &spec,
                    &span_specs,
                    Some(available),
                    shape_origin,
                );
                if (dpr - 1.0).abs() > f32::EPSILON {
                    // `parley` lays out in physical px (`dpr * dp`), while `forma-render` consumes
                    // `SceneItem::GlyphRun` in logical dp anchored at `(x, y)`.
                    for s in &mut shaped.runs {
                        s.run.font_size /= dpr;
                        for g in &mut s.run.glyphs {
                            g.x = x + g.x / dpr;
                            g.y = y + g.y / dpr;
                        }
                        s.bounds = Rect {
                            x: x + s.bounds.x / dpr,
                            y: y + s.bounds.y / dpr,
                            width: s.bounds.width / dpr,
                            height: s.bounds.height / dpr,
                        };
                    }
                    for (r, _) in &mut shaped.backgrounds {
                        *r = Rect {
                            x: x + r.x / dpr,
                            y: y + r.y / dpr,
                            width: r.width / dpr,
                            height: r.height / dpr,
                        };
                    }
                    for (r, _) in &mut shaped.underlines {
                        *r = Rect {
                            x: x + r.x / dpr,
                            y: y + r.y / dpr,
                            width: r.width / dpr,
                            height: r.height / dpr,
                        };
                    }
                }
                let mut runs = Vec::with_capacity(shaped.runs.len());
                for s in shaped.runs {
                    let font_id = s.run.font_id;
                    if !self.editor.registered_font_ids.contains(&font_id)
                        && let Some(bytes) = self.text.font_bytes(font_id)
                    {
                        match self.backend.register_font_bytes(font_id, bytes) {
                            Ok(()) => self.editor.registered_font_ids.push(font_id),
                            Err(_) => {
                                self.editor.font_register_failures =
                                    self.editor.font_register_failures.saturating_add(1);
                            }
                        }
                    }
                    runs.push(CachedGlyphRun {
                        run: s.run,
                        bounds: s.bounds,
                        color_override: s.color_override,
                    });
                }
                if !runs.is_empty() {
                    self.editor.glyph_runs.insert(node, runs);
                }
                if !shaped.backgrounds.is_empty() {
                    self.editor
                        .text_backgrounds
                        .insert(node, shaped.backgrounds);
                }
                if !shaped.underlines.is_empty() {
                    self.editor.text_underlines.insert(node, shaped.underlines);
                }
                self.editor.glyph_keys.insert(node, key);
            }
            if let Some(&(sel_start, sel_end)) = self.editor.selection.get(node) {
                let rects = self.text.selection_rects_spec(
                    &leaf.content,
                    &spec,
                    &span_specs,
                    Some(available),
                    sel_start,
                    sel_end,
                );
                if !rects.is_empty() {
                    self.editor.selection_rects.insert(
                        node,
                        rects
                            .into_iter()
                            .map(|r| Rect {
                                x: x + r.x / dpr,
                                y: y + r.y / dpr,
                                width: r.width / dpr,
                                height: r.height / dpr,
                            })
                            .collect(),
                    );
                }
            }
            if let Some(&index) = self.editor.caret.get(node) {
                let affinity = self
                    .editor
                    .caret_affinity
                    .get(node)
                    .copied()
                    .unwrap_or(forma_text::CaretAffinity::Downstream);
                if let Some(r) = self.text.caret_rect_spec_with_affinity(
                    &leaf.content,
                    &spec,
                    &span_specs,
                    Some(available),
                    index,
                    affinity,
                ) {
                    self.editor.caret_rects.insert(
                        node,
                        Rect {
                            x: x + r.x / dpr,
                            y: y + r.y / dpr,
                            width: r.width / dpr,
                            height: r.height / dpr,
                        },
                    );
                }
            }
        }
    }

    pub(super) fn focused_text_target(&self) -> Option<NodeId> {
        self.ax.focus().and_then(|n| {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, n)
        })
    }

    /// 对当前焦点文本目标执行编辑操作;无焦点目标时返回 `false`。
    fn with_focused_editor(&mut self, op: impl FnOnce(&mut Self, NodeId) -> bool) -> bool {
        let Some(node) = self.focused_text_target() else {
            return false;
        };
        op(self, node)
    }

    /// 设置节点文本选区。
    pub fn set_text_selection(&mut self, node: NodeId, start: usize, end: usize) {
        self.editor.set_selection(&self.scene, node, start, end);
        self.scene.mark_geometry_dirty();
    }
    /// 清除节点文本选区。
    pub fn clear_text_selection(&mut self, node: NodeId) {
        self.editor.clear_selection(node);
        self.scene.mark_geometry_dirty();
    }
    /// Capture an engine-wide checkpoint covering overlays, focus traps, AX, command handlers,
    /// shortcuts, text editor state, and typed `state_store` undo tracking (`ADR-027`).
    pub(crate) fn capture_rollback_checkpoint(&mut self) -> super::EngineRollbackCheckpoint {
        let mut trapped_overlay_nodes = Vec::new();
        self.trapped_overlay_nodes
            .for_each(|node, ()| trapped_overlay_nodes.push(node));
        let mut command_handlers = Vec::new();
        self.command_handlers
            .for_each(|node, list| command_handlers.push((node, list.clone())));
        super::EngineRollbackCheckpoint {
            overlay_stack: self.overlay_stack.clone(),
            trapped_overlay_nodes,
            focus_trap_stack: self.focus_trap_stack.clone(),
            ax: self.ax.clone(),
            command_handlers,
            shortcut_bindings: self.shortcut_bindings.clone(),
            triggered_shortcuts: self.triggered_shortcuts.clone(),
            editor_snapshot: self.editor.capture_rollback_snapshot(),
            state_store_snapshot: self.state_store.begin_checkpoint(),
        }
    }

    /// Commit an [`EngineRollbackCheckpoint`](super::EngineRollbackCheckpoint), releasing undo logs.
    pub(crate) fn commit_rollback_checkpoint(&mut self, cp: super::EngineRollbackCheckpoint) {
        self.state_store.commit_checkpoint(cp.state_store_snapshot);
    }

    /// Restore an [`EngineRollbackCheckpoint`](super::EngineRollbackCheckpoint) on rollback.
    pub(crate) fn restore_rollback_checkpoint(&mut self, cp: super::EngineRollbackCheckpoint) {
        self.overlay_stack = cp.overlay_stack;
        self.trapped_overlay_nodes = NodeTable::new();
        for node in cp.trapped_overlay_nodes {
            self.trapped_overlay_nodes.insert(node, ());
        }
        self.focus_trap_stack = cp.focus_trap_stack;
        self.ax = cp.ax;
        self.command_handlers = NodeTable::new();
        for (node, list) in cp.command_handlers {
            self.command_handlers.insert(node, list);
        }
        self.shortcut_bindings = cp.shortcut_bindings;
        self.triggered_shortcuts = cp.triggered_shortcuts;
        self.editor.restore_rollback_snapshot(cp.editor_snapshot);
        self.state_store
            .rollback_checkpoint(cp.state_store_snapshot);
        self.state_store
            .prune_stale(|id| self.scene.tree.flags(id).is_ok());
        self.scene.mark_structure_dirty();
    }

    /// Re-attach `node` at a previously recorded `(parent, child_index)` on rollback.
    pub(crate) fn reinsert_node(&mut self, node: NodeId, parent_pos: Option<(NodeId, usize)>) {
        if self.scene.tree.flags(node).is_err() {
            return;
        }
        if self.node_parent_pos(node) == parent_pos {
            return;
        }
        if self.scene.tree.parent(node).ok().flatten().is_some() {
            let _ = self.scene.tree.detach(node);
        }
        match parent_pos {
            Some((parent, idx)) => {
                let _ = self.scene.tree.insert_child(
                    parent,
                    node,
                    InsertPos::At(u32::try_from(idx).unwrap_or(u32::MAX)),
                );
            }
            None => {
                let _ = self.scene.tree.detach(node);
            }
        }
        self.scene.mark_structure_dirty();
    }

    /// Query a node's current `(parent, child_index)` for transactional detach/re-attach undo.
    pub(crate) fn node_parent_pos(&self, node: NodeId) -> Option<(NodeId, usize)> {
        let parent = self.scene.tree.parent(node).ok().flatten()?;
        let children = self.scene.tree.children(parent).ok()?;
        let idx = children.iter().position(|&c| c == node)?;
        Some((parent, idx))
    }

    /// Detach any pre-existing children reparented under `created_nodes` before unmounting
    /// `created_nodes`, preventing recursive destruction of live pre-reload nodes on rollback.
    pub(crate) fn detach_non_created_children_before_unmount(&mut self, created_nodes: &[NodeId]) {
        for &parent in created_nodes {
            let Ok(children) = self.scene.tree.children(parent) else {
                continue;
            };
            for child in children {
                if !created_nodes.contains(&child) {
                    let _ = self.scene.tree.detach(child);
                }
            }
        }
    }

    /// Capture a restorable per-node snapshot before a rollback-safe `.fuic` batch mutates `node`.
    pub(crate) fn snapshot_node_for_rollback(
        &self,
        node: NodeId,
    ) -> Option<super::NodeUndoSnapshot> {
        self.scene.tree.flags(node).ok()?;
        let parent_pos = self.node_parent_pos(node);
        Some(super::NodeUndoSnapshot {
            style: self.scene.styles.get(node).cloned(),
            leaf_text: self.scene.leaf_texts.get(node).cloned(),
            action_intent: self.scene.action_intents.get(node).copied(),
            z_index: self.scene.z_indices.get(node).copied(),
            content_clamp: self.scene.content_clamps.get(node).copied(),
            color: self.visual.colors.get(node).copied(),
            color_role: self.visual.color_roles.get(node).copied(),
            ink_color: self.visual.ink_colors.get(node).copied(),
            ink_color_role: self.visual.ink_color_roles.get(node).copied(),
            surface_role: self.visual.surface_roles.get(node).copied(),
            surface_material: self.visual.surface_materials.get(node).copied(),
            border: self.visual.borders.get(node).copied(),
            border_role: self.visual.border_roles.get(node).copied(),
            corner_radii: self.visual.corner_radii.get(node).copied(),
            shadow: self.visual.shadows.get(node).copied(),
            custom_paint: self.visual.custom_paint.get(node).cloned(),
            opacity: self.visual.opacity.get(node).copied(),
            cursor: self.cursors.get(node).copied(),
            focusable: self.focusables.get(node).copied(),
            focus_order: self.focus_orders.get(node).copied(),
            transitions: self.node_transitions.get(node).cloned(),
            when_state: self.when_states.get(node).cloned(),
            scroll_offset: self.motion.scroll.get(node).copied(),
            gestures: self.input.arena.snapshot_bindings(node),
            parent_pos,
        })
    }

    /// Restore a previously captured [`NodeUndoSnapshot`](super::NodeUndoSnapshot) on rollback.
    pub(crate) fn restore_node_from_rollback(
        &mut self,
        node: NodeId,
        snap: super::NodeUndoSnapshot,
    ) {
        if self.scene.tree.flags(node).is_err() {
            return;
        }
        macro_rules! restore_opt {
            ($table:expr, $val:expr) => {
                match $val {
                    Some(v) => {
                        $table.insert(node, v);
                    }
                    None => {
                        $table.remove(node);
                    }
                }
            };
        }
        restore_opt!(self.scene.styles, snap.style);
        restore_opt!(self.scene.leaf_texts, snap.leaf_text);
        restore_opt!(self.scene.action_intents, snap.action_intent);
        restore_opt!(self.scene.z_indices, snap.z_index);
        restore_opt!(self.scene.content_clamps, snap.content_clamp);
        restore_opt!(self.visual.colors, snap.color);
        restore_opt!(self.visual.color_roles, snap.color_role);
        restore_opt!(self.visual.ink_colors, snap.ink_color);
        restore_opt!(self.visual.ink_color_roles, snap.ink_color_role);
        restore_opt!(self.visual.surface_roles, snap.surface_role);
        restore_opt!(self.visual.surface_materials, snap.surface_material);
        restore_opt!(self.visual.borders, snap.border);
        restore_opt!(self.visual.border_roles, snap.border_role);
        restore_opt!(self.visual.corner_radii, snap.corner_radii);
        restore_opt!(self.visual.shadows, snap.shadow);
        restore_opt!(self.visual.custom_paint, snap.custom_paint);
        restore_opt!(self.visual.opacity, snap.opacity);
        restore_opt!(self.cursors, snap.cursor);
        restore_opt!(self.focusables, snap.focusable);
        restore_opt!(self.focus_orders, snap.focus_order);
        restore_opt!(self.node_transitions, snap.transitions);
        restore_opt!(self.when_states, snap.when_state);
        restore_opt!(self.motion.scroll, snap.scroll_offset);
        self.input.arena.restore_bindings(node, snap.gestures);
        // Only detach previously unparented nodes here; parented sibling ordering is restored
        // authoritatively from `original_children` captured prior to any topology mutation.
        if snap.parent_pos.is_none() {
            self.reinsert_node(node, None);
        }
        self.scene.mark_structure_dirty();
    }

    /// 设置节点文本光标。
    pub fn set_text_caret(&mut self, node: NodeId, byte_index: usize) {
        self.editor.set_caret(&self.scene, node, byte_index);
        self.scene.mark_geometry_dirty();
    }
    /// 清除节点文本光标。
    pub fn clear_text_caret(&mut self, node: NodeId) {
        self.editor.clear_caret(node);
        self.scene.mark_geometry_dirty();
    }
    #[cfg(test)]
    pub(crate) fn set_editor_test_fields(
        &mut self,
        node: NodeId,
        affinity: forma_text::CaretAffinity,
        preferred_x: Option<f32>,
    ) {
        self.editor.caret_affinity.insert(node, affinity);
        match preferred_x {
            Some(x) => {
                self.editor.preferred_caret_x.insert(node, x);
            }
            None => {
                self.editor.preferred_caret_x.remove(node);
            }
        }
    }
    #[cfg(test)]
    pub(crate) fn caret_affinity_for_test(
        &self,
        node: NodeId,
    ) -> Option<forma_text::CaretAffinity> {
        self.editor.caret_affinity.get(node).copied()
    }
    #[cfg(test)]
    pub(crate) fn preferred_caret_x_for_test(&self, node: NodeId) -> Option<f32> {
        self.editor.preferred_caret_x.get(node).copied()
    }
    #[cfg(test)]
    pub(crate) fn has_composition_for_test(&self, node: NodeId) -> bool {
        self.editor.composition.get(node).is_some()
    }
    /// 处理文本编辑按键(含 `ArrowUp`/`ArrowDown` 保持 `preferred_caret_x` 与视觉 BiDi+ZWJ `ArrowLeft`/`ArrowRight`)。
    pub fn apply_text_key(&mut self, node: NodeId, key: Key, shift: bool) -> bool {
        if matches!(key, Key::ArrowLeft | Key::ArrowRight)
            && let Some(leaf) = self.scene.leaf_texts.get(node).cloned()
            && !leaf.content.is_empty()
            && let Some(geom) = self.geometry.get(node)
        {
            let text_scale = self.visual.adaptive_env.text_scale;
            let spec = text_spec_at_scale(&leaf, text_scale);
            let span_specs = text_spans_at_scale(&leaf, text_scale);
            let len = leaf.content.len();
            let current = self.editor.caret.get(node).copied().unwrap_or(0).min(len);
            let current_aff = self
                .editor
                .caret_affinity
                .get(node)
                .copied()
                .unwrap_or(forma_text::CaretAffinity::Downstream);
            let (next, next_aff) = self.text.move_visual_cursor_with_affinity(
                &leaf.content,
                &spec,
                &span_specs,
                Some(geom.content_width),
                current,
                current_aff,
                matches!(key, Key::ArrowRight),
            );
            self.editor
                .move_caret_to(node, len, current, next, shift, false);
            self.editor.caret_affinity.insert(node, next_aff);
            self.scene.mark_geometry_dirty();
            return true;
        }
        if matches!(key, Key::ArrowUp | Key::ArrowDown) {
            let Some(leaf) = self.scene.leaf_texts.get(node).cloned() else {
                return false;
            };
            if leaf.content.is_empty() {
                return false;
            }
            let Some(geom) = self.geometry.get(node) else {
                return false;
            };
            let available = geom.content_width;
            let text_scale = self.visual.adaptive_env.text_scale;
            let spec = text_spec_at_scale(&leaf, text_scale);
            let span_specs = text_spans_at_scale(&leaf, text_scale);
            let len = leaf.content.len();
            let current = self.editor.caret.get(node).copied().unwrap_or(0).min(len);
            let Some(cr) = self.text.caret_rect_spec(
                &leaf.content,
                &spec,
                &span_specs,
                Some(available),
                current,
            ) else {
                return false;
            };
            let tx = self
                .editor
                .preferred_caret_x
                .get(node)
                .copied()
                .unwrap_or(cr.x);
            let up = matches!(key, Key::ArrowUp);
            let measured_height = self
                .text
                .measure_spec_rich(&leaf.content, &spec, &span_specs, Some(available))
                .height;
            let ty = if up {
                cr.y - cr.height * 0.5
            } else {
                cr.y + cr.height * 1.5
            };
            let next = if up && cr.y <= 0.5 {
                0
            } else if !up && ty >= measured_height {
                len
            } else {
                self.text
                    .closest_byte_index_spec(
                        &leaf.content,
                        &spec,
                        &span_specs,
                        Some(available),
                        tx,
                        ty,
                    )
                    .unwrap_or(current)
            };
            self.editor.preferred_caret_x.insert(node, tx);
            self.editor
                .move_caret_to(node, len, current, next, shift, true);
            self.scene.mark_geometry_dirty();
            return true;
        }
        let consumed = self
            .editor
            .apply_text_key(&mut self.scene, node, key, shift);
        if consumed {
            self.scene.mark_geometry_dirty();
        }
        consumed
    }

    /// 全选指定文本节点内容。
    pub fn select_all_text(&mut self, node: NodeId) -> bool {
        let ok = self.editor.select_all(&self.scene, node);
        if ok {
            self.scene.mark_geometry_dirty();
        }
        ok
    }

    /// 全选当前焦点文本节点内容。
    pub fn select_all_text_to_focus(&mut self) -> bool {
        self.with_focused_editor(Self::select_all_text)
    }

    /// 复制指定文本节点选区为 [`forma_kernel::ClipboardPayload`]。
    pub fn copy_text_selection(&mut self, node: NodeId) -> Option<forma_kernel::ClipboardPayload> {
        self.editor.copy_selection(&self.scene, node)
    }

    /// 复制当前焦点文本节点选区为 [`forma_kernel::ClipboardPayload`]。
    pub fn copy_text_selection_to_focus(&mut self) -> Option<forma_kernel::ClipboardPayload> {
        let node = self.focused_text_target()?;
        self.copy_text_selection(node)
    }

    /// 剪切指定文本节点选区(单撤销步)并返回 [`forma_kernel::ClipboardPayload`]。
    pub fn cut_text_selection(&mut self, node: NodeId) -> Option<forma_kernel::ClipboardPayload> {
        let payload = self.editor.cut_selection(&mut self.scene, node)?;
        self.scene.mark_geometry_dirty();
        Some(payload)
    }

    /// 剪切当前焦点文本节点选区并返回 [`forma_kernel::ClipboardPayload`]。
    pub fn cut_text_selection_to_focus(&mut self) -> Option<forma_kernel::ClipboardPayload> {
        let node = self.focused_text_target()?;
        self.cut_text_selection(node)
    }

    /// 将经 `validate()` 校验的 [`forma_kernel::ClipboardPayload`] 粘贴至指定节点。
    pub fn paste_text_payload(
        &mut self,
        node: NodeId,
        payload: &forma_kernel::ClipboardPayload,
    ) -> bool {
        let ok = self.editor.paste_payload(&mut self.scene, node, payload);
        if ok {
            self.scene.mark_geometry_dirty();
        }
        ok
    }

    /// 将经 `validate()` 校验的 [`forma_kernel::ClipboardPayload`] 粘贴至焦点文本节点。
    pub fn paste_text_payload_to_focus(
        &mut self,
        payload: &forma_kernel::ClipboardPayload,
    ) -> bool {
        let Some(node) = self.focused_text_target() else {
            return false;
        };
        self.paste_text_payload(node, payload)
    }

    /// 同步引擎内剪贴板回退缓存(如宿主从 OS `OsShellBridge::read_clipboard_payload` 注入)。
    pub fn set_text_clipboard(&mut self, payload: forma_kernel::ClipboardPayload) {
        self.editor.clipboard = Some(payload);
    }

    /// 返回当前引擎内剪贴板载荷副本。
    #[must_use]
    pub fn text_clipboard(&self) -> Option<forma_kernel::ClipboardPayload> {
        self.editor.clipboard.clone()
    }

    /// 排空待刷出至 OS `OsShellBridge::write_clipboard_payload` 的剪贴板载荷。
    pub fn drain_pending_clipboard_write(&mut self) -> Option<forma_kernel::ClipboardPayload> {
        self.editor.pending_clipboard_write.take()
    }

    /// 对当前焦点文本节点执行词级跳转(`Ctrl/Alt + ArrowLeft/ArrowRight`)。
    pub fn apply_word_key_to_focus(&mut self, forward: bool, shift: bool) -> bool {
        self.with_focused_editor(|s, n| {
            let ok = s.editor.apply_word_key(&s.scene, n, forward, shift);
            if ok {
                s.scene.mark_geometry_dirty();
            }
            ok
        })
    }

    /// 对当前焦点文本节点执行词级删除(`Ctrl/Alt + Backspace/Delete`,单撤销步)。
    pub fn delete_word_to_focus(&mut self, forward: bool) -> bool {
        self.with_focused_editor(|s, n| {
            let ok = s.editor.delete_word(&mut s.scene, n, forward);
            if ok {
                s.scene.mark_geometry_dirty();
            }
            ok
        })
    }

    /// 按世界坐标拖拽选择文本(`extend == false` 设定锚点与光标;`true` 扩展选区)。
    pub fn drag_select_text(
        &mut self,
        node: NodeId,
        world_x: f32,
        world_y: f32,
        extend: bool,
    ) -> bool {
        let target = if self.scene.leaf_texts.get(node).is_some() {
            node
        } else {
            let Some(t) =
                self.editor
                    .text_edit_target(&self.scene.tree, &self.ax, &self.scene, node)
            else {
                return false;
            };
            t
        };
        let Some(byte_idx) = self.closest_text_byte_index(target, world_x, world_y) else {
            return false;
        };
        let Some(len) = self.scene.leaf_texts.get(target).map(|l| l.content.len()) else {
            return false;
        };
        let current = self.editor.caret.get(target).copied().unwrap_or(0).min(len);
        self.editor
            .move_caret_to(target, len, current, byte_idx, extend, false);
        self.scene.mark_geometry_dirty();
        true
    }

    /// Compute the revision key for the focused IME hit-test snapshot.
    pub(crate) fn ime_hit_test_cache_key(&self) -> Option<super::ImeHitTestCacheKey> {
        let node = self.focused_text_target()?;
        let geom = self.geometry.get(node)?;
        let origin_x = geom.world_rect.x + geom.content_inset.0;
        let origin_y = geom.world_rect.y + geom.content_inset.1;
        let available = geom.content_width;
        let text_scale = self.visual.adaptive_env.text_scale;
        Some((
            node,
            self.editor.edit_revision,
            origin_x.to_bits(),
            origin_y.to_bits(),
            available.to_bits(),
            text_scale.to_bits(),
        ))
    }

    /// Return the cached or freshly built [`super::ImeHitTestSnapshot`] for the focused text leaf.
    pub fn focused_ime_hit_test_snapshot(&mut self) -> Option<super::ImeHitTestSnapshot> {
        let key = self.ime_hit_test_cache_key()?;
        if let Some((cached_key, cached_snap)) = &self.cached_ime_hit_test
            && *cached_key == key
        {
            return Some(cached_snap.clone());
        }
        let node = key.0;
        let leaf = self.scene.leaf_texts.get(node)?.clone();
        let geom = self.geometry.get(node)?;
        let origin_x = geom.world_rect.x + geom.content_inset.0;
        let origin_y = geom.world_rect.y + geom.content_inset.1;
        let available = geom.content_width;
        let text_scale = self.visual.adaptive_env.text_scale;
        let spec = text_spec_at_scale(&leaf, text_scale);
        let span_specs = text_spans_at_scale(&leaf, text_scale);
        let lines =
            self.text
                .ime_hit_test_lines(&leaf.content, &spec, &span_specs, Some(available));
        let snap = super::ImeHitTestSnapshot {
            origin_x,
            origin_y,
            lines,
        };
        self.cached_ime_hit_test = Some((key, snap.clone()));
        Some(snap)
    }
    /// 在文本节点插入字符。
    pub fn insert_text(&mut self, node: NodeId, text: &str) -> bool {
        self.editor.insert_text(&mut self.scene, node, text)
    }
    /// 对文本节点退格。
    pub fn backspace(&mut self, node: NodeId) -> bool {
        self.editor.backspace(&mut self.scene, node)
    }
    /// 撤销最近一次文本编辑。
    pub fn undo_text(&mut self, node: NodeId) -> bool {
        self.editor.undo_text(&mut self.scene, node)
    }
    /// 重做最近一次被撤销的文本编辑。
    pub fn redo_text(&mut self, node: NodeId) -> bool {
        self.editor.redo_text(&mut self.scene, node)
    }
    /// 节点是否可撤销。
    #[must_use]
    pub fn can_undo_text(&self, node: NodeId) -> bool {
        self.editor.can_undo(node)
    }
    /// 节点是否可重做。
    #[must_use]
    pub fn can_redo_text(&self, node: NodeId) -> bool {
        self.editor.can_redo(node)
    }
    /// 开始输入法组合。
    pub fn begin_composition(&mut self, node: NodeId) -> bool {
        self.editor.begin_composition(&self.scene, node)
    }
    /// 更新输入法预编辑文本。
    pub fn update_composition(&mut self, node: NodeId, preedit: &str) -> bool {
        self.editor
            .update_composition(&mut self.scene, node, preedit)
    }
    /// 提交输入法组合。
    pub fn commit_composition(&mut self, node: NodeId, final_text: &str) -> bool {
        self.editor
            .commit_composition(&mut self.scene, node, final_text)
    }
    /// 取消输入法组合。
    pub fn cancel_composition(&mut self, node: NodeId) -> bool {
        self.editor.cancel_composition(&mut self.scene, node)
    }
    /// 对当前焦点节点应用文本编辑按键。
    pub fn apply_text_key_to_focus(&mut self, key: Key, shift: bool) -> bool {
        self.with_focused_editor(|s, n| s.apply_text_key(n, key, shift))
    }
    /// 向焦点文本节点开始输入法组合。
    pub fn begin_composition_to_focus(&mut self) -> bool {
        self.with_focused_editor(Self::begin_composition)
    }
    /// 更新焦点文本节点预编辑文本。
    pub fn update_composition_to_focus(&mut self, preedit: &str) -> bool {
        self.with_focused_editor(|s, n| s.update_composition(n, preedit))
    }
    /// 提交焦点文本节点组合文本。
    pub fn commit_composition_to_focus(&mut self, final_text: &str) -> bool {
        self.with_focused_editor(|s, n| s.commit_composition(n, final_text))
    }
    /// 取消焦点文本节点组合。
    pub fn cancel_composition_to_focus(&mut self) -> bool {
        self.with_focused_editor(Self::cancel_composition)
    }
    /// 向焦点文本节点插入字符。
    pub fn insert_text_to_focus(&mut self, text: &str) -> bool {
        self.with_focused_editor(|s, n| s.insert_text(n, text))
    }
    /// 对焦点文本节点退格。
    pub fn backspace_to_focus(&mut self) -> bool {
        self.with_focused_editor(Self::backspace)
    }
    /// 撤销焦点文本节点的最近编辑。
    pub fn undo_text_to_focus(&mut self) -> bool {
        self.with_focused_editor(Self::undo_text)
    }
    /// 重做焦点文本节点的最近撤销。
    pub fn redo_text_to_focus(&mut self) -> bool {
        self.with_focused_editor(Self::redo_text)
    }
    /// 焦点文本域的精确光标矩形。
    #[must_use]
    pub fn focused_caret_rect(&self) -> Option<(NodeId, Rect)> {
        let node = self.focused_text_target()?;
        let rect = self.editor.caret_rects.get(node).copied()?;
        Some((node, rect))
    }

    /// Owned selection rectangles (world coordinates) for `node`; empty if none.
    #[must_use]
    pub fn selection_rects(&self, node: NodeId) -> Vec<Rect> {
        self.editor
            .selection_rects
            .get(node)
            .cloned()
            .unwrap_or_default()
    }

    /// Focused `TextInput` geometry snapshot, or `None` when no text input is focused.
    ///
    /// When `editor.caret_rects.get(node)` is `None` (empty `""` text or unset caret),
    /// computes a fallback caret via `TextEngine::caret_rect` or `caret_rect_for_empty`,
    /// translated into world coordinates.
    #[must_use]
    pub fn focused_text_geometry(&mut self) -> Option<super::FocusedTextGeometry> {
        let node = self.focused_text_target()?;
        let leaf = self.scene.leaf_texts.get(node)?.clone();
        let caret_byte = self.editor.caret.get(node).copied();
        let selection = self.editor.selection.get(node).copied();
        let selection_rects = self
            .editor
            .selection_rects
            .get(node)
            .cloned()
            .unwrap_or_default();
        let caret_rect = self.editor.caret_rects.get(node).copied().or_else(|| {
            let geom = self.geometry.get(node)?;
            let x = geom.world_rect.x + geom.content_inset.0;
            let y = geom.world_rect.y + geom.content_inset.1;
            let available = geom.content_width;
            let text_scale = self.visual.adaptive_env.text_scale;
            let spec = text_spec_at_scale(&leaf, text_scale);
            let dpr = if spec.scale_factor.is_finite() && spec.scale_factor > 0.0 {
                spec.scale_factor
            } else {
                1.0
            };
            let span_specs = text_spans_at_scale(&leaf, text_scale);
            let local = self
                .text
                .caret_rect_spec(
                    &leaf.content,
                    &spec,
                    &span_specs,
                    Some(available),
                    caret_byte.unwrap_or(0),
                )
                .unwrap_or_else(|| self.text.caret_rect_for_empty(&spec));
            Some(Rect {
                x: x + local.x / dpr,
                y: y + local.y / dpr,
                width: local.width / dpr,
                height: local.height / dpr,
            })
        });
        Some(super::FocusedTextGeometry {
            node,
            text: leaf.content,
            caret_byte,
            caret_rect,
            selection,
            selection_rects,
        })
    }

    /// Hit-test a world-space point `(world_x, world_y)` inside `node`'s text layout.
    ///
    /// Resolves `Role::TextInput` containers via `text_edit_target` when `node` does not
    /// directly hold a leaf text payload.
    pub fn closest_text_byte_index(
        &mut self,
        node: NodeId,
        world_x: f32,
        world_y: f32,
    ) -> Option<usize> {
        if !world_x.is_finite() || !world_y.is_finite() {
            return None;
        }
        let target = if self.scene.leaf_texts.get(node).is_some() {
            node
        } else {
            self.editor
                .text_edit_target(&self.scene.tree, &self.ax, &self.scene, node)?
        };
        let leaf = self.scene.leaf_texts.get(target)?.clone();
        let geom = self.geometry.get(target)?;
        let origin_x = geom.world_rect.x + geom.content_inset.0;
        let origin_y = geom.world_rect.y + geom.content_inset.1;
        let available = geom.content_width;
        let text_scale = self.visual.adaptive_env.text_scale;
        let spec = text_spec_at_scale(&leaf, text_scale);
        let dpr = if spec.scale_factor.is_finite() && spec.scale_factor > 0.0 {
            spec.scale_factor
        } else {
            1.0
        };
        let span_specs = text_spans_at_scale(&leaf, text_scale);
        self.text.closest_byte_index_spec(
            &leaf.content,
            &spec,
            &span_specs,
            Some(available),
            (world_x - origin_x) * dpr,
            (world_y - origin_y) * dpr,
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use forma_kernel::FramePhase;

    use super::*;

    #[test]
    fn try_create_node_rejects_p3_through_p7_and_allows_other_phases() {
        let mut engine = FrameEngine::new(Size {
            width: 100.0,
            height: 100.0,
        });
        let initial_node = engine.try_create_node().unwrap();
        assert!(engine.tree().flags(initial_node).is_ok());

        for guarded in [
            FramePhase::LayoutTextCoPass,
            FramePhase::ErgonomicGeometryGuard,
            FramePhase::IncrementalPaintScene,
            FramePhase::GpuSubmitHeadless,
            FramePhase::SemanticSyncTelemetry,
        ] {
            let mut phase_engine = FrameEngine::new(Size {
                width: 100.0,
                height: 100.0,
            });
            phase_engine.begin_frame_guard().unwrap();
            for phase in [
                FramePhase::ReactiveFlush,
                FramePhase::TreeAdaptiveResolve,
                FramePhase::LayoutTextCoPass,
                FramePhase::ErgonomicGeometryGuard,
                FramePhase::IncrementalPaintScene,
                FramePhase::GpuSubmitHeadless,
                FramePhase::SemanticSyncTelemetry,
            ] {
                phase_engine.advance_phase_guard(phase).unwrap();
                if phase == guarded {
                    break;
                }
            }
            assert_eq!(
                phase_engine.try_create_node(),
                Err(FormaError::GuardViolation(guarded))
            );
            phase_engine.end_frame_guard();
            assert!(phase_engine.try_create_node().is_ok());
        }
    }

    #[test]
    fn register_font_data_marks_layout_and_paint_dirty_and_tolerates_empty_invalid_and_valid_bytes()
    {
        let mut engine = FrameEngine::new(Size {
            width: 120.0,
            height: 60.0,
        });
        let graph = forma_kernel::ReactiveGraph::new();
        let root = engine.create_node();
        engine.set_leaf_text(root, "Hi", 14.0, 400, None);
        let _ = engine.tick(&graph, root).unwrap();
        assert!(!engine.scene.full_layout_dirty);
        assert!(!engine.scene.paint_dirty);

        // Empty bytes: must not panic and must invalidate layout/paint/glyph caches.
        engine.register_font_data(Vec::new());
        assert!(engine.scene.full_layout_dirty);
        assert!(engine.scene.geometry_dirty);
        assert!(engine.scene.paint_dirty);
        assert!(engine.editor.glyph_keys.is_empty());

        let _ = engine.tick(&graph, root).unwrap();
        assert!(!engine.scene.full_layout_dirty);
        assert!(!engine.scene.paint_dirty);

        // Invalid font bytes: must not panic and must invalidate layout/paint.
        engine.register_font_data(b"not-a-valid-font".to_vec());
        assert!(engine.scene.full_layout_dirty);
        assert!(engine.scene.paint_dirty);

        let _ = engine.tick(&graph, root).unwrap();
        assert!(!engine.scene.full_layout_dirty);
        assert!(!engine.scene.paint_dirty);

        // Valid embedded TTF bytes: must not panic and must invalidate layout/paint.
        let valid_ttf = include_bytes!("../../../forma-text/assets/NotoSans-Regular.ttf").to_vec();
        engine.register_font_data(valid_ttf);
        assert!(engine.scene.full_layout_dirty);
        assert!(engine.scene.geometry_dirty);
        assert!(engine.scene.paint_dirty);
        assert!(engine.editor.glyph_runs.is_empty());
        assert!(engine.tick(&graph, root).is_ok());
    }
}

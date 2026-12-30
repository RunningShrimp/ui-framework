//! 几何索引/浮层/手势路由、滚动动效、焦点遍历与选择容器联动。

use std::collections::BTreeMap;

use forma_design::MotionPhysicsTable;
use forma_kernel::{
    AxStates, ChromeHitZone, CommandId, EventType, FormaError, Key, NativeViewHitResult,
    NativeViewSlot, NodeId, NodeTable, PointerPrecision, Rect, Role, WindowChromeSpec,
    hit_test_native_views, is_anchor, rect_contains_point, resolve_chrome_hit_zone,
    validate_native_view_slot,
};
use forma_layout::{Display, Overflow, Point};

use super::{EngineInput, FrameEngine, OverlayEntry, OverlayKind, PointerHitTarget};
use crate::geometry::GeometryIndex;
use crate::input::{
    DRAG_THRESHOLD_COARSE_DP, DRAG_THRESHOLD_FINE_DP, GestureBinding, GestureOutcome,
    expand_hit_slop, rect_contains,
};
use crate::modifier::{
    ModifierTransition, TRANSITION_OPACITY, TRANSITION_SCALE, TRANSITION_TRANSLATE,
};
use crate::motion::{ScrollInertia, SpringTier, TransitionSpec};

impl FrameEngine {
    // -----------------------------------------------------------------------
    // 几何索引、浮层与命中测试(全部基于单一 GeometryIndex)
    // -----------------------------------------------------------------------

    /// 确保 `GeometryIndex` 与当前树/布局/滚动/过渡一致。
    pub(super) fn ensure_geometry(&mut self, root: NodeId) {
        if self.scene.geometry_dirty || self.last_geometry_root != Some(root) {
            self.geometry.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
                &self.visual.opacity,
                &self.scene.z_indices,
            );
            self.last_geometry_root = Some(root);
        }
    }

    /// 复用主树几何索引或按浮层根构建临时几何索引。
    pub(super) fn overlay_geometry<'a>(
        &self,
        overlay_root: NodeId,
        main_geom: &'a GeometryIndex,
        scratch: &'a mut Option<GeometryIndex>,
    ) -> &'a GeometryIndex {
        if main_geom.get(overlay_root).is_some() {
            return main_geom;
        }
        let mut built = GeometryIndex::default();
        built.rebuild(
            &self.scene.tree,
            overlay_root,
            &self.scene.styles,
            &self.cache,
            &self.motion,
            &self.visual.opacity,
            &self.scene.z_indices,
        );
        scratch.insert(built)
    }

    /// 判断目标节点是否被活跃的 `modal_scrim` 遮罩隔离层阻断。
    pub(super) fn blocked_by_modal_scrim(&self, node: Option<NodeId>) -> bool {
        let Some(scrim_idx) = self.overlay_stack.iter().rposition(|e| e.modal_scrim) else {
            return false;
        };
        let Some(target) = node else {
            return true;
        };
        !self.overlay_stack[scrim_idx..]
            .iter()
            .any(|entry| self.is_node_within_subtree(target, entry.node))
    }

    fn hit_test_overlay_only(
        &self,
        geom: &GeometryIndex,
        min_hit: f32,
        point: Point<f32>,
    ) -> Option<NodeId> {
        for entry in self.overlay_stack.iter().rev() {
            if let Some(hit) = self.hit_test_overlay_entry(entry.node, geom, min_hit, point) {
                return Some(hit);
            }
        }
        None
    }

    /// Replace the engine's embedded [`NativeViewSlot`] list after validating each slot.
    ///
    /// # Errors
    /// Returns [`FormaError::StaleNode`] if any slot has `generation == 0`, or
    /// [`FormaError::InvalidOperation`] for non-finite/negative geometry or excess occluders.
    pub fn set_native_view_slots(&mut self, slots: Vec<NativeViewSlot>) -> Result<(), FormaError> {
        for slot in &slots {
            validate_native_view_slot(slot)?;
        }
        self.native_view_slots = slots;
        Ok(())
    }

    /// Clear all registered embedded native view slots.
    pub fn clear_native_view_slots(&mut self) {
        self.native_view_slots.clear();
    }

    /// Owned snapshot of registered embedded native view slots (zero borrowed lifetimes).
    #[must_use]
    pub fn native_view_slots(&self) -> Vec<NativeViewSlot> {
        self.native_view_slots.clone()
    }

    /// Hit-test floating UI overlays, embedded [`NativeViewSlot`]s, and main-tree UI nodes.
    ///
    /// Precedence: floating overlays > unoccluded visible native views > UI nodes (including
    /// occluding UI over native views).
    pub fn hit_test_with_native_views(
        &self,
        root: NodeId,
        point: Point<f32>,
    ) -> Result<Option<PointerHitTarget>, FormaError> {
        self.scene.tree.flags(root)?;
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        let temp;
        let geom = if self.last_geometry_root == Some(root) && !self.scene.geometry_dirty {
            &self.geometry
        } else {
            let mut built = GeometryIndex::default();
            built.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
                &self.visual.opacity,
                &self.scene.z_indices,
            );
            temp = built;
            &temp
        };
        if let Some(overlay_hit) = self.hit_test_overlay_only(geom, min_hit, point) {
            return Ok(Some(PointerHitTarget::UiNode(overlay_hit)));
        }
        if matches!(
            hit_test_native_views(&self.native_view_slots, point.x, point.y),
            NativeViewHitResult::NativeView(_)
        ) && let NativeViewHitResult::NativeView(view_id) =
            hit_test_native_views(&self.native_view_slots, point.x, point.y)
        {
            return Ok(Some(PointerHitTarget::NativeView(view_id)));
        }
        Ok(self
            .input
            .hit_test(geom, &self.ax, min_hit, point)
            .map(PointerHitTarget::UiNode))
    }

    /// P0 指针命中(逆绘制序,优先探测浮层栈顶,再探主树 `GeometryIndex`)。
    ///
    /// 命中未被 UI 遮挡的原生视图槽位时返回 `Ok(None)`。
    pub fn hit_test_scrolled(
        &self,
        root: NodeId,
        point: Point<f32>,
    ) -> Result<Option<NodeId>, FormaError> {
        Ok(match self.hit_test_with_native_views(root, point)? {
            Some(PointerHitTarget::UiNode(node)) => Some(node),
            Some(PointerHitTarget::NativeView(_)) | None => None,
        })
    }

    fn is_chrome_node_visible(&self, node: NodeId, node_alpha: f32) -> bool {
        if !node_alpha.is_finite() || node_alpha <= 0.0 {
            return false;
        }
        // GeometryIndex::rebuild inserts Display::None nodes before skipping their children.
        let mut cur = Some(node);
        for _ in 0..256 {
            let Some(n) = cur else {
                break;
            };
            if self
                .scene
                .styles
                .get(n)
                .is_some_and(|s| s.display == Display::None)
            {
                return false;
            }
            cur = self.scene.tree.parent(n).ok().flatten();
        }
        true
    }

    fn chrome_node_rect(
        &self,
        node: NodeId,
        world_rect: Rect,
        clip_rect: Option<Rect>,
        min_hit_px: f32,
        expand_if_interactive: bool,
    ) -> Option<Rect> {
        let candidate =
            if expand_if_interactive && self.ax.role(node).is_ok_and(Role::is_interactive) {
                expand_hit_slop(world_rect, min_hit_px)
            } else {
                world_rect
            };
        if !candidate.x.is_finite()
            || !candidate.y.is_finite()
            || !candidate.width.is_finite()
            || !candidate.height.is_finite()
            || candidate.width <= 0.0
            || candidate.height <= 0.0
        {
            return None;
        }
        match clip_rect {
            Some(clip) => candidate.intersect(clip),
            None => Some(candidate),
        }
    }

    fn has_interactive_or_overlay_ancestor(&self, node: NodeId) -> bool {
        let mut cur = Some(node);
        for _ in 0..256 {
            let Some(n) = cur else {
                return false;
            };
            if self.ax.role(n).is_ok_and(Role::is_interactive)
                || self.overlay_stack.iter().any(|e| e.node == n)
            {
                return true;
            }
            cur = self.scene.tree.parent(n).ok().flatten();
        }
        false
    }

    /// Collect visible, unclipped, non-zero-opacity interactive hit rects (plus active overlay
    /// subtrees via `overlay_geometry`) matching `hit_test_in_geometry` / `hit_test_overlay_entry`.
    ///
    /// # Errors
    /// Returns [`FormaError`] if `root` is invalid.
    pub fn interactive_hit_rects(&self, root: NodeId) -> Result<Vec<Rect>, FormaError> {
        self.scene.tree.flags(root)?;
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        let temp;
        let geom = if self.last_geometry_root == Some(root) && !self.scene.geometry_dirty {
            &self.geometry
        } else {
            let mut built = GeometryIndex::default();
            built.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
                &self.visual.opacity,
                &self.scene.z_indices,
            );
            temp = built;
            &temp
        };
        let mut rects = Vec::new();
        for entry in self.overlay_stack.iter().rev() {
            let Ok(subtree) = self.scene.collect_subtree(entry.node) else {
                continue;
            };
            let mut subtree_set = NodeTable::new();
            for n in subtree {
                subtree_set.insert(n, ());
            }
            let mut scratch = None;
            let ogeom = self.overlay_geometry(entry.node, geom, &mut scratch);
            for &node in ogeom.paint_order().iter().rev() {
                if subtree_set.get(node).is_none() {
                    continue;
                }
                let Some(ge) = ogeom.get(node) else {
                    continue;
                };
                if !self.is_chrome_node_visible(node, ge.node_alpha) {
                    continue;
                }
                if let Some(rect) =
                    self.chrome_node_rect(node, ge.world_rect, ge.clip_rect, min_hit, true)
                {
                    rects.push(rect);
                }
            }
        }
        for &node in geom.paint_order().iter().rev() {
            if !self.ax.role(node).is_ok_and(Role::is_interactive) {
                continue;
            }
            let Some(ge) = geom.get(node) else {
                continue;
            };
            if !self.is_chrome_node_visible(node, ge.node_alpha) {
                continue;
            }
            if let Some(rect) =
                self.chrome_node_rect(node, ge.world_rect, ge.clip_rect, min_hit, true)
            {
                rects.push(rect);
            }
        }
        Ok(rects)
    }

    /// Resolve chrome hit zone while skipping `Display::None`, zero-opacity, and clipped-out
    /// nodes even when positioned above a visible interactive button or active overlay.
    ///
    /// # Errors
    /// Returns [`FormaError`] if `root` is invalid.
    pub fn resolve_chrome_hit(
        &self,
        root: NodeId,
        spec: &WindowChromeSpec,
        point: Point<f32>,
    ) -> Result<ChromeHitZone, FormaError> {
        self.scene.tree.flags(root)?;
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        let temp;
        let geom = if self.last_geometry_root == Some(root) && !self.scene.geometry_dirty {
            &self.geometry
        } else {
            let mut built = GeometryIndex::default();
            built.rebuild(
                &self.scene.tree,
                root,
                &self.scene.styles,
                &self.cache,
                &self.motion,
                &self.visual.opacity,
                &self.scene.z_indices,
            );
            temp = built;
            &temp
        };
        for entry in self.overlay_stack.iter().rev() {
            let Ok(subtree) = self.scene.collect_subtree(entry.node) else {
                continue;
            };
            let mut subtree_set = NodeTable::new();
            for n in subtree {
                subtree_set.insert(n, ());
            }
            let mut scratch = None;
            let ogeom = self.overlay_geometry(entry.node, geom, &mut scratch);
            for &node in ogeom.paint_order().iter().rev() {
                if subtree_set.get(node).is_none() {
                    continue;
                }
                let Some(ge) = ogeom.get(node) else {
                    continue;
                };
                if !self.is_chrome_node_visible(node, ge.node_alpha) {
                    continue;
                }
                if self
                    .chrome_node_rect(node, ge.world_rect, ge.clip_rect, min_hit, true)
                    .is_some_and(|r| rect_contains_point(r, point.x, point.y))
                {
                    return Ok(ChromeHitZone::Client);
                }
            }
        }
        // Scan paint order directly so invisible/clipped nodes above a visible button cannot mask it.
        for &node in geom.paint_order().iter().rev() {
            let Some(ge) = geom.get(node) else {
                continue;
            };
            if !self.is_chrome_node_visible(node, ge.node_alpha) {
                continue;
            }
            if !self.has_interactive_or_overlay_ancestor(node) {
                continue;
            }
            if self
                .chrome_node_rect(node, ge.world_rect, ge.clip_rect, min_hit, true)
                .is_some_and(|r| rect_contains_point(r, point.x, point.y))
            {
                return Ok(ChromeHitZone::Client);
            }
        }
        Ok(resolve_chrome_hit_zone(
            spec,
            forma_kernel::Size {
                width: self.viewport.width,
                height: self.viewport.height,
            },
            (point.x, point.y),
            &[],
        ))
    }

    fn hit_test_overlay_entry(
        &self,
        overlay_root: NodeId,
        main_geom: &GeometryIndex,
        min_hit_px: f32,
        point: Point<f32>,
    ) -> Option<NodeId> {
        let subtree = self.scene.collect_subtree(overlay_root).ok()?;
        let mut subtree_set = NodeTable::new();
        for n in subtree {
            subtree_set.insert(n, ());
        }
        let mut scratch = None;
        let geom = self.overlay_geometry(overlay_root, main_geom, &mut scratch);
        // 浮层脱离主树父级裁剪,按逆绘制序命中子树内节点。
        for &node in geom.paint_order().iter().rev() {
            if subtree_set.get(node).is_none() {
                continue;
            }
            let Some(ge) = geom.get(node) else {
                continue;
            };
            if rect_contains(ge.world_rect, point) {
                return Some(node);
            }
            if self.ax.role(node).is_ok_and(|role| role.is_interactive())
                && rect_contains(expand_hit_slop(ge.world_rect, min_hit_px), point)
            {
                return Some(node);
            }
        }
        None
    }

    /// 压入顶层浮层(ADR-021:G3 Portal 栈);`Modal` 默认联动压入焦点陷阱。
    pub fn push_overlay(&mut self, entry: OverlayEntry) -> Result<(), FormaError> {
        self.push_overlay_with_trap(entry, entry.kind == OverlayKind::Modal)
    }

    /// 压入顶层浮层并显式指定是否联动焦点陷阱(供 `Sheet`/`Popover` 模态浮层使用)。
    pub fn push_overlay_with_trap(
        &mut self,
        entry: OverlayEntry,
        trap_focus: bool,
    ) -> Result<(), FormaError> {
        self.scene.tree.flags(entry.node)?;
        self.overlay_stack.retain(|e| e.node != entry.node);
        self.trapped_overlay_nodes.remove(entry.node);
        self.overlay_stack.push(entry);
        if trap_focus {
            self.trapped_overlay_nodes.insert(entry.node, ());
            self.push_focus_trap(entry.node)?;
        }
        self.scene.mark_paint_dirty();
        Ok(())
    }

    /// 弹出栈顶浮层;若该浮层启用了焦点陷阱则联动弹出并恢复打开前焦点。
    pub fn pop_overlay(&mut self) -> Option<OverlayEntry> {
        let entry = self.overlay_stack.pop()?;
        let trapped = self.trapped_overlay_nodes.remove(entry.node).is_some()
            || entry.kind == OverlayKind::Modal;
        if trapped && self.active_focus_trap() == Some(entry.node) {
            let _ = self.pop_focus_trap();
        }
        self.scene.mark_paint_dirty();
        Some(entry)
    }

    /// 关闭栈顶浮层;返回是否确有浮层被关闭。
    pub fn close_top_overlay(&mut self) -> bool {
        self.pop_overlay().is_some()
    }
    /// 查询指定浮层节点当前是否启用了焦点陷阱。
    #[must_use]
    pub fn is_overlay_trapped(&self, node: NodeId) -> bool {
        self.trapped_overlay_nodes.get(node).is_some()
    }
    /// 当前活跃浮层数量。
    #[must_use]
    pub fn overlay_count(&self) -> usize {
        self.overlay_stack.len()
    }
    /// 按从底到顶顺序返回当前活跃浮层栈切片。
    #[must_use]
    pub fn overlays(&self) -> &[OverlayEntry] {
        &self.overlay_stack
    }

    /// 绑定节点级命令处理器(用于作用域响应链路由)。
    pub fn bind_command_handler(
        &mut self,
        node: NodeId,
        command: CommandId,
    ) -> Result<(), FormaError> {
        self.scene.tree.flags(node)?;
        if let Some(list) = self.command_handlers.get_mut(node) {
            if !list.contains(&command) {
                list.push(command);
            }
        } else {
            self.command_handlers.insert(node, vec![command]);
        }
        Ok(())
    }

    /// 沿作用域响应链解析命令处理器:自 `ax.focus()` 向父节点回溯,
    /// 遇栈顶 [`OverlayKind::Modal`] 根节点立即截断(绝不越过模态陷阱)。
    #[must_use]
    pub fn resolve_command_responder(&self, command: CommandId) -> Option<NodeId> {
        let modal_root = self
            .overlay_stack
            .iter()
            .rev()
            .find(|entry| entry.kind == OverlayKind::Modal)
            .map(|entry| entry.node);
        let start = self.ax.focus()?;
        if let Some(modal) = modal_root
            && !self.is_node_within_subtree(start, modal)
        {
            return None;
        }
        let mut cursor = Some(start);
        while let Some(node) = cursor {
            if self
                .command_handlers
                .get(node)
                .is_some_and(|list| list.contains(&command))
            {
                return Some(node);
            }
            if modal_root == Some(node) {
                return None;
            }
            cursor = self.scene.tree.parent(node).ok().flatten();
        }
        None
    }

    pub(super) fn is_node_within_subtree(&self, node: NodeId, root: NodeId) -> bool {
        let mut cursor = Some(node);
        while let Some(cur) = cursor {
            if cur == root {
                return true;
            }
            cursor = self.scene.tree.parent(cur).ok().flatten();
        }
        false
    }

    /// 当前活跃拖拽会话的目标节点与累计位移(ADR-021:G4 拖拽捕获)。
    #[must_use]
    pub fn active_drag_delta(&self) -> Option<(NodeId, Point<f32>)> {
        self.input.arena.active_drag_delta()
    }
    /// 指定节点是否正处于活跃拖拽态。
    #[must_use]
    pub fn is_dragging(&self, node: NodeId) -> bool {
        self.input.arena.is_dragging(node)
    }
    /// 注册节点手势绑定及可选无障碍退路(EI-08)。
    pub fn register_gesture(&mut self, node: NodeId, binding: GestureBinding) {
        self.input.arena.register(node, binding);
    }
    /// 原子清除节点的全部手势绑定、点击历史与进行中指针跟踪。
    pub fn clear_gestures(&mut self, node: NodeId) {
        self.input.arena.remove_node(node);
    }

    pub(super) fn resolve_gesture_target(&self, hit: Option<NodeId>) -> Option<NodeId> {
        let hit_node = hit?;
        if self.input.arena.has_bindings(hit_node) {
            return Some(hit_node);
        }
        let mut cur = Some(hit_node);
        while let Some(node) = cur {
            if self.input.arena.has_bindings(node) {
                return Some(node);
            }
            // Stop at interactive controls so ancestor gesture wrappers cannot hijack child clicks.
            if self.ax.role(node).is_ok_and(Role::is_interactive) {
                return Some(hit_node);
            }
            if self.overlay_stack.iter().any(|o| o.node == node) {
                break;
            }
            cur = self.scene.tree.parent(node).ok().flatten();
        }
        Some(hit_node)
    }

    /// 喂入多指针事件到统一手势竞技场(支持双指 `Pinch` / `Pan` 等)。
    pub fn feed_pointer_event(
        &mut self,
        pointer_id: u32,
        event_type: EventType,
        at: Point<f32>,
        now_ns: u64,
    ) -> Result<Vec<GestureOutcome>, FormaError> {
        let hit = match self.last_geometry_root.or(self.last_layout_root) {
            Some(root) => self.hit_test_scrolled(root, at)?,
            None => None,
        };
        let gesture_target = self.resolve_gesture_target(hit);
        Ok(self.feed_targeted_pointer_event(pointer_id, event_type, gesture_target, at, now_ns))
    }

    /// 定向喂入单指针事件到统一手势竞技场(供 `UiCommandExecutor::DragOp` 复用)。
    pub(crate) fn feed_targeted_pointer_event(
        &mut self,
        pointer_id: u32,
        event_type: EventType,
        target: Option<NodeId>,
        at: Point<f32>,
        now_ns: u64,
    ) -> Vec<GestureOutcome> {
        let threshold = self.current_drag_threshold();
        self.input
            .arena
            .set_viewport(self.viewport.width, self.viewport.height);
        let (outcomes, _suppress) = self.input.arena.feed_pointer(
            pointer_id,
            event_type,
            target,
            at,
            now_ns,
            threshold,
            self.viewport.width,
        );
        self.pending_gesture_outcomes.extend(outcomes.clone());
        outcomes
    }

    /// 取消指定指针跟踪(供 `UiCommandExecutor::DragOp::Cancel` 复用)。
    pub(crate) fn cancel_pointer_event(&mut self, pointer_id: u32) {
        let _ = self.input.take_captured(pointer_id);
        self.input.arena.cancel_pointer(pointer_id);
    }
    /// 取走自上次读取以来积攒的全部手势结果。
    pub fn drain_gesture_outcomes(&mut self) -> Vec<GestureOutcome> {
        std::mem::take(&mut self.pending_gesture_outcomes)
    }
    /// 审计缺少无障碍替代动作(`fallback: None`)的交互节点(EI-08)。
    #[must_use]
    pub fn gestures_missing_a11y_fallback(&self) -> Vec<NodeId> {
        self.input.arena.bindings_missing_fallback(&self.ax)
    }

    pub(super) fn current_drag_threshold(&self) -> f32 {
        match self.visual.adaptive_env.primary_pointer {
            PointerPrecision::Coarse => DRAG_THRESHOLD_COARSE_DP,
            PointerPrecision::Fine | PointerPrecision::None => DRAG_THRESHOLD_FINE_DP,
        }
    }

    /// 交互节点的世界坐标 HitSlop 热区矩形(基于 `GeometryIndex`)。
    #[must_use]
    pub fn slop_rect(&self, node: NodeId) -> Option<Rect> {
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        self.input
            .slop_rect(&self.geometry, &self.ax, min_hit, node)
    }
    /// 同父兄弟间 HitSlop 热区重叠对(显式 Lint 查询)。
    pub fn hit_slop_overlaps(&self, root: NodeId) -> Result<Vec<[NodeId; 2]>, FormaError> {
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        self.input
            .hit_slop_overlaps(&self.scene.tree, &self.geometry, &self.ax, min_hit, root)
    }
    /// 同父兄弟热区碰撞推挤偏移(显式 Lint 查询)。
    pub fn slop_push_offsets(
        &self,
        root: NodeId,
    ) -> Result<BTreeMap<NodeId, [f32; 2]>, FormaError> {
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        self.input
            .slop_push_offsets(&self.scene.tree, &self.geometry, &self.ax, min_hit, root)
    }
    /// 含推挤偏移的世界坐标热区矩形。
    #[must_use]
    pub fn slop_rect_pushed(&self, node: NodeId, root: NodeId) -> Option<Rect> {
        let rect = self.slop_rect(node)?;
        let [dx, dy] = self
            .slop_push_offsets(root)
            .ok()?
            .get(&node)
            .copied()
            .unwrap_or([0.0, 0.0]);
        Some(Rect {
            x: rect.x + dx,
            y: rect.y + dy,
            width: rect.width,
            height: rect.height,
        })
    }

    // -----------------------------------------------------------------------
    // 滚动与动效运行时
    // -----------------------------------------------------------------------

    /// 沿命中节点向上查找最近可滚动祖先并累加偏移(供 `scroll_by` 与 Wheel 共用)。
    pub(super) fn scroll_from_hit(
        &mut self,
        mut node: NodeId,
        delta_y: f32,
        min_step: f32,
    ) -> Result<bool, FormaError> {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return Ok(false);
        }
        loop {
            if self
                .scene
                .styles
                .get(node)
                .is_some_and(|s| s.overflow.y != Overflow::Visible)
            {
                let max = self.max_scroll(node);
                let current = self.motion.scroll.get(node).copied().unwrap_or(0.0);
                let next = (current + delta_y).clamp(0.0, max);
                if (next - current).abs() <= min_step {
                    return Ok(false);
                }
                self.motion.scroll.insert(node, next);
                self.scene.mark_geometry_dirty();
                return Ok(true);
            }
            match self.scene.tree.parent(node)? {
                Some(parent) => node = parent,
                None => return Ok(false),
            }
        }
    }

    /// Scroll the nearest enclosing scrollable container at `point` by `delta_y` (dp).
    pub fn scroll_by(&mut self, point: Point<f32>, delta_y: f32) -> bool {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return false;
        }
        let min_hit = self.visual.adaptive_env.primary_pointer.min_hit_px();
        let hit =
            if let Some(overlay_hit) = self.hit_test_overlay_only(&self.geometry, min_hit, point) {
                Some(overlay_hit)
            } else if matches!(
                hit_test_native_views(&self.native_view_slots, point.x, point.y),
                NativeViewHitResult::NativeView(_)
            ) {
                return false;
            } else {
                self.input
                    .hit_test(&self.geometry, &self.ax, min_hit, point)
                    .or_else(|| {
                        self.geometry
                            .paint_order()
                            .iter()
                            .rev()
                            .copied()
                            .find(|&id| {
                                let Some(entry) = self.geometry.get(id) else {
                                    return false;
                                };
                                entry.clip_rect.is_none_or(|c| rect_contains(c, point))
                                    && rect_contains(entry.world_rect, point)
                            })
                    })
            };
        let Some(node) = hit else {
            return false;
        };
        if self.blocked_by_modal_scrim(Some(node)) {
            return false;
        }
        self.scroll_from_hit(node, delta_y, 0.01).unwrap_or(false)
    }

    /// Wheel 滚动(单次命中测试,遵循活跃 `modal_scrim` 阻断)。
    pub fn scroll_wheel(
        &mut self,
        root: NodeId,
        at: Point<f32>,
        delta_y: f32,
    ) -> Result<bool, FormaError> {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return Ok(false);
        }
        let Some(hit) = self.hit_test_scrolled(root, at)? else {
            return Ok(false);
        };
        if self.blocked_by_modal_scrim(Some(hit)) {
            return Ok(false);
        }
        self.scroll_from_hit(hit, delta_y, f32::EPSILON)
    }

    /// 开始滚动惯性;0 等价于取消。
    pub fn begin_scroll_fling(&mut self, node: NodeId, velocity: f32) {
        if self.scene.tree.children(node).is_err() || !velocity.is_finite() {
            return;
        }
        if self.visual.adaptive_env.reduced_motion {
            self.motion.scroll_inertia.remove(node);
            return;
        }
        let mut inertia = ScrollInertia::default();
        if velocity.abs() > 0.0 {
            inertia.start(velocity);
        } else {
            inertia.stop();
        }
        self.motion.scroll_inertia.insert(node, inertia);
    }

    /// 是否有未静止的动效。
    #[must_use]
    pub fn motion_active(&self) -> bool {
        self.motion.is_active()
    }

    /// 推进所有滚动惯性与入场过渡,标记几何/绘制脏。
    pub fn step_motion(&mut self, dt_seconds: f32) -> usize {
        let mut moved = 0_usize;
        let nodes: Vec<NodeId> = self.motion.scroll_inertia.keys();
        for node in nodes {
            let max = self.max_scroll(node);
            let offset = self.motion.scroll.get(node).copied().unwrap_or(0.0);
            let Some(inertia) = self.motion.scroll_inertia.get_mut(node) else {
                continue;
            };
            let delta = inertia.step(dt_seconds, offset, max);
            if delta != 0.0 {
                self.motion
                    .scroll
                    .insert(node, (offset + delta).clamp(0.0, max));
                moved += 1;
            }
        }
        self.motion
            .scroll_inertia
            .retain(|_, inertia| inertia.is_active());
        moved += self.motion.step(dt_seconds);
        if moved > 0 {
            self.scene.mark_geometry_dirty();
        }
        moved
    }

    /// 设置动效物理弹簧表(DLP 热插拔)。
    pub fn set_motion_physics(&mut self, physics: MotionPhysicsTable) {
        self.motion_physics = physics;
    }

    /// 启动子树入场过渡(标记几何/绘制脏;若节点声明了 `transitions` 则按其掩码构建)。
    pub fn begin_enter_transition(&mut self, node: NodeId) {
        if self.visual.adaptive_env.reduced_motion || self.scene.tree.children(node).is_err() {
            return;
        }
        let spec = self.effective_enter_transition(node);
        self.motion.begin_enter(
            node,
            spec,
            self.motion_physics,
            self.visual.adaptive_env.reduced_motion,
        );
        self.scene.mark_geometry_dirty();
    }

    fn effective_enter_transition(&self, node: NodeId) -> TransitionSpec {
        let Some(rules) = self.node_transitions.get(node) else {
            return TransitionSpec::fade_rise();
        };
        let mut mask = 0u16;
        for rule in rules {
            match *rule {
                ModifierTransition::Spring { property_mask, .. }
                | ModifierTransition::LinearMs { property_mask, .. } => mask |= property_mask,
            }
        }
        let reduced = self.visual.adaptive_env.reduced_motion;
        TransitionSpec {
            spatial: SpringTier::Fast,
            effects: SpringTier::Default,
            offset_dp: if !reduced && (mask & TRANSITION_TRANSLATE) != 0 {
                (0.0, 8.0)
            } else {
                (0.0, 0.0)
            },
            scale_from: if !reduced && (mask & TRANSITION_SCALE) != 0 {
                0.92
            } else {
                1.0
            },
            fade: (mask & TRANSITION_OPACITY) != 0,
            shared_key: None,
        }
    }

    fn max_scroll(&self, node: NodeId) -> f32 {
        let Some(container) = self.cache.final_layout(node) else {
            return 0.0;
        };
        let mut bottom = 0.0f32;
        if let Ok(children) = self.scene.tree.children(node) {
            for child in children {
                if let Some(l) = self.cache.final_layout(child) {
                    bottom = bottom.max(l.location.y + l.size.height);
                }
            }
        }
        (bottom + container.padding.bottom - container.size.height).max(0.0)
    }

    /// 设置节点滚动偏移(垂直 px;标记几何/绘制脏)。
    pub fn set_scroll_offset(&mut self, node: NodeId, offset: f32) -> Result<(), FormaError> {
        if self.scene.tree.children(node).is_err() {
            return Err(FormaError::InvalidOperation {
                reason: "scroll target node does not exist".into(),
            });
        }
        let clamped = if offset.is_finite() {
            offset.max(0.0)
        } else {
            0.0
        };
        if self.motion.scroll.insert(node, clamped) != Some(clamped) {
            self.scene.mark_geometry_dirty();
        }
        Ok(())
    }

    // -----------------------------------------------------------------------
    // 焦点与键盘动作
    // -----------------------------------------------------------------------

    /// 压入焦点陷阱(模态对话框打开时调用):保存当前焦点并将焦点移入 `trap_root` 首项。
    pub fn push_focus_trap(&mut self, trap_root: NodeId) -> Result<(), FormaError> {
        self.scene.tree.flags(trap_root)?;
        let prev = self.ax.focus();
        self.focus_trap_stack.push((trap_root, prev));
        let mut focusables = Vec::new();
        self.input.collect_focusables(
            &self.scene.tree,
            &self.ax,
            trap_root,
            &self.focusables,
            &self.focus_orders,
            &mut focusables,
        )?;
        if let Some(&first) = focusables.first() {
            let _ = self.ax.set_focus(Some(first));
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    /// 弹出栈顶焦点陷阱并精确恢复打开前焦点(若仍存活)。
    pub fn pop_focus_trap(&mut self) -> Option<NodeId> {
        let (_trap_root, saved) = self.focus_trap_stack.pop()?;
        if let Some(node) = saved
            && self.ax.is_registered(node)
        {
            let _ = self.ax.set_focus(Some(node));
            self.scene.mark_paint_dirty();
            return Some(node);
        }
        let _ = self.ax.set_focus(None);
        self.scene.mark_paint_dirty();
        None
    }

    /// 当前栈顶焦点陷阱根节点(若有)。
    #[must_use]
    pub fn active_focus_trap(&self) -> Option<NodeId> {
        self.focus_trap_stack.last().map(|(trap, _)| *trap)
    }

    /// Tab/Shift+Tab 焦点遍历(若存在活跃焦点陷阱,则严格限制在弹窗子树内循环)。
    pub fn focus_step(&mut self, root: NodeId, forward: bool) -> Result<(), FormaError> {
        let prev = self.ax.focus();
        let scope_root = self.active_focus_trap().unwrap_or(root);
        self.input.focus_step(
            &self.scene.tree,
            &mut self.ax,
            scope_root,
            &self.focusables,
            &self.focus_orders,
            forward,
        )?;
        if self.ax.focus() != prev {
            self.scene.mark_paint_dirty();
        }
        Ok(())
    }

    pub(super) fn apply_key_action(
        &mut self,
        root: NodeId,
        input: &EngineInput,
    ) -> Result<(), FormaError> {
        match input.key {
            Some(Key::Tab) => self.focus_step(root, !input.shift),
            Some(Key::Escape) => {
                if self.overlay_stack.last().is_some() {
                    let _ = self.pop_overlay();
                } else if self.active_focus_trap().is_some() {
                    let _ = self.pop_focus_trap();
                }
                Ok(())
            }
            Some(key @ (Key::Enter | Key::Space)) => {
                let Some(focused) = self.ax.focus() else {
                    return Ok(());
                };
                if let Some(leaf) =
                    self.editor
                        .text_edit_target(&self.scene.tree, &self.ax, &self.scene, focused)
                {
                    if key == Key::Space {
                        self.insert_text(leaf, " ");
                        return Ok(());
                    }
                    if self
                        .scene
                        .leaf_texts
                        .get(leaf)
                        .is_some_and(|item| item.multiline)
                    {
                        self.editor.last_edit.remove(leaf);
                        self.insert_text(leaf, "\n");
                        return Ok(());
                    }
                }
                if self
                    .scene
                    .action_intents
                    .get(focused)
                    .is_some_and(|intent| intent.is_destructive())
                {
                    self.blocked_actions += 1;
                    return Ok(());
                }
                self.bus
                    .dispatch(&self.scene.tree, EventType::Click, input.source, focused)?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    // -----------------------------------------------------------------------
    // 选择容器联动(AX-M19)
    // -----------------------------------------------------------------------

    /// 节点的选择容器(最近的锚点祖先恰为 `Role::List`)。
    pub fn selection_container(&self, node: NodeId) -> Result<Option<NodeId>, FormaError> {
        let mut cursor = self.scene.tree.parent(node)?;
        while let Some(ancestor) = cursor {
            if let Ok(role) = self.ax.role(ancestor)
                && is_anchor(role)
            {
                return Ok((role == Role::List).then_some(ancestor));
            }
            cursor = self.scene.tree.parent(ancestor)?;
        }
        Ok(None)
    }

    /// 选择容器的语义子项(文档序)。
    pub fn selection_items(&self, container: NodeId) -> Result<Vec<NodeId>, FormaError> {
        self.require_list(container)?;
        self.scene.tree.semantic_children(container, |node| {
            self.ax.is_registered(node) && self.ax.role(node).is_ok_and(is_anchor)
        })
    }

    /// 选择容器当前选中的语义子项。
    pub fn selection(&self, container: NodeId) -> Result<Vec<NodeId>, FormaError> {
        Ok(self
            .selection_items(container)?
            .into_iter()
            .filter(|item| {
                self.ax
                    .states(*item)
                    .is_ok_and(|states| states.intersects(AxStates::SELECTED))
            })
            .collect())
    }

    /// 选择容器是否多选。
    pub fn is_multiselectable(&self, container: NodeId) -> Result<bool, FormaError> {
        self.require_list(container)?;
        Ok(self
            .ax
            .states(container)?
            .intersects(AxStates::MULTISELECTABLE))
    }

    /// 切换选择容器单选/多选模式。
    pub fn set_multiselectable(
        &mut self,
        container: NodeId,
        multiselectable: bool,
    ) -> Result<(), FormaError> {
        self.require_list(container)?;
        if !multiselectable && self.selection(container)?.len() > 1 {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "list ({}, {}) has multiple selected items; clear them before making it single-select",
                    container.index, container.generation
                ),
            });
        }
        let current = self.ax.states(container)?;
        let next = if multiselectable {
            current.union(AxStates::MULTISELECTABLE)
        } else {
            current.minus(AxStates::MULTISELECTABLE)
        };
        self.ax.update_states(container, next)
    }

    /// 选中或取消选中一个节点。
    pub fn set_selection(&mut self, node: NodeId, selected: bool) -> Result<(), FormaError> {
        if selected
            && let Some(container) = self.selection_container(node)?
            && !self.is_multiselectable(container)?
        {
            for item in self.selection(container)? {
                if item != node {
                    let current = self.ax.states(item)?;
                    self.ax
                        .update_states(item, current.minus(AxStates::SELECTED))?;
                }
            }
        }
        let current = self.ax.states(node)?;
        let next = if selected {
            current.union(AxStates::SELECTED)
        } else {
            current.minus(AxStates::SELECTED)
        };
        self.ax.update_states(node, next)
    }

    /// 整体替换选择容器的选中集合。
    pub fn replace_selection(
        &mut self,
        container: NodeId,
        items: &[NodeId],
    ) -> Result<(), FormaError> {
        self.require_list(container)?;
        if items.len() > 1 && !self.is_multiselectable(container)? {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "list ({}, {}) is single-select; make it multiselectable first",
                    container.index, container.generation
                ),
            });
        }
        let children = self.selection_items(container)?;
        if let Some(outsider) = items.iter().find(|item| !children.contains(item)) {
            return Err(FormaError::InvalidOperation {
                reason: format!(
                    "node ({}, {}) is not an item of list ({}, {})",
                    outsider.index, outsider.generation, container.index, container.generation
                ),
            });
        }
        for item in children {
            let current = self.ax.states(item)?;
            let next = if items.contains(&item) {
                current.union(AxStates::SELECTED)
            } else {
                current.minus(AxStates::SELECTED)
            };
            if next != current {
                self.ax.update_states(item, next)?;
            }
        }
        Ok(())
    }

    /// 归一单选列表的多余选中项。
    pub fn normalize_selection(&mut self, container: NodeId) -> Result<usize, FormaError> {
        self.require_list(container)?;
        if self.is_multiselectable(container)? {
            return Ok(0);
        }
        let (mut cleared, mut kept) = (0usize, false);
        for item in self.selection_items(container)? {
            let states = self.ax.states(item)?;
            if !states.intersects(AxStates::SELECTED) {
                continue;
            }
            if !kept {
                kept = true;
                continue;
            }
            self.ax
                .update_states(item, states.minus(AxStates::SELECTED))?;
            cleared += 1;
        }
        Ok(cleared)
    }

    /// 对全部已登记 `list` 容器执行归一。
    pub fn normalize_selections(&mut self) -> Result<usize, FormaError> {
        let lists: Vec<NodeId> = self
            .ax
            .entries()
            .filter(|(_, entry)| entry.role == Role::List)
            .map(|(node, _)| node)
            .collect();
        let mut cleared = 0usize;
        for list in lists {
            cleared += self.normalize_selection(list)?;
        }
        Ok(cleared)
    }

    fn require_list(&self, container: NodeId) -> Result<(), FormaError> {
        if self.ax.role(container) == Ok(Role::List) {
            return Ok(());
        }
        Err(FormaError::InvalidOperation {
            reason: format!(
                "node ({}, {}) is not a list container",
                container.index, container.generation
            ),
        })
    }
}

//! 输入路由器(`InputRouter`, SPEC-02-R2.3/R2.5):
//! 逆绘制序命中测试(基于 `GeometryIndex`)、`PointerDown → PointerUp` 捕获合成 `Click`、
//! 惰性 HitSlop 检测(无 O(N²) 预扫)与焦点遍历。

use std::collections::BTreeMap;

use forma_kernel::{AccessibilityTree, AxStates, FormaError, NodeArena, NodeId, Rect};
use forma_layout::Point;

use crate::geometry::GeometryIndex;

/// 点是否落在矩形内(半开区间)。
pub(crate) fn rect_contains(rect: Rect, point: Point<f32>) -> bool {
    point.x >= rect.x
        && point.y >= rect.y
        && point.x < rect.x + rect.width
        && point.y < rect.y + rect.height
}

/// 扩展矩形到指针模态最小热区(中心对齐)。
pub(crate) fn expand_hit_slop(rect: Rect, min_hit_px: f32) -> Rect {
    let dx = ((min_hit_px - rect.width) / 2.0).max(0.0);
    let dy = ((min_hit_px - rect.height) / 2.0).max(0.0);
    Rect {
        x: rect.x - dx,
        y: rect.y - dy,
        width: rect.width + 2.0 * dx,
        height: rect.height + 2.0 * dy,
    }
}

/// 连续指针拖拽捕获会话(ADR-021:G4 拖拽捕获)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub(crate) struct DragSession {
    /// 被捕获的目标节点。
    pub(crate) target: NodeId,
    /// 按下时的世界坐标。
    pub(crate) start: Point<f32>,
    /// 最近一次移动的世界坐标。
    pub(crate) last: Point<f32>,
    /// 是否已越过拖拽阈值进入活跃拖拽态。
    pub(crate) active: bool,
    /// 拖拽激活阈值(dp: `Fine = 4.0` / `Coarse = 8.0`)。
    pub(crate) threshold_dp: f32,
}

impl DragSession {
    /// 根据主指针精度新建拖拽会话。
    pub(crate) fn new(target: NodeId, start: Point<f32>, threshold_dp: f32) -> Self {
        Self {
            target,
            start,
            last: start,
            active: false,
            threshold_dp,
        }
    }

    /// 更新当前指针坐标并在越过阈值后标记 `active = true`。
    pub(crate) fn update(&mut self, point: Point<f32>) {
        self.last = point;
        if !self.active {
            let dx = point.x - self.start.x;
            let dy = point.y - self.start.y;
            if (dx * dx + dy * dy).sqrt() >= self.threshold_dp {
                self.active = true;
            }
        }
    }

    /// 相对于按下点的累计位移。
    pub(crate) fn delta(&self) -> Point<f32> {
        Point {
            x: self.last.x - self.start.x,
            y: self.last.y - self.start.y,
        }
    }
}

/// 输入路由器状态。
#[derive(Default)]
pub(crate) struct InputRouter {
    /// 最近一次 `PointerDown` 捕获的目标(用于 `PointerUp` 合成 `Click`)。
    pub(crate) captured_target: Option<NodeId>,
    /// 当前活跃或待激活的指针拖拽会话(ADR-021)。
    pub(crate) drag_state: Option<DragSession>,
}

impl InputRouter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 如果捕获目标或拖拽目标落于已卸载子树中,清除捕获与拖拽态。
    pub(crate) fn clear_if_captured(&mut self, node: NodeId) {
        if self.captured_target == Some(node) {
            self.captured_target = None;
        }
        if self.drag_state.is_some_and(|d| d.target == node) {
            self.drag_state = None;
        }
    }

    /// 结束当前捕获与拖拽会话并返回旧会话。
    pub(crate) fn take_drag(&mut self) -> Option<DragSession> {
        self.drag_state.take()
    }

    /// 按绘制逆序(`paint_order` 降序)执行世界坐标命中测试(SPEC-02-AC3/AC4)。
    ///
    /// 同时尊重双轴 `clip_rect`、`fade.offset_y()` 与祖先 `scroll`;
    /// 交互节点做惰性 HitSlop 扩展判定,不在鼠标移动时跑全树 O(N²) 预扫。
    pub(crate) fn hit_test(
        &self,
        geometry: &GeometryIndex,
        ax: &AccessibilityTree,
        min_hit_px: f32,
        point: Point<f32>,
    ) -> Option<NodeId> {
        for &node in geometry.paint_order().iter().rev() {
            let Some(entry) = geometry.get(node) else {
                continue;
            };
            if let Some(clip) = entry.clip_rect
                && !rect_contains(clip, point)
            {
                continue;
            }
            if rect_contains(entry.world_rect, point) {
                return Some(node);
            }
            if ax.role(node).is_ok_and(|role| role.is_interactive()) {
                let slop = expand_hit_slop(entry.world_rect, min_hit_px);
                if rect_contains(slop, point) {
                    return Some(node);
                }
            }
        }
        None
    }

    /// 交互节点的世界坐标 HitSlop 热区矩形(基于 `GeometryIndex`)。
    #[must_use]
    pub(crate) fn slop_rect(
        &self,
        geometry: &GeometryIndex,
        ax: &AccessibilityTree,
        min_hit_px: f32,
        node: NodeId,
    ) -> Option<Rect> {
        let entry = geometry.get(node)?;
        ax.role(node).ok().filter(|r| r.is_interactive())?;
        Some(expand_hit_slop(entry.world_rect, min_hit_px))
    }

    /// 同父兄弟间 HitSlop 热区重叠对(显式 Lint 查询)。
    pub(crate) fn hit_slop_overlaps(
        &self,
        tree: &NodeArena,
        geometry: &GeometryIndex,
        ax: &AccessibilityTree,
        min_hit_px: f32,
        root: NodeId,
    ) -> Result<Vec<[NodeId; 2]>, FormaError> {
        let mut pairs = Vec::new();
        self.collect_slop_overlaps(tree, geometry, ax, min_hit_px, root, &mut pairs)?;
        pairs.sort();
        pairs.dedup();
        Ok(pairs)
    }

    fn collect_slop_overlaps(
        &self,
        tree: &NodeArena,
        geometry: &GeometryIndex,
        ax: &AccessibilityTree,
        min_hit_px: f32,
        node: NodeId,
        pairs: &mut Vec<[NodeId; 2]>,
    ) -> Result<(), FormaError> {
        let mut rects: Vec<(NodeId, Rect)> = Vec::new();
        for child in tree.children(node)? {
            if let Some(rect) = self.slop_rect(geometry, ax, min_hit_px, child) {
                rects.push((child, rect));
            }
            self.collect_slop_overlaps(tree, geometry, ax, min_hit_px, child, pairs)?;
        }
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (a, ra) = rects[i];
                let (b, rb) = rects[j];
                let overlaps = ra.x < rb.x + rb.width
                    && rb.x < ra.x + ra.width
                    && ra.y < rb.y + rb.height
                    && rb.y < ra.y + ra.height;
                if overlaps {
                    pairs.push([a.min(b), a.max(b)]);
                }
            }
        }
        Ok(())
    }

    /// 同父兄弟热区碰撞的查询期推挤偏移(显式 Lint 查询,不在鼠标移动热路径执行)。
    pub(crate) fn slop_push_offsets(
        &self,
        tree: &NodeArena,
        geometry: &GeometryIndex,
        ax: &AccessibilityTree,
        min_hit_px: f32,
        root: NodeId,
    ) -> Result<BTreeMap<NodeId, [f32; 2]>, FormaError> {
        let mut pushes = BTreeMap::new();
        self.collect_slop_pushes(tree, geometry, ax, min_hit_px, root, &mut pushes)?;
        Ok(pushes)
    }

    fn collect_slop_pushes(
        &self,
        tree: &NodeArena,
        geometry: &GeometryIndex,
        ax: &AccessibilityTree,
        min_hit_px: f32,
        node: NodeId,
        pushes: &mut BTreeMap<NodeId, [f32; 2]>,
    ) -> Result<(), FormaError> {
        let mut rects: Vec<(NodeId, Rect)> = Vec::new();
        for child in tree.children(node)? {
            if let Some(rect) = self.slop_rect(geometry, ax, min_hit_px, child) {
                rects.push((child, rect));
            }
            self.collect_slop_pushes(tree, geometry, ax, min_hit_px, child, pushes)?;
        }
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (a, ra) = rects[i];
                let (b, rb) = rects[j];
                let ox = (ra.x + ra.width).min(rb.x + rb.width) - ra.x.max(rb.x);
                let oy = (ra.y + ra.height).min(rb.y + rb.height) - ra.y.max(rb.y);
                if ox <= 0.0 || oy <= 0.0 {
                    continue;
                }
                let (axis, overlap) = if ox <= oy { (0usize, ox) } else { (1usize, oy) };
                let (left, right) = if axis == 0 {
                    if ra.x <= rb.x { (a, b) } else { (b, a) }
                } else if ra.y <= rb.y {
                    (a, b)
                } else {
                    (b, a)
                };
                let half = overlap / 2.0;
                pushes.entry(left).or_insert([0.0, 0.0])[axis] -= half;
                pushes.entry(right).or_insert([0.0, 0.0])[axis] += half;
            }
        }
        Ok(())
    }

    /// 文档序(DFS 先序)收集可聚焦节点;DISABLED 节点跳过。
    pub(crate) fn collect_focusables(
        &self,
        tree: &NodeArena,
        ax: &AccessibilityTree,
        root: NodeId,
        out: &mut Vec<NodeId>,
    ) -> Result<(), FormaError> {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let role = ax.role(node).ok();
            let disabled = ax
                .states(node)
                .map(|s| s.intersects(AxStates::DISABLED))
                .unwrap_or(false);
            if role.map(|r| r.is_interactive()).unwrap_or(false) && !disabled {
                out.push(node);
            }
            let mut children = tree.children(node)?;
            children.reverse();
            stack.extend(children);
        }
        Ok(())
    }

    /// Tab/Shift+Tab 焦点遍历。
    pub(crate) fn focus_step(
        &self,
        tree: &NodeArena,
        ax: &mut AccessibilityTree,
        root: NodeId,
        forward: bool,
    ) -> Result<(), FormaError> {
        let mut nodes = Vec::new();
        self.collect_focusables(tree, ax, root, &mut nodes)?;
        if nodes.is_empty() {
            return Ok(());
        }
        let current = ax.focus();
        let index = current.and_then(|c| nodes.iter().position(|n| *n == c));
        let next = match (index, forward) {
            (Some(i), true) => nodes[(i + 1) % nodes.len()],
            (Some(i), false) => nodes[(i + nodes.len() - 1) % nodes.len()],
            (None, true) => nodes[0],
            (None, false) => nodes[nodes.len() - 1],
        };
        ax.set_focus(Some(next))
    }
}

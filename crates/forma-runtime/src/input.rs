//! 输入路由器(`InputRouter`, SPEC-02-R2.3/R2.5)与统一手势竞技场(`GestureArena`):
//! 逆绘制序命中测试(基于 `GeometryIndex`)、多指针手势识别/组合、
//! `PointerDown → PointerUp` 捕获合成 `Click`(拖拽抑制)、
//! 惰性 HitSlop 检测(无 O(N²) 预扫)与焦点遍历。

use std::collections::BTreeMap;

use forma_kernel::{
    AccessibilityTree, AxStates, EventType, FormaError, NodeArena, NodeId, NodeTable, Rect, Role,
};
use forma_layout::Point;

use crate::geometry::GeometryIndex;

/// 精细指针(鼠标/触控笔)拖拽激活阈值(dp)。
pub const DRAG_THRESHOLD_FINE_DP: f32 = 4.0;
/// 粗略指针(触摸)拖拽激活阈值(dp)。
pub const DRAG_THRESHOLD_COARSE_DP: f32 = 8.0;
/// 双击判定时间窗(纳秒,300ms)。
pub const DOUBLE_TAP_WINDOW_NS: u64 = 300_000_000;
/// 长按判定时长(纳秒,500ms)。
pub const LONG_PRESS_DURATION_NS: u64 = 500_000_000;
/// 边缘滑动热区宽度(dp)。
pub const EDGE_SWIPE_ZONE_DP: f32 = 24.0;
/// 双击两次抬起之间的最大位置偏移(dp)。
const DOUBLE_TAP_MAX_SLOP_DP: f32 = 24.0;

/// 边缘滑动方位。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum Edge {
    /// 起始侧(LTR 左边缘)。
    Leading,
    /// 结束侧(LTR 右边缘)。
    Trailing,
    /// 顶部边缘。
    Top,
    /// 底部边缘。
    Bottom,
}

/// 拖拽轴向约束。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum GestureAxis {
    /// 自由二维拖拽。
    Free,
    /// 仅水平方向。
    Horizontal,
    /// 仅垂直方向。
    Vertical,
}

/// 手势识别器描述(支持组合)。
#[derive(Clone, Debug, PartialEq)]
pub enum Gesture {
    /// 单击。
    Tap,
    /// 双击(指定时间窗,纳秒)。
    DoubleTap {
        /// 两次点击的最大间隔(纳秒)。
        window_ns: u64,
    },
    /// 长按(指定按住时长,纳秒)。
    LongPress {
        /// 触发长按的最短按住时长(纳秒)。
        duration_ns: u64,
    },
    /// 连续拖拽。
    Drag {
        /// 拖拽轴向约束。
        axis: GestureAxis,
        /// 可选阈值覆盖(dp;未指定时用指针精度默认阈值)。
        threshold_dp: Option<f32>,
    },
    /// 双指捏合缩放。
    Pinch,
    /// 连续平移。
    Pan,
    /// 边缘滑动。
    EdgeSwipe {
        /// 触发边缘。
        edge: Edge,
        /// 边缘检测区宽度(dp)。
        zone_dp: f32,
    },
    /// 组合手势。
    Combine(GestureCombinator, Vec<Gesture>),
}

/// 手势组合策略。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum GestureCombinator {
    /// 互斥:先胜出的子手势锁死,其余取消。
    Exclusive,
    /// 并行:全部子手势独立评估并派发。
    Simultaneous,
    /// 顺序:前一个完成后才激活下一个。
    Sequence,
}

/// 连续手势阶段。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum GesturePhase {
    /// 越过阈值开始。
    Began,
    /// 持续更新。
    Changed,
    /// 正常结束。
    Ended,
    /// 被取消/卸载中断。
    Cancelled,
}

/// 手势竞技场产出的语义结果。
#[derive(Clone, Debug, PartialEq)]
pub enum GestureOutcome {
    /// 单击完成。
    Tap {
        /// 目标节点。
        node: NodeId,
        /// 抬起坐标。
        at: Point<f32>,
    },
    /// 双击完成。
    DoubleTap {
        /// 目标节点。
        node: NodeId,
        /// 第二次抬起坐标。
        at: Point<f32>,
    },
    /// 长按触发。
    LongPress {
        /// 目标节点。
        node: NodeId,
        /// 触发坐标。
        at: Point<f32>,
    },
    /// 拖拽状态更新。
    Drag {
        /// 目标节点。
        node: NodeId,
        /// 当前阶段。
        phase: GesturePhase,
        /// 相对按下点的累计位移。
        delta: Point<f32>,
    },
    /// 捏合缩放更新。
    Pinch {
        /// 目标节点。
        node: NodeId,
        /// 当前阶段。
        phase: GesturePhase,
        /// 相对初始双指距离的缩放倍率。
        scale: f32,
    },
    /// 平移更新。
    Pan {
        /// 目标节点。
        node: NodeId,
        /// 当前阶段。
        phase: GesturePhase,
        /// 相对按下点的累计位移。
        delta: Point<f32>,
    },
    /// 边缘滑动更新。
    EdgeSwipe {
        /// 目标节点。
        node: NodeId,
        /// 起始边缘。
        edge: Edge,
        /// 当前阶段。
        phase: GesturePhase,
        /// 相对按下点的累计位移。
        delta: Point<f32>,
    },
}

impl GestureOutcome {
    /// 目标节点句柄。
    #[must_use]
    pub const fn node(&self) -> NodeId {
        match *self {
            Self::Tap { node, .. }
            | Self::DoubleTap { node, .. }
            | Self::LongPress { node, .. }
            | Self::Drag { node, .. }
            | Self::Pinch { node, .. }
            | Self::Pan { node, .. }
            | Self::EdgeSwipe { node, .. } => node,
        }
    }
}

/// 手势无障碍替代动作(EI-08)。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GestureA11yFallback {
    /// 等价语义动作名。
    pub action_name: String,
    /// 可选快捷键提示。
    pub shortcut_hint: Option<String>,
}

/// 绑定在节点上的手势声明与无障碍退路。
#[derive(Clone, Debug, PartialEq)]
pub struct GestureBinding {
    /// 手势定义。
    pub gesture: Gesture,
    /// 可选无障碍替代操作(交互节点缺失将被审计标记)。
    pub fallback: Option<GestureA11yFallback>,
}

/// 单个活跃指针的跟踪状态。
#[derive(Clone, Debug)]
struct PointerTrack {
    target: Option<NodeId>,
    start: Point<f32>,
    last: Point<f32>,
    down_ns: u64,
    threshold_dp: f32,
    drag_active: bool,
    long_press_fired: bool,
    emitted_non_tap: bool,
    /// 每个绑定树路径的运行期进度(如拖拽是否已 Began、Sequence 当前阶段、Exclusive 胜出分支)。
    node_states: Vec<(Vec<usize>, PathState)>,
}

fn path_state_get<'a>(
    states: &'a [(Vec<usize>, PathState)],
    path: &[usize],
) -> Option<&'a PathState> {
    states
        .iter()
        .find(|(k, _)| k.as_slice() == path)
        .map(|(_, v)| v)
}

fn path_state_entry_mut<'a>(
    states: &'a mut Vec<(Vec<usize>, PathState)>,
    path: &[usize],
) -> &'a mut PathState {
    let pos = match states.iter().position(|(k, _)| k.as_slice() == path) {
        Some(i) => i,
        None => {
            states.push((path.to_vec(), PathState::default()));
            states.len() - 1
        }
    };
    &mut states[pos].1
}

#[derive(Copy, Clone, Debug, Default)]
struct PathState {
    began: bool,
    completed: bool,
    seq_stage: usize,
    exclusive_winner: Option<usize>,
}

#[derive(Copy, Clone, Debug)]
struct PinchState {
    node: NodeId,
    initial_dist: f32,
    active: bool,
}

fn distance(a: Point<f32>, b: Point<f32>) -> f32 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    (dx * dx + dy * dy).sqrt()
}

fn project_axis(dx: f32, dy: f32, axis: GestureAxis) -> (f32, Point<f32>) {
    match axis {
        GestureAxis::Free => ((dx * dx + dy * dy).sqrt(), Point { x: dx, y: dy }),
        GestureAxis::Horizontal => (dx.abs(), Point { x: dx, y: 0.0 }),
        GestureAxis::Vertical => (dy.abs(), Point { x: 0.0, y: dy }),
    }
}

fn in_edge_zone(
    start: Point<f32>,
    edge: Edge,
    zone_dp: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> bool {
    if !start.x.is_finite() || !start.y.is_finite() {
        return false;
    }
    let zone = if zone_dp.is_finite() {
        zone_dp.max(0.0)
    } else {
        return false;
    };
    match edge {
        Edge::Leading => {
            viewport_w.is_finite() && viewport_w > 0.0 && (0.0..=zone).contains(&start.x)
        }
        Edge::Trailing => {
            viewport_w.is_finite()
                && viewport_w > 0.0
                && ((viewport_w - zone).max(0.0)..=viewport_w).contains(&start.x)
        }
        Edge::Top => viewport_h.is_finite() && viewport_h > 0.0 && (0.0..=zone).contains(&start.y),
        Edge::Bottom => {
            viewport_h.is_finite()
                && viewport_h > 0.0
                && ((viewport_h - zone).max(0.0)..=viewport_h).contains(&start.y)
        }
    }
}

/// 统一手势竞技场(多指针、组合器、拖拽抑制点击、EI-08 退路审计)。
#[derive(Default)]
pub struct GestureArena {
    bindings: NodeTable<Vec<GestureBinding>>,
    pointers: Vec<(u32, PointerTrack)>,
    last_tap: NodeTable<(u64, Point<f32>)>,
    pinch_state: Option<PinchState>,
    viewport_w: Option<f32>,
    viewport_h: f32,
}

impl GestureArena {
    /// 构造空手势竞技场。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 同步视口尺寸(供 `Edge::Leading`/`Trailing`/`Top`/`Bottom` 边缘区判定使用)。
    /// `viewport_w` 以 `Option<f32>` 存储，显式 `0.0` 不会回退到 `feed_pointer` 入参。
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport_w = Some(if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        });
        self.viewport_h = if height.is_finite() {
            height.max(0.0)
        } else {
            0.0
        };
    }

    /// 判断节点是否登记了至少一个手势绑定。
    #[must_use]
    pub fn has_bindings(&self, node: NodeId) -> bool {
        self.bindings.get(node).is_some_and(|v| !v.is_empty())
    }

    /// 为节点登记一个手势绑定。
    pub fn register(&mut self, node: NodeId, binding: GestureBinding) {
        if let Some(list) = self.bindings.get_mut(node) {
            list.push(binding);
        } else {
            self.bindings.insert(node, vec![binding]);
        }
    }

    /// Snapshot all gesture bindings registered on `node` for transactional rollback.
    pub(crate) fn snapshot_bindings(&self, node: NodeId) -> Vec<GestureBinding> {
        self.bindings.get(node).cloned().unwrap_or_default()
    }

    /// Restore gesture bindings on `node` from a rollback snapshot.
    pub(crate) fn restore_bindings(&mut self, node: NodeId, bindings: Vec<GestureBinding>) {
        if bindings.is_empty() {
            self.bindings.remove(node);
        } else {
            self.bindings.insert(node, bindings);
        }
    }

    /// 原子卸载节点的所有手势绑定、点击历史与进行中指针跟踪。
    pub fn remove_node(&mut self, node: NodeId) {
        self.bindings.remove(node);
        self.last_tap.remove(node);
        self.pointers
            .retain(|(_, track)| track.target != Some(node));
        if self.pinch_state.is_some_and(|p| p.node == node) {
            self.pinch_state = None;
        }
    }

    fn pointer_mut(&mut self, pointer_id: u32) -> Option<&mut PointerTrack> {
        let idx = self
            .pointers
            .binary_search_by_key(&pointer_id, |(k, _)| *k)
            .ok()?;
        Some(&mut self.pointers[idx].1)
    }

    fn pointer_ref(&self, pointer_id: u32) -> Option<&PointerTrack> {
        let idx = self
            .pointers
            .binary_search_by_key(&pointer_id, |(k, _)| *k)
            .ok()?;
        Some(&self.pointers[idx].1)
    }

    /// 喂入一条指针事件,返回产生的手势结果与是否抑制合成 `Click`。
    #[allow(clippy::too_many_arguments)]
    pub fn feed_pointer(
        &mut self,
        pointer_id: u32,
        event_type: EventType,
        target: Option<NodeId>,
        at: Point<f32>,
        now_ns: u64,
        threshold_dp: f32,
        viewport_w: f32,
    ) -> (Vec<GestureOutcome>, bool) {
        let mut outcomes = Vec::new();
        match event_type {
            EventType::PointerDown => {
                let track = PointerTrack {
                    target,
                    start: at,
                    last: at,
                    down_ns: now_ns,
                    threshold_dp,
                    drag_active: false,
                    long_press_fired: false,
                    emitted_non_tap: false,
                    node_states: Vec::new(),
                };
                match self.pointers.binary_search_by_key(&pointer_id, |(k, _)| *k) {
                    Ok(idx) => self.pointers[idx].1 = track,
                    Err(idx) => self.pointers.insert(idx, (pointer_id, track)),
                }
                if self.pointers.len() == 2 {
                    let mut pts = self.pointers.iter().map(|(_, t)| t);
                    if let (Some(p0), Some(p1)) = (pts.next(), pts.next())
                        && let Some(node) = p0.target.or(p1.target)
                    {
                        let initial_dist = distance(p0.last, p1.last).max(1.0);
                        self.pinch_state = Some(PinchState {
                            node,
                            initial_dist,
                            active: false,
                        });
                    }
                }
                (outcomes, false)
            }
            EventType::PointerMove => {
                // 先更新当前指针基础位置;仅当目标没有显式 Drag 绑定时才启用默认拖拽兜底。
                let Some(track) = self.pointer_mut(pointer_id) else {
                    return (outcomes, false);
                };
                track.last = at;
                let dist = distance(track.start, at);
                let target_node = track.target;
                let threshold_dp = track.threshold_dp;
                let has_explicit_drag = target_node
                    .and_then(|node| self.bindings.get(node))
                    .is_some_and(|list| list.iter().any(|b| gesture_contains_drag(&b.gesture)));
                if !has_explicit_drag
                    && let Some(track) = self.pointer_mut(pointer_id)
                    && !track.drag_active
                    && dist >= threshold_dp
                    && track.target.is_some()
                {
                    track.drag_active = true;
                    track.emitted_non_tap = true;
                }

                // 双指捏合检测。
                if self.pointers.len() >= 2
                    && let Some(mut pinch) = self.pinch_state
                {
                    let mut pts = self.pointers.iter().map(|(_, t)| t);
                    if let (Some(p0), Some(p1)) = (pts.next(), pts.next()) {
                        let cur_dist = distance(p0.last, p1.last);
                        let scale = cur_dist / pinch.initial_dist.max(1.0);
                        let phase = if pinch.active {
                            GesturePhase::Changed
                        } else {
                            pinch.active = true;
                            GesturePhase::Began
                        };
                        self.pinch_state = Some(pinch);
                        if self.node_accepts_pinch(pinch.node) {
                            outcomes.push(GestureOutcome::Pinch {
                                node: pinch.node,
                                phase,
                                scale,
                            });
                            if let Some(t) = self.pointer_mut(pointer_id) {
                                t.emitted_non_tap = true;
                            }
                        }
                    }
                }

                // 评估目标节点绑定的手势树。
                let effective_vw = self.viewport_w.unwrap_or(viewport_w);
                let viewport_h = self.viewport_h;
                if let Some(node) = target_node
                    && let Some(bindings) = self.bindings.get(node).cloned()
                    && let Some(track) = self.pointer_mut(pointer_id)
                {
                    let mut phase = GestureEvalPhase::Move {
                        now_ns,
                        viewport_w: effective_vw,
                        viewport_h,
                    };
                    for (idx, binding) in bindings.iter().enumerate() {
                        let mut path = vec![idx];
                        eval_gesture(
                            &binding.gesture,
                            &mut path,
                            node,
                            track,
                            &mut phase,
                            &mut outcomes,
                        );
                    }
                }
                (outcomes, false)
            }
            EventType::PointerUp => {
                let Ok(idx) = self.pointers.binary_search_by_key(&pointer_id, |(k, _)| *k) else {
                    return (outcomes, false);
                };
                let mut track = self.pointers.remove(idx).1;
                track.last = at;
                if let Some(pinch) = self.pinch_state
                    && self.pointers.len() < 2
                {
                    if pinch.active && self.node_accepts_pinch(pinch.node) {
                        outcomes.push(GestureOutcome::Pinch {
                            node: pinch.node,
                            phase: GesturePhase::Ended,
                            scale: 1.0,
                        });
                    }
                    self.pinch_state = None;
                }

                let mut suppress_click =
                    track.drag_active || track.emitted_non_tap || track.long_press_fired;

                if let Some(node) = track.target
                    && let Some(bindings) = self.bindings.get(node).cloned()
                {
                    // 先快照上一次点击记录,避免同一 PointerUp 中 Tap 写入后被紧随的 DoubleTap 误判为双击。
                    let prev_tap = self.last_tap.get(node).copied();
                    let mut tap_fired = false;
                    let mut double_tap_fired = false;
                    let mut phase = GestureEvalPhase::Up {
                        now_ns,
                        suppress_tap: suppress_click,
                        prev_tap,
                        tap_fired: &mut tap_fired,
                        double_tap_fired: &mut double_tap_fired,
                    };
                    for (idx, binding) in bindings.iter().enumerate() {
                        let mut path = vec![idx];
                        eval_gesture(
                            &binding.gesture,
                            &mut path,
                            node,
                            &mut track,
                            &mut phase,
                            &mut outcomes,
                        );
                    }
                    if track.emitted_non_tap || track.long_press_fired || track.drag_active {
                        suppress_click = true;
                    }
                    if double_tap_fired {
                        self.last_tap.remove(node);
                    } else if tap_fired
                        || (!suppress_click
                            && bindings
                                .iter()
                                .any(|b| gesture_contains_double_tap(&b.gesture)))
                    {
                        self.last_tap.insert(node, (now_ns, track.last));
                    }
                }
                (outcomes, suppress_click)
            }
            _ => (outcomes, false),
        }
    }

    /// 返回当前任意活跃拖拽的目标节点与累计位移。
    #[must_use]
    pub fn active_drag_delta(&self) -> Option<(NodeId, Point<f32>)> {
        self.pointers.iter().find_map(|(_, track)| {
            if track.drag_active {
                track.target.map(|node| {
                    (
                        node,
                        Point {
                            x: track.last.x - track.start.x,
                            y: track.last.y - track.start.y,
                        },
                    )
                })
            } else {
                None
            }
        })
    }

    /// 指定节点是否正处于活跃拖拽态。
    #[must_use]
    pub fn is_dragging(&self, node: NodeId) -> bool {
        self.pointers
            .iter()
            .any(|(_, track)| track.drag_active && track.target == Some(node))
    }

    /// 供输入路由器在 `PointerMove` 时锁定已捕获的指针目标。
    pub(crate) fn captured_pointer_target(&self, pointer_id: u32) -> Option<NodeId> {
        self.pointer_ref(pointer_id).and_then(|t| t.target)
    }

    /// 指定指针自身是否正处于活跃拖拽态（避免多指下误受其他指针拖拽影响）。
    pub(crate) fn is_pointer_dragging(&self, pointer_id: u32) -> bool {
        self.pointer_ref(pointer_id)
            .is_some_and(|track| track.drag_active)
    }

    /// 取消指定指针跟踪(如浮层外部点击关闭或系统 `PointerCancel` 时防止遗留拖拽状态)。
    pub fn cancel_pointer(&mut self, pointer_id: u32) {
        if let Ok(idx) = self.pointers.binary_search_by_key(&pointer_id, |(k, _)| *k) {
            self.pointers.remove(idx);
        }
        if self.pointers.len() < 2 {
            self.pinch_state = None;
        }
    }

    /// 审计缺少无障碍替代动作(`fallback: None`)的交互节点(EI-08)。
    #[must_use]
    pub fn bindings_missing_fallback(&self, ax: &AccessibilityTree) -> Vec<NodeId> {
        let mut missing = Vec::new();
        self.bindings.for_each(|node, bindings| {
            let is_interactive = ax.role(node).is_ok_and(|role| role.is_interactive());
            if is_interactive && bindings.iter().any(|b| b.fallback.is_none()) {
                missing.push(node);
            }
        });
        missing
    }

    fn node_accepts_pinch(&self, node: NodeId) -> bool {
        self.bindings
            .get(node)
            .is_some_and(|list| list.iter().any(|b| gesture_contains_pinch(&b.gesture)))
    }
}

fn gesture_contains_pinch(gesture: &Gesture) -> bool {
    match gesture {
        Gesture::Pinch => true,
        Gesture::Combine(_, children) => children.iter().any(gesture_contains_pinch),
        _ => false,
    }
}

fn gesture_contains_drag(gesture: &Gesture) -> bool {
    match gesture {
        Gesture::Drag { .. } => true,
        Gesture::Combine(_, children) => children.iter().any(gesture_contains_drag),
        _ => false,
    }
}

fn gesture_contains_double_tap(gesture: &Gesture) -> bool {
    match gesture {
        Gesture::DoubleTap { .. } => true,
        Gesture::Combine(_, children) => children.iter().any(gesture_contains_double_tap),
        _ => false,
    }
}

enum GestureEvalPhase<'a> {
    Move {
        now_ns: u64,
        viewport_w: f32,
        viewport_h: f32,
    },
    Up {
        now_ns: u64,
        suppress_tap: bool,
        prev_tap: Option<(u64, Point<f32>)>,
        tap_fired: &'a mut bool,
        double_tap_fired: &'a mut bool,
    },
}

/// 连续手势(Drag/Pan/EdgeSwipe)在 `PointerMove` 阶段共享 Began/Changed 状态转换。
fn eval_continuous_move(
    path: &[usize],
    track: &mut PointerTrack,
    proj_dist: f32,
    threshold: f32,
    marks_drag: bool,
    make_outcome: impl FnOnce(GesturePhase) -> GestureOutcome,
    outcomes: &mut Vec<GestureOutcome>,
) -> bool {
    let state = path_state_entry_mut(&mut track.node_states, path);
    let phase = if state.began {
        GesturePhase::Changed
    } else if proj_dist >= threshold {
        state.began = true;
        if marks_drag {
            track.drag_active = true;
        }
        GesturePhase::Began
    } else {
        return false;
    };
    track.emitted_non_tap = true;
    outcomes.push(make_outcome(phase));
    true
}

fn eval_gesture(
    gesture: &Gesture,
    path: &mut Vec<usize>,
    node: NodeId,
    track: &mut PointerTrack,
    phase: &mut GestureEvalPhase<'_>,
    outcomes: &mut Vec<GestureOutcome>,
) -> bool {
    if let Gesture::Combine(combinator, children) = gesture {
        let is_move = matches!(phase, GestureEvalPhase::Move { .. });
        return match combinator {
            GestureCombinator::Simultaneous => {
                let mut any = false;
                for (i, child) in children.iter().enumerate() {
                    path.push(i);
                    any |= eval_gesture(child, path, node, track, phase, outcomes);
                    path.pop();
                }
                any
            }
            GestureCombinator::Exclusive => {
                if let Some(idx) =
                    path_state_get(&track.node_states, path).and_then(|s| s.exclusive_winner)
                {
                    let Some(child) = children.get(idx) else {
                        return false;
                    };
                    path.push(idx);
                    let fired = eval_gesture(child, path, node, track, phase, outcomes);
                    path.pop();
                    return fired;
                }
                for (i, child) in children.iter().enumerate() {
                    path.push(i);
                    let fired = eval_gesture(child, path, node, track, phase, outcomes);
                    path.pop();
                    if fired {
                        if is_move {
                            path_state_entry_mut(&mut track.node_states, path).exclusive_winner =
                                Some(i);
                        }
                        return true;
                    }
                }
                false
            }
            GestureCombinator::Sequence => {
                let stage = path_state_get(&track.node_states, path).map_or(0, |s| s.seq_stage);
                let Some(child) = children.get(stage) else {
                    return false;
                };
                path.push(stage);
                let fired = eval_gesture(child, path, node, track, phase, outcomes);
                path.pop();
                if is_move && fired && matches!(child, Gesture::LongPress { .. }) {
                    path_state_entry_mut(&mut track.node_states, path).seq_stage = stage + 1;
                }
                fired
            }
        };
    }

    let dx = track.last.x - track.start.x;
    let dy = track.last.y - track.start.y;
    let dist = (dx * dx + dy * dy).sqrt();
    match phase {
        GestureEvalPhase::Move {
            now_ns,
            viewport_w,
            viewport_h,
        } => match gesture {
            Gesture::Drag { axis, threshold_dp } => {
                let threshold = threshold_dp.unwrap_or(track.threshold_dp);
                let (proj_dist, delta) = project_axis(dx, dy, *axis);
                eval_continuous_move(
                    path,
                    track,
                    proj_dist,
                    threshold,
                    true,
                    |p| GestureOutcome::Drag {
                        node,
                        phase: p,
                        delta,
                    },
                    outcomes,
                )
            }
            Gesture::Pan => {
                let threshold = track.threshold_dp;
                let delta = Point { x: dx, y: dy };
                eval_continuous_move(
                    path,
                    track,
                    dist,
                    threshold,
                    false,
                    |p| GestureOutcome::Pan {
                        node,
                        phase: p,
                        delta,
                    },
                    outcomes,
                )
            }
            Gesture::EdgeSwipe { edge, zone_dp } => {
                if !in_edge_zone(track.start, *edge, *zone_dp, *viewport_w, *viewport_h) {
                    return false;
                }
                let threshold = track.threshold_dp;
                let delta = Point { x: dx, y: dy };
                eval_continuous_move(
                    path,
                    track,
                    dist,
                    threshold,
                    false,
                    |p| GestureOutcome::EdgeSwipe {
                        node,
                        edge: *edge,
                        phase: p,
                        delta,
                    },
                    outcomes,
                )
            }
            Gesture::LongPress { duration_ns } => {
                let state = path_state_entry_mut(&mut track.node_states, path);
                if !state.completed
                    && dist < track.threshold_dp
                    && now_ns.saturating_sub(track.down_ns) >= *duration_ns
                {
                    state.completed = true;
                    track.long_press_fired = true;
                    track.emitted_non_tap = true;
                    outcomes.push(GestureOutcome::LongPress {
                        node,
                        at: track.last,
                    });
                    true
                } else {
                    false
                }
            }
            _ => false,
        },
        GestureEvalPhase::Up {
            now_ns,
            suppress_tap,
            prev_tap,
            tap_fired,
            double_tap_fired,
        } => match gesture {
            Gesture::Drag { axis, .. } => {
                if !path_state_get(&track.node_states, path).is_some_and(|s| s.began) {
                    return false;
                }
                let (_, delta) = project_axis(dx, dy, *axis);
                outcomes.push(GestureOutcome::Drag {
                    node,
                    phase: GesturePhase::Ended,
                    delta,
                });
                true
            }
            Gesture::Pan => {
                if !path_state_get(&track.node_states, path).is_some_and(|s| s.began) {
                    return false;
                }
                outcomes.push(GestureOutcome::Pan {
                    node,
                    phase: GesturePhase::Ended,
                    delta: Point { x: dx, y: dy },
                });
                true
            }
            Gesture::EdgeSwipe { edge, .. } => {
                if !path_state_get(&track.node_states, path).is_some_and(|s| s.began) {
                    return false;
                }
                outcomes.push(GestureOutcome::EdgeSwipe {
                    node,
                    edge: *edge,
                    phase: GesturePhase::Ended,
                    delta: Point { x: dx, y: dy },
                });
                true
            }
            Gesture::LongPress { duration_ns } => {
                let completed =
                    path_state_get(&track.node_states, path).is_some_and(|s| s.completed);
                if !completed
                    && dist < track.threshold_dp
                    && now_ns.saturating_sub(track.down_ns) >= *duration_ns
                {
                    track.long_press_fired = true;
                    track.emitted_non_tap = true;
                    outcomes.push(GestureOutcome::LongPress {
                        node,
                        at: track.last,
                    });
                    true
                } else {
                    false
                }
            }
            Gesture::DoubleTap { window_ns } => {
                if *suppress_tap {
                    return false;
                }
                let max_slop = (track.threshold_dp * 4.0).max(DOUBLE_TAP_MAX_SLOP_DP);
                if let Some((prev_ns, prev_at)) = *prev_tap
                    && now_ns.saturating_sub(prev_ns) <= *window_ns
                    && distance(prev_at, track.last) <= max_slop
                {
                    **double_tap_fired = true;
                    outcomes.push(GestureOutcome::DoubleTap {
                        node,
                        at: track.last,
                    });
                    true
                } else {
                    false
                }
            }
            Gesture::Tap => {
                if *suppress_tap {
                    return false;
                }
                **tap_fired = true;
                outcomes.push(GestureOutcome::Tap {
                    node,
                    at: track.last,
                });
                true
            }
            _ => false,
        },
    }
}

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

/// 输入路由器状态。
#[derive(Default)]
pub(crate) struct InputRouter {
    /// 按 `pointer_id` 跟踪的 `PointerDown` 捕获目标(用于 `PointerUp` 合成 `Click` 与多指独立取消)。
    pub(crate) captured_targets: Vec<(u32, NodeId)>,
    /// 统一手势竞技场(取代独立 `drag_state: Option<DragSession>`)。
    pub(crate) arena: GestureArena,
}

impl InputRouter {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn captured(&self, pointer_id: u32) -> Option<NodeId> {
        let idx = self
            .captured_targets
            .binary_search_by_key(&pointer_id, |(k, _)| *k)
            .ok()?;
        Some(self.captured_targets[idx].1)
    }

    pub(crate) fn set_captured(&mut self, pointer_id: u32, node: NodeId) {
        match self
            .captured_targets
            .binary_search_by_key(&pointer_id, |(k, _)| *k)
        {
            Ok(idx) => self.captured_targets[idx].1 = node,
            Err(idx) => self.captured_targets.insert(idx, (pointer_id, node)),
        }
    }

    pub(crate) fn take_captured(&mut self, pointer_id: u32) -> Option<NodeId> {
        let idx = self
            .captured_targets
            .binary_search_by_key(&pointer_id, |(k, _)| *k)
            .ok()?;
        Some(self.captured_targets.remove(idx).1)
    }

    /// 如果捕获目标或手势绑定/活跃拖拽落于已卸载子树中,清除状态。
    pub(crate) fn clear_if_captured(&mut self, node: NodeId) {
        self.captured_targets.retain(|(_, target)| *target != node);
        self.arena.remove_node(node);
    }

    /// 按绘制逆序(`paint_order` 降序)执行世界坐标命中测试(SPEC-02-AC3/AC4)。
    ///
    /// 同时尊重双轴 `clip_rect`、过渡位移与祖先 `scroll`;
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

    /// 遍历同父兄弟间所有交互热区对(供重叠检测与推挤计算共用)。
    fn for_each_slop_pair(
        &self,
        tree: &NodeArena,
        geometry: &GeometryIndex,
        ax: &AccessibilityTree,
        min_hit_px: f32,
        node: NodeId,
        on_pair: &mut impl FnMut(NodeId, Rect, NodeId, Rect),
    ) -> Result<(), FormaError> {
        let mut rects: Vec<(NodeId, Rect)> = Vec::new();
        for child in tree.children(node)? {
            if let Some(rect) = self.slop_rect(geometry, ax, min_hit_px, child) {
                rects.push((child, rect));
            }
            self.for_each_slop_pair(tree, geometry, ax, min_hit_px, child, on_pair)?;
        }
        for i in 0..rects.len() {
            for j in i + 1..rects.len() {
                let (a, ra) = rects[i];
                let (b, rb) = rects[j];
                on_pair(a, ra, b, rb);
            }
        }
        Ok(())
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
        self.for_each_slop_pair(tree, geometry, ax, min_hit_px, root, &mut |a, ra, b, rb| {
            let overlaps = ra.x < rb.x + rb.width
                && rb.x < ra.x + ra.width
                && ra.y < rb.y + rb.height
                && rb.y < ra.y + ra.height;
            if overlaps {
                pairs.push([a.min(b), a.max(b)]);
            }
        })?;
        for i in 1..pairs.len() {
            let mut j = i;
            while j > 0 && pairs[j - 1] > pairs[j] {
                pairs.swap(j - 1, j);
                j -= 1;
            }
        }
        pairs.dedup();
        Ok(pairs)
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
        self.for_each_slop_pair(tree, geometry, ax, min_hit_px, root, &mut |a, ra, b, rb| {
            let ox = (ra.x + ra.width).min(rb.x + rb.width) - ra.x.max(rb.x);
            let oy = (ra.y + ra.height).min(rb.y + rb.height) - ra.y.max(rb.y);
            if ox <= 0.0 || oy <= 0.0 {
                return;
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
        })?;
        Ok(pushes)
    }

    /// 文档序(DFS 先序)收集可聚焦节点;`focusable` 显式覆盖交互角色,`DISABLED` 跳过,
    /// 并按 `focus_order` 升序稳定排序(未设置视为 `0`)。
    pub(crate) fn collect_focusables(
        &self,
        tree: &NodeArena,
        ax: &AccessibilityTree,
        root: NodeId,
        focusables: &NodeTable<bool>,
        focus_orders: &NodeTable<i16>,
        out: &mut Vec<NodeId>,
    ) -> Result<(), FormaError> {
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            let role = ax.role(node).ok();
            let disabled = ax
                .states(node)
                .map(|s| s.intersects(AxStates::DISABLED))
                .unwrap_or(false);
            let eligible = focusables
                .get(node)
                .copied()
                .unwrap_or_else(|| role.is_some_and(Role::is_interactive));
            if eligible && !disabled {
                out.push(node);
            }
            let mut children = tree.children(node)?;
            children.reverse();
            stack.extend(children);
        }
        if !focus_orders.is_empty() && out.iter().any(|node| focus_orders.get(*node).is_some()) {
            crate::geometry::stable_sort_nodes_by_i16(out, focus_orders);
        }
        Ok(())
    }

    /// Tab/Shift+Tab 焦点遍历。
    pub(crate) fn focus_step(
        &self,
        tree: &NodeArena,
        ax: &mut AccessibilityTree,
        root: NodeId,
        focusables: &NodeTable<bool>,
        focus_orders: &NodeTable<i16>,
        forward: bool,
    ) -> Result<(), FormaError> {
        let mut nodes = Vec::new();
        self.collect_focusables(tree, ax, root, focusables, focus_orders, &mut nodes)?;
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use forma_kernel::EventType;

    #[test]
    fn gesture_arena_suppresses_click_on_drag_and_clears_on_unmount() {
        let mut arena = GestureArena::new();
        let node = NodeId {
            index: 3,
            generation: 0,
        };
        arena.register(
            node,
            GestureBinding {
                gesture: Gesture::Drag {
                    axis: GestureAxis::Free,
                    threshold_dp: None,
                },
                fallback: Some(GestureA11yFallback {
                    action_name: "move".into(),
                    shortcut_hint: Some("Alt+Arrow".into()),
                }),
            },
        );
        let (_, s1) = arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 0.0, y: 0.0 },
            0,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(!s1);
        let (out, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(node),
            Point { x: 10.0, y: 0.0 },
            16_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(out.iter().any(|o| matches!(
            o,
            GestureOutcome::Drag {
                phase: GesturePhase::Began,
                ..
            }
        )));
        assert!(arena.is_dragging(node));
        // Simulate unmount mid-drag: clears cleanly without panic and reports no active drag.
        arena.remove_node(node);
        assert!(!arena.is_dragging(node));
        assert!(arena.active_drag_delta().is_none());
        // Full drag->up suppresses synthetic Click.
        arena.register(
            node,
            GestureBinding {
                gesture: Gesture::Drag {
                    axis: GestureAxis::Free,
                    threshold_dp: None,
                },
                fallback: None,
            },
        );
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 0.0, y: 0.0 },
            0,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(node),
            Point { x: 6.0, y: 0.0 },
            16_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (_, suppress) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 6.0, y: 0.0 },
            32_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(suppress, "drag must suppress synthetic Click");
    }

    #[test]
    fn gesture_arena_handles_combinators_double_tap_long_press_pinch_and_edge_swipe() {
        let mut arena = GestureArena::new();
        let node = NodeId {
            index: 1,
            generation: 0,
        };
        let edge_node = NodeId {
            index: 2,
            generation: 0,
        };
        let pinch_node = NodeId {
            index: 3,
            generation: 0,
        };
        let sim_node = NodeId {
            index: 4,
            generation: 0,
        };

        // Exclusive(Sequence(LongPress(500ms), Drag), DoubleTap(300ms))
        arena.register(
            node,
            GestureBinding {
                gesture: Gesture::Combine(
                    GestureCombinator::Exclusive,
                    vec![
                        Gesture::Combine(
                            GestureCombinator::Sequence,
                            vec![
                                Gesture::LongPress {
                                    duration_ns: LONG_PRESS_DURATION_NS,
                                },
                                Gesture::Drag {
                                    axis: GestureAxis::Free,
                                    threshold_dp: None,
                                },
                            ],
                        ),
                        Gesture::DoubleTap {
                            window_ns: DOUBLE_TAP_WINDOW_NS,
                        },
                    ],
                ),
                fallback: None,
            },
        );

        // DoubleTap path: two taps within 300ms.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            0,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (u1, _) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            50_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            !u1.iter()
                .any(|o| matches!(o, GestureOutcome::DoubleTap { .. }))
        );
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            150_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (u2, _) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            200_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            u2.iter()
                .any(|o| matches!(o, GestureOutcome::DoubleTap { node: n, .. } if *n == node)),
            "expected DoubleTap outcome, got {u2:?}"
        );

        // Sequence(LongPress, Drag) path: hold 500ms then drag.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            1_000_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (lp, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            1_600_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            lp.iter()
                .any(|o| matches!(o, GestureOutcome::LongPress { node: n, .. } if *n == node)),
            "expected LongPress outcome, got {lp:?}"
        );
        let (seq_drag, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(node),
            Point { x: 70.0, y: 50.0 },
            1_650_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            seq_drag.iter().any(
                |o| matches!(o, GestureOutcome::Drag { node: n, phase: GesturePhase::Began, .. } if *n == node)
            ),
            "expected Drag after LongPress in Sequence, got {seq_drag:?}"
        );
        let (_, suppress_seq) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 70.0, y: 50.0 },
            1_700_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(suppress_seq);

        // Simultaneous(Drag, Pan)
        arena.register(
            sim_node,
            GestureBinding {
                gesture: Gesture::Combine(
                    GestureCombinator::Simultaneous,
                    vec![
                        Gesture::Drag {
                            axis: GestureAxis::Horizontal,
                            threshold_dp: Some(DRAG_THRESHOLD_FINE_DP),
                        },
                        Gesture::Pan,
                    ],
                ),
                fallback: Some(GestureA11yFallback {
                    action_name: "pan".into(),
                    shortcut_hint: None,
                }),
            },
        );
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(sim_node),
            Point { x: 100.0, y: 100.0 },
            2_000_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (sim_out, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(sim_node),
            Point { x: 120.0, y: 110.0 },
            2_016_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            sim_out
                .iter()
                .any(|o| matches!(o, GestureOutcome::Drag { node: n, .. } if *n == sim_node))
        );
        assert!(
            sim_out
                .iter()
                .any(|o| matches!(o, GestureOutcome::Pan { node: n, .. } if *n == sim_node))
        );
        arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(sim_node),
            Point { x: 120.0, y: 110.0 },
            2_032_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );

        // Pinch (2 pointers)
        arena.register(
            pinch_node,
            GestureBinding {
                gesture: Gesture::Pinch,
                fallback: Some(GestureA11yFallback {
                    action_name: "zoom".into(),
                    shortcut_hint: Some("Ctrl+Plus".into()),
                }),
            },
        );
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(pinch_node),
            Point { x: 100.0, y: 100.0 },
            3_000_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        arena.feed_pointer(
            1,
            EventType::PointerDown,
            Some(pinch_node),
            Point { x: 150.0, y: 100.0 },
            3_001_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (pinch_out, _) = arena.feed_pointer(
            1,
            EventType::PointerMove,
            Some(pinch_node),
            Point { x: 200.0, y: 100.0 },
            3_016_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            pinch_out.iter().any(|o| matches!(
                o,
                GestureOutcome::Pinch { node: n, scale, .. } if *n == pinch_node && (*scale - 2.0).abs() < 0.05
            )),
            "expected Pinch scale ~2.0, got {pinch_out:?}"
        );
        arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(pinch_node),
            Point { x: 100.0, y: 100.0 },
            3_032_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        arena.feed_pointer(
            1,
            EventType::PointerUp,
            Some(pinch_node),
            Point { x: 200.0, y: 100.0 },
            3_033_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );

        // EdgeSwipe (leading zone 24dp)
        arena.register(
            edge_node,
            GestureBinding {
                gesture: Gesture::EdgeSwipe {
                    edge: Edge::Leading,
                    zone_dp: EDGE_SWIPE_ZONE_DP,
                },
                fallback: None,
            },
        );
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(edge_node),
            Point { x: 10.0, y: 100.0 },
            4_000_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (edge_out, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(edge_node),
            Point { x: 40.0, y: 100.0 },
            4_016_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            edge_out.iter().any(|o| matches!(
                o,
                GestureOutcome::EdgeSwipe { node: n, edge: Edge::Leading, .. } if *n == edge_node
            )),
            "expected EdgeSwipe(Leading), got {edge_out:?}"
        );

        // bindings_missing_fallback flags interactive nodes with fallback: None.
        let mut ax = AccessibilityTree::default();
        let mut arena_nodes = forma_kernel::NodeArena::new();
        let n_interactive = arena_nodes.create_node();
        let n_with_fallback = arena_nodes.create_node();
        let n_non_interactive = arena_nodes.create_node();
        ax.register(n_interactive, Role::Button, "missing").unwrap();
        ax.register(n_with_fallback, Role::Button, "ok").unwrap();
        ax.register(n_non_interactive, Role::Text, "text").unwrap();
        let mut check_arena = GestureArena::new();
        check_arena.register(
            n_interactive,
            GestureBinding {
                gesture: Gesture::Tap,
                fallback: None,
            },
        );
        check_arena.register(
            n_with_fallback,
            GestureBinding {
                gesture: Gesture::Tap,
                fallback: Some(GestureA11yFallback {
                    action_name: "activate".into(),
                    shortcut_hint: Some("Enter".into()),
                }),
            },
        );
        check_arena.register(
            n_non_interactive,
            GestureBinding {
                gesture: Gesture::Tap,
                fallback: None,
            },
        );
        let missing = check_arena.bindings_missing_fallback(&ax);
        assert_eq!(missing, vec![n_interactive]);
    }

    #[test]
    fn simultaneous_tap_and_double_tap_requires_two_nearby_taps_within_window() {
        let mut arena = GestureArena::new();
        let node = NodeId {
            index: 10,
            generation: 0,
        };
        arena.register(
            node,
            GestureBinding {
                gesture: Gesture::Combine(
                    GestureCombinator::Simultaneous,
                    vec![
                        Gesture::Tap,
                        Gesture::DoubleTap {
                            window_ns: DOUBLE_TAP_WINDOW_NS,
                        },
                    ],
                ),
                fallback: None,
            },
        );

        // First single tap fires Tap only, never DoubleTap.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            0,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (o1, _) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 50.0, y: 50.0 },
            20_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            o1.iter()
                .any(|o| matches!(o, GestureOutcome::Tap { node: n, .. } if *n == node))
        );
        assert!(
            !o1.iter()
                .any(|o| matches!(o, GestureOutcome::DoubleTap { .. })),
            "single tap must not trigger DoubleTap, got {o1:?}"
        );

        // Second nearby tap within window fires DoubleTap.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 52.0, y: 51.0 },
            120_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (o2, _) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 52.0, y: 51.0 },
            140_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            o2.iter()
                .any(|o| matches!(o, GestureOutcome::DoubleTap { node: n, .. } if *n == node)),
            "nearby second tap within window must trigger DoubleTap, got {o2:?}"
        );

        // Third immediate tap must NOT double-fire DoubleTap.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 52.0, y: 51.0 },
            200_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (o3, _) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 52.0, y: 51.0 },
            220_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            !o3.iter()
                .any(|o| matches!(o, GestureOutcome::DoubleTap { .. })),
            "triple tap must not double-fire DoubleTap, got {o3:?}"
        );

        // Far-apart tap within window must NOT fire DoubleTap.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 150.0, y: 51.0 },
            300_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (o4, _) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 150.0, y: 51.0 },
            320_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            !o4.iter()
                .any(|o| matches!(o, GestureOutcome::DoubleTap { .. })),
            "far-apart tap must not trigger DoubleTap, got {o4:?}"
        );

        // Expired-window nearby tap must NOT fire DoubleTap.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 150.0, y: 51.0 },
            800_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (o5, _) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 150.0, y: 51.0 },
            820_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            !o5.iter()
                .any(|o| matches!(o, GestureOutcome::DoubleTap { .. })),
            "expired-window tap must not trigger DoubleTap, got {o5:?}"
        );
    }

    #[test]
    fn explicit_drag_axis_and_threshold_block_implicit_drag_and_preserve_click() {
        let mut arena = GestureArena::new();
        let node = NodeId {
            index: 11,
            generation: 0,
        };
        arena.register(
            node,
            GestureBinding {
                gesture: Gesture::Drag {
                    axis: GestureAxis::Horizontal,
                    threshold_dp: Some(20.0),
                },
                fallback: None,
            },
        );

        // 5dp vertical move must NOT activate drag or suppress Click.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 100.0, y: 100.0 },
            0,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (move_v, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(node),
            Point { x: 100.0, y: 105.0 },
            16_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(move_v.is_empty());
        assert!(!arena.is_dragging(node));
        let (_, suppress_v) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 100.0, y: 105.0 },
            32_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            !suppress_v,
            "off-axis sub-threshold move must not suppress Click"
        );

        // 25dp horizontal move activates bound Drag and suppresses Click.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(node),
            Point { x: 100.0, y: 100.0 },
            100_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (move_h, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(node),
            Point { x: 125.0, y: 100.0 },
            116_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(move_h.iter().any(|o| matches!(
            o,
            GestureOutcome::Drag {
                node: n,
                phase: GesturePhase::Began,
                ..
            } if *n == node
        )));
        assert!(arena.is_dragging(node));
        let (_, suppress_h) = arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(node),
            Point { x: 125.0, y: 100.0 },
            132_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(suppress_h, "activated explicit Drag must suppress Click");
    }

    #[test]
    fn edge_swipe_bottom_and_negative_coords_respect_viewport_bounds() {
        let mut arena = GestureArena::new();
        arena.set_viewport(400.0, 600.0);
        let bottom_node = NodeId {
            index: 12,
            generation: 0,
        };
        let lead_node = NodeId {
            index: 13,
            generation: 0,
        };
        arena.register(
            bottom_node,
            GestureBinding {
                gesture: Gesture::EdgeSwipe {
                    edge: Edge::Bottom,
                    zone_dp: EDGE_SWIPE_ZONE_DP,
                },
                fallback: None,
            },
        );
        arena.register(
            lead_node,
            GestureBinding {
                gesture: Gesture::EdgeSwipe {
                    edge: Edge::Leading,
                    zone_dp: EDGE_SWIPE_ZONE_DP,
                },
                fallback: None,
            },
        );

        // y = 100 in a 600-tall viewport must NOT trigger Edge::Bottom.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(bottom_node),
            Point { x: 200.0, y: 100.0 },
            0,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (mid_out, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(bottom_node),
            Point { x: 200.0, y: 60.0 },
            16_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            mid_out.is_empty(),
            "mid-viewport swipe must not trigger Edge::Bottom, got {mid_out:?}"
        );
        arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(bottom_node),
            Point { x: 200.0, y: 60.0 },
            32_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );

        // y = 590 in a 600-tall viewport MUST trigger Edge::Bottom.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(bottom_node),
            Point { x: 200.0, y: 590.0 },
            100_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (bot_out, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(bottom_node),
            Point { x: 200.0, y: 550.0 },
            116_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(bot_out.iter().any(|o| matches!(
            o,
            GestureOutcome::EdgeSwipe {
                node: n,
                edge: Edge::Bottom,
                ..
            } if *n == bottom_node
        )));
        arena.feed_pointer(
            0,
            EventType::PointerUp,
            Some(bottom_node),
            Point { x: 200.0, y: 550.0 },
            132_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );

        // Negative x coordinate outside viewport must NOT trigger Edge::Leading.
        arena.feed_pointer(
            0,
            EventType::PointerDown,
            Some(lead_node),
            Point { x: -5.0, y: 100.0 },
            200_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        let (neg_out, _) = arena.feed_pointer(
            0,
            EventType::PointerMove,
            Some(lead_node),
            Point { x: 30.0, y: 100.0 },
            216_000_000,
            DRAG_THRESHOLD_FINE_DP,
            400.0,
        );
        assert!(
            neg_out.is_empty(),
            "negative coord must not trigger Edge::Leading, got {neg_out:?}"
        );
    }

    #[test]
    fn gesture_arena_multitouch_cancel_preserves_active_pointer() {
        let mut arena = GestureArena::new();
        arena.set_viewport(390.0, 844.0);
        let node = NodeId {
            index: 21,
            generation: 0,
        };
        arena.register(
            node,
            GestureBinding {
                gesture: Gesture::Drag {
                    axis: GestureAxis::Free,
                    threshold_dp: Some(4.0),
                },
                fallback: None,
            },
        );

        arena.feed_pointer(
            1,
            EventType::PointerDown,
            Some(node),
            Point { x: 20.0, y: 20.0 },
            0,
            DRAG_THRESHOLD_FINE_DP,
            390.0,
        );
        let (begin_out, _) = arena.feed_pointer(
            1,
            EventType::PointerMove,
            Some(node),
            Point { x: 40.0, y: 20.0 },
            16_000_000,
            DRAG_THRESHOLD_FINE_DP,
            390.0,
        );
        assert!(begin_out.iter().any(|o| matches!(
            o,
            GestureOutcome::Drag {
                node: n,
                phase: GesturePhase::Began,
                ..
            } if *n == node
        )));

        arena.feed_pointer(
            2,
            EventType::PointerDown,
            Some(node),
            Point { x: 100.0, y: 100.0 },
            20_000_000,
            DRAG_THRESHOLD_FINE_DP,
            390.0,
        );
        arena.cancel_pointer(2);

        assert!(
            arena.is_dragging(node),
            "canceling pointer 2 must keep pointer 1 dragging"
        );
        let (delta_node, delta) = arena.active_drag_delta().expect("pointer 1 drag delta");
        assert_eq!(delta_node, node);
        assert!((delta.x - 20.0).abs() < f32::EPSILON);

        let (changed_out, _) = arena.feed_pointer(
            1,
            EventType::PointerMove,
            Some(node),
            Point { x: 55.0, y: 20.0 },
            32_000_000,
            DRAG_THRESHOLD_FINE_DP,
            390.0,
        );
        assert!(changed_out.iter().any(|o| matches!(
            o,
            GestureOutcome::Drag {
                node: n,
                phase: GesturePhase::Changed,
                ..
            } if *n == node
        )));

        let (end_out, suppress) = arena.feed_pointer(
            1,
            EventType::PointerUp,
            Some(node),
            Point { x: 55.0, y: 20.0 },
            48_000_000,
            DRAG_THRESHOLD_FINE_DP,
            390.0,
        );
        assert!(suppress);
        assert!(end_out.iter().any(|o| matches!(
            o,
            GestureOutcome::Drag {
                node: n,
                phase: GesturePhase::Ended,
                ..
            } if *n == node
        )));
    }

    #[test]
    fn gesture_arena_edge_threshold_tracks_viewport_width() {
        let mut arena = GestureArena::new();
        let node = NodeId {
            index: 22,
            generation: 0,
        };
        arena.register(
            node,
            GestureBinding {
                gesture: Gesture::EdgeSwipe {
                    edge: Edge::Trailing,
                    zone_dp: EDGE_SWIPE_ZONE_DP,
                },
                fallback: None,
            },
        );

        let probe = |arena: &mut GestureArena, start_x: f32, stale_vw: f32| -> bool {
            arena.feed_pointer(
                1,
                EventType::PointerDown,
                Some(node),
                Point {
                    x: start_x,
                    y: 100.0,
                },
                0,
                DRAG_THRESHOLD_FINE_DP,
                stale_vw,
            );
            let (out, _) = arena.feed_pointer(
                1,
                EventType::PointerMove,
                Some(node),
                Point {
                    x: start_x - 30.0,
                    y: 100.0,
                },
                16_000_000,
                DRAG_THRESHOLD_FINE_DP,
                stale_vw,
            );
            arena.cancel_pointer(1);
            out.iter().any(|o| {
                matches!(
                    o,
                    GestureOutcome::EdgeSwipe {
                        edge: Edge::Trailing,
                        ..
                    }
                )
            })
        };

        // At width 390, trailing zone is [366, 390] even if a stale 1280 is passed to feed_pointer.
        arena.set_viewport(390.0, 844.0);
        assert!(probe(&mut arena, 380.0, 1280.0));
        assert!(!probe(&mut arena, 360.0, 1280.0));

        // At width 1280, trailing zone shifts to [1256, 1280].
        arena.set_viewport(1280.0, 844.0);
        assert!(!probe(&mut arena, 380.0, 390.0));
        assert!(probe(&mut arena, 1265.0, 390.0));

        // Explicit viewport width 0.0 must never fall back to feed_pointer's width arg.
        arena.set_viewport(0.0, 844.0);
        assert!(!probe(&mut arena, 0.0, 400.0));
    }
}

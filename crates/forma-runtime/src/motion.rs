//! 动效运行时(platform-dlp §3.3 / EI-05):直接基于 `forma_kernel::{SpringSpec, Springs,
//! MotionPhysicsTable}` 实现半隐式欧拉弹簧求解器与统一过渡状态机 [`TransitionRuntime`]。
//!
//! 空间弹簧(位移/缩放)允许轻微过冲;效果弹簧(透明度)强制钳制为临界/过阻尼(ζ ≥ 1.0)。
//! 中途重设目标保留当前速度与位置以支持可中断过渡。

use std::collections::BTreeMap;

use forma_kernel::{MotionPhysicsTable, NodeId, NodeTable, Rect, SpringSpec, Springs};

/// 默认物理弹簧表(Liquid Glass 预设,const fn)。
pub const DEFAULT_PHYSICS: MotionPhysicsTable = MotionPhysicsTable::liquid_glass();

/// 弹簧速度档位(platform-dlp §3.3)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash, Default)]
pub enum SpringTier {
    /// 快速档(交互反馈)。
    Fast,
    /// 默认档(组件/页面过渡)。
    #[default]
    Default,
    /// 慢速档(强调/大面积形变)。
    Slow,
}

impl SpringTier {
    /// 从三档弹簧组选取对应参数。
    #[must_use]
    pub const fn select(self, springs: Springs) -> SpringSpec {
        match self {
            Self::Fast => springs.fast,
            Self::Default => springs.default,
            Self::Slow => springs.slow,
        }
    }
}

/// 节点过渡规格(入场/退场/共享元素共用)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct TransitionSpec {
    /// 空间轴(位移/缩放)弹簧档位。
    pub spatial: SpringTier,
    /// 效果轴(透明度)弹簧档位(运行期强制 ζ ≥ 1.0)。
    pub effects: SpringTier,
    /// 初始/目标位移偏移 `(dx, dy)`(dp)。
    pub offset_dp: (f32, f32),
    /// 起始/目标缩放系数。
    pub scale_from: f32,
    /// 是否同时执行透明度淡入/淡出。
    pub fade: bool,
    /// 可选共享元素键 ID。
    pub shared_key: Option<u64>,
}

impl TransitionSpec {
    /// 淡入上移(8dp,与旧 `EnterFade::default` 视觉一致)。
    #[must_use]
    pub const fn fade_rise() -> Self {
        Self {
            spatial: SpringTier::Fast,
            effects: SpringTier::Default,
            offset_dp: (0.0, 8.0),
            scale_from: 1.0,
            fade: true,
            shared_key: None,
        }
    }

    /// 滑入/滑出指定位移偏移 `(dx, dy)`(dp)。
    #[must_use]
    pub const fn slide_in(dx: f32, dy: f32) -> Self {
        Self {
            spatial: SpringTier::Default,
            effects: SpringTier::Default,
            offset_dp: (dx, dy),
            scale_from: 1.0,
            fade: true,
            shared_key: None,
        }
    }

    /// 轻弹缩放入场/退场。
    #[must_use]
    pub const fn pop() -> Self {
        Self {
            spatial: SpringTier::Fast,
            effects: SpringTier::Fast,
            offset_dp: (0.0, 0.0),
            scale_from: 0.92,
            fade: true,
            shared_key: None,
        }
    }

    /// 纯透明度交叉渐变(无空间位移)。
    #[must_use]
    pub const fn crossfade() -> Self {
        Self {
            spatial: SpringTier::Default,
            effects: SpringTier::Default,
            offset_dp: (0.0, 0.0),
            scale_from: 1.0,
            fade: true,
            shared_key: None,
        }
    }

    /// 无过渡(瞬时完成)。
    #[must_use]
    pub const fn instant() -> Self {
        Self {
            spatial: SpringTier::Fast,
            effects: SpringTier::Fast,
            offset_dp: (0.0, 0.0),
            scale_from: 1.0,
            fade: false,
            shared_key: None,
        }
    }
}

impl Default for TransitionSpec {
    fn default() -> Self {
        Self::fade_rise()
    }
}

/// 节点存在性过渡(成对入场与退场规格)。
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct PresenceTransition {
    /// 入场过渡。
    pub enter: TransitionSpec,
    /// 退场过渡。
    pub exit: TransitionSpec,
}

/// 布局变更过渡规格。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct LayoutTransition {
    /// 空间弹簧档位。
    pub tier: SpringTier,
    /// 是否动画化位置变化。
    pub animate_position: bool,
    /// 是否动画化尺寸变化。
    pub animate_size: bool,
}

/// 共享元素配对键。
#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub struct SharedElementKey {
    /// 唯一数字键。
    pub id: u64,
    /// 可读标签(诊断/调试用)。
    pub label: String,
}

/// 弹簧即时状态:位置与速度(位置单位 = 调用方单位,通常为 px 或 0..1 进度)。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpringState {
    /// 当前值。
    pub value: f32,
    /// 当前速度(单位/秒)。
    pub velocity: f32,
}

/// 步长上限:帧率骤降时钳制,避免显式积分爆振(ω·dt ≤ 0.5 量级)。
pub const MAX_STEP_SECONDS: f32 = 0.05;

/// 单自由度弹簧求解器(半隐式欧拉,确定性,直接基于 [`SpringSpec`])。
#[derive(Debug, Clone)]
pub struct SpringSolver {
    spring: SpringSpec,
    target: f32,
    state: SpringState,
}

impl SpringSolver {
    /// 从 `value` 静止出发,目标先置为 `value`。
    #[must_use]
    pub fn new(spring: SpringSpec, value: f32) -> Self {
        Self {
            spring,
            target: value,
            state: SpringState {
                value,
                velocity: 0.0,
            },
        }
    }

    /// 当前目标。
    #[must_use]
    pub fn target(&self) -> f32 {
        self.target
    }

    /// 当前状态。
    #[must_use]
    pub fn state(&self) -> SpringState {
        self.state
    }

    /// 改目标:保留位置与速度(可中断过渡从中途速度接续,不重新起跑)。
    pub fn retarget(&mut self, target: f32) {
        self.target = target;
    }

    /// 切换弹簧参数(保留当前位置与速度)。
    pub fn set_spring(&mut self, spring: SpringSpec) {
        self.spring = spring;
    }

    /// 立即吸附到目标值并清零速度(EI-05 减少动效降级)。
    pub fn snap_to(&mut self, target: f32) {
        self.target = target;
        self.state.value = target;
        self.state.velocity = 0.0;
    }

    /// 强制钳制阻尼比为临界/过阻尼(ζ ≥ 1.0, EI-05)。
    pub fn clamp_critically_damped(&mut self) {
        self.spring.damping_milli = self.spring.damping_milli.max(1000);
    }

    /// 推进 `dt_seconds`(钳制到 [`MAX_STEP_SECONDS`]),返回新状态。
    pub fn step(&mut self, dt_seconds: f32) -> SpringState {
        let dt = dt_seconds.clamp(0.0, MAX_STEP_SECONDS);
        let damping = f32::from(self.spring.damping_milli) / 1000.0;
        let omega = (f32::from(self.spring.stiffness)).sqrt();
        // 半隐式欧拉:m=1,a = -k(x - target) - 2ζω·v;先积分速度再积分位置。
        let accel = -(f32::from(self.spring.stiffness)) * (self.state.value - self.target)
            - 2.0 * damping * omega * self.state.velocity;
        self.state.velocity += accel * dt;
        self.state.value += self.state.velocity * dt;
        self.state
    }

    /// 是否已静止在目标附近(位置与速度都低于 `epsilon`)。
    #[must_use]
    pub fn is_settled(&self, epsilon: f32) -> bool {
        (self.state.value - self.target).abs() <= epsilon && self.state.velocity.abs() <= epsilon
    }
}

/// 滚动惯性(fling):速度按指数摩擦衰减,位移钳制在 `[0, max]`。
#[derive(Debug, Clone, Copy, Default)]
pub struct ScrollInertia {
    velocity: f32,
}

impl ScrollInertia {
    /// 阻尼系数(1/s):v(t) = v₀·e^(-4t),60fps 下每帧约保留 93.6%。
    const FRICTION: f32 = 4.0;
    /// 停止阈值(px/s)。
    const STOP_VELOCITY: f32 = 12.0;

    /// 以 `velocity`(px/s,正向增大滚动偏移)开始惯性。
    pub fn start(&mut self, velocity: f32) {
        self.velocity = velocity;
    }

    /// 立即停止。
    pub fn stop(&mut self) {
        self.velocity = 0.0;
    }

    /// 是否仍在滑行。
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.velocity.abs() >= Self::STOP_VELOCITY
    }

    /// 推进 `dt_seconds`,返回本次位移增量。撞到边界或速度不足时自动停止。
    pub fn step(&mut self, dt_seconds: f32, offset: f32, max: f32) -> f32 {
        let dt = dt_seconds.clamp(0.0, MAX_STEP_SECONDS);
        if !self.is_active() || max <= 0.0 {
            self.stop();
            return 0.0;
        }
        let delta = self.velocity * dt;
        let next = (offset + delta).clamp(0.0, max);
        let moved = next - offset;
        // 撞边界或就地不动即停,避免贴边抖动。
        let hit_bound = (delta < 0.0 && next <= 0.0) || (delta > 0.0 && next >= max);
        if hit_bound || moved == 0.0 {
            self.stop();
        } else {
            self.velocity *= (-Self::FRICTION * dt).exp();
        }
        moved
    }
}

/// 强制 effects 弹簧满足临界/过阻尼(EI-05: 禁止颜色/透明度过冲)。
fn effects_spring(tier: SpringTier, physics: MotionPhysicsTable, reduced: bool) -> SpringSpec {
    let raw = if reduced {
        physics.effects.fast
    } else {
        tier.select(physics.effects)
    };
    SpringSpec::from_milli(raw.damping_milli.max(1000), raw.stiffness)
}

#[derive(Debug, Clone)]
struct ActiveTransition {
    alpha: SpringSolver,
    dx: SpringSolver,
    dy: SpringSolver,
    scale: SpringSolver,
}

impl ActiveTransition {
    fn step(&mut self, dt_seconds: f32) {
        self.alpha.step(dt_seconds);
        self.dx.step(dt_seconds);
        self.dy.step(dt_seconds);
        self.scale.step(dt_seconds);
    }

    fn is_settled(&self) -> bool {
        self.alpha.is_settled(0.004)
            && self.dx.is_settled(0.05)
            && self.dy.is_settled(0.05)
            && self.scale.is_settled(0.002)
    }

    fn sample(&self) -> (f32, f32, f32, f32) {
        (
            self.alpha.state().value.clamp(0.0, 1.0),
            self.dx.state().value,
            self.dy.state().value,
            self.scale.state().value,
        )
    }

    fn collapse_spatial(&mut self) {
        self.dx.snap_to(0.0);
        self.dy.snap_to(0.0);
        self.scale.snap_to(1.0);
        self.alpha.clamp_critically_damped();
    }
}

/// 通用弹簧驱动的节点动效属性。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub enum MotionProperty {
    /// 不透明度(`0.0..=1.0`)。
    Opacity,
    /// X 轴位移(px)。
    OffsetX,
    /// Y 轴位移(px)。
    OffsetY,
    /// 等比缩放倍率。
    Scale,
    /// 业务自定义数值轨道。
    Custom(u16),
}

/// 统一过渡与滚动动效运行时(取代旧 `MotionRuntime` / `EnterFade`)。
#[derive(Default)]
pub struct TransitionRuntime {
    /// 滚动偏移表(节点 → 垂直偏移 px,ADR-007)。
    pub(crate) scroll: NodeTable<f32>,
    /// 滚动惯性表(节点 → 速度状态)。
    pub(crate) scroll_inertia: NodeTable<ScrollInertia>,
    /// 在途过渡表(节点 → 透明度/位移/缩放四轴弹簧)。
    transitions: NodeTable<ActiveTransition>,
    /// 通用可中断弹簧轨道表(节点 → 属性 → 弹簧求解器)。
    tracks: NodeTable<BTreeMap<MotionProperty, SpringSolver>>,
    /// 共享元素源矩形注册表。
    shared_elements: BTreeMap<u64, (SharedElementKey, Rect)>,
    /// 当前是否处于减少动效模式(EI-05)。
    reduced_motion: bool,
}

impl TransitionRuntime {
    /// 构造空运行时。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 启动节点入场过渡;若节点已在过渡中则保留速度重设目标。
    pub fn begin_enter(
        &mut self,
        node: NodeId,
        spec: TransitionSpec,
        physics: MotionPhysicsTable,
        reduced_motion: bool,
    ) {
        let reduced = reduced_motion || self.reduced_motion;
        let spatial = spec.spatial.select(physics.spatial);
        let effects = effects_spring(spec.effects, physics, reduced);
        let (start_dx, start_dy, start_scale) = if reduced {
            (0.0, 0.0, 1.0)
        } else {
            (spec.offset_dp.0, spec.offset_dp.1, spec.scale_from)
        };
        let start_alpha = if spec.fade { 0.0 } else { 1.0 };

        if reduced && !spec.fade {
            self.transitions.remove(node);
            return;
        }

        if let Some(existing) = self.transitions.get_mut(node) {
            existing.alpha.set_spring(effects);
            existing.alpha.retarget(1.0);
            existing.dx.set_spring(spatial);
            existing.dy.set_spring(spatial);
            existing.scale.set_spring(spatial);
            if reduced {
                existing.collapse_spatial();
            } else {
                existing.dx.retarget(0.0);
                existing.dy.retarget(0.0);
                existing.scale.retarget(1.0);
            }
            return;
        }

        let mut alpha = SpringSolver::new(effects, start_alpha);
        alpha.retarget(1.0);
        let mut dx = SpringSolver::new(spatial, start_dx);
        dx.retarget(0.0);
        let mut dy = SpringSolver::new(spatial, start_dy);
        dy.retarget(0.0);
        let mut scale = SpringSolver::new(spatial, start_scale);
        scale.retarget(1.0);

        let tr = ActiveTransition {
            alpha,
            dx,
            dy,
            scale,
        };
        if tr.is_settled() {
            self.transitions.remove(node);
        } else {
            self.transitions.insert(node, tr);
        }
    }

    /// 启动节点退场过渡;若节点已在过渡中则保留速度重设目标。
    pub fn begin_exit(
        &mut self,
        node: NodeId,
        spec: TransitionSpec,
        physics: MotionPhysicsTable,
        reduced_motion: bool,
    ) {
        let reduced = reduced_motion || self.reduced_motion;
        let spatial = spec.spatial.select(physics.spatial);
        let effects = effects_spring(spec.effects, physics, reduced);
        let (target_dx, target_dy, target_scale) = if reduced {
            (0.0, 0.0, 1.0)
        } else {
            (spec.offset_dp.0, spec.offset_dp.1, spec.scale_from)
        };
        let target_alpha = if spec.fade { 0.0 } else { 1.0 };

        if reduced && !spec.fade {
            self.transitions.remove(node);
            return;
        }

        if let Some(existing) = self.transitions.get_mut(node) {
            existing.alpha.set_spring(effects);
            existing.alpha.retarget(target_alpha);
            existing.dx.set_spring(spatial);
            existing.dy.set_spring(spatial);
            existing.scale.set_spring(spatial);
            if reduced {
                existing.collapse_spatial();
            } else {
                existing.dx.retarget(target_dx);
                existing.dy.retarget(target_dy);
                existing.scale.retarget(target_scale);
            }
            return;
        }

        let mut alpha = SpringSolver::new(effects, 1.0);
        alpha.retarget(target_alpha);
        let mut dx = SpringSolver::new(spatial, 0.0);
        dx.retarget(target_dx);
        let mut dy = SpringSolver::new(spatial, 0.0);
        dy.retarget(target_dy);
        let mut scale = SpringSolver::new(spatial, 1.0);
        scale.retarget(target_scale);

        let tr = ActiveTransition {
            alpha,
            dx,
            dy,
            scale,
        };
        if tr.is_settled() {
            self.transitions.remove(node);
        } else {
            self.transitions.insert(node, tr);
        }
    }

    /// 启动布局位置/尺寸过渡(从 `from` 平滑回归到 `to`,即偏移从 `from - to` 收敛到 0)。
    pub fn begin_layout_move(
        &mut self,
        node: NodeId,
        from: Rect,
        to: Rect,
        spec: LayoutTransition,
        physics: MotionPhysicsTable,
        reduced_motion: bool,
    ) {
        let reduced = reduced_motion || self.reduced_motion;
        if reduced || !spec.animate_position {
            if let Some(existing) = self.transitions.get_mut(node) {
                existing.collapse_spatial();
                if existing.is_settled() {
                    self.transitions.remove(node);
                }
            }
            return;
        }

        let spatial = spec.tier.select(physics.spatial);
        let effects = effects_spring(spec.tier, physics, false);
        let init_dx = from.x - to.x;
        let init_dy = from.y - to.y;
        let init_scale = if spec.animate_size && to.width > 0.0 && from.width > 0.0 {
            from.width / to.width
        } else {
            1.0
        };

        if let Some(existing) = self.transitions.get_mut(node) {
            // 保留在途残留偏移与速度,确保视觉位置与动量连续无跳变。
            let residual_dx = existing.dx.state().value;
            let residual_dy = existing.dy.state().value;
            let vx = existing.dx.state().velocity;
            let vy = existing.dy.state().velocity;
            let residual_scale = existing.scale.state().value;
            let vs = existing.scale.state().velocity;
            existing.dx = SpringSolver::new(spatial, residual_dx + init_dx);
            existing.dx.state.velocity = vx;
            existing.dx.retarget(0.0);
            existing.dy = SpringSolver::new(spatial, residual_dy + init_dy);
            existing.dy.state.velocity = vy;
            existing.dy.retarget(0.0);
            if spec.animate_size {
                existing.scale = SpringSolver::new(spatial, residual_scale * init_scale);
                existing.scale.state.velocity = vs;
                existing.scale.retarget(1.0);
            }
            return;
        }

        let alpha = SpringSolver::new(effects, 1.0);
        let mut dx = SpringSolver::new(spatial, init_dx);
        dx.retarget(0.0);
        let mut dy = SpringSolver::new(spatial, init_dy);
        dy.retarget(0.0);
        let mut scale = SpringSolver::new(spatial, init_scale);
        scale.retarget(1.0);
        let tr = ActiveTransition {
            alpha,
            dx,
            dy,
            scale,
        };
        if !tr.is_settled() {
            self.transitions.insert(node, tr);
        }
    }

    /// 登记共享元素源矩形(供后续跨视图 [`Self::begin_shared_morph`] 消费)。
    pub fn register_shared_element(&mut self, key: SharedElementKey, rect: Rect) {
        self.shared_elements.insert(key.id, (key, rect));
    }

    /// 从已登记的共享元素源矩形形变到目标节点 `to` 矩形。
    pub fn begin_shared_morph(
        &mut self,
        dest: NodeId,
        key_id: u64,
        to: Rect,
        spec: TransitionSpec,
        physics: MotionPhysicsTable,
        reduced_motion: bool,
    ) {
        let Some((_key, src_ref)) = self.shared_elements.get(&key_id) else {
            return;
        };
        let src = *src_ref;
        let reduced = reduced_motion || self.reduced_motion;
        let spatial = spec.spatial.select(physics.spatial);
        let effects = effects_spring(spec.effects, physics, reduced);
        let (init_dx, init_dy, init_scale) = if reduced {
            (0.0, 0.0, 1.0)
        } else {
            let scale = if to.width > 0.0 && src.width > 0.0 {
                src.width / to.width
            } else {
                spec.scale_from
            };
            (src.x - to.x, src.y - to.y, scale)
        };
        if reduced && !spec.fade {
            self.transitions.remove(dest);
            return;
        }
        if let Some(existing) = self.transitions.get_mut(dest) {
            existing.alpha.set_spring(effects);
            existing.alpha.retarget(1.0);
            existing.dx.set_spring(spatial);
            existing.dy.set_spring(spatial);
            existing.scale.set_spring(spatial);
            if reduced {
                existing.collapse_spatial();
            } else {
                existing.dx.retarget(0.0);
                existing.dy.retarget(0.0);
                existing.scale.retarget(1.0);
            }
            return;
        }
        let start_alpha = if spec.fade { 0.0 } else { 1.0 };
        let mut alpha = SpringSolver::new(effects, start_alpha);
        alpha.retarget(1.0);
        let mut dx = SpringSolver::new(spatial, init_dx);
        dx.retarget(0.0);
        let mut dy = SpringSolver::new(spatial, init_dy);
        dy.retarget(0.0);
        let mut scale = SpringSolver::new(spatial, init_scale);
        scale.retarget(1.0);
        let tr = ActiveTransition {
            alpha,
            dx,
            dy,
            scale,
        };
        if tr.is_settled() {
            self.transitions.remove(dest);
        } else {
            self.transitions.insert(dest, tr);
        }
    }

    /// 切换减少动效模式(EI-05):开启时立即将全部空间偏移/缩放吸附到目标,
    /// 清除滚动惯性,并确保透明度效果弹簧维持临界/过阻尼(ζ ≥ 1.0)。
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if !reduced {
            return;
        }
        self.scroll_inertia.clear();
        let keys: Vec<NodeId> = self.transitions.keys();
        for node in keys {
            let Some(tr) = self.transitions.get_mut(node) else {
                continue;
            };
            tr.collapse_spatial();
            if tr.is_settled() {
                self.transitions.remove(node);
            }
        }
        self.snap_all_tracks();
    }

    /// 启动或中途改写通用弹簧轨道(已有轨道时保留当前速度实现可中断过渡)。
    pub fn set_track(
        &mut self,
        node: NodeId,
        property: MotionProperty,
        from: f32,
        to: f32,
        spring: SpringSpec,
    ) {
        let mut node_tracks = self.tracks.remove(node).unwrap_or_default();
        if let Some(existing) = node_tracks.get_mut(&property) {
            existing.set_spring(spring);
            existing.retarget(to);
        } else {
            let mut solver = SpringSolver::new(spring, from);
            solver.retarget(to);
            node_tracks.insert(property, solver);
        }
        self.tracks.insert(node, node_tracks);
    }

    /// 减少动效模式:立即落位到目标值且速度归零。
    pub fn snap_track(
        &mut self,
        node: NodeId,
        property: MotionProperty,
        value: f32,
        spring: SpringSpec,
    ) {
        let mut node_tracks = self.tracks.remove(node).unwrap_or_default();
        node_tracks.insert(property, SpringSolver::new(spring, value));
        self.tracks.insert(node, node_tracks);
    }

    /// 读取指定属性轨道当前值。
    #[must_use]
    pub fn track_value(&self, node: NodeId, property: MotionProperty) -> Option<f32> {
        self.tracks
            .get(node)
            .and_then(|map| map.get(&property))
            .map(|solver| solver.state().value)
    }

    /// 推进所有尚未静止的通用弹簧轨道,收敛项精确落位到目标值。
    pub(crate) fn step_tracks(&mut self, dt_seconds: f32) -> usize {
        let mut moved = 0_usize;
        self.tracks.for_each_mut(|_node, map| {
            for solver in map.values_mut() {
                if solver.is_settled(0.004) {
                    continue;
                }
                solver.step(dt_seconds);
                if solver.is_settled(0.004) {
                    solver.snap_to(solver.target());
                }
                moved += 1;
            }
        });
        moved
    }

    fn snap_all_tracks(&mut self) {
        self.tracks.for_each_mut(|_node, map| {
            for solver in map.values_mut() {
                solver.snap_to(solver.target());
            }
        });
    }

    /// 推进所有在途过渡与通用弹簧轨道一帧(`dt_seconds` 会被 [`MAX_STEP_SECONDS`] 钳制),
    /// 回收已静止项,返回本帧推进的条目数。
    pub fn step(&mut self, dt_seconds: f32) -> usize {
        let keys: Vec<NodeId> = self.transitions.keys();
        let mut stepped = 0_usize;
        for node in keys {
            let Some(tr) = self.transitions.get_mut(node) else {
                continue;
            };
            tr.step(dt_seconds);
            if tr.is_settled() {
                self.transitions.remove(node);
            }
            stepped += 1;
        }
        stepped += self.step_tracks(dt_seconds);
        stepped
    }

    /// 采样节点当前过渡值: `Some((alpha, dx, dy, scale))`。
    #[must_use]
    pub fn sample(&self, node: NodeId) -> Option<(f32, f32, f32, f32)> {
        self.transitions.get(node).map(ActiveTransition::sample)
    }

    /// 原子卸载单节点的滚动、惯性、过渡与弹簧轨道状态。
    pub fn remove_node(&mut self, node: NodeId) {
        self.scroll.remove(node);
        self.scroll_inertia.remove(node);
        self.transitions.remove(node);
        self.tracks.remove(node);
    }

    /// 是否有未静止的动效(过渡、滚动惯性或未收敛弹簧轨道)。
    #[must_use]
    pub fn is_active(&self) -> bool {
        if !self.transitions.is_empty() || !self.scroll_inertia.is_empty() {
            return true;
        }
        let mut active_track = false;
        self.tracks.for_each(|_node, map| {
            if !active_track && map.values().any(|s| !s.is_settled(0.004)) {
                active_track = true;
            }
        });
        active_track
    }

    /// 清空全部在途动效(减少动效立即清空路径用),已存在通用轨道直接落位到目标。
    pub(crate) fn clear_active(&mut self) {
        self.transitions.clear();
        self.scroll_inertia.clear();
        self.snap_all_tracks();
    }

    /// 在途过渡条目数(供 `TableCounts.fades` 兼容报告)。
    #[must_use]
    pub(crate) fn active_transition_count(&self) -> usize {
        self.transitions.len()
    }

    /// 通用弹簧轨道总条目数(供 `TableCounts.motion_tracks` 泄漏验收)。
    #[must_use]
    pub(crate) fn track_count(&self) -> usize {
        let mut total = 0_usize;
        self.tracks.for_each(|_node, map| {
            total += map.len();
        });
        total
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn critical() -> SpringSpec {
        SpringSpec::from_milli(1000, 600)
    }

    #[test]
    fn critically_damped_spring_approaches_target_without_overshoot() {
        let mut solver = SpringSolver::new(critical(), 0.0);
        solver.retarget(100.0);
        let mut max = 0.0_f32;
        for _ in 0..600 {
            let s = solver.step(1.0 / 60.0);
            max = max.max(s.value);
        }
        assert!(max <= 100.5, "critically damped overshoot: {max}");
        assert!((solver.state().value - 100.0).abs() < 0.5);
    }

    #[test]
    fn underdamped_spring_overshoots_then_settles() {
        let mut solver = SpringSolver::new(SpringSpec::from_milli(500, 600), 0.0);
        solver.retarget(100.0);
        let mut max = 0.0_f32;
        for _ in 0..600 {
            max = max.max(solver.step(1.0 / 60.0).value);
        }
        assert!(max > 100.0, "expected overshoot, got {max}");
        assert!(solver.is_settled(0.5), "should settle");
    }

    #[test]
    fn retarget_preserves_velocity_for_interruptible_transition() {
        let mut solver = SpringSolver::new(critical(), 0.0);
        solver.retarget(100.0);
        for _ in 0..8 {
            solver.step(1.0 / 60.0);
        }
        let before = solver.state();
        assert!(before.velocity > 0.0);
        solver.retarget(200.0);
        let after = solver.state();
        assert_eq!(before, after, "retarget must not reset motion");
        // 从当前速度与位置接续(而非从 0 重新起跑):目标更高,一步后继续前进。
        let first = solver.step(1.0 / 60.0);
        assert!(first.value > before.value);
        assert!(first.velocity > 0.0);
    }

    #[test]
    fn scroll_inertia_decays_to_stop_and_clamps_at_bounds() {
        let mut inertia = ScrollInertia::default();
        inertia.start(400.0);
        let mut offset = 0.0_f32;
        for _ in 0..600 {
            offset += inertia.step(1.0 / 60.0, offset, 500.0);
            if !inertia.is_active() {
                break;
            }
        }
        assert!(offset > 50.0 && offset <= 500.0);
        assert!(!inertia.is_active());
    }

    #[test]
    fn scroll_inertia_stops_at_bound_without_jitter() {
        let mut inertia = ScrollInertia::default();
        inertia.start(-600.0);
        let offset = 10.0_f32;
        let moved = inertia.step(1.0 / 60.0, offset, 500.0);
        assert!(moved < 0.0);
        assert!(!inertia.is_active(), "must stop when hitting the bound");
        let again = inertia.step(1.0 / 60.0, 0.0, 500.0);
        assert_eq!(again, 0.0);
    }

    #[test]
    fn transition_runtime_snaps_spatial_on_reduced_motion() {
        let mut rt = TransitionRuntime::new();
        let node = NodeId {
            index: 1,
            generation: 0,
        };
        rt.begin_enter(node, TransitionSpec::fade_rise(), DEFAULT_PHYSICS, false);
        rt.step(1.0 / 60.0);
        let (_alpha_before, _dx, dy_before, _scale) = rt.sample(node).unwrap();
        assert!(dy_before.abs() > 0.1, "spatial offset should be mid-flight");
        rt.set_reduced_motion(true);
        let (alpha_after, dx, dy, scale) = rt.sample(node).unwrap();
        assert_eq!(
            (dx, dy, scale),
            (0.0, 0.0, 1.0),
            "EI-05: spatial must collapse immediately"
        );
        assert!((0.0..=1.0).contains(&alpha_after));
        for _ in 0..120 {
            rt.step(1.0 / 60.0);
        }
        assert!(!rt.is_active());
    }

    #[test]
    fn transition_runtime_retarget_preserves_velocity_and_supports_exit_and_shared_element() {
        let mut rt = TransitionRuntime::new();
        let (src, dst) = (
            NodeId {
                index: 1,
                generation: 0,
            },
            NodeId {
                index: 2,
                generation: 0,
            },
        );
        rt.register_shared_element(
            SharedElementKey {
                id: 42,
                label: "hero".into(),
            },
            Rect {
                x: 0.0,
                y: 0.0,
                width: 40.0,
                height: 40.0,
            },
        );
        rt.begin_shared_morph(
            dst,
            42,
            Rect {
                x: 100.0,
                y: 50.0,
                width: 80.0,
                height: 80.0,
            },
            TransitionSpec::fade_rise(),
            DEFAULT_PHYSICS,
            false,
        );
        let (_, dx, dy, _) = rt.sample(dst).unwrap();
        assert!((dx - (-100.0)).abs() < 0.01 && (dy - (-50.0)).abs() < 0.01);
        rt.begin_exit(src, TransitionSpec::crossfade(), DEFAULT_PHYSICS, false);
        assert!(rt.is_active());
        // Retarget layout move preserves mid-flight velocity.
        rt.begin_layout_move(
            src,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 50.0,
                height: 50.0,
            },
            Rect {
                x: 100.0,
                y: 0.0,
                width: 50.0,
                height: 50.0,
            },
            LayoutTransition {
                tier: SpringTier::Fast,
                animate_position: true,
                animate_size: false,
            },
            DEFAULT_PHYSICS,
            false,
        );
        rt.step(1.0 / 60.0);
        let (_, dx_mid, _, _) = rt.sample(src).unwrap();
        let vel_mid = rt.transitions.get(src).unwrap().dx.state().velocity;
        assert!(dx_mid > -100.0 && dx_mid < 0.0);
        assert!(vel_mid > 0.0, "expected positive mid-flight dx velocity");
        rt.begin_layout_move(
            src,
            Rect {
                x: 100.0,
                y: 0.0,
                width: 50.0,
                height: 50.0,
            },
            Rect {
                x: 200.0,
                y: 0.0,
                width: 50.0,
                height: 50.0,
            },
            LayoutTransition {
                tier: SpringTier::Fast,
                animate_position: true,
                animate_size: false,
            },
            DEFAULT_PHYSICS,
            false,
        );
        let (_, dx_after, _, _) = rt.sample(src).unwrap();
        let vel_after = rt.transitions.get(src).unwrap().dx.state().velocity;
        assert!(
            (dx_after - (dx_mid - 100.0)).abs() < 0.01,
            "layout retarget must preserve residual offset: dx_mid={dx_mid}, dx_after={dx_after}"
        );
        assert_eq!(
            vel_after, vel_mid,
            "layout retarget must preserve in-flight velocity"
        );

        // Retargeting shared morph preserves in-flight position and velocity.
        rt.step(1.0 / 60.0);
        let (_, dst_dx_mid, dst_dy_mid, _) = rt.sample(dst).unwrap();
        let dst_vx_mid = rt.transitions.get(dst).unwrap().dx.state().velocity;
        let dst_vy_mid = rt.transitions.get(dst).unwrap().dy.state().velocity;
        assert!(dst_vx_mid > 0.0 && dst_vy_mid > 0.0);
        rt.begin_shared_morph(
            dst,
            42,
            Rect {
                x: 200.0,
                y: 100.0,
                width: 80.0,
                height: 80.0,
            },
            TransitionSpec::fade_rise(),
            DEFAULT_PHYSICS,
            false,
        );
        let (_, dst_dx_after, dst_dy_after, _) = rt.sample(dst).unwrap();
        let dst_vx_after = rt.transitions.get(dst).unwrap().dx.state().velocity;
        let dst_vy_after = rt.transitions.get(dst).unwrap().dy.state().velocity;
        assert_eq!((dst_dx_after, dst_dy_after), (dst_dx_mid, dst_dy_mid));
        assert_eq!((dst_vx_after, dst_vy_after), (dst_vx_mid, dst_vy_mid));
    }

    #[test]
    fn spring_tracks_converge_and_preserve_velocity_on_retarget() {
        let node = NodeId {
            index: 1,
            generation: 0,
        };
        let mut rt = TransitionRuntime::new();
        let spring = SpringSpec::from_milli(1000, 520);
        rt.set_track(node, MotionProperty::OffsetX, 0.0, 100.0, spring);
        assert!(rt.is_active());
        for _ in 0..4 {
            assert_eq!(rt.step(1.0 / 60.0), 1);
        }
        let mid = rt.track_value(node, MotionProperty::OffsetX).unwrap();
        assert!(mid > 0.0 && mid < 100.0);
        let vel_before = rt
            .tracks
            .get(node)
            .unwrap()
            .get(&MotionProperty::OffsetX)
            .unwrap()
            .state()
            .velocity;
        rt.set_track(node, MotionProperty::OffsetX, 0.0, 200.0, spring);
        let vel_after = rt
            .tracks
            .get(node)
            .unwrap()
            .get(&MotionProperty::OffsetX)
            .unwrap()
            .state()
            .velocity;
        assert_eq!(vel_before, vel_after);

        for _ in 0..600 {
            if !rt.is_active() {
                break;
            }
            rt.step(1.0 / 60.0);
        }
        assert!(!rt.is_active());
        assert_eq!(rt.track_value(node, MotionProperty::OffsetX), Some(200.0));

        rt.remove_node(node);
        assert_eq!(rt.track_value(node, MotionProperty::OffsetX), None);
    }
}

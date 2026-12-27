//! 动效运行时(platform-dlp §3.3):把弹簧物理契约变成逐帧状态机。
//!
//! 契约层 [`forma_design::motion`] 负责预设参数(ζ、k)与校验;本模块只做数值积分与
//! 播放控制形态:**半隐式欧拉**(m=1,无超越函数调用,确定性可回归),支持中途改目标
//! (速度保留 → 可中断过渡)与静止判定。滚动惯性同属"速度驱动位移",用指数摩擦衰减。

/// 单自由度弹簧参数(千分比存储,与 DLP 预设同源,e.g. ζ0.84/k520 → 840/520)。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spring {
    /// 阻尼比千分比(0.60 → 600)。
    pub damping_milli: u16,
    /// 刚度 ω₀²(m=1;520 表示 ω₀≈22.8 rad/s)。
    pub stiffness: u16,
}

impl Spring {
    /// 由千分比参数构造。
    #[must_use]
    pub const fn new(damping_milli: u16, stiffness: u16) -> Self {
        Self {
            damping_milli,
            stiffness,
        }
    }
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

/// 单自由度弹簧求解器(半隐式欧拉,确定性)。
#[derive(Debug, Clone)]
pub struct SpringSolver {
    spring: Spring,
    target: f32,
    state: SpringState,
}

impl SpringSolver {
    /// 从 `value` 静止出发,目标先置为 `value`。
    #[must_use]
    pub fn new(spring: Spring, value: f32) -> Self {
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn critical() -> Spring {
        Spring::new(1000, 600)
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
        let mut solver = SpringSolver::new(Spring::new(500, 600), 0.0);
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
}

/// 入场过渡:整棵子树淡入 + 上移(platform-dlp §3.3 spatial 档)。
///
/// 只动 opacity 与位移两轴(EI-05:颜色/透明度不做弹簧过冲的材质属性;两轴用同一
/// 参数集,默认 ζ0.84/k520)。子树继承由 `FrameEngine::collect_scene` 处理。
#[derive(Debug, Clone)]
pub struct EnterFade {
    alpha: SpringSolver,
    offset: SpringSolver,
}

impl EnterFade {
    /// 从 `from_offset_y`(px,正数=初始下移)开始入场。
    #[must_use]
    pub fn new(spring: Spring, from_offset_y: f32) -> Self {
        let mut alpha = SpringSolver::new(spring, 0.0);
        alpha.retarget(1.0);
        let mut offset = SpringSolver::new(spring, from_offset_y);
        offset.retarget(0.0);
        Self { alpha, offset }
    }

    /// 当前不透明度(0..=1)。
    #[must_use]
    pub fn alpha(&self) -> f32 {
        self.alpha.state().value.clamp(0.0, 1.0)
    }

    /// 当前位移(px,子树继承)。
    #[must_use]
    pub fn offset_y(&self) -> f32 {
        self.offset.state().value
    }

    /// 推进一帧(`dt_seconds` 会被 [`MAX_STEP_SECONDS`] 钳制)。
    pub fn step(&mut self, dt_seconds: f32) {
        self.alpha.step(dt_seconds);
        self.offset.step(dt_seconds);
    }

    /// 是否已静止到目标。
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.alpha.is_settled(0.004) && self.offset.is_settled(0.05)
    }
}

impl Default for EnterFade {
    fn default() -> Self {
        Self::new(Spring::new(840, 520), 8.0)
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

/// 动效运行时聚合(`MotionRuntime`, SPEC-02-R2.1):滚动偏移、滚动惯性、入场过渡与通用弹簧轨道。
#[derive(Default)]
pub(crate) struct MotionRuntime {
    /// 滚动偏移表(节点 → 垂直偏移 px,ADR-007)。
    pub(crate) scroll: std::collections::BTreeMap<forma_kernel::NodeId, f32>,
    /// 滚动惯性表(节点 → 速度状态)。
    pub(crate) scroll_inertia: std::collections::BTreeMap<forma_kernel::NodeId, ScrollInertia>,
    /// 入场过渡表(节点 → 透明度/位移弹簧)。
    pub(crate) fades: std::collections::BTreeMap<forma_kernel::NodeId, EnterFade>,
    /// 通用可中断弹簧轨道表(`(node, property)` → 弹簧求解器)。
    pub(crate) tracks:
        std::collections::BTreeMap<(forma_kernel::NodeId, MotionProperty), SpringSolver>,
}

impl MotionRuntime {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// 启动或中途改写通用弹簧轨道(已有轨道时保留当前速度实现可中断过渡)。
    pub(crate) fn set_track(
        &mut self,
        node: forma_kernel::NodeId,
        property: MotionProperty,
        from: f32,
        to: f32,
        spring: Spring,
    ) {
        let key = (node, property);
        if let Some(existing) = self.tracks.get_mut(&key) {
            existing.retarget(to);
        } else {
            let mut solver = SpringSolver::new(spring, from);
            solver.retarget(to);
            self.tracks.insert(key, solver);
        }
    }

    /// 减少动效模式:立即落位到目标值且速度归零。
    pub(crate) fn snap_track(
        &mut self,
        node: forma_kernel::NodeId,
        property: MotionProperty,
        value: f32,
        spring: Spring,
    ) {
        self.tracks
            .insert((node, property), SpringSolver::new(spring, value));
    }

    /// 读取指定属性轨道当前值。
    #[must_use]
    pub(crate) fn track_value(
        &self,
        node: forma_kernel::NodeId,
        property: MotionProperty,
    ) -> Option<f32> {
        self.tracks
            .get(&(node, property))
            .map(|solver| solver.state().value)
    }

    /// 推进所有尚未静止的通用弹簧轨道,收敛项精确落位到目标值。
    pub(crate) fn step_tracks(&mut self, dt_seconds: f32) -> usize {
        let mut moved = 0_usize;
        for solver in self.tracks.values_mut() {
            if solver.is_settled(0.004) {
                continue;
            }
            solver.step(dt_seconds);
            if solver.is_settled(0.004) {
                *solver = SpringSolver::new(solver.spring, solver.target());
            }
            moved += 1;
        }
        moved
    }

    /// 原子卸载单节点的滚动、惯性、过渡与弹簧轨道状态。
    pub(crate) fn remove_node(&mut self, node: forma_kernel::NodeId) {
        self.scroll.remove(&node);
        self.scroll_inertia.remove(&node);
        self.fades.remove(&node);
        self.tracks.retain(|(n, _), _| *n != node);
    }

    /// 是否有未静止的动效(入场过渡、滚动惯性或未收敛弹簧轨道)。
    #[must_use]
    pub(crate) fn is_active(&self) -> bool {
        !self.fades.is_empty()
            || !self.scroll_inertia.is_empty()
            || self.tracks.values().any(|s| !s.is_settled(0.004))
    }

    /// 清空全部在途动效(减少动效 EI-05 触发),已存在轨道直接落位到目标。
    pub(crate) fn clear_active(&mut self) {
        self.fades.clear();
        self.scroll_inertia.clear();
        for solver in self.tracks.values_mut() {
            *solver = SpringSolver::new(solver.spring, solver.target());
        }
    }
}

#[cfg(test)]
mod track_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn spring_tracks_converge_and_preserve_velocity_on_retarget() {
        let node = forma_kernel::NodeId {
            index: 1,
            generation: 0,
        };
        let mut rt = MotionRuntime::new();
        let spring = Spring::new(1000, 520);
        rt.set_track(node, MotionProperty::OffsetX, 0.0, 100.0, spring);
        assert!(rt.is_active());
        for _ in 0..4 {
            assert_eq!(rt.step_tracks(1.0 / 60.0), 1);
        }
        let mid = rt.track_value(node, MotionProperty::OffsetX).unwrap();
        assert!(mid > 0.0 && mid < 100.0);
        let vel_before = rt
            .tracks
            .get(&(node, MotionProperty::OffsetX))
            .unwrap()
            .state()
            .velocity;
        rt.set_track(node, MotionProperty::OffsetX, 0.0, 200.0, spring);
        let vel_after = rt
            .tracks
            .get(&(node, MotionProperty::OffsetX))
            .unwrap()
            .state()
            .velocity;
        assert_eq!(vel_before, vel_after);

        for _ in 0..600 {
            if !rt.is_active() {
                break;
            }
            rt.step_tracks(1.0 / 60.0);
        }
        assert!(!rt.is_active());
        assert_eq!(rt.track_value(node, MotionProperty::OffsetX), Some(200.0));

        rt.remove_node(node);
        assert_eq!(rt.track_value(node, MotionProperty::OffsetX), None);
    }
}

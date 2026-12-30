//! 帧调度状态机与重入守卫(core-engine §4.1 的 8 相不变量,M1 落状态机与守卫)。
//!
//! P0–P7 相位必须严格 +1 推进;P3 起业务 Signal 写入被写守卫拒绝;
//! 布局期(守卫区间内)树结构变更被拒。M1 取保守守卫区间 [P3, P7]。

use crate::MAX_LAYOUT_PASSES;
use crate::error::FormaError;

/// 帧相位(规范 §4.1 表,名字与英文列逐字对应)。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub enum FramePhase {
    /// P0:环境快照冻结。
    InputEnvIngestion,
    /// P1:反应式冲刷(Glitch-Free,重入 ≤64)。
    ReactiveFlush,
    /// P2:树与自适应解析(新交互节点须 Role + 非空 AccessibleName)。
    TreeAdaptiveResolve,
    /// P3:布局与文本协同(重排 ≤4 轮;禁回写业务 Signal)。
    LayoutTextCoPass,
    /// P4:人体工学几何守卫。
    ErgonomicGeometryGuard,
    /// P5:增量绘制与场景。
    IncrementalPaintScene,
    /// P6:GPU 提交 / Headless(零运行时着色器编译)。
    GpuSubmitHeadless,
    /// P7:语义同步与遥测(不阻塞下一帧 VSync)。
    SemanticSyncTelemetry,
}

impl FramePhase {
    /// 相位序号 0..8。
    #[must_use]
    pub const fn index(self) -> u8 {
        match self {
            Self::InputEnvIngestion => 0,
            Self::ReactiveFlush => 1,
            Self::TreeAdaptiveResolve => 2,
            Self::LayoutTextCoPass => 3,
            Self::ErgonomicGeometryGuard => 4,
            Self::IncrementalPaintScene => 5,
            Self::GpuSubmitHeadless => 6,
            Self::SemanticSyncTelemetry => 7,
        }
    }

    /// 规范表英文列名(逐字)。
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::InputEnvIngestion => "Input & Env Ingestion",
            Self::ReactiveFlush => "Reactive Flush",
            Self::TreeAdaptiveResolve => "Tree & Adaptive Resolve",
            Self::LayoutTextCoPass => "Layout & Text Co-Pass",
            Self::ErgonomicGeometryGuard => "Ergonomic Geometry Guard",
            Self::IncrementalPaintScene => "Incremental Paint & Scene",
            Self::GpuSubmitHeadless => "GPU Submit / Headless",
            Self::SemanticSyncTelemetry => "Semantic Sync & Telemetry",
        }
    }

    /// 全部相位(规范顺序)。
    #[must_use]
    pub const fn all() -> [FramePhase; 8] {
        [
            Self::InputEnvIngestion,
            Self::ReactiveFlush,
            Self::TreeAdaptiveResolve,
            Self::LayoutTextCoPass,
            Self::ErgonomicGeometryGuard,
            Self::IncrementalPaintScene,
            Self::GpuSubmitHeadless,
            Self::SemanticSyncTelemetry,
        ]
    }
}

/// 帧调度器:严格 8 相推进 + 写守卫托管。
#[derive(Debug)]
pub struct FrameScheduler {
    current: Option<FramePhase>,
}

impl FrameScheduler {
    /// 新调度器(未进入任何相位)。
    #[must_use]
    pub const fn new() -> Self {
        Self { current: None }
    }

    /// 当前相位(帧外为 `None`)。
    #[must_use]
    pub const fn current(&self) -> Option<FramePhase> {
        self.current
    }

    /// 开帧:进入 P0;已在帧内报 `PhaseSkipped`。
    pub fn begin_frame(&mut self) -> Result<FramePhase, FormaError> {
        if let Some(got) = self.current {
            return Err(FormaError::PhaseSkipped {
                expected: FramePhase::InputEnvIngestion,
                got,
            });
        }
        self.current = Some(FramePhase::InputEnvIngestion);
        Ok(FramePhase::InputEnvIngestion)
    }

    /// 推进到 `next`:必须严格 +1,否则 `PhaseSkipped { expected, got }`。
    pub fn advance_to(&mut self, next: FramePhase) -> Result<FramePhase, FormaError> {
        let Some(cur) = self.current else {
            return Err(FormaError::PhaseSkipped {
                expected: FramePhase::InputEnvIngestion,
                got: next,
            });
        };
        let expected_index = cur.index().saturating_add(1);
        if next.index() != expected_index {
            return Err(FormaError::PhaseSkipped {
                expected: FramePhase::all()[expected_index.min(7) as usize],
                got: next,
            });
        }
        self.current = Some(next);
        Ok(next)
    }

    /// 收帧:任意相位可中止;清当前相位。返回被中止时的相位(诊断)。
    pub fn end_frame(&mut self) -> Option<FramePhase> {
        self.current.take()
    }

    /// 写守卫是否生效(规范:P3 起至帧末禁写业务 Signal;M1 保守区间 [P3, P7])。
    #[must_use]
    pub const fn write_guard_phase(&self) -> Option<FramePhase> {
        match self.current {
            Some(phase) if phase.index() >= FramePhase::LayoutTextCoPass.index() => Some(phase),
            _ => None,
        }
    }

    /// 布局期树变更守卫(布局期禁增删节点,core-engine §4.1 P3 行)。
    ///
    /// M1 保守实现:守卫区间 [P3, P7] 内一律拒绝。
    pub const fn check_tree_mutation(&self) -> Result<(), FormaError> {
        match self.write_guard_phase() {
            Some(phase) => Err(FormaError::GuardViolation(phase)),
            None => Ok(()),
        }
    }
}

impl Default for FrameScheduler {
    fn default() -> Self {
        Self::new()
    }
}

/// 单轮布局pass结果。
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum PassOutcome {
    /// 布局稳定,不再迭代。
    Stable,
    /// 有变更,附最大位移变化量(dp)。
    Changed(f32),
}

/// 运行布局pass循环(规范 §4.1 P3:≥1 轮;迟滞内或 Stable 收敛;>4 轮熔断)。
///
/// `pass_fn(round)` 返回本轮结果;闭包由调用方提供,本函数只管轮次与熔断。
pub fn run_layout_passes(mut pass_fn: impl FnMut(u32) -> PassOutcome) -> Result<u32, FormaError> {
    let mut rounds = 0u32;
    loop {
        rounds += 1;
        match pass_fn(rounds) {
            PassOutcome::Stable => return Ok(rounds),
            PassOutcome::Changed(delta) if (0.0..=crate::LAYOUT_HYSTERESIS_DP).contains(&delta) => {
                return Ok(rounds);
            }
            PassOutcome::Changed(_) if rounds >= MAX_LAYOUT_PASSES => {
                return Err(FormaError::LayoutThrash {
                    passes: MAX_LAYOUT_PASSES,
                });
            }
            PassOutcome::Changed(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn phases_advance_strictly_in_order() {
        let mut sched = FrameScheduler::new();
        sched.begin_frame().unwrap();
        for expected in FramePhase::all().iter().skip(1) {
            let phase = sched.advance_to(*expected).unwrap();
            assert_eq!(phase.index(), expected.index());
            assert_eq!(phase.name(), expected.name());
        }
        assert_eq!(sched.current(), Some(FramePhase::SemanticSyncTelemetry));
    }

    #[test]
    fn skipping_a_phase_is_rejected_with_expected_and_got() {
        let mut sched = FrameScheduler::new();
        sched.begin_frame().unwrap();
        let err = sched
            .advance_to(FramePhase::ErgonomicGeometryGuard)
            .unwrap_err();
        match err {
            FormaError::PhaseSkipped { expected, got } => {
                assert_eq!(expected, FramePhase::ReactiveFlush);
                assert_eq!(got, FramePhase::ErgonomicGeometryGuard);
            }
            other => panic!("期望 PhaseSkipped,得到 {other:?}"),
        }
    }

    #[test]
    fn layout_passes_converge_within_hysteresis() {
        let rounds = run_layout_passes(|round| {
            if round < 3 {
                PassOutcome::Changed(12.0)
            } else {
                PassOutcome::Changed(2.0)
            }
        })
        .unwrap();
        assert_eq!(rounds, 3, "前两轮超迟滞,第三轮 2.0dp ≤ 4.0dp 收敛");
    }

    #[test]
    fn layout_thrash_after_max_passes_is_fused() {
        let err = run_layout_passes(|_| PassOutcome::Changed(100.0)).unwrap_err();
        assert_eq!(
            err,
            FormaError::LayoutThrash {
                passes: MAX_LAYOUT_PASSES
            }
        );
    }

    #[test]
    fn layout_passes_do_not_converge_on_negative_or_nan_delta() {
        let neg_err = run_layout_passes(|_| PassOutcome::Changed(-1.0)).unwrap_err();
        assert_eq!(
            neg_err,
            FormaError::LayoutThrash {
                passes: MAX_LAYOUT_PASSES
            }
        );
        let nan_err = run_layout_passes(|_| PassOutcome::Changed(f32::NAN)).unwrap_err();
        assert_eq!(
            nan_err,
            FormaError::LayoutThrash {
                passes: MAX_LAYOUT_PASSES
            }
        );
    }

    #[test]
    fn write_guard_covers_layout_to_end_of_frame() {
        let mut sched = FrameScheduler::new();
        sched.begin_frame().unwrap();
        sched.advance_to(FramePhase::ReactiveFlush).unwrap();
        assert!(sched.write_guard_phase().is_none(), "P1 尚不守卫");
        sched.advance_to(FramePhase::TreeAdaptiveResolve).unwrap();
        assert!(sched.write_guard_phase().is_none(), "P2 尚不守卫");
        sched.advance_to(FramePhase::LayoutTextCoPass).unwrap();
        assert_eq!(
            sched.write_guard_phase(),
            Some(FramePhase::LayoutTextCoPass)
        );
        assert!(sched.check_tree_mutation().is_err(), "布局期树变更被拒");
        sched.end_frame();
        assert!(sched.check_tree_mutation().is_ok(), "帧外解除守卫");
    }
}

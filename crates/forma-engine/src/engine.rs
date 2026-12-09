//! 帧循环总编本体(详设 §2/§3/§6):`FrameEngine::tick` 相位流水线。
//!
//! 相位推进依赖内核 [`FrameScheduler`] 守卫,布局迟滞依赖
//! [`forma_kernel::run_layout_passes`],本模块只做组装与判定,不复制守卫逻辑。

use std::collections::BTreeMap;

use forma_kernel::compact::{render_compact, render_diff};
use forma_kernel::{
    AccessibilityTree, EventBus, FormaError, FramePhase, FrameScheduler, LAYOUT_HYSTERESIS_DP,
    NodeArena, NodeId, PassOutcome, ReactiveGraph, run_layout_passes,
};
use forma_layout::{LayoutCacheTable, LeafText, Size, StyleTable, run_layout_with_text};
use forma_text::TextEngine;

use crate::bridge::TextBridgeAdapter;
use crate::render::{NullBackend, RenderBackend};

/// 单帧执行报告(详设 §6)。
#[derive(Debug, Clone)]
pub struct TickReport {
    /// 引擎自增帧号(从 0 起)。
    pub frame: u64,
    /// P3 实际布局轮数(含首轮)。
    pub layout_passes: u32,
    /// P7 `@eN` 快照文本(§7.3)。
    pub compact_rendered: String,
    /// P7 增量 Diff 文本;首帧无前快照为 `None`(§7.3)。
    pub compact_diff: Option<String>,
}

/// 帧循环总编(详设 §2):聚合应用树与各子系统,`tick` 驱动 P1→P7 主链。
///
/// P0 输入派发留组合根(M1 事件经 [`FrameEngine::bus`] 直调,M2 接入 tick)。
pub struct FrameEngine {
    /// 保留树 SSOT(§4.3)。
    pub tree: NodeArena,
    /// 布局样式表(forma-layout,`NodeId → taffy::Style`)。
    pub styles: StyleTable,
    /// 布局缓存(taffy 适配,含 final_layout/hit_test)。
    pub cache: LayoutCacheTable,
    /// 文本测量引擎(forma-text)。
    pub text: TextEngine,
    /// 相位机(内核守卫,`begin_frame/advance_to/end_frame`)。
    pub scheduler: FrameScheduler,
    /// 事件总线(P0;M1 由组合根直调 dispatch)。
    pub bus: EventBus,
    /// 语义树(P2 校验/P7 消费源)。
    pub ax: AccessibilityTree,
    /// P4 渲染后端(M1 默认 [`NullBackend`])。
    pub backend: Box<dyn RenderBackend>,
    /// 视口尺寸(P3 布局约束,布局单位 px)。
    pub viewport: Size<f32>,
    /// 引擎侧叶子文本载荷表(详设 §4)。
    pub leaf_texts: BTreeMap<NodeId, LeafText>,
    /// 已渲染帧号。
    frame: u64,
    /// 上一帧 `@eN` 快照(增量 Diff 基准)。
    prev_snapshot: Option<forma_kernel::compact::CompactSnapshot>,
}

impl FrameEngine {
    /// 构造:各子系统零值初始化,后端默认占位。
    pub fn new(viewport: Size<f32>) -> Self {
        Self {
            tree: NodeArena::new(),
            styles: StyleTable::new(),
            cache: LayoutCacheTable::new(),
            text: TextEngine::new(),
            scheduler: FrameScheduler::new(),
            bus: EventBus::new(),
            ax: AccessibilityTree::default(),
            backend: Box::new(NullBackend::default()),
            viewport,
            leaf_texts: BTreeMap::new(),
            frame: 0,
            prev_snapshot: None,
        }
    }

    /// 注册/更新叶子文本载荷(详设 §4)。
    pub fn set_leaf_text(
        &mut self,
        node: NodeId,
        text: impl Into<String>,
        font_size: f32,
        weight: u16,
    ) {
        self.leaf_texts.insert(
            node,
            LeafText {
                content: text.into(),
                font_size,
                weight,
            },
        );
    }

    /// 驱动一帧:P1 flush → P3 布局迟滞循环 → P4 渲染 → P7 快照/Diff。
    ///
    /// `root` 由组合根每帧显式传入(详设 §3,引擎不做根推断);P0 输入派发
    /// 属组合根职责(M1);信号写守卫自 P3 起由内核强制(§4.1)。
    pub fn tick(&mut self, graph: &ReactiveGraph, root: NodeId) -> Result<TickReport, FormaError> {
        self.scheduler.begin_frame()?;

        // P1:Push-Pull 收敛;熔断错误原样上抛终止本帧(§4.2)。
        graph.flush()?;
        // P1→P3:布局起禁写业务 Signal(§4.1;P3 相位名 LayoutTextCoPass)。
        graph.set_write_guard(Some(FramePhase::LayoutTextCoPass));

        // P3:迟滞循环(内核守卫封顶 MAX_LAYOUT_PASSES)。闭包返回 PassOutcome
        // 无错误通道,布局错误外带变量早停,循环结束上抛(详设 §3.1)。
        let mut prev_size: Option<(f32, f32)> = None;
        let mut layout_err: Option<FormaError> = None;
        let layout_passes = run_layout_passes(|_round| {
            let mut bridge = TextBridgeAdapter::new(&mut self.text, &self.leaf_texts);
            if let Err(e) = run_layout_with_text(
                &self.tree,
                root,
                self.viewport,
                &self.styles,
                &mut self.cache,
                Some(&mut bridge),
                None,
            ) {
                layout_err = Some(e);
                return PassOutcome::Stable;
            }
            let (w, h) = match self.cache.final_layout(root) {
                Some(l) => (l.size.width, l.size.height),
                None => return PassOutcome::Stable,
            };
            match prev_size {
                None => {
                    prev_size = Some((w, h));
                    PassOutcome::Changed(0.0)
                }
                Some((pw, ph)) => {
                    let delta = (w - pw).abs().max((h - ph).abs());
                    prev_size = Some((w, h));
                    if delta <= LAYOUT_HYSTERESIS_DP {
                        PassOutcome::Stable
                    } else {
                        PassOutcome::Changed(delta)
                    }
                }
            }
        });
        if let Some(e) = layout_err {
            return Err(e);
        }
        let layout_passes = layout_passes?;

        // P4:渲染后端调用(占位)。
        self.backend.render(self.frame)?;

        // P7:@eN 快照与增量 Diff(§7.3);首帧无基准无 Diff。
        let snapshot = render_compact(&self.ax);
        let diff = self
            .prev_snapshot
            .as_ref()
            .map(|prev| render_diff(prev, &snapshot).render());
        let rendered = snapshot.render();
        self.prev_snapshot = Some(snapshot);

        // 帧末解除写守卫:§4.1 禁写窗口为 P3..=帧末。
        graph.set_write_guard(None);
        self.scheduler.end_frame();
        let frame = self.frame;
        self.frame += 1;
        Ok(TickReport {
            frame,
            layout_passes,
            compact_rendered: rendered,
            compact_diff: diff,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use forma_kernel::{InsertPos, Role};

    fn viewport() -> Size<f32> {
        Size {
            width: 200.0,
            height: 200.0,
        }
    }

    // root(固定 100×100) 下挂两个固定尺寸盒,构最小可布局树。
    fn sample_tree(engine: &mut FrameEngine) -> NodeId {
        let root = engine.tree.create_node();
        let a = engine.tree.create_node();
        let b = engine.tree.create_node();
        engine
            .tree
            .insert_child(root, a, InsertPos::Append)
            .unwrap();
        engine
            .tree
            .insert_child(root, b, InsertPos::Append)
            .unwrap();
        for (id, w, h) in [(root, 100.0, 100.0), (a, 50.0, 50.0), (b, 50.0, 50.0)] {
            engine.styles.insert(
                id,
                forma_layout::Style {
                    size: forma_layout::Size {
                        width: forma_layout::Dimension::length(w),
                        height: forma_layout::Dimension::length(h),
                    },
                    ..forma_layout::Style::default()
                },
            );
        }
        root
    }

    // 详设 §7-1/2:tick 走完主链产出报告;固定树首轮即收敛(轮数 ≥1 且 ≤4)。
    #[test]
    fn tick_drives_phases_and_converges_within_cap() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let _owner = graph.owner();

        let r1 = engine.tick(&graph, root).unwrap();
        assert_eq!(r1.frame, 0);
        assert!(
            (1..=4).contains(&r1.layout_passes),
            "首轮轮数 {}",
            r1.layout_passes
        );
        assert!(r1.compact_diff.is_none(), "首帧无前快照无 Diff");

        let r2 = engine.tick(&graph, root).unwrap();
        assert_eq!(r2.frame, 1);
        assert!(r2.compact_diff.is_some(), "次帧有前快照产 Diff 槽位");
        assert_eq!(
            r2.compact_rendered, r1.compact_rendered,
            "树未变快照逐位一致"
        );
    }

    // 详设 §7-5:P2 登记交互节点后,连续两帧无变化 → 快照一致且 Diff 无差异行。
    #[test]
    fn compact_diff_stable_between_identical_frames() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        engine.ax.register(root, Role::Button, "OK").unwrap();

        let graph = forma_kernel::ReactiveGraph::new();
        let _ = graph.owner();
        let r1 = engine.tick(&graph, root).unwrap();
        let r2 = engine.tick(&graph, root).unwrap();
        assert_eq!(r2.compact_rendered, r1.compact_rendered);
        let d = r2.compact_diff.unwrap_or_default();
        assert!(!d.contains('+'), "无变化 Diff 不含新增行: {d}");
    }

    // 详设 §7-4:帧末写守卫已解除(§4.1 禁写窗口 P3..=帧末)。
    #[test]
    fn tick_clears_write_guard_at_frame_end() {
        let mut engine = FrameEngine::new(viewport());
        let root = sample_tree(&mut engine);
        let graph = forma_kernel::ReactiveGraph::new();
        let owner = graph.owner();
        let signal = owner.signal(1u32).unwrap();

        engine.tick(&graph, root).unwrap();
        // 帧外(P0 前)写业务 Signal 合法。
        signal.set(2).unwrap();
    }
}

//! FormaUI 帧循环总编(ADR-005):L2 被治底座,依赖收口 kernel+layout+text。
//!
//! 把 core-engine §4.1 八相位帧循环的内核守卫与三个 sibling crate 组装为
//! 单线程确定性 [`FrameEngine::tick`]:P1 Signal flush → P3 布局(迟滞循环 +
//! dirty 裁剪就绪)→ P4 渲染后端 → P7 `@eN` 快照与增量 Diff。
//! 本 crate 禁依赖任何 L6(ax/harness/test/shell)与前端。

mod bridge;
mod engine;
mod motion;
mod render;

pub use bridge::TextBridgeAdapter;
pub use engine::{EngineInput, FrameEngine, TickReport};
pub use forma_kernel::RenderBackend;
pub use motion::{ScrollInertia, Spring, SpringSolver, SpringState};
pub use render::NullBackend;

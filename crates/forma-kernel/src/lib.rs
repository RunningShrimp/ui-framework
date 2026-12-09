//! FormaUI 微内核(Phase 0 / M1)。
//!
//! 六大模块:保留节点树([`tree`])、Push-Pull 反应式图([`reactive`])、
//! 帧调度状态机([`schedule`])、SoA 分表脏标记([`dirty`])、代际句柄([`id`])、
//! 错误分类([`error`])。
//!
//! 约束:零外部依赖(仅 `core` + `alloc`;`std` 特性只用于 panic 隔离,
//! 见 core-engine §6);`unsafe_code = deny`;错误统一 [`FormaError`]。
//! 常量是护栏不是配置,改动必须先改 `docs/architecture/` 并走 ADR。

#![cfg_attr(not(feature = "std"), no_std)]
#![deny(unsafe_code)]

extern crate alloc;

pub mod dirty;
pub mod error;
pub mod id;
pub mod reactive;
pub mod schedule;
pub mod tree;

pub use dirty::DirtyFlags;
pub use error::FormaError;
pub use id::NodeId;
pub use reactive::{Effect, Memo, Owner, ReactiveContext, ReactiveGraph, Signal};
pub use schedule::{FramePhase, FrameScheduler, PassOutcome};
pub use tree::{InsertPos, NodeArena};

/// P1 冲刺最大重入深度(core-engine §4.1;超出即熔断 `ReactiveCycleDetected`)。
pub const MAX_REACTIVE_DEPTH: u32 = 64;

/// 单帧最大重排轮数(core-engine §4.1 P3;超出即 `LayoutThrash`)。
pub const MAX_LAYOUT_PASSES: u32 = 4;

/// 重排收敛迟滞(dp,core-engine §4.1 P3;变更量 ≤ 此值视为稳定)。
pub const LAYOUT_HYSTERESIS_DP: f32 = 4.0;

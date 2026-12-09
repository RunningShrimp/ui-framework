//! FormaUI AI-Native Harness 控制面(L6,ai-native §1.3/§3/§5)。
//!
//! 本 crate 承载 Harness 的**确定性控制面**:会话状态机(Constrain → Inform →
//! Verify → Correct → Escalate)、四维熔断器(步数/预算/自愈重试/重复指纹)、
//! 观察折叠器、三级检查点编排(Level A/B 联合登记)与有界人工升级简报。
//!
//! 设计边界(M1):
//! - 纯逻辑、零平台调用、零 `unsafe`;Git Worktree/Shadow Ref 与 SQLite 状态机
//!   持久化(H-M2)不在本里程碑;
//! - 只依赖 `forma-kernel`(`CheckpointId` 与事务语义),不依赖前端 crate。
//!
//! # 规范锚点
//! - §3 五态有限状态机;
//! - §5.2 三级原子检查点;
//! - §5.3 四维硬熔断阈值与 Doer/Reviewer 职责分离;
//! - §5.4 有界升级简报(≤1500 tokens)。
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
#![allow(clippy::module_name_repetitions)]

extern crate alloc;

pub mod checkpoints;
pub mod escalation;
pub mod observations;
pub mod session;

pub use checkpoints::{Checkpoint, CheckpointRegistry};
pub use escalation::{EscalationBrief, MAX_BRIEF_TOKENS, brief_from_session};
pub use observations::{
    CollapsedView, KEEP_RECENT_ROUNDS, MAX_SUMMARY_CHARS, Observation, ObservationLog,
};
pub use session::{
    BUDGET_WARN_RATIO, EscalationReason, MAX_BUDGET_TOKENS, MAX_SELF_HEAL_RETRIES, MAX_STEPS,
    REPEAT_FINGERPRINT_LIMIT, ReviewVerdict, Session, SessionSnapshot, SessionState, StepOutcome,
};

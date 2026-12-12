//! FormaUI AI-Native Harness 控制面(L6,ai-native §1.3/§3/§5)。
//!
//! 本 crate 承载 Harness 的**确定性控制面**:会话状态机(Constrain → Inform →
//! Verify → Correct → Escalate)、四维熔断器(步数/预算/自愈重试/重复指纹)、
//! 观察折叠器、三级检查点编排(Level A/B 联合登记)与有界人工升级简报。
//!
//! 设计边界:
//! - M1:纯逻辑控制面(零平台调用、零 `unsafe`);
//! - M2 第一刀:`git` 模块封装 Shadow Ref(私有 refs 命名空间,不移动 HEAD),
//!   见 ai-native §5.2 Level A;Worktree 池与 SQLite 状态机后续补;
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

pub mod arch_gate;
pub mod breaker;
pub mod checkpoint;
pub mod checkpoints;
pub mod code_edit;
pub mod code_view;
pub mod docs_tools;
pub mod escalation;
pub mod git;
pub mod guard;
pub mod lease;
pub mod observations;
pub mod run_tests;

pub mod sandbox;
pub use run_tests::{
    ProcessRunner, RunTestsCommand, RunTestsProvider, TOOL_RUN_TESTS, TestRunOutput, TestRunRaw,
    TestRunner, default_run_id, execute as execute_run_tests, run_slice_tests, test_command_args,
};
pub mod session;
pub mod symbol_graph;
#[cfg(test)]
mod testsupport;
pub mod worktree;
pub mod worktree_tools;

pub use arch_gate::{
    ArchGateProvider, CheckArchCommand, CheckArchMode, TOOL_CHECK_ARCH,
    execute as execute_check_arch,
};
pub use breaker::{
    BreakerFlagOverrides, BreakerInput, BreakerLimits, BreakerVerdict, TRIP_ACTION,
    evaluate as breaker_evaluate,
};
pub use checkpoint::{
    CheckpointCommand, CheckpointProvider, TOOL_CHECKPOINT_CREATE, TOOL_CHECKPOINT_DIFF,
    TOOL_CHECKPOINT_LIST, TOOL_CHECKPOINT_RESTORE, execute as execute_checkpoint,
};
pub use checkpoints::{AutoAnchor, Checkpoint, CheckpointRegistry};
pub use code_edit::{
    CodeEditProvider, EditCodeCommand, LineEdit, TOOL_CODE_EDIT_ATOMIC,
    execute as execute_code_edit_atomic,
};
pub use code_view::{
    CodeViewProvider, ReadCodeCommand, TOOL_CODE_VIEW, execute as execute_code_view,
};
pub use docs_tools::{
    DocsProvider, ReadDocsCommand, TOOL_READ_DOCS_LOCAL, execute as execute_read_docs,
};
pub use escalation::{EscalationBrief, MAX_BRIEF_TOKENS, brief_from_session};
pub use git::{GitRepo, SHADOW_REF_PREFIX, ShadowRef, shadow_ref_name};
pub use lease::{DEFAULT_LEASE_TTL_MS, Lease, LeaseBook, LeaseManager, LeaseStore};
pub use observations::{
    CollapsedView, KEEP_RECENT_ROUNDS, MAX_SUMMARY_CHARS, Observation, ObservationLog,
};
pub use session::{
    BUDGET_WARN_RATIO, EscalationReason, MAX_BUDGET_TOKENS, MAX_SELF_HEAL_RETRIES, MAX_STEPS,
    REPEAT_FINGERPRINT_LIMIT, ReviewVerdict, Session, SessionSnapshot, SessionState, StepOutcome,
};
pub use symbol_graph::{
    SymbolGraphCommand, SymbolGraphProvider, TOOL_SYMBOL_GRAPH, execute as execute_symbol_graph,
};
pub use worktree::{MAX_CONCURRENT_WORKTREES, WORKTREE_ROOT, WorktreeEntry, WorktreePool};
pub use worktree_tools::{
    TOOL_LEASE_RENEW, TOOL_WORKTREE_ACQUIRE, TOOL_WORKTREE_LIST, TOOL_WORKTREE_RELEASE,
    WorktreeProvider,
};

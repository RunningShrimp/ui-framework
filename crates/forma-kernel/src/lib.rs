//! FormaUI 微内核(Phase 0 / M1,M2 前置基建起步)。
//!
//! 十六大模块:保留节点树([`tree`])、Push-Pull 反应式图([`reactive`])、
//! 帧调度状态机([`schedule`])、SoA 分表脏标记([`dirty`])、代际句柄([`id`])、
//! 错误分类([`error`])、扩展契约([`extension`])、扩展注册表([`registry`])、
//! 事务日志([`transaction`])、确定性基元([`determinism`])、
//! 事件总线三段派发与审批盾([`events`])、无障碍语义树([`accesskit`])、
//! HITL 审批核销台账([`hitl`])、@eN 紧凑快照渲染器([`compact`])、
//! 帧遥测聚合([`telemetry`])。
//!
//! 约束:零外部依赖(仅 `core` + `alloc`;`std` 特性只用于 panic 隔离,
//! 见 core-engine §6);`unsafe_code = deny`;错误统一 [`FormaError`]。
//! 常量是护栏不是配置,改动必须先改 `docs/architecture/` 并走 ADR。

#![cfg_attr(not(feature = "std"), no_std)]
#![deny(unsafe_code)]

extern crate alloc;

pub mod accesskit;
pub mod compact;
pub mod determinism;
pub mod dirty;
pub mod error;
pub mod events;
pub mod extension;
pub mod hitl;
pub mod id;
pub mod paint;
pub mod reactive;
pub mod registry;
pub mod schedule;
pub mod telemetry;
pub mod transaction;
pub mod tree;

pub use dirty::DirtyFlags;
pub use error::FormaError;
pub use id::NodeId;
pub use paint::{Path, PathCommand};
pub use reactive::{Effect, Memo, Owner, ReactiveContext, ReactiveGraph, Signal};
pub use schedule::{FramePhase, FrameScheduler, PassOutcome, run_layout_passes};
pub use tree::{InsertPos, NodeArena};

pub use accesskit::{AccessibilityTree, AxEntry, AxStates, Role, TreeUpdate};
pub use compact::{
    CompactDiff, CompactEntry, CompactProjector, CompactSnapshot, MAX_COMPACT_NODES,
    MAX_COMPACT_TOKENS, MAX_SELECTED_REFS, Projection, is_anchor, render_compact,
    render_compact_from, render_compact_with, render_diff,
};
pub use determinism::{CheckpointId, VirtualClock};
pub use events::{
    ActionIntent, DispatchReport, EventBus, EventPhase, EventType, InputSource, Key, ListenerId,
    MAX_EVENT_LISTENERS, UiEvent,
};
pub use extension::{
    AccessKitTreeUpdate, AdaptiveEnvironment, AgentToolCall, AgentToolProvider, AgentToolResult,
    AgentToolSpec, AvailableSpace, BackendKind, COARSE_MIN_HIT_DP, COLOR_ROLE_COUNT,
    CapabilityToken, ColorRole, CommandItem, CommandTree, ContrastMode, CustomElement,
    DesignLanguagePack, EnvSignalSink, EnvironmentSignal, ExtensionManifest, FINE_MIN_HIT_DP,
    FOCUS_RING_MIN_CONTRAST, FilePickerRequest, FrameStats, HitlApprovalProof, LuminanceStats,
    MAX_MENU_DEPTH, MAX_PENDING_ACCESSKIT_UPDATES, MotionPhysicsTable, NativeBackdrop,
    OsShellBridge, PaintContext, PayloadValue, PickerFuture, PixelBuffer, PlatformIdioms,
    PluginRegisterContext, PointerPrecision, RecordedSceneFrame, Rect, RenderBackend,
    RenderCapabilities, ResolvedMaterial, ResolvedTokenSet, RiskTier, SCRIM_ALPHA, SceneItem,
    SemanticsBuilder, ServicePlugin, Size, SurfaceRole, WindowChromeSpec, contrast_ratio,
    require_hitl_approval,
};
pub use hitl::{ApprovalRequestId, HitlLedger, MAX_PENDING_APPROVALS};
pub use registry::{ExtensionRegistry, KERNEL_ABI, Version};
pub use telemetry::{
    CacheRate, FRAME_BUCKET_BOUNDS_NS, PHASE_BUCKET_BOUNDS_NS, PhaseHistogram,
    TELEMETRY_BUCKET_COUNT, bucket_for,
};
pub use transaction::{
    MAX_TRANSACTION_RECORDS, TransactionHandle, TransactionLog, TransactionRecord, TxState,
};

/// P1 冲刺最大重入深度(core-engine §4.1;超出即熔断 `ReactiveCycleDetected`)。
pub const MAX_REACTIVE_DEPTH: u32 = 64;

/// 单帧最大重排轮数(core-engine §4.1 P3;超出即 `LayoutThrash`)。
pub const MAX_LAYOUT_PASSES: u32 = 4;

/// 重排收敛迟滞(dp,core-engine §4.1 P3;变更量 ≤ 此值视为稳定)。
pub const LAYOUT_HYSTERESIS_DP: f32 = 4.0;

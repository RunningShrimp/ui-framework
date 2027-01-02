//! FormaUI 运行时总编(ADR-018):合并帧循环总编(`FrameEngine`)与 OS 表面抽象(`Surface`)。
//!
//! 依赖收口:`forma-kernel` + `forma-layout` + `forma-text`,不绑定任何平台 FFI 或前端。
//! - 帧循环:单线程确定性 [`FrameEngine::tick`](P0 输入 → P1 Signal flush → P2 → P3 布局
//!   → P4 → P5 增量场景绘制 → P6 → P7 语义同步)。
//! - 壳层抽象:定义「窗口是什么、事件怎么来」,并提供无头实现 [`HeadlessShell`] 供测试与 CI 使用。

#![forbid(unsafe_code)]

pub mod accesskit_wire;
mod bridge;
pub mod command;
pub mod compute;
mod engine;
mod geometry;
pub mod headless;
pub mod hitl;
pub mod host;
mod input;
pub mod ir;
pub mod ir_schema;
pub mod modifier;
mod motion;
pub mod native;
mod paint;
pub mod platform;
pub mod present;
pub mod reactor;
mod render;
pub mod router;
mod scene;
mod state_store;
pub mod surface;
pub mod telemetry;
mod text_edit;
mod visual;

pub use accesskit_wire::{ACCESSKIT_WIRE_VERSION, MAX_WIRE_AGENT_ACTIONS, encode_tree_update};
pub use bridge::TextBridgeAdapter;
pub use command::{
    CommandContext, CommandHandler, CommandOutcome, CommandRegistry, CommandSpec, PayloadValue,
};
pub use compute::{
    CancellationToken, CommitReport, ComputeBridge, ComputeCapabilityStatus, ComputeEvent,
    ComputePool, JobHandle, JobId, JobStatus, TaskPriority, WaitMode, WebComputeCapabilities,
    WorkerComputePool, WorkerTaskRequest, WorkerTaskResponse, WorkerTransport,
    check_shared_memory_ready,
};
#[cfg(target_arch = "wasm32")]
pub use engine::set_monotonic_clock_ns;
pub use engine::{
    AxAction, EngineInput, ExtendedEngineInput, FocusedTextGeometry, FrameEngine, HostDiagnostics,
    ImeCursorRect, ImeHitTestSnapshot, MemoryWatermark, OverlayEntry, OverlayKind,
    PointerHitTarget, TableCounts, TelemetryClock, TickReport, parse_key_name, query_system_locale,
    register_system_locale_provider, resolve_effective_root_insets,
};
pub use forma_design::{
    BoxShadowSpec, ControlSkinSpec, FocusKind, FocusRingSpec, MotionPhysicsTable, Platform,
    SafeAreaInsets, SpringSpec, Springs, Theme, ThemeAppearance, ThemeProvider,
};
pub use forma_kernel::{FoldPosture, FoldState, RenderBackend};
pub use forma_layout::{LeafSpan, LeafTextDirection, LengthPercentageAuto, Point, Position, Size};
pub use forma_text::{CaretAffinity, GlyphRenderConfig};
pub use headless::HeadlessShell;
pub use hitl::{
    ApprovalRequestId, HitlApprovalProof, HitlLedger, MAX_OUTSTANDING_APPROVALS,
    MAX_PENDING_APPROVALS,
};
pub use host::{
    HostLoopConfig, HostTickReport, MonotonicClock, SystemMonotonicClock, UnifiedHostLoop,
};
pub use input::{
    DOUBLE_TAP_WINDOW_NS, DRAG_THRESHOLD_COARSE_DP, DRAG_THRESHOLD_FINE_DP, EDGE_SWIPE_ZONE_DP,
    Edge, Gesture, GestureA11yFallback, GestureArena, GestureAxis, GestureBinding,
    GestureCombinator, GestureOutcome, GesturePhase, LONG_PRESS_DURATION_NS,
};
pub use ir::{
    DragCommand, FuicReloadReport, ModifierMode, OverlayCommand, UiCommand, UiCommandExecutor,
    UiEvent, decode_batch, decode_events, encode_batch, encode_events,
};
pub use ir_schema::{
    CommandNodeId, GRID_AUTO_FLOW_DISCRIMINANTS, GridAutoFlowMode, GridSpec, GridTrack,
    LAYOUT_ALIGN_DISCRIMINANTS, LAYOUT_DIRECTION_DISCRIMINANTS, LAYOUT_JUSTIFY_DISCRIMINANTS,
    LayoutAlign, LayoutDirection, LayoutJustify, MAX_GRID_TRACKS, decode_grid_auto_flow,
    decode_layout_align, decode_layout_direction, decode_layout_justify, encode_grid_auto_flow,
    encode_layout_align, encode_layout_direction, encode_layout_justify,
};
pub use modifier::{
    BorderSpec, CallbackEvent, CallbackId, ColorSpec, EnvOverride, FoldedNode, Insets, Modifier,
    ModifierOp, PaintLayer, RadiusSpec, SizeSpec, fold_modifiers,
};
pub use motion::{
    DEFAULT_PHYSICS, ScrollInertia, SpringSolver, SpringState, SpringTier, TransitionRuntime,
    TransitionSpec,
};
pub use paint::{CustomPaint, CustomPaintFn};
pub use platform::{
    BaseWindowTable, ImeEvent, MAX_WINDOWS_PIPE_PATH_LEN, Modifiers, PlatformCapabilities,
    PlatformEvent, PointerKind, WINDOWS_PIPE_PREFIX, WindowEntry, WindowEvent, capability_denied,
    validate_windows_pipe_name,
};
pub use present::{
    MemoryTarget, PresentDecision, PresentFrame, PresentOutcome, PresentPlanner, PresentReport,
    PresentStats, PresentTarget, ScrimDecision, decide_scrim,
};
pub use reactor::{
    AsyncSignal, CoalesceStats, CondvarWaiter, EventCoalescer, LoopPhase, Reactor, ReactorConfig,
    ReactorTickStats, ReactorWaiter, ReactorWaker, TimerHeap, TimerId, VirtualWaiter, WakeReason,
};
pub use render::NullBackend;
pub use router::{
    GuardDecision, MAX_ROUTE_DEPTH, MAX_ROUTE_REDIRECTS, MAX_ROUTE_STACK_DEPTH, MAX_ROUTER_PARAMS,
    NavigationOutcome, RouteContext, RouteDefinition, RouteGuard, RouteMatch, Router,
    join_route_pattern, normalize_route,
};
pub use state_store::NodeStateStore;
pub use surface::{ShellEvent, Surface, WindowId, WindowSpec, apply_event};
pub use telemetry::ProfilerSnapshot;
pub use text_edit::MAX_EDIT_HISTORY;
pub use visual::NodeTokenInfo;

/// 壳层表面 ABI 版本(事件/窗口规格变更须递增并同步规范)。
pub const SHELL_ABI_VERSION: u32 = 1;

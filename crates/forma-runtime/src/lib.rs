//! FormaUI 运行时总编(ADR-018):合并帧循环总编(`FrameEngine`)与 OS 表面抽象(`Surface` / `ShellRuntime`)。
//!
//! 依赖收口:`forma-kernel` + `forma-layout` + `forma-text`,不绑定任何平台 FFI 或前端。
//! - 帧循环:单线程确定性 [`FrameEngine::tick`](P0 输入 → P1 Signal flush → P2 → P3 布局
//!   → P4 → P5 增量场景绘制 → P6 → P7 语义同步)。
//! - 壳层抽象:定义「窗口是什么、事件怎么来」,并提供无头实现 [`HeadlessShell`] 供测试与 CI 使用。

#![forbid(unsafe_code)]

pub mod accesskit_decode;
pub mod attach;
mod bridge;
pub mod compute;
mod engine;
mod geometry;
pub mod headless;
pub mod host;
mod input;
pub mod ir;
pub mod ir_schema;
pub mod ir_v2;
pub mod modifier;
mod motion;
pub mod native;
mod paint;
pub mod platform;
pub mod present;
pub mod reactor;
mod render;
pub mod resource;
pub mod runtime;
mod scene;
mod state_store;
pub mod surface;
pub mod telemetry;
mod text_edit;
mod visual;

pub use accesskit_decode::{
    AccessKitDecoder, DecodedNodeV2, DecodedTreeUpdate, DecodedTreeUpdateV2, DecodedUpdate,
    decode_tree_update_v1, decode_tree_update_v2, decode_tree_update_v3, merge_ax_update,
};
pub use attach::{AttachHost, SignalSnapshot};
pub use bridge::TextBridgeAdapter;
pub use compute::{
    CancellationToken, CommitReport, ComputeBridge, ComputeEvent, ComputePool, JobHandle, JobId,
    TaskPriority,
};
pub use engine::{
    EngineInput, FrameEngine, MemoryWatermark, OverlayEntry, OverlayKind, TableCounts,
    TelemetryClock, TickReport,
};
pub use forma_kernel::{RenderBackend, SpringSpec};
pub use forma_text::{
    DiagnosticRange, DiagnosticSeverity, HighlightLang, IncrementalHighlighter, LexerState,
    SyntaxTheme, TokenKind, TokenSpan, TokenStyle, find_matching_bracket,
    find_matching_bracket_for_lang,
};
pub use headless::HeadlessShell;
pub use host::{BridgeHandle, ComputeDrainHook, HostLoopConfig, HostTickReport, UnifiedHostLoop};
pub use input::{
    DOUBLE_TAP_WINDOW_NS, DRAG_THRESHOLD_COARSE_DP, DRAG_THRESHOLD_FINE_DP, EDGE_SWIPE_ZONE_DP,
    Edge, Gesture, GestureA11yFallback, GestureArena, GestureAxis, GestureBinding,
    GestureCombinator, GestureOutcome, GesturePhase, LONG_PRESS_DURATION_NS,
};
pub use ir::{
    ActionId, ColorSpec, NodeKind, NodePropPatch, UiCommand, UiCommandExecutor, decode_batch,
    encode_batch,
};
pub use ir_schema::{
    CommandNodeId, LAYOUT_ALIGN_DISCRIMINANTS, LAYOUT_DIRECTION_DISCRIMINANTS,
    LAYOUT_JUSTIFY_DISCRIMINANTS, LayoutAlign, LayoutDirection, LayoutJustify, decode_layout_align,
    decode_layout_direction, decode_layout_justify, encode_layout_align, encode_layout_direction,
    encode_layout_justify,
};
pub use ir_v2::{
    DragCommand, ModifierMode, OverlayCommand, UiCommandExecutorV2, UiCommandV2, UiEventV2,
    decode_batch_v2, decode_events_v2, encode_batch_v2, encode_events_v2,
};
pub use modifier::{
    BorderSpec, CallbackEvent, CallbackId, ColorSpecV2, EnvOverride, FoldedNode, Insets, Modifier,
    ModifierOp, PaintLayer, RadiusSpec, SizeSpec, ViewModifier, fold_modifiers,
};
pub use motion::{
    DEFAULT_PHYSICS, LayoutTransition, MotionProperty, PresenceTransition, ScrollInertia,
    SharedElementKey, SpringSolver, SpringState, SpringTier, TransitionRuntime, TransitionSpec,
};
pub use paint::{CustomPaint, CustomPaintFn};
#[allow(deprecated)]
pub use platform::{
    AppHandler, AppRunner, BaseWindowTable, ImeEvent, Modifiers, OpaqueBufferHandle,
    OpaqueInputQueueHandle, OpaqueLayerHandle, OpaqueWindowHandle, PlatformCapabilities,
    PlatformEvent, PointerKind, WindowEntry, WindowEvent, capability_denied,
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
pub use resource::{AsyncBoundarySpec, OptimisticRollback, Resource, ResourceState, RetryPolicy};
#[allow(deprecated)]
pub use runtime::{PumpReport, ShellRuntime};
pub use state_store::NodeStateStore;
pub use surface::{ShellEvent, Surface, WindowId, WindowSpec, apply_event};
pub use text_edit::MAX_EDIT_HISTORY;
pub use visual::NodeTokenInfo;

/// 壳层表面 ABI 版本(事件/窗口规格变更须递增并同步规范)。
pub const SHELL_ABI_VERSION: u32 = 1;

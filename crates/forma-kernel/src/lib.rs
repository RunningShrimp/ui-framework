//! FormaUI 微内核(Phase 0 / M1,M2 前置基建起步)。
//!
//! 十五模块:保留节点树([`tree`])、Push-Pull 反应式图([`reactive`])、
//! 帧调度状态机([`schedule`])、脏标记位掩码([`dirty`])、代际句柄([`id`])、
//! 错误分类([`error`])、扩展契约([`extension`])、确定性基元([`determinism`])、
//! 事件总线三段派发与审批盾([`events`])、无障碍语义树([`accesskit`])、
//! 矢量路径基元([`paint`])、命令标识与快捷键句柄([`command`])、
//! 环境作用域([`env`])、节点侧表([`table`])与纯 `core` 对比度数学([`math`])。
//!
//! 约束:零外部依赖(仅 `core` + `alloc`;`std` 特性只用于 panic 隔离,
//! 见 core-engine §6);`unsafe_code = deny`;错误统一 [`FormaError`]。
//! 常量是护栏不是配置,改动必须先改 `docs/architecture/` 并走 ADR。

#![cfg_attr(not(feature = "std"), no_std)]
#![deny(unsafe_code)]

extern crate alloc;

pub mod accesskit;
pub mod color;
pub mod command;
pub mod determinism;
pub mod dirty;
pub mod env;
pub mod error;
pub mod events;
pub mod extension;
pub mod id;
pub mod math;
pub mod paint;
pub mod reactive;
pub mod schedule;
pub mod table;
pub mod tree;

pub use color::{ColorSpace, WideColor};
pub use command::{CommandId, KeyChord};
pub use dirty::DirtyFlags;
pub use env::{Density, ENV_DENSITY, EnvKey, EnvKeyId, EnvironmentScope};
pub use error::FormaError;
pub use id::NodeId;
pub use paint::{Path, PathCommand};
pub use reactive::{Effect, Memo, Owner, ReactiveContext, ReactiveGraph, Signal};
pub use schedule::{FramePhase, FrameScheduler, PassOutcome, run_layout_passes};
pub use table::{NodeStateKey, NodeTable};
pub use tree::{InsertPos, NodeArena};

pub use accesskit::{
    AccessibilityTree, AxAgentAction, AxEntry, AxRelation, AxStates, LiveRegion, Role, TreeUpdate,
    is_anchor,
};
pub use determinism::{CheckpointId, VirtualClock};
pub use events::{
    ActionIntent, CursorIcon, DispatchReport, EventBus, EventPhase, EventType, InputSource, Key,
    ListenerId, MAX_EVENT_LISTENERS, Modifiers, MouseButton, PointerKind, PointerSample,
    ScrollDelta, ScrollPhase, UiEvent,
};
pub use extension::{
    AccessKitTreeUpdate, AdaptiveEnvironment, Affine2D, BackdropKind, BackendKind,
    COARSE_MIN_HIT_DP, COLOR_ROLE_COUNT, ChromeHitZone, ClipboardPayload, ColorRole, ColorScheme,
    CommandItem, CommandTree, ContrastMode, DragDropEvent, EnvSignalSink, EnvironmentSignal,
    ExternalTextureCounters, ExternalTextureProbe, FINE_MIN_HIT_DP, FOCUS_RING_MIN_CONTRAST,
    FileDialogRequest, FilePickerRequest, FoldPosture, FoldState, FrameStats, GlyphRunData,
    HybridSurfaceHost, ImageBuffer, ImageFit, KeyModifiers, LuminanceStats, MAX_CLIPBOARD_BYTES,
    MAX_CLIPBOARD_FILE_URIS, MAX_CLIPBOARD_HTML_WIRE_BYTES, MAX_CLIPBOARD_IMAGE_BYTES,
    MAX_CLIPBOARD_IMAGE_DIM, MAX_CLIPBOARD_IMAGE_WIRE_BYTES, MAX_CLIPBOARD_URI_BYTES,
    MAX_MENU_DEPTH, MAX_OCCLUDING_RECTS, MAX_PENDING_ACCESSKIT_UPDATES, MAX_TOUCH_POINTS,
    NativeBackdrop, NativeViewArena, NativeViewHitResult, NativeViewId, NativeViewSlot,
    OsShellBridge, Paint, PickerFuture, PixelBuffer, PointerButton, PointerPrecision,
    PositionedGlyph, RecordedSceneFrame, Rect, RenderBackend, RenderCapabilities, ResizeEdge,
    ResolvedMaterial, ResolvedTokenSet, RiskTier, RoundedClip, SCRIM_ALPHA, SceneItem, Size,
    Stroke, SurfaceRole, TouchBatch, TouchPoint, WindowChromeSpec, contrast_ratio,
    hit_test_native_views, is_point_in_rounded_rect, rect_contains_point, resolve_chrome_hit_zone,
    validate_clipboard_payload, validate_clipboard_text, validate_native_view_slot,
};

/// P1 冲刺最大重入深度(core-engine §4.1;超出即熔断 `ReactiveCycleDetected`)。
pub const MAX_REACTIVE_DEPTH: u32 = 64;

/// 单帧最大重排轮数(core-engine §4.1 P3;超出即 `LayoutThrash`)。
pub const MAX_LAYOUT_PASSES: u32 = 4;

/// 重排收敛迟滞(dp,core-engine §4.1 P3;变更量 ≤ 此值视为稳定)。
pub const LAYOUT_HYSTERESIS_DP: f32 = 4.0;

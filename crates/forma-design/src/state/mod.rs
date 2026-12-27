//! 交互原语的无头行为状态机(platform-dlp §3.2; ADR-021 Tier 1)。
//!
//! 状态机不触碰渲染与布局,只把输入事件转换为可观察状态变化与 AX 状态位;
//! 零外部依赖(`forma-kernel` 仅),跨 Rust / Forma-TS / UniFFI 共享同一份契约。
//!
//! 模块划分:
//! - [`core`][]: 既有 8 个核心交互原语状态机与选择标记色规则;
//! - [`collections`][]: `PaginationState`、`VirtualWindowState`、`DragDropState`;
//! - [`inputs`][]: `DateRangeState`、`NumberInputState`、`RangeSliderState`、`ComboboxState`;
//! - [`overlays`][]: `MenuState`、`ToastQueueState`。

pub mod collections;
pub mod core;
pub mod form;
pub mod inputs;
pub mod overlays;
pub mod router;

pub use collections::{
    DragDropState, PaginationState, VirtualAnchor, VirtualWindow, VirtualWindowState,
};
pub use core::{
    ActionPhase, ActionTriggerState, OverlayState, SELECTION_MARKER_PX, SegmentedSelectionState,
    SelectionControlState, SliderState, StateChange, TabsState, TextFieldState,
    TransientFeedbackState, selection_label_rgba, selection_marker_rgba,
};
pub use form::{FieldState, FieldValidation, FormState};
pub use inputs::{ComboboxState, DateRangeState, NumberInputState, RangeSliderState};
pub use overlays::{MenuState, ToastEntry, ToastQueueState};
pub use router::{RouteEntry, RouterState};

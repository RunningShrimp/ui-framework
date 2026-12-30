//! 交互原语的无头行为状态机(platform-dlp §3.2; ADR-021 Tier 1)。
//!
//! 状态机不触碰渲染与布局,只把输入事件转换为可观察状态变化与 AX 状态位;
//! 零外部依赖(`forma-kernel` 仅),跨 Rust / Forma-TS / UniFFI 共享同一份契约。
//!
//! 模块划分:
//! - [`core`][]: 核心交互原语状态机(`SliderState`、`TabsState`、`OverlayState`)与选择标记色规则;
//! - [`collections`][]: `PaginationState`、`VirtualWindowState`、`DragDropState`;
//! - [`inputs`][]: `DateRangeState`、`NumberInputState`、`RangeSliderState`、`ComboboxState`;
//! - [`overlays`][]: `MenuState`、`ToastQueueState`。

pub mod collections;
pub mod core;
pub mod form;
pub mod inputs;
pub mod overlays;

pub use collections::{
    DragDropState, FenwickHeights, PaginationState, RecycledSlot, VirtualAnchor, VirtualWindow,
    VirtualWindowState, clamp_sticky_header_y,
};
pub use core::{
    OverlayState, SELECTION_MARKER_PX, SliderState, StateChange, TabsState, selection_label_rgba,
};
pub use form::{FieldState, FieldValidation, FormState};
pub use inputs::{ComboboxState, DateRangeState, NumberInputState, RangeSliderState};
pub use overlays::{MenuState, ToastEntry, ToastQueueState};

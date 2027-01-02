//! forma-layout — Phase 1 L-M1:零拷贝布局适配器(core-engine §4.4 + 总纲 L77)。
//!
//! 为内核保留树(`forma_kernel::NodeArena`)直接实现 Taffy 树 Trait,
//! 布局结果原地写回 [`LayoutCacheTable`],全程零中间树拷贝。
//!
//! 模块:
//! - [`world`]:适配器本体 + `run_layout` 入口 + `StyleTable`;
//! - [`cache`]:布局缓存表(未取整/取整双份 + 测量缓存);
//! - [`leaf`]:调度层注入的叶子文本测量桥 Trait。
//!
//! 设计文档:`docs/design/PHASE-1-LAYOUT-M1-DETAILED-DESIGN.md`。
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod cache;
pub mod leaf;
pub mod world;

pub use cache::LayoutCacheTable;
pub use leaf::{
    LeafFontFamily, LeafSpan, LeafText, LeafTextAlign, LeafTextBridge, LeafTextDirection,
    LeafTextOverflow,
};
pub use world::{
    LayoutDirection, StyleTable, add_root_inset_padding, run_layout, run_layout_with_direction,
    run_layout_with_text, run_layout_with_text_dpr, run_layout_with_text_dpr_dir,
    run_layout_with_text_dpr_dir_overrides,
};
// re-export 视口尺寸与网格布局类型:运行时层(forma-runtime)不直依 taffy,经本 crate 取类型。
pub use taffy::style_helpers::{
    FromFr, FromLength, FromPercent, TaffyAuto, TaffyMaxContent, TaffyMinContent,
};
pub use taffy::{
    AlignItems, Dimension, Display, FlexDirection, FlexWrap, GridAutoFlow, GridTemplateComponent,
    JustifyContent, Layout, LengthPercentage, LengthPercentageAuto, Overflow, Point, Position,
    Rect, Size, Style, TrackSizingFunction,
};

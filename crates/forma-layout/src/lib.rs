//! forma-layout — Phase 1 L-M1:零拷贝布局适配器(core-engine §4.4 + 总纲 L77)。
//!
//! 为内核保留树(`forma_kernel::NodeArena`)直接实现 Taffy 树 Trait,
//! 布局结果原地写回 [`LayoutCacheTable`],全程零中间树拷贝。
//!
//! 模块:
//! - [`world`]:适配器本体 + `run_layout` 入口 + `StyleTable`;
//! - [`cache`]:布局缓存表(未取整/取整双份 + 测量缓存);
//! - [`clamp`]:ContentClamp 一等布局参数(EI-03)。
//!
//! 设计文档:`docs/design/PHASE-1-LAYOUT-M1-DETAILED-DESIGN.md`。
#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod cache;
pub mod clamp;
pub mod custom;
pub mod leaf;
pub mod world;

pub use cache::LayoutCacheTable;
pub use clamp::{ContentClamp, content_clamp};
pub use custom::{ChildPlacement, CustomLayout, sanitize_size};
pub use leaf::{LeafSpan, LeafText, LeafTextBridge};
pub use world::{StyleTable, run_layout, run_layout_with_text};
// re-export 视口尺寸类型:总编层(forma-engine)不直依 taffy,经本 crate 取类型。
pub use taffy::{
    AlignItems, Dimension, Display, FlexDirection, FlexWrap, JustifyContent, Layout,
    LengthPercentage, LengthPercentageAuto, Overflow, Point, Position, Rect, Size, Style,
};

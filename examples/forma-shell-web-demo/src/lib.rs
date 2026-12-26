//! FormaUI Web Workbench v2 宿主(`wasm32`)。
//!
//! 链路:`WebSurface`(指针/键盘/隐藏 `<input>` IME + DOM ARIA 语义镜像)→
//! `forma_workbench::WorkbenchApp`(1120×700 三栏 IDE 壳层 + 隔离预览视口)→
//! `CanvasTarget`(1120×700 逻辑缓冲 → 2× DPR 画布呈现) + 双向 URL hash 同步。
//!
//! 只在本目标编译 wasm 门面;宿主构建为惰性库(不引入平台栈)。

#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
pub use web::{
    debug_action_center, debug_ax_count, debug_hash, debug_present_stats, debug_queued,
    debug_search_query, debug_set_search_query, debug_stats, start, tick,
};

/// 视口逻辑宽(dp;桌面三栏 Workbench 布局)。
pub const VIEWPORT_WIDTH: u32 = 1120;

/// 视口逻辑高(dp;桌面三栏 Workbench 布局)。
pub const VIEWPORT_HEIGHT: u32 = 700;

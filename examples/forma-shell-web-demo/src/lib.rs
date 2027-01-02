//! FormaUI Web Workbench v2 宿主(`wasm32`)。
//!
//! 链路:`WebSurface`(指针/键盘/隐藏 `<input>` IME + DOM ARIA 语义镜像)→
//! `forma_workbench::WorkbenchApp`(1120×700 逻辑 dp 三栏 IDE 壳层 + 原生 DPR 光栅化)→
//! `WebGpuCanvasTarget`(`WebGPU` → `WebGL2` → 原生 DPR `Canvas2d` 协商呈现) + 双向 URL hash 同步。
//!
//! 只在本目标编译 wasm 门面;宿主构建为惰性库(不引入平台栈)。

#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

#[cfg(all(target_arch = "wasm32", feature = "workbench"))]
mod web;

#[cfg(all(target_arch = "wasm32", feature = "workbench"))]
pub use web::{
    debug_action_center, debug_ax_count, debug_hash, debug_present_stats,
    debug_probe_scene_effects, debug_queued, debug_search_query, debug_set_search_query,
    debug_stats, debug_text_input_center, debug_worker_smoke, debug_worker_status,
    negotiate_backend, register_font_bytes, start, tick,
};

#[cfg(target_arch = "wasm32")]
pub use forma_platform::web::worker::{forma_worker_buf_ptr, forma_worker_dispatch};

/// 视口逻辑宽(dp;桌面三栏 Workbench 布局)。
pub const VIEWPORT_WIDTH: u32 = 1120;

/// 视口逻辑高(dp;桌面三栏 Workbench 布局)。
pub const VIEWPORT_HEIGHT: u32 = 700;

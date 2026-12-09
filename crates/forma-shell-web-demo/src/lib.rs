//! FormaUI Web 端到端 demo(wasm32)。
//!
//! 链路:`WebSurface`(浏览器事件 → [`forma_engine::EngineInput`])→ 引擎
//! P0..P7 帧循环 → `CpuBackend` 光栅 → `CanvasTarget`(putImageData)。
//!
//! 只在本目标编译 wasm 门面;宿主构建为惰性库(不引入平台栈)。
//! 构建与打包见 crate 内 `README.md`,页面入口 `index.html`。

#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

#[cfg(target_arch = "wasm32")]
mod web;

#[cfg(target_arch = "wasm32")]
pub use web::{start, tick};

/// 视口逻辑宽(px)。
pub const VIEWPORT_WIDTH: u32 = 480;

/// 视口逻辑高(px)。
pub const VIEWPORT_HEIGHT: u32 = 320;

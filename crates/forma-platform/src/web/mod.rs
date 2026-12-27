//! FormaUI 壳层 · Web 平台适配(L1)。
//!
//! 本 crate 是 [`forma_runtime::PresentTarget`] 的**唯一 Web 实现**:把引擎光栅化产出的
//! RGBA8 帧提交到 `<canvas>` 的 2D 上下文(规范锚点:core-engine §4.1 P6、§5.2 着色回读;
//! 总纲 L213-216)。
//!
//! 边界纪律:
//! - 只做「像素 → 画布」的拷贝,不布局、不缩放(缩放属 DLP/自适应层)。
//! - 平台栈(wasm-bindgen/web-sys)只在 `wasm32` 目标编译;宿主构建保持零平台依赖。
//! - 纯尺寸逻辑(`layout` 模块)与平台无关,宿主侧也可测试。
#![deny(missing_docs)]
#![deny(unsafe_code)]

pub mod aria_mirror;
pub mod backdrop;
pub mod env_signals;
pub mod fuic_host;
pub mod layout;
pub mod mapping;

#[cfg(target_arch = "wasm32")]
pub mod canvas;

#[cfg(target_arch = "wasm32")]
pub mod web_surface;

#[cfg(target_arch = "wasm32")]
pub use canvas::CanvasTarget;

#[cfg(target_arch = "wasm32")]
pub use fuic_host::{drain_events_v2, init_fuic_web_host, submit_fuic_v2, tick_fuic_web_host};

#[cfg(target_arch = "wasm32")]
pub use web_surface::WebSurface;

pub use aria_mirror::{AriaMirrorNode, build_aria_mirror, role_to_aria};
pub use fuic_host::FuicWebHost;
pub use layout::backing_size;

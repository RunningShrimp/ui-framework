//! 跨平台原生后端共享的零 `unsafe` 辅助模块。
//!
//! 收口 5 个非 macOS/Web 原生壳层的重复样板:
//! - [`accesskit_decode`]:共享 AccessKit v3 增量线格式解码器;
//! - [`stub`]:非目标平台空壳 `Surface` + `PresentTarget` 宏;
//! - [`blit`]:经过溢出与 `isize::MAX` 边界校验的像素跨距/脏区/格式转换工具;
//! - [`surface_core`]:基于 [`forma_runtime::BaseWindowTable`] 的窗口与事件队列簿记。

pub(crate) mod accesskit_decode;
pub(crate) mod blit;
pub(crate) mod stub;
pub(crate) mod surface_core;

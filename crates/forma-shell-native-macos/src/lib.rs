//! FormaUI macOS(Cocoa)平台后端(ADR-008)。
//!
//! 分层:
//! - [`bridge`]:内核 `OsShellBridge` 的 macOS 实现意图队列(E-M12j);
//! - [`ffi`]:AppKit 绑定的全部 `unsafe`(本 crate 是 workspace 内唯一允许破例处);
//! - [`surface`]:安全逻辑——`Surface` 事件泵、`PresentTarget` 帧提交、NSEvent 翻译。
//!
//! 用法(示例见 `examples/window.rs`):
//! `MacSurface::new(mtm)` → `ShellRuntime::new(surface)` → `open/attach` →
//! 每帧 `pump` → `tick_with_inputs` → `present_in_shell`。

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

#[cfg(target_os = "macos")]
mod bridge;
#[cfg(target_os = "macos")]
mod ffi;
#[cfg(target_os = "macos")]
mod surface;

#[cfg(target_os = "macos")]
pub use bridge::MacShellBridge;
#[cfg(target_os = "macos")]
pub use surface::{MacSurface, POLL_INTERVAL};

/// 主线程标记(M7:窗口宿主示例经本 crate 取用,不新增 objc2 依赖面)。
#[cfg(target_os = "macos")]
pub use objc2::MainThreadMarker;

/// 本平台后端是否在当前目标可用(非 macOS 目标编译为空壳,保证 workspace 跨平台构建)。
pub const PLATFORM_SUPPORTED: bool = cfg!(target_os = "macos");

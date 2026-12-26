//! FormaUI 统一跨平台壳层后端(ADR-018):纯 `rlib` 聚合 macOS、Win32、Linux(GTK4)、
//! iOS、Android、HarmonyOS 与 Web(Canvas2D)七端实现。
//!
//! 安全边界(ADR-018 §5):
//! - 全 crate 默认 `unsafe_code = "deny"`;
//! - 仅各原生平台子模块的 `ffi.rs` 允许 `#![allow(unsafe_code)]`;
//! - `web` 子模块零 `unsafe`;
//! - 非目标平台编译为签名一致、能力恒返回 `CapabilityDenied` 的空壳,纯 Rust 逻辑全平台可测。

/// Android NDK 平台后端。
pub mod android;
/// HarmonyOS NativeWindow 平台后端。
pub mod harmonyos;
/// iOS CoreVideo/CoreFoundation 平台后端。
pub mod ios;
/// Linux GTK4 桌面平台后端。
pub mod linux;
/// macOS Cocoa/AppKit 平台后端。
pub mod macos;
/// Web Canvas2D 平台后端(零 `unsafe`)。
pub mod web;
/// Windows Win32 平台后端。
pub mod win32;

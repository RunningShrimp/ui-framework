//! FormaUI Android NativeActivity E2E 宿主包装 crate(`cdylib`,ADR-018)。
//!
//! 非 Android 目标编译为空壳,保证 workspace 在 macOS/Linux 宿主上可通过
//! `cargo check --workspace`;Android 目标由 `build.rs` 链入 NDK
//! `android_native_app_glue` 并导出 `ANativeActivity_onCreate`/`android_main`。

#![allow(unsafe_code)] // ADR-008/ADR-018:Android NativeActivity 入口包装

#[cfg(target_os = "android")]
mod host;

/// 标记当前编译目标是否为真实 Android E2E 宿主。
pub const E2E_HOST_ENABLED: bool = cfg!(target_os = "android");

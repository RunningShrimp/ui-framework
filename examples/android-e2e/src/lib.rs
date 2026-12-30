//! FormaUI Android `SurfaceView`/`Choreographer` E2E 宿主包装 crate(`cdylib`,ADR-018)。
//!
//! 非 Android 目标编译为空壳,保证 workspace 在 macOS/Linux 宿主上可通过
//! `cargo check --workspace`;Android 目标由 `src/host.rs` 导出 JNI 入口供
//! `com.formaui.e2e.FormaSurfaceView` 驱动。

#![allow(unsafe_code)] // ADR-008/ADR-018:Android JNI 入口包装

#[cfg(target_os = "android")]
mod host;

/// 标记当前编译目标是否为真实 Android E2E 宿主。
pub const E2E_HOST_ENABLED: bool = cfg!(target_os = "android");

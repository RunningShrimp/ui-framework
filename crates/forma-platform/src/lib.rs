//! FormaUI 统一跨平台壳层后端(ADR-018):纯 `rlib` 聚合 macOS、Win32、Linux(GTK4)、
//! iOS、Android、HarmonyOS 与 Web(Canvas2D)七端实现。
//!
//! 安全边界(ADR-018 §5):
//! - 全 crate 默认 `unsafe_code = "deny"`;
//! - 仅各原生平台子模块的 `ffi.rs` 允许 `#![allow(unsafe_code)]`;
//! - `web` 子模块零 `unsafe`;
//! - 非目标平台编译为签名一致、能力恒返回 `CapabilityDenied` 的空壳,纯 Rust 逻辑全平台可测。

use std::num::NonZeroUsize;

/// 安全的非空不透明原生窗口句柄(禁止在 crate 外由安全代码伪造地址)。
///
/// 外部仅能通过目标平台提供的 `unsafe fn window_handle_from_raw(ptr)` 构造。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueWindowHandle(NonZeroUsize);

impl OpaqueWindowHandle {
    #[cfg_attr(
        not(any(
            target_os = "android",
            all(target_os = "linux", target_env = "ohos"),
            all(
                target_os = "linux",
                any(feature = "gtk", feature = "gtk-ffi", feature = "fbdev")
            ),
            test
        )),
        allow(dead_code)
    )]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生层句柄(如 `CALayer`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueLayerHandle(NonZeroUsize);

impl OpaqueLayerHandle {
    #[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生输入队列句柄(如 `AInputQueue`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueInputQueueHandle(NonZeroUsize);

impl OpaqueInputQueueHandle {
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// 安全的非空不透明原生帧缓冲句柄(如 `CVPixelBuffer`,禁止外部安全代码伪造地址)。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OpaqueBufferHandle(NonZeroUsize);

impl OpaqueBufferHandle {
    #[cfg_attr(not(any(target_os = "ios", test)), allow(dead_code))]
    pub(crate) const fn from_raw_addr(addr: usize) -> Option<Self> {
        match NonZeroUsize::new(addr) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// 获取底层非零地址(仅供平台 `ffi.rs` 还原原生指针)。
    #[must_use]
    pub const fn addr(self) -> usize {
        self.0.get()
    }
}

/// Android NDK 平台后端。
pub mod android;
/// 跨平台后端共享的零 `unsafe` 辅助模块(空壳宏、像素拷贝与窗口表核心)。
pub(crate) mod common;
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn opaque_handles_reject_zero_address() {
        assert!(OpaqueWindowHandle::from_raw_addr(0).is_none());
        assert!(OpaqueLayerHandle::from_raw_addr(0).is_none());
        assert!(OpaqueInputQueueHandle::from_raw_addr(0).is_none());
        assert!(OpaqueBufferHandle::from_raw_addr(0).is_none());
        assert_eq!(
            OpaqueWindowHandle::from_raw_addr(0x1000).unwrap().addr(),
            0x1000
        );
    }
}

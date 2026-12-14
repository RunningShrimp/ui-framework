//! iOS CoreVideo 绑定(M7.7 §3;ADR-008 受控 `unsafe` 集中处)。
//!
//! 刻意不引入 `objc2`/`objc2-*` crate:CPU 呈现路径只需 CoreVideo 的纯 C 符号
//! (`CVPixelBuffer*`,签名稳定),与 `native-macos/ffi.rs`、`native-android/ffi.rs`
//! 同范式。符号由 iOS 工具链(CoreVideo.framework)在目标平台提供;
//! `cargo check --target aarch64-apple-ios` 只做类型检查(不链接)。
//! UIKit/ObjC 入口(UIWindow/CALayer 编排)留在宿主 Swift 层,不在本 crate。

#![allow(dead_code)] // 呈现路径按平台逐步接入,保留完整符号面

use std::ffi::{c_int, c_void};

/// 不透明句柄:`CVPixelBuffer`。
pub type CVPixelBuffer = c_void;
/// 不透明句柄:`CFAllocatorRef`(传 null 即默认分配器)。
pub type CFAllocator = c_void;
/// 不透明句柄:`CFDictionaryRef`(传 null 即无属性)。
pub type CFDictionary = c_void;

/// `CVReturn` 的成功值 `kCVReturnSuccess`。
pub const K_CVRETURN_SUCCESS: c_int = 0;
/// `kCVPixelBufferLock_None`。
pub const K_CVPIXELBUFFER_LOCK_NONE: u32 = 0;
/// `kCVPixelFormatType_32BGRA`(FourCC `'BGRA'` = `0x4247_5241`)。
pub const K_CVPIXEL_FORMAT_32BGRA: u32 = 0x4247_5241;

unsafe extern "C" {
    /// `CVReturn CVPixelBufferCreate(allocator, width, height, pixelFormat,
    /// properties, out)`。`size_t` 参数按 ABI 等价取 `usize`(LP64)。
    pub fn CVPixelBufferCreate(
        allocator: *const CFAllocator,
        width: usize,
        height: usize,
        pixel_format: u32,
        properties: *const CFDictionary,
        out: *mut *mut CVPixelBuffer,
    ) -> c_int;

    /// `CVReturn CVPixelBufferLockBaseAddress(pixelBuffer, lockFlags)`。
    pub fn CVPixelBufferLockBaseAddress(buffer: *mut CVPixelBuffer, lock_flags: u32) -> c_int;

    /// `void *CVPixelBufferGetBaseAddress(pixelBuffer)`。
    pub fn CVPixelBufferGetBaseAddress(buffer: *mut CVPixelBuffer) -> *mut c_void;

    /// `size_t CVPixelBufferGetBytesPerRow(pixelBuffer)`。
    pub fn CVPixelBufferGetBytesPerRow(buffer: *mut CVPixelBuffer) -> usize;

    /// `CVReturn CVPixelBufferUnlockBaseAddress(pixelBuffer, unlockFlags)`。
    pub fn CVPixelBufferUnlockBaseAddress(buffer: *mut CVPixelBuffer, unlock_flags: u32) -> c_int;
}

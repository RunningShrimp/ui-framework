//! iOS CoreVideo / CoreFoundation 绑定(M7.7 §3;ADR-008/018 受控 `unsafe` 集中处)。
//!
//! 刻意不引入 `objc2`/`objc2-*` crate:CPU 呈现路径只需 CoreVideo 与 CoreFoundation
//! 纯 C 符号。创建 `CVPixelBuffer` 时传递 `kCVPixelBufferIOSurfacePropertiesKey`
//! 字典以启用 IOSurface 后备,并在尺寸变更及 `Drop` 时成对调用 `CVPixelBufferRelease`。
#![allow(unsafe_code)]
#![allow(dead_code)]

use std::ffi::{c_int, c_void};
use std::ptr;

use forma_kernel::FormaError;

use crate::{OpaqueBufferHandle, OpaqueLayerHandle};

/// 不透明句柄:`CVPixelBuffer`。
pub type CVPixelBuffer = c_void;
/// 不透明句柄:`CFAllocatorRef`。
pub type CFAllocator = c_void;
/// 不透明句柄:`CFDictionaryRef`。
pub type CFDictionary = c_void;
/// 不透明句柄:`CFStringRef`。
pub type CFString = c_void;

/// `CVReturn` 成功码 `kCVReturnSuccess`。
pub const K_CVRETURN_SUCCESS: c_int = 0;
/// `kCVPixelBufferLock_None`。
pub const K_CVPIXELBUFFER_LOCK_NONE: u32 = 0;
/// `kCVPixelFormatType_32BGRA`(FourCC `'BGRA'` = `0x4247_5241`)。
pub const K_CVPIXEL_FORMAT_32BGRA: u32 = 0x4247_5241;

/// RAII `CVPixelBuffer` 句柄(`Drop` 时成对调用 `CVPixelBufferRelease`)。
pub(crate) struct OwnedPixelBuffer(*mut CVPixelBuffer);

impl Drop for OwnedPixelBuffer {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` 由 `CVPixelBufferCreate` 创建且仅在 `Drop` 释放一次。
            unsafe { CVPixelBufferRelease(self.0) };
            self.0 = ptr::null_mut();
        }
    }
}

impl OwnedPixelBuffer {
    /// 创建带 `IOSurface` 后备的 32BGRA `CVPixelBuffer`。
    pub(crate) fn create(width: u32, height: u32) -> Result<Self, FormaError> {
        let mut buffer: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: 属性表在本调用内创建并在创建完成后立即 CFRelease;out 指向本栈局部。
        let status = unsafe {
            let props = create_iosurface_properties();
            let status = CVPixelBufferCreate(
                ptr::null(),
                width as usize,
                height as usize,
                K_CVPIXEL_FORMAT_32BGRA,
                props,
                &mut buffer,
            );
            if !props.is_null() {
                CFRelease(props.cast());
            }
            status
        };
        if status != K_CVRETURN_SUCCESS || buffer.is_null() {
            return Err(FormaError::InvalidOperation {
                reason: format!("CVPixelBufferCreate 失败({status})"),
            });
        }
        Ok(Self(buffer))
    }

    /// 包装为安全不透明缓冲句柄。
    pub(crate) fn as_handle(&self) -> Option<OpaqueBufferHandle> {
        OpaqueBufferHandle::from_raw_addr(self.0 as usize)
    }

    /// 把整帧 BGRA 缓冲写进 `CVPixelBuffer`(逐行、尊重 `bytesPerRow` stride)。
    pub(crate) fn blit_bgra(
        &mut self,
        bgra: &[u8],
        width: u32,
        height: u32,
    ) -> Result<(), FormaError> {
        let status = unsafe { CVPixelBufferLockBaseAddress(self.0, K_CVPIXELBUFFER_LOCK_NONE) };
        if status != K_CVRETURN_SUCCESS {
            return Err(FormaError::InvalidOperation {
                reason: format!("CVPixelBufferLockBaseAddress 失败({status})"),
            });
        }
        let (base, stride_bytes, buf_height) = unsafe {
            (
                CVPixelBufferGetBaseAddress(self.0),
                CVPixelBufferGetBytesPerRow(self.0),
                CVPixelBufferGetHeight(self.0),
            )
        };
        let target = base.cast::<u8>();
        let blit_err = (|| -> Result<(), FormaError> {
            if target.is_null() {
                return Err(FormaError::InvalidOperation {
                    reason: "CVPixelBufferGetBaseAddress 返回空指针".to_owned(),
                });
            }
            let width_usize = usize::try_from(width).map_err(|_| FormaError::InvalidOperation {
                reason: format!("iOS blit width 溢出({width})"),
            })?;
            let height_usize =
                usize::try_from(height).map_err(|_| FormaError::InvalidOperation {
                    reason: format!("iOS blit height 溢出({height})"),
                })?;
            let row_bytes =
                width_usize
                    .checked_mul(4)
                    .ok_or_else(|| FormaError::InvalidOperation {
                        reason: "iOS blit row_bytes 溢出".to_owned(),
                    })?;
            if stride_bytes < row_bytes {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "CVPixelBuffer stride_bytes({stride_bytes}) < row_bytes({row_bytes})"
                    ),
                });
            }
            if height_usize > buf_height {
                return Err(FormaError::InvalidOperation {
                    reason: format!(
                        "CVPixelBuffer height({buf_height}) < frame height({height_usize})"
                    ),
                });
            }
            let src_required = height_usize.checked_mul(row_bytes).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: "iOS blit 源缓冲长度计算溢出".to_owned(),
                }
            })?;
            if bgra.len() < src_required {
                return Err(FormaError::InvalidOperation {
                    reason: format!("iOS blit 源缓冲不足({} < {src_required})", bgra.len()),
                });
            }
            let required = buf_height.checked_mul(stride_bytes).ok_or_else(|| {
                FormaError::InvalidOperation {
                    reason: "CVPixelBuffer 容量计算溢出".to_owned(),
                }
            })?;
            if required > isize::MAX as usize {
                return Err(FormaError::InvalidOperation {
                    reason: format!("CVPixelBuffer 容量超出 isize::MAX({required})"),
                });
            }
            for y in 0..height_usize {
                let source_start =
                    y.checked_mul(row_bytes)
                        .ok_or_else(|| FormaError::InvalidOperation {
                            reason: "iOS blit source_start 溢出".to_owned(),
                        })?;
                let source_end = source_start.checked_add(row_bytes).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: "iOS blit source_end 溢出".to_owned(),
                    }
                })?;
                let dst_offset =
                    y.checked_mul(stride_bytes)
                        .ok_or_else(|| FormaError::InvalidOperation {
                            reason: "iOS blit dst_offset 溢出".to_owned(),
                        })?;
                let _ = dst_offset.checked_add(row_bytes).ok_or_else(|| {
                    FormaError::InvalidOperation {
                        reason: "iOS blit dst_end 溢出".to_owned(),
                    }
                })?;
                if source_end > bgra.len() {
                    return Err(FormaError::InvalidOperation {
                        reason: format!("iOS blit 源缓冲越界({} < {source_end})", bgra.len()),
                    });
                }
                // SAFETY: 已校验目标非空、`stride_bytes >= row_bytes`、`height <= buf_height`
                // 及源/目标偏移均无溢出且未越界。
                unsafe {
                    let destination = target.add(dst_offset);
                    std::ptr::copy_nonoverlapping(
                        bgra[source_start..source_end].as_ptr(),
                        destination,
                        row_bytes,
                    );
                }
            }
            Ok(())
        })()
        .err();
        // SAFETY: 与 `CVPixelBufferLockBaseAddress` 成对调用;校验失败也必须解锁。
        let status = unsafe { CVPixelBufferUnlockBaseAddress(self.0, K_CVPIXELBUFFER_LOCK_NONE) };
        if status != K_CVRETURN_SUCCESS {
            let unlock_reason = format!("CVPixelBufferUnlockBaseAddress 失败({status})");
            let reason = match blit_err {
                Some(FormaError::InvalidOperation { reason }) => {
                    format!("{reason}; {unlock_reason}")
                }
                Some(other) => return Err(other),
                None => unlock_reason,
            };
            return Err(FormaError::InvalidOperation { reason });
        }
        if let Some(err) = blit_err {
            return Err(err);
        }
        Ok(())
    }
}

/// 从裸 `CALayer*` 构造安全不透明层句柄(空指针返回 `None`)。
///
/// # Safety
/// 调用方须保证非空指针指向有效的 `CALayer` 实例并在挂接期间存活。
#[must_use]
pub unsafe fn layer_handle_from_raw(ptr: *mut c_void) -> Option<OpaqueLayerHandle> {
    OpaqueLayerHandle::from_raw_addr(ptr as usize)
}

/// 创建带 `IOSurface` 空属性字典的 `CVPixelBuffer` 属性表(调用方负责 `CFRelease`)。
unsafe fn create_iosurface_properties() -> *const CFDictionary {
    unsafe {
        // 必须传入 CFType 回调表以启用键/值引用计数;传 null 会在 CFRelease(empty) 后留下悬垂指针。
        let key_cb = &raw const kCFTypeDictionaryKeyCallBacks;
        let val_cb = &raw const kCFTypeDictionaryValueCallBacks;
        let empty = CFDictionaryCreate(ptr::null(), ptr::null(), ptr::null(), 0, key_cb, val_cb);
        if empty.is_null() {
            return ptr::null();
        }
        let keys = [kCVPixelBufferIOSurfacePropertiesKey as *const c_void];
        let values = [empty as *const c_void];
        let props = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            key_cb,
            val_cb,
        );
        CFRelease(empty as *const c_void);
        props
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    /// `kCFTypeDictionaryKeyCallBacks` 预定义 CFType 键回调表。
    pub static kCFTypeDictionaryKeyCallBacks: c_void;

    /// `kCFTypeDictionaryValueCallBacks` 预定义 CFType 值回调表。
    pub static kCFTypeDictionaryValueCallBacks: c_void;

    /// 创建 `CFDictionary`。
    pub fn CFDictionaryCreate(
        allocator: *const CFAllocator,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const CFDictionary;

    /// 释放 `CFTypeRef`。
    pub fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    /// `kCVPixelBufferIOSurfacePropertiesKey` 全局常量。
    pub static kCVPixelBufferIOSurfacePropertiesKey: *const CFString;

    /// 创建 `CVPixelBuffer`(带 `IOSurface` 属性)。
    pub fn CVPixelBufferCreate(
        allocator: *const CFAllocator,
        width: usize,
        height: usize,
        pixel_format: u32,
        properties: *const CFDictionary,
        out: *mut *mut CVPixelBuffer,
    ) -> c_int;

    /// 释放 `CVPixelBuffer`(与 `CVPixelBufferCreate` 成对调用,防内存泄漏)。
    pub fn CVPixelBufferRelease(texture: *mut CVPixelBuffer);

    /// 锁定基地址。
    pub fn CVPixelBufferLockBaseAddress(buffer: *mut CVPixelBuffer, lock_flags: u32) -> c_int;

    /// 获取基地址。
    pub fn CVPixelBufferGetBaseAddress(buffer: *mut CVPixelBuffer) -> *mut c_void;

    /// 获取每行字节跨距。
    pub fn CVPixelBufferGetBytesPerRow(buffer: *mut CVPixelBuffer) -> usize;

    /// 获取像素缓冲高度(像素)。
    pub fn CVPixelBufferGetHeight(buffer: *mut CVPixelBuffer) -> usize;

    /// 解锁基地址。
    pub fn CVPixelBufferUnlockBaseAddress(buffer: *mut CVPixelBuffer, unlock_flags: u32) -> c_int;
}
